//! 最小 xlsx 读取器：只取工作计划导入需要的几样东西——单元格文本、合并区域、
//! 单元格底色。calamine 不公开单元格样式，状态色又必须从样表里读回来，所以
//! 直接读 OOXML（zip + roxmltree），不引入新依赖。

use anyhow::{Context, Result, anyhow, bail};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};

/// 整份工作簿解压后的字节上限（与标准词库一致）。
const MAX_TOTAL_BYTES: u64 = crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES;
const MAX_ENTRIES: usize = 512;

/// 合并区域，行列从 0 开始，含两端。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub r1: usize,
    pub c1: usize,
    pub r2: usize,
    pub c2: usize,
}

impl Rect {
    pub fn contains(&self, row: usize, col: usize) -> bool {
        (self.r1..=self.r2).contains(&row) && (self.c1..=self.c2).contains(&col)
    }
}

/// 一个单元格：文本 + 底色（RGB，24 位；无填充为 None）。
#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: String,
    pub fill: Option<u32>,
}

pub struct Sheet {
    #[allow(dead_code)]
    pub name: String,
    pub cells: BTreeMap<(usize, usize), Cell>,
    pub merged: Vec<Rect>,
    pub max_row: usize,
    pub max_col: usize,
}

impl Sheet {
    /// 取单元格文本；合并区域内的非起点格取合并区左上角的值。
    pub fn text(&self, row: usize, col: usize) -> String {
        if let Some(cell) = self.cells.get(&(row, col))
            && !cell.text.is_empty()
        {
            return cell.text.clone();
        }
        for rect in &self.merged {
            if rect.contains(row, col)
                && let Some(cell) = self.cells.get(&(rect.r1, rect.c1))
            {
                return cell.text.clone();
            }
        }
        String::new()
    }

    pub fn raw_text(&self, row: usize, col: usize) -> &str {
        self.cells
            .get(&(row, col))
            .map(|cell| cell.text.as_str())
            .unwrap_or("")
    }

    pub fn fill(&self, row: usize, col: usize) -> Option<u32> {
        self.cells.get(&(row, col)).and_then(|cell| cell.fill)
    }

    /// 这个格是不是某个合并区域的起点（且区域不止一格）。
    pub fn is_merge_origin(&self, row: usize, col: usize) -> Option<Rect> {
        self.merged.iter().copied().find(|rect| {
            rect.r1 == row && rect.c1 == col && (rect.r2 > rect.r1 || rect.c2 > rect.c1)
        })
    }
}

/// 解析整份 xlsx 字节。
pub fn read_workbook(bytes: &[u8]) -> Result<Vec<Sheet>> {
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
    let shared = read_entry(&mut archive, "xl/sharedStrings.xml")
        .map(|xml| parse_shared_strings(&xml))
        .unwrap_or_default();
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
            continue;
        };
        let path = normalize_target(target);
        let Some(xml) = read_entry(&mut archive, &path) else {
            continue;
        };
        let sheet = parse_worksheet(&name, &xml, &shared, &styles)?;
        sheets.push(sheet);
    }
    if sheets.is_empty() {
        bail!("工作簿里没有可读的工作表");
    }
    Ok(sheets)
}

fn read_entry(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let mut file = archive.by_name(name).ok()?;
    if file.size() > MAX_TOTAL_BYTES {
        return None;
    }
    let mut xml = String::new();
    file.read_to_string(&mut xml).ok()?;
    Some(xml)
}

fn normalize_target(target: &str) -> String {
    let target = target.trim_start_matches('/');
    if target.starts_with("xl/") {
        target.to_string()
    } else {
        format!("xl/{}", target.trim_start_matches("./"))
    }
}

fn parse_shared_strings(xml: &str) -> Vec<String> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Vec::new();
    };
    doc.descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "si")
        .map(|si| {
            si.descendants()
                .filter(|node| node.is_element() && node.tag_name().name() == "t")
                .filter_map(|t| t.text())
                .collect::<String>()
        })
        .collect()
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
    shared: &[String],
    styles: &[Option<u32>],
) -> Result<Sheet> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|error| anyhow!("工作表 {name} 解析失败：{error}"))?;
    let mut sheet = Sheet {
        name: name.to_string(),
        cells: BTreeMap::new(),
        merged: Vec::new(),
        max_row: 0,
        max_col: 0,
    };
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
                continue;
            };
            let kind = cell_node.attribute("t").unwrap_or("");
            let text = if kind == "s" {
                let value = cell_node
                    .children()
                    .find(|node| node.is_element() && node.tag_name().name() == "v")
                    .and_then(|node| node.text())
                    .and_then(|value| value.trim().parse::<usize>().ok());
                value
                    .and_then(|index| shared.get(index).cloned())
                    .unwrap_or_default()
            } else if kind == "inlineStr" {
                cell_node
                    .descendants()
                    .filter(|node| node.is_element() && node.tag_name().name() == "t")
                    .filter_map(|node| node.text())
                    .collect::<String>()
            } else {
                cell_node
                    .children()
                    .find(|node| node.is_element() && node.tag_name().name() == "v")
                    .and_then(|node| node.text())
                    .unwrap_or("")
                    .to_string()
            };
            let fill = cell_node
                .attribute("s")
                .and_then(|value| value.trim().parse::<usize>().ok())
                .and_then(|index| styles.get(index).copied().flatten());
            sheet.max_row = sheet.max_row.max(row + 1);
            sheet.max_col = sheet.max_col.max(col + 1);
            if !text.is_empty() || fill.is_some() {
                sheet.cells.insert((row, col), Cell { text, fill });
            }
        }
    }
    for node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "mergeCell")
    {
        if let Some(reference) = node.attribute("ref")
            && let Some(rect) = parse_range(reference)
        {
            sheet.max_row = sheet.max_row.max(rect.r2 + 1);
            sheet.max_col = sheet.max_col.max(rect.c2 + 1);
            sheet.merged.push(rect);
        }
    }
    Ok(sheet)
}

fn parse_coord(coord: &str) -> Option<(usize, usize)> {
    let letters: String = coord
        .chars()
        .take_while(|ch| ch.is_ascii_alphabetic())
        .collect();
    let digits: String = coord
        .chars()
        .skip_while(|ch| ch.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() || digits.is_empty() {
        return None;
    }
    let mut col = 0usize;
    for ch in letters.chars() {
        col = col * 26 + (ch.to_ascii_uppercase() as u8 - b'A' + 1) as usize;
    }
    let row: usize = digits.parse().ok()?;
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
}
