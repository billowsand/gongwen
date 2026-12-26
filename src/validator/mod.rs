use crate::export::{self, MarkdownBlock, MarkdownSection};
use crate::models::{
    DraftInput, JointIssuanceMode, ListPolicy, ReviewNote, SecurityLevel, SecurityRules,
    TemplateKind, VocabularyCategory, VocabularyEntry, split_units,
};
use crate::platform::check::{Check, CheckLevel as PlatformCheckLevel};
use crate::time_util::{Datelike, NaiveDate, Weekday};
use regex::Regex;

mod metadata;
mod research;

use metadata::validate_metadata;

pub use research::{research_anchor_notes, research_citation_notes};
use research::{
    research_mark_warnings, research_section_warnings, research_title_warnings,
    research_unnumbered_warnings,
};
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

/// 正文为空的提示语。导出闸门要按它认人，所以拎成常量，别让两处文案各写各的。
const EMPTY_BODY: &str = "模型未返回正文";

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

    for item in crate::element_required::required_elements(input) {
        if item.filled {
            continue;
        }
        if item.hard {
            warnings.must(item.issue_message);
        } else {
            warnings.advise(item.issue_message);
        }
    }

    match input.kind {
        TemplateKind::OfficialLetter
        | TemplateKind::PhoneNotice
        | TemplateKind::PhoneRecord
        | TemplateKind::PlainDocument => {}
        TemplateKind::MeetingAgenda => {
            validate_meeting_agenda_format(text, &mut warnings);
        }
        TemplateKind::MeetingMinutes => {
            if input.kind.spec().list_policy == ListPolicy::ForbiddenInBody
                && body_has_markdown_list(text)
            {
                warnings.advise("会议纪要正文不宜使用 Markdown 列表（含项目符号与编号列表），应改为“一是、二是……”");
            }
        }
        TemplateKind::WhitePaper => {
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
            let responsible = crate::models::joint_responsible_entries(&input.profile);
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
mod tests;

#[cfg(test)]
mod subtitle_warning_tests;
