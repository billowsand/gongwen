//! 正文与议程：智能表格、正文块排版与会议议程导出。
//!
//! 由 src/export/docx.rs 拆分而来：本文件是模块 `export::docx::content`，与其它子模块共享
//! `export::docx` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use super::runs::{plain_marked_runs, table_plain_run};
use crate::export::docx::{
    AGENDA_NUMBERING_ID, BoldFont, TABLE_CONTENT_WIDTH_TWIPS, TABLE_SIZE, agenda_blank_line,
    agenda_body_paragraph, aligned_paragraph, body_paragraph, body_runs, body_size,
    caption_paragraph, chinese_fonts, document_title_paragraph, docx_name,
    heading_paragraph_with_number, image_paragraph, ordered_list_paragraph, security_runs,
    table_runs_sized,
};
use crate::export::table::{
    CellPlan, ColumnAlignment, cell_plan, is_plain_name_cell, resolve_cell_alignment, to_docx_grid,
};
use crate::export::title;
use crate::export::{
    ColumnAlign, MarkdownBlock, TableSpan, official_heading_prefix, plain_text, table_span_at,
};
use crate::models::{DraftInput, FontConfig, ListNumbering, NumberingConfig};
use anyhow::{Context, Result};
use docx_rs::*;
use std::path::Path;

#[allow(clippy::too_many_arguments)]
pub(crate) fn add_smart_table_with_width(
    mut doc: Docx,
    rows: &[Vec<String>],
    aligns: &[ColumnAlign],
    spans: &[TableSpan],
    header_rows: usize,
    numbered: bool,
    bold: BoldFont<'_>,
    width_twips: usize,
) -> Docx {
    if rows.is_empty() {
        return doc;
    }
    let header_rows = header_rows.clamp(1, rows.len());
    let (grid, alignments) = to_docx_grid(
        rows,
        aligns,
        spans,
        header_rows,
        width_twips,
        TABLE_SIZE * 10,
    );
    if grid.is_empty() {
        return doc;
    }
    let name_column = crate::export::table::name_column(rows, header_rows);

    let table_rows = rows
        .iter()
        .enumerate()
        .map(|(row_index, row)| {
            let header = row_index < header_rows;
            let mut cells = Vec::new();
            let mut column_index = 0usize;
            while column_index < grid.len() {
                let span = table_span_at(spans, row_index, column_index);
                if span.is_some_and(|span| span.column != column_index) {
                    column_index += 1;
                    continue;
                }
                // 跨度理应落在网格内（`parse_table_cells` 保证矩形），但 `TableSpan`
                // 是普通结构体，起草页那边也在手改跨度；夹一下，表格画歪总好过 panic。
                let column_span = span
                    .map_or(1, |span| span.column_span)
                    .min(grid.len() - column_index);
                let width = grid[column_index..column_index + column_span]
                    .iter()
                    .sum::<usize>();
                let continuation = span.is_some_and(|span| span.row != row_index);
                let text = if continuation {
                    ""
                } else {
                    row.get(column_index).map_or("", String::as_str)
                };
                // 表头一律居中；正文单元格按列对齐（分隔行写了冒号就以它为准），
                // 横向合并格则按跨列统一判定，Word 与预览、TeX 保持一致。
                let column_alignment = resolve_cell_alignment(
                    rows,
                    spans,
                    header_rows,
                    &alignments,
                    numbered,
                    row_index,
                    column_index,
                );
                // 序号表的分组行整格换楷体，字号不变：Word、预览与 Typst 模板同源。
                let kai = crate::export::table::is_group_cell(
                    numbered,
                    spans,
                    header_rows,
                    grid.len(),
                    row_index,
                    column_index,
                );
                let alignment = match column_alignment {
                    ColumnAlignment::Center => AlignmentType::Center,
                    ColumnAlignment::Right => AlignmentType::Right,
                    ColumnAlignment::Left if kai => AlignmentType::Left,
                    ColumnAlignment::Left => AlignmentType::Both,
                };
                // 分几行、压不压与预览、PDF 同一条判定（`table::cell_plan`）。
                // 写了 `<br>` 的姓名格按手写的行排，不再按单个姓名撑宽。
                let is_name = name_column == Some(column_index)
                    && !header
                    && !crate::document::table::has_cell_break(text);
                let mut paragraph = Paragraph::new();
                match cell_plan(text, column_alignment, is_name, width) {
                    CellPlan::Lines(pieces) => {
                        for (index, piece) in pieces.iter().enumerate() {
                            for run in table_runs_sized(piece, header, kai, TABLE_SIZE, bold) {
                                paragraph = paragraph.add_run(run);
                            }
                            if index + 1 < pieces.len() {
                                paragraph = paragraph
                                    .add_run(Run::new().add_break(BreakType::TextWrapping));
                            }
                        }
                    }
                    CellPlan::PlainLines(pieces) => {
                        // 自动均衡折行切出的已是纯文本（只带哨兵），不再按行内 Markdown 解析。
                        for (index, piece) in pieces.iter().enumerate() {
                            for run in plain_marked_runs(piece, |plain| {
                                table_plain_run(plain, header, kai, TABLE_SIZE)
                            }) {
                                paragraph = paragraph.add_run(run);
                            }
                            if index + 1 < pieces.len() {
                                paragraph = paragraph
                                    .add_run(Run::new().add_break(BreakType::TextWrapping));
                            }
                        }
                    }
                    _ if is_name && is_plain_name_cell(text) => {
                        let cleaned = plain_text(text);
                        let (name_text, size) = docx_name(&cleaned, TABLE_SIZE);
                        let run = table_plain_run(&name_text, false, kai, size);
                        paragraph = paragraph.add_run(run);
                    }
                    CellPlan::Compressed(scale) => {
                        for run in table_runs_sized(text, header, kai, TABLE_SIZE, bold) {
                            paragraph = paragraph.add_run(run.stretch(scale as i32));
                        }
                    }
                    CellPlan::Plain => {
                        for run in table_runs_sized(text, header, kai, TABLE_SIZE, bold) {
                            paragraph = paragraph.add_run(run);
                        }
                    }
                }
                let paragraph = paragraph.align(alignment).line_spacing(
                    LineSpacing::new()
                        .line(420)
                        .line_rule(LineSpacingType::Exact),
                );
                // 竖向居中要写死：Word 的默认是顶对齐，而预览和 TeX 都居中。
                // 纵向合并会把这点差别放大成一眼可见的错位——跨三行的格子在预览里
                // 居中、在 Word 里贴着顶。
                let mut cell = TableCell::new()
                    .width(width, WidthType::Dxa)
                    .vertical_align(VAlignType::Center)
                    .add_paragraph(paragraph);
                if column_span > 1 {
                    cell = cell.grid_span(column_span);
                }
                if let Some(span) = span.filter(|span| span.row_span > 1) {
                    cell = cell.vertical_merge(if span.row == row_index {
                        VMergeType::Restart
                    } else {
                        VMergeType::Continue
                    });
                }
                cells.push(cell);
                column_index += column_span;
            }
            TableRow::new(cells)
        })
        .collect::<Vec<_>>();

    let borders = TableBorders::new()
        .set(TableBorder::new(TableBorderPosition::Top).size(4))
        .set(TableBorder::new(TableBorderPosition::Left).size(4))
        .set(TableBorder::new(TableBorderPosition::Bottom).size(4))
        .set(TableBorder::new(TableBorderPosition::Right).size(4))
        .set(TableBorder::new(TableBorderPosition::InsideH).size(4))
        .set(TableBorder::new(TableBorderPosition::InsideV).size(4));
    let table = Table::new(table_rows)
        .set_grid(grid)
        .width(width_twips, WidthType::Dxa)
        .layout(TableLayoutType::Fixed)
        .set_borders(borders);
    doc = doc.add_table(table);
    doc
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn add_official_content_block(
    mut doc: Docx,
    block: &MarkdownBlock,
    counters: &mut [usize; 4],
    numbering: &NumberingConfig,
    bold: BoldFont<'_>,
    width_twips: usize,
    captions: &crate::export::caption::OfficialCaptions,
    index: usize,
) -> Docx {
    match block {
        MarkdownBlock::Heading(level, text) => {
            // 编号前缀与标题文字分开进 run：新增标题整体加框时编号也进框
            // （方案规则 8），需要知道前缀边界。
            let number = official_heading_prefix(*level, counters, numbering);
            if let Some(number) = number {
                doc = doc.add_paragraph(heading_paragraph_with_number(*level, Some(&number), text));
            }
        }
        MarkdownBlock::Paragraph(text) | MarkdownBlock::Subtitle(text)
            if !text.trim().is_empty()
                && !text.contains("<div")
                && !text.contains("</div")
                && !captions.caption_paragraphs.contains(&index) =>
        {
            doc = doc.add_paragraph(body_paragraph(text, bold));
        }
        MarkdownBlock::Aligned { align, text } => {
            doc = doc.add_paragraph(aligned_paragraph(*align, text, bold));
        }
        MarkdownBlock::OrderedListItem {
            number,
            text,
            reference_list,
        } => {
            doc = doc.add_paragraph(ordered_list_paragraph(
                *number,
                text,
                numbering.list2,
                *reference_list,
                bold,
                &[],
            ));
        }
        MarkdownBlock::Table {
            rows,
            header_rows,
            aligns,
            spans,
            numbered,
        } => {
            // 表题排在表格上方，keep_next 与表格同页。
            if let Some((number, text)) = captions.tables.get(&index) {
                doc = doc.add_paragraph(caption_paragraph("表", *number, text, true));
            }
            doc = add_smart_table_with_width(
                doc,
                rows,
                aligns,
                spans,
                *header_rows,
                *numbered,
                bold,
                width_twips,
            )
        }
        MarkdownBlock::Image { src, .. } => {
            if let Some(paragraph) = image_paragraph(src, width_twips) {
                doc = doc.add_paragraph(paragraph);
                // 图题只跟真正写进 Word 的图一起出；坏 PDF / 缺页时不留下
                // 一条没有图的「图 N」。
                if let Some((number, text)) = captions.figures.get(&index) {
                    doc = doc.add_paragraph(caption_paragraph("图", *number, text, false));
                }
            }
        }
        _ => {}
    }
    doc
}

pub(crate) fn agenda_numbering() -> AbstractNumbering {
    AbstractNumbering::new(AGENDA_NUMBERING_ID).add_level(
        Level::new(
            0,
            Start::new(1),
            NumberFormat::new("decimal"),
            LevelText::new("%1."),
            LevelJc::new("left"),
        )
        .suffix(LevelSuffixType::Nothing)
        .fonts(chinese_fonts("仿宋_GB2312"))
        .size(body_size()),
    )
}

pub(crate) fn write_meeting_agenda_docx(
    path: &Path,
    input: &DraftInput,
    markdown: &str,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    elements: &crate::visual_diff::ElementMarks,
) -> Result<()> {
    let bold = fonts.bold_family_docx();
    let title = markdown
        .lines()
        .find_map(|line| line.trim().strip_prefix("# "))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(input.title_hint.as_str());
    let security_level = if input.profile.security_level.trim().is_empty() {
        "【待核实：密级】"
    } else {
        input.profile.security_level.trim()
    };
    // 「内部」不标保密期限：期限留空也不补「【待核实：保密期限】」，避免印成「内部★…」。
    let security_period = if security_level == "内部" {
        ""
    } else if input.profile.security_period.trim().is_empty() {
        "【待核实：保密期限】"
    } else {
        input.profile.security_period.trim()
    };

    let mut doc = Docx::new()
        .page_size(11906, 16838)
        .page_margin(PageMargin {
            top: 2098,
            bottom: super::BODY_BOTTOM_MARGIN_TWIPS,
            left: 1587,
            right: 1474,
            header: 567,
            footer: super::FOOTER_DISTANCE_TWIPS,
            gutter: 0,
        })
        .default_fonts(chinese_fonts("仿宋_GB2312"))
        .default_size(body_size())
        .default_line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .add_abstract_numbering(agenda_numbering())
        .add_numbering(Numbering::new(AGENDA_NUMBERING_ID, AGENDA_NUMBERING_ID));

    // 会议议程同样走 \pagestyle{fancy}：首页无页码，其后按页码样式排。
    // TeX 的会议议程类选项不带 duplex，页码固定居中。
    doc = super::add_official_page_footers(doc, false);

    // 指人专办：勾选后在“密级★保密期限”后空 1em（em space），再以黑体标注“指人专办”。
    // 会议议程密级行整体黑体加粗，西文及保密期限数字也使用黑体。
    let special = crate::export::element_display::special_handling_suffix(input);
    let mut security = Paragraph::new();
    for run in security_runs(
        security_level,
        security_period,
        special,
        "黑体",
        true,
        elements.security(),
    ) {
        security = security.add_run(run);
    }
    doc = doc.add_paragraph(
        security
            .align(AlignmentType::Left)
            .line_spacing(
                LineSpacing::new()
                    .line(super::SECURITY_FIRST_LINE_TWIPS as i32)
                    .line_rule(LineSpacingType::Exact),
            )
            .keep_next(true),
    );
    doc = doc.add_paragraph(agenda_blank_line());
    let plan = title::title_plan(&plain_text(title), title::chars_per_line());
    doc = doc.add_paragraph(
        document_title_paragraph(title, &plan, false)
            .line_spacing(
                LineSpacing::new()
                    .line(super::body_line_twips() as i32)
                    .line_rule(LineSpacingType::Exact),
            )
            .keep_next(true),
    );
    doc = doc.add_paragraph(agenda_blank_line());

    // 会议议程事项固定用「1. 2. 3.」阿拉伯数字，不随设置里的列表编号样式变化
    // （与 latex::meeting_agenda_tex_with_numbering 同一约定）。
    let mut agenda_numbering_config = *numbering;
    agenda_numbering_config.list1 = ListNumbering::DecimalDot;
    agenda_numbering_config.list2 = ListNumbering::DecimalDot;

    let blocks = crate::export::parse_markdown_with_numbering(markdown, &agenda_numbering_config);
    let captions = crate::export::caption::official_captions(&blocks);
    // 附件区段与议程正文分开收集：原先议程把附件正文直接混进主表末尾且丢掉标题，
    // 现在按通用公文规则在正文后另起页排「附件N」标签、附件标题与附件内容。
    let mut body_blocks: Vec<(usize, &MarkdownBlock)> = Vec::new();
    let mut attachment_blocks: Vec<(usize, &MarkdownBlock)> = Vec::new();
    let mut in_attachment = false;
    for (index, block) in blocks.iter().enumerate() {
        match block {
            MarkdownBlock::Marker(section) => {
                in_attachment = matches!(section, crate::export::MarkdownSection::Attachment);
                if in_attachment {
                    attachment_blocks.push((index, block));
                }
            }
            _ if in_attachment => attachment_blocks.push((index, block)),
            MarkdownBlock::Title(_) => {}
            _ => body_blocks.push((index, block)),
        }
    }

    let mut counters = [0; 4];
    for (index, block) in body_blocks {
        match block {
            // “一、时间地点”等三节在 TeX/预览里都是普通正文段（仿宋三号、首行缩进
            // 两字），不另作黑体标签处理。
            MarkdownBlock::OrderedListItem { text, .. } => {
                let mut item = agenda_body_paragraph();
                for run in body_runs(text, bold) {
                    item = item.add_run(run);
                }
                doc = doc.add_paragraph(
                    item.numbering(NumberingId::new(AGENDA_NUMBERING_ID), IndentLevel::new(0)),
                );
            }
            _ => {
                doc = add_official_content_block(
                    doc,
                    block,
                    &mut counters,
                    &agenda_numbering_config,
                    bold,
                    TABLE_CONTENT_WIDTH_TWIPS,
                    &captions,
                    index,
                )
            }
        }
    }

    if !attachment_blocks.is_empty() {
        let names = crate::export::attachment_names(&blocks);
        if !names.is_empty() {
            doc = super::signature::add_attachment_summary(doc, &names, bold);
        }
        doc = doc.add_paragraph(Paragraph::new().add_run(Run::new().add_break(BreakType::Page)));
        let landscape = input.landscape();
        let mut counters = [0usize; 4];
        let attachment_count = attachment_blocks
            .iter()
            .filter(|(_, block)| {
                matches!(
                    block,
                    MarkdownBlock::Marker(crate::export::MarkdownSection::Attachment)
                )
            })
            .count();
        let mut attachment_index = 0usize;
        for (index, block) in attachment_blocks {
            match block {
                MarkdownBlock::Marker(crate::export::MarkdownSection::Attachment) => {
                    if attachment_index > 0 {
                        doc = doc.add_paragraph(
                            Paragraph::new().add_run(Run::new().add_break(BreakType::Page)),
                        );
                    }
                    attachment_index += 1;
                    counters = [0; 4];
                    let label = if attachment_count == 1 {
                        "附件".to_string()
                    } else {
                        format!("附件{attachment_index}")
                    };
                    doc = doc.add_paragraph(super::paragraphs::attachment_label_paragraph(&label));
                }
                MarkdownBlock::Title(text) => {
                    counters = [0; 4];
                    doc = doc.add_paragraph(
                        super::paragraphs::attachment_document_title_paragraph(text, landscape),
                    );
                }
                _ => {
                    doc = add_official_content_block(
                        doc,
                        block,
                        &mut counters,
                        numbering,
                        bold,
                        TABLE_CONTENT_WIDTH_TWIPS,
                        &captions,
                        index,
                    )
                }
            }
        }
    }

    let bytes = super::embed_fonts::pack(doc.build()).context("生成会议议程 DOCX 失败")?;
    crate::memory_io::write_output(path, &bytes)?;
    Ok(())
}

#[cfg(test)]
mod agenda_attachment_tests {
    use super::*;

    #[test]
    fn meeting_agenda_docx_renders_attachments_on_separate_pages() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("agenda.docx");
        let input = DraftInput {
            kind: crate::models::TemplateKind::MeetingAgenda,
            profile: crate::models::TemplateProfile::for_kind(
                crate::models::TemplateKind::MeetingAgenda,
            ),
            ..Default::default()
        };
        let markdown = concat!(
            "# 会议标题\n\n",
            "一、时间地点：2026年8月20日（星期四）14:30，三楼会议室。\n\n",
            "二、参加人员：各处室负责人。\n\n",
            "三、研讨内容：\n\n1. 汇报进展；\n2. 研究事项。\n\n",
            "<!-- [附件] -->\n\n# 议程材料附表\n\n议程附件独有正文段落。\n"
        );
        write_meeting_agenda_docx(
            &target,
            &input,
            markdown,
            &FontConfig::default(),
            &NumberingConfig::default(),
            &crate::visual_diff::ElementMarks::default(),
        )
        .expect("会议议程含附件应能导出 Word");

        use std::io::Read;
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&target).unwrap()).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(
            xml.contains("议程附件独有正文段落"),
            "议程附件正文必须排进 Word"
        );
        assert!(xml.contains("议程材料附表"), "议程附件标题必须排进 Word");
        assert!(
            xml.find("汇报进展").unwrap() < xml.find("议程附件独有正文段落").unwrap(),
            "附件正文应排在议程正文之后"
        );
        assert!(xml.contains("w:type=\"page\""), "附件前应另起页");
    }
}
