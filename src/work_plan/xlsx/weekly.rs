//! 周工作台账的 Excel 报表导出与导入。
//!
//! 版式照着 `examples/工作计划_周报表_测试样例.xlsx`：左上角三色图例、标题带期间、左固定列（组别 /
//! 编号 / 任务名称 / 任务来源 / 状态管理 / 责任人）、后面按勾选的周铺开日列（周一至
//! 周日，上层自动按月份合并），每个任务占「计划」「执行」两行，每周七列合并写一段文字，
//! 状态用三色底色表示。导入按同一版式还原。

use super::read::Sheet;
use crate::time_util::Datelike;
use crate::work_plan::model::*;
use crate::work_plan::week;
use anyhow::{Context, Result, bail};
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook};

const FIXED_HEADERS: [&str; 6] = ["组别", "编号", "任务名称", "任务来源", "状态管理", "责任人"];
const FIXED_WIDTHS: [f64; 6] = [8.67, 11.88, 21.33, 14.22, 10.33, 12.78];
const DAY_WIDTH: f64 = 9.0;

/// 周报表导出筛选：空表示不筛。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WeeklyFilter {
    pub group: String,
    pub source: String,
    pub owner: String,
    pub keyword: String,
}

impl WeeklyFilter {
    pub fn is_empty(&self) -> bool {
        self.group.trim().is_empty()
            && self.source.trim().is_empty()
            && self.owner.trim().is_empty()
            && self.keyword.trim().is_empty()
    }

    pub fn matches(&self, doc: &WeeklyDoc, task: &WeekTask) -> bool {
        if task.archived {
            return false;
        }
        let group = doc.group_name(&task.group_id);
        if !self.group.trim().is_empty() && !group.contains(self.group.trim()) {
            return false;
        }
        if !self.source.trim().is_empty() && !task.source.contains(self.source.trim()) {
            return false;
        }
        if !self.owner.trim().is_empty()
            && !task
                .owners
                .iter()
                .any(|owner| owner.contains(self.owner.trim()))
        {
            return false;
        }
        let keyword = self.keyword.trim();
        if !keyword.is_empty()
            && ![group, &task.code, &task.name, &task.source]
                .iter()
                .any(|text| text.contains(keyword))
            && !task.owners.iter().any(|owner| owner.contains(keyword))
        {
            return false;
        }
        true
    }
}

/// 导出选项。
#[derive(Clone, Debug, Default)]
pub struct WeeklyExportOptions {
    /// 勾选的周（周一日期）；空则用台账里所有有内容的周。
    pub weeks: Vec<String>,
    pub filter: WeeklyFilter,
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
    let day_columns = weeks.len() * 7;
    let first_day_col = 6usize;
    let last_col = first_day_col + day_columns - 1;

    // 按组别整理要导出的任务（保持台账里的先后顺序）。组别已不存在或名称为空的
    // 任务统一并进一个「未分组」，不再为每个孤立 group_id 各出一块同名分组。
    let known_ids: std::collections::HashSet<&str> = doc
        .groups
        .iter()
        .filter(|group| !group.name.trim().is_empty())
        .map(|group| group.id.as_str())
        .collect();
    let key_of = |task: &WeekTask| -> String {
        if known_ids.contains(task.group_id.as_str()) {
            task.group_id.clone()
        } else {
            String::new()
        }
    };
    let mut ordered_groups: Vec<(String, String)> = doc
        .groups
        .iter()
        .filter(|group| !group.name.trim().is_empty())
        .map(|group| (group.id.clone(), group.name.clone()))
        .collect();
    let has_ungrouped = doc.tasks.iter().any(|task| key_of(task).is_empty());
    if has_ungrouped {
        ordered_groups.push((String::new(), "未分组".to_string()));
    }
    let mut groups: Vec<(String, Vec<&WeekTask>)> = Vec::new();
    for (group_id, name) in ordered_groups {
        let tasks: Vec<&WeekTask> = doc
            .tasks
            .iter()
            .filter(|task| key_of(task) == group_id && options.filter.matches(doc, task))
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
    let sheet = workbook.add_worksheet();
    sheet.set_name("周工作报表")?;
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
    sheet.merge_range(0, 0, 0, 1, "节点滞后/\n未完成", &red)?;
    sheet.write_string_with_format(0, 2, "推进有难度/\n需关注", &orange)?;
    sheet.merge_range(0, 3, 0, 4, "正常推进/\n阶段完成", &green)?;
    let title_format = Format::new()
        .set_font_name("黑体")
        .set_font_size(20)
        .set_align(FormatAlign::Center)
        .set_align(FormatAlign::VerticalCenter);
    let base_title = if doc.title.trim().is_empty() {
        "周工作任务统筹推进表"
    } else {
        doc.title.trim()
    };
    let title = format!("{base_title}（{}）", week::period_label(&weeks));
    sheet.merge_range(0, 5, 0, last_col as u16, &title, &title_format)?;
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
        sheet.merge_range(1, index as u16, 2, index as u16, text, &header_format)?;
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
            sheet.merge_range(1, col as u16, 1, end as u16, label.as_str(), &header_format)?;
        } else {
            sheet.write_string_with_format(1, col as u16, label.as_str(), &header_format)?;
        }
        for (index, c) in (col..=end).enumerate() {
            let offset = c - first_day_col;
            let date = week::week_bounds(&weeks[offset / 7])
                .map(|(monday, _)| week::add_days(monday, (offset % 7) as i64))
                .expect("周已校验");
            let _ = index;
            sheet.write_string_with_format(2, c as u16, date.day().to_string(), &day_format)?;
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
    for (group_name, tasks) in &groups {
        let first_row = row;
        let last_row = row + (tasks.len() * 2) as u32 - 1;
        if last_row > first_row {
            sheet.merge_range(first_row, 0, last_row, 0, group_name.as_str(), &body)?;
        } else {
            sheet.write_string_with_format(first_row, 0, group_name.as_str(), &body)?;
        }
        for task in tasks {
            let plan_row = row;
            let exec_row = row + 1;
            let code = task.code.trim();
            let name = task.name.trim();
            let source = task.source.trim();
            let owners = task.owners.join("\n");
            // 编号 / 任务名称 / 任务来源 / 责任人：计划与执行两行合并。
            for (col, text) in [(1u16, code), (2, name), (3, source), (5, owners.as_str())] {
                sheet.merge_range(plan_row, col, exec_row, col, text, &body)?;
            }
            sheet.write_string_with_format(plan_row, 4, "计划", &body)?;
            sheet.write_string_with_format(exec_row, 4, "执行", &body)?;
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
                sheet.merge_range(plan_row, start, plan_row, end, plan, format)?;
                sheet.merge_range(exec_row, start, exec_row, end, exec, format)?;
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
            row += 2;
        }
    }
    sheet.set_landscape();
    sheet.set_paper_size(9);
    sheet.set_print_fit_to_pages(1, 0);
    sheet.set_freeze_panes(3, 6)?;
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

/// 单周六列表（编号、任务名称、任务要求、负责人、本周情况、下周计划）：由台账按周切出。
/// 「任务要求」= 该周计划，「本周情况」= 该周执行，「下周计划」= 下一周的计划。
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
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.set_name("周工作计划")?;
    let widths = [8.0, 22.0, 40.0, 14.0, 40.0, 40.0];
    for (index, width) in widths.iter().enumerate() {
        sheet.set_column_width(index as u16, *width)?;
    }
    let headers = [
        "编号",
        "任务名称",
        "任务要求",
        "负责人",
        "本周情况",
        "下周计划",
    ];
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
    let (monday, sunday) = week::week_bounds(&week_start).expect("周已校验");
    let title = format!(
        "{base_title}（{}年第{}周 {}～{}）",
        week::iso_week_year(monday),
        week::iso_week_number(monday),
        monday.format("%m-%d"),
        sunday.format("%m-%d")
    );
    sheet.merge_range(0, 0, 0, 5, title.as_str(), &title_format)?;
    sheet.set_row_height(0, 36)?;
    let header = Format::new()
        .set_font_name("宋体")
        .set_font_size(11)
        .set_bold()
        .set_align(FormatAlign::Center)
        .set_align(FormatAlign::VerticalCenter)
        .set_border(FormatBorder::Thin);
    for (index, text) in headers.iter().enumerate() {
        sheet.write_string_with_format(1, index as u16, *text, &header)?;
    }
    let body = Format::new()
        .set_font_name("仿宋_GB2312")
        .set_font_size(11)
        .set_align(FormatAlign::VerticalCenter)
        .set_text_wrap()
        .set_border(FormatBorder::Thin);
    for (row, task) in (2u32..).zip(doc.tasks.iter().filter(|task| filter.matches(doc, task))) {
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
        let owners = task.owners.join("\n");
        let cells = [
            task.code.as_str(),
            task.name.as_str(),
            plan,
            owners.as_str(),
            exec,
            next,
        ];
        let mut lines = 1usize;
        for (index, text) in cells.iter().enumerate() {
            sheet.write_string_with_format(row, index as u16, *text, &body)?;
            lines = lines.max(lines_needed(text, widths[index]));
        }
        sheet.set_row_height(row, (lines as f64 * 14.5 + 6.0).clamp(20.0, 300.0))?;
    }
    sheet.set_landscape();
    sheet.set_paper_size(9);
    sheet.set_print_fit_to_pages(1, 0);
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

/// 判断这份工作簿像不像周工作报表。
pub fn looks_like_weekly(sheets: &[Sheet]) -> bool {
    sheets.iter().any(|sheet| header_columns(sheet).is_some())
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

fn header_columns(sheet: &Sheet) -> Option<WeeklyHeader> {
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
                "编号" => col_code = Some(c),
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

/// 从工作簿解析周工作台账。`sheets` 来自 [`read_workbook`]。
pub fn import_weekly(sheets: &[Sheet]) -> Result<WeeklyImport> {
    let sheet = sheets
        .iter()
        .find(|sheet| header_columns(sheet).is_some())
        .context("找不到周工作报表（需要含「任务名称」「状态管理」表头的工作表）")?;
    let header = header_columns(sheet).context("找不到周报表头")?;
    let mut warnings = Vec::new();
    let title = weekly_title(sheet, header.row);
    let mut doc = WeeklyDoc::blank(title);
    // 日期：表头下一行是日号；月份带在表头行。
    let day_row = header.row + 1;
    if day_row >= sheet.max_row {
        bail!("表头后面缺少日号行");
    }
    let day_columns = sheet.max_col.saturating_sub(header.first_day_col);
    let week_count = (day_columns.min(MAX_IMPORT_WEEKS * 7)) / 7;
    if week_count == 0 {
        bail!("表头后面没有按 7 天分组的周列");
    }
    if day_columns > MAX_IMPORT_WEEKS * 7 {
        warnings.push(format!("周列过多，仅导入前 {MAX_IMPORT_WEEKS} 周。"));
    }
    let scan_end_col = header.first_day_col + week_count * 7;
    let months = month_bands(sheet, header.row, header.first_day_col, scan_end_col);
    let years = title_years(sheet, header.row);
    let mut weeks: Vec<String> = Vec::new();
    let mut prev_month: Option<u32> = None;
    let mut current_year = years.0.unwrap_or_else(jiff_year);
    for wi in 0..week_count {
        let start_col = header.first_day_col + wi * 7;
        let Some(day) = sheet
            .raw_text(day_row, start_col)
            .trim()
            .parse::<u32>()
            .ok()
        else {
            warnings.push(format!("第 {} 周首列读不到日号，跳过这一周。", wi + 1));
            weeks.push(String::new());
            continue;
        };
        let band = months
            .iter()
            .find(|(c1, c2, _, _)| (*c1..=*c2).contains(&start_col));
        let Some(&(_, _, month, band_year)) = band else {
            warnings.push(format!("第 {} 周的月份表头缺失，跳过这一周。", wi + 1));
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
        let Some(date) = crate::time_util::NaiveDate::from_ymd_opt(year, month, day) else {
            warnings.push(format!(
                "第 {} 周的日期 {year}-{month}-{day} 不合法，跳过。",
                wi + 1
            ));
            weeks.push(String::new());
            continue;
        };
        let monday = week::monday_of(date);
        weeks.push(week::format_date(monday));
    }
    doc.note = String::new();

    // 组别表。
    let mut group_names: Vec<String> = Vec::new();
    for group in &mut doc.groups {
        group_names.push(group.name.clone());
    }
    // 数据行按两行一组（计划 / 执行）。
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
    let prefix_cols = header.first_day_col.min(sheet.max_col).min(MAX_SCAN_COLS);
    let mut row = scan_start;
    let mut task_index = 0usize;
    let mut last_group_name = String::new();
    while row < row_limit {
        let row_texts: Vec<String> = (0..prefix_cols)
            .map(|c| sheet.text(row, c).trim().to_string())
            .collect();
        if row_texts.iter().all(|text| text.is_empty()) {
            row += 1;
            continue;
        }
        // 两行一组；若只剩最后一行且没有配对，就按计划行收下并提示。
        let pair_end = (row + 1).min(row_limit.saturating_sub(1));
        let rows: Vec<usize> = if row < pair_end {
            vec![row, pair_end]
        } else {
            vec![row]
        };
        if rows.len() < 2 {
            warnings.push(format!(
                "第 {} 行没有配对的「计划 / 执行」行，已按计划行收下。",
                row + 1
            ));
        }
        let group_text: String = sheet
            .text(row, header.col_group)
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        let group_name = if group_text.is_empty() {
            last_group_name.clone()
        } else {
            last_group_name = group_text.clone();
            group_text
        };
        let code = sheet.text(row, header.col_code).trim().to_string();
        let name = sheet.text(row, header.col_name).trim().to_string();
        let source = sheet.text(row, header.col_source).trim().to_string();
        if name.is_empty() && code.is_empty() {
            warnings.push(format!("第 {} 行缺少任务名称和编号，已跳过该行。", row + 1));
            row += 2;
            continue;
        }
        let group_id = ensure_group(&mut doc, &mut group_names, &group_name);
        let mut owners: Vec<String> = Vec::new();
        let mut plan_row: Option<usize> = None;
        let mut exec_row: Option<usize> = None;
        for &r in &rows {
            let mut role = sheet.text(r, header.col_status).trim().to_string();
            let mut owner_text = sheet.text(r, header.col_owner).trim().to_string();
            if role != "计划" && role != "执行" {
                // 样表存在个别把责任人挤到「状态管理」列、把「计划」挤到「责任人」列的错位行。
                let swapped = sheet.text(r, header.col_owner).trim().to_string();
                if swapped == "计划" || swapped == "执行" {
                    owner_text = sheet.text(r, header.col_status).trim().to_string();
                    role = swapped;
                }
            }
            if owner_text.split('\n').any(|line| !line.trim().is_empty()) && owners.is_empty() {
                owners = owner_text
                    .split('\n')
                    .map(|line| line.trim().to_string())
                    .filter(|line| !line.is_empty())
                    .collect();
            }
            match role.as_str() {
                "计划" => plan_row = Some(r),
                "执行" => exec_row = Some(r),
                _ => {
                    warnings.push(format!(
                        "第 {} 行「状态管理」列既不是计划也不是执行（「{}」）。",
                        r + 1,
                        role
                    ));
                    if plan_row.is_none() {
                        plan_row = Some(r);
                    } else {
                        exec_row = Some(r);
                    }
                }
            }
        }
        let task_id = uuid::Uuid::new_v4().to_string();
        doc.tasks.push(WeekTask {
            id: task_id.clone(),
            group_id,
            code,
            name,
            source,
            owners,
            archived: false,
        });
        for (wi, week_start) in weeks.iter().enumerate() {
            if week_start.is_empty() {
                continue;
            }
            let col = header.first_day_col + wi * 7;
            let plan = plan_row
                .map(|r| sheet.text(r, col).trim().to_string())
                .unwrap_or_default();
            let exec = exec_row
                .map(|r| sheet.text(r, col).trim().to_string())
                .unwrap_or_default();
            let status = plan_row
                .and_then(|r| sheet.fill(r, col))
                .or_else(|| exec_row.and_then(|r| sheet.fill(r, col)))
                .map(fill_to_status)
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
        task_index += 1;
        let _ = task_index;
        row += 2;
    }
    if doc.tasks.is_empty() {
        bail!("周工作报表里没有读到任务行");
    }
    Ok(WeeklyImport { doc, warnings })
}

fn jiff_year() -> i32 {
    crate::time_util::Local::now().date_naive().year()
}

fn ensure_group(doc: &mut WeeklyDoc, names: &mut Vec<String>, name: &str) -> String {
    let name = if name.trim().is_empty() {
        "未分组"
    } else {
        name.trim()
    };
    if let Some(index) = names.iter().position(|existing| existing == name) {
        return doc.groups[index].id.clone();
    }
    let id = uuid::Uuid::new_v4().to_string();
    names.push(name.to_string());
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

/// 标题：找第一行里最长的一段文字，去掉末尾的期间括号。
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
    if let Some(index) = best.rfind('（') {
        let tail = &best[index..];
        if tail.contains('月') && tail.ends_with('）') {
            let head = best[..index].trim();
            if !head.is_empty() {
                return head.to_string();
            }
        }
    }
    best
}

fn title_years(sheet: &Sheet, header_row: usize) -> (Option<i32>, Option<i32>) {
    let collect = |only_period: bool| {
        let mut years = Vec::new();
        for r in 0..header_row {
            for c in 0..sheet.max_col.min(MAX_SCAN_COLS) {
                let text = sheet.raw_text(r, c);
                if only_period
                    && !text.contains('年')
                    && !text.contains('月')
                    && !text.contains("年度")
                {
                    continue;
                }
                collect_years(text, &mut years);
            }
        }
        years
    };
    // 优先只从带「年 / 月」的期间文字里取年份，避免标题里其它编号年份带偏。
    let mut years = collect(true);
    if years.is_empty() {
        years = collect(false);
    }
    let first = years.first().copied();
    let last = years.last().copied();
    (first, last)
}

fn collect_years(text: &str, years: &mut Vec<i32>) {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index + 5 <= bytes.len() {
        if bytes[index..index + 4]
            .iter()
            .all(|byte| byte.is_ascii_digit())
        {
            if let Ok(year) = text[index..index + 4].parse::<i32>()
                && (1900..=2200).contains(&year)
                && !years.contains(&year)
            {
                years.push(year);
            }
            index += 4;
            continue;
        }
        index += 1;
    }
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
    collect_years(&compact, &mut years);
    Some((month, years.last().copied()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::xlsx::read::read_workbook;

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
        // 期间 2026-11-02 起，按周一为键；跨月的 11-30 那周不断开。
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
        // 三种状态色都应被读出来。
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
        };
        let bytes = export_weekly_xlsx(&doc, &options).unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let back = import_weekly(&sheets).unwrap().doc;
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
        // 月份带：11-02 至 11-30 跨 11、12 两月。
        let sheet = &sheets[0];
        let header = header_columns(sheet).unwrap();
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
        let sheet = &sheets[0];
        assert_eq!(sheet.text(1, 4), "本周情况");
        let row = (2..sheet.max_row)
            .find(|r| sheet.text(*r, 0) == task.code && sheet.text(*r, 1) == task.name)
            .expect("导出的任务行");
        assert_eq!(sheet.text(row, 2), "本周计划");
        assert_eq!(sheet.text(row, 4), "本周执行");
        assert_eq!(sheet.text(row, 5), "下周计划");
    }
}
