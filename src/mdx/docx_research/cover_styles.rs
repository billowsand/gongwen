//! 研究报告解耦封面的 Word 新款式（政务红线 / 纯黑、白皮书、内参、卷宗、蓝图）。
//!
//! 与 `docx_research::add_cover_classic` 一样，全部使用锚定页面的图文框段落（`framePr`）
//! 加段落边框 / 底纹排版，封面整体自成一节、不含表格，交回 `paginate` 走原分节逻辑。
//! 坐标单位 mm（距页左上角）；线宽 `size` 单位 1/8 pt（Word `w:sz` 口径）。
//! 相邻段落 `framePr` 与边框完全一致时 Word 把它们并成同一个框顺排（与经典封面同机制）。

use super::{
    FONT_BODY, FONT_HEAD, FONT_KAI, FONT_TITLE, exact_line, font_set, half_points,
    heading_plain_text, mm_to_twips,
};
use crate::mdx::common::front_matter::Metadata;
use crate::models::ResearchCoverStyle;
use crate::research::cover;
use docx_rs::*;

const FONT_FS: &str = "FangSong";
const STAGES: [&str; 4] = ["立项论证", "建设实施", "技术实现", "项目总结"];

pub(super) fn add_new_cover(
    docx: &mut Docx,
    title: Option<&str>,
    metadata: &Metadata,
    chapters: &[String],
    style: ResearchCoverStyle,
) {
    let ctx = CoverCtx::new(title, metadata, chapters, style);
    match style {
        ResearchCoverStyle::GovRed => gov(docx, &ctx, true),
        ResearchCoverStyle::GovBlack => gov(docx, &ctx, false),
        ResearchCoverStyle::Whitepaper => whitepaper(docx, &ctx),
        ResearchCoverStyle::Briefing => briefing(docx, &ctx),
        ResearchCoverStyle::Archive => archive(docx, &ctx),
        ResearchCoverStyle::Blueprint => blueprint(docx, &ctx),
        ResearchCoverStyle::Auto | ResearchCoverStyle::Classic | ResearchCoverStyle::Terminal => {}
    }
}

struct CoverCtx {
    doc_type: String,
    security: String,
    number_line: String,
    ident: String,
    title_lines: Vec<String>,
    title_stretch: Option<i32>,
    version_full: String,
    version_raw: String,
    original: String,
    byline: String,
    institution: String,
    date: String,
    stage: Option<usize>,
    chapters: Vec<String>,
}

impl CoverCtx {
    fn new(
        title: Option<&str>,
        metadata: &Metadata,
        chapters: &[String],
        style: ResearchCoverStyle,
    ) -> Self {
        let doc_type = metadata
            .doc_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("研究报告")
            .to_string();
        let security = cover::security_label(metadata.security.as_deref().unwrap_or("公开"));
        let years = metadata
            .security_years
            .as_deref()
            .map(str::trim)
            .unwrap_or("");
        let security = if security.is_empty() {
            String::new()
        } else if years.is_empty() {
            security.to_string()
        } else {
            format!("{security}★{years}")
        };
        let number = metadata.doc_number.as_deref().map(str::trim).unwrap_or("");
        let number_line = if number.is_empty() {
            String::new()
        } else {
            format!("编号：{number}")
        };
        let clean = heading_plain_text(title.unwrap_or("【待核实：文件名称】"));
        let title_lines = cover::title_lines(&clean, metadata.title_lines.as_deref());
        let scale = cover::title_scale_for(
            style,
            &clean,
            metadata.title_lines.as_deref(),
            metadata.title_scale,
        );
        let title_stretch = (scale < 1.0).then_some((scale * 100.0).round() as i32);
        let version_full = metadata
            .version
            .as_deref()
            .and_then(cover::version_mark)
            .unwrap_or_default();
        let version_raw = metadata
            .version
            .as_deref()
            .unwrap_or("")
            .trim()
            .trim_start_matches(['（', '('])
            .trim_end_matches(['）', ')'])
            .trim()
            .to_string();
        let institution = metadata
            .institution
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("【待核实：撰写单位】")
            .to_string();
        let date = metadata
            .date
            .as_deref()
            .map(cover::chinese_date)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let now = jiff::ZonedDateTime::now();
                let date = now.date();
                format!("{}年{}月", date.year(), date.month())
            });
        let byline = metadata
            .byline
            .as_deref()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("\u{3000}");
        let stage = cover::Family::of(&doc_type).stage();
        Self {
            doc_type,
            security,
            number_line,
            ident: metadata
                .ident
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            title_lines,
            title_stretch,
            version_full,
            version_raw,
            original: metadata
                .original_title
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            byline,
            institution,
            date,
            stage,
            chapters: chapters.iter().take(5).cloned().collect(),
        }
    }
}

fn run(text: &str, font: &str, pt: f32, color: &str) -> Run {
    let r = Run::new()
        .add_text(text)
        .fonts(font_set(font))
        .size(half_points(pt));
    if color != "000000" { r.color(color) } else { r }
}

fn tracked(r: Run, spacing_pt: f32) -> Run {
    if spacing_pt != 0.0 {
        r.character_spacing((spacing_pt * 20.0).round() as i32)
    } else {
        r
    }
}

fn multiline_title(
    lines: &[String],
    font: &str,
    pt: f32,
    color: &str,
    line_pt: f32,
    stretch: Option<i32>,
) -> Paragraph {
    let title_run = |text: &str| {
        let r = run(text, font, pt, color);
        match stretch {
            Some(percent) => r.stretch(percent),
            None => r,
        }
    };
    let mut p = Paragraph::new()
        .align(AlignmentType::Center)
        .line_spacing(exact_line(line_pt))
        .add_run(title_run(lines.first().map_or("", String::as_str)));
    for line in lines.iter().skip(1) {
        p = p
            .add_run(Run::new().add_break(BreakType::TextWrapping))
            .add_run(title_run(line));
    }
    p
}

fn sized_frame(mut p: Paragraph, x: f32, y: f32, w: f32, h: f32) -> Paragraph {
    p.property = p.property.clone().frame_property(
        FrameProperty::new()
            .h_anchor("page")
            .v_anchor("page")
            .x(mm_to_twips(x))
            .y(mm_to_twips(y))
            .width(mm_to_twips(w) as u32)
            .height(mm_to_twips(h) as u32)
            .h_rule("exact")
            .wrap("none"),
    );
    p
}

/// 封面所有框都用 `wrap("none")`：外框、面板底色、骑缝标签与文字层互相重叠，
/// 不能像普通正文框那样 `around` 把文字绕到框外；框内顺排仍靠同参 `framePr` 合并。
fn framed(mut p: Paragraph, x: f32, y: f32, w: f32) -> Paragraph {
    p.property = p.property.clone().frame_property(
        FrameProperty::new()
            .h_anchor("page")
            .v_anchor("page")
            .x(mm_to_twips(x))
            .y(mm_to_twips(y))
            .width(mm_to_twips(w) as u32)
            .wrap("none"),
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

fn mm_line(mm: f32) -> LineSpacing {
    LineSpacing::new()
        .before(0)
        .after(0)
        .line(mm_to_twips(mm))
        .line_rule(LineSpacingType::Exact)
}

fn border_set(sides: &[(ParagraphBorderPosition, usize, &str, usize)]) -> ParagraphBorders {
    let mut borders = ParagraphBorders::with_empty();
    for (pos, size, color, space) in sides {
        borders = borders.set(
            ParagraphBorder::new(pos.clone())
                .val(BorderType::Single)
                .size(*size)
                .space(*space)
                .color(*color),
        );
    }
    borders
}

fn full_border(
    size: usize,
    color: &str,
    space: usize,
) -> Vec<(ParagraphBorderPosition, usize, &str, usize)> {
    vec![
        (ParagraphBorderPosition::Top, size, color, space),
        (ParagraphBorderPosition::Left, size, color, space),
        (ParagraphBorderPosition::Bottom, size, color, space),
        (ParagraphBorderPosition::Right, size, color, space),
    ]
}

fn bordered(
    mut p: Paragraph,
    sides: &[(ParagraphBorderPosition, usize, &str, usize)],
) -> Paragraph {
    p.property = p.property.clone().set_borders(border_set(sides));
    p
}

fn shaded(mut p: Paragraph, hex: &str) -> Paragraph {
    p.property = p.property.clone().shading(Shading::new().fill(hex));
    p
}

fn push(docx: &mut Docx, p: Paragraph) {
    *docx = docx.clone().add_paragraph(p);
}

/// 空心矩形外框（无底色，绝不遮住上面的文字）。段落行高压到 2pt，
/// 让段落边框按 `framePr` 的精确框高绘制，而不是随文本行基线溢出框外。
fn box_frame(
    docx: &mut Docx,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    sides: &[(ParagraphBorderPosition, usize, &str, usize)],
) {
    let p = bordered(
        Paragraph::new()
            .line_spacing(exact_line(2.0))
            .add_run(Run::new().add_text("").size(2)),
        sides,
    );
    push(docx, sized_frame(p, x, y, w, h));
}

fn plain_line(docx: &mut Docx, p: Paragraph, x: f32, y: f32, w: f32) {
    push(docx, framed(p, x, y, w));
}

fn dotted_rule(docx: &mut Docx, x: f32, y: f32, w: f32, color: &str) {
    let mut p = Paragraph::new()
        .line_spacing(exact_line(2.0))
        .add_run(Run::new().add_text("").size(2));
    p.property = p.property.clone().set_borders(
        ParagraphBorders::with_empty().set(
            ParagraphBorder::new(ParagraphBorderPosition::Bottom)
                .val(BorderType::Dotted)
                .size(4)
                .space(0)
                .color(color),
        ),
    );
    plain_line(docx, p, x, y, w);
}

fn top_meta(docx: &mut Docx, ctx: &CoverCtx, x_left: f32, x_right: f32, y: f32, pt: f32) {
    if !ctx.security.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Left)
                .line_spacing(exact_line(cover::layout::SECURITY_PT * 1.3))
                .add_run(run(
                    &ctx.security,
                    FONT_HEAD,
                    cover::layout::SECURITY_PT,
                    "000000",
                )),
            x_left,
            y,
            80.0,
        );
    }
    if !ctx.number_line.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Right)
                .line_spacing(exact_line(pt * 1.3))
                .add_run(run(&ctx.number_line, FONT_FS, pt, "000000")),
            x_right - 80.0,
            y,
            80.0,
        );
    }
}

fn gov(docx: &mut Docx, ctx: &CoverCtx, red: bool) {
    let rc_hex = if red { "C00000" } else { "000000" };
    top_meta(docx, ctx, 25.0, 185.0, 23.0, 12.5);

    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Center)
            .line_spacing(exact_line(42.0))
            .add_run(tracked(run(&ctx.doc_type, FONT_TITLE, 34.0, rc_hex), 8.16)),
        25.0,
        56.0,
        160.0,
    );
    if !ctx.ident.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(20.0))
                .add_run(run(&ctx.ident, FONT_KAI, 14.0, "333333")),
            25.0,
            82.0,
            160.0,
        );
    }
    push(docx, rule(99.0, 25, rc_hex, 160.0, 25.0));
    push(docx, rule(104.0, 7, rc_hex, 160.0, 25.0));

    // 题名 + 稿次同一 framePr（Word 并框顺序排下，题名换行多也不压住稿次）。
    let title_frame = |p: Paragraph| framed(p, 26.0, 120.0, 158.0);
    push(
        docx,
        title_frame(multiline_title(
            &ctx.title_lines,
            FONT_TITLE,
            30.0,
            "000000",
            48.0,
            ctx.title_stretch,
        )),
    );
    if !ctx.version_full.is_empty() {
        push(
            docx,
            title_frame(
                Paragraph::new()
                    .align(AlignmentType::Center)
                    .line_spacing(exact_line(22.0).before(mm_to_twips(7.0) as u32))
                    .add_run(run(&ctx.version_full, FONT_KAI, 16.0, "000000")),
            ),
        );
    }

    if let Some(stage) = ctx.stage {
        for (i, name) in STAGES.iter().enumerate() {
            let x = 25.0 + i as f32 * 40.0;
            let on = i == stage;
            let (size, color, font_pt) = if on {
                (22, "111111", 11.0)
            } else {
                (6, "969696", 10.5)
            };
            let p = Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(font_pt * 1.3).before(mm_to_twips(2.0) as u32))
                .add_run(run(name, FONT_HEAD, font_pt, color));
            let p = bordered(p, &[(ParagraphBorderPosition::Top, size, color, 3)]);
            push(docx, framed(p, x, 214.0, 38.0));
        }
    } else if !ctx.byline.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(22.0))
                .add_run(run(&ctx.byline, FONT_KAI, 15.5, "000000")),
            25.0,
            216.0,
            160.0,
        );
    }

    let org_y = if ctx.stage.is_some() { 238.0 } else { 235.0 };
    let bottom_frame = |p: Paragraph| framed(p, 25.0, org_y, 160.0);
    push(
        docx,
        bottom_frame(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(28.0))
                .add_run(run(&ctx.institution, FONT_HEAD, 20.0, "000000")),
        ),
    );
    push(
        docx,
        bottom_frame(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(24.0).before(mm_to_twips(4.0) as u32))
                .add_run(run(&ctx.date, FONT_FS, 16.0, "000000")),
        ),
    );
}

fn whitepaper(docx: &mut Docx, ctx: &CoverCtx) {
    let navy = "1B3A5C";
    plain_line(
        docx,
        Paragraph::new()
            .line_spacing(exact_line(12.0))
            .add_run(run("■", FONT_HEAD, 11.0, navy)),
        26.0,
        23.0,
        8.0,
    );
    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Left)
            .line_spacing(exact_line(18.0))
            .add_run(tracked(run(&ctx.doc_type, FONT_HEAD, 12.5, navy), 3.1)),
        31.5,
        23.0,
        90.0,
    );
    if !ctx.security.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Left)
                .line_spacing(exact_line(cover::layout::SECURITY_PT * 1.3))
                .add_run(run(
                    &ctx.security,
                    FONT_HEAD,
                    cover::layout::SECURITY_PT,
                    navy,
                )),
            26.0,
            29.0,
            80.0,
        );
    }
    if !ctx.ident.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Right)
                .line_spacing(exact_line(15.0))
                .add_run(run(&ctx.ident, FONT_BODY, 10.5, "5A6470")),
            120.0,
            23.5,
            64.0,
        );
    }
    push(docx, rule(38.0, 6, navy, 158.0, 26.0));

    if !ctx.version_raw.is_empty() {
        let w_mm = (ctx.version_raw.chars().count() as f32 * 3.4 + 8.0).clamp(14.0, 70.0);
        let p = bordered(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(14.0))
                .add_run(run(&ctx.version_raw, FONT_HEAD, 10.0, navy)),
            &full_border(6, navy, 4),
        );
        plain_line(docx, p, 26.0, 62.0, w_mm);
    }

    let title_frame = |p: Paragraph| framed(p, 26.0, 80.0, 158.0);
    push(
        docx,
        title_frame(
            multiline_title(
                &ctx.title_lines,
                FONT_TITLE,
                35.0,
                "14263A",
                56.0,
                ctx.title_stretch,
            )
            .align(AlignmentType::Left),
        ),
    );
    if !ctx.original.is_empty() {
        push(
            docx,
            title_frame(
                Paragraph::new()
                    .align(AlignmentType::Left)
                    .line_spacing(exact_line(22.5).before(mm_to_twips(8.0) as u32))
                    .add_run(
                        Run::new()
                            .add_text(&ctx.original)
                            .fonts(font_set("Times New Roman"))
                            .size(half_points(14.5))
                            .italic()
                            .color("4A5560"),
                    ),
            ),
        );
    }

    push(docx, rule(188.0, 12, navy, 22.0, 26.0));

    let mut items: Vec<(&str, String)> = Vec::new();
    if !ctx.number_line.is_empty() {
        let raw_no = ctx.number_line.trim_start_matches("编号：").to_string();
        items.push(("文件编号", raw_no));
    }
    if !ctx.version_full.is_empty() {
        items.push(("报告版本", ctx.version_full.clone()));
    }
    items.push(("编制单位", ctx.institution.clone()));
    if let Some(stage) = ctx.stage {
        items.push(("项目阶段", STAGES[stage.min(3)].to_string()));
    }
    if !ctx.byline.is_empty() {
        items.push(("课题署名", ctx.byline.clone()));
    }
    if !ctx.date.is_empty() {
        items.push(("完成日期", ctx.date.clone()));
    }
    for (i, (label, value)) in items.iter().enumerate() {
        let y = 204.0 + i as f32 * 11.0;
        let p = Paragraph::new()
            .align(AlignmentType::Left)
            .line_spacing(exact_line(18.0).before(mm_to_twips(2.0) as u32))
            .add_tab(
                Tab::new()
                    .val(TabValueType::Left)
                    .pos(mm_to_twips(32.0) as usize),
            )
            .add_run(run(label, FONT_HEAD, 10.5, "4A5560"))
            .add_run(Run::new().add_tab())
            .add_run(run(value, FONT_BODY, 12.5, "000000"));
        let p = bordered(p, &[(ParagraphBorderPosition::Bottom, 3, "C8CED4", 2)]);
        plain_line(docx, p, 26.0, y, 158.0);
    }
}

fn briefing(docx: &mut Docx, ctx: &CoverCtx) {
    let red = "B53D30";
    top_meta(docx, ctx, 24.0, 186.0, 20.0, 11.5);
    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Center)
            .line_spacing(exact_line(44.0))
            .add_run(tracked(run(&ctx.doc_type, FONT_TITLE, 36.0, red), 9.36)),
        24.0,
        40.0,
        162.0,
    );
    if !ctx.ident.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(22.0))
                .add_run(tracked(run(&ctx.ident, FONT_BODY, 14.0, "000000"), 1.7)),
            24.0,
            64.0,
            162.0,
        );
    }
    push(docx, rule(79.0, 27, red, 162.0, 24.0));
    push(docx, rule(84.5, 7, red, 162.0, 24.0));

    plain_line(
        docx,
        multiline_title(
            &ctx.title_lines,
            FONT_TITLE,
            27.5,
            "000000",
            44.5,
            ctx.title_stretch,
        ),
        24.0,
        99.0,
        162.0,
    );
    if !ctx.byline.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(22.0))
                .add_run(run(&ctx.byline, FONT_KAI, 15.0, "000000")),
            24.0,
            151.0,
            162.0,
        );
    }

    let n = ctx.chapters.len().min(5);
    if n > 0 {
        let box_h = 11.0 + n as f32 * 12.0 + 7.0;
        box_frame(docx, 24.0, 176.0, 162.0, box_h, &full_border(6, red, 0));
        // 「本期要目」白底骑缝标签（后添加盖在框线上，底纹把被压的那段框线盖掉）。
        let tag = shaded(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(22.0))
                .add_run(tracked(run("本期要目", FONT_TITLE, 15.0, red), 3.0)),
            "FFFFFF",
        );
        plain_line(docx, tag, 78.0, 171.0, 54.0);
        for (i, ch) in ctx.chapters.iter().take(n).enumerate() {
            let y = 188.0 + i as f32 * 12.0;
            let p = Paragraph::new()
                .align(AlignmentType::Left)
                .line_spacing(exact_line(18.0))
                .add_tab(
                    Tab::new()
                        .val(TabValueType::Left)
                        .pos(mm_to_twips(10.0) as usize),
                )
                .add_run(run(&format!("{:02}", i + 1), FONT_HEAD, 10.5, red))
                .add_run(Run::new().add_tab())
                .add_run(run(ch, FONT_BODY, 12.8, "000000"));
            plain_line(docx, p, 37.0, y, 136.0);
            dotted_rule(docx, 37.0, y + 8.4, 134.0, "D5D9DD");
        }
        push(docx, rule(176.0 + box_h, 6, red, 162.0, 24.0));
    }

    push(docx, rule(267.0, 4, "000000", 162.0, 24.0));
    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Left)
            .line_spacing(exact_line(18.0))
            .add_run(run(&ctx.institution, FONT_HEAD, 12.5, "000000")),
        24.0,
        273.0,
        90.0,
    );
    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Right)
            .line_spacing(exact_line(18.0))
            .add_run(run(&ctx.date, FONT_BODY, 12.5, "000000")),
        114.0,
        273.0,
        72.0,
    );
}

fn archive(docx: &mut Docx, ctx: &CoverCtx) {
    let ink = "000000";
    box_frame(docx, 18.0, 18.0, 174.0, 261.0, &full_border(10, ink, 0));
    box_frame(docx, 20.6, 20.6, 168.8, 255.8, &full_border(3, ink, 0));
    top_meta(docx, ctx, 31.0, 179.0, 30.5, 12.0);

    // 卷宗签条：文种、横线、题名、稿次各自成段但 framePr 与边框完全一致，Word 并为同一个大框。
    let sign_w = 140.0;
    let sign_x = 105.0 - sign_w / 2.0;
    let sign_borders = full_border(14, ink, 20);
    let sign_frame = |p: Paragraph| framed(bordered(p, &sign_borders), sign_x, 66.0, sign_w);
    push(
        docx,
        sign_frame(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(26.0).before(mm_to_twips(8.0) as u32))
                .add_run(tracked(run(&ctx.doc_type, FONT_HEAD, 15.5, ink), 5.4)),
        ),
    );
    push(
        docx,
        sign_frame(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(18.0))
                .add_run(run("────────", FONT_BODY, 12.0, ink)),
        ),
    );
    push(
        docx,
        sign_frame(multiline_title(
            &ctx.title_lines,
            FONT_TITLE,
            26.0,
            ink,
            41.0,
            ctx.title_stretch,
        )),
    );
    if !ctx.version_full.is_empty() {
        push(
            docx,
            sign_frame(
                Paragraph::new()
                    .align(AlignmentType::Center)
                    .line_spacing(exact_line(20.0).after(mm_to_twips(8.0) as u32))
                    .add_run(run(&ctx.version_full, FONT_BODY, 12.5, ink)),
            ),
        );
    }

    let mut rows: Vec<(&str, String)> = vec![("编制单位", ctx.institution.clone())];
    if !ctx.byline.is_empty() {
        rows.push(("课题署名", ctx.byline.clone()));
    } else if !ctx.ident.is_empty() {
        rows.push(("课题编号", ctx.ident.clone()));
    }
    rows.push(("编制日期", ctx.date.clone()));
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = 172.0 + i as f32 * 13.0;
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Right)
                .line_spacing(exact_line(20.0))
                .add_run(run(label, FONT_FS, 14.0, ink)),
            38.0,
            y,
            26.0,
        );
        let vp = Paragraph::new()
            .align(AlignmentType::Left)
            .line_spacing(exact_line(22.0))
            .add_run(run(&format!("\u{3000}{value}"), FONT_BODY, 14.5, ink));
        plain_line(
            docx,
            bordered(vp, &[(ParagraphBorderPosition::Bottom, 4, ink, 2)]),
            69.0,
            y - 1.2,
            100.0,
        );
    }

    if let Some(stage) = ctx.stage {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Right)
                .line_spacing(exact_line(18.0))
                .add_run(run("归档阶段", FONT_FS, 12.5, ink)),
            38.0,
            211.5,
            26.0,
        );
        for (i, name) in STAGES.iter().enumerate() {
            let x = 69.0 + i as f32 * 27.2;
            let on = i == stage;
            let box_char = if on { "■" } else { "□" };
            plain_line(
                docx,
                Paragraph::new()
                    .align(AlignmentType::Left)
                    .line_spacing(exact_line(16.0))
                    .add_run(run(box_char, FONT_HEAD, 11.0, ink))
                    .add_run(run(" ", FONT_HEAD, 10.0, ink))
                    .add_run(run(
                        name,
                        FONT_HEAD,
                        if on { 10.5 } else { 10.0 },
                        if on { ink } else { "444444" },
                    )),
                x,
                221.6,
                26.8,
            );
        }
    }
}

fn blueprint(docx: &mut Docx, ctx: &CoverCtx) {
    let ink = "16242E";
    let accent = "B53D30";
    let cyan = "365563";
    // 四角裁切角标：横竖细线各一段，组成 L 形。
    for (x, y) in [
        (14.0_f32, 14.0_f32),
        (190.0, 14.0),
        (14.0, 277.0),
        (190.0, 277.0),
    ] {
        let top_or_bottom = if (y - 14.0).abs() < 0.1 {
            ParagraphBorderPosition::Top
        } else {
            ParagraphBorderPosition::Bottom
        };
        let left_or_right = if x < 100.0 {
            ParagraphBorderPosition::Left
        } else {
            ParagraphBorderPosition::Right
        };
        let p = Paragraph::new()
            .line_spacing(exact_line(2.0))
            .add_run(Run::new().add_text("").size(2));
        box_frame_l(
            docx,
            p,
            x,
            y,
            6.0,
            6.0,
            &[
                (top_or_bottom, 4, "A0ADB3", 0),
                (left_or_right, 4, "A0ADB3", 0),
            ],
        );
    }

    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Left)
            .line_spacing(exact_line(14.0))
            .add_run(run("RESEARCH / 研究报告", FONT_HEAD, 9.5, cyan)),
        25.0,
        23.0,
        80.0,
    );
    if !ctx.security.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Right)
                .line_spacing(exact_line(cover::layout::SECURITY_PT * 1.3))
                .add_run(run(
                    &ctx.security,
                    FONT_HEAD,
                    cover::layout::SECURITY_PT,
                    accent,
                )),
            110.0,
            22.0,
            75.0,
        );
    }
    if !ctx.number_line.is_empty() {
        let raw = ctx.number_line.trim_start_matches("编号：");
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Right)
                .line_spacing(exact_line(13.0))
                .add_run(run(&format!("NO. {raw}"), FONT_HEAD, 9.0, cyan)),
            110.0,
            31.0,
            75.0,
        );
    }

    let badge_w = (ctx.doc_type.chars().count() as f32 * 5.6 + 8.0).clamp(20.0, 80.0);
    let badge = shaded(
        Paragraph::new()
            .align(AlignmentType::Center)
            .line_spacing(
                exact_line(22.0)
                    .before(mm_to_twips(1.5) as u32)
                    .after(mm_to_twips(1.5) as u32),
            )
            .add_run(run(&ctx.doc_type, FONT_HEAD, 14.0, "FFFFFF")),
        accent,
    );
    plain_line(docx, badge, 25.0, 44.0, badge_w);
    if !ctx.ident.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Left)
                .line_spacing(exact_line(16.0).before(mm_to_twips(2.0) as u32))
                .add_run(run(&ctx.ident, FONT_HEAD, 10.5, cyan)),
            25.0 + badge_w + 5.0,
            44.0,
            (185.0 - (25.0 + badge_w + 5.0)).max(40.0),
        );
    }

    plain_line(
        docx,
        multiline_title(
            &ctx.title_lines,
            FONT_HEAD,
            29.0,
            ink,
            47.0,
            ctx.title_stretch,
        )
        .align(AlignmentType::Left),
        25.0,
        71.0,
        160.0,
    );
    push(docx, rule(122.0, 16, accent, 28.0, 25.0));
    push(docx, rule(122.0, 5, "A0ADB3", 132.0, 53.0));

    let n = ctx.chapters.len().min(5);
    let panel_h = if n > 0 { 23.0 + n as f32 * 11.2 } else { 22.0 };
    let panel = shaded(
        Paragraph::new()
            .line_spacing(mm_line(panel_h))
            .add_run(Run::new().add_text("").size(2)),
        "F4F5F5",
    );
    push(docx, sized_frame(panel, 25.0, 130.0, 160.0, panel_h));
    let accent_bar = shaded(
        Paragraph::new()
            .line_spacing(mm_line(panel_h))
            .add_run(Run::new().add_text("").size(2)),
        accent,
    );
    push(docx, sized_frame(accent_bar, 25.0, 130.0, 1.8, panel_h));

    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Left)
            .line_spacing(exact_line(14.0))
            .add_run(run("CONTENTS / 研究结构", FONT_HEAD, 9.5, cyan)),
        33.0,
        134.0,
        80.0,
    );
    if n > 0 {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Right)
                .line_spacing(exact_line(14.0))
                .add_run(run(&format!("CH.01—{n:02}"), FONT_HEAD, 9.0, cyan)),
            145.0,
            134.0,
            32.0,
        );
        for (i, ch) in ctx.chapters.iter().take(n).enumerate() {
            let y = 144.0 + i as f32 * 11.2;
            plain_line(
                docx,
                Paragraph::new()
                    .align(AlignmentType::Left)
                    .line_spacing(exact_line(18.0))
                    .add_run(run(&format!("{:02}", i + 1), FONT_HEAD, 9.5, accent))
                    .add_run(run("   ", FONT_BODY, 12.0, ink))
                    .add_run(run(ch, FONT_HEAD, 12.0, ink)),
                33.0,
                y - 0.6,
                148.0,
            );
        }
    }

    if let Some(stage) = ctx.stage {
        for (i, name) in STAGES.iter().enumerate() {
            let x = 25.0 + i as f32 * 40.6;
            let on = i == stage;
            let (bg_hex, fg, sub, border_hex) = if on {
                (accent, "FFFFFF", "FFE3DF", accent)
            } else {
                ("FFFFFF", ink, "8A989F", "A0ADB3")
            };
            let p = Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(
                    exact_line(15.0)
                        .before(mm_to_twips(1.0) as u32)
                        .after(mm_to_twips(1.0) as u32),
                )
                .add_run(run(&format!("STAGE {:02}", i + 1), FONT_HEAD, 8.5, sub))
                .add_run(Run::new().add_break(BreakType::TextWrapping))
                .add_run(run(name, FONT_HEAD, 11.5, fg));
            let p = bordered(shaded(p, bg_hex), &full_border(5, border_hex, 3));
            plain_line(docx, p, x, 222.0, 37.4);
        }
    } else if !ctx.byline.is_empty() {
        plain_line(
            docx,
            Paragraph::new()
                .align(AlignmentType::Left)
                .line_spacing(exact_line(22.0))
                .add_run(run(&ctx.byline, FONT_KAI, 14.0, ink)),
            25.0,
            232.0,
            160.0,
        );
    }

    push(docx, rule(258.0, 8, ink, 160.0, 25.0));
    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Left)
            .line_spacing(exact_line(24.0))
            .add_run(run(&ctx.institution, FONT_HEAD, 16.5, ink)),
        25.0,
        264.0,
        110.0,
    );
    plain_line(
        docx,
        Paragraph::new()
            .align(AlignmentType::Left)
            .line_spacing(exact_line(16.0))
            .add_run(run(&ctx.date, FONT_BODY, 11.5, cyan)),
        25.0,
        275.0,
        80.0,
    );
    if !ctx.version_raw.is_empty() {
        let w_mm = (ctx.version_raw.chars().count() as f32 * 4.5 + 8.0).clamp(20.0, 45.0);
        let p = bordered(
            Paragraph::new()
                .align(AlignmentType::Center)
                .line_spacing(exact_line(18.0))
                .add_run(run(&ctx.version_raw, FONT_HEAD, 12.0, accent)),
            &full_border(8, accent, 3),
        );
        plain_line(docx, p, 185.0 - w_mm, 266.0, w_mm);
    }
}

fn box_frame_l(
    docx: &mut Docx,
    p: Paragraph,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    sides: &[(ParagraphBorderPosition, usize, &str, usize)],
) {
    push(docx, sized_frame(bordered(p, sides), x, y, w, h));
}
