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

fn char_byte_offsets(text: &str) -> Vec<usize> {
    let mut offsets: Vec<usize> = text.char_indices().map(|(byte, _)| byte).collect();
    offsets.push(text.len());
    offsets
}

/// 段落/列表项有按物理行记录的来源范围：逐段换标记并重建可见文本，同步改写
/// `source_segments` 与 `generated_prefixes` 的字符下标。
fn apply_with_mapping(
    text: &mut String,
    source_segments: &mut Vec<crate::export::RenderedSourceSegment>,
    generated_prefixes: &mut [Range<usize>],
    marks: &ResearchMarks,
) {
    if source_segments.is_empty() {
        apply_text(text, marks);
        return;
    }
    let offsets = char_byte_offsets(text);
    let char_count = offsets.len().saturating_sub(1);
    let old: Vec<String> = source_segments
        .iter()
        .map(|segment| {
            let start = offsets[segment.chars.start.min(char_count)];
            let end = offsets[segment.chars.end.min(char_count)];
            text[start..end].to_string()
        })
        .collect();
    let marked: Vec<String> = old
        .iter()
        .map(|line| marks.apply(line).into_owned())
        .collect();

    // 逐段拼接新文本，记录每段在新文本里的字符起止。
    let mut rebuilt = String::new();
    let mut cursor_char = 0usize;
    let mut new_rel: Vec<(usize, usize)> = Vec::with_capacity(old.len());
    let mut new_segments: Vec<crate::export::RenderedSourceSegment> = Vec::with_capacity(old.len());
    let mut old_seg_ranges: Vec<Range<usize>> = Vec::with_capacity(old.len());
    for (index, segment) in source_segments.iter().enumerate() {
        let seg_start = segment.chars.start.min(char_count);
        let seg_end = segment.chars.end.min(char_count);
        if cursor_char < seg_start {
            let byte_start = offsets[cursor_char];
            let byte_end = offsets[seg_start];
            rebuilt.push_str(&text[byte_start..byte_end]);
        }
        let new_start = rebuilt.chars().count();
        rebuilt.push_str(&marked[index]);
        let new_end = rebuilt.chars().count();
        let mut updated = segment.clone();
        updated.chars = new_start..new_end;
        new_segments.push(updated);
        new_rel.push((new_start, seg_start));
        old_seg_ranges.push(seg_start..seg_end);
        cursor_char = seg_end;
    }
    if cursor_char < char_count {
        let byte_start = offsets[cursor_char];
        rebuilt.push_str(&text[byte_start..]);
    }

    let map_char = |old_char: usize| -> usize {
        for (index, range) in old_seg_ranges.iter().enumerate() {
            if range.contains(&old_char) && old_char != range.end {
                let prefix_chars = old_char - range.start;
                let prefix = if prefix_chars == 0 {
                    Cow::Borrowed("")
                } else {
                    marks.apply(&old[index][..char_prefix_bytes(&old[index], prefix_chars)])
                };
                return new_rel[index].0 + prefix.chars().count();
            }
        }
        // 落在段间缝隙或文本末尾：按前一段结尾定位。
        for (index, range) in old_seg_ranges.iter().enumerate() {
            if old_char < range.start {
                return new_rel[index].0;
            }
        }
        rebuilt.chars().count()
    };

    for prefix in generated_prefixes.iter_mut() {
        let start = map_char(prefix.start);
        let end = map_char(prefix.end);
        *prefix = start..end;
    }
    *source_segments = new_segments;
    *text = rebuilt;
}

fn char_prefix_bytes(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(byte, _)| byte)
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
