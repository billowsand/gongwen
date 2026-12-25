//! 校对词表的 Excel 导入导出。
//!
//! 与标准词库的 xlsx 走同一套思路，但简单得多：只有一张表、八列，就是内置种子
//! 表 `proofread-lexicon.tsv` 的那八列。机关里改词表的人手上有 Excel，没有别的
//! 趁手工具，所以宁可多一个导出/导入的往返，也别让人去碰配置文件。
//!
//! 合并按**条目编号**走，不按错误写法：
//! - 编号命中内置种子 → 与种子逐字段比对，只有真不一样的才落成覆盖记录；
//! - 编号是别的（含 `USR-` 开头）→ 落进自建条目，同号覆盖、新号追加。
//!
//! 这样把导出的表原样导回去是个空操作，不会平白造出一堆"改动"。

use crate::models::{ProofreadConfig, ProofreadRule};
use crate::proofread;
use anyhow::{Context, Result, ensure};
use calamine::{Data, Reader, Xlsx};
use rust_xlsxwriter::{Format, FormatAlign, Workbook};
use std::collections::BTreeMap;
#[cfg(test)]
use std::fs::File;
#[cfg(test)]
use std::io::BufReader;
use std::io::{Cursor, Read, Seek};
#[cfg(test)]
use std::path::Path;

#[cfg(test)]
#[path = "proofread_xlsx/dependency_contracts.rs"]
mod dependency_contracts;

const SHEET: &str = "校对词表";
/// xlsx 内 ZIP 条目数上限（普通词表只有几张 xml，留足富余但挡住海量条目）。
const MAX_ZIP_ENTRIES: usize = 1024;
const HEADERS: &[&str] = &[
    "条目编号",
    "错误写法",
    "建议写法",
    "级别",
    "命中条件",
    "分组",
    "说明",
    "启用",
];
const COLUMN_WIDTHS: &[f64] = &[12.0, 16.0, 24.0, 8.0, 34.0, 12.0, 44.0, 8.0];

/// 一次导入的结果，用来给用户一句交代。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// 改动了的内置条目数。
    pub overridden: usize,
    /// 恢复成默认（与种子一致，覆盖记录被清掉）的内置条目数。
    pub reverted: usize,
    /// 新增的自建条目数。
    pub added: usize,
    /// 更新的自建条目数。
    pub updated: usize,
    /// 逐行的问题：级别不认识、正则编译不过、编号为空等。
    pub warnings: Vec<String>,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        format!(
            "内置改动 {} 条、恢复默认 {} 条、自建新增 {} 条、自建更新 {} 条",
            self.overridden, self.reverted, self.added, self.updated
        )
    }
}

/// 把当前生效的词表导出成 xlsx（供基准测试与兼容调用使用；业务导出用 [`to_xlsx_bytes`]）。
#[cfg(test)]
pub fn to_xlsx(config: &ProofreadConfig, path: &Path) -> Result<()> {
    build_xlsx(config)?
        .save(path)
        .with_context(|| format!("无法写入 {}", path.display()))?;
    Ok(())
}

/// 在内存中生成未加密的 xlsx 字节，保护封装交给统一导出会话。
pub(crate) fn to_xlsx_bytes(config: &ProofreadConfig) -> Result<Vec<u8>> {
    Ok(build_xlsx(config)?.save_to_buffer()?)
}

fn build_xlsx(config: &ProofreadConfig) -> Result<Workbook> {
    let lexicon = proofread::Lexicon::resolved_shared(config);
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.set_name(SHEET)?;

    let header = Format::new()
        .set_bold()
        .set_align(FormatAlign::Center)
        .set_background_color(0xEFEFEF);
    for (index, title) in HEADERS.iter().enumerate() {
        sheet.write_string_with_format(0, index as u16, *title, &header)?;
        sheet.set_column_width(index as u16, COLUMN_WIDTHS[index])?;
    }
    // 表头冻结：155 行往下翻时还看得见列名。
    sheet.set_freeze_panes(1, 0)?;

    for (row, entry) in lexicon.entries.iter().enumerate() {
        let rule = entry.to_rule();
        let row = row as u32 + 1;
        sheet.write_string(row, 0, &rule.id)?;
        sheet.write_string(row, 1, &rule.wrong)?;
        sheet.write_string(row, 2, &rule.suggestion)?;
        sheet.write_string(row, 3, &rule.level)?;
        sheet.write_string(row, 4, &rule.condition)?;
        sheet.write_string(row, 5, &rule.group)?;
        sheet.write_string(row, 6, &rule.note)?;
        sheet.write_string(row, 7, if rule.enabled { "是" } else { "否" })?;
    }

    Ok(workbook)
}

/// 读 xlsx，解析成规则行。格式问题逐行记进 warnings，不中断整份导入。
#[cfg(test)]
pub fn parse(path: &Path) -> Result<(Vec<ProofreadRule>, Vec<String>)> {
    crate::file_limits::check_file_size(
        path,
        crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES,
        "校对词表",
    )?;
    let file = File::open(path).with_context(|| format!("无法打开 {}", path.display()))?;
    let mut reader = BufReader::new(file);
    crate::import::ensure_zip_entry_budget(
        &mut reader,
        MAX_ZIP_ENTRIES,
        crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES,
    )?;
    let workbook: Xlsx<BufReader<File>> =
        Xlsx::new(reader).context("这不是一个可读的 xlsx 文件")?;
    parse_workbook(workbook)
}

/// 直接从内存字节解析 xlsx（解密 Office 或从 7z 解出后无需落盘）。
pub(crate) fn parse_bytes(bytes: &[u8]) -> Result<(Vec<ProofreadRule>, Vec<String>)> {
    crate::import::ensure_zip_entry_budget(
        Cursor::new(bytes),
        MAX_ZIP_ENTRIES,
        crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES,
    )?;
    let workbook: Xlsx<Cursor<&[u8]>> =
        Xlsx::new(Cursor::new(bytes)).context("这不是一个可读的 xlsx 文件")?;
    parse_workbook(workbook)
}

/// 从 7z 内存条目里挑出唯一的 `.xlsx` 词表。
pub(crate) fn pick_xlsx_from_entries(entries: BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let mut matches: Vec<Vec<u8>> = entries
        .into_iter()
        .filter(|(name, _)| {
            let base = std::path::Path::new(name)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            name.to_ascii_lowercase().ends_with(".xlsx") && !base.starts_with("~$")
        })
        .map(|(_, bytes)| bytes)
        .collect();
    ensure!(
        matches.len() == 1,
        "压缩包里应恰好有一份 .xlsx 校对词表，实际有 {} 份",
        matches.len()
    );
    Ok(matches.remove(0))
}

fn parse_workbook<RS: Read + Seek>(
    mut workbook: Xlsx<RS>,
) -> Result<(Vec<ProofreadRule>, Vec<String>)> {
    let range = workbook
        .worksheet_range(SHEET)
        .or_else(|_| {
            // 用户可能改过表名，退而取第一张表。
            let first = workbook
                .sheet_names()
                .first()
                .cloned()
                .unwrap_or_else(|| SHEET.to_string());
            workbook.worksheet_range(&first)
        })
        .context("工作簿里没有可读的工作表")?;

    let mut rules = Vec::new();
    let mut warnings = Vec::new();
    for (index, row) in range.rows().enumerate() {
        if index == 0 {
            continue; // 表头
        }
        let cell = |column: usize| -> String {
            row.get(column)
                .map(|value| match value {
                    Data::Empty => String::new(),
                    other => other.to_string(),
                })
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let id = cell(0);
        if id.is_empty() && cell(1).is_empty() {
            continue; // 整行空，跳过
        }
        if id.is_empty() {
            warnings.push(format!("第 {} 行缺少条目编号，已跳过", index + 1));
            continue;
        }
        let enabled_cell = cell(7);
        let rule = ProofreadRule {
            id,
            wrong: cell(1),
            suggestion: cell(2),
            level: cell(3),
            condition: cell(4),
            group: cell(5),
            note: cell(6),
            enabled: matches!(enabled_cell.as_str(), "是" | "TRUE" | "true" | "1"),
        };
        // 当场试编译，坏行不进配置——否则要到校对时才发现规则从没生效。
        if let Err(error) = proofread::Entry::from_rule(&rule) {
            warnings.push(format!("第 {} 行（{}）{error}，已跳过", index + 1, rule.id));
            continue;
        }
        rules.push(rule);
    }
    Ok((rules, warnings))
}

/// 把导入的行合并进配置。
pub fn merge(config: &mut ProofreadConfig, rules: Vec<ProofreadRule>) -> ImportReport {
    let mut report = ImportReport::default();
    for rule in rules {
        match proofread::builtin_entry(&rule.id) {
            Some(seed) => {
                // 与种子逐字段比对，一样的字段不落覆盖——把导出的表原样导回来
                // 应当是空操作。
                let level = (seed.level.label() != rule.level).then(|| rule.level.clone());
                let suggestion =
                    (seed.suggestion != rule.suggestion).then(|| rule.suggestion.clone());
                let condition =
                    (seed.condition_text != rule.condition).then(|| rule.condition.clone());
                let note = (seed.note != rule.note).then(|| rule.note.clone());
                let enabled = (seed.enabled != rule.enabled).then_some(rule.enabled);

                let had_override = config.override_for(&rule.id).is_some();
                let patch = config.override_mut(&rule.id);
                patch.level = level;
                patch.suggestion = suggestion;
                patch.condition = condition;
                patch.note = note;
                patch.enabled = enabled;
                if patch.is_empty() {
                    if had_override {
                        report.reverted += 1;
                    }
                } else {
                    report.overridden += 1;
                }
            }
            None => match config.custom.iter_mut().find(|item| item.id == rule.id) {
                Some(existing) => {
                    if *existing != rule {
                        *existing = rule;
                        report.updated += 1;
                    }
                }
                None => {
                    config.custom.push(rule);
                    report.added += 1;
                }
            },
        }
    }
    config.prune();
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join(name);
        (dir, path)
    }

    #[test]
    fn parse_bytes_rejects_zip_bomb_before_opening_xlsx() {
        use std::io::Write as _;
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            zip.start_file(
                "xl/worksheets/sheet1.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .expect("写入测试条目");
            let chunk = vec![0u8; 1024 * 1024];
            for _ in 0..33 {
                zip.write_all(&chunk).expect("写入零字节块");
            }
            zip.finish().expect("完成 zip");
        }
        let bytes = cursor.into_inner();
        assert!(
            bytes.len() < 1024 * 1024,
            "测试包应是高压缩比的炸弹形态：{}",
            bytes.len()
        );
        let err = parse_bytes(&bytes).expect_err("超过 32 MiB 解压预算必须拒绝");
        assert!(format!("{err:#}").contains("解压后超过"), "{err:#}");
    }

    #[test]
    fn exported_table_round_trips_into_no_changes() {
        // 最关键的一条：导出再导回来必须是空操作，否则用户只是想备份一下，
        // 就凭空多出 155 条“改动”。
        let mut config = ProofreadConfig::default();
        let (_dir, path) = temp("词表.xlsx");
        to_xlsx(&config, &path).expect("导出");

        let (rules, warnings) = parse(&path).expect("解析");
        assert!(warnings.is_empty(), "回读不应有告警：{warnings:?}");
        assert_eq!(rules.len(), proofread::builtin_lexicon().entries.len());

        let report = merge(&mut config, rules);
        assert_eq!(report, ImportReport::default(), "原样导回应当毫无改动");
        assert!(config.overrides.is_empty());
        assert!(config.custom.is_empty());
    }

    #[test]
    fn changing_a_builtin_row_lands_as_an_override() {
        let mut config = ProofreadConfig::default();
        let seed = proofread::builtin_entry("TYP-001").expect("内置条目");
        let mut rule = seed.to_rule();
        rule.enabled = false;
        rule.note = "本单位不查这条".into();

        let report = merge(&mut config, vec![rule]);
        assert_eq!(report.overridden, 1);
        let patch = config.override_for("TYP-001").expect("覆盖记录");
        assert_eq!(patch.enabled, Some(false));
        assert_eq!(patch.note.as_deref(), Some("本单位不查这条"));
        // 没改的字段不该留痕。
        assert!(patch.suggestion.is_none());
        assert!(patch.level.is_none());
    }

    #[test]
    fn restoring_a_row_to_seed_values_clears_the_override() {
        let mut config = ProofreadConfig::default();
        config.override_mut("TYP-001").enabled = Some(false);

        let seed = proofread::builtin_entry("TYP-001").expect("内置条目");
        let report = merge(&mut config, vec![seed.to_rule()]);
        assert_eq!(report.reverted, 1);
        assert!(config.override_for("TYP-001").is_none());
    }

    #[test]
    fn unknown_ids_become_custom_entries() {
        let mut config = ProofreadConfig::default();
        let rule = ProofreadRule {
            id: "USR-001".into(),
            wrong: "我办".into(),
            suggestion: "本办".into(),
            level: "疑似".into(),
            condition: "总是".into(),
            group: "自定义".into(),
            note: String::new(),
            enabled: true,
        };
        assert_eq!(merge(&mut config, vec![rule.clone()]).added, 1);
        // 同号再导一次是更新不是重复追加。
        let mut changed = rule;
        changed.suggestion = "我单位".into();
        let report = merge(&mut config, vec![changed]);
        assert_eq!(report.added, 0);
        assert_eq!(report.updated, 1);
        assert_eq!(config.custom.len(), 1);
    }

    /// 手工造一份 xlsx，用来模拟"用户在 Excel 里改坏了"的情形。
    /// 不能靠导出来造：坏规则压根进不了生效词表，也就导不出来。
    fn write_rows(path: &Path, rows: &[[&str; 8]]) {
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet.set_name(SHEET).expect("表名");
        for (index, title) in HEADERS.iter().enumerate() {
            sheet.write_string(0, index as u16, *title).expect("写表头");
        }
        for (row, cells) in rows.iter().enumerate() {
            for (column, value) in cells.iter().enumerate() {
                sheet
                    .write_string(row as u32 + 1, column as u16, *value)
                    .expect("写单元格");
            }
        }
        workbook.save(path).expect("保存");
    }

    #[test]
    fn broken_rows_are_skipped_with_a_warning() {
        let (_dir, path) = temp("坏词表.xlsx");
        write_rows(
            &path,
            &[
                // 环视在 Rust regex 里编译不过。
                [
                    "USR-009",
                    "x",
                    "y",
                    "必错",
                    "正则:截止(?=目前)",
                    "自定义",
                    "",
                    "是",
                ],
                // 级别写错。
                ["USR-010", "z", "w", "严重", "总是", "自定义", "", "是"],
                // 缺编号。
                ["", "q", "r", "必错", "总是", "自定义", "", "是"],
                // 这一行是好的，应当活下来。
                [
                    "USR-011",
                    "我办",
                    "本办",
                    "疑似",
                    "总是",
                    "自定义",
                    "",
                    "是",
                ],
            ],
        );

        let (rules, warnings) = parse(&path).expect("解析");
        assert_eq!(warnings.len(), 3, "三种坏行都应挑出来：{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("USR-009")));
        assert!(warnings.iter().any(|w| w.contains("USR-010")));
        assert!(warnings.iter().any(|w| w.contains("缺少条目编号")));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, "USR-011");
    }

    #[test]
    fn in_memory_encrypted_office_and_7z_roundtrip_directly() {
        use crate::export::pipeline::seal::encode_entry;
        use crate::import::{decrypt_office_bytes, read_7z_entries};

        let config = ProofreadConfig::default();
        let bytes = to_xlsx_bytes(&config).expect("生成内存 xlsx");
        let password = "River!Proofread2026";
        let (_out_path, office_cipher) =
            encode_entry(Path::new("公文助手校对词表.xlsx"), &bytes, password)
                .expect("原生加密 Office");
        assert!(
            crate::import::is_office_agile_encrypted(&office_cipher),
            "应为 CFB 加密 Office"
        );
        assert!(
            decrypt_office_bytes(&office_cipher, "Wrong!Password9").is_err(),
            "错误 Office 密码必须被拒绝"
        );
        let plain = decrypt_office_bytes(&office_cipher, password).expect("解密 Office");
        let (rules, warnings) = parse_bytes(&plain).expect("从解密内存解析 xlsx");
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut merged_config = ProofreadConfig::default();
        assert_eq!(
            merge(&mut merged_config, rules),
            ImportReport::default(),
            "回导应为空操作"
        );

        let archive = crate::export::pipeline::archive7z::encode_archive_memory(
            vec![("公文助手校对词表.xlsx".to_owned(), bytes.clone())],
            password,
        )
        .expect("打包密码 7z");
        assert!(
            read_7z_entries(
                &archive,
                "Wrong!Password9",
                &crate::import::InboundBudget::default()
            )
            .is_err(),
            "错误 7z 密码必须被拒绝"
        );
        let entries = read_7z_entries(&archive, password, &crate::import::InboundBudget::default())
            .expect("解开密码 7z");
        let inner_xlsx = pick_xlsx_from_entries(entries).expect("取出唯一 xlsx 条目");
        let (from_7z_rules, warnings7z) = parse_bytes(&inner_xlsx).expect("解析 7z 内 xlsx 字节");
        assert!(warnings7z.is_empty());
        assert_eq!(from_7z_rules.len(), rules_len_of_builtin());
    }

    fn rules_len_of_builtin() -> usize {
        proofread::builtin_lexicon().entries.len()
    }
}
