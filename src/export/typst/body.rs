//! 正文与附件分区 → 模板块。逐条对应 TeX 路径的
//! `official_letter_sections_to_tex_with_barrier_with_numbering`：同一套标题编号、
//! 紧缩合并、附件分区与横页判定，只是产出模板数据。

use super::data::{Attachment, Block, Caption, Runs, Title};
use super::runs::{
    body_runs, heading_runs, marked_runs, numbered_body_runs, numbered_line_body_runs,
    plain_marked_runs,
};
use crate::export::table::{plain_keep_marks, requires_landscape};
use crate::export::title::{self, TitlePlan};
use crate::export::{
    LineAlign, MarkdownBlock, MarkdownSection, attachment_names, official_heading_prefix,
    plain_text, redline_slice_lines, render_list_item_prefix,
};
use crate::models::{NumberingConfig, StyleMode};

/// 正文区与附件区的块。
pub(crate) struct Sections {
    pub body: Vec<Block>,
    pub attachments: Vec<Attachment>,
}

/// 标题排布（主标题、附件标题、红头呈批件首页标题共用）：单行、压缩或按词换行。
pub(crate) fn title_data(
    text: &str,
    chars_per_line: usize,
    scale_for: impl Fn(&str) -> usize,
) -> Title {
    let plain = plain_text(text);
    // 折行在纯文本上算，切片也只切「可见字 + 哨兵」：切出的每行不再带 Markdown
    // 定界符，交给只处理花脸稿标注的 plain_marked_runs 就不会出现单边星号。
    let marked_plain = plain_keep_marks(text);
    match title::title_plan(&plain, chars_per_line) {
        TitlePlan::SingleLine => Title {
            lines: vec![plain_marked_runs(&marked_plain)],
            scale: 1.0,
        },
        TitlePlan::Compressed => Title {
            lines: vec![plain_marked_runs(&marked_plain)],
            scale: scale_for(&plain) as f64 / 100.0,
        },
        TitlePlan::Wrapped(lines) => Title {
            lines: redline_slice_lines(&marked_plain, &lines)
                .iter()
                .map(|line| plain_marked_runs(line))
                .collect(),
            scale: 1.0,
        },
    }
}

/// 公文主标题与附件标题（二号、版心宽；横页按横向版心宽）。
pub(crate) fn main_title(text: &str, landscape: bool) -> Title {
    title_data(text, title::document_chars_per_line(landscape), |plain| {
        title::document_compressed_scale_percent(plain, landscape)
    })
}

/// 公文主标题的副标题：剥行内强调、保留花脸稿标注，前缀 `——` 已在解析时规范好。
pub(crate) fn subtitle_data(text: &str) -> Runs {
    plain_marked_runs(&plain_keep_marks(text))
}

/// 附件说明各行：单个附件「：名称」，多个附件「N：名称」；「附件」二字由模板补。
pub(crate) fn attachment_summary(blocks: &[MarkdownBlock]) -> Vec<Runs> {
    let names = attachment_names(blocks);
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let label = if names.len() == 1 {
                format!("：{name}")
            } else {
                format!("{}：{name}", index + 1)
            };
            numbered_body_runs(&label, &[])
        })
        .collect()
}

fn is_plain_paragraph(text: &str) -> bool {
    !text.contains("<div") && !text.contains("</div")
}

/// `barrier`：红头呈批件在正文区第一个表格 / 图片之前插一道屏障（附件区不插）。
/// `prefixes`：各块段内列表编号的可见字符范围：编号不排括号楷体。
pub(crate) fn sections(
    blocks: &[MarkdownBlock],
    lines: &[usize],
    prefixes: &[Vec<std::ops::Range<usize>>],
    style_mode: StyleMode,
    barrier: bool,
    numbering: &NumberingConfig,
    landscape_document: bool,
) -> Sections {
    let mut body_barrier = barrier;
    let mut body: Vec<Block> = Vec::new();
    let mut attachments: Vec<Attachment> = Vec::new();
    // 整份横排时附件本来就在横页上，不再逐个判定转横。
    let landscape = if landscape_document {
        Vec::new()
    } else {
        attachment_landscape_flags(blocks)
    };
    let attachment_count = blocks
        .iter()
        .filter(|block| matches!(block, MarkdownBlock::Marker(MarkdownSection::Attachment)))
        .count();
    let mut section = MarkdownSection::Body;
    let mut seen_document_title = false;
    let mut counters = [0usize; 4];
    let compact_headings = crate::export::compact_heading_flags(blocks, lines, style_mode);
    let mut table_serial = 0usize;
    // 图表题注与全文流水编号：与预览、Word 共用同一份分配结果。
    let captions = crate::export::caption::official_captions(blocks);
    let caption_data = |entry: Option<&(usize, String)>| {
        entry.map(|(number, text)| Caption {
            number: *number,
            // 题注是固定字面：剥强调标记、不另排楷体（花脸稿标注保留）。
            runs: marked_runs(text),
        })
    };

    // 当前分区的块序列：正文直接写进 body，附件写进最后一个附件。
    fn target<'a>(
        section: MarkdownSection,
        body: &'a mut Vec<Block>,
        attachments: &'a mut [Attachment],
    ) -> &'a mut Vec<Block> {
        match (section, attachments.last_mut()) {
            (MarkdownSection::Attachment, Some(attachment)) => &mut attachment.blocks,
            _ => body,
        }
    }

    let mut index = 0usize;
    while index < blocks.len() {
        let block = &blocks[index];
        let line = lines.get(index).copied();
        let numbers = |index: usize| prefixes.get(index).map_or(&[][..], Vec::as_slice);
        match block {
            MarkdownBlock::Title(_) if !seen_document_title && section == MarkdownSection::Body => {
                seen_document_title = true;
            }
            MarkdownBlock::Title(text) if section == MarkdownSection::Attachment => {
                counters = [0; 4];
                if let Some(attachment) = attachments.last_mut() {
                    attachment.title = main_title(text, landscape_document);
                }
            }
            MarkdownBlock::Title(_) => {}
            MarkdownBlock::Subtitle(_) => {
                // 副标题随主标题一起排在标题位（doc.subtitle），正文流不再重复。
                // 非普通公文文种在 frame.rs 已把 Subtitle 退回 Paragraph，走不到这里。
            }
            MarkdownBlock::Marker(MarkdownSection::Attachment) => {
                section = MarkdownSection::Attachment;
                counters = [0; 4];
                let ordinal = attachments.len();
                let label = if attachment_count == 1 {
                    "附件".to_string()
                } else {
                    format!("附件{}", ordinal + 1)
                };
                attachments.push(Attachment {
                    label,
                    landscape: landscape.get(ordinal).copied().unwrap_or(false),
                    title: Title {
                        lines: Vec::new(),
                        scale: 1.0,
                    },
                    blocks: Vec::new(),
                });
            }
            MarkdownBlock::Marker(MarkdownSection::Body) => {
                section = MarkdownSection::Body;
                counters = [0; 4];
            }
            MarkdownBlock::Heading(level, text) => {
                // 紧跟的正文段落直接在判定时取出来，下面不必再按下标取一次。
                let next_paragraph = match blocks.get(index + 1) {
                    Some(MarkdownBlock::Paragraph(p))
                        if !p.trim().is_empty() && is_plain_paragraph(p) =>
                    {
                        Some(p)
                    }
                    _ => None,
                };
                if compact_headings[index]
                    && section == MarkdownSection::Body
                    && let Some(body_text) = next_paragraph
                    && let Some(number) = official_heading_prefix(*level, &mut counters, numbering)
                {
                    let mut head = heading_runs(&number, text);
                    head.push(super::data::Run::text("。"));
                    target(section, &mut body, &mut attachments).push(Block::Compact {
                        level: *level,
                        head,
                        runs: numbered_body_runs(body_text, numbers(index + 1)),
                        line: lines.get(index + 1).copied(),
                    });
                    index += 1;
                } else if let Some(number) =
                    official_heading_prefix(*level, &mut counters, numbering)
                    && (2..=5).contains(level)
                {
                    target(section, &mut body, &mut attachments).push(Block::Heading {
                        level: *level,
                        runs: heading_runs(&number, text),
                        line,
                    });
                }
            }
            MarkdownBlock::Paragraph(text) => {
                if captions.caption_paragraphs.contains(&index) {
                    // 已吸收为表题的段落：随表格上方排出，不再按普通段落出现。
                } else if is_plain_paragraph(text) {
                    target(section, &mut body, &mut attachments).push(Block::Par {
                        runs: numbered_line_body_runs(text, numbers(index)),
                        line,
                    });
                }
            }
            MarkdownBlock::Aligned { align, text } => {
                target(section, &mut body, &mut attachments).push(Block::Aligned {
                    align: match align {
                        LineAlign::Center => "center",
                        LineAlign::Right => "right",
                    },
                    runs: body_runs(text),
                });
            }
            MarkdownBlock::OrderedListItem {
                number,
                text,
                reference_list,
            } => {
                let prefix = render_list_item_prefix(numbering.list2, *number, *reference_list);
                let mut runs = super::runs::plain_runs(&prefix);
                // 并进来的子项编号（①②）与段内列表一样，不排括号楷体。
                runs.extend(numbered_body_runs(text, numbers(index)));
                target(section, &mut body, &mut attachments).push(Block::Par {
                    runs: super::runs::with_cjk_latin_gaps(runs),
                    line,
                });
            }
            MarkdownBlock::Table {
                rows,
                header_rows,
                aligns,
                spans,
                numbered,
            } => {
                table_serial += 1;
                if let Some(mut table) = crate::export::table::to_typst_table(
                    rows,
                    aligns,
                    spans,
                    *header_rows,
                    *numbered,
                    format!("t{table_serial}"),
                ) {
                    table.caption = caption_data(captions.tables.get(&index));
                    if section == MarkdownSection::Body && std::mem::take(&mut body_barrier) {
                        body.push(Block::Barrier);
                    }
                    target(section, &mut body, &mut attachments).push(Block::Table(table));
                }
            }
            MarkdownBlock::Image { alt: _, src } => {
                if section == MarkdownSection::Body && std::mem::take(&mut body_barrier) {
                    body.push(Block::Barrier);
                }
                let (_, page) = crate::images::split_page_anchor(src);
                target(section, &mut body, &mut attachments).push(Block::Image {
                    // 页码锚只选页，资源按剥掉锚的引用读。
                    src: crate::images::normalize_ref(src),
                    page,
                    caption: caption_data(captions.figures.get(&index)),
                });
            }
            // 引用块已由 `flatten_quotes` 拆成段落；Mermaid 已在调用方物化成图片引用；
            // 代码块只有研究报告的解析出。
            MarkdownBlock::Html(_)
            | MarkdownBlock::Diagram { .. }
            | MarkdownBlock::Code { .. }
            | MarkdownBlock::Quote { .. } => {}
        }
        index += 1;
    }
    Sections { body, attachments }
}

/// 每个附件只要有一张表在竖页中横向过密，就将整个附件（而非仅表格）改为横页。
pub(crate) fn attachment_landscape_flags(blocks: &[MarkdownBlock]) -> Vec<bool> {
    let mut flags = Vec::new();
    let mut seen_document_title = false;
    let mut current_attachment = None;

    for block in blocks {
        match block {
            MarkdownBlock::Title(_) if !seen_document_title && current_attachment.is_none() => {
                seen_document_title = true
            }
            MarkdownBlock::Marker(MarkdownSection::Attachment) => {
                flags.push(false);
                current_attachment = Some(flags.len() - 1);
            }
            MarkdownBlock::Marker(MarkdownSection::Body) => current_attachment = None,
            MarkdownBlock::Table {
                rows,
                spans,
                header_rows,
                ..
            } => {
                if let Some(index) = current_attachment
                    && requires_landscape(rows, spans, *header_rows)
                {
                    flags[index] = true;
                }
            }
            _ => {}
        }
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::parse_markdown_with_lines_and_prefixes;

    /// 公文表题 / 图题进入模板数据：全文流水编号，表题段落不再按正文出现。
    #[test]
    fn official_tables_and_images_carry_running_captions() {
        let markdown = concat!(
            "# 标题\n\n正文。\n\n",
            "表：甲表\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n",
            "![甲图](images/a.png)\n\n",
            "![](images/b.png)\n\n",
            "| c | d |\n| --- | --- |\n| 3 | 4 |\n\n表：乙表\n",
        );
        let numbering = NumberingConfig::default();
        let (blocks, lines, prefixes) =
            parse_markdown_with_lines_and_prefixes(markdown, &numbering);
        let parts = sections(
            &blocks,
            &lines,
            &prefixes,
            StyleMode::default(),
            false,
            &numbering,
            false,
        );
        let table_numbers: Vec<usize> = parts
            .body
            .iter()
            .filter_map(|block| match block {
                Block::Table(table) => table.caption.as_ref().map(|caption| caption.number),
                _ => None,
            })
            .collect();
        assert_eq!(table_numbers, [1, 2]);
        let figure_numbers: Vec<usize> = parts
            .body
            .iter()
            .filter_map(|block| match block {
                Block::Image { caption, .. } => caption.as_ref().map(|caption| caption.number),
                _ => None,
            })
            .collect();
        // 空 alt 的图片不编号、不占号。
        assert_eq!(figure_numbers, [1]);
        let json = serde_json::to_string(&parts.body).unwrap();
        assert!(!json.contains("表："), "表题段落不应再按正文排：{json}");
        assert!(json.contains("甲表") && json.contains("乙表") && json.contains("甲图"));
    }

    /// 完整括号都标成楷体；只有正文行内的括号带 `ki`（四号），
    /// 独立成行的居中 / 靠右括注与整行只有括号的段落不带 `ki`（随正文）。
    #[test]
    fn aligned_and_body_parentheses_all_mark_kai() {
        let markdown = "# 标题\n\n\
            <!-- [居中] -->\n（居中括注）\n\
            <!-- [居右] -->\n（居右括注）\n\n\
            （正文独立行）\n\n\
            正文（行内括注）结束。\n";
        let numbering = NumberingConfig::default();
        let (blocks, lines, prefixes) =
            parse_markdown_with_lines_and_prefixes(markdown, &numbering);
        let parts = sections(
            &blocks,
            &lines,
            &prefixes,
            StyleMode::default(),
            false,
            &numbering,
            false,
        );
        let kai_text = |runs: &Runs| -> String {
            runs.iter()
                .filter(|run| run.k)
                .filter_map(|run| run.t.as_deref())
                .collect()
        };
        let aligned: Vec<_> = parts
            .body
            .iter()
            .filter_map(|block| match block {
                Block::Aligned { align, runs } => Some((*align, runs)),
                _ => None,
            })
            .collect();
        assert_eq!(aligned.len(), 2);
        assert_eq!(aligned[0].0, "center");
        assert_eq!(kai_text(aligned[0].1), "（居中括注）");
        assert!(
            aligned[0].1.iter().all(|run| !run.ki),
            "独立成行的对齐行随正文"
        );
        assert_eq!(aligned[1].0, "right");
        assert_eq!(kai_text(aligned[1].1), "（居右括注）");
        assert!(aligned[1].1.iter().all(|run| !run.ki));
        let paragraphs: Vec<_> = parts
            .body
            .iter()
            .filter_map(|block| match block {
                Block::Par { runs, .. } => Some(runs),
                _ => None,
            })
            .collect();
        let standalone = paragraphs
            .iter()
            .find(|runs| kai_text(runs) == "（正文独立行）")
            .expect("独立行段落");
        assert!(standalone.iter().all(|run| !run.ki), "独立成行的括号随正文");
        let inline = paragraphs
            .iter()
            .find(|runs| kai_text(runs) == "（行内括注）")
            .expect("行内括号段落");
        assert!(
            inline.iter().filter(|run| run.k).all(|run| run.ki),
            "行内括号用四号"
        );
    }
}

#[cfg(test)]
mod caption_title_wrap_tests {
    use super::*;
    use crate::export::parse_markdown_with_lines_and_prefixes;
    use crate::export::plain_text;

    #[test]
    fn official_caption_strips_emphasis_without_kai_and_keeps_redline() {
        let markdown = concat!(
            "# 测试函\n\n表：年度*重点*指标统计表\n\n",
            "| 项目 | 数值 |\n| --- | --- |\n| 甲 | 1 |\n\n",
            "表：季度*增速*表\n\n| 项目 | 数值 |\n| --- | --- |\n| 乙 | 2 |\n"
        );
        let numbering = NumberingConfig::default();
        let (blocks, lines, prefixes) =
            parse_markdown_with_lines_and_prefixes(markdown, &numbering);
        let parts = sections(
            &blocks,
            &lines,
            &prefixes,
            StyleMode::default(),
            false,
            &numbering,
            false,
        );
        let captions: Vec<_> = parts
            .body
            .iter()
            .filter_map(|block| match block {
                Block::Table(table) => table.caption.as_ref(),
                _ => None,
            })
            .collect();
        assert_eq!(captions.len(), 2);
        for (caption, expected) in captions.iter().zip(["年度重点指标统计表", "季度增速表"])
        {
            let text: String = caption.runs.iter().filter_map(|r| r.t.as_deref()).collect();
            assert_eq!(text, expected);
            assert!(
                caption.runs.iter().all(|r| !r.e && !r.b),
                "题注不排楷体强调：{:?}",
                caption.runs
            );
        }

        // 带花脸稿标注的题注：哨兵不进 runs 文本，m 标注保留。
        let marked = "年度\u{E002}重点\u{E003}指标统计表".to_string();
        let caption = Caption {
            number: 1,
            runs: marked_runs(&marked),
        };
        let text: String = caption.runs.iter().filter_map(|r| r.t.as_deref()).collect();
        assert_eq!(text, "年度重点指标统计表");
        assert!(caption.runs.iter().any(|r| r.m == Some("add")));
    }

    #[test]
    fn wrapped_emphasis_title_lines_have_no_half_markers_and_match_plain() {
        let raw = "关于*深入贯彻落实数字政府建设与治理能力现代化*的若干工作指导意见";
        let title = title_data(raw, 6, |_| 100);
        assert!(title.lines.len() > 1, "小行宽应折行：{:?}", title.lines);
        let joined: String = title
            .lines
            .iter()
            .flat_map(|runs| runs.iter().filter_map(|r| r.t.as_deref()))
            .collect();
        assert_eq!(joined, plain_text(raw), "各行拼接后等于原标题纯文本");
        let crate::export::title::TitlePlan::Wrapped(expected_lines) =
            title::title_plan(&plain_text(raw), 6)
        else {
            unreachable!()
        };
        let got_lines: Vec<String> = title
            .lines
            .iter()
            .map(|runs| runs.iter().filter_map(|r| r.t.as_deref()).collect())
            .collect();
        assert_eq!(
            got_lines, expected_lines,
            "PDF 各行文本与纯文本排布方案逐行一致"
        );
        for line in &title.lines {
            for run in line {
                assert!(!run.e && !run.b, "标题 runs 不带行内强调/加粗标记：{run:?}");
                let text = run.t.as_deref().unwrap_or_default();
                assert!(!text.contains('*'), "普通强调星号不得印出：{text}");
            }
        }

        // 转义字面星号在单行与折行里都只解析一次，保留字面 *。
        let literal = title_data(r"\*重点\*工作与\*基层\*落实", 4, |_| 100);
        let joined_literal: String = literal
            .lines
            .iter()
            .flat_map(|runs| runs.iter().filter_map(|r| r.t.as_deref()))
            .collect();
        assert_eq!(joined_literal, "*重点*工作与*基层*落实");
    }
}

#[cfg(test)]
mod official_title_emphasis_pdf_tests {
    use super::*;

    #[test]
    fn official_title_hash_emphasis_removed_in_title_data() {
        let t = main_title("关于*重点*的函", false);
        assert_eq!(t.lines.len(), 1);
        let runs = &t.lines[0];
        let text: String = runs.iter().filter_map(|r| r.t.as_deref()).collect();
        assert_eq!(text, "关于重点的函");
        assert!(runs.iter().all(|r| !r.e && !r.b));
    }
}
