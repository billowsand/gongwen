//! 数据光盘刻录。镜像始终由调用方从内存供给。
use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use zeroize::Zeroizing;

const SECTOR_SIZE: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiscState {
    Blank,
    Appendable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Drive {
    id: String,
    label: String,
    connection: u64,
    media: Media,
    sectors: u64,
    state: DiscState,
    /// 下一会话在盘上的起始 LBA；多会话 ISO 的目录项写绝对地址。
    next_lba: u64,
}

impl Drive {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn next_lba(&self) -> u64 {
        self.next_lba
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Media {
    CdR,
    DvdR,
    DvdPlusR,
}

impl Media {
    fn label(self) -> &'static str {
        match self {
            Self::CdR => "CD-R",
            Self::DvdR => "DVD-R",
            Self::DvdPlusR => "DVD+R",
        }
    }
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

pub(crate) fn scan() -> Result<Vec<Drive>> {
    platform::scan()
}

/// 读取系统挂载卷根目录里的已有文件（目前供 Windows 挂载卷读取使用）。
#[cfg(windows)]
pub(super) fn read_directory_files(
    root: &std::path::Path,
) -> Result<BTreeMap<String, Zeroizing<Vec<u8>>>> {
    use anyhow::{Context, bail};
    use std::collections::BTreeSet;
    use std::io::Read;

    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut total = 0usize;
    for entry in std::fs::read_dir(root).context("无法读取光盘已有文件列表")? {
        let entry = entry.context("无法读取光盘目录项")?;
        let file_type = entry.file_type().context("无法读取光盘文件类型")?;
        if file_type.is_dir() {
            bail!("光盘已有数据包含目录结构，暂不支持追加写入，请使用空白光盘");
        }
        ensure!(
            file_type.is_file(),
            "光盘已有文件类型不受支持，请使用空白光盘"
        );
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("光盘已有文件名编码不受支持"))?;
        ensure!(
            !name.is_empty() && !name.contains('/') && !name.contains('\\'),
            "光盘已有文件名无效"
        );
        ensure!(
            seen.insert(name.to_uppercase()),
            "光盘已有文件名在忽略大小写后冲突，请使用空白光盘"
        );
        ensure!(
            files.len() < crate::optical_image::MAX_FILES,
            "光盘已有文件数超过上限，暂不支持追加写入"
        );
        let metadata = entry.metadata().context("无法读取光盘已有文件信息")?;
        let len = usize::try_from(metadata.len()).context("光盘已有文件过大")?;
        total = total.checked_add(len).context("光盘已有文件总大小超限")?;
        ensure!(
            total <= crate::optical_image::MAX_IMAGE_BYTES,
            "光盘已有文件超过上限，暂不支持追加写入，请使用空白光盘"
        );
        let mut data = Zeroizing::new(Vec::new());
        data.try_reserve_exact(len)
            .context("无法为读取光盘文件分配内存")?;
        let mut file = std::fs::File::open(entry.path()).context("无法打开光盘已有文件")?;
        let mut buffer = [0u8; 64 * 1024];
        let mut remaining = len;
        while remaining > 0 {
            let want = remaining.min(buffer.len());
            let read = file
                .read(&mut buffer[..want])
                .context("读取光盘已有文件失败")?;
            ensure!(read > 0, "光盘已有文件提前结束");
            data.extend_from_slice(&buffer[..read]);
            remaining -= read;
        }
        files.insert(name, data);
    }
    ensure!(!files.is_empty(), "光盘已有会话为空");
    Ok(files)
}

/// 读取可追加光盘最后一会话里的文件。空白盘返回空集合。
pub(crate) fn read_existing(target: &Drive) -> Result<BTreeMap<String, Zeroizing<Vec<u8>>>> {
    match target.state {
        DiscState::Blank => Ok(BTreeMap::new()),
        DiscState::Appendable => platform::read_existing(target),
    }
}

/// 追加（或首次写入并保留追加能力）完整的新会话镜像。
pub(crate) fn burn(target: &Drive, iso: &[u8], authorize: impl Fn() -> Result<()>) -> Result<()> {
    ensure!(
        iso.len() >= 17 * SECTOR_SIZE && iso.len().is_multiple_of(SECTOR_SIZE),
        "光盘镜像的长度不符合数据光盘扇区要求"
    );
    ensure!(
        (iso.len() / SECTOR_SIZE) as u64 <= target.sectors,
        "光盘剩余容量不足"
    );
    // A short ISO is legal, but some CD recorders require at least 300 data
    // sectors per track. Zeros following the ISO volume do not change its files.
    const MIN_CD_TRACK_BYTES: usize = 300 * SECTOR_SIZE;
    if target.media != Media::CdR || iso.len() >= MIN_CD_TRACK_BYTES {
        return platform::burn(target, iso, &authorize);
    }
    ensure!(target.sectors >= 300, "光盘剩余容量不足");
    let mut track = Zeroizing::new(vec![0; MIN_CD_TRACK_BYTES]);
    track[..iso.len()].copy_from_slice(iso);
    platform::burn(target, &track, &authorize)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::optical_image::{build_merged, build_merged_at};

    #[test]
    #[ignore = "需要真实刻录机与空白 CD-R/DVD-R/DVD+R；会写入两份测试数据"]
    fn real_drive_incremental_roundtrip() {
        let first = scan()
            .expect("扫描刻录机")
            .into_iter()
            .find(|drive| drive.state == DiscState::Blank)
            .expect("需要插入空白一次写入光盘");
        let first_image = build_merged(
            BTreeMap::new(),
            BTreeMap::from([("测试一.txt".into(), b"first session".to_vec())]),
        )
        .unwrap();
        burn(&first, &first_image.image, || Ok(())).unwrap();

        let second = scan()
            .expect("重新扫描刻录机")
            .into_iter()
            .find(|drive| drive.id == first.id)
            .expect("重扫后找不到刻录机");
        assert_eq!(second.state, DiscState::Appendable);
        assert!(second.next_lba > 0);
        let existing = read_existing(&second).unwrap();
        assert_eq!(&existing["测试一.txt"][..], b"first session");
        let second_image = build_merged_at(
            second.next_lba,
            existing,
            BTreeMap::from([
                ("测试一.txt".into(), b"second session".to_vec()),
                ("测试二.txt".into(), "第二会话".as_bytes().to_vec()),
            ]),
        )
        .unwrap();
        assert_eq!(second_image.renamed.len(), 1);
        assert_eq!(second_image.renamed[0].written, "测试一 (2).txt");
        burn(&second, &second_image.image, || Ok(())).unwrap();

        let third = scan()
            .expect("再次扫描刻录机")
            .into_iter()
            .find(|drive| drive.id == first.id)
            .expect("再次扫描后找不到刻录机");
        assert_eq!(third.state, DiscState::Appendable);
        let files = read_existing(&third).unwrap();
        assert_eq!(&files["测试一.txt"][..], b"first session");
        assert_eq!(&files["测试一 (2).txt"][..], b"second session");
        assert_eq!(&files["测试二.txt"][..], "第二会话".as_bytes());
    }
}
