//! 研究报告导出：frontmatter、插图与参考文献组织为内存输入，交给固定版本 mdx：
//! Word 由 mdx 的 research 转换器生成，PDF 由 mdx 整理排版数据、`export::typst::research`
//! 排版。两者的普通段落与列表都先过预览解析器（`typst::research_body::normalize`）。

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
    // 封面题名的分行由这里按公文标题的断行规矩算好（jieba 分词 + 本单位词表），
    // PDF、Word、预览三处断在同一个地方。一行放得下就不写。
    if let Some(title) = cover_title(input, markdown) {
        let title_lines = super::title::cover_title_lines(&title);
        if title_lines.len() > 1 {
            lines.push(format!("题名分行: {}", title_lines.join("｜")));
        }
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
    let body = markdown.trim_start_matches('\u{feff}').trim();
    let body = apply_toc_switch(body, meta.toc);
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
    let mut fence = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if !fence && is_toc_marker(trimmed) {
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
            let mut fence = false;
            for line in markdown.split_inclusive('\n') {
                let trimmed = line.trim();
                if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                    fence = !fence;
                }
                if !fence && is_toc_marker(trimmed) {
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
/// 模板同一张网格（见 `mdx::cover`）。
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
    // 普通段落与列表先过预览解析器，与 PDF 同一套规则（段内列表、独立列表
    // 及其缩进子项、软换行），见 `typst::research_body::normalize`。
    source
        .with_mdx(|| {
            mdx::convert_research_docx_with_body_normalizer(&source.markdown, path, |body| {
                super::typst::research_body::normalize(body, numbering)
            })
        })
        .with_context(|| format!("研究报告 Word 转换失败：{}", path.display()))?;
    if input.research.template == crate::models::ResearchTemplate::Terminal {
        super::research_theme::style_docx(path)?;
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
    source: mdx::memory_files::MemoryFiles,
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
        let source = mdx::memory_files::MemoryFiles::new(files, crate::pdf_image::png);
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
            .with_mdx(|| mdx::typst_research::build(&bundle.markdown))
            .unwrap();
        assert!(data.bibliography);
        let json = serde_json::to_string(&data).unwrap();
        assert!(json.contains("images/figure.png"));
        let output = dir.path().join("report.docx");
        bundle
            .with_mdx(|| {
                mdx::convert_research_docx_with_body_normalizer(
                    &bundle.markdown,
                    &output,
                    str::to_owned,
                )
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
            mdx::memory_files::MemoryFiles::new(
                HashMap::from([(
                    path.clone(),
                    Arc::new(format!("# {title}\n\n正文。\n").into_bytes()),
                )]),
                crate::pdf_image::png,
            )
        };
        let outer = memory("外层");
        let inner = memory("内层");
        outer.run(|| {
            let title =
                || serde_json::to_string(&mdx::typst_research::build(&path).unwrap()).unwrap();
            assert!(title().contains("外层"));
            inner.run(|| assert!(title().contains("内层")));
            assert!(title().contains("外层"));
            let missing = dir.path().join("exists-on-disk.md");
            fs::write(&missing, "# 不可越界读取\n\n正文。\n").unwrap();
            assert!(mdx::typst_research::build(&missing).is_err());
        });
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            outer.run(|| panic!("scope test"))
        }));
        let disk = serde_json::to_string(&mdx::typst_research::build(&path).unwrap()).unwrap();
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
                    let files = mdx::memory_files::MemoryFiles::new(
                        HashMap::from([(
                            path.clone(),
                            Arc::new(format!("# {title}\n\n正文。\n").into_bytes()),
                        )]),
                        crate::pdf_image::png,
                    );
                    files.run(|| {
                        barrier.wait();
                        let json =
                            serde_json::to_string(&mdx::typst_research::build(&path).unwrap())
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
        let parsed = mdx::table::parse_cells(&source_rows, 1);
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
            !xml.contains(mdx::typst_research::LIST_LABEL_OPEN)
                && !xml.contains(mdx::typst_research::LIST_LABEL_CLOSE),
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
            .with_mdx(|| mdx::typst_research::build(&source.markdown))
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
            "> 引文*引用强调*。\n",
        );
        let data = typst_data(&input, markdown);
        let mut italic = Vec::new();
        collect_italic_runs(&data, &mut italic);
        assert_eq!(
            italic,
            ["楷体强调", "下划线强调", "表格强调", "引用强调"],
            "研究报告 PDF 数据应识别 * 与 _ 强调：{data}"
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
            "> 引文*引用强调*。\n",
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
            for needle in ["楷体强调", "下划线强调", "表格强调", "引用强调"] {
                let at = xml
                    .find(needle)
                    .unwrap_or_else(|| panic!("{template:?} 缺少 {needle}：{xml}"));
                let run_start = xml[..at]
                    .rfind("<w:r>")
                    .or_else(|| xml[..at].rfind("<w:r "))
                    .unwrap();
                let run = &xml[run_start..at];
                let expected_font = match template {
                    // 研究终端主题按终端风格统一换黑体等宽，不写斜体属性。
                    crate::models::ResearchTemplate::Terminal => "FZHei-B01",
                    crate::models::ResearchTemplate::Official => "楷体_GB2312",
                    crate::models::ResearchTemplate::Classic => "FZKai-Z03",
                };
                assert!(
                    run.contains(expected_font),
                    "{template:?} 的 {needle} 应排 {expected_font}：{run}"
                );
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
