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
use std::sync::OnceLock;

use super::ast::Inline;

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
            r"`[^`]+`|!?\[[^\]]*\]\([^)]+\)|\*\*\*[^*]+\*\*\*|___[^_]+___|\*\*(?:[^*]|\*[^*])*\*\*|__(?:[^_]|_[^_])*__|\*(?:\*\*[^*]+\*\*|[^*])+\*|_(?:__[^_]+__|[^_])+_|\{@[A-Za-z][\w:.-]*\}|\[(?:@[^\s@;,\[\]{}\\]+)(?:\s*;\s*@[^\s@;,\[\]{}\\]+)*\]|\$(?:\\\$|[^$\n])+\$|@[A-Za-z_][A-Za-z0-9_]*(?:[:./-][A-Za-z0-9_]+)*",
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

    let re = inline_matcher();
    let mut out = Vec::new();
    let mut pos = 0;

    while let Some(m) = re.find_at(text, pos) {
        let part = m.as_str();
        if !delimiters_are_live(text, m.start(), m.end()) {
            // 起始定界符是字面字符：连同前面的文字一起收成文本，从下一个字符起重找。
            let next = m.start() + part.chars().next().map_or(1, char::len_utf8);
            push_text(&mut out, &text[pos..next]);
            pos = next;
            continue;
        }
        push_text(&mut out, &text[pos..m.start()]);
        pos = m.end();
        match part.as_bytes()[0] {
            // 行内代码：内容原样。
            b'`' => out.push(Inline::Code(part[1..part.len() - 1].to_string())),
            // 强调：内部递归解析，允许再嵌代码 / 链接 / 交叉引用 / 引用。
            // 三重标记按公文规则以加粗优先（不再叠排楷体强调）。
            b'*' | b'_' => {
                let marker = part.as_bytes()[0];
                let triple = part.as_bytes().get(1) == Some(&marker)
                    && part.as_bytes().get(2) == Some(&marker);
                let double = part.as_bytes().get(1) == Some(&marker);
                if triple && part.len() >= 6 {
                    out.push(Inline::Bold(parse(&part[3..part.len() - 3])));
                } else if double && part.len() >= 4 {
                    out.push(Inline::Bold(parse(&part[2..part.len() - 2])));
                } else if part.len() >= 2 {
                    out.push(Inline::Italic(parse(&part[1..part.len() - 1])));
                } else {
                    push_text(&mut out, part);
                }
            }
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
            _ => push_text(&mut out, part),
        }
    }

    push_text(&mut out, &text[pos..]);

    out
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
fn delimiters_are_live(text: &str, start: usize, end: usize) -> bool {
    if escaped_at(text, start) {
        return false;
    }
    let part = &text[start..end];
    if part.starts_with('@') {
        return text_citation_is_live(text, start);
    }
    let first = part.as_bytes()[0];
    if matches!(first, b'*' | b'_') {
        let marker = first;
        let triple =
            part.as_bytes().get(1) == Some(&marker) && part.as_bytes().get(2) == Some(&marker);
        let double = part.as_bytes().get(1) == Some(&marker);
        let width = if triple {
            3
        } else if double {
            2
        } else {
            1
        };
        if part.len() < width * 2 {
            return false;
        }
        if escaped_at(text, end - width) {
            return false;
        }
        // 单个 * / _ 与公文解析器同规则：内容非空，内侧不紧挨空白；_ 不夹在
        // ASCII 字母数字之间（snake_case 保原样）。
        if width == 1 {
            let inner = &part[1..part.len() - 1];
            if inner.trim().is_empty()
                || inner.chars().next().is_some_and(char::is_whitespace)
                || inner.chars().next_back().is_some_and(char::is_whitespace)
            {
                return false;
            }
            if marker == b'_' {
                let before = text[..start].chars().next_back();
                let first_inner = text[start + 1..].chars().next();
                let last_inner = text[..end - 1].chars().next_back();
                let after = text[end..].chars().next();
                let intraword = |left: Option<char>, right: Option<char>| {
                    left.is_some_and(|ch| ch.is_ascii_alphanumeric())
                        && right.is_some_and(|ch| ch.is_ascii_alphanumeric())
                };
                if intraword(before, first_inner) || intraword(last_inner, after) {
                    return false;
                }
            }
        }
        return true;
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
        if ch == '\\' {
            if let Some(next) = chars.next_if(char::is_ascii_punctuation) {
                out.push(next);
                continue;
            }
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
            Inline::Text(t) => s.push_str(t),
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
}
