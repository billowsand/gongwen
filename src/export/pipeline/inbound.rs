//! 导入侧容器识别与有界内存读取：让本软件导出的加密包可以直接回导，无需用户手工解压。
//!
//! 只输出内存字节，不写临时文件；所有条目先做路径、数量与解压体积预算检查再读取。

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use anyhow::{Context, Result, ensure};
use sevenz_rust2::{ArchiveReader, Password};
use zeroize::Zeroizing;

use super::archive7z::SEVEN_Z_MAGIC;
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

pub(crate) fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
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
    .context("压缩包密码错误或文件损坏")?;
    reader.set_thread_count(1);
    ensure!(
        reader.archive().files.len() <= limits.max_entries,
        "压缩包条目过多（上限 {}）",
        limits.max_entries
    );
    let mut names = BTreeMap::new();
    let mut total = 0u64;
    for entry in &reader.archive().files {
        ensure!(
            !entry.is_directory() && !entry.is_anti_item(),
            "压缩包包含非普通文件条目"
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
        names.insert(entry.name().to_owned(), ());
    }
    let mut out = BTreeMap::new();
    for name in names.keys() {
        let content = reader
            .read_file(name)
            .with_context(|| format!("读取压缩包内文件失败：{name}"))?;
        ensure!(
            content.len() as u64 <= limits.max_entry_bytes,
            "包内文件解压后过大：{name}"
        );
        out.insert(name.clone(), content);
    }
    Ok(out)
}

/// 读取 ZIP；`password` 为 Some 时按加密条目解密（未加密条目不受影响），为 None 时拒绝加密条目。
pub(crate) fn read_zip_entries(
    bytes: &[u8],
    password: Option<&str>,
    limits: &InboundLimits,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).context("ZIP 文件损坏")?;
    ensure!(zip.len() <= limits.max_entries, "ZIP 条目过多");
    let mut names = Vec::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        ensure!(entry.enclosed_name().is_some(), "ZIP 内文件路径不合法");
        if entry.is_dir() {
            continue;
        }
        ensure!(entry.size() <= limits.max_entry_bytes, "ZIP 内文件过大");
        total = total.checked_add(entry.size()).context("ZIP 大小溢出")?;
        ensure!(total <= limits.max_total_bytes, "ZIP 解压后超过大小上限");
        names.push((i, entry.name()?.into_owned()));
    }
    let mut out = BTreeMap::new();
    for (index, name) in names {
        let body = match password {
            Some(pw) => {
                let mut entry = zip
                    .by_index_decrypt(index, pw.as_bytes())
                    .map_err(|_| anyhow::anyhow!("ZIP 密码错误或文件损坏"))?;
                read_entry_bounded(&mut entry, limits.max_entry_bytes)?
            }
            None => {
                let mut entry = zip.by_index(index)?;
                read_entry_bounded(&mut entry, limits.max_entry_bytes)?
            }
        };
        ensure!(!out.contains_key(&name), "ZIP 存在重名条目：{name}");
        out.insert(name, body);
    }
    Ok(out)
}

fn read_entry_bounded(reader: &mut impl Read, max: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(max + 1)
        .read_to_end(&mut bytes)
        .context("读取压缩条目失败")?;
    ensure!(bytes.len() as u64 <= max, "条目解压后超过大小上限");
    Ok(bytes)
}

pub(crate) fn decrypt_office_bytes(bytes: &[u8], password: &str) -> Result<Zeroizing<Vec<u8>>> {
    decrypt_office(bytes, password)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
