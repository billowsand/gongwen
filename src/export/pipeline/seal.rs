//! 单条目纯内存保护封装与整批封装执行器：把 `Protection::encode` 的编码分发收进纯逻辑层。
//!
//! 本模块按调用方给定的显式 `SealMode` 执行封装（原生加密扩展名映射规则集中在
//! [`encode_entry`]，与 `Protection::encode` 共用同一份实现），不写磁盘。

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::credential::ExportKey;
use super::policy::PlaintextPermit;

use super::archive7z::encode_archive_memory;
use crate::export::protection::{encrypt_office, encrypt_pdf};

/// 在工作线程内加密一个文件并返回（落盘目标路径, 密文字节）；不写磁盘。
pub(crate) fn encode_entry(
    path: &Path,
    bytes: &[u8],
    password: &str,
) -> Result<(PathBuf, Vec<u8>)> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => Ok((path.into(), encrypt_pdf(bytes, password)?)),
        // .wps 的内容与 .docx 完全相同（OOXML），按 Office 加密；
        // OFD 见下，走独立密码 7z。
        "docx" | "xlsx" | "wps" => Ok((path.into(), encrypt_office(bytes, password)?)),
        // OFD 原生加密（GM/T 0099 口令方案）在目标阅读器上的兼容性未验证，
        // 与源码包同样放进密码 7z，解压后再用阅读器打开（见
        // docs/encrypted-export-design.md「OFD 原生加密的现状」）。
        "ofd" => Ok((
            path.with_extension("ofd.7z"),
            single_file_archive(path, bytes, password)?,
        )),
        "zip" => {
            // 输入是程序刚生成的 ZIP；逐项转入内存 7z，不先解压到磁盘。
            let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
            let mut entries = Vec::new();
            let mut total = 0u64;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i)?;
                ensure!(entry.enclosed_name().is_some(), "源码包路径不合法");
                if entry.is_dir() {
                    continue;
                }
                total = total.checked_add(entry.size()).context("源码包大小溢出")?;
                ensure!(
                    total <= crate::file_limits::MAX_PACKAGE_BYTES,
                    "源码包超过大小上限"
                );
                let mut body = Vec::new();
                entry.read_to_end(&mut body)?;
                entries.push((entry.name()?.into_owned(), body));
            }
            Ok((
                path.with_extension("7z"),
                encode_archive_memory(entries, password)?,
            ))
        }
        // 份号清单、单独的写作成果等以独立 7z 交付。
        "txt" | "md" => Ok((
            path.with_extension("7z"),
            single_file_archive(path, bytes, password)?,
        )),
        _ => anyhow::bail!("该文件格式尚不支持加密导出，已取消本次导出"),
    }
}

fn single_file_archive(path: &Path, bytes: &[u8], password: &str) -> Result<Vec<u8>> {
    let name = path
        .file_name()
        .context("缺少输出文件名")?
        .to_string_lossy()
        .into_owned();
    encode_archive_memory(vec![(name, bytes.to_vec())], password)
}

/// 保护封装方式（用户显式选择或由权限矩阵决定默认）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SealMode {
    /// 原生文件加密（PDF 密码 / Office Agile；OFD 与源码包按规则转 7z）。
    NativeFile,
    /// 整批打成一个 7z 密码包（文件名与内容均加密）。
    Archive7z,
    /// 明文：必须同时提供有效的 `PlaintextPermit`。
    Plaintext,
}

type SinkParts = (
    BTreeMap<String, Vec<u8>>,
    Option<PlaintextPermit>,
    BTreeMap<String, String>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchProtection {
    Encrypted,
    Plaintext,
    #[cfg(any(test, feature = "ai-workbench"))]
    PublicStatic,
}

/// 已完成封装（或经许可明文）的交付批次：字段私有，外部无法伪造或篡改明文内容。
/// 本地写出接口与介质刻录接口只接受这个类型。
pub(crate) struct SealedBatch {
    files: BTreeMap<String, Vec<u8>>,
    /// 实际落盘相对键 -> 原始逻辑相对名（用于替换旧明文同名文件与清单登记）。
    origins: BTreeMap<String, String>,
    permit: Option<PlaintextPermit>,
    protection_kind: BatchProtection,
    pre_encrypted: Vec<String>,
}

impl SealedBatch {
    pub(crate) fn len(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        matches!(self.protection_kind, BatchProtection::Encrypted)
    }

    /// 交付前由 Sink / 介质刻录各自调用一次：明文批次核对目标类型并单次消费许可；
    /// 加密批次与公开静态批次无需许可（公开静态内容只允许本机写出）。
    pub(crate) fn consume_sink_permit(&self, on_medium: bool) -> Result<()> {
        match self.protection_kind {
            BatchProtection::Encrypted => Ok(()),
            BatchProtection::Plaintext => {
                let permit = self
                    .permit
                    .as_ref()
                    .context("明文批次缺少明文风险确认许可")?;
                permit.consume(on_medium)
            }
            #[cfg(any(test, feature = "ai-workbench"))]
            BatchProtection::PublicStatic => {
                ensure!(!on_medium, "公开静态内置内容请使用本机导出，不走介质刻录");
                Ok(())
            }
        }
    }

    /// 可直接显示的中文补充说明（例如盖章附件沿用了原密码）。
    pub(crate) fn extra_note(&self) -> String {
        if self.pre_encrypted.is_empty() {
            String::new()
        } else {
            format!(
                "其中 {} 份 PDF 附件原已带密码，保留原密码未二次加密（{}）。",
                self.pre_encrypted.len(),
                self.pre_encrypted.join("、")
            )
        }
    }

    pub(crate) fn file_entries(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }

    pub(crate) fn into_files(self) -> BTreeMap<String, Vec<u8>> {
        self.files
    }

    pub(crate) fn into_sink_parts(self) -> SinkParts {
        (self.files, self.permit, self.origins)
    }
}

/// 自身已经是密码 7z 加密的单容器文件（如 `.gwx` 稿件包、全量备份 `.7z`），
/// 校验密码凭据的作用域后包装为已加密批次，可直接刻录到介质而不被当成明文。
pub(crate) fn sealed_container_file(
    file_name: String,
    bytes: Vec<u8>,
    key: &ExportKey,
) -> Result<SealedBatch> {
    key.check_scope()?;
    ensure!(
        !file_name.is_empty() && !file_name.contains(['/', '\\', '\0']),
        "容器文件名无效"
    );
    ensure!(!bytes.is_empty(), "导出的加密容器为空");
    let mut files = BTreeMap::new();
    files.insert(file_name.clone(), bytes);
    let origins = [(file_name.clone(), file_name)].into_iter().collect();
    Ok(SealedBatch {
        files,
        origins,
        permit: None,
        protection_kind: BatchProtection::Encrypted,
        pre_encrypted: Vec::new(),
    })
}

/// 纯内置静态公开内容（`Sensitivity::PublicStatic`）专用封装：无需 `PlaintextPermit`
/// 与业务风险确认，产出的 `SealedBatch` 经 `write_local` 走原子写落盘。
#[cfg(any(test, feature = "ai-workbench"))]
pub(crate) fn seal_public_static_batch(
    entries: Vec<(String, Vec<u8>)>,
    sensitivity: super::policy::Sensitivity,
) -> Result<SealedBatch> {
    ensure!(
        matches!(sensitivity, super::policy::Sensitivity::PublicStatic),
        "仅纯内置公开静态内容可走 PublicStatic 免许可批次"
    );
    ensure!(!entries.is_empty(), "没有可导出的文件内容");
    let mut files = BTreeMap::new();
    for (name, bytes) in entries {
        ensure!(!name.is_empty(), "导出文件名不能为空");
        ensure!(
            files.insert(name.clone(), bytes).is_none(),
            "导出文件名重复：{name}"
        );
    }
    let origins = files.keys().map(|k| (k.clone(), k.clone())).collect();
    Ok(SealedBatch {
        files,
        origins,
        permit: None,
        protection_kind: BatchProtection::PublicStatic,
        pre_encrypted: Vec::new(),
    })
}

/// 后台批量封装：先做作用域与凭据校验，再在内存里完成全部加密（或凭许可确认明文），
/// 任一条目失败都不产生部分密文结果。调用方随后把 `SealedBatch` 交给 Sink 写出。
pub(crate) fn seal_batch(
    entries: Vec<(String, Vec<u8>)>,
    mode: SealMode,
    archive_name: &str,
    key: Option<&ExportKey>,
    permit: Option<PlaintextPermit>,
    on_medium: bool,
) -> Result<SealedBatch> {
    ensure!(!entries.is_empty(), "没有可导出的文件内容");
    match mode {
        SealMode::Plaintext => {
            let permit = permit.context("明文导出缺少有效的明文风险确认许可")?;
            permit.verify_for(on_medium)?;
            let mut files = BTreeMap::new();
            for (name, bytes) in entries {
                ensure!(!name.is_empty(), "导出文件名不能为空");
                ensure!(
                    files.insert(name.clone(), bytes).is_none(),
                    "导出文件名重复：{name}"
                );
            }
            let origins = files.keys().map(|k| (k.clone(), k.clone())).collect();
            Ok(SealedBatch {
                files,
                origins,
                permit: Some(permit),
                protection_kind: BatchProtection::Plaintext,
                pre_encrypted: Vec::new(),
            })
        }
        SealMode::Archive7z => {
            let key = key.context("加密导出缺少导出密码凭据")?;
            key.check_scope()?;
            let bytes = encode_archive_memory(entries, key.password_text())?;
            key.check_scope()?;
            let mut files = BTreeMap::new();
            let name = format!("{}.7z", archive_name.trim_end_matches(".7z"));
            files.insert(name, bytes);
            let mut origins = BTreeMap::new();
            if let Some(k) = files.keys().next() {
                origins.insert(k.clone(), k.clone());
            }
            Ok(SealedBatch {
                files,
                origins,
                permit: None,
                protection_kind: BatchProtection::Encrypted,
                pre_encrypted: Vec::new(),
            })
        }
        SealMode::NativeFile => {
            let protection = key
                .and_then(ExportKey::protection)
                .context("原生文件加密需要导出密码凭据")?;
            protection.check_slot()?;
            let mut files = BTreeMap::new();
            let mut origins = BTreeMap::new();
            let mut pre_encrypted = Vec::new();
            for (name, bytes) in entries {
                let path = Path::new(&name);
                let ext_is_pdf = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
                let already_encrypted = ext_is_pdf
                    && lopdf::Document::load_metadata_mem(&bytes).is_ok_and(|meta| meta.encrypted);
                let (target, encoded) = if already_encrypted {
                    pre_encrypted.push(name.clone());
                    (path.to_path_buf(), bytes)
                } else {
                    protection.encode(path, &bytes)?
                };
                let key = target.to_string_lossy().replace('\\', "/");
                ensure!(!key.is_empty(), "导出文件名不能为空");
                ensure!(
                    files.insert(key.clone(), encoded).is_none(),
                    "导出文件名冲突：{key}"
                );
                origins.insert(key, name.replace('\\', "/"));
            }
            protection.check_slot()?;
            Ok(SealedBatch {
                files,
                origins,
                permit: None,
                protection_kind: BatchProtection::Encrypted,
                pre_encrypted,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::pipeline::archive7z::SEVEN_Z_MAGIC;
    use lopdf::{Object, Stream, dictionary};
    use sevenz_rust2::{ArchiveReader, Password};

    const PASSWORD: &str = "Jade!River7Cloud";

    fn sample_pdf() -> Vec<u8> {
        let mut doc = lopdf::Document::with_version("1.7");
        let pages = doc.new_object_id();
        let stream = doc.add_object(Stream::new(
            dictionary! {},
            b"BT (seal-test) Tj ET".to_vec(),
        ));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 300.into()],
            "Contents" => stream,
        });
        doc.objects.insert(
            pages,
            dictionary! {"Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1}
                .into(),
        );
        let root = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages});
        doc.trailer.set("Root", root);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    fn read_7z_entry(bytes: &[u8], name: &str) -> Vec<u8> {
        assert!(bytes.starts_with(SEVEN_Z_MAGIC));
        let mut reader = ArchiveReader::new_with_memory_limit(
            Cursor::new(bytes.to_vec()),
            Password::from(PASSWORD),
            64 * 1024,
        )
        .unwrap();
        reader.read_file(name).unwrap()
    }

    #[test]
    fn pdf_and_office_native_sealing_keep_extensions() {
        let pdf = sample_pdf();
        let (target, sealed_pdf) = encode_entry(Path::new("发文.pdf"), &pdf, PASSWORD).unwrap();
        assert_eq!(target, Path::new("发文.pdf"));
        assert!(
            lopdf::Document::load_metadata_mem(&sealed_pdf)
                .unwrap()
                .encrypted
        );

        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(
            "[Content_Types].xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        std::io::Write::write_all(&mut zip, b"<Types/>").unwrap();
        let office = zip.finish().unwrap().into_inner();
        for ext in ["docx", "xlsx", "wps"] {
            let (target, sealed) =
                encode_entry(Path::new(&format!("公文.{ext}")), &office, PASSWORD).unwrap();
            assert_eq!(target.extension().unwrap(), ext);
            assert_eq!(
                &sealed[..4],
                b"\xd0\xcf\x11\xe0",
                "Office Agile 应为 CFB 容器"
            );
            assert_eq!(
                office_crypto::decrypt_from_bytes(sealed, PASSWORD).unwrap(),
                office
            );
        }
    }

    #[test]
    fn ofd_text_and_zip_are_sealed_into_seven_z() {
        let (target, ofd_7z) =
            encode_entry(Path::new("电子公文.ofd"), b"ofd-content", PASSWORD).unwrap();
        assert_eq!(target, Path::new("电子公文.ofd.7z"));
        assert_eq!(read_7z_entry(&ofd_7z, "电子公文.ofd"), b"ofd-content");

        let (target, md_7z) =
            encode_entry(Path::new("成果.md"), "# 正文".as_bytes(), PASSWORD).unwrap();
        assert_eq!(target, Path::new("成果.7z"));
        assert_eq!(read_7z_entry(&md_7z, "成果.md"), "# 正文".as_bytes());

        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("模板/main.typ", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, b"#let title = 1").unwrap();
        zip.add_directory("模板/空目录/", zip::write::SimpleFileOptions::default())
            .unwrap();
        let source_zip = zip.finish().unwrap().into_inner();
        let (target, zip_7z) =
            encode_entry(Path::new("公文-Typst包.zip"), &source_zip, PASSWORD).unwrap();
        assert_eq!(target, Path::new("公文-Typst包.7z"));
        assert_eq!(read_7z_entry(&zip_7z, "模板/main.typ"), b"#let title = 1");
    }
}
