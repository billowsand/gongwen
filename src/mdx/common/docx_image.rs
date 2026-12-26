//! DOCX 图片读取、格式转换和等比缩放。

use crate::document::figure_size;
use anyhow::{Context, Result};
use docx_rs::Pic;
use image::GenericImageView;
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// Word DrawingML 使用 EMU；docx-rs 按 96 DPI 把像素换算为 9525 EMU。
pub const EMU_PER_PIXEL: u32 = 9_525;

/// 读取本地图片，统一转成 DOCX 可稳定嵌入的 PNG，并在超宽时等比缩放。
pub fn load(url: &str, base_dir: &Path, max_width_emu: u32) -> Result<Pic> {
    let (mut pic, _) = decode(url, base_dir)?;
    let (width_emu, height_emu) = pic.size;
    if width_emu > max_width_emu {
        let scaled_height =
            ((u64::from(height_emu) * u64::from(max_width_emu)) / u64::from(width_emu)) as u32;
        pic = pic.size(max_width_emu, scaled_height.max(1));
    }
    Ok(pic)
}

/// 研究报告的插图：宽度按 [`figure_size::width_fraction`] 定，与 TeX 和预览
/// 同一规则；`text_width_emu` 是版心宽。
pub fn load_research(url: &str, base_dir: &Path, text_width_emu: u32) -> Result<Pic> {
    let (pic, source) = decode(url, base_dir)?;
    let (width_px, height_px) = pic.size;
    let (path, _) = split_pdf_page(url)?;
    let fraction = figure_size::width_fraction_for_path(source, Path::new(path));
    let width = (f64::from(text_width_emu) * fraction).round() as u32;
    let height = (f64::from(width) * f64::from(height_px) / f64::from(width_px)).round() as u32;
    Ok(pic.size(width.max(1), height.max(1)))
}

/// 读图并转成 PNG，一并交回定宽用的原始尺寸：位图是像素，PDF 是页面尺寸
/// （读不出页面尺寸时拿栅格化后的像素当比例用，照样按矢量图算）。
fn decode(url: &str, base_dir: &Path) -> Result<(Pic, figure_size::FigureSource)> {
    if url.starts_with("http://") || url.starts_with("https://") {
        anyhow::bail!("DOCX 暂不下载远程图片 '{url}'");
    }

    let (path_url, pdf_page) = split_pdf_page(url)?;
    let path = resolve_path(path_url, base_dir);
    let raw = crate::memory_io::read(&path)
        .with_context(|| format!("读取图片 {} 失败", path.display()))?;
    // 扩展名或 %PDF- 文件头任一命中都按 PDF 处理：资源库引用没有扩展名，
    // 导入改名后的 PDF 扩展名也可能不准。统一走进程内 hayro 渲染（200 DPI），
    // 不再回退 Poppler 外部进程或写临时文件。
    let pdf = is_pdf(&path) || raw.starts_with(b"%PDF-");
    let bytes = if pdf {
        crate::pdf_image::png(&raw, pdf_page.unwrap_or(1)).with_context(|| {
            format!(
                "渲染 PDF 插图 {} 第 {} 页失败",
                path.display(),
                pdf_page.unwrap_or(1)
            )
        })?
    } else {
        raw
    };
    let image = image::load_from_memory(&bytes)
        .with_context(|| format!("无法识别图片格式 {}", path.display()))?;
    let (width_px, height_px) = image.dimensions();
    if width_px == 0 || height_px == 0 {
        anyhow::bail!("图片尺寸无效 {}", path.display());
    }

    let mut png = Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .with_context(|| format!("转换图片 {} 为 PNG 失败", path.display()))?;

    let source = if pdf {
        figure_size::probe(&path, pdf_page).unwrap_or(figure_size::FigureSource::Vector {
            width: f64::from(width_px),
            height: f64::from(height_px),
        })
    } else {
        figure_size::FigureSource::Raster {
            width_px,
            height_px,
        }
    };
    Ok((
        Pic::new_with_dimensions(png.into_inner(), width_px, height_px),
        source,
    ))
}

/// PDF 图片默认使用第一页；`file.pdf#page=2` 可选择其他页。
pub(crate) fn split_pdf_page(url: &str) -> Result<(&str, Option<u32>)> {
    let Some((path, page_text)) = url.rsplit_once("#page=") else {
        return Ok((url, None));
    };
    let page = page_text
        .parse::<u32>()
        .with_context(|| format!("PDF 页码无效 '{page_text}'（来源：{url}）"))?;
    if page == 0 {
        anyhow::bail!("PDF 页码必须从 1 开始（来源：{url}）");
    }
    Ok((path, Some(page)))
}

fn is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

fn resolve_path(url: &str, base_dir: &Path) -> PathBuf {
    let clean = url.trim().trim_matches(|ch| ch == '<' || ch == '>');
    let path = Path::new(clean);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_and_scales_png() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        let image = image::DynamicImage::new_rgb8(100, 20);
        image.save(&path).unwrap();

        let pic = load("wide.png", dir.path(), 10 * EMU_PER_PIXEL).unwrap();
        assert_eq!(pic.size, (10 * EMU_PER_PIXEL, 2 * EMU_PER_PIXEL));
        assert!(!pic.image.is_empty());
    }

    /// 研究报告的插图按版心宽的档位定宽、等比定高，与 TeX 的 `width=0.8\textwidth` 一致。
    #[test]
    fn research_figures_take_the_width_step_of_the_text_block() {
        let dir = tempfile::tempdir().unwrap();
        image::DynamicImage::new_rgb8(1200, 1200)
            .save(dir.path().join("square.png"))
            .unwrap();
        let text_width = 5_616_000;
        let pic = load_research("square.png", dir.path(), text_width).unwrap();
        assert_eq!(pic.size, (4_492_800, 4_492_800));
    }

    #[test]
    fn missing_image_is_an_error() {
        let error = load("missing.png", Path::new("."), 100).unwrap_err();
        assert!(error.to_string().contains("读取图片"));
    }

    #[test]
    fn parses_pdf_page_fragment() {
        assert_eq!(
            split_pdf_page("figures/a.pdf").unwrap(),
            ("figures/a.pdf", None)
        );
        assert_eq!(
            split_pdf_page("figures/a.pdf#page=3").unwrap(),
            ("figures/a.pdf", Some(3))
        );
        assert!(split_pdf_page("a.pdf#page=0").is_err());
        assert!(split_pdf_page("a.pdf#page=x").is_err());
    }

    #[test]
    fn research_docx_image_loader_has_no_external_process_fallback() {
        let src = include_str!("docx_image.rs");
        assert!(!src.contains(concat!("pdfto", "cairo")));
        assert!(!src.contains(concat!("pdfto", "ppm")));
        assert!(!src.contains(concat!("Command::", "new")));
    }

    #[test]
    fn recognizes_pdf_extension_case_insensitively() {
        assert!(is_pdf(Path::new("figure.PDF")));
        assert!(!is_pdf(Path::new("figure.png")));
    }

    fn minimal_pdf() -> Vec<u8> {
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![0usize];
        let objects: [&[u8]; 4] = [
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 4 0 R >>",
            b"<< /Length 44 >>\nstream\n0 0 1 rg 20 20 160 260 re f\nendstream",
        ];
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            bytes.extend_from_slice(object);
            bytes.extend_from_slice(b"\nendobj\n");
        }
        let xref = bytes.len();
        bytes.extend_from_slice(format!("xref\n0 {}\n", offsets.len()).as_bytes());
        bytes.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets.iter().skip(1) {
            bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        bytes.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                offsets.len()
            )
            .as_bytes(),
        );
        bytes
    }

    #[test]
    fn pdf_magic_bytes_route_extensionless_and_misnamed_figures_in_memory() {
        use std::collections::HashMap;
        use std::sync::Arc;

        let base = PathBuf::from("gongwen-memory-test");
        let pdf = std::sync::Arc::new(minimal_pdf());
        let files = HashMap::from([
            (base.join("images/scan.pdf"), Arc::clone(&pdf)),
            (base.join("images/scan-noext"), Arc::clone(&pdf)),
            (base.join("images/renamed.png"), pdf),
        ]);
        let scope = crate::memory_io::MemoryFiles::new(files);
        let (plain, extless, misnamed) = scope.run(|| {
            let w = 5_616_000;
            let p1 = load_research("images/scan.pdf", &base, w).unwrap();
            let p2 = load_research("images/scan-noext#page=1", &base, w).unwrap();
            let p3 = load_research("images/renamed.png", &base, w).unwrap();
            (p1, p2, p3)
        });
        assert_eq!(plain.size, extless.size);
        assert_eq!(plain.size, misnamed.size);
        assert!(!plain.image.is_empty());
    }

    #[test]
    fn disk_pdf_figures_render_in_process_and_clamp_out_of_range_page() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("disk.pdf"), minimal_pdf()).unwrap();
        let base = load_research("disk.pdf", dir.path(), 5_616_000).unwrap();
        let out_of_range = load_research("disk.pdf#page=99", dir.path(), 5_616_000).unwrap();
        assert_eq!(base.size, out_of_range.size);
        assert_eq!(base.image, out_of_range.image);
    }
}
