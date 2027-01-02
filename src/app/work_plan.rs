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
use crate::models::ManuscriptStatus;
use crate::theme;
use crate::work_plan::{DocKind, ImportDiffSummary, ImportWriteMode, ImportedDoc, PlanDoc};
use crate::work_plan_ui::{Action, LibraryStatusFilter};
use eframe::egui;

/// 稿件管理页顶部三分类。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ManuscriptSection {
    #[default]
    Manuscripts,
    Roadmap,
    Weekly,
}

impl ManuscriptSection {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Manuscripts => "manuscripts",
            Self::Roadmap => "roadmap",
            Self::Weekly => "weekly",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "manuscripts" => Some(Self::Manuscripts),
            "roadmap" => Some(Self::Roadmap),
            "weekly" => Some(Self::Weekly),
            _ => None,
        }
    }
}

type ImportDiffCacheEntry = ((i64, ImportWriteMode), Result<ImportDiffSummary, String>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LibraryCardAction {
    Open,
    Rename,
    ExportPackage,
    Archive,
    Unarchive,
    Delete,
}

fn import_write_mode_key() -> egui::Id {
    egui::Id::unique("work_plan_import_write_mode")
}

fn import_destructive_ack_key() -> egui::Id {
    egui::Id::unique("work_plan_import_destructive_ack")
}

fn import_diff_cache_key() -> egui::Id {
    egui::Id::unique("work_plan_import_diff_cache")
}

fn clear_import_diff_state(ctx: &egui::Context) {
    ctx.data_mut(|data| {
        data.insert_temp(import_destructive_ack_key(), false);
        data.insert_temp::<Option<ImportDiffCacheEntry>>(import_diff_cache_key(), None);
    });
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
                    && self.manuscript_section != section
                {
                    self.manuscript_section = section;
                    self.remember_session();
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

        let status_filter = self.work_plan_ui.library_status_filter;
        let confirm_scope = format!(
            "{}|{:?}|{}",
            kind.as_str(),
            status_filter,
            self.work_plan_ui.library_query
        );
        if self.work_plan_ui.library_confirm_scope != confirm_scope {
            self.work_plan_ui.library_confirm_scope = confirm_scope;
            self.work_plan_ui.library_confirm_delete = None;
            self.work_plan_ui.library_confirm_archive = None;
            self.work_plan_ui.library_rename = None;
        }

        let query = self.work_plan_ui.library_query.trim().to_lowercase();
        let status_filtered: Vec<&crate::work_plan::DocSummary> = rows
            .iter()
            .filter(|row| plan_status_filter_matches(row.status, status_filter))
            .collect();
        let export_ids = filtered_plan_ids(
            status_filtered
                .iter()
                .map(|row| (row.manuscript_id, row.title.as_str())),
            &query,
        );
        let filtered: Vec<&crate::work_plan::DocSummary> = status_filtered
            .iter()
            .copied()
            .filter(|row| plan_title_matches_query(&row.title, &query))
            .collect();
        if let Some(selected) = self.work_plan_ui.library_selected
            && !rows.iter().any(|row| row.manuscript_id == selected)
        {
            self.work_plan_ui.library_selected = None;
        }

        let mut want_new = false;
        let mut want_export_package = false;
        let mut want_import_package = false;
        let mut next_status_filter: Option<LibraryStatusFilter> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(
                egui::RichText::new(format!("{}（共 {} 份）", kind.label(), rows.len()))
                    .size(19.0)
                    .strong()
                    .color(theme::text()),
            );
            ui.add_space(6.0);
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
            let export_hover = if query.is_empty() && status_filter == LibraryStatusFilter::All {
                format!(
                    "导出当前分类下 {} 份{}（含历史版本）为 .gwx 计划备份包",
                    export_ids.len(),
                    kind.label()
                )
            } else {
                format!(
                    "按当前搜索与状态筛选导出 {} 份{}（含历史版本）为 .gwx 计划备份包",
                    export_ids.len(),
                    kind.label()
                )
            };
            if ui
                .add_enabled(
                    !export_ids.is_empty(),
                    theme::secondary_icon_button(theme::Icon::Package, "导出计划备份包（.gwx）"),
                )
                .on_hover_text(export_hover)
                .clicked()
            {
                want_export_package = true;
            }
            if ui
                .add_enabled(
                    !self.work_plan_ui.import_busy,
                    theme::secondary_icon_button(
                        theme::Icon::PackageOpen,
                        "导入计划备份包（.gwx）",
                    ),
                )
                .on_hover_text("导入 .gwx 备份包（可导入工作计划），先预览后确认")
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
                            "导入 Excel"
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
                self.work_plan_ui.request_import_target_ms = None;
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            theme::segmented(ui, |ui| {
                for (value, label) in [
                    (LibraryStatusFilter::All, "全部"),
                    (LibraryStatusFilter::Active, "进行中"),
                    (LibraryStatusFilter::Archived, "已归档"),
                ] {
                    if crate::work_plan_ui::selected_label(ui, status_filter == value, label)
                        .clicked()
                    {
                        next_status_filter = Some(value);
                    }
                }
            });
            ui.add_space(8.0);
            ui.label("搜索");
            ui.add(
                egui::TextEdit::singleline(&mut self.work_plan_ui.library_query)
                    .hint_text("按标题筛选")
                    .desired_width(180.0),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!(
                    "显示 {} 份 · 单击选中，双击打开，右键更多操作",
                    filtered.len()
                ))
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
            );
        });

        if want_new {
            self.create_plan_and_open(kind);
        }
        if let Some(value) = next_status_filter {
            self.work_plan_ui.library_status_filter = value;
            self.work_plan_ui.library_confirm_delete = None;
            self.work_plan_ui.library_confirm_archive = None;
        }
        if want_import_package {
            self.start_import_manuscript();
        }
        if want_export_package {
            self.export_plan_ids_package(export_ids, kind.label());
        }

        if persistent_plan_error_banner(ui, self.work_plan_ui.error.clone()) {
            self.work_plan_ui.error = None;
        }
        ui.add_space(6.0);

        let row_h = ui.spacing().interact_size.y.max(26.0);
        let pad_x = 12.0;
        let pad_y = 7.0;
        let card_h = pad_y * 2.0 + row_h * 2.0 + 4.0;
        let mut rename_draft = self.work_plan_ui.library_rename.clone();
        let mut rename_save: Option<(i64, String)> = None;
        let mut rename_cancel = false;
        let mut open_id: Option<i64> = None;
        let mut unarchive_id: Option<i64> = None;
        let mut export_one: Option<(i64, String)> = None;
        let mut card_actions: Vec<(i64, LibraryCardAction, String)> = Vec::new();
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
                                        "当前筛选下还没有{}。可切换上方「全部」或点「新建」、拖入 Excel 开始。",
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
                    let archived = row.status == ManuscriptStatus::Archived;
                    let selected = self.work_plan_ui.library_selected == Some(ms_id);
                    let (card_rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), card_h),
                        egui::Sense::hover(),
                    );
                    let card_bg = ui.interact(
                        card_rect,
                        egui::Id::unique(("work_plan_library_card", ms_id)),
                        egui::Sense::click(),
                    );
                    card_bg.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::Button,
                            true,
                            selected,
                            format!("计划卡片：{}", row.title),
                        )
                    });
                    if card_bg.clicked() || card_bg.secondary_clicked() {
                        self.work_plan_ui.library_selected = Some(ms_id);
                    }
                    if card_bg.double_clicked() {
                        open_id = Some(ms_id);
                    }

                    let fill = if selected {
                        theme::accent_soft()
                    } else if card_bg.hovered() {
                        theme::surface_hover()
                    } else {
                        theme::surface()
                    };
                    let stroke_color = if selected {
                        theme::accent()
                    } else {
                        theme::border()
                    };
                    ui.painter().rect(
                        card_rect,
                        theme::chrome_radius(6),
                        fill,
                        egui::Stroke::new(if selected { 1.5 } else { 1.0 }, stroke_color),
                        egui::StrokeKind::Inside,
                    );

                    let inner_rect = card_rect.shrink2(egui::vec2(pad_x, pad_y));
                    let inner_w = inner_rect.width();
                    let mut card_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(inner_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    card_ui.set_clip_rect(card_rect.intersect(ui.clip_rect()));
                    card_ui.spacing_mut().item_spacing.y = 4.0;

                    card_ui.allocate_ui_with_layout(
                        egui::vec2(inner_w, row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            if let Some((_, buf)) =
                                rename_draft.as_mut().filter(|(id, _)| *id == ms_id)
                            {
                                let edit = ui.add(
                                    egui::TextEdit::singleline(buf)
                                        .id(egui::Id::unique((
                                            "work_plan_rename_input",
                                            ms_id,
                                        )))
                                        .desired_width((inner_w * 0.55).max(140.0)),
                                );
                                let enter_save = edit.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                let save_click = ui.small_button("保存").clicked();
                                let cancel_click = ui.small_button("取消").clicked();
                                if save_click || enter_save {
                                    if let Some((_, buf)) =
                                        rename_draft.as_ref().filter(|(id, _)| *id == ms_id)
                                    {
                                        rename_save = Some((ms_id, buf.clone()));
                                    }
                                } else if cancel_click {
                                    rename_cancel = true;
                                }
                            } else {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&row.title)
                                            .strong()
                                            .color(theme::text()),
                                    )
                                    .truncate(),
                                );
                                if archived {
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
                                        "进行中",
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
                            }
                        },
                    );
                    card_ui.allocate_ui_with_layout(
                        egui::vec2(inner_w, row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            if ui
                                .add(theme::secondary_icon_button(
                                    theme::Icon::FileText,
                                    "打开",
                                ))
                                .clicked()
                            {
                                open_id = Some(ms_id);
                            }
                            if !archived {
                                if ui.small_button("重命名").clicked() {
                                    card_actions
                                        .push((ms_id, LibraryCardAction::Rename, row.title.clone()));
                                }
                                if ui.small_button("归档").clicked() {
                                    card_actions
                                        .push((ms_id, LibraryCardAction::Archive, String::new()));
                                }
                                if ui.small_button("删除…").clicked() {
                                    card_actions
                                        .push((ms_id, LibraryCardAction::Delete, String::new()));
                                }
                            } else if ui.small_button("取消归档").clicked() {
                                unarchive_id = Some(ms_id);
                            }
                        },
                    );

                    card_bg.container_context_menu(|ui| {
                        ui.set_min_width(210.0);
                        if ui
                            .add(theme::menu_item(theme::Icon::FileText, "打开"))
                            .clicked()
                        {
                            card_actions
                                .push((ms_id, LibraryCardAction::Open, String::new()));
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                !archived,
                                theme::menu_item(theme::Icon::Edit, "重命名…"),
                            )
                            .on_disabled_hover_text("已归档计划不可改名，请先取消归档")
                            .clicked()
                        {
                            card_actions
                                .push((ms_id, LibraryCardAction::Rename, row.title.clone()));
                            ui.close();
                        }
                        if ui
                            .add(theme::menu_item(
                                theme::Icon::Package,
                                "导出这一份计划包 (.gwx)…",
                            ))
                            .clicked()
                        {
                            card_actions.push((
                                ms_id,
                                LibraryCardAction::ExportPackage,
                                row.title.clone(),
                            ));
                            ui.close();
                        }
                        ui.separator();
                        if archived {
                            if ui
                                .add(theme::menu_item(
                                    theme::Icon::ArchiveRestore,
                                    "取消归档",
                                ))
                                .clicked()
                            {
                                card_actions
                                    .push((ms_id, LibraryCardAction::Unarchive, String::new()));
                                ui.close();
                            }
                        } else {
                            if ui
                                .add(theme::menu_item(theme::Icon::Archive, "归档"))
                                .clicked()
                            {
                                card_actions
                                    .push((ms_id, LibraryCardAction::Archive, String::new()));
                                ui.close();
                            }
                            if ui
                                .add(theme::menu_item(theme::Icon::Trash, "删除…"))
                                .clicked()
                            {
                                card_actions
                                    .push((ms_id, LibraryCardAction::Delete, String::new()));
                                ui.close();
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });

        let modal_or_popup = ui.ctx().memory(|m| m.top_modal_layer().is_some())
            || ui.ctx().any_popup_open()
            || self.work_plan_ui.library_confirm_archive.is_some()
            || self.work_plan_ui.library_confirm_delete.is_some()
            || self.work_plan_ui.import_preview.is_some();
        if !modal_or_popup {
            if rename_draft.is_some() {
                if ui
                    .ctx()
                    .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                {
                    rename_cancel = true;
                }
            } else if !ui.ctx().egui_wants_keyboard_input()
                && let Some(selected) = self
                    .work_plan_ui
                    .library_selected
                    .filter(|id| filtered.iter().any(|row| row.manuscript_id == *id))
                && ui
                    .ctx()
                    .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            {
                open_id = Some(selected);
            }
        }

        if clear_search {
            self.work_plan_ui.library_query.clear();
            self.work_plan_ui.library_confirm_delete = None;
            self.work_plan_ui.library_confirm_archive = None;
        }
        if rename_cancel {
            self.work_plan_ui.library_rename = None;
        } else if let Some((ms_id, text)) = rename_save {
            let text = rename_draft
                .as_ref()
                .filter(|(id, _)| *id == ms_id)
                .map(|(_, b)| b.as_str())
                .unwrap_or(text.as_str());
            match self.rename_plan(ms_id, text) {
                Ok(_) => {
                    self.work_plan_ui.library_rename = None;
                    self.work_plan_ui.ok("已重命名计划");
                }
                Err(error) => {
                    self.work_plan_ui.library_rename = rename_draft.clone();
                    self.work_plan_ui.fail(format!("重命名失败：{error:#}"));
                }
            }
        } else if !rename_cancel {
            self.work_plan_ui.library_rename = rename_draft;
        }
        for (ms_id, action, payload) in card_actions {
            match action {
                LibraryCardAction::Open => open_id = Some(ms_id),
                LibraryCardAction::Rename => {
                    self.work_plan_ui.library_rename = Some((ms_id, payload));
                    let rename_id = egui::Id::unique(("work_plan_rename_input", ms_id));
                    ui.ctx().memory_mut(|m| m.request_focus(rename_id));
                }
                LibraryCardAction::ExportPackage => export_one = Some((ms_id, payload)),
                LibraryCardAction::Archive => {
                    self.work_plan_ui.library_confirm_archive = Some(ms_id);
                    self.work_plan_ui.library_confirm_delete = None;
                    self.work_plan_ui.library_rename = None;
                }
                LibraryCardAction::Unarchive => unarchive_id = Some(ms_id),
                LibraryCardAction::Delete => {
                    self.work_plan_ui.library_confirm_delete = Some(ms_id);
                    self.work_plan_ui.library_confirm_archive = None;
                    self.work_plan_ui.library_rename = None;
                }
            }
        }

        if let Some(ms_id) = unarchive_id
            && let Some(store) = self.work_plan_store.as_mut()
        {
            match store.unarchive(ms_id) {
                Ok(()) => {
                    self.work_plan_ui.reload_tabs(store, Some(&[ms_id]));
                    self.work_plan_ui.ok("已取消归档，可继续编辑");
                }
                Err(error) => self.work_plan_ui.fail(format!("取消归档失败：{error:#}")),
            }
        }
        if let Some((ms_id, title)) = export_one {
            self.export_plan_ids_package(vec![ms_id], &title);
        }
        if let Some(ms_id) = open_id {
            self.open_plan_tab(ms_id);
        }
        self.drain_plan_status();
    }

    pub(crate) fn plan_library_confirm_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(ms_id) = self.work_plan_ui.library_confirm_archive {
            let title = self
                .work_plan_store
                .as_ref()
                .and_then(|store| store.title_of(ms_id))
                .unwrap_or_else(|| "所选计划".to_string());
            let mut confirm = false;
            let dialog = crate::modal::dialog(
                ctx,
                egui::Id::unique("work_plan_library_archive_confirm"),
                "归档工作计划",
                440.0,
                crate::modal::Dismiss::EscOrBackdrop,
                |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!(
                                "归档「{title}」后计划进入只读封存状态；如需继续编辑可在列表点「取消归档」恢复。"
                            ))
                            .color(theme::text()),
                        )
                        .wrap(),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::primary_icon_button(ui, theme::Icon::Archive, "确认归档")
                                .clicked()
                            {
                                confirm = true;
                            }
                            if ui.button("取消").clicked() {
                                ui.close();
                            }
                        });
                    });
                },
            );
            if confirm && let Some(store) = self.work_plan_store.as_mut() {
                match store.archive(ms_id) {
                    Ok(()) => {
                        self.work_plan_ui.reload_tabs(store, Some(&[ms_id]));
                        self.work_plan_ui.ok("已归档工作计划");
                    }
                    Err(error) => self.work_plan_ui.fail(format!("归档失败：{error:#}")),
                }
            }
            if confirm || dialog.dismissed {
                self.work_plan_ui.library_confirm_archive = None;
            }
            self.drain_plan_status();
            return;
        }

        if let Some(ms_id) = self.work_plan_ui.library_confirm_delete {
            let info = self
                .work_plan_store
                .as_ref()
                .and_then(|store| store.open_plan(ms_id).ok())
                .map(|plan| match plan {
                    PlanDoc::Roadmap(doc) => (DocKind::Roadmap, doc.id, doc.title),
                    PlanDoc::Weekly(doc) => (DocKind::Weekly, doc.id, doc.title),
                });
            let Some((kind, doc_id, title)) = info else {
                self.work_plan_ui.library_confirm_delete = None;
                return;
            };
            let mut confirm = false;
            let dialog = crate::modal::dialog(
                ctx,
                egui::Id::unique("work_plan_library_delete_confirm"),
                "删除工作计划",
                460.0,
                crate::modal::Dismiss::EscOrBackdrop,
                |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!(
                                "永久删除「{title}」？版本与同步记录一起删除，不能通过「版本」回退。"
                            ))
                            .color(theme::text()),
                        )
                        .wrap(),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(theme::warning_icon_button(theme::Icon::Trash, "确认删除"))
                                .clicked()
                            {
                                confirm = true;
                            }
                            if ui.button("不删了").clicked() {
                                ui.close();
                            }
                        });
                    });
                },
            );
            if confirm && let Some(store) = self.work_plan_store.as_mut() {
                match store.delete(kind, &doc_id) {
                    Ok(()) => {
                        self.close_plan_tab(ms_id);
                        self.work_plan_ui.ok("已永久删除工作计划");
                    }
                    Err(error) => self.work_plan_ui.fail(format!("删除失败：{error:#}")),
                }
            }
            if confirm || dialog.dismissed {
                self.work_plan_ui.library_confirm_delete = None;
            }
            self.drain_plan_status();
        }
    }

    pub(crate) fn create_plan_and_open(&mut self, kind: DocKind) {
        let Some(store) = self.work_plan_store.as_mut() else {
            self.work_plan_ui.fail("工作计划数据库不可用");
            return;
        };
        let existing: Vec<String> = store
            .list(kind)
            .map(|rows| rows.into_iter().map(|row| row.title).collect())
            .unwrap_or_default();
        let base = match kind {
            DocKind::Roadmap => "新建路线图",
            DocKind::Weekly => "新建周工作台账",
        };
        let title = unique_plan_title(&existing, base);
        let result = match kind {
            DocKind::Roadmap => store.create_roadmap(&title).map(|doc| doc.manuscript_id),
            DocKind::Weekly => store.create_weekly(&title).map(|doc| doc.manuscript_id),
        };
        match result {
            Ok(id) => {
                self.work_plan_ui.ok(format!("已新建「{title}」"));
                self.open_plan_tab(id);
            }
            Err(error) => self.work_plan_ui.fail(format!("新建失败：{error:#}")),
        }
    }

    pub(crate) fn rename_plan(&mut self, ms_id: i64, new_title: &str) -> anyhow::Result<bool> {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            anyhow::bail!("计划名称不能为空");
        }
        let store = self
            .work_plan_store
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("工作计划数据库不可用"))?;
        let changed = match store.open_plan(ms_id)? {
            PlanDoc::Roadmap(mut doc) => {
                doc.title = trimmed.to_string();
                store.save_roadmap_with_comment(&mut doc, "重命名计划")?
            }
            PlanDoc::Weekly(mut doc) => {
                doc.title = trimmed.to_string();
                store.save_weekly_with_comment(&mut doc, "重命名计划")?
            }
        };
        if changed {
            let store_ref = self.work_plan_store.as_ref().expect("已检查可用");
            self.work_plan_ui.reload_tabs(store_ref, Some(&[ms_id]));
        }
        Ok(changed)
    }

    pub(crate) fn pump_work_plan_import_dialogs(&mut self, ctx: &egui::Context) {
        self.pump_work_plan_import_dialogs_with(ctx, |app, ctx, preset_target| {
            app.open_work_plan_import_picker(ctx, preset_target);
        });
    }

    fn pump_work_plan_import_dialogs_with(
        &mut self,
        ctx: &egui::Context,
        open_picker: impl FnOnce(&mut Self, &egui::Context, Option<i64>),
    ) {
        let request = std::mem::take(&mut self.work_plan_ui.request_import);
        let preset_target = self.work_plan_ui.request_import_target_ms.take();
        if request {
            open_picker(self, ctx, preset_target);
        }
        self.plan_library_confirm_dialogs(ctx);
        self.import_preview_window(ctx);
    }

    fn open_work_plan_import_picker(&mut self, ctx: &egui::Context, preset_target: Option<i64>) {
        let ctx = ctx.clone();
        self.request_file(
            FileDialogSpec::pick_file().filter("Excel 工作簿", &["xlsx"]),
            move |app, path| {
                if let Some(path) = path {
                    app.start_work_plan_import_with_target(ctx, path, preset_target);
                }
            },
        );
    }

    fn import_preview_window(&mut self, ctx: &egui::Context) {
        let Some(preview) = self.work_plan_ui.import_preview.as_ref() else {
            return;
        };
        let kind = match &preview.doc {
            ImportedDoc::Roadmap(_) => DocKind::Roadmap,
            ImportedDoc::Weekly(_) => DocKind::Weekly,
        };
        let preview_doc = preview.doc.clone();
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
            .filter(|row| row.status != ManuscriptStatus::Archived)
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
        let mut mode = ctx.data(|data| {
            data.get_temp::<ImportWriteMode>(import_write_mode_key())
                .unwrap_or_default()
        });
        let mut ack = ctx.data(|data| {
            data.get_temp::<bool>(import_destructive_ack_key())
                .unwrap_or(false)
        });
        let busy = self.work_plan_ui.import_busy;
        let modal_error = self.work_plan_ui.import_modal_error.clone();
        let desired_body_h = if target_draft.is_some() { 600.0 } else { 420.0 };
        let body_h = crate::work_plan_ui::modal_body_height(ctx, desired_body_h);
        let store_ref = self.work_plan_store.as_ref();
        let mut confirm = false;
        let mut cancel = false;
        let mut diff_scope_changed = false;
        let mut needs_ack = false;

        let (_, dismissed) = crate::work_plan_ui::floating_modal(
            ctx,
            egui::Id::unique("work_plan_import_preview"),
            if busy {
                "正在导入工作计划…"
            } else {
                "导入预览"
            },
            580.0,
            |ui| {
                let mut diff_failed = false;
                egui::ScrollArea::vertical()
                    .id_salt("work_plan_import_preview_body")
                    .max_height(body_h)
                    .auto_shrink([false, true])
                    .scroll([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&summary).strong().color(theme::text()),
                            )
                            .wrap(),
                        );
                        ui.add_space(6.0);
                        if target_draft.is_some() && mode == ImportWriteMode::Merge {
                            ui.label("目标计划名称：");
                            let target_title = candidates
                                .iter()
                                .find(|(id, _, _)| Some(*id) == target_draft)
                                .map(|(_, title, _)| title.as_str())
                                .unwrap_or(original_doc_title.as_str());
                            egui::Frame::new()
                                .fill(theme::surface_sunk())
                                .stroke(egui::Stroke::new(1.0, theme::border_strong()))
                                .corner_radius(theme::chrome_radius(6))
                                .inner_margin(egui::Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(target_title).color(theme::text()),
                                        )
                                        .wrap(),
                                    );
                                });
                        } else {
                            ui.label("导入后的计划标题：");
                            let box_w = ui.available_width();
                            let (box_rect, _) =
                                ui.allocate_exact_size(egui::vec2(box_w, 32.0), egui::Sense::hover());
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
                        }

                        ui.add_space(8.0);
                        ui.label(egui::RichText::new("导入方式：").color(theme::text()));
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
                                        if target_draft != *value {
                                            diff_scope_changed = true;
                                        }
                                        target_draft = *value;
                                        ui.close();
                                    }
                                }
                            });
                        ui.add_space(4.0);

                        if let Some(target_id) = target_draft {
                            ui.label(
                                egui::RichText::new("写入方式：")
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text()),
                            );
                            if ui
                                .radio_value(
                                    &mut mode,
                                    ImportWriteMode::Merge,
                                    "合并更新（保留表中未列出的原有内容）",
                                )
                                .changed()
                            {
                                diff_scope_changed = true;
                            }
                            if ui
                                .radio_value(
                                    &mut mode,
                                    ImportWriteMode::ReplaceAll,
                                    "整表替换（用表格内容完全替换原计划）",
                                )
                                .changed()
                            {
                                diff_scope_changed = true;
                            }
                            ui.add_space(4.0);

                            let merge_hint = "将按周/编号合并更新，未列出的原有内容保留";
                            let note = if mode == ImportWriteMode::Merge {
                                format!("{merge_hint}。保留原计划标识与历史版本，自动追加一个新版本，可在「版本」中回退；合并更新保留原计划名称。")
                            } else {
                                "整表替换会用表格内容完全替换原计划，未列出的原有内容将被移除；保留原计划标识与历史版本，可在「版本」中回退。".to_string()
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(note)
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text_soft()),
                                )
                                .wrap(),
                            );
                            ui.add_space(6.0);

                            let diff_result = {
                                let key = (target_id, mode);
                                let cached = ctx.data(|data| {
                                    data.get_temp::<Option<ImportDiffCacheEntry>>(import_diff_cache_key())
                                        .flatten()
                                });
                                match cached {
                                    Some((cached_key, result)) if cached_key == key => result,
                                    _ => {
                                        let result = compute_import_diff(
                                            store_ref,
                                            target_id,
                                            &preview_doc,
                                            mode,
                                        );
                                        ctx.data_mut(|data| {
                                            data.insert_temp::<Option<ImportDiffCacheEntry>>(
                                                import_diff_cache_key(),
                                                Some((key, result.clone())),
                                            );
                                        });
                                        result
                                    }
                                }
                            };
                            match diff_result {
                                Ok(diff) => {
                                    let destructive = mode == ImportWriteMode::ReplaceAll
                                        || diff.removed_count > 0
                                        || diff.is_destructive();
                                    needs_ack = destructive;
                                    egui::Frame::new()
                                        .fill(if destructive {
                                            theme::danger_soft()
                                        } else {
                                            theme::surface_sunk()
                                        })
                                        .stroke(egui::Stroke::new(1.0, theme::border()))
                                        .corner_radius(theme::chrome_radius(6))
                                        .inner_margin(egui::Margin::same(10))
                                        .show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.horizontal_wrapped(|ui| {
                                                if destructive {
                                                    theme::Icon::TriangleAlert
                                                        .image_sized(14.0)
                                                        .tint(theme::danger())
                                                        .paint_at(
                                                            ui,
                                                            egui::Rect::from_center_size(
                                                                ui.cursor().left_center()
                                                                    + egui::vec2(7.0, 0.0),
                                                                egui::vec2(14.0, 14.0),
                                                            ),
                                                        );
                                                    let _ = ui.allocate_exact_size(
                                                        egui::vec2(14.0, 18.0),
                                                        egui::Sense::hover(),
                                                    );
                                                }
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(diff.headline())
                                                            .strong()
                                                            .color(theme::text()),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                            ui.add_space(4.0);
                                            if diff.lines.is_empty() {
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(
                                                            "表格与原计划内容一致，没有差异项。",
                                                        )
                                                        .size(theme::font_sizes::SMALL)
                                                        .color(theme::text_soft()),
                                                    )
                                                    .wrap(),
                                                );
                                            } else {
                                                for line in &diff.lines {
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(format!("· {line}"))
                                                                .size(theme::font_sizes::SMALL)
                                                                .color(theme::text()),
                                                        )
                                                        .wrap(),
                                                    );
                                                    ui.add_space(2.0);
                                                }
                                            }
                                        });
                                }
                                Err(error) => {
                                    diff_failed = true;
                                    egui::Frame::new()
                                        .fill(theme::danger_soft())
                                        .corner_radius(theme::chrome_radius(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(format!(
                                                        "无法预览导入差异：{error}。请改选目标或改用「新建独立计划」。"
                                                    ))
                                                    .size(theme::font_sizes::SMALL)
                                                    .color(theme::text()),
                                                )
                                                .wrap(),
                                            );
                                        });
                                }
                            }
                            ui.add_space(4.0);
                        } else {
                            let note = if same_title_count > 0 {
                                format!(
                                    "库中已有 {same_title_count} 份同名计划。默认新建独立副本、不覆盖现有计划；如需合并或替换现有计划，请在上方选择「更新到现有计划」。"
                                )
                            } else {
                                format!(
                                    "将作为一份新的{}写入当前分类并生成第 1 版。",
                                    kind.label()
                                )
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(note)
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text_soft()),
                                )
                                .wrap(),
                            );
                        }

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
                            );
                            ui.add_space(3.0);
                        }
                        if !notes.is_empty() {
                            ui.add_space(4.0);
                        }
                        if warnings.is_empty() {
                            ui.label(
                                egui::RichText::new("未发现问题，可直接确认导入。")
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                            );
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!(
                                            "校验提示 {} 条（请核对；仍可按下方确认策略导入）",
                                            warnings.len()
                                        ))
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text()),
                                    )
                                    .wrap(),
                                );
                                if ui.small_button("复制全部提示").clicked() {
                                    ui.ctx().copy_text(warnings.join("\n"));
                                }
                            });
                            ui.add_space(2.0);
                            for (group_idx, (group_label, lines)) in
                                group_import_warnings(&warnings).into_iter().enumerate()
                            {
                                egui::CollapsingHeader::new(
                                    egui::RichText::new(format!(
                                        "{group_label}（{} 条）",
                                        lines.len()
                                    ))
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text()),
                                )
                                .id_salt(("work_plan_import_warning_group", group_idx))
                                .default_open(true)
                                .show(ui, |ui| {
                                    for line in lines {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(format!("· {line}"))
                                                    .size(theme::font_sizes::SMALL)
                                                    .color(theme::text()),
                                            )
                                            .wrap(),
                                        );
                                        ui.add_space(2.0);
                                    }
                                });
                            }
                        }
                    });

                if needs_ack {
                    ui.add_space(6.0);
                    ui.add(egui::Checkbox::new(
                        &mut ack,
                        egui::RichText::new("我已确认上述将被移除的原计划内容")
                            .color(theme::text()),
                    ));
                }

                if let Some(error) = modal_error
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(theme::danger_soft())
                        .corner_radius(theme::chrome_radius(5))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                theme::Icon::TriangleAlert
                                    .image_sized(14.0)
                                    .tint(theme::danger())
                                    .paint_at(
                                        ui,
                                        egui::Rect::from_center_size(
                                            ui.cursor().left_center() + egui::vec2(7.0, 0.0),
                                            egui::vec2(14.0, 14.0),
                                        ),
                                    );
                                let _ = ui.allocate_exact_size(
                                    egui::vec2(14.0, 18.0),
                                    egui::Sense::hover(),
                                );
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(error)
                                            .size(theme::font_sizes::SMALL)
                                            .color(theme::text()),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                }

                ui.add_space(6.0);
                crate::theme::hairline(ui);
                ui.add_space(4.0);
                let can_confirm =
                    !busy && !title_draft.trim().is_empty() && !diff_failed && (!needs_ack || ack);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm_resp = theme::primary_icon_button_enabled(
                            ui,
                            can_confirm,
                            theme::Icon::Import,
                            if busy {
                                "正在导入…"
                            } else {
                                "确认导入"
                            },
                        )
                        .on_hover_text(if needs_ack && !ack {
                            "请先勾选确认将被移除的原计划内容"
                        } else {
                            "确认导入（Enter）"
                        });
                        if confirm_resp.clicked() {
                            confirm = true;
                        }
                        if ui.add_enabled(!busy, egui::Button::new("取消")).clicked() {
                            cancel = true;
                        }
                    });
                });
                if can_confirm
                    && !ctx.any_popup_open()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
                {
                    confirm = true;
                }
            },
        );

        self.work_plan_ui.import_title = title_draft.clone();
        self.work_plan_ui.import_target = target_draft;
        ctx.data_mut(|data| data.insert_temp(import_write_mode_key(), mode));
        if diff_scope_changed {
            ack = false;
            clear_import_diff_state(ctx);
            self.work_plan_ui.import_modal_error = None;
        }
        ctx.data_mut(|data| data.insert_temp(import_destructive_ack_key(), ack));

        if (cancel || dismissed) && !busy {
            self.work_plan_ui.import_preview = None;
            self.work_plan_ui.import_target = None;
            self.work_plan_ui.import_title.clear();
            self.work_plan_ui.import_modal_error = None;
            self.work_plan_ui.error = None;
            clear_import_diff_state(ctx);
            return;
        }
        if confirm && !busy {
            if needs_ack && !ack {
                self.work_plan_ui.import_modal_error =
                    Some("请先勾选确认将被移除的原计划内容。".into());
                return;
            }
            let existing_target_title = target_draft.and_then(|target| {
                candidates
                    .iter()
                    .find(|(id, _, _)| *id == target)
                    .map(|(_, title, _)| title.clone())
            });
            let input_title = title_draft.trim().to_string();
            if target_draft.is_none() && input_title.is_empty() {
                self.work_plan_ui.import_modal_error = Some("计划标题不能为空。".into());
                return;
            }
            let write_title =
                resolve_import_write_title(target_draft, mode, &input_title, existing_target_title);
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
            let notice_title = ellipsize_chars(&write_title, 28);
            self.work_plan_ui.import_busy = true;
            self.work_plan_ui.import_modal_error = None;
            self.work_plan_ui.error = None;
            let done_ctx = ctx.clone();
            self.spawn_guarded_task_with_abort(
                ctx,
                move || -> Result<i64, String> {
                    let mut store = crate::work_plan::Store::open_background(&path)
                        .map_err(|error| format!("打开工作计划数据库失败：{error:#}"))?;
                    match preview_snapshot.doc {
                        ImportedDoc::Roadmap(mut doc) => {
                            doc.title = write_title;
                            match target_draft {
                                Some(target_ms_id) => store
                                    .apply_roadmap_import(target_ms_id, *doc, mode)
                                    .map(|doc| doc.manuscript_id)
                                    .map_err(|error| format!("导入更新失败：{error:#}")),
                                None => store
                                    .import_roadmap(*doc)
                                    .map(|doc| doc.manuscript_id)
                                    .map_err(|error| format!("导入失败：{error:#}")),
                            }
                        }
                        ImportedDoc::Weekly(mut doc) => {
                            doc.title = write_title;
                            match target_draft {
                                Some(target_ms_id) => store
                                    .apply_weekly_import(target_ms_id, *doc, mode)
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
                            app.work_plan_ui.import_title.clear();
                            app.work_plan_ui.import_modal_error = None;
                            clear_import_diff_state(&done_ctx);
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

    pub(crate) fn export_plan_excel_for_tab(&mut self, manuscript_id: i64, ctx: &egui::Context) {
        let result = self
            .work_plan_store
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("工作计划数据库不可用"))
            .and_then(|store| store.open_plan(manuscript_id));
        match result {
            Ok(PlanDoc::Roadmap(doc)) => {
                self.apply_work_plan_action(
                    Action::ExportRoadmap {
                        doc: Box::new(doc),
                        filter: crate::work_plan::RoadmapFilter::default(),
                        date_granularity: crate::work_plan::DateGranularity::default(),
                    },
                    ctx,
                );
            }
            Ok(PlanDoc::Weekly(doc)) => {
                self.apply_work_plan_action(
                    Action::ExportWeekly {
                        doc: Box::new(doc),
                        options: crate::work_plan::WeeklyExportOptions::default(),
                    },
                    ctx,
                );
            }
            Err(error) => self.work_plan_ui.fail(format!("读取计划失败：{error:#}")),
        }
        self.drain_plan_status();
    }

    pub(crate) fn apply_work_plan_action(&mut self, action: Action, ctx: &egui::Context) {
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
                        "导出单周工作计划表（编号、任务名称、任务要求、负责人、本周情况、下周计划、状态；遵循当前筛选，可重新导入，兼容旧六列表）",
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
        self.start_work_plan_import_with_target(ctx, path, None);
    }

    pub(crate) fn start_work_plan_import_with_target(
        &mut self,
        ctx: egui::Context,
        path: std::path::PathBuf,
        preset_target: Option<i64>,
    ) {
        if self.work_plan_ui.import_busy {
            self.work_plan_ui.fail("上一次导入还在读取，请稍候。");
            return;
        }
        self.work_plan_ui.import_busy = true;
        self.work_plan_ui.error = None;
        self.work_plan_ui.import_preview = None;
        self.work_plan_ui.import_target = preset_target;
        self.work_plan_ui.import_title.clear();
        self.work_plan_ui.import_modal_error = None;
        ctx.data_mut(|data| data.insert_temp(import_write_mode_key(), ImportWriteMode::Merge));
        clear_import_diff_state(&ctx);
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
            move |app, result| {
                app.work_plan_ui.import_busy = false;
                match result {
                    Ok(preview) => {
                        let summary = preview.summary();
                        let parsed_title = match &preview.doc {
                            ImportedDoc::Roadmap(doc) => doc.title.clone(),
                            ImportedDoc::Weekly(doc) => doc.title.clone(),
                        };
                        app.work_plan_ui.import_title = parsed_title;
                        app.work_plan_ui.import_target = preset_target;
                        app.work_plan_ui.import_modal_error = None;
                        app.work_plan_ui.import_preview = Some(preview);
                        app.work_plan_ui.notice = Some(format!("解析完成：{summary}"));
                        app.work_plan_ui.error = None;
                    }
                    Err(error) => {
                        app.work_plan_ui.import_target = preset_target;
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

fn compute_import_diff(
    store: Option<&crate::work_plan::Store>,
    target_id: i64,
    incoming: &ImportedDoc,
    mode: ImportWriteMode,
) -> Result<ImportDiffSummary, String> {
    let store = store.ok_or_else(|| "工作计划数据库不可用".to_string())?;
    let existing = store
        .open_plan(target_id)
        .map_err(|error| format!("{error:#}"))?;
    crate::work_plan::preview_import_diff(&existing, incoming, mode)
        .map_err(|error| format!("{error:#}"))
}

fn resolve_import_write_title(
    target: Option<i64>,
    mode: ImportWriteMode,
    clean_title: &str,
    existing_title: Option<String>,
) -> String {
    if target.is_some()
        && mode == ImportWriteMode::Merge
        && let Some(existing) = existing_title.filter(|title| !title.trim().is_empty())
    {
        return existing;
    }
    clean_title.to_string()
}

fn plan_status_filter_matches(status: ManuscriptStatus, filter: LibraryStatusFilter) -> bool {
    match filter {
        LibraryStatusFilter::Active => status != ManuscriptStatus::Archived,
        LibraryStatusFilter::Archived => status == ManuscriptStatus::Archived,
        LibraryStatusFilter::All => true,
    }
}

fn group_import_warnings(warnings: &[String]) -> Vec<(&'static str, Vec<&str>)> {
    let mut date = Vec::new();
    let mut name = Vec::new();
    let mut unit = Vec::new();
    let mut other = Vec::new();
    for line in warnings {
        if line.contains("时间节点") || line.contains("日期") {
            date.push(line.as_str());
        } else if line.contains("名称") || line.contains("任务名") {
            name.push(line.as_str());
        } else if line.contains("单位") || line.contains("责任人") {
            unit.push(line.as_str());
        } else {
            other.push(line.as_str());
        }
    }
    [
        ("日期与时间节点", date),
        ("名称相关", name),
        ("单位与责任人", unit),
        ("其他提示", other),
    ]
    .into_iter()
    .filter(|(_, lines)| !lines.is_empty())
    .collect()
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

    #[test]
    fn status_filter_and_warning_groups_and_merge_title_rules() {
        assert!(plan_status_filter_matches(
            ManuscriptStatus::Draft,
            LibraryStatusFilter::All
        ));
        assert!(plan_status_filter_matches(
            ManuscriptStatus::Archived,
            LibraryStatusFilter::All
        ));
        assert!(plan_status_filter_matches(
            ManuscriptStatus::Draft,
            LibraryStatusFilter::Active
        ));
        assert!(!plan_status_filter_matches(
            ManuscriptStatus::Archived,
            LibraryStatusFilter::Active
        ));
        assert!(!plan_status_filter_matches(
            ManuscriptStatus::Draft,
            LibraryStatusFilter::Archived
        ));
        assert!(plan_status_filter_matches(
            ManuscriptStatus::Archived,
            LibraryStatusFilter::Archived
        ));

        let warnings = vec![
            "第 3 行时间节点格式不对".to_string(),
            "任务名称为空".to_string(),
            "责任人未匹配到单位".to_string(),
            "其他表格提示".to_string(),
        ];
        let groups = group_import_warnings(&warnings);
        assert_eq!(
            groups.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            vec!["日期与时间节点", "名称相关", "单位与责任人", "其他提示"]
        );
        assert_eq!(groups[0].1.len(), 1);
        assert_eq!(groups[1].1, vec!["任务名称为空"]);

        assert_eq!(
            resolve_import_write_title(
                Some(7),
                ImportWriteMode::Merge,
                "用户改的名",
                Some("原计划名".into()),
            ),
            "原计划名",
            "Merge 保留目标原标题，不静默丢弃或误导"
        );
        assert_eq!(
            resolve_import_write_title(
                Some(7),
                ImportWriteMode::ReplaceAll,
                "用户改的名",
                Some("原计划名".into()),
            ),
            "用户改的名"
        );
        assert_eq!(
            resolve_import_write_title(None, ImportWriteMode::Merge, "新计划名", None),
            "新计划名"
        );
    }

    #[test]
    fn global_import_pump_consumes_request_and_preset_on_plan_tab() {
        let ctx = egui::Context::default();
        let mut app = crate::app::management_samples::fixture();
        app.tabs = vec![TabRef::Plan(4321)];
        app.active_tab = 0;
        app.work_plan_ui.request_import_into(4321);

        let mut recorded = Vec::new();
        app.pump_work_plan_import_dialogs_with(&ctx, |_app, _ctx, preset| {
            recorded.push(preset);
        });
        assert_eq!(recorded, vec![Some(4321)]);
        assert!(!app.work_plan_ui.request_import);
        assert!(app.work_plan_ui.request_import_target_ms.is_none());

        app.work_plan_ui.request_import_target_ms = Some(999);
        let mut opened_count = 0usize;
        app.pump_work_plan_import_dialogs_with(&ctx, |_app, _ctx, _preset| {
            opened_count += 1;
        });
        assert_eq!(opened_count, 0);
        assert!(app.work_plan_ui.request_import_target_ms.is_none());
    }

    fn shared_plan_db_app() -> (tempfile::TempDir, crate::app::GongwenApp) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plans.db");
        let mut app = crate::app::management_samples::fixture();
        app.manuscript_store = Some(crate::manuscript::ManuscriptStore::open_ui(&path).unwrap());
        app.work_plan_store = Some(crate::work_plan::Store::open(&path).unwrap());
        (dir, app)
    }

    fn click_in_card(
        harness: &mut egui_kittest::Harness<'_, crate::app::GongwenApp>,
        card_title: &str,
        button_label: &str,
    ) {
        use egui_kittest::kittest::Queryable;
        let card_rect = harness
            .get_by_label(&format!("计划卡片：{card_title}"))
            .rect();
        let node = harness
            .query_all_by_label(button_label)
            .find(|n| card_rect.contains(n.rect().center()))
            .unwrap_or_else(|| panic!("卡片 {card_title} 内找不到按钮 {button_label}"));
        node.click();
        harness.run_steps(3);
    }

    fn wait_import_parse_done(app: &mut crate::app::GongwenApp, ctx: &egui::Context) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while app.work_plan_ui.import_busy && std::time::Instant::now() < deadline {
            app.poll_background_tasks(ctx);
            if app.work_plan_ui.import_busy {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        assert!(!app.work_plan_ui.import_busy, "后台 Excel 解析超时未完成");
    }

    #[test]
    fn preset_target_survives_parse_for_matching_kind_and_rejected_for_wrong_or_archived() {
        let ctx = egui::Context::default();
        let (_dir, mut app) = shared_plan_db_app();
        let (week_target, road_target) = {
            let store = app.work_plan_store.as_mut().unwrap();
            (
                store.create_weekly("现有周工作计划").unwrap().manuscript_id,
                store.create_roadmap("现有路线图").unwrap().manuscript_id,
            )
        };

        let xlsx_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/work-plan/周报表测试样例.xlsx");
        app.start_work_plan_import_with_target(ctx.clone(), xlsx_path.clone(), Some(week_target));
        wait_import_parse_done(&mut app, &ctx);
        assert!(
            app.work_plan_ui.import_preview.is_some(),
            "样表应解析成功：{:?}",
            app.work_plan_ui.error
        );
        assert_eq!(app.work_plan_ui.import_target, Some(week_target));

        let hctx = ctx.clone();
        crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {
            app.import_preview_window(&hctx);
        });
        assert_eq!(app.work_plan_ui.import_target, Some(week_target));

        app.work_plan_ui.import_target = Some(road_target);
        let hctx = ctx.clone();
        crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {
            app.import_preview_window(&hctx);
        });
        assert_eq!(app.work_plan_ui.import_target, None);

        app.work_plan_store
            .as_mut()
            .unwrap()
            .archive(week_target)
            .unwrap();
        app.work_plan_ui.import_target = Some(week_target);
        let hctx = ctx.clone();
        crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {
            app.import_preview_window(&hctx);
        });
        assert_eq!(app.work_plan_ui.import_target, None);
    }

    #[test]
    fn replace_all_requires_ack_checkbox_before_confirm_runs() {
        use egui_kittest::kittest::Queryable;
        let ctx = egui::Context::default();
        let (_dir, mut app) = shared_plan_db_app();
        let week_target = app
            .work_plan_store
            .as_mut()
            .unwrap()
            .create_weekly("待更新周计划")
            .unwrap()
            .manuscript_id;

        let xlsx_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/work-plan/周报表测试样例.xlsx");
        app.start_work_plan_import_with_target(ctx.clone(), xlsx_path, Some(week_target));
        wait_import_parse_done(&mut app, &ctx);
        assert_eq!(app.work_plan_ui.import_target, Some(week_target));

        let mut harness = crate::test_support::harness_ui_state(
            |ui, app: &mut crate::app::GongwenApp| app.import_preview_window(ui.ctx()),
            app,
        );
        harness.set_size(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);

        assert!(
            harness
                .query_by_label("合并更新（保留表中未列出的原有内容）")
                .is_some(),
            "默认显示 Merge 写入方式"
        );
        assert!(
            harness
                .query_by_label("我已确认上述将被移除的原计划内容")
                .is_none(),
            "Merge 非破坏模式不要求勾选危险确认"
        );

        harness
            .get_by_label("整表替换（用表格内容完全替换原计划）")
            .click();
        harness.run_steps(3);
        let mode_now = harness
            .ctx
            .data(|d| d.get_temp::<ImportWriteMode>(import_write_mode_key()));
        assert_eq!(mode_now, Some(ImportWriteMode::ReplaceAll));
        assert!(
            harness
                .query_by_label("我已确认上述将被移除的原计划内容")
                .is_some(),
            "整表替换显示危险确认勾选框"
        );

        harness.get_by_label("确认导入").click();
        harness.run_steps(2);
        assert!(!harness.state().work_plan_ui.import_busy);
        assert!(harness.state().work_plan_ui.import_preview.is_some());

        harness
            .get_by_label("我已确认上述将被移除的原计划内容")
            .click();
        harness.run_steps(2);
        let ack_now = harness
            .ctx
            .data(|d| d.get_temp::<bool>(import_destructive_ack_key()));
        assert_eq!(ack_now, Some(true), "勾选状态写入 temp 供确认按钮判定");
    }

    #[test]
    fn rename_syncs_wp_and_shell_titles_archive_modal_unarchive_and_status_filter() {
        use egui_kittest::kittest::Queryable;
        let (_dir, mut app) = shared_plan_db_app();
        let (w1, w2) = {
            let store = app.work_plan_store.as_mut().unwrap();
            (
                store.create_weekly("第一周计划").unwrap().manuscript_id,
                store.create_weekly("第二周计划").unwrap().manuscript_id,
            )
        };

        assert!(app.rename_plan(w1, "改名后的周计划").unwrap());
        {
            let store = app.work_plan_store.as_ref().unwrap();
            assert_eq!(store.title_of(w1).as_deref(), Some("改名后的周计划"));
        }
        let shell_rows = app
            .manuscript_store
            .as_ref()
            .unwrap()
            .search_plan_rows()
            .unwrap();
        let row = shell_rows.iter().find(|r| r.manuscript_id == w1).unwrap();
        assert_eq!(
            row.title, "改名后的周计划",
            "manuscripts 壳标题与 wp_docs 同步"
        );
        assert!(app.rename_plan(w1, "   ").is_err(), "空名称拒绝改名");

        app.tabs = vec![TabRef::Page(super::super::NavPage::Manuscript)];
        app.active_tab = 0;
        app.manuscript_section = ManuscriptSection::Weekly;

        let mut harness = crate::test_support::harness_ui_state(
            |ui, app: &mut crate::app::GongwenApp| {
                app.work_plan_library_ui(ui, DocKind::Weekly);
                app.plan_library_confirm_dialogs(ui.ctx());
            },
            app,
        );
        harness.set_size(egui::vec2(1280.0, 900.0));
        harness.run_steps(3);
        assert_eq!(harness.query_all_by_label_contains("计划卡片：").count(), 2);

        harness.get_by_label("计划卡片：改名后的周计划").click();
        harness.run_steps(2);
        assert_eq!(harness.state().work_plan_ui.library_selected, Some(w1));
        assert!(!harness.state().tabs.contains(&TabRef::Plan(w1)));

        click_in_card(&mut harness, "改名后的周计划", "打开");
        assert!(harness.state().tabs.contains(&TabRef::Plan(w1)));

        click_in_card(&mut harness, "改名后的周计划", "归档");
        assert!(
            harness
                .state()
                .work_plan_ui
                .library_confirm_archive
                .is_some()
        );
        assert_eq!(harness.query_all_by_label("确认归档").count(), 1);
        harness.get_by_label("确认归档").click();
        harness.run_steps(3);
        assert_eq!(
            harness
                .state()
                .work_plan_store
                .as_ref()
                .unwrap()
                .plan_status(w1)
                .unwrap(),
            ManuscriptStatus::Archived
        );
        assert_ne!(
            harness
                .state()
                .work_plan_store
                .as_ref()
                .unwrap()
                .plan_status(w2)
                .unwrap(),
            ManuscriptStatus::Archived,
            "归档弹窗只归档点击的那一张卡片"
        );
        let archived_id = w1;
        assert!(
            harness
                .state()
                .work_plan_ui
                .library_confirm_archive
                .is_none()
        );
        assert!(
            harness
                .state_mut()
                .rename_plan(archived_id, "归档改名")
                .is_err()
        );

        harness.state_mut().work_plan_ui.library_status_filter = LibraryStatusFilter::Active;
        harness.run_steps(3);
        assert_eq!(harness.query_all_by_label_contains("计划卡片：").count(), 1);

        harness.state_mut().work_plan_ui.library_status_filter = LibraryStatusFilter::Archived;
        harness.run_steps(3);
        assert_eq!(harness.query_all_by_label_contains("计划卡片：").count(), 1);
        harness.get_by_label("取消归档").click();
        harness.run_steps(3);
        let st = harness
            .state()
            .work_plan_store
            .as_ref()
            .unwrap()
            .plan_status(archived_id)
            .unwrap();
        assert_ne!(st, ManuscriptStatus::Archived, "取消归档后恢复可编辑状态");
        assert!(harness.state().work_plan_ui.error.is_none());

        harness.state_mut().work_plan_ui.library_status_filter = LibraryStatusFilter::All;
        harness.run_steps(3);
        click_in_card(&mut harness, "改名后的周计划", "重命名");
        assert!(harness.state().work_plan_ui.library_rename.is_some());
        assert!(harness.query_all_by_label("保存").count() >= 1);
        harness.event(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(2);
        assert!(
            harness.state().work_plan_ui.library_rename.is_none(),
            "Esc 取消行内重命名"
        );
    }
}
