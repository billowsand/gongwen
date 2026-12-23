//! 容器魔数嗅探：文件后缀只用于对话框过滤与提示，不再用来路由解密/解包逻辑。

use std::io::Cursor;

use crate::export::pipeline::archive7z::SEVEN_Z_MAGIC;
use crate::export::protection::office::COMPOUND_MAGIC;

const ZIP_MAGICS: [&[u8; 4]; 3] = [b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"];

/// 按文件头识别的容器类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContainerKind {
    SevenZ,
    /// 普通 ZIP 或未加密的 OOXML（docx/xlsx）。
    Zip,
    /// CFB 复合文档：可能是 Office Agile 加密包，也可能是旧版 `.doc`/`.xls`。
    OfficeCompound,
    Pdf,
    Text,
    Unknown,
}

/// 识别原始字节所属的容器类别。
pub(crate) fn probe_kind(bytes: &[u8]) -> ContainerKind {
    if bytes.starts_with(SEVEN_Z_MAGIC) {
        return ContainerKind::SevenZ;
    }
    if ZIP_MAGICS.iter().any(|magic| bytes.starts_with(*magic)) {
        return ContainerKind::Zip;
    }
    if bytes.starts_with(&COMPOUND_MAGIC) {
        return ContainerKind::OfficeCompound;
    }
    if bytes.starts_with(b"%PDF-") {
        return ContainerKind::Pdf;
    }
    if is_probably_text(bytes) {
        return ContainerKind::Text;
    }
    ContainerKind::Unknown
}

fn is_probably_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let prefix = &bytes[..bytes.len().min(64 * 1024)];
    if prefix.contains(&0) {
        return false;
    }
    // 大文件按前缀截断可能恰好切在多字节 UTF-8 字符中间：仅末尾不足一个字符时不算失败。
    match std::str::from_utf8(prefix) {
        Ok(_) => true,
        Err(error) => {
            error.error_len().is_none() && error.valid_up_to() >= prefix.len().saturating_sub(3)
        }
    }
}

pub(crate) fn is_office_encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(&COMPOUND_MAGIC)
}

/// CFB 复合文档是否为 Office Agile 加密包（同时含 `/EncryptionInfo` 与 `/EncryptedPackage`）。
/// 旧版二进制 `.doc`/`.xls` 同为 CFB 但没有这两条流，据此区分而不误判。
pub(crate) fn is_office_agile_encrypted(bytes: &[u8]) -> bool {
    if !is_office_encrypted(bytes) {
        return false;
    }
    let Ok(mut compound) = cfb::CompoundFile::open(Cursor::new(bytes)) else {
        return false;
    };
    compound.open_stream("/EncryptionInfo").is_ok()
        && compound.open_stream("/EncryptedPackage").is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_probes_in_priority_order() {
        assert_eq!(probe_kind(b"7z\xbc\xaf\x27\x1c..."), ContainerKind::SevenZ);
        assert_eq!(probe_kind(b"PK\x03\x04rest"), ContainerKind::Zip);
        assert_eq!(probe_kind(b"PK\x05\x06empty"), ContainerKind::Zip);
        assert_eq!(probe_kind(b"%PDF-1.7\n"), ContainerKind::Pdf);
        assert_eq!(probe_kind("公文正文".as_bytes()), ContainerKind::Text);
        assert_eq!(
            probe_kind(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1, 0, 1]),
            ContainerKind::OfficeCompound
        );
        assert_eq!(
            probe_kind(&[0xff, 0xfe, 0x00, 0x01, 0x00]),
            ContainerKind::Unknown
        );
        // 改名的后缀不影响魔数判断。
        assert_eq!(probe_kind(b"7z\xbc\xaf\x27\x1crest"), ContainerKind::SevenZ);
    }
}
