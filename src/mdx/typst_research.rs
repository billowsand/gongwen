//! 研究报告 → Typst 排版数据（公文助手的 Typst 引擎用）。
//!
//! 沿用原 TeX 输出（`md2tex.cls`）的解析结果与区段规则，把整篇
//! 报告整理成一份可序列化的 [`Doc`]，交给宿主程序的 Typst 模板去排。章节号、
//! 图表号、文框号、列表序号都在这里按原 `md2tex.cls` 的计数器规则算好，模板只负责排；
//! 只有交叉引用的落点（`{@id}`）与目录页码留给 Typst 自己解析。
//!
//! 与原 TeX 输出刻意不同的两处（TeX 那边是缺陷）：
//! - 列表从二级回到一级时序号接着往下数（TeX 会重开一个 asparaenum，从 ⑴ 再数）；
//! - 参考文献只排一个标题：`<!-- [参考文献] -->` 的标题下直接接文献表（TeX 另起
//!   一页再排一遍“参考文献”）。

use anyhow::{Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::document::figure_size;
use crate::document::table::{cell_lines, has_cell_break, span_at};
use crate::mdx::common::ast::{Block, Inline, LineAlign, MarkerKind, QuoteItem, QuoteKind};
use crate::mdx::common::front_matter;
use crate::mdx::common::table_layout::{
    ColumnAlignment, ColumnWidth, analyze_table, cell_alignment, is_group_cell,
};
use crate::research::numbering::ResearchNumbering;

#[path = "research_text.rs"]
mod research_text;

/// 研究报告中人工书写的可见正文（不含封面元数据和自动生成的目录、编号）。
/// 与排版共用解析器；引用键、锚点和公式控制命令不算作文字。
pub fn visible_body_text(markdown: &str) -> String {
    research_text::body_text(&remove_report_title(markdown))
}

/// 一份排版数据。
#[derive(Debug, Serialize)]
pub struct Doc {
    pub cover: Cover,
    pub blocks: Vec<Item>,
    /// 正文有文献引用：模板据此装载 `references.bib`。
    pub bibliography: bool,
    /// 叙述式引用 `@key` 里键在文献库中的那些。模板只把这些排成引用，其余 `@key`
    /// 是正文碰巧写的 `@`，原样印（见 `common::citation::validate`）。
    pub text_cites: Vec<String>,
    /// 不阻断排版的提示（缺图之类）。
    #[serde(skip)]
    pub warnings: Vec<String>,
    /// 公文格式：正文按普通公文排版（仿宋三号、公文标题层级）。
    pub official: bool,
    /// 公文格式正文首页主标题的副标题（纯文字片段，花脸稿哨兵由宿主后处理标注）；
    /// 不进 `cover.title`，封面题名保持原样。
    #[serde(rename = "official-subtitle")]
    pub official_subtitle: Vec<Run>,
    /// 公文格式正文首页主标题：按普通公文二号标题的智能换行 / 横向压缩算好的
    /// 各行与缩放比；封面题名仍用 `cover.title`（一号、150mm 框宽），两者不混用。
    #[serde(rename = "official-title")]
    pub official_title: TitleData,
}

/// 一份已算好换行与横向压缩比的标题。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct TitleData {
    /// 标题各行（行内公式已是 `Run::Math`，花脸稿哨兵已由宿主后处理标注）。
    pub lines: Vec<Vec<Run>>,
    /// 横向压缩比（1 = 不压）。
    pub scale: f64,
}

/// 封面（`template.tex` 的 titlepage）。空串表示那一行不排。
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Cover {
    /// 左上角密级（公开件为空）。
    pub security: String,
    /// 保密年限，非空时以“★”接在密级后。
    pub security_years: String,
    /// 右上角编号（不含“编号：”）。
    pub number: String,
    /// 文种（逐字隔半字排）。
    pub doc_type: String,
    pub ident: String,
    /// 题名各行。
    pub title: Vec<Vec<Run>>,
    /// 题名横向压缩比（1 = 不压），与普通公文标题同一套算法。
    pub scale: f64,
    /// 稿次（已带全角括号）。
    pub version: String,
    pub original: String,
    /// 项目类的当前阶段（0–3）；研究类为 `None`。
    pub stage: Option<usize>,
    /// 署名行，空格分隔的各项之间排一字空。
    pub byline: Vec<String>,
    pub institution: String,
    pub date: String,
}

/// 行内片段。
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum Run {
    /// 宿主程序生成的列表编号，不带源码标记和正文格式。
    ListLabel {
        v: String,
    },
    /// 文字。
    S {
        v: String,
    },
    B {
        c: Vec<Run>,
    },
    I {
        c: Vec<Run>,
    },
    /// 正文/对齐行/列表里的完整括号片段：括号本身与内部都排楷体。
    /// `inline` 为真表示括号在行内（公文格式研究模板用四号），假表示整行只有括号内容
    /// （字号随正文）。普通研究模板字号始终随正文。
    Paren {
        c: Vec<Run>,
        inline: bool,
    },
    /// 楷体容器里的行内强调：排黑体、不加粗不斜体（终端下仍是终端黑体/等宽字面）。
    #[serde(rename = "hk")]
    HK {
        c: Vec<Run>,
    },
    Code {
        v: String,
    },
    Link {
        v: String,
        url: String,
    },
    /// 行内图片（未独占一段），满版心宽。
    Img {
        src: String,
        page: Option<u32>,
    },
    /// 交叉引用：印目标的编号，落点由模板查。
    Ref {
        id: String,
    },
    /// 文献引用。`n` 为叙述式（`@key`，序号与正文平排），否则是方括号引用（上标）。
    Cite {
        keys: Vec<String>,
        n: bool,
    },
    /// 脚注（内容是纯文字）。
    Fn {
        v: String,
    },
    /// 公式源码；`d` 为展示样式。
    Math {
        v: String,
        d: bool,
    },
}

/// 版面上的一块。
#[derive(Debug, Serialize)]
#[serde(tag = "k", rename_all = "kebab-case")]
pub enum Item {
    /// 摘要单独编页（`\mdxfrontmatter`）：另起奇数页，小写罗马页码。
    Front,
    /// 摘要（`abstract` 环境）：标题“摘要”，进目录。
    Abstract {
        blocks: Vec<Item>,
    },
    /// 目录（`\mdxtableofcontents`）。
    Toc,
    /// 公文格式的附件说明：正文末尾的「附件：…」各行。
    AttachmentSummary {
        lines: Vec<Vec<Run>>,
    },
    /// 公文格式的附件首部：另起一页，排「附件」/「附件N」与居中的附件标题。
    Attachment {
        label: String,
        lines: Vec<Vec<Run>>,
        scale: f64,
    },
    /// 部分：`number` 是“一”，`None` 是不编号部分。
    Part {
        number: Option<String>,
        text: Vec<Run>,
        label: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<usize>,
    },
    /// 章。`number` 是 `\thechapter`（“1”“A”），`prefix` 是纸面上的“第1章”
    /// “附录A”；两者都为空是不编号章。`toc` 为假是版本变更记录、参考文献
    /// 那种 `\chapter*`。`numbered` 的章把脚注号归零。
    Chapter {
        number: Option<String>,
        prefix: Option<String>,
        text: Vec<Run>,
        label: Option<String>,
        toc: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<usize>,
    },
    /// 节：`level` 1–3 对应 section / subsection / subsubsection。
    Section {
        level: u8,
        number: Option<String>,
        text: Vec<Run>,
        label: Option<String>,
        toc: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<usize>,
    },
    Par {
        c: Vec<Run>,
    },
    Aligned {
        align: &'static str,
        c: Vec<Run>,
    },
    /// 列表段：一级条目各成一段（段落式，首行缩进），更深的条目接排在段内。
    List {
        items: Vec<ListEntry>,
    },
    Table(Table),
    Figure(Figure),
    Code {
        lang: String,
        text: String,
    },
    Math {
        v: String,
    },
    /// 引文。
    Quote {
        items: Vec<QuoteLine>,
    },
    /// 文框。
    Box {
        name: String,
        number: String,
        title: Vec<Run>,
        items: Vec<QuoteLine>,
        label: Option<String>,
    },
    /// 文献表。`titled` 为假时接在参考文献区段的标题下。
    Bib {
        titled: bool,
    },
}

#[derive(Debug, Serialize)]
pub struct ListEntry {
    pub level: u8,
    pub label: String,
    pub c: Vec<Run>,
}

/// 引文、文框里的一行。
#[derive(Debug, Serialize)]
#[serde(tag = "k", rename_all = "kebab-case")]
pub enum QuoteLine {
    Par {
        c: Vec<Run>,
    },
    /// 出处行，靠右。
    Source {
        c: Vec<Run>,
    },
    /// 列表项：`label` 是 ⑴ ⑵……
    List {
        label: String,
        c: Vec<Run>,
    },
    /// 整行独立公式，居中。
    Math {
        v: String,
    },
}

#[derive(Debug, Serialize)]
pub struct Table {
    pub caption: Option<Vec<Run>>,
    /// 只有带表题的表编号，与 Word 版、公文助手预览一致；没有表题的表不占表号。
    pub number: Option<String>,
    pub label: Option<String>,
    pub cols: Vec<Column>,
    /// 表头行数（至少 1）：`rows` 的前几行进 `table.header`，续页整组重复。
    #[serde(rename = "header-rows")]
    pub header_rows: usize,
    /// 网格：被合并掉的格子为 `None`。
    pub rows: Vec<Vec<Option<Cell>>>,
}

#[derive(Debug, Serialize)]
pub struct Column {
    /// `l` / `c`。
    pub align: char,
    /// `fr`（X 列，`v` 是比例）或 `em`（定宽，`v` 是字数）。
    pub kind: &'static str,
    pub v: f64,
}

#[derive(Debug, Serialize)]
pub struct Cell {
    pub c: Vec<Run>,
    /// 单元格里写了 `<br>`：按行分好的内容，模板逐行排、行间 `linebreak()`。
    /// 没有手动换行时省略，模板直接排 `c`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<Vec<Run>>>,
    pub align: char,
    pub colspan: usize,
    pub rowspan: usize,
    /// 序号表的分组行：整格换楷体，字号不变（公文助手 Typst 模板读这个标记）。
    #[serde(default, skip_serializing_if = "is_false")]
    pub kai: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Serialize)]
pub struct Figure {
    pub src: String,
    pub page: Option<u32>,
    /// 占版心宽的比例；`None` 时满宽、限高（读不出尺寸）。
    pub width: Option<f64>,
    pub caption: Option<String>,
    pub number: String,
    pub label: Option<String>,
}

/// 读一份带 frontmatter 的研究报告 Markdown，整理成排版数据。插图、文献按
/// 文件所在目录解析，校验（文献键、交叉引用）与 TeX 路径相同，不过就报错。
#[cfg(test)]
pub fn build(input: &Path) -> Result<Doc> {
    build_with_block_builder(input, None, crate::mdx::parser::parse)
}

/// 宿主定位排版标题时使用与转换器相同的清理、锚点及公式解析规则。
#[cfg(test)]
pub fn source_heading_runs(source: &str) -> Option<Vec<Run>> {
    crate::mdx::parser::parse(source)
        .into_iter()
        .find_map(|block| {
            if let Block::Heading { text, .. } = block {
                Some(heading_runs(&text))
            } else {
                None
            }
        })
}

/// 宿主可统一普通段落与列表的源码规则；封面先剥离，研究区段、引用与校验仍由 mdx 处理。
/// 宿主直接把正文解析成块序列（不再经字符串重写与二次解析）。`original_markdown` 是
/// 用户的原始正文（未拼生成 front matter 的导出正文）：给出时把标题行号换算回用户
/// 原始行号，供 PDF 孤行探针用原始 `markdown` 回查标题行与源码选区。
pub fn build_with_block_builder(
    input: &Path,
    original_markdown: Option<&str>,
    build_blocks: impl FnOnce(&str) -> Vec<Block>,
) -> Result<Doc> {
    let content = crate::memory_io::read_to_string(input)
        .with_context(|| format!("读取文件 {} 失败", input.display()))?;
    let content = content.trim_start_matches('\u{feff}');
    let base_dir = input.parent().unwrap_or(Path::new("."));
    let report_title = report_title_line(content).map(|(_, title)| title);
    let body = remove_report_title(content);
    let (cover, markdown) = front_matter::parse(&body);
    let official = matches!(
        cover.template.as_deref().map(str::trim),
        Some("official" | "公文" | "公文格式" | "gongwen")
    );
    let title = cover.title.clone().or(report_title);

    let mut blocks = build_blocks(&markdown);
    if let Some(original) = original_markdown {
        map_heading_lines_to_original(content, original, &mut blocks);
    }
    let citations =
        crate::mdx::common::citation::validate(&blocks, cover.bibliography.as_deref(), base_dir)?;
    crate::mdx::common::crossref::check_or_bail(
        &blocks,
        crate::mdx::common::crossref::Support::Full,
    )?;

    let mut builder = Builder::new(base_dir);
    builder.official = official;
    builder.numbering.set_official(official);
    builder
        .numbering
        .set_styles(cover.heading_numbering.unwrap_or_default());
    builder.has_citations = citations.has_citations;
    builder.emit_all(&blocks);
    let (items, warnings) = builder.finish();
    let official_subtitle = if official {
        cover
            .subtitle
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| {
                vec![Run::S {
                    v: text.to_string(),
                }]
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let cover_data = cover_of(&cover, title.as_deref());
    let official_title = official_title_data(title.as_deref(), official);
    Ok(Doc {
        cover: cover_data,
        blocks: items,
        bibliography: citations.has_citations,
        text_cites: citations.text_cited.into_iter().collect(),
        warnings,
        official,
        official_subtitle,
        official_title,
    })
}

/// 公文格式正文主标题的排布：与普通公文主标题同一套算法（小标宋二号、156mm
/// 版心，多出 1–2 字横向压缩、再多按分词均衡换行），封面题名的分行不参与。
fn official_title_data(title: Option<&str>, official: bool) -> TitleData {
    if !official {
        return TitleData {
            lines: Vec::new(),
            scale: 1.0,
        };
    }
    let raw = title.unwrap_or("文档标题");
    let marked = crate::mdx::common::inline::flatten(&crate::mdx::common::inline::parse(raw));
    let plain = crate::export::strip_redline(&marked);
    let layout = crate::export::title::official_report_title_layout(&plain);
    let lines = crate::export::redline_slice_lines(&marked, &layout.lines);
    TitleData {
        lines: lines.iter().map(|line| heading_runs(line)).collect(),
        scale: layout.scale_percent as f64 / 100.0,
    }
}

/// 公文格式附件的正式标题：与普通公文附件标题同一套排布（小标宋二号、
/// 156mm 版心，超出一行 1–2 字横向压缩，再多按词均衡换行）。
fn official_attachment_title_data(text: &str) -> (Vec<Vec<Run>>, f64) {
    let marked = crate::mdx::common::inline::flatten(&crate::mdx::common::inline::parse(text));
    let plain = crate::export::strip_redline(&marked);
    match crate::export::title::title_plan(
        &plain,
        crate::export::title::document_chars_per_line(false),
    ) {
        crate::export::title::TitlePlan::SingleLine => (vec![heading_runs(text)], 1.0),
        crate::export::title::TitlePlan::Compressed => {
            let scale = crate::export::title::document_compressed_scale_percent(&plain, false)
                as f64
                / 100.0;
            (vec![heading_runs(text)], scale)
        }
        crate::export::title::TitlePlan::Wrapped(lines) => {
            let sliced = crate::export::redline_slice_lines(&marked, &lines);
            (sliced.iter().map(|line| heading_runs(line)).collect(), 1.0)
        }
    }
}

/// 报告题名所在的行号：正文区段里的第一个 `#` 标题。
///
/// 只认正文区段（开头的默认区段或 `<!-- [正文] -->` 之后）：摘要、附录、部分等
/// 区段里的 `#` 各有归属（摘要标题、附录章、部分），拿去当题名就会从正文里丢掉
/// 一行。与公文助手的 `research_report_titles` 同一口径。
fn report_title_line(content: &str) -> Option<(usize, String)> {
    static HEADING: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let heading_regex = HEADING.get_or_init(|| {
        regex::Regex::new(r"^#\s+(.+?)(?:\s*\{[^}]*\})?\s*$").expect("研报题名正则必须合法")
    });
    let mut in_body = true;
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    for (index, line) in content.lines().enumerate() {
        // 围栏里的 `# 示例` 是代码，不是封面题名；跳过示例后仍要找到真正的正文题名。
        if fence.feed(line) {
            continue;
        }
        if let Some(kind) = crate::mdx::common::markers::detect(line) {
            in_body = kind == MarkerKind::Body;
            continue;
        }
        if !in_body {
            continue;
        }
        if let Some(caps) = heading_regex.captures(line) {
            let title = crate::mdx::common::heading::clean(caps.get(1)?.as_str().trim());
            if !title.is_empty() {
                return Some((index, title));
            }
        }
    }
    None
}

/// 去掉报告题名那一行：题名归封面，正文版面不排。
fn remove_report_title(content: &str) -> String {
    let skip = report_title_line(content).map(|(index, _)| index);
    content
        .lines()
        .enumerate()
        .map(|(index, line)| if Some(index) == skip { "" } else { line })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 把块标题相对「剥掉 front matter 的正文」的行号，逐个换算回用户原始 `markdown` 行号。
/// 生成 bundle 时会在正文前插入 front matter、按目录开关插删目录标记行、提取公文副标题、
/// 物化 mermaid 围栏、回写序号表等，各标题前的位移量不同，不能加一个固定偏移：先按
/// front matter 起始位置还原出块行在完整 bundle 源码里的原行，再按标题行序列与用户
/// 原始源码中代码块外的标题行逐个对齐配对。
fn map_heading_lines_to_original(content: &str, original: &str, blocks: &mut [Block]) {
    let content_lines: Vec<&str> = content.lines().collect();
    // front_matter::parse 只在首行 `---` 且闭合时剥离到闭合行（含）为止。
    let skipped = if content_lines.first().map(|l| l.trim()) == Some("---") {
        content_lines
            .iter()
            .skip(1)
            .position(|l| l.trim() == "---")
            .map_or(0, |rel| rel + 2)
    } else {
        0
    };

    // 用户原始源码代码块外的 ATX 标题：(1-based 行号, trim 后原行)。
    let mut user_headings: Vec<(usize, String)> = Vec::new();
    let mut fence = crate::markdown_syntax::FenceTracker::new();
    for (index, raw) in original.lines().enumerate() {
        let line = raw.trim();
        if fence.feed(line) {
            continue;
        }
        if crate::mdx::parser::heading_level(line).is_some() {
            user_headings.push((index + 1, line.to_string()));
        }
    }

    // 报告题名行在 mdx 里归封面、不排进正文；先从用户标题序列里去掉它，避免正文里
    // 同名的 `#` 标题错配到已被置空的题名行。
    if let Some((title_index, _)) = report_title_line(content)
        && let Some(title_raw) = content_lines.get(title_index).map(|line| line.trim())
        && let Some(pos) = user_headings.iter().position(|(_, text)| text == title_raw)
    {
        user_headings.remove(pos);
    }

    let mut cursor = 0usize;
    for block in blocks {
        let Block::Heading { line, .. } = block else {
            continue;
        };
        // 块 `line` 是相对 `markdown`（去掉前 `skipped` 行后的正文）的 1-based 行号，
        // 对应 bundle `content` 的 0-based 下标 `skipped + line - 1`。
        let Some(raw_line) = line
            .checked_sub(1)
            .and_then(|zero_based| skipped.checked_add(zero_based))
            .and_then(|idx| content_lines.get(idx))
            .map(|s| s.trim().to_string())
        else {
            continue;
        };
        if let Some(found) = user_headings
            .iter()
            .enumerate()
            .skip(cursor)
            .find(|(_, (_, text))| *text == raw_line)
        {
            *line = found.1.0;
            cursor = found.0 + 1;
        }
    }
}

#[cfg(test)]
mod title_scan_tests {
    use super::{remove_report_title, report_title_line};

    #[test]
    fn fenced_title_examples_are_not_taken_as_the_report_title() {
        let content = "```\n# 示例\n```\n~~~md\n# 另一个示例\n~~~\n\n# 真正的报告题名\n\n正文。";
        assert_eq!(
            report_title_line(content),
            Some((7, "真正的报告题名".to_string()))
        );
        let body = remove_report_title(content);
        assert!(
            body.contains("# 示例"),
            "代码示例不能被题名剥离删掉：{body}"
        );
        assert!(body.contains("# 另一个示例"), "{body}");
        assert!(!body.contains("# 真正的报告题名"), "{body}");
    }
}

fn cover_of(meta: &front_matter::Metadata, title: Option<&str>) -> Cover {
    let doc_type = meta
        .doc_type
        .as_deref()
        .unwrap_or("研究报告")
        .trim()
        .to_string();
    let date = meta
        .date
        .as_deref()
        .map(crate::research::cover::chinese_date)
        .unwrap_or_else(|| {
            let now = jiff::ZonedDateTime::now();
            let date = now.date();
            format!("{}年{}月", date.year(), date.month())
        });
    let (title, scale) = match title {
        Some(title) => {
            // 封面题名也是标题：先拍平强调标记再分行，避免星号参与断行宽度计算。
            let clean =
                crate::mdx::common::inline::flatten(&crate::mdx::common::inline::parse(title));
            use crate::models::{ResearchCoverStyle, ResearchTemplate};
            let template = if matches!(
                meta.template.as_deref().map(str::trim),
                Some("terminal" | "研究终端")
            ) {
                ResearchTemplate::Terminal
            } else {
                ResearchTemplate::Classic
            };
            let style = ResearchCoverStyle::from_key(meta.cover_style.as_deref().unwrap_or("auto"))
                .resolve(template);
            let scale = crate::research::cover::title_scale_for(
                style,
                &clean,
                meta.title_lines.as_deref(),
                meta.title_scale,
            );
            let lines = crate::research::cover::title_lines(&clean, meta.title_lines.as_deref())
                .iter()
                .map(|line| heading_runs(line))
                .collect();
            (lines, scale)
        }
        None => (
            vec![vec![Run::S {
                v: "文档标题".into(),
            }]],
            1.0,
        ),
    };
    let opt = |value: &Option<String>| value.as_deref().unwrap_or("").trim().to_string();
    Cover {
        security: crate::research::cover::security_label(
            meta.security.as_deref().unwrap_or("公开"),
        )
        .to_string(),
        security_years: opt(&meta.security_years),
        number: opt(&meta.doc_number),
        stage: crate::research::cover::Family::of(&doc_type).stage(),
        doc_type,
        ident: opt(&meta.ident),
        title,
        scale: scale as f64,
        version: crate::research::cover::version_mark(meta.version.as_deref().unwrap_or(""))
            .unwrap_or_default(),
        original: opt(&meta.original_title),
        byline: opt(&meta.byline)
            .split_whitespace()
            .map(str::to_string)
            .collect(),
        institution: meta
            .institution
            .as_deref()
            .unwrap_or("某某单位")
            .trim()
            .to_string(),
        date,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Abstract,
    Appendix,
    Attachment,
    Changelog,
    Reference,
    Part,
}

struct Builder {
    base_dir: PathBuf,
    items: Vec<Item>,
    warnings: Vec<String>,
    mode: Mode,
    pending_label: Option<String>,
    pending_unnumbered: bool,
    /// 摘要攒到区段结束整体输出。
    abstract_items: Vec<Item>,
    in_abstract: bool,
    abstract_skipped_heading: bool,
    abstract_numbered_apart: bool,
    toc_done: bool,
    appendix_saw_h1: bool,
    /// 公文格式：是否启用普通公文附件排版。
    official: bool,
    attachment_names: Vec<String>,
    attachment_total: usize,
    attachment_index: usize,
    attachment_title_pending: bool,
    star_heading_done: bool,
    numbering: ResearchNumbering,
    /// 正在攒的列表段，及其层级栈：(层级, 本层序号)。
    list: Vec<ListEntry>,
    list_stack: Vec<(u8, usize)>,
    /// 摘要里的列表按旧前缀排（`1.`、`(1)`），这里记各级计数。
    abstract_list: [usize; 6],
    abstract_list_level: u8,
    has_citations: bool,
    reference_open: bool,
    bib_done: bool,
}

impl Builder {
    fn new(base_dir: &Path) -> Self {
        Self {
            base_dir: base_dir.to_path_buf(),
            items: Vec::new(),
            warnings: Vec::new(),
            mode: Mode::Normal,
            pending_label: None,
            pending_unnumbered: false,
            abstract_items: Vec::new(),
            in_abstract: false,
            abstract_skipped_heading: false,
            abstract_numbered_apart: false,
            toc_done: false,
            appendix_saw_h1: false,
            official: false,
            attachment_names: Vec::new(),
            attachment_total: 0,
            attachment_index: 0,
            attachment_title_pending: false,
            star_heading_done: false,
            numbering: ResearchNumbering::default(),
            list: Vec::new(),
            list_stack: Vec::new(),
            abstract_list: [0; 6],
            abstract_list_level: 0,
            has_citations: false,
            reference_open: false,
            bib_done: false,
        }
    }

    fn finish(mut self) -> (Vec<Item>, Vec<String>) {
        self.flush_list();
        if self.in_abstract {
            self.finish_abstract();
        }
        self.close_reference();
        if self.has_citations && !self.bib_done {
            self.items.push(Item::Bib { titled: true });
        }
        (self.items, self.warnings)
    }

    fn push(&mut self, item: Item) {
        if self.in_abstract {
            self.abstract_items.push(item);
        } else {
            self.items.push(item);
        }
    }

    fn emit_all(&mut self, blocks: &[Block]) {
        self.abstract_numbered_apart = crate::mdx::common::ast::toc_follows_abstract(blocks);
        if self.official {
            self.attachment_names = crate::mdx::common::attachments::names(blocks);
            self.attachment_total = blocks
                .iter()
                .filter(|block| matches!(block, Block::Marker(MarkerKind::Attachment)))
                .count();
        }
        for block in blocks {
            self.emit_block(block);
        }
    }

    fn emit_block(&mut self, block: &Block) {
        match block {
            Block::List {
                level,
                content,
                reference_list,
                ..
            } => {
                self.list_item(*level, content, *reference_list);
                return;
            }
            Block::Empty | Block::Label(_) | Block::Unnumbered => {}
            _ => self.flush_list(),
        }
        match block {
            Block::Heading { level, text, line } => self.heading(*level, text, *line),
            Block::Paragraph(inlines) => self.paragraph(inlines),
            Block::Aligned { align, content } => {
                let c = line_runs(content);
                if !c.is_empty() {
                    let align = match align {
                        LineAlign::Center => "center",
                        LineAlign::Right => "right",
                    };
                    self.push(Item::Aligned { align, c });
                }
            }
            Block::List { .. } => unreachable!(),
            Block::Table {
                rows,
                header_rows,
                caption,
                spans,
                numbered,
            } => self.table(rows, spans, *header_rows, *numbered, caption.as_deref()),
            Block::Marker(kind) => self.marker(*kind),
            Block::Label(id) => self.pending_label = Some(id.clone()),
            Block::CodeBlock { lang, content } => {
                if !self.in_abstract {
                    self.items.push(Item::Code {
                        lang: lang.clone().unwrap_or_default(),
                        text: content.clone(),
                    });
                }
            }
            Block::Math(source) => {
                if !self.in_abstract && !source.trim().is_empty() {
                    self.items.push(Item::Math { v: source.clone() });
                }
            }
            Block::Quote { kind, items } => self.quote(kind, items),
            Block::Toc => self.toc(),
            Block::Unnumbered => self.pending_unnumbered = true,
            Block::Empty => {}
        }
    }

    // ---------------- 区段 ----------------

    fn toc(&mut self) {
        if self.toc_done {
            return;
        }
        self.toc_done = true;
        if self.in_abstract {
            self.finish_abstract();
        }
        self.items.push(Item::Toc);
    }

    fn marker(&mut self, kind: MarkerKind) {
        self.numbering.leave_free();
        if kind != MarkerKind::Abstract && self.in_abstract {
            self.finish_abstract();
        }
        self.close_reference();
        match kind {
            MarkerKind::Abstract => {
                self.mode = Mode::Abstract;
                self.in_abstract = true;
                self.abstract_skipped_heading = false;
            }
            MarkerKind::Appendix => {
                self.mode = Mode::Appendix;
                // \appendix：章号归零、改用字母。
                self.numbering.begin_appendix();
                self.appendix_saw_h1 = false;
            }
            MarkerKind::Attachment if self.official => {
                self.mode = Mode::Attachment;
                self.numbering.begin_attachment();
                self.attachment_index += 1;
                self.attachment_title_pending = true;
                if self.attachment_index == 1 {
                    let lines =
                        crate::mdx::common::attachments::summary_lines(&self.attachment_names);
                    if !lines.is_empty() {
                        self.push(Item::AttachmentSummary {
                            lines: lines
                                .into_iter()
                                .map(|line| line_runs(&[Inline::Text(line)]))
                                .collect(),
                        });
                    }
                }
            }
            // 经典 / 研究终端模板里的「附件」仍与「附录」同义。
            MarkerKind::Attachment => {
                self.mode = Mode::Appendix;
                self.numbering.begin_appendix();
                self.appendix_saw_h1 = false;
            }
            MarkerKind::Changelog => {
                self.mode = Mode::Changelog;
                self.star_heading_done = false;
            }
            MarkerKind::Reference => {
                self.mode = Mode::Reference;
                self.star_heading_done = false;
                self.reference_open = true;
            }
            MarkerKind::Body => self.mode = Mode::Normal,
            MarkerKind::Part => self.mode = Mode::Part,
        }
    }

    /// 参考文献区段结束：文献表接在它的标题下面。
    fn close_reference(&mut self) {
        if !std::mem::take(&mut self.reference_open) {
            return;
        }
        if self.has_citations && !self.bib_done {
            self.bib_done = true;
            self.items.push(Item::Bib {
                titled: !self.star_heading_done,
            });
        }
    }

    fn finish_abstract(&mut self) {
        self.flush_list();
        let blocks = std::mem::take(&mut self.abstract_items);
        if !blocks.is_empty() {
            if self.abstract_numbered_apart {
                self.items.push(Item::Front);
            }
            self.items.push(Item::Abstract { blocks });
        }
        self.in_abstract = false;
        self.mode = Mode::Normal;
    }

    // ---------------- 标题 ----------------

    fn heading(&mut self, level: u8, text: &str, line: usize) {
        let unnumbered = std::mem::take(&mut self.pending_unnumbered);
        let label = self.pending_label.take().filter(|_| !unnumbered);
        let text_runs = heading_runs(text);

        if self.in_abstract {
            if !self.abstract_skipped_heading {
                self.abstract_skipped_heading = true;
            } else {
                self.abstract_items.push(Item::Par {
                    c: vec![Run::B { c: text_runs }],
                });
            }
            return;
        }

        if matches!(self.mode, Mode::Changelog | Mode::Reference) {
            if !self.star_heading_done {
                self.star_heading_done = true;
                self.items.push(Item::Chapter {
                    number: None,
                    prefix: None,
                    text: text_runs,
                    label: None,
                    toc: false,
                    line: Some(line),
                });
            } else {
                self.items.push(Item::Section {
                    level: 1,
                    number: None,
                    text: text_runs,
                    label: None,
                    toc: false,
                    line: Some(line),
                });
            }
            return;
        }

        if self.mode == Mode::Attachment {
            if self.attachment_title_pending && level == 1 {
                self.attachment_title_pending = false;
                let (lines, scale) = official_attachment_title_data(text);
                self.items.push(Item::Attachment {
                    label: crate::mdx::common::attachments::label(
                        self.attachment_index,
                        self.attachment_total,
                    ),
                    lines,
                    scale,
                });
                return;
            }
            match level {
                1 | 2 => self.chapter(text_runs, label, unnumbered, line),
                3 => self.section(1, text_runs, label, unnumbered, line),
                4 => self.section(2, text_runs, label, unnumbered, line),
                5 => self.section(3, text_runs, label, unnumbered, line),
                _ => {}
            }
            return;
        }

        if self.mode == Mode::Appendix {
            if level == 1 {
                self.appendix_saw_h1 = true;
            }
            // 以 `#` 开章时整体下移一级：`#` 是章、`##` 是节。
            match level + u8::from(self.appendix_saw_h1) {
                0..=2 => self.chapter(text_runs, label, unnumbered, line),
                3 => self.section(1, text_runs, label, unnumbered, line),
                4 => self.section(2, text_runs, label, unnumbered, line),
                _ => self.section(3, text_runs, label, unnumbered, line),
            }
            return;
        }

        if self.mode == Mode::Part && level == 1 {
            let number = (!unnumbered).then(|| self.numbering.open_part().1);
            self.items.push(Item::Part {
                number,
                text: text_runs,
                label,
                line: Some(line),
            });
            return;
        }

        match level {
            1 | 2 => self.chapter(text_runs, label, unnumbered, line),
            3 => self.section(1, text_runs, label, unnumbered, line),
            4 => self.section(2, text_runs, label, unnumbered, line),
            5 => self.section(3, text_runs, label, unnumbered, line),
            _ => {}
        }
    }

    fn chapter(&mut self, text: Vec<Run>, label: Option<String>, unnumbered: bool, line: usize) {
        if unnumbered {
            self.numbering.begin_free();
            self.items.push(Item::Chapter {
                number: None,
                prefix: None,
                text,
                label: None,
                toc: self.mode != Mode::Attachment,
                line: Some(line),
            });
            return;
        }
        let (prefix, number) = self.numbering.open_chapter();
        self.items.push(Item::Chapter {
            number: Some(number),
            prefix: Some(prefix),
            text,
            label,
            toc: self.mode != Mode::Attachment,
            line: Some(line),
        });
    }

    fn section(
        &mut self,
        level: u8,
        text: Vec<Run>,
        label: Option<String>,
        unnumbered: bool,
        line: usize,
    ) {
        let number = (!unnumbered).then(|| self.numbering.open_section(level + 2));
        self.items.push(Item::Section {
            level,
            number,
            text,
            label,
            toc: self.mode != Mode::Attachment,
            line: Some(line),
        });
    }

    // ---------------- 正文块 ----------------

    fn paragraph(&mut self, inlines: &[Inline]) {
        if let Some((alt, url, label)) = sole_image(inlines) {
            self.figure(alt, url, label);
            return;
        }
        let c = line_runs(inlines);
        if c.is_empty() {
            return;
        }
        self.push(Item::Par { c });
    }

    fn figure(&mut self, alt: &str, url: &str, label: Option<&str>) {
        let Some((src, page)) = self.local_image(url) else {
            return;
        };
        let width = figure_size::probe(&self.base_dir.join(&src), page)
            .map(|source| figure_size::width_fraction_for_path(source, Path::new(&src)));
        let (number, caption) = if alt.is_empty() {
            (String::new(), None)
        } else {
            (self.step_figure(), Some(alt.to_string()))
        };
        self.push(Item::Figure(Figure {
            src,
            page,
            width,
            caption,
            number,
            label: label.map(str::to_string),
        }));
    }

    /// 本地插图的相对路径与 PDF 页码；远程图片、找不到的文件记一条提示后略过。
    fn local_image(&mut self, url: &str) -> Option<(String, Option<u32>)> {
        let (path, page) = match crate::mdx::common::docx_image::split_pdf_page(url) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.warnings.push(error.to_string());
                return None;
            }
        };
        if path.starts_with("http://") || path.starts_with("https://") {
            self.warnings.push(format!("不支持远程插图，已略过：{url}"));
            return None;
        }
        let relative = Path::new(path);
        let escapes = relative.components().any(|c| {
            !matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
        if escapes || !crate::memory_io::is_file(&self.base_dir.join(relative)) {
            self.warnings.push(format!("插图文件不存在，已略过：{url}"));
            return None;
        }
        Some((path.replace('\\', "/"), page))
    }

    /// 图、表各自全篇连续编号，不按章清零，也不拼章号 / 附录字母。
    fn step_figure(&mut self) -> String {
        self.numbering.open_figure()
    }

    fn step_table(&mut self) -> String {
        self.numbering.open_table()
    }

    fn step_box(&mut self, name: &str) -> String {
        self.numbering.open_box(name)
    }

    fn table(
        &mut self,
        rows: &[Vec<String>],
        spans: &[crate::document::table::TableSpan],
        header_rows: usize,
        numbered: bool,
        caption: Option<&str>,
    ) {
        let label = self.pending_label.take();
        if rows.is_empty() {
            return;
        }
        let header_rows = header_rows.clamp(1, rows.len());
        let columns = analyze_table(rows, spans, header_rows);
        if columns.is_empty() {
            return;
        }
        let cols = columns
            .iter()
            .map(|column| {
                let (kind, v) = match column.width {
                    ColumnWidth::FixedEm(em) => ("em", em),
                    // TeX 写的是一位小数（`X[1.3,l]`），比例按同一精度取。
                    ColumnWidth::Relative(ratio) => ("fr", (ratio * 10.0).round() / 10.0),
                };
                Column {
                    align: column.alignment.latex(),
                    kind,
                    v,
                }
            })
            .collect::<Vec<_>>();
        let grid = rows
            .iter()
            .enumerate()
            .map(|(row, cells)| {
                cells
                    .iter()
                    .enumerate()
                    .map(|(column, text)| {
                        let span = span_at(spans, row, column);
                        if span.is_some_and(|span| !span.is_anchor(row, column)) {
                            return None;
                        }
                        let align = if span.is_some() {
                            cell_alignment(
                                rows,
                                spans,
                                header_rows,
                                &columns,
                                numbered,
                                row,
                                column,
                            )
                        } else if row < header_rows {
                            ColumnAlignment::Center
                        } else {
                            columns
                                .get(column)
                                .map_or(ColumnAlignment::Left, |c| c.alignment)
                        };
                        let header = row < header_rows;
                        let group =
                            is_group_cell(spans, header_rows, columns.len(), numbered, row, column);
                        let build = |text: &str| {
                            let inlines = crate::mdx::common::inline::parse(text);
                            if header {
                                // 表头去行内强调标记，统一排表头黑体（外层模板字体生效）。
                                plain_inline_runs(&inlines)
                            } else if group {
                                cell_runs_mode(&inlines, true)
                            } else {
                                cell_runs(&inlines)
                            }
                        };
                        let lines = has_cell_break(text)
                            .then(|| cell_lines(text).into_iter().map(build).collect());
                        Some(Cell {
                            c: build(text),
                            lines,
                            align: align.latex(),
                            colspan: span.map_or(1, |s| s.column_span),
                            rowspan: span.map_or(1, |s| s.row_span),
                            kai: group,
                        })
                    })
                    .collect()
            })
            .collect();
        let number = caption.is_some().then(|| self.step_table());
        self.push(Item::Table(Table {
            caption: caption.map(caption_runs),
            number,
            label,
            cols,
            header_rows,
            rows: grid,
        }));
    }

    fn quote(&mut self, kind: &QuoteKind, items: &[QuoteItem]) {
        let label = self.pending_label.take();
        match kind {
            QuoteKind::Citation => {
                if items.is_empty() {
                    return;
                }
                let items = quote_lines(items, container_runs);
                self.push(Item::Quote { items });
            }
            QuoteKind::Box { name, title } => {
                let number = self.step_box(name);
                let items = quote_lines(items, box_item_runs);
                self.push(Item::Box {
                    name: name.clone(),
                    number,
                    // 文框标题本身黑体：强调标记拍平，不另换楷体。
                    title: plain_inline_runs(title),
                    items,
                    label,
                });
            }
        }
    }

    // ---------------- 列表 ----------------

    fn list_item(&mut self, level: u8, content: &[Inline], reference_list: bool) {
        let c = runs(content);
        if self.in_abstract {
            let label = self.abstract_prefix(level);
            let mut line = vec![Run::S { v: label }];
            line.extend(c);
            self.abstract_items.push(Item::Par { c: line });
            return;
        }
        // 一级条目另起一段；更深的条目接在当前段里，每层各自计数。
        while let Some(&(top, _)) = self.list_stack.last() {
            if top > level {
                self.list_stack.pop();
            } else {
                break;
            }
        }
        if level == 1 {
            self.flush_paragraph_of_list();
        }
        let count = match self.list_stack.last_mut() {
            Some((top, count)) if *top == level => {
                *count += 1;
                *count
            }
            _ => {
                self.list_stack.push((level, 1));
                1
            }
        };
        self.list.push(ListEntry {
            level,
            label: if reference_list && level == 1 {
                format!("[{count}] ")
            } else {
                list_label(level, count)
            },
            c,
        });
    }

    /// 一级条目开始时，把上一段（上一个一级条目连同其下级）落下；序号栈保留。
    fn flush_paragraph_of_list(&mut self) {
        if !self.list.is_empty() {
            let items = std::mem::take(&mut self.list);
            self.items.push(Item::List { items });
        }
    }

    fn flush_list(&mut self) {
        self.flush_paragraph_of_list();
        self.list_stack.clear();
        self.abstract_list = [0; 6];
        self.abstract_list_level = 0;
    }

    /// 摘要里的列表前缀：`1.`、`(1)`、`a.`……（原 TeX 输出的口径）。
    fn abstract_prefix(&mut self, level: u8) -> String {
        let index = usize::from(level.clamp(1, 6)) - 1;
        if self.abstract_list_level < level || self.abstract_list_level == 0 {
            for count in &mut self.abstract_list[index..] {
                *count = 0;
            }
        } else {
            for count in &mut self.abstract_list[index + 1..] {
                *count = 0;
            }
        }
        self.abstract_list[index] += 1;
        self.abstract_list_level = level;
        let n = self.abstract_list[index];
        match level {
            1 => format!("{n}. "),
            2 => format!("({n}) "),
            3 => format!("{}. ", (b'a' + ((n - 1) % 26) as u8) as char),
            4 => format!("{}. ", crate::mdx::common::numbering::int_to_roman(n)),
            5 => format!("({}) ", (b'A' + ((n - 1) % 26) as u8) as char),
            _ => format!("{n}) "),
        }
    }
}

/// 正文列表各级的序号（`md2tex.cls` 的 `\setdefaultenum`）。
fn list_label(level: u8, n: usize) -> String {
    crate::mdx::common::numbering::research_list_label(level, n)
}

fn quote_lines(items: &[QuoteItem], render: fn(&[Inline]) -> Vec<Run>) -> Vec<QuoteLine> {
    let mut lines = Vec::with_capacity(items.len());
    let mut list_no = 0;
    for item in items {
        if let QuoteItem::Paragraph(inlines) = item
            && let [Inline::DisplayMath(source)] = inlines.as_slice()
        {
            list_no = 0;
            lines.push(QuoteLine::Math { v: source.clone() });
            continue;
        }
        match item {
            QuoteItem::Source(inlines) => {
                list_no = 0;
                lines.push(QuoteLine::Source { c: render(inlines) });
            }
            QuoteItem::List { content, .. } => {
                list_no += 1;
                lines.push(QuoteLine::List {
                    label: crate::mdx::common::numbering::paren_circled(list_no),
                    c: render(content),
                });
            }
            QuoteItem::Paragraph(inlines) => {
                list_no = 0;
                lines.push(QuoteLine::Par { c: render(inlines) });
            }
        }
    }
    lines
}

fn sole_image(inlines: &[Inline]) -> Option<(&str, &str, Option<&str>)> {
    let meaningful: Vec<&Inline> = inlines
        .iter()
        .filter(|ip| !matches!(ip, Inline::Text(t) if t.trim().is_empty()))
        .collect();
    match meaningful.as_slice() {
        [Inline::Image { alt, url, label }] => Some((alt, url, label.as_deref())),
        _ => None,
    }
}

/// 正文行内片段（列表、引文等强制按行内括号处理）。
fn runs(inlines: &[Inline]) -> Vec<Run> {
    with_parenthesized_kai(runs_mode(inlines, false), true)
}

/// 正文段落与对齐行：整行只有括号内容时括号字号随正文，否则按行内括号处理。
fn line_runs(inlines: &[Inline]) -> Vec<Run> {
    let inline = !crate::mdx::common::inline::line_is_parenthesized_only(inlines);
    with_parenthesized_kai(runs_mode(inlines, false), inline)
}

/// 正文、对齐行与列表共用的括号规则：完整括号及其中文字改排楷体（括号本身也换）。
/// 普通研究模板字号随正文；公文格式研究模板与公文一致：行内四号、整行括号随正文。
/// 与公文助手预览/Word 同口径：只作用于正文类段落，引文、文框、表格不套用。
fn with_parenthesized_kai(runs: Vec<Run>, inline: bool) -> Vec<Run> {
    let mut text = String::new();
    collect_s_text(&runs, &mut text);
    if !text.contains(['（', '(', '【']) {
        return runs;
    }
    let mask = crate::mdx::common::inline::parenthesized_char_mask(&text);
    let mut offset = 0usize;
    rewrite_parenthesized_kai(runs, &mask, &mut offset, inline)
}

fn collect_s_text(runs: &[Run], out: &mut String) {
    for run in runs {
        match run {
            Run::S { v } => out.push_str(v),
            Run::B { c } | Run::I { c } | Run::HK { c } | Run::Paren { c, .. } => {
                collect_s_text(c, out)
            }
            _ => {}
        }
    }
}

fn write_parenthesized_run(out: &mut Vec<Run>, text: String, parenthesized: bool, inline: bool) {
    if text.is_empty() {
        return;
    }
    if parenthesized {
        out.push(Run::Paren {
            c: vec![Run::S { v: text }],
            inline,
        });
    } else {
        out.push(Run::S { v: text });
    }
}

fn rewrite_parenthesized_kai(
    runs: Vec<Run>,
    mask: &[bool],
    offset: &mut usize,
    inline: bool,
) -> Vec<Run> {
    let mut out = Vec::new();
    for run in runs {
        match run {
            Run::S { v } => {
                let count = v.chars().count();
                let slice = &mask[*offset..*offset + count];
                *offset += count;
                let mut piece = String::new();
                let mut parenthesized = false;
                let mut started = false;
                for (ch, inside) in v.chars().zip(slice.iter().copied()) {
                    if started && inside != parenthesized {
                        write_parenthesized_run(
                            &mut out,
                            std::mem::take(&mut piece),
                            parenthesized,
                            inline,
                        );
                    }
                    piece.push(ch);
                    parenthesized = inside;
                    started = true;
                }
                if started {
                    write_parenthesized_run(&mut out, piece, parenthesized, inline);
                }
            }
            Run::B { c } => out.push(Run::B {
                c: rewrite_parenthesized_kai(c, mask, offset, inline),
            }),
            Run::I { c } => out.push(Run::I {
                c: rewrite_parenthesized_kai(c, mask, offset, inline),
            }),
            Run::HK { c } => out.push(Run::HK {
                c: rewrite_parenthesized_kai(c, mask, offset, inline),
            }),
            other => out.push(other),
        }
    }
    out
}

/// 引文（楷体容器）的行内片段：强调片段用 HK（黑体不加粗），其余同正文。
fn container_runs(inlines: &[Inline]) -> Vec<Run> {
    runs_mode(inlines, true)
}

fn runs_mode(inlines: &[Inline], kai_container: bool) -> Vec<Run> {
    runs_mode_context(inlines, kai_container, false)
}

/// `bold` 为真表示已经在加粗片段内：这时行内强调不再另套 I/HK 字面（Word 的
/// push_styled 也是 bold 优先：bold 的叶子用外层正文/容器字体加粗，不换强调字体）。
fn runs_mode_context(inlines: &[Inline], kai_container: bool, bold: bool) -> Vec<Run> {
    let mut out = Vec::with_capacity(inlines.len());
    for ip in inlines {
        out.push(match ip {
            Inline::Text(t) => Run::S { v: t.clone() },
            Inline::ListLabel(label) => Run::ListLabel { v: label.clone() },
            Inline::Bold(children) => {
                if bold {
                    out.extend(runs_mode_context(children, kai_container, true));
                    continue;
                }
                Run::B {
                    c: runs_mode_context(children, kai_container, true),
                }
            }
            Inline::Italic(children) => {
                if bold {
                    out.extend(runs_mode_context(children, kai_container, true));
                    continue;
                }
                out.extend(emphasis_runs(children, kai_container));
                continue;
            }
            Inline::Code(t) => Run::Code { v: t.clone() },
            Inline::Link { text, url } => Run::Link {
                v: text.clone(),
                url: url.clone(),
            },
            Inline::Image { url, .. } => {
                let (src, page) = crate::mdx::common::docx_image::split_pdf_page(url)
                    .map(|(p, page)| (p.to_string(), page))
                    .unwrap_or_else(|_| (url.clone(), None));
                Run::Img { src, page }
            }
            Inline::CrossRef(id) => Run::Ref { id: id.clone() },
            Inline::Citation(keys) => Run::Cite {
                keys: keys.clone(),
                n: false,
            },
            Inline::TextCitation(key) => Run::Cite {
                keys: vec![key.clone()],
                n: true,
            },
            Inline::Footnote(t) => Run::Fn { v: t.clone() },
            Inline::Math(t) => Run::Math {
                v: t.clone(),
                d: false,
            },
            Inline::DisplayMath(t) => Run::Math {
                v: t.clone(),
                d: true,
            },
        });
    }
    out
}

/// 把强调字面只套在同字体的非粗体片段上：强调内部的加粗子段要回到外层字体加粗，
/// 不能被外层 I/HK 的 `text(font: ...)` 罩住继承强调字体（Word/预览均如此）。
fn emphasis_runs(inlines: &[Inline], kai_container: bool) -> Vec<Run> {
    let mut out = Vec::new();
    let mut group: Vec<Run> = Vec::new();
    let flush = |group: &mut Vec<Run>, out: &mut Vec<Run>| {
        if group.is_empty() {
            return;
        }
        let children = std::mem::take(group);
        out.push(if kai_container {
            Run::HK { c: children }
        } else {
            Run::I { c: children }
        });
    };
    for ip in inlines {
        match ip {
            Inline::Bold(_) => {
                flush(&mut group, &mut out);
                out.extend(runs_mode_context(
                    std::slice::from_ref(ip),
                    kai_container,
                    false,
                ));
            }
            Inline::Italic(children) => {
                // 嵌套强调字体相同；其内部若还有加粗，继续交 emphasis_runs 外提。
                out.extend(emphasis_runs(children, kai_container));
            }
            _ => {
                group.extend(runs_mode_context(
                    std::slice::from_ref(ip),
                    kai_container,
                    false,
                ));
            }
        }
    }
    flush(&mut group, &mut out);
    out
}

/// 表格单元格：脚注降为全角括注，行内图片降为替代文字、链接只留文字。
fn cell_runs(inlines: &[Inline]) -> Vec<Run> {
    cell_runs_mode(inlines, false)
}

/// 楷体容器内文（文框正文）的单元格级片段：强调排 HK（黑体不加粗）。
fn box_item_runs(inlines: &[Inline]) -> Vec<Run> {
    cell_runs_mode(inlines, true)
}

fn cell_runs_mode(inlines: &[Inline], kai_container: bool) -> Vec<Run> {
    cell_runs_mode_context(inlines, kai_container, false)
}

fn cell_runs_mode_context(inlines: &[Inline], kai_container: bool, bold: bool) -> Vec<Run> {
    inlines
        .iter()
        .flat_map(|ip| match ip {
            Inline::Footnote(t) => vec![Run::S {
                v: format!("（{t}）"),
            }],
            Inline::Bold(children) => {
                if bold {
                    cell_runs_mode_context(children, kai_container, true)
                } else {
                    vec![Run::B {
                        c: cell_runs_mode_context(children, kai_container, true),
                    }]
                }
            }
            Inline::Italic(children) => {
                if bold {
                    cell_runs_mode_context(children, kai_container, true)
                } else {
                    cell_emphasis_runs(children, kai_container)
                }
            }
            Inline::Image { alt, .. } => vec![Run::S { v: alt.clone() }],
            other => runs_mode_context(std::slice::from_ref(other), kai_container, bold),
        })
        .collect()
}

fn cell_emphasis_runs(inlines: &[Inline], kai_container: bool) -> Vec<Run> {
    let mut out = Vec::new();
    let mut group: Vec<Run> = Vec::new();
    let flush = |group: &mut Vec<Run>, out: &mut Vec<Run>| {
        if group.is_empty() {
            return;
        }
        let children = std::mem::take(group);
        out.push(if kai_container {
            Run::HK { c: children }
        } else {
            Run::I { c: children }
        });
    };
    for ip in inlines {
        match ip {
            Inline::Bold(_) => {
                flush(&mut group, &mut out);
                out.extend(cell_runs_mode_context(
                    std::slice::from_ref(ip),
                    kai_container,
                    false,
                ));
            }
            Inline::Italic(children) => out.extend(cell_emphasis_runs(children, kai_container)),
            _ => {
                group.extend(cell_runs_mode_context(
                    std::slice::from_ref(ip),
                    kai_container,
                    false,
                ));
            }
        }
    }
    flush(&mut group, &mut out);
    out
}

fn push_plain_s(out: &mut Vec<Run>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Run::S { v }) = out.last_mut() {
        v.push_str(text);
    } else {
        out.push(Run::S {
            v: text.to_string(),
        });
    }
}

/// 拍平强调 / 加粗 / 代码 / 链接标记为普通文字片段（不套局部字体），行内公式保留 Math。
fn plain_inline_runs(inlines: &[Inline]) -> Vec<Run> {
    let mut out = Vec::new();
    for ip in inlines {
        match ip {
            Inline::Bold(children) | Inline::Italic(children) => {
                for child in plain_inline_runs(children) {
                    match child {
                        Run::S { v } => push_plain_s(&mut out, &v),
                        other => out.push(other),
                    }
                }
            }
            Inline::Math(source) => out.push(Run::Math {
                v: source.clone(),
                d: false,
            }),
            Inline::DisplayMath(source) => out.push(Run::Math {
                v: source.clone(),
                d: true,
            }),
            other => push_plain_s(
                &mut out,
                &crate::mdx::common::inline::flatten(std::slice::from_ref(other)),
            ),
        }
    }
    out
}

/// 标题、封面题名：行内强调与加粗定界符剥掉、按标题本身字体排；行内公式保留数学片段。
fn heading_runs(text: &str) -> Vec<Run> {
    plain_inline_runs(&crate::mdx::common::inline::parse(text))
}

/// 研究图表题注：沿用原有「只认行内公式，其余照字面」口径（与本项标题修订分开）。
fn caption_runs(text: &str) -> Vec<Run> {
    let inlines = crate::mdx::common::inline::parse(text);
    if !inlines.iter().any(|ip| matches!(ip, Inline::Math(_))) {
        return vec![Run::S {
            v: text.to_string(),
        }];
    }
    inlines
        .iter()
        .map(|ip| match ip {
            Inline::Math(source) => Run::Math {
                v: source.clone(),
                d: false,
            },
            other => Run::S {
                v: crate::mdx::common::inline::flatten(std::slice::from_ref(other)),
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 单元格写了 `<br>`：排版数据按行给出 `lines`，没写的格不带。
    #[test]
    fn table_cell_breaks_are_split_into_lines() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("report.md");
        std::fs::write(
            &input,
            "# 题名\n\n## 第一章\n\n| 单位 | 联系方式 |\n| --- | --- |\n| 办公室 | 张某<br>电话 |\n",
        )
        .unwrap();
        let doc = build(&input).unwrap();
        let table = doc
            .blocks
            .iter()
            .find_map(|item| match item {
                Item::Table(table) => Some(table),
                _ => None,
            })
            .expect("应有表格");
        let cell = table.rows[1][1].as_ref().unwrap();
        assert_eq!(cell.lines.as_ref().map(Vec::len), Some(2));
        assert!(table.rows[1][0].as_ref().unwrap().lines.is_none());
    }

    fn run_text(runs: &[Run]) -> String {
        runs.iter()
            .map(|run| match run {
                Run::S { v } => v.clone(),
                Run::Math { v, .. } => format!("${v}$"),
                other => serde_json::to_value(other)
                    .ok()
                    .and_then(|value| value.get("v").and_then(|v| v.as_str()).map(str::to_string))
                    .unwrap_or_default(),
            })
            .collect()
    }

    #[test]
    fn official_title_uses_the_document_title_layout() {
        let dir = tempfile::tempdir().unwrap();
        for title in [
            "一二三四五六七八九十一二三四五六七八九十一",
            "关于转发国家互联网信息办公室有关网络安全和信息化工作重点任务实施方案的通知",
            "关于加快构建全市一体化算力网络体系推动高质量发展的若干建议$\\sum_{i=1}^{n} x_i$",
        ] {
            let input = dir.path().join("report.md");
            std::fs::write(
                &input,
                format!("---\n研究模板: official\n---\n\n# {title}\n\n正文。\n"),
            )
            .unwrap();
            let doc = build(&input).unwrap();
            let layout = crate::export::title::official_report_title_layout(title);
            assert_eq!(
                doc.official_title.scale,
                layout.scale_percent as f64 / 100.0,
                "{title}"
            );
            let lines: Vec<String> = doc
                .official_title
                .lines
                .iter()
                .map(|line| run_text(line))
                .collect();
            assert_eq!(lines, layout.lines, "{title}");
        }
    }
}

#[cfg(test)]
mod research_run_consistency_tests {
    use super::*;
    use crate::mdx::common::ast::{QuoteItem, TableSpan};

    fn has_i(runs: &[Run]) -> bool {
        runs.iter().any(|r| match r {
            Run::I { .. } => true,
            Run::B { c } | Run::HK { c } => has_i(c),
            _ => false,
        })
    }

    fn has_b(runs: &[Run]) -> bool {
        runs.iter().any(|r| match r {
            Run::B { .. } => true,
            Run::I { c } | Run::HK { c } => has_b(c),
            _ => false,
        })
    }

    fn has_hk(runs: &[Run]) -> bool {
        runs.iter().any(|r| match r {
            Run::HK { .. } => true,
            Run::B { c } | Run::I { c } => has_hk(c),
            _ => false,
        })
    }

    fn s_text(runs: &[Run]) -> String {
        runs.iter()
            .filter_map(|r| match r {
                Run::S { v } => Some(v.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn headings_cover_and_header_and_kai_containers_map_runs_by_rule() {
        let h = heading_runs("基本*概念*与**加粗** $x$");
        assert!(
            !has_i(&h) && !has_b(&h),
            "标题强调/加粗拍平为标题普通文字：{h:?}"
        );
        assert_eq!(s_text(&h), "基本概念与加粗 ");
        assert!(
            h.iter()
                .any(|r| matches!(r, Run::Math { v, .. } if v == "x")),
            "公式保留 Math run"
        );

        let header = plain_inline_runs(&crate::mdx::common::inline::parse("_要点_与*其它*"));
        assert!(header.iter().all(|r| matches!(r, Run::S { .. })));
        assert_eq!(s_text(&header), "要点与其它");

        let inlines = crate::mdx::common::inline::parse("底*强调*与**加粗**");
        let normal = cell_runs(&inlines);
        assert!(has_i(&normal) && !has_hk(&normal));
        let container = cell_runs_mode(&inlines, true);
        assert!(
            !has_i(&container),
            "楷体容器内不再出现 i run：{container:?}"
        );
        assert!(has_hk(&container) && has_b(&container), "{container:?}");
        let cite = container_runs(&inlines);
        assert!(has_hk(&cite) && !has_i(&cite));

        let dir = tempfile::tempdir().unwrap();
        let mut b = Builder::new(dir.path());
        let spans = [TableSpan {
            row: 1,
            column: 0,
            row_span: 1,
            column_span: 2,
        }];
        let rows = vec![
            vec!["_表头_".to_string(), "数值".to_string()],
            vec!["组内*强调*".to_string(), String::new()],
        ];
        b.table(&rows, &spans, 1, true, None);
        let items = b.finish().0;
        let Item::Table(t) = &items[0] else {
            panic!("table item")
        };
        let header_cell = t.rows[0][0].as_ref().unwrap();
        assert!(
            !has_i(&header_cell.c) && !has_hk(&header_cell.c) && s_text(&header_cell.c) == "表头"
        );
        let group_cell = t.rows[1][0].as_ref().unwrap();
        assert!(group_cell.kai);
        assert!(
            has_hk(&group_cell.c) && !has_i(&group_cell.c),
            "分组行强调用 HK：{:?}",
            group_cell.c
        );

        let mut b2 = Builder::new(dir.path());
        b2.quote(
            &QuoteKind::Citation,
            &[QuoteItem::Paragraph(crate::mdx::common::inline::parse(
                "引*强*",
            ))],
        );
        b2.quote(
            &QuoteKind::Box {
                name: "案例".into(),
                title: crate::mdx::common::inline::parse("框*题*"),
            },
            &[QuoteItem::Paragraph(crate::mdx::common::inline::parse(
                "框*文*",
            ))],
        );
        let items2 = b2.finish().0;
        let Item::Quote { items } = &items2[0] else {
            panic!("quote")
        };
        let QuoteLine::Par { c } = &items[0] else {
            panic!("par")
        };
        assert!(has_hk(c) && !has_i(c));
        let Item::Box {
            title,
            items: box_items,
            ..
        } = &items2[1]
        else {
            panic!("box")
        };
        assert!(title.iter().all(|r| matches!(r, Run::S { .. })) && s_text(title) == "框题");
        let QuoteLine::Par { c: bc } = &box_items[0] else {
            panic!("box par")
        };
        assert!(has_hk(bc) && !has_i(bc));
    }

    #[test]
    fn bold_inside_emphasis_uses_outer_font_not_emphasis_font() {
        let body = runs(&crate::mdx::common::inline::parse("*斜 **粗** 尾*"));
        assert!(matches!(body.first(), Some(Run::I { .. })), "{body:?}");
        assert!(matches!(body.get(1), Some(Run::B { .. })), "{body:?}");
        assert!(matches!(body.last(), Some(Run::I { .. })), "{body:?}");
        assert!(
            body.iter()
                .filter(|run| matches!(run, Run::I { .. }))
                .count()
                == 2,
            "粗体必须被外提到 I 之外，不能继承楷体字面：{body:?}"
        );

        let cell = cell_runs_mode(&crate::mdx::common::inline::parse("*斜 **粗** 尾*"), true);
        assert!(matches!(cell.first(), Some(Run::HK { .. })), "{cell:?}");
        assert!(matches!(cell.get(1), Some(Run::B { .. })), "{cell:?}");
        assert!(matches!(cell.last(), Some(Run::HK { .. })), "{cell:?}");
        assert!(
            cell.iter()
                .find_map(|run| match run {
                    Run::B { c } => Some(c),
                    _ => None,
                })
                .is_some_and(|c| !has_hk(c)),
            "容器内粗体也不能被 HK 罩住：{cell:?}"
        );
    }

    #[test]
    fn body_parentheses_use_kai_like_gongwen() {
        fn all_text(runs: &[Run]) -> String {
            runs.iter()
                .map(|run| match run {
                    Run::S { v } => v.clone(),
                    Run::B { c } | Run::I { c } | Run::HK { c } | Run::Paren { c, .. } => {
                        all_text(c)
                    }
                    _ => String::new(),
                })
                .collect()
        }
        fn paren_texts(runs: &[Run]) -> Vec<(String, bool)> {
            runs.iter()
                .flat_map(|run| match run {
                    Run::Paren { c, inline } => vec![(all_text(c), *inline)],
                    Run::B { c } | Run::I { c } | Run::HK { c } => paren_texts(c),
                    _ => Vec::new(),
                })
                .collect()
        }
        let body = runs(&crate::mdx::common::inline::parse("正文（附注）结束。"));
        assert_eq!(all_text(&body), "正文（附注）结束。");
        assert_eq!(
            paren_texts(&body),
            [("（附注）".to_string(), true)],
            "{body:?}"
        );

        // 整行只有括号内容时走独立行，模板在公文格式下字号随正文。
        let standalone = line_runs(&crate::mdx::common::inline::parse("（附注）"));
        assert_eq!(
            paren_texts(&standalone),
            [("（附注）".to_string(), false)],
            "{standalone:?}"
        );
        // 列表即使内容只有括号也按行内处理。
        let list = runs(&crate::mdx::common::inline::parse("（附注）"));
        assert_eq!(
            paren_texts(&list),
            [("（附注）".to_string(), true)],
            "{list:?}"
        );

        // 括号跨过加粗节点时仍整段标成楷体（加粗保留在原字面内）。
        let crossed = runs(&crate::mdx::common::inline::parse("正文（**重点**内容）"));
        assert!(has_b(&crossed), "{crossed:?}");
        assert_eq!(all_text(&crossed), "正文（重点内容）");
        assert_eq!(
            paren_texts(&crossed),
            [
                ("（".to_string(), true),
                ("重点".to_string(), true),
                ("内容）".to_string(), true),
            ],
            "{crossed:?}"
        );

        // 引文（楷体容器）沿用自身版式，不套正文括号规则。
        let container = container_runs(&crate::mdx::common::inline::parse("引（附注）"));
        assert!(!has_i(&container), "{container:?}");
        assert!(paren_texts(&container).is_empty(), "{container:?}");
    }
}
