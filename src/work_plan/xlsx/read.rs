//! 最小 xlsx 读取器：只取工作计划导入需要的几样东西——单元格文本、合并区域、
//! 单元格底色与日期格式信息。calamine 不公开单元格样式，状态色又必须从样表里读回来，所以
//! 直接读 OOXML（zip + roxmltree），不引入新依赖。
//!
//! 解析采取宽容策略：单个坏坐标、坏合并区、超限工作表只跳过并给出提示，
//! 不因为一处脏数据让整份工作簿都用不了；同时所有坐标、单元格数、合并区域
//! 面积都有上限，避免恶意文件拖垮内存或死循环。

use anyhow::{Context, Result, anyhow, bail};
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};
use std::sync::Arc;

/// 整份工作簿解压后的字节上限（与标准词库一致）。
const MAX_TOTAL_BYTES: u64 = crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES;
const MAX_ENTRIES: usize = 512;
/// Excel 工作表坐标上限（XFD 列 / 1048576 行）。
const MAX_ROWS: usize = 1_048_576;
const MAX_COLS: usize = 16_384;
/// 单个工作表最多保留的单元格数。
const MAX_SHEET_CELLS: usize = 200_000;
/// 单个工作表最多接受的合并区域数，以及合并区域展开的总格数上限。
const MAX_SHEET_MERGES: usize = 20_000;
const MAX_MERGE_AREA: usize = 500_000;
/// 共享字符串表最多读取的条目数。
const MAX_SHARED_STRINGS: usize = 500_000;
/// 每类逐格提示最多列出的明细条数（超出部分合并为一条计数提示）。
const MAX_DETAIL_WARNINGS: usize = 20;

/// 合并区域，行列从 0 开始，含两端。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub r1: usize,
    pub c1: usize,
    pub r2: usize,
    pub c2: usize,
}

/// 一个单元格：文本 + 底色（RGB，24 位；无填充为 None）。
#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: Arc<str>,
    pub fill: Option<u32>,
}

pub struct Sheet {
    pub name: String,
    pub cells: BTreeMap<(usize, usize), Cell>,
    pub merged: Vec<Rect>,
    pub max_row: usize,
    pub max_col: usize,
    /// 工作簿里被标记为隐藏（或 veryHidden）的工作表。
    pub hidden: bool,
    /// 合并区域内任意格 → 合并区左上角坐标（展开受 `MAX_MERGE_AREA` 限制）。
    merge_lookup: HashMap<(usize, usize), (usize, usize)>,
    /// 合并区左上角 → 合并区（只记不止一格的区域）。
    merge_origin: HashMap<(usize, usize), Rect>,
}

impl Sheet {
    /// 取单元格文本；合并区域内的非起点格取合并区左上角的值。
    pub fn text(&self, row: usize, col: usize) -> String {
        if let Some(cell) = self.cells.get(&(row, col))
            && !cell.text.is_empty()
        {
            return cell.text.to_string();
        }
        if let Some(&(origin_row, origin_col)) = self.merge_lookup.get(&(row, col))
            && let Some(cell) = self.cells.get(&(origin_row, origin_col))
        {
            return cell.text.to_string();
        }
        String::new()
    }

    pub fn raw_text(&self, row: usize, col: usize) -> &str {
        self.cells
            .get(&(row, col))
            .map(|cell| cell.text.as_ref())
            .unwrap_or("")
    }

    pub fn fill(&self, row: usize, col: usize) -> Option<u32> {
        self.cells.get(&(row, col)).and_then(|cell| cell.fill)
    }

    /// 该行除指定列外是否还有非空文本（只遍历实际存储的单元格，不按列宽空扫）。
    pub fn row_has_text_outside(&self, row: usize, col: usize) -> bool {
        self.cells
            .range((row, 0)..=(row, usize::MAX))
            .any(|(&(r, c), cell)| r == row && c != col && !cell.text.trim().is_empty())
    }

    /// 这个格是不是某个合并区域的起点（且区域不止一格）。
    pub fn is_merge_origin(&self, row: usize, col: usize) -> Option<Rect> {
        self.merge_origin.get(&(row, col)).copied()
    }
}

/// 测试用：解析整份 xlsx 字节，丢弃提示。
#[cfg(test)]
pub fn read_workbook(bytes: &[u8]) -> Result<Vec<Sheet>> {
    Ok(read_workbook_with_warnings(bytes)?.0)
}

/// 解析整份 xlsx 字节，同时返回跳过的坏数据提示（供导入预览展示）。
pub fn read_workbook_with_warnings(bytes: &[u8]) -> Result<(Vec<Sheet>, Vec<String>)> {
    if bytes.len() as u64 > MAX_TOTAL_BYTES {
        bail!(
            "工作簿文件过大（上限 {} MiB）",
            MAX_TOTAL_BYTES / 1024 / 1024
        );
    }
    crate::import::ensure_zip_entry_budget(Cursor::new(bytes), MAX_ENTRIES, MAX_TOTAL_BYTES)
        .map_err(|failure| anyhow!("{failure}"))?;
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).context("这不是一个可读的 xlsx 文件")?;
    let mut warnings = Vec::new();
    let shared = if let Some(xml) = read_entry(&mut archive, "xl/sharedStrings.xml") {
        let (strings, truncated) = parse_shared_strings(&xml);
        if truncated {
            warnings.push(format!(
                "共享字符串超过 {MAX_SHARED_STRINGS} 条，超出部分已忽略。"
            ));
        }
        strings
    } else {
        Vec::new()
    };
    let styles = read_entry(&mut archive, "xl/styles.xml")
        .map(|xml| parse_styles(&xml))
        .unwrap_or_default();
    let workbook =
        read_entry(&mut archive, "xl/workbook.xml").context("工作簿缺少 workbook.xml")?;
    let date1904 = parse_date1904(&workbook);
    let rels = read_entry(&mut archive, "xl/_rels/workbook.xml.rels").unwrap_or_default();
    let rel_map = parse_relationships(&rels);
    let sheet_list = parse_sheet_list(&workbook);
    let mut sheets = Vec::new();
    for (name, rid, hidden) in sheet_list {
        let Some(target) = rel_map.get(&rid) else {
            warnings.push(format!("工作表「{name}」缺少关系定义，已跳过。"));
            continue;
        };
        let Some(path) = normalize_target(target) else {
            warnings.push(format!("工作表「{name}」的路径无效，已跳过。"));
            continue;
        };
        let Some(xml) = read_entry(&mut archive, &path) else {
            warnings.push(format!("工作表「{name}」读取失败，已跳过。"));
            continue;
        };
        match parse_worksheet(&name, &xml, &shared, &styles, date1904) {
            Ok((mut sheet, sheet_warnings)) => {
                sheet.hidden = hidden;
                sheets.push(sheet);
                warnings.extend(sheet_warnings);
            }
            Err(error) => warnings.push(format!("工作表「{name}」解析失败，已跳过：{error}")),
        }
    }
    if sheets.is_empty() {
        let detail = if warnings.is_empty() {
            String::new()
        } else {
            format!("（{}）", warnings.join("；"))
        };
        bail!("工作簿里没有可读的工作表{detail}");
    }
    Ok((sheets, warnings))
}

fn read_entry(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let mut file = archive.by_name(name).ok()?;
    if file.size() > MAX_TOTAL_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    (&mut file)
        .take(MAX_TOTAL_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_TOTAL_BYTES {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn normalize_target(target: &str) -> Option<String> {
    let mut target = target.trim().replace('\\', "/");
    while let Some(rest) = target.strip_prefix("./") {
        target = rest.to_string();
    }
    let target = target.trim_start_matches('/');
    if target.is_empty()
        || target
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    if target.starts_with("xl/") {
        Some(target.to_string())
    } else {
        Some(format!("xl/{target}"))
    }
}

fn parse_shared_strings(xml: &str) -> (Vec<Arc<str>>, bool) {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return (Vec::new(), false);
    };
    let mut out = Vec::new();
    let mut truncated = false;
    for si in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "si")
    {
        if out.len() >= MAX_SHARED_STRINGS {
            truncated = true;
            break;
        }
        let text = si
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "t")
            .filter_map(|t| t.text())
            .collect::<String>();
        out.push(Arc::from(text));
    }
    (out, truncated)
}

#[derive(Default, Clone, Debug)]
struct Styles {
    fills: Vec<Option<u32>>,
    is_date: Vec<bool>,
    /// 与 `is_date` 平行：该日期格式是否精确到「日」（含 `d`）。`yyyy-mm` 之类为 false。
    date_has_day: Vec<bool>,
}

/// 内置日期/时间 numFmtId（含东亚区域常见日期 id）。
fn is_builtin_date_num_fmt(id: u32) -> bool {
    matches!(id, 14..=22 | 27..=36 | 45..=47 | 50..=58)
}

/// 去掉 formatCode 中引号字面量、转义符与颜色/条件段（保留 [h] 等时间标记）。
fn clean_date_format_code(code: &str) -> String {
    let mut cleaned = String::new();
    let mut chars = code.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                while let Some(inner) = chars.next() {
                    if inner == '"' {
                        if chars.peek() == Some(&'"') {
                            chars.next();
                            continue;
                        }
                        break;
                    }
                }
            }
            '\\' => {
                chars.next();
            }
            '_' | '*' => {
                // 下划线/星号后的对齐或填充字符忽略。
                chars.next();
            }
            '[' => {
                let mut inner = String::new();
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                    inner.push(c);
                }
                let low = inner.trim().to_ascii_lowercase();
                // 保留 [h]/[hh]/[mm]/[ss] 这类累计时间标记。
                if !low.is_empty()
                    && low
                        .chars()
                        .all(|c| matches!(c, 'h' | 'm' | 's' | '0'..='9' | '.' | ' '))
                    && low.chars().any(|c| matches!(c, 'h' | 'm' | 's'))
                {
                    cleaned.push_str(&low);
                }
            }
            _ => cleaned.push(ch),
        }
    }
    cleaned
}

/// 自定义 formatCode 是否为日期/时间格式：清理后看是否含 y/m/d/h/s 等日期时间代码。
fn is_date_format_code(code: &str) -> bool {
    let cleaned = clean_date_format_code(code);
    let lower = cleaned.to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    // 纯数字/百分比/千分位/科学计数段（非日期）。
    if lower.chars().all(|c| {
        matches!(
            c,
            '0'..='9' | '#' | '?' | '.' | ',' | '%' | 'e' | '+' | '-' | '/' | ' '
        )
    }) {
        return false;
    }
    lower
        .chars()
        .any(|c| matches!(c, 'y' | 'm' | 'd' | 'h' | 's'))
}

/// 日期格式是否显示到「日」：自定义格式看清理后的代码是否含 `d`；内置格式 17（`mmm-yy`）只到月。
fn date_format_has_day(builtin_id: u32, custom_code: Option<&str>) -> bool {
    if let Some(code) = custom_code {
        return clean_date_format_code(code)
            .to_ascii_lowercase()
            .contains('d');
    }
    builtin_id != 17
}

fn parse_styles(xml: &str) -> Styles {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Styles::default();
    };
    let mut custom_fmts: HashMap<u32, String> = HashMap::new();
    for num_fmt in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "numFmt")
        .take(65_536)
    {
        if let (Some(id), Some(code)) = (
            num_fmt.attribute("numFmtId"),
            num_fmt.attribute("formatCode"),
        ) && let Ok(id) = id.trim().parse::<u32>()
        {
            custom_fmts.insert(id, code.to_string());
        }
    }
    let mut fills: Vec<Option<u32>> = Vec::new();
    if let Some(fills_node) = doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "fills")
    {
        for fill in fills_node
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "fill")
            .take(65_536)
        {
            let color = fill
                .descendants()
                .find(|node| {
                    node.is_element()
                        && node.tag_name().name() == "fgColor"
                        && node.attribute("rgb").is_some()
                })
                .and_then(|node| node.attribute("rgb"))
                .and_then(parse_rgb);
            fills.push(color);
        }
    }
    let mut xfs_fills = Vec::new();
    let mut xfs_dates = Vec::new();
    let mut xfs_date_has_day = Vec::new();
    if let Some(xfs_node) = doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "cellXfs")
    {
        for xf in xfs_node
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "xf")
            .take(65_536)
        {
            let fill_id = xf
                .attribute("fillId")
                .and_then(|value| value.parse::<usize>().ok());
            xfs_fills.push(fill_id.and_then(|id| fills.get(id).copied().flatten()));
            let num_fmt_id = xf
                .attribute("numFmtId")
                .and_then(|value| value.trim().parse::<u32>().ok())
                .unwrap_or(0);
            let custom_code = custom_fmts.get(&num_fmt_id).map(String::as_str);
            let is_date =
                is_builtin_date_num_fmt(num_fmt_id) || custom_code.is_some_and(is_date_format_code);
            xfs_dates.push(is_date);
            xfs_date_has_day.push(date_format_has_day(num_fmt_id, custom_code));
        }
    }
    Styles {
        fills: xfs_fills,
        is_date: xfs_dates,
        date_has_day: xfs_date_has_day,
    }
}

fn parse_date1904(xml: &str) -> bool {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return false;
    };
    doc.descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "workbookPr")
        .and_then(|node| node.attribute("date1904"))
        .is_some_and(|value| matches!(value.trim(), "1" | "true" | "TRUE" | "True"))
}

/// Excel 序列值转公历日期：1900 体系含 1900-02-29 历史兼容偏移，1904 体系从 1904-01-01 起算。
fn excel_serial_to_ymd(serial: f64, date1904: bool) -> Option<String> {
    if !serial.is_finite() || !(0.0..=2_950_000.0).contains(&serial) {
        return None;
    }
    let days = serial.floor() as i64;
    let base = if date1904 {
        crate::time_util::NaiveDate::from_ymd_opt(1904, 1, 1)?
    } else if days >= 60 {
        crate::time_util::NaiveDate::from_ymd_opt(1899, 12, 30)?
    } else {
        crate::time_util::NaiveDate::from_ymd_opt(1899, 12, 31)?
    };
    let date = crate::work_plan::week::add_days(base, days);
    Some(date.format("%Y-%m-%d"))
}

fn parse_rgb(value: &str) -> Option<u32> {
    let hex = value.trim().trim_start_matches('#');
    if !hex.is_ascii() {
        return None;
    }
    let rgb = if hex.len() == 8 {
        &hex[2..]
    } else if hex.len() == 6 {
        hex
    } else {
        return None;
    };
    u32::from_str_radix(rgb, 16).ok()
}

fn parse_relationships(xml: &str) -> BTreeMap<String, String> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return BTreeMap::new();
    };
    let mut map = BTreeMap::new();
    for node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "Relationship")
    {
        if let (Some(id), Some(target)) = (node.attribute("Id"), node.attribute("Target")) {
            map.insert(id.to_string(), target.to_string());
        }
    }
    map
}

/// 返回 (工作表名, 关系 r:id, 是否隐藏)。
fn parse_sheet_list(xml: &str) -> Vec<(String, String, bool)> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Vec::new();
    };
    doc.descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "sheet")
        .filter_map(|node| {
            let name = node.attribute("name")?.to_string();
            let rid = node
                .attributes()
                .find(|attr| attr.name() == "id")
                .map(|attr| attr.value().to_string())?;
            let hidden = node
                .attribute("state")
                .is_some_and(|state| matches!(state, "hidden" | "veryHidden"));
            Some((name, rid, hidden))
        })
        .collect()
}

struct DetailCounter {
    total: usize,
    lines: Vec<String>,
}

impl DetailCounter {
    fn new() -> Self {
        Self {
            total: 0,
            lines: Vec::new(),
        }
    }

    fn push(&mut self, line: String) {
        self.total += 1;
        if self.lines.len() < MAX_DETAIL_WARNINGS {
            self.lines.push(line);
        }
    }

    fn extend_into(self, out: &mut Vec<String>, category_label: &str) {
        out.extend(self.lines);
        if self.total > MAX_DETAIL_WARNINGS {
            out.push(format!(
                "另有 {} 处{}提示已省略（共 {} 处）。",
                self.total - MAX_DETAIL_WARNINGS,
                category_label,
                self.total
            ));
        }
    }
}

fn col_name_of(mut col_1based: usize) -> String {
    let mut buf = Vec::new();
    while col_1based > 0 {
        col_1based -= 1;
        buf.push((b'A' + (col_1based % 26) as u8) as char);
        col_1based /= 26;
    }
    buf.iter().rev().collect()
}

fn parse_worksheet(
    name: &str,
    xml: &str,
    shared: &[Arc<str>],
    styles: &Styles,
    date1904: bool,
) -> Result<(Sheet, Vec<String>)> {
    let doc = roxmltree::Document::parse(xml).map_err(|error| anyhow!("XML 格式错误：{error}"))?;
    let mut sheet = Sheet {
        name: name.to_string(),
        cells: BTreeMap::new(),
        merged: Vec::new(),
        max_row: 0,
        max_col: 0,
        hidden: false,
        merge_lookup: HashMap::new(),
        merge_origin: HashMap::new(),
    };
    let mut invalid_coords = 0usize;
    let mut cells_limited = false;
    let mut missing_r = DetailCounter::new();
    let mut formula_no_cache = DetailCounter::new();
    let mut error_values = DetailCounter::new();
    let mut bad_shared = DetailCounter::new();
    let mut fallback_row = 0usize;
    for row_node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "row")
    {
        let row_from_attr = row_node
            .attribute("r")
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|value| *value >= 1 && *value <= MAX_ROWS)
            .map(|value| value - 1);
        let mut cursor_row = row_from_attr.unwrap_or(fallback_row);
        fallback_row = cursor_row.saturating_add(1);
        let mut next_col = 0usize;
        for cell_node in row_node
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "c")
        {
            let (row, col) = match cell_node.attribute("r") {
                Some(coord) => {
                    let Some((row, col)) = parse_coord(coord) else {
                        invalid_coords += 1;
                        continue;
                    };
                    cursor_row = row;
                    next_col = col.saturating_add(1);
                    (row, col)
                }
                None => {
                    if next_col >= MAX_COLS {
                        next_col = next_col.saturating_add(1);
                        continue;
                    }
                    let pos = (cursor_row, next_col);
                    missing_r.push(format!(
                        "工作表「{name}」第 {} 行第 {} 列单元格缺少 r 坐标属性，已按行内顺序顺延读取。",
                        pos.0 + 1,
                        col_name_of(pos.1 + 1)
                    ));
                    next_col = next_col.saturating_add(1);
                    pos
                }
            };
            if col >= MAX_COLS {
                continue;
            }
            let coord_label = format!("{}{}", col_name_of(col + 1), row + 1);
            let kind = cell_node.attribute("t").unwrap_or("");
            let has_formula = cell_node
                .children()
                .any(|node| node.is_element() && node.tag_name().name() == "f");
            let v_text = cell_node
                .children()
                .find(|node| node.is_element() && node.tag_name().name() == "v")
                .and_then(|node| node.text())
                .unwrap_or("");
            let style_index = cell_node
                .attribute("s")
                .and_then(|value| value.trim().parse::<usize>().ok());
            let is_date_style = style_index
                .and_then(|index| styles.is_date.get(index).copied())
                .unwrap_or(false);
            let date_has_day = style_index
                .and_then(|index| styles.date_has_day.get(index).copied())
                .unwrap_or(true);
            let fill = style_index.and_then(|index| styles.fills.get(index).copied().flatten());

            let text: Arc<str> = if kind == "e" {
                let err_text = if v_text.trim().is_empty() {
                    "未知错误".to_string()
                } else {
                    v_text.trim().to_string()
                };
                error_values.push(format!(
                    "工作表「{name}」第 {} 行「{coord_label}」为公式/单元格错误值（{err_text}），已按空白处理。",
                    row + 1
                ));
                Arc::from("")
            } else if has_formula && v_text.trim().is_empty() && kind != "inlineStr" {
                formula_no_cache.push(format!(
                    "工作表「{name}」第 {} 行「{coord_label}」含公式但文件无缓存结果，已按空值处理。",
                    row + 1
                ));
                Arc::from("")
            } else if kind == "s" {
                let parsed_index = v_text.trim().parse::<usize>().ok();
                match parsed_index.and_then(|index| shared.get(index)) {
                    Some(value) => value.clone(),
                    None => {
                        bad_shared.push(format!(
                            "工作表「{name}」第 {} 行「{coord_label}」的共享字符串下标「{}」越界或无效，已按空白处理。",
                            row + 1,
                            v_text.trim()
                        ));
                        Arc::from("")
                    }
                }
            } else if kind == "inlineStr" {
                Arc::from(
                    cell_node
                        .descendants()
                        .filter(|node| node.is_element() && node.tag_name().name() == "t")
                        .filter_map(|node| node.text())
                        .collect::<String>(),
                )
            } else if is_date_style && !v_text.trim().is_empty() {
                match v_text
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .and_then(|serial| excel_serial_to_ymd(serial, date1904))
                {
                    Some(iso_date) if date_has_day => Arc::from(iso_date),
                    Some(iso_date) => {
                        // 格式只显示年月（如 yyyy-mm）：按年月精度给出 YYYY-MM，由导入端补月末。
                        let ym = iso_date.get(..7).unwrap_or(&iso_date).to_string();
                        Arc::from(ym)
                    }
                    None => Arc::from(v_text),
                }
            } else {
                Arc::from(v_text)
            };
            sheet.max_row = sheet.max_row.max(row + 1);
            sheet.max_col = sheet.max_col.max(col + 1);
            if !text.is_empty() || fill.is_some() {
                if !sheet.cells.contains_key(&(row, col)) && sheet.cells.len() >= MAX_SHEET_CELLS {
                    cells_limited = true;
                    continue;
                }
                sheet.cells.insert((row, col), Cell { text, fill });
            }
        }
    }
    let mut invalid_merges = 0usize;
    let mut merges_limited = false;
    let mut merges_too_large = 0usize;
    let mut merge_area = 0usize;
    for node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "mergeCell")
    {
        if let Some(reference) = node.attribute("ref") {
            let Some(rect) = parse_range(reference) else {
                invalid_merges += 1;
                continue;
            };
            if sheet.merged.len() >= MAX_SHEET_MERGES {
                merges_limited = true;
                continue;
            }
            let rows = rect.r2 - rect.r1 + 1;
            let cols = rect.c2 - rect.c1 + 1;
            let area = rows.saturating_mul(cols);
            if merge_area.saturating_add(area) > MAX_MERGE_AREA {
                merges_too_large += 1;
                continue;
            }
            merge_area += area;
            sheet.max_row = sheet.max_row.max(rect.r2 + 1);
            sheet.max_col = sheet.max_col.max(rect.c2 + 1);
            for row in rect.r1..=rect.r2 {
                for col in rect.c1..=rect.c2 {
                    sheet
                        .merge_lookup
                        .entry((row, col))
                        .or_insert((rect.r1, rect.c1));
                }
            }
            if rect.r2 > rect.r1 || rect.c2 > rect.c1 {
                sheet.merge_origin.insert((rect.r1, rect.c1), rect);
            }
            sheet.merged.push(rect);
        }
    }
    let mut warnings = Vec::new();
    if invalid_coords > 0 {
        warnings.push(format!(
            "工作表「{name}」有 {invalid_coords} 个单元格坐标无效，已跳过。"
        ));
    }
    if cells_limited {
        warnings.push(format!(
            "工作表「{name}」的单元格超过 {MAX_SHEET_CELLS} 个上限，超出部分已忽略。"
        ));
    }
    if invalid_merges > 0 {
        warnings.push(format!(
            "工作表「{name}」有 {invalid_merges} 个合并区域格式无效，已跳过。"
        ));
    }
    if merges_limited {
        warnings.push(format!(
            "工作表「{name}」的合并区域超过 {MAX_SHEET_MERGES} 个上限，超出部分已忽略。"
        ));
    }
    if merges_too_large > 0 {
        warnings.push(format!(
            "工作表「{name}」有 {merges_too_large} 个合并区域过大，已忽略其合并单元格取值。"
        ));
    }
    missing_r.extend_into(&mut warnings, "缺少坐标属性");
    formula_no_cache.extend_into(&mut warnings, "公式无缓存结果");
    error_values.extend_into(&mut warnings, "错误值");
    bad_shared.extend_into(&mut warnings, "共享字符串下标无效");
    Ok((sheet, warnings))
}

fn parse_coord(coord: &str) -> Option<(usize, usize)> {
    let coord = coord.trim();
    let bytes = coord.as_bytes();
    let mut index = 0usize;
    let mut col = 0usize;
    while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
        let digit = (bytes[index].to_ascii_uppercase() - b'A' + 1) as usize;
        col = col.checked_mul(26)?.checked_add(digit)?;
        if col > MAX_COLS {
            return None;
        }
        index += 1;
    }
    if index == 0 || index == bytes.len() {
        return None;
    }
    let digits = &coord[index..];
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let row: usize = digits.parse().ok()?;
    if row == 0 || row > MAX_ROWS {
        return None;
    }
    Some((row - 1, col - 1))
}

fn parse_range(reference: &str) -> Option<Rect> {
    let (start, end) = reference.split_once(':').unwrap_or((reference, reference));
    let (r1, c1) = parse_coord(start)?;
    let (r2, c2) = parse_coord(end)?;
    Some(Rect {
        r1: r1.min(r2),
        c1: c1.min(c2),
        r2: r1.max(r2),
        c2: c1.max(c2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coords_and_ranges() {
        assert_eq!(parse_coord("A1"), Some((0, 0)));
        assert_eq!(parse_coord("AA3"), Some((2, 26)));
        assert_eq!(
            parse_range("A1:C2"),
            Some(Rect {
                r1: 0,
                c1: 0,
                r2: 1,
                c2: 2
            })
        );
        assert_eq!(parse_rgb("FFFF3300"), Some(0xFF3300));
    }

    #[test]
    fn malformed_inputs_are_rejected_not_panicked() {
        assert_eq!(parse_coord("A0"), None);
        assert_eq!(parse_coord("A-1"), None);
        assert_eq!(parse_coord("A1B"), None);
        assert_eq!(parse_coord(""), None);
        assert_eq!(parse_coord("XFE1"), None);
        assert_eq!(parse_coord("A1048577"), None);
        assert_eq!(parse_coord("A99999999999999999999"), None);
        assert_eq!(parse_rgb("中文中文"), None);
        assert_eq!(parse_rgb("字字字字"), None);
    }

    #[test]
    fn worksheet_skips_bad_cells_and_oversized_merges() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
            <sheetData>
                <row r="1">
                    <c r="A1" t="inlineStr"><is><t>保留</t></is></c>
                    <c r="A0" t="inlineStr"><is><t>坏坐标</t></is></c>
                    <c r="XFE1" t="inlineStr"><is><t>越界</t></is></c>
                </row>
            </sheetData>
            <mergeCells>
                <mergeCell ref="A1:B2"/>
                <mergeCell ref="坏区"/>
                <mergeCell ref="A1:XFD1048576"/>
            </mergeCells>
        </worksheet>"#;
        let (sheet, warnings) =
            parse_worksheet("测试", xml, &[], &Styles::default(), false).unwrap();
        assert_eq!(sheet.text(0, 0), "保留");
        assert_eq!(sheet.text(1, 1), "保留", "合并区内取左上角");
        assert_eq!(sheet.merged.len(), 1, "过大的合并区被忽略");
        assert!(warnings.iter().any(|w| w.contains("坐标无效")));
        assert!(warnings.iter().any(|w| w.contains("格式无效")));
        assert!(warnings.iter().any(|w| w.contains("过大")));
    }

    #[test]
    fn date_formats_and_1904_serials_are_converted() {
        assert!(is_date_format_code("yyyy-mm-dd"));
        assert!(is_date_format_code("yyyy\"年\"m\"月\""));
        assert!(is_date_format_code("[h]:mm:ss"));
        assert!(!is_date_format_code("#,##0.00"));
        assert!(!is_date_format_code("[Red]0.00"));
        assert!(!is_date_format_code("0.00E+00"));
        // Excel 1900 体系：2026-01-05 距 1899-12-30 的天数即序列值（>=60 无闰年错位）。
        let base = crate::time_util::NaiveDate::from_ymd_opt(1899, 12, 30).unwrap();
        let target = crate::time_util::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let serial = (target - base).num_days() as f64;
        let serial_2026_01_05 = excel_serial_to_ymd(serial, false);
        assert_eq!(serial_2026_01_05.as_deref(), Some("2026-01-05"));
        // 1904 体系序列 0 是 1904-01-01。
        assert_eq!(
            excel_serial_to_ymd(0.0, true).as_deref(),
            Some("1904-01-01")
        );
        // 1900 体系序列 1 是 1900-01-01，61 是 1900-03-01。
        assert_eq!(
            excel_serial_to_ymd(1.0, false).as_deref(),
            Some("1900-01-01")
        );
        assert_eq!(
            excel_serial_to_ymd(61.0, false).as_deref(),
            Some("1900-03-01")
        );
    }

    #[test]
    fn worksheet_handles_missing_r_error_and_uncached_formula() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
            <sheetData>
                <row r="4">
                    <c t="inlineStr"><is><t>无坐标甲</t></is></c>
                    <c t="inlineStr"><is><t>无坐标乙</t></is></c>
                    <c r="D4" t="e"><v>#REF!</v></c>
                    <c r="E4"><f>SUM(A1:A2)</f><v></v></c>
                    <c r="F4" t="s"><v>999</v></c>
                    <c r="G4"><f>1+1</f><v>2</v></c>
                </row>
            </sheetData>
        </worksheet>"#;
        let shared: Vec<Arc<str>> = vec![Arc::from("共享")];
        let (sheet, warnings) =
            parse_worksheet("异常表", xml, &shared, &Styles::default(), false).unwrap();
        assert_eq!(sheet.raw_text(3, 0), "无坐标甲");
        assert_eq!(sheet.raw_text(3, 1), "无坐标乙", "无 r 单元格按游标顺延");
        assert_eq!(sheet.raw_text(3, 3), "", "错误值不当正文");
        assert_eq!(sheet.raw_text(3, 4), "", "无缓存公式按空值");
        assert_eq!(sheet.raw_text(3, 5), "", "越界共享字符串下标留空");
        assert_eq!(sheet.raw_text(3, 6), "2", "有缓存公式读缓存值");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("缺少 r 坐标") && w.contains("第 4 行"))
        );
        assert!(warnings.iter().any(|w| w.contains("#REF!")));
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("含公式但文件无缓存结果") && w.contains("第 4 行"))
        );
        assert!(warnings.iter().any(|w| w.contains("共享字符串下标")));
    }

    #[test]
    fn full_xlsx_with_styles_and_date1904_reads_dates_and_hidden_state() {
        use std::io::Write;
        let styles_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet_styles xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <numFmts count="2"><numFmt numFmtId="164" formatCode="yyyy-mm"/><numFmt numFmtId="165" formatCode="yyyy-mm-dd"/></numFmts>
  <fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FF92D050"/></patternFill></fill></fills>
  <cellXfs count="3"><xf numFmtId="0" fillId="0"/><xf numFmtId="164" fillId="1"/><xf numFmtId="165" fillId="1"/></cellXfs>
</worksheet_styles>"#;
        let styles_fixed = styles_xml
            .replace("<worksheet_styles ", "<styleSheet ")
            .replace("</worksheet_styles>", "</styleSheet>");
        let sheet_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1"><c r="A1" s="1"><v>0</v></c><c r="B1" s="2"><v>0</v></c></row></sheetData>
</worksheet>"#;
        for date1904 in [false, true] {
            let mut cursor = Cursor::new(Vec::new());
            {
                let mut zip = zip::ZipWriter::new(&mut cursor);
                let opts = zip::write::SimpleFileOptions::default();
                let workbook_xml = format!(
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <workbookPr{} />
  <sheets><sheet name="数据页" sheetId="1" r:id="rId1"/><sheet name="_gongwen_plan_meta" sheetId="2" state="hidden" r:id="rId1"/></sheets>
</workbook>"#,
                    if date1904 { r#" date1904="1""# } else { "" }
                );
                for (name, body) in [
                    ("xl/workbook.xml", workbook_xml.as_str()),
                    ("xl/styles.xml", styles_fixed.as_str()),
                    ("xl/worksheets/sheet1.xml", sheet_xml),
                ] {
                    zip.start_file(name, opts).unwrap();
                    zip.write_all(body.as_bytes()).unwrap();
                }
                zip.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
                zip.write_all(
                    br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
                )
                .unwrap();
                zip.finish().unwrap();
            }
            let bytes = cursor.into_inner();
            let (sheets, _warnings) = read_workbook_with_warnings(&bytes).unwrap();
            assert_eq!(sheets.len(), 2);
            assert!(sheets[1].hidden, "workbook.xml 的 hidden state 被读出");
            assert_eq!(sheets[1].fill(0, 0), Some(0x92D050), "底色样式仍然保留");
            let (expected_ym, expected_ymd) = if date1904 {
                ("1904-01", "1904-01-01")
            } else {
                ("1899-12", "1899-12-31")
            };
            assert_eq!(sheets[0].raw_text(0, 0), expected_ym, "yyyy-mm 格式只到月");
            assert_eq!(
                sheets[0].raw_text(0, 1),
                expected_ymd,
                "yyyy-mm-dd 格式保留日"
            );
        }
    }
}
