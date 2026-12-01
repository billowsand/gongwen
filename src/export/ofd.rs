//! PDF → OFD（GB/T 33190-2016）。
//!
//! 不重新排一套 OFD 布局：本应用已经有 Typst 排好的固定版面，这里把那份 PDF
//! 读成 Fixed IR 再写 OFD，版式与 PDF 完全一致。OFD 仍保留文字对象与内嵌字体，
//! 不是整页图片。
//!
//! 已知限制（与 `ofdbox-folio 0.0.1` 一致）：
//! - 只可靠支持 TrueType/TrueType Collection 字体。CFF/OTF（CID Type 0C）会被
//!   写成裸 CFF 表，独立 OFD 阅读器缺字或字距错位；这里在写包前直接拒绝。
//! - 研究报告的 TeX Gyre Termes 是 CFF，排版 OFD 时改用方正书宋西文字面
//!   （见 `export::typst::research::compile_pdf_for_ofd`）。
//! - 不支持填充图案/网格渐变、附件、链接和模板页；公文正文不使用这些。

use anyhow::{Context, Result, bail};
use ofdbox_folio_ir::{DocumentSource, FixedDocument};
use ofdbox_folio_ofd::{OfdWriteOptions, write_fixed};
use ofdbox_folio_pdf::{PdfDocument, PdfReadOptions};

/// 把 Typst 排出的 PDF 转成 OFD 字节。输入只在内存中使用。
pub(crate) fn convert_pdf(pdf: Vec<u8>) -> Result<Vec<u8>> {
    let mut source =
        PdfDocument::open_bytes(pdf, PdfReadOptions::default()).context("无法读取排版 PDF")?;
    let pages = source.page_count();
    if pages == 0 {
        bail!("排版 PDF 没有页面，无法导出 OFD");
    }
    let mut fixed = FixedDocument::default();
    for index in 0..pages {
        let page = source
            .load_page(index)
            .with_context(|| format!("无法读取 PDF 第 {} 页", index + 1))?;
        fixed.pages.push(page);
    }
    fixed.resources = source.resources().clone();
    ensure_truetype_fonts(&fixed)?;
    write_fixed(
        &fixed,
        &OfdWriteOptions {
            creator: concat!("公文助手 ", env!("CARGO_PKG_VERSION")).into(),
            ..Default::default()
        },
    )
    .context("无法写出 OFD")
}

/// `ofdbox-folio-ofd` 只对 TrueType 做子集化。CFF 会被原样写成 `.ttf`，
/// 阅读器拿到的是裸 CFF 表，必须在这里拦住，不能等用户看到缺字。
fn ensure_truetype_fonts(document: &FixedDocument) -> Result<()> {
    for font in document.resources.fonts() {
        if is_truetype(&font.data) {
            continue;
        }
        let name = font
            .font_name
            .as_deref()
            .or(font.family.as_deref())
            .unwrap_or("未知字体");
        bail!(
            "OFD 导出暂不支持 CFF/OTF 字体（{name}）。请改用 TTF 字体，或先导出 PDF；\
             研究报告的 OFD 会自动用方正书宋西文字面替代"
        );
    }
    Ok(())
}

fn is_truetype(data: &[u8]) -> bool {
    data.starts_with(&[0, 1, 0, 0]) || data.starts_with(b"true") || data.starts_with(b"ttcf")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ofdbox_folio_ofd::{OfdDocument, OfdReadOptions};

    fn fixture_pdf() -> &'static [u8] {
        include_bytes!("../../tests/fixtures/import/08-fangxun-notice.pdf")
    }

    #[test]
    fn detects_truetype_and_rejects_cff() {
        assert!(is_truetype(&[0, 1, 0, 0, 0]));
        assert!(is_truetype(b"true"));
        assert!(is_truetype(b"ttcf"));
        assert!(!is_truetype(b"OTTO"));
        // 裸 CFF 表头：major=1、minor=0、hdrSize=4、offSize=4。
        assert!(!is_truetype(&[1, 0, 4, 4]));
    }

    #[test]
    fn typst_pdf_converts_to_searchable_ofd() {
        let ofd = convert_pdf(fixture_pdf().to_vec()).expect("样例 PDF 应能转成 OFD");
        assert!(ofd.starts_with(b"PK"), "OFD 是 ZIP 容器");

        let mut document =
            OfdDocument::open_bytes(ofd, OfdReadOptions::default()).expect("OFD 应能被回读");
        assert_eq!(document.page_count(), 2);
        let page = document.load_page(0).expect("第一页应能读出");
        assert!(
            page.text.plain_text().contains("防汛"),
            "OFD 文本层应保留正文"
        );
    }
}
