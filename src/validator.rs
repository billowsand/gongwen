use crate::export::{self, MarkdownBlock, MarkdownSection};
use crate::models::{
    DraftInput, JointIssuanceMode, ListPolicy, ReviewNote, SecurityLevel, SecurityRules,
    TemplateKind, VocabularyCategory, VocabularyEntry, split_units,
};
use crate::platform::check::{Check, CheckLevel as PlatformCheckLevel};
use crate::time_util::{Datelike, NaiveDate, Weekday};
use regex::Regex;

/// 排版层面的粗估提示（段末挂单字），与 `validate` 分开。
///
/// 它只在**没有实测结果**时使用：编译过一次之后，`orphan_probe` 会给出同一批
/// 段落的精确行数与末行字数，两者一起显示只会互相打架。调用方（`revalidate`）
/// 负责二选一。带上段落的字节范围，审校面板据此做成可点击定位。
pub fn estimate_layout_notes(markdown: &str) -> Vec<ReviewNote> {
    crate::last_char_orphan::find_orphans(markdown)
        .iter()
        .map(|orphan| {
            let message = crate::last_char_orphan::format_warning(orphan);
            match export::block_span_for_line(markdown, orphan.start_line) {
                Some(span) => ReviewNote::located(message, span),
                None => ReviewNote::from(message),
            }
        })
        .collect()
}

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

/// 正文为空的提示语。导出闸门要按它认人，所以拎成常量，别让两处文案各写各的。
const EMPTY_BODY: &str = "模型未返回正文";

/// 报告题名（正文区段的 `#`）的三条检查。
///
/// 题名印在封面上，正文纸上不排第二遍——所以它既不编号，也没有 `\ref` 引得到
/// 的号：锚点挂上去，PDF 里是 undefined，预览里是 `??`。题名的正主是文档要素
/// 的「文件名称」（导出时写进 frontmatter，封面按它印），正文里那个只是没填
/// 文件名称时的兜底，两处对不上就得说一声。
///
/// 只数正文区：附录里的 `#` 是合法的附录章标题，摘要、版本变更记录、参考文献
/// 区段里的标题另有归属，都不算。
fn research_title_warnings(input: &DraftInput, text: &str, warnings: &mut IssueList) {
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
fn research_mark_warnings(input: &DraftInput, text: &str, warnings: &mut IssueList) {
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
fn research_unnumbered_warnings(text: &str, warnings: &mut IssueList) {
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
fn research_section_warnings(text: &str, warnings: &mut IssueList) {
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
            Section::Appendix => {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IssueLevel {
    MustFix,
    Advisory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidationIssue {
    pub(crate) level: IssueLevel,
    pub(crate) message: String,
}

impl From<ValidationIssue> for Check {
    fn from(issue: ValidationIssue) -> Self {
        Self {
            rule: "validator",
            level: match issue.level {
                IssueLevel::MustFix => PlatformCheckLevel::MustFix,
                IssueLevel::Advisory => PlatformCheckLevel::Hint,
            },
            message: issue.message,
            code: None,
            span: None,
            line: None,
            fix: None,
        }
    }
}

#[derive(Default)]
struct IssueList(Vec<ValidationIssue>);

impl IssueList {
    fn must(&mut self, msg: impl Into<String>) {
        self.0.push(ValidationIssue {
            level: IssueLevel::MustFix,
            message: msg.into(),
        });
    }

    fn advise(&mut self, msg: impl Into<String>) {
        self.0.push(ValidationIssue {
            level: IssueLevel::Advisory,
            message: msg.into(),
        });
    }

    /// 空正文提前返回沿用原 `validate` 不排序不去重的顺序。
    fn into_unsorted_vec(self) -> Vec<ValidationIssue> {
        self.0
    }

    fn finish(mut self) -> Vec<ValidationIssue> {
        // 同一 message 若同时出现软硬两级，保留 MustFix。
        self.0.sort_by(|a, b| {
            a.message
                .cmp(&b.message)
                .then((a.level != IssueLevel::MustFix).cmp(&(b.level != IssueLevel::MustFix)))
        });
        self.0.dedup_by(|a, b| a.message == b.message);
        self.0
    }
}

pub fn validate(
    input: &DraftInput,
    markdown: &str,
    vocabulary: &[VocabularyEntry],
    rules: &SecurityRules,
) -> Vec<String> {
    validate_issues(input, markdown, vocabulary, rules)
        .into_iter()
        .map(|issue| issue.message)
        .collect()
}

pub(crate) fn validate_issues(
    input: &DraftInput,
    markdown: &str,
    vocabulary: &[VocabularyEntry],
    rules: &SecurityRules,
) -> Vec<ValidationIssue> {
    let mut warnings = IssueList::default();
    let text = markdown.trim();

    if let Some(notice) = crate::units::identity::snapshot_notice(input, vocabulary) {
        warnings.must(notice);
    }
    validate_metadata(input, vocabulary, rules, &mut warnings);

    if text.is_empty() {
        warnings.must(EMPTY_BODY);
        return warnings.into_unsorted_vec();
    }
    let blocks = export::parse_markdown(text);
    let mut section = MarkdownSection::Body;
    let mut body_h1_count = 0usize;
    let mut attachment_count = 0usize;
    let mut attachment_needs_title = false;
    let mut attachment_has_content = false;
    let mut attachment_missing_title = false;
    let mut empty_attachment = false;
    for block in &blocks {
        match block {
            MarkdownBlock::Marker(MarkdownSection::Attachment) => {
                if attachment_count > 0 {
                    attachment_missing_title |= attachment_needs_title;
                    empty_attachment |= !attachment_has_content;
                }
                section = MarkdownSection::Attachment;
                attachment_count += 1;
                attachment_needs_title = true;
                attachment_has_content = false;
            }
            MarkdownBlock::Marker(MarkdownSection::Body) => {
                if section == MarkdownSection::Attachment {
                    attachment_missing_title |= attachment_needs_title;
                    empty_attachment |= !attachment_has_content;
                }
                section = MarkdownSection::Body;
                attachment_needs_title = false;
            }
            MarkdownBlock::Title(_) if section == MarkdownSection::Body => body_h1_count += 1,
            MarkdownBlock::Title(_) if attachment_needs_title => {
                attachment_needs_title = false;
                attachment_has_content = true;
            }
            MarkdownBlock::Html(_) => {}
            _ if section == MarkdownSection::Attachment => attachment_has_content = true,
            _ => {}
        }
    }
    if section == MarkdownSection::Attachment {
        attachment_missing_title |= attachment_needs_title;
        empty_attachment |= !attachment_has_content;
    }
    if input.kind.is_research() {
        research_title_warnings(input, text, &mut warnings);
        let mut chapter_fence = crate::markdown_syntax::FenceTracker::new();
        let has_chapter_heading = text.lines().any(|line| {
            !chapter_fence.feed(line)
                && crate::markdown_syntax::parse_heading(line).is_some_and(|(level, _)| level == 2)
        });
        if !has_chapter_heading {
            warnings.must("研究报告正文缺少“## 章标题”");
        }
        if text.starts_with("---") {
            warnings.must("研究报告 frontmatter 应填写到左侧“文档要素”，不要放在正文中");
        }
        if text.contains("[@") && input.research.bibliography_content.trim().is_empty() {
            warnings.must("正文包含 BibTeX 引用，但尚未导入 .bib 参考文献文件");
        }
        research_mark_warnings(input, text, &mut warnings);
        research_section_warnings(text, &mut warnings);
        research_unnumbered_warnings(text, &mut warnings);
    } else {
        // 会议纪要用表单「纪要标志」作红头标题，正文可无 `# `（官方模板与 Python 一致）。
        if body_h1_count == 0 && input.kind != TemplateKind::MeetingMinutes {
            warnings.must("缺少一级标题，请在导出前补充“# 标题”");
        }
        if body_h1_count > 1 {
            warnings.must(
                "正文区检测到多个一级标题；正式标题只保留一个，附件前请加入“<!-- [附件] -->”",
            );
        }
        if empty_attachment {
            warnings.must("检测到没有内容的附件标记");
        }
        if attachment_missing_title {
            warnings.must("每个附件标记之后应使用“# 附件正式标题”");
        }
    }
    subtitle_marker_warnings(input, text, &mut warnings);
    if text.contains("【待核实") {
        warnings.must("正文含“待核实”字段，签发前必须补齐");
    }

    for entry in vocabulary {
        for alias in &entry.aliases {
            if !alias.trim().is_empty() && text.contains(alias) && alias != &entry.canonical {
                warnings.must(format!(
                    "发现非规范名称“{}”，建议替换为“{}”",
                    alias, entry.canonical
                ));
            }
        }
    }

    // 只查「某办函[2026]012号」这种文号写法；裸的年份列表或研究引用不算。
    static SQUARE_YEAR: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"[\p{Han}]{0,8}\[[12]\d{3}\]\s*\d+\s*号").expect("valid regex")
    });
    let square_year = &*SQUARE_YEAR;
    if let Some(found) = square_year.find(text) {
        warnings.advise(format!(
            "疑似使用方括号文号年份“{}”，应核对并改为六角括号〔〕",
            found.as_str()
        ));
    }

    // 相对日期只查本稿自己写的日程与期限。电话记录是照录原话，研究材料里的
    // 「今天」是引用语境，都不改（见审核报告 P2）。
    let own_body = crate::proofread_rules::body_text(text);
    if !matches!(
        input.kind,
        TemplateKind::PhoneRecord | TemplateKind::ResearchReport
    ) {
        static RELATIVE_DATE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
            Regex::new(r"今天|明天|后天|大后天|(?:本周|下周)[一二三四五六日天]")
                .expect("valid regex")
        });
        let relative_date = &*RELATIVE_DATE;
        if let Some(found) = relative_date.find(&own_body) {
            warnings.advise(format!(
                "正文含相对日期“{}”，请核对材料的基准日期；日程或期限宜明确为具体日期，不宜直接按导出当天换算",
                found.as_str()
            ));
        }
    }

    validate_date_weekdays(text, &mut warnings);

    static MIXED_TIME: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"(?:上午|下午|晚上)\s*(?:1[3-9]|2[0-3])(?:(?::|：)\d{2}|时)")
            .expect("valid regex")
    });
    let mixed_time = &*MIXED_TIME;
    if let Some(found) = mixed_time.find(text) {
        warnings.advise(format!(
            "时间“{}”混用了时段词和24小时制，建议直接写24小时制时间",
            found.as_str()
        ));
    }

    match input.kind {
        TemplateKind::OfficialLetter => {
            if input.profile.recipient.trim().is_empty() {
                warnings.must("公函缺少主送单位");
            }
            let issuing_value = if input.profile.joint_issuance_mode == JointIssuanceMode::Mode1 {
                &input.profile.joint_issuing_units
            } else {
                &input.profile.issuing_unit
            };
            if issuing_value.trim().is_empty() {
                warnings.must("公函缺少发文单位");
            }
            if input.profile.joint_issuance_mode == JointIssuanceMode::Mode1 {
                let issuing_units = split_units(&input.profile.joint_issuing_units);
                if issuing_units.len() < 2 {
                    warnings.must("联合发文模式1至少需要选择两个发文单位");
                }
                if !issuing_units
                    .iter()
                    .any(|unit| unit == input.profile.main_issuing_unit.trim())
                {
                    warnings.must("联合发文模式1必须从发文单位中明确一个主发文单位");
                }
            }
        }
        TemplateKind::PhoneNotice => {
            if input.profile.recipient.trim().is_empty() {
                warnings.must("电话通知缺少主送单位");
            }
            if input.profile.issuing_unit.trim().is_empty() {
                warnings.must("电话通知缺少发文单位");
            }
        }
        TemplateKind::PhoneRecord => {
            for (value, label) in [
                (&input.phone_record.institution, "本单位名称"),
                (&input.phone_record.caller_unit, "来电单位"),
                (&input.phone_record.caller_person, "谈话人"),
                (&input.phone_record.call_time, "通话时间"),
            ] {
                if value.trim().is_empty() {
                    warnings.must(format!("电话记录单缺少{label}"));
                }
            }
        }
        TemplateKind::PlainDocument => {}
        TemplateKind::MeetingAgenda => {
            validate_meeting_agenda_format(text, &mut warnings);
            if input.meeting_time.trim().is_empty() {
                warnings.advise("会议时间未单独填写：请确认生成结果确已从素材中正确提取");
            }
            if input.profile.meeting_location.trim().is_empty() {
                warnings.advise("会议地点未单独填写：请确认生成结果确已从素材中正确提取");
            }
            if input.attendees.trim().is_empty() {
                warnings.advise("参加人员未单独填写：请确认生成结果确已从素材中正确归纳");
            }
        }
        TemplateKind::MeetingMinutes => {
            if input.profile.issuing_unit.trim().is_empty() {
                warnings.must("会议纪要缺少发文单位");
            }
            if input.attendees.trim().is_empty() {
                warnings.must("会议纪要缺少出席人员");
            }
            if input.minutes_printing_unit().is_empty() {
                warnings.must("会议纪要缺少印发机关");
            }
            if input.date.trim().is_empty() {
                warnings.must("会议纪要缺少印发日期");
            }
            if input.kind.spec().list_policy == ListPolicy::ForbiddenInBody
                && body_has_markdown_list(text)
            {
                warnings.advise("会议纪要正文不宜使用 Markdown 列表（含项目符号与编号列表），应改为“一是、二是……”");
            }
        }
        TemplateKind::WhitePaper => {
            if input.profile.reporting_leaders.trim().is_empty() {
                warnings.must("白头件缺少呈报领导");
            }
            if input.profile.signing_unit.trim().is_empty() {
                warnings.must("白头件缺少落款单位");
            }
            // 呈批件可能是请示，也可能是报告。只有标题自称「请示」才要求请示
            // 结语；自称报告或文种不明时不强加（见审核报告 P1）。
            let kind = declared_kind(text);
            if !has_request_closing(&own_body) {
                if kind == Some("请示") {
                    warnings.must("白头件（请示）缺少请求性结语，请核对是否需要“妥否，请批示”“妥否，请指示”等结语");
                } else if kind.is_none() {
                    warnings.advise(
                        "请确认白头件的行文方向：向上请示的结语为“妥否，请指示。”（报告不必加）",
                    );
                }
            }
            if input.kind.spec().list_policy == ListPolicy::ForbiddenInBody
                && body_has_markdown_list(text)
            {
                warnings.advise("白头件正文不宜使用 Markdown 列表（含项目符号与编号列表），应改为“一是、二是……”");
            }
        }
        TemplateKind::RedHeadApproval => {
            if input.profile.issuing_unit.trim().is_empty() {
                warnings.must("红头呈批件缺少发文单位");
            }
            if input.profile.reporting_leaders.trim().is_empty() {
                warnings.must("红头呈批件缺少呈报领导");
            }
            if input.profile.signing_unit.trim().is_empty() {
                warnings.must("红头呈批件缺少落款单位");
            }
            let responsible = crate::models::joint_responsible_entries(&input.profile);
            if responsible.is_empty() {
                warnings.must("红头呈批件至少需要一条承办单位、联系人和电话");
            }
            if responsible.len() > crate::models::RED_APPROVAL_MAX_RESPONSIBLE {
                warnings.must(format!(
                    "红头呈批件承办信息最多 {} 条，当前 {} 条，首页承办区会挤占批示框和正文",
                    crate::models::RED_APPROVAL_MAX_RESPONSIBLE,
                    responsible.len()
                ));
            }
            let kind = declared_kind(text);
            if !has_request_closing(&own_body) {
                if kind == Some("请示") {
                    warnings.must("红头呈批件（请示）缺少请求性结语，请核对是否需要“妥否，请批示”“妥否，请指示”等结语");
                } else if kind.is_none() {
                    warnings.advise("请确认红头呈批件的行文方向：向上请示的结语为“妥否，请指示。”（报告不必加）");
                }
            }
            if input.kind.spec().list_policy == ListPolicy::ForbiddenInBody
                && body_has_markdown_list(text)
            {
                warnings.advise("红头呈批件正文不宜使用 Markdown 列表（含项目符号与编号列表），应改为“一是、二是……”");
            }
        }
        TemplateKind::ResearchReport => {}
    }

    warnings.finish()
}

/// 签发前必须处理的问题：事实缺失、元数据不完整、结构错误和日期冲突。
///
/// **它不是导出闸门。** 这些问题决定的是这份稿子能不能签发，不决定 PDF 能不能
/// 排出来——缺主送单位的稿子照样编译得出一份完整的 PDF，而用户往往正是要拿这份
/// PDF 去看版式、去请人过目。挡着不让编译，等于用「稿子还没定稿」这件人人都知道
/// 的事，去换掉一个真正有用的功能。所以这里只报数、只进审校抽屉，导出照做；
pub fn mustfix_issues(
    input: &DraftInput,
    markdown: &str,
    vocabulary: &[VocabularyEntry],
    rules: &SecurityRules,
) -> Vec<String> {
    let mut issues: Vec<String> = validate_issues(input, markdown, vocabulary, rules)
        .into_iter()
        .filter(|issue| issue.level == IssueLevel::MustFix)
        .map(|issue| issue.message)
        .collect();
    issues.extend(
        research_anchor_notes(input, markdown)
            .into_iter()
            .map(|note| note.message),
    );
    issues
}

/// 正文区段是否出现 Markdown 列表项（`- `、`* ` 或 `1. `）。附件区段允许列表；
/// 代码围栏与表格行不算列表，遇到 `<!-- [正文] -->` 切回正文区段。
fn body_has_markdown_list(text: &str) -> bool {
    let mut in_body = true;
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    for line in text.lines() {
        if fence.feed(line) {
            continue;
        }
        if let Some(section) = export::parse_section_marker(line) {
            in_body = section == MarkdownSection::Body;
            continue;
        }
        if !in_body || export::is_table_row(line) {
            continue;
        }
        if export::parse_list_item(line.trim_start()).is_some() {
            return true;
        }
    }
    false
}

/// 正文标题末尾自称的法定文种。呈批模板只是版式，不能替代实际文种；用它区分
/// 「向上请示」与「报告」，避免拿模板硬推（见 docs/proofread-rule-audit.md）。
fn declared_kind(text: &str) -> Option<&'static str> {
    crate::proofread_rules::declared_kind(text)
}

fn has_request_closing(body: &str) -> bool {
    crate::proofread_rules::request_closing()
        .find_iter(body)
        .any(|hit| crate::proofread_rules::closing_is_ours(body, hit.start(), hit.end()))
}

/// 校验表单元数据本身：密级与保密期限的约束、联系人与电话的绑定关系、
/// 以及各单位名称是否取自标准词库。这部分与模型输出无关，填表阶段就能查。
fn validate_metadata(
    input: &DraftInput,
    vocabulary: &[VocabularyEntry],
    rules: &SecurityRules,
    warnings: &mut IssueList,
) {
    if input.kind.is_research() {
        let metadata = &input.research;
        for (label, value) in [
            ("文件名称", input.title_hint.as_str()),
            ("密级", metadata.security.as_str()),
            ("文件类型", metadata.file_type.as_str()),
            ("撰写单位", metadata.institution.as_str()),
            ("撰写时间", metadata.date.as_str()),
        ] {
            if value.trim().is_empty() {
                warnings.must(format!("研究报告缺少{label}"));
            }
        }
        if !metadata.bibliography_name.trim().is_empty()
            && metadata.bibliography_content.trim().is_empty()
        {
            warnings.must("研究报告参考文献文件为空，请重新导入 BibTeX");
        }
        return;
    }
    let profile = &input.profile;
    let unit_display = crate::units::UnitDisplay::new(vocabulary).for_input(input);
    if let Err(error) = unit_display.ensure_resolved(input) {
        warnings.must(error);
    }
    let vocabulary = if input.profile.vocabulary_snapshot.is_empty() {
        vocabulary
    } else {
        &input.profile.vocabulary_snapshot
    };
    let marking = profile.security_level.trim();
    let level = SecurityLevel::from_marking(marking);
    if marking.is_empty() {
        warnings.must("缺少密级：密级是所有文稿类型的必要填报项目，默认机密、保密期限20年");
    } else if level == SecurityLevel::Unmarked {
        warnings.must(format!(
            "密级“{marking}”不是规范写法，应为内部、秘密、机密或绝密"
        ));
    }
    if let Some(message) = rules.check(level, &profile.security_period) {
        warnings.must(message);
    }
    if profile.special_handling && marking.is_empty() {
        warnings
            .must("已勾选“指人专办”，但未选择密级；密级为空时指人专办不会出现在成稿中".to_string());
    }

    // 份号只有公函的版头有位置放。切换文种后旧配置可能仍带着这个开关，
    // 那样勾着却不生效，必须说出来，别让人以为印出来是编了号的。
    if profile.number_copies && !input.kind.has_copy_numbering() {
        warnings.must(format!(
            "已勾选“逐份编号”，但{}的版头没有份号位，导出仍只有一份且不编号",
            input.kind.label()
        ));
    }

    if input.kind.has_document_number() || input.kind.has_minutes_number() {
        let year = input.document_year();
        if year.len() != 4 || !year.chars().all(|ch| ch.is_ascii_digit()) {
            warnings.must("文号发文年份应填写为四位数字，例如“2026”".to_string());
        }
        let serial = profile.document_number.trim();
        if profile.letter_version == crate::models::LetterVersion::Formal
            && !serial.is_empty()
            && !serial.chars().all(|ch| ch.is_ascii_digit())
        {
            warnings.must("发文序号只能填写数字，不要包含“号”或完整函号".to_string());
        }
    }

    let single_letter = input.kind == TemplateKind::OfficialLetter
        && profile.joint_issuance_mode == JointIssuanceMode::Single;
    let responsible_entries = match input.kind {
        TemplateKind::OfficialLetter if single_letter => profile.single_responsible_rows(),
        TemplateKind::OfficialLetter => profile.letter_responsible_entries(),
        TemplateKind::RedHeadApproval => crate::models::joint_responsible_entries(profile),
        _ => Vec::new(),
    };
    let resolve_unit = |unit: &str| {
        crate::units::identity::resolve(vocabulary, VocabularyCategory::Unit, unit).is_some()
    };
    for (index, entry) in responsible_entries.iter().enumerate() {
        if !entry.has_values() {
            continue;
        }
        let unit = entry.unit.trim();
        let name = entry.name.trim();
        let phone = entry.phone.trim();
        let row = index + 1;
        if unit.is_empty() {
            warnings.must(format!("第 {row} 行承办单位未填写"));
        } else if single_letter
            && resolve_unit(unit)
            && resolve_unit(&profile.issuing_unit)
            && !unit_display.is_unit_or_descendant(unit, &profile.issuing_unit)
        {
            warnings.must(format!(
                "第 {row} 行承办单位“{}”通常应为发文单位或其下级单位，请核对",
                unit_display.full_name(unit)
            ));
        }
        let displayed_name = unit_display.person_name(name);
        if phone.is_empty() && (!name.is_empty() || !single_letter) {
            warnings.must(format!("联系人“{displayed_name}”缺少联系电话"));
        } else if name.is_empty() && !phone.is_empty() {
            warnings.must(format!(
                "第 {row} 行填写了联系电话“{phone}”但没有联系人，二者必须成对填写"
            ));
        }
        if let Some(person) =
            crate::units::identity::resolve(vocabulary, VocabularyCategory::Person, name)
        {
            let contact = crate::platform::doc::contact_of(person);
            let expected = [contact.office.as_str(), contact.mobile.as_str()]
                .into_iter()
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>();
            if !expected.is_empty() && !expected.contains(&phone) {
                warnings.must(format!(
                    "联系人“{displayed_name}”在标准词库中的电话为“{}”，与当前填写的“{phone}”不一致",
                    expected.join(" / ")
                ));
            }
            if !person.unit.trim().is_empty()
                && !unit.is_empty()
                && !unit_display
                    .responsible_people_of(unit)
                    .iter()
                    .any(|(key, _)| *key == person.key())
            {
                warnings.must(format!(
                    "联系人“{displayed_name}”属于“{}”，与第 {row} 行承办单位“{}”不一致",
                    unit_display.full_name(&person.unit),
                    unit_display.full_name(unit)
                ));
            }
        }
    }
    // 版记每条承办信息占一行；超过上限会挤出页面（PDF）或跨页拆开（Word）。
    // 红头呈批件的同类检查在它自己的分支里，这里只补公函。
    if input.kind == TemplateKind::OfficialLetter
        && responsible_entries.len() > crate::models::MAX_LETTER_RESPONSIBLE_ROWS
    {
        warnings.must(format!(
            "公函承办信息最多 {} 行，当前 {} 行，版记会超出页面或跨页拆开，请合并或删减",
            crate::models::MAX_LETTER_RESPONSIBLE_ROWS,
            responsible_entries.len()
        ));
    }
    let contact_names = responsible_entries
        .iter()
        .map(|entry| entry.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .collect::<Vec<_>>()
        .join("、");

    match input.kind {
        TemplateKind::OfficialLetter => {
            check_units(
                if profile.joint_issuance_mode == JointIssuanceMode::Mode1 {
                    &profile.joint_issuing_units
                } else {
                    &profile.issuing_unit
                },
                &[VocabularyCategory::Unit],
                "发文单位",
                vocabulary,
                warnings,
            );
            check_department_code(&profile.department_code, vocabulary, warnings, false);
            let mut bound = profile.clone();
            crate::element_fields::sync_letter_department_code(&mut bound, vocabulary);
            if !bound.department_code.is_empty()
                && profile.department_code.trim() != bound.department_code
            {
                warnings.must(format!(
                    "发函代字应与发文单位绑定为“{}”，请在文档要素中核对",
                    bound.department_code
                ));
            }
            check_units(
                &profile.recipient,
                &[VocabularyCategory::Unit],
                "主送单位",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.copies_to,
                &[VocabularyCategory::Unit],
                "抄送单位",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.letter_responsible_units().join("、"),
                &[VocabularyCategory::Unit],
                "承办单位",
                vocabulary,
                warnings,
            );
            check_units(
                &contact_names,
                &[VocabularyCategory::Person],
                "联系人",
                vocabulary,
                warnings,
            );
            if input.uses_external_unit_names() {
                let mut external_units = if profile.joint_issuance_mode == JointIssuanceMode::Mode1
                {
                    split_units(&profile.joint_issuing_units)
                } else {
                    split_units(&profile.issuing_unit)
                };
                external_units.extend(split_units(&profile.recipient));
                external_units.extend(split_units(&profile.copies_to));
                for unit in unit_display.missing_external_names(&external_units) {
                    warnings.must(format!(
                        "外部函使用的单位“{unit}”未设置外部名称，当前将以正常名称代替"
                    ));
                }
            }
            // 规格 §2.4：同一单位只能占发文、主送、抄送三者之一。
            let recipients = split_units(&profile.recipient);
            for unit in split_units(&profile.copies_to) {
                if recipients.contains(&unit) {
                    warnings.must(format!(
                        "“{}”同时出现在主送单位和抄送单位中，只能保留其一",
                        unit_display.full_name(&unit)
                    ));
                }
            }
            let issuing = if profile.joint_issuance_mode == JointIssuanceMode::Mode1 {
                split_units(&profile.joint_issuing_units)
            } else {
                split_units(&profile.issuing_unit)
            };
            for unit in &issuing {
                if recipients.contains(unit) {
                    warnings.must(format!(
                        "“{}”既是发文单位又是主送单位，不能给自己发文",
                        unit_display.full_name(unit)
                    ));
                }
                if split_units(&profile.copies_to).contains(unit) {
                    warnings.must(format!(
                        "“{}”既是发文单位又是抄送单位，只能保留其一",
                        unit_display.full_name(unit)
                    ));
                }
            }
        }
        TemplateKind::PhoneNotice => {
            check_units(
                &profile.issuing_unit,
                &[VocabularyCategory::Unit],
                "发文单位",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.recipient,
                &[VocabularyCategory::Unit],
                "主送单位",
                vocabulary,
                warnings,
            );
        }
        TemplateKind::PhoneRecord => {}
        TemplateKind::PlainDocument => {}
        // 会议地点直接填写，不入词库，因此无需校验。
        TemplateKind::MeetingAgenda => {}
        // 出席、列席、请假、分送是人员，词库里不一定都有（外单位来人、临时列席），
        // 只校验单位。
        TemplateKind::MeetingMinutes => {
            check_minutes_department_code(&profile.department_code, vocabulary, warnings);
            check_units(
                &profile.issuing_unit,
                &[VocabularyCategory::Unit],
                "发文单位",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.copies_to,
                &[VocabularyCategory::Unit],
                "抄送单位",
                vocabulary,
                warnings,
            );
        }
        TemplateKind::WhitePaper => {
            check_units(
                &profile.reporting_leaders,
                &[VocabularyCategory::Person],
                "呈报领导",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.signing_unit,
                &[VocabularyCategory::Unit],
                "落款单位",
                vocabulary,
                warnings,
            );
        }
        TemplateKind::RedHeadApproval => {
            check_units(
                &profile.issuing_unit,
                &[VocabularyCategory::Unit],
                "发文单位",
                vocabulary,
                warnings,
            );
            check_department_code(&profile.department_code, vocabulary, warnings, true);
            check_units(
                &profile.reporting_leaders,
                &[VocabularyCategory::Person],
                "呈报领导",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.joint_responsible_units,
                &[VocabularyCategory::Unit],
                "承办单位",
                vocabulary,
                warnings,
            );
            check_units(
                &contact_names,
                &[VocabularyCategory::Person],
                "联系人",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.signing_unit,
                &[VocabularyCategory::Unit],
                "落款单位",
                vocabulary,
                warnings,
            );
        }
        TemplateKind::ResearchReport => {}
    }
}

/// 词库里已经维护了该类词条时，才提示表单中出现的词库外名称；
/// 词库为空说明用户尚未建库，不打扰。
fn check_units(
    value: &str,
    categories: &[VocabularyCategory],
    field: &str,
    vocabulary: &[VocabularyEntry],
    warnings: &mut IssueList,
) {
    if !vocabulary
        .iter()
        .any(|entry| categories.contains(&entry.category))
    {
        return;
    }
    for key in split_units(value) {
        if !categories
            .iter()
            .any(|category| crate::units::identity::resolve(vocabulary, *category, &key).is_some())
        {
            warnings.must(format!(
                "{field}“{}”不在标准词库中或存在同名歧义，请重新选择",
                crate::units::identity::label(vocabulary, &key)
            ));
        }
    }
}

/// 机关代字绑定在单位上。词库里已经有单位绑定了代字时，才提示表单中出现的陌生代字。
fn check_department_code(
    value: &str,
    vocabulary: &[VocabularyEntry],
    warnings: &mut IssueList,
    approval: bool,
) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    let (known, label) = if approval {
        (
            crate::units::approval_department_codes(vocabulary),
            "呈批代字",
        )
    } else {
        (crate::units::department_codes(vocabulary), "发函代字")
    };
    check_known_code(value, &known, label, warnings);
}

/// 纪要代字绑定在单位上；单位没有代字时表单留空，不在这里要求补。
fn check_minutes_department_code(
    value: &str,
    vocabulary: &[VocabularyEntry],
    warnings: &mut IssueList,
) {
    let known = crate::units::minutes_department_codes(vocabulary);
    check_known_code(value, &known, "纪要代字", warnings);
}

fn check_known_code(value: &str, known: &[String], label: &str, warnings: &mut IssueList) {
    let value = value.trim();
    if value.is_empty() || known.is_empty() || known.iter().any(|code| code == value) {
        return;
    }
    warnings.must(format!(
        "{label}“{value}”没有绑定到任何单位，请核对或在标准词库中补入"
    ));
}

fn validate_meeting_agenda_format(text: &str, warnings: &mut IssueList) {
    // 这些是**当前会议议程模板**的字段与骨架约束（起草提示词和导出器都按它走），
    // 不是所有会议议程的通用要求。提示语写清楚，免得好议程被当成错。
    let mut lines = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        // 附件区段由附件规则单独校验，不属于议程「研讨内容」骨架，只查第一个附件标记之前的正文。
        if matches!(
            crate::export::parse_section_marker(line),
            Some(crate::export::MarkdownSection::Attachment)
        ) {
            break;
        }
        lines.push(line);
    }
    if lines.first().is_none_or(|line| !line.starts_with("# ")) {
        warnings.must("会议议程模板要求第一行为“# 会议标题”");
    }

    let required = ["一、时间地点：", "二、参加人员：", "三、研讨内容："];
    let positions = required
        .iter()
        .map(|prefix| lines.iter().position(|line| line.starts_with(prefix)))
        .collect::<Vec<_>>();
    for (prefix, position) in required.iter().zip(&positions) {
        if position.is_none() {
            warnings.must(format!("会议议程模板缺少固定字段“{prefix}”"));
        }
    }

    if let [Some(time), Some(attendees), Some(content)] = positions.as_slice() {
        if !(*time == 1 && *attendees == 2 && *content == 3) {
            warnings.must("会议议程模板要求字段按“标题—时间地点—参加人员—研讨内容”顺序排列，且不得插入其他段落");
        }

        static ITEM_PATTERN: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
            Regex::new(r"^(?P<number>\d+)\. (?P<body>.+)$").expect("valid regex")
        });
        let item_pattern = &*ITEM_PATTERN;
        let item_lines = lines.iter().skip(*content + 1).copied().collect::<Vec<_>>();
        if item_lines.is_empty() {
            warnings.must("会议议程模板要求“研讨内容”下至少有一项议程");
        } else {
            let mut numbers = Vec::new();
            let mut all_items_valid = true;
            for line in &item_lines {
                let Some(captures) = item_pattern.captures(line) else {
                    all_items_valid = false;
                    continue;
                };
                if let Ok(number) = captures["number"].parse::<usize>() {
                    numbers.push(number);
                }
            }
            if !all_items_valid {
                warnings.must("会议议程模板要求研讨内容使用“1. 事项”格式，每项单独一行，不使用项目符号、中文序号或多级标题");
            }
            if numbers
                .iter()
                .enumerate()
                .any(|(index, number)| *number != index + 1)
            {
                warnings.must("会议议程模板要求事项从“1.”开始连续编号");
            }
            for (index, line) in item_lines.iter().enumerate() {
                let expected = if index + 1 == item_lines.len() {
                    '。'
                } else {
                    '；'
                };
                // 允许官方模板的「1. 【第一项议程；】」写法：先剥掉行尾 `】` 再判 `；`/`。`。
                if !line.trim_end_matches('】').ends_with(expected) {
                    warnings.must("会议议程模板要求除最后一项使用句号外，其余议程事项均以分号结尾");
                    break;
                }
            }
        }
    }

    if lines.iter().skip(1).any(|line| {
        line.starts_with('#')
            || line.starts_with("- ")
            || line.starts_with("* ")
            || line.starts_with('|')
    }) {
        warnings.must("会议议程模板不使用二级标题、Markdown 项目符号或表格");
    }
}

fn validate_date_weekdays(text: &str, warnings: &mut IssueList) {
    static WEEKDAY_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(
            r"(?P<year>20\d{2})年(?P<month>\d{1,2})月(?P<day>\d{1,2})日\s*[（(]星期(?P<weekday>[一二三四五六日天])[）)]",
        )
        .expect("valid regex")
    });
    let pattern = &*WEEKDAY_RE;
    for captures in pattern.captures_iter(text) {
        let year = captures["year"].parse::<i32>().ok();
        let month = captures["month"].parse::<u32>().ok();
        let day = captures["day"].parse::<u32>().ok();
        let full = captures.get(0).map(|value| value.as_str()).unwrap_or("");
        let Some(date) = year
            .zip(month)
            .zip(day)
            .and_then(|((year, month), day)| NaiveDate::from_ymd_opt(year, month, day))
        else {
            warnings.must(format!("日期“{full}”不是有效的公历日期"));
            continue;
        };
        let expected = weekday_cn(date.weekday());
        let supplied = &captures["weekday"];
        let supplied = if supplied == "天" { "日" } else { supplied };
        if supplied != expected {
            warnings.must(format!(
                "日期与星期不一致：“{full}”实际为星期{expected}，请核实原始素材"
            ));
        }
    }
}

fn weekday_cn(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "一",
        Weekday::Tue => "二",
        Weekday::Wed => "三",
        Weekday::Thu => "四",
        Weekday::Fri => "五",
        Weekday::Sat => "六",
        Weekday::Sun => "日",
    }
}

/// 副标题标记（`<!-- [副标题] -->`）的位置与适用文种检查：标记未生效时说明原因，
/// 但不改用户文字（解析层已把无效位置的副标题退回普通段落，文字不会丢）。
fn subtitle_marker_warnings(input: &DraftInput, text: &str, warnings: &mut IssueList) {
    if !text.contains("<!--") {
        return;
    }
    let bound_offsets: std::collections::HashSet<usize> = export::parse_markdown_located(text)
        .into_iter()
        .filter_map(|located| {
            matches!(located.block, MarkdownBlock::Subtitle(_)).then_some(located.range.start)
        })
        .collect();
    let lines = export::source_lines(text);
    let supported = input.kind == TemplateKind::PlainDocument
        || (input.kind.is_research() && input.research.template.is_official());
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    let mut dangling_reported = false;
    let mut misplaced_reported = false;
    for (index, (offset, raw)) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if fence.feed(raw) {
            continue;
        }
        if !export::parse_subtitle_marker(trimmed) {
            continue;
        }
        if bound_offsets.contains(offset) {
            if !supported {
                warnings.advise(
                    "副标题版式只用于普通公文和研究报告公文格式；当前模板下这段副标题按普通正文显示",
                );
            }
            continue;
        }
        let has_content_line = lines
            .get(index + 1)
            .map(|(_, line)| export::is_subtitle_text_line(line))
            .unwrap_or(false);
        if !has_content_line && !dangling_reported {
            warnings.advise(
                "副标题标记“<!-- [副标题] -->”后应紧接一行副标题文字（写在下一行、不空行），当前标记未生效",
            );
            dangling_reported = true;
        } else if has_content_line && !misplaced_reported {
            warnings.advise(
                "副标题标记未生效：应紧跟在正文区主标题“# 标题”之后（中间只隔空行），且只写一个副标题",
            );
            misplaced_reported = true;
        }
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    #[test]
    fn validation_issue_converts_to_platform_check_levels() {
        let must = Check::from(ValidationIssue {
            level: IssueLevel::MustFix,
            message: "缺少标题".into(),
        });
        assert_eq!(must.rule, "validator");
        assert_eq!(must.level, PlatformCheckLevel::MustFix);
        let advise = Check::from(ValidationIssue {
            level: IssueLevel::Advisory,
            message: "建议核对日期".into(),
        });
        assert_eq!(advise.level, PlatformCheckLevel::Hint);
    }

    /// 孤行提示必须带着段落范围回来，审校面板才点得动。
    #[test]
    fn layout_notes_carry_the_paragraph_span() {
        // 首行缩进 2 字后排 26 字，其后每行 28 字；凑到 26+28+1 个字位末行只剩一个。
        let filler: String = "工作要点部署要求经研究决定开展检查评估现将有关事项通知如下请各单位遵照执行并及时反馈情况我们将根据反馈意见完善制度"
            .chars()
            .take(54)
            .collect();
        assert_eq!(filler.chars().count(), 54, "构造的段落长度要精确");
        let markdown = format!("# 标题\n\n短段落。\n\n{filler}。\n");
        let notes = estimate_layout_notes(&markdown);
        assert_eq!(notes.len(), 1, "只有末行挂字的那段该报：{notes:?}");
        let span = notes[0].span.clone().expect("提示要带上定位范围");
        assert_eq!(&markdown[span], format!("{filler}。"));
        assert!(notes[0].message.contains("第 5 行"));
    }
    use crate::models::{CorrespondenceScope, VocabularyCategory, VocabularyEntry};

    fn rules() -> SecurityRules {
        SecurityRules::default()
    }

    #[test]
    fn flags_alias_and_missing_letter_metadata() {
        let input = DraftInput::default();
        let vocabulary = vec![VocabularyEntry {
            category: VocabularyCategory::Unit,
            canonical: "某某省教育厅".into(),
            aliases: vec!["省教育厅".into()],
            note: String::new(),
            phone: String::new(),
            ..Default::default()
        }];
        let warnings = validate(
            &input,
            "# 标题\n\n省教育厅拟开展有关工作。",
            &vocabulary,
            &rules(),
        );
        assert!(warnings.iter().any(|w| w.contains("某某省教育厅")));
        assert!(warnings.iter().any(|w| w.contains("主送单位")));
    }

    #[test]
    fn phone_notice_requires_only_issuing_and_recipient_metadata() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::PhoneNotice;
        let missing = validate(&input, "# 电话通知\n\n正文。", &[], &rules());
        assert!(
            missing
                .iter()
                .any(|warning| warning.contains("缺少发文单位"))
        );
        assert!(
            missing
                .iter()
                .any(|warning| warning.contains("缺少主送单位"))
        );

        input.profile.issuing_unit = "某单位".into();
        input.profile.recipient = "某部门".into();
        input.profile.contact_person = "不应校验的隐藏联系人".into();
        let warnings = validate(&input, "# 电话通知\n\n正文。", &[], &rules());
        assert!(!warnings.iter().any(|warning| warning.contains("联系电话")));
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("缺少发文单位"))
        );
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("缺少主送单位"))
        );
    }

    #[test]
    fn red_head_approval_requires_independent_parties_and_paired_contacts() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::RedHeadApproval;
        input.profile.kind = TemplateKind::RedHeadApproval;
        input.profile.document_year = "2026".into();
        input.profile.document_number = "12".into();
        let missing = validate(&input, "# 呈批标题\n\n正文。", &[], &rules());
        for required in [
            "缺少发文单位",
            "缺少呈报领导",
            "缺少落款单位",
            "至少需要一条承办",
        ] {
            assert!(
                missing.iter().any(|warning| warning.contains(required)),
                "缺少校验：{required}，实际为 {missing:?}"
            );
        }

        input.profile.issuing_unit = "发文单位".into();
        input.profile.reporting_leaders = "张三".into();
        input.profile.signing_unit = "落款单位".into();
        input.profile.joint_responsible_units = "承办甲、承办乙".into();
        input.profile.joint_contacts = vec![
            crate::models::JointContact {
                unit: "承办甲".into(),
                name: "李四".into(),
                phone: "010-1".into(),
            },
            crate::models::JointContact {
                unit: "承办乙".into(),
                name: "王五".into(),
                phone: "010-2".into(),
            },
        ];
        let valid = validate(
            &input,
            "# 呈批标题\n\n现将有关情况呈报如下。妥否，请指示。",
            &[],
            &rules(),
        );
        assert!(
            !valid
                .iter()
                .any(|warning| warning.contains("红头呈批件缺少")
                    || warning.contains("至少需要一条承办")
                    || warning.contains("缺少联系电话")),
            "{valid:?}"
        );

        // 承办条目有硬上限：界面已封顶，旧稿件超限时要提示（首页承办区放不下）。
        input.profile.joint_contacts = (0..crate::models::RED_APPROVAL_MAX_RESPONSIBLE + 1)
            .map(|index| crate::models::JointContact {
                unit: format!("承办{index}处"),
                name: "李四".into(),
                phone: "010-1".into(),
            })
            .collect();
        let pairs = input
            .profile
            .joint_contacts
            .iter()
            .map(|contact| crate::models::JointResponsibleEntry {
                unit: contact.unit.clone(),
                name: contact.name.clone(),
                phone: contact.phone.clone(),
            })
            .collect::<Vec<_>>();
        crate::models::sync_joint_responsible(&mut input.profile, &pairs);
        let over = validate(&input, "# 呈批标题\n\n妥否，请指示。", &[], &rules());
        assert!(
            over.iter().any(|warning| warning.contains("承办信息最多")),
            "超过上限应提示：{over:?}"
        );
    }

    #[test]
    fn joint_mode_one_requires_two_units_main_unit_and_contact_phones() {
        let mut input = DraftInput::default();
        input.profile.joint_issuance_mode = JointIssuanceMode::Mode1;
        input.profile.joint_issuing_units = "甲单位".into();
        input.profile.main_issuing_unit = "乙单位".into();
        input.profile.recipient = "收文单位".into();
        input.profile.joint_contacts = vec![crate::models::JointContact {
            unit: "甲单位".into(),
            name: "张三".into(),
            phone: String::new(),
        }];
        let warnings = validate(&input, "# 联合发文函\n\n正文。", &[], &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("至少需要选择两个"))
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("明确一个主发文单位"))
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("缺少联系电话"))
        );

        input.profile.joint_issuing_units = "甲单位、乙单位".into();
        input.profile.main_issuing_unit = "乙单位".into();
        input.profile.joint_contacts[0].phone = "010-12345678".into();
        let valid = validate(&input, "# 联合发文函\n\n正文。", &[], &rules());
        assert!(
            !valid
                .iter()
                .any(|warning| warning.contains("至少需要选择两个"))
        );
        assert!(
            !valid
                .iter()
                .any(|warning| warning.contains("明确一个主发文单位"))
        );
        assert!(!valid.iter().any(|warning| warning.contains("缺少联系电话")));
    }

    /// 校验提示是给人看的：单位与联系人一律印名称，不能把身份引用摆出来。
    /// 提交 cc312be 之后 `@unit:` / `@person:` 一度直接进了提示语。
    #[test]
    fn contact_and_unit_warnings_use_vocabulary_names() {
        let mut vocabulary = vec![
            VocabularyEntry {
                code: "01".into(),
                canonical: "办公室".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Person,
                unit: "01".into(),
                code: "07".into(),
                canonical: "张三".into(),
                phone: "010-1111".into(),
                ..Default::default()
            },
        ];
        crate::units::normalize(&mut vocabulary);
        let unit = vocabulary[0].key();
        let person = vocabulary
            .iter()
            .find(|entry| entry.category == VocabularyCategory::Person)
            .unwrap()
            .key();
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::OfficialLetter),
            ..Default::default()
        };
        input.profile.issuing_unit = unit.clone();
        input.profile.recipient = "收文单位".into();
        input.profile.responsible_unit = unit.clone();
        input.profile.contact_person = person;
        input.profile.contact_phone.clear();

        let warnings = validate(&input, "# 函\n\n正文。", &vocabulary, &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("联系人“张三”缺少联系电话")),
            "{warnings:?}"
        );
        assert!(
            warnings.iter().all(|warning| !warning.contains('@')),
            "校验提示泄漏身份引用：{warnings:?}"
        );

        // 同一单位既是发文又是主送：提示里也得是名称。
        input.profile.recipient = unit;
        let warnings = validate(&input, "# 函\n\n正文。", &vocabulary, &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("“办公室”既是发文单位又是主送单位")),
            "{warnings:?}"
        );
        assert!(
            warnings.iter().all(|warning| !warning.contains('@')),
            "校验提示泄漏身份引用：{warnings:?}"
        );
    }

    #[test]
    fn warns_when_copy_numbering_is_on_for_a_kind_without_a_serial_slot() {
        // 切换文种后旧配置可能仍带着这个开关，勾着却不生效，必须说出来。
        let mut input = DraftInput {
            kind: TemplateKind::WhitePaper,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::WhitePaper),
            ..Default::default()
        };
        input.profile.number_copies = true;
        input.profile.signing_unit = "某呈批单位".into();
        let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
        assert!(
            warnings.iter().any(|w| w.contains("份号位")),
            "应当提示份号不生效：{warnings:?}"
        );
    }

    #[test]
    fn an_approval_report_does_not_require_a_request_closing() {
        // 呈批件也可能是报告；报告不要求「妥否，请指示」。
        let mut input = DraftInput {
            kind: TemplateKind::WhitePaper,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::WhitePaper),
            ..Default::default()
        };
        input.profile.reporting_leaders = "张三".into();
        input.profile.signing_unit = "某呈批单位".into();
        let report = validate(
            &input,
            "# 关于某某情况的报告\n\n现将有关情况报告如下。",
            &[],
            &rules(),
        );
        assert!(
            !report.iter().any(|w| w.contains("妥否，请指示")),
            "报告不该被要求请示结语：{report:?}"
        );
        // 自称请示时仍要求。
        let request = validate(
            &input,
            "# 关于某某事项的请示\n\n现将有关情况报告如下。",
            &[],
            &rules(),
        );
        assert!(
            request.iter().any(|w| w.contains("妥否，请指示")),
            "请示缺少结语应提示：{request:?}"
        );
    }

    #[test]
    fn square_bracket_years_are_only_checked_in_document_numbers() {
        let input = DraftInput::default();
        let plain = validate(
            &input,
            "# 关于测试的函\n\n研究引用见[2026]。",
            &[],
            &rules(),
        );
        assert!(!plain.iter().any(|w| w.contains("方括号文号年份")));
        let number = validate(
            &input,
            "# 关于测试的函\n\n依据某办函[2026]012号办理。",
            &[],
            &rules(),
        );
        assert!(number.iter().any(|w| w.contains("方括号文号年份")));
    }

    #[test]
    fn relative_dates_in_a_phone_record_are_not_rewritten() {
        let mut input = DraftInput {
            kind: TemplateKind::PhoneRecord,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::PhoneRecord),
            ..Default::default()
        };
        input.phone_record.institution = "本单位".into();
        let warnings = validate(
            &input,
            "# 电话记录单\n\n对方称明天报送材料。",
            &[],
            &rules(),
        );
        assert!(
            !warnings.iter().any(|w| w.contains("相对日期")),
            "电话记录原话里的相对日期不该改：{warnings:?}"
        );
    }

    #[test]
    fn copy_numbering_on_a_letter_is_silent() {
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::OfficialLetter),
            ..Default::default()
        };
        input.profile.number_copies = true;
        let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
        assert!(!warnings.iter().any(|w| w.contains("份号位")));
    }

    #[test]
    fn flags_period_exceeding_security_level() {
        let mut input = DraftInput::default();
        input.profile.security_level = "秘密".into();
        input.profile.security_period = "30年".into();
        let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("不得超过10年")),
            "{warnings:?}"
        );
    }

    /// 研究报告的附件写法与公文统一：每份附录各写一个附件标识。
    #[test]
    fn research_appendices_want_one_marker_each() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;
        let crowded = validate(
            &input,
            "## 研究背景\n\n正文。\n\n<!-- [附录] -->\n\n## 调查问卷\n\n问卷。\n\n## 原始数据\n\n数据。\n",
            &[],
            &rules(),
        );
        assert!(
            crowded
                .iter()
                .any(|warning| warning.contains("每份附录前各写一个")),
            "{crowded:?}"
        );

        let separated = validate(
            &input,
            "## 研究背景\n\n正文。\n\n<!-- [附录] -->\n\n## 调查问卷\n\n问卷。\n\n<!-- [附录] -->\n\n## 原始数据\n\n数据。\n",
            &[],
            &rules(),
        );
        assert!(
            !separated.iter().any(|warning| warning.contains("附录")),
            "每份附录各带标识就不该再提示：{separated:?}"
        );
    }

    #[test]
    fn fenced_examples_do_not_satisfy_or_trigger_research_structure_checks() {
        let input = research_input();
        let only_fenced_chapter = validate(
            &input,
            "# 题名\n\n<!-- [正文] -->\n\n正文。\n\n```\n## 示例章\n```\n",
            &[],
            &rules(),
        );
        assert!(
            only_fenced_chapter
                .iter()
                .any(|w| w.contains("研究报告正文缺少")),
            "{only_fenced_chapter:?}"
        );

        let ok = validate(
            &input,
            "# 题名\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文。\n\n<!-- [附录] -->\n\n## 调查问卷\n\n~~~\n<!-- [附录] -->\n## 代码里的二级标题\n~~~\n",
            &[],
            &rules(),
        );
        assert!(
            !ok.iter()
                .any(|w| w.contains("每份附录前各写一个") || w.contains("研究报告正文缺少")),
            "{ok:?}"
        );

        assert!(!body_has_markdown_list("~~~\n- 围栏列表\n~~~\n正文。"));
        assert!(body_has_markdown_list(
            "<!-- [正文] -->\n```\n<!-- [附件] -->\n```\n- 正文列表\n"
        ));
        assert!(body_has_markdown_list(
            "````\n```\n- 仍在外层围栏内\n```\n````\n- 正文列表\n"
        ));
    }

    fn research_input() -> DraftInput {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;
        input
    }

    /// 部分标识之后要有 `#`；部分段里的 `#` 不算报告题名。
    #[test]
    fn research_parts_want_a_heading_and_are_not_report_titles() {
        let input = research_input();
        let good = validate(
            &input,
            "# 某某问题研究报告\n\n<!-- [部分] -->\n\n# 现状分析\n\n## 研究背景\n\n正文。\n\n# 对策建议\n\n## 总体思路\n\n正文。\n",
            &[],
            &rules(),
        );
        assert!(
            !good
                .iter()
                .any(|warning| warning.contains("部分") || warning.contains("报告题名")),
            "{good:?}"
        );
        let empty = validate(
            &input,
            "## 研究背景\n\n正文。\n\n<!-- [部分] -->\n\n## 总体思路\n\n正文。\n",
            &[],
            &rules(),
        );
        assert!(
            empty
                .iter()
                .any(|warning| warning.contains("之后应写“# 部分标题”")),
            "{empty:?}"
        );
    }

    /// 不编号标记：悬空、挂在题名上、不编号标题带锚点，都要说出来；引到那个
    /// 锚点的 `{@id}` 按悬空报。
    #[test]
    fn research_unnumbered_marker_misuse_is_flagged() {
        let input = research_input();
        let good = validate(
            &input,
            "# 某某问题研究报告\n\n<!-- [不编号] -->\n## 前言\n\n正文。\n\n## 研究背景\n\n正文。\n",
            &[],
            &rules(),
        );
        assert!(
            !good.iter().any(|warning| warning.contains("不编号")),
            "{good:?}"
        );

        let warnings = validate(
            &input,
            concat!(
                "<!-- [不编号] -->\n# 某某问题研究报告\n\n",
                "<!-- [不编号] -->\n## 前言 {#chap:qy}\n\n见{@chap:qy}。\n\n",
                "<!-- [不编号] -->\n正文。\n",
            ),
            &[],
            &rules(),
        );
        for expected in [
            "后面应紧跟一个标题",
            "不能写在报告题名（#）前",
            "锚点 {#chap:qy} 挂在它上面引不出编号",
            "交叉引用 {@chap:qy} 没有对应的锚点",
        ] {
            assert!(
                warnings.iter().any(|warning| warning.contains(expected)),
                "缺 {expected}：{warnings:?}"
            );
        }
    }

    /// 版本变更记录、参考文献的标题由区段里的首个标题充当，缺了 PDF 里就是无题的。
    #[test]
    fn an_unnumbered_research_section_without_a_heading_is_flagged() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;
        let warnings = validate(
            &input,
            "## 研究背景\n\n正文。\n\n<!-- [版本变更记录] -->\n\n| 版本 | 日期 |\n| --- | --- |\n| V1.0 | 2026年1月 |\n",
            &[],
            &rules(),
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("“版本变更记录”区段应以")),
            "{warnings:?}"
        );
    }

    /// 报告标题（#）是合法写法，但整篇只应有一个；附录里的 `#` 是附录自己的
    /// 章标题，不计入。
    #[test]
    fn research_body_allows_one_report_title_but_not_two() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;

        let single = validate(
            &input,
            "# 某某问题研究报告\n\n## 研究背景\n\n正文。\n",
            &[],
            &rules(),
        );
        assert!(
            !single.iter().any(|warning| warning.contains("报告题名")),
            "单个报告题名不该提示：{single:?}"
        );

        let doubled = validate(
            &input,
            "# 某某问题研究报告\n\n## 研究背景\n\n正文。\n\n# 又一个标题\n",
            &[],
            &rules(),
        );
        assert!(
            doubled
                .iter()
                .any(|warning| warning.contains("报告题名（#）整篇只应有一个")),
            "{doubled:?}"
        );

        let in_appendix = validate(
            &input,
            "# 某某问题研究报告\n\n## 研究背景\n\n正文。\n\n<!-- [附录] -->\n\n# 调查问卷\n\n问卷。\n",
            &[],
            &rules(),
        );
        assert!(
            !in_appendix
                .iter()
                .any(|warning| warning.contains("报告题名")),
            "附录里的 # 是附录章标题，不该计入：{in_appendix:?}"
        );
    }

    /// 封面按文档要素的「文件名称」印，正文 `#` 只是兜底：两处都写了又对不上，
    /// 作者改的那一份不会出现在纸上，得先说一声。
    #[test]
    fn a_report_title_that_differs_from_the_file_name_is_flagged() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;
        input.title_hint = "某某问题研究报告".into();

        let matched = validate(&input, "# 某某问题研究报告\n\n## 研究背景\n", &[], &rules());
        assert!(
            !matched.iter().any(|warning| warning.contains("不一致")),
            "题名与文件名称一致就不该提示：{matched:?}"
        );

        let mismatched = validate(&input, "# 另一个题名\n\n## 研究背景\n", &[], &rules());
        assert!(
            mismatched
                .iter()
                .any(|warning| warning.contains("与文档要素的文件名称")),
            "{mismatched:?}"
        );

        // 正文没写题名是常态（封面自己有），不提示。
        let no_title = validate(&input, "## 研究背景\n\n正文。\n", &[], &rules());
        assert!(
            !no_title.iter().any(|warning| warning.contains("不一致")),
            "{no_title:?}"
        );
    }

    /// 报告题名不落版面也就没有编号，锚点挂上去引不出号：既要提示改挂，
    /// 引到它的 `{@id}` 也得按悬空报——否则预览印 `??`、校验却说没事。
    #[test]
    fn an_anchor_on_the_report_title_is_flagged_and_does_not_resolve() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;

        let warnings = validate(
            &input,
            "# 某某问题研究报告 {#chap:t}\n\n## 研究背景\n\n见{@chap:t}。\n",
            &[],
            &rules(),
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("锚点 {#chap:t} 挂在它上面引不出编号")),
            "{warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("交叉引用 {@chap:t} 没有对应的锚点")),
            "题名上的锚点不算数，引它仍是悬空：{warnings:?}"
        );

        // 同一个 id 在章上另有一处定义时，引用解析得了，只剩重复定义的提示。
        let also_on_chapter = validate(
            &input,
            "# 报告 {#chap:t}\n\n## 研究背景 {#chap:t}\n\n见{@chap:t}。\n",
            &[],
            &rules(),
        );
        assert!(
            !also_on_chapter
                .iter()
                .any(|warning| warning.contains("没有对应的锚点")),
            "{also_on_chapter:?}"
        );
        // 题名在交给 mdx 之前就被拿掉了，它和章上的同名锚点不冲突，不报重复。
        assert!(
            research_anchor_notes(
                &input,
                "# 报告 {#chap:t}\n\n## 研究背景 {#chap:t}\n\n见{@chap:t}。\n"
            )
            .is_empty()
        );
    }

    /// 悬空交叉引用在 PDF 里会印成 `??`，校验要抢在编译前指出来；同一个 id
    /// 引用多次只报一次。
    #[test]
    fn dangling_crossrefs_are_flagged_once_each() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;

        let dangling = validate(
            &input,
            "# 报告\n\n## 研究背景 {#chap:bg}\n\n见{@chap:bg}章与{@chap:nope}节，再引{@chap:nope}。\n",
            &[],
            &rules(),
        );
        let nope: Vec<_> = dangling
            .iter()
            .filter(|warning| warning.contains("{@chap:nope} 没有对应的锚点 {#chap:nope}"))
            .collect();
        assert_eq!(nope.len(), 1, "同一悬空引用只报一次：{dangling:?}");
        assert!(
            !dangling
                .iter()
                .any(|warning| warning.contains("chap:bg} 没有")),
            "有锚点的引用不该报：{dangling:?}"
        );

        let resolved = validate(
            &input,
            "# 报告\n\n## 研究背景 {#chap:bg}\n\n见{@chap:bg}章。\n",
            &[],
            &rules(),
        );
        assert!(
            !resolved
                .iter()
                .any(|warning| warning.contains("没有对应的锚点")),
            "引用都有锚点就不该提示：{resolved:?}"
        );
    }

    /// 上标引用写在句中、句末标点后面：每处一条，位置盖住“标点 + 引用”；
    /// 引号、括号后面的和叙述式 `@key` 不报。
    #[test]
    fn superscript_citations_after_punctuation_are_located() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;

        let markdown = "# 报告\n\n## 背景\n\n研究表明。[@a]另有，[@b; @c]\
                        规定“原文”[@d]，见文献@a。正确写法[@e]。\n";
        let notes = research_citation_notes(&input, markdown);
        let spans: Vec<&str> = notes
            .iter()
            .map(|note| &markdown[note.span.clone().expect("带位置")])
            .collect();
        assert_eq!(spans, ["。[@a]", "，[@b; @c]"]);
        assert!(
            notes[0].message.contains("按惯例放在标点前，写成“…[@a]。”"),
            "{}",
            notes[0].message
        );
        input.kind = TemplateKind::PlainDocument;
        assert!(research_citation_notes(&input, markdown).is_empty());
    }

    /// 同一锚点定义多次会让导出 PDF 中止：每处多出来的定义各报一条，带行号和
    /// `{#id}` 的位置，第一处不报；也进必改清单。
    #[test]
    fn duplicate_anchors_are_located_one_note_per_extra_definition() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;

        let markdown = "# 报告\n\n## 研究背景 {#chap:bg}\n\n正文。\n\n\
                        ## 研究方法 {#chap:bg}\n\n![架构](a.png){#chap:bg}\n";
        let notes = research_anchor_notes(&input, markdown);
        let messages: Vec<&str> = notes.iter().map(|note| note.message.as_str()).collect();
        assert_eq!(notes.len(), 2, "{messages:?}");
        assert!(
            messages[0].starts_with("第 7 行的锚点 {#chap:bg} 与第 3 行重复"),
            "{messages:?}"
        );
        assert!(
            messages[1].starts_with("第 9 行的锚点 {#chap:bg} 与第 3 行重复"),
            "{messages:?}"
        );
        for note in &notes {
            let span = note.span.clone().expect("带位置");
            assert_eq!(&markdown[span], "{#chap:bg}");
        }
        assert!(
            mustfix_issues(&input, markdown, &[], &rules())
                .iter()
                .any(|issue| issue.contains("与第 3 行重复")),
        );

        let distinct = "# 报告\n\n## 研究背景 {#chap:bg}\n\n## 研究方法 {#chap:m}\n";
        assert!(research_anchor_notes(&input, distinct).is_empty());
        // 公文没有锚点语法，不查
        assert!(research_anchor_notes(&DraftInput::default(), markdown).is_empty());
    }

    /// 已导入 .bib 时逐键核对：正文引用的键不在文献库里要指出来，同一缺键
    /// 只报一次；没导入 .bib 时走原有的粗粒度提示，不逐键报。
    #[test]
    fn citation_keys_are_checked_against_the_imported_bib() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;
        input.research.bibliography_content =
            "@article{wang2020, title={A}}\n@book{li2021, title={B}}\n".into();

        let missing = validate(
            &input,
            "# 报告\n\n## 研究背景\n\n综述[@wang2020; @nope]，再引[@nope]。\n",
            &[],
            &rules(),
        );
        let nope: Vec<_> = missing
            .iter()
            .filter(|warning| warning.contains("文献引用 [@nope] 不在已导入的参考文献里"))
            .collect();
        assert_eq!(nope.len(), 1, "同一缺键只报一次：{missing:?}");
        assert!(
            !missing
                .iter()
                .any(|warning| warning.contains("[@wang2020] 不在")),
            "文献库里有的键不该报：{missing:?}"
        );

        let all_known = validate(
            &input,
            "# 报告\n\n## 研究背景\n\n综述[@wang2020; @li2021]。\n",
            &[],
            &rules(),
        );
        assert!(
            !all_known
                .iter()
                .any(|warning| warning.contains("不在已导入的参考文献里")),
            "键都在文献库里就不该提示：{all_known:?}"
        );

        input.research.bibliography_content.clear();
        let no_bib = validate(
            &input,
            "# 报告\n\n## 研究背景\n\n综述[@nope]。\n",
            &[],
            &rules(),
        );
        assert!(
            !no_bib
                .iter()
                .any(|warning| warning.contains("不在已导入的参考文献里")),
            "没导入 .bib 时不逐键报：{no_bib:?}"
        );
        assert!(
            no_bib.iter().any(|warning| warning.contains("尚未导入")),
            "没导入 .bib 的粗粒度提示应保留：{no_bib:?}"
        );
    }

    /// .bib 有错时 PDF 导不出来，审校要带行号提前说；没错时不提。
    #[test]
    fn a_broken_bib_is_reported_with_its_line() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::ResearchReport;
        input.profile.kind = TemplateKind::ResearchReport;
        input.research.bibliography_content = "@article{a, title={甲}}
@book{a, title={乙}}
"
        .into();
        let text = "# 报告

## 研究背景

综述[@a]。
";
        let warnings = validate(&input, text, &[], &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.starts_with("参考文献 BibTeX 第 2 行有错")),
            "{warnings:?}"
        );
        input.research.bibliography_content = "@article{a, title={甲}}
"
        .into();
        let warnings = validate(&input, text, &[], &rules());
        assert!(
            !warnings.iter().any(|warning| warning.contains("BibTeX 第")),
            "{warnings:?}"
        );
    }

    /// 密级是所有文稿类型的必要填报项目：任何文种留空都应提示补填。
    #[test]
    fn every_kind_requires_security_level() {
        for kind in TemplateKind::ALL {
            let mut input = DraftInput::default();
            input.kind = kind;
            input.profile.kind = kind;
            if kind.is_research() {
                input.research.security.clear();
                input.research.security_years.clear();
            } else {
                input.profile.security_level.clear();
                input.profile.security_period.clear();
            }
            let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
            assert!(
                warnings.iter().any(|warning| warning.contains("缺少密级")),
                "{kind:?} 留空密级应提示补填，实际为 {warnings:?}"
            );
        }
    }

    /// 默认稿（未显式清空密级）应自带“机密、20年”，不产生缺少密级提示。
    #[test]
    fn default_draft_carries_confidential_20_years() {
        let input = DraftInput::default();
        let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
        assert!(
            !warnings.iter().any(|warning| warning.contains("缺少密级")),
            "{warnings:?}"
        );
    }

    #[test]
    fn single_letter_checks_issuer_relationship_and_each_contact() {
        let vocabulary = vec![
            VocabularyEntry {
                canonical: "发文局".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "业务处".into(),
                parent: "发文局".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "综合科".into(),
                parent: "业务处".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "协办局".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Person,
                canonical: "李四".into(),
                unit: "综合科".into(),
                phone: "010-87654321".into(),
                can_handle_parent_unit: true,
                ..Default::default()
            },
        ];
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "发文局".into();
        input.profile.recipient = "收文局".into();
        input.profile.responsible_unit = "发文局".into();
        input.profile.additional_responsible_contacts = vec![
            crate::models::JointContact {
                unit: "业务处".into(),
                name: "李四".into(),
                phone: "010-87654321".into(),
            },
            crate::models::JointContact {
                unit: "综合科".into(),
                name: "李四".into(),
                phone: String::new(),
            },
            crate::models::JointContact {
                unit: "协办局".into(),
                ..Default::default()
            },
        ];
        let warnings = validate(&input, "# 标题\n\n正文。", &vocabulary, &rules());
        let related = warnings
            .iter()
            .filter(|warning| warning.contains("通常应为发文单位"))
            .collect::<Vec<_>>();
        assert_eq!(related.len(), 1, "{warnings:?}");
        assert!(related[0].contains("第 4 行") && related[0].contains("协办局"));
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("李四”缺少联系电话"))
        );
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("行承办单位“业务处”不一致"))
        );
    }

    #[test]
    fn single_letter_warns_when_responsible_rows_exceed_the_record_limit() {
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "发文局".into();
        input.profile.responsible_unit = "发文局".into();
        input.profile.additional_responsible_contacts = (0
            ..crate::models::MAX_LETTER_RESPONSIBLE_ROWS)
            .map(|index| crate::models::JointContact {
                unit: "发文局".into(),
                name: format!("联系人{index}"),
                phone: "010-12345678".into(),
            })
            .collect();
        let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
        assert!(
            warnings.iter().any(|warning| {
                warning.contains("承办信息最多")
                    && warning.contains(&format!(
                        "当前 {} 行",
                        crate::models::MAX_LETTER_RESPONSIBLE_ROWS + 1
                    ))
            }),
            "{warnings:?}"
        );
    }

    #[test]
    fn flags_contact_phone_mismatch_and_orphan_phone() {
        let vocabulary = vec![VocabularyEntry {
            category: VocabularyCategory::Person,
            canonical: "张三处长".into(),
            aliases: vec![],
            note: String::new(),
            phone: "010-12345678".into(),
            ..Default::default()
        }];
        let mut input = DraftInput::default();
        input.profile.contact_person = "张三处长".into();
        input.profile.contact_phone = "010-00000000".into();
        let warnings = validate(&input, "# 标题\n\n正文。", &vocabulary, &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("电话不一致") || warning.contains("与当前填写的")),
            "{warnings:?}"
        );

        let mut orphan = DraftInput::default();
        orphan.profile.contact_phone = "010-12345678".into();
        let warnings = validate(&orphan, "# 标题\n\n正文。", &[], &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("没有联系人"))
        );
    }

    #[test]
    fn flags_a_unit_listed_as_both_recipient_and_copy() {
        let mut input = DraftInput::default();
        input.profile.recipient = "某某市教育局、某某市财政局".into();
        input.profile.copies_to = "某某市财政局".into();
        let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
        assert!(
            warnings.iter().any(|warning| warning.contains("某某市财政局")
                && warning.contains("只能保留其一")),
            "{warnings:?}"
        );

        let mut clean = DraftInput::default();
        clean.profile.recipient = "某某市教育局".into();
        clean.profile.copies_to = "某某市财政局".into();
        let warnings = validate(&clean, "# 标题\n\n正文。", &[], &rules());
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("只能保留其一"))
        );
    }

    #[test]
    fn flags_an_issuing_unit_that_is_also_a_recipient_or_copy() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::OfficialLetter;
        input.profile.issuing_unit = "甲单位".into();
        input.profile.recipient = "甲单位、乙单位".into();
        input.profile.copies_to = "甲单位".into();
        let warnings = validate(&input, "# 测试函\n\n正文。", &[], &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("既是发文单位又是主送单位")),
            "{warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("既是发文单位又是抄送单位")),
            "{warnings:?}"
        );

        // 三者互不重叠时不应报警。
        input.profile.recipient = "乙单位".into();
        input.profile.copies_to = "丙单位".into();
        let warnings = validate(&input, "# 测试函\n\n正文。", &[], &rules());
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("既是发文单位")),
            "{warnings:?}"
        );
    }

    #[test]
    fn flags_units_outside_the_vocabulary() {
        let vocabulary = vec![VocabularyEntry {
            category: VocabularyCategory::Unit,
            canonical: "某某市教育局".into(),
            aliases: vec![],
            note: String::new(),
            phone: String::new(),
            ..Default::default()
        }];
        let mut input = DraftInput::default();
        input.profile.recipient = "某某市教育局、某某市财政局".into();
        let warnings = validate(&input, "# 标题\n\n正文。", &vocabulary, &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("某某市财政局") && warning.contains("不在标准词库")),
            "{warnings:?}"
        );
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("某某市教育局") && warning.contains("不在标准词库"))
        );
    }

    #[test]
    fn external_letter_warns_and_falls_back_only_for_missing_external_names() {
        let vocabulary = vec![
            VocabularyEntry {
                category: VocabularyCategory::Unit,
                canonical: "甲单位".into(),
                external_name: "甲单位对外名称".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Unit,
                canonical: "乙单位".into(),
                ..Default::default()
            },
        ];
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "甲单位".into();
        input.profile.recipient = "乙单位".into();
        input.profile.correspondence_scope = CorrespondenceScope::External;
        let warnings = validate(&input, "# 测试函\n\n正文。", &vocabulary, &rules());
        assert!(warnings.iter().any(|warning| {
            warning.contains("乙单位")
                && warning.contains("未设置外部名称")
                && warning.contains("正常名称代替")
        }));
        assert!(!warnings.iter().any(|warning| {
            warning.contains("甲单位") && warning.contains("未设置外部名称")
        }));

        input.profile.correspondence_scope = CorrespondenceScope::Internal;
        let warnings = validate(&input, "# 测试函\n\n正文。", &vocabulary, &rules());
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("未设置外部名称"))
        );
    }

    #[test]
    fn flags_relative_and_inconsistent_dates() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::MeetingAgenda;
        input.meeting_time = "明天下午2点".into();
        input.profile.meeting_location = "第一会议室".into();
        let warnings = validate(
            &input,
            "# 会议议程\n\n会议定于明天召开，即2026年8月5日（星期四）下午14:30。",
            &[],
            &rules(),
        );
        assert!(warnings.iter().any(|warning| warning.contains("相对日期")));
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("实际为星期三"))
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("混用了时段词"))
        );
    }

    #[test]
    fn accepts_fixed_meeting_agenda_markdown() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::MeetingAgenda;
        input.meeting_time = "2026年8月5日（星期三）14:30".into();
        input.profile.meeting_location = "3C会议室".into();
        input.attendees = "张三同志、项目组成员".into();
        input.profile.security_level = "机密".into();
        input.profile.security_period = "10年".into();
        let markdown = "# 专题研商会议议程\n\n一、时间地点：2026年8月5日（星期三）14:30，3C会议室。\n\n二、参加人员：张三同志、项目组成员。\n\n三、研讨内容：\n\n1. 汇报总体思路；\n2. 研究下一步工作。";

        let warnings = validate(&input, markdown, &[], &rules());
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn attachment_title_does_not_count_as_a_second_document_title() {
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "某单位".into();
        input.profile.recipient = "某部门".into();
        let markdown =
            "# 测试函\n<!-- [正文] -->\n正文。\n<!-- [附件] -->\n# 附件1\n## 统计表\n附件内容。";
        let warnings = validate(&input, markdown, &[], &rules());
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("多个一级标题")),
            "{warnings:?}"
        );
    }

    #[test]
    fn warns_when_attachment_marker_has_no_content() {
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "某单位".into();
        input.profile.recipient = "某部门".into();
        let warnings = validate(&input, "# 测试函\n正文。\n<!-- [附件] -->", &[], &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("没有内容的附件标记")),
            "{warnings:?}"
        );
    }

    #[test]
    fn validates_attachment_label_and_formal_title_structure() {
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "某单位".into();
        input.profile.recipient = "某部门".into();
        let valid = validate(
            &input,
            "# 测试函\n正文。\n<!-- [附件] -->\n# 情况统计表\n附件内容。",
            &[],
            &rules(),
        );
        assert!(
            !valid.iter().any(|warning| warning.contains("附件正式标题")),
            "{valid:?}"
        );

        let invalid = validate(
            &input,
            "# 测试函\n正文。\n<!-- [附件] -->\n## 情况统计表\n附件内容。",
            &[],
            &rules(),
        );
        assert!(
            invalid
                .iter()
                .any(|warning| warning.contains("附件正式标题")),
            "{invalid:?}"
        );
    }

    #[test]
    fn flags_nonstandard_meeting_agenda_markdown() {
        let mut input = DraftInput::default();
        input.kind = TemplateKind::MeetingAgenda;
        input.meeting_time = "2026年8月5日（星期三）14:30".into();
        input.profile.meeting_location = "3C会议室".into();
        input.attendees = "张三同志、项目组成员".into();
        input.profile.security_level = "机密".into();
        input.profile.security_period = "10年".into();
        let markdown =
            "# 专题会\n\n## 会议时间\n2026年8月5日（星期三）14:30\n\n## 议程\n- 汇报情况";

        let warnings = validate(&input, markdown, &[], &rules());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("缺少固定字段"))
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("不使用二级标题"))
        );
        // 骨架检查已取消：字段、顺序、标点各自报，不再另加一条「未完全符合骨架」。
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("固定 Markdown 骨架"))
        );
    }

    #[test]
    fn mustfix_issues_keep_missing_facts_but_drop_style_advice() {
        let mut input = DraftInput::default();
        input.profile.issuing_unit = "某单位".into();
        input.profile.recipient = "某部门".into();
        input.profile.security_level = "机密".into();
        input.profile.security_period = "10年".into();
        let blockers = mustfix_issues(
            &input,
            "# 关于测试的函\n\n请于【待核实：具体日期】报送材料。",
            &[],
            &rules(),
        );
        assert!(blockers.iter().any(|message| message.contains("待核实")));

        let vocabulary = vec![VocabularyEntry {
            category: VocabularyCategory::Unit,
            canonical: "某某省教育厅".into(),
            aliases: vec!["省教育厅".into()],
            ..Default::default()
        }];
        let blockers = mustfix_issues(
            &input,
            "# 关于测试的函\n\n省教育厅负责办理。",
            &vocabulary,
            &rules(),
        );
        assert!(
            blockers
                .iter()
                .any(|message| message.contains("非规范名称"))
        );

        let blockers = mustfix_issues(
            &input,
            "# 关于测试的函\n\n正文使用项目符号也只是风格建议。",
            &[],
            &rules(),
        );
        assert!(blockers.iter().all(|message| !message.contains("建议")));
    }

    #[test]
    fn restricted_kinds_flag_body_lists_but_allow_attachment_lists() {
        let list_warning = |warnings: &[String]| {
            warnings
                .iter()
                .any(|w| w.contains("正文不宜使用 Markdown 列表"))
        };
        for kind in [
            TemplateKind::MeetingMinutes,
            TemplateKind::WhitePaper,
            TemplateKind::RedHeadApproval,
        ] {
            let input = DraftInput {
                kind,
                profile: crate::models::TemplateProfile::for_kind(kind),
                ..Default::default()
            };
            for item in ["1. 压实责任", "- 压实责任", "* 压实责任"] {
                let body = format!("# 标题\n\n{item}\n");
                assert!(
                    list_warning(&validate(&input, &body, &[], &rules())),
                    "{kind:?} 正文列表应报警告：{item}"
                );
            }

            // 附件区段允许列表；围栏与表格里的行不误报。
            let attachment_only = "# 标题\n\n正文。\n\n<!-- [附件] -->\n\n# 清单\n\n- 附件项\n1. 附件项\n\n```\n- 代码示例\n1. 代码示例\n```\n\n| 列 |\n| --- |\n";
            assert!(
                !list_warning(&validate(&input, attachment_only, &[], &rules())),
                "{kind:?} 附件区段列表不应报警告"
            );

            // 再回到正文区段后仍要查。
            let resumed =
                "# 标题\n\n<!-- [附件] -->\n\n# 清单\n\n- 附件项\n\n<!-- [正文] -->\n\n1. 正文项\n";
            assert!(
                list_warning(&validate(&input, resumed, &[], &rules())),
                "{kind:?} 切回正文后的列表应报警告"
            );
        }
    }

    #[test]
    fn explicit_levels_do_not_drop_hard_messages_containing_advice_words() {
        // 1. 非规范代字/名称来自动态输入，值里带「建议」二字也不能把硬项猜成软建议。
        let mut input = DraftInput::default();
        input.profile.recipient = "某部门".into();
        input.profile.issuing_unit = "某单位".into();
        let vocabulary = vec![VocabularyEntry {
            category: VocabularyCategory::Unit,
            canonical: "规范单位".into(),
            ..Default::default()
        }];
        input.profile.copies_to = "建议小组".into();
        let blockers = mustfix_issues(&input, "# 标题\n\n正文。", &vocabulary, &rules());
        assert!(
            blockers
                .iter()
                .any(|m| m.contains("建议小组") && m.contains("不在标准词库")),
            "含「建议」的动态字段值属于硬校验问题，必须进 mustfix：{blockers:?}"
        );

        // 2. 保密期限非法写法含「建议」同样是硬项。
        input.profile.security_period = "建议20年".into();
        let blockers = mustfix_issues(&input, "# 标题\n\n正文。", &vocabulary, &rules());
        assert!(
            blockers
                .iter()
                .any(|m| m.contains("保密期限") && m.contains("建议20年")),
            "非法保密期限含「建议」不能被误判为软建议：{blockers:?}"
        );

        // 3. 研究报告重复锚点的 id 含「建议」时，锚点硬错误仍进 mustfix。
        let mut research = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "报告".into(),
            ..Default::default()
        };
        research.research.institution = "某单位".into();
        research.research.date = "2026年10月".into();
        let md = "## 第一章 {#a建议}\n\n内容。\n\n## 第二章 {#a建议}\n\n内容。";
        let blockers = mustfix_issues(&research, md, &[], &rules());
        assert!(
            blockers
                .iter()
                .any(|m| m.contains("锚点 {#a建议}") && m.contains("重复")),
            "锚点 id 含「建议」不能把重复锚点硬错误滤掉：{blockers:?}"
        );
    }

    #[test]
    fn validate_issues_levels_and_public_outputs_stay_consistent() {
        let mut input = DraftInput {
            kind: TemplateKind::WhitePaper,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::WhitePaper),
            ..Default::default()
        };
        input.profile.signing_unit.clear();
        let md = "# 关于某某情况的报告\n\n- 列表事项\n\n明天报送【待核实：文号】。";
        let issues = validate_issues(&input, md, &[], &rules());
        assert!(issues.iter().any(|i| i.level == IssueLevel::Advisory));
        assert!(issues.iter().any(|i| i.level == IssueLevel::MustFix));

        let all = validate(&input, md, &[], &rules());
        let mut sorted = all.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(all, sorted, "非空正文的 validate 返回排序去重后的消息");

        let mut expected_must: Vec<String> = issues
            .into_iter()
            .filter(|i| i.level == IssueLevel::MustFix)
            .map(|i| i.message)
            .collect();
        expected_must.sort();
        let must = mustfix_issues(&input, md, &[], &rules());
        assert_eq!(
            must, expected_must,
            "mustfix_issues 恰为 MustFix 子集（无锚点时）"
        );
        assert!(must.contains(&"白头件缺少落款单位".to_string()));
    }

    #[test]
    fn meeting_minutes_without_h1_is_not_missing_title_but_multi_h1_still_flagged() {
        let input = DraftInput {
            kind: TemplateKind::MeetingMinutes,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::MeetingMinutes),
            ..Default::default()
        };
        let minutes_tpl = include_str!("../skills/gongwen-markdown/templates/meeting-minutes.md");
        let no_h1 = validate(&input, minutes_tpl, &[], &rules());
        assert!(
            !no_h1.iter().any(|m| m.contains("缺少一级标题")),
            "纪要可无正文一级标题：{no_h1:?}"
        );
        let no_h1_must = mustfix_issues(&input, "正文没有一级标题。\n\n第二段。", &[], &rules());
        assert!(!no_h1_must.iter().any(|m| m.contains("缺少一级标题")));

        let two_h1 = mustfix_issues(&input, "# 标题一\n\n正文。\n\n# 标题二\n", &[], &rules());
        assert!(
            two_h1.iter().any(|m| m.contains("多个一级标题")),
            "纪要正文多个一级标题仍提示：{two_h1:?}"
        );
        // 其它公文文种仍要求 `# `。
        let plain = DraftInput {
            kind: TemplateKind::OfficialLetter,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::OfficialLetter),
            ..Default::default()
        };
        assert!(
            validate(&plain, "没有标题的正文。", &[], &rules())
                .iter()
                .any(|m| m.contains("缺少一级标题"))
        );
    }

    #[test]
    fn agenda_items_allow_closing_bracket_but_require_punctuation() {
        let mut input = DraftInput {
            kind: TemplateKind::MeetingAgenda,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::MeetingAgenda),
            ..Default::default()
        };
        input.meeting_time = "2026年8月5日14:30".into();
        input.attendees = "张三".into();
        let punct_msg = "会议议程模板要求除最后一项使用句号外，其余议程事项均以分号结尾";

        let bracketed = "# 专题会议议程\n\n一、时间地点：2026年8月5日14:30，3C会议室。\n\n二、参加人员：张三。\n\n三、研讨内容：\n\n1. 【第一项议程；】\n2. 【最后一项。】";
        let warnings = validate(&input, bracketed, &[], &rules());
        assert!(!warnings.iter().any(|m| *m == punct_msg), "{warnings:?}");
        assert!(!mustfix_issues(&input, bracketed, &[], &rules()).contains(&punct_msg.to_string()));

        let tpl = include_str!("../skills/gongwen-markdown/templates/meeting-agenda.md");
        assert!(!validate(&input, tpl, &[], &rules()).contains(&punct_msg.to_string()));

        let missing_semi = "# 专题会议议程\n\n一、时间地点：某处\n\n二、参加人员：张三\n\n三、研讨内容：\n\n1. 【第一项议程】\n2. 【最后一项。】";
        assert!(
            mustfix_issues(&input, missing_semi, &[], &rules()).contains(&punct_msg.to_string())
        );

        let bad_last = "# 专题会议议程\n\n一、时间地点：某处\n\n二、参加人员：张三\n\n三、研讨内容：\n\n1. 第一项；\n2. 【最后一项；】";
        assert!(mustfix_issues(&input, bad_last, &[], &rules()).contains(&punct_msg.to_string()));

        // 固定字段不放宽：`【一、时间地点：】` 不被识别为固定字段行。
        let bracket_field = "# 专题会议议程\n\n【一、时间地点：】某处\n\n二、参加人员：张三\n\n三、研讨内容：\n\n1. 第一项。";
        assert!(
            mustfix_issues(&input, bracket_field, &[], &rules())
                .iter()
                .any(|m| m.contains("缺少固定字段“一、时间地点：”"))
        );
    }

    #[test]
    fn white_paper_missing_signing_unit_is_mustfix() {
        let mut input = DraftInput {
            kind: TemplateKind::WhitePaper,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::WhitePaper),
            ..Default::default()
        };
        input.profile.reporting_leaders = "张三".into();
        input.profile.signing_unit.clear();
        let md = "# 关于某某情况的报告\n\n现将情况报告如下。";
        assert!(validate(&input, md, &[], &rules()).contains(&"白头件缺少落款单位".to_string()));
        assert!(
            mustfix_issues(&input, md, &[], &rules()).contains(&"白头件缺少落款单位".to_string())
        );

        input.profile.signing_unit = "某呈批单位".into();
        assert!(!validate(&input, md, &[], &rules()).contains(&"白头件缺少落款单位".to_string()));
    }
}

#[cfg(test)]
mod subtitle_warning_tests {
    use super::*;
    use crate::models::ResearchTemplate;

    fn rules() -> SecurityRules {
        SecurityRules::default()
    }

    #[test]
    fn valid_subtitle_has_no_warnings_and_invalid_positions_warn() {
        let plain = DraftInput {
            kind: TemplateKind::PlainDocument,
            ..Default::default()
        };

        let ok = validate(
            &plain,
            "# 标题\n\n<!-- [副标题] -->\n副标题\n\n正文。",
            &[],
            &rules(),
        );
        assert!(
            !ok.iter()
                .any(|w| w.contains("副标题标记") || w.contains("副标题版式")),
            "合法副标题不误报：{ok:?}"
        );

        let dangling = validate(
            &plain,
            "# 标题\n\n<!-- [副标题] -->\n\n正文。",
            &[],
            &rules(),
        );
        assert!(
            dangling
                .iter()
                .any(|w| w.contains("后应紧接一行副标题文字")),
            "悬空标记要提示：{dangling:?}"
        );

        let followed_by_list =
            validate(&plain, "# 标题\n\n<!-- [副标题] -->\n- 条目", &[], &rules());
        assert!(
            followed_by_list
                .iter()
                .any(|w| w.contains("后应紧接一行副标题文字")),
            "标记后紧跟列表也应按未接文字提示：{followed_by_list:?}"
        );

        let misplaced = validate(
            &plain,
            "# 标题\n\n正文先写一段。\n\n<!-- [副标题] -->\n——副标题",
            &[],
            &rules(),
        );
        assert!(
            misplaced.iter().any(|w| w.contains("副标题标记未生效")),
            "错位标记要提示：{misplaced:?}"
        );

        let letter = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..Default::default()
        };
        let other_kind = validate(
            &letter,
            "# 标题\n<!-- [副标题] -->\n——副标题",
            &[],
            &rules(),
        );
        assert!(
            other_kind.iter().any(|w| w.contains("副标题版式只用于")),
            "非支持文种给出说明：{other_kind:?}"
        );

        let mut research_official = DraftInput {
            kind: TemplateKind::ResearchReport,
            ..Default::default()
        };
        research_official.research.template = ResearchTemplate::Official;
        let ro = validate(
            &research_official,
            "# 报告题名\n\n<!-- [正文] -->\n\n<!-- [副标题] -->\n副标题\n\n## 章\n",
            &[],
            &rules(),
        );
        assert!(
            !ro.iter()
                .any(|w| w.contains("副标题标记") || w.contains("副标题版式")),
            "公文格式研究报告合法副标题不误报：{ro:?}"
        );

        research_official.research.template = ResearchTemplate::Classic;
        let rc = validate(
            &research_official,
            "# 报告题名\n\n<!-- [正文] -->\n\n<!-- [副标题] -->\n副标题\n\n## 章\n",
            &[],
            &rules(),
        );
        assert!(
            rc.iter().any(|w| w.contains("副标题版式只用于")),
            "经典模板提示不按副标题排：{rc:?}"
        );
    }
}
