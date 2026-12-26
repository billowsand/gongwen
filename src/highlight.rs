//! 审校区的 Markdown 语法高亮。
//!
//! 只做“看得清”这一件事：把结构性符号（`#`、`|`、`**`、区段标记）压成弱色，
//! 把真正要读的内容（标题、表格单元、待核实占位）提亮，让一屏文字有层次。
//! 另外给“锚点”——即在公文预览里点中的那一块——铺一层淡底，两栏对照时一眼能
//! 看出版式上的哪一段对应源码里的哪一段。
//! 高亮结果按（文本, 换行宽度, 锚点, 查找命中, 文类, 配色版本）缓存，正常编辑时每帧
//! 只需一次哈希；配色版本让切主题、换纸面之后的第一帧就重新上色，而不是等到下
//! 一次改字或挪光标。缓存里存的是 `LayoutJob` 而不是排好的 `Galley`，理由见
//! [`Cached`]。

use crate::models::{EditorFontFace, EditorFontScheme, EditorFontSlot};
use crate::{export, theme};
use eframe::egui::{
    self, Color32, FontId,
    text::{LayoutJob, TextFormat},
};
use std::{
    hash::{Hash, Hasher},
    ops::Range,
    sync::Arc,
};

/// 挂在 `GongwenApp` 上的高亮缓存。
#[derive(Default)]
pub struct MarkdownHighlighter {
    cache: Option<Cached>,
}

/// 一次排版的缓存。
///
/// 这里缓存的是把 Markdown 编译出来的 [`LayoutJob`]——费时的是解析与上色。排好
/// 的 `Galley` **必须每帧重新向 epaint 要一次**，不能自己攥着跨帧复用：galley 里
/// 每个字形记的是它在字形图集（font atlas）中的像素坐标，而 epaint 会整份重建
/// 图集——`Visuals::text_options` 变了，或者图集用满八成就重建，重建后旧坐标全部
/// 失效，画出来是缺字、糊成一片或串到别的字上。
///
/// 明暗主题互换恰好会改 `text_options`：egui 的深色 visuals 用另一条字形灰度曲线
/// （`FontColorTransferFunction::DARK_MODE_DEFAULT`），浅色用另一条。重建发生在
/// 切换的**下一帧**开头，所以在切换那一帧里做的任何作废（清缓存、给缓存键加配色
/// 版本号）都赶不上——下一帧缓存键原封不动地命中，返回的正是那份坐标已经失效的
/// galley。这就是「切明暗主题后 Markdown 编辑区不显示或显示混乱、鼠标点一下（改
/// 了光标行，缓存键跟着变）就恢复」的成因。
///
/// epaint 自己的 galley 缓存能正确识别重建，重新要一次只是一次哈希查表；拿回来的
/// `Arc` 指针没变就说明图集没动，后处理的成品可以接着用。
struct Cached {
    key: u64,
    width: u32,
    /// 字体图集代次。未换代时无需再向 epaint 送整份 LayoutJob 探测。
    font_epoch: u64,
    job: LayoutJob,
    /// epaint 上一次给出的 galley，仅用于指针判等。
    raw: Arc<egui::Galley>,
    /// 后处理（通用垂直居中 / 稿纸字面贴线）之后真正交给 `TextEdit` 的成品。
    galley: Arc<egui::Galley>,
}

/// 缓存键命中就复用 `LayoutJob`，但 galley 每帧都向 epaint 重新要一次。
fn cached_galley(
    slot: &mut Option<Cached>,
    ui: &egui::Ui,
    key: u64,
    width: u32,
    build: impl FnOnce() -> LayoutJob,
    post: impl FnOnce(&mut Arc<egui::Galley>),
) -> Arc<egui::Galley> {
    let font_epoch = crate::preview::memo::font_epoch(ui.ctx());
    if let Some(cached) = slot.as_mut()
        && cached.key == key
        && cached.width == width
    {
        if cached.font_epoch == font_epoch {
            return cached.galley.clone();
        }
        let raw = ui
            .ctx()
            .fonts_mut(|fonts| fonts.layout_job(cached.job.clone()));
        if !Arc::ptr_eq(&raw, &cached.raw) {
            // epaint 重排过：字形坐标换了一套，后处理也要照着新的那份重做。
            let mut galley = raw.clone();
            post(&mut galley);
            cached.raw = raw;
            cached.galley = galley;
        }
        cached.font_epoch = font_epoch;
        return cached.galley.clone();
    }
    let job = build();
    let raw = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job.clone()));
    let mut galley = raw.clone();
    post(&mut galley);
    *slot = Some(Cached {
        key,
        width,
        font_epoch,
        job,
        raw,
        galley: galley.clone(),
    });
    galley
}

impl MarkdownHighlighter {
    /// 供 `TextEdit::layouter` 调用：文本、宽度和锚点都没变时直接复用上一帧的排版。
    #[allow(clippy::too_many_arguments)]
    pub fn layout(
        &mut self,
        ui: &egui::Ui,
        text: &str,
        wrap_width: f32,
        base_size: f32,
        anchor: Option<&Range<usize>>,
        search_matches: &[Range<usize>],
        fonts: &EditorFontScheme,
        research: bool,
    ) -> Arc<egui::Galley> {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        anchor.hash(&mut hasher);
        search_matches.hash(&mut hasher);
        base_size.to_bits().hash(&mut hasher);
        fonts.hash(&mut hasher);
        research.hash(&mut hasher);
        theme::revision().hash(&mut hasher);
        let key = hasher.finish();
        cached_galley(
            &mut self.cache,
            ui,
            key,
            wrap_width.to_bits(),
            || {
                highlight(
                    text,
                    wrap_width,
                    base_size,
                    anchor,
                    search_matches,
                    fonts,
                    research,
                )
            },
            |galley| {
                align_editor_text(galley, theme::smartisan::manuscript_active());
            },
        )
    }

    /// 缓存当前的键，供测试断言「配色一变，键就变」。
    #[cfg(test)]
    fn cache_key(&self) -> Option<u64> {
        self.cache.as_ref().map(|cached| cached.key)
    }
}

/// 各字体在视觉行内垂直居中；稿纸模式另将加宽行距留在字面上方。
/// 字形与逻辑基线同步移动，主题只决定行距与是否贴稿纸横线。
fn align_editor_text(galley: &mut Arc<egui::Galley>, manuscript: bool) {
    let galley = Arc::make_mut(galley);
    for placed in &mut galley.rows {
        let row = Arc::make_mut(&mut placed.row);
        for glyph in &mut row.glyphs {
            // 由当前基线还原字体框顶边。显式 `line_height` 多出来的空间 egui 0.37
            // 起由它自己居中，这里只需在居中结果上再挪一次。
            let top = glyph.pos.y
                - glyph.font_face_ascent
                - 0.5 * (glyph.font_height - glyph.font_face_height);
            let offset = if manuscript {
                // 稿纸贴线：字框底边距行底留 2 像素。
                (row.size.y - glyph.font_height - 2.0 - top).max(0.0)
            } else {
                // 标题与 # 使用不同字体时，不能统一平移整行：按各自字面居中到
                // 实际视觉行（含软换行）。
                (row.size.y - glyph.font_height) * 0.5 - top
            };
            glyph.pos.y += offset;
            // 每个可见字形由四个顶点组成；空格没有网格。同步移动逻辑基线
            // 与可见字形，行框及查找 / 锚点底色仍保持原位。
            if !glyph.uv_rect.is_nothing() {
                let start = glyph.first_vertex as usize;
                for vertex in &mut row.visuals.mesh.vertices[start..start + 4] {
                    vertex.pos.y += offset;
                }
            }
        }
        row.visuals.mesh_bounds = row.visuals.mesh.calc_bounds();
    }
    galley.mesh_bounds = galley.rows.iter().fold(egui::Rect::NOTHING, |bounds, row| {
        bounds.union(row.visuals.mesh_bounds.translate(row.pos.to_vec2()))
    });
}

/// 空稿提示语的排版：与正文同一字面、同字号、同节距，只是整句一个颜色。
///
/// `TextEdit::hint_text` 那份提示固定按界面默认字体与行高排、贴行框顶端：既不吃
/// 编辑器字体方案，也不吃主题行距。正文调到 30 磅时提示还是 14 磅，看着像别人的字。
/// 这里借同一条 [`format`] 与 [`align_editor_text`]，排出来的提示语与真敲出来的
/// 字踩同一条基线，调用方只要把它落在正文原点即可。
pub(crate) fn placeholder_galley(
    ui: &egui::Ui,
    text: &str,
    wrap_width: f32,
    base_size: f32,
    scheme: &EditorFontScheme,
    color: Color32,
) -> Arc<egui::Galley> {
    let fonts = EditorFonts {
        base_size,
        scheme: *scheme,
    };
    let body = fonts.font(EditorFontSlot::Body, base_size);
    let mut job = LayoutJob {
        wrap: egui::text::TextWrapping {
            max_width: wrap_width,
            ..Default::default()
        },
        keep_trailing_whitespace: true,
        ..Default::default()
    };
    job.append(text, 0.0, format(body, color));
    let mut galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    align_editor_text(&mut galley, theme::smartisan::manuscript_active());
    galley
}

/// 编辑区默认行高相对字号的倍数：字号拉平后各行高度接近，行距略微放宽一点
/// 更透气，避免看着太挤。
const LINE_HEIGHT_RATIO: f32 = 1.35;

fn line_height_ratio() -> f32 {
    if theme::smartisan::active() {
        1.8
    } else {
        LINE_HEIGHT_RATIO
    }
}

fn format(font: FontId, color: Color32) -> TextFormat {
    let line_height = Some(font.size * line_height_ratio());
    TextFormat {
        font_id: font,
        color,
        line_height,
        ..Default::default()
    }
}

fn filled(font: FontId, color: Color32, background: Color32) -> TextFormat {
    let line_height = Some(font.size * line_height_ratio());
    TextFormat {
        font_id: font,
        color,
        background,
        line_height,
        ..Default::default()
    }
}

/// 把整篇 Markdown 编译成带颜色的 `LayoutJob`；普通查找命中铺黄色底，当前命中
/// （`anchor`）再盖一层强调底色。`base_size` 是源码编辑器正文基准字号（px）。
/// `research` 为真时额外认研究报告的 mdx 扩展标记（`{#id}`、`{@id}`、`[@key]`、
/// `[^id]:(内容)`）。
pub fn highlight(
    text: &str,
    wrap_width: f32,
    base_size: f32,
    anchor: Option<&Range<usize>>,
    search_matches: &[Range<usize>],
    scheme: &EditorFontScheme,
    research: bool,
) -> LayoutJob {
    // 源码模式默认用独立的编辑器字体族：用户在设置里选了编辑器字体就生效，
    // 没选时族内整份回退到界面字体，行为与之前的 Proportional 一致。设置里把
    // 某一处换成公文字面时，那一处改用与预览、导出同源的那支字体。
    let fonts = EditorFonts {
        base_size,
        scheme: *scheme,
    };
    let body = fonts.font(EditorFontSlot::Body, base_size);

    let mut job = LayoutJob {
        wrap: egui::text::TextWrapping {
            max_width: wrap_width,
            ..Default::default()
        },
        // 编辑器里空格要能看见，否则光标位置与所见不符。
        keep_trailing_whitespace: true,
        ..Default::default()
    };

    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            job.append("\n", 0.0, format(body.clone(), theme::md::body()));
        }
        highlight_line(&mut job, line, &fonts, research);
    }
    for range in search_matches {
        paint_range(&mut job, range, theme::md::search_bg());
    }
    if let Some(anchor) = anchor {
        // 当前命中（或预览点击锚点）最后绘制，以更醒目的强调色盖过普通命中。
        paint_range(&mut job, anchor, theme::md::anchor_bg());
    }
    job
}

/// 给 `anchor` 覆盖的字节铺底色。分段本来就首尾相接，这里只在边界处把跨界的
/// 那一段切开，保证 `LayoutJob` 的分段仍然完整覆盖原文。
///
/// 锚点是按点击当时的正文算出来的字节范围，正文一改就可能过期。越界或落在
/// 字符中间的锚点一律丢掉——不然分段会从半个汉字中间切开，epaint 排版时 panic。
fn paint_range(job: &mut LayoutJob, anchor: &Range<usize>, background: Color32) {
    if anchor.is_empty()
        || anchor.end > job.text.len()
        || !job.text.is_char_boundary(anchor.start)
        || !job.text.is_char_boundary(anchor.end)
    {
        return;
    }
    let mut sections = Vec::with_capacity(job.sections.len() + 2);
    for section in std::mem::take(&mut job.sections) {
        let (start, end) = (section.byte_range.start.0, section.byte_range.end.0);
        // 与锚点无交集的分段原样保留。
        if end <= anchor.start || anchor.end <= start {
            sections.push(section);
            continue;
        }
        for (piece_start, piece_end, inside) in [
            (start, end.min(anchor.start), false),
            (start.max(anchor.start), end.min(anchor.end), true),
            (start.max(anchor.end), end, false),
        ] {
            if piece_start >= piece_end {
                continue;
            }
            let mut piece = section.clone();
            piece.byte_range = egui::text::ByteIndex(piece_start)..egui::text::ByteIndex(piece_end);
            if inside {
                piece.format.background = background;
            }
            sections.push(piece);
        }
    }
    job.sections = sections;
}

/// 一次高亮里各处元素该用哪支字面。字号仍按编辑器基准字号走，
/// 换的只是字面——源码编辑器首先得好编辑，不是第二个预览。
#[derive(Clone, Copy)]
struct EditorFonts {
    base_size: f32,
    scheme: EditorFontScheme,
}

impl EditorFonts {
    /// 某处元素在给定字号下的字体。
    fn font(&self, slot: EditorFontSlot, size: f32) -> FontId {
        FontId::new(size, theme::editor_face_family(self.scheme.face(slot)))
    }

    /// 结构标记的字体。标记跟着它所修饰的那段一起放大，否则标题行的 `#`
    /// 会比标题矮一截，看着像掉了行。
    fn mark(&self, size: f32) -> FontId {
        self.font(EditorFontSlot::Mark, size)
    }

    /// `#` 的个数对应的标题槽位；六级以内都有归属。
    fn heading_slot(hashes: usize) -> EditorFontSlot {
        match hashes {
            1 => EditorFontSlot::Title,
            2 => EditorFontSlot::Heading1,
            3 => EditorFontSlot::Heading2,
            _ => EditorFontSlot::Heading3,
        }
    }
}

fn highlight_line(job: &mut LayoutJob, line: &str, fonts: &EditorFonts, research: bool) {
    let base_size = fonts.base_size;
    let body = fonts.font(EditorFontSlot::Body, base_size);
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        job.append(line, 0.0, format(body, theme::md::body()));
        return;
    }
    let indent = &line[..line.len() - trimmed.len()];
    if !indent.is_empty() {
        job.append(indent, 0.0, format(body.clone(), theme::md::body()));
    }

    // 区段标记 `<!-- 附件 -->` 与裸 HTML：整行弱化为注释色。
    if trimmed.starts_with("<!--") || trimmed.starts_with('<') {
        job.append(
            trimmed,
            0.0,
            filled(
                fonts.mark(base_size),
                theme::md::comment(),
                theme::md::comment_bg(),
            ),
        );
        return;
    }

    // 标题：`#` 标记弱化，标题文字按层级放大。
    let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
    if (1..=6).contains(&hashes)
        && trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(u8::is_ascii_whitespace)
    {
        // 层级主要靠字体（黑体/楷体/仿宋）和颜色区分，与正式预览
        // （`preview/layout.rs::heading_family`）一致；字号只留一点点提示，
        // 不再和正文拉开明显差距。
        let scale = match hashes {
            1 => 1.06,
            2 => 1.03,
            _ => 1.0,
        };
        let size = (base_size * scale).round();
        let font = fonts.font(EditorFonts::heading_slot(hashes), size);
        let color = match hashes {
            1 => theme::md::title(),
            2 => theme::md::heading2(),
            3 => theme::md::heading3(),
            _ => theme::md::heading(),
        };
        let split = hashes + 1;
        job.append(
            &trimmed[..split],
            0.0,
            format(fonts.mark(size), theme::md::marker()),
        );
        append_inline(
            job,
            &trimmed[split..],
            &format(font, color),
            fonts,
            research,
        );
        return;
    }

    // 表格：竖线压成浅色，分隔行整行弱化，单元格内容用独立的蓝灰色。
    if trimmed.contains('|') && trimmed.matches('|').count() >= 2 {
        if is_separator_row(trimmed) {
            job.append(
                trimmed,
                0.0,
                format(fonts.mark(base_size), theme::md::table_rule()),
            );
            return;
        }
        let cell = format(body.clone(), theme::md::table_cell());
        let pipe = format(fonts.mark(base_size), theme::md::table_pipe());
        for piece in trimmed.split_inclusive('|') {
            let (content, bar) = match piece.strip_suffix('|') {
                Some(content) => (content, true),
                None => (piece, false),
            };
            append_inline(job, content, &cell, fonts, research);
            if bar {
                job.append("|", 0.0, pipe.clone());
            }
        }
        return;
    }

    // 列表：项目符号用强调色，内容照常走行内规则。
    if let Some(rest) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
        job.append(
            &trimmed[..2],
            0.0,
            format(fonts.mark(base_size), theme::md::bullet()),
        );
        append_inline(job, rest, &format(body, theme::md::body()), fonts, research);
        return;
    }

    if let Some((_, rest)) = export::parse_ordered_item(trimmed) {
        // `rest` 是 `trimmed` 的后缀（解析时只去掉了行首的序号与点号），
        // 序号与内容的分界用长度差算，不用切片首地址相减。
        let split = trimmed.len() - rest.len();
        job.append(
            &trimmed[..split],
            0.0,
            format(fonts.mark(base_size), theme::md::bullet()),
        );
        append_inline(job, rest, &format(body, theme::md::body()), fonts, research);
        return;
    }

    append_inline(
        job,
        trimmed,
        &format(body, theme::md::body()),
        fonts,
        research,
    );
}

fn is_separator_row(line: &str) -> bool {
    crate::markdown_syntax::is_table_separator(line)
}

/// 行内规则：加粗、楷体强调、行内代码、`【待核实：…】`、中文引号；
/// `research` 为真时再认研究报告扩展标记。加粗与强调直接复用导出器全行配对
/// （经 `inline_char_spans` 只算一遍）得到的可见字符样式与来源字节区间，不再对
/// 每个后缀反复跑配对，因此 URL/公式/代码/转义内的标记不会被误上色，长行也不会 O(N²)。
fn append_inline(
    job: &mut LayoutJob,
    text: &str,
    base: &TextFormat,
    fonts: &EditorFonts,
    research: bool,
) {
    if text.is_empty() {
        return;
    }
    // 1. 非强调类行内标记（代码、待核实、引号、研报扩展标记）：保持整段原位置优先。
    let mut special_pieces: Vec<(Range<usize>, ChunkKind)> = Vec::new();
    let mut index = 0usize;
    while index < text.len() {
        let rest = &text[index..];
        let Some(span) = inline_span(rest, research) else {
            index += next_char_len(rest);
            continue;
        };
        let end = index + span.span_end;
        match span.kind {
            Inline::Code => {
                if span.open_len > 0 {
                    special_pieces.push((index..index + span.open_len, ChunkKind::Marker));
                }
                special_pieces.push((
                    index + span.open_len..index + span.content_end,
                    ChunkKind::Code,
                ));
                if span.content_end < span.span_end {
                    special_pieces.push((index + span.content_end..end, ChunkKind::Marker));
                }
            }
            other => special_pieces.push((index..end, ChunkKind::Special(other))),
        }
        index = end;
    }

    // 2. 强调与加粗：导出器逐个可见字符给出 bold/kai 与源码切片范围。相邻且源码连续、
    //    样式相同的字符合并成一段内容，之间的源码缝隙（被跳过的成对标记、反引号）
    //    全部作为标记段上色；落单未配对的星号本身是可见字符 atom，自然落回普通正文色。
    let atoms = export::inline_char_spans(text);
    let mut em_pieces: Vec<(Range<usize>, ChunkKind)> = Vec::new();
    let mut cursor = 0usize;
    let mut atom_index = 0usize;
    while atom_index < atoms.len() {
        let (source, _, bold, kai) = &atoms[atom_index];
        let start = source.start;
        if cursor < start {
            em_pieces.push((cursor..start, ChunkKind::Marker));
        }
        let mut end = source.end;
        let kai_only = *kai && !*bold;
        atom_index += 1;
        while atom_index < atoms.len() {
            let (next_source, _, next_bold, next_kai) = &atoms[atom_index];
            if next_source.start == end
                && *next_bold == *bold
                && (*next_kai && !*next_bold) == kai_only
            {
                end = next_source.end;
                atom_index += 1;
            } else {
                break;
            }
        }
        let kind = if *bold {
            ChunkKind::Styled(Inline::Strong)
        } else if kai_only {
            ChunkKind::Styled(Inline::Emphasis)
        } else {
            ChunkKind::Base
        };
        em_pieces.push((start..end, kind));
        cursor = end;
    }
    if cursor < text.len() {
        em_pieces.push((cursor..text.len(), ChunkKind::Marker));
    }

    // 3. 按所有边界切成交集小格：special 优先于强调段；相邻同格式小格合并后一次 append，
    //    保证严格按原顺序无缝覆盖 text，不重复也不漏字。
    let mut boundaries = vec![0usize, text.len()];
    for (range, _) in em_pieces.iter().chain(special_pieces.iter()) {
        boundaries.push(range.start);
        boundaries.push(range.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut pieces: Vec<(Range<usize>, ChunkKind)> = Vec::new();
    let (mut em_index, mut special_index) = (0usize, 0usize);
    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start == end {
            continue;
        }
        while em_index < em_pieces.len() && em_pieces[em_index].0.end <= start {
            em_index += 1;
        }
        while special_index < special_pieces.len() && special_pieces[special_index].0.end <= start {
            special_index += 1;
        }
        let from_special = special_pieces
            .get(special_index)
            .and_then(|(range, kind)| (range.start <= start && end <= range.end).then_some(*kind));
        let kind = from_special
            .or_else(|| {
                em_pieces.get(em_index).and_then(|(range, kind)| {
                    (range.start <= start && end <= range.end).then_some(*kind)
                })
            })
            .unwrap_or(ChunkKind::Base);
        if let Some(last) = pieces.last_mut()
            && last.0.end == start
            && last.1 == kind
        {
            last.0.end = end;
        } else {
            pieces.push((start..end, kind));
        }
    }

    for (range, kind) in pieces {
        job.append(&text[range.clone()], 0.0, chunk_format(kind, base, fonts));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChunkKind {
    Base,
    Marker,
    Styled(Inline),
    Code,
    Special(Inline),
}

fn chunk_format(kind: ChunkKind, base: &TextFormat, fonts: &EditorFonts) -> TextFormat {
    let font = base.font_id.clone();
    let mark_font = fonts.mark(font.size);
    match kind {
        ChunkKind::Base => base.clone(),
        ChunkKind::Marker => format(mark_font, theme::md::marker()),
        ChunkKind::Code => filled(mark_font, theme::md::code(), theme::md::comment_bg()),
        ChunkKind::Styled(Inline::Emphasis) => filled(
            FontId::new(font.size, theme::editor_face_family(EditorFontFace::Kaiti)),
            theme::md::strong(),
            theme::md::strong_bg(),
        ),
        ChunkKind::Styled(_) => filled(font, theme::md::strong(), theme::md::strong_bg()),
        ChunkKind::Special(kind) => {
            let (color, background) = match kind {
                Inline::Todo => (theme::md::todo(), theme::md::todo_bg()),
                Inline::Quoted => (theme::md::quoted(), Color32::TRANSPARENT),
                Inline::Label => (theme::md::marker(), Color32::TRANSPARENT),
                Inline::Crossref => (theme::accent(), Color32::TRANSPARENT),
                Inline::Citation => (theme::md::quoted(), Color32::TRANSPARENT),
                Inline::Footnote => (theme::md::code(), Color32::TRANSPARENT),
                Inline::Strong => (theme::md::strong(), theme::md::strong_bg()),
                Inline::Emphasis => (theme::md::strong(), theme::md::strong_bg()),
                Inline::Code => (theme::md::code(), theme::md::comment_bg()),
            };
            filled(font, color, background)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inline {
    Strong,
    /// 单个 `*` / `_` 包裹的楷体强调。
    Emphasis,
    Code,
    Todo,
    Quoted,
    /// 研究报告的行尾锚点 `{#id}`。
    Label,
    /// 研究报告的交叉引用 `{@id}`。
    Crossref,
    /// 研究报告的文献引用 `[@key]`、`[@a; @b]`。
    Citation,
    /// 研究报告的行内脚注 `[^id]:(内容)`。
    Footnote,
}

/// `rest` 开头那段非强调行内标记在 `rest` 中的位置。
struct Span {
    /// 起始标记的字节长度。
    open_len: usize,
    /// 内容结束（即结束标记开始）的字节位置。
    content_end: usize,
    /// 整段（含结束标记）的字节结束位置。
    span_end: usize,
    kind: Inline,
}

/// 判断 `rest` 是否以一段成对的非强调行内标记开头；标记必须闭合且内容非空。
/// 加粗与强调统一由 `append_inline` 的全行配对结果上色，这里不再单独猜测。
/// `research` 为真时额外认研究报告的 mdx 扩展标记（见 `research_span`）。
fn inline_span(rest: &str, research: bool) -> Option<Span> {
    const PAIRS: [(&str, &str, Inline); 3] = [
        ("`", "`", Inline::Code),
        ("【", "】", Inline::Todo),
        ("“", "”", Inline::Quoted),
    ];
    for (open, close, kind) in PAIRS {
        if !rest.starts_with(open) {
            continue;
        }
        let body = &rest[open.len()..];
        if let Some(offset) = body.find(close)
            && offset > 0
        {
            return Some(Span {
                open_len: open.len(),
                content_end: open.len() + offset,
                span_end: open.len() + offset + close.len(),
                kind,
            });
        }
    }
    if research {
        return research_span(rest);
    }
    None
}

/// 研究报告的 mdx 扩展标记：行尾锚点 `{#id}`、交叉引用 `{@id}`、文献引用
/// `[@key]` 与行内脚注 `[^id]:(内容)`。字符集与 `export::crossref` 的正则逐条
/// 对齐（那边靠 mdx 的契约测试兜底），这里手写扫描，不引入 regex。四类标记都
/// 整体一个样式，所以 `open_len` 置 0、`content_end` 指到段尾。
fn research_span(rest: &str) -> Option<Span> {
    let whole = |span_end, kind| {
        Some(Span {
            open_len: 0,
            content_end: span_end,
            span_end,
            kind,
        })
    };
    if rest.starts_with("{#") {
        return braced_id_end(rest, "{#", true).and_then(|end| whole(end, Inline::Label));
    }
    if rest.starts_with("{@") {
        return braced_id_end(rest, "{@", false).and_then(|end| whole(end, Inline::Crossref));
    }
    if rest.starts_with("[@") {
        return citation_end(rest).and_then(|end| whole(end, Inline::Citation));
    }
    if rest.starts_with("[^") {
        return footnote_end(rest).and_then(|end| whole(end, Inline::Footnote));
    }
    None
}

/// `{#id}` 与 `{@id}` 共用的骨架：`open` + id + `}`，id 是 `[A-Za-z][\w:.-]*`
/// （`\w` 按 Unicode 字母数字加下划线理解，与 regex 默认行为一致）。
/// `line_end` 为真时还要求 `}` 之后只剩空白——锚点只认行尾写法，行中间的
/// `{#…}` 在解析器眼里只是普通文字，不该上色。返回整段的字节结束位置。
fn braced_id_end(rest: &str, open: &str, line_end: bool) -> Option<usize> {
    let body = rest.strip_prefix(open)?;
    let mut chars = body.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut id_len = first.len_utf8();
    for (index, ch) in chars {
        if ch.is_alphanumeric() || matches!(ch, '_' | ':' | '.' | '-') {
            id_len = index + ch.len_utf8();
        } else {
            break;
        }
    }
    let after = body[id_len..].strip_prefix('}')?;
    if line_end && !after.trim().is_empty() {
        return None;
    }
    Some(rest.len() - after.len())
}

/// 文献引用 `[@key]`、`[@a; @b]`：key 是 `[^\s@;,\[\]{}\\]+`，分号分隔多键，
/// 分号两侧允许空白。返回整段的字节结束位置。
fn citation_end(rest: &str) -> Option<usize> {
    let mut body = rest.strip_prefix('[')?;
    loop {
        body = body.strip_prefix('@')?;
        let key_len = body
            .find(|ch: char| {
                ch.is_whitespace() || matches!(ch, '@' | ';' | ',' | '[' | ']' | '{' | '}' | '\\')
            })
            .unwrap_or(body.len());
        if key_len == 0 {
            return None;
        }
        let trimmed = body[key_len..].trim_start();
        body = match trimmed.strip_prefix(';') {
            Some(next) => next.trim_start(),
            None => {
                let after = trimmed.strip_prefix(']')?;
                return Some(rest.len() - after.len());
            }
        };
    }
}

/// 行内脚注 `[^id]:(内容)`：id 是 `]` 以外的任意非空串，冒号兼容全角 `：`；
/// 括号要么一对半角、要么一对全角，内容里不能再出现同种闭括号（不支持嵌套，
/// 第一个闭括号收尾）。裸 `[^id]` 不带 `:(…)` 不匹配。返回整段的字节结束位置。
fn footnote_end(rest: &str) -> Option<usize> {
    let body = rest.strip_prefix("[^")?;
    let id_len = body.find(']')?;
    if id_len == 0 {
        return None;
    }
    let after_id = &body[id_len + ']'.len_utf8()..];
    let after_colon = after_id
        .strip_prefix(':')
        .or_else(|| after_id.strip_prefix('：'))?;
    let (open, close) = match after_colon.chars().next() {
        Some('(') => ('(', ')'),
        Some('（') => ('（', '）'),
        _ => return None,
    };
    let content = &after_colon[open.len_utf8()..];
    let content_len = content.find(close)?;
    // content 从开括号之后起算，所以差值里已含开括号，只补内容与闭括号。
    Some(rest.len() - content.len() + content_len + close.len_utf8())
}

fn next_char_len(rest: &str) -> usize {
    rest.chars().next().map_or(1, char::len_utf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sections(text: &str) -> Vec<(String, Color32)> {
        sections_with(text, false)
    }

    /// 研究报告文类下的分段：扩展标记（`{#id}`、`{@id}` 等）只在此时上色。
    fn research_sections(text: &str) -> Vec<(String, Color32)> {
        sections_with(text, true)
    }

    fn sections_with(text: &str, research: bool) -> Vec<(String, Color32)> {
        let job = highlight(
            text,
            400.0,
            14.0,
            None,
            &[],
            &EditorFontScheme::default(),
            research,
        );
        job.sections
            .iter()
            .map(|section| {
                (
                    job.text[section.byte_range.start.0..section.byte_range.end.0].to_string(),
                    section.format.color,
                )
            })
            .collect()
    }

    /// 任何输入下 `LayoutJob` 的分段都必须首尾相接、完整覆盖原文，
    /// 否则 egui 会 panic 或错位。
    fn assert_covers(text: &str) {
        assert_covers_with(text, None);
    }

    fn assert_covers_with(text: &str, anchor: Option<&Range<usize>>) {
        let job = highlight(
            text,
            400.0,
            14.0,
            anchor,
            &[],
            &EditorFontScheme::default(),
            false,
        );
        assert_eq!(job.text, text);
        let mut cursor = 0usize;
        for section in &job.sections {
            assert_eq!(section.byte_range.start.0, cursor);
            cursor = section.byte_range.end.0;
            // 分段从半个汉字中间切开会让 epaint 在排版时 panic。
            assert!(
                job.text.is_char_boundary(cursor),
                "分段边界 {cursor} 落在了字符中间"
            );
        }
        assert_eq!(cursor, job.text.len());
    }

    /// 锚点覆盖到的字节铺底色，其余不动；分段切开后仍要完整覆盖原文。
    #[test]
    fn anchor_tints_exactly_the_requested_bytes() {
        let text = "# 标题\n\n第一段。\n\n第二段。\n";
        let anchor = text.find("第一段。").expect("样例里有第一段")..;
        let anchor = anchor.start..anchor.start + "第一段。".len();
        let job = highlight(
            text,
            400.0,
            14.0,
            Some(&anchor),
            &[],
            &EditorFontScheme::default(),
            false,
        );

        for section in &job.sections {
            let (start, end) = (section.byte_range.start.0, section.byte_range.end.0);
            let inside = anchor.start <= start && end <= anchor.end;
            assert_eq!(
                section.format.background == theme::md::anchor_bg(),
                inside,
                "分段 {:?} 的底色与是否落在锚点内不符",
                &text[start..end]
            );
        }
    }

    /// 锚点落在任意字节位置都不能破坏分段：改完稿的旧锚点可能越界，也可能正好
    /// 指到某个汉字的中间，这两种都得安静地丢掉而不是把排版搞崩。
    #[test]
    fn anchor_never_breaks_section_coverage() {
        let text = "# 标题\n\n正文**加粗**（括号）。\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        for start in 0..text.len() + 4 {
            for end in [start, start + 1, start + 7, text.len(), text.len() + 8] {
                assert_covers_with(text, Some(&(start..end)));
            }
        }
    }

    #[test]
    fn search_matches_are_tinted_and_current_match_wins() {
        let text = "重点与重点";
        let matches = vec![0.."重点".len(), "重点与".len()..text.len()];
        let current = matches[1].clone();
        let job = highlight(
            text,
            400.0,
            14.0,
            Some(&current),
            &matches,
            &EditorFontScheme::default(),
            false,
        );
        assert!(job.sections.iter().any(|section| {
            section.byte_range.start.0 == matches[0].start
                && section.format.background == theme::md::search_bg()
        }));
        assert!(job.sections.iter().any(|section| {
            section.byte_range.start.0 == current.start
                && section.format.background == theme::md::anchor_bg()
        }));
    }

    #[test]
    fn headings_dim_the_hashes_and_color_the_text_by_level() {
        let second = sections("## 二级标题");
        assert_eq!(second[0], ("## ".to_string(), theme::md::marker()));
        assert_eq!(second[1], ("二级标题".to_string(), theme::md::heading2()));
        let third = sections("### 三级标题");
        assert_eq!(third[0], ("### ".to_string(), theme::md::marker()));
        assert_eq!(third[1], ("三级标题".to_string(), theme::md::heading3()));
        let fourth = sections("#### 四级标题");
        assert_eq!(fourth[0], ("#### ".to_string(), theme::md::marker()));
        assert_eq!(fourth[1], ("四级标题".to_string(), theme::md::heading()));
    }

    /// 通用居中与稿纸贴线均覆盖三种字体方案、大小字号及窄栏软换行。
    #[test]
    fn editor_mixed_fonts_align_in_both_modes_after_wrapping() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            for preset in crate::models::EditorFontPreset::ALL {
                for (manuscript, ratio) in [(false, 1.35), (false, 1.8), (true, 1.8)] {
                    for size in [18.0, 30.0] {
                        for width in [160.0, 600.0] {
                            let mut job = editor_sample_job(size, width, ratio, &preset.scheme());
                            // 查找底色也要保留整行高度。
                            job.sections[1].format.background = Color32::YELLOW;
                            let raw = ui.fonts_mut(|fonts| fonts.layout_job(job));
                            let mut aligned = raw.clone();
                            align_editor_text(&mut aligned, manuscript);
                            assert_eq!(raw.rect, aligned.rect);
                            let mut margins = Vec::new();
                            for (before, after) in raw.rows.iter().zip(&aligned.rows) {
                                assert_eq!(before.pos, after.pos);
                                assert_eq!(before.size, after.size);
                                let backgrounds = before.visuals.glyph_vertex_range.start;
                                assert_eq!(
                                    before.visuals.mesh.vertices[..backgrounds],
                                    after.visuals.mesh.vertices[..backgrounds]
                                );
                                for (old, glyph) in before.glyphs.iter().zip(&after.glyphs) {
                                    assert_eq!(old.pos.x, glyph.pos.x);
                                    let top = glyph.pos.y
                                        - glyph.font_face_ascent
                                        - 0.5 * (glyph.font_height - glyph.font_face_height);
                                    if !manuscript {
                                        let center = top + glyph.font_height * 0.5;
                                        assert!((center - after.size.y * 0.5).abs() < 0.001);
                                        margins.push(center);
                                    } else if glyph.line_height > glyph.font_height + 2.0 {
                                        let margin = after.size.y - top - glyph.font_height;
                                        assert!(
                                            (margin - 2.0).abs() <= 0.6,
                                            "{}: {margin}",
                                            glyph.chr
                                        );
                                        margins.push(margin);
                                    }
                                    if !glyph.uv_rect.is_nothing() {
                                        let start = glyph.first_vertex as usize;
                                        for index in start..start + 4 {
                                            let delta = after.visuals.mesh.vertices[index].pos
                                                - before.visuals.mesh.vertices[index].pos;
                                            assert!(
                                                (delta.y - (glyph.pos.y - old.pos.y)).abs() < 0.001
                                            );
                                            assert_eq!(delta.x, 0.0);
                                        }
                                    }
                                }
                            }
                            assert!(!margins.is_empty());
                        }
                    }
                }
            }
        });
    }

    /// 从编辑器实际入口检查后处理及缓存，防止修复再次被限定到某个主题。
    #[test]
    fn editor_layout_always_applies_alignment_and_caches_it() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let mut highlighter = MarkdownHighlighter::default();
        let scheme = crate::models::EditorFontPreset::Official.scheme();
        crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let text = "## 标题与标记\n正文";
            let actual = highlighter.layout(ui, text, 400.0, 30.0, None, &[], &scheme, false);
            let cached = highlighter.layout(ui, text, 400.0, 30.0, None, &[], &scheme, false);
            assert!(Arc::ptr_eq(&actual, &cached));
            let mut expected = ui.fonts_mut(|fonts| {
                fonts.layout_job(highlight(text, 400.0, 30.0, None, &[], &scheme, false))
            });
            align_editor_text(&mut expected, theme::smartisan::manuscript_active());
            for (actual, expected) in actual.rows.iter().zip(&expected.rows) {
                assert_eq!(actual.glyphs, expected.glyphs);
                assert_eq!(actual.visuals.mesh.vertices, expected.visuals.mesh.vertices);
            }
        });
    }

    fn editor_sample_job(
        size: f32,
        width: f32,
        ratio: f32,
        scheme: &EditorFontScheme,
    ) -> LayoutJob {
        let mut job = highlight(
            "# 关于开展工作的通知\n## 什么是推理框架\n正文与 DeepInfer 混排。\n### 同样的算力多干活\n#### 主要特点\n##### 工作安排\n###### 注意事项",
            width,
            size,
            None,
            &[],
            scheme,
            false,
        );
        // 不切全局主题，避免并行测试相互影响。
        for section in &mut job.sections {
            section.format.line_height = Some(section.format.font_id.size * ratio);
        }
        job
    }

    #[test]
    #[ignore = "生成所有主题的编辑器标题对齐样张"]
    fn editor_heading_samples() {
        for name in crate::models::ThemeName::ALL {
            let palette = theme::by_name(name);
            let manuscript = name == crate::models::ThemeName::Smartisan;
            let ratio = if manuscript { 1.8 } else { 1.35 };
            let ctx = egui::Context::default();
            theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
            let size = egui::vec2(760.0, 470.0);
            let mut canvas = crate::ui_snapshot::Canvas::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    let mut job = editor_sample_job(
                        30.0,
                        700.0,
                        ratio,
                        &crate::models::EditorFontPreset::Official.scheme(),
                    );
                    // 只替换色板，不切全局主题，样张可与其它测试并行。
                    for section in &mut job.sections {
                        let color = section.format.color;
                        section.format.color = if color == theme::md::marker() {
                            palette.md.marker
                        } else if color == theme::md::title() {
                            palette.md.title
                        } else if color == theme::md::heading2() {
                            palette.md.heading2
                        } else if color == theme::md::heading3() {
                            palette.md.heading3
                        } else if color == theme::md::heading() {
                            palette.md.heading
                        } else {
                            palette.md.body
                        };
                    }
                    let mut galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    align_editor_text(&mut galley, manuscript);
                    let origin = egui::pos2(20.0, 20.0);
                    if manuscript {
                        for row in &galley.rows {
                            let y = origin.y + row.pos.y + row.size.y;
                            ui.painter().line_segment(
                                [egui::pos2(10.0, y), egui::pos2(750.0, y)],
                                egui::Stroke::new(0.6, Color32::from_rgb(237, 227, 214)),
                            );
                        }
                    }
                    ui.painter().galley(origin, galley, theme::text());
                },
            );
            let path = std::path::PathBuf::from(format!("tmp/editor-headings-{name:?}.png"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            canvas.render(&ctx, output, size, palette.surface, &path);
        }
    }

    /// 生成六套固定主题的 Markdown 配色样张，供目视核对标题层级、行内样式与表格。
    #[test]
    #[ignore = "生成所有固定主题的 Markdown 配色样张"]
    fn markdown_palette_samples() {
        use crate::models::{EditorFontScheme, FontConfig, ThemeName};
        use crate::theme;

        let sample = "\
# 年度工作总结

## 总体情况

### 主要做法

#### 具体措施

正文用于对照阅读，**加粗重点**、`行内代码`、“引文内容”、【待核实：责任人】。

- 列表项一
- 列表项二

1. 第一项
2. 第二项

| 指标 | 数值 |
| --- | --- |
| 完成率 | 98% |

<!-- [正文] -->
";
        for name in ThemeName::ALL {
            let ctx = egui::Context::default();
            theme::set_current(name);
            theme::configure_icons(&ctx);
            theme::configure_fonts(&ctx, &FontConfig::default());
            theme::configure_style(&ctx);
            let palette = theme::current();
            let size = egui::vec2(840.0, 960.0);
            let mut canvas = crate::ui_snapshot::Canvas::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    let job = highlight(
                        sample,
                        760.0,
                        22.0,
                        None,
                        &[],
                        &EditorFontScheme::default(),
                        false,
                    );
                    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    ui.painter()
                        .galley(egui::pos2(24.0, 24.0), galley, theme::text());
                },
            );
            let path = std::path::PathBuf::from(format!("tmp/md-palette-{name:?}.png"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            canvas.render(&ctx, output, size, palette.surface, &path);
        }
        theme::set_current(ThemeName::MoonWhite);
    }

    #[test]
    fn document_title_uses_the_accent_color() {
        let sections = sections("# 关于开展工作的函");
        assert_eq!(sections[1].1, theme::md::title());
    }

    #[test]
    fn markdown_source_uses_the_editor_font_family() {
        let job = highlight(
            "正文 **重点**",
            400.0,
            14.0,
            None,
            &[],
            &EditorFontScheme::default(),
            false,
        );
        // 源码模式走独立的编辑器字体族；族内回退链在 configure_fonts 里拼好。
        let expected = egui::FontFamily::Name(theme::EDITOR_FONT_FAMILY.into());
        assert!(
            job.sections
                .iter()
                .all(|section| section.format.font_id.family == expected)
        );
    }

    #[test]
    fn strong_marks_are_dimmed_and_content_is_highlighted() {
        let sections = sections("这是**重点**内容");
        let colors = sections.iter().map(|(_, color)| *color).collect::<Vec<_>>();
        assert!(colors.contains(&theme::md::strong()));
        assert_eq!(sections[1], ("**".to_string(), theme::md::marker()));
    }

    #[test]
    fn emphasis_marks_are_dimmed_and_content_uses_kai_highlight() {
        let job = highlight(
            "正文*重点*与_要点_。",
            400.0,
            14.0,
            None,
            &[],
            &EditorFontScheme::default(),
            false,
        );
        let piece = |needle: &str| {
            job.sections
                .iter()
                .find(|section| {
                    &job.text[section.byte_range.start.0..section.byte_range.end.0] == needle
                })
                .unwrap_or_else(|| panic!("缺少分段 {needle:?}"))
        };
        for marker in ["*", "_"] {
            assert_eq!(piece(marker).format.color, theme::md::marker());
        }
        for content in ["重点", "要点"] {
            let section = piece(content);
            assert_eq!(
                section.format.font_id.family,
                theme::editor_face_family(EditorFontFace::Kaiti)
            );
            assert_eq!(section.format.font_id.size, 14.0);
            assert_eq!(section.format.color, theme::md::strong());
            assert_eq!(section.format.background, theme::md::strong_bg());
        }
        // 研究报告文类同样高亮并换楷体。
        let report = highlight(
            "报告*强调*与_要点_。",
            400.0,
            14.0,
            None,
            &[],
            &EditorFontScheme::default(),
            true,
        );
        for content in ["强调", "要点"] {
            let section = report
                .sections
                .iter()
                .find(|section| {
                    &report.text[section.byte_range.start.0..section.byte_range.end.0] == content
                })
                .unwrap();
            assert_eq!(
                section.format.font_id.family,
                theme::editor_face_family(EditorFontFace::Kaiti)
            );
        }
    }

    #[test]
    fn editor_emphasis_rules_match_the_exporter() {
        let job = highlight(
            "字段 file_name 与 `*代码*` 以及 *未闭合 2 * 3 * 4。",
            400.0,
            14.0,
            None,
            &[],
            &EditorFontScheme::default(),
            false,
        );
        assert!(
            job.sections.iter().all(|section| {
                section.format.font_id.family != theme::editor_face_family(EditorFontFace::Kaiti)
            }),
            "不该把代码、snake_case 或未闭合标记排成楷体"
        );
        // 转义的字面标记同样不触发楷体。
        let escaped = highlight(
            r"\*字面\* 与 \_下划线\_",
            400.0,
            14.0,
            None,
            &[],
            &EditorFontScheme::default(),
            false,
        );
        assert!(escaped.sections.iter().all(|section| {
            section.format.font_id.family != theme::editor_face_family(EditorFontFace::Kaiti)
        }));
    }

    #[test]
    fn placeholders_and_quotes_keep_their_brackets() {
        let sections = sections("【待核实：文号】与“规范”");
        assert_eq!(
            sections[0],
            ("【待核实：文号】".to_string(), theme::md::todo())
        );
        assert!(
            sections
                .iter()
                .any(|(text, color)| text == "“规范”" && *color == theme::md::quoted())
        );
    }

    /// 研究报告的行尾锚点 `{#id}`：整段压成标记弱色；只认行尾写法，行中间的
    /// `{#…}` 与解析器一样按普通文字处理。
    #[test]
    fn research_label_dims_only_at_line_end() {
        let at_end = research_sections("## 研究背景 {#chap:bg}");
        assert_eq!(
            at_end.last().expect("锚点分段"),
            &("{#chap:bg}".to_string(), theme::md::marker())
        );

        let mid_line = research_sections("正文 {#chap:bg} 还有字");
        let middle = mid_line
            .iter()
            .find(|(text, _)| text.contains("{#chap:bg}"))
            .expect("行中锚点仍在分段里");
        assert_eq!(middle.1, theme::md::body(), "行中的 {{#…}} 不该上色");
    }

    /// 交叉引用 `{@id}` 整段用强调色（印出来是编号，性质接近链接）。
    #[test]
    fn research_crossref_uses_the_accent_color() {
        let sections = research_sections("见第{@chap:bg}章、表{@tbl:t}。");
        for mark in ["{@chap:bg}", "{@tbl:t}"] {
            assert!(
                sections
                    .iter()
                    .any(|(text, color)| text == mark && *color == theme::accent()),
                "{mark} 应整段强调色：{sections:?}"
            );
        }
    }

    /// 文献引用 `[@key]` 与分号多键 `[@a; @b]` 各整段一个样式；残缺的 `[@]`、
    /// `[@a` 不上色。
    #[test]
    fn research_citation_colors_single_and_multi_keys() {
        let colored = research_sections("综述[@wang2020]与[@wang2020; @li2021]。");
        for mark in ["[@wang2020]", "[@wang2020; @li2021]"] {
            assert!(
                colored
                    .iter()
                    .any(|(text, color)| text == mark && *color == theme::md::quoted()),
                "{mark} 应整段上色：{colored:?}"
            );
        }

        let broken = research_sections("残缺的 [@] 与 [@a 保持正文色");
        assert!(
            broken.iter().all(|(_, color)| *color == theme::md::body()),
            "残缺的引用键不该上色：{broken:?}"
        );
    }

    /// 行内脚注 `[^id]:(内容)`：整个标记（含内容）一个样式，冒号与括号兼容
    /// 全角；裸 `[^id]` 不带 `:(…)` 不匹配。
    #[test]
    fn research_footnote_accepts_fullwidth_colon_and_parens() {
        let colored = research_sections("脚注[^n1]:(详见附录)与[^n2]：（再注）收尾。");
        for mark in ["[^n1]:(详见附录)", "[^n2]：（再注）"] {
            assert!(
                colored
                    .iter()
                    .any(|(text, color)| text == mark && *color == theme::md::code()),
                "{mark} 应整段上色：{colored:?}"
            );
        }

        let bare = research_sections("裸脚注 [^n3] 保持正文色");
        assert!(
            bare.iter().all(|(_, color)| *color == theme::md::body()),
            "裸 [^id] 不该上色：{bare:?}"
        );
    }

    /// 非研究报告里这些扩展标记只是普通文字：四种标记一个都不上色。
    #[test]
    fn research_marks_stay_plain_outside_research_reports() {
        let plain = sections("见第{@chap:bg}章 [@wang2020]，脚注[^n]:(详见附录)。");
        assert!(
            plain.iter().all(|(_, color)| *color == theme::md::body()),
            "非研究报告不该给扩展标记上色：{plain:?}"
        );
        // 标题行里也一样：锚点不被认出，跟着标题文字一起走标题色。
        let heading = sections("## 研究背景 {#chap:bg}");
        assert_eq!(
            heading.last().expect("标题分段"),
            &("研究背景 {#chap:bg}".to_string(), theme::md::heading2())
        );
    }

    /// 扩展标记切开分段后仍要完整覆盖原文，边界不能落在字符中间。
    #[test]
    fn research_marks_keep_section_coverage() {
        let text = "## 研究背景 {#chap:bg}\n\n见第{@chap:bg}章 [@a; @b]，脚注[^n]:(注)\
            与[^m]：（全角）。孤立的 {#x} 行中与 [@] 与 [^k] 不成形。";
        let job = highlight(
            text,
            400.0,
            14.0,
            None,
            &[],
            &EditorFontScheme::default(),
            true,
        );
        assert_eq!(job.text, text);
        let mut cursor = 0usize;
        for section in &job.sections {
            assert_eq!(section.byte_range.start.0, cursor);
            cursor = section.byte_range.end.0;
            assert!(job.text.is_char_boundary(cursor));
        }
        assert_eq!(cursor, job.text.len());
    }

    #[test]
    fn table_rows_split_pipes_from_cells() {
        let sections = sections("| 姓名 | 电话 |");
        assert!(
            sections
                .iter()
                .any(|(text, color)| text == "|" && *color == theme::md::table_pipe())
        );
        assert!(
            sections
                .iter()
                .any(|(_, color)| *color == theme::md::table_cell())
        );
    }

    #[test]
    fn separator_rows_are_dimmed_as_a_whole() {
        let sections = sections("|---|---|");
        assert_eq!(sections[0].1, theme::md::table_rule());
    }

    #[test]
    fn section_markers_render_as_comments() {
        let sections = sections("<!-- 附件 -->");
        assert_eq!(sections[0].1, theme::md::comment());
    }

    #[test]
    fn sections_always_cover_the_whole_text() {
        assert_covers("");
        assert_covers("\n\n");
        assert_covers(
            "# 标题\n\n正文**加粗**（括号）。\n\n- 列表\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
        );
        assert_covers("孤立的 ** 与 【 与 “ 不成对");
        assert_covers("中文**加粗**混排 ASCII `code` 与【待核实：日期】");
    }

    /// 每段文字用的字体族，供字面方案的用例断言。
    fn families(text: &str, scheme: &EditorFontScheme) -> Vec<(String, egui::FontFamily)> {
        let job = highlight(text, 400.0, 14.0, None, &[], scheme, false);
        job.sections
            .iter()
            .map(|section| {
                (
                    job.text[section.byte_range.start.0..section.byte_range.end.0].to_string(),
                    section.format.font_id.family.clone(),
                )
            })
            .collect()
    }

    /// 某段文字用的字体族；`text` 必须在结果里唯一出现一次。
    fn family_of(sections: &[(String, egui::FontFamily)], needle: &str) -> egui::FontFamily {
        // 相邻同格式的分段会被 `LayoutJob` 合并，正文段前的换行因此常常粘在
        // 正文头上；比对时把它剥掉。
        let mut hit = sections
            .iter()
            .filter(|(piece, _)| piece.trim_start_matches('\n') == needle);
        let (_, family) = hit.next().unwrap_or_else(|| {
            panic!("没有找到分段 {needle:?}：{sections:?}");
        });
        assert!(hit.next().is_none(), "分段 {needle:?} 出现了不止一次");
        family.clone()
    }

    const SAMPLE: &str = "# 关于加强某项工作的通知\n## 一、总体要求\n### （一）指导思想\n#### 1. 基本原则\n各地各校要按期报送。";

    /// 默认方案就是加入这项设置之前的样子：六处全用编辑器字体。
    #[test]
    fn the_default_scheme_keeps_everything_on_the_editor_font() {
        let editor = theme::editor_face_family(crate::models::EditorFontFace::Editor);
        for (piece, family) in families(SAMPLE, &EditorFontScheme::default()) {
            assert_eq!(family, editor, "默认方案下 {piece:?} 不该换字面");
        }
    }

    /// 「与公文一致」：`#` 小标宋、`##` 黑体、`###` 楷体，其余仿宋，
    /// 而只在源码里出现的 `#` 标记仍留在编辑器字体上，方便一眼认出。
    #[test]
    fn the_official_preset_maps_each_level_to_its_document_face() {
        use crate::models::{EditorFontFace, EditorFontPreset};
        let scheme = EditorFontPreset::Official.scheme();
        let sections = families(SAMPLE, &scheme);
        for (needle, face) in [
            ("关于加强某项工作的通知", EditorFontFace::Biaosong),
            ("一、总体要求", EditorFontFace::Heiti),
            ("（一）指导思想", EditorFontFace::Kaiti),
            ("1. 基本原则", EditorFontFace::Fangsong),
            ("各地各校要按期报送。", EditorFontFace::Fangsong),
        ] {
            assert_eq!(
                family_of(&sections, needle),
                theme::editor_face_family(face),
                "{needle:?} 应当排成{}",
                face.label()
            );
        }
        let editor = theme::editor_face_family(EditorFontFace::Editor);
        for marker in ["# ", "## ", "### ", "#### "] {
            assert_eq!(
                family_of(&sections, marker),
                editor,
                "{marker:?} 是源码里才有的标记，应留在编辑器字体上"
            );
        }
    }

    /// 「标题随公文」只换标题：正文仍是编辑器字体，长段落照旧好编辑。
    #[test]
    fn the_heading_preset_leaves_the_body_on_the_editor_font() {
        use crate::models::{EditorFontFace, EditorFontPreset};
        let sections = families(SAMPLE, &EditorFontPreset::OfficialHeadings.scheme());
        assert_eq!(
            family_of(&sections, "关于加强某项工作的通知"),
            theme::editor_face_family(EditorFontFace::Biaosong)
        );
        assert_eq!(
            family_of(&sections, "各地各校要按期报送。"),
            theme::editor_face_family(EditorFontFace::Editor)
        );
    }

    /// 换字面也要让缓存失效，否则和切主题一样会停在上一套字体上。
    #[test]
    fn changing_the_font_scheme_changes_the_cache_key() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let mut highlighter = MarkdownHighlighter::default();
        let mut key_with = |scheme: &EditorFontScheme| {
            let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
                highlighter.layout(ui, SAMPLE, 400.0, 14.0, None, &[], scheme, false);
            });
            highlighter.cache_key()
        };
        let editor = key_with(&EditorFontScheme::default());
        let official = key_with(&crate::models::EditorFontPreset::Official.scheme());
        assert_ne!(editor, official, "换了字面方案就得重新排版");
    }

    /// 高亮分段必须与导出器全行配对一致，且分段始终无缝覆盖原文。
    fn styled_sections(text: &str) -> Vec<(String, egui::FontFamily, Color32, Color32)> {
        let job = highlight(
            text,
            400.0,
            14.0,
            None,
            &[],
            &EditorFontScheme::default(),
            false,
        );
        assert_eq!(job.text, text);
        let mut cursor = 0usize;
        for section in &job.sections {
            assert_eq!(section.byte_range.start.0, cursor, "{text} 分段必须连续");
            cursor = section.byte_range.end.0;
            assert!(job.text.is_char_boundary(cursor));
        }
        assert_eq!(cursor, text.len());
        job.sections
            .iter()
            .map(|section| {
                (
                    job.text[section.byte_range.start.0..section.byte_range.end.0].to_string(),
                    section.format.font_id.family.clone(),
                    section.format.color,
                    section.format.background,
                )
            })
            .collect()
    }

    #[test]
    fn underscore_next_to_identifier_and_after_it_is_not_paired_across() {
        let text = "file_name 与 _要点_";
        let sections = styled_sections(text);
        assert_eq!(crate::export::plain_text(text), "file_name 与 要点");
        assert_eq!(sections.len(), 4, "{sections:?}");
        assert_eq!(sections[0].0, "file_name 与 ");
        assert_eq!(sections[1].0, "_");
        assert_eq!(sections[1].2, theme::md::marker());
        assert_eq!(sections[2].0, "要点");
        assert_eq!(
            sections[2].1,
            theme::editor_face_family(EditorFontFace::Kaiti)
        );
        assert_eq!(sections[2].2, theme::md::strong());
        assert_eq!(sections[3].0, "_");
    }

    #[test]
    fn escaped_math_and_url_markers_never_light_up_as_emphasis() {
        let kaiti = theme::editor_face_family(EditorFontFace::Kaiti);
        for (text, expected) in [
            (r"\*重点*", "*重点*"),
            ("$a*b$", "$a*b$"),
            ("$x_{i}$", "$x_{i}$"),
            ("https://example.com/_a_", "https://example.com/_a_"),
            (
                "https://example.com/**粗**_尾_",
                "https://example.com/**粗**_尾_",
            ),
        ] {
            let sections = styled_sections(text);
            assert!(
                sections.iter().all(|(_, family, color, bg)| {
                    *family != kaiti
                        && *color != theme::md::strong()
                        && *bg != theme::md::strong_bg()
                }),
                "{text} 不应出现强调样式：{sections:?}"
            );
            assert_eq!(crate::export::plain_text(text), expected, "{text}");
        }
    }

    #[test]
    fn triple_star_uses_all_delimiters_as_marks_without_exposing_inner_stars() {
        let text = "***重点***";
        let sections = styled_sections(text);
        assert_eq!(crate::export::plain_text(text), "重点");
        assert_eq!(
            sections.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(),
            ["***", "重点", "***"],
            "{sections:?}"
        );
        assert_eq!(sections[0].2, theme::md::marker());
        assert_eq!(sections[2].2, theme::md::marker());
        assert_eq!(sections[1].2, theme::md::strong());
        assert_eq!(sections[1].3, theme::md::strong_bg());
    }

    #[test]
    fn adjacent_kai_spans_highlight_both_words_and_dim_seam_markers() {
        let text = "*第一**第二*";
        let sections = styled_sections(text);
        assert_eq!(crate::export::plain_text(text), "第一第二");
        let kai_texts: Vec<&str> = sections
            .iter()
            .filter(|(_, family, _, _)| *family == theme::editor_face_family(EditorFontFace::Kaiti))
            .map(|s| s.0.as_str())
            .collect();
        assert_eq!(kai_texts, ["第一", "第二"], "{sections:?}");
        for (piece, _, color, _) in &sections {
            if piece.contains('*') {
                assert_eq!(
                    *color,
                    theme::md::marker(),
                    "星号只能是弱化标记色：{sections:?}"
                );
            }
        }
    }
}
