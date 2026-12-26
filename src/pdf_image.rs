//! Word 插图用的 PDF → PNG：进程内渲染，输入及中间图均不落盘。
use anyhow::{Context, Result, ensure};
use hayro::{
    RenderCache,
    hayro_interpret::{InterpreterSettings, hayro_syntax::Pdf},
    vello_cpu::color::palette::css::WHITE,
};

/// 页码从 1 起；0 或越界都回到第一页，返回值是 0 起的下标。
///
/// 页码锚是给用户写的，写错不该让整份成品失败：预览、Word、Typst 都按这条
/// 规则回落到第一页，不 panic。空文档返回 0，由调用方先拒绝。
pub(crate) fn clamp_page(total_pages: usize, page: u32) -> usize {
    if total_pages == 0 {
        return 0;
    }
    let requested = (page as usize).max(1);
    if requested > total_pages {
        0
    } else {
        requested - 1
    }
}

/// PDF 的总页数；结构损坏或没有页面时报错。Typst 排版前用它校验 `#page=N`。
pub(crate) fn page_count(bytes: &[u8]) -> Result<u32> {
    let bytes = crate::export::protection::pdf_for_use(bytes.to_vec())
        .map_err(|error| anyhow::anyhow!("无法打开加密 PDF 插图：{error:#}"))?;
    let pdf = Pdf::new(bytes).map_err(|error| anyhow::anyhow!("无法解析 PDF 插图：{error:?}"))?;
    let pages = pdf.pages().len();
    ensure!(pages > 0, "PDF 插图没有可显示的页面");
    Ok(pages as u32)
}

pub(crate) fn png(bytes: &[u8], page: u32) -> Result<Vec<u8>> {
    png_with_page(bytes, page).map(|(png, _)| png)
}

/// 同 [`png`]，并返回实际使用的页码（从 1 起）：越界页回落到第一页。
pub(crate) fn png_with_page(bytes: &[u8], page: u32) -> Result<(Vec<u8>, u32)> {
    let bytes = crate::export::protection::pdf_for_use(bytes.to_vec())
        .map_err(|error| anyhow::anyhow!("无法打开加密 PDF 插图：{error:#}"))?;
    let pdf = Pdf::new(bytes).map_err(|error| anyhow::anyhow!("无法解析 PDF 插图：{error:?}"))?;
    let pages = pdf.pages();
    ensure!(!pages.is_empty(), "PDF 插图没有可显示的页面");
    let index = clamp_page(pages.len(), page);
    let Some(page) = pages.get(index) else {
        anyhow::bail!("PDF 插图页码超出范围");
    };
    let (width, height) = page.render_dimensions();
    ensure!(
        width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0,
        "PDF 插图尺寸无效"
    );
    // 与旧 Poppler 路径同为 200 DPI；限制超大页面，避免解码炸弹。
    let scale = (200.0_f32 / 72.0)
        .min(8192.0 / width.max(height))
        .min((24_000_000.0 / (f64::from(width) * f64::from(height))).sqrt() as f32);
    let pixmap = hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let image = image::RgbaImage::from_raw(
        u32::from(pixmap.width()),
        u32::from(pixmap.height()),
        pixmap.data_as_u8_slice().to_vec(),
    )
    .context("PDF 插图像素长度无效")?;
    let mut output = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut output, image::ImageFormat::Png)?;
    Ok((output.into_inner(), (index + 1) as u32))
}
