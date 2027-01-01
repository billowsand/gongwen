//! 周工作计划标签页：按周表 / 周矩阵 / 按任务看周的固定列表格只读视图 + 编辑 / 版本弹窗。

use super::grid::{self, Col, HEADER_H};
use super::{
    Action, DeleteTarget, LoadedDoc, Modal, ModalChoice, PlanTab, State, WeeklyView, filter_tag,
    fixed_text_area, floating_modal, modal_body_height, modal_buttons, modal_buttons_with,
    modal_delete_buttons,
};
use crate::theme;
use crate::time_util::Datelike;
use crate::work_plan::{Store, WeekStatus, WeeklyDoc, WeeklyExportOptions, WeeklyFilter, week};
use eframe::egui;
use std::collections::HashMap;

mod owner;

const WEEK_COLS: [Col; 7] = [
    Col::new("编号", 52.0, true),
    Col::new("任务名称", 180.0, false),
    Col::new("任务要求（本周计划）", 268.0, false),
    Col::new("负责人", 96.0, false),
    Col::new("本周情况", 268.0, false),
    Col::new("下周计划", 268.0, false),
    Col::new("状态", 62.0, true),
];

/// 840 宽紧凑窗口仍能完整放下七列的可读下限；再窄时横向滚动。
const WEEK_MIN_COLS: [f32; 7] = [40.0, 108.0, 178.0, 64.0, 158.0, 168.0, 48.0];

/// 周矩阵左侧固定列：组别已改由顶部标签筛选，这里不再保留组别列。
const LEFT_MATRIX_COLS: [Col; 5] = [
    Col::new("编号", 50.0, true),
    Col::new("任务名称", 150.0, false),
    Col::new("来源", 76.0, false),
    Col::new("责任人", 86.0, false),
    Col::new("阶段", 48.0, true),
];

const TIMELINE_COLS: [Col; 5] = [
    Col::new("周次", 175.0, false),
    Col::new("任务要求", 300.0, false),
    Col::new("本周情况", 300.0, false),
    Col::new("下周计划", 300.0, false),
    Col::new("状态", 62.0, true),
];

/// 840 宽紧凑窗口仍能完整放下周次标签与四列正文的可读下限。
const TIMELINE_MIN_COLS: [f32; 5] = [172.0, 184.0, 184.0, 184.0, 46.0];

const MATRIX_WEEK_W: f32 = 176.0;
const MATRIX_ROW_H: f32 = 30.0;

pub(super) fn show(ui: &mut egui::Ui, store: &mut Store, tab: &mut PlanTab, state: &mut State) {
    let mut pending_modal: Option<Modal> = None;
    let mut export_matrix = false;
    let mut export_single = false;

    {
        let LoadedDoc::Weekly(doc) = &mut tab.doc else {
            return;
        };
        let new_task_group: Option<String> =
            if matches!(tab.view, WeeklyView::Week | WeeklyView::Matrix) {
                weekly_group_tabs(doc)
                    .get(tab.week_group_tab)
                    .map(|(id, _, _)| id.clone())
                    .filter(|id| !id.is_empty())
            } else {
                None
            };
        toolbar(
            ui,
            doc,
            tab.archived,
            &tab.week,
            new_task_group.as_deref(),
            &mut pending_modal,
            &mut export_matrix,
            &mut export_single,
        );
        ui.add_space(4.0);
        let previous_view = tab.view;
        let mut week_now = tab.week.clone();
        let mut view = tab.view;
        week_bar(ui, doc, &mut week_now, &mut view);
        tab.week = week_now;
        tab.view = view;
        ui.add_space(2.0);
        let tabs = weekly_group_tabs(doc);
        if tab.week_group_tab >= tabs.len() {
            tab.week_group_tab = tabs.len().saturating_sub(1);
        }
        sync_weekly_group_filter(
            previous_view,
            tab.view,
            &tabs,
            &mut tab.week_group_tab,
            &mut tab.weekly_filter,
        );
        let show_group_tabs = tab.view != WeeklyView::Timeline;
        if show_group_tabs {
            // 组别由上方标签决定，不再保留旧的组别筛选值，避免与标签叠加。
            tab.weekly_filter.group.clear();
        }
        filter_bar(
            ui,
            doc,
            &mut tab.weekly_filter,
            &mut tab.week_status_filter,
            tab.view == WeeklyView::Timeline,
            tab.view == WeeklyView::Owner,
        );
        ui.add_space(2.0);
        let selected_group = if show_group_tabs {
            if !tabs.is_empty() {
                let week_for_new = tab.week.clone();
                group_tabs(
                    ui,
                    doc,
                    &tabs,
                    &mut tab.week_group_tab,
                    &week_for_new,
                    tab.archived,
                    &mut pending_modal,
                );
                ui.add_space(2.0);
            }
            tabs.get(tab.week_group_tab).map(|tab| tab.0.clone())
        } else {
            None
        };
        if tab.view == WeeklyView::Owner {
            let mut owner_page = tab.owner_page;
            let week_now = tab.week.clone();
            owner::show(
                ui,
                doc,
                &week_now,
                &mut tab.weekly_filter,
                &mut tab.week_status_filter,
                selected_group.as_deref(),
                &mut owner_page,
                &mut pending_modal,
            );
            tab.owner_page = owner_page;
        } else {
            let mut w = tab.wrap_text;
            stats(
                ui,
                doc,
                &tab.week,
                &mut tab.week_status_filter,
                &mut w,
                selected_group.as_deref(),
            );
            tab.wrap_text = w;
            ui.add_space(4.0);
            match tab.view {
                WeeklyView::Week => week_table(
                    ui,
                    doc,
                    &tab.week,
                    &tab.weekly_filter,
                    &tab.week_status_filter,
                    tab.archived,
                    tab.wrap_text,
                    selected_group.as_deref(),
                    &mut pending_modal,
                ),
                WeeklyView::Matrix => matrix_table(
                    ui,
                    doc,
                    &tab.week,
                    &tab.weekly_filter,
                    tab.archived,
                    tab.wrap_text,
                    selected_group.as_deref(),
                    &mut pending_modal,
                ),
                WeeklyView::Timeline => {
                    let mut timeline_task = tab.timeline_task.clone();
                    let mut next_week: Option<String> = None;
                    let mut next_view: Option<WeeklyView> = None;
                    timeline_table(
                        ui,
                        doc,
                        &tab.weekly_filter,
                        tab.archived,
                        &mut timeline_task,
                        &mut next_week,
                        &mut next_view,
                        tab.wrap_text,
                        &mut pending_modal,
                    );
                    tab.timeline_task = timeline_task;
                    if let Some(week) = next_week {
                        tab.week = week;
                    }
                    if let Some(view) = next_view {
                        tab.view = view;
                    }
                }
                WeeklyView::Owner => {}
            }
        }
    }

    if export_matrix && let LoadedDoc::Weekly(doc) = &tab.doc {
        let mut candidates = doc.used_weeks();
        if !candidates.contains(&tab.week) {
            candidates.push(tab.week.clone());
        }
        candidates.sort();
        candidates.dedup();
        tab.export_candidates = candidates.clone();
        tab.export_selected = candidates.into_iter().collect();
        tab.export_panel = true;
    }
    if export_single && let LoadedDoc::Weekly(doc) = &tab.doc {
        state.action = Some(Action::ExportSingleWeek {
            doc: doc.clone(),
            week: tab.week.clone(),
            filter: tab.weekly_filter.clone(),
        });
    }
    if tab.export_panel {
        export_window(ui, tab, state);
    }

    let modal = tab.modal.take().or(pending_modal);
    if let Some(modal) = modal {
        let keep = handle_modal(ui, store, tab, state, modal);
        if let Some(modal) = keep {
            tab.modal = Some(modal);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn toolbar(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    archived: bool,
    week_now: &str,
    default_group: Option<&str>,
    pending_modal: &mut Option<Modal>,
    export_matrix: &mut bool,
    export_single: &mut bool,
) {
    ui.horizontal(|ui| {
        let title = if doc.title.trim().is_empty() {
            "未命名周工作台账"
        } else {
            doc.title.trim()
        };
        ui.label(egui::RichText::new(title).heading());
        theme::chip(ui, "周工作计划", theme::accent(), theme::accent_soft());
        if archived {
            ui.colored_label(theme::text_muted(), "已归档");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::containers::menu::MenuButton::from_button(theme::secondary_icon_button(
                theme::Icon::HardDriveDownload,
                "导出",
            ))
            .ui(ui, |ui| {
                if ui.button("周矩阵报表（勾选周）").clicked() {
                    *export_matrix = true;
                    ui.close();
                }
                if ui.button("当前周单周表（六列）").clicked() {
                    *export_single = true;
                    ui.close();
                }
            });
            if ui
                .add(theme::secondary_icon_button(theme::Icon::History, "版本"))
                .on_hover_text("历史版本与回退")
                .clicked()
            {
                *pending_modal = Some(Modal::Versions {
                    list: Vec::new(),
                    confirm: None,
                });
            }
            if !archived {
                if ui
                    .add(theme::secondary_icon_button(theme::Icon::Edit, "元数据"))
                    .on_hover_text("编辑标题与备注")
                    .clicked()
                {
                    *pending_modal = Some(Modal::Metadata {
                        title: doc.title.clone(),
                        note: doc.note.clone(),
                    });
                }
                if ui
                    .add(theme::secondary_icon_button(theme::Icon::Folder, "组别"))
                    .on_hover_text("管理组别（新增、改名、删除）")
                    .clicked()
                {
                    *pending_modal = Some(Modal::WeeklyGroup {
                        editing: None,
                        name: String::new(),
                    });
                }
                if ui
                    .add(theme::secondary_icon_button(theme::Icon::Plus, "任务"))
                    .on_hover_text("新建周任务")
                    .clicked()
                {
                    let group_id = default_group
                        .map(str::to_string)
                        .or_else(|| doc.groups.first().map(|g| g.id.clone()))
                        .unwrap_or_default();
                    *pending_modal = Some(new_task_modal(doc, &group_id, week_now));
                }
            }
        });
    });
}

fn new_task_modal(doc: &WeeklyDoc, group_id: &str, week_now: &str) -> Modal {
    Modal::WeekTask {
        editing: None,
        task: crate::work_plan::WeekTask {
            id: uuid::Uuid::new_v4().to_string(),
            group_id: group_id.to_string(),
            code: next_code(doc, group_id),
            name: String::new(),
            source: String::new(),
            owners: Vec::new(),
            archived: false,
        },
        week: week_now.to_string(),
        plan: String::new(),
        exec: String::new(),
        next_plan: String::new(),
        status: WeekStatus::None,
    }
}

/// 以当前周填报为起点复制成新任务：新 id、新组内编号、名称加“（副本）”。
/// 仍是“新建任务”弹窗，用户在保存前还能检查编号、组别与当周内容。
pub(super) fn duplicate_task_modal(
    doc: &WeeklyDoc,
    task: &crate::work_plan::WeekTask,
    week_now: &str,
    entry: &crate::work_plan::WeekEntry,
    next_plan: &str,
) -> Modal {
    let group_id = task_group_id(doc, task).to_string();
    let mut copy = task.clone();
    copy.id = uuid::Uuid::new_v4().to_string();
    copy.code = next_code(doc, &group_id);
    copy.name = format!("{}（副本）", task.name.trim());
    copy.archived = false;
    Modal::WeekTask {
        editing: None,
        task: copy,
        week: week_now.to_string(),
        plan: entry.plan.clone(),
        exec: entry.exec.clone(),
        next_plan: next_plan.to_string(),
        status: entry.status,
    }
}

fn apply_delete_target(doc: &mut WeeklyDoc, target: &DeleteTarget) -> bool {
    match target {
        DeleteTarget::WeeklyTask { index } => {
            if *index < doc.tasks.len() {
                let id = doc.tasks.remove(*index).id;
                doc.entries.retain(|entry| entry.task_id != id);
                true
            } else {
                false
            }
        }
        DeleteTarget::WeeklyGroup { index } => {
            if *index < doc.groups.len() {
                let id = doc.groups[*index].id.clone();
                if doc.tasks.iter().any(|task| task.group_id == id) {
                    false
                } else {
                    doc.groups.remove(*index);
                    true
                }
            } else {
                false
            }
        }
        DeleteTarget::RoadmapCategory { .. }
        | DeleteTarget::RoadmapTask { .. }
        | DeleteTarget::RoadmapNode { .. } => false,
    }
}

fn next_code(doc: &WeeklyDoc, group_id: &str) -> String {
    let group_index = doc
        .groups
        .iter()
        .position(|group| group.id == group_id)
        .map(|index| index + 1)
        .unwrap_or(doc.groups.len().max(1)) as u32;
    let mut prefix: Option<String> = None;
    let mut max = 0u64;
    for task in doc.tasks.iter().filter(|task| task.group_id == group_id) {
        let code = task.code.trim();
        if let Some((head, tail)) = code.rsplit_once('-') {
            if let Ok(number) = tail.trim().parse::<u64>() {
                if prefix.is_none() {
                    prefix = Some(format!("{head}-"));
                }
                max = max.max(number);
            }
        } else if let Ok(number) = code.parse::<u64>() {
            max = max.max(number);
        }
    }
    let next = max.saturating_add(1);
    match prefix {
        Some(prefix) => format!("{prefix}{next}"),
        None if max > 0 => format!("{next}"),
        None => format!("{group_index}-1"),
    }
}

fn week_bar(ui: &mut egui::Ui, doc: &WeeklyDoc, week_now: &mut String, view: &mut WeeklyView) {
    let today = crate::time_util::Local::now().date_naive();
    let this_week = week::format_date(week::monday_of(today));
    ui.horizontal_wrapped(|ui| {
        if ui.button("上一周").clicked() {
            shift_week(week_now, -7);
        }
        egui::ComboBox::from_id_salt("weekly_week_pick")
            .selected_text(week::week_label(week_now))
            .width(225.0)
            .show_ui(ui, |ui| {
                let mut used = doc.used_weeks();
                if !used.contains(week_now) {
                    used.push(week_now.clone());
                }
                used.sort();
                for item in &used {
                    if ui
                        .selectable_label(*week_now == *item, week::week_label(item))
                        .clicked()
                    {
                        *week_now = item.clone();
                    }
                }
            });
        if ui.button("下一周").clicked() {
            shift_week(week_now, 7);
        }
        if ui.button("回到本周").clicked() {
            *week_now = this_week;
        }
        ui.separator();
        theme::segmented(ui, |ui| {
            for (value, label) in [
                (WeeklyView::Week, "按周表"),
                (WeeklyView::Matrix, "周矩阵"),
                (WeeklyView::Timeline, "按任务看周"),
                (WeeklyView::Owner, "责任人"),
            ] {
                if ui.selectable_label(*view == value, label).clicked() {
                    *view = value;
                }
            }
        });
    });
}

fn shift_week(week_now: &mut String, days: i64) {
    if let Some(date) = week::parse_date(week_now) {
        *week_now = week::format_date(week::add_days(date, days));
    }
}

fn shift_week_start(week_start: &str, days: i64) -> String {
    week::parse_date(week_start)
        .map(|date| week::format_date(week::add_days(date, days)))
        .unwrap_or_else(|| week_start.to_string())
}

fn filter_bar(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    filter: &mut WeeklyFilter,
    status_filter: &mut String,
    show_group: bool,
    hide_owner: bool,
) {
    ui.horizontal_wrapped(|ui| {
        filter_tag(ui, "筛选");
        if show_group {
            egui::ComboBox::from_id_salt("weekly_filter_group")
                .selected_text(if filter.group.is_empty() {
                    "全部组别".into()
                } else {
                    filter.group.clone()
                })
                .width(96.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(filter.group.is_empty(), "全部组别")
                        .clicked()
                    {
                        filter.group.clear();
                    }
                    for group in &doc.groups {
                        if ui
                            .selectable_label(filter.group == group.name, &group.name)
                            .clicked()
                        {
                            filter.group = group.name.clone();
                        }
                    }
                });
        }
        ui.add(
            egui::TextEdit::singleline(&mut filter.source)
                .hint_text("来源")
                .desired_width(84.0),
        );
        if !hide_owner {
            ui.add(
                egui::TextEdit::singleline(&mut filter.owner)
                    .hint_text("责任人")
                    .desired_width(76.0),
            );
        }
        egui::ComboBox::from_id_salt("weekly_filter_status")
            .selected_text(if status_filter.is_empty() {
                "全部状态".into()
            } else {
                status_filter.clone()
            })
            .width(142.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(status_filter.is_empty(), "全部状态")
                    .clicked()
                {
                    status_filter.clear();
                }
                for option in WeekStatus::ALL {
                    if ui
                        .selectable_label(*status_filter == option.label(), option.label())
                        .clicked()
                    {
                        *status_filter = option.label().to_string();
                    }
                }
            });
        ui.add(
            egui::TextEdit::singleline(&mut filter.keyword)
                .hint_text("关键词")
                .desired_width(110.0),
        );
        if (!filter.is_empty() || !status_filter.is_empty()) && ui.small_button("清空").clicked()
        {
            *filter = Default::default();
            status_filter.clear();
        }
    });
}

/// 任务在界面上的组别归属：找不到已定义组别时统一归入「未分组」（空串 id）。
fn task_group_id<'a>(doc: &'a WeeklyDoc, task: &'a crate::work_plan::WeekTask) -> &'a str {
    if doc.groups.iter().any(|group| group.id == task.group_id) {
        task.group_id.as_str()
    } else {
        ""
    }
}

/// 按文档组别顺序生成组别标签（名称与未归档任务数），末尾按需附「未分组」。
fn weekly_group_tabs(doc: &WeeklyDoc) -> Vec<(String, String, usize)> {
    let mut tabs: Vec<(String, String, usize)> = doc
        .groups
        .iter()
        .map(|group| {
            let count = doc
                .tasks
                .iter()
                .filter(|task| !task.archived && task_group_id(doc, task) == group.id)
                .count();
            (group.id.clone(), group.name.trim().to_string(), count)
        })
        .collect();
    let ungrouped = doc
        .tasks
        .iter()
        .filter(|task| !task.archived && task_group_id(doc, task).is_empty())
        .count();
    if ungrouped > 0 {
        tabs.push((String::new(), "未分组".to_string(), ungrouped));
    }
    tabs
}

/// 周台账三个视图共用一套筛选上下文。周表 / 周矩阵的组别由上方标签决定，按任务看周
/// 则由筛选条里的「全部组别」决定；切换时把组别选择带过去，避免一换视图就悄悄回到全部。
fn sync_weekly_group_filter(
    previous: WeeklyView,
    current: WeeklyView,
    tabs: &[(String, String, usize)],
    group_tab: &mut usize,
    filter: &mut WeeklyFilter,
) {
    if previous == current {
        return;
    }
    if current == WeeklyView::Timeline {
        filter.group = tabs
            .get(*group_tab)
            .filter(|(id, _, _)| !id.is_empty())
            .map(|(_, name, _)| name.clone())
            .unwrap_or_default();
    } else if previous == WeeklyView::Timeline {
        let name = filter.group.trim();
        if !name.is_empty()
            && let Some(index) = tabs
                .iter()
                .position(|(id, label, _)| !id.is_empty() && label == name)
        {
            *group_tab = index;
        }
        filter.group.clear();
    }
}

/// 周台账顶部的组别标签条：样式与路线图类别标签一致（选中描边 + 底部强调线）。
fn group_tabs(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    tabs: &[(String, String, usize)],
    group_tab: &mut usize,
    week_now: &str,
    archived: bool,
    pending_modal: &mut Option<Modal>,
) {
    egui::ScrollArea::horizontal()
        .id_salt("weekly_group_tabs")
        .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (gi, (group_id, name, count)) in tabs.iter().enumerate() {
                    let selected = *group_tab == gi;
                    let label = format!("{}  {}", name, count);
                    let text_color = if selected {
                        theme::text()
                    } else {
                        theme::text_muted()
                    };
                    let font = egui::FontId::proportional(13.0);
                    let galley = ui.painter().layout_no_wrap(label.clone(), font, text_color);
                    let size = egui::vec2(galley.size().x + 28.0, 32.0);
                    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                    let bg = if selected {
                        theme::surface_sunk()
                    } else {
                        theme::surface()
                    };
                    ui.painter().rect_filled(rect, 4.0, bg);
                    ui.painter().rect_stroke(
                        rect,
                        4.0,
                        egui::Stroke::new(
                            1.0,
                            if selected {
                                theme::accent()
                            } else {
                                theme::border()
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().galley(
                        egui::pos2(
                            rect.center().x - galley.size().x / 2.0,
                            rect.center().y - galley.size().y / 2.0,
                        ),
                        galley,
                        text_color,
                    );
                    if selected {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                egui::pos2(rect.left() + 6.0, rect.bottom() - 3.0),
                                egui::vec2(rect.width() - 12.0, 3.0),
                            ),
                            1.0,
                            theme::accent(),
                        );
                    }
                    let resp = if !group_id.is_empty() && !archived {
                        resp.on_hover_text(format!(
                            "{}（{} 项任务）\n双击重命名，右键更多操作",
                            name, count
                        ))
                    } else {
                        resp.on_hover_text(format!("{}（{} 项任务）", name, count))
                    };
                    if resp.clicked() {
                        *group_tab = gi;
                    }
                    if !archived && !group_id.is_empty() {
                        let editing = doc.groups.iter().position(|group| group.id == *group_id);
                        if resp.double_clicked()
                            && let Some(editing) = editing
                        {
                            *group_tab = gi;
                            *pending_modal = Some(Modal::WeeklyGroup {
                                editing: Some(editing),
                                name: name.clone(),
                            });
                        }
                        egui::Popup::context_menu(&resp).show(|ui| {
                            if ui.button("在此组新建任务").clicked() {
                                *group_tab = gi;
                                *pending_modal = Some(new_task_modal(doc, group_id, week_now));
                                ui.close();
                            }
                            if ui.button("重命名组别…").clicked() {
                                *group_tab = gi;
                                if let Some(editing) = editing {
                                    *pending_modal = Some(Modal::WeeklyGroup {
                                        editing: Some(editing),
                                        name: name.clone(),
                                    });
                                }
                                ui.close();
                            }
                            if ui.button("管理组别…").clicked() {
                                *pending_modal = Some(Modal::WeeklyGroup {
                                    editing: None,
                                    name: String::new(),
                                });
                                ui.close();
                            }
                            if editing.is_some()
                                && !doc.tasks.iter().any(|task| task.group_id == *group_id)
                                && ui
                                    .add(theme::menu_danger_item(theme::Icon::Trash, "删除空组别…"))
                                    .clicked()
                            {
                                *pending_modal = Some(Modal::ConfirmDelete {
                                    target: DeleteTarget::WeeklyGroup {
                                        index: editing.unwrap_or_default(),
                                    },
                                });
                                ui.close();
                            }
                        });
                    }
                }
            });
        });
    ui.separator();
}

/// 界面上的状态色取主题语义色（导出 Excel 时才用样表固定三色）。
fn status_color(status: WeekStatus) -> egui::Color32 {
    match status {
        WeekStatus::Normal => theme::success(),
        WeekStatus::Watch => theme::warn(),
        WeekStatus::Lag => theme::danger(),
        WeekStatus::None => theme::text_muted(),
    }
}

fn stats(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    status_filter: &mut String,
    wrap: &mut bool,
    group_tab: Option<&str>,
) {
    let mut counts = [0usize; 4];
    let entries_now: HashMap<&str, &crate::work_plan::WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| entry.week_start == week_now)
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect();
    for task in &doc.tasks {
        if task.archived {
            continue;
        }
        if let Some(selected) = group_tab
            && task_group_id(doc, task) != selected
        {
            continue;
        }
        let status = entries_now
            .get(task.id.as_str())
            .map(|e| e.status)
            .unwrap_or(WeekStatus::None);
        if let Some(i) = WeekStatus::ALL.iter().position(|s| *s == status) {
            counts[i] += 1;
        }
    }
    ui.horizontal_wrapped(|ui| {
        let scope = if let Some(selected) = group_tab {
            let name = doc
                .groups
                .iter()
                .find(|group| group.id == selected)
                .map(|group| group.name.trim())
                .filter(|name| !name.is_empty())
                .unwrap_or("未分组");
            let count = doc
                .tasks
                .iter()
                .filter(|task| !task.archived && task_group_id(doc, task) == selected)
                .count();
            format!(
                "{} · {} 项任务 · {} 周",
                name,
                count,
                doc.used_weeks().len()
            )
        } else {
            format!(
                "{} 项任务 · {} 个组 · {} 周",
                doc.tasks.len(),
                doc.groups.len(),
                doc.used_weeks().len()
            )
        };
        ui.weak(scope);
        ui.separator();
        for (index, status) in WeekStatus::ALL.iter().enumerate() {
            if index == 0 {
                continue;
            }
            if counts[index] == 0 {
                continue;
            }
            ui.colored_label(status_color(*status), "●");
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(format!("{} {}", status.label(), counts[index]))
                            .size(12.0),
                    )
                    .fill(status_bg(*status)),
                )
                .clicked()
            {
                if *status_filter == status.label() {
                    status_filter.clear();
                } else {
                    *status_filter = status.label().to_string();
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            theme::segmented(ui, |ui| {
                if ui.selectable_label(!*wrap, "截断").clicked() {
                    *wrap = false;
                }
                if ui.selectable_label(*wrap, "换行").clicked() {
                    *wrap = true;
                }
            });
            ui.add_space(6.0);
            ui.weak("双击编辑 · 右键更多");
        });
    });
    ui.add_space(4.0);
}

fn week_status_matches(status: WeekStatus, filter: &str) -> bool {
    filter.is_empty() || status.label() == filter
}

fn status_bg(status: WeekStatus) -> egui::Color32 {
    match status {
        WeekStatus::Normal => theme::success_soft(),
        WeekStatus::Watch => theme::warn_soft(),
        WeekStatus::Lag => theme::danger_soft(),
        WeekStatus::None => theme::surface_sunk(),
    }
}

fn status_badge_cell(ui: &mut egui::Ui, rect: egui::Rect, status: WeekStatus) {
    let color = status_color(status);
    ui.painter().circle_filled(
        egui::pos2(rect.center().x - 4.0, rect.center().y),
        4.0,
        color,
    );
}

#[allow(clippy::too_many_arguments)]
fn week_table(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    filter: &WeeklyFilter,
    status_filter: &str,
    archived: bool,
    wrap: bool,
    group_tab: Option<&str>,
    pending_modal: &mut Option<Modal>,
) {
    let avail_w = (ui.available_width() - 16.0).max(300.0);
    let scaled = grid::scaled_cols_min(&WEEK_COLS, avail_w, &WEEK_MIN_COLS);
    let widths: Vec<f32> = scaled.iter().map(|c| c.width).collect();
    let total_w: f32 = widths.iter().sum();
    let needs_hscroll = total_w > avail_w + 0.5;
    let next_week = shift_week_start(week_now, 7);
    let prev_week = shift_week_start(week_now, -7);
    let scrollbar_room = if needs_hscroll { 12.0 } else { 0.0 };
    let avail_h = (ui.available_height() - HEADER_H - 8.0 - scrollbar_room).max(120.0);
    let entry_now: HashMap<&str, &crate::work_plan::WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| entry.week_start == week_now)
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect();
    let entry_next: HashMap<&str, &crate::work_plan::WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| entry.week_start == next_week)
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect();
    let entry_prev: HashMap<&str, &crate::work_plan::WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| entry.week_start == prev_week)
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect();
    let mut groups: Vec<(String, String, Vec<usize>)> = doc
        .groups
        .iter()
        .map(|g| (g.id.clone(), g.name.clone(), Vec::new()))
        .collect();
    for (index, task) in doc.tasks.iter().enumerate() {
        if task.archived || !filter.matches(doc, task) {
            continue;
        }
        if let Some(selected) = group_tab
            && task_group_id(doc, task) != selected
        {
            continue;
        }
        let status = entry_now
            .get(task.id.as_str())
            .map(|e| e.status)
            .unwrap_or(WeekStatus::None);
        if !week_status_matches(status, status_filter) {
            continue;
        }
        if let Some(slot) = groups.iter_mut().find(|(id, _, _)| *id == task.group_id) {
            slot.2.push(index);
        } else if let Some(slot) = groups.iter_mut().find(|(id, _, _)| id.is_empty()) {
            // 多个未知组别合并到同一个「未分组」，不再每个幽灵 id 建一条分组带。
            slot.2.push(index);
        } else {
            groups.push((String::new(), "未分组".into(), vec![index]));
        }
    }
    let filter_active = !filter.is_empty() || !status_filter.is_empty();
    egui::ScrollArea::horizontal()
        .id_salt("week_table_h")
        .scroll_bar_visibility(if needs_hscroll {
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
        } else {
            egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden
        })
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_width(total_w);
            grid::header_row(ui, &scaled, HEADER_H);
            egui::ScrollArea::vertical()
                .id_salt("week_table_v")
                .scroll([false, true])
                .max_height(avail_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(total_w);
                    ui.set_min_width(total_w);
                    let mut row_index = 0usize;
                    for (group_id, group_name, indices) in &groups {
                        if indices.is_empty() && (filter_active || group_tab.is_some()) {
                            continue;
                        }
                        // 组别已由顶部标签筛选时，表格内不再重复占一整行的分组带。
                        if group_tab.is_none() {
                            let (band, _) = ui.allocate_exact_size(
                                egui::vec2(total_w, 30.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(band, 0.0, theme::surface_sunk());
                            grid::text_cell(
                                ui,
                                band,
                                &format!("{group_name}（{} 项任务）", indices.len()),
                                false,
                                true,
                                theme::text(),
                            );
                            if !archived && !group_id.is_empty() {
                                let band_resp = ui.interact(
                                    band,
                                    egui::Id::unique(("week_group_band", group_id)),
                                    egui::Sense::click(),
                                );
                                egui::Popup::context_menu(&band_resp).show(|ui| {
                                    if ui.button("在此组新建任务").clicked() {
                                        *pending_modal =
                                            Some(new_task_modal(doc, group_id, week_now));
                                        ui.close();
                                    }
                                });
                            }
                            grid::line(
                                ui,
                                band.left(),
                                band.bottom(),
                                band.right(),
                                band.bottom(),
                                theme::border(),
                            );
                        }
                        for &ti in indices {
                            let task = &doc.tasks[ti];
                            let empty_entry = crate::work_plan::WeekEntry::default();
                            let entry = entry_now
                                .get(task.id.as_str())
                                .copied()
                                .unwrap_or(&empty_entry);
                            let next_plan = entry_next
                                .get(task.id.as_str())
                                .map(|e| e.plan.as_str())
                                .unwrap_or("");
                            let prev_plan = entry_prev
                                .get(task.id.as_str())
                                .map(|e| e.plan.as_str())
                                .unwrap_or("");
                            let owners = task.owners.join("、");
                            let values = [
                                task.code.trim().to_string(),
                                task.name.trim().to_string(),
                                entry.plan.clone(),
                                owners.clone(),
                                entry.exec.clone(),
                                next_plan.to_string(),
                            ];
                            let row_h = if wrap {
                                values.iter().enumerate().fold(grid::ROW_H, |acc, (ci, v)| {
                                    let needed = if ci == 1 {
                                        grid::measure_height_bold(
                                            ui,
                                            v,
                                            widths[ci],
                                            true,
                                            grid::ROW_H,
                                        )
                                    } else {
                                        grid::measure_height(ui, v, widths[ci], true, grid::ROW_H)
                                    };
                                    acc.max(needed)
                                })
                            } else {
                                grid::ROW_H
                            };
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(total_w, row_h),
                                egui::Sense::hover(),
                            );
                            grid::row_background(ui, rect, row_index % 2 == 1, false);
                            let xs = grid::column_x(&widths, rect.left());
                            for (ci, value) in values.iter().enumerate() {
                                let cell_rect = egui::Rect::from_min_size(
                                    egui::pos2(xs[ci], rect.top()),
                                    egui::vec2(xs[ci + 1] - xs[ci], row_h),
                                );
                                grid::text_cell_mode(
                                    ui,
                                    cell_rect,
                                    value,
                                    WEEK_COLS[ci].center,
                                    ci == 1,
                                    theme::text(),
                                    wrap,
                                );
                            }
                            let status_rect = egui::Rect::from_min_size(
                                egui::pos2(xs[6], rect.top()),
                                egui::vec2(xs[7] - xs[6], row_h),
                            );
                            status_badge_cell(ui, status_rect, entry.status);
                            grid::line(
                                ui,
                                rect.left(),
                                rect.bottom(),
                                rect.right(),
                                rect.bottom(),
                                theme::border(),
                            );
                            for x in &xs[1..xs.len() - 1] {
                                grid::line(ui, *x, rect.top(), *x, rect.bottom(), theme::border());
                            }
                            let row_resp = ui.interact(
                                rect,
                                egui::Id::unique(("week_row", task.id.as_str(), row_index)),
                                egui::Sense::click(),
                            );
                            if !prev_plan.trim().is_empty() {
                                row_resp
                                    .clone()
                                    .on_hover_text(format!("上周计划：{prev_plan}"));
                            }
                            if !archived && row_resp.double_clicked() {
                                *pending_modal =
                                    Some(edit_modal(ti, task, week_now, entry, next_plan));
                            }
                            if !archived {
                                egui::Popup::context_menu(&row_resp).show(|ui| {
                                    if ui.button("编辑本周").clicked() {
                                        *pending_modal =
                                            Some(edit_modal(ti, task, week_now, entry, next_plan));
                                        ui.close();
                                    }
                                    if ui.button("在组内新建任务").clicked() {
                                        *pending_modal =
                                            Some(new_task_modal(doc, &task.group_id, week_now));
                                        ui.close();
                                    }
                                    if ui.button("复制为新任务（本周）…").clicked() {
                                        *pending_modal = Some(duplicate_task_modal(
                                            doc, task, week_now, entry, next_plan,
                                        ));
                                        ui.close();
                                    }
                                    if ui
                                        .add(theme::menu_danger_item(
                                            theme::Icon::Trash,
                                            "删除任务…",
                                        ))
                                        .clicked()
                                    {
                                        *pending_modal = Some(Modal::ConfirmDelete {
                                            target: DeleteTarget::WeeklyTask { index: ti },
                                        });
                                        ui.close();
                                    }
                                });
                            }
                            row_index += 1;
                        }
                    }
                    if groups.iter().all(|(_, _, tasks)| tasks.is_empty()) {
                        ui.weak(if filter_active {
                            "当前筛选条件下没有任务。"
                        } else if group_tab.is_some() {
                            "当前组别还没有任务。点上方「＋任务」新建。"
                        } else {
                            "还没有任务。右键组别名或点上方「＋任务」新建。"
                        });
                    }
                });
        });
}

fn edit_modal(
    ti: usize,
    task: &crate::work_plan::WeekTask,
    week_now: &str,
    entry: &crate::work_plan::WeekEntry,
    next_plan: &str,
) -> Modal {
    Modal::WeekTask {
        editing: Some(ti),
        task: task.clone(),
        week: week_now.to_string(),
        plan: entry.plan.clone(),
        exec: entry.exec.clone(),
        next_plan: next_plan.to_string(),
        status: entry.status,
    }
}

#[allow(clippy::too_many_arguments)]
fn matrix_table(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    filter: &WeeklyFilter,
    archived: bool,
    wrap: bool,
    group_tab: Option<&str>,
    pending_modal: &mut Option<Modal>,
) {
    let mut weeks = doc.used_weeks();
    if !weeks.contains(&week_now.to_string()) {
        weeks.push(week_now.to_string());
    }
    weeks.sort();
    weeks.dedup();
    weeks.retain(|week_start| week::week_bounds(week_start).is_some());
    if weeks.is_empty() {
        ui.weak("还没有填报过的周。");
        return;
    }
    let next_weeks: Vec<String> = weeks
        .iter()
        .map(|week_start| shift_week_start(week_start, 7))
        .collect();
    let entry_index: HashMap<(&str, &str), &crate::work_plan::WeekEntry> = doc
        .entries
        .iter()
        .map(|entry| ((entry.task_id.as_str(), entry.week_start.as_str()), entry))
        .collect();
    let task_positions: HashMap<&str, usize> = doc
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id.as_str(), index))
        .collect();
    let left_w: f32 = LEFT_MATRIX_COLS.iter().map(|c| c.width).sum();
    let total_w = left_w + MATRIX_WEEK_W * weeks.len() as f32;
    let header_top_h = 26.0;
    let header_h = header_top_h + 28.0;
    // 表头在横向滚动区内部；纵向滚动区只拿表头、间距和横向滚动条之后的剩余高度，
    // 不能再从 160px 的保底高度里倒扣一次表头，否则紧凑窗口第一行会被截掉半行。
    let avail_h = (ui.available_height() - header_h - 8.0 - 12.0).max(120.0);
    egui::ScrollArea::horizontal()
        .id_salt("week_matrix_h")
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(total_w);
                // 顶部两行表头：左固定列跨两行；月份带合并上方；周标签在下方。
                let (hrect, _) =
                    ui.allocate_exact_size(egui::vec2(total_w, header_h), egui::Sense::hover());
                ui.painter().rect_filled(hrect, 0.0, theme::surface_sunk());
                let left_xs = grid::column_x(
                    &LEFT_MATRIX_COLS.iter().map(|c| c.width).collect::<Vec<_>>(),
                    hrect.left(),
                );
                for (ci, col) in LEFT_MATRIX_COLS.iter().enumerate() {
                    let cell_rect = egui::Rect::from_min_max(
                        egui::pos2(left_xs[ci], hrect.top()),
                        egui::pos2(left_xs[ci + 1], hrect.bottom()),
                    );
                    grid::text_cell(ui, cell_rect, col.title, true, true, theme::text());
                    grid::line(
                        ui,
                        left_xs[ci + 1],
                        hrect.top(),
                        left_xs[ci + 1],
                        hrect.bottom(),
                        theme::border(),
                    );
                }
                // 月份带按周列的实际日期。
                let mut col_i = 0usize;
                while col_i < weeks.len() {
                    let Some((monday, _)) = week::week_bounds(&weeks[col_i]) else {
                        col_i += 1;
                        continue;
                    };
                    let (year, month) = (monday.year(), monday.month());
                    let mut end = col_i;
                    while end + 1 < weeks.len() {
                        if let Some((next_monday, _)) = week::week_bounds(&weeks[end + 1])
                            && (next_monday.year(), next_monday.month()) != (year, month)
                        {
                            break;
                        }
                        end += 1;
                    }
                    let start_x = hrect.left() + left_w + col_i as f32 * MATRIX_WEEK_W;
                    let end_x = hrect.left() + left_w + (end + 1) as f32 * MATRIX_WEEK_W;
                    let band_rect = egui::Rect::from_min_max(
                        egui::pos2(start_x, hrect.top()),
                        egui::pos2(end_x, hrect.top() + header_top_h),
                    );
                    grid::text_cell(
                        ui,
                        band_rect,
                        &format!("{month}月"),
                        true,
                        true,
                        theme::text(),
                    );
                    grid::line(
                        ui,
                        end_x,
                        hrect.top(),
                        end_x,
                        hrect.bottom(),
                        theme::border(),
                    );
                    for (i, week_start) in
                        weeks.iter().enumerate().skip(col_i).take(end - col_i + 1)
                    {
                        let wx = hrect.left() + left_w + i as f32 * MATRIX_WEEK_W;
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(wx, hrect.top() + header_top_h),
                            egui::vec2(MATRIX_WEEK_W, header_h - header_top_h),
                        );
                        if *week_start == week_now {
                            ui.painter().rect_filled(rect, 0.0, theme::surface_active());
                        }
                        let label = week::week_short_label(week_start);
                        grid::text_cell(ui, rect, &label, true, false, theme::text());
                        // 周列竖线只从第二行表头开始：月份带跨周合并，不被周列竖线切开。
                        grid::line(
                            ui,
                            wx,
                            hrect.top() + header_top_h,
                            wx,
                            hrect.bottom(),
                            theme::border(),
                        );
                    }
                    col_i = end + 1;
                }
                // 第二行表头分隔线只画在周列区域：左侧六列表头纵向跨两行合并。
                grid::line(
                    ui,
                    hrect.left() + left_w,
                    hrect.top() + header_top_h,
                    hrect.right(),
                    hrect.top() + header_top_h,
                    theme::border(),
                );
                grid::line(
                    ui,
                    hrect.left(),
                    hrect.bottom(),
                    hrect.right(),
                    hrect.bottom(),
                    theme::border(),
                );

                egui::ScrollArea::vertical()
                    .id_salt("week_matrix_v")
                    .max_height(avail_h)
                    .show(ui, |ui| {
                        ui.set_width(total_w);
                        ui.set_min_width(total_w);
                        for (_group_id, _group_name, tasks_in_group) in
                            doc_groups(doc, filter, group_tab)
                        {
                            let task_heights: Vec<(f32, f32)> = tasks_in_group
                                .iter()
                                .map(|task| {
                                    matrix_task_heights(ui, task, &weeks, &entry_index, wrap)
                                })
                                .collect();
                            let group_h: f32 = task_heights
                                .iter()
                                .map(|(plan_h, exec_h)| plan_h + exec_h)
                                .sum();
                            if group_h <= 0.0 {
                                continue;
                            }
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(total_w, group_h),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(rect, 0.0, theme::surface());
                            let mut task_index_in_doc = 0usize;
                            let mut y = rect.top();
                            for (task, (plan_h, exec_h)) in
                                tasks_in_group.iter().zip(task_heights.iter().copied())
                            {
                                // 找到在 doc.tasks 的真实下标（编辑弹窗需要）。
                                let real_ti = task_positions
                                    .get(task.id.as_str())
                                    .copied()
                                    .unwrap_or(task_index_in_doc);
                                task_index_in_doc = real_ti + 1;
                                let pair_h = plan_h + exec_h;
                                for (col_i, text) in [
                                    (0usize, task.code.trim()),
                                    (1, task.name.trim()),
                                    (2, task.source.trim()),
                                    (3, task.owners.join("、").as_str()),
                                ] {
                                    let cell_rect = egui::Rect::from_min_max(
                                        egui::pos2(left_xs[col_i], y),
                                        egui::pos2(left_xs[col_i + 1], y + pair_h),
                                    );
                                    grid::text_cell_mode(
                                        ui,
                                        cell_rect,
                                        text,
                                        LEFT_MATRIX_COLS[col_i].center,
                                        col_i == 1,
                                        theme::text(),
                                        wrap,
                                    );
                                }
                                for (offset, label, row_h) in
                                    [(0usize, "计划", plan_h), (1, "执行", exec_h)]
                                {
                                    let ry = y + if offset == 0 { 0.0 } else { plan_h };
                                    let cell_rect = egui::Rect::from_min_max(
                                        egui::pos2(left_xs[4], ry),
                                        egui::pos2(left_xs[5], ry + row_h),
                                    );
                                    grid::text_cell(
                                        ui,
                                        cell_rect,
                                        label,
                                        true,
                                        false,
                                        theme::text(),
                                    );
                                    grid::line(
                                        ui,
                                        left_xs[4],
                                        ry + row_h,
                                        left_xs[5],
                                        ry + row_h,
                                        theme::border(),
                                    );
                                }
                                grid::line(
                                    ui,
                                    left_xs[5],
                                    y,
                                    left_xs[5],
                                    y + pair_h,
                                    theme::border(),
                                );
                                for x in &left_xs[1..5] {
                                    grid::line(ui, *x, y, *x, y + pair_h, theme::border());
                                }
                                let empty_entry = crate::work_plan::WeekEntry::default();
                                for (offset, is_plan, row_h) in
                                    [(0usize, true, plan_h), (1, false, exec_h)]
                                {
                                    let ry = y + if offset == 0 { 0.0 } else { plan_h };
                                    for (wi, week_start) in weeks.iter().enumerate() {
                                        let wx = rect.left() + left_w + wi as f32 * MATRIX_WEEK_W;
                                        let cell_rect = egui::Rect::from_min_size(
                                            egui::pos2(wx, ry),
                                            egui::vec2(MATRIX_WEEK_W, row_h),
                                        );
                                        let entry = entry_index
                                            .get(&(task.id.as_str(), week_start.as_str()))
                                            .copied()
                                            .unwrap_or(&empty_entry);
                                        let next_plan = entry_index
                                            .get(&(task.id.as_str(), next_weeks[wi].as_str()))
                                            .map(|e| e.plan.as_str())
                                            .unwrap_or("");
                                        let status = entry.status;
                                        ui.painter().rect_filled(cell_rect, 0.0, status_bg(status));
                                        let text = if is_plan {
                                            entry.plan.as_str()
                                        } else {
                                            entry.exec.as_str()
                                        };
                                        grid::text_cell_mode(
                                            ui,
                                            cell_rect,
                                            text,
                                            false,
                                            false,
                                            theme::text(),
                                            wrap,
                                        );
                                        let cell_resp = ui.interact(
                                            cell_rect,
                                            egui::Id::unique((
                                                "week_matrix_cell",
                                                task.id.as_str(),
                                                week_start.as_str(),
                                                is_plan,
                                            )),
                                            egui::Sense::click(),
                                        );
                                        if !archived && cell_resp.double_clicked() {
                                            *pending_modal = Some(edit_modal(
                                                real_ti, task, week_start, entry, next_plan,
                                            ));
                                        }
                                        if !archived {
                                            egui::Popup::context_menu(&cell_resp).show(|ui| {
                                                if ui.button("编辑这一周").clicked() {
                                                    *pending_modal = Some(edit_modal(
                                                        real_ti, task, week_start, entry, next_plan,
                                                    ));
                                                    ui.close();
                                                }
                                                if ui.button("复制为新任务（本周）…").clicked()
                                                {
                                                    *pending_modal = Some(duplicate_task_modal(
                                                        doc, task, week_start, entry, next_plan,
                                                    ));
                                                    ui.close();
                                                }
                                                if ui
                                                    .add(theme::menu_danger_item(
                                                        theme::Icon::Trash,
                                                        "删除任务…",
                                                    ))
                                                    .clicked()
                                                {
                                                    *pending_modal = Some(Modal::ConfirmDelete {
                                                        target: DeleteTarget::WeeklyTask {
                                                            index: real_ti,
                                                        },
                                                    });
                                                    ui.close();
                                                }
                                            });
                                        }
                                        grid::line(ui, wx, ry, wx, ry + row_h, theme::border());
                                    }
                                    // 计划/执行分界只画在右侧周列，左五列保持纵向合并。
                                    grid::line(
                                        ui,
                                        rect.left() + left_w,
                                        ry + row_h,
                                        rect.right(),
                                        ry + row_h,
                                        theme::border(),
                                    );
                                }
                                // 没有单独的组别列，任务分隔线从表格左缘开始。
                                grid::line(
                                    ui,
                                    rect.left(),
                                    y + pair_h,
                                    rect.right(),
                                    y + pair_h,
                                    theme::border(),
                                );
                                y += pair_h;
                            }
                            grid::line(
                                ui,
                                rect.left(),
                                rect.bottom(),
                                rect.right(),
                                rect.bottom(),
                                theme::border(),
                            );
                        }
                    });
            });
        });
}

/// 周矩阵中一项任务的「计划行 / 执行行」高度。换行模式下逐格实测，再把左侧
/// 编号、任务名称、来源、责任人的需要高度补进合计行高，保证合并列不被截断。
fn matrix_task_heights(
    ui: &egui::Ui,
    task: &crate::work_plan::WeekTask,
    weeks: &[String],
    entry_index: &HashMap<(&str, &str), &crate::work_plan::WeekEntry>,
    wrap: bool,
) -> (f32, f32) {
    let mut plan_h = MATRIX_ROW_H;
    let mut exec_h = MATRIX_ROW_H;
    if !wrap {
        return (plan_h, exec_h);
    }
    for week_start in weeks {
        let entry = entry_index
            .get(&(task.id.as_str(), week_start.as_str()))
            .copied();
        plan_h = plan_h.max(grid::measure_height(
            ui,
            entry.map(|entry| entry.plan.as_str()).unwrap_or(""),
            MATRIX_WEEK_W,
            true,
            MATRIX_ROW_H,
        ));
        exec_h = exec_h.max(grid::measure_height(
            ui,
            entry.map(|entry| entry.exec.as_str()).unwrap_or(""),
            MATRIX_WEEK_W,
            true,
            MATRIX_ROW_H,
        ));
    }
    let left_h = [
        grid::measure_height_bold(ui, task.code.trim(), LEFT_MATRIX_COLS[0].width, true, 0.0),
        grid::measure_height_bold(ui, task.name.trim(), LEFT_MATRIX_COLS[1].width, true, 0.0),
        grid::measure_height(ui, task.source.trim(), LEFT_MATRIX_COLS[2].width, true, 0.0),
        grid::measure_height(
            ui,
            &task.owners.join("、"),
            LEFT_MATRIX_COLS[3].width,
            true,
            0.0,
        ),
    ]
    .into_iter()
    .fold(0.0, f32::max);
    let pair_h = plan_h + exec_h;
    if left_h > pair_h {
        exec_h += left_h - pair_h;
    }
    (plan_h, exec_h)
}

fn doc_groups<'a>(
    doc: &'a WeeklyDoc,
    filter: &WeeklyFilter,
    group_tab: Option<&str>,
) -> Vec<(String, String, Vec<&'a crate::work_plan::WeekTask>)> {
    let mut groups: Vec<(String, String, Vec<&crate::work_plan::WeekTask>)> = doc
        .groups
        .iter()
        .map(|g| (g.id.clone(), g.name.clone(), Vec::new()))
        .collect();
    for task in &doc.tasks {
        if task.archived || !filter.matches(doc, task) {
            continue;
        }
        if let Some(selected) = group_tab
            && task_group_id(doc, task) != selected
        {
            continue;
        }
        if let Some(slot) = groups.iter_mut().find(|(id, _, _)| *id == task.group_id) {
            slot.2.push(task);
        } else if let Some(slot) = groups.iter_mut().find(|(id, _, _)| id.is_empty()) {
            slot.2.push(task);
        } else {
            groups.push((String::new(), "未分组".into(), vec![task]));
        }
    }
    groups
}

#[allow(clippy::too_many_arguments)]
fn timeline_table(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    filter: &WeeklyFilter,
    archived: bool,
    timeline_task: &mut Option<String>,
    next_week: &mut Option<String>,
    next_view: &mut Option<WeeklyView>,
    wrap: bool,
    pending_modal: &mut Option<Modal>,
) {
    let candidates: Vec<&crate::work_plan::WeekTask> = doc
        .tasks
        .iter()
        .filter(|task| !task.archived && filter.matches(doc, task))
        .collect();
    if candidates.is_empty() {
        ui.weak("没有符合条件的任务。");
        return;
    }
    let selected = timeline_task
        .clone()
        .filter(|id| candidates.iter().any(|task| task.id == *id))
        .unwrap_or_else(|| candidates[0].id.clone());
    *timeline_task = Some(selected.clone());
    let Some(task) = candidates.iter().find(|t| t.id == selected).copied() else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.weak("任务");
        egui::ComboBox::from_id_salt("timeline_task_pick")
            .selected_text(format!("{} {}", task.code.trim(), task.name.trim()))
            .width(320.0)
            .show_ui(ui, |ui| {
                for item in &candidates {
                    if ui
                        .selectable_label(
                            selected == item.id,
                            format!("{} {}", item.code.trim(), item.name.trim()),
                        )
                        .clicked()
                    {
                        *timeline_task = Some(item.id.clone());
                    }
                }
            });
    });
    ui.add(
        egui::Label::new(
            egui::RichText::new(format!(
                "{} · {}",
                doc.group_name(&task.group_id),
                task.source.trim()
            ))
            .weak(),
        )
        .wrap_mode(egui::TextWrapMode::Wrap),
    );
    let entry_map: HashMap<&str, &crate::work_plan::WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| entry.task_id == task.id)
        .map(|entry| (entry.week_start.as_str(), entry))
        .collect();
    let mut weeks: Vec<String> = entry_map
        .iter()
        .filter(|(_, entry)| !entry.is_empty())
        .map(|(week_start, _)| (*week_start).to_string())
        .collect();
    weeks.sort();
    weeks.dedup();
    let task_ti = doc.tasks.iter().position(|t| t.id == task.id).unwrap_or(0);
    ui.add_space(4.0);
    let avail_w = (ui.available_width() - 16.0).max(300.0);
    let scaled = grid::scaled_cols_min(&TIMELINE_COLS, avail_w, &TIMELINE_MIN_COLS);
    let widths: Vec<f32> = scaled.iter().map(|c| c.width).collect();
    let total_w: f32 = widths.iter().sum();
    let needs_hscroll = total_w > avail_w + 0.5;
    let scrollbar_room = if needs_hscroll { 12.0 } else { 0.0 };
    let avail_h = (ui.available_height() - HEADER_H - 50.0 - scrollbar_room).max(120.0);
    egui::ScrollArea::horizontal()
        .id_salt("timeline_h")
        .scroll_bar_visibility(if needs_hscroll {
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
        } else {
            egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden
        })
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_width(total_w);
            grid::header_row(ui, &scaled, HEADER_H);
            egui::ScrollArea::vertical()
                .id_salt("timeline_v")
                .scroll([false, true])
                .max_height(avail_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(total_w);
                    ui.set_min_width(total_w);
                    if weeks.is_empty() {
                        ui.weak("这项任务还没有周填报记录。");
                    }
                    for (row_index, week_start) in weeks.iter().enumerate() {
                        let empty_entry = crate::work_plan::WeekEntry::default();
                        let entry = entry_map
                            .get(week_start.as_str())
                            .copied()
                            .unwrap_or(&empty_entry);
                        let next_key = shift_week_start(week_start, 7);
                        let next_plan = entry_map
                            .get(next_key.as_str())
                            .map(|e| e.plan.as_str())
                            .unwrap_or("");
                        let values = [
                            week::week_short_label(week_start),
                            entry.plan.clone(),
                            entry.exec.clone(),
                            next_plan.to_string(),
                        ];
                        let row_h = if wrap {
                            values.iter().enumerate().fold(grid::ROW_H, |acc, (ci, v)| {
                                let needed = if ci == 0 {
                                    grid::measure_height_bold(ui, v, widths[ci], true, grid::ROW_H)
                                } else {
                                    grid::measure_height(ui, v, widths[ci], true, grid::ROW_H)
                                };
                                acc.max(needed)
                            })
                        } else {
                            grid::ROW_H
                        };
                        let (rect, _) = ui
                            .allocate_exact_size(egui::vec2(total_w, row_h), egui::Sense::hover());
                        grid::row_background(ui, rect, row_index % 2 == 1, false);
                        let xs = grid::column_x(&widths, rect.left());
                        for (ci, value) in values.iter().enumerate() {
                            let cell_rect = egui::Rect::from_min_size(
                                egui::pos2(xs[ci], rect.top()),
                                egui::vec2(xs[ci + 1] - xs[ci], row_h),
                            );
                            grid::text_cell_mode(
                                ui,
                                cell_rect,
                                value,
                                false,
                                ci == 0,
                                theme::text(),
                                wrap,
                            );
                        }
                        status_badge_cell(
                            ui,
                            egui::Rect::from_min_size(
                                egui::pos2(xs[4], rect.top()),
                                egui::vec2(xs[5] - xs[4], row_h),
                            ),
                            entry.status,
                        );
                        grid::line(
                            ui,
                            rect.left(),
                            rect.bottom(),
                            rect.right(),
                            rect.bottom(),
                            theme::border(),
                        );
                        for x in &xs[1..xs.len() - 1] {
                            grid::line(ui, *x, rect.top(), *x, rect.bottom(), theme::border());
                        }
                        let row_resp = ui.interact(
                            rect,
                            egui::Id::unique(("timeline_row", task.id.as_str(), row_index)),
                            egui::Sense::click(),
                        );
                        if !archived && row_resp.double_clicked() {
                            *pending_modal =
                                Some(edit_modal(task_ti, task, week_start, entry, next_plan));
                        }
                        egui::Popup::context_menu(&row_resp).show(|ui| {
                            if !archived && ui.button("编辑这一周").clicked() {
                                *pending_modal =
                                    Some(edit_modal(task_ti, task, week_start, entry, next_plan));
                                ui.close();
                            }
                            if !archived && ui.button("复制为新任务（本周）…").clicked()
                            {
                                *pending_modal = Some(duplicate_task_modal(
                                    doc, task, week_start, entry, next_plan,
                                ));
                                ui.close();
                            }
                            if !archived
                                && ui
                                    .add(theme::menu_danger_item(theme::Icon::Trash, "删除任务…"))
                                    .clicked()
                            {
                                *pending_modal = Some(Modal::ConfirmDelete {
                                    target: DeleteTarget::WeeklyTask { index: task_ti },
                                });
                                ui.close();
                            }
                            if ui.button("转到这一周").clicked() {
                                *next_week = Some(week_start.clone());
                                *next_view = Some(WeeklyView::Week);
                                ui.close();
                            }
                        });
                    }
                });
        });
}

fn export_window(ui: &mut egui::Ui, tab: &mut PlanTab, state: &mut State) {
    let candidates = tab.export_candidates.clone();
    let mut confirm = false;
    let mut cancel = false;
    let ctx = ui.ctx().clone();
    let (_, dismissed) = floating_modal(
        &ctx,
        egui::Id::unique("weekly_export_modal"),
        "导出周矩阵报表",
        420.0,
        |ui| {
            ui.label("勾选要导出的周，标题期间与月份表头按实际日期自动生成：");
            egui::ScrollArea::vertical()
                .id_salt("weekly_export_weeks")
                .max_height(260.0)
                .show(ui, |ui| {
                    for item in &candidates {
                        let mut checked = tab.export_selected.contains(item);
                        if ui.checkbox(&mut checked, week::week_label(item)).changed() {
                            if checked {
                                tab.export_selected.insert(item.clone());
                            } else {
                                tab.export_selected.remove(item);
                            }
                        }
                    }
                });
            ui.horizontal(|ui| {
                if ui.small_button("全选").clicked() {
                    tab.export_selected = candidates.iter().cloned().collect();
                }
                if ui.small_button("全不选").clicked() {
                    tab.export_selected.clear();
                }
            });
            let choice = modal_buttons_with(
                ui,
                None,
                !tab.export_selected.is_empty(),
                theme::Icon::HardDriveDownload,
                "导出",
            );
            if choice == ModalChoice::Save {
                confirm = true;
            } else if choice == ModalChoice::Cancel {
                cancel = true;
            }
        },
    );
    if cancel || dismissed {
        tab.export_panel = false;
        return;
    }
    if confirm {
        let weeks: Vec<String> = candidates
            .iter()
            .filter(|w| tab.export_selected.contains(*w))
            .cloned()
            .collect();
        if let LoadedDoc::Weekly(doc) = &tab.doc {
            state.action = Some(Action::ExportWeekly {
                doc: doc.clone(),
                options: WeeklyExportOptions {
                    weeks,
                    filter: tab.weekly_filter.clone(),
                },
            });
            tab.export_panel = false;
        }
    }
}

fn handle_modal(
    ui: &mut egui::Ui,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    modal: Modal,
) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    match modal {
        Modal::Metadata { title, note } => metadata_modal(&ctx, store, tab, state, title, note),
        Modal::WeeklyGroup { editing, name } => group_modal(&ctx, store, tab, state, editing, name),
        Modal::WeekTask {
            editing,
            task,
            week,
            plan,
            exec,
            next_plan,
            status,
        } => task_modal(
            &ctx, store, tab, state, editing, task, week, plan, exec, next_plan, status,
        ),
        Modal::ConfirmDelete { target } => delete_confirm_modal(&ctx, store, tab, state, target),
        Modal::Versions {
            mut list,
            mut confirm,
        } => {
            if list.is_empty() {
                match store.versions(tab.manuscript_id) {
                    Ok(versions) => list = versions,
                    Err(error) => tab.modal_error = Some(format!("读取版本失败：{error:#}")),
                }
            }
            versions_modal(&ctx, store, tab, state, &list, &mut confirm)
        }
        other => {
            tab.modal = Some(other);
            None
        }
    }
}

fn save_and_reload(store: &mut Store, tab: &mut PlanTab, state: &mut State) -> Result<(), String> {
    let result = {
        let LoadedDoc::Weekly(doc) = &mut tab.doc else {
            return Err("文档类型不符".into());
        };
        store
            .save_weekly_with_comment(doc, "")
            .map_err(|error| format!("保存失败：{error:#}"))
    };
    let created = match result {
        Ok(created) => created,
        Err(message) => {
            // 保存失败时丢弃内存里的未保存改动，避免弹窗取消后页面仍显示半截修改。
            if let Err(reload_error) = tab.reload(store) {
                tab.error = Some(format!("保存失败后重新读取失败：{reload_error}"));
            }
            tab.modal_error = Some(message.clone());
            return Err(message);
        }
    };
    tab.reload(store)?;
    state.ok(if created {
        "已保存并提交新版本"
    } else {
        "已保存（内容无变化，未产生新版本）"
    });
    Ok(())
}

/// 删除前统一确认：任务会连带全部周填报，组别只有在没有任务时才允许删除。
fn delete_confirm_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    target: DeleteTarget,
) -> Option<Modal> {
    let (title, detail, can_delete) = {
        let LoadedDoc::Weekly(doc) = &tab.doc else {
            return None;
        };
        match &target {
            DeleteTarget::WeeklyGroup { index } => {
                let group = doc.groups.get(*index)?;
                let used = doc
                    .tasks
                    .iter()
                    .filter(|task| task.group_id == group.id)
                    .count();
                (
                    format!("组别「{}」", group.name.trim()),
                    if used == 0 {
                        "这个组别没有任务，会从台账中移除。".to_string()
                    } else {
                        format!(
                            "该组别仍有 {used} 项任务，不能删除。先把任务移到别的组或删除任务。"
                        )
                    },
                    used == 0,
                )
            }
            DeleteTarget::WeeklyTask { index } => {
                let task = doc.tasks.get(*index)?;
                let weeks = doc
                    .entries
                    .iter()
                    .filter(|entry| entry.task_id == task.id && !entry.is_empty())
                    .count();
                (
                    format!("周任务「{}」", task.name.trim()),
                    format!("该任务在所有周的 {weeks} 条填报记录会一并删除。"),
                    true,
                )
            }
            DeleteTarget::RoadmapCategory { .. }
            | DeleteTarget::RoadmapTask { .. }
            | DeleteTarget::RoadmapNode { .. } => return None,
        }
    };
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_delete_confirm", tab.manuscript_id)),
        "确认删除",
        460.0,
        |ui| {
            ui.colored_label(theme::warn(), format!("确定删除{title}？"));
            ui.add(egui::Label::new(detail).wrap_mode(egui::TextWrapMode::Wrap));
            ui.add_space(6.0);
            if can_delete {
                ui.weak("删除后会立即保存并提交新版本，可在「版本」中回退。");
            }
            modal_delete_buttons(ui, tab.modal_error.as_deref(), can_delete)
        },
    );
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Save && can_delete {
        let removed = {
            let LoadedDoc::Weekly(doc) = &mut tab.doc else {
                return None;
            };
            apply_delete_target(doc, &target)
        };
        if !removed {
            tab.modal_error = Some("待删除的内容已不存在，可能已被其他窗口删除。".into());
            return Some(Modal::ConfirmDelete { target });
        }
        if save_and_reload(store, tab, state).is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::ConfirmDelete { target });
    }
    Some(Modal::ConfirmDelete { target })
}

fn metadata_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    mut title: String,
    mut note: String,
) -> Option<Modal> {
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_meta_modal", tab.manuscript_id)),
        "编辑周工作计划元数据",
        480.0,
        |ui| {
            ui.label("标题");
            ui.add(egui::TextEdit::singleline(&mut title).desired_width(f32::INFINITY));
            ui.add_space(6.0);
            ui.label("备注");
            fixed_text_area(
                ui,
                ("week_meta_note", tab.manuscript_id),
                4,
                ui.available_width(),
                &mut note,
                "",
            );
            modal_buttons(ui, tab.modal_error.as_deref())
        },
    );
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Save {
        if title.trim().is_empty() {
            tab.modal_error = Some("标题不能为空".into());
            return Some(Modal::Metadata { title, note });
        }
        if let LoadedDoc::Weekly(doc) = &mut tab.doc {
            doc.title = title.trim().to_string();
            doc.note = note.clone();
        }
        if save_and_reload(store, tab, state).is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::Metadata { title, note });
    }
    Some(Modal::Metadata { title, note })
}

fn group_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    mut editing: Option<usize>,
    mut name: String,
) -> Option<Modal> {
    let mut delete: Option<usize> = None;
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_group_modal", tab.manuscript_id)),
        "管理组别",
        480.0,
        |ui| {
            ui.weak("组别用于周台账顶部的组别标签（按周表、周矩阵按组查看）；删除组别前需要先把它名下的任务改到别的组或删除。");
            ui.add_space(6.0);
            if let LoadedDoc::Weekly(doc) = &tab.doc {
                for (index, group) in doc.groups.iter().enumerate() {
                    let used = doc.tasks.iter().filter(|t| t.group_id == group.id).count();
                    egui::containers::Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(format!("{}.", index + 1));
                                ui.add(
                                    egui::Label::new(group.name.trim())
                                        .wrap_mode(egui::TextWrapMode::Wrap),
                                );
                                ui.weak(format!("{used} 项任务"));
                            });
                        },
                        |ui| {
                            if ui.small_button("改名").clicked() {
                                editing = Some(index);
                                name = group.name.clone();
                            }
                            if used == 0
                                && ui
                                    .add(
                                        theme::warning_icon_button(theme::Icon::Trash, "删除")
                                            .small(),
                                    )
                                    .clicked()
                            {
                                delete = Some(index);
                            }
                        },
                    );
                    ui.add_space(2.0);
                }
            }
            ui.add_space(6.0);
            ui.label(if editing.is_some() {
                "修改组别名"
            } else {
                "新增组别名"
            });
            ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
            modal_buttons(ui, tab.modal_error.as_deref())
        },
    );
    if let Some(index) = delete {
        tab.modal_error = None;
        return Some(Modal::ConfirmDelete {
            target: DeleteTarget::WeeklyGroup { index },
        });
    }
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Save {
        let Some(LoadedDoc::Weekly(doc)) = Some(&mut tab.doc) else {
            return None;
        };
        if name.trim().is_empty() {
            tab.modal_error = Some("组别名称不能为空".into());
            return Some(Modal::WeeklyGroup { editing, name });
        }
        let trimmed = name.trim();
        if doc
            .groups
            .iter()
            .enumerate()
            .any(|(index, g)| Some(index) != editing && g.name == trimmed)
        {
            tab.modal_error = Some("已有同名组别".into());
            return Some(Modal::WeeklyGroup { editing, name });
        }
        if let Some(index) = editing
            && index < doc.groups.len()
        {
            doc.groups[index].name = trimmed.to_string();
        } else {
            doc.groups.push(crate::work_plan::WeekGroup {
                id: uuid::Uuid::new_v4().to_string(),
                name: trimmed.to_string(),
            });
        }
        if save_and_reload(store, tab, state).is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::WeeklyGroup { editing, name });
    }
    Some(Modal::WeeklyGroup { editing, name })
}

#[allow(clippy::too_many_arguments)]
fn task_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    editing: Option<usize>,
    mut task: crate::work_plan::WeekTask,
    week: String,
    mut plan: String,
    mut exec: String,
    mut next_plan: String,
    mut status: WeekStatus,
) -> Option<Modal> {
    let mut delete = false;
    let mut remove_owner: Option<usize> = None;
    let groups: Vec<(String, String)> = match &tab.doc {
        LoadedDoc::Weekly(doc) => doc
            .groups
            .iter()
            .map(|g| (g.id.clone(), g.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let next_week = shift_week_start(&week, 7);
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_task_modal", tab.manuscript_id)),
        if editing.is_some() {
            "编辑任务与本周填报"
        } else {
            "新建任务"
        },
        780.0,
        |ui| {
            let body_height = modal_body_height(ctx, 464.0);
            egui::ScrollArea::vertical()
                .id_salt("week_task_modal_scroll")
                .scroll([false, true])
                .auto_shrink([false, false])
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        let spacing = ui.spacing().item_spacing.x;
                        let total = ui.available_width();
                        let group_width = (total * 0.28).clamp(112.0, 200.0);
                        let code_width = (total * 0.16).clamp(84.0, 120.0);
                        let source_width =
                            (total - group_width - code_width - spacing * 2.0).max(140.0);
                        ui.vertical(|ui| {
                            ui.set_width(group_width);
                            ui.label("组别");
                            let current = groups
                                .iter()
                                .find(|(id, _)| *id == task.group_id)
                                .map(|(_, name)| name.clone())
                                .unwrap_or_else(|| "未分组".into());
                            egui::ComboBox::from_id_salt((
                                "week_task_group_modal",
                                tab.manuscript_id,
                            ))
                            .selected_text(current)
                            .width(group_width)
                            .show_ui(ui, |ui| {
                                for (id, name) in &groups {
                                    if ui.selectable_label(task.group_id == *id, name).clicked() {
                                        task.group_id = id.clone();
                                    }
                                }
                            });
                        });
                        ui.vertical(|ui| {
                            ui.set_width(code_width);
                            ui.label("编号");
                            ui.add(
                                egui::TextEdit::singleline(&mut task.code)
                                    .desired_width(code_width),
                            );
                        });
                        ui.vertical(|ui| {
                            ui.set_width(source_width);
                            ui.label("任务来源");
                            ui.add(
                                egui::TextEdit::singleline(&mut task.source)
                                    .desired_width(source_width),
                            );
                        });
                    });
                    ui.add_space(6.0);
                    ui.label("任务名称");
                    fixed_text_area(
                        ui,
                        "week_task_name_field",
                        2,
                        ui.available_width(),
                        &mut task.name,
                        "",
                    );
                    ui.add_space(4.0);
                    ui.label("负责人（可多个）");
                    ui.horizontal_wrapped(|ui| {
                        for (index, owner) in task.owners.iter_mut().enumerate() {
                            ui.add(
                                egui::TextEdit::singleline(owner)
                                    .hint_text("姓名")
                                    .desired_width(140.0),
                            );
                            if theme::icon_button(ui, theme::Icon::X, "移除").clicked() {
                                remove_owner = Some(index);
                            }
                        }
                        if ui.button("＋负责人").clicked() {
                            task.owners.push(String::new());
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(format!("这一周：{}", week::week_label(&week)));
                    ui.columns(3, |columns| {
                        // 三列统一取最小可用宽度并取整，避免像素舍入让三个框差 1px。
                        let field_width = columns
                            .iter()
                            .map(|column| column.available_width())
                            .fold(f32::INFINITY, f32::min)
                            .floor();
                        columns[0].label("任务要求（本周计划）");
                        fixed_text_area(
                            &mut columns[0],
                            ("week_plan_field", tab.manuscript_id, 0),
                            4,
                            field_width,
                            &mut plan,
                            "",
                        );
                        columns[1].label("本周情况");
                        fixed_text_area(
                            &mut columns[1],
                            ("week_exec_field", tab.manuscript_id, 1),
                            4,
                            field_width,
                            &mut exec,
                            "",
                        );
                        columns[2].label("下周计划（写入下一周）");
                        fixed_text_area(
                            &mut columns[2],
                            ("week_next_plan_field", tab.manuscript_id, 2),
                            4,
                            field_width,
                            &mut next_plan,
                            "",
                        );
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("状态");
                        ui.add_space(4.0);
                        for option in WeekStatus::ALL {
                            ui.colored_label(status_color(option), "●");
                            if ui
                                .selectable_label(status == option, option.label())
                                .clicked()
                            {
                                status = option;
                            }
                            ui.add_space(6.0);
                        }
                    });
                    if editing.is_some() {
                        ui.add_space(8.0);
                        if ui
                            .add(theme::warning_icon_button(
                                theme::Icon::Trash,
                                "删除这个任务（连同所有周的填报）",
                            ))
                            .clicked()
                        {
                            delete = true;
                        }
                    }
                });
            modal_buttons(ui, tab.modal_error.as_deref())
        },
    );
    if let Some(index) = remove_owner
        && index < task.owners.len()
    {
        task.owners.remove(index);
    }
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if delete {
        if let Some(index) = editing {
            tab.modal_error = None;
            return Some(Modal::ConfirmDelete {
                target: DeleteTarget::WeeklyTask { index },
            });
        }
        return None;
    }
    if choice == ModalChoice::Save {
        if task.name.trim().is_empty() {
            tab.modal_error = Some("任务名称不能为空".into());
            return Some(Modal::WeekTask {
                editing,
                task,
                week,
                plan,
                exec,
                next_plan,
                status,
            });
        }
        task.owners.retain(|owner| !owner.trim().is_empty());
        task.name = task.name.trim().to_string();
        task.code = task.code.trim().to_string();
        task.source = task.source.trim().to_string();
        if let LoadedDoc::Weekly(doc) = &mut tab.doc {
            match editing {
                Some(index) if index < doc.tasks.len() => doc.tasks[index] = task.clone(),
                _ => doc.tasks.push(task.clone()),
            }
            let current = crate::work_plan::WeekEntry {
                task_id: task.id.clone(),
                week_start: week.clone(),
                plan: plan.clone(),
                exec: exec.clone(),
                status,
            };
            if let Some(slot) = doc
                .entries
                .iter_mut()
                .find(|e| e.task_id == task.id && e.week_start == week)
            {
                *slot = current;
            } else if !current.is_empty() {
                doc.entries.push(current);
            }
            if next_plan.trim().is_empty() {
                if let Some(next) = doc
                    .entries
                    .iter_mut()
                    .find(|e| e.task_id == task.id && e.week_start == next_week)
                {
                    next.plan.clear();
                }
            } else if let Some(next) = doc
                .entries
                .iter_mut()
                .find(|e| e.task_id == task.id && e.week_start == next_week)
            {
                next.plan = next_plan.clone();
            } else {
                doc.entries.push(crate::work_plan::WeekEntry {
                    task_id: task.id.clone(),
                    week_start: next_week.clone(),
                    plan: next_plan.clone(),
                    ..Default::default()
                });
            }
            doc.normalize_entries();
        }
        if save_and_reload(store, tab, state).is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::WeekTask {
            editing,
            task,
            week,
            plan,
            exec,
            next_plan,
            status,
        });
    }
    Some(Modal::WeekTask {
        editing,
        task,
        week,
        plan,
        exec,
        next_plan,
        status,
    })
}

fn versions_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    list: &[crate::manuscript::VersionRow],
    confirm: &mut Option<i64>,
) -> Option<Modal> {
    let mut rollback: Option<i64> = None;
    let (_choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_versions_modal", tab.manuscript_id)),
        "版本历史",
        560.0,
        |ui| {
            ui.weak("每次保存自动提交一个版本；可以回退到任一旧版本（回退会追加一个新版本，不抹掉历史）。");
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("week_versions_scroll")
                .max_height(320.0)
                .show(ui, |ui| {
                    for version in list.iter().rev() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(format!("第 {} 版", version.version_number))
                                    .strong(),
                            );
                            if version.is_latest {
                                ui.colored_label(theme::accent(), "当前");
                            }
                            ui.weak(
                                version
                                    .created_at
                                    .get(..16)
                                    .unwrap_or(&version.created_at)
                                    .replace('T', " "),
                            );
                        });
                        if !version.name.trim().is_empty() {
                            ui.add(
                                egui::Label::new(version.name.trim())
                                    .wrap_mode(egui::TextWrapMode::Wrap),
                            );
                        }
                        if !version.comment.trim().is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "说明：{}",
                                        version.comment.trim()
                                    ))
                                    .weak(),
                                )
                                .wrap_mode(egui::TextWrapMode::Wrap),
                            );
                        }
                        if !version.is_latest && !tab.archived {
                            if *confirm == Some(version.version_number) {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(theme::warn(), "确定回退到这个版本？");
                                    if ui.button("确认回退").clicked() {
                                        rollback = Some(version.version_number);
                                    }
                                    if ui.button("再想想").clicked() {
                                        *confirm = None;
                                    }
                                });
                            } else if ui.small_button("回退到此版本").clicked() {
                                *confirm = Some(version.version_number);
                            }
                        }
                        ui.separator();
                    }
                });
            if let Some(error) = tab.modal_error.as_deref() {
                ui.add(
                    egui::Label::new(egui::RichText::new(error).color(theme::warn()))
                        .wrap_mode(egui::TextWrapMode::Wrap),
                );
            }
            ModalChoice::None
        },
    );
    if let Some(version_number) = rollback {
        match store.rollback_weekly(tab.manuscript_id, version_number) {
            Ok(_) => {
                if tab.reload(store).is_ok() {
                    state.ok(format!("已回退到第 {version_number} 版"));
                }
                tab.modal_error = None;
                return None;
            }
            Err(error) => {
                tab.modal_error = Some(format!("回退失败：{error:#}"));
                *confirm = None;
            }
        }
    }
    if dismissed {
        tab.modal_error = None;
        return None;
    }
    Some(Modal::Versions {
        list: list.to_vec(),
        confirm: *confirm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::{WeekEntry, WeekGroup, WeekTask};

    fn weekly_fixture() -> WeeklyDoc {
        let mut doc = WeeklyDoc::blank("测试周计划");
        doc.groups = vec![
            WeekGroup {
                id: "g1".into(),
                name: "教学运行".into(),
            },
            WeekGroup {
                id: "g2".into(),
                name: "学生发展".into(),
            },
            WeekGroup {
                id: "g3".into(),
                name: "空组".into(),
            },
        ];
        doc.tasks = vec![
            WeekTask {
                id: "t1".into(),
                group_id: "g1".into(),
                code: "1-1".into(),
                name: "周任务一".into(),
                source: "业务工作".into(),
                owners: vec!["周明".into()],
                archived: false,
            },
            WeekTask {
                id: "t2".into(),
                group_id: "g1".into(),
                code: "1-2".into(),
                name: "周任务二".into(),
                source: "年度工作要点".into(),
                owners: vec!["林悦".into()],
                archived: false,
            },
        ];
        doc.entries = vec![
            WeekEntry {
                task_id: "t1".into(),
                week_start: "2026-11-02".into(),
                plan: "本周计划".into(),
                exec: "本周执行".into(),
                status: WeekStatus::Normal,
            },
            WeekEntry {
                task_id: "t1".into(),
                week_start: "2026-11-09".into(),
                plan: "下周计划".into(),
                ..Default::default()
            },
            WeekEntry {
                task_id: "t2".into(),
                week_start: "2026-11-02".into(),
                plan: "另一项计划".into(),
                ..Default::default()
            },
        ];
        doc
    }

    #[test]
    fn duplicate_task_uses_new_identity_and_current_week_contents() {
        let doc = weekly_fixture();
        let source = doc.tasks[0].clone();
        let entry = doc
            .entry(&source.id, "2026-11-02")
            .expect("测试条目")
            .clone();
        let Modal::WeekTask {
            editing,
            task,
            week,
            plan,
            exec,
            next_plan,
            status,
        } = duplicate_task_modal(&doc, &source, "2026-11-02", &entry, "下周计划")
        else {
            panic!("复制应落到新建任务弹窗");
        };
        assert!(editing.is_none());
        assert_ne!(task.id, source.id);
        assert_eq!(task.code, "1-3");
        assert_eq!(task.name, "周任务一（副本）");
        assert_eq!(week, "2026-11-02");
        assert_eq!(plan, entry.plan);
        assert_eq!(exec, entry.exec);
        assert_eq!(next_plan, "下周计划");
        assert_eq!(status, WeekStatus::Normal);
    }

    #[test]
    fn delete_targets_remove_task_entries_and_only_empty_groups() {
        let mut doc = weekly_fixture();
        assert!(!apply_delete_target(
            &mut doc,
            &DeleteTarget::WeeklyGroup { index: 0 }
        ));
        assert_eq!(doc.groups.len(), 3);
        assert!(apply_delete_target(
            &mut doc,
            &DeleteTarget::WeeklyTask { index: 0 }
        ));
        assert_eq!(doc.tasks.len(), 1);
        assert!(doc.entries.iter().all(|entry| entry.task_id != "t1"));
        assert!(apply_delete_target(
            &mut doc,
            &DeleteTarget::WeeklyGroup { index: 2 }
        ));
        assert_eq!(
            doc.groups
                .iter()
                .map(|group| group.name.as_str())
                .collect::<Vec<_>>(),
            vec!["教学运行", "学生发展"]
        );
        assert!(!apply_delete_target(
            &mut doc,
            &DeleteTarget::WeeklyTask { index: 9 }
        ));
        assert!(!apply_delete_target(
            &mut doc,
            &DeleteTarget::RoadmapCategory { index: 0 }
        ));
    }

    #[test]
    fn group_selection_survives_week_view_switches() {
        let doc = weekly_fixture();
        let tabs = weekly_group_tabs(&doc);
        let mut group_tab = 1;
        let mut filter = WeeklyFilter::default();

        sync_weekly_group_filter(
            WeeklyView::Week,
            WeeklyView::Timeline,
            &tabs,
            &mut group_tab,
            &mut filter,
        );
        assert_eq!(filter.group, "学生发展");

        filter.group = "教学运行".into();
        sync_weekly_group_filter(
            WeeklyView::Timeline,
            WeeklyView::Week,
            &tabs,
            &mut group_tab,
            &mut filter,
        );
        assert_eq!(group_tab, 0);
        assert!(filter.group.is_empty());

        group_tab = 1;
        filter.group.clear();
        sync_weekly_group_filter(
            WeeklyView::Timeline,
            WeeklyView::Matrix,
            &tabs,
            &mut group_tab,
            &mut filter,
        );
        assert_eq!(group_tab, 1);
        assert!(filter.group.is_empty());
    }
}
