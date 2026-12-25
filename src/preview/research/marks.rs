//! 锚点、图表题注、交叉引用、大纲与报告题名。
//!
//! 由 src/preview/research.rs 拆分而来：本文件是模块 `preview::research::marks`，与其它子模块共享
//! `preview::research` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::export;
use crate::export::crossref;
use crate::export::crossref::ResearchMarks;
use crate::export::{LocatedBlock, MarkdownBlock};
use crate::models::{NumberingConfig, ResearchTemplate};
use crate::preview::research::numbering::walk_for;
use crate::preview::research::{CHAPTER_GAP, Kind, SECTION_GAP};
use std::borrow::Cow;
use std::ops::Range;

// 表题配对与识别已提升到 export::caption（公文三端共用），这里继续转发，
// 让 preview::research 根模块的 re-export 保持不变。
pub(crate) use crate::export::caption::{caption_text, table_captions};

/// 这一块定义的锚点 `{#id}`。锚点写在源码行尾，排版前已被剥掉，所以回原文去取。
/// 文框的锚点写在首行行尾，不在块尾。
pub(crate) fn anchor_of<'a>(markdown: &'a str, located: &LocatedBlock) -> Option<&'a str> {
    let raw = markdown.get(located.range.clone())?;
    let raw = match located.block {
        MarkdownBlock::Quote { .. } => raw.lines().next()?,
        MarkdownBlock::Diagram { .. } => raw.lines().last()?,
        MarkdownBlock::Code { .. } => return None,
        _ => raw,
    };
    crossref::split_label(raw).1
}

/// 第一遍：给全文的锚点和文献引用编号。`bib` 是文献库（`.bib` 内容）：叙述式
/// `@key` 只有键在库里才算引用，与 mdx 排 PDF 时一致。
pub(crate) fn collect_marks(blocks: &[LocatedBlock], markdown: &str, bib: &str) -> ResearchMarks {
    collect_marks_for(blocks, markdown, bib, false, &NumberingConfig::default())
}

/// 同 [`collect_marks`]，按公文格式口径编号（研究报告默认口径不变）。
pub(crate) fn collect_marks_for(
    blocks: &[LocatedBlock],
    markdown: &str,
    bib: &str,
    official: bool,
    numbering: &NumberingConfig,
) -> ResearchMarks {
    let library = export::bibliography::library(bib);
    collect_marks_with_mode(
        blocks,
        markdown,
        &|key| library.contains(key),
        |_, _| {},
        official,
        numbering,
    )
}

/// 一个锚点挂在什么东西上：`{@id}` 印的号，以及交叉引用菜单要的分类、纸面前缀和题名。
pub(crate) struct Anchored<'k> {
    kind: LabelKind,
    /// `{@id}` 印出来的那串：章是 `\thechapter`（`1`、`A`），不是"第1章"整串。
    reference: &'k str,
    /// 章、部分、文框在纸面上的整串前缀（"第1章""附录A""第一部分""案例 2.1"）；
    /// 节、图、表没有。
    heading: Option<&'k str>,
    title: &'k str,
}

impl<'k> Anchored<'k> {
    pub(crate) fn of(kind: &'k Kind<'_>) -> Option<Self> {
        let (kind, reference, heading, title) = match kind {
            Kind::Part {
                heading,
                number,
                text,
            } => (
                LabelKind::Part,
                number,
                Some(heading.as_str()),
                text.as_str(),
            ),
            Kind::Chapter {
                heading,
                number,
                text,
            } => (
                LabelKind::Chapter,
                number,
                Some(heading.as_str()),
                text.as_str(),
            ),
            // 节的深浅由编号自己说明：`1.2` 是节，`1.2.3` 起是小节，附录 `A.1` 同理。
            Kind::Section { number, text, .. } => {
                let kind = if number.matches('.').count() > 1 {
                    LabelKind::Subsection
                } else {
                    LabelKind::Section
                };
                (kind, number, None, text.as_str())
            }
            Kind::Figure {
                number: Some(number),
                alt,
                ..
            } => (LabelKind::Figure, number, None, *alt),
            Kind::Diagram {
                number: Some(number),
                caption,
                ..
            } => (LabelKind::Figure, number, None, *caption),
            Kind::Table {
                caption: Some(caption),
            } => (
                LabelKind::Table,
                &caption.number,
                None,
                caption.text.as_str(),
            ),
            Kind::Box {
                number,
                heading,
                title,
                ..
            } => (LabelKind::Box, number, Some(heading.as_str()), *title),
            _ => return None,
        };
        Some(Self {
            kind,
            reference,
            heading,
            title,
        })
    }
}

/// 同 [`collect_marks`]，每登记一个锚点就把它交给 `on_anchor`。
///
/// 交叉引用菜单与排版共用这一遍：分类、编号的口径只有一份，菜单里写的号就是纸上印的号。
pub(crate) fn collect_marks_with(
    blocks: &[LocatedBlock],
    markdown: &str,
    known: &dyn Fn(&str) -> bool,
    on_anchor: impl FnMut(&str, Anchored<'_>),
) -> ResearchMarks {
    collect_marks_with_mode(
        blocks,
        markdown,
        known,
        on_anchor,
        false,
        &NumberingConfig::default(),
    )
}

fn collect_marks_with_mode(
    blocks: &[LocatedBlock],
    markdown: &str,
    known: &dyn Fn(&str) -> bool,
    mut on_anchor: impl FnMut(&str, Anchored<'_>),
    official: bool,
    numbering: &NumberingConfig,
) -> ResearchMarks {
    let mut marks = ResearchMarks::default();
    walk_for(
        blocks,
        markdown,
        official,
        numbering,
        |located, kind, anchor| {
            if let Some(anchor) = anchor
                && let Some(target) = Anchored::of(&kind)
            {
                marks.define(anchor, target.reference);
                on_anchor(anchor, target);
            }
            // 表题自己那一块被并进了表格，锚点却写在它身上，所以要单独认一次。
            if let Kind::Table {
                caption: Some(caption),
            } = &kind
                && let Some(anchor) = markdown
                    .get(caption.source.clone())
                    .and_then(|raw| crossref::split_label(raw).1)
                && let Some(target) = Anchored::of(&kind)
            {
                marks.define(anchor, target.reference);
                on_anchor(anchor, target);
            }
            if let Some(raw) = markdown.get(located.range.clone()) {
                for key in crossref::citation_keys(raw, known) {
                    marks.cite(key);
                }
            }
        },
    );
    marks
}

/// 把全文定号后的行内标记换到已切好的块文本上：只改块文本，源范围不动，
/// 段落与列表的逐行来源映射跟着同步调整，不再逐行改写源码后重新切块。
pub(crate) fn apply_to_blocks(blocks: &mut [LocatedBlock], marks: &ResearchMarks) {
    for located in blocks {
        match &mut located.block {
            MarkdownBlock::Paragraph(text) | MarkdownBlock::OrderedListItem { text, .. } => {
                apply_with_mapping(
                    text,
                    &mut located.source_segments,
                    &mut located.generated_prefixes,
                    marks,
                );
            }
            MarkdownBlock::Title(text)
            | MarkdownBlock::Subtitle(text)
            | MarkdownBlock::Heading(_, text) => apply_text(text, marks),
            MarkdownBlock::Table { rows, .. } => {
                for cell in rows.iter_mut().flatten() {
                    apply_text(cell, marks);
                }
            }
            MarkdownBlock::Image { alt, .. } => apply_text(alt, marks),
            MarkdownBlock::Diagram { caption, .. } => apply_text(caption, marks),
            MarkdownBlock::Aligned { text, .. } => apply_text(text, marks),
            MarkdownBlock::Quote { boxed, lines } => {
                if let Some(boxed) = boxed {
                    apply_text(&mut boxed.title, marks);
                }
                for line in lines {
                    apply_text(&mut line.text, marks);
                }
            }
            MarkdownBlock::Marker(_) | MarkdownBlock::Html(_) | MarkdownBlock::Code { .. } => {}
        }
    }
}

fn apply_text(text: &mut String, marks: &ResearchMarks) {
    if let Cow::Owned(replaced) = marks.apply(text) {
        *text = replaced;
    }
}

/// 段落/列表项的 `source_segments.chars` 与 `generated_prefixes` 都是可见字符下标
/// （对应 `inline_char_spans` 的 atom 序号：成对 `**`、反引号、转义反斜杠不占位）。
/// 先按 atom 字节边界还原各来源段的原文切片再换标记，最后在新文本上按同一可见
/// 字符口径重算下标；不能拿可见下标当原始字符下标去切含 `**` 的原文。
fn apply_with_mapping(
    text: &mut String,
    source_segments: &mut [crate::export::RenderedSourceSegment],
    generated_prefixes: &mut [Range<usize>],
    marks: &ResearchMarks,
) {
    let spans = crate::export::inline_char_spans(text);
    let char_count = spans.len();
    let boundary_byte = |visible_char: usize| -> usize {
        let b = visible_char.min(char_count);
        if b == 0 {
            0
        } else if b >= char_count {
            text.len()
        } else {
            spans[b].0.start
        }
    };

    // 没有逐行来源段（如带缩进子项的独立列表项）时，按整段一个虚拟段处理以更新
    // 生成编号下标，但不往 source_segments 里补写段记录。
    let had_segments = !source_segments.is_empty();
    let seg_bounds: Vec<(usize, usize)> = if had_segments {
        source_segments
            .iter()
            .map(|segment| {
                (
                    segment.chars.start.min(char_count),
                    segment.chars.end.min(char_count),
                )
            })
            .collect()
    } else {
        vec![(0, char_count)]
    };

    let mut old_cursor_byte = 0usize;
    let mut rebuilt = String::new();
    let mut old_byte_ranges: Vec<Range<usize>> = Vec::with_capacity(seg_bounds.len());
    let mut new_byte_ranges: Vec<Range<usize>> = Vec::with_capacity(seg_bounds.len());
    let mut old_slices: Vec<String> = Vec::with_capacity(seg_bounds.len());

    for (b_start, b_end) in &seg_bounds {
        let start_byte = boundary_byte(*b_start).max(old_cursor_byte);
        let end_byte = boundary_byte(*b_end).max(start_byte);
        if old_cursor_byte < start_byte {
            rebuilt.push_str(&text[old_cursor_byte..start_byte]);
        }
        let old_slice = &text[start_byte..end_byte];
        let new_start_byte = rebuilt.len();
        rebuilt.push_str(&marks.apply(old_slice));
        let new_end_byte = rebuilt.len();
        old_byte_ranges.push(start_byte..end_byte);
        new_byte_ranges.push(new_start_byte..new_end_byte);
        old_slices.push(old_slice.to_string());
        old_cursor_byte = end_byte;
    }
    if old_cursor_byte < text.len() {
        rebuilt.push_str(&text[old_cursor_byte..]);
    }

    let seg_new_boundaries: Vec<usize> = new_byte_ranges
        .iter()
        .flat_map(|range| [range.start, range.end])
        .collect();
    let seg_new_visible = export::inline_visible_char_indices(&rebuilt, &seg_new_boundaries);

    // 生成编号边界先定位到新文本的字节位置，再统一折算成可见字符下标。
    let prefix_new_bytes: Vec<usize> = generated_prefixes
        .iter()
        .flat_map(|range| [boundary_byte(range.start), boundary_byte(range.end)])
        .map(|byte| {
            let byte = byte.min(text.len());
            for (index, range) in old_byte_ranges.iter().enumerate() {
                if byte >= range.start && byte <= range.end {
                    let slice = &old_slices[index];
                    let mut rel = (byte - range.start).min(slice.len());
                    while rel > 0 && !slice.is_char_boundary(rel) {
                        rel -= 1;
                    }
                    return new_byte_ranges[index].start + marks.apply(&slice[..rel]).len();
                }
            }
            rebuilt.len()
        })
        .collect();
    let prefix_new_visible = export::inline_visible_char_indices(&rebuilt, &prefix_new_bytes);

    if had_segments {
        for (index, segment) in source_segments.iter_mut().enumerate() {
            segment.chars = seg_new_visible[2 * index]..seg_new_visible[2 * index + 1];
        }
    }
    for (index, prefix) in generated_prefixes.iter_mut().enumerate() {
        *prefix = prefix_new_visible[2 * index]..prefix_new_visible[2 * index + 1];
    }
    *text = rebuilt;
}

/// 交叉引用目标的分类，由锚点挂在哪一块上判定，不看 id 怎么起名。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LabelKind {
    Part,
    Chapter,
    Section,
    Subsection,
    Figure,
    Table,
    Box,
}

impl LabelKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Part => "部分",
            Self::Chapter => "章",
            Self::Section => "节",
            Self::Subsection => "小节",
            Self::Figure => "图",
            Self::Table => "表",
            Self::Box => "文框",
        }
    }
}

/// 交叉引用菜单里的一条可引目标。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LabelTarget {
    pub(crate) id: String,
    pub(crate) kind: LabelKind,
    /// 纸面上印在标题或题注前的编号：第一部分、第1章、附录A、1.2、图 1.3、表 2、
    /// 专栏 2.1、案例 1.1。
    pub(crate) number: String,
    /// 标题、图注或表题，行内标记已换成纸面字面。
    pub(crate) title: String,
}

/// 全文可被 `{@id}` 引用的目标，按出现顺序；同一个 id 重复定义只留第一次，
/// 与 [`ResearchMarks::define`] 一致。
///
/// 只走第一遍解析（不排版、不做第二遍切块），比导航大纲还省；起草页只在
/// 交叉引用下拉展开时才调它。挂在不编号标题或普通段落上的锚点没有号可引，
/// 不在其列——引了也只会印成 `??`。
pub(crate) fn label_targets(markdown: &str) -> Vec<LabelTarget> {
    let blocks = export::parse_markdown_located_report(markdown, &NumberingConfig::default());
    let mut targets: Vec<LabelTarget> = Vec::new();
    // 菜单只要题名，不看文献库：叙述式 `@key` 不登记，题名里原样留着。
    let marks = collect_marks_with(&blocks, markdown, &|_| false, |id, target| {
        if targets.iter().any(|seen| seen.id == id) {
            return;
        }
        let number = match target.kind {
            LabelKind::Figure => format!("图 {}", target.reference),
            LabelKind::Table => format!("表 {}", target.reference),
            _ => target.heading.unwrap_or(target.reference).to_string(),
        };
        targets.push(LabelTarget {
            id: id.to_string(),
            kind: target.kind,
            number,
            // 第一遍的题名还带着行尾锚点和行内标记，等编号全定下来再换。
            title: target.title.to_string(),
        });
    });
    for target in &mut targets {
        if let Cow::Owned(title) = marks.apply(&target.title) {
            target.title = crossref::strip_superscript(&title).into_owned();
        }
    }
    targets
}

/// 正文引过的文献：序号、引用处数，按序号排。与排版共用第一遍，序号就是纸上印的号
/// （GB/T 7714 顺序编码制：按首次引用的先后）。
pub(crate) fn citations(markdown: &str, bib: &str) -> Vec<crossref::CitedKey> {
    collect_marks(
        &export::parse_markdown_located_report(markdown, &NumberingConfig::default()),
        markdown,
        bib,
    )
    .cited()
}

/// 导航大纲里的一条标题。
///
/// 右缘导航原先一律走公文那套计数器，研究报告的 `##` 会被排成「一、」——纸上
/// 印的是「第1章」，导航里写的是「一、」，同一个标题两个号。这里把编号交回
/// [`walk`]，与版面用的是同一遍推算。
pub(crate) struct OutlineEntry {
    /// 与公文口径对齐的层级：1 是文档标题（研究报告里是正文区段的 `#` 报告
    /// 题名——它不落正文版面，但进大纲当根），2 是章（含摘要、参考文献、
    /// 附录），3 起是 `1.1`、`1.1.1`。
    pub(crate) level: u8,
    /// 纸面上印在标题前的整串编号，连同它与标题之间那个间隔——导航直接把它和
    /// 标题拼起来，拼出来就该和纸上一模一样。不编号的章（摘要、参考文献、
    /// 版本变更记录）没有。
    pub(crate) number: Option<String>,
    pub(crate) text: String,
    /// 标题那一块在源码里的字节范围，导航靠它跳转和回查版面位置。
    pub(crate) line: Range<usize>,
    /// 这个标题在纸上实际用的字面，随模板走：经典研究报告用研究报告黑体，
    /// 研究终端用终端字体，公文格式按公文标题层级换黑体／楷体／仿宋。
    pub(crate) family: &'static str,
}

/// 扫一遍源码，按研究报告的规则取出全部标题与编号。
pub(crate) fn outline(markdown: &str) -> Vec<OutlineEntry> {
    outline_for(
        markdown,
        ResearchTemplate::Classic,
        &NumberingConfig::default(),
    )
}

/// 按当前模板与编号设置取导航大纲：编号、前缀与字面都跟当前模板的版式
/// 走同一遍推算——公文格式用公文编号，经典／终端用研究报告编号，不让导航
/// 自己另猜一套。
pub(crate) fn outline_for(
    markdown: &str,
    template: ResearchTemplate,
    numbering: &NumberingConfig,
) -> Vec<OutlineEntry> {
    let official = template.is_official();
    // 大纲只看标题，不看文献库。一次切块，再把定号后的行内标记换到块文本上。
    let mut located = export::parse_markdown_located_report(markdown, numbering);
    let marks = collect_marks_for(&located, markdown, "", official, numbering);
    apply_to_blocks(&mut located, &marks);
    let mut entries = Vec::new();
    walk_for(
        &located,
        markdown,
        official,
        numbering,
        |located, kind, _| {
            let report_title = matches!(&kind, Kind::ReportTitle(_));
            let abstract_heading = matches!(&kind, Kind::AbstractHeading(_));
            let (level, number, text) = match kind {
                // "摘要"那行标题来自 `\begin{abstract}`，不对应任何一行源码，只能挂在
                // 摘要首块内容上——跳过去落在标题正下方，够用。
                Kind::AbstractOpen => (2, None, "摘要".to_string()),
                Kind::Chapter { heading, text, .. } => {
                    let number = if official {
                        heading
                    } else {
                        format!("{heading}{CHAPTER_GAP}")
                    };
                    (2, Some(number), text)
                }
                Kind::ChapterStar(text) => (2, None, text),
                // 部分与章同级：导航只分到"章"这一层缩进，部分靠编号区分。
                // 公文格式的正文只排题目、不排"第N部分"前缀，导航也不该多出前缀。
                Kind::Part { heading, text, .. } => {
                    let number = if official {
                        None
                    } else {
                        Some(format!("{heading}{CHAPTER_GAP}"))
                    };
                    (2, number, text)
                }
                Kind::PartStar(text) => (2, None, text),
                // 报告题名是大纲的根，不占章号。
                Kind::ReportTitle(text) => (1, None, text),
                // 层级由编号自己说明：`1.1` 是节，`1.1.1` 是小节，附录的 `A.1` 同理。
                Kind::Section {
                    number,
                    text,
                    level,
                } => {
                    let number = if official {
                        number
                    } else {
                        format!("{number}{SECTION_GAP}")
                    };
                    (level, Some(number), text)
                }
                Kind::SectionStar(text, level) => (level, None, text),
                Kind::AbstractHeading(text) => (3, None, text),
                _ => return,
            };
            if text.is_empty() && number.is_none() {
                return;
            }
            let family = match template {
                ResearchTemplate::Official if report_title => crate::theme::FONT_BIAOSONG,
                ResearchTemplate::Official if abstract_heading || level <= 2 => {
                    crate::theme::FONT_HEITI
                }
                ResearchTemplate::Official => crate::preview::heading_family(level),
                ResearchTemplate::Terminal => crate::theme::FONT_RESEARCH_TERMINAL,
                ResearchTemplate::Classic => crate::theme::FONT_RESEARCH_HEI,
            };
            let clean_text = export::strip_redline(&crate::document::visible_inline_text(&text));
            entries.push(OutlineEntry {
                level,
                number,
                text: crossref::strip_superscript(&clean_text).into_owned(),
                line: located.range.clone(),
                family,
            });
        },
    );
    entries
}

/// 正文区段的第一个 `#`：报告题名。行尾锚点不算题名的一部分，剥掉。
pub(crate) fn report_title(markdown: &str) -> Option<String> {
    export::research_report_titles(markdown)
        .first()
        .map(|line| crossref::split_label(line).0.trim())
        .filter(|title| !title.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_replace_after_inline_delimiters_and_keep_visible_ranges() {
        let bib = "@book{wang2020, title={测试书}, author={王五}, year={2020}}\n";
        let markdown = concat!(
            "## 方法 {#sec:a}\n\n",
            "**重点**与`代码`和\\*转义见 {@sec:a} 与[@wang2020]，注[^n1]:(脚注内容)。\n",
            "第二行再引 {@sec:a} 与[@wang2020]。\n",
        );
        let mut located =
            export::parse_markdown_located_report(markdown, &NumberingConfig::default());
        let marks = collect_marks_for(&located, markdown, bib, false, &NumberingConfig::default());
        apply_to_blocks(&mut located, &marks);

        let para = located
            .iter()
            .find(|l| matches!(l.block, MarkdownBlock::Paragraph(_)))
            .expect("段落存在");
        let MarkdownBlock::Paragraph(text) = &para.block else {
            unreachable!()
        };
        assert!(!text.contains("{@"), "交叉引用应全部替换：{text}");
        assert!(!text.contains("[@wang2020]"), "文献引用应全部替换：{text}");
        assert!(
            text.contains("\u{E004}[1]\u{E005}"),
            "方括号引用应换上标：{text}"
        );
        assert!(text.contains("〔注：脚注内容〕"), "脚注应展开：{text}");
        assert!(text.contains("**重点**"), "粗体标记留给行内排版：{text}");

        // source_segments 覆盖新文本完整可见字符且不重叠，坐标口径与预览一致。
        assert_eq!(para.source_segments.len(), 2);
        assert_eq!(para.source_segments[0].chars.start, 0);
        assert_eq!(
            para.source_segments.last().unwrap().chars.end,
            export::inline_visible_char_index(text, text.len())
        );
        assert!(
            para.source_segments
                .windows(2)
                .all(|w| w[0].chars.end <= w[1].chars.start)
        );
        let spans = export::inline_char_spans(text);
        let second = &para.source_segments[1].chars;
        let second_visible: String = spans[second.start..second.end]
            .iter()
            .map(|s| s.1)
            .collect();
        assert!(
            second_visible.trim_start().starts_with("第二行"),
            "第二段可见映射应从第二行开始：{second_visible}"
        );
    }

    #[test]
    fn generated_prefixes_still_point_at_label_characters_after_marks() {
        let bib = "@book{wang2020, title={测试书}, author={王五}, year={2020}}\n";
        let markdown = "要求[@wang2020]：\n- **甲**\n- 乙\n";
        let mut located =
            export::parse_markdown_located_report(markdown, &NumberingConfig::default());
        let labels_of = |located: &[crate::export::LocatedBlock]| -> Vec<Vec<String>> {
            located
                .iter()
                .filter_map(|l| {
                    let MarkdownBlock::Paragraph(text) = &l.block else {
                        return None;
                    };
                    if l.generated_prefixes.is_empty() {
                        return None;
                    }
                    let spans = export::inline_char_spans(text);
                    Some(
                        l.generated_prefixes
                            .iter()
                            .map(|r| spans[r.start..r.end].iter().map(|s| s.1).collect())
                            .collect(),
                    )
                })
                .collect()
        };
        let before = labels_of(&located);
        assert!(!before.is_empty() && before.iter().all(|v| !v.is_empty()));
        let marks = collect_marks_for(&located, markdown, bib, false, &NumberingConfig::default());
        apply_to_blocks(&mut located, &marks);
        assert_eq!(labels_of(&located), before);
    }

    #[test]
    fn preview_unnumbered_subtree_walk_matches_shared_rules() {
        let markdown = concat!(
            "<!-- [不编号] -->\n\n## 不编号章\n\n说明段落。\n\n",
            "### 子标题\n\n## 正常章\n\n### 正常节\n"
        );
        let located = export::parse_markdown_located_report(markdown, &NumberingConfig::default());
        let mut kinds = Vec::new();
        walk_for(
            &located,
            markdown,
            false,
            &NumberingConfig::default(),
            |_, kind, _| match kind {
                Kind::ChapterStar(text) => kinds.push(format!("chapter-star:{text}")),
                Kind::Chapter { text, number, .. } => {
                    kinds.push(format!("chapter:{number}:{text}"))
                }
                Kind::SectionStar(text, _) => kinds.push(format!("star:{text}")),
                Kind::Section { number, text, .. } => kinds.push(format!("{number}:{text}")),
                _ => {}
            },
        );
        assert_eq!(
            kinds,
            [
                "chapter-star:不编号章",
                "star:子标题",
                "chapter:1:正常章",
                "1.1:正常节"
            ]
        );
    }
}
