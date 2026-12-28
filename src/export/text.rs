//! 文本工具：表格列、中文数字、引号归一、内联段与附件名。
//!
//! 由 src/export/mod.rs 拆分而来：本文件是模块 `export::text`，与其它子模块共享
//! `export` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use super::docx;
use super::table;
use crate::export::{ColumnAlign, MarkdownBlock, MarkdownSection, TableSpan};
use regex::Regex;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

/// 表格的一列在版心中所占的比例，以及它的对齐方式。界面预览据此复用导出器的
/// 智能列宽，保证预览里的列宽、对齐与导出的 Word 表格一致。
pub(crate) struct TableColumn {
    /// 占版心宽度的比例，各列相加为 1。
    pub(crate) fraction: f32,
    /// 导出时的列宽（twip）：居中格的压缩、换行按它判定，预览与导出同一口径。
    pub(crate) twips: usize,
    pub(crate) alignment: table::ColumnAlignment,
}

pub(crate) fn table_columns(
    rows: &[Vec<String>],
    aligns: &[ColumnAlign],
    spans: &[TableSpan],
    header_rows: usize,
) -> Vec<TableColumn> {
    let (grid, alignments) = table::to_docx_grid(
        rows,
        aligns,
        spans,
        header_rows,
        docx::TABLE_CONTENT_WIDTH_TWIPS,
        docx::TABLE_SIZE * 10,
    );
    let total = grid.iter().sum::<usize>().max(1) as f32;
    grid.iter()
        .enumerate()
        .map(|(index, width)| TableColumn {
            fraction: *width as f32 / total,
            twips: *width,
            alignment: alignments
                .get(index)
                .copied()
                .unwrap_or(table::ColumnAlignment::Left),
        })
        .collect()
}

pub(crate) fn number_to_chinese(number: usize) -> String {
    // 公文序号 0 保持原「空串」口径；其余走统一 cn_num（>=100 输出规范汉字而非阿拉伯数字）。
    crate::cn_num::to_cn_ordinal(number as u64).unwrap_or_default()
}

/// 研究报告行内公式 `$...$` 在文本里的字节范围（含两侧 `$`），按出现顺序。
///
/// 词法与 mdx 的行内解析一致：`\$` 是字面 `$`；结对要求内容非空、不含换行、
/// 不含 `$`；行内的 `$$` 不结对，两个字符都算普通文字（mdx 里 `$$` 只有整行
/// 才是独立公式）。行内代码与 mdx 一样按最左匹配先占住位置，里面的 `$` 是字面
/// ——讲写法时写的 `` `$E=mc^2$` `` 不排成公式。`$`、`\`、反引号都是 ASCII，
/// 按字节扫不会切进 UTF-8 序列内部。
pub(crate) fn inline_math_spans(text: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'$') {
            i += 2;
            continue;
        }
        if bytes[i] == b'`'
            && let Some(len) = text[i + 1..]
                .find(['`', '\n'])
                .filter(|&len| len > 0 && bytes[i + 1 + len] == b'`')
        {
            i += len + 2;
            continue;
        }
        if bytes[i] != b'$' {
            i += 1;
            continue;
        }
        if bytes.get(i + 1) == Some(&b'$') {
            i += 2;
            continue;
        }
        // 找下一个未转义的 `$` 做闭合一侧。
        let mut j = i + 1;
        let close = loop {
            match bytes.get(j) {
                None => break None,
                Some(b'\\') if bytes.get(j + 1) == Some(&b'$') => j += 2,
                Some(b'$') => break Some(j),
                Some(_) => j += 1,
            }
        };
        match close {
            Some(close) if close > i + 1 && !text[i + 1..close].contains(['$', '\n']) => {
                spans.push(i..close + 1);
                i = close + 1;
            }
            _ => i += 1,
        }
    }
    spans
}

pub(crate) fn plain_text(text: &str) -> String {
    inline_segments(text)
        .into_iter()
        .map(|segment| segment.text)
        .collect()
}

/// 把正文中的直引号、方向错误或风格混杂的引号统一为正确配对的中文引号。
/// 导出时本来就会做一遍；起草页「格式 → 规范引号」把它提到源码上，
/// 好让编辑区看到的和导出结果一致。
pub(crate) fn normalize_chinese_quotes(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut double_open = true;
    let mut single_open = true;
    let chars = text.chars().collect::<Vec<_>>();
    for (index, ch) in chars.iter().copied().enumerate() {
        if matches!(ch, '"' | '＂' | '“' | '”' | '„' | '‟' | '「' | '」') {
            output.push(if double_open { '“' } else { '”' });
            double_open = !double_open;
        } else if matches!(ch, '\'' | '＇' | '‘' | '’' | '‚' | '‛' | '『' | '』') {
            let apostrophe = index > 0
                && index + 1 < chars.len()
                && chars[index - 1].is_ascii_alphanumeric()
                && chars[index + 1].is_ascii_alphanumeric();
            if apostrophe {
                output.push('’');
            } else {
                output.push(if single_open { '‘' } else { '’' });
                single_open = !single_open;
            }
        } else {
            output.push(ch);
        }
    }
    output
}

pub(crate) fn parenthesized_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut outer_start = None;
    for (index, ch) in text.char_indices() {
        let expected = match ch {
            '（' => Some('）'),
            '(' => Some(')'),
            '【' => Some('】'),
            _ => None,
        };
        if let Some(expected) = expected {
            if stack.is_empty() {
                outer_start = Some(index);
            }
            stack.push((expected, index));
            continue;
        }
        if matches!(ch, '）' | ')' | '】') {
            if stack.last().is_some_and(|(expected, _)| *expected == ch) {
                stack.pop();
                if stack.is_empty()
                    && let Some(start) = outer_start.take()
                {
                    ranges.push((start, index + ch.len_utf8()));
                }
            } else {
                // 错配或孤立的右括号不参与字体切换；正在解析的外层也作废。
                stack.clear();
                outer_start = None;
            }
        }
    }
    ranges
}

/// 整行可见文字（已归一引号与中文语境半角标点）是否只由完整括号与空白组成。
/// 例如 `（此页无正文）`、`（甲）（乙）` 返回 true；`正文（附注）`、
/// `（附注）。` 返回 false。用于区分「括号单独成行」与「正文中的括号」。
pub(crate) fn parenthesized_only_line(visible: &str) -> bool {
    let trimmed = visible.trim();
    if trimmed.is_empty() {
        return false;
    }
    let ranges = parenthesized_ranges(trimmed);
    if ranges.is_empty() {
        return false;
    }
    let mut at = 0usize;
    for (start, end) in ranges {
        if trimmed[at..start].chars().any(|ch| !ch.is_whitespace()) {
            return false;
        }
        at = end;
    }
    !trimmed[at..].chars().any(|ch| !ch.is_whitespace())
}

/// 整行原文（可含 Markdown 强调、花脸稿哨兵）是否只由完整括号组成，
/// 与 [`inline_segments`] 看的是同一份可见文字。
pub(crate) fn line_is_parenthesized_only(text: &str) -> bool {
    let visible: String = inline_atoms(text).iter().map(|atom| atom.ch).collect();
    parenthesized_only_line(&visible)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InlineSegment {
    pub(crate) text: String,
    pub(crate) bold: bool,
    /// `*…*` 或 `_…_` 强调：公文排版排楷体，不排斜体，字号随正文。
    pub(crate) kai: bool,
    pub(crate) parenthesized: bool,
}

// ── 花脸稿标记 ──────────────────────────────────────────────────────────────
//
// 增删用 Unicode 私用区的哨兵字符包起来，而不是另造一套 Markdown 语法：公文
// 正文里不可能出现这些码位，也就不会跟 `**`、括号、表格竖线抢解析；更要紧的是
// 它们在 `inline_segments` 之前就被剥掉，那套加粗/括号状态机一行都不用动。
//
// 没有哨兵的正常文档走的是同一条路，切出来就是一整块 `Same`，导出结果与从前
// 逐字节一致。

/// 删除段起始。
pub(crate) const REDLINE_DEL_OPEN: char = '\u{E000}';
/// 删除段结束。
pub(crate) const REDLINE_DEL_CLOSE: char = '\u{E001}';
/// 新增段起始。
pub(crate) const REDLINE_ADD_OPEN: char = '\u{E002}';
/// 新增段结束。
pub(crate) const REDLINE_ADD_CLOSE: char = '\u{E003}';

/// 一段文字在花脸稿里的身份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedlineKind {
    /// 未改动，照常排。
    Same,
    /// 旧稿删掉的，画波浪线。
    Deleted,
    /// 新稿加上的，套方框。
    Added,
}

/// 一块同类文字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RedlineChunk {
    pub(crate) kind: RedlineKind,
    pub(crate) text: String,
}

/// 用哨兵把一行切成若干块。没有哨兵时返回整行一块 `Same`。
///
/// 容错取"就近闭合"：遇到未配对的收尾哨兵就当普通结束，遇到没闭合的起始哨兵
/// 就一直标到行尾。花脸稿是程序生成的，正常不会出现这种情况，但宁可排得难看
/// 也不能把哨兵字符原样印到纸上。
pub(crate) fn redline_chunks(text: &str) -> Vec<RedlineChunk> {
    if !text.contains([
        REDLINE_DEL_OPEN,
        REDLINE_DEL_CLOSE,
        REDLINE_ADD_OPEN,
        REDLINE_ADD_CLOSE,
    ]) {
        return vec![RedlineChunk {
            kind: RedlineKind::Same,
            text: text.to_string(),
        }];
    }

    let mut chunks = Vec::new();
    let mut buffer = String::new();
    let mut kind = RedlineKind::Same;
    let flush = |chunks: &mut Vec<RedlineChunk>, buffer: &mut String, kind: RedlineKind| {
        if !buffer.is_empty() {
            chunks.push(RedlineChunk {
                kind,
                text: std::mem::take(buffer),
            });
        }
    };
    for ch in text.chars() {
        match ch {
            REDLINE_DEL_OPEN => {
                flush(&mut chunks, &mut buffer, kind);
                kind = RedlineKind::Deleted;
            }
            REDLINE_ADD_OPEN => {
                flush(&mut chunks, &mut buffer, kind);
                kind = RedlineKind::Added;
            }
            REDLINE_DEL_CLOSE | REDLINE_ADD_CLOSE => {
                flush(&mut chunks, &mut buffer, kind);
                kind = RedlineKind::Same;
            }
            _ => buffer.push(ch),
        }
    }
    flush(&mut chunks, &mut buffer, kind);
    chunks
}

/// 把一段文字包成删除标记。
pub(crate) fn mark_deleted(text: &str) -> String {
    format!("{REDLINE_DEL_OPEN}{text}{REDLINE_DEL_CLOSE}")
}

/// 把一段文字包成新增标记。
pub(crate) fn mark_added(text: &str) -> String {
    format!("{REDLINE_ADD_OPEN}{text}{REDLINE_ADD_CLOSE}")
}

/// 整段文字是否恰好是一种花脸稿块（删除或新增）：标题等整块增删时，
/// 导出侧据此把自动编号也包进同一标记（方案规则 8：新增标题含编号加框）。
pub(crate) fn whole_chunk_kind(text: &str) -> Option<RedlineKind> {
    let chunks = redline_chunks(text);
    let kind = chunks.first()?.kind;
    chunks
        .iter()
        .all(|chunk| chunk.kind == kind)
        .then_some(kind)
}

/// 是不是花脸稿哨兵。各渲染路径用它做兜底过滤。
pub(crate) fn is_redline_sentinel(ch: char) -> bool {
    matches!(
        ch,
        REDLINE_DEL_OPEN | REDLINE_DEL_CLOSE | REDLINE_ADD_OPEN | REDLINE_ADD_CLOSE
    )
}

/// 去掉全部哨兵，还原成干净文本。导出 Markdown 或做标题提取时用。
pub(crate) fn strip_redline(text: &str) -> String {
    text.replace(
        [
            REDLINE_DEL_OPEN,
            REDLINE_DEL_CLOSE,
            REDLINE_ADD_OPEN,
            REDLINE_ADD_CLOSE,
        ],
        "",
    )
}

/// 把带哨兵的文本按「纯文本行」切片：返回的每行仍带哨兵，各行的纯文本拼接
/// 等于输入的纯文本。`lines` 是调用方按纯文本算好的行（如标题排布方案），
/// 哨兵附着在紧随其后的那一行上（行边界处的哨兵归下一行）。
///
/// 标题排布（如按 jieba 断行）在纯文本上计算，标记却可能跨过断行点；标题
/// 的 `\\` 换行不能落在 `\GwDel` / `\GwAdd` 内部，所以先按行切开再逐行注宏。
pub(crate) fn redline_slice_lines(text: &str, lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = lines.iter().map(|_| String::new()).collect();
    let mut plain_seen = 0usize; // 已消费的纯文本字符数
    let mut line_index = 0usize;
    for ch in text.chars() {
        if is_redline_sentinel(ch) {
            // 边界处的哨兵归下一行。
            let current_len = lines.get(line_index).map_or(0, |line| line.chars().count());
            let at_boundary = plain_seen == current_len && line_index + 1 < lines.len();
            let target = if at_boundary {
                line_index + 1
            } else {
                line_index.min(lines.len().saturating_sub(1))
            };
            out[target].push(ch);
            continue;
        }
        // 推进到包含这个纯文本字符的行。
        while line_index + 1 < lines.len() && plain_seen >= lines[line_index].chars().count() {
            line_index += 1;
            plain_seen = 0;
        }
        out[line_index].push(ch);
        plain_seen += 1;
    }
    balance_line_marks(&mut out);
    out
}

/// 标题的 `\\` 换行不能落在 `\GwDel` / `\GwAdd` 内部：跨行的标注在行尾
/// 补闭合哨兵、下一行行首补对应的开启哨兵，每行各自成对。
pub(crate) fn balance_line_marks(lines: &mut [String]) {
    let close_of = |open: char| -> char {
        match open {
            REDLINE_DEL_OPEN => REDLINE_DEL_CLOSE,
            _ => REDLINE_ADD_CLOSE,
        }
    };
    let mut carry: Option<char> = None;
    for line in lines.iter_mut() {
        if let Some(open) = carry.take() {
            line.insert(0, open);
        }
        let mut open: Option<char> = None;
        for ch in line.chars() {
            match ch {
                REDLINE_DEL_OPEN | REDLINE_ADD_OPEN => open = Some(ch),
                REDLINE_DEL_CLOSE | REDLINE_ADD_CLOSE => open = None,
                _ => {}
            }
        }
        if let Some(open) = open {
            line.push(close_of(open));
            carry = Some(open);
        }
    }
}

#[derive(Debug)]
struct InlineAtom {
    source: Range<usize>,
    ch: char,
    bold: bool,
    kai: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineMarker {
    BoldStar,
    BoldUnderscore,
    KaiStar,
    KaiUnderscore,
}

fn escaped_at(text: &str, index: usize) -> bool {
    text[..index]
        .chars()
        .rev()
        .take_while(|ch| *ch == '\\')
        .count()
        % 2
        == 1
}

/// 强调配对用的保护区：soft 为代码、公式、网址/邮箱，hard 为展开后的行内脚注〔注：…〕。
/// soft 内的定界符不作配对，区间也不得半跨保护区；完整包住一段 soft 保护区允许，但若其中
/// 含字面 * / _（如 $a*b$）会与研究报告解析器外层匹配规则分歧，同样按字面处理。
/// hard 脚注按 PDF/Word 先切脚注的行为绝不允许强调跨过或包住。
struct DelimiterProtection {
    soft: Vec<Range<usize>>,
    hard: Vec<Range<usize>>,
}

fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

fn in_ranges(ranges: &[Range<usize>], pos: usize) -> bool {
    ranges
        .iter()
        .any(|range| range.start <= pos && pos < range.end)
}

fn delimiter_protection(text: &str) -> DelimiterProtection {
    let mut soft = inline_code_ranges(text);
    soft.extend(inline_math_spans(text));
    soft.extend(url_email_ranges(text));
    // 标点/转义规则认定的文件名、磁盘路径、文号等也必须躲开强调配对：否则
    // `详见报告_重点_.docx`、`D:\材料_重点_\报告.docx` 的下划线会被当定界符吃掉。
    soft.extend(file_path_ranges(text));
    DelimiterProtection {
        soft: merge_ranges(soft),
        hard: merge_ranges(footnote_ranges(text)),
    }
}

/// 磁盘路径与带扩展名的文件名（不包含纯数字小数/百分号，如 `**1.5**`、`**3.5%**`）。
/// 与标点规则共用“路径/文件名内不规整”的思路，但只保护真正带标记风险的字面 token。
fn file_path_ranges(text: &str) -> Vec<Range<usize>> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            r"(?i)[A-Z]:[\\/][^，。；：！？、\n]*",
            r"\\\\[^\\\s，。；：！？、\n]+\\[^，。；：！？、\n]*",
            r"(?i)[^\s，。；：！？、]+\.[A-Za-z][A-Za-z0-9]{0,7}\b",
            r"[^\s，。；：！？、]+\.(?:中国|公司|网络|文档|表格|演示|图片|压缩包)",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("路径/文件名正则必须合法"))
        .collect()
    });
    let mut ranges = Vec::new();
    for pattern in patterns {
        ranges.extend(pattern.find_iter(text).map(|found| found.range()));
    }
    // 文件名正则会把紧贴的 `*` / `_` 一并吞进来（如 `**报告**.docx`），两端这些字符
    // 本来就是强调定界符候选，先剥掉，保护区只保留 token 本身。
    let mut out = Vec::new();
    for range in ranges {
        let mut start = range.start;
        let mut end = range.end;
        while start < end && matches!(text.as_bytes()[start], b'*' | b'_') {
            start += 1;
        }
        while end > start && matches!(text.as_bytes()[end - 1], b'*' | b'_') {
            end -= 1;
        }
        // `.docx` 结尾的普通词若只含一个分隔点则是真正的文件名；数字小数已被正则第一字母约束排除。
        if start < end {
            out.push(start..end);
        }
    }
    merge_ranges(out)
}
/// 展开后的行内脚注 `〔注：…〕` 区间（含两侧括号），未闭合的不保护。
fn footnote_ranges(text: &str) -> Vec<Range<usize>> {
    const OPEN: &str = "〔注：";
    const CLOSE: &str = "〕";
    let mut ranges = Vec::new();
    let mut cursor = 0usize;
    while let Some(offset) = text[cursor..].find(OPEN) {
        let start = cursor + offset;
        let content_start = start + OPEN.len();
        let Some(close_offset) = text[content_start..].find(CLOSE) else {
            break;
        };
        let end = content_start + close_offset + CLOSE.len();
        ranges.push(start..end);
        cursor = end;
    }
    ranges
}

fn inline_code_ranges(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'`' || escaped_at(text, index) {
            index += 1;
            continue;
        }
        let start = index;
        let mut ticks = 0usize;
        while index < bytes.len() && bytes[index] == b'`' {
            ticks += 1;
            index += 1;
        }
        if ticks > 3 {
            continue;
        }
        let marker = "`".repeat(ticks);
        if let Some(offset) = text[index..].find(&marker) {
            let end = index + offset + ticks;
            ranges.push(start..end);
            index = end;
        }
    }
    ranges
}

/// 网址、裸域名与邮箱区间。刻意不取文件名、小数点扩展名与磁盘路径那几条正则，
/// 避免 `**1.5**`、`增长率**3.5%**` 的开闭定界符被当成扩展名的一部分罩住。
fn url_email_ranges(text: &str) -> Vec<Range<usize>> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            r"(?i)(?:https?|ftp|file)://[^\s，。；：！？、）】》”’]+",
            r"(?i)www\.[^\s，。；：！？、）】》”’]+",
            r"(?i)[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}",
            r"(?i)(?:[a-z0-9-]+\.)+(?:com|cn|net|org|gov|edu|io|ai|info|top|xyz)\b",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("网址邮箱正则必须合法"))
        .collect()
    });
    let mut ranges = Vec::new();
    for pattern in patterns {
        ranges.extend(pattern.find_iter(text).map(|found| found.range()));
    }
    merge_ranges(ranges)
}

/// 标点与引号样式规整用的保护区仍沿用完整规则（路径、文件名、文号等不动标点）。
fn inline_style_protected_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = crate::punctuation::protected_ranges(text);
    ranges.extend(inline_math_spans(text));
    ranges
}

fn marker_protected(protected: &[Range<usize>], index: usize) -> bool {
    in_ranges(protected, index)
}

fn position_protected(protection: &DelimiterProtection, index: usize) -> bool {
    in_ranges(&protection.soft, index) || in_ranges(&protection.hard, index)
}

/// 强调内容里至少有一个非空白、非 `*`/`_` 的实字，避免把标记本身当内容配成空对。
fn inner_has_content(inner: &str) -> bool {
    inner
        .chars()
        .any(|ch| !ch.is_whitespace() && !matches!(ch, '*' | '_'))
}

/// 定界符本身不在保护区内；不跨越 hard 脚注；不与 soft 保护区部分交叉，也不包住
/// 内部自带字面 * / _ 的 soft 保护区（与研究报告解析器的外层匹配能力对齐）。
fn pair_crosses_protected(
    text: &str,
    protection: &DelimiterProtection,
    start: usize,
    end: usize,
    width: usize,
) -> bool {
    for index in (start..start + width).chain(end - width..end) {
        if position_protected(protection, index) {
            return true;
        }
    }
    if protection
        .hard
        .iter()
        .any(|range| range.start < end && start < range.end)
    {
        return true;
    }
    protection.soft.iter().any(|range| {
        let overlaps = range.start < end && start < range.end;
        if !overlaps {
            return false;
        }
        if !(start <= range.start && range.end <= end) {
            return true;
        }
        // 完整包住：仅当保护区内部没有字面强调标记时允许。
        range.end <= text.len() && text[range.clone()].contains(['*', '_'])
    })
}
#[derive(Debug, Clone, Copy)]
struct PairedDelimiter {
    open: usize,
    close: usize,
    width: usize,
    kind: InlineMarker,
}

fn inner_nonspace(inner: &str) -> bool {
    inner.chars().next().is_none_or(|ch| !ch.is_whitespace())
        && inner
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_whitespace())
}

/// 一种标记的连续活字节段。相邻的多个同种标记要当作一整段来配对：
/// 闭段可以先用掉左边几颗闭合前一个强调，再把右边剩下的开给后一个强调
/// （`**重点***强调*`、`**甲****乙**`、`*第一**第二*` 都是这种接缝）。
struct MarkerRun {
    lo: usize,
    hi: usize,
    can_open: bool,
    can_close: bool,
    /// 单个 `*` / `_` 夹在 ASCII 字母数字之间：乘号或变量名的一部分。它既不作
    /// 定界符，也要截断此前同种的开标记（`这是_snake_case_变量` 整段字面）。
    intraword: bool,
}

fn marker_runs(text: &str, protection: &DelimiterProtection, marker: u8) -> Vec<MarkerRun> {
    let bytes = text.as_bytes();
    let mchar = marker as char;
    let mut runs = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] != marker {
            index += 1;
            continue;
        }
        let lo = index;
        while index < bytes.len() && bytes[index] == marker {
            index += 1;
        }
        let hi = index;
        // 一段连着的同种标记只要有一颗被转义，整段都不是活的强调定界符
        //（`\**不加粗\**` 不能只拿没转义的那一颗去配另一颗）。
        if (lo..hi).any(|at| escaped_at(text, at) || position_protected(protection, at)) {
            continue;
        }
        let mut intraword = false;
        // 单个 `*` / `_` 夹在 ASCII 字母数字之间是乘号或变量名的一部分；成对写出的
        // `a**b**c` / `__重点__` 仍是正常的加粗，不受这一条限制。
        if hi - lo == 1 {
            let before = text[..lo].chars().next_back();
            let after = text[hi..].chars().next();
            intraword = before.is_some_and(|ch| ch.is_ascii_alphanumeric())
                && after.is_some_and(|ch| ch.is_ascii_alphanumeric());
        }
        let before = text[..lo].chars().next_back();
        let after = text[hi..].chars().next();
        let can_open = !intraword && after.is_some_and(|ch| !ch.is_whitespace() && ch != mchar);
        let can_close = !intraword && before.is_some_and(|ch| !ch.is_whitespace() && ch != mchar);
        runs.push(MarkerRun {
            lo,
            hi,
            can_open,
            can_close,
            intraword,
        });
    }
    runs
}

/// 同一种标记的配对结果。开标记栈保证同种标记的区间互不交叉；返回 None 表示
/// 出现「闭合段吃不完 / 开标记被半吃」的不对称写法（如 `***要点**`、`*重点**`），
/// 此时整种标记都按字面印出，不做局部拆配。
fn resolve_marker_pairs(
    text: &str,
    protection: &DelimiterProtection,
    marker: u8,
    bold_kind: InlineMarker,
    kai_kind: InlineMarker,
) -> Option<Vec<PairedDelimiter>> {
    let runs = marker_runs(text, protection, marker);
    // (剩余开标记右边界, 是否已经参与过配对；纯开未关的整段标记不算不对称)
    let mut stack: Vec<(usize, usize, bool)> = Vec::new();
    let mut pairs: Vec<PairedDelimiter> = Vec::new();
    let mut invalid = false;
    for run in runs {
        if run.intraword {
            // 乘号/变量名内的孤立标记不参与配对，同时截断跨它的同种开标记。
            stack.clear();
            continue;
        }
        let mut remaining = run.hi - run.lo;
        let mut remaining_lo = run.lo;
        let mut consumed_any = false;
        if run.can_close && remaining > 0 {
            while remaining > 0 {
                let Some(&(o_lo, o_hi, o_partial)) = stack.last() else {
                    break;
                };
                let o_rem = o_hi - o_lo;
                if o_rem == 0 {
                    stack.pop();
                    continue;
                }
                // 三段以上同种标记先收里面那颗（三重得到外层加粗 + 内层楷体），
                // 偶数段一次收两颗；开闭都可为奇可偶，不能再要求两边同奇偶。
                let width = if o_rem % 2 == 1 && remaining % 2 == 1 {
                    1
                } else if o_rem >= 2 && remaining >= 2 {
                    2
                } else {
                    1
                };
                let open_pos = o_hi - width;
                let close_pos = remaining_lo;
                let inner = &text[o_hi..close_pos];
                let span_start = open_pos;
                let span_end = close_pos + width;
                let ok = close_pos > o_hi
                    && inner_has_content(inner)
                    && inner_nonspace(inner)
                    && !pair_crosses_protected(text, protection, span_start, span_end, width);
                if !ok {
                    break;
                }
                pairs.push(PairedDelimiter {
                    open: open_pos,
                    close: close_pos,
                    width,
                    kind: if width == 2 { bold_kind } else { kai_kind },
                });
                if let Some(last) = stack.last_mut() {
                    last.1 -= width;
                    if last.1 > last.0 {
                        last.2 = true;
                    } else {
                        let _ = o_partial;
                        stack.pop();
                    }
                }
                remaining -= width;
                remaining_lo += width;
                consumed_any = true;
            }
        }
        if remaining > 0 {
            if run.can_open {
                // 闭段用剩的右侧标记才是新开标记；纯开标记整段压栈。
                stack.push((remaining_lo, run.hi, consumed_any));
            } else if consumed_any {
                // 闭段多出无法再开的标记（如 `*重点**` 最后多出的一颗），整组字面。
                invalid = true;
            }
        }
    }
    if invalid || stack.iter().any(|&(_, _, partial)| partial) {
        return None;
    }
    Some(pairs)
}

/// 两组区间（各自内部已不交叉）之间是否存在严格交叉。用最小堆扫一遍：
/// 对按起点升序处理的区间，只要仍在活动的更早区间中「最小终点」严格小于
/// 当前终点，就出现 start₁ < start₂ < end₁ < end₂。
fn ranges_cross_each_other(a: &[PairedDelimiter], b: &[PairedDelimiter]) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let mut intervals: Vec<(usize, usize)> = a
        .iter()
        .chain(b.iter())
        .map(|pair| (pair.open, pair.close + pair.width))
        .collect();
    intervals.sort_unstable_by(|x, y| x.0.cmp(&y.0).then(y.1.cmp(&x.1)));
    let mut active: std::collections::BinaryHeap<std::cmp::Reverse<usize>> =
        std::collections::BinaryHeap::new();
    for (start, end) in intervals {
        while active
            .peek()
            .is_some_and(|&std::cmp::Reverse(e)| e <= start)
        {
            active.pop();
        }
        if active.peek().is_some_and(|&std::cmp::Reverse(e)| e < end) {
            return true;
        }
        active.push(std::cmp::Reverse(end));
    }
    false
}

fn paired_delimiters(text: &str, protection: &DelimiterProtection) -> Vec<PairedDelimiter> {
    let mut out: Vec<PairedDelimiter> = Vec::new();
    // 星号先配、下划线后配。两者交叉（如 `*a _b* c_`）时保留先配的星号，
    // 不再让后一种把前面已经成形的区间劈开。
    for (marker, bold_kind, kai_kind) in [
        (b'*', InlineMarker::BoldStar, InlineMarker::KaiStar),
        (
            b'_',
            InlineMarker::BoldUnderscore,
            InlineMarker::KaiUnderscore,
        ),
    ] {
        let Some(found) = resolve_marker_pairs(text, protection, marker, bold_kind, kai_kind)
        else {
            continue;
        };
        if ranges_cross_each_other(&out, &found) {
            continue;
        }
        out.extend(found);
    }
    out.sort_by_key(|pair| pair.open);
    out
}

/// 生效的强调区间（含定界符的字节范围）及是否加粗。供清洗合并相邻同种强调
/// 只在解析器确认过的真实强调段里动手，不靠正则猜星号。
pub(crate) fn emphasis_spans(text: &str) -> Vec<(Range<usize>, bool)> {
    let protection = delimiter_protection(text);
    paired_delimiters(text, &protection)
        .into_iter()
        .map(|pair| {
            (
                pair.open..pair.close + pair.width,
                matches!(
                    pair.kind,
                    InlineMarker::BoldStar | InlineMarker::BoldUnderscore
                ),
            )
        })
        .collect()
}

fn inline_protected_ranges(text: &str) -> Vec<Range<usize>> {
    inline_style_protected_ranges(text)
}

/// 把行内 Markdown 转成逐个可见字符；每个字符同时保留输入中的来源字节范围。
fn inline_atoms(text: &str) -> Vec<InlineAtom> {
    let protection = delimiter_protection(text);
    let pairs = paired_delimiters(text, &protection);
    let mut delimiter_widths = HashMap::with_capacity(pairs.len() * 2);
    let mut bold_ranges: Vec<Range<usize>> = Vec::new();
    let mut kai_ranges: Vec<Range<usize>> = Vec::new();
    for pair in &pairs {
        delimiter_widths.insert(pair.open, pair.width);
        delimiter_widths.insert(pair.close, pair.width);
        let content = (pair.open + pair.width)..pair.close;
        if content.start < content.end {
            match pair.kind {
                InlineMarker::BoldStar | InlineMarker::BoldUnderscore => bold_ranges.push(content),
                InlineMarker::KaiStar | InlineMarker::KaiUnderscore => kai_ranges.push(content),
            }
        }
    }
    // 按内容区间起止事件累计覆盖面：同种标记嵌套（如四星号拆出的两层加粗）不会
    // 翻转两次抵消，也不用给每个可见字线性扫全部区间（长段多强调时是 O(N²)）。
    fn events(ranges: &[Range<usize>]) -> Vec<(usize, i32)> {
        let mut out = Vec::with_capacity(ranges.len() * 2);
        for range in ranges {
            out.push((range.start, 1));
            out.push((range.end, -1));
        }
        out.sort_unstable_by_key(|&(at, _)| at);
        out
    }
    let bold_events = events(&bold_ranges);
    let kai_events = events(&kai_ranges);
    let mut bold_next = 0usize;
    let mut kai_next = 0usize;
    let mut bold_depth = 0i32;
    let mut kai_depth = 0i32;
    let protected_ranges = inline_protected_ranges(text);
    let mut atoms = Vec::new();
    let mut index = 0usize;
    while index < text.len() {
        if let Some(width) = delimiter_widths.get(&index) {
            index += width;
            continue;
        }

        let Some(ch) = text[index..].chars().next() else {
            break;
        };
        if ch == '`' && !escaped_at(text, index) {
            index += ch.len_utf8();
            continue;
        }
        if is_redline_sentinel(ch) {
            index += ch.len_utf8();
            continue;
        }
        while bold_next < bold_events.len() && bold_events[bold_next].0 <= index {
            bold_depth += bold_events[bold_next].1;
            bold_next += 1;
        }
        while kai_next < kai_events.len() && kai_events[kai_next].0 <= index {
            kai_depth += kai_events[kai_next].1;
            kai_next += 1;
        }
        let bold = bold_depth > 0;
        let kai = kai_depth > 0;
        if ch == '\\'
            && let Some(next) = text[index + ch.len_utf8()..].chars().next()
            && next.is_ascii_punctuation()
        {
            let end = index + ch.len_utf8() + next.len_utf8();
            atoms.push(InlineAtom {
                source: index..end,
                ch: next,
                bold,
                kai,
            });
            index = end;
            continue;
        }

        let end = index + ch.len_utf8();
        atoms.push(InlineAtom {
            source: index..end,
            ch,
            bold,
            kai,
        });
        index = end;
    }

    // 引号与中文语境半角标点都是「一进一出」，处理后仍可沿用每个 atom 的来源
    // 范围。代码、公式、公文引用里的字符保持原样。
    let protected = atoms
        .iter()
        .map(|atom| marker_protected(&protected_ranges, atom.source.start))
        .collect::<Vec<_>>();
    let original = atoms.iter().map(|atom| atom.ch).collect::<Vec<_>>();
    let visible = original.iter().collect::<String>();
    let quoted = normalize_chinese_quotes(&visible)
        .chars()
        .collect::<Vec<_>>();
    let styled = crate::punctuation::style_chars(&quoted, &protected);
    for (index, atom) in atoms.iter_mut().enumerate() {
        atom.ch = if protected[index] {
            original[index]
        } else {
            styled[index]
        };
    }
    atoms
}
/// 解析正文行内 Markdown：保留加粗语义、反斜杠转义，同时叠加括号字体规则。
/// 显示文本与字符来源映射共用 `inline_atoms`，不会各算一遍。
pub(crate) fn inline_segments(text: &str) -> Vec<InlineSegment> {
    let atoms = inline_atoms(text);
    let visible = atoms.iter().map(|atom| atom.ch).collect::<String>();
    let paren_ranges = parenthesized_ranges(&visible);
    let mut segments: Vec<InlineSegment> = Vec::new();
    let mut visible_byte = 0usize;
    for atom in atoms {
        let parenthesized = paren_ranges
            .iter()
            .any(|(start, end)| *start <= visible_byte && visible_byte < *end);
        if let Some(last) = segments.last_mut()
            && last.bold == atom.bold
            && last.kai == atom.kai
            && last.parenthesized == parenthesized
        {
            last.text.push(atom.ch);
        } else {
            segments.push(InlineSegment {
                text: atom.ch.to_string(),
                bold: atom.bold,
                kai: atom.kai,
                parenthesized,
            });
        }
        visible_byte += atom.ch.len_utf8();
    }
    segments
}

/// 花脸稿块里的一个行内样式片段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NumberedSegment {
    pub(crate) segment: InlineSegment,
    pub(crate) kind: RedlineKind,
}

/// 先按花脸稿哨兵切块、块内再切行内样式（与 [`inline_segments`] 同一个切法）。
/// `numbers` 是解析器生成的段内列表编号占的可见字符范围（见
/// `LocatedBlock::generated_prefixes`）：编号是版式不是括号注释，「（1）」「(1)」这类
/// 编号不标 `parenthesized`，不排括号楷体，与正文同字面。PDF 与纸面预览共用。
/// `numbers` 为空时与逐块 `inline_segments` 一致。
pub(crate) fn numbered_inline_segments(
    text: &str,
    numbers: &[std::ops::Range<usize>],
) -> Vec<NumberedSegment> {
    let mut out: Vec<NumberedSegment> = Vec::new();
    let mut visible = 0usize;
    for chunk in redline_chunks(text) {
        for segment in inline_segments(&chunk.text) {
            for ch in segment.text.chars() {
                let number = numbers.iter().any(|range| range.contains(&visible));
                visible += 1;
                if let Some(last) = out.last_mut()
                    && last.kind == chunk.kind
                    && last.segment.bold == segment.bold
                    && last.segment.kai == segment.kai
                    && last.segment.parenthesized == (segment.parenthesized && !number)
                {
                    last.segment.text.push(ch);
                    continue;
                }
                out.push(NumberedSegment {
                    segment: InlineSegment {
                        text: ch.to_string(),
                        bold: segment.bold,
                        kai: segment.kai,
                        parenthesized: segment.parenthesized && !number,
                    },
                    kind: chunk.kind,
                });
            }
        }
    }
    out
}

/// 源码高亮用：`rest` 开头是一对合法的单字符强调标记时，返回
/// `(起始标记长度, 内容结束字节, 整段结束字节)`。判定与导出解析器同一套：
/// 避开已配对的 `**` / `__`、代码与 URL，遵守转义、空白与 `snake_case` 规则。
pub(crate) fn leading_emphasis_span(text: &str) -> Option<(usize, usize, usize)> {
    let marker = text.as_bytes().first().copied()?;
    if !matches!(marker, b'*' | b'_') {
        return None;
    }
    let protection = delimiter_protection(text);
    let pair = paired_delimiters(text, &protection)
        .into_iter()
        .find(|pair| pair.open == 0 && pair.width == 1)?;
    if pair.close <= 1 {
        return None;
    }
    Some((1, pair.close, pair.close + pair.width))
}

/// 行内 Markdown 的逐个可见字符：来源字节范围、显示字符、是否加粗与是否强调。
///
/// 与 [`plain_text`] 一一对应（第 i 项就是纯文本的第 i 个字符）。花脸稿把
/// 纯文本上算出的标注投影回原文时用它取带转义的原文切片与行内样式状态。
pub(crate) fn inline_char_spans(text: &str) -> Vec<(std::ops::Range<usize>, char, bool, bool)> {
    inline_atoms(text)
        .into_iter()
        .map(|atom| (atom.source, atom.ch, atom.bold, atom.kai))
        .collect()
}

/// 行内 Markdown 排版后，原文某个字节位置对应到第几个可见字符。
///
/// 预览按源码行拆分点击区域时需要这层换算：反引号和成对的加粗标记不占版面，
/// 中文引号规范化则仍是一进一出。范围按字符计，正好可直接交给 egui 的光标坐标。
pub(crate) fn inline_visible_char_index(text: &str, byte_offset: usize) -> usize {
    inline_visible_char_indices(text, &[byte_offset])[0]
}

/// 批量把输入字节边界换成可见字符边界；整段只解析一次，供多行段落建立来源映射。
pub(crate) fn inline_visible_char_indices(text: &str, byte_offsets: &[usize]) -> Vec<usize> {
    let atoms = inline_atoms(text);
    byte_offsets
        .iter()
        .map(|byte_offset| {
            let mut boundary = (*byte_offset).min(text.len());
            while boundary > 0 && !text.is_char_boundary(boundary) {
                boundary -= 1;
            }
            atoms.partition_point(|atom| atom.source.end <= boundary)
        })
        .collect()
}

/// 从附件标题提取内嵌名称：`附件1：统计表` → `统计表`；`附件1` → None。
pub(crate) fn attachment_title_name(label: &str) -> Option<String> {
    let rest = label.strip_prefix("附件")?;
    let after_number = rest
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start();
    let name = after_number
        .strip_prefix('：')
        .or_else(|| after_number.strip_prefix(':'))
        .or_else(|| after_number.strip_prefix('、'))
        .map(str::trim)
        .filter(|name| !name.is_empty())?;
    Some(plain_text(name))
}

pub(crate) fn legacy_attachment_label(label: &str) -> Option<()> {
    let rest = label.strip_prefix("附件")?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let tail = rest[digits..].trim();
    if tail.is_empty() || tail.starts_with('：') || tail.starts_with(':') || tail.starts_with('、')
    {
        Some(())
    } else {
        None
    }
}

/// 提取各附件正式标题。解析器已把旧格式规范化，因此每个附件标记之后的首个
/// `#` 标题就是名称；没有正式标题的附件不进入正文附件清单。
pub(crate) fn attachment_names(blocks: &[MarkdownBlock]) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_attachment = false;
    let mut pending_name = false;
    for block in blocks {
        match block {
            MarkdownBlock::Marker(section) => {
                in_attachment = matches!(section, MarkdownSection::Attachment);
                pending_name = in_attachment;
            }
            MarkdownBlock::Title(text) if in_attachment && pending_name => {
                names.push(plain_text(text));
                pending_name = false;
            }
            _ => {}
        }
    }
    names
}

/// 解析界面使用的“YYYY年M月D日”日期，供 Word 与 PDF 使用同一套预览占位规则。
pub(crate) fn chinese_date_parts(value: &str) -> Option<(&str, &str, &str)> {
    let (year, remainder) = value.trim().split_once('年')?;
    let (month, day) = remainder.split_once('月')?;
    let day = day.trim().trim_end_matches('日').trim();
    Some((year.trim(), month.trim(), day))
}

#[cfg(test)]
mod source_mapping_tests {
    use super::*;

    #[test]
    fn number_to_chinese_keeps_zero_empty_and_writes_hundreds_above() {
        assert_eq!(number_to_chinese(0), "");
        assert_eq!(number_to_chinese(1), "一");
        assert_eq!(number_to_chinese(10), "十");
        assert_eq!(number_to_chinese(11), "十一");
        assert_eq!(number_to_chinese(20), "二十");
        assert_eq!(number_to_chinese(99), "九十九");
        assert_eq!(number_to_chinese(100), "一百");
        assert_eq!(number_to_chinese(105), "一百零五");
        assert_eq!(number_to_chinese(123), "一百二十三");
        assert_eq!(number_to_chinese(1000), "一千");
    }

    /// 行内代码里的 `$` 是字面，与 mdx 的最左匹配一致；代码外的公式照常认。
    #[test]
    fn inline_code_hides_dollar_signs_from_math() {
        let text = "写成 `$E=mc^2$`，排出来是 $E=mc^2$。";
        let spans = inline_math_spans(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(&text[spans[0].clone()], "$E=mc^2$");
        // 没有闭合的反引号不算代码。
        assert_eq!(inline_math_spans("`未闭合 $x$").len(), 1);
    }

    #[test]
    fn visible_index_ignores_inline_markers_before_a_source_boundary() {
        let text = "**第一行**第二行";
        let boundary = text.find("第二行").unwrap();
        assert_eq!(inline_visible_char_index(text, boundary), 3);
        assert_eq!(inline_visible_char_index(text, text.len()), 6);
    }

    #[test]
    fn escaped_markdown_punctuation_is_one_visible_character() {
        let text = r"字段\_名称与\*号";
        assert_eq!(plain_text(text), "字段_名称与*号");
        let boundary = text.find("名称").unwrap();
        assert_eq!(inline_visible_char_index(text, boundary), 3);
        assert_eq!(inline_visible_char_index(text, text.len()), 8);
    }

    #[test]
    fn escaped_bold_markers_stay_literal() {
        let segments = inline_segments(r"\**不加粗\**，**加粗**");
        assert_eq!(
            segments,
            [
                InlineSegment {
                    text: "**不加粗**，".into(),
                    bold: false,
                    kai: false,
                    parenthesized: false,
                },
                InlineSegment {
                    text: "加粗".into(),
                    bold: true,
                    kai: false,
                    parenthesized: false,
                },
            ]
        );
    }

    fn style_of(text: &str) -> Vec<(String, bool, bool)> {
        inline_segments(text)
            .into_iter()
            .map(|segment| (segment.text, segment.bold, segment.kai))
            .collect()
    }

    #[test]
    fn single_star_and_underscore_are_kai_emphasis() {
        assert_eq!(
            style_of("正文*重点*和_要点_。"),
            [
                ("正文".to_string(), false, false),
                ("重点".to_string(), false, true),
                ("和".to_string(), false, false),
                ("要点".to_string(), false, true),
                ("。".to_string(), false, false),
            ]
        );
        assert_eq!(plain_text("这是*重点*内容"), "这是重点内容");
        assert_eq!(
            inline_visible_char_index("这是*重点*", "这是*重点*".len()),
            4
        );
    }

    #[test]
    fn emphasis_supports_escapes_chinese_neighbours_and_rejects_plain_symbols() {
        // 转义与未成对标记原样印出。
        assert_eq!(plain_text(r"\*强调\*与\_下划线\_"), "*强调*与_下划线_");
        assert_eq!(plain_text("*未闭合，2 * 3 * 4"), "*未闭合，2 * 3 * 4");
        // 中文紧挨着下划线照常识别，夹在 ASCII 字母数字之间的 snake_case 不识别。
        assert_eq!(
            style_of("名称_重点_内容")[1],
            ("重点".to_string(), false, true)
        );
        assert_eq!(
            plain_text("变量 file_name_here 与 snake_case"),
            "变量 file_name_here 与 snake_case"
        );
        // 标记内侧有空白不当强调。
        assert_eq!(plain_text("甲 * 乙 * 丙"), "甲 * 乙 * 丙");
    }

    #[test]
    fn emphasis_nests_with_bold_and_triple_markers() {
        assert_eq!(
            style_of("**加粗 *强调* 结束**"),
            [
                ("加粗 ".to_string(), true, false),
                ("强调".to_string(), true, true),
                (" 结束".to_string(), true, false),
            ]
        );
        assert_eq!(style_of("***双重***"), [("双重".to_string(), true, true)]);
    }

    #[test]
    fn code_urls_and_formulas_keep_emphasis_markers_literal() {
        for text in ["`*代码*`", "https://example.com/_a_", "$*公式*$", "$a_b_c$"] {
            let segments = inline_segments(text);
            assert!(
                segments.iter().all(|segment| !segment.kai),
                "{text} 不应产生楷体强调：{segments:?}"
            );
        }
        assert_eq!(plain_text("`*代码*`"), "*代码*");
        assert_eq!(plain_text("$*公式*$"), "$*公式*$");
        // 代码外仍是正常强调。
        let segments = inline_segments("`*代码*` 与 *强调*");
        assert_eq!(
            segments
                .iter()
                .filter(|segment| segment.kai)
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>(),
            ["强调"]
        );
    }

    #[test]
    fn bold_and_kai_survive_decimal_dots_and_adjacent_values() {
        for (source, expected, inner) in [
            ("**1.5**", "1.5", "1.5"),
            ("**3.5%**", "3.5%", "3.5%"),
            ("增长率**3.5%**", "增长率3.5%", "3.5%"),
            ("**1.5**与**2.3**", "1.5与2.3", "1.5"),
        ] {
            assert_eq!(plain_text(source), expected, "{source}");
            assert!(!plain_text(source).contains('*'), "{source} 不残留星号");
            let segments = inline_segments(source);
            assert!(
                segments
                    .iter()
                    .any(|seg| seg.bold && seg.text.contains(inner)),
                "{source} 数值部分应加粗：{segments:?}"
            );
        }
        assert!(
            inline_segments("**1.5**与**2.3**")
                .iter()
                .filter(|s| s.bold)
                .count()
                >= 2
        );
        assert_eq!(plain_text("*1.5*"), "1.5");
        assert_eq!(style_of("*1.5*"), [("1.5".to_string(), false, true)]);
    }

    #[test]
    fn ascii_products_and_intraword_markers_stay_literal() {
        for source in [
            "10*20*30",
            "长10*20、宽30*40毫米",
            "a*b*c",
            "这是_snake_case_变量",
            "变量 file_name_here",
        ] {
            assert_eq!(plain_text(source), source, "{source}");
            assert!(
                inline_segments(source).iter().all(|s| !s.bold && !s.kai),
                "{source}"
            );
        }
        assert_eq!(plain_text("名称*重点*内容"), "名称重点内容");
    }

    #[test]
    fn asymmetric_and_crossing_runs_never_swallow_text_or_empty_bold() {
        for source in [
            "***要点**",
            "___要点__",
            "***abc**",
            "***a**",
            "__重点_",
            "_重点__",
            "*重点**",
            "*_*_",
        ] {
            assert_eq!(plain_text(source), source, "{source} 应按字面印出");
            assert!(
                inline_segments(source).iter().all(|s| !s.bold && !s.kai),
                "{source}"
            );
        }
        assert_eq!(plain_text("****"), "****");
        assert_eq!(style_of("****"), [("****".to_string(), false, false)]);
        assert_eq!(plain_text("****重点****"), "重点");
        assert!(
            inline_segments("****重点****")
                .iter()
                .all(|s| s.bold && !s.text.contains('*'))
        );
        assert_eq!(plain_text("***双重***"), "双重");
        assert_eq!(style_of("***双重***"), [("双重".to_string(), true, true)]);

        // 相邻加粗接缝：**甲****乙** 中间 **** 左两颗闭、右两颗开，不残留字面星号。
        assert_eq!(plain_text("请**按期****报送**材料。"), "请按期报送材料。");
        assert!(
            inline_segments("请**按期****报送**材料。")
                .iter()
                .all(|s| !s.text.contains('*'))
        );

        // 相邻斜体接缝：中间 ** 前一颗闭、后一颗开，文字与楷体样式都保留。
        assert_eq!(plain_text("*第一**第二*"), "第一第二");
        let segs = inline_segments("*第一**第二*");
        assert!(
            segs.iter().all(|s| s.kai && !s.text.contains('*')),
            "{segs:?}"
        );
    }

    #[test]
    fn expanded_footnote_blocks_emphasis_inside_and_across() {
        for source in [
            "〔注：含*重点*数据〕",
            "*前文〔注：注〕后文*",
            "*前文〔注：含_注_〕后文*",
        ] {
            assert_eq!(
                plain_text(source),
                source,
                "{source} 脚注内外的星号都应字面保留"
            );
            assert!(
                inline_segments(source).iter().all(|s| !s.kai && !s.bold),
                "{source}"
            );
        }
    }

    #[test]
    fn protected_urls_math_and_code_keep_literal_markers() {
        for (source, expected) in [
            ("https://example.com/**粗**", "https://example.com/**粗**"),
            ("*公式 $x+y$ 结束*", "公式 $x+y$ 结束"),
            ("*公式 $a*b$ 结束*", "*公式 $a*b$ 结束*"),
            ("`*代码*`", "*代码*"),
            ("公式 $x_{i}$ 尾", "公式 $x_{i}$ 尾"),
        ] {
            assert_eq!(plain_text(source), expected, "{source}");
        }
    }

    #[test]
    fn mdx_visible_text_and_mdx_parser_agree_on_key_rules_and_typing_prefixes() {
        // 复现研究报告状态栏每帧调用 visible_body_text 的场景：逐字输入到三重/双重不对称
        // 中间态也不能 panic，且最终可见字不吞汉字。
        for full_text in [
            "***要点**",
            "___要点__",
            "***abc**",
            "***a**",
            "前文***要点**后文",
        ] {
            for end in (0..=full_text.len()).filter(|i| full_text.is_char_boundary(*i)) {
                let prefix = &full_text[..end];
                let _ = plain_text(prefix);
                let _ = crate::mdx::typst_research::visible_body_text(prefix);
            }
            assert_eq!(
                plain_text(full_text),
                full_text,
                "{full_text} 公文侧字面保留"
            );
            let mdx_visible = crate::mdx::typst_research::visible_body_text(full_text);
            assert_eq!(
                mdx_visible.trim(),
                full_text,
                "{full_text} 研报侧同样字面保留"
            );
        }

        // 关键规则两边逐位置 flanks / intraword / URL 保护口径交叉一致。
        for source in [
            "正文*重点*和_要点_",
            "**加粗**与*强调*",
            "***双重***",
            "__重点_",
            "_重点__",
            "这是_snake_case_变量",
            "变量 file_name_here",
            "10*20*30",
            "长10*20、宽30*40毫米",
            "https://example.com/_a_",
            "https://example.com/**粗**",
            "`*代码*`",
            "**重点***强调*",
            "*强调***加粗**",
            "**甲*****乙***",
            "*第一**第二*",
            "a**b**c 与 **bold**text",
            "*公式 $x_{i}$ 结束*",
            "*前文 `a_b` 后文*",
            "详见报告_重点_.docx",
        ] {
            let ours = plain_text(source);
            let theirs = crate::document::visible_inline_text(source);
            assert_eq!(
                ours,
                theirs.trim(),
                "公文 plain_text 与 mdx 可见文本应一致：{source}"
            );
        }
    }

    #[test]
    fn mixed_width_adjacent_emphasis_seams_pair_without_literal_stars() {
        for (source, expected, styles) in [
            (
                "**重点***强调*",
                "重点强调",
                vec![
                    ("重点".to_string(), true, false),
                    ("强调".to_string(), false, true),
                ],
            ),
            (
                "*强调***加粗**",
                "强调加粗",
                vec![
                    ("强调".to_string(), false, true),
                    ("加粗".to_string(), true, false),
                ],
            ),
            (
                "**甲*****乙***",
                "甲乙",
                vec![
                    ("甲".to_string(), true, false),
                    ("乙".to_string(), true, true),
                ],
            ),
            (
                "**甲****乙**",
                "甲乙",
                vec![("甲乙".to_string(), true, false)],
            ),
            (
                "*第一**第二*",
                "第一第二",
                vec![("第一第二".to_string(), false, true)],
            ),
            (
                "a**b**c 与 **bold**text",
                "abc 与 boldtext",
                vec![
                    ("a".to_string(), false, false),
                    ("b".to_string(), true, false),
                    ("c 与 ".to_string(), false, false),
                    ("bold".to_string(), true, false),
                    ("text".to_string(), false, false),
                ],
            ),
        ] {
            assert_eq!(plain_text(source), expected, "{source}");
            let got: Vec<_> = inline_segments(source)
                .into_iter()
                .map(|segment| (segment.text, segment.bold, segment.kai))
                .collect();
            assert_eq!(got, styles, "{source}");
        }

        // 不对称写法整种标记按字面保留；乘号星号仍不参与配对。
        for source in ["***要点**", "**abc***", "*重点**", "10*20**30*"] {
            assert_eq!(plain_text(source), source, "{source}");
            assert!(
                inline_segments(source).iter().all(|s| !s.bold && !s.kai),
                "{source}"
            );
        }
    }

    #[test]
    fn filenames_paths_and_literal_stars_stay_outside_emphasis_pairing() {
        for source in [
            "详见报告_重点_.docx",
            r"D:\材料_重点_\报告.docx",
            "详见报告_重点_.pdf 与 D:\\材料_重点_\\报告.docx",
        ] {
            assert_eq!(plain_text(source), source, "{source}");
            assert!(
                inline_segments(source).iter().all(|s| !s.bold && !s.kai),
                "{source} 的文件名/路径不能排成强调"
            );
        }
        // 紧跟的数值强调仍能配对（文件名保护区不能把 **1.5** 的定界符吞掉）。
        assert_eq!(plain_text("**1.5**、增长率**3.5%**"), "1.5、增长率3.5%");
        assert!(
            inline_segments("增长率**3.5%**")
                .iter()
                .any(|s| s.bold && s.text == "3.5%")
        );
        // 双重转义后的楷体强调仍成立（UNC 路径规则不能把 `\\*斜*` 当路径罩住）。
        assert_eq!(plain_text(r"\\*斜*"), r"\斜");
    }
}
