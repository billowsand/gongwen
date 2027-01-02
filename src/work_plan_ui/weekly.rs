//! 周工作计划标签页：按周表 / 周矩阵 / 按任务看周 / 责任人四视图 + 编辑 / 版本弹窗。
//!
//! 四视图与导出共用 [`effective_weekly_filter`] + `WeeklyFilter::matches_in_week` 作为唯一
//! 任务筛选谓词（按当前选中 `tab.week` 判定状态）；人员页签选择独立在 `owner_selected`，
//! 归档计划只读查看，所有写回按稳定 UUID 定位并先在副本上校验成功后再落盘。

use super::grid::{self, Col, HEADER_H};
use super::{
    Action, DeleteTarget, InlineEditState, LoadedDoc, Modal, ModalChoice, PlanTab, State, TOOL_H,
    WeeklyTextField, WeeklyView, band_child_ui, band_right_child_ui, compact_segmented,
    compact_selected_label, filter_tag, fixed_text_area, floating_modal, modal_body_height,
    modal_buttons, modal_close_only_buttons, modal_delete_buttons, seg_labels_width,
    selected_label, split_band_rects, status_badge, tool_divider, tool_field, tool_icon_button,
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

const WEEK_MIN_COLS: [f32; 7] = [46.0, 108.0, 178.0, 68.0, 158.0, 168.0, 60.0];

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
pub(crate) const ALL_GROUP_KEY: &str = "__all_groups__";
const MAX_WRAP_LINES: usize = 6;
const INLINE_TEXT_FIELDS: [WeeklyTextField; 3] = [
    WeeklyTextField::Plan,
    WeeklyTextField::Exec,
    WeeklyTextField::NextPlan,
];

// ── 统一筛选谓词与 CRUD 纯函数 ─────────────────────────────────────────────

/// 组别 tab 原始 id 转精确 `group_id` 筛选值：未分组 tab 的 `""` 映射为 `UNGROUPED_GROUP_KEY`。
fn group_tab_filter_key(tab_id: &str) -> &str {
    if tab_id.is_empty() {
        UNGROUPED_GROUP_KEY
    } else {
        tab_id
    }
}

fn group_tab_filter_key_opt(tab_id: &str) -> Option<String> {
    if tab_id == ALL_GROUP_KEY {
        None
    } else {
        Some(group_tab_filter_key(tab_id).to_string())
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
            None | Some(ALL_GROUP_KEY) => {
                out.group_id.clear();
                out.group.clear();
            }
            Some(gid) => {
                out.group_id = if gid.is_empty() {
                    UNGROUPED_GROUP_KEY.to_string()
                } else {
                    gid.to_string()
                };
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
        .and_then(|(id, _, _)| group_tab_filter_key_opt(id))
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

    if !next_plan.trim().is_empty() {
        let next_week = shift_week_start(&week_start, 7);
        if let Some(next) = work.entries.iter_mut().find(|e| {
            e.task_id == task_id && week::normalize_week_start(&e.week_start) == next_week
        }) {
            next.week_start = next_week;
            next.plan = next_plan.to_string();
        } else {
            work.entries.push(WeekEntry {
                task_id: task_id.clone(),
                week_start: next_week,
                plan: next_plan.to_string(),
                ..WeekEntry::default()
            });
        }
    }

    work.normalize_entries();
    *doc = work;
    Ok(())
}

fn valid_week_monday(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if week::parse_date(trimmed).is_none() {
        return Err(format!("周次「{raw}」不是有效日期，请使用 YYYY-MM-DD 格式"));
    }
    let monday = week::normalize_week_start(trimmed);
    if week::week_bounds(&monday).is_none() {
        return Err(format!("周次「{raw}」无法定位到有效周一日期"));
    }
    Ok(monday)
}

fn target_week_for_field(field: WeeklyTextField, base_monday: &str) -> String {
    match field {
        WeeklyTextField::Plan | WeeklyTextField::Exec => base_monday.to_string(),
        WeeklyTextField::NextPlan => shift_week_start(base_monday, 7),
    }
}

fn field_text_of_entry(entry: Option<&WeekEntry>, field: WeeklyTextField) -> String {
    match field {
        WeeklyTextField::Plan | WeeklyTextField::NextPlan => {
            entry.map(|e| e.plan.as_str()).unwrap_or("").to_string()
        }
        WeeklyTextField::Exec => entry.map(|e| e.exec.as_str()).unwrap_or("").to_string(),
    }
}

pub(crate) fn inline_field_text(
    doc: &WeeklyDoc,
    task_id: &str,
    field: WeeklyTextField,
    week_now: &str,
) -> String {
    let base = week::normalize_week_start(week_now);
    let target_week = target_week_for_field(field, &base);
    field_text_of_entry(doc.entry(task_id, &target_week), field)
}

fn upsert_entry_for_field<'a>(
    work: &'a mut WeeklyDoc,
    task_id: &str,
    week_start: &str,
) -> &'a mut WeekEntry {
    if let Some(index) = work.entries.iter().position(|e| {
        e.task_id == task_id && week::normalize_week_start(&e.week_start) == week_start
    }) {
        work.entries[index].week_start = week_start.to_string();
        return &mut work.entries[index];
    }
    work.entries.push(WeekEntry {
        task_id: task_id.to_string(),
        week_start: week_start.to_string(),
        ..WeekEntry::default()
    });
    work.entries.last_mut().expect("刚推入周条目")
}

pub(crate) fn apply_inline_weekly_edit(
    doc: &mut WeeklyDoc,
    task_id: &str,
    field: WeeklyTextField,
    base_week: &str,
    text: &str,
) -> Result<bool, String> {
    if !doc.tasks.iter().any(|task| task.id == task_id) {
        return Err("目标周任务不存在（可能已被删除），未保存本次修改".into());
    }
    let base = valid_week_monday(base_week)?;
    let target_week = target_week_for_field(field, &base);
    let value = text.trim().to_string();
    let current = field_text_of_entry(doc.entry(task_id, &target_week), field);
    if current == value {
        return Ok(false);
    }
    let mut work = doc.clone();
    let entry = upsert_entry_for_field(&mut work, task_id, &target_week);
    match field {
        WeeklyTextField::Plan | WeeklyTextField::NextPlan => entry.plan = value,
        WeeklyTextField::Exec => entry.exec = value,
    }
    work.normalize_entries();
    *doc = work;
    Ok(true)
}

pub(crate) fn apply_inline_week_status(
    doc: &mut WeeklyDoc,
    task_id: &str,
    week_start: &str,
    status: WeekStatus,
) -> Result<bool, String> {
    if !doc.tasks.iter().any(|task| task.id == task_id) {
        return Err("目标周任务不存在（可能已被删除），未修改状态".into());
    }
    let target_week = valid_week_monday(week_start)?;
    let current = doc
        .entry(task_id, &target_week)
        .map(|e| e.status)
        .unwrap_or(WeekStatus::None);
    if current == status {
        return Ok(false);
    }
    let mut work = doc.clone();
    upsert_entry_for_field(&mut work, task_id, &target_week).status = status;
    work.normalize_entries();
    *doc = work;
    Ok(true)
}

pub(crate) fn apply_clear_weekly_entry(
    doc: &mut WeeklyDoc,
    task_id: &str,
    week_start: &str,
) -> Result<bool, String> {
    if !doc.tasks.iter().any(|task| task.id == task_id) {
        return Err("目标周任务不存在（可能已被删除），未清空填报".into());
    }
    let target_week = valid_week_monday(week_start)?;
    let Some(entry) = doc.entry(task_id, &target_week) else {
        return Ok(false);
    };
    if entry.is_empty() {
        return Ok(false);
    }
    let mut work = doc.clone();
    if let Some(entry) = work
        .entries
        .iter_mut()
        .find(|e| e.task_id == task_id && week::normalize_week_start(&e.week_start) == target_week)
    {
        entry.plan.clear();
        entry.exec.clear();
        entry.status = WeekStatus::None;
    }
    work.normalize_entries();
    *doc = work;
    Ok(true)
}

pub(crate) fn apply_group_move(
    doc: &mut WeeklyDoc,
    group_id: &str,
    delta: isize,
) -> Result<bool, String> {
    let mut work = doc.clone();
    let Some(pos) = work.groups.iter().position(|group| group.id == group_id) else {
        return Err("该组别已不存在，请关闭后重试".into());
    };
    if work.groups.is_empty() {
        return Ok(false);
    }
    let last = work.groups.len() - 1;
    let next_pos = (pos as isize + delta).clamp(0, last as isize) as usize;
    if next_pos == pos {
        return Ok(false);
    }
    let group = work.groups.remove(pos);
    work.groups.insert(next_pos, group);
    *doc = work;
    Ok(true)
}

fn week_short_md(week_start: &str) -> String {
    week::parse_date(week_start)
        .map(|d| d.format("%m-%d").to_string())
        .unwrap_or_else(|| week_start.to_string())
}

pub(crate) fn weekly_week_label(week_start: &str) -> String {
    let Some((monday, sunday)) = week::week_bounds(week_start) else {
        return week_start.to_string();
    };
    format!(
        "第{}周（{}~{}）",
        week::iso_week_number(monday),
        monday.format("%m-%d"),
        sunday.format("%m-%d")
    )
}

fn weekly_week_full_label(week_start: &str) -> String {
    let Some((monday, sunday)) = week::week_bounds(week_start) else {
        return week_start.to_string();
    };
    format!(
        "{}年第{}周，{}月{}日至{}月{}日",
        week::iso_week_year(monday),
        week::iso_week_number(monday),
        monday.month(),
        monday.day(),
        sunday.month(),
        sunday.day()
    )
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
    let stage_w: f32 = if wide { 42.0 } else { 40.0 };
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

pub(super) fn fit_whole_rows_height(rows: &[f32], header_h: f32, max_h: f32) -> f32 {
    let budget = (max_h - header_h).max(0.0);
    let mut used = 0.0;
    for &h in rows {
        if used + h > budget && used > 0.0 {
            break;
        }
        used += h;
    }
    if used > budget {
        max_h.max(1.0)
    } else {
        (header_h + used).min(max_h)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InlineNav {
    Down,
    Right,
    Left,
}

pub(crate) enum WeeklyEditRequest {
    InlineCommit {
        edit: InlineEditState,
        next_target: Option<(String, WeeklyTextField)>,
    },
    SetStatus {
        task_id: String,
        week_start: String,
        status: WeekStatus,
    },
    ClearWeek {
        task_id: String,
        week_start: String,
    },
}

fn inline_field_index(field: WeeklyTextField) -> usize {
    INLINE_TEXT_FIELDS
        .iter()
        .position(|item| *item == field)
        .unwrap_or(0)
}

pub(crate) fn inline_next_target(
    visible_task_ids: &[String],
    task_id: &str,
    field: WeeklyTextField,
    nav: InlineNav,
) -> Option<(String, WeeklyTextField)> {
    let pos = visible_task_ids.iter().position(|id| id == task_id)?;
    let field_idx = inline_field_index(field);
    match nav {
        InlineNav::Down => visible_task_ids
            .get(pos + 1)
            .map(|next_id| (next_id.clone(), field)),
        InlineNav::Right => {
            if let Some(next_field) = INLINE_TEXT_FIELDS.get(field_idx + 1) {
                Some((task_id.to_string(), *next_field))
            } else {
                visible_task_ids
                    .get(pos + 1)
                    .map(|next_id| (next_id.clone(), INLINE_TEXT_FIELDS[0]))
            }
        }
        InlineNav::Left => {
            if field_idx > 0 {
                Some((task_id.to_string(), INLINE_TEXT_FIELDS[field_idx - 1]))
            } else if pos > 0 {
                Some((
                    visible_task_ids[pos - 1].clone(),
                    INLINE_TEXT_FIELDS[INLINE_TEXT_FIELDS.len() - 1],
                ))
            } else {
                None
            }
        }
    }
}

fn inline_editor_id(task_id: &str, field: WeeklyTextField) -> egui::Id {
    egui::Id::unique(("weekly_inline_edit_box", task_id, inline_field_index(field)))
}

fn inline_focus_flag_id(task_id: &str, field: WeeklyTextField) -> egui::Id {
    egui::Id::unique((
        "weekly_inline_edit_focus",
        task_id,
        inline_field_index(field),
    ))
}

pub(super) fn request_inline_focus(ctx: &egui::Context, task_id: &str, field: WeeklyTextField) {
    ctx.data_mut(|data| data.insert_temp(inline_focus_flag_id(task_id, field), true));
}

fn take_inline_focus_request(ctx: &egui::Context, task_id: &str, field: WeeklyTextField) -> bool {
    ctx.data_mut(|data| {
        let id = inline_focus_flag_id(task_id, field);
        let requested = data.get_temp::<bool>(id).unwrap_or(false);
        data.insert_temp(id, false);
        requested
    })
}

pub(super) fn make_inline_edit(
    doc: &WeeklyDoc,
    task_id: &str,
    field: WeeklyTextField,
    week_now: &str,
) -> InlineEditState {
    let base_week = week::normalize_week_start(week_now);
    InlineEditState {
        task_id: task_id.to_string(),
        field,
        draft: inline_field_text(doc, task_id, field, &base_week),
        week_start: base_week,
    }
}

pub(crate) fn apply_and_save_weekly<F>(
    store: &mut Store,
    tab: &mut PlanTab,
    comment: &str,
    op: F,
) -> Result<bool, String>
where
    F: FnOnce(&mut WeeklyDoc) -> Result<bool, String>,
{
    let mut work = match &tab.doc {
        LoadedDoc::Weekly(doc) => (**doc).clone(),
        LoadedDoc::Roadmap(_) => return Err("文档类型不符".into()),
    };
    if !op(&mut work)? {
        return Ok(false);
    }
    tab.push_undo();
    match store.save_weekly_with_comment(&mut work, comment) {
        Ok(_) => {
            if tab.reload(store).is_err() {
                tab.doc = LoadedDoc::Weekly(Box::new(work));
            }
            tab.modal_error = None;
            Ok(true)
        }
        Err(error) => {
            let _ = tab.pop_undo();
            Err(format!("保存失败：{error:#}"))
        }
    }
}

fn apply_weekly_edit_requests(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    requests: Vec<WeeklyEditRequest>,
) {
    for request in requests {
        match request {
            WeeklyEditRequest::InlineCommit { edit, next_target } => {
                let comment = match edit.field {
                    WeeklyTextField::Plan => "修改本周计划",
                    WeeklyTextField::Exec => "填写本周情况",
                    WeeklyTextField::NextPlan => "更新下周计划",
                };
                let result = apply_and_save_weekly(store, tab, comment, |doc| {
                    apply_inline_weekly_edit(
                        doc,
                        &edit.task_id,
                        edit.field,
                        &edit.week_start,
                        &edit.draft,
                    )
                });
                match result {
                    Ok(_) => {
                        tab.inline_edit = None;
                        if let Some((next_task, next_field)) = next_target
                            && let LoadedDoc::Weekly(doc) = &tab.doc
                        {
                            let next_edit =
                                make_inline_edit(doc, &next_task, next_field, &edit.week_start);
                            request_inline_focus(ctx, &next_task, next_field);
                            tab.inline_edit = Some(next_edit);
                        }
                    }
                    Err(message) => {
                        request_inline_focus(ctx, &edit.task_id, edit.field);
                        tab.inline_edit = Some(edit);
                        state.fail(message);
                    }
                }
            }
            WeeklyEditRequest::SetStatus {
                task_id,
                week_start,
                status,
            } => {
                let comment = format!("状态改为 {}", status.short_label());
                match apply_and_save_weekly(store, tab, &comment, |doc| {
                    apply_inline_week_status(doc, &task_id, &week_start, status)
                }) {
                    Ok(true) => state.ok(format!("状态已改为 {}", status.short_label())),
                    Ok(false) => {}
                    Err(message) => state.fail(message),
                }
            }
            WeeklyEditRequest::ClearWeek {
                task_id,
                week_start,
            } => {
                match apply_and_save_weekly(store, tab, "清空周填报", |doc| {
                    apply_clear_weekly_entry(doc, &task_id, &week_start)
                }) {
                    Ok(true) => state.ok("已清空该周填报（可按 Ctrl+Z 撤销）"),
                    Ok(false) => {}
                    Err(message) => state.fail(message),
                }
            }
        }
    }
}

fn export_group_override_id(manuscript_id: i64) -> egui::Id {
    egui::Id::unique(("week_export_group_override", manuscript_id))
}

pub(crate) fn weekly_export_match_count(
    doc: &WeeklyDoc,
    filter: &WeeklyFilter,
    week_now: &str,
) -> usize {
    let week_start = week::normalize_week_start(week_now);
    doc.tasks
        .iter()
        .filter(|task| filter.matches_in_week(doc, task, &week_start))
        .count()
}

fn weekly_view_label(view: WeeklyView) -> &'static str {
    match view {
        WeeklyView::Week => "按周表",
        WeeklyView::Matrix => "周矩阵",
        WeeklyView::Timeline => "按任务看周",
        WeeklyView::Owner => "责任人",
    }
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
    let mut edit_requests: Vec<WeeklyEditRequest> = Vec::new();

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
                .map(|(id, _, _)| id.as_str())
                .filter(|id| *id != ALL_GROUP_KEY)
                .map(str::to_string)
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
        let manuscript_id = tab.manuscript_id;
        let (effective_filter, selected_group_key, filter_active) = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                weekly_top_bar(
                    ui,
                    doc,
                    tab.archived,
                    &tab.week,
                    manuscript_id,
                    &mut view,
                    &mut wrap_text,
                    new_task_group.as_deref(),
                    new_task_owner.as_deref(),
                    &mut pending_modal,
                    &mut export_matrix,
                    &mut export_single,
                    state,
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
                    &mut state.filter_focus_requested,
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
                        .and_then(|item| group_tab_filter_key_opt(&item.0))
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
                &mut edit_requests,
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
                    &mut tab.inline_edit,
                    &mut tab.selected_task,
                    &mut edit_requests,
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
                    &mut edit_requests,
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
                        &mut edit_requests,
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

    if !edit_requests.is_empty() {
        apply_weekly_edit_requests(ui.ctx(), store, tab, state, edit_requests);
    }
    if clear_filters {
        reset_weekly_filter_fields(&mut tab.weekly_filter, &mut tab.week_status_filter);
    }
    if let Some(task_id) = archive_task {
        toggle_task_archive_now(store, tab, state, &task_id);
    }

    if export_matrix && let LoadedDoc::Weekly(doc) = &tab.doc {
        let window_weeks = matrix_window_weeks(&tab.week);
        let mut candidates = doc.used_weeks();
        for week_start in &window_weeks {
            if !candidates.contains(week_start) {
                candidates.push(week_start.clone());
            }
        }
        if !candidates.contains(&tab.week) {
            candidates.push(tab.week.clone());
        }
        candidates.sort();
        candidates.dedup();
        tab.export_candidates = candidates;
        tab.export_selected = window_weeks.into_iter().collect();
        let initial_group = current_group_filter_id(doc, tab.view, tab.week_group_tab);
        ui.ctx().data_mut(|data| {
            data.insert_temp(export_group_override_id(tab.manuscript_id), initial_group);
        });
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
        if weekly_export_match_count(doc, &filter, &tab.week) == 0 {
            state.fail("当前筛选条件下没有可导出的任务，请先清除筛选。");
        } else {
            state.action = Some(Action::ExportSingleWeek {
                doc: doc.clone(),
                week: tab.week.clone(),
                filter,
            });
        }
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
    let comment = if next_archived {
        "归档周任务"
    } else {
        "恢复周任务"
    };
    match apply_and_save_weekly(store, tab, comment, |doc| {
        Ok(set_week_task_archived(doc, task_id, next_archived))
    }) {
        Ok(true) => {
            state.ok(if next_archived {
                "已归档周任务"
            } else {
                "已恢复周任务"
            });
        }
        Ok(false) => state.fail("归档任务失败：未找到目标任务"),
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
    manuscript_id: i64,
    view: &mut WeeklyView,
    wrap: &mut bool,
    default_group: Option<&str>,
    default_owner: Option<&str>,
    pending_modal: &mut Option<Modal>,
    export_matrix: &mut bool,
    export_single: &mut bool,
    state: &mut State,
) {
    let title = if doc.title.trim().is_empty() {
        "未命名周工作台账"
    } else {
        doc.title.trim()
    };
    let view_labels = ["按周表", "周矩阵", "按任务看周", "责任人"];
    let view_w = seg_labels_width(ui, &view_labels);
    let wrap_menu_w = 72.0;
    let right_w_for = |quick_group: bool| -> f32 {
        if archived {
            return 140.0;
        }
        if quick_group { 316.0 } else { 232.0 }
    };

    let mut emit_actions_rtl = |ui: &mut egui::Ui, quick_group: bool| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if !archived
            && theme::primary_icon_button(ui, theme::Icon::Plus, "任务")
                .on_hover_text("新建周工作任务")
                .clicked()
        {
            let group_id = default_group
                .map(str::to_string)
                .filter(|id| id != ALL_GROUP_KEY)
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

        let more_btn = ui
            .add(
                egui::Button::image(theme::Icon::Ellipsis.image_sized(16.0))
                    .min_size(egui::vec2(30.0, 26.0))
                    .corner_radius(theme::chrome_radius(6)),
            )
            .on_hover_text("更多操作（Excel 导入更新、组别管理、元数据、版本历史）");
        more_btn.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "更多操作")
        });
        egui::Popup::menu(&more_btn).show(|ui| {
            ui.set_min_width(224.0);
            if !archived {
                if ui
                    .add(theme::menu_item(
                        theme::Icon::Import,
                        "从 Excel 导入更新到当前计划…",
                    ))
                    .on_hover_text("选择 Excel 周报文件，更新到当前打开的这份计划")
                    .clicked()
                {
                    state.request_import_into(manuscript_id);
                    ui.close();
                }
                if ui
                    .add(theme::menu_item(theme::Icon::Folder, "组别管理…"))
                    .on_hover_text("连续新增、行内改名、调整顺序与恢复归档任务")
                    .clicked()
                {
                    *pending_modal = Some(Modal::WeeklyGroup {
                        editing: None,
                        name: String::new(),
                    });
                    ui.close();
                }
                if ui
                    .add(theme::menu_item(
                        theme::Icon::ArchiveRestore,
                        "已归档任务（查看与恢复）…",
                    ))
                    .clicked()
                {
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(
                            egui::Id::unique(("week_group_scroll_archived", manuscript_id)),
                            true,
                        );
                    });
                    *pending_modal = Some(Modal::WeeklyGroup {
                        editing: None,
                        name: String::new(),
                    });
                    ui.close();
                }
                if ui
                    .add(theme::menu_item(theme::Icon::Edit, "元数据…"))
                    .on_hover_text("编辑标题、备注与版本说明")
                    .clicked()
                {
                    *pending_modal = Some(Modal::Metadata {
                        title: doc.title.clone(),
                        note: doc.note.clone(),
                        comment: String::new(),
                    });
                    ui.close();
                }
            }
            if ui
                .add(theme::menu_item(theme::Icon::History, "版本历史…"))
                .on_hover_text("历史版本与回退")
                .clicked()
            {
                *pending_modal = Some(Modal::Versions {
                    list: Vec::new(),
                    confirm: None,
                });
                ui.close();
            }
        });

        if !archived
            && quick_group
            && ui
                .add(
                    theme::secondary_icon_button(theme::Icon::Folder, "组别")
                        .min_size(egui::vec2(64.0, 26.0)),
                )
                .on_hover_text("管理组别（新增、改名、排序与恢复归档任务）")
                .clicked()
        {
            *pending_modal = Some(Modal::WeeklyGroup {
                editing: None,
                name: String::new(),
            });
        }

        let export_btn = ui
            .add(
                theme::dropdown_icon_text_button(theme::Icon::FileDown, "导出")
                    .min_size(egui::vec2(82.0, 26.0)),
            )
            .on_hover_text("导出周工作报表 Excel（周矩阵勾选周 / 当前周单周表）");
        export_btn
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "导出"));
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
                .on_hover_text(weekly_week_full_label(week_now))
                .clicked()
            {
                *export_single = true;
                ui.close();
            }
        });
    };

    let emit_title = |ui: &mut egui::Ui, max_w: f32| {
        let archived_room = if archived { 80.0 } else { 0.0 };
        let box_w = max_w.max(40.0 + archived_room);
        let title_w = (box_w - archived_room).max(40.0);
        ui.allocate_ui_with_layout(
            egui::vec2(box_w, TOOL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().interact_size.y = TOOL_H;
                ui.allocate_ui_with_layout(
                    egui::vec2(title_w, TOOL_H),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(title)
                                    .font(grid::font_title(18.0))
                                    .color(theme::text()),
                            )
                            .truncate(),
                        )
                        .on_hover_text(title);
                    },
                );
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
            },
        );
    };

    let emit_wrap_menu = |ui: &mut egui::Ui, wrap: &mut bool| {
        let label = if *wrap { "换行" } else { "单行" };
        let btn = ui
            .add(theme::dropdown_button(label, wrap_menu_w - 4.0).min_size(egui::vec2(68.0, 26.0)));
        btn.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "显示方式")
        });
        let btn = btn.on_hover_text(if *wrap {
            "当前：自动换行（每格最多显示 6 行，超出悬停看全文）"
        } else {
            "当前：单行显示（超出省略，悬停看全文）"
        });
        egui::Popup::menu(&btn).show(|ui| {
            ui.set_min_width(210.0);
            if ui
                .add(theme::menu_item(
                    if !*wrap {
                        theme::Icon::Check
                    } else {
                        theme::Icon::AlignLeft
                    },
                    "单行显示（超出省略）",
                ))
                .clicked()
            {
                *wrap = false;
                ui.close();
            }
            if ui
                .add(theme::menu_item(
                    if *wrap {
                        theme::Icon::Check
                    } else {
                        theme::Icon::Rows
                    },
                    "自动换行（最多 6 行）",
                ))
                .clicked()
            {
                *wrap = true;
                ui.close();
            }
        });
    };

    let emit_segmented_views = |ui: &mut egui::Ui, view: &mut WeeklyView| {
        compact_segmented(ui, |ui| {
            for (value, label) in [
                (WeeklyView::Week, view_labels[0]),
                (WeeklyView::Matrix, view_labels[1]),
                (WeeklyView::Timeline, view_labels[2]),
                (WeeklyView::Owner, view_labels[3]),
            ] {
                if compact_selected_label(ui, *view == value, label).clicked() {
                    *view = value;
                }
            }
        });
    };

    let emit_views = |ui: &mut egui::Ui, view: &mut WeeklyView, wrap: &mut bool| {
        emit_segmented_views(ui, view);
        ui.add_space(4.0);
        emit_wrap_menu(ui, wrap);
    };

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let avail_w = ui.available_width();
        if avail_w >= 1040.0 {
            let quick_group = avail_w >= 1240.0;
            let right_w = right_w_for(quick_group);
            if let Some((band, l_rect, r_rect)) = split_band_rects(ui, 200.0, right_w, TOOL_H) {
                {
                    let mut l_ui = band_child_ui(ui, l_rect);
                    l_ui.spacing_mut().item_spacing.x = 4.0;
                    let title_room = (l_rect.width() - view_w - wrap_menu_w - 40.0).max(80.0);
                    emit_title(&mut l_ui, title_room);
                    tool_divider(&mut l_ui);
                    emit_views(&mut l_ui, view, wrap);
                }
                {
                    let mut r_ui = band_right_child_ui(ui, r_rect);
                    emit_actions_rtl(&mut r_ui, quick_group);
                }
                ui.advance_cursor_after_rect(band);
            }
        } else {
            let right_w = right_w_for(false);
            if !toolbar_split(
                ui,
                80.0,
                right_w,
                TOOL_H,
                |ui| {
                    let w = ui.available_width();
                    emit_title(ui, w);
                },
                |ui| emit_actions_rtl(ui, false),
            ) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = TOOL_H;
                    emit_title(ui, ui.available_width());
                });
            }
            let (band, _) =
                ui.allocate_exact_size(egui::vec2(avail_w.max(80.0), TOOL_H), egui::Sense::hover());
            let mut b_ui = band_child_ui(ui, band);
            if avail_w >= view_w + wrap_menu_w + 24.0 {
                emit_views(&mut b_ui, view, wrap);
            } else {
                let combo_w = (avail_w - wrap_menu_w - 24.0).clamp(104.0, 190.0);
                let view_btn = b_ui.add(theme::dropdown_button(
                    format!("视图：{}", weekly_view_label(*view)),
                    combo_w,
                ));
                egui::Popup::menu(&view_btn).show(|ui| {
                    for value in [
                        WeeklyView::Week,
                        WeeklyView::Matrix,
                        WeeklyView::Timeline,
                        WeeklyView::Owner,
                    ] {
                        if ui
                            .add(theme::menu_selectable_item(
                                *view == value,
                                weekly_view_label(value),
                            ))
                            .clicked()
                        {
                            *view = value;
                            ui.close();
                        }
                    }
                });
                b_ui.add_space(4.0);
                emit_wrap_menu(&mut b_ui, wrap);
            }
        }
    });
}

fn new_task_modal(doc: &WeeklyDoc, group_id: &str, week_now: &str) -> Modal {
    let safe_group_id = if group_id == ALL_GROUP_KEY {
        doc.groups.first().map(|g| g.id.as_str()).unwrap_or("")
    } else {
        group_id
    };
    Modal::WeekTask {
        editing: None,
        task: WeekTask {
            id: uuid::Uuid::new_v4().to_string(),
            group_id: safe_group_id.to_string(),
            code: next_code(doc, safe_group_id),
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
    filter_focus_requested: &mut bool,
) {
    let today = crate::time_util::Local::now().date_naive();
    let this_week = week::format_date(week::monday_of(today));
    let show_group = view == WeeklyView::Timeline;
    let full_avail_w = ui.available_width();
    let roomy = full_avail_w >= 1080.0;
    let combo_w = if roomy { 200.0 } else { 188.0 };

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
    let mut filter_grp_w = tw12("筛选") + src_w + own_w + kw_w + 6.0 * 5.0 + 24.0;
    if show_group {
        filter_grp_w += 104.0 + 5.0;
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
                let full_label = weekly_week_full_label(week_now);
                let short_label = weekly_week_label(week_now);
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
                            if selected_label(ui, *week_now == *item, &weekly_week_label(item))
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
                tool_field(
                    ui,
                    &mut filter.owner,
                    "责任人",
                    own_w,
                    Some("按责任人关键字模糊筛选（精确到人请用责任人视图页签）"),
                );
                let kw_resp = tool_field(
                    ui,
                    &mut filter.keyword,
                    "关键词",
                    kw_w,
                    Some("搜索任务名称、来源与本周/下周填报内容（Ctrl+F 聚焦）"),
                );
                if *filter_focus_requested {
                    kw_resp.request_focus();
                    *filter_focus_requested = false;
                }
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

fn weekly_group_tabs(doc: &WeeklyDoc) -> Vec<(String, String, usize)> {
    let total_active = doc.tasks.iter().filter(|task| !task.archived).count();
    let mut tabs: Vec<(String, String, usize)> =
        vec![(ALL_GROUP_KEY.to_string(), "全部".to_string(), total_active)];
    for group in &doc.groups {
        let count = doc
            .tasks
            .iter()
            .filter(|task| !task.archived && task_group_id(doc, task) == group.id)
            .count();
        tabs.push((group.id.clone(), group.name.trim().to_string(), count));
    }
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
            .filter(|(id, _, _)| !id.is_empty() && id != ALL_GROUP_KEY)
            .map(|(_, name, _)| name.clone())
            .unwrap_or_default();
    } else if previous == WeeklyView::Timeline {
        let name = filter.group.trim();
        if name.is_empty() {
            *group_tab = 0;
        } else if let Some(index) = tabs
            .iter()
            .position(|(id, label, _)| !id.is_empty() && id != ALL_GROUP_KEY && label == name)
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
                let hover_tip = if group_id == ALL_GROUP_KEY {
                    format!(
                        "全部组别（共 {count} 项未归档任务）\n双击单元格直接编辑 · 右键更多操作 · Ctrl+F 搜索"
                    )
                } else if !group_id.is_empty() && !archived {
                    format!(
                        "{name}（{count} 项未归档任务）\n双击重命名 · 双击单元格直接编辑 · 右键更多操作 · Ctrl+F 搜索"
                    )
                } else {
                    format!(
                        "{name}（{count} 项未归档任务）\n双击单元格直接编辑 · 右键更多操作 · Ctrl+F 搜索"
                    )
                };
                let resp = resp.widget_info_label(&label).on_hover_text(hover_tip);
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
                    let editing = if group_id.is_empty() || group_id == ALL_GROUP_KEY {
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
                        if group_id == ALL_GROUP_KEY {
                            if ui
                                .add(theme::menu_item(theme::Icon::Plus, "新建任务…"))
                                .clicked()
                            {
                                *pending_modal = Some(new_task_modal(doc, "", week_now));
                                ui.close();
                            }
                        } else if ui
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
fn status_badge_cell(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    status: WeekStatus,
    clickable: bool,
    id: egui::Id,
) -> egui::Response {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(status.short_label().to_string(), font, theme::text());
    let width = (galley.size().x + 24.0).min((rect.width() - 4.0).max(30.0));
    let badge_rect = egui::Rect::from_center_size(
        rect.center(),
        egui::vec2(width.min(rect.width() - 2.0), 22.0),
    );
    let sense = if clickable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    // 使用显式稳定语义 ID：表格内部多层 child ui 复制自动 ID 计数器时 next_auto_id 可能与他人撞 ID，
    // 导致胶囊在 hit_test 中被同 ID 其它矩形顶掉而收不到悬停与点击。
    let resp = ui.interact(badge_rect, id, sense);
    if ui.is_rect_visible(badge_rect) {
        ui.painter()
            .rect_filled(badge_rect, theme::chrome_radius(11), week_status_bg(status));
        let hovered = clickable && (resp.hovered() || resp.has_focus());
        ui.painter().rect_stroke(
            badge_rect,
            theme::chrome_radius(11),
            egui::Stroke::new(
                if hovered { 1.5 } else { 1.0 },
                if hovered {
                    week_status_color(status)
                } else if status == WeekStatus::None {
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
    if clickable {
        if resp.contains_pointer() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::accesskit::Role::Button,
                ui.is_enabled(),
                format!("修改状态：{}", status.short_label()),
            )
        });
        resp.on_hover_text(format!(
            "当前周状态：{}\n点击修改状态（也可右键 → 改状态）",
            status.label()
        ))
    } else {
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::accesskit::Role::Label,
                ui.is_enabled(),
                status.short_label(),
            )
        });
        resp.on_hover_text(format!("当前周状态：{}", status.label()))
    }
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
        let fill = if status == WeekStatus::None {
            theme::surface()
        } else {
            week_status_bg(status)
        };
        ui.painter()
            .rect_filled(rect, theme::chrome_radius(11), fill);
        let (stroke_w, stroke_c) = if selected {
            let c = if status == WeekStatus::None {
                theme::accent()
            } else {
                week_status_color(status)
            };
            (1.8, c)
        } else if resp.has_focus() {
            (1.5, theme::accent())
        } else if resp.hovered() {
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
        if gid == ALL_GROUP_KEY {
            "全部组别".to_string()
        } else if gid == UNGROUPED_GROUP_KEY || gid.is_empty() {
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

fn status_summary_text(summary: &WeeklyStatusSummary, status_filter: &str) -> String {
    let before_status: usize = summary.counts.iter().sum();
    if status_filter.trim().is_empty() {
        format!("共 {} 项", before_status)
    } else {
        format!("筛选 {} / 共 {} 项", summary.visible_count, before_status)
    }
}

fn emit_status_capsules(
    ui: &mut egui::Ui,
    summary: &WeeklyStatusSummary,
    status_filter: &mut String,
    order: [WeekStatus; 4],
) {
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
    let summary_text = status_summary_text(summary, status_filter);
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
    if rtl {
        emit_summary(ui);
        emit_status_capsules(
            ui,
            summary,
            status_filter,
            [
                WeekStatus::None,
                WeekStatus::Lag,
                WeekStatus::Watch,
                WeekStatus::Normal,
            ],
        );
        filter_tag(ui, "状态筛选");
    } else {
        filter_tag(ui, "状态筛选");
        emit_status_capsules(
            ui,
            summary,
            status_filter,
            [
                WeekStatus::Normal,
                WeekStatus::Watch,
                WeekStatus::Lag,
                WeekStatus::None,
            ],
        );
        emit_summary(ui);
    }
}

fn status_pills_band_w(ui: &egui::Ui, summary: &WeeklyStatusSummary, status_filter: &str) -> f32 {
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
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let summary_w = ui
        .painter()
        .layout_no_wrap(
            status_summary_text(summary, status_filter),
            font.clone(),
            theme::text_soft(),
        )
        .size()
        .x;
    let tag_w = ui
        .painter()
        .layout_no_wrap("状态筛选".to_string(), font, theme::text_soft())
        .size()
        .x;
    w + summary_w + tag_w + 24.0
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
            .and_then(|item| group_tab_filter_key_opt(&item.0));
        let approx_summary = weekly_status_summary(
            doc,
            view,
            week_now,
            filter,
            status_filter,
            current_key.as_deref(),
        );
        let right_w = status_pills_band_w(ui, &approx_summary, status_filter);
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
                .and_then(|item| group_tab_filter_key_opt(&item.0));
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
                    .and_then(|item| group_tab_filter_key_opt(&item.0));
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
    let right_w = status_pills_band_w(ui, &summary, status_filter);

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

pub(crate) struct TaskMenuContext<'a> {
    pub(crate) task_index: usize,
    pub(crate) task: &'a WeekTask,
    pub(crate) week_start: &'a str,
    pub(crate) current_week: &'a str,
    pub(crate) entry: &'a WeekEntry,
    pub(crate) next_plan: &'a str,
    pub(crate) plan_archived: bool,
    pub(crate) view_item_label: &'static str,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn task_context_menu_items(
    ui: &mut egui::Ui,
    doc: &WeeklyDoc,
    menu_ctx: &TaskMenuContext<'_>,
    pending_modal: &mut Option<Modal>,
    archive_task: &mut Option<String>,
    edit_requests: &mut Vec<WeeklyEditRequest>,
) {
    let ti = menu_ctx.task_index;
    let task = menu_ctx.task;
    let entry = menu_ctx.entry;
    let next_plan = menu_ctx.next_plan;
    if menu_ctx.plan_archived || task.archived {
        if ui
            .add(theme::menu_item(theme::Icon::Eye, menu_ctx.view_item_label))
            .clicked()
        {
            *pending_modal = Some(edit_modal(ti, task, menu_ctx.week_start, entry, next_plan));
            ui.close();
        }
        return;
    }

    let is_current_week = week::normalize_week_start(menu_ctx.week_start)
        == week::normalize_week_start(menu_ctx.current_week);
    let short_md = week_short_md(menu_ctx.week_start);

    let edit_label = if is_current_week {
        "编辑本周填报…".to_string()
    } else {
        format!("编辑这一周（{short_md}周）填报…")
    };
    let edit_resp = ui.add(theme::menu_item(theme::Icon::Edit, &edit_label));
    if edit_resp.clicked() {
        *pending_modal = Some(edit_modal(ti, task, menu_ctx.week_start, entry, next_plan));
        ui.close();
    }

    ui.menu_button("改状态", |ui| {
        ui.set_min_width(140.0);
        for status in [
            WeekStatus::Normal,
            WeekStatus::Watch,
            WeekStatus::Lag,
            WeekStatus::None,
        ] {
            let icon = if entry.status == status {
                theme::Icon::Check
            } else {
                week_status_icon(status).unwrap_or(theme::Icon::Eraser)
            };
            if ui
                .add(theme::menu_item(icon, status.short_label()))
                .on_hover_text(status.label())
                .clicked()
            {
                edit_requests.push(WeeklyEditRequest::SetStatus {
                    task_id: task.id.clone(),
                    week_start: menu_ctx.week_start.to_string(),
                    status,
                });
                egui::Popup::close_all(ui.ctx());
            }
        }
    });

    ui.separator();
    if ui
        .add(theme::menu_item(theme::Icon::Copy, "复制任务名称"))
        .clicked()
    {
        ui.ctx().copy_text(task.name.trim().to_string());
        ui.close();
    }
    let copy_plan_label = if is_current_week {
        "复制本周计划".to_string()
    } else {
        format!("复制 {short_md} 计划")
    };
    if ui
        .add(theme::menu_item(theme::Icon::Copy, &copy_plan_label))
        .clicked()
    {
        ui.ctx().copy_text(entry.plan.clone());
        ui.close();
    }
    let copy_exec_label = if is_current_week {
        "复制本周情况".to_string()
    } else {
        format!("复制 {short_md} 情况")
    };
    if ui
        .add(theme::menu_item(theme::Icon::Copy, &copy_exec_label))
        .clicked()
    {
        ui.ctx().copy_text(entry.exec.clone());
        ui.close();
    }

    ui.separator();
    if ui
        .add(theme::menu_item(theme::Icon::Plus, "在组内新建任务…"))
        .clicked()
    {
        *pending_modal = Some(new_task_modal(
            doc,
            task_group_id(doc, task),
            menu_ctx.week_start,
        ));
        ui.close();
    }
    let copy_task_label = if is_current_week {
        "复制为新任务（本周）…".to_string()
    } else {
        format!("复制为新任务（{short_md} 所在周）…")
    };
    if ui
        .add(theme::menu_item(theme::Icon::Copy, &copy_task_label))
        .clicked()
    {
        *pending_modal = Some(duplicate_task_modal(
            doc,
            task,
            menu_ctx.week_start,
            entry,
            next_plan,
        ));
        ui.close();
    }

    let clear_label = if is_current_week {
        "清空本周填报（可 Ctrl+Z 撤销）".to_string()
    } else {
        format!("清空 {short_md} 周填报（可 Ctrl+Z 撤销）")
    };
    if ui
        .add(theme::menu_item(theme::Icon::Eraser, &clear_label))
        .on_hover_text("仅清空这一周的计划、情况与状态，保留任务档案与其它周记录")
        .clicked()
    {
        edit_requests.push(WeeklyEditRequest::ClearWeek {
            task_id: task.id.clone(),
            week_start: menu_ctx.week_start.to_string(),
        });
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

fn week_col_font(ci: usize) -> egui::FontId {
    match ci {
        0 => grid::font_ui(12.5),
        1 => grid::font_h1(13.0),
        _ => grid::font_body(grid::body_cell_size()),
    }
}

fn col_text_field(ci: usize) -> Option<WeeklyTextField> {
    match ci {
        2 => Some(WeeklyTextField::Plan),
        4 => Some(WeeklyTextField::Exec),
        5 => Some(WeeklyTextField::NextPlan),
        _ => None,
    }
}

fn week_wrap_cap_height(font: &egui::FontId) -> f32 {
    grid::line_height_of(font) * MAX_WRAP_LINES as f32 + 15.0
}

#[allow(clippy::too_many_arguments)]
fn draw_body_text_cell(
    ui: &mut egui::Ui,
    cell_rect: egui::Rect,
    value: &str,
    font: &egui::FontId,
    center: bool,
    placeholder: bool,
    row_h: f32,
    wrap: bool,
) {
    if placeholder {
        grid::text_cell_font(
            ui,
            cell_rect,
            "未填报",
            grid::font_ui(12.0),
            center,
            theme::text_soft(),
            false,
            None,
        );
        return;
    }
    let full_h = grid::measure_cell_height(ui, value, cell_rect.width(), font, wrap, grid::ROW_H);
    if wrap && full_h > row_h + 1.0 {
        let clip = cell_rect
            .intersect(ui.clip_rect())
            .shrink2(egui::vec2(0.0, 2.0));
        if clip.is_positive() {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(cell_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(clip);
            grid::text_cell_font(
                &mut child,
                cell_rect,
                value,
                font.clone(),
                center,
                theme::text(),
                true,
                Some(value),
            );
        }
        ui.painter().text(
            egui::pos2(cell_rect.right() - 6.0, cell_rect.bottom() - 2.0),
            egui::Align2::RIGHT_BOTTOM,
            "…",
            grid::font_ui(11.0),
            theme::text_soft(),
        );
    } else {
        grid::text_cell_font(
            ui,
            cell_rect,
            value,
            font.clone(),
            center,
            theme::text(),
            wrap,
            None,
        );
    }
}

fn draw_inline_editor_cell(
    ui: &mut egui::Ui,
    cell_rect: egui::Rect,
    draft: &mut String,
    editor_id: egui::Id,
) -> egui::Response {
    let edit_rect = cell_rect.shrink2(egui::vec2(2.0, 2.0));
    ui.painter().rect(
        edit_rect,
        theme::chrome_radius(4),
        theme::surface(),
        egui::Stroke::new(1.8, theme::accent()),
        egui::StrokeKind::Inside,
    );
    let inner_rect = edit_rect.shrink2(egui::vec2(5.0, 2.0));
    let mut edit_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    edit_ui.set_clip_rect(edit_rect.shrink(1.0));
    edit_ui.visuals_mut().text_edit_bg_color = Some(theme::surface());
    edit_ui.visuals_mut().extreme_bg_color = theme::surface();
    let font = grid::font_body(grid::body_cell_size());

    edit_ui.add(
        egui::TextEdit::multiline(draft)
            .id(editor_id)
            .font(font)
            .desired_width(inner_rect.width())
            .desired_rows(1)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO),
    )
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
    inline_edit: &mut Option<InlineEditState>,
    selected_task: &mut Option<String>,
    edit_requests: &mut Vec<WeeklyEditRequest>,
) {
    #[derive(Clone, Copy)]
    enum RowOutcome {
        Select,
        OpenInline(WeeklyTextField),
        CommitOnly,
    }
    let norm_week_now = week::normalize_week_start(week_now);
    if inline_edit.is_some()
        && (archived
            || inline_edit
                .as_ref()
                .is_some_and(|ie| ie.week_start != norm_week_now))
    {
        if archived {
            *inline_edit = None;
        } else if let Some(edit) = inline_edit.take() {
            edit_requests.push(WeeklyEditRequest::InlineCommit {
                edit,
                next_target: None,
            });
        }
    }

    let avail_w = ui.available_width().max(300.0);
    let scaled = grid::scaled_cols_min(&WEEK_COLS, avail_w, &WEEK_MIN_COLS);
    let widths: Vec<f32> = scaled.iter().map(|c| c.width).collect();
    let total_w: f32 = widths.iter().sum();
    let next_week = shift_week_start(week_now, 7);
    let entry_now: HashMap<&str, &WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| week::normalize_week_start(&entry.week_start) == norm_week_now)
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect();
    let entry_next: HashMap<&str, &WeekEntry> = doc
        .entries
        .iter()
        .filter(|entry| week::normalize_week_start(&entry.week_start) == next_week)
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
    let visible_task_ids: Vec<String> = groups
        .iter()
        .flat_map(|(_, _, indices)| indices.iter().map(|&ti| doc.tasks[ti].id.clone()))
        .collect();

    let mut row_click: Option<(String, RowOutcome)> = None;
    let mut editor_nav: Option<InlineNav> = None;
    let mut editor_focused_before = false;
    let mut editor_lost_focus = false;
    let mut active_editor_id: Option<egui::Id> = None;
    let inline_active_at_start = inline_edit.is_some();
    let esc_cancel = inline_edit.is_some()
        && !archived
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));

    let hint_h = if inline_active_at_start { 22.0 } else { 0.0 };
    let table_h = (ui.available_height() - hint_h - 2.0).max(120.0);
    let panel_view_w = avail_w;

    ui.allocate_ui_with_layout(
        egui::vec2(avail_w, table_h),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            grid::frozen_header_table(
                ui,
                ("week_table_frozen", week_now),
                &scaled,
                HEADER_H,
                |ui| {
                    ui.set_width(total_w);
                    ui.set_min_width(total_w);
                    let mut row_index = 0usize;
                    for (group_id, group_name, indices) in &groups {
                        if indices.is_empty() {
                            continue;
                        }
                        if !has_group_tab {
                            let (band, _) =
                                ui.allocate_exact_size(egui::vec2(total_w, 28.0), egui::Sense::hover());
                            if ui.is_rect_visible(band) {
                                ui.painter().rect_filled(band, 0.0, theme::surface_sunk());
                                grid::text_cell_font(
                                    ui,
                                    band,
                                    &format!("{group_name}（{} 项任务）", indices.len()),
                                    grid::font_h1(13.5),
                                    false,
                                    theme::text(),
                                    false,
                                    None,
                                );
                            }
                            if !archived {
                                let band_resp = ui.interact(
                                    band,
                                    egui::Id::unique(("week_group_band", group_id.as_str())),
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
                                    let font = week_col_font(ci);
                                    let needed = grid::measure_cell_height(
                                        ui,
                                        v,
                                        widths[ci],
                                        &font,
                                        true,
                                        grid::ROW_H,
                                    );
                                    acc.max(needed.min(week_wrap_cap_height(&font)))
                                })
                            } else {
                                grid::ROW_H
                            };
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(total_w, row_h), egui::Sense::hover());
                            let row_resp = ui.interact(
                                rect,
                                egui::Id::unique(("week_row", task.id.as_str())),
                                egui::Sense::click(),
                            );
                            let is_selected =
                                selected_task.as_deref() == Some(task.id.as_str());
                            let visible_rect = rect.intersect(ui.clip_rect());
                            let is_hovered = visible_rect.is_positive()
                                && ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| {
                                    visible_rect.contains(p)
                                });
                            grid::row_background_hover(
                                ui,
                                rect,
                                row_index % 2 == 1,
                                is_selected,
                                is_hovered,
                            );
                            let xs = grid::column_x(&widths, rect.left());
                            let mut cell_clicked = false;
                            let mut inline_double: Option<WeeklyTextField> = None;

                            for (ci, value) in values.iter().enumerate() {
                                let cell_rect = egui::Rect::from_min_size(
                                    egui::pos2(xs[ci], rect.top()),
                                    egui::vec2(xs[ci + 1] - xs[ci], row_h),
                                );
                                if !cell_rect.intersects(ui.clip_rect()) {
                                    continue;
                                }
                                let font = week_col_font(ci);
                                let placeholder = (ci == 2 || ci == 4) && value.trim().is_empty();
                                let field_opt = if archived { None } else { col_text_field(ci) };
                                if let Some(field) = field_opt {
                                    let is_active = inline_edit.as_ref().is_some_and(|ie| {
                                        ie.task_id == task.id && ie.field == field
                                    });
                                    if is_active {
                                        let editor_id = inline_editor_id(&task.id, field);
                                        active_editor_id = Some(editor_id);
                                        let newly_requested = take_inline_focus_request(
                                            ui.ctx(),
                                            &task.id,
                                            field,
                                        );
                                        let focused_before_key = ui.ctx().memory(|m| m.focused())
                                            == Some(editor_id);
                                        let capture_keys = newly_requested || focused_before_key;
                                        let (enter, tab_right, tab_left) = if capture_keys {
                                            edit_key_events(ui)
                                        } else {
                                            (false, false, false)
                                        };
                                        let resp = draw_inline_editor_cell(
                                            ui,
                                            cell_rect,
                                            &mut inline_edit
                                                .as_mut()
                                                .expect("is_active 已确认存在")
                                                .draft,
                                            editor_id,
                                        );
                                        if newly_requested {
                                            resp.request_focus();
                                        }
                                        let field_title = match field {
                                            WeeklyTextField::Plan => "本周计划",
                                            WeeklyTextField::Exec => "本周情况",
                                            WeeklyTextField::NextPlan => "下周计划",
                                        };
                                        resp.widget_info(|| {
                                            egui::WidgetInfo::labeled(
                                                egui::accesskit::Role::TextInput,
                                                true,
                                                format!("行内编辑：{field_title}"),
                                            )
                                        });
                                        let focused_now = resp.has_focus() || newly_requested;
                                        editor_focused_before =
                                            editor_focused_before || focused_now;
                                        editor_lost_focus = editor_lost_focus
                                            || (focused_before_key && !focused_now);
                                        resp.clone().on_hover_text(
                                            "Enter 保存并下移 · Tab 右移 · Shift+Tab 左移 · Shift+Enter 换行 · Esc 取消草稿",
                                        );
                                        if resp.hovered() {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                                        }
                                        if enter {
                                            editor_nav = Some(InlineNav::Down);
                                        } else if tab_right {
                                            editor_nav = Some(InlineNav::Right);
                                        } else if tab_left {
                                            editor_nav = Some(InlineNav::Left);
                                        }
                                        continue;
                                    }
                                    let cell_resp = ui.interact(
                                        cell_rect,
                                        egui::Id::unique((
                                            "week_editable_cell",
                                            task.id.as_str(),
                                            ci,
                                        )),
                                        egui::Sense::click(),
                                    );
                                    draw_body_text_cell(
                                        ui,
                                        cell_rect,
                                        value,
                                        &font,
                                        WEEK_COLS[ci].center,
                                        placeholder,
                                        row_h,
                                        wrap,
                                    );
                                    if cell_resp.contains_pointer() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                                    }
                                    if cell_resp.double_clicked() {
                                        inline_double = Some(field);
                                    } else if cell_resp.clicked() {
                                        cell_clicked = true;
                                    }
                                    continue;
                                }
                                draw_body_text_cell(
                                    ui,
                                    cell_rect,
                                    value,
                                    &font,
                                    WEEK_COLS[ci].center,
                                    placeholder,
                                    row_h,
                                    wrap,
                                );
                            }

                            let status_rect = egui::Rect::from_min_size(
                                egui::pos2(xs[6], rect.top()),
                                egui::vec2(xs[7] - xs[6], row_h),
                            );
                            let status_resp =
                                status_badge_cell(
                                    ui,
                                    status_rect,
                                    entry.status,
                                    !archived,
                                    egui::Id::unique(("week_status_chip", task.id.as_str())),
                                );
                            if !archived {
                                egui::Popup::menu(&status_resp).show(|ui| {
                                    ui.set_min_width(130.0);
                                    for option in [
                                        WeekStatus::Normal,
                                        WeekStatus::Watch,
                                        WeekStatus::Lag,
                                        WeekStatus::None,
                                    ] {
                                        let icon = if entry.status == option {
                                            theme::Icon::Check
                                        } else {
                                            week_status_icon(option)
                                                .unwrap_or(theme::Icon::Eraser)
                                        };
                                        let item = ui
                                            .add(theme::menu_item(icon, option.short_label()))
                                            .on_hover_text(option.label());
                                        item.widget_info(|| {
                                            egui::WidgetInfo::labeled(
                                                egui::accesskit::Role::Button,
                                                ui.is_enabled(),
                                                option.short_label(),
                                            )
                                        });
                                        if item.clicked() {
                                            edit_requests.push(WeeklyEditRequest::SetStatus {
                                                task_id: task.id.clone(),
                                                week_start: norm_week_now.clone(),
                                                status: option,
                                            });
                                            egui::Popup::close_all(ui.ctx());
                                        }
                                    }
                                });
                            }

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

                            if !archived {
                                if let Some(field) = inline_double {
                                    row_click = Some((task.id.clone(), RowOutcome::OpenInline(field)));
                                } else if row_resp.double_clicked() {
                                    if inline_active_at_start {
                                        row_click = Some((task.id.clone(), RowOutcome::CommitOnly));
                                    } else {
                                        *pending_modal =
                                            Some(edit_modal(ti, task, week_now, entry, next_plan));
                                    }
                                } else if (row_resp.clicked() || cell_clicked)
                                    && !status_resp.clicked()
                                {
                                    row_click = Some((task.id.clone(), RowOutcome::Select));
                                }
                            } else if row_resp.clicked() {
                                *pending_modal =
                                    Some(edit_modal(ti, task, week_now, entry, next_plan));
                            }

                            egui::Popup::context_menu(&row_resp).show(|ui| {
                                task_context_menu_items(
                                    ui,
                                    doc,
                                    &TaskMenuContext {
                                        task_index: ti,
                                        task,
                                        week_start: week_now,
                                        current_week: week_now,
                                        entry,
                                        next_plan,
                                        plan_archived: archived,
                                        view_item_label: "查看本周详情",
                                    },
                                    pending_modal,
                                    archive_task,
                                    edit_requests,
                                );
                            });
                            row_index += 1;
                        }
                    }
                    if !has_any_task {
                        ui.add_space(8.0);
                        let gid = default_group.unwrap_or("").to_string();
                        let mut sub = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(egui::Rect::from_min_size(
                                    ui.min_rect().min + egui::vec2(0.0, 8.0),
                                    egui::vec2(panel_view_w, 220.0),
                                ))
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        sub.set_clip_rect(ui.clip_rect());
                        empty_table_panel(
                            &mut sub,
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
                },
            );
        },
    );

    if inline_active_at_start {
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "行内编辑：Enter 保存并下移 · Tab 右移 · Shift+Tab 左移 · Shift+Enter 换行 · Esc 取消草稿",
                )
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
            )
            .wrap_mode(egui::TextWrapMode::Truncate),
        );
    }

    if esc_cancel {
        *inline_edit = None;
        if let Some(id) = active_editor_id {
            ui.ctx().memory_mut(|m| m.surrender_focus(id));
        }
    } else if let Some(nav) = editor_nav {
        if let Some(edit) = inline_edit.take() {
            let next_target = inline_next_target(&visible_task_ids, &edit.task_id, edit.field, nav);
            edit_requests.push(WeeklyEditRequest::InlineCommit { edit, next_target });
        }
    } else if let Some((task_id, outcome)) = row_click {
        match outcome {
            RowOutcome::Select => {
                *selected_task = Some(task_id);
                if inline_edit.is_some()
                    && let Some(edit) = inline_edit.take()
                {
                    edit_requests.push(WeeklyEditRequest::InlineCommit {
                        edit,
                        next_target: None,
                    });
                }
            }
            RowOutcome::OpenInline(field) => {
                *selected_task = Some(task_id.clone());
                if inline_edit.is_some() {
                    if let Some(edit) = inline_edit.take() {
                        edit_requests.push(WeeklyEditRequest::InlineCommit {
                            edit,
                            next_target: Some((task_id, field)),
                        });
                    }
                } else {
                    let next = make_inline_edit(doc, &task_id, field, week_now);
                    request_inline_focus(ui.ctx(), &task_id, field);
                    *inline_edit = Some(next);
                }
            }
            RowOutcome::CommitOnly => {
                if let Some(edit) = inline_edit.take() {
                    edit_requests.push(WeeklyEditRequest::InlineCommit {
                        edit,
                        next_target: None,
                    });
                }
            }
        }
    } else if editor_lost_focus
        && editor_focused_before
        && let Some(edit) = inline_edit.take()
    {
        edit_requests.push(WeeklyEditRequest::InlineCommit {
            edit,
            next_target: None,
        });
    }

    if !esc_cancel
        && !archived
        && inline_edit.is_none()
        && !ui.ctx().any_popup_open()
        && ui.ctx().memory(|m| m.top_modal_layer().is_none())
        && !ui.ctx().egui_wants_keyboard_input()
        && let Some(sel_id) = selected_task.as_deref()
        && visible_task_ids.iter().any(|id| id == sel_id)
    {
        let (enter, f2) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::F2),
            )
        });
        if enter || f2 {
            let edit = make_inline_edit(doc, sel_id, WeeklyTextField::Exec, week_now);
            request_inline_focus(ui.ctx(), sel_id, WeeklyTextField::Exec);
            *inline_edit = Some(edit);
        }
    }
}

fn edit_key_events(ui: &egui::Ui) -> (bool, bool, bool) {
    ui.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
            i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab),
        )
    })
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

fn draw_compact_header_text(ui: &mut egui::Ui, rect: egui::Rect, title: &str, size: f32) {
    let font = grid::font_h1(size);
    let max_w = (rect.width() - 4.0).max(8.0);
    let mut job = egui::text::LayoutJob::single_section(
        title.to_string(),
        egui::text::TextFormat {
            font_id: font,
            color: theme::text(),
            line_height: Some(grid::line_height_of(&grid::font_h1(size))),
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    if ui.is_rect_visible(rect) {
        let pos = egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        );
        ui.painter().galley(pos, galley, theme::text());
    }
    let tip_rect = rect.intersect(ui.clip_rect());
    if tip_rect.is_positive() {
        let resp = ui.interact(
            tip_rect,
            egui::Id::unique((
                "week_compact_cell_tip",
                title,
                tip_rect.min.x.to_bits(),
                tip_rect.min.y.to_bits(),
            )),
            egui::Sense::hover(),
        );
        if elided {
            resp.on_hover_text(title);
        }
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
    edit_requests: &mut Vec<WeeklyEditRequest>,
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
    let body_font = grid::font_body(grid::body_cell_size());
    let name_font = grid::font_h1(13.0);
    let mut pairs: Vec<(f32, f32)> = Vec::with_capacity(visible.len());
    for (_, task) in &visible {
        let mut plan_h = MATRIX_ROW_MIN_H;
        let mut exec_h = MATRIX_ROW_MIN_H;
        if wrap {
            for week_start in &weeks {
                let entry = entry_index
                    .get(&(task.id.as_str(), week_start.as_str()))
                    .copied();
                let ph = grid::measure_cell_height(
                    ui,
                    entry.map(|e| e.plan.as_str()).unwrap_or(""),
                    geom.week_w,
                    &body_font,
                    true,
                    0.0,
                )
                .min(week_wrap_cap_height(&body_font))
                .max(24.0)
                    + MATRIX_STRIP_H;
                let eh = grid::measure_cell_height(
                    ui,
                    entry.map(|e| e.exec.as_str()).unwrap_or(""),
                    geom.week_w,
                    &body_font,
                    true,
                    0.0,
                )
                .min(week_wrap_cap_height(&body_font))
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
        let left_need =
            grid::measure_cell_height(ui, task.name.trim(), geom.name_w, &name_font, wrap, 20.0)
                .min(week_wrap_cap_height(&name_font))
                + grid::measure_cell_height(
                    ui,
                    &owners_short,
                    geom.name_w,
                    &body_font,
                    false,
                    20.0,
                )
                + 20.0;
        if left_need > plan_h + exec_h {
            exec_h += left_need - (plan_h + exec_h);
        }
        pairs.push((plan_h, exec_h));
    }
    let body_total_h: f32 = pairs.iter().map(|(a, b)| a + b).sum();
    let total_h = geom.header_h + body_total_h;
    let max_h = ui.available_height().max(120.0);
    let pair_heights: Vec<f32> = pairs.iter().map(|(a, b)| a + b).collect();
    let base_id = ui.scope_id().with("week_matrix_frozen");
    let bar_h_id = base_id.with("measured_bar_h");
    let prev_bar_h = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(bar_h_id))
        .unwrap_or(8.0);
    let outer_avail_h = ui.available_rect_before_wrap().height();
    let fit_inner_budget_h = (max_h - prev_bar_h).max(geom.header_h + 40.0).min(max_h);
    let target_inner_h = fit_whole_rows_height(&pair_heights, geom.header_h, fit_inner_budget_h);
    let sa_max_h = (target_inner_h + prev_bar_h).min(max_h);

    let scroll_out = egui::ScrollArea::both()
        .id_salt("week_matrix_both")
        .max_height(sa_max_h)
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
                            draw_body_text_cell(
                                ui,
                                body_rect,
                                text,
                                &body_font,
                                false,
                                false,
                                body_rect.height(),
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
                                task_context_menu_items(
                                    ui,
                                    doc,
                                    &TaskMenuContext {
                                        task_index: *doc_index,
                                        task,
                                        week_start,
                                        current_week: week_now,
                                        entry,
                                        next_plan,
                                        plan_archived: archived,
                                        view_item_label: "查看这一周",
                                    },
                                    pending_modal,
                                    archive_task,
                                    edit_requests,
                                );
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
    let outer_used_h = outer_avail_h.min(sa_max_h);
    let measured_bar_h = (outer_used_h - inner.height()).max(0.0);

    ui.ctx()
        .data_mut(|d| d.insert_temp(bar_h_id, measured_bar_h));
    let origin = scroll_out.inner;
    if inner.width() <= 1.0 || inner.height() <= geom.header_h {
        return;
    }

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
            draw_compact_header_text(&mut overlay, r, title, 13.5);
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
            grid::text_cell_font(
                &mut overlay,
                egui::Rect::from_min_max(egui::pos2(x0, top), egui::pos2(x1, bottom)),
                task.code.trim(),
                grid::font_ui(12.5),
                true,
                theme::text(),
                false,
                None,
            );
            // 任务名称 + 负责人短名合并区
            let name_rect = egui::Rect::from_min_max(
                egui::pos2(x1, top),
                egui::pos2(x2, (bottom - 22.0).max(top + 18.0)),
            );
            grid::text_cell_font(
                &mut overlay,
                name_rect,
                task.name.trim(),
                grid::font_h1(13.0),
                false,
                theme::text(),
                wrap,
                None,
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
            grid::text_cell_font(
                &mut overlay,
                sub_rect,
                &owners_short,
                grid::font_body(grid::body_cell_size()),
                false,
                theme::text_soft(),
                false,
                None,
            );
            // 阶段列：计划 / 执行各一行
            for (ry, rh, label) in [(top, plan_h, "计划"), (top + plan_h, exec_h, "执行")] {
                draw_compact_header_text(
                    &mut overlay,
                    egui::Rect::from_min_max(egui::pos2(x2, ry), egui::pos2(x3, ry + rh)),
                    label,
                    12.5,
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
                if archived {
                    "查看"
                } else {
                    "双击编辑当前周（右侧各格双击编辑对应周）"
                },
                weekly_week_label(week_now),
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
                task_context_menu_items(
                    ui,
                    doc,
                    &TaskMenuContext {
                        task_index: *doc_index,
                        task,
                        week_start: week_now,
                        current_week: week_now,
                        entry: entry_now,
                        next_plan: next_plan_now,
                        plan_archived: archived,
                        view_item_label: "查看本周详情",
                    },
                    pending_modal,
                    archive_task,
                    edit_requests,
                );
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
            draw_compact_header_text(&mut overlay, wr, &label, 13.0);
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
                "{}（平移窗口可用工具栏「前 7 周 / 后 7 周」）",
                weekly_week_full_label(week_start)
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

    ui.painter().line_segment(
        [
            egui::pos2(inner.left(), inner.bottom()),
            egui::pos2(inner.right(), inner.bottom()),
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
    archive_task: &mut Option<String>,
    clear_filters: &mut bool,
    edit_requests: &mut Vec<WeeklyEditRequest>,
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
                    weekly_week_label(week_start),
                    entry.plan.clone(),
                    entry.exec.clone(),
                    next_plan.to_string(),
                ];
                let tl_fonts = [
                    grid::font_ui(12.5),
                    grid::font_body(grid::body_cell_size()),
                    grid::font_body(grid::body_cell_size()),
                    grid::font_body(grid::body_cell_size()),
                ];
                let row_h = if wrap {
                    values.iter().enumerate().fold(grid::ROW_H, |acc, (ci, v)| {
                        let needed = grid::measure_cell_height(
                            ui,
                            v,
                            widths[ci],
                            &tl_fonts[ci],
                            true,
                            grid::ROW_H,
                        );
                        acc.max(needed.min(week_wrap_cap_height(&tl_fonts[ci])))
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
                    if !cell_rect.intersects(ui.clip_rect()) {
                        continue;
                    }
                    let placeholder = (ci == 1 || ci == 2) && value.trim().is_empty();
                    draw_body_text_cell(
                        ui,
                        cell_rect,
                        value,
                        &tl_fonts[ci],
                        false,
                        placeholder,
                        row_h,
                        wrap,
                    );
                }
                let _ = status_badge_cell(
                    ui,
                    egui::Rect::from_min_size(
                        egui::pos2(xs[4], rect.top()),
                        egui::vec2(xs[5] - xs[4], row_h),
                    ),
                    entry.status,
                    false,
                    egui::Id::unique((
                        "week_timeline_status",
                        xs[4].to_bits(),
                        rect.top().to_bits(),
                    )),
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
                    task_context_menu_items(
                        ui,
                        doc,
                        &TaskMenuContext {
                            task_index: task_ti,
                            task,
                            week_start,
                            current_week: week_now,
                            entry,
                            next_plan,
                            plan_archived: archived,
                            view_item_label: "查看这一周",
                        },
                        pending_modal,
                        archive_task,
                        edit_requests,
                    );
                    if !archived {
                        ui.separator();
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
            Some(key) if key == ALL_GROUP_KEY => "全部组别".to_string(),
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
    let week_label = weekly_week_label(week_now);
    format!(
        "范围：组别「{group_name}」 · 状态「{status_name}」 · {owner_part} · 当前周 {week_label}（共勾选 {selected_weeks_count} 周）"
    )
}

pub(crate) fn apply_export_group_scope(
    base_filter: &WeeklyFilter,
    group_override: Option<&str>,
) -> WeeklyFilter {
    let mut out = base_filter.clone();
    out.group.clear();
    match group_override {
        None | Some(ALL_GROUP_KEY) | Some("") => out.group_id.clear(),
        Some(gid) => out.group_id = gid.to_string(),
    }
    out
}

fn export_window(ui: &mut egui::Ui, tab: &mut PlanTab, state: &mut State) {
    const EXPORT_ROW_H: f32 = 26.0;
    let candidates = tab.export_candidates.clone();
    let LoadedDoc::Weekly(doc) = &tab.doc else {
        tab.export_panel = false;
        return;
    };
    let ms_id = tab.manuscript_id;
    let week_now = tab.week.clone();
    let base_filter = effective_weekly_filter(
        doc,
        tab.view,
        current_group_filter_id(doc, tab.view, tab.week_group_tab).as_deref(),
        &tab.weekly_filter,
        &tab.week_status_filter,
        tab.owner_selected.as_deref(),
    );
    let override_key = export_group_override_id(ms_id);
    let mut export_group_override: Option<String> = ui
        .ctx()
        .data(|data| data.get_temp::<Option<String>>(override_key).flatten());
    let has_ungrouped = doc
        .tasks
        .iter()
        .any(|task| !task.archived && task_group_id(doc, task).is_empty());
    let group_label_for = |key: &Option<String>| -> String {
        match key {
            None => "全部组别".to_string(),
            Some(gid) if gid == UNGROUPED_GROUP_KEY => "未分组".to_string(),
            Some(gid) => {
                let name = doc.group_name(gid).trim();
                if name.is_empty() {
                    "全部组别".to_string()
                } else {
                    name.to_string()
                }
            }
        }
    };

    let mut confirm = false;
    let mut cancel = false;
    let ctx = ui.ctx().clone();
    let (_, dismissed) = floating_modal(
        &ctx,
        egui::Id::unique(("weekly_export_modal", ms_id)),
        "导出周矩阵报表",
        520.0,
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = TOOL_H;
                filter_tag(ui, "组别范围");
                egui::ComboBox::from_id_salt(("week_export_group_pick", ms_id))
                    .selected_text(
                        egui::RichText::new(group_label_for(&export_group_override))
                            .size(12.5)
                            .color(theme::text()),
                    )
                    .width(168.0)
                    .show_ui(ui, |ui| {
                        if selected_label(ui, export_group_override.is_none(), "全部组别").clicked()
                        {
                            export_group_override = None;
                            ui.close();
                        }
                        for group in &doc.groups {
                            let selected =
                                export_group_override.as_deref() == Some(group.id.as_str());
                            if selected_label(ui, selected, &group.name).clicked() {
                                export_group_override = Some(group.id.clone());
                                ui.close();
                            }
                        }
                        if has_ungrouped {
                            let selected =
                                export_group_override.as_deref() == Some(UNGROUPED_GROUP_KEY);
                            if selected_label(ui, selected, "未分组").clicked() {
                                export_group_override = Some(UNGROUPED_GROUP_KEY.to_string());
                                ui.close();
                            }
                        }
                    });
                ui.add_space(8.0);
                if ui.small_button("全选").clicked() {
                    tab.export_selected = candidates.iter().cloned().collect();
                }
                if ui.small_button("全不选").clicked() {
                    tab.export_selected.clear();
                }
            });
            let export_filter =
                apply_export_group_scope(&base_filter, export_group_override.as_deref());
            let mut group_only_filter = export_filter.clone();
            group_only_filter.source.clear();
            group_only_filter.owner.clear();
            group_only_filter.keyword.clear();
            group_only_filter.owner_exact.clear();
            group_only_filter.week_status.clear();
            let group_total = weekly_export_match_count(doc, &group_only_filter, &week_now);
            let matched_count = weekly_export_match_count(doc, &export_filter, &week_now);
            let scope_text = export_scope_summary(
                doc,
                if tab.view == WeeklyView::Timeline {
                    WeeklyView::Week
                } else {
                    tab.view
                },
                export_group_override.as_deref(),
                &export_filter,
                &tab.week_status_filter,
                tab.owner_selected.as_deref(),
                &week_now,
                tab.export_selected.len(),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&scope_text)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text()),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!(
                        "将导出 {matched_count} 项任务（共 {group_total} 项）· 已勾选 {} / 共 {} 周",
                        tab.export_selected.len(),
                        candidates.len()
                    ))
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text()),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            )
            .on_hover_text("「共 M 项」为所选组别范围内全部未归档任务数；「将导出 N 项」为叠加当前状态/来源/责任人/关键词筛选后实际导出的任务数");

            let budget = modal_body_height(&ctx, 260.0).min(260.0);
            let max_fit_rows = ((budget / EXPORT_ROW_H).floor() as usize).clamp(3, 10);
            let rows_fit = candidates.len().max(1).min(max_fit_rows);
            let list_h = EXPORT_ROW_H * rows_fit as f32;
            egui::ScrollArea::vertical()
                .id_salt("weekly_export_weeks")
                .max_height(list_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for item in &candidates {
                        let (row_rect, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), EXPORT_ROW_H),
                            egui::Sense::hover(),
                        );
                        let mut rui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(row_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        rui.spacing_mut().interact_size.y = 22.0;
                        let mut checked = tab.export_selected.contains(item);
                        if rui
                            .checkbox(&mut checked, weekly_week_label(item))
                            .on_hover_text(weekly_week_full_label(item))
                            .changed()
                        {
                            if checked {
                                tab.export_selected.insert(item.clone());
                            } else {
                                tab.export_selected.remove(item);
                            }
                        }
                    }
                });

            let can_export_now = !tab.export_selected.is_empty() && matched_count > 0;
            if !can_export_now {
                let (slot, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 24.0),
                    egui::Sense::hover(),
                );
                ui.painter().text(
                    egui::pos2(slot.left() + 2.0, slot.center().y),
                    egui::Align2::LEFT_CENTER,
                    if matched_count == 0 {
                        "当前筛选与组别范围内没有任务，请调整组别范围或清除筛选后再导出。"
                    } else {
                        "请至少勾选一周后再导出。"
                    },
                    egui::FontId::proportional(theme::font_sizes::SMALL),
                    theme::warn(),
                );
            } else {
                ui.add_space(4.0);
            }
            super::modal_footer_separator(ui);
            let (btn_row_rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::hover());
            let mut fui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(btn_row_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            let ready = !super::modal_click_guarded(ui);
            fui.spacing_mut().item_spacing.x = 8.0;
            if theme::primary_icon_button_enabled(
                &mut fui,
                can_export_now && ready,
                theme::Icon::HardDriveDownload,
                "导出",
            )
            .clicked()
            {
                confirm = true;
            }
            if fui.add_enabled(ready, egui::Button::new("取消")).clicked() {
                cancel = true;
            }
        },
    );
    ui.ctx().data_mut(|data| {
        data.insert_temp(override_key, export_group_override.clone());
    });
    if cancel || dismissed {
        tab.export_panel = false;
        return;
    }
    let final_filter = apply_export_group_scope(&base_filter, export_group_override.as_deref());
    let can_export_final = !tab.export_selected.is_empty()
        && weekly_export_match_count(doc, &final_filter, &week_now) > 0;
    if confirm && can_export_final {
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
                    filter: final_filter,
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
        let mut work = match &tab.doc {
            LoadedDoc::Weekly(doc) => (**doc).clone(),
            _ => return None,
        };
        let removed = match (&expected_id, is_task) {
            (Some(id), true) => apply_delete_task_by_id(&mut work, id),
            (Some(id), false) => apply_delete_group_by_id(&mut work, id),
            (None, _) => apply_delete_target(&mut work, &target),
        };
        if !removed {
            tab.modal_error = Some(if is_task {
                "该任务已被其它窗口删除，无法重复删除。".into()
            } else {
                "该组别已被其它窗口删除或仍有未归档任务。".into()
            });
            return Some(Modal::ConfirmDelete { target, return_to });
        }
        tab.push_undo();
        if let LoadedDoc::Weekly(doc) = &mut tab.doc {
            **doc = work;
        }
        if save_and_reload(store, tab, state, "删除").is_ok() {
            tab.modal_error = None;
            if !is_task && return_to.is_some() {
                return return_to.map(|b| *b);
            }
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
    let ms_id = tab.manuscript_id;
    let focus_add_key = egui::Id::unique(("week_group_add_refocus", ms_id));
    let scroll_archived_key = egui::Id::unique(("week_group_scroll_archived", ms_id));
    let scroll_editing_key = egui::Id::unique(("week_group_scroll_editing", ms_id));
    let pass_nr = ctx.cumulative_pass_nr();
    let session_key = egui::Id::unique(("week_group_modal_session_pass", ms_id));
    let last_pass: Option<u64> = ctx.data(|d| d.get_temp(session_key));
    let first_frame = last_pass.is_none_or(|lp| lp + 1 != pass_nr && lp != pass_nr);
    if first_frame && let Some(index) = editing {
        ctx.data_mut(|d| d.insert_temp(scroll_editing_key, index));
    }
    ctx.data_mut(|d| d.insert_temp(session_key, pass_nr));

    let mut delete: Option<usize> = None;
    let mut restore_task_id: Option<String> = None;
    let mut rename_request: Option<(String, String)> = None;
    let mut move_request: Option<(String, isize)> = None;
    let mut add_triggered = false;
    let mut close_clicked = false;
    let list_budget =
        modal_body_height(ctx, 250.0).min((ctx.content_rect().height() - 360.0).max(110.0));
    let (_, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("week_group_modal", ms_id)),
        "管理组别",
        540.0,
        |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new("连续添加或改名后点「完成」关闭。行内改名后按回车或点「保存」；↑↓ 调整顶部组别页签顺序。")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
            ui.add_space(4.0);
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
                let max_fit = ((list_budget / 34.0).floor() as usize).max(2);
                let rows_fit = doc.groups.len().max(1).min(max_fit);
                let list_h = (rows_fit as f32 * 34.0 - 4.0).max(34.0);
                egui::ScrollArea::vertical()
                    .id_salt("week_group_list_scroll")
                    .max_height(list_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        if doc.groups.is_empty() {
                            ui.label(
                                egui::RichText::new("还没有组别，可在下方输入名称连续新增。")
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                            );
                        }
                        for (index, group) in doc.groups.iter().enumerate() {
                            let used = group_active_task_count(doc, &group.id);
                            let draft_key = egui::Id::unique((
                                "week_group_row_draft",
                                ms_id,
                                group.id.as_str(),
                            ));
                            let mut row_draft: String = ui.ctx().data_mut(|data| {
                                let existing = data.get_temp::<String>(draft_key);
                                let value = existing.unwrap_or_else(|| group.name.clone());
                                data.insert_temp(draft_key, value.clone());
                                value
                            });
                            let (row_rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 30.0),
                                egui::Sense::hover(),
                            );
                            let row_total_w = row_rect.width();
                            let mut rui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(row_rect)
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            );
                            rui.set_clip_rect(row_rect.intersect(ui.clip_rect()));
                            rui.spacing_mut().item_spacing.x = 6.0;
                            rui.spacing_mut().interact_size.y = 26.0;
                            let group_id = group.id.clone();
                            let group_name = group.name.clone();
                            if ui.ctx().data(|d| d.get_temp::<usize>(scroll_editing_key))
                                == Some(index)
                            {
                                rui.interact(
                                    row_rect,
                                    egui::Id::unique(("week_group_row_scroll", group_id.as_str())),
                                    egui::Sense::hover(),
                                )
                                .scroll_to_me(Some(egui::Align::Center));
                                ui.ctx()
                                    .data_mut(|d| d.insert_temp(scroll_editing_key, usize::MAX));
                            }

                            let up_resp = rui.add_enabled(
                                index > 0,
                                egui::Button::image(theme::Icon::ArrowUp.image_sized(13.0))
                                    .min_size(egui::vec2(24.0, 24.0))
                                    .corner_radius(theme::chrome_radius(4)),
                            );
                            up_resp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::Role::Button,
                                    index > 0,
                                    format!("上移 {group_name}"),
                                )
                            });
                            if up_resp.on_hover_text("上移组别").clicked() {
                                move_request = Some((group_id.clone(), -1));
                            }

                            let down_resp = rui.add_enabled(
                                index + 1 < doc.groups.len(),
                                egui::Button::image(theme::Icon::ArrowDown.image_sized(13.0))
                                    .min_size(egui::vec2(24.0, 24.0))
                                    .corner_radius(theme::chrome_radius(4)),
                            );
                            down_resp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::Role::Button,
                                    index + 1 < doc.groups.len(),
                                    format!("下移 {group_name}"),
                                )
                            });
                            if down_resp.on_hover_text("下移组别").clicked() {
                                move_request = Some((group_id.clone(), 1));
                            }

                            rui.label(
                                egui::RichText::new(format!("{used}项"))
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                            );

                            let input_w = (row_total_w - 236.0).max(80.0);
                            let input_resp = rui.add(
                                egui::TextEdit::singleline(&mut row_draft)
                                    .hint_text("组别名称")
                                    .desired_width(input_w)
                                    .margin(egui::Margin::symmetric(6, 3)),
                            );
                            input_resp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::accesskit::Role::TextInput,
                                    true,
                                    format!("组别名称 {group_name}"),
                                )
                            });
                            let can_save = !row_draft.trim().is_empty()
                                && row_draft.trim() != group_name.trim();
                            let enter_save = input_resp.lost_focus()
                                && rui.input(|i| i.key_pressed(egui::Key::Enter))
                                && can_save;
                            ui.ctx()
                                .data_mut(|d| d.insert_temp(draft_key, row_draft.clone()));
                            let save_resp = rui.add_enabled(
                                can_save,
                                egui::Button::new("保存").min_size(egui::vec2(40.0, 24.0)),
                            );
                            save_resp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::Role::Button,
                                    can_save,
                                    format!("保存 {group_name} 改名"),
                                )
                            });
                            if (save_resp.clicked() || enter_save) && can_save {
                                rename_request =
                                    Some((group_id.clone(), row_draft.trim().to_string()));
                            }
                            if used == 0 {
                                let del_resp = rui.add(
                                    theme::warning_icon_button(theme::Icon::Trash, "删除").small(),
                                );
                                del_resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Button,
                                        true,
                                        format!("删除组别 {group_name}"),
                                    )
                                });
                                if del_resp.clicked() {
                                    delete = Some(index);
                                }
                            }
                        }
                    });

                ui.add_space(6.0);
                ui.separator();
                let archived_header = ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "已归档任务（{}）· 点击「恢复」回到日常视图",
                            archived_tasks.len()
                        ))
                        .font(grid::font_h1(13.0))
                        .color(theme::text()),
                    )
                    .wrap_mode(egui::TextWrapMode::Truncate),
                );
                let scroll_archived = ui.ctx().data_mut(|d| {
                    let flag = d.get_temp::<bool>(scroll_archived_key).unwrap_or(false);
                    d.insert_temp(scroll_archived_key, false);
                    flag
                });
                if scroll_archived {
                    archived_header.scroll_to_me(None);
                }
                if archived_tasks.is_empty() {
                    ui.label(
                        egui::RichText::new("暂无已归档任务。")
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    );
                } else {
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
                                    let restore = right_ui.add(egui::Button::new("恢复").small());
                                    restore.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::Role::Button,
                                            true,
                                            format!("恢复归档任务 {label}"),
                                        )
                                    });
                                    if restore.clicked() {
                                        restore_task_id = Some(tid.clone());
                                    }
                                },
                            );
                    }
                }
            }
            ui.add_space(4.0);
            if let Some(error) = tab.modal_error.as_deref().filter(|e| !e.trim().is_empty()) {
                ui.add_space(4.0);
                let (err_slot, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 22.0),
                    egui::Sense::hover(),
                );
                ui.painter().text(
                    egui::pos2(err_slot.left() + 2.0, err_slot.center().y),
                    egui::Align2::LEFT_CENTER,
                    error,
                    egui::FontId::proportional(theme::font_sizes::SMALL),
                    theme::danger(),
                );
            } else {
                ui.add_space(4.0);
            }

            let row_w = ui.available_width();
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = TOOL_H;
                ui.spacing_mut().item_spacing.x = 6.0;
                filter_tag(ui, "新增组别");
                let input_w = (row_w - 110.0).max(120.0);
                let add_resp = ui.add(
                    egui::TextEdit::singleline(&mut name)
                        .hint_text("输入新组别名称，回车或点右侧按钮连续添加")
                        .desired_width(input_w.min(ui.available_width() - 98.0).max(80.0)),
                );
                add_resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, true, "新组别名称")
                });
                let refocus = ui.ctx().data_mut(|d| {
                    let f = d.get_temp::<bool>(focus_add_key).unwrap_or(false);
                    d.insert_temp(focus_add_key, false);
                    f
                });
                if refocus {
                    add_resp.request_focus();
                }
                if add_resp.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !name.trim().is_empty()
                {
                    add_triggered = true;
                }
                if theme::primary_icon_button(ui, theme::Icon::Plus, "新增组别").clicked() {
                    add_triggered = true;
                }
            });
            super::modal_footer_separator(ui);
            egui::containers::Sides::new()
                .height(28.0)
                .shrink_left()
                .show(
                    ui,
                    |left_ui| {
                        left_ui.label(
                            egui::RichText::new("连续添加或改名后点「完成」关闭")
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text_soft()),
                        );
                    },
                    |right_ui| {
                        if !super::modal_click_guarded(right_ui)
                            && right_ui.button("完成").clicked()
                        {
                            close_clicked = true;
                        }
                    },
                );
        },
    );

    if close_clicked || (dismissed && !add_triggered) {
        tab.modal_error = None;
        return None;
    }
    if let Some(index) = delete {
        tab.modal_error = None;
        return Some(Modal::ConfirmDelete {
            target: DeleteTarget::WeeklyGroup { index },
            return_to: Some(Box::new(Modal::WeeklyGroup {
                editing: None,
                name,
            })),
        });
    }
    if let Some(task_id) = restore_task_id {
        match apply_and_save_weekly(store, tab, "恢复归档周任务", |doc| {
            Ok(set_week_task_archived(doc, &task_id, false))
        }) {
            Ok(true) => {
                tab.modal_error = None;
                state.ok("已恢复周任务");
            }
            Ok(false) => {}
            Err(message) => tab.modal_error = Some(message),
        }
        return Some(Modal::WeeklyGroup { editing, name });
    }
    if let Some((group_id, new_name)) = rename_request {
        match apply_and_save_weekly(store, tab, "重命名组别", |doc| {
            apply_group_save(doc, Some(0), &new_name, Some(&group_id))?;
            Ok(true)
        }) {
            Ok(_) => {
                tab.modal_error = None;
                ctx.data_mut(|d| {
                    d.insert_temp(
                        egui::Id::unique(("week_group_row_draft", ms_id, group_id.as_str())),
                        new_name.clone(),
                    );
                });
                state.ok("已保存组别改名");
            }
            Err(message) => tab.modal_error = Some(message),
        }
        return Some(Modal::WeeklyGroup { editing, name });
    }
    if let Some((group_id, delta)) = move_request {
        match apply_and_save_weekly(store, tab, "调整组别顺序", |doc| {
            apply_group_move(doc, &group_id, delta)
        }) {
            Ok(true) => {
                tab.modal_error = None;
                state.ok("已更新组别顺序");
            }
            Ok(false) => {}
            Err(message) => tab.modal_error = Some(message),
        }
        return Some(Modal::WeeklyGroup { editing, name });
    }
    if add_triggered {
        match apply_and_save_weekly(store, tab, "新增组别", |doc| {
            apply_group_save(doc, None, &name, None)?;
            Ok(true)
        }) {
            Ok(true) => {
                name.clear();
                editing = None;
                tab.modal_error = None;
                ctx.data_mut(|d| d.insert_temp(focus_add_key, true));
                state.ok("已新增组别，可继续添加下一个");
            }
            Ok(false) => {}
            Err(message) => tab.modal_error = Some(message),
        }
        return Some(Modal::WeeklyGroup { editing, name });
    }
    Some(Modal::WeeklyGroup { editing, name })
}

#[derive(Clone, PartialEq, Eq)]
struct WeekTaskDraftSnapshot {
    task: WeekTask,
    week: String,
    plan: String,
    exec: String,
    next_plan: String,
    status: WeekStatus,
}

fn week_task_draft_is_dirty(
    draft: &WeekTaskDraftSnapshot,
    baseline: &WeekTaskDraftSnapshot,
    pending_owner_input: &str,
) -> bool {
    draft != baseline || !pending_owner_input.trim().is_empty()
}

pub(crate) fn add_owner_names_to_task(task: &mut WeekTask, raw_input: &str) -> usize {
    let names = clean_owner_list(&[raw_input.to_string()]);
    let mut added = 0usize;
    for name in names {
        if !task.owners.iter().any(|existing| existing.trim() == name) {
            task.owners.push(name);
            added += 1;
        }
    }
    added
}

#[allow(clippy::too_many_arguments)]
fn make_task_modal_draft(
    editing: Option<usize>,
    task: WeekTask,
    week: String,
    plan: String,
    exec: String,
    next_plan: String,
    status: WeekStatus,
) -> Modal {
    Modal::WeekTask {
        editing,
        task,
        week,
        plan,
        exec,
        next_plan,
        status,
    }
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
    let ms_id = tab.manuscript_id;
    let pass_nr = ctx.cumulative_pass_nr();
    let session_key = egui::Id::unique(("week_task_modal_session", ms_id));
    let baseline_key = egui::Id::unique(("week_task_modal_baseline", ms_id));
    let owner_input_key = egui::Id::unique(("week_task_owner_input", ms_id));

    let incoming_snapshot = WeekTaskDraftSnapshot {
        task: task.clone(),
        week: week.clone(),
        plan: plan.clone(),
        exec: exec.clone(),
        next_plan: next_plan.clone(),
        status,
    };
    let mut discard_confirm = false;
    let baseline = match ctx.data(|d| d.get_temp::<(u64, WeekTaskDraftSnapshot)>(baseline_key)) {
        Some((last_pass, snap)) if last_pass + 1 == pass_nr || last_pass == pass_nr => {
            discard_confirm = ctx
                .data(|d| d.get_temp::<bool>(session_key))
                .unwrap_or(false);
            snap
        }
        _ => {
            ctx.data_mut(|d| {
                d.insert_temp(owner_input_key, String::new());
                d.insert_temp(session_key, false);
            });
            incoming_snapshot.clone()
        }
    };
    let mut owner_input: String = ctx
        .data(|d| d.get_temp::<String>(owner_input_key))
        .unwrap_or_default();

    let groups: Vec<(String, String)> = match &tab.doc {
        LoadedDoc::Weekly(doc) => doc
            .groups
            .iter()
            .map(|g| (g.id.clone(), g.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let norm_week = week::normalize_week_start(&week);
    let is_cur_view_week = norm_week == week::normalize_week_start(&tab.week);
    let modal_title = if editing.is_some() {
        if is_cur_view_week {
            "编辑任务与本周填报".to_string()
        } else {
            format!("编辑任务与{}填报", weekly_week_label(&norm_week))
        }
    } else {
        "新建任务".to_string()
    };

    let result: Option<Modal> = (|| {
        let mut delete = false;
        let mut remove_owner: Option<usize> = None;
        let mut save_clicked = false;
        let mut cancel_clicked = false;
        let mut discard_close = false;
        let mut continue_edit = false;

        let (_, dismissed) = floating_modal(
            ctx,
            egui::Id::unique(("week_task_modal", ms_id)),
            &modal_title,
            780.0,
            |ui| {
                let top_w = ui.available_width();
                let single_row_top = top_w >= 620.0;
                let top_h = if single_row_top { 34.0 } else { 64.0 };
                let (top_rect, _) =
                    ui.allocate_exact_size(egui::vec2(top_w, top_h), egui::Sense::hover());
                let mut tui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(top_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                tui.set_clip_rect(top_rect.intersect(ui.clip_rect()));

                let draw_week_fields = |ui: &mut egui::Ui, week: &mut String, with_label: bool| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.label(egui::RichText::new("填报周次").color(theme::text()));
                    let w_resp = ui.add(
                        egui::TextEdit::singleline(week)
                            .hint_text("YYYY-MM-DD")
                            .desired_width(106.0),
                    );
                    w_resp.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::accesskit::Role::TextInput,
                            true,
                            "填报周次日期",
                        )
                    });
                    if week::parse_date(week.trim()).is_some() {
                        if with_label {
                            let wl = ui.add(
                                egui::Label::new(
                                    egui::RichText::new(weekly_week_label(week.trim()))
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text()),
                                )
                                .wrap_mode(egui::TextWrapMode::Truncate),
                            );
                            wl.on_hover_text(weekly_week_full_label(week.trim()));
                        }
                    } else {
                        ui.label(
                            egui::RichText::new("日期无效（YYYY-MM-DD）")
                                .size(theme::font_sizes::SMALL)
                                .color(theme::warn()),
                        );
                    }
                };
                let draw_status_fields = |ui: &mut egui::Ui, status: &mut WeekStatus| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.label(egui::RichText::new("状态").color(theme::text()));
                    for option in [
                        WeekStatus::Normal,
                        WeekStatus::Watch,
                        WeekStatus::Lag,
                        WeekStatus::None,
                    ] {
                        ui.radio_value(
                            status,
                            option,
                            egui::RichText::new(option.short_label()).color(theme::text()),
                        )
                        .on_hover_text(option.label());
                    }
                };
                if single_row_top {
                    tui.horizontal(|ui| {
                        draw_week_fields(ui, &mut week, true);
                        ui.add_space(8.0);
                        draw_status_fields(ui, &mut status);
                    });
                } else {
                    tui.horizontal(|ui| draw_week_fields(ui, &mut week, true));
                    tui.horizontal(|ui| draw_status_fields(ui, &mut status));
                }
                ui.add_space(4.0);

                let body_height = modal_body_height(ctx, 420.0)
                    .min((ctx.content_rect().height() - 244.0).max(96.0));
                let sa = egui::ScrollArea::vertical()
                    .id_salt("week_task_modal_scroll")
                    .scroll([false, true])
                    .auto_shrink([false, true])
                    .max_height(body_height)
                    .show(ui, |ui| {
                        let body_w = ui.available_width();
                        ui.set_width(body_w);
                        ui.spacing_mut().item_spacing.y = 5.0;

                        let label_w = 58.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.spacing_mut().interact_size.y = 28.0;
                            ui.label(egui::RichText::new("任务名称").color(theme::text()));
                            let name_resp = ui.add(
                                egui::TextEdit::singleline(&mut task.name)
                                    .hint_text("输入任务名称（必填）")
                                    .desired_width((body_w - label_w - 14.0).max(120.0)),
                            );
                            name_resp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::accesskit::Role::TextInput,
                                    true,
                                    "任务名称",
                                )
                            });
                        });

                        if body_w >= 620.0 {
                            let group_w = 156.0;
                            let code_w = 96.0;
                            let source_w = (body_w - group_w - code_w - 152.0).max(110.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.spacing_mut().interact_size.y = 28.0;
                                ui.label(egui::RichText::new("组别").color(theme::text_soft()));
                                group_combo(ui, &groups, &mut task.group_id, group_w, ms_id);
                                ui.add_space(4.0);
                                ui.label(egui::RichText::new("编号").color(theme::text_soft()));
                                ui.add(
                                    egui::TextEdit::singleline(&mut task.code)
                                        .desired_width(code_w),
                                );
                                ui.label(egui::RichText::new("来源").color(theme::text_soft()));
                                ui.add(
                                    egui::TextEdit::singleline(&mut task.source)
                                        .hint_text("任务来源")
                                        .desired_width(source_w),
                                );
                            });
                        } else {
                            let half_combo = ((body_w - 110.0) / 2.0).clamp(100.0, 220.0);
                            let code_w = (body_w - half_combo - 64.0).max(72.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.spacing_mut().interact_size.y = 28.0;
                                ui.label(egui::RichText::new("组别").color(theme::text_soft()));
                                group_combo(ui, &groups, &mut task.group_id, half_combo, ms_id);
                                ui.label(egui::RichText::new("编号").color(theme::text_soft()));
                                ui.add(
                                    egui::TextEdit::singleline(&mut task.code)
                                        .desired_width(code_w),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.spacing_mut().interact_size.y = 28.0;
                                ui.label(egui::RichText::new("来源").color(theme::text_soft()));
                                ui.add(
                                    egui::TextEdit::singleline(&mut task.source)
                                        .hint_text("任务来源")
                                        .desired_width((body_w - 44.0).max(120.0)),
                                );
                            });
                        }

                        ui.label(
                            egui::RichText::new(
                                "负责人（可多个；输入或粘贴姓名，顿号分隔可一次添加多人）",
                            )
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                        );
                        if !task.owners.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                for (index, owner) in task.owners.iter().enumerate() {
                                    if ui
                                        .add(theme::removable_tag_button(owner, false))
                                        .on_hover_text(format!("{owner}（点击移除该负责人）"))
                                        .clicked()
                                    {
                                        remove_owner = Some(index);
                                    }
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.spacing_mut().interact_size.y = TOOL_H;
                            let row_avail = ui.available_width();
                            let o_resp = ui.add(
                                egui::TextEdit::singleline(&mut owner_input)
                                    .hint_text("输入或粘贴姓名，回车添加多人")
                                    .desired_width((row_avail - 112.0).max(120.0)),
                            );
                            o_resp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::accesskit::Role::TextInput,
                                    true,
                                    "添加负责人姓名",
                                )
                            });
                            let add_owner =
                                ui.add(theme::icon_text_button(theme::Icon::Plus, "添加负责人"));
                            let owner_enter = o_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if (add_owner.clicked() || owner_enter)
                                && !owner_input.trim().is_empty()
                            {
                                add_owner_names_to_task(&mut task, &owner_input);
                                owner_input.clear();
                                o_resp.request_focus();
                            }
                        });
                        ui.add_space(4.0);

                        let area5_h = super::fixed_text_area_metrics(ui, 5).1;
                        let label_slot_h =
                            ui.text_style_height(&egui::TextStyle::Body).max(16.0) + 6.0;
                        if body_w >= 760.0 {
                            let gap = 12.0;
                            let col_w = ((body_w - gap * 2.0) / 3.0).floor().max(80.0);
                            let block_h = label_slot_h + area5_h;
                            let (block_rect, _) = ui.allocate_exact_size(
                                egui::vec2(body_w, block_h),
                                egui::Sense::hover(),
                            );
                            for (col, (label_text, buf, salt, hint)) in [
                                (
                                    "本周计划（任务要求）",
                                    &mut plan,
                                    0usize,
                                    "填写本周计划要点",
                                ),
                                ("本周情况", &mut exec, 1usize, "填写本周推进与完成情况"),
                                (
                                    "下周计划（同步到下一周，留空不改写）",
                                    &mut next_plan,
                                    2usize,
                                    "留空保存不会覆盖下一周已有计划",
                                ),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                let col_rect = egui::Rect::from_min_size(
                                    egui::pos2(
                                        block_rect.left() + col as f32 * (col_w + gap),
                                        block_rect.top(),
                                    ),
                                    egui::vec2(col_w, block_h),
                                );
                                let mut cui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(col_rect)
                                        .layout(egui::Layout::top_down(egui::Align::Min)),
                                );
                                cui.set_clip_rect(col_rect.intersect(ui.clip_rect()));
                                cui.spacing_mut().item_spacing.y = 4.0;
                                cui.add(
                                    egui::Label::new(
                                        egui::RichText::new(label_text)
                                            .size(theme::font_sizes::SMALL)
                                            .color(theme::text()),
                                    )
                                    .wrap_mode(egui::TextWrapMode::Truncate),
                                );
                                fixed_text_area(
                                    &mut cui,
                                    ("week_modal_area", ms_id, salt),
                                    5,
                                    col_w,
                                    buf,
                                    hint,
                                );
                            }
                        } else {
                            let gap = 10.0;
                            let col_w = ((body_w - gap) / 2.0).floor().max(80.0);
                            let block_h = label_slot_h + area5_h;
                            let (block_rect, _) = ui.allocate_exact_size(
                                egui::vec2(body_w, block_h),
                                egui::Sense::hover(),
                            );
                            for (col, (label_text, buf, salt, hint)) in [
                                ("本周情况", &mut exec, 1usize, "填写本周推进与完成情况"),
                                (
                                    "下周计划（同步到下一周，留空不改写）",
                                    &mut next_plan,
                                    2usize,
                                    "留空保存不会覆盖下一周已有计划",
                                ),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                let col_rect = egui::Rect::from_min_size(
                                    egui::pos2(
                                        block_rect.left() + col as f32 * (col_w + gap),
                                        block_rect.top(),
                                    ),
                                    egui::vec2(col_w, block_h),
                                );
                                let mut cui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(col_rect)
                                        .layout(egui::Layout::top_down(egui::Align::Min)),
                                );
                                cui.set_clip_rect(col_rect.intersect(ui.clip_rect()));
                                cui.spacing_mut().item_spacing.y = 4.0;
                                cui.add(
                                    egui::Label::new(
                                        egui::RichText::new(label_text)
                                            .size(theme::font_sizes::SMALL)
                                            .color(theme::text()),
                                    )
                                    .wrap_mode(egui::TextWrapMode::Truncate),
                                );
                                fixed_text_area(
                                    &mut cui,
                                    ("week_modal_area", ms_id, salt),
                                    5,
                                    col_w,
                                    buf,
                                    hint,
                                );
                            }
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new("本周计划（任务要求）")
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text()),
                                )
                                .wrap_mode(egui::TextWrapMode::Truncate),
                            );
                            fixed_text_area(
                                ui,
                                ("week_modal_area", ms_id, 0usize),
                                3,
                                body_w,
                                &mut plan,
                                "本周任务要求（需要调整时填写）",
                            );
                        }
                    });
                ui.painter().line_segment(
                    [
                        egui::pos2(sa.inner_rect.left(), sa.inner_rect.bottom()),
                        egui::pos2(sa.inner_rect.right(), sa.inner_rect.bottom()),
                    ],
                    egui::Stroke::new(1.0, theme::border_strong()),
                );
                ui.add_space(8.0);

                let ready = !super::modal_click_guarded(ui);
                if discard_confirm {
                    let (banner, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 40.0),
                        egui::Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(banner, theme::chrome_radius(5), theme::warn_soft());
                    theme::Icon::TriangleAlert
                        .image_sized(14.0)
                        .tint(theme::warn())
                        .paint_at(
                            ui,
                            egui::Rect::from_center_size(
                                egui::pos2(banner.left() + 14.0, banner.center().y),
                                egui::vec2(14.0, 14.0),
                            ),
                        );
                    ui.painter().text(
                        egui::pos2(banner.left() + 26.0, banner.center().y),
                        egui::Align2::LEFT_CENTER,
                        "有未保存的修改。放弃后本次修改不会写入台账。",
                        egui::FontId::proportional(theme::font_sizes::SMALL),
                        theme::text(),
                    );
                    super::modal_footer_separator(ui);
                    let (btn_rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 32.0),
                        egui::Sense::hover(),
                    );
                    let mut fui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(btn_rect)
                            .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    );
                    fui.spacing_mut().item_spacing.x = 8.0;
                    if theme::primary_icon_button_enabled(
                        &mut fui,
                        ready,
                        theme::Icon::Edit,
                        "继续编辑",
                    )
                    .clicked()
                    {
                        continue_edit = true;
                    }
                    if fui
                        .add_enabled(
                            ready,
                            egui::Button::new(
                                egui::RichText::new("放弃修改并关闭").color(theme::danger()),
                            )
                            .min_size(egui::vec2(116.0, 28.0)),
                        )
                        .clicked()
                    {
                        discard_close = true;
                    }
                } else {
                    if tab
                        .modal_error
                        .as_deref()
                        .is_some_and(|e| !e.trim().is_empty())
                    {
                        super::modal_error_slot(ui, tab.modal_error.as_deref());
                    } else {
                        let (slot, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 40.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().text(
                            egui::pos2(slot.left() + 2.0, slot.top() + 11.0),
                            egui::Align2::LEFT_CENTER,
                            "Ctrl+Enter 保存 · Esc 关闭 · 负责人可粘贴顿号分隔一次添加多人",
                            egui::FontId::proportional(theme::font_sizes::SMALL),
                            theme::text_soft(),
                        );
                    }
                    super::modal_footer_separator(ui);
                    let (btn_rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 32.0),
                        egui::Sense::hover(),
                    );
                    let mut fui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(btn_rect)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    );
                    fui.spacing_mut().item_spacing.x = 8.0;
                    if editing.is_some() {
                        let del_btn = egui::Button::image_and_text(
                            theme::Icon::Trash.image().tint(theme::danger()),
                            egui::RichText::new("删除任务…").color(theme::danger()),
                        )
                        .corner_radius(theme::chrome_radius(6))
                        .min_size(egui::vec2(92.0, 28.0));
                        let del_resp = fui.add_enabled(ready, del_btn);
                        del_resp.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                "删除这个任务（连同所有周的填报）",
                            )
                        });
                        if del_resp
                            .on_hover_text("删除此任务及其所有周填报（删除前会再次确认）")
                            .clicked()
                        {
                            delete = true;
                        }
                    }
                    fui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let ctrl_save = ui.ctx().data(|d| {
                            d.get_temp::<bool>(super::modal_ctrl_save_id())
                                .unwrap_or(false)
                        });
                        if theme::primary_icon_button_enabled(ui, ready, theme::Icon::Save, "保存")
                            .on_hover_text("保存（Ctrl+Enter）")
                            .clicked()
                            || (ready && ctrl_save)
                        {
                            save_clicked = true;
                        }
                        if ui
                            .add_enabled(
                                ready,
                                egui::Button::new("取消").min_size(egui::vec2(56.0, 28.0)),
                            )
                            .clicked()
                        {
                            cancel_clicked = true;
                        }
                    });
                }
            },
        );

        if let Some(index) = remove_owner
            && index < task.owners.len()
        {
            task.owners.remove(index);
        }

        let mut close_now = false;
        if continue_edit {
            discard_confirm = false;
        } else if discard_close {
            tab.modal_error = None;
            owner_input.clear();
            close_now = true;
        } else if delete {
            if let Some(index) = editing {
                tab.modal_error = None;
                discard_confirm = false;
                return Some(Modal::ConfirmDelete {
                    target: DeleteTarget::WeeklyTask { index },
                    return_to: Some(Box::new(make_task_modal_draft(
                        editing,
                        task.clone(),
                        week.clone(),
                        plan.clone(),
                        exec.clone(),
                        next_plan.clone(),
                        status,
                    ))),
                });
            }
            close_now = true;
        } else if dismissed || cancel_clicked {
            if discard_confirm {
                discard_confirm = false;
            } else {
                let snapshot = WeekTaskDraftSnapshot {
                    task: task.clone(),
                    week: week.clone(),
                    plan: plan.clone(),
                    exec: exec.clone(),
                    next_plan: next_plan.clone(),
                    status,
                };
                if week_task_draft_is_dirty(&snapshot, &baseline, &owner_input) {
                    discard_confirm = true;
                } else {
                    tab.modal_error = None;
                    owner_input.clear();
                    close_now = true;
                }
            }
        } else if save_clicked {
            if !owner_input.trim().is_empty() {
                add_owner_names_to_task(&mut task, &owner_input);
                owner_input.clear();
            }
            match apply_and_save_weekly(store, tab, "保存周任务", |doc| {
                apply_week_task_save(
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
                )?;
                Ok(true)
            }) {
                Ok(_) => {
                    tab.modal_error = None;
                    discard_confirm = false;
                    state.ok("已保存周任务");
                    close_now = true;
                }
                Err(message) => {
                    tab.modal_error = Some(message);
                }
            }
        }

        if close_now {
            None
        } else {
            Some(make_task_modal_draft(
                editing, task, week, plan, exec, next_plan, status,
            ))
        }
    })();

    ctx.data_mut(|d| {
        d.insert_temp(session_key, discard_confirm);
        d.insert_temp(baseline_key, (pass_nr, baseline.clone()));
        let stored_input = if result.is_some() {
            owner_input.clone()
        } else {
            String::new()
        };
        d.insert_temp(owner_input_key, stored_input);
    });
    result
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
                ui.close();
            }
            for (id, name) in groups {
                if selected_label(ui, group_id.as_str() == id.as_str(), name).clicked() {
                    *group_id = id.clone();
                    ui.close();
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
    fn all_groups_default_tab_and_specific_group_scope_behavior() {
        let doc = rich_fixture();
        let tab = PlanTab::new(
            crate::work_plan::DocKind::Weekly,
            1,
            LoadedDoc::Weekly(Box::new(doc.clone())),
            false,
        );
        assert_eq!(
            tab.week_group_tab, 0,
            "新打开计划页默认选中「全部」页签下标 0"
        );
        assert!(tab.weekly_filter.group_id.is_empty());

        let tabs = weekly_group_tabs(&doc);
        assert_eq!(tabs[0].0, ALL_GROUP_KEY);
        assert_eq!(tabs[0].1, "全部");
        assert_eq!(
            tabs[0].2, 5,
            "「全部」计数为全部未归档任务数（不含归档 t_arch）"
        );
        assert_eq!(group_tab_filter_key_opt(ALL_GROUP_KEY), None);

        let all_key = group_tab_filter_key_opt(&tabs[0].0);
        let all_filter = effective_weekly_filter(
            &doc,
            WeeklyView::Week,
            all_key.as_deref(),
            &WeeklyFilter::default(),
            "",
            None,
        );
        assert_eq!(
            ids_for_filter(&doc, &all_filter, WEEK_NOW),
            BTreeSet::from([
                "t_a1".to_string(),
                "t_a2".to_string(),
                "t_long".to_string(),
                "t_ungrp".to_string(),
                "t_ungrp2".to_string(),
            ])
        );
        let sentinel_direct = effective_weekly_filter(
            &doc,
            WeeklyView::Week,
            Some(ALL_GROUP_KEY),
            &WeeklyFilter::default(),
            "",
            None,
        );
        assert!(sentinel_direct.group_id.is_empty() && sentinel_direct.group.is_empty());

        let jx_idx = tabs.iter().position(|(id, _, _)| id == "g_jx").unwrap();
        let jx_key = group_tab_filter_key_opt(&tabs[jx_idx].0);
        let jx_filter = effective_weekly_filter(
            &doc,
            WeeklyView::Week,
            jx_key.as_deref(),
            &WeeklyFilter::default(),
            "",
            None,
        );
        assert_eq!(
            ids_for_filter(&doc, &jx_filter, WEEK_NOW),
            BTreeSet::from(["t_a1".to_string(), "t_a2".to_string()])
        );
    }

    #[test]
    fn group_selection_survives_week_view_switches() {
        let doc = rich_fixture();
        let tabs = weekly_group_tabs(&doc);
        assert_eq!(tabs[0].0, ALL_GROUP_KEY);
        assert_eq!(tabs[1].1, "教学");
        assert_eq!(tabs[2].1, "教学运行");
        let mut group_tab = 2;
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
        assert_eq!(group_tab, 1);
        assert!(filter.group.is_empty());

        group_tab = 0;
        sync_weekly_group_filter(
            WeeklyView::Week,
            WeeklyView::Timeline,
            &tabs,
            &mut group_tab,
            &mut filter,
        );
        assert!(filter.group.is_empty());

        group_tab = 2;
        filter.group.clear();
        sync_weekly_group_filter(
            WeeklyView::Timeline,
            WeeklyView::Matrix,
            &tabs,
            &mut group_tab,
            &mut filter,
        );
        assert_eq!(group_tab, 0, "Timeline 全部组别切回 tab 视图应落到「全部」");
        assert!(filter.group.is_empty());

        group_tab = 1;
        sync_weekly_group_filter(
            WeeklyView::Week,
            WeeklyView::Timeline,
            &tabs,
            &mut group_tab,
            &mut filter,
        );
        assert_eq!(filter.group, "教学");
        filter.group.clear();
        sync_weekly_group_filter(
            WeeklyView::Timeline,
            WeeklyView::Week,
            &tabs,
            &mut group_tab,
            &mut filter,
        );
        assert_eq!(group_tab, 0);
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

    fn doc_bench_harness(
        doc: WeeklyDoc,
        size: egui::Vec2,
    ) -> egui_kittest::Harness<'static, WeekBench> {
        let mut store = Store::open(":memory:").expect("内存工作计划库");
        let ms_id = store.import_weekly(doc).expect("导入周报").manuscript_id;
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
        harness.set_size(size);
        harness.run();
        harness
    }

    fn weekly_harness_sized(size: egui::Vec2) -> egui_kittest::Harness<'static, WeekBench> {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/周报表测试样例.xlsx"
        ))
        .expect("周报样表");
        let imported = xlsx::parse_import(&bytes).expect("解析样表").doc;
        let doc = match imported {
            crate::work_plan::ImportedDoc::Weekly(doc) => *doc,
            _ => panic!("样表应是周报"),
        };
        doc_bench_harness(doc, size)
    }

    fn weekly_harness() -> egui_kittest::Harness<'static, WeekBench> {
        weekly_harness_sized(egui::vec2(1280.0, 900.0))
    }

    fn rich_fixture_harness(size: egui::Vec2) -> egui_kittest::Harness<'static, WeekBench> {
        let mut h = doc_bench_harness(rich_fixture(), size);
        with_tab(&mut h, |t| {
            t.week = WEEK_NOW.to_string();
        });
        h.run();
        h.run();
        h
    }

    fn stored_weekly_doc(h: &egui_kittest::Harness<'_, WeekBench>) -> WeeklyDoc {
        match h.state().store.open_plan(h.state().ms_id).unwrap() {
            crate::work_plan::PlanDoc::Weekly(doc) => doc,
            _ => panic!("应为周报"),
        }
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
                && node.label().is_some_and(|l| l == "全部负责人")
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
        h.get_by_label("编辑本周填报…").click();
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
        assert!(h.query_by_label("编辑本周填报…").is_none());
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

        with_tab(&mut h, |t| {
            t.owner_selected = Some(crate::work_plan::owner_identity_key("状态专员3"));
            t.weekly_filter.source = "测试来源".into();
            t.weekly_filter.owner = "负责人文本筛选".into();
            t.week_status_filter = WeekStatus::Lag.label().to_string();
        });
        h.run();
        h.run();
        assert!(
            h.query_by_label("按责任人查看任务分布").is_none(),
            "当前处于个人页签而非全员视图"
        );
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::TextInput, "责任人")
                .is_some(),
            "Owner 视图不得隐藏责任人筛选输入框"
        );
        assert!(find_text_center(h.output().shapes.as_slice(), "状态筛选").is_some());
        assert!(
            h.query_by_label("全部状态").is_none(),
            "周筛选栏不再放重复状态下拉"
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

    #[test]
    fn all_groups_default_view_renders_multi_group_tasks_and_group_tab_narrows() {
        let mut h = rich_fixture_harness(egui::vec2(1280.0, 900.0));
        assert_eq!(
            with_tab(&mut h, |t| t.week_group_tab),
            0,
            "默认页签应为下标 0 的「全部」"
        );
        let shapes = h.output().shapes.clone();
        assert!(
            find_text_center(&shapes, "全部  5").is_some(),
            "显示「全部」组签徽标"
        );
        assert!(
            find_text_center(&shapes, "教学组甲任务").is_some(),
            "「全部」下显示教学组任务"
        );
        assert!(
            find_text_center(&shapes, "教学运行组任务").is_some(),
            "「全部」下同时显示教学运行组任务（跨组可见）"
        );
        assert!(
            find_text_center(&shapes, "未分组无人任务").is_some(),
            "「全部」下显示未分组任务"
        );
        assert!(
            h.query_by_label("全部状态").is_none(),
            "筛选条不再重复放状态下拉"
        );
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Button, "状态筛选：节点滞后/未完成")
                .is_some(),
            "状态筛选胶囊仍在"
        );

        h.get_by_label("教学  2").click();
        h.run();
        h.run();
        let shapes = h.output().shapes.clone();
        assert!(find_text_center(&shapes, "教学组甲任务").is_some());
        assert!(
            find_text_center(&shapes, "教学运行组任务").is_none(),
            "选具体组后不再显示其它组任务"
        );
        assert!(find_text_center(&shapes, "未分组无人任务").is_none());

        h.get_by_label("全部  5").click();
        h.run();
        h.run();
        assert!(find_text_center(h.output().shapes.as_slice(), "教学运行组任务").is_some());
    }

    #[test]
    fn inline_edit_pure_preserves_other_fields_and_rejects_unknown_task() {
        let mut doc = rich_fixture();
        {
            let next = doc.entry_mut("t_a1", "2026-11-09");
            next.exec = "下周既有执行内容".into();
            next.status = WeekStatus::Watch;
        }

        let changed = apply_inline_weekly_edit(
            &mut doc,
            "t_a1",
            WeeklyTextField::Exec,
            WEEK_NOW,
            "  新填写本周情况  ",
        )
        .unwrap();
        assert!(changed);
        let cur = doc.entry("t_a1", WEEK_NOW).unwrap();
        assert_eq!(cur.exec, "新填写本周情况");
        assert_eq!(cur.plan, "编制秋季课表方案", "改 Exec 不动同周 plan");
        assert_eq!(cur.status, WeekStatus::Normal, "改 Exec 不动同周 status");
        let next = doc.entry("t_a1", "2026-11-09").unwrap();
        assert_eq!(next.plan, "下月验收节点安排");
        assert_eq!(next.exec, "下周既有执行内容");

        let changed_next = apply_inline_weekly_edit(
            &mut doc,
            "t_a1",
            WeeklyTextField::NextPlan,
            WEEK_NOW,
            "新下周计划文本",
        )
        .unwrap();
        assert!(changed_next);
        let next = doc.entry("t_a1", "2026-11-09").unwrap();
        assert_eq!(next.plan, "新下周计划文本", "NextPlan 写入 week+7 的 plan");
        assert_eq!(next.exec, "下周既有执行内容", "NextPlan 不动下一周 exec");
        assert_eq!(next.status, WeekStatus::Watch, "NextPlan 不动下一周 status");
        assert_eq!(doc.entry("t_a1", WEEK_NOW).unwrap().exec, "新填写本周情况");

        let before = doc.clone();
        assert!(
            !apply_inline_weekly_edit(
                &mut doc,
                "t_a1",
                WeeklyTextField::Plan,
                WEEK_NOW,
                "编制秋季课表方案"
            )
            .unwrap(),
            "同值提交返回 Ok(false) 不产生变化"
        );
        assert_eq!(doc, before);

        let snapshot = doc.clone();
        assert!(
            apply_inline_weekly_edit(&mut doc, "ghost-task", WeeklyTextField::Exec, WEEK_NOW, "x")
                .is_err()
        );
        assert_eq!(doc, snapshot, "未知任务返回 Err 且不改 doc");
        assert!(
            apply_inline_weekly_edit(&mut doc, "t_a1", WeeklyTextField::Exec, "bad-date", "x")
                .is_err()
        );
        assert_eq!(doc, snapshot);
    }

    #[test]
    fn fit_whole_rows_height_snaps_to_whole_row_boundaries() {
        let rows = [40.0, 30.0, 50.0];
        assert_eq!(fit_whole_rows_height(&rows, 54.0, 130.0), 124.0);
        assert_eq!(fit_whole_rows_height(&rows, 54.0, 400.0), 174.0);
        assert_eq!(fit_whole_rows_height(&rows, 54.0, 80.0), 80.0);
        assert!(fit_whole_rows_height(&[], 54.0, 130.0) <= 130.0);
    }

    #[test]
    fn inline_next_target_moves_down_and_right_as_specified() {
        let ids = vec!["t1".to_string(), "t2".to_string(), "t3".to_string()];
        assert_eq!(
            inline_next_target(&ids, "t1", WeeklyTextField::Plan, InlineNav::Down),
            Some(("t2".to_string(), WeeklyTextField::Plan))
        );
        assert_eq!(
            inline_next_target(&ids, "t1", WeeklyTextField::Plan, InlineNav::Right),
            Some(("t1".to_string(), WeeklyTextField::Exec))
        );
        assert_eq!(
            inline_next_target(&ids, "t1", WeeklyTextField::NextPlan, InlineNav::Right),
            Some(("t2".to_string(), WeeklyTextField::Plan))
        );
        assert_eq!(
            inline_next_target(&ids, "t2", WeeklyTextField::Plan, InlineNav::Left),
            Some(("t1".to_string(), WeeklyTextField::NextPlan))
        );
        assert_eq!(
            inline_next_target(&ids, "t3", WeeklyTextField::Exec, InlineNav::Down),
            None
        );
        assert_eq!(
            inline_next_target(&ids, "t1", WeeklyTextField::Plan, InlineNav::Left),
            None
        );
    }

    #[test]
    fn week_task_save_empty_next_plan_preserves_next_week_and_nonempty_updates_plan_only() {
        let mut doc = rich_fixture();
        {
            let next = doc.entry_mut("t_a1", "2026-11-09");
            next.exec = "下周执行保留".into();
            next.status = WeekStatus::Lag;
        }
        let draft = doc.tasks.iter().find(|t| t.id == "t_a1").unwrap().clone();

        apply_week_task_save(
            &mut doc,
            Some(0),
            &draft,
            WEEK_NOW,
            "本周计划新",
            "本周情况新",
            "",
            WeekStatus::Normal,
            Some("t_a1"),
        )
        .unwrap();
        let next = doc.entry("t_a1", "2026-11-09").unwrap();
        assert_eq!(
            next.plan, "下月验收节点安排",
            "空 next_plan 不得覆盖下一周原计划"
        );
        assert_eq!(next.exec, "下周执行保留");
        assert_eq!(next.status, WeekStatus::Lag);
        assert_eq!(doc.entry("t_a1", WEEK_NOW).unwrap().plan, "本周计划新");

        apply_week_task_save(
            &mut doc,
            Some(0),
            &draft,
            WEEK_NOW,
            "本周计划新",
            "本周情况新",
            "填写后的下周计划",
            WeekStatus::Normal,
            Some("t_a1"),
        )
        .unwrap();
        let next = doc.entry("t_a1", "2026-11-09").unwrap();
        assert_eq!(
            next.plan, "填写后的下周计划",
            "非空 next_plan 更新下一周 plan"
        );
        assert_eq!(next.exec, "下周执行保留", "非空 next_plan 也不动下周 exec");
        assert_eq!(
            next.status,
            WeekStatus::Lag,
            "非空 next_plan 也不动下周 status"
        );
    }

    #[test]
    fn status_quick_change_and_undo_roundtrip_on_memory_store() {
        let mut store = Store::open(":memory:").unwrap();
        let doc = rich_fixture();
        let ms_id = store.import_weekly(doc).unwrap().manuscript_id;
        let loaded = match store.open_plan(ms_id).unwrap() {
            crate::work_plan::PlanDoc::Weekly(d) => Box::new(d),
            _ => panic!("周报"),
        };
        let mut tab = PlanTab::new(
            crate::work_plan::DocKind::Weekly,
            ms_id,
            LoadedDoc::Weekly(loaded),
            false,
        );
        tab.reload(&store).unwrap();
        tab.week = WEEK_NOW.to_string();

        assert_eq!(
            apply_and_save_weekly(&mut store, &mut tab, "状态改为 关注", |d| {
                apply_inline_week_status(d, "t_a1", WEEK_NOW, WeekStatus::Watch)
            }),
            Ok(true)
        );
        assert_eq!(tab.undo_stack.len(), 1, "有效变更先压入一条撤销快照");
        assert_eq!(tab_entry_status(&tab, "t_a1", WEEK_NOW), WeekStatus::Watch);

        assert_eq!(
            apply_and_save_weekly(&mut store, &mut tab, "状态改为 滞后", |d| {
                apply_inline_week_status(d, "t_a1", WEEK_NOW, WeekStatus::Lag)
            }),
            Ok(true)
        );
        assert_eq!(tab.undo_stack.len(), 2);
        assert_eq!(tab_entry_status(&tab, "t_a1", WEEK_NOW), WeekStatus::Lag);
        assert_eq!(
            tab_entry_plan(&tab, "t_a1", WEEK_NOW),
            "编制秋季课表方案",
            "改状态不动本周计划"
        );

        for expected in [WeekStatus::Watch, WeekStatus::Normal] {
            assert!(crate::work_plan_ui::apply_plan_undo(&mut tab, &mut store).unwrap());
            assert_eq!(tab_entry_status(&tab, "t_a1", WEEK_NOW), expected);
        }
        assert!(tab.undo_stack.is_empty());

        let versions_before = store.versions(ms_id).unwrap().len();
        assert_eq!(
            apply_and_save_weekly(&mut store, &mut tab, "状态改为 正常", |d| {
                apply_inline_week_status(d, "t_a1", WEEK_NOW, WeekStatus::Normal)
            }),
            Ok(false)
        );
        assert_eq!(tab.undo_stack.len(), 0);
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_before);
    }

    fn tab_entry_status(tab: &PlanTab, task_id: &str, week_start: &str) -> WeekStatus {
        let LoadedDoc::Weekly(doc) = &tab.doc else {
            panic!("周报");
        };
        doc.entry(task_id, week_start)
            .map(|e| e.status)
            .unwrap_or(WeekStatus::None)
    }

    fn tab_entry_plan(tab: &PlanTab, task_id: &str, week_start: &str) -> String {
        let LoadedDoc::Weekly(doc) = &tab.doc else {
            panic!("周报");
        };
        doc.entry(task_id, week_start)
            .map(|e| e.plan.clone())
            .unwrap_or_default()
    }

    #[test]
    fn inline_edit_double_click_tab_commit_esc_cancel_and_keyboard_entry() {
        let mut h = rich_fixture_harness(egui::vec2(1280.0, 900.0));
        h.ctx
            .options_mut(|o| o.input_options.max_double_click_delay = 4.0);

        let plan_pos = find_text_center(h.output().shapes.as_slice(), "编制秋季课表方案")
            .expect("t_a1 本周计划文本在首屏");
        left_click(&mut h, plan_pos);
        left_click(&mut h, plan_pos);
        h.run();
        h.run();

        assert!(
            with_tab(&mut h, |t| {
                t.inline_edit
                    .as_ref()
                    .is_some_and(|ie| ie.task_id == "t_a1" && ie.field == WeeklyTextField::Plan)
            }),
            "双击本周计划格进入该格行内编辑，inline_edit={:?}",
            with_tab(&mut h, |t| t.inline_edit.clone())
        );

        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "行内编辑：本周计划")
            .set_text_value_accesskit("行内改计划内容ABC");
        h.run();
        h.run();
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        h.run();

        let saved = stored_weekly_doc(&h);
        let entry = saved.entry("t_a1", WEEK_NOW).unwrap();
        assert_eq!(entry.plan, "行内改计划内容ABC", "Tab 提交行内草稿到库");
        assert_eq!(entry.status, WeekStatus::Normal, "行内保存不动原 status");
        assert_eq!(entry.exec, "", "Tab 只提交旧格，不预写下一格草稿");
        assert!(
            with_tab(&mut h, |t| {
                t.inline_edit
                    .as_ref()
                    .is_some_and(|ie| ie.task_id == "t_a1" && ie.field == WeeklyTextField::Exec)
            }),
            "Tab 后行内编辑移到本周情况"
        );

        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "行内编辑：本周情况")
            .set_text_value_accesskit("这行字不应落库Esc");
        h.run();
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        h.run();
        assert!(
            with_tab(&mut h, |t| t.inline_edit.is_none()),
            "Esc 清空 inline_edit"
        );
        let after_esc = stored_weekly_doc(&h);
        assert_eq!(
            after_esc.entry("t_a1", WEEK_NOW).unwrap().exec,
            "",
            "Esc 取消后未保存草稿绝不写库"
        );
        assert_eq!(
            after_esc.entry("t_a1", WEEK_NOW).unwrap().plan,
            "行内改计划内容ABC"
        );

        assert_eq!(
            with_tab(&mut h, |t| t.selected_task.clone()),
            Some("t_a1".to_string()),
            "点击行后行选中保留"
        );
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        h.run();
        assert!(
            with_tab(&mut h, |t| {
                t.inline_edit
                    .as_ref()
                    .is_some_and(|ie| ie.task_id == "t_a1" && ie.field == WeeklyTextField::Exec)
            }),
            "Enter 在选中行进入本周情况行内编辑"
        );
        h.key_press(egui::Key::Escape);
        h.run();
        h.run();
        assert!(with_tab(&mut h, |t| t.inline_edit.is_none()));
        h.key_press(egui::Key::F2);
        h.run();
        h.run();
        assert!(
            with_tab(&mut h, |t| t.inline_edit.is_some()),
            "F2 在选中行同样进入本周情况行内编辑"
        );
    }

    #[test]
    fn status_chip_click_popup_saves_status_and_ctrl_z_undoes() {
        let mut h = rich_fixture_harness(egui::vec2(1280.0, 900.0));
        let row_y = find_text_center(h.output().shapes.as_slice(), "教学组甲任务")
            .expect("首行任务可见")
            .y;
        let chip_center = {
            let nodes: Vec<_> = h
                .query_all_by_role_and_label(egui::accesskit::Role::Button, "修改状态：正常")
                .collect();
            nodes
                .into_iter()
                .find(|n| (n.rect().center().y - row_y).abs() < 24.0)
                .map(|n| n.rect().center())
                .expect("t_a1 状态胶囊存在")
        };
        left_click(&mut h, chip_center);
        h.run();
        h.run();
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Button, "关注")
                .is_some(),
            "点击状态胶囊弹出四状态菜单"
        );
        h.get_by_role_and_label(egui::accesskit::Role::Button, "关注")
            .click();
        h.run();
        h.run();
        h.run();

        let saved = stored_weekly_doc(&h);
        assert_eq!(
            saved.entry("t_a1", WEEK_NOW).unwrap().status,
            WeekStatus::Watch,
            "状态菜单选择「关注」立即写库"
        );
        assert_eq!(
            saved.entry("t_a1", WEEK_NOW).unwrap().plan,
            "编制秋季课表方案"
        );
        assert_eq!(with_tab(&mut h, |t| t.undo_stack.len()), 1);

        h.run();
        h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::Z);
        h.run();
        h.run();
        let undone = stored_weekly_doc(&h);
        assert_eq!(
            undone.entry("t_a1", WEEK_NOW).unwrap().status,
            WeekStatus::Normal,
            "Ctrl+Z 撤销状态修改回到正常"
        );
    }

    #[test]
    fn single_week_export_blocked_when_filter_matches_zero_and_allowed_otherwise() {
        let mut h = weekly_harness();
        with_tab(&mut h, |t| {
            t.week = WEEK_NOW.to_string();
            t.weekly_filter.keyword = "绝不命中的导出关键词XYZ987".to_string();
            t.week_status_filter.clear();
        });
        h.run();
        h.run();

        h.get_by_role_and_label(egui::accesskit::Role::Button, "导出")
            .click();
        h.run();
        h.get_by_label("当前周单周表（六列）…").click();
        h.run();
        h.run();
        assert!(
            h.state().state.action.is_none(),
            "0 命中时绝不发出导出 Action"
        );
        assert!(
            h.state()
                .state
                .error
                .as_deref()
                .is_some_and(|e| e.contains("当前筛选条件下没有可导出的任务")),
            "0 命中时给出明确错误提示，实际 error={:?}",
            h.state().state.error
        );

        with_tab(&mut h, |t| t.weekly_filter.keyword.clear());
        h.state_mut().state.error = None;
        h.run();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "导出")
            .click();
        h.run();
        h.get_by_label("当前周单周表（六列）…").click();
        h.run();
        assert!(
            matches!(
                h.state().state.action,
                Some(Action::ExportSingleWeek { .. })
            ),
            "有匹配任务时正常发出 ExportSingleWeek"
        );
    }

    #[test]
    fn group_modal_consecutive_add_and_inline_rename_keep_modal_open() {
        let mut h = weekly_harness();
        let before_groups = stored_weekly_doc(&h).groups.len();
        with_tab(&mut h, |t| {
            t.modal = Some(Modal::WeeklyGroup {
                editing: None,
                name: String::new(),
            });
        });
        h.run();
        h.run();

        for i in 0..3 {
            let gname = format!("连续新增组编号{i}");
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "新组别名称")
                .click();
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "新组别名称")
                .set_text_value_accesskit(&gname);
            h.run();
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::Button, "新增组别")
                .click();
            h.run();
            h.run();
            assert!(
                matches!(
                    h.state().state.tabs.get(&h.state().ms_id).unwrap().modal,
                    Some(Modal::WeeklyGroup { .. })
                ),
                "第 {i} 次新增组别后弹窗必须保持打开"
            );
        }
        let after_add = stored_weekly_doc(&h);
        assert_eq!(
            after_add.groups.len(),
            before_groups + 3,
            "连续新增 3 组全部入库"
        );
        for i in 0..3 {
            assert!(
                after_add
                    .groups
                    .iter()
                    .any(|g| g.name == format!("连续新增组编号{i}")),
                "第 {i} 个新组已入库"
            );
        }

        let first_name = after_add.groups[0].name.clone();
        let input_label = format!("组别名称 {first_name}");
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, &input_label)
            .click();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, &input_label)
            .set_text_value_accesskit("改名后的首组XYZ");
        h.run();
        h.run();
        let save_label = format!("保存 {first_name} 改名");
        h.get_by_role_and_label(egui::accesskit::Role::Button, &save_label)
            .click();
        h.run();
        h.run();

        assert!(
            matches!(
                h.state().state.tabs.get(&h.state().ms_id).unwrap().modal,
                Some(Modal::WeeklyGroup { .. })
            ),
            "改名保存后仍留在组别管理弹窗"
        );
        let after_rename = stored_weekly_doc(&h);
        assert!(
            after_rename
                .groups
                .iter()
                .any(|g| g.name == "改名后的首组XYZ")
        );
        assert_eq!(after_rename.groups.len(), before_groups + 3);
        for i in 0..3 {
            assert!(
                after_rename
                    .groups
                    .iter()
                    .any(|g| g.name == format!("连续新增组编号{i}")),
                "改名不影响其它组"
            );
        }

        h.get_by_role_and_label(egui::accesskit::Role::Button, "完成")
            .click();
        h.run();
        h.run();
        assert!(
            h.state()
                .state
                .tabs
                .get(&h.state().ms_id)
                .unwrap()
                .modal
                .is_none(),
            "点「完成」关闭组别管理弹窗"
        );
    }

    #[test]
    fn narrow_modals_keep_status_and_footer_in_viewport_and_dirty_guard_blocks_silent_discard() {
        for (w, hgt) in [(760.0_f32, 600.0_f32), (840.0, 578.0)] {
            let mut h = weekly_harness_sized(egui::vec2(w, hgt));
            with_tab(&mut h, |t| {
                t.week = WEEK_NOW.to_string();
                t.week_group_tab = 0;
            });
            h.run();
            h.run();

            let task_btn_rect = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "任务")
                .rect();
            assert!(task_btn_rect.min.y >= 0.0 && task_btn_rect.max.y <= 175.0);
            let export_rect = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "导出")
                .rect();
            let more_rect = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "更多操作")
                .rect();
            assert!(export_rect.right() <= w + 1.0 && more_rect.right() <= w + 1.0);
            assert!(!export_rect.intersects(more_rect), "导出与更多按钮不重叠");
            assert!(!export_rect.intersects(task_btn_rect), "导出与主按钮不重叠");

            with_tab(&mut h, |t| {
                let LoadedDoc::Weekly(doc) = &t.doc else {
                    panic!("周报")
                };
                let ti = doc.tasks.iter().position(|task| !task.archived).unwrap();
                let task = &doc.tasks[ti];
                let entry = doc.entry(&task.id, WEEK_NOW).cloned().unwrap_or_default();
                let next_w = shift_week_start(WEEK_NOW, 7);
                let next_plan = doc
                    .entry(&task.id, &next_w)
                    .map(|e| e.plan.clone())
                    .unwrap_or_default();
                t.modal = Some(edit_modal(ti, task, WEEK_NOW, &entry, &next_plan));
            });
            h.run();
            h.run();

            let ms_id = h.state().ms_id;
            let modal_id = egui::Id::unique(("week_task_modal", ms_id));
            let modal_rect = h
                .ctx
                .memory(|m| m.area_rect(modal_id))
                .expect("弹窗 Area rect");
            let content_rect = h.ctx.content_rect();
            assert!(
                modal_rect.min.y >= content_rect.min.y - 1.0
                    && modal_rect.max.y <= content_rect.max.y + 1.0,
                "{w}x{hgt} 下弹窗 rect={modal_rect:?} 应位于 content_rect={content_rect:?} 内"
            );
            assert!(modal_rect.width() <= w + 1.0);
            let base_h = modal_rect.height();

            let radios: Vec<_> = h
                .query_all_by_role(egui::accesskit::Role::RadioButton)
                .filter(|n| {
                    n.rect().center().x > modal_rect.left()
                        && n.rect().center().x < modal_rect.right()
                })
                .collect();
            assert_eq!(radios.len(), 4, "弹窗显示 4 个状态单选按钮");
            for r in &radios {
                assert!(
                    r.rect().bottom() <= modal_rect.bottom() - 120.0
                        && r.rect().top() >= modal_rect.top()
                        && r.rect().bottom() <= content_rect.max.y,
                    "状态按钮必须在首屏顶部固定区可见：radio={:?} modal={modal_rect:?}",
                    r.rect()
                );
            }
            let save_rect = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "保存")
                .rect();
            assert!(
                save_rect.bottom() <= modal_rect.bottom() + 0.5
                    && save_rect.bottom() <= content_rect.max.y + 0.5,
                "保存按钮在弹窗与视口内：{save_rect:?}"
            );

            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "任务名称")
                .click();
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "任务名称")
                .set_text_value_accesskit("防丢草稿名称XYZ");
            h.run();
            h.run();
            let edited_h = h.ctx.memory(|m| m.area_rect(modal_id)).unwrap().height();
            assert!((edited_h - base_h).abs() < 1.0, "编辑文字不改变弹窗总高");

            h.key_press(egui::Key::Escape);
            h.run();
            h.run();
            assert!(
                h.query_by_label("编辑任务与本周填报").is_some(),
                "脏草稿 Esc 不直接关弹窗"
            );
            assert!(
                h.query_by_label("放弃修改并关闭").is_some(),
                "显示放弃确认横幅"
            );
            assert!(h.query_by_label("继续编辑").is_some());
            let banner_modal_h = h.ctx.memory(|m| m.area_rect(modal_id)).unwrap().height();
            assert!(
                (banner_modal_h - base_h).abs() < 1.0,
                "放弃横幅显示时弹窗总高不变：{base_h} vs {banner_modal_h}"
            );
            assert!(
                h.ctx.memory(|m| m.area_rect(modal_id)).unwrap().max.y <= content_rect.max.y + 1.0
            );

            h.get_by_label("继续编辑").click();
            h.run();
            h.run();
            assert!(h.query_by_label("放弃修改并关闭").is_none());
            assert_eq!(
                h.get_by_role_and_label(egui::accesskit::Role::TextInput, "任务名称")
                    .accesskit_node()
                    .value(),
                Some("防丢草稿名称XYZ".to_string()),
                "继续编辑后原草稿保留"
            );

            h.get_by_role_and_label(egui::accesskit::Role::Button, "取消")
                .click();
            h.run();
            h.run();
            assert!(
                h.query_by_label("编辑任务与本周填报").is_some(),
                "脏草稿取消不立即丢弃"
            );
            assert!(h.query_by_label("放弃修改并关闭").is_some());
            h.get_by_label("放弃修改并关闭").click();
            h.run();
            h.run();
            assert!(
                h.query_by_label("编辑任务与本周填报").is_none(),
                "确认放弃后关闭弹窗"
            );
            let stored = stored_weekly_doc(&h);
            assert!(
                !stored.tasks.iter().any(|t| t.name == "防丢草稿名称XYZ"),
                "放弃草稿后数据库不含未保存草稿名"
            );

            with_tab(&mut h, |t| {
                let LoadedDoc::Weekly(doc) = &t.doc else {
                    panic!("周报")
                };
                let ti = doc.tasks.iter().position(|task| !task.archived).unwrap();
                let task = &doc.tasks[ti];
                let entry = doc.entry(&task.id, WEEK_NOW).cloned().unwrap_or_default();
                let next_w = shift_week_start(WEEK_NOW, 7);
                let next_plan = doc
                    .entry(&task.id, &next_w)
                    .map(|e| e.plan.clone())
                    .unwrap_or_default();
                t.modal = Some(edit_modal(ti, task, WEEK_NOW, &entry, &next_plan));
            });
            h.run();
            h.run();
            h.key_press(egui::Key::Escape);
            h.run();
            h.run();
            assert!(
                h.query_by_label("编辑任务与本周填报").is_none(),
                "无修改弹窗 Esc 直接关闭"
            );
        }
    }

    #[test]
    fn add_owner_names_splits_delimiters_and_dedups() {
        let mut task = make_task("t1", "", "1", "测试", "", &["张三"], false);
        let added = add_owner_names_to_task(&mut task, "李四、王五，张三\n赵六");
        assert_eq!(added, 3);
        assert_eq!(task.owners, vec!["张三", "李四", "王五", "赵六"]);
    }

    #[test]
    fn apply_export_group_scope_and_week_label_formats() {
        let doc = rich_fixture();
        let base = effective_weekly_filter(
            &doc,
            WeeklyView::Week,
            Some("g_jx"),
            &WeeklyFilter::default(),
            "",
            None,
        );
        let all_scope = apply_export_group_scope(&base, None);
        assert_eq!(weekly_export_match_count(&doc, &all_scope, WEEK_NOW), 5);
        let group_scope = apply_export_group_scope(&base, Some("g_jxyx"));
        assert_eq!(
            ids_for_filter(&doc, &group_scope, WEEK_NOW),
            BTreeSet::from(["t_long".to_string()])
        );
        let label = weekly_week_label("2026-11-02");
        assert!(label.starts_with("第") && label.contains('周') && label.contains("11-02~11-08"));
    }
}
