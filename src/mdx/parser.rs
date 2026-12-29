//! Markdown → IR 解析器。
//!
//! 输出 [`Vec<Block>`]，供 `docx_research` / `typst_research` 等 emitter 消费。
//!
//! 处理流程：
//! 1. 全局做一遍 [`common::quotes::convert_quotes`] 把所有引号正规化为中文圆引号；
//! 2. 行扫描，按"标题 / 表格 / 列表 / 标记 / 段落 / 空行"分派；
//! 3. 标题文本经 [`common::heading::clean`] 去除旧编号；
//! 4. 段落与列表内容用 [`common::inline::parse`] 拆成 [`Inline`] 序列。

#![allow(dead_code)]

use regex::Regex;
use std::sync::OnceLock;

use crate::document::{quote, table};
use crate::mdx::common::ast::{Block, Inline, QuoteItem, QuoteKind};
use crate::mdx::common::{heading, inline, markers, quotes};

/// 与公文助手 export::parse::parse_heading 一致的 ATX 标题起始判定：
/// 1..=6 个 #，第 hashes 个字节存在且为 ASCII 空白（半角空格、制表符等）。
pub(crate) fn heading_level(line: &str) -> Option<u8> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    if !(1..=6).contains(&hashes)
        || !line
            .as_bytes()
            .get(hashes)
            .is_some_and(u8::is_ascii_whitespace)
    {
        return None;
    }
    Some(hashes as u8)
}

/// 代码围栏结束判据：与 [`parse_code_block`] 完全一致（整行 trim 后恰为 ```）。
/// 带语言后缀或别的内容的 ``` 行不结束代码块，调用方不得另用 `starts_with`。
pub(crate) fn is_code_fence_close(line: &str) -> bool {
    line.trim() == "```"
}

/// 跨多次 [`parse_with_state`] 调用保留的解析状态：宿主把正文按结构区与普通区
/// 切开后分段调用，不编号子树、待绑定的标记不能随分段重开而丢失。
#[derive(Default)]
pub(crate) struct ParseState {
    list_indents: Vec<(usize, u8)>,
    // 刚读到序号表标记、还在等它的表格。标记只管紧邻的下一张表，中间只许隔空行。
    numbered_pending: bool,
    // 文献列表标记：pending 等待紧邻的第一组列表，active 在连续列表项里延续；
    // 中间只许隔空行，空行或别的非空内容结束这一组。
    reference_list_pending: bool,
    reference_list_active: bool,
    // 不编号标记与子树状态：标记只管紧邻的下一个标题，子树按标题层级收束。
    unnumbered: markers::UnnumberedState,
}

impl ParseState {
    /// 普通段落/列表块经过宿主解析后调用：与 mdx 单次整篇解析遇到普通非空内容时
    /// 一致，清掉只许隔空行的待绑定标记；不编号子树跨普通段落继续保留。
    pub(crate) fn note_plain_block(&mut self) {
        self.list_indents.clear();
        self.numbered_pending = false;
        self.reference_list_pending = false;
        self.reference_list_active = false;
        self.unnumbered.clear_pending();
    }
}

/// 把整段 markdown 解析成 IR。
pub fn parse(content: &str) -> Vec<Block> {
    parse_with_state(content, &mut ParseState::default())
}

/// 同 [`parse`]，跨分段复用 `state`。
pub(crate) fn parse_with_state(content: &str, state: &mut ParseState) -> Vec<Block> {
    let lines: Vec<String> = normalize_lines_except_code(content);

    let mut blocks: Vec<Block> = Vec::new();
    let ParseState {
        list_indents,
        numbered_pending,
        reference_list_pending,
        reference_list_active,
        unnumbered,
    } = state;
    let mut i = 0;
    while i < lines.len() {
        let raw = &lines[i];
        let line = raw.trim();

        // 0) 序号表标记 `<!-- [序号表] -->`：本身不落版面，记下来交给紧随的表格。
        if markers::is_numbered_table(line) {
            *numbered_pending = true;
            i += 1;
            continue;
        }
        if !line.is_empty() && !table::is_table_line(line) {
            *numbered_pending = false;
        }

        // 0) 文献列表标记 `<!-- [文献列表] -->`：本身不落版面，只对紧随的第一组列表生效。
        if markers::is_reference_list(line) {
            *reference_list_pending = true;
            *reference_list_active = false;
            list_indents.clear();
            i += 1;
            continue;
        }
        if line.is_empty() {
            *reference_list_active = false;
        } else if detect_list(raw).is_none() {
            *reference_list_pending = false;
            *reference_list_active = false;
        }

        // 0.1) 不编号标记 `<!-- [不编号] -->`：本身不落版面，记下来交给紧随的标题。
        if markers::is_unnumbered(line) {
            unnumbered.mark();
            i += 1;
            continue;
        }
        if !line.is_empty() && heading_level(line).is_none() {
            unnumbered.clear_pending();
        }

        // 0.25) 居中 / 居右标记：标记行不落版面，其下每条非空行各成一个对齐行，
        // 遇到空行结束；区内再写一个对齐标记就从那一行起换成新的对齐方式。
        if let Some(mut align) = markers::align(line) {
            list_indents.clear();
            i += 1;
            while i < lines.len() {
                let text = lines[i].trim();
                if text.is_empty() {
                    break;
                }
                match markers::align(text) {
                    Some(next) => align = next,
                    None => blocks.push(Block::Aligned {
                        align,
                        content: line_inlines(text),
                    }),
                }
                i += 1;
            }
            continue;
        }

        // 0.5) 目录标记 `<!-- [目录] -->`
        if markers::is_toc(line) {
            list_indents.clear();
            blocks.push(Block::Toc);
            i += 1;
            continue;
        }

        // 1) 区段标记 `<!-- [...] -->`
        if let Some(kind) = markers::detect(line) {
            list_indents.clear();
            unnumbered.reset_root();
            blocks.push(Block::Marker(kind));
            i += 1;
            continue;
        }

        // 1.5) 引用块：连续的 `>` 行，遇到不带 `>` 的行（含空行）结束。
        // 专栏首行的 `{#box:id}` 与表题一样剥成锚点块，放在引用块之前。
        if quote::strip_marker(line).is_some() {
            list_indents.clear();
            let start = i;
            while i < lines.len() && quote::strip_marker(&lines[i]).is_some() {
                i += 1;
            }
            let (label, block) = parse_quote(&lines[start..i]);
            if let Some(id) = label {
                blocks.push(Block::Label(id));
            }
            blocks.push(block);
            continue;
        }

        // 2) 标题 `#` ~ `######`（尾部 `{#id}` 剥离为交叉引用锚点）；
        // 起始判定与公文助手 parse_heading 完全一致：1..=6 个 # 且后一个字符是 ASCII 空白，
        // 否则按普通正文解析（##标题、全角空格、裸 ##、七个 # 都不当标题占章号）。
        if let Some(level) = heading_level(line) {
            list_indents.clear();
            let rest = &line[level as usize..];
            let body = heading::clean(rest.trim());
            let (body, label) = strip_label_attr(&body);
            if unnumbered.covers(level) {
                blocks.push(Block::Unnumbered);
            }
            if let Some(id) = label {
                blocks.push(Block::Label(id));
            }
            // 标题不走行内解析，反斜杠转义在这里单独去掉，与正文一致。
            blocks.push(Block::Heading {
                level,
                text: inline::unescape(&body),
                line: i + 1,
            });
            i += 1;
            continue;
        }

        // 3) 代码块 ```...```
        if line.starts_with("```") {
            list_indents.clear();
            let (parsed, new_i) = parse_code_block(&lines, i);
            if let Some((lang, content)) = parsed {
                blocks.push(Block::CodeBlock { lang, content });
                i = new_i;
                continue;
            }
            // 退化：当作普通段落
            blocks.push(Block::Paragraph(inline::parse(line)));
            i += 1;
            continue;
        }

        // 3.5) 独立公式块 $$...$$（定界符独占一行，或单行 `$$...$$` 写法）
        if line.starts_with("$$") {
            list_indents.clear();
            let (content, new_i) = parse_math_block(&lines, i);
            if content.is_empty() {
                // 空公式（如 `$$$$`）没有实际内容，退化当作普通段落
                blocks.push(Block::Paragraph(inline::parse(line)));
                i += 1;
                continue;
            }
            blocks.push(Block::Math(content));
            i = new_i;
            continue;
        }

        // 4) 表格 (must check for table first to avoid confusing | with text)
        if table::is_table_line(line) {
            list_indents.clear();
            let leading_caption = take_leading_table_caption(&mut blocks);
            let (parsed, new_i) = table::parse_table(&lines, i);
            if let Some(table::ParsedTable {
                rows,
                spans,
                header_rows,
            }) = parsed
            {
                // 表前已有表题时不再往后找：表后那一行多半是下一张表的表前表题，
                // 顺手吞掉的话下一张表就没了题目。
                let (caption, final_i) = match leading_caption {
                    Some(caption) => (Some(caption), new_i),
                    None => parse_trailing_table_caption(&lines, new_i),
                };
                let (caption, label) = match caption {
                    Some((c, l)) => (Some(c), l),
                    None => (None, None),
                };
                // 表题尾部 `{#id}` 锚点挂在随后的表格块上
                if let Some(id) = label {
                    blocks.push(Block::Label(id));
                }
                blocks.push(Block::Table {
                    rows,
                    header_rows,
                    caption,
                    spans,
                    numbered: std::mem::take(numbered_pending),
                });
                i = final_i;
                continue;
            }
            if let Some((caption, _)) = leading_caption {
                blocks.push(Block::Paragraph(inline::parse(&format!(
                    "Table: {}",
                    caption
                ))));
            }
            // 退化：当作普通段落
            blocks.push(Block::Paragraph(inline::parse(line)));
            i += 1;
            continue;
        }

        // 4) 列表项
        if let Some((ordered, indent, content)) = detect_list(raw) {
            let level = resolve_list_level(list_indents, indent);
            let reference_list = if *reference_list_pending {
                *reference_list_pending = false;
                *reference_list_active = true;
                true
            } else {
                *reference_list_active
            };
            blocks.push(Block::List {
                ordered,
                level,
                content: inline::parse(&content),
                reference_list,
            });
            i += 1;
            continue;
        }

        // 5) 空行
        if line.is_empty() {
            blocks.push(Block::Empty);
            i += 1;
            continue;
        }

        // 6) 普通段落
        list_indents.clear();
        blocks.push(Block::Paragraph(inline::parse(line)));
        i += 1;
    }
    blocks
}

/// 一组连续的 `>` 行 → 引用块，连同文框标题上的锚点。
///
/// 块内每条非空行各成一段（空的 `>` 行只起分隔作用），行首写 `- ` / `1. `
/// 的是列表项，引文里 `——` 开头的是出处。块内不认标题、表格：引用块不进
/// 章节编号，也不排表。
fn parse_quote(lines: &[String]) -> (Option<String>, Block) {
    let mut inner: Vec<&str> = lines
        .iter()
        .filter_map(|l| quote::strip_marker(l))
        .collect();
    let mut kind = QuoteKind::Citation;
    let mut label = None;
    if let Some((name, title)) = inner.first().and_then(|first| quote::box_head(first)) {
        let (title, id) = strip_label_attr(title);
        label = id;
        kind = QuoteKind::Box {
            name: inline::unescape(name),
            title: inline::parse(&title),
        };
        inner.remove(0);
    }
    let boxed = matches!(kind, QuoteKind::Box { .. });
    let items = inner
        .into_iter()
        .filter(|text| !text.is_empty())
        .map(|text| {
            if let Some((ordered, _, content)) = detect_list(text) {
                QuoteItem::List {
                    ordered,
                    content: inline::parse(&content),
                }
            } else if !boxed && quote::is_source(text) {
                QuoteItem::Source(inline::parse(text))
            } else {
                QuoteItem::Paragraph(line_inlines(text))
            }
        })
        .collect();
    (label, Block::Quote { kind, items })
}

/// 居中 / 居右区、引用块里的一整行：整行是一对 `$$...$$` 就是独立公式，
/// 否则按行内格式解析。
fn line_inlines(text: &str) -> Vec<Inline> {
    match display_math_line(text) {
        Some(source) => vec![Inline::DisplayMath(source.to_string())],
        None => inline::parse(text),
    }
}

/// 整行被一对 `$$` 包住、中间有内容：返回公式源码。与公文助手预览的
/// `math_flow::block_source` 同一口径。
fn display_math_line(text: &str) -> Option<&str> {
    let text = text.trim();
    if text.len() <= 4 {
        return None;
    }
    text.strip_prefix("$$")?
        .strip_suffix("$$")
        .map(str::trim)
        .filter(|inner| !inner.is_empty())
}

fn take_leading_table_caption(blocks: &mut Vec<Block>) -> Option<(String, Option<String>)> {
    let mut empty_tail = Vec::new();
    while matches!(blocks.last(), Some(Block::Empty)) {
        empty_tail.push(blocks.pop().expect("last block"));
    }

    let caption = match blocks.last() {
        Some(Block::Paragraph(inlines)) => {
            let text = inline::flatten(inlines);
            parse_table_caption_marker(&text)
        }
        _ => None,
    };

    if caption.is_some() {
        blocks.pop();
    } else {
        while let Some(block) = empty_tail.pop() {
            blocks.push(block);
        }
    }

    caption
}

fn parse_trailing_table_caption(
    lines: &[String],
    start: usize,
) -> (Option<(String, Option<String>)>, usize) {
    let mut i = start;
    while i < lines.len() && lines[i].trim().is_empty() {
        i += 1;
    }

    if i < lines.len() {
        // 表前表题取自已解析段落的 `flatten`，转义已去；表后表题是原始行，这里补去。
        if let Some((caption, label)) = parse_table_caption_marker(lines[i].trim()) {
            return (Some((inline::unescape(&caption), label)), i + 1);
        }
    }

    (None, start)
}

fn parse_table_caption_marker(line: &str) -> Option<(String, Option<String>)> {
    let trimmed = line.trim();

    // 带编号的表格标记（"表1：标题" / "表 1.2 标题" / "表E.1：标题" / "Table 1: 标题"）。
    // 编号必须由 LaTeX 表格计数器自动生成，此处剥除以避免重复编号。
    // 编号段必须含数字，避免把 "Table of contents" 这类正文误判为表题。
    static NUMBERED: OnceLock<Regex> = OnceLock::new();
    let numbered = NUMBERED.get_or_init(|| {
        Regex::new(
            r"^(?i:表|table)\s*(?:[A-Za-z]?\d+|[A-Za-z][.\-]\d+)(?:[.\-][A-Za-z0-9]+)*\s*(?:[:：]\s*|\s+)(.+)$",
        )
        .expect("invalid numbered table caption pattern")
    });
    if let Some(caps) = numbered.captures(trimmed) {
        let caption = strip_caption_number(caps[1].trim());
        if !caption.is_empty() {
            return Some(strip_label_attr(&caption));
        }
    }

    let caption = trimmed
        .strip_prefix("Table:")
        .or_else(|| trimmed.strip_prefix("table:"))
        .or_else(|| trimmed.strip_prefix("TABLE:"))
        .or_else(|| trimmed.strip_prefix("表:"))
        .or_else(|| trimmed.strip_prefix("表："))
        .or_else(|| trimmed.strip_prefix(':'))
        .or_else(|| trimmed.strip_prefix('：'))?;
    let caption = strip_caption_number(caption.trim());
    if caption.is_empty() {
        None
    } else {
        Some(strip_label_attr(&caption))
    }
}

/// 剥除文本尾部的 `{#id}` 交叉引用锚点，返回 (剩余文本, label)。
fn strip_label_attr(text: &str) -> (String, Option<String>) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"\s*\{#([A-Za-z][\w:.-]*)\}\s*$").expect("invalid label attr regex")
    });
    match re.captures(text) {
        Some(caps) => {
            let m = caps.get(0).expect("label attr whole group");
            (
                text[..m.start()].trim_end().to_string(),
                Some(caps[1].to_string()),
            )
        }
        None => (text.to_string(), None),
    }
}

/// 剥除表题开头残留的旧编号（": 4.6 CH-06 标题" / "Table: 3 标题" / ": E.1 标题" /
/// ": 附录E 标题"），规则与 [`heading::clean`] 的数字编号部分一致；编号由 LaTeX 自动生成。
/// 字母编号仅限单字母+分隔符+数字（如 "E.1"），避免误伤 "CH-06" 这类产品代号。
fn strip_caption_number(caption: &str) -> String {
    static APPENDIX: OnceLock<Regex> = OnceLock::new();
    let appendix = APPENDIX.get_or_init(|| {
        Regex::new(r"^附录\s*[A-Za-z0-9]+(?:[.\-][A-Za-z0-9]+)*\s*[、.．:：]?\s*")
            .expect("invalid appendix caption pattern")
    });
    let caption = appendix.replace(caption, "");

    static LEADING_NUM: OnceLock<Regex> = OnceLock::new();
    let leading_num = LEADING_NUM.get_or_init(|| {
        Regex::new(r"^(?:\d+(?:\.\d+)*|[A-Za-z][.\-]\d+(?:[.\-]\d+)*)[.．、]?\s+([^\d\s])")
            .expect("invalid caption number pattern")
    });
    // 标题首字符用捕获组保留，避免随编号一起被替换掉
    leading_num.replace(&caption, "$1").trim().to_string()
}

fn normalize_lines_except_code(content: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut in_code = false;
    let mut in_math = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") && !in_math {
            lines.push(line.to_string());
            in_code = !in_code;
            continue;
        }

        if in_code {
            lines.push(line.to_string());
            continue;
        }

        // 公式块与代码块一样不做引号正规化，避免公式源码里的 ASCII 引号被改写
        if in_math {
            if trimmed.ends_with("$$") {
                in_math = false;
            }
            lines.push(line.to_string());
            continue;
        }
        if trimmed.starts_with("$$") {
            // 单行 `$$...$$` 不切换状态；`$$` 独占一行或 `$$` 起始未闭合时开启公式块
            if trimmed == "$$" || !trimmed.ends_with("$$") {
                in_math = true;
            }
            lines.push(line.to_string());
            continue;
        }

        lines.push(quotes::convert_quotes(line));
    }

    lines
}

/// 列表行识别：返回 `(ordered, 前导空白列数, 去前缀的文本)`。
fn detect_list(raw: &str) -> Option<(bool, usize, String)> {
    let trimmed_start = raw.trim_start();
    if trimmed_start.is_empty() {
        return None;
    }

    let indent = raw.len() - trimmed_start.len();
    if let Some(rest) = trimmed_start.strip_prefix("- ") {
        return Some((false, indent, rest.trim().to_string()));
    }
    if let Some(rest) = trimmed_start.strip_prefix("* ") {
        return Some((false, indent, rest.trim().to_string()));
    }
    let re = numbered_list_regex();
    if re.is_match(trimmed_start) {
        let stripped = re.replace(trimmed_start, "").to_string();
        return Some((true, indent, stripped));
    }
    None
}

/// 把连续列表中的实际缩进变化映射为最多六级层级。
///
/// 相邻列表项只要缩进增加，就进入下一层，因此 2 空格和 4 空格两种常见写法
/// 都能稳定表达多层列表。列表从缩进位置开始且缺少父项时，保留旧规则作为回退，
/// 兼容既有文档中独立书写的二级、三级列表片段。
fn resolve_list_level(indents: &mut Vec<(usize, u8)>, indent: usize) -> u8 {
    if let Some(position) = indents.iter().position(|(known, _)| *known == indent) {
        let level = indents[position].1;
        indents.truncate(position + 1);
        return level;
    }

    if let Some(&(current_indent, current_level)) = indents.last() {
        if indent > current_indent {
            let level = current_level.saturating_add(1).min(6);
            indents.push((indent, level));
            return level;
        }

        while indents.last().is_some_and(|(known, _)| *known > indent) {
            indents.pop();
        }
    }

    let level = indent_to_level(indent);
    indents.push((indent, level));
    level
}

fn indent_to_level(indent: usize) -> u8 {
    match indent {
        0 => 1,
        1..=4 => 2,
        5..=8 => 3,
        9..=12 => 4,
        13..=16 => 5,
        _ => 6,
    }
}

/// 解析以三个反引号包围、可带语言名称的代码块。
/// 返回 (lang, content) 和结束行之后的索引。
fn parse_code_block(lines: &[String], start: usize) -> (Option<(Option<String>, String)>, usize) {
    let first = &lines[start];
    let first_trimmed = first
        .trim_start()
        .trim_start_matches('`')
        .split_whitespace()
        .next()
        .unwrap_or("");
    let lang = if first_trimmed.is_empty() {
        None
    } else {
        Some(first_trimmed.to_string())
    };

    let mut content = String::new();
    let mut i = start + 1;
    while i < lines.len() {
        let line = &lines[i];
        if is_code_fence_close(line) {
            // 找到结束标记
            return (Some((lang, content.trim_matches('\n').to_string())), i + 1);
        }
        if !content.is_empty() {
            content.push('\n');
        }
        content.push_str(line);
        i += 1;
    }
    // 没有找到结束标记，把剩下的都当作内容
    (Some((lang, content.trim_matches('\n').to_string())), i)
}

/// 解析以独占一行的 `$$` 定界的独立公式块，兼容单行 `$$...$$` 写法。
/// 未找到结束标记时把剩余行都当作公式内容（与代码块行为一致）。
/// 返回 `$$` 之间的公式源码原文和结束行之后的索引。
fn parse_math_block(lines: &[String], start: usize) -> (String, usize) {
    let first = lines[start].trim();
    let rest = first[2..].trim();

    // 单行写法：`$$E=mc^2$$`；`$$$$` 视为空公式，交给调用方退化处理
    if let Some(inner) = rest.strip_suffix("$$") {
        let inner = inner.trim();
        if !inner.is_empty() {
            return (inner.to_string(), start + 1);
        }
        if rest == "$$" {
            return (String::new(), start + 1);
        }
    }

    // 多行写法：开始行 `$$` 之后可带首行内容，直到出现以 `$$` 结尾（或等于 `$$`）的行
    let mut content = String::new();
    if !rest.is_empty() {
        content.push_str(rest);
    }
    let mut i = start + 1;
    while i < lines.len() {
        let line = &lines[i];
        let trimmed = line.trim();
        if trimmed == "$$" {
            return (content.trim_matches('\n').to_string(), i + 1);
        }
        // 结束定界符与末行内容同行：如 `E=mc^2$$`
        if let Some(inner) = trimmed.strip_suffix("$$") {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(inner.trim_end());
            return (content.trim_matches('\n').to_string(), i + 1);
        }
        if !content.is_empty() {
            content.push('\n');
        }
        content.push_str(line);
        i += 1;
    }
    // 没有找到结束标记，把剩下的都当作内容
    (content.trim_matches('\n').to_string(), i)
}

fn numbered_list_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d+\.\s*").expect("invalid numbered list regex"))
}

/// 把行内 Inline 序列原样拼回字符串（debug 用）。
#[allow(dead_code)]
pub fn render_text(inlines: &[Inline]) -> String {
    inline::flatten(inlines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mdx::common::ast::MarkerKind;

    fn paragraph_text(b: &Block) -> String {
        match b {
            Block::Paragraph(inlines) => inline::flatten(inlines),
            _ => panic!("not a paragraph: {:?}", b),
        }
    }

    #[test]
    fn parses_headings_and_strips_numbering() {
        let blocks = parse("# 一、引言\n## 1.1 背景\n### （一）问题\n");
        let titles: Vec<&str> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Heading { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(titles, vec!["引言", "背景", "问题"]);
    }

    #[test]
    fn parses_paragraphs_with_bold_italic() {
        let blocks = parse("一段**加粗**和*斜体*文字。\n");
        let para = blocks
            .iter()
            .find(|b| matches!(b, Block::Paragraph(_)))
            .expect("paragraph");
        let inlines = match para {
            Block::Paragraph(v) => v,
            _ => unreachable!(),
        };
        assert!(matches!(&inlines[0], Inline::Text(t) if t == "一段"));
        assert!(
            matches!(&inlines[1], Inline::Bold(children) if matches!(children.as_slice(), [Inline::Text(t)] if t == "加粗"))
        );
        assert!(matches!(&inlines[2], Inline::Text(t) if t == "和"));
        assert!(
            matches!(&inlines[3], Inline::Italic(children) if matches!(children.as_slice(), [Inline::Text(t)] if t == "斜体"))
        );
    }

    #[test]
    fn detects_markers() {
        let blocks = parse(
            "<!-- [摘要] -->\n<!-- [附录] -->\n<!-- [附件] -->\n<!-- [版本变更记录] -->\n<!-- [正文] -->\n<!-- [参考文献] -->\n<!-- 【部分】 -->\n",
        );
        let kinds: Vec<MarkerKind> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Marker(k) => Some(*k),
                _ => None,
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                MarkerKind::Abstract,
                MarkerKind::Appendix,
                MarkerKind::Attachment,
                MarkerKind::Changelog,
                MarkerKind::Body,
                MarkerKind::Reference,
                MarkerKind::Part,
            ]
        );
    }

    /// 标题前是否挂了 `Block::Unnumbered`，按标题出现顺序列出 (文字, 不编号)。
    fn heading_numbering(blocks: &[Block]) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        let mut unnumbered = false;
        for b in blocks {
            match b {
                Block::Unnumbered => unnumbered = true,
                Block::Heading { text, .. } => {
                    out.push((text.clone(), std::mem::take(&mut unnumbered)));
                }
                Block::Label(_) => {}
                _ => unnumbered = false,
            }
        }
        out
    }

    /// 不编号标记管紧随标题的整棵子树：同级或更高一级的标题恢复编号。
    #[test]
    fn unnumbered_marker_covers_the_heading_subtree() {
        let blocks = parse(concat!(
            "<!-- [不编号] -->\n\n",
            "## 前言 {#chap:qy}\n\n正文。\n\n",
            "### 编写说明\n\n",
            "#### 细则\n\n",
            "## 研究背景\n\n",
            "### 基本情况\n\n",
            "<!-- [不编号] -->\n",
            "### 附带说明\n\n",
            "#### 其一\n\n",
            "### 主要问题\n",
        ));
        assert_eq!(
            heading_numbering(&blocks),
            vec![
                ("前言".to_string(), true),
                ("编写说明".to_string(), true),
                ("细则".to_string(), true),
                ("研究背景".to_string(), false),
                ("基本情况".to_string(), false),
                ("附带说明".to_string(), true),
                ("其一".to_string(), true),
                ("主要问题".to_string(), false),
            ]
        );
        // 锚点仍紧挨着标题，不编号块在它前面
        let at = blocks
            .iter()
            .position(|b| matches!(b, Block::Unnumbered))
            .unwrap();
        assert!(matches!(&blocks[at + 1], Block::Label(id) if id == "chap:qy"));
    }

    /// 标记后面紧跟的不是标题就不生效；区段标记结束不编号子树。
    #[test]
    fn unnumbered_marker_needs_a_heading_and_stops_at_section_markers() {
        let blocks = parse(concat!(
            "<!-- [不编号] -->\n",
            "一段正文。\n\n",
            "## 研究背景\n\n",
            "<!-- [不编号] -->\n",
            "## 结束语\n\n",
            "<!-- [附录] -->\n\n",
            "## 附录甲\n",
        ));
        assert_eq!(
            heading_numbering(&blocks),
            vec![
                ("研究背景".to_string(), false),
                ("结束语".to_string(), true),
                ("附录甲".to_string(), false),
            ]
        );
        assert!(
            !blocks
                .iter()
                .any(|b| matches!(b, Block::Paragraph(p) if format!("{p:?}").contains("不编号"))),
            "标记本身不落版面：{blocks:?}"
        );
    }

    /// 目录标记不是区段标记：解析成独立的 `Block::Toc`，原位保留，不改变区段。
    #[test]
    fn detects_toc_marker_in_place() {
        let blocks =
            parse("<!-- [摘要] -->\n\n摘要。\n\n<!-- [目录] -->\n\n<!-- 【TOC】 -->\n\n## 引言\n");
        let toc_at: Vec<usize> = blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| matches!(b, Block::Toc))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(toc_at.len(), 2, "{blocks:?}");
        let para_at = blocks
            .iter()
            .position(|b| matches!(b, Block::Paragraph(_)))
            .unwrap();
        assert!(para_at < toc_at[0], "目录应排在摘要段落之后：{blocks:?}");
        assert!(
            !blocks
                .iter()
                .any(|b| matches!(b, Block::Paragraph(i) if inline::flatten(i).contains("目录"))),
            "目录标记不应原样印成段落：{blocks:?}"
        );
    }

    /// 序号表标记：本身不成块（不会印到纸上），紧随的表格认成序号表，
    /// 表格里的 `||` 与 `^^` 解析成合并单元格。
    /// 居中 / 居右标记：其下各行成对齐行，区内不认标题、列表，空行结束。
    #[test]
    fn align_marker_covers_lines_until_blank() {
        use crate::mdx::common::ast::LineAlign;
        let blocks = parse("<!-- [居中] -->\n第一行\n# 不是标题\n<!-- [居右] -->\n1. 右边\n\n正文");
        let aligned: Vec<(LineAlign, String)> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Aligned { align, content } => Some((*align, inline::flatten(content))),
                _ => None,
            })
            .collect();
        assert_eq!(
            aligned,
            vec![
                (LineAlign::Center, "第一行".to_string()),
                (LineAlign::Center, "# 不是标题".to_string()),
                (LineAlign::Right, "1. 右边".to_string()),
            ]
        );
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, Block::Paragraph(i) if inline::flatten(i) == "正文"))
        );
        assert!(!blocks.iter().any(|b| matches!(b, Block::Heading { .. })));
    }

    #[test]
    fn numbered_table_marker_flags_the_next_table() {
        let md = "表：任务分工\n<!-- [序号表] -->\n\n| 序号 | 事项 | 单位 |\n|---|---|---|\n| （一）重点工作 |||\n| 1 | 编制计划 | 办公室 |\n| 2 | ^^ | 财务处 |\n";
        let blocks = parse(md);
        assert!(
            !blocks.iter().any(|block| matches!(
                block,
                Block::Paragraph(inlines) if inline::flatten(inlines).contains("序号表")
            )),
            "标记不得落成段落：{blocks:?}"
        );
        let Some(Block::Table {
            caption,
            spans,
            numbered,
            rows,
            ..
        }) = blocks.iter().find(|b| matches!(b, Block::Table { .. }))
        else {
            panic!("应当解析出表格：{blocks:?}");
        };
        assert!(numbered);
        assert_eq!(caption.as_deref(), Some("任务分工"), "标记不挡表题");
        assert_eq!(rows[1][0], "（一）重点工作");
        assert_eq!(
            spans,
            &vec![
                table::TableSpan {
                    row: 1,
                    column: 0,
                    row_span: 1,
                    column_span: 3,
                },
                table::TableSpan {
                    row: 2,
                    column: 1,
                    row_span: 2,
                    column_span: 1,
                },
            ]
        );
    }

    /// 两张表各带表前表题：前一张不能把后一张的表题当成自己的表后表题吞掉。
    #[test]
    fn leading_caption_of_the_next_table_is_not_swallowed() {
        let md =
            "表：甲\n| A | B |\n|---|---|\n| 1 | 2 |\n\n表：乙\n| C | D |\n|---|---|\n| 3 | 4 |\n";
        let captions = parse(md)
            .into_iter()
            .filter_map(|block| match block {
                Block::Table { caption, .. } => Some(caption),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            captions,
            vec![Some("甲".to_string()), Some("乙".to_string())]
        );
    }

    #[test]
    fn numbered_table_marker_is_void_after_other_text() {
        let md = "<!-- [序号表] -->\n正文一句。\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
        let blocks = parse(md);
        assert!(blocks.iter().any(|b| matches!(
            b,
            Block::Table {
                numbered: false,
                ..
            }
        )));
    }

    #[test]
    fn parses_table_block() {
        let md = "| 列A | 列B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n";
        let blocks = parse(md);
        let table = blocks
            .iter()
            .find(|b| matches!(b, Block::Table { .. }))
            .expect("table");
        if let Block::Table { rows, caption, .. } = table {
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[0], vec!["列A".to_string(), "列B".to_string()]);
            assert_eq!(rows[2], vec!["3".to_string(), "4".to_string()]);
            assert_eq!(caption, &None);
        }
    }

    #[test]
    fn parses_leading_table_caption() {
        let md = "Table: 测试表格\n\n| 列A | 列B |\n|---|---|\n| 1 | 2 |\n";
        let blocks = parse(md);
        let tables: Vec<_> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Table { caption, .. } => Some(caption.as_deref()),
                _ => None,
            })
            .collect();
        assert_eq!(tables, vec![Some("测试表格")]);
        assert!(!blocks.iter().any(|b| match b {
            Block::Paragraph(inlines) => inline::flatten(inlines).contains("Table:"),
            _ => false,
        }));
    }

    #[test]
    fn parses_trailing_table_caption() {
        let md = "| 列A | 列B |\n|---|---|\n| 1 | 2 |\n\n: 测试表格\n";
        let blocks = parse(md);
        let caption = blocks
            .iter()
            .find_map(|b| match b {
                Block::Table { caption, .. } => caption.as_deref(),
                _ => None,
            })
            .expect("caption");
        assert_eq!(caption, "测试表格");
    }

    #[test]
    fn parses_bare_fullwidth_colon_table_caption_before_and_after_table() {
        let table = "| 列A | 列B |\n|---|---|\n| 1 | 2 |\n";
        for md in [
            format!("：中文表题\n\n{table}"),
            format!("{table}\n\n：中文表题\n"),
        ] {
            let blocks = parse(&md);
            let caption = blocks
                .iter()
                .find_map(|b| match b {
                    Block::Table { caption, .. } => caption.as_deref(),
                    _ => None,
                })
                .expect("caption");
            assert_eq!(caption, "中文表题", "{md}");
            assert!(
                !blocks.iter().any(|b| matches!(
                    b,
                    Block::Paragraph(inlines) if inline::flatten(inlines).contains("中文表题")
                )),
                "表题不得残留为普通段落：{md}"
            );
        }
    }

    #[test]
    fn headings_and_captions_drop_backslash_escapes() {
        let blocks = parse("## 第\\*1\\*号文件\n");
        assert!(matches!(&blocks[0], Block::Heading { text, .. } if text == "第*1*号文件"));

        let captions = |md: &str| -> Vec<String> {
            parse(md)
                .iter()
                .filter_map(|b| match b {
                    Block::Table { caption, .. } => caption.clone(),
                    _ => None,
                })
                .collect()
        };
        let table = "| 列A | 列B |\n|---|---|\n| 1 | 2 |\n";
        assert_eq!(
            captions(&format!("Table: 单价\\$与\\*号\n\n{table}")),
            ["单价$与*号"]
        );
        assert_eq!(
            captions(&format!("{table}\n: 单价\\$与\\*号\n")),
            ["单价$与*号"]
        );
    }

    #[test]
    fn parses_chinese_table_caption_marker() {
        let md = "表：中文表题\n\n| 列A | 列B |\n|---|---|\n| 1 | 2 |\n";
        let blocks = parse(md);
        let caption = blocks
            .iter()
            .find_map(|b| match b {
                Block::Table { caption, .. } => caption.as_deref(),
                _ => None,
            })
            .expect("caption");
        assert_eq!(caption, "中文表题");
    }

    #[test]
    fn strips_number_from_table_caption_markers() {
        // 编号交给 LaTeX 表格计数器自动生成，标记里的旧编号必须剥除
        let cases = [
            ("表1：中文表题", "中文表题"),
            ("表 1: 中文表题", "中文表题"),
            ("表1.2 中文表题", "中文表题"),
            ("表 1-1 中文表题", "中文表题"),
            ("表E.1：中文表题", "中文表题"),
            ("表 E-1 中文表题", "中文表题"),
            ("Table 1: 测试表格", "测试表格"),
            ("table 2.3：测试表格", "测试表格"),
        ];
        for (marker, expected) in cases {
            let md = format!("{}\n\n| 列A | 列B |\n|---|---|\n| 1 | 2 |\n", marker);
            let blocks = parse(&md);
            let caption = blocks
                .iter()
                .find_map(|b| match b {
                    Block::Table { caption, .. } => caption.as_deref(),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("caption for {:?}", marker));
            assert_eq!(caption, expected, "marker {:?}", marker);
            // 带编号的标记行不得残留为普通段落，否则与自动编号重复
            assert!(
                !blocks.iter().any(|b| match b {
                    Block::Paragraph(inlines) => inline::flatten(inlines).contains(marker),
                    _ => false,
                }),
                "marker {:?} left as paragraph",
                marker
            );
        }
    }

    #[test]
    fn strips_number_from_caption_text() {
        // 表题文本开头残留的旧编号（"4.6" / "3"）也必须剥除
        let cases = [
            (
                ": 4.6 CH-06 产品清单、任务筹划与任务分配",
                "CH-06 产品清单、任务筹划与任务分配",
            ),
            (": E.1 附录表题", "附录表题"),
            (": 附录E 集成任务清单", "集成任务清单"),
            ("Table: 3 测试表格", "测试表格"),
            ("表：1.2 中文表题", "中文表题"),
        ];
        for (marker, expected) in cases {
            let md = format!("| 列A | 列B |\n|---|---|\n| 1 | 2 |\n\n{}\n", marker);
            let blocks = parse(&md);
            let caption = blocks
                .iter()
                .find_map(|b| match b {
                    Block::Table { caption, .. } => caption.as_deref(),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("caption for {:?}", marker));
            assert_eq!(caption, expected, "marker {:?}", marker);
        }
    }

    #[test]
    fn plain_table_words_not_treated_as_caption() {
        // "Table of contents" 这类正文不含数字编号，不得被误判为表题
        let md = "Table of contents\n\n| 列A | 列B |\n|---|---|\n| 1 | 2 |\n";
        let blocks = parse(md);
        assert!(blocks.iter().any(|b| match b {
            Block::Paragraph(inlines) => inline::flatten(inlines) == "Table of contents",
            _ => false,
        }));
        let caption = blocks.iter().find_map(|b| match b {
            Block::Table { caption, .. } => caption.as_deref(),
            _ => None,
        });
        assert_eq!(caption, None);
    }

    #[test]
    fn lists_track_indent_levels() {
        let md = "- 一级\n  - 二级\n      - 三级\n";
        let blocks = parse(md);
        let levels: Vec<u8> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::List { level, .. } => Some(*level),
                _ => None,
            })
            .collect();
        assert_eq!(levels, vec![1, 2, 3]);
    }

    #[test]
    fn lists_accept_two_space_multilevel_indentation() {
        let md = "- 一级\n  - 二级\n    - 三级\n      - 四级\n        - 五级\n          - 六级\n";
        let blocks = parse(md);
        let levels: Vec<u8> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::List { level, .. } => Some(*level),
                _ => None,
            })
            .collect();
        assert_eq!(levels, vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn independent_indented_list_keeps_legacy_level() {
        let md = "说明文字\n      - 独立三级列表\n";
        let blocks = parse(md);
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block, Block::List { level: 3, .. }))
        );
    }

    fn quote_blocks(md: &str) -> Vec<(QuoteKind, Vec<QuoteItem>)> {
        parse(md)
            .into_iter()
            .filter_map(|b| match b {
                Block::Quote { kind, items } => Some((kind, items)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn consecutive_quote_lines_form_one_citation_with_a_source() {
        let blocks =
            quote_blocks("正文\n\n> 第一段\n> 仍是一行一段\n>\n> - 列表项\n> ——《意见》\n\n正文");
        assert_eq!(blocks.len(), 1);
        let (kind, items) = &blocks[0];
        assert_eq!(*kind, QuoteKind::Citation);
        assert!(matches!(&items[0], QuoteItem::Paragraph(i) if inline::flatten(i) == "第一段"));
        assert!(
            matches!(&items[1], QuoteItem::Paragraph(i) if inline::flatten(i) == "仍是一行一段")
        );
        assert!(
            matches!(&items[2], QuoteItem::List { ordered: false, content } if inline::flatten(content) == "列表项")
        );
        assert!(matches!(&items[3], QuoteItem::Source(i) if inline::flatten(i) == "——《意见》"));
    }

    #[test]
    fn a_blank_line_ends_the_quote_and_escaped_markers_stay_text() {
        let blocks = parse("> 甲\n\n> 乙\n\n\\> 字面\n\n>5%的企业");
        assert_eq!(
            blocks
                .iter()
                .filter(|b| matches!(b, Block::Quote { .. }))
                .count(),
            2
        );
        let texts: Vec<String> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Paragraph(i) => Some(inline::flatten(i)),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["> 字面".to_string(), ">5%的企业".to_string()]);
    }

    #[test]
    fn box_title_line_carries_the_label_and_dashes_stay_paragraphs() {
        let blocks = parse("> [!案例] 某市做法 {#case:city}\n>\n> 一是……\n> ——不是出处");
        assert!(matches!(&blocks[0], Block::Label(id) if id == "case:city"));
        let Block::Quote {
            kind: QuoteKind::Box { name, title },
            items,
        } = &blocks[1]
        else {
            panic!("应是文框：{blocks:?}");
        };
        assert_eq!(name, "案例");
        assert_eq!(inline::flatten(title), "某市做法");
        assert_eq!(items.len(), 2);
        assert!(
            items
                .iter()
                .all(|item| matches!(item, QuoteItem::Paragraph(_)))
        );
    }

    #[test]
    fn quotes_normalized_globally() {
        let blocks = parse("说\"你好\"。\n");
        let p = paragraph_text(&blocks[0]);
        assert!(
            p.contains('\u{201c}') && p.contains('\u{201d}'),
            "got {:?}",
            p
        );
    }

    #[test]
    fn ordered_list_distinguished() {
        let blocks = parse("1. 第一\n- 第二\n");
        let mut iter = blocks.iter().filter_map(|b| match b {
            Block::List { ordered, .. } => Some(*ordered),
            _ => None,
        });
        assert_eq!(iter.next(), Some(true));
        assert_eq!(iter.next(), Some(false));
    }

    #[test]
    fn code_block_preserves_ascii_quotes() {
        let blocks = parse("```rust\nlet s = \"hello\";\n```\n");
        let code = blocks
            .iter()
            .find_map(|b| match b {
                Block::CodeBlock { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .expect("code block");
        assert_eq!(code, "let s = \"hello\";");
    }

    #[test]
    fn fenced_code_does_not_create_citations() {
        let blocks = parse("```text\n[@key]\n```\n");
        assert!(matches!(
            &blocks[0],
            Block::CodeBlock { content, .. } if content == "[@key]"
        ));
    }

    #[test]
    fn code_block_uses_first_info_word_as_language() {
        let blocks = parse("```rust {#id}\nfn main() {}\n```\n");
        let lang = blocks
            .iter()
            .find_map(|b| match b {
                Block::CodeBlock { lang, .. } => lang.as_deref(),
                _ => None,
            })
            .expect("language");
        assert_eq!(lang, "rust");
    }

    #[test]
    fn parses_display_math_block() {
        let md = "前文。\n\n$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$\n\n后文。\n";
        let blocks = parse(md);
        let math = blocks
            .iter()
            .find_map(|b| match b {
                Block::Math(c) => Some(c.as_str()),
                _ => None,
            })
            .expect("math block");
        assert_eq!(math, "\\int_0^1 x^2\\,dx = \\frac{1}{3}");
    }

    /// 居中 / 居右区、引用块里整行的 `$$...$$` 是独立公式；行内的 `$$` 不结对。
    #[test]
    fn whole_line_display_math_in_aligned_lines_and_quotes() {
        let blocks = parse("<!-- [居中] -->\n$$\\sum_a^b$$\n见 $$x$$ 所示\n\n> $$\\sum_a^b$$\n");
        assert!(matches!(
            &blocks[0],
            Block::Aligned { content, .. }
                if content == &[Inline::DisplayMath("\\sum_a^b".into())]
        ));
        assert!(matches!(
            &blocks[1],
            Block::Aligned { content, .. }
                if !content.iter().any(|ip| matches!(ip, Inline::DisplayMath(_)))
        ));
        let quote = blocks
            .iter()
            .find_map(|block| match block {
                Block::Quote { items, .. } => Some(items),
                _ => None,
            })
            .expect("引用块");
        assert_eq!(
            quote,
            &[QuoteItem::Paragraph(vec![Inline::DisplayMath(
                "\\sum_a^b".into()
            )])],
            "{blocks:?}"
        );
    }

    #[test]
    fn parses_single_line_display_math() {
        let blocks = parse("$$E=mc^2$$\n");
        assert!(matches!(&blocks[0], Block::Math(c) if c == "E=mc^2"));
    }

    #[test]
    fn math_block_preserves_ascii_quotes() {
        // 公式源码里的 ASCII 引号不做正规化
        let blocks = parse("$$\nf(x) = \"x\"\n$$\n");
        let math = blocks
            .iter()
            .find_map(|b| match b {
                Block::Math(c) => Some(c.as_str()),
                _ => None,
            })
            .expect("math block");
        assert_eq!(math, "f(x) = \"x\"");
    }

    #[test]
    fn inline_math_inside_paragraph() {
        let blocks = parse("质能方程 $E=mc^2$ 揭示了……\n");
        let para = blocks
            .iter()
            .find(|b| matches!(b, Block::Paragraph(_)))
            .expect("paragraph");
        let inlines = match para {
            Block::Paragraph(v) => v,
            _ => unreachable!(),
        };
        assert!(matches!(&inlines[1], Inline::Math(t) if t == "E=mc^2"));
    }

    #[test]
    fn empty_math_delimiters_fall_back_to_paragraph() {
        // `$$$$` 没有公式内容，退化为普通段落
        let blocks = parse("$$$$\n");
        assert!(matches!(&blocks[0], Block::Paragraph(_)));
    }

    #[test]
    fn heading_label_attr_becomes_label_block() {
        let blocks = parse("## 第一章 概述 {#chap:overview}\n");
        assert!(matches!(&blocks[0], Block::Label(id) if id == "chap:overview"));
        assert!(matches!(&blocks[1], Block::Heading { level: 2, text, .. } if text == "概述"));
    }

    #[test]
    fn heading_without_label_attr_has_no_label_block() {
        let blocks = parse("## 概述\n");
        assert!(!blocks.iter().any(|b| matches!(b, Block::Label(_))));
        assert!(matches!(&blocks[0], Block::Heading { text, .. } if text == "概述"));
    }

    #[test]
    fn table_caption_label_attr_becomes_label_block() {
        let md = "表：产品清单 {#tbl:products}\n\n| 列A | 列B |\n|---|---|\n| 1 | 2 |\n";
        let blocks = parse(md);
        let label_pos = blocks
            .iter()
            .position(|b| matches!(b, Block::Label(id) if id == "tbl:products"))
            .expect("label block");
        let table_pos = blocks
            .iter()
            .position(|b| matches!(b, Block::Table { .. }))
            .expect("table");
        assert!(label_pos < table_pos);
        let caption = blocks.iter().find_map(|b| match b {
            Block::Table { caption, .. } => caption.as_deref(),
            _ => None,
        });
        assert_eq!(caption, Some("产品清单"));
    }
}

#[cfg(test)]
mod atx_start_rule_tests {
    use super::*;

    #[test]
    fn non_atx_hash_lines_stay_paragraphs_without_losing_hashes() {
        let blocks = parse("##标题\n\n##\u{3000}全角\n\n##\n\n####### 七级\n\n###### 六级\n");
        let headings: Vec<(&u8, &str)> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Heading { level, text, .. } => Some((level, text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(headings, vec![(&6, "六级")]);
        let paras: Vec<String> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Paragraph(inlines) => Some(inline::flatten(inlines)),
                _ => None,
            })
            .collect();
        assert_eq!(
            paras,
            vec![
                "##标题".to_string(),
                "##\u{3000}全角".to_string(),
                "##".to_string(),
                "####### 七级".to_string(),
            ]
        );
    }
}
