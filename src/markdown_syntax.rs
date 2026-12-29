//! 公文 Markdown 行级解析与判据统一模块（架构统一阶段 4 分片 A）。
//!
//! 纯文本纯函数，不依赖 egui。`export::parse` / `export::headings` 保留原有路径的
//! 薄委托或 `pub(crate) use` 再导出；后续自检模块（`markdown_check`）直接复用这里的判据。

use crate::export::{MarkdownSection, ResearchSection, TableSpan};
use regex::Regex;
use std::sync::OnceLock;

/// 与 Python `check_gongwen_md.py` 同步的 10 条手写标题编号模式（按优先级排列）。
const MANUAL_PATTERNS: &[&str] = &[
    r"^附录\s*[A-Za-z0-9]+(?:[.\-][A-Za-z0-9]+)*\s*[、.．:：]?\s*",
    r"^(?i:appendix)\s*[A-Za-z0-9]+(?:[.\-][A-Za-z0-9]+)*\s*[、.．:：]?\s*",
    r"^第[一二三四五六七八九十百零\d]+(?:[章节条]|部分)\s*[、.．]?\s*",
    r"^[（(][一二三四五六七八九十百零]+[）)]\s*[、.．]?\s*",
    r"^[一二三四五六七八九十百零]+[、,.．]\s*",
    r"^[（(]\d+[）)]\s*[、.．]?\s*",
    r"^\(\d+\)\s*[、.．]?\s*",
    r"^\d+(?:\.\d+)+[.．]?\s*",
    r"^\d+[.．、]\s+",
    r"^\d{1,3}\s+",
];

const DOTTED_INDEX: usize = 7;
const DIGIT_SPACE_INDEX: usize = 9;
/// 循环剥除最多 8 轮，防死循环同时足够剥掉叠写的多层编号。
const MAX_STRIP_ROUNDS: usize = 8;

/// 多级点号后面跟这些词（或百分号、数字）时，编号其实是小数或数值，不能剥。
const DECIMAL_TAILS: &[&str] = &[
    "个百分点",
    "百分点",
    "千分点",
    "个基点",
    "亿元",
    "万元",
    "元",
    "倍",
];

fn manual_regexes() -> &'static [Regex] {
    static REGEXES: OnceLock<Vec<Regex>> = OnceLock::new();
    REGEXES.get_or_init(|| {
        MANUAL_PATTERNS
            .iter()
            .map(|pattern| Regex::new(pattern).expect("valid heading manual number pattern"))
            .collect()
    })
}

/// 若第 `index` 条模式在 `text` 行首命中且不是小数保护场景，返回前缀结束字节下标。
fn pattern_match_end(index: usize, text: &str) -> Option<usize> {
    let found = manual_regexes()[index].find(text)?;
    if index == DOTTED_INDEX {
        let rest = text[found.end()..].trim_start();
        let decimal_tail = rest
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_digit() || matches!(ch, '%' | '％' | '‰'))
            || DECIMAL_TAILS.iter().any(|unit| rest.starts_with(unit));
        if decimal_tail {
            return None;
        }
    }
    Some(found.end())
}

/// 剥掉一层行首手写编号，返回剩余切片（不分配字符串）。调用方负责决定是否继续剥。
fn strip_one_manual_prefix(text: &str) -> Option<(&str, ManualNumber)> {
    for index in 0..MANUAL_PATTERNS.len() {
        if let Some(end) = pattern_match_end(index, text) {
            let kind = if index == DIGIT_SPACE_INDEX {
                ManualNumber::DigitSpace
            } else {
                ManualNumber::Number
            };
            return Some((&text[end..], kind));
        }
    }
    None
}

/// 手写标题编号的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ManualNumber {
    /// 中文数字、括号数字、附录、多级点号、`1. ` 等手写编号前缀。
    Number,
    /// 仅命中最后一条「1~3 位数字 + 空白」（如 `1 事项`）的纯数字空格类。
    DigitSpace,
}

/// 循环剥除标题行首手写编号到不动点（最多 8 轮），保留 `3.2个百分点`、`2027 年度` 等数值标题。
pub(crate) fn clean_heading_number(text: &str) -> String {
    let mut current = text;
    for _ in 0..MAX_STRIP_ROUNDS {
        if !has_manual_number(current) {
            break;
        }
        let Some((rest, _)) = strip_one_manual_prefix(current) else {
            break;
        };
        current = rest;
    }
    current.trim().to_string()
}

/// 纯检测：行首是否命中手写编号前缀，返回第一层类别，不修改字符串。
///
/// 判定顺序严格按 `MANUAL_PATTERNS` 下标 `0..=9`：前 9 条（含带小数保护的第 7 条
/// 多级点号）优先判为 `Number`；只有前面都不命中、最后一条 `^\d{1,3}\s+` 命中时
/// 才返回 `DigitSpace`。四位年份（如 `2027 年度`）不满足 `\d{1,3}` 后接空白，不会误判。
/// 注：剥除循环可能连续剥多层（如 `一、（一）标题`），`manual_number` 只报告第一层；
/// `DigitSpace` 判定同样只看第一层（与 Python 用剥后首段是否呈「数字+空白」归类一致：
/// 若第一层是 `一、` 剥掉后是 `1 事项`，Python 首段不以数字开头，仍归普通手写编号）。
pub(crate) fn manual_number(text: &str) -> Option<ManualNumber> {
    strip_one_manual_prefix(text).map(|(_, kind)| kind)
}

/// 是否为手写编号标题的纯检测（只看第一层，不剥除字符串）。
pub(crate) fn has_manual_number(text: &str) -> bool {
    manual_number(text).is_some()
}

/// 代码围栏追踪器：支持反引号 `` ``` `` 与波浪 `~~~`，开围栏长度 >= 3。
///
/// 简化 CommonMark 规则：
/// - 开围栏：行首（允许缩进空白）连续 >= 3 个相同字符；反引号围栏的信息串里不能再含反引号；
/// - 关闭围栏：必须与开围栏同字符、个数不少于开围栏个数，且整行除标记外只剩空白；
/// - `feed` 返回 `true` 表示「本行属于围栏内部或就是开/关围栏标记行，调用方应跳过」
///   （惯用写法：`if tracker.feed(line) { continue; }`）；关闭围栏的那一行也返回 `true`，
///   并随后退出围栏状态。
#[derive(Debug, Default, Clone)]
pub(crate) struct FenceTracker {
    open: Option<(char, usize)>,
}

impl FenceTracker {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn in_fence(&self) -> bool {
        self.open.is_some()
    }

    pub(crate) fn feed(&mut self, line: &str) -> bool {
        let trimmed = line.trim_start();
        let first = trimmed.chars().next();
        match self.open {
            Some((open_ch, open_len)) => {
                let count = trimmed.chars().take_while(|ch| *ch == open_ch).count();
                if count >= open_len {
                    let byte_len = count * open_ch.len_utf8();
                    if trimmed[byte_len..].chars().all(char::is_whitespace) {
                        self.open = None;
                    }
                }
                true
            }
            None => {
                let Some(ch @ ('`' | '~')) = first else {
                    return false;
                };
                let count = trimmed.chars().take_while(|c| *c == ch).count();
                if count < 3 {
                    return false;
                }
                let info = &trimmed[count * ch.len_utf8()..];
                if ch == '`' && info.contains('`') {
                    return false;
                }
                self.open = Some((ch, count));
                true
            }
        }
    }
}

/// 行首围栏的固定三字符记号（``` 或 ~~~），内部容忍行首缩进空白。
pub(crate) fn fence_marker(line: &str) -> Option<&'static str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") {
        Some("```")
    } else if trimmed.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

/// 是否为 Mermaid 开围栏：` ```mermaid ` 或 ` ``` mermaid `（忽略 ASCII 大小写与两侧空白），
/// 与 Python `re.fullmatch(r"```\s*mermaid\s*", line, re.I)` 口径一致。
pub(crate) fn is_mermaid_open(line: &str) -> bool {
    line.trim()
        .strip_prefix("```")
        .is_some_and(|rest| rest.trim().eq_ignore_ascii_case("mermaid"))
}

/// 拆分一行表格单元格：去首尾空白、去首/尾一根竖线后按 `|` 切分，归一 `<br>` 换行。
/// 与导出解析原有 `parse_table_row` 完全一致。
pub(crate) fn parse_table_row(line: &str) -> Vec<String> {
    table_source_cells(line)
        .into_iter()
        .map(|cell| cell.text)
        .collect()
}

/// 表格单元格数量（与 Python `table_cells` 对应）。
pub(crate) fn table_cells(line: &str) -> usize {
    let mut value = line.trim();
    if let Some(rest) = value.strip_prefix('|') {
        value = rest;
    }
    if let Some(rest) = value.strip_suffix('|') {
        value = rest;
    }
    value.split('|').count()
}

/// 是否表格行：含 `|` 且至少两格（不要求首尾竖线，`甲 | 乙` 也算）。
pub(crate) fn is_table_row(line: &str) -> bool {
    line.contains('|') && table_cells(line) >= 2
}

/// GFM 表格分隔行：每格去空白和两端冒号后，至少 3 个 `-`，至少两格。
pub(crate) fn is_table_separator(line: &str) -> bool {
    let cells = parse_table_row(line);
    cells.len() >= 2
        && cells.iter().all(|cell| {
            let value = cell.trim().trim_matches(':');
            value.chars().count() >= 3 && value.chars().all(|ch| ch == '-')
        })
}

/// 仅导入清洗前识别不完整分隔行用的宽松口径：每格至少 1 个 `-`（不强制补满 3 个）。
pub(crate) fn is_loose_table_separator(line: &str) -> bool {
    let cells = parse_table_row(line);
    cells.len() >= 2
        && cells.iter().all(|cell| {
            let value = cell.trim().trim_matches(':');
            !value.is_empty() && value.chars().all(|ch| ch == '-')
        })
}

/// 导入清洗表格补齐流程使用的宽松表格行口径：排除标题、引用和围栏行即可，
/// 不要求立刻凑满两格（窄表/残缺行在后续 `render_table` 里统一对齐列数）。
pub(crate) fn is_loose_table_row(line: &str) -> bool {
    let trimmed = line.trim_start();
    !trimmed.is_empty()
        && trimmed.contains('|')
        && !trimmed.starts_with('#')
        && !trimmed.starts_with('>')
        && !trimmed.starts_with("```")
        && !trimmed.starts_with("~~~")
}

#[derive(Debug)]
struct TableSourceCell {
    text: String,
    /// 两个竖线之间完全没有字符时，沿用 MultiMarkdown 语义：本格并入左格。
    /// 写成竖线、空格、竖线仍是一个普通空白单元格。
    join_left: bool,
}

fn table_source_cells(line: &str) -> Vec<TableSourceCell> {
    let mut value = line.trim();
    if let Some(rest) = value.strip_prefix('|') {
        value = rest;
    }
    if let Some(rest) = value.strip_suffix('|') {
        value = rest;
    }
    value
        .split('|')
        .map(|cell| TableSourceCell {
            text: crate::document::table::normalize_cell_breaks(cell.trim()),
            join_left: cell.is_empty(),
        })
        .collect()
}

#[derive(Debug)]
struct WorkingTableCell {
    row: usize,
    column: usize,
    text: String,
    row_span: usize,
    column_span: usize,
    active: bool,
}

/// 把 MultiMarkdown 风格的横向连续竖线和 ^^ 纵向标记归一化为矩形网格与跨度。
/// 不合法的 ^^ 保留为普通文字，避免手工编辑时静默吞掉内容。
///
/// 前 `header_rows` 行是表头：表头内部可以纵向合并（多行表头的「项目」竖跨两行），
/// 但表头与正文之间不合并——续页要整组重复表头，跨过分界的格子没法切。
pub(crate) fn parse_table_cells(
    source_rows: &[String],
    column_count: usize,
    header_rows: usize,
) -> (Vec<Vec<String>>, Vec<TableSpan>) {
    if source_rows.is_empty() || column_count == 0 {
        return (Vec::new(), Vec::new());
    }

    let row_count = source_rows.len();
    let mut owners: Vec<Vec<Option<usize>>> = vec![vec![None; column_count]; row_count];
    let mut cells: Vec<WorkingTableCell> = Vec::new();

    for (row_index, source) in source_rows.iter().enumerate() {
        let mut slots = table_source_cells(source);
        slots.resize_with(column_count, || TableSourceCell {
            text: String::new(),
            join_left: false,
        });
        slots.truncate(column_count);

        for (column_index, slot) in slots.into_iter().enumerate() {
            if slot.join_left
                && column_index > 0
                && let Some(owner) = owners[row_index][column_index - 1]
                && cells[owner].row == row_index
            {
                cells[owner].column_span += 1;
                owners[row_index][column_index] = Some(owner);
                continue;
            }
            let owner = cells.len();
            cells.push(WorkingTableCell {
                row: row_index,
                column: column_index,
                text: slot.text,
                row_span: 1,
                column_span: 1,
                active: true,
            });
            owners[row_index][column_index] = Some(owner);
        }

        // ^^ 及其右侧连续竖线必须与上方单元格同宽，才能安全纵向合并。
        if row_index > 0 {
            let row_cells = owners[row_index].clone();
            for owner in row_cells.into_iter().flatten() {
                if !cells[owner].active
                    || cells[owner].row != row_index
                    || cells[owner].text != "^^"
                {
                    continue;
                }
                let column = cells[owner].column;
                let column_span = cells[owner].column_span;
                let Some(above) = owners[row_index - 1][column] else {
                    continue;
                };
                let valid = cells[above].active
                    && (cells[above].row < header_rows) == (row_index < header_rows)
                    && cells[above].column == column
                    && cells[above].column_span == column_span
                    && cells[above].row + cells[above].row_span == row_index;
                if !valid {
                    continue;
                }
                cells[above].row_span += 1;
                cells[owner].active = false;
                for slot in owners[row_index].iter_mut().skip(column).take(column_span) {
                    *slot = Some(above);
                }
            }
        }
    }

    let mut rows = vec![vec![String::new(); column_count]; row_count];
    let mut spans = Vec::new();
    for cell in cells.into_iter().filter(|cell| cell.active) {
        rows[cell.row][cell.column] = cell.text;
        if cell.row_span > 1 || cell.column_span > 1 {
            spans.push(TableSpan {
                row: cell.row,
                column: cell.column,
                row_span: cell.row_span,
                column_span: cell.column_span,
            });
        }
    }
    (rows, spans)
}

/// 列表项项目符号后的分隔空白：半角空格、制表符、全角空格。
fn is_bullet_separator_ws(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '　')
}

/// 一行列表项：`1. 内容`（显式序号）或 `- 内容` / `* 内容`（无序号，按它在
/// 这一组里的位次编）。项目符号后支持半角空格、tab、全角空格分隔。
///
/// 公文不分有序无序，两种写法在这里归一成同一种块，往下三端都按设置里的有序
/// 列表样式排。
pub(crate) fn parse_list_item(line: &str) -> Option<(Option<usize>, &str)> {
    if let Some((number, text)) = parse_ordered_item(line) {
        return Some((Some(number), text));
    }
    let rest = line.strip_prefix('-').or_else(|| line.strip_prefix('*'))?;
    if !rest.chars().next().is_some_and(is_bullet_separator_ws) {
        return None;
    }
    Some((None, rest.trim()))
}

/// 标准 Markdown 有序列表项：允许行首最多三个空格，点号后必须有空白
/// （含半角空格、tab、全角空格）。空内容仍返回，编辑器借此识别按第二次回车退出列表的占位行。
pub(crate) fn parse_ordered_item(line: &str) -> Option<(usize, &str)> {
    let leading = line.len() - line.trim_start_matches(' ').len();
    if leading > 3 {
        return None;
    }
    let line = &line[leading..];
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let number = line[..digits].parse().ok()?;
    let rest = line[digits..].strip_prefix('.')?;
    if !rest.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    Some((number, rest.trim_start()))
}

/// 解析 ATX 标题：行首 1..=6 个 `#` 后紧跟 ASCII 空白（与导出 `parse_heading` 一致；
/// 全角空格分隔不算，validator 的六级标题判据另在自检模块处理）。
pub(crate) fn parse_heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    if !(1..=6).contains(&hashes)
        || !line
            .as_bytes()
            .get(hashes)
            .is_some_and(u8::is_ascii_whitespace)
    {
        return None;
    }
    Some((hashes as u8, line[hashes..].trim()))
}

/// Python 口径的官方标记集合（小写英文与中文）：正文/附件、对齐、序号表、文献列表。
pub(crate) const OFFICIAL_MARKERS: &[&str] = &[
    "正文",
    "body",
    "附件",
    "附录",
    "attachment",
    "attachments",
    "appendix",
    "居中",
    "center",
    "居右",
    "右对齐",
    "right",
    "序号表",
    "序号表格",
    "numbered-table",
    "numbered_table",
    "numberedtable",
    "文献列表",
    "参考文献列表",
    "reference-list",
    "reference_list",
    "referencelist",
    "副标题",
    "附标题",
    "subtitle",
];

/// Python 口径的研究报告标记集合（含官方标记全部元素）。
pub(crate) const RESEARCH_MARKERS: &[&str] = &[
    "正文",
    "body",
    "附件",
    "附录",
    "attachment",
    "attachments",
    "appendix",
    "居中",
    "center",
    "居右",
    "右对齐",
    "right",
    "序号表",
    "序号表格",
    "numbered-table",
    "numbered_table",
    "numberedtable",
    "文献列表",
    "参考文献列表",
    "reference-list",
    "reference_list",
    "referencelist",
    "副标题",
    "附标题",
    "subtitle",
    "摘要",
    "abstract",
    "目录",
    "toc",
    "版本变更记录",
    "changelog",
    "version",
    "参考文献",
    "references",
    "bibliography",
    "部分",
    "part",
    "不编号",
    "unnumbered",
    "nonumber",
    "no-number",
    "no_number",
];

/// 提取独占一行的 `<!-- [...] -->` 注释标记名（兼容 `【】`、去首尾空白、英文转小写）。
pub(crate) fn marker_name(line: &str) -> Option<String> {
    let inner = line
        .trim()
        .strip_prefix("<!--")?
        .strip_suffix("-->")?
        .trim()
        .trim_start_matches(['[', '【'])
        .trim_end_matches([']', '】'])
        .trim();
    if inner.is_empty() {
        return None;
    }
    Some(inner.to_ascii_lowercase())
}

/// 识别公文「正文 / 附件（附录）」区段标记，用于重置公文标题计数器。
pub(crate) fn parse_section_marker(line: &str) -> Option<MarkdownSection> {
    match marker_name(line)?.as_str() {
        "正文" | "body" => Some(MarkdownSection::Body),
        "附件" | "附录" | "attachment" | "attachments" | "appendix" => {
            Some(MarkdownSection::Attachment)
        }
        _ => None,
    }
}

/// 识别研究报告的区段标记（与导出 `parse_research_marker` 原口径一致）。
pub(crate) fn parse_research_marker(line: &str) -> Option<ResearchSection> {
    let name = marker_name(line)?;
    if !RESEARCH_MARKERS.contains(&name.as_str()) {
        return None;
    }
    match name.as_str() {
        "摘要" | "abstract" => Some(ResearchSection::Abstract),
        "正文" | "body" => Some(ResearchSection::Body),
        "附录" | "appendix" => Some(ResearchSection::Appendix),
        "附件" | "attachment" | "attachments" => Some(ResearchSection::Attachment),
        "版本变更记录" | "changelog" | "version" => Some(ResearchSection::ChangeLog),
        "参考文献" | "references" | "bibliography" => Some(ResearchSection::References),
        "部分" | "part" => Some(ResearchSection::Part),
        _ => None,
    }
}

/// 是否为官方标记集合中的任一标记（含对齐、序号表与文献列表标记，供行级自检用）。
pub(crate) fn is_official_marker(line: &str) -> bool {
    marker_name(line).is_some_and(|name| OFFICIAL_MARKERS.contains(&name.as_str()))
}

/// 识别文献列表标记 `<!-- [文献列表] -->`（含「参考文献列表」与英文变体）。
/// 只对紧随其后的第一组列表生效，与序号表标记同一套约束。
pub(crate) fn parse_reference_list_marker(line: &str) -> bool {
    crate::mdx::common::markers::is_reference_list(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_heading_number_handles_nested_and_keeps_decimals_and_years() {
        assert_eq!(clean_heading_number("一、事项"), "事项");
        assert_eq!(clean_heading_number("一、（一）标题"), "标题");
        assert_eq!(clean_heading_number("第一章 （二） 1. 事项"), "事项");
        assert_eq!(clean_heading_number("3.2个百分点"), "3.2个百分点");
        assert_eq!(clean_heading_number("3.2 个百分点"), "3.2 个百分点");
        assert_eq!(clean_heading_number("1.5万元"), "1.5万元");
        assert_eq!(clean_heading_number("1.5 万元"), "1.5 万元");
        assert_eq!(clean_heading_number("3.2%"), "3.2%");
        assert_eq!(
            clean_heading_number("2027 年度系统运维经费保障意见"),
            "2027 年度系统运维经费保障意见"
        );
        assert_eq!(clean_heading_number("1.1概述"), "概述");
        assert_eq!(clean_heading_number("第三部分部署"), "部署");
    }

    #[test]
    fn manual_number_classifies_digit_space_and_number_separately() {
        assert_eq!(manual_number("1 事项"), Some(ManualNumber::DigitSpace));
        assert_eq!(manual_number("12　事项"), Some(ManualNumber::DigitSpace));
        assert_eq!(manual_number("123 事项"), Some(ManualNumber::DigitSpace));
        assert_eq!(manual_number("1. 事项"), Some(ManualNumber::Number));
        assert_eq!(manual_number("一、事项"), Some(ManualNumber::Number));
        assert_eq!(manual_number("（一）事项"), Some(ManualNumber::Number));
        assert_eq!(manual_number("（1）事项"), Some(ManualNumber::Number));
        assert_eq!(manual_number("第一章 事项"), Some(ManualNumber::Number));
        assert_eq!(manual_number("1.1概述"), Some(ManualNumber::Number));
        assert_eq!(manual_number("3.2个百分点"), None);
        assert_eq!(manual_number("1.5万元"), None);
        assert_eq!(manual_number("2027 年度工作"), None);
        assert_eq!(manual_number("纯标题"), None);
        assert!(has_manual_number("1 事项"));
        assert!(has_manual_number("一、事项"));
        assert!(!has_manual_number("2027 年度"));
        assert!(!has_manual_number("纯标题"));
        assert_eq!(manual_number("一、（一）标题"), Some(ManualNumber::Number));
    }

    #[test]
    fn fence_tracker_pairs_same_char_and_requires_enough_length() {
        let mut tracker = FenceTracker::new();
        assert!(!tracker.feed("正文"));
        assert!(tracker.feed("```rust"));
        assert!(tracker.feed("不是围栏 ```"));
        // 波浪不能关闭反引号围栏，且关闭行不能带额外文字。
        assert!(tracker.feed("~~~"));
        assert!(tracker.feed("``` 仍带文字"));
        assert!(tracker.feed("``"));
        assert!(tracker.feed("```"));
        assert!(!tracker.feed("关闭后的正文"));

        let mut tilde = FenceTracker::default();
        assert!(tilde.feed("  ~~~~"));
        assert!(tilde.feed("```"));
        assert!(tilde.feed("~~~")); // 不足 4 个波浪，仍在围栏内
        assert!(tilde.feed("~~~~  ")); // 满足长度且只有空白，关闭围栏
        assert!(!tilde.feed("正文"));
    }

    #[test]
    fn fence_tracker_skips_three_tilde_open() {
        let mut tracker = FenceTracker::new();
        assert!(tracker.feed("~~~"));
        assert!(tracker.feed("内容"));
        assert!(tracker.feed("~~~"));
        assert!(!tracker.feed("后续正文"));
        // 反引号信息串含反引号不算开围栏。
        assert!(!tracker.feed("`` ` ``"));
    }

    #[test]
    fn fence_marker_and_mermaid_open_variants() {
        assert_eq!(fence_marker("```rust"), Some("```"));
        assert_eq!(fence_marker("  ```"), Some("```"));
        assert_eq!(fence_marker("~~~"), Some("~~~"));
        assert_eq!(fence_marker("正文"), None);
        assert!(is_mermaid_open("```mermaid"));
        assert!(is_mermaid_open("  ```mermaid  "));
        assert!(is_mermaid_open("``` mermaid"));
        assert!(is_mermaid_open("``` MERMAID "));
        assert!(!is_mermaid_open("````mermaid"));
        assert!(!is_mermaid_open("~~~mermaid"));
        assert!(!is_mermaid_open("```mermaid extra"));
    }

    #[test]
    fn table_predicates_and_cells() {
        assert!(is_table_row("甲 | 乙"));
        assert!(is_table_row("| 甲 | 乙 |"));
        assert!(!is_table_row("| 只有一格 |"));
        assert!(!is_table_row("普通正文"));
        assert!(is_table_separator("| --- | :---: |"));
        assert!(is_table_separator("| ---: | --- |"));
        assert!(!is_table_separator("| -- | --- |"));
        assert!(is_table_separator("--- | ---"));
        assert!(is_loose_table_separator("| - | :--- |"));
        assert!(!is_loose_table_separator("| - | 文字 |"));
        assert_eq!(table_cells("| 甲 | 乙 |"), 2);
        assert_eq!(parse_table_row("| 甲 | 乙 |"), vec!["甲", "乙"]);
        assert!(is_loose_table_row("  | 甲 | 乙 |"));
        assert!(!is_loose_table_row("# 标题 | 备注"));
        assert!(!is_loose_table_row("> 引用 | 文字"));
        assert!(!is_loose_table_row("``` |"));
    }

    #[test]
    fn list_item_whitespace_supports_tab_and_fullwidth_space() {
        assert_eq!(parse_list_item("- 事项"), Some((None, "事项")));
        assert_eq!(parse_list_item("-\t事项"), Some((None, "事项")));
        assert_eq!(parse_list_item("-　事项"), Some((None, "事项")));
        assert_eq!(parse_list_item("* \t 事项"), Some((None, "事项")));
        assert_eq!(parse_list_item("-事项"), None);
        assert_eq!(parse_list_item("- "), Some((None, "")));
        assert_eq!(parse_list_item("3.\t事项"), Some((Some(3), "事项")));
        assert_eq!(parse_ordered_item(" 1.　事项"), Some((1, "事项")));
        assert_eq!(parse_ordered_item("    1. 事项"), None);
        assert_eq!(parse_ordered_item("1.事项"), None);
    }

    #[test]
    fn heading_and_markers_keep_existing_contract() {
        assert_eq!(parse_heading("# 标题"), Some((1, "标题")));
        assert_eq!(parse_heading("###### 标题"), Some((6, "标题")));
        assert_eq!(parse_heading("####### 七级"), None);
        assert_eq!(parse_heading("##标题"), None);
        assert_eq!(parse_heading("##\u{3000}研究背景"), None);
        assert_eq!(
            parse_section_marker("<!-- [附件] -->"),
            Some(MarkdownSection::Attachment)
        );
        assert_eq!(
            parse_section_marker("<!--【正文】-->"),
            Some(MarkdownSection::Body)
        );
        assert_eq!(parse_section_marker("<!-- 居中 -->"), None);
        assert_eq!(
            parse_research_marker("<!-- [版本变更记录] -->"),
            Some(ResearchSection::ChangeLog)
        );
        assert_eq!(
            parse_research_marker("<!-- [附件] -->"),
            Some(ResearchSection::Attachment)
        );
        assert_eq!(
            parse_research_marker("<!-- [附录] -->"),
            Some(ResearchSection::Appendix)
        );
        assert!(is_official_marker("<!-- [序号表] -->"));
        assert!(is_official_marker("<!-- [文献列表] -->"));
        assert!(parse_reference_list_marker("<!-- [文献列表] -->"));
        assert!(parse_reference_list_marker("<!--【参考文献列表】-->"));
        assert!(parse_reference_list_marker("<!-- [REFERENCE-LIST] -->"));
        assert!(parse_reference_list_marker("<!--reference_list-->"));
        assert!(!parse_reference_list_marker("<!-- [参考文献] -->"));
        assert!(is_official_marker("<!-- Center -->"));
        assert!(!is_official_marker("<!-- 摘要 -->"));
        assert!(RESEARCH_MARKERS.contains(&"摘要"));
        assert!(RESEARCH_MARKERS.len() > OFFICIAL_MARKERS.len());
    }

    #[test]
    fn parse_table_cells_preserves_merge_semantics() {
        let rows = vec!["| 甲 || 乙 |".to_string(), "| ^^ || 丙 |".to_string()];
        let (grid, spans) = parse_table_cells(&rows, 3, 1);
        assert_eq!(grid[0][0], "甲");
        assert_eq!(grid[1][2], "丙");
        assert!(
            spans
                .iter()
                .any(|s| s.row == 0 && s.column == 0 && s.column_span == 2)
        );
    }
}
