//! 刻录介质原语：只负责把经统一导出会话许可并封装好的批次写入已认证 IS903 或实体光盘。
//! 选择窗口与密码/明文门禁在 `crate::app::export_flow`（统一导出会话）中实现。

use std::sync::mpsc::{self, Receiver};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use crate::vault::KeyHandle;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Medium {
    Is903(crate::is903_writer::Target),
    Optical(crate::optical_burn::Drive),
}

pub(crate) struct BurnReport {
    pub(crate) file_count: usize,
    pub(crate) renamed: Vec<(String, String)>,
}

impl BurnReport {
    pub(crate) fn renamed_note(&self) -> String {
        if self.renamed.is_empty() {
            return String::new();
        }
        let pairs = self
            .renamed
            .iter()
            .map(|(original, written)| format!("{original} → {written}"))
            .collect::<Vec<_>>()
            .join("、");
        format!("；自动重命名：{pairs}")
    }
}

impl Medium {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Is903(target) => format!("IS903 虚拟光盘 · {} · {}", target.serial, target.disk),
            Self::Optical(drive) => format!("实体光盘 · {}", drive.label()),
        }
    }

    fn capacity_limit(&self) -> (u64, &'static str) {
        match self {
            Self::Is903(_) => (crate::is903_writer::MAX_IMAGE_BYTES as u64, "IS903 镜像"),
            Self::Optical(_) => (crate::optical_image::MAX_IMAGE_BYTES as u64, "光盘镜像"),
        }
    }

    /// 介质镜像容量预检（不碰硬件）：按 ISO9660 2048 字节扇区占用估算体积，
    /// 避免超限文件先被 `build_merged` 全量拼进内存或写盘到一半才失败。
    pub(crate) fn ensure_capacity(
        &self,
        batch: &crate::export::pipeline::seal::SealedBatch,
    ) -> Result<()> {
        let (limit, label) = self.capacity_limit();
        let items: Vec<(u64, bool)> = batch
            .file_entries()
            .iter()
            .map(|(name, bytes)| (bytes.len() as u64, name.contains('/')))
            .collect();
        check_iso_capacity(items.into_iter(), limit, label)
    }

    /// 加密封装前的容量预检（fail-fast）：只对尺寸可预知的条目在 `seal_batch` 前拦截超限——
    /// `Plaintext`（字节精确）与 `NativeFile` 下不做压缩的原生加密格式（`.pdf` / `.docx` / `.xlsx` /
    /// `.wps`，按 +1% + 32 KiB 保守上界估算）。`Archive7z` 以及在 `NativeFile` 下会转 7z 压缩的
    /// 扩展名（`.ofd`/`.md`/`.txt`/`.zip`）因压缩率不可预知跳过预估算，仍由封装后的
    /// `ensure_capacity` 做权威终检，不误杀高压缩率内容。
    pub(crate) fn precheck_entries_capacity(
        &self,
        entries: &[(String, Vec<u8>)],
        mode: crate::export::pipeline::seal::SealMode,
    ) -> Result<()> {
        let (limit, label) = self.capacity_limit();
        let items = precheck_items(entries, mode);
        check_iso_capacity(items.into_iter(), limit, label)
    }

    /// 介质刻录唯一入口：只接受经 `seal_batch` 校验封装（或持 `PlaintextPermit`）的批次。
    /// 裸字节列表无法直接刻录，杜绝绕过明文风险确认直烧明文的旁路。
    pub(crate) fn burn_sealed(
        &self,
        key: &KeyHandle,
        batch: crate::export::pipeline::seal::SealedBatch,
    ) -> Result<BurnReport> {
        require_workspace(key)?;
        // 明文批次在此消费许可并核对介质目标（本机明文许可不能拿来刻录）。
        batch.consume_sink_permit(true)?;
        self.ensure_capacity(&batch)?;
        // 介质根目录按纯文件名平铺，不带本机文稿子目录层级。
        let mut files = std::collections::BTreeMap::new();
        for (rel, bytes) in batch.into_files() {
            let name = std::path::Path::new(&rel)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(rel);
            ensure!(!files.contains_key(&name), "刻录文件同名冲突：{name}");
            files.insert(name, bytes);
        }
        let authorize = || require_workspace(key);
        authorize()?;
        match self {
            Self::Is903(target) => {
                let built = crate::optical_image::build_merged(Default::default(), files)?;
                crate::is903_writer::write_iso(target, &built.image, || {
                    authorize()?;
                    super::export_devices::require_approved(key, target)
                })?;
                Ok(BurnReport {
                    file_count: built.file_count,
                    renamed: built
                        .renamed
                        .into_iter()
                        .map(|item| (item.original, item.written))
                        .collect(),
                })
            }
            Self::Optical(drive) => {
                let report = crate::optical_burn::append_files(drive, files, authorize)?;
                Ok(BurnReport {
                    file_count: report.file_count,
                    renamed: report.renamed,
                })
            }
        }
    }
}

/// 挑出尺寸可预知、适合加密前预检的条目并估算大小；不可预知的条目跳过（由封装后终检兜底）。
fn precheck_items(
    entries: &[(String, Vec<u8>)],
    mode: crate::export::pipeline::seal::SealMode,
) -> Vec<(u64, bool)> {
    use crate::export::pipeline::seal::SealMode;
    entries
        .iter()
        .filter_map(|(name, bytes)| {
            let raw = bytes.len() as u64;
            let estimated = match mode {
                SealMode::Plaintext => Some(raw),
                SealMode::Archive7z => None,
                SealMode::NativeFile => {
                    let ext = std::path::Path::new(name)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if matches!(ext.as_str(), "pdf" | "docx" | "xlsx" | "wps") {
                        Some(raw.saturating_add(raw / 100).saturating_add(32 * 1024))
                    } else {
                        None
                    }
                }
            };
            estimated.map(|size| (size, name.contains('/')))
        })
        .collect()
}

/// `(字节数, 是否带子目录)` 列表按 ISO9660 扇区估算镜像体积并检查上限。
fn check_iso_capacity(
    items: impl Iterator<Item = (u64, bool)>,
    limit: u64,
    label: &str,
) -> Result<()> {
    const BLOCK: u64 = 2048;
    let mut estimated = BLOCK * 80;
    for (size, nested) in items {
        estimated = estimated.saturating_add(size.div_ceil(BLOCK) * BLOCK + BLOCK * 2);
        if nested {
            estimated = estimated.saturating_add(BLOCK);
        }
    }
    ensure!(
        estimated <= limit,
        "导出内容镜像约 {} MiB，超过 {}上限（{} MiB），未开始刻录",
        estimated / (1024 * 1024),
        label,
        limit / (1024 * 1024)
    );
    Ok(())
}

pub(crate) fn require_workspace(key: &KeyHandle) -> Result<()> {
    ensure!(!crate::storage::writes_blocked(), "工作区正在锁定或切换");
    let current = crate::vault::key_handle().context("工作区已锁定")?;
    ensure!(current.same_unlock(key), "工作区已变化");
    Ok(())
}

#[derive(Default)]
pub(crate) struct MediaScan {
    pub(crate) devices: Vec<Medium>,
    pub(crate) notices: Vec<String>,
}

pub(crate) fn start_scan(ctx: &egui::Context, key: Option<KeyHandle>) -> Receiver<MediaScan> {
    let ctx = ctx.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut scan = MediaScan::default();
        match key
            .as_ref()
            .context("工作区已锁定")
            .and_then(super::export_devices::approved_targets)
        {
            Ok(targets) if targets.is_empty() => scan
                .notices
                .push("未检测到已认证的 IS903。请在「设置 → 导出」认证设备。".into()),
            Ok(targets) => scan.devices.extend(targets.into_iter().map(Medium::Is903)),
            Err(error) => scan.notices.push(format!("IS903：{error:#}")),
        }
        match crate::optical_burn::scan() {
            Ok(drives) if drives.is_empty() => scan
                .notices
                .push("未检测到可刻录的空白或可追加光盘。".into()),
            Ok(drives) => scan.devices.extend(drives.into_iter().map(Medium::Optical)),
            Err(error) => scan.notices.push(format!("实体光盘：{error:#}")),
        }
        let _ = sender.send(scan);
        ctx.request_repaint();
    });
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_capacity_precheck_limits_is903_and_optical() {
        let is903_limit = crate::is903_writer::MAX_IMAGE_BYTES as u64;
        let optical_limit = crate::optical_image::MAX_IMAGE_BYTES as u64;
        assert_eq!(is903_limit, 256 * 1024 * 1024);
        assert_eq!(optical_limit, 512 * 1024 * 1024);

        // 200 MiB 在两种介质内都通过。
        assert!(
            check_iso_capacity(
                [(200 * 1024 * 1024u64, false)].into_iter(),
                is903_limit,
                "IS903"
            )
            .is_ok()
        );
        // 260 MiB 超 IS903 256 MiB：报错且文案明确「未开始刻录」，不超 512 MiB 光盘。
        let err = check_iso_capacity(
            [(260 * 1024 * 1024u64, false)].into_iter(),
            is903_limit,
            "IS903",
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("未开始刻录"), "{err}");
        assert!(err.contains("256"), "{err}");
        assert!(
            check_iso_capacity(
                [(260 * 1024 * 1024u64, false)].into_iter(),
                optical_limit,
                "光盘"
            )
            .is_ok()
        );
        // 520 MiB 超光盘 512 MiB。
        assert!(
            check_iso_capacity(
                [(520 * 1024 * 1024u64, true)].into_iter(),
                optical_limit,
                "光盘"
            )
            .is_err()
        );
    }

    #[test]
    fn precheck_before_sealing_is_exact_for_plaintext_and_skips_compressible_7z() {
        use crate::export::pipeline::seal::SealMode;
        let limit = crate::is903_writer::MAX_IMAGE_BYTES as u64;
        // 260 MiB 超 IS903 256 MiB：明文与 PDF NativeFile 预检均直接拒绝。
        let big = vec![("目录/正文.pdf".to_owned(), vec![0u8; 260 * 1024 * 1024])];
        assert!(
            check_iso_capacity(
                precheck_items(&big, SealMode::Plaintext).into_iter(),
                limit,
                "IS903"
            )
            .is_err()
        );
        assert!(
            check_iso_capacity(
                precheck_items(&big, SealMode::NativeFile).into_iter(),
                limit,
                "IS903"
            )
            .is_err()
        );

        // 260 MiB 可压缩文本或 .ofd/.zip 在 NativeFile 下转 7z，预检不误杀（跳过预估算）；
        // Archive7z 模式同样跳过预估算。
        let compressible_md = vec![("正文.md".to_owned(), vec![0u8; 260 * 1024 * 1024])];
        assert!(precheck_items(&compressible_md, SealMode::NativeFile).is_empty());
        assert!(precheck_items(&compressible_md, SealMode::Archive7z).is_empty());

        // 30 MiB 小文件 NativeFile 估算后仍远低于上限，正常通过。
        let ok_items = precheck_items(
            &[("a.pdf".into(), vec![0u8; 30 * 1024 * 1024])],
            SealMode::NativeFile,
        );
        assert!(check_iso_capacity(ok_items.into_iter(), limit, "IS903").is_ok());
    }
}
