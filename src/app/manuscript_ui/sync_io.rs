//! ZIP 导入导出、分支合并落地与 PDF 附件打开/另存。
//!
//! 由 src/app/manuscript_ui.rs 拆分而来：本文件是模块 `app::manuscript_ui::sync_io`，与其它子模块共享
//! `app::manuscript_ui` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::file_dialog::FileDialogSpec;
use crate::app::manuscript_ui::{
    ImportPreparation, ImportPreview, ManuscriptImportJob, PendingMergeDialog, ZipPasswordDialog,
    ZipPasswordPurpose,
};
use crate::app::media_export::{BurnMode, DeliveryOptions, Medium, require_workspace};
use crate::app::{GongwenApp, NavPage, WorkerResult};
use crate::doc_import;
use crate::draft_page::DraftSession;
use crate::export::protection::Protection;
use crate::manuscript::{ManuscriptFilter, ManuscriptStore, ManuscriptUpdate};
use crate::manuscript_io;
use crate::modal::{self, Dismiss};
use crate::models::ManuscriptStatus;
use crate::package_file;
use crate::storage;
use crate::theme;
use crate::vocabulary_xlsx;
use anyhow::Context;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::thread;

/// 导出源在打开密码框时冻结：后续改筛选/勾选不影响这一次导出。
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
        self.manuscript_zip_password = Some(ZipPasswordDialog::new(purpose, remembered));
    }

    pub(crate) fn run_zip_password_action(
        &mut self,
        purpose: ZipPasswordPurpose,
        password: String,
        remember: bool,
        include_send_package: bool,
    ) {
        match purpose {
            ZipPasswordPurpose::BackupExport => {
                self.perform_backup_export(zeroize::Zeroizing::new(password))
            }
            ZipPasswordPurpose::BackupImport(path) => {
                self.perform_backup_inspection(path, zeroize::Zeroizing::new(password))
            }
            // 三个导出都要先问保存位置，而文件对话框是异步的（后台线程开），
            // 所以「导出成功」与「记住密码」都挪到对话框回调里做。
            ZipPasswordPurpose::FilteredExport(filter) => {
                self.perform_export_manuscripts_zip(
                    filter,
                    &password,
                    include_send_package,
                    remember,
                );
            }
            ZipPasswordPurpose::SelectedExport(ids) => {
                self.perform_export_selected_manuscripts_zip(
                    ids,
                    &password,
                    include_send_package,
                    remember,
                );
            }
            ZipPasswordPurpose::PdfExport(options, ids) => {
                self.perform_export_selected_manuscript_pdfs(options, ids, &password, remember);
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
        self.open_zip_password_dialog(ZipPasswordPurpose::FilteredExport(filter));
    }

    /// 按筛选条件导出稿件包。保存位置由文件对话框给出（后台线程开，主线程不阻塞），
    /// 用户挑完再打包；导出成功与否在回调里才知道，所以「记住密码」也一并挪进回调。
    pub(crate) fn perform_export_manuscripts_zip(
        &mut self,
        filter: ManuscriptFilter,
        password: &str,
        include_send_package: bool,
        remember: bool,
    ) {
        let stamp = crate::time_util::Local::now()
            .format("%Y%m%d-%H%M")
            .to_string();
        let default_name = format!("公文稿件-{stamp}.{}", package_file::EXTENSION);
        let password = password.to_string();
        // 稿件包是加密工作区里最大的正文出口：外层虽然 AES-256 加密，解压后
        // 正文/历史版本/图片/PDF 全是普通文件，必须先明确一次风险。
        self.request_output_with_warning(
            "导出稿件包（全部正文、历史版本、图片、PDF 附件与词库）",
            super::super::output_guard::PACKAGE_ARCHIVE_WARNING,
            move |app| {
                app.request_file(package_save_spec(&default_name), move |app, path| {
                    let Some(path) = path else {
                        return;
                    };
                    let path = package_file::with_package_extension(path);
                    if let Err(error) = app.save_open_manuscripts_for_zip(None) {
                        app.status = format!("导出前保存当前工作稿失败：{error:#}");
                        return;
                    }
                    app.start_package_export(
                        PackageExportSource::Filtered(filter),
                        include_send_package,
                        path,
                        password,
                        remember,
                    );
                });
            },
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
        let ids = self.manuscript_selected.iter().copied().collect();
        self.open_zip_password_dialog(ZipPasswordPurpose::SelectedExport(ids));
    }

    /// 导出勾选的稿件包。保存位置同样由文件对话框给出，挑完再打包。
    pub(crate) fn perform_export_selected_manuscripts_zip(
        &mut self,
        mut ids: Vec<i64>,
        password: &str,
        include_send_package: bool,
        remember: bool,
    ) {
        let stamp = crate::time_util::Local::now()
            .format("%Y%m%d-%H%M")
            .to_string();
        let default_name = format!("所选公文稿件-{stamp}.{}", package_file::EXTENSION);
        let password = password.to_string();
        self.request_output_with_warning(
            "导出所选稿件包（正文、历史版本、图片、PDF 附件与词库）",
            super::super::output_guard::PACKAGE_ARCHIVE_WARNING,
            move |app| {
                app.request_file(package_save_spec(&default_name), move |app, path| {
                    let Some(path) = path else {
                        return;
                    };
                    let path = package_file::with_package_extension(path);
                    // 随行件也要进包时，它们在起草页里开着的工作稿同样先存一下。
                    if include_send_package {
                        let Some(store) = app.manuscript_store.as_ref() else {
                            app.status = "稿件库不可用，无法展开送批材料。".into();
                            return;
                        };
                        match store.with_send_package_items(&ids) {
                            Ok(expanded) => ids = expanded,
                            Err(error) => {
                                app.status = format!("导出所选稿件失败：{error:#}");
                                return;
                            }
                        }
                    }
                    if let Err(error) = app.save_open_manuscripts_for_zip(Some(&ids)) {
                        app.status = format!("导出前保存所选工作稿失败：{error:#}");
                        return;
                    }
                    // 随行件已并进 ids，后台不再重复展开。
                    app.start_package_export(
                        PackageExportSource::Selected(ids),
                        false,
                        path,
                        password,
                        remember,
                    );
                });
            },
        );
    }

    /// 后台准备并写出稿件包：读取正文/历史版本/PDF/图片、算校验值和 7z 加密
    /// 全部离开主线程；用只读事务固定导出瞬间的内容。
    fn start_package_export(
        &mut self,
        source: PackageExportSource,
        include_send_package: bool,
        path: PathBuf,
        password: String,
        remember: bool,
    ) {
        if self.manuscript_package_export_busy {
            self.status = "已有稿件包正在导出，请完成后再试。".into();
            return;
        }
        let db_path = match storage::manuscript_db_path() {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("稿件库路径不可用，无法导出：{error:#}");
                return;
            }
        };
        let vocabulary = self.config.vocabulary.clone();
        self.manuscript_package_export_busy = true;
        self.status = "正在准备并加密稿件包内容与文件名…".into();
        let tx = self.sender.clone();
        thread::spawn(move || {
            #[cfg(test)]
            if let Some(handle) = crate::vault::key_handle() {
                crate::vault::set_key_handle_for_slot(
                    *handle.dek(),
                    handle.db_active(),
                    handle.slot(),
                );
            }
            let result: anyhow::Result<manuscript_io::ExportSummary> = (|| {
                let mut store = ManuscriptStore::open(&db_path)
                    .with_context(|| format!("无法打开稿件库 {}", db_path.display()))?;
                let mut ids = match source {
                    PackageExportSource::Filtered(filter) => store
                        .list(&filter)?
                        .into_iter()
                        .map(|row| row.id)
                        .collect::<Vec<_>>(),
                    PackageExportSource::Selected(ids) => ids,
                };
                if include_send_package {
                    ids = store.with_send_package_items(&ids)?;
                }
                // 先把检查点写进本机版本图，再开只读快照；否则每次导出都生成
                // 一个本机没有的 head，多机往返会找不到共同祖先。
                store.ensure_sync_heads(&ids)?;
                let prepared = store.with_read_snapshot(|store| {
                    manuscript_io::prepare_package(store, &ids, &vocabulary)
                })?;
                prepared.write(&path, &password)
            })();
            let _ = tx.send(WorkerResult::ManuscriptPackageExport {
                path,
                result: result.map_err(|error| format!("{error:#}")),
                remembered_password: remember.then_some(password),
            });
        });
    }

    /// 把勾选的稿件按选项导出为 PDF 集合并打包 zip，后台线程执行避免卡界面。
    /// 盖章件直接取附件；非盖章件编译 TeX 生成，缺引擎或失败时该篇记入汇总。
    /// 保存位置由文件对话框给出（后台线程开），挑完再开导。
    pub(crate) fn perform_export_selected_manuscript_pdfs(
        &mut self,
        options: manuscript_io::PdfExportOptions,
        ids: Vec<i64>,
        password: &str,
        remember: bool,
    ) {
        if ids.is_empty() {
            self.status = "请先勾选要导出的稿件。".into();
            return;
        }
        let operation = format!("批量导出 {} 篇稿件的 PDF（独立密码 7z）", ids.len());
        let password = password.to_string();
        self.request_pdf_archive_output(operation, move |app| {
            app.perform_export_selected_manuscript_pdfs_confirmed(
                options, ids, &password, remember,
            );
        });
    }

    fn perform_export_selected_manuscript_pdfs_confirmed(
        &mut self,
        options: manuscript_io::PdfExportOptions,
        ids: Vec<i64>,
        password: &str,
        remember: bool,
    ) {
        if ids.is_empty() {
            self.status = "请先勾选要导出的稿件。".into();
            return;
        }
        let Some(db_path) = storage::manuscript_db_path().ok() else {
            self.status = "稿件库路径不可用，无法导出 PDF。".into();
            return;
        };
        let stamp = crate::time_util::Local::now()
            .format("%Y%m%d-%H%M")
            .to_string();
        let default_name = format!("所选公文PDF-{stamp}.7z");
        let password = password.to_string();
        self.request_file(
            FileDialogSpec::save_file()
                .filter("7z PDF 压缩包（文件名加密）", &["7z"])
                .file_name(default_name),
            move |app, path| {
                let Some(path) = path else {
                    return;
                };
                let path = path.with_extension("7z");
                let vocabulary = app.config.vocabulary.clone();
                let fonts = app.config.fonts.clone();
                let numbering = app.config.numbering;
                app.manuscript_pdf_export_busy = true;
                app.status = format!("正在导出 {} 篇稿件的 PDF…", ids.len());
                let tx = app.sender.clone();
                let thread_password = password.clone();
                thread::spawn(move || {
                    let result: anyhow::Result<manuscript_io::PdfExportSummary> = (|| {
                        let mut store = ManuscriptStore::open(&db_path)
                            .with_context(|| format!("无法打开稿件库 {}", db_path.display()))?;
                        manuscript_io::export_selected_pdfs(
                            &mut store,
                            &ids,
                            &options,
                            &vocabulary,
                            &fonts,
                            &numbering,
                            &path,
                            &thread_password,
                            |_| {},
                        )
                    })(
                    );
                    let _ = tx.send(WorkerResult::ManuscriptPdfExport {
                        path,
                        result: result.map_err(|error| format!("{error:#}")),
                    });
                });
                app.update_remembered_zip_password(remember.then_some(password));
            },
        );
    }

    /// 稿件管理「导出到光盘 / IS903…」：复用起草页的交付方式窗口，
    /// 本机文件仍走加密 7z；刻录默认用导出密码加密每份 PDF，也可勾选不加密。
    pub(crate) fn start_manuscript_media_delivery(
        &mut self,
        ctx: &egui::Context,
        options: manuscript_io::PdfExportOptions,
        ids: Vec<i64>,
    ) {
        if ids.is_empty() {
            self.status = "请先勾选要导出的稿件。".into();
            return;
        }
        if !options.stamped && !options.compiled {
            self.status = "请至少选择盖章件或非盖章件。".into();
            return;
        }
        if self.manuscript_store.is_none() {
            self.status = "稿件库不可用，无法导出。".into();
            return;
        }
        if crate::vault::key_handle().is_none() {
            self.status =
                "光盘 / IS903 交付需在已解锁的加密工作区中使用（与起草页介质导出一致）。".into();
            return;
        }
        let file_ids = ids.clone();
        let file = Box::new(move |app: &mut Self| {
            app.open_zip_password_dialog(ZipPasswordPurpose::PdfExport(options, file_ids));
        });
        let operation = format!("导出 {} 篇稿件的 PDF", ids.len());
        self.choose_document_delivery(
            ctx,
            None,
            operation,
            file,
            move |app, medium, key, encrypt, ctx| {
                app.start_manuscript_media_pdf_export(&ctx, options, ids, medium, key, encrypt);
            },
            DeliveryOptions {
                file_label: "导出加密 7z 包…",
                burn_mode: BurnMode::OptionalEncryption,
                file_manages_own_password: true,
            },
        );
    }

    /// 后台在内存中生成所选 PDF；`encrypt` 为真时逐份用导出密码加密，否则保留明文，
    /// 最后交给起草页同一个 `Medium::burn_files` 写入介质并回读校验。
    fn start_manuscript_media_pdf_export(
        &mut self,
        ctx: &egui::Context,
        options: manuscript_io::PdfExportOptions,
        ids: Vec<i64>,
        medium: Medium,
        workspace: crate::vault::KeyHandle,
        encrypt: bool,
    ) {
        if self.manuscript_pdf_export_busy
            || ids.is_empty()
            || (!options.stamped && !options.compiled)
        {
            self.status = "当前已有 PDF 导出任务，或导出范围无效。".into();
            return;
        }
        // 加密刻录的回调由导出密码门禁运行，这里立即取出本次凭据再交给后台线程。
        let credential = encrypt.then(|| self.export_credential());
        let medium_label = medium.label();
        let Ok(db_path) = storage::manuscript_db_path() else {
            self.status = "稿件库路径不可用，无法导出 PDF。".into();
            return;
        };
        let vocabulary = self.config.vocabulary.clone();
        let fonts = self.config.fonts.clone();
        let numbering = self.config.numbering;
        self.manuscript_pdf_export_busy = true;
        self.status = format!(
            "正在生成{} PDF 并刻录到 {}…",
            if encrypt { "加密" } else { "明文" },
            medium_label
        );
        let tx = self.sender.clone();
        let wake = ctx.clone();
        thread::spawn(move || {
            #[cfg(test)]
            if let Some(handle) = crate::vault::key_handle() {
                crate::vault::set_key_handle_for_slot(
                    *handle.dek(),
                    handle.db_active(),
                    handle.slot(),
                );
            }
            let result = (|| -> anyhow::Result<String> {
                require_workspace(&workspace)?;
                let protection = match credential.as_ref() {
                    Some(credential) => Some(
                        credential
                            .protection()?
                            .context("未设置导出密码，已取消加密刻录")?,
                    ),
                    None => None,
                };
                let mut store = ManuscriptStore::open(&db_path)
                    .with_context(|| format!("无法打开稿件库 {}", db_path.display()))?;
                let mut files = BTreeMap::new();
                let summary = manuscript_io::for_each_selected_pdf(
                    &mut store,
                    &ids,
                    &options,
                    &vocabulary,
                    &fonts,
                    &numbering,
                    |_| {},
                    |name, bytes| {
                        files.insert(name.to_owned(), bytes.to_vec());
                        Ok(())
                    },
                )?;
                if files.is_empty() {
                    let detail = pdf_failure_details(&summary.failed);
                    anyhow::bail!("没有成功生成任何 PDF。{detail}");
                }
                let files = encode_media_pdf_files(files, protection.as_ref())?;
                require_workspace(&workspace)?;
                let report = medium.burn_files(&workspace, files)?;
                let mut message = format!(
                    "已刻录到 {}：{} 个 PDF（{} 篇稿件，{}刻录），已回读校验{}。",
                    medium_label,
                    report.file_count,
                    summary.records,
                    if encrypt {
                        "导出密码加密后"
                    } else {
                        "明文"
                    },
                    report.renamed_note()
                );
                if !summary.failed.is_empty() {
                    message.push_str(&pdf_failure_details(&summary.failed));
                }
                Ok(message)
            })()
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(WorkerResult::ManuscriptMediaPdfExported(result));
            wake.request_repaint();
        });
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
        thread::spawn(move || {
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

    /// 每帧调用：接收拖进窗口的稿件包与文档。稿件包（`.gwx` / `.zip` / `.7z`）
    /// 进稿件导入队列，Markdown / Word / 纯文本等文档按「从文件新建文档」在后台
    /// 转换后打开为新的稿件标签；悬停时盖一层对应的整窗提示。
    pub(crate) fn receive_dropped_files(&mut self, ctx: &egui::Context) {
        let (hover_package, hover_documents, dropped) = ctx.input(|input| {
            let mut hover_package = false;
            let mut hover_documents = Vec::new();
            for file in &input.raw.hovered_files {
                let Some(path) = file.path.as_deref() else {
                    continue;
                };
                if package_file::is_package_path(path) {
                    hover_package = true;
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
            (hover_package, hover_documents, dropped)
        });
        let document_hovering = !hover_documents.is_empty();
        let fade = ctx.animate_bool_with_time(
            egui::Id::unique("gw-document-drop-fade"),
            document_hovering,
            theme::anim::MEDIUM,
        );
        if hover_package {
            paint_drop_hint(ctx);
        } else if document_hovering || fade > 0.0 {
            paint_document_drop_hint(ctx, &hover_documents, fade);
            if document_hovering {
                ctx.request_repaint();
            }
        }
        if !dropped.is_empty() {
            self.receive_dropped_paths(dropped);
        }
    }

    /// 把一次拖放的文件按类型分流：稿件包走导入，文档排队新建稿件，其余给出提示。
    fn receive_dropped_paths(&mut self, paths: Vec<PathBuf>) {
        let DroppedPaths {
            packages,
            documents,
            unsupported,
        } = classify_dropped_paths(paths);
        if !unsupported.is_empty() && packages.is_empty() && documents.is_empty() {
            self.status = format!(
                "不支持拖入的文件：{}。可拖入 Markdown、Word、纯文本等文档，或 .gwx 稿件包。",
                unsupported.join("、")
            );
            return;
        }
        for path in packages {
            self.receive_import_package(path);
        }
        if !documents.is_empty() {
            for path in documents {
                self.pending_document_imports.push_back(path);
            }
            self.pump_document_imports();
        }
    }

    /// 按「从文件新建文档」打开一个文档：排队后交给后台线程转换。
    pub(crate) fn queue_manuscript_from_document(&mut self, path: PathBuf) {
        if !doc_import::is_document_path(&path) {
            self.status = format!(
                "{} 不是支持的文档格式：可导入 {}。",
                doc_import::file_label(&path),
                doc_import::supported_summary()
            );
            return;
        }
        self.pending_document_imports.push_back(path);
        self.pump_document_imports();
    }

    /// 每帧与任务结束时调用：串行地把排队文档放到后台转换成 Markdown。
    /// 文档转换（尤其带图片的 Word / 大 PDF）可能几百毫秒以上，不能占住主线程。
    pub(crate) fn pump_document_imports(&mut self) {
        if self.document_import_busy {
            return;
        }
        let Some(path) = self.pending_document_imports.pop_front() else {
            return;
        };
        self.document_import_busy = true;
        self.status = format!("正在从 {} 新建文档…", doc_import::file_label(&path));
        let workspace_slot = storage::current_slot();
        let workspace_unlock = crate::vault::key_handle();
        let tx = self.sender.clone();
        let worker_path = path.clone();
        thread::spawn(move || {
            #[cfg(test)]
            if let Some(handle) = workspace_unlock.as_ref() {
                crate::vault::set_key_handle_for_slot(
                    *handle.dek(),
                    handle.db_active(),
                    handle.slot(),
                );
            }
            let result =
                if crate::vault::workspace_matches(workspace_unlock.as_ref(), workspace_slot) {
                    doc_import::to_draft_markdown(&worker_path, true)
                        .map_err(|error| format!("{error:#}"))
                } else {
                    Err("工作区已锁定或切换，已取消导入".into())
                };
            let _ = tx.send(WorkerResult::DocumentImported {
                path: worker_path,
                result,
            });
        });
    }

    /// 后台转换完成：在主线程开一篇新稿件并切过去，随后接着处理队列里的下一个。
    pub(crate) fn finish_document_import(
        &mut self,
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
                self.status.push_str(doc_import::import_notice(path));
                self.status.push_str(&imported.images.notice());
            }
            Err(error) => {
                self.status = format!(
                    "从文件新建文档失败（{}）：{error}",
                    doc_import::file_label(path)
                );
            }
        }
        self.pump_document_imports();
    }

    /// 口令框、导入预览或待处理分支合并框是否开着。开着时新来的包先排队。
    fn import_dialog_open(&self) -> bool {
        self.manuscript_zip_password.is_some()
            || self.manuscript_import_preview.is_some()
            || self.import_preparation.is_some()
            || self.pending_merge.is_some()
    }

    /// 每帧调用：上一个包处理完（确认、取消或出错关框）就删掉它的副本，
    /// 再把队列里的下一个切到稿件管理页、弹出口令框。
    pub(crate) fn pump_pending_imports(&mut self) {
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
        self.open_zip_password_dialog(ZipPasswordPurpose::Import(next));
        if !self.pending_imports.is_empty() {
            self.status = format!(
                "这个稿件包处理完后还有 {} 个等待导入。",
                self.pending_imports.len()
            );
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
        });
        let path = self
            .import_preparation
            .as_ref()
            .expect("刚建立导入预览")
            .path
            .clone();
        self.status = "正在解密并读取稿件包…".into();
        thread::spawn(move || {
            // 导出任务也这样显式带密钥：测试构建的句柄是线程局部的。
            #[cfg(test)]
            if let Some(handle) = crate::vault::key_handle() {
                crate::vault::set_key_handle_for_slot(
                    *handle.dek(),
                    handle.db_active(),
                    handle.slot(),
                );
            }
            let result: anyhow::Result<ImportPreview> = (|| {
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
        match result {
            Ok(preview) => {
                self.manuscript_import_preview = Some(preview);
                self.status = "已读取稿件包，请逐篇核对处理方式后确认。".into();
                self.update_remembered_zip_password(pending.remember.then_some(pending.password));
            }
            Err(error) => {
                self.status = format!("读取稿件包失败：{error:#}");
                let mut dialog =
                    ZipPasswordDialog::new(ZipPasswordPurpose::Import(pending.path), None);
                dialog.password = pending.password;
                dialog.remember = pending.remember;
                dialog.error = Some(self.status.clone());
                self.manuscript_zip_password = Some(dialog);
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
        let tx = self.sender.clone();
        thread::spawn(move || {
            // 测试构建的句柄是线程局部的：把父线程这份显式带进线程，
            // 守卫才能用同一把 DEK / 槽位比对。
            #[cfg(test)]
            if let Some(handle) = workspace_unlock.as_ref() {
                crate::vault::set_key_handle_for_slot(
                    *handle.dek(),
                    handle.db_active(),
                    handle.slot(),
                );
            }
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
                self.status = "待处理分支已合并为新的可见版本。".into();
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
        if let Some((title, bytes)) = self.read_detail_pdf(id) {
            self.open_pdf_memory(id, title, bytes);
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
        let operation = format!("另存 PDF 附件：{file_name}");
        let file_marking = marking.clone();
        let action = move |app: &mut Self| {
            let credential = app.export_credential();
            let guard = match file_marking.as_deref() {
                Some(marking) => {
                    crate::export::protection::DocumentGuard::for_marking_with(marking, &credential)
                }
                None => crate::export::protection::DocumentGuard::classified_with(&credential),
            };
            let guard = match guard {
                Ok(guard) => guard,
                Err(error) => {
                    app.status = format!("无法导出：{error:#}");
                    return;
                }
            };
            app.request_file(
                FileDialogSpec::save_file()
                    .filter("PDF", &["pdf"])
                    .file_name(file_name),
                move |app, path| {
                    let Some(path) = path else {
                        return;
                    };
                    match guard.write(&path, &bytes) {
                        Ok(_) => app.status = format!("已保存附件到 {}。", path.display()),
                        Err(error) => app.status = format!("保存附件失败：{error}"),
                    }
                },
            );
        };
        match marking.as_deref() {
            Some(marking) => self.request_document_output_for([marking], operation, action),
            None => self.request_document_output(operation, action),
        }
    }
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

/// 刻录前的内存编码：不加密时原样返回；加密时逐份用导出密码编码成打开密码 PDF，
/// 不落临时文件。盖章附件本身已带打开密码的不再重复加密，仍按 .pdf 文件名写入。
fn encode_media_pdf_files(
    files: BTreeMap<String, Vec<u8>>,
    protection: Option<&Protection>,
) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    let Some(protection) = protection else {
        return Ok(files);
    };
    let mut encoded = BTreeMap::new();
    for (name, bytes) in files {
        let already_encrypted =
            lopdf::Document::load_metadata_mem(&bytes).is_ok_and(|meta| meta.encrypted);
        let (path, data) = if already_encrypted {
            (PathBuf::from(&name), bytes)
        } else {
            protection.encode(Path::new(&name), &bytes)?
        };
        let target_name = path
            .file_name()
            .and_then(|part| part.to_str())
            .context("加密 PDF 文件名无效")?
            .to_owned();
        anyhow::ensure!(
            !encoded.contains_key(&target_name),
            "加密 PDF 文件名冲突：{target_name}"
        );
        encoded.insert(target_name, data);
    }
    Ok(encoded)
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
    documents: Vec<PathBuf>,
    unsupported: Vec<String>,
}

/// 文件扩展名优先认稿件包；文档要求是存在的普通文件（拖入文件夹不当作文档）。
fn classify_dropped_paths(paths: Vec<PathBuf>) -> DroppedPaths {
    let mut out = DroppedPaths::default();
    for path in paths {
        if package_file::is_package_path(&path) {
            out.packages.push(path);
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
fn paint_document_drop_hint(ctx: &egui::Context, names: &[String], opacity: f32) {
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

            let title = painter.layout_no_wrap(
                "松开即新建文档".to_owned(),
                egui::FontId::new(24.0, egui::FontFamily::Name(theme::FONT_BOLD.into())),
                title_color,
            );
            let subtitle = painter.layout(
                "按「从文件新建文档」打开为独立的新稿件标签，自动转换并保留原文件".to_owned(),
                egui::FontId::proportional(13.0),
                soft_color,
                text_w,
            );
            let formats = painter.layout_no_wrap(
                "也支持 PDF、Excel、PPT、RTF、EPUB 等文档格式".to_owned(),
                egui::FontId::proportional(11.5),
                muted_color,
            );
            let file_line = if names.is_empty() {
                None
            } else {
                let text = if names.len() == 1 {
                    format!("将打开：{}", truncate_file_name(&names[0], 40))
                } else {
                    format!("将打开 {} 个文件，分别建为新文档", names.len())
                };
                Some(painter.layout_no_wrap(text, egui::FontId::proportional(13.0), accent_color))
            };
            let hint = painter.layout_no_wrap(
                "松开鼠标开始转换 · 可同时拖入多个文件".to_owned(),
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

            // 图标徽章：强调色淡底圆角方块 + FilePlus 线稿图标。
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
            theme::Icon::FilePlus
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

/// 拖着稿件包悬停在窗口上时的整窗提示：半透明遮罩 + 居中一句话。
fn paint_drop_hint(ctx: &egui::Context) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("gw-package-drop-hint"),
    ));
    let screen = ctx.content_rect();
    painter.rect_filled(screen, 0.0, egui::Color32::from_black_alpha(96));
    let text = painter.layout_no_wrap(
        "松开即导入稿件包".to_owned(),
        egui::FontId::proportional(18.0),
        theme::text(),
    );
    let card = egui::Rect::from_center_size(screen.center(), text.size() + egui::vec2(48.0, 28.0));
    painter.rect_filled(card, 8.0, theme::surface());
    painter.rect_stroke(
        card,
        8.0,
        egui::Stroke::new(1.5, theme::accent()),
        egui::StrokeKind::Inside,
    );
    painter.galley(card.center() - text.size() / 2.0, text, theme::text());
}

/// 稿件包的保存框参数。新包统一 `.gwx`，旧 ZIP 只保留导入兼容。
///
/// 对话框由 [`GongwenApp::request_file`] 在后台线程开，用户挑完再补后缀。
fn package_save_spec(default_name: &str) -> FileDialogSpec {
    FileDialogSpec::save_file()
        .filter(package_file::FILTER_NAME, &[package_file::EXTENSION])
        .file_name(default_name)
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
        let classified = classify_dropped_paths(vec![
            md.clone(),
            package.clone(),
            folder,
            docx.clone(),
            image,
            txt.clone(),
        ]);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(classified.documents, vec![md, docx, txt]);
        assert_eq!(classified.packages, vec![package]);
        assert_eq!(classified.unsupported, vec!["文件夹.md", "图片.png"]);
    }

    #[test]
    fn imported_document_opens_as_a_new_tab() {
        let mut app = fixture();
        app.document_import_busy = true;
        let before = app.docs.len();
        app.finish_document_import(
            std::path::Path::new("通知.md"),
            Ok(doc_import::DraftImport {
                markdown: "# 通知\n\n正文内容".into(),
                images: doc_import::embedded::ImageReport::default(),
                created_images: Vec::new(),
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
            std::path::Path::new("坏文件.docx"),
            Err("无法识别文件内容".into()),
        );
        assert_eq!(app.docs.len(), before);
        assert!(!app.document_import_busy);
        assert!(app.status.contains("从文件新建文档失败（坏文件.docx）"));
    }
}

#[cfg(test)]
mod media_pdf_tests {
    use super::*;
    use crate::export::protection::{ExportPolicy, SavedExportPassword};

    const PASSWORD: &str = "Jade!River7Cloud";

    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            crate::vault::clear_key_handle();
            storage::set_test_config_dir(None);
        }
    }

    fn test_pdf() -> Vec<u8> {
        use lopdf::{Object, Stream, dictionary};
        let mut doc = lopdf::Document::with_version("1.7");
        let pages = doc.new_object_id();
        let stream = doc.add_object(Stream::new(
            dictionary! {},
            b"BT (manuscript-media-pdf) Tj ET".to_vec(),
        ));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 300.into()],
            "Contents" => stream,
        });
        doc.objects.insert(
            pages,
            dictionary! {"Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1}
                .into(),
        );
        let root = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages});
        doc.trailer.set("Root", root);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn media_pdf_files_stay_plain_or_use_export_password_by_choice() {
        let dir = tempfile::tempdir().unwrap();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        crate::vault::set_key_handle([43; 32], true);
        let _reset = Reset;
        ExportPolicy {
            enabled: true,
            password: PASSWORD.into(),
        }
        .save(&crate::vault::key_handle().unwrap())
        .unwrap();
        let protection = match crate::export::protection::Protection::saved_state() {
            SavedExportPassword::Ready(protection) => protection,
            _ => panic!("应能读取已保存的导出密码"),
        };

        let name = "关于开展检查的通知（盖章）.pdf".to_owned();
        let plain = test_pdf();
        let plain_map =
            encode_media_pdf_files(BTreeMap::from([(name.clone(), plain.clone())]), None).unwrap();
        assert_eq!(
            plain_map.get(&name).unwrap(),
            &plain,
            "不加密时 PDF 字节原样刻录"
        );

        let encrypted_map = encode_media_pdf_files(
            BTreeMap::from([(name.clone(), plain.clone())]),
            Some(&protection),
        )
        .unwrap();
        let encrypted = encrypted_map.get(&name).unwrap();
        assert!(
            lopdf::Document::load_metadata_mem(encrypted)
                .unwrap()
                .encrypted,
            "加密刻录后仍是带打开密码的 PDF"
        );
        assert!(
            lopdf::Document::load_mem_with_options(
                encrypted,
                lopdf::LoadOptions::with_password(PASSWORD),
            )
            .is_ok()
        );
        assert!(
            lopdf::Document::load_mem_with_options(
                encrypted,
                lopdf::LoadOptions::with_password("wrong-password"),
            )
            .is_err()
        );

        // 已带打开密码的盖章附件不能因二次加密失败而整批中断。
        let already = encode_media_pdf_files(encrypted_map.clone(), Some(&protection)).unwrap();
        assert_eq!(already.get(&name).unwrap(), encrypted);
    }
}
