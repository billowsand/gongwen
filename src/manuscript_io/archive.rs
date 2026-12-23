//! 稿件归档容器：新写 7z（内容 + 文件名加密），按魔数兼容读取旧 ZIP。
//! 全程从内存字节写加密流，不把正文或资源解压到临时目录。

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::export::pipeline::archive7z;
use anyhow::{Context, Result, bail, ensure};
use sevenz_rust2::{Archive, ArchiveWriter, BlockDecoder, Password};

const MEMORY_LIMIT_KB: usize = 64 * 1024;
const MAX_ENTRIES: usize = 100_000;

pub(super) struct PackageWriter {
    writer: ArchiveWriter<File>,
    password: Password,
}

impl PackageWriter {
    pub(super) fn new(file: File, password: &str) -> Result<Self> {
        ensure!(!password.is_empty(), "请输入稿件包密码");
        let password = Password::from(password);
        // 即使没有成功写入 PDF，也不能在 finish 时生成未加密的头部（init_writer 已设纯 AES）。
        let mut writer = ArchiveWriter::new(file)?;
        archive7z::init_writer(&mut writer, &password)?;
        Ok(Self { writer, password })
    }

    pub(super) fn write(&mut self, name: &str, bytes: &[u8], compress: bool) -> Result<()> {
        // 每个条目独立成块、重新生成 salt / IV；按需读取附件时无需解压整包。
        archive7z::push_entry(&mut self.writer, &self.password, name, bytes, compress)
    }

    pub(super) fn finish(self) -> Result<File> {
        archive7z::finish_writer(self.writer, &self.password)
    }
}

/// 旧 ZIP 稿件包先看 EOCD 里的条目总数：ZIP64 标记（0xFFFF）意味着条目数
/// 由 ZIP64 记录决定，可能在 `ZipArchive::new` 解析中央目录时先吃掉大量内存。
/// 正常稿件包不会有几万个条目，遇到标记直接拒绝。
fn ensure_zip_entry_budget(file: &mut File) -> Result<()> {
    let len = file.metadata()?.len();
    if len < 22 {
        bail!("ZIP 稿件包结构不完整");
    }
    let tail_len = len.min(64 * 1024);
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = Vec::with_capacity(tail_len as usize);
    file.take(tail_len).read_to_end(&mut tail)?;
    file.seek(SeekFrom::Start(0))?;
    let Some(pos) = tail.windows(4).rposition(|w| w == b"PK\x05\x06") else {
        bail!("ZIP 稿件包缺少中央目录结尾");
    };
    let record = &tail[pos..];
    ensure!(record.len() >= 22, "ZIP 稿件包结构不完整");
    let entries = u16::from_le_bytes([record[10], record[11]]) as usize;
    ensure!(
        entries < u16::MAX as usize,
        "稿件包条目过多（ZIP64 大包不支持，请改用新版 7z 包）"
    );
    ensure!(entries <= MAX_ENTRIES, "稿件包条目过多");
    Ok(())
}

pub(super) enum PackageReader {
    Zip(zip::ZipArchive<File>),
    SevenZ {
        file: File,
        archive: Box<Archive>,
        password: Password,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackageProbeKind {
    WrongPassword,
    NotManuscriptPackage,
    InvalidPackage,
}

#[derive(Debug)]
pub(crate) struct PackageProbeError {
    pub(crate) kind: PackageProbeKind,
    pub(crate) detail: String,
}

impl std::fmt::Display for PackageProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail)
    }
}

impl std::error::Error for PackageProbeError {}

fn probe_err(kind: PackageProbeKind, detail: impl Into<String>) -> PackageProbeError {
    PackageProbeError {
        kind,
        detail: detail.into(),
    }
}

/// 导入前轻量探测：只解容器目录并读 `manifests.json`，不解压任何正文/附件/PDF。
/// 用类型化错误区分「密码不对」「不是稿件包」「文件损坏」，调用方据此决定重输密码还是直接提示原因。
pub(crate) fn probe_package_for_import(
    path: &Path,
    password: &str,
) -> std::result::Result<(), PackageProbeError> {
    use zip::result::ZipError;

    let mut magic_file = File::open(path).map_err(|e| {
        probe_err(
            PackageProbeKind::InvalidPackage,
            format!("无法打开文件：{e}"),
        )
    })?;
    let mut magic = [0u8; 6];
    let magic_ok = magic_file.read_exact(&mut magic).is_ok();
    drop(magic_file);
    if !magic_ok {
        return Err(probe_err(
            PackageProbeKind::InvalidPackage,
            "文件太小或无法读取，不是有效的稿件包",
        ));
    }
    let is_7z = &magic == archive7z::SEVEN_Z_MAGIC;
    let is_zip = magic.starts_with(b"PK\x03\x04") || magic.starts_with(b"PK\x05\x06");
    if !is_7z && !is_zip {
        return Err(probe_err(
            PackageProbeKind::NotManuscriptPackage,
            "不是 7z 或 ZIP 压缩包，不能作为稿件包导入",
        ));
    }

    let mut reader = match PackageReader::open(path, password) {
        Ok(reader) => reader,
        Err(error) => {
            // 7z 头部本身加密：打不开说明密码错误或文件头损坏；ZIP 中央目录不加密，打不开多为结构损坏。
            if is_7z {
                return Err(probe_err(
                    PackageProbeKind::WrongPassword,
                    if password.is_empty() {
                        "请输入密码"
                    } else {
                        "密码错误或 7z 文件损坏，请重试"
                    },
                ));
            }
            return Err(probe_err(
                PackageProbeKind::InvalidPackage,
                format!("ZIP 压缩包结构无法读取（文件可能已损坏）：{error:#}"),
            ));
        }
    };
    if !reader.contains(super::MANIFEST_NAME) {
        return Err(probe_err(
            PackageProbeKind::NotManuscriptPackage,
            "压缩包内没有稿件清单（manifests.json），不是公文助手稿件包",
        ));
    }

    if let PackageReader::Zip(archive) = &mut reader {
        let entry = archive
            .by_name_decrypt(super::MANIFEST_NAME, password.as_bytes())
            .map_err(|e| {
                let wrong_pw = matches!(e, ZipError::InvalidPassword)
                    || matches!(&e, ZipError::UnsupportedArchive(m) if m.trim() == ZipError::PASSWORD_REQUIRED);
                if wrong_pw {
                    probe_err(PackageProbeKind::WrongPassword, "ZIP 密码错误，请重新输入")
                } else {
                    probe_err(
                        PackageProbeKind::InvalidPackage,
                        format!("无法读取包内清单：{e}"),
                    )
                }
            })?;
        if entry.size() > super::MANIFEST_MAX_BYTES {
            return Err(probe_err(
                PackageProbeKind::InvalidPackage,
                "包内清单文件超过大小上限",
            ));
        }
        read_bounded(entry, super::MANIFEST_MAX_BYTES).map_err(|e| {
            probe_err(
                PackageProbeKind::InvalidPackage,
                format!("清单数据读取失败：{e}"),
            )
        })?;
        return Ok(());
    }

    // 7z 走到这里头部已用该密码解开，密码已确认正确；再失败就是数据块损坏，不该让人重输密码。
    reader
        .read(super::MANIFEST_NAME, password, super::MANIFEST_MAX_BYTES)
        .map_err(|e| {
            probe_err(
                PackageProbeKind::InvalidPackage,
                format!("稿件清单数据损坏或无法解压：{e:#}"),
            )
        })?;
    Ok(())
}

impl PackageReader {
    pub(super) fn open(path: &Path, password: &str) -> Result<Self> {
        let mut file =
            File::open(path).with_context(|| format!("无法打开导入文件 {}", path.display()))?;
        ensure!(
            file.metadata()?.len() <= crate::file_limits::MAX_PACKAGE_BYTES,
            "稿件包超过大小上限"
        );
        let mut magic = [0; 6];
        file.read_exact(&mut magic)
            .context("文件不是有效的稿件包")?;
        file.seek(SeekFrom::Start(0))?;
        if &magic == archive7z::SEVEN_Z_MAGIC {
            let password = Password::from(password);
            let archive = Archive::read_with_memory_limit(&mut file, &password, MEMORY_LIMIT_KB)
                .context("密码错误或 7z 稿件包损坏，无法读取文件目录")?;
            ensure!(archive.files.len() <= MAX_ENTRIES, "稿件包条目过多");
            let mut names = HashSet::new();
            let mut total = 0u64;
            for entry in &archive.files {
                ensure!(names.insert(entry.name()), "稿件包存在重名条目");
                total = total.checked_add(entry.size()).context("稿件包大小溢出")?;
                ensure!(
                    total <= crate::file_limits::MAX_PACKAGE_BYTES,
                    "稿件包解压后超过大小上限"
                );
            }
            Ok(Self::SevenZ {
                file,
                archive: Box::new(archive),
                password,
            })
        } else if magic.starts_with(b"PK\x03\x04") || magic.starts_with(b"PK\x05\x06") {
            ensure_zip_entry_budget(&mut file)?;
            let archive = zip::ZipArchive::new(file).context("文件不是有效的 ZIP 稿件包")?;
            ensure!(archive.len() <= MAX_ENTRIES, "稿件包条目过多");
            Ok(Self::Zip(archive))
        } else {
            bail!("文件不是有效的公文助手稿件包（支持 7z 与旧 ZIP）")
        }
    }

    pub(super) fn file_names(&self) -> Vec<String> {
        match self {
            Self::Zip(archive) => archive
                .file_names()
                .filter_map(|name| name.ok().map(|name| name.into_owned()))
                .collect(),
            Self::SevenZ { archive, .. } => {
                archive.files.iter().map(|e| e.name().to_string()).collect()
            }
        }
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        match self {
            Self::Zip(archive) => archive.index_for_name(name).is_some(),
            Self::SevenZ { archive, .. } => archive.files.iter().any(|e| e.name() == name),
        }
    }

    pub(super) fn read(&mut self, name: &str, password: &str, max: u64) -> Result<Vec<u8>> {
        match self {
            Self::Zip(archive) => {
                let entry = archive
                    .by_name_decrypt(name, password.as_bytes())
                    .map_err(super::map_zip_password_error)?;
                ensure!(entry.size() <= max, "资源文件过大：{name}");
                read_bounded(entry, max).with_context(|| format!("无法读取包内资源：{name}"))
            }
            Self::SevenZ {
                file,
                archive,
                password,
            } => {
                let index = archive
                    .files
                    .iter()
                    .position(|e| e.name() == name)
                    .with_context(|| format!("稿件包缺少资源：{name}"))?;
                let entry = &archive.files[index];
                ensure!(
                    !entry.is_directory() && !entry.is_anti_item(),
                    "资源不是普通文件：{name}"
                );
                ensure!(entry.size() <= max, "资源文件过大：{name}");
                let Some(block) = archive.stream_map.file_block_index[index] else {
                    ensure!(entry.size() == 0, "资源缺少数据块：{name}");
                    return Ok(Vec::new());
                };
                let mut output = None;
                // 只解码目标块，读取保持有界；固实外部包的前置条目由库流式校验并跳过。
                BlockDecoder::new_with_memory_limit(
                    1,
                    MEMORY_LIMIT_KB,
                    block,
                    archive,
                    password,
                    file,
                )
                .for_each_entries(&mut |entry, reader| {
                    if entry.name() != name {
                        return Ok(true);
                    }
                    output = Some(read_bounded(reader, max)?);
                    Ok(false)
                })
                .with_context(|| format!("密码错误或资源损坏：{name}"))?;
                output.with_context(|| format!("稿件包缺少资源：{name}"))
            }
        }
    }
}

fn read_bounded(reader: impl Read, max: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::other("资源解压后超过大小上限"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "Jade!River7Cloud";
    const NAME: &str = "pdf/关于人事安排的通知.pdf";
    const CONTENT: &[u8] = b"confidential document body for archive tests";

    #[test]
    fn shared_archive_codecs_are_mutually_readable() {
        let dir = tempfile::tempdir().unwrap();
        // 1) 统一内存编码器产物（带嵌套目录）交给稿件包按块解码器读取。
        let shared_bytes = archive7z::encode_archive_memory(
            vec![
                (NAME.to_owned(), CONTENT.to_vec()),
                (
                    "正文/说明.txt".to_owned(),
                    "说明内容".repeat(500).into_bytes(),
                ),
            ],
            PASSWORD,
        )
        .unwrap();
        let path = dir.path().join("from_pipeline.gwx");
        std::fs::write(&path, &shared_bytes).unwrap();
        let mut reader = PackageReader::open(&path, PASSWORD).unwrap();
        assert_eq!(reader.file_names().len(), 2);
        assert_eq!(reader.read(NAME, PASSWORD, 1024).unwrap(), CONTENT);
        assert_eq!(
            reader.read("正文/说明.txt", PASSWORD, 64 * 1024).unwrap(),
            "说明内容".repeat(500).as_bytes()
        );
        assert!(PackageReader::open(&path, "wrong-password").is_err());

        // 2) PackageWriter（含 compress=false 的 COPY 分支）产物交给高层独立读取器。
        let second = dir.path().join("from_package_writer.gwx");
        let mut writer = PackageWriter::new(File::create(&second).unwrap(), PASSWORD).unwrap();
        writer.write(NAME, CONTENT, false).unwrap();
        writer
            .write("manifests.json", b"{\"schema\":3}", true)
            .unwrap();
        writer.finish().unwrap();
        let file = File::open(&second).unwrap();
        let mut high_level = sevenz_rust2::ArchiveReader::new_with_memory_limit(
            file,
            Password::from(PASSWORD),
            64 * 1024,
        )
        .unwrap();
        assert_eq!(high_level.read_file(NAME).unwrap(), CONTENT);
        assert_eq!(
            high_level.read_file("manifests.json").unwrap(),
            b"{\"schema\":3}"
        );
    }

    /// 旧 ZIP 包的 EOCD 声明 ZIP64 条目数（0xFFFF）时必须先拒绝，
    /// 不能让 `ZipArchive::new` 先解析可能巨大的中央目录。
    #[test]
    fn zip64_packages_are_rejected_before_parsing_the_central_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.zip");
        let mut eocd = vec![b'P', b'K', 5, 6];
        eocd.extend_from_slice(&[0; 6]);
        eocd.extend_from_slice(&u16::MAX.to_le_bytes()); // total entries
        eocd.extend_from_slice(&[0; 10]); // 中央目录大小/偏移 + 注释长度
        std::fs::write(&path, &eocd).unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        let error = ensure_zip_entry_budget(&mut file).unwrap_err();
        assert!(format!("{error:#}").contains("条目过多"));
        // 正常的 1 条记录可以通过。
        let mut ok = vec![b'P', b'K', 5, 6];
        ok.extend_from_slice(&[0; 6]);
        ok.extend_from_slice(&1u16.to_le_bytes());
        ok.extend_from_slice(&[0; 10]);
        std::fs::write(&path, &ok).unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        ensure_zip_entry_budget(&mut file).unwrap();
    }

    fn write_sample(path: &Path) {
        let mut writer = PackageWriter::new(File::create(path).unwrap(), PASSWORD).unwrap();
        writer.write(NAME, CONTENT, false).unwrap();
        writer.write("empty.txt", b"", true).unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn filenames_and_content_require_password_regardless_of_extension() {
        let dir = tempfile::tempdir().unwrap();
        // 故意用旧后缀，验证检测格式不靠文件名。
        let path = dir.path().join("renamed.zip");
        write_sample(&path);
        let raw = std::fs::read(&path).unwrap();
        let name_utf16 = NAME
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        for secret in [
            NAME.as_bytes(),
            name_utf16.as_slice(),
            CONTENT,
            PASSWORD.as_bytes(),
        ] {
            assert!(!raw.windows(secret.len()).any(|w| w == secret));
        }
        assert!(PackageReader::open(&path, "").is_err());
        assert!(PackageReader::open(&path, "wrong").is_err());
        let mut reader = PackageReader::open(&path, PASSWORD).unwrap();
        assert_eq!(reader.file_names(), vec![NAME, "empty.txt"]);
        assert_eq!(reader.read(NAME, PASSWORD, 100).unwrap(), CONTENT);
        assert!(reader.read("empty.txt", PASSWORD, 1).unwrap().is_empty());
        assert!(reader.read(NAME, PASSWORD, 3).is_err());
        assert!(reader.read("missing", PASSWORD, 100).is_err());
    }

    #[test]
    fn damaged_encrypted_content_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("damaged.gwx");
        write_sample(&path);
        let mut raw = std::fs::read(&path).unwrap();
        // 首个非固实数据块就在 32 字节签名头之后；目录和头部校验仍完好。
        raw[32] ^= 0x80;
        std::fs::write(&path, raw).unwrap();
        let mut reader = PackageReader::open(&path, PASSWORD).unwrap();
        assert!(reader.read(NAME, PASSWORD, 100).is_err());
    }

    #[test]
    fn truncated_and_unknown_packages_return_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.gwx");
        for bytes in [
            b"".as_slice(),
            archive7z::SEVEN_Z_MAGIC.as_slice(),
            b"not an archive",
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert!(PackageReader::open(&path, PASSWORD).is_err());
        }
    }

    /// 可选互操作验收：用官方 7zz 验证产物，并读取其生成的固实、文件名加密包。
    #[test]
    #[ignore = "需 GONGWEN_7ZZ 指向官方 7zz 可执行文件"]
    fn official_7zip_interoperability() {
        use std::process::Command;
        let executable = std::env::var_os("GONGWEN_7ZZ").expect("设置 GONGWEN_7ZZ");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ours.gwx");
        write_sample(&path);
        let output = Command::new(&executable)
            .args(["t", "-pJade!River7Cloud"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let output = Command::new(&executable)
            .args(["l", "-pwrong"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stdout).contains(NAME));
        let source = dir.path().join("input");
        std::fs::create_dir_all(source.join("pdf")).unwrap();
        std::fs::write(source.join(NAME), CONTENT).unwrap();
        std::fs::write(source.join("second.txt"), b"second").unwrap();
        let external = dir.path().join("official.gwx");
        let output = Command::new(executable)
            .current_dir(&source)
            .args(["a", "-t7z", "-mhe=on", "-pJade!River7Cloud"])
            .arg(&external)
            .arg(".")
            .output()
            .unwrap();
        assert!(output.status.success());
        let mut reader = PackageReader::open(&external, PASSWORD).unwrap();
        assert_eq!(reader.read(NAME, PASSWORD, 100).unwrap(), CONTENT);
        assert_eq!(reader.read("second.txt", PASSWORD, 100).unwrap(), b"second");
    }
}
