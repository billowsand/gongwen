//! Typst 引擎的导出：公文排成 PDF（研究报告见子模块 `research`）。
//!
//! 解析、编号、标题与表格排布的判定都在 Rust 侧，产出给 `assets/typst/gongwen.typ`
//! 的数据（见 `data`），再交给进程内的 `typst_engine` 排版。不生成任何中间文件；
//! 插图直接按用户目录解析、原样嵌入。

pub(crate) mod body;
pub(crate) mod data;
mod frame;
#[cfg(test)]
mod injection_tests;
mod math;
pub(crate) mod package;
pub(crate) mod receipt;
pub(crate) mod research;
pub(crate) mod research_body;
mod research_redline;
#[cfg(test)]
mod research_sample_tests;
pub(crate) mod runs;
#[cfg(test)]
mod sample_tests;
pub(crate) mod transmit;

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result};

use crate::models::{DraftInput, FontConfig, NumberingConfig};
use crate::typst_engine::{self, TypstJob, TypstOutcome};
use crate::units::UnitDisplay;
use crate::visual_diff::ElementMarks;
use data::{Block, Doc};

/// 生成模板数据（JSON）。`markdown` 里的 Mermaid 围栏须已物化成图片引用。
/// 只在对照测试里落盘查看用。
#[cfg(test)]
pub(crate) fn document_json(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    numbering: &NumberingConfig,
    elements: &ElementMarks,
    fonts: typst_engine::FontFamilies,
) -> Result<String> {
    let doc = frame::document(input, markdown, display, numbering, elements, fonts);
    serde_json::to_string(&doc).context("无法序列化 Typst 文档数据")
}

/// 去掉找不到文件的插图，返回被去掉的引用。TeX 路径下缺图同样不进 PDF；这里
/// 不让一张丢失的图拖垮整份排版，改由调用方提示。
fn drop_missing_images(doc: &mut Doc, exists: impl Fn(&str) -> bool) -> Vec<String> {
    let mut missing = Vec::new();
    let mut keep = |block: &Block| match block {
        Block::Image { src, .. } => {
            // 图片可能已进稿件库的资源表（逻辑引用 `images/<uuid>`），存在性
            // 判断必须走资源层；外部基准目录与旧文件仍回退到磁盘读取。
            let ok = exists(src);
            if !ok {
                missing.push(src.clone());
            }
            ok
        }
        _ => true,
    };
    doc.body.retain(&mut keep);
    for attachment in &mut doc.attachments {
        attachment.blocks.retain(&mut keep);
    }
    missing
}

/// 页码越界的 PDF 插图回落到第一页并回报；位图没有页的概念，交给模板忽略。
///
/// Typst 的 `image(page:)` 对越界页会直接让整份排版失败，这里在交给模板前
/// 先按实际页数把它改回第一页，和预览、Word 保持同一口径。
fn clamp_image_pages(doc: &mut Doc, mut load: impl FnMut(&str) -> Option<Vec<u8>>) -> Vec<String> {
    fn clamp_block(
        block: &mut Block,
        load: &mut impl FnMut(&str) -> Option<Vec<u8>>,
        warnings: &mut Vec<String>,
    ) {
        let Block::Image { src, page, .. } = block else {
            return;
        };
        let Some(requested) = *page else {
            return;
        };
        let Some(bytes) = load(src.as_str()) else {
            return;
        };
        if !bytes.starts_with(b"%PDF-") {
            return;
        }
        let Ok(count) = crate::pdf_image::page_count(&bytes) else {
            return;
        };
        if requested > count {
            warnings.push(format!(
                "PDF 插图页码超出范围，已按第一页排版：{src}（#page={requested}，共 {count} 页）"
            ));
            *page = None;
        }
    }

    let mut warnings = Vec::new();
    for block in &mut doc.body {
        clamp_block(block, &mut load, &mut warnings);
    }
    for attachment in &mut doc.attachments {
        for block in &mut attachment.blocks {
            clamp_block(block, &mut load, &mut warnings);
        }
    }
    warnings
}

/// 在内存中排版 PDF。插图按 `base_dir` 解析（正常是用户配置目录），不创建正文临时文件。
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_pdf_with_base(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    elements: &ElementMarks,
    base_dir: &Path,
) -> Result<TypstOutcome> {
    let prepared = prepare(
        input, markdown, display, fonts, numbering, elements, base_dir,
    )?;
    compile_prepared(prepared, base_dir, HashMap::new())
}

fn compile_prepared(
    (doc, set, warnings): (Doc, typst_engine::FontSet, Vec<String>),
    base_dir: &Path,
    files: HashMap<String, Vec<u8>>,
) -> Result<TypstOutcome> {
    let data = serde_json::to_string(&doc).context("无法序列化 Typst 文档数据")?;
    let mut job = TypstJob::official(data, base_dir);
    job.files = files;
    let mut outcome = typst_engine::compile(&job, &set)?;
    outcome.warnings.splice(0..0, warnings);
    Ok(outcome)
}

/// 排版并写出 PDF；只有调用方明确选择的输出路径会落盘。
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_pdf_with_base(
    path: &Path,
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    elements: &ElementMarks,
    base_dir: &Path,
) -> Result<TypstOutcome> {
    let outcome = compile_pdf_with_base(
        input, markdown, display, fonts, numbering, elements, base_dir,
    )?;
    std::fs::write(path, &outcome.pdf)
        .with_context(|| format!("无法写入 PDF：{}", path.display()))?;
    Ok(outcome)
}

/// 状态栏按单份稿件数页，份号和版记印数保留，仅省去重复排出的其它份。
pub(crate) fn page_count(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
) -> Result<usize> {
    let base = crate::storage::config_dir()?;
    page_count_with_base(input, markdown, display, fonts, numbering, &base)
}

fn page_count_with_base(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    base: &Path,
) -> Result<usize> {
    let (mut doc, set, _) = prepare(
        input,
        markdown,
        display,
        fonts,
        numbering,
        &Default::default(),
        base,
    )?;
    doc.copies.truncate(1);
    let data = serde_json::to_string(&doc).context("无法序列化 Typst 文档数据")?;
    typst_engine::page_count(&TypstJob::official(data, base), &set)
}

#[cfg(test)]
mod page_count_tests;

/// 导出 Typst 包用的模板数据。不装本机字体集（省掉上百兆字体读取）：字体角色先填
/// 占位名，打包时整体替换成便携字体表；缺图与越界页码按 PDF 导出口径处理并回报。
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_package(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    numbering: &NumberingConfig,
    elements: &ElementMarks,
    base_dir: &Path,
) -> Result<(String, String, Vec<String>)> {
    // 物化与插图解析用同一个 base：真机是配置目录；样张 / 测试用临时目录时
    // Mermaid 缓存也落在那里，不会被当成缺图略过。
    let rendered = materialize_diagrams(base_dir, markdown)?;
    let mut doc = frame::document(
        input,
        &rendered,
        display,
        numbering,
        elements,
        package::placeholder_fonts(),
    );
    let missing = drop_missing_images(&mut doc, |src| {
        crate::images::exists_from_base(base_dir, src)
    });
    let mut warnings = missing
        .into_iter()
        .map(|src| format!("插图文件不存在，已略过：{src}"))
        .collect::<Vec<_>>();
    warnings.extend(clamp_image_pages(&mut doc, |src| {
        crate::images::read_from_base(base_dir, src).ok()
    }));
    let data = serde_json::to_string(&doc).context("无法序列化 Typst 文档数据")?;
    Ok((rendered, data, warnings))
}

fn materialize_diagrams(base_dir: &Path, markdown: &str) -> Result<String> {
    crate::mermaid::materialize_with_base(
        base_dir,
        markdown,
        crate::mermaid::Style::Official,
        crate::mermaid::Format::Pdf,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    elements: &ElementMarks,
    base_dir: &Path,
) -> Result<(Doc, typst_engine::FontSet, Vec<String>)> {
    display
        .for_input(input)
        .ensure_resolved(input)
        .map_err(anyhow::Error::msg)?;
    let rendered = materialize_diagrams(base_dir, markdown)?;
    prepare_document(
        input,
        &rendered,
        display,
        fonts,
        numbering,
        elements,
        |src| crate::images::exists_from_base(base_dir, src),
        |src| crate::images::read_from_base(base_dir, src).ok(),
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_document(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    elements: &ElementMarks,
    image_exists: impl Fn(&str) -> bool,
    image_bytes: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<(Doc, typst_engine::FontSet, Vec<String>)> {
    let set = typst_engine::font_set(fonts)?;
    let mut doc = frame::document(
        input,
        markdown,
        display,
        numbering,
        elements,
        set.families.clone(),
    );
    let missing = drop_missing_images(&mut doc, image_exists);
    let mut warnings = missing
        .into_iter()
        .map(|src| format!("插图文件不存在，已略过：{src}"))
        .collect::<Vec<_>>();
    warnings.extend(clamp_image_pages(&mut doc, image_bytes));
    Ok((doc, set, warnings))
}

/// 同上，插图按用户配置目录解析，结果只保存在内存。
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_pdf(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    elements: &ElementMarks,
) -> Result<TypstOutcome> {
    compile_pdf_with_base(
        input,
        markdown,
        display,
        fonts,
        numbering,
        elements,
        &crate::storage::config_dir()?,
    )
}

/// 公文预览沿用正式模板，图表 PDF 作为虚拟文件传给 Typst。
pub(super) fn compile_preview(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    base_dir: &Path,
) -> Result<TypstOutcome> {
    let (rendered, files) = crate::mermaid::materialize_memory(
        markdown,
        crate::mermaid::Style::Official,
        crate::mermaid::Format::Pdf,
    )?;
    let prepared = prepare_document(
        input,
        &rendered,
        display,
        fonts,
        numbering,
        &Default::default(),
        |src| files.contains_key(src) || crate::images::exists_from_base(base_dir, src),
        |src| {
            files
                .get(src)
                .cloned()
                .or_else(|| crate::images::read_from_base(base_dir, src).ok())
        },
    )?;
    compile_prepared(prepared, base_dir, files)
}
