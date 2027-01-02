//! 周工作计划标签页：按周表 / 周矩阵 / 按任务看周 / 责任人四视图 + 编辑 / 版本弹窗。
//!
//! 四视图与导出共用 [`effective_weekly_filter`] + `WeeklyFilter::matches_in_week` 作为唯一
//! 任务筛选谓词（按当前选中 `tab.week` 判定状态）；人员页签选择独立在 `owner_selected`，
//! 归档计划只读查看，所有写回按稳定 UUID 定位并先在副本上校验成功后再落盘。

use super::grid::{self, Col, HEADER_H};
use super::{
    Action, DeleteTarget, LoadedDoc, Modal, ModalChoice, PlanTab, State, TOOL_H, WeeklyView,
    band_child_ui, band_right_child_ui, compact_segmented, compact_selected_label, filter_tag,
    fixed_text_area, floating_modal, modal_body_height, modal_buttons, modal_buttons_with,
    modal_close_only_buttons, modal_delete_buttons, seg_labels_width, selected_label,
    split_band_rects, status_badge, tool_action_button, tool_divider, tool_field, tool_icon_button,
    toolbar_split,
};
use crate::theme;
use crate::time_util::Datelike;
use crate::work_plan::{
    Store, UNASSIGNED_OWNER_KEY, UNGROUPED_GROUP_KEY, WeekEntry, WeekStatus, WeekTask, WeeklyDoc,
    WeeklyExportOptions, WeeklyFilter, owner_identity_key, owner_short_name, split_owner_names,
    week, week_task_owner_names,
};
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
    Col::new("状态", 70.0, true),
];

/// 840 宽紧凑窗口仍能完整放下七列的可读下限；状态列留足两字胶囊宽。
const WEEK_MIN_COLS: [f32; 7] = [40.0, 108.0, 178.0, 68.0, 158.0, 168.0, 60.0];

const TIMELINE_COLS: [Col; 5] = [
    Col::new("周次", 175.0, false),
    Col::new("任务要求", 300.0, false),
    Col::new("本周情况", 300.0, false),
    Col::new("下周计划", 300.0, false),
    Col::new("状态", 70.0, true),
];

/// 840 宽紧凑窗口仍能完整放下周次标签与四列正文的可读下限。
const TIMELINE_MIN_COLS: [f32; 5] = [172.0, 184.0, 184.0, 184.0, 60.0];

const MATRIX_STRIP_H: f32 = 18.0;
const MATRIX_ROW_MIN_H: f32 = 42.0;
const MATRIX_WEEKS_IN_WINDOW: usize = 7;

// ── 统一筛选谓词与 CRUD 纯函数 ─────────────────────────────────────────────

/// 组别 tab 原始 id 转精确 `group_id` 筛选值：未分组 tab 的 `""` 映射为 `UNGROUPED_GROUP_KEY`。
fn group_tab_filter_key(tab_id: &str) -> &str {
    if tab_id.is_empty() {
        UNGROUPED_GROUP_KEY
    } else {
        tab_id
    }
}

/// Timeline 下拉选择的组名精确映射 group.id（绝不 contains 串到相近组名）。
fn timeline_exact_group_id(doc: &WeeklyDoc, filter_group: &str) -> Option<String> {
    let name = filter_group.trim();
    if name.is_empty() {
        return None;
    }
    doc.groups
        .iter()
        .find(|group| group.name == name)
        .map(|group| group.id.clone())
}

/// 构造四视图与导出共用的自包含 `WeeklyFilter`（直接交给 `matches_in_week`）。
pub(super) fn effective_weekly_filter(
    doc: &WeeklyDoc,
    view: WeeklyView,
    selected_group_tab_id: Option<&str>,
    filter: &WeeklyFilter,
    status_filter: &str,
    owner_selected: Option<&str>,
) -> WeeklyFilter {
    let mut out = filter.clone();
    if view == WeeklyView::Timeline {
        let group_name = filter.group.trim();
        if group_name.is_empty() {
            out.group_id.clear();
            out.group.clear();
        } else if let Some(gid) = timeline_exact_group_id(doc, group_name) {
            out.group_id = gid;
            out.group.clear();
        } else {
            // 下拉只会有真实组名或空；万一残留失效组名，用不可能匹配的 id 阻断子串误匹配。
            out.group_id = format!("\u{1e}missing-group:{group_name}");
            out.group.clear();
        }
    } else {
        match selected_group_tab_id {
            Some(gid) => {
                out.group_id = if gid.is_empty() {
                    UNGROUPED_GROUP_KEY.to_string()
                } else {
                    gid.to_string()
                };
                out.group.clear();
            }
            None => {
                out.group_id.clear();
                out.group.clear();
            }
        }
    }
    out.week_status = status_filter.trim().to_string();
    if view == WeeklyView::Owner
        && let Some(key) = owner_selected
    {
        out.owner_exact = key.to_string();
    } else {
        out.owner_exact.clear();
    }
    // out.owner 保留筛选条原始模糊输入；Owner 隐藏输入框也不清除它。
    out
}

/// 单任务可见性判断（与四视图列表、`matches_in_week` 完全一致）。
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn weekly_task_visible(
    doc: &WeeklyDoc,
    task: &WeekTask,
    view: WeeklyView,
    selected_group_tab_id: Option<&str>,
    filter: &WeeklyFilter,
    status_filter: &str,
    owner_selected: Option<&str>,
    week_now: &str,
) -> bool {
    effective_weekly_filter(
        doc,
        view,
        selected_group_tab_id,
        filter,
        status_filter,
        owner_selected,
    )
    .matches_in_week(doc, task, week_now)
}

/// 清空筛选条文本与状态筛选；不触碰 `owner_selected`、组别 tab 或 `timeline_task`。
fn reset_weekly_filter_fields(filter: &mut WeeklyFilter, status_filter: &mut String) {
    *filter = WeeklyFilter::default();
    status_filter.clear();
}

fn current_group_filter_id(
    doc: &WeeklyDoc,
    view: WeeklyView,
    group_tab_idx: usize,
) -> Option<String> {
    if view == WeeklyView::Timeline {
        return None;
    }
    weekly_group_tabs(doc)
        .get(group_tab_idx)
        .map(|(id, _, _)| group_tab_filter_key(id).to_string())
}

fn clean_owner_list(raw_owners: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in raw_owners {
        for name in split_owner_names(raw) {
            let name = name.trim();
            if !name.is_empty() && !out.iter().any(|item: &String| item == name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// 严格按稳定任务 id 写回周任务与本周/下周填报：先在克隆副本上完成全部校验与修改，
/// 成功才整体替换 `doc`，绝不原地半截失败或越界 push 假新增。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_week_task_save(
    doc: &mut WeeklyDoc,
    editing: Option<usize>,
    draft: &WeekTask,
    week: &str,
    plan: &str,
    exec: &str,
    next_plan: &str,
    status: WeekStatus,
    original_task_id: Option<&str>,
) -> Result<(), String> {
    if draft.name.trim().is_empty() {
        return Err("任务名称不能为空".into());
    }
    if week::parse_date(week.trim()).is_none() {
        return Err(format!(
            "周次「{week}」不是有效日期，请使用 YYYY-MM-DD 格式（例如 2026-11-02）"
        ));
    }
    let week_start = week::normalize_week_start(week);
    if week::week_bounds(&week_start).is_none() {
        return Err(format!("周次「{week}」无法定位到有效周一日期"));
    }
    let group_id = draft.group_id.trim();
    if !group_id.is_empty() && !doc.groups.iter().any(|group| group.id == group_id) {
        return Err("所选组别已不存在，请重新选择组别".into());
    }

    let mut work = doc.clone();
    let owners = clean_owner_list(&draft.owners);
    let task_id: String;

    match editing {
        Some(_) => {
            let lookup_id = original_task_id
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| draft.id.trim());
            if lookup_id.is_empty() {
                return Err("缺少原周任务标识，请关闭弹窗后重试".into());
            }
            let Some(index) = work.tasks.iter().position(|task| task.id == lookup_id) else {
                return Err("原周任务已被删除，请关闭弹窗后重试".into());
            };
            task_id = work.tasks[index].id.clone();
            let archived = work.tasks[index].archived;
            work.tasks[index] = WeekTask {
                id: task_id.clone(),
                group_id: group_id.to_string(),
                code: draft.code.trim().to_string(),
                name: draft.name.trim().to_string(),
                source: draft.source.trim().to_string(),
                owners,
                archived,
            };
        }
        None => {
            let mut new_task = draft.clone();
            if new_task.id.trim().is_empty() || work.tasks.iter().any(|t| t.id == new_task.id) {
                new_task.id = uuid::Uuid::new_v4().to_string();
            }
            new_task.group_id = group_id.to_string();
            new_task.code = new_task.code.trim().to_string();
            new_task.name = new_task.name.trim().to_string();
            new_task.source = new_task.source.trim().to_string();
            new_task.owners = owners;
            new_task.archived = false;
            task_id = new_task.id.clone();
            work.tasks.push(new_task);
        }
    }

    // 本周 entry（plan/exec/status）
    let found_current = work.entries.iter().position(|e| {
        e.task_id == task_id && week::normalize_week_start(&e.week_start) == week_start
    });
    if let Some(index) = found_current {
        let entry = &mut work.entries[index];
        entry.week_start = week_start.clone();
        entry.plan = plan.to_string();
        entry.exec = exec.to_string();
        entry.status = status;
    } else {
        work.entries.push(WeekEntry {
            task_id: task_id.clone(),
            week_start: week_start.clone(),
            plan: plan.to_string(),
            exec: exec.to_string(),
            status,
        });
    }

    // 下周 plan（保留下周已有的 exec / status）
    let next_week = shift_week_start(&week_start, 7);
    if let Some(next) = work
        .entries
        .iter_mut()
        .find(|e| e.task_id == task_id && week::normalize_week_start(&e.week_start) == next_week)
    {
        next.plan = if next_plan.trim().is_empty() {
            String::new()
        } else {
            next_plan.to_string()
        };
    } else if !next_plan.trim().is_empty() {
        work.entries.push(WeekEntry {
            task_id: task_id.clone(),
            week_start: next_week,
            plan: next_plan.to_string(),
            ..WeekEntry::default()
        });
    }

    work.normalize_entries();
    *doc = work;
    Ok(())
}

/// 组别新增/改名纯函数：按稳定组 id 定位，重名或目标已删返回 Err 而不动 `doc`。
pub(super) fn apply_group_save(
    doc: &mut WeeklyDoc,
    editing: Option<usize>,
    name: &str,
    original_group_id: Option<&str>,
) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("组别名称不能为空".into());
    }
    let mut work = doc.clone();
    match editing {
        Some(index) => {
            let lookup = original_group_id
                .map(str::to_string)
                .or_else(|| work.groups.get(index).map(|group| group.id.clone()))
                .ok_or_else(|| "原组别已不存在，请关闭弹窗后重试".to_string())?;
            let Some(pos) = work.groups.iter().position(|group| group.id == lookup) else {
                return Err("原组别已被其它窗口删除，请关闭弹窗后重试".into());
            };
            if work
                .groups
                .iter()
                .enumerate()
                .any(|(i, group)| i != pos && group.name.trim() == trimmed)
            {
                return Err("已有同名组别".into());
            }
            work.groups[pos].name = trimmed.to_string();
        }
        None => {
            if work.groups.iter().any(|group| group.name.trim() == trimmed) {
                return Err("已有同名组别".into());
            }
            work.groups.push(crate::work_plan::WeekGroup {
                id: uuid::Uuid::new_v4().to_string(),
                name: trimmed.to_string(),
            });
        }
    }
    *doc = work;
    Ok(())
}

/// 组别删除纯规则：只按未归档任务数阻断；组内仅有已归档任务时允许删除，
/// 残留的归档任务移到未分组（`group_id = ""`）且保持 `archived = true`。
fn group_active_task_count(doc: &WeeklyDoc, group_id: &str) -> usize {
    doc.tasks
        .iter()
        .filter(|task| !task.archived && task.group_id == group_id)
        .count()
}

fn apply_delete_group_by_id(doc: &mut WeeklyDoc, group_id: &str) -> bool {
    let Some(index) = doc.groups.iter().position(|group| group.id == group_id) else {
        return false;
    };
    if group_active_task_count(doc, group_id) > 0 {
        return false;
    }
    doc.groups.remove(index);
    for task in &mut doc.tasks {
        if task.group_id == group_id {
            task.group_id.clear();
        }
    }
    true
}

fn apply_delete_task_by_id(doc: &mut WeeklyDoc, task_id: &str) -> bool {
    if let Some(index) = doc.tasks.iter().position(|task| task.id == task_id) {
        apply_delete_target(doc, &DeleteTarget::WeeklyTask { index })
    } else {
        false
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
            if let Some(group) = doc.groups.get(*index) {
                let gid = group.id.clone();
                apply_delete_group_by_id(doc, &gid)
            } else {
                false
            }
        }
        DeleteTarget::RoadmapCategory { .. }
        | DeleteTarget::RoadmapTask { .. }
        | DeleteTarget::RoadmapNode { .. } => false,
    }
}

/// 翻转任务的 `WeekTask.archived`（在副本上确认找到才写回）。
pub(super) fn set_week_task_archived(doc: &mut WeeklyDoc, task_id: &str, archived: bool) -> bool {
    let mut work = doc.clone();
    let Some(task) = work.tasks.iter_mut().find(|task| task.id == task_id) else {
        return false;
    };
    task.archived = archived;
    *doc = work;
    true
}

// ── 周矩阵纯几何 / 日期辅助 ────────────────────────────────────────────────

/// 以 `week_now`（当前周周一）为中心的前 3 周 + 当前周 + 后 3 周共连续 7 周。
pub(super) fn matrix_window_weeks(week_now: &str) -> Vec<String> {
    let today = crate::time_util::Local::now().date_naive();
    let center = week::parse_date(week_now)
        .map(week::monday_of)
        .unwrap_or_else(|| week::monday_of(today));
    (-3..=3)
        .map(|offset| week::format_date(week::add_days(center, offset * 7)))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MatrixMonthBand {
    pub start: usize,
    pub end: usize,
    pub year: i32,
    pub month: u32,
}

/// 月份带按每周周四归月（与 ISO 周历年一致：2025-12-29 周一的周四是 2026-01-01，归 2026 年 1 月）。
pub(super) fn matrix_month_bands(weeks: &[String]) -> Vec<MatrixMonthBand> {
    let mut bands: Vec<MatrixMonthBand> = Vec::new();
    for (index, week_start) in weeks.iter().enumerate() {
        let Some((monday, _)) = week::week_bounds(week_start) else {
            continue;
        };
        let thursday = week::add_days(monday, 3);
        let (year, month) = (thursday.year(), thursday.month());
        if let Some(last) = bands.last_mut()
            && last.year == year
            && last.month == month
        {
            last.end = index + 1;
        } else {
            bands.push(MatrixMonthBand {
                start: index,
                end: index + 1,
                year,
                month,
            });
        }
    }
    bands
}

/// 月份带文字：窗口首带或与上一带跨年写年份；宽度不足时缩写两位年份，绝不串年。
pub(super) fn month_band_label(bands: &[MatrixMonthBand], index: usize, band_w: f32) -> String {
    let Some(band) = bands.get(index) else {
        return String::new();
    };
    let show_year = index == 0 || bands[index - 1].year != band.year;
    if !show_year {
        return format!("{}月", band.month);
    }
    if band_w >= 86.0 {
        format!("{}年{}月", band.year, band.month)
    } else {
        format!("{}年{}月", band.year % 100, band.month)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct MatrixGeom {
    pub left_w: f32,
    pub code_w: f32,
    pub name_w: f32,
    pub stage_w: f32,
    pub week_w: f32,
    pub total_w: f32,
    pub header_top_h: f32,
    pub header_h: f32,
}

/// 冻结左列（编号 + 任务/负责人 + 阶段）与右侧 7 周自适应列宽：
/// 1280 与 840 内宽下 7 周总宽都不超过可用净宽（扣除竖滚动条预留 12px），首屏全显。
pub(super) fn matrix_geometry(avail_w: f32) -> MatrixGeom {
    let wide = avail_w >= 1000.0;
    let left_w: f32 = if wide { 236.0 } else { 188.0 };
    let code_w: f32 = if wide { 44.0 } else { 38.0 };
    let stage_w: f32 = if wide { 38.0 } else { 36.0 };
    let name_w = (left_w - code_w - stage_w).max(80.0);
    let usable_view_w = (avail_w - left_w - 12.0).max(MATRIX_WEEKS_IN_WINDOW as f32 * 80.0);
    let week_w = (usable_view_w / MATRIX_WEEKS_IN_WINDOW as f32).max(80.0);
    let total_w = left_w + week_w * MATRIX_WEEKS_IN_WINDOW as f32;
    MatrixGeom {
        left_w,
        code_w,
        name_w,
        stage_w,
        week_w,
        total_w,
        header_top_h: 26.0,
        header_h: 54.0,
    }
}

fn matrix_week_header_label(week_start: &str, week_w: f32, ui: &egui::Ui) -> String {
    let Some((monday, _)) = week::week_bounds(week_start) else {
        return week_start.to_string();
    };
    let iso = week::iso_week_number(monday);
    let full = format!("{iso}周 {}", monday.format("%m-%d"));
    let short = format!("{iso}周");
    let minimal = format!("{iso}");
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    for candidate in [full, short, minimal] {
        let galley = ui
            .painter()
            .layout_no_wrap(candidate.clone(), font.clone(), theme::text());
        if galley.size().x <= week_w - 8.0 {
            return candidate;
        }
    }
    minimal_fallback(week_start)
}

fn minimal_fallback(week_start: &str) -> String {
    week::parse_date(week_start)
        .map(|d| week::iso_week_number(d).to_string())
        .unwrap_or_else(|| week_start.to_string())
}

// ── 页面主入口 ─────────────────────────────────────────────────────────────

pub(super) fn show(ui: &mut egui::Ui, store: &mut Store, tab: &mut PlanTab, state: &mut State) {
    #[cfg(test)]
    apply_weekly_debug_scene(ui, state, tab);

    let mut pending_modal: Option<Modal> = None;
    let mut export_matrix = false;
    let mut export_single = false;
    let mut archive_task: Option<String> = None;
    let mut clear_filters = false;

    {
        let LoadedDoc::Weekly(doc) = &mut tab.doc else {
            return;
        };
        let initial_tabs = weekly_group_tabs(doc);
        if tab.week_group_tab >= initial_tabs.len() {
            tab.week_group_tab = initial_tabs.len().saturating_sub(1);
        }
        let show_group_tabs = tab.view != WeeklyView::Timeline;
        // 新建默认组别：所有组别 tab 视图（含 Owner）都传当前组 id；未分组传 Some("") 而非 None，
        // 只有 Timeline 选了具体组名时才映射到该组 id，否则 None 回退第一组。
        let new_task_group: Option<String> = if show_group_tabs {
            initial_tabs
                .get(tab.week_group_tab)
                .map(|(id, _, _)| id.clone())
        } else {
            let name = tab.weekly_filter.group.trim();
            if name.is_empty() {
                None
            } else {
                timeline_exact_group_id(doc, name)
            }
        };
        let new_task_owner: Option<String> = if tab.view == WeeklyView::Owner {
            tab.owner_selected.as_deref().and_then(|key| {
                if key == UNASSIGNED_OWNER_KEY {
                    return None;
                }
                doc.tasks
                    .iter()
                    .filter(|task| !task.archived)
                    .flat_map(week_task_owner_names)
                    .find(|raw| owner_identity_key(raw) == key)
                    .or_else(|| {
                        doc.tasks
                            .iter()
                            .flat_map(week_task_owner_names)
                            .find(|raw| owner_identity_key(raw) == key)
                    })
                    .or_else(|| {
                        key.split_once('\u{1f}')
                            .map(|(short, _)| short.to_string())
                            .filter(|short| !short.is_empty())
                    })
            })
        } else {
            None
        };

        let previous_view = tab.view;
        let mut view = tab.view;
        let mut wrap_text = tab.wrap_text;
        let (effective_filter, selected_group_key, filter_active) = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                weekly_top_bar(
                    ui,
                    doc,
                    tab.archived,
                    &tab.week,
                    &mut view,
                    &mut wrap_text,
                    new_task_group.as_deref(),
                    new_task_owner.as_deref(),
                    &mut pending_modal,
                    &mut export_matrix,
                    &mut export_single,
                );
                tab.view = view;
                tab.wrap_text = wrap_text;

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

                week_filter_bar(
                    ui,
                    doc,
                    &mut tab.weekly_filter,
                    &mut tab.week_status_filter,
                    &mut tab.week,
                    tab.view,
                );

                let show_group_tabs_now = tab.view != WeeklyView::Timeline;
                if show_group_tabs_now {
                    group_status_bar(
                        ui,
                        doc,
                        tab.view,
                        &tabs,
                        &mut tab.week_group_tab,
                        &tab.week,
                        &tab.weekly_filter,
                        &mut tab.week_status_filter,
                        tab.archived,
                        &mut pending_modal,
                    );
                }
                let selected_group_key: Option<String> = if show_group_tabs_now {
                    tabs.get(tab.week_group_tab)
                        .map(|item| group_tab_filter_key(&item.0).to_string())
                } else {
                    None
                };

                let effective_filter = effective_weekly_filter(
                    doc,
                    tab.view,
                    selected_group_key.as_deref(),
                    &tab.weekly_filter,
                    &tab.week_status_filter,
                    tab.owner_selected.as_deref(),
                );
                let filter_active =
                    !tab.weekly_filter.is_empty() || !tab.week_status_filter.is_empty();

                if !show_group_tabs_now {
                    timeline_scope_bar(
                        ui,
                        doc,
                        &tab.week,
                        &tab.weekly_filter,
                        &mut tab.week_status_filter,
                        &mut tab.timeline_task,
                    );
                }
                ui.add_space(2.0);
                (effective_filter, selected_group_key, filter_active)
            })
            .inner;

        if tab.view == WeeklyView::Owner {
            let mut owner_page = tab.owner_page;
            let mut owner_selected = tab.owner_selected.clone();
            let week_now = tab.week.clone();
            owner::show(
                ui,
                doc,
                &week_now,
                &mut tab.weekly_filter,
                &mut tab.week_status_filter,
                selected_group_key.as_deref(),
                &mut owner_page,
                &mut owner_selected,
                tab.archived,
                &mut pending_modal,
                &mut archive_task,
            );
            tab.owner_page = owner_page;
            tab.owner_selected = owner_selected;
        } else {
            match tab.view {
                WeeklyView::Week => week_table(
                    ui,
                    doc,
                    &tab.week,
                    &effective_filter,
                    tab.archived,
                    tab.wrap_text,
                    selected_group_key.is_some(),
                    filter_active,
                    new_task_group.as_deref(),
                    &mut pending_modal,
                    &mut archive_task,
                    &mut clear_filters,
                ),
                WeeklyView::Matrix => matrix_table(
                    ui,
                    doc,
                    &tab.week,
                    &effective_filter,
                    tab.archived,
                    tab.wrap_text,
                    filter_active,
                    new_task_group.as_deref(),
                    &mut pending_modal,
                    &mut archive_task,
                    &mut clear_filters,
                ),
                WeeklyView::Timeline => {
                    let mut next_week: Option<String> = None;
                    let mut next_view: Option<WeeklyView> = None;
                    timeline_table(
                        ui,
                        doc,
                        &effective_filter,
                        &tab.week,
                        tab.archived,
                        tab.timeline_task.as_deref(),
                        &mut next_week,
                        &mut next_view,
                        tab.wrap_text,
                        filter_active,
                        new_task_group.as_deref(),
                        &mut pending_modal,
                        &mut archive_task,
                        &mut clear_filters,
                    );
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

    if clear_filters {
        reset_weekly_filter_fields(&mut tab.weekly_filter, &mut tab.week_status_filter);
    }
    if let Some(task_id) = archive_task {
        toggle_task_archive_now(store, tab, state, &task_id);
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
        let group_key = current_group_filter_id(doc, tab.view, tab.week_group_tab);
        let filter = effective_weekly_filter(
            doc,
            tab.view,
            group_key.as_deref(),
            &tab.weekly_filter,
            &tab.week_status_filter,
            tab.owner_selected.as_deref(),
        );
        state.action = Some(Action::ExportSingleWeek {
            doc: doc.clone(),
            week: tab.week.clone(),
            filter,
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

fn toggle_task_archive_now(store: &mut Store, tab: &mut PlanTab, state: &mut State, task_id: &str) {
    let next_archived = {
        let LoadedDoc::Weekly(doc) = &tab.doc else {
            return;
        };
        let Some(task) = doc.tasks.iter().find(|task| task.id == task_id) else {
            state.fail("该任务已被其它窗口删除，无法归档");
            return;
        };
        !task.archived
    };
    {
        let LoadedDoc::Weekly(doc) = &mut tab.doc else {
            return;
        };
        if !set_week_task_archived(doc, task_id, next_archived) {
            state.fail("归档任务失败：未找到目标任务");
            return;
        }
    }
    let comment = if next_archived {
        "归档周任务"
    } else {
        "恢复周任务"
    };
    match save_and_reload(store, tab, state, comment) {
        Ok(()) => {
            tab.modal_error = None;
            state.ok(if next_archived {
                "已归档周任务"
            } else {
                "已恢复周任务"
            });
        }
        Err(message) => {
            state.fail(message);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn weekly_top_bar(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    archived: bool,
    week_now: &str,
    view: &mut WeeklyView,
    wrap: &mut bool,
    default_group: Option<&str>,
    default_owner: Option<&str>,
    pending_modal: &mut Option<Modal>,
    export_matrix: &mut bool,
    export_single: &mut bool,
) {
    let title = if doc.title.trim().is_empty() {
        "未命名周工作台账"
    } else {
        doc.title.trim()
    };
    let supports_wrap = *view != WeeklyView::Owner;
    let view_labels = ["按周表", "周矩阵", "按任务看周", "责任人"];
    let view_w = seg_labels_width(ui, &view_labels);
    let wrap_w = if supports_wrap {
        seg_labels_width(ui, &["截断", "换行"]) + 4.0
    } else {
        0.0
    };
    let actions_w = if archived { 156.0 } else { 344.0 };

    let mut emit_actions_rtl = |ui: &mut egui::Ui| {
        let export_btn = tool_action_button(ui, theme::Icon::FileDown, "导出", false)
            .on_hover_text("导出周工作报表 Excel（周矩阵勾选周 / 当前周单周表）");
        egui::Popup::menu(&export_btn).show(|ui| {
            if ui
                .add(theme::menu_item(
                    theme::Icon::FileDown,
                    "周矩阵报表（勾选周）…",
                ))
                .clicked()
            {
                *export_matrix = true;
                ui.close();
            }
            if ui
                .add(theme::menu_item(
                    theme::Icon::Calendar,
                    "当前周单周表（六列）…",
                ))
                .clicked()
            {
                *export_single = true;
                ui.close();
            }
        });
        if tool_action_button(ui, theme::Icon::History, "版本", false)
            .on_hover_text("历史版本与回退")
            .clicked()
        {
            *pending_modal = Some(Modal::Versions {
                list: Vec::new(),
                confirm: None,
            });
        }
        if !archived {
            if tool_action_button(ui, theme::Icon::Edit, "元数据", false)
                .on_hover_text("编辑标题、备注与版本说明")
                .clicked()
            {
                *pending_modal = Some(Modal::Metadata {
                    title: doc.title.clone(),
                    note: doc.note.clone(),
                    comment: String::new(),
                });
            }
            if tool_action_button(ui, theme::Icon::Folder, "组别", false)
                .on_hover_text("管理组别（新增、改名、删除与恢复归档任务）")
                .clicked()
            {
                *pending_modal = Some(Modal::WeeklyGroup {
                    editing: None,
                    name: String::new(),
                });
            }
            if tool_action_button(ui, theme::Icon::Plus, "任务", true)
                .on_hover_text("新建周任务")
                .clicked()
            {
                let group_id = default_group
                    .map(str::to_string)
                    .or_else(|| doc.groups.first().map(|g| g.id.clone()))
                    .unwrap_or_default();
                let mut modal = new_task_modal(doc, &group_id, week_now);
                if let Modal::WeekTask { task, .. } = &mut modal
                    && let Some(owner) = default_owner
                {
                    task.owners = vec![owner.to_string()];
                }
                *pending_modal = Some(modal);
            }
        }
    };

    let emit_title = |ui: &mut egui::Ui, max_w: f32| {
        let chip_room = if archived { 130.0 } else { 84.0 };
        let title_w = (max_w - chip_room).max(48.0);
        ui.allocate_ui_with_layout(
            egui::vec2(title_w, TOOL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().interact_size.y = TOOL_H;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(title)
                            .size(15.0)
                            .strong()
                            .color(theme::text()),
                    )
                    .truncate(),
                )
                .on_hover_text(title);
            },
        );
        theme::chip(ui, "周工作计划", theme::text(), theme::accent_soft());
        if archived {
            status_badge(
                ui,
                "已归档",
                theme::text_soft(),
                theme::surface_sunk(),
                true,
                Some(theme::Icon::Archive),
            );
        }
    };

    let mut emit_views = |ui: &mut egui::Ui| {
        ui.spacing_mut().interact_size.y = TOOL_H;
        compact_segmented(ui, |ui| {
            for (value, label) in [
                (WeeklyView::Week, "按周表"),
                (WeeklyView::Matrix, "周矩阵"),
                (WeeklyView::Timeline, "按任务看周"),
                (WeeklyView::Owner, "责任人"),
            ] {
                if compact_selected_label(ui, *view == value, label).clicked() {
                    *view = value;
                }
            }
        });
        if *view != WeeklyView::Owner {
            tool_divider(ui);
            compact_segmented(ui, |ui| {
                if compact_selected_label(ui, !*wrap, "截断")
                    .on_hover_text("单行省略显示")
                    .clicked()
                {
                    *wrap = false;
                }
                if compact_selected_label(ui, *wrap, "换行")
                    .on_hover_text("自动换行显示全文")
                    .clicked()
                {
                    *wrap = true;
                }
            });
        }
    };

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let avail_w = ui.available_width();
        let single_min = view_w + wrap_w + actions_w + 250.0;
        if avail_w >= single_min {
            let right_w = actions_w;
            if let Some((band, l_rect, r_rect)) = split_band_rects(ui, 200.0, right_w, TOOL_H) {
                {
                    let mut l_ui = band_child_ui(ui, l_rect);
                    l_ui.spacing_mut().item_spacing.x = 6.0;
                    let title_room = (l_rect.width() - view_w - wrap_w - 34.0).max(80.0);
                    emit_title(&mut l_ui, title_room);
                    if title_room > 120.0 {
                        tool_divider(&mut l_ui);
                    }
                    emit_views(&mut l_ui);
                }
                {
                    let mut r_ui = band_right_child_ui(ui, r_rect);
                    emit_actions_rtl(&mut r_ui);
                }
                ui.advance_cursor_after_rect(band);
            }
        } else {
            toolbar_split(
                ui,
                110.0,
                actions_w,
                TOOL_H,
                |ui| {
                    let w = ui.available_width();
                    emit_title(ui, w);
                },
                |ui| emit_actions_rtl(ui),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = TOOL_H;
                emit_views(ui);
            });
        }
    });
}

fn new_task_modal(doc: &WeeklyDoc, group_id: &str, week_now: &str) -> Modal {
    Modal::WeekTask {
        editing: None,
        task: WeekTask {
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

/// 以指定周填报为起点复制成新任务：新 id、新组内编号、名称加“（副本）”。
/// 仍是“新建任务”弹窗，用户在保存前还能检查编号、组别与当周内容。
pub(super) fn duplicate_task_modal(
    doc: &WeeklyDoc,
    task: &WeekTask,
    week_now: &str,
    entry: &WeekEntry,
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

/// 周工作第 2 栏：周选择（上一周 / 选周 / 下一周 / 回到本周，矩阵视图附 7 周窗口平移）与筛选条件同一栏。
fn week_filter_bar(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    filter: &mut WeeklyFilter,
    status_filter: &mut String,
    week_now: &mut String,
    view: WeeklyView,
) {
    let today = crate::time_util::Local::now().date_naive();
    let this_week = week::format_date(week::monday_of(today));
    let show_group = view == WeeklyView::Timeline;
    let hide_owner = view == WeeklyView::Owner;
    let full_avail_w = ui.available_width();
    let roomy = full_avail_w >= 1080.0;
    let combo_w = if roomy {
        210.0
    } else if full_avail_w < 700.0 {
        176.0
    } else {
        196.0
    };

    let tw12 = |s: &str| {
        ui.painter()
            .layout_no_wrap(
                s.to_string(),
                egui::FontId::proportional(12.5),
                theme::text(),
            )
            .size()
            .x
    };
    let back_w = tw12("回到本周") + 26.0;
    // 周选择组显式宽度：在 horizontal_wrapped 中按真实宽度参与整组换行。
    let mut week_grp_w = 26.0 + combo_w + 26.0 + back_w + 5.0 * 4.0 + 20.0;
    if view == WeeklyView::Matrix {
        week_grp_w += 7.0 + (tw12("前 7 周") + 20.0) + (tw12("后 7 周") + 20.0) + 5.0 * 3.0 + 12.0;
    }

    let src_w = if roomy { 84.0 } else { 68.0 };
    let own_w = if roomy { 86.0 } else { 74.0 };
    let kw_w = if roomy { 124.0 } else { 98.0 };
    let has_filter = !filter.is_empty() || !status_filter.is_empty();
    // 筛选组显式宽度：整组放不下时整组移到下一行，不出现孤框或裁切。
    let mut filter_grp_w = tw12("筛选") + src_w + 98.0 + kw_w + 5.0 * 5.0 + 20.0;
    if show_group {
        filter_grp_w += 104.0 + 5.0;
    }
    if !hide_owner {
        filter_grp_w += own_w + 5.0;
    }
    if has_filter {
        filter_grp_w += tw12("清空") + 14.0 + 5.0 + 12.0;
    }

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 4.0);
        ui.spacing_mut().interact_size.y = TOOL_H;

        ui.allocate_ui_with_layout(
            egui::vec2(week_grp_w, TOOL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().interact_size.y = TOOL_H;
                if tool_icon_button(ui, theme::Icon::ChevronLeft, "上一周", "上一周").clicked()
                {
                    shift_week(week_now, -7);
                }
                let full_label = week::week_label(week_now);
                let short_label = week::parse_date(week_now)
                    .map(|monday| {
                        let iso = week::iso_week_number(monday);
                        let sunday = week::add_days(monday, 6);
                        format!(
                            "{:04}-W{:02}  {}~{}",
                            monday.year(),
                            iso,
                            monday.format("%m-%d"),
                            sunday.format("%m-%d")
                        )
                    })
                    .unwrap_or_else(|| full_label.clone());
                egui::ComboBox::from_id_salt("weekly_week_pick")
                    .selected_text(
                        egui::RichText::new(short_label)
                            .size(12.5)
                            .color(theme::text()),
                    )
                    .width(combo_w)
                    .show_ui(ui, |ui| {
                        let mut used = doc.used_weeks();
                        if !used.contains(week_now) {
                            used.push(week_now.clone());
                        }
                        used.sort();
                        for item in &used {
                            if selected_label(ui, *week_now == *item, &week::week_label(item))
                                .clicked()
                            {
                                *week_now = item.clone();
                                ui.close();
                            }
                        }
                    })
                    .response
                    .on_hover_text(format!("{full_label}\n点击选择有填报记录的周"));
                if tool_icon_button(ui, theme::Icon::ChevronRight, "下一周", "下一周").clicked()
                {
                    shift_week(week_now, 7);
                }
                let on_this_week = week_now == &this_week;
                let btn = egui::Button::new(
                    egui::RichText::new("回到本周")
                        .size(12.5)
                        .color(theme::text()),
                )
                .corner_radius(theme::chrome_radius(6))
                .min_size(egui::vec2(0.0, 26.0));
                let btn = ui
                    .scope(|ui| {
                        ui.spacing_mut().button_padding = egui::vec2(6.0, 2.0);
                        if on_this_week {
                            ui.add(btn.frame_when_inactive(false))
                        } else {
                            ui.add(
                                btn.fill(theme::accent_soft())
                                    .stroke(egui::Stroke::new(1.0, theme::border())),
                            )
                        }
                    })
                    .inner;
                if btn
                    .on_hover_text(if on_this_week {
                        "当前已是本周"
                    } else {
                        "回到本周（今天所在的周）"
                    })
                    .clicked()
                {
                    *week_now = this_week.clone();
                }
                if view == WeeklyView::Matrix {
                    tool_divider(ui);
                    for (label, delta, tip) in [
                        ("前 7 周", -49, "窗口向前平移 7 周（周次同步前移 7 周）"),
                        ("后 7 周", 49, "窗口向后平移 7 周（周次同步后移 7 周）"),
                    ] {
                        if ui
                            .scope(|ui| {
                                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                                ui.add(
                                    egui::Button::new(
                                        egui::RichText::new(label).size(12.5).color(theme::text()),
                                    )
                                    .frame_when_inactive(false)
                                    .corner_radius(theme::chrome_radius(6))
                                    .min_size(egui::vec2(0.0, 26.0)),
                                )
                            })
                            .inner
                            .on_hover_text(tip)
                            .clicked()
                        {
                            *week_now = shift_week_start(week_now, delta);
                        }
                    }
                }
            },
        );

        ui.allocate_ui_with_layout(
            egui::vec2(filter_grp_w, TOOL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.spacing_mut().interact_size.y = TOOL_H;
                filter_tag(ui, "筛选");
                if show_group {
                    let current_group_label = if filter.group.trim().is_empty() {
                        "全部组别".to_string()
                    } else {
                        filter.group.clone()
                    };
                    egui::ComboBox::from_id_salt("weekly_filter_group")
                        .selected_text(
                            egui::RichText::new(current_group_label)
                                .size(12.5)
                                .color(theme::text()),
                        )
                        .width(104.0)
                        .show_ui(ui, |ui| {
                            if selected_label(ui, filter.group.trim().is_empty(), "全部组别")
                                .clicked()
                            {
                                filter.group.clear();
                                ui.close();
                            }
                            for group in &doc.groups {
                                if selected_label(ui, filter.group == group.name, &group.name)
                                    .clicked()
                                {
                                    filter.group = group.name.clone();
                                    ui.close();
                                }
                            }
                        });
                }
                tool_field(ui, &mut filter.source, "来源", src_w, Some("按来源筛选"));
                if !hide_owner {
                    tool_field(
                        ui,
                        &mut filter.owner,
                        "责任人",
                        own_w,
                        Some("按责任人关键字模糊筛选（精确到人请用责任人视图页签）"),
                    );
                }
                let status_display = if status_filter.trim().is_empty() {
                    "全部状态".to_string()
                } else {
                    WeekStatus::from_filter_text(status_filter)
                        .map(|s| s.short_label().to_string())
                        .unwrap_or_else(|| status_filter.clone())
                };
                egui::ComboBox::from_id_salt("weekly_filter_status")
                    .selected_text(
                        egui::RichText::new(status_display)
                            .size(12.5)
                            .color(theme::text()),
                    )
                    .width(98.0)
                    .show_ui(ui, |ui| {
                        if selected_label(ui, status_filter.trim().is_empty(), "全部状态").clicked()
                        {
                            status_filter.clear();
                            ui.close();
                        }
                        for option in WeekStatus::ALL {
                            if selected_label(
                                ui,
                                WeekStatus::from_filter_text(status_filter) == Some(option)
                                    && !status_filter.trim().is_empty(),
                                option.label(),
                            )
                            .clicked()
                            {
                                *status_filter = option.label().to_string();
                                ui.close();
                            }
                        }
                    });
                tool_field(
                    ui,
                    &mut filter.keyword,
                    "关键词",
                    kw_w,
                    Some("搜索任务名称、来源与本周/下周填报内容"),
                );
                let mut clear_clicked = false;
                if has_filter {
                    clear_clicked = ui
                        .scope(|ui| {
                            ui.spacing_mut().button_padding = egui::vec2(7.0, 2.0);
                            ui.add(
                                egui::Button::new(
                                    egui::RichText::new("清空").size(12.5).color(theme::text()),
                                )
                                .corner_radius(theme::chrome_radius(6))
                                .min_size(egui::vec2(0.0, 26.0)),
                            )
                        })
                        .inner
                        .on_hover_text("清空全部筛选条件（含状态筛选）")
                        .clicked();
                }
                if clear_clicked {
                    reset_weekly_filter_fields(filter, status_filter);
                }
            },
        );
    });
}

/// 任务在界面上的组别归属：找不到已定义组别时统一归入「未分组」（空串 id）。
fn task_group_id<'a>(doc: &'a WeeklyDoc, task: &'a WeekTask) -> &'a str {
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

/// 周台账各视图共用一套筛选上下文。按周表/周矩阵/责任人的组别由上方标签决定，
/// 按任务看周由筛选条「全部组别 / 组名」决定。切到 Timeline 带入当前组 tab；
/// 切回 tab 视图时若 Timeline 为「全部组别」则保持上一个组别 tab 不变（设计稿 101–103）。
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

/// 组别名条总像素宽度（用于判断能否与右侧图例同栏直排而不出滚动条）。
fn group_tabs_total_w(ui: &egui::Ui, tabs: &[(String, String, usize)], archived: bool) -> f32 {
    let font = egui::FontId::proportional(13.0);
    let mut w = if archived { 4.0 } else { 32.0 };
    for (i, (_, name, count)) in tabs.iter().enumerate() {
        let galley =
            ui.painter()
                .layout_no_wrap(format!("{name}  {count}"), font.clone(), theme::text());
        w += galley.size().x + 20.0 + if i > 0 { 4.0 } else { 0.0 };
    }
    w
}

/// 周台账轻量组别标签条：24px 高浅底页签 + 2px 选中底线；保留双击改名、右键菜单与横向滚动。
/// `in_scroll` 为 true 时用横向 ScrollArea 自然行高（超宽组多时完整显示细滚动条）。
#[allow(clippy::too_many_arguments)]
fn group_tabs_strip(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    tabs: &[(String, String, usize)],
    group_tab: &mut usize,
    week_now: &str,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    in_scroll: bool,
) {
    let last_selected_id = ui.scope_id().with("weekly_group_tab_last_sel");
    let prev_selected: Option<usize> = ui.ctx().data(|data| data.get_temp(last_selected_id));
    let mut render_strip = |ui: &mut egui::Ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().interact_size.y = 26.0;
            for (gi, (group_id, name, count)) in tabs.iter().enumerate() {
                let selected = *group_tab == gi;
                let label = format!("{}  {}", name, count);
                let text_color = if selected {
                    theme::text()
                } else {
                    theme::text_soft()
                };
                let font = egui::FontId::proportional(13.0);
                let galley = ui.painter().layout_no_wrap(label.clone(), font, text_color);
                let size = egui::vec2(galley.size().x + 20.0, 24.0);
                let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                if ui.is_rect_visible(rect) {
                    let bg = if selected {
                        theme::accent_soft()
                    } else if resp.hovered() {
                        theme::surface_hover()
                    } else {
                        theme::surface_sunk()
                    };
                    ui.painter().rect_filled(rect, theme::chrome_radius(5), bg);
                    let (stroke_w, stroke_c) = if resp.has_focus() {
                        (1.5, theme::accent())
                    } else if selected {
                        (1.0, theme::border_strong())
                    } else {
                        (1.0, theme::border())
                    };
                    ui.painter().rect_stroke(
                        rect,
                        theme::chrome_radius(5),
                        egui::Stroke::new(stroke_w, stroke_c),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().galley(
                        egui::pos2(
                            rect.center().x - galley.size().x / 2.0,
                            rect.center().y - galley.size().y / 2.0,
                        ),
                        galley,
                        if resp.hovered() && !selected {
                            theme::text()
                        } else {
                            text_color
                        },
                    );
                }
                let resp = resp.widget_info_label(&label).on_hover_text(
                    if !group_id.is_empty() && !archived {
                        format!(
                            "{}（{} 项未归档任务）\n双击重命名，右键更多操作",
                            name, count
                        )
                    } else {
                        format!("{}（{} 项未归档任务）", name, count)
                    },
                );
                if resp.contains_pointer() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if selected && prev_selected != Some(gi) {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    *group_tab = gi;
                }
                if !archived {
                    let editing = if group_id.is_empty() {
                        None
                    } else {
                        doc.groups.iter().position(|group| group.id == *group_id)
                    };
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
                        if ui
                            .add(theme::menu_item(theme::Icon::Plus, "在此组新建任务"))
                            .clicked()
                        {
                            *group_tab = gi;
                            *pending_modal = Some(new_task_modal(doc, group_id, week_now));
                            ui.close();
                        }
                        if let Some(editing) = editing
                            && ui
                                .add(theme::menu_item(theme::Icon::Edit, "重命名组别…"))
                                .clicked()
                        {
                            *group_tab = gi;
                            *pending_modal = Some(Modal::WeeklyGroup {
                                editing: Some(editing),
                                name: name.clone(),
                            });
                            ui.close();
                        }
                        if ui
                            .add(theme::menu_item(theme::Icon::Folder, "管理组别…"))
                            .clicked()
                        {
                            *pending_modal = Some(Modal::WeeklyGroup {
                                editing: None,
                                name: String::new(),
                            });
                            ui.close();
                        }
                        // 删组只按未归档任务数判断，与标签上的数字 N 完全一致。
                        if editing.is_some()
                            && *count == 0
                            && ui
                                .add(theme::menu_danger_item(theme::Icon::Trash, "删除空组别…"))
                                .clicked()
                        {
                            *pending_modal =
                                Some(Modal::confirm_delete(DeleteTarget::WeeklyGroup {
                                    index: editing.unwrap_or_default(),
                                }));
                            ui.close();
                        }
                    });
                }
            }
            if !archived
                && tool_icon_button(ui, theme::Icon::Plus, "新建组别", "新建组别").clicked()
            {
                *pending_modal = Some(Modal::WeeklyGroup {
                    editing: None,
                    name: String::new(),
                });
            }
        });
    };
    if in_scroll {
        egui::ScrollArea::horizontal()
            .id_salt("weekly_group_tabs")
            .scroll_bar_visibility(
                egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
            )
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.style_mut().always_scroll_the_only_direction = true;
                render_strip(ui);
            });
    } else {
        render_strip(ui);
    }
    ui.ctx()
        .data_mut(|data| data.insert_temp(last_selected_id, *group_tab));
}

trait ResponseLabelExt {
    fn widget_info_label(self, label: &str) -> Self;
}

impl ResponseLabelExt for egui::Response {
    fn widget_info_label(self, label: &str) -> Self {
        self.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, label));
        self
    }
}

// ── 状态色 / 徽标 / 胶囊 ───────────────────────────────────────────────────

pub(super) fn week_status_color(status: WeekStatus) -> egui::Color32 {
    match status {
        WeekStatus::Normal => theme::success(),
        WeekStatus::Watch => theme::warn(),
        WeekStatus::Lag => theme::danger(),
        WeekStatus::None => theme::text_soft(),
    }
}

pub(super) fn week_status_bg(status: WeekStatus) -> egui::Color32 {
    match status {
        WeekStatus::Normal => theme::success_soft(),
        WeekStatus::Watch => theme::warn_soft(),
        WeekStatus::Lag => theme::danger_soft(),
        WeekStatus::None => theme::surface_sunk(),
    }
}

fn week_status_icon(status: WeekStatus) -> Option<theme::Icon> {
    match status {
        WeekStatus::Normal => Some(theme::Icon::Check),
        WeekStatus::Watch => Some(theme::Icon::ClipboardCheck),
        WeekStatus::Lag => Some(theme::Icon::TriangleAlert),
        WeekStatus::None => None,
    }
}

pub(super) fn week_status_badge(ui: &mut egui::Ui, status: WeekStatus) -> egui::Response {
    status_badge(
        ui,
        status.short_label(),
        week_status_color(status),
        week_status_bg(status),
        status == WeekStatus::None,
        week_status_icon(status),
    )
}

/// 矢量几何冗余：正常圆、关注方块、滞后三角、未评空心圈（灰阶/色盲下也可分）。
fn paint_status_glyph(painter: &egui::Painter, center: egui::Pos2, status: WeekStatus) {
    let color = week_status_color(status);
    match status {
        WeekStatus::Normal => {
            painter.circle_filled(center, 3.3, color);
        }
        WeekStatus::Watch => {
            painter.rect_filled(
                egui::Rect::from_center_size(center, egui::vec2(6.0, 6.0)),
                1.0,
                color,
            );
        }
        WeekStatus::Lag => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    center + egui::vec2(0.0, -4.2),
                    center + egui::vec2(4.2, 3.2),
                    center + egui::vec2(-4.2, 3.2),
                ],
                color,
                egui::Stroke::NONE,
            ));
        }
        WeekStatus::None => {
            painter.circle_stroke(center, 3.2, egui::Stroke::new(1.4, color));
        }
    }
}

/// 表格「状态」列紧凑胶囊：软底圆角框 + 几何点 + 两字短标签（12px `theme::text()`）。
fn status_badge_cell(ui: &mut egui::Ui, rect: egui::Rect, status: WeekStatus) {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(status.short_label().to_string(), font, theme::text());
    let width = (galley.size().x + 24.0).min((rect.width() - 4.0).max(30.0));
    let badge_rect = egui::Rect::from_center_size(
        rect.center(),
        egui::vec2(width.min(rect.width() - 2.0), 22.0),
    );
    if ui.is_rect_visible(badge_rect) {
        ui.painter()
            .rect_filled(badge_rect, theme::chrome_radius(11), week_status_bg(status));
        ui.painter().rect_stroke(
            badge_rect,
            theme::chrome_radius(11),
            egui::Stroke::new(
                1.0,
                if status == WeekStatus::None {
                    theme::border_strong()
                } else {
                    theme::border()
                },
            ),
            egui::StrokeKind::Inside,
        );
        paint_status_glyph(
            ui.painter(),
            egui::pos2(badge_rect.left() + 9.0, badge_rect.center().y),
            status,
        );
        ui.painter().galley(
            egui::pos2(
                badge_rect.left() + 17.0,
                badge_rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            theme::text(),
        );
    }
    let resp = ui.interact(badge_rect, ui.next_auto_id(), egui::Sense::hover());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::accesskit::Role::Label,
            ui.is_enabled(),
            status.short_label(),
        )
    });
    resp.on_hover_text(format!("当前周状态：{}", status.label()));
}

/// 信息行常驻状态筛选胶囊：四种状态（含「未评」与 count==0）全部显示，选中带 2px accent 描边。
fn status_filter_capsule(
    ui: &mut egui::Ui,
    status: WeekStatus,
    count: usize,
    selected: bool,
) -> egui::Response {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let text = format!("{} {}", status.short_label(), count);
    let galley = ui.painter().layout_no_wrap(text, font, theme::text());
    let width = week_capsule_width_from_galley(galley.size().x);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            theme::accent_soft()
        } else {
            week_status_bg(status)
        };
        ui.painter()
            .rect_filled(rect, theme::chrome_radius(11), fill);
        let (stroke_w, stroke_c) = if selected || resp.has_focus() {
            (2.0, theme::accent())
        } else if status == WeekStatus::None || resp.hovered() {
            (1.0, theme::border_strong())
        } else {
            (1.0, theme::border())
        };
        ui.painter().rect_stroke(
            rect,
            theme::chrome_radius(11),
            egui::Stroke::new(stroke_w, stroke_c),
            egui::StrokeKind::Inside,
        );
        paint_status_glyph(
            ui.painter(),
            egui::pos2(rect.left() + 10.0, rect.center().y),
            status,
        );
        ui.painter().galley(
            egui::pos2(rect.left() + 19.0, rect.center().y - galley.size().y / 2.0),
            galley,
            theme::text(),
        );
    }
    if resp.contains_pointer() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::accesskit::Role::Button,
            true,
            format!("状态筛选：{}", status.label()),
        )
    });
    let tip = format!(
        "{}（当前周 {} 项）\n点击筛选该状态，再点取消；状态按当前周判定",
        status.label(),
        count
    );
    resp.on_hover_text(tip)
}

fn week_capsule_width_from_galley(galley_w: f32) -> f32 {
    galley_w + 27.0
}

fn week_capsule_width(ui: &egui::Ui, status: WeekStatus, count: usize) -> f32 {
    let text = format!("{} {}", status.short_label(), count);
    let galley = ui.painter().layout_no_wrap(
        text,
        egui::FontId::proportional(theme::font_sizes::SMALL),
        theme::text(),
    );
    week_capsule_width_from_galley(galley.size().x)
}

struct WeeklyStatusSummary {
    counts: [usize; 4],
    visible_count: usize,
    matched_groups: usize,
    scope_name: String,
}

fn weekly_status_summary(
    doc: &WeeklyDoc,
    view: WeeklyView,
    week_now: &str,
    filter: &WeeklyFilter,
    status_filter: &str,
    group_tab: Option<&str>,
) -> WeeklyStatusSummary {
    // 状态计数口径与路线图一致：应用组别 + 来源 + 责任人 + 关键词，但不应用 status_filter。
    let count_filter = effective_weekly_filter(doc, view, group_tab, filter, "", None);
    let mut counts = [0usize; 4];
    for task in &doc.tasks {
        if !count_filter.matches_in_week(doc, task, week_now) {
            continue;
        }
        let status = doc
            .entry(&task.id, week_now)
            .map(|entry| entry.status)
            .unwrap_or(WeekStatus::None);
        if let Some(i) = WeekStatus::ALL.iter().position(|s| *s == status) {
            counts[i] += 1;
        }
    }
    let visible_filter = effective_weekly_filter(doc, view, group_tab, filter, status_filter, None);
    let visible_count = doc
        .tasks
        .iter()
        .filter(|task| visible_filter.matches_in_week(doc, task, week_now))
        .count();
    // 匹配当前筛选的组数（未归档）
    let matched_groups = {
        let base_no_status = effective_weekly_filter(doc, view, group_tab, filter, "", None);
        let mut set = std::collections::HashSet::new();
        for task in &doc.tasks {
            if base_no_status.matches_in_week(doc, task, week_now) {
                set.insert(task_group_id(doc, task).to_string());
            }
        }
        set.len()
    };

    let scope_name = if view == WeeklyView::Timeline {
        if filter.group.trim().is_empty() {
            "全部组别".to_string()
        } else {
            filter.group.trim().to_string()
        }
    } else if let Some(gid) = group_tab {
        if gid == UNGROUPED_GROUP_KEY || gid.is_empty() {
            "未分组".to_string()
        } else {
            let group_name = doc.group_name(gid).trim();
            if group_name.is_empty() {
                "未分组".to_string()
            } else {
                group_name.to_string()
            }
        }
    } else {
        "全部组别".to_string()
    };
    WeeklyStatusSummary {
        counts,
        visible_count,
        matched_groups,
        scope_name,
    }
}

/// 状态图例胶囊组（兼作状态筛选器）：`rtl` 为 true 时按右槽 right_to_left 布局写入（右缘对齐）。
fn status_pills_row(
    ui: &mut egui::Ui,
    summary: &WeeklyStatusSummary,
    status_filter: &mut String,
    rtl: bool,
) {
    ui.spacing_mut().interact_size.y = TOOL_H;
    ui.spacing_mut().item_spacing.x = 4.0;
    let summary_text = format!("显示 {} 项", summary.visible_count);
    let emit_summary = |ui: &mut egui::Ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(summary_text.clone())
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            )
            .wrap_mode(egui::TextWrapMode::Extend),
        )
        .on_hover_text(format!(
            "{} · 当前显示 {} 项（未归档） · 匹配 {} 个组 · 状态按当前周判定",
            summary.scope_name, summary.visible_count, summary.matched_groups
        ));
    };
    let order = if rtl {
        [
            WeekStatus::None,
            WeekStatus::Lag,
            WeekStatus::Watch,
            WeekStatus::Normal,
        ]
    } else {
        [
            WeekStatus::Normal,
            WeekStatus::Watch,
            WeekStatus::Lag,
            WeekStatus::None,
        ]
    };
    if rtl {
        emit_summary(ui);
    }
    for status in order {
        let count = WeekStatus::ALL
            .iter()
            .position(|s| *s == status)
            .map(|i| summary.counts[i])
            .unwrap_or(0);
        let selected = WeekStatus::from_filter_text(status_filter) == Some(status)
            && !status_filter.trim().is_empty();
        if status_filter_capsule(ui, status, count, selected).clicked() {
            if selected {
                status_filter.clear();
            } else {
                *status_filter = status.label().to_string();
            }
        }
    }
    if !rtl {
        emit_summary(ui);
    }
}

fn status_pills_band_w(ui: &egui::Ui, summary: &WeeklyStatusSummary) -> f32 {
    let mut w = 0.0;
    for st in [
        WeekStatus::Normal,
        WeekStatus::Watch,
        WeekStatus::Lag,
        WeekStatus::None,
    ] {
        let count = WeekStatus::ALL
            .iter()
            .position(|s| *s == st)
            .map(|i| summary.counts[i])
            .unwrap_or(0);
        w += week_capsule_width(ui, st, count) + 4.0;
    }
    let summary_w = ui
        .painter()
        .layout_no_wrap(
            format!("显示 {} 项", summary.visible_count),
            egui::FontId::proportional(theme::font_sizes::SMALL),
            theme::text_soft(),
        )
        .size()
        .x;
    w + summary_w + 16.0
}

/// 周工作第 3 栏：左侧组别页签（分类导航），右侧状态图例胶囊 + 显示计数（图例贴右）。
#[allow(clippy::too_many_arguments)]
fn group_status_bar(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    view: WeeklyView,
    tabs: &[(String, String, usize)],
    group_tab: &mut usize,
    week_now: &str,
    filter: &WeeklyFilter,
    status_filter: &mut String,
    archived: bool,
    pending_modal: &mut Option<Modal>,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let current_key = tabs
            .get(*group_tab)
            .map(|item| group_tab_filter_key(&item.0).to_string());
        let approx_summary = weekly_status_summary(
            doc,
            view,
            week_now,
            filter,
            status_filter,
            current_key.as_deref(),
        );
        let right_w = status_pills_band_w(ui, &approx_summary);
        let tabs_w = group_tabs_total_w(ui, tabs, archived);
        let avail_w = ui.available_width();

        if avail_w >= 180.0 + right_w + 10.0
            && tabs_w <= avail_w - right_w - 18.0
            && let Some((band, l_rect, r_rect)) = split_band_rects(ui, 160.0, right_w, TOOL_H)
        {
            {
                let mut l_ui = band_child_ui(ui, l_rect);
                group_tabs_strip(
                    &mut l_ui,
                    doc,
                    tabs,
                    group_tab,
                    week_now,
                    archived,
                    pending_modal,
                    false,
                );
            }
            // 左侧组签可能刚被点击修改 group_tab，右侧计数按最新组别即时重算。
            let fresh_key = tabs
                .get(*group_tab)
                .map(|item| group_tab_filter_key(&item.0).to_string());
            let fresh_summary = weekly_status_summary(
                doc,
                view,
                week_now,
                filter,
                status_filter,
                fresh_key.as_deref(),
            );
            {
                let mut r_ui = band_right_child_ui(ui, r_rect);
                status_pills_row(&mut r_ui, &fresh_summary, status_filter, true);
            }
            ui.advance_cursor_after_rect(band);
        } else {
            group_tabs_strip(
                ui,
                doc,
                tabs,
                group_tab,
                week_now,
                archived,
                pending_modal,
                true,
            );
            ui.horizontal(|ui| {
                let key = tabs
                    .get(*group_tab)
                    .map(|item| group_tab_filter_key(&item.0).to_string());
                let summary = weekly_status_summary(
                    doc,
                    view,
                    week_now,
                    filter,
                    status_filter,
                    key.as_deref(),
                );
                status_pills_row(ui, &summary, status_filter, false);
            });
        }
    });
}

/// 按任务看周第 3 栏：左侧任务下拉（原表格内的任务选择行上移），右侧同一套状态图例胶囊。
fn timeline_scope_bar(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    filter: &WeeklyFilter,
    status_filter: &mut String,
    timeline_task: &mut Option<String>,
) {
    let effective =
        effective_weekly_filter(doc, WeeklyView::Timeline, None, filter, status_filter, None);
    let candidates: Vec<&WeekTask> = doc
        .tasks
        .iter()
        .filter(|task| effective.matches_in_week(doc, task, week_now))
        .collect();
    let stored = timeline_task
        .as_ref()
        .and_then(|id| candidates.iter().find(|task| &task.id == id).copied());
    let shown_task = stored.or_else(|| candidates.first().copied());
    let fallback_note = if timeline_task.is_some() && stored.is_none() && shown_task.is_some() {
        "\n当前选中任务不在筛选内，暂显示第一项（保留原选中，清筛选后恢复）"
    } else {
        ""
    };

    let summary = weekly_status_summary(
        doc,
        WeeklyView::Timeline,
        week_now,
        filter,
        status_filter,
        None,
    );
    let right_w = status_pills_band_w(ui, &summary);

    let mut render_picker = |ui: &mut egui::Ui, max_w: f32| {
        ui.spacing_mut().interact_size.y = TOOL_H;
        ui.add(
            egui::Label::new(
                egui::RichText::new("任务")
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            )
            .wrap_mode(egui::TextWrapMode::Extend),
        );
        // 计数统一由右侧「显示 N 项」承担，左侧不再重复显示「候选 N 项」，宽度全部留给任务下拉。
        let combo_w = (max_w - 46.0).clamp(150.0, 420.0);
        let text = match &shown_task {
            Some(task) => format!("{} {}", task.code.trim(), task.name.trim()),
            None => "暂无匹配任务".to_string(),
        };
        let shown_id = shown_task.map(|task| task.id.as_str());
        let resp = egui::ComboBox::from_id_salt("timeline_task_pick")
            .selected_text(
                egui::RichText::new(text.clone())
                    .size(12.5)
                    .color(theme::text()),
            )
            .width(combo_w)
            .show_ui(ui, |ui| {
                for item in &candidates {
                    let label = format!("{} {}", item.code.trim(), item.name.trim());
                    if selected_label(ui, shown_id == Some(item.id.as_str()), &label).clicked() {
                        *timeline_task = Some(item.id.clone());
                        ui.close();
                    }
                }
            });
        let info_tip = if let Some(task) = shown_task {
            let group_label = if task_group_id(doc, task).is_empty() {
                "未分组".to_string()
            } else {
                doc.group_name(&task.group_id).trim().to_string()
            };
            let source = if task.source.trim().is_empty() {
                "来源未填".to_string()
            } else {
                task.source.trim().to_string()
            };
            format!(
                "{text}\n{group_label} · {source} · 候选任务 {} 项 · 状态按当前周判定任务集{fallback_note}",
                candidates.len()
            )
        } else {
            format!("当前筛选下没有可选任务{fallback_note}")
        };
        resp.response.on_hover_text(info_tip);
    };

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        if let Some((band, l_rect, r_rect)) = split_band_rects(ui, 270.0, right_w, TOOL_H) {
            {
                let mut l_ui = band_child_ui(ui, l_rect);
                render_picker(&mut l_ui, l_rect.width());
            }
            {
                let mut r_ui = band_right_child_ui(ui, r_rect);
                status_pills_row(&mut r_ui, &summary, status_filter, true);
            }
            ui.advance_cursor_after_rect(band);
        } else {
            ui.horizontal_wrapped(|ui| {
                let w = ui.available_width().max(260.0);
                render_picker(ui, w);
            });
            ui.horizontal(|ui| {
                status_pills_row(ui, &summary, status_filter, false);
            });
        }
    });
}

// ── 按周表 ─────────────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn task_context_menu_items(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    ti: usize,
    task: &WeekTask,
    week_now: &str,
    entry: &WeekEntry,
    next_plan: &str,
    edit_label: &str,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
) {
    if ui
        .add(theme::menu_item(theme::Icon::Edit, edit_label))
        .clicked()
    {
        *pending_modal = Some(edit_modal(ti, task, week_now, entry, next_plan));
        ui.close();
    }
    if ui
        .add(theme::menu_item(theme::Icon::Plus, "在组内新建任务"))
        .clicked()
    {
        *pending_modal = Some(new_task_modal(doc, task_group_id(doc, task), week_now));
        ui.close();
    }
    if ui
        .add(theme::menu_item(theme::Icon::Copy, "复制为新任务（本周）…"))
        .clicked()
    {
        *pending_modal = Some(duplicate_task_modal(doc, task, week_now, entry, next_plan));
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
            index: ti,
        }));
        ui.close();
    }
}

#[allow(clippy::too_many_arguments)]
fn empty_table_panel(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    message: &str,
    hint: &str,
    filter_active: bool,
    archived: bool,
    default_group_id: &str,
    week_now: &str,
    pending_modal: &mut Option<Modal>,
    clear_filters: &mut bool,
) {
    let width = ui.available_width().max(240.0);
    egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(8))
        .inner_margin(egui::Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(width.min(ui.max_rect().width()));
            ui.horizontal(|ui| {
                ui.add(
                    theme::Icon::FolderOpen
                        .image_sized(18.0)
                        .tint(theme::text_soft()),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(message)
                            .strong()
                            .size(theme::font_sizes::BODY)
                            .color(theme::text()),
                    )
                    .wrap_mode(egui::TextWrapMode::Wrap),
                );
            });
            ui.label(
                egui::RichText::new(hint)
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if filter_active
                    && ui
                        .add(theme::secondary_icon_button(
                            theme::Icon::SearchClear,
                            "清除筛选",
                        ))
                        .clicked()
                {
                    *clear_filters = true;
                }
                if !archived
                    && ui
                        .add(theme::secondary_icon_button(theme::Icon::Plus, "新建任务"))
                        .clicked()
                {
                    *pending_modal = Some(new_task_modal(doc, default_group_id, week_now));
                }
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn week_table(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    effective_filter: &WeeklyFilter,
    archived: bool,
    wrap: bool,
    has_group_tab: bool,
    filter_active: bool,
    default_group: Option<&str>,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
    clear_filters: &mut bool,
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
    let entry_now: HashMap<&str, &WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| entry.week_start == week_now)
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect();
    let entry_next: HashMap<&str, &WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| entry.week_start == next_week)
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect();
    let entry_prev: HashMap<&str, &WeekEntry> = doc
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
        if !effective_filter.matches_in_week(doc, task, week_now) {
            continue;
        }
        let gid = task_group_id(doc, task);
        if let Some(slot) = groups.iter_mut().find(|(id, _, _)| id == gid) {
            slot.2.push(index);
        } else if let Some(slot) = groups.iter_mut().find(|(id, _, _)| id.is_empty()) {
            slot.2.push(index);
        } else {
            groups.push((String::new(), "未分组".into(), vec![index]));
        }
    }
    let has_any_task = groups.iter().any(|(_, _, indices)| !indices.is_empty());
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
                        if indices.is_empty() && (filter_active || has_group_tab) {
                            continue;
                        }
                        if !has_group_tab {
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
                                    if ui
                                        .add(theme::menu_item(theme::Icon::Plus, "在此组新建任务"))
                                        .clicked()
                                    {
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
                            let empty_entry = WeekEntry::default();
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
                                owners,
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
                            // 先注册整行 click response，再画单元格内容与 hover 控件，避免互抢点击。
                            let row_resp = ui.interact(
                                rect,
                                egui::Id::unique((
                                    "week_row",
                                    task.id.as_str(),
                                    row_index,
                                    week_now,
                                )),
                                egui::Sense::click(),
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
                            if !prev_plan.trim().is_empty() {
                                row_resp
                                    .clone()
                                    .on_hover_text(format!("上周计划：{prev_plan}"));
                            }
                            if row_resp.double_clicked() || (archived && row_resp.clicked()) {
                                *pending_modal =
                                    Some(edit_modal(ti, task, week_now, entry, next_plan));
                            }
                            egui::Popup::context_menu(&row_resp).show(|ui| {
                                if archived {
                                    if ui
                                        .add(theme::menu_item(theme::Icon::Eye, "查看本周详情"))
                                        .clicked()
                                    {
                                        *pending_modal =
                                            Some(edit_modal(ti, task, week_now, entry, next_plan));
                                        ui.close();
                                    }
                                } else {
                                    task_context_menu_items(
                                        ui,
                                        doc,
                                        ti,
                                        task,
                                        week_now,
                                        entry,
                                        next_plan,
                                        "编辑本周",
                                        pending_modal,
                                        archive_task,
                                    );
                                }
                            });
                            row_index += 1;
                        }
                    }
                    if !has_any_task {
                        ui.add_space(8.0);
                        let gid = default_group.unwrap_or("").to_string();
                        empty_table_panel(
                            ui,
                            doc,
                            if filter_active {
                                "当前筛选条件下没有任务"
                            } else {
                                "当前组别还没有任务"
                            },
                            if filter_active {
                                "可点击「清除筛选」恢复显示（保留当前组别标签），或切换其他状态。"
                            } else {
                                "点上方「任务」按钮或右键组别标签新建。"
                            },
                            filter_active,
                            archived,
                            &gid,
                            week_now,
                            pending_modal,
                            clear_filters,
                        );
                    }
                });
        });
}

fn edit_modal(
    ti: usize,
    task: &WeekTask,
    week_now: &str,
    entry: &WeekEntry,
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

// ── 周矩阵（7 周连续窗口 + 冻结左列/表头 + 视口裁剪） ────────────────────────

#[allow(clippy::too_many_arguments)]
fn matrix_table(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    week_now: &str,
    effective_filter: &WeeklyFilter,
    archived: bool,
    wrap: bool,
    filter_active: bool,
    default_group: Option<&str>,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
    clear_filters: &mut bool,
) {
    let weeks = matrix_window_weeks(week_now);

    // 与按周表完全一致的候选任务集：统一 matches_in_week（含组别、状态、来源、关键词）。
    let visible: Vec<(usize, &WeekTask)> = doc
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, task)| effective_filter.matches_in_week(doc, task, week_now))
        .collect();
    if visible.is_empty() {
        empty_table_panel(
            ui,
            doc,
            if filter_active {
                "当前筛选条件下没有任务"
            } else {
                "当前组别还没有任务"
            },
            "状态筛选按当前周判定；可清除筛选或新建任务。",
            filter_active,
            archived,
            default_group.unwrap_or(""),
            week_now,
            pending_modal,
            clear_filters,
        );
        return;
    }

    let avail_w = ui.available_width().max(280.0);
    let geom = matrix_geometry(avail_w);
    let next_weeks: Vec<String> = weeks.iter().map(|w| shift_week_start(w, 7)).collect();
    let entry_index: HashMap<(&str, &str), &WeekEntry> = doc
        .entries
        .iter()
        .map(|entry| ((entry.task_id.as_str(), entry.week_start.as_str()), entry))
        .collect();

    // 预先计算全部任务行高数组，主滚动区与左侧固定覆盖区共用同一数组，行线严格对齐。
    let mut pairs: Vec<(f32, f32)> = Vec::with_capacity(visible.len());
    for (_, task) in &visible {
        let mut plan_h = MATRIX_ROW_MIN_H;
        let mut exec_h = MATRIX_ROW_MIN_H;
        if wrap {
            for week_start in &weeks {
                let entry = entry_index
                    .get(&(task.id.as_str(), week_start.as_str()))
                    .copied();
                let ph = grid::measure_height(
                    ui,
                    entry.map(|e| e.plan.as_str()).unwrap_or(""),
                    geom.week_w,
                    true,
                    0.0,
                )
                .max(24.0)
                    + MATRIX_STRIP_H;
                let eh = grid::measure_height(
                    ui,
                    entry.map(|e| e.exec.as_str()).unwrap_or(""),
                    geom.week_w,
                    true,
                    0.0,
                )
                .max(24.0)
                    + MATRIX_STRIP_H;
                plan_h = plan_h.max(ph);
                exec_h = exec_h.max(eh);
            }
        }
        let owners_short: String = week_task_owner_names(task)
            .iter()
            .map(|name| owner_short_name(name))
            .collect::<Vec<_>>()
            .join("、");
        let left_need = grid::measure_height_bold(ui, task.name.trim(), geom.name_w, wrap, 20.0)
            + grid::measure_height(ui, &owners_short, geom.name_w, false, 20.0)
            + 20.0;
        if left_need > plan_h + exec_h {
            exec_h += left_need - (plan_h + exec_h);
        }
        pairs.push((plan_h, exec_h));
    }
    let body_total_h: f32 = pairs.iter().map(|(a, b)| a + b).sum();
    let total_h = geom.header_h + body_total_h;
    let max_h = ui.available_height().max(120.0);
    let base_id = ui.scope_id().with("week_matrix_frozen");

    let scroll_out = egui::ScrollArea::both()
        .id_salt("week_matrix_both")
        .max_height(max_h)
        .auto_shrink([false, false])
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .show(ui, |ui| {
            ui.set_width(geom.total_w);
            ui.set_min_width(geom.total_w);
            ui.set_height(total_h);
            let (canvas, _) =
                ui.allocate_exact_size(egui::vec2(geom.total_w, total_h), egui::Sense::hover());
            let origin = canvas.min;
            let viewport = ui.clip_rect();
            let weeks_visible = egui::Rect::from_min_max(
                egui::pos2(
                    viewport.left() + geom.left_w,
                    viewport.top() + geom.header_h,
                ),
                viewport.max,
            );
            if weeks_visible.width() <= 1.0 || weeks_visible.height() <= 1.0 {
                return origin;
            }
            // 子 Ui 的 clip_rect 严格限定在右侧周区可视范围：滑入冻结列/表头下的文字、
            // 截断 tooltip 与 interact_rect 都被精确裁掉，不会与左冻结列重叠。
            let cells_content = egui::Rect::from_min_size(
                egui::pos2(origin.x + geom.left_w, origin.y + geom.header_h),
                egui::vec2(geom.week_w * 7.0, body_total_h),
            );
            let mut cells_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(cells_content)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            cells_ui.set_clip_rect(weeks_visible);
            {
                let ui = &mut cells_ui;
                let mut row_y = geom.header_h;
                for (vi, (doc_index, task)) in visible.iter().enumerate() {
                    let (plan_h, exec_h) = pairs[vi];
                    let pair_h = plan_h + exec_h;
                    let py = origin.y + row_y;
                    row_y += pair_h;
                    if py + pair_h < weeks_visible.top() || py > weeks_visible.bottom() {
                        continue;
                    }
                    let empty_entry = WeekEntry::default();
                    for (offset, is_plan, row_h) in [(0usize, true, plan_h), (1, false, exec_h)] {
                        let ry = py + if offset == 0 { 0.0 } else { plan_h };
                        for (wi, week_start) in weeks.iter().enumerate() {
                            let cx = origin.x + geom.left_w + wi as f32 * geom.week_w;
                            let cell = egui::Rect::from_min_size(
                                egui::pos2(cx, ry),
                                egui::vec2(geom.week_w, row_h),
                            );
                            // 视口外格子不排版文字也不注册 interact（L13）。
                            if !cell.intersects(weeks_visible) {
                                continue;
                            }
                            let entry = entry_index
                                .get(&(task.id.as_str(), week_start.as_str()))
                                .copied()
                                .unwrap_or(&empty_entry);
                            let next_plan = entry_index
                                .get(&(task.id.as_str(), next_weeks[wi].as_str()))
                                .map(|e| e.plan.as_str())
                                .unwrap_or("");
                            ui.painter()
                                .rect_filled(cell, 0.0, week_status_bg(entry.status));
                            let strip_bottom = cell.top() + MATRIX_STRIP_H;
                            paint_status_glyph(
                                ui.painter(),
                                egui::pos2(cell.left() + 10.0, cell.top() + MATRIX_STRIP_H / 2.0),
                                entry.status,
                            );
                            let font = egui::FontId::proportional(theme::font_sizes::SMALL);
                            let sg = ui.painter().layout_no_wrap(
                                entry.status.short_label().to_string(),
                                font,
                                theme::text(),
                            );
                            ui.painter().galley(
                                egui::pos2(cell.left() + 19.0, cell.top() + 2.0),
                                sg,
                                theme::text(),
                            );
                            let body_rect = egui::Rect::from_min_max(
                                egui::pos2(cell.left(), strip_bottom),
                                cell.max,
                            );
                            let text = if is_plan {
                                entry.plan.as_str()
                            } else {
                                entry.exec.as_str()
                            };
                            grid::text_cell_mode(
                                ui,
                                body_rect,
                                text,
                                false,
                                false,
                                theme::text(),
                                wrap,
                            );
                            grid::line(
                                ui,
                                cell.left(),
                                strip_bottom,
                                cell.right(),
                                strip_bottom,
                                theme::border(),
                            );
                            grid::line(
                                ui,
                                cell.right(),
                                ry,
                                cell.right(),
                                ry + row_h,
                                theme::border(),
                            );
                            let cell_resp = ui.interact(
                                cell,
                                egui::Id::unique((
                                    "week_matrix_cell",
                                    task.id.as_str(),
                                    week_start.as_str(),
                                    is_plan,
                                )),
                                egui::Sense::click(),
                            );
                            if cell_resp.double_clicked() || (archived && cell_resp.clicked()) {
                                *pending_modal = Some(edit_modal(
                                    *doc_index, task, week_start, entry, next_plan,
                                ));
                            }
                            egui::Popup::context_menu(&cell_resp).show(|ui| {
                                if archived {
                                    if ui
                                        .add(theme::menu_item(theme::Icon::Eye, "查看这一周"))
                                        .clicked()
                                    {
                                        *pending_modal = Some(edit_modal(
                                            *doc_index, task, week_start, entry, next_plan,
                                        ));
                                        ui.close();
                                    }
                                } else {
                                    if ui
                                        .add(theme::menu_item(theme::Icon::Edit, "编辑这一周"))
                                        .clicked()
                                    {
                                        *pending_modal = Some(edit_modal(
                                            *doc_index, task, week_start, entry, next_plan,
                                        ));
                                        ui.close();
                                    }
                                    if ui
                                        .add(theme::menu_item(
                                            theme::Icon::Copy,
                                            "复制为新任务（本周）…",
                                        ))
                                        .clicked()
                                    {
                                        *pending_modal = Some(duplicate_task_modal(
                                            doc, task, week_start, entry, next_plan,
                                        ));
                                        ui.close();
                                    }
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
                                    if ui
                                        .add(theme::menu_danger_item(
                                            theme::Icon::Trash,
                                            "删除任务…",
                                        ))
                                        .clicked()
                                    {
                                        *pending_modal =
                                            Some(Modal::confirm_delete(DeleteTarget::WeeklyTask {
                                                index: *doc_index,
                                            }));
                                        ui.close();
                                    }
                                }
                            });
                        }
                        grid::line(
                            ui,
                            origin.x + geom.left_w,
                            ry + row_h,
                            origin.x + geom.total_w,
                            ry + row_h,
                            theme::border(),
                        );
                    }
                }
            }
            origin
        });

    // 固定覆盖层：与主滚动区同一 LayerId（UI 栈内 child），但后绘制 -> 图形与点击均在上方。
    // 显式 set_clip_rect + ui.interact（interact_rect 自动与 clip_rect 求交），无多滚动区同步延迟。
    let inner = scroll_out.inner_rect;
    let origin = scroll_out.inner;
    if inner.width() <= 1.0 || inner.height() <= geom.header_h {
        return;
    }

    // 1) 左侧全高固定列（含左上角表头）
    let left_rect = egui::Rect::from_min_max(
        inner.min,
        egui::pos2(
            (inner.left() + geom.left_w).min(inner.right()),
            inner.bottom(),
        ),
    );
    {
        let mut overlay = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        overlay.set_clip_rect(left_rect);
        // 底层拦截层：挡住左列空白/表头区域点击穿透到下方滑动的周格；具体行后注册优先级更高。
        let _blocker = overlay.interact(
            left_rect,
            base_id.with("left_blocker"),
            egui::Sense::click(),
        );
        overlay
            .painter()
            .rect_filled(left_rect, 0.0, theme::surface());
        let head_fill = egui::Rect::from_min_max(
            left_rect.min,
            egui::pos2(left_rect.right(), left_rect.top() + geom.header_h),
        );
        overlay
            .painter()
            .rect_filled(head_fill, 0.0, theme::surface_sunk());

        let x0 = left_rect.left();
        let x1 = x0 + geom.code_w;
        let x2 = x1 + geom.name_w;
        let x3 = (x2 + geom.stage_w).min(left_rect.right());
        for (rx0, rx1, title) in [(x0, x1, "编号"), (x1, x2, "任务名称"), (x2, x3, "阶段")]
        {
            let r = egui::Rect::from_min_max(
                egui::pos2(rx0, left_rect.top()),
                egui::pos2(rx1, head_fill.bottom()),
            );
            grid::text_cell(&mut overlay, r, title, true, true, theme::text());
        }
        for x in [x1, x2, x3] {
            grid::line(
                &mut overlay,
                x,
                left_rect.top(),
                x,
                left_rect.bottom(),
                theme::border(),
            );
        }
        grid::line(
            &mut overlay,
            left_rect.left(),
            head_fill.bottom(),
            left_rect.right(),
            head_fill.bottom(),
            theme::border(),
        );

        let body_top = head_fill.bottom();
        let mut cy = origin.y + geom.header_h;
        for (vi, (doc_index, task)) in visible.iter().enumerate() {
            let (plan_h, exec_h) = pairs[vi];
            let pair_h = plan_h + exec_h;
            let top = cy;
            let bottom = cy + pair_h;
            cy += pair_h;
            if bottom < body_top || top > left_rect.bottom() {
                continue;
            }
            let visible_pair = egui::Rect::from_min_max(
                egui::pos2(x0, top.max(body_top)),
                egui::pos2(x3, bottom.min(left_rect.bottom())),
            );
            if visible_pair.height() <= 0.0 {
                continue;
            }
            let row_resp = overlay.interact(
                visible_pair,
                base_id.with(("matrix_left_row", task.id.as_str())),
                egui::Sense::click(),
            );
            // 编号（跨计划/执行合并）
            grid::text_cell(
                &mut overlay,
                egui::Rect::from_min_max(egui::pos2(x0, top), egui::pos2(x1, bottom)),
                task.code.trim(),
                true,
                true,
                theme::text(),
            );
            // 任务名称 + 负责人短名合并区
            let name_rect = egui::Rect::from_min_max(
                egui::pos2(x1, top),
                egui::pos2(x2, (bottom - 22.0).max(top + 18.0)),
            );
            grid::text_cell_mode(
                &mut overlay,
                name_rect,
                task.name.trim(),
                false,
                true,
                theme::text(),
                wrap,
            );
            let owners_short: String = week_task_owner_names(task)
                .iter()
                .map(|name| owner_short_name(name))
                .collect::<Vec<_>>()
                .join("、");
            let sub_rect = egui::Rect::from_min_max(
                egui::pos2(x1, (bottom - 22.0).max(name_rect.bottom())),
                egui::pos2(x2, bottom),
            );
            grid::text_cell_mode(
                &mut overlay,
                sub_rect,
                &owners_short,
                false,
                false,
                theme::text_soft(),
                false,
            );
            // 阶段列：计划 / 执行各一行
            for (ry, rh, label) in [(top, plan_h, "计划"), (top + plan_h, exec_h, "执行")] {
                grid::text_cell(
                    &mut overlay,
                    egui::Rect::from_min_max(egui::pos2(x2, ry), egui::pos2(x3, ry + rh)),
                    label,
                    true,
                    false,
                    theme::text(),
                );
                grid::line(&mut overlay, x2, ry + rh, x3, ry + rh, theme::border());
            }
            grid::line(&mut overlay, x0, bottom, x3, bottom, theme::border());
            grid::line(&mut overlay, x1, top, x1, bottom, theme::border());

            let tip = format!(
                "{}（{}）\n来源：{}\n负责人：{}\n{}当前周（{}）填报",
                task.name.trim(),
                task.code.trim(),
                if task.source.trim().is_empty() {
                    "未填写"
                } else {
                    task.source.trim()
                },
                if task.owners.is_empty() {
                    "未指派".to_string()
                } else {
                    task.owners.join("、")
                },
                if archived { "查看" } else { "双击编辑" },
                week::week_label(week_now),
            );
            row_resp.clone().on_hover_text(tip);
            let entry_now = doc.entry(&task.id, week_now);
            let default_entry = WeekEntry::default();
            let entry_now = entry_now.unwrap_or(&default_entry);
            let next_now_week = shift_week_start(week_now, 7);
            let next_plan_now = doc
                .entry(&task.id, &next_now_week)
                .map(|e| e.plan.as_str())
                .unwrap_or("");
            if row_resp.double_clicked() || (archived && row_resp.clicked()) {
                *pending_modal = Some(edit_modal(
                    *doc_index,
                    task,
                    week_now,
                    entry_now,
                    next_plan_now,
                ));
            }
            egui::Popup::context_menu(&row_resp).show(|ui| {
                if archived {
                    if ui
                        .add(theme::menu_item(theme::Icon::Eye, "查看本周详情"))
                        .clicked()
                    {
                        *pending_modal = Some(edit_modal(
                            *doc_index,
                            task,
                            week_now,
                            entry_now,
                            next_plan_now,
                        ));
                        ui.close();
                    }
                } else {
                    task_context_menu_items(
                        ui,
                        doc,
                        *doc_index,
                        task,
                        week_now,
                        entry_now,
                        next_plan_now,
                        "编辑本周",
                        pending_modal,
                        archive_task,
                    );
                }
            });
        }
        // 左侧外框底线与右边框加深
        overlay.painter().rect_stroke(
            left_rect,
            0.0,
            egui::Stroke::new(1.0, theme::border()),
            egui::StrokeKind::Inside,
        );
    }

    // 2) 右上方固定时间表头（月份带按周四归月 + 周标签）
    let head_left = (inner.left() + geom.left_w).min(inner.right());
    let head_rect = egui::Rect::from_min_max(
        egui::pos2(head_left, inner.top()),
        egui::pos2(
            inner.right(),
            (inner.top() + geom.header_h).min(inner.bottom()),
        ),
    );
    {
        let mut overlay = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(head_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        overlay.set_clip_rect(head_rect);
        let _blocker = overlay.interact(
            head_rect,
            base_id.with("head_blocker"),
            egui::Sense::click(),
        );
        overlay
            .painter()
            .rect_filled(head_rect, 0.0, theme::surface_sunk());
        let band_h = geom.header_top_h;
        let bands = matrix_month_bands(&weeks);
        for (bi, band) in bands.iter().enumerate() {
            let sx = origin.x + geom.left_w + band.start as f32 * geom.week_w;
            let ex = origin.x + geom.left_w + band.end as f32 * geom.week_w;
            let band_rect = egui::Rect::from_min_max(
                egui::pos2(sx, head_rect.top()),
                egui::pos2(ex, head_rect.top() + band_h),
            );
            if !band_rect.intersects(head_rect) {
                continue;
            }
            let label = month_band_label(&bands, bi, ex - sx);
            grid::text_cell(&mut overlay, band_rect, &label, true, true, theme::text());
            grid::line(
                &mut overlay,
                ex,
                head_rect.top(),
                ex,
                head_rect.top() + band_h,
                theme::border(),
            );
        }
        for (wi, week_start) in weeks.iter().enumerate() {
            let wx = origin.x + geom.left_w + wi as f32 * geom.week_w;
            let wr = egui::Rect::from_min_size(
                egui::pos2(wx, head_rect.top() + band_h),
                egui::vec2(geom.week_w, geom.header_h - band_h),
            );
            if !wr.intersects(head_rect) {
                continue;
            }
            if *week_start == week_now {
                overlay
                    .painter()
                    .rect_filled(wr, 0.0, theme::surface_active());
            }
            let label = matrix_week_header_label(week_start, geom.week_w, &overlay);
            grid::text_cell(&mut overlay, wr, &label, true, true, theme::text());
            grid::line(
                &mut overlay,
                wx,
                head_rect.top() + band_h,
                wx,
                head_rect.top() + geom.header_h,
                theme::border(),
            );
            let tip_resp = overlay.interact(
                wr.intersect(head_rect),
                base_id.with(("matrix_week_head", week_start.as_str())),
                egui::Sense::hover(),
            );
            tip_resp.on_hover_text(format!(
                "{}（点击查看以这周为中心的窗口按钮可用「前 7 周 / 后 7 周」）",
                week::week_label(week_start)
            ));
        }
        grid::line(
            &mut overlay,
            head_rect.left(),
            head_rect.top() + band_h,
            head_rect.right(),
            head_rect.top() + band_h,
            theme::border(),
        );
        overlay.painter().rect_stroke(
            head_rect,
            0.0,
            egui::Stroke::new(1.0, theme::border()),
            egui::StrokeKind::Inside,
        );
    }

    // 在内容视口底边画分隔线，与横向滚动条条带清晰分界，避免截断半行文字与滚动条视觉上粘连。
    ui.painter().line_segment(
        [
            egui::pos2(scroll_out.inner_rect.left(), scroll_out.inner_rect.bottom()),
            egui::pos2(
                scroll_out.inner_rect.right(),
                scroll_out.inner_rect.bottom(),
            ),
        ],
        egui::Stroke::new(1.0, theme::border_strong()),
    );
}

// ── 按任务看周（Timeline） ─────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn timeline_table(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    effective_filter: &WeeklyFilter,
    week_now: &str,
    archived: bool,
    selected_timeline_id: Option<&str>,
    next_week: &mut Option<String>,
    next_view: &mut Option<WeeklyView>,
    wrap: bool,
    filter_active: bool,
    default_group: Option<&str>,
    pending_modal: &mut Option<Modal>,
    _archive_task: &mut Option<String>,
    clear_filters: &mut bool,
) {
    // 与 Week / Matrix 同一谓词过滤候选任务集（状态按当前选中 tab.week 判定）。
    let candidates: Vec<(usize, &WeekTask)> = doc
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, task)| effective_filter.matches_in_week(doc, task, week_now))
        .collect();
    if candidates.is_empty() {
        empty_table_panel(
            ui,
            doc,
            "没有符合条件的任务",
            "状态筛选按当前周判定；清除筛选或修改组别/关键词后再看任务历史周。",
            filter_active,
            archived,
            default_group.unwrap_or(""),
            week_now,
            pending_modal,
            clear_filters,
        );
        return;
    }

    // 仅本次显示局部回退到第一项：绝不覆写 tab.timeline_task，清筛选后原选择自动恢复。
    let stored_in_candidates = selected_timeline_id
        .and_then(|id| candidates.iter().find(|(_, task)| task.id == id).copied());
    let (task_ti, task) = stored_in_candidates.unwrap_or(candidates[0]);

    let entry_map: HashMap<&str, &WeekEntry> = doc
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

    if weeks.is_empty() {
        ui.label(egui::RichText::new("这项任务还没有周填报记录。").color(theme::text()));
        if !archived {
            ui.add_space(6.0);
            let default_next = shift_week_start(week_now, 7);
            let next_plan = doc
                .entry(&task.id, &default_next)
                .map(|e| e.plan.clone())
                .unwrap_or_default();
            if ui
                .add(theme::secondary_icon_button(
                    theme::Icon::Plus,
                    "添加本周填报",
                ))
                .clicked()
            {
                *pending_modal = Some(edit_modal(
                    task_ti,
                    task,
                    week_now,
                    &WeekEntry::default(),
                    &next_plan,
                ));
            }
        }
        return;
    }

    let avail_w = (ui.available_width() - 16.0).max(300.0);
    let scaled = grid::scaled_cols_min(&TIMELINE_COLS, avail_w, &TIMELINE_MIN_COLS);
    let widths: Vec<f32> = scaled.iter().map(|c| c.width).collect();
    let total_w: f32 = widths.iter().sum();
    grid::frozen_header_table(
        ui,
        ("week_timeline_body", task.id.as_str()),
        &scaled,
        HEADER_H,
        |ui| {
            ui.set_width(total_w);
            ui.set_min_width(total_w);
            for (row_index, week_start) in weeks.iter().enumerate() {
                let empty_entry = WeekEntry::default();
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
                    week::week_label(week_start),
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
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(total_w, row_h), egui::Sense::hover());
                // 先注册行 click response 再画 cell 内容
                let row_resp = ui.interact(
                    rect,
                    egui::Id::unique(("timeline_row", task.id.as_str(), row_index)),
                    egui::Sense::click(),
                );
                grid::row_background(ui, rect, row_index % 2 == 1, false);
                let xs = grid::column_x(&widths, rect.left());
                for (ci, value) in values.iter().enumerate() {
                    let cell_rect = egui::Rect::from_min_size(
                        egui::pos2(xs[ci], rect.top()),
                        egui::vec2(xs[ci + 1] - xs[ci], row_h),
                    );
                    grid::text_cell_mode(ui, cell_rect, value, false, ci == 0, theme::text(), wrap);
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
                if row_resp.double_clicked() || (archived && row_resp.clicked()) {
                    *pending_modal = Some(edit_modal(task_ti, task, week_start, entry, next_plan));
                }
                egui::Popup::context_menu(&row_resp).show(|ui| {
                    if archived {
                        if ui
                            .add(theme::menu_item(theme::Icon::Eye, "查看这一周"))
                            .clicked()
                        {
                            *pending_modal =
                                Some(edit_modal(task_ti, task, week_start, entry, next_plan));
                            ui.close();
                        }
                    } else {
                        if ui
                            .add(theme::menu_item(theme::Icon::Edit, "编辑这一周"))
                            .clicked()
                        {
                            *pending_modal =
                                Some(edit_modal(task_ti, task, week_start, entry, next_plan));
                            ui.close();
                        }
                        if ui
                            .add(theme::menu_item(theme::Icon::Copy, "复制为新任务（本周）…"))
                            .clicked()
                        {
                            *pending_modal = Some(duplicate_task_modal(
                                doc, task, week_start, entry, next_plan,
                            ));
                            ui.close();
                        }
                        if ui
                            .add(theme::menu_danger_item(theme::Icon::Trash, "删除任务…"))
                            .clicked()
                        {
                            *pending_modal =
                                Some(Modal::confirm_delete(DeleteTarget::WeeklyTask {
                                    index: task_ti,
                                }));
                            ui.close();
                        }
                    }
                    if ui
                        .add(theme::menu_item(theme::Icon::Calendar, "转到这一周"))
                        .clicked()
                    {
                        *next_week = Some(week_start.clone());
                        *next_view = Some(WeeklyView::Week);
                        ui.close();
                    }
                });
            }
        },
    );
}

// ── 导出弹窗（与屏幕筛选一致） ─────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn export_scope_summary(
    doc: &WeeklyDoc,
    view: WeeklyView,
    group_key: Option<&str>,
    filter: &WeeklyFilter,
    status_filter: &str,
    owner_selected: Option<&str>,
    week_now: &str,
    selected_weeks_count: usize,
) -> String {
    let group_name = if view == WeeklyView::Timeline {
        if filter.group.trim().is_empty() {
            "全部组别".to_string()
        } else {
            filter.group.trim().to_string()
        }
    } else {
        match group_key {
            None => "全部组别".to_string(),
            Some(key) if key == UNGROUPED_GROUP_KEY || key.is_empty() => "未分组".to_string(),
            Some(key) => {
                let name = doc.group_name(key).trim();
                if name.is_empty() {
                    "未分组".to_string()
                } else {
                    name.to_string()
                }
            }
        }
    };
    let status_name = if status_filter.trim().is_empty() {
        "全部状态".to_string()
    } else {
        WeekStatus::from_filter_text(status_filter)
            .map(|s| s.label().to_string())
            .unwrap_or_else(|| status_filter.trim().to_string())
    };
    let owner_part = if view == WeeklyView::Owner {
        match owner_selected {
            None => "责任人「全部责任人」".to_string(),
            Some(key) if key == UNASSIGNED_OWNER_KEY => "责任人「未指派」".to_string(),
            Some(key) => {
                let short = key
                    .split_once('\u{1f}')
                    .map(|(s, _)| s.to_string())
                    .unwrap_or_else(|| key.to_string());
                format!("责任人「{short}」")
            }
        }
    } else if filter.owner.trim().is_empty() {
        "责任人「全部」".to_string()
    } else {
        format!("责任人含「{}」", filter.owner.trim())
    };
    let week_label = week::parse_date(week_now)
        .map(|d| format!("第{}周", week::iso_week_number(d)))
        .unwrap_or_else(|| week_now.to_string());
    format!(
        "范围：组别「{group_name}」 · 状态「{status_name}」 · {owner_part} · 当前周{week_label}（共勾选 {selected_weeks_count} 周）"
    )
}

fn export_window(ui: &mut egui::Ui, tab: &mut PlanTab, state: &mut State) {
    let candidates = tab.export_candidates.clone();
    let LoadedDoc::Weekly(doc) = &tab.doc else {
        tab.export_panel = false;
        return;
    };
    let group_key = current_group_filter_id(doc, tab.view, tab.week_group_tab);
    let effective_filter = effective_weekly_filter(
        doc,
        tab.view,
        group_key.as_deref(),
        &tab.weekly_filter,
        &tab.week_status_filter,
        tab.owner_selected.as_deref(),
    );
    let matched_count = doc
        .tasks
        .iter()
        .filter(|task| effective_filter.matches_in_week(doc, task, &tab.week))
        .count();
    let scope_text = export_scope_summary(
        doc,
        tab.view,
        group_key.as_deref(),
        &tab.weekly_filter,
        &tab.week_status_filter,
        tab.owner_selected.as_deref(),
        &tab.week,
        tab.export_selected.len(),
    );
    let can_export = !tab.export_selected.is_empty() && matched_count > 0;
    let mut confirm = false;
    let mut cancel = false;
    let ctx = ui.ctx().clone();
    let (_, dismissed) = floating_modal(
        &ctx,
        egui::Id::unique("weekly_export_modal"),
        "导出周矩阵报表",
        480.0,
        |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&scope_text)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text()),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
            ui.label(
                egui::RichText::new(format!("按当前筛选匹配 {matched_count} 项任务。勾选要导出的周，标题期间与月份表头按实际日期自动生成："))
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            );
            let list_h = modal_body_height(&ctx, 240.0).clamp(96.0, 260.0);
            egui::ScrollArea::vertical()
                .id_salt("weekly_export_weeks")
                .max_height(list_h)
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
            if !can_export {
                ui.horizontal(|ui| {
                    ui.add(
                        theme::Icon::TriangleAlert
                            .image_sized(14.0)
                            .tint(theme::warn()),
                    );
                    ui.label(
                        egui::RichText::new(if matched_count == 0 {
                            "当前筛选下没有任务，请调整筛选后再导出。"
                        } else {
                            "请至少勾选一周后再导出。"
                        })
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text()),
                    );
                });
            }
            let choice =
                modal_buttons_with(ui, None, can_export, theme::Icon::HardDriveDownload, "导出");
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
    if confirm && can_export {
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
                    filter: effective_filter,
                    current_week: tab.week.clone(),
                },
            });
            tab.export_panel = false;
        }
    }
}

// ── 弹窗调度与只读详情 ─────────────────────────────────────────────────────

fn handle_modal(
    ui: &mut egui::Ui,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    modal: Modal,
) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    if tab.archived {
        return match modal {
            Modal::WeekTask {
                editing,
                task,
                week,
                plan,
                exec,
                next_plan,
                status,
            } => readonly_week_task_modal(
                &ctx, tab, editing, task, week, plan, exec, next_plan, status,
            ),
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
            // 归档计划禁止任何删除确认与编辑保存弹窗
            _ => {
                tab.modal_error = None;
                None
            }
        };
    }

    match modal {
        Modal::Metadata {
            title,
            note,
            comment,
        } => metadata_modal(&ctx, store, tab, state, title, note, comment),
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
        Modal::ConfirmDelete { target, return_to } => {
            delete_confirm_modal(&ctx, store, tab, state, target, return_to)
        }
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

#[allow(clippy::too_many_arguments)]
fn readonly_week_task_modal(
    ctx: &egui::Context,
    tab: &PlanTab,
    editing: Option<usize>,
    task: WeekTask,
    week: String,
    plan: String,
    exec: String,
    next_plan: String,
    status: WeekStatus,
) -> Option<Modal> {
    let norm_week = week::normalize_week_start(&week);
    let (group_name, cur_plan, cur_exec, cur_next, cur_status, owners_full) = {
        let LoadedDoc::Weekly(doc) = &tab.doc else {
            return None;
        };
        let group_name = if task_group_id(doc, &task).is_empty() {
            "未分组".to_string()
        } else {
            doc.group_name(&task.group_id).to_string()
        };
        let entry = doc.entry(&task.id, &norm_week);
        let next_w = shift_week_start(&norm_week, 7);
        let next_plan_doc = doc
            .entry(&task.id, &next_w)
            .map(|e| e.plan.clone())
            .unwrap_or_else(|| next_plan.clone());
        (
            group_name,
            entry
                .map(|e| e.plan.clone())
                .unwrap_or_else(|| plan.clone()),
            entry
                .map(|e| e.exec.clone())
                .unwrap_or_else(|| exec.clone()),
            next_plan_doc,
            entry.map(|e| e.status).unwrap_or(status),
            task.owners.join("\n"),
        )
    };
    let names = week_task_owner_names(&task);
    let owners_display = if names.is_empty() {
        "未指派".to_string()
    } else {
        names.join("、")
    };
    let week_label = if week::parse_date(&norm_week).is_some() {
        week::week_label(&norm_week)
    } else {
        week.clone()
    };
    let mut close = false;
    let (_, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_task_readonly_modal", tab.manuscript_id)),
        "周任务详情（只读）",
        760.0,
        |ui| {
            let body_h = modal_body_height(ctx, 480.0);
            egui::ScrollArea::vertical()
                .id_salt("week_task_readonly_scroll")
                .scroll([false, true])
                .auto_shrink([false, false])
                .max_height(body_h)
                .min_scrolled_height(body_h)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new("编号")
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text_soft()),
                        );
                        ui.label(
                            egui::RichText::new(if task.code.trim().is_empty() {
                                "—".to_string()
                            } else {
                                task.code.trim().to_string()
                            })
                            .color(theme::text()),
                        );
                        ui.separator();
                        ui.label(
                            egui::RichText::new("所属组别")
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text_soft()),
                        );
                        ui.label(egui::RichText::new(&group_name).color(theme::text()));
                    });
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(task.name.trim())
                            .size(theme::font_sizes::HEADING - 2.0)
                            .strong()
                            .color(theme::text()),
                    )
                    .on_hover_text(task.name.trim());
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new("来源：")
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text_soft()),
                        );
                        ui.label(
                            egui::RichText::new(if task.source.trim().is_empty() {
                                "未填写"
                            } else {
                                task.source.trim()
                            })
                            .color(theme::text()),
                        );
                    });
                    let owners_resp = ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new("负责人：")
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text_soft()),
                        );
                        ui.label(egui::RichText::new(&owners_display).color(theme::text()));
                    });
                    if !owners_full.trim().is_empty() {
                        owners_resp.response.on_hover_text(&owners_full);
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(week_label.clone())
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text()),
                        );
                        week_status_badge(ui, cur_status);
                    });
                    ui.add_space(8.0);
                    for (title, body) in [
                        ("本周计划", cur_plan.as_str()),
                        ("本周情况", cur_exec.as_str()),
                        ("下周计划", cur_next.as_str()),
                    ] {
                        egui::Frame::new()
                            .fill(theme::surface_sunk())
                            .stroke(egui::Stroke::new(1.0, theme::border()))
                            .corner_radius(theme::chrome_radius(6))
                            .inner_margin(egui::Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(egui::RichText::new(title).strong().color(theme::text()));
                                if body.trim().is_empty() {
                                    ui.label(
                                        egui::RichText::new("未填写").color(theme::text_soft()),
                                    );
                                } else {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(body.trim()).color(theme::text()),
                                        )
                                        .wrap_mode(egui::TextWrapMode::Wrap),
                                    );
                                }
                            });
                        ui.add_space(6.0);
                    }
                });
            close = modal_close_only_buttons(ui);
        },
    );
    if close || dismissed {
        return None;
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

fn save_and_reload(
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    comment: &str,
) -> Result<(), String> {
    let result = {
        let LoadedDoc::Weekly(doc) = &mut tab.doc else {
            return Err("文档类型不符".into());
        };
        store
            .save_weekly_with_comment(doc, comment)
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

/// 删除前统一确认：按稳定 id 定位删除；取消/Esc 恢复 `return_to` 中的完整草稿。
fn delete_confirm_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    target: DeleteTarget,
    return_to: Option<Box<Modal>>,
) -> Option<Modal> {
    let last_id_key = egui::Id::unique(("week_del_expected_id", tab.manuscript_id));
    let (title, detail, can_delete, expected_id, is_task) = {
        let LoadedDoc::Weekly(doc) = &tab.doc else {
            return None;
        };
        let from_return_task_id = return_to.as_deref().and_then(|m| match m {
            Modal::WeekTask { task, .. } => Some(task.id.clone()),
            _ => None,
        });
        let saved_id: Option<String> = ctx.data(|data| data.get_temp::<String>(last_id_key));
        match &target {
            DeleteTarget::WeeklyGroup { index } => {
                if let Some(group) = doc.groups.get(*index) {
                    let gid = group.id.clone();
                    let used_active = group_active_task_count(doc, &gid);
                    let archived_count = doc
                        .tasks
                        .iter()
                        .filter(|task| task.group_id == gid && task.archived)
                        .count();
                    let detail = if used_active > 0 {
                        format!(
                            "该组别仍有 {used_active} 项未归档任务，不能删除。先把任务移到别的组、归档或删除任务。"
                        )
                    } else if archived_count > 0 {
                        format!(
                            "组别内没有未归档任务。删除后，另有 {archived_count} 项已归档任务会移入未分组并继续保留归档。"
                        )
                    } else {
                        "这个组别没有任务，会从台账中移除。".to_string()
                    };
                    (
                        format!("组别「{}」", group.name.trim()),
                        detail,
                        used_active == 0,
                        Some(gid),
                        false,
                    )
                } else {
                    (
                        "该组别".to_string(),
                        "该组别已不存在，可能已被其它窗口删除。".to_string(),
                        false,
                        saved_id,
                        false,
                    )
                }
            }
            DeleteTarget::WeeklyTask { index } => {
                let direct = doc.tasks.get(*index);
                let task_ref = direct.or_else(|| {
                    let id = from_return_task_id.as_deref().or(saved_id.as_deref());
                    id.and_then(|id| doc.tasks.iter().find(|t| t.id == id))
                });
                if let Some(task) = task_ref {
                    let weeks = doc
                        .entries
                        .iter()
                        .filter(|entry| entry.task_id == task.id && !entry.is_empty())
                        .count();
                    (
                        format!("周任务「{}」", task.name.trim()),
                        format!("该任务在所有周的 {weeks} 条填报记录会一并删除。"),
                        true,
                        Some(task.id.clone()),
                        true,
                    )
                } else {
                    (
                        "该周任务".to_string(),
                        "该任务已被其它窗口删除，无法重复删除。".to_string(),
                        false,
                        saved_id,
                        true,
                    )
                }
            }
            DeleteTarget::RoadmapCategory { .. }
            | DeleteTarget::RoadmapTask { .. }
            | DeleteTarget::RoadmapNode { .. } => return return_to.map(|b| *b),
        }
    };
    if let Some(id) = &expected_id {
        ctx.data_mut(|data| data.insert_temp(last_id_key, id.clone()));
    }

    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_delete_confirm", tab.manuscript_id)),
        "确认删除",
        460.0,
        |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    theme::Icon::TriangleAlert
                        .image_sized(16.0)
                        .tint(theme::warn()),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("确定删除{title}？"))
                            .strong()
                            .color(theme::text()),
                    )
                    .wrap_mode(egui::TextWrapMode::Wrap),
                );
            });
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(egui::RichText::new(&detail).color(theme::text()))
                    .wrap_mode(egui::TextWrapMode::Wrap),
            );
            ui.add_space(6.0);
            if can_delete {
                ui.label(
                    egui::RichText::new("删除后会立即保存并提交新版本，可在「版本」中回退。")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                );
            }
            modal_delete_buttons(ui, tab.modal_error.as_deref(), can_delete)
        },
    );
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return return_to.map(|b| *b);
    }
    if choice == ModalChoice::Save && can_delete {
        let removed = {
            let LoadedDoc::Weekly(doc) = &mut tab.doc else {
                return None;
            };
            match (&expected_id, is_task) {
                (Some(id), true) => apply_delete_task_by_id(doc, id),
                (Some(id), false) => apply_delete_group_by_id(doc, id),
                (None, _) => apply_delete_target(doc, &target),
            }
        };
        if !removed {
            tab.modal_error = Some(if is_task {
                "该任务已被其它窗口删除，无法重复删除。".into()
            } else {
                "该组别已被其它窗口删除或仍有未归档任务。".into()
            });
            return Some(Modal::ConfirmDelete { target, return_to });
        }
        if save_and_reload(store, tab, state, "删除").is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::ConfirmDelete { target, return_to });
    }
    Some(Modal::ConfirmDelete { target, return_to })
}

fn metadata_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    mut title: String,
    mut note: String,
    mut comment: String,
) -> Option<Modal> {
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_meta_modal", tab.manuscript_id)),
        "编辑周工作计划元数据",
        480.0,
        |ui| {
            ui.label("标题");
            ui.add(egui::TextEdit::singleline(&mut title).desired_width(ui.available_width()));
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
            ui.add_space(6.0);
            ui.label("版本说明");
            ui.add(
                egui::TextEdit::singleline(&mut comment)
                    .hint_text("本次修改说明（可选，写入版本记录）")
                    .desired_width(ui.available_width()),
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
            return Some(Modal::Metadata {
                title,
                note,
                comment,
            });
        }
        if let LoadedDoc::Weekly(doc) = &mut tab.doc {
            doc.title = title.trim().to_string();
            doc.note = note.clone();
        }
        let save_comment = comment.trim().to_string();
        if save_and_reload(store, tab, state, &save_comment).is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::Metadata {
            title,
            note,
            comment,
        });
    }
    Some(Modal::Metadata {
        title,
        note,
        comment,
    })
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
    let mut restore_task_id: Option<String> = None;
    let editing_group_id: Option<String> = match &tab.doc {
        LoadedDoc::Weekly(doc) => editing
            .and_then(|index| doc.groups.get(index))
            .map(|group| group.id.clone()),
        _ => None,
    };
    let list_h = modal_body_height(ctx, 175.0).min((ctx.content_rect().height() - 270.0).max(96.0));
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_group_modal", tab.manuscript_id)),
        "管理组别",
        500.0,
        |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new("组别用于周台账顶部的组别标签。组别下没有未归档任务即可删除；仅含已归档任务时，删除组别会把这些任务移入未分组并保留归档。")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
            ui.add_space(6.0);
            if let LoadedDoc::Weekly(doc) = &tab.doc {
                let archived_tasks: Vec<(String, String)> = doc
                    .tasks
                    .iter()
                    .filter(|task| task.archived)
                    .map(|task| {
                        (
                            task.id.clone(),
                            format!("{}  {}", task.code.trim(), task.name.trim()),
                        )
                    })
                    .collect();
                egui::ScrollArea::vertical()
                    .id_salt("week_group_list_scroll")
                    .max_height(list_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (index, group) in doc.groups.iter().enumerate() {
                            let used = group_active_task_count(doc, &group.id);
                            egui::containers::Sides::new()
                                .shrink_left()
                                .height(30.0)
                                .show(
                                    ui,
                                    |left_ui| {
                                        left_ui.label(
                                            egui::RichText::new(format!("{}.", index + 1))
                                                .color(theme::text_soft()),
                                        );
                                        left_ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(group.name.trim())
                                                    .color(theme::text()),
                                            )
                                            .truncate(),
                                        );
                                        left_ui.label(
                                            egui::RichText::new(format!("{used} 项"))
                                                .size(theme::font_sizes::SMALL)
                                                .color(theme::text_soft()),
                                        );
                                    },
                                    |right_ui| {
                                        if used == 0
                                            && right_ui
                                                .add(
                                                    theme::warning_icon_button(
                                                        theme::Icon::Trash,
                                                        "删除",
                                                    )
                                                    .small(),
                                                )
                                                .clicked()
                                        {
                                            delete = Some(index);
                                        }
                                        if right_ui.small_button("改名").clicked() {
                                            editing = Some(index);
                                            name = group.name.clone();
                                        }
                                    },
                                );
                        }
                        if archived_tasks.is_empty() {
                            if doc.groups.is_empty() {
                                ui.label(
                                    egui::RichText::new("还没有组别，可在下方输入名称新增。")
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text_soft()),
                                );
                            }
                        } else {
                            ui.add_space(6.0);
                            ui.separator();
                            ui.label(
                                egui::RichText::new(format!(
                                    "已归档任务（{}）",
                                    archived_tasks.len()
                                ))
                                .strong()
                                .color(theme::text()),
                            );
                            for (tid, label) in &archived_tasks {
                                egui::containers::Sides::new()
                                    .shrink_left()
                                    .height(28.0)
                                    .show(
                                        ui,
                                        |left_ui| {
                                            left_ui
                                                .add(
                                                    egui::Label::new(
                                                        egui::RichText::new(label)
                                                            .size(theme::font_sizes::SMALL)
                                                            .color(theme::text()),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(label);
                                        },
                                        |right_ui| {
                                            if right_ui.small_button("恢复").clicked() {
                                                restore_task_id = Some(tid.clone());
                                            }
                                        },
                                    );
                            }
                        }
                    });
            }
            ui.add_space(6.0);
            ui.label(if editing.is_some() {
                "修改组别名"
            } else {
                "新增组别名"
            });
            ui.add(egui::TextEdit::singleline(&mut name).desired_width(ui.available_width()));
            if editing.is_some() && ui.small_button("取消改名，转为新增组别").clicked() {
                editing = None;
                name.clear();
            }
            modal_buttons(ui, tab.modal_error.as_deref())
        },
    );
    if let Some(index) = delete {
        tab.modal_error = None;
        return Some(Modal::ConfirmDelete {
            target: DeleteTarget::WeeklyGroup { index },
            return_to: Some(Box::new(Modal::WeeklyGroup { editing, name })),
        });
    }
    if let Some(task_id) = restore_task_id {
        // 恢复归档立即写库并 reload，不在内存留下未保存脏改动。
        let changed = match &mut tab.doc {
            LoadedDoc::Weekly(doc) => set_week_task_archived(doc, &task_id, false),
            _ => false,
        };
        if changed && save_and_reload(store, tab, state, "恢复归档周任务").is_ok() {
            tab.modal_error = None;
            state.ok("已恢复周任务");
        }
        return Some(Modal::WeeklyGroup { editing, name });
    }
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Save {
        let result = match &mut tab.doc {
            LoadedDoc::Weekly(doc) => {
                apply_group_save(doc, editing, &name, editing_group_id.as_deref())
            }
            _ => Err("文档类型不符".into()),
        };
        match result {
            Err(message) => {
                tab.modal_error = Some(message);
                return Some(Modal::WeeklyGroup { editing, name });
            }
            Ok(()) => {
                if save_and_reload(store, tab, state, "保存组别").is_ok() {
                    tab.modal_error = None;
                    return None;
                }
                return Some(Modal::WeeklyGroup { editing, name });
            }
        }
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
    mut task: WeekTask,
    mut week: String,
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
            let body_height =
                modal_body_height(ctx, 440.0).min((ctx.content_rect().height() - 248.0).max(96.0));
            egui::ScrollArea::vertical()
                .id_salt("week_task_modal_scroll")
                .scroll([false, true])
                .auto_shrink([false, false])
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // 三列表单：窄弹窗自动折为两行，杜绝硬下限溢出（L11）。
                    let total = ui.available_width();
                    if total >= 540.0 {
                        let spacing = ui.spacing().item_spacing.x;
                        let inner_w = total - spacing * 2.0;
                        let group_width = (inner_w * 0.28).max(110.0);
                        let code_width = (inner_w * 0.18).max(80.0);
                        let source_width = (inner_w - group_width - code_width).max(120.0);
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(group_width);
                                ui.label("组别");
                                group_combo(
                                    ui,
                                    &groups,
                                    &mut task.group_id,
                                    group_width,
                                    tab.manuscript_id,
                                );
                            });
                            ui.vertical(|ui| {
                                ui.set_width(code_width);
                                ui.label("编号");
                                ui.add(
                                    egui::TextEdit::singleline(&mut task.code)
                                        .desired_width(ui.available_width()),
                                );
                            });
                            ui.vertical(|ui| {
                                ui.set_width(source_width);
                                ui.label("任务来源");
                                ui.add(
                                    egui::TextEdit::singleline(&mut task.source)
                                        .desired_width(ui.available_width()),
                                );
                            });
                        });
                    } else {
                        ui.horizontal_top(|ui| {
                            let half = ((ui.available_width() - 8.0) / 2.0).max(110.0);
                            ui.vertical(|ui| {
                                ui.set_width(half);
                                ui.label("组别");
                                group_combo(
                                    ui,
                                    &groups,
                                    &mut task.group_id,
                                    half,
                                    tab.manuscript_id,
                                );
                            });
                            ui.vertical(|ui| {
                                ui.set_width(half);
                                ui.label("编号");
                                ui.add(
                                    egui::TextEdit::singleline(&mut task.code)
                                        .desired_width(ui.available_width()),
                                );
                            });
                        });
                        ui.label("任务来源");
                        ui.add(
                            egui::TextEdit::singleline(&mut task.source)
                                .desired_width(ui.available_width()),
                        );
                    }
                    ui.add_space(6.0);
                    ui.label("任务名称");
                    ui.add(
                        egui::TextEdit::multiline(&mut task.name)
                            .desired_rows(2)
                            .desired_width(ui.available_width()),
                    )
                    .widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::accesskit::Role::TextInput,
                            true,
                            "任务名称",
                        )
                    });
                    ui.add_space(4.0);
                    ui.label("负责人（可多个，顿号分隔会自动拆为多人）");
                    ui.horizontal_wrapped(|ui| {
                        for (index, owner) in task.owners.iter_mut().enumerate() {
                            // TextEdit + 移除按钮包成不可拆组再参与 wrap（L11）
                            ui.scope(|ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.add(
                                        egui::TextEdit::singleline(owner)
                                            .hint_text("姓名")
                                            .desired_width(156.0),
                                    );
                                    if theme::icon_button(ui, theme::Icon::X, "移除负责人")
                                        .clicked()
                                    {
                                        remove_owner = Some(index);
                                    }
                                });
                            });
                        }
                        if ui
                            .add(theme::icon_text_button(theme::Icon::Plus, "添加负责人"))
                            .clicked()
                        {
                            task.owners.push(String::new());
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("填报周次（周一）");
                        ui.add(
                            egui::TextEdit::singleline(&mut week)
                                .hint_text("YYYY-MM-DD")
                                .desired_width(118.0),
                        );
                        if week::parse_date(week.trim()).is_some() {
                            ui.label(
                                egui::RichText::new(week::week_label(week.trim()))
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                            );
                        } else {
                            ui.add(
                                theme::Icon::TriangleAlert
                                    .image_sized(14.0)
                                    .tint(theme::warn()),
                            );
                            ui.label(
                                egui::RichText::new("请输入 YYYY-MM-DD 格式的有效日期")
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text()),
                            );
                        }
                    });
                    ui.add_space(4.0);
                    // 三段正文：宽度 ≥560 三列，否则纵向堆叠铺满可用宽，任何窗口宽都不溢出。
                    let body_w = ui.available_width();
                    if body_w >= 560.0 {
                        let col_w = ((body_w - 16.0) / 3.0).floor().max(120.0);
                        ui.columns(3, |columns| {
                            columns[0].label("任务要求（本周计划）");
                            fixed_text_area(
                                &mut columns[0],
                                ("week_plan_field", tab.manuscript_id, 0),
                                4,
                                col_w,
                                &mut plan,
                                "",
                            );
                            columns[1].label("本周情况");
                            fixed_text_area(
                                &mut columns[1],
                                ("week_exec_field", tab.manuscript_id, 1),
                                4,
                                col_w,
                                &mut exec,
                                "",
                            );
                            columns[2].label("下周计划（写入下一周）");
                            fixed_text_area(
                                &mut columns[2],
                                ("week_next_plan_field", tab.manuscript_id, 2),
                                4,
                                col_w,
                                &mut next_plan,
                                "",
                            );
                        });
                    } else {
                        for (title, salt, buf) in [
                            ("任务要求（本周计划）", 0usize, &mut plan),
                            ("本周情况", 1usize, &mut exec),
                            ("下周计划（写入下一周）", 2usize, &mut next_plan),
                        ] {
                            ui.label(title);
                            let avail = ui.available_width();
                            fixed_text_area(
                                ui,
                                ("week_area_narrow", tab.manuscript_id, salt),
                                3,
                                avail,
                                buf,
                                "",
                            );
                            ui.add_space(4.0);
                        }
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("状态");
                        ui.add_space(4.0);
                        for option in WeekStatus::ALL {
                            ui.radio_value(
                                &mut status,
                                option,
                                egui::RichText::new(option.label()).color(theme::text()),
                            );
                        }
                    });
                });
            // 删除入口放在固定底栏区（不进滚动体）：任意窗口高度下都直接可见可点，且不撑高弹窗。
            if editing.is_some() {
                ui.add_space(4.0);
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
            // return_to 装回当前完整草稿（task 已被闭包内 TextEdit 原地更新，同步带回表单字段）。
            return Some(Modal::ConfirmDelete {
                target: DeleteTarget::WeeklyTask { index },
                return_to: Some(Box::new(Modal::WeekTask {
                    editing: Some(index),
                    task: task.clone(),
                    week: week.clone(),
                    plan: plan.clone(),
                    exec: exec.clone(),
                    next_plan: next_plan.clone(),
                    status,
                })),
            });
        }
        return None;
    }
    if choice == ModalChoice::Save {
        let save_result = match &mut tab.doc {
            LoadedDoc::Weekly(doc) => apply_week_task_save(
                doc,
                editing,
                &task,
                &week,
                &plan,
                &exec,
                &next_plan,
                status,
                if editing.is_some() {
                    Some(task.id.as_str())
                } else {
                    None
                },
            ),
            _ => Err("文档类型不符".into()),
        };
        if let Err(message) = save_result {
            tab.modal_error = Some(message);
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
        if save_and_reload(store, tab, state, "保存周任务").is_ok() {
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

fn group_combo(
    ui: &mut egui::Ui,
    groups: &[(String, String)],
    group_id: &mut String,
    width: f32,
    manuscript_id: i64,
) {
    let current = if group_id.is_empty() {
        "未分组".to_string()
    } else {
        groups
            .iter()
            .find(|(id, _)| id.as_str() == group_id.as_str())
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| "未分组".to_string())
    };
    egui::ComboBox::from_id_salt(("week_task_group_modal", manuscript_id))
        .selected_text(current)
        .width(width)
        .show_ui(ui, |ui| {
            if selected_label(ui, group_id.is_empty(), "未分组").clicked() {
                group_id.clear();
            }
            for (id, name) in groups {
                if selected_label(ui, group_id.as_str() == id.as_str(), name).clicked() {
                    *group_id = id.clone();
                }
            }
        });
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
    let mut close_clicked = false;
    let list_h = modal_body_height(ctx, 320.0).max(120.0);
    let (_, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_versions_modal", tab.manuscript_id)),
        "版本历史",
        560.0,
        |ui| {
            ui.label(
                egui::RichText::new("每次保存自动提交一个版本；可以回退到任一旧版本（回退会追加一个新版本，不抹掉历史）。")
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            );
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("week_versions_scroll")
                .max_height(list_h)
                .min_scrolled_height(list_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for version in list.iter().rev() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(format!("第 {} 版", version.version_number))
                                    .strong()
                                    .color(theme::text()),
                            );
                            if version.is_latest {
                                theme::chip(ui, "当前", theme::text(), theme::accent_soft());
                            }
                            ui.label(
                                egui::RichText::new(
                                    version
                                        .created_at
                                        .get(..16)
                                        .unwrap_or(&version.created_at)
                                        .replace('T', " "),
                                )
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text_soft()),
                            );
                        });
                        if !version.name.trim().is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(version.name.trim()).color(theme::text()),
                                )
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
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                                )
                                .wrap_mode(egui::TextWrapMode::Wrap),
                            );
                        }
                        if !version.is_latest && !tab.archived {
                            if *confirm == Some(version.version_number) {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new("确定回退到这个版本？")
                                            .color(theme::text()),
                                    );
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
                egui::Frame::new()
                    .fill(theme::danger_soft())
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(error).color(theme::text()));
                    });
            }
            close_clicked = modal_close_only_buttons(ui);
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
    if dismissed || close_clicked {
        tab.modal_error = None;
        return None;
    }
    Some(Modal::Versions {
        list: list.to_vec(),
        confirm: *confirm,
    })
}

// ── 测试样张场景（仅测试构建，内存修改不落库） ─────────────────────────────

#[cfg(test)]
fn apply_weekly_debug_scene(ui: &egui::Ui, state: &mut State, tab: &mut PlanTab) {
    const SCENES: [&str; 5] = [
        "owner_unassigned",
        "owner_same_name",
        "week_all_statuses",
        "timeline_empty",
        "matrix_status_filter",
    ];
    let Some(scene) = state.debug_open.filter(|s| SCENES.contains(s)) else {
        return;
    };
    state.debug_open = None;
    let applied_key = ui
        .scope_id()
        .with(("weekly_debug_scene_applied", tab.manuscript_id));
    let already: Option<&'static str> = ui.ctx().data(|data| data.get_temp(applied_key));
    if already == Some(scene) {
        return;
    }
    ui.ctx()
        .data_mut(|data| data.insert_temp(applied_key, scene));

    let LoadedDoc::Weekly(doc) = &mut tab.doc else {
        return;
    };
    let first_gid = doc
        .groups
        .first()
        .map(|group| group.id.clone())
        .unwrap_or_default();
    let week_now = week::normalize_week_start(&tab.week);
    tab.week = week_now.clone();

    let mut insert_pos = 0usize;
    let mut ensure_task_with_entry = |doc: &mut WeeklyDoc,
                                      id: &str,
                                      group_id: &str,
                                      code: &str,
                                      name: &str,
                                      owners: Vec<String>,
                                      status: WeekStatus| {
        if !doc.tasks.iter().any(|t| t.id == id) {
            let at = insert_pos.min(doc.tasks.len());
            doc.tasks.insert(
                at,
                WeekTask {
                    id: id.to_string(),
                    group_id: group_id.to_string(),
                    code: code.to_string(),
                    name: name.to_string(),
                    source: "样张演示".to_string(),
                    owners,
                    archived: false,
                },
            );
            insert_pos += 1;
        }
        let entry = doc.entry_mut(id, &week_now);
        if entry.plan.trim().is_empty() {
            entry.plan = format!("{name}：本周推进计划");
        }
        if entry.exec.trim().is_empty() {
            entry.exec = format!("{name}：当前执行情况");
        }
        entry.status = status;
    };

    match scene {
        "owner_unassigned" => {
            tab.view = WeeklyView::Owner;
            tab.week_group_tab = 0;
            tab.owner_selected = None;
            tab.owner_page = 0;
            tab.weekly_filter = WeeklyFilter::default();
            tab.week_status_filter.clear();
            ensure_task_with_entry(
                doc,
                "debug-unassigned-task",
                &first_gid,
                "9-9",
                "跨部门临时协调事项（未分工）",
                Vec::new(),
                WeekStatus::None,
            );
            // 样张直接进入「未指派」桶聚焦，首屏即展示未指派标题、任务数与未指派任务卡。
            tab.owner_selected = Some(crate::work_plan::UNASSIGNED_OWNER_KEY.to_string());
        }
        "owner_same_name" => {
            tab.view = WeeklyView::Owner;
            tab.week_group_tab = 0;
            tab.owner_selected = None;
            tab.owner_page = 0;
            tab.weekly_filter = WeeklyFilter::default();
            tab.week_status_filter.clear();
            ensure_task_with_entry(
                doc,
                "debug-same-name-jwc",
                &first_gid,
                "9-1",
                "教务排课专项核查",
                vec!["张伟（教务处）".to_string()],
                WeekStatus::Normal,
            );
            ensure_task_with_entry(
                doc,
                "debug-same-name-hqc",
                &first_gid,
                "9-2",
                "后勤场地安全排查",
                vec!["张伟（后勤处）".to_string()],
                WeekStatus::Watch,
            );
        }
        "week_all_statuses" => {
            tab.view = WeeklyView::Week;
            tab.week_group_tab = 0;
            tab.weekly_filter = WeeklyFilter::default();
            tab.week_status_filter.clear();
            let statuses = [
                (
                    WeekStatus::Normal,
                    "正常推进样张任务",
                    "debug-status-normal",
                ),
                (WeekStatus::Watch, "需要关注样张任务", "debug-status-watch"),
                (WeekStatus::Lag, "节点滞后样张任务", "debug-status-lag"),
                (WeekStatus::None, "暂未评价样张任务", "debug-status-none"),
            ];
            for (i, (status, name, id)) in statuses.into_iter().enumerate() {
                ensure_task_with_entry(
                    doc,
                    id,
                    &first_gid,
                    &format!("9-{}", i + 1),
                    name,
                    vec!["周明".to_string()],
                    status,
                );
            }
        }
        "timeline_empty" => {
            tab.view = WeeklyView::Timeline;
            tab.weekly_filter = WeeklyFilter::default();
            tab.week_status_filter.clear();
            // 找一个确实没有任何非空填报的任务，没有则新建一个内存任务。
            let existing_empty = doc
                .tasks
                .iter()
                .find(|task| {
                    !task.archived
                        && !doc
                            .entries
                            .iter()
                            .any(|e| e.task_id == task.id && !e.is_empty())
                })
                .map(|task| (task.id.clone(), task.group_id.clone()));
            let (tid, gid) = if let Some(pair) = existing_empty {
                pair
            } else {
                let tid = "debug-timeline-empty-task".to_string();
                if !doc.tasks.iter().any(|t| t.id == tid) {
                    doc.tasks.push(WeekTask {
                        id: tid.clone(),
                        group_id: first_gid.clone(),
                        code: "9-8".into(),
                        name: "新立项待填报专项任务".into(),
                        source: "样张演示".into(),
                        owners: vec!["周明".into()],
                        archived: false,
                    });
                }
                (tid, first_gid.clone())
            };
            tab.timeline_task = Some(tid);
            // 保证 Timeline 组下拉不会把该任务筛掉
            tab.week_group_tab = weekly_group_tabs(doc)
                .iter()
                .position(|(id, _, _)| id == &gid)
                .unwrap_or(0);
        }
        "matrix_status_filter" => {
            tab.view = WeeklyView::Matrix;
            tab.week_group_tab = 0;
            tab.wrap_text = false;
            tab.weekly_filter = WeeklyFilter::default();
            for (i, (status, name, id)) in [
                (WeekStatus::Normal, "矩阵正常项", "debug-status-normal"),
                (WeekStatus::Lag, "矩阵滞后项", "debug-status-lag"),
                (WeekStatus::Watch, "矩阵关注项", "debug-status-watch"),
            ]
            .into_iter()
            .enumerate()
            {
                ensure_task_with_entry(
                    doc,
                    id,
                    &first_gid,
                    &format!("9-{}", i + 1),
                    name,
                    vec!["周明".to_string()],
                    status,
                );
            }
            tab.week_status_filter = WeekStatus::Lag.label().to_string();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::{WeekGroup, xlsx};
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::collections::BTreeSet;

    const WEEK_NOW: &str = "2026-11-02";

    fn make_task(
        id: &str,
        group_id: &str,
        code: &str,
        name: &str,
        source: &str,
        owners: &[&str],
        archived: bool,
    ) -> WeekTask {
        WeekTask {
            id: id.into(),
            group_id: group_id.into(),
            code: code.into(),
            name: name.into(),
            source: source.into(),
            owners: owners.iter().map(|s| (*s).into()).collect(),
            archived,
        }
    }

    fn rich_fixture() -> WeeklyDoc {
        let mut doc = WeeklyDoc::blank("筛选口径测试");
        doc.groups = vec![
            WeekGroup {
                id: "g_jx".into(),
                name: "教学".into(),
            },
            WeekGroup {
                id: "g_jxyx".into(),
                name: "教学运行".into(),
            },
            WeekGroup {
                id: "g_stu".into(),
                name: "学生发展".into(),
            },
        ];
        doc.tasks = vec![
            make_task(
                "t_a1",
                "g_jx",
                "1-1",
                "教学组甲任务",
                "ProjectX",
                &["周明"],
                false,
            ),
            make_task(
                "t_a2",
                "g_jx",
                "1-2",
                "教学组乙多人任务",
                "行政",
                &["张三、李四"],
                false,
            ),
            make_task(
                "t_long",
                "g_jxyx",
                "2-1",
                "教学运行组任务",
                "教学",
                &["王敏"],
                false,
            ),
            make_task("t_ungrp", "", "3-1", "未分组无人任务", "行政", &[], false),
            make_task(
                "t_ungrp2",
                "",
                "3-2",
                "未分组有人任务",
                "行政",
                &["林悦"],
                false,
            ),
            make_task(
                "t_arch",
                "g_jx",
                "1-9",
                "已归档任务",
                "教学",
                &["周明"],
                true,
            ),
        ];
        for (id, status, plan, exec) in [
            ("t_a1", WeekStatus::Normal, "编制秋季课表方案", ""),
            ("t_a2", WeekStatus::Lag, "", "本周执行滞后说明"),
            ("t_long", WeekStatus::Lag, "教学运行滞后计划", ""),
            ("t_ungrp", WeekStatus::Watch, "无人任务关注项", ""),
            ("t_ungrp2", WeekStatus::Lag, "未分组滞后项", ""),
        ] {
            doc.entries.push(WeekEntry {
                task_id: id.into(),
                week_start: WEEK_NOW.into(),
                plan: plan.into(),
                exec: exec.into(),
                status,
            });
        }
        doc.entries.push(WeekEntry {
            task_id: "t_a1".into(),
            week_start: "2026-11-09".into(),
            plan: "下月验收节点安排".into(),
            ..WeekEntry::default()
        });
        doc
    }

    fn ids_for_filter(doc: &WeeklyDoc, filter: &WeeklyFilter, week_now: &str) -> BTreeSet<String> {
        doc.tasks
            .iter()
            .filter(|task| filter.matches_in_week(doc, task, week_now))
            .map(|task| task.id.clone())
            .collect()
    }

    #[test]
    fn unified_filter_exact_group_ungrouped_and_four_view_consistency() {
        let doc = rich_fixture();
        let empty = WeeklyFilter::default();

        // 组别 tab 精确匹配 group_id：教学 vs 教学运行 不互串；未分组用 UNGROUPED_GROUP_KEY
        let g_jx = effective_weekly_filter(&doc, WeeklyView::Week, Some("g_jx"), &empty, "", None);
        assert_eq!(
            ids_for_filter(&doc, &g_jx, WEEK_NOW),
            BTreeSet::from(["t_a1".to_string(), "t_a2".to_string()])
        );
        let ungrouped = effective_weekly_filter(
            &doc,
            WeeklyView::Week,
            Some(UNGROUPED_GROUP_KEY),
            &empty,
            "",
            None,
        );
        assert_eq!(
            ids_for_filter(&doc, &ungrouped, WEEK_NOW),
            BTreeSet::from(["t_ungrp".to_string(), "t_ungrp2".to_string()])
        );
        let all_groups = effective_weekly_filter(&doc, WeeklyView::Week, None, &empty, "", None);
        let all_ids = ids_for_filter(&doc, &all_groups, WEEK_NOW);
        assert_eq!(all_ids.len(), 5);
        assert!(!all_ids.contains("t_arch"), "归档任务不出现在任何筛选视图");

        // 同一状态筛选（滞后）下 Week / Matrix / Timeline / Owner 四个视图任务 id 集完全相等
        let lag_filter = WeekStatus::Lag.label().to_string();
        let timeline_filter = WeeklyFilter {
            group: "教学".to_string(),
            ..WeeklyFilter::default()
        };
        let week_set = ids_for_filter(
            &doc,
            &effective_weekly_filter(
                &doc,
                WeeklyView::Week,
                Some("g_jx"),
                &empty,
                &lag_filter,
                None,
            ),
            WEEK_NOW,
        );
        let matrix_set = ids_for_filter(
            &doc,
            &effective_weekly_filter(
                &doc,
                WeeklyView::Matrix,
                Some("g_jx"),
                &empty,
                &lag_filter,
                None,
            ),
            WEEK_NOW,
        );
        let timeline_set = ids_for_filter(
            &doc,
            &effective_weekly_filter(
                &doc,
                WeeklyView::Timeline,
                None,
                &timeline_filter,
                &lag_filter,
                None,
            ),
            WEEK_NOW,
        );
        let owner_set = ids_for_filter(
            &doc,
            &effective_weekly_filter(
                &doc,
                WeeklyView::Owner,
                Some("g_jx"),
                &empty,
                &lag_filter,
                None,
            ),
            WEEK_NOW,
        );
        assert_eq!(week_set, BTreeSet::from(["t_a2".to_string()]));
        assert_eq!(week_set, matrix_set);
        assert_eq!(week_set, timeline_set);
        assert_eq!(week_set, owner_set);

        // weekly_task_visible 单任务谓词与集合一致
        for task in &doc.tasks {
            for view in [WeeklyView::Week, WeeklyView::Matrix, WeeklyView::Owner] {
                assert_eq!(
                    weekly_task_visible(
                        &doc,
                        task,
                        view,
                        Some("g_jx"),
                        &empty,
                        &lag_filter,
                        None,
                        WEEK_NOW,
                    ),
                    week_set.contains(&task.id)
                );
            }
            assert_eq!(
                weekly_task_visible(
                    &doc,
                    task,
                    WeeklyView::Timeline,
                    None,
                    &timeline_filter,
                    &lag_filter,
                    None,
                    WEEK_NOW,
                ),
                timeline_set.contains(&task.id)
            );
        }
    }

    #[test]
    fn owner_personal_export_and_fuzzy_owner_text_and_keyword_rules() {
        let doc = rich_fixture();
        // 负责人精确页签 + Owner 个人页集合 = 导出集合；owner_selected 不影响其它视图
        let zhangsan_key = crate::work_plan::owner_identity_key("张三");
        let personal_eff = effective_weekly_filter(
            &doc,
            WeeklyView::Owner,
            None,
            &WeeklyFilter::default(),
            "",
            Some(&zhangsan_key),
        );
        let export_ids = ids_for_filter(&doc, &personal_eff, WEEK_NOW);
        assert_eq!(export_ids, BTreeSet::from(["t_a2".to_string()]));

        let entries_map: HashMap<&str, &WeekEntry> = doc
            .entries
            .iter()
            .filter(|e| e.week_start == WEEK_NOW)
            .map(|e| (e.task_id.as_str(), e))
            .collect();
        let base_indices: Vec<usize> = (0..doc.tasks.len()).collect();
        let columns = owner::build_owner_columns(&doc, &base_indices, None, &entries_map);
        let z_col = columns
            .iter()
            .find(|c| c.info.key == zhangsan_key)
            .expect("张三列存在（顿号多人已拆）");
        assert!(!columns.iter().any(|c| c.info.short == "张三、李四"));
        let personal_ids: BTreeSet<String> = z_col
            .indices
            .iter()
            .map(|&i| doc.tasks[i].id.clone())
            .collect();
        assert_eq!(personal_ids, export_ids);

        // 未指派页签 effective filter 与未指派列一致
        let unassigned_eff = effective_weekly_filter(
            &doc,
            WeeklyView::Owner,
            None,
            &WeeklyFilter::default(),
            "",
            Some(UNASSIGNED_OWNER_KEY),
        );
        assert_eq!(
            ids_for_filter(&doc, &unassigned_eff, WEEK_NOW),
            BTreeSet::from(["t_ungrp".to_string()])
        );

        // filter.owner 模糊文本在 Owner 视图只保留不篡改；非 Owner 视图不写 owner_exact
        let mut raw_filter = WeeklyFilter {
            owner: "周".into(),
            ..WeeklyFilter::default()
        };
        let owner_eff = effective_weekly_filter(
            &doc,
            WeeklyView::Owner,
            Some("g_jx"),
            &raw_filter,
            "",
            Some("other-key"),
        );
        assert_eq!(owner_eff.owner, "周");
        assert_eq!(owner_eff.owner_exact, "other-key");
        assert_eq!(raw_filter.owner, "周");
        let week_eff = effective_weekly_filter(
            &doc,
            WeeklyView::Week,
            Some("g_jx"),
            &raw_filter,
            "",
            Some("other-key"),
        );
        assert!(week_eff.owner_exact.is_empty());
        assert_eq!(week_eff.owner, "周");

        // 关键词覆盖本周 plan、本周 exec、下周 plan、负责人与来源，大小写无关
        for (kw, expected) in [
            ("秋季课表", "t_a1"),
            ("执行滞后", "t_a2"),
            ("下月验收", "t_a1"),
            ("projectx", "t_a1"),
        ] {
            let kw_filter = WeeklyFilter {
                keyword: kw.to_string(),
                ..WeeklyFilter::default()
            };
            let ids = ids_for_filter(&doc, &kw_filter, WEEK_NOW);
            assert!(
                ids.contains(expected),
                "关键词 {kw} 应命中 {expected}，实际 {ids:?}"
            );
        }
        raw_filter.keyword = "秋季课表".into();
        let _ = raw_filter;
    }

    #[test]
    fn timeline_group_dropdown_exact_mapping_does_not_bleed_substrings() {
        let doc = rich_fixture();
        let filter = WeeklyFilter {
            group: "教学".to_string(),
            ..WeeklyFilter::default()
        };
        let eff = effective_weekly_filter(&doc, WeeklyView::Timeline, None, &filter, "", None);
        assert_eq!(eff.group_id, "g_jx");
        assert!(eff.group.is_empty());
        assert_eq!(
            ids_for_filter(&doc, &eff, WEEK_NOW),
            BTreeSet::from(["t_a1".to_string(), "t_a2".to_string()])
        );

        let filter2 = WeeklyFilter {
            group: "教学运行".to_string(),
            ..WeeklyFilter::default()
        };
        let eff2 = effective_weekly_filter(&doc, WeeklyView::Timeline, None, &filter2, "", None);
        assert_eq!(eff2.group_id, "g_jxyx");
        assert_eq!(
            ids_for_filter(&doc, &eff2, WEEK_NOW),
            BTreeSet::from(["t_long".to_string()])
        );

        // 子串「教」不等于任何组名 -> 不会串到「教学」或「教学运行」
        let partial = WeeklyFilter {
            group: "教".to_string(),
            ..WeeklyFilter::default()
        };
        let eff_partial =
            effective_weekly_filter(&doc, WeeklyView::Timeline, None, &partial, "", None);
        assert_eq!(ids_for_filter(&doc, &eff_partial, WEEK_NOW).len(), 0);
        assert!(timeline_exact_group_id(&doc, "教").is_none());
        assert_eq!(
            timeline_exact_group_id(&doc, "教学").as_deref(),
            Some("g_jx")
        );

        // 「全部组别」清空 group_id，回到全部组别候选
        let all = effective_weekly_filter(
            &doc,
            WeeklyView::Timeline,
            None,
            &WeeklyFilter::default(),
            "",
            None,
        );
        assert!(all.group_id.is_empty() && all.group.is_empty());
        assert_eq!(ids_for_filter(&doc, &all, WEEK_NOW).len(), 5);
    }

    #[test]
    fn matrix_window_bands_cross_year_and_adaptive_width_fit_seven_weeks() {
        let weeks = matrix_window_weeks("2025-12-29");
        assert_eq!(weeks.len(), 7);
        assert_eq!(weeks[0], "2025-12-08");
        assert_eq!(weeks[3], "2025-12-29");
        assert_eq!(weeks[6], "2026-01-19");
        for pair in weeks.windows(2) {
            let a = week::parse_date(&pair[0]).unwrap();
            let b = week::parse_date(&pair[1]).unwrap();
            assert_eq!(week::add_days(a, 7), b);
        }
        assert_eq!(matrix_window_weeks("not-a-date").len(), 7);

        // 2025-12-29 的周四为 2026-01-01（ISO 2026 第 1 周），必须归入 2026 年 1 月带而非 2025 年 12 月
        let bands = matrix_month_bands(&weeks);
        assert_eq!(bands[0].year, 2025);
        assert_eq!(bands[0].month, 12);
        assert_eq!((bands[0].start, bands[0].end), (0, 3));
        assert_eq!(bands[1].year, 2026);
        assert_eq!(bands[1].month, 1);
        assert_eq!(bands[1].start, 3);
        assert_eq!(month_band_label(&bands, 0, 200.0), "2025年12月");
        assert_eq!(month_band_label(&bands, 1, 200.0), "2026年1月");
        assert_eq!(month_band_label(&bands, 1, 60.0), "26年1月");

        // 同年后续月份带不重复年份
        let jan_feb = matrix_window_weeks("2026-01-26");
        let bands2 = matrix_month_bands(&jan_feb);
        assert!(bands2.len() >= 2);
        assert_eq!(month_band_label(&bands2, 1, 200.0), "2月");

        // 1280 与 840 内宽（以及扣边距后的 780 内宽）7 周铺满且不超宽产生横滚
        for avail_w in [1280.0, 840.0, 780.0, 1240.0] {
            let geom = matrix_geometry(avail_w);
            assert_eq!(weeks.len(), 7);
            assert!(geom.week_w >= 80.0);
            assert!(
                geom.total_w <= avail_w - 10.0 + 0.01,
                "avail_w={avail_w} 时 total_w={} 应放入扣除竖滚动条后的净宽",
                geom.total_w
            );
            assert!(
                (geom.left_w + 7.0 * geom.week_w - geom.total_w).abs() < 0.01,
                "7 周列宽之和精确等于右侧周区总宽"
            );
        }
    }

    #[test]
    fn apply_week_task_save_strict_by_id_owners_split_and_group_validation() {
        let mut doc = rich_fixture();
        // 打乱 tasks 顺序使旧下标失效：editing=Some(0) 也不能写错当前下标 0 的任务
        let original_target = doc.tasks.iter().find(|t| t.id == "t_a2").unwrap().clone();
        let bystander_id = "t_long".to_string();
        doc.tasks.reverse();
        // 将目标任务设为归档，验证编辑保存保留原 archived 标志
        if let Some(t) = doc.tasks.iter_mut().find(|t| t.id == "t_a2") {
            t.archived = true;
        }

        let mut draft = original_target.clone();
        draft.name = "  更新后的多人任务名称  ".into();
        draft.code = " 1-2 ".into();
        draft.owners = vec![
            "张三、李四".into(),
            "王五（教务、学工），赵六".into(),
            "张三".into(),
        ];
        apply_week_task_save(
            &mut doc,
            Some(0),
            &draft,
            "2026-11-04", // 周三 -> 规范到周一 2026-11-02
            "新本周计划",
            "新本周执行",
            "新下周计划",
            WeekStatus::Watch,
            Some("t_a2"),
        )
        .expect("有效编辑应成功");

        let updated = doc.tasks.iter().find(|t| t.id == "t_a2").unwrap();
        assert_eq!(updated.name, "更新后的多人任务名称");
        assert_eq!(updated.code, "1-2");
        assert!(updated.archived, "编辑不改任务归档标志");
        assert_eq!(
            updated.owners,
            vec!["张三", "李四", "王五（教务、学工）", "赵六"]
        );
        assert_eq!(
            doc.tasks
                .iter()
                .filter(|t| t.name == "更新后的多人任务名称")
                .count(),
            1
        );
        let bystander = doc.tasks.iter().find(|t| t.id == bystander_id).unwrap();
        assert_eq!(
            bystander.name, "教学运行组任务",
            "不能误写新下标 0 的另一任务"
        );
        let entry = doc.entry("t_a2", "2026-11-02").expect("本周 entry 已写入");
        assert_eq!(entry.plan, "新本周计划");
        assert_eq!(entry.status, WeekStatus::Watch);
        assert_eq!(
            doc.entry("t_a2", "2026-11-09").map(|e| e.plan.as_str()),
            Some("新下周计划")
        );
        assert_eq!(
            doc.tasks[0].name, "已归档任务",
            "editing=Some(0) 不得覆盖反转后下标 0 的旁观任务"
        );

        // 目标 id 已不存在 -> Err 且 doc 完全不变（不新增、不按下标误写）
        let snapshot = doc.clone();
        let mut ghost = draft.clone();
        ghost.id = "ghost-missing-id".into();
        ghost.name = "幽灵改名".into();
        let err = apply_week_task_save(
            &mut doc,
            Some(0),
            &ghost,
            WEEK_NOW,
            "p",
            "",
            "",
            WeekStatus::None,
            Some("ghost-missing-id"),
        )
        .unwrap_err();
        assert!(err.contains("已被删除"));
        assert_eq!(doc, snapshot, "失败时原 doc 不可有半截修改");

        // 新建：顿号/括号拆分、去重、新 uuid
        let mut new_draft = make_task(
            "t_a2",
            "",
            "8-1",
            "  新建未分组多人任务 ",
            "测试",
            &[],
            false,
        );
        new_draft.owners = vec!["张三、李四".into(), "张三,王五".into()];
        let before_len = doc.tasks.len();
        apply_week_task_save(
            &mut doc,
            None,
            &new_draft,
            WEEK_NOW,
            "计划A",
            "",
            "",
            WeekStatus::Normal,
            None,
        )
        .expect("group_id 空串合法表示未分组");
        assert_eq!(doc.tasks.len(), before_len + 1);
        let created = doc.tasks.last().unwrap();
        assert_ne!(created.id, "t_a2", "新建若撞 id 必须换新 UUID");
        assert_eq!(created.group_id, "");
        assert_eq!(created.name, "新建未分组多人任务");
        assert_eq!(created.owners, vec!["张三", "李四", "王五"]);

        // 悬空 group_id / 空名称 / 非法日期全部拒绝且不改 doc
        for bad in [
            {
                let mut t = new_draft.clone();
                t.group_id = "dangling-group".into();
                t
            },
            {
                let mut t = new_draft.clone();
                t.name = "   ".into();
                t
            },
        ] {
            let snap = doc.clone();
            assert!(
                apply_week_task_save(
                    &mut doc,
                    None,
                    &bad,
                    WEEK_NOW,
                    "",
                    "",
                    "",
                    WeekStatus::None,
                    None,
                )
                .is_err()
            );
            assert_eq!(doc, snap);
        }
        let snap = doc.clone();
        assert!(
            apply_week_task_save(
                &mut doc,
                None,
                &new_draft,
                "2026-02-30",
                "p",
                "",
                "",
                WeekStatus::None,
                None,
            )
            .is_err()
        );
        assert_eq!(doc, snap);
    }

    #[test]
    fn group_delete_counts_only_active_and_moves_archived_to_ungrouped() {
        let mut doc = WeeklyDoc::blank("删组规则");
        doc.groups = vec![
            WeekGroup {
                id: "g_only_arch".into(),
                name: "仅归档组".into(),
            },
            WeekGroup {
                id: "g_mixed".into(),
                name: "混合组".into(),
            },
            WeekGroup {
                id: "g_empty".into(),
                name: "纯空组".into(),
            },
        ];
        doc.tasks = vec![
            make_task("a1", "g_only_arch", "1", "归档1", "", &[], true),
            make_task("a2", "g_only_arch", "2", "归档2", "", &[], true),
            make_task("m1", "g_mixed", "3", "未归档任务", "", &[], false),
            make_task("m2", "g_mixed", "4", "归档任务", "", &[], true),
        ];
        let tabs = weekly_group_tabs(&doc);
        assert_eq!(
            tabs.iter()
                .find(|(id, _, _)| id == "g_only_arch")
                .map(|t| t.2),
            Some(0),
            "组别 tab 数字只计未归档任务，仅归档组显示 0"
        );

        // 仅含 archived=true 任务的组别：可删；归档任务保留且 group_id 变空
        assert!(apply_delete_target(
            &mut doc,
            &DeleteTarget::WeeklyGroup { index: 0 }
        ));
        assert!(!doc.groups.iter().any(|g| g.id == "g_only_arch"));
        for id in ["a1", "a2"] {
            let t = doc.tasks.iter().find(|t| t.id == id).expect("归档任务仍在");
            assert!(t.archived);
            assert_eq!(t.group_id, "");
        }

        // 有未归档任务的组别不能删
        assert!(!apply_delete_group_by_id(&mut doc, "g_mixed"));
        assert!(!apply_delete_group_by_id(&mut doc, "g_missing"));
        assert!(apply_delete_target(
            &mut doc,
            &DeleteTarget::WeeklyGroup { index: 1 }
        ));

        // 归档翻转纯函数
        assert!(set_week_task_archived(&mut doc, "m1", true));
        assert!(doc.tasks.iter().find(|t| t.id == "m1").unwrap().archived);
        let snap = doc.clone();
        assert!(!set_week_task_archived(&mut doc, "nope", true));
        assert_eq!(doc, snap);

        // 组保存纯函数：改名按稳定 id、重名拒绝、改名目标失效不 fallback 新增
        let mut gdoc = WeeklyDoc::blank("组保存");
        gdoc.groups = vec![
            WeekGroup {
                id: "g1".into(),
                name: "甲".into(),
            },
            WeekGroup {
                id: "g2".into(),
                name: "乙".into(),
            },
        ];
        assert!(apply_group_save(&mut gdoc, Some(1), "甲", Some("g2")).is_err());
        assert_eq!(gdoc.groups[1].name, "乙");
        assert!(apply_group_save(&mut gdoc, Some(99), "丙", Some("gone")).is_err());
        assert_eq!(gdoc.groups.len(), 2, "失效编辑绝不 fallback push 新组");
        apply_group_save(&mut gdoc, Some(0), "甲改", Some("g1")).unwrap();
        assert_eq!(gdoc.groups[0].name, "甲改");
    }

    #[test]
    fn duplicate_task_uses_new_identity_and_current_week_contents() {
        let doc = rich_fixture();
        let source = doc.tasks[0].clone();
        let entry = doc.entry(&source.id, WEEK_NOW).unwrap().clone();
        let Modal::WeekTask {
            editing,
            task,
            week,
            plan,
            next_plan,
            status,
            ..
        } = duplicate_task_modal(&doc, &source, WEEK_NOW, &entry, "下周计划")
        else {
            panic!("复制应落到新建任务弹窗");
        };
        assert!(editing.is_none());
        assert_ne!(task.id, source.id);
        let expected_code = next_code(&doc, &source.group_id);
        assert_eq!(task.code, expected_code, "副本编号沿用当前组防复用下一编号");
        assert!(
            !doc.tasks.iter().any(|t| t.code == task.code),
            "新编号不得与现有（含归档）任务撞号"
        );
        assert_eq!(task.name, "教学组甲任务（副本）");
        assert_eq!(week, WEEK_NOW);
        assert_eq!(plan, entry.plan);
        assert_eq!(next_plan, "下周计划");
        assert_eq!(status, WeekStatus::Normal);
    }

    #[test]
    fn group_selection_survives_week_view_switches() {
        let doc = rich_fixture();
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
        assert_eq!(filter.group, "教学运行");

        filter.group = "教学".into();
        sync_weekly_group_filter(
            WeeklyView::Timeline,
            WeeklyView::Week,
            &tabs,
            &mut group_tab,
            &mut filter,
        );
        assert_eq!(group_tab, 0);
        assert!(filter.group.is_empty());

        // Timeline 选「全部组别」后切回 tab 视图：保持上一个组别 tab 不变（设计稿切换保留规则）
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

    #[test]
    fn export_scope_summary_reflects_group_status_owner() {
        let doc = rich_fixture();
        let summary = export_scope_summary(
            &doc,
            WeeklyView::Owner,
            Some(UNGROUPED_GROUP_KEY),
            &WeeklyFilter::default(),
            WeekStatus::Lag.label(),
            Some(UNASSIGNED_OWNER_KEY),
            WEEK_NOW,
            3,
        );
        assert!(summary.contains("未分组"));
        assert!(summary.contains("节点滞后/未完成"));
        assert!(summary.contains("未指派"));
        assert!(summary.contains("共勾选 3 周"));
        let expected_week = format!(
            "第{}周",
            week::iso_week_number(week::parse_date(WEEK_NOW).unwrap())
        );
        assert!(summary.contains(&expected_week));
    }

    // ── egui_kittest 集成测试 ──────────────────────────────────────────────

    struct WeekBench {
        store: Store,
        state: State,
        ms_id: i64,
    }

    fn weekly_harness() -> egui_kittest::Harness<'static, WeekBench> {
        let mut store = Store::open(":memory:").expect("内存工作计划库");
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/周报表测试样例.xlsx"
        ))
        .expect("周报样表");
        let imported = xlsx::parse_import(&bytes).expect("解析样表").doc;
        let doc = match imported {
            crate::work_plan::ImportedDoc::Weekly(doc) => doc,
            _ => panic!("样表应是周报"),
        };
        let ms_id = store.import_weekly(*doc).expect("导入周报").manuscript_id;
        let mut harness = crate::test_support::harness_ui_state(
            |ui, bench: &mut WeekBench| {
                crate::work_plan_ui::show_plan_tab(
                    ui,
                    bench.ms_id,
                    Some(&mut bench.store),
                    &mut bench.state,
                );
            },
            WeekBench {
                store,
                state: State::default(),
                ms_id,
            },
        );
        harness.set_size(egui::vec2(1280.0, 900.0));
        harness.run();
        harness
    }

    fn with_tab<R>(
        h: &mut egui_kittest::Harness<'_, WeekBench>,
        f: impl FnOnce(&mut PlanTab) -> R,
    ) -> R {
        let ms_id = h.state().ms_id;
        let tab = h
            .state_mut()
            .state
            .tabs
            .get_mut(&ms_id)
            .expect("标签页已打开");
        f(tab)
    }

    fn find_text_center(shapes: &[egui::epaint::ClippedShape], needle: &str) -> Option<egui::Pos2> {
        fn find_in_shape(shape: &egui::epaint::Shape, needle: &str) -> Option<egui::Pos2> {
            match shape {
                egui::epaint::Shape::Text(text) if text.galley.text().contains(needle) => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                egui::epaint::Shape::Vec(items) => {
                    items.iter().find_map(|s| find_in_shape(s, needle))
                }
                _ => None,
            }
        }
        shapes
            .iter()
            .find_map(|clipped| find_in_shape(&clipped.shape, needle))
    }

    fn left_click(h: &mut egui_kittest::Harness<'_, WeekBench>, pos: egui::Pos2) {
        h.event(egui::Event::PointerMoved(pos));
        h.run();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run();
        }
        h.run();
    }

    fn right_click(h: &mut egui_kittest::Harness<'_, WeekBench>, pos: egui::Pos2) {
        h.event(egui::Event::PointerMoved(pos));
        h.run();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run();
        }
        h.run();
    }

    fn current_modal_task_name(h: &egui_kittest::Harness<'_, WeekBench>) -> Option<String> {
        let tab = h.state().state.tabs.get(&h.state().ms_id)?;
        match tab.modal.as_ref() {
            Some(Modal::WeekTask { task, .. }) => Some(task.name.clone()),
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_memory_task(
        doc: &mut WeeklyDoc,
        id: &str,
        group_id: &str,
        name: &str,
        owners: Vec<String>,
        status: WeekStatus,
        week: &str,
        front: bool,
    ) {
        let task = make_task(id, group_id, "T-9", name, "测试来源", &[], false);
        let mut task = task;
        task.owners = owners;
        if front {
            doc.tasks.insert(0, task);
        } else {
            doc.tasks.push(task);
        }
        doc.entries.push(WeekEntry {
            task_id: id.to_string(),
            week_start: week.to_string(),
            plan: format!("{name} 的计划"),
            exec: String::new(),
            status,
        });
    }

    #[test]
    fn owner_selection_isolated_from_filter_owner_and_unassigned_bucket_visible() {
        let mut h = weekly_harness();
        with_tab(&mut h, |tab| {
            tab.view = WeeklyView::Owner;
            tab.week = WEEK_NOW.into();
            tab.week_group_tab = 0;
            tab.owner_selected = None;
            tab.owner_page = 0;
            tab.week_status_filter.clear();
            tab.weekly_filter = WeeklyFilter::default();
            tab.weekly_filter.owner = "周".into();
            let gid = {
                let LoadedDoc::Weekly(doc) = &tab.doc else {
                    panic!("周报")
                };
                doc.groups[0].id.clone()
            };
            if let LoadedDoc::Weekly(doc) = &mut tab.doc {
                push_memory_task(
                    doc,
                    "iso-zhou-1",
                    &gid,
                    "周明负责隔离测试事项",
                    vec!["周明".to_string()],
                    WeekStatus::Normal,
                    WEEK_NOW,
                    true,
                );
                push_memory_task(
                    doc,
                    "iso-unassigned-1",
                    &gid,
                    "未分工临时协调XYZ",
                    Vec::new(),
                    WeekStatus::Normal,
                    WEEK_NOW,
                    false,
                );
            }
        });
        h.run();
        h.run();

        // filter.owner = "周" 在 Owner 视图两帧后仍原样保留
        assert_eq!(with_tab(&mut h, |t| t.weekly_filter.owner.clone()), "周");

        // 点周明个人页签 -> 再点「全部责任人」均不改 filter.owner
        let zhou_key = crate::work_plan::owner_identity_key("周明");
        h.get_by(move |node| {
            node.role() == egui::accesskit::Role::Button
                && node.label().is_some_and(|l| l.starts_with("周明 "))
        })
        .click();
        h.run();
        h.run();
        assert_eq!(
            with_tab(&mut h, |t| (
                t.owner_selected.clone(),
                t.weekly_filter.owner.clone()
            )),
            (Some(zhou_key.clone()), "周".to_string())
        );

        h.get_by(|node| {
            node.role() == egui::accesskit::Role::Button
                && node.label().is_some_and(|l| l.starts_with("全部责任人 "))
        })
        .click();
        h.run();
        h.run();
        assert_eq!(
            with_tab(&mut h, |t| (
                t.owner_selected.clone(),
                t.weekly_filter.owner.clone()
            )),
            (None, "周".to_string())
        );

        // 筛选只剩无负责人任务时出现「未指派」列与卡片，点击页签进入未指派个人视图
        with_tab(&mut h, |t| {
            t.weekly_filter.owner.clear();
            t.weekly_filter.keyword = "未分工临时协调XYZ".into();
        });
        h.run();
        h.run();
        let shapes = &h.output().shapes;
        assert!(
            find_text_center(shapes, "未指派").is_some(),
            "只剩未指派任务时应显示「未指派」列/页签而非空白画布"
        );
        assert!(find_text_center(shapes, "未分工临时协调XYZ").is_some());

        h.get_by(|node| {
            node.role() == egui::accesskit::Role::Button
                && node.label().is_some_and(|l| l.starts_with("未指派 "))
        })
        .click();
        h.run();
        h.run();
        assert_eq!(
            with_tab(&mut h, |t| t.owner_selected.clone()),
            Some(UNASSIGNED_OWNER_KEY.to_string())
        );
        assert!(
            find_text_center(h.output().shapes.as_slice(), "未分工临时协调XYZ").is_some(),
            "未指派个人视图里能看到该任务卡片"
        );
    }

    #[test]
    fn weekly_edit_draft_survives_delete_confirm_cancel_and_context_icons_present() {
        let mut h = weekly_harness();
        let row =
            find_text_center(h.output().shapes.as_slice(), "课表编排").expect("应能定位周表行文本");
        right_click(&mut h, row);
        assert!(
            h.query_by_label("复制为新任务（本周）…").is_some(),
            "右键菜单保留带图标的复制入口（accessible label 不变）"
        );
        assert!(
            h.query_by_label("删除任务…").is_some(),
            "右键菜单保留带图标的删除入口"
        );
        h.get_by_label("编辑本周").click();
        h.run();
        h.run();
        assert!(h.query_by_label("编辑任务与本周填报").is_some());

        // 在名称输入框中输入新草稿（不落库）
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "任务名称")
            .click();
        h.run();
        let draft_name = "草稿改名未保存XYZ";
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "任务名称")
            .set_text_value_accesskit(draft_name);
        h.run();
        h.run();
        assert_eq!(
            current_modal_task_name(&h).as_deref(),
            Some(draft_name),
            "输入框编辑应已进入 Modal 草稿"
        );

        // 点弹窗内删除 -> 确认框出现 -> 取消 -> 回到原编辑弹窗且草稿仍在
        h.get_by_label("删除这个任务（连同所有周的填报）").click();
        h.run();
        h.run();
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Button, "确认删除")
                .is_some()
        );
        h.get_by_label("取消").click();
        h.run();
        h.run();

        assert!(
            h.query_by_label("编辑任务与本周填报").is_some(),
            "取消删除后应恢复周任务编辑弹窗"
        );
        assert_eq!(
            current_modal_task_name(&h).as_deref(),
            Some(draft_name),
            "取消删除后原未保存名称草稿必须恢复"
        );
        assert_eq!(
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "任务名称")
                .accesskit_node()
                .value(),
            Some(draft_name.to_string()),
            "恢复后的输入框显示草稿文本"
        );
        // 数据库里原任务未被删除
        let ms_id = h.state().ms_id;
        if let crate::work_plan::PlanDoc::Weekly(doc) = h.state().store.open_plan(ms_id).unwrap() {
            assert!(doc.tasks.iter().any(|t| t.name.contains("课表编排")));
        } else {
            panic!("应为周报");
        }
    }

    #[test]
    fn archived_weekly_plan_owner_cards_and_context_menu_are_readonly() {
        let mut h = weekly_harness();
        let ms_id = h.state().ms_id;
        h.state_mut().store.archive(ms_id).unwrap();
        with_tab(&mut h, |tab| {
            tab.archived = true;
            tab.view = WeeklyView::Owner;
            tab.week = WEEK_NOW.into();
            tab.week_group_tab = 0;
            tab.owner_selected = None;
            tab.weekly_filter = WeeklyFilter::default();
            tab.week_status_filter.clear();
            // 保证 2026-11-02 有可点卡片：把一个带填报任务放到第一组首部
            let gid = match &tab.doc {
                LoadedDoc::Weekly(doc) => doc.groups[0].id.clone(),
                _ => panic!("周报"),
            };
            if let LoadedDoc::Weekly(doc) = &mut tab.doc {
                push_memory_task(
                    doc,
                    "arch-readonly-task",
                    &gid,
                    "归档只读专用任务Alpha",
                    vec!["周明".to_string()],
                    WeekStatus::Normal,
                    WEEK_NOW,
                    true,
                );
            }
        });
        h.run();
        h.run();

        let card_pos = find_text_center(h.output().shapes.as_slice(), "归档只读专用任务Alpha")
            .expect("归档 Owner 视图应可见专用任务卡片");
        left_click(&mut h, card_pos);
        h.run();
        h.run();

        assert!(
            h.query_by_label("周任务详情（只读）").is_some(),
            "归档计划点击卡片应打开只读详情弹窗而非编辑弹窗"
        );
        assert!(
            find_text_center(h.output().shapes.as_slice(), "归档只读专用任务Alpha").is_some(),
            "只读详情展示完整任务名"
        );
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Button, "保存")
                .is_none(),
            "只读详情无保存按钮"
        );
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Button, "取消")
                .is_none(),
            "只读详情无取消/删除确认按钮"
        );
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Button, "确认删除")
                .is_none()
        );
        assert!(
            h.query_all_by_role_and_label(egui::accesskit::Role::Button, "关闭")
                .count()
                >= 1
        );

        // 关闭只读详情（底部关闭按钮可能和右上 X 同名，取最后一个匹配）
        let close_node = h
            .query_all_by_role_and_label(egui::accesskit::Role::Button, "关闭")
            .next_back()
            .unwrap();
        close_node.click();
        h.run();
        h.run();
        assert!(h.query_by_label("周任务详情（只读）").is_none());

        // 右键菜单只有查看项，无编辑、复制、删除
        right_click(&mut h, card_pos);
        assert!(h.query_by_label("查看本周详情").is_some());
        assert!(h.query_by_label("编辑本周").is_none());
        assert!(h.query_by_label("复制为新任务（本周）…").is_none());
        assert!(h.query_by_label("删除任务…").is_none());

        // 点查看项仍打开只读详情
        h.get_by_label("查看本周详情").click();
        h.run();
        h.run();
        assert!(h.query_by_label("周任务详情（只读）").is_some());
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Button, "保存")
                .is_none()
        );
    }

    #[test]
    fn four_views_share_status_filter_and_owner_clear_keeps_personal_tab() {
        let mut h = weekly_harness();
        with_tab(&mut h, |tab| {
            tab.week = WEEK_NOW.into();
            tab.week_group_tab = 0;
            tab.owner_selected = None;
            tab.weekly_filter = WeeklyFilter::default();
            tab.week_status_filter.clear();
            let gid = match &tab.doc {
                LoadedDoc::Weekly(doc) => doc.groups[0].id.clone(),
                _ => panic!("周报"),
            };
            if let LoadedDoc::Weekly(doc) = &mut tab.doc {
                // 逆序插入到最前保持甲乙丙丁顺序，确保首屏直接可见
                for (i, (name, status, id)) in [
                    ("状态筛选丁Watch", WeekStatus::Watch, "sf-d"),
                    ("状态筛选丙Lag", WeekStatus::Lag, "sf-c"),
                    ("状态筛选乙Lag", WeekStatus::Lag, "sf-b"),
                    ("状态筛选甲Normal", WeekStatus::Normal, "sf-a"),
                ]
                .into_iter()
                .enumerate()
                {
                    push_memory_task(
                        doc,
                        id,
                        &gid,
                        name,
                        vec![format!("状态专员{}", i + 1)],
                        status,
                        WEEK_NOW,
                        true,
                    );
                }
            }
        });
        h.run();
        h.run();

        // 胶囊全部常驻：Normal / Watch / Lag / None 四个胶囊按钮都存在
        for label in [
            "状态筛选：正常推进/阶段完成",
            "状态筛选：推进有难度/需关注",
            "状态筛选：节点滞后/未完成",
            "状态筛选：未评",
        ] {
            assert!(
                h.query_by_role_and_label(egui::accesskit::Role::Button, label)
                    .is_some(),
                "缺少常驻状态胶囊 {label}"
            );
        }

        // 点击「滞后」胶囊设置状态筛选，再点一次取消
        h.get_by_role_and_label(egui::accesskit::Role::Button, "状态筛选：节点滞后/未完成")
            .click();
        h.run();
        assert_eq!(
            with_tab(&mut h, |t| t.week_status_filter.clone()),
            WeekStatus::Lag.label()
        );
        assert!(find_text_center(h.output().shapes.as_slice(), "状态筛选乙Lag").is_some());
        assert!(find_text_center(h.output().shapes.as_slice(), "状态筛选甲Normal").is_none());

        // Matrix 视图只出现同一筛选任务集里的任务
        with_tab(&mut h, |t| t.view = WeeklyView::Matrix);
        h.run();
        h.run();
        assert!(
            find_text_center(h.output().shapes.as_slice(), "状态筛选乙Lag").is_some()
                || find_text_center(h.output().shapes.as_slice(), "状态筛选丙Lag").is_some(),
            "矩阵应显示状态筛选命中的任务"
        );
        assert!(
            find_text_center(h.output().shapes.as_slice(), "状态筛选甲Normal").is_none(),
            "矩阵修复假筛选后不再出现非滞后任务"
        );

        // Timeline：存储的 timeline_task 是不匹配的甲时，本次局部回退显示乙/丙，不覆写存储选择；
        // 清筛选后自动恢复显示原选中的甲。
        with_tab(&mut h, |t| {
            t.view = WeeklyView::Timeline;
            t.timeline_task = Some("sf-a".to_string());
        });
        h.run();
        h.run();
        assert_eq!(
            with_tab(&mut h, |t| t.timeline_task.clone()),
            Some("sf-a".to_string()),
            "筛选时绝不能用第一项覆写存储的 timeline_task"
        );
        assert!(
            find_text_center(h.output().shapes.as_slice(), "状态筛选甲Normal").is_none(),
            "甲不在状态筛选候选里，本次显示应为候选中的其它任务"
        );
        assert!(
            find_text_center(h.output().shapes.as_slice(), "状态筛选乙Lag").is_some()
                || find_text_center(h.output().shapes.as_slice(), "状态筛选丙Lag").is_some()
        );
        with_tab(&mut h, |t| t.week_status_filter.clear());
        h.run();
        h.run();
        assert!(
            find_text_center(h.output().shapes.as_slice(), "状态筛选甲Normal").is_some(),
            "清筛选后原先选中的甲自动恢复显示"
        );

        // Owner 视图在滞后状态下也只剩乙、丙的任务集
        with_tab(&mut h, |t| {
            t.view = WeeklyView::Owner;
            t.owner_selected = None;
            t.week_status_filter = WeekStatus::Lag.label().to_string();
        });
        h.run();
        h.run();
        assert!(find_text_center(h.output().shapes.as_slice(), "状态筛选乙Lag").is_some());
        assert!(find_text_center(h.output().shapes.as_slice(), "状态筛选甲Normal").is_none());

        // Owner 个人页签下点筛选条「清空」：只清筛选文本/状态，保留 owner_selected 不退回全员
        with_tab(&mut h, |t| {
            t.owner_selected = Some(crate::work_plan::owner_identity_key("状态专员3"));
            t.weekly_filter.source = "测试来源".into();
            t.weekly_filter.owner = "隐藏但保留的负责人筛选".into();
            t.week_status_filter = WeekStatus::Lag.label().to_string();
        });
        h.run();
        h.run();
        assert!(
            h.query_by_label("按责任人查看任务分布").is_none(),
            "当前处于个人页签而非全员视图"
        );
        h.get_by_label("清空").click();
        h.run();
        h.run();
        assert_eq!(
            with_tab(&mut h, |t| (
                t.owner_selected.clone(),
                t.weekly_filter.source.clone(),
                t.weekly_filter.keyword.clone(),
                t.week_status_filter.clone(),
            )),
            (
                Some(crate::work_plan::owner_identity_key("状态专员3")),
                String::new(),
                String::new(),
                String::new(),
            ),
            "筛选条清空不得退出个人页签"
        );
        assert!(
            find_text_center(h.output().shapes.as_slice(), "状态筛选乙Lag").is_some(),
            "清空后仍停留在原个人页签并显示此人的任务"
        );
    }

    #[test]
    fn weekly_debug_scenes_render_expected_content_and_timeline_add_opens_entry_modal() {
        struct SceneState {
            store: Store,
            tab: PlanTab,
            state: State,
        }
        fn task_count(tab: &PlanTab) -> usize {
            match &tab.doc {
                LoadedDoc::Weekly(doc) => doc.tasks.len(),
                _ => 0,
            }
        }
        for scene in [
            "owner_unassigned",
            "owner_same_name",
            "week_all_statuses",
            "timeline_empty",
            "matrix_status_filter",
        ] {
            let mut store = Store::open(":memory:").expect("内存工作计划库");
            let bytes = std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/work-plan/周报表测试样例.xlsx"
            ))
            .expect("周报样表");
            let imported = xlsx::parse_import(&bytes).expect("解析样表").doc;
            let crate::work_plan::ImportedDoc::Weekly(doc) = imported else {
                panic!("样表应是周报");
            };
            let doc = *doc;
            let ms_id = store
                .import_weekly(doc.clone())
                .expect("导入周报")
                .manuscript_id;
            let mut tab_init = PlanTab::new(
                crate::work_plan::DocKind::Weekly,
                ms_id,
                LoadedDoc::Weekly(Box::new(doc)),
                false,
            );
            // 必须用 import_weekly 落库后的 id/revision 重载一次，否则点保存时 CAS 必冲突停在弹窗。
            tab_init.reload(&store).expect("从库重载已导入的周报");
            tab_init.week = WEEK_NOW.into();
            let state = State {
                debug_open: Some(scene),
                ..Default::default()
            };
            // 预应用场景（直接调用 show 内部首行的场景消费逻辑，验证幂等与渲染）
            let mut h = crate::test_support::harness_ui_state(
                |ui, s: &mut SceneState| {
                    super::show(ui, &mut s.store, &mut s.tab, &mut s.state);
                },
                SceneState {
                    store,
                    tab: tab_init,
                    state,
                },
            );
            h.set_size(egui::vec2(1280.0, 900.0));
            h.run();
            h.run();
            let shapes = h.output().shapes.as_slice();
            match scene {
                "owner_unassigned" => {
                    assert!(
                        h.query_by(|node| {
                            node.label().is_some_and(|l| l.starts_with("未指派 "))
                        })
                        .is_some(),
                        "owner_unassigned 应出现未指派页签"
                    );
                    let LoadedDoc::Weekly(doc) = &h.state().tab.doc else {
                        panic!("周报")
                    };
                    assert!(
                        doc.tasks
                            .iter()
                            .any(|t| { t.id == "debug-unassigned-task" && t.owners.is_empty() }),
                        "owner_unassigned 应在内存加无负责人任务"
                    );
                }
                "owner_same_name" => {
                    assert!(
                        find_text_center(shapes, "张伟·教务处").is_some()
                            && find_text_center(shapes, "张伟·后勤处").is_some(),
                        "owner_same_name 应出现同名不同角色的两列短注"
                    );
                }
                "week_all_statuses" => {
                    assert!(find_text_center(shapes, "正常推进样张任务").is_some());
                    assert!(find_text_center(shapes, "节点滞后样张任务").is_some());
                }
                "timeline_empty" => {
                    assert!(
                        h.query_by_role_and_label(egui::accesskit::Role::Button, "添加本周填报",)
                            .is_some(),
                        "timeline_empty 应出现「添加本周填报」按钮"
                    );
                    let before_len = task_count(&h.state().tab);
                    let target_id = h.state().tab.timeline_task.clone();
                    h.get_by_role_and_label(egui::accesskit::Role::Button, "添加本周填报")
                        .click();
                    h.run();
                    h.run();
                    assert!(h.query_by_label("编辑任务与本周填报").is_some());
                    assert_eq!(task_count(&h.state().tab), before_len);
                    // 保存该周填报：只写已有任务的 entry，不新建任务
                    h.get_by_role_and_label(egui::accesskit::Role::Button, "保存")
                        .click();
                    h.run();
                    h.run();
                    assert!(h.query_by_label("编辑任务与本周填报").is_none());
                    let saved_doc = match h
                        .state()
                        .store
                        .open_plan(h.state().tab.manuscript_id)
                        .unwrap()
                    {
                        crate::work_plan::PlanDoc::Weekly(d) => d,
                        _ => panic!("周报"),
                    };
                    assert_eq!(
                        saved_doc.tasks.len(),
                        before_len,
                        "Timeline 添加本周填报保存后不能新建重复任务"
                    );
                    assert!(
                        target_id
                            .as_deref()
                            .is_some_and(|id| saved_doc.tasks.iter().any(|t| t.id == id)),
                        "原任务仍保留"
                    );
                }
                "matrix_status_filter" => {
                    assert!(find_text_center(shapes, "矩阵滞后项").is_some());
                    assert!(find_text_center(shapes, "矩阵正常项").is_none());
                }
                _ => unreachable!(),
            }
        }
    }
}
