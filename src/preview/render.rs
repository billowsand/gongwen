//! 正文渲染：分页入口 official_preview、正文各块与图片。
//!
//! 由 src/preview.rs 拆分而来：本文件是模块 `preview::render`，与其它子模块共享
//! `preview` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::export;
use crate::export::RedlineKind;
use crate::export::{LocatedBlock, MarkdownBlock, MarkdownSection};
use crate::images;
use crate::models::{DraftInput, NumberingConfig, TemplateKind};
use crate::preview::cull::Cull;
use crate::preview::gutter;
use crate::preview::layout::clickable_table;
use crate::preview::marks;
use crate::preview::pdf_figure;
use crate::preview::{
    BodyRun, ClickableSourceSegment, INDENT_CHARS, Metrics, PreviewScale, addressee_block,
    aligned_block, append_numbered_inline, body_block, clickable, clickable_body_block,
    clickable_justified_job, draw_justified_with_bold, footer_record, header_block, indent,
    is_renderable_paragraph, job, line_block, numbered_body_block, place,
    red_approval_print_preview, sheet, signature_block, table_block, text_format,
};
use crate::theme;
use crate::units::UnitDisplay;
use crate::visual_diff::ElementMarks;
use eframe::egui;
use eframe::egui::text::LayoutJob;
use eframe::egui::{Align, Stroke};
use std::ops::Range;

/// 预览的一次绘制结果。
pub struct PreviewOutput {
    /// 本帧实际使用的缩放倍率，供“适应宽度”状态下的加减档以它为起点。
    #[cfg(feature = "ai-workbench")]
    pub scale: f32,
    /// 本帧被点击的正文块在 Markdown 源码中的字节范围。
    pub clicked: Option<Range<usize>>,
}

/// 块的排版指纹：块内容、源码长度与段内各源码行的相对位置。不含块在源码中的
/// 绝对位置——前面增删几个字，后面的块整体挪位，排版结果照样能复用。
pub(crate) struct BlockShape<'a>(pub(crate) &'a LocatedBlock);

impl std::hash::Hash for BlockShape<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let located = self.0;
        let base = located.range.start;
        located.block.hash(state);
        located.range.len().hash(state);
        for segment in &located.source_segments {
            (segment.source.start.saturating_sub(base)).hash(state);
            (segment.source.end.saturating_sub(base)).hash(state);
            segment.chars.hash(state);
        }
        located.generated_prefixes.hash(state);
    }
}

/// 单块（非紧缩标题）的缓存键。只有标题的排版取决于编号计数器——编号字数
/// 不同，折行就可能不同；段落、表格不带计数器，前面加一个标题不连累它们重排。
pub(crate) fn block_key(
    located: &LocatedBlock,
    counters: &[usize; 4],
    numbered: bool,
    numbering: &NumberingConfig,
) -> u64 {
    let counters = matches!(located.block, MarkdownBlock::Heading(..)).then_some(*counters);
    super::memo::key(("block", BlockShape(located), counters, numbered, numbering))
}

/// 锚点是否落在 `range` 里：落在里面的块必须现排（要铺底色、要滚过去）。
pub(crate) fn anchored(anchor: Option<&Range<usize>>, range: &Range<usize>) -> bool {
    anchor.is_some_and(|anchor| anchor.start <= range.end && range.start <= anchor.end)
}

/// 逐块画正文。远离视野的块交给 `cull` 只占位（见 `preview::cull`）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn body_blocks(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    cull: &Cull,
    body: &[&LocatedBlock],
    run: &BodyRun,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
    counters: &mut [usize; 4],
    numbering: &NumberingConfig,
    markdown: &str,
) {
    let mut index = 0usize;
    while index < body.len() {
        let located = body[index];
        index += 1;
        // 已吸收为表题的段落：随表格上方排出，不再按普通段落出现。
        if run
            .captions
            .as_ref()
            .is_some_and(|captions| captions.caption_paragraphs.contains(&located.range.start))
        {
            continue;
        }
        match &located.block {
            // 文档标题已在上面按版式排过，正文区不再重复。
            MarkdownBlock::Title(_) => {}
            MarkdownBlock::Heading(level, heading)
                if run.compact_headings[index - 1]
                    && matches!(body.get(index), Some(next)
                        if matches!(&next.block, MarkdownBlock::Paragraph(text)
                            if is_renderable_paragraph(text))) =>
            {
                // 守卫已确认下一块是可排的正文段落；真对不上就跳过这一段，
                // 不让预览崩在用户正文上。
                let Some(next) = body.get(index) else {
                    continue;
                };
                let MarkdownBlock::Paragraph(text) = &next.block else {
                    continue;
                };
                index += 1;
                let range = located.range.start..next.range.end;
                let key = (
                    "compact",
                    BlockShape(located),
                    BlockShape(next),
                    next.range.start - located.range.start,
                    *counters,
                    run.numbered,
                    numbering,
                );
                let drawn = cull.block(
                    ui,
                    metrics,
                    key,
                    &located.range,
                    anchored(anchor, &range),
                    Some(&located.range),
                    |ui| {
                        let body_segments = paragraph_source_segments(markdown, next, text);
                        clickable_compact_block(
                            ui,
                            metrics,
                            *level,
                            heading,
                            text,
                            &next.generated_prefixes,
                            located.range.clone(),
                            &body_segments,
                            counters,
                            run.numbered,
                            numbering,
                            anchor,
                            scroll_to_anchor,
                            clicked,
                        );
                    },
                );
                // 跳过排版的标题照样占号，后面的编号才接得上。
                if !drawn && run.numbered {
                    let _ = export::official_heading_text(*level, heading, counters, numbering);
                }
            }
            block => {
                let key = block_key(located, counters, run.numbered, numbering);
                let heading = matches!(block, MarkdownBlock::Heading(..)).then_some(&located.range);
                let drawn = cull.block(
                    ui,
                    metrics,
                    key,
                    &located.range,
                    anchored(anchor, &located.range),
                    heading,
                    |ui| {
                        clickable_content_block(
                            ui,
                            metrics,
                            located,
                            markdown,
                            counters,
                            run.numbered,
                            numbering,
                            anchor,
                            scroll_to_anchor,
                            clicked,
                            run.captions.as_ref().map(|c| (c, located.range.start)),
                        )
                    },
                );
                if !drawn
                    && run.numbered
                    && let MarkdownBlock::Heading(level, _) = block
                {
                    let _ = export::official_heading_prefix(*level, counters, numbering);
                }
            }
        }
    }
}

/// 一个正文块的可点击渲染：段落、标题、列表这些成行的块按行贴着文字高亮，
/// 行首缩进的空白不会被底色压住；表格按表格行高亮，一行表格对应一行源码；
/// 图片等整块图形仍按块矩形高亮。
#[allow(clippy::too_many_arguments)]
pub(crate) fn clickable_content_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    located: &LocatedBlock,
    markdown: &str,
    counters: &mut [usize; 4],
    numbered: bool,
    numbering: &NumberingConfig,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
    caption: Option<(&export::caption::OfficialCaptions, usize)>,
) {
    let source = located.range.clone();
    match &located.block {
        MarkdownBlock::Paragraph(text) | MarkdownBlock::Subtitle(text)
            if is_renderable_paragraph(text) =>
        {
            let segments = paragraph_source_segments(markdown, located, text);
            clickable_body_block(
                ui,
                metrics,
                text,
                &located.generated_prefixes,
                true,
                export::line_is_parenthesized_only(text),
                &segments,
                anchor,
                scroll_to_anchor,
                clicked,
            );
        }
        MarkdownBlock::Heading(level, text) => {
            let Some(job) = heading_job(metrics, *level, text, counters, numbered, numbering)
            else {
                return;
            };
            let segments = [ClickableSourceSegment {
                source,
                chars: 0..job.text.chars().count(),
            }];
            clickable_justified_job(
                ui,
                metrics,
                job,
                &segments,
                anchor,
                scroll_to_anchor,
                clicked,
                &matches!(*level, 4 | 5)
                    .then(|| 0..segments[0].chars.end)
                    .into_iter()
                    .collect::<Vec<_>>(),
            );
        }
        MarkdownBlock::OrderedListItem {
            number,
            text,
            reference_list,
        } => {
            let prefix = export::render_list_item_prefix(numbering.list2, *number, *reference_list);
            clickable_text_block(
                ui,
                metrics,
                &format!("{prefix}{text}"),
                &export::list_item_number_ranges(
                    prefix.chars().count(),
                    &located.generated_prefixes,
                ),
                true,
                source,
                anchor,
                scroll_to_anchor,
                clicked,
            );
        }
        MarkdownBlock::Table {
            rows,
            header_rows,
            aligns,
            spans,
            numbered,
        } => {
            // 表题排在表格上方（编号在解析时已分配，不受裁剪影响）。
            if let Some((captions, key)) = caption
                && let Some((number, text)) = captions.tables.get(&key)
            {
                official_caption_line(ui, metrics, "表", *number, text);
            }
            clickable_table(
                ui,
                metrics,
                markdown,
                &source,
                rows,
                aligns,
                spans,
                *header_rows,
                *numbered,
                anchor,
                scroll_to_anchor,
                clicked,
            )
        }
        block => clickable(
            ui,
            metrics,
            &source,
            anchor,
            scroll_to_anchor,
            clicked,
            |ui| {
                content_block(ui, metrics, block, counters, numbered, numbering, caption);
            },
        ),
    }
}

/// 整块对应一行源码的正文块（列表项等）：命中范围就是整段可见文字。
#[allow(clippy::too_many_arguments)]
fn clickable_text_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    text: &str,
    numbers: &[Range<usize>],
    first_line_indent: bool,
    source: Range<usize>,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
) {
    let segments = [ClickableSourceSegment {
        source,
        chars: 0..export::inline_visible_char_index(text, text.len()),
    }];
    clickable_body_block(
        ui,
        metrics,
        text,
        numbers,
        first_line_indent,
        false,
        &segments,
        anchor,
        scroll_to_anchor,
        clicked,
    );
}

/// 公文预览每帧都要的解析与切块结果，按正文内容缓存（见 `preview::memo`）。
struct OfficialParse {
    located: Vec<LocatedBlock>,
    /// 正文区的块（`located` 下标）：首个标题加上附件标记之前的内容。
    body: Vec<usize>,
    /// 各份附件的块，每份附件从新纸开始。
    attachments: Vec<Vec<usize>>,
    /// 每份附件是否「自动横页」：任一表格在竖版心内过密即整份转横，
    /// 与导出 `body::attachment_landscape_flags` 同一判定、同一结果。
    attachment_landscape: Vec<bool>,
    /// 附件概要里列出的附件名。
    names: Vec<String>,
    /// 正文区每个块是否与后文合成紧缩标题，下标与 `body` 对应。
    compact_headings: Vec<bool>,
    /// 正文首个 `# ` 的文字（保留花脸稿标记）与源码范围。
    title: Option<(String, Range<usize>)>,
    /// 绑定在主标题上的副标题文字（含「——」前缀、保留花脸稿标记）与源码范围。
    subtitle: Option<(String, Range<usize>)>,
    /// 图表题注与全文流水编号，键是块的源码起点（`range.start`）。
    /// 解析时一次算好：可视区裁剪只影响画不画，不影响编号。
    captions: export::caption::OfficialCaptions,
}

impl OfficialParse {
    fn new(
        markdown: &str,
        numbering: &NumberingConfig,
        style_mode: crate::models::StyleMode,
        allow_subtitle: bool,
    ) -> Self {
        // 公文没有引文、专栏版式，引用块按普通段落排，与导出一致。
        let located = export::flatten_quotes(export::parse_markdown_located_with_numbering(
            markdown, numbering,
        ));
        let blocks = located
            .iter()
            .map(|block| block.block.clone())
            .collect::<Vec<_>>();
        let names = export::attachment_names(&blocks);
        // 与导出同一条判定（`body::attachment_landscape_flags`）：预览和 PDF 对
        // 「哪份附件转横」不可能分叉。整份横排时导出不逐个判定，渲染处会忽略它。
        let attachment_landscape = crate::export::typst::body::attachment_landscape_flags(&blocks);

        // 先按正文/附件切分。红头呈批件正文还会在专用分页器里继续拆成真实页；
        // 每份附件仍从新纸开始。
        let mut body = Vec::new();
        let mut attachments: Vec<Vec<usize>> = Vec::new();
        let mut in_attachment = false;
        let mut seen_title = false;
        for (index, located) in located.iter().enumerate() {
            match &located.block {
                MarkdownBlock::Title(_) if !seen_title && !in_attachment => {
                    seen_title = true;
                    body.push(index);
                }
                MarkdownBlock::Subtitle(_) if allow_subtitle && !in_attachment => {
                    // 副标题随主标题一起排，不进正文块序列。
                }
                MarkdownBlock::Marker(section) => {
                    in_attachment = matches!(section, MarkdownSection::Attachment);
                    if in_attachment {
                        attachments.push(Vec::new());
                    }
                }
                _ if in_attachment => match attachments.last_mut() {
                    Some(last) => last.push(index),
                    None => attachments.push(vec![index]),
                },
                _ => body.push(index),
            }
        }
        let body_plain = body
            .iter()
            .map(|&index| blocks[index].clone())
            .collect::<Vec<_>>();
        let body_lines = export::block_start_lines(
            markdown,
            body.iter().map(|&index| located[index].range.start),
        );
        let compact_headings = export::compact_heading_flags(&body_plain, &body_lines, style_mode);
        let title = body.iter().find_map(|&index| match &located[index].block {
            MarkdownBlock::Title(text) => {
                Some((marks::plain_keep_marks(text), located[index].range.clone()))
            }
            _ => None,
        });
        let subtitle = if allow_subtitle {
            located.iter().find_map(|item| match &item.block {
                MarkdownBlock::Subtitle(text) => {
                    Some((marks::plain_keep_marks(text), item.range.clone()))
                }
                _ => None,
            })
        } else {
            None
        };
        let captions = export::caption::official_captions(&located).rekey_by_source(&located);
        Self {
            located,
            body,
            attachments,
            attachment_landscape,
            names,
            compact_headings,
            title,
            subtitle,
            captions,
        }
    }
}

/// 一份附件画在一张纸上（`preview::sheet`）；`landscape` 与否由调用方在画之前
/// 切换纸面几何（`Metrics::enter_attachment_landscape`），这里只按当前几何排。
/// `footer_record` 为真时把版记排在这张纸末尾（正文区没有附件时的最后一张纸
/// 由 `official_preview` 自己排）；红头呈批件的版记在打印分页器里，传 `false`。
/// 附件里远离视野的块只占位（见 `preview::cull`），号栏、锚点与点击回源码照旧。
#[allow(clippy::too_many_arguments)]
pub(crate) fn attachment_sheet(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    attachment: &[&LocatedBlock],
    sheet_index: usize,
    attachment_count: usize,
    footer_record_on_last: bool,
    input: &DraftInput,
    display: &UnitDisplay,
    elements: &ElementMarks,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
    numbering: &NumberingConfig,
    markdown: &str,
    captions: Option<&export::caption::OfficialCaptions>,
) {
    // 纸面几何（竖页 / 横向附件页）可能逐份不同，裁剪器跟着当前几何重建：
    // 键里含版心宽，横纸上的表格不会误用竖页量到的高度。
    let cull = Cull::new(ui, metrics, "official");
    let numbered = true;
    sheet(ui, metrics, |ui| {
        let mut counters = [0usize; 4];
        let label = if attachment_count == 1 {
            "附件".to_string()
        } else {
            format!("附件{}", sheet_index + 1)
        };
        line_block(
            ui,
            metrics,
            &label,
            theme::FONT_HEITI,
            metrics.body_pt,
            Align::LEFT,
        );
        for located in attachment {
            // 已吸收为表题的段落：随表格上方排出，不再按普通段落出现。
            if captions
                .is_some_and(|captions| captions.caption_paragraphs.contains(&located.range.start))
            {
                continue;
            }
            // 附件正式标题与正文标题使用同一层级编码。
            if let MarkdownBlock::Title(text) = &located.block {
                counters.fill(0);
                let range = located.range.clone();
                clickable(
                    ui,
                    metrics,
                    &range,
                    anchor,
                    scroll_to_anchor,
                    clicked,
                    |ui| {
                        crate::preview::fit::title_block(
                            ui,
                            metrics,
                            &marks::plain_keep_marks(text),
                        );
                        ui.add_space(metrics.pt(18.0));
                    },
                );
                continue;
            }
            let key = block_key(located, &counters, numbered, numbering);
            let heading =
                matches!(located.block, MarkdownBlock::Heading(..)).then_some(&located.range);
            let drawn = cull.block(
                ui,
                metrics,
                key,
                &located.range,
                anchored(anchor, &located.range),
                heading,
                |ui| {
                    clickable_content_block(
                        ui,
                        metrics,
                        located,
                        markdown,
                        &mut counters,
                        numbered,
                        numbering,
                        anchor,
                        scroll_to_anchor,
                        clicked,
                        captions.map(|c| (c, located.range.start)),
                    )
                },
            );
            // 跳过排版的标题照样占号，后面的编号才接得上。
            if !drawn && let MarkdownBlock::Heading(level, _) = &located.block {
                let _ = export::official_heading_prefix(*level, &mut counters, numbering);
            }
        }
        if footer_record_on_last {
            footer_record(ui, metrics, input, display, elements);
        }
    });
}

/// 把 Markdown 连同表单锁定的行文要素按公文版式画在 `ui` 里；调用方负责套滚动区。
/// 返回本次实际使用的缩放倍率，供“适应宽度”状态下的加减档以它为起点。
#[allow(clippy::too_many_arguments)]
/// 公文版式预览。若本帧设置了更正文本，排版用更正后的副本，点击范围再映射回
/// 源码；选区/光标已在 `markdown_render` 里按同一张映射表换过。
pub(crate) fn official_preview(
    ui: &mut egui::Ui,
    input: &DraftInput,
    display: &UnitDisplay,
    markdown: &str,
    scale: PreviewScale,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: bool,
    numbering: &NumberingConfig,
    line_numbers: bool,
    elements: &ElementMarks,
) -> PreviewOutput {
    let correction = super::preview_correction(ui.ctx())
        .filter(|correction| correction.original.as_ref() == markdown);
    let parsed = correction
        .as_ref()
        .map_or(markdown, |correction| correction.text());
    let mapped_anchor = anchor.map(|range| {
        correction
            .as_ref()
            .map_or(range.clone(), |correction| correction.to_new(range.clone()))
    });
    let mut output = official_preview_inner(
        ui,
        input,
        display,
        parsed,
        scale,
        mapped_anchor.as_ref(),
        scroll_to_anchor,
        numbering,
        line_numbers,
        elements,
    );
    if let Some(correction) = correction {
        output.clicked = output.clicked.map(|range| correction.to_old(range));
    }
    output
}

#[allow(clippy::too_many_arguments)]
fn official_preview_inner(
    ui: &mut egui::Ui,
    input: &DraftInput,
    display: &UnitDisplay,
    markdown: &str,
    scale: PreviewScale,
    anchor: Option<&Range<usize>>,
    mut scroll_to_anchor: bool,
    numbering: &NumberingConfig,
    line_numbers: bool,
    elements: &ElementMarks,
) -> PreviewOutput {
    super::layout::clear_hovered(ui.ctx());
    if input.kind == TemplateKind::PhoneRecord {
        return super::phone_record::show(
            ui,
            input,
            markdown,
            scale,
            anchor,
            scroll_to_anchor,
            numbering,
            line_numbers,
        );
    }
    // 研究报告不是公文：版心、字号、标题层级和封面全都另一套，没有红头、主送、
    // 落款和版记可言，因此整张纸交给专用版式画，不在下面的公文流程里打补丁。
    if input.kind.is_research() {
        return super::research::research_preview(
            ui,
            input,
            markdown,
            scale,
            anchor,
            scroll_to_anchor,
            numbering,
            line_numbers,
        );
    }
    // 只有下面的普通公文与红头呈批件预览需要显示计划。电话记录和研究报告
    // 不走这里，先返回避免每帧白白复制整份词库。
    let owned_display;
    let display = match display.for_input_borrowed(input) {
        Some(scoped) => scoped,
        None => {
            owned_display = display.for_input(input);
            owned_display
        }
    };
    let display = &display;
    // 自适应缩放要按“看得见的宽度”算：滚动方向上的 available_width 是无穷大，
    // 拿它算会把整页放大到上限。裁剪矩形就是滚动区的可视范围，再与窗口取交集兜底。
    let visible = ui
        .clip_rect()
        .intersect(ui.ctx().input(|input| input.content_rect()));
    // 居中用的宽度优先取调用方给的真实宽度（见 `PreviewScale::viewport`）。
    let mut metrics = Metrics::official(
        scale.viewport.unwrap_or(visible.width()),
        scale.zoom,
        input.landscape(),
    )
    .with_bold_style(ui.ctx())
    .with_leader_reading(input.leader_reading())
    .with_line_numbers(line_numbers)
    .with_enumeration_kai(input.kind == TemplateKind::MeetingMinutes);
    // 六个文种的正文都走 export::latex::official_letter_sections_to_tex，标题编号
    // 跟随设置里的编号样式；紧缩风格跟随模板配置。
    let numbered = true;
    // 解析与切块只取决于正文、编号样式和紧缩风格，正文没动就复用上一次的结果。
    let parsed = super::memo::memo(
        ui.ctx(),
        "official-parse",
        super::memo::key((
            markdown,
            numbering,
            std::mem::discriminant(&input.profile.style_mode),
            input.kind as u8,
        )),
        || {
            OfficialParse::new(
                markdown,
                numbering,
                input.profile.style_mode,
                input.kind == TemplateKind::PlainDocument,
            )
        },
    );
    let body = parsed
        .body
        .iter()
        .map(|&index| &parsed.located[index])
        .collect::<Vec<_>>();
    let attachments = parsed
        .attachments
        .iter()
        .map(|sheet| {
            sheet
                .iter()
                .map(|&index| &parsed.located[index])
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let names = &parsed.names;
    let compact_headings = parsed.compact_headings.clone();
    // 标题取正文首个 `# `，缺省回落表单里的标题提示，与导出器一致；会议纪要的
    // 标题可选，正文没写就不排。
    let minutes = input.kind == TemplateKind::MeetingMinutes;
    let title = parsed.title.clone().unwrap_or_else(|| {
        if minutes {
            (String::new(), 0..0)
        } else {
            (export::plain_text(input.title_hint.trim()), 0..0)
        }
    });
    let mut clicked = None;
    let mut counters = [0usize; 4];
    // 版记排在全文最后：有附件时跟在最后一份附件后面，没有附件时跟在落款后面。
    let record_on_body = attachments.is_empty();

    let (title, title_range) = title;
    if input.kind == TemplateKind::RedHeadApproval {
        red_approval_print_preview(
            ui,
            &mut metrics,
            input,
            display,
            &body,
            &attachments,
            &parsed.attachment_landscape,
            &(title, title_range),
            names,
            anchor,
            &mut scroll_to_anchor,
            &mut clicked,
            numbering,
            markdown,
            elements,
            &parsed.captions,
        );
        // 行号每帧都要画，不能写成 `clicked.or_else(…)`：那样点中正文的那一帧
        // 会连带把页边整列号码漏掉，看上去就是闪一下。
        let numbered = gutter::paint(ui, &metrics, anchor);
        return PreviewOutput {
            #[cfg(feature = "ai-workbench")]
            scale: metrics.scale,
            clicked: clicked.or(numbered),
        };
    }
    let cull = Cull::new(ui, &metrics, "official");
    sheet(ui, &metrics, |ui| {
        header_block(ui, &metrics, input, display, elements);
        if !title.is_empty() {
            clickable(
                ui,
                &metrics,
                &title_range,
                anchor,
                &mut scroll_to_anchor,
                &mut clicked,
                |ui| {
                    // 与导出同一套排布：多出 1–2 字横向压缩，再多按分词均衡换行。
                    crate::preview::fit::title_block(ui, &metrics, &title);
                },
            );
        }
        if let Some((subtitle, subtitle_range)) = &parsed.subtitle {
            clickable(
                ui,
                &metrics,
                subtitle_range,
                anchor,
                &mut scroll_to_anchor,
                &mut clicked,
                |ui| {
                    crate::preview::fit::subtitle_block(ui, &metrics, subtitle);
                },
            );
        }
        // 类里标题与主送（或正文）之间固定空一行；会议纪要没有标题时版头已留过。
        if !(minutes && title.is_empty()) {
            ui.add_space(metrics.line);
        }
        addressee_block(ui, &metrics, input, display, elements);

        body_blocks(
            ui,
            &metrics,
            &cull,
            &body,
            &BodyRun {
                compact_headings,
                numbered,
                captions: Some(parsed.captions.clone()),
            },
            anchor,
            &mut scroll_to_anchor,
            &mut clicked,
            &mut counters,
            numbering,
            markdown,
        );
        // 正文之后的附件概要：空一行再逐条列出（与导出一致）。
        if !names.is_empty() {
            ui.add_space(metrics.line);
            for (index, name) in names.iter().enumerate() {
                // 多个附件只有第一行保留“附件”二字，其余行用两个全角空格占位对齐。
                let label = if names.len() == 1 {
                    format!("附件：{name}")
                } else if index == 0 {
                    format!("附件{}：{name}", index + 1)
                } else {
                    format!("　　{}：{name}", index + 1)
                };
                body_block(ui, &metrics, &label, true);
            }
        }
        if minutes {
            super::minutes::roster_block(ui, &metrics, input);
        }
        signature_block(ui, &metrics, input, display, elements);
        if record_on_body {
            footer_record(ui, &metrics, input, display, elements);
        }
    });

    let last_attachment = attachments.len().saturating_sub(1);
    let attachment_count = attachments.len();
    for (sheet_index, attachment) in attachments.into_iter().enumerate() {
        ui.add_space(14.0);
        // 附件自动横页：整张纸切成横向 A4（225mm 版心），表格按横版心列宽重排，
        // 与导出 `page(flipped: true, …)` 一致。整份横排时附件纸本来就是横的，
        // 导出也不再逐个判定，这里照抄。
        let landscape_sheet = !input.landscape()
            && parsed
                .attachment_landscape
                .get(sheet_index)
                .copied()
                .unwrap_or(false);
        let separate_record = landscape_sheet
            && sheet_index == last_attachment
            && input.kind == TemplateKind::OfficialLetter;
        let saved = landscape_sheet.then(|| metrics.enter_attachment_landscape());
        attachment_sheet(
            ui,
            &metrics,
            &attachment,
            sheet_index,
            attachment_count,
            sheet_index == last_attachment && !separate_record,
            input,
            display,
            elements,
            anchor,
            &mut scroll_to_anchor,
            &mut clicked,
            numbering,
            markdown,
            Some(&parsed.captions),
        );
        if let Some(saved) = saved {
            metrics.leave_attachment_landscape(saved);
        }
        if separate_record {
            ui.add_space(14.0);
            sheet(ui, &metrics, |ui| {
                super::tail::footer_record_page(ui, &metrics, input, display, elements);
            });
        }
    }
    // 行号压在纸面留白上，等纸和附件都画完再标：晚画才不会被纸底盖住。
    // 点中的号与点中的正文块是同一件事——都是「把光标带到这一行」。
    let numbered = gutter::paint(ui, &metrics, anchor);
    PreviewOutput {
        #[cfg(feature = "ai-workbench")]
        scale: metrics.scale,
        clicked: clicked.or(numbered),
    }
}

/// 一个自然段可以由多行 Markdown 软换行组成；成文仍连续排版，交互范围按源码行拆开。
pub(crate) fn paragraph_source_segments(
    _markdown: &str,
    located: &LocatedBlock,
    rendered_text: &str,
) -> Vec<ClickableSourceSegment> {
    if !located.source_segments.is_empty() {
        let segments = located
            .source_segments
            .iter()
            .map(|segment| ClickableSourceSegment {
                source: segment.source.clone(),
                chars: segment.chars.clone(),
            })
            .collect::<Vec<_>>();
        debug_assert_eq!(
            segments.last().map(|segment| segment.chars.end),
            Some(export::inline_visible_char_index(
                rendered_text,
                rendered_text.len()
            )),
            "解析器来源映射必须覆盖完整的段落可见文本"
        );
        return segments;
    }

    vec![ClickableSourceSegment {
        source: located.range.clone(),
        chars: 0..export::inline_visible_char_index(rendered_text, rendered_text.len()),
    }]
}

#[allow(clippy::too_many_arguments)]
fn clickable_compact_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    level: u8,
    heading: &str,
    body: &str,
    body_numbers: &[Range<usize>],
    heading_source: Range<usize>,
    body_segments: &[ClickableSourceSegment],
    counters: &mut [usize; 4],
    numbered: bool,
    numbering: &NumberingConfig,
    anchor: Option<&Range<usize>>,
    scroll_to_anchor: &mut bool,
    clicked: &mut Option<Range<usize>>,
) {
    let heading = match numbered {
        true => match export::official_heading_text(level, heading, counters, numbering) {
            Some(text) => text,
            None => return,
        },
        false => heading.to_string(),
    };
    let normal = metrics.body_font();
    let mut job = job(metrics.content);
    job.append(
        &indent(INDENT_CHARS),
        0.0,
        text_format(normal.clone(), metrics.line),
    );
    // 与 DOCX 的 `compact_heading_paragraph` 一样，标题连同句号按花脸稿块标注。
    let heading_text = marks::plain_keep_marks(&format!("{heading}。"));
    marks::append_marked_text(
        &mut job,
        metrics,
        &heading_text,
        text_format(metrics.heading_font(level), metrics.line),
    );
    let body_start = INDENT_CHARS as usize + export::strip_redline(&heading_text).chars().count();
    let mut bold_ranges =
        append_numbered_inline(&mut job, metrics, body, &normal, body_numbers, false);
    if metrics.all_bold {
        bold_ranges = std::iter::once(body_start..job.text.chars().count()).collect();
    }
    if matches!(level, 4 | 5) {
        bold_ranges.insert(0, INDENT_CHARS as usize..body_start);
    }
    let mut segments = vec![ClickableSourceSegment {
        source: heading_source,
        chars: 0..body_start,
    }];
    segments.extend(body_segments.iter().map(|segment| ClickableSourceSegment {
        source: segment.source.clone(),
        chars: body_start + segment.chars.start..body_start + segment.chars.end,
    }));
    clickable_justified_job(
        ui,
        metrics,
        job,
        &segments,
        anchor,
        scroll_to_anchor,
        clicked,
        &bold_ranges,
    );
}

pub(crate) fn heading_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    level: u8,
    text: &str,
    counters: &mut [usize; 4],
    numbered: bool,
    numbering: &NumberingConfig,
) {
    if let Some(job) = heading_job(metrics, level, text, counters, numbered, numbering) {
        draw_justified_with_bold(ui, metrics, job, matches!(level, 4 | 5));
    }
}

/// 各级标题的排版任务：首行缩进 2 字，字体按层级取。
/// 编号规则跳过这一级（`official_heading_text` 返回 None）时不成段。
pub(super) fn heading_job(
    metrics: &Metrics,
    level: u8,
    text: &str,
    counters: &mut [usize; 4],
    numbered: bool,
    numbering: &NumberingConfig,
) -> Option<LayoutJob> {
    let number = if numbered {
        Some(export::official_heading_prefix(level, counters, numbering)?)
    } else {
        None
    };
    let mut job = job(metrics.content);
    let font = metrics.heading_font(level);
    job.append(
        &indent(INDENT_CHARS),
        0.0,
        text_format(font.clone(), metrics.line),
    );
    // 花脸稿：新增的标题连编号一起加框（方案规则 8），与 DOCX 的
    // `heading_paragraph_with_number`、TeX 的 `marked_heading_tex` 一致；
    // 其余情况编号照常排，只标文字。
    let text = marks::plain_keep_marks(text);
    let text = match number {
        Some(number) if export::whole_chunk_kind(&text) == Some(RedlineKind::Added) => {
            export::mark_added(&format!("{number}{}", export::strip_redline(&text)))
        }
        Some(number) => format!("{number}{text}"),
        None => text,
    };
    marks::append_marked_text(&mut job, metrics, &text, text_format(font, metrics.line));
    Some(job)
}

/// 公文图表题注：标签「表 N」「图 N」与题名统一用正文字体（`metrics.body_family`），
/// 与表格同为四号（`metrics.table_pt`），编号后空半字，整行居中——与 PDF 的
/// `caption-line`、Word 的 `caption_paragraph` 同一风格。
fn official_caption_line(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    tag: &str,
    number: usize,
    text: &str,
) {
    // 题注题名是固定字面：只剥一次行内标记、保留花脸稿哨兵，题名用题注正文字体。
    let text = export::table::plain_keep_marks(text);
    crate::preview::layout::line_block_runs(
        ui,
        metrics,
        &[
            crate::preview::layout::TextRun {
                text: &format!("{tag} {number} "),
                family: metrics.body_family,
                size: metrics.table_pt,
            },
            crate::preview::layout::TextRun {
                text: &text,
                family: metrics.body_family,
                size: metrics.table_pt,
            },
        ],
        Align::Center,
    );
}

pub(crate) fn content_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    block: &MarkdownBlock,
    counters: &mut [usize; 4],
    numbered: bool,
    numbering: &NumberingConfig,
    caption: Option<(&export::caption::OfficialCaptions, usize)>,
) {
    match block {
        MarkdownBlock::Heading(level, text) => {
            heading_block(ui, metrics, *level, text, counters, numbered, numbering);
        }
        MarkdownBlock::Paragraph(text) | MarkdownBlock::Subtitle(text)
            if is_renderable_paragraph(text) =>
        {
            // 已吸收为表题的段落不再按普通段落排（外层一般已跳过，这里兜底）。
            let absorbed =
                caption.is_some_and(|(captions, key)| captions.caption_paragraphs.contains(&key));
            if !absorbed {
                body_block(ui, metrics, text, true);
            }
        }
        MarkdownBlock::OrderedListItem {
            number,
            text,
            reference_list,
        } => {
            let prefix = export::render_list_item_prefix(numbering.list2, *number, *reference_list);
            numbered_body_block(
                ui,
                metrics,
                &format!("{prefix}{text}"),
                std::slice::from_ref(&(0..prefix.chars().count())),
                true,
                false,
            );
        }
        MarkdownBlock::Table {
            rows,
            header_rows,
            aligns,
            spans,
            numbered,
        } => {
            if let Some((captions, key)) = caption
                && let Some((number, text)) = captions.tables.get(&key)
            {
                official_caption_line(ui, metrics, "表", *number, text);
            }
            table_block(ui, metrics, rows, aligns, spans, *header_rows, *numbered)
        }
        MarkdownBlock::Image { alt, src } => {
            image_block(ui, metrics, alt, src);
            if let Some((captions, key)) = caption
                && let Some((number, text)) = captions.figures.get(&key)
            {
                official_caption_line(ui, metrics, "图", *number, text);
            }
        }
        MarkdownBlock::Diagram {
            source,
            caption: title,
        } => {
            diagram_image_block(ui, metrics, source, false);
            if let Some((captions, key)) = caption
                && let Some((number, text)) = captions.figures.get(&key)
            {
                official_caption_line(ui, metrics, "图", *number, text);
            } else if !title.is_empty() {
                // 没传题注参数的调用方保持旧行为（纯文字居中行）。
                aligned_block(
                    ui,
                    metrics,
                    &format!("图：{title}"),
                    export::LineAlign::Center,
                );
            }
        }
        MarkdownBlock::Aligned { align, text } => aligned_block(ui, metrics, text, *align),
        MarkdownBlock::Code { text, .. } => code_block(ui, metrics, text),
        // 公文的引用块已由 `OfficialParse` 拆成段落；研究报告的引用块在
        // `preview::research` 里自己排，都不走这里
        MarkdownBlock::Title(_)
        | MarkdownBlock::Marker(_)
        | MarkdownBlock::Html(_)
        | MarkdownBlock::Quote { .. } => {}
        MarkdownBlock::Paragraph(_) | MarkdownBlock::Subtitle(_) => {}
    }
}

/// 图片块：位图按原始尺寸画、最宽到版心宽，加载失败显示占位卡片；PDF 取引用
/// 指定的那一页（`#page=N`，默认第一页）光栅化后按版心宽度画（见
/// `preview::pdf_figure`）。图片与 PDF 都从资源库读（`images::read`，旧数据
/// 回退文件），层里只拿逻辑引用，不看磁盘路径与扩展名。
/// 外层已由 clickable 包装。
pub(crate) fn image_block(ui: &mut egui::Ui, metrics: &Metrics, alt: &str, src: &str) {
    figure_block(ui, metrics, alt, src, false);
}

/// 维基版心按当前栏宽适配插图，资源解析与 PDF 光栅化共用预览的实现。
#[cfg(feature = "ai-workbench")]
pub(crate) fn wiki_figure(ui: &mut egui::Ui, alt: &str, src: &str) {
    let width = ui.available_width().max(1.0);
    let mut metrics = Metrics::new(width, None);
    metrics.content = width;
    ui.vertical_centered(|ui| figure_block(ui, &metrics, alt, src, false));
}

/// 研究报告的插图：宽度按 `crate::document::figure_size` 定、居中，与导出的 TeX（`width=
/// 0.8\textwidth` 之类加 `\centering`）和 Word 同一规则。
pub(crate) fn research_image_block(ui: &mut egui::Ui, metrics: &Metrics, alt: &str, src: &str) {
    figure_block(ui, metrics, alt, src, true);
}

/// Mermaid 由本机 Rust 引擎生成图片后，复用普通插图的缩放与占位逻辑。
pub(crate) fn diagram_image_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    source: &str,
    research: bool,
) {
    let style = if research {
        crate::mermaid::Style::Research
    } else {
        crate::mermaid::Style::Official
    };
    match crate::mermaid::preview_png(ui.ctx(), source, style) {
        crate::mermaid::MermaidPreview::Ready { src, warning } => {
            if let Some(warning) = warning {
                ui.label(
                    egui::RichText::new(format!("图表警告：{warning}"))
                        .color(egui::Color32::from_rgb(160, 95, 20)),
                );
            }
            figure_block(ui, metrics, "图表", &src, research);
        }
        crate::mermaid::MermaidPreview::Rendering => {
            // 防抖到期前即便用户不再敲字也要继续推进帧，触发生成与收结果。
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(60));
            image_placeholder(ui, metrics, "图表", "Mermaid", "正在生成图表…");
        }
        crate::mermaid::MermaidPreview::Failed(error) => {
            image_placeholder(ui, metrics, "图表", "Mermaid", &error)
        }
    }
}

/// 预览插图内存缓存：避免每帧每张图跑多次 SQL 查询并把整张 BLOB 从加密库解出到内存。
/// TTL 内零 SQL；TTL 外只查轻量 meta 比对内容指纹，指纹不变不重读 BLOB。
struct CachedFigureSource {
    meta: Option<images::ImageMeta>,
    stamp: u64,
    bytes: Option<std::sync::Arc<[u8]>>,
    error: Option<String>,
    checked_at: std::time::Instant,
    size: usize,
}

#[derive(Default)]
struct FigureSourceCache {
    entries: std::collections::HashMap<String, CachedFigureSource>,
    total_bytes: usize,
}

thread_local! {
    static FIGURE_SOURCE_CACHE: std::cell::RefCell<FigureSourceCache> =
        std::cell::RefCell::new(FigureSourceCache::default());
}

const FIGURE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(3);
const FIGURE_CACHE_MAX_BYTES: usize = 96 * 1024 * 1024;
const FIGURE_CACHE_MAX_ENTRIES: usize = 256;

fn cached_figure_source(src: &str) -> CachedFigureSource {
    let now = std::time::Instant::now();
    let hit = FIGURE_SOURCE_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(entry) = cache.entries.get_mut(src)
            && now.duration_since(entry.checked_at) < FIGURE_CACHE_TTL
        {
            entry.checked_at = now;
            return Some(CachedFigureSource {
                meta: entry.meta.clone(),
                stamp: entry.stamp,
                bytes: entry.bytes.clone(),
                error: entry.error.clone(),
                checked_at: now,
                size: entry.size,
            });
        }
        None
    });
    if let Some(hit) = hit {
        return hit;
    }

    let meta = images::meta(src);
    let stamp = meta
        .as_ref()
        .and_then(images::stamp_of)
        .unwrap_or_else(|| images::stamp(src));
    let is_pdf = meta
        .as_ref()
        .is_some_and(|meta| meta.media_type == "application/pdf");

    // 指纹没变：只刷新检查时刻，复用已读字节，不重读 BLOB。
    let reused = FIGURE_SOURCE_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(entry) = cache.entries.get_mut(src)
            && entry.stamp == stamp
            && entry.meta.as_ref().map(|m| m.sha256.as_str())
                == meta.as_ref().map(|m| m.sha256.as_str())
        {
            entry.meta = meta.clone();
            entry.checked_at = now;
            return Some(CachedFigureSource {
                meta: meta.clone(),
                stamp,
                bytes: entry.bytes.clone(),
                error: entry.error.clone(),
                checked_at: now,
                size: entry.size,
            });
        }
        None
    });
    if let Some(reused) = reused {
        return reused;
    }

    let (bytes, error): (Option<std::sync::Arc<[u8]>>, Option<String>) = if is_pdf {
        (None, None)
    } else {
        match images::read(src) {
            Ok(bytes) => (Some(std::sync::Arc::from(bytes)), None),
            Err(error) => (None, Some(format!("{error:#}"))),
        }
    };
    let size = bytes.as_ref().map_or(0, |b| b.len());
    let fresh = CachedFigureSource {
        meta,
        stamp,
        bytes,
        error,
        checked_at: now,
        size,
    };
    FIGURE_SOURCE_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(old) = cache.entries.remove(src) {
            cache.total_bytes = cache.total_bytes.saturating_sub(old.size);
        }
        if cache.total_bytes.saturating_add(size) > FIGURE_CACHE_MAX_BYTES
            || cache.entries.len() >= FIGURE_CACHE_MAX_ENTRIES
        {
            cache.entries.clear();
            cache.total_bytes = 0;
        }
        cache.total_bytes += size;
        cache.entries.insert(
            src.to_string(),
            CachedFigureSource {
                meta: fresh.meta.clone(),
                stamp: fresh.stamp,
                bytes: fresh.bytes.clone(),
                error: fresh.error.clone(),
                checked_at: fresh.checked_at,
                size: fresh.size,
            },
        );
    });
    fresh
}

/// `research` 为真时按 `figure_size` 定宽居中，否则是公文的排法。
fn figure_block(ui: &mut egui::Ui, metrics: &Metrics, alt: &str, src: &str, research: bool) {
    let cached = cached_figure_source(src);
    let meta = cached.meta;
    let stamp = cached.stamp;
    // 引用里的 `#page=N`（从 1 起）；没带锚或写错时按第一页。占位卡片上的文件名
    // 也不该带锚。
    let (path, page) = images::split_page_anchor(src);
    // 导出与版面用的是资源库里的原名；新引用 `images/<uuid>` 本身没有语义。
    let file_name = meta.as_ref().map_or_else(
        || path.rsplit('/').next().unwrap_or(path).to_string(),
        |meta| meta.original_name.clone(),
    );
    // 格式按库里的 MIME（旧文件按扩展名回退）判断，不再看路径后缀。
    if meta
        .as_ref()
        .is_some_and(|meta| meta.media_type == "application/pdf")
    {
        return pdf_block(
            ui,
            metrics,
            alt,
            src,
            &file_name,
            stamp,
            page.unwrap_or(1),
            research,
        );
    }
    let Some(bytes) = cached.bytes else {
        let reason = cached.error.unwrap_or_else(|| "未知错误".to_string());
        return image_placeholder(ui, metrics, alt, &file_name, &format!("无法读取：{reason}"));
    };
    let uri = format!("bytes://{src}@{stamp}");
    // 用 fit_to_original_size 按纹理尺寸布局，再受 max_size 限制（宽=版心、高不设限）。
    // 不能用默认的 Fraction 适配：滚动区里 available_size.y 是无穷大，会把图片高度
    // 撑成无穷大，矩形超出可视区域而不绘制。
    let image = egui::Image::from_bytes(uri, bytes).fit_to_original_size(1.0);
    if research {
        // 纹理解码好了才知道像素尺寸；还在后台解码的那几帧照公文的排法先占着。
        let size = image
            .load_for_size(ui.ctx(), egui::vec2(metrics.content, f32::INFINITY))
            .ok()
            .and_then(|poll| match poll {
                egui::load::TexturePoll::Ready { texture } => Some(texture.size),
                egui::load::TexturePoll::Pending { .. } => None,
            });
        if let Some(size) = size.filter(|size| size.x >= 1.0 && size.y >= 1.0) {
            let source = crate::document::figure_size::FigureSource::Raster {
                width_px: size.x.round() as u32,
                height_px: size.y.round() as u32,
            };
            return centered_figure(ui, metrics, source, src, size, |ui, rect| {
                image.paint_at(ui, rect);
            });
        }
    }
    ui.add(image.max_size(egui::vec2(metrics.content, f32::INFINITY)));
}

/// 按 `figure_size` 算出的宽度占一整行版心，图画在正中。`size` 只用来取宽高比。
fn centered_figure(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    source: crate::document::figure_size::FigureSource,
    src: &str,
    size: egui::Vec2,
    paint: impl FnOnce(&mut egui::Ui, egui::Rect),
) {
    let width = metrics.content
        * crate::document::figure_size::width_fraction_for_path(source, std::path::Path::new(src))
            as f32;
    let height = width * size.y / size.x;
    let (row, _) =
        ui.allocate_exact_size(egui::vec2(metrics.content, height), egui::Sense::hover());
    let rect = egui::Rect::from_center_size(row.center(), egui::vec2(width, height));
    paint(ui, rect);
}

/// PDF 插图：引用指定的那一页（`#page=N`，默认第一页）占满版心宽，与导出的
/// `\includegraphics[width=\textwidth]` 一致。首帧还在后台读取/渲染，先画占位
/// 卡片顶上。
#[allow(clippy::too_many_arguments)]
fn pdf_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    alt: &str,
    src: &str,
    file_name: &str,
    stamp: u64,
    page: u32,
    research: bool,
) {
    // 缓存键带内容指纹；未命中时后台线程才读字节（资源库优先，旧数据回退文件），
    // 主线程不碰 IO，也不把路径传进光栅化。
    let logical = src.to_string();
    match pdf_figure::page(ui.ctx(), src, stamp, page, move || {
        let bytes = images::read(&logical).map_err(|error| format!("无法读取：{error:#}"))?;
        Ok(std::sync::Arc::new(bytes))
    }) {
        pdf_figure::PdfPage::Ready(texture) if research => {
            // 纹理的宽高比就是所选页面的宽高比；PDF 是矢量图，不受分辨率上限约束。
            let size = texture.resolution_vec2();
            let source = crate::document::figure_size::FigureSource::Vector {
                width: f64::from(size.x),
                height: f64::from(size.y),
            };
            centered_figure(ui, metrics, source, src, size, |ui, rect| {
                egui::Image::from_texture(egui::load::SizedTexture::from_handle(&texture))
                    .paint_at(ui, rect);
            });
        }
        pdf_figure::PdfPage::Ready(texture) => {
            let size = texture.resolution_vec2();
            let height = metrics.content * size.y / size.x.max(1.0);
            ui.add(
                egui::Image::from_texture(egui::load::SizedTexture::from_handle(&texture))
                    .fit_to_exact_size(egui::vec2(metrics.content, height)),
            );
        }
        pdf_figure::PdfPage::Rendering => {
            image_placeholder(
                ui,
                metrics,
                alt,
                file_name,
                &format!("PDF 插图：正在渲染第 {page} 页…"),
            );
        }
        pdf_figure::PdfPage::Failed(error) => {
            image_placeholder(ui, metrics, alt, file_name, &error);
        }
    }
}

/// 研究报告的代码块，照 `research.typ` 的 `code-block` 排：等宽 11 pt、行距
/// 16 pt，浅灰底、细框、小圆角；行号小号灰色排在框内左侧留白里。长行在框内
/// 折行，行号只标在首行。
pub(crate) fn code_block(ui: &mut egui::Ui, metrics: &Metrics, text: &str) {
    let outer_left = metrics.pt(5.0);
    let outer_right = metrics.pt(10.0);
    let inset_left = metrics.pt(15.0);
    let inset_right = metrics.pt(3.0);
    let inset_y = metrics.pt(6.0);
    let line = metrics.pt(16.0);
    let width = metrics.content - outer_left - outer_right;
    let wrap = (width - inset_left - inset_right).max(metrics.pt(20.0));
    let paper = theme::paper::bg();
    let ink = theme::paper::ink();
    let font = metrics.font(theme::FONT_RESEARCH_MONO, 11.0);
    let number_font = metrics.font(theme::FONT_SONGTI, 6.5);
    let galleys: Vec<_> = text
        .split('\n')
        .map(|row| {
            let mut job = egui::text::LayoutJob::single_section(
                row.to_string(),
                egui::TextFormat {
                    font_id: font.clone(),
                    color: ink,
                    line_height: Some(line),
                    ..Default::default()
                },
            );
            job.wrap.max_width = wrap;
            ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
        })
        .collect();
    let rows: usize = galleys.iter().map(|galley| galley.rows.len().max(1)).sum();
    let height = rows as f32 * line + inset_y * 2.0;
    ui.add_space(metrics.pt(10.0));
    place(ui, metrics, height, |painter, rect| {
        let frame = egui::Rect::from_min_size(
            egui::pos2(rect.left() + outer_left, rect.top()),
            egui::vec2(width, height),
        );
        painter.rect(
            frame,
            egui::CornerRadius::same(metrics.pt(2.0).round().clamp(0.0, 255.0) as u8),
            paper.lerp_to_gamma(ink, 0.03),
            Stroke::new(metrics.pt(0.4).max(0.5), paper.lerp_to_gamma(ink, 0.14)),
            egui::StrokeKind::Inside,
        );
        let mut y = frame.top() + inset_y;
        for (index, galley) in galleys.into_iter().enumerate() {
            let left = frame.left() + inset_left;
            let number = painter.layout_no_wrap(
                (index + 1).to_string(),
                number_font.clone(),
                paper.lerp_to_gamma(ink, 0.4),
            );
            let first = galley.rows.first();
            let baseline = first.map_or(line * 0.75, |row| row.max_y() - row.height() * 0.25);
            painter.galley(
                egui::pos2(
                    left - metrics.pt(10.0) - number.size().x,
                    y + baseline - number.size().y * 0.8,
                ),
                number,
                ink,
            );
            let size = egui::vec2(wrap, galley.rows.len().max(1) as f32 * line);
            metrics.mark_sourced_row(
                egui::Rect::from_min_size(egui::pos2(left, y), size),
                y + baseline,
            );
            y += size.y;
            painter.galley(egui::pos2(left, y - size.y), galley, ink);
        }
    });
    ui.add_space(metrics.pt(10.0));
}

/// 图片占位卡片：细边框 + 文件名与说明，宽度=版心。
pub(crate) fn image_placeholder(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    alt: &str,
    file_name: &str,
    note: &str,
) {
    let height = (metrics.line * 2.0).max(metrics.pt(24.0));
    place(ui, metrics, height, |painter, rect| {
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(2),
            Stroke::new(1.0_f32.max(metrics.scale), theme::paper::ink_faint()),
            egui::StrokeKind::Inside,
        );
        let font = metrics.body_font();
        let caption = if alt.is_empty() {
            file_name.to_string()
        } else {
            format!("{file_name}（{alt}）")
        };
        let text = format!("【图片】{caption}\n{note}");
        let galley = painter.layout(
            text,
            font,
            theme::paper::ink_muted(),
            rect.width() - metrics.pt(8.0),
        );
        let y = rect.top() + ((rect.height() - galley.size().y) / 2.0).max(metrics.pt(4.0));
        painter.galley(
            egui::pos2(rect.left() + metrics.pt(4.0), y),
            galley,
            theme::paper::bg(),
        );
    });
}

#[cfg(test)]
mod source_segment_tests {
    use super::*;

    #[test]
    fn a_soft_wrapped_paragraph_keeps_one_click_target_per_markdown_line() {
        let markdown = "第一行\n**第二行**";
        let located = export::parse_markdown_located(markdown).remove(0);
        let MarkdownBlock::Paragraph(text) = &located.block else {
            panic!("expected paragraph")
        };
        let segments = paragraph_source_segments(markdown, &located, text);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].source, 0.."第一行".len());
        let second_start = "第一行\n".len();
        assert_eq!(segments[1].source, second_start..markdown.len());
        assert_eq!(segments[0].chars, 0..3);
        assert_eq!(segments[1].chars, 3..6);
    }

    #[test]
    fn adjacent_ordered_items_keep_exact_source_line_boundaries() {
        let markdown = "正文内容：\n1. 第一项，\n1. 第二项。；\n1. 第三项，";
        let located = export::parse_markdown_located(markdown).remove(0);
        let MarkdownBlock::Paragraph(text) = &located.block else {
            panic!("expected paragraph")
        };
        assert_eq!(text, "正文内容：①第一项，②第二项。；③第三项，");
        let segments = paragraph_source_segments(markdown, &located, text);
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment.chars.clone())
                .collect::<Vec<_>>(),
            [0..5, 5..10, 10..16, 16..21]
        );
        assert_eq!(
            segments
                .iter()
                .map(|segment| &markdown[segment.source.clone()])
                .collect::<Vec<_>>(),
            ["正文内容：", "1. 第一项，", "1. 第二项。；", "1. 第三项，"]
        );
    }

    #[test]
    fn escaped_characters_and_cross_line_bold_use_visible_boundaries() {
        let markdown = "字段\\_名**称\n继续**填写";
        let located = export::parse_markdown_located(markdown).remove(0);
        let MarkdownBlock::Paragraph(text) = &located.block else {
            panic!("expected paragraph")
        };
        let segments = paragraph_source_segments(markdown, &located, text);
        assert_eq!(export::plain_text(text), "字段_名称继续填写");
        assert_eq!(segments[0].chars, 0..5);
        assert_eq!(segments[1].chars, 5..9);
    }

    #[test]
    fn latin_soft_wrap_space_belongs_to_the_following_source_line() {
        let markdown = "the quick brown\nfox jumps";
        let located = export::parse_markdown_located(markdown).remove(0);
        let MarkdownBlock::Paragraph(text) = &located.block else {
            panic!("expected paragraph")
        };
        assert_eq!(text, "the quick brown fox jumps");
        let segments = paragraph_source_segments(markdown, &located, text);
        assert_eq!(segments[0].chars, 0..15);
        assert_eq!(segments[1].chars, 15..25);
    }
}

#[cfg(test)]
mod official_caption_preview_tests {
    use super::*;

    fn visit_text_jobs<'a>(
        shape: &'a egui::epaint::Shape,
        out: &mut Vec<&'a egui::epaint::TextShape>,
    ) {
        match shape {
            egui::epaint::Shape::Vec(items) => {
                for item in items {
                    visit_text_jobs(item, out);
                }
            }
            egui::epaint::Shape::Text(text) => out.push(text),
            _ => {}
        }
    }

    #[test]
    fn official_caption_preview_strips_emphasis_and_uses_caption_font() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let output = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            official_caption_line(ui, &metrics, "表", 1, "年度*重点*指标统计表");
        });
        let mut jobs = Vec::new();
        for clipped in &output.shapes {
            visit_text_jobs(&clipped.shape, &mut jobs);
        }
        let all_text: String = jobs
            .iter()
            .map(|t| t.galley.text())
            .collect::<Vec<_>>()
            .join("");
        assert_eq!(all_text.replace(' ', ""), "表1年度重点指标统计表");
        assert!(!all_text.contains('*'));

        let expected_font = metrics.font(metrics.body_family, metrics.table_pt);
        for needle in ["表 1", "年度重点指标统计表"] {
            let mut found = false;
            for text in &jobs {
                let job = &text.galley.job;
                if let Some(at) = job.text.find(needle) {
                    for section in &job.sections {
                        if section.byte_range.start.0 <= at && at < section.byte_range.end.0 {
                            assert_eq!(section.format.font_id.family, expected_font.family);
                            found = true;
                        }
                    }
                }
            }
            assert!(found, "题注「{needle}」应使用正文字体");
        }
        for text in &jobs {
            let job = &text.galley.job;
            if let Some(at) = job.text.find("重点") {
                let mut found = false;
                for section in &job.sections {
                    if section.byte_range.start.0 <= at && at < section.byte_range.end.0 {
                        assert_eq!(section.format.font_id.family, expected_font.family);
                        assert!(!section.format.italics);
                        found = true;
                    }
                }
                assert!(found, "题注题名应有对应文字 section");
            }
        }
    }
}

#[cfg(test)]
mod subtitle_preview_tests {
    use super::*;
    use crate::models::StyleMode;

    #[test]
    fn official_parse_extracts_subtitle_only_when_enabled() {
        let md = "# 主标题\n<!-- [副标题] -->\n副标题文字\n\n正文段落。\n";
        let numbering = NumberingConfig::default();

        let enabled = OfficialParse::new(md, &numbering, StyleMode::default(), true);
        assert_eq!(
            enabled.subtitle.as_ref().map(|(t, _)| t.as_str()),
            Some("——副标题文字")
        );
        assert!(
            !enabled
                .body
                .iter()
                .any(|&i| matches!(enabled.located[i].block, MarkdownBlock::Subtitle(_))),
            "开启副标题版式时正文块序列不含副标题"
        );
        assert!(
            enabled
                .body
                .iter()
                .any(|&i| matches!(&enabled.located[i].block, MarkdownBlock::Paragraph(p) if p == "正文段落。"))
        );

        let disabled = OfficialParse::new(md, &numbering, StyleMode::default(), false);
        assert!(disabled.subtitle.is_none());
        assert!(
            disabled
                .body
                .iter()
                .any(|&i| matches!(disabled.located[i].block, MarkdownBlock::Subtitle(_))),
            "非目标文种把副标题块留在正文序列里走普通段落兜底"
        );
    }
}
