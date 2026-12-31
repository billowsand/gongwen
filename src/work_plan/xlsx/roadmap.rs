//! 路线图报表的 Excel 导出与导入。
//!
//! 版式照着 `examples/工作计划_路线图_测试样例.xlsx` 的「路线图 (汇总)」页：大标题、两行合并表头
//! （「重点任务」跨 C:D 两列）、类别通栏「一、能力线(15项任务，42个节点)」、同一重点
//! 任务的编号 / 子类别 / 重点任务纵向合并、时间节点写成「2026年\\n6月」、责任单位与
//! 责任人按行一一对应。导入时反过来按这些特征还原层级。

use super::read::Sheet;
use crate::work_plan::model::*;
use crate::work_plan::week;
use anyhow::{Context, Result};
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook};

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

/// 导出前筛选：时间按节点时间节点落在起止年月内过滤（含两端）；其余按字段包含匹配。空表示不筛。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoadmapFilter {
    /// 开始年月（`YYYY-MM`，也接受 `2026`、`2026年7月`；只填年份按 1 月处理）。
    pub due_from: String,
    /// 结束年月（`YYYY-MM`；只填年份按 12 月处理）。
    pub due_to: String,
    pub category: String,
    pub subcategory: String,
    pub owner: String,
    pub unit: String,
    pub status: String,
    pub keyword: String,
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
    }

    /// 解析开始年月；空串或非法输入返回 `None`。
    pub fn start_ym(&self) -> Option<(i32, u32)> {
        week::parse_month_bound(&self.due_from, false)
    }

    /// 解析结束年月；空串或非法输入返回 `None`。
    pub fn end_ym(&self) -> Option<(i32, u32)> {
        week::parse_month_bound(&self.due_to, true)
    }

    /// 节点是否落在起止年月范围内（含两端）。
    /// 起止年月都未填时恒为真；限定了范围时，缺失或非法时间节点的节点不保留。
    pub fn due_in_range(&self, due_ym: &str) -> bool {
        let from = self.start_ym();
        let to = self.end_ym();
        if from.is_none() && to.is_none() {
            return true;
        }
        let Some(due) = week::parse_ym(due_ym).or_else(|| week::parse_due_ym(due_ym)) else {
            return false;
        };
        from.is_none_or(|bound| due >= bound) && to.is_none_or(|bound| due <= bound)
    }

    fn node_matches(&self, category: &RoadCategory, task: &RoadTask, node: &RoadNode) -> bool {
        if !self.due_in_range(&node.due_ym) {
            return false;
        }
        if !contains(&category.name, &self.category) {
            return false;
        }
        if !contains(&task.subcategory, &self.subcategory) {
            return false;
        }
        if !self.owner.trim().is_empty()
            && !node
                .responsible
                .iter()
                .any(|pair| contains(&pair.owner, &self.owner))
        {
            return false;
        }
        if !self.unit.trim().is_empty()
            && !node
                .responsible
                .iter()
                .any(|pair| contains(&pair.unit, &self.unit))
        {
            return false;
        }
        if !self.status.trim().is_empty()
            && !node.effective_status().label().contains(self.status.trim())
        {
            return false;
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
            .iter()
            .any(|text| text.contains(keyword))
                || node
                    .responsible
                    .iter()
                    .any(|pair| pair.unit.contains(keyword) || pair.owner.contains(keyword));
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
                    .filter(|node| self.node_matches(category, task, node))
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

fn contains(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim();
    needle.is_empty() || haystack.contains(needle)
}

/// 生成路线图 Excel 字节（未加密；加密封装交给统一导出会话）。
pub fn export_roadmap_xlsx(doc: &RoadmapDoc, filter: &RoadmapFilter) -> Result<Vec<u8>> {
    let filtered = filter.apply(doc);
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.set_name(SHEET_NAME)?;
    for (index, width) in COL_WIDTHS.iter().enumerate() {
        sheet.set_column_width(index as u16, *width)?;
    }

    let title_format = Format::new()
        .set_font_name("方正小标宋简体")
        .set_font_size(24)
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
    sheet.merge_range(0, 0, 0, 8, &title, &title_format)?;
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
        sheet.write_string_with_format(1, col, header, &header_format)?;
    }
    sheet.merge_range(1, 2, 1, 3, HEADERS[2], &header_format)?;
    sheet.set_row_height(1, 22)?;

    let mut row: u32 = 2;
    for (ci, category) in filtered.categories.iter().enumerate() {
        let tasks = category.tasks.len();
        let nodes: usize = category.tasks.iter().map(|task| task.nodes.len()).sum();
        let band = format!(
            "{}、{}({}项任务，{}个节点)",
            crate::cn_num::to_cn((ci + 1) as u64),
            category.name.trim(),
            tasks,
            nodes
        );
        sheet.merge_range(row, 0, row, 8, &band, &band_format)?;
        sheet.set_row_height(row, 24)?;
        row += 1;

        for task in &category.tasks {
            let node_count = task.nodes.len().max(1) as u32;
            let first = row;
            let last = row + node_count - 1;
            // 编号 / 子类别（样表表头写「类别」）/ 重点任务：同一任务纵向合并。
            if node_count > 1 {
                sheet.merge_range(first, 0, last, 0, task.code.trim(), &center_format)?;
                sheet.merge_range(first, 1, last, 1, task.subcategory.trim(), &center_format)?;
                sheet.merge_range(first, 2, last, 2, task.name.trim(), &body_format)?;
            } else {
                sheet.write_string_with_format(first, 0, task.code.trim(), &center_format)?;
                sheet.write_string_with_format(
                    first,
                    1,
                    task.subcategory.trim(),
                    &center_format,
                )?;
                sheet.write_string_with_format(first, 2, task.name.trim(), &body_format)?;
            }
            if task.nodes.is_empty() {
                for col in 3..9 {
                    sheet.write_string_with_format(first, col, "", &body_format)?;
                }
                sheet.set_row_height(first, 20)?;
                row += 1;
                continue;
            }
            let mut max_lines = 1usize;
            for (ni, node) in task.nodes.iter().enumerate() {
                let r = first + ni as u32;
                let due = week::format_due_cell(&node.due_ym);
                let (units, owners) = responsible_columns(&node.responsible);
                let cells: [(&str, &Format); 6] = [
                    (node.name.trim(), &body_format),
                    (&due, &center_format),
                    (node.deliverable.trim(), &body_format),
                    (node.acceptance.trim(), &body_format),
                    (&units, &body_format),
                    (&owners, &body_format),
                ];
                for (offset, (text, format)) in cells.iter().enumerate() {
                    let col = 3 + offset as u16;
                    sheet.write_string_with_format(r, col, *text, format)?;
                }
                let lines = [
                    lines_needed(node.name.trim(), COL_WIDTHS[3]),
                    lines_needed(&due, COL_WIDTHS[4]),
                    lines_needed(node.deliverable.trim(), COL_WIDTHS[5]),
                    lines_needed(node.acceptance.trim(), COL_WIDTHS[6]),
                    lines_needed(&units, COL_WIDTHS[7]),
                    lines_needed(&owners, COL_WIDTHS[8]),
                    lines_needed(task.name.trim(), COL_WIDTHS[2]),
                ]
                .into_iter()
                .max()
                .unwrap_or(1);
                max_lines = max_lines.max(lines);
            }
            // 每一行按该行自己的内容给高度（合并的三列借任务名估算）。
            for ni in 0..task.nodes.len() {
                let node = &task.nodes[ni];
                let (units, owners) = responsible_columns(&node.responsible);
                let lines = [
                    lines_needed(node.name.trim(), COL_WIDTHS[3]),
                    lines_needed(&week::format_due_cell(&node.due_ym), COL_WIDTHS[4]),
                    lines_needed(node.deliverable.trim(), COL_WIDTHS[5]),
                    lines_needed(node.acceptance.trim(), COL_WIDTHS[6]),
                    lines_needed(&units, COL_WIDTHS[7]),
                    lines_needed(&owners, COL_WIDTHS[8]),
                ]
                .into_iter()
                .max()
                .unwrap_or(1);
                let height = (lines as f64 * 15.5 + 6.0).clamp(20.0, 409.0);
                sheet.set_row_height(first + ni as u32, height)?;
            }
            if node_count > 1 {
                let merged_lines = lines_needed(task.name.trim(), COL_WIDTHS[2]);
                let _ = merged_lines;
                let _ = max_lines;
            }
            row += node_count;
        }
    }
    // 打印设置：横向 A4，按宽度缩到一页。
    sheet.set_landscape();
    sheet.set_paper_size(9);
    sheet.set_print_fit_to_pages(1, 0);
    // 冻结表头。
    sheet.set_freeze_panes(2, 0)?;
    Ok(workbook.save_to_buffer()?)
}

fn responsible_columns(pairs: &[Responsible]) -> (String, String) {
    let units: Vec<&str> = pairs
        .iter()
        .filter(|pair| !(pair.unit.trim().is_empty() && pair.owner.trim().is_empty()))
        .map(|pair| pair.unit.trim())
        .collect();
    let owners: Vec<&str> = pairs
        .iter()
        .filter(|pair| !(pair.unit.trim().is_empty() && pair.owner.trim().is_empty()))
        .map(|pair| pair.owner.trim())
        .collect();
    (units.join("\n"), owners.join("\n"))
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

/// 导入结果：解析出的路线图与逐行提示。
pub struct RoadmapImport {
    pub doc: RoadmapDoc,
    pub warnings: Vec<String>,
}

/// 判断这份工作簿像不像路线图（找得到「重点任务」表头）。
pub fn looks_like_roadmap(sheets: &[Sheet]) -> bool {
    sheets.iter().any(|sheet| header_columns(sheet).is_some())
}

/// 从工作簿解析路线图。`sheets` 来自 [`read_workbook`]。
pub fn import_roadmap(sheets: &[Sheet]) -> Result<RoadmapImport> {
    let sheet = sheets
        .iter()
        .find(|sheet| header_columns(sheet).is_some())
        .context("找不到路线图表格（需要含「重点任务」等表头的工作表）")?;
    let header = header_columns(sheet).context("找不到路线图表头")?;
    let title = top_title(sheet, header.row).unwrap_or_else(|| "导入的路线图".to_string());
    let mut warnings = Vec::new();
    let mut doc = RoadmapDoc::blank(title);
    let mut category: Option<RoadCategory> = None;
    let mut task: Option<RoadTask> = None;
    let mut carry_code = String::new();
    let mut carry_sub = String::new();
    let mut carry_task = String::new();
    let mut last_row = header.row;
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
        let band_text = sheet.raw_text(r, 0).trim().to_string();
        let others_empty = !sheet.row_has_text_outside(r, 0);
        if band_text.is_empty() && others_empty {
            continue;
        }
        // 通栏分类行：整行合并，或除 A 列外没有内容且带中文序号「一、」。
        let merged_band = sheet.is_merge_origin(r, 0).is_some_and(|rect| rect.c2 >= 6);
        let is_band =
            !band_text.is_empty() && (merged_band || (others_empty && band_text.contains('、')));
        if is_band {
            if let Some(mut previous) = category.take() {
                if let Some(t) = task.take() {
                    push_task(&mut previous, t);
                }
                doc.categories.push(previous);
            }
            task = None;
            carry_code.clear();
            carry_sub.clear();
            carry_task.clear();
            let name = parse_band_name(&band_text);
            category = Some(RoadCategory {
                id: uuid::Uuid::new_v4().to_string(),
                name,
                tasks: Vec::new(),
            });
            last_row = r;
            continue;
        }
        if category.is_none() {
            category = Some(RoadCategory {
                id: uuid::Uuid::new_v4().to_string(),
                name: "未分组".to_string(),
                tasks: Vec::new(),
            });
        }
        let get = |col: Option<usize>| -> String {
            col.map(|c| sheet.raw_text(r, c).trim().to_string())
                .unwrap_or_default()
        };
        let code_raw = get(Some(header.col_code));
        let sub_raw = get(Some(header.col_sub));
        let task_raw = get(Some(header.col_task));
        let node_name = get(Some(header.col_node));
        let due_raw = get(header.col_time);
        let deliverable = get(header.col_deliverable);
        let acceptance = get(header.col_acceptance);
        let units_raw = get(header.col_unit);
        let owners_raw = get(header.col_owner);

        // 去重空行：只有编号/子类别/重点任务重复但无节点内容时跳过。
        let has_node_content = !node_name.is_empty()
            || !due_raw.is_empty()
            || !deliverable.is_empty()
            || !acceptance.is_empty()
            || !units_raw.is_empty()
            || !owners_raw.is_empty();
        if !has_node_content {
            // 可能是带合并单元格导致重复读到的上一行；跳过。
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
        carry_code = code.clone();
        carry_sub = sub.clone();
        carry_task = task_name.clone();
        if node_name.is_empty() {
            warnings.push(format!(
                "第 {} 行缺少节点任务名称，已跳过该行，其余内容照常导入。",
                r + 1
            ));
            continue;
        }
        if task_name.is_empty() {
            task_name = "未命名任务".to_string();
            carry_task = task_name.clone();
            warnings.push(format!(
                "第 {} 行缺少重点任务名称，已记为「未命名任务」。",
                r + 1
            ));
        }

        let new_task = task.as_ref().is_none_or(|current| {
            current.code != code || current.subcategory != sub || current.name != task_name
        });
        if new_task {
            if let Some(previous) = task.take() {
                push_task(category.as_mut().expect("分类已建立"), previous);
            }
            task = Some(RoadTask {
                id: uuid::Uuid::new_v4().to_string(),
                code,
                subcategory: sub,
                name: task_name,
                nodes: Vec::new(),
            });
        }
        let due_ym = if due_raw.is_empty() {
            String::new()
        } else if let Some((year, month)) = week::parse_due_ym(&due_raw) {
            format!("{year:04}-{month:02}")
        } else {
            warnings.push(format!(
                "第 {} 行时间节点「{}」无法识别为年月，已原样保留。",
                r + 1,
                due_raw.replace('\n', " ")
            ));
            due_raw.replace('\n', "")
        };
        let units = split_lines(&units_raw);
        let owners = split_lines(&owners_raw);
        let count = units.len().max(owners.len());
        if units.len() != owners.len() && !units_raw.is_empty() && !owners_raw.is_empty() {
            warnings.push(format!(
                "第 {} 行责任单位 {} 个、责任人 {} 个，已按行号对齐，缺少的一侧留空。",
                r + 1,
                units.len(),
                owners.len()
            ));
        }
        let responsible = (0..count)
            .map(|index| Responsible {
                unit: units.get(index).cloned().unwrap_or_default(),
                owner: owners.get(index).cloned().unwrap_or_default(),
            })
            .collect();
        task.as_mut().expect("任务已建立").nodes.push(RoadNode {
            id: uuid::Uuid::new_v4().to_string(),
            name: node_name,
            due_ym,
            deliverable,
            acceptance,
            acceptance_items: Vec::new(),
            responsible,
            status: NodeStatus::None,
        });
        last_row = r;
    }
    if let Some(mut previous) = category.take() {
        if let Some(t) = task.take() {
            push_task(&mut previous, t);
        }
        doc.categories.push(previous);
    }
    // 导入的检验标准按换行拆成逐条可确认项（初始未确认）。
    for category in &mut doc.categories {
        for task in &mut category.tasks {
            for node in &mut task.nodes {
                node.acceptance_items = node.acceptance_list();
            }
        }
    }
    let _ = last_row;
    Ok(RoadmapImport { doc, warnings })
}

fn push_task(category: &mut RoadCategory, task: RoadTask) {
    category.tasks.push(task);
}

fn split_lines(text: &str) -> Vec<String> {
    text.split(['\n', '\r'])
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(|line| line.to_string())
        .collect()
}

/// 去掉通栏分组里的中文序号和末尾的计数括号：「一、能力线(15项任务，42个节点)」→「能力线」。
fn parse_band_name(raw: &str) -> String {
    let mut text = raw.trim().to_string();
    if let Some((byte_index, _)) = text.char_indices().find(|(_, ch)| *ch == '、')
        && byte_index <= 6
    {
        text = text[byte_index + '、'.len_utf8()..].to_string();
    }
    for open in ['(', '（'] {
        if let Some(index) = text.rfind(open) {
            let tail = &text[index..];
            if tail.contains("项任务") || tail.contains("节点") {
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
                _ => {}
            }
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
    use crate::work_plan::xlsx::read::read_workbook;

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
        assert_eq!(t2.nodes[0].due_ym, "2026-06");
        assert_eq!(t2.nodes[1].name, "完成一学期试点总结");
        assert_eq!(t2.nodes[1].due_ym, "2026-12");
        // 责任单位与责任人一一对应；一个节点可以有三对。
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
        let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        assert!(sheets.iter().any(|s| s.name == SHEET_NAME));
        let back = import_roadmap(&sheets).unwrap().doc;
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
                    assert_eq!(na.due_ym, nb.due_ym);
                    assert_eq!(na.deliverable, nb.deliverable);
                    assert_eq!(na.acceptance, nb.acceptance);
                    assert_eq!(na.responsible, nb.responsible);
                }
            }
        }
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
                    assert!(node.due_ym.starts_with("2026-"), "{}", node.due_ym);
                }
            }
        }
        assert!(filtered.counts().1 < doc.counts().1);
    }

    #[test]
    fn month_bounds_accept_year_and_chinese_months() {
        let filter = RoadmapFilter {
            due_from: "2026年7月".into(),
            due_to: "2026".into(),
            ..Default::default()
        };
        assert_eq!(filter.start_ym(), Some((2026, 7)));
        assert_eq!(filter.end_ym(), Some((2026, 12)));
        assert!(filter.due_in_range("2026-07"));
        assert!(filter.due_in_range("2026-12"));
        assert!(!filter.due_in_range("2026-06"));
        assert!(!filter.due_in_range(""));
        let invalid = RoadmapFilter {
            due_from: "2026-13".into(),
            ..Default::default()
        };
        assert_eq!(invalid.start_ym(), None);
        assert!(invalid.due_in_range(""));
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
        for category in &filtered.categories {
            for task in &category.tasks {
                for node in &task.nodes {
                    assert!(
                        node.due_ym.as_str() >= "2026-07" && node.due_ym.as_str() <= "2026-12",
                        "{}",
                        node.due_ym
                    );
                    nodes += 1;
                }
            }
        }
        assert_eq!(nodes, 4, "2026 下半年应有四个节点在范围内");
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
        // 缺节点名称的行应跳过并提示，但不能拖垮整份导入。
        sheet.write_string(4, 0, "1").unwrap();
        sheet.write_string(4, 4, "2026年7月").unwrap();
        sheet.write_string(5, 0, "1").unwrap();
        sheet.write_string(5, 1, "子类").unwrap();
        sheet.write_string(5, 2, "重点任务甲").unwrap();
        sheet.write_string(5, 3, "节点二").unwrap();
        sheet.write_string(5, 4, "2026年8月").unwrap();
        let bytes = workbook.save_to_buffer().unwrap();
        let sheets = read_workbook(&bytes).unwrap();
        let parsed = import_roadmap(&sheets).unwrap();
        assert_eq!(parsed.doc.categories.len(), 1);
        assert_eq!(parsed.doc.categories[0].tasks.len(), 1);
        let nodes = &parsed.doc.categories[0].tasks[0].nodes;
        assert_eq!(nodes.len(), 2, "坏行跳过，好行照常导入");
        assert_eq!(nodes[0].name, "节点一");
        assert_eq!(nodes[1].name, "节点二");
        assert!(
            parsed
                .warnings
                .iter()
                .any(|line| line.contains("缺少节点任务名称"))
        );
    }

    #[test]
    fn band_name_strips_ordinal_and_counts() {
        assert_eq!(parse_band_name("一、能力线(15项任务，42个节点)"), "能力线");
        assert_eq!(parse_band_name("二、保障线（3项任务，5个节点）"), "保障线");
    }
}
