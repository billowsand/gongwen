//! Markdown 解析：块/节/表格/图片识别与源码定位。
//!
//! 由 src/export/mod.rs 拆分而来：本文件是模块 `export::parse`，与其它子模块共享
//! `export` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::export::{
    attachment_title_name, clean_heading_number, legacy_attachment_label, render_heading_number,
    render_list_number,
};
pub(crate) use crate::markdown_syntax::{
    is_table_row, is_table_separator, parse_heading, parse_list_item, parse_ordered_item,
    parse_reference_list_marker, parse_research_marker, parse_section_marker, parse_table_cells,
    parse_table_row,
};
use crate::models::{NumberingConfig, StyleMode};
use std::borrow::Cow;

#[cfg(test)]
mod regression_tests;

#[cfg(test)]
mod nested_list_tests;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum MarkdownBlock {
    Title(String),
    /// 主标题的副标题：源码里写作独占一行的 `<!-- [副标题] -->` 加下一非空文字行。
    /// 读取期只保留绑定在正文区主标题上的那一条，文本已规范为「——内容」（仍按
    /// 标题口径在渲染时剥除行内强调标记）；位置不对、悬空或多出来的标记退回普通
    /// `Paragraph`，保证文字不丢。仅普通公文与研究报告公文格式按副标题版式渲染，
    /// 其余文种按普通正文段落显示。
    Subtitle(String),
    Heading(u8, String),
    Paragraph(String),
    /// 独立列表的一项。源码写 `1. 内容` 或 `- 内容` 都归到这里——公文不分有序
    /// 无序（见 `parse_list_item`）。`number` 是按同一组连续列表自动计算后的
    /// 显示序号，样式取设置里的有序列表编号。
    ///
    /// 这一项下面缩进写的列表行是它的子项：不另起段，按段内列表的编号样式
    /// 接在 `text` 后面（`主要任务：①甲；②乙。`），子项编号占的字符范围记在
    /// [`LocatedBlock::generated_prefixes`] 里，相对 `text` 计，不含本项的序号。
    OrderedListItem {
        number: usize,
        text: String,
        /// 列表前有 `<!-- [文献列表] -->`：条目编号排成 `[1] `，不跟设置里的列表样式走。
        reference_list: bool,
    },
    /// GFM 表格。`aligns` 是分隔行里写明的列对齐，与列一一对应；
    /// 没写冒号的列是 `Auto`，交给智能列宽按内容判定。
    ///
    /// `numbered` 是序号表（表前一行 `<!-- [序号表] -->`）：首列编号与分组行
    /// 的整行合并都由解析器填好（见 `normalize_numbered_table`），渲染端据此
    /// 把整行合并的分组行靠左排。
    ///
    /// `header_rows` 是表头行数（至少 1）：分隔行之前的连续表格行都算表头
    /// （MultiMarkdown 写法），`rows` 的前 `header_rows` 行就是表头，续页整组重复。
    Table {
        rows: Vec<Vec<String>>,
        header_rows: usize,
        aligns: Vec<ColumnAlign>,
        spans: Vec<TableSpan>,
        numbered: bool,
    },
    Marker(MarkdownSection),
    Html(String),
    /// 独占一行的图片引用 `![alt](src)`，`src` 为相对路径（如 `images/xxx.png`）。
    Image {
        alt: String,
        src: String,
    },
    /// 本机渲染的 Mermaid 流程图；图题紧跟结束围栏，源码范围覆盖整块。
    Diagram {
        source: String,
        caption: String,
    },
    /// 居中 / 居右区里的一行（见 [`parse_align_marker`]）：标记行下方直到空行为止，
    /// 每条源码行各成一行，不缩进、不两端对齐，也不再认标题、列表、表格语法。
    Aligned {
        align: LineAlign,
        text: String,
    },
    /// 引用块：连续的 `>` 行，行级识别与 mdx 同用 `crate::document::quote`。研究报告排成
    /// 引文或文框（专栏、案例……）；公文没有这两种版式，按普通段落排（见
    /// [`flatten_quotes`]）。
    Quote {
        /// 文框的首行（`> [!名称] 标题`）；引文是 None。
        boxed: Option<QuoteBox>,
        /// 块内各行：去掉 `>` 之后的非空行，一行一段，与 mdx 一致。
        lines: Vec<QuoteLine>,
    },
    /// 普通代码围栏（```` ```text ```` 之类，Mermaid 除外）。只有研究报告的解析
    /// 认它（见 [`parse_markdown_located_report`]），与 mdx 排成代码块一致；公文
    /// 解析仍把围栏行当正文，行为与从前一样。`text` 是围栏内的原文，不换行内标记。
    Code {
        lang: String,
        text: String,
    },
}

/// 文框的首行 `> [!名称] 标题`。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct QuoteBox {
    /// 方括号里写的名称，写什么印什么：专栏、案例、例子……每种名称各编各的号。
    pub(crate) name: String,
    /// 标题，已剥掉行尾锚点；可以为空。
    pub(crate) title: String,
}

impl QuoteBox {
    /// 纸面上印的标题行，不带编号时的样子："案例　某市做法"；没有标题只印名称。
    pub(crate) fn heading(&self) -> String {
        if self.title.is_empty() {
            self.name.clone()
        } else {
            format!("{}\u{3000}{}", self.name, self.title)
        }
    }
}

/// 引用块里的一行。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct QuoteLine {
    pub(crate) kind: QuoteLineKind,
    /// 去掉 `>` 之后的内容；列表项另去掉 `- ` / `1. ` 前缀。
    pub(crate) text: String,
    /// 这一行在源码里的字节范围（整行，含 `>`）。
    pub(crate) source: std::ops::Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum QuoteLineKind {
    Paragraph,
    /// 引文的出处行：`——` 开头，靠右排。文框里没有这种行。
    Source,
    /// 列表项，编号（⑴ ⑵）按块内连续的列表项现排。
    ListItem,
}

/// 公文没有引文、文框版式：引用块拆成普通的块——文框的名称与标题降为一段加粗文字，
/// 其余每行一段，列表项照常按设置编号。其余块原样保留。
///
/// 公文的导出与预览在拿到块序列时先过这一道（见 [`parse_markdown_with_numbering`]、
/// [`parse_markdown_with_lines_with_numbering`] 与 `preview::render` 的 `OfficialParse`），
/// 下游各版式因此不必认得引用块。研究报告、版本对照要保留引用块，不走这里。
pub(crate) fn flatten_quotes(blocks: Vec<LocatedBlock>) -> Vec<LocatedBlock> {
    let paragraph = |source: std::ops::Range<usize>, text: String| {
        let (text, source_segments, generated_prefixes) = mapped_paragraph(&[ParagraphPart {
            source: source.clone(),
            text,
            join: ParagraphJoin::Soft,
            prefix_chars: 0,
        }]);
        LocatedBlock {
            block: MarkdownBlock::Paragraph(text),
            range: source,
            source_segments,
            generated_prefixes,
            inline_nested_numbers: false,
        }
    };
    let mut out = Vec::with_capacity(blocks.len());
    for located in blocks {
        let MarkdownBlock::Quote { boxed, lines } = &located.block else {
            out.push(located);
            continue;
        };
        if let Some(boxed) = boxed {
            // 标题行的范围：块首到第一条内容行之前（没有内容行就是整块）。
            let end = lines
                .first()
                .map_or(located.range.end, |line| line.source.start)
                .max(located.range.start);
            out.push(paragraph(
                located.range.start..end,
                format!("**{}**", boxed.heading()),
            ));
        }
        let mut number = 0;
        for line in lines {
            if line.kind == QuoteLineKind::ListItem {
                number += 1;
                out.push(LocatedBlock {
                    block: MarkdownBlock::OrderedListItem {
                        number,
                        text: line.text.clone(),
                        reference_list: false,
                    },
                    range: line.source.clone(),
                    source_segments: Vec::new(),
                    generated_prefixes: Vec::new(),
                    inline_nested_numbers: false,
                });
            } else {
                number = 0;
                out.push(paragraph(line.source.clone(), line.text.clone()));
            }
        }
    }
    out
}

/// 居中 / 居右标记指定的整行对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LineAlign {
    Center,
    Right,
}

/// 正文表格中的合并单元格。row/column 指向左上角锚点，跨度均至少为 1；
/// 只有横向或纵向跨度大于 1 的单元格才会出现在表格的 spans 中。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TableSpan {
    pub(crate) row: usize,
    pub(crate) column: usize,
    pub(crate) row_span: usize,
    pub(crate) column_span: usize,
}

impl TableSpan {
    pub(crate) fn covers(self, row: usize, column: usize) -> bool {
        row >= self.row
            && row < self.row + self.row_span
            && column >= self.column
            && column < self.column + self.column_span
    }

    pub(crate) fn is_anchor(self, row: usize, column: usize) -> bool {
        self.row == row && self.column == column
    }
}

/// 返回覆盖指定网格位置的合并单元格；普通 1×1 单元格返回 None。
pub(crate) fn table_span_at(spans: &[TableSpan], row: usize, column: usize) -> Option<TableSpan> {
    spans.iter().copied().find(|span| span.covers(row, column))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MarkdownSection {
    Body,
    Attachment,
}

/// GFM 表格分隔行里写明的列对齐：`---`、`:---`、`:---:`、`---:`。
/// `Auto` 表示没写冒号，由 `table::analyze_table` 按内容判定（短数字列居中、
/// 长文本左对齐）；写了冒号就以冒号为准。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub(crate) enum ColumnAlign {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

impl ColumnAlign {
    /// 分隔行里的一格。
    pub(crate) fn parse(cell: &str) -> Self {
        let cell = cell.trim();
        match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Self::Center,
            (true, false) => Self::Left,
            (false, true) => Self::Right,
            (false, false) => Self::Auto,
        }
    }

    /// 分隔行这一格最少要多宽。GFM 的分隔行判定要求**去掉冒号之后**仍有三条
    /// 短横，写成 `:-:` 的那一格谁都不认，整张表会退化成普通段落。
    pub(crate) fn min_width(self) -> usize {
        match self {
            Self::Auto => 3,
            Self::Left | Self::Right => 4,
            Self::Center => 5,
        }
    }

    /// 按给定列宽写出分隔行的一格。
    pub(crate) fn render(self, width: usize) -> String {
        let width = width.max(self.min_width());
        match self {
            Self::Auto => "-".repeat(width),
            Self::Left => format!(":{}", "-".repeat(width - 1)),
            Self::Center => format!(":{}:", "-".repeat(width - 2)),
            Self::Right => format!("{}:", "-".repeat(width - 1)),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动（按内容判定）",
            Self::Left => "左对齐",
            Self::Center => "居中",
            Self::Right => "右对齐",
        }
    }
}

/// 一个 Markdown 块，外加它在源码中的字节范围。界面预览据此在点击版式时
/// 回跳到对应的 Markdown 原文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocatedBlock {
    pub(crate) block: MarkdownBlock,
    pub(crate) range: std::ops::Range<usize>,
    /// 段落中每一条物理源码行在最终可见文本里占用的字符范围。
    pub(crate) source_segments: Vec<RenderedSourceSegment>,
    /// 段内列表自动编号在可见文本里占用的字符范围（段落里的段内列表，或独立
    /// 列表项里并进来的子项；后者不含独立列表项自己的序号）。编号是程序
    /// 生成的版式，不是正文：视觉 diff 比较与序列化时都要剥掉，由导出器按
    /// 设置重新生成（见 `visual_diff`）。
    pub(crate) generated_prefixes: Vec<std::ops::Range<usize>>,
    /// 段内父子连排的自然段（紧贴正文的列表带缩进子项时并进上一段生成）：
    /// `generated_prefixes` 里同时含父项 `list2` 序号与子项圈号，供字体渲染
    /// 排除括号楷体；`visual_diff` 不把它们当平铺段内列表剥号、拆行。
    pub(crate) inline_nested_numbers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RenderedSourceSegment {
    pub(crate) source: std::ops::Range<usize>,
    pub(crate) chars: std::ops::Range<usize>,
}

#[derive(Debug)]
struct ParagraphPart {
    source: std::ops::Range<usize>,
    text: String,
    join: ParagraphJoin,
    /// 这一段开头由解析器生成的段内列表编号（原文为空串）。拼接成段落
    /// 可见文本后，它占前 `prefix_chars` 个字符，见
    /// [`LocatedBlock::generated_prefixes`]。
    prefix_chars: usize,
}

#[derive(Debug, Clone, Copy)]
enum ParagraphJoin {
    /// Markdown 段内软换行；西文接缝可能需要补一个可见空格。
    Soft,
    /// 解析器生成的连续内容，例如正文后紧跟的圈号列表，不补空格。
    Direct,
}

pub(crate) fn parse_markdown(markdown: &str) -> Vec<MarkdownBlock> {
    parse_markdown_with_numbering(markdown, &NumberingConfig::default())
}

/// 与 [`parse_markdown`] 相同，另按设置生成段内列表的编号样式。
pub(crate) fn parse_markdown_with_numbering(
    markdown: &str,
    numbering: &NumberingConfig,
) -> Vec<MarkdownBlock> {
    flatten_quotes(parse_markdown_located_with_numbering(markdown, numbering))
        .into_iter()
        .map(|located| located.block)
        .collect()
}

/// 与 `parse_markdown` 同一套块序列，另外给出每个块在源码里的 1-based 起始行号。
/// 行号会随 `\GwaTail{行号}` 写进 TeX，编译后由孤行探针原样回传，审校提示因此
/// 能直接点到 Markdown 的哪一段，不必再去猜段落序号。
#[allow(dead_code)] // 默认编号的兼容入口，测试使用。
pub(crate) fn parse_markdown_with_lines(markdown: &str) -> (Vec<MarkdownBlock>, Vec<usize>) {
    parse_markdown_with_lines_with_numbering(markdown, &NumberingConfig::default())
}

/// 与 [`parse_markdown_with_lines`] 相同，另按设置生成段内列表的编号样式。
pub(crate) fn parse_markdown_with_lines_with_numbering(
    markdown: &str,
    numbering: &NumberingConfig,
) -> (Vec<MarkdownBlock>, Vec<usize>) {
    let (blocks, lines, _) = parse_markdown_with_lines_and_prefixes(markdown, numbering);
    (blocks, lines)
}

/// 与 [`parse_markdown_with_lines_with_numbering`] 相同，另给出每个块里段内列表编号
/// 占的可见字符范围（[`LocatedBlock::generated_prefixes`]）：PDF 给编号换西文字面要用。
pub(crate) fn parse_markdown_with_lines_and_prefixes(
    markdown: &str,
    numbering: &NumberingConfig,
) -> ParsedWithPrefixes {
    let located = flatten_quotes(parse_markdown_located_with_numbering(markdown, numbering));
    let starts: Vec<usize> = source_lines(markdown)
        .into_iter()
        .map(|(offset, _)| offset)
        .collect();
    let mut blocks = Vec::with_capacity(located.len());
    let mut lines = Vec::with_capacity(located.len());
    let mut prefixes = Vec::with_capacity(located.len());
    for item in located {
        lines.push(line_of(&starts, item.range.start));
        blocks.push(item.block);
        prefixes.push(item.generated_prefixes);
    }
    (blocks, lines, prefixes)
}

/// 块序列、各块起始行号、各块段内列表编号的可见字符范围。
pub(crate) type ParsedWithPrefixes = (
    Vec<MarkdownBlock>,
    Vec<usize>,
    Vec<Vec<std::ops::Range<usize>>>,
);

/// 字节偏移落在第几行（1-based）：最后一个不超过它的行首。
pub(crate) fn line_of(line_starts: &[usize], offset: usize) -> usize {
    line_starts.partition_point(|start| *start <= offset).max(1)
}

/// 反查：起始行号是 `line` 的那个块，占用源码的哪一段字节。
///
/// 孤行提示带着 `\GwaTail` 里回传的行号，要点击定位就得换回字节范围。这里直接
/// 复用 `parse_markdown_with_lines` 的切块结果，跟导出时的分段口径完全一致，
/// 不会出现"提示说第 5 行、选中的却是隔壁那段"。
pub(crate) fn block_span_for_line(markdown: &str, line: usize) -> Option<std::ops::Range<usize>> {
    let starts: Vec<usize> = source_lines(markdown)
        .into_iter()
        .map(|(offset, _)| offset)
        .collect();
    parse_markdown_located(markdown)
        .into_iter()
        .find(|located| line_of(&starts, located.range.start) == line)
        .map(|located| located.range)
}

/// 用与正文解析完全相同的规则合成段落，同时保留每条源码物理行的可见字符
/// 范围与段内列表生成编号的字符范围。
fn mapped_paragraph(
    parts: &[ParagraphPart],
) -> (
    String,
    Vec<RenderedSourceSegment>,
    Vec<std::ops::Range<usize>>,
) {
    let mut text = String::new();
    let mut raw_ranges = Vec::with_capacity(parts.len());
    // (编号起始字节, 编号结束字节)：编号在拼接后文本里的字节范围。
    let mut prefix_bytes: Vec<std::ops::Range<usize>> = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        // 接缝处自动补出的空格归到后一条源码行，点击该行时其视觉贡献保持连续。
        let start = text.len();
        if index > 0
            && matches!(part.join, ParagraphJoin::Soft)
            && let (Some(prev), Some(next)) = (text.chars().last(), part.text.chars().next())
            && !is_wide_script(prev)
            && !is_wide_script(next)
        {
            text.push(' ');
        }
        if part.prefix_chars > 0 {
            let prefix_len = part
                .text
                .chars()
                .take(part.prefix_chars)
                .map(char::len_utf8)
                .sum::<usize>();
            prefix_bytes.push(text.len()..text.len() + prefix_len);
        }
        text.push_str(&part.text);
        raw_ranges.push((part.source.clone(), start..text.len()));
    }

    let mut boundaries: Vec<usize> = raw_ranges
        .iter()
        .flat_map(|(_, raw)| [raw.start, raw.end])
        .collect();
    boundaries.extend(
        prefix_bytes
            .iter()
            .flat_map(|range| [range.start, range.end]),
    );
    boundaries.sort_unstable();
    boundaries.dedup();
    let visible = super::inline_visible_char_indices(&text, &boundaries);
    let visible_at = |byte: usize| {
        let index = boundaries.partition_point(|boundary| *boundary < byte);
        visible[index]
    };
    let source_segments = raw_ranges
        .into_iter()
        .map(|(source, raw)| RenderedSourceSegment {
            chars: visible_at(raw.start)..visible_at(raw.end),
            source,
        })
        .collect();
    let generated_prefixes = prefix_bytes
        .into_iter()
        .map(|range| visible_at(range.start)..visible_at(range.end))
        .collect();
    (text, source_segments, generated_prefixes)
}

/// 宽体字：中日韩文字、假名、谚文与全角标点。这些字之间换行不需要空格。
fn is_wide_script(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x11FF        // 谚文字母
        | 0x2E80..=0x303F      // 部首扩展、康熙部首、中日韩符号与标点
        | 0x3040..=0x33FF      // 假名、注音、谚文兼容、中日韩字母与月份符号
        | 0x3400..=0x4DBF      // 中日韩扩展 A
        | 0x4E00..=0x9FFF      // 中日韩基本区
        | 0xA000..=0xA4CF      // 彝文
        | 0xAC00..=0xD7FF      // 谚文音节
        | 0xF900..=0xFAFF      // 兼容表意文字
        | 0xFE10..=0xFE4F      // 竖排标点、中日韩兼容形式
        | 0xFF00..=0xFF60      // 全角形式
        | 0xFFE0..=0xFFE6      // 全角符号
        | 0x20000..=0x3FFFF    // 中日韩扩展 B 及以后
    )
}

/// 逐行切分并记录每行的起始字节；行内容与 `str::lines` 一致（去掉行尾 \r\n）。
pub(crate) fn source_lines(markdown: &str) -> Vec<(usize, &str)> {
    let mut lines = Vec::new();
    let mut offset = 0usize;
    for piece in markdown.split_inclusive('\n') {
        let line = piece.strip_suffix('\n').unwrap_or(piece);
        let line = line.strip_suffix('\r').unwrap_or(line);
        lines.push((offset, line));
        offset += piece.len();
    }
    lines
}

/// 与 `parse_markdown` 同一套规则，另外记录每个块占用的源码字节范围：
/// 段落是合并的那几行，表格是表头到最后一行数据，其余就是它自己那一行。
pub(crate) fn parse_markdown_located(markdown: &str) -> Vec<LocatedBlock> {
    parse_markdown_located_with_numbering(markdown, &NumberingConfig::default())
}

/// 与 [`parse_markdown_located`] 相同，另按设置生成段内列表的编号样式。
pub(crate) fn parse_markdown_located_with_numbering(
    markdown: &str,
    numbering: &NumberingConfig,
) -> Vec<LocatedBlock> {
    parse_located(markdown, numbering, false)
}

/// 研究报告的源码切块：与 [`parse_markdown_located_with_numbering`] 相同，另认
/// 普通代码围栏（[`MarkdownBlock::Code`]）。研究报告这边凡是要看块结构的地方
/// （锚点、大纲、序号表回写）都走它，围栏里写的 `## 标题`、`{#id}` 才不会被当真。
pub(crate) fn parse_markdown_located_report(
    markdown: &str,
    numbering: &NumberingConfig,
) -> Vec<LocatedBlock> {
    parse_located(markdown, numbering, true)
}

/// 代码围栏的首行：```` ``` ```` 起头、不是 Mermaid，返回语言名（可为空）。
/// 结束行与 mdx 同一判定：整行只有 ```` ``` ````（见 [`crate::mermaid::is_close`]）。
fn code_fence_open(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("```")?;
    let lang = rest
        .trim_start_matches('`')
        .split_whitespace()
        .next()
        .unwrap_or("");
    (!crate::mermaid::is_open(line)).then_some(lang)
}

/// 源码里的一行：`len` 始终是原文的字节数。
struct SourceLine<'a> {
    start: usize,
    len: usize,
    text: Cow<'a, str>,
}

fn prepared_lines(markdown: &str) -> Vec<SourceLine<'_>> {
    source_lines(markdown)
        .into_iter()
        .map(|(start, raw)| SourceLine {
            start,
            len: raw.len(),
            text: Cow::Borrowed(raw),
        })
        .collect()
}

fn parse_located(
    markdown: &str,
    numbering: &NumberingConfig,
    code_fences: bool,
) -> Vec<LocatedBlock> {
    let mut blocks: Vec<LocatedBlock> = Vec::new();
    let mut paragraph: Vec<ParagraphPart> = Vec::new();
    let mut paragraph_range = 0..0;
    let mut paragraph_inline_nested = false;
    let mut in_html_block = false;
    // 最近一个序号表标记所在的行号。留给紧邻的表格用，中间隔了非空行就作废
    // （判定在表格分支里按行区间做，这里不需要另行清理）。
    let mut numbered_table_line: Option<usize> = None;
    // 刚读到文献列表标记、还在等紧随其后的第一组列表。中间只许隔空行；
    // 遇到别的非空内容就作废。
    let mut reference_list_pending = false;
    let flush = |paragraph: &mut Vec<ParagraphPart>,
                 range: &mut std::ops::Range<usize>,
                 blocks: &mut Vec<LocatedBlock>,
                 inline_nested: &mut bool| {
        if !paragraph.is_empty() {
            let (text, source_segments, generated_prefixes) = mapped_paragraph(paragraph);
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Paragraph(text),
                range: range.clone(),
                source_segments,
                generated_prefixes,
                inline_nested_numbers: std::mem::take(inline_nested),
            });
            paragraph.clear();
        }
    };

    let lines = prepared_lines(markdown);
    let mut index = 0usize;
    while index < lines.len() {
        let start = lines[index].start;
        let line = lines[index].text.trim();
        let span = start..start + lines[index].len;
        if in_html_block {
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Html(line.to_string()),
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
            if line.starts_with("</div") {
                in_html_block = false;
            }
            index += 1;
            continue;
        }
        if !line.is_empty() && !parse_reference_list_marker(line) && parse_list_item(line).is_none()
        {
            reference_list_pending = false;
        }
        if line.is_empty() {
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
        } else if code_fences
            && let Some(lang) = code_fence_open(line)
            // 与 Mermaid 一样，没写结束围栏（正在输入）时不认，免得吞掉后文。
            && let Some(close) = lines[index + 1..]
                .iter()
                .position(|next| crate::mermaid::is_close(&next.text))
        {
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            let close = index + 1 + close;
            // 取原文：研究报告的行已换过 `{@id}` 之类的行内标记，代码里要原样。
            let text = lines[index + 1..close]
                .iter()
                .map(|line| &markdown[line.start..line.start + line.len])
                .collect::<Vec<_>>()
                .join("\n");
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Code {
                    lang: lang.to_string(),
                    text,
                },
                range: start..lines[close].start + lines[close].len,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
            index = close + 1;
            continue;
        } else if crate::mermaid::is_open(line)
            // 还没写结束围栏（正在输入）时不认成图：否则后文整段被吞进图里、
            // 从预览上消失。按普通段落显示，导出时由 `mermaid::materialize` 报行号。
            && lines[index + 1..]
                .iter()
                .any(|next| crate::mermaid::is_close(&next.text))
        {
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            index += 1;
            let mut source = Vec::new();
            while !crate::mermaid::is_close(&lines[index].text) {
                source.push(lines[index].text.as_ref());
                index += 1;
            }
            let mut end = lines[index].start + lines[index].len;
            index += 1;
            let mut caption = String::new();
            if let Some(next) = lines.get(index)
                && let Some((text, _)) = crate::mermaid::caption(next.text.as_ref())
            {
                caption = text.to_string();
                end = next.start + next.len;
                index += 1;
            }
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Diagram {
                    source: source.join("\n"),
                    caption,
                },
                range: start..end,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
            continue;
        } else if let Some(mut align) = parse_align_marker(line) {
            // 居中 / 居右区：标记行本身按 Html 跳过，不落纸面；其下每条非空行
            // 原样成一行，遇到空行结束，恢复正常排版。区内再写一个对齐标记
            // 就从那一行起换成新的对齐方式。
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Html(line.to_string()),
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
            index += 1;
            while index < lines.len() {
                let text = lines[index].text.trim();
                if text.is_empty() {
                    break;
                }
                let span = lines[index].start..lines[index].start + lines[index].len;
                let block = match parse_align_marker(text) {
                    Some(next) => {
                        align = next;
                        MarkdownBlock::Html(text.to_string())
                    }
                    None => MarkdownBlock::Aligned {
                        align,
                        text: text.to_string(),
                    },
                };
                blocks.push(LocatedBlock {
                    block,
                    range: span,
                    source_segments: Vec::new(),
                    generated_prefixes: Vec::new(),
                    inline_nested_numbers: false,
                });
                index += 1;
            }
            continue;
        } else if parse_subtitle_marker(line) {
            // 副标题文字必须紧贴在标记的下一行（中间不空行），且只取这一行。
            // 漏写文字时下一行若是正文第一段，绝不会把正文吞成副标题。
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            let cursor = index + 1;
            let content = lines.get(cursor).map(|l| l.text.trim()).unwrap_or("");
            if cursor < lines.len() && is_subtitle_text_line(content) {
                let end = lines[cursor].start + lines[cursor].len;
                blocks.push(LocatedBlock {
                    block: MarkdownBlock::Subtitle(normalize_subtitle_line(content)),
                    range: span.start..end,
                    source_segments: Vec::new(),
                    generated_prefixes: Vec::new(),
                    inline_nested_numbers: false,
                });
                index = cursor + 1;
            } else {
                // 悬空标记不吞后面的结构行，本身按普通注释行处理；validator 给提示。
                blocks.push(LocatedBlock {
                    block: MarkdownBlock::Html(line.to_string()),
                    range: span,
                    source_segments: Vec::new(),
                    generated_prefixes: Vec::new(),
                    inline_nested_numbers: false,
                });
                index += 1;
            }
            continue;
        } else if crate::document::quote::strip_marker(line).is_some() {
            // 引用块：连续的 `>` 行，遇到不带 `>` 的行（含空行）结束。认法与
            // mdx 同用 `crate::document::quote`：块内一行一段，列表项、出处行各自认出来，
            // 文框首行的行尾锚点剥掉（锚点由研究报告预览回原文去取）。
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            let first = index;
            let mut end = span.end;
            let mut boxed = None;
            let mut quote_lines = Vec::new();
            while index < lines.len() {
                let text = lines[index].text.trim();
                let Some(inner) = crate::document::quote::strip_marker(text) else {
                    break;
                };
                let span = lines[index].start..lines[index].start + lines[index].len;
                end = span.end;
                index += 1;
                if index - 1 == first
                    && let Some((name, title)) =
                        crate::document::quote::strip_marker(super::crossref::split_label(text).0)
                            .and_then(crate::document::quote::box_head)
                {
                    boxed = Some(QuoteBox {
                        name: name.to_string(),
                        title: title.to_string(),
                    });
                    continue;
                }
                if inner.is_empty() {
                    continue;
                }
                let (kind, text) = match parse_list_item(inner) {
                    Some((_, item)) => (QuoteLineKind::ListItem, item),
                    None if boxed.is_none() && crate::document::quote::is_source(inner) => {
                        (QuoteLineKind::Source, inner)
                    }
                    None => (QuoteLineKind::Paragraph, inner),
                };
                quote_lines.push(QuoteLine {
                    kind,
                    text: text.to_string(),
                    source: span,
                });
            }
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Quote {
                    boxed,
                    lines: quote_lines,
                },
                range: start..end,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
            continue;
        } else if let Some(section) = parse_section_marker(line) {
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Marker(section),
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
        } else if let Some((level, text)) = parse_heading(line) {
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            let block = if level == 1 {
                MarkdownBlock::Title(text.to_string())
            } else {
                MarkdownBlock::Heading(level, clean_heading_number(text))
            };
            blocks.push(LocatedBlock {
                block,
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
        } else if let Some((alt, src)) = parse_image(line) {
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Image { alt, src },
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
        } else if line.starts_with("<div") {
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Html(line.to_string()),
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
            in_html_block = true;
        } else if parse_numbered_table_marker(line) {
            // 序号表的标记行：记下行号留给紧邻的表格，本身照旧按 Html 处理——
            // 各版式对 Html 都是跳过，纸面上不会多出一行字。
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            numbered_table_line = Some(index);
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Html(line.to_string()),
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
        } else if parse_reference_list_marker(line) {
            // 文献列表的标记行：只对紧随其后的第一组列表生效；本身按 Html
            // 处理，各版式都跳过，纸面上不会多出一行字。
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            reference_list_pending = true;
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Html(line.to_string()),
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
        } else if line.starts_with("<!--") && line.ends_with("-->") {
            // 不是公文那两种区段标记的 HTML 注释：研究报告的「摘要」「版本变更
            // 记录」「参考文献」都长这样。注释是写给解析器看的，一律不落到纸上，
            // 所以归到 Html——各版式和导出器对 Html 的处理正是"跳过"。当成段落
            // 排的话，`<!-- [版本变更记录] -->` 这一串会原样印在版心里。
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Html(line.to_string()),
                range: span,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
        } else if let Some(header_rows) = is_table_row(line)
            .then(|| table_header_rows(lines[index..].iter().map(|line| line.text.trim())))
            .flatten()
        {
            flush(
                &mut paragraph,
                &mut paragraph_range,
                &mut blocks,
                &mut paragraph_inline_nested,
            );
            let header_line = index;
            let separator = index + header_rows;
            let mut source_rows = lines[index..separator]
                .iter()
                .map(|line| line.text.trim().to_string())
                .collect::<Vec<_>>();
            // 分隔行不进正文，但它的冒号决定各列对齐。
            let mut aligns = parse_table_row(lines[separator].text.trim())
                .iter()
                .map(|cell| ColumnAlign::parse(cell))
                .collect::<Vec<_>>();
            let mut end = lines[separator].start + lines[separator].len;
            index = separator + 1;
            while index < lines.len() && is_table_row(lines[index].text.trim()) {
                source_rows.push(lines[index].text.trim().to_string());
                end = lines[index].start + lines[index].len;
                index += 1;
            }
            let column_count = aligns.len();
            let (mut rows, mut spans) = parse_table_cells(&source_rows, column_count, header_rows);
            aligns.resize(column_count, ColumnAlign::Auto);
            // 标记行与表格之间只允许空行；中间插了别的非空行就不再算序号表。
            let numbered = numbered_table_line.take().is_some_and(|marker| {
                (marker + 1..header_line).all(|between| lines[between].text.trim().is_empty())
            });
            if numbered {
                normalize_numbered_table(&mut rows, &mut spans, header_rows, numbering);
            }
            blocks.push(LocatedBlock {
                block: MarkdownBlock::Table {
                    rows,
                    header_rows,
                    aligns,
                    spans,
                    numbered,
                },
                range: start..end,
                source_segments: Vec::new(),
                generated_prefixes: Vec::new(),
                inline_nested_numbers: false,
            });
            continue;
        } else if let Some((start_number, _)) = parse_list_item(line) {
            // 连续的列表行作为一组处理：既要统一末尾标点，也要只认首项的起始
            // 序号，后续源码可以像常见 Markdown 写法一样全部写 `1.`。
            // `- ` 与 `1. ` 归在同一组，混着写也只编一串号。
            let reference_list = std::mem::take(&mut reference_list_pending);
            // 文献列表从 [1] 起连续编号，不受源码首个数字影响。
            let start_number = if reference_list {
                1
            } else {
                start_number.unwrap_or(1)
            };
            let mut group_end = span.end;
            // (源码范围, 缩进列数, 显式序号, 内容)
            let mut items = Vec::new();
            while index < lines.len() {
                let item = &lines[index];
                let Some((number, text)) = parse_list_item(item.text.trim()) else {
                    break;
                };
                items.push((
                    item.start..item.start + item.len,
                    indent_columns(&item.text),
                    number,
                    text.to_string(),
                ));
                group_end = item.start + item.len;
                index += 1;
            }
            if !paragraph.is_empty() {
                // 正文之后没有空行：源码仍逐项换行，成文时接回同一自然段。
                // 没有缩进子项的是纯段内列表，整组拉平用圈号（①②③）；
                // 写了缩进子项的保留父子：父项排 `1. ` 序号字样，子项从 ① 起接在
                // 父项文字后面，整段仍是一行自然段（不分段、不另起列表）。
                let nested = nest_list_items(
                    items
                        .into_iter()
                        .map(|(source, indent, number, text)| (indent, (source, number, text)))
                        .collect(),
                );
                let has_children = nested.iter().any(|item| !item.children.is_empty());
                if !has_children {
                    for (offset, item) in nested.into_iter().enumerate() {
                        let (source, _, text) = item.head;
                        let number = render_list_number(numbering.list1, start_number + offset);
                        paragraph.push(ParagraphPart {
                            prefix_chars: number.chars().count(),
                            source,
                            text: format!("{number}{text}"),
                            join: ParagraphJoin::Direct,
                        });
                    }
                } else {
                    for (parent_offset, item) in nested.iter().enumerate() {
                        let parent_label =
                            render_list_number(numbering.list2, start_number + parent_offset);
                        paragraph.push(ParagraphPart {
                            source: item.head.0.clone(),
                            text: format!("{parent_label}{}", item.head.2),
                            join: ParagraphJoin::Direct,
                            // 标签是版式编号而非正文括号：计入 generated_prefixes，
                            // 让预览与 PDF 用正文字面字号排（不缩成四号楷体）。
                            prefix_chars: parent_label.chars().count(),
                        });
                        for (child_offset, child) in item.children.iter().enumerate() {
                            let label = render_list_number(numbering.list1, child_offset + 1);
                            paragraph.push(ParagraphPart {
                                source: child.0.clone(),
                                text: format!("{label}{}", child.2),
                                join: ParagraphJoin::Direct,
                                prefix_chars: label.chars().count(),
                            });
                        }
                    }
                    paragraph_inline_nested = true;
                }
                paragraph_range.end = group_end;
            } else {
                // 独立列表：每项单独成段。缩进写在某一项下面的列表行是它的子项，
                // 不另起段，按段内列表的编号接在父项后面（见 `nest_list_items`）。
                let nested = nest_list_items(
                    items
                        .into_iter()
                        .map(|(source, indent, number, text)| (indent, (source, number, text)))
                        .collect(),
                );
                let texts = nested
                    .iter()
                    .map(|item| NestedItem {
                        head: item.head.2.clone(),
                        children: item.children.iter().map(|child| child.2.clone()).collect(),
                    })
                    .collect::<Vec<_>>();
                for (offset, (item, texts)) in nested.into_iter().zip(texts).enumerate() {
                    let number = start_number + offset;
                    let head_source = item.head.0;
                    if item.children.is_empty() {
                        blocks.push(LocatedBlock {
                            block: MarkdownBlock::OrderedListItem {
                                number,
                                text: texts.head,
                                reference_list,
                            },
                            range: head_source,
                            source_segments: Vec::new(),
                            generated_prefixes: Vec::new(),
                            inline_nested_numbers: false,
                        });
                        continue;
                    }
                    // 子项从组首子项写的序号起编，与段内列表一样只认首项。
                    let child_start = item.children[0].1.unwrap_or(1);
                    let range_end = item.children.last().map_or(head_source.end, |c| c.0.end);
                    let mut parts = vec![ParagraphPart {
                        source: head_source.clone(),
                        text: texts.head,
                        join: ParagraphJoin::Soft,
                        prefix_chars: 0,
                    }];
                    for (child_offset, (child, text)) in
                        item.children.into_iter().zip(texts.children).enumerate()
                    {
                        let label = render_list_number(numbering.list1, child_start + child_offset);
                        parts.push(ParagraphPart {
                            prefix_chars: label.chars().count(),
                            source: child.0,
                            text: format!("{label}{text}"),
                            join: ParagraphJoin::Direct,
                        });
                    }
                    let (text, _, generated_prefixes) = mapped_paragraph(&parts);
                    blocks.push(LocatedBlock {
                        block: MarkdownBlock::OrderedListItem {
                            number,
                            text,
                            reference_list,
                        },
                        range: head_source.start..range_end,
                        source_segments: Vec::new(),
                        generated_prefixes,
                        inline_nested_numbers: false,
                    });
                }
            }
            continue;
        } else {
            if paragraph.is_empty() {
                paragraph_range = span.clone();
            }
            paragraph_range.end = span.end;
            paragraph.push(ParagraphPart {
                source: span,
                text: line.to_string(),
                join: ParagraphJoin::Soft,
                prefix_chars: 0,
            });
        }
        index += 1;
    }
    flush(
        &mut paragraph,
        &mut paragraph_range,
        &mut blocks,
        &mut paragraph_inline_nested,
    );
    bind_main_subtitle(normalize_legacy_attachments(blocks))
}

/// 独立列表项排成 `序号 + text` 之后，所有编号占的可见字符范围：开头本项的
/// 序号（`prefix_chars` 个字符），加上 `text` 里并进来的子项编号（`generated`，
/// 相对 `text` 计，见 [`LocatedBlock::generated_prefixes`]）往后挪过序号的长度。
pub(crate) fn list_item_number_ranges(
    prefix_chars: usize,
    generated: &[std::ops::Range<usize>],
) -> Vec<std::ops::Range<usize>> {
    std::iter::once(0..prefix_chars)
        .chain(
            generated
                .iter()
                .map(|range| range.start + prefix_chars..range.end + prefix_chars),
        )
        .collect()
}

/// 子项比所在列表组的首项至少多缩进的列数。
const LIST_CHILD_INDENT: usize = 2;

/// 行首缩进的列数：空格记一列，制表符记四列。
pub(crate) fn indent_columns(raw: &str) -> usize {
    raw.chars()
        .take_while(|ch| matches!(ch, ' ' | '\t'))
        .map(|ch| if ch == '\t' { 4 } else { 1 })
        .sum()
}

/// 独立列表的一项：父项本身与紧跟在它下面、缩进更深的子项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NestedItem<T> {
    pub(crate) head: T,
    pub(crate) children: Vec<T>,
}

/// 按缩进把一组连续的列表行分成父项与子项。
///
/// 只分两级：以组内首项的缩进为基准，缩进比它多 [`LIST_CHILD_INDENT`] 列及以上、
/// 且前面已经有父项的行，归到最近的父项下当子项；子项里再缩进也不再往下分。
/// 其余的行都是父项。输入是 `(缩进列数, 内容)`。
pub(crate) fn nest_list_items<T>(items: Vec<(usize, T)>) -> Vec<NestedItem<T>> {
    let base = items.first().map_or(0, |(indent, _)| *indent);
    let mut nested: Vec<NestedItem<T>> = Vec::new();
    for (indent, item) in items {
        match nested.last_mut() {
            Some(parent) if indent >= base + LIST_CHILD_INDENT => parent.children.push(item),
            _ => nested.push(NestedItem {
                head: item,
                children: Vec::new(),
            }),
        }
    }
    nested
}

/// 一个列表项去掉原末尾标点后的正文。
///
/// 判断“项内是否有句号”之前先剥掉原末尾标点：只是末尾原本写了 `。` 的项
/// 不算“项内句号”，否则段内列表的中间项永远改不成 `；`。
fn list_item_body(item: &str) -> &str {
    item.trim_end().trim_end_matches(terminal_punctuation)
}

/// 列表项正文中间是否已经有句号（代码、公式、公文引用等保护区里的不算）。
fn item_has_inner_period(item: &str) -> bool {
    let body = list_item_body(item);
    if !body.contains('。') {
        return false;
    }
    let ranges = crate::punctuation::protected_ranges(body);
    let mut cursor = 0usize;
    for range in ranges {
        if range.start >= cursor && body[cursor..range.start].contains('。') {
            return true;
        }
        cursor = cursor.max(range.end);
    }
    body[cursor..].contains('。')
}

/// 列表项末尾是否已有标点：先剥右引号、右括号，看最后一个可见标点。
fn has_list_terminal_punctuation(item: &str) -> bool {
    item.trim_end()
        .trim_end_matches(['”', '’', '」', '』', '）', ')', '】', '》'])
        .ends_with(terminal_punctuation)
}

/// 带子列表的父项末尾标点：已有标点原样保留，末尾没有标点则补 `：` 引出子列表。
/// 花脸稿只看删除之外的新版文字有无标点，与 [`normalize_list_item_to`] 同一口径。
fn normalize_parent_list_item(item: &str) -> String {
    let trimmed = item.trim_end();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains(super::is_redline_sentinel) {
        let visible: String = super::redline_chunks(trimmed)
            .into_iter()
            .filter(|chunk| chunk.kind != super::RedlineKind::Deleted)
            .map(|chunk| chunk.text)
            .collect();
        if visible.trim().is_empty() || has_list_terminal_punctuation(visible.trim_end()) {
            return trimmed.to_string();
        }
        return format!("{trimmed}：");
    }
    if has_list_terminal_punctuation(trimmed) {
        trimmed.to_string()
    } else {
        format!("{trimmed}：")
    }
}

/// 把一个列表项的末尾统一为 `punctuation`，正文与项内标点不动。
/// 保留问号/叹号/省略号/破折号结尾、空项与花脸稿删除线规则。
fn normalize_list_item_to(item: &str, punctuation: char) -> String {
    let trimmed = item.trim_end();
    if trimmed.is_empty() {
        return String::new();
    }
    if keeps_list_terminal(trimmed) {
        return trimmed.to_string();
    }
    if trimmed.contains(super::is_redline_sentinel) {
        // 花脸稿：项尾可能是一段删除（被删的下一项折进来）。标点看删除之外
        // 的新版文字——它已有句末标点就原样保留，否则在最后补一个；不能把
        // 标点补在删除线后面，那会凭空多出一个句号。
        let visible: String = super::redline_chunks(trimmed)
            .into_iter()
            .filter(|chunk| chunk.kind != super::RedlineKind::Deleted)
            .map(|chunk| chunk.text)
            .collect();
        if visible.trim_end().ends_with(terminal_punctuation) {
            return trimmed.to_string();
        }
    }
    format!("{}{punctuation}", list_item_body(trimmed))
}

/// 段内列表的末尾标点：
/// - 默认中间项 `；`、末项 `。`；
/// - 组内任意一项正文中间含 `。` 时，整组每一项都用 `。`（分号不能优先于句号）。
fn normalize_inline_list_items(items: &[String]) -> Vec<String> {
    let all_period = items.iter().any(|item| item_has_inner_period(item));
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let punctuation = if all_period || index + 1 == items.len() {
                '。'
            } else {
                '；'
            };
            normalize_list_item_to(item, punctuation)
        })
        .collect()
}

/// 独立列表的末尾标点：每一项都以 `。` 收尾（中间项也不再用分号）。
fn normalize_standalone_list_items(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|item| normalize_list_item_to(item, '。'))
        .collect()
}

/// 一组列表（含可选子列表）的末尾标点。
///
/// - 多级列表（组内至少一项带子列表）的一级项：
///   - 带子列表的父项已有标点原样保留，末尾没有标点则补 `：` 引出子列表；
///   - 没有子列表的一级项一律以 `。` 收尾（段内、独立相同）；
///   - 子列表按段内列表规则：默认中间 `；`、末项 `。`，任一子项正文中间含
///     `。` 时整组子项都用 `。`。
/// - 纯列表（没有子列表）按该组是独立列表还是段内列表处理：
///   独立列表每项 `。`；段内列表默认中间 `；`、末项 `。`，组内任一项正文
///   中间含 `。` 时整组都用 `。`。
pub(crate) fn normalize_nested_item_punctuation(
    items: &[NestedItem<String>],
    inline: bool,
) -> Vec<NestedItem<String>> {
    let has_children = items.iter().any(|item| !item.children.is_empty());
    let simple_indices = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.children.is_empty())
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let mut simple_targets: Vec<Option<String>> = vec![None; items.len()];
    if has_children {
        for &index in &simple_indices {
            simple_targets[index] = Some(normalize_list_item_to(&items[index].head, '。'));
        }
    } else if inline {
        let all_period = simple_indices
            .iter()
            .any(|&index| item_has_inner_period(&items[index].head));
        let last = simple_indices.last().copied();
        for &index in &simple_indices {
            let punctuation = if all_period || Some(index) == last {
                '。'
            } else {
                '；'
            };
            simple_targets[index] = Some(normalize_list_item_to(&items[index].head, punctuation));
        }
    } else {
        let standalone = simple_indices
            .iter()
            .map(|&index| items[index].head.clone())
            .collect::<Vec<_>>();
        for (&index, text) in simple_indices
            .iter()
            .zip(normalize_standalone_list_items(&standalone))
        {
            simple_targets[index] = Some(text);
        }
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            if item.children.is_empty() {
                NestedItem {
                    head: simple_targets[index]
                        .take()
                        .unwrap_or_else(|| item.head.clone()),
                    children: Vec::new(),
                }
            } else {
                NestedItem {
                    head: normalize_parent_list_item(&item.head),
                    children: normalize_inline_list_items(&item.children),
                }
            }
        })
        .collect()
}

/// 任意缩进的有序列表行：返回 `(缩进字节数, 序号, 内容)`。
///
/// 与 [`parse_ordered_item`] 同一个写法，只是不限行首空白：独立列表的子项
/// 可以缩进四格甚至更多，源码层面的续写、重排与标点规范都要认得它。
pub(crate) fn parse_indented_ordered_item(line: &str) -> Option<(usize, usize, &str)> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (number, text) = parse_ordered_item(&line[indent..])?;
    Some((indent, number, text))
}

/// 一组列表行是否紧贴在一段正文后面（中间没有空行）：那样的列表并进上一段；
/// 其中没有缩进子项的成为不分父子的段内列表，有缩进子项的保留父子连排。
/// `previous` 是组首项的上一行；判定口径与
/// `parse_located` 一致——标题、表格、图片、HTML 注释、引用块之后都不算正文。
fn list_follows_paragraph(previous: Option<&str>) -> bool {
    let Some(previous) = previous.map(str::trim) else {
        return false;
    };
    !previous.is_empty()
        && !previous.starts_with(['#', '|', '<', '>', '!', '$', '`', '~'])
        && parse_list_item(previous).is_none()
}

fn terminal_punctuation(ch: char) -> bool {
    matches!(
        ch,
        ',' | '，'
            | ';'
            | '；'
            | '.'
            | '．'
            | '。'
            | '｡'
            | '!'
            | '！'
            | '?'
            | '？'
            | '、'
            | '､'
            | ':'
            | '：'
            | '…'
            | '—'
    )
}

/// 一组列表只允许两种标点风格：任一非末项以分号收尾时，中间统一分号、
/// 末项句号；否则所有项统一句号。只观察末尾标点串，不会把正文内部的分号
/// 当成风格信号。
/// 列表项末尾已经是问号、叹号、省略号或破折号时保持原样。
///
/// 这几类是「句子的语气/引用/停顿」本身，不是列表体例；统一成句号或分号会把意思改掉。
/// 右引号、右括号、右书名号先剥掉再看最后一个可见标点，避免「他说『……』」被误判。
fn keeps_list_terminal(item: &str) -> bool {
    let trimmed = item
        .trim_end()
        .trim_end_matches(['”', '’', '」', '』', '）', ')', '】', '》']);
    trimmed.ends_with(['？', '！', '…', '—'])
}

pub(crate) fn circled_number(number: usize) -> String {
    crate::circled_number::label(number)
}

/// 源码里一组连续的有序列表行（任意缩进）：每行的行号、缩进字节数与序号。
struct SourceOrderedLine {
    line: usize,
    indent: usize,
    number: usize,
}

/// 按行切开的源码里，每组连续有序列表行，连同这一组是否紧贴在正文后面
/// （紧贴正文且无缩进子项时不分父子，见 [`list_follows_paragraph`]）。
fn source_ordered_groups<'a>(lines: &[&'a str]) -> Vec<(bool, Vec<SourceOrderedLine>)> {
    let strip = |line: &'a str| line.strip_suffix('\r').unwrap_or(line);
    let mut groups = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let first = index;
        let mut group = Vec::new();
        while index < lines.len() {
            let line = strip(lines[index]);
            let Some((indent, number, _content)) = parse_indented_ordered_item(line.trim_end())
            else {
                break;
            };
            group.push(SourceOrderedLine {
                line: index,
                indent,
                number,
            });
            index += 1;
        }
        if group.is_empty() {
            index += 1;
            continue;
        }
        let previous = first.checked_sub(1).map(|line| strip(lines[line]));
        groups.push((list_follows_paragraph(previous), group));
    }
    groups
}

/// 一组列表行按缩进分出父子（见 [`nest_list_items`]），返回每个父项的行
/// 与它的子项行在组里的下标。
fn nested_line_indices(lines: &[&str], group: &[SourceOrderedLine]) -> Vec<NestedItem<usize>> {
    nest_list_items(
        group
            .iter()
            .enumerate()
            .map(|(position, item)| {
                let raw = lines[item.line]
                    .strip_suffix('\r')
                    .unwrap_or(lines[item.line]);
                (indent_columns(raw), position)
            })
            .collect(),
    )
}

/// 任意缩进的列表项（有序或无序 `- ` / `* `）：返回 `(缩进字节数, 内容)`。
fn parse_indented_list_item(line: &str) -> Option<(usize, &str)> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (_, text) = parse_list_item(&line[indent..])?;
    Some((indent, text))
}

/// 源码里一组连续的列表行（有序、无序都算，任意缩进）。
struct SourceListLine<'a> {
    line: usize,
    content: &'a str,
    content_start: usize,
}

/// 按行切开的源码里，每组连续列表行，连同这一组是否紧贴在正文后面。
/// 代码围栏里的行一律跳过，避免把示例代码里的 `1. ` 当成真实列表。
fn source_list_groups<'a>(lines: &[&'a str]) -> Vec<(bool, Vec<SourceListLine<'a>>)> {
    let strip = |line: &'a str| line.strip_suffix('\r').unwrap_or(line);
    let mut tracker = crate::markdown_syntax::FenceTracker::new();
    let fenced = lines
        .iter()
        .map(|line| tracker.feed(line))
        .collect::<Vec<bool>>();
    let mut groups = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        if fenced[index] {
            index += 1;
            continue;
        }
        let first = index;
        let mut group = Vec::new();
        while index < lines.len() && !fenced[index] {
            let line = strip(lines[index]);
            let Some((_indent, content)) = parse_indented_list_item(line.trim_end()) else {
                break;
            };
            group.push(SourceListLine {
                line: index,
                content,
                content_start: line.trim_end().len() - content.len(),
            });
            index += 1;
        }
        if group.is_empty() {
            index += 1;
            continue;
        }
        let previous = first.checked_sub(1).map(|line| strip(lines[line]));
        groups.push((list_follows_paragraph(previous), group));
    }
    groups
}

/// 一组列表行按缩进分出父子，返回父项下标与子项下标。
fn nested_list_line_indices(lines: &[&str], group: &[SourceListLine]) -> Vec<NestedItem<usize>> {
    nest_list_items(
        group
            .iter()
            .enumerate()
            .map(|(position, item)| {
                let raw = lines[item.line]
                    .strip_suffix('\r')
                    .unwrap_or(lines[item.line]);
                (indent_columns(raw), position)
            })
            .collect(),
    )
}

/// 把 Markdown 源码中的每组连续列表（有序、无序、含子项）就地规范末尾标点。
///
/// 只重写列表项正文，保留用户写下的序号、缩进、空行与换行结尾：
/// - 独立列表：每项都以 `。` 收尾；
/// - 段内列表：默认中间 `；`、末项 `。`；任一项正文中间含 `。` 时整组用 `。`；
/// - 多级列表的一级项：带子列表的父项已有标点原样保留、无标点补 `：`，没有
///   子列表的一级项一律 `。`；子列表按段内列表规则。
pub(crate) fn normalize_ordered_list_punctuation(markdown: &str) -> String {
    let lines = markdown.split('\n').collect::<Vec<_>>();
    let mut output = lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    for (inline, group) in source_list_groups(&lines) {
        let contents = group
            .iter()
            .map(|item| item.content.to_string())
            .collect::<Vec<_>>();
        let nested = nested_list_line_indices(&lines, &group);
        let texts = nested
            .iter()
            .map(|item| NestedItem {
                head: contents[item.head].clone(),
                children: item.children.iter().map(|&c| contents[c].clone()).collect(),
            })
            .collect::<Vec<_>>();
        let normalized_items = normalize_nested_item_punctuation(&texts, inline);
        let mut normalized = vec![String::new(); contents.len()];
        for (item, texts) in nested.iter().zip(normalized_items) {
            normalized[item.head] = texts.head;
            for (&child, text) in item.children.iter().zip(texts.children) {
                normalized[child] = text;
            }
        }
        for (item, text) in group.iter().zip(normalized) {
            let raw = lines[item.line];
            let crlf = raw.ends_with('\r');
            let raw = raw.strip_suffix('\r').unwrap_or(raw);
            output[item.line] = format!(
                "{}{text}{}",
                &raw[..item.content_start],
                if crlf { "\r" } else { "" }
            );
        }
    }
    output.join("\n")
}

/// 把每个连续有序列表组里的序号重排成连续自然数。
///
/// 组首的序号原样保留——源码里第一项写几，整组就从几开始编，
/// 见 `first_source_number_controls_automatic_numbering`。缩进、`. ` 分隔符与
/// 内容也原样保留，只重写数字那几个字符。有缩进子项的列表（含紧贴正文的）
/// 子项各按父项另编一串，从该父项下第一个子项写的序号起编。
///
/// 排版结果本来就会自动编号，源码写成一串 `1.` 也能导出对的文件；但源码是**给人
/// 看、给人改的**，一列全是 `1.` 时挪动、删除某一项完全看不出位置，所以工具栏
/// 生成列表时按实际序号写。
pub(crate) fn renumber_ordered_groups(markdown: &str) -> String {
    let lines = markdown.split('\n').collect::<Vec<_>>();
    let mut output = lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    for (inline, group) in source_ordered_groups(&lines) {
        let mut numbers = vec![0usize; group.len()];
        let nested = nested_line_indices(&lines, &group);
        let has_children = nested.iter().any(|item| !item.children.is_empty());
        if inline && !has_children {
            for (offset, number) in numbers.iter_mut().enumerate() {
                *number = group[0].number + offset;
            }
        } else {
            let first = group[nested[0].head].number;
            for (offset, item) in nested.iter().enumerate() {
                numbers[item.head] = first + offset;
                if let Some(&first_child) = item.children.first() {
                    let start = group[first_child].number;
                    for (child_offset, &child) in item.children.iter().enumerate() {
                        numbers[child] = start + child_offset;
                    }
                }
            }
        }
        for (item, number) in group.iter().zip(numbers) {
            let line = lines[item.line];
            let digits = line[item.indent..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            output[item.line] = format!(
                "{}{number}{}",
                &line[..item.indent],
                &line[item.indent + digits..]
            );
        }
    }
    output.join("\n")
}

/// 把旧版附件语法转换为统一的内部结构：
///
/// ```text
/// <!-- [附件] -->       <!-- [附件] -->
/// # 附件1          =>  # 附件正式标题
/// ## 附件正式标题      ## 附件内一级标题
/// ### 附件内一级标题
/// ```
///
/// 新版中每个附件标记就是一份附件的起点，附件标题和内容标题使用与正文相同的
/// Markdown 层级。这里只做读取期兼容，不改写用户原文；预览和导出因此只需维护
/// 一套规范结构。
pub(crate) fn normalize_legacy_attachments(blocks: Vec<LocatedBlock>) -> Vec<LocatedBlock> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum LegacyState {
        None,
        AwaitTitle,
        Content,
    }

    let mut out = Vec::with_capacity(blocks.len());
    let mut in_attachment = false;
    let mut at_attachment_start = false;
    let mut legacy = LegacyState::None;

    for mut located in blocks {
        match &located.block {
            MarkdownBlock::Marker(MarkdownSection::Attachment) => {
                in_attachment = true;
                at_attachment_start = true;
                legacy = LegacyState::None;
                out.push(located);
            }
            MarkdownBlock::Marker(MarkdownSection::Body) => {
                in_attachment = false;
                at_attachment_start = false;
                legacy = LegacyState::None;
                out.push(located);
            }
            MarkdownBlock::Title(text)
                if in_attachment && legacy_attachment_label(text).is_some() =>
            {
                // 旧格式只在第一份附件前放一个区段标记，后续 `# 附件N` 同时承担
                // 分隔作用；规范化时为后续附件补一个仅用于内部处理的标记。
                if !at_attachment_start {
                    out.push(LocatedBlock {
                        block: MarkdownBlock::Marker(MarkdownSection::Attachment),
                        range: located.range.start..located.range.start,
                        source_segments: Vec::new(),
                        generated_prefixes: Vec::new(),
                        inline_nested_numbers: false,
                    });
                }
                at_attachment_start = false;
                if let Some(name) = attachment_title_name(text) {
                    located.block = MarkdownBlock::Title(name);
                    out.push(located);
                    legacy = LegacyState::Content;
                } else {
                    legacy = LegacyState::AwaitTitle;
                }
            }
            MarkdownBlock::Heading(2, text)
                if in_attachment && legacy == LegacyState::AwaitTitle =>
            {
                located.block = MarkdownBlock::Title(text.clone());
                out.push(located);
                legacy = LegacyState::Content;
                at_attachment_start = false;
            }
            MarkdownBlock::Heading(level, text)
                if in_attachment && legacy == LegacyState::Content && *level > 2 =>
            {
                located.block = MarkdownBlock::Heading(*level - 1, text.clone());
                out.push(located);
                at_attachment_start = false;
            }
            _ => {
                if in_attachment && !matches!(located.block, MarkdownBlock::Html(_)) {
                    at_attachment_start = false;
                }
                out.push(located);
            }
        }
    }
    out
}

/// 表格的表头有几行：`lines` 从第一条表头行起，分隔行之前的连续表格行都算表头
/// （MultiMarkdown 允许多行表头，GFM 只有一行，单行时两者一致）。
/// 返回分隔行相对首行的偏移，也就是表头行数；没遇到分隔行就不成表，返回 None。
pub(crate) fn table_header_rows<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<usize> {
    for (offset, line) in lines.into_iter().enumerate() {
        if offset > 0 && is_table_separator(line) {
            return Some(offset);
        }
        if !is_table_row(line) || is_table_separator(line) {
            return None;
        }
    }
    None
}

/// 手写的行号：纯数字，或数字包在 `1.`、`1、`、`（1）` 这类常见序号壳里。
///
/// 序号表的首列本来就归编号管，这一格写着的若是这种内容，它就是这一行的序号，
/// 而不是分组标题——「| 3 |  |  |  |」是一行还没填内容的第 3 行，
/// 「| （一） 大标题 |  |  |  |」才是分组行。
fn looks_like_row_number(value: &str) -> bool {
    let value = value.trim();
    let digits = value
        .trim_start_matches(['（', '('])
        .trim_end_matches(['）', ')', '.', '．', '、', '，', ','])
        .trim();
    // 全角数字（`１`、`２`）在中文稿里也常见，一并当行号。
    !digits.is_empty()
        && digits
            .chars()
            .all(|ch| ch.is_ascii_digit() || ('０'..='９').contains(&ch))
}

/// 序号表的归一化：首列自动编号，只有首格有内容的行当整行合并的分组行。
///
/// 只在解析层做一次：DOCX、PDF 与界面预览都只吃 `MarkdownBlock::Table`，三端
/// 因此自动一致。编号不写回源码，与标题编号同一取舍（见 `headings.rs` 头注释）。
///
/// 手写的 `||||` 与这里生成的整行跨度不会打架：分组行上原有的横向合并先撤掉
/// 再换成整行跨度；与 `^^` 纵向合并有牵扯的行一律不参与分组。
fn normalize_numbered_table(
    rows: &mut [Vec<String>],
    spans: &mut Vec<TableSpan>,
    header_rows: usize,
    numbering: &NumberingConfig,
) {
    let Some(column_count) = rows.first().map(Vec::len) else {
        return;
    };
    // 一列的表格不成表（见 `draft_page::blank_table`），也就没有编号的余地。
    if column_count < 2 {
        return;
    }
    // 表头首格留空时补上「序号」：首列既然是自动编号列，表头不写反倒奇怪。
    // 多行表头的首列整列都空、也没人合并过时，「序号」竖跨整组表头。
    let header_rows = header_rows.clamp(1, rows.len());
    let first_column_free = (0..header_rows)
        .all(|row| rows[row][0].trim().is_empty() && table_span_at(spans, row, 0).is_none());
    if first_column_free && header_rows > 1 {
        rows[0][0] = "序号".to_string();
        spans.push(TableSpan {
            row: 0,
            column: 0,
            row_span: header_rows,
            column_span: 1,
        });
    } else if rows[0][0].trim().is_empty() {
        rows[0][0] = "序号".to_string();
    }

    let style = numbering.table_group;
    let mut group = 0usize;
    let mut number = 0usize;
    for (row_index, row) in rows.iter_mut().enumerate().skip(header_rows) {
        let first_span = table_span_at(spans, row_index, 0);
        // `^^` 的延续行：首格是被覆盖的占位，既不编号也不当分组行。
        if first_span.is_some_and(|span| !span.is_anchor(row_index, 0)) {
            continue;
        }
        // 首格纵跨多行（手写的 `^^`）时不动它：既不覆盖原文，也不按分组处理。
        // 手写的横向合并（`| 大标题 |||`）不算，它是分组行最常见的写法。
        let vertically_merged = first_span.is_some_and(|span| span.row_span > 1);
        let covered_from_above = spans
            .iter()
            .any(|span| span.row < row_index && span.row + span.row_span > row_index);
        // 别的列在这一行起头往下 `^^` 合并的，也不能当分组行：整行跨度会把那个
        // 纵向合并顶掉，下面被合并的格子就静默丢了。
        let anchors_vertical = spans
            .iter()
            .any(|span| span.row == row_index && span.row_span > 1);
        let (first_cell, rest) = row.split_first_mut().expect("表格行至少有首格");
        let group_row = !anchors_vertical
            && !covered_from_above
            && !first_cell.trim().is_empty()
            && !looks_like_row_number(first_cell)
            && rest.iter().all(|cell| cell.trim().is_empty());
        if group_row {
            group += 1;
            number = 0;
            // 手写的 `（一）`/`一、`/`1.` 一律清掉：分组编号由设置统一生成，
            // 与标题编号「先清旧号再编号」是同一套规矩。
            let title = clean_heading_number(first_cell.trim());
            *first_cell = format!("{}{title}", render_heading_number(style, group));
            // 这一行上手写的横向合并由整行跨度取代。起头的纵向合并已在上面排除，
            // 挂在这一行上的跨度就都是横向的。
            spans.retain(|span| span.row != row_index);
            spans.push(TableSpan {
                row: row_index,
                column: 0,
                row_span: 1,
                column_span: column_count,
            });
        } else {
            number += 1;
            // 首格是手写纵向合并的锚点时要留住原文，编号只在空位里填。
            if !vertically_merged {
                *first_cell = number.to_string();
            }
        }
    }
    spans.sort_by_key(|span| (span.row, span.column));
}

/// 识别独占一行的图片引用 `![alt](src)`。`src` 不含空白与右括号（与
/// `images::image_refs` 的正则约束一致），返回 `(alt, src)`。
pub(crate) fn parse_image(line: &str) -> Option<(String, String)> {
    // 行尾可能跟着交叉引用锚点 `{#fig:x}`（mdx 的写法）。锚点不占版面，剥掉
    // 再认——不剥的话整行都匹配不上，图片会当成一段文字，把源码原样印到纸上。
    let line = crate::export::crossref::split_label(line).0;
    let rest = line.strip_prefix("![")?;
    let close = rest.find(']')?;
    let alt = rest[..close].to_string();
    let src = rest[close + 1..]
        .strip_prefix('(')?
        .strip_suffix(')')?
        .trim();
    if src.is_empty() || src.contains(char::is_whitespace) {
        return None;
    }
    Some((alt, src.to_string()))
}

/// 识别副标题标记：独占一行的 `<!-- [副标题] -->`（含「附标题」与英文 `subtitle`）。
pub(crate) fn parse_subtitle_marker(line: &str) -> bool {
    let Some(inner) = line
        .trim()
        .strip_prefix("<!--")
        .and_then(|rest| rest.strip_suffix("-->"))
    else {
        return false;
    };
    matches!(
        inner
            .trim()
            .trim_start_matches(['[', '【'])
            .trim_end_matches([']', '】'])
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "副标题" | "附标题" | "subtitle"
    )
}

/// 能不能当副标题的内容行：非空、剥掉前导破折号后仍有可见文字，且不是标题、
/// 注释、表格、围栏、列表或引用块，避免标记写歪时把后面的结构吞进副标题。
pub(crate) fn is_subtitle_text_line(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty()
        || parse_heading(line).is_some()
        || line.starts_with("<!--")
        || line.starts_with("<div")
        || line.starts_with('`')
        || is_table_row(line)
        || parse_list_item(line).is_some()
        || crate::document::quote::strip_marker(line).is_some()
    {
        return false;
    }
    line.chars()
        .any(|ch| !ch.is_whitespace() && ch != '—' && !crate::export::is_redline_sentinel(ch))
}

/// 把用户源码里的副标题行统一成「——内容」：剥掉行首已有的 `——` / `—` 与空白。
/// 花脸稿序列化回写的行带标注哨兵，新旧两版的破折号已在各自标注片段里，必须原样保留，
/// 不能再补一条不带标注的破折号（否则删改处会多出一条干净的破折号）。
fn normalize_subtitle_line(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().any(crate::export::is_redline_sentinel) {
        return trimmed.to_string();
    }
    let mut rest = trimmed;
    while let Some(tail) = rest.strip_prefix('—') {
        rest = tail.trim_start();
    }
    format!("——{rest}")
}

/// 把副标题绑定到正文区主标题：紧跟主标题之后、正文第一个内容块之前的第一个
/// 副标题生效（中间只许空行、普通注释或 `<!-- [正文] -->`）。绑定区间外与多出来的
/// 副标题退回普通段落，纸面上仍能看到「——…」原文。
fn bind_main_subtitle(blocks: Vec<LocatedBlock>) -> Vec<LocatedBlock> {
    let mut in_body = true;
    let mut main_title_index = None;
    for (index, located) in blocks.iter().enumerate() {
        match &located.block {
            MarkdownBlock::Marker(section) => {
                in_body = *section == MarkdownSection::Body;
            }
            MarkdownBlock::Title(_) if in_body => {
                main_title_index = Some(index);
                break;
            }
            _ => {}
        }
    }

    let mut zone_open = false;
    let mut bound = false;
    blocks
        .into_iter()
        .enumerate()
        .map(|(index, mut located)| {
            if Some(index) == main_title_index {
                zone_open = true;
            } else if zone_open
                && !matches!(
                    located.block,
                    MarkdownBlock::Subtitle(_)
                        | MarkdownBlock::Html(_)
                        | MarkdownBlock::Marker(MarkdownSection::Body)
                )
            {
                zone_open = false;
            }
            if matches!(located.block, MarkdownBlock::Subtitle(_)) {
                if zone_open && !bound {
                    bound = true;
                } else if let MarkdownBlock::Subtitle(text) = located.block {
                    located.block = MarkdownBlock::Paragraph(text);
                }
            }
            located
        })
        .collect()
}

/// 已绑定在主标题上的副标题文字（至多一条，含规范的 `——` 前缀）。
pub(crate) fn main_subtitle_text(blocks: &[MarkdownBlock]) -> Option<&str> {
    blocks.iter().find_map(|block| match block {
        MarkdownBlock::Subtitle(text) => Some(text.as_str()),
        _ => None,
    })
}

/// 识别居中 / 居右标记：独占一行的 `<!-- [居中] -->`、`<!-- [居右] -->`
/// （含「右对齐」与英文变体）。与 mdx 研究报告共用同一套判据。
pub(crate) fn parse_align_marker(line: &str) -> Option<LineAlign> {
    crate::mdx::common::markers::align(line).map(|align| match align {
        crate::mdx::common::ast::LineAlign::Center => LineAlign::Center,
        crate::mdx::common::ast::LineAlign::Right => LineAlign::Right,
    })
}

/// 识别 `<!-- [序号表] -->` 这类独占一行的序号表标记（含「序号表格」与英文变体）。
///
/// 只对紧邻其后的第一张表格生效：中间隔了别的非空行就不算数（见 `parse_located`）。
pub(crate) fn parse_numbered_table_marker(line: &str) -> bool {
    crate::mdx::common::markers::is_numbered_table(line)
}

/// 研究报告的区段，与 mdx 的 `MarkerKind` 一一对应。公文只分正文与附件两段
/// （见 [`MarkdownSection`]），研究报告多出摘要、部分、版本变更记录和参考文献。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResearchSection {
    Abstract,
    Body,
    /// 部分段：段内每个 `#` 开一个部分（`\part`，"第一部分"），`##` 起与正文段相同。
    Part,
    Appendix,
    /// 附件段：`<!-- [附件] -->`。研报公文格式按普通公文附件排版，其余模板按附录。
    Attachment,
    ChangeLog,
    References,
}

impl ResearchSection {
    /// 这个区段在提示语里的叫法。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Abstract => "摘要",
            Self::Body => "正文",
            Self::Part => "部分",
            Self::Appendix => "附录",
            Self::Attachment => "附件",
            Self::ChangeLog => "版本变更记录",
            Self::References => "参考文献",
        }
    }
}

/// 识别不编号标记：独占一行的 `<!-- [不编号] -->`（含英文变体）。写法跟着 mdx 的
/// `common::markers::is_unnumbered` 走。
///
/// 标记管紧随其后的那个标题连同它的整棵子树：更深的标题都不编号，遇到同级或
/// 更高一级的标题（或区段标记）恢复编号。中间只许隔空行。
pub(crate) fn parse_unnumbered_marker(line: &str) -> bool {
    crate::mdx::common::markers::is_unnumbered(line)
}

/// 研究报告里不编号标记的落点，照 mdx `parser::parse` 的判定走一遍源码。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UnnumberedScan<'a> {
    /// 落在不编号子树里的标题，每条是 `#` 之后的原文（行尾锚点还在）。
    pub(crate) headings: Vec<&'a str>,
    /// 后面紧跟的不是标题、因而不生效的标记条数。
    pub(crate) dangling: usize,
    /// 标记紧贴在报告题名上：题名归封面、导出时整行拿掉，标记就落到了下一个标题上。
    pub(crate) on_title: bool,
}

/// 扫一遍研究报告源码，找出不编号标记管到的标题。
///
/// 报告题名（正文区段的第一个 `#`）在交给 mdx 之前就被拿掉了，所以它既不
/// 接收标记、也不打断子树——与导出时 mdx 看到的源码一致。
pub(crate) fn research_unnumbered_headings(text: &str) -> UnnumberedScan<'_> {
    let mut scan = UnnumberedScan::default();
    let mut section = ResearchSection::Body;
    let mut title_seen = false;
    let mut unnumbered = crate::mdx::common::markers::UnnumberedState::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if parse_unnumbered_marker(trimmed) {
            unnumbered.mark();
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(next) = parse_research_marker(trimmed) {
            section = next;
            unnumbered.reset_root();
        }
        let level = trimmed.len() - trimmed.trim_start_matches('#').len();
        if level == 0 {
            scan.dangling += usize::from(unnumbered.take_pending());
            continue;
        }
        let heading = trimmed[level..].trim();
        if section == ResearchSection::Body && level == 1 && !title_seen {
            title_seen = true;
            scan.on_title |= unnumbered.is_pending();
            continue;
        }
        let level = level.min(usize::from(u8::MAX)) as u8;
        if unnumbered.covers(level) {
            scan.headings.push(heading);
        }
    }
    scan.dangling += usize::from(unnumbered.take_pending());
    scan
}

/// 研究报告正文区段里的 `#` 标题，按出现顺序，每条是 `# ` 之后的原文
/// （行尾锚点还在，取用的一方自己按需剥）。
///
/// 正文区的 `#` 是报告题名：印在封面上，正文纸上不排第二遍，整篇至多一个。
/// 附录区的 `#` 是附录自己的章标题，部分区的 `#` 是部分（`\part`），摘要、
/// 版本变更记录、参考文献区段里的标题另有归属，都不在内——所以这里必须跟着区段标记走一遍，不能只数行首的 `# `。
pub(crate) fn research_report_titles(text: &str) -> Vec<&str> {
    let mut section = ResearchSection::Body;
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    let mut titles = Vec::new();
    for line in text.lines() {
        if fence.feed(line) {
            continue;
        }
        if let Some(next) = parse_research_marker(line) {
            section = next;
        } else if section == ResearchSection::Body
            && let Some(title) = line.strip_prefix("# ")
        {
            titles.push(title.trim());
        }
    }
    titles
}

/// 研究报告正文区题名（`# ` 之后那段）在原文里的字节范围。
///
/// 与 [`research_report_titles`] 同一个口径：正文区段的 `#` 才是报告题名，
/// 取的是去掉首尾空白后的题名本身。这里额外给出它在原文里的位置，供校验
/// 与排版按字节定位——扫描时就把偏移记下来，不靠「子切片首地址减原文首地址」
/// 去反推（那要求子切片必须借自同一个原文，一旦上游改成返回拷贝或裁剪过
/// 的串，减出来就是错的偏移，或在 debug 下直接溢出 panic）。
pub(crate) fn research_report_title_span(text: &str) -> Option<std::ops::Range<usize>> {
    let mut section = ResearchSection::Body;
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    let mut offset = 0usize;
    // `split_inclusive` 保留换行，便于累加真实字节偏移；行内容与 `lines()`
    // 口径一致（去掉行尾的 `\n` 与 `\r`）。
    for chunk in text.split_inclusive('\n') {
        let start = offset;
        offset += chunk.len();
        let line = chunk.strip_suffix('\n').unwrap_or(chunk);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if fence.feed(line) {
            continue;
        }
        if let Some(next) = parse_research_marker(line) {
            section = next;
        } else if section == ResearchSection::Body
            && let Some(title) = line.strip_prefix("# ")
        {
            let trimmed = title.trim();
            // `# ` 占两个字节，其后是题名前的首行空白。
            let lead = title.len() - title.trim_start().len();
            let from = start + 2 + lead;
            return Some(from..from + trimmed.len());
        }
    }
    None
}

/// 正文区最大标题层级（# 号最多的那一级），紧缩风格（规格 §4.2）据此把该级标题与正文合并。
/// 文档标题（`#`）与附件区标题不计入；附件区标题使用独立排版与计数器。
pub(crate) fn body_heading_max_level(blocks: &[MarkdownBlock]) -> u8 {
    let mut section = MarkdownSection::Body;
    let mut max_level = 0u8;
    for block in blocks {
        match block {
            MarkdownBlock::Marker(next) => section = *next,
            MarkdownBlock::Heading(level, _) if section == MarkdownSection::Body => {
                max_level = max_level.max(*level);
            }
            _ => {}
        }
    }
    max_level
}

/// 各块在源码里的 1-based 起始行号；`starts` 是各块起始字节偏移。
/// 预览手里只有 `LocatedBlock` 的字节范围，用它换成 [`compact_heading_flags`] 要的行号。
pub(crate) fn block_start_lines(
    markdown: &str,
    starts: impl IntoIterator<Item = usize>,
) -> Vec<usize> {
    let line_starts: Vec<usize> = source_lines(markdown)
        .into_iter()
        .map(|(offset, _)| offset)
        .collect();
    starts
        .into_iter()
        .map(|start| line_of(&line_starts, start))
        .collect()
}

/// 返回正文区中应当与后续段落合并的标题位置。
///
/// 选中的那一级标题，还得在源码里与下一块**紧挨着写、中间不空行**才接排；空一行
/// 就照常另起一段——与列表「贴着正文写并入上段、空一行独立成段」同一个口径。
/// `lines` 与 `blocks` 一一对应，是各块的 1-based 起始行号；缺了行号无从判断，
/// 按贴着写处理。
pub(crate) fn compact_heading_flags(
    blocks: &[MarkdownBlock],
    lines: &[usize],
    mode: StyleMode,
) -> Vec<bool> {
    let mut flags = compact_heading_levels(blocks, mode);
    for (index, flag) in flags.iter_mut().enumerate() {
        if let (Some(heading), Some(next)) = (lines.get(index), lines.get(index + 1))
            && *next > heading + 1
        {
            *flag = false;
        }
    }
    flags
}

/// 紧缩风格按层级选出的标题：全局紧缩取全篇最深一级，节内紧缩取每节各自最深一级。
fn compact_heading_levels(blocks: &[MarkdownBlock], mode: StyleMode) -> Vec<bool> {
    let mut flags = vec![false; blocks.len()];
    match mode {
        StyleMode::Normal => {}
        StyleMode::Compact => {
            let level = body_heading_max_level(blocks);
            let mut section = MarkdownSection::Body;
            for (index, block) in blocks.iter().enumerate() {
                match block {
                    MarkdownBlock::Marker(next) => section = *next,
                    MarkdownBlock::Heading(current, _)
                        if section == MarkdownSection::Body && *current == level =>
                    {
                        flags[index] = true;
                    }
                    _ => {}
                }
            }
        }
        StyleMode::SectionCompact => {
            let mut section = MarkdownSection::Body;
            let mut start = None;
            for index in 0..=blocks.len() {
                let boundary = index == blocks.len()
                    || matches!(blocks.get(index), Some(MarkdownBlock::Heading(2, _)))
                    || matches!(blocks.get(index), Some(MarkdownBlock::Marker(_)));
                if !boundary {
                    continue;
                }
                if let Some(section_start) = start.take() {
                    let deepest = blocks[section_start..index]
                        .iter()
                        .filter_map(|block| match block {
                            MarkdownBlock::Heading(level, _) => Some(*level),
                            _ => None,
                        })
                        .max()
                        .unwrap_or(2);
                    for (offset, block) in blocks[section_start..index].iter().enumerate() {
                        if matches!(block, MarkdownBlock::Heading(level, _) if *level == deepest) {
                            flags[section_start + offset] = true;
                        }
                    }
                }
                if let Some(block) = blocks.get(index) {
                    match block {
                        MarkdownBlock::Marker(next) => section = *next,
                        MarkdownBlock::Heading(2, _) if section == MarkdownSection::Body => {
                            start = Some(index);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    flags
}

#[cfg(test)]
mod ordered_list_tests {
    use super::*;

    #[test]
    fn mermaid_block_keeps_source_caption_and_range() {
        let source = "前文。\n\n```mermaid\nflowchart LR\n A[登记] --> B[办理]\n```\n图：办理流程 {#fig:process}\n\n后文。";
        let blocks = parse_markdown_located(source);
        let diagram = blocks
            .iter()
            .find(|located| matches!(located.block, MarkdownBlock::Diagram { .. }))
            .unwrap();
        assert_eq!(
            diagram.block,
            MarkdownBlock::Diagram {
                source: "flowchart LR\n A[登记] --> B[办理]".into(),
                caption: "办理流程".into(),
            }
        );
        assert_eq!(
            &source[diagram.range.clone()],
            "```mermaid\nflowchart LR\n A[登记] --> B[办理]\n```\n图：办理流程 {#fig:process}"
        );
        assert!(
            matches!(&blocks.last().unwrap().block, MarkdownBlock::Paragraph(text) if text == "后文。")
        );
    }

    #[test]
    fn unclosed_mermaid_fence_does_not_swallow_the_rest() {
        let blocks = parse_markdown("```mermaid\nflowchart LR\n\n后文。");
        assert!(
            !blocks
                .iter()
                .any(|block| matches!(block, MarkdownBlock::Diagram { .. }))
        );
        assert!(matches!(blocks.last(), Some(MarkdownBlock::Paragraph(text)) if text == "后文。"));
    }

    /// 研究报告认普通代码围栏：围栏里的 `## 标题`、`{#id}` 原样留作代码，不成标题、
    /// 不换锚点；块的源码范围覆盖两道围栏。
    #[test]
    fn report_parse_keeps_code_fences_verbatim() {
        let source = "前文。\n\n```markdown\n## 研究背景 {#sec:bg}\n\r\n| a | b |\n```\n后文。";
        let blocks = parse_markdown_located_report(source, &NumberingConfig::default());
        let code = blocks
            .iter()
            .find(|located| matches!(located.block, MarkdownBlock::Code { .. }))
            .expect("应当认出代码块");
        assert_eq!(
            code.block,
            MarkdownBlock::Code {
                lang: "markdown".into(),
                text: "## 研究背景 {#sec:bg}\n\n| a | b |".into(),
            }
        );
        assert_eq!(
            &source[code.range.clone()],
            "```markdown\n## 研究背景 {#sec:bg}\n\r\n| a | b |\n```"
        );
        assert!(
            !blocks
                .iter()
                .any(|located| matches!(located.block, MarkdownBlock::Heading(..)))
        );
        assert!(
            matches!(&blocks.last().unwrap().block, MarkdownBlock::Paragraph(text) if text == "后文。")
        );
    }

    /// 公文解析不认代码围栏，行为与从前一致；没写结束围栏时研究报告也不认。
    #[test]
    fn official_parse_and_unclosed_fences_stay_as_before() {
        let source = "```text\n正文一行\n```";
        assert!(
            !parse_markdown(source)
                .iter()
                .any(|block| matches!(block, MarkdownBlock::Code { .. }))
        );
        let unclosed =
            parse_markdown_located_report("```text\n正文\n\n后文。", &NumberingConfig::default());
        assert!(
            !unclosed
                .iter()
                .any(|located| matches!(located.block, MarkdownBlock::Code { .. }))
        );
    }

    #[test]
    fn renumbering_makes_each_group_consecutive_from_its_own_first_number() {
        let text = "正文：\n1. 甲\n1. 乙\n1. 丙\n\n5. 另一组\n5. 又一项\n收尾。";
        assert_eq!(
            renumber_ordered_groups(text),
            "正文：\n1. 甲\n2. 乙\n3. 丙\n\n5. 另一组\n6. 又一项\n收尾。"
        );
    }

    #[test]
    fn renumbering_keeps_indent_separator_and_line_ending() {
        let text = "  1. 甲\r\n  1.  乙\r\n  1. 丙\r\n";
        assert_eq!(
            renumber_ordered_groups(text),
            "  1. 甲\r\n  2.  乙\r\n  3. 丙\r\n"
        );
    }

    #[test]
    fn renumbering_leaves_non_list_text_untouched() {
        let text = "# 标题\n\n正文 1.5 米，不是列表。\n- 项目符号";
        assert_eq!(renumber_ordered_groups(text), text);
    }

    #[test]
    fn adjacent_list_becomes_circled_inline_paragraph() {
        let blocks = parse_markdown(
            "正文内容：\n1. 第一项，\n1. 第二项。；\n1. 第三项，\n\n1. 独立甲，\n1. 独立乙；",
        );
        assert_eq!(
            blocks[0],
            MarkdownBlock::Paragraph("正文内容：①第一项，②第二项。；③第三项，".into())
        );
        assert_eq!(
            blocks[1],
            MarkdownBlock::OrderedListItem {
                number: 1,
                text: "独立甲，".into(),
                reference_list: false,
            }
        );
        assert_eq!(
            blocks[2],
            MarkdownBlock::OrderedListItem {
                number: 2,
                text: "独立乙；".into(),
                reference_list: false,
            }
        );
    }

    #[test]
    fn list_tail_rules_follow_standalone_inline_and_inner_period() {
        // 独立列表：中间项也用句号。
        let standalone = vec!["第一项；".into(), "第二项。".into(), "末项".into()];
        assert_eq!(
            normalize_standalone_list_items(&standalone),
            ["第一项。", "第二项。", "末项。"]
        );
        // 段内列表：默认中间分号、末项句号；仅末尾原本写句号不算项内句号。
        let inline = vec!["第一项。".into(), "第二项，".into(), "末项；".into()];
        assert_eq!(
            normalize_inline_list_items(&inline),
            ["第一项；", "第二项；", "末项。"]
        );
        // 任一项正文中间有句号：整组都用句号，分号不能优先于句号。
        let with_inner = vec!["第一项；".into(), "第二项。另有说明".into(), "末项".into()];
        assert_eq!(
            normalize_inline_list_items(&with_inner),
            ["第一项。", "第二项。另有说明。", "末项。"]
        );
    }

    #[test]
    fn source_normalization_preserves_markers_blank_lines_and_line_ending() {
        let source =
            "正文\r\n1. 第一项，\r\n1. 第二项。；\r\n1. 第三项\r\n\r\n3. 另一项,\r\n1. 末项;\r\n";
        assert_eq!(
            normalize_ordered_list_punctuation(source),
            "正文\r\n1. 第一项；\r\n1. 第二项；\r\n1. 第三项。\r\n\r\n3. 另一项。\r\n1. 末项。\r\n"
        );
    }

    #[test]
    fn first_source_number_controls_automatic_numbering() {
        let blocks = parse_markdown("\n3. 甲。\n1. 乙。");
        assert!(matches!(
            &blocks[0],
            MarkdownBlock::OrderedListItem { number: 3, .. }
        ));
        assert!(matches!(
            &blocks[1],
            MarkdownBlock::OrderedListItem { number: 4, .. }
        ));
    }

    #[test]
    fn reference_list_marker_numbers_next_list_group_only() {
        let blocks = parse_markdown(
            "<!-- [文献列表] -->\n\n3. 甲文献\n1. 乙文献\n\n1. 普通列表\n\n<!-- [文献列表] -->\n\n正文先出现。\n\n1. 普通二",
        );
        assert!(matches!(
            &blocks[0],
            MarkdownBlock::Html(line) if line == "<!-- [文献列表] -->"
        ));
        let items: Vec<_> = blocks
            .iter()
            .filter_map(|block| match block {
                MarkdownBlock::OrderedListItem {
                    number,
                    text,
                    reference_list,
                } => Some((*number, text.as_str(), *reference_list)),
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            vec![
                (1, "甲文献", true),
                (2, "乙文献", true),
                (1, "普通列表", false),
                (1, "普通二", false),
            ]
        );
    }

    #[test]
    fn reference_list_marker_accepts_bullets_and_keeps_child_numbering() {
        let blocks =
            parse_markdown("<!-- [文献列表] -->\n\n- 甲文献\n- 乙文献：\n  1. 子项一\n  1. 子项二");
        let items: Vec<_> = blocks
            .iter()
            .filter_map(|block| match block {
                MarkdownBlock::OrderedListItem {
                    number,
                    text,
                    reference_list,
                } => Some((*number, text.as_str(), *reference_list)),
                _ => None,
            })
            .collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], (1, "甲文献", true));
        assert_eq!(items[1].0, 2);
        assert!(items[1].2);
        assert!(items[1].1.contains("①子项一"), "{:?}", items[1]);
    }
}

#[cfg(test)]
mod compact_style_tests {
    use super::*;

    #[test]
    fn section_compact_chooses_each_level_two_sections_own_deepest_heading() {
        let (blocks, lines) = parse_markdown_with_lines(
            "# 标题\n\n## 总体要求\n节首正文。\n### 子项\n子项正文。\n\n## 工作安排\n第二节正文。",
        );
        let flags = compact_heading_flags(&blocks, &lines, StyleMode::SectionCompact);
        let selected = blocks
            .iter()
            .zip(flags)
            .filter_map(|(block, selected)| selected.then_some(block))
            .collect::<Vec<_>>();
        assert_eq!(
            selected,
            vec![
                &MarkdownBlock::Heading(3, "子项".into()),
                &MarkdownBlock::Heading(2, "工作安排".into())
            ]
        );
    }

    #[test]
    fn global_compact_still_chooses_only_the_documents_deepest_level() {
        let (blocks, lines) = parse_markdown_with_lines(
            "# 标题\n\n## 第一节\n### 子项\n正文。\n\n## 第二节\n第二节正文。",
        );
        let flags = compact_heading_flags(&blocks, &lines, StyleMode::Compact);
        assert_eq!(flags.iter().filter(|selected| **selected).count(), 1);
        assert!(blocks.iter().zip(flags).any(|(block, selected)| {
            selected && matches!(block, MarkdownBlock::Heading(3, text) if text == "子项")
        }));
    }

    /// 标题下空一行就另起一段，贴着写才接排；层级选择不受影响。
    #[test]
    fn blank_line_after_heading_keeps_it_on_its_own_line() {
        let (blocks, lines) = parse_markdown_with_lines(
            "# 标题\n\n## 一节\n\n### 贴着写\n正文甲。\n\n### 空一行\n\n正文乙。",
        );
        let flags = compact_heading_flags(&blocks, &lines, StyleMode::Compact);
        let selected = blocks
            .iter()
            .zip(&flags)
            .filter_map(|(block, selected)| selected.then_some(block))
            .collect::<Vec<_>>();
        assert_eq!(selected, vec![&MarkdownBlock::Heading(3, "贴着写".into())]);

        let flags = compact_heading_flags(&blocks, &lines, StyleMode::SectionCompact);
        assert_eq!(flags.iter().filter(|selected| **selected).count(), 1);
    }

    #[test]
    fn block_start_lines_matches_parser_line_numbers() {
        let markdown = "# 标题\r\n\r\n## 一节\r\n正文。\r\n";
        let (_, lines) = parse_markdown_with_lines(markdown);
        let located = parse_markdown_located(markdown);
        assert_eq!(
            block_start_lines(markdown, located.iter().map(|block| block.range.start)),
            lines
        );
    }
}

#[cfg(test)]
mod research_marker_tests {
    use super::*;

    #[test]
    fn research_report_titles_ignore_fenced_examples() {
        let text = "```\n# 代码里的标题\n<!-- [附录] -->\n```\n# 真实报告题名\n";
        assert_eq!(research_report_titles(text), vec!["真实报告题名"]);
        let span = research_report_title_span(text).expect("应有报告题名位置");
        assert_eq!(&text[span], "真实报告题名");

        let tilde = "~~~markdown\n# 波浪围栏示例\n~~~\n# 真实题名\n";
        assert_eq!(research_report_titles(tilde), vec!["真实题名"]);
    }

    #[test]
    fn part_marker_is_a_research_section_and_parts_are_not_report_titles() {
        assert_eq!(
            parse_research_marker("<!-- 【部分】 -->"),
            Some(ResearchSection::Part)
        );
        assert_eq!(
            research_report_titles("# 报告\n\n<!-- [部分] -->\n\n# 现状分析\n\n## 背景\n"),
            vec!["报告"]
        );
    }

    /// 与 mdx `parser::parse` 同一套判定：标记管紧随标题的子树，报告题名先被拿掉。
    #[test]
    fn unnumbered_scan_follows_the_mdx_parser() {
        assert!(parse_unnumbered_marker("<!--【不编号】-->"));
        assert!(!parse_unnumbered_marker("<!-- [编号] -->"));
        let scan = research_unnumbered_headings(concat!(
            "<!-- [不编号] -->\n# 报告\n\n",
            "## 前言 {#chap:qy}\n\n### 说明\n\n## 研究背景\n\n",
            "<!-- [不编号] -->\n\n段落。\n\n",
            "<!-- [部分] -->\n<!-- [不编号] -->\n# 总论\n\n## 概述\n\n# 分论\n",
        ));
        assert!(scan.on_title);
        assert_eq!(scan.dangling, 1);
        assert_eq!(
            scan.headings,
            vec!["前言 {#chap:qy}", "说明", "总论", "概述"]
        );
    }

    /// 一个引用块：（专栏标题，各行的种类与文字）。
    type QuoteShape = (Option<String>, Vec<(QuoteLineKind, String)>);

    fn quotes(markdown: &str) -> Vec<QuoteShape> {
        parse_markdown_located(markdown)
            .into_iter()
            .filter_map(|located| match located.block {
                MarkdownBlock::Quote { boxed, lines } => Some((
                    boxed.map(|boxed| boxed.heading()),
                    lines
                        .into_iter()
                        .map(|line| (line.kind, line.text))
                        .collect(),
                )),
                _ => None,
            })
            .collect()
    }

    /// 与 mdx `parser::parse_quote` 同一套认法：一行一段，空的 `>` 行只作分隔，
    /// 列表项与出处行各自认出来，空行结束引用块。
    #[test]
    fn quote_lines_are_classified_like_mdx() {
        let markdown = "正文。\n\n> 第一段\n> 第二段\n>\n> - 列表项\n> ——《意见》\n\n正文。";
        assert_eq!(
            quotes(markdown),
            vec![(
                None,
                vec![
                    (QuoteLineKind::Paragraph, "第一段".to_string()),
                    (QuoteLineKind::Paragraph, "第二段".to_string()),
                    (QuoteLineKind::ListItem, "列表项".to_string()),
                    (QuoteLineKind::Source, "——《意见》".to_string()),
                ],
            )]
        );
        let located = parse_markdown_located(markdown);
        let quote = &located[1];
        assert_eq!(
            &markdown[quote.range.clone()],
            "> 第一段\n> 第二段\n>\n> - 列表项\n> ——《意见》"
        );
    }

    /// 文框首行取出名称、剥掉锚点；文框里 `——` 开头的行仍是段落。`\>` 与 `>5%` 不开引用块。
    #[test]
    fn box_head_keeps_its_name_and_escaped_markers_stay_text() {
        assert_eq!(
            quotes("> [!案例] 某市做法 {#case:city}\n>\n> ——不是出处"),
            vec![(
                Some("案例\u{3000}某市做法".to_string()),
                vec![(QuoteLineKind::Paragraph, "——不是出处".to_string())],
            )]
        );
        assert!(quotes("\\> 字面\n\n>5%的企业").is_empty());
        assert_eq!(quotes("> 甲\n\n> 乙").len(), 2);
    }

    /// 公文没有引文、文框版式：导出拿到的是普通段落，文框名称与标题加粗，列表照常编号。
    #[test]
    fn official_exports_see_quotes_as_plain_paragraphs() {
        assert_eq!(
            parse_markdown("> [!专栏] 做法\n>\n> 一是……\n> - 甲\n> - 乙"),
            vec![
                MarkdownBlock::Paragraph("**专栏\u{3000}做法**".into()),
                MarkdownBlock::Paragraph("一是……".into()),
                MarkdownBlock::OrderedListItem {
                    number: 1,
                    text: "甲".into(),
                    reference_list: false,
                },
                MarkdownBlock::OrderedListItem {
                    number: 2,
                    text: "乙".into(),
                    reference_list: false,
                },
            ]
        );
        let (blocks, lines) = parse_markdown_with_lines("前文。\n\n> 引文\n> ——出处");
        assert_eq!(
            blocks,
            vec![
                MarkdownBlock::Paragraph("前文。".into()),
                MarkdownBlock::Paragraph("引文".into()),
                MarkdownBlock::Paragraph("——出处".into()),
            ]
        );
        assert_eq!(lines, vec![1, 3, 4]);
    }
}

// ========== 红头呈批件首页几何 ==========
//
// 首页三块区域的宽度在预览、Word、PDF 三端必须一致，因此统一以缇（1/20 磅）
// 定义，另两端再换算成毫米/像素。基准字号为三号（16 pt），1 em = 320 缇。

#[cfg(test)]
mod heading_predicate_alignment_tests {
    use super::parse_heading;

    #[test]
    fn atx_heading_start_rule_matches_mdx_parser() {
        let cases = [
            ("# 标题", true, Some(1)),
            ("## 标题", true, Some(2)),
            ("##标题", false, None),
            ("##\u{3000}研究背景", false, None),
            ("##", false, None),
            ("####### x", false, None),
            ("###### x", true, Some(6)),
            ("#\tx", true, Some(1)),
        ];
        for (line, expected_heading, expected_level) in cases {
            // mdx parser 对行做 trim，所以比较 trim 后的源码行。
            let trimmed = line.trim();
            let local = parse_heading(trimmed);
            let mdx_heading = crate::mdx::typst_research::source_heading_runs(trimmed);
            assert_eq!(
                local.is_some(),
                expected_heading,
                "parse_heading 判定不符合预期：{line:?} -> {local:?}"
            );
            assert_eq!(
                local.map(|(level, _)| level),
                expected_level,
                "标题层级不符合预期：{line:?}"
            );
            assert_eq!(
                local.is_some(),
                mdx_heading.is_some(),
                "parse_heading 与 mdx parser 标题块数量不一致：{line:?}"
            );
        }
    }
}

#[cfg(test)]
mod subtitle_tests {
    use super::*;

    #[test]
    fn subtitle_after_main_title_binds_and_normalizes_dash() {
        for (line, expected) in [
            ("——以数据要素改革为牵引", "——以数据要素改革为牵引"),
            ("—以数据要素改革为牵引", "——以数据要素改革为牵引"),
            ("以数据要素改革为牵引", "——以数据要素改革为牵引"),
            ("—— 以数据要素改革为牵引", "——以数据要素改革为牵引"),
        ] {
            for marker in [
                "<!-- [副标题] -->",
                "<!--【附标题】-->",
                "<!-- [subtitle] -->",
            ] {
                let md =
                    format!("# 关于推进数字政府建设的意见\n\n{marker}\n{line}\n\n正文第一段。\n");
                let b = parse_markdown(&md);
                assert_eq!(
                    b[0],
                    MarkdownBlock::Title("关于推进数字政府建设的意见".into()),
                    "{md}"
                );
                assert!(
                    matches!(&b[1], MarkdownBlock::Subtitle(t) if t == expected),
                    "{md} -> {b:?}"
                );
                assert!(
                    matches!(&b[2], MarkdownBlock::Paragraph(p) if p == "正文第一段。"),
                    "{b:?}"
                );
                assert_eq!(b.len(), 3, "标记行与副标题行都应收成副标题块：{b:?}");
            }
        }
    }

    #[test]
    fn subtitle_only_takes_one_line_and_never_swallows_next_block() {
        // 标记与文字之间隔空行：不吞后面的正文第一段，标记悬空
        let spaced = parse_markdown("# 主标题\n<!-- [副标题] -->\n\n正文第一段。");
        assert!(main_subtitle_text(&spaced).is_none(), "{spaced:?}");
        assert!(
            spaced
                .iter()
                .any(|x| matches!(x, MarkdownBlock::Paragraph(p) if p == "正文第一段。")),
            "{spaced:?}"
        );

        let md = "# 主标题\n<!-- [副标题] -->\n——副标题\n正文第一段没有空行。";
        let b = parse_markdown(md);
        assert!(
            matches!(&b[1], MarkdownBlock::Subtitle(t) if t == "——副标题"),
            "{b:?}"
        );
        assert!(
            matches!(&b[2], MarkdownBlock::Paragraph(p) if p == "正文第一段没有空行。"),
            "{b:?}"
        );

        for next in [
            "## 一级标题",
            "- 列表项",
            "| 甲 | 乙 |\n| --- | --- |\n| 1 | 2 |",
            "<!-- 普通注释 -->",
            "> 引用行",
        ] {
            let md = format!("# 主标题\n<!-- [副标题] -->\n{next}");
            let b = parse_markdown(&md);
            assert!(
                main_subtitle_text(&b).is_none(),
                "不该吞掉结构行：{md} -> {b:?}"
            );
        }
    }

    #[test]
    fn subtitle_outside_valid_zone_degrades_to_paragraph_without_losing_text() {
        let cases = [
            (
                "# 主标题\n\n正文先写一段。\n\n<!-- [副标题] -->\n——位置不对",
                None,
            ),
            ("<!-- [副标题] -->\n——在主标题前\n\n# 主标题", None),
            (
                "# 主标题\n\n<!-- [附件] -->\n\n# 附件标题\n<!-- [副标题] -->\n——附件里的",
                None,
            ),
            (
                "# 主标题\n\n<!-- [副标题] -->\n——第一个\n<!-- [副标题] -->\n——第二个",
                Some("——第一个"),
            ),
        ];
        for (md, kept) in cases {
            let b = parse_markdown(md);
            assert_eq!(
                main_subtitle_text(&b),
                kept,
                "绑定结果不符预期：{md} -> {b:?}"
            );
            let all_text: String = b
                .iter()
                .filter_map(|x| match x {
                    MarkdownBlock::Paragraph(t)
                    | MarkdownBlock::Subtitle(t)
                    | MarkdownBlock::Title(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect();
            for needle in [
                "——位置不对",
                "——在主标题前",
                "——附件里的",
                "——第一个",
                "——第二个",
            ] {
                if md.contains(needle) {
                    assert!(
                        all_text.contains(needle),
                        "降级后文字不丢（{needle}）：{b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn research_body_marker_and_comment_between_title_and_subtitle_are_allowed() {
        let md = "# 报告题名\n\n<!-- [正文] -->\n\n<!-- 备注 -->\n\n<!-- [副标题] -->\n副标题文字\n\n## 章标题\n";
        let b = parse_markdown(md);
        assert_eq!(main_subtitle_text(&b), Some("——副标题文字"), "{b:?}");
    }

    #[test]
    fn subtitle_dash_normalization_keeps_redline_sentinels_balanced() {
        let a0 = crate::export::REDLINE_ADD_OPEN;
        let a1 = crate::export::REDLINE_ADD_CLOSE;
        let md = format!("# 主标题\n<!-- [副标题] -->\n{a0}——副标题{a1}");
        let b = parse_markdown(&md);
        let Some(MarkdownBlock::Subtitle(text)) =
            b.iter().find(|x| matches!(x, MarkdownBlock::Subtitle(_)))
        else {
            panic!("应识别为副标题：{b:?}");
        };
        assert_eq!(crate::export::strip_redline(text), "——副标题");
        assert_eq!(
            text.chars().filter(|&c| c == a0).count(),
            text.chars().filter(|&c| c == a1).count(),
            "哨兵配对保持平衡"
        );
    }
}
