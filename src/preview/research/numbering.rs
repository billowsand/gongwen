//! 章节、图表与文框的编号状态机，以及标题块的身份构造。
//!
//! 由 src/preview/research.rs 拆分而来：本文件是模块 `preview::research::numbering`，与其它子模块共享
//! `preview::research` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::export;
use crate::export::{
    LocatedBlock, MarkdownBlock, ResearchSection, parse_research_marker, parse_unnumbered_marker,
};
use crate::mdx::common::markers::UnnumberedState;
use crate::models::NumberingConfig;
use crate::preview::research::{Caption, Kind, anchor_of, caption_text, table_captions};
use crate::research::numbering::ResearchNumbering;

/// 走一遍块序列时的区段状态与不编号子树；计数器与编号样式在共享的
/// [`ResearchNumbering`] 里。
pub(crate) struct Walk {
    section: ResearchSection,
    /// 当前研究报告公文格式的附件总数与序号（用于「附件」/「附件N」）。
    attachment_total: usize,
    attachment_index: usize,
    attachment_title_pending: bool,
    /// 附录段里是否已经用一级标题开过章：是则该段的 `##` 起整体下移一级。
    appendix_saw_h1: bool,
    /// 摘要里的首个标题已经跳过（摘要的标题由 `\begin{abstract}` 自己排）。
    abstract_skipped_heading: bool,
    /// 变更记录 / 参考文献里的首个标题已经排成不编号的章。
    star_heading_done: bool,
    /// 摘要环境已经开过（"摘要"那行标题已经排过）。
    abstract_opened: bool,
    /// 不编号标记与子树状态（与 mdx `parser::parse` 共用同一套状态机）。
    unnumbered_state: UnnumberedState,
    /// 公文格式：章→“一、”、节→“（一）”、小节→“1.”、四级→“(1)”。
    numbering: ResearchNumbering,
}

impl Default for Walk {
    fn default() -> Self {
        Self {
            section: ResearchSection::Body,
            attachment_total: 0,
            attachment_index: 0,
            attachment_title_pending: false,
            appendix_saw_h1: false,
            abstract_skipped_heading: false,
            star_heading_done: false,
            abstract_opened: false,
            unnumbered_state: UnnumberedState::default(),
            numbering: ResearchNumbering::default(),
        }
    }
}

impl Walk {
    /// 开新章：节的计数器跟着归零，与 LaTeX 的 `\chapter` 一致。
    /// 返回（纸面前缀，`\thechapter`）。
    pub(crate) fn open_chapter(&mut self) -> (String, String) {
        self.numbering.open_chapter()
    }

    pub(crate) fn open_section(&mut self, level: u8) -> String {
        self.numbering.open_section(level)
    }

    /// 图、表各自全篇连续编号，不按章清零，也不拼章号 / 附录字母。
    pub(crate) fn open_figure(&mut self) -> String {
        self.numbering.open_figure()
    }

    pub(crate) fn open_table(&mut self) -> String {
        self.numbering.open_table()
    }

    /// 文框编号：与图表同一口径，每种名称各编各的。
    pub(crate) fn open_box(&mut self, name: &str) -> String {
        self.numbering.open_box(name)
    }

    /// 开新部分。返回（纸面前缀"第一部分"，`\thepart`"一"）。
    pub(crate) fn open_part(&mut self) -> (String, String) {
        self.numbering.open_part()
    }

    /// 这个标题是否落在不编号子树里，照 mdx `parser::parse` 的判定：标记交给
    /// 紧随的标题并以它为根，更深的标题都在子树里，同级或更高一级的结束子树。
    pub(crate) fn unnumbered(&mut self, level: u8) -> bool {
        self.unnumbered_state.covers(level)
    }

    pub(crate) fn enter(&mut self, next: ResearchSection) {
        self.section = next;
        // 区段标记结束不编号子树，也把图表题注切回章号
        self.unnumbered_state.reset_root();
        self.numbering.leave_free();
        match next {
            ResearchSection::Abstract => {
                self.abstract_skipped_heading = false;
                self.abstract_opened = false;
            }
            ResearchSection::Appendix => {
                // `\appendix` 只发一次；章号从这里开始改用字母，计数重新起算。
                self.numbering.begin_appendix();
                self.appendix_saw_h1 = false;
            }
            ResearchSection::Attachment => {
                self.attachment_index += 1;
                self.attachment_title_pending = true;
                self.appendix_saw_h1 = false;
                self.numbering.begin_attachment();
            }
            ResearchSection::ChangeLog | ResearchSection::References => {
                self.star_heading_done = false;
            }
            // 章号跨部分连续，不清计数器
            ResearchSection::Body | ResearchSection::Part => {}
        }
    }
}

/// 按 mdx research 的规则走一遍块序列，给每一块定身份、算编号。
///
/// 预览要走两遍：第一遍收锚点与文献编号，第二遍才排版（`{@id}` 可以前引后面
/// 的章节，编号只有走完全文才定得下来）。两遍共用这一个函数，规则就不会各写
/// 一份、各错一处。
///
/// `visit` 的第三个参数是这一块定义的锚点 `{#id}`——只有第一遍用得上，第二遍
/// 拿到的源码里锚点已经被换掉了。
pub(crate) fn walk<'a>(
    blocks: &'a [LocatedBlock],
    markdown: &str,
    visit: impl FnMut(&'a LocatedBlock, Kind<'a>, Option<&str>),
) {
    walk_for(blocks, markdown, false, &NumberingConfig::default(), visit);
}

/// 同 [`walk`]，供公文格式预览与导出使用同一套标题编号设置。
pub(crate) fn walk_for<'a>(
    blocks: &'a [LocatedBlock],
    markdown: &str,
    official: bool,
    numbering: &NumberingConfig,
    mut visit: impl FnMut(&'a LocatedBlock, Kind<'a>, Option<&str>),
) {
    let captions = table_captions(blocks);
    let merged: std::collections::HashSet<usize> = captions.values().copied().collect();
    let attachment_total = if official {
        blocks
            .iter()
            .filter(|block| section_of(block, markdown) == Some(ResearchSection::Attachment))
            .count()
    } else {
        0
    };
    let mut walk = Walk {
        attachment_total,
        numbering: ResearchNumbering::new(official, *numbering),
        ..Walk::default()
    };

    for (index, located) in blocks.iter().enumerate() {
        let anchor = anchor_of(markdown, located);
        if merged.contains(&index) {
            visit(located, Kind::Skip, None);
            continue;
        }
        // 不编号标记只交给紧随的标题，中间隔了别的内容就作废（空行不成块）。
        if !matches!(
            located.block,
            MarkdownBlock::Title(_) | MarkdownBlock::Heading(..) | MarkdownBlock::Html(_)
        ) {
            walk.unnumbered_state.clear_pending();
        }
        let kind = match &located.block {
            // 区段标记不落在纸上，只改后面各块的身份。公文解析器把
            // `<!-- [正文] -->`、`<!-- [附件] -->` 认成了它自己的区段，落到这里
            // 按原文重判一次，免得附录被当成公文附件。
            MarkdownBlock::Html(text) => {
                if parse_unnumbered_marker(text) {
                    walk.unnumbered_state.mark();
                    visit(located, Kind::Skip, None);
                    continue;
                }
                walk.unnumbered_state.clear_pending();
                if let Some(next) = normalize_section(parse_research_marker(text), official) {
                    walk.enter(next);
                }
                Kind::Skip
            }
            MarkdownBlock::Marker(_) => {
                if let Some(next) = normalize_section(
                    parse_research_marker(&markdown[located.range.clone()]),
                    official,
                ) {
                    walk.enter(next);
                }
                Kind::Skip
            }
            // `#` 与 `##` 起走同一套区段规则：正文区段里是报告题名（归封面，
            // 不落版面），附录段里是附录自己的章标题，摘要等区段里照 mdx
            // 降级——全在 heading() 里按 level 1 判定，与 `emit_heading` 一致。
            MarkdownBlock::Title(text) => heading(&mut walk, 1, text),
            // 公文格式的副标题由正文首页抬头统一画，正文遍历跳过。
            MarkdownBlock::Subtitle(_) if official => Kind::Skip,
            MarkdownBlock::Heading(level, text) => heading(&mut walk, *level, text),
            MarkdownBlock::Image { alt, src } => Kind::Figure {
                number: (!alt.trim().is_empty()).then(|| walk.open_figure()),
                alt,
                src,
            },
            MarkdownBlock::Diagram { source, caption } => Kind::Diagram {
                number: (!caption.trim().is_empty()).then(|| walk.open_figure()),
                caption,
                source,
            },
            MarkdownBlock::Quote {
                boxed: Some(boxed), ..
            } => {
                let number = walk.open_box(&boxed.name);
                Kind::Box {
                    heading: format!("{} {number}", boxed.name),
                    number,
                    name: &boxed.name,
                    title: &boxed.title,
                }
            }
            MarkdownBlock::Quote { .. } => Kind::Citation,
            MarkdownBlock::Table { .. } => {
                let caption = captions.get(&index).map(|caption| {
                    let block = &blocks[*caption];
                    Caption {
                        number: walk.open_table(),
                        text: caption_text(block).unwrap_or_default(),
                        source: block.range.clone(),
                    }
                });
                Kind::Table { caption }
            }
            _ => Kind::Plain,
        };
        if walk.section == ResearchSection::Abstract
            && !walk.abstract_opened
            && !matches!(kind, Kind::Skip)
        {
            walk.abstract_opened = true;
            visit(located, Kind::AbstractOpen, None);
        }
        visit(located, kind, anchor);
    }
}

/// 一个标题在纸面上的身份，规则照 `TexResearchEmitter::emit_heading`。
pub(crate) fn heading(walk: &mut Walk, level: u8, text: &str) -> Kind<'static> {
    let text = text.trim().to_string();
    // 报告题名在交给 mdx 之前就被拿掉了：它既不接收不编号标记，也不打断子树。
    if walk.section == ResearchSection::Body && level == 1 {
        return Kind::ReportTitle(text);
    }
    if walk.section == ResearchSection::Attachment && walk.attachment_title_pending && level == 1 {
        walk.attachment_title_pending = false;
        return Kind::AttachmentTitle {
            index: walk.attachment_index,
            total: walk.attachment_total,
            text,
        };
    }
    let unnumbered = walk.unnumbered(level);
    match walk.section {
        ResearchSection::Abstract => {
            if walk.abstract_skipped_heading {
                Kind::AbstractHeading(text)
            } else {
                // 摘要的标题由 `\begin{abstract}` 自己排，正文里的首个标题跳过，
                // 否则纸上会出现两行"摘要"。
                walk.abstract_skipped_heading = true;
                Kind::Skip
            }
        }
        ResearchSection::ChangeLog | ResearchSection::References => {
            if walk.star_heading_done {
                Kind::SectionStar(text, level)
            } else {
                walk.star_heading_done = true;
                Kind::ChapterStar(text)
            }
        }
        ResearchSection::Appendix => {
            if level == 1 {
                walk.appendix_saw_h1 = true;
            }
            let shifted = walk.appendix_saw_h1;
            let effective = match (level, shifted) {
                (2, true) | (3, false) => 3,
                (3, true) | (4, false) => 4,
                _ => 5,
            };
            match (level, shifted) {
                (1, _) | (2, false) if unnumbered => unnumbered_chapter(walk, text),
                (1, _) | (2, false) => chapter(walk, text),
                _ if unnumbered => Kind::SectionStar(text, effective),
                _ => Kind::Section {
                    number: walk.open_section(effective),
                    text,
                    level: effective,
                },
            }
        }
        // 公文格式附件：正文标题层级与普通公文一致，`##` 起「一、」，不按章另起页。
        ResearchSection::Attachment => match level {
            1 | 2 if unnumbered => unnumbered_chapter(walk, text),
            1 | 2 => chapter(walk, text),
            3..=5 if unnumbered => Kind::SectionStar(text, level),
            3..=5 => Kind::Section {
                number: walk.open_section(level),
                text,
                level,
            },
            _ => Kind::Skip,
        },
        // 正文段的 `#` 已在上面当报告题名处理，走到这里的 `#` 都是部分段的。
        ResearchSection::Body | ResearchSection::Part => match level {
            1 => {
                // 部分标题是原文（一级标题不经公文解析器去编号），手写的
                // "第一部分"在这里按公文 `clean_heading_number` 规则剥掉（不走 mdx 的 heading::clean）。
                let text = export::clean_heading_number(&text);
                if unnumbered {
                    Kind::PartStar(text)
                } else {
                    let (heading, number) = walk.open_part();
                    Kind::Part {
                        heading,
                        number,
                        text,
                    }
                }
            }
            2 if unnumbered => unnumbered_chapter(walk, text),
            2 => chapter(walk, text),
            3..=5 if unnumbered => Kind::SectionStar(text, level),
            3..=5 => Kind::Section {
                number: walk.open_section(level),
                text,
                level,
            },
            // mdx 忽略六级以下标题。
            _ => Kind::Skip,
        },
    }
}

/// 不编号章：不占章号，其中的图表题注切到不带章号的流水号。
pub(crate) fn unnumbered_chapter(walk: &mut Walk, text: String) -> Kind<'static> {
    walk.numbering.begin_free();
    Kind::ChapterStar(text)
}

pub(crate) fn chapter(walk: &mut Walk, text: String) -> Kind<'static> {
    let (heading, number) = walk.open_chapter();
    Kind::Chapter {
        heading,
        number,
        text,
    }
}

fn normalize_section(section: Option<ResearchSection>, official: bool) -> Option<ResearchSection> {
    section.map(|section| {
        if !official && section == ResearchSection::Attachment {
            ResearchSection::Appendix
        } else {
            section
        }
    })
}

/// 取出这一块对应的研究报告区段。`MarkdownBlock::Marker` 是公文解析器认出的
/// 正文/附件/附录标记，要回读原行才能分清「附件」与「附录」。
fn section_of(block: &LocatedBlock, markdown: &str) -> Option<ResearchSection> {
    match &block.block {
        MarkdownBlock::Html(text) => parse_research_marker(text),
        MarkdownBlock::Marker(_) => markdown
            .get(block.range.clone())
            .and_then(|raw| parse_research_marker(raw.trim())),
        _ => None,
    }
}
