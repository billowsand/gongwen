//! OOXML 段落构建：正文、标题、附件、图片与议程段落。
//!
//! 由 src/export/docx.rs 拆分而来：本文件是模块 `export::docx::paragraphs`，与其它子模块共享
//! `export::docx` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use super::runs::{
    body_line_runs, numbered_body_runs, numbered_line_body_runs, plain_marked_runs, title_plain_run,
};
use crate::export::docx::{
    BoldFont, RED_APPROVAL_TITLE_SIZE, TITLE_SIZE, body_font, body_run, body_runs, body_size,
    chinese_fonts, closing_gap_twips, marked_runs, security_runs,
};
use crate::export::table::plain_keep_marks;
use crate::export::title;
use crate::export::title::TitlePlan;
use crate::export::{LineAlign, RedlineKind, plain_text, redline_slice_lines};
use crate::images;
use crate::models::{DraftInput, ListNumbering};
use crate::visual_diff::elements::FieldMark;
use docx_rs::*;
use image::GenericImageView;

/// docx-rs 的 Paragraph 只有 `add_run`，批量追加。
fn add_runs(mut paragraph: Paragraph, runs: Vec<Run>) -> Paragraph {
    for run in runs {
        paragraph = paragraph.add_run(run);
    }
    paragraph
}

/// 公文副标题：正文字号楷体、靠右贴版心右缘，不缩进、不两端对齐，与主标题同页，
/// 之后空一行（行距固定为正文行距）。花脸稿标注保留，行内强调按标题口径剥掉。
pub(crate) fn subtitle_paragraph(text: &str) -> Paragraph {
    let plain = plain_keep_marks(text);
    let runs: Vec<Run> = plain_marked_runs(&plain, |piece| {
        Run::new()
            .add_text(piece)
            .fonts(chinese_fonts("楷体_GB2312"))
            .size(body_size())
    });
    let paragraph = Paragraph::new()
        .align(AlignmentType::Right)
        .line_spacing(
            LineSpacing::new()
                .after(super::body_line_twips())
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .keep_next(true)
        .widow_control(false);
    add_runs(paragraph, runs)
}

pub(crate) fn body_paragraph(text: &str, bold: BoldFont<'_>) -> Paragraph {
    numbered_body_paragraph(text, bold, &[])
}

pub(crate) fn numbered_body_paragraph(
    text: &str,
    bold: BoldFont<'_>,
    numbers: &[std::ops::Range<usize>],
) -> Paragraph {
    body_paragraph_runs(text, bold, numbers, true)
}

fn body_paragraph_runs(
    text: &str,
    bold: BoldFont<'_>,
    numbers: &[std::ops::Range<usize>],
    line_context: bool,
) -> Paragraph {
    let mut paragraph = Paragraph::new()
        .align(AlignmentType::Both)
        .indent(
            None,
            Some(SpecialIndentType::FirstLine(
                super::first_line_indent_twips(),
            )),
            None,
            None,
        )
        .line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .widow_control(false);
    let runs = if line_context {
        numbered_line_body_runs(text, bold, numbers)
    } else {
        numbered_body_runs(text, bold, numbers)
    };
    for run in runs {
        paragraph = paragraph.add_run(run);
    }
    paragraph
}

/// 居中 / 居右区的一行：字体行距同正文，不缩进，整行按标记居中或靠右。
pub(crate) fn aligned_paragraph(align: LineAlign, text: &str, bold: BoldFont<'_>) -> Paragraph {
    let mut paragraph = Paragraph::new()
        .align(match align {
            LineAlign::Center => AlignmentType::Center,
            LineAlign::Right => AlignmentType::Right,
        })
        .line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .widow_control(false);
    for run in body_line_runs(text, bold) {
        paragraph = paragraph.add_run(run);
    }
    paragraph
}

/// TeX makeletter 的主送 / 呈报领导为三号楷体，中西文字体一致。
pub(crate) fn addressee_paragraph(value: &str, mark: &FieldMark) -> Paragraph {
    // 要素标注：主送位整字段替换（旧值删除线、新值加框），冒号不进标注。
    let mut paragraph = Paragraph::new()
        .align(AlignmentType::Both)
        .line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .keep_next(true);
    if mark.changed() {
        for run in marked_runs(&format!("{}：", mark.marked()), |text| {
            Run::new()
                .add_text(text)
                .fonts(chinese_fonts("楷体_GB2312"))
                .size(body_size())
        }) {
            paragraph = paragraph.add_run(run);
        }
    } else {
        paragraph = paragraph.add_run(
            Run::new()
                .add_text(format!("{value}："))
                .fonts(chinese_fonts("楷体_GB2312"))
                .size(body_size()),
        );
    }
    paragraph
}

/// 独立有序列表：每项单独成段，首行缩进两个汉字；编号与正文之间不留空格。
pub(crate) fn ordered_list_paragraph(
    number: usize,
    text: &str,
    style: ListNumbering,
    reference_list: bool,
    bold: BoldFont<'_>,
    numbers: &[std::ops::Range<usize>],
) -> Paragraph {
    let prefix = crate::export::render_list_item_prefix(style, number, reference_list);
    // 列表项带自动编号，始终算行内：即使正文只有括号也不按「单独成行」缩字号。
    // 前缀与正文拼成同一串排版：前缀区间与 `numbers`（平移前缀长度）都登记为编号，
    // 这样前缀括号不会套楷体小一号，前缀与首段正文也能落在同一个 run 里。
    let prefix_chars = prefix.chars().count();
    let full_text = format!("{prefix}{text}");
    let mut full_numbers = Vec::with_capacity(numbers.len() + 1);
    full_numbers.push(0..prefix_chars);
    full_numbers.extend(
        numbers
            .iter()
            .map(|r| (r.start + prefix_chars)..(r.end + prefix_chars)),
    );
    let mut paragraph = Paragraph::new()
        .align(AlignmentType::Both)
        .indent(
            None,
            Some(SpecialIndentType::FirstLine(
                super::first_line_indent_twips(),
            )),
            None,
            None,
        )
        .line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .widow_control(false);
    for run in numbered_body_runs(&full_text, bold, &full_numbers) {
        paragraph = paragraph.add_run(run);
    }
    paragraph
}

/// 函稿/电话通知顶格的密级行：密级 + ★ + 保密期限。勾选“指人专办”时，
/// 在“密级★保密期限”后空 1em（em space），再以黑体标注“指人专办”四个字。
/// 中文、西文及保密期限数字统一使用三号黑体加粗（`security_runs`）。
pub(crate) fn letter_security_paragraph(input: &DraftInput, mark: &FieldMark) -> Paragraph {
    let (level, period) = crate::export::element_display::security_parts(input);
    let special = crate::export::element_display::special_handling_suffix(input);
    let mut paragraph = Paragraph::new().line_spacing(
        LineSpacing::new()
            .line(super::body_line_twips() as i32)
            .line_rule(LineSpacingType::Exact),
    );
    for run in security_runs(level, period, special, "黑体", true, mark) {
        paragraph = paragraph.add_run(run);
    }
    paragraph
}

pub(crate) fn heading_paragraph(level: u8, text: &str) -> Paragraph {
    heading_paragraph_with_number(level, None, text)
}

/// 与 [`heading_paragraph`] 相同，另带自动编号前缀。新增标题整体加框时
/// （方案规则 8：含编号），编号 run 也套同一个蓝色字符边框。
pub(crate) fn heading_paragraph_with_number(
    level: u8,
    number: Option<&str>,
    text: &str,
) -> Paragraph {
    let font = match level {
        2 => "黑体",
        3 => "楷体_GB2312",
        _ => super::body_font(),
    };
    let mut paragraph = Paragraph::new();
    // 花脸稿：标题改动也就地标注（哨兵在解析后注入，marked_runs 按块注格式）。
    let whole_added =
        number.is_some() && crate::export::whole_chunk_kind(text) == Some(RedlineKind::Added);
    if let Some(number) = number
        && !matches!(
            crate::export::whole_chunk_kind(text),
            Some(RedlineKind::Deleted | RedlineKind::Added)
        )
    {
        // 无标记的普通标题：编号与文字同一个 run，保持 XML 文字连续
        // （检索与复制都不被打断）。
        let joined = format!("{number}{text}");
        let runs = marked_runs(&joined, |piece| {
            let mut run = Run::new()
                .add_text(piece)
                .fonts(chinese_fonts(font))
                .size(body_size());
            if matches!(level, 4 | 5) {
                run = run.bold();
            }
            run
        });
        return finish_heading(add_runs(paragraph, runs));
    }
    if let Some(number) = number {
        let mut run = Run::new()
            .add_text(number)
            .fonts(chinese_fonts(font))
            .size(body_size());
        if matches!(level, 4 | 5) {
            run = run.bold();
        }
        if whole_added {
            run = run.text_border(
                TextBorder::new()
                    .border_type(BorderType::Single)
                    .size(4)
                    .space(1)
                    .color("1F4E9E"),
            );
        }
        paragraph = paragraph.add_run(run);
    }
    let runs = marked_runs(text, |piece| {
        let mut run = Run::new()
            .add_text(piece)
            .fonts(chinese_fonts(font))
            .size(body_size());
        if matches!(level, 4 | 5) {
            run = run.bold();
        }
        run
    });
    finish_heading(add_runs(paragraph, runs))
}

/// 标题段的共有版式：两端对齐、首行缩进两汉字、固定行距、与下段同页。
fn finish_heading(paragraph: Paragraph) -> Paragraph {
    paragraph
        .align(AlignmentType::Both)
        .indent(
            None,
            Some(SpecialIndentType::FirstLine(
                super::first_line_indent_twips(),
            )),
            None,
            None,
        )
        .line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .keep_next(true)
}

/// 紧缩风格（规格 §4.2）：正文区 # 号最多的那一级标题与紧随其后的正文合并为一行，
/// 标题部分用该级标题字体并带编号与句号，正文部分用仿宋正文字体。
pub(crate) fn compact_heading_paragraph(
    level: u8,
    title: &str,
    body: &str,
    bold: BoldFont<'_>,
) -> Paragraph {
    // 与 `heading_paragraph` 的层级字体保持一致：2 级黑体、3 级楷体、其余仿宋（4、5 级加粗）。
    let font = match level {
        2 => "黑体",
        3 => "楷体_GB2312",
        _ => super::body_font(),
    };
    let title_runs = marked_runs(&format!("{title}。"), |piece| {
        let mut run = Run::new()
            .add_text(piece)
            .fonts(chinese_fonts(font))
            .size(body_size());
        if matches!(level, 4 | 5) {
            run = run.bold();
        }
        run
    });
    let mut paragraph = add_runs(Paragraph::new(), title_runs)
        .align(AlignmentType::Both)
        .indent(
            None,
            Some(SpecialIndentType::FirstLine(
                super::first_line_indent_twips(),
            )),
            None,
            None,
        )
        .line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .widow_control(false);
    for body_run in body_runs(body, bold) {
        paragraph = paragraph.add_run(body_run);
    }
    paragraph
}

/// 图表题注：居中、与表格同为四号 14pt，标签「表 N」「图 N」与题名统一用正文字体，
/// 编号与题名之间空半字（与 Typst 的 caption-line 同一风格）。
/// 表题排在表格上方（`keep_next`），图题排在图下方。
pub(crate) fn caption_paragraph(
    tag: &str,
    number: usize,
    text: &str,
    keep_next: bool,
) -> Paragraph {
    let label = Run::new()
        .add_text(format!("{tag} {number} "))
        .fonts(chinese_fonts(body_font()))
        .size(super::TABLE_SIZE);
    let mut paragraph = Paragraph::new()
        .add_run(label)
        .align(AlignmentType::Center)
        .keep_next(keep_next);
    for run in marked_runs(text, |piece| {
        Run::new()
            .add_text(piece)
            .fonts(chinese_fonts(body_font()))
            .size(super::TABLE_SIZE)
    }) {
        paragraph = paragraph.add_run(run);
    }
    paragraph
}

/// 附件标识：TeX 用 `{\heiti\enheiti\zihao{3} 附件N}`，黑体三号顶格、不加粗。
pub(crate) fn attachment_label_paragraph(text: &str) -> Paragraph {
    let fonts = chinese_fonts("黑体");
    add_runs(
        Paragraph::new(),
        marked_runs(text, |piece| {
            Run::new()
                .add_text(piece)
                .fonts(fonts.clone())
                .size(body_size())
        }),
    )
    .align(AlignmentType::Left)
    .line_spacing(
        LineSpacing::new()
            .line(super::body_line_twips() as i32)
            .line_rule(LineSpacingType::Exact),
    )
    .keep_next(true)
}

pub(crate) fn joint_closing_paragraph(runs: Vec<Run>, before: u32) -> Paragraph {
    let mut paragraph = Paragraph::new().align(AlignmentType::Center).line_spacing(
        LineSpacing::new()
            .before(before)
            .line(super::body_line_twips() as i32)
            .line_rule(LineSpacingType::Exact),
    );
    for run in runs {
        paragraph = paragraph.add_run(run);
    }
    paragraph
}

pub(crate) fn joint_signature_cell_paragraph(value: &str, row_index: usize) -> Paragraph {
    Paragraph::new()
        .add_run(body_run(value))
        .align(AlignmentType::Center)
        .line_spacing(
            LineSpacing::new()
                .before(if row_index == 0 {
                    closing_gap_twips()
                } else {
                    0
                })
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
}

/// 附件正式标题：附件标识占第一行，空一行后第三行才是标题（TeX 在标题前发
/// `\vspace{\BodyBaselineSkip}`，标题后不再另加间距）。
pub(crate) fn attachment_document_title_paragraph(text: &str, landscape: bool) -> Paragraph {
    // 与主标题同一套排布：多出 1–2 字横向压缩，再多按分词均衡换行。
    let plan = title::title_plan(
        &crate::export::plain_text(text),
        title::document_chars_per_line(landscape),
    );
    document_title_paragraph(text, &plan, landscape)
        .line_spacing(
            LineSpacing::new()
                .before(super::body_line_twips())
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .keep_next(true)
}

/// 公文主标题段，按排布方案渲染：
/// 单行保持二号；超出 1-2 字横向收窄字形（字高不变）保持单行；超出更多用 jieba
/// 换行（词不拆开、行长短均衡），各行仍用二号。调用方自行叠加行距与 keep_next。
/// `landscape` 决定压缩比按哪个版心宽算（横页 225mm）。
pub(crate) fn document_title_paragraph(
    title: &str,
    plan: &TitlePlan,
    landscape: bool,
) -> Paragraph {
    let mut paragraph = Paragraph::new().align(AlignmentType::Center);
    // 排布方案在剥掉行内标记的纯文本上算：标题先统一转成「可见字 + 哨兵」，
    // 折行只切这个字符串，逐行只上花脸稿样式、不再二次解析星号。
    let marked_plain = plain_keep_marks(title);
    let plain = plain_text(title);
    let add_marked = |paragraph: Paragraph, text: &str, stretch: Option<i32>| -> Paragraph {
        let runs: Vec<Run> = plain_marked_runs(text, |piece| {
            let run = title_plain_run(piece, TITLE_SIZE);
            match stretch {
                Some(scale) => run.stretch(scale),
                None => run,
            }
        });
        add_runs(paragraph, runs)
    };
    match plan {
        TitlePlan::SingleLine => {
            paragraph = add_marked(paragraph, &marked_plain, None);
        }
        TitlePlan::Compressed => {
            // 只横向缩放（w:w 字符缩放），字号保持二号、字高不变。
            let scale = title::document_compressed_scale_percent(&plain, landscape) as i32;
            paragraph = add_marked(paragraph, &marked_plain, Some(scale));
        }
        TitlePlan::Wrapped(lines) => {
            for (index, line) in redline_slice_lines(&marked_plain, lines).iter().enumerate() {
                paragraph = add_marked(paragraph, line, None);
                if index + 1 < lines.len() {
                    paragraph = paragraph.add_run(Run::new().add_break(BreakType::TextWrapping));
                }
            }
        }
    }
    paragraph
}

pub(crate) fn red_approval_title_paragraph(title: &str, plan: &TitlePlan) -> Paragraph {
    let mut paragraph = Paragraph::new().align(AlignmentType::Center);
    let marked_plain = plain_keep_marks(title);
    let plain = plain_text(title);
    let add_marked = |paragraph: Paragraph, text: &str, stretch: Option<i32>| -> Paragraph {
        let runs: Vec<Run> = plain_marked_runs(text, |piece| {
            let run = title_plain_run(piece, RED_APPROVAL_TITLE_SIZE);
            match stretch {
                Some(scale) => run.stretch(scale),
                None => run,
            }
        });
        add_runs(paragraph, runs)
    };
    match plan {
        TitlePlan::SingleLine => paragraph = add_marked(paragraph, &marked_plain, None),
        TitlePlan::Compressed => {
            let scale = title::compressed_scale_percent_for(
                &plain,
                title::RED_APPROVAL_TITLE_WIDTH_PT,
                title::RED_APPROVAL_TITLE_SIZE_PT,
            ) as i32;
            paragraph = add_marked(paragraph, &marked_plain, Some(scale));
        }
        TitlePlan::Wrapped(lines) => {
            for (index, line) in redline_slice_lines(&marked_plain, lines).iter().enumerate() {
                paragraph = add_marked(paragraph, line, None);
                if index + 1 < lines.len() {
                    paragraph = paragraph.add_run(Run::new().add_break(BreakType::TextWrapping));
                }
            }
        }
    }
    // 首页左栏约 10cm，右侧 5.6cm 留给批示栏。
    paragraph.indent(Some(0), None, Some(3_175), None)
}

/// 承办区一格：红色标签 + 黑色取值，整格不许换行。
///
/// 多条承办条目时标签只出现在首行；续行传空标签，并用 `indent_twips` 把取值
/// 缩到首行取值的起始位置，保证各行单位名、姓名上下对齐。内容自然宽
/// （`natural_twips`，含标签与缩进位）超出可用宽度时，整格按同一比例横向
/// 压窄字形（`w:w`，字高不变），与 LaTeX 侧的 `\RedFit` 和标题压缩同一套做法。
/// `value_size` 支持姓名 4 字时缩小的字号（`docx_name`），其余情况传 `BODY_SIZE`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn red_record_paragraph(
    label: &str,
    value: &str,
    value_size: usize,
    natural_twips: usize,
    alignment: AlignmentType,
    usable_twips: usize,
    indent_twips: usize,
) -> Paragraph {
    // 缩进位不参与压缩：量宽与可用宽都先扣掉缩进，压缩只作用于文字本身。
    let scale = crate::export::red_record_scale_units(
        natural_twips.saturating_sub(indent_twips),
        usable_twips.saturating_sub(indent_twips),
    );
    let mut paragraph = Paragraph::new();
    if !label.is_empty() {
        let mut label_run = Run::new()
            .add_text(label)
            .fonts(chinese_fonts("仿宋_GB2312"))
            .size(body_size())
            .color("FF0000");
        if scale < 100 {
            label_run = label_run.stretch(scale as i32);
        }
        paragraph = paragraph.add_run(label_run);
    }
    let mut value_run = Run::new()
        .add_text(value)
        .fonts(chinese_fonts("仿宋_GB2312"))
        .size(value_size);
    if scale < 100 {
        value_run = value_run.stretch(scale as i32);
    }
    paragraph = paragraph.add_run(value_run).align(alignment).line_spacing(
        LineSpacing::new()
            .line(super::body_line_twips() as i32)
            .line_rule(LineSpacingType::Exact),
    );
    if indent_twips > 0 {
        paragraph = paragraph.indent(Some(indent_twips as i32), None, None, None);
    }
    paragraph
}

/// 图片段落：位图与 PDF 插图都嵌成 Word 图片——整幅居中、宽度不超过版心
/// `max_width_twips`、等比缩放，小图保持原尺寸。
///
/// Word 嵌不了 PDF 本身，所以 PDF 插图先在进程内光栅化成 PNG
/// （[`crate::pdf_image`]，200 DPI、白底、不落盘），再与位图走同一条排版路径。
/// 早先这里只写一行「【附件】xxx.pdf」说明，等于把图整个丢了。
///
/// 新数据的引用是 `images/<uuid>`，没有扩展名也没有原文件名：格式先看资源层
/// 的媒体类型，认不出再按字节魔数兜底；引用可带 `#page=N` 页码锚（默认第一页，
/// 越界回落到第一页），页码锚不是文件名的一部分，读资源前先剥掉。
pub(crate) fn image_paragraph(src: &str, max_width_twips: usize) -> Option<Paragraph> {
    let (path, page) = images::split_page_anchor(src);
    let bytes = images::read(path).ok()?;
    let is_pdf = images::meta(src).is_some_and(|meta| meta.media_type == "application/pdf");
    image_paragraph_from_bytes(&bytes, is_pdf, page, max_width_twips)
}

/// 按字节出图片段落：PDF 光栅化成 PNG，位图原样嵌入。
///
/// `is_pdf` 来自资源层媒体类型；字节魔数只作兜底，两者任一成立就按 PDF 处理。
pub(crate) fn image_paragraph_from_bytes(
    bytes: &[u8],
    is_pdf: bool,
    page: Option<u32>,
    max_width_twips: usize,
) -> Option<Paragraph> {
    let png = if is_pdf || bytes.starts_with(b"%PDF-") {
        std::borrow::Cow::Owned(crate::pdf_image::png(bytes, page.unwrap_or(1)).ok()?)
    } else {
        std::borrow::Cow::Borrowed(bytes)
    };
    // 先完整解码一次：既取像素尺寸算缩放，也验证文件可被 docx-rs 的 Pic::new 转 PNG，
    // 避免 Pic::new 内部的 expect 在坏文件上 panic。
    let Ok(image) = image::load_from_memory(&png) else {
        return None;
    };
    let (width_px, height_px) = image.dimensions();
    if width_px == 0 || height_px == 0 {
        return None;
    }
    // 竖页版心 8844 twips = 156 mm；1 twip = 635 EMU，96 dpi 下 1 px = 9525 EMU。
    let max_width_emu = (max_width_twips as u64) * 635;
    let natural_width_emu = (width_px as u64) * 9525;
    let natural_height_emu = (height_px as u64) * 9525;
    let width_emu = natural_width_emu.min(max_width_emu);
    let height_emu = (natural_height_emu * width_emu / natural_width_emu) as u32;
    let pic = Pic::new(&png).size(width_emu as u32, height_emu);
    // TeX 用 \begin{center}\includegraphics...\end{center}：图片整幅居中。
    Some(
        Paragraph::new()
            .add_run(Run::new().add_image(pic))
            .align(AlignmentType::Center),
    )
}

pub(crate) fn agenda_body_paragraph() -> Paragraph {
    Paragraph::new()
        .align(AlignmentType::Both)
        .indent(
            None,
            Some(SpecialIndentType::FirstLine(
                super::first_line_indent_twips(),
            )),
            None,
            None,
        )
        .line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .widow_control(true)
}

pub(crate) fn agenda_blank_line() -> Paragraph {
    Paragraph::new()
        .line_spacing(
            LineSpacing::new()
                .line(super::body_line_twips() as i32)
                .line_rule(LineSpacingType::Exact),
        )
        .keep_next(true)
}
