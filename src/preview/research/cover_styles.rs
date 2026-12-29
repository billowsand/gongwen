//! 研究报告解耦封面的新增款：政务红线 / 纯黑、学术白皮书、决策内参、档案卷宗、终端蓝图。
//!
//! 坐标全部按距 A4 纸左上角毫米数落位，与 `assets/typst/research.typ` 中对应封面函数逐项一致。
//! 预览入口负责把纸张换成白底亮色纸面（`report_paper(false)`、`metrics.terminal = false`）。

use std::sync::Arc;

use crate::export;
use crate::models::{DraftInput, NumberingConfig, ResearchCoverStyle, ResearchMetadata};
use crate::preview::layout::sheet;
use crate::preview::{Metrics, fit, math_flow};
use crate::research::cover;
use crate::theme;
use egui::{Align, Color32, Stroke};

const STAGE_NAMES: [&str; 4] = ["立项论证", "建设实施", "技术实现", "项目总结"];
/// Typst `sp` / `tracking` 只在中文字形间插间距，末字不加；egui 末字也会加，画时扣掉这半截尾距。
fn trail_mm(metrics: &Metrics, pt: f32, tracking: f32) -> f32 {
    metrics.mm(pt * 0.3528 * tracking)
}

pub(crate) fn draw_cover_style(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    input: &DraftInput,
    markdown: &str,
    numbering: &NumberingConfig,
    kind: ResearchCoverStyle,
) {
    let chapters: Vec<String> = super::outline_for(markdown, input.research.template, numbering)
        .into_iter()
        .filter(|entry| entry.level == 2)
        .take(5)
        .map(|entry| entry.text)
        .collect();
    sheet(ui, metrics, |ui| {
        let height = (metrics.page_height - metrics.margin_top * 2.0).max(0.0);
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(metrics.content, height), egui::Sense::hover());
        let page = rect.min - egui::vec2(metrics.margin_left, metrics.margin_top);
        let grid = Grid {
            ui,
            metrics,
            page,
            style: kind,
        };
        grid.bar(0.0, 0.0, 210.0, 297.0, Color32::WHITE);
        match kind {
            ResearchCoverStyle::GovRed => grid.gov(input, markdown, true),
            ResearchCoverStyle::GovBlack => grid.gov(input, markdown, false),
            ResearchCoverStyle::Whitepaper => grid.whitepaper(input, markdown),
            ResearchCoverStyle::Briefing => grid.briefing(input, markdown, &chapters),
            ResearchCoverStyle::Archive => grid.archive(input, markdown),
            ResearchCoverStyle::Blueprint => grid.blueprint(input, markdown, &chapters),
            ResearchCoverStyle::Auto
            | ResearchCoverStyle::Classic
            | ResearchCoverStyle::Terminal => {}
        }
    });
}

struct Spec<'a> {
    text: &'a str,
    family: &'a str,
    pt: f32,
    align: Align,
    wrap: f32,
    leading: f32,
    tracking: f32,
    italic: bool,
    math: bool,
    color: Color32,
    /// 横向压缩比（1.0 为不压缩）；与新封面各款的框宽、字号配套。
    scale: f32,
}

impl<'a> Spec<'a> {
    fn new(text: &'a str, family: &'a str, pt: f32) -> Self {
        Self {
            text,
            family,
            pt,
            align: Align::Center,
            wrap: 158.0,
            leading: 1.3,
            tracking: 0.0,
            italic: false,
            math: false,
            color: Color32::BLACK,
            scale: 1.0,
        }
    }

    fn left(mut self) -> Self {
        self.align = Align::LEFT;
        self
    }

    fn right(mut self) -> Self {
        self.align = Align::RIGHT;
        self
    }

    fn wrap(mut self, w: f32) -> Self {
        self.wrap = w;
        self
    }

    fn leading(mut self, leading: f32) -> Self {
        self.leading = leading;
        self
    }

    fn tracking(mut self, em: f32) -> Self {
        self.tracking = em;
        self
    }

    fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    fn math(mut self) -> Self {
        self.math = true;
        self
    }

    fn color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }

    fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
}

struct Grid<'a> {
    ui: &'a egui::Ui,
    metrics: &'a Metrics,
    page: egui::Pos2,
    style: ResearchCoverStyle,
}

impl Grid<'_> {
    fn mm(&self, v: f32) -> f32 {
        self.metrics.mm(v)
    }

    fn pos(&self, x: f32, y: f32) -> egui::Pos2 {
        self.page + egui::vec2(self.mm(x), self.mm(y))
    }

    fn rect_mm(&self, x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_max(self.pos(x, y), self.pos(x + w, y + h))
    }

    fn galley(&self, s: &Spec<'_>) -> Arc<egui::Galley> {
        let font = self.metrics.font(s.family, s.pt);
        let size = font.size;
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = if s.scale < 1.0 {
            f32::INFINITY
        } else {
            self.mm(s.wrap)
        };
        job.halign = s.align;
        job.append(
            s.text,
            0.0,
            egui::TextFormat {
                font_id: font,
                color: s.color,
                line_height: Some(size * s.leading),
                extra_letter_spacing: size * s.tracking,
                italics: s.italic,
                ..Default::default()
            },
        );
        let galley = self.ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
        fit::squeeze(galley, s.scale)
    }

    /// 在 `(x, y)` 画一段字（x 按对齐方式作左缘 / 中线 / 右缘锚点），返回底边 y（mm）。
    fn paint(&self, s: &Spec<'_>, x: f32, y: f32) -> f32 {
        if s.math && math_flow::has_math(s.text) {
            let origin = self.pos(x, y);
            let painter = self.ui.painter();
            let font = self.metrics.font(s.family, s.pt);
            let line_h = font.size * s.leading;
            let wrap = if s.scale < 1.0 {
                f32::INFINITY
            } else {
                self.mm(s.wrap)
            };
            let style = math_flow::FlowStyle::block((font.clone(), font), s.pt, line_h, wrap, None);
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = wrap;
            job.halign = s.align;
            let mut bold_ranges = Vec::new();
            let slots = math_flow::append_with_math(
                self.ui,
                self.metrics,
                &mut job,
                s.text,
                &style,
                &mut bold_ranges,
            );
            let galley = fit::squeeze(
                self.ui.ctx().fonts_mut(|fonts| fonts.layout_job(job)),
                s.scale,
            );
            painter.galley(origin, galley.clone(), s.color);
            math_flow::paint_slots_scaled(painter, self.metrics, origin, &galley, &slots, s.scale);
            return y + galley.size().y / self.mm(1.0);
        }
        let g = self.galley(s);
        self.ui.painter().galley(self.pos(x, y), g.clone(), s.color);
        y + g.size().y / self.mm(1.0)
    }

    fn text(&self, s: &Spec<'_>, x: f32, y: f32) {
        self.paint(s, x, y);
    }

    fn bar(&self, x: f32, y: f32, w: f32, h: f32, color: Color32) {
        self.ui
            .painter()
            .rect_filled(self.rect_mm(x, y, w, h), 0.0, color);
    }

    fn hline(&self, x: f32, y: f32, w: f32, thickness_mm: f32, color: Color32) {
        self.ui.painter().line_segment(
            [self.pos(x, y), self.pos(x + w, y)],
            Stroke::new(self.mm(thickness_mm), color),
        );
    }

    fn dotted_hline(&self, x: f32, y: f32, w: f32, thickness_pt: f32, color: Color32) {
        let stroke = Stroke::new(self.mm(thickness_pt * 0.3528), color);
        let painter = self.ui.painter();
        let mut cur = x;
        while cur + 0.8 < x + w {
            painter.line_segment([self.pos(cur, y), self.pos(cur + 0.8, y)], stroke);
            cur += 2.4;
        }
    }

    fn box_outline(&self, x: f32, y: f32, w: f32, h: f32, thickness_mm: f32, color: Color32) {
        self.ui.painter().rect_stroke(
            self.rect_mm(x, y, w, h),
            0.0,
            Stroke::new(self.mm(thickness_mm), color),
            egui::StrokeKind::Inside,
        );
    }

    fn gov(&self, input: &DraftInput, markdown: &str, red: bool) {
        let meta = &input.research;
        let ink = Color32::BLACK;
        let rc = if red {
            Color32::from_rgb(192, 0, 0)
        } else {
            ink
        };
        let sec = security_text(meta);
        if !sec.is_empty() {
            self.text(
                &Spec::new(&sec, theme::FONT_HEITI, cover::layout::SECURITY_PT).left(),
                25.0,
                23.0,
            );
        }
        let number = meta.file_number.trim();
        if !number.is_empty() {
            self.text(
                &Spec::new(&format!("编号：{number}"), theme::FONT_FANGSONG, 12.5).right(),
                185.0,
                23.0,
            );
        }
        self.text(
            &Spec::new(&doc_type(meta), theme::FONT_BIAOSONG, 34.0)
                .tracking(0.24)
                .color(rc),
            105.0,
            56.0,
        );
        let ident = meta.ident.trim();
        if !ident.is_empty() {
            self.text(
                &Spec::new(ident, theme::FONT_KAITI, 14.0).color(Color32::from_rgb(51, 51, 51)),
                105.0,
                82.0,
            );
        }
        self.hline(25.0, 99.0, 160.0, 1.1, rc);
        self.hline(25.0, 104.0, 160.0, 0.3, rc);
        let (title, scale) = clean_title(input, markdown, self.style);
        let title_bottom = self.paint(
            &Spec::new(&title, theme::FONT_BIAOSONG, 30.0)
                .leading(1.6)
                .wrap(158.0)
                .scale(scale)
                .math(),
            105.0,
            120.0,
        );
        if let Some(version) = cover::version_mark(&meta.version) {
            self.text(
                &Spec::new(&version, theme::FONT_KAITI, 16.0),
                105.0,
                title_bottom + 9.0,
            );
        }
        let stage = stage_of(meta);
        let org_y = if stage.is_some() { 238.0 } else { 235.0 };
        let date_y = if stage.is_some() { 254.0 } else { 251.0 };
        if let Some(stage) = stage {
            for (i, name) in STAGE_NAMES.iter().enumerate() {
                let x = 25.0 + i as f32 * 40.0;
                let on = i == stage;
                let col = if on {
                    Color32::from_rgb(17, 17, 17)
                } else {
                    Color32::from_rgb(150, 150, 150)
                };
                self.hline(x, 214.0, 38.0, if on { 1.0 } else { 0.3 }, col);
                self.text(
                    &Spec::new(name, theme::FONT_HEITI, if on { 11.0 } else { 10.5 })
                        .color(col)
                        .wrap(38.0),
                    x + 19.0,
                    217.5,
                );
            }
        } else {
            let byline = byline_text(meta);
            if !byline.is_empty() {
                self.text(&Spec::new(&byline, theme::FONT_KAITI, 15.5), 105.0, 216.0);
            }
        }
        self.text(
            &Spec::new(&institution(meta), theme::FONT_HEITI, 20.0),
            105.0,
            org_y,
        );
        let date = date_text(meta);
        if !date.is_empty() {
            self.text(&Spec::new(&date, theme::FONT_FANGSONG, 16.0), 105.0, date_y);
        }
    }

    fn whitepaper(&self, input: &DraftInput, markdown: &str) {
        let meta = &input.research;
        let navy = Color32::from_rgb(27, 58, 92);
        self.bar(26.0, 24.2, 3.0, 3.0, navy);
        self.text(
            &Spec::new(&doc_type(meta), theme::FONT_HEITI, 12.5)
                .left()
                .tracking(0.25)
                .color(navy),
            31.5,
            23.0,
        );
        let sec = security_text(meta);
        if !sec.is_empty() {
            self.text(
                &Spec::new(&sec, theme::FONT_HEITI, cover::layout::SECURITY_PT)
                    .left()
                    .color(navy),
                26.0,
                29.0,
            );
        }
        if !meta.ident.trim().is_empty() {
            self.text(
                &Spec::new(meta.ident.trim(), theme::FONT_SONGTI, 10.5)
                    .right()
                    .wrap(64.0)
                    .color(Color32::from_rgb(90, 100, 112)),
                184.0,
                23.5,
            );
        }
        self.hline(26.0, 38.0, 158.0, 0.7 * 0.3528, navy);
        let tag = raw_version(meta);
        if !tag.is_empty() {
            let ts = Spec::new(&tag, theme::FONT_RESEARCH_TERMINAL, 10.0)
                .left()
                .wrap(60.0)
                .color(navy);
            let g = self.galley(&ts);
            let w = g.size().x / self.mm(1.0) + 6.0;
            let h = g.size().y / self.mm(1.0) + 3.2;
            self.ui.painter().rect(
                self.rect_mm(26.0, 62.0, w, h),
                0.0,
                Color32::WHITE,
                Stroke::new(self.mm(0.7 * 0.3528), navy),
                egui::StrokeKind::Inside,
            );
            self.ui
                .painter()
                .galley(self.pos(29.0, 62.0 + 1.6), g, navy);
        }
        let (title, scale) = clean_title(input, markdown, self.style);
        let bottom = self.paint(
            &Spec::new(&title, theme::FONT_BIAOSONG, 35.0)
                .left()
                .leading(1.6)
                .wrap(158.0)
                .scale(scale)
                .color(Color32::from_rgb(20, 38, 58))
                .math(),
            26.0,
            80.0,
        );
        let original = meta.original_title.trim();
        if !original.is_empty() {
            self.text(
                &Spec::new(original, theme::FONT_SONGTI, 14.5)
                    .left()
                    .italic()
                    .leading(1.55)
                    .wrap(146.0)
                    .color(Color32::from_rgb(74, 85, 96)),
                26.0,
                bottom + 10.0,
            );
        }
        self.hline(26.0, 188.0, 22.0, 1.6 * 0.3528, navy);
        let mut items: Vec<(&str, String)> = Vec::new();
        let number = meta.file_number.trim();
        if !number.is_empty() {
            items.push(("文件编号", number.to_string()));
        }
        if let Some(version) = cover::version_mark(&meta.version) {
            items.push(("报告版本", version));
        }
        items.push(("编制单位", institution(meta)));
        if let Some(stage) = stage_of(meta) {
            items.push(("项目阶段", STAGE_NAMES[stage.min(3)].to_string()));
        }
        let byline = byline_text(meta);
        if !byline.is_empty() {
            items.push(("课题署名", byline));
        }
        let date = date_text(meta);
        if !date.is_empty() {
            items.push(("完成日期", date));
        }
        for (i, (label, value)) in items.iter().enumerate() {
            let y = 204.0 + i as f32 * 11.0;
            self.hline(
                26.0,
                y,
                158.0,
                0.35 * 0.3528,
                Color32::from_rgb(200, 206, 212),
            );
            self.text(
                &Spec::new(label, theme::FONT_HEITI, 10.5)
                    .left()
                    .color(Color32::from_rgb(74, 85, 96)),
                26.0,
                y + 3.0,
            );
            self.text(
                &Spec::new(value, theme::FONT_SONGTI, 12.5)
                    .left()
                    .wrap(124.0),
                58.0,
                y + 3.0,
            );
        }
        let n = items.len() as f32;
        self.hline(
            26.0,
            204.0 + n * 11.0,
            158.0,
            0.35 * 0.3528,
            Color32::from_rgb(200, 206, 212),
        );
    }

    fn briefing(&self, input: &DraftInput, markdown: &str, chapters: &[String]) {
        let meta = &input.research;
        let red = Color32::from_rgb(181, 61, 48);
        let sec = security_text(meta);
        if !sec.is_empty() {
            self.text(
                &Spec::new(&sec, theme::FONT_HEITI, cover::layout::SECURITY_PT).left(),
                24.0,
                20.0,
            );
        }
        let number = meta.file_number.trim();
        if !number.is_empty() {
            self.text(
                &Spec::new(&format!("编号：{number}"), theme::FONT_FANGSONG, 11.5).right(),
                186.0,
                20.5,
            );
        }
        self.text(
            &Spec::new(&doc_type(meta), theme::FONT_BIAOSONG, 36.0)
                .tracking(0.26)
                .color(red),
            105.0,
            40.0,
        );
        if !meta.ident.trim().is_empty() {
            self.text(
                &Spec::new(meta.ident.trim(), theme::FONT_SONGTI, 14.0).tracking(0.12),
                105.0,
                64.0,
            );
        }
        self.hline(24.0, 79.0, 162.0, 1.2, red);
        self.hline(24.0, 84.5, 162.0, 0.3, red);
        let (title, scale) = clean_title(input, markdown, self.style);
        self.paint(
            &Spec::new(&title, theme::FONT_BIAOSONG, 27.5)
                .leading(1.62)
                .wrap(162.0)
                .scale(scale)
                .math(),
            105.0,
            99.0,
        );
        let byline = byline_text(meta);
        if !byline.is_empty() {
            self.text(&Spec::new(&byline, theme::FONT_KAITI, 15.0), 105.0, 151.0);
        }
        let n = chapters.len().min(5);
        if n > 0 {
            let box_h = 11.0 + n as f32 * 12.0 + 7.0;
            self.ui.painter().rect(
                self.rect_mm(24.0, 176.0, 162.0, box_h),
                0.0,
                Color32::WHITE,
                Stroke::new(self.mm(0.8 * 0.3528), red),
                egui::StrokeKind::Inside,
            );
            // 骑缝标签「本期要目」：白底盖住上边线，纵向跨在 176mm 线上。
            let tag_s = Spec::new("本期要目", theme::FONT_BIAOSONG, 15.0)
                .left()
                .tracking(0.2)
                .color(red);
            let g = self.galley(&tag_s);
            let trail = trail_mm(self.metrics, 15.0, 0.2) / self.mm(1.0);
            let tw = g.size().x / self.mm(1.0) - trail;
            let w = tw + 10.0;
            let h = g.size().y / self.mm(1.0) + 2.0;
            let top = 176.0 - h / 2.0 + 0.4;
            self.bar(105.0 - w / 2.0, top, w, h, Color32::WHITE);
            self.ui
                .painter()
                .galley(self.pos(105.0 - tw / 2.0 - trail / 2.0, top + 1.0), g, red);
            for (i, ch) in chapters.iter().take(n).enumerate() {
                let y = 188.0 + i as f32 * 12.0;
                self.text(
                    &Spec::new(
                        &format!("{:02}", i + 1),
                        theme::FONT_RESEARCH_TERMINAL,
                        10.5,
                    )
                    .left()
                    .color(red),
                    37.0,
                    y,
                );
                self.text(
                    &Spec::new(ch, theme::FONT_SONGTI, 12.8).left().wrap(124.0),
                    47.0,
                    y - 0.4,
                );
                self.dotted_hline(37.0, y + 8.4, 134.0, 0.4, Color32::from_rgb(213, 217, 221));
            }
        }
        self.hline(24.0, 267.0, 162.0, 0.5 * 0.3528, Color32::BLACK);
        self.text(
            &Spec::new(&institution(meta), theme::FONT_HEITI, 12.5)
                .left()
                .wrap(80.0),
            24.0,
            273.0,
        );
        let date = date_text(meta);
        if !date.is_empty() {
            self.text(
                &Spec::new(&date, theme::FONT_SONGTI, 12.5)
                    .right()
                    .wrap(72.0),
                186.0,
                273.0,
            );
        }
    }

    fn archive(&self, input: &DraftInput, markdown: &str) {
        let meta = &input.research;
        let ink = Color32::BLACK;
        self.box_outline(18.0, 18.0, 174.0, 261.0, 1.2 * 0.3528, ink);
        self.box_outline(20.6, 20.6, 168.8, 255.8, 0.4 * 0.3528, ink);
        let sec = security_text(meta);
        if !sec.is_empty() {
            self.text(
                &Spec::new(&sec, theme::FONT_HEITI, cover::layout::SECURITY_PT).left(),
                31.0,
                30.5,
            );
        }
        let number = meta.file_number.trim();
        if !number.is_empty() {
            self.text(
                &Spec::new(&format!("编号：{number}"), theme::FONT_FANGSONG, 12.0).right(),
                179.0,
                31.0,
            );
        }
        // 签条：与 Typst stack(c1, v(7mm), c2, v(8mm), c3, [v(7mm), c4]) 逐项一致。
        let c1_label = doc_type(meta);
        let c1_s = Spec::new(&c1_label, theme::FONT_HEITI, 15.5)
            .left()
            .tracking(0.35)
            .wrap(120.0);
        let c1_g = self.galley(&c1_s);
        let (c3_title, c3_scale) = clean_title(input, markdown, self.style);
        let c3_g = self.galley(
            &Spec::new(&c3_title, theme::FONT_BIAOSONG, 26.0)
                .leading(1.58)
                .wrap(110.0)
                .scale(c3_scale),
        );
        let c4_text = cover::version_mark(&meta.version);
        let c4_g = c4_text
            .as_ref()
            .map(|v| self.galley(&Spec::new(v, theme::FONT_SONGTI, 12.5).wrap(110.0)));
        let unit_mm = self.mm(1.0);
        let h_c1 = c1_g.size().y / unit_mm;
        let line_h = 0.5 * 0.3528;
        let h_c3 = c3_g.size().y / unit_mm;
        let mut inner_h = h_c1 + 7.0 + line_h + 8.0 + h_c3;
        if let Some(g) = &c4_g {
            inner_h += 7.0 + g.size().y / unit_mm;
        }
        let inner_w = 115.6_f32;
        let outer_w = inner_w + 16.0 + 4.8;
        let outer_h = inner_h + 22.0 + 4.8;
        let outer_x = 105.0 - outer_w / 2.0;
        let outer_y = 66.0;
        self.ui.painter().rect(
            self.rect_mm(outer_x, outer_y, outer_w, outer_h),
            0.0,
            Color32::WHITE,
            Stroke::new(self.mm(1.5 * 0.3528), ink),
            egui::StrokeKind::Inside,
        );
        self.box_outline(
            outer_x + 2.4,
            outer_y + 2.4,
            inner_w + 16.0,
            inner_h + 22.0,
            0.5 * 0.3528,
            ink,
        );
        let mut cy = outer_y + 2.4 + 11.0;
        // 居中放置单行或多行 galley（halign 已在 galley 内相对锚点居中）。
        let paint_centered = |g: &Arc<egui::Galley>, _trail: f32, y: f32| {
            self.ui.painter().galley(self.pos(105.0, y), g.clone(), ink);
        };
        paint_centered(&c1_g, trail_mm(self.metrics, 15.5, 0.35), cy);
        cy += h_c1 + 7.0 + line_h / 2.0;
        self.hline(105.0 - 14.0, cy, 28.0, line_h, ink);
        cy += line_h / 2.0 + 8.0;
        paint_centered(&c3_g, 0.0, cy);
        cy += h_c3;
        if let Some(g) = &c4_g {
            cy += 7.0;
            paint_centered(g, 0.0, cy);
        }

        let mut rows: Vec<(&str, String)> = vec![("编制单位", institution(meta))];
        let byline = byline_text(meta);
        if !byline.is_empty() {
            rows.push(("课题署名", byline));
        } else if !meta.ident.trim().is_empty() {
            rows.push(("课题编号", meta.ident.trim().to_string()));
        }
        rows.push(("编制日期", date_text(meta)));
        for (i, (label, value)) in rows.iter().enumerate() {
            let y = 172.0 + i as f32 * 13.0;
            self.text(
                &Spec::new(label, theme::FONT_FANGSONG, 14.0)
                    .right()
                    .wrap(26.0),
                64.0,
                y,
            );
            let vs = Spec::new(value, theme::FONT_SONGTI, 14.5).left().wrap(98.0);
            let vg = self.galley(&vs);
            let vh = vg.size().y / unit_mm;
            let box_top = y - 1.2;
            self.ui
                .painter()
                .galley(self.pos(69.0 + 3.0, box_top), vg, ink);
            self.hline(69.0, box_top + vh + 3.0, 100.0, 0.5 * 0.3528, ink);
        }
        if let Some(stage) = stage_of(meta) {
            self.text(
                &Spec::new("归档阶段", theme::FONT_FANGSONG, 12.5)
                    .right()
                    .wrap(26.0),
                64.0,
                211.5,
            );
            for (i, name) in STAGE_NAMES.iter().enumerate() {
                let x = 69.0 + i as f32 * 26.8;
                let on = i == stage;
                self.ui.painter().rect(
                    self.rect_mm(x, 222.0, 3.2, 3.2),
                    0.0,
                    Color32::WHITE,
                    Stroke::new(self.mm(0.5 * 0.3528), ink),
                    egui::StrokeKind::Inside,
                );
                if on {
                    self.bar(x + 0.8, 222.8, 1.6, 1.6, ink);
                }
                self.text(
                    &Spec::new(name, theme::FONT_HEITI, if on { 10.5 } else { 10.0 })
                        .left()
                        .wrap(22.0)
                        .color(if on {
                            ink
                        } else {
                            Color32::from_rgb(68, 68, 68)
                        }),
                    x + 5.2,
                    221.6,
                );
            }
        }
    }

    fn blueprint(&self, input: &DraftInput, markdown: &str, chapters: &[String]) {
        let meta = &input.research;
        let ink = Color32::from_rgb(22, 36, 46);
        let accent = Color32::from_rgb(181, 61, 48);
        let cyan = Color32::from_rgb(54, 85, 99);
        let panel = Color32::from_rgb(244, 245, 245);
        let rule = Color32::from_rgb(160, 173, 179);
        for (x, y, dx, dy) in [
            (14.0, 14.0, 6.0, 0.0),
            (14.0, 14.0, 0.0, 6.0),
            (190.0, 14.0, 6.0, 0.0),
            (196.0, 14.0, 0.0, 6.0),
            (14.0, 283.0, 6.0, 0.0),
            (14.0, 277.0, 0.0, 6.0),
            (190.0, 283.0, 6.0, 0.0),
            (196.0, 277.0, 0.0, 6.0),
        ] {
            self.ui.painter().line_segment(
                [self.pos(x, y), self.pos(x + dx, y + dy)],
                Stroke::new(self.mm(0.5 * 0.3528), rule),
            );
        }
        self.text(
            &Spec::new("RESEARCH / 研究报告", theme::FONT_RESEARCH_TERMINAL, 9.5)
                .left()
                .color(cyan),
            25.0,
            23.0,
        );
        let sec = security_text(meta);
        if !sec.is_empty() {
            self.text(
                &Spec::new(&sec, theme::FONT_HEITI, cover::layout::SECURITY_PT)
                    .right()
                    .wrap(75.0)
                    .color(accent),
                185.0,
                22.0,
            );
        }
        let number = meta.file_number.trim();
        if !number.is_empty() {
            self.text(
                &Spec::new(&format!("NO. {number}"), theme::FONT_RESEARCH_TERMINAL, 9.0)
                    .right()
                    .wrap(75.0)
                    .color(cyan),
                185.0,
                31.0,
            );
        }
        // 文种徽标 + 右侧课题编号（按徽标实际宽度量出 x，不重叠）。
        let badge = doc_type(meta);
        let bs = Spec::new(&badge, theme::FONT_HEITI, 14.0)
            .left()
            .tracking(0.12)
            .wrap(110.0)
            .color(Color32::WHITE);
        let bg = self.galley(&bs);
        let unit_mm = self.mm(1.0);
        let trail = trail_mm(self.metrics, 14.0, 0.12);
        let bw = bg.size().x / unit_mm - trail / unit_mm + 8.0;
        let bh = bg.size().y / unit_mm + 4.4;
        self.bar(25.0, 44.0, bw, bh, accent);
        self.ui
            .painter()
            .galley(self.pos(29.0, 46.2), bg, Color32::WHITE);
        if !meta.ident.trim().is_empty() {
            self.text(
                &Spec::new(meta.ident.trim(), theme::FONT_RESEARCH_TERMINAL, 10.5)
                    .left()
                    .color(cyan),
                25.0 + bw + 5.0,
                47.2,
            );
        }
        let (title, scale) = clean_title(input, markdown, self.style);
        self.paint(
            &Spec::new(&title, theme::FONT_HEITI, 29.0)
                .left()
                .leading(1.62)
                .wrap(160.0)
                .scale(scale)
                .color(ink)
                .math(),
            25.0,
            71.0,
        );
        self.hline(25.0, 122.0, 28.0, 2.0 * 0.3528, accent);
        self.hline(53.0, 122.0, 132.0, 0.6 * 0.3528, rule);

        let n = chapters.len().min(5);
        let panel_h = if n > 0 { 23.0 + n as f32 * 11.2 } else { 22.0 };
        self.bar(25.0, 130.0, 160.0, panel_h, panel);
        self.bar(25.0, 130.0, 1.8, panel_h, accent);
        self.text(
            &Spec::new("CONTENTS / 研究结构", theme::FONT_RESEARCH_TERMINAL, 9.5)
                .left()
                .color(cyan),
            33.0,
            134.0,
        );
        if n > 0 {
            self.text(
                &Spec::new(&format!("CH.01—{n:02}"), theme::FONT_RESEARCH_TERMINAL, 9.0)
                    .right()
                    .wrap(32.0)
                    .color(cyan),
                177.0,
                134.0,
            );
            for (i, ch) in chapters.iter().take(n).enumerate() {
                let y = 144.0 + i as f32 * 11.2;
                self.ui.painter().rect(
                    self.rect_mm(33.0, y, 7.0, 6.8),
                    0.0,
                    panel,
                    Stroke::new(self.mm(0.7 * 0.3528), accent),
                    egui::StrokeKind::Inside,
                );
                let label = format!("{:02}", i + 1);
                let ns = Spec::new(&label, theme::FONT_RESEARCH_TERMINAL, 9.5)
                    .left()
                    .color(accent);
                let ng = self.galley(&ns);
                let nx = 33.0 + (7.0 - ng.size().x / unit_mm) / 2.0;
                let ny = y + (6.8 - ng.size().y / unit_mm) / 2.0;
                self.ui.painter().galley(self.pos(nx, ny), ng, accent);
                self.text(
                    &Spec::new(ch, theme::FONT_HEITI, 12.0)
                        .left()
                        .wrap(132.0)
                        .color(ink),
                    43.0,
                    y - 0.6,
                );
            }
        }
        if let Some(stage) = stage_of(meta) {
            for (i, name) in STAGE_NAMES.iter().enumerate() {
                let x = 25.0 + i as f32 * 40.6;
                let on = i == stage;
                let (bg_col, fg, sub) = if on {
                    (accent, Color32::WHITE, Color32::from_rgb(255, 227, 223))
                } else {
                    (Color32::WHITE, ink, Color32::from_rgb(138, 152, 159))
                };
                self.ui.painter().rect(
                    self.rect_mm(x, 222.0, 37.4, 19.0),
                    0.0,
                    bg_col,
                    if on {
                        Stroke::NONE
                    } else {
                        Stroke::new(self.mm(0.6 * 0.3528), rule)
                    },
                    egui::StrokeKind::Inside,
                );
                self.text(
                    &Spec::new(
                        &format!("STAGE {:02}", i + 1),
                        theme::FONT_RESEARCH_TERMINAL,
                        8.5,
                    )
                    .left()
                    .color(sub),
                    x + 3.0,
                    224.8,
                );
                self.text(
                    &Spec::new(name, theme::FONT_HEITI, 11.5).left().color(fg),
                    x + 3.0,
                    231.0,
                );
            }
        } else {
            let byline = byline_text(meta);
            if !byline.is_empty() {
                self.text(
                    &Spec::new(&byline, theme::FONT_KAITI, 14.0)
                        .left()
                        .color(ink),
                    25.0,
                    232.0,
                );
            }
        }
        self.hline(25.0, 258.0, 160.0, 1.0 * 0.3528, ink);
        self.text(
            &Spec::new(&institution(meta), theme::FONT_HEITI, 16.5)
                .left()
                .wrap(110.0)
                .color(ink),
            25.0,
            264.0,
        );
        let date = date_text(meta);
        if !date.is_empty() {
            self.text(
                &Spec::new(&date, theme::FONT_SONGTI, 11.5)
                    .left()
                    .color(cyan),
                25.0,
                275.0,
            );
        }
        let rv = raw_version(meta);
        if !rv.is_empty() {
            let ts = Spec::new(&rv, theme::FONT_RESEARCH_TERMINAL, 12.0)
                .left()
                .color(accent);
            let g = self.galley(&ts);
            let w = g.size().x / unit_mm + 8.0;
            let h = g.size().y / unit_mm + 4.4;
            self.ui.painter().rect(
                self.rect_mm(185.0 - w, 266.0, w, h),
                0.0,
                Color32::WHITE,
                Stroke::new(self.mm(1.0 * 0.3528), accent),
                egui::StrokeKind::Inside,
            );
            self.ui
                .painter()
                .galley(self.pos(185.0 - w + 4.0, 266.0 + 2.2), g, accent);
        }
    }
}

fn stage_of(meta: &ResearchMetadata) -> Option<usize> {
    cover::Family::of(&meta.file_type).stage()
}

fn doc_type(meta: &ResearchMetadata) -> String {
    let s = meta.file_type.trim();
    if s.is_empty() {
        "研究报告".to_string()
    } else {
        s.to_string()
    }
}

fn security_text(meta: &ResearchMetadata) -> String {
    let level = cover::security_label(&meta.security);
    if level.is_empty() {
        return String::new();
    }
    let years = meta.security_years.trim();
    if years.is_empty() {
        level.to_string()
    } else {
        format!("{level}★{years}")
    }
}

fn institution(meta: &ResearchMetadata) -> String {
    let s = meta.institution.trim();
    if s.is_empty() {
        "【待核实：撰写单位】".to_string()
    } else {
        s.to_string()
    }
}

fn byline_text(meta: &ResearchMetadata) -> String {
    meta.byline
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("\u{3000}")
}

fn date_text(meta: &ResearchMetadata) -> String {
    if meta.date.trim().is_empty() {
        String::new()
    } else {
        cover::chinese_date(&meta.date)
    }
}

fn raw_version(meta: &ResearchMetadata) -> String {
    let v = meta.version.trim();
    let trimmed = v
        .trim_start_matches(['（', '('])
        .trim_end_matches(['）', ')']);
    trimmed.trim().to_string()
}

fn clean_title(input: &DraftInput, markdown: &str, style: ResearchCoverStyle) -> (String, f32) {
    let raw = export::research::cover_title(input, markdown)
        .unwrap_or_else(|| "【待核实：文件名称】".into());
    let clean = export::strip_redline(&crate::document::visible_inline_text(&raw));
    let layout = export::title::research_cover_title_layout(style, &clean);
    (layout.lines.join("\n"), layout.scale_percent as f32 / 100.0)
}
