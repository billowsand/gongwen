//! 责任人视图：全员按异常优先每人预览 5 项，个人视图分页展示。
//!
//! 页签选择独立保存在 `PlanTab.owner_selected`（`owner_identity_key` 或
//! `UNASSIGNED_OWNER_KEY`），绝不读写共享筛选里的 `filter.owner` 文本。全员列
//! 使用外框精确高度 + 固定头 / 预览列表 / 固定底脚三段 rect，保证各列等高、底脚同 y。

use super::{
    duplicate_task_modal, edit_modal, effective_weekly_filter, new_task_modal, shift_week_start,
    task_group_id, week_status_badge, week_status_bg, week_status_color,
};
use crate::theme;
use crate::work_plan::{
    UNASSIGNED_OWNER_KEY, UNGROUPED_GROUP_KEY, WeekEntry, WeekStatus, WeekTask, WeeklyDoc,
    WeeklyFilter, owner_identity_key, owner_role, owner_short_name, week_task_owner_names,
};
use crate::work_plan_ui::{DeleteTarget, Modal, WeeklyView, selected_label, status_badge};
use eframe::egui;
use std::collections::{HashMap, HashSet};

const COLUMN_PREVIEW: usize = 5;
const OWNER_PAGE_SIZE: usize = 6;
const MIN_COL_W: f32 = 188.0;
const COL_GAP: f32 = 8.0;
const SCROLLBAR_RESERVE: f32 = 10.0;

#[derive(Clone, Debug)]
pub struct OwnerInfo {
    pub key: String,
    pub short: String,
    pub role: String,
    /// 该负责人出现过的代表原文本（含括注），用于页签下新建任务时预填 `owners`。
    pub raw: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WeekCounts {
    pub total: usize,
    pub normal: usize,
    pub watch: usize,
    pub lag: usize,
    pub none: usize,
}

#[derive(Debug)]
pub struct OwnerColumn {
    pub info: OwnerInfo,
    pub indices: Vec<usize>,
}

fn task_has_owner_key(task: &WeekTask, key: &str) -> bool {
    let names = week_task_owner_names(task);
    if key == UNASSIGNED_OWNER_KEY {
        return names.is_empty();
    }
    names.iter().any(|name| owner_identity_key(name) == key)
}

/// 由「非个人页签筛选后的可见任务下标」构建人员列：
/// - 只保留在当前集合里确有任务的人（不产生大批全 0 空列）；
/// - 同名不同括注角色按 `owner_identity_key` 分成不同列；
/// - 末尾按需追加「未指派」虚拟列；当前选中的 key 即使筛到 0 项也保留列。
pub(super) fn build_owner_columns(
    doc: &WeeklyDoc,
    base_indices: &[usize],
    wanted_owner_key: Option<&str>,
    entries: &HashMap<&str, &WeekEntry>,
) -> Vec<OwnerColumn> {
    let mut infos: Vec<OwnerInfo> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for &ti in base_indices {
        let Some(task) = doc.tasks.get(ti) else {
            continue;
        };
        for raw in week_task_owner_names(task) {
            let key = owner_identity_key(&raw);
            if seen.insert(key.clone()) {
                infos.push(OwnerInfo {
                    key,
                    short: owner_short_name(&raw),
                    role: owner_role(&raw),
                    raw,
                });
            }
        }
    }

    let mut columns: Vec<OwnerColumn> = infos
        .into_iter()
        .map(|info| {
            let indices = base_indices
                .iter()
                .copied()
                .filter(|&ti| {
                    doc.tasks
                        .get(ti)
                        .is_some_and(|t| task_has_owner_key(t, &info.key))
                })
                .collect();
            OwnerColumn { info, indices }
        })
        .collect();

    let unassigned: Vec<usize> = base_indices
        .iter()
        .copied()
        .filter(|&ti| {
            doc.tasks
                .get(ti)
                .is_some_and(|t| week_task_owner_names(t).is_empty())
        })
        .collect();
    if !unassigned.is_empty() || wanted_owner_key == Some(UNASSIGNED_OWNER_KEY) {
        columns.push(OwnerColumn {
            info: OwnerInfo {
                key: UNASSIGNED_OWNER_KEY.to_string(),
                short: "未指派".to_string(),
                role: "待分工".to_string(),
                raw: String::new(),
            },
            indices: unassigned,
        });
    }

    if let Some(key) = wanted_owner_key.filter(|key| !key.is_empty())
        && !columns.iter().any(|column| column.info.key == key)
    {
        let found = doc
            .tasks
            .iter()
            .flat_map(week_task_owner_names)
            .find(|raw| owner_identity_key(raw) == key);
        let info = if let Some(raw) = found {
            OwnerInfo {
                key: key.to_string(),
                short: owner_short_name(&raw),
                role: owner_role(&raw),
                raw,
            }
        } else if key != UNASSIGNED_OWNER_KEY {
            let (short, role) = key
                .split_once('\u{1f}')
                .map(|(s, r)| (s.to_string(), r.to_string()))
                .unwrap_or_else(|| (key.to_string(), String::new()));
            let raw = if role.is_empty() {
                short.clone()
            } else {
                format!("{short}（{role}）")
            };
            OwnerInfo {
                key: key.to_string(),
                short,
                role,
                raw,
            }
        } else {
            OwnerInfo {
                key: UNASSIGNED_OWNER_KEY.to_string(),
                short: "未指派".to_string(),
                role: "待分工".to_string(),
                raw: String::new(),
            }
        };
        columns.push(OwnerColumn {
            info,
            indices: Vec::new(),
        });
    }

    for column in &mut columns {
        column.indices = sort_by_severity(&column.indices, doc, entries);
    }
    columns
}

/// 同名多人的页签/列头短注：同名且角色不同，显示 `短名·角色` 以便区分。
pub(super) fn owner_display_label(info: &OwnerInfo, columns: &[OwnerColumn]) -> String {
    if info.key == UNASSIGNED_OWNER_KEY {
        return info.short.clone();
    }
    let same_short = columns
        .iter()
        .filter(|c| c.info.key != UNASSIGNED_OWNER_KEY && c.info.short == info.short)
        .count();
    if same_short > 1 && !info.role.is_empty() {
        let role: String = info.role.chars().take(6).collect();
        format!("{}·{}", info.short, role)
    } else {
        info.short.clone()
    }
}

pub(super) fn owner_tab_label(column: &OwnerColumn, columns: &[OwnerColumn]) -> String {
    format!(
        "{} {}",
        owner_display_label(&column.info, columns),
        column.indices.len()
    )
}

/// 全员列宽弹性铺满（扣竖滚动条预留宽，无 262 上限也不手减内边距产生假横滚）。
/// 返回 `(单列宽, 总内容宽)`；人数过多超宽时按 `MIN_COL_W` 受控横滚。
pub(super) fn owner_column_width(avail_w: f32, count: usize) -> (f32, f32) {
    let count_f = count.max(1) as f32;
    let avail_w = avail_w.max(MIN_COL_W);
    let usable_w = (avail_w - SCROLLBAR_RESERVE).max(MIN_COL_W);
    let min_total = count_f * MIN_COL_W + COL_GAP * (count_f - 1.0);
    let column_width = if min_total <= usable_w {
        (usable_w - COL_GAP * (count_f - 1.0)) / count_f
    } else {
        MIN_COL_W
    };
    let total_width = count_f * column_width + COL_GAP * (count_f - 1.0);
    (column_width, total_width)
}

/// 计算个人视图列数与卡片宽度（≥700 双列）。
pub(super) fn personal_card_metrics(avail_w: f32) -> (usize, f32) {
    let columns = if avail_w >= 700.0 { 2 } else { 1 };
    let gap = 10.0;
    let card_w =
        ((avail_w - SCROLLBAR_RESERVE - gap * (columns - 1) as f32) / columns as f32).max(200.0);
    (columns, card_w)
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
    owner_selected: &mut Option<String>,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
) {
    // group_tab 允许传 tab 原 id（未分组 ""）或已转换的 UNGROUPED_GROUP_KEY。
    let group_key = group_tab.map(|g| if g.is_empty() { UNGROUPED_GROUP_KEY } else { g });
    let base_filter = effective_weekly_filter(
        doc,
        WeeklyView::Owner,
        group_key,
        filter,
        status_filter,
        None,
    );
    let base_indices: Vec<usize> = doc
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, task)| base_filter.matches_in_week(doc, task, week_now))
        .map(|(index, _)| index)
        .collect();
    let entries = current_entries(doc, week_now);
    let columns = build_owner_columns(doc, &base_indices, owner_selected.as_deref(), &entries);
    // 精确 key 相等查找：杜绝「王敏」contains 选中「王敏华」。
    let selected = owner_selected
        .as_ref()
        .and_then(|key| columns.iter().position(|column| &column.info.key == key));

    let all_label = format!("全部责任人 {}", base_indices.len());
    let tab_labels: Vec<String> = columns
        .iter()
        .map(|column| owner_tab_label(column, &columns))
        .collect();
    let selected_tab_key = selected
        .and_then(|index| columns.get(index))
        .map(|c| c.info.key.clone());
    let last_key_id = ui.scope_id().with("weekly_owner_selected_tab_key");
    let prev_key: Option<Option<String>> = ui
        .ctx()
        .data(|data| data.get_temp::<Option<String>>(last_key_id));

    let person_count = columns
        .iter()
        .filter(|c| c.info.key != UNASSIGNED_OWNER_KEY)
        .count();

    egui::ScrollArea::horizontal()
        .id_salt("weekly_owner_tabs_scroll")
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.style_mut().always_scroll_the_only_direction = true;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let all_resp = selected_label(ui, selected.is_none(), &all_label);
                if prev_key.as_ref() != Some(&None) && selected.is_none() {
                    all_resp.scroll_to_me(None);
                }
                if all_resp.clicked() {
                    *owner_selected = None;
                    *owner_page = 0;
                }
                for (ci, column) in columns.iter().enumerate() {
                    let is_sel = selected == Some(ci);
                    let resp = selected_label(ui, is_sel, &tab_labels[ci]).on_hover_text(
                        if column.info.key == UNASSIGNED_OWNER_KEY {
                            format!(
                                "未指派负责人（{} 项任务）\n点击进入未指派任务列表",
                                column.indices.len()
                            )
                        } else {
                            let who = if column.info.role.is_empty() {
                                column.info.short.clone()
                            } else {
                                format!("{}（{}）", column.info.short, column.info.role)
                            };
                            format!(
                                "{}（{} 项任务）\n归属按姓名与角色精确区分；点击{}个人视图",
                                who,
                                column.indices.len(),
                                if is_sel { "当前为" } else { "进入" }
                            )
                        },
                    );
                    if is_sel && prev_key.as_ref() != Some(&Some(column.info.key.clone())) {
                        resp.scroll_to_me(None);
                    }
                    if resp.clicked() {
                        *owner_selected = Some(column.info.key.clone());
                        *owner_page = 0;
                    }
                }
                ui.separator();
                if selected.is_none() {
                    ui.label(
                        egui::RichText::new("按责任人查看任务分布")
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text())
                            .strong(),
                    );
                    ui.add_space(2.0);
                }
                ui.label(
                    egui::RichText::new(format!(
                        "当前筛选 {} 项 · {} 位负责人",
                        base_indices.len(),
                        person_count
                    ))
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
                )
                .on_hover_text(format!(
                    "当前筛选 {} 项任务 · {} 位负责人（多负责人任务分别计入各列） · 状态按当前周判定",
                    base_indices.len(),
                    person_count
                ));
            });
        });
    ui.ctx().data_mut(|data| {
        data.insert_temp(last_key_id, selected_tab_key.clone());
    });
    ui.add_space(2.0);

    if selected.is_none() && columns.is_empty() {
        empty_state(
            ui,
            doc,
            week_now,
            "当前筛选下没有可分工的任务",
            filter,
            status_filter,
            group_tab,
            archived,
            pending_modal,
        );
        return;
    }
    if let Some(index) = selected {
        show_personal(
            ui,
            doc,
            week_now,
            &columns[index],
            &entries,
            filter,
            status_filter,
            owner_page,
            owner_selected,
            archived,
            pending_modal,
            archive_task,
        );
    } else {
        show_all_columns(
            ui,
            doc,
            week_now,
            &entries,
            &columns,
            owner_selected,
            owner_page,
            archived,
            pending_modal,
            archive_task,
        );
    }
}

fn current_entries<'a>(doc: &'a WeeklyDoc, week_now: &str) -> HashMap<&'a str, &'a WeekEntry> {
    let mut out: HashMap<&'a str, &'a WeekEntry> = HashMap::new();
    for entry in &doc.entries {
        if entry.week_start == week_now {
            out.entry(entry.task_id.as_str()).or_insert(entry);
        }
    }
    out
}

fn status_of(task: &WeekTask, entries: &HashMap<&str, &WeekEntry>) -> WeekStatus {
    entries
        .get(task.id.as_str())
        .map(|entry| entry.status)
        .unwrap_or(WeekStatus::None)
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
    entries: &HashMap<&str, &WeekEntry>,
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

pub(super) fn counts_for(
    indices: &[usize],
    doc: &WeeklyDoc,
    entries: &HashMap<&str, &WeekEntry>,
) -> WeekCounts {
    let mut counts = WeekCounts::default();
    for &index in indices {
        let Some(task) = doc.tasks.get(index) else {
            continue;
        };
        counts.total += 1;
        match status_of(task, entries) {
            WeekStatus::Normal => counts.normal += 1,
            WeekStatus::Watch => counts.watch += 1,
            WeekStatus::Lag => counts.lag += 1,
            WeekStatus::None => counts.none += 1,
        }
    }
    counts
}

fn status_icon(status: WeekStatus) -> Option<theme::Icon> {
    match status {
        WeekStatus::Normal => Some(theme::Icon::Check),
        WeekStatus::Watch => Some(theme::Icon::ClipboardCheck),
        WeekStatus::Lag => Some(theme::Icon::TriangleAlert),
        WeekStatus::None => None,
    }
}

/// 计数状态徽标：图标/空心圈 + `短标签 N`，字色统一 `theme::text()`。
fn count_badge(ui: &mut egui::Ui, status: WeekStatus, count: usize) {
    status_badge(
        ui,
        &format!("{} {}", status.short_label(), count),
        week_status_color(status),
        week_status_bg(status),
        status == WeekStatus::None,
        status_icon(status),
    );
}

/// 列头里独立的「滞后 N / 关注 N / 未评 N」小标签：前置形状点 + `theme::text()` 文字，
/// 绝不把整串文字涂成低对比状态色。
fn stat_dot_tag(ui: &mut egui::Ui, text: &str, color: egui::Color32, hollow: bool) {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, theme::text());
    let width = 10.0 + galley.size().x + 2.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 20.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let cy = rect.center().y;
        let c = egui::pos2(rect.left() + 5.0, cy);
        if hollow {
            ui.painter()
                .circle_stroke(c, 3.2, egui::Stroke::new(1.3, color));
        } else {
            ui.painter().circle_filled(c, 3.2, color);
        }
        ui.painter().galley(
            egui::pos2(rect.left() + 11.0, cy - galley.size().y / 2.0),
            galley,
            theme::text(),
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), text));
}

fn fixed_child(ui: &mut egui::Ui, rect: egui::Rect, layout: egui::Layout) -> egui::Ui {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}

#[allow(clippy::too_many_arguments)]
fn show_all_columns(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    entries: &HashMap<&str, &WeekEntry>,
    columns: &[OwnerColumn],
    owner_selected: &mut Option<String>,
    owner_page: &mut usize,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
) {
    let (column_width, total_width) = owner_column_width(ui.available_width(), columns.len());
    let panel_h = (ui.available_height() - 2.0).max(200.0);
    egui::ScrollArea::both()
        .id_salt("weekly_owner_columns_scroll")
        .max_height(panel_h)
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(total_width);
            ui.set_min_width(total_width);
            ui.set_height(panel_h);
            let (origin, _) =
                ui.allocate_exact_size(egui::vec2(total_width, panel_h), egui::Sense::hover());
            let clip = ui.clip_rect();
            for (ci, column) in columns.iter().enumerate() {
                let left = origin.left() + ci as f32 * (column_width + COL_GAP);
                // 视口外的列只推进占位，不排版内容、不注册卡片点击。
                if left + column_width < clip.left() || left > clip.right() {
                    continue;
                }
                let outer = egui::Rect::from_min_size(
                    egui::pos2(left, origin.top()),
                    egui::vec2(column_width, panel_h),
                );
                draw_owner_column(
                    ui,
                    doc,
                    week_now,
                    entries,
                    column,
                    columns,
                    outer,
                    owner_selected,
                    owner_page,
                    archived,
                    pending_modal,
                    archive_task,
                );
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_owner_column(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    entries: &HashMap<&str, &WeekEntry>,
    column: &OwnerColumn,
    columns: &[OwnerColumn],
    outer: egui::Rect,
    owner_selected: &mut Option<String>,
    owner_page: &mut usize,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
) {
    // 容器沉底（surface_sunk）+ 描边，内部卡片用 surface，层级与看板/theme::card 统一。
    ui.painter().rect(
        outer,
        theme::chrome_radius(6),
        theme::surface_sunk(),
        egui::Stroke::new(1.0, theme::border()),
        egui::StrokeKind::Inside,
    );
    let inner = outer.shrink2(egui::vec2(8.0, 8.0));
    let inner_w = inner.width();
    let counts = counts_for(&column.indices, doc, entries);

    // 1) 固定头部三段（总高 66px）
    let r1_rect = egui::Rect::from_min_size(inner.min, egui::vec2(inner_w, 22.0));
    let mut r1 = fixed_child(
        ui,
        r1_rect,
        egui::Layout::left_to_right(egui::Align::Center),
    );
    let name_label = owner_display_label(&column.info, columns);
    egui::containers::Sides::new()
        .shrink_left()
        .height(22.0)
        .show(
            &mut r1,
            |left_ui| {
                left_ui
                    .add(
                        egui::Label::new(
                            egui::RichText::new(&name_label)
                                .strong()
                                .color(theme::text()),
                        )
                        .truncate(),
                    )
                    .on_hover_text(if column.info.key == UNASSIGNED_OWNER_KEY {
                        "未指派负责人".to_string()
                    } else if column.info.role.is_empty() {
                        column.info.raw.clone()
                    } else {
                        format!("{}（{}）", column.info.short, column.info.role)
                    });
            },
            |right_ui| {
                right_ui.label(
                    egui::RichText::new(format!("{} 项", counts.total))
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                );
            },
        );

    let r2_rect = egui::Rect::from_min_size(
        egui::pos2(inner.left(), inner.top() + 23.0),
        egui::vec2(inner_w, 17.0),
    );
    let mut r2 = fixed_child(
        ui,
        r2_rect,
        egui::Layout::left_to_right(egui::Align::Center),
    );
    let role_text = if column.info.role.is_empty() {
        String::new()
    } else {
        column.info.role.clone()
    };
    if !role_text.is_empty() {
        r2.add(
            egui::Label::new(
                egui::RichText::new(&role_text)
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            )
            .truncate(),
        )
        .on_hover_text(role_text);
    }

    let r3_rect = egui::Rect::from_min_size(
        egui::pos2(inner.left(), inner.top() + 42.0),
        egui::vec2(inner_w, 20.0),
    );
    let mut r3 = fixed_child(
        ui,
        r3_rect,
        egui::Layout::left_to_right(egui::Align::Center),
    );
    r3.spacing_mut().item_spacing.x = 8.0;
    if counts.lag == 0 && counts.watch == 0 {
        r3.label(
            egui::RichText::new("无滞后/关注")
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
        );
    } else {
        if counts.lag > 0 {
            stat_dot_tag(
                &mut r3,
                &format!("滞后 {}", counts.lag),
                theme::danger(),
                false,
            );
        }
        if counts.watch > 0 {
            stat_dot_tag(
                &mut r3,
                &format!("关注 {}", counts.watch),
                theme::warn(),
                false,
            );
        }
    }
    if counts.none > 0 {
        stat_dot_tag(
            &mut r3,
            &format!("未评 {}", counts.none),
            theme::text_soft(),
            true,
        );
    }
    grid_line(
        ui,
        inner.left(),
        inner.top() + 65.0,
        inner.right(),
        inner.top() + 65.0,
        theme::border(),
    );

    // 2) 固定底脚槽（所有列同一 y，即使 0 项也保留入口）
    let footer_h = 34.0;
    let footer_rect = egui::Rect::from_min_max(
        egui::pos2(inner.left(), inner.bottom() - footer_h),
        inner.max,
    );
    grid_line(
        ui,
        inner.left(),
        footer_rect.top() - 2.0,
        inner.right(),
        footer_rect.top() - 2.0,
        theme::border(),
    );
    let footer_label = if column.indices.len() > COLUMN_PREVIEW {
        format!("查看全部 {} 项", column.indices.len())
    } else {
        "进入个人视图".to_string()
    };
    let btn_rect = footer_rect.shrink2(egui::vec2(0.0, 2.0));
    let footer_btn = ui.put(
        btn_rect,
        theme::icon_text_button(theme::Icon::ArrowRight, &footer_label),
    );
    if footer_btn.clicked() {
        *owner_selected = Some(column.info.key.clone());
        *owner_page = 0;
    }

    // 3) 中间预览区：固定 rect 内自滚动，永远压不到底脚
    let list_top = inner.top() + 68.0;
    let list_bottom = footer_rect.top() - 6.0;
    if list_bottom > list_top + 20.0 {
        let list_rect = egui::Rect::from_min_max(
            egui::pos2(inner.left(), list_top),
            egui::pos2(inner.right(), list_bottom),
        );
        let mut list_host = fixed_child(ui, list_rect, egui::Layout::top_down(egui::Align::Min));
        egui::ScrollArea::vertical()
            .id_salt(("weekly_owner_col_preview", &column.info.key))
            .max_height(list_rect.height())
            .auto_shrink([false, false])
            .show(&mut list_host, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                if column.indices.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new("当前筛选下暂无任务")
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    );
                }
                for &index in column.indices.iter().take(COLUMN_PREVIEW) {
                    compact_card(
                        ui,
                        doc,
                        week_now,
                        entries,
                        index,
                        archived,
                        pending_modal,
                        archive_task,
                    );
                }
            });
    }
}

fn grid_line(ui: &mut egui::Ui, x1: f32, y1: f32, x2: f32, y2: f32, color: egui::Color32) {
    ui.painter().line_segment(
        [egui::pos2(x1, y1), egui::pos2(x2, y2)],
        egui::Stroke::new(1.0, color),
    );
}

fn next_plan_for(doc: &WeeklyDoc, task_id: &str, week_now: &str) -> String {
    let next_week = shift_week_start(week_now, 7);
    doc.entry(task_id, &next_week)
        .map(|entry| entry.plan.trim().to_string())
        .filter(|plan| !plan.is_empty())
        .unwrap_or_else(|| "—".into())
}

#[allow(clippy::too_many_arguments)]
fn context_menu(
    response: &egui::Response,
    doc: &WeeklyDoc,
    task_index: usize,
    task: &WeekTask,
    week_now: &str,
    entry: Option<&WeekEntry>,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
) {
    egui::Popup::context_menu(response).show(|ui| {
        let default_entry = WeekEntry::default();
        let entry = entry.unwrap_or(&default_entry);
        let next_plan = {
            let next_week = shift_week_start(week_now, 7);
            doc.entry(&task.id, &next_week)
                .map(|entry| entry.plan.clone())
                .unwrap_or_default()
        };
        if archived {
            if ui
                .add(theme::menu_item(theme::Icon::Eye, "查看本周详情"))
                .clicked()
            {
                *pending_modal = Some(edit_modal(task_index, task, week_now, entry, &next_plan));
                ui.close();
            }
            return;
        }
        if ui
            .add(theme::menu_item(theme::Icon::Edit, "编辑本周"))
            .clicked()
        {
            *pending_modal = Some(edit_modal(task_index, task, week_now, entry, &next_plan));
            ui.close();
        }
        if ui
            .add(theme::menu_item(theme::Icon::Copy, "复制为新任务（本周）…"))
            .clicked()
        {
            *pending_modal = Some(duplicate_task_modal(doc, task, week_now, entry, &next_plan));
            ui.close();
        }
        if ui
            .add(theme::menu_item(theme::Icon::Plus, "在组内新建任务"))
            .clicked()
        {
            *pending_modal = Some(new_task_modal(doc, task_group_id(doc, task), week_now));
            ui.close();
        }
        if !task.archived {
            if ui
                .add(theme::menu_item(
                    theme::Icon::Archive,
                    "归档此任务（不在日常视图显示）",
                ))
                .clicked()
            {
                *archive_task = Some(task.id.clone());
                ui.close();
            }
        } else if ui
            .add(theme::menu_item(
                theme::Icon::ArchiveRestore,
                "恢复此任务到日常视图",
            ))
            .clicked()
        {
            *archive_task = Some(task.id.clone());
            ui.close();
        }
        if ui
            .add(theme::menu_danger_item(theme::Icon::Trash, "删除任务…"))
            .clicked()
        {
            *pending_modal = Some(Modal::confirm_delete(DeleteTarget::WeeklyTask {
                index: task_index,
            }));
            ui.close();
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn compact_card(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    entries: &HashMap<&str, &WeekEntry>,
    task_index: usize,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
) {
    let task = &doc.tasks[task_index];
    let status = status_of(task, entries);
    let entry = entries.get(task.id.as_str()).copied();
    let next_plan = next_plan_for(doc, &task.id, week_now);
    let group = if task.group_id.is_empty() || doc.group_name(&task.group_id).is_empty() {
        "未分组".to_string()
    } else {
        doc.group_name(&task.group_id).to_string()
    };
    let top_text = format!("{} · {}", task.code.trim(), group);
    let name_text = task.name.trim().to_string();
    let focus_label = if matches!(status, WeekStatus::Watch | WeekStatus::Lag)
        && entry.is_some_and(|e| !e.exec.trim().is_empty())
    {
        "情况"
    } else {
        "计划"
    };
    let focus_text = if focus_label == "情况" {
        entry.map(|e| e.exec.trim().to_string()).unwrap_or_default()
    } else {
        entry.map(|e| e.plan.trim().to_string()).unwrap_or_default()
    };
    let focus_line = format!(
        "{focus_label}：{}",
        if focus_text.is_empty() {
            "未填写"
        } else {
            &focus_text
        }
    );
    let next_line = format!("下周：{next_plan}");

    let frame = egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(5))
        .inner_margin(egui::Margin::same(8));
    let response =
        theme::clickable_card(ui, ("weekly_owner_compact", &task.id), frame, false, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            egui::containers::Sides::new()
                .shrink_left()
                .height(22.0)
                .show(
                    ui,
                    |left_ui| {
                        left_ui
                            .add(
                                egui::Label::new(
                                    egui::RichText::new(&top_text)
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text()),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&top_text);
                    },
                    |right_ui| {
                        week_status_badge(right_ui, status);
                    },
                );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&name_text)
                        .strong()
                        .color(theme::text()),
                )
                .truncate(),
            )
            .on_hover_text(&name_text);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&focus_line)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text()),
                )
                .truncate(),
            )
            .on_hover_text(&focus_line);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&next_line)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .truncate(),
            )
            .on_hover_text(&next_line);
        })
        .response;

    if response.clicked() {
        let default_entry = WeekEntry::default();
        let next = doc
            .entry(&task.id, &shift_week_start(week_now, 7))
            .map(|entry| entry.plan.clone())
            .unwrap_or_default();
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
        archived,
        pending_modal,
        archive_task,
    );
}

#[allow(clippy::too_many_arguments)]
fn large_card(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    entries: &HashMap<&str, &WeekEntry>,
    task_index: usize,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
) {
    let task = &doc.tasks[task_index];
    let status = status_of(task, entries);
    let entry = entries.get(task.id.as_str()).copied();
    let next_plan = next_plan_for(doc, &task.id, week_now);
    let group = if task.group_id.is_empty() || doc.group_name(&task.group_id).is_empty() {
        "未分组".to_string()
    } else {
        doc.group_name(&task.group_id).to_string()
    };
    let names = week_task_owner_names(task);
    let owners = if names.is_empty() {
        "未指派".to_string()
    } else {
        names.join("、")
    };
    let owners_raw = task.owners.join("、");
    let meta_tip = format!(
        "来源：{}\n负责人：{}",
        if task.source.trim().is_empty() {
            "未填写"
        } else {
            task.source.trim()
        },
        if owners_raw.is_empty() {
            &owners
        } else {
            &owners_raw
        }
    );
    let top_text = format!("{} · {}", task.code.trim(), group);
    let name_text = task.name.trim().to_string();
    let source_text = format!(
        "来源：{}",
        if task.source.trim().is_empty() {
            "未填写"
        } else {
            task.source.trim()
        }
    );
    let plan_text = format!(
        "本周计划：{}",
        entry
            .filter(|e| !e.plan.trim().is_empty())
            .map(|e| e.plan.trim())
            .unwrap_or("未填写")
    );
    let exec_text = format!(
        "本周情况：{}",
        entry
            .filter(|e| !e.exec.trim().is_empty())
            .map(|e| e.exec.trim())
            .unwrap_or("尚未填写本周执行情况")
    );
    let next_text = format!("下周计划：{next_plan}");

    let frame = egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::same(10));
    let response =
        theme::clickable_card(ui, ("weekly_owner_large", &task.id), frame, false, |ui| {
            // Frame 内铺满可用宽，不手减 24/38 像素，左右内边距对称。
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            egui::containers::Sides::new()
                .shrink_left()
                .height(22.0)
                .show(
                    ui,
                    |left_ui| {
                        left_ui
                            .add(
                                egui::Label::new(
                                    egui::RichText::new(&top_text)
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text()),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&top_text);
                    },
                    |right_ui| {
                        week_status_badge(right_ui, status);
                    },
                );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&name_text)
                        .strong()
                        .color(theme::text()),
                )
                .truncate(),
            )
            .on_hover_text(&name_text);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&source_text)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .truncate(),
            )
            .on_hover_text(meta_tip);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&plan_text)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text()),
                )
                .truncate(),
            )
            .on_hover_text(&plan_text);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&exec_text)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text()),
                )
                .truncate(),
            )
            .on_hover_text(&exec_text);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&next_text)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .truncate(),
            )
            .on_hover_text(&next_text);
        })
        .response;

    if response.clicked() {
        let default_entry = WeekEntry::default();
        let next = doc
            .entry(&task.id, &shift_week_start(week_now, 7))
            .map(|entry| entry.plan.clone())
            .unwrap_or_default();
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
        archived,
        pending_modal,
        archive_task,
    );
}

#[allow(clippy::too_many_arguments)]
fn show_personal(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    column: &OwnerColumn,
    entries: &HashMap<&str, &WeekEntry>,
    filter: &mut WeeklyFilter,
    status_filter: &mut String,
    owner_page: &mut usize,
    owner_selected: &mut Option<String>,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
) {
    let counts = counts_for(&column.indices, doc, entries);
    let focus = egui::Frame::new()
        .fill(theme::surface_sunk())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::symmetric(12, 8));
    focus.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(&column.info.short)
                    .strong()
                    .size(theme::font_sizes::BODY)
                    .color(theme::text()),
            );
            if !column.info.role.is_empty() {
                ui.label(
                    egui::RichText::new(&column.info.role)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                );
            }
            ui.separator();
            ui.label(
                egui::RichText::new(format!("负责任务 {} 项", column.indices.len()))
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text()),
            );
            count_badge(ui, WeekStatus::Normal, counts.normal);
            count_badge(ui, WeekStatus::Watch, counts.watch);
            count_badge(ui, WeekStatus::Lag, counts.lag);
            count_badge(ui, WeekStatus::None, counts.none);
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::ArrowLeft,
                    "返回全部责任人",
                ))
                .clicked()
            {
                *owner_selected = None;
                *owner_page = 0;
            }
        });
    });
    ui.add_space(6.0);

    if column.indices.is_empty() {
        egui::Frame::new()
            .fill(theme::surface())
            .stroke(egui::Stroke::new(1.0, theme::border()))
            .corner_radius(theme::chrome_radius(6))
            .inner_margin(egui::Margin::symmetric(16, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new("这位责任人在当前筛选下没有任务")
                        .strong()
                        .color(theme::text()),
                );
                ui.label(
                    egui::RichText::new("可能是组别、状态或关键词筛选暂时排除了此人的任务。")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(theme::secondary_icon_button(
                            theme::Icon::User,
                            "查看全部责任人",
                        ))
                        .clicked()
                    {
                        *owner_selected = None;
                        *owner_page = 0;
                    }
                    if ui
                        .add(theme::secondary_icon_button(
                            theme::Icon::SearchClear,
                            "清除筛选",
                        ))
                        .clicked()
                    {
                        clear_filter_text_and_status(filter, status_filter);
                    }
                });
            });
        return;
    }

    let pages = column.indices.len().div_ceil(OWNER_PAGE_SIZE).max(1);
    *owner_page = (*owner_page).min(pages - 1);
    let from = *owner_page * OWNER_PAGE_SIZE;
    let to = (from + OWNER_PAGE_SIZE).min(column.indices.len());
    let avail_w = ui.available_width();
    let (columns, card_width) = personal_card_metrics(avail_w);
    let gap = 10.0;
    egui::ScrollArea::vertical()
        .id_salt("weekly_owner_personal_v")
        .max_height((ui.available_height() - 40.0).max(80.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new(("weekly_owner_personal_grid", &column.info.key))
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
                                archived,
                                pending_modal,
                                archive_task,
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
    // 分页栏高度固定，pages <= 1 时不摆低对比禁用按钮。
    let page_info = format!("第 {} / {} 页", *owner_page + 1, pages);
    egui::containers::Sides::new()
        .shrink_left()
        .height(30.0)
        .show(
            ui,
            |left_ui| {
                left_ui.label(
                    egui::RichText::new(format!(
                        "第 {}–{} 项，共 {} 项",
                        from + 1,
                        to,
                        column.indices.len()
                    ))
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
                );
            },
            |right_ui| {
                if pages <= 1 {
                    right_ui.label(
                        egui::RichText::new(page_info.clone())
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    );
                } else {
                    // right_ui 本身是 right_to_left：按 下一页 -> 页码 -> 上一页 写入即左到右展示。
                    if right_ui
                        .add_enabled(
                            *owner_page + 1 < pages,
                            theme::icon_text_button(theme::Icon::ChevronRight, "下一页"),
                        )
                        .clicked()
                    {
                        *owner_page += 1;
                    }
                    right_ui.label(
                        egui::RichText::new(page_info)
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text()),
                    );
                    if right_ui
                        .add_enabled(
                            *owner_page > 0,
                            theme::icon_text_button(theme::Icon::ChevronLeft, "上一页"),
                        )
                        .clicked()
                    {
                        *owner_page = (*owner_page).saturating_sub(1);
                    }
                }
            },
        );
}

fn clear_filter_text_and_status(filter: &mut WeeklyFilter, status_filter: &mut String) {
    *filter = WeeklyFilter::default();
    status_filter.clear();
}

#[allow(clippy::too_many_arguments)]
fn empty_state(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    message: &str,
    filter: &mut WeeklyFilter,
    status_filter: &mut String,
    group_tab: Option<&str>,
    archived: bool,
    pending_modal: &mut Option<Modal>,
) {
    ui.add_space(14.0);
    egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(8))
        .inner_margin(egui::Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(24.0, 28.0), egui::Sense::hover());
                theme::Icon::FolderOpen
                    .image_sized(24.0)
                    .tint(theme::text_soft())
                    .paint_at(
                        ui,
                        egui::Rect::from_center_size(icon_rect.center(), egui::vec2(24.0, 24.0)),
                    );
                ui.label(
                    egui::RichText::new(message)
                        .strong()
                        .size(theme::font_sizes::BODY)
                        .color(theme::text()),
                );
                ui.label(
                    egui::RichText::new("可以切换组别、清除状态筛选或修改搜索词后再查看。")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                );
                ui.add_space(8.0);
            });
            ui.horizontal_centered(|ui| {
                if ui
                    .add(theme::secondary_icon_button(
                        theme::Icon::SearchClear,
                        "清除筛选",
                    ))
                    .clicked()
                {
                    clear_filter_text_and_status(filter, status_filter);
                }
                if !archived
                    && ui
                        .add(theme::secondary_icon_button(theme::Icon::Plus, "新建任务"))
                        .clicked()
                {
                    let gid = group_tab
                        .map(|g| {
                            if g.is_empty() || g == crate::work_plan::UNGROUPED_GROUP_KEY {
                                String::new()
                            } else {
                                g.to_string()
                            }
                        })
                        .or_else(|| doc.groups.first().map(|g| g.id.clone()))
                        .unwrap_or_default();
                    *pending_modal = Some(new_task_modal(doc, &gid, week_now));
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::WeekGroup;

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

    fn doc_with_tasks(tasks: Vec<WeekTask>) -> WeeklyDoc {
        let mut doc = WeeklyDoc::default();
        doc.groups.push(WeekGroup {
            id: "teaching".into(),
            name: "教学运行".into(),
        });
        doc.tasks = tasks;
        doc
    }

    fn entries_for<'a>(doc: &'a WeeklyDoc, week: &str) -> HashMap<&'a str, &'a WeekEntry> {
        current_entries(doc, week)
    }

    #[test]
    fn owner_grouping_dedups_names_and_sorts_by_weekly_severity() {
        let mut doc = doc_with_tasks(vec![
            task("t1", "1-1", &["周明（教学运行科）", "林悦"]),
            task("t2", "1-2", &["周明（教学运行科）"]),
            task("t3", "1-3", &["高远"]),
        ]);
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
        let entries = entries_for(&doc, week);
        let base = vec![0, 1, 2];
        let columns = build_owner_columns(&doc, &base, None, &entries);
        assert_eq!(
            columns
                .iter()
                .map(|c| c.info.short.as_str())
                .collect::<Vec<_>>(),
            vec!["周明", "林悦", "高远"]
        );
        assert_eq!(columns[0].info.role, "教学运行科");
        assert_eq!(sort_by_severity(&[0, 1, 2], &doc, &entries), vec![1, 2, 0]);
        let counts = counts_for(&[0, 1, 2], &doc, &entries);
        assert_eq!(
            (
                counts.total,
                counts.normal,
                counts.watch,
                counts.lag,
                counts.none
            ),
            (3, 1, 1, 1, 0)
        );
        assert_eq!(
            counts.normal + counts.watch + counts.lag + counts.none,
            counts.total
        );
    }

    #[test]
    fn unassigned_bucket_and_exact_name_matching_are_isolated() {
        let week = "2026-11-02";
        let mut doc = doc_with_tasks(vec![
            task("a", "1", &["王敏"]),
            task("b", "2", &["王敏华"]),
            task("c", "3", &[]),
            task("d", "4", &["  、  "]),
        ]);
        for id in ["a", "b", "c", "d"] {
            doc.entries.push(WeekEntry {
                task_id: id.into(),
                week_start: week.into(),
                plan: format!("{id} 计划"),
                ..Default::default()
            });
        }
        let entries = entries_for(&doc, week);
        let base = vec![0, 1, 2, 3];

        // 王敏 与 王敏华 精确分开，不互相串列
        let wang_min_key = owner_identity_key("王敏");
        let cols = build_owner_columns(&doc, &base, Some(&wang_min_key), &entries);
        let wang_min_col = cols
            .iter()
            .find(|c| c.info.key == wang_min_key)
            .expect("应有王敏列");
        assert_eq!(wang_min_col.indices, vec![0]);
        assert!(!wang_min_col.indices.contains(&1));

        // 未指派桶收拢空 owners 与全分隔符空白 owners
        let unassigned = cols
            .iter()
            .find(|c| c.info.key == UNASSIGNED_OWNER_KEY)
            .expect("应有未指派列");
        assert_eq!(unassigned.indices, vec![2, 3]);
        assert_eq!(unassigned.info.short, "未指派");

        // 即使筛选后未指派为 0，只要当前选中未指派 key 就保留该虚拟列
        let only_a = build_owner_columns(&doc, &[0], Some(UNASSIGNED_OWNER_KEY), &entries);
        assert!(
            only_a
                .iter()
                .any(|c| c.info.key == UNASSIGNED_OWNER_KEY && c.indices.is_empty()),
            "选中的未指派页签筛选到 0 时仍保留"
        );
    }

    #[test]
    fn filtered_base_produces_only_present_people_and_keeps_same_name_roles_apart() {
        let doc = doc_with_tasks(vec![
            task("p1", "1", &["张伟（教务处）"]),
            task("p2", "2", &["张伟（后勤处）"]),
            task("p3", "3", &["张三、李四"]),
            task("p4", "4", &["赵钱", "孙李", "周武"]),
        ]);
        let entries = current_entries(&doc, "2026-11-02");

        // 50 人里筛选后只剩 1 人（下标 0）有任务 -> 只产生 1 个列，没有 49 个 0 列、无未指派列
        let mut big_doc = doc.clone();
        big_doc.tasks = (0..50)
            .map(|i| {
                let owner = format!("人员{i}（处室{i}）");
                task(&format!("t{i}"), &format!("{i}"), &[owner.as_str()])
            })
            .collect();
        let one_col = build_owner_columns(&big_doc, &[0], None, &entries);
        assert_eq!(one_col.len(), 1);
        assert_eq!(one_col[0].indices, vec![0]);

        // 同名不同角色分 2 列
        let cols = build_owner_columns(&doc, &[0, 1], None, &entries);
        assert_eq!(cols.len(), 2);
        assert_ne!(cols[0].info.key, cols[1].info.key);
        assert!(cols.iter().all(|c| c.indices.len() == 1));

        // 顿号多人拆开归入各人列，不产生「张三、李四」假人列
        let multi = build_owner_columns(&doc, &[2], None, &entries);
        assert_eq!(
            multi
                .iter()
                .map(|c| c.info.short.as_str())
                .collect::<Vec<_>>(),
            vec!["张三", "李四"]
        );

        // 选中的人后续筛选为 0 项时保留选中列；同名短注可区分
        let missing_key = owner_identity_key("孙八（校外）");
        let kept = build_owner_columns(&doc, &[2], Some(&missing_key), &entries);
        let kept_col = kept.iter().find(|c| c.info.key == missing_key).unwrap();
        assert!(kept_col.indices.is_empty());
        assert_eq!(kept_col.info.short, "孙八");
        assert_eq!(kept_col.info.role, "校外");

        let dup_labels: Vec<String> = cols
            .iter()
            .map(|c| owner_display_label(&c.info, &cols))
            .collect();
        assert_ne!(dup_labels[0], dup_labels[1]);

        // 纯计数和与总数恒等
        let c = counts_for(&[0, 1, 2], &doc, &entries);
        assert_eq!(c.normal + c.watch + c.lag + c.none, c.total);
    }

    #[test]
    fn owner_column_and_card_geometry_fill_without_fake_hscroll() {
        // 3 列在 1200 可用宽下应弹性超过 262，总宽不超过可用宽
        let (cw, tw) = owner_column_width(1200.0, 3);
        assert!(cw > 262.0);
        assert!(tw <= 1200.0);
        assert!((tw - (1200.0 - SCROLLBAR_RESERVE)).abs() < 0.01);

        // 紧凑 760 内宽下 3 列同样铺满无超宽
        let (cw_small, tw_small) = owner_column_width(760.0, 3);
        assert!(cw_small > 200.0);
        assert!(tw_small <= 760.0);

        // 列数很多时按最小宽受控横滚
        let (cw_many, tw_many) = owner_column_width(1200.0, 40);
        assert_eq!(cw_many, MIN_COL_W);
        assert!(tw_many > 1200.0);

        // 个人视图断点 700
        assert_eq!(personal_card_metrics(699.0).0, 1);
        assert_eq!(personal_card_metrics(700.0).0, 2);
        assert_eq!(personal_card_metrics(1280.0).0, 2);
    }
}
