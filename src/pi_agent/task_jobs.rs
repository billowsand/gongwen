//! 任务助手的 Pi 作业：材料整理与单任务填写。
//!
//! 与风格学习同一套链：界面线程只收集材料与表单，后台线程组装工作区、启动 host，
//! host 用技能文件里的自然语言步骤工作，最后用 `submit_task` 交一份 JSON；Rust 在
//! 这里按与单次调用完全相同的规则复核（证据必须在原文里、期限要有原文支撑、候选
//! 类型与目标 ID 受限），通过后也只交给任务页由用户逐条采纳。
//!
//! 两件事与写作作业不同：
//! - 不占写作门禁：Pi 写作与任务作业可以同时进行（本地模型排队由服务端负责）。
//! - 工具面收窄：只开放 `task_search` / `task_read` / `vocab_search` / `current_date`，
//!   任务材料已经进工作区，不需要读知识库、稿件库或内网接口。
//!
//! 材料按 Pi 的单文件上限（512 KiB）拆分，最多 20 份、合计 4 MiB；整份原文仍留在
//! Rust 侧做指纹与证据核对，程序不截断原文。

use super::materials::MAX_MATERIAL_BYTES;
use super::{
    MaterialRole, PiBridge, PiEvent, PiJob, PiMaterialInput, PiModel, PiOutcome, PiRunLog,
    PiRunRecord, PiRuntime, PiTask, PiToolContext, PiWorkspace, pi_skills,
};
use crate::models::{AppConfig, DraftInput};
use crate::task_assistant::Store;
use crate::task_assistant::extract::{self, Fill, Proposal, TaskDelivery};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

/// 任务作业使用保留的目录键，避开从 1 递增的稿件标签键与风格学习的 0。
pub(crate) const EXTRACT_DOC_KEY: u64 = u64::MAX;
pub(crate) const FILL_DOC_KEY: u64 = u64::MAX - 1;
/// 与写作一致的单轮执行上限。
const TIMEOUT: Duration = Duration::from_secs(1800);

/// 材料整理的结果：候选仍要用户逐条采纳，这里只交回已通过确定性校验的条目。
pub(crate) struct TaskExtraction {
    pub(crate) proposals: Vec<Proposal>,
}

/// 单任务填写的结果：值、摘录与丢弃计数，由界面合并进草稿。
pub(crate) struct TaskFill {
    pub(crate) fill: Fill,
}

/// 把整份材料按 Pi 的上限拆成若干份文件；切点落在 UTF-8 字符边界与段落/换行附近。
fn material_files(title: &str, source: &str) -> Result<Vec<PiMaterialInput>, String> {
    if source.trim().is_empty() {
        return Err("材料是空的".into());
    }
    if source.len() > extract::MAX_SOURCE_BYTES {
        return Err(format!(
            "材料超过 {} MiB，请拆分后再整理；程序不会截断原文",
            extract::MAX_SOURCE_BYTES / (1024 * 1024)
        ));
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < source.len() {
        let mut end = (start + MAX_MATERIAL_BYTES).min(source.len());
        if end < source.len() {
            // 后退到字符边界，再优先在段落、其次在换行处切开，少切碎一句话。
            while end > start && !source.is_char_boundary(end) {
                end -= 1;
            }
            let mut floor = start + MAX_MATERIAL_BYTES / 2;
            while floor < end && !source.is_char_boundary(floor) {
                floor += 1;
            }
            let window = &source[..end];
            let paragraph = window[floor..].rfind("\n\n").map(|index| floor + index + 2);
            let line = window[floor..].rfind('\n').map(|index| floor + index + 1);
            if let Some(cut) = paragraph.or(line) {
                end = cut;
            }
        }
        if end <= start {
            return Err("材料里有一段超过单份上限且切不开，请拆分后再整理".into());
        }
        // 材料快照拒收纯空白文件。空白仍保留在原文中供证据核对。
        if !source[start..end].trim().is_empty() {
            ranges.push((start, end));
        }
        start = end;
    }
    let total = ranges.len();
    Ok(ranges
        .into_iter()
        .enumerate()
        .map(|(index, (start, end))| PiMaterialInput {
            title: if total == 1 {
                title.to_string()
            } else {
                format!("{title}（第 {}/{} 部分）", index + 1, total)
            },
            source: "任务材料".into(),
            role: MaterialRole::Fact,
            text: source[start..end].to_string(),
        })
        .collect())
}

/// 交付校验与提示词共用的日期基准：必须是 `YYYY-MM-DD`。
///
/// `TimeContext::today` 是中文本地化格式（`2026年11月10日`），`date_supported`
/// 只认 ISO；这里统一用 ISO，避免期限被静默丢弃（真实模型验收发现过这个回归）。
fn today() -> String {
    crate::time_util::Local::now()
        .format("%Y-%m-%d")
        .to_string()
}

/// 作业的固定标识：技能名、运行目录分组与运行记录里的任务种类。
struct JobSpec<'a> {
    skill: &'a str,
    doc_key: u64,
    kind: &'a str,
}

/// 组装一次任务作业：工作区、工具面、运行记录与模型参数。
struct Prepared {
    workspace: PiWorkspace,
    model: PiModel,
    tools: Arc<PiToolContext>,
    record: Arc<PiRunLog>,
    request_id: String,
    run_id: String,
    task: PiTask,
    resume: bool,
}

/// 恢复上下文里的作业标识，防拿填写上下文恢复整理（或反过来）。
const EXTRACT_CONTEXT_KIND: &str = "task_extract";
const FILL_CONTEXT_KIND: &str = "task_fill";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct TaskExtractContext {
    kind: String,
    title: String,
    /// 原始未切分材料全文，供恢复后证据与期限复核。
    source: String,
    /// 材料来源关联（如 `knowledge:{id}`），恢复后 `commit_extraction` 仍写回同一来源；旧上下文缺省为空串。
    #[serde(default)]
    source_ref: String,
    /// 「重新识别」目标材料 ID（`task_sources.id`），恢复后走 `rerun_extraction` 而非 `commit_extraction`；旧上下文缺省为 None。
    #[serde(default)]
    rerun: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct TaskFillContext {
    kind: String,
    /// 目标草稿 ID：恢复时只允许填回同一张草稿，防止切换草稿后串填。
    draft_id: String,
    /// 原始粘贴文字；表单当前值已在 `record.request` 里，填回复核只需要原文。
    source: String,
}

struct PrepareInputs<'a, T: serde::Serialize> {
    request: String,
    materials: Vec<PiMaterialInput>,
    context: &'a T,
}

fn prepare(
    config: &Arc<AppConfig>,
    store_path: &std::path::Path,
    spec: JobSpec<'_>,
    inputs: PrepareInputs<'_, impl serde::Serialize>,
    catalog: &pi_skills::Catalog,
    today: &str,
) -> Result<Prepared, String> {
    let PrepareInputs {
        request,
        materials,
        context,
    } = inputs;
    let JobSpec {
        skill,
        doc_key,
        kind,
    } = spec;
    let chat = config.pi_chat().map_err(|error| error.to_string())?;
    let model = crate::ai_panel::pi_job::pi_model(&chat)?;
    let (workspace, metas) = PiWorkspace::prepare(
        &super::base_dir()?,
        doc_key,
        "",
        &request,
        &materials,
        catalog,
        Some(skill),
    )?;
    let tools = Arc::new(
        PiToolContext::new(
            Arc::clone(config),
            DraftInput::default(),
            String::new(),
            request.clone(),
            Vec::new(),
        )
        .task_only(store_path.to_path_buf())
        // 任务助手接入维基：材料整理 / 表单填写可语义导航查知识库条目（只读，不占写作门禁）。
        .with_wiki_autoload(),
    );
    let run_id = uuid::Uuid::new_v4().to_string();
    let request_id = format!("{kind}-{}", uuid::Uuid::new_v4());
    // 恢复上下文在开跑前落盘到宿主运行目录（模型不可写），失败则不启动 host。
    super::recovery::write_job_context(&workspace, context)?;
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
        kind,
        system_date: today,
        skill: Some(skill),
        selection: None,
        materials: metas.clone(),
        model_provider: &config.pi_model.provider_id,
        model: &model.model_id,
    });
    let record = Arc::new(PiRunLog::open(&workspace, record)?);
    Ok(Prepared {
        workspace,
        model,
        tools,
        record,
        request_id,
        run_id,
        task: PiTask {
            request,
            kind: kind.to_string(),
            system_date: today.to_string(),
            skill: Some(skill.to_string()),
            strategy: Default::default(),
            capability: Default::default(),
            selection: None,
            materials: metas,
        },
        resume: false,
    })
}

fn run_job(
    prepared: Prepared,
    runtime: PiRuntime,
    config: &Arc<AppConfig>,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(String),
) -> Result<PiOutcome, String> {
    let label = prepared.workspace.label.clone();
    super::run(
        PiJob {
            runtime,
            workspace: prepared.workspace,
            model: prepared.model,
            task: prepared.task,
            before: String::new(),
            base: String::new(),
            tools: prepared.tools,
            bridge: Arc::new(PiBridge::default()),
            record: prepared.record,
            resume: prepared.resume,
            request_id: prepared.request_id,
            run_id: prepared.run_id,
            timeout: TIMEOUT,
            proxy_env: crate::net::proxy_env(&config.proxy),
        },
        Arc::clone(cancel),
        |event| match event {
            PiEvent::Progress(message) | PiEvent::Tool(message) => on_progress(message),
            PiEvent::Activity(activity) if activity.outcome.is_none() => {
                on_progress(activity.action)
            }
            PiEvent::Strategy(info) => on_progress(info.line()),
            _ => {}
        },
    )
    .map_err(|error| format!("{error}；工作文件保留在 {label}"))
}

/// 整理一批材料（无额外来源关联的简化入口）：供离线评测（`task_ui::eval`）调用。
#[cfg(test)]
pub(crate) fn extract(
    config: Arc<AppConfig>,
    store_path: PathBuf,
    title: String,
    source: String,
    cancel: Arc<AtomicBool>,
    on_progress: impl FnMut(String),
) -> Result<TaskExtraction, String> {
    extract_with_origin(
        config,
        store_path,
        ExtractOrigin {
            title,
            source,
            source_ref: String::new(),
            rerun: None,
        },
        cancel,
        on_progress,
    )
}

/// 材料整理的材料与来源定位（fresh 启动与 resume 读回共用）：`title`/`source` 供证据与期限复核，
/// `source_ref`/`rerun` 决定恢复后走 `commit_extraction` 还是 `rerun_extraction`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtractOrigin {
    pub(crate) title: String,
    pub(crate) source: String,
    pub(crate) source_ref: String,
    pub(crate) rerun: Option<String>,
}

/// 带材料来源关联（`source_ref`）与「重新识别」目标（`rerun`）的材料整理入口；
/// 两者随恢复上下文落盘，中断/失败恢复后仍走与 fresh 相同的提交分支。
pub(crate) fn extract_with_origin(
    config: Arc<AppConfig>,
    store_path: PathBuf,
    origin: ExtractOrigin,
    cancel: Arc<AtomicBool>,
    on_progress: impl FnMut(String),
) -> Result<TaskExtraction, String> {
    let title = origin.title;
    let source = origin.source;
    if title.trim().is_empty() || title.chars().count() > 200 {
        return Err("材料标题不能为空且最多 200 字".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("已停止整理材料。".into());
    }
    let runtime = PiRuntime::locate()?;
    let catalog = pi_skills::load_catalog();
    catalog.resolve(Some(pi_skills::TASK_EXTRACT_SKILL))?;
    let materials = material_files(&title, &source)?;
    let today = today();
    let request = format!(
        "按技能 {} 整理这批材料里的工作事项，最后用 submit_task 交 work/task.json。\
         材料共 {} 份，事实只来自这些材料；用 task_search / task_read 核对已有任务，\
         不要凭记忆写 task_id，也不要编造材料里没有的人员、日期、数字与结论。\
         今天日期：{today}。材料标题：{title}。",
        pi_skills::TASK_EXTRACT_SKILL,
        materials.len(),
        title = title,
    );
    let context = TaskExtractContext {
        kind: EXTRACT_CONTEXT_KIND.to_string(),
        title: title.clone(),
        source: source.clone(),
        source_ref: origin.source_ref,
        rerun: origin.rerun,
    };
    let prepared = prepare(
        &config,
        &store_path,
        JobSpec {
            skill: pi_skills::TASK_EXTRACT_SKILL,
            doc_key: EXTRACT_DOC_KEY,
            kind: "任务整理",
        },
        PrepareInputs {
            request,
            materials,
            context: &context,
        },
        &catalog,
        &today,
    )?;
    let record_log = Arc::clone(&prepared.record);
    let outcome = run_job(prepared, runtime, &config, &cancel, on_progress)?;
    finish_extract(outcome, &source, &today, &store_path, &cancel, &record_log)
}

/// fresh 与 resume 共用的整理收尾：同一份取消检查、实时任务列表与确定性复核。
/// 语义复核失败时把记录标回 `Failed` 并隔离坏回执，使「恢复作业」能真正重跑而不是反复重放坏回执。
fn finish_extract(
    outcome: PiOutcome,
    source: &str,
    today: &str,
    store_path: &std::path::Path,
    cancel: &Arc<AtomicBool>,
    record_log: &PiRunLog,
) -> Result<TaskExtraction, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("已停止整理材料，未采纳本轮结果。".into());
    }
    let PiOutcome::Task(delivery) = outcome else {
        return Err("Pi 没有交回任务整理结果，未采纳。".into());
    };
    // 工具查询实时任务库，复核也应使用交付时的任务列表。
    let known = Store::open_read_only(store_path)
        .and_then(|store| store.list(true))
        .map_err(|error| format!("读取现有任务失败：{error:#}"))?;
    match extract::parse_task_delivery(&delivery.content, source, today, &known)
        .map_err(|error| format!("{error:#}"))
    {
        Ok(TaskDelivery::Extract(items)) => Ok(TaskExtraction {
            proposals: extract::check_proposal_dates(items, source, today),
        }),
        Ok(TaskDelivery::Fill(_)) => Err(super::recovery::semantic_delivery_error(
            record_log,
            "Pi 交回的是表单填写结果，不是材料整理结果".into(),
        )),
        Err(error) => Err(super::recovery::semantic_delivery_error(record_log, error)),
    }
}

/// 恢复中断/失败/挂起的材料整理作业：沿用原工作区、请求与 `record.system_date`。
///
/// `workspace_label` 传运行记录的 `record.workspace`（`pi/workspaces/doc-…/run-…` 相对引用，
/// 即 UI 侧 `job_spec::find_recoverable(kind).unwrap().workspace`）。
pub(crate) fn resume_extract(
    config: Arc<AppConfig>,
    store_path: PathBuf,
    workspace_label: &str,
    cancel: Arc<AtomicBool>,
    on_progress: impl FnMut(String),
) -> Result<TaskExtraction, String> {
    resume_extract_with_runtime(
        config,
        store_path,
        workspace_label,
        cancel,
        on_progress,
        None,
    )
}

fn resume_extract_with_runtime(
    config: Arc<AppConfig>,
    store_path: PathBuf,
    workspace_label: &str,
    cancel: Arc<AtomicBool>,
    on_progress: impl FnMut(String),
    runtime: Option<PiRuntime>,
) -> Result<TaskExtraction, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("已停止整理材料。".into());
    }
    // 先跑记录与上下文前置校验（含模型一致性），通过后才定位运行时启动 host。
    let (prepared, source) = prepare_resume_checked(
        &config,
        &store_path,
        workspace_label,
        JobSpec {
            skill: pi_skills::TASK_EXTRACT_SKILL,
            doc_key: EXTRACT_DOC_KEY,
            kind: "任务整理",
        },
        EXTRACT_CONTEXT_KIND,
    )?;
    let runtime = match runtime {
        Some(runtime) => runtime,
        None => PiRuntime::locate()?,
    };
    let today = prepared.task.system_date.clone();
    let record_log = Arc::clone(&prepared.record);
    let outcome = run_job(prepared, runtime, &config, &cancel, on_progress)?;
    finish_extract(outcome, &source, &today, &store_path, &cancel, &record_log)
}

/// 从文字填写一张任务表单：只填六栏，值带原文摘录，由界面合并进草稿。
pub(crate) fn fill(
    config: Arc<AppConfig>,
    store_path: PathBuf,
    source: String,
    current: crate::task_assistant::Task,
    cancel: Arc<AtomicBool>,
    on_progress: impl FnMut(String),
) -> Result<TaskFill, String> {
    if source.trim().is_empty() {
        return Err("请粘贴非空文字再填写".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("已停止填写。".into());
    }
    let runtime = PiRuntime::locate()?;
    let catalog = pi_skills::load_catalog();
    catalog.resolve(Some(pi_skills::TASK_FILL_SKILL))?;
    let values = serde_json::json!({
        "name": current.name,
        "owner": current.owner_name,
        "progress": current.progress,
        "next_step": current.next_step,
        "risks": current.risks,
        "deadline": current.deadline,
    });
    let today = today();
    let request = format!(
        "按技能 {} 从材料里填写这张任务表单，最后用 submit_task 交 work/task.json。\
         只填六栏，原文没有的留 null；已有值只在与原文冲突时给建议。\
         今天日期：{today}。当前表单值：{values}",
        pi_skills::TASK_FILL_SKILL,
    );
    let context = TaskFillContext {
        kind: FILL_CONTEXT_KIND.to_string(),
        draft_id: current.id.clone(),
        source: source.clone(),
    };
    let prepared = prepare(
        &config,
        &store_path,
        JobSpec {
            skill: pi_skills::TASK_FILL_SKILL,
            doc_key: FILL_DOC_KEY,
            kind: "任务填写",
        },
        PrepareInputs {
            request,
            materials: material_files("填写材料", &source)?,
            context: &context,
        },
        &catalog,
        &today,
    )?;
    let record_log = Arc::clone(&prepared.record);
    let outcome = run_job(prepared, runtime, &config, &cancel, on_progress)?;
    finish_fill(outcome, &source, &today, &cancel, &record_log)
}

/// fresh 与 resume 共用的填表收尾：同一份取消检查与填回复核；语义失败同样标回 `Failed` 并隔离坏回执。
fn finish_fill(
    outcome: PiOutcome,
    source: &str,
    today: &str,
    cancel: &Arc<AtomicBool>,
    record_log: &PiRunLog,
) -> Result<TaskFill, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("已停止填写，未采纳本轮结果。".into());
    }
    let PiOutcome::Task(delivery) = outcome else {
        return Err("Pi 没有交回表单填写结果，未采纳。".into());
    };
    match extract::parse_task_delivery(&delivery.content, source, today, &[])
        .map_err(|error| format!("{error:#}"))
    {
        Ok(TaskDelivery::Fill(fill)) => Ok(TaskFill { fill: *fill }),
        Ok(TaskDelivery::Extract(_)) => Err(super::recovery::semantic_delivery_error(
            record_log,
            "Pi 交回的是材料整理结果，不是表单填写结果".into(),
        )),
        Err(error) => Err(super::recovery::semantic_delivery_error(record_log, error)),
    }
}

/// 恢复中断/失败/挂起的单任务填写作业：日期基准沿用 `record.system_date`。
///
/// `workspace_label` 传运行记录的 `record.workspace`（同 `find_recoverable_job_run` 返回项）。
pub(crate) fn resume_fill(
    config: Arc<AppConfig>,
    store_path: PathBuf,
    workspace_label: &str,
    cancel: Arc<AtomicBool>,
    on_progress: impl FnMut(String),
) -> Result<TaskFill, String> {
    resume_fill_with_runtime(
        config,
        store_path,
        workspace_label,
        cancel,
        on_progress,
        None,
    )
}

fn resume_fill_with_runtime(
    config: Arc<AppConfig>,
    store_path: PathBuf,
    workspace_label: &str,
    cancel: Arc<AtomicBool>,
    on_progress: impl FnMut(String),
    runtime: Option<PiRuntime>,
) -> Result<TaskFill, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("已停止填写。".into());
    }
    let (prepared, source) = prepare_resume_checked(
        &config,
        &store_path,
        workspace_label,
        JobSpec {
            skill: pi_skills::TASK_FILL_SKILL,
            doc_key: FILL_DOC_KEY,
            kind: "任务填写",
        },
        FILL_CONTEXT_KIND,
    )?;
    let runtime = match runtime {
        Some(runtime) => runtime,
        None => PiRuntime::locate()?,
    };
    let today = prepared.task.system_date.clone();
    let record_log = Arc::clone(&prepared.record);
    let outcome = run_job(prepared, runtime, &config, &cancel, on_progress)?;
    finish_fill(outcome, &source, &today, &cancel, &record_log)
}

fn read_extract_context(
    workspace: &PiWorkspace,
    record: &PiRunRecord,
) -> Result<TaskExtractContext, String> {
    let context: TaskExtractContext = super::recovery::read_job_context(workspace)?;
    let rerun_valid = context
        .rerun
        .as_deref()
        .is_none_or(|id| !id.trim().is_empty() && id.len() <= 128);
    let ok = context.kind == EXTRACT_CONTEXT_KIND
        && !context.title.trim().is_empty()
        && context.source_ref.len() <= 512
        && rerun_valid
        && verify_source_materials(record, &context.title, &context.source);
    if !ok {
        return Err("恢复上下文与本轮材料快照对不上，不能恢复；请重新发起作业。".into());
    }
    Ok(context)
}

/// 读取材料整理恢复上下文（含 `source_ref` 与 `rerun`），核对记录归属与材料哈希快照；不启动模型。
pub(crate) fn resume_extract_context(workspace_label: &str) -> Result<ExtractOrigin, String> {
    let root = super::recovery::resolve_workspace(workspace_label)?;
    let workspace = PiWorkspace::reopen(root, workspace_label.to_string())?;
    let record = PiRunRecord::read_from(&workspace.run)?;
    if record.workspace != workspace_label
        || record.delivery_rejected
        || record.kind != "任务整理"
        || record.skill.as_deref() != Some(pi_skills::TASK_EXTRACT_SKILL)
    {
        return Err("运行记录不是可读取上下文的材料整理作业。".into());
    }
    let context = read_extract_context(&workspace, &record)?;
    Ok(ExtractOrigin {
        title: context.title,
        source: context.source,
        source_ref: context.source_ref,
        rerun: context.rerun,
    })
}

/// 读取任务作业恢复上下文持久化的定位值与原文：整理返回 `(title, source)`，填写返回 `(draft_id, source)`；不启动模型。
pub(crate) fn resume_job_source(workspace_label: &str) -> Result<(String, String), String> {
    let root = super::recovery::resolve_workspace(workspace_label)?;
    let workspace = PiWorkspace::reopen(root, workspace_label.to_string())?;
    let record = PiRunRecord::read_from(&workspace.run)?;
    if record.workspace != workspace_label || record.delivery_rejected {
        return Err("运行记录与指定工作区不一致，不能读取任务恢复上下文。".into());
    }
    let (title, source) = match record.kind.as_str() {
        "任务整理" if record.skill.as_deref() == Some(pi_skills::TASK_EXTRACT_SKILL) => {
            let context = read_extract_context(&workspace, &record).map_err(|_| {
                "恢复上下文与本轮材料快照对不上，不能读取任务恢复上下文。".to_string()
            })?;
            (context.title, context.source)
        }
        "任务填写" if record.skill.as_deref() == Some(pi_skills::TASK_FILL_SKILL) => {
            let context: TaskFillContext = super::recovery::read_job_context(&workspace)?;
            let ok = !context.draft_id.is_empty()
                && context.kind == FILL_CONTEXT_KIND
                && verify_source_materials(&record, "填写材料", &context.source);
            if !ok {
                return Err("恢复上下文与本轮材料快照对不上，不能读取任务恢复上下文。".into());
            }
            (context.draft_id, context.source)
        }
        _ => {
            return Err("该运行不是任务整理或任务填写作业，不能读取任务恢复上下文。".into());
        }
    };
    Ok((title, source))
}

/// 恢复前置准备：纯记录/上下文校验 + 接原运行日志；不在这里 `locate` 运行时，
/// 使前置校验失败不被「运行时缺失」掩盖，测试也可注入内联假 host。
fn prepare_resume_checked(
    config: &Arc<AppConfig>,
    store_path: &std::path::Path,
    workspace_label: &str,
    spec: JobSpec<'_>,
    context_kind: &str,
) -> Result<(Prepared, String), String> {
    let JobSpec {
        skill,
        doc_key,
        kind,
    } = spec;
    let chat = config.pi_chat().map_err(|error| error.to_string())?;
    let model = crate::ai_panel::pi_job::pi_model(&chat)?;
    let resumed = super::recovery::prepare_job_resume(
        workspace_label,
        doc_key,
        kind,
        skill,
        &config.pi_model.provider_id,
        &model.model_id,
    )?;
    let workspace = resumed.workspace;
    let record = resumed.record;
    let (source, valid) = if context_kind == EXTRACT_CONTEXT_KIND {
        match read_extract_context(&workspace, &record) {
            Ok(context) => (context.source, true),
            Err(_) => (String::new(), false),
        }
    } else {
        let context: TaskFillContext = super::recovery::read_job_context(&workspace)?;
        let ok = context.kind == FILL_CONTEXT_KIND
            && verify_source_materials(&record, "填写材料", &context.source);
        (context.source, ok)
    };
    if !valid {
        return Err("恢复上下文与本轮材料快照对不上，不能恢复；请重新发起作业。".into());
    }
    let tools = Arc::new(
        PiToolContext::new(
            Arc::clone(config),
            DraftInput::default(),
            String::new(),
            record.request.clone(),
            Vec::new(),
        )
        .task_only(store_path.to_path_buf())
        .with_wiki_autoload(),
    );
    let log = PiRunLog::open_existing(&workspace, record.clone())?;
    Ok((
        Prepared {
            workspace,
            model,
            tools,
            record: Arc::new(log),
            request_id: record.request_id.clone(),
            run_id: record.run_id.clone(),
            task: PiTask {
                request: record.request.clone(),
                kind: record.kind.clone(),
                system_date: record.system_date.clone(),
                skill: record.skill.clone(),
                strategy: record.strategy,
                capability: record.capability.clone(),
                selection: None,
                materials: record.materials.clone(),
            },
            resume: true,
        },
        source,
    ))
}

/// 用恢复上下文里的原文重切材料，与运行记录里的哈希材料清单逐一比对。
/// 只有完全一致才说明上下文里的 `source` 就是当初哈希快照对应的原文。
fn verify_source_materials(record: &PiRunRecord, title: &str, source: &str) -> bool {
    let Ok(files) = material_files(title, source) else {
        return false;
    };
    files.len() == record.materials.len()
        && files.iter().zip(&record.materials).all(|(file, meta)| {
            file.title == meta.title
                && file.text.len() == meta.bytes
                && super::sha256_hex(&file.text) == meta.sha256
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_agent::PiRunStatus;

    #[test]
    fn material_chunks_respect_pi_limits_and_char_boundaries() {
        let text = "字".repeat(MAX_MATERIAL_BYTES); // 每字 3 字节，超过单份上限
        let files = material_files("材料", &text).unwrap();
        assert!(files.len() >= 2);
        assert!(
            files
                .iter()
                .all(|file| file.text.len() <= MAX_MATERIAL_BYTES)
        );
        assert_eq!(
            files.iter().map(|file| file.text.len()).sum::<usize>(),
            text.len()
        );
        assert!(files[0].title.contains("第 1/"));
    }

    #[test]
    fn oversized_material_is_rejected_not_truncated() {
        let text = "x".repeat(extract::MAX_SOURCE_BYTES + 1);
        assert!(material_files("材料", &text).is_err());
    }

    #[test]
    fn today_is_iso_for_deadline_validation() {
        let value = today();
        assert_eq!(value.len(), 10, "日期基准必须是 YYYY-MM-DD：{value}");
        assert!(crate::time_util::NaiveDate::parse_from_str(&value, "%Y-%m-%d").is_ok());
    }

    #[test]
    fn whitespace_only_chunk_does_not_invalidate_material() {
        let text = format!("{}台账待整理", " ".repeat(MAX_MATERIAL_BYTES));
        let files = material_files("材料", &text).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].text, "台账待整理");
        let temp = tempfile::tempdir().unwrap();
        super::super::materials::write_all(temp.path(), &files).unwrap();
    }

    use super::super::recovery::test_support::{
        config_dir_guard, fake_config, job_resume_fake_runtime, nonwriting_workspace,
    };

    fn task_store_path(temp: &std::path::Path) -> PathBuf {
        let path = temp.join("tasks.sqlite");
        drop(Store::open(&path).unwrap());
        path
    }

    fn extract_context_json(title: &str, source: &str) -> TaskExtractContext {
        TaskExtractContext {
            kind: EXTRACT_CONTEXT_KIND.to_string(),
            title: title.to_string(),
            source: source.to_string(),
            source_ref: String::new(),
            rerun: None,
        }
    }

    #[test]
    fn task_extract_context_legacy_json_defaults_and_origin_roundtrip() {
        // 旧版 job-context.json 没有 source_ref / rerun：兼容为默认空来源与非重新识别。
        let legacy =
            r#"{"kind":"task_extract","title":"本周台账","source":"办公室负责台账整理。"}"#;
        let parsed: TaskExtractContext = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.source_ref, "");
        assert_eq!(parsed.rerun, None);

        let (_temp, _guard) = config_dir_guard();
        let config = fake_config("model-a");
        let source = "办公室负责台账整理，11月20日完成。";
        let ws = nonwriting_workspace(
            EXTRACT_DOC_KEY,
            "任务整理",
            pi_skills::TASK_EXTRACT_SKILL,
            &config,
            "model-a",
            "整理这批材料",
            &material_files("本周台账", source).unwrap(),
        );
        // 先写旧格式（不含新字段）也能通过 resume_extract_context 读出默认值。
        std::fs::write(
            ws.run.join(super::super::recovery::JOB_CONTEXT_FILE),
            legacy.replace("办公室负责台账整理。", source),
        )
        .unwrap();
        let restored = resume_extract_context(&ws.label).unwrap();
        assert_eq!(restored.title, "本周台账");
        assert_eq!(restored.source, source);
        assert_eq!(restored.source_ref, "");
        assert_eq!(restored.rerun, None);

        // 新字段随上下文落盘并完整读回。
        super::super::recovery::write_job_context(
            &ws,
            &TaskExtractContext {
                kind: EXTRACT_CONTEXT_KIND.to_string(),
                title: "本周台账".to_string(),
                source: source.to_string(),
                source_ref: "knowledge:42".to_string(),
                rerun: Some("src-123".to_string()),
            },
        )
        .unwrap();
        let restored = resume_extract_context(&ws.label).unwrap();
        assert_eq!(restored.source_ref, "knowledge:42");
        assert_eq!(restored.rerun.as_deref(), Some("src-123"));
        assert_eq!(
            resume_job_source(&ws.label).unwrap(),
            ("本周台账".to_string(), source.to_string())
        );
    }

    #[test]
    fn resume_job_source_reads_matching_context_and_rejects_mismatch() {
        let (_temp, _guard) = config_dir_guard();
        let config = fake_config("model-a");
        let source = "办公室负责本周完成台账整理。";
        let materials = material_files("本周台账", source).unwrap();
        let ws = nonwriting_workspace(
            EXTRACT_DOC_KEY,
            "任务整理",
            pi_skills::TASK_EXTRACT_SKILL,
            &config,
            "model-a",
            "整理这批材料",
            &materials,
        );
        super::super::recovery::write_job_context(&ws, &extract_context_json("本周台账", source))
            .unwrap();
        assert_eq!(
            resume_job_source(&ws.label).unwrap(),
            ("本周台账".to_string(), source.to_string())
        );

        // 填写上下文：title 为空串、source 为填写原文。
        let fill_source = "张三负责台账复核，11月15日完成。";
        let fill_ws = nonwriting_workspace(
            FILL_DOC_KEY,
            "任务填写",
            pi_skills::TASK_FILL_SKILL,
            &config,
            "model-a",
            "填写这张表单",
            &material_files("填写材料", fill_source).unwrap(),
        );
        super::super::recovery::write_job_context(
            &fill_ws,
            &TaskFillContext {
                kind: FILL_CONTEXT_KIND.to_string(),
                draft_id: "task-42".into(),
                source: fill_source.to_string(),
            },
        )
        .unwrap();
        assert_eq!(
            resume_job_source(&fill_ws.label).unwrap(),
            ("task-42".to_string(), fill_source.to_string())
        );

        // 篡改 source 使重切材料哈希对不上 -> 拒绝。
        super::super::recovery::write_job_context(
            &fill_ws,
            &TaskFillContext {
                kind: FILL_CONTEXT_KIND.to_string(),
                draft_id: "task-42".into(),
                source: "被换掉的原文".into(),
            },
        )
        .unwrap();
        assert!(resume_job_source(&fill_ws.label).is_err());

        // 非任务记录与不存在标签 -> 中文 Err，不 panic。
        assert!(resume_job_source("pi/workspaces/doc-999/run-none").is_err());
    }

    #[test]
    fn task_resume_prechecks_reject_wrong_kind_skill_label_and_model_without_host() {
        let (temp, _guard) = config_dir_guard();
        let config = fake_config("model-a");
        let source = "办公室负责本周完成台账整理。";
        let ws = nonwriting_workspace(
            EXTRACT_DOC_KEY,
            "任务整理",
            pi_skills::TASK_EXTRACT_SKILL,
            &config,
            "model-a",
            "整理这批材料",
            &material_files("本周台账", source).unwrap(),
        );
        super::super::recovery::write_job_context(&ws, &extract_context_json("本周台账", source))
            .unwrap();
        let store_path = task_store_path(temp.path());
        let cancel = Arc::new(AtomicBool::new(false));

        // 拿任务整理标签去恢复任务填写 -> kind 不符，在定位运行时之前拒绝。
        assert!(
            resume_fill_with_runtime(
                config.clone(),
                store_path.clone(),
                &ws.label,
                cancel.clone(),
                |_| {},
                None
            )
            .is_err()
        );
        // 不存在的标签。
        assert!(
            resume_extract_with_runtime(
                config.clone(),
                store_path.clone(),
                "pi/workspaces/doc-999/run-nope",
                cancel.clone(),
                |_| {},
                None,
            )
            .is_err()
        );
        // 当前模型与记录不一致。
        let other_model = fake_config("model-b");
        assert!(
            resume_extract_with_runtime(
                other_model,
                store_path.clone(),
                &ws.label,
                cancel.clone(),
                |_| {},
                None,
            )
            .is_err()
        );
        // 记录技能被改成其它技能。
        let mut tampered = PiRunRecord::read_from(&ws.run).unwrap();
        tampered.skill = Some(pi_skills::TASK_FILL_SKILL.into());
        tampered.write(&ws).unwrap();
        assert!(
            resume_extract_with_runtime(
                config.clone(),
                store_path.clone(),
                &ws.label,
                cancel.clone(),
                |_| {},
                None,
            )
            .is_err()
        );
        assert_eq!(
            PiRunRecord::read_from(&ws.run).unwrap().status,
            PiRunStatus::Failed,
            "前置拒绝不应把记录改成 Running，也不启动模型"
        );
    }

    #[test]
    fn task_resume_end_to_end_fake_host_uses_record_system_date_and_replays_receipt() {
        let (temp, _guard) = config_dir_guard();
        let Some(runtime_extract) = job_resume_fake_runtime(
            temp.path(),
            "2025-11-10",
            "task",
            "work/task.json",
            r#"{"mode":"extract","items":[{"kind":"new_task","task_id":null,"name":"台账整理","owner":"李四","progress":null,"next_step":null,"risks":null,"deadline":null,"speaker":null,"about":null,"note":null,"evidence":"办公室负责本周完成台账整理"}],"notes":[]}"#,
        ) else {
            eprintln!("跳过：本机没有 Node");
            return;
        };
        let config = fake_config("model-a");
        let store_path = task_store_path(temp.path());
        let cancel = Arc::new(AtomicBool::new(false));
        let source = "办公室负责本周完成台账整理。";
        let ws = nonwriting_workspace(
            EXTRACT_DOC_KEY,
            "任务整理",
            pi_skills::TASK_EXTRACT_SKILL,
            &config,
            "model-a",
            "整理这批材料（今天日期：2025-11-10）",
            &material_files("本周台账", source).unwrap(),
        );
        super::super::recovery::write_job_context(&ws, &extract_context_json("本周台账", source))
            .unwrap();

        // 找回复核：Failed 可被捞出，恢复成功变为 Delivered 后不再被自动捞出。
        assert!(
            super::super::recovery::find_recoverable_job_run(EXTRACT_DOC_KEY, "任务整理").is_some()
        );
        let done = resume_extract_with_runtime(
            config.clone(),
            store_path.clone(),
            &ws.label,
            cancel.clone(),
            |_| {},
            Some(runtime_extract),
        )
        .expect("假 host 恢复应交付任务整理结果");
        assert_eq!(done.proposals.len(), 1);
        assert_eq!(done.proposals[0].name.as_deref(), Some("台账整理"));
        assert_eq!(
            PiRunRecord::read_from(&ws.run).unwrap().status,
            PiRunStatus::Delivered
        );
        assert!(
            super::super::recovery::find_recoverable_job_run(EXTRACT_DOC_KEY, "任务整理").is_none()
        );

        // 预置回执重放 + 跨午夜日期基准：record.system_date = 2025-11-10，
        // 若误用当天日期（已晚于 2025-11-15），「11月15日」复核会把期限丢弃。
        let Some(runtime_fill) =
            job_resume_fake_runtime(temp.path(), "2025-11-10", "task", "work/task.json", "")
        else {
            return;
        };
        let fill_source = "台账核对工作需在11月15日完成。";
        let fill_ws = nonwriting_workspace(
            FILL_DOC_KEY,
            "任务填写",
            pi_skills::TASK_FILL_SKILL,
            &config,
            "model-a",
            "填写表单（今天日期：2025-11-10）",
            &material_files("填写材料", fill_source).unwrap(),
        );
        super::super::recovery::write_job_context(
            &fill_ws,
            &TaskFillContext {
                kind: FILL_CONTEXT_KIND.to_string(),
                draft_id: "task-e2e".into(),
                source: fill_source.to_string(),
            },
        )
        .unwrap();
        let delivery_json = r#"{"mode":"fill","fields":{"name":null,"owner":null,"progress":null,"next_step":null,"deadline":"2025-11-15","risks":null},"others":0}"#;
        let content_bytes = delivery_json.as_bytes();
        std::fs::write(fill_ws.run.join("final.json"), delivery_json).unwrap();
        std::fs::write(
            fill_ws.run.join("receipt.json"),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "runId": PiRunRecord::read_from(&fill_ws.run).unwrap().run_id,
                "requestId": PiRunRecord::read_from(&fill_ws.run).unwrap().request_id,
                "kind": "task",
                "path": "work/task.json",
                "sha256": super::super::sha256_hex(delivery_json),
                "bytes": content_bytes.len(),
                "summary": "预置回执重放",
                "callId": "pre-c1",
                "at": "2025-11-10T23:59:00+08:00",
            }))
            .unwrap(),
        )
        .unwrap();

        let filled = resume_fill_with_runtime(
            config,
            store_path,
            &fill_ws.label,
            cancel,
            |_| {},
            Some(runtime_fill),
        )
        .expect("启动前已有回执应由 host 重放并通过填回复核");
        let deadline = filled.fill.deadline.expect("按记录日期复核期限应保留");
        assert_eq!(deadline.value, "2025-11-15");
        // 有效交付的回执重放：仍是原回执（未调模型重新交付），运行记录保持 Delivered。
        let replayed_receipt = super::super::recovery::read_receipt(
            &fill_ws.run,
            &PiRunRecord::read_from(&fill_ws.run).unwrap().run_id,
        )
        .unwrap()
        .unwrap();
        assert_eq!(replayed_receipt.call_id, "pre-c1");
        assert_eq!(
            PiRunRecord::read_from(&fill_ws.run).unwrap().status,
            PiRunStatus::Delivered
        );
    }

    #[test]
    fn semantic_bad_delivery_becomes_recoverable_failed_and_resume_does_not_replay_bad_receipt() {
        let (temp, _guard) = config_dir_guard();
        let bad_json = r#"{"mode":"extract","items":"不是数组"}"#;
        let Some(runtime_bad) = job_resume_fake_runtime(
            temp.path(),
            "2025-11-10",
            "task",
            "work/task.json",
            bad_json,
        ) else {
            eprintln!("跳过：本机没有 Node");
            return;
        };
        let config = fake_config("model-a");
        let store_path = task_store_path(temp.path());
        let cancel = Arc::new(AtomicBool::new(false));
        let source = "办公室负责本周完成台账整理。";
        let ws = nonwriting_workspace(
            EXTRACT_DOC_KEY,
            "任务整理",
            pi_skills::TASK_EXTRACT_SKILL,
            &config,
            "model-a",
            "整理这批材料（今天日期：2025-11-10）",
            &material_files("本周台账", source).unwrap(),
        );
        super::super::recovery::write_job_context(&ws, &extract_context_json("本周台账", source))
            .unwrap();

        // 第一次恢复：假 host 交回 JSON 合法但语义复核不过的交付；`process::run` 先写 Delivered，
        // `finish_extract` 复核失败必须把记录退回 Failed 并隔离坏回执。
        let Err(error) = resume_extract_with_runtime(
            config.clone(),
            store_path.clone(),
            &ws.label,
            cancel.clone(),
            |_| {},
            Some(runtime_bad),
        ) else {
            panic!("语义坏交付必须报错，不能被采纳");
        };
        let record = PiRunRecord::read_from(&ws.run).unwrap();
        assert_eq!(
            record.status,
            PiRunStatus::Failed,
            "语义失败应标回 Failed：{error}"
        );
        assert!(
            record.message.contains("语义复核"),
            "失败原因应写明语义复核：{}",
            record.message
        );
        assert!(record.receipt.is_none(), "坏交付的回执摘要应从记录里清掉");
        assert!(
            !record.delivery_rejected,
            "语义失败不等于拒收，必须允许恢复"
        );
        assert!(
            !ws.run.join("receipt.json").exists(),
            "已知坏回执 receipt.json 不能留在原位，否则 host resume 会原样重放"
        );
        let quarantined: Vec<_> = std::fs::read_dir(ws.run.join("rejected-receipts"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .collect();
        assert_eq!(quarantined.len(), 1, "坏回执应被隔离保留一份备查");

        // 恢复入口能捞出这条失败作业，且前置校验（含 replayable_delivered 分支）通过。
        let found = super::super::recovery::find_recoverable_job_run(EXTRACT_DOC_KEY, "任务整理")
            .expect("语义失败后的作业应出现在可恢复列表里");
        assert_eq!(found.workspace, ws.label);
        assert!(
            super::super::recovery::prepare_job_resume(
                &ws.label,
                EXTRACT_DOC_KEY,
                "任务整理",
                pi_skills::TASK_EXTRACT_SKILL,
                &config.pi_model.provider_id,
                "model-a",
            )
            .is_ok(),
            "标回 Failed 且回执已隔离后应通过恢复前置校验"
        );

        // 第二次恢复：假 host 在无 receipt.json 时走模型续跑分支交回好交付；若仍重放旧坏回执会再次 Err。
        let good_json = r#"{"mode":"extract","items":[{"kind":"new_task","task_id":null,"name":"台账整理","owner":"李四","progress":null,"next_step":null,"risks":null,"deadline":null,"speaker":null,"about":null,"note":null,"evidence":"办公室负责本周完成台账整理"}],"notes":[]}"#;
        let Some(runtime_good) = job_resume_fake_runtime(
            temp.path(),
            "2025-11-10",
            "task",
            "work/task.json",
            good_json,
        ) else {
            return;
        };
        let done = resume_extract_with_runtime(
            config,
            store_path,
            &ws.label,
            cancel,
            |_| {},
            Some(runtime_good),
        )
        .expect("隔离坏回执后恢复应走重新生成并成功交付好结果");
        assert_eq!(done.proposals.len(), 1);
        assert_eq!(done.proposals[0].name.as_deref(), Some("台账整理"));
        assert_eq!(
            PiRunRecord::read_from(&ws.run).unwrap().status,
            PiRunStatus::Delivered
        );
    }
}
