//! 工作计划 Excel 的读写入口。
//!
//! 导出按两份样表（`examples/工作计划_路线图_测试样例.xlsx`、`examples/工作计划_周报表_测试样例.xlsx`）的版式；
//! 导入按同一版式还原成填报模型，认不出就报错而不是猜着读。

pub mod meta;
pub mod read;
pub mod roadmap;
pub mod weekly;

#[cfg(test)]
pub(crate) use roadmap::export_roadmap_xlsx;
pub use roadmap::{RoadmapFilter, export_roadmap_xlsx_with_granularity};
pub use weekly::{WeeklyExportOptions, WeeklyFilter, export_single_week_xlsx, export_weekly_xlsx};

use anyhow::{Result, bail};
use std::collections::{HashMap, HashSet};

/// 一次导入解析出来的文档，确认后才落库。
#[derive(Clone, Debug)]
pub enum ImportedDoc {
    Roadmap(Box<crate::work_plan::model::RoadmapDoc>),
    Weekly(Box<crate::work_plan::model::WeeklyDoc>),
}

/// 导入预览：解析结果、逐行提示与信息性说明（如月末补全汇总）。
#[derive(Clone, Debug)]
pub struct ImportPreview {
    pub doc: ImportedDoc,
    pub warnings: Vec<String>,
    /// 非问题的说明（月末/季末/年末自动补全汇总等），与 warnings 分开呈现。
    pub notes: Vec<String>,
}

impl ImportPreview {
    /// 一句话摘要，显示在导入确认条上。
    pub fn summary(&self) -> String {
        match &self.doc {
            ImportedDoc::Roadmap(doc) => {
                let (tasks, nodes) = doc.counts();
                format!(
                    "路线图「{}」：{} 个类别、{} 项重点任务、{} 个节点",
                    doc.title,
                    doc.categories.len(),
                    tasks,
                    nodes
                )
            }
            ImportedDoc::Weekly(doc) => {
                let weeks = doc.used_weeks();
                let period = crate::work_plan::week::period_label(&weeks);
                format!(
                    "周工作台账「{}」：{} 个组别、{} 项任务、{} 周填报{}",
                    doc.title,
                    doc.groups.len(),
                    doc.tasks.len(),
                    weeks.len(),
                    if period.is_empty() {
                        String::new()
                    } else {
                        format!("（{period}）")
                    }
                )
            }
        }
    }
}

/// 导入预览最多展示的提示条数（不含末尾省略汇总行），避免异常大表刷出成千上万条。
const MAX_PREVIEW_WARNINGS: usize = 200;

/// 是否为「某行某字段」级提示；工作簿/工作表结构级提示在截断时优先保留。
fn is_row_level_warning(text: &str) -> bool {
    text.contains("第 ") && text.contains(" 行")
}

/// 截断过长的提示列表：保留结构级提示配额与前 200 条，末尾精确写明总数与省略条数。
fn cap_warnings(warnings: &mut Vec<String>) {
    if warnings.len() <= MAX_PREVIEW_WARNINGS {
        return;
    }
    let total = warnings.len();
    let (structural, row_level): (Vec<String>, Vec<String>) = std::mem::take(warnings)
        .into_iter()
        .partition(|w| !is_row_level_warning(w));
    let mut kept = structural;
    kept.truncate(MAX_PREVIEW_WARNINGS);
    let mut budget = MAX_PREVIEW_WARNINGS.saturating_sub(kept.len());
    for line in row_level {
        if budget == 0 {
            break;
        }
        kept.push(line);
        budget -= 1;
    }
    let shown = kept.len();
    let omitted = total.saturating_sub(shown);
    kept.push(format!(
        "导入提示共 {total} 条，已显示前 {shown} 条，另有 {omitted} 条提示已省略。"
    ));
    *warnings = kept;
}

fn ensure_sheet_prefix(warning: String, sheet_name: &str) -> String {
    if warning.starts_with("工作表「") {
        warning
    } else {
        format!("工作表「{sheet_name}」：{warning}")
    }
}

fn sheet_names_join(sheets: &[&read::Sheet]) -> String {
    sheets
        .iter()
        .map(|s| format!("「{}」", s.name))
        .collect::<Vec<_>>()
        .join("、")
}

fn sheet_has_body_text(sheet: &read::Sheet) -> bool {
    sheet
        .cells
        .values()
        .any(|cell| !cell.text.trim().is_empty())
}

/// 自动识别路线图或周工作报表并解析。
/// - 同类型多个工作表全部解析合并为一个文档；
/// - 同时存在路线图和周报表时报错列出两类表名，请用户拆分；
/// - 未识别的非空工作表与空白工作表都明确写进提示，不静默忽略。
pub fn parse_import(bytes: &[u8]) -> Result<ImportPreview> {
    let (sheets, warnings) = read::read_workbook_with_warnings(bytes)?;
    parse_import_sheets(sheets, warnings)
}

fn parse_import_sheets(
    sheets: Vec<read::Sheet>,
    mut warnings: Vec<String>,
) -> Result<ImportPreview> {
    let weekly_sheets: Vec<&read::Sheet> = sheets
        .iter()
        .filter(|sheet| weekly::is_weekly_sheet(sheet))
        .collect();
    let roadmap_sheets: Vec<&read::Sheet> = sheets
        .iter()
        .filter(|sheet| {
            roadmap::is_roadmap_sheet(sheet)
                && !weekly_sheets.iter().any(|w| std::ptr::eq(*w, *sheet))
        })
        .collect();

    if !roadmap_sheets.is_empty() && !weekly_sheets.is_empty() {
        bail!(
            "工作簿同时包含路线图工作表（{}）和周工作报表工作表（{}），请拆成单类型工作簿后分别导入",
            sheet_names_join(&roadmap_sheets),
            sheet_names_join(&weekly_sheets)
        );
    }
    if roadmap_sheets.is_empty() && weekly_sheets.is_empty() {
        bail!(
            "无法识别这份工作簿：既不像路线图（缺「重点任务」表头），也不像周工作报表（缺「任务名称 / 状态管理」或单周「任务要求 / 本周情况 / 下周计划」表头）"
        );
    }

    let meta = meta::load_from_sheets(&sheets);
    let matched_names: HashSet<&str> = if !roadmap_sheets.is_empty() {
        roadmap_sheets.iter().map(|s| s.name.as_str()).collect()
    } else {
        weekly_sheets.iter().map(|s| s.name.as_str()).collect()
    };
    let mut notes: Vec<String> = Vec::new();

    let doc = if !roadmap_sheets.is_empty() {
        let mut merged: Option<crate::work_plan::model::RoadmapDoc> = None;
        let mut prior_category_names: HashSet<String> = HashSet::new();
        let mut cross_merged_names: Vec<String> = Vec::new();
        for sheet in &roadmap_sheets {
            let parsed = roadmap::import_roadmap_sheet(sheet, meta.as_ref())?;
            for n in parsed.supplement_notes {
                notes.push(ensure_sheet_prefix(n, &sheet.name));
            }
            for w in parsed.warnings {
                warnings.push(ensure_sheet_prefix(w, &sheet.name));
            }
            let doc_in = parsed.doc;
            match merged.as_mut() {
                None => {
                    for category in &doc_in.categories {
                        prior_category_names.insert(category.name.clone());
                    }
                    merged = Some(doc_in);
                }
                Some(acc) => {
                    if acc.title.trim().is_empty() && !doc_in.title.trim().is_empty() {
                        acc.title = doc_in.title.clone();
                    }
                    if acc.note.trim().is_empty() && !doc_in.note.trim().is_empty() {
                        acc.note = doc_in.note.clone();
                    }
                    for category in doc_in.categories {
                        if prior_category_names.contains(&category.name)
                            && !cross_merged_names.contains(&category.name)
                        {
                            cross_merged_names.push(category.name.clone());
                        }
                        if let Some(existing) =
                            acc.categories.iter_mut().find(|c| c.name == category.name)
                        {
                            existing.tasks.extend(category.tasks);
                        } else {
                            acc.categories.push(category);
                        }
                    }
                    for name in acc.categories.iter().map(|c| c.name.clone()) {
                        prior_category_names.insert(name);
                    }
                }
            }
        }
        if !cross_merged_names.is_empty() {
            warnings.push(format!(
                "多工作表合并：同名类别已合并并追加各自任务（{}）；如属不同计划请拆分后分别导入",
                cross_merged_names.join("、")
            ));
        }
        ImportedDoc::Roadmap(Box::new(merged.expect("至少一个路线图工作表")))
    } else {
        let mut merged: Option<crate::work_plan::model::WeeklyDoc> = None;
        let mut prior_group_names: HashSet<String> = HashSet::new();
        let mut cross_merged_groups: Vec<String> = Vec::new();
        for sheet in &weekly_sheets {
            let parsed = weekly::import_weekly_sheet(sheet, meta.as_ref())?;
            for w in parsed.warnings {
                warnings.push(ensure_sheet_prefix(w, &sheet.name));
            }
            let mut doc_in = parsed.doc;
            match merged.as_mut() {
                None => {
                    prior_group_names = doc_in.groups.iter().map(|g| g.name.clone()).collect();
                    merged = Some(doc_in);
                }
                Some(acc) => {
                    if (acc.title.trim().is_empty() || acc.title == "周工作台账")
                        && !doc_in.title.trim().is_empty()
                    {
                        acc.title = doc_in.title.clone();
                    }
                    if acc.note.trim().is_empty() && !doc_in.note.trim().is_empty() {
                        acc.note = doc_in.note.clone();
                    }
                    // 先确保所有已识别组别（含空组别）在合并文档中存在，同名组别的 id 映射到已有 id。
                    let mut group_id_map: HashMap<String, String> = HashMap::new();
                    for group in &doc_in.groups {
                        if prior_group_names.contains(&group.name)
                            && !cross_merged_groups.contains(&group.name)
                        {
                            cross_merged_groups.push(group.name.clone());
                        }
                        let target_id = match acc.groups.iter().find(|g| g.name == group.name) {
                            Some(existing) => existing.id.clone(),
                            None => {
                                let id = uuid::Uuid::new_v4().to_string();
                                acc.groups.push(crate::work_plan::model::WeekGroup {
                                    id: id.clone(),
                                    name: group.name.clone(),
                                });
                                id
                            }
                        };
                        group_id_map.insert(group.id.clone(), target_id);
                    }
                    let acc_names: Vec<String> =
                        acc.groups.iter().map(|g| g.name.clone()).collect();
                    for name in acc_names {
                        prior_group_names.insert(name);
                    }
                    let mut by_old_task: HashMap<String, Vec<crate::work_plan::model::WeekEntry>> =
                        HashMap::new();
                    for entry in std::mem::take(&mut doc_in.entries) {
                        by_old_task
                            .entry(entry.task_id.clone())
                            .or_default()
                            .push(entry);
                    }
                    for mut task in doc_in.tasks {
                        // 未分组（空 group_id）或引用了已不存在组别的任务归入未分组保留，绝不静默丢弃。
                        let new_group_id = group_id_map
                            .get(&task.group_id)
                            .cloned()
                            .unwrap_or_default();
                        // 跨 sheet 追加任务一律重新生成全新 UUID，并同步重映射它的全部 entries.task_id。
                        let new_task_id = uuid::Uuid::new_v4().to_string();
                        if let Some(entries) = by_old_task.remove(&task.id) {
                            for entry in entries {
                                acc.entries.push(crate::work_plan::model::WeekEntry {
                                    task_id: new_task_id.clone(),
                                    week_start: entry.week_start.clone(),
                                    plan: entry.plan.clone(),
                                    exec: entry.exec.clone(),
                                    status: entry.status,
                                });
                            }
                        }
                        task.id = new_task_id;
                        task.group_id = new_group_id;
                        acc.tasks.push(task);
                    }
                }
            }
        }
        if !cross_merged_groups.is_empty() {
            warnings.push(format!(
                "多工作表合并：同名组别已合并（{}），后续工作表任务已生成全新 id 并同步关联填报；如属不同台账请拆分导入",
                cross_merged_groups.join("、")
            ));
        }
        ImportedDoc::Weekly(Box::new(merged.expect("至少一个周报工作表")))
    };

    // 未匹配的非 meta 工作表：有正文或隐藏表明确说明未导入，空白表给汇总提示。
    let kind_label = match &doc {
        ImportedDoc::Roadmap(_) => "路线图",
        ImportedDoc::Weekly(_) => "周工作报表",
    };
    let mut empty_sheet_names: Vec<String> = Vec::new();
    for sheet in &sheets {
        if sheet.name == meta::META_SHEET_NAME || matched_names.contains(sheet.name.as_str()) {
            continue;
        }
        let has_text = sheet_has_body_text(sheet);
        if sheet.hidden {
            if has_text {
                warnings.push(format!(
                    "未导入工作表「{}」：隐藏工作表未参与导入",
                    sheet.name
                ));
            } else {
                empty_sheet_names.push(sheet.name.clone());
            }
        } else if has_text {
            warnings.push(format!(
                "未导入工作表「{}」：不是可识别的{kind_label}格式",
                sheet.name
            ));
        } else {
            empty_sheet_names.push(sheet.name.clone());
        }
    }
    if !empty_sheet_names.is_empty() {
        warnings.push(format!(
            "以下 {} 个空白工作表没有内容，已跳过：{}",
            empty_sheet_names.len(),
            empty_sheet_names.join("、")
        ));
    }

    cap_warnings(&mut warnings);
    Ok(ImportPreview {
        doc,
        warnings,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::model::{WeekEntry, WeekGroup, WeekStatus, WeekTask, WeeklyDoc};

    fn first_visible_sheet(bytes: &[u8], new_name: &str) -> read::Sheet {
        let sheets = read::read_workbook(bytes).unwrap();
        let mut sheet = sheets
            .into_iter()
            .find(|s| !s.hidden && !meta::is_meta_or_hidden_sheet(s))
            .expect("存在可见数据工作表");
        sheet.name = new_name.to_string();
        sheet
    }

    #[test]
    fn multi_sheet_weekly_merge_remaps_entries_and_keeps_ungrouped() {
        let mut doc_a = WeeklyDoc::blank("甲表");
        doc_a.groups = vec![WeekGroup {
            id: "ga".into(),
            name: "教学".into(),
        }];
        doc_a.tasks = vec![WeekTask {
            id: "orig-task-a".into(),
            group_id: "ga".into(),
            code: "1-1".into(),
            name: "甲组A任务".into(),
            source: "来源A".into(),
            owners: vec!["张三".into()],
            archived: false,
        }];
        doc_a.entries = vec![WeekEntry {
            task_id: "orig-task-a".into(),
            week_start: "2026-11-02".into(),
            plan: "PLAN_ALPHA_ONLY".into(),
            exec: String::new(),
            status: WeekStatus::Normal,
        }];

        let mut doc_b = WeeklyDoc::blank("乙表");
        // 乙表故意也用同名组别「教学」和相同编号 1-1，验证合并时新建任务 UUID 与 entries.task_id 重映射。
        doc_b.groups = vec![WeekGroup {
            id: "gb".into(),
            name: "教学".into(),
        }];
        doc_b.tasks = vec![
            WeekTask {
                id: "orig-task-b".into(),
                group_id: "gb".into(),
                code: "1-1".into(),
                name: "甲组B任务".into(),
                source: "来源B".into(),
                owners: vec!["李四".into()],
                archived: false,
            },
            WeekTask {
                id: "orig-task-ungrouped".into(),
                group_id: String::new(), // 未分组任务不得在多 sheet 合并时被丢弃
                code: "9-1".into(),
                name: "未分组追加任务".into(),
                source: "来源U".into(),
                owners: vec!["王五".into()],
                archived: false,
            },
        ];
        doc_b.entries = vec![
            WeekEntry {
                task_id: "orig-task-b".into(),
                week_start: "2026-11-02".into(),
                plan: "PLAN_BETA_ONLY".into(),
                exec: String::new(),
                status: WeekStatus::Watch,
            },
            WeekEntry {
                task_id: "orig-task-ungrouped".into(),
                week_start: "2026-11-02".into(),
                plan: "PLAN_UNGROUPED_ONLY".into(),
                exec: String::new(),
                status: WeekStatus::Normal,
            },
        ];

        let opts = WeeklyExportOptions {
            weeks: vec!["2026-11-02".into()],
            ..Default::default()
        };
        let bytes_a = weekly::export_weekly_xlsx(&doc_a, &opts).unwrap();
        let bytes_b = weekly::export_weekly_xlsx(&doc_b, &opts).unwrap();
        let sheet_a = first_visible_sheet(&bytes_a, "表甲");
        let sheet_b = first_visible_sheet(&bytes_b, "表乙");
        let preview = parse_import_sheets(vec![sheet_a, sheet_b], Vec::new()).unwrap();
        let ImportedDoc::Weekly(doc) = preview.doc else {
            panic!("应为周报文档");
        };
        let doc = *doc;

        assert_eq!(
            doc.groups.iter().filter(|g| g.name == "教学").count(),
            1,
            "同名组别在合并后只应有一组"
        );
        assert_eq!(
            doc.tasks.len(),
            3,
            "合并应包含 2 个组内任务和 1 个未分组任务"
        );
        let task_ids: HashSet<&str> = doc.tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(task_ids.len(), 3, "合并后所有任务 UUID 互不冲突");

        let markers = ["PLAN_ALPHA_ONLY", "PLAN_BETA_ONLY", "PLAN_UNGROUPED_ONLY"];
        let expected = [
            ("甲组A任务", "PLAN_ALPHA_ONLY", false),
            ("甲组B任务", "PLAN_BETA_ONLY", false),
            ("未分组追加任务", "PLAN_UNGROUPED_ONLY", true),
        ];
        let all_task_ids: HashSet<&str> = doc.tasks.iter().map(|t| t.id.as_str()).collect();
        for entry in &doc.entries {
            assert!(
                all_task_ids.contains(entry.task_id.as_str()),
                "每条 entry.task_id 都必须指向合并后真实存在的任务"
            );
        }
        for (name, marker, expect_ungrouped) in expected {
            let task = doc.tasks.iter().find(|t| t.name == name).expect(name);
            let group_name = doc.group_name(&task.group_id);
            if expect_ungrouped {
                assert_eq!(group_name, "未分组", "{name} 应归入未分组且行不丢失");
            } else {
                assert_eq!(group_name, "教学", "{name} 应映射到合并后的教学组");
            }
            let entries: Vec<_> = doc
                .entries
                .iter()
                .filter(|e| e.task_id == task.id)
                .collect();
            assert!(!entries.is_empty(), "{name} 的填报不应丢失");
            for e in entries {
                assert!(
                    e.plan.contains(marker),
                    "{name} 不应串入其他任务的填报：{}",
                    e.plan
                );
                for other in markers {
                    if other != marker {
                        assert!(
                            !e.plan.contains(other),
                            "{name} 的填报串到了 {other}：{}",
                            e.plan
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn mixed_roadmap_and_weekly_sheets_error_names_both_tables() {
        let road_bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/路线图测试样例.xlsx"
        ))
        .unwrap();
        let week_bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/周报表测试样例.xlsx"
        ))
        .unwrap();
        let r_sheet = first_visible_sheet(&road_bytes, "重点路线甲");
        let w_sheet = first_visible_sheet(&week_bytes, "周工作推进乙");
        let err = parse_import_sheets(vec![r_sheet, w_sheet], Vec::new())
            .expect_err("混合类型工作簿必须报错");
        let msg = format!("{err:#}");
        assert!(msg.contains("重点路线甲"), "报错应列出路线图表名：{msg}");
        assert!(msg.contains("周工作推进乙"), "报错应列出周报表名：{msg}");
        assert!(
            msg.contains("路线图") && msg.contains("周工作报表"),
            "报错应同时点明两类工作表：{msg}"
        );
    }

    #[test]
    fn warnings_over_limit_keep_structural_quota_and_exact_omission_count() {
        // 纯 250 条行级提示：前 200 条保留 + 1 条精确省略汇总，共 201 条。
        let mut pure: Vec<String> = (1..=250)
            .map(|i| format!("第 {i} 行：模拟行级提示"))
            .collect();
        cap_warnings(&mut pure);
        assert_eq!(pure.len(), 201);
        assert_eq!(pure[0], "第 1 行：模拟行级提示");
        assert_eq!(pure[199], "第 200 行：模拟行级提示");
        assert_eq!(
            pure[200],
            "导入提示共 250 条，已显示前 200 条，另有 50 条提示已省略。"
        );

        // 7 条结构级 + 248 条行级 = 255：结构级全保留优先，再补 193 条行级，共省略 55 条。
        let mut mixed: Vec<String> = (1..=7)
            .map(|i| format!("工作簿结构级提示 {i}"))
            .chain((1..=248).map(|i| format!("第 {i} 行：模拟行级提示")))
            .collect();
        cap_warnings(&mut mixed);
        assert_eq!(mixed.len(), 201);
        for (i, item) in mixed.iter().take(7).enumerate() {
            assert_eq!(item, &format!("工作簿结构级提示 {}", i + 1));
        }
        assert_eq!(mixed[7], "第 1 行：模拟行级提示");
        assert_eq!(mixed[199], "第 193 行：模拟行级提示");
        assert_eq!(
            mixed[200],
            "导入提示共 255 条，已显示前 200 条，另有 55 条提示已省略。"
        );

        // 不超上限不截断。
        let mut small = vec!["第 1 行：只有一条".to_string()];
        cap_warnings(&mut small);
        assert_eq!(small.len(), 1);
    }

    #[test]
    fn detects_the_two_sample_kinds() {
        let road = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/路线图测试样例.xlsx"
        ))
        .unwrap();
        let preview = parse_import(&road).unwrap();
        assert!(matches!(preview.doc, ImportedDoc::Roadmap(_)));
        assert!(preview.summary().contains("路线图"));
        let week = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/周报表测试样例.xlsx"
        ))
        .unwrap();
        let preview = parse_import(&week).unwrap();
        assert!(matches!(preview.doc, ImportedDoc::Weekly(_)));
        assert!(preview.summary().contains("周工作台账"));
        assert!(parse_import(b"not an xlsx").is_err());
    }

    fn read_zip_text(bytes: &[u8], path: &str) -> String {
        use std::io::Read;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut file = archive.by_name(path).unwrap();
        let mut out = String::new();
        file.read_to_string(&mut out).unwrap();
        out
    }

    fn title_font_of_cell(bytes: &[u8], cell_ref: &str) -> (String, f64) {
        let sheet_xml = read_zip_text(bytes, "xl/worksheets/sheet1.xml");
        let styles_xml = read_zip_text(bytes, "xl/styles.xml");
        let sheet_doc = roxmltree::Document::parse(&sheet_xml).unwrap();
        let style_idx: usize = sheet_doc
            .descendants()
            .find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(cell_ref))
            .and_then(|n| n.attribute("s"))
            .unwrap_or("0")
            .parse()
            .unwrap();
        let styles_doc = roxmltree::Document::parse(&styles_xml).unwrap();
        let fonts: Vec<(String, f64)> = styles_doc
            .descendants()
            .find(|n| n.tag_name().name() == "fonts")
            .unwrap()
            .children()
            .filter(|n| n.tag_name().name() == "font")
            .map(|font| {
                let mut name = String::new();
                let mut size = 0.0;
                for child in font.children().filter(|n| n.is_element()) {
                    match child.tag_name().name() {
                        "name" => name = child.attribute("val").unwrap_or("").to_string(),
                        "sz" => {
                            size = child.attribute("val").unwrap_or("0").parse().unwrap_or(0.0);
                        }
                        _ => {}
                    }
                }
                (name, size)
            })
            .collect();
        let cell_xfs = styles_doc
            .descendants()
            .find(|n| n.tag_name().name() == "cellXfs")
            .unwrap();
        let xf = cell_xfs
            .children()
            .filter(|n| n.tag_name().name() == "xf")
            .nth(style_idx)
            .unwrap();
        let font_id: usize = xf.attribute("fontId").unwrap_or("0").parse().unwrap();
        fonts[font_id].clone()
    }

    #[test]
    fn all_three_exports_use_same_official_title_font() {
        let expected = ("方正小标宋简体".to_string(), 22.0);
        let road = synthetic_roadmap();
        let road_bytes = export_roadmap_xlsx_with_granularity(
            &road,
            &RoadmapFilter::default(),
            crate::work_plan::DateGranularity::Month,
        )
        .unwrap();
        assert_eq!(title_font_of_cell(&road_bytes, "A1"), expected);

        let weekly = synthetic_weekly();
        let matrix_bytes = export_weekly_xlsx(
            &weekly,
            &WeeklyExportOptions {
                weeks: vec!["2026-11-02".into(), "2026-11-09".into()],
                filter: WeeklyFilter::default(),
                current_week: "2026-11-02".into(),
            },
        )
        .unwrap();
        assert_eq!(title_font_of_cell(&matrix_bytes, "F1"), expected);

        let single_bytes =
            export_single_week_xlsx(&weekly, "2026-11-02", &WeeklyFilter::default()).unwrap();
        assert_eq!(title_font_of_cell(&single_bytes, "A1"), expected);
    }

    /// 生成两份样表格式的导出文件到 tmp/，供人工用 Excel 打开核对版式。
    #[test]
    #[ignore = "写出路线图与周工作报表样张到 tmp/，供人工目视核对"]
    fn write_reference_exports() {
        let road = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/路线图测试样例.xlsx"
        ))
        .unwrap();
        let doc = match parse_import(&road).unwrap().doc {
            ImportedDoc::Roadmap(doc) => doc,
            _ => panic!(),
        };
        let bytes = export_roadmap_xlsx(&doc, &RoadmapFilter::default()).unwrap();
        std::fs::create_dir_all("tmp").unwrap();
        std::fs::write("tmp/work-plan-roadmap-export.xlsx", bytes).unwrap();

        let week = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/周报表测试样例.xlsx"
        ))
        .unwrap();
        let doc = match parse_import(&week).unwrap().doc {
            ImportedDoc::Weekly(doc) => doc,
            _ => panic!(),
        };
        let bytes = export_weekly_xlsx(
            &doc,
            &WeeklyExportOptions {
                weeks: vec![
                    "2026-11-02".into(),
                    "2026-11-09".into(),
                    "2026-11-16".into(),
                    "2026-11-23".into(),
                    "2026-11-30".into(),
                    "2026-12-07".into(),
                    "2026-12-14".into(),
                ],
                filter: WeeklyFilter::default(),
                current_week: String::new(),
            },
        )
        .unwrap();
        std::fs::write("tmp/work-plan-weekly-export.xlsx", bytes).unwrap();
        let single = export_single_week_xlsx(&doc, "2026-11-02", &WeeklyFilter::default()).unwrap();
        std::fs::write("tmp/work-plan-single-week-export.xlsx", single).unwrap();
    }
}

/// 合成测试样表的测试数据：由程序按样表版式导出，内容全部为虚构测试内容。
#[cfg(test)]
pub(crate) fn synthetic_roadmap() -> crate::work_plan::model::RoadmapDoc {
    use crate::work_plan::model::*;
    fn node(
        id: &str,
        name: &str,
        due: &str,
        deliverable: &str,
        acceptance: &str,
        pairs: &[(&str, &str)],
    ) -> RoadNode {
        RoadNode {
            id: id.into(),
            name: name.into(),
            due_date: crate::work_plan::week::normalize_due_date(due),
            deliverable: deliverable.into(),
            acceptance: acceptance.into(),
            acceptance_items: Vec::new(),
            responsible: pairs
                .iter()
                .map(|(unit, owner)| Responsible {
                    unit: (*unit).into(),
                    owner: (*owner).into(),
                })
                .collect(),
            status: NodeStatus::None,
        }
    }
    fn task(id: &str, code: &str, sub: &str, name: &str, nodes: Vec<RoadNode>) -> RoadTask {
        RoadTask {
            id: id.into(),
            code: code.into(),
            subcategory: sub.into(),
            name: name.into(),
            nodes,
        }
    }
    fn category(id: &str, name: &str, tasks: Vec<RoadTask>) -> RoadCategory {
        RoadCategory {
            id: id.into(),
            name: name.into(),
            tasks,
        }
    }
    RoadmapDoc {
        id: "sample-roadmap".into(),
        title: "中心2026-2027年度重点工作推进路线图节点任务及检验标准".into(),
        note: "测试样例（内容为虚构测试数据）".into(),
        created_at: "2026-01-01T00:00:00+08:00".into(),
        updated_at: "2026-01-01T00:00:00+08:00".into(),
        revision: 1,
        manuscript_id: 0,
        categories: vec![
            category(
                "c1",
                "课程建设",
                vec![
                    task(
                        "t1",
                        "1",
                        "课程开发",
                        "建设跨学科实践课程群",
                        vec![
                            node(
                                "n1",
                                "完成课程群需求调研、行业岗位能力分析并形成覆盖三个年级的课程框架设计方案",
                                "2026-03",
                                "《跨学科实践课程群建设方案》（含需求调研报告、课程框架、实施路线图与保障条件清单）",
                                "1.覆盖三个年级并完成不少于30家合作单位、120名在校生和40名教师的问卷与访谈；\n2.课程框架经学术委员会论证通过，并形成问题清单、修改说明和专家论证意见",
                                &[
                                    ("教务处（课程建设与教学运行科）", "周明（课程建设负责人）"),
                                    ("教研中心（课程与教材研究室）", "林悦（课程开发专员）"),
                                ],
                            ),
                            node(
                                "n2",
                                "形成首批示范课程包并完成两轮试讲、评价量规试用与复核改进",
                                "2026-09",
                                "示范课程包（10门，含教学设计、课件、学习任务单与评价量规）",
                                "1.每门课程均含完整的教学设计与评价量规，并由课程负责人、教研室主任逐项审核确认；\n2.完成两轮试讲，形成课堂观察记录、问题清单、改进说明和专家复核结论",
                                &[("教务处（课程建设与教学运行科）", "周明（课程建设负责人）")],
                            ),
                        ],
                    ),
                    task(
                        "t2",
                        "2",
                        "教学评价",
                        "推进过程性评价改革",
                        vec![
                            node(
                                "n3",
                                "发布评价改革实施细则",
                                "2026-06",
                                "《过程性评价实施细则》",
                                "1.明确三类评价工具；\n2.面向全体教师开展培训",
                                &[("教研中心", "林悦"), ("质量办", "高远")],
                            ),
                            node(
                                "n4",
                                "完成一学期试点总结",
                                "2026-12",
                                "试点总结报告",
                                "1.覆盖四个试点班级；\n2.形成改进清单",
                                &[("质量办", "高远"), ("教务处", "周明"), ("教研中心", "林悦")],
                            ),
                        ],
                    ),
                ],
            ),
            category(
                "c2",
                "队伍发展",
                vec![
                    task(
                        "t3",
                        "3",
                        "教师研修",
                        "实施青年教师导师制",
                        vec![
                            node(
                                "n5",
                                "完成导师结对与计划备案",
                                "2026-05",
                                "结对名单与研修计划",
                                "1.结对覆盖率不低于九成；\n2.计划经教研组审核",
                                &[("人事处", "陈晨")],
                            ),
                            node(
                                "n6",
                                "开展中期课堂展示评估",
                                "2026-11",
                                "课堂展示评估记录",
                                "1.每人完成一节展示课；\n2.评估意见反馈到人",
                                &[("人事处", "陈晨"), ("教研中心", "林悦")],
                            ),
                        ],
                    ),
                    task(
                        "t4",
                        "4",
                        "骨干培养",
                        "组建学科骨干教师工作坊",
                        vec![node(
                            "n7",
                            "挂牌成立骨干教师工作坊",
                            "2027-04",
                            "工作坊建设方案",
                            "1.明确两个研究方向；\n2.完成首期成员遴选",
                            &[("人事处", "陈晨"), ("教务处", "周明")],
                        )],
                    ),
                ],
            ),
            category(
                "c3",
                "数字校园",
                vec![
                    task(
                        "t5",
                        "5",
                        "平台建设",
                        "升级校园综合服务平台",
                        vec![
                            node(
                                "n8",
                                "完成平台需求梳理与选型",
                                "2026-04",
                                "需求清单与选型报告",
                                "1.覆盖教务、学工、后勤三类流程；\n2.通过信息化领导小组审议",
                                &[("信息中心", "高远"), ("办公室", "赵岚")],
                            ),
                            node(
                                "n9",
                                "上线核心流程试运行",
                                "2026-10",
                                "平台试运行报告",
                                "1.至少三类流程线上办理；\n2.收集并处理首批反馈问题",
                                &[("信息中心", "高远")],
                            ),
                            node(
                                "n10",
                                "完成平台验收与全面推广",
                                "2027-06",
                                "验收报告与推广方案",
                                "1.试运行问题全部闭环；\n2.完成两轮业务培训",
                                &[("信息中心", "高远"), ("办公室", "赵岚")],
                            ),
                        ],
                    ),
                    task(
                        "t6",
                        "6",
                        "数据治理",
                        "建设校园数据资源目录",
                        vec![
                            node(
                                "n11",
                                "发布数据资源目录管理办法",
                                "2027-01",
                                "管理办法与目录初稿",
                                "1.明确数据责任单位；\n2.完成首轮目录核对",
                                &[("信息中心", "高远"), ("质量办", "高远")],
                            ),
                            node(
                                "n12",
                                "完成数据目录年度更新",
                                "2027-05",
                                "年度数据资源目录",
                                "1.重点业务数据全部入目录；\n2.责任到人并签认",
                                &[("信息中心", "高远")],
                            ),
                        ],
                    ),
                ],
            ),
        ],
    }
}

#[cfg(test)]
pub(crate) fn synthetic_weekly() -> crate::work_plan::model::WeeklyDoc {
    use crate::work_plan::model::*;
    let mut doc = WeeklyDoc {
        id: "sample-weekly".into(),
        title: "中心办公室周工作任务统筹推进表".into(),
        note: "测试样例（内容为虚构测试数据）".into(),
        created_at: "2026-01-01T00:00:00+08:00".into(),
        updated_at: "2026-01-01T00:00:00+08:00".into(),
        revision: 1,
        manuscript_id: 0,
        groups: vec![
            WeekGroup {
                id: "g1".into(),
                name: "教学运行".into(),
            },
            WeekGroup {
                id: "g2".into(),
                name: "学生发展".into(),
            },
            WeekGroup {
                id: "g3".into(),
                name: "后勤保障".into(),
            },
            WeekGroup {
                id: "g4".into(),
                name: "安全保卫".into(),
            },
        ],
        tasks: Vec::new(),
        entries: Vec::new(),
    };
    type TaskRow<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a [&'a str]);
    let task_rows: [TaskRow; 11] = [
        (
            "t1",
            "g1",
            "1-1",
            "课表编排、调课申请处理与跨校区教学资源统筹",
            "年度工作要点与学期教学运行专项安排",
            &["周明（教学运行科）", "林悦（教务值班）"],
        ),
        ("t2", "g1", "1-2", "期中教学检查", "年度工作要点", &["高远"]),
        (
            "t3",
            "g1",
            "1-3",
            "实验实训室排课协调",
            "业务工作",
            &["林悦", "高远"],
        ),
        ("t4", "g2", "2-1", "校园读书月活动", "专项工作", &["陈晨"]),
        (
            "t5",
            "g2",
            "2-2",
            "学生社团招新",
            "业务工作",
            &["陈晨", "周明"],
        ),
        ("t6", "g2", "2-3", "心理健康教育讲座", "上级通知", &["陈晨"]),
        ("t7", "g3", "3-1", "食堂食品安全检查", "例行工作", &["吴桐"]),
        (
            "t8",
            "g3",
            "3-2",
            "冬季供暖设备巡检",
            "例行工作",
            &["吴桐", "高远"],
        ),
        ("t9", "g3", "3-3", "校园绿化补植", "年度工作要点", &["吴桐"]),
        ("t10", "g4", "4-1", "消防疏散演练", "上级通知", &["赵岚"]),
        (
            "t11",
            "g4",
            "4-2",
            "门禁系统升级验收",
            "专项工作",
            &["赵岚"],
        ),
    ];
    for (id, group, code, name, source, owners) in task_rows {
        doc.tasks.push(WeekTask {
            id: id.into(),
            group_id: group.into(),
            code: code.into(),
            name: name.into(),
            source: source.into(),
            owners: owners.iter().map(|owner| (*owner).into()).collect(),
            archived: false,
        });
    }
    let weeks = [
        "2026-11-02",
        "2026-11-09",
        "2026-11-16",
        "2026-11-23",
        "2026-11-30",
        "2026-12-07",
        "2026-12-14",
    ];
    // 每个任务的周填报（计划、执行、状态）；None 表示这一周没有安排。
    let plans: [&[(&str, &str, WeekStatus)]; 11] = [
        &[
            (
                "完成三个校区下学期课表初排，梳理跨学院合班、分层教学与实验课冲突，形成调课窗口和审批流程说明",
                "已完成三个校区课表初排并核对126个教学班，发现9处教室与师资冲突；其中6处已现场调整，剩余3处涉及跨学院合班，已形成书面协调清单并约定本周五前复核。",
                WeekStatus::Normal,
            ),
            (
                "根据协调清单复核跨学院合班方案，发布调课与补课办理指引，完成首轮课表发布和教务系统数据校验",
                "本周完成跨学院合班方案复核，发布调课与补课办理指引；完成教务系统首轮数据校验，修正5条教室容量与排课时间冲突记录。",
                WeekStatus::Normal,
            ),
            (
                "检查首周课表执行情况，逐项核对跨校区通勤、实验课连排和临时调课记录，形成周报与整改台账",
                "抽查18个教学班和6个实验课堂，首周课表总体执行正常；发现2处跨校区通勤时间偏紧，已调整上课地点并通知任课教师。",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "制定期中教学检查方案",
                "方案已下发，明确检查指标",
                WeekStatus::Normal,
            ),
            (
                "分组开展听课与教案检查",
                "完成一半班级听课，发现两处问题",
                WeekStatus::Watch,
            ),
            (
                "汇总检查情况并形成通报",
                "通报初稿完成，待领导审阅",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "协调实训室临时使用申请",
                "协调完成 4 项临时使用申请",
                WeekStatus::Normal,
            ),
            (
                "排查实训室设备故障",
                "两台设备报修，已联系维修",
                WeekStatus::Watch,
            ),
            (
                "跟踪维修进度并复核",
                "维修完成，设备恢复使用",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "拟定读书月活动方案",
                "方案完成并报领导审定",
                WeekStatus::Normal,
            ),
            (
                "发布活动通知并组织报名",
                "通知已发布，报名班级 12 个",
                WeekStatus::Normal,
            ),
            (
                "筹备开幕式与首场分享会",
                "开幕式流程确定，嘉宾已确认",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "统计社团招新意向",
                "完成意向统计，共 18 个社团",
                WeekStatus::Normal,
            ),
            (
                "组织社团招新集中展示",
                "集中展示两天，参与学生约 600 人",
                WeekStatus::Normal,
            ),
            (
                "完成社团注册与名单公示",
                "名单公示中，尚有 2 个社团材料不全",
                WeekStatus::Watch,
            ),
        ],
        &[
            (
                "确定讲座主题与主讲人",
                "主题与主讲人已确定",
                WeekStatus::Normal,
            ),
            (
                "落实场地与宣传材料",
                "场地已落实，宣传材料待审",
                WeekStatus::Watch,
            ),
            (
                "举办心理健康教育讲座",
                "讲座完成，参加学生 180 人",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "开展食堂日常食品安全检查",
                "检查发现两处记录不规范，已要求整改",
                WeekStatus::Watch,
            ),
            ("复查整改情况", "整改完成，台账补齐", WeekStatus::Normal),
            (
                "组织食品安全知识培训",
                "培训完成，食堂人员全部参加",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "编制供暖设备巡检计划",
                "计划已编制，覆盖三栋楼",
                WeekStatus::Normal,
            ),
            (
                "逐层巡检并记录问题",
                "发现阀门渗漏一处，已报修",
                WeekStatus::Lag,
            ),
            (
                "跟踪维修并完成复查",
                "维修完成，供暖恢复正常",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "统计绿化缺损点位",
                "统计完成，共 14 处补植点位",
                WeekStatus::Normal,
            ),
            (
                "询价并确定补植苗木",
                "苗木采购因比价流程延后",
                WeekStatus::Lag,
            ),
            (
                "组织补植施工",
                "补植完成 10 处，余下下周继续",
                WeekStatus::Watch,
            ),
        ],
        &[
            ("制定消防疏散演练方案", "方案完成并报批", WeekStatus::Normal),
            (
                "开展演练前培训与预演",
                "完成两个楼层的预演",
                WeekStatus::Normal,
            ),
            (
                "组织消防疏散演练",
                "演练完成，撤离用时达标",
                WeekStatus::Normal,
            ),
        ],
        &[
            (
                "联调门禁系统升级功能",
                "联调发现两处门禁数据不同步",
                WeekStatus::Watch,
            ),
            (
                "协调厂商修复并复测",
                "问题修复，复测通过",
                WeekStatus::Normal,
            ),
            (
                "组织验收并移交运维",
                "验收会议完成，资料移交",
                WeekStatus::Normal,
            ),
        ],
    ];
    for (task_index, entries) in plans.iter().enumerate() {
        let task_id = doc.tasks[task_index].id.clone();
        let task_name = doc.tasks[task_index].name.clone();
        for (week_index, week_start) in weeks.iter().enumerate() {
            let (plan, exec, status) = if week_index < entries.len() {
                let (plan, exec, status) = entries[week_index];
                (plan.to_string(), exec.to_string(), status)
            } else {
                // 后面几周按前一周的节奏推进，保证跨月（12 月）也有填报。
                let status = if task_index == 0 && week_index == 5 {
                    WeekStatus::Watch
                } else {
                    WeekStatus::Normal
                };
                (
                    format!("按计划推进{}（第{}周安排）", task_name, week_index + 1),
                    "完成本周安排，情况正常，无遗留问题".to_string(),
                    status,
                )
            };
            doc.entries.push(WeekEntry {
                task_id: task_id.clone(),
                week_start: week_start.to_string(),
                plan,
                exec,
                status,
            });
        }
    }
    doc
}

/// 生成两份合成测试样表：一份放到 examples/ 供人工参考，一份作为测试夹具。
#[test]
#[ignore = "写出合成测试样表（路线图与周报表）到 examples/ 与 tests/fixtures/work-plan/"]
pub(crate) fn write_synthetic_samples() {
    let road = synthetic_roadmap();
    let bytes = export_roadmap_xlsx(&road, &RoadmapFilter::default()).unwrap();
    std::fs::write("examples/工作计划_路线图_测试样例.xlsx", &bytes).unwrap();
    std::fs::write("tests/fixtures/work-plan/路线图测试样例.xlsx", &bytes).unwrap();

    let weekly = synthetic_weekly();
    let weeks: Vec<String> = weekly.used_weeks();
    let bytes = export_weekly_xlsx(
        &weekly,
        &WeeklyExportOptions {
            weeks,
            filter: WeeklyFilter::default(),
            current_week: String::new(),
        },
    )
    .unwrap();
    std::fs::write("examples/工作计划_周报表_测试样例.xlsx", &bytes).unwrap();
    std::fs::write("tests/fixtures/work-plan/周报表测试样例.xlsx", &bytes).unwrap();
}

/// 生成大规模测试数据：用于验证新视图的分页、懒加载 / 展开、长文本与多类别。
#[cfg(test)]
fn large_roadmap_for_test() -> crate::work_plan::model::RoadmapDoc {
    use crate::work_plan::model::*;

    const CATEGORIES: [&str; 6] = [
        "课程建设",
        "队伍发展",
        "数字校园",
        "科研与社会服务",
        "校园文化",
        "后勤保障",
    ];
    const SHORT_NAMES: [&str; 6] = ["课程", "队伍", "数字校园", "科研服务", "文化", "保障"];
    const ACTIONS: [&str; 20] = [
        "现状调研",
        "方案研制",
        "制度建设",
        "试点推进",
        "平台升级",
        "队伍建设",
        "流程优化",
        "质量评估",
        "协同联动",
        "成果推广",
        "风险排查",
        "资源整合",
        "标准修订",
        "能力培训",
        "专项督查",
        "数据治理",
        "品牌培育",
        "长效机制",
        "案例评选",
        "年度验收",
    ];
    const SUBCATEGORIES: [&str; 4] = ["规划统筹", "实施推进", "质量评估", "支持保障"];
    const PEOPLE: [(&str, &str); 8] = [
        ("教务处（课程建设与教学运行科）", "周明（课程建设负责人）"),
        ("教务处（课程建设与教学运行科）", "林悦（课程开发专员）"),
        ("学生工作处（学生发展中心）", "陈晨（学生工作科）"),
        ("信息化建设与管理中心", "高远（信息化建设负责人）"),
        ("后勤管理处（综合保障科）", "吴桐（后勤保障科）"),
        ("党委宣传部（校园文化科）", "赵岚（校园文化科）"),
        ("质量监控与评估中心", "孙宁（质量评估科）"),
        ("科研处（成果转化办公室）", "钱程（科研管理科）"),
    ];
    fn add_months((year, month): (i32, u32), offset: i32) -> String {
        let zero = year * 12 + month as i32 - 1 + offset;
        format!("{:04}-{:02}", zero.div_euclid(12), zero.rem_euclid(12) + 1)
    }

    let mut doc = RoadmapDoc::blank("中心2026—2027年度重点工作推进路线图（大规模测试数据）");
    doc.note = "6个类别、120项重点任务、240个节点；名称、节点、成果与验收内容按长短分档，全部为虚构测试数据。".into();
    for (ci, category_name) in CATEGORIES.iter().enumerate() {
        let mut tasks = Vec::with_capacity(20);
        for local in 0..20usize {
            let action = ACTIONS[local];
            let short = SHORT_NAMES[ci];
            let task_name = match local % 4 {
                0 => format!("{short}·{action}"),
                1 => format!("{short}重点{action}专项"),
                2 => format!("围绕{short}开展{action}，梳理问题清单并形成阶段改进台账"),
                _ => format!(
                    "统筹推进{short}领域{action}，同步完善跨部门协同、过程留痕与结果复核机制"
                ),
            };
            let mut nodes = Vec::with_capacity(2);
            for ni in 0..2usize {
                let seq = local * 2 + ni;
                let node_name = match seq % 4 {
                    0 => format!("{action}方案"),
                    1 => format!("完成{action}阶段任务"),
                    2 => format!("开展{action}现状调研并形成问题清单、需求分析与实施建议"),
                    _ => format!("完成{action}阶段成果编制并组织专题论证、意见征求与修订完善"),
                };
                let start = (local + ci * 2) % 10;
                let due_offset = if ni == 0 {
                    start
                } else {
                    (start + 2 + ((ci + local + ni) % 5)).min(15)
                };
                let deliverable = match seq % 3 {
                    0 => "工作方案".to_string(),
                    1 => "阶段工作方案与任务台账".to_string(),
                    _ => format!("《{action}阶段工作方案》、问题清单、任务台账及配套说明材料"),
                };
                let item_count = 1 + ((ci + local + ni) % 3);
                let acceptance = (0..item_count)
                    .map(|ai| {
                        let text = match (seq + ai) % 3 {
                            0 => "形成阶段成果".to_string(),
                            1 => "阶段成果经责任部门审核通过并完成归档".to_string(),
                            _ => {
                                let count = 2 + ((ci + local + ai) % 4);
                                format!(
                                    "覆盖不少于{count}个重点场景，形成问题清单、整改台账和复核意见，经专题会议审议通过并明确下一阶段责任分工"
                                )
                            }
                        };
                        format!("{}.{text}", ai + 1)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let pair_count = 1 + ((local + ni) % 3);
                let primary = (ci * 3 + local + ni) % PEOPLE.len();
                let responsible = (0..pair_count)
                    .map(|offset| {
                        let person = PEOPLE[(primary + offset * 2) % PEOPLE.len()];
                        Responsible {
                            unit: person.0.into(),
                            owner: person.1.into(),
                        }
                    })
                    .collect();
                nodes.push(RoadNode {
                    id: format!("large-road-{ci}-{local}-{ni}"),
                    name: node_name,
                    due_date: format!(
                        "{}-{:02}",
                        add_months((2026, 3), due_offset as i32),
                        5 + (seq % 20)
                    ),
                    deliverable,
                    acceptance,
                    acceptance_items: Vec::new(),
                    responsible,
                    status: NodeStatus::None,
                });
            }
            tasks.push(RoadTask {
                id: format!("large-road-task-{ci}-{local}"),
                code: format!("{}-{:02}", ci + 1, local + 1),
                subcategory: SUBCATEGORIES[local % SUBCATEGORIES.len()].into(),
                name: task_name,
                nodes,
            });
        }
        doc.categories.push(RoadCategory {
            id: format!("large-road-cat-{ci}"),
            name: (*category_name).into(),
            tasks,
        });
    }
    doc
}

#[cfg(test)]
fn large_weekly_for_test() -> crate::work_plan::model::WeeklyDoc {
    use crate::work_plan::model::*;

    const GROUPS: [(&str, [&str; 4]); 6] = [
        (
            "教学运行",
            [
                "周明（教学运行科）",
                "林悦（教务值班）",
                "高远（教务科）",
                "孙宁（综合协调科）",
            ],
        ),
        (
            "学生发展",
            [
                "陈晨（学生工作科）",
                "何静（学生工作科）",
                "高远（教务科）",
                "钱程（质量建设科）",
            ],
        ),
        (
            "后勤保障",
            [
                "吴桐（后勤保障科）",
                "鲁宁（后勤保障科）",
                "孙宁（综合协调科）",
                "赵岚（安全保卫科）",
            ],
        ),
        (
            "安全保卫",
            [
                "赵岚（安全保卫科）",
                "沈安（安全保卫科）",
                "孙宁（综合协调科）",
                "钱程（质量建设科）",
            ],
        ),
        (
            "综合协调",
            [
                "孙宁（综合协调科）",
                "钱程（质量建设科）",
                "周明（教学运行科）",
                "高远（教务科）",
            ],
        ),
        (
            "质量建设",
            [
                "钱程（质量建设科）",
                "何静（学生工作科）",
                "林悦（教务值班）",
                "鲁宁（后勤保障科）",
            ],
        ),
    ];
    const FOCUS: [[&str; 10]; 6] = [
        [
            "课表编排",
            "教学检查",
            "实训排课",
            "考务组织",
            "跨校区协调",
            "课堂质量",
            "教材选用",
            "教学档案",
            "选课服务",
            "教研活动",
        ],
        [
            "新生入学",
            "班团建设",
            "心理健康",
            "生涯规划",
            "就业帮扶",
            "宿舍文化",
            "资助育人",
            "家校沟通",
            "社会实践",
            "学生议事",
        ],
        [
            "餐饮服务",
            "设施维修",
            "绿化养护",
            "能源管理",
            "校产台账",
            "宿舍维修",
            "通勤保障",
            "采购验收",
            "节约校园",
            "应急抢修",
        ],
        [
            "消防演练",
            "门禁管理",
            "隐患排查",
            "夜间巡逻",
            "访客登记",
            "校园周边",
            "反诈宣传",
            "应急预案",
            "实验室安全",
            "大型活动安保",
        ],
        [
            "会议组织",
            "督查督办",
            "信息报送",
            "值班调度",
            "印章管理",
            "接待联络",
            "文件流转",
            "制度清理",
            "跨部门会商",
            "年度要点",
        ],
        [
            "质量监测",
            "督导听课",
            "专业评估",
            "教学诊改",
            "数据采集",
            "满意度调查",
            "标准修订",
            "成果验收",
            "案例评选",
            "内控制度",
        ],
    ];
    const SOURCES: [&str; 8] = [
        "年度工作要点",
        "学期教学运行专项安排",
        "上级通知",
        "专项工作",
        "部门年度计划",
        "师生诉求",
        "校长办公会纪要",
        "质量监测反馈",
    ];
    const WEEKS: [&str; 7] = [
        "2026-11-02",
        "2026-11-09",
        "2026-11-16",
        "2026-11-23",
        "2026-11-30",
        "2026-12-07",
        "2026-12-14",
    ];

    let mut doc = WeeklyDoc::blank("中心办公室周工作任务统筹推进表（大规模测试数据）");
    doc.note =
        "6个组别、120项任务、7周填报；任务名称与每周计划、执行长短混排，全部为虚构测试数据。"
            .into();
    for (gi, (name, _)) in GROUPS.iter().enumerate() {
        doc.groups.push(WeekGroup {
            id: format!("large-week-group-{gi}"),
            name: (*name).into(),
        });
    }
    for ti in 0..120usize {
        let gi = ti / 20;
        let local = ti % 20;
        let base = FOCUS[gi][local % FOCUS[gi].len()];
        let phase = if local < 10 { "启动" } else { "深化" };
        let task_name = match local % 4 {
            0 => format!("{phase}{base}"),
            1 => format!("{phase}{base}专项工作"),
            2 => format!("{phase}{base}，同步完善跨科室协同、过程留痕与结果复核机制"),
            _ => format!(
                "围绕年度重点工作{phase}{base}，分阶段形成问题清单、整改台账和可检验的阶段成果"
            ),
        };
        let group_owners = &GROUPS[gi].1;
        let mut owners = vec![group_owners[0], group_owners[1]];
        if local % 3 == 0 {
            owners.push(group_owners[2]);
        }
        if local % 5 == 0 {
            owners.push(group_owners[3]);
        }
        if local % 7 == 0 {
            owners = group_owners.to_vec();
        }
        owners.sort();
        owners.dedup();
        let task_id = format!("large-week-task-{ti}");
        doc.tasks.push(WeekTask {
            id: task_id.clone(),
            group_id: format!("large-week-group-{gi}"),
            code: format!("{}-{:02}", gi + 1, local + 1),
            name: task_name,
            source: SOURCES[ti % SOURCES.len()].into(),
            owners: owners.into_iter().map(str::to_string).collect(),
            archived: false,
        });
        for (wi, week_start) in WEEKS.iter().enumerate() {
            let plan = match (ti + wi * 2) % 4 {
                0 => format!("推进{base}本周节点"),
                1 => format!("完成{base}阶段核对，更新任务台账与问题清单"),
                2 => format!(
                    "围绕{base}细化任务分工，完成材料收集、现场核对和跨科室会商，形成本周可检查的阶段成果"
                ),
                _ => format!(
                    "持续推进{base}，重点核对关键节点、责任分工和风险清单，完成资料归档并提出下一周改进安排与协同需求"
                ),
            };
            let exec = match (ti + wi * 3) % 4 {
                0 => "已完成本周安排".to_string(),
                1 => format!("已按计划推进{base}，相关资料归档"),
                2 => format!(
                    "已围绕{base}完成任务分解和现场核对，形成问题清单与整改台账，相关材料已归档"
                ),
                _ => format!("{base}已完成阶段核对，两项跨科室事项仍需协调，已约定期限复核"),
            };
            let status = match (ti * 7 + wi * 3) % 13 {
                0 | 1 => WeekStatus::Lag,
                2..=4 => WeekStatus::Watch,
                _ => WeekStatus::Normal,
            };
            doc.entries.push(WeekEntry {
                task_id: task_id.clone(),
                week_start: (*week_start).into(),
                plan,
                exec,
                status,
            });
        }
    }
    doc
}

#[test]
#[ignore = "写出包含 5+ 类 / 100+ 项及长短文本的大规模测试 Excel 到 dist/test-data/"]
fn write_large_work_plan_testbooks() {
    use std::path::PathBuf;

    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dist/test-data");
    std::fs::create_dir_all(&out_dir).unwrap();

    let roadmap = large_roadmap_for_test();
    let roadmap_bytes = export_roadmap_xlsx(&roadmap, &RoadmapFilter::default()).unwrap();
    let roadmap_path = out_dir.join("路线图_大规模测试_6类120任务_240节点.xlsx");
    std::fs::write(&roadmap_path, &roadmap_bytes).unwrap();
    let preview = parse_import(&roadmap_bytes).unwrap();
    assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
    let (categories, tasks, nodes) = match &preview.doc {
        ImportedDoc::Roadmap(doc) => {
            let (tasks, nodes) = doc.counts();
            (doc.categories.len(), tasks, nodes)
        }
        _ => panic!("应识别为路线图"),
    };
    assert_eq!((categories, tasks, nodes), (6, 120, 240));
    println!("{}：{}", roadmap_path.display(), preview.summary());
    println!("路线图文件 {} 字节", roadmap_bytes.len());

    let weekly = large_weekly_for_test();
    let weeks = weekly.used_weeks();
    let weekly_bytes = export_weekly_xlsx(
        &weekly,
        &WeeklyExportOptions {
            weeks: weeks.clone(),
            filter: WeeklyFilter::default(),
            current_week: String::new(),
        },
    )
    .unwrap();
    let weekly_path = out_dir.join("周工作计划_大规模测试_6组120任务_7周.xlsx");
    std::fs::write(&weekly_path, &weekly_bytes).unwrap();
    let preview = parse_import(&weekly_bytes).unwrap();
    assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
    let (groups, tasks, imported_weeks) = match &preview.doc {
        ImportedDoc::Weekly(doc) => (doc.groups.len(), doc.tasks.len(), doc.used_weeks().len()),
        _ => panic!("应识别为周工作计划"),
    };
    assert_eq!((groups, tasks, imported_weeks), (6, 120, 7));
    assert_eq!(weekly.entries.len(), 840);
    println!("{}：{}", weekly_path.display(), preview.summary());
    println!("周工作计划文件 {} 字节", weekly_bytes.len());
}
