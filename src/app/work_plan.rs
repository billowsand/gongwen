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
        // 错误保留给持久横幅，直到用户点「知道了」或下一次成功操作；不能同帧取走导致只闪一帧。
        if let Some(notice) = self.work_plan_ui.notice.take() {
            self.status = notice;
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
                if crate::work_plan_ui::selected_label(
                    ui,
                    self.manuscript_section == section,
                    label,
                )
                .clicked()
                {
                    self.manuscript_section = section;
                }
            }
        });
    }

    /// 稿件管理里的路线图 / 周工作计划列表。
    pub(crate) fn work_plan_library_ui(&mut self, ui: &mut egui::Ui, kind: DocKind) {
        if self.work_plan_store.is_none() {
            ui.colored_label(theme::warn(), "工作计划数据库不可用。");
            return;
        }
        let rows: Vec<crate::work_plan::DocSummary> = match self
            .work_plan_store
            .as_ref()
            .expect("已检查可用")
            .list(kind)
        {
            Ok(rows) => rows,
            Err(error) => {
                ui.colored_label(theme::warn(), format!("读取列表失败：{error:#}"));
                return;
            }
        };
        let existing_titles: Vec<String> = rows.iter().map(|row| row.title.clone()).collect();

        // 切换分类或修改搜索词后清掉行内确认状态，避免确认提示被隐藏到别处后又突然出现。
        let confirm_scope = format!("{}|{}", kind.as_str(), self.work_plan_ui.library_query);
        if self.work_plan_ui.library_confirm_scope != confirm_scope {
            self.work_plan_ui.library_confirm_scope = confirm_scope;
            self.work_plan_ui.library_confirm_delete = None;
            self.work_plan_ui.library_confirm_archive = None;
        }

        let mut want_new = false;
        let mut created_ms: Option<i64> = None;
        let mut want_export_package = false;
        let mut want_import_package = false;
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
                want_new = true;
            }
            let export_ids = filtered_plan_ids(
                rows.iter()
                    .map(|row| (row.manuscript_id, row.title.as_str())),
                &self.work_plan_ui.library_query,
            );
            let export_hover = if self.work_plan_ui.library_query.trim().is_empty() {
                format!(
                    "导出当前分类下 {} 份{}（含归档与版本链）为 .gwx",
                    export_ids.len(),
                    kind.label()
                )
            } else {
                format!(
                    "按当前搜索筛选导出 {} 份{}（含归档与版本链）为 .gwx",
                    export_ids.len(),
                    kind.label()
                )
            };
            if ui
                .add_enabled(
                    !export_ids.is_empty(),
                    theme::secondary_icon_button(theme::Icon::Package, "导出稿件包（.gwx）"),
                )
                .on_hover_text(export_hover)
                .clicked()
            {
                want_export_package = true;
            }
            if ui
                .add_enabled(
                    !self.work_plan_ui.import_busy,
                    theme::secondary_icon_button(theme::Icon::PackageOpen, "导入稿件包（.gwx）"),
                )
                .on_hover_text("从 .gwx 稿件包导入工作计划或公文，先预览后确认")
                .clicked()
            {
                want_import_package = true;
            }
            if ui
                .add_enabled(
                    !self.work_plan_ui.import_busy,
                    theme::secondary_icon_button(
                        theme::Icon::Import,
                        if self.work_plan_ui.import_busy {
                            "正在导入…"
                        } else {
                            "导入 Excel…"
                        },
                    ),
                )
                .on_hover_text(if self.work_plan_ui.import_busy {
                    "已有导入任务正在后台执行，请稍候"
                } else {
                    "从路线图 / 周工作报表 Excel 导入（含本程序导出的单周表），先预览后确认"
                })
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

        if want_new {
            let base = if kind == DocKind::Roadmap {
                "新建路线图"
            } else {
                "新建周工作台账"
            };
            let title = unique_plan_title(&existing_titles, base);
            let result = if let Some(store) = self.work_plan_store.as_mut() {
                match kind {
                    DocKind::Roadmap => store.create_roadmap(&title).map(|doc| doc.manuscript_id),
                    DocKind::Weekly => store.create_weekly(&title).map(|doc| doc.manuscript_id),
                }
            } else {
                Err(anyhow::anyhow!("工作计划数据库不可用"))
            };
            match result {
                Ok(id) => {
                    created_ms = Some(id);
                    self.work_plan_ui.ok(format!("已新建「{title}」"));
                }
                Err(error) => self.work_plan_ui.fail(format!("新建失败：{error:#}")),
            }
        }

        if want_import_package {
            self.start_import_manuscript();
        }

        if want_export_package {
            let export_ids = filtered_plan_ids(
                rows.iter()
                    .map(|row| (row.manuscript_id, row.title.as_str())),
                &self.work_plan_ui.library_query,
            );
            self.export_plan_ids_package(export_ids, kind.label());
        }

        if persistent_plan_error_banner(ui, self.work_plan_ui.error.clone()) {
            self.work_plan_ui.error = None;
        }
        ui.add_space(6.0);

        let query = self.work_plan_ui.library_query.trim().to_lowercase();
        let filtered: Vec<&crate::work_plan::DocSummary> = rows
            .iter()
            .filter(|row| plan_title_matches_query(&row.title, &query))
            .collect();

        let mut delete_id: Option<i64> = None;
        let mut archive_id: Option<i64> = None;
        let mut open_id: Option<i64> = None;
        let mut clear_search = false;
        egui::ScrollArea::vertical()
            .id_salt(("work_plan_library", kind.as_str()))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if filtered.is_empty() {
                    egui::Frame::new()
                        .fill(theme::surface())
                        .stroke(egui::Stroke::new(1.0, theme::border()))
                        .inner_margin(egui::Margin::same(14))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(if query.is_empty() {
                                    format!(
                                        "这里还没有{}。点上方「新建」或「导入 Excel…」开始。",
                                        kind.label()
                                    )
                                } else {
                                    format!("没有标题匹配当前搜索词的{}。", kind.label())
                                })
                                .color(theme::text()),
                            );
                            if !query.is_empty() && ui.button("清除搜索").clicked() {
                                clear_search = true;
                            }
                        });
                }
                for row in &filtered {
                    let ms_id = row.manuscript_id;
                    egui::Frame::new()
                        .fill(theme::surface())
                        .stroke(egui::Stroke::new(1.0, theme::border()))
                        .corner_radius(theme::chrome_radius(6))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&row.title)
                                            .strong()
                                            .color(theme::text()),
                                    )
                                    .truncate(),
                                );
                                if row.status == crate::models::ManuscriptStatus::Archived {
                                    crate::work_plan_ui::status_badge(
                                        ui,
                                        "已归档",
                                        theme::text_soft(),
                                        theme::surface_sunk(),
                                        true,
                                        Some(theme::Icon::Archive),
                                    );
                                } else {
                                    crate::work_plan_ui::status_badge(
                                        ui,
                                        "草稿",
                                        theme::text_soft(),
                                        theme::accent_soft(),
                                        false,
                                        None,
                                    );
                                }
                                ui.label(
                                    egui::RichText::new(if kind == DocKind::Roadmap {
                                        format!("{} 项任务 · {} 个节点", row.tasks, row.nodes)
                                    } else {
                                        format!("{} 项任务 · {} 个有填报周", row.tasks, row.nodes)
                                    })
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                                );
                                ui.label(
                                    egui::RichText::new(
                                        row.updated_at
                                            .get(..16)
                                            .unwrap_or(&row.updated_at)
                                            .replace('T', " "),
                                    )
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                                );
                            });
                            ui.add_space(4.0);
                            if self.work_plan_ui.library_confirm_delete == Some(ms_id) {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new(
                                            "永久删除？版本与同步记录一起删除，不能通过「版本」回退。",
                                        )
                                        .color(theme::text()),
                                    );
                                    if ui
                                        .add(theme::warning_icon_button(
                                            theme::Icon::Trash,
                                            "确认删除",
                                        ))
                                        .clicked()
                                    {
                                        delete_id = Some(ms_id);
                                    }
                                    if ui.button("不删了").clicked() {
                                        self.work_plan_ui.library_confirm_delete = None;
                                    }
                                });
                            } else if self.work_plan_ui.library_confirm_archive == Some(ms_id) {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new("归档后不可再编辑、回退或删除。")
                                            .color(theme::text()),
                                    );
                                    if ui.button("确认归档").clicked() {
                                        archive_id = Some(ms_id);
                                    }
                                    if ui.button("取消").clicked() {
                                        self.work_plan_ui.library_confirm_archive = None;
                                    }
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(theme::secondary_icon_button(
                                            theme::Icon::FileText,
                                            "打开",
                                        ))
                                        .clicked()
                                    {
                                        open_id = Some(ms_id);
                                    }
                                    if row.status != crate::models::ManuscriptStatus::Archived {
                                        if ui.button("归档").clicked() {
                                            self.work_plan_ui.library_confirm_archive =
                                                Some(ms_id);
                                            self.work_plan_ui.library_confirm_delete = None;
                                        }
                                        if ui.button("删除…").clicked() {
                                            self.work_plan_ui.library_confirm_delete = Some(ms_id);
                                            self.work_plan_ui.library_confirm_archive = None;
                                        }
                                    }
                                });
                            }
                        });
                    ui.add_space(4.0);
                }
            });

        if clear_search {
            self.work_plan_ui.library_query.clear();
            self.work_plan_ui.library_confirm_delete = None;
            self.work_plan_ui.library_confirm_archive = None;
        }
        if let Some(ms_id) = archive_id {
            self.work_plan_ui.library_confirm_archive = None;
            self.work_plan_ui.library_confirm_delete = None;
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
            self.work_plan_ui.library_confirm_archive = None;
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
                        self.work_plan_ui.ok("已永久删除工作计划");
                    }
                    Err(error) => self.work_plan_ui.fail(format!("删除失败：{error:#}")),
                }
            }
        }
        if let Some(ms_id) = open_id.or(created_ms) {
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
        let kind = match &preview.doc {
            ImportedDoc::Roadmap(_) => DocKind::Roadmap,
            ImportedDoc::Weekly(_) => DocKind::Weekly,
        };
        let summary = preview.summary();
        let warnings = preview.warnings.clone();
        let notes = preview.notes.clone();
        let original_doc_title = match &preview.doc {
            ImportedDoc::Roadmap(doc) => doc.title.trim().to_string(),
            ImportedDoc::Weekly(doc) => doc.title.trim().to_string(),
        };

        let mut candidates: Vec<(i64, String, bool)> = self
            .work_plan_store
            .as_ref()
            .and_then(|store| store.list(kind).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row.status != crate::models::ManuscriptStatus::Archived)
            .map(|row| {
                let same = row.title.trim() == original_doc_title;
                (row.manuscript_id, row.title, same)
            })
            .collect();
        candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        let same_title_count = candidates.iter().filter(|(_, _, same)| *same).count();

        if let Some(target) = self.work_plan_ui.import_target
            && !candidates.iter().any(|(id, _, _)| *id == target)
        {
            self.work_plan_ui.import_target = None;
        }

        let mut options: Vec<(Option<i64>, String)> =
            vec![(None, "新建独立计划（保留库中现有计划）".to_string())];
        for (id, title, same) in &candidates {
            let full = format!(
                "更新到「{}」{}（追加新版本，可回退）",
                ellipsize_chars(title, 26),
                if *same { "· 同名" } else { "" }
            );
            options.push((Some(*id), full));
        }

        let mut title_draft = self.work_plan_ui.import_title.clone();
        if title_draft.trim().is_empty() {
            title_draft = original_doc_title.clone();
        }
        let mut target_draft = self.work_plan_ui.import_target;
        let busy = self.work_plan_ui.import_busy;
        let modal_error = self.work_plan_ui.import_modal_error.clone();
        let ctx = ui.ctx().clone();
        let body_h = crate::work_plan_ui::modal_body_height(&ctx, 360.0);
        let mut confirm = false;
        let mut cancel = false;

        let (_, dismissed) = crate::work_plan_ui::floating_modal(
            &ctx,
            egui::Id::unique("work_plan_import_preview"),
            if busy {
                "正在导入工作计划…"
            } else {
                "导入预览"
            },
            560.0,
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("work_plan_import_preview_body")
                    .max_height(body_h)
                    .min_scrolled_height(body_h)
                    .auto_shrink([false, false])
                    .scroll([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&summary)
                                    .strong()
                                    .color(theme::text()),
                            )
                            .wrap(),
                        );
                        ui.add_space(6.0);
                        ui.label("导入后的计划标题：");
                        // 自绘清晰内凹输入框外框（surface_sunk 底 + border_strong 描边），避免暗色主题下
                        // 默认 TextEdit 底色与弹窗 surface 同色而看不出是可编辑输入框。
                        let box_w = ui.available_width();
                        let (box_rect, _) = ui.allocate_exact_size(
                            egui::vec2(box_w, 32.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().rect(
                            box_rect,
                            theme::chrome_radius(6),
                            theme::surface_sunk(),
                            egui::Stroke::new(1.0, theme::border_strong()),
                            egui::StrokeKind::Inside,
                        );
                        let inner_rect = box_rect.shrink2(egui::vec2(4.0, 1.0));
                        let mut inner_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(inner_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        inner_ui.set_clip_rect(inner_rect);
                        inner_ui.add_enabled(
                            !busy,
                            egui::TextEdit::singleline(&mut title_draft)
                                .frame(egui::Frame::NONE)
                                .margin(egui::Margin::symmetric(6, 2))
                                .desired_width(inner_rect.width() - 12.0),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new("导入方式（写入位置）：").color(theme::text()),
                        );
                        let selected_label_text = options
                            .iter()
                            .find(|(value, _)| *value == target_draft)
                            .map(|(_, label)| label.as_str())
                            .unwrap_or(options[0].1.as_str());
                        egui::ComboBox::from_id_salt("work_plan_import_target")
                            .selected_text(selected_label_text)
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                for (value, label) in &options {
                                    if crate::work_plan_ui::selected_label(
                                        ui,
                                        target_draft == *value,
                                        label,
                                    )
                                    .clicked()
                                    {
                                        target_draft = *value;
                                        ui.close();
                                    }
                                }
                            });
                        ui.add_space(4.0);
                        let note = if target_draft.is_some() {
                            "将用这份表格的内容更新所选现有计划：保留稿件 ID 与历史版本，自动追加一个新版本，可在「版本」中回退。"
                                .to_string()
                        } else if same_title_count > 0 {
                            format!(
                                "库中已有 {same_title_count} 份同名计划。默认新建独立副本、不覆盖现有数据；如需替换原稿并保留回退版本，请在上方选择「更新到现有计划」。"
                            )
                        } else {
                            "将作为一份全新的工作计划写入当前分类并生成第 1 版。".to_string()
                        };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(note)
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                            )
                            .wrap(),
                        );

                        ui.add_space(8.0);
                        crate::theme::hairline(ui);
                        for note in &notes {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(note)
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text()),
                                )
                                .wrap(),
                            )
                            .on_hover_text(note.clone());
                            ui.add_space(3.0);
                        }
                        if !notes.is_empty() {
                            ui.add_space(4.0);
                        }
                        if warnings.is_empty() {
                            ui.label(
                                egui::RichText::new("解析没有遇到问题。").color(theme::text_soft()),
                            );
                        } else {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "逐行提示 {} 条（可导入部分仍会保留）：",
                                        warnings.len()
                                    ))
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text()),
                                );
                                if ui.small_button("复制全部提示").clicked() {
                                    ui.ctx().copy_text(warnings.join("\n"));
                                }
                            });
                            // 固定行距 24px 共 4 行整行高度的列表：每条单行省略（悬停看全文，
                            // 「复制全部提示」复制全文），底部绝不出现被横向切掉半行的半截文字。
                            egui::ScrollArea::vertical()
                                .id_salt("work_plan_import_warning_list")
                                .max_height(4.0 * 24.0)
                                .auto_shrink([false, true])
                                .scroll([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for line in &warnings {
                                        let row_w = ui.available_width().max(80.0);
                                        ui.add_sized(
                                            egui::vec2(row_w, 24.0),
                                            egui::Label::new(
                                                egui::RichText::new(format!("· {line}"))
                                                    .size(theme::font_sizes::SMALL)
                                                    .color(theme::text()),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(line.clone());
                                    }
                                });
                        }
                    });

                // 固定高度错误槽：报错前后弹窗总高完全不变。
                let (err_rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 32.0),
                    egui::Sense::hover(),
                );
                if let Some(error) = modal_error
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                {
                    ui.painter().rect_filled(
                        err_rect,
                        theme::chrome_radius(5),
                        theme::danger_soft(),
                    );
                    theme::Icon::TriangleAlert
                        .image_sized(14.0)
                        .tint(theme::danger())
                        .paint_at(
                            ui,
                            egui::Rect::from_center_size(
                                egui::pos2(err_rect.left() + 12.0, err_rect.center().y),
                                egui::vec2(14.0, 14.0),
                            ),
                        );
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(egui::Rect::from_min_max(
                                egui::pos2(err_rect.left() + 23.0, err_rect.top() + 1.0),
                                egui::pos2(err_rect.right() - 6.0, err_rect.bottom() - 1.0),
                            ))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    child.set_clip_rect(child.max_rect().intersect(ui.clip_rect()));
                    child.add(
                        egui::Label::new(
                            egui::RichText::new(error)
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text()),
                        )
                        .wrap(),
                    );
                }

                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::primary_icon_button_enabled(
                            ui,
                            !busy && !title_draft.trim().is_empty(),
                            theme::Icon::Import,
                            if busy {
                                "正在导入…"
                            } else {
                                "确认导入"
                            },
                        )
                        .clicked()
                        {
                            confirm = true;
                        }
                        if ui.add_enabled(!busy, egui::Button::new("取消")).clicked() {
                            cancel = true;
                        }
                    });
                });
            },
        );

        self.work_plan_ui.import_title = title_draft.clone();
        self.work_plan_ui.import_target = target_draft;

        if (cancel || dismissed) && !busy {
            self.work_plan_ui.import_preview = None;
            self.work_plan_ui.import_target = None;
            self.work_plan_ui.import_modal_error = None;
            self.work_plan_ui.error = None;
            return;
        }
        if confirm && !busy {
            if title_draft.trim().is_empty() {
                self.work_plan_ui.import_modal_error = Some("计划标题不能为空。".into());
                return;
            }
            let Some(preview_snapshot) = self.work_plan_ui.import_preview.clone() else {
                return;
            };
            let path = match crate::storage::manuscript_db_path() {
                Ok(path) => path,
                Err(error) => {
                    let message = format!("找不到稿件库路径：{error:#}");
                    self.work_plan_ui.import_modal_error = Some(message.clone());
                    self.work_plan_ui.fail(message);
                    return;
                }
            };
            let clean_title = title_draft.trim().to_string();
            let notice_title = ellipsize_chars(&clean_title, 28);
            self.work_plan_ui.import_busy = true;
            self.work_plan_ui.import_modal_error = None;
            self.work_plan_ui.error = None;
            self.spawn_guarded_task_with_abort(
                &ctx,
                move || -> Result<i64, String> {
                    let mut store = crate::work_plan::Store::open_background(&path)
                        .map_err(|error| format!("打开工作计划数据库失败：{error:#}"))?;
                    match preview_snapshot.doc {
                        ImportedDoc::Roadmap(mut doc) => {
                            doc.title = clean_title;
                            match target_draft {
                                Some(target_ms_id) => store
                                    .update_roadmap_from_import(target_ms_id, *doc)
                                    .map(|doc| doc.manuscript_id)
                                    .map_err(|error| format!("导入更新失败：{error:#}")),
                                None => store
                                    .import_roadmap(*doc)
                                    .map(|doc| doc.manuscript_id)
                                    .map_err(|error| format!("导入失败：{error:#}")),
                            }
                        }
                        ImportedDoc::Weekly(mut doc) => {
                            doc.title = clean_title;
                            match target_draft {
                                Some(target_ms_id) => store
                                    .update_weekly_from_import(target_ms_id, *doc)
                                    .map(|doc| doc.manuscript_id)
                                    .map_err(|error| format!("导入更新失败：{error:#}")),
                                None => store
                                    .import_weekly(*doc)
                                    .map(|doc| doc.manuscript_id)
                                    .map_err(|error| format!("导入失败：{error:#}")),
                            }
                        }
                    }
                },
                move |app, result| {
                    app.work_plan_ui.import_busy = false;
                    match result {
                        Ok(ms_id) => {
                            app.work_plan_ui.import_preview = None;
                            app.work_plan_ui.import_target = None;
                            app.work_plan_ui.import_modal_error = None;
                            if let Some(store) = app.work_plan_store.as_ref() {
                                app.work_plan_ui.reload_tabs(store, Some(&[ms_id]));
                            }
                            let action = if target_draft.is_some() {
                                "已导入并更新现有"
                            } else {
                                "已新建导入"
                            };
                            app.work_plan_ui.ok(format!(
                                "{action}{}「{notice_title}」（可在「版本」中查看与回退）",
                                kind.label()
                            ));
                            app.open_plan_tab(ms_id);
                        }
                        Err(error) => {
                            // 普通写入失败保留预览与原选项，用户可直接重试或改选目标，无需重新选文件解析。
                            app.work_plan_ui.import_modal_error = Some(error.clone());
                            app.work_plan_ui.fail(error);
                        }
                    }
                },
                |app, _| {
                    // 工作区切换/锁定属于跨工作区安全中止，旧预览不能带到新工作区重试。
                    app.work_plan_ui.import_busy = false;
                    app.work_plan_ui.import_preview = None;
                    app.work_plan_ui.import_target = None;
                    app.work_plan_ui.import_modal_error = None;
                    app.work_plan_ui
                        .fail("工作区已切换或锁定，已放弃这次导入。");
                },
                |app| {
                    app.work_plan_ui.import_busy = false;
                    app.work_plan_ui.import_modal_error =
                        Some("导入任务异常中断，可检查目标后重试（写库有事务回滚保护）。".into());
                    app.work_plan_ui
                        .fail("导入任务异常中断；预览已保留，可直接重试。");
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
        if persistent_plan_error_banner(ui, self.work_plan_ui.error.clone()) {
            self.work_plan_ui.error = None;
        }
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
            Action::ExportRoadmap {
                doc,
                filter,
                date_granularity,
            } => {
                if let Some(error) = filter.validation_error() {
                    self.work_plan_ui.fail(format!("无法导出路线图：{error}"));
                    return;
                }
                let suffix = if !filter.category.trim().is_empty() {
                    format!("-{}", filter.category.trim())
                } else if !filter.due_from.trim().is_empty() || !filter.due_to.trim().is_empty() {
                    "-按时间段筛选".to_string()
                } else {
                    String::new()
                };
                let stem =
                    sanitize_filename_stem(&format!("{}{}", doc.title, suffix), "路线图报表");
                let file_name = format!("{stem}.xlsx");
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
                        stem,
                    )
                }
                .with_memory_job(move |_, _| {
                    let bytes = crate::work_plan::xlsx::export_roadmap_xlsx_with_granularity(
                        &doc,
                        &filter,
                        date_granularity,
                    )?;
                    Ok(vec![(file_name, bytes)])
                });
                self.open_export_session(ctx, request);
            }
            Action::ExportWeekly { doc, options } => {
                let period = crate::work_plan::week::period_label(&options.weeks);
                let suffix = if period.is_empty() {
                    String::new()
                } else {
                    format!("-{period}")
                };
                let stem =
                    sanitize_filename_stem(&format!("{}{}", doc.title, suffix), "周工作报表");
                let file_name = format!("{stem}.xlsx");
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
                        "导出周工作报表 Excel（按勾选的周生成月份表头、计划/执行两行与状态配色；遵循当前组别与状态筛选）",
                        Sensitivity::AuxiliarySensitive,
                        stem,
                    )
                }
                .with_memory_job(move |_, _| {
                    let bytes = crate::work_plan::xlsx::export_weekly_xlsx(&doc, &options)?;
                    Ok(vec![(file_name, bytes)])
                });
                self.open_export_session(ctx, request);
            }
            Action::ExportSingleWeek { doc, week, filter } => {
                let stem = sanitize_filename_stem(
                    &format!("{}-{week}", doc.title),
                    &format!("周工作计划-{week}"),
                );
                let file_name = format!("{stem}.xlsx");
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
                        "导出单周工作计划六列表（编号、任务名称、任务要求、负责人、本周情况、下周计划；遵循当前筛选，且可重新导入）",
                        Sensitivity::AuxiliarySensitive,
                        stem,
                    )
                }
                .with_memory_job(move |_, _| {
                    let bytes =
                        crate::work_plan::xlsx::export_single_week_xlsx(&doc, &week, &filter)?;
                    Ok(vec![(file_name, bytes)])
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
        self.work_plan_ui.import_target = None;
        self.work_plan_ui.import_modal_error = None;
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
                        let parsed_title = match &preview.doc {
                            ImportedDoc::Roadmap(doc) => doc.title.clone(),
                            ImportedDoc::Weekly(doc) => doc.title.clone(),
                        };
                        app.work_plan_ui.import_title = parsed_title;
                        app.work_plan_ui.import_target = None;
                        app.work_plan_ui.import_modal_error = None;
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
                app.work_plan_ui.import_preview = None;
                app.work_plan_ui.import_target = None;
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

fn plan_title_matches_query(title: &str, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || title.to_lowercase().contains(&query)
}

fn filtered_plan_ids<'a>(items: impl IntoIterator<Item = (i64, &'a str)>, query: &str) -> Vec<i64> {
    items
        .into_iter()
        .filter(|(_, title)| plan_title_matches_query(title, query))
        .map(|(id, _)| id)
        .collect()
}

fn unique_plan_title(existing: &[String], base: &str) -> String {
    let base = base.trim();
    let base = if base.is_empty() {
        "未命名工作计划"
    } else {
        base
    };
    let used: std::collections::HashSet<&str> = existing.iter().map(|title| title.trim()).collect();
    if !used.contains(base) {
        return base.to_string();
    }
    for index in 2u32.. {
        let candidate = format!("{base}（{index}）");
        if !used.contains(candidate.as_str()) {
            return candidate;
        }
    }
    unreachable!("u32 序号必然找到空位")
}

fn ellipsize_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn sanitize_filename_stem(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '-'
            } else {
                ch
            }
        })
        .collect();
    let mut compact = String::with_capacity(cleaned.len());
    let mut last_dash = false;
    for ch in cleaned.chars() {
        if ch == '-' {
            if !last_dash {
                compact.push(ch);
            }
            last_dash = true;
        } else {
            compact.push(ch);
            last_dash = false;
        }
    }
    let trimmed = compact
        .trim_matches(|ch: char| ch.is_whitespace() || ch == '.' || ch == '-')
        .chars()
        .take(64)
        .collect::<String>();
    let trimmed = trimmed.trim_end_matches(['.', ' ']).trim().to_string();
    let mut stem = if trimmed.is_empty() {
        fallback.trim().to_string()
    } else {
        trimmed
    };
    if stem.is_empty() {
        stem = "工作计划".to_string();
    }
    let upper = stem.to_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit()
            && upper.as_bytes()[3] != b'0');
    if reserved {
        stem.push_str("-计划");
    }
    stem
}

fn persistent_plan_error_banner(ui: &mut egui::Ui, error: Option<String>) -> bool {
    let Some(error) = error.filter(|text| !text.trim().is_empty()) else {
        return false;
    };
    let mut dismiss = false;
    egui::Frame::new()
        .fill(theme::danger_soft())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            egui::containers::Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let (icon_rect, _) =
                            ui.allocate_exact_size(egui::vec2(16.0, 20.0), egui::Sense::hover());
                        theme::Icon::TriangleAlert
                            .image_sized(14.0)
                            .tint(theme::danger())
                            .paint_at(
                                ui,
                                egui::Rect::from_center_size(
                                    icon_rect.center(),
                                    egui::vec2(14.0, 14.0),
                                ),
                            );
                        ui.add(
                            egui::Label::new(egui::RichText::new(error).color(theme::text()))
                                .wrap(),
                        );
                    });
                },
                |ui| {
                    if ui.small_button("知道了").clicked() {
                        dismiss = true;
                    }
                },
            );
        });
    dismiss
}

#[cfg(test)]
mod work_plan_app_tests {
    use super::*;

    #[test]
    fn library_export_ids_follow_the_same_query_filter_as_screen() {
        let items = [
            (1, "年度课程路线图"),
            (2, "年度后勤路线图"),
            (3, "2027 队伍建设"),
            (4, "路线图-课程补充"),
        ];
        assert_eq!(
            filtered_plan_ids(items, "课程"),
            vec![1, 4],
            "搜索结果只导出可见匹配项"
        );
        assert_eq!(filtered_plan_ids(items, ""), vec![1, 2, 3, 4]);
        assert_eq!(filtered_plan_ids(items, "不存在"), Vec::<i64>::new());
    }

    #[test]
    fn unique_titles_and_safe_file_stems_handle_collisions_and_windows_rules() {
        let existing = vec!["新建路线图".to_string(), "新建路线图（2）".to_string()];
        assert_eq!(
            unique_plan_title(&existing, "新建路线图"),
            "新建路线图（3）"
        );
        assert_eq!(unique_plan_title(&existing, "别的"), "别的");
        let stem = sanitize_filename_stem("中心/2027:路线  ?* <计划>  ", "路线图报表");
        assert!(
            !stem
                .chars()
                .any(|c| matches!(c, '/' | ':' | '?' | '*' | '<' | '>'))
        );
        assert_eq!(sanitize_filename_stem("CON", "x"), "CON-计划");
        assert_eq!(sanitize_filename_stem("///", "路线图报表"), "路线图报表");
        assert!(
            sanitize_filename_stem(&"长".repeat(200), "x")
                .chars()
                .count()
                <= 64
        );
    }

    #[test]
    fn persistent_error_banner_is_driven_by_state_until_explicit_dismiss() {
        let mut state = crate::work_plan_ui::State::default();
        state.fail("保存失败：数据库被占用");
        assert_eq!(state.error.as_deref(), Some("保存失败：数据库被占用"));
        state.fail("第二次错误");
        assert_eq!(state.error.as_deref(), Some("第二次错误"));
        state.ok("保存成功");
        assert!(state.error.is_none(), "成功操作才清除持久错误");
    }
}
