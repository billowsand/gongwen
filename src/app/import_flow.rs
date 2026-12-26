//! 统一导入会话层：凭证策略、批队列密码重试、`WorkspaceGuard` 与原子提交助手。
//!
//! 与 `export_flow.rs` 的分工对标统一导出：
//! - 容器字节、预算与错误分类在 `crate::import`（纯逻辑、无 egui）；
//! - 本模块在后台 worker 线程做「读文件 + 解密/解包 + 业务解析」，`GongwenApp` 主线程只负责
//!   推进队列、弹统一密码框（复用 `InboundPasswordPrompt` 外观）和做提交前守卫校验与写库。

use std::any::Any;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use eframe::egui;
use zeroize::Zeroizing;

use crate::app::GongwenApp;
use crate::import::{
    ContainerKind, ImportEntry, ImportFailure, InboundBudget, decrypt_office,
    is_office_agile_encrypted, probe_kind, read_7z, read_limited,
};
use crate::storage::{self, DataSlot};
use crate::vault::{self, KeyHandle};

pub(crate) const MAX_BATCH_FILES: usize = 256;

/// 跨模块统一的导入工作区守卫：槽位 + 同一次解锁身份（`unlock_id`），且未在锁定写入冻结中。
/// 只在主线程校验（`capture` 时捕获句柄，不依赖 worker 线程的线程局部句柄）。
#[derive(Clone)]
pub(crate) struct WorkspaceGuard {
    pub(crate) slot: DataSlot,
    pub(crate) unlock: Option<KeyHandle>,
}

impl WorkspaceGuard {
    pub(crate) fn capture() -> Self {
        Self {
            slot: storage::current_slot(),
            unlock: vault::key_handle(),
        }
    }

    pub(crate) fn verify(&self) -> Result<(), ImportFailure> {
        if !crate::vault::workspace_matches(self.unlock.as_ref(), self.slot) {
            return Err(ImportFailure::WorkspaceChanged);
        }
        Ok(())
    }

    #[cfg(test)]
    fn verify_parts(
        &self,
        current_slot: DataSlot,
        unlocked_matches: bool,
    ) -> Result<(), ImportFailure> {
        if self.slot != current_slot || !unlocked_matches {
            return Err(ImportFailure::WorkspaceChanged);
        }
        Ok(())
    }
}

/// 后台工作线程上下文快照：在**父线程**捕获完整 `KeyHandle`（保留 `unlock_id`）
/// 与当前配置目录（测试下为测试目录），worker 启动时通过 [`Self::enter`] 装入
/// 本线程局部。绝不使用 `set_key_handle_for_slot`（那会重新生成 `unlock_id` 并在
/// 非测试构建污染进程全局句柄，导致 worker 的 `same_unlock` 与 `workspace_matches`
/// 误报失败、其它持旧句柄任务被打失效）。
pub(crate) struct WorkerContextSnapshot {
    unlock: Option<KeyHandle>,
    #[cfg(test)]
    config_dir: Option<std::path::PathBuf>,
}

impl WorkerContextSnapshot {
    pub(crate) fn capture() -> Self {
        Self {
            unlock: vault::key_handle(),
            #[cfg(test)]
            config_dir: storage::config_dir().ok(),
        }
    }

    pub(crate) fn enter(&self) -> WorkerContextScope {
        #[cfg(test)]
        if let Some(dir) = self.config_dir.clone() {
            storage::set_test_config_dir_in_current_thread(dir);
        }
        WorkerContextScope {
            _handle: vault::enter_worker_handle(self.unlock.clone()),
        }
    }
}

/// RAII 作用域：退出 worker 闭包时清除本线程句柄覆盖与测试配置目录覆盖。
pub(crate) struct WorkerContextScope {
    _handle: vault::WorkerHandleGuard,
}

impl Drop for WorkerContextScope {
    fn drop(&mut self) {
        #[cfg(test)]
        storage::set_test_config_dir(None);
    }
}

/// 凭证策略：先尝试候选密码（显式初始密码 / 已保存导出密码 / 空密码探测），
/// 都解不开才弹统一密码框；用户输入的密码直接精确重试，错了不预填。
#[derive(Clone)]
pub(crate) struct CredentialPolicy {
    pub try_saved_password: bool,
    pub label: String,
    pub empty_password_probe: bool,
    /// 调用方已知的候选密码（例如特定业务记住的密码），优先级最高。
    pub first_password: Option<String>,
}

impl Default for CredentialPolicy {
    fn default() -> Self {
        Self {
            try_saved_password: true,
            label: "导出密码".into(),
            empty_password_probe: true,
            first_password: None,
        }
    }
}

/// 导入来源：磁盘文件路径（worker 内按预算读取）或内存字节（已在上层有界读入）。
pub(crate) enum ImportSource {
    Path(PathBuf),
    /// 已在内存中的字节来源（供内存导入调用方与测试构造）。
    #[allow(dead_code)]
    Bytes {
        label: String,
        bytes: Arc<[u8]>,
    },
}

impl ImportSource {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Path(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            Self::Bytes { label, .. } => label.clone(),
        }
    }
}

impl From<PathBuf> for ImportSource {
    fn from(path: PathBuf) -> Self {
        Self::Path(path)
    }
}

impl From<&Path> for ImportSource {
    fn from(path: &Path) -> Self {
        Self::Path(path.to_path_buf())
    }
}

/// 解密/解包后的容器内容，供业务 `prepare` 闭包解析。
pub(crate) enum DecodedBody {
    /// 非 7z / 非 Agile 加密的原始字节（明文、ZIP、PDF、旧版二进制 Office 等）。
    Raw(Vec<u8>),
    /// 7z 解出的全部普通文件条目（重名与路径安全已由框架校验）。
    Archive(Vec<ImportEntry>),
    /// Office Agile 解密后的 OOXML 字节。
    Office(Vec<u8>),
}

impl DecodedBody {
    pub(crate) fn into_raw(self) -> Option<Vec<u8>> {
        match self {
            Self::Raw(bytes) | Self::Office(bytes) => Some(bytes),
            Self::Archive(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn into_archive(self) -> Option<Vec<ImportEntry>> {
        match self {
            Self::Archive(entries) => Some(entries),
            _ => None,
        }
    }
}

/// 交给 worker 内业务解析闭包的已开容器视图。
pub(crate) struct PreparedPayload {
    pub source_label: String,
    /// 磁盘文件来源时的完整路径（内存字节来源为 None）。
    pub source_path: Option<PathBuf>,
    pub body: DecodedBody,
}

struct QueueItem {
    source: ImportSource,
    label: String,
    cached_raw: Option<Arc<[u8]>>,
}

enum PasswordMode {
    Candidates(Vec<String>),
    Exact(String),
}

struct WorkerDone {
    token: u64,
    raw: Arc<[u8]>,
    result: Result<Box<dyn Any + Send>, ImportFailure>,
}

type PrepareFn =
    Arc<dyn Fn(PreparedPayload) -> Result<Box<dyn Any + Send>, ImportFailure> + Send + Sync>;
type ReadyFn =
    Box<dyn FnMut(&mut GongwenApp, Box<dyn Any + Send>, &WorkspaceGuard) -> Result<String, String>>;
type FinishFn = Box<dyn FnOnce(&mut GongwenApp, &ImportSummary)>;

/// 批量导入的最终统计与结果摘要。
#[derive(Debug, Clone, Default)]
pub(crate) struct ImportSummary {
    pub imported: usize,
    pub failed: usize,
    pub cancelled: bool,
    pub remaining: usize,
    pub errors: Vec<String>,
}

struct ActiveItem {
    token: u64,
    item: QueueItem,
    awaiting_password: bool,
    retried_password: bool,
}

/// 单业务一类导入会话（内部对结果类型擦除，可统一放进 `GongwenApp.import_sessions` 按帧轮询）。
/// 同一批 `sources` 共享预算、凭证策略与解析闭包，每个包独立记录密码尝试上下文。
pub(crate) struct ImportSession {
    id: u64,
    ctx: egui::Context,
    pub title: String,
    tag: Option<&'static str>,
    budget: InboundBudget,
    credentials: CredentialPolicy,
    pub guard: WorkspaceGuard,
    prepare: PrepareFn,
    on_ready: ReadyFn,
    on_finish: Option<FinishFn>,
    queue: VecDeque<QueueItem>,
    active: Option<ActiveItem>,
    rx: mpsc::Receiver<WorkerDone>,
    tx: mpsc::Sender<WorkerDone>,
    saved_password: Option<Zeroizing<String>>,
    summary: ImportSummary,
    last_ok_status: Option<String>,
    notice_for_prompt: Option<String>,
    cancelled: bool,
    finished: bool,
    /// 超出 `MAX_BATCH_FILES` 未排入队列的文件数，结束时显式报告，绝不静默吞掉。
    overflow_files: usize,
}

static NEXT_IMPORT_SESSION_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static NEXT_WORKER_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_session_id() -> u64 {
    NEXT_IMPORT_SESSION_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn next_token() -> u64 {
    NEXT_WORKER_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn read_saved_password() -> Option<Zeroizing<String>> {
    crate::export::protection::Protection::saved_password()
        .ok()
        .flatten()
        .map(|p| Zeroizing::new(p.password_text().to_owned()))
}

impl ImportSession {
    pub(crate) fn new<T, F, R>(
        ctx: egui::Context,
        title: impl Into<String>,
        sources: Vec<ImportSource>,
        budget: InboundBudget,
        credentials: CredentialPolicy,
        prepare: F,
        on_ready: R,
    ) -> Self
    where
        T: Send + 'static,
        F: Fn(PreparedPayload) -> Result<T, ImportFailure> + Send + Sync + 'static,
        R: FnMut(&mut GongwenApp, T, &WorkspaceGuard) -> Result<String, String> + 'static,
    {
        Self::with_guard(
            WorkspaceGuard::capture(),
            ctx,
            title,
            sources,
            budget,
            credentials,
            prepare,
            on_ready,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn with_guard<T, F, R>(
        guard: WorkspaceGuard,
        ctx: egui::Context,
        title: impl Into<String>,
        sources: Vec<ImportSource>,
        budget: InboundBudget,
        credentials: CredentialPolicy,
        prepare: F,
        on_ready: R,
    ) -> Self
    where
        T: Send + 'static,
        F: Fn(PreparedPayload) -> Result<T, ImportFailure> + Send + Sync + 'static,
        R: FnMut(&mut GongwenApp, T, &WorkspaceGuard) -> Result<String, String> + 'static,
    {
        let prepare: PrepareFn = Arc::new(move |payload| {
            prepare(payload).map(|value| Box::new(value) as Box<dyn Any + Send>)
        });
        let mut typed_ready = on_ready;
        let on_ready: ReadyFn = Box::new(move |app, boxed, guard| match boxed.downcast::<T>() {
            Ok(value) => typed_ready(app, *value, guard),
            Err(_) => Err("内部导入结果类型不匹配".into()),
        });
        let overflow_files = sources.len().saturating_sub(MAX_BATCH_FILES);
        let queue: VecDeque<QueueItem> = sources
            .into_iter()
            .take(MAX_BATCH_FILES)
            .map(|source| QueueItem {
                label: source.label(),
                source,
                cached_raw: None,
            })
            .collect();
        let (tx, rx) = mpsc::channel();
        Self {
            id: next_session_id(),
            ctx,
            title: title.into(),
            tag: None,
            budget,
            credentials,
            guard,
            prepare,
            on_ready,
            on_finish: None,
            queue,
            active: None,
            rx,
            tx,
            saved_password: read_saved_password(),
            summary: ImportSummary::default(),
            last_ok_status: None,
            notice_for_prompt: None,
            cancelled: false,
            finished: false,
            overflow_files,
        }
    }

    pub(crate) fn with_on_finish(
        mut self,
        on_finish: impl FnOnce(&mut GongwenApp, &ImportSummary) + 'static,
    ) -> Self {
        self.on_finish = Some(Box::new(on_finish));
        self
    }

    /// 业务标签（如 `"vocabulary-xlsx"`）：用于调用方按业务类型防止重复投递并发会话。
    pub(crate) fn with_tag(mut self, tag: &'static str) -> Self {
        self.tag = Some(tag);
        self
    }

    pub(crate) fn has_tag(&self, tag: &str) -> bool {
        self.tag == Some(tag)
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    /// 会话内候选密码列表（纯逻辑，便于单测验证顺序与去重）。
    fn initial_candidates(&self) -> Vec<String> {
        let mut candidates: Vec<String> = Vec::new();
        let mut push = |pw: &str| {
            if !candidates.iter().any(|existing| existing == pw) {
                candidates.push(pw.to_owned());
            }
        };
        if let Some(pw) = self.credentials.first_password.as_deref() {
            push(pw);
        }
        if self.credentials.try_saved_password
            && let Some(saved) = self.saved_password.as_deref()
            && !saved.is_empty()
        {
            push(saved);
        }
        if self.credentials.empty_password_probe {
            push("");
        }
        candidates
    }

    fn start_worker(&mut self, mode: PasswordMode) {
        let token = next_token();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let budget = self.budget;
        let prepare = Arc::clone(&self.prepare);
        let worker_ctx = WorkerContextSnapshot::capture();
        let full_path = self
            .active
            .as_ref()
            .and_then(|active| match &active.item.source {
                ImportSource::Path(p) => Some(p.clone()),
                ImportSource::Bytes { .. } => None,
            });
        let (label, cached_raw, source_path, source_mem_bytes) = match self.active.as_ref() {
            Some(active) => {
                let path = match &active.item.source {
                    ImportSource::Path(p) => Some(p.clone()),
                    ImportSource::Bytes { .. } => None,
                };
                let mem = match &active.item.source {
                    ImportSource::Bytes { bytes, .. } => Some(Arc::clone(bytes)),
                    ImportSource::Path(_) => None,
                };
                (
                    active.item.label.clone(),
                    active.item.cached_raw.clone(),
                    path,
                    mem,
                )
            }
            None => return,
        };
        std::thread::spawn(move || {
            let _worker_scope = worker_ctx.enter();
            let raw: Arc<[u8]> = if let Some(cached) = cached_raw {
                cached
            } else if let Some(mem) = source_mem_bytes {
                mem
            } else if let Some(path) = source_path {
                match read_limited(&path, budget.max_file_bytes, &label) {
                    Ok(bytes) => Arc::from(bytes),
                    Err(error) => {
                        let _ = tx.send(WorkerDone {
                            token,
                            raw: Arc::from(&[][..]),
                            result: Err(error),
                        });
                        ctx.request_repaint();
                        return;
                    }
                }
            } else {
                Arc::from(&[][..])
            };
            let result = run_open_and_prepare(&raw, &budget, &label, full_path, mode, &prepare);
            let _ = tx.send(WorkerDone { token, raw, result });
            ctx.request_repaint();
        });
        if let Some(active) = self.active.as_mut() {
            active.token = token;
        }
    }

    fn pump(&mut self, app: &mut GongwenApp) {
        if self.finished {
            return;
        }
        // 同一时刻至多一个在跑 worker，这里排空已到达事件即可。
        let events: Vec<WorkerDone> = self.rx.try_iter().collect();
        for done in events {
            self.handle_worker_done(app, done);
            if self.finished {
                return;
            }
        }

        if self.guard.verify().is_err() {
            self.finish_workspace_changed(app);
            return;
        }
        if self.cancelled {
            self.finish_session(app);
            return;
        }
        if self.active.is_some() {
            // 有在跑 worker 或已弹密码框等用户输入：低频兜底刷新（worker 完成也会 request_repaint）。
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        let Some(next) = self.queue.pop_front() else {
            self.finish_session(app);
            return;
        };
        self.notice_for_prompt = None;
        self.active = Some(ActiveItem {
            token: 0,
            item: next,
            awaiting_password: false,
            retried_password: false,
        });
        let candidates = self.initial_candidates();
        self.start_worker(PasswordMode::Candidates(candidates));
    }

    fn handle_worker_done(&mut self, app: &mut GongwenApp, done: WorkerDone) {
        let matches_active = self
            .active
            .as_ref()
            .is_some_and(|active| active.token == done.token);
        if !matches_active || self.finished {
            return;
        }
        if let Some(active) = self.active.as_mut() {
            active.item.cached_raw = Some(done.raw);
        }
        match done.result {
            Ok(value) => {
                if self.guard.verify().is_err() {
                    self.finish_workspace_changed(app);
                    return;
                }
                let item_label = self.active.take().map(|a| a.item.label).unwrap_or_default();
                match (self.on_ready)(app, value, &self.guard) {
                    Ok(status) => {
                        self.summary.imported += 1;
                        app.status = status.clone();
                        self.last_ok_status = Some(status);
                    }
                    Err(error) => {
                        self.summary.failed += 1;
                        self.summary.errors.push(format!("{item_label}：{error}"));
                    }
                }
            }
            Err(error) if error.is_password_retryable() => {
                let retried = self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.retried_password);
                self.notice_for_prompt = if retried {
                    Some("密码不正确，请重试。".into())
                } else {
                    None
                };
                if let Some(active) = self.active.as_mut() {
                    active.awaiting_password = true;
                }
                self.open_password_prompt(app);
            }
            Err(error) => {
                let item_label = self.active.take().map(|a| a.item.label).unwrap_or_default();
                self.summary.failed += 1;
                self.summary.errors.push(format!("{item_label}：{error}"));
            }
        }
    }

    fn open_password_prompt(&mut self, app: &mut GongwenApp) {
        let session_id = self.id;
        let item_name = self
            .active
            .as_ref()
            .map(|a| a.item.label.clone())
            .unwrap_or_default();
        let subtitle = format!("文件：{item_name}\n请输入{}", self.credentials.label);
        let notice = self.notice_for_prompt.clone();
        let title = if self.title.is_empty() {
            self.credentials.label.clone()
        } else {
            format!("{} - {}", self.title, self.credentials.label)
        };
        app.request_inbound_password_full(
            title,
            subtitle,
            notice,
            "",
            move |app, password| {
                app.import_password_submitted(session_id, password);
            },
            move |app| {
                app.import_password_cancelled(session_id);
            },
        );
    }

    fn on_password_submitted(&mut self, password: String) {
        if self.finished || self.cancelled {
            return;
        }
        let is_awaiting = self
            .active
            .as_ref()
            .is_some_and(|active| active.awaiting_password);
        if !is_awaiting {
            return;
        }
        if let Some(active) = self.active.as_mut() {
            active.awaiting_password = false;
            active.retried_password = true;
        }
        self.start_worker(PasswordMode::Exact(password));
    }

    fn cancel_by_user(&mut self, app: &mut GongwenApp) {
        if self.finished || self.cancelled {
            return;
        }
        self.summary.remaining = self.queue.len() + usize::from(self.active.is_some());
        self.summary.cancelled = true;
        self.cancelled = true;
        self.active = None;
        self.queue.clear();
        self.finish_session(app);
    }

    fn finish_workspace_changed(&mut self, app: &mut GongwenApp) {
        self.cancelled = true;
        self.active = None;
        self.queue.clear();
        self.summary.remaining = 0;
        self.summary.cancelled = true;
        app.status = format!(
            "工作区已切换或锁定，已取消「{}」剩余导入；此前已导入的 {} 项保留。",
            self.title, self.summary.imported
        );
        self.finish_callbacks_only(app);
    }

    fn finish_session(&mut self, app: &mut GongwenApp) {
        if self.finished {
            return;
        }
        if !self.cancelled && self.overflow_files > 0 {
            self.summary.failed += self.overflow_files;
            self.summary.errors.push(format!(
                "另有 {} 个文件超出单次 {} 个上限未导入，请分批选择",
                self.overflow_files, MAX_BATCH_FILES
            ));
        }
        self.overflow_files = 0;
        if self.cancelled {
            self.summary.cancelled = true;
        } else {
            self.summary.remaining = 0;
        }
        self.finished = true;

        if self.cancelled {
            app.status = format!(
                "已取消后续密码输入：「{}」已导入 {} 项保留，剩余 {} 项未导入。",
                self.title, self.summary.imported, self.summary.remaining
            );
        } else if self.summary.failed > 0 {
            let shown: Vec<&str> = self
                .summary
                .errors
                .iter()
                .take(3)
                .map(String::as_str)
                .collect();
            let more = if self.summary.errors.len() > 3 {
                format!("（另有 {} 项）", self.summary.errors.len() - 3)
            } else {
                String::new()
            };
            app.status = format!(
                "「{}」已导入 {} 项、失败 {} 项：{}{}",
                self.title,
                self.summary.imported,
                self.summary.failed,
                shown.join("；"),
                more
            );
        } else if let Some(status) = self.last_ok_status.take() {
            app.status = status;
        }
        self.finish_callbacks_only(app);
    }

    fn finish_callbacks_only(&mut self, app: &mut GongwenApp) {
        self.finished = true;
        if let Some(on_finish) = self.on_finish.take() {
            on_finish(app, &self.summary);
        }
    }
}

fn open_with_password(
    raw: &[u8],
    password: &str,
    budget: &InboundBudget,
) -> Result<DecodedBody, ImportFailure> {
    match probe_kind(raw) {
        ContainerKind::SevenZ => read_7z(raw, password, budget).map(DecodedBody::Archive),
        ContainerKind::OfficeCompound if is_office_agile_encrypted(raw) => {
            decrypt_office(raw, password).map(DecodedBody::Office)
        }
        _ => Ok(DecodedBody::Raw(raw.to_vec())),
    }
}

fn run_open_and_prepare(
    raw: &[u8],
    budget: &InboundBudget,
    label: &str,
    source_path: Option<PathBuf>,
    mode: PasswordMode,
    prepare: &PrepareFn,
) -> Result<Box<dyn Any + Send>, ImportFailure> {
    if raw.len() as u64 > budget.max_file_bytes {
        return Err(ImportFailure::TooLarge(format!(
            "{label}超过 {} MiB 上限",
            budget.max_file_bytes / 1024 / 1024
        )));
    }
    let passwords: Vec<Zeroizing<String>> = match mode {
        PasswordMode::Candidates(candidates) => {
            candidates.into_iter().map(Zeroizing::new).collect()
        }
        PasswordMode::Exact(pw) => vec![Zeroizing::new(pw)],
    };
    for password in &passwords {
        match open_with_password(raw, password, budget) {
            Ok(body) => {
                let payload = PreparedPayload {
                    source_label: label.to_owned(),
                    source_path,
                    body,
                };
                return prepare(payload);
            }
            Err(error) if error.is_password_retryable() => continue,
            Err(error) => return Err(error),
        }
    }
    Err(ImportFailure::WrongPassword)
}

impl GongwenApp {
    /// 投递一个统一导入会话到主线程轮询列表，返回会话 id。
    pub(crate) fn start_import_session(&mut self, session: ImportSession) -> u64 {
        let id = session.id();
        self.import_sessions.push(session);
        id
    }

    /// 是否已有带指定业务标签的导入会话尚未结束（用于同业务防并发，替代手写占位标记）。
    pub(crate) fn has_import_session_tag(&self, tag: &str) -> bool {
        self.import_sessions
            .iter()
            .any(|session| session.has_tag(tag))
    }

    pub(crate) fn poll_import_sessions(&mut self, ctx: &egui::Context) {
        self.poll_background_tasks(ctx);
        if !self.import_sessions.is_empty() {
            let mut running = std::mem::take(&mut self.import_sessions);
            for session in &mut running {
                session.pump(self);
            }
            // 会话回调期间新投递的会话追加在尾部，不能丢。
            running.extend(std::mem::take(&mut self.import_sessions));
            self.import_sessions = running;
        }
        if !self.deferred_import_password_cancels.is_empty() {
            // 泵期间因队列满等同步触发的取消回调当时找不到会话，归位后统一执行。
            let ids = std::mem::take(&mut self.deferred_import_password_cancels);
            for id in ids {
                self.cancel_import_session_now(id);
            }
        }
        self.import_sessions
            .retain(|session| !session.is_finished());
        if !self.import_sessions.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    pub(crate) fn import_password_submitted(&mut self, session_id: u64, password: String) {
        let Some(pos) = self.import_sessions.iter().position(|s| s.id == session_id) else {
            return;
        };
        let mut session = self.import_sessions.remove(pos);
        session.on_password_submitted(password);
        if !session.is_finished() {
            self.import_sessions.push(session);
        }
    }

    pub(crate) fn import_password_cancelled(&mut self, session_id: u64) {
        if !self.cancel_import_session_now(session_id)
            && !self.deferred_import_password_cancels.contains(&session_id)
            && self.deferred_import_password_cancels.len()
                < crate::app::export_flow::MAX_QUEUED_PROMPTS
        {
            self.deferred_import_password_cancels.push(session_id);
        }
    }

    fn cancel_import_session_now(&mut self, session_id: u64) -> bool {
        let Some(pos) = self.import_sessions.iter().position(|s| s.id == session_id) else {
            return false;
        };
        let mut session = self.import_sessions.remove(pos);
        session.cancel_by_user(self);
        if !session.is_finished() {
            self.import_sessions.push(session);
        }
        true
    }

    /// 供界面忙碌判断与导出互斥检查使用。
    #[cfg(test)]
    pub(crate) fn import_sessions_active(&self) -> bool {
        !self.import_sessions.is_empty()
    }
}

/// 原子配置提交助手：克隆 `app.config` 到暂存副本 → 在副本上执行 `update` 并取出业务报告 →
/// `storage::save(&staged)` 落盘成功后才赋回 `app.config` 并调用 `note_config_persisted()`。
/// 落盘失败或 `update` 返回 Err 时内存配置保持原样。供校对词表、标准词库等配置型导入共用。
pub(crate) fn commit_staged_config<R>(
    app: &mut crate::app::GongwenApp,
    save_failure_label: &str,
    update: impl FnOnce(&mut crate::models::AppConfig) -> Result<R, String>,
) -> Result<R, String> {
    let mut staged = app.config.clone();
    let report = update(&mut staged)?;
    crate::storage::save(&staged).map_err(|error| {
        format!("{save_failure_label}：配置保存未成功，数据保持原样（{error:#}）")
    })?;
    app.config = staged;
    app.note_config_persisted();
    Ok(report)
}

/// 通用文档字节预处理批：按魔数识别 Office Agile 加密文档并走统一密码流程解成内存明文
/// （明文文档则读原始字节），收集 `(原路径, 字节)` 后在会话结束（含部分失败或用户取消）统一交给
/// `on_batch` 做后台转换。密码弹框、重试、取消保留已解出项、工作区守卫全部由 `ImportSession` 负责；
/// 若结束时工作区已切换、锁定或停写，旧工作区的明文字节不再外发，改为回调空列表。
pub(crate) fn collect_document_bytes_batch(
    app: &mut GongwenApp,
    ctx: egui::Context,
    title: impl Into<String>,
    paths: Vec<PathBuf>,
    on_batch: impl FnOnce(&mut GongwenApp, Vec<(PathBuf, Vec<u8>)>) + 'static,
) {
    if paths.is_empty() {
        on_batch(app, Vec::new());
        return;
    }
    let guard = WorkspaceGuard::capture();
    let collected = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(PathBuf, Vec<u8>)>::new()));
    let sink = std::sync::Arc::clone(&collected);
    let mut on_batch_opt = Some(on_batch);
    let session = ImportSession::new(
        ctx,
        title,
        paths.into_iter().map(ImportSource::from).collect(),
        InboundBudget::document(),
        CredentialPolicy {
            try_saved_password: true,
            label: "文档密码".into(),
            empty_password_probe: true,
            first_password: None,
        },
        |payload| {
            if matches!(payload.body, DecodedBody::Archive(_)) {
                return Err(ImportFailure::Business(
                    "文档导入不支持 7z 压缩包，请直接选择文档文件。".into(),
                ));
            }
            let bytes = payload
                .body
                .into_raw()
                .ok_or_else(|| ImportFailure::Business("未能取得文档字节".into()))?;
            let path = payload
                .source_path
                .unwrap_or_else(|| PathBuf::from(&payload.source_label));
            Ok((path, bytes))
        },
        move |_app, item: (PathBuf, Vec<u8>), _guard| {
            let label = item.0.display().to_string();
            if let Ok(mut list) = sink.lock() {
                list.push(item);
            }
            Ok(format!("已解密/读取 {label}"))
        },
    )
    .with_on_finish(move |app, _summary| {
        let mut items = collected
            .lock()
            .map(|mut list| std::mem::take(&mut *list))
            .unwrap_or_default();
        if guard.verify().is_err() {
            items.clear();
        }
        if let Some(cb) = on_batch_opt.take() {
            cb(app, items);
        }
    });
    app.start_import_session(session);
}

impl GongwenApp {
    /// 后台一次性任务的兼容入口，实现已收口到 [`super::task_center::TaskCenter`]。
    pub(crate) fn spawn_background_task<R: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> R + Send + 'static,
        on_done: impl FnOnce(&mut GongwenApp, R) + Send + 'static,
    ) {
        self.task_center.spawn(ctx, work, on_done);
    }

    /// 强制 `WorkspaceGuard` 的后台任务助手：worker 自动绑定父线程句柄（保留
    /// `unlock_id`）与测试配置目录；完成回到主线程时先校验工作区未切换/锁定，
    /// 一致才调 `on_done`，否则调 `on_stale`（用于回滚图片引用或写中性提示），
    /// 杜绝晚到结果写进新工作区。
    pub(crate) fn spawn_guarded_task<R: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> R + Send + 'static,
        on_done: impl FnOnce(&mut GongwenApp, R) + Send + 'static,
        on_stale: impl FnOnce(&mut GongwenApp, R) + Send + 'static,
    ) {
        self.task_center.spawn_guarded(ctx, work, on_done, on_stale);
    }

    /// 同 [`Self::spawn_guarded_task`]，额外指定 worker panic 断流时的主线程 `abort` 复位回调。
    pub(crate) fn spawn_guarded_task_with_abort<R: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> R + Send + 'static,
        on_done: impl FnOnce(&mut GongwenApp, R) + Send + 'static,
        on_stale: impl FnOnce(&mut GongwenApp, R) + Send + 'static,
        abort: impl FnOnce(&mut GongwenApp) + Send + 'static,
    ) {
        self.task_center
            .spawn_guarded_with_abort(ctx, work, on_done, on_stale, abort);
    }

    pub(crate) fn poll_background_tasks(&mut self, ctx: &egui::Context) {
        if self.task_center.is_empty() {
            return;
        }
        let mut pending = self.task_center.take_pending();
        let mut keep = Vec::new();
        let mut executed = false;
        for task in pending.drain(..) {
            match task.rx.try_recv() {
                Ok(callback) => {
                    executed = true;
                    callback(self);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => keep.push(task),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // worker panic（TaskCenter 已 catch_unwind 不投递结果）直接断流：
                    // 执行注册的复位回调清掉 syncing 等忙碌标志，不让界面永久转圈。
                    executed = true;
                    (task.abort)(self);
                }
            }
        }
        // 回调里新投递的任务落在空的 `task_center` 上，一并接回避免丢失。
        keep.extend(self.task_center.take_pending());
        self.task_center.set_pending(keep);
        if executed {
            // 本泵点在主界面/底栏绘制之后：回调改了 app.status 等状态时立即再排一帧，
            // 否则最后一个任务完成时队列已空、不再重绘，状态栏一直停在「进行中」。
            ctx.request_repaint();
        }
        // TaskCenter 的 worker 完成时会自己 request_repaint，不需要在等待期间
        // 用定时重绘轮询。这里曾在所有任务在途时按 100ms 重绘整个工作区，服务商
        // 探测这类长网络请求会让空闲界面也持续重绘。
    }
}

/// 测试专用：用给定脚本回答统一密码框（返回 `Some(密码)` 提交，`None` 点取消），驱动会话直到结束。
#[cfg(test)]
pub(crate) fn drive_import_test(
    app: &mut GongwenApp,
    max_ms: u64,
    mut password_for: impl FnMut(&str) -> Option<String>,
) {
    drive_import_test_prompt(app, max_ms, move |prompt| password_for(&prompt.title));
}

/// 与 `drive_import_test` 相同，但把完整密码框提示（含 `subtitle`/`notice`/`password`）交给脚本，
/// 便于断言错密码重试提示、不预填密码及按包文件名选择密码。
#[cfg(test)]
pub(crate) fn drive_import_test_prompt(
    app: &mut GongwenApp,
    max_ms: u64,
    mut password_for: impl FnMut(&crate::app::export_flow::InboundPasswordPrompt) -> Option<String>,
) {
    let ctx = egui::Context::default();
    let start = std::time::Instant::now();
    while app.import_sessions_active() {
        assert!(
            start.elapsed().as_millis() <= u128::from(max_ms),
            "导入会话在 {max_ms} ms 内未完成；status={}",
            app.status
        );
        app.poll_import_sessions(&ctx);
        if let Some(prompt) = app.inbound_password.take() {
            match password_for(&prompt) {
                Some(pw) => (prompt.on_submit)(app, pw),
                None => {
                    if let Some(cancel) = prompt.on_cancel {
                        cancel(app);
                    }
                }
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    app.poll_import_sessions(&ctx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::management_samples::fixture;
    use crate::export::pipeline::archive7z::encode_archive_memory;

    fn run_until_idle(app: &mut GongwenApp, ctx: &egui::Context, max_ms: u64) {
        let start = std::time::Instant::now();
        while app.import_sessions_active() && start.elapsed().as_millis() < u128::from(max_ms) {
            app.poll_import_sessions(ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.poll_import_sessions(ctx);
    }

    fn answer_current_prompt(app: &mut GongwenApp, password: &str) {
        let prompt = app.inbound_password.take().expect("当前应弹出密码框");
        (prompt.on_submit)(app, password.to_owned());
    }

    fn encode_plain_7z(name: &str, content: &[u8]) -> Vec<u8> {
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
        let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
        writer.set_encrypt_header(false);
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::Lzma2Options::from_level(1).into(),
        ]);
        writer
            .push_archive_entry::<&[u8]>(ArchiveEntry::new_file(name), Some(content))
            .unwrap();
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn workspace_guard_rejects_slot_or_unlock_mismatch() {
        let guard = WorkspaceGuard {
            slot: DataSlot::Real,
            unlock: None,
        };
        assert!(guard.verify_parts(DataSlot::Real, true).is_ok());
        assert!(matches!(
            guard.verify_parts(DataSlot::Decoy, true),
            Err(ImportFailure::WorkspaceChanged)
        ));
        assert!(matches!(
            guard.verify_parts(DataSlot::Real, false),
            Err(ImportFailure::WorkspaceChanged)
        ));
    }

    #[test]
    fn unencrypted_7z_auto_opens_without_password_prompt_and_parses_in_worker() {
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
        let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
        writer.set_encrypt_header(false);
        writer
            .push_archive_entry::<&[u8]>(ArchiveEntry::new_file("a.txt"), Some(&b"hello"[..]))
            .unwrap();
        let unencrypted = writer.finish().unwrap().into_inner();

        let ctx = egui::Context::default();
        let mut app = fixture();
        let session = ImportSession::new(
            ctx.clone(),
            "测试导入",
            vec![ImportSource::Bytes {
                label: "包1".into(),
                bytes: Arc::from(unencrypted),
            }],
            InboundBudget::text_table(),
            CredentialPolicy {
                try_saved_password: false,
                ..Default::default()
            },
            |payload| {
                let archive = payload
                    .body
                    .into_archive()
                    .ok_or_else(|| ImportFailure::Business("应为 7z".into()))?;
                Ok(archive[0].bytes.clone())
            },
            |app, bytes: Vec<u8>, _guard| {
                let msg = format!("读到 {} 字节", bytes.len());
                app.status = msg.clone();
                Ok(msg)
            },
        );
        app.start_import_session(session);
        run_until_idle(&mut app, &ctx, 5000);
        assert_eq!(app.status, "读到 5 字节");
        assert!(app.inbound_password.is_none(), "空密码可开的包不应弹密码框");
    }

    #[test]
    fn import_worker_inherits_parent_test_config_dir() {
        let dir = tempfile::tempdir().unwrap();
        let expected = dir.path().to_path_buf();
        storage::set_test_config_dir(Some(expected.clone()));
        let ctx = egui::Context::default();
        let mut app = fixture();
        let session = ImportSession::new(
            ctx.clone(),
            "测试导入",
            vec![ImportSource::Bytes {
                label: "a.txt".into(),
                bytes: Arc::from(&b"hello"[..]),
            }],
            InboundBudget::text_table(),
            CredentialPolicy {
                try_saved_password: false,
                ..Default::default()
            },
            |payload| {
                let _ = payload.body.into_raw();
                storage::config_dir().map_err(|error| ImportFailure::Business(format!("{error:#}")))
            },
            |_app, seen: std::path::PathBuf, _guard| Ok(seen.display().to_string()),
        );
        app.start_import_session(session);
        run_until_idle(&mut app, &ctx, 5000);
        storage::set_test_config_dir(None);
        assert_eq!(app.status, expected.display().to_string());
    }

    #[test]
    fn wrong_password_retries_with_notice_and_blank_input_then_succeeds() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let pw = "Correct!Horse99";
        let bytes =
            encode_archive_memory(vec![("k.txt".to_owned(), b"secret-ok".to_vec())], pw).unwrap();
        let session = ImportSession::new(
            ctx.clone(),
            "加密词表",
            vec![ImportSource::Bytes {
                label: "加密包".into(),
                bytes: Arc::from(bytes),
            }],
            InboundBudget::text_table(),
            CredentialPolicy {
                try_saved_password: false,
                empty_password_probe: true,
                ..Default::default()
            },
            |payload| {
                let archive = payload.body.into_archive().unwrap();
                Ok(archive[0].bytes.clone())
            },
            |_app, data: Vec<u8>, _| {
                let s = String::from_utf8(data).map_err(|e| e.to_string())?;
                Ok(format!("成功读取：{s}"))
            },
        );
        app.start_import_session(session);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.inbound_password.is_none() && std::time::Instant::now() < deadline {
            app.poll_import_sessions(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        {
            let prompt = app.inbound_password.as_ref().expect("错密码/无密码应弹框");
            assert!(prompt.password.is_empty(), "不应预填密码");
        }
        answer_current_prompt(&mut app, "wrong-one");
        assert!(app.inbound_password.is_none(), "确认后应立即关掉当前密码框");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.inbound_password.is_none() && std::time::Instant::now() < deadline {
            app.poll_import_sessions(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        {
            let prompt = app.inbound_password.as_ref().expect("错密码后应重弹");
            assert_eq!(prompt.notice.as_deref(), Some("密码不正确，请重试。"));
            assert!(prompt.password.is_empty(), "重试框不得预填上次错误密码");
        }
        answer_current_prompt(&mut app, pw);
        run_until_idle(&mut app, &ctx, 5000);
        assert_eq!(app.status, "成功读取：secret-ok");
    }

    #[test]
    fn cancel_password_prompt_reports_remaining_and_preserves_imported() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let first = encode_plain_7z("a.txt", b"one");
        let enc2 =
            encode_archive_memory(vec![("b.txt".to_owned(), b"two".to_vec())], "pw-two").unwrap();
        let enc3 = encode_archive_memory(vec![("c.txt".to_owned(), b"three".to_vec())], "pw-three")
            .unwrap();
        let sources = vec![
            ImportSource::Bytes {
                label: "一".into(),
                bytes: Arc::from(first),
            },
            ImportSource::Bytes {
                label: "二".into(),
                bytes: Arc::from(enc2),
            },
            ImportSource::Bytes {
                label: "三".into(),
                bytes: Arc::from(enc3),
            },
        ];
        let session = ImportSession::new(
            ctx.clone(),
            "多包导入",
            sources,
            InboundBudget::text_table(),
            CredentialPolicy {
                try_saved_password: false,
                empty_password_probe: true,
                ..Default::default()
            },
            |payload| {
                let archive = payload.body.into_archive().unwrap();
                Ok(archive[0].bytes.clone())
            },
            |_app, _data: Vec<u8>, _| Ok("ok".into()),
        );
        app.start_import_session(session);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.inbound_password.is_none() && std::time::Instant::now() < deadline {
            app.poll_import_sessions(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.inbound_password.is_some(), "第二个包应弹密码框");
        let prompt = app.inbound_password.take().unwrap();
        (prompt.on_cancel.unwrap())(&mut app);
        app.poll_import_sessions(&ctx);
        assert!(!app.import_sessions_active());
        assert_eq!(
            app.status,
            "已取消后续密码输入：「多包导入」已导入 1 项保留，剩余 2 项未导入。"
        );
    }

    #[test]
    fn workspace_changed_drops_late_worker_result_without_commit() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let mut wrong_slot_guard = WorkspaceGuard::capture();
        wrong_slot_guard.slot = if wrong_slot_guard.slot == DataSlot::Real {
            DataSlot::Decoy
        } else {
            DataSlot::Real
        };
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&called);
        let session = ImportSession::with_guard(
            wrong_slot_guard,
            ctx.clone(),
            "迟到结果",
            vec![ImportSource::Bytes {
                label: "x".into(),
                bytes: Arc::from(&b"plain text"[..]),
            }],
            InboundBudget::text_table(),
            CredentialPolicy::default(),
            |payload| Ok(payload.source_label.clone()),
            move |_app, _value: String, _| {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok("不应执行".into())
            },
        );
        app.start_import_session(session);
        app.poll_import_sessions(&ctx);
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
        assert!(app.status.contains("工作区已切换或锁定"));
    }

    #[test]
    fn guarded_task_injects_parent_handle_without_changing_unlock_id() {
        let dir = tempfile::tempdir().unwrap();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        storage::set_current_slot(DataSlot::Real);
        vault::set_key_handle([41; 32], true);
        let parent = vault::key_handle().unwrap();
        let parent_for_worker = parent.clone();

        let ctx = egui::Context::default();
        let mut app = fixture();
        let outcome = Arc::new(std::sync::Mutex::new(None::<(bool, bool)>));
        let done_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_in_closure = Arc::clone(&done_flag);
        let outcome_in_done = Arc::clone(&outcome);
        let done_in_stale = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stale_flag_in_stale = Arc::clone(&done_in_stale);

        app.spawn_guarded_task(
            &ctx,
            move || {
                let bound = vault::key_handle().expect("worker 内应有绑定句柄");
                (bound.same_unlock(&parent_for_worker), bound.db_active())
            },
            move |_app, value: (bool, bool)| {
                *outcome_in_done.lock().unwrap() = Some(value);
                done_in_closure.store(true, std::sync::atomic::Ordering::SeqCst);
            },
            move |_app, _value| {
                stale_flag_in_stale.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done_flag.load(std::sync::atomic::Ordering::SeqCst)
            && !done_in_stale.load(std::sync::atomic::Ordering::SeqCst)
            && std::time::Instant::now() < deadline
        {
            app.poll_background_tasks(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.poll_background_tasks(&ctx);
        let after = vault::key_handle().unwrap();

        vault::clear_key_handle();
        storage::set_test_config_dir(None);
        assert!(done_flag.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!done_in_stale.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(*outcome.lock().unwrap(), Some((true, true)));
        assert!(after.same_unlock(&parent), "父线程句柄不能被 worker 覆盖");
    }

    #[test]
    fn guarded_task_calls_on_stale_when_slot_switched() {
        storage::set_current_slot(DataSlot::Real);
        let ctx = egui::Context::default();
        let mut app = fixture();
        let stale_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stale_in_closure = Arc::clone(&stale_flag);
        let done_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_in_closure = Arc::clone(&done_flag);

        app.spawn_guarded_task(
            &ctx,
            || 42usize,
            move |_app, _value| {
                done_in_closure.store(true, std::sync::atomic::Ordering::SeqCst);
            },
            move |_app, value| {
                assert_eq!(value, 42);
                stale_in_closure.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        );
        storage::set_current_slot(DataSlot::Decoy);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !stale_flag.load(std::sync::atomic::Ordering::SeqCst)
            && std::time::Instant::now() < deadline
        {
            app.poll_background_tasks(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        storage::set_current_slot(DataSlot::Real);
        assert!(stale_flag.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!done_flag.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn guarded_task_worker_panic_runs_abort_and_removes_pending() {
        storage::set_current_slot(DataSlot::Real);
        let ctx = egui::Context::default();
        let mut app = fixture();
        let aborted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let aborted_in_closure = Arc::clone(&aborted);

        app.spawn_guarded_task_with_abort(
            &ctx,
            || -> usize { panic!("模拟后台任务崩溃") },
            |_app, _value| panic!("panic 任务不应走 on_done"),
            |_app, _value| panic!("panic 任务无结果，不应走 on_stale"),
            move |app| {
                aborted_in_closure.store(true, std::sync::atomic::Ordering::SeqCst);
                app.status = "任务异常中断（已复位）".into();
            },
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !aborted.load(std::sync::atomic::Ordering::SeqCst)
            && std::time::Instant::now() < deadline
        {
            app.poll_background_tasks(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.poll_background_tasks(&ctx);
        assert!(aborted.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(app.status, "任务异常中断（已复位）");
        assert!(
            app.task_center.is_empty(),
            "断流任务不应留在 pending 队列里"
        );
    }

    #[test]
    fn cancel_during_pump_is_applied_to_sibling_session_stashed_in_local_vec() {
        storage::set_current_slot(DataSlot::Real);
        let ctx = egui::Context::default();
        let mut app = fixture();

        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancelled_flag = Arc::clone(&cancelled);
        let id_cell = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let id_in_cb = Arc::clone(&id_cell);
        let mut called_once = false;
        let session = ImportSession::new(
            ctx.clone(),
            "自取消会话",
            vec![
                ImportSource::Bytes {
                    label: "a".into(),
                    bytes: Arc::from(&b"a"[..]),
                },
                ImportSource::Bytes {
                    label: "b".into(),
                    bytes: Arc::from(&b"b"[..]),
                },
            ],
            InboundBudget::text_table(),
            CredentialPolicy {
                try_saved_password: false,
                empty_password_probe: true,
                ..Default::default()
            },
            |payload| Ok(payload.body.into_raw().unwrap_or_default()),
            move |app, _bytes: Vec<u8>, _guard| {
                if !called_once {
                    called_once = true;
                    let id = id_in_cb.load(std::sync::atomic::Ordering::SeqCst);
                    app.import_password_cancelled(id);
                }
                Ok("ok".into())
            },
        )
        .with_on_finish(move |_app, summary| {
            cancelled_flag.store(summary.cancelled, std::sync::atomic::Ordering::SeqCst);
        });
        id_cell.store(session.id, std::sync::atomic::Ordering::SeqCst);
        app.start_import_session(session);
        run_until_idle(&mut app, &ctx, 5000);

        assert!(
            cancelled.load(std::sync::atomic::Ordering::SeqCst),
            "泵内同步取消应在会话归位后生效"
        );
        assert!(app.import_sessions.is_empty());
        assert!(app.deferred_import_password_cancels.is_empty());
    }

    #[test]
    fn sources_beyond_max_batch_files_are_counted_and_reported() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let total = MAX_BATCH_FILES + 5;
        let sources: Vec<ImportSource> = (0..total)
            .map(|i| ImportSource::Bytes {
                label: format!("f{i}"),
                bytes: Arc::from(&b"x"[..]),
            })
            .collect();
        let finished_summary = Arc::new(std::sync::Mutex::new(None));
        let sink = Arc::clone(&finished_summary);
        let mut session = ImportSession::new(
            ctx,
            "超限导入",
            sources,
            InboundBudget::text_table(),
            CredentialPolicy {
                try_saved_password: false,
                empty_password_probe: true,
                ..Default::default()
            },
            |payload| Ok(payload.body.into_raw().unwrap_or_default()),
            |_app, _bytes: Vec<u8>, _guard| Ok("ok".into()),
        )
        .with_on_finish(move |_app, summary| {
            *sink.lock().unwrap() =
                Some((summary.failed, summary.errors.clone(), summary.cancelled));
        });
        assert_eq!(session.queue.len(), MAX_BATCH_FILES);
        assert_eq!(session.overflow_files, 5);
        // 尚未启动 worker，直接结束会话验证汇总口径（不跑 256 个文件）。
        session.finish_session(&mut app);
        let (failed, errors, cancelled) = finished_summary
            .lock()
            .unwrap()
            .take()
            .expect("on_finish 应执行");
        assert!(!cancelled);
        assert_eq!(failed, 5);
        assert!(
            errors
                .iter()
                .any(|e| e.contains("超出单次") && e.contains("未导入")),
            "应给出超出上限未导入提示：{errors:?}"
        );
    }

    #[test]
    fn pending_task_center_work_does_not_schedule_timed_repaints() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&observed);
        ctx.set_repaint_observer(move |info| {
            seen.lock().unwrap().push(info.delay);
        });
        let (release_worker, worker) = std::sync::mpsc::channel::<()>();
        let (started_sender, started) = std::sync::mpsc::channel::<()>();
        app.task_center.spawn(
            &ctx,
            move || {
                let _ = started_sender.send(());
                let _ = worker.recv();
            },
            |_, ()| {},
        );
        started
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        observed.lock().unwrap().clear();
        app.poll_background_tasks(&ctx);
        assert!(
            !observed
                .lock()
                .unwrap()
                .iter()
                .any(|delay| *delay == std::time::Duration::from_millis(100)),
            "等待中的 TaskCenter 任务不应迫使空闲界面按 100ms 定时重绘"
        );
        release_worker.send(()).unwrap();
    }
}
