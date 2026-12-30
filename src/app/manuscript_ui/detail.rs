//! 稿件详情页：元数据、版本、操作按钮与状态流转。
//!
//! 由 src/app/manuscript_ui.rs 拆分而来：本文件是模块 `app::manuscript_ui::detail`，与其它子模块共享
//! `app::manuscript_ui` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use super::list::manuscript_menu;
use crate::app::file_dialog::FileDialogSpec;
use crate::app::manuscript_ui::{
    ArchivePending, AttachmentReadJob, BatchDeleteConfirm, ManuscriptAction, PdfAction,
    SingleDeleteConfirm, open_manuscript_label,
};
use crate::app::{
    GongwenApp, VersionDiffState, VersionScope, WorkerResult, joined_metadata, metadata_grid_row,
    present_or_dash, short_date, status_color, summarize,
};
use crate::doc_import;
use crate::draft_page::DraftSession;
use crate::export;
use crate::file_limits::MAX_ATTACHMENT_BYTES;
use crate::manuscript::send_package::{PinChoice, is_owner_kind};
use crate::manuscript::{ManuscriptRecord, ManuscriptUpdate, NewManuscript};
use crate::manuscript_io;
use crate::models::{ManuscriptStatus, TemplateKind};
use crate::theme;
use eframe::egui;
use std::path::PathBuf;

impl GongwenApp {
    /// 稿件列表右侧的资料卡。列表行只负责切换这里的选中项；正文查看和编辑
    /// 始终打开独立的公文标签。返回本帧要执行的 PDF 附件操作。
    pub(crate) fn manuscript_detail_ui(
        &mut self,
        ui: &mut egui::Ui,
        action: &mut Option<ManuscriptAction>,
        single_page: bool,
    ) -> Option<PdfAction> {
        let detail_id = self.manuscript_detail.as_ref()?.id;
        let mut close = false;
        let mut pdf_action: Option<PdfAction> = None;
        let mut delete_pdf: Option<i64> = None;
        // 附件要挑文件：对话框在后台线程开，这里只记下"用户点了添加"。
        let mut pick_pdfs = false;
        let pending_heads = self.manuscript_pending_heads.clone();
        let mut pending_to_open: Option<String> = None;

        let detail = self.manuscript_detail.as_ref()?;
        ui.horizontal(|ui| {
            if single_page
                && ui
                    .add(theme::icon_text_button(theme::Icon::ArrowLeft, "返回列表"))
                    .clicked()
            {
                close = true;
            }
            ui.heading("稿件资料");
            ui.colored_label(status_color(detail.status), detail.status.label());
            if !single_page {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::icon_button(ui, theme::Icon::X, "关闭资料").clicked() {
                        close = true;
                    }
                });
            }
        });
        ui.separator();
        let open_label = open_manuscript_label(detail.status);
        let open_icon = if matches!(
            detail.status,
            ManuscriptStatus::Published | ManuscriptStatus::Archived
        ) {
            theme::Icon::Eye
        } else {
            theme::Icon::PencilLine
        };
        ui.horizontal_wrapped(|ui| {
            if theme::accent_scope(ui, |ui| {
                ui.add(theme::primary_button_widget(open_icon, open_label))
            })
            .clicked()
            {
                *action = Some(ManuscriptAction::Open(detail_id));
            }
            egui::containers::menu::MenuButton::from_button(theme::icon_text_button(
                theme::Icon::Ellipsis,
                "更多",
            ))
            .ui(ui, |ui| {
                manuscript_menu(ui, detail_id, detail.status, false, false, action);
            });
        });
        ui.add_space(6.0);

        // 元数据是给人看的：先把要素里的身份引用换成名称。历史稿按自己的
        // 词库快照显示，不查当前词库临时补名字（见 docs/vocabulary-identity-design.md 6.2）。
        let readable = crate::units::identity::readable(&detail.snapshot, &self.config.vocabulary);

        let metadata_value_width = (ui.available_width() - 116.0).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt(("manuscript_metadata_scroll", detail_id))
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.strong("公文元数据");
                ui.add_space(4.0);
                egui::Grid::new("manuscript_metadata_grid")
                    .num_columns(2)
                    .min_col_width(76.0)
                    .max_col_width(metadata_value_width)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        let profile = &readable.profile;
                        metadata_grid_row(ui, "标题", &detail.title);
                        metadata_grid_row(ui, "文档类型", detail.kind.label());
                        // 密级按文档类型取：研究报告的在封面元数据里，不在版式要素里。
                        let (level, period) = detail.snapshot.security_marking();
                        metadata_grid_row(ui, "密级", joined_metadata(&[level, period]).as_str());
                        metadata_grid_row(
                            ui,
                            "文号",
                            present_or_dash(&export::element_display::official_number_label(
                                &detail.snapshot,
                            )),
                        );
                        if detail.kind.has_document_number() {
                            metadata_grid_row(
                                ui,
                                "发文年份",
                                present_or_dash(&detail.snapshot.document_year()),
                            );
                        }
                        metadata_grid_row(ui, "成文日期", present_or_dash(&detail.doc_date));
                        metadata_grid_row(ui, "发文单位", present_or_dash(&profile.issuing_unit));
                        metadata_grid_row(ui, "主送", present_or_dash(&profile.recipient));
                        metadata_grid_row(ui, "抄送", present_or_dash(&profile.copies_to));
                        if detail.kind.is_approval() {
                            metadata_grid_row(
                                ui,
                                "呈报领导",
                                present_or_dash(&profile.reporting_leaders),
                            );
                            metadata_grid_row(
                                ui,
                                "落款单位",
                                present_or_dash(&profile.signing_unit),
                            );
                        }
                        let responsible = match detail.kind {
                            TemplateKind::OfficialLetter => profile.letter_responsible_entries(),
                            TemplateKind::RedHeadApproval => {
                                crate::models::joint_responsible_entries(profile)
                            }
                            _ => profile
                                .single_responsible_rows()
                                .into_iter()
                                .take(1)
                                .collect(),
                        };
                        let responsible_units = responsible
                            .iter()
                            .map(|row| row.unit.as_str())
                            .filter(|unit| !unit.trim().is_empty())
                            .collect::<Vec<_>>()
                            .join("、");
                        metadata_grid_row(ui, "承办单位", present_or_dash(&responsible_units));
                        let contacts_metadata = responsible
                            .iter()
                            .filter(|row| {
                                !row.name.trim().is_empty() || !row.phone.trim().is_empty()
                            })
                            .map(|row| joined_metadata(&[&row.name, &row.phone]))
                            .collect::<Vec<_>>()
                            .join("；");
                        metadata_grid_row(ui, "联系人", present_or_dash(&contacts_metadata));
                        if !detail.snapshot.meeting_time.trim().is_empty() {
                            metadata_grid_row(ui, "会议时间", &detail.snapshot.meeting_time);
                        }
                        if !profile.meeting_location.trim().is_empty() {
                            metadata_grid_row(ui, "会议地点", &profile.meeting_location);
                        }
                        if !detail.snapshot.attendees.trim().is_empty() {
                            metadata_grid_row(ui, "参加人员", &detail.snapshot.attendees);
                        }
                        metadata_grid_row(ui, "创建", &short_date(&detail.created_at));
                        metadata_grid_row(ui, "更新", &short_date(&detail.updated_at));
                        if let Some(at) = &detail.published_at {
                            metadata_grid_row(ui, "发布", &short_date(at));
                        }
                        if let Some(at) = &detail.archived_at {
                            metadata_grid_row(ui, "归档", &short_date(at));
                        }
                        if !detail.notes.trim().is_empty() {
                            metadata_grid_row(ui, "备注", &detail.notes);
                        }
                    });

                if is_owner_kind(detail.kind) {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(format!(
                            "送批材料（{}）",
                            self.manuscript_package_titles.len()
                        ));
                        if ui
                            .add(theme::icon_text_button(theme::Icon::Package, "管理…"))
                            .on_hover_text("查看各件的提交版本，增删、调整顺序")
                            .clicked()
                        {
                            *action = Some(ManuscriptAction::OpenSendPackage(detail_id));
                        }
                    });
                    if self.manuscript_package_titles.is_empty() {
                        ui.weak("还没有送批材料。");
                    }
                    for (index, title) in self.manuscript_package_titles.iter().enumerate() {
                        ui.add(egui::Label::new(format!("{}. {title}", index + 1)).truncate())
                            .on_hover_text(title);
                    }
                }
                if !self.manuscript_referrers.is_empty() {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.strong("用作以下呈批件的送批材料");
                    for owner in &self.manuscript_referrers {
                        ui.horizontal(|ui| {
                            ui.colored_label(status_color(owner.status), owner.status.label());
                            if ui
                                .add(egui::Link::new(summarize(&owner.title, 24)))
                                .on_hover_text(format!("{}\n打开它的送批材料", owner.title))
                                .clicked()
                            {
                                *action = Some(ManuscriptAction::OpenSendPackage(owner.owner_id));
                            }
                        });
                    }
                }

                ui.add_space(10.0);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("版本历史（{}）", self.manuscript_versions.len()));
                    if self.manuscript_versions.len() >= 2
                        && ui
                            .add(theme::icon_text_button(theme::Icon::Compare, "对照…"))
                            .on_hover_text("默认对照最新版与上一版")
                            .clicked()
                    {
                        *action = Some(ManuscriptAction::OpenVersionDiff {
                            manuscript_id: detail_id,
                        });
                    }
                });
                if self.manuscript_versions.is_empty() {
                    ui.weak("暂无已提交版本。");
                } else {
                    let editable_status = matches!(
                        detail.status,
                        ManuscriptStatus::New | ManuscriptStatus::Draft
                    );
                    for version in self.manuscript_versions.iter().rev() {
                        theme::card().show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(format!("v{}", version.version_number));
                                ui.label(&version.name);
                                if version.is_latest {
                                    theme::chip(
                                        ui,
                                        "最新",
                                        theme::success(),
                                        theme::success_soft(),
                                    );
                                }
                                ui.weak(short_date(&version.created_at));
                            });
                            if !version.comment.trim().is_empty() {
                                ui.weak(summarize(&version.comment, 50));
                            }
                            ui.horizontal_wrapped(|ui| {
                                if editable_status
                                    && ui
                                        .add(theme::icon_text_button(theme::Icon::Edit, "载入编辑"))
                                        .clicked()
                                {
                                    *action = Some(ManuscriptAction::LoadVersion {
                                        manuscript_id: detail_id,
                                        version_number: version.version_number,
                                    });
                                }
                                if editable_status
                                    && ui
                                        .add(theme::icon_text_button(
                                            theme::Icon::RotateCcw,
                                            "回退至此版",
                                        ))
                                        .clicked()
                                {
                                    *action = Some(ManuscriptAction::RevertPending {
                                        manuscript_id: detail_id,
                                        version_number: version.version_number,
                                    });
                                }
                                if ui
                                    .add(theme::icon_text_button(
                                        theme::Icon::Compare,
                                        "与上一版对照",
                                    ))
                                    .clicked()
                                {
                                    *action = Some(ManuscriptAction::DiffVersion {
                                        manuscript_id: detail_id,
                                        version_number: version.version_number,
                                    });
                                }
                            });
                        });
                        ui.add_space(4.0);
                    }
                }

                if !pending_heads.is_empty() {
                    ui.add_space(6.0);
                    ui.separator();
                    ui.strong(format!("待处理导入分支（{}）", pending_heads.len()));
                    for head in &pending_heads {
                        ui.horizontal(|ui| {
                            ui.weak(format!("版本 {}", &head[..8.min(head.len())]));
                            if detail.status != ManuscriptStatus::Archived
                                && ui
                                    .add(theme::icon_text_button(theme::Icon::GitMerge, "继续合并"))
                                    .clicked()
                            {
                                pending_to_open = Some(head.clone());
                            }
                        });
                    }
                }

                ui.add_space(6.0);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("PDF 附件（{}）", detail.pdfs.len()));
                    if ui
                        .add(theme::icon_text_button(theme::Icon::Paperclip, "添加…"))
                        .on_hover_text("导入扫描盖章件等；归档后也可补充")
                        .clicked()
                    {
                        pick_pdfs = true;
                    }
                });
                if detail.pdfs.is_empty() {
                    ui.weak("暂无附件。");
                }
                for pdf in &detail.pdfs {
                    theme::card().show(ui, |ui| {
                        ui.add(egui::Label::new(&pdf.file_name).truncate())
                            .on_hover_text(&pdf.file_name);
                        ui.weak(short_date(&pdf.added_at));
                        ui.horizontal_wrapped(|ui| {
                            if theme::icon_button(ui, theme::Icon::Eye, "在应用内查看 PDF")
                                .clicked()
                            {
                                pdf_action = Some(PdfAction::Open(pdf.id));
                            }
                            if theme::icon_button(ui, theme::Icon::Save, "另存为").clicked() {
                                pdf_action = Some(PdfAction::SaveAs(pdf.id));
                            }
                            if self.manuscript_detail_delete_pdf == Some(pdf.id) {
                                if ui
                                    .add(theme::warning_icon_button(theme::Icon::Trash, "确认删除"))
                                    .clicked()
                                {
                                    delete_pdf = Some(pdf.id);
                                }
                                if ui.small_button("取消").clicked() {
                                    self.manuscript_detail_delete_pdf = None;
                                }
                            } else if theme::danger_icon_button(ui, theme::Icon::Trash, "删除附件")
                                .clicked()
                            {
                                self.manuscript_detail_delete_pdf = Some(pdf.id);
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            });

        if let Some(head) = pending_to_open {
            self.open_pending_merge(detail_id, &head);
        }
        if close {
            *action = Some(ManuscriptAction::CloseDetail);
        }
        if let Some(pdf_id) = delete_pdf {
            self.manuscript_detail_delete_pdf = None;
            pdf_action = Some(PdfAction::Delete(pdf_id));
        }
        if pick_pdfs {
            // 对话框在后台线程开，用户挑完再把附件入库。
            self.request_files(
                FileDialogSpec::pick_files().filter("扫描盖章 PDF", &["pdf"]),
                move |app, paths| {
                    let Some(paths) = paths else {
                        return;
                    };
                    if paths.is_empty() {
                        return;
                    }
                    if app.manuscript_attachment_busy {
                        app.status = "正在读取附件，请稍候再添加。".into();
                        return;
                    }
                    for path in &paths {
                        if let Err(error) = crate::file_limits::check_file_size(
                            path,
                            MAX_ATTACHMENT_BYTES,
                            "PDF 附件",
                        ) {
                            app.status = format!("添加附件失败：{error}");
                            return;
                        }
                    }
                    app.start_attachment_read(
                        AttachmentReadJob::Add {
                            manuscript_id: detail_id,
                        },
                        paths,
                    );
                },
            );
        }
        pdf_action
    }

    /// 状态流转不能把仍在内存里的修改变成只读且不再提示保存。
    fn manuscript_transition_blocked(&mut self, id: i64, action: &str) -> bool {
        let dirty = self
            .docs
            .iter()
            .any(|doc| doc.manuscript_id == Some(id) && doc.is_dirty());
        if dirty {
            self.status = format!("这篇稿件在起草页有未保存修改，请先保存后再{action}。");
        }
        dirty
    }

    pub(crate) fn apply_manuscript_action(&mut self, action: ManuscriptAction) {
        match action {
            ManuscriptAction::RowClick { .. } => unreachable!("行点击在列表帧末解析"),
            ManuscriptAction::ShowDetail(id) => self.refresh_detail(id),
            ManuscriptAction::CloseDetail => self.clear_manuscript_detail(),
            ManuscriptAction::Open(id) => self.open_in_editor(id),
            ManuscriptAction::CreateFromExisting(id) => self.create_from_existing(id),
            ManuscriptAction::PublishPending(id) => {
                if self.manuscript_transition_blocked(id, "发布") {
                    return;
                }
                if let Some(row) = self.manuscript_rows.iter().find(|row| row.id == id) {
                    self.manuscript_publish_confirm = Some((id, row.title.clone()));
                }
            }
            ManuscriptAction::Publish(id) => {
                if self.manuscript_transition_blocked(id, "发布") {
                    return;
                }
                self.transition_status(id, ManuscriptStatus::Published);
                self.sync_record_status(id);
            }
            ManuscriptAction::RevertToDraft(id) => {
                self.transition_status(id, ManuscriptStatus::Draft);
                self.sync_record_status(id);
            }
            ManuscriptAction::DeletePending(id) => {
                self.prepare_single_delete(id);
            }
            ManuscriptAction::OpenSendPackage(id) => self.open_send_package(id),
            ManuscriptAction::ArchivePending(id) => {
                if self.manuscript_transition_blocked(id, "归档") {
                    return;
                }
                let send_package = self
                    .manuscript_store
                    .as_ref()
                    .and_then(|store| store.archive_pin_preview(id).ok())
                    .flatten();
                self.manuscript_archive_pending = Some(ArchivePending {
                    manuscript_id: id,
                    pdf_paths: Vec::new(),
                    send_package,
                    pin_choice: PinChoice::default(),
                });
            }
            ManuscriptAction::Archive(id) => {
                if self.manuscript_transition_blocked(id, "归档") {
                    self.manuscript_archive_pending = None;
                    return;
                }
                let Some(pending) = self.manuscript_archive_pending.take() else {
                    self.status = "归档信息已失效，请重新打开归档确认。".into();
                    return;
                };
                if pending.pdf_paths.is_empty() {
                    self.archive_with_files(id, pending, &[]);
                    return;
                }
                if self.manuscript_attachment_busy {
                    self.manuscript_archive_pending = Some(pending);
                    self.status = "正在读取附件，请稍候再归档。".into();
                    return;
                }
                for path in &pending.pdf_paths {
                    if let Err(error) =
                        crate::file_limits::check_file_size(path, MAX_ATTACHMENT_BYTES, "PDF 附件")
                    {
                        self.manuscript_archive_pending = Some(pending);
                        self.status = format!("归档失败：{error}");
                        return;
                    }
                }
                let paths = pending.pdf_paths.clone();
                self.manuscript_archive_job = Some(pending);
                self.start_attachment_read(AttachmentReadJob::Archive { manuscript_id: id }, paths);
            }
            ManuscriptAction::Delete(id) => {
                // 界面里还有未保存的正文时，删除后的图片回收不能只看数据库：
                // 打开的新稿可能仍在引用同一张图。
                let live = self.open_doc_markdown();
                let result: anyhow::Result<()> = (|| {
                    let store = self
                        .manuscript_store
                        .as_mut()
                        .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
                    store.delete_preserving_live(id, &live)?;
                    Ok(())
                })();
                self.manuscript_dirty = true;
                match result {
                    Ok(()) => {
                        self.finish_manuscript_deletion(&[id]);
                        self.status = "已删除稿件。".into();
                    }
                    Err(error) => self.status = format!("删除失败：{error:#}"),
                }
            }
            ManuscriptAction::DeleteSelected(ids) => {
                let live = self.open_doc_markdown();
                let result: anyhow::Result<()> = (|| {
                    let store = self
                        .manuscript_store
                        .as_mut()
                        .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
                    store.delete_many_preserving_live(&ids, &live)?;
                    Ok(())
                })();
                self.manuscript_dirty = true;
                match result {
                    Ok(()) => {
                        self.finish_manuscript_deletion(&ids);
                        self.status = format!("已批量删除 {} 篇稿件。", ids.len());
                    }
                    Err(error) => self.status = format!("批量删除失败：{error:#}"),
                }
            }
            ManuscriptAction::DiffVersion {
                manuscript_id,
                version_number,
            } => {
                // 看某一版"改了什么"就是拿它跟上一版比：旧在左、新在右。
                self.version_diff = Some(VersionDiffState {
                    scope: VersionScope::Manuscript(manuscript_id),
                    from: (version_number > 1).then_some(version_number - 1),
                    to: Some(version_number),
                    to_is_current_config: false,
                    pair: crate::version_pair_view::VersionPairViewState::default(),
                });
            }
            ManuscriptAction::OpenVersionDiff { manuscript_id } => {
                let latest = self.manuscript_versions.last().map(|v| v.version_number);
                self.version_diff = Some(VersionDiffState {
                    scope: VersionScope::Manuscript(manuscript_id),
                    from: latest.and_then(|n| (n > 1).then_some(n - 1)),
                    to: latest,
                    to_is_current_config: false,
                    pair: crate::version_pair_view::VersionPairViewState::default(),
                });
            }
            ManuscriptAction::LoadVersion {
                manuscript_id,
                version_number,
            } => self.request_manuscript_version_load(manuscript_id, version_number),
            ManuscriptAction::RevertPending {
                manuscript_id,
                version_number,
            } => self.revert_confirm = Some((manuscript_id, version_number)),
        }
    }

    /// 主线程只做大小预检；整文件读取和 PDF 头校验放后台，读完回主线程入库。
    fn start_attachment_read(&mut self, job: AttachmentReadJob, paths: Vec<PathBuf>) {
        self.manuscript_attachment_busy = true;
        self.status = format!("正在读取 {} 个 PDF 附件…", paths.len());
        let tx = self.sender.clone();
        std::thread::spawn(move || {
            let result =
                manuscript_io::read_pdf_attachments(&paths).map_err(|error| format!("{error:#}"));
            let _ = tx.send(WorkerResult::ManuscriptAttachmentsRead { job, result });
        });
    }

    /// 后台附件读取完成：添加的直接批量入库，归档的接着走钉版与状态事务。
    pub(crate) fn apply_attachment_read(
        &mut self,
        job: AttachmentReadJob,
        result: Result<Vec<(String, Vec<u8>)>, String>,
    ) {
        self.manuscript_attachment_busy = false;
        match job {
            AttachmentReadJob::Add { manuscript_id } => match result {
                Ok(files) => {
                    let added = self
                        .manuscript_store
                        .as_mut()
                        .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))
                        .and_then(|store| store.add_pdfs(manuscript_id, &files));
                    self.manuscript_dirty = true;
                    if self
                        .manuscript_detail
                        .as_ref()
                        .is_some_and(|detail| detail.id == manuscript_id)
                    {
                        self.reload_detail();
                    }
                    match added {
                        Ok(count) => self.status = format!("已添加 {count} 个附件。"),
                        Err(error) => self.status = format!("添加附件失败：{error:#}"),
                    }
                }
                Err(error) => self.status = format!("添加附件失败：{error}"),
            },
            AttachmentReadJob::Archive { manuscript_id } => {
                let Some(pending) = self.manuscript_archive_job.take() else {
                    self.status = "归档信息已失效，请重新打开归档确认。".into();
                    return;
                };
                match result {
                    Ok(files) => self.archive_with_files(manuscript_id, pending, &files),
                    Err(error) => {
                        self.manuscript_archive_pending = Some(pending);
                        self.status = format!("归档失败：{error}");
                    }
                }
            }
        }
    }

    /// 附件已读齐后执行归档：钉版、附件和状态在同一个事务里落库；失败恢复确认框，
    /// 用户不必重新选文件。
    fn archive_with_files(
        &mut self,
        id: i64,
        pending: ArchivePending,
        files: &[(String, Vec<u8>)],
    ) {
        if self.manuscript_transition_blocked(id, "归档") {
            self.manuscript_archive_pending = Some(pending);
            return;
        }
        let pin_choice = pending.pin_choice;
        let result = self
            .manuscript_store
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))
            .and_then(|store| store.archive_with_send_package_and_pdfs(id, pin_choice, files));
        self.manuscript_dirty = true;
        match result {
            Ok(()) => {
                self.sync_record_status(id);
                self.status = if files.is_empty() {
                    "已归档。".into()
                } else {
                    format!("已归档，附带 {} 个 PDF 附件。", files.len())
                };
            }
            Err(error) => {
                self.manuscript_archive_pending = Some(pending);
                self.status = format!("归档失败：{error:#}");
            }
        }
    }

    fn prepare_single_delete(&mut self, id: i64) {
        let result = (|| {
            let store = self
                .manuscript_store
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
            let brief = store
                .manuscript_brief(id)?
                .ok_or_else(|| anyhow::anyhow!("稿件不存在或已被删除"))?;
            anyhow::ensure!(
                brief.status != ManuscriptStatus::Archived,
                "归档稿件不可删除"
            );
            Ok::<_, anyhow::Error>(SingleDeleteConfirm {
                id,
                title: brief.title,
                refs: store.send_package_referrers(id)?,
                open_in_tab: self.doc_index_of_manuscript(id).is_some(),
                owned_items: store.send_package_items(id)?.len(),
                export_count: store.send_package_exports(id)?.len(),
            })
        })();
        match result {
            Ok(confirm) => self.manuscript_delete_confirm = Some(confirm),
            Err(error) => self.status = format!("无法删除稿件：{error:#}"),
        }
    }

    fn finish_manuscript_deletion(&mut self, ids: &[i64]) {
        for &id in ids {
            self.detach_docs_of(id);
            self.manuscript_selected.remove(&id);
        }
        if self
            .manuscript_detail
            .as_ref()
            .is_some_and(|detail| ids.contains(&detail.id))
        {
            self.clear_manuscript_detail();
        }
        self.remember_session();
    }

    /// 当前打开的全部正文（含未保存的新稿和版本载入内容），供删除后的图片回收
    /// 判断“还有谁在引用”。删除本身不需要这些内容写库。
    fn open_doc_markdown(&self) -> Vec<String> {
        self.docs
            .iter()
            .map(|doc| doc.generated_markdown.clone())
            .collect()
    }

    pub(crate) fn clear_manuscript_detail(&mut self) {
        self.manuscript_detail = None;
        self.manuscript_detail_delete_pdf = None;
        self.manuscript_versions.clear();
        self.manuscript_package_titles.clear();
        self.manuscript_referrers.clear();
        self.manuscript_pending_heads.clear();
    }

    pub(crate) fn apply_pdf_action(&mut self, action: PdfAction) {
        match action {
            PdfAction::Open(id) => self.open_pdf_attachment(id),
            PdfAction::SaveAs(id) => self.save_pdf_attachment(id),
            PdfAction::Delete(id) => {
                let result: anyhow::Result<()> = (|| {
                    let store = self
                        .manuscript_store
                        .as_mut()
                        .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
                    store.remove_pdf(id)?;
                    Ok(())
                })();
                self.manuscript_detail_delete_pdf = None;
                self.reload_detail();
                match result {
                    Ok(()) => self.status = "已删除附件。".into(),
                    Err(error) => self.status = format!("删除附件失败：{error:#}"),
                }
            }
        }
    }

    pub(crate) fn transition_status(&mut self, id: i64, target: ManuscriptStatus) {
        let result: anyhow::Result<()> = (|| {
            let store = self
                .manuscript_store
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
            store.set_status(id, target)?;
            Ok(())
        })();
        self.manuscript_dirty = true;
        match result {
            Ok(()) => self.status = format!("稿件已转为{}。", target.label()),
            Err(error) => self.status = format!("状态流转失败：{error:#}"),
        }
    }

    pub(crate) fn refresh_detail(&mut self, id: i64) {
        let result: anyhow::Result<Option<ManuscriptRecord>> = (|| {
            let store = self
                .manuscript_store
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
            store.get_for_detail(id)
        })();
        match result {
            Ok(Some(record)) => {
                self.manuscript_active_row = Some(id);
                if self.manuscript_detail.as_ref().map(|detail| detail.id) != Some(id) {
                    self.manuscript_detail_delete_pdf = None;
                }
                self.manuscript_detail = Some(record);
                self.refresh_manuscript_versions(id);
                self.refresh_detail_send_package(id);
                self.manuscript_pending_heads = self
                    .manuscript_store
                    .as_ref()
                    .and_then(|store| store.pending_sync_heads(id).ok())
                    .unwrap_or_default();
            }
            Ok(None) => {
                self.status = "稿件不存在或已被删除。".into();
                self.clear_manuscript_detail();
            }
            Err(error) => {
                self.status = format!("读取稿件失败：{error:#}");
                self.clear_manuscript_detail();
            }
        }
    }

    /// 载入详情时同步读取该稿件的版本历史列表。
    pub(crate) fn refresh_manuscript_versions(&mut self, id: i64) {
        self.manuscript_versions = self
            .manuscript_store
            .as_mut()
            .and_then(|store| store.list_manuscript_versions(id).ok())
            .unwrap_or_default();
    }

    /// 载入详情时同步读取送批材料（呈批件的清单标题）与引用它的呈批件。
    pub(crate) fn refresh_detail_send_package(&mut self, id: i64) {
        self.manuscript_package_titles.clear();
        self.manuscript_referrers.clear();
        let Some(store) = self.manuscript_store.as_ref() else {
            return;
        };
        if let Ok(items) = store.send_package_items(id) {
            self.manuscript_package_titles = items
                .iter()
                .map(|item| {
                    item.manuscript_id
                        .and_then(|item_id| store.manuscript_brief(item_id).ok().flatten())
                        .map(|brief| brief.title)
                        .unwrap_or_else(|| "（本机未找到该稿件）".into())
                })
                .collect();
        }
        self.manuscript_referrers = store.send_package_referrers(id).unwrap_or_default();
    }

    /// 按当前勾选算出批量删除的范围并冻结：归档稿件、被已归档呈批件用作送批材料的
    /// 稿件都保留不动，其余才删。
    pub(crate) fn prepare_batch_delete(&self) -> BatchDeleteConfirm {
        let used_by_archived = |id: i64| {
            self.manuscript_store.as_ref().is_some_and(|store| {
                store.send_package_referrers(id).is_ok_and(|refs| {
                    refs.iter()
                        .any(|owner| owner.status == ManuscriptStatus::Archived)
                })
            })
        };
        let candidates = self
            .manuscript_rows
            .iter()
            .filter(|row| {
                self.manuscript_selected.contains(&row.id)
                    && row.status != ManuscriptStatus::Archived
            })
            .map(|row| row.id)
            .collect::<Vec<_>>();
        let (blocked, deletable): (Vec<i64>, Vec<i64>) =
            candidates.into_iter().partition(|&id| used_by_archived(id));
        let mut owned_items = 0;
        let mut export_count = 0;
        if let Some(store) = self.manuscript_store.as_ref() {
            for id in &deletable {
                owned_items += store.send_package_items(*id).map_or(0, |items| items.len());
                export_count += store
                    .send_package_exports(*id)
                    .map_or(0, |exports| exports.len());
            }
        }
        BatchDeleteConfirm {
            archived: self
                .manuscript_selected
                .len()
                .saturating_sub(deletable.len() + blocked.len()),
            packaged: blocked.len(),
            owned_items,
            export_count,
            deletable,
        }
    }

    /// ZIP 密码框点了提交：校验通过就执行，否则把错误写回框里。
    pub(crate) fn submit_zip_password(&mut self) {
        let Some(dialog) = self.manuscript_zip_password.as_mut() else {
            return;
        };
        let validation = if !dialog.password.is_empty() {
            Ok(())
        } else {
            Err(anyhow::anyhow!("请输入压缩包密码"))
        };
        if let Err(error) = validation {
            dialog.error = Some(format!("{error:#}"));
            return;
        }
        let Some(dialog) = self.manuscript_zip_password.take() else {
            return;
        };
        self.run_zip_password_action(dialog.purpose, dialog.password, dialog.remember);
    }

    pub(crate) fn reload_detail(&mut self) {
        let Some(id) = self.manuscript_detail.as_ref().map(|d| d.id) else {
            return;
        };
        let active = self.manuscript_active_row;
        self.refresh_detail(id);
        self.manuscript_active_row = active;
    }

    /// 打开稿件。已经开着就切到那个标签，否则新开一个。不自动改状态
    /// （打开查看不翻状态）。
    pub(crate) fn open_in_editor(&mut self, id: i64) {
        if self.focus_manuscript(id) {
            let title = self.doc().title();
            self.status = format!("已切换到已打开的《{title}》。");
            return;
        }
        let result: anyhow::Result<Option<ManuscriptRecord>> = (|| {
            let store = self
                .manuscript_store
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
            store.get_for_editor(id)
        })();
        match result {
            Ok(Some(record)) => {
                let title = record.title.clone();
                let record_status = record.status;
                let mut session = DraftSession::from_parts(
                    0,
                    Some(record.id),
                    record.snapshot,
                    record.content_markdown,
                );
                session.record_status = record.status;
                session.mark_saved();
                self.open_doc(session);
                self.refresh_committed_baseline(self.active_doc);
                self.status = match record_status {
                    ManuscriptStatus::Published => {
                        format!("已打开已发布稿件《{title}》，当前为只读；退回草稿后可编辑。")
                    }
                    ManuscriptStatus::Archived => {
                        format!("已打开归档稿件《{title}》，当前为只读。")
                    }
                    _ => format!("已打开稿件《{title}》，可继续编辑并保存。"),
                };
            }
            Ok(None) => self.status = "稿件不存在或已被删除。".into(),
            Err(error) => self.status = format!("载入稿件失败：{error:#}"),
        }
    }

    /// 从正文检索打开：先开稿，再把查找条定位到命中的查询词。
    pub(crate) fn open_in_editor_at_query(&mut self, id: i64, query: &str) {
        self.open_in_editor(id);
        if self.active_doc_ref().and_then(|doc| doc.manuscript_id) != Some(id) {
            return;
        }
        let find = &mut self.doc_mut().markdown_find;
        find.open = true;
        find.query = query.to_string();
        find.current = 0;
        find.focus_query = false;
        find.synced = None;
    }

    /// 复制现有稿件为一份尚未入库的新稿，开在新标签里。只继承可编辑内容，
    /// 不继承原记录身份、生命周期状态、版本历史和 PDF 附件；首次保存会走
    /// 新建分支，绝不覆盖来源稿。
    pub(crate) fn create_from_existing(&mut self, id: i64) {
        let result: anyhow::Result<Option<ManuscriptRecord>> = (|| {
            let store = self
                .manuscript_store
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))?;
            store.get_for_editor(id)
        })();
        match result {
            Ok(Some(record)) => {
                let title = record.title.clone();
                self.open_doc(DraftSession::from_parts(
                    0,
                    None,
                    record.snapshot,
                    record.content_markdown,
                ));
                self.status = format!(
                    "已基于《{title}》新建公文。修改后点“保存到稿件库”将新增一条草稿，不会覆盖原稿。"
                );
            }
            Ok(None) => self.status = "来源稿件不存在或已被删除。".into(),
            Err(error) => self.status = format!("基于现有公文新建失败：{error:#}"),
        }
    }

    /// 显式保存：先整篇规范标点，再入稿件库。
    ///
    /// 只有用户明确按保存（`Ctrl+S`、标题栏、保存并关闭、提交版本）才走这里；
    /// 自动保存、切标签、首次输入新稿走 [`Self::save_to_manuscript_library_quiet`]，
    /// 不碰源码。
    pub(crate) fn save_to_manuscript_library(&mut self) {
        let _ = self.save_to_manuscript_library_impl(true, None);
    }

    /// 显式保存，带编辑器上下文：整篇规范后写回，可用一次 `Ctrl+Z` 撤回。
    pub(crate) fn save_to_manuscript_library_with_ctx(&mut self, ctx: &egui::Context) {
        let _ = self.save_to_manuscript_library_impl(true, Some(ctx));
    }

    /// 后台保存：原样入库，不跑整篇标点规范。
    pub(crate) fn save_to_manuscript_library_quiet(&mut self) {
        let _ = self.save_to_manuscript_library_impl(false, None);
    }

    /// 备份前也复用普通保存路径，但不跑标点规范；失败交给调用方，防止导出旧内容。
    pub(crate) fn try_save_to_manuscript_library(&mut self) -> anyhow::Result<()> {
        self.save_to_manuscript_library_impl(false, None)
    }

    fn save_to_manuscript_library_impl(
        &mut self,
        normalize: bool,
        ctx: Option<&egui::Context>,
    ) -> anyhow::Result<()> {
        // 先把会失败的前置检查做完：库不可用、归档/已发布、记录被删。
        // 检查通过之前一个字都不改，避免保存失败却把正文规整了。
        let current_id = self.doc().manuscript_id;
        let preflight: anyhow::Result<String> = (|| {
            let Some(id) = current_id else {
                return Ok(String::new());
            };
            let store = self
                .manuscript_store
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("稿件库不可用，无法保存"))?;
            let status = store
                .manuscript_brief(id)?
                .ok_or_else(|| anyhow::anyhow!("稿件不存在或已被删除"))?
                .status;
            if status == ManuscriptStatus::Archived {
                anyhow::bail!("归档稿件不可修改，请在稿件管理页查看。");
            }
            if status == ManuscriptStatus::Published {
                anyhow::bail!("该稿件已发布，请先在稿件管理页“退回草稿”再修改。");
            }
            store
                .notes_of(id)?
                .ok_or_else(|| anyhow::anyhow!("稿件不存在或已被删除"))
        })();
        let notes = match preflight {
            Ok(notes) => notes,
            Err(error) => {
                self.status = format!("保存失败：{error:#}");
                return Err(error);
            }
        };

        let raw = self.doc().generated_markdown.clone();
        let cursor_before = ctx.and_then(|ctx| {
            crate::draft_page::editor::bind_editor(ctx, self.doc().key);
            crate::draft_page::editor_cursor(ctx, &raw)
        });
        // 光标在文末或没有编辑器上下文时不需要源码坐标映射，省掉一次全文 diff。
        let need_map = cursor_before.is_some_and(|cursor| cursor < raw.len());
        let corrected = if normalize {
            if need_map {
                crate::punctuation::normalize_for_save_for_kind(&raw)
            } else {
                crate::punctuation::normalize_for_save_for_kind_without_map(&raw)
            }
        } else {
            crate::punctuation::Corrected::unchanged(raw.clone())
        };
        let snapshot = self.doc().draft.clone();
        let content = corrected.text.clone();
        let title = export::document_title(&snapshot, &content);
        let result: anyhow::Result<String> = (|| {
            let store = self
                .manuscript_store
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("稿件库不可用，无法保存"))?;
            if let Some(id) = current_id {
                store.update(
                    id,
                    &ManuscriptUpdate {
                        snapshot,
                        content_markdown: content.clone(),
                        notes,
                    },
                )?;
                Ok(format!("已更新稿件《{title}》。"))
            } else {
                let new_id = store.create(
                    &NewManuscript {
                        snapshot,
                        content_markdown: content.clone(),
                        notes: String::new(),
                        status: ManuscriptStatus::Draft,
                        ..Default::default()
                    },
                    None,
                )?;
                self.doc_mut().manuscript_id = Some(new_id);
                Ok(format!(
                    "已保存为草稿《{title}》，后续保存会更新同一条记录。"
                ))
            }
        })();
        self.manuscript_dirty = true;
        match result {
            Ok(message) => {
                // 保存成功后才把规范结果写回编辑器；保存失败时源码保持原样。
                if corrected.changed() && content != raw {
                    if let Some(ctx) = ctx {
                        let key = self.doc().key;
                        crate::draft_page::editor::bind_editor(ctx, key);
                        let cursor = match cursor_before {
                            Some(cursor) if cursor < raw.len() => {
                                let mapped = corrected.map.to_new(cursor..cursor).start;
                                mapped.min(content.len())
                            }
                            _ => content.len(),
                        };
                        crate::draft_page::replace_with_undo_for_key(
                            ctx,
                            key,
                            true,
                            &mut self.doc_mut().generated_markdown,
                            content,
                            cursor..cursor,
                        );
                    } else {
                        self.doc_mut().generated_markdown = content;
                    }
                }
                if normalize {
                    // 显式保存立即刷新校验与版本基线，并撤销未到期的静默防抖。
                    self.draft_page().revalidate();
                    self.doc_mut().revalidate_due_at = None;
                    self.doc_mut().mark_saved();
                    self.refresh_committed_baseline(self.active_doc);
                } else {
                    // 静默保存不在保存当帧全量 revalidate，合并成防抖后的轻量刷新。
                    self.doc_mut().mark_saved();
                    self.schedule_quiet_revalidation(self.active_doc);
                }
                self.status = if corrected.changed() {
                    format!(
                        "{message} 已自动规范 {} 处：{}。",
                        corrected.changes.len(),
                        corrected.summary()
                    )
                } else {
                    message
                };
                Ok(())
            }
            Err(error) => {
                self.status = format!("保存失败：{error:#}");
                Err(error)
            }
        }
    }

    /// 新开一篇空白稿件的标签。
    pub(crate) fn new_blank_manuscript(&mut self) {
        let session = DraftSession::blank(0, &self.config);
        self.open_doc(session);
        self.status = "已新建空白稿件：点“保存到稿件库”将新增一条草稿记录。".into();
    }

    /// 主菜单「按文种新建」：直接以指定文种和对应默认套版要素开一篇空白稿。
    pub(crate) fn new_manuscript_of_kind(&mut self, kind: crate::models::TemplateKind) {
        let session = DraftSession::blank_of_kind(0, &self.config, kind);
        self.open_doc(session);
        self.status = format!(
            "已新建空白「{}」文档：点左上角「保存」或按 Ctrl+S 存入稿件库。",
            kind.label()
        );
    }

    /// 选一个现成文档，把它转成 markdown，作为一篇新稿件打开。
    /// 只带正文——抬头、文号这些要素还得在左侧要素区自己填。
    pub(crate) fn new_manuscript_from_document(&mut self, ctx: &egui::Context) {
        let ctx_for_cb = ctx.clone();
        self.request_file(doc_import::file_dialog_spec(), move |app, path| {
            let Some(path) = path else {
                return;
            };
            app.queue_manuscript_from_document(&ctx_for_cb, path);
        });
    }

    /// 按文件名顺序合并目录第一层的 Markdown，新建一篇研究报告。
    pub(crate) fn new_research_manuscript_from_folder(&mut self, ctx: &egui::Context) {
        let ctx_for_cb = ctx.clone();
        self.request_file(doc_import::folder_spec(), move |app, folder| {
            let Some(folder) = folder else {
                return;
            };
            app.start_research_folder_import(&ctx_for_cb, folder);
        });
    }

    /// 后台合并研究报告 Markdown 并入库相对图片；工作区切换或锁定导致结果未采用时，
    /// 回滚已新建的图片引用（`created_images`），避免留下孤儿引用。
    pub(crate) fn start_research_folder_import(&mut self, ctx: &egui::Context, folder: PathBuf) {
        let label = folder.display().to_string();
        self.status = format!("正在后台合并研究报告文件夹 {label}…");
        self.spawn_guarded_task(
            ctx,
            move || doc_import::import_research_folder(&folder),
            |app, result| app.apply_research_folder_result(result),
            |app, result| {
                if let Ok(imported) = &result {
                    crate::images::discard_refs(&imported.created_images);
                }
                app.status = "工作区已切换或锁定，已放弃研究报告文件夹导入。".into();
            },
        );
    }

    fn apply_research_folder_result(
        &mut self,
        result: anyhow::Result<doc_import::ResearchFolderImport>,
    ) {
        match result {
            Ok(imported) => {
                let chars = imported.markdown.chars().count();
                let count = imported.file_names.len();
                let names = imported.file_names.join("、");
                let session = DraftSession::with_research_markdown(
                    0,
                    imported.markdown,
                    imported.title,
                    imported.metadata,
                );
                let skipped = imported.skipped_images.clone();
                self.open_doc(session);
                self.status =
                    format!("已按文件名顺序合并 {count} 个 Markdown（{chars} 字）：{names}");
                // 缺图不阻断导入，但必须说出来：正文里这些引用还指着原文件夹，
                // 不补齐的话编译 PDF 时才会失败。
                if !skipped.is_empty() {
                    self.status.push_str(&format!(
                        "；{} 张图片未能入库，请补齐后重新插入：{}",
                        skipped.len(),
                        skipped.join("、")
                    ));
                }
            }
            Err(error) => self.status = format!("研究报告文件夹导入失败：{error:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{VersionTarget, management_samples::fixture};

    fn saved_manuscript() -> (GongwenApp, i64) {
        let mut app = fixture();
        app.config.auto_save = false;
        app.doc_mut().draft.title_hint = "测试稿件".into();
        app.doc_mut().generated_markdown = "第一版正文。".into();
        app.try_save_to_manuscript_library().unwrap();
        let id = app.doc().manuscript_id.unwrap();
        (app, id)
    }

    fn commit_first_version(app: &mut GongwenApp, id: i64) {
        let snapshot = app.doc().draft.clone();
        let content = app.doc().generated_markdown.clone();
        app.manuscript_store
            .as_mut()
            .unwrap()
            .commit_manuscript_version(id, "第一版", "", &snapshot, &content, "")
            .unwrap();
    }

    #[test]
    fn explicit_save_normalizes_document_numbers_and_list_tail() {
        let (mut app, id) = saved_manuscript();
        app.doc_mut().generated_markdown =
            "1. 第一项，\n1. 第二项\n\n按照某办函[2026]12号办理。".into();
        app.save_to_manuscript_library();
        assert_eq!(
            app.doc().generated_markdown,
            "1. 第一项。\n1. 第二项。\n\n按照某办函〔2026〕12号办理。"
        );
        let saved = app
            .manuscript_store
            .as_mut()
            .unwrap()
            .get_for_editor(id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.content_markdown, app.doc().generated_markdown);
        assert!(!app.doc().is_dirty());
    }

    #[test]
    fn explicit_research_save_normalizes_punctuation() {
        let (mut app, id) = saved_manuscript();
        app.doc_mut().draft.kind = crate::models::TemplateKind::ResearchReport;
        app.doc_mut().generated_markdown =
            "研究背景,主要方法;结果:发现(附件)!!他说...\n\n1. 第一项\n2. 第二项\n".into();
        app.save_to_manuscript_library();
        assert_eq!(
            app.doc().generated_markdown,
            "研究背景，主要方法；结果：发现（附件）！他说……\n\n1. 第一项。\n2. 第二项。\n"
        );
        let saved = app
            .manuscript_store
            .as_mut()
            .unwrap()
            .get_for_editor(id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.content_markdown, app.doc().generated_markdown);
    }

    #[test]
    fn background_save_keeps_source_verbatim() {
        let (mut app, id) = saved_manuscript();
        let raw = "1. 第一项，\n1. 第二项\n\n按照某办函[2026]12号办理。";
        app.doc_mut().generated_markdown = raw.into();
        app.save_to_manuscript_library_quiet();
        assert_eq!(app.doc().generated_markdown, raw);
        let saved = app
            .manuscript_store
            .as_mut()
            .unwrap()
            .get_for_editor(id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.content_markdown, raw);
    }

    #[test]
    fn failed_explicit_save_does_not_touch_source() {
        let (mut app, id) = saved_manuscript();
        app.manuscript_store
            .as_mut()
            .unwrap()
            .set_status(id, ManuscriptStatus::Archived)
            .unwrap();
        let raw = "1. 第一项，\n1. 第二项\n\n按照某办函[2026]12号办理。";
        app.doc_mut().generated_markdown = raw.into();
        assert_eq!(app.doc().manuscript_id, Some(id), "测试稿件应已入库");
        let brief = app
            .manuscript_store
            .as_mut()
            .unwrap()
            .manuscript_brief(id)
            .unwrap()
            .unwrap();
        assert_eq!(brief.status, ManuscriptStatus::Archived);
        app.save_to_manuscript_library();
        assert_eq!(app.doc().generated_markdown, raw);
        assert!(app.status.contains("归档稿件不可修改"), "{}", app.status);
    }

    #[test]
    fn detail_version_load_prompts_before_replacing_dirty_editor() {
        let (mut app, id) = saved_manuscript();
        commit_first_version(&mut app, id);
        app.doc_mut().generated_markdown = "尚未保存的修改。".into();

        app.apply_manuscript_action(ManuscriptAction::LoadVersion {
            manuscript_id: id,
            version_number: 1,
        });

        let prompt = app.version_switch.as_ref().expect("应先确认未保存修改");
        assert_eq!(prompt.manuscript_id, id);
        assert_eq!(prompt.target, VersionTarget::Version(1));
        assert_eq!(app.doc().generated_markdown, "尚未保存的修改。");
        assert!(app.doc().loaded_version.is_none());
    }

    #[test]
    fn publish_and_archive_leave_dirty_editor_editable_and_draft() {
        let (mut app, id) = saved_manuscript();
        app.doc_mut().generated_markdown = "尚未保存的修改。".into();

        app.apply_manuscript_action(ManuscriptAction::PublishPending(id));
        assert!(app.manuscript_publish_confirm.is_none());
        app.apply_manuscript_action(ManuscriptAction::ArchivePending(id));
        assert!(app.manuscript_archive_pending.is_none());
        app.apply_manuscript_action(ManuscriptAction::Publish(id));
        app.apply_manuscript_action(ManuscriptAction::Archive(id));

        assert_eq!(app.doc().record_status, ManuscriptStatus::Draft);
        assert!(!app.doc().read_only());
        assert!(app.doc().is_dirty());
        assert_eq!(app.doc().generated_markdown, "尚未保存的修改。");
        assert_eq!(
            app.manuscript_store
                .as_ref()
                .unwrap()
                .manuscript_brief(id)
                .unwrap()
                .unwrap()
                .status,
            ManuscriptStatus::Draft
        );
    }

    #[test]
    fn published_manuscript_cannot_load_or_revert_version_for_editing() {
        let (mut app, id) = saved_manuscript();
        commit_first_version(&mut app, id);
        app.doc_mut().generated_markdown = "发布时的当前内容。".into();
        app.try_save_to_manuscript_library().unwrap();
        app.manuscript_store
            .as_mut()
            .unwrap()
            .set_status(id, ManuscriptStatus::Published)
            .unwrap();
        app.doc_mut().record_status = ManuscriptStatus::Published;

        app.load_manuscript_version(id, 1);
        assert_eq!(app.doc().generated_markdown, "发布时的当前内容。");
        app.revert_to_version(id, 1);

        let record = app
            .manuscript_store
            .as_ref()
            .unwrap()
            .get_for_editor(id)
            .unwrap()
            .unwrap();
        assert_eq!(record.status, ManuscriptStatus::Published);
        assert_eq!(record.content_markdown, "发布时的当前内容。");
        assert_eq!(app.doc().record_status, ManuscriptStatus::Published);
    }

    #[test]
    fn background_attachment_read_completes_add_and_archive() {
        let (mut app, id) = saved_manuscript();
        app.apply_attachment_read(
            AttachmentReadJob::Add { manuscript_id: id },
            Ok(vec![("扫描件.pdf".into(), b"%PDF-1.4 scan".to_vec())]),
        );
        let record = app
            .manuscript_store
            .as_mut()
            .unwrap()
            .get(id)
            .unwrap()
            .unwrap();
        assert_eq!(record.pdfs.len(), 1);
        assert!(!app.manuscript_attachment_busy);

        app.manuscript_archive_job = Some(ArchivePending {
            manuscript_id: id,
            pdf_paths: Vec::new(),
            send_package: None,
            pin_choice: PinChoice::default(),
        });
        app.apply_attachment_read(
            AttachmentReadJob::Archive { manuscript_id: id },
            Ok(vec![("盖章件.pdf".into(), b"%PDF-1.4 stamp".to_vec())]),
        );
        let record = app
            .manuscript_store
            .as_mut()
            .unwrap()
            .get(id)
            .unwrap()
            .unwrap();
        assert_eq!(record.status, ManuscriptStatus::Archived);
        assert_eq!(record.pdfs.len(), 2);
        assert!(app.status.contains("已归档"));
    }

    #[test]
    fn failed_background_archive_read_restores_confirmation() {
        let (mut app, id) = saved_manuscript();
        app.manuscript_archive_job = Some(ArchivePending {
            manuscript_id: id,
            pdf_paths: vec![PathBuf::from("missing.pdf")],
            send_package: None,
            pin_choice: PinChoice::default(),
        });
        app.apply_attachment_read(
            AttachmentReadJob::Archive { manuscript_id: id },
            Err("读取失败".into()),
        );
        assert!(app.manuscript_archive_pending.is_some());
        assert!(app.status.contains("归档失败"));
        assert!(!app.manuscript_attachment_busy);
    }

    #[test]
    fn unreadable_archive_pdf_leaves_manuscript_unarchived() {
        let (mut app, id) = saved_manuscript();
        let missing =
            std::env::temp_dir().join(format!("gongwen-archive-test-{}.pdf", uuid::Uuid::new_v4()));
        app.manuscript_archive_pending = Some(ArchivePending {
            manuscript_id: id,
            pdf_paths: vec![missing],
            send_package: None,
            pin_choice: PinChoice::default(),
        });

        app.apply_manuscript_action(ManuscriptAction::Archive(id));

        assert_eq!(
            app.manuscript_store
                .as_ref()
                .unwrap()
                .manuscript_brief(id)
                .unwrap()
                .unwrap()
                .status,
            ManuscriptStatus::Draft
        );
        assert!(app.status.contains("归档失败"));
        assert!(
            app.manuscript_archive_pending.is_some(),
            "读取失败应保留已选文件，让用户换一个或移除"
        );
    }
}
