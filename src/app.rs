//! 应用外壳：`GongwenApp` 主状态、启动、事件循环与各功能页的调度。
//!
//! 各功能页的实现已拆分到 `app/` 子模块（词库、稿件库、版本管理、AI 提示词、
//! 窗口外壳、设置、会话、后台任务、标签管理、通用部件），这里保留结构体、
//! `new`、`eframe::App` 实现与跨模块共享的常量/辅助项。

use crate::draft_page::{DocKey, DraftSession, ExportLinks};
#[cfg(feature = "ai-workbench")]
use crate::knowledge;
#[cfg(feature = "ai-workbench")]
use crate::knowledge::KnowledgeStore;
use crate::lexicon;
use crate::lexicon::LexiconStore;
use crate::manuscript;
use crate::manuscript::{ManuscriptFilter, ManuscriptRecord, ManuscriptRow, ManuscriptStore};
use crate::models::{AppConfig, DraftInput, TemplateKind, ThemeName, VocabularySetupStatus};
use crate::pdf_viewer::{PdfKey, PdfSession};
#[cfg(feature = "ai-workbench")]
use crate::qa;
#[cfg(feature = "ai-workbench")]
use crate::rag;
use crate::storage;
use crate::system_fonts;
use crate::theme;
use crate::units;
use crate::validator;
use crate::vocabulary_xlsx;
use eframe::egui;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, Sender};

#[cfg(feature = "ai-workbench")]
mod agent_settings;
#[cfg(feature = "ai-workbench")]
mod ai_manage;
#[cfg(feature = "ai-workbench")]
pub(crate) mod ai_proposal;
#[cfg(feature = "ai-workbench")]
mod api_settings;
mod chrome;
pub(crate) mod clipboard;
mod compilation;
mod data_safety;
mod draft_pdf;
mod environment_settings;
mod export_devices;
pub(crate) mod export_flow;
mod export_password;
pub(crate) mod file_dialog;
pub(crate) mod gate;
mod ime_page;
pub(crate) mod import_flow;
mod issue_ledger;
mod jobs;
#[cfg(feature = "ai-workbench")]
mod knowledge_local;
mod lexicon_jobs;
mod manuscript_ui;
pub(crate) mod media_export;
#[cfg(feature = "ai-workbench")]
mod model_health;
#[cfg(feature = "ai-workbench")]
mod pi_jobs;
#[cfg(feature = "ai-workbench")]
mod pi_skill_manager;
mod print_trace_settings;
mod printing;
mod proofread_ui;
#[cfg(feature = "ai-workbench")]
mod provider_settings;
mod quick_find;
mod send_package_ui;
mod session;
mod settings;
#[cfg(feature = "ai-workbench")]
mod style_settings;
mod tabs;
#[cfg(feature = "ai-workbench")]
mod task_assistant;
mod task_center;
mod vault_settings;
mod versioning;
mod vocabulary;
pub(crate) mod widgets;
#[cfg(feature = "ai-workbench")]
mod wiki;
#[cfg(feature = "task-assistant")]
mod work_plan;
#[cfg(feature = "ai-workbench")]
mod writing;

#[cfg(feature = "ai-workbench")]
pub(crate) use ai_manage::AiSection;
#[cfg(feature = "ai-workbench")]
pub(crate) use jobs::KnowledgeMode;
pub(crate) use jobs::{DocJob, WorkerResult};
pub(crate) use lexicon_jobs::LexiconJob;
pub(crate) use manuscript_ui::{
    ArchivePending, BatchDeleteConfirm, ImportPreview, PendingMergeDialog, ZipPasswordDialog,
};
pub(crate) use proofread_ui::ProofreadPageState;
#[cfg(feature = "ai-workbench")]
pub(crate) use provider_settings::ProviderProbe;
pub(crate) use send_package_ui::{SendPackageEvent, SendPackageExportJob, SendPackagePanel};
pub(crate) use session::{DraftAction, ExitPrompt};
pub(crate) use settings::SettingsSection;
pub(crate) use tabs::{NavPage, TabRef};
pub(crate) use versioning::{
    VersionCommitDraft, VersionDiffState, VersionScope, VersionSwitchPrompt, VersionTarget,
};
pub(crate) use widgets::*;

#[derive(Debug, Clone)]
pub(crate) struct VocabularyMoveDraft {
    pub(crate) id: u64,
    /// 单位条目表示新上级编码；人员条目表示新所属单位编码。
    pub(crate) destination: String,
    pub(crate) position: units::SiblingPosition,
}

pub(crate) fn accent() -> egui::Color32 {
    theme::accent()
}
pub(crate) fn warn() -> egui::Color32 {
    theme::warn()
}
/// 四个汉字约 58 px，另留 18 px 呼吸空间；超长标签显式换行而不扩大此列。
pub(crate) const LABEL_WIDTH: f32 = 76.0;
/// 手填态下“切回词库选择”的窄图标按钮宽度。手填是逃生舱，不再占常驻列，
/// 只有真的切到手填时才借走这一个图标的位置。
pub(crate) const MANUAL_BACK_WIDTH: f32 = 32.0;
/// 左侧表单的输入框、下拉框和切换按钮使用同一最小高度。
pub(crate) const FORM_CONTROL_HEIGHT: f32 = 30.0;
/// 最窄状态下输入控件仍需容纳约 10 个汉字及下拉箭头。原先这里是 150，
/// 省下的 72px 常驻切换列直接补给字段本身。
pub(crate) const FORM_FIELD_MIN_WIDTH: f32 = 190.0;
/// 标签列、字段之间的网格/控件间距预留。
pub(crate) const FORM_LAYOUT_GUTTER: f32 = 24.0;
/// 76 标签 + 190 字段 + 24 间距 = 290 px。
pub(crate) const FORM_CONTENT_MIN_WIDTH: f32 =
    LABEL_WIDTH + FORM_FIELD_MIN_WIDTH + FORM_LAYOUT_GUTTER;
/// 内容 290 + 面板左右内边距 24 + 非浮动滚动条及留白 18 = 332 px。
pub(crate) const FORM_PANEL_MIN_WIDTH: f32 = FORM_CONTENT_MIN_WIDTH + 42.0;
pub(crate) const FORM_PANEL_DEFAULT_WIDTH: f32 = 420.0;
/// 文稿标签的宽度区间：最窄仍能显示约 5 个汉字加关闭按钮。
const DOC_TAB_MIN_WIDTH: f32 = 132.0;
const DOC_TAB_MAX_WIDTH: f32 = 250.0;
/// 标签标题超过这个字数就中部省略。
const DOC_TAB_TITLE_CHARS: usize = 14;
/// 标签里除标题以外的固定占位：内边距 + 状态标记 + 关闭键热区与它前面的留白。
const DOC_TAB_CHROME_WIDTH: f32 = 78.0;
/// 标签条统一动效时长（秒）。悬停/按下用短档，选中过渡用中档。
const TAB_HOVER_ANIM: f32 = theme::anim::FAST;
const TAB_PRESS_ANIM: f32 = theme::anim::FAST;
const TAB_SELECT_ANIM: f32 = theme::anim::MEDIUM;
/// 切换标签后内容区整体淡入的时长：这是「场景切换」的主要视觉信号。
const CONTENT_FADE_ANIM: f32 = theme::anim::MEDIUM;
/// 内容区切换时从右往左轻滑的位移（px），与淡入同步收尾。
const CONTENT_SLIDE_PX: f32 = 10.0;
pub(crate) const FORM_PANEL_MAX_WIDTH: f32 = 620.0;
/// 表单内容的宽度区间。可调整面板必须拿到确定的宽度：控件一旦请求
/// `f32::INFINITY`，面板会被内容顶到远超 `size_range` 的宽度。
pub(crate) const CONTENT_WIDTH: std::ops::RangeInclusive<f32> = FORM_CONTENT_MIN_WIDTH..=700.0;

pub struct GongwenApp {
    config: AppConfig,
    /// 当前实际生效的界面主题。跟随系统时由系统明暗决定，可能和
    /// `config.theme` 里记住的手动主题不同；设置页的「当前」标记与菜单勾选
    /// 都认这一项，切换系统明暗时会跟着改。
    applied_theme: ThemeName,
    /// 界面上套用过的那一版 Omarchy 配色（`theme::omarchy::generation`）；
    /// 后台轮询读到新主题后版本号变了，下一帧重套样式。
    omarchy_generation: u64,
    /// 应用内词表输入法：引擎在本进程里，接管键盘时系统输入法被关掉。
    ime: crate::ime::Ime,
    /// 模态对话框的帧首守卫：收走模态下面的焦点，并据此停用应用级快捷键。
    modal_guard: crate::modal::ModalGuard,
    /// macOS 原生透明标题栏的实测控件尺寸；无值时使用跨平台自绘标题栏。
    macos_titlebar_metrics: Option<crate::macos_window::NativeTitlebarMetrics>,
    /// 已打开的稿件，每篇一个起草页标签。空表示当前只在导航页里。
    docs: Vec<DraftSession>,
    /// 应用内打开的 PDF，只在本次运行中保留，不写入会话恢复表。
    pdfs: Vec<PdfSession>,
    draft_pdfs: draft_pdf::DraftPdfPreviews,
    /// `docs` 中当前显示的那一篇；`view` 不是 `View::Doc` 时无意义。
    active_doc: usize,
    /// 下一篇打开的稿件用的 key，只增不减。
    next_doc_key: DocKey,
    next_pdf_key: PdfKey,
    /// 起草页回传给外壳执行的动作，帧末统一处理。
    draft_actions: Vec<DraftAction>,
    /// 导出目录里最近的 tex/pdf/docx 索引，工具栏三枚成品入口共用一份。
    export_links: ExportLinks,
    /// 各提供商的探测状态（本进程内）：连接结果与提示语。模型清单缓存在配置里。
    #[cfg(feature = "ai-workbench")]
    pub(crate) provider_status: std::collections::HashMap<String, ProviderProbe>,
    #[cfg(feature = "ai-workbench")]
    model_health: model_health::ModelHealth,
    /// 提供商卡片哪些处于展开编辑态。
    #[cfg(feature = "ai-workbench")]
    pub(crate) provider_edit: std::collections::HashSet<String>,
    /// Pi 合成能力校准后台结果；每个任务独立隔离，不挂到稿件轮次。
    #[cfg(feature = "ai-workbench")]
    pi_calibration_rx: Option<
        std::sync::mpsc::Receiver<
            Result<
                (
                    crate::pi_agent::capability::CapabilityProfile,
                    crate::pi_agent::capability::CalibrationEvidence,
                ),
                String,
            >,
        >,
    >,
    #[cfg(feature = "ai-workbench")]
    pi_calibration_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    #[cfg(feature = "ai-workbench")]
    pi_calibration_note: String,
    #[cfg(feature = "ai-workbench")]
    pi_calibration_view_key: String,
    /// Pi 工作区占用（字节数、轮次数）；`None` 表示还没读到。
    #[cfg(feature = "ai-workbench")]
    pi_workspace_usage: Option<(u64, usize)>,
    /// 正在统计或清理 Pi 工作区。
    #[cfg(feature = "ai-workbench")]
    pi_workspace_busy: bool,
    /// 读取 Pi 工作区占用失败的原因；有值时不再每帧重试。
    #[cfg(feature = "ai-workbench")]
    pi_workspace_error: Option<String>,
    /// 各模型选择器弹层的筛选词（键是选择器的 salt）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) model_filter: BTreeMap<String, String>,
    /// 各模型选择器是否展开了「其他类型的模型」（键是选择器的 salt）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) model_picker_show_all: std::collections::HashSet<String>,
    /// 检查器埋点，只留在本机。单独存文件，不进 config.json。
    metrics: crate::metrics::Metrics,
    /// 打印对话框；None 表示未打开。
    print_dialog: Option<crate::print::PrintDialog>,
    /// 下一个打印对话框的编号，只增不减；后台查打印机的结果凭它认领。
    next_print_dialog: u64,
    /// 还没问完结果的系统文件对话框；后台线程开窗，主线程每帧问一次。
    pending_file_dialogs: Vec<file_dialog::PendingFileDialog>,
    pub(crate) export_session: Option<export_flow::ExportSession>,
    pub(crate) export_quick_risk: Option<export_flow::QuickRiskConfirm>,
    /// 快速风险确认弹窗的 FIFO 等待队列：避免后到的确认覆盖正在显示的弹窗。
    pub(crate) export_quick_risk_queue: std::collections::VecDeque<export_flow::QuickRiskConfirm>,
    pub(crate) inbound_password: Option<export_flow::InboundPasswordPrompt>,
    pub(crate) import_sessions: Vec<import_flow::ImportSession>,
    /// 在 `poll_import_sessions` 暂存泵动会话期间同步触发的密码取消请求，泵完归位后统一执行。
    pub(crate) deferred_import_password_cancels: Vec<u64>,
    pub(crate) task_center: task_center::TaskCenter,
    /// 并发导入任务同时请求密码时的排队队列：避免后到的请求直接覆盖前一个回调。
    pub(crate) inbound_password_queue:
        std::collections::VecDeque<export_flow::InboundPasswordPrompt>,
    /// `.gwx` / 备份导入密码框的 FIFO 等待队列（元素带全局序号，与导入密码、QuickRisk 跨队列按序补位）。
    pub(crate) manuscript_zip_password_queue: std::collections::VecDeque<(u64, ZipPasswordDialog)>,
    /// 密码/风险确认排队单调序号，只增不减，用于跨队列 FIFO。
    prompt_seq: u64,
    clipboard: clipboard::Clipboard,
    /// 送批材料面板；None 表示未打开。
    send_package: Option<SendPackagePanel>,
    /// 正在后台进行的送批材料合并导出；同一时间只跑一个。
    send_package_export: Option<SendPackageExportJob>,
    vocabulary_import_conflicts: Option<Vec<vocabulary_xlsx::Conflict>>,
    vocabulary_export_busy: bool,
    /// 词库有尚未写入本机配置的编辑。
    vocabulary_dirty: bool,
    /// 首次建库引导里的顶级单位名称草稿。
    vocabulary_setup_name: String,
    /// “精确移动”对话框草稿。
    vocabulary_move: Option<VocabularyMoveDraft>,
    /// 仅恢复最近一次同级排序，不覆盖词条内容。
    vocabulary_sort_undo: Option<vocabulary::SortUndo>,
    /// "关于公文助手"弹窗显隐。
    about_window_open: bool,
    /// 关于窗里「检查更新」的当前状态；只留在本次运行。非 AI 版没有这个入口。
    #[cfg(feature = "ai-workbench")]
    update_check: crate::update_check::UpdateCheckState,
    quick_find: Option<quick_find::QuickFind>,
    issue_ledger: issue_ledger::IssueLedgerState,
    vocabulary_filter: String,
    /// 词库树上当前选中的词条 id，右侧编辑区显示它的详情。
    vocabulary_selected: Option<u64>,
    /// 已折叠的单位 id；默认全部展开。
    vocabulary_collapsed: BTreeSet<u64>,
    /// 等待二次确认的删除目标。
    vocabulary_delete_confirm: Option<u64>,
    /// 清空整库需要单独二次确认。
    vocabulary_clear_confirm: bool,
    proofread_page: ProofreadPageState,
    /// 稿件库（SQLite）。初始化失败时为 None，稿件管理页显示错误但不影响其他功能。
    manuscript_store: Option<ManuscriptStore>,
    /// 个人任务助手复用 manuscripts.db 的独立连接。
    #[cfg(feature = "task-assistant")]
    task_store: Option<crate::task_assistant::Store>,
    #[cfg(feature = "task-assistant")]
    task_error: Option<String>,
    #[cfg(feature = "task-assistant")]
    task_ui: crate::task_ui::State,
    /// 工作计划（路线图与周工作台账）同样复用 manuscripts.db 的独立连接。
    #[cfg(feature = "task-assistant")]
    work_plan_store: Option<crate::work_plan::Store>,
    #[cfg(feature = "task-assistant")]
    work_plan_ui: crate::work_plan_ui::State,
    /// 稿件管理页顶部分类：稿件 / 路线图 / 周工作计划。
    #[cfg(feature = "task-assistant")]
    manuscript_section: work_plan::ManuscriptSection,
    #[cfg(feature = "ai-workbench")]
    task_extraction_rx:
        Option<std::sync::mpsc::Receiver<anyhow::Result<task_assistant::Extraction>>>,
    #[cfg(feature = "ai-workbench")]
    task_fill_rx: Option<std::sync::mpsc::Receiver<task_assistant::TaskFillOutput>>,
    /// 材料整理 / 表单填写的进度与停止信号（后台 Pi 作业）。
    #[cfg(feature = "ai-workbench")]
    task_extraction_job: Option<task_assistant::TaskJobUi>,
    #[cfg(feature = "ai-workbench")]
    task_fill_job: Option<task_assistant::TaskJobUi>,
    #[cfg(feature = "ai-workbench")]
    task_auto_queue: VecDeque<(String, String, String)>,
    manuscript_error: Option<String>,
    manuscript_filter: ManuscriptFilter,
    /// 上次已执行的过滤条件，用于判断过滤是否变化而需要重查。
    manuscript_applied: Option<ManuscriptFilter>,
    /// 任何增删改后置 true，强制下次重查列表。
    manuscript_dirty: bool,
    manuscript_rows: Vec<ManuscriptRow>,
    /// 稿件列表当前勾选项；筛选刷新时只保留仍在列表中的记录。
    manuscript_selected: BTreeSet<i64>,
    /// 各状态稿件数 [新建, 草稿, 发布, 归档]；新建恒为 0（已取消，见 manuscript.rs）。
    manuscript_count: [i64; 4],
    manuscript_publish_confirm: Option<(i64, String)>,
    manuscript_delete_confirm: Option<manuscript_ui::SingleDeleteConfirm>,
    manuscript_row_click: Option<(i64, f64)>,
    manuscript_active_row: Option<i64>,
    /// 批量删除确认：点按钮那一刻冻结的删除范围，确认期间改勾选不影响它。
    manuscript_batch_delete: Option<BatchDeleteConfirm>,
    /// 「导出 PDF」批量导出是否正在后台执行（防重复触发）。
    manuscript_pdf_export_busy: bool,
    manuscript_package_export_busy: bool,
    /// 「导出 PDF」选项弹窗；None 表示未打开。
    manuscript_disposal: Option<manuscript_ui::DisposalDialog>,
    /// ZIP 导入/导出密码弹窗；所有 ZIP 操作必须先经过这里。
    manuscript_zip_password: Option<ZipPasswordDialog>,
    /// 用户明确勾选“记住密码”后加载到内存的密码；不写入 AppConfig。
    remembered_zip_password: Option<String>,
    manuscript_archive_pending: Option<ArchivePending>,
    /// 归档已点确认、附件在后台读取时的暂存；读取失败要恢复确认框。
    manuscript_archive_job: Option<ArchivePending>,
    /// 正在后台读取 PDF 附件（添加或归档），防重复触发。
    manuscript_attachment_busy: bool,
    manuscript_detail: Option<ManuscriptRecord>,
    manuscript_detail_delete_pdf: Option<i64>,
    manuscript_import_preview: Option<ImportPreview>,
    /// 确认导入已转到后台执行；期间挡住重复点击与其他写操作。
    manuscript_import_busy: bool,
    /// 详情面板缓存的待处理同步分支；以前每帧都要查一次库。
    manuscript_pending_heads: Vec<String>,
    /// 搜索框/日期框最后一次改动时间，用于防抖，避免每敲一个字就全表重查。
    manuscript_filter_edited_at: Option<std::time::Instant>,
    /// 等着导入的稿件包（暂存目录里的副本）：按钮、启动参数、拖放进来的都排在这里，
    /// 前一个的口令框 / 导入预览关掉后再弹下一个。
    pending_imports: VecDeque<PathBuf>,
    /// 尚未暂存的包串行复制，避免多个大文件同时读写，也保持接收顺序。
    pending_package_staging: VecDeque<PathBuf>,
    package_staging_busy: bool,
    /// 拖进窗口或从菜单选中的文档：按「从文件新建文档」在后台逐个转换，
    /// 每个打开为新的稿件标签。
    pending_document_imports: VecDeque<PathBuf>,
    pub(crate) document_import_book: manuscript_ui::DocumentImportBook,
    document_import_busy: bool,
    import_preparation: Option<manuscript_ui::ImportPreparation>,
    /// 弹口令框前先自动尝试已保存导出密码的后台探测。
    import_auto_probe: Option<manuscript_ui::ImportAutoProbe>,
    /// 正在口令框或导入预览里处理的那个副本，处理完删掉。
    active_import: Option<PathBuf>,
    /// 主实例的锁，随 App 活到进程结束；`--new-window` 或锁不可用时为 None。
    _instance: Option<crate::single_instance::Instance>,
    /// 后起进程转交过来的请求：一组要导入的稿件包路径，空表示只唤到前台。
    forwarded_requests: Option<Receiver<Vec<PathBuf>>>,
    pending_merge: Option<PendingMergeDialog>,
    /// 提交版本对话框（稿件版或配置版）。
    version_commit: Option<VersionCommitDraft>,
    /// 版本对照窗。
    version_diff: Option<VersionDiffState>,
    /// 起草页版本切换的三选确认框。
    version_switch: Option<VersionSwitchPrompt>,
    /// "提交后再切换"：提交版本对话框成功后要跳到的目标。
    switch_after_commit: Option<VersionTarget>,
    /// 等待二次确认的"回退到该版本"。
    revert_confirm: Option<(i64, i64)>,
    /// 详情页当前稿件的版本历史，随 `refresh_detail` 一起载入。
    manuscript_versions: Vec<manuscript::VersionRow>,
    /// 详情页当前稿件的送批材料标题（呈批件才有）与引用它的呈批件，随 `refresh_detail` 载入。
    manuscript_package_titles: Vec<String>,
    manuscript_referrers: Vec<manuscript::send_package::SendPackageReferrer>,
    /// 配置版本历史窗是否打开。
    config_versions_open: bool,
    /// 等待二次确认“应用”的配置版本号。
    config_apply_confirm: Option<i64>,
    /// 标签栏的内容与顺序。稿件标签按 key 指向 `docs`。
    tabs: Vec<TabRef>,
    active_tab: usize,
    /// 关闭标签的二次确认：按 key 指向有未保存改动的那篇稿件。
    close_confirm: Option<DocKey>,
    /// 关闭确认是不是因为「还有任务在跑」：文案据此追加一句「关闭会停止任务」。
    close_confirm_running: bool,
    /// 退出前的汇总确认；None 表示没在退出流程里。
    exit_prompt: Option<ExitPrompt>,
    /// 汇总框已放行，下一帧真正关窗。
    exit_confirmed: bool,
    /// 上次定时自动保存的时刻。
    last_autosave: std::time::Instant,
    /// 上次派发后台自动保存的时刻（切标签触发的自动保存做最小间隔限流）。
    last_autosave_dispatch: std::time::Instant,
    /// 是否有后台自动保存 worker 正在写库（同一时刻最多一个）。
    autosave_in_flight: bool,
    /// 切标签等触发的待派发自动保存标记：下一帧 `autosave_tick` 派给后台 worker。
    autosave_requested: bool,
    status: String,
    /// 本次启动时损坏的配置文件被挪到了哪里；有值时首帧弹一次说明。
    config_recovered_from: Option<PathBuf>,
    /// 上次异常退出留下的崩溃日志；有值时首帧弹一次说明。
    crash_report_pending: Option<PathBuf>,
    /// 备份导出 / 校验 / 恢复是否在后台跑。
    backup_busy: bool,
    /// 正在恢复：独占模态窗，恢复期间不接受其他操作。
    backup_restore_running: bool,
    backup_restore_password: Option<zeroize::Zeroizing<String>>,
    /// 待二次确认的恢复：已校验的 ZIP 与条目概要。
    backup_restore_prompt: Option<(PathBuf, crate::data_backup::BackupInfo)>,
    /// 恢复完成后的报告（留底目录、解出文件数）。
    backup_restore_result: Option<crate::data_backup::RestoreReport>,
    /// 恢复失败的原因；有值时弹窗告知，而不是只写状态栏。
    backup_restore_error: Option<String>,
    /// 设置页「清空数据」的独占确认框。
    content_clear_confirm: bool,
    /// 全局任务（当前只有模型探测）。稿件自己的生成/导出记在各自的会话上。
    #[cfg(feature = "ai-workbench")]
    busy: bool,
    sender: Sender<WorkerResult>,
    receiver: Receiver<WorkerResult>,
    /// 知识库存储（与稿件库同一文件，独立连接）。打开失败不阻塞启动。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_store: Option<KnowledgeStore>,
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_error: Option<String>,
    /// 维基知识库存储（与稿件库同一文件，独立连接）。打开失败不阻塞启动。
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_store: Option<crate::wiki::WikiStore>,
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_error: Option<String>,
    /// 知识库页的界面状态：框架树缓存、当前阅读页、backlinks 栏开合。
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki: crate::wiki_ui::WikiUiState,
    /// 维基框架归纳作业：接收端与停止句柄（进度与提案在 wiki 界面状态里）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_frame_rx: Option<std::sync::mpsc::Receiver<crate::app::wiki::WikiFrameOutput>>,
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_frame_job: Option<crate::app::task_assistant::TaskJobUi>,
    /// 维基页面整编作业：接收端与停止句柄（提案进审核台）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_write_rx: Option<std::sync::mpsc::Receiver<crate::app::wiki::WikiWriteOutput>>,
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_write_job: Option<crate::app::task_assistant::TaskJobUi>,
    /// 资料文档的维基状态：doc_id → 引用它的页面数（当前版本），列表「维基」列用。
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_doc_status: std::collections::HashMap<i64, i64>,
    /// 新资料关联提示：会话基线（首次刷新建立，不把存量当新资料）、已提示集合、
    /// 当前待显示的一条提示（新资料 → 可能关联的维基页）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_seen_doc_ids: Option<std::collections::HashSet<i64>>,
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_new_doc_tip: Option<crate::app::wiki::WikiDocTip>,
    /// 「圈选未整编资料反向整编」对话框状态（None = 关）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) wiki_circle: Option<crate::app::wiki::WikiCircleState>,
    /// 知识库文档列表，按文种过滤。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_docs: Vec<knowledge::KnowledgeDocRow>,
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_chunk_count: i64,
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_retrieval_elapsed: Option<std::time::Duration>,
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_filter_kind: Option<TemplateKind>,
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_dirty: bool,
    /// 待确认删除的知识库文档（单篇或批量）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_delete_confirm: Option<Vec<i64>>,
    /// 知识库页的子页签、文档列表筛选 / 排序 / 勾选、改标题框。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_list: crate::knowledge_ui::KnowledgeListState,
    /// 导入 / 索引进度：(done, total, current_title)。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_index_progress: Option<(usize, usize, String)>,
    /// 进度条前的动作名：「正在导入」或「正在建立索引」。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_progress_verb: &'static str,
    /// 上次导入或索引的结果摘要。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_index_result: Option<String>,
    /// 已导入、尚未建立索引的文档数（不受文种筛选影响）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_unindexed: usize,
    /// 检索测试框。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_test_query: String,
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_test_results: Vec<rag::RetrievedChunk>,
    /// 本地全文检索命中；与模型检索结果分开保存。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_local_results: Vec<knowledge::LocalSearchHit>,
    /// 旧库全文补建已由知识库页面启动，避免每帧重复排队。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_local_backfill_started: bool,
    /// 输入区模式：检索 / 问答。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_mode: KnowledgeMode,
    /// 问答历史：每轮一个问题 + 答案 + 引用片段 + 降级告警。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_qa_history: Vec<qa::QaTurn>,
    /// 正在生成的问答问题（等待答案期间显示在对话区）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_qa_pending: Option<String>,
    /// 上次检索的降级告警（embedding / rerank 不可用等），显示在检索区。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_search_warnings: Vec<String>,
    /// 已入库的稿件 id，稿件管理列表据此打「已入库」标记。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_indexed_manuscripts: std::collections::HashSet<i64>,
    /// 库内出现过的 embedding 模型名，与当前配置不符时提示重建索引。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_embed_models: Vec<String>,
    /// 知识库后台任务在跑（索引/检索测试）。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_busy: bool,
    /// 公文词表（与稿件库同一文件，独立连接）。打开失败不阻塞启动。
    pub(crate) lexicon_store: Option<LexiconStore>,
    pub(crate) lexicon_error: Option<String>,
    pub(crate) lexicon_stats: lexicon::LexiconStats,
    /// 当前过滤条件下的词条；列表页直接渲染它。
    pub(crate) lexicon_terms: Vec<lexicon::LexiconTerm>,
    pub(crate) lexicon_filter: lexicon::TermFilter,
    pub(crate) lexicon_review: lexicon::ReviewView,
    /// 任何增删改后置 true，强制下次重查。
    pub(crate) lexicon_dirty: bool,
    pub(crate) lexicon_busy: bool,
    pub(crate) lexicon_scan_options: lexicon::scan::ScanOptions,
    /// 扫描进度：(done, total, 当前标题)。
    pub(crate) lexicon_scan_progress: Option<(usize, usize, String)>,
    pub(crate) lexicon_scan_result: Option<String>,
    pub(crate) lexicon_export: lexicon::export::ExportOptions,
    /// 导出预览的缓存：算一次要给每个词出码，不能每帧重算。
    /// 键是算这份预览时用的口径，口径一变就重算。
    pub(crate) lexicon_preview: Option<(lexicon::export::ExportOptions, LexiconPreview)>,
    /// 词表最后一次改动的时刻；还没同步给输入法时为 `Some`。
    pub(crate) ime_lexicon_changed_at: Option<std::time::Instant>,
    pub(crate) lexicon_export_result: Option<String>,
    /// 手工加词输入框。
    pub(crate) lexicon_new_term: String,
    /// 「清空词表」的二次确认。
    pub(crate) lexicon_clear_confirm: bool,
    /// 外部 md 导入对话框：待导入的文件路径与所选文种。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_import: Option<KnowledgeImportDraft>,
    /// rerank 端点验证是否正在进行。
    #[cfg(feature = "ai-workbench")]
    pub(crate) rerank_verify_busy: bool,
    /// rerank 端点验证结果：(是否通过, 说明)。
    #[cfg(feature = "ai-workbench")]
    pub(crate) rerank_verify_result: Option<(bool, String)>,
    /// 知识库文档预览弹窗：标题、文种、原文。
    #[cfg(feature = "ai-workbench")]
    pub(crate) knowledge_preview: Option<KnowledgePreviewState>,
    /// 扫描到的本机字体；空表示还没扫过，设置页会在需要时触发一次。
    pub(crate) system_fonts: Vec<system_fonts::SystemFont>,
    pub(crate) system_fonts_busy: bool,
    /// 是否已经扫过一次本机字体。扫描结果为空（比如没有任何字体目录）时也
    /// 只扫一次，避免设置页每次重进都重新扫盘。
    pub(crate) system_fonts_scanned: bool,
    /// 每个字体下拉框的筛选词，按 `FontRole::key()` 存。本机字体动辄几百个，
    /// 没有筛选框的下拉列表没法用。
    pub(crate) font_filter: BTreeMap<&'static str, String>,
    /// 上一帧的活动标签。标签变化时重置内容淡入动画，给场景切换一个明确的信号。
    last_content_tab: Option<TabRef>,
    /// 设置页左侧主菜单当前选中的分区。纯当次会话状态，不进配置。
    settings_section: SettingsSection,
    /// AI 管理页当前的分区。
    #[cfg(feature = "ai-workbench")]
    ai_section: AiSection,
    /// AI 管理页「智能体」分组（技能、数据接口）的状态。
    #[cfg(feature = "ai-workbench")]
    agent_settings: agent_settings::AgentSettings,
    /// AI 管理页「风格」分区的状态。
    #[cfg(feature = "ai-workbench")]
    styles_page: style_settings::StylesPage,
    /// 设置页「应用锁」分区的输入草稿与会话内提示。
    vault_page: vault_settings::VaultPageState,
    /// 环境策略编辑草稿，只有设置页显式提交后才进入配置。
    environment_draft: crate::models::EnvironmentPolicy,
    /// 外壳每帧提供的非敏感现场摘要，只用于设置页显示。
    environment_summary: String,
    environment_preview: String,
    save_environment_requested: bool,
    /// 设置页有未保存的改动：底部的「保存设置」条只在有改动时出现。
    settings_dirty: bool,
    /// AI 管理页有未保存的改动：底部的保存条同理。
    #[cfg(feature = "ai-workbench")]
    ai_dirty: bool,
    /// 设置页的“已保存”基线：进页面时克隆一次，之后每帧只比较、不再克隆。
    /// 配置写盘后保存代次会变，基线随之作废并在下一帧重取。
    settings_baseline: Option<(crate::models::AppConfig, crate::models::EnvironmentPolicy)>,
    settings_baseline_generation: u64,
    /// AI 管理页的配置基线，口径同设置页（不含环境策略草稿）。
    #[cfg(feature = "ai-workbench")]
    ai_baseline: Option<crate::models::AppConfig>,
    #[cfg(feature = "ai-workbench")]
    ai_baseline_generation: u64,
    /// 已送后台但尚未收到终态的打印任务数；紧急锁定必须等待其收尾。
    print_jobs_in_flight: usize,
    /// 应用锁启用状态：启动时按锁文件探测缓存一份，设置页改动后刷新。
    /// 未启用时不锁定、菜单里也没有「锁定」入口。
    vault_locked: bool,
    /// 最近一次有键盘 / 鼠标输入的时刻（egui 秒）。空闲超过
    /// `config.auto_lock_minutes` 就请求锁定；0 分钟 = 不自动锁定。
    last_activity_secs: f64,
    /// 本帧请求退回锁屏：外壳看到后置位就丢掉整个工作区（连接、内存数据）。
    lock_requested: bool,
    /// 备份恢复完成后：数据目录已整体替换，当前工作区与密钥句柄全部过期。
    /// 必须**不保存**直接丢弃工作区、强制重新解锁（保存会把旧密钥写进新目录）。
    force_relock: bool,
    /// 刚在设置页启用了密码保护：外壳要立刻丢弃工作区并把磁盘上的明文数据
    /// 迁成密文。不等下次解锁——否则这段窗口里磁盘上仍是明文。
    enable_encrypt_requested: bool,
}

/// 导出面板要显示的那几个数，连同各词源占比。整份码表正文不留在这里——
/// 预览只需要统计量，真正导出时再重新生成一次。
#[derive(Debug, Clone, Default)]
pub(crate) struct LexiconPreview {
    pub(crate) written: usize,
    pub(crate) truncated: usize,
    pub(crate) conflict_codes: usize,
    pub(crate) conflict_terms: usize,
    pub(crate) saved_keys: i64,
    pub(crate) failed: Vec<String>,
    pub(crate) origins: String,
}

/// 知识库文档预览弹窗的状态。
#[cfg(feature = "ai-workbench")]
pub(crate) struct KnowledgePreviewState {
    pub(crate) title: String,
    pub(crate) kind: TemplateKind,
    pub(crate) markdown: String,
    /// 预览缩放；None 表示按窗口宽度自适应。
    pub(crate) zoom: Option<f32>,
    pub(crate) fit_scale: f32,
}

/// 外部 markdown 导入对话框的草稿：选了哪些文件、归到哪个文种。
#[cfg(feature = "ai-workbench")]
pub(crate) struct KnowledgeImportDraft {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) kind: TemplateKind,
}

impl GongwenApp {
    /// `startup_imports`：命令行带进来的稿件包，首帧起依次弹出导入流程。
    /// `instance`：主实例的锁，App 持有它并盯着后起进程转交过来的请求。
    ///
    /// 只有闸门（`app::gate`）解锁成功后才调用：此时 `storage::current_slot()`
    /// 已是真实或诱饵槽位，这里打开的配置与数据库都按槽位取路径。
    pub fn new_unlocked(
        ctx: &egui::Context,
        startup_imports: Vec<PathBuf>,
        instance: Option<crate::single_instance::Instance>,
        forwarded_requests: Option<Receiver<Vec<PathBuf>>>,
        macos_titlebar_metrics: Option<crate::macos_window::NativeTitlebarMetrics>,
    ) -> Self {
        // 配置文件内容坏了就带着默认配置启动，并把留底路径交给首帧的提示窗；
        // 读取失败（权限、路径不是文件）仍按默认配置启动，但状态栏如实说明。
        let (mut config, config_recovered_from, config_load_error) = match storage::load() {
            Ok((config, recovered)) => (config, recovered, None),
            Err(error) => (
                AppConfig::default(),
                None,
                Some(format!("读取配置失败，本次以默认设置启动：{error:#}")),
            ),
        };
        let crash_report_pending = crate::crash_log::take_unseen_report();
        // 在 Omarchy 上先读一次当前主题：读到了，设置页才出现「跟随 Omarchy」。
        // 配置选的就是它却读不到（换了桌面、主题文件坏了），本次退回默认主题，
        // 配置不改，回到 Omarchy 自动恢复。
        let omarchy_error = theme::omarchy::refresh()
            .err()
            .filter(|_| config.theme == ThemeName::Omarchy);
        // 工作区首帧就按实际生效的配色绘制（跟随系统且系统已报告明暗时取预设），
        // 不能先套手动主题再等下一帧 sync_system_theme 纠正——那样解锁淡出遮罩
        // 首帧会与锁屏配色跳一下。
        let applied_theme = theme::resolve_theme(
            config.theme,
            config.theme_follows_system,
            ctx.system_theme(),
        );
        let startup_status = if let Some(path) = &config_recovered_from {
            format!("配置文件已损坏，原文件已备份到：{}", path.display())
        } else if let Some(path) = &crash_report_pending {
            format!("上次运行异常退出，崩溃日志：{}", path.display())
        } else if let Some(error) = &config_load_error {
            error.clone()
        } else if let Some(error) = &omarchy_error {
            format!("「跟随 Omarchy」本次未生效，先用默认主题：{error}")
        } else {
            "就绪。先在“AI 管理”中连接模型服务。".into()
        };
        // 预览字体要按配置装，所以先读配置再装字体。
        theme::set_current(applied_theme);
        theme::set_current_paper(config.paper);
        crate::mermaid::set_theme(config.diagram_theme);
        theme::configure_fonts(ctx, &config.fonts);
        theme::configure_icons(ctx);
        theme::configure_style(ctx);
        theme::omarchy::start_watcher(ctx);
        // 全局界面缩放要赶在测量原生标题栏之前应用：macOS 的避让宽度按
        // 当前 zoom_factor 折算（见 macos_window.rs），晚一步会按 100% 算错。
        let ui_scale = config.clamped_ui_scale();
        config.ui_scale = ui_scale;
        config.auto_save_interval_secs = config.clamped_auto_save_interval_secs();
        ctx.options_mut(|options| {
            options.zoom_factor = ui_scale;
            // 全局缩放只认设置页：egui 内置的 Ctrl± 会绕开配置，且与源码编辑器
            // 用 Ctrl± 调字号冲突（编辑器在快捷键处理里先消费，页面切换后却会失灵）。
            options.zoom_with_keyboard = false;
        });
        let macos_titlebar_metrics =
            macos_titlebar_metrics.or_else(crate::macos_window::configure_native_titlebar_fallback);

        // 载入即整理：补齐词条 id，按层级重排单位并重新生成层级编码。
        units::normalize(&mut config.vocabulary);
        // 旧版本没有建库状态：已有词条即视为完成，避免升级后误弹引导。
        if config.vocabulary_setup == VocabularySetupStatus::Pending
            && !config.vocabulary.is_empty()
        {
            config.vocabulary_setup = VocabularySetupStatus::Completed;
        }
        config.transmit_tasks.retain(|task| !task.trim().is_empty());
        // 密级现在是所有文稿类型的必要填报项目：旧配置里的空密级回填默认“机密、20年”。
        config.ensure_security_defaults();
        if config.output_dir.trim().is_empty() {
            config.output_dir = std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("output")
                .display()
                .to_string();
        }
        let no_lock_environment_note = if crate::vault::Vault::probe()
            != crate::vault::Probe::Locked
            && config.environment.enabled
        {
            config.environment.enabled = false;
            match storage::save(&config) {
                Ok(()) => Some("未启用应用锁，本次已停用环境安全检测。".to_owned()),
                Err(error) => Some(format!(
                    "未启用应用锁，环境安全检测本次未运行；关闭状态保存失败：{error:#}"
                )),
            }
        } else {
            None
        };
        // 上次崩溃/强杀可能留下 PDF 预览副本；启动时清一次（只删缓存目录里
        // 自己的 manuscript_*.pdf 命名）。
        crate::app::manuscript_ui::purge_plaintext_caches();
        // 资源对象库：图片、PDF 插图与图表缓存统一写进 SQLCipher 主库，旧的文件
        // 图片在解锁后并入库并安全删除（可重建的图表缓存直接清掉）。库打不开时
        // 退回旧的文件读写，图片仍可用，但文件名元数据不会隐藏——状态栏如实报告。
        let resource_note = match crate::resources::init() {
            Ok(()) => match crate::images::migrate_legacy_files() {
                Ok(report) if report.migrated > 0 => {
                    Some(format!("已把 {} 张图片并入加密库。", report.migrated))
                }
                Ok(report) if !report.skipped.is_empty() => Some(format!(
                    "{} 个图片文件没能并入资源库，仍按文件保留。",
                    report.skipped.len()
                )),
                Ok(_) => None,
                Err(error) => Some(format!("旧图片并入资源库失败：{error:#}")),
            },
            Err(error) => Some(format!("资源库打开失败，图片暂按文件存储：{error:#}")),
        };
        let vault_locked = crate::vault::Vault::probe() == crate::vault::Probe::Locked;
        let ime = crate::ime::Ime::new(session::ime_settings_of(&config.ime, vault_locked));
        let (sender, receiver) = mpsc::channel();
        // 先摆一篇空白稿兜底；下面会话恢复成功就把它换掉。
        let docs = vec![DraftSession::blank(0, &config)];
        // 稿件库打开失败不阻塞启动：其余标签页照常可用，稿件管理页显示错误。
        let (manuscript_store, manuscript_error) = match storage::manuscript_db_path() {
            Ok(path) => match manuscript::ManuscriptStore::open_ui(&path) {
                Ok(store) => {
                    // 旧库第一次打开时 FTS 是空的：后台补建，不占启动和界面线程。
                    let needs_index = store
                        .search_index_counts()
                        .map(|(indexed, total)| indexed != total)
                        .unwrap_or(false);
                    if needs_index {
                        let sender = sender.clone();
                        let wake = ctx.clone();
                        let db_path = path.clone();
                        std::thread::spawn(move || {
                            let result = manuscript::ManuscriptStore::open(&db_path)
                                .and_then(|mut store| store.rebuild_search_index())
                                .map_err(|error| format!("{error:#}"));
                            let _ = sender.send(WorkerResult::ManuscriptSearchIndexed(result));
                            wake.request_repaint();
                        });
                    }
                    (Some(store), None)
                }
                Err(error) => (None, Some(format!("稿件库打开失败：{error:#}"))),
            },
            Err(error) => (None, Some(format!("稿件库路径获取失败：{error:#}"))),
        };
        #[cfg(feature = "task-assistant")]
        let (task_store, task_error) = match storage::manuscript_db_path() {
            Ok(path) => match crate::task_assistant::Store::open(path) {
                Ok(mut s) => {
                    let error = s
                        .bind_legacy_owners(&config.vocabulary)
                        .err()
                        .map(|e| format!("负责人身份迁移失败：{e:#}"));
                    (Some(s), error)
                }
                Err(e) => (None, Some(format!("任务助手数据库打开失败：{e:#}"))),
            },
            Err(e) => (None, Some(format!("任务助手数据库路径不可用：{e:#}"))),
        };
        #[cfg(feature = "task-assistant")]
        let (work_plan_store, work_plan_error) = match storage::manuscript_db_path() {
            Ok(path) => match crate::work_plan::Store::open(path) {
                Ok(store) => (Some(store), None),
                Err(e) => (None, Some(format!("工作计划数据库打开失败：{e:#}"))),
            },
            Err(e) => (None, Some(format!("工作计划数据库路径不可用：{e:#}"))),
        };
        // 知识库与稿件库同一文件、独立连接；打开失败同样不阻塞启动。
        #[cfg(feature = "ai-workbench")]
        let (mut knowledge_store, knowledge_error) = match storage::manuscript_db_path() {
            Ok(path) => match knowledge::KnowledgeStore::open(&path) {
                Ok(store) => (Some(store), None),
                Err(error) => (None, Some(format!("知识库打开失败：{error:#}"))),
            },
            Err(error) => (None, Some(format!("知识库路径获取失败：{error:#}"))),
        };
        // 维基知识库与稿件库同一文件、独立连接；打开失败同样不阻塞启动。
        #[cfg(feature = "ai-workbench")]
        let (wiki_store, wiki_error) = match storage::manuscript_db_path() {
            Ok(path) => match crate::wiki::WikiStore::open(&path) {
                Ok(store) => (Some(store), None),
                Err(error) => (None, Some(format!("知识库（维基）打开失败：{error:#}"))),
            },
            Err(error) => (None, Some(format!("知识库路径获取失败：{error:#}"))),
        };
        // 按当前规则重算外部文件的标题，修正早先导入时识别错的；每次启动都跑，规则不变时不改动。
        #[cfg(feature = "ai-workbench")]
        let knowledge_title_note = knowledge_store
            .as_mut()
            .and_then(|store| store.repair_import_titles().ok())
            .filter(|fixed| *fixed > 0)
            .map(|fixed| {
                format!(
                    "已修正 {fixed} 篇导入时识别错的文档标题；点「建立索引」让检索也用上新标题。"
                )
            });
        // 公文词表与稿件库、知识库同一文件、独立连接；打开失败同样不阻塞启动。
        let (lexicon_store, lexicon_error) = match storage::manuscript_db_path() {
            Ok(path) => match LexiconStore::open(&path) {
                Ok(store) => {
                    // 启动就把已接受的词挂成 jieba 用户词典：RAG 关键词召回与
                    // 标题断行都靠它认识本单位专名，晚挂一步这两处这一轮就切错。
                    lexicon::segmenter::install_from_store(&store);
                    (Some(store), None)
                }
                Err(error) => (None, Some(format!("公文词表打开失败：{error:#}"))),
            },
            Err(error) => (None, Some(format!("公文词表路径获取失败：{error:#}"))),
        };
        let environment_draft = config.environment;
        let mut app = Self {
            config,
            applied_theme,
            omarchy_generation: theme::omarchy::generation(),
            ime,
            metrics: crate::metrics::load(),
            print_dialog: None,
            next_print_dialog: 1,
            pending_file_dialogs: Vec::new(),
            export_session: None,
            export_quick_risk: None,
            export_quick_risk_queue: std::collections::VecDeque::new(),
            inbound_password: None,
            import_sessions: Vec::new(),
            deferred_import_password_cancels: Vec::new(),
            task_center: Default::default(),
            inbound_password_queue: std::collections::VecDeque::new(),
            manuscript_zip_password_queue: std::collections::VecDeque::new(),
            prompt_seq: 0,
            clipboard: clipboard::Clipboard::default(),
            send_package: None,
            send_package_export: None,
            macos_titlebar_metrics,
            docs,
            pdfs: Vec::new(),
            draft_pdfs: Default::default(),
            active_doc: 0,
            next_doc_key: 1,
            next_pdf_key: 1,
            draft_actions: Vec::new(),
            export_links: ExportLinks::default(),
            #[cfg(feature = "ai-workbench")]
            provider_status: std::collections::HashMap::new(),
            #[cfg(feature = "ai-workbench")]
            model_health: Default::default(),
            #[cfg(feature = "ai-workbench")]
            provider_edit: std::collections::HashSet::new(),
            #[cfg(feature = "ai-workbench")]
            pi_calibration_rx: None,
            #[cfg(feature = "ai-workbench")]
            pi_calibration_cancel: None,
            #[cfg(feature = "ai-workbench")]
            pi_calibration_note: String::new(),
            #[cfg(feature = "ai-workbench")]
            pi_calibration_view_key: String::new(),
            #[cfg(feature = "ai-workbench")]
            pi_workspace_usage: None,
            #[cfg(feature = "ai-workbench")]
            pi_workspace_busy: false,
            #[cfg(feature = "ai-workbench")]
            pi_workspace_error: None,
            #[cfg(feature = "ai-workbench")]
            model_filter: BTreeMap::new(),
            #[cfg(feature = "ai-workbench")]
            model_picker_show_all: std::collections::HashSet::new(),
            vocabulary_import_conflicts: None,
            vocabulary_export_busy: false,
            vocabulary_dirty: false,
            vocabulary_setup_name: String::new(),
            vocabulary_move: None,
            vocabulary_sort_undo: None,
            about_window_open: false,
            #[cfg(feature = "ai-workbench")]
            update_check: crate::update_check::UpdateCheckState::default(),
            quick_find: None,
            issue_ledger: issue_ledger::IssueLedgerState::default(),
            modal_guard: crate::modal::ModalGuard::default(),
            vocabulary_filter: String::new(),
            vocabulary_selected: None,
            vocabulary_collapsed: BTreeSet::new(),
            vocabulary_delete_confirm: None,
            vocabulary_clear_confirm: false,
            proofread_page: ProofreadPageState::default(),
            manuscript_store,
            #[cfg(feature = "task-assistant")]
            task_store,
            #[cfg(feature = "task-assistant")]
            task_error,
            #[cfg(feature = "task-assistant")]
            task_ui: crate::task_ui::State::default(),
            #[cfg(feature = "task-assistant")]
            work_plan_store,
            #[cfg(feature = "task-assistant")]
            work_plan_ui: crate::work_plan_ui::State::with_error(work_plan_error),
            #[cfg(feature = "task-assistant")]
            manuscript_section: work_plan::ManuscriptSection::Manuscripts,
            #[cfg(feature = "ai-workbench")]
            task_extraction_rx: None,
            #[cfg(feature = "ai-workbench")]
            task_fill_rx: None,
            #[cfg(feature = "ai-workbench")]
            task_extraction_job: None,
            #[cfg(feature = "ai-workbench")]
            task_fill_job: None,
            #[cfg(feature = "ai-workbench")]
            wiki_frame_rx: None,
            #[cfg(feature = "ai-workbench")]
            wiki_frame_job: None,
            #[cfg(feature = "ai-workbench")]
            wiki_write_rx: None,
            #[cfg(feature = "ai-workbench")]
            wiki_write_job: None,
            #[cfg(feature = "ai-workbench")]
            wiki_doc_status: std::collections::HashMap::new(),
            #[cfg(feature = "ai-workbench")]
            wiki_seen_doc_ids: None,
            #[cfg(feature = "ai-workbench")]
            wiki_new_doc_tip: None,
            #[cfg(feature = "ai-workbench")]
            wiki_circle: None,
            #[cfg(feature = "ai-workbench")]
            task_auto_queue: VecDeque::new(),
            manuscript_error,
            manuscript_filter: ManuscriptFilter::default(),
            manuscript_applied: None,
            manuscript_dirty: true,
            manuscript_rows: Vec::new(),
            manuscript_selected: BTreeSet::new(),
            manuscript_count: [0; 4],
            manuscript_delete_confirm: None,
            manuscript_publish_confirm: None,
            manuscript_row_click: None,
            manuscript_active_row: None,
            manuscript_batch_delete: None,
            manuscript_pdf_export_busy: false,
            manuscript_package_export_busy: false,
            manuscript_disposal: None,
            manuscript_zip_password: None,
            remembered_zip_password: storage::load_remembered_zip_password().ok().flatten(),
            manuscript_archive_pending: None,
            manuscript_archive_job: None,
            manuscript_attachment_busy: false,
            manuscript_detail: None,
            manuscript_detail_delete_pdf: None,
            manuscript_import_preview: None,
            manuscript_import_busy: false,
            manuscript_pending_heads: Vec::new(),
            manuscript_filter_edited_at: None,
            pending_imports: VecDeque::new(),
            pending_package_staging: VecDeque::new(),
            package_staging_busy: false,
            pending_document_imports: VecDeque::new(),
            document_import_book: Default::default(),
            document_import_busy: false,
            import_preparation: None,
            import_auto_probe: None,
            active_import: None,
            forwarded_requests: forwarded_requests.or_else(|| {
                instance
                    .as_ref()
                    .map(|instance| instance.watch(ctx.clone()))
            }),
            _instance: instance,
            pending_merge: None,
            version_commit: None,
            version_diff: None,
            version_switch: None,
            switch_after_commit: None,
            revert_confirm: None,
            manuscript_versions: Vec::new(),
            manuscript_package_titles: Vec::new(),
            manuscript_referrers: Vec::new(),
            config_versions_open: false,
            config_apply_confirm: None,
            tabs: vec![TabRef::Doc(0)],
            active_tab: 0,
            close_confirm: None,
            close_confirm_running: false,
            exit_prompt: None,
            exit_confirmed: false,
            last_autosave: std::time::Instant::now(),
            last_autosave_dispatch: std::time::Instant::now() - std::time::Duration::from_secs(60),
            autosave_in_flight: false,
            autosave_requested: false,
            status: startup_status,
            config_recovered_from,
            crash_report_pending,
            backup_busy: false,
            backup_restore_running: false,
            backup_restore_password: None,
            backup_restore_prompt: None,
            backup_restore_result: None,
            backup_restore_error: None,
            content_clear_confirm: false,
            #[cfg(feature = "ai-workbench")]
            busy: false,
            sender,
            receiver,
            #[cfg(feature = "ai-workbench")]
            knowledge_store,
            #[cfg(feature = "ai-workbench")]
            knowledge_error,
            #[cfg(feature = "ai-workbench")]
            wiki_store,
            #[cfg(feature = "ai-workbench")]
            wiki_error,
            #[cfg(feature = "ai-workbench")]
            wiki: Default::default(),
            #[cfg(feature = "ai-workbench")]
            knowledge_docs: Vec::new(),
            #[cfg(feature = "ai-workbench")]
            knowledge_chunk_count: 0,
            #[cfg(feature = "ai-workbench")]
            knowledge_retrieval_elapsed: None,
            #[cfg(feature = "ai-workbench")]
            knowledge_filter_kind: None,
            #[cfg(feature = "ai-workbench")]
            knowledge_dirty: true,
            #[cfg(feature = "ai-workbench")]
            knowledge_delete_confirm: None,
            #[cfg(feature = "ai-workbench")]
            knowledge_list: Default::default(),
            #[cfg(feature = "ai-workbench")]
            knowledge_index_progress: None,
            #[cfg(feature = "ai-workbench")]
            knowledge_progress_verb: "正在建立索引",
            #[cfg(feature = "ai-workbench")]
            knowledge_index_result: knowledge_title_note,
            #[cfg(feature = "ai-workbench")]
            knowledge_unindexed: 0,
            #[cfg(feature = "ai-workbench")]
            knowledge_test_query: String::new(),
            #[cfg(feature = "ai-workbench")]
            knowledge_test_results: Vec::new(),
            #[cfg(feature = "ai-workbench")]
            knowledge_local_results: Vec::new(),
            #[cfg(feature = "ai-workbench")]
            knowledge_local_backfill_started: false,
            #[cfg(feature = "ai-workbench")]
            knowledge_mode: KnowledgeMode::default(),
            #[cfg(feature = "ai-workbench")]
            knowledge_qa_history: Vec::new(),
            #[cfg(feature = "ai-workbench")]
            knowledge_qa_pending: None,
            #[cfg(feature = "ai-workbench")]
            knowledge_search_warnings: Vec::new(),
            #[cfg(feature = "ai-workbench")]
            knowledge_indexed_manuscripts: std::collections::HashSet::new(),
            #[cfg(feature = "ai-workbench")]
            knowledge_embed_models: Vec::new(),
            #[cfg(feature = "ai-workbench")]
            knowledge_busy: false,
            #[cfg(feature = "ai-workbench")]
            knowledge_import: None,
            lexicon_store,
            lexicon_error,
            lexicon_stats: lexicon::LexiconStats::default(),
            lexicon_terms: Vec::new(),
            lexicon_filter: lexicon::TermFilter::default(),
            lexicon_review: lexicon::ReviewView::default(),
            lexicon_dirty: true,
            lexicon_busy: false,
            lexicon_scan_options: lexicon::scan::ScanOptions::default(),
            lexicon_scan_progress: None,
            lexicon_scan_result: None,
            lexicon_export: lexicon::export::ExportOptions::default(),
            lexicon_preview: None,
            ime_lexicon_changed_at: None,
            lexicon_export_result: None,
            lexicon_new_term: String::new(),
            lexicon_clear_confirm: false,
            system_fonts: Vec::new(),
            system_fonts_busy: false,
            system_fonts_scanned: false,
            font_filter: BTreeMap::new(),
            last_content_tab: None,
            settings_section: SettingsSection::default(),
            #[cfg(feature = "ai-workbench")]
            ai_section: AiSection::default(),
            #[cfg(feature = "ai-workbench")]
            agent_settings: Default::default(),
            #[cfg(feature = "ai-workbench")]
            styles_page: Default::default(),
            vault_page: Default::default(),
            environment_draft,
            environment_summary: String::new(),
            environment_preview: String::new(),
            save_environment_requested: false,
            settings_dirty: false,
            #[cfg(feature = "ai-workbench")]
            ai_dirty: false,
            settings_baseline: None,
            settings_baseline_generation: 0,
            #[cfg(feature = "ai-workbench")]
            ai_baseline: None,
            #[cfg(feature = "ai-workbench")]
            ai_baseline_generation: 0,
            print_jobs_in_flight: 0,
            #[cfg(feature = "ai-workbench")]
            rerank_verify_busy: false,
            #[cfg(feature = "ai-workbench")]
            rerank_verify_result: None,
            #[cfg(feature = "ai-workbench")]
            knowledge_preview: None,
            vault_locked,
            last_activity_secs: ctx.input(|input| input.time),
            lock_requested: false,
            force_relock: false,
            enable_encrypt_requested: false,
        };
        app.restore_session();
        if let Some(note) = resource_note {
            if app.status.starts_with("就绪") {
                app.status = note;
            } else {
                app.status = format!("{}；{note}", app.status);
            }
        }
        if let Some(note) = no_lock_environment_note {
            app.status = if app.status.starts_with("就绪") {
                note
            } else {
                format!("{}；{note}", app.status)
            };
        }
        app.seed_samples_once();
        // 词表里的词同步给应用内输入法（静默：失败只写状态栏）。
        app.sync_lexicon_to_ime(false);
        if app.config.vocabulary_setup == VocabularySetupStatus::Pending {
            app.open_page(NavPage::Vocabulary);
        }
        app.receive_startup_imports(startup_imports);
        app
    }

    /// 首次启动把两篇示例稿写进稿件库。稿件库不可用时保持未标记，下次启动再试；
    /// 失败只写状态栏，不打断启动。
    fn seed_samples_once(&mut self) {
        if self.config.samples_seeded {
            return;
        }
        let Some(store) = self.manuscript_store.as_mut() else {
            return;
        };
        match crate::samples::seed(store, &mut self.config) {
            Ok(created) => {
                if created > 0 {
                    self.manuscript_dirty = true;
                    // 配置损坏、崩溃日志这类启动提示优先，不被示例稿消息盖掉。
                    if self.status.starts_with("就绪") {
                        self.status =
                            format!("已载入 {created} 篇示例稿，可到「稿件管理」查看或直接修改。");
                    }
                }
                if let Err(error) = storage::save(&self.config) {
                    self.status =
                        format!("示例稿已处理，但配置保存失败（下次启动可能重复检查）：{error:#}");
                }
            }
            Err(error) => {
                self.status = format!("载入示例稿失败：{error:#}");
            }
        }
    }

    // ---------- AI 管理（优化提示词库） ----------

    // ---------- 稿件管理（SQLite 稿件库） ----------
}

/// 切换公文模板时只替换该模板的版式配置，正文仍是同一份可编辑稿件。
/// 新模板可能采用不同的校验规则，因此同时返回针对现有正文重新计算的提示。
pub(crate) fn switch_template_profile(
    config: &mut AppConfig,
    draft: &mut DraftInput,
    markdown: &str,
    old_kind: TemplateKind,
    preserve_filled: bool,
) -> Vec<String> {
    if draft.kind == TemplateKind::PhoneRecord && draft.phone_record.call_time.trim().is_empty() {
        draft.phone_record.call_time = crate::time_util::Local::now()
            .format("%Y年%-m月%-d日")
            .to_string();
    }
    let mut previous_profile = draft.profile.clone();
    previous_profile.kind = old_kind;
    config.upsert_profile(previous_profile);
    let mut next_profile = config.profile(draft.kind);
    if preserve_filled {
        merge_reusable_profile(
            &draft.profile,
            &mut next_profile,
            draft.kind,
            &config.vocabulary,
        );
        // 公文与研究报告的密级存在不同字段里：跨体系切换时把已标密级带过去，
        // 不能从涉密公文切到研究报告却默认回落成「公开」。
        if draft.kind.is_research() {
            if !old_kind.is_research() {
                // 从公文切入研究报告：按当前公文密级同步（公开/内部清空保密期限，不残留
                // 更早某次研究报告留下的旧「秘密」密级）；公文未标密则取研究报告默认密级。
                let level = draft.profile.security_level.trim();
                if !level.is_empty() {
                    draft.research.security = level.to_string();
                    draft.research.security_years = if level == "公开" || level == "内部" {
                        String::new()
                    } else {
                        draft.profile.security_period.clone()
                    };
                } else {
                    let default_research = crate::models::DraftInput::default().research;
                    draft.research.security = default_research.security;
                    draft.research.security_years = default_research.security_years;
                }
            }
        } else if old_kind.is_research() && !draft.research.security.trim().is_empty() {
            next_profile.security_level = draft.research.security.clone();
            next_profile.security_period = draft.research.security_years.clone();
        }
    } else if draft.kind.is_research() {
        // 用户明确选择「套用目标文种默认配置」：研究报告封面密级也回落默认值。
        let default_research = crate::models::DraftInput::default().research;
        draft.research.security = default_research.security;
        draft.research.security_years = default_research.security_years;
    }
    draft.profile = next_profile;
    validator::validate(draft, markdown, &config.vocabulary, &config.security_rules)
}

fn kind_uses_issuing(kind: TemplateKind) -> bool {
    kind.spec().form_fields.issuing
}

fn kind_uses_recipient(kind: TemplateKind) -> bool {
    kind.spec().form_fields.recipient
}

fn kind_uses_copies(kind: TemplateKind) -> bool {
    kind.spec().form_fields.copies
}

fn kind_uses_leaders(kind: TemplateKind) -> bool {
    kind.spec().form_fields.leaders
}

fn kind_uses_signing(kind: TemplateKind) -> bool {
    kind.spec().form_fields.signing
}

fn kind_uses_responsible(kind: TemplateKind) -> bool {
    kind.spec().form_fields.responsible
}

fn kind_uses_location(kind: TemplateKind) -> bool {
    kind.spec().form_fields.location
}

fn kind_uses_letter_version(kind: TemplateKind) -> bool {
    kind.uses_letter_version()
}

fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}

/// 把当前稿件 profile 中非空、且目标文种表单也用得上的字段带进新 profile。
/// 序号（`document_number`）不跨文种搬运，避免把公函流水号带成纪要或红头呈批件序号。
fn merge_reusable_profile(
    current: &crate::models::TemplateProfile,
    next: &mut crate::models::TemplateProfile,
    new_kind: TemplateKind,
    vocabulary: &[crate::models::VocabularyEntry],
) {
    if kind_uses_issuing(new_kind) && non_empty(&current.issuing_unit) {
        next.issuing_unit = current.issuing_unit.clone();
    }
    if kind_uses_recipient(new_kind) && non_empty(&current.recipient) {
        next.recipient = current.recipient.clone();
    }
    if kind_uses_copies(new_kind) && non_empty(&current.copies_to) {
        next.copies_to = current.copies_to.clone();
    }
    if kind_uses_leaders(new_kind) && non_empty(&current.reporting_leaders) {
        next.reporting_leaders = current.reporting_leaders.clone();
    }
    if kind_uses_signing(new_kind) && non_empty(&current.signing_unit) {
        next.signing_unit = current.signing_unit.clone();
    }
    if kind_uses_responsible(new_kind) {
        if non_empty(&current.responsible_unit) {
            next.responsible_unit = current.responsible_unit.clone();
        }
        if non_empty(&current.contact_person) {
            next.contact_person = current.contact_person.clone();
        }
        if non_empty(&current.contact_phone) {
            next.contact_phone = current.contact_phone.clone();
        }
        // 联合承办条目只有公函与红头呈批件使用；电话记录单只填单一承办单位。
        if new_kind != TemplateKind::PhoneRecord {
            if non_empty(&current.joint_responsible_units) {
                next.joint_responsible_units = current.joint_responsible_units.clone();
            }
            if !current.joint_contacts.is_empty() {
                next.joint_contacts = current.joint_contacts.clone();
            }
            if !current.additional_responsible_contacts.is_empty() {
                next.additional_responsible_contacts =
                    current.additional_responsible_contacts.clone();
            }
        }
    }
    if kind_uses_location(new_kind) && non_empty(&current.meeting_location) {
        next.meeting_location = current.meeting_location.clone();
    }
    if !new_kind.is_research() && non_empty(&current.security_level) {
        next.security_level = current.security_level.clone();
        if non_empty(&current.security_period) {
            next.security_period = current.security_period.clone();
        }
    }
    if new_kind.has_document_number() || new_kind.has_minutes_number() {
        // 代字分命名空间维护：公函用发函代字（Letter），红头呈批件用呈批代字（Approval），
        // 会议纪要用纪要代字（Minutes）。不能把公函的「X政函」原样搬进呈批件或纪要；
        // 按目标文种规则从带入后的发文单位重算代字，算不出时保留目标文种套版里原有的默认值，
        // 不跨命名空间串填。
        let issuing = if non_empty(&next.issuing_unit) {
            next.issuing_unit.trim()
        } else {
            current.issuing_unit.trim()
        };
        if !issuing.is_empty() {
            let display = crate::units::UnitDisplay::new(vocabulary);
            let derived = match new_kind {
                TemplateKind::OfficialLetter => display.department_code_of(issuing),
                TemplateKind::RedHeadApproval => display.approval_department_code_of(issuing),
                TemplateKind::MeetingMinutes => display.minutes_department_code_of(issuing),
                _ => String::new(),
            };
            if non_empty(&derived) {
                next.department_code = derived;
            }
        }
    }
    if (new_kind.has_document_number() || new_kind.has_minutes_number())
        && non_empty(&current.document_year)
    {
        next.document_year = current.document_year.clone();
    }
    if kind_uses_letter_version(new_kind) {
        next.letter_version = current.letter_version;
    }
}

/// 列出「当前已填非空、但按保留规则不会带进目标文种」的要素名，供切换确认框如实说明。
/// 列表为空说明直接按保留规则切换也不会丢任何已填内容，无需打扰用户弹确认。
pub(crate) fn kind_switch_uncarried_fields(
    current: &crate::models::TemplateProfile,
    old_kind: TemplateKind,
    new_kind: TemplateKind,
) -> Vec<&'static str> {
    let mut labels = Vec::new();
    if non_empty(&current.issuing_unit) && !kind_uses_issuing(new_kind) {
        labels.push("发文单位");
    }
    if non_empty(&current.recipient) && !kind_uses_recipient(new_kind) {
        labels.push("主送单位");
    }
    if non_empty(&current.copies_to) && !kind_uses_copies(new_kind) {
        labels.push("抄送单位");
    }
    if non_empty(&current.reporting_leaders) && !kind_uses_leaders(new_kind) {
        labels.push("呈报领导");
    }
    if non_empty(&current.signing_unit) && !kind_uses_signing(new_kind) {
        labels.push("落款单位");
    }
    let has_responsible = non_empty(&current.responsible_unit)
        || non_empty(&current.joint_responsible_units)
        || non_empty(&current.contact_person)
        || non_empty(&current.contact_phone)
        || !current.joint_contacts.is_empty()
        || !current.additional_responsible_contacts.is_empty();
    if has_responsible && !kind_uses_responsible(new_kind) {
        labels.push("承办单位与联系信息");
    }
    if non_empty(&current.meeting_location) && !kind_uses_location(new_kind) {
        labels.push("会议地点");
    }
    // 目标有普通文号或纪要编号能力时会按新发文单位重算代字，不算直接丢弃；
    // 目标是纪要时旧函代字会被纪要代字替换，也不在此报代字丢失。
    if non_empty(&current.department_code)
        && !new_kind.has_document_number()
        && !new_kind.has_minutes_number()
    {
        labels.push("发文代字");
    }
    // 序号在 `merge_reusable_profile` 中一律不跨文种搬运（含目标是纪要），如实提示未带入。
    if non_empty(&current.document_number)
        && (old_kind.has_document_number() || old_kind.has_minutes_number())
        && !new_kind.has_document_number()
    {
        labels.push("发文序号");
    }
    labels
}

impl GongwenApp {
    /// 外壳（`app::gate::AppShell`）解锁后每帧调用；锁屏期间整个工作区
    /// 已被丢弃，本方法不运行。自动锁定在最前面检查，超时这一帧就不再往下走。
    pub(crate) fn update_workspace(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.tick_vault_idle(&ctx);
        // 跟随系统明暗：窗口刚建好时首帧才拿到系统主题，这里校正一次配色与图标；
        // 之后系统在深浅模式之间切换（winit 的 ThemeChanged）也走同一条路。
        self.sync_system_theme(&ctx);
        // 跟随 Omarchy：后台轮询读到 Omarchy 换了主题，这里重套样式。
        self.sync_omarchy_theme(&ctx);
        // 模态守卫最先跑：焦点要在输入法接管键盘之前从模态下面收走。
        self.modal_guard.begin_frame(&ctx);
        self.handle_clipboard_input(&ctx);
        // 输入法要在所有控件之前接管键盘：该吃的按键在这里吃掉、该上屏的塞回事件队列。
        // 设置从配置里来，每帧对一次（设置没变是空操作）。
        self.ime.apply_settings(self.ime_settings());
        self.ime.apply_phrases(&self.config.ime.phrases);
        self.ime.begin_frame(&ctx);
        // 输入法要说的话（删了哪个词的学习记录）走状态栏
        if let Some(notice) = self.ime.take_notice() {
            self.status = notice;
        }
        self.sync_lexicon_to_ime_if_due(&ctx);
        // 代理同理：设置页一改，下一个请求就按新通道走，不必先保存。
        #[cfg(feature = "ai-workbench")]
        crate::net::set_proxy(&self.config.proxy);
        self.handle_shortcuts(&ctx);
        self.poll_workspace_results(&ctx);
        self.poll_file_dialogs(&ctx);
        if self.package_staging_busy
            || self.import_preparation.is_some()
            || self.import_auto_probe.is_some()
            || self.document_import_busy
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        self.receive_forwarded_requests(&ctx);
        self.receive_dropped_files(&ctx);
        self.pump_pending_imports();
        #[cfg(feature = "ai-workbench")]
        if let Some(elapsed) = crate::rag::take_retrieval_elapsed() {
            self.knowledge_retrieval_elapsed = Some(elapsed);
        }
        // 顶栏只有一条：菜单、保存/提交、标签、检索/换肤与窗口按钮共用 40 px，
        // 标题栏那一行整行让给正文（见 chrome::window_titlebar）。
        let chrome_rect = egui::Panel::top("window_chrome")
            .show_separator_line(!theme::smartisan::active())
            .frame(
                egui::Frame::new()
                    .fill(theme::surface())
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| self.window_titlebar(ui))
            .inner;
        // macOS 原生红绿灯默认停在 32pt 原生标题栏的中线（y≈16），比 40pt 顶栏中线
        // 高 4pt；每帧对齐到顶栏实际矩形，同时由 eframe 撑高原生标题栏容器保证点击热区。
        #[cfg(target_os = "macos")]
        if self.macos_titlebar_metrics.is_some() {
            let origin_y = ctx.viewport_rect().top();
            _frame.set_traffic_lights_position(
                &ctx,
                egui::Rangef::new(
                    chrome_rect.top() - origin_y,
                    chrome_rect.bottom() - origin_y,
                ),
                crate::macos_window::TRAFFIC_LIGHT_LEFT_MARGIN,
            );
        }
        #[cfg(not(target_os = "macos"))]
        let _ = chrome_rect;
        egui::Panel::bottom("app_status")
            .frame(theme::panel(theme::surface(), 8))
            .show(ui, |ui| self.status_bar(ui));
        // 标签全关光了就补一格稿件管理，主区不能空着。
        if self.tabs.is_empty() {
            self.open_page(NavPage::Manuscript);
        }
        let active = self.tabs[self.active_tab.min(self.tabs.len() - 1)];
        // 场景切换：活动标签变了就重置淡入/滑动动画（0 时长直接落位），
        // 下面的 CentralPanel 再从 0 淡入到 1、从右往左轻滑回原位，
        // 让切换有明确的「进入新场景」感。
        if self.last_content_tab != Some(active) {
            self.last_content_tab = Some(active);
            ctx.animate_bool_with_time(egui::Id::unique("content_fade"), false, 0.0);
            ctx.animate_value_with_time(egui::Id::unique("content_slide"), CONTENT_SLIDE_PX, 0.0);
            // 台账是稿件库的投影：切回这一页时重新读一次，别的标签页里刚保存的
            // 文号、状态变化不会等到手动点刷新才出现。
            if matches!(active, TabRef::Page(NavPage::IssueLedger)) {
                self.issue_ledger.needs_load = true;
            }
        }
        egui::CentralPanel::default()
            .frame(if theme::smartisan::active() {
                egui::Frame::NONE
            } else {
                egui::Frame::central_panel(ui.style())
            })
            .show(ui, |ui| {
                let fade = ui.ctx().animate_bool_with_time(
                    egui::Id::unique("content_fade"),
                    true,
                    CONTENT_FADE_ANIM,
                );
                let slide = ui.ctx().animate_value_with_time(
                    egui::Id::unique("content_slide"),
                    0.0,
                    CONTENT_FADE_ANIM,
                );
                ui.set_opacity(fade);
                // 轻滑入场靠平移子 Ui 的 max_rect 实现，不另开图层。
                //
                // 曾经试过 `LayerId::new(Order::Background, ...)` + `set_transform_layer`：
                // 自己 new 出来的 LayerId 从没经过 `Area`，egui 的 `Memory::areas()` 里
                // 既没有它的 AreaState 也不在 order 列表里，后果是三重的——
                // 1. `compare_order` 用 `order_map` 决胜，未注册层取到 None，`None < Some(_)`，
                //    这一层被排到根 background 层下面；而 CentralPanel 收尾时会在 background
                //    层登记一个覆盖整个中央区的 hover 矩形，`hit_test` 的 included_layers
                //    扫到它就 break，正文区所有控件被整体丢弃 → 点击、拖拽、聚焦全废；
                // 2. `Areas::layer_id_at` 只遍历注册过的层，`rect_contains_pointer` 恒为 false
                //    → ScrollArea 不再吃滚轮；
                // 3. 同理 tooltip、`clicked_elsewhere`、菜单命中判定一并失效。
                // 平移 max_rect 没有这些问题：内容仍在 CentralPanel 自己的层里，
                // 裁剪也由 CentralPanel 的 clip_rect 负责。
                let mut content_ui = ui.new_child(
                    egui::UiBuilder::new().max_rect(
                        ui.available_rect_before_wrap()
                            .translate(egui::vec2(slide, 0.0)),
                    ),
                );
                match active {
                    TabRef::Doc(_) => self.draft_page().create_ui(&mut content_ui),
                    TabRef::Page(NavPage::Vocabulary) => {
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            self.vocabulary_ui(ui)
                        })
                    }
                    TabRef::Page(NavPage::Proofread) => {
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            self.proofread_ui(ui)
                        })
                    }
                    TabRef::Page(NavPage::Lexicon) => {
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            crate::lexicon_ui::lexicon_ui(self, ui)
                        })
                    }
                    TabRef::Page(NavPage::ImeTable) => {
                        let mut action = None;
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            action = self.ime.page_ui(ui);
                        });
                        if let Some(action) = action {
                            self.apply_ime_page_action(action);
                        }
                    }
                    TabRef::Page(NavPage::Manuscript) => {
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            self.manuscript_ui(ui)
                        })
                    }
                    TabRef::Page(NavPage::IssueLedger) => {
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            self.issue_ledger_page(ui)
                        })
                    }
                    #[cfg(feature = "task-assistant")]
                    TabRef::Page(NavPage::TaskAssistant) => {
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            self.task_ui.db_error = self.task_error.clone();
                            crate::task_ui::show(
                                ui,
                                self.task_store.as_mut(),
                                #[cfg(feature = "ai-workbench")]
                                self.knowledge_store.as_mut(),
                                &self.config.vocabulary,
                                &mut self.task_ui,
                            )
                        })
                    }
                    #[cfg(feature = "task-assistant")]
                    TabRef::Plan(manuscript_id) => {
                        theme::smartisan::management_page_dense(&mut content_ui, |ui| {
                            self.plan_tab_ui(ui, manuscript_id)
                        })
                    }
                    #[cfg(not(feature = "task-assistant"))]
                    TabRef::Plan(_) => {
                        content_ui.colored_label(theme::warn(), "当前构建未启用工作计划模块。");
                    }
                    #[cfg(feature = "ai-workbench")]
                    TabRef::Page(NavPage::AiPrompts) => self.ai_manage_ui(&mut content_ui),
                    #[cfg(feature = "ai-workbench")]
                    TabRef::Page(NavPage::Knowledge) => {
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            crate::knowledge_ui::knowledge_ui(self, ui)
                        })
                    }
                    #[cfg(feature = "ai-workbench")]
                    TabRef::Page(NavPage::Wiki) => {
                        theme::smartisan::management_page(&mut content_ui, |ui| {
                            crate::wiki_ui::wiki_ui(self, ui)
                        })
                    }
                    TabRef::Page(NavPage::Settings) => self.settings_ui(&mut content_ui),
                    TabRef::Pdf(key) => self.pdf_ui(key, &mut content_ui),
                    TabRef::DraftPdf(key) => self.draft_pdf_ui(key, &mut content_ui),
                }
            });
        // 起草页在借出会话的那一帧里做不了的事，到这里统一执行。
        self.apply_draft_actions(&ctx);
        self.auto_create_touched_doc();
        self.flush_due_revalidations();
        #[cfg(feature = "ai-workbench")]
        if let Some(request) = self.task_ui.request_fill.take() {
            self.start_task_fill(request);
        }
        #[cfg(feature = "ai-workbench")]
        if std::mem::take(&mut self.task_ui.request_resume_fill) {
            self.resume_task_fill();
        }
        #[cfg(feature = "ai-workbench")]
        if std::mem::take(&mut self.task_ui.request_resume_extract) {
            self.resume_task_extraction();
        }
        #[cfg(feature = "ai-workbench")]
        if let Some(id) = self.task_ui.request_knowledge.take() {
            self.start_task_knowledge_extraction(id);
        } else if let Some(source_id) = self.task_ui.request_rerun.take() {
            self.start_task_rerun(source_id);
        } else if let Some((title, text, source_ref)) = self.task_ui.request_extract.take() {
            self.start_task_extraction(title, text, source_ref);
        } else if self.task_extraction_rx.is_none()
            && let Some((title, text, source_ref)) = self.task_auto_queue.pop_front()
        {
            self.start_task_extraction(title, text, source_ref);
        }
        self.autosave_tick(&ctx);
        self.close_confirm_window(&ctx);
        self.handle_close_request(&ctx);
        self.exit_prompt_window(&ctx);
        // 版本提交、切换确认、回退确认、版本对照窗与配置版本历史窗都是全局浮窗，
        // 任何标签页都渲染。
        #[cfg(feature = "ai-workbench")]
        self.ai_proposal_window(&ctx);
        self.send_package_window(&ctx);
        self.print_dialog_window(&ctx);
        self.version_commit_window(&ctx);
        self.version_switch_window(&ctx);
        self.revert_confirm_window(&ctx);
        self.version_diff_window(&ctx);
        self.config_versions_window(&ctx);
        #[cfg(feature = "ai-workbench")]
        self.knowledge_preview_window(&ctx);
        self.about_window(&ctx);
        self.quick_find_window(&ctx);
        self.disposal_forms_window(&ctx);
        // 压缩包密码框既服务稿件库页，也服务设置页的备份导出/恢复，放在全局窗口这层。
        self.zip_password_window(&ctx);
        self.import_package_dialogs(&ctx);
        #[cfg(feature = "task-assistant")]
        self.pump_work_plan_import_dialogs(&ctx);
        // 损坏配置、崩溃日志、备份恢复都是全局提示，不依附任何标签页。
        self.data_safety_windows(&ctx);
        self.export_windows_ui(&ctx);
        // 缩放边框放在最后：它要盖在所有浮窗之上，贴边那几像素归窗口缩放。
        self.window_resize_borders(&ctx);
        // 候选窗浮在所有面板之上；这时编辑框已经画完，光标矩形是本帧最终的那一个。
        self.ime.windows_ui(&ctx);
        self.ime.candidates_ui(&ctx);
        // 所有编辑框都画完了，这时 `output.ime` 才是本帧最终的那一个。
        self.ime.end_frame(&ctx);
        #[cfg(feature = "ai-workbench")]
        self.tick_model_health(&ctx);
        if self.any_busy()
            || self.autosave_in_flight
            || self.autosave_requested
            || self.has_pending_revalidation()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// 外壳每帧问一次：为真时丢掉整个工作区退回锁屏。
    pub(crate) fn take_lock_requested(&mut self) -> bool {
        std::mem::take(&mut self.lock_requested)
    }

    /// 备份恢复后的强制重锁：**不保存**工作区，直接丢弃。数据目录已经整体
    /// 替换过，当前连接与密钥都不再对应磁盘内容，任何保存都会破坏恢复结果。
    pub(crate) fn take_force_relock(&mut self) -> bool {
        std::mem::take(&mut self.force_relock)
    }

    /// 备份恢复成功：要求外壳下一帧直接回锁屏、强制重新解锁。
    pub(crate) fn request_force_relock(&mut self) {
        self.force_relock = true;
    }

    /// 刚启用密码保护：要求外壳**立刻**把磁盘上的明文数据迁成密文。
    ///
    /// 迁移要换掉稿件库文件，工作区里的连接必须先关掉，所以这条请求走
    /// 「先存盘 → 丢弃工作区 → 后台迁移 → 重建工作区」这条路，与首次
    /// 启用时的闸门迁移同一条。推迟到下次解锁等于让磁盘上的正文多敞一段时间。
    pub(crate) fn request_enable_encrypt(&mut self) {
        self.enable_encrypt_requested = true;
    }

    /// 外壳每帧问一次：为真时丢掉整个工作区并把数据迁成密文。
    pub(crate) fn take_enable_encrypt_requested(&mut self) -> bool {
        std::mem::take(&mut self.enable_encrypt_requested)
    }

    pub(crate) fn environment_policy(&self) -> crate::models::EnvironmentPolicy {
        if self.vault_locked
            && storage::current_slot() == storage::DataSlot::Real
            && crate::vault::current_db_key_active()
        {
            self.config.environment
        } else {
            crate::models::EnvironmentPolicy::default()
        }
    }

    pub(crate) fn set_environment_summary(&mut self, summary: String) {
        self.environment_summary = summary;
    }

    fn poll_workspace_results(&mut self, ctx: &egui::Context) {
        self.poll_worker(ctx);
        #[cfg(feature = "ai-workbench")]
        self.poll_task_extraction(ctx);
        #[cfg(feature = "ai-workbench")]
        self.poll_task_fill(ctx);
        #[cfg(feature = "ai-workbench")]
        self.poll_wiki_frame(ctx);
        #[cfg(feature = "ai-workbench")]
        self.poll_wiki_write(ctx);
        #[cfg(feature = "ai-workbench")]
        self.poll_writing_tasks(ctx);
        self.poll_import_preparation();
    }

    /// 风险锁定先停止可取消的敏感任务；外壳随后持续遮蔽并等待全部任务收尾。
    pub(crate) fn begin_environment_lock(&mut self) {
        self.discard_draft_pdf_previews();
        self.cancel_pi_tasks();
        for doc in &mut self.docs {
            doc.take_open_after_export();
            doc.take_print_after_export();
        }
        #[cfg(feature = "ai-workbench")]
        self.task_auto_queue.clear();
        if let Some(dialog) = &self.print_dialog {
            dialog
                .cancel_token()
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.lock_requested = false;
    }

    /// 手动（菜单）或超时（空闲）锁定：停掉在跑的 Pi 任务，外壳下一帧丢弃
    /// 工作区（数据库连接与内存数据随 Drop 释放）。未启用应用锁时不做任何事。
    pub(crate) fn request_lock(&mut self) {
        if !self.vault_locked {
            return;
        }
        self.discard_draft_pdf_previews();
        self.cancel_pi_tasks();
        #[cfg(feature = "ai-workbench")]
        self.task_auto_queue.clear();
        self.lock_requested = true;
    }

    /// 锁定前持久化工作区。即使自动保存关闭，也先保存所有已修改或尚未入库的稿件，
    /// 再写配置；失败时调用方应保留工作区，不能丢掉用户仍可恢复的内容。
    pub(crate) fn save_before_lock(&mut self) -> anyhow::Result<()> {
        if self.any_busy() {
            anyhow::bail!("仍有任务在运行，请等待任务结束后再锁定");
        }
        let previous = self.active_doc;
        let result = (|| {
            for index in 0..self.docs.len() {
                let doc = &self.docs[index];
                if doc.is_dirty() || (doc.manuscript_id.is_none() && doc.touched()) {
                    self.active_doc = index;
                    self.try_save_to_manuscript_library()?;
                }
            }
            self.active_doc = previous.min(self.docs.len().saturating_sub(1));
            self.remember_session();
            storage::save(&self.config)
        })();
        self.active_doc = previous.min(self.docs.len().saturating_sub(1));
        result
    }

    pub(crate) fn take_lifecycle_for_lock(
        &mut self,
    ) -> (
        Option<crate::single_instance::Instance>,
        Option<Receiver<Vec<PathBuf>>>,
    ) {
        (self._instance.take(), self.forwarded_requests.take())
    }

    /// 空闲自动锁定：任何键盘 / 鼠标事件都算「人在」。0 分钟 = 不自动锁定，
    /// 但活动时间戳照更新，免得重新调短时限的那一帧立刻误锁。
    fn tick_vault_idle(&mut self, ctx: &egui::Context) {
        if !self.vault_locked {
            return;
        }
        let now = ctx.input(|input| input.time);
        if ctx.input(|input| !input.raw.events.is_empty()) {
            self.last_activity_secs = now;
        }
        let minutes = self.config.auto_lock_minutes;
        if minutes > 0 && now - self.last_activity_secs >= f64::from(minutes) * 60.0 {
            self.request_lock();
        }
    }

    pub(crate) fn ai_jobs_stopping(&self) -> bool {
        #[cfg(feature = "ai-workbench")]
        {
            self.task_extraction_rx.is_some()
                || self.task_fill_rx.is_some()
                || self.wiki_frame_rx.is_some()
                || self.wiki_write_rx.is_some()
        }
        #[cfg(not(feature = "ai-workbench"))]
        {
            false
        }
    }

    /// 停掉在跑的 Pi 作业（锁定与关窗共用）：取消标志置位、在途回执作废、
    /// Pi 子进程由 host 收尾退出。关窗不能在 UI 线程固定睡眠等待。
    pub(crate) fn cancel_pi_tasks(&mut self) {
        for index in 0..self.docs.len() {
            self.stop_doc_tasks(index);
        }
        // 设置页的风格学习与「测试写作能力」也是 Pi 进程：一起取消。
        #[cfg(feature = "ai-workbench")]
        self.styles_page.cancel_learning();
        #[cfg(feature = "ai-workbench")]
        if let Some(job) = &self.task_extraction_job {
            self.task_ui.discard_extraction = true;
            job.stop();
        }
        #[cfg(feature = "ai-workbench")]
        if let Some(job) = &self.task_fill_job {
            self.task_ui.fill_discard = true;
            job.stop();
        }
        #[cfg(feature = "ai-workbench")]
        if let Some(job) = &self.wiki_frame_job {
            self.wiki.request_stop_frame = true;
            job.stop();
        }
        #[cfg(feature = "ai-workbench")]
        if let Some(job) = &self.wiki_write_job {
            self.wiki.request_stop_write = true;
            job.stop();
        }
        #[cfg(feature = "ai-workbench")]
        if let Some(cancel) = &self.pi_calibration_cancel {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// 外壳关窗前调用。
    pub(crate) fn shutdown(&mut self) {
        self.cancel_pi_tasks();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::management_samples;
    use crate::models::{SecurityLevel, VocabularyCategory, VocabularyEntry};

    /// 日常写作采用方案 A：开始栏只平铺九个入口，审校与输出各归其位；
    /// AI 专属入口按版本开关，菜单收纳项在工作区入口仍然可用。
    #[test]
    fn writing_toolbar_matches_compiled_edition() {
        use egui_kittest::kittest::Queryable;

        let mut app = management_samples::fixture();
        app.config.ribbon_tab = crate::models::RibbonTab::Home;
        let mut home =
            crate::test_support::harness_ui_state(|ui, app| app.draft_page().ribbon(ui), app);
        home.set_size(egui::vec2(2200.0, 400.0));
        home.run();

        let directly_present = [
            "撤销",
            "重做",
            "标题层级",
            "表格",
            "图片",
            "查找替换",
            "导出 PDF",
        ];
        for label in directly_present {
            assert_eq!(
                home.query_all_by_label_contains(label).count(),
                1,
                "开始栏应直接提供一次 {label}"
            );
        }
        assert_eq!(
            home.query_all_by_label_contains("智能写作").count(),
            usize::from(cfg!(feature = "ai-workbench")),
            "智能写作入口只随 AI 版出现，凑满九项"
        );
        for label in [
            "复制全文",
            "加粗",
            "楷体",
            "公文引用",
            "重新校验",
            "校验结果",
            "更多",
            "清空审校稿",
        ] {
            assert_eq!(
                home.query_all_by_label_contains(label).count(),
                0,
                "已收起的动作不再平铺或挂在下拉中：{label}"
            );
        }

        // 「审校」和「输出」保留各自入口，精简开始栏不缩减可用功能。
        let mut app = management_samples::fixture();
        app.config.ribbon_tab = crate::models::RibbonTab::Review;
        let mut review =
            crate::test_support::harness_ui_state(|ui, app| app.draft_page().ribbon(ui), app);
        review.set_size(egui::vec2(2200.0, 400.0));
        review.run();
        assert!(review.query_by_label_contains("重新校验").is_some());
        assert!(review.query_by_label_contains("校验结果").is_some());
        assert!(review.query_by_label_contains("查找替换").is_some());
        assert_eq!(
            review.query_by_label_contains("AI 文字复核").is_some(),
            cfg!(feature = "ai-workbench"),
            "AI 文字复核"
        );

        for (tab, labels) in [
            (
                crate::models::RibbonTab::Output,
                &["PDF", "Word", "打印…", "PDF 预览"][..],
            ),
            (crate::models::RibbonTab::Insert, &["公文引用"]),
            (crate::models::RibbonTab::Format, &["加粗", "楷体"]),
        ] {
            for label in labels {
                let mut app = management_samples::fixture();
                app.config.ribbon_tab = tab;
                let mut panel = crate::test_support::harness_ui_state(
                    |ui, app| app.draft_page().ribbon(ui),
                    app,
                );
                panel.set_size(egui::vec2(2200.0, 400.0));
                panel.run();
                let mut matches = panel.query_all_by_label_contains(label);
                assert!(matches.next().is_some(), "{tab:?} 分区应提供 {label}");
            }
        }
    }

    /// 显示开关集中在底部状态栏：倍率菜单带纸面行号与导航刻度开关，源码显示菜单管
    /// 目录、缩略图与编辑区行号。功能区不再保留重复的「显示」按钮；Markdown 模式
    /// 状态栏不显示倍率。
    #[test]
    fn status_bar_offers_display_entries_for_the_current_mode() {
        use crate::draft_page::PreviewMode;
        use egui_kittest::kittest::Queryable;

        let dir = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                crate::storage::set_test_config_dir(None);
            }
        }
        let _reset = Reset;

        // 1. 状态栏倍率菜单同时放缩放档位与纸面显示项
        let mut app = management_samples::fixture();
        app.docs[0].generated_markdown = "# 标题\n\n正文\n".into();
        app.docs[0].preview_mode = PreviewMode::Split;
        app.config.show_preview_navigator = true;
        let mut bar = crate::test_support::harness_ui_state(|ui, app| app.status_bar(ui), app);
        bar.set_size(egui::vec2(1200.0, 500.0));
        bar.run();
        bar.get_by_label("100%").click();
        bar.run();
        assert!(bar.query_by_label_contains("适应宽度").is_some());
        assert!(bar.query_by_label("纸面行号").is_some());
        assert!(bar.query_by_label("导航刻度").is_some());
        bar.get_by_label("导航刻度").click();
        bar.run();
        assert!(
            !bar.state().config.show_preview_navigator,
            "在状态栏菜单里取消导航刻度应立即写回 config"
        );

        bar.state_mut().docs[0].preview_mode = PreviewMode::Source;
        bar.run();
        assert!(bar.query_by_label_contains("100%").is_none());

        // 2. 功能区不再保留与状态栏重复的「显示」按钮
        let mut app = management_samples::fixture();
        app.config.ribbon_tab = crate::models::RibbonTab::Home;
        let mut ribbon =
            crate::test_support::harness_ui_state(|ui, app| app.draft_page().ribbon(ui), app);
        ribbon.set_size(egui::vec2(1600.0, 400.0));
        ribbon.run();
        assert!(
            ribbon.query_by_label("显示").is_none(),
            "功能区不应再保留「显示」按钮，显示开关只在底部状态栏"
        );
    }

    /// 分区卡的排布是主题无关的：锤子稿纸只换配色与纸面造型，不能另用一套
    /// 更紧的按钮内边距或更小的卡宽，否则同一窗宽下各主题的分区卡间距对不上。
    #[test]
    fn ribbon_tab_spacing_matches_across_themes() {
        use crate::models::{RibbonTab, ThemeName};
        use egui_kittest::kittest::Queryable;

        const LABELS: [&str; 6] = ["开始", "插入", "格式", "清洗", "审校", "输出"];
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                crate::theme::set_current(ThemeName::default());
            }
        }
        let _reset = Reset;

        let mut layouts = Vec::new();
        for name in [ThemeName::MoonWhite, ThemeName::Smartisan] {
            crate::theme::set_current(name);
            let mut app = management_samples::fixture();
            app.config.ribbon_tab = RibbonTab::Home;
            app.config.ribbon_collapsed = false;
            let mut ribbon = crate::test_support::harness_ui_state(
                |ui, app: &mut GongwenApp| app.draft_page().ribbon(ui),
                app,
            );
            crate::theme::configure_style(&ribbon.ctx);
            ribbon.set_size(egui::vec2(820.0, 300.0));
            ribbon.run();
            ribbon.run();
            layouts.push(LABELS.map(|label| ribbon.get_by_label(label).rect()));
        }

        let [base, smartisan] = layouts.as_slice() else {
            unreachable!("应渲染两套主题")
        };
        for (index, label) in LABELS.iter().enumerate().skip(1) {
            let base_gap = base[index].min.x - base[0].min.x;
            let smartisan_gap = smartisan[index].min.x - smartisan[0].min.x;
            assert!(
                (smartisan_gap - base_gap).abs() < 0.01,
                "「{label}」相对「开始」的横向偏移：锤子稿纸 {smartisan_gap}，月白 {base_gap}"
            );
        }
    }

    /// 窄窗下功能区不横向滚动：分组卡和命令各自把排不下的收进下箭头菜单。
    #[test]
    fn narrow_ribbon_folds_extra_tabs_and_commands_into_overflow_menus() {
        use crate::models::{RibbonTab, TemplateKind};
        use egui_kittest::kittest::Queryable;

        let mut app = management_samples::fixture();
        app.docs[0].draft.kind = TemplateKind::ResearchReport;
        app.docs[0].generated_markdown = "# 标题\n\n正文\n".into();
        app.config.ribbon_tab = RibbonTab::Output;
        app.config.ribbon_collapsed = false;
        let mut ribbon =
            crate::test_support::harness_ui_state(|ui, app| app.draft_page().ribbon(ui), app);
        crate::theme::configure_fonts(&ribbon.ctx, &crate::models::FontConfig::default());
        crate::theme::configure_style(&ribbon.ctx);
        ribbon.set_size(egui::vec2(600.0, 260.0));
        ribbon.run();
        ribbon.run();

        assert!(
            ribbon.query_by_label("更多功能区命令").is_some(),
            "窄窗下输出分区应把排不下的命令收进下箭头"
        );
        ribbon.get_by_label("更多功能区命令").click();
        ribbon.run();
        assert!(
            ribbon.query_by_label("PDF 预览").is_some()
                && ribbon.query_by_label("最近成品").is_some(),
            "下箭头菜单应列出被折叠的右侧命令"
        );
        ribbon.get_by_label("更多功能区命令").click();
        ribbon.run();

        assert!(
            ribbon.query_by_label("更多分区").is_some(),
            "窄窗下研报的七张分区卡应折叠一部分"
        );
        ribbon.get_by_label("更多分区").click();
        ribbon.run();
        assert!(
            ribbon.query_by_label("审校").is_some(),
            "下箭头菜单应列出未排下的分区卡"
        );
        ribbon.get_by_label("审校").click();
        ribbon.run();
        assert_eq!(
            ribbon.state().config.ribbon_tab,
            RibbonTab::Review,
            "从下箭头菜单选中的分区应真正切换过去"
        );
    }

    /// 构造一个单位候选池：`(取值, 上级)`，全称按上级递归拼接。
    fn pool(units: &[(&str, &str)]) -> Vec<SelectOption> {
        fn full(units: &[(&str, &str)], value: &str) -> String {
            match units.iter().find(|(name, _)| *name == value) {
                Some((name, parent)) if !parent.is_empty() => {
                    format!("{}{name}", full(units, parent))
                }
                _ => value.to_string(),
            }
        }
        units
            .iter()
            .map(|(value, parent)| SelectOption {
                value: (*value).to_string(),
                search_terms: String::new(),
                label: (*value).to_string(),
                full: full(units, value),
                parent: (*parent).to_string(),
                depth: 0,
            })
            .collect()
    }

    #[test]
    fn selection_follows_vocabulary_order_not_click_order() {
        let options = plain_options(&[
            "甲单位".to_string(),
            "乙单位".to_string(),
            "丙单位".to_string(),
        ]);
        let clicked = vec!["丙单位".to_string(), "甲单位".to_string()];
        assert_eq!(
            sort_by_vocabulary(clicked, &options),
            vec!["甲单位".to_string(), "丙单位".to_string()]
        );
    }

    #[test]
    fn unknown_units_keep_their_relative_order_at_the_end() {
        let options = plain_options(&["甲单位".to_string()]);
        let mixed = vec![
            "临时单位A".to_string(),
            "甲单位".to_string(),
            "临时单位B".to_string(),
        ];
        assert_eq!(
            sort_by_vocabulary(mixed, &options),
            vec![
                "甲单位".to_string(),
                "临时单位A".to_string(),
                "临时单位B".to_string()
            ]
        );
    }

    #[test]
    fn unit_options_indent_children_and_spell_out_top_level_units() {
        let pool = pool(&[
            ("中央网信办", ""),
            ("新闻舆论处", "中央网信办"),
            ("舆情组", "新闻舆论处"),
            ("中央宣传部", ""),
            ("网络信息处", "中央宣传部"),
        ]);
        let laid_out = layout_options(&pool, None)
            .into_iter()
            .map(|option| (option.depth, option.label))
            .collect::<Vec<_>>();
        assert_eq!(
            laid_out,
            [
                (0, "中央网信办".to_string()),
                (1, "新闻舆论处".to_string()),
                (2, "舆情组".to_string()),
                (0, "中央宣传部".to_string()),
                (1, "网络信息处".to_string()),
            ]
        );
    }

    #[test]
    fn narrowed_lists_reindent_against_the_units_that_remain() {
        let pool = pool(&[
            ("中央网信办", ""),
            ("新闻舆论处", "中央网信办"),
            ("舆情组", "新闻舆论处"),
        ]);
        // 只剩下级时，它自己排在顶层并显示全称，不会孤零零地缩进。
        let laid_out = layout_options(&pool, Some(&["舆情组".to_string()]));
        assert_eq!(laid_out.len(), 1);
        assert_eq!(laid_out[0].depth, 0);
        assert_eq!(laid_out[0].label, "中央网信办新闻舆论处舆情组");

        // 上级还在列表里时，跨过被过滤掉的中间层缩进一级。
        let laid_out = layout_options(
            &pool,
            Some(&["中央网信办".to_string(), "舆情组".to_string()]),
        )
        .into_iter()
        .map(|option| (option.depth, option.label))
        .collect::<Vec<_>>();
        assert_eq!(
            laid_out,
            [(0, "中央网信办".to_string()), (1, "舆情组".to_string())]
        );
    }

    #[test]
    fn vocabulary_tree_depth_uses_codes_with_duplicate_names() {
        let vocab = vec![
            VocabularyEntry {
                code: "00".into(),
                canonical: "甲厅".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "0001".into(),
                canonical: "办公室".into(),
                parent: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "000101".into(),
                canonical: "综合科".into(),
                parent: "0001".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "01".into(),
                canonical: "乙厅".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "0101".into(),
                canonical: "办公室".into(),
                parent: "01".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Person,
                canonical: "张三".into(),
                unit: "0101".into(),
                ..Default::default()
            },
        ];
        assert_eq!(vocabulary_depths(&vocab), [0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn manuscript_security_levels_use_distinct_colors() {
        let colors = SecurityLevel::ALL.map(security_level_color);
        for (index, color) in colors.iter().enumerate() {
            for other in colors.iter().skip(index + 1) {
                assert_ne!(color, other);
            }
        }
    }

    #[test]
    fn research_security_switch_does_not_keep_stale_secret_from_earlier_report() {
        let mut config = AppConfig::default();
        let mut draft = crate::models::DraftInput {
            kind: TemplateKind::ResearchReport,
            profile: config.profile(TemplateKind::ResearchReport),
            ..Default::default()
        };
        draft.research.security = "秘密".into();
        draft.research.security_years = "10年".into();
        // 先切到公文（按桥接规则公文密级会继承旧报告密级），随后用户在公文表单把密级改为「公开」
        draft.kind = TemplateKind::OfficialLetter;
        switch_template_profile(
            &mut config,
            &mut draft,
            "# 标题\n",
            TemplateKind::ResearchReport,
            true,
        );
        draft.profile.security_level = "公开".into();
        draft.profile.security_period.clear();
        // 再切回研究报告：应跟随当前公文「公开」，不带回旧报告的「秘密」
        draft.kind = TemplateKind::ResearchReport;
        switch_template_profile(
            &mut config,
            &mut draft,
            "# 标题\n",
            TemplateKind::OfficialLetter,
            true,
        );
        assert_eq!(draft.research.security, "公开");
        assert!(draft.research.security_years.is_empty());
    }

    #[test]
    fn merge_profile_keeps_phone_record_responsible_fields() {
        let mut config = AppConfig::default();
        let mut draft = crate::models::DraftInput {
            kind: TemplateKind::OfficialLetter,
            profile: config.profile(TemplateKind::OfficialLetter),
            ..Default::default()
        };
        draft.profile.responsible_unit = "办公室".into();
        draft.profile.contact_person = "张三".into();
        draft.profile.contact_phone = "010-12345678".into();
        let uncarried = kind_switch_uncarried_fields(
            &draft.profile,
            TemplateKind::OfficialLetter,
            TemplateKind::PhoneRecord,
        );
        assert!(
            !uncarried.contains(&"承办单位与联系信息"),
            "电话记录单本身使用承办与联系字段，不应误报不带入：{uncarried:?}"
        );
        draft.kind = TemplateKind::PhoneRecord;
        switch_template_profile(
            &mut config,
            &mut draft,
            "# 电话记录单\n\n正文\n",
            TemplateKind::OfficialLetter,
            true,
        );
        assert_eq!(draft.profile.responsible_unit, "办公室");
        assert_eq!(draft.profile.contact_person, "张三");
        assert_eq!(draft.profile.contact_phone, "010-12345678");
    }

    #[test]
    fn merge_profile_recomputes_approval_code_instead_of_letter_code() {
        let mut config = AppConfig::default();
        let entry = crate::models::VocabularyEntry {
            canonical: "某政办".into(),
            category: crate::models::VocabularyCategory::Unit,
            department_code: "X政函".into(),
            approval_department_code: "X政呈".into(),
            ..Default::default()
        };
        config.vocabulary.push(entry);
        let mut draft = crate::models::DraftInput {
            kind: TemplateKind::OfficialLetter,
            profile: config.profile(TemplateKind::OfficialLetter),
            ..Default::default()
        };
        draft.profile.issuing_unit = "某政办".into();
        draft.profile.department_code = "X政函".into();
        draft.kind = TemplateKind::RedHeadApproval;
        switch_template_profile(
            &mut config,
            &mut draft,
            "# 关于请示的标题\n",
            TemplateKind::OfficialLetter,
            true,
        );
        assert_eq!(
            draft.profile.department_code, "X政呈",
            "公函发函代字不能串入红头呈批件呈批代字，应按呈批代字规则重算"
        );
    }

    #[test]
    fn merge_profile_recomputes_minutes_code_on_switch_to_minutes() {
        let mut config = AppConfig::default();
        config.vocabulary.push(crate::models::VocabularyEntry {
            canonical: "某政办".into(),
            category: crate::models::VocabularyCategory::Unit,
            department_code: "X政函".into(),
            minutes_department_code: "X政纪".into(),
            ..Default::default()
        });
        let mut draft = crate::models::DraftInput {
            kind: TemplateKind::OfficialLetter,
            profile: config.profile(TemplateKind::OfficialLetter),
            ..Default::default()
        };
        draft.profile.issuing_unit = "某政办".into();
        draft.profile.department_code = "X政函".into();
        draft.profile.document_number = "7".into();
        draft.profile.document_year = "2025".into();

        let uncarried = kind_switch_uncarried_fields(
            &draft.profile,
            TemplateKind::OfficialLetter,
            TemplateKind::MeetingMinutes,
        );
        assert!(
            !uncarried.contains(&"发文代字"),
            "目标有纪要编号能力时重算纪要代字，不应报代字直接丢失：{uncarried:?}"
        );
        assert!(
            uncarried.contains(&"发文序号"),
            "序号不跨文种搬运，切到纪要仍未带入序号，应如实提示：{uncarried:?}"
        );

        draft.kind = TemplateKind::MeetingMinutes;
        switch_template_profile(
            &mut config,
            &mut draft,
            "# 纪要标题\n",
            TemplateKind::OfficialLetter,
            true,
        );
        assert_eq!(draft.profile.issuing_unit, "某政办");
        assert_eq!(
            draft.profile.department_code, "X政纪",
            "切到纪要应按发文单位重算纪要代字，不能保留函代字"
        );
        assert!(draft.profile.document_number.is_empty(), "序号不跨文种搬运");
        assert_eq!(draft.profile.document_year, "2025");

        let mut unnumbered_profile =
            crate::models::TemplateProfile::for_kind(TemplateKind::OfficialLetter);
        unnumbered_profile.department_code = "X政函".into();
        let to_phone = kind_switch_uncarried_fields(
            &unnumbered_profile,
            TemplateKind::OfficialLetter,
            TemplateKind::PhoneNotice,
        );
        assert!(to_phone.contains(&"发文代字"));
    }

    #[test]
    fn phone_record_time_defaults_on_switch_and_preserves_manual_value() {
        let mut config = AppConfig::default();
        let mut draft = DraftInput {
            kind: TemplateKind::PhoneRecord,
            ..Default::default()
        };
        switch_template_profile(
            &mut config,
            &mut draft,
            "",
            TemplateKind::OfficialLetter,
            true,
        );
        assert_eq!(
            draft.phone_record.call_time,
            crate::time_util::Local::now()
                .format("%Y年%-m月%-d日")
                .to_string()
        );
        draft.phone_record.call_time = "2025年11月25日 10:30".into();
        switch_template_profile(&mut config, &mut draft, "", TemplateKind::PhoneNotice, true);
        assert_eq!(draft.phone_record.call_time, "2025年11月25日 10:30");
    }

    #[test]
    fn switching_template_preserves_markdown_and_merges_filled_fields() {
        let mut config = AppConfig::default();
        let old_kind = TemplateKind::OfficialLetter;
        let new_kind = TemplateKind::PhoneNotice;

        let mut draft = DraftInput {
            kind: old_kind,
            profile: config.profile(old_kind),
            ..Default::default()
        };
        draft.profile.issuing_unit = "原函稿单位".into();
        draft.profile.recipient = "某主送单位".into();
        draft.profile.document_number = "7".into();
        draft.kind = new_kind;
        let markdown = "# 已有正文\n\n切换版式后不得清空。".to_string();

        switch_template_profile(&mut config, &mut draft, &markdown, old_kind, true);

        assert_eq!(markdown, "# 已有正文\n\n切换版式后不得清空。");
        assert_eq!(draft.profile.kind, new_kind);
        assert_eq!(
            draft.profile.issuing_unit, "原函稿单位",
            "发文单位非空应带入新文种"
        );
        assert_eq!(
            draft.profile.recipient, "某主送单位",
            "主送单位非空应带入新文种"
        );
        assert!(
            draft.profile.document_number.is_empty(),
            "序号不应从公函搬到不设函号的电话通知"
        );
        assert_eq!(
            config.profile(old_kind).issuing_unit,
            "原函稿单位",
            "切换后仍应保存原模板的版式配置"
        );

        // 明确选择「套用目标文种默认套版」时才不保留当前非空字段
        draft.profile.issuing_unit = "后来手改的单位".into();
        draft.kind = TemplateKind::OfficialLetter;
        switch_template_profile(&mut config, &mut draft, &markdown, new_kind, false);
        assert_eq!(
            draft.profile.issuing_unit,
            config.profile(TemplateKind::OfficialLetter).issuing_unit,
            "preserve_filled=false 时应取目标文种套版"
        );
    }

    /// 还有 Pi 任务在跑时，即使正文没改，关标签也要先确认——关闭会停掉这一轮。
    #[test]
    #[cfg(feature = "ai-workbench")]
    fn closing_a_running_tab_asks_before_it_stops_the_task() {
        let mut app = management_samples::fixture();
        let key = app.docs[0].key;
        app.tabs = vec![TabRef::Doc(key)];
        app.active_tab = 0;
        let turn = app.docs[0].ai_panel.push_turn(
            "智能写作（Pi）".into(),
            "改一下正文。".into(),
            Vec::new(),
            None,
        );
        app.docs[0].ai_panel.turn_mut(turn).unwrap().state = crate::ai_panel::TurnState::Streaming;
        assert!(!app.docs[0].is_dirty(), "正文没改也要确认");
        app.request_close_tab(0);
        assert_eq!(app.close_confirm, Some(key));
        assert!(app.close_confirm_running);
        assert_eq!(app.tabs.len(), 1, "确认之前不能关");
    }

    /// 没有任务、正文也没改时维持原行为：不弹确认，直接关。
    #[test]
    fn closing_an_idle_tab_keeps_closing_without_confirmation() {
        let mut app = management_samples::fixture();
        let key = app.docs[0].key;
        app.tabs = vec![TabRef::Doc(key), TabRef::Page(NavPage::Manuscript)];
        app.active_tab = 0;
        app.close_confirm_running = true;
        app.request_close_tab(0);
        assert!(app.close_confirm.is_none());
        assert!(!app.close_confirm_running);
    }

    /// 确认关闭前先把这一轮停掉：取消标志置位、在途回执作废、忙碌释放。
    #[test]
    #[cfg(feature = "ai-workbench")]
    fn closing_a_running_tab_stops_the_pi_task_before_it_disappears() {
        let mut app = management_samples::fixture();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        app.docs[0].ai_panel.cancel = Some(cancel.clone());
        app.docs[0].ai_panel.pi_bridge =
            Some(std::sync::Arc::new(crate::pi_agent::PiBridge::default()));
        app.docs[0].ai_panel.pi_ask = None;
        app.docs[0].busy = true;
        app.docs[0].job_seq = 4;
        app.stop_doc_tasks(0);
        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!app.docs[0].busy);
        assert_eq!(app.docs[0].job_seq, 5, "在途回执要作废");
        assert!(app.docs[0].ai_panel.cancel.is_none());
        assert!(app.docs[0].ai_panel.pi_bridge.is_none());
    }
}

#[cfg(test)]
mod management_samples;
#[cfg(test)]
mod toc_marker_ui_tests;
#[cfg(test)]
pub(crate) use management_samples::fixture as ui_fixture;

#[cfg(test)]
mod marker_menu_tests {
    use super::*;
    use crate::models::{RibbonTab, TemplateKind};
    use egui_kittest::kittest::Queryable;

    #[test]
    fn insert_and_research_menus_keep_appendix_and_attachment_markers() {
        for kind in [TemplateKind::OfficialLetter, TemplateKind::ResearchReport] {
            let mut app = management_samples::fixture();
            app.docs[0].draft.kind = kind;
            app.docs[0].draft.profile = app.config.profile(kind);
            app.config.ribbon_tab = RibbonTab::Insert;
            let mut panel = crate::test_support::harness_ui_state(
                |ui, app: &mut GongwenApp| app.draft_page().ribbon(ui),
                app,
            );
            panel.set_size(egui::vec2(2200.0, 400.0));
            panel.run();
            for label in ["正文标记", "附件标记", "附录标记"] {
                assert!(
                    panel.query_all_by_label_contains(label).count() > 0,
                    "{kind:?} 插入分区应提供 {label}"
                );
            }
            let toc_visible = panel.query_all_by_label_contains("目录标记").count() > 0;
            assert_eq!(
                toc_visible,
                kind == TemplateKind::ResearchReport,
                "{kind:?} 插入分区目录标记只应给研究报告"
            );
            if kind == TemplateKind::ResearchReport {
                let mut app = management_samples::fixture();
                app.docs[0].draft.kind = kind;
                app.docs[0].draft.profile = app.config.profile(kind);
                app.config.ribbon_tab = RibbonTab::Research;
                let mut panel = crate::test_support::harness_ui_state(
                    |ui, app: &mut GongwenApp| app.draft_page().ribbon(ui),
                    app,
                );
                panel.set_size(egui::vec2(2200.0, 400.0));
                panel.run();
                panel.get_by_label_contains("区段标记").click();
                panel.run();
                for label in ["目录", "附录", "附件"] {
                    assert!(
                        panel.query_all_by_label_contains(label).count() > 0,
                        "研报区段标记菜单应提供 {label}"
                    );
                }
            }
        }
    }
}
