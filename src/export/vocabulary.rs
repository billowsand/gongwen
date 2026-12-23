//! 随文词库只取实际启用的表单字段及其上级链。
use crate::models::{DraftInput, VocabularyEntry};
use crate::units::{UnitDisplay, identity};
use std::collections::HashSet;
use std::path::Path;

pub(crate) const FILE_SUFFIX: &str = "-引用词库.xlsx";

pub(crate) fn referenced_entries(
    input: &DraftInput,
    display: &UnitDisplay<'_>,
    with_transmit: bool,
) -> Vec<VocabularyEntry> {
    let entries = display.entries();
    let mut selected = HashSet::new();
    for (key, category, _) in identity::active_keys(input, with_transmit) {
        if !key.starts_with("@unit:") && !key.starts_with("@person:") {
            continue;
        }
        let mut current = identity::resolve(entries, category, &key);
        while let Some(entry) = current {
            if !selected.insert(entry.key()) {
                break;
            }
            current = identity::parent(entries, entry);
        }
    }
    entries
        .iter()
        .filter(|entry| selected.contains(&entry.key()))
        .cloned()
        .collect()
}

pub(crate) fn workbook(entries: &[VocabularyEntry]) -> anyhow::Result<Option<Vec<u8>>> {
    if entries.is_empty() {
        return Ok(None);
    }
    // 归属的兼容列用本工作簿实际携带的单位编码，避免活稿补齐上级时带入旧编码。
    let mut entries = entries.to_vec();
    crate::units::identity::restore_owners(&mut entries);
    let validation = crate::vocabulary_xlsx::validate(&entries, &[]);
    anyhow::ensure!(
        validation.conflicts.is_empty(),
        "随附引用词库有 {} 项单位或人员数据冲突，无法生成可回导的 Excel",
        validation.conflicts.len()
    );
    let codes = crate::vocabulary_xlsx::unit_codes(&entries);
    crate::vocabulary_xlsx::xlsx_bytes(&entries, &codes).map(Some)
}

/// 纯渲染器辅助：虚拟捕获目录下写虚拟文件，非捕获时写原始 xlsx 字节（最终落盘加密由会话负责）。
pub(crate) fn write_workbook(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if mdx::memory_files::output_is_captured() {
        mdx::memory_files::write_output(path, bytes)?;
    } else {
        crate::storage::atomic_write(path, |file| {
            std::io::Write::write_all(file, bytes)?;
            Ok(())
        })?;
    }
    Ok(())
}
