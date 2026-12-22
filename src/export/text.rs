//! 文本工具：表格列、中文数字、引号归一、内联段与附件名。
//!
//! 由 src/export/mod.rs 拆分而来：本文件是模块 `export::text`，与其它子模块共享
//! `export` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use super::docx;
use super::table;
use crate::export::{ColumnAlign, MarkdownBlock, MarkdownSection, TableSpan};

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
    const DIGITS: [&str; 11] = [
        "", "一", "二", "三", "四", "五", "六", "七", "八", "九", "十",
    ];
    match number {
        0..=10 => DIGITS[number].to_string(),
        11..=19 => format!("十{}", DIGITS[number - 10]),
        20..=99 if number.is_multiple_of(10) => format!("{}十", DIGITS[number / 10]),
        20..=99 => format!("{}十{}", DIGITS[number / 10], DIGITS[number % 10]),
        _ => number.to_string(),
    }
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
    source: std::ops::Range<usize>,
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

/// 单字符强调标记的候选位置：避开已配对的 `**` / `__`，只取成组标记里剩下的那一个
/// （如 `***文字***` 两侧各剩一个）。整段转义或不成组的 `**` 不拆成单个标记。
fn single_marker_candidates(
    text: &str,
    marker: char,
    consumed: &std::collections::HashSet<usize>,
) -> Vec<usize> {
    let mut candidates = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch != marker {
            continue;
        }
        let mut run = vec![start];
        while let Some(&(next, following)) = chars.peek() {
            if following != marker {
                break;
            }
            run.push(next);
            chars.next();
        }
        if escaped_at(text, start) {
            continue;
        }
        if run.len() == 1 {
            candidates.push(start);
        } else if run.len() % 2 == 1 {
            let last = *run.last().expect("run is non-empty");
            let paired_at_run_side = run[..run.len() - 1]
                .iter()
                .all(|position| consumed.contains(position));
            if paired_at_run_side && !consumed.contains(&last) {
                candidates.push(last);
            }
        }
    }
    candidates
}

/// 单个 `*` / `_` 能否作为开标记或闭标记。要求内侧紧邻非空白；`_` 另外不夹在
/// ASCII 字母数字之间，免得把 `snake_case` 当成强调。
fn single_marker_flanks(text: &str, index: usize, marker: char) -> (bool, bool) {
    let previous = text[..index].chars().next_back();
    let next = text[index + marker.len_utf8()..].chars().next();
    let whitespace_before = previous.is_none_or(char::is_whitespace);
    let whitespace_after = next.is_none_or(char::is_whitespace);
    if marker == '_'
        && previous.is_some_and(|ch| ch.is_ascii_alphanumeric())
        && next.is_some_and(|ch| ch.is_ascii_alphanumeric())
    {
        return (false, false);
    }
    (!whitespace_after, !whitespace_before)
}

fn marker_protected(protected: &[std::ops::Range<usize>], index: usize) -> bool {
    protected
        .iter()
        .any(|range| range.start <= index && index < range.end)
}

fn paired_markers(
    text: &str,
    protected: &[std::ops::Range<usize>],
) -> std::collections::HashMap<usize, InlineMarker> {
    let mut paired = std::collections::HashMap::new();
    let mut consumed = std::collections::HashSet::new();
    for (marker, kind) in [
        ("**", InlineMarker::BoldStar),
        ("__", InlineMarker::BoldUnderscore),
    ] {
        let positions = text
            .match_indices(marker)
            .map(|(index, _)| index)
            .filter(|index| !escaped_at(text, *index) && !marker_protected(protected, *index))
            .collect::<Vec<_>>();
        for pair in positions.as_chunks::<2>().0 {
            for index in pair {
                paired.insert(*index, kind);
                for offset in 0..marker.len() {
                    consumed.insert(index + offset);
                }
            }
        }
    }
    for (marker, kind) in [
        ('*', InlineMarker::KaiStar),
        ('_', InlineMarker::KaiUnderscore),
    ] {
        let mut open = None;
        for index in single_marker_candidates(text, marker, &consumed) {
            if marker_protected(protected, index) {
                continue;
            }
            let (can_open, can_close) = single_marker_flanks(text, index, marker);
            match open {
                None if can_open => open = Some(index),
                Some(start) if can_close => {
                    paired.insert(start, kind);
                    paired.insert(index, kind);
                    open = None;
                }
                _ => {}
            }
        }
    }
    paired
}

fn inline_protected_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = crate::punctuation::protected_ranges(text);
    ranges.extend(inline_math_spans(text));
    ranges
}

/// 把行内 Markdown 转成逐个可见字符；每个字符同时保留输入中的来源字节范围。
fn inline_atoms(text: &str) -> Vec<InlineAtom> {
    let protected_ranges = inline_protected_ranges(text);
    let paired_markers = paired_markers(text, &protected_ranges);
    let mut atoms = Vec::new();
    let mut star_bold = false;
    let mut underscore_bold = false;
    let mut star_kai = false;
    let mut underscore_kai = false;
    let mut index = 0usize;
    while index < text.len() {
        if let Some(marker) = paired_markers.get(&index) {
            match marker {
                InlineMarker::BoldStar => star_bold = !star_bold,
                InlineMarker::BoldUnderscore => underscore_bold = !underscore_bold,
                InlineMarker::KaiStar => star_kai = !star_kai,
                InlineMarker::KaiUnderscore => underscore_kai = !underscore_kai,
            }
            index += match marker {
                InlineMarker::BoldStar | InlineMarker::BoldUnderscore => 2,
                InlineMarker::KaiStar | InlineMarker::KaiUnderscore => 1,
            };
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
        if ch == '\\'
            && let Some(next) = text[index + ch.len_utf8()..].chars().next()
            && next.is_ascii_punctuation()
        {
            let end = index + ch.len_utf8() + next.len_utf8();
            atoms.push(InlineAtom {
                source: index..end,
                ch: next,
                bold: star_bold || underscore_bold,
                kai: star_kai || underscore_kai,
            });
            index = end;
            continue;
        }

        let end = index + ch.len_utf8();
        atoms.push(InlineAtom {
            source: index..end,
            ch,
            bold: star_bold || underscore_bold,
            kai: star_kai || underscore_kai,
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
/// 编号不标 `parenthesized`，不排楷体四号，与正文同字面。PDF 与纸面预览共用。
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
    let marker = text.chars().next()?;
    if !matches!(marker, '*' | '_') {
        return None;
    }
    let next = text[1..].chars().next();
    if next == Some(marker) {
        return None;
    }
    let protected = inline_protected_ranges(text);
    let paired = paired_markers(text, &protected);
    let kind = match paired.get(&0) {
        Some(InlineMarker::KaiStar) => InlineMarker::KaiStar,
        Some(InlineMarker::KaiUnderscore) => InlineMarker::KaiUnderscore,
        _ => return None,
    };
    let close = paired
        .iter()
        .filter(|(position, paired_kind)| **position > 0 && **paired_kind == kind)
        .map(|(position, _)| *position)
        .min()?;
    if close <= 1 {
        return None;
    }
    Some((1, close, close + 1))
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
}
