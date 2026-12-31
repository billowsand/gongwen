//! 最小 xlsx 读取器：只取工作计划导入需要的几样东西——单元格文本、合并区域、
//! 单元格底色。calamine 不公开单元格样式，状态色又必须从样表里读回来，所以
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
    #[allow(dead_code)]
    pub name: String,
    pub cells: BTreeMap<(usize, usize), Cell>,
    pub merged: Vec<Rect>,
    pub max_row: usize,
    pub max_col: usize,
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
    let rels = read_entry(&mut archive, "xl/_rels/workbook.xml.rels").unwrap_or_default();
    let rel_map = parse_relationships(&rels);
    let sheet_list = parse_sheet_list(&workbook);
    let mut sheets = Vec::new();
    for (name, rid) in sheet_list {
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
        match parse_worksheet(&name, &xml, &shared, &styles) {
            Ok((sheet, sheet_warnings)) => {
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

/// 返回 `cellXfs` 下标 → 底色。
fn parse_styles(xml: &str) -> Vec<Option<u32>> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Vec::new();
    };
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
    let mut xfs = Vec::new();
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
            xfs.push(fill_id.and_then(|id| fills.get(id).copied().flatten()));
        }
    }
    xfs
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

fn parse_sheet_list(xml: &str) -> Vec<(String, String)> {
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
            Some((name, rid))
        })
        .collect()
}

fn parse_worksheet(
    name: &str,
    xml: &str,
    shared: &[Arc<str>],
    styles: &[Option<u32>],
) -> Result<(Sheet, Vec<String>)> {
    let doc = roxmltree::Document::parse(xml).map_err(|error| anyhow!("XML 格式错误：{error}"))?;
    let mut sheet = Sheet {
        name: name.to_string(),
        cells: BTreeMap::new(),
        merged: Vec::new(),
        max_row: 0,
        max_col: 0,
        merge_lookup: HashMap::new(),
        merge_origin: HashMap::new(),
    };
    let mut invalid_coords = 0usize;
    let mut cells_limited = false;
    for row_node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "row")
    {
        for cell_node in row_node
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "c")
        {
            let Some(coord) = cell_node.attribute("r") else {
                continue;
            };
            let Some((row, col)) = parse_coord(coord) else {
                invalid_coords += 1;
                continue;
            };
            let kind = cell_node.attribute("t").unwrap_or("");
            let text: Arc<str> = if kind == "s" {
                let value = cell_node
                    .children()
                    .find(|node| node.is_element() && node.tag_name().name() == "v")
                    .and_then(|node| node.text())
                    .and_then(|value| value.trim().parse::<usize>().ok());
                value
                    .and_then(|index| shared.get(index).cloned())
                    .unwrap_or_default()
            } else if kind == "inlineStr" {
                Arc::from(
                    cell_node
                        .descendants()
                        .filter(|node| node.is_element() && node.tag_name().name() == "t")
                        .filter_map(|node| node.text())
                        .collect::<String>(),
                )
            } else {
                Arc::from(
                    cell_node
                        .children()
                        .find(|node| node.is_element() && node.tag_name().name() == "v")
                        .and_then(|node| node.text())
                        .unwrap_or(""),
                )
            };
            let fill = cell_node
                .attribute("s")
                .and_then(|value| value.trim().parse::<usize>().ok())
                .and_then(|index| styles.get(index).copied().flatten());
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
        let (sheet, warnings) = parse_worksheet("测试", xml, &[], &[]).unwrap();
        assert_eq!(sheet.text(0, 0), "保留");
        assert_eq!(sheet.text(1, 1), "保留", "合并区内取左上角");
        assert_eq!(sheet.merged.len(), 1, "过大的合并区被忽略");
        assert!(warnings.iter().any(|w| w.contains("坐标无效")));
        assert!(warnings.iter().any(|w| w.contains("格式无效")));
        assert!(warnings.iter().any(|w| w.contains("过大")));
    }
}
