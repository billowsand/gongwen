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

    /// 介质刻录唯一入口：只接受经 `seal_batch` 校验封装（或持 `PlaintextPermit`）的批次。
    /// 裸字节列表无法直接刻录，杜绝绕过明文风险确认直烧明文的旁路。
    pub(crate) fn burn_sealed(
        &self,
        key: &KeyHandle,
        batch: crate::export::pipeline::seal::SealedBatch,
    ) -> Result<BurnReport> {
        require_workspace(key)?;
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
