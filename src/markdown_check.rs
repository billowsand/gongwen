//! 公文 Markdown 行级语法自检器与规则目录（架构统一阶段 4 分片 A3）。
//!
//! 纯 Rust 执行，绝不调用 Python 子进程、不依赖 Python 运行时、零网络。
//! 判据与技能包脚本 `skills/gongwen-markdown/scripts/check_gongwen_md.py` 语义对齐，
//! 行解析尽量复用 [`crate::markdown_syntax`] 的共享判据；`rule_id` 字符串两端字面一致。
//!
//! 非测试调用链：[`export_risk_warnings`] 供起草页校验收口处把「导出会静默丢列 / 吞正文、
//! 而 `validator` 目前未查」的问题转成中文提醒。

use crate::export::MarkdownSection;
use crate::markdown_syntax::{
    ManualNumber, RESEARCH_MARKERS, is_mermaid_open, is_official_marker, is_table_row,
    is_table_separator, manual_number, marker_name, parse_list_item, parse_section_marker,
    table_cells,
};
use crate::models::TemplateKind;
use crate::platform::check::{Check, CheckLevel as PlatformCheckLevel};
use regex::{Regex, RegexBuilder};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, OnceLock};

/// 检查问题等级：与 Python `Finding.level` 的 `"ERROR"` / `"WARN"` 一一对应。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckLevel {
    Error,
    Warn,
}

impl CheckLevel {
    #[cfg(test)]
    fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
        }
    }
}

/// 一条 Markdown 语法问题；`line` 为 `None` 对应 Python 的 `line == 0`（全文级问题）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MarkdownIssue {
    pub rule_id: &'static str,
    pub level: CheckLevel,
    pub line: Option<usize>,
    pub message: String,
}

/// 规则目录条目。`export_risk` 仅标记「会导致导出静默丢列 / 吞正文且 `validator` 未查」的
/// ERROR 规则，供 [`export_risk_warnings`] 过滤。
pub(crate) struct RuleSpec {
    pub rule_id: &'static str,
    pub level: CheckLevel,
    pub export_risk: bool,
}

/// 49 个规则目录（含 `MD-FENCE-UNCLOSED`），按 `rule_id` 字典序排列。
pub(crate) const RULE_CATALOG: &[RuleSpec] = &[
    // 议程「三、研讨内容：」之后混入非编号段落
    RuleSpec {
        rule_id: "MD-AGENDA-EXTRA",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 议程第一行标题之外又写了 `#` 标题
    RuleSpec {
        rule_id: "MD-AGENDA-HEADING",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 非末项议程未以分号结尾
    RuleSpec {
        rule_id: "MD-AGENDA-ITEM-PUNCT",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 末项议程未以句号结尾
    RuleSpec {
        rule_id: "MD-AGENDA-LAST-PUNCT",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 议程里使用项目符号或表格
    RuleSpec {
        rule_id: "MD-AGENDA-LIST-TABLE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 议程三节顺序错误
    RuleSpec {
        rule_id: "MD-AGENDA-ORDER",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 议程缺固定行（时间地点 / 参加人员 / 研讨内容）
    RuleSpec {
        rule_id: "MD-AGENDA-ROW-MISSING",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 研究报告锚点 `{#id}` 重复（PDF 导出中止）
    RuleSpec {
        rule_id: "MD-ANCHOR-DUP",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 已有附件区段仍手写附件说明
    RuleSpec {
        rule_id: "MD-ATTACHMENT-SUMMARY",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 一份附件里写了第二个 `#` 附件标题
    RuleSpec {
        rule_id: "MD-ATTACHMENT-TITLE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 附件标题写成「附件1 …」（程序自动编号）
    RuleSpec {
        rule_id: "MD-ATTACHMENT-TITLE-NUMBER",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 公文正文引用块 `>`
    RuleSpec {
        rule_id: "MD-BLOCKQUOTE",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 非 mermaid 的普通代码围栏
    RuleSpec {
        rule_id: "MD-CODE-FENCE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 整篇以代码围栏开头
    RuleSpec {
        rule_id: "MD-CODE-FENCE-START",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 文末手写纯成文日期
    RuleSpec {
        rule_id: "MD-DATE-LINE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 正文里写了主送 / 抄送 / 印发等表单要素行
    RuleSpec {
        rule_id: "MD-ELEMENT-LINE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 全文为空
    RuleSpec {
        rule_id: "MD-EMPTY",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 代码围栏未闭合（后续正文会被吞进围栏），定位在开围栏行
    RuleSpec {
        rule_id: "MD-FENCE-UNCLOSED",
        level: CheckLevel::Error,
        export_risk: true,
    },
    // 公文正文使用脚注
    RuleSpec {
        rule_id: "MD-FOOTNOTE",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 研究报告脚注只写 `[^id]` 没写 `:(内容)`
    RuleSpec {
        rule_id: "MD-FOOTNOTE-SYNTAX",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 公文正文使用公式 `$…$`
    RuleSpec {
        rule_id: "MD-FORMULA",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 正文区第二个 `#` 标题
    RuleSpec {
        rule_id: "MD-H1-DUPLICATE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 中文语境使用半角双引号
    RuleSpec {
        rule_id: "MD-HALF-QUOTE",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 六级及以上标题（最多用到 #####）
    RuleSpec {
        rule_id: "MD-HEADING-LEVEL",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 公文标题末尾加句号
    RuleSpec {
        rule_id: "MD-HEADING-PERIOD",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 标题跳级
    RuleSpec {
        rule_id: "MD-HEADING-SKIP",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 手打 `---` / `***` / `___` 分隔线
    RuleSpec {
        rule_id: "MD-HR-LINE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // HTML 标签
    RuleSpec {
        rule_id: "MD-HTML-TAG",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 图片未独占一行
    RuleSpec {
        rule_id: "MD-IMAGE-LINE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 行首手打空格 / tab / 全角空格（列表项除外）
    RuleSpec {
        rule_id: "MD-LEADING-SPACE",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 正文超链接
    RuleSpec {
        rule_id: "MD-LINK",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 呈批件使用列表
    RuleSpec {
        rule_id: "MD-LIST-APPROVAL",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 会议纪要正文使用列表
    RuleSpec {
        rule_id: "MD-LIST-MINUTES",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 标题手写编号（中文数字、点号、`1. ` 等）
    RuleSpec {
        rule_id: "MD-MANUAL-NUMBER",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 标题手写「1~3 位数字 + 空格」编号（`1 事项`）
    RuleSpec {
        rule_id: "MD-MANUAL-NUMBER-DIGIT",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 纪要正文写出席 / 列席 / 请假名单或分送、印发版记
    RuleSpec {
        rule_id: "MD-MINUTES-LINE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 纪要自写标题未以「纪要」结尾
    RuleSpec {
        rule_id: "MD-MINUTES-TITLE",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 研究报告 `{@id}` 找不到对应锚点
    RuleSpec {
        rule_id: "MD-REF-MISSING",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 相对日期（今天、下周等）
    RuleSpec {
        rule_id: "MD-RELATIVE-DATE",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 标题为请示但缺请求性结语
    RuleSpec {
        rule_id: "MD-REQUEST-CLOSING",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 副标题标记位置或适用文种不当（未生效，按普通正文处理）
    RuleSpec {
        rule_id: "MD-SUBTITLE",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 表格数据行列数多于表头列数（导出兜底截断，自检必须拦住）；与表头宽度问题分行判
    RuleSpec {
        rule_id: "MD-TABLE-COLUMNS",
        level: CheckLevel::Error,
        export_risk: true,
    },
    // 表头列数与分隔行列数不一致
    RuleSpec {
        rule_id: "MD-TABLE-HEADER-WIDTH",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 单行含 `|` 但无分隔行（按正文印出）
    RuleSpec {
        rule_id: "MD-TABLE-NO-SEPARATOR",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 多行含 `|` 或形似分隔行但不构成合格表格
    RuleSpec {
        rule_id: "MD-TABLE-SEPARATOR",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 「上午 / 下午 / 晚上」与 24 小时制混用
    RuleSpec {
        rule_id: "MD-TIME-24H",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 首行不是 `# 正式标题`（会议纪要豁免）
    RuleSpec {
        rule_id: "MD-TITLE-FIRST-LINE",
        level: CheckLevel::Error,
        export_risk: false,
    },
    // 不认识的 `<!-- [标记] -->` 注释标记
    RuleSpec {
        rule_id: "MD-UNKNOWN-MARKER",
        level: CheckLevel::Warn,
        export_risk: false,
    },
    // 首行 YAML frontmatter
    RuleSpec {
        rule_id: "MD-YAML-FRONTMATTER",
        level: CheckLevel::Error,
        export_risk: false,
    },
];

/// 未闭合围栏与表格列数超限都不被 `validator` 覆盖，且导出会静默丢列或吞掉正文。
/// 统一走 [`Check`] 契约，旧 `Vec<String>` 入口只做消息投影。
pub(crate) fn export_risk_warnings(text: &str, kind: TemplateKind) -> Vec<String> {
    export_risk_checks(text, kind)
        .into_iter()
        .map(|check| check.message)
        .collect()
}

/// 导出风险项的平台检查视图；保留 `rule_id` 与行号，供后续统一审校/自查直接消费。
pub(crate) fn export_risk_checks(text: &str, kind: TemplateKind) -> Vec<Check> {
    let mut issues: Vec<MarkdownIssue> = check_markdown(text, kind)
        .into_iter()
        .filter(|issue| {
            issue.level == CheckLevel::Error
                && RULE_CATALOG.iter().any(|spec| {
                    spec.rule_id == issue.rule_id && spec.level == issue.level && spec.export_risk
                })
        })
        .collect();
    issues.sort_by_key(|issue| issue.line);
    issues.into_iter().map(Check::from).collect()
}

impl From<MarkdownIssue> for Check {
    fn from(issue: MarkdownIssue) -> Self {
        Self {
            rule: issue.rule_id,
            level: match issue.level {
                CheckLevel::Error => PlatformCheckLevel::MustFix,
                CheckLevel::Warn => PlatformCheckLevel::Suspected,
            },
            message: issue.message,
            code: None,
            span: None,
            line: issue.line,
            fix: None,
        }
    }
}

/// 检查与 Python `FenceTracker`（亦即 `markdown_syntax::FenceTracker`）完全一致的围栏状态。
struct FenceScan {
    open: Option<(char, usize)>,
}

impl FenceScan {
    fn new() -> Self {
        Self { open: None }
    }

    fn in_fence(&self) -> bool {
        self.open.is_some()
    }

    fn feed(&mut self, line: &str) -> bool {
        let trimmed = line.trim_start();
        match self.open {
            Some((open_ch, open_len)) => {
                let count = trimmed.chars().take_while(|ch| *ch == open_ch).count();
                if count >= open_len {
                    let byte_len = count * open_ch.len_utf8();
                    if trimmed[byte_len..].chars().all(char::is_whitespace) {
                        self.open = None;
                    }
                }
                true
            }
            None => {
                let Some(ch @ ('`' | '~')) = trimmed.chars().next() else {
                    return false;
                };
                let count = trimmed.chars().take_while(|c| *c == ch).count();
                if count < 3 {
                    return false;
                }
                let info = &trimmed[count * ch.len_utf8()..];
                if ch == '`' && info.contains('`') {
                    return false;
                }
                self.open = Some((ch, count));
                true
            }
        }
    }
}

struct Patterns {
    heading_anchor_strip: Regex,
    link: Regex,
    html_tag: Regex,
    image_full: Regex,
    element_line: Regex,
    attachment_summary: Regex,
    minutes_line: Regex,
    formula: Regex,
    half_quote: Regex,
    quote_strip: Regex,
    relative_date: Regex,
    time_24h: Regex,
    anchor_inline: Regex,
    ref_inline: Regex,
    footnote_raw: Regex,
    anchor_at_end: Regex,
    section_scope_marker: Regex,
    closing_line: Regex,
    agenda_item: Regex,
    date_only: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let re = |pattern: &str| Regex::new(pattern).expect("markdown_check 常量正则必须合法");
        Patterns {
            heading_anchor_strip: re(r"\s*\{#[A-Za-z][\w:.-]*\}\s*$"),
            link: re(r"\[[^\]]+\]\((?:https?:|www\.)"),
            // Python `<(?!!--)[a-zA-Z/][^>]*>` 中的负向先行与 `[a-zA-Z/]` 首字符等价
            html_tag: re(r"<[a-zA-Z/][^>]*>"),
            image_full: re(r"^!\[[^\]]*\]\(\S+\)(?:\s*\{#[A-Za-z][\w:.-]*\})?$"),
            element_line: re(
                r"^(?:主送(?:单位)?[：:]|抄送(?:单位)?[：:]|承办(?:单位)?[：:]|联系人[：:]|联系电话[：:]|发文字号[：:]|密级[：:]|保密期限[：:]|印发|签发人[：:])",
            ),
            attachment_summary: re(r"^附件[：:]\s*(?:1|一)"),
            minutes_line: re(r"^(?:出席|列席|请假|分送)[：:]|^.*\d{4}年.*印发$|^〔\d{4}〕\s*\d*\s*号$"),
            formula: re(r"\$[^$\s][^$]*\$"),
            half_quote: re(r#""[^"]*[一-鿿][^"]*""#),
            quote_strip: re(r"[“‘「『][^”’」』]*[”’」』]"),
            relative_date: re(r"今天|明天|后天|大后天|昨天|本周[一二三四五六日天]|下周[一二三四五六日天]?"),
            time_24h: re(r"(?:上午|下午|晚上)\s*(?:1[3-9]|2[0-3])(?:(?::|：)\d{2}|时)"),
            anchor_inline: re(r"\{#([A-Za-z][\w:.-]*)\}"),
            ref_inline: re(r"\{@([A-Za-z][\w:.-]*)\}"),
            footnote_raw: re(r"\[\^[^\]]+\]"),
            anchor_at_end: re(r"\{#([A-Za-z][\w:.-]*)\}\s*$"),
            section_scope_marker: RegexBuilder::new(
                r"^<!--\s*[\[【]?(正文|附件|附录|body|attachment|appendix)[\]】]?\s*-->$",
            )
            .case_insensitive(true)
            .build()
            .expect("区段标记正则必须合法"),
            closing_line: re(
                r"(?:^|[。！？])\s*(?:以上意见|以上请示|以上事项)?(?:(?:妥否|当否|可否|是否妥当)[，,]?\s*请(?:批示|指示|示下|审批)|请予(?:批复|批准)|特此请示)[。！.!]?\s*$",
            ),
            agenda_item: re(r"^\d+\.\s"),
            date_only: re(r"^[0-9〇一二三四五六七八九十]{2,4}年[0-9〇一二三四五六七八九十]{1,2}月[0-9〇一二三四五六七八九十]{1,3}日$"),
        }
    })
}

struct Issues {
    items: Vec<MarkdownIssue>,
}

impl Issues {
    fn new() -> Self {
        Self { items: Vec::new() }
    }

    fn push(
        &mut self,
        level: CheckLevel,
        line: usize,
        rule_id: &'static str,
        message: impl Into<String>,
    ) {
        self.items.push(MarkdownIssue {
            rule_id,
            level,
            line: if line == 0 { None } else { Some(line) },
            message: message.into(),
        });
    }

    fn error(&mut self, line: usize, rule_id: &'static str, message: impl Into<String>) {
        self.push(CheckLevel::Error, line, rule_id, message);
    }

    fn warn(&mut self, line: usize, rule_id: &'static str, message: impl Into<String>) {
        self.push(CheckLevel::Warn, line, rule_id, message);
    }
}

/// Python `re.match(r"^(#{1,})\s+(.*)$", line)`：行已 strip，井号数不限（7 级也要报 `MD-HEADING-LEVEL`），
/// 分隔空白含 tab 与全角空格，因此不走仅服务导出器的 `markdown_syntax::parse_heading`。
fn parse_check_heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0 {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    Some((hashes, rest.trim_start()))
}

fn is_hr_line(line: &str) -> bool {
    let mut chars = line.chars();
    let Some(first @ ('-' | '*' | '_')) = chars.next() else {
        return false;
    };
    let mut count = 1;
    for ch in chars {
        if ch != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn is_blockquote(line: &str) -> bool {
    line.strip_prefix('>').is_some_and(|rest| {
        rest.chars()
            .next()
            .is_none_or(|ch| ch.is_whitespace() || ch == '>')
    })
}

fn has_link(p: &Patterns, line: &str) -> bool {
    p.link
        .find_iter(line)
        .any(|m| !line[..m.start()].ends_with('!'))
}

fn has_bare_footnote_ref(p: &Patterns, line: &str) -> bool {
    p.footnote_raw.find_iter(line).any(|m| {
        let mut chars = line[m.end()..].chars();
        let c1 = chars.next();
        let c2 = chars.next();
        !(matches!(c1, Some(':' | '：')) && matches!(c2, Some('(' | '（')))
    })
}

fn looks_like_separator(line: &str) -> bool {
    let value = line.trim();
    value.contains('-')
        && value.contains('|')
        && value
            .chars()
            .all(|ch| ch == '|' || ch == '-' || ch == ':' || ch.is_whitespace())
}

fn is_agenda_attachment_marker(line: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(
            r"^<!--\s*[\[【]?(?:附件|附录|attachment|attachments|appendix)[\]】]?\s*-->$",
        )
        .case_insensitive(true)
        .build()
        .expect("议程附件标记正则必须合法")
    });
    RE.is_match(line)
}

/// 行级语法自检，结果按行号稳定升序（与 Python `Report.sorted_items()` 一致）。
pub(crate) fn check_markdown(text: &str, kind: TemplateKind) -> Vec<MarkdownIssue> {
    let p = patterns();
    let slug = kind.spec().slug;
    let research = kind == TemplateKind::ResearchReport;
    let minutes = kind == TemplateKind::MeetingMinutes;
    let approval = matches!(
        kind,
        TemplateKind::WhitePaper | TemplateKind::RedHeadApproval
    );

    let normalized = text.replace("\r\n", "\n");
    let raw_lines: Vec<&str> = normalized.split('\n').collect();
    let stripped: Vec<&str> = raw_lines.iter().map(|line| line.trim()).collect();
    let nonblank: Vec<(usize, &str)> = stripped
        .iter()
        .enumerate()
        .filter_map(|(index, line)| (!line.is_empty()).then_some((index + 1, *line)))
        .collect();

    let mut report = Issues::new();
    if nonblank.is_empty() {
        report.error(0, "MD-EMPTY", "内容为空");
        return report.items;
    }

    let (first_no, first) = nonblank[0];
    if first.starts_with("```") {
        report.error(
            first_no,
            "MD-CODE-FENCE-START",
            "文件以代码围栏开头：交付的 .md 内容里不能带 ``` 包裹",
        );
    }
    if first == "---" {
        report.error(
            first_no,
            "MD-YAML-FRONTMATTER",
            "疑似 YAML frontmatter：要素在程序表单里填，不写元数据",
        );
    }
    if !first.starts_with("# ") && !minutes {
        report.error(
            first_no,
            "MD-TITLE-FIRST-LINE",
            "第一行应是唯一的 `# 正式标题`",
        );
    }
    if minutes && first.starts_with("# ") && !first.trim_end_matches('。').ends_with("纪要") {
        report.warn(
            first_no,
            "MD-MINUTES-TITLE",
            "会议纪要的标题以“纪要”结尾；一般会议纪要不写标题，纪要名称在表单里",
        );
    }

    let mut in_attachment = false;
    let mut expecting_title = true;
    let mut titles_in_body = 0usize;
    let mut attachment_count = 0usize;
    let mut last_level = 1usize;
    let mut has_attachment_summary: Option<usize> = None;
    let mut in_part = false;
    let mut after_main_title = false;
    let mut subtitle_used = false;
    let mut subtitle_text_line_no = 0usize;
    let mut anchors: BTreeSet<String> = BTreeSet::new();
    let mut refs: Vec<(usize, String)> = Vec::new();
    let mut fence = FenceScan::new();
    let mut open_fence_line = 0usize;

    for (index, (raw, line)) in raw_lines.iter().zip(stripped.iter()).enumerate() {
        let number = index + 1;
        let line = *line;
        let was_in_fence = fence.in_fence();
        if fence.feed(line) {
            if !was_in_fence {
                open_fence_line = number;
                if !is_mermaid_open(line) {
                    report.error(
                        number,
                        "MD-CODE-FENCE",
                        "只用 ```mermaid 围栏画图表，其他代码块不要写",
                    );
                }
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }

        if let Some(name) = marker_name(line) {
            if matches!(name.as_str(), "副标题" | "附标题" | "subtitle") {
                let nxt = stripped.get(index + 1).copied().unwrap_or("");
                let nxt_structural = nxt.is_empty()
                    || nxt.starts_with('#')
                    || nxt.starts_with("<!--")
                    || nxt.starts_with('>')
                    || nxt.starts_with('|')
                    || nxt.starts_with("```")
                    || parse_list_item(nxt).is_some();
                let in_zone = after_main_title && !in_attachment && !subtitle_used;
                if !in_zone {
                    report.warn(
                        number,
                        "MD-SUBTITLE",
                        "副标题标记只在普通公文 / 公文格式研究报告的主标题下生效（附件标题、正文段落后或多个副标题不生效），未生效时按普通正文处理",
                    );
                } else if nxt_structural {
                    report.warn(
                        number,
                        "MD-SUBTITLE",
                        "副标题文字要紧贴在标记下一行写（中间不空行、不能是标题/列表/表格/注释），当前标记未生效",
                    );
                } else {
                    subtitle_used = true;
                    subtitle_text_line_no = number + 1;
                }
                continue;
            }
            let unknown = if research {
                !RESEARCH_MARKERS.contains(&name.as_str())
            } else {
                !is_official_marker(line)
            };
            if unknown {
                report.warn(
                    number,
                    "MD-UNKNOWN-MARKER",
                    format!("不认识的标记 <!-- [{name}] -->，会被忽略"),
                );
            }
            if let Some(section) = parse_section_marker(line) {
                match section {
                    MarkdownSection::Attachment => {
                        in_attachment = true;
                        expecting_title = true;
                        attachment_count += 1;
                        last_level = 1;
                    }
                    MarkdownSection::Body => {
                        in_attachment = false;
                        expecting_title = true;
                        last_level = 1;
                    }
                }
            }
            if matches!(name.as_str(), "部分" | "part") {
                in_part = true;
            }
            if matches!(
                name.as_str(),
                "附件"
                    | "附录"
                    | "attachment"
                    | "attachments"
                    | "appendix"
                    | "参考文献"
                    | "references"
                    | "bibliography"
                    | "版本变更记录"
                    | "changelog"
                    | "version"
            ) {
                in_part = false;
            }
            continue;
        }
        if line.starts_with("<!--") {
            continue;
        }
        if number == subtitle_text_line_no {
            continue;
        }
        after_main_title = false;

        if let Some((level, raw_content)) = parse_check_heading(line) {
            let stripped_anchor;
            let content = if research {
                stripped_anchor = p.heading_anchor_strip.replace_all(raw_content, "");
                stripped_anchor.as_ref()
            } else {
                raw_content
            };
            if level == 1 {
                if !in_attachment && !(research && in_part) {
                    titles_in_body += 1;
                    if titles_in_body > 1 {
                        report.error(number, "MD-H1-DUPLICATE", "正文区出现第二个 `#` 标题：`#` 只给文档标题和附件标题用（研究报告“部分”区除外）");
                    }
                } else if !expecting_title && !research {
                    report.error(
                        number,
                        "MD-ATTACHMENT-TITLE",
                        "一份附件里只能有一个 `#` 附件标题，下一份附件前要再写 <!-- [附件] -->",
                    );
                }
                expecting_title = false;
                if !research && content.starts_with("附件") {
                    report.warn(
                        number,
                        "MD-ATTACHMENT-TITLE-NUMBER",
                        "附件标题不要写“附件1”，程序自动编号；`#` 后直接写附件正式标题",
                    );
                }
            } else {
                if level > 5 {
                    report.error(
                        number,
                        "MD-HEADING-LEVEL",
                        format!("{level} 级标题不编号，最多用到 #####"),
                    );
                }
                if let Some(number_kind) = manual_number(content) {
                    let rule_id = if number_kind == ManualNumber::DigitSpace {
                        "MD-MANUAL-NUMBER-DIGIT"
                    } else {
                        "MD-MANUAL-NUMBER"
                    };
                    let preview: String = content.chars().take(8).collect();
                    report.error(
                        number,
                        rule_id,
                        format!("标题手写了编号「{preview}…」，程序会剥掉重编，请删去"),
                    );
                }
                if level > last_level + 1 && last_level >= 1 && level > 2 {
                    report.warn(
                        number,
                        "MD-HEADING-SKIP",
                        format!(
                            "标题跳级：上一个标题是 {last_level} 级 `#`，这里直接用了 {level} 级"
                        ),
                    );
                }
                if content.ends_with("。") && !research {
                    report.warn(number, "MD-HEADING-PERIOD", "标题末尾一般不加句号");
                }
            }
            if level == 1 {
                after_main_title = !in_attachment && titles_in_body == 1;
            }
            last_level = level;
            continue;
        }

        if is_hr_line(line) {
            report.error(number, "MD-HR-LINE", "不要写分隔线，版记横线由程序画");
        }
        if is_blockquote(line) && !research {
            report.warn(
                number,
                "MD-BLOCKQUOTE",
                r"公文没有引文、文框版式，引用块 `>` 按普通段落排；行首要写字面 `>` 时写 `\>`",
            );
        }
        if has_link(p, line) {
            report.warn(
                number,
                "MD-LINK",
                "公文不放超链接，`[文字](网址)` 会原样印出",
            );
        }
        if p.html_tag.is_match(line) {
            report.warn(number, "MD-HTML-TAG", "不要写 HTML 标签");
        }
        if line.contains("![") && !p.image_full.is_match(line) {
            report.error(
                number,
                "MD-IMAGE-LINE",
                "图片必须独占一行：`![图注](images/x.png)`",
            );
        }
        let raw_starts_ws = raw.starts_with(' ') || raw.starts_with('\t') || raw.starts_with('　');
        if raw_starts_ws && parse_list_item(line).is_none() {
            report.warn(
                number,
                "MD-LEADING-SPACE",
                "行首有空格或全角空格：程序自动首行缩进，不要手打",
            );
        }

        let list_item = parse_list_item(line).is_some();
        if !in_attachment && p.element_line.is_match(line) {
            report.error(
                number,
                "MD-ELEMENT-LINE",
                "疑似版头 / 版记要素，这些在程序表单里填，不写进正文",
            );
        }
        if p.attachment_summary.is_match(line) {
            has_attachment_summary = Some(number);
        }

        if approval && !in_attachment && list_item {
            report.error(
                number,
                "MD-LIST-APPROVAL",
                "呈批件不得使用列表，段内枚举写成“一是……；二是……。”",
            );
        }
        if minutes && !in_attachment {
            if list_item {
                report.error(
                    number,
                    "MD-LIST-MINUTES",
                    "会议纪要不用列表，段内枚举写成“一是……。二是……。”",
                );
            }
            if p.minutes_line.is_match(line) {
                report.error(
                    number,
                    "MD-MINUTES-LINE",
                    "出席、列席、请假名单与分送、印发版记由程序按表单排，不写进正文",
                );
            }
        }
        if !research && p.formula.is_match(line) {
            report.warn(
                number,
                "MD-FORMULA",
                "公文文种不支持公式，`$` 按普通字符印出",
            );
        }
        if p.half_quote.is_match(line) {
            report.warn(number, "MD-HALF-QUOTE", "中文里用了半角引号，改用全角“”");
        }
        let date_line = p.quote_strip.replace_all(line, "");
        if slug != "research-report"
            && kind != TemplateKind::PhoneRecord
            && !in_attachment
            && !line.starts_with('>')
            && p.relative_date.is_match(&date_line)
        {
            report.warn(number, "MD-RELATIVE-DATE", "有相对日期（今天、下周等），请核对材料基准日期后明确日程或期限，不直接按导出当天换算");
        }
        if p.time_24h.is_match(line) {
            report.warn(number, "MD-TIME-24H", "24 小时制时间前不加“上午/下午”");
        }

        if line.starts_with('|') {
            continue;
        }
        if research {
            for cap in p.anchor_inline.captures_iter(line) {
                anchors.insert(cap[1].to_string());
            }
            for cap in p.ref_inline.captures_iter(line) {
                refs.push((number, cap[1].to_string()));
            }
            if has_bare_footnote_ref(p, line) {
                report.warn(
                    number,
                    "MD-FOOTNOTE-SYNTAX",
                    "脚注要写成 `[^id]:(内容)`，只写 `[^id]` 会原样印出",
                );
            }
        } else if p.footnote_raw.is_match(line) {
            report.warn(
                number,
                "MD-FOOTNOTE",
                "公文文种不支持脚注，`[^id]` 会原样印出",
            );
        }
    }

    if fence.in_fence() {
        report.error(
            open_fence_line,
            "MD-FENCE-UNCLOSED",
            "代码围栏未闭合：请补上结束围栏标记，否则后续正文会被吞进代码块",
        );
    }

    if research {
        let mut first_defined: BTreeMap<String, usize> = BTreeMap::new();
        for (index, line) in stripped.iter().enumerate() {
            if let Some(cap) = p.anchor_at_end.captures(line) {
                let anchor = &cap[1];
                if let Some(prev) = first_defined.get(anchor) {
                    report.error(index + 1, "MD-ANCHOR-DUP", format!("锚点 {{#{anchor}}} 与第 {prev} 行重复，导出 PDF 会中止；改成不同的 id（可加 -2）"));
                } else {
                    first_defined.insert(anchor.to_string(), index + 1);
                }
            }
            for cap in p.anchor_inline.captures_iter(line) {
                anchors.insert(cap[1].to_string());
            }
        }
        for (number, reference) in &refs {
            if !anchors.contains(reference) {
                report.error(
                    *number,
                    "MD-REF-MISSING",
                    format!("交叉引用 {{@{reference}}} 找不到对应的锚点 {{#{reference}}}"),
                );
            }
        }
    }

    check_tables(&stripped, &mut report);

    if attachment_count > 0
        && let Some(summary_line) = has_attachment_summary
        && !research
    {
        report.error(
            summary_line,
            "MD-ATTACHMENT-SUMMARY",
            "已有附件区段，程序会按附件标题自动生成附件说明，不要手写",
        );
    }

    let mut section_is_body = true;
    let mut main_title: Option<String> = None;
    let mut own_lines: Vec<String> = Vec::new();
    for line in &stripped {
        if let Some(cap) = p.section_scope_marker.captures(line) {
            let name = cap[1].to_ascii_lowercase();
            section_is_body = name == "正文" || name == "body";
            continue;
        }
        if !section_is_body || line.starts_with('>') {
            continue;
        }
        if main_title.is_none() && line.starts_with("# ") {
            main_title = Some(line[2..].trim().to_string());
        } else if !line.starts_with('#') {
            own_lines.push(p.quote_strip.replace_all(line, "").into_owned());
        }
    }
    if approval
        && let Some(title) = &main_title
        && title.ends_with("请示")
        && !own_lines.iter().any(|line| p.closing_line.is_match(line))
    {
        report.warn(
            0,
            "MD-REQUEST-CLOSING",
            "请示缺少请求性结语，请核对是否需要“妥否，请批示”等结语；报告不加",
        );
    }

    if kind == TemplateKind::MeetingAgenda {
        check_agenda(&nonblank, &mut report);
    }

    if !research {
        for (date_no, date_line) in nonblank.iter().rev().take(3).rev() {
            if p.date_only.is_match(date_line) {
                report.error(
                    *date_no,
                    "MD-DATE-LINE",
                    "文末不要手写成文日期，由程序按要素生成",
                );
            }
        }
    }

    report.items.sort_by_key(|issue| issue.line);
    report.items
}

fn check_tables(lines: &[&str], report: &mut Issues) {
    let mut index = 0usize;
    let mut fence = FenceScan::new();
    while index < lines.len() {
        let line = lines[index];
        if fence.feed(line) {
            index += 1;
            continue;
        }
        if !is_table_row(line) {
            index += 1;
            continue;
        }
        let mut separator = index + 1;
        while separator < lines.len()
            && is_table_row(lines[separator])
            && !is_table_separator(lines[separator])
        {
            separator += 1;
        }
        if separator < lines.len() && is_table_separator(lines[separator]) {
            let width = table_cells(lines[separator]);
            for (header_index, header_line) in lines.iter().enumerate().take(separator).skip(index)
            {
                if table_cells(header_line) != width {
                    report.error(
                        header_index + 1,
                        "MD-TABLE-HEADER-WIDTH",
                        "表头列数与分隔行不一致",
                    );
                }
            }
            index = separator + 1;
            while index < lines.len() && is_table_row(lines[index]) {
                let cells = table_cells(lines[index]);
                if cells > width {
                    report.error(
                        index + 1,
                        "MD-TABLE-COLUMNS",
                        format!("这一行有 {cells} 格，多于表头的 {width} 列"),
                    );
                }
                index += 1;
            }
            continue;
        }
        let start = index;
        while index < lines.len() && is_table_row(lines[index]) {
            index += 1;
        }
        let rows = index - start;
        let following = lines.get(index).copied().unwrap_or("");
        if rows >= 2 || looks_like_separator(following) {
            report.error(
                start + 1,
                "MD-TABLE-SEPARATOR",
                "这一组含 `|` 的行不构成合格表格：表头各行之后必须紧跟 `| --- | --- |`（每格至少 3 个短横、格数与表头一致），否则整张表按正文印出",
            );
        } else {
            report.warn(
                start + 1,
                "MD-TABLE-NO-SEPARATOR",
                "这一行含 `|` 却没有分隔行，不构成表格，会按正文印出；正文里要写字面的 `|` 请避开",
            );
        }
    }
}

fn check_agenda(nonblank: &[(usize, &str)], report: &mut Issues) {
    let mut main_nonblank: Vec<(usize, &str)> = Vec::new();
    for item in nonblank {
        if is_agenda_attachment_marker(item.1) {
            break;
        }
        main_nonblank.push(*item);
    }
    let body: Vec<&str> = main_nonblank.iter().map(|(_, line)| *line).collect();
    let expected = ["一、时间地点：", "二、参加人员：", "三、研讨内容："];
    let mut positions: Vec<Option<usize>> = Vec::new();
    for label in expected {
        let found = body.iter().position(|line| line.starts_with(label));
        if found.is_none() {
            report.error(
                0,
                "MD-AGENDA-ROW-MISSING",
                format!("会议议程缺少固定行“{label}”"),
            );
        }
        positions.push(found);
    }
    if positions.iter().all(Option::is_some) {
        let mut order: Vec<usize> = positions.iter().map(|p| p.unwrap()).collect();
        let original = order.clone();
        order.sort_unstable();
        if order != original {
            report.error(
                0,
                "MD-AGENDA-ORDER",
                "“一、时间地点”“二、参加人员”“三、研讨内容”顺序不能变",
            );
        }
    }
    for (number, line) in main_nonblank.iter().skip(1) {
        if line.starts_with('#') {
            report.error(
                *number,
                "MD-AGENDA-HEADING",
                "会议议程除第一行标题外不用 `#` 标题",
            );
        }
        if line.starts_with("- ") || line.starts_with("* ") || line.starts_with('|') {
            report.error(
                *number,
                "MD-AGENDA-LIST-TABLE",
                "会议议程不用项目符号或表格，议程用 1. 2. 3. 编号",
            );
        }
    }
    if let Some(Some(pos)) = positions.get(2).copied() {
        let items = &body[pos + 1..];
        let agenda_re = &patterns().agenda_item;
        if items.iter().any(|line| !agenda_re.is_match(line)) {
            report.error(
                0,
                "MD-AGENDA-EXTRA",
                "“三、研讨内容：”之后只能是 1. 2. 3. 议程项，不加其他段落",
            );
        }
        for (i, line) in items.iter().enumerate() {
            if !agenda_re.is_match(line) {
                continue;
            }
            let last = i == items.len() - 1;
            let trimmed = line.trim_end_matches('】');
            if last && !trimmed.ends_with('。') {
                report.warn(0, "MD-AGENDA-LAST-PUNCT", "最后一项议程以句号结尾");
            }
            if !last && !trimmed.ends_with('；') {
                let preview: String = trimmed.chars().take(12).collect();
                report.warn(
                    0,
                    "MD-AGENDA-ITEM-PUNCT",
                    format!("非末项议程以分号结尾：{preview}…"),
                );
            }
        }
    }
}

/// Python 规则生成块：序列化 Rust 单一事实源里的纯数据表（正则文本、标记集合、`rule_id` 目录）。
#[cfg(test)]
pub(crate) fn python_rules_block() -> String {
    fn py_str(value: &str) -> String {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        for ch in value.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                ch if ch.is_control() => {
                    out.push_str(&format!("\\u{:04x}", ch as u32));
                }
                ch => out.push(ch),
            }
        }
        out.push('"');
        out
    }

    // 与 markdown_syntax::MANUAL_PATTERNS 同 10 条、同顺序（索引 7 与 9 被 Python 单独编译）。
    const MANUAL_PATTERNS_PY: [&str; 10] = [
        r"^附录\s*[A-Za-z0-9]+(?:[.\-][A-Za-z0-9]+)*\s*[、.．:：]?\s*",
        r"^(?i:appendix)\s*[A-Za-z0-9]+(?:[.\-][A-Za-z0-9]+)*\s*[、.．:：]?\s*",
        r"^第[一二三四五六七八九十百零\d]+(?:[章节条]|部分)\s*[、.．]?\s*",
        r"^[（(][一二三四五六七八九十百零]+[）)]\s*[、.．]?\s*",
        r"^[一二三四五六七八九十百零]+[、,.．]\s*",
        r"^[（(]\d+[）)]\s*[、.．]?\s*",
        r"^\(\d+\)\s*[、.．]?\s*",
        r"^\d+(?:\.\d+)+[.．]?\s*",
        r"^\d+[.．、]\s+",
        r"^\d{1,3}\s+",
    ];
    const DECIMAL_TAILS_PY: [&str; 8] = [
        "个百分点",
        "百分点",
        "千分点",
        "个基点",
        "亿元",
        "万元",
        "元",
        "倍",
    ];

    let mut out = String::from("# BEGIN GENERATED RULES\n");
    out.push_str("MANUAL_NUMBER_PATTERNS = (\n");
    for pattern in MANUAL_PATTERNS_PY {
        out.push_str(&format!("    {},\n", py_str(pattern)));
    }
    out.push_str(")\n");
    out.push_str("DECIMAL_TAILS = (\n");
    for tail in DECIMAL_TAILS_PY {
        out.push_str(&format!("    {},\n", py_str(tail)));
    }
    out.push_str(")\n");
    out.push_str("OFFICIAL_MARKERS = frozenset({\n");
    for marker in crate::markdown_syntax::OFFICIAL_MARKERS {
        out.push_str(&format!("    {},\n", py_str(marker)));
    }
    out.push_str("})\n");
    out.push_str("RESEARCH_MARKERS = frozenset({\n");
    for marker in RESEARCH_MARKERS {
        out.push_str(&format!("    {},\n", py_str(marker)));
    }
    out.push_str("})\n");
    out.push_str("RULE_IDS = frozenset({\n");
    for spec in RULE_CATALOG {
        out.push_str(&format!("    {},\n", py_str(spec.rule_id)));
    }
    out.push_str("})\n");
    out.push_str("# END GENERATED RULES\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    struct GoldenCase {
        name: String,
        kind: String,
        text: String,
        expect: Vec<ExpectedItem>,
        #[serde(default)]
        forbid_rule_ids: Vec<String>,
        #[serde(default)]
        exact: bool,
    }

    #[derive(Debug, Deserialize, Clone, PartialEq, Eq, PartialOrd, Ord)]
    struct ExpectedItem {
        rule_id: String,
        level: ExpectedLevel,
        line: usize,
    }

    #[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum ExpectedLevel {
        #[serde(rename = "ERROR")]
        Error,
        #[serde(rename = "WARN")]
        Warn,
    }

    fn kind_from_slug(slug: &str) -> TemplateKind {
        match slug {
            "official-letter" => TemplateKind::OfficialLetter,
            "phone-notice" => TemplateKind::PhoneNotice,
            "phone-record" => TemplateKind::PhoneRecord,
            "plain-document" => TemplateKind::PlainDocument,
            "meeting-agenda" => TemplateKind::MeetingAgenda,
            "meeting-minutes" => TemplateKind::MeetingMinutes,
            "white-paper" => TemplateKind::WhitePaper,
            "red-head-approval" => TemplateKind::RedHeadApproval,
            "research-report" => TemplateKind::ResearchReport,
            other => panic!("未知文种 slug：{other}"),
        }
    }

    fn load_cases() -> Vec<GoldenCase> {
        serde_json::from_str(include_str!("../tests/fixtures/markdown-check/cases.json"))
            .expect("cases.json 必须是 GoldenCase JSON 数组")
    }

    fn issue_key(issue: &MarkdownIssue) -> (String, ExpectedLevel, usize) {
        let level = match issue.level {
            CheckLevel::Error => ExpectedLevel::Error,
            CheckLevel::Warn => ExpectedLevel::Warn,
        };
        (issue.rule_id.to_string(), level, issue.line.unwrap_or(0))
    }

    fn expected_key(item: &ExpectedItem) -> (String, ExpectedLevel, usize) {
        (item.rule_id.clone(), item.level, item.line)
    }

    fn sorted_keys<I: IntoIterator<Item = (String, ExpectedLevel, usize)>>(
        iter: I,
    ) -> Vec<(String, ExpectedLevel, usize)> {
        let mut vec: Vec<_> = iter.into_iter().collect();
        vec.sort();
        vec
    }

    use std::path::{Path, PathBuf};

    fn python_script_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("skills/gongwen-markdown/scripts/check_gongwen_md.py")
    }

    #[test]
    fn markdown_check_rule_catalog_is_49_unique_and_sorted() {
        assert_eq!(RULE_CATALOG.len(), 49);
        let mut seen = BTreeSet::new();
        for pair in RULE_CATALOG.windows(2) {
            assert!(
                pair[0].rule_id < pair[1].rule_id,
                "RULE_CATALOG 必须按字典序排列"
            );
        }
        for spec in RULE_CATALOG {
            assert!(spec.rule_id.starts_with("MD-"), "{}", spec.rule_id);
            assert!(seen.insert(spec.rule_id), "重复 rule_id：{}", spec.rule_id);
            if spec.export_risk {
                assert_eq!(
                    spec.level,
                    CheckLevel::Error,
                    "export_risk 只标 ERROR：{}",
                    spec.rule_id
                );
            }
        }
        assert_eq!(
            RULE_CATALOG.iter().filter(|s| s.export_risk).count(),
            2,
            "export_risk 只含 MD-TABLE-COLUMNS 与 MD-FENCE-UNCLOSED"
        );
    }

    #[test]
    fn markdown_check_kind_slug_matches_python_kinds() {
        let py = include_str!("../skills/gongwen-markdown/scripts/check_gongwen_md.py");
        let start = py.find("KINDS = {").expect("KINDS 存在");
        let rest = &py[start..];
        let end = rest.find('}').map(|i| start + i).unwrap();
        let mut py_slugs: Vec<&str> = py[start..end]
            .lines()
            .filter_map(|line| line.trim().strip_prefix('"'))
            .map(|rest| rest.split('"').next().unwrap())
            .collect();
        py_slugs.sort_unstable();

        let mut rust_slugs: Vec<&str> = TemplateKind::ALL
            .into_iter()
            .map(|kind| kind.spec().slug)
            .collect();
        rust_slugs.sort_unstable();
        assert_eq!(rust_slugs.len(), 9);
        assert_eq!(
            rust_slugs, py_slugs,
            "TemplateKind slug 必须与 Python KINDS 键一致"
        );
    }

    #[test]
    fn markdown_check_golden_cases_and_full_rule_coverage() {
        let cases = load_cases();
        assert!(
            cases.len() >= 45,
            "golden 用例数应不少于 45，当前 {}",
            cases.len()
        );
        let mut covered = BTreeSet::new();
        for case in &cases {
            let kind = kind_from_slug(&case.kind);
            let issues = check_markdown(&case.text, kind);
            for issue in &issues {
                assert!(
                    RULE_CATALOG.iter().any(|s| s.rule_id == issue.rule_id),
                    "用例 {} 出现目录外 rule_id：{}",
                    case.name,
                    issue.rule_id
                );
                let spec = RULE_CATALOG
                    .iter()
                    .find(|s| s.rule_id == issue.rule_id)
                    .unwrap();
                assert_eq!(
                    issue.level, spec.level,
                    "用例 {} 规则等级与目录不符：{}",
                    case.name, issue.rule_id
                );
                covered.insert(issue.rule_id);
            }
            for want in &case.expect {
                let level = match want.level {
                    ExpectedLevel::Error => CheckLevel::Error,
                    ExpectedLevel::Warn => CheckLevel::Warn,
                };
                let line = if want.line == 0 {
                    None
                } else {
                    Some(want.line)
                };
                assert!(
                    issues
                        .iter()
                        .any(|i| i.rule_id == want.rule_id && i.level == level && i.line == line),
                    "用例 {} 缺少期望项 {:?}；实际输出：\n{:#?}",
                    case.name,
                    want,
                    issues.iter().map(issue_key).collect::<Vec<_>>()
                );
            }
            for forbid in &case.forbid_rule_ids {
                assert!(
                    !issues.iter().any(|i| i.rule_id == forbid),
                    "用例 {} 不应出现 rule_id {}，实际：\n{:#?}",
                    case.name,
                    forbid,
                    issues
                );
            }
            if case.exact {
                let got = sorted_keys(issues.iter().map(issue_key));
                let want = sorted_keys(case.expect.iter().map(expected_key));
                assert_eq!(
                    got, want,
                    "用例 {}（{}）输出与 golden 精确集合不一致",
                    case.name, case.kind
                );
            }
        }
        let catalog_ids: BTreeSet<&'static str> = RULE_CATALOG.iter().map(|s| s.rule_id).collect();
        assert_eq!(
            covered,
            catalog_ids,
            "golden 语料未覆盖全部 49 个规则；未命中：{:?}",
            catalog_ids.difference(&covered).collect::<Vec<_>>()
        );
    }

    #[test]
    fn markdown_check_export_risk_warnings_works() {
        let wide = "# 关于××的函\n\n甲 | 乙\n--- | ---\n1 | 2 | 3\n";
        let warns = export_risk_warnings(wide, TemplateKind::OfficialLetter);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("多于表头"));
        let checks = export_risk_checks(wide, TemplateKind::OfficialLetter);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].level, PlatformCheckLevel::MustFix);
        assert!(checks[0].rule.starts_with("MD-"), "保留稳定规则 id");
        assert!(checks[0].line.is_some(), "保留行号供统一审校定位");
        let unclosed = "# 函\n\n```mermaid\nflowchart LR\n";
        let fence_warns = export_risk_warnings(unclosed, TemplateKind::OfficialLetter);
        assert_eq!(fence_warns.len(), 1);
        assert!(fence_warns[0].contains("代码围栏未闭合"));

        let normal = "# 关于××的函\n\n| 甲 | 乙 |\n| --- | --- |\n| 1 | 2 |\n\n正文。\n";
        assert!(export_risk_warnings(normal, TemplateKind::OfficialLetter).is_empty());

        // 表头宽度问题不属于 export_risk；多列表头在数据行不超宽时不误报。
        let header_bad = "# 函\n\n| 甲 | 乙 |\n| --- | --- | --- |\n| 1 | 2 | 3 |\n";
        let header_issues = check_markdown(header_bad, TemplateKind::OfficialLetter);
        assert!(
            header_issues
                .iter()
                .any(|i| i.rule_id == "MD-TABLE-HEADER-WIDTH")
        );

        // 排序与 message 透传一致性
        let both = "# 函\n\n```\n正文\n\n甲 | 乙\n--- | ---\n1 | 2 | 3\n";
        let both_risk = export_risk_warnings(both, TemplateKind::OfficialLetter);
        assert!(!both_risk.is_empty());
    }

    #[test]
    fn markdown_check_python_rules_block_has_no_drift() {
        let py = include_str!("../skills/gongwen-markdown/scripts/check_gongwen_md.py");
        let block = python_rules_block();
        assert!(
            py.contains(&block),
            "Python 生成块与 Rust 不一致：请运行 `GONGWEN_WRITE_MARKDOWN_RULES=1 cargo test --locked --bin gongwen-assistant write_python_rules_block -- --ignored` 同步"
        );
        assert_eq!(py.matches("# BEGIN GENERATED RULES").count(), 1);
        assert_eq!(py.matches("# END GENERATED RULES").count(), 1);
    }

    #[test]
    fn markdown_check_manual_patterns_text_matches_manual_number() {
        // 抽查 10 条正则文本与 markdown_syntax::manual_number 的语义一致性
        assert!(python_rules_block().contains("MANUAL_NUMBER_PATTERNS = (\n"));
        let probes = [
            ("附录A 说明", Some(false)),
            ("Appendix B 说明", Some(false)),
            ("第一章 总则", Some(false)),
            ("（一）事项", Some(false)),
            ("一、事项", Some(false)),
            ("（1）事项", Some(false)),
            ("(1) 事项", Some(false)),
            ("1.2 增长", Some(false)),
            ("1. 事项", Some(false)),
            ("3 事项", Some(true)),
            ("3.2个百分点", None),
            ("2027 年度", None),
        ];
        for (probe, want) in probes {
            let got = manual_number(probe).map(|k| k == ManualNumber::DigitSpace);
            assert_eq!(got, want, "探针 {probe}");
        }
    }

    #[test]
    #[ignore = "需要写回 Python 文件，且必须显式设置 GONGWEN_WRITE_MARKDOWN_RULES=1"]
    fn write_python_rules_block() {
        if std::env::var("GONGWEN_WRITE_MARKDOWN_RULES")
            .ok()
            .as_deref()
            != Some("1")
        {
            println!("跳过写回：需同时设置 --ignored 与 GONGWEN_WRITE_MARKDOWN_RULES=1");
            return;
        }
        let path = python_script_path();
        let source = std::fs::read_to_string(&path).expect("读取 Python 自检脚本失败");
        let begin_marker = "# BEGIN GENERATED RULES";
        let end_marker = "# END GENERATED RULES";
        let start = source
            .find(begin_marker)
            .expect("缺少 BEGIN GENERATED RULES 标记");
        let end = source
            .find(end_marker)
            .expect("缺少 END GENERATED RULES 标记")
            + end_marker.len();
        assert!(start < end);
        let block = python_rules_block();
        let new_block = block.trim_end_matches('\n');
        let mut updated = String::with_capacity(source.len() + new_block.len());
        updated.push_str(&source[..start]);
        updated.push_str(new_block);
        updated.push_str(&source[end..]);
        std::fs::write(&path, updated).expect("写回 Python 自检脚本失败");
        println!("已写回 {} 的生成块", path.display());
    }

    /// 差分白名单：仅在确有不可对齐差异时填写 `(用例名, 原因说明)`，默认必须为空（严格全等）。
    const DIFF_WHITELIST: &[(&str, &str)] = &[];

    #[test]
    #[ignore = "调用本机 python3 做双端差分，需手动 --ignored 运行"]
    fn markdown_check_python_diff() {
        use std::process::Command;
        let cases = load_cases();
        let script = python_script_path();
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let mut mismatches = Vec::new();

        for (index, case) in cases.iter().enumerate() {
            let tmp = std::env::temp_dir()
                .join(format!("gongwen-md-check-{}-{index}", std::process::id()));
            std::fs::create_dir_all(&tmp).expect("建临时目录失败");
            let file_path = tmp.join("case.md");
            std::fs::write(&file_path, &case.text).expect("写临时 md 失败");
            let output = Command::new("python3")
                .current_dir(manifest_dir)
                .arg(&script)
                .arg(&file_path)
                .arg("--kind")
                .arg(&case.kind)
                .arg("--json")
                .output()
                .expect("启动 python3 失败");
            let _ = std::fs::remove_dir_all(&tmp);

            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                !stderr.contains("Traceback"),
                "用例 {} Python 崩溃：\n{}\nstdout:\n{}",
                case.name,
                stderr,
                stdout
            );
            let value: serde_json::Value =
                serde_json::from_str(stdout.trim()).unwrap_or_else(|err| {
                    panic!(
                        "用例 {} Python stdout 不是合法 JSON（{err}）：\n{}",
                        case.name, stdout
                    )
                });
            let arr = value.as_array().expect("Python --json 必须输出数组");
            let mut py_items: Vec<(String, ExpectedLevel, usize)> = Vec::new();
            let mut py_messages: Vec<(String, usize, String)> = Vec::new();
            for item in arr {
                let rule_id = item["rule_id"].as_str().unwrap().to_string();
                assert!(
                    RULE_CATALOG.iter().any(|s| s.rule_id == rule_id),
                    "Python 返回目录外 rule_id：{rule_id}"
                );
                let level = match item["level"].as_str().unwrap() {
                    "ERROR" => ExpectedLevel::Error,
                    "WARN" => ExpectedLevel::Warn,
                    other => panic!("未知 level {other}"),
                };
                let line = item["line"].as_u64().unwrap() as usize;
                py_messages.push((
                    rule_id.clone(),
                    line,
                    item["message"].as_str().unwrap().to_string(),
                ));
                py_items.push((rule_id, level, line));
            }
            let py_sorted = sorted_keys(py_items);
            let rust_issues = check_markdown(&case.text, kind_from_slug(&case.kind));
            let rust_sorted = sorted_keys(rust_issues.iter().map(issue_key));
            if py_sorted != rust_sorted
                && !DIFF_WHITELIST.iter().any(|(name, _)| *name == case.name)
            {
                mismatches.push(format!(
                    "用例 {}（{}）(rule_id, level, line) 不一致：\n  Python：{:?}\n  Rust：{:?}",
                    case.name, case.kind, py_sorted, rust_sorted
                ));
                continue;
            }
            // 三元组一致时再核对 message 文案多重集合（None 行号映射回 0 后按行号稳定排序对齐）
            let mut py_msgs_sorted = py_messages.clone();
            py_msgs_sorted.sort();
            let mut rust_msgs: Vec<(String, usize, String)> = rust_issues
                .iter()
                .map(|i| {
                    (
                        i.rule_id.to_string(),
                        i.line.unwrap_or(0),
                        i.message.clone(),
                    )
                })
                .collect();
            rust_msgs.sort();
            assert_eq!(
                py_msgs_sorted, rust_msgs,
                "用例 {} message 文案不一致",
                case.name
            );
        }

        assert!(
            mismatches.is_empty(),
            "{} / {} 个用例存在非白名单差分（白名单共 {} 条）：\n{}",
            mismatches.len(),
            cases.len(),
            DIFF_WHITELIST.len(),
            mismatches.join("\n")
        );
    }

    #[test]
    fn markdown_check_python_rule_ids_count_via_static_block() {
        // 默认测试里静态校验生成块中的 RULE_IDS 数量与目录一致，不启动 Python。
        let block = python_rules_block();
        let start = block.find("RULE_IDS = frozenset({").unwrap();
        let rest = &block[start..];
        let end = rest.find("})").unwrap();
        let section = &rest[..end];
        let count = section
            .lines()
            .filter(|line| line.trim().starts_with('"'))
            .count();
        assert_eq!(count, RULE_CATALOG.len());
        let _ = CheckLevel::Warn.as_str();
    }

    #[test]
    fn skill_eval_rule_id_map_covers_all_catalog_rules() {
        // 评测脚本按 rule_id 归类失败模式；新增规则漏登记会退回中文子串兜底。
        let script = include_str!("../scripts/gongwen-skill-eval.py");
        let start = script.find("RULE_ID_TO_MODE = {").unwrap();
        let rest = &script[start..];
        let end = rest.find("\n}\n").unwrap();
        let block = &rest[..end];
        let eval_ids: std::collections::BTreeSet<&str> = block
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                let key = line.strip_prefix('"')?.split('"').next()?;
                line.contains("\": \"").then_some(key)
            })
            .collect();
        let catalog_ids: std::collections::BTreeSet<&str> =
            RULE_CATALOG.iter().map(|rule| rule.rule_id).collect();
        assert_eq!(
            eval_ids.len(),
            block.matches("\": \"").count(),
            "映射有重复键"
        );
        assert!(
            eval_ids == catalog_ids,
            "评测 RULE_ID_TO_MODE 与 RULE_CATALOG 不一致：缺少 {:?}，多出 {:?}",
            catalog_ids.difference(&eval_ids).collect::<Vec<_>>(),
            eval_ids.difference(&catalog_ids).collect::<Vec<_>>()
        );
        // 映射值必须是 MODE_LABELS 里的合法模式，避免汇总表索引 KeyError。
        let labels_start = script.find("MODE_LABELS = {").unwrap();
        let labels_rest = &script[labels_start..];
        let labels_block = &labels_rest[..labels_rest.find("\n}\n").unwrap()];
        for line in block.lines().filter(|line| line.contains("\": \"")) {
            let value = line
                .split("\": \"")
                .nth(1)
                .unwrap()
                .trim_end_matches(',')
                .trim_end_matches('"');
            assert!(
                labels_block.contains(&format!("\"{value}\":")),
                "未知评测模式：{value}"
            );
        }
    }
}
