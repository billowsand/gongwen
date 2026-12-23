//! 行内强调配对（与公文助手 `src/export/text.rs` 同一套口径）：
//! 一段连续的同种标记可以一物两用——左边闭前一个强调、右边开下一个强调，
//! 因此 `**重点***强调*`、`**甲****乙**`、`*第一**第二*` 都能正确成对；
//! 不对称或吃不完的写法（`***要点**`、`*重点**`）整种按字面保留。
//!
//! 原来的正则一次只看一个候选，遇到相邻接缝会把合法强调判成字面，也无法
//! 完整复用公文侧规则。这里独立算出配对区间，`inline::parse_inline` 再按
//! 区间把 Text/Bold/Italic 拼起来。

use regex::Regex;
use std::ops::Range;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EmphasisPair {
    pub open: usize,
    pub close: usize,
    pub width: usize,
    /// true = 加粗，false = 楷体强调（宽 2 加粗、宽 1 强调；三重先内后外得到加粗+强调）。
    pub bold: bool,
}

impl EmphasisPair {
    pub fn content(&self) -> Range<usize> {
        (self.open + self.width)..self.close
    }
    pub fn span(&self) -> Range<usize> {
        self.open..(self.close + self.width)
    }
}

struct Protection {
    soft: Vec<Range<usize>>,
    opaque: Vec<Range<usize>>,
}

fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut() {
            if range.start <= last.end {
                last.end = last.end.max(range.end);
                continue;
            }
        }
        {
            merged.push(range);
        }
    }
    merged
}

fn position_protected(p: &Protection, index: usize) -> bool {
    p.soft
        .iter()
        .chain(p.opaque.iter())
        .any(|r| r.start <= index && index < r.end)
}

fn escaped_at(text: &str, index: usize) -> bool {
    text.as_bytes()[..index]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        == 1
}

fn patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"!?\[[^\]]*\]\([^)]+\)",
            r"\{@[A-Za-z][\w:.-]*\}",
            r"\[(?:@[^\s@;,\[\]{}\\]+)(?:\s*;\s*@[^\s@;,\[\]{}\\]+)*\]",
            r"\[\^[^\]]+\][:：](?:\([^)]*\)|（[^）]*）)",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("mdx 强调保护区正则必须合法"))
        .collect()
    })
}

fn opaque_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for pattern in patterns() {
        out.extend(pattern.find_iter(text).map(|found| found.range()));
    }
    merge_ranges(out)
}

fn inline_code_ranges(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'`' {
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

fn inline_math_ranges(text: &str, code: &[Range<usize>]) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(range) = code.iter().find(|r| r.start <= i && i < r.end) {
            i = range.end;
            continue;
        }
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'$') {
            i += 2;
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

fn url_email_ranges(text: &str) -> Vec<Range<usize>> {
    static URLS: OnceLock<Vec<Regex>> = OnceLock::new();
    let patterns = URLS.get_or_init(|| {
        [
            r"(?i)(?:https?|ftp|file)://[^\s，。；：！？、）】》”’]+",
            r"(?i)www\.[^\s，。；：！？、）】》”’]+",
            r"(?i)[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}",
            r"(?i)(?:[a-z0-9-]+\.)+(?:com|cn|net|org|gov|edu|io|ai|info|top|xyz)\b",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("mdx 网址正则必须合法"))
        .collect()
    });
    let mut ranges = Vec::new();
    for pattern in patterns {
        ranges.extend(pattern.find_iter(text).map(|found| found.range()));
    }
    merge_ranges(ranges)
}

fn file_path_ranges(text: &str) -> Vec<Range<usize>> {
    static PATHS: OnceLock<Vec<Regex>> = OnceLock::new();
    let patterns = PATHS.get_or_init(|| {
        [
            r"(?i)[A-Z]:[\\/][^，。；：！？、\n]*",
            r"\\\\[^\\\s，。；：！？、\n]+\\[^，。；：！？、\n]*",
            r"(?i)[^\s，。；：！？、]+\.[A-Za-z][A-Za-z0-9]{0,7}\b",
            r"[^\s，。；：！？、]+\.(?:中国|公司|网络|文档|表格|演示|图片|压缩包)",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("mdx 路径正则必须合法"))
        .collect()
    });
    let mut out = Vec::new();
    for pattern in patterns {
        for found in pattern.find_iter(text) {
            let mut start = found.start();
            let mut end = found.end();
            while start < end && matches!(text.as_bytes()[start], b'*' | b'_') {
                start += 1;
            }
            while end > start && matches!(text.as_bytes()[end - 1], b'*' | b'_') {
                end -= 1;
            }
            if start < end {
                out.push(start..end);
            }
        }
    }
    merge_ranges(out)
}

fn protection(text: &str) -> Protection {
    let code = inline_code_ranges(text);
    let mut soft = code.clone();
    soft.extend(inline_math_ranges(text, &code));
    soft.extend(url_email_ranges(text));
    soft.extend(file_path_ranges(text));
    Protection {
        soft: merge_ranges(soft),
        opaque: opaque_ranges(text),
    }
}

fn pair_crosses_protected(
    text: &str,
    protection: &Protection,
    start: usize,
    end: usize,
    width: usize,
) -> bool {
    for index in (start..start + width).chain(end - width..end) {
        if position_protected(protection, index) {
            return true;
        }
    }
    let partial = |ranges: &[Range<usize>], check_markers: bool| {
        ranges.iter().any(|range| {
            let overlaps = range.start < end && start < range.end;
            if !overlaps {
                return false;
            }
            if !(start <= range.start && range.end <= end) {
                return true;
            }
            check_markers && text[range.clone()].contains(['*', '_'])
        })
    };
    partial(&protection.soft, true) || partial(&protection.opaque, false)
}

fn inner_has_content(inner: &str) -> bool {
    inner
        .chars()
        .any(|ch| !ch.is_whitespace() && !matches!(ch, '*' | '_'))
}

fn inner_nonspace(inner: &str) -> bool {
    inner.chars().next().is_some_and(|ch| !ch.is_whitespace())
        && inner
            .chars()
            .next_back()
            .is_some_and(|ch| !ch.is_whitespace())
}

struct MarkerRun {
    lo: usize,
    hi: usize,
    can_open: bool,
    can_close: bool,
    intraword: bool,
}

fn marker_runs(text: &str, protection: &Protection, marker: u8) -> Vec<MarkerRun> {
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
        if (lo..hi).any(|at| escaped_at(text, at) || position_protected(protection, at)) {
            continue;
        }
        let before = text[..lo].chars().next_back();
        let after = text[hi..].chars().next();
        let intraword = hi - lo == 1
            && before.is_some_and(|ch| ch.is_ascii_alphanumeric())
            && after.is_some_and(|ch| ch.is_ascii_alphanumeric());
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

fn resolve_marker(
    text: &str,
    protection: &Protection,
    marker: u8,
    bold: bool,
) -> Option<Vec<EmphasisPair>> {
    let runs = marker_runs(text, protection, marker);
    let mut stack: Vec<(usize, usize, bool)> = Vec::new();
    let mut pairs: Vec<EmphasisPair> = Vec::new();
    let mut invalid = false;
    for run in runs {
        if run.intraword {
            stack.clear();
            continue;
        }
        let mut remaining = run.hi - run.lo;
        let mut remaining_lo = run.lo;
        let mut consumed_any = false;
        if run.can_close && remaining > 0 {
            while remaining > 0 {
                let Some(&(o_lo, o_hi, _)) = stack.last() else {
                    break;
                };
                let o_rem = o_hi - o_lo;
                if o_rem == 0 {
                    stack.pop();
                    continue;
                }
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
                pairs.push(EmphasisPair {
                    open: open_pos,
                    close: close_pos,
                    width,
                    bold: width == 2 && bold,
                });
                if let Some(last) = stack.last_mut() {
                    last.1 -= width;
                    if last.1 > last.0 {
                        last.2 = true;
                    } else {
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
                stack.push((remaining_lo, run.hi, consumed_any));
            } else if consumed_any {
                invalid = true;
            }
        }
    }
    if invalid || stack.iter().any(|&(_, _, partial)| partial) {
        return None;
    }
    Some(pairs)
}

fn crosses(a: &[EmphasisPair], b: &[EmphasisPair]) -> bool {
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

/// 整段文本里所有有效的强调配对（嵌套的也全部返回），按起点排序。
pub(crate) fn paired(text: &str) -> Vec<EmphasisPair> {
    let protection = protection(text);
    let mut out = Vec::new();
    for (marker, bold) in [(b'*', true), (b'_', true)] {
        let Some(found) = resolve_marker(text, &protection, marker, bold) else {
            continue;
        };
        if crosses(&out, &found) {
            continue;
        }
        out.extend(found);
    }
    out.sort_by(|a, b| a.open.cmp(&b.open).then(b.span().end.cmp(&a.span().end)));
    out
}
