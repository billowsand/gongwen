//! 数据光盘刻录。镜像始终由调用方从内存供给。
use std::collections::BTreeMap;
#[cfg(any(windows, test))]
use std::collections::BTreeSet;

use anyhow::{Context, Result, bail, ensure};
use zeroize::Zeroizing;

use crate::optical_image::SectorSource;

const SECTOR_SIZE: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiscState {
    Blank,
    Appendable,
}

/// 可追加光盘最后一会话的文件系统类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiscFormat {
    Iso9660Joliet,
    Udf,
}

impl DiscFormat {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Iso9660Joliet => "ISO 9660 / Joliet",
            Self::Udf => "UDF",
        }
    }
}

/// 一次追加写入的结果，供交付记录与界面状态显示。
#[derive(Debug, Clone)]
pub(crate) struct BurnOutcome {
    pub(crate) file_count: usize,
    pub(crate) renamed: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Drive {
    id: String,
    label: String,
    connection: u64,
    media: Media,
    sectors: u64,
    state: DiscState,
    /// 空白盘为 None；已有数据时为最后一会话检测到的文件系统。
    format: Option<DiscFormat>,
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

    #[cfg(all(test, windows))]
    pub(crate) fn format(&self) -> Option<DiscFormat> {
        self.format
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

/// 从最后一会话的卷描述符判断文件系统类型。一次性写入介质一次只服务一种格式；
/// 同时出现 UDF 与 ISO 9660 的桥接盘按 UDF 处理，避免追加 ISO 会话后 Windows 仍挂载 UDF。
pub(crate) fn detect_format(source: &mut dyn SectorSource, session_lba: u64) -> Result<DiscFormat> {
    let mut sector = [0u8; SECTOR_SIZE];
    let mut udf = false;
    let mut iso = false;
    for offset in 16u64..=31 {
        let lba = session_lba.checked_add(offset).context("光盘地址溢出")?;
        source
            .read(lba, &mut sector)
            .context("无法读取光盘卷描述符")?;
        let id = &sector[1..6];
        if id == b"BEA01" || id == b"NSR02" || id == b"NSR03" {
            udf = true;
        }
        if matches!(sector[0], 1 | 2) && id == b"CD001" {
            iso = true;
        }
    }
    if udf {
        Ok(DiscFormat::Udf)
    } else if iso {
        Ok(DiscFormat::Iso9660Joliet)
    } else {
        bail!("光盘已有数据既不是 ISO 9660 / Joliet 也不是 UDF，暂不支持追加写入，请使用空白光盘")
    }
}

/// 读取可追加光盘最后一会话里的文件。空白盘返回空集合。
pub(crate) fn read_existing(target: &Drive) -> Result<BTreeMap<String, Zeroizing<Vec<u8>>>> {
    match target.state {
        DiscState::Blank => Ok(BTreeMap::new()),
        DiscState::Appendable => match target.format {
            Some(DiscFormat::Udf) => platform::read_existing_udf(target),
            _ => platform::read_existing(target),
        },
    }
}

/// 根据最后一会话的文件系统类型选择追加方式：ISO 9660 / Joliet 重建镜像，
/// UDF 交给平台导入已有会话后增量写入。
pub(crate) fn append_files(
    target: &Drive,
    files: BTreeMap<String, Vec<u8>>,
    authorize: impl Fn() -> Result<()>,
) -> Result<BurnOutcome> {
    match target.format {
        Some(DiscFormat::Udf) => platform::append_udf(target, files, &authorize),
        _ => {
            let existing = read_existing(target)?;
            let built = crate::optical_image::build_merged_at(target.next_lba(), existing, files)?;
            burn(target, &built.image, authorize)?;
            Ok(BurnOutcome {
                file_count: built.file_count,
                renamed: built
                    .renamed
                    .into_iter()
                    .map(|item| (item.original, item.written))
                    .collect(),
            })
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) type NamePlan = (Vec<(String, String)>, Vec<(String, String)>);

/// 为 UDF 追加规划新文件名：旧文件原样保留，新文件在忽略大小写冲突时自动改名为
/// `主名 (2).扩展名`，结果按原有顺序返回 (原文件名, 实际写入名) 与改名清单。
#[cfg(any(windows, test))]
pub(crate) fn udf_name_plan(
    existing: &[String],
    incoming: &BTreeMap<String, Vec<u8>>,
) -> Result<NamePlan> {
    let mut seen = BTreeSet::new();
    for name in existing {
        ensure!(!name.is_empty(), "光盘已有文件名无效，请使用空白光盘");
        ensure!(
            seen.insert(name.to_uppercase()),
            "光盘已有文件名在忽略大小写后冲突，请使用空白光盘"
        );
    }
    let mut written = Vec::with_capacity(incoming.len());
    let mut renamed = Vec::new();
    for name in incoming.keys() {
        let base = crate::optical_image::joliet_name(name)?;
        let mut target = base.clone();
        let mut counter = 2u32;
        while seen.contains(&target.to_uppercase()) {
            target = crate::optical_image::renamed_joliet_name(&base, counter)?;
            counter = counter
                .checked_add(1)
                .context("光盘同名文件过多，无法自动重命名")?;
            ensure!(counter < 100_000, "光盘同名文件过多，无法自动重命名");
        }
        if target != *name {
            renamed.push((name.clone(), target.clone()));
        }
        seen.insert(target.to_uppercase());
        written.push((name.clone(), target));
    }
    Ok((written, renamed))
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
mod real_drive_tests {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optical_image::{SectorSource, build_merged};

    struct SliceSource<'a>(&'a [u8]);

    impl SectorSource for SliceSource<'_> {
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<()> {
            let start = usize::try_from(lba).context("LBA 溢出")? * SECTOR_SIZE;
            let end = start.checked_add(buf.len()).context("LBA 溢出")?;
            ensure!(end <= self.0.len(), "读取超出镜像");
            buf.copy_from_slice(&self.0[start..end]);
            Ok(())
        }
    }

    #[test]
    fn detects_iso_and_rejects_unknown_session() {
        let image = build_merged(
            BTreeMap::new(),
            BTreeMap::from([("a.txt".into(), b"hello".to_vec())]),
        )
        .unwrap();
        let mut source = SliceSource(&image.image);
        assert_eq!(
            detect_format(&mut source, 0).unwrap(),
            DiscFormat::Iso9660Joliet
        );
        let empty = vec![0u8; 64 * SECTOR_SIZE];
        let mut source = SliceSource(&empty);
        assert!(detect_format(&mut source, 0).is_err());
    }

    #[test]
    fn udf_name_plan_preserves_old_names_and_renames_collisions() {
        let existing = vec!["报告.pdf".to_string(), "报告 (2).pdf".to_string()];
        let incoming = BTreeMap::from([
            ("报告.pdf".into(), b"new".to_vec()),
            ("通知.txt".into(), b"notice".to_vec()),
        ]);
        let (written, renamed) = udf_name_plan(&existing, &incoming).unwrap();
        assert_eq!(
            written,
            vec![
                ("报告.pdf".to_string(), "报告 (3).pdf".to_string()),
                ("通知.txt".to_string(), "通知.txt".to_string()),
            ]
        );
        assert_eq!(
            renamed,
            vec![("报告.pdf".to_string(), "报告 (3).pdf".to_string())]
        );
        assert!(udf_name_plan(&["A.txt".into(), "a.txt".into()], &incoming).is_err());
    }
}
