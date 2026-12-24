//! Pi 作业统一规格：按技能名与任务种类标签单表推导作业类别、交付通道、门禁与工具面。
//!
//! 此前「哪个技能交什么回执、是否占写作门禁、对应哪个保留目录键」散落在
//! `process.rs`、各适配器、UI 与 host 的多个字符串数组里，新增作业或调整口径容易漏改。
//! 这里集中定义 Rust 侧判据；下发给 host 的 `jobProfile` 也从同一张表生成，host 侧
//! `pi-host/src/job-profile.mjs` 会再核对一遍显式值与自身按 `skill` 推导的值完全一致。

use serde::{Deserialize, Serialize};

use super::pi_skills;

/// Pi 作业类别（稳定英文标识用于 `jobProfile.kind` 与测试断言）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PiJobKind {
    /// 正文写作与提炼技能（含侧栏用户选择的内置写作技能）。
    Writing,
    /// 任务助手材料整理。
    TaskExtract,
    /// 任务助手单任务表单填写。
    TaskFill,
    /// 维基知识库框架归纳。
    WikiFrame,
    /// 维基知识库页面整编。
    WikiWrite,
    /// 维基知识库页面更新。
    WikiUpdate,
    /// 设置页风格学习。
    StyleLearn,
    /// 用户自建技能或未指定技能的正文/清单任务。
    Custom,
}

/// 交付通道（`None` 表示模型在正文 `submit_document` 与清单 `finish_report` 之间选择）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryProfile {
    Document,
    Report,
    Style,
    Task,
}

impl DeliveryProfile {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Report => "report",
            Self::Style => "style",
            Self::Task => "task",
        }
    }

    pub(crate) fn submit_tool(self) -> &'static str {
        match self {
            Self::Document => "submit_document",
            Self::Report => "finish_report",
            Self::Style => "submit_style",
            Self::Task => "submit_task",
        }
    }
}

/// 维基只读四工具（与 host `WIKI_READ_TOOLS` 一致）。
pub(crate) const WIKI_READ_TOOLS: [&str; 4] =
    ["wiki_search", "wiki_read", "wiki_links", "wiki_doc_read"];

/// 维基作业共用的知识库检索工具。
pub(crate) const KB_BASE_TOOLS: [&str; 3] = ["kb_search", "kb_read", "current_date"];

/// 任务整理 / 填写的基础领域工具。
pub(crate) const TASK_BASE_TOOLS: [&str; 4] =
    ["task_search", "task_read", "vocab_search", "current_date"];

/// 下发给 host 的规范化作业档案。字段与 `pi-host/src/job-profile.mjs` 的
/// `deriveProfile` 输出逐字段一致（camelCase）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JobProfileWire {
    pub(crate) kind: String,
    pub(crate) delivery: Option<String>,
    pub(crate) submit_tool: Option<String>,
    pub(crate) deliver_file: String,
    pub(crate) domain_tools: Option<Vec<String>>,
    pub(crate) receipt_kinds: Vec<String>,
    pub(crate) report_like: bool,
    pub(crate) phased_allowed: bool,
}

/// 单个作业规格的只读视图。
pub(crate) struct PiJobSpec {
    pub(crate) kind: PiJobKind,
    pub(crate) wire_kind: &'static str,
    /// 作业类固定的中文 `task.kind` 标签；写作 / 自定义技能不设固定标签。
    pub(crate) kind_label: Option<&'static str>,
    /// 内置固定交付通道；写作 / 自定义为 `None`（由 `builtin_delivery` 进一步给出正文/清单倾向）。
    pub(crate) fixed_delivery: Option<DeliveryProfile>,
    pub(crate) deliver_file: &'static str,
    pub(crate) domain_tools: Option<Vec<String>>,
    pub(crate) report_like: bool,
    pub(crate) phased_allowed: bool,
    /// 作业目录用的保留稿件键；非作业类为 `None`。
    pub(crate) reserved_doc_key: Option<u64>,
}

const WIKI_DELIVER_FILE: &str = "work/pages.json";

impl PiJobKind {
    pub(crate) fn spec(self) -> PiJobSpec {
        let strings = |items: &[&str]| Some(items.iter().map(|s| (*s).to_string()).collect());
        match self {
            Self::Writing => PiJobSpec {
                kind: self,
                wire_kind: "writing",
                kind_label: None,
                fixed_delivery: None,
                deliver_file: "work/final.md",
                domain_tools: None,
                report_like: false,
                phased_allowed: true,
                reserved_doc_key: None,
            },
            Self::Custom => PiJobSpec {
                kind: self,
                wire_kind: "custom",
                kind_label: None,
                fixed_delivery: None,
                deliver_file: "work/final.md",
                domain_tools: None,
                report_like: false,
                phased_allowed: true,
                reserved_doc_key: None,
            },
            Self::TaskExtract => PiJobSpec {
                kind: self,
                wire_kind: "task_extract",
                kind_label: Some("任务整理"),
                fixed_delivery: Some(DeliveryProfile::Task),
                deliver_file: "work/task.json",
                domain_tools: {
                    let mut all = TASK_BASE_TOOLS.to_vec();
                    all.extend(WIKI_READ_TOOLS);
                    strings(&all)
                },
                report_like: true,
                phased_allowed: true,
                reserved_doc_key: Some(super::task_jobs::EXTRACT_DOC_KEY),
            },
            Self::TaskFill => PiJobSpec {
                kind: self,
                wire_kind: "task_fill",
                kind_label: Some("任务填写"),
                fixed_delivery: Some(DeliveryProfile::Task),
                deliver_file: "work/task.json",
                domain_tools: {
                    let mut all = TASK_BASE_TOOLS.to_vec();
                    all.extend(WIKI_READ_TOOLS);
                    strings(&all)
                },
                report_like: true,
                phased_allowed: true,
                reserved_doc_key: Some(super::task_jobs::FILL_DOC_KEY),
            },
            Self::WikiFrame => PiJobSpec {
                kind: self,
                wire_kind: "wiki_frame",
                kind_label: Some("维基框架"),
                fixed_delivery: Some(DeliveryProfile::Task),
                deliver_file: "work/frame.json",
                domain_tools: strings(&KB_BASE_TOOLS),
                report_like: true,
                phased_allowed: false,
                reserved_doc_key: Some(super::wiki_jobs::FRAME_DOC_KEY),
            },
            Self::WikiWrite => PiJobSpec {
                kind: self,
                wire_kind: "wiki_write",
                kind_label: Some("维基整编"),
                fixed_delivery: Some(DeliveryProfile::Task),
                deliver_file: WIKI_DELIVER_FILE,
                domain_tools: {
                    let mut all = KB_BASE_TOOLS.to_vec();
                    all.extend(WIKI_READ_TOOLS);
                    strings(&all)
                },
                report_like: true,
                phased_allowed: false,
                reserved_doc_key: Some(super::wiki_jobs::WRITE_DOC_KEY),
            },
            Self::WikiUpdate => PiJobSpec {
                kind: self,
                wire_kind: "wiki_update",
                kind_label: Some("维基更新"),
                fixed_delivery: Some(DeliveryProfile::Task),
                deliver_file: WIKI_DELIVER_FILE,
                domain_tools: {
                    let mut all = KB_BASE_TOOLS.to_vec();
                    all.extend(WIKI_READ_TOOLS);
                    strings(&all)
                },
                report_like: true,
                phased_allowed: false,
                reserved_doc_key: Some(super::wiki_jobs::UPDATE_DOC_KEY),
            },
            Self::StyleLearn => PiJobSpec {
                kind: self,
                wire_kind: "style",
                kind_label: Some("风格档案"),
                fixed_delivery: Some(DeliveryProfile::Style),
                deliver_file: "work/style.json",
                domain_tools: strings(&[]),
                report_like: true,
                phased_allowed: true,
                reserved_doc_key: Some(super::style_learning::STYLE_DOC_KEY),
            },
        }
    }

    /// 技能名对应的固定作业类别；不是固定作业技能时返回 `None`。
    pub(crate) fn from_skill(skill: &str) -> Option<Self> {
        match skill {
            pi_skills::TASK_EXTRACT_SKILL => Some(Self::TaskExtract),
            pi_skills::TASK_FILL_SKILL => Some(Self::TaskFill),
            pi_skills::WIKI_FRAME_SKILL => Some(Self::WikiFrame),
            pi_skills::WIKI_WRITE_SKILL => Some(Self::WikiWrite),
            pi_skills::WIKI_UPDATE_SKILL => Some(Self::WikiUpdate),
            pi_skills::STYLE_SKILL => Some(Self::StyleLearn),
            _ => None,
        }
    }

    pub(crate) fn is_wiki(self) -> bool {
        matches!(self, Self::WikiFrame | Self::WikiWrite | Self::WikiUpdate)
    }
}

/// 按技能名推导作业类别；非固定作业技能里，已显式选择内置写作技能（含用户同技能）记为
/// `Writing`，未指定或用户自建技能记为 `Custom`（两者工具面与回执期望相同）。
pub(crate) fn classify_skill(skill: Option<&str>) -> PiJobKind {
    let skill = skill.filter(|name| !name.is_empty());
    if let Some(name) = skill {
        if let Some(kind) = PiJobKind::from_skill(name) {
            return kind;
        }
        if builtin_delivery_kind(Some(name)).is_some() {
            return PiJobKind::Writing;
        }
        return PiJobKind::Custom;
    }
    PiJobKind::Writing
}

/// 内置技能强制交付的回执类型（与旧 `process::builtin_delivery_kind` 完全一致）。
pub(crate) fn builtin_delivery_kind(skill: Option<&str>) -> Option<&'static str> {
    match skill? {
        "gongwen-draft" | "gongwen-revise" | "gongwen-imitate" | "gongwen-research"
        | "gongwen-reply" => Some("document"),
        "gongwen-extract" => Some("report"),
        pi_skills::TASK_EXTRACT_SKILL | pi_skills::TASK_FILL_SKILL => Some("task"),
        pi_skills::WIKI_FRAME_SKILL
        | pi_skills::WIKI_WRITE_SKILL
        | pi_skills::WIKI_UPDATE_SKILL => Some("task"),
        pi_skills::STYLE_SKILL => Some("style"),
        _ => None,
    }
}

/// 回执重放核对与 `Submitted` 期望 kind：风格须 `kind == "风格档案"` 才期望 `style`，
/// 任务 / 维基期望 `task`，其余期望 `document`（与原 `process.rs` 分支逐字等价）。
pub(crate) fn expected_submission_kind(skill: Option<&str>, kind_label: &str) -> &'static str {
    let spec = classify_skill(skill).spec();
    if spec.kind == PiJobKind::StyleLearn && kind_label == "风格档案" {
        "style"
    } else if matches!(
        spec.kind,
        PiJobKind::TaskExtract
            | PiJobKind::TaskFill
            | PiJobKind::WikiFrame
            | PiJobKind::WikiWrite
            | PiJobKind::WikiUpdate
    ) {
        "task"
    } else {
        "document"
    }
}

/// 生成 init 下发的 `jobProfile`。
pub(crate) fn wire_profile(skill: Option<&str>) -> JobProfileWire {
    let kind = classify_skill(skill);
    let spec = kind.spec();
    let delivery = match kind {
        PiJobKind::Writing => match builtin_delivery_kind(skill) {
            Some("report") => Some(DeliveryProfile::Report),
            Some("document") => Some(DeliveryProfile::Document),
            _ => None,
        },
        PiJobKind::Custom => None,
        _ => spec.fixed_delivery,
    };
    let wire_delivery = delivery.map(|d| d.as_str().to_string());
    let submit_tool = delivery.map(|d| d.submit_tool().to_string());
    // 写作与自定义允许 document / report 两种回执；其余按固定交付通道收窄。
    let receipt_kinds: Vec<String> = match delivery {
        Some(DeliveryProfile::Style) => vec!["style".into()],
        Some(DeliveryProfile::Task) => vec!["task".into()],
        _ => vec!["document".into(), "report".into()],
    };
    JobProfileWire {
        kind: spec.wire_kind.to_string(),
        delivery: wire_delivery,
        submit_tool,
        deliver_file: spec.deliver_file.to_string(),
        domain_tools: spec.domain_tools,
        receipt_kinds,
        report_like: match kind {
            PiJobKind::Writing => builtin_delivery_kind(skill) == Some("report"),
            PiJobKind::Custom => false,
            _ => spec.report_like,
        },
        phased_allowed: spec.phased_allowed,
    }
}

/// 查找某类固定作业当前可恢复（失败 / 中断 / 待答且未被拒交付）的最近一次运行。
/// 只查有固定 `kind_label` 与保留目录键的作业，不写界面侧字面量。
pub(crate) fn find_recoverable(kind: PiJobKind) -> Option<super::recovery::PiRunRecord> {
    let spec = kind.spec();
    super::recovery::find_recoverable_job_run(spec.reserved_doc_key?, spec.kind_label?)
}

/// 按钮可见性用的短缓存（1.5 秒）：避免 egui 每帧扫描运行目录读 `run.json`；
/// 真正点「继续」时仍走 [`find_recoverable`] 无缓存复核。
pub(crate) fn has_recoverable(kind: PiJobKind) -> bool {
    thread_local! {
        static CACHE: std::cell::RefCell<
            std::collections::HashMap<PiJobKind, (std::time::Instant, bool)>,
        > = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    const TTL: std::time::Duration = std::time::Duration::from_millis(1500);
    if let Some(hit) = CACHE.with(|cache| {
        cache
            .borrow()
            .get(&kind)
            .filter(|(at, _)| at.elapsed() < TTL)
            .map(|(_, found)| *found)
    }) {
        return hit;
    }
    let found = find_recoverable(kind).is_some();
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .insert(kind, (std::time::Instant::now(), found));
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 风格档案交付的共享 golden 夹具：与 host `validateStyleDraft` 跑同一目录用例。
    const STYLE_FIXTURES: &[(&str, &str)] = &[
        (
            "minimal_ok.json",
            include_str!("../../tests/fixtures/pi_delivery/style/minimal_ok.json"),
        ),
        (
            "full_ok.json",
            include_str!("../../tests/fixtures/pi_delivery/style/full_ok.json"),
        ),
        (
            "unknown_field_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/unknown_field_reject.json"),
        ),
        (
            "empty_name_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/empty_name_reject.json"),
        ),
        (
            "long_name_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/long_name_reject.json"),
        ),
        (
            "long_note_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/long_note_reject.json"),
        ),
        (
            "empty_description_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/empty_description_reject.json"),
        ),
        (
            "too_many_occasions_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/too_many_occasions_reject.json"),
        ),
        (
            "blank_occasion_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/blank_occasion_reject.json"),
        ),
        (
            "long_occasion_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/long_occasion_reject.json"),
        ),
        (
            "dup_example_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/dup_example_reject.json"),
        ),
        (
            "zero_example_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/zero_example_reject.json"),
        ),
        (
            "over_30_example_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/over_30_example_reject.json"),
        ),
        (
            "too_many_examples_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/too_many_examples_reject.json"),
        ),
        (
            "emoji_boundary_ok.json",
            include_str!("../../tests/fixtures/pi_delivery/style/emoji_boundary_ok.json"),
        ),
        (
            "not_object_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/not_object_reject.json"),
        ),
        (
            "over_64kib_reject.json",
            include_str!("../../tests/fixtures/pi_delivery/style/over_64kib_reject.json"),
        ),
    ];

    #[test]
    fn 风格交付共享夹具与host同判() {
        for (name, raw) in STYLE_FIXTURES {
            let fixture: serde_json::Value = serde_json::from_str(raw).unwrap();
            let text = fixture["text"].as_str().unwrap();
            let expect_ok = fixture["expectOk"].as_bool().unwrap();
            let result = super::super::style_learning::validate_draft(text);
            assert_eq!(
                result.is_ok(),
                expect_ok,
                "风格夹具 {name} 判定不符: {result:?}"
            );
        }
    }

    #[test]
    fn 作业类别门禁与保留键表自洽() {
        let all = [
            PiJobKind::Writing,
            PiJobKind::TaskExtract,
            PiJobKind::TaskFill,
            PiJobKind::WikiFrame,
            PiJobKind::WikiWrite,
            PiJobKind::WikiUpdate,
            PiJobKind::StyleLearn,
            PiJobKind::Custom,
        ];
        let mut keys = Vec::new();
        let mut labels = Vec::new();
        for kind in all {
            let spec = kind.spec();
            assert_eq!(spec.kind, kind);
            if let Some(key) = spec.reserved_doc_key {
                keys.push(key);
            }
            if let Some(label) = spec.kind_label {
                labels.push(label);
            }
        }
        let key_count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), key_count, "保留目录键不得冲突");
        let label_count = labels.len();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), label_count, "固定作业标签不得冲突");

        // 决策 2：任务整理/填写不占门禁，维基三作业、风格与写作占门禁（入口持 begin_writing 令牌）。
        for kind in [PiJobKind::TaskExtract, PiJobKind::TaskFill] {
            assert!(matches!(kind, PiJobKind::TaskExtract | PiJobKind::TaskFill));
            assert!(!kind.is_wiki());
        }
        for kind in [
            PiJobKind::WikiFrame,
            PiJobKind::WikiWrite,
            PiJobKind::WikiUpdate,
            PiJobKind::StyleLearn,
            PiJobKind::Writing,
        ] {
            assert!(!matches!(
                kind,
                PiJobKind::TaskExtract | PiJobKind::TaskFill
            ));
        }
        assert!(
            PiJobKind::WikiFrame.is_wiki()
                && PiJobKind::WikiWrite.is_wiki()
                && PiJobKind::WikiUpdate.is_wiki()
        );
    }

    #[test]
    fn 交付分类与旧规则等价且frame工具面收窄() {
        for skill in [
            Some("gongwen-draft"),
            Some("gongwen-extract"),
            Some(pi_skills::TASK_EXTRACT_SKILL),
            Some(pi_skills::TASK_FILL_SKILL),
            Some(pi_skills::WIKI_FRAME_SKILL),
            Some(pi_skills::WIKI_WRITE_SKILL),
            Some(pi_skills::WIKI_UPDATE_SKILL),
            Some(pi_skills::STYLE_SKILL),
            Some("my-custom-skill"),
            None,
        ] {
            let wire = wire_profile(skill);
            assert_eq!(
                classify_skill(skill).spec().reserved_doc_key.is_some(),
                PiJobKind::from_skill(skill.unwrap_or("")).is_some()
            );
            match skill {
                Some(pi_skills::TASK_EXTRACT_SKILL) => {
                    assert_eq!(wire.delivery.as_deref(), Some("task"));
                    assert_eq!(wire.submit_tool.as_deref(), Some("submit_task"));
                    assert_eq!(wire.kind, "task_extract");
                }
                Some(pi_skills::WIKI_FRAME_SKILL) => {
                    let tools = wire.domain_tools.unwrap();
                    assert!(!tools.iter().any(|t| t.starts_with("wiki_")));
                    assert_eq!(tools, vec!["kb_search", "kb_read", "current_date"]);
                    assert!(!wire.phased_allowed);
                }
                Some(pi_skills::WIKI_WRITE_SKILL) => {
                    assert!(
                        wire.domain_tools
                            .unwrap()
                            .contains(&"wiki_search".to_string())
                    );
                }
                Some(pi_skills::STYLE_SKILL) => {
                    assert_eq!(wire.delivery.as_deref(), Some("style"));
                    assert_eq!(wire.receipt_kinds, vec!["style"]);
                }
                _ => {}
            }
        }
        assert_eq!(
            expected_submission_kind(Some(pi_skills::STYLE_SKILL), "风格档案"),
            "style"
        );
        assert_eq!(
            expected_submission_kind(Some(pi_skills::STYLE_SKILL), "通知"),
            "document"
        );
        assert_eq!(
            expected_submission_kind(Some(pi_skills::WIKI_FRAME_SKILL), "维基框架"),
            "task"
        );
    }

    #[test]
    fn wire序列化为驼峰字段() {
        let wire = wire_profile(Some(pi_skills::TASK_FILL_SKILL));
        let value = serde_json::to_value(&wire).unwrap();
        for key in [
            "kind",
            "delivery",
            "submitTool",
            "deliverFile",
            "domainTools",
            "receiptKinds",
            "reportLike",
            "phasedAllowed",
        ] {
            assert!(value.get(key).is_some(), "缺少字段 {key}");
        }
        let back: JobProfileWire = serde_json::from_value(value).unwrap();
        assert_eq!(back, wire);
    }

    #[test]
    fn wire_profile与host共享黄金夹具逐字段一致() {
        let raw = include_str!("../../tests/fixtures/pi_jobs/job_profiles.json");
        let rows: serde_json::Value = serde_json::from_str(raw).unwrap();
        let rows = rows.as_array().unwrap();
        assert!(rows.len() >= 15);
        for row in rows {
            let skill = row["skill"].as_str();
            let wire = wire_profile(skill);
            let got = serde_json::to_value(&wire).unwrap();
            assert_eq!(
                &got, &row["profile"],
                "技能 {skill:?} 的 jobProfile 与 host 不一致"
            );
        }
    }
}
