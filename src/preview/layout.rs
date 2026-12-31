//! 排版基础：文本布局、段落/表格块、占位与版心度量辅助。
//!
//! 由 src/preview.rs 拆分而来：本文件是模块 `preview::layout`，与其它子模块共享
//! `preview` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::export;
use crate::export::table::ColumnAlignment;
use crate::preview::gutter;
use crate::preview::marks::{self, LineMarks};
use crate::preview::math_flow;
use crate::preview::{INDENT_CHARS, Metrics};
use crate::theme;
use crate::typeset;
use eframe::egui;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Align, FontId, Stroke};
use std::ops::Range;
use std::sync::Arc;

/// 一段预览文字中，与一行 Markdown 源码对应的可见字符范围。
pub(crate) struct ClickableSourceSegment {
    pub(crate) source: Range<usize>,
    pub(crate) chars: Range<usize>,
}

/// 分栏编辑器的选区只在预览绘制期间有效；预览仍用源码范围决定哪些块需要排版。
/// 真正铺色时再把源码字符映射到纸面字符，不能把整行锚点当作选区。
#[derive(Clone)]
struct PreviewTextSelection {
    source: Arc<str>,
    range: Range<usize>,
}

/// 当前版式预览使用的更正文本与来源映射。
#[derive(Clone)]
pub(crate) struct PreviewCorrection {
    pub(crate) original: std::sync::Arc<str>,
    pub(crate) corrected: std::sync::Arc<crate::punctuation::Corrected>,
}

impl PreviewCorrection {
    pub(crate) fn new(original: String, corrected: crate::punctuation::Corrected) -> Self {
        Self {
            original: std::sync::Arc::from(original),
            corrected: std::sync::Arc::new(corrected),
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.corrected.text
    }

    pub(crate) fn to_new(&self, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
        self.corrected.map.to_new(range)
    }

    pub(crate) fn to_old(&self, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
        self.corrected.map.to_old(range)
    }

    pub(crate) fn byte_to_new(&self, byte: usize) -> usize {
        self.corrected.map.to_new(byte..byte).start
    }
}

fn correction_id() -> egui::Id {
    egui::Id::unique("gw-preview-correction")
}

pub(crate) fn set_preview_correction(
    ctx: &egui::Context,
    correction: Option<std::sync::Arc<PreviewCorrection>>,
) {
    ctx.data_mut(|data| {
        if let Some(correction) = correction {
            data.insert_temp(correction_id(), correction);
        } else {
            data.remove::<std::sync::Arc<PreviewCorrection>>(correction_id());
        }
    });
}

pub(crate) fn preview_correction(ctx: &egui::Context) -> Option<std::sync::Arc<PreviewCorrection>> {
    ctx.data(|data| data.get_temp::<std::sync::Arc<PreviewCorrection>>(correction_id()))
}

fn correction_cache_id() -> egui::Id {
    egui::Id::unique("gw-preview-correction-cache")
}

/// 帧间缓存的更正结果：源码与上一帧相同就直接复用，不重新跑标点规整。
#[derive(Clone)]
struct CorrectionCache {
    source: std::sync::Arc<str>,
    correction: Option<std::sync::Arc<PreviewCorrection>>,
}

/// 取预览用的更正副本。`source` 与缓存一致时直接复用；变化时重算并写入缓存。
/// 逐帧调用也只付一次文本比较，长文档不会在每帧全量跑规整。
pub(crate) fn preview_correction_cached(
    ctx: &egui::Context,
    source: &str,
) -> Option<std::sync::Arc<PreviewCorrection>> {
    let cached = ctx.data(|data| data.get_temp::<CorrectionCache>(correction_cache_id()));
    if let Some(cache) = cached
        && cache.source.as_ref() == source
    {
        return cache.correction.clone();
    }
    let corrected = crate::punctuation::normalize_for_preview(source);
    let correction = corrected
        .changed()
        .then(|| std::sync::Arc::new(PreviewCorrection::new(source.to_string(), corrected)));
    ctx.data_mut(|data| {
        data.insert_temp(
            correction_cache_id(),
            CorrectionCache {
                source: std::sync::Arc::from(source),
                correction: correction.clone(),
            },
        )
    });
    correction
}

fn selection_id() -> egui::Id {
    egui::Id::unique("gw-preview-text-selection")
}

pub(crate) fn set_text_selection(ctx: &egui::Context, source: &str, range: Option<Range<usize>>) {
    ctx.data_mut(|data| {
        if let Some(range) = range {
            data.insert_temp(
                selection_id(),
                Arc::new(PreviewTextSelection {
                    source: Arc::from(source),
                    range,
                }),
            );
        } else {
            data.remove::<Arc<PreviewTextSelection>>(selection_id());
        }
    });
}

fn text_selection(ui: &egui::Ui) -> Option<Arc<PreviewTextSelection>> {
    ui.ctx()
        .data(|data| data.get_temp::<Arc<PreviewTextSelection>>(selection_id()))
}

/// 各源码段里被选中的纸面字符范围；没有文字选区时每段都是空。
pub(super) fn selected_chars_for_segments(
    ctx: &egui::Context,
    rendered: &str,
    segments: &[ClickableSourceSegment],
) -> Vec<Vec<Range<usize>>> {
    let selection = ctx.data(|data| data.get_temp::<Arc<PreviewTextSelection>>(selection_id()));
    segments
        .iter()
        .map(|segment| {
            selection.as_ref().map_or_else(Vec::new, |selection| {
                selected_visible_chars(selection, rendered, segment)
            })
        })
        .collect()
}

pub(super) fn has_text_selection(ctx: &egui::Context) -> bool {
    ctx.data(|data| {
        data.get_temp::<Arc<PreviewTextSelection>>(selection_id())
            .is_some()
    })
}

/// 分栏编辑器的光标（源码字节位置）。同选区一样只在预览绘制期间有效：
/// 正文段落据此在纸面上对应的字前画一条竖线，光标所在段的底色随之调淡。
#[derive(Clone)]
struct PreviewTextCursor {
    source: Arc<str>,
    byte: usize,
}

fn cursor_id() -> egui::Id {
    egui::Id::unique("gw-preview-text-cursor")
}

pub(crate) fn set_text_cursor(ctx: &egui::Context, source: &str, byte: Option<usize>) {
    if let Some(byte) = byte {
        let source: Arc<str> = Arc::from(source);
        super::cursor::track(ctx, source.clone(), byte);
        ctx.data_mut(|data| {
            data.insert_temp(cursor_id(), Arc::new(PreviewTextCursor { source, byte }));
        });
    } else {
        ctx.data_mut(|data| data.remove::<Arc<PreviewTextCursor>>(cursor_id()));
    }
}

fn text_cursor(ctx: &egui::Context) -> Option<Arc<PreviewTextCursor>> {
    ctx.data(|data| data.get_temp::<Arc<PreviewTextCursor>>(cursor_id()))
}

pub(super) fn has_text_cursor(ctx: &egui::Context) -> bool {
    text_cursor(ctx).is_some()
}

/// 光标所在段的底色：有竖线指明到字时只留一层淡色，标出是哪一段即可。
pub(super) fn anchor_tint(with_caret: bool) -> egui::Color32 {
    if with_caret {
        theme::accent_soft().gamma_multiply(0.45)
    } else {
        theme::accent_soft()
    }
}

/// 光标落在哪一段、哪个可见字之前（按 `rendered` 的字符下标数；落在段尾时
/// 等于最后一个字的下标加一）。光标不在这几段里时为 `None`。
pub(super) fn caret_char_for_segments(
    ctx: &egui::Context,
    rendered: &str,
    segments: &[ClickableSourceSegment],
) -> Option<(usize, usize)> {
    let cursor = text_cursor(ctx)?;
    segments.iter().enumerate().find_map(|(index, segment)| {
        caret_visible_char(&cursor, rendered, segment).map(|char| (index, char))
    })
}

/// 光标竖线是否画在这一行的这一段上：`start..end` 是段与行相交的字符范围。
/// 落在行尾的光标若这一段在下一行还有字，就画到下一行行首，与编辑器一致。
pub(super) fn caret_in_row(
    caret: Option<(usize, usize)>,
    segment_index: usize,
    segment: &ClickableSourceSegment,
    start: usize,
    end: usize,
) -> Option<usize> {
    let (index, char) = caret?;
    (index == segment_index
        && start <= char
        && (char < end || (char == end && end == segment.chars.end)))
        .then_some(char)
}

/// 光标对到纸面上的字：取光标之后第一个对得上的可见字，停在 Markdown 标记
/// 或自动编号里时落到紧随其后的正文字前；光标后面已无可见字时落在段尾。
fn caret_visible_char(
    cursor: &PreviewTextCursor,
    rendered: &str,
    segment: &ClickableSourceSegment,
) -> Option<usize> {
    if cursor.byte < segment.source.start || cursor.byte > segment.source.end {
        return None;
    }
    let source = cursor.source.get(segment.source.clone())?;
    let local = cursor.byte - segment.source.start;
    let pairs = visible_pairs(source, rendered, segment);
    pairs
        .iter()
        .find(|(chars, _)| chars.start >= local)
        .map(|(_, index)| *index)
        .or_else(|| pairs.last().map(|(_, index)| index + 1))
}

/// 一行里第 `index` 个字之前的光标竖线：横坐标取字的左缘，行尾取最后一个字的
/// 右缘；竖向与这一行的底色同高。`origin` 是这一行在纸面上的左上角。
pub(super) fn paint_caret(
    ui: &egui::Ui,
    row: &egui::Galley,
    index: usize,
    origin: egui::Pos2,
    tint_top: f32,
    height: f32,
) {
    super::cursor::paint(ui, row, index, origin, tint_top, height);
}

/// 将选中的源码字符与这一段的可见字符对齐。Markdown 标记、自动编号和缩进
/// 不会被误认作被选文字；同一源码段落中的换行与版面换行也不改变字符映射。
fn selected_visible_chars(
    selection: &PreviewTextSelection,
    rendered: &str,
    segment: &ClickableSourceSegment,
) -> Vec<Range<usize>> {
    if selection.range.start >= segment.source.end || segment.source.start >= selection.range.end {
        return Vec::new();
    }
    let Some(source) = selection.source.get(segment.source.clone()) else {
        return Vec::new();
    };
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (source_char, index) in visible_pairs(source, rendered, segment) {
        if segment.source.start + source_char.start >= selection.range.end
            || segment.source.start + source_char.end <= selection.range.start
        {
            continue;
        }
        if let Some(last) = ranges.last_mut()
            && last.end == index
        {
            last.end += 1;
        } else {
            ranges.push(index..index + 1);
        }
    }
    ranges
}

/// 这一段源码里每个可见字与纸面字符的配对：（字在段内的源码字节范围，纸面
/// 字符下标），按先后排列。Markdown 标记、自动编号与缩进不参与配对。
fn visible_pairs(
    source: &str,
    rendered: &str,
    segment: &ClickableSourceSegment,
) -> Vec<(Range<usize>, usize)> {
    let atoms = export::inline_char_spans(source);
    let visible = rendered
        .chars()
        .skip(segment.chars.start)
        .take(segment.chars.end.saturating_sub(segment.chars.start))
        .collect::<Vec<_>>();
    if atoms.is_empty() || visible.is_empty() {
        return Vec::new();
    }
    let mut pairs = Vec::new();
    if atoms.len().saturating_mul(visible.len()) <= 300_000 {
        let width = visible.len() + 1;
        let mut lcs = vec![0usize; (atoms.len() + 1) * width];
        for i in (0..atoms.len()).rev() {
            for j in (0..visible.len()).rev() {
                let at = i * width + j;
                lcs[at] = if atoms[i].1 == visible[j] {
                    1 + lcs[(i + 1) * width + j + 1]
                } else {
                    lcs[(i + 1) * width + j].max(lcs[at + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < atoms.len() && j < visible.len() {
            let current = lcs[i * width + j];
            if lcs[i * width + j + 1] == current {
                j += 1; // 等价匹配时跳过纸面自动生成的前缀。
            } else if atoms[i].1 == visible[j] && current == 1 + lcs[(i + 1) * width + j + 1] {
                pairs.push((i, j));
                i += 1;
                j += 1;
            } else {
                i += 1;
            }
        }
    } else {
        // 极长的单行不用二次方内存；从末尾对齐可跳过纸面自动编号。
        let mut j = visible.len();
        for i in (0..atoms.len()).rev() {
            while j > 0 {
                j -= 1;
                if atoms[i].1 == visible[j] {
                    pairs.push((i, j));
                    break;
                }
            }
            if j == 0 {
                break;
            }
        }
        pairs.reverse();
    }
    pairs
        .into_iter()
        .map(|(source_index, visible_index)| {
            (
                atoms[source_index].0.clone(),
                segment.chars.start + visible_index,
            )
        })
        .collect()
}

/// 正文各级标题的字体：与 `export::docx::heading_paragraph` 保持一致。
pub(crate) fn heading_family(level: u8) -> &'static str {
    match level {
        2 => theme::FONT_HEITI,
        3 => theme::FONT_KAITI,
        // 4、5 级始终沿用仿宋，不受正文「专用粗体字体」设置影响。
        4 | 5 => theme::FONT_FANGSONG,
        _ => theme::FONT_FANGSONG,
    }
}

pub(crate) fn text_format(font: FontId, line: f32) -> TextFormat {
    TextFormat {
        font_id: font,
        color: theme::paper::ink(),
        line_height: Some(line),
        ..Default::default()
    }
}

/// 上标字号与正文之比：研究报告正文 14 磅、文献序号 10.5 磅，与 PDF 的脚注号同一比例。
pub(crate) const SUPERSCRIPT_RATIO: f32 = 0.75;

/// 往排版任务里追加一段文字，返回它在任务里的字符范围（不含哨兵）。
///
/// 研究报告的方括号文献序号夹在上标哨兵里（`crossref::SUPER_OPEN` / `SUPER_CLOSE`，
/// 见 `ResearchMarks::apply`）：这里去掉哨兵，中间的字缩到 3/4。行距不变，egui 按
/// 各字自己的 ascent 落基线，小字的基线就比正文高出一截，成了上标。PDF 里上移
/// 5.07 磅，预览约 3 磅，看得出是上标即可。没有哨兵时就是一次 `append`。
pub(crate) fn append_run(
    job: &mut LayoutJob,
    text: &str,
    gap: f32,
    format: TextFormat,
) -> Range<usize> {
    use crate::export::crossref::{SUPER_CLOSE, SUPER_OPEN};
    let start = job.text.chars().count();
    if !text.contains([SUPER_OPEN, SUPER_CLOSE]) {
        job.append(text, gap, format);
        return start..job.text.chars().count();
    }
    let small = TextFormat {
        font_id: FontId::new(
            format.font_id.size * SUPERSCRIPT_RATIO,
            format.font_id.family.clone(),
        ),
        ..format.clone()
    };
    let mut gap = gap;
    let mut superscript = false;
    let mut piece_start = 0;
    let mut flush = |job: &mut LayoutJob, piece: &str, superscript: bool| {
        if !piece.is_empty() {
            let format = if superscript { &small } else { &format };
            job.append(piece, std::mem::take(&mut gap), format.clone());
        }
    };
    for (at, ch) in text.char_indices() {
        if ch == SUPER_OPEN || ch == SUPER_CLOSE {
            flush(job, &text[piece_start..at], superscript);
            superscript = ch == SUPER_OPEN;
            piece_start = at + ch.len_utf8();
        }
    }
    flush(job, &text[piece_start..], superscript);
    start..job.text.chars().count()
}

pub(crate) fn job(width: f32) -> LayoutJob {
    LayoutJob {
        wrap: egui::text::TextWrapping {
            max_width: width,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// 单行不换行的排版任务，用于量红头这类需要先测宽度的文字。
pub(crate) fn single_line(text: &str, format: TextFormat) -> LayoutJob {
    let mut job = job(f32::INFINITY);
    job.append(text, 0.0, format);
    job
}

/// 把字符下标区间换成字形下标区间。
///
/// `append_run` 等给的是 `job.text.chars()` 的字符下标，而画合成粗体时逐行累计的是
/// `glyphs.len()`：换行符不产生字形，却占字符下标。表格格内的 `<br>` 会留下真换行，
/// 不换算就直接按字符下标去索引字形，第二行起必然越界（就是 0.10.1 预览闪退那个崩）。
pub(crate) fn glyph_ranges(text: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    // 每个字符边界对应的字形下标；一次扫描供所有粗体区间共用。
    let mut boundaries = Vec::with_capacity(text.chars().count() + 1);
    let mut glyphs = 0usize;
    boundaries.push(0);
    for ch in text.chars() {
        if ch != '\n' {
            glyphs += 1;
        }
        boundaries.push(glyphs);
    }
    ranges
        .iter()
        .map(|chars| {
            // 区间越界（不该发生）时贴到文本末尾，宁可少画也不要 panic。
            let start = boundaries.get(chars.start).copied().unwrap_or(glyphs);
            let end = boundaries.get(chars.end).copied().unwrap_or(glyphs);
            start..end
        })
        .collect()
}

/// 一行断行结果：字符区间，以及行尾是否因英文断词补连字符。
#[derive(Debug, Clone, PartialEq, Eq)]
struct BrokenLine {
    chars: Range<usize>,
    hyphen: bool,
}

/// 一处需要在行尾补画连字符的位置：行号、连字符格式与宽度。
struct HyphenMark {
    row: usize,
    format: TextFormat,
    advance: f32,
}

/// 排版一段文字：先按中文避头尾（禁则）与英文断词算好断点，再交给 egui 逐行排。
///
/// epaint 自带的断行只认它内置的那串「不能出现在行首」的字符
/// （`is_cjk_break_allowed`）：全角标点（`，` `；` `：` `？` `！` `）` 等）一个都
/// 不在列，而且那串字符只在前一个字是 CJK 时才被检查——数字、西文后面的标点
/// 根本不判，于是断行会把标点甩到下一行行首。中文公文的禁则比那串字符宽得多，
/// 这里先按自然宽度量一遍，用完整的避头尾规则重算断点，插成硬换行后再交给 epaint。
///
/// 英文长词与长串在行尾/格边放不下时按音节（或兜底位置）断开，并在行尾补画一个
/// 连字符。连字符不写进文本，只贴到行的网格里，所以逐行累积的 `glyphs.len()` 仍
/// 等于原文本里去掉换行后的字符下标——`justified_rows` 与各处点击命中都依赖这个
/// 不变量切片。**原文自带的换行**（表格格内的 `<br>`）是另一回事：它不产生字形
/// 却占字符下标，[`row_byte_ranges`] 专门把它算进行边界。
pub(crate) fn layout(ui: &egui::Ui, job: LayoutJob) -> Arc<egui::Galley> {
    let Some((wrapped, marks)) = kinsoku_wrap(ui, &job) else {
        return ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
    };
    let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(wrapped));
    if marks.is_empty() {
        galley
    } else {
        apply_hyphens(ui, galley, &marks)
    }
}

/// 按避头尾与英文断词规则把排版任务拆成硬换行；不需要重排时返回 `None`。
/// 同时给出每行行尾需要补画的连字符位置。
fn kinsoku_wrap(ui: &egui::Ui, job: &LayoutJob) -> Option<(LayoutJob, Vec<HyphenMark>)> {
    let width = job.wrap.max_width;
    if !width.is_finite() || job.text.is_empty() || job.sections.is_empty() {
        return None;
    }
    // 不限宽排一遍：每个自然段摊成一行，字形位置就是自然宽度。
    let mut flat = job.clone();
    flat.wrap.max_width = f32::INFINITY;
    let measured = ui.ctx().fonts_mut(|fonts| fonts.layout_job(flat));

    let char_bytes = job
        .text
        .char_indices()
        .map(|(byte, _)| byte)
        .collect::<Vec<_>>();
    let format_at = |char_index: usize| -> Option<TextFormat> {
        let byte = *char_bytes.get(char_index)?;
        job.sections
            .iter()
            .find(|section| section.byte_range.start.0 <= byte && byte < section.byte_range.end.0)
            .map(|section| section.format.clone())
    };
    let mut hyphen_cache: Vec<(FontId, f32)> = Vec::new();
    let mut hyphen_width = |format: &TextFormat| -> f32 {
        if let Some((_, width)) = hyphen_cache
            .iter()
            .find(|(font, _)| *font == format.font_id)
        {
            return *width;
        }
        let width = ui
            .ctx()
            .fonts_mut(|fonts| fonts.glyph_width(&format.font_id, '-'));
        hyphen_cache.push((format.font_id.clone(), width));
        width
    };

    let mut breaks = Vec::new();
    let mut marks = Vec::new();
    let mut rows = measured.rows.iter();
    let mut char_start = 0usize;
    let mut row_index = 0usize;
    // 不限宽时 galley 的行与 `\n` 切出的自然段一一对应。
    for paragraph in job.text.split('\n') {
        let Some(row) = rows.next() else { break };
        let count = paragraph.chars().count();
        if count == 0 {
            row_index += 1;
        } else {
            let shaped = row
                .glyphs
                .iter()
                .map(|glyph| (glyph.chr, glyph.pos.x, glyph.advance_width))
                .collect::<Vec<_>>();
            let lines = {
                let mut hyphen_at = |local: usize| {
                    let char_index = char_start + local;
                    format_at(char_index)
                        .map(|format| hyphen_width(&format))
                        .unwrap_or(0.0)
                };
                break_lines_with_hyphens(&shaped, width, &mut hyphen_at)
            };
            for line in lines {
                let end = line.chars.end;
                if line.hyphen
                    && end > 0
                    && let Some(format) = format_at(char_start + end - 1)
                {
                    let advance = hyphen_width(&format);
                    marks.push(HyphenMark {
                        row: row_index,
                        format,
                        advance,
                    });
                }
                if end < count {
                    breaks.push(char_start + end);
                }
                row_index += 1;
            }
        }
        char_start += count + 1;
    }
    if breaks.is_empty() && marks.is_empty() {
        return None;
    }
    let wrapped = if breaks.is_empty() {
        job.clone()
    } else {
        hard_wrapped_job(job, &breaks)
    };
    Some((wrapped, marks))
}

/// 给断词行补画行尾连字符：连字符只进行的网格，不进 `glyphs`，因此字符/字形
/// 下标与点击映射完全不变。居中、右对齐的行按多出的连字符宽度回移，避免出血。
fn apply_hyphens(
    ui: &egui::Ui,
    galley: Arc<egui::Galley>,
    marks: &[HyphenMark],
) -> Arc<egui::Galley> {
    let mut galley = Arc::unwrap_or_clone(galley);
    let halign = galley.job.halign;
    let mut added_vertices = 0usize;
    let mut added_indices = 0usize;
    for mark in marks {
        let Some(placed) = galley.rows.get_mut(mark.row) else {
            continue;
        };
        // 用与上一字相同的 TextFormat 排一个连字符，取它的网格与前进宽度。
        let mut hyphen_job = LayoutJob::default();
        hyphen_job.append("-", 0.0, mark.format.clone());
        let hyphen = ui.ctx().fonts_mut(|fonts| fonts.layout_job(hyphen_job));
        let Some(hyphen_row) = hyphen.rows.first() else {
            continue;
        };
        let mut mesh = hyphen_row.visuals.mesh.clone();
        let row = Arc::make_mut(&mut placed.row);
        let Some(last) = row.glyphs.last() else {
            continue;
        };
        let start_x = last.max_x();
        for vertex in &mut mesh.vertices {
            vertex.pos.x += start_x;
        }
        let bounds = mesh.calc_bounds();
        if bounds.is_positive() {
            row.visuals.mesh_bounds = row.visuals.mesh_bounds.union(bounds);
        }
        added_vertices += mesh.vertices.len();
        added_indices += mesh.indices.len();
        row.visuals.mesh.append_ref(&mesh);
        row.size.x = row.size.x.max(start_x + mark.advance);
        let shift = match halign {
            egui::Align::LEFT => 0.0,
            egui::Align::Center => mark.advance / 2.0,
            egui::Align::RIGHT => mark.advance,
        };
        if shift != 0.0 {
            placed.pos.x -= shift;
        }
    }
    galley.num_vertices += added_vertices;
    galley.num_indices += added_indices;
    // 重新外扩整张 galley 的边界（右对齐可能是负坐标）。
    let mut rect = galley.rect;
    let mut mesh_bounds = galley.mesh_bounds;
    for placed in &galley.rows {
        let row_rect =
            egui::Rect::from_min_size(placed.pos, egui::vec2(placed.row.size.x, placed.row.size.y));
        rect |= row_rect;
        mesh_bounds |= placed
            .row
            .visuals
            .mesh_bounds
            .translate(placed.pos.to_vec2());
    }
    galley.rect = rect;
    galley.mesh_bounds = mesh_bounds;
    Arc::new(galley)
}

/// 避头尾断行的纯逻辑：给定逐字（字符 + 左缘 + 前进宽度）与行宽，返回每行的字符
/// 区间。贪心填满一行后，从行尾往前找最近的合法断点；避头点会被连同前一个字一起
/// 挤到下一行（追出），避尾点则自己挪到下一行。整行都找不到断点的长英文词/长串
/// 按音节（无音节时按兜底间隔）从中间断开并标记行尾补连字符，不再让单词撑出格宽。
#[cfg(test)]
fn break_lines(shaped: &[(char, f32, f32)], width: f32) -> Vec<Range<usize>> {
    break_lines_with_hyphens(shaped, width, |_| 0.5)
        .into_iter()
        .map(|line| line.chars)
        .collect()
}

fn break_lines_with_hyphens(
    shaped: &[(char, f32, f32)],
    width: f32,
    mut hyphen_width: impl FnMut(usize) -> f32,
) -> Vec<BrokenLine> {
    let count = shaped.len();
    let mut lines = Vec::new();
    let mut start = 0usize;
    while start < count {
        let line_start = shaped[start].1;
        // `end` 是最后一个还能排进这一行的字的**下一个**下标。
        let mut end = start;
        while end < count && shaped[end].1 + shaped[end].2 - line_start <= width {
            end += 1;
        }
        if end == start {
            // 一个字的宽度就超过整行（畸形输入）：独占一行，保证循环前进。
            lines.push(BrokenLine {
                chars: start..start + 1,
                hyphen: false,
            });
            start += 1;
            continue;
        }
        if end >= count {
            lines.push(BrokenLine {
                chars: start..count,
                hyphen: false,
            });
            break;
        }
        // 从行尾往前找最近的合法断点。
        let mut break_at = None;
        let mut candidate = end;
        while candidate > start {
            if can_break_between(shaped[candidate - 1].0, shaped[candidate].0) {
                break_at = Some(candidate);
                break;
            }
            candidate -= 1;
        }
        if let Some(at) = break_at {
            // 断点后面紧跟一个放不下的英文长词时，按音节在行尾断开并补连字符，
            // 不把整个词甩到下一行（两端对齐时行尾也不会空出一大截）。
            let mut hyphenated = None;
            if at < end && shaped[at].0.is_ascii_alphanumeric() && !shaped[at].0.is_ascii_digit() {
                let mut token_end = at + 1;
                while token_end < count
                    && !can_break_between(shaped[token_end - 1].0, shaped[token_end].0)
                {
                    token_end += 1;
                }
                let token = shaped[at..token_end]
                    .iter()
                    .map(|(ch, _, _)| *ch)
                    .collect::<String>();
                let hyphenatable = token.chars().count() >= 6
                    && token.chars().any(|ch| ch.is_ascii_alphabetic())
                    && token.chars().all(|ch| {
                        ch.is_ascii_alphanumeric()
                            || matches!(
                                ch,
                                '-' | '_'
                                    | '.'
                                    | '/'
                                    | ':'
                                    | '@'
                                    | '#'
                                    | '%'
                                    | '&'
                                    | '?'
                                    | '='
                                    | '+'
                                    | '~'
                            )
                    });
                if hyphenatable {
                    let hw = hyphen_width(token_end - 1);
                    if let Some(cut) = typeset::choose_word_cut(&token, width, hw, |cut| {
                        let absolute = at + cut - 1;
                        shaped[absolute].1 + shaped[absolute].2 - line_start
                    }) && cut >= 2
                        && cut + 2 <= token.chars().count()
                        && at + cut <= end
                    {
                        hyphenated = Some(at + cut);
                    }
                }
            }
            if let Some(break_at) = hyphenated {
                lines.push(BrokenLine {
                    chars: start..break_at,
                    hyphen: true,
                });
                start = break_at;
                continue;
            }
            lines.push(BrokenLine {
                chars: start..at,
                hyphen: false,
            });
            start = at;
            continue;
        }
        // 整行找不到断点：这是一个长英文词或长串，尝试在词中间断并补连字符。
        let mut token_end = end + 1;
        while token_end < count && !can_break_between(shaped[token_end - 1].0, shaped[token_end].0)
        {
            token_end += 1;
        }
        token_end = token_end.min(count);
        let token = shaped[start..token_end]
            .iter()
            .map(|(ch, _, _)| *ch)
            .collect::<String>();
        let hyphenatable = token.chars().any(|ch| ch.is_ascii_alphanumeric())
            && token.chars().all(|ch| {
                ch.is_ascii_alphanumeric()
                    || matches!(
                        ch,
                        '-' | '_' | '.' | '/' | ':' | '@' | '#' | '%' | '&' | '?' | '=' | '+' | '~'
                    )
            });
        let cut = hyphenatable
            .then(|| {
                let hw = hyphen_width(token_end - 1);
                typeset::choose_word_cut(&token, width, hw, |cut| {
                    let at = start + cut - 1;
                    shaped[at].1 + shaped[at].2 - line_start
                })
            })
            .flatten();
        if let Some(cut) = cut
            && start + cut < token_end
        {
            let break_at = start + cut;
            lines.push(BrokenLine {
                chars: start..break_at,
                hyphen: true,
            });
            start = break_at;
            continue;
        }
        // 窄到连一个字加连字符都放不下：退回原来的溢出策略，保证循环前进。
        let mut at = end + 1;
        while at < count && !can_break_between(shaped[at - 1].0, shaped[at].0) {
            at += 1;
        }
        let at = at.min(count);
        lines.push(BrokenLine {
            chars: start..at,
            hyphen: false,
        });
        start = at;
    }
    lines
}

/// 行首禁则：这些字符不允许出现在一行的开头（后括号、后引号与句末点号）。
pub(super) fn is_no_line_start(ch: char) -> bool {
    const NO_START: &str =
        r#"、。，．：；？！,.:;?!%)]}）］｝〕〉》」』】〗〙〟｠»”’"'·ー々〻～〜–—―‐…‥%‰℃°"#;
    NO_START.contains(ch)
}

/// 行尾禁则：这些字符不允许出现在一行的末尾（前括号与前引号）。
pub(super) fn is_no_line_end(ch: char) -> bool {
    const NO_END: &str = "([{（［｛〔〈《「『【〖〘｟«“‘";
    NO_END.contains(ch)
}

/// 两个相邻的字之间能不能断行：空白处随便断；避头尾拦住；西文单词与数字串内部不断。
fn can_break_between(before: char, after: char) -> bool {
    if before.is_whitespace() || after.is_whitespace() {
        return true;
    }
    if is_no_line_end(before) || is_no_line_start(after) {
        return false;
    }
    !(before.is_ascii_alphanumeric() && after.is_ascii_alphanumeric())
}

/// 把断点插成硬换行，得到逐行排版的新任务。
///
/// 换行符归到它**后面那个字所属的 section**：epaint 在 section 文本里按 `\n`
/// 分段，段内后续字符沿用该 section 的字型；把 `\n` 塞进前一段，新一行的字型
/// 就会错成上一行的。
fn hard_wrapped_job(job: &LayoutJob, breaks: &[usize]) -> LayoutJob {
    // (字符所属 section 下标, 是否是原 section 的首字符)
    let mut owners: Vec<(usize, bool)> =
        Vec::with_capacity(job.text.chars().count() + breaks.len());
    let mut text = String::with_capacity(job.text.len() + breaks.len());
    let mut section_index = 0usize;
    let mut next_break = 0usize;
    for (char_index, (byte, ch)) in job.text.char_indices().enumerate() {
        while section_index + 1 < job.sections.len()
            && job.sections[section_index].byte_range.end.0 <= byte
        {
            section_index += 1;
        }
        if breaks.get(next_break) == Some(&char_index) {
            next_break += 1;
            owners.push((section_index, false));
            text.push('\n');
        }
        let first_of_section = job.sections[section_index].byte_range.start.0 == byte;
        owners.push((section_index, first_of_section));
        text.push(ch);
    }
    if owners.is_empty() {
        return job.clone();
    }

    let mut sections = Vec::with_capacity(job.sections.len() + breaks.len());
    let mut piece_owner = owners[0];
    let mut piece_start = 0usize;
    for (index, (byte, _)) in text.char_indices().enumerate() {
        if owners[index].0 != piece_owner.0 {
            sections.push(wrapped_section(job, piece_owner, piece_start..byte));
            piece_owner = owners[index];
            piece_start = byte;
        }
    }
    sections.push(wrapped_section(job, piece_owner, piece_start..text.len()));

    let mut wrapped = job.clone();
    wrapped.text = text;
    wrapped.sections = sections;
    // 断点已经全部落成硬换行，宽度限制只会把某行再切碎，必须放开。
    wrapped.wrap.max_width = f32::INFINITY;
    wrapped
}

/// 硬换行后的 section 片段：字型照旧，前导空隙只跟着原 section 的首字符走。
fn wrapped_section(
    job: &LayoutJob,
    owner: (usize, bool),
    range: Range<usize>,
) -> egui::text::LayoutSection {
    let source = &job.sections[owner.0];
    egui::text::LayoutSection {
        leading_space: if owner.1 { source.leading_space } else { 0.0 },
        wrap_indent: 0.0,
        byte_range: egui::text::ByteIndex(range.start)..egui::text::ByteIndex(range.end),
        format: source.format.clone(),
    }
}

/// 两端对齐地画一段正文，与 Word 的 `w:jc=both`、TeX 的默认对齐一致：
/// 除末行外每行都撑满版心，末行保持自然宽度。
///
/// 不能直接用 egui 的 `LayoutJob::justify`：epaint 的 `halign_and_justify_row`
/// 会先数掉行首空白（`num_leading_spaces`）再把余下的字撑满整行宽，正文首行缩进
/// 的那两个全角空格既会被挤出版心，又会让首行多撑开两个字。这里换成自己逐行补
/// 字距：先按不对齐排一遍拿到断行位置，再逐行用 `extra_letter_spacing` 补足。
pub(crate) fn draw_justified_with_bold(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    job: LayoutJob,
    synthetic_bold: bool,
) {
    let range = 0..job.text.chars().count();
    let ranges = synthetic_bold.then_some(range);
    draw_justified_with_bold_ranges(ui, metrics, job, ranges.as_slice());
}

pub(crate) fn draw_justified_with_bold_ranges(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    job: LayoutJob,
    synthetic_bold: &[Range<usize>],
) {
    let width = job.wrap.max_width;
    let base = layout(ui, job.clone());
    // 合成粗体按字形下标逐行画，这里先把字符下标（含 `\n`）换算过去。
    let synthetic_bold = glyph_ranges(&job.text, synthetic_bold);
    if !width.is_finite() || base.rows.len() < 2 {
        // 单行段落本来就是末行，不参与对齐。
        let galley = base.clone();
        let rect = ui.add(egui::Label::new(base)).rect;
        marks::paint_galley_marks(ui.painter(), metrics, rect.left_top(), &galley);
        for chars in &synthetic_bold {
            paint_synthetic_bold_galley(ui.painter(), rect.left_top(), &galley, chars.clone());
        }
        return;
    }
    let rows = justified_rows(ui, &job, &base);
    let height = base.size().y;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    paint_justified_rows(
        ui.painter(),
        metrics,
        rect.left_top(),
        &job,
        &base,
        rows.clone(),
    );
    for chars in &synthetic_bold {
        paint_synthetic_bold_rows(ui.painter(), rect.left_top(), &base, &rows, chars.clone());
    }
}

/// 用同一份原字形微移重绘，给没有专用粗体字面的字体做合成粗体。
///
/// `chars` 是**字形下标**区间（见 [`glyph_ranges`]）：这里逐行累计的是
/// `glyphs.len()`，两者必须同一套下标。表格格内含 `<br>` 时文本里有真换行，
/// 直接拿字符下标来索引就会越界（0.10.1 预览闪退就是这个）。
pub(crate) fn paint_synthetic_bold_galley(
    painter: &egui::Painter,
    origin: egui::Pos2,
    galley: &Arc<egui::Galley>,
    chars: Range<usize>,
) {
    let mut row_start = 0;
    for row in &galley.rows {
        let row_end = row_start + row.glyphs.len();
        let start = chars.start.max(row_start);
        let end = chars.end.min(row_end);
        if start < end
            && let (Some(first), Some(last)) = (
                row.glyphs.get(start - row_start),
                row.glyphs.get(end - row_start - 1),
            )
        {
            let left = row.pos.x + first.pos.x;
            let right = row.pos.x + last.max_x();
            let clip = egui::Rect::from_min_max(
                origin + egui::vec2(left, row.pos.y),
                origin + egui::vec2(right + 0.4, row.pos.y + row.size.y),
            );
            painter.with_clip_rect(clip).galley(
                origin + egui::vec2(0.4, 0.0),
                galley.clone(),
                theme::paper::ink(),
            );
        }
        row_start = row_end;
    }
}

/// egui 没有静态字体的合成粗体：用同一份原字形微移重绘，不改变字宽和断行。
///
/// `chars` 同样是字形下标区间（见 [`glyph_ranges`]）；`rows` 是
/// [`justified_rows`] 逐行切出来的 galley，每行正好是 `base` 对应行的字。
pub(crate) fn paint_synthetic_bold_rows(
    painter: &egui::Painter,
    origin: egui::Pos2,
    base: &egui::Galley,
    rows: &[Arc<egui::Galley>],
    chars: Range<usize>,
) {
    let mut row_start = 0;
    for (placed, galley) in base.rows.iter().zip(rows) {
        let row_end = row_start + placed.glyphs.len();
        let start = chars.start.max(row_start);
        let end = chars.end.min(row_end);
        if start < end
            && let Some(row) = galley.rows.first()
            && let (Some(first), Some(last)) = (
                row.glyphs.get(start - row_start),
                row.glyphs.get(end - row_start - 1),
            )
        {
            let left = row.pos.x + first.pos.x;
            let right = row.pos.x + last.max_x();
            let at = origin + placed.pos.to_vec2();
            let clip = egui::Rect::from_min_max(
                at + egui::vec2(left, 0.0),
                at + egui::vec2(right + 0.4, placed.size.y),
            );
            painter.with_clip_rect(clip).galley(
                at + egui::vec2(0.4, 0.0),
                galley.clone(),
                theme::paper::ink(),
            );
        }
        row_start = row_end;
    }
}

/// 把 [`justified_rows`] 切好的逐行 galley 画到 `origin` 处，再补上花脸稿的新增框。
/// 框按整段逐字判断首尾：跨行接续的新增块在行尾开口、下一行不画左竖边。
pub(crate) fn paint_justified_rows(
    painter: &egui::Painter,
    metrics: &Metrics,
    origin: egui::Pos2,
    job: &LayoutJob,
    base: &egui::Galley,
    rows: Vec<Arc<egui::Galley>>,
) {
    let boxes = LineMarks::of(job);
    let mut first_char = 0usize;
    for (placed, galley) in base.rows.iter().zip(rows) {
        let at = origin + placed.pos.to_vec2();
        if let Some(boxes) = &boxes
            && let Some(row) = galley.rows.first()
        {
            boxes.paint_row(
                painter,
                metrics,
                first_char,
                at + row.pos.to_vec2(),
                &row.row,
            );
        }
        painter.galley(at, galley, theme::paper::ink());
        first_char += placed.glyphs.len();
    }
}

/// 按 `base` 已经排好的断行位置，把整段拆成逐行的两端对齐 galley。
///
/// 返回的行数与 `base.rows` 一一对应，第 i 行画在 `base.rows[i].pos` 处即可。
/// 表格格里的手写换行（`<br>`）不结束段落，与 Word 的软回车、Typst 的 `\` 一样
/// 只有整段的最后一行不撑开。
pub(crate) fn justified_rows(
    ui: &egui::Ui,
    job: &LayoutJob,
    base: &egui::Galley,
) -> Vec<Arc<egui::Galley>> {
    let width = job.wrap.max_width;
    let ranges = row_byte_ranges(job, base);
    let marks = kinsoku_wrap(ui, job)
        .map(|(_, marks)| marks)
        .unwrap_or_default();
    let row_count = base.rows.len();
    let mut galleys = Vec::with_capacity(row_count);
    for (index, row) in base.rows.iter().enumerate() {
        let hyphen = marks.iter().find(|mark| mark.row == index);
        let row_text = row.glyphs.iter().map(|glyph| glyph.chr).collect::<String>();
        let extra =
            if index + 1 == row_count || !width.is_finite() || !typeset::contains_han(&row_text) {
                0.0
            } else {
                row_extra_spacing(row, width, hyphen.map_or(0.0, |mark| mark.advance))
            };
        let mut galley = layout(ui, row_job(job, ranges[index].clone(), extra));
        if let Some(mark) = hyphen {
            let single = HyphenMark {
                row: 0,
                format: mark.format.clone(),
                advance: mark.advance,
            };
            galley = apply_hyphens(ui, galley, std::slice::from_ref(&single));
        }
        galleys.push(galley);
    }
    galleys
}

/// 按 `base` 的行切 `job.text`，返回每行在任务文本里的字节区间。
///
/// 不能直接按字形数取字节：换行符不产生字形，却占字符下标。`layout()` 自己插的
/// 避头尾换行在 `job.text` 里没有（切行时用的是原任务），但表格格内的 `<br>` 是在
/// 的——按字形数切，第二行起就整体前移一个换行，切出以 `\n` 开头的片段（egui 会
/// 把它排成一个空行，两端对齐与合成粗体随之错位/越界）。所以逐行数**可见字**，
/// 行尾真正的换行吞进本行边界、不带进下一行。
fn row_byte_ranges(job: &LayoutJob, base: &egui::Galley) -> Vec<Range<usize>> {
    let text = job.text.as_str();
    let chars = text.char_indices().collect::<Vec<_>>();
    let byte_at = |index: usize| chars.get(index).map_or(text.len(), |(byte, _)| *byte);
    let mut ranges = Vec::with_capacity(base.rows.len());
    let mut cursor = 0usize;
    for row in &base.rows {
        if row.glyphs.is_empty() {
            // 空行（连续两个换行，或文末的空段）：本行没有可见字。
            ranges.push(byte_at(cursor)..byte_at(cursor));
            if matches!(chars.get(cursor), Some((_, '\n'))) {
                cursor += 1;
            }
            continue;
        }
        // 行首不该是换行；真出现了说明字形数和字符数已经对不上，跳过它兜底。
        while matches!(chars.get(cursor), Some((_, '\n'))) {
            cursor += 1;
        }
        let start = cursor;
        let mut glyphs = row.glyphs.len();
        while glyphs > 0 {
            let Some((_, ch)) = chars.get(cursor) else {
                break;
            };
            cursor += 1;
            if *ch != '\n' {
                glyphs -= 1;
            }
        }
        ranges.push(byte_at(start)..byte_at(cursor));
        // 行尾的换行是行边界：吞掉，但不算进这一行的可见字。
        if matches!(chars.get(cursor), Some((_, '\n'))) {
            cursor += 1;
        }
    }
    ranges
}

/// 这一行要补多少字距才能撑满 `width`。行末空白不算进已用宽度，
/// 行首缩进算——缩进本来就占版心，只有它后面的字需要摊掉余量。
fn row_extra_spacing(row: &egui::epaint::text::PlacedRow, width: f32, hyphen_advance: f32) -> f32 {
    let glyphs = &row.glyphs;
    let end = glyphs
        .iter()
        .rposition(|glyph| !glyph.chr.is_whitespace())
        .map_or(0, |index| index + 1);
    if end < 2 {
        return 0.0;
    }
    let natural = glyphs[end - 1].pos.x + glyphs[end - 1].advance_width - glyphs[0].pos.x;
    let slack = width - natural - hyphen_advance;
    // 补不动（整行已经排满甚至溢出）时就不动，避免负字距把字挤在一起。
    if slack <= 0.0 {
        return 0.0;
    }
    slack / (end as f32 - 1.0)
}

/// 从整段的排版任务里切出一行：按字节范围裁剪各 section，并统一设置字距。
fn row_job(job: &LayoutJob, range: Range<usize>, extra: f32) -> LayoutJob {
    let mut out = LayoutJob {
        text: job.text[range.clone()].to_string(),
        wrap: egui::text::TextWrapping {
            max_width: f32::INFINITY,
            ..Default::default()
        },
        ..Default::default()
    };
    for section in &job.sections {
        let start = section.byte_range.start.0.max(range.start);
        let end = section.byte_range.end.0.min(range.end);
        if start >= end {
            continue;
        }
        let mut format = section.format.clone();
        format.extra_letter_spacing = extra;
        out.sections.push(egui::text::LayoutSection {
            // 被上一行截断的 section 不再重复它的前导空白。
            leading_space: if section.byte_range.start.0 >= range.start {
                section.leading_space
            } else {
                0.0
            },
            wrap_indent: 0.0,
            byte_range: egui::text::ByteIndex(start - range.start)
                ..egui::text::ByteIndex(end - range.start),
            format,
        });
    }
    out
}

/// 占一块高 `height` 的版心宽区域，把绘制交给回调。抬头、落款、版记这些需要
/// 自己算横向位置的块都走这里。
pub(crate) fn place(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    height: f32,
    paint: impl FnOnce(&egui::Painter, egui::Rect),
) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(metrics.content, height), egui::Sense::hover());
    paint(ui.painter(), rect);
}

/// 把若干行叠放在版心内的一个块里。`left` 是块左沿相对版心左沿的偏移，
/// `align` 同时决定每行的对齐方式和锚点位置。
pub(crate) fn stacked(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    galleys: &[Arc<egui::Galley>],
    left: f32,
    width: f32,
    align: Align,
) {
    let height = galleys.iter().map(|galley| galley.size().y).sum::<f32>();
    place(ui, metrics, height, |painter, rect| {
        let anchor = match align {
            Align::Center => rect.left() + left + width / 2.0,
            Align::Max => rect.left() + left + width,
            _ => rect.left() + left,
        };
        let mut y = rect.top();
        for galley in galleys {
            // 右对齐按字形实际右缘（mesh_bounds.max.x）摆位，精确落在锚点上；
            // 用 size() 会算入行前 leading，产生 1~4px 错位。空行等无字形时兜底。
            let pos = match align {
                Align::Max => {
                    let right = if galley.mesh_bounds.max.x.is_finite() {
                        galley.mesh_bounds.max.x
                    } else {
                        galley.size().x
                    };
                    egui::pos2(anchor - right, y)
                }
                _ => egui::pos2(anchor, y),
            };
            painter.galley(pos, galley.clone(), theme::paper::ink());
            // 落款、联合落款这些逐行摆位的地方也要能画要素标注（无标记时是空操作）。
            marks::paint_galley_marks(painter, metrics, pos, galley);
            y += galley.size().y;
        }
    });
}

/// 排一行文字并返回 galley：`width` 为换行宽度，`align` 为行内对齐。
pub(crate) fn line_galley(
    ui: &egui::Ui,
    metrics: &Metrics,
    text: &str,
    font: FontId,
    width: f32,
    align: Align,
) -> Arc<egui::Galley> {
    let mut job = job(width);
    job.halign = align;
    job.append(text, 0.0, text_format(font, metrics.line));
    layout(ui, job)
}

/// 首行缩进用两个全角空格实现：仿宋的全角空格正好一个字宽，
/// 两个即 2 字，与 Word 的 640 缇一致。
pub(crate) fn indent(count: f32) -> String {
    "\u{3000}".repeat(count as usize)
}

/// 一行文字里的一段：字面和字号可以与相邻段不同。
pub(crate) struct TextRun<'a> {
    pub(crate) text: &'a str,
    pub(crate) family: &'a str,
    pub(crate) size: f32,
}

/// 一行文字的整段渲染（居中标题、缩进标题等都走这里）。
pub(crate) fn line_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    text: &str,
    family: &str,
    size: f32,
    align: Align,
) {
    line_block_runs(ui, metrics, &[TextRun { text, family, size }], align);
}

/// 同 [`line_block`]，但一行里可以换字面：研究报告的表题就是"表 1"
/// 标签接题名，两段共用一行、一起居中。
pub(crate) fn line_block_runs(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    runs: &[TextRun<'_>],
    align: Align,
) {
    line_block_runs_spaced(ui, metrics, runs, align, metrics.line);
}

/// 同 [`line_block_runs`]，行距另给：比正文小的字（研究报告的图题、表题）
/// 若仍占正文的行框，字下方会多出一截空，挤在图与正文、表题与表格之间。
pub(crate) fn line_block_runs_spaced(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    runs: &[TextRun<'_>],
    align: Align,
    line: f32,
) {
    let mut job = job(metrics.content);
    job.halign = align;
    for run in runs {
        // 标题、附件名这类整行文字已是纯文本，只可能还带着花脸稿哨兵：
        // 按块打标记，没有哨兵时就是原样一段。
        marks::append_marked_text(
            &mut job,
            metrics,
            run.text,
            text_format(metrics.font(run.family, run.size), line),
        );
    }
    if matches!(align, Align::Center | Align::Max) {
        // halign 只让 galley 内部每行相对自身宽度对齐，经 Label 摆到光标处后，
        // 单行标题会偏左、多行才看似居中/靠右。这里把 galley 的锚点直接放到
        // 版心中线（居中）或右沿（靠右），让每一行都相对版心宽对齐，与 Word 一致。
        let galley = layout(ui, job);
        let height = galley.size().y;
        let rows = row_spans(&galley);
        place(ui, metrics, height, |painter, rect| {
            let x = if align == Align::Center {
                rect.left() + metrics.content / 2.0
            } else {
                rect.left() + metrics.content
            };
            let origin = egui::pos2(x, rect.top());
            push_galley_tints(metrics, &galley, origin);
            marks::paint_galley_marks(painter, metrics, origin, &galley);
            painter.galley(origin, galley, theme::paper::ink());
            mark_gutter_rows(metrics, rect, &rows);
        });
    } else {
        let galley = layout(ui, job);
        let rows = row_spans(&galley);
        let tints = galley.clone();
        let rect = ui.add(egui::Label::new(galley)).rect;
        push_galley_tints(metrics, &tints, rect.left_top());
        marks::paint_galley_marks(ui.painter(), metrics, rect.left_top(), &tints);
        mark_gutter_rows(metrics, rect, &rows);
    }
}

/// 整行合成加粗：仿宋没有粗体字面，公文格式的三、四级标题与 PDF 的描边
/// 加粗一样，用微移重绘原字形补出笔画。含公式的标题仍走 `title_line` 的
/// 混排路径，不应用这份纯文字加粗。
pub(crate) fn line_block_bold(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    text: &str,
    family: &str,
    size: f32,
    align: Align,
) {
    let mut job = job(metrics.content);
    job.halign = align;
    marks::append_marked_text(
        &mut job,
        metrics,
        text,
        text_format(metrics.font(family, size), metrics.line),
    );
    let galley = layout(ui, job);
    let rows = row_spans(&galley);
    let glyphs = galley
        .rows
        .iter()
        .map(|row| row.glyphs.len())
        .sum::<usize>();
    if align == Align::Center {
        let height = galley.size().y;
        place(ui, metrics, height, |painter, rect| {
            let origin = egui::pos2(rect.left() + metrics.content / 2.0, rect.top());
            push_galley_tints(metrics, &galley, origin);
            marks::paint_galley_marks(painter, metrics, origin, &galley);
            painter.galley(origin, galley.clone(), theme::paper::ink());
            if glyphs > 0 {
                paint_synthetic_bold_galley(painter, origin, &galley, 0..glyphs);
            }
            mark_gutter_rows(metrics, rect, &rows);
        });
    } else {
        let tints = galley.clone();
        let rect = ui.add(egui::Label::new(galley.clone())).rect;
        push_galley_tints(metrics, &tints, rect.left_top());
        marks::paint_galley_marks(ui.painter(), metrics, rect.left_top(), &tints);
        if glyphs > 0 {
            paint_synthetic_bold_galley(ui.painter(), rect.left_top(), &galley, 0..glyphs);
        }
        mark_gutter_rows(metrics, rect, &rows);
    }
}

/// 把一段 galley 每一行的底色矩形交给 [`Metrics::push_tint`]：横向从第一个有墨的字
/// 起到行尾最后一个字止（行首缩进的空白不压底色），纵向按 [`row_tint_offset`]
/// 让字坐在色块正中——与公文正文 `clickable_justified_job` 同一口径。
pub(crate) fn push_galley_tints(metrics: &Metrics, galley: &egui::Galley, origin: egui::Pos2) {
    for row in &galley.rows {
        let Some(ink) = first_ink(&row.glyphs, 0..row.glyphs.len()) else {
            continue;
        };
        let Some(last) = row.glyphs.last() else {
            continue;
        };
        let left = origin.x + row.pos.x + row.glyphs[ink].pos.x;
        let right = origin.x + row.pos.x + last.max_x();
        let top = origin.y + row.pos.y + row_tint_offset(row);
        metrics.push_tint(tint_rect(left, right, top, row.size.y));
    }
}

/// 一行底色的矩形：左右各外扩 3、上下各 1，与公文正文的行底色一致。
pub(crate) fn tint_rect(left: f32, right: f32, top: f32, height: f32) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(left, top),
        egui::pos2(right.max(left + 1.0), top + height),
    )
    .expand2(egui::vec2(3.0, 1.0))
}

/// 一段文字里每一行相对段首的上沿、行高与基线。
pub(crate) fn row_spans(galley: &egui::Galley) -> Vec<(f32, f32, f32)> {
    galley
        .rows
        .iter()
        .map(|row| (row.pos.y, row.size.y, gutter::row_baseline(row, row.pos.y)))
        .collect()
}

/// 把一段已经排好的文字逐行记进行号刻度。`rect` 是这一段占住的版心区域，
/// 行的横坐标一律取版心左沿：正文怎么缩进、标题怎么居中，页边那一列都不跟着晃。
pub(crate) fn mark_gutter_rows(metrics: &Metrics, rect: egui::Rect, rows: &[(f32, f32, f32)]) {
    for &(top, height, baseline) in rows {
        metrics.mark_sourced_row(
            egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.top() + top),
                egui::vec2(rect.width(), height),
            ),
            rect.top() + baseline,
        );
    }
}

/// 正文段落：仿宋三号、首行缩进 2 字，两端对齐；行内保留加粗与括号楷体。
pub(crate) fn body_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    text: &str,
    first_line_indent: bool,
) {
    numbered_body_block(
        ui,
        metrics,
        text,
        &[],
        first_line_indent,
        export::line_is_parenthesized_only(text),
    );
}

/// 同 [`body_block`]，`numbers` 范围内的列表编号换宋体西文数字（见 [`append_numbered_inline`]）。
pub(crate) fn numbered_body_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    text: &str,
    numbers: &[Range<usize>],
    first_line_indent: bool,
    standalone_parens: bool,
) {
    let mut job = job(metrics.content);
    let normal = metrics.body_font();
    if first_line_indent {
        job.append(
            &indent(INDENT_CHARS),
            0.0,
            text_format(normal.clone(), metrics.line),
        );
    }
    let bold_ranges =
        append_numbered_inline(&mut job, metrics, text, &normal, numbers, standalone_parens);
    let bold_ranges = metrics.paragraph_bold(job.text.chars().count(), bold_ranges);
    draw_justified_with_bold_ranges(ui, metrics, job, &bold_ranges);
}

/// 居中 / 居右区的一行：正文字体、不缩进，整行相对版心居中或靠右，与 Word 的
/// 居中 / 右对齐段落、TeX 的 `\centering` / `\raggedleft` 一致。行内加粗与括号
/// 楷体照正文；一行太长折行时，每一行各自居中或靠右。
pub(crate) fn aligned_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    text: &str,
    align: export::LineAlign,
) {
    // 研究报告的对齐行里可以写公式：`$...$` 与文字混排，整行 `$$...$$` 是
    // 独立公式，都按这一行的对齐方式放（与 PDF 一致）。
    if metrics.math {
        let flow_align = match align {
            export::LineAlign::Center => Align::Center,
            export::LineAlign::Right => Align::Max,
        };
        let style = math_flow::FlowStyle::aligned(
            metrics,
            flow_align,
            export::line_is_parenthesized_only(text),
        );
        if let Some((src, mark)) = math_flow::display_source(text) {
            math_flow::display_line(ui, metrics, &src, mark, &style);
            return;
        }
        if math_flow::has_math(text) {
            math_flow::flow(ui, metrics, text, &style);
            return;
        }
    }
    let mut job = job(metrics.content);
    job.halign = match align {
        export::LineAlign::Center => Align::Center,
        export::LineAlign::Right => Align::Max,
    };
    let bold_ranges = append_inline_with_bold_ranges(&mut job, metrics, text, &metrics.body_font());
    let bold_ranges = metrics.paragraph_bold(job.text.chars().count(), bold_ranges);
    // 合成粗体按字形下标画（见 `glyph_ranges`）。
    let bold_ranges = glyph_ranges(&job.text, &bold_ranges);
    // halign 让每行相对 galley 原点对齐，所以原点要放在版心中线或右沿上，
    // 道理同 `line_block_runs` 的居中分支。
    let galley = layout(ui, job);
    let height = galley.size().y;
    let rows = row_spans(&galley);
    place(ui, metrics, height, |painter, rect| {
        let x = match align {
            export::LineAlign::Center => rect.left() + metrics.content / 2.0,
            export::LineAlign::Right => rect.left() + metrics.content,
        };
        let origin = egui::pos2(x, rect.top());
        push_galley_tints(metrics, &galley, origin);
        marks::paint_galley_marks(painter, metrics, origin, &galley);
        painter.galley(origin, galley.clone(), theme::paper::ink());
        for chars in &bold_ranges {
            paint_synthetic_bold_galley(painter, origin, &galley, chars.clone());
        }
        mark_gutter_rows(metrics, rect, &rows);
    });
}

/// 保持一个自然段的连续排版，同时把点击与高亮区域拆到每一行 Markdown 源码。
#[allow(clippy::too_many_arguments)]
pub(crate) fn clickable_body_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    text: &str,
    numbers: &[Range<usize>],
    first_line_indent: bool,
    standalone_parens: bool,
    segments: &[ClickableSourceSegment],
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
) {
    let mut job = job(metrics.content);
    let normal = metrics.body_font();
    let indent_chars = if first_line_indent {
        job.append(
            &indent(INDENT_CHARS),
            0.0,
            text_format(normal.clone(), metrics.line),
        );
        INDENT_CHARS as usize
    } else {
        0
    };
    let bold_ranges =
        append_numbered_inline(&mut job, metrics, text, &normal, numbers, standalone_parens);
    let bold_ranges = metrics.paragraph_bold(job.text.chars().count(), bold_ranges);
    let adjusted = segments
        .iter()
        .map(|segment| ClickableSourceSegment {
            source: segment.source.clone(),
            chars: if segment.chars.start == 0 {
                0..segment.chars.end + indent_chars
            } else {
                segment.chars.start + indent_chars..segment.chars.end + indent_chars
            },
        })
        .collect::<Vec<_>>();
    clickable_justified_job(
        ui,
        metrics,
        job,
        &adjusted,
        anchor,
        scroll_to_anchor,
        clicked,
        &bold_ranges,
    );
}

/// 一段命中范围里第一个有墨的字所在的下标；整段都是空白时返回 `None`。
///
/// 首行缩进的两个全角空格、编号对齐用的占位空格都排在正文前面，它们只是版式留白，
/// 高亮底色压上去会在行首拖出一截空框，观感很差。命中/点击范围仍按整段算，
/// 只有画底色时从第一个实字起笔。
pub(crate) fn first_ink(
    glyphs: &[egui::epaint::text::Glyph],
    range: Range<usize>,
) -> Option<usize> {
    let start = range.start;
    glyphs
        .get(range)?
        .iter()
        .position(|glyph| !glyph.chr.is_whitespace())
        .map(|offset| start + offset)
}

/// 一行的底色相对行框要挪多少：负值表示往上提。
///
/// egui 把基线钉在字体 ascent 上，「行距减字高」的余量整块留在字的下面。底色若照
/// 行框铺满，字就贴着上沿、下面空出小半行的色带。这里按这一行真正的字框取中，
/// 把整块底色往上挪半格余量，字便坐在色块的垂直正中；每行挪的量一样，连着几行
/// 亮起来时上下仍是严丝合缝的。
pub(crate) fn row_tint_offset(row: &egui::epaint::text::Row) -> f32 {
    let band = row
        .glyphs
        .iter()
        .fold(None, |band: Option<(f32, f32)>, glyph| {
            let top = glyph.pos.y - glyph.font_ascent;
            let bottom = top + glyph.font_height;
            Some(match band {
                Some((above, below)) => (above.min(top), below.max(bottom)),
                None => (top, bottom),
            })
        });
    match band {
        Some((top, bottom)) => (top + bottom) / 2.0 - row.size.y / 2.0,
        None => 0.0,
    }
}

/// 为已经构造好的连续段落布局添加源码行级交互；紧缩段可借此保留标题/正文字体。
#[allow(clippy::too_many_arguments)]
pub(crate) fn clickable_justified_job(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    job: LayoutJob,
    segments: &[ClickableSourceSegment],
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
    synthetic_bold_chars: &[Range<usize>],
) {
    let base = layout(ui, job.clone());
    let rows = justified_rows(ui, &job, &base);
    // 合成粗体按字形下标逐行画，这里先把字符下标（含 `\n`）换算过去。
    let synthetic_bold_chars = glyph_ranges(&job.text, synthetic_bold_chars);
    let height = base.size().y;
    let (block_rect, _) =
        ui.allocate_exact_size(egui::vec2(metrics.content, height), egui::Sense::hover());
    let selection = text_selection(ui);
    let selected_chars = segments
        .iter()
        .map(|segment| {
            selection.as_ref().map_or_else(Vec::new, |selection| {
                selected_visible_chars(selection, &job.text, segment)
            })
        })
        .collect::<Vec<_>>();
    let with_caret = selection.is_none() && has_text_cursor(ui.ctx());
    let caret = with_caret
        .then(|| caret_char_for_segments(ui.ctx(), &job.text, segments))
        .flatten();
    // 竖线压在字上面，等字画完再画：（行号、行内下标、行左上角、底色偏移、行高）。
    let mut caret_at = None;

    let mut row_start = 0usize;
    for (row_index, (placed, row_galley)) in base.rows.iter().zip(&rows).enumerate() {
        let row_end = row_start + placed.glyphs.len();
        // 行号认的是纸面上的行：一段排成几行就记几笔，跳转认第一段压在这一行上的
        // 源码行——一行文字横跨两条源码行时，报的号指向它起头的那一条。光标落在
        // 哪一行是排版时按可见字对位出来的（`caret`），记给号栏：长段折行时只有
        // 光标所在那一行的号亮，不是整段一起亮。
        let caret_here = caret.is_some_and(|(index, _)| {
            segments.get(index).is_some_and(|segment| {
                caret_in_row(
                    caret,
                    index,
                    segment,
                    segment.chars.start.max(row_start),
                    segment.chars.end.min(row_end),
                )
                .is_some()
            })
        });
        metrics.mark_precise_row(
            egui::Rect::from_min_size(
                egui::pos2(block_rect.left(), block_rect.top() + placed.pos.y),
                egui::vec2(metrics.content, placed.size.y),
            ),
            gutter::row_baseline(placed, block_rect.top() + placed.pos.y),
            segments
                .iter()
                .find(|segment| segment.chars.start < row_end && row_start < segment.chars.end)
                .map(|segment| segment.source.clone()),
            caret_here,
        );
        for (segment_index, segment) in segments.iter().enumerate() {
            let start = segment.chars.start.max(row_start);
            let end = segment.chars.end.min(row_end);
            if start >= end {
                continue;
            }
            let local_start = start - row_start;
            let local_end = end - row_start;
            let tint_top = row_tint_offset(placed);
            let row_rect = |from: usize, to: usize| {
                let left = row_galley
                    .pos_from_cursor(egui::text::CCursor::new(from))
                    .left();
                let right = row_galley
                    .pos_from_cursor(egui::text::CCursor::new(to))
                    .left()
                    .max(left + 1.0);
                egui::Rect::from_min_max(
                    block_rect.left_top() + placed.pos.to_vec2() + egui::vec2(left, tint_top),
                    block_rect.left_top()
                        + placed.pos.to_vec2()
                        + egui::vec2(right, tint_top + placed.size.y),
                )
                .expand2(egui::vec2(3.0, 1.0))
            };
            let ink_start = first_ink(&placed.glyphs, local_start..local_end);
            let rect = row_rect(local_start, local_end);
            let response = ui.interact(
                rect,
                egui::Id::unique((
                    "gw-preview-source-line",
                    segment.source.start,
                    segment.source.end,
                    row_index,
                )),
                egui::Sense::click(),
            );
            if response.clicked() {
                *clicked = Some(segment.source.clone());
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                note_hovered(ui, &segment.source);
            }
            let anchored = selection.is_none()
                && anchor.is_some_and(|anchor| {
                    !anchor.is_empty()
                        && anchor.start < segment.source.end
                        && segment.source.start < anchor.end
                });
            if anchored && *scroll_to_anchor {
                scroll_preview_to_rect(ui, rect);
                *scroll_to_anchor = false;
            }
            if let Some(ink_start) = ink_start
                && (anchored || response.hovered())
            {
                ui.painter().rect_filled(
                    row_rect(ink_start, local_end),
                    3.0,
                    if anchored {
                        anchor_tint(with_caret)
                    } else {
                        theme::paper::hover_tint()
                    },
                );
            }
            if let Some(char) = caret_in_row(caret, segment_index, segment, start, end) {
                super::cursor::paint_backdrop(
                    ui,
                    block_rect.left_top() + placed.pos.to_vec2(),
                    tint_top,
                    placed.size.y,
                    metrics.content,
                );
                caret_at = Some((
                    row_index,
                    char - row_start,
                    block_rect.left_top() + placed.pos.to_vec2(),
                    tint_top,
                    placed.size.y,
                ));
            }
            for selected in &selected_chars[segment_index] {
                let from = selected.start.max(start);
                let to = selected.end.min(end);
                if from < to {
                    ui.painter().rect_filled(
                        row_rect(from - row_start, to - row_start),
                        3.0,
                        theme::md::selection_bg(),
                    );
                }
            }
        }
        row_start = row_end;
    }

    paint_justified_rows(
        ui.painter(),
        metrics,
        block_rect.left_top(),
        &job,
        &base,
        rows.clone(),
    );
    if let Some((row_index, index, origin, tint_top, height)) = caret_at {
        paint_caret(ui, &rows[row_index], index, origin, tint_top, height);
    }
    for chars in &synthetic_bold_chars {
        paint_synthetic_bold_rows(
            ui.painter(),
            block_rect.left_top(),
            &base,
            &rows,
            chars.clone(),
        );
    }
}

/// 行内片段按导出规则上色：括号内文字楷体、字号随正文，粗体按设置沿用原字面或换专用字面。
///
/// 与 DOCX 的 `body_runs` 同一个切法：先按花脸稿哨兵切块，再在块内解析行内样式；
/// 没有哨兵时只有一块 `Same`，与从前逐字一致。
#[cfg(test)]
pub(crate) fn append_inline(job: &mut LayoutJob, metrics: &Metrics, text: &str, normal: &FontId) {
    let _ = append_inline_with_bold_ranges(job, metrics, text, normal);
}

pub(crate) fn append_inline_with_bold_ranges(
    job: &mut LayoutJob,
    metrics: &Metrics,
    text: &str,
    normal: &FontId,
) -> Vec<Range<usize>> {
    append_numbered_inline(
        job,
        metrics,
        text,
        normal,
        &[],
        export::line_is_parenthesized_only(text),
    )
}

/// 同 [`append_inline_with_bold_ranges`]，`numbers` 是段内列表编号的可见字符范围
/// （见 `LocatedBlock::generated_prefixes`）：编号不套括号楷体，与 PDF 一致。
/// `standalone_parens` 为真（整行只有括号内容）时括号字号随正文，
/// 否则按行内括号取 `metrics.paren_pt`（常规四号、领导阅件三号）。
pub(crate) fn append_numbered_inline(
    job: &mut LayoutJob,
    metrics: &Metrics,
    text: &str,
    normal: &FontId,
    numbers: &[Range<usize>],
    standalone_parens: bool,
) -> Vec<Range<usize>> {
    let mut bold_ranges = Vec::new();
    let mut previous = export::RedlineKind::Same;
    let pieces = export::numbered_inline_segments(text, numbers);
    // 会议纪要：「一是……」那一截换三号楷体，切点与 PDF、Word 同源。
    let spans = if metrics.enumeration_kai {
        let visible: String = pieces
            .iter()
            .map(|piece| piece.segment.text.as_str())
            .collect();
        export::minutes::enumeration_kai_spans(&visible)
    } else {
        Vec::new()
    };
    let mut offset = 0;
    for piece in &pieces {
        let segment = &piece.segment;
        for (part, kai) in export::minutes::kai_pieces(&segment.text, offset, &spans) {
            let font = if segment.parenthesized {
                let size = if standalone_parens {
                    metrics.body_pt
                } else {
                    metrics.paren_pt
                };
                metrics.font(theme::FONT_KAITI, size)
            } else if kai || (segment.kai && !segment.bold) {
                metrics.font(theme::FONT_KAITI, metrics.body_pt)
            } else if segment.bold && metrics.dedicated_bold {
                metrics.body_bold_font()
            } else {
                normal.clone()
            };
            let range = append_run(
                job,
                &part,
                marks::chunk_gap(metrics, previous, piece.kind),
                marks::mark_format(text_format(font, metrics.line), piece.kind),
            );
            // 括号内加粗仍保持楷体，用合成粗体叠绘；其余加粗按专用粗体设置走。
            if segment.bold && (segment.parenthesized || !metrics.dedicated_bold) {
                bold_ranges.push(range);
            }
            previous = piece.kind;
        }
        offset += segment.text.chars().count();
    }
    bold_ranges
}

/// 与导出一致：空段落和 HTML 包裹行不成段。
pub(crate) fn is_renderable_paragraph(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains("<div") && !text.contains("</div")
}

/// 一格字形的视觉中线在 galley 内的纵向位置：把每个字形按
/// (行顶 + 基线 − ascent) 取顶、按同式加 font_height 取底，再在所有字形里取最小
/// 顶、最大底求均值。
///
/// egui 把基线钉在字体 ascent 上，行距减字高的余量整块留在字下方；按 galley 几
/// 何居中字会贴着上沿。这里按字形真实框取中，让字坐在色块的正中（与
/// `row_tint_offset` 同思路，后者只对单行做这件事）。
pub(crate) fn galley_visual_midline(galley: &egui::Galley) -> f32 {
    let mut min_top: Option<f32> = None;
    let mut max_bottom: Option<f32> = None;
    for row in &galley.rows {
        for glyph in &row.glyphs {
            let top = row.pos.y + glyph.pos.y - glyph.font_ascent;
            let bottom = top + glyph.font_height;
            min_top = Some(min_top.map_or(top, |v| v.min(top)));
            max_bottom = Some(max_bottom.map_or(bottom, |v| v.max(bottom)));
        }
    }
    match (min_top, max_bottom) {
        (Some(top), Some(bottom)) => (top + bottom) / 2.0,
        _ => 0.0,
    }
}

/// 表格里排好的一格：锚点所在的行列、跨度与排好的字。
pub(crate) struct TableCellLayout {
    row: usize,
    column: usize,
    row_span: usize,
    column_span: usize,
    galley: Arc<egui::Galley>,
    justified: Vec<Arc<egui::Galley>>,
    synthetic_bold_chars: Vec<Range<usize>>,
    padding: f32,
    horizontal_padding: f32,
    align: ColumnAlignment,
    /// 格内的行内公式（只有研究报告版式才排），画格子时贴在 galley 的占位上。
    math: Vec<math_flow::MathSlot>,
}

/// 量好尺寸、还没落到纸上的表格：各列宽、各行高与每个锚点单元格。
///
/// 连续版式（公文预览）整张画在一处；红头呈批件要真分页，按行切成几段分别
/// 落在不同的页上（见 `red::red_place_table`），两处共用同一份量法与画法。
pub(crate) struct MeasuredTable {
    pub(crate) widths: Vec<f32>,
    pub(crate) row_heights: Vec<f32>,
    /// 表头行数（至少 1）：续页把前这几行整组重复一遍。
    pub(crate) header_rows: usize,
    cells: Vec<TableCellLayout>,
}

/// 楷体容器（研究引文、文框、序号表分组行）里行内强调的字面：
/// 非终端用黑体、不加粗不斜体；终端沿用主题映射后的楷体参数（终端下即终端黑体/等宽）。
pub(crate) fn kai_container_emphasis_font(metrics: &Metrics, size: f32) -> egui::FontId {
    if metrics.terminal {
        metrics.font(theme::FONT_KAITI, size)
    } else if metrics.research_fonts {
        metrics.font(theme::FONT_RESEARCH_HEI_PLAIN, size)
    } else {
        metrics.font(theme::FONT_HEITI, size)
    }
}

/// 表格格子的字面：表头黑体、序号表的分组行楷体、其余表格正文（仿宋 / 宋体）。
/// 字号一律是表格字号，楷体只换字面不换字号，与 Typst 模板、Word 一致。
fn table_cell_font(metrics: &Metrics, header: bool, group: bool) -> egui::FontId {
    let family = if header {
        metrics.table_header_family
    } else if group {
        theme::FONT_KAITI
    } else {
        metrics.table_family
    };
    metrics.font(family, metrics.table_pt)
}

/// 表格：字面、字号与格内行距跟着版式走（公文仿宋四号、21 磅；研究报告宋体
/// 小四、18 磅，见 [`Metrics`]），表头黑体居中。公文列宽与左右留白按 PDF 的
/// 内容宽分配规则换算；研究报告沿用智能网格。`content_width` 是表格占的版心宽度。
#[allow(clippy::too_many_arguments)]
pub(crate) fn measure_table(
    ui: &egui::Ui,
    metrics: &Metrics,
    rows: &[Vec<String>],
    aligns: &[export::ColumnAlign],
    spans: &[export::TableSpan],
    header_rows: usize,
    numbered: bool,
    content_width: f32,
) -> Option<MeasuredTable> {
    let columns = export::table_columns(rows, aligns, spans, header_rows);
    if columns.is_empty() || rows.is_empty() {
        return None;
    }
    let header_rows = header_rows.clamp(1, rows.len());
    let widths = if metrics.research_fonts {
        columns
            .iter()
            .map(|column| content_width * column.fraction)
            .collect::<Vec<_>>()
    } else {
        export::table::typst_column_widths(
            rows,
            aligns,
            spans,
            header_rows,
            content_width / metrics.pt(1.0),
        )
        .into_iter()
        .map(|width| metrics.pt(width))
        .collect()
    };
    let column_alignments = columns
        .iter()
        .map(|column| column.alignment)
        .collect::<Vec<_>>();
    let name_column = export::table::name_column(rows, header_rows);

    // 先排出所有锚点单元格，再由跨行单元格反推各物理行所需高度。
    let line = metrics.pt(metrics.table_line_pt);
    let mut cells = Vec::new();
    let mut row_heights = vec![line; rows.len()];
    for (row_index, row) in rows.iter().enumerate() {
        let header = row_index < header_rows;
        let font = table_cell_font(metrics, header, false);
        // 分组行的楷体：字号跟表格正文一致，只换字面。
        let group_font = table_cell_font(metrics, false, true);
        for column in 0..widths.len() {
            let span = export::table_span_at(spans, row_index, column);
            if span.is_some_and(|span| !span.is_anchor(row_index, column)) {
                continue;
            }
            // 序号表的分组行整格换楷体，字号不变；表头仍是黑体优先。
            let group = export::table::is_group_cell(
                numbered,
                spans,
                header_rows,
                widths.len(),
                row_index,
                column,
            );
            let cell_font = if group {
                group_font.clone()
            } else {
                font.clone()
            };
            // 加粗只改字重/合成粗，不抢分组行已经确定的楷体字面；普通格才用专门粗体。
            let bold_font = if group {
                cell_font.clone()
            } else if metrics.dedicated_bold {
                metrics.font(theme::FONT_BOLD, metrics.table_pt)
            } else {
                font.clone()
            };
            // 跨度理应落在网格内（`parse_table_cells` 保证矩形），但 `TableSpan`
            // 是普通结构体，起草页那边也在手改跨度；夹一下，排版错位总好过 panic。
            let row_span = span
                .map_or(1, |span| span.row_span)
                .min(rows.len() - row_index);
            let column_span = span
                .map_or(1, |span| span.column_span)
                .min(widths.len() - column);
            let width = widths[column..column + column_span].iter().sum::<f32>();
            let padding = metrics.pt(3.0).min(width * 0.12);
            let horizontal_padding = if metrics.research_fonts {
                padding
            } else {
                metrics.pt(6.0 * 72.0 / 72.27)
            };
            let text = row.get(column).map_or("", String::as_str);
            // egui 字形前进宽度会对齐像素；恰好两字宽时容许一个物理像素的
            // 舍入误差，避免缩放后把 PDF 放得下的「序号」误拆成两行。
            let rounding = 1.0 / ui.ctx().pixels_per_point();
            let mut cell_job = job((width - 2.0 * horizontal_padding + rounding).max(1.0));
            // 横向合并格跨列统一判定对齐，导出的 Word/TeX 与预览走同一条规则。
            let align = crate::export::table::resolve_cell_alignment(
                rows,
                spans,
                header_rows,
                &column_alignments,
                numbered,
                row_index,
                column,
            );
            cell_job.halign = match align {
                ColumnAlignment::Center => Align::Center,
                ColumnAlignment::Right => Align::RIGHT,
                ColumnAlignment::Left => Align::LEFT,
            };
            let has_math = metrics.math && math_flow::has_math(text);
            // 与导出同一套排布（`export::table::cell_plan`）：写了 `<br>` 的格按手写的
            // 行分；居中格按导出的格宽判定，多出 1–2 字横向压扁，再多按分词均衡换行。
            // 各行以 `\n` 接好。含公式的格只认手写换行，其余照旧自然折行。
            let fit = if !has_math {
                let twips = columns[column..column + column_span]
                    .iter()
                    .map(|column| column.twips)
                    .sum();
                let is_name = name_column == Some(column)
                    && !header
                    && !crate::document::table::has_cell_break(text);
                super::fit::table_cell(ui.ctx(), text, align, is_name, twips)
            } else {
                super::fit::Fit {
                    text: crate::document::table::cell_lines(text).join("\n"),
                    scale: 1.0,
                    plain_lines: false,
                }
            };
            let text = fit.text.as_str();
            if fit.compressed() {
                // 按格宽排会被折成两行：先排成一行再压。
                cell_job.wrap.max_width = f32::INFINITY;
            }
            // 表头整行黑体，不再认单元格里的加粗；正文格按 `**` 排粗体，
            // 与 DOCX 的 table_runs_sized、TeX 的 \GwBold 一致。括号换楷体那条
            // 规则只管正文，表格三端都不用；序号表的分组行整格换楷体是另一条，
            // 与 Word、Typst 模板同源（见 `export::table::is_group_cell`）。
            //
            // 研究报告的格子里有行内公式时走 `math_flow`：公式占位、画格子时贴图，
            // 与 PDF 的 longtblr 一样排成公式。
            let mut math = Vec::new();
            let mut synthetic_bold_chars = Vec::new();
            if fit.plain_lines {
                // 自动均衡折行的行已是纯文本：只按花脸稿哨兵切块，不再切行内 Markdown。
                let mut previous = export::RedlineKind::Same;
                for chunk in export::redline_chunks(text) {
                    let gap = marks::chunk_gap(metrics, previous, chunk.kind);
                    append_run(
                        &mut cell_job,
                        &chunk.text,
                        gap,
                        marks::mark_format(text_format(cell_font.clone(), line), chunk.kind),
                    );
                    previous = chunk.kind;
                }
            } else if has_math {
                let cell_text = if header {
                    export::plain_text(text)
                } else {
                    text.to_string()
                };
                let bold = if header { &cell_font } else { &bold_font };
                let kai = if header {
                    None
                } else if group {
                    Some(kai_container_emphasis_font(metrics, metrics.table_pt))
                } else if !metrics.terminal {
                    Some(metrics.font(theme::FONT_KAITI, metrics.table_pt))
                } else {
                    None
                };
                let style = math_flow::FlowStyle::block(
                    (cell_font.clone(), bold.clone()),
                    metrics.table_pt,
                    line,
                    cell_job.wrap.max_width,
                    kai,
                );
                math = math_flow::append_with_math(
                    ui,
                    metrics,
                    &mut cell_job,
                    &cell_text,
                    &style,
                    &mut synthetic_bold_chars,
                );
            } else if header {
                append_run(
                    &mut cell_job,
                    &export::plain_text(text),
                    0.0,
                    text_format(cell_font.clone(), line),
                );
            } else {
                // 与 DOCX 的 `table_runs_sized` 一样先按花脸稿哨兵切块。
                let mut previous = export::RedlineKind::Same;
                for chunk in export::redline_chunks(text) {
                    let mut gap = marks::chunk_gap(metrics, previous, chunk.kind);
                    for segment in export::inline_segments(&chunk.text) {
                        let segment_font = if segment.bold {
                            bold_font.clone()
                        } else if segment.kai {
                            // 研究序号表分组行底色已是楷体，里面的强调改排黑体不加粗
                            // （metrics.math 为研究预览版式标志；公文分组行不在本次范围）。
                            if group && metrics.math {
                                kai_container_emphasis_font(metrics, metrics.table_pt)
                            } else {
                                group_font.clone()
                            }
                        } else {
                            cell_font.clone()
                        };
                        let range = append_run(
                            &mut cell_job,
                            &segment.text,
                            std::mem::take(&mut gap),
                            marks::mark_format(text_format(segment_font, line), chunk.kind),
                        );
                        if segment.bold && !metrics.dedicated_bold {
                            synthetic_bold_chars.push(range);
                        }
                        previous = chunk.kind;
                    }
                }
            }
            // 合成粗体按字形下标逐行画（见 `glyph_ranges`）：格内 `<br>` 的换行占
            // 字符下标却不产生字形，不换算就会在第二行起按字符下标索引字形而越界。
            let synthetic_bold_chars = glyph_ranges(&cell_job.text, &synthetic_bold_chars);
            let base = layout(ui, cell_job.clone());
            let justified = if align == ColumnAlignment::Left
                && !group
                && base.rows.len() > 1
                && typeset::contains_han(&cell_job.text)
            {
                justified_rows(ui, &cell_job, &base)
            } else {
                Vec::new()
            };
            let galley = super::fit::squeeze(base, fit.scale);
            if row_span == 1 {
                row_heights[row_index] =
                    row_heights[row_index].max(galley.size().y + 2.0 * padding);
            }
            cells.push(TableCellLayout {
                row: row_index,
                column,
                row_span,
                column_span,
                galley,
                justified,
                synthetic_bold_chars,
                padding,
                horizontal_padding,
                align,
                math,
            });
        }
    }

    for cell in cells.iter().filter(|cell| cell.row_span > 1) {
        let current = row_heights[cell.row..cell.row + cell.row_span]
            .iter()
            .sum::<f32>();
        let required = cell.galley.size().y + 2.0 * cell.padding;
        if required > current {
            let extra = (required - current) / cell.row_span as f32;
            for height in &mut row_heights[cell.row..cell.row + cell.row_span] {
                *height += extra;
            }
        }
    }

    Some(MeasuredTable {
        widths,
        row_heights,
        header_rows,
        cells,
    })
}

impl MeasuredTable {
    pub(crate) fn width(&self) -> f32 {
        self.widths.iter().sum()
    }

    /// 第 `row` 行起、不能在中间断开的一段行：纵向合并格跨到哪一行，这一段
    /// 就至少到哪一行。返回这一段的结束行（不含）。
    pub(crate) fn unbreakable_end(&self, row: usize) -> usize {
        let mut end = row + 1;
        let mut index = row;
        while index < end {
            for cell in self.cells.iter().filter(|cell| cell.row == index) {
                end = end.max(cell.row + cell.row_span);
            }
            index += 1;
        }
        end.min(self.row_heights.len())
    }

    /// 把 `rows` 这几行自上而下紧挨着画在 `origin` 处，返回每行的
    /// `(行号, 行框, 基线)`，供页边行号与点击回跳用。
    ///
    /// `rows` 里每个锚点格跨到的行必须也在其中且紧挨着——按
    /// [`Self::unbreakable_end`] 切段就能保证；表头（前 `header_rows` 行）的纵向合并
    /// 不越过表头，续页时可以整组拼在前面重复一遍。
    pub(crate) fn paint_rows(
        &self,
        painter: &egui::Painter,
        metrics: &Metrics,
        origin: egui::Pos2,
        rows: &[usize],
    ) -> Vec<(usize, egui::Rect, f32)> {
        let stroke = Stroke::new(1.0_f32.max(metrics.scale), theme::paper::ink());
        let mut x_offsets = vec![origin.x];
        for width in &self.widths {
            x_offsets.push(x_offsets.last().copied().unwrap_or(origin.x) + width);
        }
        // 各行在这一段里的上沿；不在这一段里的行没有位置。
        let mut tops = vec![None; self.row_heights.len()];
        let mut y = origin.y;
        for &row in rows {
            tops[row] = Some(y);
            y += self.row_heights[row];
        }
        let cell_rect = |cell: &TableCellLayout| {
            let top = tops[cell.row]?;
            let bottom = top
                + self.row_heights[cell.row..cell.row + cell.row_span]
                    .iter()
                    .sum::<f32>();
            Some(egui::Rect::from_min_max(
                egui::pos2(x_offsets[cell.column], top),
                egui::pos2(x_offsets[cell.column + cell.column_span], bottom),
            ))
        };

        let mut marked = Vec::with_capacity(rows.len());
        for &row in rows {
            let Some(top) = tops[row] else {
                continue;
            };
            let row_rect = egui::Rect::from_min_max(
                egui::pos2(origin.x, top),
                egui::pos2(origin.x + self.width(), top + self.row_heights[row]),
            );
            // 表格一行就是纸面上的一行，哪怕某个单元格里的字折了两行：看稿的人指的
            // 是「表里第几行」，页边的号必须跟着表行走，不能跟着单元格里的折行走。
            // 与下方 `painter.galley` 的 top 同算法，按字形框取中，号才贴字。
            let baseline = self
                .cells
                .iter()
                .filter(|cell| cell.row == row)
                .find_map(|cell| {
                    let rect = cell_rect(cell)?;
                    let top = rect.center().y - galley_visual_midline(&cell.galley);
                    cell.galley
                        .rows
                        .first()
                        .map(|placed| gutter::row_baseline(placed, top + placed.pos.y))
                })
                .unwrap_or(row_rect.center().y);
            marked.push((row, row_rect, baseline));
        }

        for cell in &self.cells {
            let Some(rect) = cell_rect(cell) else {
                continue;
            };
            painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Inside);
            let anchor = match cell.align {
                ColumnAlignment::Center => rect.center().x,
                ColumnAlignment::Right => rect.right() - cell.horizontal_padding,
                ColumnAlignment::Left => rect.left() + cell.horizontal_padding,
            };
            // 按字形框居中，不用 galley 几何居中：行距 21 磅比字高多出来的余量整块
            // 留在字下方，几何居中字会贴着上沿偏上半格。
            let top = rect.center().y - galley_visual_midline(&cell.galley);
            let origin = egui::pos2(anchor, top);
            if cell.justified.is_empty() {
                marks::paint_galley_marks(painter, metrics, origin, &cell.galley);
                painter.galley(origin, cell.galley.clone(), theme::paper::ink());
                for chars in &cell.synthetic_bold_chars {
                    paint_synthetic_bold_galley(painter, origin, &cell.galley, chars.clone());
                }
            } else {
                paint_justified_rows(
                    painter,
                    metrics,
                    origin,
                    &cell.galley.job,
                    &cell.galley,
                    cell.justified.clone(),
                );
                for chars in &cell.synthetic_bold_chars {
                    paint_synthetic_bold_rows(
                        painter,
                        origin,
                        &cell.galley,
                        &cell.justified,
                        chars.clone(),
                    );
                }
            }
            if cell.justified.is_empty() {
                math_flow::paint_slots(painter, metrics, origin, &cell.galley, &cell.math);
            } else {
                math_flow::paint_justified_slots(
                    painter,
                    metrics,
                    origin,
                    &cell.galley,
                    &cell.justified,
                    &cell.math,
                );
            }
        }
        marked
    }
}

/// 连续版式里的表格：整张占满版心宽度，一次画完。
pub(crate) fn table_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    rows: &[Vec<String>],
    aligns: &[export::ColumnAlign],
    spans: &[export::TableSpan],
    header_rows: usize,
    numbered: bool,
) {
    let Some(table) = measure_table(
        ui,
        metrics,
        rows,
        aligns,
        spans,
        header_rows,
        numbered,
        metrics.content,
    ) else {
        return;
    };
    let total_height = table.row_heights.iter().sum::<f32>();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(metrics.content, total_height),
        egui::Sense::hover(),
    );
    let all_rows = (0..table.row_heights.len()).collect::<Vec<_>>();
    for (_, row_rect, baseline) in table.paint_rows(ui.painter(), metrics, rect.min, &all_rows) {
        metrics.mark_sourced_row(row_rect, baseline);
    }
}

/// 表格每一行对应的那一行 Markdown 源码：表头是前 `header_rows` 行，分隔行
/// 不进正文，其后一行一行对应。点击回跳、页边行号与命中底色都按它走。
pub(crate) struct TableRowSources {
    rows: Vec<Range<usize>>,
    /// 分隔行（`|---|---|`）。它不对应纸面上的哪一行，但属于表头那一组：
    /// 光标停在这里时亮表头，否则光标在表里上下移动经过它会闪一下。
    separator: Option<Range<usize>>,
    header_rows: usize,
}

impl TableRowSources {
    pub(crate) fn new(
        markdown: &str,
        range: &Range<usize>,
        row_count: usize,
        header_rows: usize,
    ) -> Self {
        let mut lines = Vec::new();
        let mut start = range.start;
        for line in markdown
            .get(range.clone())
            .unwrap_or_default()
            .split_inclusive('\n')
        {
            let content = line.trim_end_matches(['\r', '\n']);
            lines.push(start..start + content.len());
            start += line.len();
        }
        let rows = (0..row_count)
            .map(|row| {
                let line = if row < header_rows { row } else { row + 1 };
                lines.get(line).cloned().unwrap_or_else(|| range.clone())
            })
            .collect();
        Self {
            rows,
            separator: lines.get(header_rows).cloned(),
            header_rows,
        }
    }

    /// 第 `row` 行的源码。
    pub(crate) fn row(&self, row: usize) -> &Range<usize> {
        &self.rows[row]
    }

    /// `anchor` 是否落在第 `row` 行上；落在分隔行上算表头各行。
    pub(crate) fn hit(&self, row: usize, anchor: &Range<usize>) -> bool {
        let hit = |source: &Range<usize>| anchor.start < source.end && source.start < anchor.end;
        hit(&self.rows[row]) || (row < self.header_rows && self.separator.as_ref().is_some_and(hit))
    }
}

/// 连续版式里来自源码的表格：与 [`table_block`] 同量同画，但每一行各自对应一行
/// Markdown 源码——悬停、点击、命中底色与页边行号都按行走，光标在哪一行就只亮
/// 哪一行，不再整张表一起亮。红头呈批件的分页表格也是这样按行亮的。
#[allow(clippy::too_many_arguments)]
pub(crate) fn clickable_table(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    markdown: &str,
    range: &Range<usize>,
    rows: &[Vec<String>],
    aligns: &[export::ColumnAlign],
    spans: &[export::TableSpan],
    header_rows: usize,
    numbered: bool,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
) {
    let Some(table) = measure_table(
        ui,
        metrics,
        rows,
        aligns,
        spans,
        header_rows,
        numbered,
        metrics.content,
    ) else {
        return;
    };
    let row_count = table.row_heights.len();
    let sources = TableRowSources::new(markdown, range, row_count, table.header_rows);
    let total_height = table.row_heights.iter().sum::<f32>();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(metrics.content, total_height),
        egui::Sense::hover(),
    );
    // 底色压在表格线和字下面：先占位，量出各行的框再回填。
    let backdrops = (0..row_count)
        .map(|_| ui.painter().add(egui::Shape::Noop))
        .collect::<Vec<_>>();
    let all_rows = (0..row_count).collect::<Vec<_>>();
    let placed = table.paint_rows(ui.painter(), metrics, rect.min, &all_rows);
    let selection_active = text_selection(ui).is_some();
    for ((row, row_rect, baseline), backdrop) in placed.into_iter().zip(backdrops) {
        let source = sources.row(row);
        metrics.mark_row(row_rect, baseline, Some(source.clone()));
        let response = ui.interact(
            row_rect,
            egui::Id::unique(("gw-preview-table-row", range.start, range.end, row)),
            egui::Sense::click(),
        );
        if response.clicked() {
            *clicked = Some(source.clone());
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            note_hovered(ui, source);
        }
        let anchored = anchor.is_some_and(|anchor| !anchor.is_empty() && sources.hit(row, anchor));
        if anchored && *scroll_to_anchor {
            scroll_preview_to_rect(ui, row_rect);
            *scroll_to_anchor = false;
        }
        let shape = if anchored && selection_active {
            egui::Shape::rect_stroke(
                row_rect,
                0.0,
                Stroke::new(2.0, theme::md::selection_bg()),
                egui::StrokeKind::Inside,
            )
        } else if anchored || response.hovered() {
            egui::Shape::from(egui::epaint::RectShape::filled(
                row_rect,
                egui::CornerRadius::ZERO,
                if anchored {
                    theme::accent_soft()
                } else {
                    theme::paper::hover_tint()
                },
            ))
        } else {
            continue;
        };
        ui.painter().set(backdrop, shape);
    }
}

/// 画一个来自 Markdown 的块，并让它可以点：悬停时淡底提示，点击后把它在源码中的
/// 范围报给调用方；`anchor` 命中的块常亮，与编辑器里的高亮一一对应。
pub(crate) fn clickable(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    range: &Range<usize>,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    // 底色要压在文字下面：先占一个空图形位，量出块的范围后再回填。
    let backdrop = ui.painter().add(egui::Shape::Noop);
    // 块里画出来的行都算在这段源码名下，行号据此只编能改的行；画完立刻还原，
    // 否则紧跟其后的落款、版记会顶着这一块的范围被编号。
    metrics.enter_source(Some(range.clone()));
    let inner = ui.scope(add_contents).response.rect;
    metrics.enter_source(None);
    if !inner.is_positive() {
        return;
    }
    let rect = inner.expand2(egui::vec2(4.0, 1.0));
    let response = ui.interact(
        rect,
        egui::Id::unique(("gw-preview-block", range.start, range.end)),
        egui::Sense::click(),
    );
    if response.clicked() {
        *clicked = Some(range.clone());
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        note_hovered(ui, range);
    }
    // 查找命中通常只是块内的一小段文字；与块范围相交也要标亮，这样在“公文预览”
    // 模式中仍能看出当前命中位于哪一段。
    let anchored = anchor.is_some_and(|anchor| {
        !anchor.is_empty()
            && !range.is_empty()
            && anchor.start < range.end
            && range.start < anchor.end
    });
    if anchored && *scroll_to_anchor {
        scroll_preview_to_rect(ui, rect);
        *scroll_to_anchor = false;
    }
    if anchored && text_selection(ui).is_some() {
        ui.painter().set(
            backdrop,
            egui::Shape::rect_stroke(
                rect,
                3.0,
                Stroke::new(2.0, theme::md::selection_bg()),
                egui::StrokeKind::Inside,
            ),
        );
        return;
    }
    let fill = if anchored {
        theme::accent_soft()
    } else if response.hovered() {
        theme::paper::hover_tint()
    } else {
        return;
    };
    ui.painter().set(
        backdrop,
        egui::epaint::RectShape::filled(rect, egui::CornerRadius::same(3), fill),
    );
}

/// 同 [`clickable`]，但底色按行贴着文字画：块里的部件画字时经
/// [`Metrics::push_tint`] 交上每一行的底色矩形，悬停只亮鼠标下那一行，
/// 命中时整块逐行亮起，行首缩进不压底色——与公文正文的高亮观感一致。
/// 块里一行都没交（图片之类）时退回整块矩形。
pub(crate) fn clickable_rows(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    range: &Range<usize>,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    clickable_rows_scoped(
        ui,
        metrics,
        "",
        range,
        anchor,
        scroll_to_anchor,
        clicked,
        add_contents,
    );
}

/// 同 [`clickable_rows`]，另给同一个源码块在一帧里画出的多处（例如目录条目与
/// 正文标题）一个区分标记。两处若共用同一个 egui widget id，交互区会互相抢占，
/// 调试绘制还会在标题上叠出 “First use of widget ID …” 的告警框。
#[allow(clippy::too_many_arguments)]
pub(crate) fn clickable_rows_scoped(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    scope: &'static str,
    range: &Range<usize>,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let backdrop = ui.painter().add(egui::Shape::Noop);
    metrics.enter_source(Some(range.clone()));
    metrics.begin_tints();
    let inner = ui.scope(add_contents).response.rect;
    let tints = metrics.take_tints();
    metrics.enter_source(None);
    if !inner.is_positive() {
        return;
    }
    let tints = if tints.is_empty() {
        vec![inner.expand2(egui::vec2(4.0, 1.0))]
    } else {
        tints
    };
    let anchored = anchor.is_some_and(|anchor| {
        !anchor.is_empty()
            && !range.is_empty()
            && anchor.start < range.end
            && range.start < anchor.end
    });
    if anchored && *scroll_to_anchor {
        let whole = tints
            .iter()
            .skip(1)
            .fold(tints[0], |whole, rect| whole.union(*rect));
        scroll_preview_to_rect(ui, whole);
        *scroll_to_anchor = false;
    }
    let selection_active = text_selection(ui).is_some();
    let mut shapes = Vec::new();
    for (index, rect) in tints.iter().enumerate() {
        let id = if scope.is_empty() {
            egui::Id::unique(("gw-preview-row", range.start, range.end, index))
        } else {
            egui::Id::unique(("gw-preview-row", scope, range.start, range.end, index))
        };
        let response = ui.interact(*rect, id, egui::Sense::click());
        if response.clicked() {
            *clicked = Some(range.clone());
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            note_hovered(ui, range);
        }
        if anchored && selection_active {
            shapes.push(egui::Shape::rect_stroke(
                *rect,
                3.0,
                Stroke::new(2.0, theme::md::selection_bg()),
                egui::StrokeKind::Inside,
            ));
            continue;
        }
        let fill = if anchored {
            theme::accent_soft()
        } else if response.hovered() {
            theme::paper::hover_tint()
        } else {
            continue;
        };
        shapes.push(egui::Shape::from(egui::epaint::RectShape::filled(
            *rect,
            egui::CornerRadius::same(3),
            fill,
        )));
    }
    ui.painter().set(backdrop, egui::Shape::Vec(shapes));
}

/// 本帧鼠标悬停在哪个源码块上。版本对照要拿它去另一侧同步高亮，但悬停发生在
/// 版面深处的各个部件里，为一个只读的悬停结果给整条绘制链路都加一个出参不值得，
/// 所以记在 egui 的临时数据里：每帧开画前由 [`clear_hovered`] 清掉，画完读一次。
const HOVERED_SOURCE: &str = "gw-preview-hovered-source";

fn note_hovered(ui: &egui::Ui, range: &Range<usize>) {
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::unique(HOVERED_SOURCE), range.clone());
    });
}

/// 开画前清掉上一帧的悬停结果。
pub(crate) fn clear_hovered(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<Range<usize>>(egui::Id::unique(HOVERED_SOURCE)));
}

/// 本帧悬停的源码块（预览所画 Markdown 里的字节范围）。
pub(crate) fn hovered_source(ctx: &egui::Context) -> Option<Range<usize>> {
    ctx.data(|data| data.get_temp::<Range<usize>>(egui::Id::unique(HOVERED_SOURCE)))
}

/// 把目标放在可视区中部略偏上（约 40% 高度），给下方正文留下更多阅读空间。
pub(crate) fn scroll_preview_to_rect(ui: &mut egui::Ui, rect: egui::Rect) {
    let offset = ui.clip_rect().height() * 0.1;
    ui.scroll_to_rect(
        rect.translate(egui::vec2(0.0, offset)),
        Some(egui::Align::Center),
    );
}

/// 一张“纸”：白底、细边、内含公文版心。
pub(crate) fn sheet(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    // 又一张纸：页边的号栏按纸分段，不跨着纸缝连下去。
    metrics.next_page();
    ui.horizontal(|ui| {
        // 用量好的可见宽度而不是 available_width：滚动区里后者可能是无穷大。
        let side = ((metrics.viewport - metrics.page) / 2.0).max(0.0);
        ui.add_space(side);
        ui.vertical(|ui| {
            ui.set_max_width(metrics.page);
            let frame = super::paper::frame(metrics).show(ui, |ui| {
                let background = ui.painter().add(egui::Shape::Noop);
                // 页边距用 add_space 铺出来：`Margin` 是 i8，放大后会溢出。
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                ui.set_width(metrics.page);
                ui.add_space(metrics.margin_top);
                ui.horizontal_top(|ui| {
                    ui.add_space(metrics.margin_left);
                    ui.vertical(|ui| {
                        ui.set_width(metrics.content);
                        // 竖页取纸宽（短稿不铺出一整张高纸），横页取纸高。
                        let short_side = metrics.page.min(metrics.page_height);
                        ui.set_min_height((short_side - metrics.margin_top * 2.0).max(0.0));
                        ui.style_mut().visuals.override_text_color = Some(theme::paper::ink());
                        // 预览是拿来看版式和点回源码的，不做文字选择，
                        // 否则 Label 会把点击当成拖选吃掉。
                        ui.style_mut().interaction.selectable_labels = false;
                        add_contents(ui);
                    });
                });
                ui.add_space(metrics.margin_top);
                background
            });
            if metrics.terminal {
                super::research_terminal::paper(ui, metrics, frame.response.rect, frame.inner);
            } else {
                super::paper::decorate(ui, metrics, frame.response.rect, frame.inner);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表格行按源码行对应：两行表头、分隔行跳过、CRLF 换行不算进行内；
    /// 光标在分隔行上亮表头各行，正文行不亮。
    #[test]
    fn table_rows_map_to_source_lines_and_separator_lights_header() {
        let markdown =
            "前文\r\n| 甲 | 乙 |\r\n| 丙 | 丁 |\r\n| --- | --- |\r\n| 1 | 2 |\r\n| 3 | 4 |";
        let blocks = export::parse_markdown_located(markdown);
        let located = blocks
            .iter()
            .find(|located| matches!(located.block, export::MarkdownBlock::Table { .. }))
            .expect("应解析出表格");
        let export::MarkdownBlock::Table {
            rows, header_rows, ..
        } = &located.block
        else {
            unreachable!();
        };
        assert_eq!(*header_rows, 2);
        let sources = TableRowSources::new(markdown, &located.range, rows.len(), *header_rows);
        let texts = (0..rows.len())
            .map(|row| &markdown[sources.row(row).clone()])
            .collect::<Vec<_>>();
        assert_eq!(
            texts,
            ["| 甲 | 乙 |", "| 丙 | 丁 |", "| 1 | 2 |", "| 3 | 4 |"]
        );

        let line = |text: &str| {
            let start = markdown.find(text).unwrap();
            start..start + text.len()
        };
        let body = line("| 3 | 4 |");
        assert!(!sources.hit(2, &body));
        assert!(sources.hit(3, &body));
        let separator = line("| --- | --- |");
        assert!(sources.hit(0, &separator));
        assert!(sources.hit(1, &separator));
        assert!(!sources.hit(2, &separator));
    }

    #[test]
    fn serial_header_keeps_two_characters_on_one_line_like_pdf() {
        // 序号列宽按真实中文字体度量对齐 PDF，本机没有 runtime/fonts（CI）时跳过。
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let markdown = "<!-- [序号表] -->\n| 序号 | 工作内容 | 完成时限 | 完成地点 | 负责人 |\n| --- | --- | --- | --- | --- |\n| 风险排查 | | | | |\n| 1 | 全面开展风险排查，逐项落实整改措施。 | 本月底 | 各单位 | 张三 |";
        let blocks = export::parse_markdown(markdown);
        let export::MarkdownBlock::Table {
            rows,
            header_rows,
            aligns,
            spans,
            numbered,
        } = &blocks[1]
        else {
            panic!("应解析成序号表");
        };
        for zoom in [0.5, 1.0, 1.5, 2.0] {
            let metrics = Metrics::new(1000.0, Some(zoom));
            let mut measured = None;
            let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
                measured = measure_table(
                    ui,
                    &metrics,
                    rows,
                    aligns,
                    spans,
                    *header_rows,
                    *numbered,
                    metrics.content,
                );
            });
            let table = measured.unwrap();
            let header = &table.cells[0];
            assert_eq!(header.galley.text(), "序号", "缩放 {zoom}");
            assert_eq!(header.galley.rows.len(), 1, "缩放 {zoom} 下序号不应折行");
            let content = table.widths[0] - 2.0 * header.horizontal_padding;
            assert!(
                (content - metrics.pt(28.0)).abs() < 0.01,
                "PDF 序号列内容宽为两字"
            );
            assert!((table.width() - metrics.content).abs() < 0.01);
        }
    }

    #[test]
    fn left_table_cells_justify_all_but_the_last_line() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let text = "这是一段用于检查表格单元格两端对齐效果的长说明文字，应当在换行后撑满单元格，而末行仍保持自然宽度。";
        let rows = vec![
            vec!["左对齐".into(), "居中".into(), "右对齐".into()],
            vec![text.into(), text.into(), text.into()],
        ];
        let aligns = [
            export::ColumnAlign::Left,
            export::ColumnAlign::Center,
            export::ColumnAlign::Right,
        ];
        let mut measured = None;
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            measured = measure_table(ui, &metrics, &rows, &aligns, &[], 1, false, metrics.content);
        });
        let table = measured.expect("表格应排出");
        let left = table
            .cells
            .iter()
            .find(|cell| cell.row == 1 && cell.column == 0)
            .expect("左对齐格");
        assert!(left.galley.rows.len() > 1, "测试文字应自然折行");
        assert_eq!(left.justified.len(), left.galley.rows.len());
        let inner = table.widths[0] - 2.0 * left.horizontal_padding + 1.0 / ctx.pixels_per_point();
        let first = left.justified.first().expect("首行");
        assert!(
            (first.size().x - inner).abs() < 0.5,
            "非末行应撑满内容宽：{} != {inner}",
            first.size().x
        );
        assert!(left.justified.last().expect("末行").size().x < inner);
        for cell in table
            .cells
            .iter()
            .filter(|cell| cell.row == 1 && cell.column != 0)
        {
            assert!(cell.justified.is_empty(), "居中与右对齐格不应补字距");
        }
    }

    #[test]
    fn manual_cell_breaks_are_painted_as_separate_lines() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let blocks = export::parse_markdown(
            "| 单位 | 联系方式 |\n| --- | --- |\n| 办公室 | 张某 <br/> 电话：12345678 |",
        );
        let export::MarkdownBlock::Table {
            rows,
            header_rows,
            aligns,
            spans,
            numbered,
        } = &blocks[0]
        else {
            panic!("应解析成表格");
        };
        let mut measured = None;
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            measured = measure_table(
                ui,
                &metrics,
                rows,
                aligns,
                spans,
                *header_rows,
                *numbered,
                metrics.content,
            );
        });
        let table = measured.expect("表格应排出");
        let cell = table
            .cells
            .iter()
            .find(|cell| cell.row == 1 && cell.column == 1)
            .expect("联系方式格");
        assert_eq!(cell.galley.text(), "张某\n电话：12345678");
        assert_eq!(cell.galley.rows.len(), 2);
        assert!(table.row_heights[1] > table.row_heights[0]);
    }

    /// 合成粗体的区间是字形下标：换行不产生字形，字符下标要按它收缩。
    #[test]
    fn synthetic_bold_ranges_are_glyph_indexes() {
        let text = "甲乙\n丙丁戊";
        // 字形流是「甲乙丙丁戊」，字符下标 5 的「戊」是字形 4。
        let bold = 5..6;
        assert_eq!(glyph_ranges(text, &[bold]), vec![4..5]);
        // 跨换行的粗体区间两头都按字形数收缩。
        let across = 0..6;
        assert_eq!(glyph_ranges(text, &[across]), vec![0..5]);
        // 区间越界时贴到末尾，宁可少画也不 panic。
        let beyond = 9..12;
        assert_eq!(glyph_ranges(text, &[beyond]), vec![5..5]);
    }

    /// 连续、开头与末尾的手写换行都对应空行；切行时只吞换行本身，不错位、不丢字。
    #[test]
    fn manual_break_row_ranges_include_empty_lines() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let mut task = job(f32::INFINITY);
            task.append(
                "\n甲\n\n乙\n",
                0.0,
                text_format(metrics.body_font(), metrics.line),
            );
            let base = layout(ui, task.clone());
            assert_eq!(base.rows.len(), 5, "首行、中间空行与末尾空行都应保留");
            let ranges = row_byte_ranges(&task, &base);
            let slices = ranges
                .iter()
                .map(|range| &task.text[range.clone()])
                .collect::<Vec<_>>();
            assert_eq!(slices, vec!["", "甲", "", "乙", ""]);
        });
    }

    /// 回归：左对齐格里有手写换行（`<br>`）且第二行有粗体时，预览一排就闪退
    /// （`paint_synthetic_bold_rows` 拿含换行的字符下标索引长度 0 的字形数组）。
    /// 修好后逐行切片要正好拼回整段，换行后面的字一个都不能少。
    #[test]
    fn left_cell_with_manual_breaks_and_bold_paints_without_panicking() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let rows = vec![
            vec!["说明".to_string()],
            vec![
                "这是一段足够长的说明文字要在窄格里折成好几行才行<br>第二行联系人：**张三**"
                    .to_string(),
            ],
        ];
        let aligns = [export::ColumnAlign::Left];
        let mut measured = None;
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let table = measure_table(ui, &metrics, &rows, &aligns, &[], 1, false, 260.0)
                .expect("表格应排出");
            let all = (0..table.row_heights.len()).collect::<Vec<_>>();
            // 修复前这里在第二行越界 panic。
            table.paint_rows(ui.painter(), &metrics, egui::pos2(0.0, 0.0), &all);
            measured = Some(table);
        });
        let table = measured.expect("表格应排出");
        let cell = table
            .cells
            .iter()
            .find(|cell| cell.row == 1)
            .expect("正文格");
        assert!(cell.justified.len() > 2, "第一行应在窄格里折成多行");
        assert_eq!(cell.justified.len(), cell.galley.rows.len());
        assert_eq!(
            cell.justified.last().expect("末行").text(),
            "第二行联系人：张三"
        );
        for (index, galley) in cell.justified.iter().enumerate() {
            assert_eq!(galley.rows.len(), 1, "第 {index} 行只应排成一行");
            assert!(!galley.text().contains('\n'), "第 {index} 行不该带换行");
        }
        // 换行不产生字形，逐行切片拼起来应正好是整段去掉换行后的字。
        let joined = cell
            .justified
            .iter()
            .map(|galley| galley.text())
            .collect::<String>();
        let expected = cell
            .galley
            .text()
            .chars()
            .filter(|ch| *ch != '\n')
            .collect::<String>();
        assert_eq!(joined, expected);
    }

    /// 居中格不生成两端对齐行，但也走同一条字组粗体路径：手写换行之后的粗体
    /// 应按字形下标落在自己的字上，而不是错位或整个丢掉。
    #[test]
    fn centered_cell_keeps_bold_after_a_manual_break() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let rows = vec![
            vec!["说明".to_string()],
            vec!["开头<br>一二三四五**六**".to_string()],
        ];
        let aligns = [export::ColumnAlign::Center];
        let mut measured = None;
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let table = measure_table(ui, &metrics, &rows, &aligns, &[], 1, false, 300.0)
                .expect("表格应排出");
            let all = (0..table.row_heights.len()).collect::<Vec<_>>();
            table.paint_rows(ui.painter(), &metrics, egui::pos2(0.0, 0.0), &all);
            measured = Some(table);
        });
        let table = measured.expect("表格应排出");
        let cell = table
            .cells
            .iter()
            .find(|cell| cell.row == 1)
            .expect("正文格");
        assert_eq!(cell.galley.text(), "开头\n一二三四五六");
        assert!(cell.justified.is_empty(), "居中格不做两端对齐");
        // 「六」在字形流里是第 7 个（前两字 + 换行后的「一二三四五」）。
        assert_eq!(cell.synthetic_bold_chars, vec![7..8]);
    }

    #[test]
    fn centered_table_cells_squeeze_or_wrap_exactly_like_the_export() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let aligns = [export::ColumnAlign::Center, export::ColumnAlign::Left];
        // 第二列是带句读的长说明（居左），占去大部分宽度；第一列的居中格逐字加长，
        // 依次经过放得下、压缩、换行三种排布。
        let source = "国家发展和改革委员会办公厅综合司综合协调处政策研究室";
        let note = "这是一段很长的说明文字，用来占去表格的大部分宽度，好让第一列窄下来，看看居中格怎么排。";
        let (mut squeezed, mut wrapped) = (0, 0);
        for count in 2..=source.chars().count() {
            let long = source.chars().take(count).collect::<String>();
            let long = long.as_str();
            let rows = vec![
                vec!["项目".to_string(), "说明".to_string()],
                vec![long.to_string(), note.to_string()],
            ];
            let mut measured = None;
            let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
                measured =
                    measure_table(ui, &metrics, &rows, &aligns, &[], 1, false, metrics.content);
            });
            let table = measured.expect("表格应排出");
            let cell = table
                .cells
                .iter()
                .find(|cell| cell.row == 1 && cell.column == 0)
                .expect("长格");
            let twips = export::table_columns(&rows, &aligns, &[], 1)[0].twips;
            let inner = table.widths[0] - 2.0 * cell.horizontal_padding;
            match export::table::centered_cell_plan(long, false, twips) {
                Some((export::title::TitlePlan::Wrapped(lines), _)) => {
                    wrapped += 1;
                    assert_eq!(cell.galley.text(), lines.join("\n"));
                    assert_eq!(cell.galley.rows.len(), lines.len(), "{long}");
                }
                Some((export::title::TitlePlan::Compressed, _)) => {
                    squeezed += 1;
                    assert_eq!(cell.galley.rows.len(), 1, "{long}");
                    assert!(cell.galley.rect.width() <= inner, "{long}");
                }
                plan => {
                    assert!(plan.is_some(), "居中格应参与判定");
                    assert_eq!(cell.galley.text(), long);
                }
            }
        }
        assert!(
            squeezed > 0 && wrapped > 0,
            "压缩 {squeezed} 次、换行 {wrapped} 次"
        );
    }

    #[test]
    fn emphasis_uses_kai_at_body_size_without_touching_bold() {
        let metrics = Metrics::new(1000.0, Some(1.0));
        let mut job = LayoutJob::default();
        let _ = append_numbered_inline(
            &mut job,
            &metrics,
            "正文*重点*与**加粗**。",
            &metrics.body_font(),
            &[],
            false,
        );
        assert_eq!(job.text, "正文重点与加粗。");
        let format_of = |needle: &str| {
            let range = job.text.find(needle).unwrap();
            let section = job
                .sections
                .iter()
                .find(|section| {
                    section.byte_range.start.0 <= range && range < section.byte_range.end.0
                })
                .unwrap();
            section.format.clone()
        };
        let kai = format_of("重点");
        assert_eq!(
            kai.font_id.family,
            egui::FontFamily::Name(theme::FONT_KAITI.into())
        );
        assert_eq!(
            kai.font_id.size,
            metrics.font(theme::FONT_KAITI, metrics.body_pt).size
        );
        let bold = format_of("加粗");
        assert_ne!(
            bold.font_id.family,
            egui::FontFamily::Name(theme::FONT_KAITI.into())
        );
    }

    #[test]
    fn parentheses_use_kai_four_size_inline_and_body_size_standalone() {
        let plain = Metrics::new(1000.0, Some(1.0));
        let leader = Metrics::new(1000.0, Some(1.0))
            .with_leader_reading(Some(crate::models::LeaderReading { bold: false }));
        for (metrics, expected_paren) in [(plain, crate::preview::PAREN_PT), (leader, 16.0)] {
            for (text, standalone, expected_size) in [
                ("正文（附后）。", false, metrics.pt(expected_paren)),
                ("（附注）", true, metrics.body_font().size),
            ] {
                let mut job = LayoutJob::default();
                let _ = append_numbered_inline(
                    &mut job,
                    &metrics,
                    text,
                    &metrics.body_font(),
                    &[],
                    standalone,
                );
                assert_eq!(job.text, text);
                let needle = if standalone {
                    "（附注）"
                } else {
                    "（附后）"
                };
                let range = job.text.find(needle).unwrap();
                let section = job
                    .sections
                    .iter()
                    .find(|section| {
                        section.byte_range.start.0 <= range && range < section.byte_range.end.0
                    })
                    .unwrap();
                assert_eq!(
                    section.format.font_id.family,
                    egui::FontFamily::Name(theme::FONT_KAITI.into())
                );
                assert_eq!(
                    section.format.font_id.size, expected_size,
                    "{text} 括号字号"
                );
            }
        }
    }

    #[test]
    fn research_parentheses_follow_template_and_bold_stays_kai() {
        let _ = crate::preview::PAREN_PT;
        for (metrics, inline_pt, standalone_pt) in [
            (
                Metrics::research(1000.0, Some(1.0)),
                crate::preview::RESEARCH_BODY_PT,
                crate::preview::RESEARCH_BODY_PT,
            ),
            (
                Metrics::research_official(1000.0, Some(1.0)),
                crate::preview::PAREN_PT,
                crate::preview::RESEARCH_OFFICIAL_BODY_PT,
            ),
        ] {
            for (text, standalone, expected) in [
                ("正文（附后）。", false, inline_pt),
                ("（附注）", true, standalone_pt),
            ] {
                let mut job = LayoutJob::default();
                let _ = append_numbered_inline(
                    &mut job,
                    &metrics,
                    text,
                    &metrics.body_font(),
                    &[],
                    standalone,
                );
                let needle = if standalone {
                    "（附注）"
                } else {
                    "（附后）"
                };
                let range = job.text.find(needle).unwrap();
                let section = job
                    .sections
                    .iter()
                    .find(|section| {
                        section.byte_range.start.0 <= range && range < section.byte_range.end.0
                    })
                    .unwrap();
                assert_eq!(
                    section.format.font_id.family,
                    metrics.font(theme::FONT_KAITI, expected).family
                );
                assert_eq!(
                    section.format.font_id.size,
                    metrics.pt(expected),
                    "{text} 括号字号"
                );
            }
        }

        // 括号内加粗仍保持楷体，并用合成粗体（bold_ranges）叠加。
        let metrics = Metrics::research_official(1000.0, Some(1.0));
        let mut job = LayoutJob::default();
        let bold = append_numbered_inline(
            &mut job,
            &metrics,
            "正文（**重点**）",
            &metrics.body_font(),
            &[],
            false,
        );
        assert_eq!(job.text, "正文（重点）");
        let range = job.text.find("重点").unwrap();
        let section = job
            .sections
            .iter()
            .find(|section| section.byte_range.start.0 <= range && range < section.byte_range.end.0)
            .unwrap();
        assert_eq!(
            section.format.font_id.family,
            metrics
                .font(theme::FONT_KAITI, crate::preview::PAREN_PT)
                .family
        );
        assert_eq!(
            section.format.font_id.size,
            metrics.pt(crate::preview::PAREN_PT)
        );
        let chars = job.text.chars().count();
        let start = job.text[..range].chars().count();
        assert!(
            bold.iter().any(|r| r.start <= start && start + 2 <= r.end),
            "括号内加粗应进合成粗体范围：{bold:?} / {chars}"
        );
    }

    #[test]
    fn research_preview_emphasis_uses_kai_for_both_markers() {
        let metrics = Metrics::research(1000.0, Some(1.0));
        let mut job = LayoutJob::default();
        let _ = append_numbered_inline(
            &mut job,
            &metrics,
            "正文*重点*与_要点_。",
            &metrics.body_font(),
            &[],
            false,
        );
        assert_eq!(job.text, "正文重点与要点。");
        for needle in ["重点", "要点"] {
            let range = job.text.find(needle).unwrap();
            let section = job
                .sections
                .iter()
                .find(|section| {
                    section.byte_range.start.0 <= range && range < section.byte_range.end.0
                })
                .unwrap();
            assert_eq!(
                section.format.font_id.family,
                metrics.font(theme::FONT_KAITI, metrics.body_pt).family
            );
        }
    }

    /// 序号表的分组行在预览里排楷体（表头黑体、数据行表格正文），字号一律照旧。
    #[test]
    fn table_cells_pick_kai_for_the_numbered_group_row_only() {
        let metrics = Metrics::new(1000.0, Some(1.0));
        assert_eq!(
            table_cell_font(&metrics, false, true).family,
            egui::FontFamily::Name(theme::FONT_KAITI.into())
        );
        assert_eq!(
            table_cell_font(&metrics, false, false).family,
            egui::FontFamily::Name(metrics.table_family.into())
        );
        assert_eq!(
            table_cell_font(&metrics, true, false).family,
            egui::FontFamily::Name(metrics.table_header_family.into())
        );
        // 楷体只换字面，字号与同行的表格正文一致。
        assert_eq!(
            table_cell_font(&metrics, false, true).size,
            table_cell_font(&metrics, false, false).size
        );
    }

    #[test]
    fn preview_selection_follows_exact_visible_characters_across_source_lines() {
        let source = "第一行\n第二行";
        let selection = PreviewTextSelection {
            source: Arc::from(source),
            range: "第".len().."第一行\n第".len(),
        };
        let first = ClickableSourceSegment {
            source: 0.."第一行".len(),
            chars: 0..3,
        };
        let second = ClickableSourceSegment {
            source: "第一行\n".len()..source.len(),
            chars: 3..6,
        };
        assert_eq!(
            selected_visible_chars(&selection, "第一行第二行", &first),
            vec![1..3]
        );
        assert_eq!(
            selected_visible_chars(&selection, "第一行第二行", &second),
            vec![3..4]
        );
    }

    #[test]
    fn preview_selection_skips_markdown_marks_and_generated_prefix() {
        let source = "**重点**继续";
        let segment = ClickableSourceSegment {
            source: 0..source.len(),
            chars: 0..4,
        };
        let selection = PreviewTextSelection {
            source: Arc::from(source),
            range: 0.."**重点**".len(),
        };
        assert_eq!(
            selected_visible_chars(&selection, "重点继续", &segment),
            vec![0..2]
        );
        let mark_only = PreviewTextSelection {
            source: Arc::from(source),
            range: 0..2,
        };
        assert!(selected_visible_chars(&mark_only, "重点继续", &segment).is_empty());

        let source = "- 事项";
        let list = ClickableSourceSegment {
            source: 0..source.len(),
            chars: 0..5,
        };
        let selection = PreviewTextSelection {
            source: Arc::from(source),
            range: "- ".len()..source.len(),
        };
        assert_eq!(
            selected_visible_chars(&selection, "（一）事项", &list),
            vec![3..5]
        );
    }

    #[test]
    fn preview_paints_selected_fragments_without_cursor_anchor_fill() {
        fn collect(shape: &egui::Shape, selected: &mut usize, anchored: &mut usize) {
            match shape {
                egui::Shape::Rect(rect) if rect.fill == theme::md::selection_bg() => {
                    *selected += 1;
                }
                egui::Shape::Rect(rect) if rect.fill == theme::accent_soft() => {
                    *anchored += 1;
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, selected, anchored);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let source = "第一行\n第二行";
        let range = "第".len().."第一行\n第".len();
        let segments = [
            ClickableSourceSegment {
                source: 0.."第一行".len(),
                chars: 0..3,
            },
            ClickableSourceSegment {
                source: "第一行\n".len()..source.len(),
                chars: 3..6,
            },
        ];
        set_text_selection(&ctx, source, Some(range.clone()));
        let output = crate::test_support::run_ui(&ctx, Default::default(), |ui| {
            let metrics = Metrics::research(1000.0, Some(1.0));
            let mut scroll = false;
            let mut clicked = None;
            clickable_body_block(
                ui,
                &metrics,
                "第一行第二行",
                &[],
                false,
                false,
                &segments,
                Some(&range),
                &mut scroll,
                &mut clicked,
            );
        });
        let (mut selected, mut anchored) = (0, 0);
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut selected, &mut anchored);
        }
        assert_eq!(selected, 2, "两条源码行各自只画选中的那一截");
        assert_eq!(anchored, 0, "文字选区期间不能再画光标同步底色");
    }

    #[test]
    fn preview_caret_lands_before_the_matching_visible_character() {
        let caret = |source: &str, byte: usize, rendered: &str| {
            let segment = ClickableSourceSegment {
                source: 0..source.len(),
                chars: 0..rendered.chars().count(),
            };
            let cursor = PreviewTextCursor {
                source: Arc::from(source),
                byte,
            };
            caret_visible_char(&cursor, rendered, &segment)
        };
        assert_eq!(caret("第一行", 0, "第一行"), Some(0));
        assert_eq!(caret("第一行", "第一".len(), "第一行"), Some(2));
        assert_eq!(caret("第一行", "第一行".len(), "第一行"), Some(3), "段尾");
        // 停在粗体标记里：落到紧随其后的正文字前。
        let source = "**重点**继续";
        assert_eq!(caret(source, 1, "重点继续"), Some(0));
        assert_eq!(caret(source, "**重点*".len(), "重点继续"), Some(2));
        // 列表标记换成了纸面上的自动编号：光标在标记里时落在编号之后的第一个字前。
        assert_eq!(caret("- 事项", 0, "（一）事项"), Some(3));
        assert_eq!(caret("- 事项", "- 事".len(), "（一）事项"), Some(4));

        let source = "第一行\n第二行";
        let second = ClickableSourceSegment {
            source: "第一行\n".len()..source.len(),
            chars: 3..6,
        };
        let cursor = |byte| PreviewTextCursor {
            source: Arc::from(source),
            byte,
        };
        assert_eq!(
            caret_visible_char(&cursor(1), "第一行第二行", &second),
            None
        );
        assert_eq!(
            caret_visible_char(&cursor("第一行\n第".len()), "第一行第二行", &second),
            Some(4)
        );
    }

    #[test]
    fn preview_caret_paints_a_bar_over_a_lighter_anchor_fill() {
        fn collect(shape: &egui::Shape, stroke: Stroke, fills: &mut Vec<egui::Color32>) -> usize {
            match shape {
                egui::Shape::LineSegment { stroke: line, .. } if *line == stroke => 1,
                egui::Shape::Rect(rect) => {
                    fills.push(rect.fill);
                    0
                }
                egui::Shape::Vec(shapes) => shapes
                    .iter()
                    .map(|shape| collect(shape, stroke, fills))
                    .sum(),
                _ => 0,
            }
        }

        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let source = "第一行\n第二行";
        let segments = [
            ClickableSourceSegment {
                source: 0.."第一行".len(),
                chars: 0..3,
            },
            ClickableSourceSegment {
                source: "第一行\n".len()..source.len(),
                chars: 3..6,
            },
        ];
        let anchor = "第一行\n".len()..source.len();
        let paint = |caret: Option<usize>| {
            set_text_cursor(&ctx, source, caret);
            let mut stroke = Stroke::NONE;
            let output = crate::test_support::run_ui(&ctx, Default::default(), |ui| {
                stroke = Stroke::new(3.0, crate::preview::cursor::INK);
                let metrics = Metrics::research(1000.0, Some(1.0));
                let mut scroll = false;
                let mut clicked = None;
                clickable_body_block(
                    ui,
                    &metrics,
                    "第一行第二行",
                    &[],
                    false,
                    false,
                    &segments,
                    Some(&anchor),
                    &mut scroll,
                    &mut clicked,
                );
            });
            let mut fills = Vec::new();
            let bars = output
                .shapes
                .iter()
                .map(|clipped| collect(&clipped.shape, stroke, &mut fills))
                .sum::<usize>();
            (bars, fills)
        };
        let (bars, fills) = paint(Some("第一行\n第".len()));
        assert_eq!(bars, 3, "光标所在的字前画加粗竖线与上下端帽");
        assert!(fills.contains(&anchor_tint(true)));
        assert!(
            !fills.contains(&theme::accent_soft()),
            "有竖线时段落底色调淡"
        );

        let (bars, fills) = paint(None);
        assert_eq!(bars, 0);
        assert!(
            fills.contains(&theme::accent_soft()),
            "没有光标时仍是原来的底色"
        );
    }

    /// 研究报告按行高亮：带首行缩进的单行，底色从第一个实字起笔、不压缩进，
    /// 且字形框在底色里垂直居中（上下余量相差不过 1px）。
    #[test]
    fn row_tints_skip_indent_and_center_the_glyphs() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::research(1000.0, Some(1.0));
        let _ = crate::test_support::run_ui(&ctx, Default::default(), |ui| {
            let text = format!(
                "{}现在的任务就是很好的达到了所需要的效果",
                indent(INDENT_CHARS)
            );
            let mut probe = job(metrics.content);
            probe.append(&text, 0.0, text_format(metrics.body_font(), metrics.line));
            let galley = layout(ui, probe);
            let row = &galley.rows[0];
            let glyph = row.glyphs.iter().find(|g| !g.chr.is_whitespace()).unwrap();
            let origin = egui::pos2(10.0, 20.0);

            metrics.begin_tints();
            push_galley_tints(&metrics, &galley, origin);
            let tints = metrics.take_tints();
            assert_eq!(tints.len(), 1);
            let tint = tints[0];

            let ink_left = origin.x + row.pos.x + glyph.pos.x;
            assert!(
                (tint.left() - (ink_left - 3.0)).abs() < 0.5,
                "底色应从第一个实字起笔：{} vs {}",
                tint.left(),
                ink_left
            );
            let glyph_top = origin.y + row.pos.y + glyph.pos.y - glyph.font_ascent;
            let glyph_bottom = glyph_top + glyph.font_height;
            let above = glyph_top - tint.top();
            let below = tint.bottom() - glyph_bottom;
            assert!(
                (above - below).abs() < 1.0,
                "字形应在底色里垂直居中：上 {above} 下 {below}"
            );
        });
    }

    /// 把 `(字符, 宽度)` 摊成断行器要的 `(字符, 左缘, 宽度)`。
    fn shaped(chars: &[(char, f32)]) -> Vec<(char, f32, f32)> {
        let mut x = 0.0f32;
        chars
            .iter()
            .map(|&(ch, width)| {
                let glyph = (ch, x, width);
                x += width;
                glyph
            })
            .collect()
    }

    fn hanzi(text: &str) -> Vec<(char, f32)> {
        text.chars().map(|ch| (ch, 1.0)).collect()
    }

    #[test]
    fn fullwidth_punctuation_is_pushed_off_the_line_start() {
        // 行宽 4 字。`，` 原本会落到第二行行首，必须连同前一个字一起挤过去。
        let glyphs = shaped(&hanzi("甲乙丙丁，戊己庚辛"));
        assert_eq!(break_lines(&glyphs, 4.0), vec![0..3, 3..7, 7..9]);
    }

    #[test]
    fn punctuation_after_digits_pushes_the_number_down() {
        // `，` 前面是数字：数字串不能切开，整串连标点一起下移。
        let mut chars = hanzi("甲乙丙");
        chars.push(('1', 0.5));
        chars.push(('2', 0.5));
        chars.push(('，', 1.0));
        chars.extend(hanzi("丁戊己庚"));
        let glyphs = shaped(&chars);
        assert_eq!(break_lines(&glyphs, 4.0), vec![0..3, 3..8, 8..10]);
    }

    #[test]
    fn opening_bracket_never_ends_a_line() {
        let glyphs = shaped(&hanzi("甲乙丙（丁戊己"));
        assert_eq!(break_lines(&glyphs, 4.0), vec![0..3, 3..7]);
    }

    #[test]
    fn latin_words_are_not_split() {
        let chars = [
            ('a', 0.5),
            ('b', 0.5),
            ('c', 0.5),
            (' ', 0.5),
            ('d', 0.5),
            ('e', 0.5),
            ('f', 0.5),
        ];
        let glyphs = shaped(&chars);
        assert_eq!(break_lines(&glyphs, 1.6).first(), Some(&(0..3)));
    }

    /// 英文长词在窄行内按音节断开并标记行尾补连字符；长数字串/全大写编号
    /// 没有音节断点时按兜底间隔断开，行尾同样补连字符，文字一个不丢。
    #[test]
    fn long_english_words_and_codes_break_with_hyphens() {
        let word = "internationalization";
        let chars = word.chars().map(|ch| (ch, 0.5)).collect::<Vec<_>>();
        let glyphs = shaped(&chars);
        let lines = break_lines_with_hyphens(&glyphs, 3.0, |_| 0.5);
        assert!(lines.len() > 1, "{lines:?}");
        assert!(lines[0].hyphen, "第一行行尾应补连字符：{lines:?}");
        assert_eq!(lines.first().unwrap().chars.start, 0);
        assert_eq!(lines.last().unwrap().chars.end, word.chars().count());
        for pair in lines.windows(2) {
            assert_eq!(pair[0].chars.end, pair[1].chars.start);
        }
        for line in &lines {
            let last = &glyphs[line.chars.end - 1];
            let used = last.1 + last.2 - glyphs[line.chars.start].1;
            assert!(
                used + if line.hyphen { 0.5 } else { 0.0 } <= 3.0 + 1e-6,
                "行宽越界：{line:?}"
            );
        }

        let code = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let chars = code.chars().map(|ch| (ch, 0.5)).collect::<Vec<_>>();
        let glyphs = shaped(&chars);
        let lines = break_lines_with_hyphens(&glyphs, 4.0, |_| 0.5);
        assert!(lines.len() > 2, "{lines:?}");
        assert!(
            lines[..lines.len() - 1].iter().all(|line| line.hyphen),
            "除末行外都应在行尾补连字符：{lines:?}"
        );
        assert_eq!(lines.last().unwrap().chars.end, code.chars().count());
    }

    #[test]
    fn layout_paints_hyphen_without_changing_text_or_indices() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let mut task = job(80.0);
            task.append(
                "internationalization",
                0.0,
                text_format(metrics.body_font(), metrics.line),
            );
            let galley = layout(ui, task);
            assert_eq!(galley.text().replace('\n', ""), "internationalization");
            assert!(galley.rows.len() > 1, "长词应折成两行以上");
            let first = &galley.rows[0];
            let last_glyph = first.glyphs.last().expect("首行有字");
            assert!(
                first.visuals.mesh_bounds.max.x > last_glyph.max_x() + 0.1,
                "行尾应画出连字符网格"
            );
            assert!(
                first.visuals.mesh_bounds.max.x <= 80.5,
                "行尾连字符不能越出栏宽：{}",
                first.visuals.mesh_bounds.max.x
            );
        });
    }

    #[test]
    fn narrow_table_cell_breaks_long_token_instead_of_overflowing() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let rows = vec![
            vec!["术语".to_string()],
            vec!["ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".to_string()],
        ];
        let aligns = [export::ColumnAlign::Left];
        let mut measured = None;
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let table = measure_table(ui, &metrics, &rows, &aligns, &[], 1, false, 120.0)
                .expect("表格应排出");
            let all = (0..table.row_heights.len()).collect::<Vec<_>>();
            table.paint_rows(ui.painter(), &metrics, egui::pos2(0.0, 0.0), &all);
            measured = Some(table);
        });
        let table = measured.expect("表格应排出");
        let cell = table
            .cells
            .iter()
            .find(|cell| cell.row == 1)
            .expect("正文格");
        assert!(cell.galley.rows.len() > 1, "长串应在格内折行");
        for row in &cell.galley.rows {
            assert!(
                row.visuals.mesh_bounds.max.x <= row.size.x + 0.5,
                "字形网格不能超出行宽"
            );
        }
        let max_right = cell
            .galley
            .rows
            .iter()
            .map(|row| row.visuals.mesh_bounds.max.x)
            .fold(0.0_f32, f32::max);
        let inner = table.widths[0] - 2.0 * cell.horizontal_padding;
        assert!(
            max_right <= inner + 1.0,
            "长串越出格宽：{max_right} > {inner}"
        );
    }

    #[test]
    fn forbidden_characters_are_classified() {
        for ch in [
            '，', '。', '、', '；', '：', '？', '！', '）', '】', '》', '」', '”', '’',
        ] {
            assert!(is_no_line_start(ch), "“{ch}”不能起行");
        }
        for ch in ['（', '【', '《', '「', '“', '‘'] {
            assert!(is_no_line_end(ch), "“{ch}”不能收行");
        }
        // 开放类标点可以起行，收尾类标点也可以收行。
        assert!(!is_no_line_start('（'));
        assert!(!is_no_line_end('，'));
    }

    #[test]
    fn every_row_of_a_paragraph_obeys_kinsoku() {
        let text = "为进一步推进服务事项标准化、规范化、便利化，请各单位于2026年9月20日前报送材料（含附件1、附件2），逾期不再受理；材料编号ABC123，务必核对。";
        let chars = text
            .chars()
            .map(|ch| (ch, if ch.is_ascii_alphanumeric() { 0.5 } else { 1.0 }))
            .collect::<Vec<_>>();
        for width in [2.0, 3.0, 4.5, 7.0, 10.0, 13.5] {
            let glyphs = shaped(&chars);
            let lines = break_lines(&glyphs, width);
            assert_eq!(
                lines.first().map(|line| line.start),
                Some(0),
                "行宽 {width}"
            );
            assert_eq!(lines.last().map(|line| line.end), Some(glyphs.len()));
            for pair in lines.windows(2) {
                assert_eq!(pair[0].end, pair[1].start, "行区间必须首尾相接");
            }
            for line in &lines {
                assert!(
                    !is_no_line_start(glyphs[line.start].0),
                    "行宽 {width} 时“{}”被排到了行首：{lines:?}",
                    glyphs[line.start].0
                );
                assert!(
                    !is_no_line_end(glyphs[line.end - 1].0),
                    "行宽 {width} 时“{}”被排到了行尾：{lines:?}",
                    glyphs[line.end - 1].0
                );
            }
        }
    }
}

#[cfg(test)]
mod name_and_group_font_tests {
    use super::*;
    use crate::export::TableSpan;
    use eframe::egui::text::LayoutJob;

    fn section_at(job: &LayoutJob, needle: &str) -> eframe::egui::text::TextFormat {
        let at = job
            .text
            .find(needle)
            .unwrap_or_else(|| panic!("job 文本里找不到 {needle}：{}", job.text));
        for section in &job.sections {
            if section.byte_range.start.0 <= at && at < section.byte_range.end.0 {
                return section.format.clone();
            }
        }
        panic!("找不到覆盖 {needle} 的 section");
    }

    #[test]
    fn research_name_cells_and_group_emphasis_follow_segments_and_hei() {
        for template in [
            crate::models::ResearchTemplate::Classic,
            crate::models::ResearchTemplate::Official,
        ] {
            let ctx = egui::Context::default();
            theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
            let metrics = if template.is_official() {
                Metrics::research_official(1000.0, Some(1.0))
            } else {
                Metrics::research(1000.0, Some(1.0))
            };
            let rows = vec![
                vec!["姓名".to_string(), "职务".to_string()],
                vec!["*张明*".to_string(), "甲".to_string()],
                vec!["*张*明".to_string(), "乙".to_string()],
            ];
            let mut measured = None;
            crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
                measured = measure_table(ui, &metrics, &rows, &[], &[], 1, false, 800.0);
            });
            let table = measured.expect("表格可排");
            let full = table
                .cells
                .iter()
                .find(|c| c.row == 1 && c.column == 0)
                .unwrap();
            let normal_font = metrics.font(metrics.table_family, metrics.table_pt).family;
            let kai_font = metrics.font(theme::FONT_KAITI, metrics.table_pt).family;
            assert_eq!(
                section_at(&full.galley.job, "张明").font_id.family,
                kai_font,
                "整格 *张明* 只排 张明 楷体"
            );
            let mixed = table
                .cells
                .iter()
                .find(|c| c.row == 2 && c.column == 0)
                .unwrap();
            assert_eq!(section_at(&mixed.galley.job, "张").font_id.family, kai_font);
            assert_eq!(
                section_at(&mixed.galley.job, "明").font_id.family,
                normal_font
            );
        }

        let spans = [TableSpan {
            row: 1,
            column: 0,
            row_span: 1,
            column_span: 2,
        }];
        let rows = vec![
            vec!["序号".to_string(), "事项".to_string()],
            vec!["分组普通庚*分组强调辛*".to_string(), String::new()],
        ];
        for (terminal, official) in [(false, false), (false, true), (true, false)] {
            let ctx = egui::Context::default();
            theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
            let mut metrics = if official {
                Metrics::research_official(1000.0, Some(1.0))
            } else {
                Metrics::research(1000.0, Some(1.0))
            };
            metrics.terminal = terminal;
            let mut measured = None;
            crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
                measured = measure_table(ui, &metrics, &rows, &[], &spans, 1, true, 800.0);
            });
            let table = measured.unwrap();
            let cell = table
                .cells
                .iter()
                .find(|c| c.row == 1 && c.column == 0)
                .unwrap();
            let normal = section_at(&cell.galley.job, "分组普通庚");
            let em = section_at(&cell.galley.job, "分组强调辛");
            assert_eq!(
                normal.font_id.family,
                metrics.font(theme::FONT_KAITI, metrics.table_pt).family
            );
            assert_eq!(
                em.font_id.family,
                kai_container_emphasis_font(&metrics, metrics.table_pt).family
            );
            assert!(!em.italics && em.strikethrough.is_empty());
            if !terminal {
                assert_ne!(
                    em.font_id.family, normal.font_id.family,
                    "非终端分组强调应与底色楷体可区分"
                );
                let expected_hei = if official {
                    theme::FONT_HEITI
                } else {
                    theme::FONT_RESEARCH_HEI_PLAIN
                };
                assert_eq!(
                    em.font_id.family,
                    egui::FontFamily::Name(expected_hei.into())
                );
            }
        }
    }
}

#[cfg(test)]
mod research_header_preview_tests {
    use super::*;

    #[test]
    fn research_header_emphasis_uses_header_font_without_markers() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        for official in [false, true] {
            let metrics = if official {
                Metrics::research_official(1000.0, Some(1.0))
            } else {
                Metrics::research(1000.0, Some(1.0))
            };
            let rows = vec![
                vec!["_表头要点_".to_string(), "*表头重乙*".to_string()],
                vec!["1".to_string(), "2".to_string()],
            ];
            let mut measured = None;
            crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
                measured = measure_table(ui, &metrics, &rows, &[], &[], 1, false, 800.0);
            });
            let table = measured.unwrap();
            for (col, needle) in [(0usize, "表头要点"), (1usize, "表头重乙")] {
                let cell = table
                    .cells
                    .iter()
                    .find(|c| c.row == 0 && c.column == col)
                    .unwrap();
                assert_eq!(
                    cell.galley.text().replace('\n', ""),
                    needle,
                    "预览表头不留行内标记：{}",
                    cell.galley.text()
                );
                let job = &cell.galley.job;
                // 表格列窄时表头可能被均衡折成两行（如「表头\n要点」），
                // 比对 section 文字时去掉换行符，只看字面与字体。
                let mut matched = false;
                for section in &job.sections {
                    let slice = job.text[section.byte_range.start.0..section.byte_range.end.0]
                        .replace('\n', "");
                    if slice.contains(needle) {
                        matched = true;
                        assert_eq!(
                            section.format.font_id.family,
                            metrics
                                .font(metrics.table_header_family, metrics.table_pt)
                                .family
                        );
                        assert!(!section.format.italics);
                    }
                }
                assert!(matched, "表头格应有文字 section：{needle}");
            }
        }
    }

    #[cfg(test)]
    mod paren_side_bearing_tests {
        use super::*;

        #[test]
        fn fullwidth_paren_glyph_keeps_its_left_side_bearing() {
            if crate::portable_runtime::find_font_dir().is_none() {
                return;
            }
            let ctx = egui::Context::default();
            theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
            let metrics = Metrics::new(1000.0, Some(1.0));
            let mut first_job = job(metrics.content);
            append_numbered_inline(
                &mut first_job,
                &metrics,
                "（中文）",
                &metrics.body_font(),
                &[],
                false,
            );
            let galley = ctx.fonts_mut(|fonts| fonts.layout_job(first_job));
            let row = &galley.rows[0];
            let open = &row.glyphs[0];
            assert_eq!(open.chr, '（');
            assert!(
                open.uv_rect.offset.x > 2.0,
                "全角左括号字形应落在字格右半部（保留左侧距），实际 offset.x={}",
                open.uv_rect.offset.x
            );
            let next = &row.glyphs[1];
            let gap = next.pos.x - (open.pos.x + open.uv_rect.offset.x + open.uv_rect.size.x);
            assert!(
                gap < 8.0,
                "全角左括号与后一个汉字之间不应凭空多出空白，实际 {gap} px"
            );

            // 正文字体也检查「体系定位」：旧字体把「系」左移后，它在「定」前凭空多出空白。
            let mut job = job(metrics.content);
            append_numbered_inline(
                &mut job,
                &metrics,
                "体系定位",
                &metrics.body_font(),
                &[],
                false,
            );
            let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
            let row = &galley.rows[0];
            let xi = &row.glyphs[1];
            let ding = &row.glyphs[2];
            let gap = ding.pos.x + ding.uv_rect.offset.x
                - (xi.pos.x + xi.uv_rect.offset.x + xi.uv_rect.size.x);
            assert!(
                gap < 6.5,
                "「体系」与「定位」之间字形间距异常偏大，实际 {gap} px"
            );
        }
    }
}
