//! 周工作台账的 Excel 报表导出与导入。
//!
//! 版式照着 `examples/工作计划_周报表_测试样例.xlsx`：左上角三色图例、标题带期间、左固定列（组别 /
//! 编号 / 任务名称 / 任务来源 / 状态管理 / 责任人）、后面按勾选的周铺开日列（周一至
//! 周日，上层自动按月份合并），每个任务占「计划」「执行」两行，每周七列合并写一段文字，
//! 状态用三色底色表示。导入按角色驱动的状态机逐行扫描（不固定两行步长），并支持
//! 导出的六列单周简表回导；非可见元数据放隐藏 `_gongwen_plan_meta` 表。

use super::meta::{
    KIND_WEEKLY_MATRIX, KIND_WEEKLY_SINGLE, PlanMeta, WeeklyTaskMeta, load_from_sheets, merge_cell,
    write_cell,
};
use super::read::Sheet;
use crate::time_util::{Datelike, NaiveDate};
use crate::work_plan::model::*;
use crate::work_plan::week;
use anyhow::{Context, Result, bail};
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook};
use std::collections::{HashMap, HashSet};

const SHEET_NAME_MATRIX: &str = "周工作报表";
const SHEET_NAME_SINGLE: &str = "周工作计划";
const FIXED_HEADERS: [&str; 6] = ["组别", "编号", "任务名称", "任务来源", "状态管理", "责任人"];
const FIXED_WIDTHS: [f64; 6] = [8.67, 11.88, 21.33, 14.22, 10.33, 12.78];
const DAY_WIDTH: f64 = 9.0;
const SINGLE_WIDTHS: [f64; 7] = [8.0, 22.0, 40.0, 14.0, 40.0, 40.0, 10.0];
const SINGLE_HEADERS: [&str; 7] = [
    "编号",
    "任务名称",
    "任务要求",
    "负责人",
    "本周情况",
    "下周计划",
    "状态",
];

/// 周报表导出筛选：空表示不筛。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WeeklyFilter {
    pub group: String,
    pub source: String,
    pub owner: String,
    pub keyword: String,
    /// 精确组别 id（`UNGROUPED_GROUP_KEY` 表示未分组），优先精确匹配规范 group_id。
    pub group_id: String,
    /// 精确负责人身份键（`owner_identity_key` 或 `UNASSIGNED_OWNER_KEY`）。
    pub owner_exact: String,
    /// 周状态筛选文本（短标签、完整 label 或 as_str），按 `matches_in_week` 的周精确比对。
    pub week_status: String,
}

fn canonical_group_id<'a>(doc: &'a WeeklyDoc, task: &'a WeekTask) -> &'a str {
    if doc.groups.iter().any(|group| group.id == task.group_id) {
        task.group_id.as_str()
    } else {
        ""
    }
}

fn group_display_name<'a>(doc: &'a WeeklyDoc, task: &'a WeekTask) -> &'a str {
    let gid = canonical_group_id(doc, task);
    if !gid.is_empty() {
        let name = doc.group_name(gid);
        if name.trim().is_empty() {
            "未分组"
        } else {
            name
        }
    } else {
        doc.groups
            .iter()
            .find(|g| g.id.is_empty() && !g.name.trim().is_empty())
            .map(|g| g.name.as_str())
            .unwrap_or("未分组")
    }
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return true;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn week_status_matches_filter(status: WeekStatus, filter: &str) -> bool {
    let filter = filter.trim();
    if filter.is_empty() {
        return true;
    }
    WeekStatus::from_filter_text(filter).is_some_and(|expected| expected == status)
}

impl WeeklyFilter {
    pub fn is_empty(&self) -> bool {
        self.group.trim().is_empty()
            && self.source.trim().is_empty()
            && self.owner.trim().is_empty()
            && self.keyword.trim().is_empty()
            && self.group_id.trim().is_empty()
            && self.owner_exact.trim().is_empty()
            && self.week_status.trim().is_empty()
    }

    fn matches_non_status(
        &self,
        doc: &WeeklyDoc,
        task: &WeekTask,
        week_start_for_keyword: Option<&str>,
    ) -> bool {
        if task.archived {
            return false;
        }
        let canon_gid = canonical_group_id(doc, task);
        let group_id_filter = self.group_id.trim();
        if !group_id_filter.is_empty() {
            if group_id_filter == UNGROUPED_GROUP_KEY {
                if !canon_gid.is_empty() {
                    return false;
                }
            } else if canon_gid != group_id_filter {
                return false;
            }
        }
        if !self.group.trim().is_empty() && !contains_ci(group_display_name(doc, task), &self.group)
        {
            return false;
        }
        if !self.source.trim().is_empty() && !contains_ci(&task.source, &self.source) {
            return false;
        }
        if !self.owner.trim().is_empty()
            && !task
                .owners
                .iter()
                .any(|owner| contains_ci(owner, self.owner.trim()))
            && !week_task_owner_names(task)
                .iter()
                .any(|name| contains_ci(name, self.owner.trim()))
        {
            return false;
        }
        if !self.owner_exact.trim().is_empty()
            && !week_task_matches_owner_key(task, self.owner_exact.trim())
        {
            return false;
        }
        let keyword = self.keyword.trim();
        if keyword.is_empty() {
            return true;
        }
        let master_hit = [
            group_display_name(doc, task),
            &task.code,
            &task.name,
            &task.source,
        ]
        .into_iter()
        .any(|text| contains_ci(text, keyword))
            || task.owners.iter().any(|owner| contains_ci(owner, keyword))
            || week_task_owner_names(task)
                .iter()
                .any(|name| contains_ci(name, keyword));
        if master_hit {
            return true;
        }
        if let Some(week_start) = week_start_for_keyword {
            if let Some(entry) = doc.entry(&task.id, week_start)
                && (contains_ci(&entry.plan, keyword) || contains_ci(&entry.exec, keyword))
            {
                return true;
            }
            if let Some(monday) = week::parse_date(week_start) {
                let next_week = week::format_date(week::add_days(monday, 7));
                if let Some(next_entry) = doc.entry(&task.id, &next_week)
                    && contains_ci(&next_entry.plan, keyword)
                {
                    return true;
                }
            }
        }
        false
    }

    /// 指定周视角下的统一筛选谓词：组别、来源、负责人、周状态、关键词（含本周 plan/exec 与下周 plan）。
    pub fn matches_in_week(&self, doc: &WeeklyDoc, task: &WeekTask, week_start: &str) -> bool {
        if !self.matches_non_status(doc, task, Some(week_start)) {
            return false;
        }
        if !self.week_status.trim().is_empty() {
            let status = doc
                .entry(&task.id, week_start)
                .map(|entry| entry.status)
                .unwrap_or(WeekStatus::None);
            return week_status_matches_filter(status, &self.week_status);
        }
        true
    }

    /// 旧接口兼容：非周状态部分匹配 + 若设了周状态则在任务有填报的周中任一匹配即可。
    #[allow(dead_code)] // 兼容旧筛选接口；四视图与导出统一走 matches_in_week
    pub fn matches(&self, doc: &WeeklyDoc, task: &WeekTask) -> bool {
        if !self.matches_non_status(doc, task, None) {
            return false;
        }
        if self.week_status.trim().is_empty() {
            return true;
        }
        doc.entries.iter().any(|entry| {
            entry.task_id == task.id
                && !entry.is_empty()
                && week_status_matches_filter(entry.status, &self.week_status)
        })
    }
}

/// 导出选项。
#[derive(Clone, Debug, Default)]
pub struct WeeklyExportOptions {
    /// 勾选的周（周一日期）；空则用台账里所有有内容的周。
    pub weeks: Vec<String>,
    pub filter: WeeklyFilter,
    /// 状态筛选所在周（当前查看周）；空则用勾选周首周或文档可用周首周。
    pub current_week: String,
}

/// 生成周工作报表 Excel 字节（未加密）。
pub fn export_weekly_xlsx(doc: &WeeklyDoc, options: &WeeklyExportOptions) -> Result<Vec<u8>> {
    let mut weeks: Vec<String> = if options.weeks.is_empty() {
        doc.used_weeks()
    } else {
        options
            .weeks
            .iter()
            .map(|week| week::normalize_week_start(week))
            .collect()
    };
    weeks.sort();
    weeks.dedup();
    if weeks.is_empty() {
        bail!("还没有可导出的周：先在任意一周填写内容，或勾选要导出的周。");
    }
    for week_start in &weeks {
        if week::week_bounds(week_start).is_none() {
            bail!("周次「{week_start}」不是有效的周一日期");
        }
    }
    let eval_week = if !options.current_week.trim().is_empty() {
        week::normalize_week_start(options.current_week.trim())
    } else {
        weeks.first().cloned().unwrap_or_default()
    };
    let day_columns = weeks.len() * 7;
    let first_day_col = 6usize;
    let last_col = first_day_col + day_columns - 1;

    // 按规范 group_id 整理要导出的任务（孤儿 group_id 统一并入未分组），筛选与当前周 eval_week 一致。
    let mut ordered_groups: Vec<(String, String)> = Vec::new();
    let mut seen_group_ids: HashSet<&str> = HashSet::new();
    for group in &doc.groups {
        if seen_group_ids.insert(group.id.as_str()) {
            let name = if group.name.trim().is_empty() {
                "未分组".to_string()
            } else {
                group.name.clone()
            };
            ordered_groups.push((group.id.clone(), name));
        }
    }
    let has_ungrouped = doc
        .tasks
        .iter()
        .any(|task| canonical_group_id(doc, task).is_empty());
    if has_ungrouped && !seen_group_ids.contains("") {
        ordered_groups.push((String::new(), "未分组".to_string()));
    }
    let mut groups: Vec<(String, Vec<&WeekTask>)> = Vec::new();
    for (group_id, name) in ordered_groups {
        let tasks: Vec<&WeekTask> = doc
            .tasks
            .iter()
            .filter(|task| {
                canonical_group_id(doc, task) == group_id
                    && options.filter.matches_in_week(doc, task, &eval_week)
            })
            .collect();
        if !tasks.is_empty() {
            groups.push((
                if name.trim().is_empty() {
                    "未分组".to_string()
                } else {
                    name
                },
                tasks,
            ));
        }
    }
    if groups.is_empty() {
        bail!("没有符合筛选条件的任务。");
    }

    let mut workbook = Workbook::new();
    let mut meta = PlanMeta::new(KIND_WEEKLY_MATRIX, SHEET_NAME_MATRIX, &doc.note);
    meta.weeks = weeks.clone();
    meta.week_start = eval_week.clone();
    {
        let sheet = workbook.add_worksheet();
        sheet.set_name(SHEET_NAME_MATRIX)?;
        sheet.set_active(true);
        for (index, width) in FIXED_WIDTHS.iter().enumerate() {
            sheet.set_column_width(index as u16, *width)?;
        }
        for index in 0..day_columns {
            sheet.set_column_width((first_day_col + index) as u16, DAY_WIDTH)?;
        }

        let legend_font = Format::new()
            .set_font_name("黑体")
            .set_font_size(12)
            .set_bold()
            .set_align(FormatAlign::Center)
            .set_align(FormatAlign::VerticalCenter)
            .set_text_wrap();
        let red = legend_font
            .clone()
            .set_background_color(0xFF3300)
            .set_font_color(0xFFFFFF);
        let orange = legend_font.clone().set_background_color(0xFFC000);
        let green = legend_font.clone().set_background_color(0x92D050);
        merge_cell(sheet, 0, 0, 0, 1, "节点滞后/\n未完成", &red, "图例滞后")?;
        write_cell(sheet, 0, 2, "推进有难度/\n需关注", &orange, "图例关注")?;
        merge_cell(sheet, 0, 3, 0, 4, "正常推进/\n阶段完成", &green, "图例正常")?;
        let title_format = Format::new()
            .set_font_name("方正小标宋简体")
            .set_font_size(22)
            .set_align(FormatAlign::Center)
            .set_align(FormatAlign::VerticalCenter);
        let base_title = if doc.title.trim().is_empty() {
            "周工作任务统筹推进表"
        } else {
            doc.title.trim()
        };
        let title = format!("{base_title}（{}）", week::period_label(&weeks));
        merge_cell(
            sheet,
            0,
            5,
            0,
            last_col as u16,
            &title,
            &title_format,
            "周报表大标题",
        )?;
        sheet.set_row_height(0, 42)?;

        let header_format = Format::new()
            .set_font_name("宋体")
            .set_font_size(11)
            .set_bold()
            .set_align(FormatAlign::Center)
            .set_align(FormatAlign::VerticalCenter)
            .set_text_wrap()
            .set_border(FormatBorder::Thin);
        let day_format = header_format.clone().set_bold();
        for (index, text) in FIXED_HEADERS.iter().enumerate() {
            merge_cell(
                sheet,
                1,
                index as u16,
                2,
                index as u16,
                text,
                &header_format,
                &format!("表头「{text}」"),
            )?;
        }
        // 月份带：按勾选周的实际日期，连续同月的日列合并。
        let multi_year = weeks.iter().filter_map(|w| week::week_year(w)).min()
            != weeks.iter().filter_map(|w| week::week_year(w)).max();
        let mut col = first_day_col;
        while col < first_day_col + day_columns {
            let offset = col - first_day_col;
            let date = week::week_bounds(&weeks[offset / 7])
                .map(|(monday, _)| week::add_days(monday, (offset % 7) as i64))
                .expect("周已校验");
            let (year, month) = (date.year(), date.month());
            let mut end = col;
            while end + 1 < first_day_col + day_columns {
                let next_offset = end + 1 - first_day_col;
                let next_date = week::week_bounds(&weeks[next_offset / 7])
                    .map(|(monday, _)| week::add_days(monday, (next_offset % 7) as i64))
                    .expect("周已校验");
                if next_date.year() != year || next_date.month() != month {
                    break;
                }
                end += 1;
            }
            let label = if multi_year {
                format!("{}年{}月（日）", year, month)
            } else {
                format!("{}月（日）", month)
            };
            if end > col {
                merge_cell(
                    sheet,
                    1,
                    col as u16,
                    1,
                    end as u16,
                    label.as_str(),
                    &header_format,
                    &format!("月份表头「{label}」"),
                )?;
            } else {
                write_cell(
                    sheet,
                    1,
                    col as u16,
                    label.as_str(),
                    &header_format,
                    &format!("月份表头「{label}」"),
                )?;
            }
            for c in col..=end {
                let offset = c - first_day_col;
                let date = week::week_bounds(&weeks[offset / 7])
                    .map(|(monday, _)| week::add_days(monday, (offset % 7) as i64))
                    .expect("周已校验");
                write_cell(
                    sheet,
                    2,
                    c as u16,
                    &date.day().to_string(),
                    &day_format,
                    "日号表头",
                )?;
            }
            col = end + 1;
        }
        sheet.set_row_height(1, 20)?;
        sheet.set_row_height(2, 18)?;

        let base_body = Format::new()
            .set_font_name("仿宋_GB2312")
            .set_font_size(11)
            .set_align(FormatAlign::VerticalCenter)
            .set_text_wrap()
            .set_border(FormatBorder::Thin);
        let body = base_body.clone().set_align(FormatAlign::Center);
        let cell_base = Format::new()
            .set_font_name("仿宋_GB2312")
            .set_font_size(11)
            .set_align(FormatAlign::Left)
            .set_align(FormatAlign::VerticalCenter)
            .set_text_wrap()
            .set_border(FormatBorder::Thin);
        let cell_formats: Vec<Format> = WeekStatus::ALL
            .iter()
            .map(|status| match status.rgb() {
                Some(rgb) => cell_base.clone().set_background_color(rgb),
                None => cell_base.clone(),
            })
            .collect();

        let mut row: u32 = 3;
        let mut task_index = 0usize;
        for (group_name, tasks) in &groups {
            let first_row = row;
            let last_row = row + (tasks.len() * 2) as u32 - 1;
            merge_cell(
                sheet,
                first_row,
                0,
                last_row,
                0,
                group_name.as_str(),
                &body,
                &format!("组别「{group_name}」名称"),
            )?;
            for task in tasks {
                let plan_row = row;
                let exec_row = row + 1;
                let code = task.code.trim();
                let name = task.name.trim();
                let source = task.source.trim();
                let owners = task.owners.join("\n");
                let task_ctx = format!("组别「{group_name}」/任务「{name}」({code})");
                for (col, text, field) in [
                    (1u16, code, "编号"),
                    (2, name, "任务名称"),
                    (3, source, "任务来源"),
                    (5, owners.as_str(), "责任人"),
                ] {
                    merge_cell(
                        sheet,
                        plan_row,
                        col,
                        exec_row,
                        col,
                        text,
                        &body,
                        &format!("{task_ctx}的{field}"),
                    )?;
                }
                write_cell(sheet, plan_row, 4, "计划", &body, "状态管理-计划")?;
                write_cell(sheet, exec_row, 4, "执行", &body, "状态管理-执行")?;
                let mut plan_lines = lines_needed(name, FIXED_WIDTHS[2]);
                let mut exec_lines = plan_lines;
                plan_lines = plan_lines.max(lines_needed(code, FIXED_WIDTHS[1]));
                for (wi, week_start) in weeks.iter().enumerate() {
                    let start = (first_day_col + wi * 7) as u16;
                    let end = start + 6;
                    let entry = doc.entry(&task.id, week_start);
                    let plan = entry.map(|entry| entry.plan.trim()).unwrap_or("");
                    let exec = entry.map(|entry| entry.exec.trim()).unwrap_or("");
                    let status = entry.map(|entry| entry.status).unwrap_or(WeekStatus::None);
                    let format = &cell_formats[WeekStatus::ALL
                        .iter()
                        .position(|s| *s == status)
                        .unwrap_or(0)];
                    merge_cell(
                        sheet,
                        plan_row,
                        start,
                        plan_row,
                        end,
                        plan,
                        format,
                        &format!("{task_ctx}第 {} 周计划", wi + 1),
                    )?;
                    merge_cell(
                        sheet,
                        exec_row,
                        start,
                        exec_row,
                        end,
                        exec,
                        format,
                        &format!("{task_ctx}第 {} 周执行", wi + 1),
                    )?;
                    plan_lines = plan_lines.max(lines_needed(plan, DAY_WIDTH * 7.0));
                    exec_lines = exec_lines.max(lines_needed(exec, DAY_WIDTH * 7.0));
                }
                sheet.set_row_height(
                    plan_row,
                    (plan_lines as f64 * 14.5 + 6.0).clamp(20.0, 300.0),
                )?;
                sheet.set_row_height(
                    exec_row,
                    (exec_lines as f64 * 14.5 + 6.0).clamp(20.0, 300.0),
                )?;
                meta.weekly_tasks.push(WeeklyTaskMeta {
                    task_index,
                    row: plan_row,
                    plan_row: Some(plan_row),
                    exec_row: Some(exec_row),
                    code: code.to_string(),
                    name: name.to_string(),
                    group_name: group_name.to_string(),
                    source: source.to_string(),
                    week_status: String::new(),
                    week_start: eval_week.clone(),
                });
                task_index += 1;
                row += 2;
            }
        }
        sheet.set_landscape();
        sheet.set_paper_size(9);
        sheet.set_print_fit_to_pages(1, 0);
        sheet.set_freeze_panes(3, 6)?;
    }
    super::meta::write_meta_sheet(&mut workbook, &meta)?;
    Ok(workbook.save_to_buffer()?)
}

fn lines_needed(text: &str, width: f64) -> usize {
    if text.is_empty() {
        return 1;
    }
    let capacity = (width - 1.0).max(2.0);
    text.split('\n')
        .map(|line| {
            let weight: f64 = line
                .chars()
                .map(|ch| if ch.is_ascii() { 1.0 } else { 2.0 })
                .sum();
            ((weight / capacity).ceil() as usize).max(1)
        })
        .sum()
}

pub fn export_single_week_xlsx(
    doc: &WeeklyDoc,
    week_start: &str,
    filter: &WeeklyFilter,
) -> Result<Vec<u8>> {
    let week_start = week::normalize_week_start(week_start);
    if week::week_bounds(&week_start).is_none() {
        bail!("周次「{week_start}」不是有效的周一日期");
    }
    let next_week = week::format_date(week::add_days(
        week::parse_date(&week_start).expect("已校验"),
        7,
    ));
    let filtered_tasks: Vec<&WeekTask> = doc
        .tasks
        .iter()
        .filter(|task| filter.matches_in_week(doc, task, &week_start))
        .collect();
    if filtered_tasks.is_empty() {
        bail!("当前筛选没有匹配的任务，未生成空表；请先清除筛选条件");
    }
    let mut workbook = Workbook::new();
    let mut meta = PlanMeta::new(KIND_WEEKLY_SINGLE, SHEET_NAME_SINGLE, &doc.note);
    meta.week_start = week_start.clone();
    {
        let sheet = workbook.add_worksheet();
        sheet.set_name(SHEET_NAME_SINGLE)?;
        sheet.set_active(true);
        for (index, width) in SINGLE_WIDTHS.iter().enumerate() {
            sheet.set_column_width(index as u16, *width)?;
        }
        let title_format = Format::new()
            .set_font_name("方正小标宋简体")
            .set_font_size(22)
            .set_align(FormatAlign::Center)
            .set_align(FormatAlign::VerticalCenter);
        let base_title = if doc.title.trim().is_empty() {
            "周工作计划"
        } else {
            doc.title.trim()
        };
        let title = format!(
            "{base_title}{}",
            week::single_week_period_label(&week_start)
        );
        merge_cell(
            sheet,
            0,
            0,
            0,
            6,
            title.as_str(),
            &title_format,
            "单周表大标题",
        )?;
        sheet.set_row_height(0, 36)?;
        let header = Format::new()
            .set_font_name("宋体")
            .set_font_size(11)
            .set_bold()
            .set_align(FormatAlign::Center)
            .set_align(FormatAlign::VerticalCenter)
            .set_border(FormatBorder::Thin);
        for (index, text) in SINGLE_HEADERS.iter().enumerate() {
            write_cell(
                sheet,
                1,
                index as u16,
                text,
                &header,
                &format!("单周表头「{text}」"),
            )?;
        }
        let body = Format::new()
            .set_font_name("仿宋_GB2312")
            .set_font_size(11)
            .set_align(FormatAlign::VerticalCenter)
            .set_text_wrap()
            .set_border(FormatBorder::Thin);
        let status_formats: Vec<Format> = WeekStatus::ALL
            .iter()
            .map(|status| match status.rgb() {
                Some(rgb) => body.clone().set_background_color(rgb),
                None => body.clone(),
            })
            .collect();

        for (task_index, &task) in filtered_tasks.iter().enumerate() {
            let row: u32 = 2 + task_index as u32;
            let plan = doc
                .entry(&task.id, &week_start)
                .map(|e| e.plan.as_str())
                .unwrap_or("");
            let exec = doc
                .entry(&task.id, &week_start)
                .map(|e| e.exec.as_str())
                .unwrap_or("");
            let next = doc
                .entry(&task.id, &next_week)
                .map(|e| e.plan.as_str())
                .unwrap_or("");
            let status = doc
                .entry(&task.id, &week_start)
                .map(|e| e.status)
                .unwrap_or(WeekStatus::None);
            let owners = task.owners.join("\n");
            let status_format_index = WeekStatus::ALL
                .iter()
                .position(|s| *s == status)
                .unwrap_or(0);
            let task_ctx = format!("任务「{}」({})", task.name, task.code);
            let status_text = status.short_label();
            let cells: [(u16, &str, &Format, &str); 7] = [
                (0, task.code.as_str(), &body, "编号"),
                (1, task.name.as_str(), &body, "任务名称"),
                (2, plan, &body, "任务要求"),
                (3, owners.as_str(), &body, "负责人"),
                (4, exec, &status_formats[status_format_index], "本周情况"),
                (5, next, &body, "下周计划"),
                (6, status_text, &status_formats[status_format_index], "状态"),
            ];
            let mut lines = 1usize;
            for (index, (col, text, format, field)) in cells.iter().enumerate() {
                write_cell(
                    sheet,
                    row,
                    *col,
                    text,
                    format,
                    &format!("{task_ctx}的{field}"),
                )?;
                lines = lines.max(lines_needed(text, SINGLE_WIDTHS[index]));
            }
            sheet.set_row_height(row, (lines as f64 * 14.5 + 6.0).clamp(20.0, 300.0))?;
            let gname = group_display_name(doc, task);
            meta.weekly_tasks.push(WeeklyTaskMeta {
                task_index,
                row,
                plan_row: Some(row),
                exec_row: None,
                code: task.code.clone(),
                name: task.name.clone(),
                group_name: if gname.trim().is_empty() {
                    "未分组".to_string()
                } else {
                    gname.to_string()
                },
                source: task.source.clone(),
                week_status: status.short_label().to_string(),
                week_start: week_start.clone(),
            });
        }
        sheet.set_landscape();
        sheet.set_paper_size(9);
        sheet.set_print_fit_to_pages(1, 0);
    }
    super::meta::write_meta_sheet(&mut workbook, &meta)?;
    Ok(workbook.save_to_buffer()?)
}

/// 表头识别与标题扫描的最大列数。
const MAX_SCAN_COLS: usize = 512;
/// 一次导入最多接受的周数（约 10 年）。
const MAX_IMPORT_WEEKS: usize = 520;
/// 数据区最多扫描的行数。
const MAX_IMPORT_ROWS: usize = 40_000;

/// 周报表导入结果。
pub struct WeeklyImport {
    pub doc: WeeklyDoc,
    pub warnings: Vec<String>,
}

pub fn is_weekly_sheet(sheet: &Sheet) -> bool {
    !super::meta::is_meta_or_hidden_sheet(sheet) && detect_weekly_header(sheet).is_some()
}

/// 判断这份工作簿像不像周工作报表（矩阵周报表或六列单周简表）。
#[allow(dead_code)] // 兼容旧内部/单测入口；主路径用 parse_import
pub fn looks_like_weekly(sheets: &[Sheet]) -> bool {
    sheets.iter().any(is_weekly_sheet)
}

struct WeeklyHeader {
    row: usize,
    col_group: usize,
    col_code: usize,
    col_name: usize,
    col_source: usize,
    col_status: usize,
    col_owner: usize,
    first_day_col: usize,
}

struct SingleWeekHeader {
    row: usize,
    col_code: Option<usize>,
    col_name: usize,
    col_req: usize,
    col_owner: Option<usize>,
    col_exec: usize,
    col_next: usize,
    col_status_text: Option<usize>,
}

enum DetectedHeader {
    Matrix(WeeklyHeader),
    Single(SingleWeekHeader),
}

fn detect_weekly_header(sheet: &Sheet) -> Option<DetectedHeader> {
    if let Some(single) = single_header_columns(sheet) {
        return Some(DetectedHeader::Single(single));
    }
    matrix_header_columns(sheet).map(DetectedHeader::Matrix)
}

fn matrix_header_columns(sheet: &Sheet) -> Option<WeeklyHeader> {
    for r in 0..sheet.max_row.min(12) {
        let mut col_group = None;
        let mut col_code = None;
        let mut col_name = None;
        let mut col_source = None;
        let mut col_status = None;
        let mut col_owner = None;
        for c in 0..sheet.max_col.min(MAX_SCAN_COLS) {
            let text: String = sheet
                .raw_text(r, c)
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect();
            match text.as_str() {
                "组别" => col_group = Some(c),
                "编号" | "序号" => col_code = Some(c),
                "任务名称" | "任务" => col_name = Some(c),
                "任务来源" | "来源" => col_source = Some(c),
                "状态管理" | "计划执行" => col_status = Some(c),
                "责任人" | "负责人" => col_owner = Some(c),
                _ => {}
            }
        }
        if let (Some(name), Some(status)) = (col_name, col_status) {
            let first_day_col = [
                col_group, col_code, col_name, col_source, col_status, col_owner,
            ]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or(5)
                + 1;
            return Some(WeeklyHeader {
                row: r,
                col_group: col_group.unwrap_or(0),
                col_code: col_code.unwrap_or(1),
                col_name: name,
                col_source: col_source.unwrap_or(3),
                col_status: status,
                col_owner: col_owner.unwrap_or(5),
                first_day_col,
            });
        }
    }
    None
}

fn single_header_columns(sheet: &Sheet) -> Option<SingleWeekHeader> {
    for r in 0..sheet.max_row.min(12) {
        let mut col_code = None;
        let mut col_name = None;
        let mut col_req = None;
        let mut col_owner = None;
        let mut col_exec = None;
        let mut col_next = None;
        let mut col_status_text = None;
        let mut conflicting = false;
        for c in 0..sheet.max_col.min(MAX_SCAN_COLS) {
            let text: String = sheet
                .raw_text(r, c)
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect();
            match text.as_str() {
                "编号" | "序号" => col_code = Some(c),
                "任务名称" => col_name = Some(c),
                "任务要求" => col_req = Some(c),
                "负责人" | "责任人" => col_owner = Some(c),
                "本周情况" => col_exec = Some(c),
                "下周计划" => col_next = Some(c),
                "状态" => col_status_text = Some(c),
                "状态管理" | "计划执行" | "时间节点" | "检验标准" => {
                    conflicting = true
                }
                _ => {}
            }
        }
        if conflicting {
            continue;
        }
        if let (Some(name), Some(req), Some(exec), Some(next)) =
            (col_name, col_req, col_exec, col_next)
        {
            return Some(SingleWeekHeader {
                row: r,
                col_code,
                col_name: name,
                col_req: req,
                col_owner,
                col_exec: exec,
                col_next: next,
                col_status_text,
            });
        }
    }
    None
}

/// 从工作簿解析第一张可识别的周报表（兼容旧调用）。
#[allow(dead_code)] // 兼容旧内部/单测入口；主路径用 parse_import
pub fn import_weekly(sheets: &[Sheet]) -> Result<WeeklyImport> {
    let sheet = sheets
        .iter()
        .find(|sheet| is_weekly_sheet(sheet))
        .context("找不到周工作报表（需要含「任务名称」「状态管理」表头或单周六列表头的工作表）")?;
    let meta = load_from_sheets(sheets);
    import_weekly_sheet(sheet, meta.as_ref())
}

fn row_warning(
    sheet_name: &str,
    row_0based: usize,
    field: &str,
    reason: impl std::fmt::Display,
) -> String {
    format!(
        "工作表「{sheet_name}」第 {} 行「{field}」：{reason}",
        row_0based + 1
    )
}

/// 解析指定的一张周报表工作表（自动识别矩阵或单周六列）。
pub fn import_weekly_sheet(sheet: &Sheet, meta_all: Option<&PlanMeta>) -> Result<WeeklyImport> {
    match detect_weekly_header(sheet).context("找不到周报表头")? {
        DetectedHeader::Matrix(header) => import_weekly_matrix(sheet, &header, meta_all),
        DetectedHeader::Single(single) => import_weekly_single(sheet, &single, meta_all),
    }
}

fn jiff_year() -> i32 {
    crate::time_util::Local::now().date_naive().year()
}

fn ensure_group(doc: &mut WeeklyDoc, name: &str) -> String {
    let name = name.trim();
    let name = if name.is_empty() { "未分组" } else { name };
    if let Some(group) = doc.groups.iter().find(|group| group.name == name) {
        return group.id.clone();
    }
    let id = uuid::Uuid::new_v4().to_string();
    doc.groups.push(WeekGroup {
        id: id.clone(),
        name: name.to_string(),
    });
    id
}

fn fill_to_status(rgb: u32) -> WeekStatus {
    match rgb & 0xFFFFFF {
        0xFF3300 => WeekStatus::Lag,
        0xFFC000 => WeekStatus::Watch,
        0x92D050 => WeekStatus::Normal,
        _ => WeekStatus::None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusCellEdit {
    Fallback,
    Explicit(WeekStatus),
}

impl StatusCellEdit {
    fn resolve(self, fallback: WeekStatus) -> WeekStatus {
        match self {
            Self::Fallback => fallback,
            Self::Explicit(status) => status,
        }
    }
}

fn parse_week_status_cell(text: &str) -> StatusCellEdit {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return StatusCellEdit::Fallback;
    }
    StatusCellEdit::Explicit(WeekStatus::from_filter_text(trimmed).unwrap_or(WeekStatus::None))
}

fn parse_week_owners(raw: &str) -> Vec<String> {
    crate::work_plan::split_owner_names(raw)
}

fn merge_owners(target: &mut Vec<String>, raw: &str) {
    for name in parse_week_owners(raw) {
        if !target.contains(&name) {
            target.push(name);
        }
    }
}

fn role_and_owner(sheet: &Sheet, header: &WeeklyHeader, r: usize) -> (String, String) {
    let role_cell = sheet.text(r, header.col_status).trim().to_string();
    let owner_cell = sheet.text(r, header.col_owner).trim().to_string();
    let role_compact: String = role_cell.chars().filter(|ch| !ch.is_whitespace()).collect();
    let owner_compact: String = owner_cell
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    match role_compact.as_str() {
        "计划" => ("计划".to_string(), owner_cell),
        "执行" => ("执行".to_string(), owner_cell),
        _ if owner_compact == "计划" || owner_compact == "执行" => {
            // 样表错位兼容：责任人被挤进状态管理列，计划/执行被挤进责任人列。
            (owner_compact, role_cell)
        }
        _ => (role_cell, owner_cell),
    }
}

fn group_at_row(sheet: &Sheet, col_group: usize, r: usize, last_group_name: &mut String) -> String {
    let text = sheet.text(r, col_group).trim().to_string();
    if !text.is_empty() {
        *last_group_name = text.clone();
        text
    } else {
        last_group_name.clone()
    }
}

struct PendingTask {
    group_name: String,
    code: String,
    name: String,
    source: String,
    owners: Vec<String>,
    plan_row: Option<usize>,
    exec_row: Option<usize>,
    first_row: usize,
}

fn task_field(sheet: &Sheet, r1: usize, r2: Option<usize>, col: usize) -> String {
    let primary = sheet.text(r1, col).trim().to_string();
    if !primary.is_empty() {
        return primary;
    }
    r2.map(|r| sheet.text(r, col).trim().to_string())
        .unwrap_or_default()
}

fn push_pending_task(
    doc: &mut WeeklyDoc,
    pending: PendingTask,
    sheet: &Sheet,
    header: &WeeklyHeader,
    weeks: &[String],
    warnings: &mut Vec<String>,
) {
    if pending.plan_row.is_none() && pending.exec_row.is_none() {
        return;
    }
    if pending.code.trim().is_empty() && pending.name.trim().is_empty() {
        warnings.push(row_warning(
            &sheet.name,
            pending.first_row,
            "任务名称",
            "缺少任务名称和编号，已跳过该行",
        ));
        return;
    }
    let name = if pending.name.trim().is_empty() {
        warnings.push(row_warning(
            &sheet.name,
            pending.first_row,
            "任务名称",
            "缺少任务名称，已记为「未命名任务」",
        ));
        "未命名任务".to_string()
    } else {
        pending.name.trim().to_string()
    };
    let group_id = ensure_group(doc, &pending.group_name);
    let task_id = uuid::Uuid::new_v4().to_string();
    doc.tasks.push(WeekTask {
        id: task_id.clone(),
        group_id,
        code: pending.code.trim().to_string(),
        name,
        source: pending.source.trim().to_string(),
        owners: pending.owners,
        archived: false,
    });
    for (wi, week_start) in weeks.iter().enumerate() {
        if week_start.is_empty() {
            continue;
        }
        let col = header.first_day_col + wi * 7;
        let plan = pending
            .plan_row
            .map(|r| sheet.text(r, col).trim().to_string())
            .unwrap_or_default();
        let exec = pending
            .exec_row
            .map(|r| sheet.text(r, col).trim().to_string())
            .unwrap_or_default();
        let status = [pending.plan_row, pending.exec_row]
            .into_iter()
            .flatten()
            .filter_map(|r| sheet.fill(r, col))
            .map(fill_to_status)
            .find(|s| *s != WeekStatus::None)
            .unwrap_or(WeekStatus::None);
        if !plan.is_empty() || !exec.is_empty() || status != WeekStatus::None {
            doc.entries.push(WeekEntry {
                task_id: task_id.clone(),
                week_start: week_start.clone(),
                plan,
                exec,
                status,
            });
        }
    }
}

fn import_weekly_matrix(
    sheet: &Sheet,
    header: &WeeklyHeader,
    meta_all: Option<&PlanMeta>,
) -> Result<WeeklyImport> {
    let meta = meta_all.filter(|m| m.matches(&sheet.name, KIND_WEEKLY_MATRIX));
    let mut warnings = Vec::new();
    let raw_title_blob = raw_title_texts(sheet, header.row).join(" ");
    let title = weekly_title(sheet, header.row);
    let mut doc = WeeklyDoc::blank(title);
    if let Some(meta) = meta {
        doc.note = meta.note.clone();
    }

    let day_row = header.row + 1;
    let mut header_end_col = header.first_day_col;
    for (&(r, c), cell) in &sheet.cells {
        if (r == header.row || r == day_row)
            && c >= header.first_day_col
            && !cell.text.trim().is_empty()
        {
            header_end_col = header_end_col.max(c + 1);
        }
    }
    for rect in &sheet.merged {
        let on_header = (rect.r1 <= header.row && header.row <= rect.r2)
            || (rect.r1 <= day_row && day_row <= rect.r2);
        if on_header && rect.c2 >= header.first_day_col {
            header_end_col = header_end_col.max(rect.c2 + 1);
        }
    }
    let day_columns = header_end_col.saturating_sub(header.first_day_col);
    if day_row >= sheet.max_row || day_columns == 0 {
        warnings.push(format!(
            "工作表「{}」：表头后面没有可识别的日号周列，已按 0 周处理",
            sheet.name
        ));
        warnings.push(format!(
            "工作表「{}」：没有读到任务行，将导入为空白骨架供继续填写",
            sheet.name
        ));
        return Ok(WeeklyImport { doc, warnings });
    }
    if !day_columns.is_multiple_of(7) {
        warnings.push(format!(
            "工作表「{}」：周列日号共 {day_columns} 列，不是 7 的整数倍，末尾不足一周的 {} 个残列已忽略",
            sheet.name,
            day_columns % 7
        ));
    }
    let week_count = (day_columns.min(MAX_IMPORT_WEEKS * 7)) / 7;
    if week_count == 0 {
        warnings.push(format!(
            "工作表「{}」：日号列不足 7 列，无法组成完整周，已导入为空白骨架",
            sheet.name
        ));
        warnings.push(format!(
            "工作表「{}」：没有读到任务行，将导入为空白骨架供继续填写",
            sheet.name
        ));
        return Ok(WeeklyImport { doc, warnings });
    }
    if day_columns > MAX_IMPORT_WEEKS * 7 {
        warnings.push(format!(
            "工作表「{}」：周列过多，仅导入前 {MAX_IMPORT_WEEKS} 周。",
            sheet.name
        ));
    }
    // 只扫到合理周界，远端杂散列不再触发 month/week 警告或污染行扫描。
    let scan_end_col = header.first_day_col + week_count * 7;
    let months = month_bands(sheet, header.row, header.first_day_col, scan_end_col);
    let start_year = resolve_period_start_year(&raw_title_blob, &months);
    let mut weeks: Vec<String> = Vec::new();
    let mut prev_month: Option<u32> = None;
    let mut current_year = start_year.unwrap_or_else(jiff_year);
    for wi in 0..week_count {
        let start_col = header.first_day_col + wi * 7;
        let Some(day) = parse_day_cell(sheet.raw_text(day_row, start_col)) else {
            warnings.push(format!(
                "工作表「{}」第 {} 周「日号」：首列读不到日号（「{}」），跳过这一周",
                sheet.name,
                wi + 1,
                sheet.raw_text(day_row, start_col).trim()
            ));
            weeks.push(String::new());
            continue;
        };
        let band = months
            .iter()
            .find(|(c1, c2, _, _)| (*c1..=*c2).contains(&start_col))
            .map(|(c1, c2, month, year)| (*c1, *c2, *month, *year))
            .or_else(|| {
                month_band_of(&sheet.text(header.row, start_col))
                    .map(|(month, year)| (start_col, start_col, month, year))
            });
        let Some((_, _, month, band_year)) = band else {
            warnings.push(format!(
                "工作表「{}」第 {} 周「月份」：月份表头缺失，跳过这一周",
                sheet.name,
                wi + 1
            ));
            weeks.push(String::new());
            continue;
        };
        let year = match band_year {
            Some(year) => {
                current_year = year;
                year
            }
            None => {
                if let Some(previous) = prev_month
                    && month < previous
                {
                    current_year += 1;
                }
                current_year
            }
        };
        prev_month = Some(month);
        let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
            warnings.push(format!(
                "工作表「{}」第 {} 周「日期」：日期 {year}-{month}-{day} 不合法，跳过这一周",
                sheet.name,
                wi + 1
            ));
            weeks.push(String::new());
            continue;
        };
        let monday = week::monday_of(date);
        weeks.push(week::format_date(monday));
    }

    let scan_start = day_row + 1;
    let row_limit = sheet
        .max_row
        .min(scan_start.saturating_add(MAX_IMPORT_ROWS));
    if sheet.max_row > row_limit {
        warnings.push(format!(
            "工作表「{}」行数过多，仅扫描前 {MAX_IMPORT_ROWS} 行。",
            sheet.name
        ));
    }

    // 来自隐藏 meta 的精确「计划行 / 执行行」对：只有在源 sheet 匹配且行上确有对应角色/文本时才采用。
    let mut meta_plan_map: HashMap<usize, Option<usize>> = HashMap::new();
    if let Some(meta) = meta {
        for wm in &meta.weekly_tasks {
            let pr = wm.plan_row.map(|r| r as usize).unwrap_or(wm.row as usize);
            let er = wm.exec_row.map(|r| r as usize);
            if pr < scan_start || pr >= row_limit {
                continue;
            }
            let (role_p, _) = role_and_owner(sheet, header, pr);
            let pr_has_text = !sheet.text(pr, header.col_name).trim().is_empty()
                || !sheet.text(pr, header.col_code).trim().is_empty()
                || !sheet.text(pr, header.col_status).trim().is_empty();
            let pr_ok = pr_has_text && role_p != "执行";
            let er_ok = match er {
                Some(er_row) => {
                    if er_row < scan_start || er_row >= row_limit || er_row == pr {
                        false
                    } else {
                        let (role_e, _) = role_and_owner(sheet, header, er_row);
                        role_e == "执行"
                            || (role_e.is_empty()
                                && (header.first_day_col..scan_end_col)
                                    .any(|c| !sheet.raw_text(er_row, c).trim().is_empty()))
                    }
                }
                None => true,
            };
            if pr_ok && er_ok {
                meta_plan_map.entry(pr).or_insert(er);
            }
        }
    }

    let mut consumed_meta_rows: HashSet<usize> = HashSet::new();
    let mut last_group_name = String::new();
    let mut current: Option<PendingTask> = None;
    let mut row = scan_start;
    while row < row_limit {
        if consumed_meta_rows.contains(&row) {
            row += 1;
            continue;
        }
        if let Some(er_opt) = meta_plan_map.get(&row).copied() {
            // meta 覆盖到的任务行对优先按精确行对结算；把前面夹在中间的用户新增行先按状态机结算完。
            if let Some(previous) = current.take() {
                push_pending_task(&mut doc, previous, sheet, header, &weeks, &mut warnings);
            }
            let group_name = group_at_row(sheet, header.col_group, row, &mut last_group_name);
            let code = task_field(sheet, row, er_opt, header.col_code);
            let name = task_field(sheet, row, er_opt, header.col_name);
            let source = task_field(sheet, row, er_opt, header.col_source);
            let (_, owner_primary) = role_and_owner(sheet, header, row);
            let mut owners = parse_week_owners(&owner_primary);
            if let Some(er_row) = er_opt {
                let (_, owner_exec) = role_and_owner(sheet, header, er_row);
                merge_owners(&mut owners, &owner_exec);
                // 若执行行的 group 合并区单独给出组名且计划行为空也兜底。
                let g_exec = group_at_row(sheet, header.col_group, er_row, &mut last_group_name);
                let group_name_final = if group_name.trim().is_empty() {
                    g_exec
                } else {
                    group_name.clone()
                };
                consumed_meta_rows.insert(er_row);
                push_pending_task(
                    &mut doc,
                    PendingTask {
                        group_name: group_name_final,
                        code,
                        name,
                        source,
                        owners,
                        plan_row: Some(row),
                        exec_row: Some(er_row),
                        first_row: row,
                    },
                    sheet,
                    header,
                    &weeks,
                    &mut warnings,
                );
            } else {
                push_pending_task(
                    &mut doc,
                    PendingTask {
                        group_name,
                        code,
                        name,
                        source,
                        owners,
                        plan_row: Some(row),
                        exec_row: None,
                        first_row: row,
                    },
                    sheet,
                    header,
                    &weeks,
                    &mut warnings,
                );
            }
            consumed_meta_rows.insert(row);
            row += 1;
            continue;
        }

        // F01 角色状态机：逐行驱动，绝不无条件 row += 2，绝不静默覆盖已有 plan/exec。
        let prefix_cols = header.first_day_col.min(scan_end_col);
        let row_has_prefix = (0..prefix_cols).any(|c| !sheet.text(row, c).trim().is_empty());
        let row_has_week =
            (header.first_day_col..scan_end_col).any(|c| !sheet.raw_text(row, c).trim().is_empty());
        if !row_has_prefix && !row_has_week {
            row += 1;
            continue;
        }

        let (role, owner_text) = role_and_owner(sheet, header, row);
        let group_name = group_at_row(sheet, header.col_group, row, &mut last_group_name);
        let code = sheet.text(row, header.col_code).trim().to_string();
        let name = sheet.text(row, header.col_name).trim().to_string();
        let source = sheet.text(row, header.col_source).trim().to_string();
        let raw_code = sheet.raw_text(row, header.col_code).trim().to_string();
        let raw_name = sheet.raw_text(row, header.col_name).trim().to_string();

        match role.as_str() {
            "计划" => {
                let start_new = match current.as_ref() {
                    None => true,
                    Some(cur) => {
                        cur.plan_row.is_some()
                            || (!raw_code.is_empty() && raw_code != cur.code)
                            || (!raw_name.is_empty() && raw_name != cur.name)
                    }
                };
                if start_new {
                    if let Some(previous) = current.take() {
                        push_pending_task(&mut doc, previous, sheet, header, &weeks, &mut warnings);
                    }
                    current = Some(PendingTask {
                        group_name,
                        code,
                        name,
                        source,
                        owners: parse_week_owners(&owner_text),
                        plan_row: Some(row),
                        exec_row: None,
                        first_row: row,
                    });
                } else if let Some(cur) = current.as_mut() {
                    // 无计划行的执行缓冲补上了同任务计划行。
                    cur.plan_row = Some(row);
                    if cur.code.is_empty() {
                        cur.code = code;
                    }
                    if cur.name.is_empty() {
                        cur.name = name;
                    }
                    if cur.source.is_empty() {
                        cur.source = source;
                    }
                    if cur.group_name.is_empty() {
                        cur.group_name = group_name;
                    }
                    merge_owners(&mut cur.owners, &owner_text);
                }
            }
            "执行" => {
                let can_join = current.as_ref().is_some_and(|cur| cur.exec_row.is_none());
                if can_join {
                    if let Some(cur) = current.as_mut() {
                        cur.exec_row = Some(row);
                        if cur.code.is_empty() {
                            cur.code = code;
                        }
                        if cur.name.is_empty() {
                            cur.name = name;
                        }
                        if cur.source.is_empty() {
                            cur.source = source;
                        }
                        if cur.group_name.is_empty() {
                            cur.group_name = group_name;
                        }
                        merge_owners(&mut cur.owners, &owner_text);
                    }
                } else {
                    if let Some(previous) = current.take() {
                        push_pending_task(&mut doc, previous, sheet, header, &weeks, &mut warnings);
                    }
                    warnings.push(row_warning(
                        &sheet.name,
                        row,
                        "状态管理",
                        "「执行」行没有可配对的当前「计划」行（或当前任务已有执行行），已单独保留执行内容不覆盖其它任务",
                    ));
                    current = Some(PendingTask {
                        group_name,
                        code,
                        name,
                        source,
                        owners: parse_week_owners(&owner_text),
                        plan_row: None,
                        exec_row: Some(row),
                        first_row: row,
                    });
                }
            }
            _ => {
                let reason = if role.trim().is_empty() {
                    "缺少「状态管理」（计划/执行）角色标识".to_string()
                } else {
                    format!("「状态管理」列不是计划/执行（「{}」）", role.trim())
                };
                warnings.push(row_warning(
                    &sheet.name,
                    row,
                    "状态管理",
                    format!("{reason}，已跳过该行且不硬塞入计划/执行"),
                ));
            }
        }
        row += 1;
    }
    if let Some(previous) = current.take() {
        push_pending_task(&mut doc, previous, sheet, header, &weeks, &mut warnings);
    }
    if doc.tasks.is_empty() {
        warnings.push(format!(
            "工作表「{}」：没有读到任务行，将导入为空白骨架供继续填写",
            sheet.name
        ));
    }
    Ok(WeeklyImport { doc, warnings })
}

fn import_weekly_single(
    sheet: &Sheet,
    header: &SingleWeekHeader,
    meta_all: Option<&PlanMeta>,
) -> Result<WeeklyImport> {
    let meta = meta_all.filter(|m| m.matches(&sheet.name, KIND_WEEKLY_SINGLE));
    let mut warnings = Vec::new();
    let top_texts = raw_title_texts(sheet, header.row);
    let mut week_start: Option<String> = meta.and_then(|m| {
        if m.week_start.trim().is_empty() {
            None
        } else {
            week::parse_date(m.week_start.trim()).map(|d| week::format_date(week::monday_of(d)))
        }
    });
    if week_start.is_none() {
        for text in &top_texts {
            if let Some(ws) = week::parse_single_week_start(text)
                && week::parse_date(&ws).is_some()
            {
                week_start = Some(ws);
                break;
            }
        }
    }
    if week_start.is_none() && !top_texts.is_empty() {
        let joined = top_texts.join(" ");
        if let Some(ws) = week::parse_single_week_start(&joined)
            && week::parse_date(&ws).is_some()
        {
            week_start = Some(ws);
        }
    }
    let Some(week_start) = week_start else {
        bail!(
            "无法从单周六列简表识别本周周次：标题需写明 ISO 周与日期（如「2026年第45周 2026-11-02～2026-11-08」或「2026年第1周 12-29～01-04」），或文件需带有本程序导出的随附信息"
        );
    };
    let next_week = week::format_date(week::add_days(
        week::parse_date(&week_start).expect("已校验"),
        7,
    ));
    let title = weekly_title(sheet, header.row);
    let mut doc = WeeklyDoc::blank(title);
    if let Some(meta) = meta {
        doc.note = meta.note.clone();
    }

    let scan_start = header.row + 1;
    let row_limit = sheet
        .max_row
        .min(scan_start.saturating_add(MAX_IMPORT_ROWS));
    if sheet.max_row > row_limit {
        warnings.push(format!(
            "工作表「{}」行数过多，仅扫描前 {MAX_IMPORT_ROWS} 行。",
            sheet.name
        ));
    }

    let mut used_meta = vec![false; meta.map(|m| m.weekly_tasks.len()).unwrap_or(0)];
    let mut missing_meta_rows = 0usize;
    for r in scan_start..row_limit {
        let code = header
            .col_code
            .map(|c| sheet.text(r, c).trim().to_string())
            .unwrap_or_default();
        let mut name = sheet.text(r, header.col_name).trim().to_string();
        let req = sheet.text(r, header.col_req).trim().to_string();
        let exec = sheet.text(r, header.col_exec).trim().to_string();
        let next = sheet.text(r, header.col_next).trim().to_string();
        let owners_raw = header
            .col_owner
            .map(|c| sheet.text(r, c))
            .unwrap_or_default();
        let status_text = header
            .col_status_text
            .map(|c| sheet.text(r, c))
            .unwrap_or_default();
        if code.is_empty()
            && name.is_empty()
            && req.is_empty()
            && exec.is_empty()
            && next.is_empty()
            && status_text.trim().is_empty()
        {
            continue;
        }
        if name
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            == "任务名称"
        {
            continue; // 重复表头行
        }
        if name.is_empty() {
            if req.is_empty() && exec.is_empty() && next.is_empty() {
                warnings.push(row_warning(
                    &sheet.name,
                    r,
                    "任务名称",
                    "缺少任务名称，已跳过该行",
                ));
                continue;
            }
            name = "未命名任务".to_string();
            warnings.push(row_warning(
                &sheet.name,
                r,
                "任务名称",
                "缺少任务名称，已记为「未命名任务」",
            ));
        }

        let mut matched_meta_idx: Option<usize> = None;
        if let Some(meta) = meta {
            for (i, wm) in meta.weekly_tasks.iter().enumerate() {
                if !used_meta[i] && wm.row as usize == r {
                    matched_meta_idx = Some(i);
                    break;
                }
            }
            if matched_meta_idx.is_none() {
                for (i, wm) in meta.weekly_tasks.iter().enumerate() {
                    if !used_meta[i] && wm.code.trim() == code && wm.name.trim() == name {
                        matched_meta_idx = Some(i);
                        break;
                    }
                }
            }
        }

        let (group_name, source, fallback_status) =
            if let (Some(meta), Some(idx)) = (meta, matched_meta_idx) {
                used_meta[idx] = true;
                let wm = &meta.weekly_tasks[idx];
                let group_name = if wm.group_name.trim().is_empty() {
                    "未分组".to_string()
                } else {
                    wm.group_name.trim().to_string()
                };
                let status = WeekStatus::from_filter_text(&wm.week_status)
                    .or_else(|| {
                        sheet
                            .fill(r, header.col_exec)
                            .or_else(|| sheet.fill(r, header.col_req))
                            .map(fill_to_status)
                    })
                    .unwrap_or(WeekStatus::None);
                (group_name, wm.source.clone(), status)
            } else {
                missing_meta_rows += 1;
                let status = sheet
                    .fill(r, header.col_exec)
                    .or_else(|| sheet.fill(r, header.col_req))
                    .map(fill_to_status)
                    .unwrap_or(WeekStatus::None);
                ("未分组".to_string(), String::new(), status)
            };
        let status = parse_week_status_cell(&status_text).resolve(fallback_status);

        let group_id = ensure_group(&mut doc, &group_name);
        let task_id = uuid::Uuid::new_v4().to_string();
        doc.tasks.push(WeekTask {
            id: task_id.clone(),
            group_id,
            code,
            name,
            source,
            owners: parse_week_owners(&owners_raw),
            archived: false,
        });
        // 本周条目始终写入（即使三者为空，导入文档中也能按本周键读到这条 entry）。
        doc.entries.push(WeekEntry {
            task_id: task_id.clone(),
            week_start: week_start.clone(),
            plan: req,
            exec,
            status,
        });
        if !next.is_empty() {
            doc.entries.push(WeekEntry {
                task_id,
                week_start: next_week.clone(),
                plan: next,
                exec: String::new(),
                status: WeekStatus::None,
            });
        }
    }
    if missing_meta_rows > 0 {
        warnings.push(format!(
            "工作表「{}」：单周六列表不含组别/来源/状态时按随附信息或默认值恢复，本次有 {missing_meta_rows} 行未匹配到随附信息（组别按「未分组」、来源留空，状态取单元格底色）",
            sheet.name
        ));
    }
    if doc.tasks.is_empty() {
        warnings.push(format!(
            "工作表「{}」：没有读到任务行，将导入为空白骨架供继续填写",
            sheet.name
        ));
    }
    Ok(WeeklyImport { doc, warnings })
}

/// 日号格解析：支持纯数字日号、`YYYY-MM-DD` 日期格式（取日号部分）。
fn parse_day_cell(raw: &str) -> Option<u32> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(date) = week::parse_date(text) {
        return Some(date.day());
    }
    if text.matches('-').count() == 2
        && let Some((_, tail)) = text.rsplit_once('-')
        && let Ok(day) = tail.trim().parse::<u32>()
    {
        return Some(day);
    }
    text.parse::<u32>().ok()
}

/// 标题：找表头上方最长的一段文字，去掉末尾的期间括号。
fn weekly_title(sheet: &Sheet, header_row: usize) -> String {
    let mut best = String::new();
    for r in 0..header_row {
        for c in 0..sheet.max_col.min(MAX_SCAN_COLS) {
            let text = sheet.raw_text(r, c).trim();
            if text.chars().count() > best.chars().count() {
                best = text.to_string();
            }
        }
    }
    if best.is_empty() {
        return "周工作台账".to_string();
    }
    for (open, close) in [('（', '）'), ('(', ')')] {
        if let Some(index) = best.rfind(open) {
            let tail = &best[index..];
            if tail.ends_with(close)
                && (tail.contains('月') || (tail.contains("年第") && tail.contains('周')))
            {
                let head = best[..index].trim();
                if !head.is_empty() {
                    return head.to_string();
                }
            }
        }
    }
    best
}

fn raw_title_texts(sheet: &Sheet, header_row: usize) -> Vec<String> {
    let mut out = Vec::new();
    for r in 0..header_row {
        for c in 0..sheet.max_col.min(MAX_SCAN_COLS) {
            let text = sheet.raw_text(r, c).trim();
            if !text.is_empty() {
                out.push(text.to_string());
            }
        }
    }
    out
}

/// 标题里的 `YYYY年M月` / `YYYY年` 显式年提取（按出现顺序）。
fn find_explicit_year_months(text: &str) -> Vec<(i32, Option<u32>)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out: Vec<(i32, Option<u32>)> = Vec::new();
    let mut i = 0usize;
    while i + 4 <= chars.len() {
        let four: String = chars[i..i + 4].iter().map(|(_, c)| *c).collect();
        if four.chars().all(|c| c.is_ascii_digit()) {
            let year: i32 = match four.parse() {
                Ok(y) if (1900..=2200).contains(&y) => y,
                _ => {
                    i += 1;
                    continue;
                }
            };
            let mut j = i + 4;
            while j < chars.len() && chars[j].1.is_whitespace() {
                j += 1;
            }
            if j < chars.len() && chars[j].1 == '年' {
                j += 1;
                while j < chars.len() && chars[j].1.is_whitespace() {
                    j += 1;
                }
                let m_start = j;
                while j < chars.len() && chars[j].1.is_ascii_digit() {
                    j += 1;
                }
                let month = if j > m_start && j - m_start <= 2 {
                    let digits: String = chars[m_start..j].iter().map(|(_, c)| *c).collect();
                    digits.parse::<u32>().ok().filter(|m| (1..=12).contains(m))
                } else {
                    None
                };
                out.push((year, month));
                i = j;
                continue;
            }
            i += 4;
            continue;
        }
        i += 1;
    }
    out
}

/// 起始年优先级：期间括号里明确的 `YYYY年M月` 起始年 > 标题中 `YYYY年M月` > 月份带显式年 > 标题 `YYYY年`。
fn resolve_period_start_year(
    title_blob: &str,
    months: &[(usize, usize, u32, Option<i32>)],
) -> Option<i32> {
    // 最后一个含「月」的括号（期间括号）。
    let mut parenthetical_period: Option<&str> = None;
    for (index, ch) in title_blob.char_indices() {
        if ch == '（' || ch == '(' {
            let close = if ch == '（' { '）' } else { ')' };
            let rest = &title_blob[index..];
            if let Some(end_rel) = rest.find(close) {
                let seg = &rest[..end_rel + close.len_utf8()];
                if seg.contains('月') {
                    parenthetical_period = Some(seg);
                }
            }
        }
    }
    if let Some(period) = parenthetical_period {
        let found = find_explicit_year_months(period);
        if let Some((year, _)) = found.first() {
            return Some(*year);
        }
    }
    let in_title = find_explicit_year_months(title_blob);
    if let Some((year, _)) = in_title.iter().find(|(_, m)| m.is_some()) {
        return Some(*year);
    }
    if let Some((_, _, _, Some(year))) = months.iter().find(|(_, _, _, y)| y.is_some()) {
        return Some(*year);
    }
    in_title.first().map(|(year, _)| *year)
}

/// 月份带：合并区域或单格里的「2026年11月（日）」/「11月（日）」→
/// (起始列, 结束列, 月, 显式年份)。
fn month_bands(
    sheet: &Sheet,
    header_row: usize,
    first_day_col: usize,
    end_col: usize,
) -> Vec<(usize, usize, u32, Option<i32>)> {
    let mut bands = Vec::new();
    for c in first_day_col..end_col.min(sheet.max_col) {
        let rect = sheet.is_merge_origin(header_row, c);
        let (start, end) = match rect {
            Some(rect) => (rect.c1, rect.c2.min(end_col.saturating_sub(1))),
            None => (c, c),
        };
        if start < c || end < start {
            continue;
        }
        let text = sheet.text(header_row, c);
        if let Some((month, year)) = month_band_of(&text) {
            bands.push((start, end, month, year));
        }
    }
    bands
}

fn month_band_of(text: &str) -> Option<(u32, Option<i32>)> {
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    // 日期格式单元格转出的 ISO 日期「YYYY-MM-DD」。
    if compact.len() >= 7
        && compact.as_bytes()[4] == b'-'
        && compact[..4].bytes().all(|b| b.is_ascii_digit())
        && let Some(rest) = compact.get(5..)
    {
        let month_str: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if let (Ok(year), Ok(month)) = (compact[..4].parse::<i32>(), month_str.parse::<u32>())
            && (1900..=2200).contains(&year)
            && (1..=12).contains(&month)
        {
            return Some((month, Some(year)));
        }
    }
    let month = if let Some(index) = compact.find('月') {
        let prefix = &compact[..index];
        let digits: String = prefix
            .chars()
            .rev()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        digits.parse::<u32>().ok()
    } else {
        let digits: String = compact
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        digits.parse::<u32>().ok()
    }?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let mut years = Vec::new();
    for (year, _) in find_explicit_year_months(&compact) {
        if !years.contains(&year) {
            years.push(year);
        }
    }
    Some((month, years.last().copied()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::xlsx::read::read_workbook;
    use crate::work_plan::xlsx::{ImportedDoc, parse_import};

    fn sample() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/周报表测试样例.xlsx"
        ))
        .expect("样表")
    }

    #[test]
    fn sample_imports_tasks_weeks_and_status() {
        let bytes = sample();
        let sheets = read_workbook(&bytes).unwrap();
        assert!(looks_like_weekly(&sheets));
        let parsed = import_weekly(&sheets).unwrap();
        let doc = parsed.doc;
        assert!(doc.title.starts_with("中心办公室周工作任务统筹推进表"));
        assert_eq!(doc.groups.len(), 4);
        assert!(doc.groups.iter().any(|g| g.name == "教学运行"));
        assert_eq!(doc.tasks.len(), 11, "测试样表 11 条任务");
        let task = doc.tasks.iter().find(|t| t.code == "4-1").expect("4-1");
        assert_eq!(task.name, "消防疏散演练");
        assert_eq!(task.source, "上级通知");
        assert_eq!(task.owners, vec!["赵岚".to_string()]);
        let weeks = doc.used_weeks();
        assert!(weeks.iter().all(|w| w.len() == 10), "{weeks:?}");
        assert!(weeks.contains(&"2026-11-02".to_string()), "{weeks:?}");
        assert!(weeks.contains(&"2026-11-30".to_string()), "{weeks:?}");
        let entry = doc
            .entries
            .iter()
            .find(|e| e.task_id == task.id && e.week_start == "2026-11-02")
            .expect("4-1 在 11-02 周有计划");
        assert_eq!(entry.plan, "制定消防疏散演练方案");
        assert_eq!(entry.exec, "方案完成并报批");
        assert_eq!(entry.status, WeekStatus::Normal);
        assert!(doc.entries.iter().any(|e| e.status == WeekStatus::Watch));
        assert!(doc.entries.iter().any(|e| e.status == WeekStatus::Lag));
    }

    #[test]
    fn lenient_import_skips_bad_week_and_keeps_rest() {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet.write_string(0, 0, "周工作台账 2026年").unwrap();
        for (col, text) in [
            (0u16, "组别"),
            (1, "编号"),
            (2, "任务名称"),
            (3, "任务来源"),
            (4, "状态管理"),
            (5, "责任人"),
        ] {
            sheet.write_string(1, col, text).unwrap();
        }
        sheet.write_string(1, 6, "2026年11月").unwrap();
        sheet.write_string(1, 13, "2026年11月").unwrap();
        let days = [2u32, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        for (offset, day) in days.iter().enumerate() {
            let col = 6 + offset as u16;
            let text = if col == 13 {
                "99".to_string()
            } else {
                day.to_string()
            };
            sheet.write_string(2, col, text).unwrap();
        }
        for (row, role, plan, exec) in [(3u32, "计划", "本周计划", ""), (4, "执行", "", "本周执行")]
        {
            sheet.write_string(row, 0, "工程建设").unwrap();
            sheet.write_string(row, 1, "1-1").unwrap();
            sheet.write_string(row, 2, "示例任务").unwrap();
            sheet.write_string(row, 3, "业务工作").unwrap();
            sheet.write_string(row, 4, role).unwrap();
            sheet.write_string(row, 5, "张三").unwrap();
            if !plan.is_empty() {
                sheet.write_string(row, 6, plan).unwrap();
                sheet.write_string(row, 13, "坏周内容").unwrap();
            }
            if !exec.is_empty() {
                sheet.write_string(row, 6, exec).unwrap();
            }
        }
        let bytes = workbook.save_to_buffer().unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let parsed = import_weekly(&sheets).unwrap();
        assert_eq!(parsed.doc.tasks.len(), 1);
        let task = &parsed.doc.tasks[0];
        let entry = parsed
            .doc
            .entry(&task.id, "2026-11-02")
            .expect("第一周照常导入");
        assert_eq!(entry.plan, "本周计划");
        assert_eq!(entry.exec, "本周执行");
        assert!(
            parsed
                .doc
                .entries
                .iter()
                .all(|e| e.week_start == "2026-11-02"),
            "坏周不能带进脏条目"
        );
        assert!(
            parsed.warnings.iter().any(|line| line.contains("不合法")),
            "坏周应给出提示：{:?}",
            parsed.warnings
        );
    }

    #[test]
    fn export_roundtrip_keeps_plan_exec_status_and_weeks() {
        let sheets = read_workbook(&sample()).unwrap();
        let doc = import_weekly(&sheets).unwrap().doc;
        let weeks = vec![
            "2026-11-02".to_string(),
            "2026-11-09".to_string(),
            "2026-11-30".to_string(),
        ];
        let options = WeeklyExportOptions {
            weeks: weeks.clone(),
            filter: WeeklyFilter::default(),
            current_week: "2026-11-02".to_string(),
        };
        let bytes = export_weekly_xlsx(&doc, &options).unwrap();
        let preview = parse_import(&bytes).unwrap();
        assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
        let ImportedDoc::Weekly(back) = preview.doc else {
            panic!("应识别为周报");
        };
        assert_eq!(back.tasks.len(), doc.tasks.len());
        for (a, b) in doc.tasks.iter().zip(back.tasks.iter()) {
            assert_eq!(
                (&a.code, &a.name, &a.source, &a.owners),
                (&b.code, &b.name, &b.source, &b.owners)
            );
        }
        for week_start in &weeks {
            for task in &doc.tasks {
                let a = doc.entry(&task.id, week_start);
                let b = back
                    .tasks
                    .iter()
                    .find(|t| t.code == task.code && t.name == task.name)
                    .and_then(|t| back.entry(&t.id, week_start));
                if let (Some(a), Some(b)) = (a, b)
                    && !a.is_empty()
                {
                    assert_eq!(
                        a.plan.trim(),
                        b.plan.trim(),
                        "{:?} {} {}",
                        task.code,
                        week_start,
                        a.plan
                    );
                    assert_eq!(a.exec.trim(), b.exec.trim());
                    assert_eq!(a.status, b.status, "{:?} {}", task.code, week_start);
                }
            }
        }
        let sheets = read_workbook(&bytes).unwrap();
        let sheet = sheets.iter().find(|s| s.name == SHEET_NAME_MATRIX).unwrap();
        let header = matrix_header_columns(sheet).unwrap();
        let months = month_bands(sheet, header.row, header.first_day_col, sheet.max_col);
        assert!(months.iter().any(|(_, _, m, _)| *m == 11));
        assert!(months.iter().any(|(_, _, m, _)| *m == 12));
    }

    #[test]
    fn single_week_view_uses_next_week_plan() {
        let sheets = read_workbook(&sample()).unwrap();
        let mut doc = import_weekly(&sheets).unwrap().doc;
        let task = doc.tasks[0].clone();
        doc.entry_mut(&task.id, "2026-11-02").plan = "本周计划".into();
        doc.entry_mut(&task.id, "2026-11-02").exec = "本周执行".into();
        doc.entry_mut(&task.id, "2026-11-09").plan = "下周计划".into();
        let bytes = export_single_week_xlsx(&doc, "2026-11-02", &WeeklyFilter::default()).unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let sheet = sheets.iter().find(|s| s.name == SHEET_NAME_SINGLE).unwrap();
        assert_eq!(sheet.text(1, 4), "本周情况");
        let row = (2..sheet.max_row)
            .find(|r| sheet.text(*r, 0) == task.code && sheet.text(*r, 1) == task.name)
            .expect("导出的任务行");
        assert_eq!(sheet.text(row, 2), "本周计划");
        assert_eq!(sheet.text(row, 4), "本周执行");
        assert_eq!(sheet.text(row, 5), "下周计划");
    }

    #[test]
    fn single_week_seven_col_status_roundtrip_and_text_beats_color_and_meta() {
        let mut doc = WeeklyDoc::blank("七列状态回导测试");
        doc.groups.push(WeekGroup {
            id: "g1".into(),
            name: "教学".into(),
        });
        let cases = [
            ("t1", "1-1", WeekStatus::Normal),
            ("t2", "1-2", WeekStatus::Watch),
            ("t3", "1-3", WeekStatus::Lag),
            ("t4", "1-4", WeekStatus::None),
        ];
        for (id, code, status) in cases {
            doc.tasks.push(WeekTask {
                id: id.into(),
                group_id: "g1".into(),
                code: code.into(),
                name: format!("任务{code}"),
                source: "来源".into(),
                owners: vec!["张三".into()],
                archived: false,
            });
            doc.entries.push(WeekEntry {
                task_id: id.into(),
                week_start: "2026-11-02".into(),
                plan: format!("计划{code}"),
                exec: format!("执行{code}"),
                status,
            });
        }

        let bytes = export_single_week_xlsx(&doc, "2026-11-02", &WeeklyFilter::default()).unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        assert!(looks_like_weekly(&sheets), "七列单周导出必须可被识别");
        let visible = sheets.iter().find(|s| s.name == SHEET_NAME_SINGLE).unwrap();
        assert_eq!(visible.raw_text(1, 6), "状态");
        assert_eq!(visible.raw_text(2, 6), "正常");
        assert_eq!(visible.raw_text(3, 6), "关注");
        assert_eq!(visible.raw_text(4, 6), "滞后");
        assert_eq!(visible.raw_text(5, 6), "未评");

        let preview = parse_import(&bytes).unwrap();
        assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
        let ImportedDoc::Weekly(back) = preview.doc else {
            panic!()
        };
        for (code, expected_status) in [
            ("1-1", WeekStatus::Normal),
            ("1-2", WeekStatus::Watch),
            ("1-3", WeekStatus::Lag),
            ("1-4", WeekStatus::None),
        ] {
            let t = back.tasks.iter().find(|t| t.code == code).unwrap();
            assert_eq!(
                back.entry(&t.id, "2026-11-02").unwrap().status,
                expected_status,
                "{code} 状态往返必须一致"
            );
        }

        let mut edited_sheets = read_workbook(&bytes).unwrap();
        {
            let sheet = edited_sheets
                .iter_mut()
                .find(|s| s.name == SHEET_NAME_SINGLE)
                .unwrap();
            sheet.cells.get_mut(&(2, 6)).unwrap().text = std::sync::Arc::from("未评");
            sheet.cells.get_mut(&(5, 6)).unwrap().text = std::sync::Arc::from("滞后");
            sheet.cells.get_mut(&(3, 6)).unwrap().text = std::sync::Arc::from("");
        }
        let edited_preview = super::super::parse_import_sheets(edited_sheets, Vec::new()).unwrap();
        let ImportedDoc::Weekly(edited_back) = edited_preview.doc else {
            panic!()
        };
        let find_status = |code: &str| {
            let t = edited_back.tasks.iter().find(|t| t.code == code).unwrap();
            edited_back.entry(&t.id, "2026-11-02").unwrap().status
        };
        assert_eq!(
            find_status("1-1"),
            WeekStatus::None,
            "显式「未评」优先于绿底与 meta"
        );
        assert_eq!(find_status("1-4"), WeekStatus::Lag, "显式「滞后」优先生效");
        assert_eq!(
            find_status("1-2"),
            WeekStatus::Watch,
            "状态格留空回退 meta/底色"
        );
    }

    #[test]
    fn single_week_export_empty_filter_bails_with_clear_message() {
        let doc = crate::work_plan::xlsx::synthetic_weekly();
        let impossible = WeeklyFilter {
            keyword: "绝不存在的关键词XYZ".into(),
            ..Default::default()
        };
        let err = export_single_week_xlsx(&doc, "2026-11-02", &impossible).unwrap_err();
        assert!(
            format!("{err:#}").contains("当前筛选没有匹配的任务"),
            "报错应给出明确中文提示：{err:#}"
        );

        let empty_doc = WeeklyDoc::blank("空台账");
        assert!(
            export_single_week_xlsx(&empty_doc, "2026-11-02", &WeeklyFilter::default()).is_err(),
            "没有任何可写任务行时同样拒绝导出空表"
        );

        assert!(
            export_single_week_xlsx(&doc, "2026-11-02", &WeeklyFilter::default()).is_ok(),
            "有匹配任务时正常导出"
        );
    }

    fn write_matrix_base(title: &str) -> Workbook {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet.write_string(0, 0, title).unwrap();
        for (col, text) in [
            (0u16, "组别"),
            (1, "编号"),
            (2, "任务名称"),
            (3, "任务来源"),
            (4, "状态管理"),
            (5, "责任人"),
        ] {
            sheet.write_string(1, col, text).unwrap();
        }
        sheet
            .merge_range(1, 6, 1, 12, "2026年11月", &Format::new())
            .unwrap();
        let days = [2u32, 3, 4, 5, 6, 7, 8];
        for (offset, day) in days.iter().enumerate() {
            sheet
                .write_string(2, 6 + offset as u16, day.to_string())
                .unwrap();
        }
        workbook
    }

    #[test]
    fn role_state_machine_keeps_consecutive_plans_execs_and_notes() {
        let mut workbook = write_matrix_base("周工作台账（2026年11月）");
        {
            let sheet = workbook.worksheet_from_index(0).unwrap();
            // r3: 计划甲（单行）
            sheet.write_string(3, 0, "教学 运行").unwrap();
            sheet.write_string(3, 1, "1-1").unwrap();
            sheet.write_string(3, 2, "任务甲").unwrap();
            sheet.write_string(3, 3, "来源甲").unwrap();
            sheet.write_string(3, 4, "计划").unwrap();
            sheet.write_string(3, 5, "张三、李四").unwrap();
            sheet.write_string(3, 6, "计划甲").unwrap();
            // r4: 连续第二个计划行 -> 必须另起任务乙
            sheet.write_string(4, 1, "1-2").unwrap();
            sheet.write_string(4, 2, "任务乙").unwrap();
            sheet.write_string(4, 3, "来源乙").unwrap();
            sheet.write_string(4, 4, "计划").unwrap();
            sheet.write_string(4, 5, "王五, 赵六").unwrap();
            sheet.write_string(4, 6, "计划乙").unwrap();
            // r5: 执行乙归入任务乙
            sheet.write_string(5, 4, "执行").unwrap();
            sheet.write_string(5, 6, "执行乙").unwrap();
            // r6/r7: 连续两个执行行，不得互吞
            sheet.write_string(6, 1, "9-1").unwrap();
            sheet.write_string(6, 2, "孤执一").unwrap();
            sheet.write_string(6, 4, "执行").unwrap();
            sheet.write_string(6, 5, "孙一").unwrap();
            sheet.write_string(6, 6, "孤执行一").unwrap();
            sheet.write_string(7, 1, "9-2").unwrap();
            sheet.write_string(7, 2, "孤执二").unwrap();
            sheet.write_string(7, 4, "执行").unwrap();
            sheet.write_string(7, 5, "赵二").unwrap();
            sheet.write_string(7, 6, "孤执行二").unwrap();
            // r8: 非计划/执行说明行 -> 带行号告警并跳过
            sheet.write_string(8, 4, "备注").unwrap();
            sheet.write_string(8, 6, "底部说明文字").unwrap();
        }
        let bytes = workbook.save_to_buffer().unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let parsed = import_weekly(&sheets).unwrap();
        assert_eq!(
            parsed.doc.tasks.len(),
            4,
            "2 个计划单行 + 2 个孤立执行行，说明行不成任务：{:#?}",
            parsed
                .doc
                .tasks
                .iter()
                .map(|t| (&t.code, &t.name))
                .collect::<Vec<_>>()
        );
        let t1 = parsed.doc.tasks.iter().find(|t| t.code == "1-1").unwrap();
        let t2 = parsed.doc.tasks.iter().find(|t| t.code == "1-2").unwrap();
        let e1 = parsed.doc.entry(&t1.id, "2026-11-02").expect("t1 计划");
        assert_eq!(e1.plan, "计划甲");
        assert_eq!(e1.exec, "");
        assert_eq!(t1.owners, vec!["张三".to_string(), "李四".to_string()]);
        assert_eq!(
            parsed.doc.group_name(&t1.group_id),
            "教学 运行",
            "组名内部空格保留"
        );

        let e2 = parsed.doc.entry(&t2.id, "2026-11-02").expect("t2 计划执行");
        assert_eq!(e2.plan, "计划乙");
        assert_eq!(e2.exec, "执行乙");
        assert_eq!(t2.owners, vec!["王五".to_string(), "赵六".to_string()]);

        let x1 = parsed.doc.tasks.iter().find(|t| t.code == "9-1").unwrap();
        let x2 = parsed.doc.tasks.iter().find(|t| t.code == "9-2").unwrap();
        assert_eq!(
            parsed.doc.entry(&x1.id, "2026-11-02").unwrap().exec,
            "孤执行一"
        );
        assert_eq!(
            parsed.doc.entry(&x2.id, "2026-11-02").unwrap().exec,
            "孤执行二"
        );

        assert!(
            parsed
                .warnings
                .iter()
                .any(|w| w.contains("第 9 行") && w.contains("不是计划/执行"))
        );
        assert!(
            parsed
                .warnings
                .iter()
                .any(|w| w.contains("执行") && w.contains("已单独保留"))
        );
    }

    #[test]
    fn role_state_machine_swapped_owner_and_role_cells_still_work() {
        let mut workbook = write_matrix_base("周工作台账（2026年11月）");
        {
            let sheet = workbook.worksheet_from_index(0).unwrap();
            sheet.write_string(3, 1, "1").unwrap();
            sheet.write_string(3, 2, "错位任务").unwrap();
            sheet.write_string(3, 4, "张三").unwrap();
            sheet.write_string(3, 5, "计划").unwrap();
            sheet.write_string(3, 6, "错位计划").unwrap();
            sheet.write_string(4, 4, "张三").unwrap();
            sheet.write_string(4, 5, "执行").unwrap();
            sheet.write_string(4, 6, "错位执行").unwrap();
        }
        let bytes = workbook.save_to_buffer().unwrap();
        let parsed = import_weekly(&read_workbook(&bytes).unwrap()).unwrap();
        assert_eq!(parsed.doc.tasks.len(), 1);
        assert_eq!(parsed.doc.tasks[0].owners, vec!["张三".to_string()]);
        let e = parsed
            .doc
            .entry(&parsed.doc.tasks[0].id, "2026-11-02")
            .unwrap();
        assert_eq!(e.plan, "错位计划");
        assert_eq!(e.exec, "错位执行");
    }

    #[test]
    fn single_week_roundtrip_with_meta_restores_plan_exec_next_owners_and_group() {
        let mut doc = WeeklyDoc::blank("单周回导测试计划");
        doc.note = "单周备注".to_string();
        doc.groups.push(WeekGroup {
            id: "g1".into(),
            name: "教学运行".into(),
        });
        doc.tasks.push(WeekTask {
            id: "t1".into(),
            group_id: "g1".into(),
            code: "1-1".into(),
            name: "课表任务".into(),
            source: "年度要点".into(),
            owners: vec!["张三".into(), "李四（教务）".into()],
            archived: false,
        });
        doc.tasks.push(WeekTask {
            id: "t2".into(),
            group_id: "g1".into(),
            code: "1-2".into(),
            name: "考试任务".into(),
            source: "业务工作".into(),
            owners: vec!["王五、赵六".into()],
            archived: false,
        });
        doc.entries.push(WeekEntry {
            task_id: "t1".into(),
            week_start: "2026-11-02".into(),
            plan: "本周计划内容".into(),
            exec: "本周执行情况".into(),
            status: WeekStatus::Watch,
        });
        doc.entries.push(WeekEntry {
            task_id: "t1".into(),
            week_start: "2026-11-09".into(),
            plan: "下周计划内容".into(),
            exec: String::new(),
            status: WeekStatus::None,
        });
        doc.entries.push(WeekEntry {
            task_id: "t2".into(),
            week_start: "2026-11-02".into(),
            plan: "t2本周要求".into(),
            exec: "t2本周情况".into(),
            status: WeekStatus::Lag,
        });

        let bytes = export_single_week_xlsx(&doc, "2026-11-02", &WeeklyFilter::default()).unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        assert!(sheets.iter().any(|s| s.name == SHEET_NAME_SINGLE));
        assert!(
            sheets
                .iter()
                .any(|s| s.name == super::super::meta::META_SHEET_NAME && s.hidden)
        );
        assert!(
            sheets
                .iter()
                .find(|s| s.name == SHEET_NAME_SINGLE)
                .unwrap()
                .raw_text(0, 0)
                .contains("2026-11-02～2026-11-08")
        );

        let preview = parse_import(&bytes).unwrap();
        assert!(
            preview.warnings.is_empty(),
            "有 meta 的单周回导不应有提示：{:?}",
            preview.warnings
        );
        let ImportedDoc::Weekly(back) = preview.doc else {
            panic!("单周表必须能被 parse_import 识别为周台账");
        };
        assert_eq!(back.title, "单周回导测试计划");
        assert_eq!(back.tasks.len(), 2);
        let t1 = back.tasks.iter().find(|t| t.code == "1-1").unwrap();
        assert_eq!(t1.source, "年度要点");
        assert_eq!(back.group_name(&t1.group_id), "教学运行");
        assert_eq!(
            t1.owners,
            vec!["张三".to_string(), "李四（教务）".to_string()]
        );
        let e_now = back.entry(&t1.id, "2026-11-02").expect("本周 entry");
        assert_eq!(e_now.plan, "本周计划内容");
        assert_eq!(e_now.exec, "本周执行情况");
        assert_eq!(e_now.status, WeekStatus::Watch);
        let e_next = back
            .entry(&t1.id, "2026-11-09")
            .expect("下周 entry 落在 week+7");
        assert_eq!(e_next.plan, "下周计划内容");

        let t2 = back.tasks.iter().find(|t| t.code == "1-2").unwrap();
        assert_eq!(t2.owners, vec!["王五".to_string(), "赵六".to_string()]);
        assert_eq!(
            back.entry(&t2.id, "2026-11-02").unwrap().status,
            WeekStatus::Lag
        );
    }

    #[test]
    fn single_week_without_meta_parses_cross_year_iso_week_and_warns_defaults() {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet
            .write_string(0, 0, "年度计划（2026年第1周 12-29～01-04）")
            .unwrap();
        for (col, text) in [
            (0u16, "序号"),
            (1, "任务名称"),
            (2, "任务要求"),
            (3, "负责人"),
            (4, "本周情况"),
            (5, "下周计划"),
        ] {
            sheet.write_string(1, col, text).unwrap();
        }
        sheet.write_string(2, 0, "A1").unwrap();
        sheet.write_string(2, 1, "跨年任务").unwrap();
        sheet.write_string(2, 2, "年末计划").unwrap();
        sheet.write_string(2, 3, "张三、李四").unwrap();
        let green_fmt = Format::new().set_background_color(0x92D050);
        sheet
            .write_string_with_format(2, 4, "年末执行", &green_fmt)
            .unwrap();
        sheet.write_string(2, 5, "新年计划").unwrap();
        let bytes = workbook.save_to_buffer().unwrap();
        assert!(looks_like_weekly(&read_workbook(&bytes).unwrap()));
        let preview = parse_import(&bytes).unwrap();
        let ImportedDoc::Weekly(back) = preview.doc else {
            panic!("手写六列也应识别为周报");
        };
        assert_eq!(back.tasks.len(), 1);
        let task = &back.tasks[0];
        assert_eq!(task.owners, vec!["张三".to_string(), "李四".to_string()]);
        assert_eq!(back.group_name(&task.group_id), "未分组");
        assert_eq!(task.source, "");
        let cur = back
            .entry(&task.id, "2025-12-29")
            .expect("2026 年第 1 周周一是 2025-12-29");
        assert_eq!(cur.plan, "年末计划");
        assert_eq!(cur.exec, "年末执行");
        assert_eq!(cur.status, WeekStatus::Normal, "无 meta 时状态取单元格底色");
        let next = back
            .entry(&task.id, "2026-01-05")
            .expect("下周是跨年后的 2026-01-05");
        assert_eq!(next.plan, "新年计划");
        assert!(
            preview
                .warnings
                .iter()
                .any(|w| w.contains("单周六列表不含组别/来源/状态时按随附信息或默认值恢复"))
        );

        // 没有 meta 且标题无周次信息时给明确错误，绝不静默用今年。
        let mut no_week = Workbook::new();
        let s2 = no_week.add_worksheet();
        s2.write_string(0, 0, "普通工作安排").unwrap();
        for (col, text) in SINGLE_HEADERS.iter().enumerate() {
            s2.write_string(1, col as u16, *text).unwrap();
        }
        s2.write_string(2, 1, "某任务").unwrap();
        let bytes2 = no_week.save_to_buffer().unwrap();
        let err = parse_import(&bytes2).unwrap_err();
        assert!(format!("{err:#}").contains("周次"), "{err:#}");
    }

    #[test]
    fn weekly_year_resolution_handles_academic_year_and_cross_year() {
        // 学年标题：不能把 2025 当作 2026 年 1 月的年份。
        let mut wb1 = Workbook::new();
        let s1 = wb1.add_worksheet();
        s1.write_string(0, 0, "2025-2026学年第一学期周工作安排（2026年1月-3月）")
            .unwrap();
        for (col, text) in [
            (0u16, "组别"),
            (1, "编号"),
            (2, "任务名称"),
            (3, "任务来源"),
            (4, "状态管理"),
            (5, "责任人"),
        ] {
            s1.write_string(1, col, text).unwrap();
        }
        s1.merge_range(1, 6, 1, 19, "1月", &Format::new()).unwrap();
        let days1: Vec<u32> = (5..=18).collect();
        for (off, d) in days1.iter().enumerate() {
            s1.write_string(2, 6 + off as u16, d.to_string()).unwrap();
        }
        s1.write_string(3, 1, "1").unwrap();
        s1.write_string(3, 2, "一月任务").unwrap();
        s1.write_string(3, 4, "计划").unwrap();
        s1.write_string(3, 6, "首周计划").unwrap();
        s1.write_string(3, 13, "次周计划").unwrap();
        let bytes1 = wb1.save_to_buffer().unwrap();
        let ImportedDoc::Weekly(doc1) = parse_import(&bytes1).unwrap().doc else {
            panic!()
        };
        let t1 = &doc1.tasks[0];
        assert_eq!(
            doc1.entry(&t1.id, "2026-01-05").unwrap().plan,
            "首周计划",
            "学年标题首周必须是 2026-01-05"
        );
        assert_eq!(doc1.entry(&t1.id, "2026-01-12").unwrap().plan, "次周计划");

        // 跨年标题：2025年12月-2026年1月。
        let mut wb2 = Workbook::new();
        let s2 = wb2.add_worksheet();
        s2.write_string(0, 0, "期末安排（2025年12月-2026年1月）")
            .unwrap();
        for (col, text) in [
            (0u16, "组别"),
            (1, "编号"),
            (2, "任务名称"),
            (3, "任务来源"),
            (4, "状态管理"),
            (5, "责任人"),
        ] {
            s2.write_string(1, col, text).unwrap();
        }
        s2.merge_range(1, 6, 1, 12, "12月", &Format::new()).unwrap();
        s2.merge_range(1, 13, 1, 19, "1月", &Format::new()).unwrap();
        let days2: Vec<u32> = vec![29, 30, 31, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        for (off, d) in days2.iter().enumerate() {
            s2.write_string(2, 6 + off as u16, d.to_string()).unwrap();
        }
        s2.write_string(3, 1, "1").unwrap();
        s2.write_string(3, 2, "跨年任务").unwrap();
        s2.write_string(3, 4, "计划").unwrap();
        s2.write_string(3, 6, "十二月计划").unwrap();
        s2.write_string(3, 13, "一月计划").unwrap();
        let bytes2 = wb2.save_to_buffer().unwrap();
        let ImportedDoc::Weekly(doc2) = parse_import(&bytes2).unwrap().doc else {
            panic!()
        };
        let t2 = &doc2.tasks[0];
        assert_eq!(doc2.entry(&t2.id, "2025-12-29").unwrap().plan, "十二月计划");
        assert_eq!(doc2.entry(&t2.id, "2026-01-05").unwrap().plan, "一月计划");
    }

    #[test]
    fn weekly_filter_matches_in_week_group_owner_status_keyword() {
        let mut doc = WeeklyDoc::blank("筛选单测");
        doc.groups.push(WeekGroup {
            id: "g1".into(),
            name: "教学组".into(),
        });
        doc.groups.push(WeekGroup {
            id: "g2".into(),
            name: "后勤组".into(),
        });
        let tasks = vec![
            WeekTask {
                id: "t1".into(),
                group_id: "g1".into(),
                code: "ABC-1".into(),
                name: "排课".into(),
                source: "Notice".into(),
                owners: vec!["王敏".into()],
                archived: false,
            },
            WeekTask {
                id: "t2".into(),
                group_id: "g1".into(),
                code: "B2".into(),
                name: "考务".into(),
                source: "部门计划".into(),
                owners: vec!["王敏华".into()],
                archived: false,
            },
            WeekTask {
                id: "t3".into(),
                group_id: "g2".into(),
                code: "C3".into(),
                name: "维修".into(),
                source: "后勤".into(),
                owners: vec![],
                archived: false,
            },
            WeekTask {
                id: "t4".into(),
                group_id: "ghost-group".into(),
                code: "D4".into(),
                name: "孤儿组任务".into(),
                source: "".into(),
                owners: vec!["张伟（教务处）".into()],
                archived: false,
            },
            WeekTask {
                id: "t5".into(),
                group_id: "g1".into(),
                code: "E5".into(),
                name: "归档任务".into(),
                source: "".into(),
                owners: vec![],
                archived: true,
            },
        ];
        doc.tasks = tasks;
        doc.entries.push(WeekEntry {
            task_id: "t1".into(),
            week_start: "2026-11-02".into(),
            plan: "本周排课方案".into(),
            exec: "已排课执行".into(),
            status: WeekStatus::Normal,
        });
        doc.entries.push(WeekEntry {
            task_id: "t1".into(),
            week_start: "2026-11-09".into(),
            plan: "下周调整课表".into(),
            exec: String::new(),
            status: WeekStatus::Lag,
        });
        doc.entries.push(WeekEntry {
            task_id: "t2".into(),
            week_start: "2026-11-02".into(),
            plan: "考务安排".into(),
            exec: "".into(),
            status: WeekStatus::Watch,
        });
        doc.entries.push(WeekEntry {
            task_id: "t3".into(),
            week_start: "2026-11-02".into(),
            plan: "水电检修".into(),
            exec: "".into(),
            status: WeekStatus::Lag,
        });
        let w = "2026-11-02";
        let next_w = "2026-11-09";
        let t = |id: &str| doc.tasks.iter().find(|t| t.id == id).unwrap();

        assert!(
            WeeklyFilter {
                group_id: "g1".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w)
        );
        assert!(
            !WeeklyFilter {
                group_id: "g1".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t3"), w)
        );
        let ungrouped = WeeklyFilter {
            group_id: UNGROUPED_GROUP_KEY.into(),
            ..Default::default()
        };
        assert!(
            ungrouped.matches_in_week(&doc, t("t4"), w),
            "孤儿 group_id 规范为未分组"
        );
        assert!(!ungrouped.matches_in_week(&doc, t("t1"), w));
        assert!(
            ungrouped.matches_in_week(&doc, t("t4"), w)
                && !WeeklyFilter {
                    group_id: "ghost-group".into(),
                    ..Default::default()
                }
                .matches_in_week(&doc, t("t4"), w),
            "孤儿组不能按幽灵 group_id 精确匹配"
        );

        assert!(
            WeeklyFilter {
                group: "后勤".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t3"), w)
        );
        assert!(
            WeeklyFilter {
                source: "notice".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w),
            "大小写无关"
        );

        let exact_wangmin = WeeklyFilter {
            owner_exact: owner_identity_key("王敏"),
            ..Default::default()
        };
        assert!(exact_wangmin.matches_in_week(&doc, t("t1"), w));
        assert!(
            !exact_wangmin.matches_in_week(&doc, t("t2"), w),
            "王敏 不得 contains 串到 王敏华"
        );
        assert!(
            WeeklyFilter {
                owner_exact: UNASSIGNED_OWNER_KEY.into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t3"), w)
        );
        assert!(
            !WeeklyFilter {
                owner_exact: UNASSIGNED_OWNER_KEY.into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w)
        );
        let multi_owner_task = WeekTask {
            owners: vec!["张三、李四".into()],
            ..Default::default()
        };
        assert!(
            WeeklyFilter {
                owner: "李四".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, &multi_owner_task, w)
        );

        assert!(
            WeeklyFilter {
                week_status: "正常".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w)
        );
        assert!(
            !WeeklyFilter {
                week_status: "正常".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), next_w)
        );
        assert!(
            WeeklyFilter {
                week_status: "滞后".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), next_w)
        );
        assert!(
            WeeklyFilter {
                week_status: "未评".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t4"), w)
        );
        assert!(
            WeeklyFilter {
                week_status: "关注".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t2"), w)
        );

        // keyword 覆盖本周 plan/exec 与下周 plan，以及组别、编号、任务名、来源、负责人，大小写无关。
        assert!(
            WeeklyFilter {
                keyword: "调整课表".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w),
            "下周 plan 关键词命中"
        );
        assert!(
            WeeklyFilter {
                keyword: "已排课执行".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w),
            "本周 exec 关键词命中"
        );
        assert!(
            WeeklyFilter {
                keyword: "abc-1".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w),
            "编号大小写无关"
        );
        assert!(
            WeeklyFilter {
                keyword: "教学组".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w)
        );
        assert!(
            WeeklyFilter {
                keyword: "王敏".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t1"), w)
        );

        assert!(
            !WeeklyFilter {
                group_id: "g1".into(),
                ..Default::default()
            }
            .matches_in_week(&doc, t("t5"), w),
            "归档任务排除"
        );

        // 新增字段均参与 is_empty。
        assert!(
            !WeeklyFilter {
                group_id: "g1".into(),
                ..Default::default()
            }
            .is_empty()
        );
        assert!(
            !WeeklyFilter {
                owner_exact: "x".into(),
                ..Default::default()
            }
            .is_empty()
        );
        assert!(
            !WeeklyFilter {
                week_status: "正常".into(),
                ..Default::default()
            }
            .is_empty()
        );

        // 旧 matches 兼容：week_status 在任一填报周匹配即可。
        assert!(
            WeeklyFilter {
                week_status: "滞后".into(),
                ..Default::default()
            }
            .matches(&doc, t("t1"))
        );
    }

    #[test]
    fn weekly_export_scope_and_filter_match_in_week_subset() {
        let mut doc = WeeklyDoc::blank("导出筛选一致性");
        doc.groups.push(WeekGroup {
            id: "g1".into(),
            name: "组一".into(),
        });
        doc.groups.push(WeekGroup {
            id: "g2".into(),
            name: "组二".into(),
        });
        let statuses = [
            WeekStatus::Normal,
            WeekStatus::Watch,
            WeekStatus::Lag,
            WeekStatus::None,
        ];
        for (gi, gid) in ["g1", "g2"].iter().enumerate() {
            for (si, status) in statuses.iter().enumerate() {
                let id = format!("t-{gi}-{si}");
                doc.tasks.push(WeekTask {
                    id: id.clone(),
                    group_id: (*gid).into(),
                    code: format!("{}-{}", gi + 1, si + 1),
                    name: format!("组{}状态{}任务", gi + 1, si),
                    source: "测试".into(),
                    owners: vec!["张三".into()],
                    archived: false,
                });
                // 第 2 周刻意给不同状态，验证导出用 current_week 判状态而不是第一周。
                let second_status = if *status == WeekStatus::Normal {
                    WeekStatus::Lag
                } else {
                    WeekStatus::Normal
                };
                doc.entries.push(WeekEntry {
                    task_id: id.clone(),
                    week_start: "2026-11-02".into(),
                    plan: format!("首周计划-{gi}-{si}"),
                    exec: "执行".into(),
                    status: *status,
                });
                doc.entries.push(WeekEntry {
                    task_id: id,
                    week_start: "2026-11-09".into(),
                    plan: format!("次周计划-{gi}-{si}"),
                    exec: "".into(),
                    status: second_status,
                });
            }
        }

        let filter = WeeklyFilter {
            group_id: "g2".into(),
            week_status: "正常".into(),
            ..Default::default()
        };
        assert!(!filter.is_empty());
        let eval_week = "2026-11-09";
        let expected: Vec<String> = doc
            .tasks
            .iter()
            .filter(|t| filter.matches_in_week(&doc, t, eval_week))
            .map(|t| t.code.clone())
            .collect();
        assert!(
            !expected.is_empty() && expected.len() < doc.tasks.len(),
            "应筛出部分子集：{expected:?}"
        );

        // 勾选 2 周，但状态按 current_week = 2026-11-09 筛。
        let bytes = export_weekly_xlsx(
            &doc,
            &WeeklyExportOptions {
                weeks: vec!["2026-11-02".into(), "2026-11-09".into()],
                filter: filter.clone(),
                current_week: eval_week.into(),
            },
        )
        .unwrap();
        let preview = parse_import(&bytes).unwrap();
        assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
        let ImportedDoc::Weekly(back) = preview.doc else {
            panic!()
        };
        let mut got_codes: Vec<String> = back.tasks.iter().map(|t| t.code.clone()).collect();
        got_codes.sort();
        let mut want_codes = expected.clone();
        want_codes.sort();
        assert_eq!(
            got_codes, want_codes,
            "导出任务集必须与 UI matches_in_week 当前周筛选集一致"
        );
        // 矩阵仍导出勾选的所有周。
        for task in &back.tasks {
            assert!(
                back.entry(&task.id, "2026-11-02").is_some()
                    || back.entry(&task.id, "2026-11-09").is_some()
            );
        }

        // 单周导出筛选同样走 matches_in_week。
        let single_bytes = export_single_week_xlsx(&doc, eval_week, &filter).unwrap();
        let ImportedDoc::Weekly(single_back) = parse_import(&single_bytes).unwrap().doc else {
            panic!()
        };
        let mut single_codes: Vec<String> =
            single_back.tasks.iter().map(|t| t.code.clone()).collect();
        single_codes.sort();
        assert_eq!(single_codes, want_codes, "单周导出也用 matches_in_week");

        // 筛不出任何任务时矩阵导出报错不生成空表。
        let impossible = WeeklyFilter {
            group_id: "g2".into(),
            week_status: "正常".into(),
            keyword: "绝无仅有".into(),
            ..Default::default()
        };
        assert!(
            export_weekly_xlsx(
                &doc,
                &WeeklyExportOptions {
                    weeks: vec!["2026-11-02".into()],
                    filter: impossible,
                    current_week: "2026-11-02".into()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn matrix_meta_pairs_and_note_survive_user_inserted_rows_and_blank_table_is_skeleton() {
        let mut doc = WeeklyDoc::blank("矩阵备注测试");
        doc.note = "矩阵文档备注".to_string();
        let sheets = read_workbook(&sample()).unwrap();
        let base_doc = import_weekly(&sheets).unwrap().doc;
        doc.groups = base_doc.groups.clone();
        doc.tasks = base_doc.tasks.iter().take(4).cloned().collect();
        doc.entries = base_doc
            .entries
            .iter()
            .filter(|e| doc.tasks.iter().any(|t| t.id == e.task_id))
            .cloned()
            .collect();
        let bytes = export_weekly_xlsx(
            &doc,
            &WeeklyExportOptions {
                weeks: vec!["2026-11-02".into(), "2026-11-09".into()],
                filter: WeeklyFilter::default(),
                current_week: "2026-11-02".into(),
            },
        )
        .unwrap();
        let ImportedDoc::Weekly(back) = parse_import(&bytes).unwrap().doc else {
            panic!()
        };
        assert_eq!(back.note, "矩阵文档备注");
        assert_eq!(back.tasks.len(), 4);

        // 空表口径：表头有效但 0 任务行 -> Ok 空白骨架 + 明确提示；day_columns 非 7 倍数给残列提示并忽略远端杂散列。
        let mut wb = Workbook::new();
        let s = wb.add_worksheet();
        s.write_string(0, 0, "空周表 2026年11月").unwrap();
        for (col, text) in FIXED_HEADERS.iter().enumerate() {
            s.write_string(1, col as u16, *text).unwrap();
        }
        s.write_string(1, 6, "2026年11月").unwrap();
        s.write_string(1, 13, "2026年11月").unwrap();
        for c in 0..16u16 {
            s.write_string(2, 6 + c, (2 + c as u32).to_string())
                .unwrap();
        }
        s.write_string(10, 200, "远端杂散备注").unwrap();
        let bytes = wb.save_to_buffer().unwrap();
        let preview = parse_import(&bytes).unwrap();
        assert!(
            preview
                .warnings
                .iter()
                .any(|w| w.contains("不是 7 的整数倍") && w.contains("2")),
            "{:?}",
            preview.warnings
        );
        assert!(
            preview
                .warnings
                .iter()
                .any(|w| w.contains("没有读到任务行，将导入为空白骨架供继续填写")),
            "{:?}",
            preview.warnings
        );
        let ImportedDoc::Weekly(empty_doc) = preview.doc else {
            panic!()
        };
        assert_eq!(empty_doc.tasks.len(), 0);
    }
}
