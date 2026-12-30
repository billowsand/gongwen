//! 统一导出会话：一个状态机窗口覆盖内容选择、本机/介质目的地、保护封装、
//! 密码门禁与明文风险确认，再由统一后台执行器完成内存封装、原子写盘或介质刻录。
//!
//! 产品口径见 `docs/unified-export-design.md`（D1–D5 已确认）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use anyhow::Context;
use eframe::egui;
use zeroize::Zeroizing;

use crate::app::file_dialog::FileDialogSpec;
use crate::app::media_export::{MediaScan, Medium, start_scan};
use crate::app::{GongwenApp, WorkerResult};
use crate::export::pipeline::credential::ExportKey;
pub(crate) use crate::export::pipeline::policy::{AfterExportAction, SealOffer};
use crate::export::pipeline::policy::{
    PlaintextPermit, PolicyEngine, RiskFlags, Sensitivity, WorkspaceScope,
};
use crate::export::pipeline::seal::{SealMode, seal_batch};
use crate::export::pipeline::sink::{LocalTarget, write_local};
use crate::export::protection::{
    SavedExportPassword, prepare_unsaved_password_validated, save_validated_password,
};
use crate::manuscript_io;
use crate::modal::{self, Dismiss};
use crate::theme;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// 当前会话是否处在锁定/锁定过渡中（纯内存判断，不做 Vault::probe 磁盘读取）。
/// 注意 GongwenApp::vault_locked 表示「应用锁已启用」，已解锁的加密工作区也是 true，
/// 绝不能当作锁屏判断（回归教训：曾因此拦截所有已解锁加密工作区的导出）。
fn workspace_blocked_for_scope(scope: &WorkspaceScope) -> bool {
    crate::storage::writes_blocked()
        || (scope.unlock.is_some() && crate::vault::key_handle().is_none())
}

pub(crate) type ProgressCallback<'a> = dyn FnMut(&str) + 'a;

pub(crate) struct ProduceInput {
    pub pdf_options: manuscript_io::PdfExportOptions,
    pub include_send_package: bool,
}

pub(crate) type MemoryProduceFn = Box<
    dyn FnOnce(&ProduceInput, &mut ProgressCallback<'_>) -> anyhow::Result<Vec<(String, Vec<u8>)>>
        + Send,
>;

/// 流式写出已加密的单文件（内部原子落盘），返回 `(实际路径, 完成摘要)`。
/// 参数依次为：目标路径、密码、可选项、进度回调。
pub(crate) type StreamFileProduceFn = Box<
    dyn FnOnce(
            &Path,
            &str,
            &ProduceInput,
            &mut ProgressCallback<'_>,
        ) -> anyhow::Result<(PathBuf, String)>
        + Send,
>;

#[derive(Default)]
pub(crate) struct ExportJob {
    pub memory: Option<MemoryProduceFn>,
    pub stream_file: Option<StreamFileProduceFn>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DestinationOffer {
    Local,
    LocalAndMedium,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasswordOffer {
    Export,
    Backup,
}

pub(crate) struct FlowOutcome {
    pub message: String,
    pub files: Vec<PathBuf>,
    pub is_medium: bool,
    pub is_encrypted: bool,
    pub seal_mode: SealMode,
    /// 本机写出的 `(原始逻辑路径, 实际路径)` 映射；介质与流式直写为空。
    pub mapping: Vec<(PathBuf, PathBuf)>,
    /// 加密成品随后外部打开的风险是否已在向导 Risk 页确认（确认过则无需二次弹窗）。
    pub external_open_confirmed: bool,
}

pub(crate) type BeforeRunFn = Box<dyn FnOnce(&mut GongwenApp) -> anyhow::Result<()> + Send>;
pub(crate) type OnFlowDoneFn = Box<dyn FnOnce(&mut GongwenApp, &FlowOutcome) + Send>;
pub(crate) type OnFlowErrorFn = Box<dyn FnOnce(&mut GongwenApp, &str) + Send>;
pub(crate) type OnFlowCancelFn = Box<dyn FnOnce(&mut GongwenApp) + Send>;
type QuickRiskActionFn = Box<dyn FnOnce(&mut GongwenApp) + 'static>;

/// 模态确认队列共用上限：防止后台/重复事件无限堆积弹窗。
pub(crate) const MAX_QUEUED_PROMPTS: usize = 16;

pub(crate) struct ExportRequest {
    pub title: String,
    pub operation: String,
    pub sensitivity: Sensitivity,
    pub archive_stem: String,
    pub file_stem: String,
    pub native_ext: &'static str,
    pub expected_single: bool,
    pub seal_offer: SealOffer,
    pub destination_offer: DestinationOffer,
    /// 是否默认预选「光盘 / IS903」目标（需 LocalAndMedium 且工作区已解锁才生效）。
    pub target_medium_default: bool,
    pub password_offer: PasswordOffer,
    pub default_dir: Option<PathBuf>,
    pub prefer_default_dir: bool,
    pub pdf_options: Option<manuscript_io::PdfExportOptions>,
    pub package_send_option: bool,
    pub after: AfterExportAction,
    pub busy_doc: Option<crate::draft_page::DocKey>,
    pub before_run: Option<BeforeRunFn>,
    pub on_done: Option<OnFlowDoneFn>,
    pub on_error: Option<OnFlowErrorFn>,
    /// 用户在向导阶段取消（或作用域失效自动关闭，尚未进入后台任务）时调用，用于恢复调用方预览状态。
    pub on_cancel: Option<OnFlowCancelFn>,
    pub job: ExportJob,
}

impl ExportRequest {
    pub(crate) fn new(
        title: impl Into<String>,
        operation: impl Into<String>,
        sensitivity: Sensitivity,
        file_stem: impl Into<String>,
    ) -> Self {
        let file_stem = file_stem.into();
        Self {
            title: title.into(),
            operation: operation.into(),
            sensitivity,
            archive_stem: file_stem.clone(),
            file_stem,
            native_ext: "pdf",
            expected_single: true,
            seal_offer: SealOffer::Auto {
                allow_native: true,
                allow_archive7z: true,
            },
            destination_offer: DestinationOffer::Local,
            target_medium_default: false,
            password_offer: PasswordOffer::Export,
            default_dir: None,
            prefer_default_dir: false,
            pdf_options: None,
            package_send_option: false,
            after: AfterExportAction::None,
            busy_doc: None,
            before_run: None,
            on_done: None,
            on_error: None,
            on_cancel: None,
            job: ExportJob::default(),
        }
    }

    pub(crate) fn with_memory_job(
        mut self,
        f: impl FnOnce(
            &ProduceInput,
            &mut ProgressCallback<'_>,
        ) -> anyhow::Result<Vec<(String, Vec<u8>)>>
        + Send
        + 'static,
    ) -> Self {
        self.job.memory = Some(Box::new(f));
        self
    }

    pub(crate) fn with_stream_file_job(
        mut self,
        f: impl FnOnce(
            &Path,
            &str,
            &ProduceInput,
            &mut ProgressCallback<'_>,
        ) -> anyhow::Result<(PathBuf, String)>
        + Send
        + 'static,
    ) -> Self {
        self.job.stream_file = Some(Box::new(f));
        self
    }
}

pub(crate) enum DeliveryDest {
    Local(LocalTarget),
    Medium(Medium, crate::vault::KeyHandle),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Configure,
    Risk,
    Running,
}

#[derive(Clone, Copy)]
enum PwCheckKind {
    ExportRules,
    BackupRules,
}

struct PasswordEditor {
    password: Zeroizing<String>,
    confirm: Zeroizing<String>,
    show: bool,
    show_confirm: bool,
    save_to_settings: bool,
    notice: String,
    checking: Option<mpsc::Receiver<anyhow::Result<()>>>,
}

impl Default for PasswordEditor {
    fn default() -> Self {
        Self {
            password: Zeroizing::new(String::new()),
            confirm: Zeroizing::new(String::new()),
            show: false,
            show_confirm: false,
            save_to_settings: true,
            notice: String::new(),
            checking: None,
        }
    }
}

pub(crate) struct ExportSession {
    id: u64,
    scope: WorkspaceScope,
    step: Step,
    running: bool,
    request: ExportRequest,
    mode: SealMode,
    target_medium: bool,
    use_default_dir: bool,
    use_saved_password: bool,
    permit: Option<PlaintextPermit>,
    /// 本次会话是否已在 Risk 页完成确认；切换模式/目标介质或收敛档位后重置。
    risk_confirmed: bool,
    /// 加密成品交给外部程序打开的风险是否已确认（不签发明文许可）。
    external_open_confirmed: bool,
    key: Option<ExportKey>,
    medium_scan: Option<MediaScan>,
    scan_rx: Option<mpsc::Receiver<MediaScan>>,
    selected_device: usize,
    pdf_stamped: bool,
    pdf_compiled: bool,
    include_send_package: bool,
    picking_path: bool,
    progress: String,
    notice: Option<String>,
    pw: PasswordEditor,
}

impl ExportSession {
    pub(crate) fn is_running(&self) -> bool {
        self.running
    }

    fn local_single_target(&self) -> bool {
        self.request.expected_single || self.mode == SealMode::Archive7z
    }

    fn default_local_file_name(&self) -> String {
        match (self.mode, self.request.native_ext) {
            (SealMode::Archive7z, "gwx") => format!("{}.gwx", self.request.file_stem),
            (SealMode::Archive7z, _) => format!("{}.7z", self.request.archive_stem),
            (SealMode::Plaintext, ext) => format!("{}.{}", self.request.file_stem, ext),
            (_, "pdf" | "docx" | "xlsx" | "wps") => {
                format!("{}.{}", self.request.file_stem, self.request.native_ext)
            }
            (_, "ofd") => format!("{}.ofd.7z", self.request.file_stem),
            (_, _) => format!("{}.7z", self.request.file_stem),
        }
    }

    fn local_file_spec(&self) -> FileDialogSpec {
        let file_name = self.default_local_file_name();
        match (self.mode, self.request.native_ext) {
            (SealMode::Archive7z, "gwx") => FileDialogSpec::save_file()
                .filter("公文稿件包", &["gwx"])
                .file_name(file_name),
            (SealMode::Archive7z, _) => FileDialogSpec::save_file()
                .filter("加密 7z", &["7z"])
                .file_name(file_name),
            (SealMode::Plaintext, ext) => FileDialogSpec::save_file()
                .filter("明文文件", &[static_ext(ext)])
                .file_name(file_name),
            (_, "pdf") => FileDialogSpec::save_file()
                .filter("PDF", &["pdf"])
                .file_name(file_name),
            (_, "docx") => FileDialogSpec::save_file()
                .filter("Word", &["docx"])
                .file_name(file_name),
            (_, "wps") => FileDialogSpec::save_file()
                .filter("WPS", &["wps"])
                .file_name(file_name),
            (_, "xlsx") => FileDialogSpec::save_file()
                .filter("Excel", &["xlsx"])
                .file_name(file_name),
            _ => FileDialogSpec::save_file()
                .filter("加密 7z", &["7z"])
                .file_name(file_name),
        }
    }
}

fn static_ext(ext: &str) -> &'static str {
    match ext {
        "pdf" => "pdf",
        "docx" => "docx",
        "wps" => "wps",
        "xlsx" => "xlsx",
        "zip" => "zip",
        "txt" => "txt",
        "md" => "md",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "ofd" => "ofd",
        "7z" => "7z",
        "gwx" => "gwx",
        "csv" => "csv",
        _ => "txt",
    }
}

type InboundSubmitFn = Box<dyn FnOnce(&mut GongwenApp, String) + 'static>;
type InboundCancelFn = Box<dyn FnOnce(&mut GongwenApp) + 'static>;

pub(crate) struct InboundPasswordPrompt {
    seq: u64,
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) password: Zeroizing<String>,
    show: bool,
    pub(crate) notice: Option<String>,
    pub(crate) on_submit: InboundSubmitFn,
    pub(crate) on_cancel: Option<InboundCancelFn>,
}

pub(crate) struct QuickRiskConfirm {
    seq: u64,
    operation: String,
    risks: RiskFlags,
    scope: WorkspaceScope,
    action: QuickRiskActionFn,
}

enum SessionUiAction {
    None,
    Close,
    Primary,
    ConfirmRisk,
    BackFromRisk,
    Rescan,
}

/// 把只支持流式落盘的加密容器任务（`.gwx`、全量备份）先写进临时目录的加密文件，
/// 回读字节包装为 `SealedBatch`；离开函数时临时目录自动清理，介质上刻的是容器文件本身。
fn produce_stream_container_for_medium(
    stream_fn: StreamFileProduceFn,
    key: &ExportKey,
    options: &ProduceInput,
    archive_stem: &str,
    native_ext: &str,
    progress: &mut ProgressCallback<'_>,
) -> anyhow::Result<crate::export::pipeline::seal::SealedBatch> {
    let tmp = tempfile::Builder::new()
        .prefix("gongwen-medium-container-")
        .tempdir()
        .context("创建临时容器目录失败")?;
    let target = tmp.path().join(format!("{archive_stem}.{native_ext}"));
    let (written_path, _summary) = stream_fn(&target, key.password_text(), options, progress)?;
    // 光盘 ISO 镜像上限 512 MiB（IS903 更低）：超限容器无法刻录，读入内存前先按镜像上限拦截，
    // 避免 4 GiB 备份先全量读进内存再因镜像超限失败。
    let bytes = crate::file_limits::read_bytes(
        &written_path,
        crate::optical_image::MAX_IMAGE_BYTES as u64,
        "待刻录加密容器（超过介质镜像 512 MiB 上限）",
    )?;
    let file_name = written_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .context("容器文件名无效")?;
    crate::export::pipeline::seal::sealed_container_file(file_name, bytes, key)
}

impl GongwenApp {
    /// 打开统一导出向导。若已有导出会话或处于锁定过渡态则拒绝并说明。
    pub(crate) fn open_export_session(
        &mut self,
        _ctx: &egui::Context,
        request: ExportRequest,
    ) -> bool {
        if self.export_session.is_some() || self.export_quick_risk.is_some() {
            self.status = "请先处理当前的导出窗口。".into();
            return false;
        }
        if self.inbound_password.is_some() {
            self.status = "请先处理当前的导入密码窗口。".into();
            return false;
        }
        let scope = WorkspaceScope::capture();
        if scope.verify().is_err() {
            self.status = "当前工作区未解锁或正在锁定，已取消导出。".into();
            return false;
        }
        let (pdf_stamped, pdf_compiled) = match request.pdf_options {
            Some(options) => (options.stamped, options.compiled),
            None => (true, true),
        };
        let policy = PolicyEngine::new(
            request.sensitivity,
            self.config.export_policy,
            scope.unlock.is_some(),
            workspace_blocked_for_scope(&scope),
        );
        if !policy.workspace_writable() {
            self.status = "当前工作区未解锁，已取消导出。".into();
            return false;
        }
        let initial_target_medium = request.target_medium_default
            && request.destination_offer == DestinationOffer::LocalAndMedium
            && scope.unlock.is_some();
        let decision = policy.mode_decision(
            request.seal_offer,
            initial_target_medium,
            request.after.opens_external_program(),
        );
        let default_mode = decision.default_mode;
        let default_dir_ok = request.default_dir.is_some();
        let use_default_dir = default_dir_ok && request.prefer_default_dir;
        // 已保存导出密码依赖解锁句柄读取；无锁普通工作区默认直接用「本次密码」，不再卡在无密码框的坏状态。
        let use_saved_password =
            request.password_offer == PasswordOffer::Export && scope.unlock.is_some();
        let mut archive_stem = request.archive_stem.clone();
        archive_stem = archive_stem.trim_end_matches(".7z").to_owned();
        let mut request = request;
        request.archive_stem = archive_stem;
        let session = ExportSession {
            id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            scope,
            step: Step::Configure,
            running: false,
            request,
            mode: default_mode,
            target_medium: initial_target_medium,
            use_default_dir,
            use_saved_password,
            permit: None,
            risk_confirmed: false,
            external_open_confirmed: false,
            key: None,
            medium_scan: None,
            scan_rx: None,
            selected_device: 0,
            pdf_stamped,
            pdf_compiled,
            include_send_package: true,
            picking_path: false,
            progress: String::new(),
            notice: None,
            pw: PasswordEditor {
                save_to_settings: true,
                ..PasswordEditor::default()
            },
        };
        self.export_session = Some(session);
        true
    }

    fn start_medium_scan_for(&self, session: &mut ExportSession, ctx: &egui::Context, force: bool) {
        if !force && (session.medium_scan.is_some() || session.scan_rx.is_some()) {
            return;
        }
        session.medium_scan = None;
        session.selected_device = 0;
        session.scan_rx = Some(start_scan(ctx, crate::vault::key_handle()));
    }

    /// 快速风险确认（打印、剪贴板、已存在成品外部打开等无需选 SealMode 的出口）。
    /// 多个确认按 FIFO 排队，绝不覆盖正在显示的确认框；回调不持有明文许可。
    pub(crate) fn open_export_risk_confirm(
        &mut self,
        operation: impl Into<String>,
        risks: RiskFlags,
        action: impl FnOnce(&mut GongwenApp) + 'static,
    ) {
        let seq = self.next_prompt_seq();
        let prompt = QuickRiskConfirm {
            seq,
            operation: operation.into(),
            risks,
            scope: WorkspaceScope::capture(),
            action: Box::new(action),
        };
        if self.export_quick_risk.is_none()
            && self.inbound_password.is_none()
            && self.manuscript_zip_password.is_none()
        {
            self.export_quick_risk = Some(prompt);
        } else if self.export_quick_risk_queue.len() < MAX_QUEUED_PROMPTS {
            // 导入密码框正开着时也进队列，避免 active 同时 Some 后两个窗口互相让步死锁。
            self.export_quick_risk_queue.push_back(prompt);
        } else {
            self.status = "风险确认请求过多，请先处理当前确认窗口后再试。".into();
        }
    }

    pub(crate) fn export_windows_ui(&mut self, ctx: &egui::Context) {
        self.poll_import_sessions(ctx);
        self.refill_modal_prompts();
        self.export_session_window(ctx);
        self.export_quick_risk_window(ctx);
        self.inbound_password_window(ctx);
    }

    /// 统一导入密码框：当导入本软件导出的加密 7z / 加密 Office 词表时需要密码时调用。
    /// 回调在输入非空密码点确认时于主线程运行；若密码不对，业务侧可重新调用本方法重试。
    #[cfg(test)]
    pub(crate) fn request_inbound_password(
        &mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        initial_password: &str,
        on_submit: impl FnOnce(&mut GongwenApp, String) + 'static,
    ) {
        self.enqueue_inbound_password(
            title.into(),
            subtitle.into(),
            None,
            initial_password,
            Box::new(on_submit),
            None,
        );
    }

    /// 扩展版统一导入密码框：支持 `notice` 错误提示与 `on_cancel` 取消回调（用户取消/关闭窗口时调用一次）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn request_inbound_password_full(
        &mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        notice: Option<String>,
        initial_password: &str,
        on_submit: impl FnOnce(&mut GongwenApp, String) + 'static,
        on_cancel: impl FnOnce(&mut GongwenApp) + 'static,
    ) {
        self.enqueue_inbound_password(
            title.into(),
            subtitle.into(),
            notice,
            initial_password,
            Box::new(on_submit),
            Some(Box::new(on_cancel)),
        );
    }

    fn enqueue_inbound_password(
        &mut self,
        title: String,
        subtitle: String,
        notice: Option<String>,
        initial_password: &str,
        on_submit: InboundSubmitFn,
        on_cancel: Option<InboundCancelFn>,
    ) {
        let seq = self.next_prompt_seq();
        let prompt = InboundPasswordPrompt {
            seq,
            title,
            subtitle,
            password: Zeroizing::new(initial_password.to_owned()),
            show: false,
            notice,
            on_submit,
            on_cancel,
        };
        let can_show_now = self.inbound_password.is_none()
            && self.export_quick_risk.is_none()
            && self.export_session.is_none()
            && !self.other_modal_password_open();
        if can_show_now {
            self.inbound_password = Some(prompt);
        } else if self.inbound_password_queue.len() < MAX_QUEUED_PROMPTS {
            // 其它导入密码或快速风险确认开着时都排入 FIFO，任一时刻只激活一个模态。
            self.inbound_password_queue.push_back(prompt);
        } else {
            self.status = "导入密码请求过多，已忽略多余的重复请求。".into();
            // 队列满被丢弃时必须通知调用方取消回调，避免会话永久卡在「等待密码」状态。
            let mut prompt = prompt;
            if let Some(cancel) = prompt.on_cancel.take() {
                cancel(self);
            }
        }
    }

    fn other_modal_password_open(&self) -> bool {
        self.manuscript_zip_password.is_some()
    }

    /// 密码校验失败后保留原标题与回调重开（调用方重新提供回调）。
    /// 若当前正开着导出向导/风险确认框则暂缓弹出，避免两个模态框叠放。
    pub(crate) fn inbound_password_window(&mut self, ctx: &egui::Context) {
        if self.export_session.is_some()
            || self.export_quick_risk.is_some()
            || self.other_modal_password_open()
        {
            return;
        }
        self.refill_modal_prompts();
        let Some(pending) = self.inbound_password.as_mut() else {
            return;
        };
        let mut ok = false;
        let mut cancel = false;
        let title = pending.title.clone();
        let response = modal::dialog(
            ctx,
            egui::Id::unique("inbound_password_prompt"),
            title.as_str(),
            480.0,
            Dismiss::EscOnly,
            |ui| {
                ui.label(&pending.subtitle);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("密码");
                    crate::ime::exempt(theme::password_field(
                        ui,
                        egui::TextEdit::singleline(&mut *pending.password)
                            .margin(theme::password_field_margin()),
                        &mut pending.show,
                        260.0,
                    ));
                });
                if let Some(notice) = &pending.notice {
                    ui.colored_label(crate::theme::danger(), notice);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ok = theme::primary_icon_button_enabled(
                        ui,
                        !pending.password.is_empty(),
                        theme::Icon::LockOpen,
                        "确认",
                    )
                    .clicked();
                    cancel = ui.button("取消").clicked();
                });
            },
        );
        if cancel || response.dismissed {
            if let Some(mut pending) = self.inbound_password.take()
                && let Some(on_cancel) = pending.on_cancel.take()
            {
                on_cancel(self);
            }
            self.refill_modal_prompts();
            // 不覆盖全局 status：回调（如 ImportSession 取消汇总）或后台任务可自行写状态提示。
            return;
        }
        if ok && let Some(pending) = self.inbound_password.take() {
            if pending.password.is_empty() {
                self.inbound_password = Some(pending);
                return;
            }
            let password = pending.password.to_string();
            (pending.on_submit)(self, password);
            // 回调里可能刚打开了密码框或快速风险确认：refill 只在三个提示槽全空时按序补位。
            self.refill_modal_prompts();
        }
    }

    pub(crate) fn next_prompt_seq(&mut self) -> u64 {
        self.prompt_seq = self.prompt_seq.wrapping_add(1);
        self.prompt_seq
    }

    /// 跨队列统一补位：导出向导或任一提示框 active 时不动作；全空时比较三个等待队列
    /// 队首的全局入队序号（seq），取最早入队者进入 active，严格 FIFO 不互相插队。
    pub(crate) fn refill_modal_prompts(&mut self) {
        if self.export_session.is_some()
            || self.inbound_password.is_some()
            || self.export_quick_risk.is_some()
            || self.manuscript_zip_password.is_some()
        {
            return;
        }
        let inb = self.inbound_password_queue.front().map(|p| p.seq);
        let risk = self.export_quick_risk_queue.front().map(|p| p.seq);
        let zip = self
            .manuscript_zip_password_queue
            .front()
            .map(|(seq, _)| *seq);
        let Some(min_seq) = [inb, risk, zip].into_iter().flatten().min() else {
            return;
        };
        if inb == Some(min_seq) {
            self.inbound_password = self.inbound_password_queue.pop_front();
        } else if risk == Some(min_seq) {
            self.export_quick_risk = self.export_quick_risk_queue.pop_front();
        } else if let Some((_, dialog)) = self.manuscript_zip_password_queue.pop_front() {
            self.manuscript_zip_password = Some(dialog);
        }
    }

    fn export_quick_risk_window(&mut self, ctx: &egui::Context) {
        // 导出向导或其它密码模态打开时让步：不叠画也不消费状态，当前项保留原地等待。
        if self.export_session.is_some()
            || self.inbound_password.is_some()
            || self.other_modal_password_open()
        {
            return;
        }
        self.refill_modal_prompts();
        let Some(pending) = self.export_quick_risk.as_ref() else {
            return;
        };
        if pending.scope.verify().is_err() {
            self.export_quick_risk = None;
            self.refill_modal_prompts();
            self.status = "加密状态已变化，本次操作已取消。".into();
            return;
        }
        let mut ok = false;
        let mut cancel = false;
        let response = modal::dialog(
            ctx,
            egui::Id::unique("export_quick_risk"),
            "确认操作风险",
            500.0,
            Dismiss::EscOrBackdrop,
            |ui| {
                ui.label(egui::RichText::new(&pending.operation).strong());
                ui.add_space(6.0);
                for text in pending.risks.descriptions() {
                    ui.label(format!("• {text}"));
                    ui.add_space(2.0);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ok = ui
                        .add(theme::warning_icon_button(
                            theme::Icon::TriangleAlert,
                            "确认并继续",
                        ))
                        .clicked();
                    cancel = ui.button("取消").clicked();
                });
            },
        );
        if cancel || response.dismissed {
            self.export_quick_risk = None;
            self.status = "已取消操作。".into();
            self.refill_modal_prompts();
            return;
        }
        if ok && let Some(pending) = self.export_quick_risk.take() {
            if pending.scope.verify().is_err() {
                self.status = "工作区状态已变化，本次操作已取消。".into();
            } else {
                (pending.action)(self);
            }
            self.refill_modal_prompts();
        }
    }

    fn export_session_window(&mut self, ctx: &egui::Context) {
        let mut password_result: Option<anyhow::Result<()>> = None;
        if let Some(session) = self.export_session.as_mut() {
            if let Some(rx) = session.scan_rx.as_ref() {
                match rx.try_recv() {
                    Ok(scan) => {
                        session.medium_scan = Some(scan);
                        session.scan_rx = None;
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => {
                        session.scan_rx = None;
                        session.medium_scan = Some(crate::app::media_export::MediaScan {
                            devices: Vec::new(),
                            notices: vec![
                                "介质检测任务异常中断，请点击「重新检测介质」重试。".into(),
                            ],
                        });
                    }
                }
            }
            if let Some(rx) = session.pw.checking.as_ref() {
                match rx.try_recv() {
                    Ok(result) => {
                        session.pw.checking = None;
                        password_result = Some(result);
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => {
                        session.pw.checking = None;
                        session.pw.notice = "密码校验任务异常中断，请重新点击导出。".into();
                    }
                }
            }
        }
        if let Some(result) = password_result {
            if let Some(mut session) = self.export_session.take() {
                match result {
                    Ok(()) => match self.finish_session_password(&mut session) {
                        Ok(()) => self.continue_session_after_gates(session, ctx),
                        Err(error) => {
                            session.pw.notice = format!("{error:#}");
                            self.export_session = Some(session);
                        }
                    },
                    Err(error) => {
                        session.pw.notice = format!("{error:#}");
                        self.export_session = Some(session);
                    }
                }
            }
            return;
        }
        if self
            .export_session
            .as_ref()
            .is_some_and(|session| session.step != Step::Running && session.scope.verify().is_err())
        {
            self.close_export_session_as_cancelled("工作区状态已变化，本次导出已取消。");
            return;
        }

        let Some(mut session) = self.export_session.take() else {
            return;
        };
        let policy = PolicyEngine::new(
            session.request.sensitivity,
            self.config.export_policy,
            session.scope.unlock.is_some(),
            workspace_blocked_for_scope(&session.scope),
        );
        normalize_choices(&mut session, &policy);
        let default_dir = session.request.default_dir.clone();
        let checking = session.pw.checking.is_some();
        let action = match session.step {
            Step::Configure => render_configure(
                ctx,
                &mut session,
                &policy,
                default_dir.as_deref(),
                self.config.export_policy,
            ),
            Step::Risk => render_risk(ctx, &mut session, &policy),
            Step::Running => {
                modal::dialog(
                    ctx,
                    egui::Id::unique("unified_export_running"),
                    &session.request.title,
                    460.0,
                    Dismiss::EscOnly,
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(&session.progress);
                        });
                        ui.add_space(6.0);
                        ui.weak("正在后台处理，锁定应用会取消尚未完成的写出。请稍候…");
                    },
                );
                SessionUiAction::None
            }
        };
        self.export_session = Some(session);

        match action {
            SessionUiAction::None => {}
            SessionUiAction::Close => {
                if !checking {
                    self.close_export_session_as_cancelled("已取消导出，未生成文件。");
                }
            }
            SessionUiAction::Rescan => {
                if let Some(mut session) = self.export_session.take() {
                    self.start_medium_scan_for(&mut session, ctx, true);
                    self.export_session = Some(session);
                }
            }
            SessionUiAction::ConfirmRisk => self.confirm_session_risk(ctx),
            SessionUiAction::BackFromRisk => {
                if let Some(session) = self.export_session.as_mut() {
                    session.step = Step::Configure;
                    reset_risk_confirmation(session);
                }
            }
            SessionUiAction::Primary => self.start_session_from_configure(ctx),
        }
    }

    fn finish_session_password(&mut self, session: &mut ExportSession) -> anyhow::Result<()> {
        match session.request.password_offer {
            PasswordOffer::Backup => {
                session.key = Some(ExportKey::backup(
                    Zeroizing::new(session.pw.password.to_string()),
                    session.scope.clone(),
                ));
            }
            PasswordOffer::Export if !session.use_saved_password => {
                if let Some(handle) = crate::vault::key_handle() {
                    let protection =
                        prepare_unsaved_password_validated(&session.pw.password, &handle)?;
                    session.key = Some(ExportKey::from_protection(protection));
                } else {
                    session.key = Some(ExportKey::custom_archive(
                        Zeroizing::new(session.pw.password.to_string()),
                        session.scope.clone(),
                    ));
                }
            }
            PasswordOffer::Export => {
                let handle = crate::vault::key_handle()
                    .ok_or_else(|| anyhow::anyhow!("工作区未解锁，无法保存导出密码"))?;
                if session.pw.save_to_settings {
                    save_validated_password(&session.pw.password, &handle)?;
                }
                let protection = prepare_unsaved_password_validated(&session.pw.password, &handle)?;
                session.key = Some(ExportKey::from_protection(protection));
            }
        }
        session.pw.notice.clear();
        Ok(())
    }

    fn confirm_session_risk(&mut self, ctx: &egui::Context) {
        let Some(mut session) = self.export_session.take() else {
            return;
        };
        let policy = PolicyEngine::new(
            session.request.sensitivity,
            self.config.export_policy,
            session.scope.unlock.is_some(),
            workspace_blocked_for_scope(&session.scope),
        );
        let external_open = session.request.after.opens_external_program();
        let risks = policy.session_risks(session.mode, session.target_medium, external_open);
        if session.mode == SealMode::Plaintext {
            match PlaintextPermit::issue(risks, session.target_medium) {
                Ok(permit) => session.permit = Some(permit),
                Err(error) => {
                    session.notice = Some(format!("无法确认明文权限：{error:#}"));
                    self.export_session = Some(session);
                    return;
                }
            }
        } else {
            // 加密导出（含加密后外部打开）绝不签发明文许可。
            session.permit = None;
        }
        session.external_open_confirmed = risks.contains(RiskFlags::EXTERNAL_OPEN);
        session.risk_confirmed = true;
        self.continue_session_after_gates(session, ctx);
    }

    fn start_session_from_configure(&mut self, ctx: &egui::Context) {
        let Some(mut session) = self.export_session.take() else {
            return;
        };
        session.notice = None;
        if session.pw.checking.is_some() {
            self.export_session = Some(session);
            return;
        }
        if session.request.pdf_options.is_some() && !session.pdf_stamped && !session.pdf_compiled {
            session.notice = Some("请至少选择盖章件或非盖章件。".into());
            self.export_session = Some(session);
            return;
        }
        if session.scope.verify().is_err() {
            self.status = "工作区状态已变化，本次导出已取消。".into();
            return;
        }
        let policy = PolicyEngine::new(
            session.request.sensitivity,
            self.config.export_policy,
            session.scope.unlock.is_some(),
            workspace_blocked_for_scope(&session.scope),
        );
        if session.target_medium {
            if session.mode == SealMode::Plaintext && !policy.allow_plaintext(true) {
                session.notice = Some("当前设置或密级策略不允许明文刻录，请选择加密刻录。".into());
                self.export_session = Some(session);
                return;
            }
            let count = session
                .medium_scan
                .as_ref()
                .map(|scan| scan.devices.len())
                .unwrap_or(0);
            if count == 0 {
                session.notice =
                    Some("请先选择检测到的光盘或已认证 IS903 设备（或点击「重新检测」）。".into());
                self.export_session = Some(session);
                return;
            }
            if session.selected_device >= count {
                session.selected_device = 0;
            }
        }

        if session.mode != SealMode::Plaintext {
            let saved_missing = matches!(
                crate::export::protection::Protection::saved_state(),
                SavedExportPassword::Missing
            );
            let needs_editor = session.request.password_offer == PasswordOffer::Backup
                || !session.use_saved_password
                || saved_missing;
            if needs_editor {
                if session.pw.password.is_empty() || session.pw.password != session.pw.confirm {
                    session.pw.notice = if session.pw.password.is_empty() {
                        "请输入密码。".into()
                    } else {
                        "两次输入的密码不一致。".into()
                    };
                    self.export_session = Some(session);
                    return;
                }
                let kind = if session.request.password_offer == PasswordOffer::Backup {
                    PwCheckKind::BackupRules
                } else {
                    PwCheckKind::ExportRules
                };
                self.launch_password_check(&mut session, kind);
                self.export_session = Some(session);
                return;
            }
            match crate::export::protection::Protection::saved_state() {
                SavedExportPassword::Ready(protection) => {
                    session.key = Some(ExportKey::from_protection(protection));
                }
                SavedExportPassword::Missing => {
                    session.pw.notice.clear();
                    self.export_session = Some(session);
                    return;
                }
                SavedExportPassword::Unavailable(error) => {
                    session.notice = Some(format!("导出密码设置不可用：{error:#}"));
                    self.export_session = Some(session);
                    return;
                }
            }
        }
        self.continue_session_after_gates(session, ctx);
    }

    fn launch_password_check(&mut self, session: &mut ExportSession, kind: PwCheckKind) {
        let password = Zeroizing::new(session.pw.password.to_string());
        let (tx, rx) = mpsc::channel();
        session.pw.checking = Some(rx);
        session.pw.notice = "正在校验密码…".into();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<()> {
                // 无锁普通工作区可能没有 vault.dat（从未设锁或已停用锁）：没有登录密码可比，
                // 只需校验密码强度与 PDF 字节长度上限，不能因此拒绝自定义密码 7z 导出。
                let vault = crate::vault::Vault::load().ok();
                match kind {
                    PwCheckKind::ExportRules => match vault.as_ref() {
                        Some(vault) => crate::export::protection::validate_password_with_vault(
                            &password, vault,
                        ),
                        None => crate::export::protection::validate_password(&password),
                    },
                    PwCheckKind::BackupRules => {
                        crate::password_policy::validate_export(&password)?;
                        if let Some(vault) = vault.as_ref() {
                            anyhow::ensure!(
                                !vault.accepts_password(&password),
                                "备份密码不能与登录密码相同，请另设一个密码"
                            );
                        }
                        Ok(())
                    }
                }
            })();
            let _ = tx.send(result);
        });
    }

    fn continue_session_after_gates(&mut self, session: ExportSession, ctx: &egui::Context) {
        self.continue_session_after_gates_inner(session, ctx);
    }

    fn continue_session_after_gates_inner(
        &mut self,
        mut session: ExportSession,
        ctx: &egui::Context,
    ) {
        let policy = PolicyEngine::new(
            session.request.sensitivity,
            self.config.export_policy,
            session.scope.unlock.is_some(),
            workspace_blocked_for_scope(&session.scope),
        );
        let clamped = policy.clamp_mode(
            session.request.seal_offer,
            session.mode,
            session.target_medium,
        );
        if clamped != session.mode {
            session.mode = clamped;
            reset_risk_confirmation(&mut session);
        }
        if session.mode == SealMode::Plaintext && !policy.allow_plaintext(session.target_medium) {
            session.mode = policy.clamp_mode(
                session.request.seal_offer,
                SealMode::NativeFile,
                session.target_medium,
            );
            reset_risk_confirmation(&mut session);
            session.notice =
                Some("当前设置或密级策略不允许明文导出，已退回加密方式，请重新确认。".into());
            session.step = Step::Configure;
            self.export_session = Some(session);
            return;
        }
        let risks = policy.session_risks(
            session.mode,
            session.target_medium,
            session.request.after.opens_external_program(),
        );
        if !session.risk_confirmed && !risks.is_empty() {
            session.step = Step::Risk;
            self.export_session = Some(session);
            return;
        }
        if session.target_medium {
            let Some(medium) = session
                .medium_scan
                .as_ref()
                .and_then(|scan| scan.devices.get(session.selected_device))
                .cloned()
            else {
                session.notice = Some("请选择一个可用的刻录介质。".into());
                self.export_session = Some(session);
                return;
            };
            let Some(key) = crate::vault::key_handle() else {
                session.notice = Some("工作区未解锁，无法刻录介质。".into());
                self.export_session = Some(session);
                return;
            };
            self.launch_session_job(session, DeliveryDest::Medium(medium, key), ctx.clone());
            return;
        }

        if session.use_default_dir
            && let Some(dir) = session.request.default_dir.clone()
        {
            let target = if session.local_single_target() {
                LocalTarget::SingleFile(dir.join(session.default_local_file_name()))
            } else {
                LocalTarget::Directory(dir)
            };
            self.launch_session_job(session, DeliveryDest::Local(target), ctx.clone());
            return;
        }

        let mut spec = if session.local_single_target() {
            session.local_file_spec()
        } else {
            FileDialogSpec::pick_folder()
        };
        if let Some(dir) = session.request.default_dir.clone() {
            spec = spec.directory(dir);
        }
        session.picking_path = true;
        let session_id = session.id;
        self.export_session = Some(session);
        self.request_file_with_context(spec, move |app, path, wake| {
            let valid = app
                .export_session
                .as_ref()
                .is_some_and(|s| s.id == session_id && s.picking_path);
            if !valid {
                return;
            }
            let mut session = app.export_session.take().expect("已校验存在");
            session.picking_path = false;
            let Some(path) = path else {
                reset_risk_confirmation(&mut session);
                session.notice = None;
                app.status = "已取消选择位置，返回导出设置。".into();
                app.export_session = Some(session);
                return;
            };
            let target = if session.local_single_target() {
                LocalTarget::SingleFile(path)
            } else {
                LocalTarget::Directory(path)
            };
            app.launch_session_job(session, DeliveryDest::Local(target), wake);
        });
    }

    fn launch_session_job(
        &mut self,
        mut session: ExportSession,
        dest: DeliveryDest,
        ctx: egui::Context,
    ) {
        if let Some(before) = session.request.before_run.take()
            && let Err(error) = before(self)
        {
            let message = format!("导出准备失败：{error:#}");
            self.status = message.clone();
            if let Some(on_error) = session.request.on_error.take() {
                on_error(self, &message);
            }
            return;
        }
        let is_local_single = matches!(dest, DeliveryDest::Local(LocalTarget::SingleFile(_)));
        let is_medium_dest = matches!(dest, DeliveryDest::Medium(_, _));
        // 介质目标只在容器没有内存条目生成器（如 .gwx 稿件包、全量备份）时走流式容器刻录；
        // 本机目标沿用原逻辑（备份或 Archive7z 单文件走流式 7z）。
        let use_stream = if is_medium_dest {
            session.request.job.stream_file.is_some() && session.request.job.memory.is_none()
        } else {
            (session.request.password_offer == PasswordOffer::Backup
                || (is_local_single && session.mode == SealMode::Archive7z))
                && session.request.job.stream_file.is_some()
        };

        let options = ProduceInput {
            pdf_options: manuscript_io::PdfExportOptions {
                stamped: session.pdf_stamped,
                compiled: session.pdf_compiled,
            },
            include_send_package: session.include_send_package,
        };
        let mode = session.mode;
        let archive_stem = session.request.archive_stem.clone();
        let native_ext = session.request.native_ext;
        let key = session.key.take();
        let permit = session.permit.take();
        let external_open_confirmed = session.external_open_confirmed;
        let scope = session.scope.clone();
        let memory_fn = session.request.job.memory.take();
        let stream_fn = session.request.job.stream_file.take();

        let (local_target, medium_target) = match dest {
            DeliveryDest::Local(target) => (Some(target), None),
            DeliveryDest::Medium(medium, workspace) => (None, Some((medium, workspace))),
        };
        let is_medium = medium_target.is_some();

        if !use_stream && memory_fn.is_none() {
            let message = "当前导出组合不支持生成所选格式的文件。".to_owned();
            self.status = message.clone();
            if let Some(on_error) = session.request.on_error.take() {
                on_error(self, &message);
            }
            return;
        }

        session.step = Step::Running;
        session.running = true;
        session.progress = "正在准备导出…".into();
        let session_id = session.id;
        if let Some(doc_key) = session.request.busy_doc
            && let Some(index) = self.doc_index_of_key(doc_key)
        {
            self.docs[index].busy = true;
        }
        self.status = session.progress.clone();
        self.export_session = Some(session);

        let tx = self.sender.clone();
        let wake = ctx.clone();
        let burn_started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let burn_started_worker = std::sync::Arc::clone(&burn_started);
        std::thread::spawn(move || {
            // worker 全程绑定提交时捕获的完整句柄（保留 unlock_id、不写全局），
            // 且 `session_key_handle` 不受影响，`scope.verify()` 仍能探测重新解锁。
            let _worker_handle = crate::vault::enter_worker_handle(scope.unlock.clone());
            let progress_tx = tx.clone();
            let progress_wake = wake.clone();
            let mut progress = move |message: &str| {
                let _ = progress_tx.send(WorkerResult::ExportFlowProgress {
                    session_id,
                    message: message.to_owned(),
                });
                progress_wake.request_repaint();
            };
            let result: anyhow::Result<FlowOutcome> = (|| {
                scope.verify()?;
                let mut stream_medium_batch = None;
                if use_stream {
                    let key = key.as_ref().context("导出缺少密码凭据")?;
                    let stream_fn = stream_fn.expect("use_stream 已检查存在");
                    if is_medium {
                        // 流式加密容器先在临时目录写成完整加密文件，再读回封装为已加密批次刻录。
                        stream_medium_batch = Some(produce_stream_container_for_medium(
                            stream_fn,
                            key,
                            &options,
                            &archive_stem,
                            native_ext,
                            &mut progress,
                        )?);
                        scope.verify()?;
                    } else {
                        let target_path = match &local_target {
                            Some(LocalTarget::SingleFile(path)) => path.clone(),
                            _ => anyhow::bail!("流式导出缺少单文件目标路径"),
                        };
                        key.check_scope()?;
                        scope.verify()?;
                        let (written, summary) =
                            stream_fn(&target_path, key.password_text(), &options, &mut progress)?;
                        scope.verify()?;
                        return Ok(FlowOutcome {
                            message: summary,
                            files: vec![written],
                            is_medium: false,
                            is_encrypted: true,
                            seal_mode: mode,
                            mapping: Vec::new(),
                            external_open_confirmed,
                        });
                    }
                }
                let batch = if let Some(batch) = stream_medium_batch {
                    batch
                } else {
                    let memory_fn = memory_fn.expect("已检查 memory_fn 存在");
                    let entries = memory_fn(&options, &mut progress)?;
                    if let Some((medium, _)) = medium_target.as_ref() {
                        medium.precheck_entries_capacity(&entries, mode)?;
                    }
                    if mode != SealMode::Plaintext {
                        progress("正在加密导出文件…");
                    }
                    seal_batch(
                        entries,
                        mode,
                        &archive_stem,
                        key.as_ref(),
                        permit,
                        is_medium,
                    )?
                };
                let extra_note = batch.extra_note();
                let is_encrypted = batch.is_encrypted();
                if let Some((medium, medium_key)) = medium_target {
                    if let Some(k) = key.as_ref() {
                        k.check_scope()?;
                    }
                    medium.ensure_capacity(&batch)?;
                    scope.verify()?;
                    burn_started_worker.store(true, std::sync::atomic::Ordering::Relaxed);
                    progress("正在读取光盘并刻录校验…");
                    let report = medium.burn_sealed(&medium_key, batch)?;
                    let message = format!(
                        "已刻录到 {}：{} 个文件{}，已回读校验。{}{}",
                        medium.label(),
                        report.file_count,
                        report.renamed_note(),
                        if is_encrypted {
                            "已加密。"
                        } else {
                            "明文刻录。"
                        },
                        extra_note
                    );
                    return Ok(FlowOutcome {
                        message,
                        files: Vec::new(),
                        is_medium: true,
                        is_encrypted,
                        seal_mode: mode,
                        mapping: Vec::new(),
                        external_open_confirmed,
                    });
                }
                let target = local_target.context("缺少本机导出位置")?;
                // 封装加密可能耗时较久：写盘覆盖目标前再次确认工作区未锁定/切换、未开始停写。
                scope.verify()?;
                let written = write_local(batch, target)?;
                let files = written.files;
                let mapping = written.mapping;
                let message = if files.len() == 1 {
                    format!(
                        "已导出到 {}。{}{}",
                        files[0].display(),
                        if is_encrypted {
                            ""
                        } else {
                            "（明文文件）"
                        },
                        extra_note
                    )
                } else {
                    let dir = files
                        .first()
                        .and_then(|p| p.parent())
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    format!(
                        "已导出 {} 个文件到 {}。{}{}",
                        files.len(),
                        dir,
                        if is_encrypted {
                            ""
                        } else {
                            "（明文文件）"
                        },
                        extra_note
                    )
                };
                Ok(FlowOutcome {
                    message,
                    files,
                    is_medium: false,
                    is_encrypted,
                    seal_mode: mode,
                    mapping,
                    external_open_confirmed,
                })
            })();
            let result = result.map_err(|error| {
                if is_medium {
                    if burn_started_worker.load(std::sync::atomic::Ordering::Relaxed) {
                        format!("刻录未完成（介质可能已部分写入）：{error:#}")
                    } else {
                        format!("导出准备未完成，尚未开始刻录：{error:#}")
                    }
                } else {
                    format!("导出未完成：{error:#}")
                }
            });
            let _ = tx.send(WorkerResult::ExportFlowFinished { session_id, result });
            wake.request_repaint();
        });
    }

    pub(crate) fn handle_export_flow_progress(&mut self, session_id: u64, message: String) {
        if let Some(session) = self.export_session.as_mut()
            && session.id == session_id
            && session.step == Step::Running
        {
            session.progress = message.clone();
            self.status = message;
        }
    }

    pub(crate) fn handle_export_flow_finished(
        &mut self,
        session_id: u64,
        result: Result<FlowOutcome, String>,
    ) {
        let matches = self
            .export_session
            .as_ref()
            .is_some_and(|session| session.id == session_id);
        if !matches {
            return;
        }
        let mut session = self.export_session.take().expect("已校验存在");
        session.running = false;
        if let Some(doc_key) = session.request.busy_doc
            && let Some(index) = self.doc_index_of_key(doc_key)
        {
            self.docs[index].busy = false;
        }
        match result {
            Ok(outcome) => {
                self.status = outcome.message.clone();
                if let Some(on_done) = session.request.on_done.take() {
                    on_done(self, &outcome);
                }
            }
            Err(error) => {
                self.status = error.clone();
                if let Some(on_error) = session.request.on_error.take() {
                    on_error(self, &error);
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn take_export_before_run_for_test(&mut self) -> Option<BeforeRunFn> {
        self.export_session
            .as_mut()
            .and_then(|session| session.request.before_run.take())
    }

    pub(crate) fn close_export_session_as_cancelled(&mut self, status_message: &str) {
        if let Some(mut session) = self.export_session.take()
            && let Some(on_cancel) = session.request.on_cancel.take()
        {
            on_cancel(self);
        }
        self.status = status_message.to_owned();
    }

    pub(crate) fn cancel_export_session_on_lock(&mut self) {
        self.export_session = None;
        self.export_quick_risk = None;
        self.export_quick_risk_queue.clear();
        self.inbound_password = None;
        self.inbound_password_queue.clear();
        self.manuscript_zip_password = None;
        self.manuscript_zip_password_queue.clear();
    }

    pub(crate) fn export_flow_busy(&self) -> bool {
        self.export_session
            .as_ref()
            .is_some_and(ExportSession::is_running)
    }
}

fn reset_risk_confirmation(session: &mut ExportSession) {
    session.permit = None;
    session.risk_confirmed = false;
    session.external_open_confirmed = false;
}

fn normalize_choices(session: &mut ExportSession, policy: &PolicyEngine) {
    let next = policy.clamp_mode(
        session.request.seal_offer,
        session.mode,
        session.target_medium,
    );
    if next != session.mode {
        session.mode = next;
        reset_risk_confirmation(session);
    }
}

fn render_configure(
    ctx: &egui::Context,
    session: &mut ExportSession,
    policy: &PolicyEngine,
    default_dir: Option<&Path>,
    _settings: crate::models::ExportPolicySettings,
) -> SessionUiAction {
    let mut action = SessionUiAction::None;
    let initial_mode = session.mode;
    let initial_medium = session.target_medium;
    let external_open = session.request.after.opens_external_program();
    let title = session.request.title.clone();
    let response = modal::dialog(
        ctx,
        egui::Id::unique("unified_export_configure"),
        &title,
        580.0,
        Dismiss::EscOnly,
        |ui| {
            let checking = session.pw.checking.is_some();
            ui.label(egui::RichText::new(&session.request.operation).strong());
            ui.add_space(6.0);

            if session.request.pdf_options.is_some() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut session.pdf_stamped, "导出盖章件（取附件 PDF）");
                    ui.checkbox(&mut session.pdf_compiled, "导出非盖章件（编译 PDF）");
                });
            }
            if session.request.package_send_option {
                ui.checkbox(
                    &mut session.include_send_package,
                    "连同呈批件的送批材料一起打包",
                );
            }

            ui.separator();
            ui.strong("交付位置");
            if session.request.destination_offer == DestinationOffer::LocalAndMedium {
                if !policy.has_unlock_key {
                    session.target_medium = false;
                }
                let prev_medium = session.target_medium;
                ui.horizontal(|ui| {
                    ui.radio_value(&mut session.target_medium, false, "本机文件");
                    let medium_radio = ui.add_enabled(
                        policy.has_unlock_key,
                        egui::RadioButton::new(session.target_medium, "光盘 / IS903 设备"),
                    );
                    let medium_radio = if !policy.has_unlock_key {
                        medium_radio.on_disabled_hover_text(
                            "刻录到光盘或 IS903 需要已解锁的加密工作区（用于核对刻录与授权身份）",
                        )
                    } else {
                        medium_radio
                    };
                    if medium_radio.clicked() && policy.has_unlock_key {
                        session.target_medium = true;
                    }
                });
                if session.target_medium != prev_medium {
                    session.mode = policy.switch_target_mode(
                        session.request.seal_offer,
                        session.mode,
                        session.target_medium,
                    );
                }
            }
            if session.target_medium {
                render_media_picker(ui, session, &mut action);
            } else if let Some(dir) = default_dir {
                let dir_text = dir.display().to_string();
                ui.radio_value(
                    &mut session.use_default_dir,
                    true,
                    format!("默认位置：{dir_text}"),
                );
                ui.radio_value(&mut session.use_default_dir, false, "自选保存位置…");
            }

            ui.separator();
            ui.strong("加密与封装方式");
            let decision = policy.mode_decision(
                session.request.seal_offer,
                session.target_medium,
                external_open,
            );
            match session.request.seal_offer {
                SealOffer::ArchiveOnly => {
                    session.mode = SealMode::Archive7z;
                    ui.weak("密码 7z 容器（内容与文件名均加密，后缀按容器约定）。");
                }
                SealOffer::Choose {
                    allow_native,
                    allow_archive7z,
                    ..
                }
                | SealOffer::Auto {
                    allow_native,
                    allow_archive7z,
                } => {
                    if allow_native {
                        let native_radio = ui.add_enabled(
                            decision.allowed_native,
                            egui::RadioButton::new(
                                session.mode == SealMode::NativeFile,
                                "文件本身加密（PDF/Office 保留扩展名）",
                            ),
                        );
                        if native_radio.clicked() {
                            session.mode = SealMode::NativeFile;
                        }
                        if !policy.has_unlock_key {
                            native_radio.on_disabled_hover_text(
                                "文件本身加密需在已解锁的加密工作区中使用；当前可选择密码 7z 包或明文导出",
                            );
                        }
                    }
                    if allow_archive7z {
                        ui.add_enabled_ui(decision.allowed_archive7z, |ui| {
                            ui.radio_value(
                                &mut session.mode,
                                SealMode::Archive7z,
                                "整批打成密码 7z 包（文件名也加密）",
                            );
                        });
                    }
                    let allow_pw = decision.allowed_plaintext;
                    let label = if session.target_medium {
                        "不加密刻录（介质上为明文文件）"
                    } else {
                        "不加密（明文文件）"
                    };
                    let response = ui.add_enabled(
                        allow_pw,
                        egui::RadioButton::new(session.mode == SealMode::Plaintext, label),
                    );
                    if response.clicked() {
                        session.mode = SealMode::Plaintext;
                    }
                    if !allow_pw {
                        let reason =
                            if matches!(session.request.sensitivity, Sensitivity::DisasterBackup) {
                                "全量备份始终加密，不提供明文选项"
                            } else if matches!(session.request.sensitivity, Sensitivity::Classified)
                                && !session.target_medium
                            {
                                "秘密、机密、绝密及未知密级文件必须加密导出"
                            } else {
                                "已在「设置 → 导出」中关闭明文导出"
                            };
                        response.on_disabled_hover_text(reason);
                    }
                }
            }

            if session.mode != SealMode::Plaintext {
                ui.separator();
                ui.strong("密码方式");
                if session.request.password_offer == PasswordOffer::Backup {
                    ui.weak("全量备份使用独立密码，不保存到本机；恢复还需备份当时的应用锁密码。");
                    render_password_fields(ui, session, true, false);
                } else {
                    if !policy.has_unlock_key && session.use_saved_password {
                        session.use_saved_password = false;
                    }
                    ui.horizontal(|ui| {
                        let saved_radio = ui.add_enabled(
                            policy.has_unlock_key,
                            egui::RadioButton::new(
                                session.use_saved_password,
                                "使用导出密码（默认）",
                            ),
                        );
                        if saved_radio.clicked() {
                            session.use_saved_password = true;
                        }
                        if !policy.has_unlock_key {
                            saved_radio.on_disabled_hover_text(
                                "使用已保存导出密码需先解锁加密工作区；请直接输入本次导出密码",
                            );
                        }
                        let custom_label = if policy.has_unlock_key {
                            "本次使用其他密码"
                        } else {
                            "输入本次导出密码"
                        };
                        ui.radio_value(&mut session.use_saved_password, false, custom_label);
                    });
                    let missing_saved = session.use_saved_password
                        && matches!(
                            crate::export::protection::Protection::saved_state(),
                            SavedExportPassword::Missing
                        );
                    if missing_saved {
                        ui.weak("尚未设置导出密码，请设置本次使用的密码；可选择同时保存到设置。");
                        render_password_fields(ui, session, false, true);
                    } else if !session.use_saved_password {
                        render_password_fields(ui, session, false, false);
                    }
                }
            }

            if let Some(notice) = session.notice.as_deref().filter(|s| !s.is_empty()) {
                ui.add_space(4.0);
                ui.colored_label(crate::app::warn(), notice);
            }
            if !session.pw.notice.is_empty() && !checking {
                ui.colored_label(crate::theme::danger(), &session.pw.notice);
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let flags =
                    policy.session_risks(session.mode, session.target_medium, external_open);
                let primary_label = if flags.contains(RiskFlags::PLAINTEXT_MEDIA) {
                    "下一步：确认明文刻录"
                } else if flags.contains(RiskFlags::PLAINTEXT_FILE) {
                    "下一步：确认明文导出"
                } else if !flags.is_empty() {
                    "下一步：确认外部打开风险"
                } else if session.target_medium {
                    "下一步：加密刻录"
                } else if session.mode == SealMode::Plaintext {
                    "下一步：确认明文导出"
                } else {
                    "下一步：加密导出"
                };
                if theme::primary_icon_button_enabled(
                    ui,
                    !checking && !session.picking_path,
                    theme::Icon::ArrowRight,
                    primary_label,
                )
                .clicked()
                {
                    action = SessionUiAction::Primary;
                }
                if ui.button("取消").clicked() {
                    action = SessionUiAction::Close;
                }
            });
            if checking {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("正在后台校验密码…");
                });
            }
        },
    );
    if session.mode != initial_mode || session.target_medium != initial_medium {
        reset_risk_confirmation(session);
    }
    if response.dismissed {
        action = SessionUiAction::Close;
    }
    action
}

fn render_media_picker(
    ui: &mut egui::Ui,
    session: &mut ExportSession,
    action: &mut SessionUiAction,
) {
    // 纯本机请求不在打开向导时扫介质；切到介质页（含默认位置未扫过）才用真实 ui.ctx() 发起扫描。
    if session.medium_scan.is_none() && session.scan_rx.is_none() {
        session.medium_scan = None;
        session.selected_device = 0;
        session.scan_rx = Some(start_scan(ui.ctx(), crate::vault::key_handle()));
    }
    if session.medium_scan.is_none() && session.scan_rx.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("正在检测光盘与 IS903 设备…");
        });
    }
    if let Some(scan) = session.medium_scan.as_ref() {
        if scan.devices.is_empty() {
            ui.weak("未检测到可用的刻录介质。IS903 需先在「设置 → 导出」完成设备认证；实体光盘需有可刻录盘片。");
        } else {
            for (index, medium) in scan.devices.iter().enumerate() {
                let label = match medium {
                    crate::app::media_export::Medium::Is903(_) => {
                        format!("{}（整盘覆盖原内容）", medium.label())
                    }
                    crate::app::media_export::Medium::Optical(_) => medium.label(),
                };
                ui.radio_value(&mut session.selected_device, index, label);
            }
            if let Some(selected) = scan.devices.get(session.selected_device) {
                match selected {
                    crate::app::media_export::Medium::Is903(_) => {
                        ui.colored_label(
                            crate::theme::danger(),
                            "注意：IS903 刻录会整盘覆盖，盘内原有文件将被全部清空（不是追加）。请先备份需要保留的内容。",
                        );
                    }
                    crate::app::media_export::Medium::Optical(_) => {
                        ui.weak("实体光盘为追加刻录，保留盘上已有文件。");
                    }
                }
            }
        }
        for notice in &scan.notices {
            ui.weak(notice);
        }
    }
    if ui
        .add(theme::icon_text_button(
            theme::Icon::Refresh,
            "重新检测介质",
        ))
        .clicked()
    {
        *action = SessionUiAction::Rescan;
    }
}

fn render_password_fields(
    ui: &mut egui::Ui,
    session: &mut ExportSession,
    backup: bool,
    allow_save: bool,
) {
    let checking = session.pw.checking.is_some();
    ui.add_enabled_ui(!checking, |ui| {
        ui.horizontal(|ui| {
            ui.label(if backup { "备份密码" } else { "新密码" });
            crate::ime::exempt(theme::password_field(
                ui,
                egui::TextEdit::singleline(&mut *session.pw.password)
                    .margin(theme::password_field_margin()),
                &mut session.pw.show,
                220.0,
            ));
            if ui.button("随机生成").clicked() {
                session.pw.password =
                    Zeroizing::new(crate::export::protection::generated_password());
                session.pw.confirm = Zeroizing::new(session.pw.password.to_string());
                session.pw.show = true;
                session.pw.show_confirm = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label("确认密码");
            crate::ime::exempt(theme::password_field(
                ui,
                egui::TextEdit::singleline(&mut *session.pw.confirm)
                    .margin(theme::password_field_margin()),
                &mut session.pw.show_confirm,
                220.0,
            ));
        });
        ui.weak(crate::password_policy::EXPORT_HINT);
        if allow_save {
            ui.checkbox(
                &mut session.pw.save_to_settings,
                "同时保存到导出设置（以后导出直接使用）",
            );
        }
    });
}

fn render_risk(
    ctx: &egui::Context,
    session: &mut ExportSession,
    policy: &PolicyEngine,
) -> SessionUiAction {
    let mut action = SessionUiAction::None;
    let flags = policy.session_risks(
        session.mode,
        session.target_medium,
        session.request.after.opens_external_program(),
    );
    let is_plaintext =
        flags.contains(RiskFlags::PLAINTEXT_FILE) || flags.contains(RiskFlags::PLAINTEXT_MEDIA);
    let title = if is_plaintext {
        "确认明文导出风险"
    } else {
        "确认外部打开风险"
    };
    let headline = if is_plaintext {
        format!("{}（明文）", session.request.operation)
    } else {
        session.request.operation.clone()
    };
    let response = modal::dialog(
        ctx,
        egui::Id::unique("unified_export_risk"),
        title,
        540.0,
        Dismiss::EscOnly,
        |ui| {
            ui.label(egui::RichText::new(&headline).strong());
            ui.add_space(6.0);
            for text in flags.descriptions() {
                ui.label(format!("• {text}"));
                ui.add_space(3.0);
            }
            ui.add_space(8.0);
            ui.weak("本次确认只对当前这次导出有效；取消不会创建目录、打开文件框或写任何文件。");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(theme::warning_icon_button(
                        theme::Icon::TriangleAlert,
                        "确认风险并继续",
                    ))
                    .clicked()
                {
                    action = SessionUiAction::ConfirmRisk;
                }
                if ui.button("返回修改").clicked() {
                    action = SessionUiAction::BackFromRisk;
                }
                if ui.button("取消导出").clicked() {
                    action = SessionUiAction::Close;
                }
            });
        },
    );
    if response.dismissed && matches!(action, SessionUiAction::None) {
        action = SessionUiAction::BackFromRisk;
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::pipeline::policy::RiskFlags;
    use crate::storage;
    use crate::test_support::harness_ui_state;
    use egui_kittest::kittest::Queryable;
    use std::time::Duration;

    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            crate::vault::clear_key_handle();
            storage::set_test_config_dir(None);
        }
    }

    fn plain_workspace() -> (tempfile::TempDir, Reset) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("cfg")).unwrap();
        storage::set_test_config_dir(Some(dir.path().join("cfg")));
        (dir, Reset)
    }

    #[test]
    fn plaintext_session_confirms_risk_inline_before_writing_any_file() {
        let (dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        let ctx = egui::Context::default();
        let req = ExportRequest {
            native_ext: "txt",
            seal_offer: SealOffer::Choose {
                default: SealMode::Plaintext,
                allow_native: false,
                allow_archive7z: true,
            },
            default_dir: Some(dir.path().to_path_buf()),
            prefer_default_dir: true,
            ..ExportRequest::new(
                "导出文本",
                "导出测试说明文本",
                Sensitivity::AuxiliarySensitive,
                "note",
            )
        }
        .with_memory_job(|_, _| {
            Ok(vec![(
                "note.txt".to_owned(),
                "你好导出".as_bytes().to_vec(),
            )])
        });
        assert!(app.open_export_session(&ctx, req));
        if let Some(session) = app.export_session.as_mut() {
            session.scan_rx = None;
            session.medium_scan = Some(MediaScan::default());
        }

        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("下一步：确认明文导出").click();
            harness.run_steps(2);
        }
        assert!(
            !dir.path().join("note.txt").exists(),
            "仅进入明文风险确认页而不点确认时绝不能提前写文件"
        );
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("确认风险并继续").click();
            harness.run_steps(1);
        }
        // 收集后台完成消息并交给主线程收尾。
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            match app.receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(WorkerResult::ExportFlowFinished { session_id, result }) => {
                    app.handle_export_flow_finished(session_id, result);
                    break;
                }
                Ok(WorkerResult::ExportFlowProgress { .. }) => continue,
                Ok(_) => continue,
                Err(_) if std::time::Instant::now() < deadline => continue,
                Err(error) => panic!("等待导出结果超时或断开：{error}"),
            }
        }
        assert!(app.export_session.is_none());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("note.txt")).unwrap(),
            "你好导出"
        );
        assert!(app.status.contains("已导出到"), "{}", app.status);
    }

    #[test]
    fn native_file_session_uses_saved_export_password_and_encodes_archive() {
        use crate::export::protection::ExportPolicy;
        let (dir, _reset) = plain_workspace();
        crate::vault::set_key_handle([55; 32], true);
        ExportPolicy {
            enabled: true,
            password: "Jade!River7Cloud".into(),
        }
        .save(&crate::vault::key_handle().unwrap())
        .unwrap();

        let mut app = crate::app::management_samples::fixture();
        let ctx = egui::Context::default();
        let req = ExportRequest {
            native_ext: "txt",
            seal_offer: SealOffer::Choose {
                default: SealMode::NativeFile,
                allow_native: true,
                allow_archive7z: true,
            },
            default_dir: Some(dir.path().to_path_buf()),
            prefer_default_dir: true,
            ..ExportRequest::new(
                "加密导出",
                "导出加密文本",
                Sensitivity::Classified,
                "机密说明",
            )
        }
        .with_memory_job(|_, _| {
            Ok(vec![(
                "机密说明.txt".to_owned(),
                "敏感正文".as_bytes().to_vec(),
            )])
        });
        assert!(app.open_export_session(&ctx, req));
        if let Some(session) = app.export_session.as_mut() {
            session.scan_rx = None;
            session.medium_scan = Some(MediaScan::default());
        }
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            // 涉密不允许明文：radio 存在但禁用，点击也不会改模式。
            harness.get_by_label("不加密（明文文件）").click();
            harness.run_steps(1);
            harness.get_by_label("下一步：加密导出").click();
            harness.run_steps(1);
        }

        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            match app.receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(WorkerResult::ExportFlowFinished { session_id, result }) => {
                    app.handle_export_flow_finished(session_id, result);
                    break;
                }
                Ok(WorkerResult::ExportFlowProgress { .. }) => continue,
                Ok(_) => continue,
                Err(_) if std::time::Instant::now() < deadline => continue,
                Err(error) => panic!("等待加密导出结果超时：{error}"),
            }
        }
        let sealed_path = dir.path().join("机密说明.7z");
        assert!(
            sealed_path.exists(),
            "txt 在原生加密下应输出 7z：{}",
            app.status
        );
        let bytes = std::fs::read(&sealed_path).unwrap();
        let map = crate::import::read_7z_entries(&bytes, "Jade!River7Cloud", &Default::default())
            .unwrap();
        assert_eq!(map.get("机密说明.txt").unwrap(), "敏感正文".as_bytes());
    }

    #[test]
    fn stream_container_for_medium_keeps_extension_and_cleans_temp_files() {
        use crate::export::pipeline::credential::ExportKey;
        let tmp_root = tempfile::tempdir().unwrap();
        let captured_parent = std::sync::Arc::new(std::sync::Mutex::new(None));
        let captured_for_job = captured_parent.clone();
        let stream_job: StreamFileProduceFn = Box::new(
            move |target: &Path,
                  password: &str,
                  _input: &ProduceInput,
                  _progress|
                  -> anyhow::Result<(PathBuf, String)> {
                assert_eq!(password, "Container!Pw9");
                *captured_for_job.lock().unwrap() = target.parent().map(|p| p.to_path_buf());
                let path = target.with_extension("gwx");
                std::fs::write(&path, b"encrypted-gwx-payload")?;
                Ok((path, "done".into()))
            },
        );
        let scope = WorkspaceScope::capture();
        let key = ExportKey::custom_archive(Zeroizing::new("Container!Pw9".to_owned()), scope);
        let options = ProduceInput {
            pdf_options: manuscript_io::PdfExportOptions {
                stamped: true,
                compiled: true,
            },
            include_send_package: true,
        };
        let batch = produce_stream_container_for_medium(
            stream_job,
            &key,
            &options,
            "稿件包-demo",
            "gwx",
            &mut |_| {},
        )
        .unwrap();
        assert!(batch.is_encrypted(), "已加密容器不得标记为明文");
        assert_eq!(batch.len(), 1);
        let files = batch.into_files();
        assert!(files.contains_key("稿件包-demo.gwx"));
        assert_eq!(
            files.get("稿件包-demo.gwx").map(Vec::as_slice),
            Some(b"encrypted-gwx-payload".as_slice())
        );
        let parent = captured_parent.lock().unwrap().clone().unwrap();
        assert!(parent.starts_with(tmp_root.path().parent().unwrap_or(Path::new("/"))));
        assert!(!parent.exists(), "临时容器目录在返回后必须已被清理");
    }

    #[test]
    fn archive_only_session_shows_medium_radio_without_plaintext_option() {
        let (_dir, _reset) = plain_workspace();
        crate::vault::set_key_handle([73; 32], true);
        let mut app = crate::app::management_samples::fixture();
        app.vault_locked = true;
        let request = ExportRequest {
            seal_offer: SealOffer::ArchiveOnly,
            destination_offer: DestinationOffer::LocalAndMedium,
            expected_single: true,
            native_ext: "gwx",
            ..ExportRequest::new(
                "导出稿件包",
                "测试容器介质交付",
                Sensitivity::Classified,
                "pkg",
            )
        }
        .with_stream_file_job(|path, _pw, _input, _progress| Ok((path.to_path_buf(), "ok".into())));
        assert!(app.open_export_session(&egui::Context::default(), request));
        {
            let mut session = app.export_session.take().unwrap();
            session.scan_rx = None;
            session.medium_scan = Some(MediaScan::default());
            app.export_session = Some(session);
        }
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(3);
            assert!(
                harness.query_by_label("光盘 / IS903 设备").is_some(),
                "ArchiveOnly 会话在 LocalAndMedium 下应显示光盘 / IS903 选项"
            );
            assert!(
                harness.query_by_label("不加密（明文文件）").is_none(),
                "ArchiveOnly 不得提供明文封装选项"
            );
        }
        crate::vault::clear_key_handle();
    }

    #[test]
    fn unlocked_workspace_with_enabled_app_lock_opens_and_lock_cancels() {
        let (_dir, _reset) = plain_workspace();
        // 模拟「应用锁已启用」但当前处于解锁状态：key_handle 在内存里，UI 的 vault_locked 标志为 true。
        crate::vault::set_key_handle([91; 32], true);
        let mut app = crate::app::management_samples::fixture();
        app.vault_locked = true;

        let req = ExportRequest::new(
            "测试导出",
            "导出测试文本",
            Sensitivity::Unclassified { internal: true },
            "note",
        )
        .with_memory_job(|_, _| Ok(vec![("note.txt".into(), b"ok".to_vec())]));
        let opened = app.open_export_session(&egui::Context::default(), req);
        assert!(
            opened && app.export_session.is_some(),
            "已启用应用锁但已解锁的工作区必须能打开导出，status={}",
            app.status
        );
        app.export_session.as_mut().unwrap().scan_rx = None;

        // 会话打开后真正锁屏（密钥消失），渲染一帧应自动取消会话。
        crate::vault::clear_key_handle();
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
        }
        assert!(
            app.export_session.is_none(),
            "密钥消失（真实锁屏）时必须取消进行中的导出会话"
        );
        crate::vault::clear_key_handle();
    }

    #[test]
    fn quick_risk_and_inbound_password_dialogs_dispatch_or_cancel() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.open_export_risk_confirm("测试剪贴板风险", RiskFlags::CLIPBOARD, |app| {
            app.status = "quick-confirmed".into();
        });
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("确认并继续").click();
            harness.run_steps(2);
        }
        assert_eq!(app.status, "quick-confirmed");
        assert!(app.export_quick_risk.is_none());

        app.request_inbound_password(
            "输入词表密码",
            "请输入密码",
            "initial-pw",
            |app, pw| {
                app.status = format!("inbound:{pw}");
            },
        );
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("确认").click();
            harness.run_steps(2);
        }
        assert_eq!(app.status, "inbound:initial-pw");
        assert!(app.inbound_password.is_none());
    }

    #[test]
    fn inbound_password_prompts_queue_and_cancel_preserves_other_status() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.status = "其它后台任务已完成。".into();

        let second_called = std::sync::Arc::new(std::sync::Mutex::new(None));
        let second_for_cb = std::sync::Arc::clone(&second_called);
        app.request_inbound_password("第一个包密码", "包一", "", move |_app, _pw| {
            panic!("第一个弹窗被取消后回调不应执行");
        });
        app.request_inbound_password("第二个包密码", "包二", "pw-two", move |_app, pw| {
            *second_for_cb.lock().unwrap() = Some(pw);
        });
        assert!(
            app.inbound_password_queue.len() == 1,
            "第二个请求应排队而不是覆盖"
        );

        // 先取消第一个：弹出第二个且不覆盖已有全局 status。
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("取消").click();
            harness.run_steps(2);
        }
        assert_eq!(app.status, "其它后台任务已完成。");
        assert_eq!(
            app.inbound_password.as_ref().map(|p| p.title.as_str()),
            Some("第二个包密码")
        );
        assert!(app.inbound_password_queue.is_empty());

        // 输入密码确认后调用第二个回调并清空弹窗。
        app.inbound_password.as_mut().unwrap().password = Zeroizing::new("typed-pw".to_owned());
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("确认").click();
            harness.run_steps(2);
        }
        assert_eq!(second_called.lock().unwrap().as_deref(), Some("typed-pw"));
        assert!(app.inbound_password.is_none());
    }

    #[test]
    fn open_export_session_refused_while_inbound_password_active() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.request_inbound_password("词表密码", "请输入", "", |_app, _pw| {});
        let request = ExportRequest::new(
            "测试导出",
            "测试",
            crate::export::pipeline::policy::Sensitivity::Classified,
            "test",
        );
        assert!(!app.open_export_session(&egui::Context::default(), request));
        assert!(app.export_session.is_none());
        assert_eq!(app.status, "请先处理当前的导入密码窗口。");
    }

    #[test]
    fn password_check_disconnected_clears_checking_instead_of_stuck() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        let mut req = ExportRequest::new(
            "测试导出",
            "测试",
            crate::export::pipeline::policy::Sensitivity::Unclassified { internal: false },
            "t",
        );
        req.destination_offer = DestinationOffer::Local;
        assert!(app.open_export_session(&egui::Context::default(), req));
        let (tx, rx) = mpsc::channel::<anyhow::Result<()>>();
        app.export_session.as_mut().unwrap().pw.checking = Some(rx);
        drop(tx); // 模拟校验线程 panic/退出断开通道

        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
        }
        let session = app.export_session.as_ref().unwrap();
        assert!(
            session.pw.checking.is_none(),
            "断开后必须清掉 checking 标志"
        );
        assert!(
            session.pw.notice.contains("异常中断"),
            "{}",
            session.pw.notice
        );
    }

    #[test]
    fn configure_esc_and_risk_cancel_close_export_session() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        let req = ExportRequest::new(
            "测试导出",
            "测试",
            crate::export::pipeline::policy::Sensitivity::Classified,
            "t",
        );
        assert!(app.open_export_session(&egui::Context::default(), req));
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.key_press(egui::Key::Escape);
            harness.run_steps(2);
        }
        assert!(
            app.export_session.is_none(),
            "Configure 页 Esc 应关闭导出会话"
        );

        // Risk 页有「取消导出」按钮，Esc 返回 Configure。
        let mut req = ExportRequest::new(
            "明文导出",
            "明文",
            crate::export::pipeline::policy::Sensitivity::Unclassified { internal: false },
            "t",
        );
        req.seal_offer = SealOffer::Choose {
            default: SealMode::Plaintext,
            allow_native: false,
            allow_archive7z: true,
        };
        assert!(app.open_export_session(&egui::Context::default(), req));
        app.export_session.as_mut().unwrap().step = Step::Risk;
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("取消导出").click();
            harness.run_steps(2);
        }
        assert!(
            app.export_session.is_none(),
            "Risk 页「取消导出」应关闭会话"
        );
    }

    #[test]
    fn cancel_quick_risk_confirm_clears_prompt_and_sets_cancel_status() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.open_export_risk_confirm(
            "用系统程序打开 Word",
            RiskFlags::EXTERNAL_OPEN,
            |_app| {
                panic!("取消确认后回调不应执行");
            },
        );
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("取消").click();
            harness.run_steps(2);
        }
        assert!(app.export_quick_risk.is_none());
        assert!(app.export_quick_risk_queue.is_empty());
        assert_eq!(app.status, "已取消操作。");
    }

    #[test]
    fn quick_risk_queue_never_overwrites_and_drains_in_fifo_order() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        let first_count = Arc::new(AtomicUsize::new(0));
        let second_count = Arc::new(AtomicUsize::new(0));
        let first_cb = Arc::clone(&first_count);
        let second_cb = Arc::clone(&second_count);

        app.open_export_risk_confirm("第一个风险确认", RiskFlags::CLIPBOARD, move |_app| {
            first_cb.fetch_add(1, Ordering::SeqCst);
        });
        app.open_export_risk_confirm(
            "第二个风险确认",
            RiskFlags::PRINT_QUEUE,
            move |_app| {
                second_cb.fetch_add(1, Ordering::SeqCst);
            },
        );
        assert_eq!(
            app.export_quick_risk.as_ref().map(|p| p.operation.as_str()),
            Some("第一个风险确认"),
            "后到的确认不得覆盖正在显示的弹窗"
        );
        assert_eq!(app.export_quick_risk_queue.len(), 1);

        // 取消第一个：第二个按 FIFO 顶上，两者回调都未执行。
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| {
                    app.export_quick_risk_window(ui.ctx())
                },
                &mut app,
            );
            harness.run_steps(2);
            assert!(harness.query_by_label("第一个风险确认").is_some());
            harness.get_by_label("取消").click();
            harness.run_steps(2);
        }
        assert_eq!(first_count.load(Ordering::SeqCst), 0);
        assert_eq!(second_count.load(Ordering::SeqCst), 0);
        assert_eq!(
            app.export_quick_risk.as_ref().map(|p| p.operation.as_str()),
            Some("第二个风险确认")
        );
        assert!(app.export_quick_risk_queue.is_empty());

        // 确认第二个：只执行第二个回调一次，随后队列清空。
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| {
                    app.export_quick_risk_window(ui.ctx())
                },
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("确认并继续").click();
            harness.run_steps(2);
        }
        assert_eq!(first_count.load(Ordering::SeqCst), 0);
        assert_eq!(second_count.load(Ordering::SeqCst), 1);
        assert!(app.export_quick_risk.is_none());

        // 锁定/清理工作区时当前项与队列项一并清空。
        app.open_export_risk_confirm("锁定前确认一", RiskFlags::CLIPBOARD, |_app| {});
        app.open_export_risk_confirm("锁定前确认二", RiskFlags::CLIPBOARD, |_app| {});
        assert!(app.export_quick_risk.is_some());
        assert_eq!(app.export_quick_risk_queue.len(), 1);
        app.cancel_export_session_on_lock();
        assert!(app.export_quick_risk.is_none());
        assert!(app.export_quick_risk_queue.is_empty());
    }

    #[test]
    fn quick_risk_and_inbound_password_never_both_active_and_drain_in_order() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.open_export_risk_confirm("风险甲", RiskFlags::CLIPBOARD, |app| {
            app.status = "risk-done".into();
        });
        app.request_inbound_password("密码甲", "请输入密码", "pw-a", |app, pw| {
            app.status = format!("pw:{pw}");
        });
        assert!(
            app.inbound_password.is_none(),
            "QuickRisk 开着时密码请求只能进队列，不得同时 active"
        );
        assert_eq!(app.inbound_password_queue.len(), 1);

        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(3);
            assert!(harness.query_by_label("风险甲").is_some());
            assert!(harness.query_by_label("请输入密码").is_none());
            harness.get_by_label("确认并继续").click();
            harness.run_steps(2);
        }
        assert!(app.export_quick_risk.is_none());
        assert_eq!(app.status, "risk-done");

        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            assert!(harness.query_by_label("请输入密码").is_some());
            harness.get_by_label("确认").click();
            harness.run_steps(2);
        }
        assert_eq!(app.status, "pw:pw-a");
        assert!(app.inbound_password.is_none());
        assert!(app.inbound_password_queue.is_empty());
    }

    #[test]
    fn quick_risk_refill_does_not_overtake_queued_passwords() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.open_export_risk_confirm("风险甲", RiskFlags::CLIPBOARD, |_app| {});
        app.request_inbound_password("密码一", "请输入密码", "pw", |_app, _pw| {});
        app.open_export_risk_confirm("风险乙", RiskFlags::CLIPBOARD, |app| {
            app.status = "risk-b-done".into();
        });
        assert_eq!(app.inbound_password_queue.len(), 1);
        assert_eq!(app.export_quick_risk_queue.len(), 1);

        // 取消当前风险甲：补位必须先让密码队列里的密码一上位，不能先弹风险乙。
        app.export_quick_risk = None;
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            assert!(harness.query_by_label("请输入密码").is_some());
            assert!(harness.query_by_label("风险乙").is_none());
            drop(harness);
            assert!(app.inbound_password.is_some());
            assert!(app.export_quick_risk.is_none());
            assert_eq!(app.export_quick_risk_queue.len(), 1);

            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.get_by_label("确认").click();
            harness.run_steps(3);
            assert!(harness.query_by_label("风险乙").is_some());
            drop(harness);
            assert!(app.inbound_password.is_none());
        }
    }

    #[test]
    fn inbound_submit_callback_opening_quick_risk_does_not_collide_with_queued_password() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.request_inbound_password("密码一", "第一把密码", "one", |app, pw| {
            assert_eq!(pw, "one");
            app.open_export_risk_confirm("回调内风险", RiskFlags::CLIPBOARD, |app| {
                app.status = "inner-risk-done".into();
            });
        });
        app.request_inbound_password("密码二", "第二把密码", "two", |app, pw| {
            app.status = format!("second:{pw}");
        });

        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("确认").click();
            harness.run_steps(3);
            drop(harness);
            assert!(
                !(app.export_quick_risk.is_some() && app.inbound_password.is_some()),
                "提交回调打开 QuickRisk 时不得再把队列里的密码框补位成 active"
            );
            assert!(app.export_quick_risk.is_some());
            assert!(app.inbound_password.is_none());
            assert_eq!(app.inbound_password_queue.len(), 1);
        }
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            assert!(harness.query_by_label("回调内风险").is_some());
            harness.get_by_label("确认并继续").click();
            harness.run_steps(2);
        }
        assert_eq!(app.status, "inner-risk-done");

        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            assert!(harness.query_by_label("第二把密码").is_some());
            harness.get_by_label("确认").click();
            harness.run_steps(2);
        }
        assert_eq!(app.status, "second:two");
        assert!(app.inbound_password.is_none());
        assert!(app.export_quick_risk.is_none());
    }

    #[test]
    fn zip_password_requests_queue_fifo_without_overwriting_and_lock_clears_them() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.open_export_risk_confirm("先出的风险确认", RiskFlags::CLIPBOARD, |app| {
            app.status = "risk-done".into();
        });
        // QuickRisk 开着时开 `.gwx` 密码框：必须排队，不得顶掉 QuickRisk，也不得 active。
        app.open_zip_password_dialog(crate::app::manuscript_ui::ZipPasswordPurpose::Import(
            PathBuf::from("甲.gwx"),
        ));
        assert!(app.manuscript_zip_password.is_none());
        assert!(app.export_quick_risk.is_some());
        assert_eq!(app.manuscript_zip_password_queue.len(), 1);

        // 再开一个 `.gwx`：不得直接覆盖当前/排队中的第一个，只进队列。
        app.open_zip_password_dialog(crate::app::manuscript_ui::ZipPasswordPurpose::Import(
            PathBuf::from("乙.gwx"),
        ));
        assert_eq!(app.manuscript_zip_password_queue.len(), 2);

        // 取消当前风险确认后，按跨队列 seq 顺序：甲.gwx 上位，乙.gwx 仍排队。
        app.export_quick_risk = None;
        app.refill_modal_prompts();
        assert!(app.manuscript_zip_password.is_some());
        assert_eq!(app.manuscript_zip_password_queue.len(), 1);

        // 甲.gwx 关闭后由 UI 循环补位，乙.gwx 自动上位。
        app.manuscript_zip_password = None;
        let mut harness = harness_ui_state(
            |ui: &mut egui::Ui, app: &mut &mut GongwenApp| {
                app.zip_password_window(ui.ctx());
                app.export_windows_ui(ui.ctx());
            },
            &mut app,
        );
        harness.run_steps(3);
        drop(harness);
        assert!(app.manuscript_zip_password.is_some(), "乙.gwx 应按序补位");
        assert!(app.manuscript_zip_password_queue.is_empty());

        // 锁定清理同时关闭密码框并清空密码队列。
        app.open_zip_password_dialog(crate::app::manuscript_ui::ZipPasswordPurpose::Import(
            PathBuf::from("丙.gwx"),
        ));
        app.cancel_export_session_on_lock();
        assert!(app.manuscript_zip_password.is_none());
        assert!(app.manuscript_zip_password_queue.is_empty());
    }

    #[test]
    fn inbound_password_backdrop_click_keeps_password_esc_cancels_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        let cancelled = std::sync::Arc::new(AtomicUsize::new(0));
        let flag = std::sync::Arc::clone(&cancelled);
        app.request_inbound_password_full(
            "加密文件密码",
            "请输入密码",
            None,
            "",
            |_app, _pw| {},
            move |_app| {
                flag.fetch_add(1, Ordering::SeqCst);
            },
        );
        let mut harness = harness_ui_state(
            |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
            &mut app,
        );
        harness.run_steps(3);
        let pos = egui::pos2(5.0, 5.0);
        let btn = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        harness
            .input_mut()
            .events
            .extend([egui::Event::PointerMoved(pos), btn(true)]);
        harness.step();
        harness.input_mut().events.push(btn(false));
        harness.step();
        harness.run_steps(2);
        drop(harness);
        assert!(
            app.inbound_password.is_some(),
            "输入密码途中误点遮罩不得丢掉已敲密码并取消导入"
        );

        let mut harness = harness_ui_state(
            |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
            &mut app,
        );
        harness.run_steps(2);
        harness.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.run_steps(2);
        drop(harness);
        assert!(app.inbound_password.is_none(), "Esc 应关闭密码框");
        assert_eq!(cancelled.load(Ordering::SeqCst), 1, "取消回调只调用一次");
    }

    #[test]
    fn inbound_password_queue_full_drop_calls_on_cancel() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        app.request_inbound_password("当前密码", "", "x", |_app, _| {});
        for i in 0..MAX_QUEUED_PROMPTS {
            app.request_inbound_password(format!("排队 {i}"), "", "", |_app, _| {});
        }
        let cancelled = std::sync::Arc::new(AtomicUsize::new(0));
        let flag = std::sync::Arc::clone(&cancelled);
        app.request_inbound_password_full(
            "溢出请求",
            "",
            None,
            "",
            |_app, _| {},
            move |_app| {
                flag.fetch_add(1, Ordering::SeqCst);
            },
        );
        assert_eq!(
            cancelled.load(Ordering::SeqCst),
            1,
            "溢出丢弃必须调 on_cancel"
        );
        assert_eq!(
            app.inbound_password.as_ref().map(|p| p.title.as_str()),
            Some("当前密码"),
            "溢出请求绝不能顶掉当前正在显示的密码框"
        );
        assert_eq!(app.inbound_password_queue.len(), MAX_QUEUED_PROMPTS);
    }

    #[test]
    fn quick_risk_does_not_overlap_open_export_session() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        let request = ExportRequest::new(
            "测试导出",
            "测试导出会话与快速确认互斥",
            Sensitivity::Classified,
            "t",
        )
        .with_memory_job(|_, _| Ok(vec![("t.txt".to_owned(), b"x".to_vec())]));
        assert!(app.open_export_session(&egui::Context::default(), request));
        app.export_session.as_mut().unwrap().scan_rx = None;

        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&called);
        app.open_export_risk_confirm(
            "向导期间的外部打开确认",
            RiskFlags::EXTERNAL_OPEN,
            move |_| {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        );
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_windows_ui(ui.ctx()),
                &mut app,
            );
            harness.run_steps(4);
            assert!(
                harness.query_by_label("向导期间的外部打开确认").is_none(),
                "导出向导打开时 QuickRisk 不得叠画"
            );
        }
        assert!(app.export_session.is_some());
        assert_eq!(
            app.export_quick_risk.as_ref().map(|p| p.operation.as_str()),
            Some("向导期间的外部打开确认"),
            "QuickRisk 必须保留原项等待向导关闭"
        );
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn encrypted_external_open_session_confirms_risk_once_inside_wizard() {
        use crate::export::protection::ExportPolicy;
        let (dir, _reset) = plain_workspace();
        crate::vault::set_key_handle([57; 32], true);
        ExportPolicy {
            enabled: true,
            password: "Jade!River7Cloud".into(),
        }
        .save(&crate::vault::key_handle().unwrap())
        .unwrap();

        let mut app = crate::app::management_samples::fixture();
        let ctx = egui::Context::default();
        let req = ExportRequest {
            native_ext: "txt",
            after: AfterExportAction::OpenExternal,
            seal_offer: SealOffer::Choose {
                default: SealMode::NativeFile,
                allow_native: true,
                allow_archive7z: true,
            },
            default_dir: Some(dir.path().to_path_buf()),
            prefer_default_dir: true,
            ..ExportRequest::new("加密导出", "导出并外部打开", Sensitivity::Classified, "doc")
        }
        .with_memory_job(|_, _| Ok(vec![("doc.txt".to_owned(), b"encrypted export".to_vec())]));
        assert!(app.open_export_session(&ctx, req));
        assert_eq!(
            app.export_session.as_ref().unwrap().mode,
            SealMode::NativeFile
        );

        // Configure → 密码门禁通过 → 因 EXTERNAL_OPEN 进入 Risk（即便当前是加密档）。
        app.start_session_from_configure(&ctx);
        assert_eq!(app.export_session.as_ref().unwrap().step, Step::Risk);
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            assert!(harness.query_by_label("确认外部打开风险").is_some());
            assert!(harness.query_by_label("确认明文导出风险").is_none());
        }

        // 确认后：标记 external_open_confirmed / risk_confirmed，但绝不签发明文许可；
        // 默认目录路径直接启动后台任务，不弹系统文件框、不回 Risk 页。
        app.confirm_session_risk(&ctx);
        {
            let session = app.export_session.as_ref().unwrap();
            assert!(session.risk_confirmed);
            assert!(session.external_open_confirmed);
            assert!(session.permit.is_none(), "加密外部打开不得签发明文许可");
            assert_eq!(session.step, Step::Running);
        }
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(3);
        }
        assert_ne!(
            app.export_session.as_ref().map(|s| s.step),
            Some(Step::Risk),
            "确认一次后不应再回到 Risk 页"
        );
        assert!(
            app.export_quick_risk.is_none(),
            "不应再弹出二次外部打开确认"
        );
        // NativeFile 下 .txt 封装为 7z 密码包落盘（含文件名加密），等待后台批次完成。
        let sealed_file = dir.path().join("doc.7z");
        for _ in 0..150 {
            if sealed_file.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            sealed_file.exists(),
            "确认后应完成加密写出，找到 {}",
            sealed_file.display()
        );
        crate::vault::clear_key_handle();
    }

    #[test]
    fn passwordless_workspace_archive7z_custom_password_works_without_vault_file() {
        let (dir, _reset) = plain_workspace();
        assert!(crate::vault::key_handle().is_none());
        assert!(
            crate::vault::Vault::load().is_err(),
            "前置条件：本用例模拟从未建过 vault.dat 的 Probe::Absent 无锁工作区"
        );
        let out_dir = dir.path().join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let req = ExportRequest {
            native_ext: "txt",
            archive_stem: "pkg".into(),
            expected_single: true,
            seal_offer: SealOffer::ArchiveOnly,
            default_dir: Some(out_dir.clone()),
            prefer_default_dir: true,
            ..ExportRequest::new(
                "导出稿件包",
                "测试无锁工作区密码 7z 自定义密码导出",
                Sensitivity::Classified,
                "pkg",
            )
        }
        .with_memory_job(|_, _| Ok(vec![("note.txt".to_owned(), b"secret-body".to_vec())]));
        let mut app = crate::app::management_samples::fixture();
        let ctx = egui::Context::default();
        assert!(app.open_export_session(&ctx, req));
        {
            let session = app.export_session.as_mut().unwrap();
            assert_eq!(session.mode, SealMode::Archive7z);
            assert!(
                !session.use_saved_password,
                "无锁工作区默认必须走自定义本次密码，而不是坏掉的已保存导出密码"
            );
            session.pw.password = "Jade!River7Cloud".to_owned().into();
            session.pw.confirm = "Jade!River7Cloud".to_owned().into();
            session.scan_rx = None;
            session.medium_scan = Some(MediaScan::default());
        }
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("下一步：加密导出").click();
            harness.run_steps(1);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut finished = false;
        while std::time::Instant::now() < deadline {
            if app.export_session.is_some() {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(raw, |ui| app.export_session_window(ui.ctx()));
                output.textures_delta.clear();
            }
            while let Ok(message) = app.receiver.try_recv() {
                if let WorkerResult::ExportFlowFinished { session_id, result } = message {
                    app.handle_export_flow_finished(session_id, result);
                    finished = true;
                }
            }
            if finished && app.export_session.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(finished, "无锁自定义密码 7z 导出应完成：{}", app.status);
        let sealed = out_dir.join("pkg.7z");
        assert!(sealed.exists(), "应生成密码 7z 包：{}", app.status);
        let map = crate::import::read_7z_entries(
            &std::fs::read(&sealed).unwrap(),
            "Jade!River7Cloud",
            &Default::default(),
        )
        .unwrap();
        assert_eq!(map.get("note.txt").unwrap(), b"secret-body");
        assert!(
            crate::vault::Vault::load().is_err(),
            "自定义密码导出不应顺手创建锁文件 vault.dat"
        );
    }

    #[test]
    fn passwordless_workspace_native_default_falls_back_to_plaintext() {
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        let req = ExportRequest {
            seal_offer: SealOffer::Choose {
                default: SealMode::NativeFile,
                allow_native: true,
                allow_archive7z: true,
            },
            ..ExportRequest::new(
                "定稿导出",
                "测试无锁涉密默认",
                Sensitivity::Classified,
                "note",
            )
        }
        .with_memory_job(|_, _| Ok(vec![("note.txt".into(), b"ok".to_vec())]));
        assert!(app.open_export_session(&egui::Context::default(), req));
        assert_eq!(
            app.export_session.as_ref().unwrap().mode,
            SealMode::Plaintext
        );
    }

    #[test]
    fn wizard_cancel_invokes_on_cancel_callback() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_dir, _reset) = plain_workspace();
        let mut app = crate::app::management_samples::fixture();
        let called = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&called);
        let mut req = ExportRequest::new(
            "可取消导出",
            "测试取消回调",
            Sensitivity::AuxiliarySensitive,
            "x",
        )
        .with_memory_job(|_, _| Ok(Vec::new()));
        req.on_cancel = Some(Box::new(move |_app| flag.store(true, Ordering::SeqCst)));
        assert!(app.open_export_session(&egui::Context::default(), req));
        app.export_session.as_mut().unwrap().scan_rx = None;
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.export_session_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("取消").click();
            harness.run_steps(1);
        }
        assert!(called.load(Ordering::SeqCst), "取消向导必须触发 on_cancel");
        assert!(app.export_session.is_none());
    }

    #[test]
    #[ignore = "渲染统一导出向导与明文确认样张到 tmp/，供人工目视检查"]
    fn unified_export_dialog_snapshots() {
        use crate::export::protection::ExportPolicy;
        let (_dir, _reset) = plain_workspace();
        crate::vault::set_key_handle([71; 32], true);
        ExportPolicy {
            enabled: true,
            password: "Jade!River7Cloud".into(),
        }
        .save(&crate::vault::key_handle().unwrap())
        .unwrap();

        for state in ["configure", "risk"] {
            let mut app = crate::app::management_samples::fixture();
            let size = egui::vec2(760.0, 640.0);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let ctx = egui::Context::default();
            crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
            crate::theme::configure_icons(&ctx);
            crate::theme::configure_style(&ctx);
            ctx.set_pixels_per_point(1.0);

            let req = ExportRequest {
                pdf_options: Some(manuscript_io::PdfExportOptions {
                    stamped: true,
                    compiled: true,
                }),
                destination_offer: DestinationOffer::LocalAndMedium,
                default_dir: Some(PathBuf::from("/home/user/公文输出")),
                prefer_default_dir: true,
                native_ext: "pdf",
                expected_single: false,
                ..ExportRequest::new(
                    "导出稿件 PDF",
                    "导出 3 篇稿件的 PDF（可选盖章件 / 非盖章件）",
                    Sensitivity::Unclassified { internal: false },
                    "稿件PDF导出",
                )
            }
            .with_memory_job(|_, _| Ok(Vec::new()));
            assert!(app.open_export_session(&ctx, req));
            if state == "risk"
                && let Some(session) = app.export_session.as_mut()
            {
                session.step = Step::Risk;
            }
            if let Some(session) = app.export_session.as_mut() {
                session.scan_rx = None;
                session.medium_scan = Some(MediaScan::default());
            }

            let mut canvas = crate::ui_snapshot::Canvas::default();
            for _ in 0..30 {
                let mut output = ctx.run_ui(raw.clone(), |ui| {
                    ui.heading("稿件管理");
                    app.export_session_window(ui.ctx());
                });
                canvas.absorb(&mut output.textures_delta);
            }
            let mut output = ctx.run_ui(raw.clone(), |ui| {
                ui.heading("稿件管理");
                app.export_session_window(ui.ctx());
            });
            canvas.absorb(&mut output.textures_delta);
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tmp")
                .join(format!("unified-export-{state}.png"));
            canvas.render(&ctx, output, size, crate::theme::canvas(), &path);
        }
    }
}
