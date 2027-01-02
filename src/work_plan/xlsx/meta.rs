//! 隐藏辅助信息工作表（`_gongwen_plan_meta`）与 Excel 单元格长度预检。
//!
//! 可见单元格永远是用户编辑的权威来源；隐藏表只补充可见表格没有表达的勾选态、
//! 备注、空任务占位与导出任务行边界。字符串一律走 `write_string` 系列写入，防公式注入。

use super::read::Sheet;
use anyhow::{Result, bail};
use rust_xlsxwriter::{Format, Workbook, Worksheet};
use serde::{Deserialize, Serialize};

/// 隐藏元数据工作表的固定名称。
pub const META_SHEET_NAME: &str = "_gongwen_plan_meta";
/// 路线图中 0 节点重点任务的可见占位文本（用户改成真实节点名则按普通节点导入）。
pub const EMPTY_NODE_PLACEHOLDER: &str = "（暂无节点）";
/// Excel 单个单元格字符串的 UTF-16 码元上限。
pub const EXCEL_MAX_CELL_UTF16: usize = 32_767;
/// 元数据 JSON 每个分块的最大 UTF-16 码元数（留出充足余量）。
const META_CHUNK_UTF16: usize = 30_000;
/// 隐藏表首行标记，用于区分本程序写的 meta 与同名普通表。
const META_MARKER: &str = "gongwen-plan-meta-v1";
const META_FORMAT_VERSION: u32 = 1;

pub const KIND_ROADMAP: &str = "roadmap";
pub const KIND_WEEKLY_MATRIX: &str = "weekly_matrix";
pub const KIND_WEEKLY_SINGLE: &str = "weekly_single";

/// 预检单个字符串是否超过 Excel 32767 个 UTF-16 码元上限；超过时给出带定位的错误。
pub fn ensure_excel_cell_len(text: &str, context: &str) -> Result<()> {
    let units = text.encode_utf16().count();
    if units > EXCEL_MAX_CELL_UTF16 {
        bail!(
            "{context}：单元格内容共 {units} 个字符（UTF-16 码元），超过 Excel 单格 32767 字符上限，请精简后重试"
        );
    }
    Ok(())
}

/// 带长度预检的安全字符串写入（不把 `=` 开头的文本当公式）。
pub(crate) fn write_cell(
    sheet: &mut Worksheet,
    row: u32,
    col: u16,
    text: &str,
    format: &Format,
    context: &str,
) -> Result<()> {
    ensure_excel_cell_len(text, context)?;
    sheet.write_string_with_format(row, col, text, format)?;
    Ok(())
}

/// 带长度预检的安全合并字符串写入；退化为单格时走普通写入。
#[allow(clippy::too_many_arguments)]
pub(crate) fn merge_cell(
    sheet: &mut Worksheet,
    r1: u32,
    c1: u16,
    r2: u32,
    c2: u16,
    text: &str,
    format: &Format,
    context: &str,
) -> Result<()> {
    if r1 == r2 && c1 == c2 {
        return write_cell(sheet, r1, c1, text, format, context);
    }
    ensure_excel_cell_len(text, context)?;
    sheet.merge_range(r1, c1, r2, c2, text, format)?;
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaAcceptItem {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoadRowMeta {
    /// 0-based Excel 行号。
    pub row: u32,
    #[serde(default)]
    pub is_task_start: bool,
    #[serde(default)]
    pub is_empty_task: bool,
    #[serde(default)]
    pub ci: usize,
    #[serde(default)]
    pub ti: usize,
    #[serde(default)]
    pub ni: usize,
    #[serde(default)]
    pub task_code: String,
    #[serde(default)]
    pub task_name: String,
    #[serde(default)]
    pub node_name: String,
    #[serde(default)]
    pub acceptance: Vec<MetaAcceptItem>,
    /// 原节点状态文本（`NodeStatus::label()`，`from_filter_text` 可完整还原）。
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub exported_text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeeklyTaskMeta {
    #[serde(default)]
    pub task_index: usize,
    /// 0-based 行号：单周表为任务行，矩阵表同 `plan_row`。
    #[serde(default)]
    pub row: u32,
    #[serde(default)]
    pub plan_row: Option<u32>,
    #[serde(default)]
    pub exec_row: Option<u32>,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub week_status: String,
    #[serde(default)]
    pub week_start: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanMeta {
    pub format: u32,
    pub kind: String,
    pub source_sheet: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub week_start: String,
    #[serde(default)]
    pub weeks: Vec<String>,
    #[serde(default)]
    pub roadmap_rows: Vec<RoadRowMeta>,
    #[serde(default)]
    pub weekly_tasks: Vec<WeeklyTaskMeta>,
}

impl Default for PlanMeta {
    fn default() -> Self {
        Self {
            format: META_FORMAT_VERSION,
            kind: String::new(),
            source_sheet: String::new(),
            note: String::new(),
            week_start: String::new(),
            weeks: Vec::new(),
            roadmap_rows: Vec::new(),
            weekly_tasks: Vec::new(),
        }
    }
}

impl PlanMeta {
    pub fn new(kind: &str, source_sheet: &str, note: &str) -> Self {
        Self {
            format: META_FORMAT_VERSION,
            kind: kind.to_string(),
            source_sheet: source_sheet.to_string(),
            note: note.to_string(),
            ..Default::default()
        }
    }

    pub fn matches(&self, sheet_name: &str, kind: &str) -> bool {
        self.format == META_FORMAT_VERSION && self.kind == kind && self.source_sheet == sheet_name
    }
}

/// 把工作簿的元数据写进隐藏工作表（放在主数据表之后，主表保持第一个可见激活）。
pub fn write_meta_sheet(workbook: &mut Workbook, meta: &PlanMeta) -> Result<()> {
    let json = serde_json::to_string(meta)?;
    let chunks = chunk_utf16(&json, META_CHUNK_UTF16);
    let sheet = workbook.add_worksheet();
    sheet.set_name(META_SHEET_NAME)?;
    let plain = Format::new();
    write_cell(sheet, 0, 0, META_MARKER, &plain, "元数据标记")?;
    for (index, chunk) in chunks.iter().enumerate() {
        let r = (index + 1) as u32;
        let idx_text = index.to_string();
        write_cell(sheet, r, 0, &idx_text, &plain, "元数据分块序号")?;
        write_cell(sheet, r, 1, chunk, &plain, "元数据分块")?;
    }
    sheet.set_hidden(true);
    Ok(())
}

/// 按 UTF-16 码元数切分字符串，绝不拆开一个 Unicode 标量（含代理对字符）。
fn chunk_utf16(text: &str, max_units: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_units = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if current_units + len > max_units && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
            current_units = 0;
        }
        current.push(ch);
        current_units += len;
    }
    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// 这个 Sheet 是否是隐藏辅助表（含被用户隐藏的工作表，均不作为业务数据表解析）。
pub fn is_meta_or_hidden_sheet(sheet: &Sheet) -> bool {
    sheet.name == META_SHEET_NAME || sheet.hidden
}

/// 从工作簿列表读取并还原 `PlanMeta`；没有或损坏时返回 `None`（不阻塞可见表格导入）。
pub fn load_from_sheets(sheets: &[Sheet]) -> Option<PlanMeta> {
    let sheet = sheets.iter().find(|s| s.name == META_SHEET_NAME)?;
    if sheet.raw_text(0, 0).trim() != META_MARKER {
        return None;
    }
    let mut numbered: Vec<(usize, String)> = Vec::new();
    let max_row = sheet.max_row.min(200_000);
    for r in 1..max_row {
        let Ok(index) = sheet.raw_text(r, 0).trim().parse::<usize>() else {
            continue;
        };
        let text = sheet.raw_text(r, 1);
        if !text.is_empty() {
            numbered.push((index, text.to_string()));
        }
        if numbered.len() >= 20_000 {
            break;
        }
    }
    if numbered.is_empty() {
        return None;
    }
    numbered.sort_by_key(|(index, _)| *index);
    let total_len: usize = numbered.iter().map(|(_, s)| s.len()).sum();
    if total_len > 64 * 1024 * 1024 {
        return None;
    }
    let mut json = String::with_capacity(total_len);
    for (_, chunk) in numbered {
        json.push_str(&chunk);
    }
    let meta: PlanMeta = serde_json::from_str(&json).ok()?;
    (meta.format == META_FORMAT_VERSION && !meta.kind.is_empty()).then_some(meta)
}
