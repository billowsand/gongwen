//! 工作计划在稿件管理里的分类页与计划标签页接线。
//!
//! 计划已从任务助手迁出：稿件管理页顶部分类「稿件 / 路线图 / 周工作计划」，计划
//! 列表在稿件管理内，打开后进入独立标签页（只读分析 + 悬浮弹窗编辑）。导出走统一
//! 导出会话；Excel 导入后台解析、预览确认后入库。

use super::GongwenApp;
use crate::app::export_flow::{DestinationOffer, ExportRequest, SealOffer};
use crate::app::file_dialog::FileDialogSpec;
use crate::app::tabs::TabRef;
use crate::export::pipeline::policy::Sensitivity;
use crate::export::pipeline::seal::SealMode;
use crate::theme;
use crate::work_plan::{DocKind, ImportedDoc};
use crate::work_plan_ui::Action;
use eframe::egui;

/// 稿件管理页顶部三分类。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ManuscriptSection {
    #[default]
    Manuscripts,
    Roadmap,
    Weekly,
}

impl GongwenApp {
    fn drain_plan_status(&mut self) {
        if let Some(notice) = self.work_plan_ui.notice.take() {
            self.status = notice;
        }
        if let Some(error) = self.work_plan_ui.error.take() {
            self.status = error;
        }
    }

    /// 稿件管理页顶部的「稿件 / 路线图 / 周工作计划」分段切换。
    pub(crate) fn manuscript_section_switch(&mut self, ui: &mut egui::Ui) {
        theme::segmented(ui, |ui| {
            for (section, label) in [
                (ManuscriptSection::Manuscripts, "稿件"),
                (ManuscriptSection::Roadmap, "路线图"),
                (ManuscriptSection::Weekly, "周工作计划"),
            ] {
                if ui
                    .selectable_label(self.manuscript_section == section, label)
                    .clicked()
                {
                    self.manuscript_section = section;
                }
            }
        });
    }

    /// 稿件管理里的路线图 / 周工作计划列表。
    pub(crate) fn work_plan_library_ui(&mut self, ui: &mut egui::Ui, kind: DocKind) {
        let Some(store) = self.work_plan_store.as_mut() else {
            ui.colored_label(theme::warn(), "工作计划数据库不可用。");
            return;
        };
        let rows = match store.list(kind) {
            Ok(rows) => rows,
            Err(error) => {
                ui.colored_label(theme::warn(), format!("读取列表失败：{error:#}"));
                return;
            }
        };
        let mut open_id: Option<i64> = None;
        let mut created: Option<i64> = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!("{}（共 {} 份）", kind.label(), rows.len())).heading(),
            );
            if theme::primary_icon_button(
                ui,
                theme::Icon::Plus,
                if kind == DocKind::Roadmap {
                    "新建路线图"
                } else {
                    "新建周工作计划"
                },
            )
            .clicked()
            {
                let title = if kind == DocKind::Roadmap {
                    "新建路线图"
                } else {
                    "新建周工作台账"
                };
                let result = match kind {
                    DocKind::Roadmap => self
                        .work_plan_store
                        .as_mut()
                        .unwrap()
                        .create_roadmap(title)
                        .map(|doc| doc.manuscript_id),
                    DocKind::Weekly => self
                        .work_plan_store
                        .as_mut()
                        .unwrap()
                        .create_weekly(title)
                        .map(|doc| doc.manuscript_id),
                };
                match result {
                    Ok(id) => created = Some(id),
                    Err(error) => self.work_plan_ui.fail(format!("新建失败：{error:#}")),
                }
            }
            if ui
                .add(theme::secondary_icon_button(
                    theme::Icon::Package,
                    "导出稿件包（.gwx）",
                ))
                .on_hover_text("把当前分类下的路线图 / 周工作计划连同版本导出为 .gwx 稿件包")
                .clicked()
            {
                let ids: Vec<i64> = self
                    .work_plan_store
                    .as_ref()
                    .and_then(|store| store.list(kind).ok())
                    .map(|rows| rows.into_iter().map(|row| row.manuscript_id).collect())
                    .unwrap_or_default();
                self.export_plan_ids_package(ids, kind.label());
            }
            if ui
                .add(theme::secondary_icon_button(
                    theme::Icon::PackageOpen,
                    "导入稿件包（.gwx）",
                ))
                .on_hover_text("从 .gwx 稿件包导入工作计划或公文，先预览后确认")
                .clicked()
            {
                self.start_import_manuscript();
            }
            if ui
                .add(theme::secondary_icon_button(
                    theme::Icon::Import,
                    "导入 Excel…",
                ))
                .on_hover_text("从路线图 / 周工作报表 Excel 导入，先预览后确认")
                .clicked()
            {
                self.work_plan_ui.request_import = true;
            }
            ui.label("搜索");
            ui.add(
                egui::TextEdit::singleline(&mut self.work_plan_ui.library_query)
                    .hint_text("按标题筛选")
                    .desired_width(160.0),
            );
        });
        ui.add_space(6.0);
        if let Some(error) = self.work_plan_ui.error.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(theme::warn(), error);
                if ui.small_button("知道了").clicked() {
                    self.work_plan_ui.error = None;
                }
            });
        }
        let query = self.work_plan_ui.library_query.trim().to_lowercase();
        let filtered: Vec<_> = rows
            .into_iter()
            .filter(|row| query.is_empty() || row.title.to_lowercase().contains(&query))
            .collect();
        let mut delete_id: Option<i64> = None;
        let mut archive_id: Option<i64> = None;
        egui::ScrollArea::vertical()
            .id_salt(("work_plan_library", kind.as_str()))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if filtered.is_empty() {
                    ui.weak("这里还没有计划。点上方「新建」或「导入 Excel…」开始。");
                }
                for row in &filtered {
                    let ms_id = row.manuscript_id;
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(&row.title).strong());
                            if row.status == crate::models::ManuscriptStatus::Archived {
                                ui.colored_label(theme::text_muted(), "已归档");
                            } else {
                                ui.weak("草稿");
                            }
                            if kind == DocKind::Roadmap {
                                ui.weak(format!("{} 项任务 · {} 个节点", row.tasks, row.nodes));
                            } else {
                                ui.weak(format!("{} 项任务 · {} 个有填报周", row.tasks, row.nodes));
                            }
                            ui.weak(
                                row.updated_at
                                    .get(..16)
                                    .unwrap_or(&row.updated_at)
                                    .replace('T', " "),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if self.work_plan_ui.library_confirm_delete == Some(ms_id) {
                                        ui.colored_label(
                                            theme::warn(),
                                            "确定删除？版本与同步记录一起删除",
                                        );
                                        if ui.button("确认删除").clicked() {
                                            delete_id = Some(ms_id);
                                        }
                                        if ui.button("不删了").clicked() {
                                            self.work_plan_ui.library_confirm_delete = None;
                                        }
                                    } else if row.status
                                        != crate::models::ManuscriptStatus::Archived
                                    {
                                        if ui.small_button("删除").clicked() {
                                            self.work_plan_ui.library_confirm_delete = Some(ms_id);
                                        }
                                        if self.work_plan_ui.library_confirm_archive == Some(ms_id)
                                        {
                                            ui.colored_label(theme::warn(), "归档后不可再编辑");
                                            if ui.button("确认归档").clicked() {
                                                archive_id = Some(ms_id);
                                            }
                                            if ui.button("取消").clicked() {
                                                self.work_plan_ui.library_confirm_archive = None;
                                            }
                                        } else if ui.small_button("归档").clicked() {
                                            self.work_plan_ui.library_confirm_archive = Some(ms_id);
                                        }
                                    }
                                    if theme::primary_icon_button(ui, theme::Icon::FileText, "打开")
                                        .clicked()
                                    {
                                        open_id = Some(ms_id);
                                    }
                                },
                            );
                        });
                    });
                    ui.add_space(4.0);
                }
            });
        if let Some(ms_id) = archive_id {
            self.work_plan_ui.library_confirm_archive = None;
            if let Some(store) = self.work_plan_store.as_mut() {
                match store.archive(ms_id) {
                    Ok(()) => {
                        if let Some(store) = self.work_plan_store.as_ref() {
                            self.work_plan_ui.reload_tabs(store, Some(&[ms_id]));
                        }
                        self.work_plan_ui.ok("已归档工作计划");
                    }
                    Err(error) => self.work_plan_ui.fail(format!("归档失败：{error:#}")),
                }
            }
        }
        if let Some(ms_id) = delete_id {
            self.work_plan_ui.library_confirm_delete = None;
            let target = self
                .work_plan_store
                .as_ref()
                .and_then(|store| store.list(kind).ok())
                .and_then(|rows| rows.into_iter().find(|row| row.manuscript_id == ms_id));
            if let Some(row) = target
                && let Some(store) = self.work_plan_store.as_mut()
            {
                match store.delete(kind, &row.id) {
                    Ok(()) => {
                        self.close_plan_tab(ms_id);
                        self.work_plan_ui.ok("已删除工作计划");
                    }
                    Err(error) => self.work_plan_ui.fail(format!("删除失败：{error:#}")),
                }
            }
        }
        if let Some(ms_id) = open_id.or(created) {
            self.open_plan_tab(ms_id);
        }
        self.import_preview_window(ui);
        self.drain_plan_status();
        if std::mem::take(&mut self.work_plan_ui.request_import) {
            let ctx = ui.ctx().clone();
            self.request_file(
                FileDialogSpec::pick_file().filter("Excel 工作簿", &["xlsx"]),
                move |app, path| {
                    if let Some(path) = path {
                        app.start_work_plan_import(ctx, path);
                    }
                },
            );
        }
    }

    fn import_preview_window(&mut self, ui: &mut egui::Ui) {
        let Some(preview) = self.work_plan_ui.import_preview.as_ref() else {
            return;
        };
        let summary = preview.summary();
        let warnings = preview.warnings.clone();
        let mut confirm = false;
        let mut cancel = false;
        let ctx = ui.ctx().clone();
        let (_, dismissed) = crate::work_plan_ui::floating_modal(
            &ctx,
            egui::Id::unique("work_plan_import_preview"),
            "导入预览",
            520.0,
            |ui| {
                ui.label(egui::RichText::new(&summary).strong());
                ui.add_space(4.0);
                if warnings.is_empty() {
                    ui.weak("解析没有遇到问题。");
                } else {
                    ui.label(format!(
                        "逐行提示（{} 条，能导入的条目仍会导入）：",
                        warnings.len()
                    ));
                    egui::ScrollArea::vertical()
                        .id_salt("work_plan_import_warnings")
                        .max_height(180.0)
                        .show(ui, |ui| {
                            for line in &warnings {
                                ui.label(format!("· {line}"));
                            }
                        });
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.work_plan_ui.import_busy,
                            egui::Button::new("确认导入"),
                        )
                        .clicked()
                    {
                        confirm = true;
                    }
                    if ui.button("取消").clicked() {
                        cancel = true;
                    }
                });
            },
        );
        if cancel || dismissed {
            self.work_plan_ui.import_preview = None;
            return;
        }
        if confirm {
            let Some(preview) = self.work_plan_ui.import_preview.take() else {
                return;
            };
            let path = match crate::storage::manuscript_db_path() {
                Ok(path) => path,
                Err(error) => {
                    self.work_plan_ui
                        .fail(format!("找不到稿件库路径：{error:#}"));
                    return;
                }
            };
            let kind = match &preview.doc {
                ImportedDoc::Roadmap(_) => DocKind::Roadmap,
                ImportedDoc::Weekly(_) => DocKind::Weekly,
            };
            self.work_plan_ui.import_busy = true;
            self.spawn_guarded_task_with_abort(
                &ctx,
                move || -> Result<i64, String> {
                    let mut store = crate::work_plan::Store::open_background(&path)
                        .map_err(|error| format!("打开工作计划数据库失败：{error:#}"))?;
                    let result = match preview.doc {
                        ImportedDoc::Roadmap(doc) => {
                            store.import_roadmap(*doc).map(|doc| doc.manuscript_id)
                        }
                        ImportedDoc::Weekly(doc) => {
                            store.import_weekly(*doc).map(|doc| doc.manuscript_id)
                        }
                    };
                    result.map_err(|error| format!("导入失败：{error:#}"))
                },
                move |app, result| {
                    app.work_plan_ui.import_busy = false;
                    match result {
                        Ok(ms_id) => {
                            app.work_plan_ui
                                .ok(format!("已导入{}（第 1 版）", kind.label()));
                            app.open_plan_tab(ms_id);
                        }
                        Err(error) => app.work_plan_ui.fail(error),
                    }
                },
                |app, _| {
                    app.work_plan_ui.import_busy = false;
                    app.work_plan_ui
                        .fail("工作区已切换或锁定，已放弃这次导入。");
                },
                |app| {
                    app.work_plan_ui.import_busy = false;
                    app.work_plan_ui.fail("导入任务异常中断，请重试。");
                },
            );
        }
    }

    /// 关闭某份计划的标签页（删除计划时用；没打开则只清理页面状态）。
    fn close_plan_tab(&mut self, manuscript_id: i64) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| *tab == TabRef::Plan(manuscript_id))
        {
            self.close_tab(index);
        } else {
            self.work_plan_ui.forget_tab(manuscript_id);
        }
    }

    /// gwx 导入 / 合并后把计划壳还原成结构化数据，并重载打开着的计划标签页。
    /// 只在同步完成时调用，不在每帧 UI 里反复同步。
    pub(crate) fn refresh_work_plan_after_sync(&mut self, changed: Option<&[i64]>) -> Vec<String> {
        let Some(store) = self.work_plan_store.as_mut() else {
            return Vec::new();
        };
        let warnings = match store.refresh_from_shells() {
            Ok(()) => store.take_sync_warnings(),
            Err(error) => vec![format!("同步工作计划失败：{error:#}")],
        };
        let store_ref = &*store;
        self.work_plan_ui.reload_tabs(store_ref, changed);
        warnings
    }

    pub(crate) fn open_plan_tab(&mut self, manuscript_id: i64) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| *tab == TabRef::Plan(manuscript_id))
        {
            self.activate_tab(index);
            return;
        }
        self.tabs.push(TabRef::Plan(manuscript_id));
        self.active_tab = self.tabs.len() - 1;
        self.remember_session();
    }

    /// 计划标签页内容。
    pub(crate) fn plan_tab_ui(&mut self, ui: &mut egui::Ui, manuscript_id: i64) {
        crate::work_plan_ui::show_plan_tab(
            ui,
            manuscript_id,
            self.work_plan_store.as_mut(),
            &mut self.work_plan_ui,
        );
        self.drain_plan_status();
        if let Some(action) = self.work_plan_ui.action.take() {
            self.apply_work_plan_action(action, ui.ctx());
        }
    }

    fn apply_work_plan_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::ExportRoadmap { doc, filter } => {
                let request = ExportRequest {
                    native_ext: "xlsx",
                    expected_single: true,
                    seal_offer: SealOffer::Choose {
                        default: SealMode::NativeFile,
                        allow_native: true,
                        allow_archive7z: true,
                    },
                    destination_offer: DestinationOffer::Local,
                    ..ExportRequest::new(
                        "导出路线图报表 Excel",
                        "导出路线图报表 Excel（样表版式；含筛选后的类别、任务与节点）",
                        Sensitivity::AuxiliarySensitive,
                        "路线图报表",
                    )
                }
                .with_memory_job(move |_, _| {
                    let bytes = crate::work_plan::xlsx::export_roadmap_xlsx(&doc, &filter)?;
                    Ok(vec![("路线图报表.xlsx".to_string(), bytes)])
                });
                self.open_export_session(ctx, request);
            }
            Action::ExportWeekly { doc, options } => {
                let request = ExportRequest {
                    native_ext: "xlsx",
                    expected_single: true,
                    seal_offer: SealOffer::Choose {
                        default: SealMode::NativeFile,
                        allow_native: true,
                        allow_archive7z: true,
                    },
                    destination_offer: DestinationOffer::Local,
                    ..ExportRequest::new(
                        "导出周工作报表 Excel",
                        "导出周工作报表 Excel（按勾选的周生成月份表头、计划/执行两行与状态配色）",
                        Sensitivity::AuxiliarySensitive,
                        "周工作报表",
                    )
                }
                .with_memory_job(move |_, _| {
                    let bytes = crate::work_plan::xlsx::export_weekly_xlsx(&doc, &options)?;
                    Ok(vec![("周工作报表.xlsx".to_string(), bytes)])
                });
                self.open_export_session(ctx, request);
            }
            Action::ExportSingleWeek { doc, week, filter } => {
                let request = ExportRequest {
                    native_ext: "xlsx",
                    expected_single: true,
                    seal_offer: SealOffer::Choose {
                        default: SealMode::NativeFile,
                        allow_native: true,
                        allow_archive7z: true,
                    },
                    destination_offer: DestinationOffer::Local,
                    ..ExportRequest::new(
                        "导出单周工作计划 Excel",
                        "导出单周工作计划六列表（编号、任务名称、任务要求、负责人、本周情况、下周计划）",
                        Sensitivity::AuxiliarySensitive,
                        "周工作计划",
                    )
                }
                .with_memory_job(move |_, _| {
                    let bytes =
                        crate::work_plan::xlsx::export_single_week_xlsx(&doc, &week, &filter)?;
                    Ok(vec![("周工作计划.xlsx".to_string(), bytes)])
                });
                self.open_export_session(ctx, request);
            }
        }
    }

    /// 后台读取并解析 Excel，结果显示成导入预览，等用户确认才写库。
    pub(crate) fn start_work_plan_import(&mut self, ctx: egui::Context, path: std::path::PathBuf) {
        if self.work_plan_ui.import_busy {
            self.work_plan_ui.fail("上一次导入还在读取，请稍候。");
            return;
        }
        self.work_plan_ui.import_busy = true;
        self.work_plan_ui.error = None;
        self.work_plan_ui.import_preview = None;
        self.spawn_guarded_task_with_abort(
            &ctx,
            move || -> Result<crate::work_plan::ImportPreview, String> {
                crate::file_limits::check_file_size(
                    &path,
                    crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES,
                    "工作簿",
                )
                .map_err(|error| format!("{error}"))?;
                let bytes =
                    std::fs::read(&path).map_err(|error| format!("读取文件失败：{error}"))?;
                crate::work_plan::xlsx::parse_import(&bytes).map_err(|error| format!("{error:#}"))
            },
            |app, result| {
                app.work_plan_ui.import_busy = false;
                match result {
                    Ok(preview) => {
                        let summary = preview.summary();
                        app.work_plan_ui.import_preview = Some(preview);
                        app.work_plan_ui.notice = Some(format!("解析完成：{summary}"));
                        app.work_plan_ui.error = None;
                    }
                    Err(error) => {
                        app.work_plan_ui.fail(format!("导入失败：{error}"));
                    }
                }
            },
            |app, _| {
                app.work_plan_ui.import_busy = false;
                app.work_plan_ui
                    .fail("工作区已切换或锁定，已放弃这份导入结果。");
            },
            |app| {
                app.work_plan_ui.import_busy = false;
                app.work_plan_ui.fail("后台解析异常中断，请重试。");
            },
        );
    }
}
