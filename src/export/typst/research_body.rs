//! 研究报告正文的块级整理：结构行交 mdx 解析器，普通段落与列表走宿主解析器。
//!
//! 以往先把普通区解析成文字、再写回带私用字符标记的字符串交 mdx 二次解析；现在
//! 直接产出 `mdx::common::ast::Block`，列表编号走 `Inline::ListLabel`，不再有
//! 字符串哨兵与二次解析。只规范普通正文区，研究报告专有结构保留源码。

use std::ops::Range;

use crate::export::{
    MarkdownBlock, parse_markdown_located_with_numbering, render_list_item_prefix,
};
use crate::mdx::common::ast::{Block, Inline};
use crate::mdx::common::{inline, quotes};
use crate::mdx::parser::{ParseState, is_code_fence_close, parse_with_state};
use crate::models::NumberingConfig;

/// 把研究报告正文解析成 mdx 块序列。
pub(crate) fn blocks(markdown: &str, numbering: &NumberingConfig) -> Vec<Block> {
    let mut output = Vec::new();
    let mut structural = String::new();
    let mut structural_start: Option<usize> = None;
    let mut ordinary = String::new();
    let mut parse_state = ParseState::default();
    let mut code = false;
    let mut math = false;
    let mut aligned = false;

    let flush_structural = |structural: &mut String,
                            structural_start: &mut Option<usize>,
                            output: &mut Vec<Block>,
                            parse_state: &mut ParseState| {
        if !structural.is_empty() {
            let offset = structural_start.take().unwrap_or(1).saturating_sub(1);
            for mut block in parse_with_state(structural, parse_state) {
                if let Block::Heading { line, .. } = &mut block {
                    *line += offset;
                }
                output.push(block);
            }
            structural.clear();
        }
    };
    let flush_ordinary =
        |ordinary: &mut String, output: &mut Vec<Block>, parse_state: &mut ParseState| {
            if !ordinary.is_empty() {
                if !ordinary.trim().is_empty() {
                    parse_state.note_plain_block();
                }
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
            if code && is_code_fence_close(line) {
                code = false;
            } else if math && line.ends_with("$$") {
                math = false;
            } else if aligned && line.is_empty() {
                aligned = false;
            }
            continue;
        }
        // 表题独立保留：不能被并入前后段落，否则 mdx 无法挂到表格与锚点上。
        // 文献列表标记必须和紧随的列表留在同一普通区，交宿主解析器一起认；
        // 若把它丢进结构区，标记状态就传不到普通列表上。
        let is_structural = !crate::mdx::common::markers::is_reference_list(line)
            && (line.starts_with('#')
                || line.starts_with("```")
                || line.starts_with("$$")
                || line.starts_with('<')
                || line.starts_with("![")
                || crate::document::quote::strip_marker(line).is_some()
                || crate::document::table::is_table_line(line)
                || is_caption(line));
        if is_structural {
            if !ordinary.is_empty() {
                if ordinary.trim().is_empty() {
                    if structural_start.is_none() {
                        structural_start = Some(line_no - ordinary.matches('\n').count());
                    }
                    structural.push_str(&ordinary);
                } else {
                    flush_structural(
                        &mut structural,
                        &mut structural_start,
                        &mut output,
                        &mut parse_state,
                    );
                    flush_ordinary(&mut ordinary, &mut output, &mut parse_state);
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
                flush_structural(
                    &mut structural,
                    &mut structural_start,
                    &mut output,
                    &mut parse_state,
                );
            }
            ordinary.push_str(raw);
            ordinary.push('\n');
        }
    }
    flush_ordinary(&mut ordinary, &mut output, &mut parse_state);
    flush_structural(
        &mut structural,
        &mut structural_start,
        &mut output,
        &mut parse_state,
    );
    output
}

fn is_caption(line: &str) -> bool {
    ["Table:", "table:", "TABLE:", "表:", "表：", ":", "："]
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
            MarkdownBlock::OrderedListItem {
                number,
                text,
                reference_list,
            } => {
                let prefix = render_list_item_prefix(numbering.list2, number, reference_list);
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
            MarkdownBlock::Html(_) => {}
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

/// 标签占位符定界：第 15 平面私用区字符，不会与花脸稿哨兵或正文常见字符冲突，
/// 也不含行内 Markdown 定界符，不会打断跨标签的粗体、引号、链接等配对。
const LABEL_TOKEN_OPEN: char = '\u{F0000}';
const LABEL_TOKEN_CLOSE: char = '\u{F0001}';

/// 把可见字符范围（`generated_prefixes`）还原成原文里的字节范围，先从完整文本里
/// 切出列表编号换成占位符，再对完整文本统一做一次引号正规化与行内解析，最后把
/// 占位符替换回 `Inline::ListLabel`。这样跨标签的 `**`、引号、链接定界符不会被拆断。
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

    let mut marked_text = String::with_capacity(text.len() + byte_ranges.len() * 8);
    let mut label_texts: Vec<String> = Vec::with_capacity(byte_ranges.len());
    let mut cursor = 0;
    for range in byte_ranges {
        if range.start < cursor || range.end > text.len() {
            continue;
        }
        marked_text.push_str(&text[cursor..range.start]);
        let index = label_texts.len();
        marked_text.push(LABEL_TOKEN_OPEN);
        marked_text.push_str(&index.to_string());
        marked_text.push(LABEL_TOKEN_CLOSE);
        label_texts.push(text[range.clone()].to_string());
        cursor = range.end;
    }
    marked_text.push_str(&text[cursor..]);

    let parsed = inline::parse(&quotes::convert_quotes(&marked_text));
    replace_label_tokens(parsed, &label_texts)
}

fn replace_label_tokens(inlines: Vec<Inline>, labels: &[String]) -> Vec<Inline> {
    let mut out = Vec::new();
    for item in inlines {
        match item {
            Inline::Text(text) => {
                let mut rest = text.as_str();
                while let Some(open) = rest.find(LABEL_TOKEN_OPEN) {
                    let after_open = &rest[open + LABEL_TOKEN_OPEN.len_utf8()..];
                    let Some(close) = after_open.find(LABEL_TOKEN_CLOSE) else {
                        break;
                    };
                    let token_end =
                        open + LABEL_TOKEN_OPEN.len_utf8() + close + LABEL_TOKEN_CLOSE.len_utf8();
                    match after_open[..close].parse::<usize>() {
                        Ok(index) if index < labels.len() => {
                            if open > 0 {
                                out.push(Inline::Text(rest[..open].to_string()));
                            }
                            out.push(Inline::ListLabel(labels[index].clone()));
                        }
                        _ => {
                            // 不是本函数生成的占位符：整段按普通文本保留。
                            let text_run_end = if open > 0 { open } else { token_end };
                            out.push(Inline::Text(rest[..text_run_end].to_string()));
                            if open > 0 {
                                rest = &rest[open..];
                                continue;
                            }
                            rest = &rest[token_end..];
                            continue;
                        }
                    }
                    rest = &rest[token_end..];
                }
                if !rest.is_empty() {
                    out.push(Inline::Text(rest.to_string()));
                }
            }
            Inline::Bold(children) => {
                out.push(Inline::Bold(replace_label_tokens(children, labels)));
            }
            Inline::Italic(children) => {
                out.push(Inline::Italic(replace_label_tokens(children, labels)));
            }
            other => out.push(other),
        }
    }
    out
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
            crate::mdx::typst_research::build_with_block_builder(&path, None, |body| {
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

    #[test]
    fn bare_fullwidth_colon_trailing_caption_stays_with_its_table() {
        let source = "| 甲 | 乙 |\n| --- | --- |\n| 1 | 2 |\n\n：样本分布\n";
        let blocks = blocks(source, &NumberingConfig::default());
        assert!(matches!(
            blocks.iter().find(|block| matches!(block, Block::Table { .. })),
            Some(Block::Table { caption: Some(caption), .. }) if caption == "样本分布"
        ));
        assert!(
            paragraphs(&blocks)
                .iter()
                .all(|text| !text.contains("样本分布")),
            "表题不得残留为普通段落：{blocks:?}"
        );
    }

    #[test]
    fn unnumbered_subtree_survives_plain_paragraphs_and_tables() {
        let source = concat!(
            "<!-- [正文] -->\n\n",
            "<!-- [不编号] -->\n\n",
            "## 不编号章\n\n",
            "说明段落。\n\n",
            "### 子标题\n\n",
            "表：甲\n\n| 甲 | 乙 |\n| --- | --- |\n| 1 | 2 |\n\n",
            "#### 小节标题\n\n",
            "## 恢复编号章\n\n",
            "### 正常节\n",
        );
        let blocks = blocks(source, &NumberingConfig::default());
        let mut unnumbered_flags = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            if let Block::Heading { text, .. } = block {
                let prev_unnumbered = matches!(
                    blocks[..index]
                        .iter()
                        .rev()
                        .find(|b| !matches!(b, Block::Label(_) | Block::Empty)),
                    Some(Block::Unnumbered)
                );
                unnumbered_flags.push((text.as_str(), prev_unnumbered));
            }
        }
        assert_eq!(
            unnumbered_flags,
            [
                ("不编号章", true),
                ("子标题", true),
                ("小节标题", true),
                ("恢复编号章", false),
                ("正常节", false),
            ]
        );

        // 不编号标记与标题之间隔了普通段落：标记作废，不开始不编号子树。
        let invalid = super::blocks(
            "<!-- [不编号] -->\n\n普通说明段。\n\n## 章甲\n\n### 节乙\n",
            &NumberingConfig::default(),
        );
        assert!(!invalid.iter().any(|b| matches!(b, Block::Unnumbered)));
    }

    #[test]
    fn unnumbered_subtree_pdf_numbers_match_preview_semantics() {
        let source = concat!(
            "<!-- [不编号] -->\n\n## 不编号章\n\n说明段落。\n\n",
            "### 子标题\n\n#### 小小节\n\n## 恢复编号章\n\n### 正常节\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.md");
        std::fs::write(&path, source).unwrap();
        let doc = crate::mdx::typst_research::build_with_block_builder(&path, None, |body| {
            blocks(body, &NumberingConfig::default())
        })
        .unwrap();
        let sections: Vec<(String, Option<String>)> = doc
            .blocks
            .iter()
            .filter_map(|item| match item {
                crate::mdx::typst_research::Item::Section { number, text, .. } => Some((
                    text.iter()
                        .map(|run| match run {
                            crate::mdx::typst_research::Run::S { v } => v.as_str(),
                            _ => "",
                        })
                        .collect(),
                    number.clone(),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            sections,
            [
                ("子标题".into(), None),
                ("小小节".into(), None),
                ("正常节".into(), Some("1.1".into())),
            ]
        );
    }

    #[test]
    fn inline_labels_do_not_split_bold_or_quote_pairing() {
        let blocks = blocks(
            "说明：**要点\n- 之一\n- 之二**\n\n引号：“甲\n- 丙\n- 丁”尾。\n",
            &NumberingConfig::default(),
        );
        // 第一段跨列表标签包粗体：粗体节点内嵌 ListLabel，正文不留字面 `**`。
        let first = blocks
            .iter()
            .find_map(|b| match b {
                Block::Paragraph(inlines) => Some(inlines.clone()),
                _ => None,
            })
            .expect("第一段存在");
        assert!(first.iter().any(|item| matches!(
            item,
            Inline::Bold(children) if children.iter().any(|c| matches!(c, Inline::ListLabel(_)))
        )));
        for text in paragraphs(&blocks) {
            assert!(!text.contains("**"), "不应残留粗体星号：{text}");
            assert!(!text.contains('\u{F0000}'), "不应残留占位符：{text}");
        }

        // 引号跨标签：闭合引号仍是右引号，不被切片重置成开引号。
        let joined = paragraphs(&blocks).join("\n");
        assert!(joined.contains("”尾"), "闭合引号应配成右引号：{joined}");
    }

    #[test]
    fn reference_list_marker_keeps_bracket_labels_for_research_lists() {
        let source = "<!-- [正文] -->\n\n## 参考文献\n\n<!-- [文献列表] -->\n\n3. 甲文献\n1. 乙文献\n\n1. 普通列表\n";
        let blocks = blocks(source, &NumberingConfig::default());
        let texts: Vec<String> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(inlines) => Some(
                    inlines
                        .iter()
                        .map(|inline| match inline {
                            Inline::Text(text) | Inline::ListLabel(text) => text.as_str(),
                            _ => "",
                        })
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect();
        assert!(texts.iter().any(|text| text == "[1] 甲文献"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "[2] 乙文献"), "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "1.普通列表"),
            "标记只对紧跟的一组列表生效：{texts:?}"
        );
        assert!(
            !blocks.iter().any(|block| matches!(
                block,
                Block::Paragraph(inlines)
                    if inlines.iter().any(|i| matches!(i, Inline::Text(t) if t.contains("文献列表")))
            )),
            "标记行不落版面：{blocks:?}"
        );
    }

    #[test]
    fn code_fence_with_info_suffix_inside_code_does_not_leak_body() {
        let source = concat!(
            "```text\n",
            "```not-a-close\n",
            "### 代码里的标题\n",
            "普通代码行 `code`\n",
            "```\n",
        );
        let blocks = blocks(source, &NumberingConfig::default());
        assert_eq!(blocks.len(), 1, "应只有一个完整代码块：{blocks:?}");
        match &blocks[0] {
            Block::CodeBlock { lang, content } => {
                assert_eq!(lang.as_deref(), Some("text"));
                assert_eq!(
                    content,
                    "```not-a-close\n### 代码里的标题\n普通代码行 `code`"
                );
            }
            other => panic!("应为代码块：{other:?}"),
        }
    }
}
