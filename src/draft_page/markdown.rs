//! Markdown/表格编辑工具函数与编辑器插入动作。
//!
//! 由 src/draft_page.rs 拆分而来：本文件是模块 `draft_page::markdown`，与其它子模块共享
//! `draft_page` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::draft_page::{DraftPage, PreviewMode, blank_line_padding, editor_id};
use crate::export;
use crate::theme;
use eframe::egui;
use std::ops::Range;

pub(crate) fn markdown_heading_level(line: &str) -> Option<u8> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
    ((1..=6).contains(&hashes)
        && trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(u8::is_ascii_whitespace))
    .then_some(hashes as u8)
}

pub(crate) fn is_table_source_line(line: &str) -> bool {
    crate::markdown_syntax::is_table_row(line)
}

pub(crate) fn is_table_separator_line(line: &str) -> bool {
    crate::markdown_syntax::is_table_separator(line)
}

#[cfg(test)]
pub(crate) fn table_column_count(line: &str) -> usize {
    split_row(line).len().max(1)
}

/// 每一行在源码中的字节范围，不含行尾的换行符。空文本也返回一行，
/// 免得调用方到处判空。
pub(crate) fn line_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for piece in text.split_inclusive('\n') {
        let line = piece.strip_suffix('\n').unwrap_or(piece);
        let line = line.strip_suffix('\r').unwrap_or(line);
        ranges.push(start..start + line.len());
        start += piece.len();
    }
    // 文本以换行结尾时，`split_inclusive` 不会再给出末尾那个空行；光标停在
    // 那里同样要有行可落，所以补一行。
    if text.ends_with('\n') || ranges.is_empty() {
        ranges.push(text.len()..text.len());
    }
    ranges
}

/// 给定字节位置落在第几行。越界时归到最后一行。
pub(crate) fn line_at_byte(ranges: &[Range<usize>], byte: usize) -> usize {
    ranges
        .iter()
        .position(|range| byte <= range.end)
        .unwrap_or(ranges.len() - 1)
}

/// 单元格在等宽显示下占几格：ASCII 一格，中日韩字符两格。只用于把源码里的
/// 竖线对齐，不影响导出后的列宽。
pub(crate) fn display_width(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

/// 拆一行表格：去掉首尾竖线后按竖线切开，每格去空白。
pub(crate) fn split_row(line: &str) -> Vec<String> {
    let mut value = line.trim();
    if let Some(rest) = value.strip_prefix('|') {
        value = rest;
    }
    if let Some(rest) = value.strip_suffix('|') {
        value = rest;
    }
    value
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

/// 把某一行改成指定层级的标题；`level` 为 0 表示降回正文。
pub(crate) fn set_heading(line: &str, level: u8) -> String {
    let body = line.trim_start().trim_start_matches('#').trim_start();
    if level == 0 {
        body.to_string()
    } else {
        format!("{} {body}", "#".repeat(level as usize))
    }
}

/// 列表项开关：已经是 `- ` / `* ` 开头就去掉，否则加上。公文不分有序无序，
/// `- ` 与 `1. ` 成文时都按设置里的列表编号样式排（见 `export::parse_list_item`）。
pub(crate) fn toggle_bullet(line: &str) -> String {
    let body = line.trim_start();
    match body.strip_prefix("- ").or_else(|| body.strip_prefix("* ")) {
        Some(rest) => rest.to_string(),
        None if body.is_empty() => body.to_string(),
        None => format!("- {body}"),
    }
}

/// 有序列表开关。源码统一写成 `1. `，实际编号由解析器按连续列表组计算。
pub(crate) fn toggle_ordered(line: &str) -> String {
    if let Some((_, text)) = export::parse_ordered_item(line) {
        text.to_string()
    } else if line.trim().is_empty() {
        "1. ".to_string()
    } else {
        format!("1. {}", line.trim_start())
    }
}

/// 在有序列表项中按回车：非空项按「当前序号+1」续写下一项，光标后方同一连续
/// 列表组里的已有项序号依次后移，避免与新行重号；空子项回车提升一级，空顶层
/// 项回车移除占位并结束列表。返回修改后的正文和新光标字节位置；非列表行返回 None，
/// 交还给 TextEdit 做普通换行。
pub(crate) fn continue_ordered_list(text: &str, cursor: usize) -> Option<(String, usize)> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let line_start = text[..cursor].rfind('\n').map_or(0, |index| index + 1);
    let line_end = text[cursor..]
        .find('\n')
        .map_or(text.len(), |index| cursor + index);
    let line = &text[line_start..line_end];
    // 独立列表的子项可以缩进四格以上，也要能回车续写。
    let (indent_len, number, content) = export::parse_indented_ordered_item(line)?;
    // `content` 是 `line` 的后缀（只去掉了行首缩进与序号），内容起点用长度差算。
    let content_start = line.len() - content.len();
    if cursor < line_start + content_start {
        return None;
    }

    if content.trim().is_empty() {
        // 空子项按一次 Enter 提升到父级空项；再按一次才退出顶层列表。
        if let Some(super::list_keys::Edit::Changed { markdown, cursor }) =
            super::list_keys::edit_at_cursor(text, cursor, true)
        {
            return Some((markdown, cursor));
        }
        let mut updated = text.to_string();
        updated.replace_range(line_start..line_end, "");
        // 列表末尾标点只在显式保存时整篇判断；这里只改光标所在这一行。
        let line_number = text[..line_start]
            .bytes()
            .filter(|byte| *byte == b'\n')
            .count();
        let new_cursor = if line_number == 0 {
            0
        } else {
            updated
                .match_indices('\n')
                .nth(line_number - 1)
                .map_or(updated.len(), |(index, _)| index + 1)
        };
        return Some((updated, new_cursor));
    }

    let indent = &line[..indent_len];
    let indent_columns = export::indent_columns(indent);
    let next_number = number.checked_add(1)?;
    let marker = format!("\n{indent}{next_number}. ");
    let mut updated = text.to_string();
    updated.insert_str(cursor, &marker);
    // 光标后方同一连续列表组（相同缩进、紧邻的有序列表行，遇空行或非列表行即止）
    // 里已有项的序号依次重排为新行序号 +1、+2……，只重写数字部分，
    // 各行的缩进、分隔符与内容原样保留。缩进更深的行是夹在中间的子项，跳过不编。
    let mut expected = next_number.checked_add(1)?;
    let mut pos = line_end + marker.len();
    while pos < updated.len() && updated.as_bytes()[pos] == b'\n' {
        let item_start = pos + 1;
        let item_end = updated[item_start..]
            .find('\n')
            .map_or(updated.len(), |index| item_start + index);
        let item = &updated[item_start..item_end];
        if export::parse_list_item(item.trim()).is_some()
            && export::indent_columns(item) > indent_columns
        {
            pos = item_end;
            continue;
        }
        let Some((item_indent, _, _)) = export::parse_indented_ordered_item(item) else {
            break;
        };
        if item[..item_indent] != *indent {
            break;
        }
        let digits = item[item_indent..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let item_len = item.len();
        let number_start = item_start + item_indent;
        let replacement = expected.to_string();
        updated.replace_range(number_start..number_start + digits, &replacement);
        pos = item_start + item_len - digits + replacement.len();
        expected = expected.checked_add(1)?;
    }
    Some((updated, cursor + marker.len()))
}

/// 把选区覆盖到的每一行都过一遍 `edit`，返回改过之后的全文与新的选区。
/// 选区落在行中间也按整行处理——标题层级、项目符号本来就是整行的事。
pub(crate) fn map_lines(
    text: &str,
    range: &Range<usize>,
    edit: impl Fn(&str) -> String,
) -> (String, Range<usize>) {
    let ranges = line_ranges(text);
    let first = line_at_byte(&ranges, range.start);
    let last = line_at_byte(&ranges, range.end.max(range.start));
    let span = ranges[first].start..ranges[last].end;
    let replaced = text[span.clone()]
        .split('\n')
        .map(&edit)
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = text.to_string();
    out.replace_range(span.clone(), &replaced);
    let end = span.start + replaced.len();
    (out, span.start..end)
}

/// 给选区加粗；选区自身或紧挨着的两侧已经带 `**` 就去掉标记。
/// 返回新正文与新选区。空选区会插入一对空标记，光标落在中间。
pub(crate) fn toggle_bold(text: &str, range: &Range<usize>) -> (String, Range<usize>) {
    let selected = &text[range.clone()];
    let mut out = text.to_string();
    if selected.len() >= 4 && selected.starts_with("**") && selected.ends_with("**") {
        let inner = selected[2..selected.len() - 2].to_string();
        out.replace_range(range.clone(), &inner);
        let end = range.start + inner.len();
        return (out, range.start..end);
    }
    if range.start >= 2
        && text.get(range.start - 2..range.start) == Some("**")
        && text.get(range.end..range.end + 2) == Some("**")
    {
        // 先删后面那对，前面的字节位置才不会跟着移动。
        out.replace_range(range.end..range.end + 2, "");
        out.replace_range(range.start - 2..range.start, "");
        return (out, range.start - 2..range.end - 2);
    }
    out.replace_range(range.clone(), &format!("**{selected}**"));
    (out, range.start + 2..range.end + 2)
}

/// 给选区切换楷体强调（`*文字*` / `_文字_`）。
///
/// 解包前先按导出器同一份行内配对（`inline_char_spans`）确认选区或左右紧邻字符确实是
/// 一对纯楷体强调定界符：绝不把公式 `$a*b*c$`、网址、代码、转义字面 `*` 或两段相邻强调
/// 之间的字面星号误删。加粗文字（`**…**`）因导出「加粗优先」不另排楷体，不盲目叠包成
/// `****`；空选区插入一对 `*`，光标落在中间；无法安全处理时原样返回（与输入相同）。
pub(crate) fn toggle_emphasis(text: &str, range: &Range<usize>) -> (String, Range<usize>) {
    use std::ops::Range as ByteRange;

    let covered = |spans: &[(ByteRange<usize>, char, bool, bool)], pos: usize| {
        spans.iter().any(|(s, ..)| s.start <= pos && pos < s.end)
    };

    // 判定 [open_pos, close_pos] 是否是一对单字节楷体强调定界符（* 或 _）。
    let is_kai_pair = |open_pos: usize, close_pos: usize| -> bool {
        let bytes = text.as_bytes();
        let Some(&m) = bytes.get(open_pos) else {
            return false;
        };
        if m != b'*' && m != b'_' || close_pos <= open_pos + 1 || bytes.get(close_pos) != Some(&m) {
            return false;
        }
        let spans = export::inline_char_spans(text);
        // 字面或未转义星号必产生 atom；被成对定界符消耗的字节不落在任何 atom.source 内。
        if covered(&spans, open_pos) || covered(&spans, close_pos) {
            return false;
        }
        let inner: Vec<_> = spans
            .iter()
            .filter(|(s, ..)| s.end > open_pos + 1 && s.start < close_pos)
            .collect();
        if inner.is_empty() {
            return false;
        }
        let Some(first) = inner.first() else {
            return false;
        };
        let Some(last) = inner.last() else {
            return false;
        };
        if first.0.start != open_pos + 1 || last.0.end != close_pos {
            return false;
        }
        inner.iter().all(|a| !a.2 && a.3)
    };

    if range.start > range.end || range.end > text.len() {
        return (text.to_string(), range.clone());
    }
    // 连首尾单标记一起选中：仅当这对标记本身是合法楷体对时才解包。
    if !range.is_empty() && is_kai_pair(range.start, range.end - 1) {
        let inner = text[range.start + 1..range.end - 1].to_string();
        let mut out = text.to_string();
        out.replace_range(range.clone(), &inner);
        let end = range.start + inner.len();
        return (out, range.start..end);
    }
    // 只选中间内容：仅当紧邻左右两侧的字符正是包裹它的同一对强调定界符时才解包。
    if !range.is_empty()
        && range.start >= 1
        && range.end < text.len()
        && is_kai_pair(range.start - 1, range.end)
    {
        let mut out = text.to_string();
        out.replace_range(range.end..range.end + 1, "");
        out.replace_range(range.start - 1..range.start, "");
        return (out, range.start - 1..range.end - 1);
    }

    if range.is_empty() {
        let mut out = text.to_string();
        out.insert_str(range.start, "**");
        let caret = range.start + 1;
        return (out, caret..caret);
    }

    // 以下情况不自动包裹（返回原文，由方法层给出如实原因）：
    // 1) 选区首尾是空白（包出 `* … *` 按规则不成强调）；
    // 2) 选区整体已是加粗（导出加粗优先，叠星号不会排楷体，重复点击还会膨胀成 ****）；
    // 3) 选区含 `*` 或可能成为定界符的 `_`（会与原标记交叉配对）。
    let selected = &text[range.clone()];
    let first_ws = selected.chars().next().is_some_and(char::is_whitespace);
    let last_ws = selected
        .chars()
        .next_back()
        .is_some_and(char::is_whitespace);
    if first_ws
        || last_ws
        || selected.contains('*')
        || has_unprotected_underscore(text, range)
        || wrap_intersects_literal_region(text, range)
    {
        return (text.to_string(), range.clone());
    }
    let spans = export::inline_char_spans(text);
    let inner: Vec<_> = spans
        .iter()
        .filter(|(s, ..)| s.end > range.start && s.start < range.end)
        .collect();
    if !inner.is_empty() && inner.iter().all(|a| a.2) {
        return (text.to_string(), range.clone());
    }

    let mut out = text.to_string();
    out.replace_range(range.clone(), &format!("*{selected}*"));
    (out, range.start + 1..range.end + 1)
}

/// 包裹分支不能落到公式、行内代码、网址内部或紧挨转义反斜杠：否则会把成对 `*` 写进
/// LaTeX / URL / 代码源码里改变字面或链接（如 `$a*b*c$` 里选中 `b` 包成 `*b*`）。
fn wrap_intersects_literal_region(text: &str, range: &Range<usize>) -> bool {
    // 行内数学区间相交
    if export::inline_math_spans(text)
        .iter()
        .any(|m| m.start < range.end && range.start < m.end)
    {
        return true;
    }
    // 行内反引号代码区间（单行 `…` 成对）相交
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'`' || (i > 0 && bytes[i - 1] == b'\\') {
            i += 1;
            continue;
        }
        // 跳过围栏（连续 3 个反引号）
        if i + 2 < bytes.len() && bytes[i + 1] == b'`' && bytes[i + 2] == b'`' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if let Some(rel) = text[i + 1..].find('`') {
            let end = i + 1 + rel + 1;
            if i < range.end && range.start < end {
                return true;
            }
            i = end;
            continue;
        }
        break;
    }
    // 紧贴选区前的奇数个反斜杠（会把我们插入的开 `*` 转义掉）
    if range.start > 0 {
        let before = &text[..range.start];
        let slashes = before.chars().rev().take_while(|&c| c == '\\').count();
        if slashes % 2 == 1 {
            return true;
        }
    }
    // 选区落在 URL/邮箱 token 内部：扩到所在非空白 token 判断
    let mut start = range.start.min(text.len());
    while start > 0 {
        let ch = text[..start].chars().next_back().unwrap_or(' ');
        if ch.is_whitespace() {
            break;
        }
        start -= ch.len_utf8();
    }
    let mut end = range.end.min(text.len());
    while end < text.len() {
        let ch = text[end..].chars().next().unwrap_or(' ');
        if ch.is_whitespace() {
            break;
        }
        end += ch.len_utf8();
    }
    let token = &text[start..end];
    token.contains("://") || token.starts_with("www.") || token.contains('@')
}

/// 选区内是否有不能随外层强调安全保留的 `_`（排除 ASCII 字母数字之间的 `file_name` 词内下划线）。
fn has_unprotected_underscore(text: &str, range: &Range<usize>) -> bool {
    let bytes = text.as_bytes();
    for pos in range.start..range.end {
        if bytes[pos] != b'_' {
            continue;
        }
        let prev = text[..pos].chars().next_back();
        let next = text[pos + 1..].chars().next();
        let alnum = |c: Option<char>| c.is_some_and(|ch| ch.is_ascii_alphanumeric());
        if !alnum(prev) || !alnum(next) {
            return true;
        }
    }
    false
}

/// 连续空行压成一行，行尾空格去掉，文末只留一个换行。
pub(crate) fn tidy_blank_lines(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut previous_blank = false;
    for line in text.split('\n') {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            if previous_blank {
                continue;
            }
            previous_blank = true;
        } else {
            previous_blank = false;
        }
        lines.push(trimmed.to_string());
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let mut joined = lines.join("\n");
    if !joined.is_empty() {
        joined.push('\n');
    }
    joined
}

/// 正文字数与段落数。按导出器的分块统计：Markdown 标记、表格竖线、图片引用
/// 与区段标记都不计入，所以数出来的是「排到纸上有多少字」。
#[cfg(test)]
pub(crate) fn body_stats(markdown: &str) -> (usize, usize) {
    let mut characters = 0usize;
    let mut paragraphs = 0usize;
    for block in export::parse_markdown(markdown) {
        let text = match &block {
            export::MarkdownBlock::Title(text)
            | export::MarkdownBlock::Subtitle(text)
            | export::MarkdownBlock::Heading(_, text) => text.clone(),
            export::MarkdownBlock::OrderedListItem {
                number,
                text,
                reference_list,
            } => {
                if *reference_list {
                    format!("{}{text}", export::render_reference_list_number(*number))
                } else {
                    format!("{number}.{text}")
                }
            }
            export::MarkdownBlock::Paragraph(text)
            | export::MarkdownBlock::Aligned { text, .. } => {
                paragraphs += 1;
                text.clone()
            }
            // `parse_markdown` 已把引用块拆成了段落
            export::MarkdownBlock::Quote { .. } => continue,
            // 单元格的 `<br>` 是换行标记，不算字。
            export::MarkdownBlock::Table { rows, .. } => rows
                .iter()
                .flat_map(|row| row.iter())
                .flat_map(|cell| crate::document::table::cell_lines(cell))
                .collect::<Vec<_>>()
                .join(""),
            export::MarkdownBlock::Image { .. }
            | export::MarkdownBlock::Diagram { .. }
            | export::MarkdownBlock::Code { .. }
            | export::MarkdownBlock::Marker(_)
            | export::MarkdownBlock::Html(_) => continue,
        };
        characters += export::plain_text(&text)
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .count();
    }
    (characters, paragraphs)
}

/// 编辑框记着的光标位置（字节）。这里**不看焦点**：点功能区按钮时焦点已经被
/// 按钮抢走了，但用户的意思显然是「对我刚才编辑的地方动手」，所以认 TextEdit
/// 自己存着的那个光标。从没点进过编辑框时返回 None，调用方按文末处理。
pub(crate) fn editor_cursor(ctx: &egui::Context, text: &str) -> Option<usize> {
    let range = egui::TextEdit::load_state(ctx, editor_id())?
        .cursor
        .char_range()?;
    Some(byte_at_char(text, range.primary.index.0))
}

/// 编辑框当前的选区（字节范围）。没有选区时首尾相同。
pub(crate) fn editor_selection(ctx: &egui::Context, text: &str) -> Option<Range<usize>> {
    let range = egui::TextEdit::load_state(ctx, editor_id())?
        .cursor
        .char_range()?;
    let primary = byte_at_char(text, range.primary.index.0);
    let secondary = byte_at_char(text, range.secondary.index.0);
    Some(primary.min(secondary)..primary.max(secondary))
}

/// 字符下标换算成字节位置；越界时取文末。
pub(crate) fn byte_at_char(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// 把 `line` 插到 `pos` 所在行的行首，把原来那一行整体顶下去；返回插入内容
/// 本身（不含为独占一行补出来的换行）在新 `text` 里的字节范围。
///
/// 区段标记、表题这些「必须独占一行」的东西都走这里。插在行首而不是光标处，
/// 是为了让光标停在某一行上时，插进来的这行正好落到它上方：表题因此落到表格
/// 首行之上，正是解析器认表题的位置。所在行本来就空就不再补空行。
fn splice_own_line_text(before: &str, pos: usize, line: &str) -> (String, Range<usize>) {
    let mut out = before.to_string();
    let inserted = splice_own_line(&mut out, pos, line);
    (out, inserted)
}

fn splice_own_line(text: &mut String, pos: usize, line: &str) -> Range<usize> {
    let pos = pos.min(text.len());
    let line_start = text[..pos].rfind('\n').map_or(0, |index| index + 1);
    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |index| line_start + index);
    // 所在行本来就空，或者它上面已经隔着一个空行，就不用再补——补出来是连着
    // 三个换行，源码上白多一行。
    let padded = !text[line_start..line_end].trim().is_empty()
        && line_start > 0
        && !text[..line_start].ends_with("\n\n");
    let insertion = if padded {
        format!("\n{line}\n")
    } else {
        format!("{line}\n")
    };
    // 补在前面的那个换行（有就一个字节）之后才是内容本身。
    let start = line_start + insertion.len() - line.len() - 1;
    text.insert_str(line_start, &insertion);
    start..start + line.len()
}

/// 居中 / 居右标记的源码写法。
pub(crate) fn align_marker(align: export::LineAlign) -> &'static str {
    match align {
        export::LineAlign::Center => "<!-- [居中] -->",
        export::LineAlign::Right => "<!-- [居右] -->",
    }
}

/// 管着第 `line` 行的那个对齐标记：从这一行往上找，空行之前遇到的第一个
/// 对齐标记（可以就是这一行本身）。返回标记所在行号与对齐方式。
pub(crate) fn governing_align_marker(
    text: &str,
    ranges: &[Range<usize>],
    line: usize,
) -> Option<(usize, export::LineAlign)> {
    (0..=line.min(ranges.len().saturating_sub(1)))
        .rev()
        .map(|index| (index, text[ranges[index].clone()].trim()))
        .take_while(|(_, source)| !source.is_empty())
        .find_map(|(index, source)| export::parse_align_marker(source).map(|align| (index, align)))
}

/// 对齐动作做了什么，状态栏据此报告。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlignEdit {
    Added,
    Switched,
    Removed,
}

/// 把选区覆盖的几行设成居中 / 居右，返回改后的全文、光标该落的位置与做了什么。
///
/// - 这几行已在同一种对齐区里：删掉那个标记，恢复正常排版（再点一次即取消）；
/// - 在另一种对齐区里：就地把标记换掉；
/// - 不在对齐区里：在第一行上方插一行标记；最后一行下面紧跟着非空行时补一个
///   空行，免得对齐区一路吞到后面的正文。
pub(crate) fn toggle_align_region(
    text: &str,
    selection: &Range<usize>,
    align: export::LineAlign,
) -> (String, usize, AlignEdit) {
    let ranges = line_ranges(text);
    let first = line_at_byte(&ranges, selection.start);
    let last = line_at_byte(&ranges, selection.end.max(selection.start));
    let marker = align_marker(align);
    let mut out = text.to_string();
    if let Some((line, current)) = governing_align_marker(text, &ranges, first) {
        let range = ranges[line].clone();
        if current == align {
            // 连同行尾换行一起删；标记在末行时删掉前面那个换行。
            let removal = if range.end < text.len() {
                range.start..range.end + text[range.end..].find('\n').map_or(0, |at| at + 1)
            } else {
                range.start.saturating_sub(1)..range.end
            };
            let removed = removal.len();
            out.replace_range(removal.clone(), "");
            let caret = ranges[last]
                .end
                .saturating_sub(removed)
                .max(removal.start)
                .min(out.len());
            return (out, caret, AlignEdit::Removed);
        }
        out.replace_range(range.clone(), marker);
        let caret = ranges[last].end + marker.len() - range.len();
        return (out, caret, AlignEdit::Switched);
    }
    // 先补后面的空行，再插前面的标记：前面的插入会把后面的偏移整体后移。
    let region_end = ranges[last].end;
    let next_is_text = ranges
        .get(last + 1)
        .is_some_and(|next| !text[next.clone()].trim().is_empty());
    if next_is_text {
        out.insert(region_end, '\n');
    }
    let start = ranges[first].start;
    out.insert_str(start, &format!("{marker}\n"));
    (out, region_end + marker.len() + 1, AlignEdit::Added)
}

/// 引文 / 文框动作做了什么，状态栏据此报告。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuoteEdit {
    /// 光标在空行上：插了一个带占位文字的模板。
    Template,
    /// 把选中的几行包成了引文或文框。
    Wrapped,
    /// 文框换了名称（案例 → 专栏）。
    Renamed,
    /// 去掉了引用标记，恢复成普通段落。
    Removed,
}

/// 引文模板与其中要选中的占位文字。
const QUOTE_TEMPLATE: (&str, &str) = ("> 引文内容\n>\n> ——出处", "引文内容");
/// 文框标题的占位文字。
const BOX_TITLE_PLACEHOLDER: &str = "标题";

/// 研究报告的引文（`name` 为 None）与文框（`name` 为名称）：把选区覆盖的几行
/// 包成引用块，返回改后的全文、改完要选中的范围（空范围即光标）与做了什么。
///
/// - 选区落在已有的引用块里时按整块处理（先把覆盖范围扩到整块）；
/// - 覆盖的全是空行：插一个模板，选中占位文字，直接打字就替换掉；
/// - 引文按钮点在引文或文框里、文框按钮点在同名文框里：去掉 `>`，恢复成普通
///   段落，文框首行只留标题（锚点一并去掉——普通段落上的锚点引不出号）；
/// - 文框按钮点在别的名称的文框里：就地改名；
/// - 其余情况：每行加 `> `，空行写成 `>`；文框另在上面加首行 `> [!名称] 标题`。
///   前后紧挨着正文时各补一个空行，源码上看得清块的边界。
pub(crate) fn toggle_quote_region(
    text: &str,
    selection: &Range<usize>,
    name: Option<&str>,
) -> (String, Range<usize>, QuoteEdit) {
    let ranges = line_ranges(text);
    let line = |index: usize| &text[ranges[index].clone()];
    let is_quote = |index: usize| crate::document::quote::strip_marker(line(index)).is_some();
    let is_blank = |index: usize| line(index).trim().is_empty();
    let box_name = |index: usize| {
        crate::document::quote::strip_marker(export::crossref::split_label(line(index)).0)
            .and_then(crate::document::quote::box_head)
            .map(|(name, _)| name)
    };

    let mut first = line_at_byte(&ranges, selection.start);
    let mut last = line_at_byte(&ranges, selection.end.max(selection.start));
    while first > 0 && is_quote(first) && is_quote(first - 1) {
        first -= 1;
    }
    while last + 1 < ranges.len() && is_quote(last) && is_quote(last + 1) {
        last += 1;
    }
    let span = ranges[first].start..ranges[last].end;
    let mut out = text.to_string();
    // 前后紧挨着正文就各补一个空行。
    let lead = if first > 0 && !is_blank(first - 1) {
        "\n"
    } else {
        ""
    };
    let tail = if last + 1 < ranges.len() && !is_blank(last + 1) {
        "\n"
    } else {
        ""
    };

    if (first..=last).all(is_blank) {
        let (template, placeholder) = match name {
            None => (QUOTE_TEMPLATE.0.to_string(), QUOTE_TEMPLATE.1),
            Some(name) => (
                format!("> [!{name}] {BOX_TITLE_PLACEHOLDER}\n>\n> 内容"),
                BOX_TITLE_PLACEHOLDER,
            ),
        };
        out.replace_range(span.clone(), &format!("{lead}{template}{tail}"));
        let at = span.start + lead.len() + template.find(placeholder).unwrap_or(0);
        return (out, at..at + placeholder.len(), QuoteEdit::Template);
    }

    let head = box_name(first);
    let all_quoted = (first..=last).all(|index| is_blank(index) || is_quote(index));
    if all_quoted && (name.is_none() || head.is_some() && head == name) {
        let replaced = (first..=last)
            .filter_map(|index| {
                let source = line(index);
                if index == first && head.is_some() {
                    let (without_label, _) = export::crossref::split_label(source);
                    let title = crate::document::quote::strip_marker(without_label)
                        .and_then(crate::document::quote::box_head)
                        .map_or("", |(_, title)| title);
                    // 没有标题的首行整行去掉，不留一个空行。
                    return (!title.is_empty()).then(|| title.to_string());
                }
                Some(
                    crate::document::quote::strip_marker(source)
                        .unwrap_or(source)
                        .to_string(),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        out.replace_range(span.clone(), &replaced);
        let end = span.start + replaced.len();
        return (out, end..end, QuoteEdit::Removed);
    }

    if let (Some(current), Some(name)) = (head, name)
        && current != name
    {
        // 只换方括号里的名称，标题与锚点原样留着。
        let source = line(first);
        let at = ranges[first].start + source.find(current).unwrap_or(0);
        out.replace_range(at..at + current.len(), name);
        let end = ranges[last].end + name.len() - current.len();
        return (out, end..end, QuoteEdit::Renamed);
    }

    let mut lines = Vec::with_capacity(last - first + 3);
    let mut placeholder = None;
    if let Some(name) = name
        && head.is_none()
    {
        let head_line = format!("> [!{name}] {BOX_TITLE_PLACEHOLDER}");
        placeholder = Some(head_line.len() - BOX_TITLE_PLACEHOLDER.len());
        lines.push(head_line);
        lines.push(">".to_string());
    }
    for index in first..=last {
        let source = line(index);
        lines.push(if is_blank(index) {
            ">".to_string()
        } else if is_quote(index) {
            source.to_string()
        } else {
            format!("> {}", source.trim_start())
        });
    }
    let block = lines.join("\n");
    let start = span.start + lead.len();
    out.replace_range(span, &format!("{lead}{block}{tail}"));
    let selected = match placeholder {
        Some(offset) => start + offset..start + offset + BOX_TITLE_PLACEHOLDER.len(),
        None => start + block.len()..start + block.len(),
    };
    (out, selected, QuoteEdit::Wrapped)
}

impl DraftPage<'_> {
    fn self_bound_selection(&self, ctx: &egui::Context, text: &str) -> Option<Range<usize>> {
        crate::draft_page::editor::bind_editor(ctx, self.doc.key);
        editor_selection(ctx, text)
    }

    fn self_bound_cursor(&self, ctx: &egui::Context, text: &str) -> Option<usize> {
        crate::draft_page::editor::bind_editor(ctx, self.doc.key);
        editor_cursor(ctx, text)
    }

    /// 以一次独立可撤销步骤写回正文，并把光标/选区放到指定字节范围。
    ///
    /// 菜单、右键等程序性改写统一走这里：执行前检查 [`DraftSession::can_edit_body`]，
    /// 写回时显式打撤销点（不与前一秒的打字合并），并同步 pending_source_* 让
    /// 编辑框下一帧的选区记忆落在同一位置。返回 false 表示未写入。
    pub(crate) fn write_markdown_with_undo(
        &mut self,
        ctx: &egui::Context,
        replacement: String,
        selection: Range<usize>,
    ) -> bool {
        if !self.doc.can_edit_body() {
            *self.status = "当前稿件只读或正在查看 AI 工作区，不能修改正文。".into();
            return false;
        }
        fn floor_boundary(text: &str, byte: usize) -> usize {
            let mut byte = byte.min(text.len());
            while byte > 0 && !text.is_char_boundary(byte) {
                byte -= 1;
            }
            byte
        }
        let start = floor_boundary(&replacement, selection.start);
        let end = floor_boundary(&replacement, selection.end.max(start)).max(start);
        if self.doc.preview_mode == PreviewMode::VersionDiff {
            // 版本对照里可见的是 diff 编辑框：程序写回与它的 Ctrl+Z 必须共用
            // 同一个撤销器，否则一次撤销会把「打字 + 替换」一起退回。
            crate::draft_page::editor::bind_diff_editor(ctx, self.doc.key);
            crate::draft_page::diff_editor::replace_with_undo_in_editor(
                ctx,
                crate::draft_page::editor::diff_editor_id(),
                &mut self.doc.generated_markdown,
                replacement,
                start..end,
            );
        } else {
            crate::draft_page::diff_editor::replace_with_undo_for_key(
                ctx,
                self.doc.key,
                true,
                &mut self.doc.generated_markdown,
                replacement,
                start..end,
            );
        }
        if start == end {
            self.doc.pending_source_selection = None;
            self.doc.pending_source_jump = Some(start);
        } else {
            self.doc.pending_source_jump = None;
            self.doc.pending_source_selection = Some(start..end);
        }
        true
    }

    /// 后台任务完成后的正文插入写回（如「插入文档/图片」后台入库完成）：
    /// 由调用方明确告知目标稿件此刻是否为前台活动标签，按目标 DocKey 隔离撤销器与光标，
    /// 绝不借用前台另一篇稿件的编辑器状态。
    pub(crate) fn write_markdown_with_undo_for_key(
        &mut self,
        ctx: &egui::Context,
        active_now: bool,
        replacement: String,
        selection: Range<usize>,
    ) -> bool {
        if !self.doc.can_edit_body() {
            *self.status = "当前稿件只读或正在查看 AI 工作区，已取消后台插入。".into();
            return false;
        }
        fn floor_boundary(text: &str, byte: usize) -> usize {
            let mut byte = byte.min(text.len());
            while byte > 0 && !text.is_char_boundary(byte) {
                byte -= 1;
            }
            byte
        }
        let start = floor_boundary(&replacement, selection.start);
        let end = floor_boundary(&replacement, selection.end.max(start)).max(start);
        if active_now && self.doc.preview_mode == PreviewMode::VersionDiff {
            crate::draft_page::editor::bind_diff_editor(ctx, self.doc.key);
            crate::draft_page::diff_editor::replace_with_undo_in_editor(
                ctx,
                crate::draft_page::editor::diff_editor_id(),
                &mut self.doc.generated_markdown,
                replacement,
                start..end,
            );
        } else {
            crate::draft_page::diff_editor::replace_with_undo_for_key(
                ctx,
                self.doc.key,
                active_now,
                &mut self.doc.generated_markdown,
                replacement,
                start..end,
            );
        }
        self.doc.pending_source_jump = None;
        self.doc.pending_source_selection = None;
        if active_now {
            if start == end {
                self.doc.pending_source_jump = Some(start);
            } else {
                self.doc.pending_source_selection = Some(start..end);
            }
        }
        true
    }

    /// 大批量改写（清洗、全部替换）后的限时「撤销本次」小按钮。
    pub(crate) fn batch_edit_undo_ui(&mut self, ui: &mut egui::Ui) {
        let now = ui.ctx().input(|input| input.time);
        let valid = self
            .doc
            .batch_edit_undo
            .as_ref()
            .is_some_and(|undo| undo.valid_for(&self.doc.generated_markdown, now));
        if !valid {
            if self.doc.batch_edit_undo.is_some() {
                self.doc.batch_edit_undo = None;
            }
            return;
        }
        let label = self
            .doc
            .batch_edit_undo
            .as_ref()
            .map(|undo| undo.label.clone())
            .unwrap_or_else(|| "本次改写".to_string());
        if ui
            .add(theme::icon_text_button(
                theme::Icon::Undo,
                &format!("撤销{label}"),
            ))
            .on_hover_text(
                "把正文恢复到这次批量改写之前（记为一次独立撤销点，也可再按 Ctrl+Z 反悔）",
            )
            .clicked()
            && let Some(undo) = self.doc.batch_edit_undo.take()
        {
            let caret = undo.caret_before;
            self.write_markdown_with_undo(ui.ctx(), undo.before_markdown, caret..caret);
            *self.status = format!("已撤销{label}。");
        }
        let remaining = self
            .doc
            .batch_edit_undo
            .as_ref()
            .map_or(0.05, |undo| undo.remaining(now).max(0.05));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(remaining));
    }

    /// 研究报告的「引文」「文框」按钮：见 [`toggle_quote_region`]。
    /// `name` 为 None 是引文，否则是文框名称（专栏、案例……）。
    pub(crate) fn toggle_quote(&mut self, ctx: &egui::Context, name: Option<&str>) {
        if !self.doc.can_edit_body() {
            return;
        }
        let mut text = self.doc.generated_markdown.clone();
        // 从没点进过编辑框：在文末另起一行插模板，不去包最后那一段。
        let range = self.self_bound_selection(ctx, &text).unwrap_or_else(|| {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.len()..text.len()
        });
        let (updated, selection, edit) = toggle_quote_region(&text, &range, name);
        self.write_markdown_with_undo(ctx, updated, selection);
        let what = name.unwrap_or("引文");
        *self.status = match (edit, name) {
            (QuoteEdit::Template, None) => {
                "已插入引文：写好原文，出处写在“——”那一行，靠右排。".into()
            }
            (QuoteEdit::Template, Some(_)) => format!(
                "已插入{what}：先写标题，编号“{what} 2.1”由程序生成；行尾可用「锚点」挂 id。"
            ),
            (QuoteEdit::Wrapped, None) => {
                "已设为引文：楷体、左右各缩进两字；“——”开头的一行是出处。".into()
            }
            (QuoteEdit::Wrapped, Some(_)) => {
                format!("已包成{what}：先写标题，编号由程序生成。")
            }
            (QuoteEdit::Renamed, _) => format!("已改为{what}，编号按{what}另起。"),
            (QuoteEdit::Removed, _) => "已去掉引用标记，恢复成普通段落。".into(),
        };
    }

    /// 光标所在行受哪种对齐标记管，用来点亮「格式」分区里对应的按钮。
    pub(crate) fn align_at_cursor(&self, ctx: &egui::Context) -> Option<export::LineAlign> {
        let text = &self.doc.generated_markdown;
        let cursor = self.self_bound_cursor(ctx, text)?;
        let ranges = line_ranges(text);
        governing_align_marker(text, &ranges, line_at_byte(&ranges, cursor)).map(|(_, align)| align)
    }

    /// 把选区覆盖的几行设成居中 / 居右；已经是同一种对齐的再点一次取消。
    pub(crate) fn toggle_align(&mut self, ctx: &egui::Context, align: export::LineAlign) {
        if !self.doc.can_edit_body() {
            return;
        }
        let text = self.doc.generated_markdown.clone();
        let Some(range) = self.self_bound_selection(ctx, &text) else {
            *self.status = "先在审校稿里把光标放到要对齐的行上，或选中这几行。".into();
            return;
        };
        let ranges = line_ranges(&text);
        let lines = line_at_byte(&ranges, range.start)..=line_at_byte(&ranges, range.end);
        if lines
            .clone()
            .all(|line| text[ranges[line].clone()].trim().is_empty())
        {
            *self.status = "光标所在是空行：把光标放到要对齐的文字行上，或选中这几行。".into();
            return;
        }
        let (updated, caret, edit) = toggle_align_region(&text, &range, align);
        self.write_markdown_with_undo(ctx, updated, caret..caret);
        let label = match align {
            export::LineAlign::Center => "居中",
            export::LineAlign::Right => "居右",
        };
        *self.status = match edit {
            AlignEdit::Added => format!("已设为{label}：标记下方直到空行的各行都{label}排。"),
            AlignEdit::Switched => format!("已改为{label}。"),
            AlignEdit::Removed => format!("已取消{label}，恢复正常排版。"),
        };
    }

    /// 把区段标记（`<!-- [正文] -->` 等）插入审校稿：插到光标所在行的行首，
    /// 从没点进过编辑框时追加到文末。标记必须独占一行导出器才认，
    /// 正文等区段标记全篇只允许一个；附件与附录标记可重复插入，
    /// 每次都代表一份新材料；不编号标记每个不编号的标题前各写一个，部分标记
    /// 从别的区段切回部分段时也要再写一次，两者同样可重复。
    pub(crate) fn insert_section_marker(&mut self, ctx: &egui::Context, marker: &str, label: &str) {
        if !self.doc.can_edit_body() {
            return;
        }
        if ![
            "<!-- [附件] -->",
            "<!-- [附录] -->",
            "<!-- [部分] -->",
            "<!-- [不编号] -->",
        ]
        .contains(&marker)
            && self
                .doc
                .generated_markdown
                .lines()
                .any(|line| line.trim() == marker)
        {
            *self.status = format!("{label}已在稿中，不重复插入。");
            return;
        }
        let before = self.doc.generated_markdown.clone();
        let pos = self.self_bound_cursor(ctx, &before).unwrap_or(before.len());
        let (updated, inserted) = splice_own_line_text(&before, pos, marker);
        let caret = (inserted.end + 1).min(updated.len());
        self.write_markdown_with_undo(ctx, updated, caret..caret);
        *self.status = format!("已插入{label}。");
    }

    /// 研究报告的表题 `表：`：插到光标所在行的行首，把原来那一行顶下去，
    /// 光标停在冒号后面直接写题名。
    ///
    /// 表题必须独占一行、紧挨着表格，解析器才把它认成表题而不是正文
    /// （见 mdx 的 `take_leading_table_caption`）。插在行首而不是光标处，
    /// 是为了让光标落在表格首行时表题正好落到表格上方那一行。
    /// 表号由 LaTeX 的表格计数器生成，题名里不写。
    pub(crate) fn insert_table_caption(&mut self, ctx: &egui::Context) {
        if !self.doc.can_edit_body() {
            return;
        }
        let before = self.doc.generated_markdown.clone();
        let pos = self.self_bound_cursor(ctx, &before).unwrap_or(before.len());
        let (updated, inserted) = splice_own_line_text(&before, pos, "表：");
        self.write_markdown_with_undo(ctx, updated, inserted.end..inserted.end);
        *self.status = "已插入表题：写在表格上一行，冒号后填题名，不要自己编表号。".into();
    }

    pub(crate) fn insert_label(&mut self, ctx: &egui::Context) {
        if !self.doc.can_edit_body() {
            return;
        }
        let before = self.doc.generated_markdown.clone();
        let cursor = self.self_bound_cursor(ctx, &before).unwrap_or(before.len());
        match crate::preview::suggest_research_anchor(&before, cursor) {
            Ok(suggestion) => {
                let label = format!(" {{#{}}}", suggestion.id);
                let mut updated = before.clone();
                updated.insert_str(suggestion.line_end, &label);
                // 光标停在 id 末尾：想改名直接往前删改。
                let caret = suggestion.line_end + label.len() - 1;
                self.write_markdown_with_undo(ctx, updated, caret..caret);
                *self.status = format!(
                    "已插入锚点 {{#{}}}。引用时在「交叉引用」下拉里选它；改 id 要连同引用一起改。",
                    suggestion.id
                );
            }
            Err(crate::preview::AnchorRefusal::Existing { id, span }) => {
                self.doc.pending_source_jump = Some(span.end.saturating_sub(1));
                *self.status = format!("这里已有锚点 {{#{id}}}，不再重复添加。");
            }
            Err(crate::preview::AnchorRefusal::NotNumbered(reason)) => {
                *self.status = format!("没有插入锚点：{reason}。");
            }
        }
    }

    /// 把一段块级 Markdown 插进审校稿，返回插入内容自身的起始字节。
    ///
    /// 插入点取编辑框记着的光标（没有就用文末），前后按需补空行——插的是标题、
    /// 表格这类块级内容，紧贴着上一行会被 markdown 当成同一段，表格更是不成表。
    /// 计算把块级 Markdown 插到光标处之后的新全文与插入内容起始字节（不改稿）。
    ///
    /// 由调用方配合 [`Self::write_markdown_with_undo`] 指定最终光标（表格落进首格、
    /// 导入正文落到末尾），保证整次插入只占一个撤销步骤。前后按规则补空行。
    pub(crate) fn block_insertion(&self, ctx: &egui::Context, markdown: &str) -> (String, usize) {
        crate::draft_page::editor::bind_editor(ctx, self.doc.key);
        let anchor = self.self_bound_cursor(ctx, &self.doc.generated_markdown);
        self.block_insertion_at(anchor, markdown)
    }

    /// 指定字节锚点的块级插入（后台任务使用发起时记录的锚点，绝不读前台另一稿的光标）。
    pub(crate) fn block_insertion_at(
        &self,
        anchor: Option<usize>,
        markdown: &str,
    ) -> (String, usize) {
        let mut text = self.doc.generated_markdown.clone();
        let mut pos = anchor.unwrap_or(text.len()).min(text.len());
        while pos > 0 && !text.is_char_boundary(pos) {
            pos -= 1;
        }
        let lead = blank_line_padding(text[..pos].trim_end_matches(' '), true);
        let tail = blank_line_padding(text[pos..].trim_start_matches(' '), false);
        let insertion = format!("{lead}{markdown}{tail}");
        text.insert_str(pos, &insertion);
        (text, pos + lead.len())
    }

    /// 在光标处插入一段行内片段（公式、占位符等）。`back` 是插完之后
    /// 光标要往回退几个字节，用来把光标放进成对符号的中间。
    pub(crate) fn insert_inline(
        &mut self,
        ctx: &egui::Context,
        snippet: &str,
        back: usize,
        label: &str,
    ) {
        if !self.doc.can_edit_body() {
            return;
        }
        let before = self.doc.generated_markdown.clone();
        let pos = self
            .self_bound_cursor(ctx, &before)
            .unwrap_or(before.len())
            .min(before.len());
        let mut updated = before;
        updated.insert_str(pos, snippet);
        let caret = (pos + snippet.len()).saturating_sub(back);
        self.write_markdown_with_undo(ctx, updated, caret..caret);
        *self.status = format!("已插入{label}。");
    }

    /// 研究报告的文献引用：把 `keys` 插成一组 `[@a; @b]`。光标在已有的 `[@…]` 里或
    /// 紧挨在它后面时并进那一组（组里已有的键不重复加），免得插出 `[@a][@b]`。
    pub(crate) fn insert_citations(&mut self, ctx: &egui::Context, keys: &[String]) {
        if !self.doc.can_edit_body() || keys.is_empty() {
            return;
        }
        let text = &self.doc.generated_markdown;
        let cursor = self
            .self_bound_cursor(ctx, text)
            .unwrap_or(text.len())
            .min(text.len());
        if let Some((range, existing)) = export::crossref::citation_at(text, cursor) {
            let added: Vec<&String> = keys
                .iter()
                .filter(|key| !existing.contains(&key.as_str()))
                .collect();
            if added.is_empty() {
                *self.status = "这几条已在光标处的引用里。".into();
                return;
            }
            let snippet: String = added.iter().map(|key| format!("; @{key}")).collect();
            let at = range.end - 1;
            let mut updated = text.to_string();
            updated.insert_str(at, &snippet);
            let caret = at + snippet.len() + 1;
            if self.write_markdown_with_undo(ctx, updated, caret..caret) {
                *self.status = format!("已把 {} 条文献并入光标处的引用。", added.len());
            }
            return;
        }
        let snippet = format!(
            "[{}]",
            keys.iter()
                .map(|key| format!("@{key}"))
                .collect::<Vec<_>>()
                .join("; ")
        );
        let mut updated = text.to_string();
        updated.insert_str(cursor, &snippet);
        let caret = cursor + snippet.len();
        if self.write_markdown_with_undo(ctx, updated, caret..caret) {
            *self.status = if keys.len() == 1 {
                "已插入文献引用。".into()
            } else {
                format!("已插入 {} 条文献引用。", keys.len())
            };
        }
    }

    /// 光标所在行的标题层级，用来点亮「格式」分区里对应的那枚按钮。
    pub(crate) fn heading_level_at_cursor(&self, ctx: &egui::Context) -> Option<u8> {
        let text = &self.doc.generated_markdown;
        let cursor = self.self_bound_cursor(ctx, text)?;
        let ranges = line_ranges(text);
        let line = &text[ranges[line_at_byte(&ranges, cursor)].clone()];
        markdown_heading_level(line)
    }

    /// 把选区覆盖到的行设成指定标题层级；`level` 为 0 是降回正文。
    pub(crate) fn apply_heading(&mut self, ctx: &egui::Context, level: u8, label: &str) {
        self.apply_line_edit(
            ctx,
            |line| set_heading(line, level),
            &if level == 0 {
                "已降为正文。".to_string()
            } else {
                format!("已设为「{label}」这一级标题。")
            },
        );
    }

    /// 对选区覆盖到的每一行做同一件事（标题层级、项目符号）。
    /// 改完把光标放到改动范围的末尾，而不是选中整段——选中状态下随手一打字
    /// 就会把刚改好的几行整个替换掉。
    pub(crate) fn apply_line_edit(
        &mut self,
        ctx: &egui::Context,
        edit: impl Fn(&str) -> String,
        done: &str,
    ) {
        if !self.doc.can_edit_body() {
            return;
        }
        let text = self.doc.generated_markdown.clone();
        let range = self
            .self_bound_selection(ctx, &text)
            .unwrap_or(text.len()..text.len());
        let (updated, span) = map_lines(&text, &range, edit);
        self.write_markdown_with_undo(ctx, updated, span.end..span.end);
        *self.status = done.to_string();
    }

    /// 把选区覆盖的行切换为有序列表，并用列表前是否保留空行确定段内/独立模式。
    /// 光标（无编辑框焦点时取文末）是否位于 `<!-- [附件] -->` 附件区段内。
    pub(crate) fn cursor_in_attachment_section(&self, ctx: &egui::Context) -> bool {
        let text = &self.doc.generated_markdown;
        let pos = self
            .self_bound_cursor(ctx, text)
            .unwrap_or(text.len())
            .min(text.len());
        let mut in_attachment = false;
        for line in text[..pos].lines() {
            if let Some(section) = export::parse_section_marker(line.trim()) {
                in_attachment = matches!(section, export::MarkdownSection::Attachment);
            }
        }
        in_attachment
    }

    pub(crate) fn can_use_list_tool(&self, ctx: &egui::Context) -> bool {
        self.doc.can_edit_body()
            && (self.doc.draft.kind.supports_lists() || self.cursor_in_attachment_section(ctx))
    }

    pub(crate) fn apply_bullet_list(&mut self, ctx: &egui::Context) {
        if !self.can_use_list_tool(ctx) {
            *self.status = if self.doc.can_edit_body() {
                "该文种正文不使用 Markdown 列表：段内枚举请写「一是……；二是……」（附件区段内可插列表）。".into()
            } else {
                "当前稿件只读或正在查看 AI 工作区，不能修改列表。".into()
            };
            return;
        }
        self.apply_line_edit(ctx, toggle_bullet, "已切换列表项。");
    }

    pub(crate) fn apply_ordered_list(&mut self, ctx: &egui::Context, inline: bool) {
        if !self.can_use_list_tool(ctx) {
            *self.status = if self.doc.can_edit_body() {
                "该文种正文不使用 Markdown 列表：段内枚举请写「一是……；二是……」（附件区段内可插列表）。".into()
            } else {
                "当前稿件只读或正在查看 AI 工作区，不能修改列表。".into()
            };
            return;
        }
        let text = self.doc.generated_markdown.clone();
        let range = self
            .self_bound_selection(ctx, &text)
            .unwrap_or(text.len()..text.len());
        let ranges = line_ranges(&text);
        let first = line_at_byte(&ranges, range.start);
        let was_ordered = export::parse_ordered_item(&text[ranges[first].clone()]).is_some();
        let (mut updated, mut span) = map_lines(&text, &range, toggle_ordered);

        if !was_ordered && span.start > 0 {
            if inline {
                // 多个空行一律压回一个换行，让列表紧接上面的正文源码行。
                let mut run_start = span.start;
                while run_start > 0 && updated.as_bytes()[run_start - 1] == b'\n' {
                    run_start -= 1;
                }
                if span.start - run_start > 1 {
                    let removed = span.start - run_start - 1;
                    updated.replace_range(run_start..span.start - 1, "");
                    span = span.start - removed..span.end - removed;
                }
            } else if !updated[..span.start].ends_with("\n\n") {
                updated.insert(span.start, '\n');
                span = span.start + 1..span.end + 1;
            }
        }

        let affected_line = line_at_byte(&line_ranges(&updated), span.end);
        // `toggle_ordered` 逐行加的都是 `1. `；整组一起重排成 1. 2. 3.，
        // 源码里才看得出第几项，和回车续写出来的编号也是同一套。
        let updated =
            export::renumber_ordered_groups(&export::normalize_ordered_list_punctuation(&updated));
        let normalized_ranges = line_ranges(&updated);
        let caret = normalized_ranges
            .get(affected_line)
            .map_or(updated.len(), |range| range.end);
        self.write_markdown_with_undo(ctx, updated, caret..caret);
        *self.status = if was_ordered {
            "已取消有序列表。".into()
        } else if inline {
            "已设为段内有序列表；圈号将在排版视图中自动生成。".into()
        } else {
            "已设为独立有序列表。".into()
        };
    }

    /// 给选中的文字加粗；已经加粗的再来一次就是取消。加粗之后保持选中，
    /// 与各家编辑器的主快捷键+B 一致。
    pub(crate) fn toggle_bold(&mut self, ctx: &egui::Context) {
        if !self.doc.can_edit_body() {
            return;
        }
        let text = self.doc.generated_markdown.clone();
        let Some(range) = self.self_bound_selection(ctx, &text) else {
            *self.status = "先在审校稿里选中要加粗的文字。".into();
            return;
        };
        let (updated, selection) = toggle_bold(&text, &range);
        let removed = updated.len() < text.len();
        self.write_markdown_with_undo(ctx, updated, selection);
        *self.status = if range.is_empty() {
            "已插入一对加粗标记。".into()
        } else if removed {
            "已取消加粗。".into()
        } else {
            "已加粗。".into()
        };
    }

    /// 给选中的文字加楷体强调（Markdown 斜体写法 `*…*`）；再次点击取消。
    /// 排版上排楷体、不排斜体，与主快捷键+I 一致。
    /// 插入一行必须独占一行的文字（表题「表：」、附件说明行「附件：」），光标落在行尾文字后。
    pub(crate) fn insert_standalone_line(&mut self, ctx: &egui::Context, line: &str, label: &str) {
        if !self.doc.can_edit_body() {
            *self.status = "当前稿件只读，不能插入内容。".into();
            return;
        }
        let before = self.doc.generated_markdown.clone();
        let pos = self.self_bound_cursor(ctx, &before).unwrap_or(before.len());
        let (updated, inserted) = splice_own_line_text(&before, pos, line);
        self.write_markdown_with_undo(ctx, updated, inserted.end..inserted.end);
        *self.status = format!("已插入{label}。");
    }

    /// 研究报告：插入独立公式段（$$…$$ 独占一段，光标落在中间空行内直接写 LaTeX）。
    pub(crate) fn insert_math_block(&mut self, ctx: &egui::Context) {
        if !self.doc.can_edit_body() {
            *self.status = "当前稿件只读，不能插入公式。".into();
            return;
        }
        let snippet = "$$\n\n$$";
        let (updated, position) = self.block_insertion(ctx, snippet);
        let caret = (position + 3).min(updated.len());
        if self.write_markdown_with_undo(ctx, updated, caret..caret) {
            *self.status = "已插入独立公式：在中间写 LaTeX 公式，前后保持空行、单独成段。".into();
        }
    }

    /// 功能区/右键/命令面板「撤销 / 重做」：只操作当前稿件自己的 TextEdit 撤销器。
    ///
    /// 1) 按 DocKey 绑定/读取撤销器（`with_doc_editor_state`），绝不跨稿弹另一篇的历史；
    /// 2) `undoer.undo()` 返回的就是 `undos.back()`（栈顶保留项），把它的 `next_cc` 原样写回
    ///    光标，**不再**用 `pending_source_*` 二次规范化光标（否则 `h_pos`/选区方向被改后与
    ///    栈顶不等，下一次撤销会空转卡在同一文本）；滚动交给只滚不动光标的 `pending_source_reveal`。
    pub(crate) fn editor_undo_redo(&mut self, ctx: &egui::Context, is_undo: bool) {
        if !self.doc.can_edit_body() {
            *self.status = "只读稿件不能撤销或重做正文修改。".into();
            return;
        }
        let doc_key = self.doc.key;
        let text_ref = &mut self.doc.generated_markdown;
        let mut changed = false;
        let in_diff = self.doc.preview_mode == PreviewMode::VersionDiff;
        let mut run_undo = |state: &mut egui::text_edit::TextEditState| {
            let before_text = text_ref.clone();
            let cursor_range = state
                .cursor
                .char_range()
                .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(0)));
            let current = (cursor_range, before_text);
            let mut undoer = state.undoer();
            let next = if is_undo {
                undoer.undo(&current)
            } else {
                undoer.redo(&current)
            }
            .map(|(cc, text)| (*cc, text.clone()));
            state.set_undoer(undoer);
            if let Some((next_cc, next_text)) = next {
                *text_ref = next_text;
                state.cursor.set_char_range(Some(next_cc));
                changed = true;
            }
        };
        if in_diff {
            crate::draft_page::editor::bind_diff_editor(ctx, doc_key);
            let mut state =
                egui::TextEdit::load_state(ctx, crate::draft_page::editor::diff_editor_id())
                    .unwrap_or_default();
            run_undo(&mut state);
            state.store(ctx, crate::draft_page::editor::diff_editor_id());
        } else {
            crate::draft_page::editor::with_doc_editor_state(ctx, doc_key, true, &mut run_undo);
        }

        if !changed {
            *self.status = if is_undo {
                "没有可撤销的修改。".into()
            } else {
                "没有可重做的修改。".into()
            };
            return;
        }
        self.doc.pending_source_jump = None;
        self.doc.pending_source_selection = None;
        self.doc.editor_selection.clear();
        self.doc.selection_toolbar.reset();
        if matches!(
            self.doc.preview_mode,
            crate::draft_page::PreviewMode::Source | crate::draft_page::PreviewMode::Split
        ) {
            self.doc.pending_source_reveal = true;
        }
        let focus_id = if in_diff {
            crate::draft_page::editor::diff_editor_id()
        } else {
            editor_id()
        };
        ctx.memory_mut(|memory| memory.request_focus(focus_id));
        *self.status = if is_undo {
            "已撤销上一处修改。".into()
        } else {
            "已重做。".into()
        };
    }

    pub(crate) fn toggle_emphasis(&mut self, ctx: &egui::Context) {
        if !self.doc.can_edit_body() {
            return;
        }
        let text = self.doc.generated_markdown.clone();
        let Some(range) = self.self_bound_selection(ctx, &text) else {
            *self.status = "先在审校稿里选中要设为楷体强调的文字。".into();
            return;
        };
        let (updated, selection) = toggle_emphasis(&text, &range);
        if updated == text {
            if !range.is_empty() {
                let spans = export::inline_char_spans(&text);
                let inner: Vec<_> = spans
                    .iter()
                    .filter(|(s, ..)| s.end > range.start && s.start < range.end)
                    .collect();
                if !inner.is_empty() && inner.iter().all(|a| a.2) {
                    *self.status =
                        "所选文字已是加粗（排版加粗优先、不另排楷体），未改动；如需楷体请先取消加粗。"
                            .into();
                    return;
                }
            }
            *self.status =
                "选区含空白边缘、星号、公式/代码/网址内部或相邻标记，未安全改动；请调整选区。"
                    .into();
            return;
        }
        let removed = updated.len() < text.len();
        self.write_markdown_with_undo(ctx, updated, selection);
        *self.status = if range.is_empty() {
            "已插入一对楷体强调标记。".into()
        } else if removed {
            "已取消楷体强调。".into()
        } else {
            "已设为楷体强调：导出时排楷体，不排斜体。".into()
        };
    }
}

#[cfg(test)]
mod align_tests {
    use super::*;
    use export::LineAlign::{Center, Right};

    #[test]
    fn marks_the_selected_lines_and_closes_the_region_before_following_text() {
        let text = "前文。\n居中甲\n居中乙\n后文。";
        let start = "前文。\n".len();
        let end = "前文。\n居中甲\n居中".len();
        let (updated, caret, edit) = toggle_align_region(text, &(start..end), Center);
        assert_eq!(edit, AlignEdit::Added);
        assert_eq!(updated, "前文。\n<!-- [居中] -->\n居中甲\n居中乙\n\n后文。");
        assert_eq!(caret, "前文。\n<!-- [居中] -->\n居中甲\n居中乙".len());
        // 解析出来正好是这两行，后文恢复正常段落。
        let blocks = export::parse_markdown(&updated);
        assert!(
            matches!(blocks.last(), Some(export::MarkdownBlock::Paragraph(p)) if p == "后文。")
        );
    }

    #[test]
    fn no_extra_blank_line_when_the_region_already_ends() {
        let text = "居右一行\n\n后文。";
        let (updated, _, _) = toggle_align_region(text, &(0..0), Right);
        assert_eq!(updated, "<!-- [居右] -->\n居右一行\n\n后文。");
        let (updated, _, _) = toggle_align_region("末行", &(0..0), Right);
        assert_eq!(updated, "<!-- [居右] -->\n末行");
    }

    #[test]
    fn same_alignment_again_removes_the_marker_and_other_one_switches_it() {
        let text = "前文。\n\n<!-- [居中] -->\n甲\n乙\n\n后文。";
        let on_second = "前文。\n\n<!-- [居中] -->\n甲\n".len();
        let (switched, _, edit) = toggle_align_region(text, &(on_second..on_second), Right);
        assert_eq!(edit, AlignEdit::Switched);
        assert_eq!(switched, "前文。\n\n<!-- [居右] -->\n甲\n乙\n\n后文。");
        let (removed, caret, edit) = toggle_align_region(&switched, &(on_second..on_second), Right);
        assert_eq!(edit, AlignEdit::Removed);
        assert_eq!(removed, "前文。\n\n甲\n乙\n\n后文。");
        assert_eq!(caret, "前文。\n\n甲\n乙".len());
    }

    #[test]
    fn governing_marker_stops_at_a_blank_line() {
        let text = "<!-- [居中] -->\n甲\n\n乙";
        let ranges = line_ranges(text);
        assert_eq!(governing_align_marker(text, &ranges, 1), Some((0, Center)));
        assert_eq!(governing_align_marker(text, &ranges, 3), None);
    }
}

#[cfg(test)]
mod ordered_list_tests {
    use super::*;

    #[test]
    fn enter_continues_ordered_item_with_incremented_marker() {
        let text = "正文\n1. 第一项";
        let (updated, cursor) = continue_ordered_list(text, text.len()).unwrap();
        assert_eq!(updated, "正文\n1. 第一项\n2. ");
        assert_eq!(cursor, updated.len());
    }

    #[test]
    fn enter_in_middle_renumbers_following_items() {
        let text = "1. 第一项\n2. 第二项\n3. 第三项";
        let cursor = "1. 第一项".len();
        let (updated, cursor) = continue_ordered_list(text, cursor).unwrap();
        assert_eq!(updated, "1. 第一项\n2. \n3. 第二项\n4. 第三项");
        assert_eq!(cursor, "1. 第一项\n2. ".len());
    }

    #[test]
    fn enter_at_last_item_only_appends() {
        // 列表中间被空行断开时，只重排光标后方紧邻的连续组，下一组不动。
        let text = "1. 第一项\n\n5. 另一组";
        let cursor = "1. 第一项".len();
        let (updated, _) = continue_ordered_list(text, cursor).unwrap();
        assert_eq!(updated, "1. 第一项\n2. \n\n5. 另一组");
    }

    #[test]
    fn enter_on_a_deeply_indented_child_keeps_its_indent() {
        let text = "1. 甲：\n    1. 子一\n    2. 子二\n2. 乙";
        let cursor = "1. 甲：\n    1. 子一".len();
        let (updated, cursor) = continue_ordered_list(text, cursor).unwrap();
        assert_eq!(updated, "1. 甲：\n    1. 子一\n    2. \n    3. 子二\n2. 乙");
        assert_eq!(&updated[..cursor], "1. 甲：\n    1. 子一\n    2. ");
    }

    #[test]
    fn enter_on_a_parent_renumbers_siblings_past_its_children() {
        let text = "1. 甲\n2. 乙：\n   1. 子\n3. 丙";
        let cursor = "1. 甲".len();
        let (updated, _) = continue_ordered_list(text, cursor).unwrap();
        assert_eq!(updated, "1. 甲\n2. \n3. 乙：\n   1. 子\n4. 丙");
    }

    #[test]
    fn enter_keeps_separator_and_content_of_renumbered_items() {
        let text = "2. 甲\n3.  乙\n4. 丙";
        let cursor = "2. 甲".len();
        let (updated, _) = continue_ordered_list(text, cursor).unwrap();
        assert_eq!(updated, "2. 甲\n3. \n4.  乙\n5. 丙");
    }

    #[test]
    fn enter_on_empty_item_exits_without_rewriting_the_group() {
        let text = "正文\n1. 第一项；\n1. 第二项，\n1. ";
        let (updated, cursor) = continue_ordered_list(text, text.len()).unwrap();
        assert_eq!(updated, "正文\n1. 第一项；\n1. 第二项，\n");
        assert_eq!(cursor, updated.len());
    }

    #[test]
    fn enter_on_empty_child_promotes_it_before_a_later_enter_exits() {
        let text = "1. 父项\n  1. \n2. 后项";
        let cursor = "1. 父项\n  1. ".len();
        let (promoted, cursor) = continue_ordered_list(text, cursor).unwrap();
        assert_eq!(promoted, "1. 父项\n2. \n3. 后项");
        let (exited, _) = continue_ordered_list(&promoted, cursor).unwrap();
        assert_eq!(exited, "1. 父项\n\n3. 后项");
    }

    #[test]
    fn ordinary_lines_are_left_to_text_edit() {
        assert!(continue_ordered_list("普通正文", "普通正文".len()).is_none());
    }
}

/// 独占一行的插入（区段标记、表题）落点。
#[cfg(test)]
mod own_line_tests {
    use super::*;

    /// 表题要落在表格首行之上：光标停在表格里时，插进来的这行顶开它，
    /// 表题与表格紧邻——正是解析器认表题的位置。
    #[test]
    fn an_own_line_goes_above_the_line_the_cursor_sits_on() {
        let mut text = "前一段。\n\n| 甲 | 乙 |\n| --- | --- |\n".to_string();
        let cursor = text.find("| 甲").expect("表格首行") + "| 甲".len();
        let inserted = splice_own_line(&mut text, cursor, "表：");
        assert_eq!(text, "前一段。\n\n表：\n| 甲 | 乙 |\n| --- | --- |\n");
        assert_eq!(&text[inserted.clone()], "表：");
        // 光标停在冒号后面，接着就能写题名。
        assert_eq!(&text[..inserted.end], "前一段。\n\n表：");
    }

    /// 所在行本来就空就不再补空行；返回的范围仍精确框住插入的那串。
    #[test]
    fn an_own_line_does_not_pad_an_already_empty_line() {
        let mut text = "前一段。\n\n".to_string();
        let end = text.len();
        let inserted = splice_own_line(&mut text, end, "<!-- [正文] -->");
        assert_eq!(text, "前一段。\n\n<!-- [正文] -->\n");
        assert_eq!(&text[inserted.clone()], "<!-- [正文] -->");
        // 区段标记插完把光标送到下一行行首：跨过行尾那个换行就是文末。
        assert_eq!(inserted.end + 1, text.len());
    }

    /// 所在行有字、上面又紧挨着别的字时补一个空行，免得连成同一段；上面已经
    /// 隔着空行就不再补，省得源码里连着三个换行。
    #[test]
    fn an_own_line_pads_only_when_the_line_above_has_text() {
        let mut text = "前一段。\n下一段。".to_string();
        let cursor = text.find("下一段").expect("第二段");
        let inserted = splice_own_line(&mut text, cursor, "表：");
        assert_eq!(text, "前一段。\n\n表：\n下一段。");
        assert_eq!(&text[inserted], "表：");

        let mut spaced = "前一段。\n\n下一段。".to_string();
        let cursor = spaced.find("下一段").expect("第二段");
        splice_own_line(&mut spaced, cursor, "表：");
        assert_eq!(spaced, "前一段。\n\n表：\n下一段。");
    }

    /// 光标位置越界（改完正文还没重绘时编辑框记着的旧位置）不能 panic：
    /// 按文末算，插在末行之上。
    #[test]
    fn an_own_line_clamps_a_stale_cursor() {
        let mut text = "正文".to_string();
        let inserted = splice_own_line(&mut text, 9_999, "表：");
        assert_eq!(text, "表：\n正文");
        assert_eq!(&text[inserted], "表：");
    }
}

#[cfg(test)]
mod quote_tests {
    use super::*;

    /// 光标停在 `at` 这个子串开头。
    fn caret(text: &str, at: &str) -> Range<usize> {
        let index = text.find(at).expect("子串在文中");
        index..index
    }

    #[test]
    fn blank_line_gets_a_template_with_the_placeholder_selected() {
        let text = "前文。\n\n后文。";
        let blank = "前文。
"
        .len();
        let (out, selected, edit) = toggle_quote_region(text, &(blank..blank), None);
        assert_eq!(edit, QuoteEdit::Template);
        assert_eq!(out, "前文。\n\n> 引文内容\n>\n> ——出处\n\n后文。");
        assert_eq!(&out[selected], "引文内容");

        let (out, selected, _) = toggle_quote_region("", &(0..0), Some("案例"));
        assert_eq!(out, "> [!案例] 标题\n>\n> 内容");
        assert_eq!(&out[selected], "标题");
    }

    #[test]
    fn selected_lines_are_wrapped_and_padded() {
        let text = "前文。\n坚持统筹发展和安全。\n\n——《意见》\n后文。";
        let start = text.find("坚持").unwrap();
        let end = text.find("》").unwrap();
        let (out, selected, edit) = toggle_quote_region(text, &(start..end), None);
        assert_eq!(edit, QuoteEdit::Wrapped);
        assert_eq!(
            out,
            "前文。\n\n> 坚持统筹发展和安全。\n>\n> ——《意见》\n\n后文。"
        );
        assert!(selected.is_empty());

        let (out, selected, _) = toggle_quote_region(text, &caret(text, "坚持"), Some("专栏"));
        assert_eq!(
            out,
            "前文。\n\n> [!专栏] 标题\n>\n> 坚持统筹发展和安全。\n\n——《意见》\n后文。"
        );
        assert_eq!(&out[selected], "标题");
    }

    #[test]
    fn a_plain_quote_becomes_a_box_and_a_box_can_be_renamed() {
        let text = "> 一是先定场景。\n> 二是分场景准入。";
        let (out, _, _) = toggle_quote_region(text, &caret(text, "二是"), Some("案例"));
        assert_eq!(
            out,
            "> [!案例] 标题\n>\n> 一是先定场景。\n> 二是分场景准入。"
        );

        let boxed = "> [!案例] 某市做法 {#case:city}\n>\n> 一是先定场景。";
        let (out, _, edit) = toggle_quote_region(boxed, &caret(boxed, "一是"), Some("专栏"));
        assert_eq!(edit, QuoteEdit::Renamed);
        assert_eq!(out, "> [!专栏] 某市做法 {#case:city}\n>\n> 一是先定场景。");
    }

    #[test]
    fn clicking_inside_an_existing_block_removes_the_markers() {
        let text = "前文。\n\n> 引文\n>\n> ——出处\n\n后文。";
        let (out, _, edit) = toggle_quote_region(text, &caret(text, "引文"), None);
        assert_eq!(edit, QuoteEdit::Removed);
        assert_eq!(out, "前文。\n\n引文\n\n——出处\n\n后文。");

        // 文框：同名再点一次去掉，首行只留标题，锚点一并去掉；没有标题的首行整行去掉。
        let boxed = "> [!案例] 某市做法 {#case:city}\n>\n> 一是先定场景。";
        let (out, _, _) = toggle_quote_region(boxed, &caret(boxed, "一是"), Some("案例"));
        assert_eq!(out, "某市做法\n\n一是先定场景。");
        let bare = "> [!例子]\n> 甲";
        let (out, _, _) = toggle_quote_region(bare, &caret(bare, "甲"), None);
        assert_eq!(out, "甲");
    }
}
