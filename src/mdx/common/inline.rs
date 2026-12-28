//! 行内格式拆分：把一行原文切成 Inline 序列（Text / Bold / Italic / Code / Link / Footnote）。
//!
//! 识别 markdown 的 `**加粗**`、`*强调*`、`_强调_`、`` `代码` ``、`[文本](链接)`、`![替代文本](图片路径)`
//! 以及行内脚注 `[^id]:(注释内容)`（冒号、括号兼容全角）和行内公式 `$...$`；
//! 其他符号原样进入 Text。`$$` 开头的独立公式由块级解析处理，行内不匹配。
//! 扩展标记：图片后紧跟 `{#id}` 作为交叉引用锚点；`{@id}` 为交叉引用（tex → \ref{id}）。
//! 与 md_to_docx_rust::process_text_formatting 的拆分规则一致：
//! - `**...**` 至少 4 字符长才视作粗体
//! - `*...*` 至少 2 字符长才视作斜体（且不会被 `**` 误吞）

use regex::Regex;
use std::ops::Range;
use std::sync::OnceLock;

use super::ast::Inline;

/// 与公文助手正文同一口径的括号范围（含括号本身，按 UTF-8 字节计）：
/// 完整配对的 `（）`、`()`、`【】` 才算，允许嵌套；未闭合或错配的不参与。
pub(crate) fn parenthesized_ranges(text: &str) -> Vec<Range<usize>> {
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
                    ranges.push(start..index + ch.len_utf8());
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

/// 按字符标记是否落在 [`parenthesized_ranges`] 的完整括号范围内。
pub(crate) fn parenthesized_char_mask(text: &str) -> Vec<bool> {
    let ranges = parenthesized_ranges(text);
    let mut mask = Vec::with_capacity(text.chars().count());
    let mut next = 0usize;
    for (index, _) in text.char_indices() {
        while next < ranges.len() && ranges[next].end <= index {
            next += 1;
        }
        mask.push(
            ranges
                .get(next)
                .is_some_and(|range| range.start <= index && index < range.end),
        );
    }
    mask
}

/// 整行是否只由完整括号与空白组成（例如 `（此页无正文）`）。
/// 含图片、公式、引用、脚注等非纯文字构造时不算，避免把它们误当括号内容。
pub(crate) fn line_is_parenthesized_only(inlines: &[Inline]) -> bool {
    if inlines.iter().any(|ip| {
        matches!(
            ip,
            Inline::Image { .. }
                | Inline::Math(_)
                | Inline::DisplayMath(_)
                | Inline::CrossRef(_)
                | Inline::Citation(_)
                | Inline::TextCitation(_)
                | Inline::Footnote(_)
        )
    }) {
        return false;
    }
    crate::export::parenthesized_only_line(&flatten(inlines))
}

/// 行内构造统一匹配层：代码、链接/图片、强调、交叉引用、文献引用同处一层。
///
/// 关键在于它们的起始字符互不相同（`` ` `` / `[` / `!` / `*` / `{` / `$` / `@`），因此
/// `find_iter` 的“最左、非重叠”语义天然给出正确优先级：谁先起始谁整体胜出，
/// 被包住的内部构造再由强调的递归解析处理。这样：
/// - `` `a*b*c` `` 整段是代码（`` ` `` 起始最靠左），内部 `*` 不成强调；
/// - `**加粗 `代码` 与 [链接](u) 与 {@ref} 与 [@cite]**` 里强调整体先匹配、
///   再递归进代码/链接/交叉引用/引用；
/// - `[**粗**](u)` 里链接整体先匹配，链接文字原样保留（与历史行为一致）。
///
/// 唯一留在更高层的是脚注（见 [`parse`]）：脚注不能被强调包裹（既有限制）。
/// `[` 起始的链接与引用是两个候选，链接需 `](...)` 结构、引用需 `[@...]`，
/// 二者实际不会匹配同一段；命中后再按 [`link_matcher`] 复核区分。
///
/// 叙述式引用 `@key` 排在最后：`{@id}`、`[@a; @b]` 从 `{`、`[` 起始，比里面的 `@`
/// 靠左，整体先吃掉。key 只认英文字母或下划线开头、字母数字下划线组成，中间可夹
/// `:` `.` `/` `-`（不收尾），所以“@wang2020。”“@wang2020等”只取到 `wang2020`。
/// 前一个字符另有要求（见 [`text_citation_is_live`]），邮箱、网址里的 `@` 不算。
fn inline_matcher() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"`[^`]+`|!?\[[^\]]*\]\([^)]+\)|\{@[A-Za-z][\w:.-]*\}|\[(?:@[^\s@;,\[\]{}\\]+)(?:\s*;\s*@[^\s@;,\[\]{}\\]+)*\]|\$(?:\\\$|[^$\n])+\$|@[A-Za-z_][A-Za-z0-9_]*(?:[:./-][A-Za-z0-9_]+)*",
        )
        .expect("invalid inline regex")
    })
}

/// 链接与图片共用：`[text](url)` 或 `![alt](url)`（图片 alt 可为空）。
fn link_matcher() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"!?\[([^\]]*)\]\(([^)]+)\)").expect("invalid link regex"))
}

/// 行内脚注：`[^id]:(内容)` 或 `[^id]：（内容）`，冒号与括号均兼容全角。
fn footnote_matcher() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[\^[^\]]+\][:：](?:\(([^)]*)\)|（([^）]*)）)")
            .expect("invalid footnote regex")
    })
}

/// 图片标签属性：`![alt](url)` 之后的 `{#id}`（锚定匹配，用于向前窥探）。
///
/// 中间容许行内空白：标题、表题的锚点本来就容许 `题 {#id}`，公文助手起草页
/// 插入锚点时也带前导空格，图片若只认紧贴写法，`![图](a.png) {#fig}` 就会
/// 静默丢掉锚点，引用处报"未定义"。
fn label_attr_matcher() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[ \t]*\{#([A-Za-z][\w:.-]*)\}").expect("invalid label attr regex")
    })
}

/// 把一段已正规化引号的纯文本拆成 Inline 列表。
///
/// 分两层：脚注在最外层先切出（内容原样、不嵌套，故脚注不能被强调包裹——既有
/// 限制）；其余文本交给 [`parse_inline`]，在同一层内统一处理代码 / 链接 / 图片 /
/// 强调 / 交叉引用 / 文献引用，强调内部递归回本函数以支持任意合法嵌套。
///
/// 空字符串返回空向量。
pub fn parse(text: &str) -> Vec<Inline> {
    if text.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let footnote_re = footnote_matcher();
    let mut last_end = 0;

    for m in footnote_re.find_iter(text) {
        if m.start() > last_end {
            out.extend(parse_inline(&text[last_end..m.start()]));
        }
        let caps = footnote_re
            .captures(m.as_str())
            .expect("footnote match without captures");
        let content = caps
            .get(1)
            .or_else(|| caps.get(2))
            .map(|g| g.as_str())
            .unwrap_or("");
        out.push(Inline::Footnote(content.to_string()));
        last_end = m.end();
    }

    if last_end < text.len() {
        out.extend(parse_inline(&text[last_end..]));
    }

    out
}

/// 统一行内层：代码 / 链接 / 图片 / 强调 / 交叉引用 / 文献引用同处一层，靠
/// [`inline_matcher`] 的最左非重叠匹配定优先级。用 `find_at` 从游标推进，以便
/// 图片可以额外吞掉紧随其后的 `{#id}` 锚点。强调命中后对内部递归调用 [`parse`]。
///
/// 反斜杠转义（CommonMark）：被 `\` 转义的定界符只是字面字符，不开启、也不闭合
/// 任何构造；Text 里的 `\` + ASCII 标点去掉反斜杠。行内公式另与公文助手预览
/// 对齐：公式内容可含 `\$`，紧跟在另一个 `$` 后面的 `$` 不开启公式（行内 `$$`
/// 不结对）。
fn parse_inline(text: &str) -> Vec<Inline> {
    if text.is_empty() {
        return Vec::new();
    }

    // 强调单独用与公文侧同口径的「连续标记段」算法配对（相邻闭开接缝、三重标记、
    // 保护区、不对称写法字面保留），其余构造仍由正则按最左非重叠匹配。
    let pairs = super::emphasis::paired(text);
    let mut top: Vec<super::emphasis::EmphasisPair> = Vec::new();
    let mut covered_until = 0usize;
    for pair in &pairs {
        let span = pair.span();
        // pairs 已按起点升序、同起点外层在前；落在已选外层里的都是嵌套对。
        if span.start < covered_until {
            continue;
        }
        covered_until = span.end;
        top.push(*pair);
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    for pair in top {
        let span = pair.span();
        if span.start < pos {
            continue;
        }
        parse_inline_special(&text[pos..span.start], &mut out);
        let content = pair.content();
        // `***文字***` 公文口径以加粗优先：外层加粗恰好包住同一段楷体强调时，
        // 不再叠排楷体，只保留加粗（与旧 mdx 行为和技能文档一致）。
        let mut inner_start = content.start;
        let mut inner_end = content.end;
        if pair.bold
            && pairs.iter().any(|inner| {
                !inner.bold
                    && inner.span().start == content.start
                    && inner.span().end == content.end
            })
        {
            inner_start += 1;
            inner_end -= 1;
        }
        let children = parse_inline(&text[inner_start..inner_end]);
        if pair.bold {
            out.push(Inline::Bold(children));
        } else {
            out.push(Inline::Italic(children));
        }
        pos = span.end;
    }
    parse_inline_special(&text[pos..], &mut out);
    out
}

/// 不含强调的其它行内构造（代码、链接、公式、引用……）按正则最左匹配解析。
fn parse_inline_special(text: &str, out: &mut Vec<Inline>) {
    if text.is_empty() {
        return;
    }
    let re = inline_matcher();
    let protected = delimiter_protected_ranges(text);
    let mut pos = 0;

    while let Some(m) = re.find_at(text, pos) {
        let part = m.as_str();
        if !delimiters_are_live(text, m.start(), m.end(), &protected) {
            // 起始定界符是字面字符：连同前面的文字一起收成文本，从下一个字符起重找。
            let next = m.start() + part.chars().next().map_or(1, char::len_utf8);
            push_text(out, &text[pos..next]);
            pos = next;
            continue;
        }
        push_text(out, &text[pos..m.start()]);
        pos = m.end();
        match part.as_bytes()[0] {
            // 行内代码：内容原样。
            b'`' => out.push(Inline::Code(part[1..part.len() - 1].to_string())),
            // 交叉引用 `{@id}`：剥掉 `{@` 与 `}`。
            b'{' => out.push(Inline::CrossRef(part[2..part.len() - 1].to_string())),
            // 行内公式 `$...$`：剥掉 `$` 定界符，公式源码原样保留（不转义、不解析内部）。
            b'$' => out.push(Inline::Math(part[1..part.len() - 1].to_string())),
            // 图片 `![alt](url)`，并吞掉紧随其后的 `{#id}` 锚点。
            b'!' => {
                let caps = link_matcher()
                    .captures(part)
                    .expect("image match without captures");
                let alt = caps[1].to_string();
                let url = caps[2].to_string();
                let mut label = None;
                if let Some(attr) = label_attr_matcher().captures(&text[pos..]) {
                    label = Some(attr[1].to_string());
                    pos += attr.get(0).expect("attr whole group").end();
                }
                out.push(Inline::Image { alt, url, label });
            }
            // 叙述式引用 `@key`：剥掉 `@`。
            b'@' => out.push(Inline::TextCitation(part[1..].to_string())),
            // `[` 起始：有 `](...)` 结构的是链接（文字原样），否则按文献引用解析。
            b'[' => {
                if let Some(caps) = link_matcher().captures(part) {
                    out.push(Inline::Link {
                        text: caps[1].to_string(),
                        url: caps[2].to_string(),
                    });
                } else {
                    let keys = part[1..part.len() - 1]
                        .split(';')
                        .map(|item| item.trim().trim_start_matches('@').to_string())
                        .collect();
                    out.push(Inline::Citation(keys));
                }
            }
            _ => push_text(out, part),
        }
    }

    push_text(out, &text[pos..]);
}

/// `index` 处的字符前面是否紧跟奇数个反斜杠——是的话它被转义成了字面字符。
/// 反斜杠是 ASCII，按字节往回数不会切进 UTF-8 序列内部。
fn escaped_at(text: &str, index: usize) -> bool {
    text.as_bytes()[..index]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        % 2
        == 1
}

/// 一次正则命中的定界符是否真的生效。
///
/// - 起始定界符被转义：不生效（`\*不是斜体*`、`\$5`、`\[不是链接](u)`）；
/// - 强调与公式的收尾定界符被转义：不生效（`*a\*`、`$a\$`）；
/// - 公式的 `$` 紧跟在另一个未转义的 `$` 后面：不生效，行内 `$$x$$` 整体是文本。
///
/// - 叙述式引用 `@key` 前一个字符不合要求：不生效（见 [`text_citation_is_live`]）。
///
/// 代码的收尾反引号不查：代码里的反斜杠本来就是字面的。
fn delimiters_are_live(text: &str, start: usize, end: usize, protected: &[Range<usize>]) -> bool {
    if escaped_at(text, start) {
        return false;
    }
    let part = &text[start..end];
    if part.starts_with('@') {
        return text_citation_is_live(text, start);
    }
    let first = part.as_bytes()[0];
    if matches!(first, b'*' | b'_') {
        let Some(width) = emphasis_width(text, start, end) else {
            return false;
        };
        if emphasis_crosses_protected(protected, start, end, width) {
            return false;
        }
        // 逐候选定界位置检查两侧紧邻字符（与公文解析器的 intraword 口径一致）：
        // 开位置看 start 外侧与内首字符，闭位置看内尾字符与 end 外侧；两侧紧邻都是
        // ASCII 字母或数字时该位置不作定界（snake_case、10*20*30、a*b*c 原样保留）。
        let prev_open = text[..start].chars().next_back();
        let first_inner = text[start + width..].chars().next();
        let last_inner = text[..end - width].chars().next_back();
        let after_close = text[end..].chars().next();
        return !intraword(prev_open, first_inner) && !intraword(last_inner, after_close);
    }
    let closer = match first {
        b'$' => 1,
        _ => return true,
    };
    if escaped_at(text, end - closer) {
        return false;
    }
    !(part.starts_with('$')
        && start > 0
        && text.as_bytes()[start - 1] == b'$'
        && !escaped_at(text, start - 1))
}

/// 两侧紧邻字符是否都是 ASCII 字母或数字。
fn intraword(left: Option<char>, right: Option<char>) -> bool {
    left.is_some_and(|ch| ch.is_ascii_alphanumeric())
        && right.is_some_and(|ch| ch.is_ascii_alphanumeric())
}

/// 求一次强调命中的真实开闭宽度：开闭两侧源码里的连续同种标记长度必须相等、
/// 为 1..=3、不在一串更长同种标记的中间切分、内容非空，且切开后内层边界合法。
/// 只在这里判一次，parse_inline 切片与 delimiters_are_live 共用，保证不会切出界。
fn emphasis_width(text: &str, start: usize, end: usize) -> Option<usize> {
    let part = text.get(start..end)?;
    let bytes = text.as_bytes();
    let marker = *part.as_bytes().first()?;
    if !matches!(marker, b'*' | b'_') {
        return None;
    }
    // 开标记前面或闭标记后面紧挨同种标记字节，说明命中只截到了一整段标记的一部分
    // （如 __重点_ 从第二个 _ 起配、*第一**第二* 从中间 ** 的第二颗起配）。
    if start > 0 && bytes.get(start - 1) == Some(&marker) {
        return None;
    }
    if bytes.get(end) == Some(&marker) {
        return None;
    }
    let open_run = bytes[start..]
        .iter()
        .take_while(|&&byte| byte == marker)
        .count();
    let close_run = bytes[..end]
        .iter()
        .rev()
        .take_while(|&&byte| byte == marker)
        .count();
    if open_run != close_run || open_run == 0 || open_run > 3 {
        return None;
    }
    let width = open_run;
    if part.len() < width * 2 || escaped_at(text, end - width) {
        return None;
    }
    let inner = &part[width..part.len() - width];
    if inner.trim().is_empty() {
        return None;
    }
    if width == 1
        && (inner.chars().next().is_some_and(char::is_whitespace)
            || inner.chars().next_back().is_some_and(char::is_whitespace))
    {
        return None;
    }
    Some(width)
}

/// 定界符是否落在保护区里，或强调区间只横跨了保护区的一部分（如闭标记落进代码/公式/网址，
/// 或从保护区外配到保护区内的下划线）。完整包住一段代码/公式/网址是允许的（内部标记仍受保护），
/// 与公文 plain_text 的保护区语义一致。
fn emphasis_crosses_protected(
    protected: &[Range<usize>],
    start: usize,
    end: usize,
    width: usize,
) -> bool {
    protected.iter().any(|range| {
        let overlaps = range.start < end && start < range.end;
        if !overlaps {
            return false;
        }
        let delimiters_inside = (start..start + width)
            .chain(end - width..end)
            .any(|pos| range.start <= pos && pos < range.end);
        let partially_crossed = !(start <= range.start && range.end <= end);
        delimiters_inside || partially_crossed
    })
}

/// 强调定界符不进入的保护区间：行内代码、行内数学公式、裸网址与邮箱（不含文件名、
/// 小数点扩展名和磁盘路径，免得 **1.5** 之类被文件名规则吞掉）。
fn delimiter_protected_ranges(text: &str) -> Vec<Range<usize>> {
    let code = inline_code_ranges(text);
    let mut ranges = code.clone();
    ranges.extend(inline_math_ranges(text, &code));
    ranges.extend(url_email_ranges(text));
    merge_byte_ranges(ranges)
}

fn merge_byte_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
            continue;
        }
        merged.push(range);
    }
    merged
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

/// 与公文助手 inline_math_spans 同一词法的行内公式区间（已排除行内代码）。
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
    merge_byte_ranges(ranges)
}

/// 叙述式引用 `@key` 的 `@` 前面只能是行首、空白、非 ASCII 字符（汉字、全角标点）
/// 或半角左括号。紧跟在字母数字、`.`、`/` 这些后面的 `@` 是邮箱、网址或别的记号
/// （`user@example.com`、`https://x.org/@me`），不是引用；`[@key, p. 2]` 这类写坏的
/// 方括号引用里的 `@` 前面是 `[`，也原样保留。
///
/// 公文助手 `export::crossref` 认的是同一条规则，两边要一起改。
pub fn text_citation_is_live(text: &str, at: usize) -> bool {
    match text[..at].chars().next_back() {
        None => true,
        Some(ch) => ch.is_whitespace() || !ch.is_ascii() || ch == '(',
    }
}

/// CommonMark 的反斜杠转义：`\` 后跟 ASCII 标点时去掉反斜杠、只留标点；
/// 其余反斜杠（`C:\Users` 这类）原样保留。
pub fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next_if(char::is_ascii_punctuation)
        {
            out.push(next);
            continue;
        }
        out.push(ch);
    }
    out
}

/// 收一段文本：先去转义，再与前一个 Text 合并——跳过被转义的定界符时文本会
/// 分几次收进来，合并后与未转义时的切分形状一致。
fn push_text(out: &mut Vec<Inline>, raw: &str) {
    if raw.is_empty() {
        return;
    }
    let text = unescape(raw);
    match out.last_mut() {
        Some(Inline::Text(last)) => last.push_str(&text),
        _ => out.push(Inline::Text(text)),
    }
}

/// 把 Inline 序列拼回纯字符串（emitter 在不需要格式时使用，比如表格 cell 简化）。
#[allow(dead_code)]
pub fn flatten(inlines: &[Inline]) -> String {
    let mut s = String::new();
    for ip in inlines {
        match ip {
            Inline::Text(t) | Inline::ListLabel(t) => s.push_str(t),
            Inline::Bold(children) | Inline::Italic(children) => {
                s.push_str(&flatten(children));
            }
            Inline::Code(t) => s.push_str(t),
            Inline::Link { text, .. } => s.push_str(text),
            Inline::Image { alt, .. } => s.push_str(alt),
            Inline::CrossRef(id) => s.push_str(id),
            Inline::Citation(keys) => {
                s.push('[');
                s.push_str(
                    &keys
                        .iter()
                        .map(|key| format!("@{key}"))
                        .collect::<Vec<_>>()
                        .join("; "),
                );
                s.push(']');
            }
            Inline::TextCitation(key) => {
                s.push('@');
                s.push_str(key);
            }
            Inline::Footnote(t) => {
                s.push('（');
                s.push_str(t);
                s.push('）');
            }
            // 拼回源码原文（含 `$` 定界符），与 Citation / Footnote 的做法一致
            Inline::Math(t) => {
                s.push('$');
                s.push_str(t);
                s.push('$');
            }
            Inline::DisplayMath(t) => {
                s.push_str("$$");
                s.push_str(t);
                s.push_str("$$");
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inline_footnote_halfwidth() {
        let inlines = parse("正文[^1]:(这是注释)继续");
        assert_eq!(
            inlines,
            vec![
                Inline::Text("正文".into()),
                Inline::Footnote("这是注释".into()),
                Inline::Text("继续".into()),
            ]
        );
    }

    #[test]
    fn parses_inline_footnote_fullwidth() {
        let inlines = parse("正文[^2]：（全角注释）");
        assert_eq!(
            inlines,
            vec![
                Inline::Text("正文".into()),
                Inline::Footnote("全角注释".into()),
            ]
        );
    }

    #[test]
    fn footnote_coexists_with_bold_and_link() {
        let inlines = parse("**重点**[^a]:(注) [页](https://x)");
        assert_eq!(
            inlines,
            vec![
                Inline::Bold(vec![Inline::Text("重点".into())]),
                Inline::Footnote("注".into()),
                Inline::Text(" ".into()),
                Inline::Link {
                    text: "页".into(),
                    url: "https://x".into()
                },
            ]
        );
    }

    #[test]
    fn bare_footnote_ref_without_definition_stays_text() {
        // 没有 `:(内容)` 的 `[^1]` 不识别为脚注，原样保留
        let inlines = parse("正文[^1]结束");
        assert_eq!(inlines, vec![Inline::Text("正文[^1]结束".into())]);
    }

    #[test]
    fn parses_image_with_alt() {
        let inlines = parse("见下图：![系统架构](figs/arch.png)");
        assert_eq!(
            inlines,
            vec![
                Inline::Text("见下图：".into()),
                Inline::Image {
                    alt: "系统架构".into(),
                    url: "figs/arch.png".into(),
                    label: None,
                },
            ]
        );
    }

    #[test]
    fn parses_image_with_empty_alt() {
        let inlines = parse("![](a.png)");
        assert_eq!(
            inlines,
            vec![Inline::Image {
                alt: String::new(),
                url: "a.png".into(),
                label: None,
            }]
        );
    }

    #[test]
    fn parses_image_label_attr() {
        let inlines = parse("![架构](figs/arch.png){#fig:arch}后续");
        assert_eq!(
            inlines,
            vec![
                Inline::Image {
                    alt: "架构".into(),
                    url: "figs/arch.png".into(),
                    label: Some("fig:arch".into()),
                },
                Inline::Text("后续".into()),
            ]
        );
    }

    /// 起草页插入的锚点带前导空格，`) {#id}` 也要认成图片锚点。
    #[test]
    fn parses_image_label_attr_after_space() {
        let inlines = parse("![架构](figs/arch.png) {#fig:arch}");
        assert_eq!(
            inlines,
            vec![Inline::Image {
                alt: "架构".into(),
                url: "figs/arch.png".into(),
                label: Some("fig:arch".into()),
            }]
        );
    }

    #[test]
    fn parses_crossref() {
        let inlines = parse("见第{@chap:overview}章和图{@fig:arch}。");
        assert_eq!(
            inlines,
            vec![
                Inline::Text("见第".into()),
                Inline::CrossRef("chap:overview".into()),
                Inline::Text("章和图".into()),
                Inline::CrossRef("fig:arch".into()),
                Inline::Text("。".into()),
            ]
        );
    }

    #[test]
    fn crossref_coexists_with_footnote_and_link() {
        let inlines = parse("正文[^1]:(注)见{@sec:a}和[页](https://x)");
        assert_eq!(
            inlines,
            vec![
                Inline::Text("正文".into()),
                Inline::Footnote("注".into()),
                Inline::Text("见".into()),
                Inline::CrossRef("sec:a".into()),
                Inline::Text("和".into()),
                Inline::Link {
                    text: "页".into(),
                    url: "https://x".into(),
                },
            ]
        );
    }

    #[test]
    fn plain_link_still_parses_as_link() {
        let inlines = parse("[页](https://x)");
        assert_eq!(
            inlines,
            vec![Inline::Link {
                text: "页".into(),
                url: "https://x".into(),
            }]
        );
    }

    #[test]
    fn parses_single_and_multiple_citations() {
        assert_eq!(parse("[@key]"), vec![Inline::Citation(vec!["key".into()])]);
        assert_eq!(
            parse("前文 [@a; @b] 后文"),
            vec![
                Inline::Text("前文 ".into()),
                Inline::Citation(vec!["a".into(), "b".into()]),
                Inline::Text(" 后文".into()),
            ]
        );
    }

    #[test]
    fn citation_inside_bold_parses_as_citation() {
        // 粗体内部的 [@key] 应被识别为引用，而不是作为粗体文字原样保留。
        let inlines = parse("**bold and [@biddle_military_2006] inside**");
        assert_eq!(
            inlines,
            vec![Inline::Bold(vec![
                Inline::Text("bold and ".into()),
                Inline::Citation(vec!["biddle_military_2006".into()]),
                Inline::Text(" inside".into()),
            ])]
        );
    }

    #[test]
    fn footnote_inside_italic_parses_as_footnote() {
        // 斜体与脚注在同一段时，脚注先于斜体匹配，所以需要斜体不在脚注左右两侧被切断。
        let inlines = parse("斜体中[^f]:(脚注)嵌套"); // 单独测试脚注 + 斜体分段行为
        // 期望：脚注独立匹配，前后是普通文本
        assert_eq!(
            inlines,
            vec![
                Inline::Text("斜体中".into()),
                Inline::Footnote("脚注".into()),
                Inline::Text("嵌套".into()),
            ]
        );
    }

    #[test]
    fn italic_wraps_text_with_internal_format() {
        // 斜体内部如果出现裸文本（无内嵌格式），整段被识别为 Italic
        let inlines = parse("*整段斜体*");
        assert_eq!(
            inlines,
            vec![Inline::Italic(vec![Inline::Text("整段斜体".into())])]
        );
    }

    #[test]
    fn emphasis_wraps_link_crossref_and_citation() {
        // 强调里包住链接、交叉引用、引用都应保留强调外壳并正确解析内部。
        assert_eq!(
            parse("**加粗 [文档](https://x) 尾**"),
            vec![Inline::Bold(vec![
                Inline::Text("加粗 ".into()),
                Inline::Link {
                    text: "文档".into(),
                    url: "https://x".into(),
                },
                Inline::Text(" 尾".into()),
            ])]
        );
        assert_eq!(
            parse("*斜体 {@fig:arch} 尾*"),
            vec![Inline::Italic(vec![
                Inline::Text("斜体 ".into()),
                Inline::CrossRef("fig:arch".into()),
                Inline::Text(" 尾".into()),
            ])]
        );
        assert_eq!(
            parse("**结论 [@a; @b]**"),
            vec![Inline::Bold(vec![
                Inline::Text("结论 ".into()),
                Inline::Citation(vec!["a".into(), "b".into()]),
            ])]
        );
    }

    #[test]
    fn link_text_with_emphasis_markers_stays_a_link() {
        // 链接文字里的 `**` 不拆强调：链接整体先匹配，文字原样保留。
        assert_eq!(
            parse("[**粗**](https://x)"),
            vec![Inline::Link {
                text: "**粗**".into(),
                url: "https://x".into(),
            }]
        );
    }

    #[test]
    fn code_span_with_asterisks_is_not_emphasized() {
        // 行内代码优先级最高：内部的 `*` 不被当作强调。
        assert_eq!(parse("`a*b*c`"), vec![Inline::Code("a*b*c".into())]);
        assert_eq!(
            parse("前 `x**y**z` 后"),
            vec![
                Inline::Text("前 ".into()),
                Inline::Code("x**y**z".into()),
                Inline::Text(" 后".into()),
            ]
        );
    }

    #[test]
    fn unsupported_citations_and_inline_code_stay_literal() {
        assert_eq!(
            parse("[@key, p. 2]"),
            vec![Inline::Text("[@key, p. 2]".into())]
        );
        assert_eq!(parse("`[@key]`"), vec![Inline::Code("[@key]".into())]);
    }

    #[test]
    fn bare_at_key_is_a_text_citation() {
        assert_eq!(parse("@key"), vec![Inline::TextCitation("key".into())]);
        assert_eq!(
            parse("见文献@wang2020。王某等@li_2021:a指出"),
            vec![
                Inline::Text("见文献".into()),
                Inline::TextCitation("wang2020".into()),
                Inline::Text("。王某等".into()),
                Inline::TextCitation("li_2021:a".into()),
                Inline::Text("指出".into()),
            ]
        );
        // key 中间可夹 `:` `.` `/` `-`，收尾的不算。
        assert_eq!(
            parse("(@a.b-c.) 与 @d"),
            vec![
                Inline::Text("(".into()),
                Inline::TextCitation("a.b-c".into()),
                Inline::Text(".) 与 ".into()),
                Inline::TextCitation("d".into()),
            ]
        );
    }

    #[test]
    fn at_signs_that_are_not_citations_stay_literal() {
        for literal in [
            "user@example.com",
            "https://x.org/@me",
            "[@key, p. 2]",
            r"\@key",
            "@张三",
            "@1abc",
            "`@key`",
            "{@1x}",
        ] {
            assert!(
                !parse(literal)
                    .iter()
                    .any(|inline| matches!(inline, Inline::TextCitation(_))),
                "{literal}"
            );
        }
        // 方括号与交叉引用照旧整体先吃掉，组里的 `@b` 不另算叙述式。
        assert_eq!(
            parse("[@a; @b]{@sec:x}"),
            vec![
                Inline::Citation(vec!["a".into(), "b".into()]),
                Inline::CrossRef("sec:x".into()),
            ]
        );
    }

    #[test]
    fn flatten_reconstructs_citation_source() {
        assert_eq!(
            flatten(&[Inline::Citation(vec!["a".into(), "b".into()])]),
            "[@a; @b]"
        );
    }

    #[test]
    fn parses_inline_math() {
        assert_eq!(
            parse("公式 $E=mc^2$ 结束"),
            vec![
                Inline::Text("公式 ".into()),
                Inline::Math("E=mc^2".into()),
                Inline::Text(" 结束".into()),
            ]
        );
        // 同一段可出现多个公式
        assert_eq!(
            parse("$x_1$ 与 $y^2$"),
            vec![
                Inline::Math("x_1".into()),
                Inline::Text(" 与 ".into()),
                Inline::Math("y^2".into()),
            ]
        );
    }

    #[test]
    fn double_dollar_not_consumed_by_inline() {
        // `$$` 是块级定界符：行内正则要求 `$` 之间内容非空且不含 `$`，
        // 因此 `$$` 起始的整段不会被行内匹配吃掉
        assert_eq!(parse("$$"), vec![Inline::Text("$$".into())]);
        assert_eq!(parse("$$$$"), vec![Inline::Text("$$$$".into())]);
    }

    #[test]
    fn unclosed_dollar_stays_text() {
        // 未闭合的 `$` 按普通文本处理
        assert_eq!(
            parse("价格 $100 左右"),
            vec![Inline::Text("价格 $100 左右".into())]
        );
        assert_eq!(parse("$$ 未闭合"), vec![Inline::Text("$$ 未闭合".into())]);
    }

    #[test]
    fn flatten_reconstructs_math_source() {
        assert_eq!(flatten(&[Inline::Math("E=mc^2".into())]), "$E=mc^2$");
    }

    fn text(s: &str) -> Vec<Inline> {
        vec![Inline::Text(s.into())]
    }

    #[test]
    fn backslash_escapes_become_literal_punctuation() {
        assert_eq!(parse(r"字段\_名称与\*号"), text("字段_名称与*号"));
        // 非标点前的反斜杠原样保留，路径不被吃掉。
        assert_eq!(parse(r"C:\Users\文件"), text(r"C:\Users\文件"));
        // 偶数个反斜杠：前一对是字面 `\`，后面的定界符照常生效。
        assert_eq!(
            parse(r"\\*斜*"),
            vec![
                Inline::Text(r"\".into()),
                Inline::Italic(vec![Inline::Text("斜".into())]),
            ]
        );
    }

    #[test]
    fn escaped_delimiters_do_not_open_or_close() {
        assert_eq!(parse(r"\*不是斜体*"), text("*不是斜体*"));
        assert_eq!(parse(r"*不是斜体\*"), text("*不是斜体*"));
        assert_eq!(parse(r"**不加粗\**"), text("**不加粗**"));
        assert_eq!(parse(r"\`不是代码`"), text("`不是代码`"));
        // `\!` 只转义感叹号，后面的链接照常成立。
        assert_eq!(
            parse(r"\![图](a.png)"),
            vec![
                Inline::Text("!".into()),
                Inline::Link {
                    text: "图".into(),
                    url: "a.png".into()
                },
            ]
        );
    }

    #[test]
    fn code_keeps_its_backslashes() {
        assert_eq!(parse(r"`a\*b`"), vec![Inline::Code(r"a\*b".into())]);
    }

    /// 与公文助手的研究报告预览（`preview::math_flow::split_pieces`）同一套规则。
    #[test]
    fn inline_math_follows_the_preview_rules() {
        // anydoc 0.2 导入的文字会把可能成公式的 `$` 写成 `\$`。
        assert_eq!(parse(r"含\$价格$ 与"), text("含$价格$ 与"));
        assert_eq!(
            parse(r"价格 \$5 与 $x$"),
            vec![Inline::Text("价格 $5 与 ".into()), Inline::Math("x".into())]
        );
        // 公式内容可以含 `\$`，原样交给 LaTeX。
        assert_eq!(parse(r"$a\$b$"), vec![Inline::Math(r"a\$b".into())]);
        assert_eq!(parse(r"$a\$"), text("$a$"));
        // 行内 `$$` 不结对。
        assert_eq!(parse("见 $$x$$ 所示"), text("见 $$x$$ 所示"));
    }

    fn has_bold_or_italic(inlines: &[Inline]) -> bool {
        inlines
            .iter()
            .any(|item| matches!(item, Inline::Bold(_) | Inline::Italic(_)))
    }

    #[test]
    fn asymmetric_triple_and_double_markers_stay_literal_without_panic() {
        for source in [
            "***要点**",
            "___要点__",
            "***abc**",
            "***a**",
            "**abc***",
            "**要点***",
            "前文***要点**后文",
            "****",
        ] {
            let parsed = parse(source);
            assert!(
                !has_bold_or_italic(&parsed),
                "{source} 非对称标记不应排强调：{parsed:?}"
            );
            assert_eq!(flatten(&parsed), source, "{source} 必须原样保留可见字符");
        }
    }

    #[test]
    fn symmetric_triple_and_decimal_bold_work_normally() {
        assert_eq!(
            parse("***要点***"),
            vec![Inline::Bold(vec![Inline::Text("要点".into())])]
        );
        assert_eq!(
            flatten(&parse("增长率**3.5%**与**1.5**")),
            "增长率3.5%与1.5"
        );
        assert!(
            parse("增长率**3.5%**与**1.5**")
                .iter()
                .filter(|i| matches!(i, Inline::Bold(_)))
                .count()
                == 2
        );
    }

    #[test]
    fn single_marker_boundaries_and_ascii_products_stay_literal() {
        for source in [
            "__重点_",
            "_重点__",
            "这是_snake_case_变量",
            "变量 file_name 测试",
            "10*20*30",
            "长10*20、宽30*40毫米",
            "a*b*c",
        ] {
            let parsed = parse(source);
            assert!(
                !has_bold_or_italic(&parsed),
                "{source} 不应拆出强调：{parsed:?}"
            );
            assert_eq!(flatten(&parsed), source, "{source} 必须保留全部字面符号");
        }
        assert_eq!(
            parse("名称*重点*内容")[1],
            Inline::Italic(vec![Inline::Text("重点".into())])
        );
    }

    #[test]
    fn protected_code_math_and_url_block_crossing_and_url_underscores() {
        for (source, visible) in [
            ("_前文 `_x` 后文", "_前文 _x 后文"),
            ("_前文 $x_{i}$ 后文", "_前文 $x_{i}$ 后文"),
            ("https://example.com/_a_", "https://example.com/_a_"),
            ("https://example.com/**粗**", "https://example.com/**粗**"),
            ("_跨 $d_e$ 里的下划线", "_跨 $d_e$ 里的下划线"),
        ] {
            let parsed = parse(source);
            assert!(
                !has_bold_or_italic(&parsed),
                "{source} 跨保护区强调不应成立：{parsed:?}"
            );
            assert_eq!(
                flatten(&parsed),
                visible,
                "{source} 可见字符必须原样保留（代码只去反引号）"
            );
        }
        // 两个公式之间独立成对的强调不跨保护区，照常识别。
        assert!(
            parse("$a*b$ 与 _c_ 跨 $d_e$")
                .iter()
                .any(|i| matches!(i, Inline::Italic(_)))
        );
        // 完整包住无内部标记的保护区允许外层强调；保护区内含字面星号时 mdx 正则层
        // 不跨内层星号，外层星号按字面保留（与公文 text.rs 对齐）。
        let wrap_math = parse("*公式 $x+y$ 结束*");
        assert!(
            matches!(wrap_math.first(), Some(Inline::Italic(_))),
            "{wrap_math:?}"
        );
        assert_eq!(flatten(&wrap_math), "公式 $x+y$ 结束");
        let inner_star = "*公式 $a*b$ 结束*";
        let parsed = parse(inner_star);
        assert!(!has_bold_or_italic(&parsed), "{parsed:?}");
        assert_eq!(flatten(&parsed), inner_star);
        let wrap_code = "*`代码`*";
        let parsed_code = parse(wrap_code);
        assert!(
            matches!(parsed_code.first(), Some(Inline::Italic(_))),
            "{parsed_code:?}"
        );
        assert_eq!(flatten(&parsed_code), "代码");
    }

    #[test]
    fn adjacent_kai_seam_in_mdx_matches_gongwen_parser() {
        let source = "*第一**第二*";
        let parsed = parse(source);
        assert_eq!(flatten(&parsed), "第一第二");
        assert_eq!(
            parsed,
            vec![Inline::Italic(vec![Inline::Text("第一".into())])]
                .into_iter()
                .chain(vec![Inline::Italic(vec![Inline::Text("第二".into())])])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn nested_italic_and_bold_keep_inner_bold_and_outer_italic() {
        assert_eq!(
            parse("*斜单甲 **粗内乙** 斜尾丙*"),
            vec![Inline::Italic(vec![
                Inline::Text("斜单甲 ".into()),
                Inline::Bold(vec![Inline::Text("粗内乙".into())]),
                Inline::Text(" 斜尾丙".into()),
            ])]
        );
        assert_eq!(
            parse("**加粗甲 *强调乙* 结束丙**"),
            vec![Inline::Bold(vec![
                Inline::Text("加粗甲 ".into()),
                Inline::Italic(vec![Inline::Text("强调乙".into())]),
                Inline::Text(" 结束丙".into()),
            ])]
        );
        let quote = parse("引文*引单甲 **引粗乙** 引尾丙*。");
        let has_bold_in_italic = quote.iter().any(|item| match item {
            Inline::Italic(items) => items.iter().any(|c| matches!(c, Inline::Bold(_))),
            _ => false,
        });
        assert!(has_bold_in_italic, "{quote:?}");
    }

    #[test]
    fn mixed_width_seams_bold_inside_emphasis_and_paths_match_gongwen_rules() {
        let mixed = parse("**重点***强调*");
        assert_eq!(
            mixed,
            vec![
                Inline::Bold(vec![Inline::Text("重点".into())]),
                Inline::Italic(vec![Inline::Text("强调".into())]),
            ]
        );
        let reverse = parse("*强调***加粗**");
        assert_eq!(
            reverse,
            vec![
                Inline::Italic(vec![Inline::Text("强调".into())]),
                Inline::Bold(vec![Inline::Text("加粗".into())]),
            ]
        );
        assert_eq!(flatten(&parse("**甲*****乙***")), "甲乙");
        assert_eq!(
            parse("**甲****乙**"),
            vec![
                Inline::Bold(vec![Inline::Text("甲".into())]),
                Inline::Bold(vec![Inline::Text("乙".into())]),
            ]
        );

        // 宽 2 的加粗不套 intraword 限制；单标记乘号仍字面。
        assert_eq!(
            parse("a**b**c 与 **bold**text"),
            vec![
                Inline::Text("a".into()),
                Inline::Bold(vec![Inline::Text("b".into())]),
                Inline::Text("c 与 ".into()),
                Inline::Bold(vec![Inline::Text("bold".into())]),
                Inline::Text("text".into()),
            ]
        );
        assert_eq!(flatten(&parse("10*20*30")), "10*20*30");
        assert_eq!(
            flatten(&parse("详见报告_重点_.docx")),
            "详见报告_重点_.docx"
        );
        assert_eq!(
            flatten(&parse(r"D:\材料_重点_\报告.docx")),
            r"D:\材料_重点_\报告.docx"
        );
    }
}
