//! 单条目纯内存保护封装：把原先 `Protection::encode` 内的编码分发收进纯逻辑层。
//!
//! 当前入口仍按目标扩展名决定原生加密或转 7z，以保持与第 1 期前完全一致的
//! 文件命名和密码格式；第 3 期接入统一向导后再由显式 `SealMode` 驱动，
//! 本函数届时作为 `SealMode` 已解析完成后的执行器使用。

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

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
