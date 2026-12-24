//! 本地落盘 Sink：只接收 `SealedBatch`（已由 `seal_batch` 校验许可并封装），
//! 单个文件用同目录临时文件原子改名，多文件按相对路径写入目标目录。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::seal::SealedBatch;

pub(crate) enum LocalTarget {
    /// 单文件保存框返回的精确路径。
    SingleFile(PathBuf),
    /// 多文件（或用户选了目录）落盘目录；条目名中的相对子路径会被保留。
    Directory(PathBuf),
}

pub(crate) struct LocalWriteResult {
    pub(crate) files: Vec<PathBuf>,
    /// `(原始逻辑完整路径, 实际写出路径)` 列表，供清单与旧明文清理使用。
    pub(crate) mapping: Vec<(PathBuf, PathBuf)>,
}

pub(crate) fn write_local(batch: SealedBatch, target: LocalTarget) -> Result<LocalWriteResult> {
    ensure!(batch.len() > 0, "导出批次为空");
    // 整批交付前消费一次明文许可（多文件共用同一次确认），后续逐文件由
    // `PlaintextGrant::write` 继续做槽位与锁定核对；锁定中会在写出前失败。
    batch.consume_sink_permit(false)?;
    let (files, permit, origins) = batch.into_sink_parts();
    match target {
        LocalTarget::SingleFile(path) => {
            ensure!(files.len() == 1, "当前导出有多份文件，请改用选择目录方式");
            let (entry_name, bytes) = files.into_iter().next().expect("len==1 已断言");
            let path = align_single_path(&path, &entry_name);
            write_one(&path, &bytes, permit.as_ref())?;
            let logical = origins
                .get(&entry_name)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(&entry_name));
            Ok(LocalWriteResult {
                files: vec![path.clone()],
                mapping: vec![(logical, path)],
            })
        }
        LocalTarget::Directory(dir) => {
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("无法创建输出目录 {}", dir.display()))?;
            let mut written = Vec::new();
            let mut mapping = Vec::new();
            let mut seen_folded = std::collections::HashSet::new();
            for (rel_name, bytes) in files {
                let rel = safe_rel_path(&rel_name)?;
                let folded = rel.to_string_lossy().replace('\\', "/").to_lowercase();
                ensure!(
                    seen_folded.insert(folded),
                    "导出文件名重复或仅大小写不同（在部分文件系统上会互相覆盖）：{rel_name}"
                );
                let path = dir.join(&rel);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                write_one(&path, &bytes, permit.as_ref())?;
                let logical_rel = origins
                    .get(&rel_name)
                    .map(String::as_str)
                    .unwrap_or(&rel_name);
                mapping.push((dir.join(safe_rel_path(logical_rel)?), path.clone()));
                written.push(path);
            }
            Ok(LocalWriteResult {
                files: written,
                mapping,
            })
        }
    }
}

fn write_one(
    path: &Path,
    bytes: &[u8],
    permit: Option<&crate::export::pipeline::policy::PlaintextPermit>,
) -> Result<()> {
    if let Some(permit) = permit {
        // 许可已在 write_local 入口按批次消费；逐文件仍走 PlaintextGrant 自带的槽位、解锁身份与锁定检查。
        permit.grant().write(path, bytes)?;
        return Ok(());
    }
    crate::storage::atomic_write(path, |file| {
        std::io::Write::write_all(file, bytes)?;
        Ok(())
    })?;
    Ok(())
}

fn align_single_path(chosen: &Path, entry_name: &str) -> PathBuf {
    if entry_name.ends_with(".ofd.7z") {
        if chosen
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".ofd.7z")
        {
            return chosen.to_path_buf();
        }
        if chosen
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ofd"))
        {
            return chosen.with_extension("ofd.7z");
        }
    }
    let want_ext = std::path::Path::new(entry_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    if want_ext.is_empty()
        || chosen
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(want_ext))
    {
        chosen.to_path_buf()
    } else {
        chosen.with_extension(want_ext)
    }
}

fn safe_rel_path(name: &str) -> Result<PathBuf> {
    let path = Path::new(name);
    ensure!(
        !name.contains('\\')
            && !path.is_absolute()
            && path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_))),
        "导出文件名包含不合法路径：{name}"
    );
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::pipeline::policy::{PlaintextPermit, RiskFlags};
    use crate::export::pipeline::seal::{SealMode, seal_batch};

    #[test]
    fn directory_write_rejects_names_differing_only_by_case() {
        crate::storage::set_writes_blocked(false);
        let entries = vec![
            ("Note.txt".to_owned(), b"one".to_vec()),
            ("note.txt".to_owned(), b"two".to_vec()),
        ];
        let permit = PlaintextPermit::issue(RiskFlags::PLAINTEXT_FILE, false).unwrap();
        let batch = seal_batch(
            entries,
            SealMode::Plaintext,
            "测试",
            None,
            Some(permit),
            false,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let err = write_local(batch, LocalTarget::Directory(dir.path().to_path_buf()))
            .err()
            .expect("仅大小写不同的文件名应被拒绝")
            .to_string();
        assert!(err.contains("大小写"), "{err}");
    }

    #[test]
    fn plaintext_permit_target_and_consumption_are_enforced_at_sink() {
        crate::storage::set_writes_blocked(false);
        // 本机许可不能封装介质目标，也不能在消费后二次使用。
        let permit = PlaintextPermit::issue(RiskFlags::PLAINTEXT_FILE, false).unwrap();
        assert!(
            seal_batch(
                vec![("a.txt".to_owned(), b"1".to_vec())],
                SealMode::Plaintext,
                "测试",
                None,
                Some(permit),
                true,
            )
            .is_err()
        );

        let permit = PlaintextPermit::issue(RiskFlags::PLAINTEXT_FILE, false).unwrap();
        let batch = seal_batch(
            vec![
                ("a.txt".to_owned(), b"1".to_vec()),
                ("b.txt".to_owned(), b"2".to_vec()),
            ],
            SealMode::Plaintext,
            "测试",
            None,
            Some(permit),
            false,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let written = write_local(batch, LocalTarget::Directory(dir.path().to_path_buf())).unwrap();
        assert_eq!(written.files.len(), 2, "同一次确认应允许同批多文件写出");

        // PublicStatic 批次无许可走原子写且 is_encrypted 为 false，不能拿去做介质批次语义。
        let public_batch = super::super::seal::seal_public_static_batch(
            vec![("SKILL.md".to_owned(), b"public".to_vec())],
            crate::export::pipeline::policy::Sensitivity::PublicStatic,
        )
        .unwrap();
        assert!(!public_batch.is_encrypted());
        public_batch.consume_sink_permit(true).unwrap_err();
        let public_dir = tempfile::tempdir().unwrap();
        let target = public_dir.path().join("out.md");
        let public_batch = super::super::seal::seal_public_static_batch(
            vec![("SKILL.md".to_owned(), b"public".to_vec())],
            crate::export::pipeline::policy::Sensitivity::PublicStatic,
        )
        .unwrap();
        write_local(public_batch, LocalTarget::SingleFile(target.clone())).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"public");
    }
}
