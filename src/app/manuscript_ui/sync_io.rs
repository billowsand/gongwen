//! ZIP 导入导出、分支合并落地与 PDF 附件打开/另存。
//!
//! 由 src/app/manuscript_ui.rs 拆分而来：本文件是模块 `app::manuscript_ui::sync_io`，与其它子模块共享
//! `app::manuscript_ui` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::export_flow::{DestinationOffer, ExportRequest, PasswordOffer, SealOffer};
use crate::app::file_dialog::FileDialogSpec;
use crate::app::import_flow::WorkspaceGuard;
use crate::app::manuscript_ui::{
    ImportAutoProbe, ImportPreparation, ImportPreview, ImportProbeEvent, ManuscriptImportJob,
    PendingMergeDialog, ZipPasswordDialog, ZipPasswordPurpose, import_preview_form,
    large_dialog_size, pending_merge_form,
};
use crate::app::{GongwenApp, NavPage, WorkerResult};
use crate::doc_import;
use crate::draft_page::DraftSession;
use crate::export::pipeline::policy::Sensitivity;
use crate::manuscript::{ManuscriptFilter, ManuscriptStore, ManuscriptUpdate};
use crate::manuscript_io;
use crate::modal::{self, Dismiss};
use crate::models::ManuscriptStatus;
use crate::package_file;
use crate::storage;
use crate::theme;
use crate::vocabulary_xlsx;
use anyhow::Context;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

/// 文档导入任务的代次与发起时工作区快照。
struct DocumentImportActiveTask {
    id: u64,
    guard: WorkspaceGuard,
}

/// 文档导入队列的工作区 guard 账本，作为 `GongwenApp` 普通字段持有。
#[derive(Default)]
pub(crate) struct DocumentImportBook {
    entries: VecDeque<(PathBuf, WorkspaceGuard)>,
    active: Option<DocumentImportActiveTask>,
    next_task_id: u64,
}

/// 导出源在打开统一导出会话时冻结：后续改筛选/勾选不影响这一次导出。
#[derive(Clone)]
enum PackageExportSource {
    Filtered(ManuscriptFilter),
    Selected(Vec<i64>),
}

impl GongwenApp {
    pub(crate) fn open_zip_password_dialog(&mut self, purpose: ZipPasswordPurpose) {
        let remembered = if matches!(&purpose, ZipPasswordPurpose::Import(_)) {
            self.remembered_zip_password.as_deref()
        } else {
            None
        };
        self.enqueue_zip_password_dialog(ZipPasswordDialog::new(purpose, remembered));
    }

    /// 密码框入队并尝试补位：当前已有密码框/风险确认/导出向导时只排队，绝不直接覆盖；
    /// 队列满时给出状态提示丢弃（ZipPasswordDialog 无外部回调，无悬挂等待方）。
    fn enqueue_zip_password_dialog(&mut self, dialog: ZipPasswordDialog) {
        if self.manuscript_zip_password_queue.len() >= crate::app::export_flow::MAX_QUEUED_PROMPTS {
            self.status = "密码输入请求过多，请先处理当前密码窗口后再试。".into();
            return;
        }
        let seq = self.next_prompt_seq();
        self.manuscript_zip_password_queue.push_back((seq, dialog));
        self.refill_modal_prompts();
    }

    pub(crate) fn run_zip_password_action(
        &mut self,
        purpose: ZipPasswordPurpose,
        password: String,
        remember: bool,
    ) {
        match purpose {
            ZipPasswordPurpose::BackupImport(path) => {
                self.perform_backup_inspection(path, zeroize::Zeroizing::new(password))
            }
            ZipPasswordPurpose::Import(path) => {
                self.prepare_import_manuscript(path, password, remember);
            }
        }
    }

    pub(crate) fn update_remembered_zip_password(&mut self, password: Option<String>) {
        match storage::save_remembered_zip_password(password.as_deref()) {
            Ok(()) => self.remembered_zip_password = password,
            Err(error) => {
                self.status
                    .push_str(&format!(" 但未能更新记住的密码：{error:#}"));
            }
        }
    }

    /// ZIP 必须包含打开标签里的最新编辑内容，不能等两分钟自动保存。
    pub(crate) fn save_open_manuscripts_for_zip(
        &mut self,
        selected: Option<&[i64]>,
    ) -> anyhow::Result<()> {
        let updates = self
            .docs
            .iter()
            .enumerate()
            .filter_map(|(index, doc)| {
                let id = doc.manuscript_id?;
                (doc.is_dirty() && selected.is_none_or(|ids| ids.contains(&id)))
                    .then(|| (index, id, doc.draft.clone(), doc.generated_markdown.clone()))
            })
            .collect::<Vec<_>>();
        for (index, id, snapshot, content_markdown) in updates {
            let store = self
                .manuscript_store
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
            let brief = store
                .manuscript_brief(id)?
                .ok_or_else(|| anyhow::anyhow!("正在编辑的稿件不存在"))?;
            if brief.status != ManuscriptStatus::Draft {
                anyhow::bail!("稿件《{}》不是草稿，不能同步未保存修改", brief.title);
            }
            let notes = store
                .notes_of(id)?
                .ok_or_else(|| anyhow::anyhow!("正在编辑的稿件不存在"))?;
            store.update(
                id,
                &ManuscriptUpdate {
                    snapshot,
                    content_markdown,
                    notes,
                },
            )?;
            self.docs[index].mark_saved();
            self.manuscript_dirty = true;
        }
        Ok(())
    }

    pub(crate) fn export_manuscripts_zip(&mut self) {
        if self.manuscript_store.is_none() {
            self.status = "稿件库不可用，无法导出。".into();
            return;
        }
        let filter = self.manuscript_filter.clone();
        let markings: Vec<String> = self
            .manuscript_rows
            .iter()
            .map(|row| row.security_level.clone())
            .collect();
        let sensitivity = package_sensitivity(markings);
        let stamp = crate::time_util::Local::now()
            .format("%Y%m%d-%H%M")
            .to_string();
        self.open_package_export_session(
            PackageExportSource::Filtered(filter),
            format!("公文稿件-{stamp}"),
            sensitivity,
        );
    }

    pub(crate) fn export_selected_manuscripts_zip(&mut self) {
        if self.manuscript_selected.is_empty() {
            self.status = "请先勾选要导出的稿件。".into();
            return;
        }
        if self.manuscript_store.is_none() {
            self.status = "稿件库不可用，无法导出。".into();
            return;
        }
        let ids: Vec<i64> = self.manuscript_selected.iter().copied().collect();
        let mut markings: Vec<String> = Vec::new();
        for id in &ids {
            match self.manuscript_rows.iter().find(|row| row.id == *id) {
                Some(row) => markings.push(row.security_level.clone()),
                None => markings.push("秘密".into()),
            }
        }
        let sensitivity = package_sensitivity(markings);
        let stamp = crate::time_util::Local::now()
            .format("%Y%m%d-%H%M")
            .to_string();
        self.open_package_export_session(
            PackageExportSource::Selected(ids),
            format!("所选公文稿件-{stamp}"),
            sensitivity,
        );
    }

    /// 导出工作计划（路线图 / 周工作台账）为 .gwx 稿件包（含版本链与同步修订）。
    pub(crate) fn export_plan_ids_package(&mut self, ids: Vec<i64>, label: &str) {
        if ids.is_empty() {
            self.status = "没有可导出的工作计划。".into();
            return;
        }
        if self.manuscript_store.is_none() {
            self.status = "稿件库不可用，无法导出。".into();
            return;
        }
        let stamp = crate::time_util::Local::now()
            .format("%Y%m%d-%H%M")
            .to_string();
        self.open_package_export_session(
            PackageExportSource::Selected(ids),
            format!("{label}-{stamp}"),
            Sensitivity::AuxiliarySensitive,
        );
    }

    /// 稿件包恒为加密 7z 容器 `.gwx`（D3），默认使用已保存导出密码（D1）。
    fn open_package_export_session(
        &mut self,
        source: PackageExportSource,
        stem: String,
        sensitivity: Sensitivity,
    ) {
        if self.manuscript_package_export_busy {
            self.status = "已有稿件包正在导出，请完成后再试。".into();
            return;
        }
        let Ok(db_path) = storage::manuscript_db_path() else {
            self.status = "稿件库路径不可用，无法导出。".into();
            return;
        };
        let vocabulary = self.config.vocabulary.clone();
        let before_source = source.clone();
        let mut request = ExportRequest::new(
            "导出稿件包（.gwx）",
            "导出稿件包：全部正文、历史版本、图片、PDF 附件与词库（恒为密码 7z 容器）",
            sensitivity,
            stem.clone(),
        )
        .with_stream_file_job(move |target_path, password, input, progress| {
            let path = package_file::with_package_extension(target_path.to_path_buf());
            progress("正在准备稿件包内容与文件名…");
            let mut store = ManuscriptStore::open(&db_path)
                .with_context(|| format!("无法打开稿件库 {}", db_path.display()))?;
            let mut ids = match &source {
                PackageExportSource::Filtered(filter) => store
                    .list(filter)?
                    .into_iter()
                    .map(|row| row.id)
                    .collect::<Vec<_>>(),
                PackageExportSource::Selected(ids) => ids.clone(),
            };
            if input.include_send_package {
                ids = store.with_send_package_items(&ids)?;
            }
            if ids.is_empty() {
                anyhow::bail!("没有符合条件要导出的稿件");
            }
            store.ensure_sync_heads(&ids)?;
            let prepared = store.with_read_snapshot(|store| {
                manuscript_io::prepare_package(store, &ids, &vocabulary)
            })?;
            progress("正在加密并写出稿件包…");
            let summary = prepared.write(&path, password)?;
            let message = format!(
                "稿件包已加密导出到 {}（{} 篇稿件、{} 个 PDF 附件及标准词库（{} 个单位、{} 名人员））。",
                path.display(),
                summary.records,
                summary.pdfs,
                summary.vocabulary_units,
                summary.vocabulary_people
            );
            Ok((path, message))
        });
        request.native_ext = "gwx";
        request.archive_stem = stem.clone();
        request.file_stem = stem;
        request.expected_single = true;
        request.seal_offer = SealOffer::ArchiveOnly;
        request.destination_offer = DestinationOffer::LocalAndMedium;
        request.password_offer = PasswordOffer::Export;
        request.package_send_option = true;
        request.before_run = Some(Box::new(move |app| {
            // 按所选导出只保存所选稿件的脏修改，不顺带改写未勾选稿件的库内状态。
            let selected = match &before_source {
                PackageExportSource::Selected(ids) => Some(ids.as_slice()),
                PackageExportSource::Filtered(_) => None,
            };
            app.save_open_manuscripts_for_zip(selected)?;
            app.manuscript_package_export_busy = true;
            Ok(())
        }));
        request.on_done = Some(Box::new(|app, _outcome| {
            app.manuscript_package_export_busy = false;
        }));
        request.on_error = Some(Box::new(|app, _error| {
            // 具体原因（含「刻录未完成」）已由统一会话写入状态栏，这里只复位忙碌标志。
            app.manuscript_package_export_busy = false;
        }));
        self.open_export_session(&egui::Context::default(), request);
    }

    /// 批量导出勾选稿件的 PDF：本机原生加密 PDF、密码 7z、明文或介质刻录都在统一会话里选。
    pub(crate) fn start_manuscript_pdf_export_session(
        &mut self,
        ctx: &egui::Context,
        ids: Vec<i64>,
    ) {
        self.start_manuscript_pdf_export_session_to_medium(ctx, ids, false);
    }

    pub(crate) fn start_manuscript_pdf_export_session_to_medium(
        &mut self,
        ctx: &egui::Context,
        ids: Vec<i64>,
        prefer_medium: bool,
    ) {
        if ids.is_empty() {
            self.status = "请先勾选要导出的稿件。".into();
            return;
        }
        if self.manuscript_pdf_export_busy {
            self.status = "已有 PDF 导出任务正在进行，请稍候。".into();
            return;
        }
        if self.manuscript_store.is_none() {
            self.status = "稿件库不可用，无法导出。".into();
            return;
        }
        let Ok(db_path) = storage::manuscript_db_path() else {
            self.status = "稿件库路径不可用，无法导出 PDF。".into();
            return;
        };
        let mut markings = Vec::with_capacity(ids.len());
        for id in &ids {
            match self.manuscript_rows.iter().find(|row| row.id == *id) {
                Some(row) => markings.push(row.security_level.clone()),
                None => markings.push("秘密".into()),
            }
        }
        let sensitivity = package_sensitivity(markings);
        let vocabulary = self.config.vocabulary.clone();
        let fonts = self.config.fonts.clone();
        let numbering = self.config.numbering;
        // 内存导出路径的未导出明细由 on_done 追加到会话默认完成提示后。
        let failure_note = Arc::new(Mutex::new(String::new()));
        let memory_note = Arc::clone(&failure_note);

        let mem_ids = ids.clone();
        let mem_db = db_path.clone();
        let mem_vocabulary = vocabulary.clone();
        let mem_fonts = fonts.clone();
        let stamp = crate::time_util::Local::now()
            .format("%Y%m%d-%H%M")
            .to_string();
        let stem = format!("稿件PDF导出-{stamp}");
        let count = ids.len();
        let mut request = ExportRequest::new(
            "导出稿件 PDF",
            format!("导出 {count} 篇稿件的 PDF（盖章件取附件，非盖章件编译生成）"),
            sensitivity,
            stem.clone(),
        )
        .with_memory_job(move |input, progress| {
            let mut store = ManuscriptStore::open(&mem_db)
                .with_context(|| format!("无法打开稿件库 {}", mem_db.display()))?;
            let mut files: Vec<(String, Vec<u8>)> = Vec::new();
            let summary = manuscript_io::for_each_selected_pdf(
                &mut store,
                &mem_ids,
                &input.pdf_options,
                &mem_vocabulary,
                &mem_fonts,
                &numbering,
                |message: &str| progress(message),
                |name, bytes| {
                    files.push((name.to_owned(), bytes.to_vec()));
                    Ok(())
                },
            )?;
            if files.is_empty() {
                let detail = pdf_failure_details(&summary.failed);
                anyhow::bail!("没有成功生成任何 PDF。{detail}");
            }
            if let Ok(mut note) = memory_note.lock() {
                *note = pdf_failure_details(&summary.failed);
            }
            Ok(files)
        })
        .with_stream_file_job(move |target_path, password, input, progress| {
            let path_7z = target_path.with_extension("7z");
            let mut store = ManuscriptStore::open(&db_path)
                .with_context(|| format!("无法打开稿件库 {}", db_path.display()))?;
            let summary = manuscript_io::export_selected_pdfs(
                &mut store,
                &ids,
                &input.pdf_options,
                &vocabulary,
                &fonts,
                &numbering,
                &path_7z,
                password,
                |message: &str| progress(message),
            )?;
            if summary.pdfs == 0 {
                let detail = pdf_failure_details(&summary.failed);
                anyhow::bail!("没有成功生成任何 PDF。{detail}");
            }
            let message = format!(
                "已导出 {} 篇稿件的 {} 个 PDF 到 {}（文件名加密 7z）。{}",
                summary.records,
                summary.pdfs,
                path_7z.display(),
                pdf_failure_details(&summary.failed)
            );
            Ok((path_7z, message))
        });
        request.native_ext = "pdf";
        request.archive_stem = stem.clone();
        request.expected_single = false;
        request.destination_offer = DestinationOffer::LocalAndMedium;
        request.target_medium_default = prefer_medium;
        request.password_offer = PasswordOffer::Export;
        request.pdf_options = Some(manuscript_io::PdfExportOptions {
            stamped: true,
            compiled: true,
        });
        request.seal_offer = SealOffer::Auto {
            allow_native: true,
            allow_archive7z: true,
        };
        request.before_run = Some(Box::new(|app| {
            app.manuscript_pdf_export_busy = true;
            Ok(())
        }));
        request.on_done = Some(Box::new(move |app, _outcome| {
            app.manuscript_pdf_export_busy = false;
            if let Ok(note) = failure_note.lock()
                && !note.is_empty()
            {
                app.status.push_str(&note);
            }
        }));
        request.on_error = Some(Box::new(|app, error| {
            app.manuscript_pdf_export_busy = false;
            app.status = format!("导出 PDF 失败：{error}");
        }));
        self.open_export_session(ctx, request);
    }

    pub(crate) fn start_import_manuscript(&mut self) {
        self.request_file(
            FileDialogSpec::pick_file()
                .filter(package_file::FILTER_NAME, package_file::IMPORT_EXTENSIONS),
            |app, path| {
                let Some(path) = path else {
                    return;
                };
                app.receive_import_package(path);
            },
        );
    }

    /// 收到一个要导入的稿件包：按钮选的、双击启动带进来的、拖进窗口的都走这里。
    /// 先复制到暂存目录再排队，真正弹口令框在 [`Self::pump_pending_imports`]。
    pub(crate) fn receive_import_package(&mut self, path: PathBuf) {
        if !package_file::is_package_path(&path) {
            self.status = format!("{} 不是公文稿件包（.gwx / .zip / .7z）。", path.display());
            return;
        }
        self.pending_package_staging.push_back(path);
        self.pump_package_staging();
    }

    pub(crate) fn pump_package_staging(&mut self) {
        if self.package_staging_busy {
            return;
        }
        let Some(path) = self.pending_package_staging.pop_front() else {
            return;
        };
        self.package_staging_busy = true;
        self.status = format!("正在暂存稿件包 {}…", path.display());
        let tx = self.sender.clone();
        let worker_ctx = crate::app::import_flow::WorkerContextSnapshot::capture();
        thread::spawn(move || {
            let _worker_scope = worker_ctx.enter();
            let result = package_file::staging_root()
                .and_then(|root| package_file::stage(&path, &root))
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(WorkerResult::ImportPackageStaged(result));
        });
    }

    /// 启动时调用一次：清掉上次留下的暂存副本，再收下命令行带进来的稿件包
    /// （双击 `.gwx` 启动时系统把路径作为参数传进来）。
    pub(crate) fn receive_startup_imports(&mut self, paths: Vec<PathBuf>) {
        if let Ok(root) = package_file::staging_root() {
            package_file::clear_staging(&root);
        }
        for path in paths {
            self.receive_import_package(path);
        }
    }

    /// 每帧调用：收下后起进程转交过来的请求（再次双击 `.gwx`、再点一次图标），
    /// 把窗口唤到前台，路径照常进导入队列。
    pub(crate) fn receive_forwarded_requests(&mut self, ctx: &egui::Context) {
        let Some(requests) = self.forwarded_requests.as_ref() else {
            return;
        };
        let requests = requests.try_iter().collect::<Vec<_>>();
        if requests.is_empty() {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        // 拿不到前台时至少让任务栏按钮闪一下；已在前台时系统不会闪。
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
        for path in requests.into_iter().flatten() {
            self.receive_import_package(path);
        }
    }

    #[cfg(feature = "task-assistant")]
    fn in_plan_excel_import_context(&self) -> bool {
        let on_plan_tab = matches!(
            self.tabs.get(self.active_tab),
            Some(crate::app::TabRef::Plan(_))
        );
        let on_plan_library = matches!(
            self.tabs.get(self.active_tab),
            Some(crate::app::TabRef::Page(NavPage::Manuscript))
        ) && !matches!(
            self.manuscript_section,
            crate::app::work_plan::ManuscriptSection::Manuscripts
        );
        should_route_xlsx_to_plan(on_plan_tab, on_plan_library)
    }

    /// 每帧调用：接收拖进窗口的稿件包与文档。稿件包（`.gwx` / `.zip` / `.7z`）
    /// 进稿件导入队列，Markdown / Word / 纯文本等文档按「从文件新建文档」在后台
    pub(crate) fn receive_dropped_files(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "task-assistant")]
        let plan_excel_context = self.in_plan_excel_import_context();
        #[cfg(not(feature = "task-assistant"))]
        let plan_excel_context = false;

        let (hover_package, hover_documents, hover_plan_excels, dropped) = ctx.input(|input| {
            let mut hover_package = false;
            let mut hover_documents = Vec::new();
            let mut hover_plan_excels = Vec::new();
            for file in &input.raw.hovered_files {
                let Some(path) = file.path.as_deref() else {
                    continue;
                };
                if package_file::is_package_path(path) {
                    hover_package = true;
                } else if plan_excel_context && is_xlsx_path(path) {
                    hover_plan_excels.push(doc_import::file_label(path));
                } else if doc_import::is_document_path(path) {
                    hover_documents.push(doc_import::file_label(path));
                }
            }
            let dropped = input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path())
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            (hover_package, hover_documents, hover_plan_excels, dropped)
        });
        let plan_only_hover = !hover_plan_excels.is_empty() && hover_documents.is_empty();
        let document_hovering = !hover_documents.is_empty() || !hover_plan_excels.is_empty();
        let fade = ctx.animate_bool_with_time(
            egui::Id::unique("gw-document-drop-fade"),
            document_hovering,
            theme::anim::MEDIUM,
        );
        if hover_package {
            paint_drop_hint(ctx);
        } else if document_hovering || fade > 0.0 {
            if plan_only_hover {
                paint_document_drop_hint(ctx, &hover_plan_excels, fade, true);
            } else {
                paint_document_drop_hint(ctx, &hover_documents, fade, false);
            }
            if document_hovering {
                ctx.request_repaint();
            }
        }
        if !dropped.is_empty() {
            self.receive_dropped_paths(ctx, dropped, plan_excel_context);
        }
    }

    fn receive_dropped_paths(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        route_xlsx_to_plan: bool,
    ) {
        let DroppedPaths {
            packages,
            plan_excels,
            documents,
            unsupported,
        } = classify_dropped_paths(paths, route_xlsx_to_plan);
        if !unsupported.is_empty()
            && packages.is_empty()
            && plan_excels.is_empty()
            && documents.is_empty()
        {
            self.status = if route_xlsx_to_plan {
                format!(
                    "不支持拖入的文件：{}。可拖入 .xlsx 工作计划表或 .gwx 稿件包。",
                    unsupported.join("、")
                )
            } else {
                format!(
                    "不支持拖入的文件：{}。可拖入 Markdown、Word、纯文本等文档，或 .gwx 稿件包。",
                    unsupported.join("、")
                )
            };
            return;
        }
        for path in packages {
            self.receive_import_package(path);
        }
        #[cfg(feature = "task-assistant")]
        if !plan_excels.is_empty() {
            let remaining = plan_excels.len() - 1;
            self.start_work_plan_import(ctx.clone(), plan_excels[0].clone());
            if remaining > 0 {
                self.status = format!(
                    "一次先预览一份 Excel，已先打开第 1 份的导入预览；其余 {remaining} 份请在本次确认或取消后再逐个拖入。"
                );
            }
        }
        #[cfg(not(feature = "task-assistant"))]
        let _ = plan_excels;
        if !documents.is_empty() {
            for path in documents {
                self.enqueue_document_import(path, WorkspaceGuard::capture());
            }
            self.pump_document_imports(ctx);
        }
    }

    /// 按「从文件新建文档」打开一个文档：排队后交给后台线程转换。
    pub(crate) fn queue_manuscript_from_document(&mut self, ctx: &egui::Context, path: PathBuf) {
        if !doc_import::is_document_path(&path) {
            self.status = format!(
                "{} 不是支持的文档格式：可导入 {}。",
                doc_import::file_label(&path),
                doc_import::supported_summary()
            );
            return;
        }
        self.enqueue_document_import(path, WorkspaceGuard::capture());
        self.pump_document_imports(ctx);
    }

    /// 只借用账本，不做对齐（供已经同步过、且一次闭包内同时改两边队列的操作用）。
    fn with_document_import_book_raw<R>(
        &mut self,
        f: impl FnOnce(&mut DocumentImportBook) -> R,
    ) -> R {
        f(&mut self.document_import_book)
    }

    /// 按当前 `pending_document_imports` 对齐账本前缀：切槽/外部直接清空队列后旧项不留 guard，
    /// 缺失尾部补当前 guard。
    fn sync_document_import_book(&mut self) {
        let busy = self.document_import_busy;
        let book = &mut self.document_import_book;
        let common = book
            .entries
            .iter()
            .zip(self.pending_document_imports.iter())
            .take_while(|((queued, _), path)| queued.as_path() == path.as_path())
            .count();
        book.entries.truncate(common);
        while book.entries.len() < self.pending_document_imports.len() {
            let index = book.entries.len();
            book.entries.push_back((
                self.pending_document_imports[index].clone(),
                WorkspaceGuard::capture(),
            ));
        }
        if !busy {
            book.active = None;
        }
    }

    /// 队列项与入队时的工作区 guard 一起入队，保证切槽后旧工作区项能被精确识别并丢弃。
    fn enqueue_document_import(&mut self, path: PathBuf, guard: WorkspaceGuard) {
        self.pending_document_imports.push_back(path.clone());
        self.with_document_import_book_raw(|book| book.entries.push_back((path, guard)));
    }

    /// 只丢弃 guard 已失效（切槽/锁定/换解锁）的排队项，绝不动仍属于当前工作区的项，也不写状态栏。
    fn prune_stale_document_imports(&mut self) {
        self.sync_document_import_book();
        let kept_paths: Vec<PathBuf> = self.with_document_import_book_raw(|book| {
            book.entries.retain(|(_, guard)| guard.verify().is_ok());
            book.entries.iter().map(|(path, _)| path.clone()).collect()
        });
        self.pending_document_imports = kept_paths.into();
    }

    /// 若 `document_import_busy` 属于一个已失效的旧代次任务（例如锁定期间会话被取消、回调没来得及跑），
    /// 清掉其占用标记；手动置 busy 但无 active 任务的情况保持不动。
    fn reclaim_stale_document_import_busy(&mut self) -> bool {
        if !self.document_import_busy {
            return false;
        }
        self.sync_document_import_book();
        let stale = self.with_document_import_book_raw(|book| {
            if book
                .active
                .as_ref()
                .is_some_and(|active| active.guard.verify().is_err())
            {
                book.active = None;
                true
            } else {
                false
            }
        });
        if stale {
            self.document_import_busy = false;
        }
        stale
    }

    /// 开启一代文档导入任务：分配单调任务号、记录工作区 guard 并置 busy。
    fn begin_document_import_task(&mut self, guard: WorkspaceGuard) -> u64 {
        self.sync_document_import_book();
        let id = self.with_document_import_book_raw(|book| {
            book.next_task_id = book.next_task_id.wrapping_add(1).max(1);
            let id = book.next_task_id;
            book.active = Some(DocumentImportActiveTask { id, guard });
            id
        });
        self.document_import_busy = true;
        id
    }

    /// 只有仍为当前占用者的任务才能复位 `document_import_busy` 并清 active。
    fn end_document_import_task_if_owner(&mut self, task_id: u64) -> bool {
        if !self.document_import_busy {
            self.sync_document_import_book();
            return false;
        }
        let matched = self.with_document_import_book_raw(|book| {
            if book
                .active
                .as_ref()
                .is_some_and(|active| active.id == task_id)
            {
                book.active = None;
                true
            } else {
                false
            }
        });
        if matched {
            self.document_import_busy = false;
        }
        matched
    }

    /// 密码框取消 / 读取出错 / 空批返回：只释放本代次占用、丢弃失效队列项并续跑当前有效队列。
    /// 工作区已切换（`ImportSession::finish_workspace_changed` 也会走到这里）时绝不继续用旧项建稿。
    fn on_document_import_no_items(&mut self, task_id: u64, ctx: &egui::Context) {
        self.end_document_import_task_if_owner(task_id);
        self.prune_stale_document_imports();
        self.reclaim_stale_document_import_busy();
        if !self.document_import_busy {
            self.pump_document_imports(ctx);
        }
    }

    /// 迟到的工作区失效回调：只清理本代次占用与失效队列项，绝不清空新工作区刚排入的项、
    /// 也绝不覆盖当前状态栏；如果释放了自己的占用且当前还有有效排队项则继续处理。
    fn on_document_import_task_stale(&mut self, task_id: u64, ctx: &egui::Context) {
        self.end_document_import_task_if_owner(task_id);
        self.prune_stale_document_imports();
        self.reclaim_stale_document_import_busy();
        if !self.document_import_busy {
            self.pump_document_imports(ctx);
        }
        ctx.request_repaint();
    }

    /// 每帧与任务结束时调用：串行地把排队文档放到后台转换成 Markdown。
    /// 文档转换（尤其带图片的 Word / 大 PDF）可能几百毫秒以上，不能占住主线程。
    pub(crate) fn pump_document_imports(&mut self, ctx: &egui::Context) {
        self.prune_stale_document_imports();
        self.reclaim_stale_document_import_busy();
        if self.document_import_busy {
            return;
        }
        let Some(path) = self.pending_document_imports.pop_front() else {
            return;
        };
        self.with_document_import_book_raw(|book| {
            book.entries.pop_front();
        });
        let item_guard = WorkspaceGuard::capture();
        if item_guard.verify().is_err() {
            // 锁屏等不可写状态下不启动新转换，把项放回队首等解锁后再处理。
            self.pending_document_imports.push_front(path.clone());
            self.with_document_import_book_raw(|book| {
                book.entries.push_front((path, item_guard));
            });
            return;
        }
        let task_id = self.begin_document_import_task(item_guard.clone());
        self.status = format!("正在从 {} 新建文档…", doc_import::file_label(&path));
        let ctx_for_task = ctx.clone();
        let ctx_for_retry = ctx.clone();
        crate::app::import_flow::collect_document_bytes_batch(
            self,
            ctx.clone(),
            format!("导入文档：{}", doc_import::file_label(&path)),
            vec![path],
            move |app, items| {
                if item_guard.verify().is_err() {
                    app.on_document_import_no_items(task_id, &ctx_for_retry);
                    return;
                }
                let Some((worker_path, bytes)) = items.into_iter().next() else {
                    // 密码框取消或读取失败：复位本代次占用标记并继续处理当前工作区队列里的后续文档。
                    app.on_document_import_no_items(task_id, &ctx_for_retry);
                    return;
                };
                let worker_path_for_done = worker_path.clone();
                let ctx_for_done = ctx_for_task.clone();
                let ctx_for_stale = ctx_for_task.clone();
                let ctx_for_phase1_stale = ctx_for_task.clone();
                let ctx_for_phase1_abort = ctx_for_task.clone();
                let ctx_for_abort = ctx_for_task.clone();
                let guard_for_done = item_guard.clone();
                // 后台只产两阶段纯内存计划，主线程过 WorkspaceGuard 后才入库图片并开新稿。
                app.spawn_guarded_task_with_abort(
                    &ctx_for_task,
                    move || {
                        doc_import::to_draft_plan_with_bytes(&worker_path, &bytes, true)
                            .map_err(|error| format!("{error:#}"))
                    },
                    move |app, result| match result {
                        Ok(plan) => {
                            if guard_for_done.verify().is_err() {
                                app.on_document_import_task_stale(task_id, &ctx_for_done);
                                return;
                            }
                            // 图片入库放到后台 worker 执行，期间保持本代次任务占用避免队列重入。
                            let owner = app.document_import_busy
                                && app.with_document_import_book_raw(|book| {
                                    book.active
                                        .as_ref()
                                        .is_some_and(|active| active.id == task_id)
                                });
                            if !owner {
                                app.prune_stale_document_imports();
                                return;
                            }
                            let path_for_commit = worker_path_for_done.clone();
                            let ctx_spawn = ctx_for_done.clone();
                            let ctx_ok = ctx_for_done.clone();
                            let ctx_err = ctx_for_done.clone();
                            let ctx_stale2 = ctx_for_stale.clone();
                            app.status = format!(
                                "正在导入 {} 的内嵌图片…",
                                doc_import::file_label(&path_for_commit)
                            );
                            app.spawn_guarded_task_with_abort(
                                &ctx_spawn,
                                move || Ok::<_, String>(plan.commit()),
                                move |app, result| match result {
                                    Ok(imported) => {
                                        if app.end_document_import_task_if_owner(task_id) {
                                            app.prune_stale_document_imports();
                                            app.finish_document_import(
                                                &ctx_ok,
                                                &path_for_commit,
                                                Ok(imported),
                                            );
                                        } else {
                                            // 已失去占用：回滚本批新建图片别名，不建稿。
                                            crate::images::discard_refs(&imported.created_images);
                                            app.prune_stale_document_imports();
                                            app.reclaim_stale_document_import_busy();
                                            if !app.document_import_busy {
                                                app.pump_document_imports(&ctx_ok);
                                            }
                                        }
                                    }
                                    Err(error) => {
                                        app.end_document_import_task_if_owner(task_id);
                                        app.prune_stale_document_imports();
                                        app.reclaim_stale_document_import_busy();
                                        app.finish_document_import(
                                            &ctx_err,
                                            &path_for_commit,
                                            Err(error),
                                        );
                                    }
                                },
                                move |app, unadopted| {
                                    if let Ok(imported) = unadopted {
                                        crate::images::discard_refs(&imported.created_images);
                                    }
                                    app.on_document_import_task_stale(task_id, &ctx_stale2);
                                },
                                move |app| {
                                    if app.end_document_import_task_if_owner(task_id) {
                                        app.status =
                                            "文档图片入库后台任务异常中断，请重试。".into();
                                    }
                                    app.prune_stale_document_imports();
                                    if !app.document_import_busy {
                                        app.pump_document_imports(&ctx_for_abort);
                                    }
                                },
                            );
                        }
                        Err(error) => {
                            if app.end_document_import_task_if_owner(task_id) {
                                app.status = format!("从文件新建文档失败：{error}");
                            }
                            app.prune_stale_document_imports();
                            if !app.document_import_busy {
                                app.pump_document_imports(&ctx_for_done);
                            }
                        }
                    },
                    move |app, _unadopted| {
                        app.on_document_import_task_stale(task_id, &ctx_for_phase1_stale);
                    },
                    move |app| {
                        if app.end_document_import_task_if_owner(task_id) {
                            app.status = "文档转换后台任务异常中断，请重试。".into();
                        }
                        app.prune_stale_document_imports();
                        if !app.document_import_busy {
                            app.pump_document_imports(&ctx_for_phase1_abort);
                        }
                    },
                );
            },
        );
    }

    /// 后台转换完成：在主线程开一篇新稿件并切过去，随后接着处理队列里的下一个。
    pub(crate) fn finish_document_import(
        &mut self,
        ctx: &egui::Context,
        path: &std::path::Path,
        result: Result<doc_import::DraftImport, String>,
    ) {
        self.document_import_busy = false;
        match result {
            Ok(imported) => {
                let chars = imported.markdown.chars().count();
                let name = doc_import::file_label(path);
                let session = DraftSession::with_markdown(0, &self.config, imported.markdown);
                self.open_doc(session);
                self.status = format!(
                    "已从 {name} 新建稿件（{chars} 字）：请核对正文结构并补齐左侧文档要素。"
                );
                self.status
                    .push_str(doc_import::import_notice(imported.is_pdf));
                self.status.push_str(&imported.images.notice());
            }
            Err(error) => {
                self.status = format!(
                    "从文件新建文档失败（{}）：{error}",
                    doc_import::file_label(path)
                );
            }
        }
        self.pump_document_imports(ctx);
    }

    pub(crate) fn import_package_dialogs(&mut self, ctx: &egui::Context) {
        if !self.manuscript_import_busy
            && let Some(preview) = self.manuscript_import_preview.as_mut()
        {
            let (width, body) = large_dialog_size(ctx);
            let dialog = modal::dialog(
                ctx,
                egui::Id::unique("manuscript_import_preview"),
                "导入预览",
                width,
                Dismiss::ButtonsOnly,
                |ui| import_preview_form(ui, preview, &self.config, body),
            );
            match dialog.inner {
                Some(true) => self.confirm_import(),
                Some(false) => self.manuscript_import_preview = None,
                None => {}
            }
        }

        if let Some(merge) = self.pending_merge.as_mut() {
            let (width, body) = large_dialog_size(ctx);
            let dialog = modal::dialog(
                ctx,
                egui::Id::unique("manuscript_pending_merge"),
                "继续合并待处理分支",
                width,
                Dismiss::EscOnly,
                |ui| pending_merge_form(ui, merge, &self.config, body),
            );
            if dialog.inner {
                self.confirm_pending_merge();
            } else if dialog.dismissed {
                self.pending_merge = None;
            }
        }
    }

    /// 口令框、导入预览或待处理分支合并框是否开着。开着时新来的包先排队。
    fn import_dialog_open(&self) -> bool {
        self.manuscript_zip_password.is_some()
            || !self.manuscript_zip_password_queue.is_empty()
            || self.manuscript_import_preview.is_some()
            || self.import_preparation.is_some()
            || self.import_auto_probe.is_some()
            || self.pending_merge.is_some()
    }

    /// 每帧调用：上一个包处理完（确认、取消或出错关框）就删掉它的副本，
    /// 再把队列里的下一个切到稿件管理页、弹出口令框。
    pub(crate) fn pump_pending_imports(&mut self) {
        self.prune_stale_document_imports();
        self.reclaim_stale_document_import_busy();
        if self.import_dialog_open() {
            return;
        }
        if let Some(done) = self.active_import.take()
            && let Ok(root) = package_file::staging_root()
        {
            package_file::discard(&done, &root);
        }
        let Some(next) = self.pending_imports.pop_front() else {
            return;
        };
        self.open_page(NavPage::Manuscript);
        self.active_import = Some(next.clone());
        self.start_import_auto_probe(next);
        if !self.pending_imports.is_empty() {
            self.status = format!(
                "这个稿件包处理完后还有 {} 个等待导入。",
                self.pending_imports.len()
            );
        }
    }

    /// 弹口令框前先在后台用「已保存导出密码 → 记住的导入密码」试开容器：
    /// 命中直接进预览；明确不是稿件包（如误拖入的 PDF 7z、词表 7z）不弹密码框直接提示；
    /// 都试不开才弹人工输入密码框。
    fn start_import_auto_probe(&mut self, path: PathBuf) {
        let mut candidates: Vec<String> = Vec::new();
        if let Ok(Some(protection)) = crate::export::protection::Protection::saved_password() {
            let saved = protection.password_text().to_owned();
            if !saved.is_empty() {
                candidates.push(saved);
            }
        }
        if let Some(remembered) = self
            .remembered_zip_password
            .as_deref()
            .filter(|s| !s.is_empty())
            && !candidates.iter().any(|c| c == remembered)
        {
            candidates.push(remembered.to_owned());
        }
        if candidates.is_empty() {
            self.open_zip_password_dialog(ZipPasswordPurpose::Import(path));
            return;
        }
        self.status = "正在检查稿件包并尝试本机已保存的导出密码…".into();
        let (tx, rx) = std::sync::mpsc::channel();
        self.import_auto_probe = Some(ImportAutoProbe {
            path: path.clone(),
            rx,
            guard: WorkspaceGuard::capture(),
        });
        thread::spawn(move || {
            for candidate in &candidates {
                match manuscript_io::probe_package_for_import(&path, candidate) {
                    Ok(()) => {
                        let _ = tx.send(ImportProbeEvent::Opened(candidate.clone()));
                        return;
                    }
                    Err(error) => match error.kind {
                        manuscript_io::PackageProbeKind::WrongPassword => continue,
                        manuscript_io::PackageProbeKind::NotManuscriptPackage => {
                            let _ = tx.send(ImportProbeEvent::Skip(error.detail));
                            return;
                        }
                        manuscript_io::PackageProbeKind::InvalidPackage => {
                            let _ = tx.send(ImportProbeEvent::Skip(error.detail));
                            return;
                        }
                    },
                }
            }
            let _ = tx.send(ImportProbeEvent::NeedPassword);
        });
    }

    fn poll_import_auto_probe(&mut self) {
        let Some(probe) = self.import_auto_probe.take() else {
            return;
        };
        let event = match probe.rx.try_recv() {
            Ok(event) => event,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.import_auto_probe = Some(probe);
                return;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if probe.guard.verify().is_err() {
                    return;
                }
                // 后台探测异常退出时退回手动密码框，不让导入无声消失。
                self.open_zip_password_dialog(ZipPasswordPurpose::Import(probe.path));
                return;
            }
        };
        // 切槽/锁定/换解锁后晚到的自动试密结果不再弹密码框、不进预览。
        if probe.guard.verify().is_err() {
            self.status = "工作区已切换或锁定，已放弃稿件包自动试密结果。".into();
            return;
        }
        match event {
            ImportProbeEvent::Opened(password) => {
                self.prepare_import_manuscript(probe.path, password, false);
                self.status = "已使用本机保存的密码打开稿件包，正在读取导入预览…".into();
            }
            ImportProbeEvent::NeedPassword => {
                self.open_zip_password_dialog(ZipPasswordPurpose::Import(probe.path));
            }
            ImportProbeEvent::Skip(detail) => {
                let name = probe
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| probe.path.display().to_string());
                self.status = format!(
                    "未导入「{name}」：{detail}。如需导入词表、备份或接口配置，请到对应功能页操作。"
                );
            }
        }
    }

    fn prepare_import_manuscript(&mut self, path: PathBuf, password: String, remember: bool) {
        let db_path = match storage::manuscript_db_path() {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("稿件库不可用：{error:#}");
                return;
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let worker_password = password.clone();
        self.import_preparation = Some(ImportPreparation {
            path,
            password,
            remember,
            rx,
            workspace_guard: crate::app::import_flow::WorkspaceGuard::capture(),
        });
        let path = self
            .import_preparation
            .as_ref()
            .expect("刚建立导入预览")
            .path
            .clone();
        self.status = "正在解密并读取稿件包…".into();
        let worker_ctx = crate::app::import_flow::WorkerContextSnapshot::capture();
        thread::spawn(move || {
            let _worker_scope = worker_ctx.enter();
            let result: anyhow::Result<ImportPreview> = (|| {
                manuscript_io::probe_package_for_import(&path, &worker_password)
                    .map_err(anyhow::Error::new)?;
                let manifest = manuscript_io::read_manifest(&path, &worker_password)?;
                let (vocabulary, vocabulary_error) =
                    match manuscript_io::read_vocabulary(&path, &worker_password) {
                        Ok(vocabulary) => (vocabulary, None),
                        Err(error) => (None, Some(format!("{error:#}"))),
                    };
                let mut store = ManuscriptStore::open(&db_path)
                    .with_context(|| format!("无法打开稿件库 {}", db_path.display()))?;
                let relations = manuscript_io::sync::inspect(&mut store, &manifest)?;
                use manuscript_io::sync::{ImportAction, Relationship, default_take_package};
                let package_diffs = relations
                    .iter()
                    .zip(&manifest.records)
                    .map(|(relation, record)| {
                        manuscript_io::sync::package_difference(&store, relation.local_id, record)
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                let actions = relations
                    .iter()
                    .enumerate()
                    .map(|(index, relation)| {
                        let take_package =
                            default_take_package(relation.relationship, package_diffs[index]);
                        match relation.relationship {
                            Relationship::New | Relationship::Legacy
                                if relation.candidates.is_empty() =>
                            {
                                ImportAction::New
                            }
                            Relationship::New | Relationship::Legacy => ImportAction::Skip,
                            Relationship::IncomingAhead | Relationship::Equivalent => {
                                ImportAction::UseIncoming {
                                    take_status: false,
                                    take_package,
                                }
                            }
                            // 内容一样但清单不同、且本机清单为空：采用导入版不会丢任何东西。
                            Relationship::Same
                                if relation.attachments_changed
                                    || take_package
                                    || relation.local_status.is_some_and(|status| {
                                        status != manifest.records[index].status
                                    }) =>
                            {
                                ImportAction::UseIncoming {
                                    take_status: relation.local_status.is_some_and(|status| {
                                        status != manifest.records[index].status
                                    }),
                                    take_package,
                                }
                            }
                            Relationship::Diverged
                                if relation
                                    .proposal
                                    .as_ref()
                                    .is_some_and(|proposal| proposal.conflict_count() == 0) =>
                            {
                                ImportAction::Merge {
                                    choices: Vec::new(),
                                    markdown_override: None,
                                    take_status: false,
                                    take_package,
                                }
                            }
                            Relationship::Diverged | Relationship::NoBase => ImportAction::Pending,
                            Relationship::Archived
                            | Relationship::Same
                            | Relationship::LocalAhead => ImportAction::Skip,
                        }
                    })
                    .collect();
                let manifest_hash =
                    crate::manuscript::sync::bytes_hash(&serde_json::to_vec(&manifest)?);
                let selected = vec![true; manifest.records.len()];
                let reviews = (0..selected.len()).map(|_| None).collect();
                Ok(ImportPreview {
                    manifest,
                    zip_path: path,
                    selected,
                    keyword: String::new(),
                    relations,
                    actions,
                    reviews,
                    manifest_hash,
                    package_diffs,
                    focused: None,
                    merge_vocabulary: vocabulary.is_some(),
                    vocabulary,
                    vocabulary_error,
                    password: worker_password,
                    notice: None,
                })
            })();
            let _ = tx.send(result);
        });
    }

    pub(crate) fn poll_import_preparation(&mut self) {
        self.poll_import_auto_probe();
        let Some(pending) = self.import_preparation.take() else {
            return;
        };
        let result = match pending.rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.import_preparation = Some(pending);
                return;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("稿件包读取任务意外退出"))
            }
        };
        // 工作区已锁定/切槽/写入冻结：晚到的预览与密码错误都不再作用于当前工作区，
        // 尤其不能写「记住密码」或弹密码框。
        if pending.workspace_guard.verify().is_err() {
            self.status = "工作区已切换或锁定，已放弃稿件包读取结果。".into();
            return;
        }
        match result {
            Ok(preview) => {
                self.manuscript_import_preview = Some(preview);
                self.status = "已读取稿件包，请逐篇核对处理方式后确认。".into();
                self.update_remembered_zip_password(pending.remember.then_some(pending.password));
            }
            Err(error) => {
                let probe_kind = error
                    .downcast_ref::<manuscript_io::PackageProbeError>()
                    .map(|e| e.kind);
                let retry_password = match probe_kind {
                    Some(manuscript_io::PackageProbeKind::WrongPassword) => true,
                    Some(_) => false,
                    None => pending.password.is_empty(),
                };
                if retry_password {
                    self.status = format!("读取稿件包失败：{error:#}");
                    let mut dialog =
                        ZipPasswordDialog::new(ZipPasswordPurpose::Import(pending.path), None);
                    dialog.password = pending.password;
                    dialog.remember = pending.remember;
                    dialog.error = Some(self.status.clone());
                    self.enqueue_zip_password_dialog(dialog);
                } else {
                    // 密码已正确但包内无稿件清单或内容损坏：不再弹密码框诱导无限重输。
                    let name = pending
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| pending.path.display().to_string());
                    self.status = format!("未导入「{name}」：{error:#}");
                    if probe_kind == Some(manuscript_io::PackageProbeKind::NotManuscriptPackage) {
                        self.status
                            .push_str("。如需导入词表、备份或接口配置，请到对应功能页操作");
                    }
                }
            }
        }
    }

    pub(crate) fn confirm_import(&mut self) {
        use manuscript_io::sync::ImportAction;
        let Some(mut preview) = self.manuscript_import_preview.take() else {
            return;
        };
        let actions = preview
            .actions
            .iter()
            .enumerate()
            .map(|(index, action)| {
                if preview.selected[index] {
                    action.clone()
                } else {
                    ImportAction::Skip
                }
            })
            .collect::<Vec<_>>();
        let unreviewed = actions.iter().enumerate().find_map(|(index, action)| {
            let ImportAction::Merge {
                choices,
                markdown_override,
                ..
            } = action
            else {
                return None;
            };
            let proposal = preview.relations[index].proposal.as_ref()?;
            let (snapshot, merged, _) = proposal.resolve(choices).ok()?;
            let candidate = markdown_override.as_deref().unwrap_or(&merged);
            let hash = crate::manuscript::sync::payload_hash(&snapshot, candidate, "").ok()?;
            if preview.reviews[index]
                .as_ref()
                .is_some_and(|review| review.hash == hash)
            {
                None
            } else {
                Some(index)
            }
        });
        if let Some(index) = unreviewed {
            preview.focused = Some(index);
            self.status = "请先逐篇查看合并候选和规则复核结果，再确认导入。".into();
            preview.notice = Some(self.status.clone());
            self.manuscript_import_preview = Some(preview);
            return;
        }
        for (action, relation) in actions.iter().zip(&preview.relations) {
            if matches!(
                action,
                ImportAction::UseIncoming { .. } | ImportAction::Merge { .. }
            ) && let Some(id) = relation.local_id
                && self
                    .docs
                    .iter()
                    .any(|doc| doc.manuscript_id == Some(id) && doc.is_dirty())
            {
                self.status = "这篇稿件在起草页有未保存修改，请先保存后再导入。".into();
                preview.notice = Some(self.status.clone());
                self.manuscript_import_preview = Some(preview);
                return;
            }
        }
        if self.any_busy() {
            self.status = "有其他任务正在运行，请完成后再导入。".into();
            preview.notice = Some(self.status.clone());
            self.manuscript_import_preview = Some(preview);
            return;
        }
        // 大包的 PDF/图片读入与整包落库都可能在几百毫秒以上，必须离开主线程；
        // 预览保留在界面状态里，失败时原样恢复。真正开始前先保存一份当前标签
        // 的未保存内容检查（上面已经逐篇拒绝有改动且有冲突的稿件）。
        let db_path = match storage::manuscript_db_path() {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("稿件库不可用：{error:#}");
                preview.notice = Some(self.status.clone());
                self.manuscript_import_preview = Some(preview);
                return;
            }
        };
        let job = ManuscriptImportJob {
            zip_path: preview.zip_path.clone(),
            password: preview.password.clone(),
            manifest_hash: preview.manifest_hash.clone(),
            actions,
            relations: preview.relations.clone(),
        };
        self.manuscript_import_preview = Some(preview);
        self.manuscript_import_busy = true;
        self.status = "正在导入稿件包，请稍候…".into();
        let workspace_slot = storage::current_slot();
        let workspace_unlock = crate::vault::key_handle();
        let worker_ctx = crate::app::import_flow::WorkerContextSnapshot::capture();
        let tx = self.sender.clone();
        thread::spawn(move || {
            // 把父线程完整句柄带进本线程：DEK / slot 一致且 unlock_id 不变。
            let _worker_scope = worker_ctx.enter();
            let ManuscriptImportJob {
                zip_path,
                password,
                manifest_hash,
                actions,
                relations,
            } = job;
            let guard = || {
                anyhow::ensure!(
                    crate::vault::workspace_matches(workspace_unlock.as_ref(), workspace_slot),
                    "工作区已锁定或切换，已取消导入"
                );
                Ok(())
            };
            let result: anyhow::Result<manuscript_io::sync::SyncImportSummary> = (|| {
                let mut store = ManuscriptStore::open(&db_path)
                    .with_context(|| format!("无法打开稿件库 {}", db_path.display()))?;
                manuscript_io::sync::import_with_actions_guarded(
                    &mut store,
                    &zip_path,
                    &password,
                    &manifest_hash,
                    &actions,
                    &relations,
                    guard,
                )
            })();
            let _ = tx.send(WorkerResult::ManuscriptImportDone {
                manifest_hash,
                result: result.map_err(|error| format!("{error:#}")),
            });
        });
    }

    /// 后台导入完成：主线程这里只做标签刷新、词库合并和提示。
    pub(crate) fn apply_manuscript_import_done(
        &mut self,
        manifest_hash: String,
        result: Result<manuscript_io::sync::SyncImportSummary, String>,
    ) {
        self.manuscript_import_busy = false;
        let Some(mut preview) = self.manuscript_import_preview.take() else {
            return;
        };
        if preview.manifest_hash != manifest_hash {
            // 不是当前预览对应的结果（例如期间数据被清空），直接丢弃。
            self.manuscript_import_preview = Some(preview);
            return;
        }
        match result {
            Ok(summary) => {
                self.manuscript_dirty = true;
                for id in &summary.changed_ids {
                    self.refresh_open_manuscript_after_sync(*id);
                    if self
                        .manuscript_detail
                        .as_ref()
                        .is_some_and(|detail| detail.id == *id)
                    {
                        self.refresh_detail(*id);
                    }
                }
                let mut message = format!(
                    "已新建 {} 篇、更新 {} 篇、合并 {} 篇；暂存 {} 条分支，跳过 {} 篇，新增 {} 个 PDF 附件。",
                    summary.created,
                    summary.updated,
                    summary.merged,
                    summary.pending,
                    summary.skipped,
                    summary.pdfs_added
                );
                if let Some(error) = &preview.vocabulary_error {
                    message.push_str(&format!(" 随包词库读取失败：{error}"));
                }
                if preview.merge_vocabulary
                    && let Some(vocabulary) = &preview.vocabulary
                {
                    let mut staged_config = self.config.clone();
                    let report = vocabulary_xlsx::merge(
                        &mut staged_config.vocabulary,
                        vocabulary.entries.clone(),
                    );
                    match report {
                        Err(error) => message.push_str(&format!(" 词库未合并：{error}")),
                        Ok(report) => {
                            if !staged_config.vocabulary.is_empty() {
                                staged_config.vocabulary_setup =
                                    crate::models::VocabularySetupStatus::Completed;
                            }
                            if let Err(error) =
                                crate::units::identity::validate(&staged_config.vocabulary)
                            {
                                message.push_str(&format!(" 词库未合并，校验未通过：{error}"));
                            } else {
                                match storage::save(&staged_config) {
                                    Ok(()) => {
                                        self.vocabulary_dirty = false;
                                        self.config = staged_config;
                                        message.push_str(&format!(
                                            " 词库合并：新增 {}、更新 {}、不变 {} 条。",
                                            report.added, report.updated, report.unchanged
                                        ));
                                    }
                                    Err(error) => message.push_str(&format!(
                                        " 词库未合并，保存失败：{error:#}（请检查配置目录权限）"
                                    )),
                                }
                            }
                        }
                    }
                }
                #[cfg(feature = "task-assistant")]
                let plan_warnings = self.refresh_work_plan_after_sync(Some(&summary.changed_ids));
                #[cfg(not(feature = "task-assistant"))]
                let plan_warnings: Vec<String> = Vec::new();
                if !plan_warnings.is_empty() {
                    message.push_str(&format!(" 工作计划同步提示：{}", plan_warnings.join("；")));
                }
                self.status = message;
            }
            Err(error) => {
                self.status = format!("导入失败：{error}");
                preview.notice = Some(self.status.clone());
                self.manuscript_import_preview = Some(preview);
            }
        }
    }

    /// 导入进行中的全局遮罩：挡住重复确认、切标签或编辑正在被导入的稿件。
    pub(crate) fn manuscript_import_busy_window(&mut self, ctx: &egui::Context) {
        if !self.manuscript_import_busy {
            return;
        }
        let _ = modal::dialog(
            ctx,
            egui::Id::unique("manuscript_import_busy"),
            "正在导入稿件包",
            420.0,
            Dismiss::ButtonsOnly,
            |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在写入稿件、版本、附件与图片，请稍候…");
                });
            },
        );
    }

    pub(crate) fn open_pending_merge(&mut self, id: i64, head: &str) {
        let result = self
            .manuscript_store
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))
            .and_then(|store| manuscript_io::sync::inspect_pending(store, id, head));
        match result {
            Ok(preview) => {
                let choices = vec![false; preview.proposal.conflict_count()];
                self.pending_merge = Some(PendingMergeDialog {
                    manuscript_id: id,
                    preview,
                    choices,
                    markdown_override: None,
                    take_status: false,
                    review: None,
                    notice: None,
                });
                self.status = "已打开待处理分支的合并预览。".into();
            }
            Err(error) => self.status = format!("无法打开待处理分支：{error:#}"),
        }
    }

    pub(crate) fn confirm_pending_merge(&mut self) {
        let Some(mut dialog) = self.pending_merge.take() else {
            return;
        };
        let reviewed = dialog
            .preview
            .proposal
            .resolve(&dialog.choices)
            .ok()
            .and_then(|(snapshot, merged, _)| {
                let candidate = dialog.markdown_override.as_deref().unwrap_or(&merged);
                crate::manuscript::sync::payload_hash(&snapshot, candidate, "").ok()
            })
            .is_some_and(|hash| {
                dialog
                    .review
                    .as_ref()
                    .is_some_and(|review| review.hash == hash)
            });
        if !reviewed {
            self.status = "合并候选已变化，请先查看最新复核结果。".into();
            dialog.notice = Some(self.status.clone());
            self.pending_merge = Some(dialog);
            return;
        }
        let id = dialog.manuscript_id;
        if self
            .docs
            .iter()
            .any(|doc| doc.manuscript_id == Some(id) && doc.is_dirty())
        {
            self.status = "稿件在起草页有未保存修改，请先保存后再合并。".into();
            dialog.notice = Some(self.status.clone());
            self.pending_merge = Some(dialog);
            return;
        }
        let result = self
            .manuscript_store
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))
            .and_then(|store| {
                manuscript_io::sync::merge_pending(
                    store,
                    id,
                    &dialog.preview,
                    &dialog.choices,
                    dialog.markdown_override.as_deref(),
                    dialog.take_status,
                )
            });
        match result {
            Ok(()) => {
                self.manuscript_dirty = true;
                self.refresh_open_manuscript_after_sync(id);
                if self
                    .manuscript_detail
                    .as_ref()
                    .is_some_and(|detail| detail.id == id)
                {
                    self.refresh_detail(id);
                }
                #[cfg(feature = "task-assistant")]
                let plan_warnings = self.refresh_work_plan_after_sync(Some(&[id]));
                #[cfg(not(feature = "task-assistant"))]
                let plan_warnings: Vec<String> = Vec::new();
                self.status = if plan_warnings.is_empty() {
                    "待处理分支已合并为新的可见版本。".into()
                } else {
                    format!(
                        "待处理分支已合并为新的可见版本。工作计划同步提示：{}",
                        plan_warnings.join("；")
                    )
                };
            }
            Err(error) => {
                self.status = format!("合并待处理分支失败：{error:#}");
                dialog.notice = Some(self.status.clone());
                self.pending_merge = Some(dialog);
            }
        }
    }

    pub(crate) fn refresh_open_manuscript_after_sync(&mut self, id: i64) {
        let record = self
            .manuscript_store
            .as_mut()
            .and_then(|store| store.get_for_editor(id).ok().flatten());
        let Some(record) = record else {
            return;
        };
        for doc in &mut self.docs {
            if doc.manuscript_id == Some(id) {
                let key = doc.key;
                let mut session = DraftSession::from_parts(
                    key,
                    Some(id),
                    record.snapshot.clone(),
                    record.content_markdown.clone(),
                );
                session.record_status = record.status;
                session.mark_saved();
                *doc = session;
            }
        }
    }

    fn read_detail_pdf(&mut self, id: i64) -> Option<(String, Vec<u8>)> {
        let detail = self.manuscript_detail.as_ref()?;
        let store = self.manuscript_store.as_ref()?;
        match store.pdf_content(detail.id, id) {
            Ok(Some(pdf)) => Some(pdf),
            Ok(None) => {
                self.status = "附件不存在或已被删除。".into();
                None
            }
            Err(error) => {
                self.status = format!("读取 PDF 附件失败：{error:#}");
                None
            }
        }
    }

    pub(crate) fn open_pdf_attachment(&mut self, id: i64) {
        let sensitivity = self
            .manuscript_detail
            .as_ref()
            .filter(|detail| detail.pdfs.iter().any(|attachment| attachment.id == id))
            .map(|detail| {
                crate::export::pipeline::policy::Sensitivity::from_markings([detail
                    .snapshot
                    .security_marking()
                    .0])
            })
            .unwrap_or(crate::export::pipeline::policy::Sensitivity::Classified);
        if let Some((title, bytes)) = self.read_detail_pdf(id) {
            self.open_pdf_memory(id, title, bytes, sensitivity);
        }
    }

    pub(crate) fn save_pdf_attachment(&mut self, id: i64) {
        let Some((file_name, bytes)) = self.read_detail_pdf(id) else {
            return;
        };
        // 附件跟着所属稿件的密级走；认不出所属稿件时按涉密处理。
        let marking = self
            .manuscript_detail
            .as_ref()
            .filter(|detail| detail.pdfs.iter().any(|pdf| pdf.id == id))
            .map(|detail| detail.snapshot.security_marking().0.to_owned());
        let sensitivity = match marking.as_deref() {
            Some(marking) => Sensitivity::from_markings([marking]),
            None => Sensitivity::Classified,
        };
        let stem = Path::new(&file_name)
            .file_stem()
            .and_then(|part| part.to_str())
            .filter(|part| !part.is_empty())
            .unwrap_or("附件")
            .to_owned();
        let entry_name = if file_name.to_ascii_lowercase().ends_with(".pdf") {
            file_name.clone()
        } else {
            format!("{file_name}.pdf")
        };
        let operation = format!("另存 PDF 附件：{file_name}");
        let mut request = ExportRequest::new(
            operation,
            format!("另存 PDF 附件《{file_name}》"),
            sensitivity,
            stem,
        )
        .with_memory_job(move |_input, _progress| Ok(vec![(entry_name, bytes)]));
        request.native_ext = "pdf";
        request.expected_single = true;
        request.destination_offer = DestinationOffer::Local;
        request.password_offer = PasswordOffer::Export;
        request.seal_offer = SealOffer::Auto {
            allow_native: true,
            allow_archive7z: true,
        };
        self.open_export_session(&egui::Context::default(), request);
    }
}

/// 导出范围内稿件密级汇总；空范围按涉密处理（仅影响提示与默认封装，封装策略仍由权限矩阵决定）。
fn package_sensitivity(markings: Vec<String>) -> Sensitivity {
    if markings.is_empty() {
        return Sensitivity::Classified;
    }
    Sensitivity::from_markings(markings.iter().map(String::as_str))
}

fn pdf_failure_details(failed: &[(String, String)]) -> String {
    if failed.is_empty() {
        return String::new();
    }
    let mut text = String::from("\n以下稿件未完整导出：\n");
    text.push_str(
        &failed
            .iter()
            .take(5)
            .map(|(title, reason)| format!("{title}：{reason}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let more = failed.len().saturating_sub(5);
    if more > 0 {
        text.push_str(&format!("\n另有 {more} 篇原因略。"));
    }
    text
}

/// 清掉旧版崩溃/强杀残留的 PDF 预览副本；新版内存预览不再生成这些文件。
/// 只删缓存目录 `pdf-preview/` 下自己的 `manuscript_<id>_<id>.pdf` 命名，
/// 不碰用户的任何文件。
pub(crate) fn purge_stale_preview_pdfs() {
    // 旧版 PDF 预览副本。
    let Ok(dir) = crate::storage::cache_dir().map(|dir| dir.join("pdf-preview")) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("manuscript_") && name.ends_with(".pdf") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let _ = std::fs::remove_dir(&dir);
    // 打印用的中性副本在正常路径由 RAII 删除；崩溃/强杀后可能残留一份明文 PDF。
    let _ = purge_staged_print_files();
}

/// 清理所有「应用自己管理的明文缓存」：旧版 PDF 预览副本、打印送打副本。
/// 启动期（解锁前）与锁定/退出都调用一次，不需要密钥；只删应用自己的
/// 缓存子目录，不碰用户文件。
pub(crate) fn purge_plaintext_caches() {
    purge_stale_preview_pdfs();
    let _ = purge_staged_print_files();
    // 花脸稿打印预览（含《份号清单.txt》）。
    crate::redline::purge_redline_previews();
    // `.gwx` 导入的暂存副本：内容是包密文，但副本文件名沿用原件（磁盘上仍是
    // 明文元数据）。锁定、启动与退出都不该留下它；需要导入时会重新复制。
    if let Ok(root) = crate::package_file::staging_root() {
        crate::package_file::clear_staging(&root);
    }
    // 崩溃留下的原子写临时文件（`.tmpXXXXXX`）可能是明文配置/密钥副本：
    // 以后启用应用锁也不会被迁移扫描认出来，必须在这里清掉。
    if let Ok(dir) = crate::storage::config_dir() {
        crate::storage::remove_stale_write_temp_files(&dir);
    }
}

/// 清掉崩溃残留的送打副本（`缓存目录/print/<uuid>.pdf`）。只删这个目录里的
/// `*.pdf`，不碰用户文件。
fn purge_staged_print_files() -> std::io::Result<()> {
    let Ok(dir) = crate::storage::cache_dir().map(|dir| dir.join("print")) else {
        return Ok(());
    };
    let entries = std::fs::read_dir(&dir)?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            let _ = std::fs::remove_file(&path);
        }
    }
    let _ = std::fs::remove_dir(&dir);
    Ok(())
}

/// 一次拖放里的文件按用途分好的三类。
#[derive(Debug, Default, PartialEq, Eq)]
struct DroppedPaths {
    packages: Vec<PathBuf>,
    plan_excels: Vec<PathBuf>,
    documents: Vec<PathBuf>,
    unsupported: Vec<String>,
}

fn is_xlsx_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"))
}

pub(crate) fn should_route_xlsx_to_plan(
    active_tab_is_plan: bool,
    manuscript_section_is_plan: bool,
) -> bool {
    active_tab_is_plan || manuscript_section_is_plan
}

/// 文件扩展名优先认稿件包；文档要求是存在的普通文件（拖入文件夹不当作文档）。
fn classify_dropped_paths(paths: Vec<PathBuf>, route_xlsx_to_plan: bool) -> DroppedPaths {
    let mut out = DroppedPaths::default();
    for path in paths {
        if package_file::is_package_path(&path) {
            out.packages.push(path);
        } else if route_xlsx_to_plan && is_xlsx_path(&path) && path.is_file() {
            out.plan_excels.push(path);
        } else if doc_import::is_document_path(&path) && path.is_file() {
            out.documents.push(path);
        } else {
            out.unsupported.push(doc_import::file_label(&path));
        }
    }
    out
}

/// 把主题色按绝对透明度重组成带 alpha 的颜色。
fn with_alpha(color: egui::Color32, alpha: u8) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// 按缩放后的透明度换算 0–255。
fn scaled_alpha(alpha: u8, opacity: f32) -> u8 {
    (f32::from(alpha) * opacity.clamp(0.0, 1.0)).round() as u8
}

/// 拖入文档悬停在窗口上时的整窗设计：暗化遮罩 + 强调色取景框 + 居中卡片。
/// 卡片上依次是图标徽章、标题与说明、三种常用格式的小卡片、正在拖动的文件名
/// 和底部提示；按 `opacity`（0–1）淡入并轻微上浮。
fn paint_document_drop_hint(ctx: &egui::Context, names: &[String], opacity: f32, plan_excel: bool) {
    if opacity <= 0.01 {
        return;
    }
    let screen = ctx.content_rect();
    if screen.width() < 80.0 || screen.height() < 80.0 {
        return;
    }
    let accent = theme::accent();
    let text_main = theme::text();
    let text_soft = theme::text_soft();
    let text_muted = theme::text_muted();
    let radius = theme::chrome_radius(18);
    let inner_radius = theme::chrome_radius(12);

    // 先在卡片外算好文字与尺寸（Galley 不依赖卡片位置），再统一决定卡片高度。
    let card_w = (screen.width() - 56.0).clamp(320.0, 560.0);
    let text_w = card_w - 64.0;
    let title_color = with_alpha(text_main, scaled_alpha(255, opacity));
    let soft_color = with_alpha(text_soft, scaled_alpha(235, opacity));
    let muted_color = with_alpha(text_muted, scaled_alpha(220, opacity));
    let accent_color = with_alpha(accent, scaled_alpha(255, opacity));

    egui::Area::new(egui::Id::unique("gw-document-drop-hint"))
        .order(egui::Order::Tooltip)
        .fixed_pos(screen.min)
        .interactable(false)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let painter = ui.painter();

            // 整窗暗化与内缩取景框，让「整个窗口都能接住文档」一眼可见。
            painter.rect_filled(
                screen,
                0.0,
                egui::Color32::from_rgba_unmultiplied(10, 14, 22, scaled_alpha(156, opacity)),
            );
            let guide = screen.shrink(16.0);
            painter.rect_stroke(
                guide,
                radius,
                egui::Stroke::new(1.5, with_alpha(accent, scaled_alpha(120, opacity))),
                egui::StrokeKind::Inside,
            );

            let title_text = if plan_excel {
                "松开导入工作计划 Excel（先预览后确认）"
            } else {
                "松开即新建文档"
            };
            let title = painter.layout_no_wrap(
                title_text.to_owned(),
                egui::FontId::new(24.0, egui::FontFamily::Name(theme::FONT_BOLD.into())),
                title_color,
            );
            let subtitle = painter.layout(
                if plan_excel {
                    "识别年度路线图或周工作计划工作簿，先展示导入预览，确认后才写入计划库"
                        .to_owned()
                } else {
                    "按「从文件新建文档」打开为独立的新稿件标签，自动转换并保留原文件".to_owned()
                },
                egui::FontId::proportional(13.0),
                soft_color,
                text_w,
            );
            let formats = painter.layout_no_wrap(
                if plan_excel {
                    "支持 .xlsx 周工作计划、单周报表与年度路线图工作簿".to_owned()
                } else {
                    "也支持 PDF、Excel、PPT、RTF、EPUB 等文档格式".to_owned()
                },
                egui::FontId::proportional(11.5),
                muted_color,
            );
            let file_line = if names.is_empty() {
                None
            } else {
                let text = if names.len() == 1 {
                    if plan_excel {
                        format!("将预览：{}", truncate_file_name(&names[0], 40))
                    } else {
                        format!("将打开：{}", truncate_file_name(&names[0], 40))
                    }
                } else if plan_excel {
                    format!("将先预览第 1 份（共 {} 份 Excel）", names.len())
                } else {
                    format!("将打开 {} 个文件，分别建为新文档", names.len())
                };
                Some(painter.layout_no_wrap(text, egui::FontId::proportional(13.0), accent_color))
            };
            let hint = painter.layout_no_wrap(
                if plan_excel {
                    "松开鼠标打开导入预览 · 非计划页拖入 Excel 仍按公文文档处理".to_owned()
                } else {
                    "松开鼠标开始转换 · 可同时拖入多个文件".to_owned()
                },
                egui::FontId::proportional(11.5),
                muted_color,
            );

            let badge_size = 64.0;
            let tile_h = 52.0;
            let gap_title = 14.0;
            let gap_subtitle = 6.0;
            let gap_tiles = 18.0;
            let gap_formats = 12.0;
            let gap_file = 10.0;
            let gap_hint = 8.0;
            let padding_top = 26.0;
            let padding_bottom = 22.0;
            let content_h = padding_top
                + badge_size
                + gap_title
                + title.size().y
                + gap_subtitle
                + subtitle.size().y
                + gap_tiles
                + tile_h
                + gap_formats
                + formats.size().y
                + file_line
                    .as_ref()
                    .map_or(0.0, |line| gap_file + line.size().y)
                + gap_hint
                + hint.size().y
                + padding_bottom;
            let slide = (1.0 - opacity.clamp(0.0, 1.0)) * 18.0;
            let card = egui::Rect::from_center_size(
                screen.center() + egui::vec2(0.0, slide),
                egui::vec2(card_w, content_h),
            );
            painter.add(
                theme::float_shadow(if theme::current().dark { 110 } else { 46 })
                    .as_shape(card, radius),
            );
            painter.rect_filled(
                card,
                radius,
                with_alpha(theme::surface(), scaled_alpha(255, opacity)),
            );
            painter.rect_stroke(
                card,
                radius,
                egui::Stroke::new(1.5, with_alpha(accent, scaled_alpha(210, opacity))),
                egui::StrokeKind::Inside,
            );

            let center_x = card.center().x;
            let mut y = card.top() + padding_top;

            // 图标徽章：强调色淡底圆角方块 + FileUp 线稿图标。
            let badge = egui::Rect::from_min_size(
                egui::pos2(center_x - badge_size / 2.0, y),
                egui::vec2(badge_size, badge_size),
            );
            painter.rect_filled(
                badge,
                theme::chrome_radius(20),
                with_alpha(theme::accent_soft(), scaled_alpha(255, opacity)),
            );
            painter.rect_stroke(
                badge,
                theme::chrome_radius(20),
                egui::Stroke::new(1.5, with_alpha(accent, scaled_alpha(110, opacity))),
                egui::StrokeKind::Inside,
            );
            let icon_size = 34.0;
            theme::Icon::FileUp
                .image_sized(icon_size)
                .tint(accent_color)
                .paint_at(
                    ui,
                    egui::Rect::from_center_size(badge.center(), egui::vec2(icon_size, icon_size)),
                );
            y += badge_size + gap_title;

            let title_h = title.size().y;
            paint_centered_galley(painter, &title, center_x, y, title_color);
            y += title_h + gap_subtitle;
            paint_centered_galley(painter, &subtitle, center_x, y, soft_color);
            y += subtitle.size().y + gap_tiles;

            // 三种常用格式的小卡片：扩展名在上，格式名在下。
            let tiles = [(".md", "Markdown"), (".docx", "Word"), (".txt", "纯文本")];
            let tile_gap = 8.0;
            let tiles_w = text_w.clamp(240.0, 336.0);
            let tile_w = (tiles_w - tile_gap * 2.0) / 3.0;
            let tiles_left = center_x - tiles_w / 2.0;
            for (index, (extension, label)) in tiles.iter().enumerate() {
                let tile = egui::Rect::from_min_size(
                    egui::pos2(tiles_left + index as f32 * (tile_w + tile_gap), y),
                    egui::vec2(tile_w, tile_h),
                );
                painter.rect_filled(
                    tile,
                    inner_radius,
                    with_alpha(theme::accent_soft(), scaled_alpha(220, opacity)),
                );
                painter.rect_stroke(
                    tile,
                    inner_radius,
                    egui::Stroke::new(1.0, with_alpha(accent, scaled_alpha(70, opacity))),
                    egui::StrokeKind::Inside,
                );
                let ext_galley = painter.layout_no_wrap(
                    (*extension).to_owned(),
                    egui::FontId::new(15.0, egui::FontFamily::Name(theme::FONT_BOLD.into())),
                    accent_color,
                );
                let label_galley = painter.layout_no_wrap(
                    (*label).to_owned(),
                    egui::FontId::proportional(11.0),
                    soft_color,
                );
                let ext_y = tile.top() + 9.0;
                paint_centered_galley(painter, &ext_galley, tile.center().x, ext_y, accent_color);
                paint_centered_galley(
                    painter,
                    &label_galley,
                    tile.center().x,
                    tile.top() + 30.0,
                    soft_color,
                );
            }
            y += tile_h + gap_formats;

            paint_centered_galley(painter, &formats, center_x, y, muted_color);
            y += formats.size().y;
            if let Some(line) = file_line {
                y += gap_file;
                paint_centered_galley(painter, &line, center_x, y, accent_color);
                y += line.size().y;
            }
            y += gap_hint;
            paint_centered_galley(painter, &hint, center_x, y, muted_color);
        });
}

/// 居中画一把 galley，返回它的高度。
fn paint_centered_galley(
    painter: &egui::Painter,
    galley: &std::sync::Arc<egui::Galley>,
    center_x: f32,
    top: f32,
    color: egui::Color32,
) -> f32 {
    let size = galley.size();
    painter.galley(
        egui::pos2(center_x - size.x / 2.0, top),
        galley.clone(),
        color,
    );
    size.y
}

/// 过长的拖入文件名保留头尾，避免把卡片撑宽。
fn truncate_file_name(name: &str, max_chars: usize) -> String {
    let count = name.chars().count();
    if count <= max_chars || max_chars < 7 {
        return name.to_owned();
    }
    let head: String = name.chars().take(max_chars / 2 - 1).collect();
    let tail: String = name
        .chars()
        .skip(count - (max_chars - head.chars().count() - 1))
        .collect();
    format!("{head}…{tail}")
}

/// 拖着稿件包悬停在窗口上时的整窗提示：半透明遮罩 + 居中包图标徽章卡片。
fn paint_drop_hint(ctx: &egui::Context) {
    let screen = ctx.content_rect();
    if screen.width() < 80.0 || screen.height() < 80.0 {
        return;
    }
    let accent = theme::accent();
    egui::Area::new(egui::Id::unique("gw-package-drop-hint"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .interactable(false)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let painter = ui.painter();
            painter.rect_filled(screen, 0.0, egui::Color32::from_black_alpha(96));

            let text = painter.layout_no_wrap(
                "松开即导入稿件包".to_owned(),
                egui::FontId::proportional(18.0),
                theme::text(),
            );
            let badge_size = 56.0;
            let icon_size = 30.0;
            let padding_top = 22.0;
            let gap = 12.0;
            let padding_bottom = 20.0;
            let card_w = (text.size().x + 96.0).max(280.0);
            let card_h = padding_top + badge_size + gap + text.size().y + padding_bottom;
            let card = egui::Rect::from_center_size(screen.center(), egui::vec2(card_w, card_h));
            let radius = theme::chrome_radius(14);
            painter.rect_filled(card, radius, theme::surface());
            painter.rect_stroke(
                card,
                radius,
                egui::Stroke::new(1.5, accent),
                egui::StrokeKind::Inside,
            );

            // 圆角徽章：强调色淡底方块 + PackageOpen 官方线稿图标。
            let badge = egui::Rect::from_center_size(
                egui::pos2(card.center().x, card.top() + padding_top + badge_size / 2.0),
                egui::vec2(badge_size, badge_size),
            );
            painter.rect_filled(badge, theme::chrome_radius(16), theme::accent_soft());
            painter.rect_stroke(
                badge,
                theme::chrome_radius(16),
                egui::Stroke::new(1.0, with_alpha(accent, 115)),
                egui::StrokeKind::Inside,
            );
            theme::Icon::PackageOpen
                .image_sized(icon_size)
                .tint(accent)
                .paint_at(
                    ui,
                    egui::Rect::from_center_size(badge.center(), egui::vec2(icon_size, icon_size)),
                );
            painter.galley(
                egui::pos2(card.center().x - text.size().x / 2.0, badge.bottom() + gap),
                text,
                theme::text(),
            );
        });
}

#[cfg(test)]
mod package_import_auto_password_tests {
    use super::*;
    use crate::app::management_samples::fixture;
    use crate::export::protection::ExportPolicy;
    use crate::manuscript::NewManuscript;
    use std::time::{Duration, Instant};

    struct EnvGuard;
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            crate::vault::clear_key_handle();
            crate::storage::set_writes_blocked(false);
            storage::set_test_config_dir(None);
        }
    }

    fn setup_saved_password_workspace() -> (tempfile::TempDir, EnvGuard) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        storage::set_test_config_dir(Some(cfg));
        crate::vault::clear_key_handle();
        crate::vault::set_key_handle([88; 32], false);
        ExportPolicy {
            enabled: true,
            password: "Jade!River7Cloud".into(),
        }
        .save(&crate::vault::key_handle().unwrap())
        .unwrap();
        (dir, EnvGuard)
    }

    #[test]
    fn stale_import_preparation_is_discarded_without_remembering_password() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        storage::set_test_config_dir(Some(cfg));
        crate::vault::clear_key_handle();
        crate::storage::set_writes_blocked(false);
        let _env = EnvGuard;
        let mut app = fixture();
        let (tx, rx) = std::sync::mpsc::channel();
        app.import_preparation = Some(crate::app::manuscript_ui::ImportPreparation {
            path: dir.path().join("pkg.gwx"),
            password: "secret".into(),
            remember: true,
            rx,
            workspace_guard: crate::app::import_flow::WorkspaceGuard::capture(),
        });
        // 锁定前会先置写入冻结，使旧守卫 verify 失败；模拟晚到的错密码结果。
        crate::storage::set_writes_blocked(true);
        tx.send(Err(anyhow::anyhow!("密码错误"))).unwrap();
        drop(tx);
        app.poll_import_preparation();
        assert!(app.import_preparation.is_none());
        assert!(app.manuscript_import_preview.is_none());
        assert!(
            app.manuscript_zip_password.is_none(),
            "过期结果不能再弹密码框"
        );
        assert!(
            !crate::storage::slot_file(".zip-password").unwrap().exists(),
            "过期结果不能写记住的密码"
        );
        crate::storage::set_writes_blocked(false);
    }

    fn wait_for_import_state(app: &mut crate::app::GongwenApp, timeout_ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            app.poll_import_preparation();
            app.pump_pending_imports();
            if app.manuscript_import_preview.is_some() || app.manuscript_zip_password.is_some() {
                return;
            }
            if Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn package_export_selected_saves_only_selected_dirty_manuscripts() {
        use crate::draft_page::DraftSession;
        let (_dir, _guard) = setup_saved_password_workspace();
        let db_path = storage::manuscript_db_path().unwrap();
        let mut store = ManuscriptStore::open(&db_path).unwrap();
        let id1 = store
            .create(
                &NewManuscript {
                    content_markdown: "# 稿一\n\n原文一".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let id2 = store
            .create(
                &NewManuscript {
                    content_markdown: "# 稿二\n\n原文二".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        drop(store);

        let mut app = fixture();
        app.manuscript_store = Some(ManuscriptStore::open(&db_path).unwrap());
        for id in [id1, id2] {
            let store = ManuscriptStore::open(&db_path).unwrap();
            let record = store.get_for_editor(id).unwrap().unwrap();
            drop(store);
            let session =
                DraftSession::from_parts(0, Some(id), record.snapshot, record.content_markdown);
            app.open_doc(session);
        }
        // 在 open_doc（其内部会建立保存基线）之后再写入编辑，确保两份均为脏稿。
        for doc in app.docs.iter_mut().filter(|d| d.manuscript_id.is_some()) {
            doc.generated_markdown = format!("{}\n\n未保存的新增段落", doc.generated_markdown);
            assert!(doc.is_dirty(), "open_doc 后注入修改应使文档变脏");
        }

        app.open_package_export_session(
            PackageExportSource::Selected(vec![id1]),
            "按所选导出".into(),
            Sensitivity::Unclassified { internal: false },
        );
        let before = app
            .take_export_before_run_for_test()
            .expect("before_run 已设置");
        before(&mut app).expect("保存所选脏稿应成功");
        app.manuscript_package_export_busy = false;

        let store = ManuscriptStore::open(&db_path).unwrap();
        let md1 = store.get_for_editor(id1).unwrap().unwrap().content_markdown;
        let md2 = store.get_for_editor(id2).unwrap().unwrap().content_markdown;
        assert!(
            md1.contains("未保存的新增段落"),
            "所选稿一的修改应入库：{md1}"
        );
        assert!(
            !md2.contains("未保存的新增段落"),
            "未选中的稿二不能被顺带落库：{md2}"
        );
        assert!(
            app.docs
                .iter()
                .find(|d| d.manuscript_id == Some(id2))
                .unwrap()
                .is_dirty()
        );
    }

    #[test]
    fn gwx_exported_with_saved_export_password_imports_without_password_prompt() {
        let (dir, _guard) = setup_saved_password_workspace();
        let db_path = storage::manuscript_db_path().unwrap();
        let mut store = ManuscriptStore::open(&db_path).unwrap();
        let id = store
            .create(
                &NewManuscript {
                    content_markdown: "# 同步测试\n\n正文".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let pkg_path = dir.path().join("导出稿件.gwx");
        manuscript_io::export_zip_selected(
            &mut store,
            &[id],
            &[],
            &pkg_path,
            "Jade!River7Cloud",
            false,
        )
        .unwrap();

        let staged =
            package_file::stage(&pkg_path, &package_file::staging_root().unwrap()).unwrap();
        let mut app = fixture();
        app.pending_imports.push_back(staged);
        app.pump_pending_imports();
        assert!(
            app.manuscript_zip_password.is_none(),
            "有已保存导出密码时不得立刻弹密码框，应先后台自动尝试"
        );
        wait_for_import_state(&mut app, 8000);
        assert!(
            app.manuscript_import_preview.is_some(),
            "默认导出密码加密的 .gwx 应无需手输密码直接进预览，status={}，zip_dialog={}",
            app.status,
            app.manuscript_zip_password.is_some()
        );
        assert!(app.manuscript_zip_password.is_none());
    }

    #[test]
    fn non_manuscript_7z_with_saved_password_is_not_trapped_in_password_loop() {
        let (dir, _guard) = setup_saved_password_workspace();
        let other_path = dir.path().join("批量PDF集合.7z");
        let bytes = crate::export::pipeline::archive7z::encode_archive_memory(
            vec![("a.pdf".to_owned(), b"%PDF-1.4 fake".to_vec())],
            "Jade!River7Cloud",
        )
        .unwrap();
        std::fs::write(&other_path, bytes).unwrap();

        let staged =
            package_file::stage(&other_path, &package_file::staging_root().unwrap()).unwrap();
        let mut app = fixture();
        app.pending_imports.push_back(staged);
        app.pump_pending_imports();
        // 给探测线程留足时间，再连续泵多帧确认不会弹密码框也不会反复重试。
        for _ in 0..100 {
            app.poll_import_preparation();
            app.pump_pending_imports();
            std::thread::sleep(Duration::from_millis(10));
            assert!(
                app.manuscript_zip_password.is_none(),
                "非稿件 7z 不得弹出口令框，status={}",
                app.status
            );
        }
        assert!(app.manuscript_import_preview.is_none());
        assert!(
            app.active_import.is_none(),
            "跳过后暂存副本应由后续 pump 清理"
        );
        assert!(app.status.contains("未导入"), "status={}", app.status);
    }
}

#[cfg(test)]
mod document_drop_tests {
    use super::*;
    use crate::app::management_samples::fixture;

    #[test]
    fn document_extensions_match_the_new_from_file_menu() {
        for name in ["通知.md", "报告.docx", "备注.txt", "材料.pdf"] {
            assert!(
                doc_import::is_document_path(std::path::Path::new(name)),
                "{name}"
            );
        }
        for name in ["稿件.gwx", "备份.zip", "图片.png", "没有扩展名"] {
            assert!(
                !doc_import::is_document_path(std::path::Path::new(name)),
                "{name}"
            );
        }
    }

    #[test]
    fn dropped_files_are_split_into_packages_documents_and_unsupported() {
        let root = std::env::temp_dir().join(format!(
            "gongwen-document-drop-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let md = root.join("通知.md");
        let docx = root.join("报告.docx");
        let txt = root.join("备注.txt");
        let package = root.join("稿件.gwx");
        let image = root.join("图片.png");
        let folder = root.join("文件夹.md");
        for file in [&md, &docx, &txt, &package, &image] {
            std::fs::write(file, b"test").unwrap();
        }
        std::fs::create_dir(&folder).unwrap();
        let classified = classify_dropped_paths(
            vec![
                md.clone(),
                package.clone(),
                folder,
                docx.clone(),
                image,
                txt.clone(),
            ],
            false,
        );
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(classified.documents, vec![md, docx, txt]);
        assert_eq!(classified.packages, vec![package]);
        assert!(classified.plan_excels.is_empty());
        assert_eq!(classified.unsupported, vec!["文件夹.md", "图片.png"]);
    }

    #[test]
    fn xlsx_drops_route_to_plan_preview_only_in_plan_context() {
        assert!(should_route_xlsx_to_plan(true, false));
        assert!(should_route_xlsx_to_plan(false, true));
        assert!(!should_route_xlsx_to_plan(false, false));

        let root =
            std::env::temp_dir().join(format!("gongwen-xlsx-drop-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let xlsx = root.join("周工作计划.xlsx");
        let docx = root.join("通知.docx");
        std::fs::write(&xlsx, b"xlsx").unwrap();
        std::fs::write(&docx, b"docx").unwrap();

        let plan_ctx = classify_dropped_paths(vec![xlsx.clone(), docx.clone()], true);
        assert_eq!(plan_ctx.plan_excels, vec![xlsx.clone()]);
        assert_eq!(
            plan_ctx.documents,
            vec![docx.clone()],
            "Word 文档仍走文档导入"
        );
        assert!(plan_ctx.unsupported.is_empty());

        let doc_ctx = classify_dropped_paths(vec![xlsx.clone()], false);
        assert_eq!(
            doc_ctx.documents,
            vec![xlsx.clone()],
            "非计划上下文保留原公文导入行为"
        );
        assert!(doc_ctx.plan_excels.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn imported_document_opens_as_a_new_tab() {
        let mut app = fixture();
        app.document_import_busy = true;
        let before = app.docs.len();
        app.finish_document_import(
            &egui::Context::default(),
            std::path::Path::new("通知.md"),
            Ok(doc_import::DraftImport {
                markdown: "# 通知\n\n正文内容".into(),
                images: doc_import::embedded::ImageReport::default(),
                created_images: Vec::new(),
                is_pdf: false,
            }),
        );
        assert_eq!(app.docs.len(), before + 1);
        assert_eq!(app.doc().generated_markdown, "# 通知\n\n正文内容");
        assert!(!app.document_import_busy);
        assert!(app.status.contains("已从 通知.md 新建稿件"));
    }

    #[test]
    fn failed_document_import_keeps_current_document_and_reports_error() {
        let mut app = fixture();
        app.document_import_busy = true;
        let before = app.docs.len();
        app.finish_document_import(
            &egui::Context::default(),
            std::path::Path::new("坏文件.docx"),
            Err("无法识别文件内容".into()),
        );
        assert_eq!(app.docs.len(), before);
        assert!(!app.document_import_busy);
        assert!(app.status.contains("从文件新建文档失败（坏文件.docx）"));
    }

    fn wrong_slot_guard(current: &WorkspaceGuard) -> WorkspaceGuard {
        let mut wrong = current.clone();
        wrong.slot = if current.slot == storage::DataSlot::Real {
            storage::DataSlot::Decoy
        } else {
            storage::DataSlot::Real
        };
        wrong
    }

    #[test]
    fn stale_auto_probe_cannot_open_password_dialog_or_overwrite_workspace() {
        let mut app = crate::app::management_samples::fixture();
        let wrong_guard = wrong_slot_guard(&WorkspaceGuard::capture());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(ImportProbeEvent::NeedPassword).unwrap();
        app.import_auto_probe = Some(ImportAutoProbe {
            path: PathBuf::from("旧工作区.gwx"),
            rx,
            guard: wrong_guard,
        });
        app.poll_import_auto_probe();
        assert!(app.import_auto_probe.is_none());
        assert!(app.manuscript_zip_password.is_none());
        assert!(app.manuscript_zip_password_queue.is_empty());

        // 同工作区的 NeedPassword 正常弹出密码框。
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(ImportProbeEvent::NeedPassword).unwrap();
        app.import_auto_probe = Some(ImportAutoProbe {
            path: PathBuf::from("当前工作区.gwx"),
            rx,
            guard: WorkspaceGuard::capture(),
        });
        app.poll_import_auto_probe();
        assert!(app.manuscript_zip_password.is_some());
    }

    #[test]
    fn late_stale_callback_does_not_clear_new_queue_busy_or_status() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let current_guard = WorkspaceGuard::capture();
        let wrong_guard = wrong_slot_guard(&current_guard);

        app.enqueue_document_import(PathBuf::from("旧槽.md"), wrong_guard);
        app.enqueue_document_import(PathBuf::from("新槽.md"), current_guard.clone());
        // 切槽后新工作区已经开始了新任务并设置了新状态栏；旧任务的迟到 on_stale 随后才到。
        let new_task_id = app.begin_document_import_task(current_guard);
        app.status = "新工作区状态".into();

        app.on_document_import_task_stale(new_task_id - 1, &ctx);

        assert!(app.document_import_busy, "旧回调不能释放新任务的占用标记");
        assert_eq!(app.status, "新工作区状态", "旧回调不能覆盖新工作区状态栏");
        assert_eq!(
            app.pending_document_imports.iter().collect::<Vec<_>>(),
            vec![&PathBuf::from("新槽.md")],
            "旧槽排队项被剔除，新工作区排入的项必须保留"
        );
        // 新任务正常结束且无后续排队项时仍能复位 busy。
        app.pending_document_imports.clear();
        app.on_document_import_no_items(new_task_id, &ctx);
        assert!(!app.document_import_busy);
    }

    #[test]
    fn per_frame_pump_reclaims_stale_busy_and_prunes_stale_queue_without_touching_status() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let current_guard = WorkspaceGuard::capture();
        let wrong_guard = wrong_slot_guard(&current_guard);

        let old_task = app.begin_document_import_task(wrong_guard.clone());
        assert!(app.document_import_busy, "前置条件：旧任务占用中");
        app.enqueue_document_import(PathBuf::from("旧槽排队.docx"), wrong_guard);
        app.status = "切槽后的提示".into();

        // 模拟主循环每帧调用（没有新回调到达时也能自愈）。
        app.pump_pending_imports();

        assert!(!app.document_import_busy, "失效旧任务不能永久卡住 busy");
        assert!(
            app.pending_document_imports.is_empty(),
            "旧槽排队项应被排空"
        );
        assert_eq!(app.status, "切槽后的提示");
        // 旧任务随后的回调到达也不能影响新状态。
        app.on_document_import_no_items(old_task, &ctx);
        assert_eq!(app.status, "切槽后的提示");
    }

    #[test]
    fn document_import_books_are_isolated_per_app_instance() {
        let mut first = fixture();
        let mut second = fixture();
        let wrong_guard = wrong_slot_guard(&WorkspaceGuard::capture());
        first.document_import_busy = true;
        first.document_import_book = DocumentImportBook {
            entries: VecDeque::from([(PathBuf::from("第一个实例.md"), wrong_guard.clone())]),
            active: Some(DocumentImportActiveTask {
                id: 77,
                guard: wrong_guard,
            }),
            next_task_id: 77,
        };
        second
            .pending_document_imports
            .push_back(PathBuf::from("第二个实例.md"));
        second.prune_stale_document_imports();

        let (entries, active_present) =
            first.with_document_import_book_raw(|book| (book.entries.len(), book.active.is_some()));
        assert_eq!(entries, 1);
        assert!(active_present);
        assert_eq!(
            second.pending_document_imports.as_slices().0,
            &[PathBuf::from("第二个实例.md")]
        );
        assert!(second.document_import_book.entries.len() == 1);
        assert!(second.document_import_book.active.is_none());
    }

    #[test]
    fn workspace_switch_drains_old_queue_and_imports_new_item_into_current_slot() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let dir = tempfile::tempdir().expect("临时目录");
        let old_file = dir.path().join("旧槽文件.md");
        let new_file = dir.path().join("新槽文件.md");
        std::fs::write(&old_file, "旧槽正文绝不能进新稿").unwrap();
        std::fs::write(&new_file, "新工作区正文内容").unwrap();

        let current_guard = WorkspaceGuard::capture();
        let wrong_guard = wrong_slot_guard(&current_guard);
        app.enqueue_document_import(old_file.clone(), wrong_guard.clone());
        app.enqueue_document_import(new_file.clone(), current_guard);
        // 旧任务在切槽前占着 busy；切槽后新文件入队。
        app.begin_document_import_task(wrong_guard);

        app.pump_document_imports(&ctx);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            app.poll_import_sessions(&ctx);
            if !app.document_import_busy
                && app.pending_document_imports.is_empty()
                && !app.import_sessions_active()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.poll_import_sessions(&ctx);

        assert!(!app.document_import_busy, "导入完成后 busy 应复位");
        assert!(app.pending_document_imports.is_empty());
        assert!(
            app.docs
                .iter()
                .any(|doc| doc.generated_markdown.contains("新工作区正文内容")),
            "新工作区文件应正常导入"
        );
        assert!(
            app.docs
                .iter()
                .all(|doc| !doc.generated_markdown.contains("旧槽正文绝不能进新稿")),
            "旧工作区排队文档绝不能在切槽后导入"
        );
    }
}

#[cfg(test)]
mod export_helper_tests {
    use super::*;

    #[test]
    fn package_sensitivity_picks_highest_marking_and_defaults_to_classified() {
        assert_eq!(
            package_sensitivity(vec!["公开".into(), "秘密".into()]),
            Sensitivity::Classified
        );
        assert_eq!(
            package_sensitivity(vec!["内部".into(), "公开".into()]),
            Sensitivity::Unclassified { internal: true }
        );
        assert_eq!(package_sensitivity(Vec::new()), Sensitivity::Classified);
    }

    #[test]
    fn pdf_failure_details_lists_first_five_and_summarizes_rest() {
        assert!(pdf_failure_details(&[]).is_empty());
        let failed: Vec<_> = (1..=7)
            .map(|index| (format!("稿件{index}"), format!("原因{index}")))
            .collect();
        let detail = pdf_failure_details(&failed);
        assert!(detail.contains("以下稿件未完整导出："));
        assert!(detail.contains("稿件5：原因5"));
        assert!(!detail.contains("稿件6：原因6"));
        assert!(detail.contains("另有 2 篇原因略。"));
    }
}

#[cfg(test)]
mod global_package_dialog_tests {
    use super::*;
    use crate::app::management_samples::fixture;
    use crate::models::{TemplateKind, TemplateProfile};
    use egui_kittest::kittest::Queryable;

    fn sample_import_preview() -> ImportPreview {
        use manuscript_io::sync::{ImportAction, RecordPreview, Relationship};
        let record = manuscript_io::ManifestRecord {
            id: 101,
            title: "待导入通知".into(),
            kind: TemplateKind::OfficialLetter,
            status: ManuscriptStatus::Draft,
            doc_number: String::new(),
            doc_date: "2027-01-02".into(),
            notes: String::new(),
            content_markdown: "# 待导入通知\n\n正文。\n".into(),
            snapshot: crate::models::DraftInput {
                profile: TemplateProfile::default(),
                ..Default::default()
            },
            created_at: String::new(),
            updated_at: String::new(),
            published_at: None,
            archived_at: None,
            pdfs: Vec::new(),
            document_uuid: None,
            aliases: Vec::new(),
            head_revision_uuid: None,
            revisions: Vec::new(),
            send_package: None,
            document_type: None,
        };
        ImportPreview {
            manifest: manuscript_io::Manifest {
                schema: 2,
                exported_at: String::new(),
                records: vec![record],
                assets: Vec::new(),
            },
            zip_path: PathBuf::from("测试包.gwx"),
            selected: vec![true],
            keyword: String::new(),
            relations: vec![RecordPreview {
                relationship: Relationship::New,
                local_id: None,
                local_head: None,
                local_status: None,
                attachments_changed: false,
                candidates: Vec::new(),
                base: None,
                proposal: None,
                local_hash: None,
                local_markdown: None,
                incoming_hash: "0".repeat(64),
            }],
            actions: vec![ImportAction::New],
            reviews: vec![None],
            manifest_hash: String::new(),
            package_diffs: vec![None],
            focused: None,
            vocabulary: None,
            vocabulary_error: None,
            merge_vocabulary: true,
            password: String::new(),
            notice: None,
        }
    }

    fn sample_pending_merge() -> PendingMergeDialog {
        let snapshot = crate::models::DraftInput {
            title_hint: "本机标题".into(),
            ..Default::default()
        };
        let proposal = crate::manuscript::merge::MergeProposal::manual(
            (&snapshot, "# 本机正文", ""),
            (&snapshot, "# 分支正文", ""),
        )
        .unwrap();
        let choices = vec![false; proposal.conflict_count()];
        let incoming = crate::manuscript::sync::SyncRevision::new(
            Vec::new(),
            snapshot,
            "# 分支正文".into(),
            String::new(),
            "导入分支".into(),
            String::new(),
            None,
        )
        .unwrap();
        PendingMergeDialog {
            manuscript_id: 101,
            preview: manuscript_io::sync::PendingPreview {
                head: incoming.revision_uuid.clone(),
                local_head: None,
                local_hash: "local".into(),
                local_status: ManuscriptStatus::Draft,
                base: None,
                incoming,
                imported_status: None,
                proposal,
            },
            choices,
            markdown_override: None,
            take_status: false,
            review: None,
            notice: None,
        }
    }

    #[test]
    fn gwx_import_preview_renders_on_weekly_section_and_cancel_unblocks_queue() {
        let mut app = fixture();
        app.tabs = vec![crate::app::TabRef::Page(NavPage::Manuscript)];
        app.active_tab = 0;
        app.manuscript_section = crate::app::work_plan::ManuscriptSection::Weekly;
        app.manuscript_import_preview = Some(sample_import_preview());
        assert!(app.import_dialog_open(), "预览开着时后续包应排队");

        let mut harness = crate::test_support::harness_ui_state(
            |ui, app: &mut crate::app::GongwenApp| {
                app.manuscript_ui(ui);
                app.import_package_dialogs(ui.ctx());
            },
            app,
        );
        harness.set_size(egui::vec2(1400.0, 950.0));
        harness.run_steps(4);
        assert_eq!(
            harness.query_all_by_label("确认所选处理").count(),
            1,
            "计划子分类下 .gwx 导入预览仍应全局渲染且只渲染一次"
        );
        harness.get_by_label("取消").click();
        harness.run_steps(3);
        assert!(harness.state().manuscript_import_preview.is_none());
        assert!(
            !harness.state().import_dialog_open(),
            "取消预览后队列闸门必须放开，后续包不再被永久卡住"
        );
        assert_eq!(
            harness.state().manuscript_section,
            crate::app::work_plan::ManuscriptSection::Weekly,
            "处理 .gwx 预览不应强行改写用户所在的计划分类"
        );
    }

    #[test]
    fn pending_merge_renders_on_weekly_section_and_dismiss_unblocks_queue() {
        let mut app = fixture();
        app.tabs = vec![crate::app::TabRef::Page(NavPage::Manuscript)];
        app.active_tab = 0;
        app.manuscript_section = crate::app::work_plan::ManuscriptSection::Weekly;
        app.pending_merge = Some(sample_pending_merge());
        assert!(app.import_dialog_open());

        let mut harness = crate::test_support::harness_ui_state(
            |ui, app: &mut crate::app::GongwenApp| {
                app.manuscript_ui(ui);
                app.import_package_dialogs(ui.ctx());
            },
            app,
        );
        harness.set_size(egui::vec2(1400.0, 950.0));
        harness.run_steps(4);
        assert_eq!(
            harness.query_all_by_label("确认生成合并版本").count(),
            1,
            "计划子分类下待处理分支合并框仍应全局渲染"
        );
        harness.get_by_label("稍后处理").click();
        harness.run_steps(3);
        assert!(harness.state().pending_merge.is_none());
        assert!(!harness.state().import_dialog_open());
    }
}
