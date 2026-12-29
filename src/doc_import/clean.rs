//! 导入前的文本清洗：规范化空格与标点、去掉转换器噪音、整理表格。
//!
//! Word / PDF / RTF 经 anydoc 转出来的 Markdown 带着转换器的痕迹：汉字之间夹着
//! 半角空格、中文语境里混着半角标点、目录行与内联锚点、脚注定义、代码围栏行、
//! 列数对不齐的表格。这里全是确定性纯函数，不调用模型，供导入管线与起草页的
//! 「整理结构」共用。
//!
//! 顺序固定为 [`strip_converter_noise`] → [`normalize_spaces`] →
//! [`normalize_punctuation`] → [`normalize_tables`] → [`tidy`]，见
//! [`clean_before_structure`]：先删噪音行，再归一空格与标点，然后重排表格，最后
//! 收拾空行。编号 → Markdown 标题的结构还原由 `doc_import::structure` 在这之后做。

use regex::Regex;
use std::collections::HashMap;
use std::sync::OnceLock;

// ---------------------------------------------------------------- 入口

/// 导入与「整理结构」共用的完整清洗：顺序固定，见模块文档。
pub(crate) fn clean_before_structure(markdown: &str) -> String {
    let text = strip_converter_noise(markdown);
    let text = normalize_spaces(&text);
    let text = normalize_punctuation(&text);
    let text = normalize_tables(&text);
    tidy(&text)
}

// ---------------------------------------------------------------- 字符判定

/// 汉字（含扩展 A、兼容区与扩展 B 之后的常用区）。
fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2EBEF | 0x30000..=0x3134F
    )
}

/// 中文标点。
fn is_cjk_punct(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '？'
            | '！'
            | '（'
            | '）'
            | '〈'
            | '〉'
            | '《'
            | '》'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
            | '〔'
            | '〕'
            | '〖'
            | '〗'
            | '“'
            | '”'
            | '‘'
            | '’'
            | '…'
            | '—'
            | '·'
            | '～'
    )
}

/// 汉字或中文标点，即「CJK 一侧」。
pub(crate) fn is_cjk_side(ch: char) -> bool {
    is_cjk(ch) || is_cjk_punct(ch)
}

/// 零宽、软连字符与除换行、制表符以外的控制字符：转换器常有，正文里不该出现。
fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}'
    ) || (ch.is_control() && ch != '\n' && ch != '\t')
}

/// 全角数字 ０-９ 转 ASCII，供编号识别。
fn normalize_digit(ch: char) -> char {
    if ('０'..='９').contains(&ch) {
        char::from_u32('0' as u32 + (ch as u32 - '０' as u32)).unwrap_or(ch)
    } else {
        ch
    }
}

/// 统一换行符。
fn unify_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('\r') {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    }
}

// ---------------------------------------------------------------- 空格

/// 规范化空格：删汉字之间、汉字与中文标点之间、汉字与数字之间的空格，压缩行内
/// 连续空格，删零宽字符与控制字符，去行尾空白，全角数字转半角。西文单词之间的
/// 空格保留；行首缩进原样保留（嵌套列表与代码块靠它）。
pub(crate) fn normalize_spaces(text: &str) -> String {
    let text = unify_newlines(text);
    // 跨行 `$$…$$` 公式块整行原样保留，避免块内空格、缩进或引号内空白被压掉。
    let display_math: Vec<_> = math_ranges(&text)
        .into_iter()
        .filter(|range| text[range.clone()].contains('\n'))
        .collect();
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    let mut lines = Vec::new();
    let mut line_start = 0usize;
    for line in text.split('\n') {
        let line_end = line_start + line.len();
        let in_fence = fence.feed(line);
        let in_math = display_math
            .iter()
            .any(|range| range.start < line_end && line_start < range.end);
        if in_fence || in_math {
            lines.push(line.to_string());
        } else {
            lines.push(normalize_spaces_line(line));
        }
        line_start = line_end + 1;
    }
    lines.join("\n")
}

fn normalize_spaces_line(line: &str) -> String {
    let visible: String = line.chars().filter(|ch| !is_invisible(*ch)).collect();
    // 行首缩进有意义，单独摘出来不动。
    let indent_end = visible
        .find(|ch: char| !ch.is_whitespace())
        .unwrap_or(visible.len());
    let (indent, rest) = visible.split_at(indent_end);
    let mut out = String::with_capacity(visible.len());
    out.push_str(indent);
    out.push_str(&collapse_inline_spaces(rest));
    out.trim_end().to_string()
}

fn collapse_inline_spaces(rest: &str) -> String {
    let chars: Vec<char> = rest.chars().collect();
    let mut out = String::with_capacity(rest.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        // 行内代码里的连续空格原样保留：`let x = "a  b";` 不是排版空格。
        if ch == '`' {
            let ticks = chars[index..].iter().take_while(|ch| **ch == '`').count();
            if (1..=3).contains(&ticks) {
                let mut end = index + ticks;
                while end < chars.len() {
                    if chars[end] == '`' {
                        let close = chars[end..].iter().take_while(|ch| **ch == '`').count();
                        if close == ticks {
                            out.extend(chars[index..end + close].iter());
                            index = end + close;
                            break;
                        }
                        end += close;
                    } else {
                        end += 1;
                    }
                }
                if index >= end + ticks {
                    continue;
                }
            }
        }
        if matches!(ch, ' ' | '\t' | '\u{3000}' | '\u{00A0}') {
            let mut end = index;
            while end < chars.len() && matches!(chars[end], ' ' | '\t' | '\u{3000}' | '\u{00A0}') {
                end += 1;
            }
            // 「附件：1.清单 2.清单」里分隔两个编号项的空格要留着，否则
            // 两项会粘成「清单2.清单」。
            let starts_enumeration = chars.get(end).is_some_and(|ch| ch.is_ascii_digit())
                && chars
                    .get(end + 1)
                    .is_some_and(|ch| matches!(ch, '.' | '．' | '、' | ')' | '）'));
            let keep = match (out.chars().next_back(), chars.get(end).copied()) {
                (Some(left), Some(right)) => {
                    !space_between(left, right) || (starts_enumeration && is_cjk_side(left))
                }
                // 行尾空白不留；行首空白已在摘缩进时处理过。
                _ => false,
            };
            if keep {
                out.push(' ');
            }
            index = end;
            continue;
        }
        out.push(normalize_digit(ch));
        index += 1;
    }
    out
}

/// 这个空格要不要删：
/// - 两侧都在 CJK 一侧（汉字或中文标点）→ 删；
/// - 汉字与半角数字之间（「2026 年」「5 人」）→ 删；
/// - 汉字与百分号 / 千分号之间 → 删；
/// - 其余（西文单词之间、西文与汉字之间）保留。
fn space_between(left: char, right: char) -> bool {
    // 「第一条 为……」这类章条 / 条文标签后的空格是排版用的，不能删。
    if matches!(left, '条' | '章' | '节' | '款' | '项' | '编' | '分') && is_cjk_side(right) {
        return false;
    }
    let left_cjk = is_cjk_side(left);
    let right_cjk = is_cjk_side(right);
    (left_cjk && right_cjk)
        || (left_cjk && right.is_ascii_digit())
        || (left.is_ascii_digit() && right_cjk)
        || (left_cjk && matches!(right, '%' | '‰'))
        || (matches!(left, '%' | '‰') && right_cjk)
}

// ---------------------------------------------------------------- 标点

/// 中文语境下的半角标点转全角：`,` `.` `;` `:` `!` `?` `(` `)`。
///
/// 不动的地方：数字之间（3.14、1,000、14:30）、西文、URL、独占一行的图片引用
/// `![...](...)`、Markdown 链接、代码围栏与行内代码、HTML 注释、行内公式
/// `$...$`、反斜杠转义。
pub(crate) fn normalize_punctuation(text: &str) -> String {
    let text = unify_newlines(text);
    // 用全篇跨行扫描出的公式区间标出公式字符；整行仍只调一次 convert_punctuation，
    // 括号配对与中文语境判断才看得到公式两侧的完整上下文（`中文($x$)` 仍成对转全角）。
    // 行内代码、注释与 URL 的保护规则不变。
    let math = math_ranges(&text);
    let mut lines: Vec<String> = Vec::new();
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    let mut in_comment = false;
    let mut line_start = 0usize;
    for line in text.split('\n') {
        let line_end = line_start + line.len();
        if !in_comment && fence.feed(line) {
            lines.push(line.to_string());
            line_start = line_end + 1;
            continue;
        }
        let protected: Vec<bool> = line
            .char_indices()
            .map(|(offset, _)| {
                let at = line_start + offset;
                let idx = math.partition_point(|range| range.end <= at);
                math.get(idx)
                    .is_some_and(|range| range.start <= at && at < range.end)
            })
            .collect();
        let chars: Vec<char> = line.chars().collect();
        let paren_dist = paren_distances(&chars);
        lines.push(convert_punctuation(
            &chars,
            &mut in_comment,
            &protected,
            &paren_dist,
            0,
        ));
        line_start = line_end + 1;
    }
    lines.join("\n")
}

/// 嵌套中文括号最大递归层数，防深括号输入在后台 worker（默认 2 MiB 栈）溢出。
const MAX_PAREN_DEPTH: usize = 64;

fn convert_punctuation(
    chars: &[char],
    in_comment: &mut bool,
    protected: &[bool],
    paren_dist: &[Option<usize>],
    depth: usize,
) -> String {
    let mut out = String::with_capacity(chars.len());
    let mut index = 0;
    while index < chars.len() {
        // 跨行 HTML 注释：整段原样保留到 --> 为止。
        if *in_comment {
            match find_sequence(chars, index, "-->") {
                Some(end) => {
                    out.extend(&chars[index..end + 3]);
                    *in_comment = false;
                    index = end + 3;
                }
                None => {
                    out.extend(&chars[index..]);
                    return out;
                }
            }
            continue;
        }
        let ch = chars[index];
        if protected.get(index).copied().unwrap_or(false) {
            // 公式源码原样保留（含引号、空格、半角括号），但它仍写进 out，
            // 让公式后紧跟的标点看得到左侧已有内容。
            out.push(ch);
            index += 1;
            continue;
        }
        // 反斜杠转义：整对跳过。
        if ch == '\\' {
            out.push(ch);
            if let Some(next) = chars.get(index + 1) {
                out.push(*next);
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if ch == '<' && starts_with(chars, index, "<!--") {
            match find_sequence(chars, index + 4, "-->") {
                Some(end) => {
                    out.extend(&chars[index..end + 3]);
                    index = end + 3;
                }
                None => {
                    out.extend(&chars[index..]);
                    *in_comment = true;
                    return out;
                }
            }
            continue;
        }
        if ch == '`' {
            if let Some(end) = find_char(chars, index + 1, '`') {
                out.extend(&chars[index..=end]);
                index = end + 1;
                continue;
            }
            out.push(ch);
            index += 1;
            continue;
        }
        if ch == '$' {
            if let Some(end) = dollar_end(chars, index) {
                out.extend(&chars[index..end]);
                index = end;
                continue;
            }
            out.push(ch);
            index += 1;
            continue;
        }
        if ch == '!'
            && chars.get(index + 1) == Some(&'[')
            && let Some(end) = image_end(chars, index)
        {
            out.extend(&chars[index..end]);
            index = end;
            continue;
        }
        if ch == '['
            && let Some(end) = link_end(chars, index)
        {
            out.extend(&chars[index..end]);
            index = end;
            continue;
        }
        // 裸 URL：保护到空白或右括号、右尖括号、右方括号为止。
        if ch == 'h'
            && (starts_with(chars, index, "http://") || starts_with(chars, index, "https://"))
        {
            let end = chars[index..]
                .iter()
                .position(|ch| ch.is_whitespace() || matches!(ch, ')' | '>' | ']' | '}'))
                .map(|offset| index + offset)
                .unwrap_or(chars.len());
            out.extend(&chars[index..end]);
            index = end;
            continue;
        }
        // 成对括号整体判断语境，避免只转一侧（配对位置已预计算，单次 O(n)）。
        if ch == '('
            && depth < MAX_PAREN_DEPTH
            && let Some(Some(dist)) = paren_dist.get(index)
        {
            let close = index + *dist;
            let left = last_visible(&out);
            let right = next_visible(chars, close + 1);
            // 半角左括号配到全角右括号（旧版曾把独立行的半角括号只转了右半边），
            // 成对半角括号处于中文语境，或括号内部含中文（含独立成行的
            // `(中文说明)`、`API(说明)`），都统一转成全角；纯西文/函数写法
            // 如 `f(x)`、`API(version)` 保留半角。非中文语境的成对半角括号
            // 必须两边一起保留，不能让后面的单字符规则再把右括号转成全角。
            if chars[close] == '）'
                || in_cjk_context(left, right)
                || brackets_contain_cjk(chars, protected, index + 1, close)
            {
                let mut inner_comment = false;
                out.push('（');
                out.push_str(&convert_punctuation(
                    &chars[index + 1..close],
                    &mut inner_comment,
                    &protected[index + 1..close],
                    &paren_dist[index + 1..close],
                    depth + 1,
                ));
                out.push('）');
                index = close + 1;
                continue;
            }
        }
        // 省略号与重复句点：两个及以上连续的 `.` 在中文语境里视作省略号；连续
        // `。` 收敛成一个，三个及以上视作省略号；`…`（无论单双）统一成 `……`。
        // 只在中日韩语境里做，英文的 `wait...` 与代码里的 `...` 不动。
        if ch == '.' {
            let run = repeat_run(chars, index, '.');
            if run >= 2 {
                let left = last_visible(&out);
                let right = next_visible(chars, index + run);
                if in_cjk_context(left, right) {
                    out.push_str("……");
                    index += run;
                    continue;
                }
            }
        }
        if ch == '。' {
            let run = repeat_run(chars, index, '。');
            if run >= 2 {
                if run >= 3 {
                    out.push_str("……");
                } else {
                    out.push('。');
                }
                index += run;
                continue;
            }
        }
        if ch == '…' {
            let run = repeat_run(chars, index, '…');
            out.push_str("……");
            index += run;
            continue;
        }
        // 重复的逗号、顿号、分号、问号、叹号收成一个；破折号成对是规范写法，不动。
        if matches!(ch, '，' | ',' | '、' | '；' | ';' | '！' | '!' | '？' | '?') {
            let run = repeat_run(chars, index, ch);
            if run >= 2 {
                let left = last_visible(&out);
                let right = next_visible(chars, index + run);
                if in_cjk_context(left, right) {
                    out.push(fullwidth_of(ch).unwrap_or(ch));
                    index += run;
                    continue;
                }
            }
        }
        if let Some(fullwidth) = fullwidth_of(ch) {
            let left = last_visible(&out);
            let right = next_visible(chars, index + 1);
            if should_convert(ch, left, right) {
                out.push(fullwidth);
                index += 1;
                continue;
            }
        }
        if ch == ')' {
            // 属于成对 `(...)` 的右括号由左括号分支整体决定全角/半角；走到这里
            // 说明左括号有意保留了半角，右括号必须跟着保留，否则会拆成
            // 「(说明。）」这种不配对的半角左、全角右，括号楷体随之失效。
            if paren_dist.get(index).and_then(|dist| *dist).is_some() {
                out.push(ch);
                index += 1;
                continue;
            }
            let left = last_visible(&out);
            let right = next_visible(chars, index + 1);
            if in_cjk_context(left, right) {
                out.push('）');
                index += 1;
                continue;
            }
        }
        out.push(ch);
        index += 1;
    }
    out
}

pub(crate) fn fullwidth_of(ch: char) -> Option<char> {
    Some(match ch {
        ',' => '，',
        '.' => '。',
        ';' => '；',
        ':' => '：',
        '!' => '！',
        '?' => '？',
        _ => return None,
    })
}

/// 一对半角括号内部是否含中文（跳过公式、代码等保护区里的字符）。
/// 独立成行的 `(中文说明)` 两侧没有语境字符，靠这一条判定转全角；
/// `f(x)`、`API(version)` 内部没有中文，仍保持半角。
fn brackets_contain_cjk(chars: &[char], protected: &[bool], start: usize, end: usize) -> bool {
    (start..end).any(|index| {
        !protected.get(index).copied().unwrap_or(false)
            && chars.get(index).is_some_and(|ch| is_cjk_side(*ch))
    })
}

/// 是否处于中文语境。左侧是中文（或中文标点）算；左侧是西文字母数字则不算，
/// 免得把「Hello, world」里的逗号转全角；左侧没有实际字符时看右侧。
fn in_cjk_context(left: Option<char>, right: Option<char>) -> bool {
    match left {
        Some(ch) if is_cjk_side(ch) => true,
        Some(ch) if ch.is_ascii_alphanumeric() => false,
        _ => right.is_some_and(is_cjk_side),
    }
}

fn should_convert(ch: char, left: Option<char>, right: Option<char>) -> bool {
    if !in_cjk_context(left, right) {
        return false;
    }
    match ch {
        // 数字之间的小数点、千分位逗号、时刻冒号不动。
        ',' if is_digit(left) && is_digit(right) => false,
        '.' if left.is_some_and(|ch| ch.is_ascii_alphanumeric()) => false,
        '.' if right.is_some_and(|ch| ch.is_ascii_alphanumeric()) => false,
        ':' if left.is_some_and(|ch| ch.is_ascii_alphanumeric()) => false,
        ':' if is_digit(left) && is_digit(right) => false,
        _ => true,
    }
}

fn is_digit(ch: Option<char>) -> bool {
    ch.is_some_and(|ch| ch.is_ascii_digit())
}

/// 从 `index` 起连续相同字符的个数（至少 1）。
fn repeat_run(chars: &[char], index: usize, target: char) -> usize {
    chars[index..]
        .iter()
        .take_while(|ch| **ch == target)
        .count()
        .max(1)
}

/// 已经写出的最后一个非空白字符。用输出判断而不是输入：成对括号转全角后，
/// 紧跟其后的标点要看到的是「）」而不是原来的半角「)」。
fn last_visible(out: &str) -> Option<char> {
    out.chars().rev().find(|ch| !ch.is_whitespace())
}

fn next_visible(chars: &[char], from: usize) -> Option<char> {
    chars
        .get(from..)?
        .iter()
        .copied()
        .find(|ch| !ch.is_whitespace())
}

fn starts_with(chars: &[char], index: usize, text: &str) -> bool {
    text.chars()
        .enumerate()
        .all(|(offset, ch)| chars.get(index + offset) == Some(&ch))
}

fn find_char(chars: &[char], from: usize, target: char) -> Option<usize> {
    (from..chars.len()).find(|&index| chars[index] == target)
}

fn find_sequence(chars: &[char], from: usize, needle: &str) -> Option<usize> {
    let needle: Vec<char> = needle.chars().collect();
    if needle.is_empty() || from > chars.len() {
        return None;
    }
    let end = chars.len().saturating_sub(needle.len());
    if from > end {
        return None;
    }
    (from..=end).find(|&start| chars[start..start + needle.len()] == needle[..])
}

/// 文本里成对 `$…$` / `$$…$$` 数学段的字节范围（跳过围栏代码、行内代码与 HTML 注释）。
///
/// 供引号规范化避开公式内的英文引号与撇号（如 `f'(x)`、`\text{"速度"}`）。跨行扫描：
/// 未转义的 `$$` 开启后跨行找下一个未转义的 `$$`；找不到闭标记时**不保护**这段未闭合
/// `$$`（继续往后扫），避免把后半篇正文全部罩住导致引号不再规范。单行 `$…$` 不跨行。
/// 返回原字符串的字节下标（按位置排序、合并不重叠区间）。
pub(crate) fn math_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    /// 首字节对应的 UTF-8 字符字节长度（合法 UTF-8 下只读首字节即可判定）。
    fn utf8_len(first: u8) -> usize {
        if first < 0x80 {
            1
        } else if first & 0xE0 == 0xC0 {
            2
        } else if first & 0xF0 == 0xE0 {
            3
        } else {
            4
        }
    }

    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    // i 始终保持在字符边界（所有切片只发生在 ASCII 标记处或用字符长度步进）。
    let mut i = 0usize;
    while i < bytes.len() {
        // 围栏代码块：只在行首（允许空白缩进）识别，整段跳到闭围栏之后。
        if bytes[i] == b'`' || bytes[i] == b'~' {
            // 只回退相邻空格/制表符找行首：停在最近非空白字节，不反复 rfind 整段前缀（长行多反引号 O(n)）。
            let mut line_start = i;
            while line_start > 0 && matches!(bytes[line_start - 1], b' ' | b'\t') {
                line_start -= 1;
            }
            if line_start == 0 || bytes[line_start - 1] == b'\n' {
                let line_end = text[i..]
                    .find('\n')
                    .map_or(bytes.len(), |offset| i + offset);
                if let Some(marker) =
                    crate::markdown_syntax::fence_marker(text[i..line_end].trim_start())
                {
                    let mut cursor = if line_end < bytes.len() {
                        line_end + 1
                    } else {
                        bytes.len()
                    };
                    while cursor < bytes.len() {
                        let next_end = text[cursor..]
                            .find('\n')
                            .map_or(bytes.len(), |offset| cursor + offset);
                        let closes = text[cursor..next_end].trim_start().starts_with(marker);
                        cursor = if next_end < bytes.len() {
                            next_end + 1
                        } else {
                            bytes.len()
                        };
                        if closes {
                            break;
                        }
                    }
                    i = cursor;
                    continue;
                }
            }
        }

        // HTML 注释可跨行；未闭合注释一直保护到文末。全程用字节切片判断，不碰字符边界。
        if bytes[i..].starts_with(b"<!--") {
            match bytes[i + 4..]
                .windows(3)
                .position(|window| window == b"-->")
            {
                Some(offset) => i = i + 4 + offset + 3,
                None => break,
            }
            continue;
        }

        // 反斜杠转义整对跳过（下一字符是汉字等多字节字符时按其完整长度跳）。
        if bytes[i] == b'\\' {
            if let Some(&next) = bytes.get(i + 1) {
                i += 1 + utf8_len(next);
            } else {
                i += 1;
            }
            continue;
        }

        // 行内代码不跨行；代码里的 $ 不当公式定界符。
        if bytes[i] == b'`' {
            if let Some(offset) = text[i + 1..].find(['`', '\n'])
                && text.as_bytes()[i + 1 + offset] == b'`'
                && offset > 0
            {
                i += offset + 2;
                continue;
            }
            i += 1;
            continue;
        }

        if bytes[i] == b'$' {
            if bytes.get(i + 1) == Some(&b'$') {
                let mut j = i + 2;
                let mut close = None;
                while j + 1 < bytes.len() {
                    if bytes[j] == b'\\' {
                        j += if bytes.get(j + 1).is_some() { 2 } else { 1 };
                        continue;
                    }
                    if bytes[j] == b'$' && bytes[j + 1] == b'$' {
                        close = Some(j);
                        break;
                    }
                    j += 1;
                }
                if let Some(end) = close {
                    ranges.push(i..end + 2);
                    i = end + 2;
                } else {
                    // 未闭合 $$ 不保护，跨过这两个 $ 继续扫描后面的正文。
                    i += 2;
                }
                continue;
            }

            // 单行 $…$：不跨行、内容非空、收尾 $ 未被转义。
            let line_end = text[i..]
                .find('\n')
                .map_or(bytes.len(), |offset| i + offset);
            let mut j = i + 1;
            let mut found_close = false;
            while j < line_end {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == b'$' {
                    if j > i + 1 {
                        ranges.push(i..j + 1);
                    }
                    i = j + 1;
                    found_close = true;
                    break;
                }
                j += 1;
            }
            if !found_close {
                i += 1;
            }
            continue;
        }

        // 普通字符按完整 UTF-8 长度推进，保证下一步仍落在字符边界。
        i += utf8_len(bytes[i]);
    }

    ranges.sort_by_key(|range| range.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(ranges.len());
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

/// 行内公式 / 公式块的收尾位置（返回值是开区间终点）。
fn dollar_end(chars: &[char], start: usize) -> Option<usize> {
    if starts_with(chars, start, "$$") {
        return find_sequence(chars, start + 2, "$$").map(|end| end + 2);
    }
    let mut index = start + 1;
    while index < chars.len() {
        if chars[index] == '$' && chars[index - 1] != '\\' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

/// 图片引用 `![alt](src)` 的收尾位置。
fn image_end(chars: &[char], start: usize) -> Option<usize> {
    let close_bracket = find_char(chars, start + 2, ']')?;
    if chars.get(close_bracket + 1) != Some(&'(') {
        return None;
    }
    let close_paren = find_char(chars, close_bracket + 2, ')')?;
    Some(close_paren + 1)
}

/// Markdown 链接 `[文字](url)` 的收尾位置。
fn link_end(chars: &[char], start: usize) -> Option<usize> {
    let close_bracket = find_char(chars, start + 1, ']')?;
    if chars.get(close_bracket + 1) != Some(&'(') {
        return None;
    }
    link_close_paren(chars, close_bracket + 2).map(|p| p + 1)
}

/// 给定 `(` 后一个位置，返回链接收尾的 `)` 位置（支持 `<...>` 包裹与平衡圆括号）。
fn link_close_paren(chars: &[char], mut i: usize) -> Option<usize> {
    while matches!(chars.get(i), Some(' ' | '\t')) {
        i += 1;
    }
    if chars.get(i) == Some(&'<') {
        let gt = find_unescaped_char(chars, i + 1, '>')?;
        let mut j = gt + 1;
        while matches!(chars.get(j), Some(' ' | '\t')) {
            j += 1;
        }
        return if chars.get(j) == Some(&')') {
            Some(j)
        } else {
            None
        };
    }
    let mut depth = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// 预计算每个 `(` 到配对 `)` / `）` 的距离，并在右括号位置也记下同一个距离
/// （栈一次扫描，替代逐个 `(` 向后扫的 O(n²) 做法）；距离按相对下标存，递归传
/// 子切片 `&paren_dist[a..b]` 时无需换算下标。右括号位置有值，供转换时判断它是否
/// 属于一对成对括号，不能再按孤立右括号单独转全角。
fn paren_distances(chars: &[char]) -> Vec<Option<usize>> {
    let mut out = vec![None; chars.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (index, ch) in chars.iter().enumerate() {
        match ch {
            '(' => stack.push(index),
            ')' | '）' => {
                if let Some(open) = stack.pop() {
                    let dist = index - open;
                    out[open] = Some(dist);
                    out[index] = Some(dist);
                }
            }
            _ => {}
        }
    }
    out
}

fn find_unescaped_char(chars: &[char], from: usize, target: char) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == target {
            return Some(i);
        }
        i += 1;
    }
    None
}

// ---------------------------------------------------------------- 转换器噪音

/// 去掉转换器留下的噪音：
/// - 目录行（点线接尾页码，或指向 `](#_Toc` / `](#` 的链接）；
/// - Markdown 链接只留文字（文字为空时留 URL），删 `<a id="..."></a>` 内联锚点；
/// - 脚注定义收集后把正文 `[^id]` 换成「（注：内容）」，定义行删掉；
/// - 非 mermaid 代码围栏去掉围栏行，内容按普通段落保留；
/// - `---` / `***` / `___` 分隔线整行删；
/// - 保留 `<!-- [...] -->` 标记行与 mermaid 围栏。
pub(crate) fn strip_converter_noise(text: &str) -> String {
    strip_converter_noise_inner(text, false)
}

/// 知识库口径：代码块是资料原文的一部分，保留围栏及块内原始内容，其余噪音规则与起草页一致。
#[cfg(any(test, feature = "ai-workbench"))]
pub(crate) fn strip_converter_noise_preserving_code_fences(text: &str) -> String {
    strip_converter_noise_inner(text, true)
}

fn strip_converter_noise_inner(text: &str, preserve_code_fences: bool) -> String {
    let text = unify_newlines(text);
    let lines: Vec<&str> = text.split('\n').collect();
    let (definitions, dropped) = collect_footnotes(&lines);
    let mut out: Vec<String> = Vec::new();
    let mut fence: Option<(&'static str, bool)> = None;
    let mut in_comment = false;
    for (index, raw) in lines.iter().enumerate() {
        let line = *raw;
        let trimmed = line.trim_start();
        if let Some((marker, mermaid)) = fence {
            if trimmed.starts_with(marker) {
                if mermaid || preserve_code_fences {
                    out.push(line.to_string());
                }
                fence = None;
                continue;
            }
            if mermaid || preserve_code_fences {
                out.push(line.to_string());
            } else {
                // 非 mermaid 围栏：围栏行删掉，内容当普通段落保留。
                out.push(line.trim_end().to_string());
            }
            continue;
        }
        if let Some(marker) = crate::markdown_syntax::fence_marker(trimmed) {
            let language = trimmed[marker.len()..].trim();
            let mermaid = language
                .split_whitespace()
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("mermaid"));
            if mermaid || preserve_code_fences {
                out.push(line.to_string());
            }
            fence = Some((marker, mermaid));
            continue;
        }
        if is_thematic_break(trimmed) || is_toc_line(trimmed) {
            continue;
        }
        if dropped.get(index).copied().unwrap_or(false) {
            continue;
        }
        match clean_line(line, &definitions, &mut in_comment) {
            Some(cleaned) => out.push(cleaned),
            None => out.push(String::new()),
        }
    }
    out.join("\n")
}

/// 把一行的转换器噪音清掉；整行是注释时返回空串，跨行注释用 `in_comment` 记状态。
fn clean_line(
    line: &str,
    definitions: &HashMap<String, String>,
    in_comment: &mut bool,
) -> Option<String> {
    if *in_comment {
        return match line.find("-->") {
            Some(end) => {
                *in_comment = false;
                clean_line(&line[end + 3..], definitions, in_comment)
            }
            None => None,
        };
    }
    if line.trim().is_empty() {
        return Some(String::new());
    }
    let trimmed = line.trim();
    if is_marker_comment(trimmed) {
        return Some(line.trim_end().to_string());
    }
    let mut text = remove_inline_comments(line, in_comment);
    text = anchor_re().replace_all(&text, "").into_owned();
    text = replace_footnote_refs(&text, definitions);
    text = strip_link_markup(&text);
    Some(text.trim_end().to_string())
}

/// `<!-- [附件] -->` 这类结构标记行要原样保留。
fn is_marker_comment(trimmed: &str) -> bool {
    trimmed.starts_with("<!--")
        && trimmed.ends_with("-->")
        && trimmed.contains('[')
        && trimmed.contains(']')
}

/// 删行内 HTML 注释；注释没在这一行收尾时记进 `in_comment`。
fn remove_inline_comments(line: &str, in_comment: &mut bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        let Some(start) = rest.find("<!--") else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        match after.find("-->") {
            Some(end) => rest = &after[end + 3..],
            None => {
                *in_comment = true;
                break;
            }
        }
    }
    out
}

fn anchor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)<a\b[^>]*?(?:/>|>[\s\u{200B}\u{FEFF}]*</a>)")
            .expect("内联锚点正则必须合法")
    })
}

fn footnote_definition_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*\[\^([^\]\s]+)\]:\s*(.*)$").expect("脚注定义正则必须合法"))
}

fn footnote_ref_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\^([^\]\s]+)\]").expect("脚注引用正则必须合法"))
}

fn dotted_leader_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:\.{2,}|·{2,}|…{2,}|．{2,}|-{3,}|_{3,})\s*\d{1,4}\s*$")
            .expect("目录点线正则必须合法")
    })
}

fn replace_footnote_refs(text: &str, definitions: &HashMap<String, String>) -> String {
    footnote_ref_re()
        .replace_all(text, |captures: &regex::Captures<'_>| {
            let id = &captures[1];
            match definitions.get(id) {
                Some(content) if !content.trim().is_empty() => {
                    format!("（注：{}）", content.trim())
                }
                Some(_) => "（注）".to_string(),
                None => captures[0].to_string(),
            }
        })
        .into_owned()
}

/// `[文字](url)` → 文字；`[](url)` → url；图片引用 `![...](...)` 原样保留。
///
/// 用字符扫描代替正则：跳过 `\x` 转义对、行内代码、公式区间，支持 `<...>` 包裹的括号 URL
/// 与裸 URL 内的平衡圆括号；匹配不到完整链接时原样输出，绝不把 `\[a](b)` 剥成 `\a` 或把
/// `[词条](<.../A_(B)>)` 留下 `>)` 残尾。
fn strip_link_markup(text: &str) -> String {
    let stripped = strip_links_inner(text, 0);
    merge_adjacent_emphasis(&stripped)
}

struct ParsedLink<'a> {
    label: &'a str,
    destination: &'a str,
    end: usize,
}

fn utf8_char_len(first: Option<u8>) -> usize {
    match first {
        Some(byte) if byte < 0x80 => 1,
        Some(byte) if byte & 0xE0 == 0xC0 => 2,
        Some(byte) if byte & 0xF0 == 0xE0 => 3,
        Some(byte) if byte & 0xF8 == 0xF0 => 4,
        _ => 1,
    }
}

fn span_containing(
    ranges: &[std::ops::Range<usize>],
    pos: usize,
) -> Option<&std::ops::Range<usize>> {
    let idx = ranges.partition_point(|range| range.end <= pos);
    ranges
        .get(idx)
        .filter(|range| range.start <= pos && pos < range.end)
}

/// 行内代码段（`` `…` `` 或 `` ``…`` ``）的字节区间，避免链接清洗改到代码里的字面 `[a](b)`。
/// 先收集全部反引号串，再用反向「同长度下一串」表一次配对，避免不配对时反复向后重扫的 O(n²)。
fn code_span_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 1 + utf8_char_len(bytes.get(i + 1).copied())).min(bytes.len());
            continue;
        }
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            runs.push((start, i - start));
        } else {
            i += utf8_char_len(bytes.get(i).copied());
        }
    }
    let mut next_same = vec![usize::MAX; runs.len()];
    let mut last_seen: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for r in (0..runs.len()).rev() {
        if let Some(&next) = last_seen.get(&runs[r].1) {
            next_same[r] = next;
        }
        last_seen.insert(runs[r].1, r);
    }
    let mut ranges = Vec::new();
    let mut r = 0usize;
    while r < runs.len() {
        let close = next_same[r];
        if close != usize::MAX {
            let end = runs[close].0 + runs[close].1;
            ranges.push(runs[r].0..end);
            r = close + 1;
        } else {
            r += 1;
        }
    }
    ranges
}

/// 单次链接剥离的行内索引：括号配对、未转义 `>` 位置与空白跳转全部预算为字节下标表，
/// 使后续每次 `parse_inline_link` 都是 O(1) 查询，消除连续未闭合 `[` / `[](` 的平方扫描。
struct LinkIndex {
    close_bracket: Vec<Option<usize>>,
    close_paren: Vec<Option<usize>>,
    next_gt: Vec<Option<usize>>,
    skip_ws: Vec<usize>,
}

impl LinkIndex {
    fn new(text: &str, code: &[std::ops::Range<usize>]) -> Self {
        let bytes = text.as_bytes();
        let len = bytes.len();
        let mut close_bracket = vec![None; len];
        let mut close_paren = vec![None; len];
        let mut bracket_stack = Vec::new();
        let mut paren_stack = Vec::new();
        // 与原扫描器一致：`[`/`]` 配对跳过转义与行内代码；URL `(`/`)` 配对只跳过转义。
        let mut ci = 0usize;
        let mut i = 0usize;
        while i < len {
            while ci < code.len() && code[ci].end <= i {
                ci += 1;
            }
            if ci < code.len() && code[ci].start <= i && i < code[ci].end {
                i = code[ci].end;
                continue;
            }
            if bytes[i] == b'\\' {
                i = (i + 1 + utf8_char_len(bytes.get(i + 1).copied())).min(len);
                continue;
            }
            match bytes[i] {
                b'[' => bracket_stack.push(i),
                b']' => {
                    if let Some(open) = bracket_stack.pop() {
                        close_bracket[open] = Some(i);
                    }
                }
                _ => {}
            }
            i += utf8_char_len(bytes.get(i).copied());
        }

        let mut i = 0usize;
        while i < len {
            if bytes[i] == b'\\' {
                i = (i + 1 + utf8_char_len(bytes.get(i + 1).copied())).min(len);
                continue;
            }
            match bytes[i] {
                b'(' => paren_stack.push(i),
                b')' => {
                    if let Some(open) = paren_stack.pop() {
                        close_paren[open] = Some(i);
                    }
                }
                _ => {}
            }
            i += utf8_char_len(bytes.get(i).copied());
        }

        // `>` 是否被 `\` 转义（与 find_unescaped_char 同口径）。
        let mut escaped = vec![false; len];
        let mut i = 0usize;
        while i < len {
            if bytes[i] == b'\\' {
                if i + 1 < len {
                    escaped[i + 1] = true;
                }
                i = (i + 1 + utf8_char_len(bytes.get(i + 1).copied())).min(len);
            } else {
                i += utf8_char_len(bytes.get(i).copied());
            }
        }
        let mut next_gt = vec![None; len + 1];
        let mut skip_ws = vec![len; len + 1];
        for pos in (0..len).rev() {
            next_gt[pos] = if bytes[pos] == b'>' && !escaped[pos] {
                Some(pos)
            } else {
                next_gt[pos + 1]
            };
            skip_ws[pos] = if matches!(bytes[pos], b' ' | b'\t') {
                skip_ws[pos + 1]
            } else {
                pos
            };
        }

        Self {
            close_bracket,
            close_paren,
            next_gt,
            skip_ws,
        }
    }

    fn parse_inline_link<'a>(&self, text: &'a str, open: usize) -> Option<ParsedLink<'a>> {
        let bytes = text.as_bytes();
        if bytes.get(open) != Some(&b'[') {
            return None;
        }
        let close_bracket = self.close_bracket.get(open).copied().flatten()?;
        if bytes.get(close_bracket + 1) != Some(&b'(') {
            return None;
        }
        let open_paren = close_bracket + 1;
        let ds = *self.skip_ws.get(open_paren + 1)?;
        if bytes.get(ds) == Some(&b'<') {
            let gt = self.next_gt.get(ds + 1).copied().flatten()?;
            let after = self.skip_ws.get(gt + 1).copied()?;
            if bytes.get(after) != Some(&b')') {
                return None;
            }
            return Some(ParsedLink {
                label: &text[open + 1..close_bracket],
                destination: &text[ds + 1..gt],
                end: after + 1,
            });
        }
        let close_paren = self.close_paren.get(open_paren).copied().flatten()?;
        Some(ParsedLink {
            label: &text[open + 1..close_bracket],
            destination: &text[ds..close_paren],
            end: close_paren + 1,
        })
    }
}

fn strip_links_inner(text: &str, depth: usize) -> String {
    if !text.contains('[') || depth >= 8 {
        return text.to_string();
    }
    let math = math_ranges(text);
    let code = code_span_ranges(text);
    let index = LinkIndex::new(text, &code);
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut mi = 0usize;
    let mut ci = 0usize;
    while i < bytes.len() {
        while mi < math.len() && math[mi].end <= i {
            mi += 1;
        }
        while ci < code.len() && code[ci].end <= i {
            ci += 1;
        }
        if let Some(range) = math
            .get(mi)
            .filter(|range| range.start <= i && i < range.end)
            .or_else(|| {
                code.get(ci)
                    .filter(|range| range.start <= i && i < range.end)
            })
        {
            out.push_str(&text[i..range.end]);
            i = range.end;
            continue;
        }
        if bytes[i] == b'\\' {
            let end = (i + 1 + utf8_char_len(bytes.get(i + 1).copied())).min(bytes.len());
            out.push_str(&text[i..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'!'
            && bytes.get(i + 1) == Some(&b'[')
            && span_containing(&code, i + 1).is_none()
            && span_containing(&math, i + 1).is_none()
            && let Some(link) = index.parse_inline_link(text, i + 1)
        {
            out.push_str(&text[i..link.end]);
            i = link.end;
            continue;
        }
        if bytes[i] == b'['
            && let Some(link) = index.parse_inline_link(text, i)
        {
            if link.label.trim().is_empty() {
                out.push_str(link.destination.trim());
            } else {
                out.push_str(&strip_links_inner(link.label, depth + 1));
            }
            i = link.end;
            continue;
        }
        let end = (i + utf8_char_len(bytes.get(i).copied())).min(bytes.len());
        out.push_str(&text[i..end]);
        i = end;
    }
    out
}

/// 相邻的同种强调接缝在链接文字被剥掉后会变成 `*甲**乙*` / `**甲****乙**`。
/// 两段同一样式合成一段可少一层定界符。只在导出解析器**确认过**的顶层强调区间里
/// 合并，且替换前后纯文本必须逐字相同——普通乘号星号（`10*20**30*`）、行内代码、
/// 公式、转义字面都不在强调区间里，绝不能被正则误删。
pub(crate) fn merge_adjacent_emphasis(text: &str) -> String {
    if !text.contains('*') {
        return text.to_string();
    }
    let mut current = text.to_string();
    for _ in 0..16 {
        let spans = crate::export::emphasis_spans(&current);
        // 只取顶层（最外层）强调区间：嵌套的内层区间随外层文字自然保留。
        let mut top: Vec<(std::ops::Range<usize>, bool)> = Vec::new();
        let mut covered_until = 0usize;
        for (range, bold) in spans {
            if range.start < covered_until {
                continue;
            }
            covered_until = range.end;
            top.push((range, bold));
        }
        let mut out = String::with_capacity(current.len());
        let mut cursor = 0usize;
        let mut index = 0usize;
        while index < top.len() {
            let (start, bold) = (top[index].0.clone(), top[index].1);
            let width = if bold { 2 } else { 1 };
            let mut end = start.end;
            let mut interiors = current[start.start + width..start.end - width].to_string();
            let mut next = index + 1;
            while next < top.len() && top[next].1 == bold && top[next].0.start == end {
                let range = &top[next].0;
                interiors.push_str(&current[range.start + width..range.end - width]);
                end = range.end;
                next += 1;
            }
            if next > index + 1 {
                out.push_str(&current[cursor..start.start]);
                let delimiter = if bold { "**" } else { "*" };
                out.push_str(delimiter);
                out.push_str(&interiors);
                out.push_str(delimiter);
                cursor = end;
            }
            index = next;
        }
        if cursor == 0 {
            return current;
        }
        out.push_str(&current[cursor..]);
        if crate::export::plain_text(&out) != crate::export::plain_text(&current) {
            return current;
        }
        if out == current {
            return current;
        }
        current = out;
    }
    current
}

/// 收集脚注定义（`[^id]: 内容`，缩进续行并入内容），并标出要整行删掉的下标。
fn collect_footnotes(lines: &[&str]) -> (HashMap<String, String>, Vec<bool>) {
    let mut definitions: HashMap<String, String> = HashMap::new();
    let mut dropped = vec![false; lines.len()];
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    let mut current: Option<String> = None;
    for (index, line) in lines.iter().enumerate() {
        if fence.feed(line) {
            current = None;
            continue;
        }
        if let Some(captures) = footnote_definition_re().captures(line) {
            let content = captures[2].trim_start();
            // 研究报告的合法行内脚注写作 [^id]:(内容) / [^id]:（内容）：即使恰好出现在
            // 某行行首也不是「参考式脚注定义」，绝不能整行丢弃或收进 definitions。
            if content.starts_with('(') || content.starts_with('（') {
                current = None;
                continue;
            }
            let id = captures[1].trim().to_string();
            let content = captures[2].trim().to_string();
            definitions.insert(id.clone(), content);
            dropped[index] = true;
            current = Some(id);
            continue;
        }
        match &current {
            Some(id) if line.starts_with("    ") || line.starts_with('\t') => {
                let content = line.trim().to_string();
                if let Some(text) = definitions.get_mut(id) {
                    if !text.is_empty() && !content.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(&content);
                }
                dropped[index] = true;
            }
            _ => current = None,
        }
    }
    (definitions, dropped)
}

fn is_thematic_break(trimmed: &str) -> bool {
    let marks: String = trimmed.chars().filter(|ch| !ch.is_whitespace()).collect();
    marks.chars().count() >= 3
        && (marks.chars().all(|ch| ch == '-')
            || marks.chars().all(|ch| ch == '*')
            || marks.chars().all(|ch| ch == '_'))
}

fn is_toc_line(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    // 不再因为正文中途出现 `](#_Toc` 就整行删掉；指向锚点的目录行由下面的
    // 「整行以链接（或列表项里的链接）开头」规则识别。
    let starts_with_link = trimmed.starts_with('[')
        || trimmed.starts_with("* [")
        || trimmed.starts_with("- [")
        || trimmed.starts_with("+ [");
    if starts_with_link && trimmed.contains("](#") {
        return true;
    }
    trimmed.ends_with(|ch: char| ch.is_ascii_digit()) && dotted_leader_re().is_match(trimmed)
}

// ---------------------------------------------------------------- 表格

/// 逐张 GFM 表格按分隔行的列数补齐 / 截断每一行，单元格里的 `<br>` 归一写法后
/// 保留为格内换行，去单元格首尾空白；分隔行每格至少 `---` 并保留对齐冒号；表头行全空时把第一
/// 数据行提作表头（只换位，不增删行数）。`^^` 与 `||` 保持原样，非表格行不动。
pub(crate) fn normalize_tables(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if fence.feed(line) {
            out.push(line.to_string());
            index += 1;
            continue;
        }
        if index + 1 < lines.len()
            && is_table_header(line)
            && let Some(separator) = parse_separator(lines[index + 1])
        {
            let mut rows: Vec<&str> = vec![line, lines[index + 1]];
            let mut next = index + 2;
            while next < lines.len() && crate::markdown_syntax::is_loose_table_row(lines[next]) {
                rows.push(lines[next]);
                next += 1;
            }
            out.extend(render_table(&rows, separator));
            index = next;
            continue;
        }
        out.push(line.to_string());
        index += 1;
    }
    out.join("\n")
}

fn is_table_header(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty()
        && trimmed.contains('|')
        && !trimmed.starts_with('#')
        && !trimmed.starts_with('>')
        && !is_thematic_break(trimmed)
}

/// 拆一行表格：返回单元格、是否带首尾竖线。`\|` 保持转义不拆。
fn split_row(line: &str) -> (Vec<String>, bool, bool) {
    let trimmed = line.trim();
    let leading = trimmed.starts_with('|');
    let body = if leading { &trimmed[1..] } else { trimmed };
    let trailing = body.ends_with('|') && !body.ends_with("\\|");
    let body = if trailing {
        &body[..body.len() - 1]
    } else {
        body
    };
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek()
                && next == '|'
            {
                cell.push('\\');
                cell.push('|');
                chars.next();
                continue;
            }
            cell.push(ch);
            continue;
        }
        if ch == '|' {
            cells.push(cell.clone());
            cell.clear();
            continue;
        }
        cell.push(ch);
    }
    cells.push(cell);
    (cells, leading, trailing)
}

/// 去首尾空白；单元格里各种写法的 `<br>` 归一成 `<br>`，留作格内换行（三端都认）。
fn normalize_cell(cell: &str) -> String {
    crate::document::table::normalize_cell_breaks(cell.trim())
}

fn join_row(cells: &[String], leading: bool, trailing: bool) -> String {
    let body = cells.join(" | ");
    match (leading, trailing) {
        (true, true) => format!("| {body} |"),
        (true, false) => format!("| {body}"),
        (false, true) => format!("{body} |"),
        (false, false) => body,
    }
}

/// 解析分隔行：返回归一后的单元格、首尾竖线。不是分隔行返回 `None`。
fn parse_separator(line: &str) -> Option<(Vec<String>, bool, bool)> {
    let (cells, leading, trailing) = split_row(line);
    let mut normalized = Vec::with_capacity(cells.len());
    for cell in &cells {
        let cell = cell.trim();
        let left = cell.starts_with(':');
        let right = cell.ends_with(':') && cell.len() > 1;
        let core = cell.trim_matches(':').trim();
        if core.is_empty() || !core.chars().all(|ch| ch == '-') {
            return None;
        }
        let mut out = String::new();
        if left {
            out.push(':');
        }
        out.push_str(&"-".repeat(core.chars().count().max(3)));
        if right {
            out.push(':');
        }
        normalized.push(out);
    }
    Some((normalized, leading, trailing))
}

fn render_table(rows: &[&str], separator: (Vec<String>, bool, bool)) -> Vec<String> {
    let (specs, separator_leading, separator_trailing) = separator;
    let columns = specs.len().max(1);
    let mut rendered: Vec<String> = Vec::with_capacity(rows.len());
    for (row_index, row) in rows.iter().enumerate() {
        // `||` 是合并单元格的占位，整行原样保留。
        if row.contains("||") {
            rendered.push(row.trim_end().to_string());
            continue;
        }
        if row_index == 1 {
            let mut cells = specs.clone();
            cells.resize(columns, "---".to_string());
            rendered.push(join_row(&cells, separator_leading, separator_trailing));
            continue;
        }
        let (cells, leading, trailing) = split_row(row);
        let mut cells: Vec<String> = cells.iter().map(|cell| normalize_cell(cell)).collect();
        cells.resize(columns, String::new());
        rendered.push(join_row(&cells, leading, trailing));
    }
    // 表头行全空：把第一数据行提作表头，只换位，行数不变。
    if rendered.len() > 2 && header_is_empty(rows[0]) {
        rendered.swap(0, 2);
    }
    rendered
}

fn header_is_empty(row: &str) -> bool {
    let (cells, _, _) = split_row(row);
    cells.iter().all(|cell| normalize_cell(cell).is_empty())
}

// ---------------------------------------------------------------- 收尾

/// 连续空行压成一行、去行尾空白、去首尾空行；非空时以单个换行结尾。
pub(crate) fn tidy(text: &str) -> String {
    let text = unify_newlines(text);
    let mut lines: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end();
        if line.is_empty() && lines.last().is_some_and(|last| last.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.first().is_some_and(|line| line.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        String::new()
    } else {
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 代码围栏_知识库保留而正文清洗剥壳() {
        let input = "前文\n\n```python\nx = [1](https://a)\n---\n## 不是标题\n\n\ny = 2\n```\n\n---\n\n后文 [链接](https://b)";
        let kept = strip_converter_noise_preserving_code_fences(input);
        assert!(
            kept.contains("```python\nx = [1](https://a)\n---\n## 不是标题\n\n\ny = 2\n```"),
            "{kept}"
        );
        assert!(!kept.contains("\n---\n\n后文"), "{kept}");
        assert!(!kept.contains("https://b"), "{kept}");

        let stripped = strip_converter_noise(input);
        assert!(!stripped.contains("```"), "{stripped}");
        assert!(stripped.contains("x = [1](https://a)"), "{stripped}");
    }

    #[test]
    fn 空格_删汉字与数字之间的空格() {
        assert_eq!(normalize_spaces("2026 年 5 人"), "2026年5人");
        assert_eq!(normalize_spaces("工作 的 通知"), "工作的通知");
        assert_eq!(normalize_spaces("正文  ，下一句"), "正文，下一句");
    }

    #[test]
    fn 空格_保留西文单词之间的空格() {
        assert_eq!(normalize_spaces("Hello world 再次"), "Hello world 再次");
        assert_eq!(normalize_spaces("PDF 文件"), "PDF 文件");
    }

    #[test]
    fn 空格_压缩连续空格并去行尾空白() {
        assert_eq!(normalize_spaces("foo   bar  "), "foo bar");
        assert_eq!(normalize_spaces("第一段   \n\n第二段"), "第一段\n\n第二段");
    }

    #[test]
    fn 空格_全角数字转半角并删零宽字符() {
        assert_eq!(
            normalize_spaces("２０２６年\u{200B}５人\u{FEFF}"),
            "2026年5人"
        );
    }

    #[test]
    fn 空格_代码围栏与行内代码不动() {
        let fenced = "```\nlet x = \"a  b\";\n```\n正文  文字";
        assert_eq!(
            normalize_spaces(fenced),
            "```\nlet x = \"a  b\";\n```\n正文文字"
        );
        assert_eq!(normalize_spaces("正文 `a  b` 继续"), "正文 `a  b` 继续");
    }

    #[test]
    fn 空格_四反引号内嵌三反引号不提前闭合() {
        let text = "````md\n```rust\nlet a = \"x  y\";\n```\n````\n正文  文字";
        let expected = "````md\n```rust\nlet a = \"x  y\";\n```\n````\n正文文字";
        assert_eq!(normalize_spaces(text), expected);
    }

    #[test]
    fn 空格_列表标记和标题的空格保留() {
        assert_eq!(normalize_spaces("1. 第一项"), "1. 第一项");
        assert_eq!(normalize_spaces("# 标题"), "# 标题");
        assert_eq!(normalize_spaces("- 第一项"), "- 第一项");
    }

    #[test]
    fn 空格_保留行首缩进() {
        assert_eq!(normalize_spaces("  - 第一项"), "  - 第一项");
    }

    #[test]
    fn 标点_中文语境转全角() {
        assert_eq!(
            normalize_punctuation("工作,通知;时间:上午(附件)!"),
            "工作，通知；时间：上午（附件）！"
        );
    }

    #[test]
    fn 标点_独立半角括号成对转全角且仍识别为括号行() {
        let raw = "(半角圆括号单独成段，随正文字号排版。)";
        let normalized = normalize_punctuation(raw);
        assert_eq!(
            normalized, "（半角圆括号单独成段，随正文字号排版。）",
            "独立成行的中文括号也成对转全角"
        );
        assert!(
            crate::export::line_is_parenthesized_only(&normalized),
            "成对括号行应继续按独立括号行排版"
        );
        assert_eq!(
            normalize_punctuation("正文(半角说明)"),
            "正文（半角说明）",
            "中文语境的成对半角括号仍整体转全角"
        );
        assert_eq!(
            normalize_punctuation("API(说明)"),
            "API（说明）",
            "括号内内容有中文时也成对转全角"
        );
        assert_eq!(
            normalize_punctuation("函数f(x)的返回值"),
            "函数f(x)的返回值",
            "纯西文函数括号保持半角"
        );
        assert_eq!(
            normalize_punctuation("API(version)"),
            "API(version)",
            "括号内纯西文时保持半角"
        );
        assert_eq!(
            normalize_punctuation("(旧版混用括号）"),
            "（旧版混用括号）",
            "旧版半边全角括号修正为成对全角"
        );
    }

    #[test]
    fn 标点_重复标点和省略号收敛() {
        assert_eq!(
            normalize_punctuation("注意！！真的？？好的，，"),
            "注意！真的？好的，"
        );
        assert_eq!(normalize_punctuation("他说..."), "他说……");
        assert_eq!(normalize_punctuation("他说。。。"), "他说……");
        assert_eq!(normalize_punctuation("他说……"), "他说……");
        assert_eq!(
            normalize_punctuation("两个句号。。下一句"),
            "两个句号。下一句"
        );
        assert_eq!(normalize_punctuation("wait..."), "wait...");
    }

    #[test]
    fn 标点_数字西文与网址不动() {
        assert_eq!(
            normalize_punctuation("3.14 与 1,000、14:30"),
            "3.14 与 1,000、14:30"
        );
        assert_eq!(normalize_punctuation("e.g. 示例"), "e.g. 示例");
        let raw = "见 http://example.com/a?b=1&c=2 的说明";
        assert_eq!(normalize_punctuation(raw), raw);
    }

    #[test]
    fn 标点_受保护片段不动() {
        let raw = "![图](图 1.png) 与 [链接](http://a.b/c?d=1) 与 `a,b` 与 $x,y$ 与 \\. 与 <!-- 注,释 -->";
        assert_eq!(normalize_punctuation(raw), raw);
    }

    #[test]
    fn 标点_代码围栏内不动() {
        let raw = "```\nif a,b: pass\n```\n正文,下一句";
        assert_eq!(
            normalize_punctuation(raw),
            "```\nif a,b: pass\n```\n正文，下一句"
        );
    }

    #[test]
    fn 噪音_删目录行与分隔线() {
        let raw = "目录\n\n一、总体要求........1\n\n[二、工作安排](#_Toc123)\n\n---\n\n正文。";
        let cleaned = strip_converter_noise(raw);
        assert!(!cleaned.contains("总体要求........1"), "{cleaned}");
        assert!(!cleaned.contains("_Toc"), "{cleaned}");
        assert!(!cleaned.contains("---"), "{cleaned}");
        assert!(cleaned.contains("正文。"), "{cleaned}");
    }

    #[test]
    fn 噪音_链接留文字且删内联锚点() {
        let raw = r#"<a id="_Toc1"></a>见[附件说明](files/a.docx)与[](https://example.com)。"#;
        assert_eq!(
            strip_converter_noise(raw),
            "见附件说明与https://example.com。"
        );
    }

    #[test]
    fn 噪音_脚注转注文并删定义行() {
        let raw = "正文[^1]。\n\n[^1]: 这是脚注内容。";
        let cleaned = strip_converter_noise(raw);
        assert_eq!(cleaned, "正文（注：这是脚注内容。）。\n");
    }

    #[test]
    fn 噪音_非mermaid围栏去围栏且mermaid保留() {
        let raw = "```text\n1.代码\n```\n\n```mermaid\ngraph TD;\nA-->B;\n```";
        let cleaned = strip_converter_noise(raw);
        assert!(!cleaned.contains("```text"), "{cleaned}");
        assert!(cleaned.contains("1.代码"), "{cleaned}");
        assert!(cleaned.contains("```mermaid"), "{cleaned}");
        assert!(cleaned.contains("A-->B;"), "{cleaned}");
    }

    #[test]
    fn 噪音_保留附件标记行并删其余注释() {
        let raw = "<!-- [附件] -->\n\n正文。\n<!-- 隐藏说明 -->";
        let cleaned = strip_converter_noise(raw);
        assert!(cleaned.contains("<!-- [附件] -->"), "{cleaned}");
        assert!(!cleaned.contains("隐藏说明"), "{cleaned}");
    }

    #[test]
    fn 表格_按列数补齐截断并保留br() {
        let raw = "| 序号 | 事项 | 备注 |\n| --- | --- | --- |\n| 1 | 报送 <BR/> 审核 | 无 |\n| 2 | 完成 |";
        assert_eq!(
            normalize_tables(raw),
            "| 序号 | 事项 | 备注 |\n| --- | --- | --- |\n| 1 | 报送<br>审核 | 无 |\n| 2 | 完成 |  |"
        );
    }

    #[test]
    fn 表格_空表头提第一数据行() {
        let raw = "|  |  |\n| --- | --- |\n| 序号 | 事项 |\n| 1 | 报送 |";
        assert_eq!(
            normalize_tables(raw),
            "| 序号 | 事项 |\n| --- | --- |\n|  |  |\n| 1 | 报送 |"
        );
    }

    #[test]
    fn 表格_分隔行最短三横线并保留对齐() {
        let raw = "a | b | c\n:- | :-: | -:\n1 | 2 | 3";
        assert_eq!(
            normalize_tables(raw),
            "a | b | c\n:--- | :---: | ---:\n1 | 2 | 3"
        );
    }

    #[test]
    fn 表格_列数按分隔行截断() {
        let raw = "| a |\n| --- |\n| 1 | 2 | 3 |";
        assert_eq!(normalize_tables(raw), "| a |\n| --- |\n| 1 |");
    }

    #[test]
    fn 表格_合并占位符与非表格行不动() {
        let raw = "正文\n\n| a | b |\n| --- | --- |\n| ^^ | x || y |\n\n结尾";
        let cleaned = normalize_tables(raw);
        assert!(cleaned.contains("| ^^ | x || y |"), "{cleaned}");
        assert!(cleaned.contains("正文"), "{cleaned}");
        assert!(cleaned.contains("结尾"), "{cleaned}");
    }

    #[test]
    fn 收尾_压缩空行并统一结尾() {
        assert_eq!(tidy("\n\n第一段  \n\n\n\n第二段\n\n"), "第一段\n\n第二段\n");
        assert_eq!(tidy("   \n\n"), "");
    }

    #[test]
    fn 全流程_按固定顺序清洗() {
        let raw = "工作 的 通知\n\n［目录］\n\n一、总体要求 ....1\n\n正文，请详见下表。\n\n| 项目 | 说明 |\n| --- | --- |\n| 甲 | 乙<br>丙 |";
        let cleaned = clean_before_structure(raw);
        assert!(cleaned.starts_with("工作的通知"), "{cleaned}");
        assert!(cleaned.contains("正文，请详见下表。"), "{cleaned}");
        assert!(!cleaned.contains("....1"), "{cleaned}");
        assert!(cleaned.contains("| 甲 | 乙<br>丙 |"), "{cleaned}");
        assert!(cleaned.ends_with('\n'), "{cleaned}");
    }

    #[test]
    fn 链接剥除后相邻强调接缝合并且可见文字不变() {
        let raw = "[*链接一*](u1)[*链接二*](u2)";
        let cleaned = strip_link_markup(raw);
        assert_eq!(cleaned, "*链接一链接二*");
        assert_eq!(crate::export::plain_text(&cleaned), "链接一链接二");
        assert!(
            crate::export::inline_segments(&cleaned)
                .iter()
                .all(|segment| segment.kai)
        );
        // 半颗星粘连的坏写法也不吞可见汉字。
        let tail = strip_link_markup("[*甲*](u1)*注");
        assert!(crate::export::plain_text(&tail).contains("甲"));
        assert!(crate::export::plain_text(&tail).contains("注"));
    }
    #[test]
    fn 多行公式跨行扫描保护引号且未闭合不罩住后文() {
        let raw = "前导 \"引号\"\n\n$$\nf'(x) = \\text{\"速度\"} + y''\n第二行 \"保留\"\n$$\n\n正文 \"引号\"。\n";
        let ranges = math_ranges(raw);
        assert_eq!(ranges.len(), 1, "{ranges:?}");
        let math_src = &raw[ranges[0].clone()];
        assert!(
            math_src.starts_with("$$\n") && math_src.ends_with("\n$$"),
            "{math_src}"
        );
        assert!(math_src.contains("\\text{\"速度\"}") && math_src.contains("f'(x)"));

        // 规范引号（ribbon 悬停承诺）不动公式内引号，正文普通引号仍规范。
        let quoted = crate::punctuation::normalize_quotes_outside_code(raw);
        assert!(
            quoted.contains("f'(x) = \\text{\"速度\"} + y''"),
            "{quoted}"
        );
        assert!(quoted.contains("第二行 \"保留\""), "{quoted}");
        assert!(quoted.contains("正文 “引号”。"), "{quoted}");

        // CleanAll 同顺序：clean_before_structure 之后再 normalize_quotes_outside_code。
        let clean_all =
            crate::punctuation::normalize_quotes_outside_code(&clean_before_structure(raw));
        assert!(
            clean_all.contains("f'(x) = \\text{\"速度\"} + y''"),
            "{clean_all}"
        );
        assert!(clean_all.contains("第二行 \"保留\""), "{clean_all}");
        assert!(clean_all.contains("正文 “引号”。"), "{clean_all}");

        // 围栏代码与未闭合 $$ 不保护：未闭合公式不能把后半篇引号罩住。
        let unclosed = "公式 $$ 未闭合\n\n正文 \"引号\"\n";
        assert!(
            math_ranges(unclosed).is_empty(),
            "{:?}",
            math_ranges(unclosed)
        );
        assert_eq!(
            crate::punctuation::normalize_quotes_outside_code(unclosed),
            "公式 $$ 未闭合\n\n正文 “引号”\n"
        );
        let fenced = "```\n$$ 不在代码里配对\n```\n\n$$a=b$$\n正文 \"引号\"";
        assert_eq!(math_ranges(fenced).len(), 1);
    }

    #[test]
    fn 合并相邻强调不删普通乘号星号也不改代码() {
        for source in ["10*20**30*", "`*a**b*`", "*甲**_*", "*公式 $a**b*$ 尾"] {
            assert_eq!(
                merge_adjacent_emphasis(source),
                source,
                "{source}：不是解析器确认的两段同种强调时不能动"
            );
        }
        // 确实是两段同种强调的接缝仍合并，可见文字不变。
        assert_eq!(merge_adjacent_emphasis("*甲**乙*"), "*甲乙*");
        assert_eq!(merge_adjacent_emphasis("**甲****乙**"), "**甲乙**");
        assert_eq!(merge_adjacent_emphasis("*甲**乙*后文"), "*甲乙*后文");
    }

    #[test]
    fn 公式切分不再丢括号配对上下文() {
        assert_eq!(normalize_punctuation("中文($x$)"), "中文（$x$）");
        assert_eq!(
            normalize_punctuation("中文(说明 $x$ 结束)"),
            "中文（说明 $x$ 结束）"
        );
        assert_eq!(normalize_punctuation("前文($x$)后文"), "前文（$x$）后文");
        // 公式内半角引号与括号保持源码原样。
        assert_eq!(
            normalize_punctuation("中文(公式 $\\text{\"速度\"}$ 结束)"),
            "中文（公式 $\\text{\"速度\"}$ 结束）"
        );
    }

    #[test]
    fn strip_links_never_leaves_backslash_or_paren_tail() {
        assert_eq!(strip_link_markup(r"\[a](b)"), r"\[a](b)");
        assert_eq!(
            strip_link_markup("[词条](<https://example.com/A_(B)>)"),
            "词条"
        );
        assert_eq!(
            strip_link_markup("见 [资料](https://example.com/a_(b)) 结束"),
            "见 资料 结束"
        );
        assert_eq!(
            strip_link_markup("字面 `[a](b)` 与 [真链接](https://a.example/x)"),
            "字面 `[a](b)` 与 真链接"
        );
        assert_eq!(
            strip_link_markup("![](images/abc) 和 [链接](https://x.example)"),
            "![](images/abc) 和 链接"
        );
        assert_eq!(
            strip_link_markup("未闭合 [链接](https://x.example"),
            "未闭合 [链接](https://x.example"
        );
        assert_eq!(
            strip_link_markup("[](<https://a.example/b_(c)>)"),
            "https://a.example/b_(c)"
        );
    }

    #[test]
    fn toc_strip_keeps_inline_reference_in_sentence() {
        let text = "[第一章](#_Toc1)\n详见[第三章](#_Toc123)的具体规定。\n";
        let cleaned = strip_converter_noise(text);
        assert!(cleaned.contains("详见第三章的具体规定。"), "{cleaned}");
        assert!(!cleaned.contains("第一章"), "纯目录行仍应删除：{cleaned}");
    }

    #[test]
    fn unclosed_brackets_and_parens_strip_in_linear_time() {
        let started = std::time::Instant::now();
        let brackets = "[".repeat(50_000);
        assert_eq!(strip_link_markup(&brackets), brackets);

        let unclosed_links = "[](".repeat(30_000);
        assert_eq!(strip_link_markup(&unclosed_links), unclosed_links);

        let with_real_link = format!("{}[保留文字](https://example.com)", "[".repeat(50_000));
        let cleaned = strip_link_markup(&with_real_link);
        assert!(cleaned.ends_with("保留文字"), "{cleaned}");
        assert!(!cleaned.contains("example.com"), "{cleaned}");

        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "5 万个未闭合括号剥离耗时过长：{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn unmatched_backtick_runs_do_not_cause_quadratic_rescan() {
        let mut line = String::new();
        // 反引号串长度两两不同，没有任何一对能配对；每段后紧跟方括号。
        for ticks in 1..=2_500usize {
            line.push_str(&"`".repeat(ticks));
            line.push_str("[字面]");
        }
        line.push_str("\n`[代码里的](url)` 与 [正文](https://example.com)");
        let started = std::time::Instant::now();
        let first = strip_link_markup(&line[..line.rfind('\n').unwrap()]);
        assert!(
            first.contains("[字面]"),
            "未配对反引号不应吞掉后续括号：{:.40}",
            first
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );

        let tail = strip_link_markup("`[代码里的](url)` 与 [正文](https://example.com)");
        assert_eq!(tail, "`[代码里的](url)` 与 正文");
    }

    #[test]
    fn deep_and_unclosed_parens_terminate_on_small_worker_stack() {
        let handle = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let deep_open = "中(".repeat(5000);
                let deep_close = ")。".repeat(5000);
                let deep = format!("{deep_open}重点{deep_close}");
                let converted = normalize_punctuation(&deep);
                assert!(converted.contains("（") && converted.contains("）"));

                let unmatched = "中文(无右括号".repeat(8000);
                let out = normalize_punctuation(&unmatched);
                assert_eq!(out.matches('(').count(), 8000);
            })
            .expect("启动 2 MiB 栈测试线程");
        handle.join().expect("深括号处理不溢出、不死循环");
    }
}
