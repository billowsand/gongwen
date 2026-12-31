//! 标签、导航与文档/PDF 的打开、切换与关闭管理。
//!
//! 由 src/app.rs 拆分而来：本文件是模块 `app::tabs`，与其它子模块共享
//! `app` 根模块的私有可见性（`GongwenApp` 结构体与根模块常量仍在 app.rs 中）。

use crate::app::export_flow::{
    AfterExportAction, DestinationOffer, ExportRequest, FlowOutcome, SealOffer,
};
use crate::app::{DraftAction, GongwenApp, open_in_os, reveal_in_os};
use crate::draft_page::{DocKey, DraftPage, DraftSession, ExportKind};
use crate::export::pipeline::policy::{RiskFlags, Sensitivity};
use crate::export::pipeline::seal::SealMode;
use crate::models::ManuscriptStatus;
use crate::pdf_viewer::{PdfAction as PdfViewerAction, PdfKey, PdfSession};
use crate::theme;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 导航行上的常驻页面。起草不在其中——它由打开的稿件派生成标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavPage {
    Manuscript,
    IssueLedger,
    #[cfg(feature = "task-assistant")]
    TaskAssistant,
    Vocabulary,
    Proofread,
    Lexicon,
    ImeTable,
    #[cfg(feature = "ai-workbench")]
    AiPrompts,
    #[cfg(feature = "ai-workbench")]
    Knowledge,
    #[cfg(feature = "ai-workbench")]
    Wiki,
    Settings,
}

/// 标签栏上的一格：一篇打开的稿件，或一个导航页。稿件和导航页共用同一条
/// 标签栏——看设置不必丢掉稿件上下文，关掉设置就回到稿子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabRef {
    Doc(DocKey),
    Page(NavPage),
    Pdf(PdfKey),
    DraftPdf(DocKey),
    /// 工作计划标签页：值为稿件壳 id（路线图 / 周工作计划）。
    Plan(i64),
}

impl NavPage {
    /// 写进稿件库的稳定标识，用于会话恢复。改名会让旧记录失配，别改。
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Manuscript => "manuscript",
            Self::IssueLedger => "issue_ledger",
            #[cfg(feature = "task-assistant")]
            Self::TaskAssistant => "task_assistant",
            Self::Vocabulary => "vocabulary",
            Self::Proofread => "proofread",
            Self::Lexicon => "lexicon",
            Self::ImeTable => "ime_table",
            #[cfg(feature = "ai-workbench")]
            Self::AiPrompts => "ai_prompts",
            #[cfg(feature = "ai-workbench")]
            Self::Knowledge => "knowledge",
            #[cfg(feature = "ai-workbench")]
            Self::Wiki => "wiki",
            Self::Settings => "settings",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        match key {
            "manuscript" => Some(Self::Manuscript),
            "issue_ledger" => Some(Self::IssueLedger),
            #[cfg(feature = "task-assistant")]
            "task_assistant" => Some(Self::TaskAssistant),
            "vocabulary" => Some(Self::Vocabulary),
            "proofread" => Some(Self::Proofread),
            "lexicon" => Some(Self::Lexicon),
            "ime_table" => Some(Self::ImeTable),
            #[cfg(feature = "ai-workbench")]
            "ai_prompts" => Some(Self::AiPrompts),
            #[cfg(feature = "ai-workbench")]
            "knowledge" => Some(Self::Knowledge),
            #[cfg(feature = "ai-workbench")]
            "wiki" => Some(Self::Wiki),
            "settings" => Some(Self::Settings),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Manuscript => "稿件管理",
            Self::IssueLedger => "发文登记簿",
            #[cfg(feature = "task-assistant")]
            Self::TaskAssistant => "任务助手",
            Self::Vocabulary => "标准词库",
            Self::Proofread => "校对词表",
            Self::Lexicon => "公文词表",
            Self::ImeTable => "输入法词表",
            #[cfg(feature = "ai-workbench")]
            Self::AiPrompts => "AI 管理",
            #[cfg(feature = "ai-workbench")]
            Self::Knowledge => "资料库",
            #[cfg(feature = "ai-workbench")]
            Self::Wiki => "知识库",
            Self::Settings => "设置",
        }
    }

    pub(crate) fn icon(self) -> theme::Icon {
        match self {
            Self::Manuscript => theme::Icon::Files,
            Self::IssueLedger => theme::Icon::ListOrdered,
            #[cfg(feature = "task-assistant")]
            Self::TaskAssistant => theme::Icon::ListTodo,
            Self::Vocabulary => theme::Icon::BookUser,
            Self::Proofread => theme::Icon::SpellCheck,
            Self::Lexicon => theme::Icon::WholeWord,
            Self::ImeTable => theme::Icon::Keyboard,
            #[cfg(feature = "ai-workbench")]
            Self::AiPrompts => theme::Icon::Bot,
            #[cfg(feature = "ai-workbench")]
            Self::Knowledge => theme::Icon::Library,
            #[cfg(feature = "ai-workbench")]
            Self::Wiki => theme::Icon::BookOpenText,
            Self::Settings => theme::Icon::Settings,
        }
    }
}

impl GongwenApp {
    /// 当前标签是不是稿件。
    pub(crate) fn showing_doc(&self) -> bool {
        matches!(self.tabs.get(self.active_tab), Some(TabRef::Doc(_)))
    }

    pub(crate) fn doc_index_of_key(&self, key: DocKey) -> Option<usize> {
        self.docs.iter().position(|doc| doc.key == key)
    }

    /// 按 key 取稿件标题；稿件已不在时返回空串，供确认框文案用。
    pub(crate) fn doc_title_of_key(&self, key: DocKey) -> String {
        self.doc_index_of_key(key)
            .map(|index| self.docs[index].title())
            .unwrap_or_default()
    }

    /// 按稿件库 ID 找到已打开的稿件，不切换标签。
    pub(crate) fn doc_index_of_manuscript(&self, id: i64) -> Option<usize> {
        self.docs
            .iter()
            .position(|doc| doc.manuscript_id == Some(id))
    }

    pub(crate) fn pdf_index_of_key(&self, key: PdfKey) -> Option<usize> {
        self.pdfs.iter().position(|pdf| pdf.key == key)
    }

    /// 切到某一格标签。稿件标签同时把 `active_doc` 指过去。
    pub(crate) fn activate_tab(&mut self, tab: usize) {
        let Some(&item) = self.tabs.get(tab) else {
            return;
        };
        // 切走之前把改动写回是自动保存的职责，但绝不在 UI 线程同步写库：
        // 只挂起请求，同帧稍后由 `autosave_tick` 交给后台 worker 落库。
        if tab != self.active_tab {
            self.manuscript_row_click = None;
            self.autosave_requested = true;
        }
        self.active_tab = tab;
        if let TabRef::Doc(key) = item
            && let Some(index) = self.doc_index_of_key(key)
        {
            self.active_doc = index;
        }
    }

    /// 切到某一篇稿件（按 `docs` 下标）。
    pub(crate) fn activate_doc(&mut self, index: usize) {
        let Some(key) = self.docs.get(index).map(|doc| doc.key) else {
            return;
        };
        if let Some(tab) = self.tabs.iter().position(|item| *item == TabRef::Doc(key)) {
            self.activate_tab(tab);
        }
    }

    /// 新开一个稿件标签并切过去。
    pub(crate) fn open_doc(&mut self, mut session: DraftSession) {
        session.key = self.next_doc_key;
        self.next_doc_key += 1;
        let key = session.key;
        self.docs.push(session);
        self.tabs.push(TabRef::Doc(key));
        self.activate_tab(self.tabs.len() - 1);
        self.draft_page().revalidate();
        self.remember_session();
    }

    /// 打开导航页。同一个页面不重复开，已经在就切过去。
    pub(crate) fn open_page(&mut self, page: NavPage) {
        match self
            .tabs
            .iter()
            .position(|item| *item == TabRef::Page(page))
        {
            Some(tab) => self.activate_tab(tab),
            None => {
                self.tabs.push(TabRef::Page(page));
                self.activate_tab(self.tabs.len() - 1);
                self.remember_session();
            }
        }
    }

    /// 在应用内打开 PDF。同一路径已经开着时只切换标签，不重复占用纹理。
    pub(crate) fn open_pdf(&mut self, path: PathBuf, title: Option<String>) {
        self.open_pdf_with_hints(path, title, crate::print::PrintHints::default());
    }

    /// 打开 PDF，并带上调用方知道的打印提示（稿件按双面排、送批材料合并件）。
    /// 同一路径已经开着时把提示更新上去，不重复开标签。
    pub(crate) fn open_pdf_with_hints(
        &mut self,
        path: PathBuf,
        title: Option<String>,
        hints: crate::print::PrintHints,
    ) {
        if let Some(index) = self
            .pdfs
            .iter()
            .position(|pdf| !pdf.is_memory() && pdf.path() == path)
        {
            // 不带提示的再次打开（如送批材料面板里「打开文件」）不能把已知的提示抹掉。
            if hints != crate::print::PrintHints::default() {
                self.pdfs[index].set_print_hints(hints);
            }
            if let Some(tab) = self
                .tabs
                .iter()
                .position(|item| *item == TabRef::Pdf(self.pdfs[index].key))
            {
                self.activate_tab(tab);
            }
            return;
        }
        let key = self.next_pdf_key;
        self.next_pdf_key += 1;
        let mut session = PdfSession::new(key, path, title, self.sender.clone());
        session.set_print_hints(hints);
        self.pdfs.push(session);
        self.tabs.push(TabRef::Pdf(key));
        self.activate_tab(self.tabs.len() - 1);
    }

    /// 内存 PDF 预览（附件、汇编、打印预览等），不写临时文件；`sensitivity` 由业务来源显式给出，
    /// 供查看器「另存并系统打开」走统一导出策略使用。
    pub(crate) fn open_pdf_memory(
        &mut self,
        id: i64,
        title: String,
        bytes: Vec<u8>,
        sensitivity: Sensitivity,
    ) {
        let identity = PathBuf::from(format!("attachment-{id}"));
        if let Some(pdf) = self
            .pdfs
            .iter_mut()
            .find(|pdf| pdf.is_memory() && pdf.path() == identity)
        {
            pdf.set_export_sensitivity(sensitivity);
            if let Some(tab) = self
                .tabs
                .iter()
                .position(|tab| *tab == TabRef::Pdf(pdf.key))
            {
                self.activate_tab(tab);
                return;
            }
        }
        let key = self.next_pdf_key;
        self.next_pdf_key += 1;
        let mut session = PdfSession::from_memory(key, identity, title, bytes, self.sender.clone());
        session.set_export_sensitivity(sensitivity);
        self.pdfs.push(session);
        self.tabs.push(TabRef::Pdf(key));
        self.activate_tab(self.tabs.len() - 1);
    }

    /// 用内存中的明文 PDF 字节新开一个预览标签（不复用旧标签，避免导出后预览到上一版），
    /// 并附带打印提示。用于刚导出的加密/明文 PDF 免密码免读盘预览。
    pub(crate) fn open_pdf_fresh_memory(
        &mut self,
        title: String,
        bytes: Vec<u8>,
        hints: crate::print::PrintHints,
        identity_tag: &str,
        sensitivity: Sensitivity,
    ) {
        let key = self.next_pdf_key;
        self.next_pdf_key += 1;
        let identity = PathBuf::from(format!("{identity_tag}-{key}"));
        let mut session = PdfSession::from_memory(key, identity, title, bytes, self.sender.clone());
        session.set_print_hints(hints);
        session.set_export_sensitivity(sensitivity);
        self.pdfs.push(session);
        self.tabs.push(TabRef::Pdf(key));
        self.activate_tab(self.tabs.len() - 1);
    }

    /// 打开刚导出的 PDF。同一路径已经开着时先关掉旧标签再重开：「覆盖同名」策略下
    /// 新文件就写在原处，旧标签里还是上一版的页面。
    pub(crate) fn reopen_exported_pdf(&mut self, path: PathBuf, hints: crate::print::PrintHints) {
        if let Some(tab) = self.tabs.iter().position(|item| {
            matches!(item, TabRef::Pdf(key)
                if self.pdfs.iter().any(|pdf| pdf.key == *key && !pdf.is_memory() && pdf.path() == path))
        }) {
            self.close_tab(tab);
        }
        self.open_pdf_with_hints(path, None, hints);
    }

    pub(crate) fn pdf_ui(&mut self, key: PdfKey, ui: &mut egui::Ui) {
        let Some(index) = self.pdf_index_of_key(key) else {
            ui.centered_and_justified(|ui| {
                ui.label("这个 PDF 标签已经关闭。");
            });
            return;
        };
        let ctx = ui.ctx().clone();
        let actions = self.pdfs[index].ui(ui);
        self.apply_pdf_actions(actions, &ctx);
    }

    pub(crate) fn apply_pdf_actions(&mut self, actions: Vec<PdfViewerAction>, ctx: &egui::Context) {
        for action in actions {
            match action {
                PdfViewerAction::OpenExternal(path) => {
                    self.open_export_risk_confirm(
                        format!("用系统程序打开 PDF：{}", path.display()),
                        RiskFlags::EXTERNAL_OPEN,
                        move |app| {
                            app.status = match open_in_os(&path) {
                                Ok(()) => format!("已用系统程序打开 {}。", path.display()),
                                Err(error) => format!("打开 PDF 失败：{error}"),
                            };
                        },
                    );
                }
                PdfViewerAction::Reveal(path) => match reveal_in_os(&path) {
                    Ok(()) => self.status = format!("已定位 {}。", path.display()),
                    Err(error) => self.status = format!("定位 PDF 失败：{error}"),
                },
                PdfViewerAction::Print(request) => self.open_print_dialog(request, ctx),
                PdfViewerAction::PrintConfirmed(request) => {
                    self.open_print_dialog_confirmed(request, ctx)
                }
                PdfViewerAction::ReleaseMemory {
                    bytes,
                    request,
                    print,
                } => {
                    if print {
                        self.open_print_dialog(*request, ctx);
                        continue;
                    }
                    let name = crate::export::safe_filename(&request.title);
                    let name = if name.to_ascii_lowercase().ends_with(".pdf") {
                        name
                    } else {
                        format!("{name}.pdf")
                    };
                    // 密级由打开预览的业务来源写入 PdfSession；找不到标签时保守按涉密处理。
                    let sensitivity = self
                        .pdfs
                        .iter()
                        .find(|pdf| Some(pdf.key) == request.pdf_key && pdf.is_memory())
                        .map(PdfSession::export_sensitivity)
                        .unwrap_or(Sensitivity::Classified);
                    // 默认档由 PolicyEngine 按密级与 D4/D5 统一裁决。
                    // 大小写不敏感地去掉 .pdf 后缀（避免「报告.PDF」变成「报告.PDF.pdf」）。
                    let stem = pdf_attachment_stem(&name);
                    let export_title = request.title.clone();
                    let mut request = ExportRequest::new(
                        "另存 PDF 附件",
                        format!("另存并系统打开 PDF 附件：{export_title}"),
                        sensitivity,
                        stem,
                    )
                    .with_memory_job(move |_, _| Ok(vec![(name, bytes.to_vec())]));
                    request.native_ext = "pdf";
                    request.expected_single = true;
                    self.open_export_request_with(
                        ctx,
                        request,
                        SealOffer::Auto {
                            allow_native: true,
                            allow_archive7z: true,
                        },
                        AfterExportAction::OpenExternal,
                        move |app, outcome| {
                            let Some(path) = outcome.files.first().cloned() else {
                                return;
                            };
                            // 用户选了密码 7z 封装时 path 是 .7z 而不是 .pdf：不能当 PDF 直接系统打开。
                            if path
                                .extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("7z"))
                            {
                                app.status = match reveal_in_os(&path) {
                                    Ok(()) => format!(
                                        "PDF 附件已导出为加密 7z 包（{}），已定位文件；请解压后用密码打开。",
                                        path.display()
                                    ),
                                    Err(error) => format!(
                                        "PDF 附件已导出为加密 7z 包（{}），请手动解压打开（定位失败：{error}）。",
                                        path.display()
                                    ),
                                };
                                return;
                            }
                            if !outcome.is_encrypted || outcome.external_open_confirmed {
                                let encrypted_note = if outcome.is_encrypted {
                                    "（如提示密码请输入导出密码）"
                                } else {
                                    ""
                                };
                                app.status = match open_in_os(&path) {
                                    Ok(()) => {
                                        format!("已保存 PDF 附件并用系统程序打开。{encrypted_note}")
                                    }
                                    Err(error) => format!("PDF 已保存，但系统打开失败：{error}"),
                                };
                            } else {
                                // 防御性兜底：正常流程在向导 Risk 页已确认外部打开，不会走到这里。
                                app.open_export_risk_confirm(
                                    format!("用系统程序打开 PDF 附件：{}", path.display()),
                                    RiskFlags::EXTERNAL_OPEN,
                                    move |app| {
                                        app.status = match open_in_os(&path) {
                                            Ok(()) => "已保存 PDF 附件并用系统程序打开。".into(),
                                            Err(error) => {
                                                format!("PDF 已保存，但系统打开失败：{error}")
                                            }
                                        };
                                    },
                                );
                            }
                        },
                    );
                }
            }
        }
    }

    /// 同一篇稿件不重复打开：已经开着就切过去。
    pub(crate) fn focus_manuscript(&mut self, id: i64) -> bool {
        match self.doc_index_of_manuscript(id) {
            Some(index) => {
                self.activate_doc(index);
                true
            }
            None => false,
        }
    }

    /// 刷新某篇的“最新已提交版本”基线。打开稿件、保存、提交版本、载入版本
    /// 之后都要刷一次，否则标签上的空心圈会停在旧结论上。
    pub(crate) fn refresh_committed_baseline(&mut self, index: usize) {
        let Some(id) = self.docs.get(index).and_then(|doc| doc.manuscript_id) else {
            if let Some(doc) = self.docs.get_mut(index) {
                doc.set_committed_baseline(None);
            }
            return;
        };
        let latest = self
            .manuscript_store
            .as_ref()
            .and_then(|store| store.latest_manuscript_content(id).ok())
            .flatten()
            .map(|(json, content, _)| (json, content));
        if let Some(doc) = self.docs.get_mut(index) {
            doc.set_committed_baseline(latest);
        }
    }

    /// 稿件的生命周期状态在别处改过之后，把已打开的标签同步过来：
    /// 发布/归档会让标签转只读，退回草稿会让它重新可编辑。
    pub(crate) fn sync_record_status(&mut self, id: i64) {
        let status = self
            .manuscript_store
            .as_ref()
            .and_then(|store| store.manuscript_brief(id).ok())
            .flatten()
            .map(|record| record.status);
        let Some(status) = status else {
            return;
        };
        for doc in self.docs.iter_mut().filter(|d| d.manuscript_id == Some(id)) {
            doc.record_status = status;
        }
    }

    /// 稿件在管理页被删除后，已打开的标签转为可另存的独立草稿。
    /// 断开关联而不是关掉标签：内容还在，用户可以另存为新稿。
    pub(crate) fn detach_docs_of(&mut self, id: i64) {
        for doc in self.docs.iter_mut().filter(|d| d.manuscript_id == Some(id)) {
            doc.manuscript_id = None;
            doc.record_status = ManuscriptStatus::Draft;
            doc.loaded_version = None;
            doc.saved_baseline = None;
            doc.committed_baseline = None;
        }
    }

    /// 全局任务或任意一篇稿件的任务在跑。
    pub(crate) fn any_busy(&self) -> bool {
        if self.export_flow_busy() {
            return true;
        }
        #[cfg(feature = "ai-workbench")]
        let ai_busy = {
            self.busy
                || self.knowledge_busy
                || self.task_ui.extraction_busy
                || self.task_fill_rx.is_some()
                || self.wiki_frame_rx.is_some()
                || self.wiki_write_rx.is_some()
                || !self.task_auto_queue.is_empty()
        };
        #[cfg(not(feature = "ai-workbench"))]
        let ai_busy = false;
        ai_busy
            || !self.import_sessions.is_empty()
            || self.print_jobs_in_flight > 0
            || self.lexicon_busy
            || self.vocabulary_export_busy
            || self.backup_busy
            || self.backup_restore_running
            || self.docs.iter().any(|doc| doc.busy || doc.in_flight > 0)
            || self.pdfs.iter().any(PdfSession::busy)
            || self.draft_pdf_is_compiling()
            || self.manuscript_pdf_export_busy
            || self.disposal_forms_busy()
            || self.manuscript_package_export_busy
            || self.manuscript_attachment_busy
            || self.manuscript_import_busy
            || self.package_staging_busy
            || self.document_import_busy
            || self.import_preparation.is_some()
            || self.send_package_exporting()
    }

    /// 当前标签是稿件时返回它；停在导航页时为 None。
    pub(crate) fn active_doc_ref(&self) -> Option<&DraftSession> {
        self.docs.get(self.active_doc)
    }

    pub(crate) fn doc(&self) -> &DraftSession {
        &self.docs[self.active_doc]
    }

    pub(crate) fn doc_mut(&mut self) -> &mut DraftSession {
        &mut self.docs[self.active_doc]
    }

    /// 借出当前会话与它需要的应用级资源，组成起草页这一帧的执行上下文。
    /// 各字段是**互不相交**的可变借用，所以能同时借出而不冲突。
    pub(crate) fn draft_page(&mut self) -> DraftPage<'_> {
        self.draft_page_at(self.active_doc)
    }

    pub(crate) fn draft_page_at(&mut self, index: usize) -> DraftPage<'_> {
        DraftPage {
            doc: &mut self.docs[index],
            config: &mut self.config,
            store: self.manuscript_store.as_mut(),
            sender: &self.sender,
            status: &mut self.status,
            version_switch: &mut self.version_switch,
            revert_confirm: &mut self.revert_confirm,
            actions: &mut self.draft_actions,
            export_links: &mut self.export_links,
            metrics: &mut self.metrics,
        }
    }

    /// 帧末执行起草页回传的动作。
    pub(crate) fn apply_draft_actions(&mut self, ctx: &egui::Context) {
        for action in std::mem::take(&mut self.draft_actions) {
            match action {
                DraftAction::SaveToLibrary => self.save_to_manuscript_library_with_ctx(ctx),
                DraftAction::PreviewPdf(key) => self.start_draft_pdf(key, ctx, false),
                DraftAction::OpenSendPackage(id) => self.open_send_package(id),
                DraftAction::OpenManuscript(id) => self.open_in_editor(id),
                DraftAction::OpenIssueLedger => self.open_issue_ledger_for_active_draft(),
                DraftAction::OpenVersionCommit(scope) => self.open_version_commit(scope),
                #[cfg(feature = "ai-workbench")]
                DraftAction::OpenStyleSettings => {
                    self.ai_section = super::AiSection::Styles;
                    self.open_page(NavPage::AiPrompts);
                }
                DraftAction::RevertToDraft(id) => {
                    self.transition_status(id, ManuscriptStatus::Draft);
                    self.sync_record_status(id);
                }
                DraftAction::LoadManuscriptVersion {
                    manuscript_id,
                    version_number,
                } => self.load_manuscript_version(manuscript_id, version_number),
                DraftAction::Persist => self.persist(),
                DraftAction::OpenDraftExport {
                    key,
                    selection,
                    open,
                } => {
                    self.open_draft_export(ctx, key, selection, open);
                }
                DraftAction::OpenRedlineExport {
                    key,
                    doc,
                    input,
                    formats,
                } => {
                    self.open_redline_export(ctx, key, *doc, *input, formats);
                }
                DraftAction::CopyFile { path } => {
                    let wake = ctx.clone();
                    self.open_export_risk_confirm(
                        "复制导出文件到系统剪贴板",
                        RiskFlags::CLIPBOARD,
                        move |app| app.start_file_copy(path, wake),
                    );
                }

                DraftAction::ImportDocument { key } => {
                    let ctx = ctx.clone();
                    self.request_file(crate::doc_import::file_dialog_spec(), move |app, path| {
                        let Some(path) = path else {
                            return;
                        };
                        app.start_draft_document_import(key, path, &ctx);
                    });
                }
                #[cfg(feature = "ai-workbench")]
                DraftAction::ImportWritingSources { key, role } => {
                    let ctx = ctx.clone();
                    self.request_files(
                        crate::doc_import::knowledge_files_spec(),
                        move |app, paths| {
                            let Some(paths) = paths else { return };
                            let Some(index) = app.doc_index_of_key(key) else {
                                return;
                            };
                            if app.docs[index].read_only()
                                || app.docs[index].busy
                                || app.docs[index].writing.running
                            {
                                app.status = "当前稿件只读或已有任务进行中，请稍后导入材料".into();
                                return;
                            }
                            app.docs[index].writing.import_files(paths, role, ctx);
                            app.docs[index].busy = true;
                        },
                    );
                }
                #[cfg(feature = "ai-workbench")]
                DraftAction::ExportWritingArtifact { key, name, text } => {
                    // 写作成果按所属稿件实际生效的密级走（研究报告看 research.security）。
                    let marking = self
                        .doc_index_of_key(key)
                        .map(|index| self.docs[index].draft.security_marking().0.to_owned());
                    let sensitivity = marking
                        .as_deref()
                        .map_or(Sensitivity::Classified, |m| Sensitivity::from_markings([m]));
                    let file_name = if name.ends_with(".md") {
                        name.clone()
                    } else {
                        format!("{name}.md")
                    };
                    let stem = file_name.trim_end_matches(".md").to_owned();
                    let mut request = ExportRequest::new(
                        "导出写作成果",
                        "导出写作成果 Markdown",
                        sensitivity,
                        stem,
                    )
                    .with_memory_job(move |_, _| Ok(vec![(file_name, text.into_bytes())]));
                    request.native_ext = "md";
                    request.expected_single = true;
                    self.open_export_request_with(
                        ctx,
                        request,
                        SealOffer::Auto {
                            allow_native: true,
                            allow_archive7z: true,
                        },
                        AfterExportAction::None,
                        |_, _| {},
                    );
                }
                DraftAction::InsertImages { key } => {
                    self.request_files(crate::images::pick_files_spec(), move |app, files| {
                        let Some(files) = files else {
                            return;
                        };
                        if let Some(index) = app.doc_index_of_key(key) {
                            app.draft_page_at(index).open_image_insert_dialog(&files);
                        }
                    });
                }
                DraftAction::ImportImagesWithOptions { key, items } => {
                    self.start_draft_image_import(key, items, ctx);
                }
                DraftAction::SaveExportCopy { key, kind, name } => {
                    self.open_draft_save_copy(ctx, key, kind, name);
                }
                DraftAction::ImportBibliography { key } => {
                    self.request_file(
                        super::file_dialog::FileDialogSpec::pick_file().filter("BibTeX", &["bib"]),
                        move |app, path| {
                            let Some(path) = path else {
                                return;
                            };
                            let Some(index) = app.doc_index_of_key(key) else {
                                return;
                            };
                            app.draft_page_at(index)
                                .import_bibliography_from(path, false);
                        },
                    );
                }
            }
        }
    }

    /// 统一补齐 ExportRequest 的封装与导出后动作字段并打开会话。
    fn open_export_request_with(
        &mut self,
        ctx: &egui::Context,
        mut request: ExportRequest,
        seal_offer: SealOffer,
        after: AfterExportAction,
        on_done: impl FnOnce(&mut GongwenApp, &FlowOutcome) + Send + 'static,
    ) {
        request.seal_offer = seal_offer;
        request.after = after;
        request.on_done = Some(Box::new(on_done));
        self.open_export_session(ctx, request);
    }

    /// 起草页定稿多格式导出：走统一导出会话，介质与本机共用同一套内存产物。
    pub(crate) fn open_draft_export(
        &mut self,
        ctx: &egui::Context,
        key: DocKey,
        selection: crate::models::ExportSelection,
        open: Option<ExportKind>,
    ) {
        let Some(index) = self.doc_index_of_key(key) else {
            self.status = "稿件已关闭，已取消导出。".into();
            return;
        };
        if self.docs[index].busy
            || self.docs[index].generated_markdown.trim().is_empty()
            || !selection.any()
        {
            self.status = "当前稿件没有可导出的内容或格式。".into();
            return;
        }
        let input = self.docs[index].draft.clone();
        let markdown = self.docs[index].generated_markdown.clone();
        let sensitivity = Sensitivity::from_markings([input.security_marking().0]);
        let title = crate::export::document_title(&input, &markdown);
        // 7z 文件名用带文种前缀的文稿目录名（如「公文-标题」），避免纯标题同名跨文种互相覆盖，
        // 并与本机文稿目录命名一致；包内条目本身仍保留文稿目录层级。
        let archive_stem = crate::export::document_stem_prefix(&input, &title);
        let mut config = self.config.clone();
        if self.docs[index].record_status == ManuscriptStatus::Archived {
            config.vocabulary.clear();
        }
        let default_dir = PathBuf::from(&self.config.output_dir);
        let after = match open {
            None => AfterExportAction::None,
            Some(ExportKind::Pdf) => AfterExportAction::OpenInAppMemory,
            Some(ExportKind::Typst) => AfterExportAction::Reveal,
            Some(ExportKind::Word | ExportKind::Wps | ExportKind::Ofd) => {
                AfterExportAction::OpenExternal
            }
        };

        // 不在打开向导时清空 output_files：用户取消或导出失败时保留上一次成品列表，
        // 成功后在 on_done 里一次性替换。

        let meta_slot: Arc<Mutex<Option<DraftExportMeta>>> = Arc::new(Mutex::new(None));
        let producer_slot = Arc::clone(&meta_slot);
        let mut request = ExportRequest::new(
            "导出当前稿件",
            format!(
                "导出当前稿件\n默认位置：{}\n介质刻录默认原生加密；本机非涉密可选明文（需风险确认）",
                default_dir.display()
            ),
            sensitivity,
            archive_stem,
        )
        .with_memory_job(move |_, progress| {
            let (entries, meta) = produce_draft_entries(
                &input,
                &markdown,
                &selection,
                &config,
                &mut |m: &str| progress(m),
            )?;
            if let Ok(mut slot) = producer_slot.lock() {
                *slot = Some(meta);
            }
            Ok(entries)
        });
        request.native_ext = "pdf";
        request.expected_single = false;
        request.destination_offer = DestinationOffer::LocalAndMedium;
        request.default_dir = Some(default_dir);
        request.prefer_default_dir = true;
        request.busy_doc = Some(key);
        self.open_export_request_with(
            ctx,
            request,
            SealOffer::Auto {
                allow_native: true,
                allow_archive7z: true,
            },
            after,
            move |app, outcome| {
                let Some(index) = app.doc_index_of_key(key) else {
                    return;
                };
                let meta = meta_slot
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take())
                    .unwrap_or_default();
                if outcome.is_medium {
                    app.draft_page_at(index).revalidate();
                    return;
                }
                let complete_export = meta.compile_error.is_none();
                app.docs[index].output_files = outcome.files.clone();
                app.docs[index].export_error = meta.compile_error;
                if meta.proof_measured {
                    app.docs[index].proof_markdown = app.docs[index].generated_markdown.clone();
                    app.docs[index].proof_warnings = meta.proof_warnings;
                }
                app.draft_page_at(index).revalidate();
                app.docs[index].warnings.extend(
                    meta.warnings
                        .into_iter()
                        .map(crate::models::ReviewNote::from),
                );
                app.docs[index]
                    .warnings
                    .sort_by(|a, b| a.message.cmp(&b.message));
                app.docs[index]
                    .warnings
                    .dedup_by(|a, b| a.message == b.message);
                app.export_links.invalidate();

                let orphans = app.docs[index].proof_warnings.len();
                let mustfix = crate::validator::mustfix_issues(
                    &app.docs[index].draft,
                    &app.docs[index].generated_markdown,
                    &app.config.vocabulary,
                    &app.config.security_rules,
                )
                .len();
                if orphans > 0 || mustfix > 0 || app.docs[index].export_error.is_some() {
                    app.docs[index].result_drawer_open = true;
                }
                if app.docs[index].export_error.is_some() {
                    app.status
                        .push_str("；有成品未能生成，请查看审校提示中的失败说明。");
                } else if orphans > 0 {
                    app.status
                        .push_str(&format!("；实测发现 {orphans} 处排版问题，见审校提示。"));
                }
                if mustfix > 0 {
                    app.status
                        .push_str(&format!(" 仍有 {mustfix} 项要素问题待补齐，签发前请处理。"));
                }
                let sheets_tail = meta.sheets.describe();
                if !sheets_tail.is_empty() {
                    app.status.push_str(&format!(" {sheets_tail}。"));
                }

                if !outcome.files.is_empty() && outcome.seal_mode != SealMode::Archive7z {
                    // 7z 是独立归档包（落在 output_dir 根下），不往文稿目录写明文清单、
                    // 也不误把 7z 所在目录当成文稿目录清理文件。
                    let input_snapshot = app.docs[index].draft.clone();
                    let markdown_snapshot = app.docs[index].generated_markdown.clone();
                    if let Err(error) = crate::export::record_draft_export_manifest(
                        &input_snapshot,
                        &markdown_snapshot,
                        &outcome.mapping,
                        app.config.export.receipt
                            && input_snapshot.kind == crate::models::TemplateKind::OfficialLetter,
                        complete_export,
                    ) {
                        app.status
                            .push_str(&format!(" 更新导出清单失败：{error:#}"));
                    }
                }
                if let Some(kind) = open {
                    open_draft_kind_after_export(app, index, kind, outcome, meta.pdf_bytes, title);
                }
            },
        );
    }

    /// 另存当前成品：按当前正文与要素重新生成所选格式及词库/单据，写入所选目录或 7z 包。
    fn open_draft_save_copy(
        &mut self,
        ctx: &egui::Context,
        key: DocKey,
        kind: ExportKind,
        name: String,
    ) {
        let Some(index) = self.doc_index_of_key(key) else {
            self.status = "稿件已关闭，已取消导出。".into();
            return;
        };
        if self.docs[index].busy || self.docs[index].generated_markdown.trim().is_empty() {
            return;
        }
        let input = self.docs[index].draft.clone();
        let markdown = self.docs[index].generated_markdown.clone();
        let sensitivity = Sensitivity::from_markings([input.security_marking().0]);
        let mut config = self.config.clone();
        if self.docs[index].record_status == ManuscriptStatus::Archived {
            config.vocabulary.clear();
        }
        let stem = Path::new(&name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("公文")
            .to_owned();
        let default_dir = PathBuf::from(&self.config.output_dir);
        self.docs[index].export_error = None;

        let save_selection = {
            let mut sel = kind.selection(true, config.export.receipt);
            sel.referenced_vocabulary = !sel.markdown && config.export.referenced_vocabulary;
            sel
        };
        let has_companions = save_selection.referenced_vocabulary
            || (save_selection.receipt
                && input.kind == crate::models::TemplateKind::OfficialLetter);
        let mut request = ExportRequest::new(
            format!("另存{}", kind.label()),
            format!(
                "按当前正文和表单重新导出 {}\n所选成品与词库/单据将写入所选目录（密码 7z 包则全部写入该压缩包）",
                kind.label()
            ),
            sensitivity,
            stem.clone(),
        )
        .with_memory_job(move |_, _| render_save_copy_entries(&input, &markdown, &config, kind));
        request.native_ext = kind.extension();
        request.file_stem = stem;
        // 无词库/随行单据等附加文件时另存只有一份主成品，恢复保存文件框。
        request.expected_single = !has_companions;
        request.default_dir = Some(default_dir);
        request.prefer_default_dir = false;
        request.busy_doc = Some(key);
        self.open_export_request_with(
            ctx,
            request,
            SealOffer::Auto {
                allow_native: true,
                allow_archive7z: true,
            },
            AfterExportAction::None,
            move |app, outcome| {
                if let Some(index) = app.doc_index_of_key(key) {
                    app.docs[index].output_files = outcome.files.clone();
                }
                app.export_links.invalidate();
            },
        );
    }

    /// 花脸稿本机导出：纯内存渲染后经统一会话加密/明文落盘，PDF 用内存字节直接预览。
    fn open_redline_export(
        &mut self,
        ctx: &egui::Context,
        key: DocKey,
        doc: crate::redline::RedlineDoc,
        input: crate::models::DraftInput,
        formats: crate::redline::RedlineFormats,
    ) {
        if self.doc_index_of_key(key).is_none() {
            self.status = "稿件已关闭，已取消花脸稿导出。".into();
            return;
        }
        let sensitivity = Sensitivity::from_markings([input.security_marking().0]);
        let default_dir = PathBuf::from(&self.config.output_dir);
        let redline_title =
            crate::export::strip_redline(&crate::export::document_title(&input, &doc.markdown));
        let redline_archive_stem =
            format!("{}-花脸稿", crate::export::safe_filename(&redline_title));
        let fonts = self.config.fonts.clone();
        let numbering = self.config.numbering;
        let vocabulary = self.config.vocabulary.clone();
        let pdf_slot: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let producer_slot = Arc::clone(&pdf_slot);

        let mut request = ExportRequest::new(
            "导出花脸稿",
            format!(
                "导出花脸稿（含删除和新增的内容）\n默认位置：{}",
                default_dir.display()
            ),
            sensitivity,
            redline_archive_stem,
        )
        .with_memory_job(move |_, _| {
            let display = crate::units::UnitDisplay::new(&vocabulary);
            let (fonts, _warnings) = crate::system_fonts::resolve(&fonts);
            let entries =
                crate::redline::render_files(&input, &doc, formats, &display, &fonts, &numbering)?;
            if let Some((_, bytes)) = entries
                .iter()
                .find(|(name, _)| name.to_ascii_lowercase().ends_with(".pdf"))
                && let Ok(mut slot) = producer_slot.lock()
            {
                *slot = Some(bytes.clone());
            }
            Ok(entries)
        });
        request.native_ext = "pdf";
        request.expected_single = false;
        request.destination_offer = DestinationOffer::Local;
        request.default_dir = Some(default_dir);
        request.prefer_default_dir = true;
        request.busy_doc = Some(key);
        self.open_export_request_with(
            ctx,
            request,
            SealOffer::Auto {
                allow_native: true,
                allow_archive7z: true,
            },
            AfterExportAction::None,
            move |app, outcome| {
                if outcome.is_medium {
                    return;
                }
                let pdf_bytes = pdf_slot.lock().ok().and_then(|mut slot| slot.take());
                if let Some(bytes) = pdf_bytes {
                    app.status = outcome.message.clone();
                    let pdf_key = -(app.next_pdf_key as i64) - 1;
                    app.open_pdf_memory(pdf_key, "花脸稿".into(), bytes, sensitivity);
                    app.status = format!("{} 已在应用内打开花脸稿 PDF。", outcome.message);
                } else if let Some(first) = outcome.files.first() {
                    app.status = format!(
                        "花脸稿已导出到 {}。",
                        first.parent().unwrap_or(first).display()
                    );
                }
            },
        );
    }
}

/// PDF 附件另存的文件名主干：去掉最后一个扩展名（不区分大小写），空主干回退「附件」。
fn pdf_attachment_stem(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty() && *s != ".pdf")
        .unwrap_or("附件")
        .to_owned()
}

/// 导出完成后的元数据快照（`ExportOutcome` 不 Clone，只摘收尾需要的字段）。
#[derive(Default)]
struct DraftExportMeta {
    compile_error: Option<String>,
    warnings: Vec<String>,
    proof_warnings: Vec<crate::models::ReviewNote>,
    proof_measured: bool,
    sheets: crate::export::SheetOutputs,
    pdf_bytes: Option<Vec<u8>>,
}

/// 在后台内存中渲染勾选的导出格式，返回逻辑文件名列表与收尾元数据，不做加密。
type DraftEntriesOutput = (Vec<(String, Vec<u8>)>, DraftExportMeta);

fn produce_draft_entries(
    input: &crate::models::DraftInput,
    markdown: &str,
    selection: &crate::models::ExportSelection,
    config: &crate::models::AppConfig,
    progress: &mut dyn FnMut(&str),
) -> anyhow::Result<DraftEntriesOutput> {
    let (result, captured) = crate::memory_io::capture_outputs(|| {
        crate::app::widgets::export_and_compile(
            Path::new("memory-export"),
            input,
            markdown,
            selection,
            &config.vocabulary,
            &config.fonts,
            &config.numbering,
            &config.transmit_defaults,
            None,
            |m: &str| progress(m),
        )
    });
    let outcome = result?;
    let pdf_bytes = ExportKind::Pdf
        .find_in(&outcome.files)
        .and_then(|path| captured.get(path).cloned());
    let mut names = std::collections::HashSet::new();
    let mut entries = Vec::with_capacity(captured.len());
    for (path, bytes) in captured {
        // 虚拟根是 "memory-export"，剥离后保留 `文稿目录/文件名` 层级，避免平铺到 output_dir 根下。
        let relative = path
            .strip_prefix(Path::new("memory-export"))
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|_| path.clone());
        let name = relative.to_string_lossy().replace('\\', "/");
        anyhow::ensure!(!name.is_empty(), "导出文件名无效：{}", path.display());
        anyhow::ensure!(names.insert(name.clone()), "导出文件重名：{name}");
        entries.push((name, bytes));
    }
    if entries.is_empty() && outcome.compile_error.is_some() {
        anyhow::bail!(outcome.compile_error.clone().unwrap_or_default());
    }
    // 上面 entries 已收集；此处 meta 不含路径，逻辑名保持带 export_stem 子目录。
    let meta = DraftExportMeta {
        compile_error: outcome.compile_error,
        warnings: outcome.warnings,
        proof_warnings: outcome.proof_warnings,
        proof_measured: outcome.proof_measured,
        sheets: outcome.sheets,
        pdf_bytes,
    };
    Ok((entries, meta))
}

/// 另存单一格式：主成品用原始明文扩展名逻辑名，附勾选词库 Excel 与随行单据。
fn render_save_copy_entries(
    input: &crate::models::DraftInput,
    markdown: &str,
    config: &crate::models::AppConfig,
    kind: ExportKind,
) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    let mut selection = kind.selection(true, config.export.receipt);
    selection.print_trace = config.export.print_trace.clone();
    selection.referenced_vocabulary = !selection.markdown && config.export.referenced_vocabulary;
    let (result, mut files) = crate::memory_io::capture_outputs(|| {
        crate::app::widgets::export_and_compile(
            Path::new("memory-export"),
            input,
            markdown,
            &selection,
            &config.vocabulary,
            &config.fonts,
            &config.numbering,
            &config.transmit_defaults,
            None,
            |_| {},
        )
    });
    let outcome = result?;
    if let Some(error) = &outcome.compile_error {
        anyhow::bail!("{error}");
    }
    let source = kind
        .find_in(&outcome.files)
        .ok_or_else(|| anyhow::anyhow!("未生成导出文件"))?;
    let main_name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow::anyhow!("主成品文件名无效"))?;
    let main_stem = Path::new(&main_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("公文")
        .to_owned();
    let main_bytes = files
        .remove(source)
        .ok_or_else(|| anyhow::anyhow!("内存中未生成所选格式"))?;
    let mut entries = vec![(main_name.clone(), main_bytes)];
    for (path, bytes) in files {
        let is_workbook = selection.referenced_vocabulary
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"));
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_supporting_form =
            selection.receipt && crate::export::is_supporting_form_file_name(&file_name);
        let name = if is_workbook {
            format!("{main_stem}{}", crate::export::vocabulary::FILE_SUFFIX)
        } else if is_supporting_form {
            file_name
        } else {
            continue;
        };
        anyhow::ensure!(
            !entries.iter().any(|(existing, _)| existing == &name),
            "导出附加项文件名与主成品或其它输出重名（{name}）"
        );
        entries.push((name, bytes));
    }
    Ok(entries)
}

/// 本机导出完成后按格式打开成品：PDF 用内存字节预览，Typst/OFD 7z 定位，其余按需外部打开。
fn open_draft_kind_after_export(
    app: &mut GongwenApp,
    index: usize,
    kind: ExportKind,
    outcome: &FlowOutcome,
    pdf_bytes: Option<Vec<u8>>,
    title: String,
) {
    let Some(path) = kind.find_in(&outcome.files).cloned() else {
        if outcome.files.iter().any(|p| {
            p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("7z"))
        }) {
            app.status
                .push_str(" 成品已封装在 7z 压缩包内，请解压后再打开。");
        } else {
            app.status
                .push_str(&format!(" 没有生成 {}，无法自动打开。", kind.label()));
        }
        return;
    };
    match kind {
        ExportKind::Pdf => {
            if let Some(bytes) = pdf_bytes {
                let sensitivity =
                    Sensitivity::from_markings([app.docs[index].draft.security_marking().0]);
                let id = -(app.next_pdf_key as i64) - 1;
                app.open_pdf_memory(id, title, bytes, sensitivity);
                app.status.push_str(" 已在应用内打开 PDF 预览。");
            } else {
                let hints = crate::print::PrintHints {
                    duplex_typeset: app.docs[index].draft.profile.duplex_printing,
                    send_package: false,
                    numbered_copies_pdf: app.docs[index].draft.profile.number_copies,
                };
                app.reopen_exported_pdf(path, hints);
            }
        }
        ExportKind::Typst => match reveal_in_os(&path) {
            Ok(()) => app.status.push_str(" 已在文件管理器里定位 Typst 包。"),
            Err(error) => app.status.push_str(&format!(" 定位失败：{error}")),
        },
        ExportKind::Word | ExportKind::Wps | ExportKind::Ofd => {
            if kind == ExportKind::Ofd
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("7z"))
            {
                match reveal_in_os(&path) {
                    Ok(()) => app
                        .status
                        .push_str(" 已在文件管理器里定位（OFD 在密码 7z 内，请解压后打开）。"),
                    Err(error) => app.status.push_str(&format!(" 定位失败：{error}")),
                }
            } else if !outcome.is_encrypted || outcome.external_open_confirmed {
                match open_in_os(&path) {
                    Ok(()) => app.status.push_str(" 已用系统程序打开。"),
                    Err(error) => app.status.push_str(&format!(" 打开失败：{error}")),
                }
            } else {
                let label = kind.label();
                app.open_export_risk_confirm(
                    format!("用系统程序打开 {label}：{}", path.display()),
                    RiskFlags::EXTERNAL_OPEN,
                    move |app| match open_in_os(&path) {
                        Ok(()) => app.status.push_str(" 已用系统程序打开。"),
                        Err(error) => app.status.push_str(&format!(" 打开失败：{error}")),
                    },
                );
            }
        }
    }
}

impl GongwenApp {
    /// 起草页「插入 → 导入文档」：后台线程转换文档（内嵌图片也在后台入库），完成后回主线程插入。
    pub(crate) fn start_draft_document_import(
        &mut self,
        key: crate::draft_page::DocKey,
        path: PathBuf,
        ctx: &egui::Context,
    ) {
        let Some(index) = self.doc_index_of_key(key) else {
            return;
        };
        if !self.docs[index].can_edit_body() {
            self.status = "当前稿件只读或正在查看 AI 工作区，不能导入文档。".into();
            return;
        }
        let mut anchor_byte = (crate::draft_page::editor::current_editor_owner(ctx) == Some(key))
            .then(|| crate::draft_page::editor_cursor(ctx, &self.docs[index].generated_markdown))
            .flatten()
            .unwrap_or(self.docs[index].generated_markdown.len())
            .min(self.docs[index].generated_markdown.len());
        while anchor_byte > 0
            && !self.docs[index]
                .generated_markdown
                .is_char_boundary(anchor_byte)
        {
            anchor_byte -= 1;
        }
        let anchor = crate::draft_page::InsertionAnchor::capture(
            &self.docs[index].generated_markdown,
            anchor_byte,
        );
        // 稿子里已经有 # 标题就不再从导入正文认标题，避免正文区出现两个一级标题。
        let detect_title = !self.docs[index]
            .generated_markdown
            .lines()
            .any(|line| line.trim_start().starts_with("# "));
        self.status = format!(
            "正在后台转换 {}，完成后插入光标处…",
            crate::doc_import::file_label(&path)
        );
        ctx.request_repaint();

        let task_ctx = ctx.clone();
        crate::app::import_flow::collect_document_bytes_batch(
            self,
            ctx.clone(),
            format!("导入文档：{}", crate::doc_import::file_label(&path)),
            vec![path],
            move |app, items| {
                let Some((path, bytes)) = items.into_iter().next() else {
                    return; // 取消或失败提示已由导入会话写入状态栏。
                };
                let path_for_work = path.clone();
                let ctx_for_stale = task_ctx.clone();
                let path_for_commit_status = path.clone();
                let ctx_for_commit_done = task_ctx.clone();
                let ctx_for_commit_stale = task_ctx.clone();
                // 后台 worker 只做纯内存准备；图片入库放到第二阶段后台 worker，主线程只插入成品。
                app.spawn_guarded_task(
                    &task_ctx,
                    move || {
                        crate::doc_import::to_draft_plan_with_bytes(
                            &path_for_work,
                            &bytes,
                            detect_title,
                        )
                        .map_err(|error| format!("{error:#}"))
                    },
                    move |app, plan| match (app.doc_index_of_key(key), plan) {
                        (Some(_), Ok(plan)) => {
                            let ctx_for_commit_spawn = ctx_for_commit_done.clone();
                            app.spawn_guarded_task_with_abort(
                                &ctx_for_commit_spawn,
                                move || Ok::<_, String>(plan.commit()),
                                move |app, result| match result {
                                    Ok(imported) => match app.doc_index_of_key(key) {
                                        Some(index) => {
                                            let active_now =
                                                app.tabs.get(app.active_tab) == Some(&TabRef::Doc(key));
                                            app.draft_page_at(index).finish_background_doc_insert(
                                                &ctx_for_commit_done,
                                                active_now,
                                                &anchor,
                                                &path,
                                                imported,
                                            );
                                        }
                                        None => {
                                            crate::images::discard_refs(&imported.created_images);
                                            app.status = format!(
                                                "已从 {} 导入的文档未插入（目标稿件标签已关闭），图片已回滚。",
                                                crate::doc_import::file_label(&path)
                                            );
                                        }
                                    },
                                    Err(error) => {
                                        app.status = format!("导入文档图片入库失败：{error}");
                                    }
                                },
                                move |app, unadopted| {
                                    if let Ok(imported) = unadopted {
                                        crate::images::discard_refs(&imported.created_images);
                                    }
                                    app.status = "工作区已锁定或切换，已取消文档插入。".into();
                                    ctx_for_commit_stale.request_repaint();
                                },
                                move |app| {
                                    app.status = "导入文档图片入库任务异常中断，请重试。".into();
                                },
                            );
                        }
                        (Some(_), Err(error)) => {
                            app.status = format!("导入文档失败：{error}");
                        }
                        (None, _) => {
                            app.status = format!(
                                "已从 {} 导入的文档未插入（目标稿件标签已关闭），图片未入库。",
                                crate::doc_import::file_label(&path_for_commit_status)
                            );
                        }
                    },
                    move |app, _unadopted| {
                        // 工作区已锁定或切换：计划未 commit，图片从未入库，直接丢弃。
                        app.status = "工作区已锁定或切换，已取消文档插入。".into();
                        ctx_for_stale.request_repaint();
                    },
                );
            },
        );
    }

    /// 起草页「插入图片」确认后：后台线程读图并写入 SQLCipher 资源库，回主线程写 Markdown。
    pub(crate) fn start_draft_image_import(
        &mut self,
        key: crate::draft_page::DocKey,
        items: Vec<(PathBuf, String, u32)>,
        ctx: &egui::Context,
    ) {
        if items.is_empty() {
            return;
        }
        let Some(index) = self.doc_index_of_key(key) else {
            self.status = "目标稿件标签已关闭，未插入图片。".into();
            return;
        };
        if !self.docs[index].can_edit_body() {
            self.status = "当前稿件只读或正在查看 AI 工作区，未导入图片。".into();
            return;
        }
        let mut anchor_byte = (crate::draft_page::editor::current_editor_owner(ctx) == Some(key))
            .then(|| crate::draft_page::editor_cursor(ctx, &self.docs[index].generated_markdown))
            .flatten()
            .unwrap_or(self.docs[index].generated_markdown.len())
            .min(self.docs[index].generated_markdown.len());
        while anchor_byte > 0
            && !self.docs[index]
                .generated_markdown
                .is_char_boundary(anchor_byte)
        {
            anchor_byte -= 1;
        }
        let anchor = crate::draft_page::InsertionAnchor::capture(
            &self.docs[index].generated_markdown,
            anchor_byte,
        );
        self.status = format!("正在后台导入 {} 个图片/PDF 文件…", items.len());
        ctx.request_repaint();

        let workspace_slot = crate::storage::current_slot();
        let workspace_unlock = crate::vault::key_handle();
        let ctx_for_done = ctx.clone();
        self.spawn_guarded_task(
            ctx,
            move || {
                let result =
                    if crate::vault::workspace_matches(workspace_unlock.as_ref(), workspace_slot) {
                        crate::images::import_with_captions(&items).map_err(|e| format!("{e:#}"))
                    } else {
                        Err("工作区已锁定或切换，已取消图片导入".to_string())
                    };
                (key, anchor, result)
            },
            move |app, (key, anchor, result)| {
                if let Some(index) = app.doc_index_of_key(key) {
                    match result {
                        Ok(markdowns) => {
                            let active_now =
                                app.tabs.get(app.active_tab) == Some(&TabRef::Doc(key));
                            app.draft_page_at(index).finish_background_images_insert(
                                &ctx_for_done,
                                active_now,
                                &anchor,
                                &markdowns,
                            );
                        }
                        Err(error) => {
                            app.status = format!("插入图片失败：{error}");
                        }
                    }
                } else if let Ok(markdowns) = result {
                    crate::images::discard_markdown_refs(&markdowns);
                    app.status = "目标稿件标签已关闭，未插入图片，本次导入的图片已清理。".into();
                }
            },
            |app, (_key, _anchor, result)| {
                if let Ok(markdowns) = result {
                    crate::images::discard_markdown_refs(&markdowns);
                }
                app.status = "工作区已锁定或切换，已取消图片导入，导入的图片已清理。".into();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    #[test]
    fn save_copy_entries_keep_plaintext_logical_name_and_current_content() {
        let mut input = crate::models::DraftInput {
            kind: crate::models::TemplateKind::OfficialLetter,
            ..Default::default()
        };
        input.profile.department_code = "某办函".into();
        let config = crate::models::AppConfig::default();
        let entries = render_save_copy_entries(
            &input,
            "# 另存标题\n\n另存时按最新正文生成。",
            &config,
            ExportKind::Word,
        )
        .expect("另存渲染应成功");
        assert_eq!(entries.len(), 1, "未勾选词库与单据时只出主成品");
        assert!(
            entries[0].0.ends_with(".docx"),
            "逻辑名保留 docx 扩展名：{}",
            entries[0].0
        );
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&entries[0].1))
            .expect("明文 docx 可直接解包");
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains("另存时按最新正文生成。"));
    }

    /// 会话恢复靠 `key` ↔ `from_key` 对上号。漏登记一个页面，关掉重开时
    /// 那格标签就静默消失了——不会报错，只是没了。
    #[test]
    fn 每个导航页的键都能往返() {
        for page in [
            NavPage::Manuscript,
            NavPage::IssueLedger,
            #[cfg(feature = "task-assistant")]
            NavPage::TaskAssistant,
            NavPage::Vocabulary,
            NavPage::Proofread,
            NavPage::Lexicon,
            NavPage::ImeTable,
            #[cfg(feature = "ai-workbench")]
            NavPage::AiPrompts,
            #[cfg(feature = "ai-workbench")]
            NavPage::Knowledge,
            NavPage::Settings,
        ] {
            assert_eq!(
                NavPage::from_key(page.key()),
                Some(page),
                "{} 的键没登记全",
                page.label()
            );
            assert!(!page.label().is_empty());
        }
    }
}

#[cfg(test)]
mod pdf_stem_tests {
    use super::*;

    #[test]
    fn pdf_attachment_stem_handles_uppercase_suffix() {
        assert_eq!(pdf_attachment_stem("报告.PDF"), "报告");
        assert_eq!(pdf_attachment_stem("报告.pdf"), "报告");
        assert_eq!(pdf_attachment_stem("档案.v2.Pdf"), "档案.v2");
        assert_eq!(pdf_attachment_stem(""), "附件");
    }
}
