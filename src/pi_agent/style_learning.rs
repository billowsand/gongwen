//! 设置页的风格学习适配：只组装样稿、启动现有Pi、验证风格文件，不另写模型循环。
use super::{
    MaterialRole, PiBridge, PiEvent, PiJob, PiMaterialInput, PiOutcome, PiRunLog, PiRunRecord,
    PiRuntime, PiTask, PiToolContext, PiWorkspace, pi_skills,
};
use crate::ai_services::references::RefSource;
use crate::ai_services::style::{self, Learned, Sample, StyleProfile, StyleSource};
use crate::models::{AppConfig, DraftInput, TemplateKind};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

/// 风格学习保留的工作区目录键（与稿件标签键及其它保留键区分）。
pub(crate) const STYLE_DOC_KEY: u64 = 0;
/// 风格学习运行记录里的固定 `kind` 标签。
const STYLE_KIND: &str = "风格档案";
const STYLE_CONTEXT_KIND: &str = "style_learn";
const TIMEOUT: Duration = Duration::from_secs(1800);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StyleDraft {
    name: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    occasions: Vec<String>,
    description: String,
    #[serde(default)]
    example_numbers: Vec<usize>,
}

pub(crate) fn validate_draft(content: &str) -> Result<StyleDraft, String> {
    if content.len() > 64 * 1024 {
        return Err("风格文件超过64 KiB。".into());
    }
    let draft: StyleDraft =
        serde_json::from_str(content).map_err(|e| format!("风格JSON格式不正确：{e}"))?;
    if draft.name.trim().is_empty()
        || draft.name.chars().count() > 40
        || draft.note.chars().count() > 500
        || draft.description.trim().is_empty()
        || draft.description.chars().count() > 12000
        || draft.occasions.len() > 8
        || draft
            .occasions
            .iter()
            .any(|s| s.trim().is_empty() || s.chars().count() > 60)
        || draft.example_numbers.len() > 5
        || draft.example_numbers.iter().any(|n| !(1..=30).contains(n))
        || draft
            .example_numbers
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != draft.example_numbers.len()
    {
        return Err("风格档案字段为空、超限或范例编号不合法。".into());
    }
    Ok(draft)
}

fn profile_from_draft(
    content: &str,
    samples: &[Sample],
    workspace: &str,
) -> Result<Learned, String> {
    let draft = validate_draft(content)?;
    let candidates = style::candidate_examples(samples);
    if draft.example_numbers.iter().any(|n| *n > candidates.len()) {
        return Err("风格范例编号不在本轮候选清单中。".into());
    }
    let examples = if draft.example_numbers.is_empty() {
        candidates.into_iter().take(3).collect()
    } else {
        draft
            .example_numbers
            .iter()
            .map(|n| candidates[n - 1].clone())
            .collect()
    };
    let mut kinds = Vec::new();
    for kind in samples.iter().filter_map(|sample| sample.kind) {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    Ok(Learned {
        profile: StyleProfile {
            name: draft.name,
            note: draft.note,
            occasions: draft.occasions,
            description: draft.description,
            stats: style::compute_stats(samples),
            examples,
            kinds,
            sources: samples
                .iter()
                .filter(|s| s.id > 0)
                .map(|s| StyleSource {
                    source: s.source,
                    id: s.id,
                    title: s.title.clone(),
                    hash: style::content_hash(&s.text),
                })
                .collect(),
            learned_at: crate::time_util::Local::now().to_rfc3339(),
            learning_workspace: workspace.into(),
            ..Default::default()
        },
        flagged: Vec::new(),
    })
}

/// 上传样稿只保留在Pi工作区，不自动导入知识库。旧工作区和材料哈希都验证后才读。
pub(crate) fn uploaded_samples(label: &str) -> Result<Vec<Sample>, String> {
    if label.is_empty() {
        return Ok(Vec::new());
    }
    let workspace = PiWorkspace::reopen(super::resolve_workspace(label)?, label.into())?;
    let record = PiRunRecord::read_from(&workspace.run)?;
    record.check_materials(&workspace)?;
    if record.kind != "风格档案" || record.skill.as_deref() != Some(pi_skills::STYLE_SKILL) {
        return Err("该工作区不是风格学习的样稿快照。".into());
    }
    let metas = workspace.read_materials()?;
    let texts = workspace.read_material_texts()?;
    Ok(metas
        .into_iter()
        .zip(texts)
        .filter(|(meta, _)| meta.source == "上传样稿" && meta.role == MaterialRole::StyleSample)
        .map(|(_, material)| Sample {
            source: crate::ai_services::references::RefSource::Knowledge,
            id: 0,
            title: material.title,
            kind: None,
            text: material.text,
        })
        .collect())
}

pub(crate) fn learn(
    config: Arc<AppConfig>,
    samples: Vec<Sample>,
    cancel: Arc<AtomicBool>,
    mut on_phase: impl FnMut(String),
) -> Result<Learned, String> {
    if samples.is_empty()
        || samples.len() > style::MAX_SAMPLES
        || samples.iter().any(|s| s.text.trim().is_empty())
    {
        return Err("请选择1–10篇非空样稿。".into());
    }
    if samples.iter().any(|sample| sample.text.len() > 512 * 1024)
        || samples
            .iter()
            .map(|sample| sample.text.len())
            .sum::<usize>()
            > 4 * 1024 * 1024
    {
        return Err("样稿单篇超过512 KiB或合计超过4 MiB，请缩减材料。".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("风格学习已停止。".into());
    }
    let mut chat = config.pi_chat().map_err(|e| e.to_string())?;
    chat.timeout_seconds = chat.timeout_seconds.clamp(1, 3);
    crate::lmstudio::context::window(&chat);
    let model = crate::ai_panel::pi_job::pi_model(&chat)?;
    let runtime = PiRuntime::locate()?;
    let stats = style::compute_stats(&samples);
    let candidates = style::candidate_examples(&samples);
    let request = format!(
        "从本轮全部样稿学习一份可复用风格。只学写法，不学事项事实；最后交work/style.json，使用submit_style，不写公文。\n程序统计：{}\n候选范例（编号从1开始，JSON数组）：{}\nJSON字段为name、note、occasions、description、example_numbers，不填写其他字段。",
        stats.lines().join("；"),
        serde_json::to_string(&candidates).map_err(|e| e.to_string())?
    );
    let materials: Vec<_> = samples
        .iter()
        .map(|sample| PiMaterialInput {
            title: sample.title.clone(),
            source: if sample.id > 0 {
                sample.source.label().into()
            } else {
                "上传样稿".into()
            },
            role: MaterialRole::StyleSample,
            text: sample.text.clone(),
        })
        .collect();
    let catalog = pi_skills::load_catalog();
    let (workspace, metas) = PiWorkspace::prepare(
        &super::base_dir()?,
        STYLE_DOC_KEY,
        "",
        &request,
        &materials,
        &catalog,
        Some(pi_skills::STYLE_SKILL),
    )?;
    let guide = serde_json::json!({"stats": stats, "candidates": candidates});
    let guide = serde_json::to_vec(&guide).map_err(|e| e.to_string())?;
    crate::vault::write_path(&workspace.root.join("input/style-guide.json"), &guide)
        .map_err(|e| format!("保存风格学习数据失败：{e:#}"))?;
    let context = StyleJobContext {
        kind: STYLE_CONTEXT_KIND.to_string(),
        samples: samples.iter().map(SampleSnapshot::from_sample).collect(),
    };
    super::recovery::write_job_context(&workspace, &context)?;
    let run_id = uuid::Uuid::new_v4().to_string();
    let request_id = format!("style-{}", uuid::Uuid::new_v4());
    let today = crate::prompt::TimeContext::now().today;
    let record = PiRunRecord::start(super::recovery::RecordInit {
        run_id: run_id.clone(),
        request_id: request_id.clone(),
        workspace: &workspace,
        formal: "",
        base: "",
        input: "",
        input_request: &workspace.read_request()?,
        candidate: None,
        request: &request,
        kind: STYLE_KIND,
        system_date: &today,
        skill: Some(pi_skills::STYLE_SKILL),
        selection: None,
        materials: metas.clone(),
        model_provider: &config.pi_model.provider_id,
        model: &model.model_id,
    });
    let record = Arc::new(PiRunLog::open(&workspace, record)?);
    // 风格学习只用选择的样稿，host不注册知识库/表单/正文工具，也不注入真实组织背景。
    let tools = Arc::new(PiToolContext::new(
        Arc::new(AppConfig::default()),
        DraftInput {
            kind: TemplateKind::PlainDocument,
            ..Default::default()
        },
        String::new(),
        String::new(),
        Vec::new(),
    ));
    on_phase("Pi 正在阅读样稿并学习风格…".into());
    let outcome = run_style_host(
        runtime,
        workspace,
        model,
        PiTask {
            request,
            kind: STYLE_KIND.into(),
            system_date: today,
            skill: Some(pi_skills::STYLE_SKILL.into()),
            strategy: Default::default(),
            capability: Default::default(),
            selection: None,
            materials: metas,
        },
        tools,
        Arc::clone(&record),
        false,
        request_id,
        run_id,
        &config,
        &cancel,
        on_phase,
    )?;
    finish_learn(outcome, &samples, &cancel, &record)
}

/// 风格样稿快照：只额外存来源元数据，`title`/`text` 恢复时与哈希材料逐项核对。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SampleSnapshot {
    source: RefSource,
    id: i64,
    title: String,
    kind: Option<TemplateKind>,
    text: String,
}

impl SampleSnapshot {
    fn from_sample(sample: &Sample) -> Self {
        Self {
            source: sample.source,
            id: sample.id,
            title: sample.title.clone(),
            kind: sample.kind,
            text: sample.text.clone(),
        }
    }

    fn to_sample(&self) -> Sample {
        Sample {
            source: self.source,
            id: self.id,
            title: self.title.clone(),
            kind: self.kind,
            text: self.text.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StyleJobContext {
    kind: String,
    samples: Vec<SampleSnapshot>,
}

/// fresh 与 resume 共用的风格 host 启动（`resume` 区分是否接回原会话）。
#[allow(clippy::too_many_arguments)]
fn run_style_host(
    runtime: PiRuntime,
    workspace: PiWorkspace,
    model: super::PiModel,
    task: PiTask,
    tools: Arc<PiToolContext>,
    record: Arc<PiRunLog>,
    resume: bool,
    request_id: String,
    run_id: String,
    config: &Arc<AppConfig>,
    cancel: &Arc<AtomicBool>,
    mut on_phase: impl FnMut(String),
) -> Result<PiOutcome, String> {
    let label = workspace.label.clone();
    super::run(
        PiJob {
            runtime,
            workspace,
            model,
            task,
            before: String::new(),
            base: String::new(),
            tools,
            bridge: Arc::new(PiBridge::default()),
            record,
            resume,
            request_id,
            run_id,
            timeout: TIMEOUT,
            proxy_env: crate::net::proxy_env(&config.proxy),
        },
        Arc::clone(cancel),
        |event| match event {
            PiEvent::Progress(message) | PiEvent::Tool(message) => on_phase(message),
            PiEvent::Activity(activity) if activity.outcome.is_none() => on_phase(activity.action),
            _ => {}
        },
    )
    .map_err(|e| format!("{e}；工作文件保留在 {label}"))
}

/// fresh 与 resume 共用的收尾：`profile_from_draft` 复核范例编号与来源统计。
/// 范例编号越界等语义失败同样标回 `Failed` 并隔离回执，避免恢复时无限重放坏风格回执。
fn finish_learn(
    outcome: PiOutcome,
    samples: &[Sample],
    cancel: &Arc<AtomicBool>,
    record_log: &PiRunLog,
) -> Result<Learned, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("风格学习已停止，未采纳本轮结果。".into());
    }
    match outcome {
        PiOutcome::Style(delivery) => {
            profile_from_draft(&delivery.content, samples, &delivery.workspace_label)
                .map_err(|error| super::recovery::semantic_delivery_error(record_log, error))
        }
        _ => Err("Pi 没有明确提交风格文件，未创建档案。".into()),
    }
}

/// 恢复中断/失败/挂起的风格学习：不改写原 `input/`（含 `style-guide.json`），沿用原记录参数。
///
/// `workspace_label` 传 `record.workspace`（`pi/workspaces/doc-…/run-…` 相对引用）。
/// 产出 `Learned.profile.learning_workspace` 与 fresh `learn` 一样取 `delivery.workspace_label`，
/// 保存风格档案后可照旧受 `prune_workspaces` 保护。
pub(crate) fn resume_learn(
    config: Arc<AppConfig>,
    workspace_label: &str,
    cancel: Arc<AtomicBool>,
    on_phase: impl FnMut(String),
) -> Result<Learned, String> {
    resume_learn_with_runtime(config, workspace_label, cancel, on_phase, None)
}

fn resume_learn_with_runtime(
    config: Arc<AppConfig>,
    workspace_label: &str,
    cancel: Arc<AtomicBool>,
    mut on_phase: impl FnMut(String),
    runtime: Option<PiRuntime>,
) -> Result<Learned, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("风格学习已停止。".into());
    }
    let chat = config.pi_chat().map_err(|e| e.to_string())?;
    let model = crate::ai_panel::pi_job::pi_model(&chat)?;
    let resumed = super::recovery::prepare_job_resume(
        workspace_label,
        STYLE_DOC_KEY,
        STYLE_KIND,
        pi_skills::STYLE_SKILL,
        &config.pi_model.provider_id,
        &model.model_id,
    )?;
    let workspace = resumed.workspace;
    let record = resumed.record;
    let context: StyleJobContext = super::recovery::read_job_context(&workspace)?;
    if context.kind != STYLE_CONTEXT_KIND {
        return Err("风格学习恢复上下文类型不符，不能恢复。".into());
    }
    let samples: Vec<Sample> = context
        .samples
        .iter()
        .map(SampleSnapshot::to_sample)
        .collect();
    // 样稿正文与标题必须与哈希材料快照逐项一致，防止工作区外上下文被换内容。
    let samples_valid = !samples.is_empty()
        && samples.len() == record.materials.len()
        && samples.iter().zip(&record.materials).all(|(sample, meta)| {
            sample.title == meta.title && super::sha256_hex(&sample.text) == meta.sha256
        });
    if !samples_valid {
        return Err("风格样稿上下文与本轮材料快照对不上，不能恢复。".into());
    }
    let runtime = match runtime {
        Some(runtime) => runtime,
        None => PiRuntime::locate()?,
    };
    let log = PiRunLog::open_existing(&workspace, record.clone())?;
    // 工具面与 fresh 完全一致：只用选择的样稿，不挂知识库/表单/正文工具，也不注入真实组织背景。
    let tools = Arc::new(PiToolContext::new(
        Arc::new(AppConfig::default()),
        DraftInput {
            kind: TemplateKind::PlainDocument,
            ..Default::default()
        },
        String::new(),
        String::new(),
        Vec::new(),
    ));
    on_phase("Pi 正在接着学习风格…".into());
    let record_log = Arc::new(log);
    let outcome = run_style_host(
        runtime,
        workspace,
        model,
        PiTask {
            request: record.request.clone(),
            kind: record.kind.clone(),
            system_date: record.system_date.clone(),
            skill: record.skill.clone(),
            strategy: record.strategy,
            capability: record.capability.clone(),
            selection: None,
            materials: record.materials.clone(),
        },
        tools,
        Arc::clone(&record_log),
        true,
        record.request_id.clone(),
        record.run_id.clone(),
        &config,
        &cancel,
        on_phase,
    )?;
    finish_learn(outcome, &samples, &cancel, &record_log)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_services::references::RefSource;

    fn samples() -> Vec<Sample> {
        vec![
            Sample {
                source: RefSource::Manuscript,
                id: 7,
                title: "库内样稿".into(),
                kind: Some(TemplateKind::PlainDocument),
                text: format!(
                    "# 通知\n\n{}",
                    "为推动工作落实，各单位要明确责任、协同推进，按既定安排完成任务。".repeat(3)
                ),
            },
            Sample {
                source: RefSource::Knowledge,
                id: 0,
                title: "上传样稿.md".into(),
                kind: None,
                text: "为做好专项工作，各单位要完善组织安排，推动工作落实，及时总结进展和经验。"
                    .repeat(3),
            },
        ]
    }

    #[test]
    fn artifact_shape_rejects_authority_fields_and_does_not_accept_prose() {
        for content in [
            r#"{"name":"风格","description":"说明","enabled":true}"#,
            r#"{"name":"风格","description":""}"#,
            r#"{"name":"风格","description":"说明","example_numbers":[1,1]}"#,
            "已完成，风格庄重简洁。",
        ] {
            assert!(validate_draft(content).is_err(), "{content}");
        }
    }

    #[test]
    fn profile_stats_examples_and_provenance_come_from_actual_selected_samples() {
        let samples = samples();
        let content = r#"{"name":"简洁部署","note":"任务导向","description":"先目的后安排，段落简洁。","occasions":["部署"],"example_numbers":[1]}"#;
        let learned =
            profile_from_draft(content, &samples, "pi/workspaces/doc-0/run-test").unwrap();
        assert_eq!(learned.profile.stats.docs, 2);
        assert_eq!(learned.profile.sources.len(), 1, "上传样稿不冒充知识库条目");
        assert_eq!(learned.profile.sources[0].id, 7);
        assert_eq!(
            learned.profile.examples[0],
            style::candidate_examples(&samples)[0]
        );
        assert_eq!(learned.profile.kinds, vec![TemplateKind::PlainDocument]);
        assert!(!learned.profile.learning_workspace.is_empty());
        assert!(learned.flagged.is_empty(), "不再产生事实核查清单");
        assert!(
            profile_from_draft(
                r#"{"name":"风格","description":"说明","example_numbers":[30]}"#,
                &samples,
                ""
            )
            .is_err()
        );
    }

    #[test]
    fn uploaded_samples_are_read_from_hash_verified_pi_snapshots() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                crate::storage::set_test_config_dir(None);
            }
        }
        let temp = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(temp.path().to_owned()));
        let _reset = Reset;
        let skills = pi_skills::SkillSnapshot::build_builtin(Some(pi_skills::STYLE_SKILL)).unwrap();
        let materials = vec![PiMaterialInput {
            title: "上传.md".into(),
            source: "上传样稿".into(),
            role: MaterialRole::StyleSample,
            text: "原始样稿".into(),
        }];
        let (workspace, metas) = PiWorkspace::prepare_with_snapshot(
            &super::super::base_dir().unwrap(),
            STYLE_DOC_KEY,
            "",
            "学风格",
            &materials,
            &skills,
        )
        .unwrap();
        let record = PiRunRecord::start(super::super::recovery::RecordInit {
            run_id: "run".into(),
            request_id: "request".into(),
            workspace: &workspace,
            formal: "",
            base: "",
            input: "",
            input_request: &workspace.read_request().unwrap(),
            candidate: None,
            request: "学风格",
            kind: "风格档案",
            system_date: "2031-03-16",
            skill: Some(pi_skills::STYLE_SKILL),
            selection: None,
            materials: metas,
            model_provider: "test",
            model: "test",
        });
        record.write(&workspace).unwrap();
        let loaded = uploaded_samples(&workspace.label).unwrap();
        assert_eq!(loaded[0].text, "原始样稿");
        assert_eq!(loaded[0].id, 0);
        std::fs::write(workspace.root.join("input/materials/01.md"), "样稿被替换").unwrap();
        assert!(uploaded_samples(&workspace.label).is_err());
        assert!(uploaded_samples("../../outside").is_err());
    }

    #[test]
    fn resume_learn_prechecks_reject_wrong_kind_skill_label_and_model() {
        let (_temp, _guard) = super::super::recovery::test_support::config_dir_guard();
        let config = super::super::recovery::test_support::fake_config("model-a");
        let samples = samples();
        let materials: Vec<PiMaterialInput> = samples
            .iter()
            .map(|sample| PiMaterialInput {
                title: sample.title.clone(),
                source: "上传样稿".into(),
                role: MaterialRole::StyleSample,
                text: sample.text.clone(),
            })
            .collect();
        let ws = super::super::recovery::test_support::nonwriting_workspace(
            STYLE_DOC_KEY,
            STYLE_KIND,
            pi_skills::STYLE_SKILL,
            &config,
            "model-a",
            "学风格请求",
            &materials,
        );
        let context = StyleJobContext {
            kind: STYLE_CONTEXT_KIND.to_string(),
            samples: samples.iter().map(SampleSnapshot::from_sample).collect(),
        };
        super::super::recovery::write_job_context(&ws, &context).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));

        // 不存在标签
        assert!(
            resume_learn_with_runtime(
                config.clone(),
                "pi/workspaces/doc-0/run-none",
                cancel.clone(),
                |_| {},
                None
            )
            .is_err()
        );
        // 模型不一致
        let wrong_model = super::super::recovery::test_support::fake_config("other-model");
        assert!(
            resume_learn_with_runtime(wrong_model, &ws.label, cancel.clone(), |_| {}, None)
                .is_err()
        );
        // 错误 kind / skill：把记录改成别的 kind 或 skill 都拒绝
        let mut rec = PiRunRecord::read_from(&ws.run).unwrap();
        let saved_kind = rec.kind.clone();
        rec.kind = "通知".into();
        rec.write(&ws).unwrap();
        assert!(
            resume_learn_with_runtime(config.clone(), &ws.label, cancel.clone(), |_| {}, None)
                .is_err()
        );
        rec.kind = saved_kind;
        rec.skill = Some(pi_skills::TASK_EXTRACT_SKILL.into());
        rec.write(&ws).unwrap();
        assert!(resume_learn_with_runtime(config, &ws.label, cancel, |_| {}, None).is_err());
    }

    #[test]
    fn resume_learn_with_fake_host_keeps_input_files_untouched_and_returns_profile() {
        let (temp, _guard) = super::super::recovery::test_support::config_dir_guard();
        let config = super::super::recovery::test_support::fake_config("model-a");
        let samples = samples();
        let materials: Vec<PiMaterialInput> = samples
            .iter()
            .map(|sample| PiMaterialInput {
                title: sample.title.clone(),
                source: if sample.id > 0 {
                    sample.source.label().into()
                } else {
                    "上传样稿".into()
                },
                role: MaterialRole::StyleSample,
                text: sample.text.clone(),
            })
            .collect();
        let ws = super::super::recovery::test_support::nonwriting_workspace(
            STYLE_DOC_KEY,
            STYLE_KIND,
            pi_skills::STYLE_SKILL,
            &config,
            "model-a",
            "学风格原请求（不可改写）",
            &materials,
        );
        let guide_path = ws.root.join("input/style-guide.json");
        std::fs::write(&guide_path, b"{\"original\":true}").unwrap();
        let context = StyleJobContext {
            kind: STYLE_CONTEXT_KIND.to_string(),
            samples: samples.iter().map(SampleSnapshot::from_sample).collect(),
        };
        super::super::recovery::write_job_context(&ws, &context).unwrap();

        let content = r#"{"name":"简洁部署","note":"任务导向","description":"先目的后安排，段落简洁。","occasions":["部署"],"example_numbers":[1]}"#;
        let Some(runtime) = super::super::recovery::test_support::job_resume_fake_runtime(
            temp.path(),
            "2025-11-10",
            "style",
            "work/style.json",
            content,
        ) else {
            eprintln!("跳过：本机没有 Node");
            return;
        };
        // 也预置回执路径由别的测试覆盖；这里走恢复时新生成交付并核对原 input/ 原封不动。
        let learned = resume_learn_with_runtime(
            config,
            &ws.label,
            Arc::new(AtomicBool::new(false)),
            |_| {},
            Some(runtime),
        )
        .expect("恢复风格学习应成功");
        assert_eq!(learned.profile.name, "简洁部署");
        assert_eq!(learned.profile.learning_workspace, ws.label);
        assert_eq!(
            std::fs::read(&guide_path).unwrap(),
            b"{\"original\":true}",
            "原 input/style-guide.json 不得改写"
        );
        assert_eq!(
            workspace_style_guide_hash(&ws),
            PiRunRecord::read_from(&ws.run).unwrap().input_request,
            "request.md 哈希应与记录保持一致"
        );
        for (text, sample) in ws_materials_check(&ws).into_iter().zip(&samples) {
            assert_eq!(text, sample.text);
        }
    }

    fn workspace_style_guide_hash(ws: &super::PiWorkspace) -> String {
        super::super::sha256_hex(
            &String::from_utf8(std::fs::read(ws.root.join("input/request.md")).unwrap()).unwrap(),
        )
    }

    fn ws_materials_check(ws: &super::PiWorkspace) -> Vec<String> {
        super::super::PiWorkspace::read_material_texts(ws)
            .unwrap()
            .into_iter()
            .map(|m| m.text)
            .collect()
    }
}
