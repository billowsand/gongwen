//! PDF → OFD（GB/T 33190-2016）。
//!
//! 不重新排一套 OFD 布局：本应用已经有 Typst 排好的固定版面，这里把那份 PDF
//! 读成 Fixed IR 再写 OFD。OFD 仍保留文字对象与内嵌字体，不是整页图片。
//!
//! 版式：公文等文种与 PDF 完全一致（直接复用同一份 PDF）；研究报告的 OFD 要换
//! 西文字体（见下），分页可能与正式 PDF 略有出入。
//!
//! 已知限制（与 `ofdbox-folio 0.0.1` 一致）：
//! - 只可靠支持 TrueType/TrueType Collection 字体。CFF/OTF（CID Type 0C）会被
//!   写成裸 CFF 表，独立 OFD 阅读器缺字或字距错位；排版前会把设置里选的 OTF
//!   字体回落到内置方正 TTF（见 [`truetype_font_config`]），写包前再兜底拒绝。
//! - 研究报告的 TeX Gyre Termes 是 CFF，排版 OFD 时改用方正书宋西文字面
//!   （见 `export::typst::research::compile_pdf_for_ofd`）。
//! - 不支持填充图案/网格渐变、附件、链接和模板页；公文正文不使用这些。

use crate::models::{FontChoice, FontConfig, FontRole};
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
            "OFD 导出遇到无法转换的 CFF/OTF 字形（{name}）。\
             已尝试回落内置方正 TTF，仍失败请改用 TTF 字体或先导出 PDF"
        );
    }
    Ok(())
}

fn is_truetype(data: &[u8]) -> bool {
    data.starts_with(&[0, 1, 0, 0]) || data.starts_with(b"true") || data.starts_with(b"ttcf")
}

/// 当前字体配置排出的 PDF 是否全为 TrueType 字形。为真时 `export_artifacts`
/// 可以直接拿已排好的 PDF 转 OFD，省一次排版；只看用户选的本机字体，内置字体
/// 都是 TTF。判断按文件头，真正嵌入的字形数据写包前还会再核一次。
pub(crate) fn fonts_are_truetype(fonts: &FontConfig) -> bool {
    FontRole::ALL.iter().all(|role| {
        if *role == FontRole::Bold && !fonts.uses_dedicated_bold_font() {
            return true;
        }
        fonts
            .active(*role)
            .is_none_or(|choice| font_path_is_truetype(choice.path.trim()))
    })
}

/// OFD 排版用字体配置：把设置里选的 CFF/OTF 字体清空，让 `font_set` 回落到
/// 内置方正 TTF，而不是带着 OTF 排完再在写包时失败。内置字体本身都是 TTF。
pub(crate) fn truetype_font_config(fonts: &FontConfig) -> FontConfig {
    let mut fonts = fonts.clone();
    for role in FontRole::ALL {
        if role == FontRole::Bold && !fonts.uses_dedicated_bold_font() {
            continue;
        }
        let choice = fonts.choice_mut(role);
        if choice.is_set() && !font_path_is_truetype(choice.path.trim()) {
            *choice = FontChoice::default();
        }
    }
    fonts
}

fn font_path_is_truetype(path: &str) -> bool {
    use std::io::Read as _;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).is_ok() && is_truetype(&magic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::FontChoice;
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
    fn otf_fonts_fall_back_to_bundled_truetype() {
        let dir = tempfile::tempdir().unwrap();
        let otf = dir.path().join("body.otf");
        std::fs::write(&otf, b"OTTO\x00\x00\x00\x00").unwrap();
        let ttf = dir.path().join("body.ttf");
        std::fs::write(&ttf, [0u8, 1, 0, 0, 0]).unwrap();

        let mut fonts = FontConfig {
            use_system_fonts: true,
            ..Default::default()
        };
        fonts.body = FontChoice {
            family: "Body".into(),
            display: "Body".into(),
            path: otf.to_string_lossy().into_owned(),
        };
        assert!(!fonts_are_truetype(&fonts), "OTF 正文字体不算 TrueType");
        assert!(
            !truetype_font_config(&fonts).body.is_set(),
            "OTF 字体应清空，让排版回落到内置方正 TTF"
        );

        fonts.body.path = ttf.to_string_lossy().into_owned();
        assert!(fonts_are_truetype(&fonts), "TTF 正文字体可直接复用 PDF");
        assert!(
            truetype_font_config(&fonts).body.is_set(),
            "TTF 字体应原样保留，不能误回落"
        );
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
