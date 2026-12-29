//! 研究报告 → docx pipeline。
//!
//! 视觉布局对齐 `resources/research/md2tex.cls` 与 `template.tex`：
//! - 第 1 页 封面：各块用锚定页面的图文框按 `cover::layout` 的毫米数定位，
//!   与 `template.tex` 的 TikZ 封面同一张网格；末尾翻页
//! - 之后 版本变更记录（不进 TOC，由 `<!-- [版本变更记录] -->` 触发）
//! - 之后 摘要 / 正文 / 附录，按 `<!-- [...] -->` 标记切换 emitter 模式
//! - 目录：只在出现 `<!-- [目录] -->` 时排，排在标记所在的位置：居中二号黑体
//!   "目录" + TOC 域（dirty，打开时更新）；整篇只排一次
//!
//! 页码对齐 `md2tex.cls`：页脚居中"— N —"，封面不编页码。全文按目录切成
//! 几个分节（见 [`paginate`]），各节自带页脚与起始页码：
//! - 目录单用大写罗马页码 I、II、III；
//! - 目录插在摘要与正文之间时，摘要单用小写罗马页码 i、ii、iii，正文从 1 起；
//! - 其余情况正文用阿拉伯页码，目录前后接着数，目录页不占正文页号。
//!
//! 章节编号：H2 → "第X章 Y"、H3 → "X.Y Z"、H4 → "X.Y.Z W"，附录章节
//! 切换为 "附录 A / 附录 B / ..."。
//!
//! Heading1/2/3 样式在 styles.xml 中显式注册，并设 outline_lvl 0/1/2，让
//! Word 打开时 `TOC` 字段（`TOC \o "1-3"`）能扫描到全部条目；否则单独给段落
//! 挂 `pStyle="Heading1"` 但 styles.xml 里没有该样式定义，TOC 会是空的。

use anyhow::{Context, Result};
use docx_rs::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::document::table::{TableSpan, cell_lines, span_at};
use crate::mdx::common::ast::{Block, Inline, LineAlign, MarkerKind, QuoteItem, QuoteKind};
use crate::mdx::common::front_matter::{self, Metadata};
use crate::mdx::common::numbering::{
    number_to_uppercase_letter, quote_list_prefix, research_list_label,
};
use crate::mdx::common::table_layout::{
    ColumnAlignment, analyze_table, cell_alignment, to_docx_grid,
};
#[cfg(test)]
use crate::mdx::parser;

mod cover_styles;

// ===== 字体（与 LaTeX md2tex.cls 一致；用户须装相应字体，否则 Word 端字体回退） =====
const FONT_TITLE: &str = "FZXiaoBiaoSong-B05"; // 方正小标宋简体
const FONT_HEAD: &str = "FZHei-B01"; // 方正黑体
const FONT_BODY: &str = "FZShuSong-Z01"; // 方正书宋（仿宋类）
const FONT_KAI: &str = "FZKai-Z03"; // 方正楷体（行内强调用）

// ===== 字号（半磅 half-points，1pt = 2hp） =====
// LaTeX 模板中常用字号：
//   一号 = 26pt = 52hp（封面标题）
//   二号 = 22pt = 44hp（章 / 目录标题）
//   三号 = 16pt = 32hp（节标题 / 单位）
//   四号 = 14pt = 28hp（子节标题 / 日期 / "公开"）
//   小四 ≈ 12pt = 24hp
//   normalsize 14bp ≈ 14pt = 28hp（正文）
const SIZE_PART: usize = 48; // part：小一，对齐 md2tex.cls 的 \ctexset{part}
const SIZE_HEAD1: usize = 44; // chapter / 摘要 / 附录 / 目录 / 版本变更记录
const SIZE_HEAD2: usize = 32; // section
const SIZE_HEAD3: usize = 28; // subsection / 日期 / 公开
const SIZE_BODY: usize = 28; // 正文，对齐 LaTeX 14bp

// ===== 行距 / 间距 (单位 twips，1pt = 20twips) =====
// LaTeX 正文 24pt 行距 → 480twips；line_rule=AtLeast 保大字符不溢出
const LINE_BODY: i32 = 480;
const LINE_HEAD: i32 = 600; // 30pt，章标题留白
// 段前/段后 (twips)
const SPACING_BEFORE_CHAPTER: u32 = 480;
/// 部分标题排在页面上部三分之一处（LaTeX 的 \part 页是竖向居中的，Word 近似处理）
const SPACING_BEFORE_PART: u32 = 4800;
const SPACING_AFTER_CHAPTER: u32 = 480;
const SPACING_BEFORE_SECTION: u32 = 240;
const SPACING_AFTER_SECTION: u32 = 120;

// ===== 页面边距 (twips, 1mm = 56.6929 twips) =====
// LaTeX geometry: top=37mm, left=28mm, width=156mm, height=225mm（A4 = 210×297mm）
const PAGE_TOP: i32 = 2098; // 37 mm
const PAGE_BOTTOM: i32 = 1984; // 35 mm
const PAGE_LEFT: i32 = 1587; // 28 mm
const PAGE_RIGHT: i32 = 1474; // 26 mm
const PAGE_FOOTER: i32 = 1588; // 页脚距页面下沿 28 mm，与公文 docx 一致
const SIZE_FOOTER: usize = 28; // 页码四号，对齐 md2tex.cls
/// 版心宽 156 mm（A4 减左右边距 28 / 26 mm），插图宽度按它的比例给，
/// 见 `figure_size`。
const TEXT_WIDTH_EMU: u32 = (crate::document::figure_size::TEXT_WIDTH_MM * 36_000.0) as u32;
const MAX_INLINE_IMAGE_WIDTH_EMU: u32 = 1_800_000;
const TABLE_CONTENT_WIDTH_TWIPS: usize = 8_844; // 156 mm

// 公文格式（正文按普通公文排版）是整篇一次导出的线程级开关，与宿主 docx 的
// LeaderScope 同一做法：只在 build_docx 期间挂着，结束后恢复，不影响其他转换。
thread_local! {
    static OFFICIAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct OfficialScope(bool);

impl OfficialScope {
    fn enter(on: bool) -> Self {
        let previous = OFFICIAL.replace(on);
        Self(previous)
    }
}

impl Drop for OfficialScope {
    fn drop(&mut self) {
        OFFICIAL.set(self.0);
    }
}

fn official() -> bool {
    OFFICIAL.get()
}

/// 公文格式的正文/表格/标题字体；研究报告默认仍是 mdx 原有字体。
fn body_font() -> &'static str {
    if official() {
        "仿宋_GB2312"
    } else {
        FONT_BODY
    }
}

fn head_font() -> &'static str {
    if official() { "黑体" } else { FONT_HEAD }
}

fn kai_font() -> &'static str {
    if official() {
        "楷体_GB2312"
    } else {
        FONT_KAI
    }
}

/// 正文与层级标题字号（半磅）：公文格式三号 16pt，研究报告 14pt。
fn body_size() -> usize {
    if official() { 32 } else { SIZE_BODY }
}

/// 公文格式固定行距 577 缇（28.98pt，与普通公文一致）；研究报告 480 缇。
fn body_line() -> i32 {
    if official() { 577 } else { LINE_BODY }
}

fn body_line_rule() -> LineSpacingType {
    if official() {
        LineSpacingType::Exact
    } else {
        LineSpacingType::AtLeast
    }
}

fn first_line_indent() -> i32 {
    if official() { 640 } else { 560 }
}

fn font_set(name: &str) -> RunFonts {
    RunFonts::new()
        .ascii(name)
        .hi_ansi(name)
        .east_asia(name)
        .cs(name)
}

/// 由宿主先把正文（frontmatter 之后）按自己的规则解析成块序列，与
/// [`crate::mdx::typst_research::build_with_block_builder`] 同一个钩子：Word 与 PDF
/// 的普通段落、列表因此出自同一套解析；列表编号走 `Inline::ListLabel`，按普通文字排。
pub fn run_with_block_builder(
    input: &Path,
    output: &Path,
    build_blocks: impl FnOnce(&str) -> Vec<Block>,
) -> Result<()> {
    let input_kind = crate::mdx::input::classify(input)?;
    let raw = crate::mdx::input::collect_raw(input)?;
    let (metadata, content) = front_matter::parse(&raw);
    let content = crate::mdx::input::strip_horizontal_rules(&content);

    println!("正在转换: {}", input.display());

    let image_base_dir = match input_kind {
        crate::mdx::input::InputKind::Directory => input.to_path_buf(),
        crate::mdx::input::InputKind::File => {
            input.parent().unwrap_or(Path::new(".")).to_path_buf()
        }
    };

    let docx = build_docx(&build_blocks(&content), &metadata, image_base_dir);

    let bytes = crate::export::pack_docx(docx.build()).context("生成内存 DOCX 失败")?;
    crate::memory_io::write_output(output, &bytes)?;
    Ok(())
}

/// 封面 → 版本变更记录 → 主体，最后按目录分节、配页码。
fn build_docx(blocks: &[Block], metadata: &Metadata, image_base_dir: PathBuf) -> Docx {
    let official = matches!(
        metadata.template.as_deref().map(str::trim),
        Some("official" | "公文" | "公文格式" | "gongwen")
    );
    let _scope = OfficialScope::enter(official);
    let split = split_blocks(blocks);
    let cover_title = metadata.title.as_deref().or(split.title.as_deref());

    let mut docx = base_docx();
    docx = register_styles(docx);
    let mut skipped_report_title = false;
    let chapters: Vec<String> = split
        .main
        .iter()
        .filter_map(|b| {
            let Block::Heading { level, text, .. } = b else {
                return None;
            };
            if !matches!(*level, 1 | 2) || text.trim() == "版本变更记录" {
                return None;
            }
            if *level == 1
                && !skipped_report_title
                && split.title.as_deref().map(str::trim) == Some(text.trim())
            {
                skipped_report_title = true;
                return None;
            }
            Some(heading_plain_text(text))
        })
        .take(5)
        .collect();
    docx = add_cover(docx, cover_title, metadata, &chapters);
    let cover_end = docx.document.children.len();

    if !split.changelog.is_empty() {
        docx = add_changelog(docx, &split.changelog, &image_base_dir);
    }

    let mut emitter = MainEmitter::with_image_base(image_base_dir);
    emitter.heading_numbering = metadata.heading_numbering.unwrap_or_default();
    if official {
        emitter.official_title = metadata
            .title
            .clone()
            .or_else(|| split.title.clone())
            .map(|title| title.trim().to_string())
            .filter(|title| !title.is_empty());
        emitter.official_subtitle = metadata
            .subtitle
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let security =
            crate::research::cover::security_label(metadata.security.as_deref().unwrap_or("公开"));
        emitter.official_security = if security.is_empty() {
            None
        } else {
            Some(match metadata.security_years.as_deref() {
                Some(years) if !years.trim().is_empty() => format!("{security}★{}", years.trim()),
                _ => security.to_string(),
            })
        };
    }
    // 公文格式：目录固定在正文之前；摘要等区段排在目录页之后。
    let mut main = split.main;
    if official && let Some(position) = main.iter().position(|b| matches!(b, Block::Toc)) {
        let toc = main.remove(position);
        main.insert(0, toc);
    }
    if official {
        emitter.official_attachment_names = crate::mdx::common::attachments::names(&main);
        emitter.official_attachment_total = main
            .iter()
            .filter(|block| matches!(block, Block::Marker(MarkerKind::Attachment)))
            .count();
    }
    docx = emitter.emit_all(docx, &main);
    let front = if official {
        false
    } else {
        crate::mdx::common::ast::toc_follows_abstract(blocks)
    };
    paginate(docx, cover_end, emitter.toc_range, front)
}

// ============================================================
// 切分：标题 + 版本变更记录 + 主体
// ============================================================

struct SplitBlocks {
    title: Option<String>,
    changelog: Vec<Block>,
    main: Vec<Block>,
}

#[derive(PartialEq, Eq, Copy, Clone)]
enum Bucket {
    Main,
    Changelog,
}

fn split_blocks(blocks: &[Block]) -> SplitBlocks {
    let mut title: Option<String> = None;
    let mut changelog = Vec::new();
    let mut main = Vec::new();
    let mut bucket = Bucket::Main;
    // 报告题名只认正文区段里的 `#`（与 tex 的 merger 同一口径）：
    // 摘要、附录、部分等区段里的 `#` 各有归属
    let mut in_body = true;

    for b in blocks {
        if let Block::Marker(kind) = b {
            in_body = *kind == MarkerKind::Body;
        }
        match b {
            Block::Heading { level: 1, text, .. } if title.is_none() && in_body => {
                title = Some(text.clone());
            }
            Block::Marker(MarkerKind::Changelog) => {
                bucket = Bucket::Changelog;
            }
            // 目录不属于任何区段，总在主体里按原位置排
            Block::Toc => main.push(b.clone()),
            Block::Marker(MarkerKind::Body)
            | Block::Marker(MarkerKind::Abstract)
            | Block::Marker(MarkerKind::Appendix)
            | Block::Marker(MarkerKind::Attachment)
            | Block::Marker(MarkerKind::Reference)
            | Block::Marker(MarkerKind::Part) => {
                bucket = Bucket::Main;
                main.push(b.clone());
            }
            _ => match bucket {
                Bucket::Main => main.push(b.clone()),
                Bucket::Changelog => changelog.push(b.clone()),
            },
        }
    }
    SplitBlocks {
        title,
        changelog,
        main,
    }
}

// ============================================================
// 文档默认 / 页面 / 样式
// ============================================================

fn base_docx() -> Docx {
    Docx::new()
        .page_margin(page_margin())
        .default_fonts(font_set(body_font()))
        .default_size(body_size())
        .default_line_spacing(
            LineSpacing::new()
                .line(body_line())
                .line_rule(body_line_rule()),
        )
}

/// 注册 Heading1/2/3 样式到 styles.xml。
///
/// `TOC \o "1-3"` 字段会扫描 styleId 为 Heading1/2/3 的段落，或 outlineLvl
/// 为 0/1/2 的段落。两者同时设置最稳妥。
fn register_styles(docx: Docx) -> Docx {
    if official() {
        // 公文格式：标题层级用普通公文的 黑体/楷体/仿宋，进出目录的 Heading 样式
        // 仍设 outline_lvl 0/1/2，Word 的 TOC 域照样能扫到。
        let heading = |id: &str, name: &str, font: &str, bold: bool, level: usize| {
            let style = Style::new(id, StyleType::Paragraph)
                .name(name)
                .based_on("Normal")
                .next("Normal")
                .fonts(font_set(font))
                .size(body_size())
                .align(AlignmentType::Left)
                .indent(Some(0), Some(SpecialIndentType::FirstLine(640)), None, None)
                .line_spacing(
                    LineSpacing::new()
                        .line(577)
                        .line_rule(LineSpacingType::Exact),
                )
                .outline_lvl(level)
                .ui_priority(9)
                .q_format(true);
            if bold { style.bold() } else { style }
        };
        let h1 = heading("Heading1", "heading 1", "黑体", false, 0);
        let h2 = heading("Heading2", "heading 2", "楷体_GB2312", false, 1);
        let h3 = heading("Heading3", "heading 3", "仿宋_GB2312", true, 2);
        return docx.add_style(h1).add_style(h2).add_style(h3);
    }
    let h1 = Style::new("Heading1", StyleType::Paragraph)
        .name("heading 1")
        .based_on("Normal")
        .next("Normal")
        .fonts(font_set(FONT_HEAD))
        .size(SIZE_HEAD1)
        .bold()
        .align(AlignmentType::Center)
        .line_spacing(
            LineSpacing::new()
                .before(SPACING_BEFORE_CHAPTER)
                .after(SPACING_AFTER_CHAPTER)
                .line(LINE_HEAD)
                .line_rule(LineSpacingType::AtLeast),
        )
        .outline_lvl(0)
        .ui_priority(9)
        .q_format(true);

    let h2 = Style::new("Heading2", StyleType::Paragraph)
        .name("heading 2")
        .based_on("Normal")
        .next("Normal")
        .fonts(font_set(FONT_HEAD))
        .size(SIZE_HEAD2)
        .bold()
        .align(AlignmentType::Left)
        // titlespacing{\section}{2em}{0pt}{0pt}：左缩进 2em
        .indent(None, None, None, Some(200))
        .line_spacing(
            LineSpacing::new()
                .before(SPACING_BEFORE_SECTION)
                .after(SPACING_AFTER_SECTION)
                .line(LINE_BODY)
                .line_rule(LineSpacingType::AtLeast),
        )
        .outline_lvl(1)
        .ui_priority(9)
        .q_format(true);

    let h3 = Style::new("Heading3", StyleType::Paragraph)
        .name("heading 3")
        .based_on("Normal")
        .next("Normal")
        .fonts(font_set(FONT_HEAD))
        .size(SIZE_HEAD3)
        .bold()
        .align(AlignmentType::Left)
        .indent(None, None, None, Some(200))
        .line_spacing(
            LineSpacing::new()
                .before(SPACING_BEFORE_SECTION)
                .after(SPACING_AFTER_SECTION)
                .line(LINE_BODY)
                .line_rule(LineSpacingType::AtLeast),
        )
        .outline_lvl(2)
        .ui_priority(9)
        .q_format(true);

    docx.add_style(h1).add_style(h2).add_style(h3)
}

// ============================================================
// 封面
// ============================================================

fn add_cover(docx: Docx, title: Option<&str>, metadata: &Metadata, chapters: &[String]) -> Docx {
    use crate::models::{ResearchCoverStyle, ResearchTemplate};
    let style = ResearchCoverStyle::from_key(metadata.cover_style.as_deref().unwrap_or("auto"));
    let body_template = match metadata.template.as_deref().map(str::trim) {
        Some("terminal" | "研究终端") => ResearchTemplate::Terminal,
        Some("official" | "公文" | "公文格式" | "gongwen") => ResearchTemplate::Official,
        _ => ResearchTemplate::Classic,
    };
    let resolved = style.resolve(body_template);
    match resolved {
        ResearchCoverStyle::Auto | ResearchCoverStyle::Classic | ResearchCoverStyle::Terminal => {
            add_cover_classic(docx, title, metadata, resolved)
        }
        other => {
            let mut docx = docx;
            cover_styles::add_new_cover(&mut docx, title, metadata, chapters, other);
            docx
        }
    }
}

fn add_cover_classic(
    mut docx: Docx,
    title: Option<&str>,
    metadata: &Metadata,
    style: crate::models::ResearchCoverStyle,
) -> Docx {
    use crate::research::cover::{self, Family, layout as l};

    let title_text = title.unwrap_or("研究报告");
    let doc_type = metadata.doc_type.as_deref().unwrap_or("研究报告");
    let family = Family::of(doc_type);
    let security = cover::security_label(metadata.security.as_deref().unwrap_or("公开"));
    let security = match metadata.security_years.as_deref() {
        Some(years) if !security.is_empty() => format!("{security}★{years}"),
        _ => security.to_string(),
    };
    let version = metadata.version.as_deref().and_then(cover::version_mark);
    let institution = metadata.institution.as_deref().unwrap_or("某某单位");
    let date = metadata
        .date
        .as_deref()
        .map(cover::chinese_date)
        .unwrap_or_else(|| {
            let now = jiff::ZonedDateTime::now();
            let date = now.date();
            cover::chinese_date(&format!("{}年{}月", date.year(), date.month()))
        });

    // 封面各块都是锚定页面的图文框（framePr），按距页顶的毫米数定位，与 TeX
    // 模板的 TikZ 坐标同一组数；题名换几行都不会把落款往下推。
    let text_run = |text: &str, font: &str, pt: f32| {
        Run::new()
            .add_text(text)
            .fonts(font_set(font))
            .size(half_points(pt))
    };
    let centered = |run: Run, y: f32, pt: f32| {
        framed(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(pt * 1.3))
                .add_run(run),
            l::SIDE,
            y,
            l::TEXT_WIDTH,
        )
    };

    // 密级（左，三号）与编号（右，小四）：同一框内用右对齐制表位分开。
    let mut meta_line = Paragraph::new()
        .align(AlignmentType::Left)
        .line_spacing(exact_line(l::SECURITY_PT.max(l::META_PT) * 1.3))
        .add_tab(
            Tab::new()
                .val(TabValueType::Right)
                .pos(mm_to_twips(l::TEXT_WIDTH) as usize),
        );
    if !security.is_empty() {
        meta_line = meta_line.add_run(text_run(&security, FONT_HEAD, l::SECURITY_PT));
    }
    if let Some(number) = metadata.doc_number.as_deref() {
        meta_line = meta_line.add_run(Run::new().add_tab()).add_run(text_run(
            &format!("编号：{number}"),
            FONT_HEAD,
            l::META_PT,
        ));
    }
    docx = docx.add_paragraph(framed(meta_line, l::SIDE, l::META_TOP, l::TEXT_WIDTH));

    // 文种：黑体小二，字距半字。
    docx = docx.add_paragraph(centered(
        text_run(doc_type, FONT_HEAD, l::TYPE_PT)
            .character_spacing((l::TYPE_PT * l::TYPE_TRACKING_EM * 20.0).round() as i32),
        l::TYPE_TOP,
        l::TYPE_PT,
    ));

    if let Some(ident) = metadata.ident.as_deref() {
        docx = docx.add_paragraph(centered(
            text_run(ident, FONT_BODY, l::IDENT_PT),
            l::IDENT_TOP,
            l::IDENT_PT,
        ));
    }

    // 反线：项目类单线，研究类一粗一细。
    docx = docx.add_paragraph(rule(l::RULE_TOP, 12, "000000", l::TEXT_WIDTH, l::SIDE));
    if !family.is_project() {
        docx = docx.add_paragraph(rule(
            l::RULE_TOP + l::RULE_THICK + l::RULE_GAP,
            4,
            "000000",
            l::TEXT_WIDTH,
            l::SIDE,
        ));
    }

    // 题名、稿次、外文原题落在同一个框里，顺序排下，间距同 TeX。
    let title_frame = |p: Paragraph| framed(p, l::SIDE + 5.0, l::TITLE_TOP, l::TEXT_WIDTH - 10.0);
    // 题名按宿主算好的分行排，行间用行内换行，整段仍在同一个图文框里。
    let mut title_paragraph = Paragraph::new()
        .align(AlignmentType::Center)
        .line_spacing(exact_line(l::TITLE_PT * l::TITLE_LEADING));
    let clean_title = heading_plain_text(title_text);
    let title_scale = cover::title_scale_for(
        style,
        &clean_title,
        metadata.title_lines.as_deref(),
        metadata.title_scale,
    );
    let stretch = (title_scale < 1.0).then_some((title_scale * 100.0).round() as i32);
    for (index, line) in cover::title_lines(&clean_title, metadata.title_lines.as_deref())
        .iter()
        .enumerate()
    {
        if index > 0 {
            title_paragraph =
                title_paragraph.add_run(Run::new().add_break(BreakType::TextWrapping));
        }
        let mut run = text_run(line, FONT_TITLE, l::TITLE_PT);
        if let Some(stretch) = stretch {
            run = run.stretch(stretch);
        }
        title_paragraph = title_paragraph.add_run(run);
    }
    docx = docx.add_paragraph(title_frame(title_paragraph));
    let gap = mm_to_twips(l::TITLE_GAP) as u32;
    if let Some(version) = version.as_deref() {
        docx = docx.add_paragraph(title_frame(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(l::VERSION_PT * 1.3).before(gap))
                .add_run(text_run(version, FONT_BODY, l::VERSION_PT)),
        ));
    }
    if let Some(original) = metadata.original_title.as_deref() {
        docx = docx.add_paragraph(title_frame(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(l::ORIGINAL_PT * 1.35).before(gap))
                .add_run(
                    Run::new()
                        .add_text(original)
                        .fonts(font_set("Times New Roman"))
                        .size(half_points(l::ORIGINAL_PT))
                        .italic(),
                ),
        ));
    }

    match family.stage() {
        // 项目类：四格阶段条，每格一个框，顶边框当横线。
        Some(stage) => {
            let cell = (l::TEXT_WIDTH - 3.0 * l::STAGE_GAP) / 4.0;
            for (index, name) in cover::PROJECT_STAGES.iter().enumerate() {
                let on = index == stage;
                let x = l::SIDE + index as f32 * (cell + l::STAGE_GAP);
                let (size, color) = if on { (18, "000000") } else { (4, "A6A6A6") };
                let mut run = text_run(name, FONT_HEAD, l::STAGE_PT).character_spacing(25);
                if !on {
                    run = run.color("8C8C8C");
                }
                let mut p = Paragraph::new()
                    .align(AlignmentType::Center)
                    .line_spacing(exact_line(l::STAGE_PT * 1.3))
                    .add_run(run);
                p.property = p.property.clone().set_borders(
                    ParagraphBorders::with_empty().set(
                        ParagraphBorder::new(ParagraphBorderPosition::Top)
                            .val(BorderType::Single)
                            .size(size)
                            .space(4)
                            .color(color),
                    ),
                );
                docx = docx.add_paragraph(framed(p, x, l::STAGE_TOP, cell));
            }
        }
        // 研究类：署名行。
        None => {
            if let Some(byline) = metadata.byline.as_deref() {
                // 编译、审校之间的空格统一成一字空（全角空格）。
                let byline = byline
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join("\u{3000}");
                docx = docx.add_paragraph(centered(
                    text_run(&byline, FONT_BODY, l::BYLINE_PT),
                    l::BYLINE_TOP,
                    l::BYLINE_PT,
                ));
            }
        }
    }

    // 落款：单位黑体三号，日期宋体小三，同框上下排。
    docx = docx.add_paragraph(centered(
        text_run(institution, FONT_HEAD, l::ORG_PT).character_spacing(40),
        l::ORG_TOP,
        l::ORG_PT,
    ));
    let mut date_line = centered(
        text_run(&date, FONT_BODY, l::DATE_PT),
        l::ORG_TOP,
        l::DATE_PT,
    );
    date_line = date_line
        .line_spacing(exact_line(l::DATE_PT * 1.3).before(mm_to_twips(l::DATE_GAP) as u32));
    docx = docx.add_paragraph(date_line);

    // 封面自成一节，翻页靠分节符（见 [`paginate`]），这里不再另加分页符，
    // 否则封面后会多出一张白页。
    docx
}

fn mm_to_twips(mm: f32) -> i32 {
    (mm * 1440.0 / 25.4).round() as i32
}

fn half_points(pt: f32) -> usize {
    (pt * 2.0).round() as usize
}

fn exact_line(pt: f32) -> LineSpacing {
    LineSpacing::new()
        .before(0)
        .after(0)
        .line((pt * 20.0).round() as i32)
        .line_rule(LineSpacingType::Exact)
}

/// 把段落放进锚定页面的图文框：左上角距页面左、上边 `x`、`y` 毫米，宽 `w` 毫米。
/// 相邻段落的框属性完全相同时 Word 把它们并进同一个框，题名块就靠这一点顺排。
fn framed(mut p: Paragraph, x: f32, y: f32, w: f32) -> Paragraph {
    p.property = p.property.clone().frame_property(
        FrameProperty::new()
            .h_anchor("page")
            .v_anchor("page")
            .x(mm_to_twips(x))
            .y(mm_to_twips(y))
            .width(mm_to_twips(w) as u32)
            .wrap("around"),
    );
    p
}

/// 通栏横线：空段落的顶边框，行高压到 1 pt。`size` 以 1/8 pt 计。
fn rule(y: f32, size: usize, color: &str, width: f32, x: f32) -> Paragraph {
    let mut p = Paragraph::new()
        .line_spacing(exact_line(1.0))
        .add_run(Run::new().add_text("").size(2));
    p.property = p.property.clone().set_borders(
        ParagraphBorders::with_empty().set(
            ParagraphBorder::new(ParagraphBorderPosition::Top)
                .val(BorderType::Single)
                .size(size)
                .space(0)
                .color(color),
        ),
    );
    framed(p, x, y, width)
}

// ============================================================
// 目录
// ============================================================

/// 目录页：标题 + TOC 域。由 `<!-- [目录] -->` 触发，排在标记所在位置；
/// 前后翻页交给分节符（见 [`paginate`]）。
///
/// TOC 域直接写成段落里的域代码，不用 `TableOfContents`：后者是文档级
/// 元素，放不进 `Section`，目录又必须单独成节才能单用罗马页码。
fn add_toc(mut docx: Docx) -> Docx {
    // "目录"标题（不带 Heading 样式，避免自引用）
    docx = docx.add_paragraph(if official() {
        official_centered_heading("目  录")
    } else {
        Paragraph::new()
            .align(AlignmentType::Center)
            .line_spacing(
                LineSpacing::new()
                    .before(0)
                    .after(SPACING_AFTER_CHAPTER)
                    .line(LINE_HEAD)
                    .line_rule(LineSpacingType::AtLeast),
            )
            .add_run(
                Run::new()
                    .add_text("目  录")
                    .fonts(font_set(FONT_HEAD))
                    .size(SIZE_HEAD1)
                    .bold(),
            )
    });

    // 域标成 dirty：Word 打开时提示更新，条目与页码由 Word 按分节后的页码生成
    docx.add_paragraph(
        Paragraph::new()
            .add_run(Run::new().add_field_char(FieldCharType::Begin, true))
            .add_run(Run::new().add_instr_text(InstrText::Unsupported(
                r#"TOC \o "1-3" \h \z \u"#.to_string(),
            )))
            .add_run(Run::new().add_field_char(FieldCharType::Separate, false))
            .add_run(
                Run::new()
                    .add_text("（打开文档时更新域即生成目录）")
                    .fonts(font_set(body_font()))
                    .size(body_size()),
            )
            .add_run(Run::new().add_field_char(FieldCharType::End, false)),
    )
}

// ============================================================
// 分节与页码
// ============================================================

/// 目录前最后一段上的书签：目录在正文中间时，目录后的页码 = 本节页号 +
/// 该书签所在页的页号（见 [`page_footer`]）。
const BOOKMARK_BEFORE_TOC: &str = "_MdxBeforeToc";

/// 页脚里的页码写法。
enum PageField {
    /// 阿拉伯数字
    Arabic,
    /// 小写罗马数字 i、ii、iii（与目录分开编号的摘要）
    LowerRoman,
    /// 大写罗马数字 I、II、III（目录）
    UpperRoman,
    /// 目录在正文中间时，目录之后的正文：本节从 1 起，加上目录前最后一页的页号
    AfterToc,
}

/// 按目录把全文切成几节，各节配页脚与起始页码。
///
/// `cover_end`：封面在 `children` 里的终点；`toc`：目录的区间；`front`：
/// 目录插在摘要与正文之间（摘要单用小写罗马页码，正文从 1 起）。
///
/// 节与节之间靠分节符（下一页）翻页，所以各节首尾那种只为翻页而设的
/// 空段（段前分页的空段落）要去掉，否则会在节的开头或结尾多出一张白页。
fn paginate(mut docx: Docx, cover_end: usize, toc: Option<(usize, usize)>, front: bool) -> Docx {
    let mut children = std::mem::take(&mut docx.document.children);
    let mut rest = children.split_off(cover_end);
    let cover = children;

    // (内容, 页码写法)；最后一节用文档级的 sectPr，不进 Section
    let mut parts: Vec<(Vec<DocumentChild>, PageField)> = Vec::new();
    match toc {
        Some((start, end)) => {
            let after = rest.split_off(end - cover_end);
            let toc_part = rest.split_off(start - cover_end);
            let mut before = trim_page_breaks(rest);
            let before_is_empty = before.is_empty();
            if !before_is_empty {
                if !front {
                    mark_last_paragraph(&mut before, BOOKMARK_BEFORE_TOC);
                }
                let field = if front {
                    PageField::LowerRoman
                } else {
                    PageField::Arabic
                };
                parts.push((before, field));
            }
            parts.push((trim_page_breaks(toc_part), PageField::UpperRoman));
            let after_field = if front || before_is_empty {
                PageField::Arabic
            } else {
                PageField::AfterToc
            };
            parts.push((trim_page_breaks(after), after_field));
        }
        None => parts.push((trim_page_breaks(rest), PageField::Arabic)),
    }

    // 封面：自成一节，不带页脚
    docx = docx.add_section(section_of(cover, None));
    let (last, last_field) = parts.pop().expect("至少有正文一节");
    for (part, field) in parts {
        docx = docx.add_section(section_of(part, Some(field)));
    }
    docx.document.children.extend(last);
    docx.footer(page_footer(&last_field))
        .page_num_type(PageNumType::new().start(1))
}

/// 把一段顶层元素装进一个分节；`field` 为 `None` 时不带页脚（封面）。
fn section_of(children: Vec<DocumentChild>, field: Option<PageField>) -> Section {
    let mut section = Section::new().page_margin(page_margin());
    for child in children {
        section = match child {
            DocumentChild::Paragraph(p) => section.add_paragraph(*p),
            DocumentChild::Table(t) => section.add_table(*t),
            // 研究报告只产出段落与表格两种顶层元素
            other => unreachable!("研究报告 docx 不产出这种顶层元素：{other:?}"),
        };
    }
    match field {
        Some(field) => section
            .footer(page_footer(&field))
            .page_num_type(PageNumType::new().start(1)),
        None => section,
    }
}

/// 只为翻页而设的空段：段前分页、没有文字。
fn is_page_break_filler(child: &DocumentChild) -> bool {
    matches!(child, DocumentChild::Paragraph(p)
        if p.property.page_break_before == Some(true) && p.raw_text().trim().is_empty())
}

/// 去掉一节首尾的翻页空段：分节符本身就换页。
fn trim_page_breaks(mut children: Vec<DocumentChild>) -> Vec<DocumentChild> {
    while children.last().is_some_and(is_page_break_filler) {
        children.pop();
    }
    let lead = children
        .iter()
        .take_while(|c| is_page_break_filler(c))
        .count();
    children.drain(..lead);
    children
}

/// 在一节最后一个段落上打书签。
fn mark_last_paragraph(children: &mut [DocumentChild], name: &str) {
    if let Some(DocumentChild::Paragraph(p)) = children
        .iter_mut()
        .rev()
        .find(|c| matches!(c, DocumentChild::Paragraph(_)))
    {
        let marked = (**p)
            .clone()
            .add_bookmark_start(1, name)
            .add_bookmark_end(1);
        **p = marked;
    }
}

fn page_margin() -> PageMargin {
    PageMargin::new()
        .top(PAGE_TOP)
        .bottom(PAGE_BOTTOM)
        .left(PAGE_LEFT)
        .right(PAGE_RIGHT)
        .footer(PAGE_FOOTER)
}

/// 页脚：居中"— N —"，四号，对齐 md2tex.cls 的 `\cfoot`。
fn page_footer(field: &PageField) -> Footer {
    let run = || Run::new().fonts(font_set(FONT_BODY)).size(SIZE_FOOTER);
    let simple = |code: &str| {
        vec![
            run().add_field_char(FieldCharType::Begin, false),
            run().add_instr_text(InstrText::Unsupported(code.to_string())),
            run().add_field_char(FieldCharType::Separate, false),
            run().add_text("1"),
            run().add_field_char(FieldCharType::End, false),
        ]
    };
    let number = match field {
        PageField::Arabic => simple(" PAGE "),
        PageField::LowerRoman => simple(r" PAGE \* roman "),
        PageField::UpperRoman => simple(r" PAGE \* ROMAN "),
        // { = { PAGE } + { PAGEREF _MdxBeforeToc } }
        PageField::AfterToc => {
            let mut runs = vec![
                run().add_field_char(FieldCharType::Begin, false),
                run().add_instr_text(InstrText::Unsupported(" = ".into())),
            ];
            runs.extend(simple(" PAGE "));
            runs.push(run().add_instr_text(InstrText::Unsupported(" + ".into())));
            runs.extend(simple(&format!(" PAGEREF {BOOKMARK_BEFORE_TOC} ")));
            runs.push(run().add_field_char(FieldCharType::Separate, false));
            runs.push(run().add_text("1"));
            runs.push(run().add_field_char(FieldCharType::End, false));
            runs
        }
    };
    let mut p = Paragraph::new()
        .align(AlignmentType::Center)
        .line_spacing(LineSpacing::new().before(0).after(0))
        .add_run(run().add_text("\u{2014} "));
    for r in number {
        p = p.add_run(r);
    }
    Footer::new().add_paragraph(p.add_run(run().add_text(" \u{2014}")))
}

// ============================================================
// 版本变更记录
// ============================================================

fn add_changelog(mut docx: Docx, blocks: &[Block], image_base_dir: &Path) -> Docx {
    docx = docx.add_paragraph(
        Paragraph::new()
            .align(AlignmentType::Center)
            .line_spacing(
                LineSpacing::new()
                    .before(0)
                    .after(SPACING_AFTER_CHAPTER)
                    .line(LINE_HEAD)
                    .line_rule(LineSpacingType::AtLeast),
            )
            .add_run(
                Run::new()
                    .add_text("版本变更记录")
                    .fonts(font_set(FONT_HEAD))
                    .size(SIZE_HEAD1)
                    .bold(),
            ),
    );

    let mut emitter = ChangelogEmitter::with_image_base(image_base_dir.to_path_buf());
    let mut skipped_repeated_title = false;
    for b in blocks {
        if !skipped_repeated_title
            && matches!(b, Block::Heading { level: 1, text, .. } if text.trim() == "版本变更记录")
        {
            skipped_repeated_title = true;
            continue;
        }
        docx = emitter.emit(docx, b);
    }
    docx.add_paragraph(Paragraph::new().page_break_before(true))
}

// ============================================================
// 主 emitter（含模式：Body / Abstract / Appendix）
// ============================================================

#[derive(Copy, Clone, Eq, PartialEq)]
enum Mode {
    Body,
    Abstract,
    Appendix,
    Attachment,
    Reference,
}

struct MainEmitter {
    mode: Mode,
    chapter: usize,
    section: usize,
    subsection: usize,
    subsubsection: usize,
    appendix_idx: usize, // 0..N，对应附录 A..
    list: ListState,
    appendix_saw_h1: bool,
    suppress_next_heading: Option<&'static str>,
    table_counter: usize,
    figure_counter: usize,
    /// 文框按名称各编各的号（专栏、案例……），随章归零。
    box_counters: HashMap<String, usize>,
    /// 部分段（`<!-- [部分] -->`）：H1 排成"第一部分"，其余同正文
    part_mode: bool,
    /// 部分序号（跨区段不清零，与 LaTeX 的 part 计数器一致）
    part: usize,
    /// 下一个标题不编号（`Block::Unnumbered` 设置，标题消费）
    pending_unnumbered: bool,
    /// 当前在不编号章里：文框题注用不带章号的流水号
    free_numbers: bool,
    free_boxes: HashMap<String, usize>,
    image_base_dir: PathBuf,
    /// 公文格式正文首部：主标题与密级行（只在 `official()` 下用）
    official_title: Option<String>,
    official_subtitle: Option<String>,
    official_security: Option<String>,
    official_title_emitted: bool,
    /// 公文格式的标题编号样式，跟应用设置走；其他模板不读。
    heading_numbering: crate::models::NumberingConfig,
    /// 目录已经排过：`<!-- [目录] -->` 写了多处时只认第一处
    toc_done: bool,
    /// 目录在 `docx.document.children` 里占的区间，[`paginate`] 据此分节
    toc_range: Option<(usize, usize)>,
    /// 公文格式附件：与普通公文同一套说明、标识与附件标题排版。
    official_attachment_names: Vec<String>,
    official_attachment_total: usize,
    official_attachment_index: usize,
    official_attachment_title_pending: bool,
}

#[derive(Default)]
struct ListState {
    in_list: bool,
    level: u8,
    l1: usize,
    l2: usize,
    l3: usize,
    l4: usize,
    l5: usize,
    l6: usize,
}

impl MainEmitter {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_image_base(PathBuf::from("."))
    }

    fn with_image_base(image_base_dir: PathBuf) -> Self {
        Self {
            mode: Mode::Body,
            chapter: 0,
            section: 0,
            subsection: 0,
            subsubsection: 0,
            appendix_idx: 0,
            list: ListState::default(),
            appendix_saw_h1: false,
            suppress_next_heading: None,
            table_counter: 0,
            figure_counter: 0,
            box_counters: HashMap::new(),
            part_mode: false,
            part: 0,
            pending_unnumbered: false,
            free_numbers: false,
            free_boxes: HashMap::new(),
            image_base_dir,
            official_title: None,
            official_subtitle: None,
            official_security: None,
            official_title_emitted: false,
            heading_numbering: crate::models::NumberingConfig::default(),
            toc_done: false,
            toc_range: None,
            official_attachment_names: Vec::new(),
            official_attachment_total: 0,
            official_attachment_index: 0,
            official_attachment_title_pending: false,
        }
    }

    fn emit_all(&mut self, mut docx: Docx, blocks: &[Block]) -> Docx {
        if official() {
            self.official_attachment_names = crate::mdx::common::attachments::names(blocks);
            self.official_attachment_total = blocks
                .iter()
                .filter(|block| matches!(block, Block::Marker(MarkerKind::Attachment)))
                .count();
        }
        for b in blocks {
            docx = self.emit(docx, b);
        }
        docx
    }

    fn emit(&mut self, mut docx: Docx, b: &Block) -> Docx {
        // 区段标记后的重复标题只在「紧随其后」时才抑制：中间夹了普通正文/表格等
        // 内容后，再出现的同名标题是用户正文的一部分，不能再吞掉。
        if self.suppress_next_heading.is_some()
            && !matches!(
                b,
                Block::Marker(_) | Block::Heading { .. } | Block::Empty | Block::Toc
            )
        {
            self.suppress_next_heading = None;
        }
        // 公文格式：正文（目录之后）先排密级行与方正小标宋二号主标题，再排摘要/正文。
        if official() && !self.official_title_emitted && !matches!(b, Block::Toc | Block::Empty) {
            self.official_title_emitted = true;
            if let Some(security) = self.official_security.take() {
                docx = docx.add_paragraph(official_body_security_paragraph(&security));
            }
            let subtitle = self.official_subtitle.take();
            if let Some(title) = self.official_title.take() {
                docx =
                    docx.add_paragraph(official_body_title_paragraph(&title, subtitle.is_some()));
            }
            if let Some(subtitle) = subtitle {
                docx = docx.add_paragraph(official_body_subtitle_paragraph(&subtitle));
            }
        }
        match b {
            Block::Toc => {
                self.list.reset();
                if self.toc_done {
                    return docx;
                }
                self.toc_done = true;
                // 目录自成一节：前后翻页都靠分节符，这里不加分页
                let start = docx.document.children.len();
                let docx = add_toc(docx);
                self.toc_range = Some((start, docx.document.children.len()));
                docx
            }
            Block::Marker(kind) => {
                self.list.reset();
                if *kind == MarkerKind::Attachment && official() {
                    self.handle_marker(*kind);
                    if self.official_attachment_index == 1
                        && !self.official_attachment_names.is_empty()
                    {
                        docx = crate::export::add_official_attachment_summary(
                            docx,
                            &self.official_attachment_names,
                            None,
                        );
                    }
                    return docx;
                }
                self.handle_marker(*kind);
                if matches!(kind, MarkerKind::Abstract) {
                    self.suppress_next_heading = Some("摘要");
                    return self.emit_abstract_header(docx);
                }
                if matches!(kind, MarkerKind::Reference) {
                    self.suppress_next_heading = Some("参考文献");
                    return self.emit_reference_header(page_break(docx));
                }
                docx
            }
            Block::Heading { level, text, .. } => {
                self.list.reset();
                // 无论这个标题是否匹配都先消费掉期望：只允许紧随区段标记的第一条
                // 同名手写标题被跳过，不能让一个普通标题错过之后又把更晚的标题误吞。
                let suppressed = self
                    .suppress_next_heading
                    .take()
                    .is_some_and(|expected| heading_plain_text(text).trim() == expected);
                if suppressed {
                    return docx;
                }
                self.emit_heading(docx, *level, text)
            }
            Block::Paragraph(inlines) => {
                self.list.reset();
                if let Some((alt, url)) = sole_image(inlines) {
                    self.add_figure(docx, alt, url)
                } else {
                    let base_dir = &self.image_base_dir;
                    add_body_paragraph(docx, |p| add_line_inlines(p, inlines, base_dir))
                }
            }
            Block::Aligned { align, content } => {
                self.list.reset();
                let base_dir = &self.image_base_dir;
                add_body_paragraph(docx, |p| {
                    add_line_inlines(aligned_paragraph(p, *align), content, base_dir)
                })
            }
            Block::List {
                ordered: _,
                level,
                content,
                reference_list,
            } => {
                let prefix = if *reference_list && *level == 1 {
                    self.list.next_reference_prefix()
                } else {
                    self.list.next_prefix(*level)
                };
                add_list_paragraph(docx, *level, &prefix, content, &self.image_base_dir)
            }
            Block::Table {
                rows,
                header_rows,
                caption,
                spans,
                numbered,
            } => {
                self.list.reset();
                let docx = if let Some(caption) = caption {
                    let caption = format!("表 {} {}", self.next_table_number(), caption);
                    add_table_caption(docx, &caption)
                } else {
                    docx
                };
                add_table(docx, rows, spans, *header_rows, *numbered)
            }
            Block::Quote { kind, items } => {
                self.list.reset();
                match kind {
                    QuoteKind::Citation => add_citation(docx, items, &self.image_base_dir),
                    QuoteKind::Box { name, title } => {
                        let number = self.next_box_number(name);
                        add_box(docx, name, &number, title, items, &self.image_base_dir)
                    }
                }
            }
            Block::CodeBlock { content, .. } => {
                self.list.reset();
                add_code_block(docx, content)
            }
            Block::Math(content) => {
                // docx 不支持公式：降级为源码原文段落
                self.list.reset();
                let base_dir = &self.image_base_dir;
                add_body_paragraph(docx, |p| {
                    add_inlines(p, &[Inline::Text(format!("$${}$$", content))], base_dir)
                })
            }
            Block::Empty => docx,
            Block::Label(_) => {
                // docx 暂不支持交叉引用锚点，忽略
                docx
            }
            Block::Unnumbered => {
                self.pending_unnumbered = true;
                docx
            }
        }
    }

    fn handle_marker(&mut self, kind: MarkerKind) {
        self.part_mode = matches!(kind, MarkerKind::Part);
        self.free_numbers = false;
        match kind {
            MarkerKind::Abstract => self.mode = Mode::Abstract,
            MarkerKind::Appendix => {
                // 每份附录前都写一个 [附录] 标记：不能每次重置 appendix_idx，否则第二份
                // 又变成附录 A。字母章号按出现顺序连续递增；表/图按 PDF 规则全篇连续编号，
                // 不在附录标记处清零（appendix_saw_h1 每份新附录重置，与 PDF/预览一致）。
                self.mode = Mode::Appendix;
                self.appendix_saw_h1 = false;
            }
            MarkerKind::Attachment if official() => {
                self.mode = Mode::Attachment;
                self.appendix_saw_h1 = false;
                self.chapter = 0;
                self.section = 0;
                self.subsection = 0;
                self.subsubsection = 0;
                self.free_numbers = false;
                for counter in self.box_counters.values_mut() {
                    *counter = 0;
                }
                self.official_attachment_index += 1;
                self.official_attachment_title_pending = true;
            }
            // 经典 / 研究终端模板里的「附件」仍与「附录」同义。
            MarkerKind::Attachment => {
                self.mode = Mode::Appendix;
                self.appendix_saw_h1 = false;
            }
            MarkerKind::Body => {
                self.mode = Mode::Body;
                self.chapter = 0;
                self.section = 0;
                self.subsection = 0;
                self.table_counter = 0;
                self.box_counters.clear();
                self.figure_counter = 0;
            }
            MarkerKind::Reference => {
                self.mode = Mode::Reference;
                self.appendix_idx = 0;
            }
            MarkerKind::Changelog => {
                self.mode = Mode::Body;
            }
            // 章号跨部分连续，不清计数器
            MarkerKind::Part => {
                self.mode = Mode::Body;
            }
        }
    }

    /// 摘要标题：与章同级（出现在 TOC 中），但文字固定为"摘要"。
    fn emit_abstract_header(&mut self, docx: Docx) -> Docx {
        docx.add_paragraph(if official() {
            // 公文格式的居中标题不用 Heading1（那个样式带首行缩进），但仍要有
            // 大纲级别，Word 的 TOC 域才会把它和章一起收进目录。
            official_centered_heading("摘要").outline_lvl(0)
        } else {
            heading_chapter_paragraph("摘要")
        })
    }

    /// 参考文献标题：与章同级（出现在 TOC 中），文字固定为"参考文献"。
    fn emit_reference_header(&mut self, docx: Docx) -> Docx {
        docx.add_paragraph(heading_chapter_paragraph("参考文献"))
    }

    fn emit_heading(&mut self, mut docx: Docx, level: u8, text: &str) -> Docx {
        // 标题里的 *强调* / _强调_ / **加粗** 标记统一剥掉，按标题本身字体排；
        // 行内公式源码保留为 $...$（Word 现有公式降级口径），其余文字不另换强调字体。
        let clean_text = heading_plain_text(text);
        let text = clean_text.as_str();
        if official()
            && self.mode == Mode::Attachment
            && self.official_attachment_title_pending
            && level == 1
        {
            self.official_attachment_title_pending = false;
            let label = crate::mdx::common::attachments::label(
                self.official_attachment_index,
                self.official_attachment_total,
            );
            docx =
                docx.add_paragraph(Paragraph::new().add_run(Run::new().add_break(BreakType::Page)));
            docx = docx.add_paragraph(crate::export::attachment_label_paragraph_docx(&label));
            docx = docx.add_paragraph(crate::export::attachment_title_paragraph_docx(text, false));
            return docx;
        }
        let unnumbered = std::mem::take(&mut self.pending_unnumbered)
            && matches!(self.mode, Mode::Body | Mode::Appendix | Mode::Attachment);
        if official() {
            return self.emit_official_heading(docx, level, text, unnumbered);
        }
        if unnumbered {
            return self.emit_unnumbered_heading(docx, level, text);
        }
        if self.mode == Mode::Appendix {
            if level == 1 {
                self.appendix_saw_h1 = true;
            }
            return match (level, self.appendix_saw_h1) {
                (1, _) | (2, false) => {
                    self.free_numbers = false;
                    self.appendix_idx += 1;
                    self.box_counters.clear();
                    let letter = (b'A' + (self.appendix_idx - 1) as u8) as char;
                    let label = format!("附录 {} {}", letter, text);
                    docx = page_break(docx);
                    docx.add_paragraph(heading_chapter_paragraph(&label))
                }
                (2, true) | (3, false) => docx.add_paragraph(heading_section_paragraph(text)),
                (3, true) | (4, false) => docx.add_paragraph(heading_subsection_paragraph(text)),
                _ => add_body_paragraph(docx, |p| {
                    p.align(AlignmentType::Left).add_run(
                        Run::new()
                            .add_text(text)
                            .fonts(font_set(FONT_HEAD))
                            .size(SIZE_BODY)
                            .bold(),
                    )
                }),
            };
        }

        match (level, self.mode) {
            (1, Mode::Body) if self.part_mode => {
                self.part += 1;
                docx = page_break(docx);
                docx.add_paragraph(heading_part_paragraph(
                    &format!("第{}部分", chinese_chapter(self.part)),
                    text,
                ))
            }
            (2, Mode::Body) => {
                self.free_numbers = false;
                self.chapter += 1;
                self.section = 0;
                self.subsection = 0;
                self.box_counters.clear();
                let label = format!("第{}章 {}", chinese_chapter(self.chapter), text);
                docx = page_break(docx);
                docx.add_paragraph(heading_chapter_paragraph(&label))
            }
            (3, Mode::Body) => {
                self.section += 1;
                self.subsection = 0;
                let label = format!("{}.{} {}", self.chapter, self.section, text);
                docx.add_paragraph(heading_section_paragraph(&label))
            }
            (4, Mode::Body) => {
                self.subsection += 1;
                let label = format!(
                    "{}.{}.{} {}",
                    self.chapter, self.section, self.subsection, text
                );
                docx.add_paragraph(heading_subsection_paragraph(&label))
            }
            (2, Mode::Reference) => docx.add_paragraph(heading_section_paragraph(text)),
            (3, Mode::Reference) => docx.add_paragraph(heading_subsection_paragraph(text)),
            (_, Mode::Abstract) => {
                // 摘要里出现的子标题降级为加粗居中段落
                add_body_paragraph(docx, |p| {
                    p.align(AlignmentType::Center).add_run(
                        Run::new()
                            .add_text(text.to_string())
                            .fonts(font_set(FONT_HEAD))
                            .size(SIZE_HEAD2)
                            .bold(),
                    )
                })
            }
            (1, _) => {
                // 第二个 H1（在主文中再次出现）退化为加粗居中段落
                add_body_paragraph(docx, |p| {
                    p.align(AlignmentType::Center).add_run(
                        Run::new()
                            .add_text(text.to_string())
                            .fonts(font_set(FONT_TITLE))
                            .size(SIZE_HEAD1)
                            .bold(),
                    )
                })
            }
            _ => docx,
        }
    }

    /// 公文格式的标题：`##` → 一、黑体，`###` → （一）楷体，`####` → 1.仿宋加粗，
    /// `#####` → (1)仿宋加粗；不按章另起页，摘要/参考文献/附录与不编号子树按原层级。
    fn emit_official_heading(
        &mut self,
        docx: Docx,
        level: u8,
        text: &str,
        unnumbered: bool,
    ) -> Docx {
        if unnumbered {
            if self.mode == Mode::Appendix && level == 1 {
                self.appendix_saw_h1 = true;
            }
            let effective = match (self.mode, level) {
                (Mode::Appendix | Mode::Attachment, 1) | (Mode::Body | Mode::Reference, 1 | 2) => 2,
                (_, 3) => 3,
                (_, 4) | (_, 5) => 4,
                _ => level.clamp(2, 5),
            };
            return docx.add_paragraph(official_heading_paragraph(effective, None, text));
        }
        match self.mode {
            Mode::Abstract => {
                // 摘要里的子标题降级为加粗居中段落，仍在公文版式下。
                docx.add_paragraph(
                    Paragraph::new()
                        .align(AlignmentType::Center)
                        .line_spacing(
                            LineSpacing::new()
                                .line(body_line())
                                .line_rule(body_line_rule()),
                        )
                        .add_run(
                            Run::new()
                                .add_text(text.to_string())
                                .fonts(font_set(head_font()))
                                .size(body_size())
                                .bold(),
                        ),
                )
            }
            Mode::Reference => {
                docx.add_paragraph(official_heading_paragraph(level.max(2), None, text))
            }
            Mode::Appendix => {
                if level == 1 {
                    self.appendix_saw_h1 = true;
                }
                let is_chapter = level == 1 || (level == 2 && !self.appendix_saw_h1);
                if is_chapter {
                    self.appendix_idx += 1;
                    self.section = 0;
                    self.subsection = 0;
                    self.subsubsection = 0;
                    let letter = (b'A' + (self.appendix_idx - 1) as u8) as char;
                    let prefix = format!("附录{} ", letter);
                    return docx.add_paragraph(official_heading_paragraph(2, Some(&prefix), text));
                }
                let effective = match level {
                    2 if self.appendix_saw_h1 => 3,
                    3 if self.appendix_saw_h1 => 4,
                    4 if self.appendix_saw_h1 => 5,
                    3 => 3,
                    4 => 4,
                    5 => 5,
                    _ => 4,
                };
                let prefix = self.official_section_prefix(effective);
                docx.add_paragraph(official_heading_paragraph(effective, Some(&prefix), text))
            }
            Mode::Attachment => {
                let effective = match level {
                    2 => 2,
                    3 => 3,
                    4 => 4,
                    5 => 5,
                    _ => return docx,
                };
                let prefix = self.official_body_prefix(effective);
                docx.add_paragraph(official_attachment_heading_paragraph(
                    effective,
                    Some(&prefix),
                    text,
                ))
            }
            Mode::Body => {
                if level == 1 && self.part_mode {
                    return docx.add_paragraph(official_centered_heading(text).outline_lvl(0));
                }
                let effective = match level {
                    2 => 2,
                    3 => 3,
                    4 => 4,
                    5 => 5,
                    _ => return docx,
                };
                let prefix = self.official_body_prefix(effective);
                docx.add_paragraph(official_heading_paragraph(effective, Some(&prefix), text))
            }
        }
    }

    fn official_body_prefix(&mut self, level: u8) -> String {
        match level {
            2 => {
                self.chapter += 1;
                self.section = 0;
                self.subsection = 0;
                self.subsubsection = 0;
                crate::research::numbering::render_heading(&self.heading_numbering, 2, self.chapter)
            }
            3 => {
                self.section += 1;
                self.subsection = 0;
                self.subsubsection = 0;
                crate::research::numbering::render_heading(&self.heading_numbering, 3, self.section)
            }
            4 => {
                self.subsection += 1;
                self.subsubsection = 0;
                crate::research::numbering::render_heading(
                    &self.heading_numbering,
                    4,
                    self.subsection,
                )
            }
            _ => {
                self.subsubsection += 1;
                crate::research::numbering::render_heading(
                    &self.heading_numbering,
                    5,
                    self.subsubsection,
                )
            }
        }
    }

    fn official_section_prefix(&mut self, effective: u8) -> String {
        match effective {
            3 => {
                self.section += 1;
                self.subsection = 0;
                self.subsubsection = 0;
                crate::research::numbering::render_heading(&self.heading_numbering, 3, self.section)
            }
            4 => {
                self.subsection += 1;
                self.subsubsection = 0;
                crate::research::numbering::render_heading(
                    &self.heading_numbering,
                    4,
                    self.subsection,
                )
            }
            _ => {
                self.subsubsection += 1;
                crate::research::numbering::render_heading(
                    &self.heading_numbering,
                    5,
                    self.subsubsection,
                )
            }
        }
    }

    /// 不编号子树里的标题：不占章节号，按原层级排版（照样进目录）。
    /// 章级标题另起一页，其中的图表题注改用不带章号的流水号。
    fn emit_unnumbered_heading(&mut self, mut docx: Docx, level: u8, text: &str) -> Docx {
        if self.mode == Mode::Appendix && level == 1 {
            self.appendix_saw_h1 = true;
        }
        // 换算成正文口径的层级：1 = 部分，2 = 章，3 = 节，4 及以下 = 小节。
        // 附录段以 H1 开章时整体下移了一级，这里加回来。
        let level = if self.mode == Mode::Appendix && self.appendix_saw_h1 {
            level + 1
        } else {
            level
        };
        match level {
            1 if self.part_mode => {
                docx = page_break(docx);
                docx.add_paragraph(heading_part_paragraph("", text))
            }
            1 | 2 => {
                self.free_numbers = true;
                docx = page_break(docx);
                docx.add_paragraph(heading_chapter_paragraph(text))
            }
            3 => docx.add_paragraph(heading_section_paragraph(text)),
            _ => docx.add_paragraph(heading_subsection_paragraph(text)),
        }
    }

    /// 图、表各自全篇连续编号，不按章清零，也不拼章号 / 附录字母。
    fn next_table_number(&mut self) -> String {
        self.table_counter += 1;
        self.table_counter.to_string()
    }

    fn next_box_number(&mut self, name: &str) -> String {
        if self.free_numbers {
            let counter = self.free_boxes.entry(name.to_string()).or_default();
            *counter += 1;
            return counter.to_string();
        }
        let counter = self.box_counters.entry(name.to_string()).or_default();
        *counter += 1;
        let counter = *counter;
        self.object_number(counter)
    }

    fn next_figure_number(&mut self) -> String {
        self.figure_counter += 1;
        self.figure_counter.to_string()
    }

    fn object_number(&self, counter: usize) -> String {
        match self.mode {
            Mode::Appendix if self.appendix_idx > 0 => {
                format!(
                    "{}.{}",
                    number_to_uppercase_letter(self.appendix_idx),
                    counter
                )
            }
            Mode::Body | Mode::Attachment if self.chapter > 0 => {
                format!("{}.{}", self.chapter, counter)
            }
            _ => counter.to_string(),
        }
    }

    fn add_figure(&mut self, docx: Docx, alt: &str, url: &str) -> Docx {
        match crate::mdx::common::docx_image::load_research(
            url,
            &self.image_base_dir,
            TEXT_WIDTH_EMU,
        ) {
            Ok(pic) => {
                let has_caption = !alt.trim().is_empty();
                let figure = Paragraph::new()
                    .align(AlignmentType::Center)
                    .keep_next(has_caption)
                    .add_run(Run::new().add_image(pic));
                let docx = docx.add_paragraph(figure);
                if has_caption {
                    let caption = format!("图 {} {}", self.next_figure_number(), alt.trim());
                    add_figure_caption(docx, &caption)
                } else {
                    docx
                }
            }
            Err(error) => {
                eprintln!("  警告：{error:#}");
                add_image_error_paragraph(docx, alt, url)
            }
        }
    }
}

// ============================================================
// 版本变更记录的简化 emitter（无章节计数 / 无模式）
// ============================================================

struct ChangelogEmitter {
    list: ListState,
    table_counter: usize,
    box_counters: HashMap<String, usize>,
    image_base_dir: PathBuf,
}

impl ChangelogEmitter {
    fn with_image_base(image_base_dir: PathBuf) -> Self {
        Self {
            list: ListState::default(),
            table_counter: 0,
            box_counters: HashMap::new(),
            image_base_dir,
        }
    }

    fn emit(&mut self, docx: Docx, b: &Block) -> Docx {
        match b {
            Block::Heading { level, text, .. } => {
                self.list.reset();
                let size = match level {
                    1 | 2 => SIZE_HEAD2,
                    3 => SIZE_HEAD3,
                    _ => SIZE_BODY,
                };
                add_body_paragraph(docx, |p| {
                    p.align(AlignmentType::Left).add_run(
                        Run::new()
                            .add_text(text.to_string())
                            .fonts(font_set(FONT_HEAD))
                            .size(size)
                            .bold(),
                    )
                })
            }
            Block::Paragraph(inlines) => {
                self.list.reset();
                add_body_paragraph(docx, |p| add_line_inlines(p, inlines, &self.image_base_dir))
            }
            Block::Aligned { align, content } => {
                self.list.reset();
                add_body_paragraph(docx, |p| {
                    add_line_inlines(aligned_paragraph(p, *align), content, &self.image_base_dir)
                })
            }
            Block::List {
                ordered: _,
                level,
                content,
                reference_list,
            } => {
                let prefix = if *reference_list && *level == 1 {
                    self.list.next_reference_prefix()
                } else {
                    self.list.next_prefix(*level)
                };
                add_list_paragraph(docx, *level, &prefix, content, &self.image_base_dir)
            }
            Block::Table {
                rows,
                header_rows,
                caption,
                spans,
                numbered,
            } => {
                self.list.reset();
                let docx = if let Some(caption) = caption {
                    self.table_counter += 1;
                    add_table_caption(docx, &format!("表 {} {}", self.table_counter, caption))
                } else {
                    docx
                };
                add_table(docx, rows, spans, *header_rows, *numbered)
            }
            Block::Math(content) => {
                // docx 不支持公式：降级为源码原文段落
                self.list.reset();
                add_body_paragraph(docx, |p| {
                    add_inlines(
                        p,
                        &[Inline::Text(format!("$${}$$", content))],
                        &self.image_base_dir,
                    )
                })
            }
            Block::Quote { kind, items } => {
                self.list.reset();
                match kind {
                    QuoteKind::Citation => add_citation(docx, items, &self.image_base_dir),
                    QuoteKind::Box { name, title } => {
                        let counter = self.box_counters.entry(name.clone()).or_default();
                        *counter += 1;
                        let number = counter.to_string();
                        add_box(docx, name, &number, title, items, &self.image_base_dir)
                    }
                }
            }
            Block::Marker(_)
            | Block::Toc
            | Block::Unnumbered
            | Block::Empty
            | Block::CodeBlock { .. }
            | Block::Label(_) => docx,
        }
    }
}

// ============================================================
// 列表前缀状态机（对齐 research LaTeX 模板）
// ============================================================

impl ListState {
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// 文献列表一级条目：`[1] `、`[2] `，从 1 起连续编号。
    fn next_reference_prefix(&mut self) -> String {
        self.l1 += 1;
        self.in_list = true;
        self.level = 1;
        format!("[{}] ", self.l1)
    }

    fn next_prefix(&mut self, level: u8) -> String {
        let count = match level {
            1 => {
                if !self.in_list || self.level > 1 {
                    self.l2 = 0;
                    self.l3 = 0;
                    self.l4 = 0;
                    self.l5 = 0;
                    self.l6 = 0;
                }
                if !self.in_list {
                    self.l1 = 0;
                }
                self.l1 += 1;
                self.l1
            }
            2 => {
                if !self.in_list || self.level != 2 {
                    if self.level > 2 {
                        self.l3 = 0;
                        self.l4 = 0;
                        self.l5 = 0;
                        self.l6 = 0;
                    }
                    if !self.in_list || self.level < 2 {
                        self.l2 = 0;
                        self.l3 = 0;
                        self.l4 = 0;
                        self.l5 = 0;
                        self.l6 = 0;
                    }
                }
                self.l2 += 1;
                self.l2
            }
            3 => {
                if !self.in_list || self.level < 3 {
                    self.l3 = 0;
                    self.l4 = 0;
                    self.l5 = 0;
                    self.l6 = 0;
                }
                self.l3 += 1;
                self.l3
            }
            4 => {
                if !self.in_list || self.level < 4 {
                    self.l4 = 0;
                    self.l5 = 0;
                    self.l6 = 0;
                }
                self.l4 += 1;
                self.l4
            }
            5 => {
                if !self.in_list || self.level < 5 {
                    self.l5 = 0;
                    self.l6 = 0;
                }
                self.l5 += 1;
                self.l5
            }
            6 => {
                if !self.in_list || self.level < 6 {
                    self.l6 = 0;
                }
                self.l6 += 1;
                self.l6
            }
            _ => 0,
        };
        self.in_list = true;
        self.level = level;
        if count == 0 {
            return String::new();
        }
        format!("{} ", research_list_label(level, count))
    }
}

// ============================================================
// 段落构造工具
// ============================================================

/// 公文格式的层级标题段：首行缩进两字、固定行距、与下段同页。
fn official_heading_paragraph(level: u8, prefix: Option<&str>, text: &str) -> Paragraph {
    official_heading_paragraph_with_style(level, prefix, text, true)
}

/// 附件内的层级标题：字体、字号、编号与普通公文一致，但不带 Heading 样式，
/// 不进研报目录，与 PDF 的附件标题不进目录保持同一口径。
fn official_attachment_heading_paragraph(level: u8, prefix: Option<&str>, text: &str) -> Paragraph {
    official_heading_paragraph_with_style(level, prefix, text, false)
}

fn official_heading_paragraph_with_style(
    level: u8,
    prefix: Option<&str>,
    text: &str,
    with_style: bool,
) -> Paragraph {
    let font = match level {
        2 => head_font(),
        3 => kai_font(),
        _ => body_font(),
    };
    let label = format!("{}{}", prefix.unwrap_or(""), text);
    let mut run = Run::new()
        .add_text(label)
        .fonts(font_set(font))
        .size(body_size());
    if level >= 4 {
        run = run.bold();
    }
    let style = match level {
        2 => "Heading1",
        3 => "Heading2",
        _ => "Heading3",
    };
    let paragraph = if with_style {
        Paragraph::new().style(style)
    } else {
        Paragraph::new()
    };
    paragraph
        .align(AlignmentType::Both)
        .indent(
            None,
            Some(SpecialIndentType::FirstLine(first_line_indent())),
            None,
            None,
        )
        .line_spacing(
            LineSpacing::new()
                .line(body_line())
                .line_rule(body_line_rule()),
        )
        .keep_next(true)
        .add_run(run)
}

/// 公文格式的正文主标题：方正小标宋二号居中，之后空一行。
/// 与普通公文主标题共用 `export::title` 的排布：超出一行 1–2 字横向压缩
/// （字高不变），再多按分词在词边界均衡换行；花脸稿哨兵随文字进 w:t，由宿主
/// 后处理换成删除线 / 新增框。
fn official_body_title_paragraph(text: &str, has_subtitle: bool) -> Paragraph {
    let marked = heading_plain_text(text);
    let plain = crate::export::strip_redline(&marked);
    let layout = crate::export::title::official_report_title_layout(&plain);
    let lines = crate::export::redline_slice_lines(&marked, &layout.lines);
    let mut paragraph = Paragraph::new()
        .align(AlignmentType::Center)
        .line_spacing(
            LineSpacing::new()
                .before(0)
                .after(if has_subtitle { 0 } else { 577 })
                .line(640)
                .line_rule(LineSpacingType::AtLeast),
        )
        .keep_next(true);
    let stretch = (layout.scale_percent < 100).then_some(layout.scale_percent as i32);
    let count = lines.len();
    for (index, line) in lines.into_iter().enumerate() {
        let mut run = Run::new()
            .add_text(line)
            .fonts(font_set(FONT_TITLE))
            .size(44);
        if let Some(scale) = stretch {
            run = run.stretch(scale);
        }
        paragraph = paragraph.add_run(run);
        if index + 1 < count {
            paragraph = paragraph.add_run(Run::new().add_break(BreakType::TextWrapping));
        }
    }
    paragraph
}

/// 公文格式正文首页主标题的副标题：楷体三号、靠右、不缩进，之后空一行；不带大纲级别，
/// 不进目录与导航窗格。哨兵随纯文本进 w:t，由宿主后处理换成删除线 / 新增框。
fn official_body_subtitle_paragraph(text: &str) -> Paragraph {
    let text = heading_plain_text(text);
    Paragraph::new()
        .align(AlignmentType::Right)
        .line_spacing(
            LineSpacing::new()
                .before(0)
                .after(577)
                .line(body_line())
                .line_rule(body_line_rule()),
        )
        .keep_next(true)
        .widow_control(false)
        .add_run(
            Run::new()
                .add_text(text)
                .fonts(font_set(kai_font()))
                .size(body_size()),
        )
}

/// 公文格式正文首部的密级行：黑体三号顶格，后接保密期限。
fn official_body_security_paragraph(text: &str) -> Paragraph {
    Paragraph::new()
        .align(AlignmentType::Left)
        .line_spacing(
            LineSpacing::new()
                .before(0)
                .after(0)
                .line(577)
                .line_rule(LineSpacingType::Exact),
        )
        .add_run(
            Run::new()
                .add_text(text)
                .fonts(font_set("黑体"))
                .size(32)
                .bold(),
        )
}

/// 公文格式的居中块标题（摘要、参考文献、部分、目录）。
fn official_centered_heading(text: &str) -> Paragraph {
    Paragraph::new()
        .align(AlignmentType::Center)
        .line_spacing(
            LineSpacing::new()
                .line(body_line())
                .line_rule(body_line_rule()),
        )
        .keep_next(true)
        .add_run(
            Run::new()
                .add_text(text)
                .fonts(font_set(head_font()))
                .size(body_size())
                .bold(),
        )
}

/// 章 / 摘要 / 附录 / 目录标题：用 Heading1 样式，居中、二号黑体。
fn heading_chapter_paragraph(text: &str) -> Paragraph {
    if official() {
        return official_centered_heading(text);
    }
    Paragraph::new()
        .style("Heading1")
        .align(AlignmentType::Center)
        .add_run(
            Run::new()
                .add_text(text)
                .fonts(font_set(FONT_HEAD))
                .size(SIZE_HEAD1)
                .bold(),
        )
}

/// 部分标题：用 Heading1 样式（与章同进目录），居中、比章大一号；
/// "第一部分"一行、题目一行。`name` 为空（不编号的部分）时只排题目。
fn heading_part_paragraph(name: &str, text: &str) -> Paragraph {
    let run = || Run::new().fonts(font_set(FONT_HEAD)).size(SIZE_PART).bold();
    let mut p = Paragraph::new()
        .style("Heading1")
        .align(AlignmentType::Center)
        .line_spacing(LineSpacing::new().before(SPACING_BEFORE_PART));
    if !name.is_empty() {
        p = p
            .add_run(run().add_text(name))
            .add_run(Run::new().add_break(BreakType::TextWrapping));
    }
    p.add_run(run().add_text(text))
}

/// 节标题：用 Heading2 样式，左缩进 2 字符、三号黑体。
fn heading_section_paragraph(text: &str) -> Paragraph {
    Paragraph::new()
        .keep_lines(true)
        .style("Heading2")
        .align(AlignmentType::Left)
        .indent(None, None, None, Some(200))
        .add_run(
            Run::new()
                .add_text(text)
                .fonts(font_set(FONT_HEAD))
                .size(SIZE_HEAD2)
                .bold(),
        )
}

/// 子节标题：用 Heading3 样式，左缩进 2 字符、四号黑体。
fn heading_subsection_paragraph(text: &str) -> Paragraph {
    Paragraph::new()
        .keep_lines(true)
        .style("Heading3")
        .align(AlignmentType::Left)
        .indent(None, None, None, Some(200))
        .add_run(
            Run::new()
                .add_text(text)
                .fonts(font_set(FONT_HEAD))
                .size(SIZE_HEAD3)
                .bold(),
        )
}

/// 普通正文段落：两端对齐、首行缩进 2 字符、AtLeast 24pt 行距。
fn add_body_paragraph<F>(docx: Docx, build: F) -> Docx
where
    F: FnOnce(Paragraph) -> Paragraph,
{
    // 首行缩进 2 字符：研究报告 14pt 为 560 缇，公文格式三号 16pt 为 640 缇。
    let p = Paragraph::new()
        .align(AlignmentType::Both)
        // 与 PDF 一致，允许正文只接一行，避免标题和短段整组提前换页。
        .widow_control(false)
        .indent(
            Some(0),
            Some(SpecialIndentType::FirstLine(first_line_indent())),
            None,
            None,
        )
        .line_spacing(
            LineSpacing::new()
                .line(body_line())
                .line_rule(body_line_rule()),
        );
    docx.add_paragraph(build(p))
}

/// 居中 / 居右行：正文段落去掉首行缩进，整行居中或靠右。
fn aligned_paragraph(p: Paragraph, align: LineAlign) -> Paragraph {
    p.align(match align {
        LineAlign::Center => AlignmentType::Center,
        LineAlign::Right => AlignmentType::Right,
    })
    .indent(Some(0), None, None, None)
}

/// 列表段落：左侧缩进为 0，特殊格式为首行缩进两个汉字。
fn add_list_paragraph(
    docx: Docx,
    _level: u8,
    prefix: &str,
    content: &[Inline],
    image_base_dir: &Path,
) -> Docx {
    // 首行缩进两个正文汉字：研究报告 560 缇，公文格式 640 缇。
    let p = Paragraph::new()
        .align(AlignmentType::Both)
        .indent(
            Some(0),
            Some(SpecialIndentType::FirstLine(first_line_indent())),
            None,
            None,
        )
        .line_spacing(
            LineSpacing::new()
                .line(body_line())
                .line_rule(body_line_rule()),
        );
    let p = p.add_run(
        Run::new()
            .add_text(prefix.to_string())
            .fonts(font_set(body_font()))
            .size(body_size()),
    );
    let p = add_inlines(p, content, image_base_dir);
    docx.add_paragraph(p)
}

/// 标题纯文本：拍平行内强调/加粗/代码/链接标记，保留行内公式 $...$ 源码供公式分支处理。
fn heading_plain_text(text: &str) -> String {
    crate::mdx::common::inline::flatten(&crate::mdx::common::inline::parse(text))
}

fn inline_run_style(ip: &Inline) -> (String, bool, bool) {
    match ip {
        Inline::Text(t) | Inline::ListLabel(t) => (t.clone(), false, false),
        // 递归展开由 push_styled 负责；单独调用时仍给出该节点的代表样式。
        Inline::Bold(children) => (crate::mdx::common::inline::flatten(children), true, false),
        Inline::Italic(children) => (crate::mdx::common::inline::flatten(children), false, true),
        Inline::Code(t) => (t.clone(), false, false),
        Inline::Link { text, .. } => (text.clone(), false, false),
        // docx 暂不支持插图，降级为替代文本
        Inline::Image { alt, .. } => (alt.clone(), false, false),
        // docx 暂不支持交叉引用，降级为 id 文本
        Inline::CrossRef(id) => (id.clone(), false, false),
        // docx 暂不生成原生文献引用，保留 Pandoc 方括号标记
        Inline::Citation(keys) => (
            format!(
                "[{}]",
                keys.iter()
                    .map(|key| format!("@{key}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
            false,
            false,
        ),
        Inline::TextCitation(key) => (format!("@{key}"), false, false),
        // docx 暂不生成脚注部件，降级为全角括号内联注释
        Inline::Footnote(t) => (format!("（{}）", t), false, false),
        // docx 不支持公式，降级为源码原文
        Inline::Math(t) => (format!("${t}$"), false, false),
        Inline::DisplayMath(t) => (format!("$${t}$$"), false, false),
    }
}

/// 递归展开 Bold / Italic 子树并向下累计 (bold, kai) 状态：
/// 遇到 Bold 加 bold，遇到 Italic 加 kai；相邻同样式片段合并，避免嵌套时丢内层加粗。
/// 第四项标记自动生成的列表编号（`Inline::ListLabel`）：编号是版式不是正文，
/// 不参与括号楷体/括号字号判定。
fn push_styled(ip: &Inline, bold: bool, kai: bool, out: &mut Vec<(String, bool, bool, bool)>) {
    match ip {
        Inline::Bold(children) => {
            for child in children {
                push_styled(child, true, kai, out);
            }
        }
        Inline::Italic(children) => {
            for child in children {
                push_styled(child, bold, true, out);
            }
        }
        Inline::ListLabel(text) => {
            if text.is_empty() {
                return;
            }
            let merge = out
                .last()
                .is_some_and(|last| last.1 == bold && last.2 == kai && last.3);
            if merge {
                if let Some(last) = out.last_mut() {
                    last.0.push_str(text);
                }
            } else {
                out.push((text.clone(), bold, kai, true));
            }
        }
        other => {
            let (text, leaf_bold, leaf_kai) = inline_run_style(other);
            if text.is_empty() {
                return;
            }
            let bold = bold || leaf_bold;
            let kai = kai || leaf_kai;
            let merge = out
                .last()
                .is_some_and(|last| last.1 == bold && last.2 == kai && !last.3);
            if merge {
                if let Some(last) = out.last_mut() {
                    last.0.push_str(&text);
                }
            } else {
                out.push((text, bold, kai, false));
            }
        }
    }
}

fn add_inlines(p: Paragraph, inlines: &[Inline], image_base_dir: &Path) -> Paragraph {
    add_inlines_with(
        p,
        inlines,
        image_base_dir,
        body_font(),
        body_size(),
        false,
        true,
        false,
    )
}

/// 正文段落 / 对齐行：整行只有括号内容时括号字号随正文，否则按公文式行内括号处理。
fn add_line_inlines(p: Paragraph, inlines: &[Inline], image_base_dir: &Path) -> Paragraph {
    let standalone = crate::mdx::common::inline::line_is_parenthesized_only(inlines);
    add_inlines_with(
        p,
        inlines,
        image_base_dir,
        body_font(),
        body_size(),
        false,
        true,
        standalone,
    )
}

/// 同 [`add_inlines`]，另给正文字体与字号：引文、文框用楷体，文框内文小四。
/// kai_container 为 true 表示整段底色已是楷体：其中的纯强调改排黑体（head_font），
/// 不加粗不斜体（终端模板随后由主题映射到终端黑体/等宽字面，口径不变）。
/// parenthesized_kai 为 true 时完整括号及其中文字改排楷体（括号本身也换楷体）。
/// 普通研究模板字号随正文；公文格式研究模板与公文版式一致：行内括号四号，
/// `parenthesized_standalone` 为真（整行只有括号内容）时随正文。
/// 引文、文框保持自身版式，不套这条规则。
#[allow(clippy::too_many_arguments)]
fn add_inlines_with(
    mut p: Paragraph,
    inlines: &[Inline],
    image_base_dir: &Path,
    font: &str,
    size: usize,
    kai_container: bool,
    parenthesized_kai: bool,
    parenthesized_standalone: bool,
) -> Paragraph {
    let paren_mask = if parenthesized_kai {
        let mut all = String::new();
        for ip in inlines {
            if matches!(ip, Inline::Image { .. }) {
                continue;
            }
            let mut pieces = Vec::new();
            push_styled(ip, false, false, &mut pieces);
            for (text, _, _, label) in pieces {
                if !label {
                    all.push_str(&text);
                }
            }
        }
        Some(crate::mdx::common::inline::parenthesized_char_mask(&all))
    } else {
        None
    };
    let paren_size = if official() && !parenthesized_standalone {
        SIZE_BODY
    } else {
        body_size()
    };
    let mut paren_offset = 0usize;
    for ip in inlines {
        if let Inline::Image { alt, url, .. } = ip {
            match crate::mdx::common::docx_image::load(
                url,
                image_base_dir,
                MAX_INLINE_IMAGE_WIDTH_EMU,
            ) {
                Ok(pic) => p = p.add_run(Run::new().add_image(pic)),
                Err(error) => {
                    eprintln!("  警告：{error:#}");
                    p = p.add_run(
                        Run::new()
                            .add_text(image_error_text(alt, url))
                            .fonts(font_set(font))
                            .size(size),
                    );
                }
            }
            continue;
        }
        let mut pieces = Vec::new();
        push_styled(ip, false, false, &mut pieces);
        for (text, bold, kai_style, label) in pieces {
            // 自动生成的列表编号（`Inline::ListLabel`）按正文普通文字排，不套括号楷体/四号。
            if label {
                let mut run = Run::new().add_text(&text).fonts(font_set(font)).size(size);
                if bold {
                    run = run.bold();
                }
                p = p.add_run(run);
                continue;
            }
            let chars = text.chars().count();
            let mask = paren_mask
                .as_ref()
                .map(|all| &all[paren_offset..paren_offset + chars]);
            paren_offset += chars;
            // 完整括号内改成楷体（括号本身一起换）；先按原始字符切片。
            // 三个状态分开记：括号内、纯强调、普通正文。
            let mut styled: Vec<(String, bool, bool)> = Vec::new();
            for (index, ch) in text.chars().enumerate() {
                let paren = mask.is_some_and(|mask| mask[index]);
                let emphasis = kai_style && !paren;
                let merge = styled
                    .last()
                    .is_some_and(|last| last.1 == emphasis && last.2 == paren);
                if merge {
                    if let Some(last) = styled.last_mut() {
                        last.0.push(ch);
                    }
                } else {
                    styled.push((ch.to_string(), emphasis, paren));
                }
            }
            for (text, emphasis, paren) in styled {
                let mut run = Run::new().add_text(&text);
                // 中文排版不排斜体、不写 w:i：括号内保持楷体，加粗在原字面上叠加；
                // 其余 bold 优先排加粗；纯强调在楷体容器里用黑体、普通正文里用楷体。
                if paren {
                    run = run.fonts(font_set(kai_font())).size(paren_size);
                    if bold {
                        run = run.bold();
                    }
                } else if bold {
                    run = run.fonts(font_set(font)).size(size).bold();
                } else if emphasis {
                    let emphasis_font = if kai_container {
                        head_font()
                    } else {
                        kai_font()
                    };
                    run = run.fonts(font_set(emphasis_font)).size(size);
                } else {
                    run = run.fonts(font_set(font)).size(size);
                }
                p = p.add_run(run);
            }
        }
    }
    p
}

fn sole_image(inlines: &[Inline]) -> Option<(&str, &str)> {
    let meaningful: Vec<&Inline> = inlines
        .iter()
        .filter(|inline| !matches!(inline, Inline::Text(text) if text.trim().is_empty()))
        .collect();
    match meaningful.as_slice() {
        [Inline::Image { alt, url, .. }] => Some((alt.as_str(), url.as_str())),
        _ => None,
    }
}

fn image_error_text(alt: &str, url: &str) -> String {
    let label = if alt.trim().is_empty() {
        url
    } else {
        alt.trim()
    };
    format!("[图片加载失败：{label}]")
}

fn add_image_error_paragraph(docx: Docx, alt: &str, url: &str) -> Docx {
    docx.add_paragraph(
        Paragraph::new().align(AlignmentType::Center).add_run(
            Run::new()
                .add_text(image_error_text(alt, url))
                .fonts(font_set(body_font()))
                .size(body_size()),
        ),
    )
}

fn page_break(docx: Docx) -> Docx {
    docx.add_paragraph(Paragraph::new().page_break_before(true))
}

fn add_table_caption(docx: Docx, caption: &str) -> Docx {
    let size = if official() { 28 } else { SIZE_BODY };
    docx.add_paragraph(
        Paragraph::new()
            .align(AlignmentType::Center)
            .keep_next(true)
            .line_spacing(
                LineSpacing::new()
                    .before(120)
                    .after(120)
                    .line(body_line())
                    .line_rule(body_line_rule()),
            )
            .add_run(
                Run::new()
                    .add_text(caption)
                    .fonts(font_set(body_font()))
                    .size(size),
            ),
    )
}

fn add_figure_caption(docx: Docx, caption: &str) -> Docx {
    add_table_caption(docx, caption)
}

fn add_code_block(mut docx: Docx, content: &str) -> Docx {
    for line in content.lines().filter(|line| !line.is_empty()) {
        docx = add_body_paragraph(docx, |p| {
            p.indent(Some(first_line_indent()), None, None, None)
                .add_run(
                    Run::new()
                        .add_text(line)
                        .fonts(font_set(body_font()))
                        .size(body_size()),
                )
        });
    }
    docx
}

fn add_table(
    docx: Docx,
    rows: &[Vec<String>],
    spans: &[TableSpan],
    header_rows: usize,
    numbered: bool,
) -> Docx {
    if rows.is_empty() {
        return docx;
    }
    let column_layout = analyze_table(rows, spans, header_rows);
    let max_cols = column_layout.len();
    if max_cols == 0 {
        return docx;
    }
    let grid = to_docx_grid(&column_layout, TABLE_CONTENT_WIDTH_TWIPS, SIZE_BODY * 10);

    let mut table_rows = Vec::new();
    for (row_idx, row) in rows.iter().enumerate() {
        let mut cells = Vec::new();
        let mut col_idx = 0;
        while col_idx < grid.len() {
            let span = span_at(spans, row_idx, col_idx);
            // 横向合并格只在锚点列写一格（gridSpan），同行被它盖住的列跳过；
            // 纵向合并的续行照样要写一格 vMerge=continue 占位。
            if span.is_some_and(|span| span.column != col_idx) {
                col_idx += 1;
                continue;
            }
            let column_span = span
                .map_or(1, |span| span.column_span)
                .min(grid.len() - col_idx);
            let width = grid[col_idx..col_idx + column_span].iter().sum::<usize>();
            let continuation = span.is_some_and(|span| span.row != row_idx);
            let cell_data = if continuation {
                ""
            } else {
                row.get(col_idx).map(String::as_str).unwrap_or("")
            };
            // 左对齐正文格两端对齐；序号表整行合并的分组行仍靠左并整格排楷体。
            let column_alignment = cell_alignment(
                rows,
                spans,
                header_rows,
                &column_layout,
                numbered,
                row_idx,
                col_idx,
            );
            let group_row =
                numbered && column_span == grid.len() && column_alignment == ColumnAlignment::Left;
            let align = match column_alignment {
                _ if group_row => AlignmentType::Left,
                ColumnAlignment::Left => AlignmentType::Both,
                ColumnAlignment::Center => AlignmentType::Center,
            };
            // 表头（多行表头的每一行）黑体加粗；表体解析 cell 内的 **加粗**/*斜体* 行内格式。
            let is_header = row_idx < header_rows.max(1);
            let mut p = Paragraph::new().align(align);
            // 单元格里写了 `<br>`：逐行写，行间插软回车，仍是同一段（与 PDF 一致）。
            let inlines = cell_lines(cell_data)
                .into_iter()
                .enumerate()
                .flat_map(|(index, line)| {
                    let parsed = crate::mdx::common::inline::parse(line);
                    (index > 0)
                        .then_some(None)
                        .into_iter()
                        .chain(parsed.into_iter().map(Some))
                })
                .collect::<Vec<_>>();
            for ip in inlines {
                let Some(ip) = ip else {
                    p = p.add_run(Run::new().add_break(BreakType::TextWrapping));
                    continue;
                };
                let mut pieces = Vec::new();
                push_styled(&ip, false, false, &mut pieces);
                for (text, bold, kai_style, _label) in pieces {
                    let mut run = Run::new().add_text(&text).size(SIZE_BODY);
                    if is_header {
                        // 表头：行内标记已拍平，统一表头黑体加粗，不受局部强调影响。
                        run = run.fonts(font_set(head_font())).bold();
                    } else if group_row {
                        // 序号表的分组行整格楷体；组内的纯强调改排黑体不加粗。
                        if kai_style && !bold {
                            run = run.fonts(font_set(head_font()));
                        } else {
                            run = run.fonts(font_set(kai_font()));
                            if bold {
                                run = run.bold();
                            }
                        }
                    } else if bold {
                        run = run.fonts(font_set(body_font())).bold();
                    } else if kai_style {
                        // 中文排版不排斜体：强调用楷体字面表达（与正文 add_inlines 一致）。
                        run = run.fonts(font_set(kai_font()));
                    } else {
                        run = run.fonts(font_set(body_font()));
                    }
                    p = p.add_run(run);
                }
            }
            // 竖向居中与 TeX 一致；纵向合并格尤其看得出来。
            let mut cell = TableCell::new()
                .width(width, WidthType::Dxa)
                .vertical_align(VAlignType::Center)
                .add_paragraph(p);
            if column_span > 1 {
                cell = cell.grid_span(column_span);
            }
            if span.is_some_and(|span| span.row_span > 1) {
                cell = cell.vertical_merge(if continuation {
                    VMergeType::Continue
                } else {
                    VMergeType::Restart
                });
            }
            cells.push(cell);
            col_idx += column_span;
        }
        table_rows.push(TableRow::new(cells));
    }

    let table_width = grid.iter().sum();
    let table = Table::new(table_rows)
        .set_grid(grid)
        .width(table_width, WidthType::Dxa)
        .layout(TableLayoutType::Fixed)
        .set_borders(
            TableBorders::new()
                .set(TableBorder::new(TableBorderPosition::Top).size(4))
                .set(TableBorder::new(TableBorderPosition::Left).size(4))
                .set(TableBorder::new(TableBorderPosition::Bottom).size(4))
                .set(TableBorder::new(TableBorderPosition::Right).size(4))
                .set(TableBorder::new(TableBorderPosition::InsideH).size(4))
                .set(TableBorder::new(TableBorderPosition::InsideV).size(4)),
        );
    docx.add_table(table)
}

// ============================================================
// 引文与文框（对齐 md2tex.cls 的 mdxquote / mdxboxtblr）
// ============================================================

/// 两个正文汉字宽（14pt × 2）。
const INDENT_BODY_2EM: i32 = 560;
/// 文框内文小四，行距 20pt；首行缩进两个小四汉字。
const SIZE_BOX: usize = 24;
const LINE_BOX: i32 = 400;
const INDENT_BOX_2EM: i32 = 480;
/// 文框底色，与 TeX 的 `black!7` 相当。
const BOX_FILL: &str = "EDEDED";

/// 引用块逐行的行内内容，列表项前面补上前缀。
fn quote_item_inlines(items: &[QuoteItem]) -> Vec<Vec<Inline>> {
    let mut list_no = 0;
    items
        .iter()
        .map(|item| match item {
            QuoteItem::List { content, .. } => {
                list_no += 1;
                let mut inlines = vec![Inline::Text(quote_list_prefix(list_no))];
                inlines.extend(content.iter().cloned());
                inlines
            }
            _ => {
                list_no = 0;
                item.inlines().to_vec()
            }
        })
        .collect()
}

/// 引文：楷体、与正文同字号，左右各缩进两字、首行再缩进两字，前后各空半行；
/// 出处行靠右、不缩进。
fn add_citation(mut docx: Docx, items: &[QuoteItem], image_base_dir: &Path) -> Docx {
    let last = items.len().saturating_sub(1);
    for (index, (item, inlines)) in items.iter().zip(quote_item_inlines(items)).enumerate() {
        let mut spacing = LineSpacing::new()
            .line(body_line())
            .line_rule(body_line_rule());
        if index == 0 {
            spacing = spacing.before(240);
        }
        if index == last {
            spacing = spacing.after(240);
        }
        let p = Paragraph::new().line_spacing(spacing);
        let p = match item {
            QuoteItem::Source(_) => p.align(AlignmentType::Right).indent(
                Some(INDENT_BODY_2EM),
                None,
                Some(INDENT_BODY_2EM),
                None,
            ),
            _ => p.align(AlignmentType::Both).indent(
                Some(INDENT_BODY_2EM),
                Some(SpecialIndentType::FirstLine(INDENT_BODY_2EM)),
                Some(INDENT_BODY_2EM),
                None,
            ),
        };
        docx = docx.add_paragraph(add_inlines_with(
            p,
            &inlines,
            image_base_dir,
            kai_font(),
            body_size(),
            true,
            false,
            false,
        ));
    }
    docx
}

/// 文框：一格满版心宽的表格，细框浅灰底；标题"专栏 2.1　标题"黑体居中，
/// 内文楷体小四。整栏一格，Word 默认允许跨页断开。前后各留半行空。
fn add_box(
    docx: Docx,
    name: &str,
    number: &str,
    title: &[Inline],
    items: &[QuoteItem],
    image_base_dir: &Path,
) -> Docx {
    let title_paragraph = Paragraph::new()
        .align(AlignmentType::Center)
        .line_spacing(
            LineSpacing::new()
                .line(LINE_BOX)
                .line_rule(LineSpacingType::AtLeast)
                .before(120)
                .after(80),
        )
        .add_run(
            Run::new()
                .add_text(format!("{name} {number}\u{3000}"))
                .fonts(font_set(head_font()))
                .size(SIZE_BOX),
        );
    let title_paragraph = add_inlines_with(
        title_paragraph,
        title,
        image_base_dir,
        head_font(),
        SIZE_BOX,
        true,
        false,
        false,
    );
    let mut cell = TableCell::new()
        .width(TABLE_CONTENT_WIDTH_TWIPS, WidthType::Dxa)
        .shading(Shading::new().fill(BOX_FILL))
        .add_paragraph(title_paragraph);
    let lines = quote_item_inlines(items);
    let last = lines.len().saturating_sub(1);
    for (index, inlines) in lines.iter().enumerate() {
        let mut spacing = LineSpacing::new()
            .line(LINE_BOX)
            .line_rule(LineSpacingType::AtLeast);
        if index == last {
            spacing = spacing.after(160);
        }
        let p = Paragraph::new()
            .align(AlignmentType::Both)
            .indent(
                Some(0),
                Some(SpecialIndentType::FirstLine(INDENT_BOX_2EM)),
                None,
                None,
            )
            .line_spacing(spacing);
        cell = cell.add_paragraph(add_inlines_with(
            p,
            inlines,
            image_base_dir,
            kai_font(),
            SIZE_BOX,
            true,
            false,
            false,
        ));
    }
    let border = |position| TableBorder::new(position).size(5);
    let table = Table::new(vec![TableRow::new(vec![cell])])
        .set_grid(vec![TABLE_CONTENT_WIDTH_TWIPS])
        .width(TABLE_CONTENT_WIDTH_TWIPS, WidthType::Dxa)
        .layout(TableLayoutType::Fixed)
        .margins(TableCellMargins::new().margin(0, 240, 0, 240))
        .set_borders(
            TableBorders::with_empty()
                .set(border(TableBorderPosition::Top))
                .set(border(TableBorderPosition::Left))
                .set(border(TableBorderPosition::Bottom))
                .set(border(TableBorderPosition::Right)),
        );
    box_spacer(box_spacer(docx).add_table(table))
}

/// 文框前后的半行空（TeX 的 presep / postsep）。
fn box_spacer(docx: Docx) -> Docx {
    docx.add_paragraph(
        Paragraph::new().line_spacing(
            LineSpacing::new()
                .line(240)
                .line_rule(LineSpacingType::Exact),
        ),
    )
}

// ============================================================
// 中文章节序号
// ============================================================

fn chinese_chapter(num: usize) -> String {
    use crate::mdx::common::numbering::number_to_chinese;
    number_to_chinese(num)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mdx::common::ast::Inline;

    fn paragraph_texts(docx: &Docx) -> Vec<String> {
        docx.document
            .children
            .iter()
            .filter_map(|child| match child {
                DocumentChild::Paragraph(paragraph) => Some(paragraph.raw_text()),
                _ => None,
            })
            .collect()
    }

    fn toc_count(docx: &Docx) -> usize {
        paragraph_texts(docx)
            .iter()
            .filter(|t| t.as_str() == "目  录")
            .count()
    }

    /// 按文档顺序列出各分节的页码：(页脚里的域代码, 是否从 1 起)。
    /// 封面那一节没有页脚，域代码为空串。
    fn section_page_numbers(markdown: &str) -> Vec<(String, bool)> {
        let blocks = parser::parse(markdown);
        let xml = build_docx(&blocks, &Metadata::default(), PathBuf::from(".")).build();
        let document = String::from_utf8(xml.document).unwrap();
        let footers: Vec<String> = xml
            .footers
            .iter()
            .map(|f| String::from_utf8(f.clone()).unwrap())
            .collect();
        let instr = regex::Regex::new(r"<w:instrText[^>]*>([^<]*)</w:instrText>").unwrap();
        let footer_ref = regex::Regex::new(r#"footerReference[^>]*r:id="rIdFooter(\d+)""#).unwrap();
        document
            .split("<w:sectPr")
            .skip(1)
            .map(|sect| {
                let sect = &sect[..sect.find("</w:sectPr>").unwrap()];
                let code = footer_ref
                    .captures(sect)
                    .map(|c| {
                        let n: usize = c[1].parse().unwrap();
                        instr
                            .captures_iter(&footers[n - 1])
                            .map(|m| m[1].trim().to_string())
                            .collect::<Vec<_>>()
                            .join("|")
                    })
                    .unwrap_or_default();
                (code, sect.contains(r#"w:pgNumType w:start="1""#))
            })
            .collect()
    }

    /// 没有目录：封面不编页码，正文阿拉伯页码从 1 起。
    #[test]
    fn pages_without_toc() {
        assert_eq!(
            section_page_numbers(
                "<!-- [摘要] -->\n\n摘要。\n\n<!-- [正文] -->\n\n## 引言\n\n正文。\n"
            ),
            vec![(String::new(), false), ("PAGE".into(), true)]
        );
    }

    /// 目录在最前：目录大写罗马，其后正文从 1 起。
    #[test]
    fn pages_with_toc_first() {
        assert_eq!(
            section_page_numbers(
                "<!-- [目录] -->\n\n<!-- [摘要] -->\n\n摘要。\n\n## 引言\n\n正文。\n"
            ),
            vec![
                (String::new(), false),
                (r"PAGE \* ROMAN".into(), true),
                ("PAGE".into(), true),
            ]
        );
    }

    /// 目录插在摘要与正文之间：摘要小写罗马，目录大写罗马，正文从 1 起。
    #[test]
    fn pages_with_toc_between_abstract_and_body() {
        assert_eq!(
            section_page_numbers(
                "<!-- [摘要] -->\n\n摘要。\n\n<!-- [目录] -->\n\n<!-- [正文] -->\n\n## 引言\n\n正文。\n"
            ),
            vec![
                (String::new(), false),
                (r"PAGE \* roman".into(), true),
                (r"PAGE \* ROMAN".into(), true),
                ("PAGE".into(), true),
            ]
        );
    }

    /// 目录在正文中间：目录后的页码接着目录前的页号数（加上书签所在页的页号）。
    #[test]
    fn pages_with_toc_inside_body() {
        let md = "## 引言\n\n正文。\n\n<!-- [目录] -->\n\n## 结论\n\n正文。\n";
        assert_eq!(
            section_page_numbers(md),
            vec![
                (String::new(), false),
                ("PAGE".into(), true),
                (r"PAGE \* ROMAN".into(), true),
                (format!("=|PAGE|+|PAGEREF {BOOKMARK_BEFORE_TOC}"), true),
            ]
        );
        let xml = build_docx(&parser::parse(md), &Metadata::default(), PathBuf::from(".")).build();
        let document = String::from_utf8(xml.document).unwrap();
        assert!(document.contains(&format!(r#"w:name="{BOOKMARK_BEFORE_TOC}""#)));
    }

    /// 没写 `<!-- [目录] -->` 就不排目录；写了多处只排一次。
    #[test]
    fn toc_only_where_marked_and_only_once() {
        let heading = Block::Heading {
            level: 2,
            line: 1,
            text: "引言".into(),
        };
        let mut e = MainEmitter::new();
        let docx = e.emit_all(Docx::new(), std::slice::from_ref(&heading));
        assert_eq!(toc_count(&docx), 0);

        let mut e = MainEmitter::new();
        let docx = e.emit_all(
            Docx::new(),
            &[
                Block::Marker(MarkerKind::Abstract),
                Block::Paragraph(vec![Inline::Text("摘要".into())]),
                Block::Toc,
                heading,
                Block::Toc,
            ],
        );
        assert_eq!(toc_count(&docx), 1);
        let texts = paragraph_texts(&docx);
        let abstract_at = texts.iter().position(|t| t == "摘要").unwrap();
        let toc_title_at = texts.iter().position(|t| t == "目  录").unwrap();
        let chapter_at = texts.iter().position(|t| t.contains("引言")).unwrap();
        assert!(
            abstract_at < toc_title_at && toc_title_at < chapter_at,
            "{texts:?}"
        );
    }

    /// 目录标记写在版本变更记录区段里，也留在主体按原位置排。
    #[test]
    fn split_keeps_toc_in_main() {
        let blocks = vec![
            Block::Marker(MarkerKind::Changelog),
            Block::Toc,
            Block::Paragraph(vec![Inline::Text("v1.0 初版".into())]),
        ];
        let split = split_blocks(&blocks);
        assert!(split.main.iter().any(|b| matches!(b, Block::Toc)));
        assert!(!split.changelog.iter().any(|b| matches!(b, Block::Toc)));
    }

    #[test]
    fn split_extracts_title_and_changelog() {
        let blocks = vec![
            Block::Heading {
                level: 1,
                line: 1,
                text: "测试报告".into(),
            },
            Block::Marker(MarkerKind::Changelog),
            Block::Paragraph(vec![Inline::Text("v1.0 初版".into())]),
            Block::Marker(MarkerKind::Body),
            Block::Heading {
                level: 2,
                line: 1,
                text: "引言".into(),
            },
            Block::Paragraph(vec![Inline::Text("正文".into())]),
        ];
        let split = split_blocks(&blocks);
        assert_eq!(split.title.as_deref(), Some("测试报告"));
        assert_eq!(split.changelog.len(), 1);
        assert!(
            split
                .main
                .iter()
                .any(|b| matches!(b, Block::Heading { level: 2, .. }))
        );
    }

    /// 引文逐行成段、楷体缩进；文框是一格表格，标题带"名称 章号.序号"，每种名称各编各的号。
    #[test]
    fn quotes_become_indented_paragraphs_and_a_numbered_box() {
        let mut e = MainEmitter::new();
        let blocks = crate::mdx::parser::parse(
            "## 实践\n\n> 引文\n> ——《意见》\n\n> [!专栏] 做法\n>\n> 一是……\n\n> [!案例] 某市\n\n> [!专栏] 又一个\n",
        );
        let docx = e.emit_all(Docx::new(), &blocks);
        let texts = paragraph_texts(&docx);
        assert!(texts.iter().any(|t| t == "引文"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "——《意见》"), "{texts:?}");
        let cell_texts: Vec<String> = docx
            .document
            .children
            .iter()
            .filter_map(|child| match child {
                DocumentChild::Table(table) => Some(table),
                _ => None,
            })
            .flat_map(|table| &table.rows)
            .flat_map(|TableChild::TableRow(row)| &row.cells)
            .flat_map(|TableRowChild::TableCell(cell)| &cell.children)
            .filter_map(|content| match content {
                TableCellContent::Paragraph(paragraph) => Some(paragraph.raw_text()),
                _ => None,
            })
            .collect();
        // 每种名称各编各的号
        assert_eq!(
            cell_texts,
            vec![
                "专栏 1.1\u{3000}做法",
                "一是……",
                "案例 1.1\u{3000}某市",
                "专栏 1.2\u{3000}又一个"
            ]
        );
    }

    #[test]
    fn main_emitter_numbers_chapters() {
        let mut e = MainEmitter::new();
        let docx = Docx::new();
        let docx = e.emit(
            docx,
            &Block::Heading {
                level: 2,
                line: 1,
                text: "引言".into(),
            },
        );
        let docx = e.emit(
            docx,
            &Block::Heading {
                level: 3,
                line: 1,
                text: "背景".into(),
            },
        );
        let _ = e.emit(
            docx,
            &Block::Heading {
                level: 4,
                line: 1,
                text: "动机".into(),
            },
        );
        assert_eq!(e.chapter, 1);
        assert_eq!(e.section, 1);
        assert_eq!(e.subsection, 1);
    }

    #[test]
    fn main_emitter_appendix_letters() {
        let mut e = MainEmitter::new();
        e.handle_marker(MarkerKind::Appendix);
        let docx = Docx::new();
        let docx = e.emit(
            docx,
            &Block::Heading {
                level: 2,
                line: 1,
                text: "数据集".into(),
            },
        );
        let _ = e.emit(
            docx,
            &Block::Heading {
                level: 2,
                line: 1,
                text: "代码".into(),
            },
        );
        assert_eq!(e.appendix_idx, 2);
    }

    #[test]
    fn docx_fallback_reconstructs_citation_source() {
        let (text, bold, italic) =
            inline_run_style(&Inline::Citation(vec!["a".into(), "b".into()]));
        assert_eq!(text, "[@a; @b]");
        assert!(!bold);
        assert!(!italic);
    }

    #[test]
    fn cover_uses_front_matter_fields() {
        let metadata = Metadata {
            security: Some("机密".into()),
            security_years: Some("5年".into()),
            doc_type: Some("技术实现方案".into()),
            doc_number: Some("XX-2026-001".into()),
            version: Some("V2.1".into()),
            institution: Some("某研究所".into()),
            date: Some("2026-07".into()),
            title: Some("系统报告".into()),
            ident: Some("项目编号：XM-2026-014".into()),
            ..Metadata::default()
        };
        let docx = add_cover(Docx::new(), metadata.title.as_deref(), &metadata, &[]);
        let text = paragraph_texts(&docx).join("\n");

        for expected in [
            "机密★5年",
            "编号：XX-2026-001",
            "（V2.1）",
            "技术实现方案",
            "项目编号：XM-2026-014",
            "系统报告",
            "立项论证",
            "技术实现",
            "某研究所",
            "二〇二六年七月",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in {text:?}");
        }
        let xml = String::from_utf8(docx.build().document).unwrap();
        let at = xml.find("机密★5年").expect("密级应进 Word 封面");
        let run = &xml[xml[..at].rfind("<w:r>").expect("密级应在独立 run")..at];
        assert!(
            run.contains("w:val=\"32\""),
            "封面密级应为三号（16pt = 32 半磅）：{run}"
        );
    }

    #[test]
    fn research_cover_prints_byline_and_original_title_but_no_stage_strip() {
        let metadata = Metadata {
            security: Some("公开".into()),
            doc_type: Some("外文翻译".into()),
            byline: Some("编译：信息资源处".into()),
            original_title: Some("AI Risk Management Framework".into()),
            ..Metadata::default()
        };
        let docx = add_cover(Docx::new(), Some("人工智能风险管理框架"), &metadata, &[]);
        let text = paragraph_texts(&docx).join("\n");
        assert!(text.contains("编译：信息资源处"), "{text}");
        assert!(text.contains("AI Risk Management Framework"), "{text}");
        assert!(!text.contains("立项论证"), "研究类不印阶段条：{text}");
        assert!(!text.contains("公开"), "公开件不标密级：{text}");
    }

    #[test]
    fn cover_title_uses_the_host_line_breaks() {
        let metadata = Metadata {
            title_lines: Some(vec!["全市一体化政务数据共享".into(), "平台建设项目".into()]),
            ..Metadata::default()
        };
        let docx = add_cover(
            Docx::new(),
            Some("全市一体化政务数据共享平台建设项目"),
            &metadata,
            &[],
        );
        let xml = String::from_utf8(docx.build().document).unwrap();
        let title = xml
            .split("<w:p>")
            .find(|p| p.contains("全市一体化政务数据共享"))
            .unwrap();
        assert!(title.contains("<w:br w:type=\"textWrapping\""), "{title}");
        assert!(title.contains("平台建设项目"), "{title}");
    }

    #[test]
    fn official_body_title_compresses_and_wraps_like_gongwen_titles() {
        let compressed = "一二三四五六七八九十一二三四五六七八九十一";
        let layout = crate::export::title::official_report_title_layout(compressed);
        let xml = String::from_utf8(
            Docx::new()
                .add_paragraph(official_body_title_paragraph(compressed, false))
                .build()
                .document,
        )
        .unwrap();
        assert!(
            xml.contains(&format!(r#"<w:w w:val="{}""#, layout.scale_percent)),
            "公文主标题仅横向缩放：{xml}"
        );
        assert!(!xml.contains("textWrapping"), "压缩保持单行：{xml}");

        let long = "关于转发国家互联网信息办公室有关网络安全和信息化工作重点任务实施方案的通知";
        let xml = String::from_utf8(
            Docx::new()
                .add_paragraph(official_body_title_paragraph(long, false))
                .build()
                .document,
        )
        .unwrap();
        assert!(
            xml.contains(r#"w:type="textWrapping""#),
            "长标题应换行：{xml}"
        );
        for line in crate::export::title::official_report_title_layout(long).lines {
            assert!(xml.contains(&line), "缺少分行 {line:?}：{xml}");
        }
    }

    #[test]
    fn cover_title_scale_follows_the_resolved_cover_style_in_word() {
        use crate::models::ResearchCoverStyle;
        let title = "全市一体化政务数据共享平台建设项目";
        let terminal =
            crate::export::title::research_cover_title_layout(ResearchCoverStyle::Terminal, title);
        assert!(terminal.scale_percent < 100);
        let metadata = Metadata {
            template: Some("terminal".into()),
            title_scale: Some(terminal.scale_percent),
            ..Metadata::default()
        };
        let xml = String::from_utf8(
            add_cover(Docx::new(), Some(title), &metadata, &[])
                .build()
                .document,
        )
        .unwrap();
        assert!(
            xml.contains(&format!(r#"<w:w w:val="{}""#, terminal.scale_percent)),
            "终端封面应使用终端版式的压缩比：{xml}"
        );

        let briefing =
            crate::export::title::research_cover_title_layout(ResearchCoverStyle::Briefing, title);
        assert!(briefing.scale_percent < 100);
        let metadata = Metadata {
            cover_style: Some("briefing".into()),
            title_scale: Some(briefing.scale_percent),
            ..Metadata::default()
        };
        let xml = String::from_utf8(
            add_cover(Docx::new(), Some(title), &metadata, &[])
                .build()
                .document,
        )
        .unwrap();
        assert!(
            xml.contains(&format!(r#"<w:w w:val="{}""#, briefing.scale_percent)),
            "内参封面应使用内参版式的压缩比：{xml}"
        );
    }

    #[test]
    fn cover_title_compresses_a_small_overflow() {
        let title = "全市一体化政务数据共享平台建设项目";
        let layout = crate::export::title::cover_title_layout(title);
        assert_eq!(layout.lines, [title]);
        assert!(layout.scale_percent < 100);
        let metadata = Metadata {
            title_scale: Some(layout.scale_percent),
            ..Metadata::default()
        };
        let docx = add_cover(Docx::new(), Some(title), &metadata, &[]);
        let xml = String::from_utf8(docx.build().document).unwrap();
        let para = xml
            .split("<w:p>")
            .find(|p| p.contains(title))
            .expect("应有封面题名段");
        assert!(
            para.contains(&format!(r#"<w:w w:val="{}""#, layout.scale_percent)),
            "封面题名同样横向压缩：{para}"
        );
        assert!(!para.contains("textWrapping"), "{para}");
    }

    #[test]
    fn section_markers_avoid_duplicate_titles_and_support_h1_appendix() {
        let blocks = parser::parse(
            "<!-- [参考文献] -->\n# 参考文献\n<!-- [文献列表] -->\n- 条目\n<!-- [附录] -->\n# 数据集\n## 说明\n",
        );
        let mut emitter = MainEmitter::new();
        let docx = emitter.emit_all(Docx::new(), &blocks);
        let texts = paragraph_texts(&docx);

        assert_eq!(texts.iter().filter(|text| *text == "参考文献").count(), 1);
        assert!(texts.iter().any(|text| text == "[1] 条目"));
        assert!(texts.iter().any(|text| text == "附录 A 数据集"));
        assert!(texts.iter().any(|text| text == "说明"));
    }

    #[test]
    fn research_lists_use_two_character_first_line_indent() {
        let mut state = ListState::default();
        assert_eq!(state.next_prefix(1), "⑴ ");
        assert_eq!(state.next_prefix(2), "① ");
        assert_eq!(state.next_prefix(3), "(A) ");
        assert_eq!(state.next_prefix(4), "(a) ");
        assert_eq!(state.next_prefix(5), "I. ");
        assert_eq!(state.next_prefix(6), "i. ");

        let mut docx = Docx::new();
        for level in 1..=6 {
            docx = add_list_paragraph(
                docx,
                level,
                "⑴ ",
                &[Inline::Text(format!("第{level}级"))],
                Path::new("."),
            );
        }
        for child in &docx.document.children {
            let paragraph = match child {
                DocumentChild::Paragraph(paragraph) => paragraph,
                other => panic!("expected paragraph, got {other:?}"),
            };
            let indent = paragraph.property.indent.as_ref().expect("list indent");
            assert_eq!(indent.start, Some(0));
            assert_eq!(
                indent.special_indent,
                Some(SpecialIndentType::FirstLine(560))
            );
        }
        let first = match &docx.document.children[0] {
            DocumentChild::Paragraph(paragraph) => paragraph,
            other => panic!("expected paragraph, got {other:?}"),
        };
        assert_eq!(first.raw_text(), "⑴ 第1级");
    }

    #[test]
    fn third_chapter_numbers_table_and_embeds_numbered_figure() {
        let dir = tempfile::tempdir().unwrap();
        let image_path = dir.path().join("figure.png");
        image::DynamicImage::new_rgb8(80, 40)
            .save_with_format(&image_path, image::ImageFormat::Png)
            .unwrap();
        let blocks = parser::parse(
            "<!-- [正文] -->\n## 1 第一章\n## 2 第二章\n## 3 第三章标题\n\
             Table: 数据表\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n\
             ![结构图](figure.png)\n",
        );
        let mut emitter = MainEmitter::with_image_base(dir.path().to_path_buf());
        let docx = emitter.emit_all(Docx::new(), &blocks);
        let texts = paragraph_texts(&docx);

        assert!(texts.iter().any(|text| text == "第三章 第三章标题"));
        assert!(texts.iter().any(|text| text == "表 1 数据表"));
        assert!(texts.iter().any(|text| text == "图 1 结构图"));
        assert!(docx.document.children.iter().any(|child| match child {
            DocumentChild::Paragraph(paragraph) => paragraph.children.iter().any(|child| {
                matches!(child, ParagraphChild::Run(run) if run.children.iter().any(|child| matches!(child, RunChild::Drawing(_))))
            }),
            _ => false,
        }));
    }

    #[test]
    fn table_uses_shared_research_tex_column_widths() {
        let rows = vec![
            vec!["序号".into(), "名称".into(), "详细说明".into()],
            vec!["1".into(), "短项".into(), "这是一段很长的说明文字。".into()],
            vec!["2".into(), "另一项".into(), "另一段较长的说明文字。".into()],
        ];
        let docx = add_table(Docx::new(), &rows, &[], 1, false);
        let table = match docx.document.children.last() {
            Some(DocumentChild::Table(table)) => table,
            other => panic!("expected table, got {other:?}"),
        };

        assert_eq!(table.grid[0], 560); // 2em at the 14pt body font size
        assert_eq!(table.grid.iter().sum::<usize>(), TABLE_CONTENT_WIDTH_TWIPS);
        assert!(table.grid[2] > table.grid[1]);
    }

    /// 单元格的 `<br>` 写成段内软回车，不印出字面的 `<br>`。
    #[test]
    fn table_cell_breaks_become_soft_returns() {
        let rows = vec![
            vec!["单位".into(), "联系方式".into()],
            vec!["办公室".into(), "张某<br>电话".into()],
        ];
        let docx = add_table(Docx::new(), &rows, &[], 1, false);
        let xml = String::from_utf8(docx.document.build()).unwrap();
        assert_eq!(
            xml.matches(r#"<w:br w:type="textWrapping""#).count(),
            1,
            "{xml}"
        );
        assert!(!xml.contains("&lt;br&gt;"), "{xml}");
    }

    fn main_texts(markdown: &str) -> Vec<String> {
        let mut e = MainEmitter::new();
        let docx = e.emit_all(Docx::new(), &parser::parse(markdown));
        paragraph_texts(&docx)
    }

    /// 部分段的 `#` 排成"第一部分"+题目，章号跨部分连续。
    #[test]
    fn part_marker_numbers_parts_and_keeps_chapters_running() {
        let texts = main_texts(concat!(
            "<!-- [部分] -->\n\n",
            "# 第一部分 现状分析\n\n",
            "## 研究背景\n\n",
            "# 对策建议\n\n",
            "## 总体思路\n",
        ));
        assert!(texts.iter().any(|t| t == "第一部分\n现状分析"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "第二部分\n对策建议"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "第一章 研究背景"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "第二章 总体思路"), "{texts:?}");
    }

    /// 不编号子树不占章节号；表题全篇连续编号，不随章变化。
    #[test]
    fn unnumbered_subtree_skips_numbers_and_uses_free_captions() {
        let texts = main_texts(concat!(
            "<!-- [不编号] -->\n",
            "## 前言\n\n",
            "| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n\n: 前言表\n\n",
            "### 编写说明\n\n",
            "## 研究背景\n\n",
            "| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n\n: 背景表\n\n",
            "### 基本情况\n\n",
            "<!-- [不编号] -->\n",
            "## 结束语\n\n",
            "| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n\n: 结束表\n",
        ));
        for expected in [
            "前言",
            "表 1 前言表",
            "编写说明",
            "第一章 研究背景",
            "表 2 背景表",
            "1.1 基本情况",
            "结束语",
            "表 3 结束表",
        ] {
            assert!(
                texts.iter().any(|t| t == expected),
                "缺 {expected}：{texts:?}"
            );
        }
    }

    /// 报告题名只认正文区段的 `#`：部分段、摘要段里的 `#` 不能被拿去当题名。
    #[test]
    fn split_takes_the_title_only_from_the_body_section() {
        let blocks = parser::parse("<!-- [部分] -->\n\n# 现状分析\n\n## 研究背景\n");
        let split = split_blocks(&blocks);
        assert_eq!(split.title, None);
        assert!(
            split
                .main
                .iter()
                .any(|b| matches!(b, Block::Heading { level: 1, text, .. } if text == "现状分析"))
        );

        let blocks = parser::parse("<!-- [摘要] -->\n\n# 摘要\n\n<!-- [正文] -->\n\n# 某报告\n");
        assert_eq!(split_blocks(&blocks).title.as_deref(), Some("某报告"));
    }
}

#[cfg(test)]
mod research_docx_consistency_tests {
    use super::*;

    fn document_xml_of(docx: Docx) -> String {
        String::from_utf8(docx.build().document).unwrap()
    }

    fn texts_of(docx: &Docx) -> Vec<String> {
        docx.document
            .children
            .iter()
            .filter_map(|child| match child {
                DocumentChild::Paragraph(paragraph) => Some(paragraph.raw_text()),
                _ => None,
            })
            .collect()
    }

    fn run_for<'a>(xml: &'a str, needle: &str) -> &'a str {
        let at = xml.find(needle).unwrap_or_else(|| panic!("缺 {needle}"));
        let start = xml[..at]
            .rfind("<w:r>")
            .into_iter()
            .chain(xml[..at].rfind("<w:r "))
            .max()
            .unwrap();
        let end = xml[at..].find("</w:r>").unwrap() + at + "</w:r>".len();
        &xml[start..end]
    }

    #[test]
    fn table_header_and_nested_and_container_emphasis_fonts_in_xml() {
        let blocks = parser::parse(
            "<!-- [正文] -->\n## 测试\n\n| _要点_ |\n| --- |\n| *格强* |\n\n*单 **粗** 尾*\n\n> 引*引强*。\n",
        );
        let mut e = MainEmitter::new();
        let docx = e.emit_all(Docx::new(), &blocks);
        let xml = document_xml_of(docx);
        let head = run_for(&xml, "要点");
        assert!(
            head.contains(FONT_HEAD) && head.contains("<w:b") && !head.contains("<w:i"),
            "表头黑体：{head}"
        );
        let cell_em = run_for(&xml, "格强");
        assert!(
            cell_em.contains(FONT_KAI) && !cell_em.contains("<w:i"),
            "普通表格格强调楷体：{cell_em}"
        );

        let dan = run_for(&xml, "单");
        assert!(
            dan.contains(FONT_KAI) && !dan.contains("<w:b"),
            "外层强调楷体不加粗：{dan}"
        );
        let cu = run_for(&xml, "粗");
        assert!(
            cu.contains("<w:b") && !cu.contains(FONT_KAI),
            "嵌套内层加粗不丢：{cu}"
        );
        let quote_em = run_for(&xml, "引强");
        assert!(
            quote_em.contains(FONT_HEAD)
                && !quote_em.contains("<w:b")
                && !quote_em.contains("<w:i"),
            "引文内强调黑体不加粗：{quote_em}"
        );
    }

    #[test]
    fn consecutive_appendix_markers_match_pdf_for_letters_tables_and_figures() {
        let dir = tempfile::tempdir().unwrap();
        image::DynamicImage::new_rgb8(60, 30)
            .save(dir.path().join("fig.png"))
            .unwrap();
        let md = concat!(
            "<!-- [附录] -->\n# 第一份\n表：甲表\n\n| a |\n| --- |\n| 1 |\n\n![图甲](fig.png)\n\n",
            "<!-- [附录] -->\n# 第二份\n表：乙表\n\n| a |\n| --- |\n| 2 |\n\n![图乙](fig.png)\n"
        );
        let md_path = dir.path().join("r.md");
        std::fs::write(&md_path, md).unwrap();
        let blocks = parser::parse(md);
        for official in [false, true] {
            let _scope = OfficialScope::enter(official);
            let mut e = MainEmitter::with_image_base(dir.path().to_path_buf());
            let docx = e.emit_all(Docx::new(), &blocks);
            let texts = texts_of(&docx);
            if official {
                assert!(texts.iter().any(|t| t == "附录A 第一份"), "{texts:?}");
                assert!(
                    texts.iter().any(|t| t == "附录B 第二份"),
                    "第二份是 B：{texts:?}"
                );
            } else {
                assert!(texts.iter().any(|t| t == "附录 A 第一份"), "{texts:?}");
                assert!(
                    texts.iter().any(|t| t == "附录 B 第二份"),
                    "第二份是 B：{texts:?}"
                );
            }
            for t in ["表 1 甲表", "表 2 乙表", "图 1 图甲", "图 2 图乙"] {
                assert!(
                    texts.iter().any(|x| x == t),
                    "图表号连续不重编 {t}：{texts:?}"
                );
            }
        }

        let pdf = crate::mdx::typst_research::build(&md_path).unwrap();
        let mut appendix_prefixes = Vec::new();
        let mut table_nums = Vec::new();
        let mut fig_nums = Vec::new();
        for item in &pdf.blocks {
            match item {
                crate::mdx::typst_research::Item::Chapter {
                    prefix: Some(p), ..
                } if p.starts_with("附录") => {
                    appendix_prefixes.push(p.as_str());
                }
                crate::mdx::typst_research::Item::Table(t) => {
                    if let Some(n) = &t.number {
                        table_nums.push(n.as_str());
                    }
                }
                crate::mdx::typst_research::Item::Figure(f) if !f.number.is_empty() => {
                    fig_nums.push(f.number.as_str());
                }
                _ => {}
            }
        }
        assert_eq!(appendix_prefixes, ["附录A", "附录B"]);
        assert_eq!(table_nums, ["1", "2"]);
        assert_eq!(fig_nums, ["1", "2"]);
    }

    #[test]
    fn heading_and_cover_emphasis_clean_in_docx_xml() {
        let metadata = Metadata {
            title: Some("封面*题名*报告".into()),
            ..Metadata::default()
        };
        let mut docx = add_cover(Docx::new(), metadata.title.as_deref(), &metadata, &[]);
        let blocks = parser::parse("<!-- [正文] -->\n## 基本*概念*与趋势\n### 标题*强调* $x$\n");
        let mut e = MainEmitter::new();
        docx = e.emit_all(docx, &blocks);
        let xml = document_xml_of(docx);
        assert!(
            !xml.contains("*题名*") && !xml.contains("*概念*") && !xml.contains("*强调*"),
            "{xml}"
        );
        assert!(
            xml.contains("封面题名报告")
                && xml.contains("基本概念与趋势")
                && xml.contains("标题强调"),
            "{xml}"
        );
    }

    #[test]
    fn generated_list_labels_keep_body_font_and_size_not_paren_kai() {
        let p = Paragraph::new();
        let inlines = vec![
            Inline::ListLabel("（1）".into()),
            Inline::Text("正文（附注）".into()),
        ];
        for official in [false, true] {
            let _scope = OfficialScope::enter(official);
            let p = add_inlines_with(
                p.clone(),
                &inlines,
                Path::new("."),
                body_font(),
                body_size(),
                false,
                true,
                false,
            );
            let xml = document_xml_of(Docx::new().add_paragraph(p));
            let label = run_for(&xml, "（1）");
            assert!(
                label.contains(body_font()) && !label.contains(kai_font()),
                "列表编号按普通文字排，不套括号楷体：{label}"
            );
            assert!(
                label.contains(&format!("<w:sz w:val=\"{}\"", body_size())),
                "列表编号字号随正文：{label}"
            );
            let paren = run_for(&xml, "（附注）");
            assert!(
                paren.contains(kai_font())
                    && paren.contains(&format!("<w:sz w:val=\"{}\"", SIZE_BODY)),
                "正文行内括号仍是楷体四号：{paren}"
            );
        }
    }

    #[test]
    fn body_and_aligned_parentheses_use_kai_font_in_word() {
        let blocks = parser::parse(
            "<!-- [正文] -->\n## 测试\n\n\
             正文（附注）结束。\n\n\
             正文（**重点**）结束。\n\n\
             <!-- [居中] -->\n（独立居中）\n\n\
             <!-- [居右] -->\n（独立居右）\n\n\
             1. （列表附注）\n\n\
             | 列 |\n| --- |\n| 单元格（表注） |\n",
        );
        for official in [false, true] {
            let _scope = OfficialScope::enter(official);
            let mut e = MainEmitter::new();
            let xml = document_xml_of(e.emit_all(Docx::new(), &blocks));
            let kai = kai_font();
            let body_pt = body_size();
            for (needle, size) in [
                ("（附注）", if official { 28 } else { body_pt }),
                ("（独立居中）", body_pt),
                ("（独立居右）", body_pt),
                ("（列表附注）", if official { 28 } else { body_pt }),
            ] {
                let run = run_for(&xml, needle);
                assert!(
                    run.contains(kai),
                    "正文与独立行的括号（含括号本身）应排楷体：{run}"
                );
                assert!(
                    run.contains(&format!("<w:sz w:val=\"{size}\"")),
                    "括号字号应随行内/独立行区分（{needle}，{size} 半磅）：{run}"
                );
            }
            // 括号内加粗仍保持楷体，并在原字面上叠加粗体。
            let bold = run_for(&xml, "重点");
            assert!(
                bold.contains(kai) && bold.contains("<w:b"),
                "括号内加粗应保持楷体并加粗：{bold}"
            );
            // 表格格沿用表格自身版式，不套正文括号规则。
            let cell = run_for(&xml, "（表注）");
            assert!(!cell.contains(kai), "表格格不该换楷体：{cell}");
        }
    }
}
