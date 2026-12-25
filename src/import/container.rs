//! 统一容器读取与解密：7z 有界解包、Office Agile 解密、ZIP 炸弹预算预检。
//! 全程内存字节，不写明文临时文件。

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use sevenz_rust2::{ArchiveReader, Password};
#[cfg(test)]
use zeroize::Zeroizing;

use crate::export::protection::office::{self, OfficePasswordError};

use super::budget::InboundBudget;
use super::detect::{ContainerKind, is_office_agile_encrypted, probe_kind};
use super::error::ImportFailure;

pub(crate) fn is_password_error(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.is::<OfficePasswordError>()
            || cause
                .downcast_ref::<ImportFailure>()
                .is_some_and(|failure| matches!(failure, ImportFailure::WrongPassword))
    })
}

/// 7z windows_attributes 中的 Unix 符号链接（0x8000 标记 + 高 16 位 st_mode）。
fn is_symlink_entry(entry: &sevenz_rust2::ArchiveEntry) -> bool {
    if !entry.has_windows_attributes {
        return false;
    }
    let attr = entry.windows_attributes();
    attr & 0x8000 != 0 && ((attr >> 16) & 0o170000) == 0o120000
}

fn valid_rel_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', '\0'])
        && !Path::new(name).is_absolute()
        && Path::new(name)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

/// 7z 普通文件条目（名称 + 内存字节）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportEntry {
    pub name: String,
    pub bytes: Vec<u8>,
}

#[cfg(test)]
pub(crate) fn entries_to_map(entries: Vec<ImportEntry>) -> BTreeMap<String, Vec<u8>> {
    entries
        .into_iter()
        .map(|entry| (entry.name, entry.bytes))
        .collect()
}

/// 把 sevenz 打开头部/读取数据块的错误映射为导入错误分类。
/// 只有密码缺失或疑似密码不符才归 `WrongPassword`（触发密码框）；
/// 限额超限归 `TooLarge`；其余未加密头损坏、CRC/结构损坏归 `CorruptArchive`。
fn classify_sevenz_error(error: &sevenz_rust2::Error) -> ImportFailure {
    use sevenz_rust2::Error;
    match error {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => ImportFailure::WrongPassword,
        Error::MaxMemLimited { .. }
        | Error::EntryLimitExceeded { .. }
        | Error::TotalSizeLimitExceeded { .. } => ImportFailure::TooLarge(format!("{error:#}")),
        _ => ImportFailure::CorruptArchive(format!("{error:#}")),
    }
}

/// 7z 文件目录头（NextHeader）是否加密：SignatureHeader 固定 32 字节，NextHeaderOffset
/// 在 12..20；偏移处 NID 为 0x17（`K_ENCODED_HEADER`）表示头加密，0x01 为未加密明文头。
/// 头加密的包用非空密码成功打开即证明密码正确；头未加密的包密码尚未经过任何验证。
fn is_sevenz_header_encrypted(raw: &[u8]) -> bool {
    let offset: [u8; 8] = match raw.get(12..20).and_then(|s| s.try_into().ok()) {
        Some(value) => value,
        None => return false,
    };
    let Ok(offset) = usize::try_from(u64::from_le_bytes(offset)) else {
        return false;
    };
    offset
        .checked_add(32)
        .and_then(|pos| raw.get(pos))
        .is_some_and(|&nid| nid == 0x17)
}

/// 在内存中按预算解开 7z（加密或未加密）为条目列表。
///
/// 错误分类：
/// - 文件头或加密条目数据块用该密码解不开 → [`ImportFailure::WrongPassword`]（唯一会触发密码框的）；
/// - 头解开后非加密条目 CRC / 数据块损坏、未加密头 CRC 损坏 → [`ImportFailure::CorruptArchive`]；
/// - 条目数 / 单条目 / 总解压超限 → [`ImportFailure::TooLarge`]；
/// - 路径非法、符号链接、重名 → [`ImportFailure::WrongFormat`]。
pub(crate) fn read_7z(
    bytes: &[u8],
    password: &str,
    budget: &InboundBudget,
) -> Result<Vec<ImportEntry>, ImportFailure> {
    let mut reader = ArchiveReader::new_with_memory_limit(
        Cursor::new(bytes.to_vec()),
        Password::from(password),
        64 * 1024,
    )
    .map_err(|error| classify_sevenz_error(&error))?;
    reader.set_thread_count(1);
    let header_encrypted = is_sevenz_header_encrypted(bytes);
    let file_entries: Vec<_> = reader
        .archive()
        .files
        .iter()
        .enumerate()
        .filter(|(_, entry)| !entry.is_directory() && !entry.is_anti_item())
        .collect();
    if file_entries.len() > budget.max_entries {
        return Err(ImportFailure::TooLarge(format!(
            "压缩包条目过多（上限 {}）",
            budget.max_entries
        )));
    }
    let mut names = BTreeMap::new();
    let mut total = 0u64;
    for (file_index, entry) in file_entries {
        if is_symlink_entry(entry) {
            return Err(ImportFailure::WrongFormat(format!(
                "压缩包包含符号链接条目，拒绝导入：{}",
                entry.name()
            )));
        }
        if !valid_rel_name(entry.name()) {
            return Err(ImportFailure::WrongFormat(format!(
                "压缩包内文件路径不合法：{}",
                entry.name()
            )));
        }
        if entry.size() > budget.max_entry_bytes {
            return Err(ImportFailure::TooLarge(format!(
                "包内文件过大：{}",
                entry.name()
            )));
        }
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| ImportFailure::TooLarge("压缩包大小溢出".into()))?;
        if total > budget.max_total_bytes {
            return Err(ImportFailure::TooLarge("压缩包解压后超过大小上限".into()));
        }
        if names.insert(entry.name().to_owned(), file_index).is_some() {
            return Err(ImportFailure::WrongFormat(format!(
                "压缩包内文件名重复：{}",
                entry.name()
            )));
        }
    }
    // 头未加密但数据加密的 7z（如 7-Zip 默认选项）：空密码能打开头，但不代表密码正确。
    if password.is_empty()
        && names
            .values()
            .any(|&idx| reader.archive().is_file_encrypted(idx))
    {
        return Err(ImportFailure::WrongPassword);
    }
    let mut out = Vec::with_capacity(names.len());
    for (name, &file_index) in &names {
        match reader.read_file(name) {
            Ok(content) => {
                if content.len() as u64 > budget.max_entry_bytes {
                    return Err(ImportFailure::TooLarge(format!(
                        "包内文件解压后过大：{name}"
                    )));
                }
                out.push(ImportEntry {
                    name: name.clone(),
                    bytes: content,
                });
            }
            Err(error) => {
                if reader.archive().is_file_encrypted(file_index) {
                    // 加密条目数据解码失败在 sevenz 回调层可能被重新包装成不带文件名的
                    // `Error::Io(_, "")` 而不带 MaybeBadPassword。仅当头未加密（密码尚未
                    // 被文件头 CRC 验证过）时才把它当作密码错误以触发换密码重试；头已加密
                    // 且已用当前密码解开时密码已确认正确，数据损坏仍报 CorruptArchive。
                    let classified = classify_sevenz_error(&error);
                    let unverified_password_io = !header_encrypted
                        && !password.is_empty()
                        && matches!(&error, sevenz_rust2::Error::Io(_, s) if s.is_empty());
                    return Err(match classified {
                        ImportFailure::CorruptArchive(_) if unverified_password_io => {
                            ImportFailure::WrongPassword
                        }
                        other => other,
                    });
                }
                let classified = classify_sevenz_error(&error);
                return Err(match classified {
                    ImportFailure::TooLarge(_) => classified,
                    _ => ImportFailure::CorruptArchive(format!("{name}（{error:#}）")),
                });
            }
        }
    }
    Ok(out)
}

/// 解密 Office Agile 包：密码/HMAC 不符映射 `WrongPassword`，非 Agile 包拒绝并映射 `WrongFormat`。
pub(crate) fn decrypt_office(bytes: &[u8], password: &str) -> Result<Vec<u8>, ImportFailure> {
    if probe_kind(bytes) != ContainerKind::OfficeCompound || !is_office_agile_encrypted(bytes) {
        return Err(ImportFailure::WrongFormat(
            "不是 Office 加密包（旧版 .doc/.xls 无需密码解密）".into(),
        ));
    }
    office::decrypt(bytes, password)
        .map(|plain| plain.to_vec())
        .map_err(|error| {
            if error.chain().any(|c| c.is::<OfficePasswordError>()) {
                ImportFailure::WrongPassword
            } else {
                ImportFailure::CorruptArchive(format!("Office 解密失败：{error:#}"))
            }
        })
}

/// 在 `Xlsx::new` / `ZipArchive` 解析前核对 ZIP 条目数与总解压字节预算，防 ZIP 炸弹。
pub(crate) fn ensure_zip_entry_budget<R: std::io::Read + std::io::Seek>(
    reader: R,
    max_entries: usize,
    max_total_uncompressed: u64,
) -> Result<(), ImportFailure> {
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|error| ImportFailure::WrongFormat(format!("ZIP 目录无效（{error}）")))?;
    if archive.len() > max_entries {
        return Err(ImportFailure::TooLarge(format!(
            "工作簿 ZIP 条目过多（上限 {max_entries} 个）"
        )));
    }
    let mut total = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(|error| {
            ImportFailure::CorruptArchive(format!("读取 ZIP 目录失败：{error}"))
        })?;
        total = total.saturating_add(entry.size());
        if total > max_total_uncompressed {
            return Err(ImportFailure::TooLarge(format!(
                "工作簿解压后超过 {} MiB 上限",
                max_total_uncompressed / 1024 / 1024
            )));
        }
    }
    Ok(())
}

/// 仅测试使用的 BTreeMap 形式 7z 解包包装（生产代码统一用 `read_7z` + `ImportEntry`）。
#[cfg(test)]
pub(crate) fn read_7z_entries(
    bytes: &[u8],
    password: &str,
    budget: &InboundBudget,
) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    read_7z(bytes, password, budget)
        .map(entries_to_map)
        .map_err(anyhow::Error::new)
}

#[cfg(test)]
pub(crate) fn decrypt_office_bytes(
    bytes: &[u8],
    password: &str,
) -> anyhow::Result<Zeroizing<Vec<u8>>> {
    office::decrypt(bytes, password)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::pipeline::archive7z::{
        encode_archive_memory, finish_writer, init_writer, push_entry,
    };
    use crate::import::InboundBudget;
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter};

    #[test]
    fn wrong_password_vs_corrupt_block_vs_budget_are_distinct_variants() {
        let bytes = encode_archive_memory(
            vec![("正文.txt".to_owned(), "内容".as_bytes().to_vec())],
            "River!Pass2026",
        )
        .unwrap();
        assert_eq!(
            read_7z(&bytes, "wrong", &InboundBudget::text_table())
                .unwrap_err()
                .to_string(),
            "密码不正确"
        );
        assert!(matches!(
            read_7z(&bytes, "wrong", &InboundBudget::text_table()),
            Err(ImportFailure::WrongPassword)
        ));
        let ok = read_7z(&bytes, "River!Pass2026", &InboundBudget::text_table()).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].bytes, "内容".as_bytes());

        // 超限是 TooLarge，不是密码错。
        let tiny = InboundBudget::text_table().with_max_entry_bytes(1);
        assert!(matches!(
            read_7z(&bytes, "River!Pass2026", &tiny),
            Err(ImportFailure::TooLarge(_))
        ));
        let tiny_total = InboundBudget::text_table().with_max_total_bytes(1);
        assert!(matches!(
            read_7z(&bytes, "River!Pass2026", &tiny_total),
            Err(ImportFailure::TooLarge(_))
        ));
    }

    #[test]
    fn corrupt_packed_data_with_valid_header_is_corrupt_archive_not_password() {
        let password = Password::from("Jade!River7Cloud");
        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        init_writer(&mut writer, &password).unwrap();
        let payload = vec![0x5Au8; 32 * 1024];
        push_entry(&mut writer, &password, "data.bin", &payload, false).unwrap();
        let mut bytes = finish_writer(writer, &password).unwrap().into_inner();
        for byte in &mut bytes[64..96] {
            *byte ^= 0xFF;
        }
        assert!(matches!(
            read_7z(&bytes, "Jade!River7Cloud", &InboundBudget::text_table()),
            Err(ImportFailure::CorruptArchive(_))
        ));
    }

    #[test]
    fn data_only_encrypted_7z_prompts_password_and_unencrypted_bad_header_does_not() {
        use crate::export::pipeline::archive7z::entry_methods;

        // 7-Zip 默认样式：文件名/头不加密、条目数据 AES 加密。
        let password = Password::from("DataOnly!Pass9");
        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        writer.set_encrypt_header(false);
        writer.set_content_methods(entry_methods(&password, true));
        writer
            .push_archive_entry(
                ArchiveEntry::new_file("正文.txt"),
                Some("正文内容".as_bytes()),
            )
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let budget = InboundBudget::text_table();

        assert!(
            matches!(
                read_7z(&bytes, "", &budget),
                Err(ImportFailure::WrongPassword)
            ),
            "空密码探测遇到数据加密包必须触发密码框"
        );
        let wrong_result = read_7z(&bytes, "wrong-pass", &budget);
        assert!(
            matches!(wrong_result, Err(ImportFailure::WrongPassword)),
            "wrong-pass actual: {wrong_result:?}"
        );
        let ok = read_7z(&bytes, "DataOnly!Pass9", &budget).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].name, "正文.txt");
        assert_eq!(ok[0].bytes, "正文内容".as_bytes());

        // 未加密 7z 头 CRC 字段损坏：不能当成密码错反复索要密码。
        let mut plain_writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        plain_writer.set_encrypt_header(false);
        plain_writer
            .push_archive_entry::<&[u8]>(ArchiveEntry::new_file("plain.txt"), Some(b"plain body"))
            .unwrap();
        let mut plain = plain_writer.finish().unwrap().into_inner();
        assert!(read_7z(&plain, "", &budget).is_ok());
        // SignatureHeader: 32 字节；NextHeaderOffset u64 在 12..20，NextHeaderSize u64 在 20..28，NextHeaderCRC 在 28..32。
        let next_header_size = u64::from_le_bytes(plain[20..28].try_into().unwrap());
        assert!(next_header_size > 0);
        plain[28] ^= 0x5A;
        assert!(matches!(
            read_7z(&plain, "", &budget),
            Err(ImportFailure::CorruptArchive(_))
        ));
    }

    #[test]
    fn directory_entries_skipped_and_compat_map_wrapper_keeps_password_tag() {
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
        let map = read_7z_entries(&bytes, "Jade!River7Cloud", &InboundBudget::default()).unwrap();
        assert_eq!(map.len(), 1);
        let err = read_7z_entries(&bytes, "bad", &InboundBudget::default()).unwrap_err();
        assert!(is_password_error(&err));
    }

    #[test]
    fn office_agile_roundtrip_and_legacy_cfb_not_misclassified() {
        // 用导出侧原生加密把一份最小 zip 字节加密成 Agile 包做往返（避免依赖外部夹具）。
        use crate::export::protection::encrypt_office;
        let plain = b"PK\x03\x04fake-ooxml-body-for-office-roundtrip".to_vec();
        let encrypted = encrypt_office(&plain, "Office!Pass9").unwrap();
        assert!(is_office_agile_encrypted(&encrypted));
        assert_eq!(decrypt_office(&encrypted, "Office!Pass9").unwrap(), plain);
        assert!(matches!(
            decrypt_office(&encrypted, "wrong-pass"),
            Err(ImportFailure::WrongPassword)
        ));
        // 普通 CFB（无 EncryptionInfo / EncryptedPackage 流）：不是 Agile，不弹密码框。
        assert!(!is_office_agile_encrypted(&[
            0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1
        ]));
        assert!(matches!(
            decrypt_office(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1], "x"),
            Err(ImportFailure::WrongFormat(_))
        ));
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
        assert!(matches!(
            ensure_zip_entry_budget(Cursor::new(&bytes), 2, 3 * 1024),
            Err(ImportFailure::TooLarge(_))
        ));
        assert!(matches!(
            ensure_zip_entry_budget(Cursor::new(&bytes), 3, 2 * 1024),
            Err(ImportFailure::TooLarge(_))
        ));
    }
}
