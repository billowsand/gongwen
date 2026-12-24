//! 研究报告正文的块级整理：结构行交 mdx 解析器，普通段落与列表走宿主解析器。
//!
//! 以往先把普通区解析成文字、再写回带私用字符标记的字符串交 mdx 二次解析；现在
//! 直接产出 `mdx::common::ast::Block`，列表编号走 `Inline::ListLabel`，不再有
//! 字符串哨兵与二次解析。只规范普通正文区，研究报告专有结构保留源码。

use std::ops::Range;

use crate::export::{MarkdownBlock, parse_markdown_located_with_numbering, render_list_number};
use crate::mdx::common::ast::{Block, Inline};
use crate::mdx::common::{inline, quotes};
use crate::models::NumberingConfig;

/// 把研究报告正文解析成 mdx 块序列。
pub(crate) fn blocks(markdown: &str, numbering: &NumberingConfig) -> Vec<Block> {
    let mut output = Vec::new();
    let mut structural = String::new();
    let mut structural_start: Option<usize> = None;
    let mut ordinary = String::new();
    let mut code = false;
    let mut math = false;
    let mut aligned = false;

    let flush_structural =
        |structural: &mut String, structural_start: &mut Option<usize>, output: &mut Vec<Block>| {
            if !structural.is_empty() {
                let offset = structural_start.take().unwrap_or(1).saturating_sub(1);
                for mut block in crate::mdx::parser::parse(structural) {
                    if let Block::Heading { line, .. } = &mut block {
                        *line += offset;
                    }
                    output.push(block);
                }
                structural.clear();
            }
        };
    let flush_ordinary = |ordinary: &mut String, output: &mut Vec<Block>| {
        if !ordinary.is_empty() {
            output.extend(ordinary_blocks(ordinary, numbering));
            ordinary.clear();
        }
    };

    for (line_index, raw) in markdown.lines().enumerate() {
        let line_no = line_index + 1;
        let line = raw.trim();
        if code || math || aligned {
            if structural_start.is_none() {
                structural_start = Some(line_no);
            }
            structural.push_str(raw);
            structural.push('\n');
            if code && line.starts_with("```") {
                code = false;
            } else if math && line.ends_with("$$") {
                math = false;
            } else if aligned && line.is_empty() {
                aligned = false;
            }
            continue;
        }
        // 表题独立保留：不能被并入前后段落，否则 mdx 无法挂到表格与锚点上。
        let is_structural = line.starts_with('#')
            || line.starts_with("```")
            || line.starts_with("$$")
            || line.starts_with('<')
            || line.starts_with("![")
            || crate::document::quote::strip_marker(line).is_some()
            || crate::document::table::is_table_line(line)
            || is_caption(line);
        if is_structural {
            if !ordinary.is_empty() {
                if ordinary.trim().is_empty() {
                    if structural_start.is_none() {
                        structural_start = Some(line_no - ordinary.matches('\n').count());
                    }
                    structural.push_str(&ordinary);
                } else {
                    flush_structural(&mut structural, &mut structural_start, &mut output);
                    flush_ordinary(&mut ordinary, &mut output);
                }
                ordinary.clear();
            }
            if structural_start.is_none() {
                structural_start = Some(line_no);
            }
            structural.push_str(raw);
            structural.push('\n');
            code = line.starts_with("```");
            math = line.starts_with("$$") && (line == "$$" || !line[2..].ends_with("$$"));
            aligned = crate::export::parse::parse_align_marker(line).is_some();
        } else {
            if !structural.is_empty() && !line.is_empty() {
                flush_structural(&mut structural, &mut structural_start, &mut output);
            }
            ordinary.push_str(raw);
            ordinary.push('\n');
        }
    }
    flush_ordinary(&mut ordinary, &mut output);
    flush_structural(&mut structural, &mut structural_start, &mut output);
    output
}

fn is_caption(line: &str) -> bool {
    ["Table:", "table:", "TABLE:", "表:", "表：", ":"]
        .iter()
        .any(|prefix| line.starts_with(prefix))
}

/// 普通区：宿主解析器负责段内列表、独立列表及缩进子项、软换行；结果直接转块。
fn ordinary_blocks(source: &str, numbering: &NumberingConfig) -> Vec<Block> {
    let mut blocks = Vec::new();
    for located in parse_markdown_located_with_numbering(source, numbering) {
        match located.block {
            MarkdownBlock::Paragraph(text) => {
                blocks.push(Block::Paragraph(inlines_with_labels(
                    &text,
                    &located.generated_prefixes,
                )));
            }
            MarkdownBlock::OrderedListItem { number, text } => {
                let prefix = render_list_number(numbering.list2, number);
                let prefix_chars = prefix.chars().count();
                let combined = format!("{prefix}{text}");
                let labels: Vec<Range<usize>> = std::iter::once(0..prefix_chars)
                    .chain(
                        located
                            .generated_prefixes
                            .iter()
                            .map(|range| range.start + prefix_chars..range.end + prefix_chars),
                    )
                    .collect();
                blocks.push(Block::Paragraph(inlines_with_labels(&combined, &labels)));
            }
            // 理论上普通区只有段落与列表（标题、表格、代码块等都在上面分流了）；
            // 真出现别的块，按原文交 mdx 解析，不让排版在用户正文上崩掉。
            _other => {
                if let Some(raw) = source.get(located.range) {
                    blocks.extend(crate::mdx::parser::parse(raw));
                }
            }
        }
    }
    blocks
}

/// 把可见字符范围（`generated_prefixes`）还原成原文里的字节范围，并从行内文本中
/// 切出列表编号，直接生成 `Inline::ListLabel`，不再埋私用字符哨兵。
fn inlines_with_labels(text: &str, labels: &[Range<usize>]) -> Vec<Inline> {
    if labels.is_empty() {
        return inline::parse(&quotes::convert_quotes(text));
    }
    let spans = crate::export::inline_char_spans(text);
    let mut byte_ranges: Vec<Range<usize>> = Vec::with_capacity(labels.len());
    for range in labels {
        if range.is_empty() || range.end > spans.len() {
            continue;
        }
        let start = spans[range.start].0.start;
        let end = spans[range.end - 1].0.end;
        if start < end {
            byte_ranges.push(start..end);
        }
    }
    byte_ranges.sort_by_key(|range| range.start);
    let mut inlines = Vec::new();
    let mut cursor = 0;
    for range in byte_ranges {
        if range.start < cursor || range.end > text.len() {
            continue;
        }
        if cursor < range.start {
            inlines.extend(inline::parse(&quotes::convert_quotes(
                &text[cursor..range.start],
            )));
        }
        inlines.push(Inline::ListLabel(text[range.clone()].to_string()));
        cursor = range.end;
    }
    if cursor < text.len() {
        inlines.extend(inline::parse(&quotes::convert_quotes(&text[cursor..])));
    }
    inlines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ListNumbering;

    fn flatten_inlines(inlines: &[Inline]) -> String {
        let mut out = String::new();
        for item in inlines {
            match item {
                Inline::Text(text) | Inline::Code(text) => out.push_str(text),
                Inline::ListLabel(label) => {
                    out.push('«');
                    out.push_str(label);
                    out.push('»');
                }
                Inline::Bold(children) | Inline::Italic(children) => {
                    out.push_str(&flatten_inlines(children));
                }
                Inline::Link { text, .. } => out.push_str(text),
                Inline::Image { alt, .. } => out.push_str(alt),
                Inline::CrossRef(id) => {
                    out.push_str("{@");
                    out.push_str(id);
                    out.push('}');
                }
                Inline::Citation(keys) => out.push_str(&format!("[@{keys:?}]")),
                Inline::TextCitation(key) => {
                    out.push('@');
                    out.push_str(key);
                }
                Inline::Footnote(text) => out.push_str(&format!("[^:{text}]")),
                Inline::Math(source) | Inline::DisplayMath(source) => out.push_str(source),
            }
        }
        out
    }

    fn paragraphs(blocks: &[Block]) -> Vec<String> {
        blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(inlines) => Some(flatten_inlines(inlines)),
                _ => None,
            })
            .collect()
    }

    fn labels(blocks: &[Block]) -> Vec<String> {
        let mut out = Vec::new();
        fn walk(inlines: &[Inline], out: &mut Vec<String>) {
            for item in inlines {
                match item {
                    Inline::ListLabel(label) => out.push(label.clone()),
                    Inline::Bold(children) | Inline::Italic(children) => walk(children, out),
                    _ => {}
                }
            }
        }
        for block in blocks {
            if let Block::Paragraph(inlines) = block {
                walk(inlines, &mut out);
            }
        }
        out
    }

    #[test]
    fn indented_children_join_the_standalone_item_with_marked_labels() {
        let source = "1. 主要任务：\n   1. 完善制度\n   1. 强化督查\n2. 保障措施\n";
        let blocks = blocks(source, &NumberingConfig::default());
        assert_eq!(
            paragraphs(&blocks),
            vec!["«1.»主要任务：«①»完善制度«②»强化督查", "«2.»保障措施"]
        );
        // 本项序号与两个子项编号都标成列表编号，PDF 排成西文字面。
        assert_eq!(labels(&blocks), ["1.", "①", "②", "2."]);
    }

    #[test]
    fn soft_lines_and_lists_follow_preview() {
        let source = "第一行\n第二行。\n\nEnglish\nwords.\n\n要求：\n3. **甲**；\n1. 乙。\n\n3. 独立甲\n1. 独立乙\n";
        let default_blocks = blocks(source, &NumberingConfig::default());
        assert_eq!(
            paragraphs(&default_blocks),
            vec![
                "第一行第二行。",
                "English words.",
                "要求：«③»甲；«④»乙。",
                "«3.»独立甲",
                "«4.»独立乙",
            ]
        );
        let numbering = NumberingConfig {
            list1: ListNumbering::HalfParen,
            list2: ListNumbering::FullParen,
            ..Default::default()
        };
        let blocks = blocks("要求：\n- 甲\n- 乙\n\n- 丙\n- 丁", &numbering);
        assert_eq!(
            paragraphs(&blocks),
            vec!["要求：«(1)»甲«(2)»乙", "«（1）»丙", "«（2）»丁"]
        );
    }

    #[test]
    fn research_structures_keep_their_source() {
        let source = concat!(
            "## 方法 {#chap:method}\n\n",
            "```rust\nlet a = 1;\n\nlet b = 2;\n```\n\n",
            "$$\na + b\n= c\n$$\n\n",
            "<!-- [居中] -->\n第一行\n第二行\n\n",
            "<!--【RIGHT】-->\n第一行\n第二行\n\n",
            "> [!案例] 标题\n> 第一段\n> 第二段\n\n",
            "表：数据 {#tbl:data}\n\n| 甲 | 乙 |\n| --- | --- |\n| 1 | 2 |\n\n",
            "![图片](images/test.png){#fig:test}\n"
        );
        let blocks = blocks(source, &NumberingConfig::default());
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block, Block::Quote { .. }))
        );
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block, Block::CodeBlock { .. }))
        );
        assert!(blocks.iter().any(|block| matches!(block, Block::Math(_))));
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block, Block::Aligned { .. }))
        );
        assert!(blocks.iter().any(|block| matches!(
            block,
            Block::Table {
                caption: Some(_),
                ..
            }
        )));
        let text = format!("{blocks:?}");
        assert!(text.contains("chap:method"));
        assert!(text.contains("fig:test"));
    }

    #[test]
    fn pdf_data_keeps_soft_lines_inline_lists_and_empty_line_boundaries() {
        let source = "# 报告\n\n<!-- [摘要] -->\n\n摘要前半\n后半。\n\n<!-- [正文] -->\n\n## 方法\n\n短句前半\n后半。\n\n要求：\n- **甲**；\n- 乙含公式 $x=1$。\n\n3. 独立甲\n1. 独立乙\n\n1. 新组\n\n末段。";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.md");
        std::fs::write(&path, source).unwrap();
        let data = serde_json::to_value(
            crate::mdx::typst_research::build_with_block_builder(&path, |body| {
                blocks(body, &NumberingConfig::default())
            })
            .unwrap(),
        )
        .unwrap();
        let blocks = data["blocks"].as_array().unwrap();
        let abstract_block = blocks.iter().find(|b| b["k"] == "abstract").unwrap();
        assert_eq!(abstract_block["blocks"][0]["c"][0]["v"], "摘要前半后半。");
        let paragraphs: Vec<_> = blocks.iter().filter(|b| b["k"] == "par").collect();
        assert_eq!(paragraphs.len(), 6);
        assert_eq!(paragraphs[0]["c"][0]["v"], "短句前半后半。");
        assert_eq!(paragraphs[1]["c"][0]["v"], "要求：");
        assert_eq!(paragraphs[1]["c"][1]["t"], "list-label");
        assert_eq!(paragraphs[1]["c"][1]["v"], "①");
        assert_eq!(paragraphs[1]["c"][2]["t"], "b");
        assert!(
            paragraphs[1]["c"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["t"] == "math")
        );
        for (block, label, text) in [
            (paragraphs[2], "3.", "独立甲"),
            (paragraphs[3], "4.", "独立乙"),
            (paragraphs[4], "1.", "新组"),
        ] {
            assert_eq!(block["c"][0]["t"], "list-label");
            assert_eq!(block["c"][0]["v"], label);
            assert_eq!(block["c"][1]["v"], text);
        }
        assert_eq!(paragraphs[5]["c"][0]["v"], "末段。");
        assert!(blocks.iter().all(|b| b["k"] != "list"));
    }
}
