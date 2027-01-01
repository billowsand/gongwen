//! 责任人视图：先按人看当前周的负荷与异常，再进入某人的任务清单。
//!
//! 全员列沿用终稿的“每人先看五项”，个人视图分页展示。卡片与表格行共用同一个
//! 周任务编辑弹窗和右键增删改 / 复制入口，不引入第二套编辑状态。

use super::{
    duplicate_task_modal, edit_modal, shift_week_start, status_bg, status_color, task_group_id,
    week_status_matches,
};
use crate::theme;
use crate::work_plan::{WeekStatus, WeeklyDoc, WeeklyFilter};
use crate::work_plan_ui::{Modal, owner_role, owner_short_name};
use eframe::egui;
use std::collections::HashMap;

const COLUMN_PREVIEW: usize = 5;
const OWNER_PAGE_SIZE: usize = 6;

#[derive(Clone, Debug)]
struct OwnerInfo {
    short: String,
    role: String,
}

#[derive(Clone, Copy, Debug, Default)]
struct WeekCounts {
    total: usize,
    normal: usize,
    watch: usize,
    lag: usize,
    none: usize,
}

#[derive(Debug)]
struct OwnerColumn {
    info: OwnerInfo,
    indices: Vec<usize>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    filter: &mut WeeklyFilter,
    status_filter: &mut String,
    group_tab: Option<&str>,
    owner_page: &mut usize,
    pending_modal: &mut Option<Modal>,
) {
    let active_status_filter = status_filter.clone();
    let entries = current_entries(doc, week_now);
    let mut filter_without_owner = filter.clone();
    filter_without_owner.owner.clear();
    let base_indices: Vec<usize> = doc
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, task)| {
            filter_without_owner.matches(doc, task)
                && group_tab.is_none_or(|selected| task_group_id(doc, task) == selected)
                && week_status_matches(status_of(task, &entries), &active_status_filter)
        })
        .map(|(index, _)| index)
        .collect();
    let mut owners = owners_in_scope(doc, group_tab);
    let wanted = owner_short_name(&filter.owner);
    let selected = if wanted.is_empty() {
        None
    } else {
        match owners.iter().position(|owner| {
            owner.short == wanted || owner.short.contains(&wanted) || wanted.contains(&owner.short)
        }) {
            Some(index) => Some(index),
            None => {
                owners.push(OwnerInfo {
                    short: wanted,
                    role: owner_role(&filter.owner),
                });
                Some(owners.len() - 1)
            }
        }
    };
    if let Some(index) = selected {
        filter.owner = owners[index].short.clone();
    }
    let mut columns: Vec<OwnerColumn> = owners
        .into_iter()
        .map(|info| {
            let indices = base_indices
                .iter()
                .copied()
                .filter(|index| task_has_owner(&doc.tasks[*index], &info.short))
                .collect();
            OwnerColumn { info, indices }
        })
        .collect();
    for column in &mut columns {
        column.indices = sort_by_severity(&column.indices, doc, &entries);
    }
    let all_indices = sort_by_severity(&base_indices, doc, &entries);
    let scope_indices: Vec<usize> = selected
        .and_then(|index| columns.get(index))
        .map(|column| column.indices.clone())
        .unwrap_or_else(|| all_indices.clone());

    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(
                selected.is_none(),
                format!("全部责任人 {}", base_indices.len()),
            )
            .clicked()
        {
            filter.owner.clear();
            *owner_page = 0;
        }
        for column in &columns {
            let label = format!("{} {}", column.info.short, column.indices.len());
            if ui
                .selectable_label(
                    selected.is_some_and(|index| columns[index].info.short == column.info.short),
                    label,
                )
                .clicked()
            {
                filter.owner = column.info.short.clone();
                *owner_page = 0;
            }
        }
    });
    ui.add_space(3.0);

    let counts = counts_for(&scope_indices, doc, &entries);
    ui.horizontal_wrapped(|ui| {
        if let Some(index) = selected {
            ui.label(egui::RichText::new(&columns[index].info.short).strong());
            if !columns[index].info.role.is_empty() {
                ui.weak(&columns[index].info.role);
            }
        } else {
            ui.strong("按责任人查看任务分布");
            ui.weak(format!("{} 人", columns.len()));
        }
        ui.separator();
        ui.weak(format!(
            "当前范围 {} 项 · 正常 {} · 关注 {} · 滞后 {}",
            counts.total, counts.normal, counts.watch, counts.lag
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.weak("双击 / 单击卡片编辑 · 右键更多");
        });
    });
    ui.add_space(4.0);

    if selected.is_none() && base_indices.is_empty() {
        empty_state(ui, "当前筛选下没有可分工的任务", filter, status_filter);
        return;
    }
    if let Some(index) = selected {
        show_personal(
            ui,
            doc,
            week_now,
            &columns[index],
            &entries,
            owner_page,
            pending_modal,
        );
    } else {
        show_all_columns(
            ui,
            doc,
            week_now,
            &entries,
            &columns,
            filter,
            owner_page,
            pending_modal,
        );
    }
}

fn current_entries<'a>(
    doc: &'a WeeklyDoc,
    week_now: &str,
) -> HashMap<&'a str, &'a crate::work_plan::WeekEntry> {
    doc.entries
        .iter()
        .filter(|entry| entry.week_start == week_now)
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect()
}

fn status_of(
    task: &crate::work_plan::WeekTask,
    entries: &HashMap<&str, &crate::work_plan::WeekEntry>,
) -> WeekStatus {
    entries
        .get(task.id.as_str())
        .map(|entry| entry.status)
        .unwrap_or(WeekStatus::None)
}

fn owners_in_scope(doc: &WeeklyDoc, group_tab: Option<&str>) -> Vec<OwnerInfo> {
    let mut owners: Vec<OwnerInfo> = Vec::new();
    for task in doc.tasks.iter().filter(|task| {
        !task.archived && group_tab.is_none_or(|selected| task_group_id(doc, task) == selected)
    }) {
        for raw in &task.owners {
            let short = owner_short_name(raw);
            if short.is_empty() || owners.iter().any(|owner| owner.short == short) {
                continue;
            }
            owners.push(OwnerInfo {
                short,
                role: owner_role(raw),
            });
        }
    }
    owners
}

fn task_has_owner(task: &crate::work_plan::WeekTask, wanted: &str) -> bool {
    task.owners
        .iter()
        .any(|owner| owner_short_name(owner) == wanted)
}

fn severity(status: WeekStatus) -> u8 {
    match status {
        WeekStatus::Lag => 0,
        WeekStatus::Watch => 1,
        WeekStatus::Normal => 2,
        WeekStatus::None => 3,
    }
}

fn sort_by_severity(
    indices: &[usize],
    doc: &WeeklyDoc,
    entries: &HashMap<&str, &crate::work_plan::WeekEntry>,
) -> Vec<usize> {
    let mut sorted = indices.to_vec();
    sorted.sort_by(|a, b| {
        let left = &doc.tasks[*a];
        let right = &doc.tasks[*b];
        severity(status_of(left, entries))
            .cmp(&severity(status_of(right, entries)))
            .then_with(|| left.code.cmp(&right.code))
            .then_with(|| left.name.cmp(&right.name))
    });
    sorted
}

fn counts_for(
    indices: &[usize],
    doc: &WeeklyDoc,
    entries: &HashMap<&str, &crate::work_plan::WeekEntry>,
) -> WeekCounts {
    let mut counts = WeekCounts::default();
    for index in indices {
        counts.total += 1;
        match status_of(&doc.tasks[*index], entries) {
            WeekStatus::Normal => counts.normal += 1,
            WeekStatus::Watch => counts.watch += 1,
            WeekStatus::Lag => counts.lag += 1,
            WeekStatus::None => counts.none += 1,
        }
    }
    counts
}

#[allow(clippy::too_many_arguments)]
fn show_all_columns(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    entries: &HashMap<&str, &crate::work_plan::WeekEntry>,
    columns: &[OwnerColumn],
    filter: &mut WeeklyFilter,
    owner_page: &mut usize,
    pending_modal: &mut Option<Modal>,
) {
    let count = columns.len().max(1) as f32;
    let gap = 8.0;
    let available = (ui.available_width() - 4.0).max(300.0);
    let column_width = ((available - gap * (count - 1.0)) / count).clamp(188.0, 262.0);
    let total_width = count * column_width + gap * (count - 1.0);
    egui::ScrollArea::both()
        .id_salt("weekly_owner_columns_v")
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(total_width);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for column in columns {
                    draw_owner_column(
                        ui,
                        doc,
                        week_now,
                        entries,
                        column,
                        column_width,
                        filter,
                        owner_page,
                        pending_modal,
                    );
                }
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_owner_column(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    entries: &HashMap<&str, &crate::work_plan::WeekEntry>,
    column: &OwnerColumn,
    width: f32,
    filter: &mut WeeklyFilter,
    owner_page: &mut usize,
    pending_modal: &mut Option<Modal>,
) {
    let frame = egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::same(8));
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            frame.show(ui, |ui| {
                ui.set_width((width - 16.0).max(120.0));
                let counts = counts_for(&column.indices, doc, entries);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.strong(&column.info.short);
                        if !column.info.role.is_empty() {
                            ui.weak(
                                egui::RichText::new(&column.info.role)
                                    .size(theme::font_sizes::SMALL),
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.weak(format!("{} 项", counts.total));
                            let alert = [
                                (counts.lag > 0).then(|| format!("滞后 {}", counts.lag)),
                                (counts.watch > 0).then(|| format!("关注 {}", counts.watch)),
                            ]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" · ");
                            if alert.is_empty() {
                                ui.weak("无异常");
                            } else if counts.lag > 0 {
                                ui.colored_label(
                                    theme::danger(),
                                    egui::RichText::new(alert).size(theme::font_sizes::SMALL),
                                );
                            } else {
                                ui.colored_label(
                                    theme::warn(),
                                    egui::RichText::new(alert).size(theme::font_sizes::SMALL),
                                );
                            }
                        });
                    });
                });
                ui.add_space(2.0);
                theme::hairline(ui);
                ui.add_space(3.0);
                let preview = column.indices.iter().take(COLUMN_PREVIEW);
                if column.indices.is_empty() {
                    ui.add_space(8.0);
                    ui.weak("当前筛选下暂无任务");
                    ui.add_space(8.0);
                }
                for index in preview {
                    compact_card(ui, doc, week_now, entries, *index, width, pending_modal);
                    ui.add_space(5.0);
                }
                if column.indices.len() > COLUMN_PREVIEW {
                    if ui
                        .add(
                            egui::Button::new(format!("查看全部 {} 项 →", column.indices.len()))
                                .frame(false),
                        )
                        .clicked()
                    {
                        filter.owner = column.info.short.clone();
                        *owner_page = 0;
                    }
                } else if !column.indices.is_empty()
                    && ui
                        .add(egui::Button::new("进入个人视图 →").frame(false))
                        .clicked()
                {
                    filter.owner = column.info.short.clone();
                    *owner_page = 0;
                }
            });
        },
    );
}

fn status_short(status: WeekStatus) -> &'static str {
    match status {
        WeekStatus::Normal => "正常",
        WeekStatus::Watch => "关注",
        WeekStatus::Lag => "滞后",
        WeekStatus::None => "未评",
    }
}

fn next_plan_for(doc: &WeeklyDoc, task_id: &str, week_now: &str) -> String {
    let next_week = shift_week_start(week_now, 7);
    doc.entry(task_id, &next_week)
        .map(|entry| entry.plan.trim().to_string())
        .filter(|plan| !plan.is_empty())
        .unwrap_or_else(|| "—".into())
}

fn context_menu(
    response: &egui::Response,
    doc: &WeeklyDoc,
    task_index: usize,
    task: &crate::work_plan::WeekTask,
    week_now: &str,
    entry: Option<&crate::work_plan::WeekEntry>,
    pending_modal: &mut Option<Modal>,
) {
    egui::Popup::context_menu(response).show(|ui| {
        let default_entry = crate::work_plan::WeekEntry::default();
        let entry = entry.unwrap_or(&default_entry);
        let next_plan = {
            let next_week = shift_week_start(week_now, 7);
            doc.entry(&task.id, &next_week)
                .map(|entry| entry.plan.clone())
                .unwrap_or_default()
        };
        if ui.button("编辑本周").clicked() {
            *pending_modal = Some(edit_modal(task_index, task, week_now, entry, &next_plan));
            ui.close();
        }
        if ui.button("复制为新任务（本周）…").clicked() {
            *pending_modal = Some(duplicate_task_modal(doc, task, week_now, entry, &next_plan));
            ui.close();
        }
        if ui
            .add(theme::menu_danger_item(theme::Icon::Trash, "删除任务…"))
            .clicked()
        {
            *pending_modal = Some(Modal::ConfirmDelete {
                target: crate::work_plan_ui::DeleteTarget::WeeklyTask { index: task_index },
            });
            ui.close();
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn compact_card(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    entries: &HashMap<&str, &crate::work_plan::WeekEntry>,
    task_index: usize,
    column_width: f32,
    pending_modal: &mut Option<Modal>,
) {
    let task = &doc.tasks[task_index];
    let status = status_of(task, entries);
    let entry = entries.get(task.id.as_str()).copied();
    let next_plan = next_plan_for(doc, &task.id, week_now);
    let group = doc.group_name(&task.group_id).to_string();
    let frame = egui::Frame::new()
        .fill(theme::surface_sunk())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(5))
        .inner_margin(egui::Margin::same(8));
    let response =
        theme::clickable_card(ui, ("weekly_owner_compact", &task.id), frame, false, |ui| {
            ui.set_width((column_width - 38.0).max(120.0));
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(task.code.trim())
                        .strong()
                        .size(theme::font_sizes::SMALL),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(group)
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_muted()),
                    )
                    .truncate(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::chip(
                        ui,
                        status_short(status),
                        status_color(status),
                        status_bg(status),
                    );
                });
            });
            ui.add(egui::Label::new(egui::RichText::new(task.name.trim()).strong()).wrap());
            let next = format!("下周 {next_plan}");
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&next)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                )
                .truncate(),
            )
            .on_hover_text(next);
        })
        .response;
    if response.clicked() || response.double_clicked() {
        let default_entry = crate::work_plan::WeekEntry::default();
        let next = {
            let next_week = shift_week_start(week_now, 7);
            doc.entry(&task.id, &next_week)
                .map(|entry| entry.plan.clone())
                .unwrap_or_default()
        };
        *pending_modal = Some(edit_modal(
            task_index,
            task,
            week_now,
            entry.unwrap_or(&default_entry),
            &next,
        ));
    }
    context_menu(
        &response,
        doc,
        task_index,
        task,
        week_now,
        entry,
        pending_modal,
    );
}

#[allow(clippy::too_many_arguments)]
fn large_card(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    entries: &HashMap<&str, &crate::work_plan::WeekEntry>,
    task_index: usize,
    width: f32,
    pending_modal: &mut Option<Modal>,
) {
    let task = &doc.tasks[task_index];
    let status = status_of(task, entries);
    let entry = entries.get(task.id.as_str()).copied();
    let next_plan = next_plan_for(doc, &task.id, week_now);
    let group = doc.group_name(&task.group_id).to_string();
    let owners = task
        .owners
        .iter()
        .map(|owner| owner_short_name(owner))
        .collect::<Vec<_>>()
        .join("、");
    let frame = egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::same(10));
    let response =
        theme::clickable_card(ui, ("weekly_owner_large", &task.id), frame, false, |ui| {
            ui.set_width((width - 24.0).max(180.0));
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(task.code.trim())
                        .strong()
                        .size(theme::font_sizes::SMALL),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("{group} · {owners}"))
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_muted()),
                    )
                    .truncate(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::chip(
                        ui,
                        status_short(status),
                        status_color(status),
                        status_bg(status),
                    );
                });
            });
            ui.add(egui::Label::new(egui::RichText::new(task.name.trim()).strong()).wrap());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("来源：{}", task.source.trim()))
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                )
                .truncate(),
            );
            theme::hairline(ui);
            let exec = entry
                .map(|entry| entry.exec.trim())
                .filter(|text| !text.is_empty())
                .unwrap_or("尚未填写本周执行情况");
            ui.add(
                egui::Label::new(
                    egui::RichText::new(exec)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text()),
                )
                .truncate(),
            )
            .on_hover_text(exec);
            let next = format!("下周 {next_plan}");
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&next)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                )
                .truncate(),
            )
            .on_hover_text(next);
        })
        .response;
    if response.clicked() || response.double_clicked() {
        let default_entry = crate::work_plan::WeekEntry::default();
        let next = {
            let next_week = shift_week_start(week_now, 7);
            doc.entry(&task.id, &next_week)
                .map(|entry| entry.plan.clone())
                .unwrap_or_default()
        };
        *pending_modal = Some(edit_modal(
            task_index,
            task,
            week_now,
            entry.unwrap_or(&default_entry),
            &next,
        ));
    }
    context_menu(
        &response,
        doc,
        task_index,
        task,
        week_now,
        entry,
        pending_modal,
    );
}

#[allow(clippy::too_many_arguments)]
fn show_personal(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    column: &OwnerColumn,
    entries: &HashMap<&str, &crate::work_plan::WeekEntry>,
    owner_page: &mut usize,
    pending_modal: &mut Option<Modal>,
) {
    let counts = counts_for(&column.indices, doc, entries);
    let focus = egui::Frame::new()
        .fill(theme::surface_sunk())
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::symmetric(12, 8));
    focus.show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(&column.info.short);
            if !column.info.role.is_empty() {
                ui.weak(&column.info.role);
            }
            ui.separator();
            ui.label(format!("负责任务 {} 项", column.indices.len()));
            theme::chip(
                ui,
                &format!("正常 {}", counts.normal),
                status_color(WeekStatus::Normal),
                status_bg(WeekStatus::Normal),
            );
            theme::chip(
                ui,
                &format!("关注 {}", counts.watch),
                status_color(WeekStatus::Watch),
                status_bg(WeekStatus::Watch),
            );
            theme::chip(
                ui,
                &format!("滞后 {}", counts.lag),
                status_color(WeekStatus::Lag),
                status_bg(WeekStatus::Lag),
            );
        });
    });
    ui.add_space(6.0);
    if column.indices.is_empty() {
        ui.add_space(10.0);
        ui.weak("这位责任人在当前筛选下没有任务。");
        return;
    }
    let pages = column.indices.len().div_ceil(OWNER_PAGE_SIZE).max(1);
    *owner_page = (*owner_page).min(pages - 1);
    let from = *owner_page * OWNER_PAGE_SIZE;
    let to = (from + OWNER_PAGE_SIZE).min(column.indices.len());
    let gap = 10.0;
    let columns = if ui.available_width() >= 940.0 { 2 } else { 1 };
    let card_width =
        ((ui.available_width() - gap * (columns - 1) as f32) / columns as f32).max(240.0);
    egui::ScrollArea::vertical()
        .id_salt("weekly_owner_personal_v")
        .max_height((ui.available_height() - 36.0).max(120.0))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new(("weekly_owner_personal_grid", &column.info.short))
                .num_columns(columns)
                .spacing(egui::vec2(gap, gap))
                .show(ui, |ui| {
                    for (offset, index) in column.indices[from..to].iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.set_width(card_width);
                            large_card(
                                ui,
                                doc,
                                week_now,
                                entries,
                                *index,
                                card_width,
                                pending_modal,
                            );
                        });
                        if (offset + 1) % columns == 0 {
                            ui.end_row();
                        }
                    }
                    if !(to - from).is_multiple_of(columns) {
                        ui.end_row();
                    }
                });
        });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.weak(format!(
            "第 {}–{} 项，共 {} 项",
            from + 1,
            to,
            column.indices.len()
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(*owner_page + 1 < pages, egui::Button::new("下一页"))
                .clicked()
            {
                *owner_page += 1;
            }
            ui.label(format!("{}/{}", *owner_page + 1, pages));
            if ui
                .add_enabled(*owner_page > 0, egui::Button::new("上一页"))
                .clicked()
            {
                *owner_page -= 1;
            }
        });
    });
}

fn empty_state(
    ui: &mut egui::Ui,
    message: &str,
    filter: &mut WeeklyFilter,
    status_filter: &mut String,
) {
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        ui.strong(message);
        ui.weak("可以换一个组别、责任人，或清除搜索词再试。");
        if (!filter.is_empty() || !status_filter.is_empty()) && ui.button("清除筛选").clicked()
        {
            *filter = WeeklyFilter::default();
            status_filter.clear();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::{WeekEntry, WeekGroup, WeekTask};

    fn task(id: &str, code: &str, owners: &[&str]) -> WeekTask {
        WeekTask {
            id: id.into(),
            group_id: "teaching".into(),
            code: code.into(),
            name: format!("任务 {code}"),
            owners: owners.iter().map(|owner| (*owner).into()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn owner_grouping_dedups_names_and_sorts_by_weekly_severity() {
        let mut doc = WeeklyDoc::default();
        doc.groups.push(WeekGroup {
            id: "teaching".into(),
            name: "教学运行".into(),
        });
        doc.tasks = vec![
            task("t1", "1-1", &["周明（教学运行科）", "林悦"]),
            task("t2", "1-2", &["周明（教学运行科）"]),
            task("t3", "1-3", &["高远"]),
        ];
        let week = "2026-11-02";
        for (id, status) in [
            ("t1", WeekStatus::Normal),
            ("t2", WeekStatus::Lag),
            ("t3", WeekStatus::Watch),
        ] {
            doc.entries.push(WeekEntry {
                task_id: id.into(),
                week_start: week.into(),
                status,
                ..Default::default()
            });
        }
        let entries = current_entries(&doc, week);
        let owners = owners_in_scope(&doc, Some("teaching"));
        assert_eq!(
            owners
                .iter()
                .map(|owner| owner.short.as_str())
                .collect::<Vec<_>>(),
            vec!["周明", "林悦", "高远"]
        );
        assert_eq!(owners[0].role, "教学运行科");
        assert_eq!(sort_by_severity(&[0, 1, 2], &doc, &entries), vec![1, 2, 0]);
        let counts = counts_for(&[0, 1, 2], &doc, &entries);
        assert_eq!(
            (counts.total, counts.normal, counts.watch, counts.lag),
            (3, 1, 1, 1)
        );
    }
}
