//! 全程序共用的加密 7z 写入参数与编码函数。
//!
//! 收敛原先三处各自维护的 `AesEncoderOptions`（默认 `num_cycles_power` 只有 2^8，
//! 必须显式设为 2^19）、`set_encrypt_header(true)` 与 LZMA2/COPY 方法表。
//! 调用方保留各自的读取策略与容器结构（`.gwx` 按需块解码、备份流式读取），
//! 这里只统一「怎么写出标准加密 7z」，保证二进制格式与旧包互读不变。

use std::collections::HashSet;
use std::io::{Seek, Write};

use anyhow::{Context, Result, ensure};
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, Password};

/// 7z 文件头魔数，用于导入与封装前识别。
pub(crate) const SEVEN_Z_MAGIC: &[u8; 6] = b"7z\xbc\xaf\x27\x1c";
/// SHA-256 密钥派生轮数指数：2^19，对齐 7-Zip 默认高强度口令派生。
pub(crate) const AES_CYCLES_POWER: u8 = 19;

/// 生成带指定密码的 AES-256 编码参数（每次调用由库生成新 salt / IV）。
pub(crate) fn aes_options(password: &Password) -> AesEncoderOptions {
    let mut options = AesEncoderOptions::new(password.clone());
    options.num_cycles_power = AES_CYCLES_POWER;
    options
}

/// 文件目录头 / 收尾用的纯 AES 方法表（不带压缩方法）。
///
/// 头部加密复用当前内容方法的 AES 参数，收尾前必须换一套新参数，
/// 避免头部与最后一个条目共用同一组 CBC IV。
pub(crate) fn header_methods(password: &Password) -> Vec<EncoderConfiguration> {
    vec![aes_options(password).into()]
}

/// 普通条目方法表：先 LZMA2（level 1）或原样 COPY，再套 AES-256。
/// `compress = false` 给 PDF、图片等已经压缩过的内容，省 CPU 也避免压缩后膨胀。
pub(crate) fn entry_methods(password: &Password, compress: bool) -> Vec<EncoderConfiguration> {
    let mut methods = header_methods(password);
    methods.push(if compress {
        Lzma2Options::from_level(1).into()
    } else {
        EncoderMethod::COPY.into()
    });
    methods
}

/// 新建 7z 写入器并开启头部加密；初始内容方法设为纯 AES，
/// 确保即使后续条目写入中途出错，finish 也不会生成未加密头部。
pub(crate) fn init_writer<W: Write + Seek>(
    writer: &mut ArchiveWriter<W>,
    password: &Password,
) -> Result<()> {
    writer.set_encrypt_header(true);
    writer.set_content_methods(header_methods(password));
    Ok(())
}

/// 以新 salt / IV 写入一个普通文件条目；每条目独立成块，支持按块只读单文件。
pub(crate) fn push_entry<W: Write + Seek>(
    writer: &mut ArchiveWriter<W>,
    password: &Password,
    name: &str,
    bytes: &[u8],
    compress: bool,
) -> Result<()> {
    writer.set_content_methods(entry_methods(password, compress));
    writer.push_archive_entry(ArchiveEntry::new_file(name), Some(bytes))?;
    Ok(())
}

/// 收尾前刷新头部 AES 参数并完成写出。
pub(crate) fn finish_writer<W: Write + Seek>(
    mut writer: ArchiveWriter<W>,
    password: &Password,
) -> Result<W> {
    writer.set_content_methods(header_methods(password));
    Ok(writer.finish()?)
}

/// 内存中把多组相对路径条目打成加密 7z（内容 + 文件名加密）。
///
/// 每条目压缩（与原 `Protection::encrypt_archive` 行为一致），并做路径安全与
/// 体积预算校验：拒绝绝对路径、`..` 穿越、反斜杠、NUL 与重名条目。
pub(crate) fn encode_archive_memory(
    entries: Vec<(String, Vec<u8>)>,
    password: &str,
) -> Result<Vec<u8>> {
    ensure!(!password.is_empty(), "请输入加密密码");
    ensure!(!entries.is_empty(), "没有可归档的内容");
    validate_relative_entries(&entries)?;
    let password = Password::from(password);
    let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new()))?;
    init_writer(&mut writer, &password)?;
    for (name, bytes) in &entries {
        push_entry(&mut writer, &password, name, bytes, true)?;
    }
    let cursor = finish_writer(writer, &password)?;
    Ok(cursor.into_inner())
}

fn validate_relative_entries(entries: &[(String, Vec<u8>)]) -> Result<()> {
    let mut names = HashSet::new();
    let mut total = 0u64;
    for (name, bytes) in entries {
        let path = std::path::Path::new(name.as_str());
        let valid_path = !name.is_empty()
            && !name.contains(['\\', '\0'])
            && !path.is_absolute()
            && path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)));
        ensure!(valid_path, "归档内文件路径不合法：{name}");
        ensure!(names.insert(name.as_str()), "归档文件名重复：{name}");
        total = total
            .checked_add(bytes.len() as u64)
            .context("压缩包大小溢出")?;
        ensure!(
            total <= crate::file_limits::MAX_PACKAGE_BYTES,
            "压缩包超过大小上限"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sevenz_rust2::{Archive, ArchiveReader};

    const PASSWORD: &str = "Jade!River7Cloud";

    #[test]
    fn memory_archive_is_header_encrypted_and_readable_by_independent_reader() {
        let entries = vec![
            (
                "正文/关于开展检查的通知.pdf".to_owned(),
                b"%PDF-test-body".to_vec(),
            ),
            ("正文/附表.xlsx".to_owned(), vec![0x5a; 4096]),
            (
                "词库.json".to_owned(),
                "{\"单位\":\"甲\"}".as_bytes().to_vec(),
            ),
        ];
        let bytes = encode_archive_memory(entries.clone(), PASSWORD).unwrap();
        assert!(bytes.starts_with(SEVEN_Z_MAGIC));

        // 独立的高层 ArchiveReader 路径：密码可完整读回，错误密码连目录头都解不开。
        let mut reader = ArchiveReader::new_with_memory_limit(
            std::io::Cursor::new(bytes.clone()),
            Password::from(PASSWORD),
            64 * 1024,
        )
        .unwrap();
        for (name, expected) in &entries {
            assert_eq!(reader.read_file(name).unwrap(), *expected);
        }
        assert!(
            ArchiveReader::new_with_memory_limit(
                std::io::Cursor::new(bytes.clone()),
                Password::from("Wrong!Password99"),
                64 * 1024,
            )
            .is_err(),
            "文件名加密的 7z 目录头不能被错误密码读取"
        );
        // 底层 Archive 解析同样看不到文件名列表。
        assert!(
            Archive::read_with_memory_limit(
                &mut std::io::Cursor::new(&bytes),
                &Password::from("Wrong!Password99"),
                64 * 1024,
            )
            .is_err()
        );
    }

    #[test]
    fn compressor_and_passthrough_entries_share_compatible_container() {
        let password = Password::from(PASSWORD);
        let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
        init_writer(&mut writer, &password).unwrap();
        push_entry(
            &mut writer,
            &password,
            "文本.txt",
            "中文正文".repeat(200).as_bytes(),
            true,
        )
        .unwrap();
        push_entry(
            &mut writer,
            &password,
            "已压缩.pdf",
            b"%PDF-1.4\r\nbinary",
            false,
        )
        .unwrap();
        let bytes = finish_writer(writer, &password).unwrap().into_inner();

        let mut reader = ArchiveReader::new_with_memory_limit(
            std::io::Cursor::new(bytes),
            Password::from(PASSWORD),
            64 * 1024,
        )
        .unwrap();
        assert_eq!(
            reader.read_file("文本.txt").unwrap(),
            "中文正文".repeat(200).as_bytes()
        );
        assert_eq!(
            reader.read_file("已压缩.pdf").unwrap(),
            b"%PDF-1.4\r\nbinary"
        );
    }

    #[test]
    fn unsafe_archive_paths_are_rejected_before_writing() {
        for bad in [
            "../escape.txt",
            "a/../../b.txt",
            "/abs.txt",
            "a\\b.txt",
            "./dot.txt",
        ] {
            assert!(
                encode_archive_memory(vec![(bad.to_owned(), b"x".to_vec())], PASSWORD).is_err(),
                "必须拒绝不安全归档路径：{bad}"
            );
        }
        assert!(
            encode_archive_memory(
                vec![
                    ("dup.txt".into(), b"1".to_vec()),
                    ("dup.txt".into(), b"2".to_vec())
                ],
                PASSWORD,
            )
            .is_err()
        );
        assert!(encode_archive_memory(Vec::new(), PASSWORD).is_err());
    }
}
