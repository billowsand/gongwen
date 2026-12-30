//! Markdown 源码模式下的图片悬停缩略预览。
//!
//! 只在源码模式（`PreviewMode::Source`）由编辑器调用；对照模式、版式预览与版本对照不走这里。
//! 鼠标指针停在独占一行的图片引用上片刻才弹出只读浮层，浮层不参与命中测试，不截获点击、
//! 选字或滚轮。图片读取、解码与 PDF 光栅化都在后台线程完成，回主线程前校验工作区守卫。

use crate::app::import_flow::{WorkerContextSnapshot, WorkspaceGuard};
use crate::markdown_syntax::FenceTracker;
use crate::preview;
use crate::theme;
use eframe::egui;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 悬停满这段时间才真正显示预览。
const HOVER_DELAY: f64 = 0.45;
/// 仍停在同一目标上满这段时间就开始后台预读，减少显示时的空等。
const PREFETCH_DELAY: f64 = 0.20;
/// 浮层淡入时长；收起立即消失。
const FADE_DURATION: f64 = 0.12;
/// 图片内容区最大逻辑尺寸；小图不放大。
const MAX_IMAGE_WIDTH: f32 = 420.0;
const MAX_IMAGE_HEIGHT: f32 = 300.0;
const PAD: f32 = 8.0;
const PAD_I8: i8 = 8;
const FOOTER_GAP: f32 = 4.0;
const CARD_GAP: f32 = 8.0;
const SCREEN_MARGIN: f32 = 12.0;
const CARD_RADIUS: u8 = 10;
const IMAGE_RADIUS: u8 = 5;
/// 普通图片解码后纹理最长边；够 2 倍逻辑预览尺寸，避免把超大原图整张留在显存里。
const MAX_TEXTURE_SIDE: u32 = 960;
/// PDF 插图预览光栅化宽度（预览版面仍用自己的 1200）。
const PDF_TARGET_WIDTH: f32 = 960.0;
/// 解码像素上限（约 3355 万像素），防止小体积 PNG 解压出巨型位图吃光内存。
const MAX_DECODE_PIXELS: u64 = 32 * 1024 * 1024;
/// 解码分配软上限，超出即报错进错误卡，不中断界面。
const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;
/// 纹理缓存最多保留张数与估算字节预算。
const MAX_CACHE_ITEMS: usize = 8;
const MAX_CACHE_TEXTURE_BYTES: usize = 32 * 1024 * 1024;
/// 同时进行的解码/光栅化任务上限；超出的目标下一帧再补发请求。
const MAX_CONCURRENT_LOADS: usize = 2;
/// 错误提示折行宽度上限。
const ERROR_WRAP_WIDTH: f32 = 280.0;

/// 挂在 `DraftSession` 上的轻量悬停记忆；不持久化，切稿或离开源码模式即重置。
#[derive(Debug, Clone, Default)]
pub(crate) struct HoverState {
    target: Option<(usize, usize, String)>,
    since: f64,
    load_key: Option<LoadKey>,
    shown_since: Option<f64>,
    last_frame: u64,
}

impl HoverState {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverPhase {
    Idle,
    Waiting,
    Prefetching,
    Showing,
}

/// 悬停计时状态机（纯逻辑，便于单测）。被阻塞（拖选/按键/弹窗/正文刚改）或离开目标即归零。
fn update_hover_state(
    state: &mut HoverState,
    hovered: Option<(usize, usize, &str)>,
    now: f64,
    blocked: bool,
    frame: u64,
) -> HoverPhase {
    // 中间隔了别的帧（锁屏、切页签、离开源码模式）说明上次停留已中断，回来重新计时；
    // 纯休眠不推进帧号，不会因为光标闪烁间隔而误重置。
    if state.last_frame != 0 && frame != state.last_frame.wrapping_add(1) {
        state.reset();
    }
    state.last_frame = frame;
    if blocked {
        state.reset();
        return HoverPhase::Idle;
    }
    let Some((start, end, src)) = hovered else {
        state.reset();
        return HoverPhase::Idle;
    };
    let changed = match &state.target {
        Some((old_start, old_end, old_src)) => {
            *old_start != start || *old_end != end || old_src != src
        }
        None => true,
    };
    if changed {
        state.target = Some((start, end, src.to_string()));
        state.since = now;
        state.load_key = None;
        state.shown_since = None;
    }
    let elapsed = (now - state.since).max(0.0);
    if elapsed >= HOVER_DELAY {
        state.shown_since.get_or_insert(now);
        HoverPhase::Showing
    } else if elapsed >= PREFETCH_DELAY {
        HoverPhase::Prefetching
    } else {
        HoverPhase::Waiting
    }
}

/// 一行里识别到的图片引用：字节范围是 `![...](...)` 本体（不含行首缩进和行尾 `{#id}`）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ImageSpan {
    range: Range<usize>,
    src: String,
}

/// 扫描独占一行的图片引用，跳过代码围栏、非独占行与远程 URL（不发起网络请求）。
/// 判据与 `image_dialog::parse_image_line` 保持一致。
fn collect_image_spans(text: &str) -> Vec<ImageSpan> {
    let mut spans = Vec::new();
    if !text.contains("![") {
        return spans;
    }
    let mut fences = FenceTracker::new();
    let mut line_offset = 0usize;
    for line in text.split_inclusive('\n') {
        let in_fence = fences.feed(line);
        let current_offset = line_offset;
        line_offset += line.len();
        if in_fence || !line.contains("![") {
            continue;
        }
        let trimmed = line.trim_start();
        let indent_len = line.len() - trimmed.len();
        if !trimmed.starts_with("![") {
            continue;
        }
        let Some((_, _, src, _)) = super::image_dialog::parse_image_line(line) else {
            continue;
        };
        let lower = src.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") || src.starts_with("//") {
            continue;
        }
        // 用子切片长度差精确定位 `)` 末尾，中文 alt 不会算错字节数。
        let Some(after_bang) = trimmed.strip_prefix("![") else {
            continue;
        };
        let Some(close_bracket) = after_bang.find(']') else {
            continue;
        };
        let after_close = &after_bang[close_bracket + 1..];
        let Some(after_open) = after_close.strip_prefix('(') else {
            continue;
        };
        let Some(close_paren) = after_open.find(')') else {
            continue;
        };
        let start = current_offset + indent_len;
        let end = current_offset + (line.len() - after_open.len()) + close_paren + 1;
        if text.get(start..end).is_some() {
            spans.push(ImageSpan {
                range: start..end,
                src,
            });
        }
    }
    spans
}

/// 指针所在位置的图片引用与命中矩形。只看指针下的一个 galley 字符位置，不对全文每行
/// 都算屏幕矩形，长文/多图时开销也小。
fn span_at_pointer(
    spans: &[ImageSpan],
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    pos: egui::Pos2,
) -> Option<(usize, egui::Rect)> {
    if !output.text_clip_rect.contains(pos) {
        return None;
    }
    let cursor = output.galley.cursor_from_pos(pos - output.galley_pos);
    let byte = super::markdown::byte_at_char(text, cursor.index.0);
    // 右括号右半边的光标插位落在 range.end，允许相等；真正的横向边界由下方 rect 把关。
    let index = spans
        .iter()
        .position(|span| span.range.start <= byte && byte <= span.range.end)?;
    let span = &spans[index];
    let chars = text[..span.range.start].chars().count()..text[..span.range.end].chars().count();
    let rects = super::citation_marks::row_rects(&output.galley, output.galley_pos, chars);
    let rect = rects.into_iter().find(|rect| rect.contains(pos))?;
    Some((index, rect.intersect(output.text_clip_rect)))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LoadKey {
    base_src: String,
    page: u32,
    stamp: u64,
}

fn make_load_key(src: &str) -> LoadKey {
    let (base, page) = crate::images::split_page_anchor(src);
    let base = crate::images::normalize_ref(base);
    let stamp = crate::images::stamp(&base);
    LoadKey {
        base_src: base,
        page: page.unwrap_or(1),
        stamp,
    }
}

#[derive(Debug)]
struct DecodedImage {
    image: egui::ColorImage,
    natural: egui::Vec2,
    is_pdf: bool,
    actual_page: u32,
}

type LoadOutcome = Result<DecodedImage, String>;
type LoadSlot = Arc<Mutex<Option<LoadOutcome>>>;

/// 后台线程只产出像素；纹理上传在主线程完成。
fn load_decoded(key: &LoadKey) -> Result<DecodedImage, String> {
    let meta = crate::images::meta(&key.base_src);
    let is_pdf = meta
        .as_ref()
        .is_some_and(|meta| meta.media_type == "application/pdf");
    if is_pdf {
        let bytes = crate::images::read(&key.base_src)
            .map_err(|error| format!("无法读取 PDF：{error:#}"))?;
        let (image, actual_page) =
            crate::preview::pdf_figure::rasterize_with_width(&bytes, key.page, PDF_TARGET_WIDTH)?;
        let size = image.resolution();
        let natural = egui::vec2(size[0] as f32, size[1] as f32);
        return Ok(DecodedImage {
            image,
            natural,
            is_pdf: true,
            actual_page,
        });
    }
    let bytes =
        crate::images::read(&key.base_src).map_err(|error| format!("无法读取图片：{error:#}"))?;
    decode_raster(&bytes)
}

fn decode_raster(bytes: &[u8]) -> Result<DecodedImage, String> {
    let format = image::guess_format(bytes).map_err(|_| "无法识别图片格式".to_string())?;
    let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|error| format!("无法读取图片尺寸：{error}"))?;
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if width == 0 || height == 0 {
        return Err("图片尺寸无效".into());
    }
    if pixels > MAX_DECODE_PIXELS {
        return Err("图片尺寸过大，无法在预览中显示".into());
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    reader.limits(limits);
    let rgba = reader
        .decode()
        .map_err(|error| format!("图片解码失败：{error}"))?
        .into_rgba8();
    // 小图保留原始像素尺寸供界面按 1:1 显示，不在缩略时强行放大。
    let natural = egui::vec2(width as f32, height as f32);
    let rgba = if width > MAX_TEXTURE_SIDE || height > MAX_TEXTURE_SIDE {
        let scale =
            (MAX_TEXTURE_SIDE as f32 / width as f32).min(MAX_TEXTURE_SIDE as f32 / height as f32);
        let target_w = ((width as f32 * scale).round() as u32).max(1);
        let target_h = ((height as f32 * scale).round() as u32).max(1);
        image::imageops::resize(
            &rgba,
            target_w,
            target_h,
            image::imageops::FilterType::Triangle,
        )
    } else {
        rgba
    };
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Ok(DecodedImage {
        image,
        natural,
        is_pdf: false,
        actual_page: 1,
    })
}

struct ReadyImage {
    texture: egui::TextureHandle,
    natural: egui::Vec2,
    is_pdf: bool,
    actual_page: u32,
}

#[derive(Clone)]
enum CacheEntryKind {
    Loading(LoadSlot),
    Ready(Arc<ReadyImage>),
    Failed(String),
}

#[derive(Clone)]
struct CacheEntry {
    kind: CacheEntryKind,
    used_seq: u64,
    texture_bytes: usize,
}

enum CachePoll {
    Loading,
    Ready(Arc<ReadyImage>),
    Failed(String),
    Completed(LoadOutcome),
    Missing,
}

/// 纹理缓存（纯容器，便于测试命中、页码/指纹区分与 LRU 淘汰）。
#[derive(Clone, Default)]
struct PreviewCache {
    entries: HashMap<LoadKey, CacheEntry>,
    next_seq: u64,
}

impl PreviewCache {
    fn tick(&mut self) -> u64 {
        self.next_seq = self.next_seq.saturating_add(1);
        self.next_seq
    }

    fn poll(&mut self, key: &LoadKey) -> CachePoll {
        let seq = self.tick();
        let Some(entry) = self.entries.get_mut(key) else {
            return CachePoll::Missing;
        };
        entry.used_seq = seq;
        match &entry.kind {
            CacheEntryKind::Loading(slot) => {
                let Ok(mut done) = slot.try_lock() else {
                    return CachePoll::Loading;
                };
                match done.take() {
                    Some(outcome) => CachePoll::Completed(outcome),
                    None => CachePoll::Loading,
                }
            }
            CacheEntryKind::Ready(image) => CachePoll::Ready(Arc::clone(image)),
            CacheEntryKind::Failed(message) => CachePoll::Failed(message.clone()),
        }
    }

    fn loading_count(&self) -> usize {
        self.entries
            .values()
            .filter(|entry| matches!(entry.kind, CacheEntryKind::Loading(_)))
            .count()
    }

    fn insert_loading(&mut self, key: LoadKey, slot: LoadSlot, evicted: &mut Vec<CacheEntry>) {
        let seq = self.tick();
        self.put(key, CacheEntryKind::Loading(slot), 0, seq, evicted);
    }

    fn insert_ready(
        &mut self,
        key: LoadKey,
        image: Arc<ReadyImage>,
        texture_bytes: usize,
        evicted: &mut Vec<CacheEntry>,
    ) {
        let seq = self.tick();
        self.put(
            key,
            CacheEntryKind::Ready(image),
            texture_bytes,
            seq,
            evicted,
        );
    }

    fn insert_failed(&mut self, key: LoadKey, message: String, evicted: &mut Vec<CacheEntry>) {
        let seq = self.tick();
        self.put(key, CacheEntryKind::Failed(message), 0, seq, evicted);
    }

    fn put(
        &mut self,
        key: LoadKey,
        kind: CacheEntryKind,
        texture_bytes: usize,
        used_seq: u64,
        evicted: &mut Vec<CacheEntry>,
    ) {
        self.entries.insert(
            key,
            CacheEntry {
                kind,
                used_seq,
                texture_bytes,
            },
        );
        loop {
            let total_bytes: usize = self.entries.values().map(|entry| entry.texture_bytes).sum();
            if self.entries.len() <= MAX_CACHE_ITEMS && total_bytes <= MAX_CACHE_TEXTURE_BYTES {
                break;
            }
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used_seq)
                .map(|(key, _)| key.clone());
            let Some(key) = oldest else {
                break;
            };
            if let Some(entry) = self.entries.remove(&key) {
                evicted.push(entry);
            }
        }
    }
}

#[derive(Clone, Default)]
struct CacheContainer {
    guard: Option<WorkspaceGuard>,
    cache: PreviewCache,
}

impl CacheContainer {
    fn sync_session(&mut self, guard: &WorkspaceGuard) {
        let same = self
            .guard
            .as_ref()
            .is_some_and(|old| same_guard(old, guard));
        if !same {
            self.cache = PreviewCache::default();
            self.guard = Some(guard.clone());
        }
    }
}

fn same_guard(a: &WorkspaceGuard, b: &WorkspaceGuard) -> bool {
    if a.slot != b.slot {
        return false;
    }
    match (&a.unlock, &b.unlock) {
        (Some(x), Some(y)) => x.same_unlock(y),
        (None, None) => true,
        _ => false,
    }
}

fn cache_id() -> egui::Id {
    egui::Id::unique("gw-image-hover-cache")
}

/// 淘汰出的纹理在 `ctx.data` 锁外 drop，避免持数据锁时去拿纹理管理器锁。
fn with_cache<R>(
    ctx: &egui::Context,
    f: impl FnOnce(&mut CacheContainer, &mut Vec<CacheEntry>) -> R,
) -> R {
    let mut evicted = Vec::new();
    let result = ctx.data_mut(|data| {
        let container = data.get_temp_mut_or_default::<CacheContainer>(cache_id());
        f(container, &mut evicted)
    });
    drop(evicted);
    result
}

fn clear_cache(ctx: &egui::Context) {
    let removed = ctx.data_mut(|data| data.remove_temp::<CacheContainer>(cache_id()));
    drop(removed);
}

enum FetchStatus {
    Loading,
    Ready(Arc<ReadyImage>),
    Failed(String),
    Unavailable,
}

fn fetch_preview(ctx: &egui::Context, key: &LoadKey, guard: &WorkspaceGuard) -> FetchStatus {
    if guard.verify().is_err() {
        clear_cache(ctx);
        return FetchStatus::Unavailable;
    }

    enum Step {
        Loading,
        Ready(Arc<ReadyImage>),
        Failed(String),
        Completed(LoadOutcome),
        Spawn(LoadSlot),
        TooMany,
    }

    let step = with_cache(ctx, |container, evicted| {
        container.sync_session(guard);
        match container.cache.poll(key) {
            CachePoll::Loading => Step::Loading,
            CachePoll::Ready(image) => Step::Ready(image),
            CachePoll::Failed(message) => Step::Failed(message),
            CachePoll::Completed(outcome) => Step::Completed(outcome),
            CachePoll::Missing => {
                if container.cache.loading_count() >= MAX_CONCURRENT_LOADS {
                    Step::TooMany
                } else {
                    let slot: LoadSlot = Arc::new(Mutex::new(None));
                    container
                        .cache
                        .insert_loading(key.clone(), Arc::clone(&slot), evicted);
                    Step::Spawn(slot)
                }
            }
        }
    });

    match step {
        Step::Loading | Step::TooMany => FetchStatus::Loading,
        Step::Ready(image) => FetchStatus::Ready(image),
        Step::Failed(message) => FetchStatus::Failed(message),
        Step::Completed(outcome) => {
            if guard.verify().is_err() {
                clear_cache(ctx);
                return FetchStatus::Unavailable;
            }
            match outcome {
                Ok(decoded) => {
                    let size = decoded.image.resolution();
                    let texture_bytes = size[0].saturating_mul(size[1]).saturating_mul(4);
                    let texture = ctx.load_texture(
                        format!("gw-image-hover/{}#{}@{}", key.base_src, key.page, key.stamp),
                        decoded.image,
                        egui::TextureOptions::LINEAR,
                    );
                    let ready = Arc::new(ReadyImage {
                        texture,
                        natural: decoded.natural,
                        is_pdf: decoded.is_pdf,
                        actual_page: decoded.actual_page,
                    });
                    with_cache(ctx, |container, evicted| {
                        container.sync_session(guard);
                        container.cache.insert_ready(
                            key.clone(),
                            Arc::clone(&ready),
                            texture_bytes,
                            evicted,
                        );
                    });
                    FetchStatus::Ready(ready)
                }
                Err(message) => {
                    with_cache(ctx, |container, evicted| {
                        container.sync_session(guard);
                        container
                            .cache
                            .insert_failed(key.clone(), message.clone(), evicted);
                    });
                    FetchStatus::Failed(message)
                }
            }
        }
        Step::Spawn(slot) => {
            let snapshot = WorkerContextSnapshot::capture();
            if spawn_worker(ctx, key.clone(), snapshot, slot) {
                FetchStatus::Loading
            } else {
                let message = "无法启动后台预览任务".to_string();
                with_cache(ctx, |container, evicted| {
                    container.sync_session(guard);
                    container
                        .cache
                        .insert_failed(key.clone(), message.clone(), evicted);
                });
                FetchStatus::Failed(message)
            }
        }
    }
}

fn spawn_worker(
    ctx: &egui::Context,
    key: LoadKey,
    snapshot: WorkerContextSnapshot,
    slot: LoadSlot,
) -> bool {
    let ctx = ctx.clone();
    std::thread::Builder::new()
        .name("gw-image-hover".into())
        .spawn(move || {
            let outcome = {
                let _scope = snapshot.enter();
                load_decoded(&key)
            };
            if let Ok(mut done) = slot.lock() {
                *done = Some(outcome);
            }
            // 后台跑完主动敲醒主线程，主线程下一帧过 WorkspaceGuard 后才收结果。
            ctx.request_repaint();
        })
        .is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CardPlacement {
    pos: egui::Pos2,
    card_size: egui::Vec2,
    content_size: egui::Vec2,
    image_size: egui::Vec2,
}

/// 图片缩放进上限框并保持宽高比，小图不放大。
fn fit_image_size(natural: egui::Vec2, max_box: egui::Vec2) -> egui::Vec2 {
    if natural.x <= 0.0 || natural.y <= 0.0 || max_box.x <= 0.0 || max_box.y <= 0.0 {
        return egui::Vec2::ZERO;
    }
    let scale = (max_box.x / natural.x).min(max_box.y / natural.y).min(1.0);
    natural * scale
}

/// 返回（优先放上方、该侧可用卡片高度）。
fn choose_side(anchor: egui::Rect, ideal_card_h: f32, viewport: egui::Rect) -> (bool, f32) {
    let above_room = (anchor.top() - CARD_GAP - viewport.top()).max(0.0);
    let below_room = (viewport.bottom() - anchor.bottom() - CARD_GAP).max(0.0);
    if above_room >= ideal_card_h {
        (true, above_room)
    } else if below_room >= ideal_card_h {
        (false, below_room)
    } else if above_room >= below_room {
        (true, above_room)
    } else {
        (false, below_room)
    }
}

fn position_for_side(
    anchor: egui::Rect,
    card_size: egui::Vec2,
    viewport: egui::Rect,
    above: bool,
) -> egui::Pos2 {
    let max_x = (viewport.right() - card_size.x).max(viewport.left());
    let max_y = (viewport.bottom() - card_size.y).max(viewport.top());
    let x = anchor.left().clamp(viewport.left(), max_x);
    let y = if above {
        (anchor.top() - CARD_GAP - card_size.y).clamp(viewport.top(), max_y)
    } else {
        (anchor.bottom() + CARD_GAP).clamp(viewport.top(), max_y)
    };
    egui::pos2(x, y)
}

fn image_card_layout(
    anchor: egui::Rect,
    natural: egui::Vec2,
    footer_size: egui::Vec2,
    viewport: egui::Rect,
) -> CardPlacement {
    let footer_extra = if footer_size.y > 0.0 {
        FOOTER_GAP + footer_size.y
    } else {
        0.0
    };
    let pad_total = PAD * 2.0;
    let content_max_w = (viewport.width() - pad_total).max(1.0);
    let content_max_h = (viewport.height() - pad_total).max(1.0);
    let max_img_w = MAX_IMAGE_WIDTH.min(content_max_w).max(1.0);
    let max_img_h = MAX_IMAGE_HEIGHT
        .min((content_max_h - footer_extra).max(1.0))
        .max(1.0);
    let ideal_img = fit_image_size(natural, egui::vec2(max_img_w, max_img_h));
    let footer_w = footer_size.x.min(max_img_w);
    let ideal_card_h = ideal_img.y + footer_extra + pad_total;
    let (above, room) = choose_side(anchor, ideal_card_h, viewport);

    let room_content_h = (room - pad_total).clamp(1.0, content_max_h);
    let avail_img_h = (room_content_h - footer_extra).max(1.0).min(max_img_h);
    let image_size = fit_image_size(natural, egui::vec2(max_img_w, avail_img_h));
    let content_size = egui::vec2(
        image_size.x.max(footer_w).min(content_max_w).max(1.0),
        (image_size.y + footer_extra).min(content_max_h).max(1.0),
    );
    let card_size = content_size + egui::vec2(pad_total, pad_total);
    let pos = position_for_side(anchor, card_size, viewport, above);
    CardPlacement {
        pos,
        card_size,
        content_size,
        image_size,
    }
}

fn box_card_layout(
    anchor: egui::Rect,
    preferred_content: egui::Vec2,
    viewport: egui::Rect,
) -> CardPlacement {
    let pad_total = PAD * 2.0;
    let content_max_w = (viewport.width() - pad_total).max(1.0);
    let content_max_h = (viewport.height() - pad_total).max(1.0);
    let content_w = preferred_content.x.clamp(1.0, content_max_w);
    let ideal_h = preferred_content.y.clamp(1.0, content_max_h) + pad_total;
    let (above, room) = choose_side(anchor, ideal_h, viewport);
    let room_content_h = (room - pad_total).clamp(1.0, content_max_h);
    let content_h = preferred_content
        .y
        .clamp(1.0, content_max_h)
        .min(room_content_h);
    let content_size = egui::vec2(content_w, content_h);
    let card_size = content_size + egui::vec2(pad_total, pad_total);
    let pos = position_for_side(anchor, card_size, viewport, above);
    CardPlacement {
        pos,
        card_size,
        content_size,
        image_size: egui::Vec2::ZERO,
    }
}

fn with_alpha(color: egui::Color32, opacity: f32) -> egui::Color32 {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// 单独的预览投影：直角外壳主题的 `float_shadow` 会退化为 NONE，这里保留轻微离底感。
fn preview_shadow() -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: egui::Color32::from_black_alpha(if theme::current().dark { 90 } else { 36 }),
    }
}

/// 源码编辑框每帧调用；仅源码模式调用（编辑器侧保证）。`dragging` 为文字拖放中。
pub(crate) fn show(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    dragging: bool,
    state: &mut HoverState,
) {
    if dragging {
        state.reset();
        return;
    }
    let now = ui.input(|input| input.time);
    let (pointer, any_down) =
        ui.input(|input| (input.pointer.hover_pos(), input.pointer.any_down()));
    let blocked = any_down || output.response.changed() || ui.ctx().any_popup_open();

    let hovered: Option<(usize, usize, String, egui::Rect)> = if blocked {
        None
    } else if let Some(pos) = pointer.filter(|_| text.contains("![")) {
        let spans = preview::memo::memo(
            ui.ctx(),
            "editor-image-hover-spans",
            preview::memo::key(text),
            || collect_image_spans(text),
        );
        span_at_pointer(&spans, output, text, pos).map(|(index, rect)| {
            let span = &spans[index];
            (span.range.start, span.range.end, span.src.clone(), rect)
        })
    } else {
        None
    };

    let phase = update_hover_state(
        state,
        hovered
            .as_ref()
            .map(|(start, end, src, _)| (*start, *end, src.as_str())),
        now,
        blocked,
        ui.ctx().cumulative_frame_nr_for(ui.ctx().viewport_id()),
    );
    match phase {
        HoverPhase::Idle => return,
        HoverPhase::Waiting => {
            let next_at = state.since + PREFETCH_DELAY;
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64((next_at - now).max(0.005)));
            return;
        }
        HoverPhase::Prefetching | HoverPhase::Showing => {}
    }

    let Some((_, _, src, anchor)) = &hovered else {
        state.reset();
        return;
    };
    let guard = WorkspaceGuard::capture();
    if guard.verify().is_err() {
        clear_cache(ui.ctx());
        state.reset();
        return;
    }
    if state.load_key.is_none() {
        state.load_key = Some(make_load_key(src));
    }
    let Some(key) = &state.load_key else {
        return;
    };
    let status = fetch_preview(ui.ctx(), key, &guard);
    if matches!(status, FetchStatus::Unavailable) {
        state.reset();
        return;
    }
    if matches!(status, FetchStatus::Loading) {
        ui.ctx().request_repaint_after(Duration::from_millis(120));
    }

    if phase != HoverPhase::Showing {
        let remaining = (state.since + HOVER_DELAY - now).max(0.005);
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(remaining));
        return;
    }

    let viewport = ui.ctx().content_rect().shrink(SCREEN_MARGIN);
    if viewport.width() < 32.0 || viewport.height() < 32.0 {
        return;
    }

    let mut ready_image: Option<Arc<ReadyImage>> = None;
    let mut footer_galley: Option<Arc<egui::Galley>> = None;
    let mut error_galley: Option<Arc<egui::Galley>> = None;
    let mut loading = false;
    let painter = ui.painter();
    match status {
        FetchStatus::Ready(image) => {
            if image.is_pdf && crate::images::split_page_anchor(src).1.is_some() {
                footer_galley = Some(painter.layout_no_wrap(
                    format!("PDF · 第 {} 页", image.actual_page),
                    egui::FontId::proportional(11.5),
                    theme::text_muted(),
                ));
            }
            ready_image = Some(image);
        }
        FetchStatus::Loading => loading = true,
        FetchStatus::Failed(message) => {
            error_galley = Some(painter.layout(
                format!("无法预览：{message}"),
                egui::FontId::proportional(12.5),
                theme::text_muted(),
                ERROR_WRAP_WIDTH,
            ));
        }
        FetchStatus::Unavailable => {
            state.reset();
            return;
        }
    }

    let layout = if let Some(image) = &ready_image {
        let footer_size = footer_galley
            .as_ref()
            .map_or(egui::Vec2::ZERO, |g| g.size());
        image_card_layout(*anchor, image.natural, footer_size, viewport)
    } else if let Some(galley) = &error_galley {
        box_card_layout(*anchor, galley.size(), viewport)
    } else {
        box_card_layout(*anchor, egui::vec2(180.0, 56.0), viewport)
    };

    let shown_since = state.shown_since.unwrap_or(now);
    let t = ((now - shown_since).max(0.0) / FADE_DURATION).clamp(0.0, 1.0) as f32;
    let ease = 1.0 - (1.0 - t) * (1.0 - t);
    let opacity = 0.7 + 0.3 * ease;
    let pos = layout.pos + egui::vec2(0.0, -4.0 * (1.0 - ease));
    if t < 1.0 {
        ui.ctx().request_repaint();
    }

    let _ = egui::Area::new(egui::Id::unique("gw-image-hover-card"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .default_size(layout.card_size)
        .movable(false)
        .interactable(false)
        .constrain(false)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            ui.set_opacity(opacity);
            egui::Frame::new()
                .fill(with_alpha(theme::surface(), 0.94))
                .stroke(egui::Stroke::new(1.0, theme::border_strong()))
                .corner_radius(egui::CornerRadius::same(CARD_RADIUS))
                .inner_margin(egui::Margin::same(PAD_I8))
                .shadow(preview_shadow())
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    let (rect, _) =
                        ui.allocate_exact_size(layout.content_size, egui::Sense::hover());
                    if let Some(image) = &ready_image {
                        let x_offset = ((rect.width() - layout.image_size.x) * 0.5).max(0.0);
                        let image_rect = egui::Rect::from_min_size(
                            rect.min + egui::vec2(x_offset, 0.0),
                            layout.image_size,
                        );
                        egui::Image::from_texture(egui::load::SizedTexture::from_handle(
                            &image.texture,
                        ))
                        .fit_to_exact_size(layout.image_size)
                        .corner_radius(egui::CornerRadius::same(IMAGE_RADIUS))
                        .paint_at(ui, image_rect);
                        if let Some(footer) = &footer_galley {
                            let footer_pos = egui::pos2(
                                rect.center().x - footer.size().x * 0.5,
                                image_rect.bottom() + FOOTER_GAP,
                            );
                            ui.painter().galley(
                                footer_pos,
                                Arc::clone(footer),
                                theme::text_muted(),
                            );
                        }
                    } else if loading {
                        let galley = ui.painter().layout_no_wrap(
                            "正在加载预览…".to_string(),
                            egui::FontId::proportional(12.5),
                            theme::text_muted(),
                        );
                        let pos = egui::pos2(
                            rect.center().x - galley.size().x * 0.5,
                            rect.center().y - galley.size().y * 0.5,
                        );
                        ui.painter().galley(pos, galley, theme::text_muted());
                    } else if let Some(galley) = &error_galley {
                        ui.painter()
                            .galley(rect.min, Arc::clone(galley), theme::text_muted());
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(src: &str, page: u32, stamp: u64) -> LoadKey {
        LoadKey {
            base_src: src.to_string(),
            page,
            stamp,
        }
    }

    #[test]
    fn collects_standalone_image_lines_with_exact_ranges() {
        let text = "前文\n  ![系统构成与部署图](images/44ef07b0094a42899ccb19c10667cd39)\r\n\
                    ![](images/a.pdf#page=3){#fig:a}\n\
                    段中 ![内联](images/no.png) 不算\n\
                    ![远程](https://example.com/a.png)\n\
                    ```markdown\n![围栏](images/fence.png)\n```\n\
                    ![尾行](images/tail.png)";
        let spans = collect_image_spans(text);
        assert_eq!(spans.len(), 3, "{spans:?}");
        assert_eq!(
            &text[spans[0].range.clone()],
            "![系统构成与部署图](images/44ef07b0094a42899ccb19c10667cd39)"
        );
        assert_eq!(spans[0].src, "images/44ef07b0094a42899ccb19c10667cd39");
        assert_eq!(&text[spans[1].range.clone()], "![](images/a.pdf#page=3)");
        assert_eq!(spans[1].src, "images/a.pdf#page=3");
        assert_eq!(&text[spans[2].range.clone()], "![尾行](images/tail.png)");
    }

    #[test]
    fn tilde_fence_and_unclosed_fence_hide_images() {
        let text = "![前](images/a.png)\n~~~txt\n![中](images/b.png)\n~~~~\n";
        let spans = collect_image_spans(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].src, "images/a.png");
    }

    #[test]
    fn hover_state_delays_prefetches_and_resets() {
        fn step(
            state: &mut HoverState,
            frame: &mut u64,
            target: Option<(usize, usize, &str)>,
            now: f64,
            blocked: bool,
        ) -> HoverPhase {
            *frame += 1;
            update_hover_state(state, target, now, blocked, *frame)
        }
        let mut state = HoverState::default();
        let target = Some((10, 40, "images/a"));
        let mut frame = 10u64;
        assert_eq!(
            step(&mut state, &mut frame, target, 1.0, false),
            HoverPhase::Waiting
        );
        assert_eq!(
            step(&mut state, &mut frame, target, 1.19, false),
            HoverPhase::Waiting
        );
        assert_eq!(
            step(&mut state, &mut frame, target, 1.21, false),
            HoverPhase::Prefetching
        );
        assert_eq!(state.shown_since, None);
        assert_eq!(
            step(&mut state, &mut frame, target, 1.46, false),
            HoverPhase::Showing
        );
        let shown_since = state.shown_since;
        assert_eq!(shown_since, Some(1.46));

        // 同一目标下一帧保持 shown_since 不变。
        assert_eq!(
            step(&mut state, &mut frame, target, 1.60, false),
            HoverPhase::Showing
        );
        assert_eq!(state.shown_since, shown_since);

        // 拖到一半/按键/正文改动立即收起。
        assert_eq!(
            step(&mut state, &mut frame, target, 1.70, true),
            HoverPhase::Idle
        );
        assert!(state.target.is_none());
        assert_eq!(state.shown_since, None);

        // 重新进入重新计时。
        assert_eq!(
            step(&mut state, &mut frame, target, 2.0, false),
            HoverPhase::Waiting
        );
        // 同字节范围但 src 变了也算换目标，延时从头计。
        assert_eq!(
            step(
                &mut state,
                &mut frame,
                Some((10, 40, "images/b")),
                2.3,
                false
            ),
            HoverPhase::Waiting
        );
        assert_eq!(
            step(
                &mut state,
                &mut frame,
                Some((10, 40, "images/b")),
                2.51,
                false
            ),
            HoverPhase::Prefetching
        );
        // 指针移开立即回 Idle。
        assert_eq!(
            step(&mut state, &mut frame, None, 2.4, false),
            HoverPhase::Idle
        );
    }

    #[test]
    fn hover_state_resets_when_frames_were_skipped() {
        let mut state = HoverState::default();
        let target = Some((0, 20, "images/a"));
        assert_eq!(
            update_hover_state(&mut state, target, 1.0, false, 5),
            HoverPhase::Waiting
        );
        assert_eq!(
            update_hover_state(&mut state, target, 1.5, false, 6),
            HoverPhase::Showing
        );
        // 跳帧（中间锁屏/切页签没走源码编辑器）后即使时间过了阈值也重新计时。
        assert_eq!(
            update_hover_state(&mut state, target, 3.0, false, 9),
            HoverPhase::Waiting
        );
        assert_eq!(state.shown_since, None);
    }

    #[test]
    fn fit_image_size_keeps_aspect_and_never_upscales_small_images() {
        let wide = fit_image_size(egui::vec2(1600.0, 900.0), egui::vec2(420.0, 300.0));
        assert!((wide.x - 420.0).abs() < 0.01);
        assert!((wide.y - 236.25).abs() < 0.01);

        let tall = fit_image_size(egui::vec2(600.0, 1200.0), egui::vec2(420.0, 300.0));
        assert!((tall.x - 150.0).abs() < 0.01);
        assert!((tall.y - 300.0).abs() < 0.01);

        let small = fit_image_size(egui::vec2(64.0, 48.0), egui::vec2(420.0, 300.0));
        assert_eq!(small, egui::vec2(64.0, 48.0));
    }

    #[test]
    fn placement_prefers_above_falls_back_below_and_stays_in_viewport() {
        let viewport = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(800.0, 600.0));
        let anchor = egui::Rect::from_min_size(egui::pos2(100.0, 300.0), egui::vec2(220.0, 24.0));
        let layout = image_card_layout(
            anchor,
            egui::vec2(1600.0, 900.0),
            egui::Vec2::ZERO,
            viewport,
        );
        let card_rect = egui::Rect::from_min_size(layout.pos, layout.card_size);
        assert!(
            card_rect.bottom() <= anchor.top() - CARD_GAP + 0.01,
            "{card_rect:?}"
        );
        assert!((card_rect.left() - anchor.left()).abs() < 0.01);
        assert!(viewport.contains_rect(card_rect));
        assert!(layout.image_size.x <= MAX_IMAGE_WIDTH + 0.01);
        assert!(layout.image_size.y <= MAX_IMAGE_HEIGHT + 0.01);

        // 顶部贴边时改到下方。
        let top_anchor =
            egui::Rect::from_min_size(egui::pos2(100.0, 14.0), egui::vec2(220.0, 24.0));
        let below = box_card_layout(top_anchor, egui::vec2(180.0, 56.0), viewport);
        assert!(below.pos.y >= top_anchor.bottom() + CARD_GAP - 0.01);

        // 空间很矮时缩图、且宽高比不变、整卡仍在窗口内。
        let small_viewport =
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(360.0, 220.0));
        let cramped_anchor =
            egui::Rect::from_min_size(egui::pos2(40.0, 100.0), egui::vec2(200.0, 20.0));
        let cramped = image_card_layout(
            cramped_anchor,
            egui::vec2(1200.0, 1200.0),
            egui::vec2(80.0, 16.0),
            small_viewport,
        );
        let cramped_rect = egui::Rect::from_min_size(cramped.pos, cramped.card_size);
        assert!(
            small_viewport.contains_rect(cramped_rect),
            "{cramped_rect:?}"
        );
        assert!(cramped.image_size.x <= MAX_IMAGE_WIDTH);
        assert!(
            (cramped.image_size.x - cramped.image_size.y).abs() < 0.05,
            "正方形图缩放后仍应是正方形：{:?}",
            cramped.image_size
        );
    }

    fn tiny_texture(ctx: &egui::Context) -> egui::TextureHandle {
        ctx.load_texture(
            "test-image-hover",
            egui::ColorImage::from_rgba_unmultiplied([2, 2], &[255u8; 16]),
            egui::TextureOptions::LINEAR,
        )
    }

    #[test]
    fn cache_polls_completed_work_and_separates_stamp_and_page() {
        let ctx = egui::Context::default();
        let mut cache = PreviewCache::default();
        let k1 = key("images/a", 1, 10);
        assert!(matches!(cache.poll(&k1), CachePoll::Missing));

        let slot: LoadSlot = Arc::new(Mutex::new(None));
        let mut evicted = Vec::new();
        cache.insert_loading(k1.clone(), Arc::clone(&slot), &mut evicted);
        assert!(matches!(cache.poll(&k1), CachePoll::Loading));
        assert_eq!(cache.loading_count(), 1);

        slot.lock().unwrap().replace(Err("坏图".to_string()));
        assert!(matches!(cache.poll(&k1), CachePoll::Completed(Err(_))));
        cache.insert_failed(k1.clone(), "坏图".into(), &mut evicted);
        assert!(matches!(cache.poll(&k1), CachePoll::Failed(msg) if msg == "坏图"));
        assert_eq!(cache.loading_count(), 0);

        let k2 = key("images/a", 2, 10);
        assert!(
            matches!(cache.poll(&k2), CachePoll::Missing),
            "不同页码不共用缓存"
        );
        let k3 = key("images/a", 1, 11);
        assert!(
            matches!(cache.poll(&k3), CachePoll::Missing),
            "不同内容指纹不共用缓存"
        );

        // 放一张正常纹理进缓存，确认 Ready 复用同一份。
        let image = Arc::new(ReadyImage {
            texture: tiny_texture(&ctx),
            natural: egui::vec2(2.0, 2.0),
            is_pdf: false,
            actual_page: 1,
        });
        cache.insert_ready(k2.clone(), Arc::clone(&image), 16, &mut evicted);
        assert!(matches!(cache.poll(&k2), CachePoll::Ready(hit) if Arc::ptr_eq(&hit, &image)));
    }

    #[test]
    fn cache_evicts_least_recently_used_and_bounds_bytes() {
        let ctx = egui::Context::default();
        let mut cache = PreviewCache::default();
        let mut evicted = Vec::new();
        for i in 0..MAX_CACHE_ITEMS {
            cache.insert_loading(
                key(&format!("images/{i}"), 1, i as u64),
                Arc::new(Mutex::new(None)),
                &mut evicted,
            );
        }
        assert_eq!(cache.entries.len(), MAX_CACHE_ITEMS);
        // 碰一下最老的 key 让它变最新。
        assert!(matches!(
            cache.poll(&key("images/0", 1, 0)),
            CachePoll::Loading
        ));
        cache.insert_loading(
            key("images/new", 1, 999),
            Arc::new(Mutex::new(None)),
            &mut evicted,
        );
        assert_eq!(cache.entries.len(), MAX_CACHE_ITEMS);
        assert!(
            !cache.entries.contains_key(&key("images/1", 1, 1)),
            "次老的被淘汰"
        );
        assert!(
            cache.entries.contains_key(&key("images/0", 1, 0)),
            "刚碰过的保留"
        );
        assert_eq!(evicted.len(), 1);

        // 字节预算超限也会淘汰：两张各 20MiB 不能同时留。
        cache.entries.clear();
        evicted.clear();
        let big = Arc::new(ReadyImage {
            texture: tiny_texture(&ctx),
            natural: egui::vec2(2000.0, 2000.0),
            is_pdf: false,
            actual_page: 1,
        });
        let twenty_mib = 20 * 1024 * 1024;
        cache.insert_ready(
            key("images/big1", 1, 1),
            big.clone(),
            twenty_mib,
            &mut evicted,
        );
        cache.insert_ready(key("images/big2", 1, 1), big, twenty_mib, &mut evicted);
        assert_eq!(evicted.len(), 1);
        assert_eq!(cache.entries.len(), 1);
        assert!(cache.entries.contains_key(&key("images/big2", 1, 1)));
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([20, 40, 60, 255]),
        ))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("测试 PNG 编码");
        png
    }

    #[test]
    fn raster_decode_sizes_textures_and_reports_errors() {
        let png = png_bytes(1200, 100);
        let decoded = decode_raster(&png).expect("PNG 能解码");
        assert_eq!(
            decoded.natural,
            egui::vec2(1200.0, 100.0),
            "逻辑原尺寸不被纹理降采样改变"
        );
        assert_eq!(decoded.image.resolution()[0], 960);
        assert_eq!(decoded.image.resolution()[1], 80);
        assert!(!decoded.is_pdf);

        let err = decode_raster(b"not an image").expect_err("坏字节必须报错");
        assert!(err.contains("无法识别图片格式"), "{err}");
    }

    #[test]
    fn load_key_ignores_anchor_difference_for_same_page() {
        let base = make_load_key("images/__gw_hover_missing_9f27c1");
        let page1 = make_load_key("images/__gw_hover_missing_9f27c1#page=1");
        assert_eq!(base.base_src, "images/__gw_hover_missing_9f27c1");
        assert_eq!(base.page, 1);
        assert_eq!(page1.page, 1);
        assert_eq!(page1.stamp, base.stamp);
        let page3 = make_load_key("images/__gw_hover_missing_9f27c1#page=3");
        assert_eq!(page3.page, 3);
    }

    #[test]
    fn background_worker_reads_image_through_context_snapshot() {
        struct ResetDir;
        impl Drop for ResetDir {
            fn drop(&mut self) {
                crate::storage::set_test_config_dir(None);
            }
        }
        let dir = tempfile::tempdir().expect("临时目录");
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let _reset = ResetDir;
        let image_dir = crate::images::image_dir().expect("图片目录");
        std::fs::create_dir_all(&image_dir).expect("建图片目录");
        let name = "hover-probe-unittest.png";
        std::fs::write(image_dir.join(name), png_bytes(12, 8)).expect("写测试图片");

        let snapshot = WorkerContextSnapshot::capture();
        let key = LoadKey {
            base_src: format!("images/{name}"),
            page: 1,
            stamp: 0,
        };
        let worker = std::thread::spawn(move || {
            let _scope = snapshot.enter();
            load_decoded(&key)
        });
        let decoded = worker
            .join()
            .expect("后台线程不 panic")
            .expect("后台经快照读取本地图片成功");
        assert_eq!(decoded.natural, egui::vec2(12.0, 8.0));

        // 缺失资源在后台转成 Err，而不是 panic。
        let missing = LoadKey {
            base_src: "images/__gw_hover_missing_9f27c1".into(),
            page: 1,
            stamp: 0,
        };
        assert!(load_decoded(&missing).is_err());
    }
}
