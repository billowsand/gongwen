//! 列表与括号版式的跨端实测：用真实 Markdown 测试文件（`examples/list_paren_check.md`）
//! 跑预览布局、Typst 排版与 Word 导出，按逐字落点的字体、字号、行基线与 run 属性核对。
//!
//! 覆盖：单级段内、单级独立、多级独立、多级段内（紧贴引子带缩进子项）、多种括号
//! 单独成段、行内括号与列表编号混排；并在「默认圈号/数字编号」与「括号式编号」两套
//! 编号配置下各跑一遍。

use std::io::Read;
use std::ops::Range;

use crate::export::{
    MarkdownBlock, line_is_parenthesized_only, list_item_number_ranges,
    parse_markdown_located_with_numbering, render_list_number, write_docx_with_numbering,
};
use crate::models::{
    DraftInput, FontConfig, ListNumbering, NumberingConfig, TemplateKind, TemplateProfile,
};
use crate::preview::layout::append_numbered_inline;
use crate::preview::{Metrics, layout};
use crate::theme;
use crate::units::UnitDisplay;
use crate::visual_diff::ElementMarks;

const SOURCE: &str = include_str!("../../examples/list_paren_check.md");

fn paren_numbering() -> NumberingConfig {
    NumberingConfig {
        list1: ListNumbering::FullParen,
        list2: ListNumbering::HalfParen,
        ..NumberingConfig::default()
    }
}

fn official_input() -> DraftInput {
    let kind = TemplateKind::OfficialLetter;
    let mut input = DraftInput {
        kind,
        profile: TemplateProfile::for_kind(kind),
        ..Default::default()
    };
    let p = &mut input.profile;
    p.issuing_unit = "某某市民政局".into();
    p.department_code = "某民函".into();
    p.document_year = "2026".into();
    p.document_number = "18".into();
    p.recipient = "各区民政局".into();
    p.copies_to = "市财政局".into();
    p.responsible_unit = "养老服务处".into();
    p.contact_person = "张三".into();
    p.contact_phone = "010-12345678".into();
    p.reporting_leaders = "王局长".into();
    p.security_level = "秘密".into();
    p.security_period = "1年".into();
    input.date = "2026年9月30日".into();
    input
}

/// 两种编号配置下各段预期排出来的可见文字（不含首行缩进）。
#[derive(Debug)]
struct Expected {
    inline_single: &'static str,
    standalone_nested_head: &'static str,
    nested_tight: &'static str,
    mixed_paren: &'static str,
}

fn expected_for(default_cfg: bool) -> Expected {
    if default_cfg {
        Expected {
            inline_single: "要求如下：①制定方案；②落实责任。",
            standalone_nested_head: "1.主要任务：①完善制度；②强化督查；",
            nested_tight: "我们很好：1.不同的任务。①田径。2.很好的人生。",
            mixed_paren: "要求如下：①落实责任（牵头单位）；②加强督查。",
        }
    } else {
        Expected {
            inline_single: "要求如下：（1）制定方案；（2）落实责任。",
            standalone_nested_head: "(1)主要任务：（1）完善制度；（2）强化督查；",
            nested_tight: "我们很好：(1)不同的任务。（1）田径。(2)很好的人生。",
            mixed_paren: "要求如下：（1）落实责任（牵头单位）；（2）加强督查。",
        }
    }
}

/// 校验第一步：解析器切出的块类型与文字。返回供预览/PDF/Word 对照的 `located`。
fn check_parse_blocks(numbering: &NumberingConfig, expected: &Expected) {
    let located = parse_markdown_located_with_numbering(SOURCE, numbering);
    let has_block = |pred: &dyn Fn(&MarkdownBlock) -> bool| located.iter().any(|l| pred(&l.block));

    assert!(
        has_block(&|b| matches!(b, MarkdownBlock::Paragraph(t) if t == expected.inline_single)),
        "单级段内段不符：{located:#?}"
    );
    assert!(
        has_block(&|b| matches!(b, MarkdownBlock::Paragraph(t) if t == expected.nested_tight)),
        "多级段内段不符：{located:#?}"
    );
    assert!(
        has_block(&|b| matches!(b, MarkdownBlock::Paragraph(t) if t == expected.mixed_paren)),
        "混排段不符：{located:#?}"
    );
    assert!(has_block(
        &|b| matches!(b, MarkdownBlock::Paragraph(t) if t == "说明事项：")
    ));
    assert!(has_block(
        &|b| matches!(b, MarkdownBlock::OrderedListItem { number: 1, text, .. } if text == "第一项内容；")
    ));
    assert!(has_block(
        &|b| matches!(b, MarkdownBlock::OrderedListItem { number: 2, text, .. } if text == "第二项内容。")
    ));
    // 多级独立列表：父项 1 带子项圈号，父项 2 单独一项。
    assert!(
        has_block(
            &|b| matches!(b, MarkdownBlock::OrderedListItem { number: 1, text, .. }
                if format!("{}{text}", render_list_number(numbering.list2, 1))
                    == expected.standalone_nested_head)
        ),
        "独立多级父项1不符：{located:#?}"
    );
    assert!(has_block(
        &|b| matches!(b, MarkdownBlock::Paragraph(t) if t.contains("全角注释"))
    ));
}

/// 把一个 `LocatedBlock` 按预览正文的口径整理成（纯文字、编号范围、括号是否独立成行）。
fn preview_input_of(
    located: &crate::export::LocatedBlock,
    numbering: &NumberingConfig,
) -> (String, Vec<Range<usize>>, bool) {
    match &located.block {
        MarkdownBlock::Paragraph(text) => (
            text.clone(),
            located.generated_prefixes.clone(),
            line_is_parenthesized_only(text),
        ),
        MarkdownBlock::OrderedListItem {
            number,
            text,
            reference_list,
        } => {
            let prefix =
                crate::export::render_list_item_prefix(numbering.list2, *number, *reference_list);
            (
                format!("{prefix}{text}"),
                list_item_number_ranges(prefix.chars().count(), &located.generated_prefixes),
                false,
            )
        }
        _ => unreachable!("测试只查正文段与列表项"),
    }
}

/// 指定可见字符区间（`char` 下标）覆盖到的所有 section 的（字体族, 字号）去重集合。
fn fonts_in_char_range(
    job: &egui::text::LayoutJob,
    range: Range<usize>,
) -> Vec<(egui::FontFamily, f32)> {
    let byte_at = |idx: usize| -> usize {
        if idx >= job.text.chars().count() {
            job.text.len()
        } else {
            job.text.char_indices().nth(idx).unwrap().0
        }
    };
    let (b_start, b_end) = (byte_at(range.start), byte_at(range.end));
    let mut out: Vec<(egui::FontFamily, f32)> = Vec::new();
    for sec in &job.sections {
        let start_b: usize = sec.byte_range.start.into();
        let end_b: usize = sec.byte_range.end.into();
        if start_b < b_end && end_b > b_start {
            let entry = (sec.format.font_id.family.clone(), sec.format.font_id.size);
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
    }
    out
}

fn substring_char_range(text: &str, needle: &str) -> Range<usize> {
    let start_byte = text.find(needle).expect("测试文本包含探测子串");
    let start_char = text[..start_byte].chars().count();
    start_char..start_char + needle.chars().count()
}

/// 校验第二步：预览——按 `preview/render.rs` 正文分支同样的参数构造 LayoutJob，
/// 核对文字无多余空格、编号字号为正文字号（不缩小、不套括号楷体），并用 egui 真排版
/// 检查「段内多级」落在同一行（一行 Galley）。
fn check_preview(numbering: &NumberingConfig, expected: &Expected) {
    let ctx = egui::Context::default();
    let metrics = Metrics::new(1000.0, Some(1.0)).with_bold_style(&ctx);
    let normal = metrics.body_font();
    // LayoutJob 内的字号是 egui 逻辑像素（metrics.pt 换算后），不是裸 pt。
    let body_size = normal.size;
    let paren_size = metrics.font(theme::FONT_KAITI, metrics.paren_pt).size;
    let kai_family = metrics.font(theme::FONT_KAITI, body_size).family;
    let located = parse_markdown_located_with_numbering(SOURCE, numbering);

    // 每个编号范围（含独立列表的子项编号）都必须是正文字体 + 正文字号。
    for item in &located {
        let previewable = match &item.block {
            MarkdownBlock::Paragraph(text) => {
                !text.trim().is_empty() && text != "列表与括号版式综合测试"
            }
            MarkdownBlock::OrderedListItem { .. } => true,
            _ => false,
        };
        if !previewable {
            continue;
        }
        let (text, numbers, standalone_parens) = preview_input_of(item, numbering);
        let mut job = layout::job(metrics.content);
        append_numbered_inline(
            &mut job,
            &metrics,
            &text,
            &normal,
            &numbers,
            standalone_parens,
        );
        assert!(
            job.text == text || text.contains('('),
            "非半角括号段排版文本不应变化：{} vs {text}",
            job.text
        );
        for prefix_range in &numbers {
            let got = fonts_in_char_range(&job, prefix_range.clone());
            assert_eq!(
                got.len(),
                1,
                "单个编号被拆成多段字体：{} -> {got:?}",
                text_chars(&text, prefix_range.clone())
            );
            let (fam, size) = &got[0];
            assert!(
                (size - body_size).abs() < 0.05,
                "编号字号不是正文字号：{} 字号 {size} 正文 {body_size}",
                text_chars(&text, prefix_range.clone())
            );
            assert_eq!(fam, &normal.family, "编号字体非正文字体");
        }
        // 纯列表段（无真实行内括号）整段都应是正文字体正文字号。
        if text == expected.nested_tight || text == expected.inline_single {
            assert!(
                fonts_in_char_range(&job, 0..text.chars().count())
                    .iter()
                    .all(|(fam, size)| fam == &normal.family && (size - body_size).abs() < 0.05)
                    || standalone_parens,
                "普通段混入非正文字体/字号：{text} -> {:?}",
                fonts_in_char_range(&job, 0..text.chars().count())
            );
        }
    }

    // 括号单独成段：整行楷体，但字号随正文（body_pt），不缩成 paren_pt。
    for standalone in [
        "（全角圆括号单独成段）",
        "(半角圆括号单独成段)",
        "【方头括号单独成段】",
    ] {
        let item = located
            .iter()
            .find(|l| matches!(&l.block, MarkdownBlock::Paragraph(t) if t == standalone))
            .unwrap_or_else(|| panic!("没找到括号单独成段段落：{standalone}"));
        let (text, numbers, standalone_parens) = preview_input_of(item, numbering);
        assert!(standalone_parens, "括号行应判为独立成行：{text}");
        assert!(numbers.is_empty(), "纯括号段不应被当编号剥掉：{numbers:?}");
        let mut job = layout::job(metrics.content);
        append_numbered_inline(
            &mut job,
            &metrics,
            &text,
            &normal,
            &numbers,
            standalone_parens,
        );
        let whole = fonts_in_char_range(&job, 0..text.chars().count());
        assert_eq!(whole.len(), 1, "括号单独成段被拆成多段：{whole:?}");
        assert_eq!(whole[0].0, kai_family, "单独成段括号应为楷体");
        assert!(
            (whole[0].1 - body_size).abs() < 0.05,
            "单独成段括号应随正文字号：{whole:?} vs {body_size}"
        );
    }

    // 行内括号与编号混排：编号范围正文字体正文号，行内括号（含括号本身）楷体 paren_pt。
    {
        let item = located
            .iter()
            .find(|l| matches!(&l.block, MarkdownBlock::Paragraph(t) if t == expected.mixed_paren))
            .expect("混排段");
        let (text, numbers, standalone_parens) = preview_input_of(item, numbering);
        let mut job = layout::job(metrics.content);
        append_numbered_inline(
            &mut job,
            &metrics,
            &text,
            &normal,
            &numbers,
            standalone_parens,
        );
        let inner = fonts_in_char_range(&job, substring_char_range(&text, "（牵头单位）"));
        assert_eq!(inner.len(), 1, "行内括号被拆段：{inner:?}");
        assert_eq!(inner[0].0, kai_family, "行内括号应为楷体");
        assert!(
            (inner[0].1 - paren_size).abs() < 0.05,
            "行内括号应比正文小一号：{:?} vs {paren_size}",
            inner[0].1
        );
        for r in &numbers {
            let got = fonts_in_char_range(&job, r.clone());
            assert_eq!(
                got,
                vec![(normal.family.clone(), body_size)],
                "混排编号字体字号"
            );
        }
    }

    // 普通段内三种括号（无列表标签）：都是楷体 paren_pt。
    {
        let item = located
            .iter()
            .find(|l| matches!(&l.block, MarkdownBlock::Paragraph(t) if t.contains("全角注释")))
            .expect("纯行内括号段");
        let (text, numbers, standalone_parens) = preview_input_of(item, numbering);
        assert!(numbers.is_empty());
        assert!(!standalone_parens);
        let mut job = layout::job(metrics.content);
        append_numbered_inline(
            &mut job,
            &metrics,
            &text,
            &normal,
            &numbers,
            standalone_parens,
        );
        for needle in ["全角注释", "半角注释", "方头注释"] {
            let got = fonts_in_char_range(&job, substring_char_range(&job.text, needle));
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].0, kai_family, "行内括号应楷体：{needle}");
            assert!(
                (got[0].1 - paren_size).abs() < 0.05,
                "行内括号应 paren_pt：{got:?}"
            );
        }
    }

    // 段内多级连排用 egui 真排版：整段文字在一个 Galley 内且只有一行。
    {
        let item = located
            .iter()
            .find(|l| matches!(&l.block, MarkdownBlock::Paragraph(t) if t == expected.nested_tight))
            .expect("段内多级段");
        let (text, numbers, standalone_parens) = preview_input_of(item, numbering);
        assert_eq!(text, expected.nested_tight);
        let mut job = layout::job(metrics.content);
        append_numbered_inline(
            &mut job,
            &metrics,
            &text,
            &normal,
            &numbers,
            standalone_parens,
        );
        let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
        assert_eq!(galley.text(), text, "egui 排版文本不应多出空格");
        assert_eq!(
            galley.rows.len(),
            1,
            "段内多级应排在同一行，实际 {} 行：{text}",
            galley.rows.len()
        );
    }
}

fn text_chars(text: &str, range: Range<usize>) -> String {
    text.chars()
        .skip(range.start)
        .take(range.end - range.start)
        .collect()
}

/// 把 PDF 帧文字按基线聚成视觉行，保留每个字的字体与字号。
#[derive(Debug)]
struct PdfLine {
    text: String,
    /// 每个字符对应的 (字体家族, 字号 pt)。
    fonts: Vec<(String, f64)>,
}

fn pdf_lines(items: &[crate::typst_engine::TextFont]) -> Vec<PdfLine> {
    let mut lines: Vec<(usize, f64, PdfLine)> = Vec::new();
    for item in items {
        if item.text.is_empty() {
            continue;
        }
        let join_last = lines.last().is_some_and(|(page, base, _)| {
            *page == item.page && (base - item.baseline_pt).abs() < 0.6
        });
        if join_last {
            let line = &mut lines.last_mut().unwrap().2;
            line.text.push_str(&item.text);
            for _ in item.text.chars() {
                line.fonts.push((item.family.clone(), item.size_pt));
            }
        } else {
            lines.push((
                item.page,
                item.baseline_pt,
                PdfLine {
                    text: item.text.clone(),
                    fonts: item
                        .text
                        .chars()
                        .map(|_| (item.family.clone(), item.size_pt))
                        .collect(),
                },
            ));
        }
    }
    lines.into_iter().map(|(_, _, line)| line).collect()
}

fn pdf_slice_fonts<'a>(line: &'a PdfLine, needle: &str) -> Vec<&'a (String, f64)> {
    let start_char = line.text[..line.text.find(needle).unwrap()].chars().count();
    let len_char = needle.chars().count();
    line.fonts[start_char..start_char + len_char]
        .iter()
        .collect()
}

/// 校验第三步：Typst 真排版 PDF——按基线聚行后核对同段一行、编号字体字号与括号字体字号。
fn check_pdf(numbering: &NumberingConfig, expected: &Expected, tag: &str) {
    if crate::portable_runtime::find_font_dir().is_none() {
        eprintln!("[{tag}] 无随包字体目录，跳过 PDF 实测");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let input = official_input();
    let (doc, set, _) = crate::export::typst::prepare(
        &input,
        SOURCE,
        &UnitDisplay::new(&[]),
        &FontConfig::default(),
        numbering,
        &ElementMarks::default(),
        dir.path(),
    )
    .expect("Typst 数据准备失败");
    let data = serde_json::to_string(&doc).unwrap();
    let items = crate::typst_engine::text_fonts_for_test(
        &crate::typst_engine::TypstJob::official(data, dir.path()),
        &set,
    )
    .expect("Typst 排版失败");
    let body_family = set.families.body.as_str();
    let kai_family = set.families.heading2.as_str();

    let lines = pdf_lines(&items);
    // 1) 多级段内整段在同一基线上连成一行，且编号是正文字体正文字号（16pt）。
    let tight_line = lines
        .iter()
        .find(|l| l.text.contains("我们很好：") && l.text.contains("田径"))
        .unwrap_or_else(|| {
            panic!(
                "[{tag}] PDF 没找到多级段内行：{lines:?}",
                lines = lines.iter().map(|l| &l.text).collect::<Vec<_>>()
            )
        });
    assert_eq!(
        tight_line.text, expected.nested_tight,
        "[{tag}] PDF 行文本不符"
    );
    assert!(
        tight_line
            .fonts
            .iter()
            .all(|(f, s)| f == body_family && (*s - 16.0).abs() < 0.05),
        "[{tag}] PDF 段内多级混入非正文小字号字体：{tight_line:?}"
    );

    // 2) 单级段内：标签正文 16pt，接续文字无空格。
    let single_line = lines
        .iter()
        .find(|l| l.text.contains("制定方案") && l.text.contains("落实责任"))
        .unwrap();
    assert_eq!(
        single_line.text, expected.inline_single,
        "[{tag}] PDF 单级段内文本不符"
    );
    assert!(
        single_line
            .fonts
            .iter()
            .all(|(f, s)| f == body_family && (*s - 16.0).abs() < 0.05),
        "[{tag}] PDF 单级段内混入非正文小字号字体：{single_line:?}"
    );

    // 3) 括号单独成段：楷体，但字号随正文 16pt（不缩成 14pt）。
    for needle in [
        "全角圆括号单独成段",
        "半角圆括号单独成段",
        "方头括号单独成段",
    ] {
        let line = lines.iter().find(|l| l.text.contains(needle)).unwrap();
        assert!(
            line.fonts
                .iter()
                .all(|(f, s)| f == kai_family && (*s - 16.0).abs() < 0.05),
            "[{tag}] PDF 单独成段括号字体字号不对：{line:?}"
        );
    }

    // 4) 行内括号与列表编号混排：编号 body 16pt，真正的「（牵头单位）」楷体 14pt。
    let mixed = lines.iter().find(|l| l.text.contains("牵头单位")).unwrap();
    assert_eq!(
        mixed.text, expected.mixed_paren,
        "[{tag}] PDF 混排段文字不符"
    );
    for font in pdf_slice_fonts(mixed, "（牵头单位）") {
        assert_eq!(font.0, kai_family);
        assert!(
            (font.1 - 14.0).abs() < 0.05,
            "行内括号字号应 14pt：{font:?}"
        );
    }
    // 独立列表：父项前缀用 list2，子项编号在正文中也不缩成括号楷体。
    let nested_standalone = lines
        .iter()
        .find(|l| l.text.contains("主要任务"))
        .unwrap_or_else(|| panic!("[{tag}] PDF 没找到独立多级父项1：{lines:?}"));
    assert_eq!(nested_standalone.text, expected.standalone_nested_head);
    assert!(
        nested_standalone
            .fonts
            .iter()
            .all(|(f, s)| f == body_family && (*s - 16.0).abs() < 0.05),
        "[{tag}] PDF 独立多级父项内编号应为正文 16pt：{nested_standalone:?}"
    );
    let item2_line = format!("{}第二项内容。", render_list_number(numbering.list2, 2));
    assert!(
        lines.iter().any(|l| l.text == item2_line),
        "[{tag}] PDF 独立列表第 2 项未单独成行：{item2_line}"
    );

    // 普通段内的三种括号（非编号）：全部楷体 14pt（比正文小一号）。
    let plain_paren = lines.iter().find(|l| l.text.contains("全角注释")).unwrap();
    for needle in ["全角注释", "半角注释", "方头注释"] {
        for f in pdf_slice_fonts(plain_paren, needle) {
            assert_eq!(f.0, kai_family, "[{tag}] 行内括号应楷体：{f:?}");
            assert!((f.1 - 14.0).abs() < 0.05, "[{tag}] 行内括号应 14pt：{f:?}");
        }
    }

    // 括号之外的编号与正文全部仿宋正文 16pt。
    let inner_range = substring_char_range(&mixed.text, "（牵头单位）");
    for (idx, (f, sz)) in mixed.fonts.iter().enumerate() {
        if !inner_range.contains(&idx) {
            assert_eq!(f, body_family, "[{tag}] PDF 混排段编号/正文非正文字体");
            assert!(
                (sz - 16.0).abs() < 0.05,
                "[{tag}] PDF 混排段编号/正文非 16pt：{sz}"
            );
        }
    }
}

/// 解析 `word/document.xml` 的一个段落：逐字给出（东亚字体, 半磅字号, 可见文本字符）。
fn docx_paragraph_chars(p_xml: &str) -> (String, Vec<(String, usize)>) {
    let sz_re = regex::Regex::new(r#"<w:sz w:val="(\d+)""#).unwrap();
    let font_re = regex::Regex::new(r#"<w:rFonts[^>]*w:eastAsia="([^"]+)""#).unwrap();
    let t_re = regex::Regex::new(r"(?s)<w:t[^>]*>(.*?)</w:t>").unwrap();
    let mut text = String::new();
    let mut meta = Vec::new();
    for r in p_xml.split("<w:r>").skip(1) {
        let Some(end) = r.find("</w:r>") else {
            continue;
        };
        let run = &r[..end];
        let sz = sz_re
            .captures(run)
            .and_then(|c| c[1].parse::<usize>().ok())
            .unwrap_or(32);
        let font = font_re
            .captures(run)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        for cap in t_re.captures_iter(run) {
            let piece = &cap[1];
            text.push_str(piece);
            for _ in piece.chars() {
                meta.push((font.clone(), sz));
            }
        }
    }
    (text, meta)
}

fn docx_paragraphs(xml: &str) -> Vec<(String, Vec<(String, usize)>)> {
    xml.split("</w:p>")
        .map(docx_paragraph_chars)
        .filter(|(t, _)| !t.is_empty())
        .collect()
}

/// 校验第四步：Word 真导出 `.docx` 并读取 `word/document.xml` 的 run 属性。
fn check_word(numbering: &NumberingConfig, expected: &Expected) {
    let located = parse_markdown_located_with_numbering(SOURCE, numbering);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("check.docx");
    let input = official_input();
    write_docx_with_numbering(
        &path,
        &input,
        SOURCE,
        &UnitDisplay::new(&[]),
        &FontConfig::default(),
        numbering,
        &ElementMarks::default(),
    )
    .expect("Word 导出失败");
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    let paras = docx_paragraphs(&xml);

    let tight = paras
        .iter()
        .find(|(t, _)| t.contains("我们很好：") && t.contains("田径"))
        .expect("Word 段内多级段");
    assert_eq!(
        tight.0, expected.nested_tight,
        "Word 段内多级文字或空格不符：{}",
        tight.0
    );
    assert!(
        tight
            .1
            .iter()
            .all(|(f, sz)| f == "仿宋_GB2312" && *sz == 32),
        "Word 段内多级应全为仿宋三号(32半磅)：{:?}",
        tight.1
    );

    let single = paras
        .iter()
        .find(|(t, _)| t == expected.inline_single)
        .expect("Word 单级段内段");
    assert!(
        single
            .1
            .iter()
            .all(|(f, sz)| f == "仿宋_GB2312" && *sz == 32),
        "Word 单级段内编号/文字应为仿宋三号：{single:?}"
    );

    // 独立列表：父项 1（带子项）与父项 2 各是独立 `<w:p>`。
    let item2_text = format!("{}第二项内容。", render_list_number(numbering.list2, 2));
    let item2 = paras.iter().any(|(t, _)| t == &item2_text);
    assert!(
        item2,
        "Word 独立列表第 2 项未单独成段：{:?}",
        paras.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>()
    );

    // 括号单独成段：楷体三号（sz=32，不缩成 28）。
    for needle in [
        "全角圆括号单独成段",
        "半角圆括号单独成段",
        "方头括号单独成段",
    ] {
        let p = paras.iter().find(|(t, _)| t.contains(needle)).unwrap();
        assert!(
            p.1.iter().all(|(f, sz)| f == "楷体_GB2312" && *sz == 32),
            "Word 单独成段括号应为楷体三号：{p:?}"
        );
    }

    // 段内混排：标签仿宋三号，行内括号（牵头单位）楷体四号（sz=28）。
    let mixed = paras
        .iter()
        .find(|(t, _)| t == expected.mixed_paren)
        .expect("Word 混排段");
    assert_eq!(mixed.0, expected.mixed_paren);
    let mixed_located = located
        .iter()
        .find(|l| matches!(&l.block, MarkdownBlock::Paragraph(t) if t == expected.mixed_paren))
        .unwrap();
    for r in &preview_input_of(mixed_located, numbering).1 {
        for ch_idx in r.clone() {
            assert_eq!(
                mixed.1[ch_idx],
                ("仿宋_GB2312".to_string(), 32),
                "Word 混排段列表标签应为仿宋三号：{mixed:?}"
            );
        }
    }
    // 独立多级父项 1（含子项圈号）也单独成段，且标签均为仿宋三号。
    let nested_item = paras
        .iter()
        .find(|(t, _)| t == expected.standalone_nested_head)
        .unwrap_or_else(|| panic!("Word 找不到独立多级父项1段：{expected:?}"));
    assert!(
        nested_item
            .1
            .iter()
            .all(|(f, sz)| f == "仿宋_GB2312" && *sz == 32),
        "Word 独立多级标签应仿宋三号：{nested_item:?}"
    );
    let plain_paren = paras
        .iter()
        .find(|(t, _)| t.contains("全角注释"))
        .expect("Word 纯行内括号段");
    for needle in ["全角注释", "半角注释", "方头注释"] {
        let start_b = plain_paren.0.find(needle).unwrap();
        let start_c = plain_paren.0[..start_b].chars().count();
        for k in start_c..start_c + needle.chars().count() {
            assert_eq!(
                plain_paren.1[k],
                ("楷体_GB2312".to_string(), 28),
                "Word 行内括号应楷体四号(28)：{plain_paren:?}"
            );
        }
    }
    let idx_of = |needle: &str| -> usize {
        let pos = mixed.0.find(needle).unwrap();
        mixed.0[..pos].chars().count()
    };
    let (mut i, end) = (
        idx_of("（牵头单位）"),
        idx_of("（牵头单位）") + "（牵头单位）".chars().count(),
    );
    while i < end {
        assert_eq!(
            mixed.1[i],
            ("楷体_GB2312".to_string(), 28),
            "行内括号应楷体四号(28)：{mixed:?}"
        );
        i += 1;
    }
}

#[test]
fn list_and_paren_fixture_parses_consistently_across_configs() {
    for (default_cfg, numbering) in [
        (true, NumberingConfig::default()),
        (false, paren_numbering()),
    ] {
        let expected = expected_for(default_cfg);
        check_parse_blocks(&numbering, &expected);
    }
}

#[test]
fn list_and_paren_preview_layout_matches_rules() {
    for (default_cfg, numbering) in [
        (true, NumberingConfig::default()),
        (false, paren_numbering()),
    ] {
        check_preview(&numbering, &expected_for(default_cfg));
    }
}

#[test]
fn list_and_paren_pdf_typst_matches_preview_and_rules() {
    for (default_cfg, numbering) in [
        (true, NumberingConfig::default()),
        (false, paren_numbering()),
    ] {
        check_pdf(
            &numbering,
            &expected_for(default_cfg),
            if default_cfg {
                "默认编号"
            } else {
                "括号编号"
            },
        );
    }
}

#[test]
fn list_and_paren_word_export_matches_rules() {
    for (default_cfg, numbering) in [
        (true, NumberingConfig::default()),
        (false, paren_numbering()),
    ] {
        check_word(&numbering, &expected_for(default_cfg));
    }
}

/// 把测试文件的 PDF 与 Word 成品导出到 `tmp/list-paren-samples/`，供人工打开目视核对。
/// 运行：`cargo test --locked export_list_paren_samples -- --ignored`
#[test]
#[ignore = "生成样张文件到 tmp/，按需手动运行"]
fn export_list_paren_samples() {
    let dir = std::path::Path::new("tmp/list-paren-samples");
    let temp = tempfile::tempdir().unwrap();
    for (tag, numbering) in [
        ("default", NumberingConfig::default()),
        ("paren", paren_numbering()),
    ] {
        let sub = dir.join(tag);
        std::fs::create_dir_all(&sub).unwrap();
        let input = official_input();
        let outcome = crate::export::typst::compile_pdf_with_base(
            &input,
            SOURCE,
            &UnitDisplay::new(&[]),
            &FontConfig::default(),
            &numbering,
            &ElementMarks::default(),
            temp.path(),
        )
        .expect("PDF 导出失败");
        std::fs::write(sub.join("样张.pdf"), outcome.pdf).unwrap();
        write_docx_with_numbering(
            &sub.join("样张.docx"),
            &input,
            SOURCE,
            &UnitDisplay::new(&[]),
            &FontConfig::default(),
            &numbering,
            &ElementMarks::default(),
        )
        .expect("Word 导出失败");
    }
}
