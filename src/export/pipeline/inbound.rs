//! 导入侧容器识别与有界内存读取：让本软件导出的加密包可以直接回导，无需用户手工解压。
//!
//! 只输出内存字节，不写临时文件；所有条目先做路径、数量与解压体积预算检查再读取。

use std::collections::BTreeMap;
use std::io::Cursor;

use anyhow::{Context, Result, ensure};
use sevenz_rust2::{ArchiveReader, Password};
use zeroize::Zeroizing;

use super::archive7z::SEVEN_Z_MAGIC;

/// 7z 打开文件头或读取条目解密失败（密码错误，或加密数据损坏）的结构化标记。
/// 导入侧据此区分「该请用户重输密码」与「密码正确但包内没有所需内容」。
#[derive(Debug)]
pub(crate) struct ArchivePasswordError;

impl std::fmt::Display for ArchivePasswordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("压缩包密码错误或文件损坏")
    }
}

impl std::error::Error for ArchivePasswordError {}

fn password_err(detail: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(ArchivePasswordError).context(detail.into())
}

/// 判断解密/解包错误是否属于密码类错误（含原生加密 Office 密码不符）。
pub(crate) fn is_password_error(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.is::<ArchivePasswordError>()
            || cause.is::<crate::export::protection::office::OfficePasswordError>()
    })
}

/// Unix 符号链接在 7z windows_attributes 里的形态：0x8000 标记 + 高 16 位 st_mode。
fn is_symlink_entry(entry: &sevenz_rust2::ArchiveEntry) -> bool {
    if !entry.has_windows_attributes {
        return false;
    }
    let attr = entry.windows_attributes();
    attr & 0x8000 != 0 && ((attr >> 16) & 0o170000) == 0o120000
}
use crate::export::protection::office::{COMPOUND_MAGIC, decrypt as decrypt_office};

#[derive(Debug, Clone, Copy)]
pub(crate) struct InboundLimits {
    pub max_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for InboundLimits {
    fn default() -> Self {
        Self {
            max_entries: 512,
            max_entry_bytes: 32 * 1024 * 1024,
            max_total_bytes: 64 * 1024 * 1024,
        }
    }
}

pub(crate) fn is_7z(bytes: &[u8]) -> bool {
    bytes.starts_with(SEVEN_Z_MAGIC)
}

pub(crate) fn is_office_encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(&COMPOUND_MAGIC)
}

fn valid_rel_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', '\0'])
        && !std::path::Path::new(name).is_absolute()
        && std::path::Path::new(name)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

/// 在内存中读取 7z（加密或未加密），按有界预算取出全部普通文件条目。
pub(crate) fn read_7z_entries(
    bytes: &[u8],
    password: &str,
    limits: &InboundLimits,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut reader = ArchiveReader::new_with_memory_limit(
        Cursor::new(bytes.to_vec()),
        Password::from(password),
        64 * 1024,
    )
    .map_err(|error| password_err(format!("压缩包密码错误或文件损坏（{error:#}）")))?;
    reader.set_thread_count(1);
    // 目录与 anti（删除标记）条目本身不承载导入内容：跳过而不是整包拒绝，
    // 兼容第三方 7-Zip 打包时自动写入的目录项。
    let file_entries: Vec<_> = reader
        .archive()
        .files
        .iter()
        .filter(|entry| !entry.is_directory() && !entry.is_anti_item())
        .collect();
    ensure!(
        file_entries.len() <= limits.max_entries,
        "压缩包条目过多（上限 {}）",
        limits.max_entries
    );
    let mut names = BTreeMap::new();
    let mut total = 0u64;
    for entry in file_entries {
        ensure!(
            !is_symlink_entry(entry),
            "压缩包包含符号链接条目，拒绝导入：{}",
            entry.name()
        );
        ensure!(
            valid_rel_name(entry.name()),
            "压缩包内文件路径不合法：{}",
            entry.name()
        );
        ensure!(
            entry.size() <= limits.max_entry_bytes,
            "包内文件过大：{}",
            entry.name()
        );
        total = total.checked_add(entry.size()).context("压缩包大小溢出")?;
        ensure!(total <= limits.max_total_bytes, "压缩包解压后超过大小上限");
        ensure!(
            names.insert(entry.name().to_owned(), ()).is_none(),
            "压缩包内文件名重复：{}",
            entry.name()
        );
    }
    let mut out = BTreeMap::new();
    for name in names.keys() {
        // 走到这里 7z 文件头已经用该密码成功解开，密码已确认正确；
        // 条目读取再失败是数据块损坏 / CRC 不符等，不再让人重输密码。
        let content = reader
            .read_file(name)
            .with_context(|| format!("读取压缩包内文件数据失败（{name}）"))?;
        ensure!(
            content.len() as u64 <= limits.max_entry_bytes,
            "包内文件解压后过大：{name}"
        );
        out.insert(name.clone(), content);
    }
    Ok(out)
}

pub(crate) fn decrypt_office_bytes(bytes: &[u8], password: &str) -> Result<Zeroizing<Vec<u8>>> {
    decrypt_office(bytes, password)
}

/// 在 `Xlsx::new` 之前核对 ZIP 条目数与总解压字节预算，防 ZIP 炸弹。
///
/// 外层文件大小应已由调用方用 `file_limits::read_bytes` 卡过，避免中央目录本身过大；
/// 这里用 `by_index_raw` 只读中央目录声明的解压尺寸做累加，不解压任何数据。
pub(crate) fn ensure_zip_entry_budget<R: std::io::Read + std::io::Seek>(
    reader: R,
    max_entries: usize,
    max_total_uncompressed: u64,
) -> Result<()> {
    let mut archive = zip::ZipArchive::new(reader).context("工作簿 ZIP 无效")?;
    ensure!(
        archive.len() <= max_entries,
        "工作簿 ZIP 条目过多（上限 {max_entries} 个）"
    );
    let mut total = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        total = total.saturating_add(entry.size());
        ensure!(
            total <= max_total_uncompressed,
            "工作簿解压后超过 {} MiB 上限",
            max_total_uncompressed / 1024 / 1024
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sevenz_rust2::ArchiveEntry;

    #[test]
    fn sealed_7z_can_be_read_in_memory_with_password_and_zip_never_leaks_on_bad_password() {
        let bytes = super::super::archive7z::encode_archive_memory(
            vec![
                ("校对词表.xlsx".to_owned(), b"PK\x03\x04payload".to_vec()),
                ("notes/说明.txt".to_owned(), "说明".as_bytes().to_vec()),
            ],
            "Jade!River7Cloud",
        )
        .unwrap();
        assert!(is_7z(&bytes));
        assert!(read_7z_entries(&bytes, "wrong", &InboundLimits::default()).is_err());
        let map = read_7z_entries(&bytes, "Jade!River7Cloud", &InboundLimits::default()).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map["notes/说明.txt"], "说明".as_bytes());

        // 路径越界条目由写出侧拦截；读取侧也拒绝手工构造的 ../ 路径（单独单元验证函数）。
        assert!(!valid_rel_name("../x.txt"));
        assert!(valid_rel_name("a/b.txt"));
    }

    #[test]
    fn directory_entries_are_skipped_and_password_errors_tagged_separately() {
        use crate::export::pipeline::archive7z::{finish_writer, init_writer, push_entry};
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter, Password};

        // 目录条目 + 普通文件条目（第三方 7-Zip 打包常见结构）。
        let password = Password::from("Jade!River7Cloud");
        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        init_writer(&mut writer, &password).unwrap();
        writer
            .push_archive_entry::<&[u8]>(ArchiveEntry::new_directory("docs/"), None)
            .unwrap();
        push_entry(
            &mut writer,
            &password,
            "docs/a.txt",
            "正文内容".as_bytes(),
            true,
        )
        .unwrap();
        let bytes = finish_writer(writer, &password).unwrap().into_inner();
        let map = read_7z_entries(&bytes, "Jade!River7Cloud", &InboundLimits::default())
            .expect("含目录条目的 7z 应可正常读取");
        assert_eq!(map.len(), 1);
        assert_eq!(map["docs/a.txt"], "正文内容".as_bytes());

        let err = read_7z_entries(&bytes, "wrong-password", &InboundLimits::default())
            .expect_err("密码错误必须失败");
        assert!(is_password_error(&err), "密码错误应带密码类标记：{err:#}");
    }

    #[test]
    fn traversal_path_is_content_error_not_password_error() {
        // 路径不合法属于内容问题：即便未加密 7z 能解开，也不该重试密码。
        use sevenz_rust2::{ArchiveWriter, Password};
        let password = Password::from("");
        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        crate::export::pipeline::archive7z::init_writer(&mut writer, &password).unwrap();
        // 用标准 writer 写 ../ 名称若被库拒绝则跳过该构造，改测重复条目或大小上限。
        if writer
            .push_archive_entry::<&[u8]>(ArchiveEntry::new_file("../evil.txt"), Some(&b"x"[..]))
            .is_ok()
        {
            let bytes = crate::export::pipeline::archive7z::finish_writer(writer, &password)
                .unwrap()
                .into_inner();
            let err = read_7z_entries(&bytes, "", &InboundLimits::default()).unwrap_err();
            assert!(
                !is_password_error(&err),
                "路径非法不应判为密码错误：{err:#}"
            );
        }
    }

    #[test]
    fn over_limit_entry_is_not_password_error() {
        let bytes = super::super::archive7z::encode_archive_memory(
            vec![("a.txt".to_owned(), b"0123456789abcdef".to_vec())],
            "Jade!River7Cloud",
        )
        .unwrap();
        let limits = InboundLimits {
            max_entry_bytes: 8,
            ..InboundLimits::default()
        };
        let err = read_7z_entries(&bytes, "Jade!River7Cloud", &limits).unwrap_err();
        assert!(!is_password_error(&err), "单条目超限不是密码错：{err:#}");
        let total_limits = InboundLimits {
            max_total_bytes: 10,
            ..InboundLimits::default()
        };
        let err = read_7z_entries(&bytes, "Jade!River7Cloud", &total_limits).unwrap_err();
        assert!(!is_password_error(&err), "总解压超限不是密码错：{err:#}");
    }

    #[test]
    fn corrupt_packed_data_with_valid_header_is_not_password_error() {
        use crate::export::pipeline::archive7z::{finish_writer, init_writer, push_entry};
        use sevenz_rust2::{ArchiveWriter, Password};

        let password = Password::from("Jade!River7Cloud");
        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        init_writer(&mut writer, &password).unwrap();
        // 不压缩写入，数据块位置紧随 32 字节签名头之后，便于精准破坏数据区而不碰文件头。
        let payload = vec![0x5Au8; 32 * 1024];
        push_entry(&mut writer, &password, "data.bin", &payload, false).unwrap();
        let mut bytes = finish_writer(writer, &password).unwrap().into_inner();

        // 破坏第 64 字节附近的数据块密文：文件头在后段且独立加密，不受影响。
        for byte in &mut bytes[64..96] {
            *byte ^= 0xFF;
        }
        assert!(
            ArchiveReader::new_with_memory_limit(
                Cursor::new(bytes.clone()),
                password.clone(),
                64 * 1024
            )
            .is_ok(),
            "测试构造应只破坏数据块、保留可解密的文件头"
        );
        let err =
            read_7z_entries(&bytes, "Jade!River7Cloud", &InboundLimits::default()).unwrap_err();
        assert!(
            !is_password_error(&err),
            "密码正确但数据块损坏不应判为密码错：{err:#}"
        );
    }

    #[test]
    fn zip_entry_budget_rejects_too_many_or_too_large() {
        use std::io::Write as _;
        use zip::write::SimpleFileOptions;

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            for index in 0..3 {
                zip.start_file(format!("{index}.txt"), SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(&[b'x'; 1024]).unwrap();
            }
            zip.finish().unwrap();
        }
        let bytes = cursor.into_inner();
        assert!(ensure_zip_entry_budget(Cursor::new(&bytes), 3, 3 * 1024).is_ok());
        let err = ensure_zip_entry_budget(Cursor::new(&bytes), 2, 3 * 1024).unwrap_err();
        assert!(format!("{err:#}").contains("条目过多"), "{err:#}");
        let err = ensure_zip_entry_budget(Cursor::new(&bytes), 3, 2 * 1024).unwrap_err();
        assert!(format!("{err:#}").contains("解压后超过"), "{err:#}");
    }
}
