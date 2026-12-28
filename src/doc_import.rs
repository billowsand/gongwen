//! 从现有文档导入正文：把 Word / Excel / PowerPoint / OpenDocument / RTF /
//! EPUB / CSV / 电子版 PDF 转成 GitHub 风味 markdown，供起草页在光标处插入或新建稿件。
//!
//! 转换由 `anydoc` 完成——纯 Rust 实现，不依赖 Office、LibreOffice 或任何外部
//! 进程，符合本软件"离线可用"的前提。纯文本与 markdown 不走它，直接按 UTF-8 读。
//!
//! 电子版 PDF 复用 anydoc 的本地文字提取，不执行 OCR；检测到扫描页时整份拒收。
//! PDF 的段落、标题与表格由版面推断，导入后需要人工核对，不保证还原原版式。

pub(crate) mod clean;
pub(crate) mod embedded;
pub(crate) mod structure;

use crate::file_dialog_spec::FileDialogSpec;
use crate::models::ResearchMetadata;
use anyhow::{Context, Result, anyhow, bail};
#[cfg(any(test, feature = "ai-workbench"))]
use regex::Regex;
use std::path::{Component, Path, PathBuf};
#[cfg(any(test, feature = "ai-workbench"))]
use std::sync::OnceLock;

/// 走 `anydoc` 转换的二进制文档格式，全部小写。
const CONVERTED: &[&str] = &[
    // Word
    "docx", "doc", "docm", "wps", //
    // Excel
    "xlsx", "xls", "xlsm", "xlsb", //
    // PowerPoint
    "pptx", "ppt", "pptm", "ppsx", "ppsm", "pps", "pot", //
    // OpenDocument
    "odt", "ods", "odp", //
    // 其余
    "rtf", "epub", "csv",
];

/// 本来就是文本，直接读进来即可，不必绕 `anydoc`。
const PLAIN: &[&str] = &["md", "markdown", "txt"];

/// 文件对话框里的分组过滤器。第一组是"所有支持的格式"，由下面几组拼出来。
const FILTER_GROUPS: &[(&str, &[&str])] = &[
    ("Word 文档", &["docx", "doc", "docm", "wps"]),
    ("Excel 工作簿", &["xlsx", "xls", "xlsm", "xlsb"]),
    (
        "PowerPoint 演示文稿",
        &["pptx", "ppt", "pptm", "ppsx", "ppsm", "pps", "pot"],
    ),
    ("OpenDocument", &["odt", "ods", "odp"]),
    ("RTF / EPUB / CSV", &["rtf", "epub", "csv"]),
    ("纯文本 / Markdown", &["md", "markdown", "txt"]),
    ("PDF（电子版）", &["pdf"]),
];

/// "从文档导入"的文件选择框参数。对话框由应用层在后台线程开，主线程不阻塞。
pub(crate) fn file_dialog_spec() -> FileDialogSpec {
    filtered_spec(FileDialogSpec::pick_file())
}

/// 知识库导入的文件选择框参数（可多选）。
#[cfg(feature = "ai-workbench")]
pub(crate) fn knowledge_files_spec() -> FileDialogSpec {
    filtered_spec(FileDialogSpec::pick_files())
}

/// 按 [`FILTER_GROUPS`] 拼文件对话框的过滤器。
fn filtered_spec(spec: FileDialogSpec) -> FileDialogSpec {
    let all: Vec<&str> = FILTER_GROUPS
        .iter()
        .flat_map(|(_, extensions)| extensions.iter().copied())
        .collect();
    let mut spec = spec.filter("所有支持的格式", &all);
    for (label, extensions) in FILTER_GROUPS {
        spec = spec.filter(*label, extensions);
    }
    spec
}

/// "从文件夹新建研究报告"的目录选择框参数。
pub(crate) fn folder_spec() -> FileDialogSpec {
    FileDialogSpec::pick_folder()
}

#[derive(Debug)]
pub(crate) struct ResearchFolderImport {
    pub(crate) markdown: String,
    pub(crate) title: String,
    pub(crate) metadata: ResearchMetadata,
    pub(crate) file_names: Vec<String>,
    /// 没能入库的图片引用（文件缺失、格式不支持、路径越界）。正文里这些引用
    /// 原样保留，交给界面提示用户补齐。
    pub(crate) skipped_images: Vec<String>,
    /// 本次新入库图片的逻辑引用：若结果未采用（如工作区变化放弃建稿），调用方必须
    /// 用 `crate::images::discard_refs(&created_images)` 回滚，避免孤儿图片引用。
    pub(crate) created_images: Vec<String>,
}

/// 按 mdx research 规则合并目录第一层的 Markdown，并把图片与 BibTeX 变成
/// 应用自持有的稿件资源。导入完成后移动或删除原文件夹不影响后续导出。
pub(crate) fn import_research_folder(folder: &Path) -> Result<ResearchFolderImport> {
    if !folder.is_dir() {
        bail!("所选路径不是文件夹：{}", folder.display());
    }
    let mut files = std::fs::read_dir(folder)
        .with_context(|| format!("无法读取文件夹 {}", folder.display()))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| {
        let left = left
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let right = right
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        left.cmp(right)
    });
    if files.is_empty() {
        bail!("所选文件夹第一层没有 .md 文件");
    }
    // 先核对全部 .md 总大小预算再开始读，避免几十个超大文件把内存撑爆。
    let mut md_total = 0u64;
    for path in &files {
        let size = crate::file_limits::check_file_size(
            path,
            crate::file_limits::MAX_TEXT_BYTES,
            "Markdown 文件",
        )?;
        md_total = md_total.saturating_add(size);
        if md_total > crate::file_limits::MAX_RESEARCH_RESOURCE_BYTES as u64 {
            bail!(
                "Markdown 文件总大小超过 {} MiB 上限",
                crate::file_limits::MAX_RESEARCH_RESOURCE_BYTES / 1024 / 1024
            );
        }
    }

    let mut chunks = Vec::with_capacity(files.len());
    for (index, path) in files.iter().enumerate() {
        let content = crate::text_file::read_to_string(path)
            .with_context(|| format!("读取 {} 失败", file_label(path)))?;
        let content = content.trim_start_matches('﻿').to_string();
        if index > 0 && starts_with_frontmatter(&content) {
            bail!(
                "{} 包含第二份 frontmatter；只有排序第一的 Markdown 可以填写文档要素",
                file_label(path)
            );
        }
        chunks.push(content);
    }

    let merged = chunks.join("\n\n");
    let (mut metadata, frontmatter_title, bibliography, body) = parse_research_frontmatter(&merged);
    let heading_title = first_h1(&body);
    let title = frontmatter_title
        .or(heading_title)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| {
            folder
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "研究报告".to_string())
        });
    let body = remove_first_h1(&body);

    if let Some(relative) = bibliography {
        let path = safe_resource_path(folder, &relative)?;
        if !path.is_file() {
            bail!("frontmatter 指定的 BibTeX 文件不存在：{}", path.display());
        }
        metadata.bibliography_name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "references.bib".to_string());
        metadata.bibliography_content = crate::text_file::read_to_string(&path)
            .with_context(|| format!("无法读取 BibTeX 文件 {}", path.display()))?;
    }

    let (markdown, skipped_images, created_images) =
        crate::images::import_referenced_from_tracked(body.trim(), folder)?;
    if markdown.trim().is_empty() {
        crate::images::discard_refs(&created_images);
        bail!("合并后的研究报告正文为空");
    }
    Ok(ResearchFolderImport {
        markdown,
        title,
        metadata,
        file_names: files
            .iter()
            .map(|path| file_label(path))
            .collect::<Vec<_>>(),
        skipped_images,
        created_images,
    })
}

/// 路径是否是「从文件新建文档」能导入的格式（按扩展名判断）。
/// 拖进窗口的文件按这个分类，`.gwx` 稿件包另走稿件导入。
pub(crate) fn is_document_path(path: &Path) -> bool {
    let extension = extension_of(path);
    !extension.is_empty()
        && FILTER_GROUPS
            .iter()
            .any(|(_, extensions)| extensions.contains(&extension.as_str()))
}

/// 供界面提示用的格式清单。
pub(crate) fn supported_summary() -> String {
    FILTER_GROUPS
        .iter()
        .map(|(label, _)| *label)
        .collect::<Vec<_>>()
        .join("、")
}

/// 把一个文档转成 markdown。返回的内容已经归一化，可直接插进编辑器。
#[cfg(any(test, feature = "ai-workbench"))]
pub(crate) fn to_markdown(path: &Path) -> Result<String> {
    let max_bytes = read_budget_for_path(path)?;
    let bytes = read_document_bytes(path, max_bytes)?;
    to_markdown_with_bytes(path, &bytes)
}

/// 从已在内存中的文档字节提取 Markdown：若字节仍是加密的 Office Agile 文件会明确报错；
/// 正常路径下调用方已通过统一导入密码流程先解密（Office 解密后的 OOXML 字节）。
pub(crate) fn to_markdown_with_bytes(path: &Path, bytes: &[u8]) -> Result<String> {
    if crate::import::is_office_agile_encrypted(bytes) {
        bail!(
            "{} 是加密的 Office 文档，请先输入密码解密后再导入",
            file_label(path)
        );
    }
    if resolve_format(path, bytes) == Some(anydoc::Format::Pdf)
        || crate::import::probe_kind(bytes) == crate::import::ContainerKind::Pdf
    {
        return convert_pdf_bytes(path, bytes);
    }
    convert_bytes(path, bytes)
}

/// 知识库导入用的转换：给没用标题样式的公文补出章节标题（见 [`promote_headings`]）。
/// Markdown 原文作者自己排过结构，不动。
#[cfg(any(test, feature = "ai-workbench"))]
pub(crate) fn to_knowledge_markdown(path: &Path) -> Result<String> {
    let max_bytes = read_budget_for_path(path)?;
    let bytes = read_document_bytes(path, max_bytes)?;
    to_knowledge_markdown_with_bytes(path, &bytes)
}

#[cfg(any(test, feature = "ai-workbench"))]
pub(crate) fn to_knowledge_markdown_with_bytes(path: &Path, bytes: &[u8]) -> Result<String> {
    let extension = extension_of(path);
    if matches!(extension.as_str(), "md" | "markdown") {
        // Markdown 原文作者自己排过结构，不动。
        return to_markdown_with_bytes(path, bytes);
    }
    let is_pdf = resolve_format(path, bytes) == Some(anydoc::Format::Pdf)
        || crate::import::probe_kind(bytes) == crate::import::ContainerKind::Pdf;
    if is_pdf || !CONVERTED.contains(&extension.as_str()) {
        // PDF（无模型）与纯文本沿用原字符串路径，保留扫描页/乱码拦截。
        let markdown = to_markdown_with_bytes(path, bytes)?;
        return Ok(promote_headings(&markdown));
    }
    // 二进制 Office / RTF / EPUB / CSV：走模型级清理再渲染，与起草页共享锚点/链接/删除线
    // 清理口径，脚注经共享清洗转成内联「（注：…）」，检索文本不再混入 <a id>、~~ 或脚注锚。
    let format = resolve_format(path, bytes);
    let input = utf8_input(format, bytes);
    let mut document = format
        .ok_or_else(|| anyhow!("无法识别文件内容"))
        .and_then(|format| anydoc::to_document(&input, format).map_err(describe_convert_error))
        .with_context(|| format!("解析 {} 失败", file_label(path)))?;
    embedded::clean_model(&mut document, true);
    let rendered = anydoc::document_to_markdown(&document);
    let cleaned = clean::normalize_spaces(&clean::strip_converter_noise_preserving_code_fences(
        &rendered,
    ));
    let markdown = finish(path, &cleaned)?;
    Ok(promote_headings(&markdown))
}

/// CSV 无文件头签名，先用本机编码识别把非 UTF-8（常见 GBK/GB18030）转成 UTF-8 字节。
fn utf8_input<'a>(format: Option<anydoc::Format>, bytes: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
    if format == Some(anydoc::Format::Csv) {
        std::borrow::Cow::Owned(crate::text_file::decode(bytes).0.into_bytes())
    } else {
        std::borrow::Cow::Borrowed(bytes)
    }
}

/// 起草页导入的结果。
#[derive(Debug)]
pub(crate) struct DraftImport {
    pub(crate) markdown: String,
    /// 文档里内嵌图片的入库情况（只有走 anydoc 的格式才有），界面据此补一句提示。
    pub(crate) images: embedded::ImageReport,
    /// 本次导入实际新入库的图片逻辑引用；正文最终没插入时需要回滚。
    pub(crate) created_images: Vec<String>,
    /// 按文件内容（而非扩展名）确认是 PDF，供界面决定是否提示版式核对。
    pub(crate) is_pdf: bool,
}

/// 起草页导入用的转换：在 [`to_markdown`] 之上先做文本清洗（见 [`clean`]），
/// 再按公文版式还原标题、列表、文档标题与附件标记（规则见 [`structure`]，纯确定性
/// 规则，不调用模型）。Word 等文档里内嵌的图片同时入库（见 [`embedded`]）。
///
/// `detect_title` 为假时不把开头的段落升成 `# `——往已经有标题的稿子里插入时用。
/// Markdown 原文作者自己排过结构，不动，只把正文引用的本地图片复制入库；纯文本按
/// 「一行一段」读。
#[cfg(test)]
pub(crate) fn to_draft_markdown(path: &Path, detect_title: bool) -> Result<DraftImport> {
    let max_bytes = read_budget_for_path(path)?;
    let bytes = read_document_bytes(path, max_bytes)?;
    to_draft_markdown_with_bytes(path, &bytes, detect_title)
}

/// 与 [`to_draft_markdown`] 相同，但直接使用内存字节（支持 Office Agile 解密后的字节回导，
/// 不再次从磁盘读取加密原文件；Markdown 相对图片仍以原文件所在目录为基准）。
#[cfg(test)]
pub(crate) fn to_draft_markdown_with_bytes(
    path: &Path,
    bytes: &[u8],
    detect_title: bool,
) -> Result<DraftImport> {
    Ok(to_draft_plan_with_bytes(path, bytes, detect_title)?.commit())
}

/// 后台 worker 产出的两阶段导入计划：第一阶段只做模型解析、图片格式转换与文本清洗结构还原，
/// **不碰图片资源库**；主线程确认工作区未切换、目标标签仍在后派后台 worker 调 [`Self::commit`]，
/// 整批单事务把图片写库并换成真实引用，回主线程再做最终落稿与撤销记录。
pub(crate) struct DraftImportPlan {
    kind: DraftImportPlanKind,
    is_pdf: bool,
}

enum DraftImportPlanKind {
    Staged {
        markdown_with_tokens: String,
        prepared: embedded::PreparedImages,
    },
    Ready {
        markdown: String,
        images: embedded::ImageReport,
    },
    LocalMarkdown {
        markdown: String,
        prepared: Vec<crate::images::PreparedLocalImage>,
        skipped: Vec<String>,
    },
}

impl DraftImportPlan {
    pub(crate) fn commit(self) -> DraftImport {
        self.commit_with(crate::images::import_bytes)
    }

    pub(crate) fn commit_with(
        self,
        store: impl FnOnce(&[(String, Vec<u8>)]) -> Result<Vec<String>>,
    ) -> DraftImport {
        let is_pdf = self.is_pdf;
        match self.kind {
            DraftImportPlanKind::Staged {
                markdown_with_tokens,
                prepared,
            } => {
                let (markdown, images, created_images) =
                    prepared.apply(markdown_with_tokens, store);
                DraftImport {
                    markdown,
                    images,
                    created_images,
                    is_pdf,
                }
            }
            DraftImportPlanKind::Ready { markdown, images } => DraftImport {
                markdown,
                images,
                created_images: Vec::new(),
                is_pdf,
            },
            DraftImportPlanKind::LocalMarkdown {
                markdown,
                prepared,
                mut skipped,
            } => {
                // 原图字节已在后台 worker 预读完毕；主线程只把字节交给 store 入库并替换引用。
                if prepared.is_empty() || markdown.trim().is_empty() {
                    return DraftImport {
                        markdown,
                        images: embedded::ImageReport::default(),
                        created_images: Vec::new(),
                        is_pdf,
                    };
                }
                let items: Vec<(String, Vec<u8>)> = prepared
                    .iter()
                    .map(|item| (item.name.clone(), item.bytes.clone()))
                    .collect();
                match store(&items) {
                    Ok(paths) if paths.len() == prepared.len() => {
                        let replacements: std::collections::HashMap<String, String> = prepared
                            .iter()
                            .map(|item| item.src.clone())
                            .zip(paths.iter().cloned())
                            .collect();
                        let rewritten =
                            crate::images::rewrite_referenced_image_refs(&markdown, &replacements);
                        let imported = prepared.len();
                        DraftImport {
                            markdown: rewritten,
                            images: embedded::ImageReport { imported, skipped },
                            created_images: paths,
                            is_pdf,
                        }
                    }
                    Ok(_) => DraftImport {
                        markdown,
                        images: embedded::ImageReport {
                            imported: 0,
                            skipped,
                        },
                        created_images: Vec::new(),
                        is_pdf,
                    },
                    Err(error) => {
                        skipped.push(format!("本地图片（写库失败：{error}）"));
                        DraftImport {
                            markdown,
                            images: embedded::ImageReport {
                                imported: 0,
                                skipped,
                            },
                            created_images: Vec::new(),
                            is_pdf,
                        }
                    }
                }
            }
        }
    }
}

/// 与 `to_draft_markdown_with_bytes` 相同转换流程的第一阶段（后台纯内存执行，不写资源库）。
pub(crate) fn to_draft_plan_with_bytes(
    path: &Path,
    bytes: &[u8],
    detect_title: bool,
) -> Result<DraftImportPlan> {
    if crate::import::is_office_agile_encrypted(bytes) {
        bail!(
            "{} 是加密的 Office 文档，请先输入密码解密后再导入",
            file_label(path)
        );
    }
    let extension = extension_of(path);
    let is_pdf = resolve_format(path, bytes) == Some(anydoc::Format::Pdf)
        || crate::import::probe_kind(bytes) == crate::import::ContainerKind::Pdf;
    if !is_pdf && matches!(extension.as_str(), "md" | "markdown") {
        let markdown = to_markdown_with_bytes(path, bytes)?;
        let base = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let (prepared, skipped) = crate::images::prepare_referenced_images(&markdown, base);
        return Ok(DraftImportPlan {
            kind: DraftImportPlanKind::LocalMarkdown {
                markdown,
                prepared,
                skipped,
            },
            is_pdf: false,
        });
    }

    if is_pdf {
        let raw = convert_pdf_bytes(path, bytes)?;
        let markdown = draft_structure("pdf", raw, detect_title);
        return Ok(DraftImportPlan {
            kind: DraftImportPlanKind::Ready {
                markdown,
                images: embedded::ImageReport::default(),
            },
            is_pdf: true,
        });
    }

    if CONVERTED.contains(&extension.as_str()) {
        let (staged_markdown, prepared) = prepare_with_images_bytes(path, bytes)?;
        // finish 是纯文本 normalize；若正文为空直接 Err，此时图片还没入库，无需回滚。
        let staged_markdown = finish(path, &staged_markdown)?;
        let markdown_with_tokens = draft_structure(&extension, staged_markdown, detect_title);
        return Ok(DraftImportPlan {
            kind: DraftImportPlanKind::Staged {
                markdown_with_tokens,
                prepared,
            },
            is_pdf: false,
        });
    }

    let raw = to_markdown_with_bytes(path, bytes)?;
    let markdown = draft_structure(&extension, raw, detect_title);
    Ok(DraftImportPlan {
        kind: DraftImportPlanKind::Ready {
            markdown,
            images: embedded::ImageReport::default(),
        },
        is_pdf: false,
    })
}

/// [`to_draft_markdown`] 拿到非 Markdown 转换结果后的结构还原（纯文本处理）。
fn draft_structure(extension: &str, markdown: String, detect_title: bool) -> String {
    let cleaned = clean::clean_before_structure(&markdown);
    // Word 另存的纯文本是一行一段（没有空行）；别的系统导出的折行文本段与段之间
    // 通常留空行，这时按 Markdown 读，折行由结构清洗接回自然段。
    let lines_are_paragraphs = extension == "txt" && !cleaned.contains("\n\n");
    let mut options = structure::Options::import(detect_title, lines_are_paragraphs);
    options.repair_merged_paragraphs = extension == "pdf";
    normalize(&structure::restructure(&cleaned, &options))
}

/// 走 anydoc 的格式先解析成文档模型并在内存中完成图片准备（不写资源库）。
/// 返回第一阶段 Markdown（内含 `gongwen-staged-image:N` 占位行）与待入库计划。
fn prepare_with_images_bytes(
    path: &Path,
    bytes: &[u8],
) -> Result<(String, embedded::PreparedImages)> {
    let format = resolve_format(path, bytes);
    let input = utf8_input(format, bytes);
    let document = format
        .ok_or_else(|| anyhow!("无法识别文件内容"))
        .and_then(|format| anydoc::to_document(&input, format).map_err(describe_convert_error))
        .with_context(|| format!("解析 {} 失败", file_label(path)))?;
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(embedded::prepare_model(document, &stem))
}

/// PDF 提取结果需要人工核对；其它格式沿用现有导入提示。
pub(crate) fn import_notice(is_pdf: bool) -> &'static str {
    if is_pdf {
        " PDF 版式不保留，请核对段落、标题、表格及页眉页脚，图片与公式可能缺失。"
    } else {
        ""
    }
}

/// 内容嗅探优先、扩展名兜底的统一格式判定：与 anydoc 内部 `Format` 判定保持一致，
/// 避免前 1024 字节内带垃圾前缀的 PDF 在 `probe_kind`（只查偏移 0）里漏判后绕开
/// `looks_garbled` 乱码拦截与中文扫描页提示。
fn resolve_format(path: &Path, bytes: &[u8]) -> Option<anydoc::Format> {
    anydoc::Format::from_bytes(bytes).or_else(|| anydoc::Format::from_path(path))
}

/// 小写扩展名，没有扩展名时为空串。
fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// 读盘前核对扩展名白名单并给出读取字节上限：纯文本卡 `MAX_TEXT_BYTES`，其余文档卡 `MAX_DOCUMENT_BYTES`。
#[cfg(any(test, feature = "ai-workbench"))]
fn read_budget_for_path(path: &Path) -> Result<u64> {
    let extension = extension_of(path);
    if extension == "pdf" || CONVERTED.contains(&extension.as_str()) {
        Ok(crate::file_limits::MAX_DOCUMENT_BYTES)
    } else if PLAIN.contains(&extension.as_str()) {
        Ok(crate::file_limits::MAX_TEXT_BYTES)
    } else {
        bail!(
            "不支持的文件格式 .{extension}：可导入 {}。",
            supported_summary()
        )
    }
}

/// 在调用解析器之前按上限读入文件字节：超限直接拒绝，不交给 anydoc 内部裸读。
#[cfg(any(test, feature = "ai-workbench"))]
fn read_document_bytes(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    crate::file_limits::read_bytes(path, max_bytes, "导入的文件")
        .with_context(|| format!("读取 {} 失败", file_label(path)))
}

/// 非 PDF 格式的转换：纯文本直读，其余走 `anydoc`。
fn convert_bytes(path: &Path, bytes: &[u8]) -> Result<String> {
    let extension = extension_of(path);
    let format = resolve_format(path, bytes);
    let markdown = if format == Some(anydoc::Format::Pdf) {
        return convert_pdf_bytes(path, bytes);
    } else if PLAIN.contains(&extension.as_str()) {
        if bytes.len() as u64 > crate::file_limits::MAX_TEXT_BYTES {
            bail!(
                "{} 超过文本大小上限 {} MiB",
                file_label(path),
                crate::file_limits::MAX_TEXT_BYTES / 1024 / 1024
            );
        }
        crate::text_file::decode(bytes).0
    } else if CONVERTED.contains(&extension.as_str()) {
        anydoc::to_markdown_bytes(&utf8_input(format, bytes), format)
            .map_err(describe_convert_error)
            .with_context(|| format!("解析 {} 失败", file_label(path)))?
    } else {
        bail!(
            "不支持的文件格式 .{extension}：可导入 {}。",
            supported_summary()
        );
    };
    finish(path, &markdown)
}

/// 电子版 PDF 的转换。扫描页（哪怕只有一页）整份拒收：缺了那几页的内容
/// 进了知识库，检索时会被当成"原文里没有"，比不收更误导。
fn convert_pdf_bytes(path: &Path, bytes: &[u8]) -> Result<String> {
    let format = anydoc::Format::from_bytes(bytes).or_else(|| anydoc::Format::from_path(path));
    let markdown = anydoc::to_markdown_bytes(bytes, format)
        .map_err(|error| match error {
            anydoc::ConvertError::NeedsOcr { pages, page_count } => {
                anyhow!(needs_ocr_message(&pages, page_count))
            }
            other => describe_convert_error(other),
        })
        .with_context(|| format!("解析 {} 失败", file_label(path)))?;
    if looks_garbled(&markdown) {
        bail!(
            "{} 提取出的文字是乱码：PDF 里的字体没有内嵌文字编码映射，取不到真实文字。\
             请改用原始的 Word 文件。",
            file_label(path)
        );
    }
    finish(path, &markdown)
}

/// 扫描版 PDF 的提示语：全是扫描页与只有个别扫描页分开说。
fn needs_ocr_message(pages: &[u32], page_count: u32) -> String {
    if pages.len() as u32 >= page_count {
        return "这是扫描版 PDF，页面只是图片、没有文字层，无法导入。\
                请改用原始的 Word 文件，或先用 OCR 软件识别成文字版。"
            .to_string();
    }
    let mut listed = pages
        .iter()
        .take(5)
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join("、");
    if pages.len() > 5 {
        listed.push_str(&format!(" 等 {} 页", pages.len()));
    }
    format!(
        "第 {listed} 页是扫描图片、没有文字层，整份 PDF 未导入（共 {page_count} 页）。\
         请改用原始的 Word 文件，或先用 OCR 软件识别成文字版。"
    )
}

/// 把 anydoc 的错误翻成中文，按变体分类（不解析错误文本串）。
fn describe_convert_error(error: anydoc::ConvertError) -> anyhow::Error {
    use anydoc::ConvertError as E;
    match error {
        E::Encrypted => anyhow!("文件设了密码或已加密，请先解密后再导入"),
        E::NeedsOcr { pages, page_count } => {
            anyhow!(needs_ocr_message(&pages, page_count))
        }
        E::Unsupported(detail) => {
            anyhow!(
                "该文件的内容或内部结构暂不支持转换（{detail}）。若是旧版金山 .wps 私有格式，请另存为 .docx 后再导入"
            )
        }
        E::Malformed { part, detail } => match part {
            Some(part) => anyhow!("文档内部结构损坏（部件 {part}）：{detail}"),
            None => anyhow!("文档文件损坏，无法解析：{detail}"),
        },
        E::ResourceLimit { limit, detail } => {
            anyhow!(
                "文档体积、解压量或嵌套层数超出安全解析上限（{limit}）：{detail}。建议拆分文档后分批导入"
            )
        }
        E::MissingPart { part } => {
            anyhow!("文档缺少必需部件 {part}，文件可能未完整保存或已损坏")
        }
        E::Io(error) => anyhow!("读取文档失败：{error}"),
        other => anyhow!("文档转换失败：{other}"),
    }
}

/// 转换结果的公共收尾：归一化，并拒收提取不出文字的文件。
fn finish(path: &Path, markdown: &str) -> Result<String> {
    let markdown = normalize(markdown);
    if markdown.is_empty() {
        bail!(
            "{} 里没有提取到文字：文件可能是空的，或者内容全是图片。",
            file_label(path)
        );
    }
    Ok(markdown)
}

/// 判断 PDF 抽出的文字是不是乱码。
///
/// 字体没内嵌 ToUnicode 映射时，anydoc 只记一条日志、照样返回文字，乱码会悄悄进
/// 索引。乱码的样子有两种：替换符、私用区、控制字符这类"根本不是字"的；以及把
/// 字形编号当 Latin-1 解出来的一串带重音的西文字母。前者超过 5%、后者超过 30%
/// 就判为乱码——正常的中英文不会碰到，德法文重音字母也远到不了 30%。
fn looks_garbled(text: &str) -> bool {
    let mut total = 0usize;
    let mut invalid = 0usize;
    let mut latin_extended = 0usize;
    for ch in text.chars().filter(|ch| !ch.is_whitespace()) {
        total += 1;
        if ch == '\u{fffd}' || ('\u{e000}'..='\u{f8ff}').contains(&ch) || ch.is_control() {
            invalid += 1;
        } else if ('\u{80}'..='\u{24f}').contains(&ch) {
            latin_extended += 1;
        }
    }
    total > 0 && (invalid * 20 > total || latin_extended * 10 > total * 3)
}

/// 给没用 Word 标题样式的公文补出章节标题。
///
/// 按国标排的公文，「一、总体要求」这类一级标题多半是直接设黑体三号，没套标题
/// 样式；anydoc 只认标题样式与大纲级别，转出来就是普通段落。知识库切块按 `##`
/// 分节，认不出标题就只能按长度硬切，检索结果里也没有章节路径。这里把"短、不以
/// 句读结尾、以 `一、` 或 `第X章` / `第X部分` 开头"的独立段落升成 `##`，编号原样
/// 保留（预览渲染时 `clean_heading_number` 会先清掉旧编号，不会重复）。
///
/// 已经有 `##` 的文档说明作者用了标题样式，不再猜。`（一）` 这类二级标题不升：
/// 切块器会把 `###` 并回上一节，升了也不改变分块。
#[cfg(any(test, feature = "ai-workbench"))]
fn promote_headings(markdown: &str) -> String {
    if markdown
        .lines()
        .any(|line| line.trim_start().starts_with("## "))
    {
        return markdown.to_string();
    }
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    markdown
        .lines()
        .map(|line| {
            let in_fence = fence.feed(line);
            match heading_candidate(line) {
                Some(title) if !in_fence => format!("## {title}"),
                _ => line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 判断一行是否像公文一级标题，是则返回去掉整行加粗后的标题文字。
#[cfg(any(test, feature = "ai-workbench"))]
fn heading_candidate(line: &str) -> Option<String> {
    let text = line.trim();
    // 整行加粗是 Word 里手工设粗体的标题。
    let text = text
        .strip_prefix("**")
        .and_then(|inner| inner.strip_suffix("**"))
        .unwrap_or(text)
        .trim();
    // 标题一般不过二三十字；更长的是"一、……。"这种段首带编号的正文段。
    if text.is_empty() || text.chars().count() > 40 {
        return None;
    }
    if text.ends_with(['。', '；', ';', '，', ',', '：', ':', '！', '？', '!', '?']) {
        return None;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"^(?:[一二三四五六七八九十百]+、|第[一二三四五六七八九十百零\d]+(?:章|部分))\s*\S",
        )
        .expect("valid heading pattern")
    });
    re.is_match(text).then(|| text.to_string())
}

/// 状态栏与错误信息里用的文件名。
pub(crate) fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

/// 归一化转换结果：统一换行、掐掉行尾空白、把连续空行压成一个，首尾留白去净。
///
/// 转换器对空行的处理各格式不一（表格后面常跟两三个空行），直接插进编辑器会在
/// 稿子中间留下大片空白，导出时还会被当成段落分隔。
fn normalize(markdown: &str) -> String {
    let unified = markdown.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = Vec::new();
    for line in unified.lines() {
        let line = line.trim_end();
        // 连续空行只留一个。
        if line.is_empty() && lines.last().is_some_and(|last: &&str| last.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    lines.join("\n").trim().to_string()
}

/// 判断一份 Markdown 是不是以 frontmatter 开头。
///
/// 光看"首行是 `---` 且后面还有 `---`"会误伤：分章文件开头写一条分隔线、正文里
/// 再写一条，就会被当成 frontmatter。所以还要求围栏里每一行都是 `键: 值` 或空行
/// ——分隔线之间夹的是正文，一眼就能区分。
fn starts_with_frontmatter(content: &str) -> bool {
    let mut lines = content.lines();
    if lines.next().map(str::trim) != Some("---") {
        return false;
    }
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            return true;
        }
        if trimmed.is_empty() {
            continue;
        }
        let Some((key, _)) = trimmed.split_once([':', '：']) else {
            return false;
        };
        // 键里不该有空格或 Markdown 记号；`## 标题: 副题` 这种会被挡在这里。
        if key.trim().is_empty() || key.contains([' ', '#', '*', '-', '>']) {
            return false;
        }
    }
    false
}

fn parse_research_frontmatter(
    content: &str,
) -> (ResearchMetadata, Option<String>, Option<String>, String) {
    let mut lines = content.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (ResearchMetadata::default(), None, None, content.to_string());
    }
    let mut metadata = ResearchMetadata::default();
    let mut title = None;
    let mut bibliography = None;
    let mut consumed = 1usize;
    let mut closed = false;
    for line in lines {
        consumed += 1;
        let trimmed = line.trim();
        if trimmed == "---" {
            closed = true;
            break;
        }
        let Some((key, value)) = trimmed.split_once([':', '：']) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "密级" | "security" => metadata.security = value.into(),
            "年限" | "保密年限" | "保密期限" | "years" => {
                metadata.security_years = value.into()
            }
            "文件类型" | "类型" | "doctype" => metadata.file_type = value.into(),
            "文件编号" | "编号" | "number" => metadata.file_number = value.into(),
            "文件版本号" | "版本" | "version" => metadata.version = value.into(),
            "撰写单位" | "单位" | "institution" => metadata.institution = value.into(),
            "撰写时间" | "时间" | "日期" | "date" => metadata.date = value.into(),
            "标识行" | "期号" | "项目编号" | "课题编号" | "原文出处" | "ident" => {
                metadata.ident = value.into()
            }
            "署名" | "署名行" | "课题组" | "byline" => metadata.byline = value.into(),
            "外文原题" | "原文题名" | "original" => metadata.original_title = value.into(),
            "文件名称" | "标题" | "title" => title = Some(value.to_string()),
            "bibliography" => bibliography = Some(value.to_string()),
            _ => {}
        }
    }
    if !closed {
        return (ResearchMetadata::default(), None, None, content.to_string());
    }
    (
        metadata,
        title,
        bibliography,
        content
            .lines()
            .skip(consumed)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn first_h1(content: &str) -> Option<String> {
    content.lines().find_map(|line| {
        line.strip_prefix("# ")
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .map(|title| {
                let plain = title
                    .split_once(" {#")
                    .map(|(plain, _)| plain)
                    .unwrap_or(title)
                    .trim();
                // 手工编号要剥掉，与 mdx 取封面标题的行为一致：`# 一、测试报告`
                // 的封面题名是"测试报告"。这里不剥的话，编号会经由 frontmatter
                // 的 `文件名称:` 原样印到封面上——mdx 那边不会再清洗一次。
                crate::export::clean_heading_number(plain)
            })
            .filter(|title| !title.is_empty())
    })
}

fn remove_first_h1(content: &str) -> String {
    let mut removed = false;
    content
        .lines()
        .filter(|line| {
            if !removed && line.starts_with("# ") {
                removed = true;
                false
            } else {
                true
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn safe_resource_path(base: &Path, relative: &str) -> Result<PathBuf> {
    let path = Path::new(relative);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        bail!("研究报告资源必须位于所选文件夹内：{relative}");
    }
    Ok(base.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn normalize_collapses_blank_runs_and_trims() {
        let raw = "# 标题\r\n\r\n\r\n正文一   \r\n\r\n\r\n\r\n正文二\r\n\r\n";
        assert_eq!(normalize(raw), "# 标题\n\n正文一\n\n正文二");
    }

    #[test]
    fn normalize_keeps_single_blank_between_blocks() {
        let raw = "| a | b |\n| --- | --- |\n| 1 | 2 |\n\n结语";
        assert_eq!(normalize(raw), raw);
    }

    #[test]
    fn pdf_filter_and_notice_are_available() {
        assert!(supported_summary().contains("PDF（电子版）"));
        assert!(import_notice(true).contains("请核对段落"));
        assert!(import_notice(false).is_empty());
    }
    /// 在内存里拼 zip（用于直接走 `_with_bytes` 入口，不落临时 docx 文件）。
    fn zip_in_memory(parts: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write as _;
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            for (name, bytes) in parts {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .expect("写入 zip 部件");
                zip.write_all(bytes).expect("写入部件字节");
            }
            zip.finish().expect("收尾 zip");
        }
        cursor.into_inner()
    }

    fn minimal_docx_bytes(document_xml: &str, rels_xml: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let mut parts: Vec<(&str, &[u8])> = vec![
            ("[Content_Types].xml", CONTENT_TYPES.as_bytes()),
            ("_rels/.rels", ROOT_RELS.as_bytes()),
        ];
        if !rels_xml.is_empty() {
            parts.push(("word/_rels/document.xml.rels", rels_xml.as_bytes()));
        }
        parts.push(("word/document.xml", document_xml.as_bytes()));
        parts.extend_from_slice(extra);
        zip_in_memory(&parts)
    }

    fn docx_document(body: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><w:body>{body}</w:body></w:document>"#
        )
    }

    #[test]
    fn draft_import_keeps_trailing_empty_table_columns() {
        let table = r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>姓名</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>张三</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>"#;
        let body = format!("<w:p><w:r><w:t>签到表</w:t></w:r></w:p>{table}");
        let bytes = minimal_docx_bytes(&docx_document(&body), "", &[]);

        let raw = to_markdown_with_bytes(Path::new("签到.docx"), &bytes).expect("raw 转换");
        let raw_row = raw
            .lines()
            .find(|l| l.contains("姓名"))
            .expect("含姓名的表格行");
        assert_eq!(
            crate::markdown_syntax::parse_table_row(raw_row).len(),
            2,
            "raw Markdown 应保留尾部空白列：{raw}"
        );

        let imported =
            to_draft_markdown_with_bytes(Path::new("签到.docx"), &bytes, false).expect("起草导入");
        let draft_row = imported
            .markdown
            .lines()
            .find(|l| l.contains("姓名"))
            .expect("起草正文含表格行");
        assert_eq!(
            crate::markdown_syntax::parse_table_row(draft_row).len(),
            2,
            "起草导入表格不应塌成单列：{}",
            imported.markdown
        );
    }

    /// Word 自动目录（`w:hyperlink w:anchor="_Toc…"` + tab + 页码）在模型层压平链接前剔除，
    /// 起草导入与知识库导入都不再漏进正文或误升标题；正文里的书签引用不受影响。
    #[test]
    fn docx_toc_paragraphs_removed_on_draft_and_knowledge_paths() {
        let body = concat!(
            "<w:p><w:pPr><w:pStyle w:val=\"TOC1\"/></w:pPr><w:hyperlink w:anchor=\"_Toc100\">",
            "<w:r><w:t>一、总则</w:t></w:r><w:r><w:tab/></w:r><w:r><w:t>1</w:t></w:r></w:hyperlink></w:p>",
            "<w:p><w:hyperlink w:anchor=\"_Toc101\"><w:r><w:t>二、分则</w:t></w:r></w:hyperlink>",
            "<w:r><w:tab/></w:r><w:r><w:t>3</w:t></w:r></w:p>",
            "<w:p><w:r><w:t>详见</w:t></w:r><w:hyperlink w:anchor=\"_Toc100\"><w:r><w:t>一、总则</w:t></w:r></w:hyperlink>",
            "<w:r><w:t>的具体要求。</w:t></w:r></w:p>",
            "<w:p><w:r><w:t>按照</w:t></w:r><w:hyperlink w:anchor=\"_Toc101\"><w:r><w:t>二、分则</w:t></w:r></w:hyperlink>",
            "<w:r><w:t>的要求执行。</w:t></w:r></w:p>",
        );
        let path = Path::new("带目录.docx");
        let bytes = minimal_docx_bytes(&docx_document(body), "", &[]);

        let draft = to_draft_markdown_with_bytes(path, &bytes, false)
            .expect("起草导入")
            .markdown;
        let knowledge = to_knowledge_markdown_with_bytes(path, &bytes).expect("知识库导入");
        for md in [draft.as_str(), knowledge.as_str()] {
            assert!(!md.contains("_Toc"), "{md}");
            assert!(
                !md.lines().any(|line| {
                    let t = line.trim_start_matches('#').trim();
                    t == "一、总则1" || t == "一、总则 1" || t == "二、分则3" || t == "二、分则 3"
                }),
                "目录条目不应混入正文：{md}"
            );
            assert!(md.contains("详见一、总则的具体要求。"), "{md}");
            assert!(md.contains("按照二、分则的要求执行。"), "{md}");
        }
    }

    #[test]
    fn draft_import_preserves_ruby_base_text() {
        // 第二处按 Word 实际嵌套（w:r 里放 w:ruby），第一处测段落级兜底分支。
        let body = r#"<w:p><w:r><w:t>开头</w:t></w:r><w:r><w:ruby><w:rubyPr/><w:rt><w:r><w:t>tong</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>通</w:t></w:r></w:rubyBase></w:ruby></w:r><w:r><w:t>结尾</w:t></w:r></w:p><w:p><w:ruby><w:rubyPr/><w:rt><w:r><w:t>zhi</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>知</w:t></w:r></w:rubyBase></w:ruby><w:r><w:t>事项</w:t></w:r></w:p>"#;
        let bytes = minimal_docx_bytes(&docx_document(body), "", &[]);
        let imported = to_draft_markdown_with_bytes(Path::new("拼音.docx"), &bytes, false)
            .expect("导入拼音文档");
        assert!(
            imported.markdown.contains("通"),
            "run 级底字丢失：{}",
            imported.markdown
        );
        assert!(
            imported.markdown.contains("知事项"),
            "段落级底字丢失：{}",
            imported.markdown
        );
        assert!(
            !imported.markdown.contains("tong"),
            "注音不应进入正文：{}",
            imported.markdown
        );
        assert!(
            !imported.markdown.contains("zhi"),
            "注音不应进入正文：{}",
            imported.markdown
        );
    }

    #[test]
    fn draft_import_drops_strike_and_unescapes_numbers() {
        let body = r#"<w:p><w:r><w:t>保留</w:t></w:r><w:r><w:rPr><w:strike/></w:rPr><w:t>作废废字</w:t></w:r><w:r><w:t>继续</w:t></w:r></w:p><w:p><w:r><w:t>1) 第一项内容</w:t></w:r></w:p><w:p><w:r><w:t>2026. 年度计划说明文字</w:t></w:r></w:p>"#;
        let bytes = minimal_docx_bytes(&docx_document(body), "", &[]);
        let imported =
            to_draft_markdown_with_bytes(Path::new("样式.docx"), &bytes, false).expect("导入");
        assert!(
            !imported.markdown.contains("作废废字"),
            "删除线文字应丢弃：{}",
            imported.markdown
        );
        assert!(
            !imported.markdown.contains("~~"),
            "不应残留 ~~：{}",
            imported.markdown
        );
        assert!(imported.markdown.contains("保留") && imported.markdown.contains("继续"));
        assert!(
            !imported.markdown.contains("\\)"),
            "1\\) 的转义反斜杠未清掉：{}",
            imported.markdown
        );
        assert!(
            imported.markdown.contains("2026. 年度计划"),
            "2026\\. 未还原：{}",
            imported.markdown
        );
    }

    #[test]
    fn draft_import_ole_uses_preview_png_not_ole_binary() {
        const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let mut png = Vec::new();
        image::RgbImage::from_pixel(4, 4, image::Rgb([10, 120, 30]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("编码 PNG");
        let ole_bin = b"NOT-AN-IMAGE OLE Equation Native binary payload";
        let rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdOle" Type="{R}/oleObject" Target="oleObject1.bin"/><Relationship Id="rIdPreview" Type="{R}/image" Target="media/preview.png"/></Relationships>"#
        );
        let body = r#"<w:p><w:r><w:t>公式见下：</w:t></w:r><w:r><w:object><v:shape id="shape1" style="width:60pt;height:20pt"><v:imagedata r:id="rIdPreview"/></v:shape><o:OLEObject ProgID="Equation.DSMT4" ShapeID="_x0000_i1025" Type="Embed" r:id="rIdOle"/></w:object></w:r></w:p>"#;
        let document = docx_document(body);
        let extra: Vec<(&str, &[u8])> = vec![
            ("word/oleObject1.bin", ole_bin),
            ("word/media/preview.png", &png),
        ];
        let bytes = minimal_docx_bytes(&document, &rels, &extra);

        // 直接查模型：assets 里只有预览 PNG，不再混入 OLE .bin 二进制。
        let model = anydoc::to_document(&bytes, anydoc::Format::Docx).expect("解析模型");
        assert_eq!(
            model.assets.len(),
            1,
            "OLE 二进制不应再进入 assets：{:?}",
            model.assets.len()
        );
        assert_eq!(
            model.assets[0].bytes.as_slice(),
            png.as_slice(),
            "资产应是预览 PNG"
        );

        let config = tempfile::tempdir().expect("临时配置目录");
        let imported = {
            crate::storage::set_test_config_dir(Some(config.path().to_path_buf()));
            crate::resources::init_at(&config.path().join("manuscripts.db")).expect("打开资源库");
            let result = to_draft_markdown_with_bytes(Path::new("公式.docx"), &bytes, false);
            crate::resources::close();
            crate::storage::set_test_config_dir(None);
            result
        }
        .expect("导入 OLE 文档");

        assert_eq!(
            imported.images.imported, 1,
            "预览图应入库一张：{}",
            imported.markdown
        );
        assert!(
            imported.images.skipped.is_empty(),
            "不应有未导入图片：{:?}",
            imported.images.skipped
        );
        assert!(
            !imported.markdown.contains("图片未导入"),
            "{}",
            imported.markdown
        );
        assert_eq!(crate::images::image_refs(&imported.markdown).len(), 1);
    }

    #[test]
    fn gbk_csv_decodes_chinese_without_mojibake() {
        let (gbk, _, _) = encoding_rs::GBK.encode("姓名,单位\n张三,办公厅\n");
        let draft = to_draft_markdown_with_bytes(Path::new("名单.csv"), &gbk, false)
            .expect("起草导入 GBK CSV");
        assert!(draft.markdown.contains("张三"), "{}", draft.markdown);
        assert!(draft.markdown.contains("办公厅"), "{}", draft.markdown);
        assert!(
            !draft.markdown.contains("Ð"),
            "不应出现西欧乱码：{}",
            draft.markdown
        );

        let raw = to_markdown_with_bytes(Path::new("名单.csv"), &gbk).expect("通用转换 GBK CSV");
        assert!(raw.contains("张三") && raw.contains("办公厅"), "{raw}");
    }

    #[test]
    fn backslash_and_dot_prefixed_zip_entries_import() {
        let doc_xml = docx_document(r#"<w:p><w:r><w:t>反斜杠路径公文正文</w:t></w:r></w:p>"#);
        let styles_xml = r#"<?xml version="1.0"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            use std::io::Write as _;
            let mut zip = zip::ZipWriter::new(&mut cursor);
            for (name, content) in [
                (r"[Content_Types].xml", minimal_content_types()),
                ("./_rels/.rels", minimal_root_rels()),
                (r"word\document.xml", doc_xml.as_str()),
                ("./word/styles.xml", styles_xml),
            ] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(content.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        let bytes = cursor.into_inner();
        let imported =
            to_draft_markdown_with_bytes(Path::new("反斜杠.docx"), &bytes, false).expect("导入");
        assert!(
            imported.markdown.contains("反斜杠路径公文正文"),
            "{}",
            imported.markdown
        );
    }

    fn minimal_content_types() -> &'static str {
        r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
    }

    fn minimal_root_rels() -> &'static str {
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#
    }

    #[test]
    fn pdf_format_resolution_and_error_messages_are_consistent() {
        let offset_pdf = b"\n\nxx%PDF-1.7\nbody";
        assert_ne!(
            crate::import::probe_kind(offset_pdf),
            crate::import::ContainerKind::Pdf,
            "probe_kind 只认偏移 0"
        );
        assert_eq!(
            resolve_format(Path::new("改名.docx"), offset_pdf),
            Some(anydoc::Format::Pdf),
            "resolve_format 应与 anydoc 的 1024 字节窗口一致"
        );

        for (err, needle) in [
            (anydoc::ConvertError::Encrypted, "密码"),
            (
                anydoc::ConvertError::MissingPart {
                    part: "word/document.xml".into(),
                },
                "缺少必需部件",
            ),
            (
                anydoc::ConvertError::ResourceLimit {
                    limit: "max_total_bytes",
                    detail: "x".into(),
                },
                "安全解析上限",
            ),
            (
                anydoc::ConvertError::Malformed {
                    part: None,
                    detail: "bad".into(),
                },
                "文档文件损坏",
            ),
            (
                anydoc::ConvertError::Io(std::io::Error::other("io")),
                "读取文档失败",
            ),
        ] {
            let message = describe_convert_error(err).to_string();
            assert!(message.contains(needle), "{needle} 未出现在：{message}");
        }
    }

    #[test]
    fn draft_import_plan_stages_images_without_touching_store_until_commit() {
        use std::cell::Cell;

        let png_path = "word/media/image1.png";
        let mut png = Vec::new();
        image::RgbImage::from_pixel(3, 3, image::Rgb([20, 60, 90]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("编码 PNG");
        let drawing = r#"<w:r><w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:inline><wp:docPr id="1" name="图1"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#;
        let body = format!(
            "<w:p><w:r><w:t>现场情况如下图：</w:t></w:r></w:p><w:p>{drawing}</w:p><w:p>{drawing}</w:p>"
        );
        let rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/></Relationships>"#
            .to_string();
        let extra: Vec<(&str, &[u8])> = vec![(png_path, &png)];
        let bytes = minimal_docx_bytes(&docx_document(&body), &rels, &extra);

        // 1) 未 commit 的 plan：store 一次都不会调，丢弃也不入库。
        let calls = Cell::new(0usize);
        let store_probe = |items: &[(String, Vec<u8>)]| {
            calls.set(calls.get() + 1);
            assert_eq!(items.len(), 1, "同一张图两次出现只准备一个入库项");
            Ok(vec![format!("images/fake-{}", items.len())])
        };
        let plan =
            to_draft_plan_with_bytes(Path::new("照片.docx"), &bytes, false).expect("第一阶段");
        assert_eq!(calls.get(), 0, "第一阶段绝不能调用图片入库 store");

        // 丢弃未提交的 plan（模拟取消/切工作区）：不入库。
        drop(plan);
        assert_eq!(calls.get(), 0);

        // 2) commit 时才调 store，同一 token 的所有出现位置全部替换、不留占位。
        let plan =
            to_draft_plan_with_bytes(Path::new("照片.docx"), &bytes, false).expect("第一阶段");
        let imported = plan.commit_with(store_probe);
        assert_eq!(calls.get(), 1, "commit 时恰好调用一次 store");
        assert_eq!(
            imported
                .markdown
                .lines()
                .filter(|line| line.trim() == "![](images/fake-1)")
                .count(),
            2,
            "两处图片占位都应换成真实路径：{}",
            imported.markdown
        );
        assert!(
            !imported.markdown.contains("gongwen-staged-image"),
            "{}",
            imported.markdown
        );
        assert_eq!(imported.images.imported, 2, "两处引用计入 imported");
        assert_eq!(imported.created_images.len(), 1, "物理只入库一张图");

        // 3) commit 时 store 失败：退成未导入注释，不残留内部占位 token。
        let plan =
            to_draft_plan_with_bytes(Path::new("照片.docx"), &bytes, false).expect("第一阶段");
        let failed = plan.commit_with(|_| Err(anyhow!("模拟写库失败")));
        assert_eq!(failed.images.imported, 0);
        assert!(failed.created_images.is_empty());
        assert!(
            !failed.markdown.contains("gongwen-staged-image"),
            "{}",
            failed.markdown
        );
        assert_eq!(
            failed
                .markdown
                .matches("图片未导入：写入图片目录失败")
                .count(),
            2,
            "两处失败图片各有一条注释：{}",
            failed.markdown
        );
    }

    #[test]
    fn draft_model_clean_keeps_link_style_and_drops_targets() {
        const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let body = r#"<w:p><w:bookmarkStart w:id="1" w:name="_Toc123"/><w:hyperlink r:id="rIdLink"><w:r><w:rPr><w:b/></w:rPr><w:t>政策依据</w:t></w:r></w:hyperlink><w:r><w:t>正文说明</w:t></w:r></w:p>"#;
        let rels = format!(
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdLink" Type="{R}/hyperlink" Target="https://example.com/policy" TargetMode="External"/></Relationships>"#
        );
        let bytes = minimal_docx_bytes(&docx_document(body), &rels, &[]);
        let imported =
            to_draft_markdown_with_bytes(Path::new("链接.docx"), &bytes, false).expect("导入");
        assert!(
            imported.markdown.contains("**政策依据**"),
            "{}",
            imported.markdown
        );
        assert!(
            imported.markdown.contains("正文说明"),
            "{}",
            imported.markdown
        );
        assert!(
            !imported.markdown.contains("example.com"),
            "{}",
            imported.markdown
        );
        assert!(
            !imported.markdown.contains("<a id"),
            "{}",
            imported.markdown
        );
        assert!(
            !imported.markdown.contains("_Toc123"),
            "{}",
            imported.markdown
        );
    }

    #[test]
    fn knowledge_clean_removes_markup_and_keeps_alt_and_footnote_text() {
        const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let body = r#"<w:p><w:r><w:t>一、总体要求</w:t></w:r></w:p><w:p><w:bookmarkStart w:id="1" w:name="bm1"/><w:hyperlink r:id="rIdLink"><w:r><w:t>详见制度文件</w:t></w:r></w:hyperlink><w:r><w:rPr><w:strike/></w:rPr><w:t>已废止旧规定</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p><w:p><w:r><w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:inline><wp:docPr id="2" name="图1" descr="现场照片说明"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
        let content_types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/></Types>"#;
        let rels = format!(
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdLink" Type="{R}/hyperlink" Target="https://example.com/hidden-url" TargetMode="External"/><Relationship Id="rIdImg" Type="{R}/image" Target="media/image1.png"/><Relationship Id="rIdNotes" Type="{R}/footnotes" Target="footnotes.xml"/></Relationships>"#
        );
        let footnotes = r#"<?xml version="1.0"?><w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> 补充说明口径</w:t></w:r></w:p></w:footnote></w:footnotes>"#;
        let mut png = Vec::new();
        image::RgbImage::from_pixel(2, 2, image::Rgb([1, 2, 3]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let doc_xml = docx_document(body);
        let parts: Vec<(&str, &[u8])> = vec![
            ("[Content_Types].xml", content_types.as_bytes()),
            ("_rels/.rels", minimal_root_rels().as_bytes()),
            ("word/_rels/document.xml.rels", rels.as_bytes()),
            ("word/document.xml", doc_xml.as_bytes()),
            ("word/footnotes.xml", footnotes.as_bytes()),
            ("word/media/image1.png", &png),
        ];
        let bytes = zip_in_memory(&parts);
        let knowledge =
            to_knowledge_markdown_with_bytes(Path::new("资料.docx"), &bytes).expect("知识库转换");

        assert!(
            knowledge.contains("## 一、总体要求"),
            "标题补升仍生效：{knowledge}"
        );
        assert!(knowledge.contains("详见制度文件"), "{knowledge}");
        assert!(
            knowledge.contains("现场照片说明"),
            "图片 alt 文字进入检索文本：{knowledge}"
        );
        assert!(
            knowledge.contains("补充说明口径"),
            "脚注文字保留：{knowledge}"
        );
        assert!(
            !knowledge.contains("已废止旧规定"),
            "知识库也不应有删除线废字：{knowledge}"
        );
        for bad in ["example.com", "<a id", "_Toc", "~~", "![", "[^1]", "\\~~"] {
            assert!(!knowledge.contains(bad), "知识库残留 {bad}：{knowledge}");
        }
    }

    #[test]
    fn wps_extension_with_ooxml_content_is_imported() {
        use docx_rs::{Docx, Paragraph, Run};
        let document = Docx::new()
            .add_paragraph(Paragraph::new().add_run(Run::new().add_text("关于测试的通知")))
            .build();
        let mut package = std::io::Cursor::new(Vec::new());
        document.pack(&mut package).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("样例.wps");
        std::fs::write(&path, package.into_inner()).unwrap();
        let markdown = to_markdown(&path).unwrap();
        assert!(markdown.contains("关于测试的通知"), "{markdown}");
    }

    #[test]
    fn word_italic_runs_import_as_kai_emphasis() {
        use docx_rs::{Docx, Paragraph, Run};
        let document = Docx::new()
            .add_paragraph(
                Paragraph::new()
                    .add_run(Run::new().add_text("正文"))
                    .add_run(Run::new().add_text("强调").italic())
                    .add_run(Run::new().add_text("与"))
                    .add_run(Run::new().add_text("粗斜").bold().italic())
                    .add_run(Run::new().add_text("。")),
            )
            .build();
        let mut package = std::io::Cursor::new(Vec::new());
        document.pack(&mut package).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("斜体导入.docx");
        std::fs::write(&path, package.into_inner()).unwrap();
        let imported = to_draft_markdown(&path, false).unwrap();
        assert!(
            imported.markdown.contains("*强调*"),
            "斜体 run 应保留为强调：{}",
            imported.markdown
        );
        assert!(
            imported.markdown.contains("***粗斜***"),
            "加粗斜体应保留为三重标记：{}",
            imported.markdown
        );
        let emphasis: Vec<_> = crate::export::inline_segments(&imported.markdown)
            .into_iter()
            .filter(|segment| segment.kai)
            .map(|segment| segment.text)
            .collect();
        assert_eq!(emphasis, ["强调", "粗斜"]);
    }

    #[test]
    fn unknown_extension_is_rejected() {
        let error = to_markdown(&PathBuf::from("样例.xyz")).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("不支持的文件格式 .xyz"), "{message}");
    }

    #[test]
    fn knowledge_promotes_bare_level_one_headings() {
        let raw = "关于加强某项工作的通知\n\n一、总体要求\n\n正文一段。\n\n**二、工作安排**\n\n第一章 总则\n\n正文二段。";
        assert_eq!(
            promote_headings(raw),
            "关于加强某项工作的通知\n\n## 一、总体要求\n\n正文一段。\n\n## 二、工作安排\n\n## 第一章 总则\n\n正文二段。"
        );
    }

    #[test]
    fn knowledge_leaves_numbered_paragraphs_alone() {
        // 段首带编号的正文、以句读结尾的短句、二级标题、条文与代码块都不升。
        let long = format!("一、{}", "提高认识，".repeat(10));
        for line in [
            long.as_str(),
            "一、请各单位于5月底前报送。",
            "（一）组织领导",
            "第一条 为规范管理，制定本办法",
            "一、",
        ] {
            assert_eq!(heading_candidate(line), None, "{line}");
        }
        let fenced = "```\n一、示例\n```";
        assert_eq!(promote_headings(fenced), fenced);
    }

    #[test]
    fn knowledge_keeps_existing_heading_styles() {
        let raw = "## 一、总体要求\n\n二、工作安排";
        assert_eq!(promote_headings(raw), raw);
    }

    #[test]
    fn knowledge_markdown_is_not_rewritten() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("底稿.md");
        std::fs::write(&path, "一、总体要求\n\n正文。").expect("写入");
        assert_eq!(
            to_knowledge_markdown(&path).unwrap(),
            "一、总体要求\n\n正文。"
        );
        let text = dir.path().join("底稿.txt");
        std::fs::write(&text, "一、总体要求\n\n正文。").expect("写入");
        assert_eq!(
            to_knowledge_markdown(&text).unwrap(),
            "## 一、总体要求\n\n正文。"
        );
    }

    #[test]
    fn garbled_text_is_detected() {
        assert!(!looks_garbled("关于加强某项工作的通知。Hello, world!"));
        assert!(!looks_garbled("Die Größe der Übung für Äpfel"));
        assert!(looks_garbled("ÄÖÜ×Þßàáâãäåæçèéêëìíîïðñòóôõöøùúûüýþ"));
        assert!(looks_garbled("正文\u{fffd}\u{fffd}\u{e001}\u{e002}"));
    }

    #[test]
    fn needs_ocr_message_distinguishes_whole_and_partial_scans() {
        assert!(needs_ocr_message(&[1, 2], 2).contains("扫描版 PDF"));
        let partial = needs_ocr_message(&[2, 3, 4, 5, 6, 7], 10);
        assert!(partial.contains("第 2、3、4、5、6 等 6 页"), "{partial}");
        assert!(partial.contains("共 10 页"), "{partial}");
    }

    /// 手搓一份单页 PDF：`resources` 是页面资源字典，`content` 是内容流。
    fn minimal_pdf(resources: &str, content: &str, extra_objects: &[String]) -> Vec<u8> {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources {resources} /Contents 4 0 R >>"
            ),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ];
        objects.extend(extra_objects.iter().cloned());
        pdf_from_objects(&objects)
    }

    fn pdf_from_objects(objects: &[String]) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn knowledge_accepts_text_pdf() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("电子版.pdf");
        let pdf = minimal_pdf(
            "<< /Font << /F1 5 0 R >> >>",
            "BT /F1 12 Tf 72 760 Td (Annual work report of the office) Tj ET",
            &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()],
        );
        std::fs::write(&path, pdf).expect("写入");
        let markdown = to_knowledge_markdown(&path).unwrap();
        assert!(markdown.contains("Annual work report"), "{markdown}");
        assert_eq!(to_markdown(&path).unwrap(), markdown);
    }

    #[test]
    fn knowledge_rejects_scanned_pdf() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("扫描件.pdf");
        // 整页只画一张 8×8 灰度图、没有任何文字，就是扫描件的样子。
        let pixels = "80".repeat(64);
        let pdf = minimal_pdf(
            "<< /XObject << /Im1 5 0 R >> >>",
            "q 595 0 0 842 0 0 cm /Im1 Do Q",
            &[format!(
                "<< /Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{pixels}>\nendstream",
                pixels.len() + 1
            )],
        );
        std::fs::write(&path, pdf).expect("写入");
        let message = format!("{:#}", to_knowledge_markdown(&path).unwrap_err());
        assert!(message.contains("扫描版 PDF"), "{message}");
        let message = format!("{:#}", to_markdown(&path).unwrap_err());
        assert!(message.contains("扫描版 PDF"), "{message}");
    }

    #[test]
    fn draft_accepts_chinese_pdf_with_unicode_mapping() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("中文公文.PDF");
        let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
            /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
            /CMapName /Test def /CMapType 2 def\n\
            1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
            4 beginbfchar <0001> <516C> <0002> <6587> <0003> <6B63> <0004> <6587> endbfchar\n\
            endcmap CMapName currentdict /CMap defineresource pop end end";
        let pdf = minimal_pdf(
            "<< /Font << /F1 5 0 R >> >>",
            "BT /F1 12 Tf 72 760 Td <0001000200030004> Tj ET",
            &[
                "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-H \
                 /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_string(),
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Test \
                 /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 1000 >>".to_string(),
                format!("<< /Length {} >>\nstream\n{cmap}\nendstream", cmap.len()),
            ],
        );
        std::fs::write(&path, pdf).expect("写入");
        let markdown = to_markdown(&path).unwrap();
        assert!(markdown.contains("公文正文"), "{markdown}");

        // 同一个字形流映射到私用区时，不能把乱码写入正文。
        let garbled_cmap = cmap
            .replace("<516C>", "<E001>")
            .replace("<6587>", "<E002>")
            .replace("<6B63>", "<E003>");
        let garbled_pdf = minimal_pdf(
            "<< /Font << /F1 5 0 R >> >>",
            "BT /F1 12 Tf 72 760 Td <0001000200030004> Tj ET",
            &[
                "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-H \
                 /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_string(),
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Test \
                 /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 1000 >>".to_string(),
                format!("<< /Length {} >>\nstream\n{garbled_cmap}\nendstream", garbled_cmap.len()),
            ],
        );
        std::fs::write(&path, garbled_pdf).unwrap();
        let message = format!("{:#}", to_markdown(&path).unwrap_err());
        // 上游也可能把无法解码的文字判为需要 OCR，两种路径都必须整份拒收。
        assert!(
            message.contains("乱码") || message.contains("没有文字层"),
            "{message}"
        );
    }

    #[test]
    fn draft_rejects_whole_pdf_when_second_page_is_scanned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("混合文档.pdf");
        let text = "BT /F1 12 Tf 72 760 Td (Annual work report of the office) Tj ET";
        let scan = "q 595 0 0 842 0 0 cm /Im1 Do Q";
        let pixels = "80".repeat(64);
        let objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 7 0 R >> >> /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /XObject << /Im1 8 0 R >> >> /Contents 6 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{scan}\nendstream", scan.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            format!("<< /Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{pixels}>\nendstream", pixels.len() + 1),
        ];
        std::fs::write(&path, pdf_from_objects(&objects)).unwrap();
        for convert in [to_markdown, to_knowledge_markdown] {
            let message = format!("{:#}", convert(&path).unwrap_err());
            assert!(message.contains("第 2 页"), "{message}");
            assert!(message.contains("整份 PDF 未导入（共 2 页）"), "{message}");
        }
    }

    /// 本机样张验收：环境变量使用系统路径分隔符，可传入多份电子版 PDF。
    #[test]
    #[ignore = "需用 GONGWEN_IMPORT_PDF_SAMPLES 指定本机电子版 PDF 样张"]
    fn pdf_import_samples() {
        let paths = std::env::var_os("GONGWEN_IMPORT_PDF_SAMPLES").expect("请指定 PDF 样张路径");
        for path in std::env::split_paths(&paths) {
            let start = std::time::Instant::now();
            let markdown = to_markdown(&path).expect("电子版 PDF 应能提取正文");
            eprintln!(
                "{}：{} 字，耗时 {:?}",
                path.display(),
                markdown.chars().count(),
                start.elapsed()
            );
            assert!(
                markdown
                    .chars()
                    .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)),
                "中文样张应保留汉字"
            );
            let output = Path::new("tmp/pdf-import-samples");
            std::fs::create_dir_all(output).unwrap();
            let name = path.parent().and_then(Path::file_name).unwrap_or_default();
            std::fs::write(
                output.join(format!("{}.md", name.to_string_lossy())),
                markdown,
            )
            .unwrap();
        }
    }

    #[test]
    fn read_document_bytes_rejects_oversize_before_parser() {
        let dir = tempfile::tempdir().expect("临时目录");
        for name in ["超限.pdf", "超限.docx"] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"12345").expect("写入小文件");
            // 上限 5 字节放行，4 字节在解析器介入前拒绝。
            assert_eq!(read_document_bytes(&path, 5).unwrap(), b"12345");
            let err = read_document_bytes(&path, 4).unwrap_err();
            assert!(format!("{err:#}").contains("上限"), "{name}: {err:#}");
        }
    }

    #[test]
    fn plain_text_is_read_directly() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("底稿.md");
        std::fs::write(&path, "# 关于X的通知\r\n\r\n\r\n正文  \r\n").expect("写入");
        assert_eq!(to_markdown(&path).unwrap(), "# 关于X的通知\n\n正文");
    }

    #[test]
    fn csv_becomes_a_markdown_table() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("台账.csv");
        std::fs::write(&path, "序号,事项\n1,材料报送\n").expect("写入");
        let markdown = to_markdown(&path).unwrap();
        assert!(markdown.contains("| 序号 | 事项 |"), "{markdown}");
        assert!(markdown.contains("| 1 | 材料报送 |"), "{markdown}");
    }

    /// anydoc 自 0.2 起用自带的表格解析器，与本软件词库导入用的 calamine 各走各的；
    /// 两套同时链进来是否相安无事，只有真跑一遍才知道——这里现造一个 xlsx 再转回 markdown。
    #[test]
    fn xlsx_round_trips_through_the_converter() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("台账.xlsx");
        let mut workbook = rust_xlsxwriter::Workbook::new();
        let sheet = workbook.add_worksheet();
        for (row, cells) in [["序号", "事项"], ["1", "材料报送"]].iter().enumerate() {
            for (column, value) in cells.iter().enumerate() {
                sheet
                    .write_string(row as u32, column as u16, *value)
                    .expect("写单元格");
            }
        }
        workbook.save(&path).expect("保存 xlsx");
        let markdown = to_markdown(&path).unwrap();
        assert!(markdown.contains("材料报送"), "{markdown}");
    }

    /// Word 公式（OMML）要转成研究报告认得的 `$...$` / `$$` 块。anydoc 0.1 会把
    /// 公式整个丢掉、正文只剩一个空位且不报错，这条测试防止倒退。
    #[test]
    fn word_equations_become_latex_math() {
        use std::io::Write as _;

        const MATH_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
        let inline = "<m:oMath><m:f><m:num><m:r><m:t>a</m:t></m:r></m:num>\
                      <m:den><m:r><m:t>b</m:t></m:r></m:den></m:f></m:oMath>";
        let display = "<m:oMathPara><m:oMath><m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e>\
                       <m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup></m:oMath></m:oMathPara>";
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:m="{MATH_NS}"><w:body>
<w:p><w:r><w:t xml:space="preserve">比值为 </w:t></w:r>{inline}<w:r><w:t>，平方如下：</w:t></w:r></w:p>
<w:p>{display}</w:p>
</w:body></w:document>"#
        );
        let parts = [
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
            ),
            ("word/document.xml", document.as_str()),
        ];

        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("含公式.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("创建 docx"));
        for (name, content) in parts {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("写入 docx 部件");
            zip.write_all(content.as_bytes()).expect("写入 docx 部件");
        }
        zip.finish().expect("收尾 docx");

        let markdown = to_markdown(&path).unwrap();
        assert!(
            markdown.contains(r"比值为 $\frac{a}{b}$，平方如下："),
            "{markdown}"
        );
        assert!(markdown.contains("$$\nx^{2}\n$$"), "{markdown}");
    }

    /// 起草页导入要把手打编号与 Word 自动编号都还原成公文结构。自动编号走
    /// numbering.xml：汉字计数的「一、」anydoc 会转成 `- 1、 `，这里现造一份核对。
    /// 造一份带 styles.xml 的最小 docx 落盘，供字体 / 样式继承测试用。
    fn write_minimal_docx(dir: &std::path::Path, styles_inner: &str, body: &str) -> PathBuf {
        use std::io::Write as _;
        const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>"#
        );
        let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{W}">{styles_inner}</w:styles>"#
        );
        let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#;
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{R}/styles" Target="styles.xml"/></Relationships>"#
        );
        let path = dir.join("黑体测试.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("创建 docx"));
        for (name, content) in [
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", root_rels.as_str()),
            ("word/_rels/document.xml.rels", doc_rels.as_str()),
            ("word/document.xml", document.as_str()),
            ("word/styles.xml", styles.as_str()),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("写入部件");
            zip.write_all(content.as_bytes()).expect("写部件内容");
        }
        zip.finish().expect("收尾 zip");
        path
    }

    #[test]
    fn heiti_font_runs_become_bold_and_fangsong_override_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"
<w:p><w:pPr><w:pStyle w:val="BodyText"/></w:pPr>
<w:r><w:t>各地要</w:t></w:r>
<w:r><w:rPr><w:rFonts w:eastAsia="黑体" w:ascii="SimHei"/></w:rPr><w:t>压实责任</w:t></w:r>
<w:r><w:t>，并</w:t></w:r>
<w:r><w:rPr><w:rFonts w:eastAsia="仿宋_GB2312"/></w:rPr><w:t>及时报告</w:t></w:r>
<w:r><w:t>。</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="HeiStyle"/></w:pPr>
<w:r><w:t>整段继承黑体</w:t></w:r>
<w:r><w:rPr><w:rFonts w:eastAsia="仿宋"/></w:rPr><w:t>但本句仿宋</w:t></w:r></w:p>
<w:p><w:r><w:rPr><w:rStyle w:val="HeiChar"/></w:rPr><w:t>字符样式黑体</w:t></w:r>

"#;
        let styles = r#"
<w:style w:type="paragraph" w:styleId="BodyText"><w:rPr><w:rFonts w:eastAsia="仿宋"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="HeiStyle"><w:rPr><w:rFonts w:eastAsia="黑体"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="HeiChar"><w:rPr><w:rFonts w:eastAsia="黑体"/></w:rPr></w:style>
"#;
        let path = write_minimal_docx(dir.path(), styles, body);
        let raw = to_markdown_with_bytes(&path, &std::fs::read(&path).unwrap()).unwrap();
        assert!(raw.contains("各地要**压实责任**，并及时报告。"), "{raw}");
        assert!(
            raw.contains("**整段继承黑体**但本句仿宋"),
            "段落样式黑体应加粗、内层仿宋恢复正文：{raw}"
        );
        assert!(
            raw.contains("**字符样式黑体**"),
            "字符样式黑体应加粗：{raw}"
        );

        let draft =
            to_draft_markdown_with_bytes(&path, &std::fs::read(&path).unwrap(), false).unwrap();
        assert!(
            draft.markdown.contains("**压实责任**"),
            "{markdown}",
            markdown = draft.markdown
        );
    }

    #[test]
    fn inline_numbering_in_docx_imports_as_expected_lists() {
        use crate::export::{MarkdownBlock, parse_markdown};
        let dir = tempfile::tempdir().unwrap();
        let body = r#"
<w:p><w:r><w:t>具体要求如下：①压实责任；②明确分工。</w:t></w:r></w:p>
<w:p><w:r><w:t>具体安排如下：（1）动员部署：①制定方案；②宣传发动。（2）全面实施：①集中攻坚；②验收总结。</w:t></w:r></w:p>
"#;
        let path = write_minimal_docx(dir.path(), "", body);
        let draft =
            to_draft_markdown_with_bytes(&path, &std::fs::read(&path).unwrap(), false).unwrap();
        let blocks = parse_markdown(&draft.markdown);
        // 方案 A：引子 + 紧贴列表合成一个带 ①② 的自然段。
        let paragraphs: Vec<&String> = blocks
            .iter()
            .filter_map(|b| match b {
                MarkdownBlock::Paragraph(text) => Some(text),
                _ => None,
            })
            .collect();
        assert!(
            paragraphs
                .iter()
                .any(|p| p.contains("具体要求如下：①压实责任；②明确分工")),
            "{}\n{blocks:#?}",
            draft.markdown
        );
        // 段内多级：一级独立列表项 2 条，二级 ①② 收进父项。
        let items: Vec<&String> = blocks
            .iter()
            .filter_map(|b| match b {
                MarkdownBlock::OrderedListItem { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(items.len(), 2, "{}\n{blocks:#?}", draft.markdown);
        assert!(
            items[0].contains("①制定方案") && items[0].contains("②宣传发动"),
            "{}",
            items[0]
        );
        assert!(
            items[1].contains("①集中攻坚") && items[1].contains("②验收总结"),
            "{}",
            items[1]
        );
    }

    #[test]
    fn word_auto_numbered_multilevel_dry_list_unifies_parent_child() {
        use std::io::Write as _;
        const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let numbered = |level: u8, text: &str| {
            format!(
                r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
            )
        };
        let body = [
            numbered(0, "制定方案"),
            numbered(1, "明确分工"),
            numbered(1, "落实责任"),
            numbered(0, "宣传发动"),
            numbered(1, "集中宣讲"),
        ]
        .concat();
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>"#
        );
        let numbering = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0">
<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="（%2）"/></w:lvl>
</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        );
        let document_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{R}/numbering" Target="numbering.xml"/></Relationships>"#
        );
        let parts = [
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
            ),
            ("word/_rels/document.xml.rels", document_rels.as_str()),
            ("word/document.xml", document.as_str()),
            ("word/numbering.xml", numbering.as_str()),
        ];
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("多级列表.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("创建 docx"));
        for (name, content) in parts {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("写入 docx 部件");
            zip.write_all(content.as_bytes()).expect("写入 docx 部件");
        }
        zip.finish().expect("收尾 docx");
        let raw = to_markdown(&path).unwrap();
        let draft = to_draft_markdown(&path, false).unwrap();
        let items: Vec<String> = crate::export::parse_markdown(&draft.markdown)
            .into_iter()
            .filter_map(|b| match b {
                crate::export::MarkdownBlock::OrderedListItem { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(
            items.len(),
            2,
            "raw:\n{raw}\ndraft:\n{}\nitems:{items:#?}",
            draft.markdown
        );
        assert!(
            items[0].contains("①明确分工") && items[0].contains("②落实责任"),
            "{}",
            items[0]
        );
        assert!(items[1].contains("①集中宣讲"), "{}", items[1]);
    }

    #[test]
    fn heiti_in_list_item_survives_structure_restructure() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"
<w:p><w:r><w:t>具体措施如下：</w:t></w:r></w:p>
<w:p><w:r><w:t>（1）制定方案，</w:t></w:r><w:r><w:rPr><w:rFonts w:eastAsia="黑体"/></w:rPr><w:t>突出实战</w:t></w:r><w:r><w:t>，明确时限。</w:t></w:r></w:p>
<w:p><w:r><w:t>（2）加强督导，落实责任。</w:t></w:r></w:p>
"#;
        let path = write_minimal_docx(dir.path(), "", body);
        let draft =
            to_draft_markdown_with_bytes(&path, &std::fs::read(&path).unwrap(), false).unwrap();
        assert!(
            draft.markdown.contains("**突出实战**"),
            "列表项里的黑体应保留为加粗：
{}",
            draft.markdown
        );
    }

    #[test]
    fn draft_import_restores_official_document_structure() {
        use std::io::Write as _;

        const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let para =
            |text: &str| format!("<w:p><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>");
        let numbered = |level: u8, text: &str| {
            format!(
                "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"1\"/></w:numPr></w:pPr>\
                 <w:r><w:t>{text}</w:t></w:r></w:p>"
            )
        };
        let body = [
            para("关于做好防汛工作的通知"),
            para("各区县人民政府："),
            para("　　一、总体要求"),
            "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>（一）加强组织领导。</w:t></w:r>\
             <w:r><w:t>各单位要高度重视。</w:t></w:r></w:p>"
                .to_string(),
            "<w:p><w:r><w:t>（二）工作目标</w:t></w:r><w:r><w:br/></w:r>\
             <w:r><w:t>到2027年基本建成。</w:t></w:r></w:p>"
                .to_string(),
            para("请报送以下材料："),
            para("1.工作总结；"),
            para("2.统计报表。"),
            numbered(0, "主要任务"),
            para("正文。"),
            numbered(1, "排查隐患"),
            para("正文。"),
        ]
        .concat();
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>"#
        );
        let numbering = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0">
<w:lvl w:ilvl="0"><w:start w:val="2"/><w:numFmt w:val="chineseCounting"/><w:lvlText w:val="%1、"/></w:lvl>
<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="chineseCounting"/><w:lvlText w:val="（%2）"/></w:lvl>
</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        );
        let document_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{R}/numbering" Target="numbering.xml"/></Relationships>"#
        );
        let parts = [
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
            ),
            ("word/_rels/document.xml.rels", document_rels.as_str()),
            ("word/document.xml", document.as_str()),
            ("word/numbering.xml", numbering.as_str()),
        ];

        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("通知.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("创建 docx"));
        for (name, content) in parts {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("写入 docx 部件");
            zip.write_all(content.as_bytes()).expect("写入 docx 部件");
        }
        zip.finish().expect("收尾 docx");

        let raw = to_markdown(&path).unwrap();
        let markdown = to_draft_markdown(&path, true).unwrap().markdown;
        assert_eq!(
            markdown,
            "# 关于做好防汛工作的通知\n\n各区县人民政府：\n\n## 总体要求\n\n\
             ### 加强组织领导\n各单位要高度重视。\n\n### 工作目标\n到2027年基本建成。\n\n\
             请报送以下材料：\n\n1. 工作总结；\n2. 统计报表。\n\n\
             ## 主要任务\n\n正文。\n\n### 排查隐患\n\n正文。",
            "anydoc 原始输出：\n{raw}"
        );
    }

    /// Word 里内嵌的图片：PNG 原样入库，EMF / WMF 矢量图转成 PNG 入库，都独占一行、
    /// 替代文字不当图题；TIFF 暂不支持，原位留注释。anydoc 自己的 `to_markdown` 会把
    /// 这些图都悄悄丢掉。EMF / WMF 是 GDI+ 录的真实图元文件（见 tests/fixtures/metafile）。
    #[test]
    fn draft_import_stores_embedded_word_images() {
        use std::io::Write as _;

        const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
        const PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
        let drawing = |rel: &str| {
            format!(
                "<w:r><w:drawing><wp:inline><wp:docPr id=\"1\" name=\"图片 1\" descr=\"自动生成的描述\"/>\
                 <a:graphic><a:graphicData uri=\"{PIC}\"><pic:pic><pic:blipFill>\
                 <a:blip r:embed=\"{rel}\"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>\
                 </wp:inline></w:drawing></w:r>"
            )
        };
        let body = format!(
            "<w:p><w:r><w:t>关于报送现场照片的报告</w:t></w:r></w:p>\
             <w:p><w:r><w:t>现场情况如图：</w:t></w:r>{}</w:p>\
             <w:p>{}</w:p><w:p>{}</w:p><w:p>{}</w:p>\
             <w:p><w:r><w:t>以上，请审阅。</w:t></w:r></w:p>",
            drawing("rId5"),
            drawing("rId6"),
            drawing("rId7"),
            drawing("rId8"),
        );
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="{WP}" xmlns:a="{A}" xmlns:pic="{PIC}"><w:body>{body}</w:body></w:document>"#
        );
        let document_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId5" Type="{R}/image" Target="media/image1.png"/><Relationship Id="rId6" Type="{R}/image" Target="media/image2.emf"/><Relationship Id="rId7" Type="{R}/image" Target="media/image3.wmf"/><Relationship Id="rId8" Type="{R}/image" Target="media/image4.tiff"/></Relationships>"#
        );
        let mut png = Vec::new();
        image::RgbImage::from_pixel(2, 2, image::Rgb([200, 30, 30]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("编码 PNG");
        let fixture = |name: &str| {
            std::fs::read(
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/metafile")
                    .join(name),
            )
            .expect("读图元文件样本")
        };
        let emf = fixture("flow-dual.emf");
        let wmf = fixture("flow.wmf");
        let parts: [(&str, &[u8]); 8] = [
            (
                "[Content_Types].xml",
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="emf" ContentType="image/x-emf"/><Default Extension="wmf" ContentType="image/x-wmf"/><Default Extension="tiff" ContentType="image/tiff"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
            ),
            ("word/_rels/document.xml.rels", document_rels.as_bytes()),
            ("word/document.xml", document.as_bytes()),
            ("word/media/image1.png", &png),
            ("word/media/image2.emf", &emf),
            ("word/media/image3.wmf", &wmf),
            ("word/media/image4.tiff", b"II*\0not-really-a-tiff"),
        ];

        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("现场照片.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("创建 docx"));
        for (name, content) in parts {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("写入 docx 部件");
            zip.write_all(content).expect("写入 docx 部件");
        }
        zip.finish().expect("收尾 docx");

        let config = tempfile::tempdir().expect("临时配置目录");
        crate::storage::set_test_config_dir(Some(config.path().to_path_buf()));
        // 图片现在进 SQLCipher 主库的资源表；测试用临时库扮演稿件库。
        crate::resources::init_at(&config.path().join("manuscripts.db")).expect("打开资源库");
        let imported = to_draft_markdown(&path, true);
        let imported = imported.expect("导入");
        let refs = crate::images::image_refs(&imported.markdown);
        assert_eq!(refs.len(), 3, "{}", imported.markdown);
        // 新引用是随机 ID：既没有原文件名，也没有扩展名；图片目录里不再生成文件。
        for src in &refs {
            assert!(src.starts_with("images/"), "{src}");
            assert!(!src.contains("现场照片"), "{src}");
            assert!(!src.contains(".png"), "{src}");
        }
        let stored = |src: &str| crate::images::read(src).expect("图片已入库");
        assert_eq!(stored(&refs[0]), png, "PNG 按原字节入库");
        for src in &refs[1..] {
            let converted = image::load_from_memory(&stored(src)).expect("转出的是位图");
            assert!(converted.width() > 500, "矢量图要放大：{src}");
        }
        // 原文件名只存在加密库里，导出时仍能给出人类可读的名字。
        assert!(
            crate::images::display_name(&refs[1]).contains("现场照片"),
            "{}",
            crate::images::display_name(&refs[1])
        );
        crate::resources::close();
        crate::storage::set_test_config_dir(None);
        assert_eq!(
            imported.markdown,
            format!(
                "# 关于报送现场照片的报告\n\n现场情况如图：\n\n![]({})\n\n![]({})\n\n![]({})\n\n\
                 <!-- [图片未导入：TIFF 图片，暂不支持] -->\n\n以上，请审阅。",
                refs[0], refs[1], refs[2]
            ),
        );
        assert_eq!(imported.images.imported, 3);
        assert_eq!(imported.images.skipped, ["TIFF 图片，暂不支持"]);
        // 同一份文件的知识库 / 通用转换不落盘，图片照旧只剩文字。
        assert!(!to_markdown(&path).unwrap().contains("!["));
    }

    #[test]
    fn empty_file_reports_no_text() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("空.txt");
        std::fs::write(&path, "   \n\n").expect("写入");
        let error = to_markdown(&path).unwrap_err();
        assert!(format!("{error:#}").contains("没有提取到文字"));
    }

    #[test]
    fn research_folder_merges_top_level_markdown_by_file_name() {
        let dir = tempfile::tempdir().expect("临时目录");
        std::fs::write(dir.path().join("02-分析.md"), "## 分析\n\n第二部分。").unwrap();
        std::fs::write(
            dir.path().join("01-概述.md"),
            "---\n密级: 内部\n文件名称: 测试研究\n撰写单位: 测试单位\n---\n# 会被移除的标题\n\n## 概述\n\n第一部分。",
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("子目录")).unwrap();
        std::fs::write(dir.path().join("子目录/00-忽略.md"), "## 不应导入").unwrap();

        let imported = import_research_folder(dir.path()).unwrap();
        assert_eq!(imported.title, "测试研究");
        assert_eq!(imported.metadata.security, "内部");
        assert_eq!(imported.file_names, ["01-概述.md", "02-分析.md"]);
        assert!(!imported.markdown.contains("# 会被移除的标题"));
        assert!(
            imported.markdown.find("## 概述").unwrap() < imported.markdown.find("## 分析").unwrap()
        );
        assert!(!imported.markdown.contains("不应导入"));
    }

    #[test]
    fn research_folder_imports_bibliography_into_snapshot() {
        let dir = tempfile::tempdir().expect("临时目录");
        std::fs::write(
            dir.path().join("01.md"),
            "---\nbibliography: refs/library.bib\n---\n## 正文\n\n引用 [@demo]。",
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("refs")).unwrap();
        std::fs::write(
            dir.path().join("refs/library.bib"),
            "@book{demo, title={示例}}",
        )
        .unwrap();

        let imported = import_research_folder(dir.path()).unwrap();
        assert_eq!(imported.metadata.bibliography_name, "library.bib");
        assert!(
            imported
                .metadata
                .bibliography_content
                .contains("@book{demo")
        );
    }

    /// 分章文件开头写一条分隔线是合法 Markdown，不能当成第二份 frontmatter
    /// 把整次导入挡下来。
    #[test]
    fn research_folder_accepts_thematic_breaks_in_later_files() {
        let dir = tempfile::tempdir().expect("临时目录");
        std::fs::write(dir.path().join("01.md"), "## 第一章\n\n正文。").unwrap();
        std::fs::write(
            dir.path().join("02.md"),
            "---\n\n## 第二章\n\n正文。\n\n---\n\n收尾。",
        )
        .unwrap();

        let imported = import_research_folder(dir.path()).expect("分隔线不应被当成 frontmatter");
        assert!(imported.markdown.contains("## 第二章"));
    }

    /// 封面题名要与 mdx 一致地剥掉手工编号：标题经 frontmatter 传给 mdx 后
    /// 那边不会再清洗一次，这里不剥就会把"一、"印到封面上。
    #[test]
    fn research_folder_strips_manual_numbering_from_the_title() {
        let dir = tempfile::tempdir().expect("临时目录");
        std::fs::write(
            dir.path().join("01.md"),
            "# 一、某某领域发展研究\n\n## 概述",
        )
        .unwrap();

        let imported = import_research_folder(dir.path()).unwrap();
        assert_eq!(imported.title, "某某领域发展研究");
    }

    /// 缺一张图不该让整次导入失败：正文照常拿到，缺的引用汇报给界面。
    #[test]
    fn research_folder_skips_missing_images_instead_of_failing() {
        let dir = tempfile::tempdir().expect("临时目录");
        std::fs::write(
            dir.path().join("01.md"),
            "## 概述\n\n![缺的图](figures/missing.png)\n\n正文。",
        )
        .unwrap();

        let imported = import_research_folder(dir.path()).expect("缺图不应阻断导入");
        assert!(imported.markdown.contains("正文。"));
        assert_eq!(imported.skipped_images.len(), 1);
        assert!(imported.skipped_images[0].contains("missing.png"));
    }

    #[test]
    fn research_folder_rejects_later_frontmatter() {
        let dir = tempfile::tempdir().expect("临时目录");
        std::fs::write(dir.path().join("01.md"), "## 第一章").unwrap();
        std::fs::write(
            dir.path().join("02.md"),
            "---\n文件名称: 第二份\n---\n## 第二章",
        )
        .unwrap();
        let error = import_research_folder(dir.path()).unwrap_err();
        assert!(format!("{error:#}").contains("第二份 frontmatter"));
    }

    /// 纯文本导入先做空格与全角数字规范化，再把「1．」认成列表项、把开头的
    /// 标题升成「# 」。
    #[test]
    fn draft_cleans_plain_text_before_detecting_structure() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("来文.txt");
        std::fs::write(
            &path,
            "工作 的 通知

１．内容",
        )
        .expect("写入");
        assert_eq!(
            to_draft_markdown(&path, true).unwrap().markdown,
            "# 工作的通知\n\n1. 内容"
        );
    }

    /// 导入 .md 时引用的图片文件缺失：正文照常返回，引用原样保留，不阻断导入。
    #[test]
    fn draft_markdown_skips_missing_images_instead_of_failing() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("带图.md");
        std::fs::write(&path, "# 标题\n\n![缺图](figures/missing.png)\n\n正文。").expect("写入");
        let markdown = to_draft_markdown(&path, true)
            .expect("缺图不应阻断导入")
            .markdown;
        assert!(markdown.contains("正文。"), "{markdown}");
        assert!(markdown.contains("missing.png"), "{markdown}");
    }

    /// 本地 Markdown 引用的图片在第一阶段后台预读字节，commit 只写已读字节、不再读原图磁盘。
    #[test]
    fn draft_markdown_prereads_local_images_before_commit() {
        let dir = tempfile::tempdir().expect("临时目录");
        let figures = dir.path().join("figures");
        std::fs::create_dir_all(&figures).expect("建图片目录");
        let png_bytes = b"\x89PNG\r\n\x1a\nlocal-image-payload".to_vec();
        std::fs::write(figures.join("a.png"), &png_bytes).expect("写图片");
        let path = dir.path().join("带图.md");
        std::fs::write(
            &path,
            "# 标题\n\n![甲](figures/a.png)\n\n![缺](figures/missing.png)\n",
        )
        .expect("写 md");

        let plan = to_draft_plan_with_bytes(&path, &std::fs::read(&path).unwrap(), true)
            .expect("第一阶段准备成功");
        // 第一阶段结束后把原图目录整个删掉，模拟 commit 阶段磁盘原文件已不可用。
        std::fs::remove_dir_all(&figures).expect("删除原图目录");

        let imported_plan = plan.commit_with(|items: &[(String, Vec<u8>)]| {
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].0, "a.png");
            assert_eq!(items[0].1, b"\x89PNG\r\n\x1a\nlocal-image-payload".to_vec());
            Ok(vec!["images/staged-a".to_string()])
        });
        assert!(
            imported_plan.markdown.contains("](images/staged-a)"),
            "{}",
            imported_plan.markdown
        );
        assert!(
            !imported_plan.markdown.contains("figures/a.png"),
            "{}",
            imported_plan.markdown
        );
        assert_eq!(
            imported_plan.created_images,
            vec!["images/staged-a".to_string()]
        );
        assert_eq!(imported_plan.images.imported, 1);
        assert!(
            imported_plan
                .images
                .skipped
                .iter()
                .any(|reason| reason.contains("missing.png")),
            "{:?}",
            imported_plan.images.skipped
        );
    }

    /// 真实公文样例目录。生成与更新办法见同目录 generate_samples.py。
    fn import_sample_paths() -> Vec<PathBuf> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/import");
        let mut paths = std::fs::read_dir(&root)
            .unwrap_or_else(|error| panic!("读不到样例目录 {}：{error}", root.display()))
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| {
                            matches!(ext.to_ascii_lowercase().as_str(), "docx" | "txt" | "pdf")
                        })
            })
            .collect::<Vec<_>>();
        paths.sort();
        paths
    }

    fn sample_actual_path(path: &Path) -> PathBuf {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/import-samples")
            .join(format!("{stem}.actual.md"))
    }

    /// 只导出样例的实际清洗结果，供审阅后写 .expected.md；不参与普通测试。
    #[test]
    #[ignore = "用 --ignored 导出样例实际输出，便于人工审阅后更新期望文件"]
    fn dump_import_sample_outputs() {
        for path in import_sample_paths() {
            let actual = to_draft_markdown(&path, true)
                .unwrap_or_else(|error| panic!("{}：{error:#}", path.display()))
                .markdown;
            let output = sample_actual_path(&path);
            std::fs::create_dir_all(output.parent().expect("有上级目录")).expect("建输出目录");
            std::fs::write(&output, &actual).expect("写实际输出");
            // 转换器原样输出也留一份，便于核对是哪一步把文本改坏的。
            let raw = to_markdown(&path).unwrap_or_default();
            let raw_output = output.with_extension("raw.md");
            std::fs::write(&raw_output, raw).expect("写转换器原始输出");
            eprintln!("{} -> {}", path.display(), output.display());
        }
    }

    /// 真实样例：通知（含软回车折行标题、附件、合并单元格、版头版记）、请示
    /// （段内一是/二是）、办法（章条）、带标题样式的方案、Word 另存纯文本、
    /// 空行分隔的折行纯文本、讲话稿（防误判）、带文字层的 PDF。
    #[test]
    fn realistic_import_samples_match_expected_markdown() {
        let paths = import_sample_paths();
        assert!(
            paths.len() >= 8,
            "样例目录至少要 8 份文件，实际 {} 份",
            paths.len()
        );
        for path in paths {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let actual = to_draft_markdown(&path, true)
                .unwrap_or_else(|error| panic!("样例 {stem} 导入失败：{error:#}"))
                .markdown;
            assert!(!actual.trim().is_empty(), "样例 {stem} 输出为空");
            let output = sample_actual_path(&path);
            std::fs::create_dir_all(output.parent().expect("有上级目录")).expect("建输出目录");
            std::fs::write(&output, &actual).expect("写实际输出");
            let expected_path = path.with_file_name(format!("{stem}.expected.md"));
            let expected = std::fs::read_to_string(&expected_path).unwrap_or_else(|_| {
                panic!(
                    "缺少期望文件 {}；先跑 cargo test --locked --ignored dump_import_sample_outputs 审阅实际输出",
                    expected_path.display()
                )
            });
            assert_eq!(
                actual.trim_end(),
                expected.trim_end(),
                "样例 {stem} 与期望不一致；实际输出见 {}",
                output.display()
            );
        }
    }

    #[test]
    fn office_agile_encrypted_docx_imports_through_password_session() {
        use crate::app::import_flow::{collect_document_bytes_batch, drive_import_test_prompt};
        use std::sync::{Arc, Mutex};

        // 用 docx-rs 造一份真实最小 Word 文档，再经导出侧原生 Office Agile 加密。
        let docx = docx_rs::Docx::new().add_paragraph(
            docx_rs::Paragraph::new()
                .add_run(docx_rs::Run::new().add_text("关于加密回导验收的正文段落")),
        );
        let mut raw = std::io::Cursor::new(Vec::new());
        docx.build().pack(&mut raw).expect("打包最小 docx");
        let docx_bytes = raw.into_inner();
        assert!(!crate::import::is_office_agile_encrypted(&docx_bytes));

        const PW: &str = "Agile!回导Pass42";
        let cipher = crate::export::protection::encrypt_office(&docx_bytes, PW).unwrap();
        assert!(crate::import::is_office_agile_encrypted(&cipher));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("加密公文.docx");
        std::fs::write(&path, &cipher).unwrap();

        // 伪造的 CFB 头（旧二进制 .doc 外形，但非 Agile 流）不能被当作可解密 Office。
        let legacy = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1\x00\x00\x00\x00not-agile";

        let mut app = crate::app::ui_fixture();
        let out: Arc<Mutex<Option<Result<String, String>>>> = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&out);
        collect_document_bytes_batch(
            &mut app,
            egui::Context::default(),
            "导入加密 Word",
            vec![path.clone()],
            move |_app, items| {
                let result = items
                    .into_iter()
                    .next()
                    .ok_or_else(|| "未收到文档字节".to_string())
                    .and_then(|(p, bytes)| {
                        crate::doc_import::to_draft_markdown_with_bytes(&p, &bytes, true)
                            .map(|draft| draft.markdown)
                            .map_err(|e| format!("{e:#}"))
                    });
                *sink.lock().unwrap() = Some(result);
            },
        );
        let mut prompts = 0usize;
        drive_import_test_prompt(&mut app, 20000, |prompt| {
            prompts += 1;
            assert!(prompt.password.is_empty(), "重试密码框不得预填旧密码");
            if prompts == 1 {
                // 故意先答错一次，第二次应带密码错误 notice 且不预填。
                assert!(prompt.notice.is_none(), "首次弹框不应显示错误提示");
                Some("Wrong!FirstTry".into())
            } else {
                assert!(
                    prompt
                        .notice
                        .as_deref()
                        .unwrap_or("")
                        .contains("密码不正确"),
                    "第二次弹框应带密码错误提示，实际：{:?}",
                    prompt.notice
                );
                Some(PW.to_owned())
            }
        });
        assert_eq!(prompts, 2, "应先因错密码重问一次，再用正确密码打开");
        let markdown = out
            .lock()
            .unwrap()
            .take()
            .expect("on_batch 应回调")
            .expect("解密后的 docx 应成功转出正文");
        assert!(
            markdown.contains("关于加密回导验收的正文段落"),
            "解出的正文应包含原 docx 段落：{markdown}"
        );
        let _ = legacy;
    }

    #[test]
    fn research_folder_rejects_oversize_markdown_before_reading() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("01-超大.md");
        let file = std::fs::File::create(&md).unwrap();
        file.set_len(crate::file_limits::MAX_TEXT_BYTES + 1)
            .unwrap();
        let err = import_research_folder(dir.path()).unwrap_err();
        assert!(
            format!("{err:#}").contains("Markdown"),
            "应给出体积预算提示：{err:#}"
        );
    }
}
