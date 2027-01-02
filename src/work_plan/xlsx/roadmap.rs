//! 路线图报表的 Excel 导出与导入。
//!
//! 版式照着 `examples/工作计划_路线图_测试样例.xlsx` 的「路线图 (汇总)」页：大标题、两行合并表头
//! （「重点任务」跨 C:D 两列）、类别通栏「一、能力线(15项任务，42个节点)」、同一重点
//! 任务的编号 / 子类别 / 重点任务纵向合并、时间节点写成「2026年\n6月」、责任单位与
//! 责任人按行一一对应。同一重点任务内连续且归一化责任相同的节点，责任两列分别纵向合并
//! （合并值覆盖整段，导入时每一行都读到完整责任对）；整格空的责任列按列沿用上方最近一条
//! 已接收节点的文本。导出责任人列只写姓名（两字姓名中间加全角空格，不写职务括注），
//! 责任单位列保留单位原文（可带单位括注）；导入时责任人逐行清洗两字姓名空格，单位不清洗。
//! 导入时反过来按这些特征还原层级；勾选状态、备注、空任务边界等
//! 可见表格表达不了的信息放在隐藏 `_gongwen_plan_meta` 表，可见文本仍是用户修改的权威。

use super::meta::{
    EMPTY_NODE_PLACEHOLDER, KIND_ROADMAP, MetaAcceptItem, PlanMeta, RoadRowMeta, load_from_sheets,
    merge_cell, write_cell,
};
use super::read::Sheet;
use crate::time_util::{Datelike, NaiveDate};
use crate::work_plan::model::*;
use crate::work_plan::week;
use crate::work_plan::week::DateGranularity;
use anyhow::{Context, Result, bail};
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook};
use std::collections::HashMap;

const SHEET_NAME: &str = "路线图 (汇总)";
const COL_WIDTHS: [f64; 9] = [6.58, 13.75, 20.58, 20.08, 13.75, 28.33, 59.58, 29.75, 11.33];
const HEADERS: [&str; 9] = [
    "编号",
    "类别",
    "重点任务",
    "",
    "时间节点",
    "成果形式",
    "检验标准",
    "责任单位",
    "责任人",
];

/// 导出前筛选：时间按节点到期日落在起止日期内过滤（含两端）；其余按字段包含匹配。空表示不筛。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoadmapFilter {
    /// 开始日期（`YYYY-MM-DD`；兼容只填 `2026-06` 按当月 1 日、只填 `2026` 按 1 月 1 日）。
    pub due_from: String,
    /// 结束日期（`YYYY-MM-DD`；兼容只填 `2026-06` 按当月最后一天、只填 `2026` 按 12 月 31 日）。
    pub due_to: String,
    pub category: String,
    pub subcategory: String,
    pub owner: String,
    pub unit: String,
    pub status: String,
    pub keyword: String,
    /// 精确类别 id 筛选：非空时优先于 `category` 模糊文本。
    pub category_id: String,
}

impl RoadmapFilter {
    pub fn is_empty(&self) -> bool {
        self.due_from.trim().is_empty()
            && self.due_to.trim().is_empty()
            && self.category.trim().is_empty()
            && self.subcategory.trim().is_empty()
            && self.owner.trim().is_empty()
            && self.unit.trim().is_empty()
            && self.status.trim().is_empty()
            && self.keyword.trim().is_empty()
            && self.category_id.trim().is_empty()
    }

    /// 解析开始日期（闭区间下界）；空串或非法输入返回 `None`。
    pub fn start_date(&self) -> Option<NaiveDate> {
        week::parse_date_bound(&self.due_from, false)
    }

    /// 解析结束日期（闭区间上界）；空串或非法输入返回 `None`。
    pub fn end_date(&self) -> Option<NaiveDate> {
        week::parse_date_bound(&self.due_to, true)
    }

    /// 起止日期校验：非空却解析不出、或开始晚于结束时返回明确中文错误。
    pub fn validation_error(&self) -> Option<String> {
        if !self.due_from.trim().is_empty() && self.start_date().is_none() {
            return Some(format!(
                "开始日期「{}」格式不正确，请填写如 2026-06-15、2026-06 或 2026",
                self.due_from.trim()
            ));
        }
        if !self.due_to.trim().is_empty() && self.end_date().is_none() {
            return Some(format!(
                "结束日期「{}」格式不正确，请填写如 2026-06-15、2026-06 或 2026",
                self.due_to.trim()
            ));
        }
        if let (Some(from), Some(to)) = (self.start_date(), self.end_date())
            && from > to
        {
            return Some(format!(
                "开始日期（{}）不能晚于结束日期（{}）",
                week::format_date(from),
                week::format_date(to)
            ));
        }
        None
    }

    /// 节点是否落在起止日期范围内（含两端）。
    /// 非空非法边界 fail-closed（恒为 false）；都未填时恒为真；限定范围时缺失/非法时间节点不保留。
    pub fn due_in_range(&self, due_date: &str) -> bool {
        if self.validation_error().is_some() {
            return false;
        }
        let from = self.start_date();
        let to = self.end_date();
        if from.is_none() && to.is_none() {
            return true;
        }
        let Some(due) = week::parse_due_input(due_date) else {
            return false;
        };
        from.is_none_or(|bound| due >= bound) && to.is_none_or(|bound| due <= bound)
    }

    /// 唯一筛选谓词：界面各视图与导出 `apply` 共用。
    pub fn matches_node(&self, category: &RoadCategory, task: &RoadTask, node: &RoadNode) -> bool {
        if !self.due_in_range(&node.due_date) {
            return false;
        }
        let category_id = self.category_id.trim();
        if !category_id.is_empty() {
            if category.id != category_id {
                return false;
            }
        } else if !contains_ci(&category.name, &self.category) {
            return false;
        }
        if !contains_ci(&task.subcategory, &self.subcategory) {
            return false;
        }
        let owner_filter = self.owner.trim();
        if !owner_filter.is_empty()
            && !node
                .responsible
                .iter()
                .any(|pair| contains_ci(&pair.owner, owner_filter))
            && !road_node_owner_names(node)
                .iter()
                .any(|name| contains_ci(name, owner_filter))
        {
            return false;
        }
        let unit_filter = self.unit.trim();
        if !unit_filter.is_empty()
            && !node
                .responsible
                .iter()
                .any(|pair| contains_ci(&pair.unit, unit_filter))
        {
            return false;
        }
        let status_filter = self.status.trim();
        if !status_filter.is_empty() {
            let effective = node.effective_status();
            let ok = match NodeStatus::from_filter_text(status_filter) {
                Some(status) => effective == status,
                None => {
                    contains_ci(effective.label(), status_filter)
                        || contains_ci(effective.label(), status_filter)
                }
            };
            if !ok {
                return false;
            }
        }
        let keyword = self.keyword.trim();
        if !keyword.is_empty() {
            let hay = [
                &category.name,
                &task.code,
                &task.subcategory,
                &task.name,
                &node.name,
                &node.deliverable,
                &node.acceptance,
            ]
            .into_iter()
            .any(|text| contains_ci(text, keyword))
                || node.responsible.iter().any(|pair| {
                    contains_ci(&pair.unit, keyword) || contains_ci(&pair.owner, keyword)
                })
                || road_node_owner_names(node)
                    .iter()
                    .any(|name| contains_ci(name, keyword));
            if !hay {
                return false;
            }
        }
        true
    }

    /// 生成按筛选条件裁剪后的文档副本；节点为空的重点任务一并去掉。
    pub fn apply(&self, doc: &RoadmapDoc) -> RoadmapDoc {
        if self.is_empty() {
            return doc.clone();
        }
        let mut out = doc.clone();
        out.categories.clear();
        for category in &doc.categories {
            let mut kept = RoadCategory {
                id: category.id.clone(),
                name: category.name.clone(),
                tasks: Vec::new(),
            };
            for task in &category.tasks {
                let nodes: Vec<RoadNode> = task
                    .nodes
                    .iter()
                    .filter(|node| self.matches_node(category, task, node))
                    .cloned()
                    .collect();
                if nodes.is_empty() {
                    continue;
                }
                let mut kept_task = task.clone();
                kept_task.nodes = nodes;
                kept.tasks.push(kept_task);
            }
            if !kept.tasks.is_empty() {
                out.categories.push(kept);
            }
        }
        out
    }
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return true;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn due_export_text(due_date: &str) -> String {
    let trimmed = due_date.trim();
    let Some(date) = week::parse_due_input(trimmed) else {
        return trimmed.to_string();
    };
    format!("{}年\n{}月{}日", date.year(), date.month(), date.day())
}

fn compact_whitespace(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn fold_item_line(text: &str) -> String {
    if text.contains(['\n', '\r']) {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        text.trim().to_string()
    }
}

/// 生成路线图 Excel 字节（未加密；加密封装交给统一导出会话）。
/// 默认按「按日」粒度写出完整日期（无损导出，供测试与无损导出校验使用）。
#[cfg(test)]
pub fn export_roadmap_xlsx(doc: &RoadmapDoc, filter: &RoadmapFilter) -> Result<Vec<u8>> {
    export_roadmap_xlsx_with_granularity(doc, filter, DateGranularity::Day)
}

pub fn export_roadmap_xlsx_with_granularity(
    doc: &RoadmapDoc,
    filter: &RoadmapFilter,
    _date_granularity: DateGranularity,
) -> Result<Vec<u8>> {
    if let Some(error) = filter.validation_error() {
        bail!(error);
    }
    let filtered = filter.apply(doc);
    let filtered_nodes: usize = filtered
        .categories
        .iter()
        .flat_map(|category| &category.tasks)
        .map(|task| task.nodes.len())
        .sum();
    if !filter.is_empty() && filtered_nodes == 0 {
        bail!("当前筛选条件下没有可导出的节点，未生成空报表");
    }

    let mut workbook = Workbook::new();
    let mut meta = PlanMeta::new(KIND_ROADMAP, SHEET_NAME, &doc.note);
    {
        let sheet = workbook.add_worksheet();
        sheet.set_name(SHEET_NAME)?;
        sheet.set_active(true);
        for (index, width) in COL_WIDTHS.iter().enumerate() {
            sheet.set_column_width(index as u16, *width)?;
        }

        let title_format = Format::new()
            .set_font_name("方正小标宋简体")
            .set_font_size(22)
            .set_align(FormatAlign::Center)
            .set_align(FormatAlign::VerticalCenter);
        let header_format = Format::new()
            .set_font_name("宋体")
            .set_font_size(11)
            .set_bold()
            .set_align(FormatAlign::Center)
            .set_align(FormatAlign::VerticalCenter)
            .set_text_wrap()
            .set_border(FormatBorder::Thin);
        let band_format = Format::new()
            .set_font_name("宋体")
            .set_font_size(13)
            .set_bold()
            .set_align(FormatAlign::Left)
            .set_align(FormatAlign::VerticalCenter)
            .set_border(FormatBorder::Thin);
        let body_format = Format::new()
            .set_font_name("宋体")
            .set_font_size(11)
            .set_align(FormatAlign::VerticalCenter)
            .set_text_wrap()
            .set_border(FormatBorder::Thin);
        let center_format = body_format.clone().set_align(FormatAlign::Center);

        // 大标题：A1:I1。
        let title = if doc.title.trim().is_empty() {
            "路线图".to_string()
        } else {
            doc.title.trim().to_string()
        };
        merge_cell(sheet, 0, 0, 0, 8, &title, &title_format, "路线图大标题")?;
        sheet.set_row_height(0, 40)?;
        // 表头：重点任务跨 C:D。
        for (col, header) in [
            (0u16, HEADERS[0]),
            (1, HEADERS[1]),
            (4, HEADERS[4]),
            (5, HEADERS[5]),
            (6, HEADERS[6]),
            (7, HEADERS[7]),
            (8, HEADERS[8]),
        ] {
            write_cell(
                sheet,
                1,
                col,
                header,
                &header_format,
                &format!("表头「{header}」"),
            )?;
        }
        merge_cell(
            sheet,
            1,
            2,
            1,
            3,
            HEADERS[2],
            &header_format,
            "表头「重点任务」",
        )?;
        sheet.set_row_height(1, 22)?;

        let mut row: u32 = 2;
        for (ci, category) in filtered.categories.iter().enumerate() {
            let tasks = category.tasks.len();
            let nodes: usize = category.tasks.iter().map(|task| task.nodes.len()).sum();
            let category_label = if category.name.trim().is_empty() {
                "未命名类别"
            } else {
                category.name.trim()
            };
            let band = format!(
                "{}、{}({}项任务，{}个节点)",
                crate::cn_num::to_cn((ci + 1) as u64),
                category_label,
                tasks,
                nodes
            );
            merge_cell(
                sheet,
                row,
                0,
                row,
                8,
                &band,
                &band_format,
                &format!("类别「{category_label}」分组通栏"),
            )?;
            sheet.set_row_height(row, 24)?;
            row += 1;

            for (ti, task) in category.tasks.iter().enumerate() {
                let node_count = task.nodes.len().max(1) as u32;
                let first = row;
                let last = row + node_count - 1;
                let task_ctx = format!("类别「{category_label}」/重点任务「{}」", task.name.trim());
                // 编号 / 子类别（样表表头写「类别」）/ 重点任务：同一任务纵向合并。
                if node_count > 1 {
                    merge_cell(
                        sheet,
                        first,
                        0,
                        last,
                        0,
                        task.code.trim(),
                        &center_format,
                        &format!("{task_ctx}的编号"),
                    )?;
                    merge_cell(
                        sheet,
                        first,
                        1,
                        last,
                        1,
                        task.subcategory.trim(),
                        &center_format,
                        &format!("{task_ctx}的类别"),
                    )?;
                    merge_cell(
                        sheet,
                        first,
                        2,
                        last,
                        2,
                        task.name.trim(),
                        &body_format,
                        &format!("{task_ctx}的任务名称"),
                    )?;
                } else {
                    write_cell(
                        sheet,
                        first,
                        0,
                        task.code.trim(),
                        &center_format,
                        &format!("{task_ctx}的编号"),
                    )?;
                    write_cell(
                        sheet,
                        first,
                        1,
                        task.subcategory.trim(),
                        &center_format,
                        &format!("{task_ctx}的类别"),
                    )?;
                    write_cell(
                        sheet,
                        first,
                        2,
                        task.name.trim(),
                        &body_format,
                        &format!("{task_ctx}的任务名称"),
                    )?;
                }
                if task.nodes.is_empty() {
                    write_cell(
                        sheet,
                        first,
                        3,
                        EMPTY_NODE_PLACEHOLDER,
                        &body_format,
                        &format!("{task_ctx}的空任务占位"),
                    )?;
                    for col in 4..9 {
                        write_cell(
                            sheet,
                            first,
                            col,
                            "",
                            &body_format,
                            &format!("{task_ctx}的占位行空列"),
                        )?;
                    }
                    meta.roadmap_rows.push(RoadRowMeta {
                        row: first,
                        is_task_start: true,
                        is_empty_task: true,
                        ci,
                        ti,
                        ni: 0,
                        task_code: task.code.trim().to_string(),
                        task_name: task.name.trim().to_string(),
                        node_name: EMPTY_NODE_PLACEHOLDER.to_string(),
                        acceptance: Vec::new(),
                        status: NodeStatus::None.label().to_string(),
                        due_date: None,
                        exported_text: None,
                    });
                    sheet.set_row_height(first, 20)?;
                    row += 1;
                    continue;
                }

                // 责任段按本任务节点顺序切分，绝不跨重点任务合并。
                let runs = responsible_runs(task.nodes.iter());
                let mut run_of_node = vec![0usize; task.nodes.len()];
                for (run_index, run) in runs.iter().enumerate() {
                    for slot in &mut run_of_node[run.start..run.end] {
                        *slot = run_index;
                    }
                }
                for (ni, node) in task.nodes.iter().enumerate() {
                    let r = first + ni as u32;
                    let node_ctx = format!("{task_ctx}/节点「{}」", node.name.trim());
                    let due = due_export_text(&node.due_date);
                    let run = &runs[run_of_node[ni]];
                    let (units, owners) = run.columns();
                    let run_first = first + run.start as u32;
                    let run_last = first + run.end as u32 - 1;
                    let raw_items = node.acceptance_list();
                    let meta_items: Vec<MetaAcceptItem> = raw_items
                        .iter()
                        .map(|item| MetaAcceptItem {
                            text: fold_item_line(&item.text),
                            done: item.done,
                        })
                        .filter(|item| !item.text.is_empty())
                        .collect();
                    let visible_acceptance = if !node.acceptance_items.is_empty() {
                        meta_items
                            .iter()
                            .map(|item| item.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        node.acceptance.trim().to_string()
                    };
                    let fields: [(usize, &str, &Format, &str); 4] = [
                        (3, node.name.trim(), &body_format, "节点任务名称"),
                        (4, due.as_str(), &center_format, "时间节点"),
                        (5, node.deliverable.trim(), &body_format, "成果形式"),
                        (6, visible_acceptance.as_str(), &body_format, "检验标准"),
                    ];
                    for (col, text, format, field_name) in fields {
                        write_cell(
                            sheet,
                            r,
                            col as u16,
                            text,
                            format,
                            &format!("{node_ctx}的{field_name}"),
                        )?;
                    }
                    // 同任务内连续且归一化责任相同的节点：责任两列分别纵向合并，值写在段首行；
                    // 空列逐行写空单元格保留边框，不制造无意义的空合并；非合并段保持单格写法。
                    if run.mergeable() {
                        if ni == run.start {
                            for (col, text, field_name) in [
                                (7usize, units.as_str(), "责任单位"),
                                (8, owners.as_str(), "责任人"),
                            ] {
                                if text.trim().is_empty() {
                                    for rr in run_first..=run_last {
                                        write_cell(
                                            sheet,
                                            rr,
                                            col as u16,
                                            "",
                                            &body_format,
                                            &format!("{node_ctx}的{field_name}"),
                                        )?;
                                    }
                                } else {
                                    merge_cell(
                                        sheet,
                                        run_first,
                                        col as u16,
                                        run_last,
                                        col as u16,
                                        text,
                                        &body_format,
                                        &format!("{node_ctx}的{field_name}"),
                                    )?;
                                }
                            }
                        }
                    } else {
                        for (col, text, field_name) in [
                            (7usize, units.as_str(), "责任单位"),
                            (8, owners.as_str(), "责任人"),
                        ] {
                            write_cell(
                                sheet,
                                r,
                                col as u16,
                                text,
                                &body_format,
                                &format!("{node_ctx}的{field_name}"),
                            )?;
                        }
                    }
                    meta.roadmap_rows.push(RoadRowMeta {
                        row: r,
                        is_task_start: ni == 0,
                        is_empty_task: false,
                        ci,
                        ti,
                        ni,
                        task_code: task.code.trim().to_string(),
                        task_name: task.name.trim().to_string(),
                        node_name: node.name.trim().to_string(),
                        acceptance: meta_items,
                        status: node.status.label().to_string(),
                        due_date: Some(week::normalize_due_date(&node.due_date)),
                        exported_text: Some(due.clone()),
                    });

                    let lines = [
                        lines_needed(node.name.trim(), COL_WIDTHS[3]),
                        lines_needed(&due, COL_WIDTHS[4]),
                        lines_needed(node.deliverable.trim(), COL_WIDTHS[5]),
                        lines_needed(visible_acceptance.as_str(), COL_WIDTHS[6]),
                        lines_needed(&units, COL_WIDTHS[7]),
                        lines_needed(&owners, COL_WIDTHS[8]),
                        lines_needed(task.name.trim(), COL_WIDTHS[2]),
                    ]
                    .into_iter()
                    .max()
                    .unwrap_or(1);
                    let height = (lines as f64 * 15.5 + 6.0).clamp(20.0, 409.0);
                    sheet.set_row_height(r, height)?;
                }
                row += node_count;
            }
        }
        // 打印设置：横向 A4，按宽度缩到一页；冻结表头。
        sheet.set_landscape();
        sheet.set_paper_size(9);
        sheet.set_print_fit_to_pages(1, 0);
        sheet.set_freeze_panes(2, 0)?;
    }
    super::meta::write_meta_sheet(&mut workbook, &meta)?;
    Ok(workbook.save_to_buffer()?)
}

/// 估算单元格按列宽折行后的行数：一个汉字按 2 个字符宽算。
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

/// 表头识别与标题扫描的最大列数。
const MAX_SCAN_COLS: usize = 512;
/// 数据区最多扫描的行数（防止恶意工作表把行号顶到 104 万行时整表空扫）。
const MAX_SCAN_ROWS: usize = 20_000;

/// 导入结果：解析出的路线图、逐行提示与日期补全说明。
pub struct RoadmapImport {
    pub doc: RoadmapDoc,
    pub warnings: Vec<String>,
    /// 非问题的信息性说明（如月末/季末/年末自动补全汇总），不占用 warnings。
    pub supplement_notes: Vec<String>,
}

/// 单个工作表是否有路线图表头（跳过隐藏表与 meta 表，且不与周报表状态列表头混淆）。
pub fn is_roadmap_sheet(sheet: &Sheet) -> bool {
    !super::meta::is_meta_or_hidden_sheet(sheet) && header_columns(sheet).is_some()
}

/// 判断这份工作簿像不像路线图（找得到「重点任务」表头）。
#[allow(dead_code)] // 兼容旧内部/单测入口；主路径用 parse_import
pub fn looks_like_roadmap(sheets: &[Sheet]) -> bool {
    sheets.iter().any(is_roadmap_sheet)
}

/// 从工作簿解析第一张可识别的路线图工作表（兼容旧调用）。
#[allow(dead_code)] // 兼容旧内部/单测入口；主路径用 parse_import
pub fn import_roadmap(sheets: &[Sheet]) -> Result<RoadmapImport> {
    let sheet = sheets
        .iter()
        .find(|sheet| is_roadmap_sheet(sheet))
        .context("找不到路线图表格（需要含「重点任务」等表头的工作表）")?;
    let meta = load_from_sheets(sheets);
    import_roadmap_sheet(sheet, meta.as_ref())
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

struct RoadMetaIndex<'a> {
    items: &'a [RoadRowMeta],
    by_row: HashMap<usize, usize>,
    by_key: HashMap<(String, String), Vec<usize>>,
    used: Vec<bool>,
}

impl<'a> RoadMetaIndex<'a> {
    fn new(items: &'a [RoadRowMeta]) -> Self {
        let mut by_row = HashMap::new();
        let mut by_key: HashMap<(String, String), Vec<usize>> = HashMap::new();
        for (index, item) in items.iter().enumerate() {
            by_row.entry(item.row as usize).or_insert(index);
            if !item.is_empty_task && !item.node_name.trim().is_empty() {
                by_key
                    .entry((
                        item.task_code.trim().to_string(),
                        item.node_name.trim().to_string(),
                    ))
                    .or_default()
                    .push(index);
            }
        }
        Self {
            items,
            by_row,
            by_key,
            used: vec![false; items.len()],
        }
    }

    fn exact_row(&self, r: usize) -> Option<&'a RoadRowMeta> {
        self.by_row.get(&r).map(|&i| &self.items[i])
    }

    /// 先按 0-based 行号精确匹配（要求节点名一致），行被插入/移动时按 (任务编号, 节点名) 未消费序列兜底。
    fn take(
        &mut self,
        r: usize,
        is_empty_task: bool,
        code: &str,
        node_name: &str,
    ) -> Option<RoadRowMeta> {
        if let Some(&idx) = self.by_row.get(&r)
            && !self.used[idx]
        {
            let item = &self.items[idx];
            let row_ok = if is_empty_task {
                item.is_empty_task
            } else {
                !item.is_empty_task && item.node_name.trim() == node_name
            };
            if row_ok {
                self.used[idx] = true;
                return Some(item.clone());
            }
        }
        if is_empty_task || node_name.is_empty() {
            return None;
        }
        let key = (code.trim().to_string(), node_name.to_string());
        if let Some(indices) = self.by_key.get(&key) {
            for &idx in indices {
                if !self.used[idx] {
                    self.used[idx] = true;
                    return Some(self.items[idx].clone());
                }
            }
        }
        None
    }
}

fn flush_task_buffer(category: &mut Option<RoadCategory>, task: &mut Option<RoadTask>) {
    if let (Some(category), Some(task)) = (category.as_mut(), task.take()) {
        category.tasks.push(task);
    }
}

fn flush_category_buffer(
    doc: &mut RoadmapDoc,
    category: &mut Option<RoadCategory>,
    task: &mut Option<RoadTask>,
) {
    flush_task_buffer(category, task);
    if let Some(category) = category.take() {
        doc.categories.push(category);
    }
}

/// 从工作簿解析一张指定的路线图工作表；`meta_all` 只在 source_sheet 与 kind 匹配时生效。
pub fn import_roadmap_sheet(sheet: &Sheet, meta_all: Option<&PlanMeta>) -> Result<RoadmapImport> {
    let meta = meta_all.filter(|meta| meta.matches(&sheet.name, KIND_ROADMAP));
    let header = header_columns(sheet).context("找不到路线图表头")?;
    let title = top_title(sheet, header.row).unwrap_or_else(|| "导入的路线图".to_string());
    let mut warnings = Vec::new();
    let mut doc = RoadmapDoc::blank(title);
    if let Some(meta) = meta {
        doc.note = meta.note.clone();
    }
    let mut meta_index = meta.map(|meta| RoadMetaIndex::new(&meta.roadmap_rows));
    let mut category: Option<RoadCategory> = None;
    let mut task: Option<RoadTask> = None;
    let mut carry_code = String::new();
    let mut carry_sub = String::new();
    let mut carry_task = String::new();
    let mut carry_unit = String::new();
    let mut carry_owner = String::new();
    let mut supplement_month = 0usize;
    let mut supplement_quarter = 0usize;
    let mut supplement_year = 0usize;
    let mut supplement_example: Option<(String, String)> = None;
    let row_end = sheet
        .max_row
        .min(header.row.saturating_add(1).saturating_add(MAX_SCAN_ROWS));
    if sheet.max_row > row_end {
        warnings.push(format!(
            "工作表「{}」行数过多，仅扫描表头后的前 {MAX_SCAN_ROWS} 行。",
            sheet.name
        ));
    }
    for r in header.row + 1..row_end {
        let band_text = sheet.raw_text(r, header.col_code).trim().to_string();
        let others_empty = !sheet.row_has_text_outside(r, header.col_code);
        if band_text.is_empty() && others_empty {
            continue;
        }
        let get = |col: Option<usize>| -> String {
            col.map(|c| sheet.raw_text(r, c).trim().to_string())
                .unwrap_or_default()
        };
        let merged_band = sheet
            .is_merge_origin(r, header.col_code)
            .is_some_and(|rect| rect.c2 >= header.col_node.max(5));
        let cn_ordinal = has_cn_ordinal_prefix(&band_text);
        let is_band = !band_text.is_empty()
            && (merged_band
                || (others_empty
                    && (cn_ordinal
                        || (band_text.contains('、') && band_text.chars().count() <= 200))));
        if is_band {
            flush_category_buffer(&mut doc, &mut category, &mut task);
            let name = parse_band_name(&band_text);
            category = Some(RoadCategory {
                id: uuid::Uuid::new_v4().to_string(),
                name,
                tasks: Vec::new(),
            });
            carry_code.clear();
            carry_sub.clear();
            carry_task.clear();
            continue;
        }
        if category.is_none() {
            category = Some(RoadCategory {
                id: uuid::Uuid::new_v4().to_string(),
                name: "未分组".to_string(),
                tasks: Vec::new(),
            });
        }

        let code_raw = get(Some(header.col_code));
        let sub_raw = get(Some(header.col_sub));
        let task_raw = get(Some(header.col_task));
        let node_name = get(Some(header.col_node));
        let due_raw = get(header.col_time);
        let deliverable = get(header.col_deliverable);
        let acceptance = get(header.col_acceptance);
        // 责任列绝不能整体 trim：首尾换行代表首/尾行的空单位或空责任人位置。
        let units_raw = header
            .col_unit
            .map(|c| sheet.text(r, c))
            .unwrap_or_default();
        let owners_raw = header
            .col_owner
            .map(|c| sheet.text(r, c))
            .unwrap_or_default();

        let has_node_content = !node_name.is_empty()
            || !due_raw.is_empty()
            || !deliverable.is_empty()
            || !acceptance.is_empty()
            || !units_raw.trim().is_empty()
            || !owners_raw.trim().is_empty();
        if !has_node_content {
            if others_empty && !band_text.is_empty() {
                warnings.push(row_warning(
                    &sheet.name,
                    r,
                    "分组通栏",
                    format!(
                        "仅有首列文字「{}」且未识别为类别通栏，已跳过该行（未并入上一类别）",
                        truncate_for_warning(&band_text)
                    ),
                ));
            }
            continue;
        }

        let code = if code_raw.is_empty() {
            carry_code.clone()
        } else {
            code_raw.clone()
        };
        let sub = if sub_raw.is_empty() {
            carry_sub.clone()
        } else {
            sub_raw.clone()
        };
        let mut task_name = if task_raw.is_empty() {
            carry_task.clone()
        } else {
            task_raw.clone()
        };

        // F15 空任务占位：D 列是占位且 E–I 全空时建立 0 节点任务；用户改成真实节点名则走普通节点。
        let is_placeholder = node_name == EMPTY_NODE_PLACEHOLDER
            && due_raw.is_empty()
            && deliverable.is_empty()
            && acceptance.is_empty()
            && units_raw.trim().is_empty()
            && owners_raw.trim().is_empty();
        if is_placeholder {
            if task_name.is_empty() {
                task_name = "未命名任务".to_string();
            }
            flush_task_buffer(&mut category, &mut task);
            if let Some(category_ref) = category.as_mut() {
                category_ref.tasks.push(RoadTask {
                    id: uuid::Uuid::new_v4().to_string(),
                    code: code.clone(),
                    subcategory: sub.clone(),
                    name: task_name.clone(),
                    nodes: Vec::new(),
                });
            }
            if let Some(index) = meta_index.as_mut() {
                let _ = index.take(r, true, &code, &node_name);
            }
            carry_code = code;
            carry_sub = sub;
            carry_task = task_name;
            continue;
        }

        // 先检查坏行再更新 carry_*，避免跳过行污染后续行的继承。
        if node_name.is_empty() {
            warnings.push(row_warning(
                &sheet.name,
                r,
                "节点任务",
                "缺少节点任务名称，已跳过该行，其余内容照常导入",
            ));
            continue;
        }
        if task_name.is_empty() {
            task_name = "未命名任务".to_string();
            warnings.push(row_warning(
                &sheet.name,
                r,
                "重点任务",
                "缺少重点任务名称，已记为「未命名任务」",
            ));
        }

        let matched_meta = meta_index
            .as_mut()
            .and_then(|index| index.take(r, false, &code, &node_name));
        let meta_boundary = meta_index
            .as_ref()
            .and_then(|index| index.exact_row(r))
            .map(|item| item.is_task_start)
            .or_else(|| matched_meta.as_ref().map(|item| item.is_task_start));

        let new_task = if let Some(boundary_start) = meta_boundary {
            boundary_start || task.is_none()
        } else {
            task.as_ref().is_none_or(|current| {
                current.code != code || current.subcategory != sub || current.name != task_name
            }) || (!task_raw.is_empty()
                && sheet
                    .is_merge_origin(r, header.col_task)
                    .is_some_and(|rect| rect.r2 > r))
        };
        if new_task {
            flush_task_buffer(&mut category, &mut task);
            task = Some(RoadTask {
                id: uuid::Uuid::new_v4().to_string(),
                code: code.clone(),
                subcategory: sub.clone(),
                name: task_name.clone(),
                nodes: Vec::new(),
            });
        }

        let meta_exact_due = matched_meta.as_ref().and_then(|meta_row| {
            let exported = meta_row.exported_text.as_deref()?;
            let exact = meta_row.due_date.as_deref()?;
            if !exact.trim().is_empty()
                && !due_raw.is_empty()
                && compact_whitespace(exported) == compact_whitespace(&due_raw)
            {
                Some(week::normalize_due_date(exact))
            } else {
                None
            }
        });
        let due_date = if due_raw.is_empty() {
            String::new()
        } else if let Some(exact) = meta_exact_due {
            exact
        } else if let Some(date) = week::parse_due_input(&due_raw) {
            let iso = week::format_date(date);
            match week::due_input_precision(&due_raw) {
                Some(DateGranularity::Month) => {
                    supplement_month += 1;
                    if supplement_example.is_none() {
                        supplement_example = Some((
                            due_raw.replace(['\n', '\r'], " ").trim().to_string(),
                            iso.clone(),
                        ));
                    }
                }
                Some(DateGranularity::Quarter) => {
                    supplement_quarter += 1;
                    if supplement_example.is_none() {
                        supplement_example = Some((
                            due_raw.replace(['\n', '\r'], " ").trim().to_string(),
                            iso.clone(),
                        ));
                    }
                }
                Some(DateGranularity::Year) => {
                    supplement_year += 1;
                    if supplement_example.is_none() {
                        supplement_example = Some((
                            due_raw.replace(['\n', '\r'], " ").trim().to_string(),
                            iso.clone(),
                        ));
                    }
                }
                _ => {}
            }
            iso
        } else {
            warnings.push(row_warning(
                &sheet.name,
                r,
                "时间节点",
                format!(
                    "「{}」无法识别为日期（支持 2026-06-15、2026-06 等），已原样保留",
                    due_raw.replace('\n', " ")
                ),
            ));
            due_raw.replace(['\n', '\r'], " ").trim().to_string()
        };
        // 真正接收的节点行才更新沿用值；整格空值按列沿用上方最近一条已接收节点的文本，
        // 合并区覆盖的每一行已由 sheet.text 取到左上角原值。首行无上方则保持空。
        let units_raw = carry_responsible_column(units_raw, &mut carry_unit);
        let owners_raw = carry_responsible_column(owners_raw, &mut carry_owner);
        let units = split_lines(&units_raw);
        // 责任人列逐行清洗两字姓名空格；空行仍为空，行数与两列对齐关系不变。单位不做姓名空格清洗。
        let owners: Vec<String> = split_lines(&owners_raw)
            .into_iter()
            .map(|owner| normalize_owner_spacing(&owner))
            .collect();
        let count = units.len().max(owners.len());
        let unit_positions = line_positions(&units_raw);
        let owner_positions = line_positions(&owners_raw);
        if !units_raw.trim().is_empty()
            && !owners_raw.trim().is_empty()
            && unit_positions != owner_positions
        {
            warnings.push(row_warning(
                &sheet.name,
                r,
                "责任单位/责任人",
                format!(
                    "责任单位 {unit_positions} 行、责任人 {owner_positions} 行，已按行号对齐，缺少的一侧留空"
                ),
            ));
        }
        let responsible = (0..count)
            .map(|index| Responsible {
                unit: units.get(index).cloned().unwrap_or_default(),
                owner: owners.get(index).cloned().unwrap_or_default(),
            })
            .collect();
        let mut node = RoadNode {
            id: uuid::Uuid::new_v4().to_string(),
            name: node_name,
            due_date,
            deliverable,
            acceptance,
            acceptance_items: Vec::new(),
            responsible,
            status: NodeStatus::None,
        };
        node.acceptance_items = node.acceptance_list();
        if let Some(meta_row) = &matched_meta {
            let mut consumed = vec![false; meta_row.acceptance.len()];
            for item in &mut node.acceptance_items {
                if let Some(idx) = meta_row
                    .acceptance
                    .iter()
                    .enumerate()
                    .position(|(i, entry)| !consumed[i] && entry.text == item.text)
                {
                    consumed[idx] = true;
                    item.done = meta_row.acceptance[idx].done;
                }
            }
            node.status = if node.acceptance_items.is_empty() {
                NodeStatus::from_filter_text(&meta_row.status).unwrap_or_default()
            } else {
                node.effective_status()
            };
        } else {
            node.status = node.effective_status();
        }
        if let Some(current) = task.as_mut() {
            current.nodes.push(node);
        }
        carry_code = code;
        carry_sub = sub;
        carry_task = task_name;
    }
    flush_category_buffer(&mut doc, &mut category, &mut task);
    // 清理理论上不会出现的空类别（没有任何任务的通栏保留与否：保留空类别便于结构对照，但完全 0 任务时统一给提示）。
    if doc.counts().0 == 0 {
        warnings.push(format!(
            "工作表「{}」：没有读到任务行，将导入为空白骨架供继续填写",
            sheet.name
        ));
    }
    let mut supplement_notes = Vec::new();
    let total_supplemented = supplement_month + supplement_quarter + supplement_year;
    if total_supplemented > 0 {
        let mut parts = Vec::new();
        if supplement_month > 0 {
            parts.push(format!("到月 {supplement_month} 个"));
        }
        if supplement_quarter > 0 {
            parts.push(format!("到季度 {supplement_quarter} 个"));
        }
        if supplement_year > 0 {
            parts.push(format!("到年 {supplement_year} 个"));
        }
        let example = supplement_example
            .map(|(raw, iso)| format!("（如 {raw} → {iso}）"))
            .unwrap_or_default();
        supplement_notes.push(format!(
            "工作表「{}」时间补全说明：共 {total_supplemented} 个节点未写到具体日（{}），已按对应期末最后一天补全{example}。",
            sheet.name,
            parts.join("、")
        ));
    }
    Ok(RoadmapImport {
        doc,
        warnings,
        supplement_notes,
    })
}

fn truncate_for_warning(text: &str) -> String {
    let count = text.chars().count();
    if count > 60 {
        format!("{}…", text.chars().take(60).collect::<String>())
    } else {
        text.to_string()
    }
}

/// 责任列整格为空时沿用上方最近一条已接收节点的整格文本；本轮非空则更新沿用值。
/// 只按 `trim().is_empty()` 判断整格空，保留单元格内部用于对齐的空行。
fn carry_responsible_column(cell: String, carried: &mut String) -> String {
    if cell.trim().is_empty() {
        carried.clone()
    } else {
        *carried = cell.clone();
        cell
    }
}

/// 保留所有内部空行位置，只去掉各自末尾空字符串（CRLF 安全，`\r` 在行尾剥离）。
fn split_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r').trim().to_string())
        .collect();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
}

/// 原始两列的原始行位数（含尾部空行），用于判断两列原始行数是否真不一致。
fn line_positions(text: &str) -> usize {
    if text.trim().is_empty() {
        0
    } else {
        text.split('\n').count()
    }
}

fn is_cn_digit_char(ch: char) -> bool {
    matches!(
        ch,
        '一' | '二'
            | '三'
            | '四'
            | '五'
            | '六'
            | '七'
            | '八'
            | '九'
            | '十'
            | '百'
            | '千'
            | '万'
            | '零'
            | '〇'
    )
}

fn has_cn_ordinal_prefix(text: &str) -> bool {
    text.find('、').is_some_and(|index| {
        let prefix = &text[..index];
        !prefix.is_empty() && prefix.chars().all(is_cn_digit_char)
    })
}

/// 去掉通栏分组里的中文序号和末尾的计数括号：「三十三、能力线(15项任务，42个节点)」→「能力线」。
fn parse_band_name(raw: &str) -> String {
    let mut text = raw.trim().to_string();
    if let Some(index) = text.find('、') {
        let prefix = &text[..index];
        if !prefix.is_empty() && prefix.chars().all(is_cn_digit_char) {
            text = text[index + '、'.len_utf8()..].to_string();
        }
    }
    for open in ['(', '（'] {
        if let Some(index) = text.rfind(open) {
            let tail = &text[index..];
            if tail.contains("项任务") || tail.contains("节点") || tail.contains("个任务") {
                text.truncate(index);
            }
        }
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        raw.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

struct HeaderCols {
    row: usize,
    col_code: usize,
    col_sub: usize,
    col_task: usize,
    col_node: usize,
    col_time: Option<usize>,
    col_deliverable: Option<usize>,
    col_acceptance: Option<usize>,
    col_unit: Option<usize>,
    col_owner: Option<usize>,
}

/// 找表头行与列号；「类别 / 子类别」两种写法都认，「节点任务」没有表头时取重点任务右边一列。
fn header_columns(sheet: &Sheet) -> Option<HeaderCols> {
    for r in 0..sheet.max_row.min(12) {
        let mut col_code = None;
        let mut col_sub = None;
        let mut col_task = None;
        let mut col_node_explicit = None;
        let mut col_time = None;
        let mut col_deliverable = None;
        let mut col_acceptance = None;
        let mut col_unit = None;
        let mut col_owner = None;
        let mut has_week_role_header = false;
        for c in 0..sheet.max_col.min(MAX_SCAN_COLS) {
            let text = sheet.raw_text(r, c).trim().to_string();
            let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
            match compact.as_str() {
                "编号" | "序号" => col_code = Some(c),
                "类别" | "子类别" => col_sub = Some(c),
                "重点任务" | "任务" => col_task = Some(c),
                "节点任务" | "任务节点" | "子任务" => col_node_explicit = Some(c),
                "时间节点" | "完成时限" | "节点时间" => col_time = Some(c),
                "成果形式" => col_deliverable = Some(c),
                "检验标准" | "验收标准" => col_acceptance = Some(c),
                "责任单位" => col_unit = Some(c),
                "责任人" => col_owner = Some(c),
                "状态管理" | "计划执行" => has_week_role_header = true,
                _ => {}
            }
        }
        if has_week_role_header {
            continue;
        }
        let (Some(col_task), Some(col_code)) = (col_task, col_code) else {
            continue;
        };
        // 至少还要认得时间节点或责任人，避免把别的表当路线图。
        if col_time.is_none() && col_owner.is_none() {
            continue;
        }
        let col_node = col_node_explicit.unwrap_or(col_task + 1);
        let col_sub = col_sub.unwrap_or(1);
        return Some(HeaderCols {
            row: r,
            col_code,
            col_sub,
            col_task,
            col_node,
            col_time,
            col_deliverable,
            col_acceptance,
            col_unit,
            col_owner,
        });
    }
    None
}

/// 表头上面第一行有字的当标题（通常 A1 合并大标题）。
fn top_title(sheet: &Sheet, header_row: usize) -> Option<String> {
    for r in 0..header_row {
        for c in 0..sheet.max_col.min(MAX_SCAN_COLS) {
            let text = sheet.raw_text(r, c).trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::xlsx::ImportedDoc;
    use crate::work_plan::xlsx::parse_import;
    use crate::work_plan::xlsx::read::{read_workbook, read_workbook_with_warnings};
    use std::sync::Arc;

    fn sample() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/路线图测试样例.xlsx"
        ))
        .expect("样表")
    }

    #[test]
    fn sample_imports_into_three_levels() {
        let bytes = sample();
        let sheets = read_workbook(&bytes).unwrap();
        assert!(looks_like_roadmap(&sheets));
        let parsed = import_roadmap(&sheets).unwrap();
        let doc = parsed.doc;
        assert!(doc.title.starts_with("中心2026-2027年度"));
        assert_eq!(doc.categories.len(), 3);
        let band = doc
            .categories
            .iter()
            .find(|c| c.name == "课程建设")
            .expect("课程建设分组");
        assert_eq!(band.tasks.len(), 2);
        let t2 = band.tasks.iter().find(|t| t.code == "2").unwrap();
        assert_eq!(t2.subcategory, "教学评价");
        assert_eq!(t2.name, "推进过程性评价改革");
        assert_eq!(t2.nodes.len(), 2, "编号 2 应有两个节点");
        assert_eq!(t2.nodes[0].name, "发布评价改革实施细则");
        assert_eq!(t2.nodes[0].due_date, "2026-06-30", "样表只写到月补月末");
        assert_eq!(t2.nodes[1].name, "完成一学期试点总结");
        assert_eq!(t2.nodes[1].due_date, "2026-12-31");
        assert!(
            parsed.supplement_notes.len() == 1
                && parsed.supplement_notes[0].contains("时间补全说明"),
            "导入预览说明应汇总月末补全：{:?}",
            parsed.supplement_notes
        );
        assert!(
            parsed.warnings.is_empty(),
            "月末补全不应作为问题警告：{:?}",
            parsed.warnings
        );
        let first = &t2.nodes[0];
        assert_eq!(first.responsible.len(), 2);
        assert_eq!(first.responsible[1].unit, "质量办");
        assert_eq!(first.responsible[1].owner, "高远");
        assert_eq!(t2.nodes[1].responsible.len(), 3);
        assert!(
            t2.nodes[1]
                .responsible
                .iter()
                .all(|pair| !pair.unit.is_empty() && !pair.owner.is_empty())
        );
    }

    #[test]
    fn export_roundtrip_preserves_structure() {
        let sheets = read_workbook(&sample()).unwrap();
        let doc = import_roadmap(&sheets).unwrap().doc;
        assert!(
            doc.categories
                .iter()
                .flat_map(|category| category.tasks.iter())
                .flat_map(|task| task.nodes.iter())
                .flat_map(|node| node.responsible.iter())
                .any(|pair| pair.owner.contains('（')),
            "样张源数据责任人应带职务括注，测试才覆盖导出剥离"
        );
        let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
        let exported = read_workbook(&bytes).unwrap();
        let visible = exported.iter().find(|sheet| !sheet.hidden).expect("可见表");
        assert_eq!(
            visible.raw_text(3, 7),
            "教务处（课程建设与教学运行科）\n教研中心（课程与教材研究室）",
            "责任单位列保留单位原文与单位括注"
        );
        assert_eq!(
            visible.raw_text(3, 8),
            "周　明\n林　悦",
            "导出责任人列只写姓名，两字姓名中间加全角空格"
        );
        assert_eq!(visible.raw_text(4, 8), "周　明");
        for row in 2..visible.max_row {
            let owners = visible.raw_text(row, 8);
            assert!(
                !owners.contains('（') && !owners.contains('('),
                "导出责任人列不得出现职务括注：第 {} 行「{owners}」",
                row + 1
            );
        }
        let preview = parse_import(&bytes).unwrap();
        assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
        let ImportedDoc::Roadmap(back) = preview.doc else {
            panic!("应识别为路线图");
        };
        assert_eq!(back.title, doc.title);
        assert_eq!(back.categories.len(), doc.categories.len());
        for (a, b) in doc.categories.iter().zip(back.categories.iter()) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.tasks.len(), b.tasks.len());
            for (ta, tb) in a.tasks.iter().zip(b.tasks.iter()) {
                assert_eq!(
                    (&ta.code, &ta.subcategory, &ta.name),
                    (&tb.code, &tb.subcategory, &tb.name)
                );
                assert_eq!(ta.nodes.len(), tb.nodes.len());
                for (na, nb) in ta.nodes.iter().zip(tb.nodes.iter()) {
                    assert_eq!(na.name, nb.name);
                    assert_eq!(na.due_date, nb.due_date, "按日导出再导入日期分毫不差");
                    assert_eq!(na.deliverable, nb.deliverable);
                    assert_eq!(na.acceptance, nb.acceptance);
                    let expected: Vec<Responsible> = na
                        .responsible
                        .iter()
                        .map(|pair| Responsible {
                            unit: pair.unit.trim().to_string(),
                            owner: pair
                                .owner
                                .split(['（', '('])
                                .next()
                                .unwrap_or("")
                                .trim()
                                .to_string(),
                        })
                        .collect();
                    assert_eq!(
                        nb.responsible, expected,
                        "导出责任人只写姓名（两字加全角空格），回导为无空格无括注姓名；单位保留原文"
                    );
                }
            }
        }
        assert_eq!(
            back.categories[0].tasks[0].nodes[0].responsible,
            vec![
                Responsible {
                    unit: "教务处（课程建设与教学运行科）".into(),
                    owner: "周明".into(),
                },
                Responsible {
                    unit: "教研中心（课程与教材研究室）".into(),
                    owner: "林悦".into(),
                },
            ],
            "带职务括注的样张责任人导出只写姓名，回导后括注与两字全角空格都不再出现"
        );
        assert_eq!(
            back.categories[0].tasks[0].nodes[1].responsible,
            vec![Responsible {
                unit: "教务处（课程建设与教学运行科）".into(),
                owner: "周明".into(),
            }],
            "单责任对同样回导为无空格无括注姓名"
        );
    }

    #[test]
    fn month_range_filter_only_keeps_matching_nodes() {
        let sheets = read_workbook(&sample()).unwrap();
        let doc = import_roadmap(&sheets).unwrap().doc;
        let filter = RoadmapFilter {
            due_from: "2026-01".into(),
            due_to: "2026-12".into(),
            ..Default::default()
        };
        let filtered = filter.apply(&doc);
        for category in &filtered.categories {
            for task in &category.tasks {
                for node in &task.nodes {
                    assert!(node.due_date.starts_with("2026-"), "{}", node.due_date);
                }
            }
        }
        assert!(filtered.counts().1 < doc.counts().1);
    }

    #[test]
    fn date_bounds_accept_year_month_and_full_day() {
        let filter = RoadmapFilter {
            due_from: "2026年7月".into(),
            due_to: "2026".into(),
            ..Default::default()
        };
        assert_eq!(
            filter.start_date(),
            NaiveDate::from_ymd_opt(2026, 7, 1),
            "开始只填到月按当月 1 日"
        );
        assert_eq!(
            filter.end_date(),
            NaiveDate::from_ymd_opt(2026, 12, 31),
            "结束只填年份按 12 月 31 日"
        );
        assert!(filter.due_in_range("2026-07-01"));
        assert!(filter.due_in_range("2026-07-31"));
        assert!(filter.due_in_range("2026-12-31"));
        assert!(!filter.due_in_range("2026-06-30"));
        assert!(!filter.due_in_range(""));
        assert!(!filter.due_in_range("待定"));
        let invalid = RoadmapFilter {
            due_from: "2026-13".into(),
            ..Default::default()
        };
        assert_eq!(invalid.start_date(), None);
        assert!(!invalid.due_in_range(""));
        assert!(invalid.validation_error().is_some());
    }

    #[test]
    fn due_range_filter_keeps_nodes_inside_range() {
        let sheets = read_workbook(&sample()).unwrap();
        let doc = import_roadmap(&sheets).unwrap().doc;
        let filter = RoadmapFilter {
            due_from: "2026-07".into(),
            due_to: "2026-12".into(),
            ..Default::default()
        };
        let filtered = filter.apply(&doc);
        let mut nodes = 0;
        let lo = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
        let hi = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        for category in &filtered.categories {
            for task in &category.tasks {
                for node in &task.nodes {
                    let d = week::parse_due_date(&node.due_date).unwrap();
                    assert!(d >= lo && d <= hi, "{}", node.due_date);
                    nodes += 1;
                }
            }
        }
        assert_eq!(nodes, 4, "2026 下半年应有四个节点在范围内");
    }

    #[test]
    fn export_always_writes_day_precision_and_roundtrips_exact_dates() {
        let mut doc = RoadmapDoc::blank("粒度导出闭环");
        doc.categories.push(RoadCategory {
            id: "c1".into(),
            name: "类别".into(),
            tasks: vec![RoadTask {
                id: "t1".into(),
                code: "1".into(),
                subcategory: "子类".into(),
                name: "任务".into(),
                nodes: vec![
                    node_with_items("六月节点", "2026-06-15", &[], &[]),
                    node_with_items("九月节点", "2026-09-05", &[], &[]),
                    node_with_items("跨年节点", "2027-01-20", &[], &[]),
                ],
            }],
        });
        let expected = ["2026-06-15", "2026-09-05", "2027-01-20"];
        let expected_cells = ["2026年\n6月15日", "2026年\n9月5日", "2027年\n1月20日"];
        for granularity in DateGranularity::ALL {
            let bytes =
                export_roadmap_xlsx_with_granularity(&doc, &RoadmapFilter::default(), granularity)
                    .unwrap();
            let sheets = read_workbook(&bytes).unwrap();
            let visible = sheets.iter().find(|s| !s.hidden).unwrap();
            for (i, cell_text) in expected_cells.iter().enumerate() {
                assert_eq!(
                    visible.raw_text(3 + i, 4),
                    *cell_text,
                    "{granularity:?} 第 {} 行可见单元格必须按日写出",
                    i + 1
                );
            }
            let preview = parse_import(&bytes).unwrap();
            assert!(
                preview.warnings.is_empty(),
                "{granularity:?} 导出再导入不应有警告：{:?}",
                preview.warnings
            );
            let ImportedDoc::Roadmap(back) = preview.doc else {
                panic!("应为路线图");
            };
            let nodes = &back.categories[0].tasks[0].nodes;
            for (i, exp) in expected.iter().enumerate() {
                assert_eq!(
                    nodes[i].due_date,
                    *exp,
                    "{granularity:?} 第 {} 个节点必须无损保留精确日",
                    i + 1
                );
            }
        }
    }

    #[test]
    fn roadmap_date_meta_fallback_and_user_edit_wins() {
        let mut doc = RoadmapDoc::blank("日期无损闭环");
        doc.categories.push(RoadCategory {
            id: "c1".into(),
            name: "类别".into(),
            tasks: vec![RoadTask {
                id: "t1".into(),
                code: "1".into(),
                subcategory: "子类".into(),
                name: "任务".into(),
                nodes: vec![
                    node_with_items("六月十五节点", "2026-06-15", &[], &[]),
                    node_with_items("待定节点", "待定", &[], &[]),
                ],
            }],
        });
        let bytes = export_roadmap_xlsx_with_granularity(
            &doc,
            &RoadmapFilter::default(),
            DateGranularity::Month,
        )
        .unwrap();

        let preview = parse_import(&bytes).unwrap();
        assert!(
            !preview.notes.iter().any(|n| n.contains("时间补全说明")),
            "按日写出不应触发月末补全说明：{:?}",
            preview.notes
        );
        let ImportedDoc::Roadmap(back) = preview.doc else {
            panic!("应为路线图");
        };
        assert_eq!(back.categories[0].tasks[0].nodes[0].due_date, "2026-06-15");
        assert_eq!(back.categories[0].tasks[0].nodes[1].due_date, "待定");

        let mut sheets = read_workbook(&bytes).unwrap();
        set_first_node_due_cell(&mut sheets, " 2026年 6月15日 ");
        let reimport = super::super::parse_import_sheets(sheets, Vec::new()).unwrap();
        let ImportedDoc::Roadmap(back2) = reimport.doc else {
            panic!()
        };
        assert_eq!(back2.categories[0].tasks[0].nodes[0].due_date, "2026-06-15");

        let mut sheets = read_workbook(&bytes).unwrap();
        set_first_node_due_cell(&mut sheets, "2026年7月2日");
        let reimport = super::super::parse_import_sheets(sheets, Vec::new()).unwrap();
        let ImportedDoc::Roadmap(back3) = reimport.doc else {
            panic!()
        };
        assert_eq!(
            back3.categories[0].tasks[0].nodes[0].due_date, "2026-07-02",
            "用户修改后的可见单元格必须优先于 meta"
        );

        let mut sheets = read_workbook(&bytes).unwrap();
        set_first_node_due_cell(&mut sheets, "");
        let reimport = super::super::parse_import_sheets(sheets, Vec::new()).unwrap();
        let ImportedDoc::Roadmap(back4) = reimport.doc else {
            panic!()
        };
        assert_eq!(back4.categories[0].tasks[0].nodes[0].due_date, "");
    }

    fn set_first_node_due_cell(sheets: &mut [Sheet], new_text: &str) {
        let visible = sheets.iter_mut().find(|s| !s.hidden).unwrap();
        let pos = visible
            .cells
            .keys()
            .find(|&&(r, c)| c == 4 && visible.raw_text(r, c).contains("6月15日"))
            .copied()
            .unwrap();
        visible.cells.get_mut(&pos).unwrap().text = std::sync::Arc::from(new_text);
    }

    #[test]
    fn excel_native_date_formats_distinguish_month_precision_from_day() {
        use rust_xlsxwriter::ExcelDateTime;
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        for (col, text) in [
            (0u16, "编号"),
            (1, "类别"),
            (2, "重点任务"),
            (4, "时间节点"),
            (5, "成果形式"),
        ] {
            sheet.write_string(1, col, text).unwrap();
        }
        sheet.write_string(2, 0, "一、能力线").unwrap();
        let ym_fmt = Format::new().set_num_format("yyyy-mm");
        let ymd_fmt = Format::new().set_num_format("yyyy-mm-dd");
        let cn_ym_fmt = Format::new().set_num_format("yyyy\"年\"m\"月\"");
        let rows = [
            (
                "节点A",
                ExcelDateTime::from_ymd(2026, 6, 5).unwrap(),
                &ym_fmt,
            ),
            (
                "节点B",
                ExcelDateTime::from_ymd(2026, 6, 5).unwrap(),
                &ymd_fmt,
            ),
            (
                "节点C",
                ExcelDateTime::from_ymd(2024, 2, 1).unwrap(),
                &cn_ym_fmt,
            ),
        ];
        for (i, (name, dt, fmt)) in rows.iter().enumerate() {
            let r = 3 + i as u32;
            sheet.write_string(r, 0, "1").unwrap();
            sheet.write_string(r, 1, "子类").unwrap();
            sheet.write_string(r, 2, "重点任务甲").unwrap();
            sheet.write_string(r, 3, *name).unwrap();
            sheet
                .write_datetime_with_format(r, 4, dt.clone(), fmt)
                .unwrap();
        }
        let bytes = workbook.save_to_buffer().unwrap();
        let preview = parse_import(&bytes).unwrap();
        assert!(
            preview.warnings.is_empty(),
            "原生日期单元格不应有行级警告：{:?}",
            preview.warnings
        );
        assert_eq!(preview.notes.len(), 1, "两个月精度节点合并成一条说明");
        assert!(
            preview.notes[0].contains("到月 2 个"),
            "{}",
            preview.notes[0]
        );
        let ImportedDoc::Roadmap(doc) = preview.doc else {
            panic!("应为路线图");
        };
        let nodes = &doc.categories[0].tasks[0].nodes;
        assert_eq!(nodes[0].due_date, "2026-06-30", "yyyy-mm 格式只到月补月末");
        assert_eq!(nodes[1].due_date, "2026-06-05", "yyyy-mm-dd 格式保留具体日");
        assert_eq!(nodes[2].due_date, "2024-02-29", "闰年二月格式补 2 月 29 日");
    }

    #[test]
    fn lenient_import_skips_bad_rows_and_reports_them() {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet.write_string(0, 0, "测试路线图").unwrap();
        for (col, text) in [
            (0u16, "编号"),
            (1, "类别"),
            (2, "重点任务"),
            (4, "时间节点"),
            (5, "成果形式"),
        ] {
            sheet.write_string(1, col, text).unwrap();
        }
        sheet.write_string(2, 0, "一、能力线").unwrap();
        sheet.write_string(3, 0, "1").unwrap();
        sheet.write_string(3, 1, "子类").unwrap();
        sheet.write_string(3, 2, "重点任务甲").unwrap();
        sheet.write_string(3, 3, "节点一").unwrap();
        sheet.write_string(3, 4, "2026年6月").unwrap();
        // 缺节点名称的行应跳过并提示，但不能拖垮整份导入，也不能污染 carry。
        sheet.write_string(4, 0, "999").unwrap();
        sheet.write_string(4, 1, "坏子类").unwrap();
        sheet.write_string(4, 2, "坏任务名").unwrap();
        sheet.write_string(4, 4, "2026年7月").unwrap();
        sheet.write_string(5, 0, "").unwrap();
        sheet.write_string(5, 1, "").unwrap();
        sheet.write_string(5, 2, "").unwrap();
        sheet.write_string(5, 3, "节点二").unwrap();
        sheet.write_string(5, 4, "2026年8月").unwrap();
        let bytes = workbook.save_to_buffer().unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let parsed = import_roadmap(&sheets).unwrap();
        assert_eq!(parsed.doc.categories.len(), 1);
        assert_eq!(parsed.doc.categories[0].tasks.len(), 1);
        let task = &parsed.doc.categories[0].tasks[0];
        assert_eq!(task.code, "1", "跳过的坏行不能污染 carry_code");
        assert_eq!(task.name, "重点任务甲", "跳过的坏行不能污染 carry_task");
        assert_eq!(task.subcategory, "子类", "跳过的坏行不能污染 carry_sub");
        assert_eq!(task.nodes.len(), 2, "坏行跳过，好行照常导入");
        assert_eq!(task.nodes[0].name, "节点一");
        assert_eq!(task.nodes[1].name, "节点二");
        assert!(
            parsed
                .warnings
                .iter()
                .any(|line| line.contains("缺少节点任务名称") && line.contains("工作表"))
        );
    }

    #[test]
    fn band_name_strips_ordinal_and_counts() {
        assert_eq!(parse_band_name("一、能力线(15项任务，42个节点)"), "能力线");
        assert_eq!(parse_band_name("二、保障线（3项任务，5个节点）"), "保障线");
        assert_eq!(
            parse_band_name("三十三、能力线(1项任务，1个节点)"),
            "能力线"
        );
        assert_eq!(parse_band_name("一百、能力线"), "能力线");
        assert_eq!(parse_band_name("第一百零一、课程"), "第一百零一、课程");
    }

    fn node_with_items(
        name: &str,
        due: &str,
        items: &[(&str, bool)],
        pairs: &[(&str, &str)],
    ) -> RoadNode {
        let acceptance_items: Vec<AcceptItem> = items
            .iter()
            .map(|(text, done)| AcceptItem {
                text: (*text).to_string(),
                done: *done,
            })
            .collect();
        let mut node = RoadNode {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            due_date: week::normalize_due_date(due),
            deliverable: format!("{name}成果"),
            acceptance: String::new(),
            acceptance_items,
            responsible: pairs
                .iter()
                .map(|(unit, owner)| Responsible {
                    unit: (*unit).to_string(),
                    owner: (*owner).to_string(),
                })
                .collect(),
            status: NodeStatus::None,
        };
        node.sync_acceptance_text();
        node.status = node.effective_status();
        node
    }

    #[test]
    fn half_empty_responsible_pairs_roundtrip_exactly() {
        let cases: Vec<Vec<Responsible>> = vec![
            // 首空单位
            vec![
                Responsible {
                    unit: "".into(),
                    owner: "张三".into(),
                },
                Responsible {
                    unit: "工程办".into(),
                    owner: "李四".into(),
                },
            ],
            // 中空责任人
            vec![
                Responsible {
                    unit: "工程办".into(),
                    owner: "张三".into(),
                },
                Responsible {
                    unit: "办公室".into(),
                    owner: "".into(),
                },
                Responsible {
                    unit: "后勤处".into(),
                    owner: "王五".into(),
                },
            ],
            // 尾空责任人
            vec![
                Responsible {
                    unit: "工程办".into(),
                    owner: "张三".into(),
                },
                Responsible {
                    unit: "办公室".into(),
                    owner: "".into(),
                },
            ],
            // 多种半空混合（首空单位 + 中空责任人 + 多分隔符个人保持原行）
            vec![
                Responsible {
                    unit: "".into(),
                    owner: "赵六".into(),
                },
                Responsible {
                    unit: "科研处".into(),
                    owner: "张三、李四".into(),
                },
                Responsible {
                    unit: "教务处".into(),
                    owner: "".into(),
                },
            ],
        ];
        for pairs in cases {
            let mut doc = RoadmapDoc::blank("责任对对齐测试");
            doc.categories.push(RoadCategory {
                id: "c1".into(),
                name: "责任线".into(),
                tasks: vec![RoadTask {
                    id: "t1".into(),
                    code: "1".into(),
                    subcategory: "子类".into(),
                    name: "对齐任务".into(),
                    nodes: vec![{
                        let mut n = node_with_items("节点A", "2027-06", &[], &[]);
                        n.responsible = pairs.clone();
                        n
                    }],
                }],
            });
            let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
            let preview = parse_import(&bytes).unwrap();
            let ImportedDoc::Roadmap(back) = preview.doc else {
                panic!("应为路线图");
            };
            assert_eq!(back.categories[0].tasks[0].nodes[0].responsible, pairs);
        }
    }

    fn write_roadmap_headers(sheet: &mut rust_xlsxwriter::Worksheet) {
        for (col, text) in [
            (0u16, "编号"),
            (1, "类别"),
            (2, "重点任务"),
            (4, "时间节点"),
            (5, "成果形式"),
            (6, "检验标准"),
            (7, "责任单位"),
            (8, "责任人"),
        ] {
            sheet.write_string(1, col, text).unwrap();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn write_tabular_node_row(
        sheet: &mut rust_xlsxwriter::Worksheet,
        row: u32,
        code: &str,
        sub: &str,
        task: &str,
        node: &str,
        due: &str,
        units: &str,
        owners: &str,
    ) {
        for (col, text) in [
            (0u16, code),
            (1, sub),
            (2, task),
            (3, node),
            (4, due),
            (7, units),
            (8, owners),
        ] {
            if !text.is_empty() {
                sheet.write_string(row, col, text).unwrap();
            }
        }
    }

    #[test]
    fn import_merged_and_merged_single_column_responsibility_fills_covered_nodes() {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        write_roadmap_headers(sheet);
        sheet.write_string(2, 0, "一、能力线").unwrap();
        for (row, node) in [(3u32, "节点一"), (4, "节点二"), (5, "节点三")] {
            write_tabular_node_row(sheet, row, "1", "子类", "任务甲", node, "", "", "");
        }
        let plain = Format::new();
        // 两列都合并：覆盖的每一行都要拿到完整的两对责任。
        sheet
            .merge_range(3, 7, 5, 7, "教务处\n科研处", &plain)
            .unwrap();
        sheet.merge_range(3, 8, 5, 8, "张三\n李四", &plain).unwrap();
        for (row, node, owner) in [(6u32, "节点四", "王五"), (7, "节点五", "赵六")] {
            write_tabular_node_row(sheet, row, "2", "子类二", "任务乙", node, "", "", owner);
        }
        // 只有责任单位列合并，责任人列逐行各自不同。
        sheet.merge_range(6, 7, 7, 7, "质量办", &plain).unwrap();
        let bytes = workbook.save_to_buffer().unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let parsed = import_roadmap(&sheets).unwrap();
        assert!(
            parsed.warnings.is_empty(),
            "合并单元格导入不应产生警告：{:?}",
            parsed.warnings
        );
        let tasks = &parsed.doc.categories[0].tasks;
        assert_eq!(tasks.len(), 2);
        let wanted = vec![
            Responsible {
                unit: "教务处".into(),
                owner: "张三".into(),
            },
            Responsible {
                unit: "科研处".into(),
                owner: "李四".into(),
            },
        ];
        assert_eq!(tasks[0].nodes.len(), 3);
        for (index, node) in tasks[0].nodes.iter().enumerate() {
            assert_eq!(
                node.responsible,
                wanted,
                "合并区第 {} 个节点应拿到完整责任对",
                index + 1
            );
        }
        assert_eq!(tasks[1].nodes.len(), 2);
        for (node, owner) in tasks[1].nodes.iter().zip(["王五", "赵六"]) {
            assert_eq!(
                node.responsible,
                vec![Responsible {
                    unit: "质量办".into(),
                    owner: owner.into(),
                }],
                "只合并责任单位列时，责任人列按各自单元格读取"
            );
        }
    }

    #[test]
    fn import_cleans_two_char_owner_spacing_keeps_annotations_and_alignment() {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        write_roadmap_headers(sheet);
        sheet.write_string(2, 0, "一、能力线").unwrap();
        // 合并责任区：全角空格 + 职务括注、多人分隔符；被覆盖的三个节点都读到清洗后的同一组责任对。
        for (row, node) in [(3u32, "合并一"), (4, "合并二"), (5, "合并三")] {
            write_tabular_node_row(sheet, row, "1", "子类", "任务甲", node, "", "", "");
        }
        let plain = Format::new();
        sheet
            .merge_range(3, 7, 5, 7, "教务处\n科研处", &plain)
            .unwrap();
        sheet
            .merge_range(3, 8, 5, 8, "张　三（教务处长）\n李　四、王　五", &plain)
            .unwrap();
        // 普通节点：半角单空格、连续空格、带职务括注原样保留、内部对齐空行。
        write_tabular_node_row(
            sheet,
            6,
            "2",
            "子类二",
            "任务乙",
            "单空格",
            "",
            "质量办",
            "张 三",
        );
        write_tabular_node_row(
            sheet,
            7,
            "2",
            "子类二",
            "任务乙",
            "连续空格",
            "",
            "人事处",
            "李  四",
        );
        write_tabular_node_row(
            sheet,
            8,
            "2",
            "子类二",
            "任务乙",
            "带括注",
            "",
            "办公室",
            "周明（课程建设负责人）",
        );
        write_tabular_node_row(
            sheet,
            9,
            "2",
            "子类二",
            "任务乙",
            "对齐空行",
            "",
            "工程办\n教务处",
            "\n王　五",
        );
        let bytes = workbook.save_to_buffer().unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let parsed = import_roadmap(&sheets).unwrap();
        assert!(
            parsed.warnings.is_empty(),
            "清洗两字姓名空格不应产生额外警告：{:?}",
            parsed.warnings
        );
        assert_eq!(parsed.doc.categories.len(), 1);
        let tasks = &parsed.doc.categories[0].tasks;
        assert_eq!(tasks.len(), 2);
        let merged = vec![
            Responsible {
                unit: "教务处".into(),
                owner: "张三（教务处长）".into(),
            },
            Responsible {
                unit: "科研处".into(),
                owner: "李四、王五".into(),
            },
        ];
        assert_eq!(tasks[0].nodes.len(), 3);
        for (index, node) in tasks[0].nodes.iter().enumerate() {
            assert_eq!(
                node.responsible,
                merged,
                "合并区第 {} 个节点应拿到相同的清洗后责任对",
                index + 1
            );
        }
        let expected = [
            (
                "单空格",
                vec![Responsible {
                    unit: "质量办".into(),
                    owner: "张三".into(),
                }],
            ),
            (
                "连续空格",
                vec![Responsible {
                    unit: "人事处".into(),
                    owner: "李四".into(),
                }],
            ),
            (
                "带括注",
                vec![Responsible {
                    unit: "办公室".into(),
                    owner: "周明（课程建设负责人）".into(),
                }],
            ),
            (
                "对齐空行",
                vec![
                    Responsible {
                        unit: "工程办".into(),
                        owner: String::new(),
                    },
                    Responsible {
                        unit: "教务处".into(),
                        owner: "王五".into(),
                    },
                ],
            ),
        ];
        assert_eq!(tasks[1].nodes.len(), expected.len());
        for (node, (name, pairs)) in tasks[1].nodes.iter().zip(expected) {
            assert_eq!(node.name, name);
            assert_eq!(
                node.responsible, pairs,
                "节点「{name}」的姓名空格应清洗、空行与两列对齐应保留"
            );
        }
    }

    #[test]
    fn import_blank_responsibility_columns_carry_above_without_band_bad_row_or_placeholder_pollution()
     {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        write_roadmap_headers(sheet);
        sheet.write_string(2, 0, "一、能力线").unwrap();
        // 首行两列都空：没有上方可沿用，保持空责任。
        write_tabular_node_row(
            sheet,
            3,
            "1",
            "课程",
            "任务甲",
            "首行空",
            "2026年6月",
            "",
            "",
        );
        write_tabular_node_row(
            sheet,
            4,
            "1",
            "课程",
            "任务甲",
            "节点二",
            "2026年7月",
            "教务处",
            "张三",
        );
        // 责任单位整格空：只沿用上方责任单位，责任人用本行值。
        write_tabular_node_row(
            sheet,
            5,
            "1",
            "课程",
            "任务甲",
            "节点三",
            "2026年8月",
            "",
            "李四",
        );
        // 责任人整格空：只沿用上方责任人，责任单位更新为本行值。
        write_tabular_node_row(
            sheet,
            6,
            "1",
            "课程",
            "任务甲",
            "节点四",
            "2026年9月",
            "科研处",
            "",
        );
        write_tabular_node_row(
            sheet,
            7,
            "1",
            "课程",
            "任务甲",
            "节点五",
            "2026年10月",
            "",
            "",
        );
        // 缺节点名的坏行：即使填了责任也不能污染沿用值。
        for (col, text) in [
            (0u16, "999"),
            (1, "坏子类"),
            (2, "坏任务"),
            (4, "2026年11月"),
            (7, "污染单位"),
            (8, "污染人"),
        ] {
            sheet.write_string(8, col, text).unwrap();
        }
        // 空任务占位行：不得更新沿用值。
        for (col, text) in [
            (0u16, "1"),
            (1, "课程"),
            (2, "空任务"),
            (3, EMPTY_NODE_PLACEHOLDER),
        ] {
            sheet.write_string(9, col, text).unwrap();
        }
        // 类别通栏：不得更新沿用值，沿用也不因换类别 / 换重点任务重置。
        sheet.write_string(10, 0, "二、保障线").unwrap();
        write_tabular_node_row(
            sheet,
            11,
            "2",
            "保障",
            "保障任务",
            "跨类沿用节点",
            "2026年12月",
            "",
            "",
        );
        // 首尾空行对齐的半空责任对：整格文本非空，原样进入解析；下方的空整格沿用其整格文本。
        write_tabular_node_row(
            sheet,
            12,
            "2",
            "保障",
            "保障任务",
            "对齐节点A",
            "2027年1月",
            "\n工程办",
            "赵六\n",
        );
        write_tabular_node_row(
            sheet,
            13,
            "2",
            "保障",
            "保障任务",
            "对齐沿用",
            "2027年2月",
            "",
            "",
        );
        let bytes = workbook.save_to_buffer().unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let parsed = import_roadmap(&sheets).unwrap();
        let find_node = |name: &str| -> &RoadNode {
            parsed
                .doc
                .categories
                .iter()
                .flat_map(|category| category.tasks.iter())
                .flat_map(|task| task.nodes.iter())
                .find(|node| node.name == name)
                .unwrap_or_else(|| panic!("应导入节点「{name}」"))
        };
        let pair = |unit: &str, owner: &str| Responsible {
            unit: unit.into(),
            owner: owner.into(),
        };

        assert!(
            find_node("首行空").responsible.is_empty(),
            "首行无上方保持空"
        );
        assert_eq!(
            find_node("节点二").responsible,
            vec![pair("教务处", "张三")]
        );
        assert_eq!(
            find_node("节点三").responsible,
            vec![pair("教务处", "李四")],
            "责任单位整格空只沿用该列"
        );
        assert_eq!(
            find_node("节点四").responsible,
            vec![pair("科研处", "李四")],
            "责任人整格空只沿用该列"
        );
        assert_eq!(
            find_node("节点五").responsible,
            vec![pair("科研处", "李四")],
            "两列都空沿用上方完整责任"
        );
        assert_eq!(
            find_node("跨类沿用节点").responsible,
            vec![pair("科研处", "李四")],
            "坏行、空任务占位与类别通栏不污染沿用值，换任务 / 换类别也不重置"
        );
        let aligned = vec![pair("", "赵六"), pair("工程办", "")];
        assert_eq!(find_node("对齐节点A").responsible, aligned);
        assert_eq!(
            find_node("对齐沿用").responsible,
            aligned,
            "沿用整格文本必须保留首尾对齐空行"
        );

        assert_eq!(parsed.doc.categories.len(), 2);
        assert_eq!(parsed.doc.categories[0].name, "能力线");
        assert_eq!(parsed.doc.categories[1].name, "保障线");
        assert!(
            parsed.doc.categories[0]
                .tasks
                .iter()
                .any(|task| task.name == "空任务" && task.nodes.is_empty()),
            "空任务占位行仍建立 0 节点任务"
        );
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.contains("缺少节点任务名称")),
            "坏行仍按原逻辑提示：{:?}",
            parsed.warnings
        );
        assert!(
            !parsed
                .doc
                .categories
                .iter()
                .flat_map(|category| category.tasks.iter())
                .flat_map(|task| task.nodes.iter())
                .any(|node| node
                    .responsible
                    .iter()
                    .any(|pair| pair.unit.contains("污染") || pair.owner.contains("污染"))),
            "坏行责任不得进入任何节点"
        );
    }

    fn responsibility_snapshot(doc: &RoadmapDoc) -> Vec<(String, Vec<Responsible>)> {
        doc.categories
            .iter()
            .flat_map(|category| category.tasks.iter())
            .flat_map(|task| task.nodes.iter())
            .map(|node| (node.name.clone(), node.responsible.clone()))
            .collect()
    }

    #[test]
    fn export_merges_same_responsibility_within_task_never_across_tasks_and_roundtrips() {
        let mut doc = RoadmapDoc::blank("责任合并导出测试");
        let r_unit_only = [("质量办", "")];
        let r_two_pairs = [("教务处", "张三"), ("科研处", "李四")];
        let r_other = [("宣传部", "王五")];
        doc.categories.push(RoadCategory {
            id: "c1".into(),
            name: "职责类别".into(),
            tasks: vec![
                RoadTask {
                    id: "t1".into(),
                    code: "1".into(),
                    subcategory: "子类甲".into(),
                    name: "任务甲".into(),
                    nodes: vec![
                        node_with_items("甲一", "2098-06", &[], &r_unit_only),
                        node_with_items("甲二", "2098-06", &[], &r_unit_only),
                        node_with_items("甲三", "2098-06", &[], &r_two_pairs),
                    ],
                },
                RoadTask {
                    id: "t2".into(),
                    code: "2".into(),
                    subcategory: "子类乙".into(),
                    name: "任务乙".into(),
                    nodes: vec![
                        // 与上一重点任务末节点甲三责任相同，但不得跨任务合并。
                        node_with_items("乙一", "2098-06", &[], &r_two_pairs),
                        node_with_items("乙二", "2098-06", &[], &r_two_pairs),
                        node_with_items("乙三", "2098-06", &[], &r_other),
                    ],
                },
            ],
        });
        let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let visible = sheets.iter().find(|sheet| !sheet.hidden).unwrap();
        // 表头 0–1 行、类别通栏 2 行；任务甲节点占 3–5 行，任务乙节点占 6–8 行。
        let responsibility_merges: Vec<(usize, usize, usize)> = visible
            .merged
            .iter()
            .filter(|rect| rect.c1 == rect.c2 && matches!(rect.c1, 7 | 8))
            .map(|rect| (rect.c1, rect.r1, rect.r2))
            .collect();
        assert!(
            responsibility_merges.contains(&(7, 3, 4)),
            "甲一/甲二责任单位合并：{responsibility_merges:?}"
        );
        assert!(
            !responsibility_merges.contains(&(8, 3, 4)),
            "责任人为空的列不制造空合并：{responsibility_merges:?}"
        );
        assert!(
            responsibility_merges.contains(&(7, 6, 7)),
            "乙一/乙二责任单位合并：{responsibility_merges:?}"
        );
        assert!(
            responsibility_merges.contains(&(8, 6, 7)),
            "乙一/乙二责任人合并：{responsibility_merges:?}"
        );
        assert!(
            !responsibility_merges
                .iter()
                .any(|&(_, r1, r2)| r1 <= 5 && r2 >= 6),
            "相邻重点任务首尾责任相同也不得跨任务合并：{responsibility_merges:?}"
        );
        assert_eq!(responsibility_merges.len(), 3, "{responsibility_merges:?}");
        // 合并区覆盖的每一行都取到段首值；段内后续行不再写责任两列。
        assert_eq!(visible.text(3, 7), "质量办");
        assert_eq!(visible.text(4, 7), "质量办");
        assert!(visible.raw_text(4, 7).is_empty());
        assert!(visible.text(3, 8).is_empty() && visible.text(4, 8).is_empty());
        assert_eq!(visible.raw_text(5, 7), "教务处\n科研处");
        assert_eq!(visible.raw_text(5, 8), "张　三\n李　四");
        assert_eq!(visible.text(6, 7), "教务处\n科研处");
        assert_eq!(visible.text(7, 8), "张　三\n李　四");
        assert!(visible.raw_text(7, 7).is_empty());
        assert!(visible.raw_text(7, 8).is_empty());
        assert_eq!(visible.raw_text(8, 7), "宣传部");
        assert_eq!(visible.raw_text(8, 8), "王　五");

        let preview = parse_import(&bytes).unwrap();
        assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
        let ImportedDoc::Roadmap(back) = preview.doc else {
            panic!("应为路线图");
        };
        assert_eq!(back.categories[0].tasks.len(), 2);
        assert_eq!(
            responsibility_snapshot(&back),
            responsibility_snapshot(&doc),
            "导出后再导入，每个节点的 responsible 与源数据一致"
        );
        assert_eq!(
            back.categories[0].tasks[0].nodes[2].responsible,
            vec![
                Responsible {
                    unit: "教务处".into(),
                    owner: "张三".into(),
                },
                Responsible {
                    unit: "科研处".into(),
                    owner: "李四".into(),
                },
            ],
            "纯两字姓名导出时加全角空格，回导清回无空格原文"
        );
        assert_eq!(
            back.categories[0].tasks[1].nodes[2].responsible,
            vec![Responsible {
                unit: "宣传部".into(),
                owner: "王五".into(),
            }],
            "单个两字姓名同样回导为无空格原文"
        );
    }

    #[test]
    fn roadmap_meta_roundtrip_preserves_done_status_note_and_empty_tasks() {
        let mut doc = RoadmapDoc::blank("闭环状态测试路线图");
        doc.note = "这是文档备注：保留整行说明。\n第二行备注".to_string();
        let mut task_a = RoadTask {
            id: "t-same".into(),
            code: "7".into(),
            subcategory: "同名子类".into(),
            name: "同名重点任务".into(),
            nodes: vec![
                node_with_items(
                    "全未勾节点",
                    "2098-06",
                    &[("标准甲", false), ("标准乙", false)],
                    &[("单位A", "张三")],
                ),
                node_with_items(
                    "部分勾节点",
                    "2098-06",
                    &[("标准一", true), ("标准二", false)],
                    &[("单位B", "李四")],
                ),
                node_with_items(
                    "全勾节点",
                    "2026-01",
                    &[("标准A", true), ("标准B", true)],
                    &[("单位C", "王五")],
                ),
                node_with_items(
                    "已过期未勾节点",
                    "2026-01",
                    &[("标准X", false), ("标准Y", false)],
                    &[("单位D", "赵六")],
                ),
                node_with_items("无标准手动状态节点", "2098-12", &[], &[("单位E", "钱七")]),
            ],
        };
        let mut node5 = doc_node_with_status("无标准进行中节点", NodeStatus::Doing);
        node5.due_date = "2098-12-31".to_string();
        task_a.nodes.push(node5);
        let task_same_2 = RoadTask {
            id: "t-same-2".into(),
            code: "7".into(),
            subcategory: "同名子类".into(),
            name: "同名重点任务".into(),
            nodes: vec![node_with_items(
                "第二个任务的独立节点",
                "2098-09",
                &[("唯一标准", true)],
                &[("单位F", "孙八")],
            )],
        };
        let task_same_3 = RoadTask {
            id: "t-same-3".into(),
            code: "7".into(),
            subcategory: "同名子类".into(),
            name: "同名重点任务".into(),
            nodes: vec![node_with_items(
                "第三个同名任务的节点",
                "2098-10",
                &[],
                &[("单位G", "周九")],
            )],
        };
        let task_empty = RoadTask {
            id: "t-empty".into(),
            code: "8".into(),
            subcategory: "空类".into(),
            name: "零节点重点任务".into(),
            nodes: Vec::new(),
        };
        doc.categories.push(RoadCategory {
            id: "c1".into(),
            name: "综合类别".into(),
            tasks: vec![task_a, task_same_2, task_same_3, task_empty],
        });

        let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        assert!(
            sheets
                .iter()
                .any(|s| s.name == super::super::meta::META_SHEET_NAME && s.hidden)
        );
        let preview = parse_import(&bytes).unwrap();
        assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
        let ImportedDoc::Roadmap(back) = preview.doc else {
            panic!("应为路线图");
        };
        assert_eq!(back.note, doc.note);
        assert_eq!(back.categories.len(), 1);
        assert_eq!(
            back.categories[0].tasks.len(),
            4,
            "相邻同码同名任务不被合并"
        );
        for (ti, orig_task) in doc.categories[0].tasks.iter().enumerate() {
            let got_task = &back.categories[0].tasks[ti];
            assert_eq!(got_task.name, orig_task.name);
            assert_eq!(got_task.nodes.len(), orig_task.nodes.len());
            for (oi, orig_node) in orig_task.nodes.iter().enumerate() {
                let got_node = &got_task.nodes[oi];
                assert_eq!(got_node.name, orig_node.name);
                assert_eq!(got_node.done_flags(), orig_node.done_flags());
                assert_eq!(got_node.effective_status(), orig_node.effective_status());
                assert_eq!(got_node.status, orig_node.status);
            }
        }
        assert_eq!(back.categories[0].tasks[3].nodes.len(), 0);
    }

    #[test]
    fn roadmap_edited_acceptance_text_does_not_inherit_old_done() {
        let mut doc = RoadmapDoc::blank("改字不继承勾选");
        let orig = node_with_items(
            "验收节点",
            "2098-06",
            &[("标准甲", true), ("标准乙", true)],
            &[("单位", "张三")],
        );
        doc.categories.push(RoadCategory {
            id: "c1".into(),
            name: "类别".into(),
            tasks: vec![RoadTask {
                id: "t1".into(),
                code: "1".into(),
                subcategory: "子".into(),
                name: "任务".into(),
                nodes: vec![orig],
            }],
        });
        let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
        let mut sheets = read_workbook(&bytes).unwrap();
        let data_sheet = sheets
            .iter_mut()
            .find(|s| s.name == SHEET_NAME)
            .expect("主表");
        let mut target_row = None;
        for r in 0..data_sheet.max_row {
            if data_sheet.raw_text(r, 3) == "验收节点" {
                target_row = Some(r);
                break;
            }
        }
        let r = target_row.expect("找到节点行");
        // 用户在 Excel 把第 1 条标准文字改掉了；第 2 条未改。
        let cell = data_sheet
            .cells
            .get_mut(&(r, 6))
            .expect("检验标准单元格存在");
        cell.text = Arc::from("用户新改的标准文字\n标准乙");
        let parsed = import_roadmap(&sheets).unwrap();
        let node = &parsed.doc.categories[0].tasks[0].nodes[0];
        assert_eq!(node.acceptance_items.len(), 2);
        assert_eq!(node.acceptance_items[0].text, "用户新改的标准文字");
        assert!(!node.acceptance_items[0].done, "改过的标准不得继承旧 done");
        assert!(node.acceptance_items[1].done, "未改文字的标准仍继承 done");
        assert_eq!(node.effective_status(), NodeStatus::Doing);
    }

    #[test]
    fn categories_33_and_100_roundtrip_twice_without_ordinal_growth() {
        for count in [33usize, 100usize] {
            let mut doc = RoadmapDoc::blank("多类别序号测试");
            for ci in 0..count {
                doc.categories.push(RoadCategory {
                    id: format!("cat-{ci}"),
                    name: format!("类别名称{ci}"),
                    tasks: vec![RoadTask {
                        id: format!("task-{ci}"),
                        code: format!("{ci}"),
                        subcategory: "子".into(),
                        name: format!("任务{ci}"),
                        nodes: vec![node_with_items(
                            &format!("节点{ci}"),
                            "2027-06",
                            &[("标准", false)],
                            &[("单位", "负责人")],
                        )],
                    }],
                });
            }
            let mut current_bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
            for _ in 0..2 {
                let ImportedDoc::Roadmap(back) = parse_import(&current_bytes).unwrap().doc else {
                    panic!("应为路线图");
                };
                let names: Vec<&str> = back.categories.iter().map(|c| c.name.as_str()).collect();
                let expected: Vec<&str> = doc.categories.iter().map(|c| c.name.as_str()).collect();
                assert_eq!(names, expected, "{count} 个类别 round-trip 名字不累加序号");
                current_bytes = export_roadmap_xlsx(&back, &RoadmapFilter::default()).unwrap();
            }
        }
    }

    fn doc_node_with_status(name: &str, status: NodeStatus) -> RoadNode {
        RoadNode {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            status,
            ..Default::default()
        }
    }

    #[test]
    fn roadmap_filter_category_id_validation_keyword_and_export_rules() {
        let mut doc = RoadmapDoc::blank("筛选测试");
        doc.categories.push(RoadCategory {
            id: "c-course".into(),
            name: "课程".into(),
            tasks: vec![RoadTask {
                id: "t1".into(),
                code: "1".into(),
                subcategory: "理论".into(),
                name: "任务一".into(),
                nodes: vec![node_with_items(
                    "节点一",
                    "2026-06",
                    &[("标准", false)],
                    &[("教务处", "王敏、王敏华")],
                )],
            }],
        });
        doc.categories.push(RoadCategory {
            id: "c-build".into(),
            name: "课程建设".into(),
            tasks: vec![RoadTask {
                id: "t2".into(),
                code: "2".into(),
                subcategory: "实践".into(),
                name: "任务二".into(),
                nodes: vec![node_with_items(
                    "节点二",
                    "2026-09",
                    &[],
                    &[("教务处", "王敏华")],
                )],
            }],
        });

        // category_id 精确匹配，不串「课程」与「课程建设」。
        let by_id = RoadmapFilter {
            category_id: "c-course".into(),
            ..Default::default()
        };
        assert!(!by_id.is_empty());
        let filtered = by_id.apply(&doc);
        assert_eq!(filtered.categories.len(), 1);
        assert_eq!(filtered.categories[0].id, "c-course");

        // 类别文本模糊匹配「课程」两个都中（旧语义保留给文本筛选）。
        let by_text = RoadmapFilter {
            category: "课程".into(),
            ..Default::default()
        };
        assert_eq!(by_text.apply(&doc).categories.len(), 2);

        // keyword 大小写无关且包含类别名，UI 谓词与 apply 一致。
        let kw_cn = RoadmapFilter {
            keyword: "课程建设".into(),
            ..Default::default()
        };
        let kw_ui_count = doc
            .categories
            .iter()
            .map(|c| {
                c.tasks
                    .iter()
                    .map(|t| {
                        t.nodes
                            .iter()
                            .filter(|n| kw_cn.matches_node(c, t, n))
                            .count()
                    })
                    .sum::<usize>()
            })
            .sum::<usize>();
        let kw_apply_count = kw_cn.apply(&doc).counts().1;
        assert_eq!(kw_ui_count, kw_apply_count);
        assert_eq!(kw_apply_count, 1);
        // 用英文编号验证 ASCII 大小写无关。
        let en_kw = RoadmapFilter {
            keyword: "abc-1".into(),
            ..Default::default()
        };
        let mut en_doc = doc.clone();
        en_doc.categories[0].tasks[0].code = "ABC-1".to_string();
        assert_eq!(en_kw.apply(&en_doc).counts().1, 1);

        // 非法年月 / 起止倒置：validation_error Some、due_in_range false、导出 Err。
        for bad in [
            RoadmapFilter {
                due_from: "2026-13".into(),
                ..Default::default()
            },
            RoadmapFilter {
                due_to: "abc".into(),
                ..Default::default()
            },
            RoadmapFilter {
                due_from: "2026-10".into(),
                due_to: "2026-03".into(),
                ..Default::default()
            },
            RoadmapFilter {
                due_from: "2026--1".into(),
                ..Default::default()
            },
        ] {
            assert!(bad.validation_error().is_some(), "{bad:?}");
            assert!(!bad.due_in_range("2026-06"));
            assert!(!bad.due_in_range(""));
            assert!(export_roadmap_xlsx(&doc, &bad).is_err());
        }

        // 非空筛选匹配不到任何节点时导出报错；空筛选骨架允许导出。
        let zero_match = RoadmapFilter {
            keyword: "完全不存在的词XYZ".into(),
            ..Default::default()
        };
        assert!(export_roadmap_xlsx(&doc, &zero_match).is_err());
        let blank = RoadmapDoc::blank("空白模板");
        assert!(export_roadmap_xlsx(&blank, &RoadmapFilter::default()).is_ok());

        // owner_exact 拆出的个人与单位、状态精确筛选。
        let owner_filter = RoadmapFilter {
            owner: "王敏".into(),
            ..Default::default()
        };
        assert_eq!(owner_filter.apply(&doc).counts().1, 2);
        let unit_filter = RoadmapFilter {
            unit: "教务".into(),
            ..Default::default()
        };
        assert_eq!(unit_filter.apply(&doc).counts().1, 2);
    }

    #[test]
    fn roadmap_import_due_lenient_normalization_and_pair_owner_not_expanded() {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        for (col, text) in [
            (0u16, "编号"),
            (1, "类别"),
            (2, "重点任务"),
            (4, "时间节点"),
            (7, "责任单位"),
            (8, "责任人"),
        ] {
            sheet.write_string(1, col, text).unwrap();
        }
        sheet.write_string(2, 0, "一、能力线").unwrap();
        sheet.write_string(3, 0, "1").unwrap();
        sheet.write_string(3, 1, "子").unwrap();
        sheet.write_string(3, 2, "任务").unwrap();
        sheet.write_string(3, 3, "节点一").unwrap();
        sheet.write_string(3, 4, "2026-6").unwrap();
        sheet.write_string(3, 7, "教务处\n科研处").unwrap();
        sheet.write_string(3, 8, "张三、李四\n王五").unwrap();
        sheet.write_string(4, 0, "2").unwrap();
        sheet.write_string(4, 1, "子").unwrap();
        sheet.write_string(4, 2, "任务").unwrap();
        sheet.write_string(4, 3, "节点二").unwrap();
        sheet.write_string(4, 4, "待定").unwrap();
        let bytes = workbook.save_to_buffer().unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let parsed = import_roadmap(&sheets).unwrap();
        assert_eq!(
            parsed.doc.categories[0].tasks.len(),
            2,
            "编号 1 与编号 2 是两个重点任务"
        );
        let nodes0 = &parsed.doc.categories[0].tasks[0].nodes;
        assert_eq!(nodes0.len(), 1);
        assert_eq!(nodes0[0].due_date, "2026-06-30");
        assert_eq!(nodes0[0].responsible.len(), 2, "原 pair 行不扩行");
        assert_eq!(nodes0[0].responsible[0].owner, "张三、李四");
        let nodes1 = &parsed.doc.categories[0].tasks[1].nodes;
        assert_eq!(nodes1.len(), 1);
        assert_eq!(nodes1[0].due_date, "待定", "无法识别的时间原文原样保留");
        assert_eq!(
            nodes1[0].responsible, nodes0[0].responsible,
            "后一节点整格空责任按列沿用上方节点，沿用不因换重点任务重置"
        );
        assert!(parsed.warnings.iter().any(|w| w.contains("原样保留")));
    }

    #[test]
    fn roadmap_utf16_over_32767_has_located_error_and_no_formula_injection() {
        let mut doc = RoadmapDoc::blank("长度测试");
        let mut long_node = node_with_items("长文本节点", "2027-06", &[], &[]);
        // 17000 个 emoji 是 34000 个 UTF-16 码元（字符数不到 32767，码元超）。
        long_node.deliverable = "😀".repeat(17_000);
        doc.categories.push(RoadCategory {
            id: "c1".into(),
            name: "长度类别".into(),
            tasks: vec![RoadTask {
                id: "t1".into(),
                code: "1".into(),
                subcategory: "子".into(),
                name: "长度任务".into(),
                nodes: vec![long_node],
            }],
        });
        let err = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("长度类别") && msg.contains("长度任务") && msg.contains("成果形式"),
            "{msg}"
        );
        assert!(msg.contains("32767"), "{msg}");

        // 公式注入文本
        let mut safe_node = node_with_items(
            "=1+1",
            "2027-06",
            &[("=SUM(A1:A9)", false)],
            &[("=cmd", "=HYPERLINK(1)")],
        );
        safe_node.name = "=HYPERLINK(\"http://evil\")".to_string();
        doc.categories[0].tasks[0].nodes = vec![safe_node.clone()];
        doc.title = "=title".to_string();
        let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
        // 直接检查 zip 内 worksheet XML 没有 <f>。
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])).unwrap();
        let mut xml = String::new();
        {
            use std::io::Read;
            archive
                .by_name("xl/worksheets/sheet1.xml")
                .unwrap()
                .read_to_string(&mut xml)
                .unwrap();
        }
        assert!(
            !xml.contains("<f>") && !xml.contains("<f "),
            "公式注入不得生成公式节点"
        );
        let (sheets, _) = read_workbook_with_warnings(&bytes).unwrap();
        let parsed = import_roadmap(&sheets).unwrap();
        assert_eq!(parsed.doc.title, "=title");
        assert_eq!(
            parsed.doc.categories[0].tasks[0].nodes[0].name,
            safe_node.name
        );
        assert_eq!(
            parsed.doc.categories[0].tasks[0].nodes[0].acceptance,
            "=SUM(A1:A9)"
        );
    }

    trait DoneFlags {
        fn done_flags(&self) -> Vec<bool>;
    }
    impl DoneFlags for RoadNode {
        fn done_flags(&self) -> Vec<bool> {
            self.acceptance_items.iter().map(|i| i.done).collect()
        }
    }
}
