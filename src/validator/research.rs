//! 研究报告相关的审校提示（锚点、文献引用、报告题名、行内标记与区段结构）。

use super::*;

/// 研究报告里重复定义的锚点，每处多出来的定义一条提示，带着 `{#id}` 的位置，
/// 审校抽屉里点一下就跳过去。
///
/// 第一处定义留着不报：它是被引用的那个，要改的是后面几处。mdx 的交叉引用检查
/// 把重复定义当错误，导出 PDF 会整个中止（`check_or_bail`），所以这条不是
/// 「以先到的为准」的提醒，是必须改的问题。报告题名上的锚点不算：题名交给 mdx
/// 之前就被拿掉了，它和正文里同名的锚点并不冲突（它本身另有一条提示）。
pub fn research_anchor_notes(input: &DraftInput, markdown: &str) -> Vec<ReviewNote> {
    if !input.kind.is_research() {
        return Vec::new();
    }
    // 报告题名那一行在全文里的位置（`research_report_titles` 返回的是原文切片，
    // 位置另由 `research_report_title_span` 给出，不用切片首地址相减）。
    let title = export::research_report_title_span(markdown);
    let line_of = |offset: usize| markdown[..offset].matches('\n').count() + 1;
    let mut first_seen: Vec<(&str, usize)> = Vec::new();
    let mut notes = Vec::new();
    for (id, span) in export::crossref::label_definitions(markdown) {
        if title
            .as_ref()
            .is_some_and(|title| title.contains(&span.start))
        {
            continue;
        }
        let line = line_of(span.start);
        match first_seen.iter().find(|(known, _)| *known == id) {
            Some((_, first)) => notes.push(ReviewNote::located(
                format!(
                    "第 {line} 行的锚点 {{#{id}}} 与第 {first} 行重复：导出 PDF 会因此中止。\
                     删掉这一处，再用「研报 › 锚点」重挂一个不重复的"
                ),
                span,
            )),
            None => first_seen.push((id, line)),
        }
    }
    notes
}

/// 研究报告里写在句中、句末标点后面的上标文献引用，每处一条，带着“标点 + 引用”的
/// 位置，审校抽屉里点一下就跳过去。
///
/// `[@key]` 印成上标，紧贴前一个字：写在“。”“，”后面，序号就悬在标点右上方。
/// 惯例是放在标点前（“……研究表明[1]。”）。只提示不改：引号、括号后面的引用
/// 有时就是要标在整段引文之后，这几个不算；叙述式 `@key` 与正文平排，也不算。
pub fn research_citation_notes(input: &DraftInput, markdown: &str) -> Vec<ReviewNote> {
    const PUNCTUATION: [char; 7] = ['。', '，', '、', '；', '：', '！', '？'];
    if !input.kind.is_research() || !markdown.contains("[@") {
        return Vec::new();
    }
    export::crossref::citation_marks(markdown, &|_| false)
        .into_iter()
        .filter_map(|mark| {
            let punctuation = markdown[..mark.range.start].chars().next_back()?;
            if !PUNCTUATION.contains(&punctuation) {
                return None;
            }
            let source = &markdown[mark.range.clone()];
            let start = mark.range.start - punctuation.len_utf8();
            Some(ReviewNote::located(
                format!(
                    "上标文献引用 {source} 写在“{punctuation}”后面，序号会悬在标点右上方；\
                     按惯例放在标点前，写成“…{source}{punctuation}”"
                ),
                start..mark.range.end,
            ))
        })
        .collect()
}

/// 报告题名（正文区段的 `#`）的三条检查。
///
/// 题名印在封面上，正文纸上不排第二遍——所以它既不编号，也没有 `\ref` 引得到
/// 的号：锚点挂上去，PDF 里是 undefined，预览里是 `??`。题名的正主是文档要素
/// 的「文件名称」（导出时写进 frontmatter，封面按它印），正文里那个只是没填
/// 文件名称时的兜底，两处对不上就得说一声。
///
/// 只数正文区：附录里的 `#` 是合法的附录章标题，摘要、版本变更记录、参考文献
/// 区段里的标题另有归属，都不算。
pub(super) fn research_title_warnings(input: &DraftInput, text: &str, warnings: &mut IssueList) {
    let titles = export::research_report_titles(text);
    if titles.len() >= 2 {
        warnings.must("研究报告正文里报告题名（#）整篇只应有一个");
    }
    let Some(first) = titles.first() else {
        return;
    };
    let (title, anchor) = export::crossref::split_label(first);
    if let Some(id) = anchor {
        warnings.must(format!(
            "报告题名不编号，锚点 {{#{id}}} 挂在它上面引不出编号，请改挂到章、表或图上"
        ));
    }
    let hint = input.title_hint.trim();
    let title = title.trim();
    if !hint.is_empty() && !title.is_empty() && title != hint {
        warnings.must(format!(
            "正文的报告题名“{title}”与文档要素的文件名称“{hint}”不一致，封面按文件名称印"
        ));
    }
}

/// 研究报告行内标记的核对：悬空交叉引用在 PDF 里会印成 `??`，缺键的文献引用
/// 印出来是 `[?]`——都提前在这里说出来。重复锚点见 [`research_anchor_notes`]。
pub(super) fn research_mark_warnings(input: &DraftInput, text: &str, warnings: &mut IssueList) {
    // 挂在报告题名、不编号标题上的锚点不生效（见 [`research_title_warnings`]、
    // [`research_unnumbered_warnings`]），不能算数：引到它的 `{@id}` 照样要报
    // 悬空，否则预览印 `??`、校验却说没事。
    let on_title: Vec<&str> = export::research_report_titles(text)
        .into_iter()
        .chain(export::research_unnumbered_headings(text).headings)
        .filter_map(|line| export::crossref::split_label(line).1)
        .collect();
    // 交叉引用要对照的锚点清单（带定义次数）。重复定义另由
    // [`research_anchor_notes`] 逐处报、带位置，这里不重复说。
    let mut labels: Vec<(&str, usize)> = Vec::new();
    for line in text.lines() {
        let Some(id) = export::crossref::split_label(line).1 else {
            continue;
        };
        match labels.iter_mut().find(|(known, _)| *known == id) {
            Some((_, count)) => *count += 1,
            None => labels.push((id, 1)),
        }
    }
    for id in export::crossref::crossref_ids(text) {
        let defined = labels
            .iter()
            .find(|(known, _)| *known == id)
            .map_or(0, |(_, count)| *count);
        let dead = on_title.iter().filter(|known| **known == id).count();
        if defined == dead {
            warnings.must(format!("交叉引用 {{@{id}}} 没有对应的锚点 {{#{id}}}"));
        }
    }
    let bib = input.research.bibliography_content.trim();
    if bib.is_empty() {
        return;
    }
    let library = export::bibliography::library(bib);
    // hayagriva 整份拒收有错的 .bib，PDF 就导不出来；行号随提示给出。
    if let Some(problem) = &library.problem {
        warnings.must(format!(
            "参考文献 BibTeX 第 {} 行有错：{}，导出 PDF 会中止",
            problem.line, problem.message
        ));
    }
    let mut reported: Vec<&str> = Vec::new();
    for key in export::crossref::citation_keys(text, &|key| library.contains(key)) {
        if library.contains(key) || reported.contains(&key) {
            continue;
        }
        reported.push(key);
        warnings.must(format!("文献引用 [@{key}] 不在已导入的参考文献里"));
    }
}

/// 不编号标记的三条检查：标记要紧贴一个标题，不能挂在报告题名上，管到的
/// 标题不占编号、锚点挂上去引不出号。
pub(super) fn research_unnumbered_warnings(text: &str, warnings: &mut IssueList) {
    let scan = export::research_unnumbered_headings(text);
    if scan.dangling > 0 {
        warnings.must("不编号标记“<!-- [不编号] -->”后面应紧跟一个标题，否则不生效");
    }
    if scan.on_title {
        warnings.must("不编号标记不能写在报告题名（#）前：题名印在封面上，标记会落到下一个标题上");
    }
    for heading in scan.headings {
        if let Some(id) = export::crossref::split_label(heading).1 {
            warnings.must(format!(
                "不编号的标题不占编号，锚点 {{#{id}}} 挂在它上面引不出编号"
            ));
        }
    }
}

/// 研究报告的区段结构：附件标识与附录一一对应，不编号的区段要自带标题。
///
/// 附件的写法与公文统一——每加一份附件就写一个附件标识。mdx 那边两种写法都编
/// 得出来（一个标识后面跟几个章标题，就是几份附录），但两种混着写，附录的字母
/// 编号从哪儿断开就只有编译完才看得出来。
///
/// 摘要之外的不编号区段（版本变更记录、参考文献），标题由区段里的首个标题充
/// 当：没有标题，编译出来的 PDF 里这一节就是无题的。
pub(super) fn research_section_warnings(text: &str, warnings: &mut IssueList) {
    use export::ResearchSection as Section;

    // 每个区段，以及区段里数出来的章标题条数。
    let mut spans = vec![(Section::Body, 0usize)];
    // 附录段里写过 `#` 就整体下移一级，`##` 不再是章——与 mdx 的判定一致。
    let mut saw_h1 = false;
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    for line in text.lines() {
        if fence.feed(line) {
            continue;
        }
        if let Some(next) = export::parse_research_marker(line) {
            spans.push((next, 0));
            saw_h1 = false;
            continue;
        }
        let Some((level, _)) = crate::markdown_syntax::parse_heading(line) else {
            continue;
        };
        let level = usize::from(level);
        let Some((section, chapters)) = spans.last_mut() else {
            continue;
        };
        match section {
            Section::Appendix | Section::Attachment => {
                saw_h1 |= level == 1;
                if level == 1 || (level == 2 && !saw_h1) {
                    *chapters += 1;
                }
            }
            // 摘要的标题由 `\begin{abstract}` 自己排，一个不写也不缺题。
            Section::Abstract => {}
            // 部分段数的是部分（`#`），章照正文段的规矩走，不必另查。
            Section::Part => *chapters += usize::from(level == 1),
            _ if level <= 2 => *chapters += 1,
            _ => {}
        }
    }

    let appendices = spans
        .iter()
        .filter(|(section, _)| *section == Section::Appendix);
    if appendices.clone().any(|(_, chapters)| *chapters > 1) {
        warnings.must("一个附件标识下有多份附录；与公文一致，每份附录前各写一个“<!-- [附录] -->”");
    }
    if appendices.clone().any(|(_, chapters)| *chapters == 0) {
        warnings.must("附件标识之后应写“## 附录标题”");
    }
    if spans
        .iter()
        .any(|(section, parts)| *section == Section::Part && *parts == 0)
    {
        warnings.must("部分标识“<!-- [部分] -->”之后应写“# 部分标题”，每个 # 开一个部分");
    }
    for (section, _) in spans.iter().filter(|(section, chapters)| {
        matches!(section, Section::ChangeLog | Section::References) && *chapters == 0
    }) {
        let label = section.label();
        warnings.must(format!(
            "“{label}”区段应以“## {label}”开头，否则编译出的 PDF 里这一节没有标题"
        ));
    }
}
