//! 研究报告导出：frontmatter、插图与参考文献组织为内存输入，交给固定版本 mdx：
//! Word 由 mdx 的 research 转换器生成，PDF 由 mdx 整理排版数据、`export::typst::research`
//! 排版。两者的普通段落与列表都由 `typst::research_body::blocks` 统一解析成块。

use crate::export::parse::{MarkdownBlock, TableSpan, table_span_at};
use crate::models::{DraftInput, NumberingConfig};
use anyhow::{Context, Result};
use std::collections::HashMap;
#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 生成包含封面元数据的完整 Markdown。正文始终与元数据分开维护，避免模型或正文
/// 编辑器改写密级、编号、单位和日期。
pub(crate) fn markdown_with_frontmatter(
    input: &DraftInput,
    markdown: &str,
    bibliography: Option<&str>,
    numbering: &NumberingConfig,
) -> String {
    let meta = &input.research;
    let raw_body = markdown.trim_start_matches('\u{feff}').trim();
    let (subtitle, masked_body) = if meta.template.is_official() {
        extract_official_subtitle(raw_body)
    } else {
        // 经典 / 研究终端不按副标题版式排：注释标记行置空不露源码，文字行留作普通正文段。
        (None, blank_subtitle_marker_lines(raw_body))
    };
    let mut lines = vec![
        "---".to_string(),
        format!("密级: {}", one_line(&meta.security)),
        format!("文件类型: {}", one_line(&meta.file_type)),
        format!("文件编号: {}", one_line(&meta.file_number)),
        format!("文件版本号: {}", one_line(&meta.version)),
        format!("撰写单位: {}", one_line(&meta.institution)),
        format!("撰写时间: {}", one_line(&meta.date)),
        format!("文件名称: {}", one_line(&input.title_hint)),
    ];
    // 导出的源码记录主题/正文格式；正文编辑器仍只保存正文。
    lines.push(format!(
        "研究模板: {}",
        match meta.template {
            crate::models::ResearchTemplate::Terminal => "terminal",
            crate::models::ResearchTemplate::Official => "official",
            crate::models::ResearchTemplate::Classic => "classic",
        }
    ));
    if !meta.cover_style.is_default() {
        lines.push(format!("封面版式: {}", meta.cover_style.as_key()));
    }
    if meta.template.is_official() {
        lines.push(format!("标题编号: {}", heading_numbering_value(numbering)));
    }
    lines.push(format!(
        "研究配色: {}",
        if meta.palette == crate::models::ResearchPalette::Dark {
            "dark"
        } else {
            "bright"
        }
    ));
    if !meta.security_years.trim().is_empty() {
        lines.insert(2, format!("保密年限: {}", one_line(&meta.security_years)));
    }
    // 封面题名的分行与横向压缩比由这里按公文标题的规矩算好（jieba 分词 + 本单位
    // 词表），PDF、Word、预览三处断在同一个地方。一行放得下就不写分行；
    // 只在压缩单行时写压缩比。
    if let Some(title) = cover_title(input, markdown) {
        // 题名分行按去掉行内强调标记后的纯文本算，封面三端都不印星号。
        let clean_title = crate::export::strip_redline(&super::table::plain_keep_marks(&title));
        let cover_style = meta.cover_style.resolve(meta.template);
        let layout = super::title::research_cover_title_layout(cover_style, &clean_title);
        if layout.lines.len() > 1 {
            lines.push(format!("题名分行: {}", layout.lines.join("｜")));
        }
        if layout.scale_percent < 100 {
            lines.push(format!("题名压缩: {}", layout.scale_percent));
        }
    }
    if let Some(subtitle) = &subtitle {
        lines.push(format!(
            "副标题: {}",
            one_line(&super::table::plain_keep_marks(subtitle))
        ));
    }
    // 封面的可选行：留空就不写，mdx 据此不排那一行。
    for (key, value) in [
        ("标识行", &meta.ident),
        ("署名", &meta.byline),
        ("外文原题", &meta.original_title),
    ] {
        if !value.trim().is_empty() {
            lines.push(format!("{key}: {}", one_line(value)));
        }
    }
    if let Some(path) = bibliography.filter(|path| !path.trim().is_empty()) {
        lines.push(format!("bibliography: {}", one_line(path)));
    }
    lines.push("---".to_string());
    lines.push(String::new());
    let body = apply_toc_switch(&masked_body, meta.toc);
    lines.push(write_numbered_tables(&body, numbering));
    lines.push(String::new());
    lines.join("\n")
}

/// 公文格式的标题编号经 front matter 传给 mdx。两边各自维护模型类型，
/// 这里用 serde 的 snake_case 名称作为稳定协议，PDF 与 Word 都按同一行生成。
fn heading_numbering_value(numbering: &NumberingConfig) -> String {
    use crate::models::HeadingNumbering;
    let key = |style: HeadingNumbering| match style {
        HeadingNumbering::Chinese => "chinese",
        HeadingNumbering::ChineseParen => "chinese_paren",
        HeadingNumbering::FullDigitParen => "full_digit_paren",
        HeadingNumbering::HalfDigitParen => "half_digit_paren",
        HeadingNumbering::DecimalDot => "decimal_dot",
        HeadingNumbering::ChapterDigit => "chapter_digit",
        HeadingNumbering::ChapterChinese => "chapter_chinese",
        HeadingNumbering::Part => "part",
        HeadingNumbering::SectionDigit => "section_digit",
    };
    [
        numbering.heading1,
        numbering.heading2,
        numbering.heading3,
        numbering.heading4,
    ]
    .into_iter()
    .map(key)
    .collect::<Vec<_>>()
    .join(",")
}

/// 是否是一行目录标记（`<!-- [目录] -->` 及其英文变体，写法跟着 mdx 的
/// `common::markers` 走）。
pub(crate) fn is_toc_marker(line: &str) -> bool {
    let Some(inner) = line
        .trim()
        .strip_prefix("<!--")
        .and_then(|rest| rest.strip_suffix("-->"))
    else {
        return false;
    };
    matches!(
        inner
            .trim()
            .trim_start_matches(['[', '【'])
            .trim_end_matches([']', '】'])
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "目录" | "toc" | "contents" | "tableofcontents"
    )
}

/// 正文里有没有目录标记（代码围栏里的示例不算）。
pub(crate) fn has_toc_marker(markdown: &str) -> bool {
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if fence.feed(line) {
            continue;
        }
        if is_toc_marker(trimmed) {
            return true;
        }
    }
    false
}

/// 目录开关对导出正文的影响：
/// - `None`：沿用旧行为，只认正文里的 `<!-- [目录] -->`；
/// - `Some(false)`：去掉正文里的目录标记，不排目录；
/// - `Some(true)`：没有标记时在题名之后（没有题名就是文首）补一个目录标记。
fn apply_toc_switch(markdown: &str, toc: Option<bool>) -> String {
    match toc {
        None => markdown.to_string(),
        Some(false) => {
            let mut output = String::with_capacity(markdown.len());
            let mut fence = crate::markdown_syntax::FenceTracker::new();
            for line in markdown.split_inclusive('\n') {
                if fence.feed(line) {
                    output.push_str(line);
                    continue;
                }
                if is_toc_marker(line.trim()) {
                    continue;
                }
                output.push_str(line);
            }
            output
        }
        Some(true) => {
            if has_toc_marker(markdown) {
                return markdown.to_string();
            }
            let mut lines: Vec<&str> = markdown.split('\n').collect();
            let first = lines.iter().position(|line| !line.trim().is_empty());
            let insert_at = match first {
                Some(index)
                    if lines[index].trim_start().starts_with("# ")
                        && !lines[index].trim_start().starts_with("##") =>
                {
                    let mut at = index + 1;
                    while at < lines.len() && lines[at].trim().is_empty() {
                        at += 1;
                    }
                    at
                }
                _ => 0,
            };
            lines.insert(insert_at, "<!-- [目录] -->");
            if insert_at == 0 {
                lines.insert(1, "");
            } else {
                lines.insert(insert_at + 1, "");
            }
            lines.join("\n")
        }
    }
}

/// 把序号表的编号写进交给 mdx 的源码。
///
/// 首列编号与分组行由 `parse::normalize_numbered_table` 按设置生成——公文导出、
/// 研究报告预览走的都是它。这里把它的结果原样写回 Markdown：编号写成文字，
/// 分组行写成 `| （一）标题 |||` 这样的整行合并，手写的 `^^` 纵向合并照旧保留。
/// mdx 按合并单元格排，只需认得标记行（分组行靠左），不必再懂编号规矩，
/// 纸面与预览因此出自同一份编号结果。标记行本身留着，mdx 读到后不落版面。
fn write_numbered_tables(markdown: &str, numbering: &NumberingConfig) -> String {
    let mut output = String::with_capacity(markdown.len());
    let mut copied = 0;
    // 认代码围栏：围栏里写的序号表示例是给人看的源码，不回写编号。
    for located in super::parse_markdown_located_report(markdown, numbering) {
        let MarkdownBlock::Table {
            rows,
            spans,
            header_rows,
            numbered: true,
            ..
        } = &located.block
        else {
            continue;
        };
        // 分隔行照抄源码：列对齐的冒号写在那里，紧跟在各条表头行之后。
        let Some(separator) = markdown[located.range.clone()].lines().nth(*header_rows) else {
            continue;
        };
        output.push_str(&markdown[copied..located.range.start]);
        output.push_str(&table_markdown(rows, spans, *header_rows, separator.trim()));
        copied = located.range.end;
    }
    output.push_str(&markdown[copied..]);
    output
}

/// 把网格与合并单元格写回 MultiMarkdown 表格：被横向合并的格子写成紧挨的
/// `|`，纵向合并的续行在锚点列写 `^^`。与 `parse::parse_table_cells` 互逆。
fn table_markdown(
    rows: &[Vec<String>],
    spans: &[TableSpan],
    header_rows: usize,
    separator: &str,
) -> String {
    let mut lines = Vec::with_capacity(rows.len() + 1);
    for (row_index, row) in rows.iter().enumerate() {
        let mut line = String::from("|");
        for (column, cell) in row.iter().enumerate() {
            match table_span_at(spans, row_index, column) {
                Some(span) if span.column != column => line.push('|'),
                Some(span) if span.row != row_index => line.push_str(" ^^ |"),
                _ => {
                    line.push(' ');
                    line.push_str(cell);
                    line.push_str(" |");
                }
            }
        }
        lines.push(line);
        if row_index + 1 == header_rows.max(1) {
            lines.push(separator.to_string());
        }
    }
    lines.join("\n")
}

/// 提取绑定在主标题上的副标题（保留花脸稿哨兵、剥行内强调），供公文格式预览直接取用。
pub(crate) fn official_subtitle(markdown: &str) -> Option<String> {
    let blocks = super::parse_markdown(markdown);
    super::main_subtitle_text(&blocks).map(super::table::plain_keep_marks)
}

/// 从正文中取出副标题文字与「留白后的正文」：把副标题块源码区间里的非换行字节
/// 换成空格，行数与行号完全不变，mdx 与正文 `normalize` 都看不到注释行和文字行，
/// 不会在正文里多印一行。仅公文格式模板调用。
/// 非公文格式研报模板里把副标题标记行替换成空白行（跳过代码围栏），副标题文字行保留为普通正文。
fn blank_subtitle_marker_lines(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    for piece in body.split_inclusive('\n') {
        if fence.feed(piece) {
            out.push_str(piece);
            continue;
        }
        let trimmed = piece.trim();
        if super::parse_subtitle_marker(trimmed) {
            for ch in piece.chars() {
                if ch == '\n' || ch == '\r' {
                    out.push(ch);
                } else {
                    out.push(' ');
                }
            }
        } else {
            out.push_str(piece);
        }
    }
    out
}

fn extract_official_subtitle(body: &str) -> (Option<String>, String) {
    let located = super::parse_markdown_located(body);
    let Some(item) = located
        .iter()
        .find(|item| matches!(item.block, super::MarkdownBlock::Subtitle(_)))
    else {
        return (None, body.to_string());
    };
    let super::MarkdownBlock::Subtitle(text) = &item.block else {
        return (None, body.to_string());
    };
    let mut masked = String::with_capacity(body.len());
    masked.push_str(&body[..item.range.start]);
    for ch in body[item.range.clone()].chars() {
        if ch == '\n' || ch == '\r' {
            masked.push(ch);
        } else {
            masked.push(' ');
        }
    }
    masked.push_str(&body[item.range.end..]);
    (Some(text.clone()), masked)
}

/// 封面实际印的题名：文档要素的「文件名称」优先，留空才取正文区段的 `#`，
/// 与 mdx 的 `cover.title.or(report_title)`、预览的封面同一口径。
pub(crate) fn cover_title(input: &DraftInput, markdown: &str) -> Option<String> {
    let hint = input.title_hint.trim();
    if !hint.is_empty() {
        return Some(one_line(hint));
    }
    super::research_report_titles(markdown)
        .first()
        .map(|line| super::crossref::split_label(line).0.trim().to_string())
        .filter(|title| !title.is_empty())
}

/// 生成研究报告的 Word：mdx research 转换器排封面、目录与正文，封面与 PDF
/// 模板同一张网格（见 `crate::research::cover`）。
pub(crate) fn write_docx(
    path: &Path,
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
) -> Result<()> {
    let source = ResearchSourceBundle::create(
        input,
        markdown,
        numbering,
        crate::mermaid::Format::Png,
        &crate::storage::config_dir()?,
    )?;
    // 普通段落与列表先过宿主解析器，与 PDF 同一套规则（段内列表、独立列表
    // 及其缩进子项、软换行），见 `typst::research_body::blocks`。
    source
        .with_mdx(|| {
            crate::mdx::convert_research_docx_with_blocks(&source.markdown, path, |body| {
                super::typst::research_body::blocks(body, numbering)
            })
        })
        .with_context(|| format!("研究报告 Word 转换失败：{}", path.display()))?;
    let cover_style = input.research.cover_style.resolve(input.research.template);
    let body_terminal = input.research.template == crate::models::ResearchTemplate::Terminal;
    let cover_terminal = cover_style == crate::models::ResearchCoverStyle::Terminal;
    let scope = match (body_terminal, cover_terminal) {
        (true, true) => Some(super::research_theme::StyleScope::Whole),
        (true, false) => Some(super::research_theme::StyleScope::BodyOnly),
        (false, true) => Some(super::research_theme::StyleScope::CoverOnly),
        (false, false) => None,
    };
    if let Some(scope) = scope {
        super::research_theme::style_docx(path, scope)?;
    }
    Ok(())
}

/// 研究报告的 Markdown 源码正文：正文前补上由文档要素生成的 frontmatter，
/// 有参考文献时指向包内的 `references.bib`。导出的这份可以直接交给 mdx 再转一次。
pub(crate) fn markdown_source(
    input: &DraftInput,
    markdown: &str,
    has_bibliography: bool,
    numbering: &NumberingConfig,
) -> String {
    markdown_with_frontmatter(
        input,
        markdown,
        has_bibliography.then_some("references.bib"),
        numbering,
    )
}

/// 一次同步转换的内存快照：虚拟路径只用于解析相对引用，从不创建目录。
pub(crate) struct ResearchSourceBundle {
    root: PathBuf,
    pub(crate) markdown: PathBuf,
    source: crate::memory_io::MemoryFiles,
    pub(crate) resources: HashMap<String, Arc<Vec<u8>>>,
}

impl ResearchSourceBundle {
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn with_mdx<T>(&self, convert: impl FnOnce() -> T) -> T {
        self.source.run(convert)
    }

    pub(crate) fn files(
        &self,
        mut generated: HashMap<String, Vec<u8>>,
    ) -> HashMap<String, Vec<u8>> {
        for (path, bytes) in &self.resources {
            generated
                .entry(path.clone())
                .or_insert_with(|| bytes.as_ref().clone());
        }
        generated
    }

    pub(crate) fn create(
        input: &DraftInput,
        markdown: &str,
        numbering: &NumberingConfig,
        format: crate::mermaid::Format,
        base_dir: &Path,
    ) -> Result<Self> {
        let root = PathBuf::from(format!("gongwen-memory-{}", uuid::Uuid::new_v4()));
        let (rendered, mut resources) =
            crate::mermaid::materialize_memory(markdown, crate::mermaid::Style::Research, format)?;
        let mut resource_bytes: usize = resources.values().map(Vec::len).sum();
        for reference in crate::images::image_refs(&rendered) {
            // PDF 页码片段不是文件名，交给 mdx 校验，资源按原始路径提供。
            let path = crate::images::normalize_ref(
                reference
                    .split_once("#page=")
                    .map_or(reference.as_str(), |(path, _)| path),
            );
            if resources.contains_key(&path)
                || path.starts_with("http://")
                || path.starts_with("https://")
            {
                continue;
            }
            // 插图可能已在稿件库的资源表里（逻辑引用 `images/<uuid>`），存在性与
            // 字节都走图片资源层；外部基准目录与旧文件回退磁盘。缺图跳过，
            // 读失败（解密失败、超过上限）中止。
            if !crate::images::exists_from_base(base_dir, &path) {
                continue;
            }
            let limit = crate::file_limits::MAX_IMAGE_BYTES
                .min((crate::file_limits::MAX_RESEARCH_RESOURCE_BYTES - resource_bytes) as u64);
            let bytes = crate::images::read_limited_from_base(base_dir, &path, limit)?;
            resource_bytes += bytes.len();
            resources.insert(path.to_string(), bytes);
        }
        let has_bibliography = !input.research.bibliography_content.trim().is_empty();
        if has_bibliography {
            resources.insert(
                "references.bib".into(),
                input.research.bibliography_content.as_bytes().to_vec(),
            );
        }
        let total: usize = resources.values().map(Vec::len).sum();
        anyhow::ensure!(
            total <= crate::file_limits::MAX_RESEARCH_RESOURCE_BYTES,
            "研究报告资源总量超过 512 MiB，请拆分报告或缩小插图"
        );
        let resources: HashMap<String, Arc<Vec<u8>>> = resources
            .into_iter()
            .map(|(path, bytes)| (path, Arc::new(bytes)))
            .collect();
        let document = markdown_with_frontmatter(
            input,
            &rendered,
            has_bibliography.then_some("references.bib"),
            numbering,
        );
        let path = root.join("research.md");
        let mut files: HashMap<PathBuf, Arc<Vec<u8>>> = resources
            .iter()
            .map(|(path, bytes)| (root.join(path), bytes.clone()))
            .collect();
        files.insert(path.clone(), Arc::new(document.into_bytes()));
        let source = crate::memory_io::MemoryFiles::new(files);
        Ok(Self {
            root,
            markdown: path,
            source,
            resources,
        })
    }
}

fn one_line(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TemplateKind;

    #[test]
    fn memory_source_contains_images_bibliography_and_diagrams_without_staging_files() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("inputs");
        fs::create_dir_all(base.join("images")).unwrap();
        image::RgbImage::new(24, 12)
            .save(base.join("images/figure.png"))
            .unwrap();
        let mut input = research_input();
        input.research.bibliography_content =
            "@article{example,title={标题},author={Author},year={2026}}".into();
        let markdown = "# 报告\n\n## 正文\n\n引用[@example]。\n\n![图片](.\\images\\figure.png)\n\n```mermaid\nflowchart TB\n A --> B\n```\n";
        let bundle = ResearchSourceBundle::create(
            &input,
            markdown,
            &NumberingConfig::default(),
            crate::mermaid::Format::Png,
            &base,
        )
        .unwrap();
        assert!(!bundle.root().exists());
        assert!(!bundle.markdown.exists());
        assert!(bundle.resources.contains_key("images/figure.png"));
        assert!(bundle.resources.contains_key("references.bib"));
        assert!(
            bundle
                .resources
                .keys()
                .any(|path| path.starts_with("mermaid-cache/"))
        );
        assert!(!base.join("mermaid-cache").exists());
        let data = bundle
            .with_mdx(|| crate::mdx::typst_research::build(&bundle.markdown))
            .unwrap();
        assert!(data.bibliography);
        let json = serde_json::to_string(&data).unwrap();
        assert!(json.contains("images/figure.png"));
        let output = dir.path().join("report.docx");
        bundle
            .with_mdx(|| {
                crate::mdx::convert_research_docx_with_blocks(&bundle.markdown, &output, |body| {
                    crate::export::typst::research_body::blocks(body, &Default::default())
                })
            })
            .unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
        assert!(
            zip.file_names()
                .filter_map(Result::ok)
                .any(|name| name.starts_with("word/media/") && !name.ends_with('/'))
        );
        assert!(zip.by_name("word/document.xml").is_ok());
        assert!(!bundle.root().exists());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 1);
    }

    #[test]
    fn memory_source_never_falls_back_to_disk_and_restores_scope_after_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.md");
        fs::write(&path, "# 磁盘报告\n\n正文。\n").unwrap();
        let memory = |title: &str| {
            crate::memory_io::MemoryFiles::new(HashMap::from([(
                path.clone(),
                Arc::new(format!("# {title}\n\n正文。\n").into_bytes()),
            )]))
        };
        let outer = memory("外层");
        let inner = memory("内层");
        outer.run(|| {
            let title = || {
                serde_json::to_string(&crate::mdx::typst_research::build(&path).unwrap()).unwrap()
            };
            assert!(title().contains("外层"));
            inner.run(|| assert!(title().contains("内层")));
            assert!(title().contains("外层"));
            let missing = dir.path().join("exists-on-disk.md");
            fs::write(&missing, "# 不可越界读取\n\n正文。\n").unwrap();
            assert!(crate::mdx::typst_research::build(&missing).is_err());
        });
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            outer.run(|| panic!("scope test"))
        }));
        let disk =
            serde_json::to_string(&crate::mdx::typst_research::build(&path).unwrap()).unwrap();
        assert!(disk.contains("磁盘报告"));
    }

    #[test]
    fn parallel_memory_conversions_do_not_share_sources() {
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let threads: Vec<_> = ["甲报告", "乙报告"]
            .into_iter()
            .map(|title| {
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let path = PathBuf::from("same-virtual-name/report.md");
                    let files = crate::memory_io::MemoryFiles::new(HashMap::from([(
                        path.clone(),
                        Arc::new(format!("# {title}\n\n正文。\n").into_bytes()),
                    )]));
                    files.run(|| {
                        barrier.wait();
                        let json = serde_json::to_string(
                            &crate::mdx::typst_research::build(&path).unwrap(),
                        )
                        .unwrap();
                        assert!(json.contains(title));
                    });
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn frontmatter_is_generated_from_locked_metadata() {
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        input.research.security = "秘密".into();
        input.research.security_years = "5年".into();
        let text = markdown_with_frontmatter(
            &input,
            "## 第一章\n\n正文",
            Some("references.bib"),
            &NumberingConfig::default(),
        );
        assert!(text.starts_with("---\n密级: 秘密\n保密年限: 5年\n"));
        assert!(text.contains("文件名称: 测试报告"));
        assert!(text.contains("bibliography: references.bib"));
        assert!(text.ends_with("## 第一章\n\n正文\n"));
    }

    /// 序号表交给 mdx 前把编号写进源码：首列编号、分组行写成整行合并，分组
    /// 编号跟设置走；标记行留给 mdx（它认得、不落版面），别的表格一字不动。
    #[test]
    fn numbered_tables_are_written_out_before_mdx() {
        let input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        let markdown = "\
表：任务分工
<!-- [序号表] -->
| 序号 | 事项 | 单位 |
| :---: | --- | --- |
| 重点工作 |  |  |
| 7 | 编制计划 | 办公室 |
|  | ^^ | 财务处 |

| A | B |
| --- | --- |
| 大标题 |  |";
        let numbering = NumberingConfig {
            table_group: crate::models::HeadingNumbering::Chinese,
            ..NumberingConfig::default()
        };
        let text = markdown_with_frontmatter(&input, markdown, None, &numbering);
        assert!(
            text.contains(
                "\
表：任务分工
<!-- [序号表] -->
| 序号 | 事项 | 单位 |
| :---: | --- | --- |
| 一、重点工作 |||
| 1 | 编制计划 | 办公室 |
| 2 | ^^ | 财务处 |

| A | B |
| --- | --- |
| 大标题 |  |"
            ),
            "{text}"
        );
    }

    /// 写回去的表格再交给 mdx 解析，网格与合并单元格要与公文助手的解析一致。
    #[test]
    fn written_numbered_table_parses_the_same_in_mdx() {
        let markdown = "\
<!-- [序号表] -->
| 序号 | 事项 | 单位 |
| --- | --- | --- |
| （一）重点工作 |||
| 1 | 编制计划 | 办公室 |
|  | ^^ | 财务处 |";
        let numbering = NumberingConfig::default();
        let written = write_numbered_tables(markdown, &numbering);
        let blocks = crate::export::parse_markdown_with_numbering(markdown, &numbering);
        let MarkdownBlock::Table { rows, spans, .. } = &blocks[1] else {
            panic!("应当解析为表格：{blocks:?}");
        };
        let lines = written.lines().skip(1).collect::<Vec<_>>();
        let source_rows = lines
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != 1)
            .map(|(_, line)| *line)
            .collect::<Vec<_>>();
        let parsed = crate::document::table::parse_cells(&source_rows, 1);
        assert_eq!(&parsed.rows, rows);
        let mdx_spans = parsed
            .spans
            .iter()
            .map(|span| (span.row, span.column, span.row_span, span.column_span))
            .collect::<Vec<_>>();
        let ours = spans
            .iter()
            .map(|span| (span.row, span.column, span.row_span, span.column_span))
            .collect::<Vec<_>>();
        assert_eq!(mdx_spans, ours);
    }

    #[test]
    fn frontmatter_carries_the_optional_cover_lines_only_when_filled() {
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        let text = markdown_with_frontmatter(&input, "正文", None, &NumberingConfig::default());
        for key in ["标识行", "署名", "外文原题"] {
            assert!(!text.contains(key), "留空不写 {key}：{text}");
        }
        input.research.ident = "课题编号：ZT-2026-07".into();
        input.research.byline = "政务智能化专题课题组".into();
        input.research.original_title = "AI RMF 1.0".into();
        let text = markdown_with_frontmatter(&input, "正文", None, &NumberingConfig::default());
        assert!(text.contains("标识行: 课题编号：ZT-2026-07"), "{text}");
        assert!(text.contains("署名: 政务智能化专题课题组"), "{text}");
        assert!(text.contains("外文原题: AI RMF 1.0"), "{text}");
        assert!(!text.contains("题名分行"), "一行放得下就不写分行：{text}");

        input.title_hint = "全市一体化政务数据共享平台（二期）建设项目".into();
        let text = markdown_with_frontmatter(&input, "正文", None, &NumberingConfig::default());
        let line = text
            .lines()
            .find(|line| line.starts_with("题名分行: "))
            .expect("长题名应写出分行");
        let parts: Vec<&str> = line["题名分行: ".len()..].split('｜').collect();
        assert_eq!(parts.len(), 2, "{line}");
        assert_eq!(parts.concat(), input.title_hint);
    }

    #[test]
    fn frontmatter_title_layout_follows_the_cover_style_box() {
        use crate::models::ResearchCoverStyle;
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "全市一体化政务数据共享平台建设项目".into(),
            ..Default::default()
        };
        input.research.cover_style = ResearchCoverStyle::GovRed;
        let md = markdown_with_frontmatter(&input, "正文", None, &NumberingConfig::default());
        let expected = crate::export::title::research_cover_title_layout(
            ResearchCoverStyle::GovRed,
            &input.title_hint,
        );
        let line = md
            .lines()
            .find(|line| line.starts_with("题名分行: "))
            .expect("政务款题名应按 158mm/30pt 框宽分行");
        assert_eq!(
            line["题名分行: ".len()..].split('｜').collect::<Vec<_>>(),
            expected.lines
        );
        assert!(!md.contains("题名压缩"), "分行时不写压缩比：{md}");

        input.research.cover_style = ResearchCoverStyle::Briefing;
        let md = markdown_with_frontmatter(&input, "正文", None, &NumberingConfig::default());
        let expected = crate::export::title::research_cover_title_layout(
            ResearchCoverStyle::Briefing,
            &input.title_hint,
        );
        assert!(expected.scale_percent < 100);
        assert!(
            md.contains(&format!("题名压缩: {}", expected.scale_percent)),
            "{md}"
        );
    }

    #[test]
    fn cover_style_frontmatter_roundtrip_and_omitted_when_auto() {
        use crate::models::ResearchCoverStyle;
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        let auto = markdown_with_frontmatter(&input, "正文", None, &NumberingConfig::default());
        assert!(!auto.contains("封面版式"), "{auto}");
        assert_eq!(
            crate::mdx::common::front_matter::parse(&auto).0.cover_style,
            None
        );
        for style in ResearchCoverStyle::ALL.iter().filter(|s| !s.is_default()) {
            input.research.cover_style = *style;
            let md = markdown_with_frontmatter(&input, "正文", None, &NumberingConfig::default());
            let expected = format!("封面版式: {}", style.as_key());
            assert!(md.contains(&expected), "{md}");
            assert_eq!(
                crate::mdx::common::front_matter::parse(&md)
                    .0
                    .cover_style
                    .as_deref(),
                Some(style.as_key())
            );
        }
    }

    #[test]
    fn new_cover_styles_export_word_with_cover_fields() {
        use crate::models::{ResearchCoverStyle, ResearchTemplate};
        use std::io::Read as _;
        let dir = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let markdown = concat!(
            "# 市域公共数据授权运营研究\n\n<!-- [正文] -->\n\n",
            "## 制度逻辑\n\n第一章正文。\n\n",
            "## 资源供给\n\n第二章正文。\n\n",
            "## 权责边界\n\n第三章正文。\n\n"
        );
        for style in [
            ResearchCoverStyle::GovRed,
            ResearchCoverStyle::GovBlack,
            ResearchCoverStyle::Whitepaper,
            ResearchCoverStyle::Briefing,
            ResearchCoverStyle::Archive,
            ResearchCoverStyle::Blueprint,
        ] {
            let mut input = DraftInput {
                kind: TemplateKind::ResearchReport,
                title_hint: "市域公共数据授权运营研究".into(),
                ..Default::default()
            };
            input.research.cover_style = style;
            input.research.file_type = "专题研究报告".into();
            input.research.ident = "课题编号：SZ2026-018".into();
            input.research.file_number = "SZ2026-018".into();
            input.research.version = "V2.0".into();
            input.research.byline = "数据要素课题组".into();
            input.research.institution = "市大数据发展研究中心".into();
            input.research.date = "2026-12".into();
            let path = dir.path().join(format!("{}.docx", style.as_key()));
            write_docx(&path, &input, markdown, &NumberingConfig::default())
                .unwrap_or_else(|e| panic!("{} Word 导出失败：{e:?}", style.as_key()));
            let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
            let mut xml = String::new();
            archive
                .by_name("word/document.xml")
                .unwrap()
                .read_to_string(&mut xml)
                .unwrap();
            for expected in ["市域公共数据", "市大数据发展研究中心", "二〇二六年十二月"]
            {
                assert!(
                    xml.contains(expected),
                    "{} 的 Word 封面缺少 {expected}",
                    style.as_key()
                );
            }
            assert!(
                xml.contains("<w:framePr"),
                "{} 应使用页面图文框",
                style.as_key()
            );
            if style == ResearchCoverStyle::Briefing || style == ResearchCoverStyle::Blueprint {
                assert!(xml.contains("制度逻辑"), "{} 应列出章名", style.as_key());
            }
        }

        // 终端正文配非终端封面：封面节保留小标宋，正文节换终端字体与外框。
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "市域公共数据授权运营研究".into(),
            ..Default::default()
        };
        input.research.template = ResearchTemplate::Terminal;
        input.research.cover_style = ResearchCoverStyle::GovRed;
        input.research.file_type = "专题研究报告".into();
        input.research.institution = "市大数据发展研究中心".into();
        let path = dir.path().join("terminal-body-gov-cover.docx");
        write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        let split = xml.find("</w:sectPr>").expect("封面独立成节");
        let (head, tail) = xml.split_at(split);
        assert!(head.contains("FZXiaoBiaoSong-B05"), "封面应保留小标宋");
        assert!(tail.contains("FZHei-B01"), "正文应换终端黑体");
        assert!(!head.contains("<w:pgBorders"), "封面不加终端外框");
        assert_eq!(tail.matches("<w:pgBorders").count(), 1, "正文保留终端外框");

        // 经典正文配终端封面：只给封面节套终端字体与外框，正文保持经典字体。
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "市域公共数据授权运营研究".into(),
            ..Default::default()
        };
        input.research.cover_style = crate::models::ResearchCoverStyle::Terminal;
        input.research.file_type = "专题研究报告".into();
        input.research.institution = "市大数据发展研究中心".into();
        let path = dir.path().join("classic-body-terminal-cover.docx");
        write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        let split = xml.find("</w:sectPr>").expect("封面独立成节");
        let (head, tail) = xml.split_at(split);
        assert!(head.contains("FZHei-B01"), "封面应换终端黑体：{head}");
        assert!(
            head.contains("JetBrains Mono"),
            "封面西文应换终端等宽：{head}"
        );
        assert_eq!(head.matches("<w:pgBorders").count(), 1, "封面保留终端外框");
        assert!(tail.contains("FZShuSong-Z01"), "正文应保留经典书宋");
        assert!(!tail.contains("JetBrains Mono"), "正文不应被终端样式串染");
        assert!(!tail.contains("<w:pgBorders"), "正文不加终端外框");
        crate::storage::set_test_config_dir(None);
    }

    /// 研究报告的 Word 由 mdx research 转换器生成，封面要素一个不少。
    /// 研究报告 Word 里的序号表：分组行整行合并（gridSpan）且靠左，`^^` 写成
    /// vMerge，编号写在首列，标记行不落到纸上。
    #[test]
    fn research_word_export_merges_numbered_table_cells() {
        use std::io::Read as _;
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("报告.docx");
        let input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "序号表测试".into(),
            ..Default::default()
        };
        write_docx(
            &path,
            &input,
            "<!-- [正文] -->\n\n## 任务分工\n\n<!-- [序号表] -->\n| 序号 | 事项 | 单位 |\n| --- | --- | --- |\n| 重点工作 |  |  |\n|  | 编制计划 | 办公室 |\n|  | ^^ | 财务处 |",
            &NumberingConfig::default(),
        )
        .expect("研究报告 Word 应转换成功");
        let file = fs::File::open(&path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(!xml.contains("[序号表]"), "标记行不许落到纸上");
        let group = xml.find("（一）重点工作").expect("分组行要带分组编号");
        let group_cell = &xml[xml[..group].rfind("<w:tc>").unwrap()..group];
        assert!(
            group_cell.contains(r#"<w:gridSpan w:val="3" />"#),
            "{group_cell}"
        );
        assert!(
            group_cell.contains(r#"<w:jc w:val="left" />"#),
            "{group_cell}"
        );
        // 分组行整格排楷体（Word 用方正楷体 FZKai-Z03，与预览、PDF 同一口径）。
        assert!(group_cell.contains("FZKai-Z03"), "{group_cell}");
        let data = xml.find("编制计划").expect("数据行");
        let data_cell = &xml[xml[..data].rfind("<w:tc>").unwrap()..data];
        assert!(
            !data_cell.contains("FZKai-Z03"),
            "数据行不该换楷体：{data_cell}"
        );
        assert!(xml.contains(r#"<w:vMerge w:val="restart" />"#), "{xml}");
        assert!(xml.contains(r#"<w:vMerge w:val="continue" />"#), "{xml}");
    }

    #[test]
    fn research_word_export_justifies_left_table_cells() {
        use std::io::Read as _;
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("表格对齐.docx");
        let input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "表格对齐测试".into(),
            ..Default::default()
        };
        write_docx(
            &path,
            &input,
            "<!-- [正文] -->\n\n## 表格对齐\n\n| 左对齐 | 居中 |\n| :--- | :---: |\n| 左侧长说明文字用于检查两端对齐 | 中间说明 |",
            &NumberingConfig::default(),
        )
        .expect("研究报告 Word 应转换成功");
        let file = fs::File::open(&path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        for (needle, alignment) in [
            ("左侧长说明文字用于检查两端对齐", "both"),
            ("中间说明", "center"),
        ] {
            let at = xml.find(needle).expect(needle);
            let paragraph = &xml[xml[..at].rfind("<w:p ").unwrap()..at];
            let expected = format!(r#"<w:jc w:val="{alignment}" />"#);
            assert!(paragraph.contains(&expected), "{needle}：{paragraph}");
        }
    }

    /// 研究报告 Word 里的居中 / 居右区：整行居中、右对齐，不带首行缩进。
    #[test]
    fn research_word_export_aligns_marked_lines() {
        use std::io::Read as _;
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("报告.docx");
        let input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "对齐测试".into(),
            ..Default::default()
        };
        write_docx(
            &path,
            &input,
            "<!-- [正文] -->\n\n## 结语\n\n<!-- [居中] -->\n居中一行\n<!-- [居右] -->\n居右一行\n\n正文恢复。",
            &NumberingConfig::default(),
        )
        .expect("研究报告 Word 应转换成功");
        let file = fs::File::open(&path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(!xml.contains("居中]"), "标记行不许落到纸上");
        let paragraph = |needle: &str| {
            let at = xml.find(needle).expect(needle);
            xml[xml[..at].rfind("<w:p ").unwrap()..at].to_string()
        };
        let center = paragraph("居中一行");
        assert!(center.contains(r#"<w:jc w:val="center" />"#), "{center}");
        assert!(!center.contains("w:firstLine"), "{center}");
        let right = paragraph("居右一行");
        assert!(right.contains(r#"<w:jc w:val="right" />"#), "{right}");
    }

    /// 研究报告 Word 的列表与 PDF 同一套规则：独立列表项下缩进写的子项并进
    /// 父项按段内列表编号，紧贴正文的列表并进上一段；编号用设置里的样式。
    #[test]
    fn research_word_export_lists_follow_the_preview_rule() {
        use std::io::Read as _;
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("报告.docx");
        let input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "列表测试".into(),
            ..Default::default()
        };
        write_docx(
            &path,
            &input,
            "<!-- [正文] -->\n\n## 方法\n\n要求：\n- 甲\n- 乙\n\n1. 主要任务：\n    1. 完善制度\n    1. 强化督查\n2. 保障措施",
            &NumberingConfig::default(),
        )
        .expect("研究报告 Word 应转换成功");
        let file = fs::File::open(&path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        // 按段落取出纯文字。
        let texts: Vec<String> = xml
            .split("</w:p>")
            .map(|paragraph| {
                paragraph
                    .split("<w:t")
                    .skip(1)
                    .filter_map(|run| run.split_once('>').map(|(_, rest)| rest))
                    .filter_map(|rest| rest.split_once("</w:t>").map(|(text, _)| text))
                    .collect::<String>()
            })
            .filter(|text| !text.is_empty())
            .collect();
        for expected in [
            "要求：①甲②乙",
            "1.主要任务：①完善制度②强化督查",
            "2.保障措施",
        ] {
            assert!(
                texts.iter().any(|text| text == expected),
                "{expected} 不在 {texts:?}"
            );
        }
        assert!(
            !xml.contains('\u{f0000}') && !xml.contains('\u{f0001}'),
            "编号标记不许落到纸上"
        );
    }

    #[test]
    fn research_word_export_prints_the_cover() {
        use std::io::Read as _;
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("报告.docx");
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "全市政务数据共享平台建设项目".into(),
            ..Default::default()
        };
        input.research.file_type = "建设实施方案".into();
        input.research.ident = "项目编号：XM-2026-014".into();
        input.research.institution = "市大数据管理局".into();
        input.research.date = "2026年9月".into();
        write_docx(
            &path,
            &input,
            "<!-- [正文] -->\n\n## 研究背景\n\n正文。",
            &NumberingConfig::default(),
        )
        .expect("研究报告 Word 应转换成功");
        let file = fs::File::open(&path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        for expected in [
            "建设实施方案",
            "项目编号：XM-2026-014",
            "全市政务数据共享平台建设项目",
            "建设实施",
            "市大数据管理局",
            "二〇二六年九月",
            "w:framePr",
        ] {
            assert!(xml.contains(expected), "Word 封面缺少 {expected}");
        }
    }

    /// 研究报告 PDF 的排版数据（mdx `typst_research` 整理、公式未排）。
    fn typst_data(input: &DraftInput, markdown: &str) -> serde_json::Value {
        typst_data_with_numbering(input, markdown, &NumberingConfig::default())
    }

    fn typst_data_with_numbering(
        input: &DraftInput,
        markdown: &str,
        numbering: &NumberingConfig,
    ) -> serde_json::Value {
        let dir = tempfile::tempdir().expect("临时目录");
        let source = ResearchSourceBundle::create(
            input,
            markdown,
            numbering,
            crate::mermaid::Format::Pdf,
            dir.path(),
        )
        .expect("源码目录");
        let doc = source
            .with_mdx(|| crate::mdx::typst_research::build(&source.markdown))
            .expect("研究报告应转换成功");
        serde_json::to_value(&doc).unwrap()
    }

    fn research_input() -> DraftInput {
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        input.research.institution = "测试单位".into();
        input
    }

    fn run_text(value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::Object(map) => match map.get("t").and_then(|t| t.as_str()) {
                Some("s") => map
                    .get("v")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                Some("i") | Some("b") => map
                    .get("c")
                    .and_then(|c| c.as_array())
                    .map(|items| items.iter().map(run_text).collect())
                    .unwrap_or_default(),
                _ => map.values().map(run_text).collect(),
            },
            serde_json::Value::Array(items) => items.iter().map(run_text).collect(),
            _ => String::new(),
        }
    }

    fn collect_italic_runs(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                if map.get("t").and_then(|t| t.as_str()) == Some("i") {
                    out.push(
                        map.get("c")
                            .and_then(|c| c.as_array())
                            .map(|items| items.iter().map(run_text).collect())
                            .unwrap_or_default(),
                    );
                }
                for child in map.values() {
                    collect_italic_runs(child, out);
                }
            }
            serde_json::Value::Array(items) => {
                for child in items {
                    collect_italic_runs(child, out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn research_emphasis_supports_star_and_underscore_in_pdf_data() {
        let input = research_input();
        let markdown = concat!(
            "<!-- [正文] -->\n\n",
            "## 强调测试\n\n",
            "正文*楷体强调*与_下划线强调_，***粗斜***，`*代码*` 与 file_name_here、2 * 3 * 4、\\*字面\\*。\n\n",
            "| 项 | 值 |\n| --- | --- |\n| 甲 | *表格强调* |\n\n",
            "> 引文普通底*引用强调*。\n",
        );
        let data = typst_data(&input, markdown);
        let mut italic = Vec::new();
        collect_italic_runs(&data, &mut italic);
        assert_eq!(
            italic,
            ["楷体强调", "下划线强调", "表格强调"],
            "正文与普通表格格里的强调仍排楷体（t=i），引文容器强调走 hk：{data}"
        );
        // 引文容器里的 *强调* 映射为黑体不加粗的 hk 片段，不再是楷体 i。
        let mut hk_texts = Vec::new();
        fn collect_hk(value: &serde_json::Value, out: &mut Vec<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    if map.get("t").and_then(|t| t.as_str()) == Some("hk") {
                        out.push(
                            map.get("c")
                                .and_then(|c| c.as_array())
                                .map(|items| items.iter().map(run_text).collect())
                                .unwrap_or_default(),
                        );
                    }
                    for child in map.values() {
                        collect_hk(child, out);
                    }
                }
                serde_json::Value::Array(items) => {
                    for child in items {
                        collect_hk(child, out);
                    }
                }
                _ => {}
            }
        }
        collect_hk(&data, &mut hk_texts);
        assert_eq!(
            hk_texts,
            ["引用强调"],
            "引文内强调映射为 hk 黑体片段：{data}"
        );
        // 三个星号按公文口径加粗优先，不再另排斜体；代码里的星号是字面。
        let json = data.to_string();
        assert!(!italic.iter().any(|text| text == "粗斜"), "{json}");
        assert!(!italic.iter().any(|text| text == "代码"), "{json}");
        assert!(!json.contains("楷体强调*"), "{json}");
    }

    #[test]
    fn research_word_emphasis_uses_kai_without_italic_marker() {
        use std::io::Read as _;
        let dir = tempfile::tempdir().expect("临时目录");
        let markdown = concat!(
            "<!-- [正文] -->\n\n",
            "## 强调测试\n\n",
            "正文*楷体强调*与_下划线强调_，***粗斜***，`*代码*` 与 file_name_here、2 * 3 * 4、\\*字面\\*。\n\n",
            "| 项 | 值 |\n| --- | --- |\n| 甲 | *表格强调* |\n\n",
            "> 引文普通底*引用强调*。\n",
        );
        for template in crate::models::ResearchTemplate::ALL {
            let mut input = research_input();
            input.research.template = template;
            let path = dir.path().join(format!("强调-{template:?}.docx"));
            write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
            let mut archive = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
            let mut xml = String::new();
            archive
                .by_name("word/document.xml")
                .unwrap()
                .read_to_string(&mut xml)
                .unwrap();
            for needle in [
                "楷体强调",
                "下划线强调",
                "表格强调",
                "引用强调",
                "引文普通底",
            ] {
                let at = xml
                    .find(needle)
                    .unwrap_or_else(|| panic!("{template:?} 缺少 {needle}：{xml}"));
                let run_start = xml[..at]
                    .rfind("<w:r>")
                    .or_else(|| xml[..at].rfind("<w:r "))
                    .unwrap();
                let end = xml[at..].find("</w:r>").unwrap() + at + "</w:r>".len();
                let run = &xml[run_start..end];
                let expected_font = match (template, needle) {
                    // 楷体容器（引文）里的纯强调改排黑体不加粗；Terminal 保持主题映射后的黑体。
                    (_, "引用强调") => match template {
                        crate::models::ResearchTemplate::Official => "黑体",
                        _ => "FZHei-B01",
                    },
                    // 研究终端主题按终端风格统一换黑体等宽，不写斜体属性。
                    (crate::models::ResearchTemplate::Terminal, _) => "FZHei-B01",
                    (crate::models::ResearchTemplate::Official, _) => "楷体_GB2312",
                    (crate::models::ResearchTemplate::Classic, _) => "FZKai-Z03",
                };
                assert!(
                    run.contains(expected_font),
                    "{template:?} 的 {needle} 应排 {expected_font}：{run}"
                );
                if needle == "引用强调" {
                    assert!(!run.contains("<w:b"), "容器内强调不加粗：{run}");
                    assert!(!run.contains("<w:i"), "容器内强调不斜体：{run}");
                    if template != crate::models::ResearchTemplate::Terminal {
                        assert!(!run.contains("楷体") && !run.contains("FZKai"), "{run}");
                    }
                }
            }
            assert!(
                !xml.contains("<w:i ") && !xml.contains("<w:i/>") && !xml.contains("<w:i>"),
                "{template:?} 不应产生 Word 斜体属性：{xml}"
            );
            assert!(!xml.contains("*楷体强调*"), "{template:?} 残留标记：{xml}");
            assert!(
                !xml.contains("_下划线强调_"),
                "{template:?} 残留标记：{xml}"
            );
        }
    }

    /// 预览把 `{#id}`、`{@id}`、`[@key]` 和表题换成纸面编号，靠的是"排版数据认这
    /// 几种写法"这个前提（见 `preview::research`）。哪天写法变了，预览会一声不响
    /// 地照旧换、PDF 却把源码符号原样印出来——所以这里真跑一遍转换核对。
    #[test]
    fn typst_data_turns_the_marks_the_preview_resolves_into_label_ref_cite_and_caption() {
        let mut input = research_input();
        input.research.bibliography_content = "@article{wang2020,title={甲},author={王}}\n".into();
        let data = typst_data(
            &input,
            concat!(
                "<!-- [正文] -->\n\n",
                "## 研究背景 {#chap:bg}\n\n",
                "见第{@chap:bg}章、表{@tbl:t}与图{@fig:a}[@wang2020]。\n\n",
                "表：样本分布 {#tbl:t}\n\n",
                "| 项 | 数 |\n| --- | --- |\n| 甲 | 1 |\n\n",
                "![总体架构](images/a.png){#fig:a}\n",
            ),
        );
        let json = data.to_string();
        for expected in [
            // 锚点：章、表两种挂载点都得认。
            r#""label":"chap:bg""#,
            r#""label":"tbl:t""#,
            // 交叉引用与文献引用。
            r#""t":"ref","id":"chap:bg""#,
            r#""t":"cite","keys":["wang2020"]"#,
            // 表题进表格。
            r#""caption":[{"t":"s","v":"样本分布"}]"#,
        ] {
            assert!(json.contains(expected), "排版数据应有 {expected}：{json}");
        }
        // 源码符号一个都不该漏进排版数据——漏了就会原样印进 PDF。
        for raw in ["{#", "{@", "[@", "表：样本分布"] {
            assert!(!json.contains(raw), "源码符号“{raw}”不应残留：{json}");
        }
    }

    /// 目录只在写了 `<!-- [目录] -->` 时排，排在标记处。
    #[test]
    fn typst_data_places_the_toc_only_where_the_marker_is() {
        let kinds = |data: &serde_json::Value| {
            data["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| b["k"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let input = research_input();
        let without = typst_data(
            &input,
            "<!-- [摘要] -->\n\n摘要。\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文。\n",
        );
        assert!(!kinds(&without).contains(&"toc".to_string()));

        let with = typst_data(
            &input,
            "<!-- [目录] -->\n\n<!-- [摘要] -->\n\n摘要。\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文。\n",
        );
        let kinds = kinds(&with);
        assert_eq!(kinds.iter().filter(|k| *k == "toc").count(), 1, "{kinds:?}");
        let toc = kinds.iter().position(|k| k == "toc").unwrap();
        let abstract_at = kinds.iter().position(|k| k == "abstract").unwrap();
        assert!(toc < abstract_at, "目录应排在标记处，即摘要之前：{kinds:?}");
    }

    /// 正文区段的 `#` 是报告题名：不排进正文版面，也不占章号——随后的 `##`
    /// 仍是第一章。预览与导航都按这个口径排。
    #[test]
    fn typst_data_keeps_a_body_h1_off_the_page_and_out_of_the_chapter_count() {
        let data = typst_data(
            &research_input(),
            "<!-- [正文] -->\n\n# 某某问题研究报告\n\n## 研究背景\n\n正文。\n",
        );
        let blocks = data["blocks"].to_string();
        assert!(
            !blocks.contains("某某问题研究报告"),
            "报告题名不应排进正文版面：{blocks}"
        );
        assert!(
            data["cover"].to_string().contains("测试报告"),
            "封面题名应取文件名称"
        );
        let chapters: Vec<_> = data["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["k"] == "chapter")
            .collect();
        assert_eq!(chapters.len(), 1, "{blocks}");
        assert_eq!(chapters[0]["prefix"], "第1章");
        assert!(chapters[0]["text"].to_string().contains("研究背景"));
    }

    /// 文档要素的「文件名称」留空时，封面题名回退到正文区的 `#`——与预览的
    /// `preview::research::report_title` 同一口径。
    #[test]
    fn typst_data_falls_back_to_the_body_h1_for_the_cover_title() {
        let mut input = research_input();
        input.title_hint.clear();
        let data = typst_data(
            &input,
            "<!-- [正文] -->\n\n# 某某问题研究报告\n\n## 研究背景\n\n正文。\n",
        );
        assert!(
            data["cover"]["title"]
                .to_string()
                .contains("某某问题研究报告"),
            "封面题名应回退到正文 `#`：{}",
            data["cover"]
        );
    }

    /// 反斜杠转义要与预览一致：`\$`、`\*` 印成字面符号，不能漏出反斜杠。
    /// anydoc 导入的 Word 正文就会带这些转义。
    #[test]
    fn typst_data_honours_backslash_escapes_like_the_preview() {
        let data = typst_data(
            &research_input(),
            concat!(
                "<!-- [正文] -->\n\n",
                "## 研究背景\n\n",
                "单价 \\$20 与 \\$价格$ 不是公式，a \\*b 2 \\* 3。\n\n",
                "公式 $x^{2}$ 照常。\n",
            ),
        );
        let json = data["blocks"].to_string();
        assert!(
            json.contains("单价 $20 与 $价格$ 不是公式，a *b 2 * 3。"),
            "{json}"
        );
        assert!(json.contains(r#""t":"math","v":"x^{2}""#), "{json}");
    }

    #[test]
    fn official_template_and_toc_switch_shape_the_export_source() {
        let mut input = research_input();
        input.research.template = crate::models::ResearchTemplate::Official;
        let with_marker = "# 报告题名\n\n<!-- [目录] -->\n\n<!-- [摘要] -->\n\n摘要。\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文。\n";
        let text =
            markdown_with_frontmatter(&input, with_marker, None, &NumberingConfig::default());
        assert!(text.contains("研究模板: official"), "{text}");
        assert!(
            text.contains("标题编号: chinese,chinese_paren,decimal_dot,half_digit_paren"),
            "{text}"
        );
        assert_eq!(text.matches("<!-- [目录] -->").count(), 1, "{text}");

        input.research.toc = Some(false);
        let text =
            markdown_with_frontmatter(&input, with_marker, None, &NumberingConfig::default());
        assert!(
            !text.contains("<!-- [目录] -->"),
            "关闭目录后标记应被去掉：{text}"
        );

        let without =
            "# 报告题名\n\n<!-- [摘要] -->\n\n摘要。\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文。\n";
        input.research.toc = Some(true);
        let text = markdown_with_frontmatter(&input, without, None, &NumberingConfig::default());
        assert_eq!(text.matches("<!-- [目录] -->").count(), 1, "{text}");
        let title = text.find("# 报告题名").unwrap();
        let toc = text.find("<!-- [目录] -->").unwrap();
        let abstract_at = text.find("<!-- [摘要] -->").unwrap();
        assert!(
            title < toc && toc < abstract_at,
            "自动目录应在题名之后、摘要之前：{text}"
        );

        input.research.toc = None;
        let text = markdown_with_frontmatter(&input, without, None, &NumberingConfig::default());
        assert!(
            !text.contains("<!-- [目录] -->"),
            "旧稿件未设开关时仍按标记决定：{text}"
        );
    }

    #[test]
    fn typst_data_uses_plain_document_numbering_in_official_format() {
        let mut input = research_input();
        input.research.template = crate::models::ResearchTemplate::Official;
        let data = typst_data(
            &input,
            "# 报告题名\n\n<!-- [正文] -->\n\n## 研究背景\n\n### 政策脉络\n\n#### 小节\n\n##### 四级\n\n正文。\n",
        );
        assert_eq!(data["official"], true);
        let blocks = data["blocks"].as_array().unwrap();
        let chapter = blocks.iter().find(|b| b["k"] == "chapter").unwrap();
        assert_eq!(chapter["prefix"], "一、", "{chapter}");
        let sections: Vec<_> = blocks
            .iter()
            .filter(|b| b["k"] == "section")
            .map(|b| b["number"].clone())
            .collect();
        assert_eq!(
            sections,
            vec![
                serde_json::Value::String("（一）".into()),
                serde_json::Value::String("1.".into()),
                serde_json::Value::String("(1)".into()),
            ]
        );
    }

    #[test]
    fn official_heading_numbering_follows_the_user_settings_in_pdf_and_word() {
        use crate::models::HeadingNumbering;
        use std::io::Read as _;

        let mut input = research_input();
        input.research.template = crate::models::ResearchTemplate::Official;
        let numbering = NumberingConfig {
            heading1: HeadingNumbering::ChapterDigit,
            heading2: HeadingNumbering::FullDigitParen,
            heading3: HeadingNumbering::ChineseParen,
            heading4: HeadingNumbering::SectionDigit,
            ..NumberingConfig::default()
        };
        let markdown = "# 报告题名\n\n<!-- [正文] -->\n\n## 研究背景\n\n### 政策脉络\n\n#### 小节\n\n##### 四级\n\n正文。\n";
        let data = typst_data_with_numbering(&input, markdown, &numbering);
        let blocks = data["blocks"].as_array().unwrap();
        let chapter = blocks.iter().find(|b| b["k"] == "chapter").unwrap();
        assert_eq!(chapter["prefix"], "第1章　", "{chapter}");
        assert_eq!(chapter["number"], "第1章", "{chapter}");
        let sections: Vec<_> = blocks
            .iter()
            .filter(|b| b["k"] == "section")
            .map(|b| b["number"].clone())
            .collect();
        assert_eq!(
            sections,
            vec![
                serde_json::Value::String("（1）".into()),
                serde_json::Value::String("（一）".into()),
                serde_json::Value::String("第1节　".into()),
            ]
        );

        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("自定义标题编号.docx");
        write_docx(&path, &input, markdown, &numbering).expect("应转换成功");
        let file = fs::File::open(&path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        for expected in [
            "第1章　研究背景",
            "（1）政策脉络",
            "（一）小节",
            "第1节　四级",
        ] {
            assert!(
                xml.contains(expected),
                "Word 未采用用户编号 {expected}：{xml}"
            );
        }
    }

    #[test]
    fn research_word_export_in_official_format_uses_plain_document_headings() {
        use std::io::Read as _;
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("公文格式报告.docx");
        let mut input = research_input();
        input.research.template = crate::models::ResearchTemplate::Official;
        let markdown = "# 报告题名\n\n<!-- [目录] -->\n\n<!-- [摘要] -->\n\n摘要正文。\n\n<!-- [部分] -->\n\n# 研究部分\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文带公式 $x^2$。\n\n### 政策脉络\n\n正文。\n\n#### 小节\n\n正文。\n\n##### 四级\n\n正文。\n";
        write_docx(&path, &input, markdown, &NumberingConfig::default()).expect("应转换成功");
        let file = fs::File::open(&path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        for expected in [
            "一、研究背景",
            "（一）政策脉络",
            "1.小节",
            "(1)四级",
            "目  录",
            "仿宋_GB2312",
            "黑体",
            "楷体_GB2312",
            "$x^2$",
        ] {
            assert!(xml.contains(expected), "Word 正文缺少 {expected}：{xml}");
        }
        assert!(!xml.contains("第1章"), "公文格式不应出现“第1章”：{xml}");
        assert!(!xml.contains("第一章"), "公文格式不应出现“第一章”：{xml}");
        let paragraph = |text: &str| {
            xml.split("<w:p ")
                .skip(1)
                .find(|paragraph| paragraph.contains(text))
                .unwrap_or_else(|| panic!("Word 缺少段落 {text}：{xml}"))
        };
        for toc_entry in ["摘要", "研究部分"] {
            assert!(
                paragraph(toc_entry).contains("<w:outlineLvl w:val=\"0\""),
                "应由 Word 目录收录的段落缺 outline level：{}",
                paragraph(toc_entry)
            );
        }
        assert!(
            !paragraph("目  录").contains("<w:outlineLvl"),
            "目录标题自身不应再被收进目录：{}",
            paragraph("目  录")
        );
    }
}

#[cfg(test)]
mod export_consistency_tests {
    use super::*;
    use crate::models::{ResearchTemplate, TemplateKind};
    use std::io::Read as _;

    fn base_input(template: ResearchTemplate) -> DraftInput {
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        input.research.institution = "测试单位".into();
        input.research.template = template;
        input
    }

    fn docx_xml(path: &Path) -> String {
        let mut archive = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        xml
    }

    fn pdf_json(input: &DraftInput, markdown: &str) -> serde_json::Value {
        let dir = tempfile::tempdir().expect("临时目录");
        let source = ResearchSourceBundle::create(
            input,
            markdown,
            &NumberingConfig::default(),
            crate::mermaid::Format::Pdf,
            dir.path(),
        )
        .expect("源码目录");
        let doc = source
            .with_mdx(|| crate::mdx::typst_research::build(&source.markdown))
            .expect("研究报告应转换成功");
        serde_json::to_value(&doc).unwrap()
    }

    fn run_xml<'a>(xml: &'a str, needle: &str) -> &'a str {
        let re = regex::RegexBuilder::new(r#"<w:r(?:\s[^>]*)?>.*?</w:r>"#)
            .dot_matches_new_line(true)
            .build()
            .unwrap();
        re.find_iter(xml)
            .map(|m| m.as_str())
            .find(|r| tag_texts(r).concat().contains(needle))
            .unwrap_or_else(|| panic!("XML 找不到含 {needle} 的 run"))
    }

    fn para_xml<'a>(xml: &'a str, needle: &str) -> &'a str {
        let at = xml
            .find(needle)
            .unwrap_or_else(|| panic!("XML 找不到段落 {needle}"));
        let start = xml[..at]
            .rfind("<w:p>")
            .into_iter()
            .chain(xml[..at].rfind("<w:p "))
            .max()
            .unwrap();
        let end = xml[at..].find("</w:p>").unwrap() + at + "</w:p>".len();
        &xml[start..end]
    }

    fn tag_texts(xml: &str) -> Vec<String> {
        let re = regex::Regex::new(r#"<w:t[^>]*>([^<]*)</w:t>"#).unwrap();
        re.captures_iter(xml).map(|c| c[1].to_string()).collect()
    }

    fn para_texts(xml: &str) -> Vec<String> {
        let re = regex::Regex::new(r#"<w:p(?:\s[^>]*)?>.*?</w:p>"#).unwrap();
        re.find_iter(xml)
            .map(|m| tag_texts(m.as_str()).concat())
            .collect()
    }

    fn rfonts_of(run_xml: &str) -> &str {
        let start = run_xml.find("<w:rFonts").expect("run 有 rFonts");
        let end = run_xml[start..].find("/>").expect("rFonts 闭合") + start + 2;
        &run_xml[start..end]
    }

    #[test]
    fn research_header_emphasis_uses_plain_header_font_across_ends() {
        let markdown = concat!(
            "<!-- [正文] -->\n\n## 表头测试\n\n表：指标表\n\n",
            "| _表头要点_ | *表头重乙* |\n| --- | --- |\n| 甲 | 乙 |\n"
        );
        for template in ResearchTemplate::ALL {
            let input = base_input(template);
            let data = pdf_json(&input, markdown);
            let table = data["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["k"] == "table")
                .expect("有表格");
            let cells = table["rows"][0].as_array().unwrap();
            for (col, expected) in [(0usize, "表头要点"), (1usize, "表头重乙")] {
                let runs = cells[col]["c"].as_array().unwrap();
                assert!(
                    runs.iter().all(|r| r["t"] == "s"),
                    "表头 runs 只有普通 s 片段：{runs:?}"
                );
                let text: String = runs.iter().filter_map(|r| r["v"].as_str()).collect();
                assert_eq!(text, expected);
            }

            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("header.docx");
            write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
            let xml = docx_xml(&path);
            let expected_east_asia = match template {
                ResearchTemplate::Official => "黑体",
                _ => "FZHei-B01",
            };
            for needle in ["表头要点", "表头重乙"] {
                let run = run_xml(&xml, needle);
                assert!(
                    run.contains(&format!("w:eastAsia=\"{expected_east_asia}\"")),
                    "{template:?} 表头 run 应用表头字体 {expected_east_asia}：{run}"
                );
                assert!(
                    !run.contains("楷") && !run.contains("FZKai"),
                    "表头不排楷体：{run}"
                );
                assert!(!run.contains("<w:i"), "表头不排斜体：{run}");
            }
        }
    }

    #[test]
    fn research_headings_and_cover_drop_emphasis_and_keep_math_and_title_font() {
        let markdown = concat!(
            "<!-- [正文] -->\n\n",
            "## 基本*概念*与趋势\n\n",
            "### 标题*强调* $x$\n"
        );
        // mdx 公开入口直接验证标题 runs（含公式标题）无 i、公式仍为 math。
        let direct = crate::mdx::typst_research::source_heading_runs("## 标题*强调* $x$").unwrap();
        let direct_json = serde_json::to_value(&direct).unwrap();
        assert!(
            !direct_json.to_string().contains(r#""t":"i""#),
            "{direct_json}"
        );
        assert!(
            direct_json.to_string().contains(r#""t":"math""#),
            "{direct_json}"
        );

        for template in ResearchTemplate::ALL {
            let mut input = base_input(template);
            input.title_hint = "封面*题名*报告".into();
            let data = pdf_json(&input, markdown);
            let cover_text: String = data["cover"]["title"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|line| line.as_array().unwrap().iter())
                .filter_map(|r| r["v"].as_str())
                .collect();
            assert_eq!(cover_text, "封面题名报告", "{template:?} 封面题名干净");
            for line in data["cover"]["title"].as_array().unwrap() {
                for run in line.as_array().unwrap() {
                    assert_eq!(run["t"], "s");
                }
            }

            let chapter = data["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["k"] == "chapter" && b["text"].to_string().contains("基本"))
                .expect("找到章标题");
            let ch_runs = chapter["text"].as_array().unwrap();
            assert!(
                ch_runs.iter().all(|r| r["t"] == "s"),
                "章标题 runs 全为普通 s：{ch_runs:?}"
            );
            assert_eq!(
                ch_runs
                    .iter()
                    .filter_map(|r| r["v"].as_str())
                    .collect::<String>(),
                "基本概念与趋势"
            );

            let section = data["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["k"] == "section" && b["text"].to_string().contains("标题"))
                .expect("找到节标题");
            let sec_runs = section["text"].as_array().unwrap();
            assert!(
                sec_runs.iter().all(|r| r["t"] != "i" && r["t"] != "b"),
                "{sec_runs:?}"
            );
            assert!(
                sec_runs.iter().any(|r| r["t"] == "math" && r["v"] == "x"),
                "公式保留为 math run"
            );
            let sec_plain: String = sec_runs
                .iter()
                .filter(|r| r["t"] == "s")
                .filter_map(|r| r["v"].as_str())
                .collect();
            assert_eq!(sec_plain, "标题强调 ");

            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("heading.docx");
            write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
            let xml = docx_xml(&path);
            let ch_p = para_xml(&xml, "基本概念与趋势");
            assert!(
                !tag_texts(ch_p).concat().contains('*'),
                "Word 章标题不留星号：{ch_p}"
            );
            let sec_p = para_xml(&xml, "标题强调");
            assert!(
                !tag_texts(sec_p).concat().contains('*'),
                "Word 节标题文字不留星号：{sec_p}"
            );
            let rfonts_plain = rfonts_of(run_xml(sec_p, "标题"));
            let rfonts_em = rfonts_of(run_xml(sec_p, "强调"));
            assert_eq!(
                rfonts_em, rfonts_plain,
                "{template:?} 节标题强调与普通字同一标题字体"
            );
            assert!(!run_xml(sec_p, "强调").contains("<w:i"));
            assert_eq!(
                rfonts_of(run_xml(ch_p, "概念")),
                rfonts_of(run_xml(ch_p, "与趋势")),
                "{template:?} 章标题强调与普通字同一标题字体"
            );
        }
    }

    #[test]
    fn research_word_nested_emphasis_keeps_inner_bold() {
        let markdown = concat!(
            "<!-- [正文] -->\n\n## 嵌套测试\n\n",
            "*斜单甲 **粗内乙** 斜尾丙*\n\n",
            "**加粗甲 *强调乙* 结束丙**\n\n",
            "> 引文*引单甲 **引粗乙** 引尾丙*。\n"
        );
        for (template, kai, hei) in [
            (ResearchTemplate::Classic, "FZKai-Z03", "FZHei-B01"),
            (ResearchTemplate::Official, "楷体_GB2312", "黑体"),
        ] {
            let input = base_input(template);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("nested.docx");
            write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
            let xml = docx_xml(&path);

            let r_dan = run_xml(&xml, "斜单甲");
            assert!(
                r_dan.contains(kai) && !r_dan.contains("<w:b"),
                "外层斜体不加粗：{r_dan}"
            );
            let r_cu = run_xml(&xml, "粗内乙");
            assert!(
                r_cu.contains("<w:b") && !r_cu.contains(kai),
                "内层加粗不能丢：{r_cu}"
            );
            let r_wei = run_xml(&xml, "斜尾丙");
            assert!(r_wei.contains(kai) && !r_wei.contains("<w:b"), "{r_wei}");

            for needle in ["加粗甲", "强调乙", "结束丙"] {
                let r = run_xml(&xml, needle);
                assert!(r.contains("<w:b"), "外层加粗内的片段都加粗 {needle}：{r}");
            }

            let q_dan = run_xml(&xml, "引单甲");
            assert!(
                q_dan.contains(hei) && !q_dan.contains("<w:b") && !q_dan.contains("<w:i"),
                "引文容器强调排黑体：{q_dan}"
            );
            let q_cu = run_xml(&xml, "引粗乙");
            assert!(
                q_cu.contains("<w:b") && !q_cu.contains(hei),
                "引文内嵌加粗保留且不换黑体强调：{q_cu}"
            );
        }
    }

    #[test]
    fn research_reference_list_marker_renders_brackets_in_word_and_pdf() {
        let markdown = concat!(
            "<!-- [正文] -->\n\n",
            "## 手动文献列表\n\n",
            "<!-- [文献列表] -->\n\n",
            "3. 张某某. 公共数据治理研究[M]. 北京: 某某出版社, 2025.\n",
            "1. 李某某. 数据授权运营机制[J]. 某某学报, 2024.\n\n",
            "## 自动文献表\n\n",
            "正文引用已有文献[@demo]。\n\n",
            "## 普通列表\n\n",
            "1. 普通列表项甲\n",
            "2. 普通列表项乙\n\n",
            "<!-- [参考文献] -->\n\n",
            "## 参考文献\n"
        );
        for template in [ResearchTemplate::Classic, ResearchTemplate::Official] {
            let mut input = base_input(template);
            input.research.bibliography_content =
                "@article{demo, author={王某}, title={示范文献}, journal={测试学报}, year={2025}}"
                    .into();
            let data = pdf_json(&input, markdown);
            let json = serde_json::to_string(&data).unwrap();
            assert!(
                json.contains("\"[1] \""),
                "{template:?} PDF 数据缺手写文献 [1]：{json}"
            );
            assert!(
                json.contains("\"[2] \""),
                "{template:?} PDF 数据缺手写文献 [2]：{json}"
            );
            assert!(json.contains("张某某"), "{template:?}");
            assert!(
                json.contains("\"k\":\"bib\"") || json.contains("\"k\": \"bib\""),
                "{template:?} PDF 数据应保留自动 BibTeX 文献表：{json}"
            );

            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("reference-list.docx");
            write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
            let texts = para_texts(&docx_xml(&path));
            let joined = texts.join("\n");
            assert!(
                texts.iter().any(|text| text.starts_with("[1] 张某某")),
                "{template:?} Word 缺手写文献 [1]：{texts:?}"
            );
            assert!(
                texts.iter().any(|text| text.starts_with("[2] 李某某")),
                "{template:?} Word 缺手写文献 [2]：{texts:?}"
            );
            assert!(
                texts
                    .iter()
                    .any(|text| text.contains("普通列表项甲") && !text.contains("[1] 普通")),
                "{template:?} 标记后第二组列表不应变成文献编号：{texts:?}"
            );
            assert!(
                joined.contains("正文引用已有文献"),
                "{template:?} 正文段落保留：{texts:?}"
            );
        }
    }

    #[test]
    fn research_word_section_markers_suppress_only_matching_duplicate_heading() {
        for template in [ResearchTemplate::Classic, ResearchTemplate::Official] {
            for hashes in ["#", "##"] {
                for (marker, title) in [
                    ("<!-- [参考文献] -->", "参考文献"),
                    ("<!-- [摘要] -->", "摘要"),
                ] {
                    let input = base_input(template);
                    let markdown = format!(
                        "{marker}\n\n{hashes} {title}\n\n正文内容一段。\n\n## 正文正常标题\n\n正文。\n"
                    );
                    let dir = tempfile::tempdir().unwrap();
                    let path = dir.path().join("section.docx");
                    write_docx(&path, &input, &markdown, &NumberingConfig::default()).unwrap();
                    let xml = docx_xml(&path);
                    let texts = para_texts(&xml);
                    assert_eq!(
                        texts.iter().filter(|t| t.as_str() == title).count(),
                        1,
                        "{template:?} {marker} + {hashes} 只出一个标题：{texts:?}"
                    );
                    assert!(
                        texts.iter().any(|t| t.ends_with("正文正常标题")),
                        "正常标题不被误吞"
                    );
                    if template == ResearchTemplate::Classic {
                        let toc_style_paras = para_containing_all(&xml)
                            .into_iter()
                            .filter(|p| tag_texts(p).concat() == title && p.contains("Heading1"))
                            .count();
                        assert_eq!(toc_style_paras, 1, "Heading1/目录条目也只占一个：{title}");
                    }
                }
            }

            // 带强调标记的手写重复标题也去标记比对。
            let input = base_input(template);
            let markdown = "<!-- [参考文献] -->\n\n## *参考文献*\n\n正文。\n";
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("em-section.docx");
            write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
            let texts = para_texts(&docx_xml(&path));
            assert_eq!(texts.iter().filter(|t| t.as_str() == "参考文献").count(), 1);
        }
    }

    fn para_containing_all(xml: &str) -> Vec<&str> {
        let re = regex::Regex::new(r#"<w:p(?:\s[^>]*)?>.*?</w:p>"#).unwrap();
        re.find_iter(xml).map(|m| m.as_str()).collect()
    }

    #[test]
    fn consecutive_appendix_markers_match_pdf_letters_and_running_tables() {
        for template in [ResearchTemplate::Classic, ResearchTemplate::Official] {
            let input = base_input(template);
            let markdown = concat!(
                "<!-- [正文] -->\n\n## 正文章\n\n表：正表\n\n| a |\n| --- |\n| 0 |\n\n",
                "<!-- [附录] -->\n\n# 附一标题\n\n表：附表一\n\n| a |\n| --- |\n| 1 |\n\n",
                "<!-- [附录] -->\n\n# 附二标题\n\n表：附表二\n\n| a |\n| --- |\n| 2 |\n"
            );
            let pdf = pdf_json(&input, markdown);
            let blocks = pdf["blocks"].as_array().unwrap();
            let pdf_appendix: Vec<String> = blocks
                .iter()
                .filter(|b| {
                    b["k"] == "chapter" && b["prefix"].as_str().unwrap_or("").starts_with("附录")
                })
                .map(|b| b["prefix"].as_str().unwrap().to_string())
                .collect();
            let pdf_tables: Vec<String> = blocks
                .iter()
                .filter(|b| b["k"] == "table")
                .filter_map(|b| b["number"].as_str().map(str::to_string))
                .collect();
            assert_eq!(
                pdf_appendix,
                ["附录A", "附录B"],
                "PDF 附录字母 A、B：{pdf_appendix:?}"
            );
            assert_eq!(
                pdf_tables,
                ["1", "2", "3"],
                "PDF 表号全篇连续：{pdf_tables:?}"
            );

            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("appendix.docx");
            write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
            let texts = para_texts(&docx_xml(&path));
            if template == ResearchTemplate::Classic {
                assert!(texts.iter().any(|t| t == "附录 A 附一标题"), "{texts:?}");
                assert!(
                    texts.iter().any(|t| t == "附录 B 附二标题"),
                    "第二份附录是 B 不是 A：{texts:?}"
                );
            } else {
                assert!(texts.iter().any(|t| t == "附录A 附一标题"), "{texts:?}");
                assert!(
                    texts.iter().any(|t| t == "附录B 附二标题"),
                    "公文附录第二份是 B：{texts:?}"
                );
            }
            assert_eq!(
                texts
                    .iter()
                    .filter(|t| t.starts_with("附录 A ") || t.starts_with("附录A "))
                    .count(),
                1
            );
            for expected in ["表 1 正表", "表 2 附表一", "表 3 附表二"] {
                assert!(
                    texts.iter().any(|t| t == expected),
                    "缺连续表号 {expected}：{texts:?}"
                );
            }
        }
    }

    #[test]
    fn official_research_attachments_match_gongwen_format() {
        let input = base_input(ResearchTemplate::Official);
        let markdown = concat!(
            "<!-- [正文] -->\n\n## 研究背景\n\n正文。\n\n",
            "<!-- [附件] -->\n\n# 情况统计表\n\n## 表内说明\n\n附件正文。\n\n",
            "<!-- [附件] -->\n\n# 整改任务清单\n\n## 填写要求\n\n内容。\n"
        );
        let pdf = pdf_json(&input, markdown);
        let blocks = pdf["blocks"].as_array().unwrap();
        let run_text = |value: &serde_json::Value| -> String {
            value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|run| run["v"].as_str())
                .collect()
        };
        let attachments: Vec<&serde_json::Value> = blocks
            .iter()
            .filter(|block| block["k"] == "attachment")
            .collect();
        assert_eq!(
            attachments.len(),
            2,
            "两份附件各有一个公文附件页首：{blocks:#?}"
        );
        assert_eq!(attachments[0]["label"], "附件1");
        assert_eq!(attachments[1]["label"], "附件2");
        let title = |attachment: &serde_json::Value| -> String {
            attachment["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(&run_text)
                .collect::<Vec<_>>()
                .join("")
        };
        assert_eq!(title(attachments[0]), "情况统计表");
        assert_eq!(title(attachments[1]), "整改任务清单");

        let summary = blocks
            .iter()
            .find(|block| block["k"] == "attachment-summary")
            .expect("公文格式研报的附件说明");
        let summary_lines: Vec<String> = summary["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(&run_text)
            .collect();
        assert_eq!(
            summary_lines,
            ["附件1：情况统计表", "\u{3000}\u{3000}2：整改任务清单"]
        );

        let attachment_headings: Vec<&serde_json::Value> = blocks
            .iter()
            .filter(|block| {
                block["k"] == "chapter"
                    && matches!(run_text(&block["text"]).as_str(), "表内说明" | "填写要求")
            })
            .collect();
        assert_eq!(
            attachment_headings.len(),
            2,
            "附件内 ## 应各排一、：{blocks:#?}"
        );
        for heading in attachment_headings {
            assert_eq!(heading["prefix"], "一、", "附件内标题从一、重新起算");
            assert_eq!(heading["toc"], false, "附件内标题不进研报目录");
        }
        assert!(
            !blocks.iter().any(|block| {
                block["k"] == "chapter"
                    && block["prefix"]
                        .as_str()
                        .is_some_and(|prefix| prefix.starts_with("附录"))
            }),
            "公文格式研报的附件不应再排成附录：{blocks:#?}"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("official-attachments.docx");
        write_docx(&path, &input, markdown, &NumberingConfig::default()).unwrap();
        let xml = docx_xml(&path);
        let texts = para_texts(&xml);
        for expected in [
            "附件1：情况统计表",
            "\u{3000}\u{3000}2：整改任务清单",
            "附件1",
            "附件2",
            "情况统计表",
            "整改任务清单",
            "一、表内说明",
            "一、填写要求",
        ] {
            assert!(
                texts.iter().any(|text| text.contains(expected)),
                "Word 缺 {expected}：{texts:?}"
            );
        }
        assert!(
            !texts.iter().any(|text| text.contains("附录")),
            "Word 不该把这份附件排成附录：{texts:?}"
        );
    }
}

#[cfg(test)]
mod official_subtitle_word_tests {
    use super::*;
    use crate::models::{ResearchTemplate, TemplateKind};
    use std::io::Read as _;

    fn research_input() -> DraftInput {
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "测试报告".into(),
            ..Default::default()
        };
        input.research.institution = "测试单位".into();
        input
    }

    #[test]
    fn official_frontmatter_masks_subtitle_and_other_templates_hide_only_marker() {
        let mut official = research_input();
        official.research.template = ResearchTemplate::Official;
        let md = "# 报告题名\n<!-- [副标题] -->\n——副标题探索句\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文。\n";
        let source = markdown_with_frontmatter(&official, md, None, &NumberingConfig::default());
        assert!(source.contains("副标题: ——副标题探索句"), "{source}");
        assert!(
            !source.contains("<!-- [副标题]"),
            "标记行已从正文剥离：{source}"
        );
        assert_eq!(
            source.matches("副标题探索句").count(),
            1,
            "副标题只出现在 frontmatter 一处：{source}"
        );
        let body_lines = source.split("\n---\n").nth(1).unwrap().lines().count();
        let raw_lines = md.trim().lines().count();
        assert_eq!(
            body_lines,
            raw_lines + 1,
            "正文行数不减少（尾部多一个空行）：body={body_lines} raw={raw_lines}"
        );

        official.research.template = ResearchTemplate::Classic;
        let classic = markdown_with_frontmatter(&official, md, None, &NumberingConfig::default());
        assert!(!classic.contains("<!-- [副标题]"), "经典模板不露注释标记");
        assert!(
            !classic.contains("\n副标题: "),
            "经典模板不写副标题 frontmatter"
        );
        assert!(
            classic.contains("——副标题探索句"),
            "经典模板保留副标题文字为普通正文"
        );
    }

    #[test]
    fn official_report_word_prints_subtitle_once_under_body_title() {
        let dir = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let path = dir.path().join("official-subtitle.docx");
        let mut input = research_input();
        input.research.template = ResearchTemplate::Official;
        input.title_hint = "公文格式正文主标题".into();
        let md = "# 另一个正文题名\n\n<!-- [副标题] -->\n——以数据要素为牵引\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文段落内容。\n";
        let result = write_docx(&path, &input, md, &NumberingConfig::default());
        crate::storage::set_test_config_dir(None);
        result.expect("公文格式 Word 应导出成功");

        let file = std::fs::File::open(&path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();

        assert_eq!(
            xml.matches("以数据要素为牵引").count(),
            1,
            "封面不排、正文只排一次：{xml}"
        );
        assert!(!xml.contains("副标题]"), "注释标记不印到 Word");
        assert!(
            xml.contains("——以数据要素为牵引"),
            "破折号前缀在 Word 文本里"
        );

        let para = xml
            .split("</w:p>")
            .find(|p| p.contains("以数据要素为牵引"))
            .unwrap();
        assert!(para.contains(r#"w:jc w:val="right""#), "靠右：{para}");
        assert!(para.contains("楷体_GB2312"), "楷体：{para}");
        assert!(
            para.contains(r#"w:sz w:val="32""#),
            "正文字号 32 半磅：{para}"
        );
        assert!(!para.contains("outlineLvl"), "不进大纲与目录：{para}");

        let body_title = xml
            .split("</w:p>")
            .find(|p| p.contains("公文格式正文主标题") && p.contains(r#"w:sz w:val="44""#))
            .expect("正文首页主标题段（二号 44 半磅）");
        assert!(
            body_title.contains(r#"w:after="0""#),
            "主标题与副标题之间不留整行空白"
        );
        // 封面题名是 26pt（52 半磅），正文首页主标题才是 44 半磅
        let body_title_at = xml.find(r#"w:sz w:val="44""#).expect("正文主标题字号位置");
        let pos_sub = xml.find("以数据要素为牵引").unwrap();
        let pos_body = xml.find("正文段落内容").unwrap();
        assert!(
            body_title_at < pos_sub && pos_sub < pos_body,
            "顺序为主标题→副标题→正文"
        );
    }
}
