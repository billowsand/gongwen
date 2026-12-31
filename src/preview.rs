//! 公文版式预览：把审校区的 Markdown 连同表单锁定的行文要素，按导出后的样子画出来。
//!
//! 各版式部件已拆分到 `preview/` 子模块（排版基础、红头、文尾、红头呈批件、
//! 正文渲染、纸面行号），根文件保留版式常量、`Metrics` / `PreviewScale` 与测试。

use crate::models::LeaderReading;
use crate::theme;
use eframe::egui;
use eframe::egui::FontId;
use std::cell::RefCell;
use std::ops::Range;

mod cull;
mod cursor;
mod fit;
mod freeze;
mod gutter;
mod header;
mod layout;
pub(crate) mod marks;
mod math_flow;
mod math_render;
pub(crate) mod memo;
mod minutes;
mod paper;
pub(crate) mod pdf_figure;
mod phone_record;
mod red;
mod render;
mod research;
mod research_anchor;
mod research_quote;
mod research_terminal;
mod tail;

pub(crate) use freeze::{ScaleFreeze, show_frozen};
pub(crate) use gutter::Gutter;
pub(crate) use header::{document_number, header_block, header_unit, is_joint_mode_one};
#[cfg(test)]
pub(crate) use layout::append_inline_with_bold_ranges;
pub(crate) use layout::{
    ClickableSourceSegment, aligned_block, append_numbered_inline, body_block, clickable,
    clickable_body_block, clickable_justified_job, draw_justified_with_bold, first_ink,
    heading_family, hovered_source, indent, is_renderable_paragraph, job, justified_rows, layout,
    line_block, line_galley, numbered_body_block, place, preview_correction,
    preview_correction_cached, row_tint_offset, scroll_preview_to_rect, set_preview_correction,
    set_text_cursor, set_text_selection, sheet, single_line, stacked, table_block, text_format,
};
pub(crate) use red::{BodyRun, red_approval_print_preview};
#[cfg(feature = "ai-workbench")]
pub(crate) use render::wiki_figure;
pub(crate) use render::{clickable_content_block, official_preview, paragraph_source_segments};
pub(crate) use research::outline_for as research_outline_for;
pub(crate) use research::{LabelKind, LabelTarget, label_targets as research_label_targets};
pub(crate) use research_anchor::{AnchorRefusal, suggest as suggest_research_anchor};

/// 研究报告正文引过的文献（序号、处数），正文与文献库没动就复用上一次的结果。
/// 起草页的文献引用下拉与 `[@key]` 悬停卡每帧都可能要，长稿解析一遍要一两毫秒。
/// `bib` 是 `.bib` 内容：叙述式 `@key` 只有键在库里才算引用。
pub(crate) fn research_citations(
    ctx: &egui::Context,
    markdown: &str,
    bib: &str,
) -> std::sync::Arc<Vec<crate::export::crossref::CitedKey>> {
    let bib_hash = crate::export::bibliography::content_hash(bib);
    research_citations_hashed(ctx, markdown, bib, bib_hash)
}

/// 调用方已经从同一个文献库取到内容哈希时复用，避免为缓存键再哈希整份 `.bib`。
pub(crate) fn research_citations_hashed(
    ctx: &egui::Context,
    markdown: &str,
    bib: &str,
    bib_hash: u64,
) -> std::sync::Arc<Vec<crate::export::crossref::CitedKey>> {
    memo::memo(
        ctx,
        "research-citations",
        memo::key((markdown, bib_hash)),
        || research::citations(markdown, bib),
    )
}
pub(crate) use tail::{addressee_block, footer_record, signature_block, signature_date};
// test-only names（根文件的测试模块使用）
#[cfg(test)]
pub(crate) use header::security_text;
#[cfg(test)]
pub(crate) use layout::append_inline;
#[cfg(test)]
pub(crate) use red::{fitting_closing_gap_lines, red_build_print_layout};
#[cfg(test)]
pub(crate) use render::content_block;
#[cfg(test)]
pub(crate) use tail::{signature_seal_mark, signature_unit};

/// Word 的“磅”换算成 egui 的逻辑像素（96dpi）。
const PT: f32 = 96.0 / 72.0;

// 与 export::docx 的常量对应（那边是半磅，这里是磅）。
// 三号 16pt：服从 PDF（gongwen.typ body-size = 16pt）与 Word（BODY_SIZE = 32 半磅），
// 不再沿用旧 TeX \zihao{3} 的 15.75bp。
const BODY_PT: f32 = 16.0;
const TITLE_PT: f32 = 22.0; // 二号
const TABLE_PT: f32 = 14.0; // 四号
pub(crate) const PAREN_PT: f32 = 14.0; // 行内括号内容，楷体四号
// 固定行距：PDF 的 pitch 为 28.98 TeX pt（折合约 28.87bp），与 Word 577 缇（28.85bp）同源。
const BODY_LINE_PT: f32 = 28.98 * 72.0 / 72.27;
const LINE_PT: f32 = BODY_LINE_PT;
const TABLE_LINE_PT: f32 = 21.0; // 表格内行距（420 缇）
const INDENT_CHARS: f32 = 2.0; // 首行缩进 2 字

// 抬头与版记的参数取自 gonghan-gwa.cls。
/// 毫米换算成磅。
const MM: f32 = 72.0 / 25.4;
const HEADER_PT: f32 = 29.0; // 红头字号 \HeaderFontSize
const HEADER_RULE_MM: f32 = 0.53; // 红色反线粗细
const HEADER_RULE_GAP_MM: f32 = 4.0; // 红头与反线之间
const HEADER_NUMBER_GAP_MM: f32 = 3.0; // 反线与份号/文号字顶之间
const HEADER_MAX_GAP_EM: f32 = 1.0; // 红头最大字距 \HeaderMaxGap
const RECORD_PT: f32 = 14.0; // 版记四号
/// 联系电话列宽：标签 5em + 11 位半角数字 5.5em + 0.5em 余量。
const RECORD_PHONE_COLUMN_EM: f32 = 11.0;
const CLOSING_GAP_LINES: usize = 3; // 正文、附件概要或“此页无正文”与落款之间通常空 3 行
const RECORD_GAP_MM: f32 = 10.0; // 落款与版记之间 \SignatureRecordGap
const SIGNATURE_WIDTH_MM: f32 = 110.0; // 落款块宽 11cm
const JOINT_COLUMN_MM: f32 = 72.0; // 联合发文落款每列宽
const JOINT_ROW_GAP_MM: f32 = 45.0; // 联合发文落款行间公章空档
const JOINT_DATE_GAP_MM: f32 = 6.0; // 联合发文落款与成文日期之间
const WHITE_PAPER_BLANK_LINES: f32 = 10.0; // 白头件密级后空 10 行
/// 预览版留白占位：规格 §3.3 统一 1em 宽。
pub(crate) use crate::export::element_display::PREVIEW_PLACEHOLDER;

// A4 版心：页宽 210mm，左边距 1587 缇、右边距 1474 缇。
const PAGE_PT: f32 = 595.28;
const PAGE_HEIGHT_PT: f32 = 841.89;
const MARGIN_LEFT_PT: f32 = 79.35;
const MARGIN_RIGHT_PT: f32 = 73.70;
const MARGIN_TOP_PT: f32 = 52.0;
// 横页（普通公文的横页选项）：横向 A4，版心 225mm，左侧订口 37mm，与导出一致。
// 预览是一整张连续的纸，上下留白沿用竖页的 52pt。
const LANDSCAPE_PAGE_PT: f32 = PAGE_HEIGHT_PT;
const LANDSCAPE_PAGE_HEIGHT_PT: f32 = PAGE_PT;
const LANDSCAPE_MARGIN_LEFT_MM: f32 = 37.0;
const LANDSCAPE_CONTENT_MM: f32 = 225.0;
// 附件自动横页（模板 `page(flipped: true, …)`，单面 / 奇数页）：A4 横放，
// 版心是竖页版心转过来（225mm × 156mm），左边距 297 − 37 − 225 = 35mm，
// 上边距取竖页订口 28mm。与「整份横排」是两套几何，不能混用。
const ATTACH_LANDSCAPE_MARGIN_LEFT_MM: f32 = 35.0;
const ATTACH_LANDSCAPE_MARGIN_TOP_MM: f32 = 28.0;
/// 预览里横页附件的压缩系数：横纸等比缩到与竖页同宽（210/297），整篇预览
/// 共用一个缩放级别。只影响预览显示，导出的 PDF 仍是正常尺寸的横页。
const ATTACH_LANDSCAPE_FIT: f32 = PAGE_PT / LANDSCAPE_PAGE_PT;

// 研究报告版心取自 mdx 的 md2tex.cls：
// `\geometry{a4paper, left=28mm, top=37mm, width=156mm, height=225mm}`。
// 正文 `\@setfontsize\normalsize{14bp}{24pt}`，章标题二号居中。
const RESEARCH_MARGIN_LEFT_MM: f32 = 28.0;
const RESEARCH_MARGIN_TOP_MM: f32 = 37.0;
const RESEARCH_CONTENT_MM: f32 = 156.0;
const RESEARCH_BODY_PT: f32 = 14.0;
const RESEARCH_LINE_PT: f32 = 24.0;
// 章标题是小二，不是二号：`md2tex.cls` 的 `chapter/format` 与摘要的
// `\chapter*` 都写死 `\zihao{-2}`（18bp）。封面的文件类型才是 `\zihao{2}`，
// 所以两者各占一个常量，不再共用。
const RESEARCH_CHAPTER_PT: f32 = 18.0; // 章标题，小二
const RESEARCH_PART_PT: f32 = 24.0; // 部分标题，小一
const RESEARCH_CAPTION_PT: f32 = 12.0; // 图表题注，小四
// 表格正文：`md2tex.cls` 给 longtblr 的 `\fontsize{12bp}{18pt}\selectfont\song`，
// 表头黑体；与公文表格的仿宋四号、21 磅行距不是一套。
const RESEARCH_TABLE_PT: f32 = 12.0;
const RESEARCH_TABLE_LINE_PT: f32 = 18.0;
/// 研究报告的公文格式正文：与 PDF 模板的三号、28.98 TeX pt 行距一致，
/// 页面几何仍沿用研究报告版心。
const RESEARCH_OFFICIAL_BODY_PT: f32 = 16.0;
const RESEARCH_OFFICIAL_LINE_PT: f32 = BODY_LINE_PT;

/// 缩放后的版式尺寸，单位都是 egui 逻辑像素。
pub(crate) struct Metrics {
    scale: f32,
    /// 窗格里真正看得见的宽度，用来把纸张居中。
    viewport: f32,
    page: f32,
    page_height: f32,
    /// 横页：纸张横放、版心 225mm。标题断行按横向版心宽算。
    landscape: bool,
    content: f32,
    margin_left: f32,
    margin_top: f32,
    line: f32,
    /// 正文字面与字号。公文是仿宋三号，研究报告是宋体（方正书宋）14bp。
    /// 放进 `Metrics` 而不是在每个部件里写死，是为了让段落、表格、列表这些
    /// 共用的块渲染自动跟着版式走，不必为研究报告各复制一份。
    body_family: &'static str,
    body_pt: f32,
    /// 正文行内完整括号的楷体字号：比正文小一号（常规四号、领导阅件三号）。
    /// 研究报告（普通模板与公文格式）沿用研究报告规则，见各构造函数。
    paren_pt: f32,
    dedicated_bold: bool,
    /// 领导阅件勾了加粗：正文段落（含列表、对齐行、附件说明）整段合成加粗，
    /// 行内加粗不再另换字面；层级标题不受影响。
    all_bold: bool,
    /// 表格正文的字面、字号与格内行距（表头一律黑体，加粗跟随设置）。
    table_family: &'static str,
    /// 表头字面：公文黑体；研究报告黑体字形配 Termes Regular。
    table_header_family: &'static str,
    table_pt: f32,
    table_line_pt: f32,
    /// 行内 `$...$` 排成公式（研究报告），否则照源码印（公文不支持公式）。
    math: bool,
    /// 研究报告的字体：版面代码写的公文族名经 [`theme::research_family`] 换成
    /// 西文数字为 Termes 的研究报告字体族。
    research_fonts: bool,
    terminal: bool,
    /// 研究报告的“公文格式”：正文用普通公文字体、字号与标题层级。
    official: bool,
    /// 会议纪要正文段里的「一是……」排三号楷体（判定见 `export::minutes`）。
    enumeration_kai: bool,
    /// 本帧纸面上每一条「改得动的行」的位置，画完纸再统一标到页边。
    /// 版面是一路画下来的，行的位置只有画到那一步才知道，所以这里用内部可变性：
    /// 各版式部件拿到的都是 `&Metrics`，为了记一行而把整条链路改成 `&mut` 不值得。
    gutter: RefCell<Gutter>,
    /// 按行高亮的块（`layout::clickable_rows`）画字时顺手记下的每行底色矩形；
    /// 不在这种块里时为 `None`，各部件的记录调用直接落空。
    tints: RefCell<Option<Vec<egui::Rect>>>,
}

/// 本帧应该显示的缩放倍率：`zoom` 为 None 时按可用宽度自适应，否则按给定倍率。
/// `available` 必须是调用方在进入滚动区之前量好的宽度：滚动方向上的
/// `available_width()` 是无穷大，拿进去算会把整页放大到上限。`landscape` 时按
/// 横放的纸宽自适应。
///
/// 单独抽出来是因为调用方要先算出"该显示多大"，才能决定这一帧是重排版面
/// 还是沿用上一次的版面再做一次层变换（见 `draft_page::markdown_render`）。
pub fn fit_scale(available: f32, zoom: Option<f32>, landscape: bool) -> f32 {
    let page = if landscape {
        LANDSCAPE_PAGE_PT
    } else {
        PAGE_PT
    };
    match zoom {
        Some(zoom) => zoom,
        // 留出滚动条与外边距，再夹到一个仍然读得清的区间。
        None => ((available - 24.0) / (page * PT)).clamp(0.3, 1.6),
    }
}

/// 本帧的缩放决定。
#[derive(Clone, Copy, Debug, Default)]
pub struct PreviewScale {
    /// 排版倍率；None 表示按可视宽度自适应。
    pub zoom: Option<f32>,
    /// 用来把纸张横向居中的可视宽度。None 表示自己去量 `ui.clip_rect()`。
    ///
    /// 拖动分隔条时调用方会把裁剪矩形按层变换的逆变换预补偿一遍，量出来的宽度
    /// 不是真实窗格宽度；而纸张的左边沿是从布局游标铺开的，游标并不受裁剪矩形
    /// 影响。两者口径不一致，纸张就会偏离中线，所以那种情况下必须由调用方把真
    /// 实宽度递进来。
    pub viewport: Option<f32>,
}

impl PreviewScale {
    /// 常规情形：自己量宽度，按给定倍率（或自适应）排版。
    #[cfg(any(feature = "ai-workbench", test))]
    pub fn zoom(zoom: Option<f32>) -> Self {
        Self {
            zoom,
            viewport: None,
        }
    }
}

impl Metrics {
    fn new(available: f32, zoom: Option<f32>) -> Self {
        Self::official(available, zoom, false)
    }

    /// 公文版心；`landscape` 时纸张横放、版心 225mm（普通公文的横页选项）。
    fn official(available: f32, zoom: Option<f32>, landscape: bool) -> Self {
        let scale = fit_scale(available, zoom, landscape);
        let (page, page_height, content, margin_left) = if landscape {
            (
                LANDSCAPE_PAGE_PT,
                LANDSCAPE_PAGE_HEIGHT_PT,
                LANDSCAPE_CONTENT_MM * MM,
                LANDSCAPE_MARGIN_LEFT_MM * MM,
            )
        } else {
            (
                PAGE_PT,
                PAGE_HEIGHT_PT,
                PAGE_PT - MARGIN_LEFT_PT - MARGIN_RIGHT_PT,
                MARGIN_LEFT_PT,
            )
        };
        Self {
            scale,
            viewport: available,
            page: page * PT * scale,
            page_height: page_height * PT * scale,
            landscape,
            content: content * PT * scale,
            margin_left: margin_left * PT * scale,
            margin_top: MARGIN_TOP_PT * PT * scale,
            line: LINE_PT * PT * scale,
            body_family: theme::FONT_FANGSONG,
            body_pt: BODY_PT,
            paren_pt: PAREN_PT,
            dedicated_bold: false,
            all_bold: false,
            table_family: theme::FONT_FANGSONG,
            table_header_family: theme::FONT_HEITI,
            table_pt: TABLE_PT,
            table_line_pt: TABLE_LINE_PT,
            math: false,
            research_fonts: false,
            enumeration_kai: false,
            terminal: false,
            official: false,
            gutter: RefCell::default(),
            tints: RefCell::default(),
        }
    }
}

/// 纸面几何的暂存：[`Metrics::enter_attachment_landscape`] 切走几何之前的样子，
/// 画完横向附件纸交给 [`Metrics::leave_attachment_landscape`] 还原。
/// 只含纸面几何与缩放，不含字面、号栏这些整篇共享的状态。
pub(crate) struct SheetGeometry {
    page: f32,
    page_height: f32,
    content: f32,
    margin_left: f32,
    margin_top: f32,
    scale: f32,
}

impl Metrics {
    /// 把纸面几何切成「附件自动横页」（横向 A4、225mm 版心），返回切之前的几何。
    /// 横页纸按 `PAGE_PT / LANDSCAPE_PAGE_PT`（210/297）等比压缩到与竖页同宽：
    /// 整篇预览共用一个缩放级别，横纸只是更矮，不会出现比视口还宽的纸；版心、
    /// 字号、列宽一起缩，纸上每个元素的相对位置与导出的 PDF 完全一致
    /// （PDF 本身走正常横页路线，不加这个压缩）。
    /// `landscape` 标志仍表示「整份横排」——附件标题的断行宽度导出走竖版心判定
    /// （`body::main_title(text, landscape_document)`），这里照抄，标题行宽才与
    /// 导出的 PDF 一致。调用方画完必须配对 `leave_attachment_landscape`。
    pub(crate) fn enter_attachment_landscape(&mut self) -> SheetGeometry {
        let saved = SheetGeometry {
            page: self.page,
            page_height: self.page_height,
            content: self.content,
            margin_left: self.margin_left,
            margin_top: self.margin_top,
            scale: self.scale,
        };
        self.scale *= ATTACH_LANDSCAPE_FIT;
        self.page = LANDSCAPE_PAGE_PT * PT * self.scale;
        self.page_height = LANDSCAPE_PAGE_HEIGHT_PT * PT * self.scale;
        self.content = LANDSCAPE_CONTENT_MM * MM * PT * self.scale;
        self.margin_left = ATTACH_LANDSCAPE_MARGIN_LEFT_MM * MM * PT * self.scale;
        self.margin_top = ATTACH_LANDSCAPE_MARGIN_TOP_MM * MM * PT * self.scale;
        saved
    }

    /// 还原 [`Metrics::enter_attachment_landscape`] 切走的纸面几何与缩放。
    pub(crate) fn leave_attachment_landscape(&mut self, saved: SheetGeometry) {
        self.page = saved.page;
        self.page_height = saved.page_height;
        self.content = saved.content;
        self.margin_left = saved.margin_left;
        self.margin_top = saved.margin_top;
        self.scale = saved.scale;
    }

    /// 研究报告的版心与公文完全不同：页边距、版心宽度、字号和行距都取自
    /// `md2tex.cls`，所以单独构造一份，而不是在公文版心上打补丁。
    fn research(available: f32, zoom: Option<f32>) -> Self {
        let scale = fit_scale(available, zoom, false);
        Self {
            scale,
            viewport: available,
            page: PAGE_PT * PT * scale,
            page_height: PAGE_HEIGHT_PT * PT * scale,
            landscape: false,
            content: RESEARCH_CONTENT_MM * MM * PT * scale,
            margin_left: RESEARCH_MARGIN_LEFT_MM * MM * PT * scale,
            margin_top: RESEARCH_MARGIN_TOP_MM * MM * PT * scale,
            line: RESEARCH_LINE_PT * PT * scale,
            // 宋体族：随包的方正书宋配 Termes（经 research_fonts 换族），与编译出的
            // PDF 同字面。
            body_family: theme::FONT_SONGTI,
            body_pt: RESEARCH_BODY_PT,
            // 普通研究模板：括号楷体与正文同字号，不缩小。
            paren_pt: RESEARCH_BODY_PT,
            dedicated_bold: false,
            all_bold: false,
            table_family: theme::FONT_SONGTI,
            table_header_family: theme::FONT_RESEARCH_HEI_PLAIN,
            table_pt: RESEARCH_TABLE_PT,
            table_line_pt: RESEARCH_TABLE_LINE_PT,
            math: true,
            research_fonts: true,
            enumeration_kai: false,
            terminal: false,
            official: false,
            gutter: RefCell::default(),
            tints: RefCell::default(),
        }
    }

    /// 研究报告的公文格式预览：保留研究报告的纸张几何、页边距与封面，
    /// 正文换成普通公文的仿宋三号、固定行距与四号表格，并保留公式排版。
    fn research_official(available: f32, zoom: Option<f32>) -> Self {
        let mut metrics = Self::research(available, zoom);
        metrics.body_family = theme::FONT_FANGSONG;
        metrics.body_pt = RESEARCH_OFFICIAL_BODY_PT;
        // 公文格式的研究报告与公文版式一致：行内括号四号。
        metrics.paren_pt = PAREN_PT;
        metrics.line = metrics.pt(RESEARCH_OFFICIAL_LINE_PT);
        metrics.table_family = theme::FONT_FANGSONG;
        metrics.table_header_family = theme::FONT_HEITI;
        metrics.table_pt = 14.0;
        metrics.table_line_pt = 21.0;
        metrics.research_fonts = false;
        metrics.math = true;
        metrics.official = true;
        metrics
    }

    /// 开着行号排版：版面照旧，只是每画一条来自源码的行就记一笔。
    fn with_line_numbers(self, on: bool) -> Self {
        self.gutter.borrow_mut().enable(on);
        self
    }

    fn with_enumeration_kai(mut self, on: bool) -> Self {
        self.enumeration_kai = on;
        self
    }

    fn with_bold_style(mut self, ctx: &egui::Context) -> Self {
        self.dedicated_bold = theme::preview_uses_dedicated_bold(ctx);
        self
    }

    /// 领导阅件（普通公文的大字版）：正文与层级标题小二、正文宋体、行距 31.85 磅，
    /// 与导出的 PDF / Word 一致；主标题、表格、密级不变。
    fn with_leader_reading(mut self, leader: Option<LeaderReading>) -> Self {
        if let Some(leader) = leader {
            self.line = self.pt(LeaderReading::LINE_PT);
            self.body_family = theme::FONT_SONGTI;
            self.body_pt = LeaderReading::BODY_PT;
            self.paren_pt = LeaderReading::PAREN_PT;
            self.all_bold = leader.bold;
        }
        self
    }

    /// 进入一个来自源码的块：这期间记下的行都算在这段源码名下。画完要还原成
    /// `None`，否则紧跟其后的落款、版记会顶着上一块的范围被编号。
    fn enter_source(&self, source: Option<Range<usize>>) {
        self.gutter.borrow_mut().set_source(source);
    }

    /// 开始收集行底色：之后画出的每一行文字都把自己的底色矩形交上来。
    fn begin_tints(&self) {
        *self.tints.borrow_mut() = Some(Vec::new());
    }

    /// 结束收集，取走这期间记下的行底色。
    fn take_tints(&self) -> Vec<egui::Rect> {
        self.tints.borrow_mut().take().unwrap_or_default()
    }

    /// 记下一行文字的底色矩形；没在收集时什么也不做。
    fn push_tint(&self, rect: egui::Rect) {
        if let Some(tints) = self.tints.borrow_mut().as_mut()
            && rect.is_finite()
            && rect.is_positive()
        {
            tints.push(rect);
        }
    }

    /// 记下纸面上的一行。`baseline` 是这一行文字的基线，号码照它对齐；
    /// `source` 给 `None` 时沿用当前块的源码范围。
    fn mark_row(&self, rect: egui::Rect, baseline: f32, source: Option<Range<usize>>) {
        self.gutter.borrow_mut().push(rect, baseline, source);
    }

    /// 同 [`Metrics::mark_row`]，但标明排版时精确对位过光标：`caret` 为真时
    /// 这一行的行号牌子随光标点亮，不再按块级源码范围与整条锚线重叠判断——
    /// 长段折行时只有光标所在那一行亮。见 [`gutter::Gutter::push_precise`]。
    fn mark_precise_row(
        &self,
        rect: egui::Rect,
        baseline: f32,
        source: Option<Range<usize>>,
        caret: bool,
    ) {
        self.gutter
            .borrow_mut()
            .push_precise(rect, baseline, source, caret);
    }

    /// 记下纸面上的一行，但只在正在画来自源码的块时才记。抬头、主送、落款
    /// 共用的那些部件走这条路，表单要素因此不会拿到行号。
    fn mark_sourced_row(&self, rect: egui::Rect, baseline: f32) {
        self.gutter.borrow_mut().push_sourced(rect, baseline);
    }

    /// 又铺开一张纸：号栏按纸分段。
    fn next_page(&self) {
        self.gutter.borrow_mut().next_page();
    }

    /// 号栏里已记下的行数（见 [`gutter::Gutter::capture`]）。
    fn gutter_mark(&self) -> usize {
        self.gutter.borrow().mark()
    }

    /// 取出第 `from` 行之后记下的行，换算成相对块位置的坐标。
    fn gutter_capture(
        &self,
        from: usize,
        origin: egui::Pos2,
        base: usize,
    ) -> Vec<gutter::CachedRow> {
        self.gutter.borrow().capture(from, origin, base)
    }

    /// 把跳过排版的块记下的行补回号栏。
    fn gutter_replay(&self, rows: &[gutter::CachedRow], origin: egui::Pos2, base: usize) {
        self.gutter.borrow_mut().replay(rows, origin, base);
    }

    fn line_numbers_on(&self) -> bool {
        self.gutter.borrow().is_on()
    }

    /// 取走本帧记下的全部行，交给页边去画。
    fn take_gutter_rows(&self) -> Vec<gutter::GutterRow> {
        self.gutter.borrow_mut().take_rows()
    }

    fn pt(&self, size: f32) -> f32 {
        size * PT * self.scale
    }

    fn mm(&self, size: f32) -> f32 {
        self.pt(size * MM)
    }

    fn font(&self, family: &str, size: f32) -> FontId {
        let family = if self.terminal {
            theme::FONT_RESEARCH_TERMINAL
        } else if self.research_fonts {
            theme::research_family(family)
        } else {
            family
        };
        FontId::new(self.pt(size), theme::official_family(family))
    }

    /// 本版式的正文字面。段落、表格、列表都用它，改版式只需改构造函数。
    fn body_font(&self) -> FontId {
        self.font(self.body_family, self.body_pt)
    }

    /// 正文各级标题的字面：2 级黑体、3 级楷体，其余随正文字面；字号随正文。
    fn heading_font(&self, level: u8) -> FontId {
        let family = match level {
            2 | 3 => layout::heading_family(level),
            _ => self.body_family,
        };
        self.font(family, self.body_pt)
    }

    /// 整段合成加粗时，一段文字（`chars` 个字）要叠绘的范围；否则沿用行内加粗。
    fn paragraph_bold(&self, chars: usize, inline: Vec<Range<usize>>) -> Vec<Range<usize>> {
        if self.all_bold {
            std::iter::once(0..chars).collect()
        } else {
            inline
        }
    }

    /// 正文里的加粗：专用模式换字面，合成模式沿用正文字面（整段加粗时也沿用）。
    fn body_bold_font(&self) -> FontId {
        if self.dedicated_bold && !self.all_bold {
            self.font(theme::FONT_BOLD, self.body_pt)
        } else {
            self.body_font()
        }
    }
}

// ── 行文要素：抬头、主送、落款、版记 ────────────────────────────────────────
// 版式对齐 gonghan-gwa.cls：函稿/电话通知走 \DocumentHeader，白头件走
// \WhitePaperHeader，会议议程走 \MeetingAgendaHeader，普通公文走 \PlainDocumentHeader。

#[cfg(test)]
mod render_matrix_tests;

#[cfg(test)]
mod tests {
    use super::layout::{is_no_line_end, is_no_line_start};
    use super::*;
    use crate::export;
    use crate::export::MarkdownBlock;
    use crate::models::{
        DraftInput, JointIssuanceMode, LetterVersion, TemplateKind, TemplateProfile,
        VocabularyEntry,
    };
    use crate::units::UnitDisplay;
    use eframe::egui;
    use eframe::egui::Align;

    #[test]
    fn markdown_bold_preview_follows_the_configured_style() {
        let ctx = egui::Context::default();
        let mut fonts = crate::models::FontConfig::default();
        for dedicated in [false, true] {
            fonts.bold_style = if dedicated {
                crate::models::BoldStyle::DedicatedFont
            } else {
                crate::models::BoldStyle::Synthetic
            };
            theme::configure_fonts(&ctx, &fonts);
            let metrics = Metrics::new(1000.0, Some(1.0)).with_bold_style(&ctx);
            let normal = metrics.body_font();
            let mut job = job(metrics.content);
            let ranges =
                append_inline_with_bold_ranges(&mut job, &metrics, "普通**重点**末尾", &normal);
            let bold = job
                .sections
                .iter()
                .find(|section| {
                    job.text[section.byte_range.start.0..section.byte_range.end.0].contains("重点")
                })
                .unwrap();
            if dedicated {
                assert!(ranges.is_empty());
                assert_eq!(bold.format.font_id, metrics.font(theme::FONT_BOLD, BODY_PT));
            } else {
                assert_eq!(ranges, vec![2..4]);
                assert_eq!(bold.format.font_id, normal);
            }
        }
    }

    #[test]
    fn leader_reading_preview_enlarges_body_and_bolds_whole_paragraphs() {
        let plain = Metrics::new(1000.0, Some(1.0));
        let leader = Metrics::new(1000.0, Some(1.0))
            .with_leader_reading(Some(LeaderReading { bold: false }));
        assert_eq!(leader.body_font(), leader.font(theme::FONT_SONGTI, 18.0));
        assert!((leader.line - leader.pt(31.85)).abs() < 1e-3);
        assert!(leader.line > plain.line);
        // 4 级标题随正文换宋体，2 级仍是黑体；字号都随正文。
        assert_eq!(leader.heading_font(4), leader.body_font());
        assert_eq!(leader.heading_font(2), leader.font(theme::FONT_HEITI, 18.0));
        assert_eq!(
            plain.heading_font(4),
            plain.font(theme::FONT_FANGSONG, BODY_PT)
        );
        // 表格不跟着变。
        assert_eq!(leader.table_family, theme::FONT_FANGSONG);
        assert_eq!(leader.table_pt, TABLE_PT);
        let inline = || std::iter::once(2..4).collect::<Vec<_>>();
        assert_eq!(leader.paragraph_bold(6, inline()), inline());

        let bold =
            Metrics::new(1000.0, Some(1.0)).with_leader_reading(Some(LeaderReading { bold: true }));
        assert_eq!(
            bold.paragraph_bold(6, inline()),
            std::iter::once(0..6).collect::<Vec<_>>()
        );
        assert_eq!(bold.body_bold_font(), bold.body_font());
        assert_eq!(
            plain.paragraph_bold(6, Vec::new()),
            Vec::<Range<usize>>::new()
        );
    }

    /// 一份两级单位的词库：厅下面挂一个处，处有简称。
    fn vocabulary() -> Vec<VocabularyEntry> {
        vec![
            VocabularyEntry {
                code: "00".into(),
                canonical: "星海省教育厅".into(),
                abbr: "省教育厅".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "0001".into(),
                canonical: "星海省教育厅教师工作处".into(),
                parent: "00".into(),
                abbr: "教师处".into(),
                ..Default::default()
            },
        ]
    }

    fn draft(kind: TemplateKind) -> DraftInput {
        DraftInput {
            kind,
            date: "2026年8月7日".into(),
            profile: TemplateProfile {
                kind,
                issuing_unit: "星海省教育厅".into(),
                department_code: "星教函".into(),
                document_number: "12".into(),
                security_level: "秘密".into(),
                security_period: "10年".into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn security_line_carries_level_period_and_special_handling() {
        let mut input = draft(TemplateKind::OfficialLetter);
        assert_eq!(security_text(&input).as_deref(), Some("秘密★10年"));

        input.profile.special_handling = true;
        assert_eq!(
            security_text(&input).as_deref(),
            Some("秘密★10年\u{2003}指人专办")
        );

        // 普通公文不标“指人专办”，与 export::latex::security_commands 一致。
        input.kind = TemplateKind::PlainDocument;
        assert_eq!(security_text(&input).as_deref(), Some("秘密★10年"));

        // “内部”件没有保密期限，只印密级二字、不出“★”。
        input.profile.security_level = "内部".into();
        input.profile.security_period.clear();
        assert_eq!(security_text(&input).as_deref(), Some("内部"));

        input.profile.security_level.clear();
        assert_eq!(security_text(&input), None);
    }

    #[test]
    fn document_number_blanks_the_serial_in_preview_version() {
        let mut input = draft(TemplateKind::OfficialLetter);
        assert_eq!(document_number(&input), "星教函〔2026〕12 号");

        input.profile.letter_version = LetterVersion::Preview;
        assert_eq!(document_number(&input), "星教函〔2026〕\u{2003} 号");
    }

    #[test]
    fn signature_date_blanks_the_day_in_preview_version() {
        let mut input = draft(TemplateKind::OfficialLetter);
        assert_eq!(signature_date(&input), "2026年8月7日");

        input.profile.letter_version = LetterVersion::Preview;
        assert_eq!(signature_date(&input), "2026年8月\u{2003}日");
    }

    #[test]
    fn signature_unit_follows_the_rule_of_each_template() {
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);

        // 公函落款用全称；落款单位留空时回落发文单位。
        let mut input = draft(TemplateKind::OfficialLetter);
        assert_eq!(signature_unit(&input, &display), "星海省教育厅");
        input.profile.signing_unit = "星海省教育厅教师工作处".into();
        assert_eq!(signature_unit(&input, &display), "星海省教育厅教师工作处");

        // 电话通知落款用简称，少于 5 字逐字加空格。
        let mut notice = draft(TemplateKind::PhoneNotice);
        notice.profile.signing_unit = "星海省教育厅".into();
        assert_eq!(signature_unit(&notice, &display), "省 教 育 厅");
    }

    #[test]
    fn signature_seal_mark_follows_the_daizhang_option() {
        let input = draft(TemplateKind::OfficialLetter);
        let mut vocabulary = vocabulary();
        assert_eq!(
            signature_seal_mark(&input, &UnitDisplay::new(&vocabulary)),
            None
        );
        vocabulary[0].seal_on_behalf = true;
        assert_eq!(
            signature_seal_mark(&input, &UnitDisplay::new(&vocabulary)),
            Some("（代章）")
        );
    }

    #[test]
    fn official_body_typography_matches_pdf_and_word() {
        let metrics = Metrics::new(1000.0, Some(1.0));
        assert!((metrics.body_pt - 16.0).abs() < 1e-4, "正文三号须为 16pt");
        assert!(
            (metrics.line - metrics.pt(28.98 * 72.0 / 72.27)).abs() < 1e-3,
            "正文行距须与 PDF 28.98 TeX pt（pitch）一致"
        );
        assert_eq!(RESEARCH_OFFICIAL_BODY_PT, BODY_PT);
        assert!((RESEARCH_OFFICIAL_LINE_PT - LINE_PT).abs() < 1e-6);
        let leader = Metrics::new(1000.0, Some(1.0))
            .with_leader_reading(Some(crate::models::LeaderReading { bold: false }));
        assert!(leader.body_pt > metrics.body_pt && leader.line > metrics.line);
    }

    #[test]
    fn closing_gap_prefers_three_lines_and_compresses_before_paginating() {
        let line = 28.0;
        let signature = 84.0;
        let bottom = 500.0;
        assert_eq!(
            fitting_closing_gap_lines(300.0, signature, bottom, line),
            Some(3)
        );
        assert_eq!(
            fitting_closing_gap_lines(345.0, signature, bottom, line),
            Some(2)
        );
        assert_eq!(
            fitting_closing_gap_lines(380.0, signature, bottom, line),
            Some(1)
        );
        assert_eq!(
            fitting_closing_gap_lines(395.0, signature, bottom, line),
            None
        );
    }

    /// 把一帧里的文本按行分组，返回每行的包围盒；空行与占位不产生可见文本。
    fn text_rows(output: &egui::FullOutput) -> Vec<egui::Rect> {
        let mut rects = Vec::new();
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                let rect = shape.visual_bounding_rect();
                if rect.is_positive() {
                    rects.push(rect);
                }
            }
        }
        rects.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
        let mut rows: Vec<egui::Rect> = Vec::new();
        for rect in rects {
            if let Some(last) = rows.last_mut()
                && (rect.min.y - last.min.y).abs() < 2.0
            {
                last.min.x = last.min.x.min(rect.min.x);
                last.min.y = last.min.y.min(rect.min.y);
                last.max.x = last.max.x.max(rect.max.x);
                last.max.y = last.max.y.max(rect.max.y);
                continue;
            }
            rows.push(rect);
        }
        rows
    }

    /// 一帧里画出来的全部文字，按出现顺序拼起来，供"排了什么/没排什么"的断言用。
    fn text_of(output: &egui::FullOutput) -> String {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some(shape.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 研究报告走自己的版式：有简化封面和"第 N 章"，没有红头、主送和落款。
    #[test]
    fn phone_record_preview_draws_incoming_fields_instead_of_letter_elements() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let mut input = draft(TemplateKind::PhoneRecord);
        input.profile.issuing_unit = "旧发文机关".into();
        input.profile.recipient = "旧主送单位".into();
        input.phone_record.institution = "本单位".into();
        input.phone_record.caller_unit = "来电单位甲".into();
        input.phone_record.caller_person = "王某主任".into();
        input.phone_record.call_time = "2026年10月8日14时30分".into();
        input.phone_record.suggestion = "请办公室办理。".into();
        let output = crate::test_support::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 4000.0),
                )),
                ..Default::default()
            },
            |ui| {
                official_preview(
                    ui,
                    &input,
                    &UnitDisplay::new(&[]),
                    "# 电话记录单\n<!-- [正文] -->\n来电通知正文。",
                    PreviewScale::zoom(Some(1.0)),
                    None,
                    false,
                    &crate::models::NumberingConfig::default(),
                    true,
                    &crate::visual_diff::ElementMarks::default(),
                );
            },
        );
        let text = text_of(&output);
        for value in [
            "电话记录单",
            "来电单位甲",
            "王某主任",
            "首长批示",
            "请办公室办理。",
            "来电通知正文。",
        ] {
            assert!(text.contains(value), "预览遗漏：{value}");
        }
        assert!(!text.contains("旧发文机关"));
        assert!(!text.contains("旧主送单位"));
        let text_rect = |needle: &str| {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(shape) if shape.galley.text().contains(needle) => {
                        Some(shape.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("找不到文字：{needle}"))
        };
        assert!(
            text_rect("来电通知正文。").top() > text_rect("2026年10月8日14时30分").bottom(),
            "正文不能叠在来电信息行上"
        );
        assert!(text_rect("请办公室办理。").top() > text_rect("来电通知正文。").bottom());
        assert!(text_rect("承办单位：").top() > text_rect("请办公室办理。").bottom());
        let mm = |value: f32| value * 72.0 / 25.4 * PT;
        let footer = text_rect("承办单位：");
        let suggestion = text_rect("请办公室办理。");
        assert!(
            footer.top() - suggestion.bottom() < mm(12.0),
            "建议应贴近表底，不能下方再追加整段高度"
        );
        let title = text_rect("本单位");
        assert!(
            (mm(205.0)..mm(235.0)).contains(&(footer.top() - title.top())),
            "短稿承办栏应位于 A4 页底附近"
        );
        let papers: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Rect(shape) if shape.fill == theme::paper::bg() => {
                    Some(shape.rect)
                }
                _ => None,
            })
            .collect();
        assert!(
            papers
                .iter()
                .any(|rect| (rect.height() - mm(297.0)).abs() < mm(4.0)),
            "短稿纸张应为 A4，不能被表格撑成两倍高度"
        );
        let paper = papers
            .iter()
            .find(|rect| (rect.height() - mm(297.0)).abs() < mm(4.0))
            .unwrap();
        let table_left = paper.left() + mm(28.0);
        let column_center = |from: f32, to: f32| table_left + mm((from + to) / 2.0 * 156.0 / 160.0);
        let exact_rect = |needle: &str| {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(shape) if shape.galley.text() == needle => {
                        Some(shape.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("找不到文字：{needle}"))
        };
        for (needle, expected) in [
            ("单位", column_center(0.0, 25.0)),
            ("来电单位甲", column_center(25.0, 66.5)),
            ("首长批示", column_center(116.0, 160.0)),
        ] {
            let center = exact_rect(needle).center().x;
            assert!(
                (center - expected).abs() < mm(1.0),
                "{needle} 未在单元格内居中：实际中心 {center}，应为 {expected}"
            );
        }
    }

    /// 会议纪要：版头、正文、名单、版记依次排下来；没写 `# 标题` 不排标题提示，
    /// 也没有落款。
    #[test]
    fn minutes_preview_draws_header_roster_and_record_in_order() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let mut input = draft(TemplateKind::MeetingMinutes);
        input.title_hint = "不该排出来的标题提示".into();
        input.profile.document_year = "2026".into();
        input.profile.document_number = "3".into();
        input.profile.copies_to = "星海省财政厅".into();
        input.attendees = "王建国、李明".into();
        input.minutes.absent = "星海省财政厅刘处长".into();
        input.minutes.distribute = "厅领导".into();
        input.minutes.printing_unit = "星海省教育厅办公室".into();
        let output = crate::test_support::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 4000.0),
                )),
                ..Default::default()
            },
            |ui| {
                official_preview(
                    ui,
                    &input,
                    &UnitDisplay::new(&vocabulary()),
                    "<!-- [正文] -->\n\n会议认为，工作有成效。一是摸清了底数。",
                    PreviewScale::zoom(Some(1.0)),
                    None,
                    false,
                    &crate::models::NumberingConfig::default(),
                    false,
                    &crate::visual_diff::ElementMarks::default(),
                );
            },
        );
        let text = text_of(&output);
        assert!(!text.contains("不该排出来的标题提示"), "{text}");
        let order = [
            "01",
            "秘密★10年",
            "星海省教育厅会议纪要",
            "〔2026〕3号",
            "会议认为",
            "出席：",
            "李\u{3000}明",
            "星海省财政厅刘处长",
            "分送：",
            "（共印4份）",
            "星海省教育厅办公室",
            "2026年8月7日印发",
        ];
        let mut last = 0;
        for needle in order {
            let found = text[last..]
                .find(needle)
                .unwrap_or_else(|| panic!("预览缺少或顺序不对：{needle}\n{text}"));
            last += found + needle.len();
        }
        // 「一是……」那一截换楷体。
        let kai_family = Metrics::new(1000.0, Some(1.0))
            .font(theme::FONT_KAITI, BODY_PT)
            .family;
        let kai = output.shapes.iter().any(|clipped| match &clipped.shape {
            egui::epaint::Shape::Text(shape) => {
                let job = &shape.galley.job;
                job.sections.iter().any(|section| {
                    section.format.font_id.family == kai_family
                        && job.text[section.byte_range.start.0..section.byte_range.end.0]
                            == *"一是摸清了底数"
                })
            }
            _ => false,
        });
        assert!(kai, "「一是摸清了底数」应排楷体");
    }

    #[test]
    fn research_preview_draws_its_own_cover_and_chapters_instead_of_official_parts() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        // 从公函改过来，公文要素都还在：研究报告一个都不该排到纸上。
        let mut input = draft(TemplateKind::ResearchReport);
        input.profile.kind = TemplateKind::ResearchReport;
        input.title_hint = "某某领域发展研究".into();
        input.research.security = "内部".into();
        input.research.security_years = "5年".into();
        input.research.file_type = "研究报告".into();
        input.research.institution = "星海省教育研究院".into();
        input.research.date = "2026年9月".into();
        let markdown = "<!-- [摘要] -->\n\n摘要正文。\n\n<!-- [正文] -->\n\n## 研究背景\n\n背景说明。\n\n### 研究方法\n\n方法说明。";
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 4000.0),
            )),
            ..Default::default()
        };
        let output = crate::test_support::run_ui(&ctx, raw, |ui| {
            let _ = official_preview(
                ui,
                &input,
                &display,
                markdown,
                PreviewScale::zoom(Some(1.0)),
                None,
                false,
                &crate::models::NumberingConfig::default(),
                false,
                &crate::visual_diff::ElementMarks::default(),
            );
        });
        let text = text_of(&output);

        // 封面要素
        for expected in [
            "内部★5年",
            "研究报告",
            "某某领域发展研究",
            "星海省教育研究院",
            "二〇二六年九月",
        ] {
            assert!(text.contains(expected), "封面应排出“{expected}”：{text}");
        }
        // 章节编号由程序生成
        assert!(text.contains("第1章"), "章标题应自动编号：{text}");
        assert!(text.contains("1.1"), "节标题应自动编号：{text}");
        assert!(text.contains("摘要"), "摘要区段应排出标题：{text}");
        // 区段标记是写给解析器看的，一个字符都不该印在纸上。
        assert!(!text.contains("<!--"), "区段标记不应原样排进版心：{text}");
        // 公文要素一个都不该出现
        for forbidden in ["星海省教育厅", "星教函", "秘密★10年"] {
            assert!(
                !text.contains(forbidden),
                "研究报告不应排出公文要素“{forbidden}”：{text}"
            );
        }
    }

    #[test]
    fn white_paper_signature_stacks_units_right_aligned_and_spreads_short_abbr() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let metrics = Metrics::new(available, Some(1.0));
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let mut input = draft(TemplateKind::WhitePaper);
        // 多单位 + 使用简称：省教育厅（3 字）、教师处（3 字），均应分散到 5 字宽。
        input.profile.signing_unit = "星海省教育厅、教师工作处".into();
        input.profile.use_short_name_for_signature = true;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(available, 1200.0),
            )),
            ..Default::default()
        };
        let output = crate::test_support::run_ui(&ctx, raw, |ui| {
            signature_block(
                ui,
                &metrics,
                &input,
                &display,
                &crate::visual_diff::ElementMarks::default(),
            );
        });
        let rows = text_rows(&output);
        // 单位两行 + 日期一行（单位间与日期前各空一行不产生文本）。
        assert_eq!(rows.len(), 3, "落款应有两行单位与一行日期：{rows:?}");
        let max_right = rows[..2]
            .iter()
            .map(|row| row.max.x)
            .fold(f32::MIN, f32::max);
        for (index, row) in rows[..2].iter().enumerate() {
            assert!(
                (row.max.x - max_right).abs() <= 1.0,
                "第 {index} 行单位应右对齐：{row:?}，最大右缘 {max_right}"
            );
        }
        // 成文日期居中于“落款单位 + 签字空间”：中点在单位块左沿与签字位右缘
        // （版心右缘）之间，而不是与单位右对齐。
        let unit_left = rows[..2]
            .iter()
            .map(|row| row.min.x)
            .fold(f32::MAX, f32::min);
        let content_right = max_right + metrics.mm(crate::export::SIGNATURE_ROOM_MM);
        let expected_center = (unit_left + content_right) / 2.0;
        let date_center = rows[2].center().x;
        // 8 px 容差：算法按字数 + em 算出单位块宽度，em→px 与具体字体度量有关，
        // Windows 与 Linux 度量有 ~4 px 漂移；3 px 容差在本机字体上够，但 CI 的
        // GLIBC 2.28 / ARM64 上撑死 4.3 px。结构断言（日期中点落在中间而不是
        // 紧贴单位右缘）仍由较大范围守住，不会被无意义抖动打掉。
        assert!(
            (date_center - expected_center).abs() <= 8.0,
            "成文日期中点应在单位与签字空间中间：实际 {date_center:.1}，应为 {expected_center:.1}（{rows:?}）"
        );
        // 简称 3 字分散到 5 字宽：行宽应明显大于 3 字自然宽（≈62px）、
        // 而等于 5 字宽（≈103px，按实际字体度量）。
        for row in &rows[..2] {
            let width = row.width();
            assert!(
                width > 80.0 && width < 115.0,
                "3 字简称应分散到 5 字宽：实际 {width:.1}px（{row:?}）"
            );
        }
    }

    #[test]
    fn white_paper_signature_keeps_full_name_single_unit_layout() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let metrics = Metrics::new(available, Some(1.0));
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let mut input = draft(TemplateKind::WhitePaper);
        // 单单位全称 8 字，不分散；仍是 单位、空行、日期 三行。
        input.profile.signing_unit = "星海省教育厅".into();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(available, 1200.0),
            )),
            ..Default::default()
        };
        let output = crate::test_support::run_ui(&ctx, raw, |ui| {
            signature_block(
                ui,
                &metrics,
                &input,
                &display,
                &crate::visual_diff::ElementMarks::default(),
            );
        });
        let rows = text_rows(&output);
        assert_eq!(rows.len(), 2, "单单位应为单位与日期两行：{rows:?}");
        let width = rows[0].width();
        assert!(
            width > 100.0,
            "8 字全称应按自然宽度排：实际 {width:.1}px（{rows:?}）"
        );
    }

    /// 防御性落款辅助布局仍可独立使用；主预览走上面的红头打印分页器。
    #[test]
    fn red_head_approval_signature_helper_matches_white_paper() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let metrics = Metrics::new(available, Some(1.0));
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let mut input = draft(TemplateKind::RedHeadApproval);
        input.profile.signing_unit = "星海省教育厅、教师工作处".into();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(available, 1200.0),
            )),
            ..Default::default()
        };
        let output = crate::test_support::run_ui(&ctx, raw, |ui| {
            signature_block(
                ui,
                &metrics,
                &input,
                &display,
                &crate::visual_diff::ElementMarks::default(),
            );
        });
        let rows = text_rows(&output);
        // 两个落款单位各一行 + 日期一行；单位间与日期前的空行不产生文本。
        assert_eq!(rows.len(), 3, "两个落款单位都要列出：{rows:?}");
        let red_right = rows[..2]
            .iter()
            .map(|row| row.max.x)
            .fold(f32::MIN, f32::max);
        for row in &rows[..2] {
            assert!(
                (row.max.x - red_right).abs() <= 1.0,
                "红头呈批件的辅助落款单位应右对齐：{rows:?}"
            );
        }
        // 成文日期与导出一致，居中于“单位 + 签字空间”，比单位右缘更靠右。
        assert!(
            rows[2].max.x > red_right + 1.0,
            "成文日期应居中于单位与签字空间之间：{rows:?}"
        );

        // 与同内容的白头件逐行位置一致。
        let mut white = input.clone();
        white.kind = TemplateKind::WhitePaper;
        white.profile.kind = TemplateKind::WhitePaper;
        let white_rows = text_rows(&crate::test_support::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(available, 1200.0),
                )),
                ..Default::default()
            },
            |ui| {
                signature_block(
                    ui,
                    &metrics,
                    &white,
                    &display,
                    &crate::visual_diff::ElementMarks::default(),
                )
            },
        ));
        assert_eq!(white_rows.len(), rows.len());
        for (red, white) in rows.iter().zip(&white_rows) {
            assert!(
                (red.min.x - white.min.x).abs() <= 1.0 && (red.max.x - white.max.x).abs() <= 1.0,
                "两个文种的简化预览落款应一致：red={rows:?}, white={white_rows:?}"
            );
        }
    }

    #[test]
    fn red_print_preview_keeps_heading_and_following_paragraph_narrow_on_first_page() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let metrics = Metrics::new(available, Some(1.0));
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let mut input = draft(TemplateKind::RedHeadApproval);
        input.profile.reporting_leaders = "张三、李四".into();
        input.profile.signing_unit = "星海省教育厅".into();
        input.profile.joint_responsible_units = "星海省教育厅教师工作处".into();
        input.profile.joint_contacts = vec![crate::models::JointContact {
            unit: "星海省教育厅教师工作处".into(),
            name: "王五".into(),
            phone: "010-12345678".into(),
        }];
        let first = "为进一步推进服务事项标准化、规范化、便利化，全面掌握各单位年度工作进展，请结合实际报送年度标准化建设情况。报送数据应与服务事项管理系统保持一致。";
        let second = "各单位应当围绕事项清单维护、服务指南规范、线上线下融合和服务效能提升等方面，全面梳理年度工作完成情况，客观反映工作成效、存在问题及下一步安排。".repeat(3);
        let markdown =
            format!("# 关于报送标准化建设情况的函\n\n{first}\n\n## 报送内容\n\n{second}");
        let located = export::parse_markdown_located(&markdown);
        let body = located.iter().collect::<Vec<_>>();
        let title = located
            .iter()
            .find_map(|block| match &block.block {
                MarkdownBlock::Title(text) => Some((export::plain_text(text), block.range.clone())),
                _ => None,
            })
            .unwrap();
        let heading_range = located
            .iter()
            .find_map(|block| match block.block {
                MarkdownBlock::Heading(_, _) => Some(block.range.clone()),
                _ => None,
            })
            .unwrap();
        let second_range = located
            .iter()
            .rev()
            .find_map(|block| match block.block {
                MarkdownBlock::Paragraph(_) => Some(block.range.clone()),
                _ => None,
            })
            .unwrap();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(available, 1200.0),
            )),
            ..Default::default()
        };
        let _ = crate::test_support::run_ui(&ctx, raw, |ui| {
            let (layout, _) = red_build_print_layout(
                ui,
                &metrics,
                &input,
                &display,
                &body,
                &title,
                &[],
                &crate::models::NumberingConfig::default(),
                &markdown,
                &crate::visual_diff::ElementMarks::default(),
                &Default::default(),
            );
            let heading = layout.pages[0]
                .fragments
                .iter()
                .find(|fragment| fragment.range.as_ref() == Some(&heading_range))
                .expect("一级标题应继续排在首页");
            let narrow = metrics.mm(export::RED_APPROVAL_NARROW_MM as f32);
            assert!((heading.width - narrow).abs() < 0.5);
            let first_part = layout.pages[0]
                .fragments
                .iter()
                .find(|fragment| fragment.range.as_ref() == Some(&second_range))
                .expect("标题后的正文应利用首页剩余空间");
            assert!((first_part.width - narrow).abs() < 0.5);
            let continuation = layout.pages[1]
                .fragments
                .iter()
                .find(|fragment| fragment.range.as_ref() == Some(&second_range))
                .expect("同一段的剩余文字应续排到第二页");
            assert!((continuation.width - metrics.mm(156.0)).abs() < 0.5);
        });
    }

    #[test]
    fn red_print_preview_reflows_one_long_paragraph_at_second_page_width() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let mut input = draft(TemplateKind::RedHeadApproval);
        input.profile.reporting_leaders = "张三、李四".into();
        input.profile.signing_unit = "星海省教育厅".into();
        let paragraph = "为进一步推进服务事项标准化、规范化、便利化，全面掌握各单位年度工作进展，请结合实际报送年度标准化建设情况。报送数据应与服务事项管理系统保持一致，其中涉及系统接口调用、电子凭证共享和跨部门联办的内容，应当一并核实。".repeat(5);
        let markdown = format!("# 关于报送标准化建设情况的函\n\n{paragraph}");
        let located = export::parse_markdown_located(&markdown);
        let body = located.iter().collect::<Vec<_>>();
        let title = located
            .iter()
            .find_map(|block| match &block.block {
                MarkdownBlock::Title(text) => Some((export::plain_text(text), block.range.clone())),
                _ => None,
            })
            .unwrap();
        let paragraph_range = located
            .iter()
            .find_map(|block| match block.block {
                MarkdownBlock::Paragraph(_) => Some(block.range.clone()),
                _ => None,
            })
            .unwrap();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 1200.0),
            )),
            ..Default::default()
        };
        let _ = crate::test_support::run_ui(&ctx, raw, |ui| {
            let (layout, _) = red_build_print_layout(
                ui,
                &metrics,
                &input,
                &display,
                &body,
                &title,
                &[],
                &crate::models::NumberingConfig::default(),
                &markdown,
                &crate::visual_diff::ElementMarks::default(),
                &Default::default(),
            );
            let first = layout.pages[0]
                .fragments
                .iter()
                .find(|fragment| fragment.range.as_ref() == Some(&paragraph_range))
                .expect("长段落应从首页开始");
            let second = layout.pages[1]
                .fragments
                .iter()
                .find(|fragment| fragment.range.as_ref() == Some(&paragraph_range))
                .expect("长段落应续排到第二页");
            assert!((first.width - metrics.mm(export::RED_APPROVAL_NARROW_MM as f32)).abs() < 0.5);
            assert!((second.width - metrics.mm(156.0)).abs() < 0.5);
            assert!(second.galley.rows[0].size.x > first.galley.rows[0].size.x * 1.25);
        });
    }

    /// 红头呈批件首页的密级、发文机关、文号在类文件里都是按**基线**摆的
    /// （`\raisebox{-10mm}` / `-30mm` / `-43mm`），预览里得照同一口径放，
    /// 否则整块红头下沉一个字的上伸高度，文号直接压在 48mm 那条红线上。
    #[test]
    fn red_approval_overlay_places_the_document_number_above_the_rule() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let galley = red::red_overlay_text(
                ui,
                &metrics,
                "星教函〔2026〕12号",
                theme::FONT_FANGSONG,
                BODY_PT,
                theme::paper::ink(),
            );
            // 与 paint_red_approval_overlay 同一套摆法：基线落在版心顶端下方 43mm。
            let top = metrics.mm(37.0 + 43.0) - red::overlay_baseline(&galley);
            let ink_bottom = top + galley.mesh_bounds.max.y;
            let rule = metrics.mm(37.0 + 48.0);
            assert!(
                ink_bottom < rule,
                "文号压到红线上了：墨迹底 {ink_bottom} ≥ 红线 {rule}"
            );
            // 空隙也不该大到把文号推向机关名：不超过一个三号字的高度。
            assert!(
                rule - ink_bottom < metrics.pt(BODY_PT),
                "文号与红线之间空得太多：{}",
                rule - ink_bottom
            );
        });
    }

    /// 红头呈批件首页要排满：末行字形贴到承办区红线上方 2mm 的安全线附近，
    /// 既不许越线压字，也不许白白空出一行。
    ///
    /// 按整个行盒判定会把最后一行让给下一页——行盒 28pt，字形只占其中 82%，
    /// 剩下的 5pt 白边本来就在红线上方。TeX 那边同样按字形高度算额度
    /// （cls 里 `\RedFirstPageRemaining>16pt`），三端的首页容量才对得上。
    #[test]
    fn red_print_preview_fills_the_first_page_up_to_the_record_rule() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let mut input = draft(TemplateKind::RedHeadApproval);
        input.profile.reporting_leaders = "张三、李四".into();
        input.profile.signing_unit = "星海省教育厅".into();
        let markdown = format!(
            "# 关于报送标准化建设情况的函\n\n{}",
            "为进一步推进服务事项标准化、规范化、便利化，全面掌握各单位年度工作进展，请结合实际报送年度标准化建设情况。".repeat(6)
        );
        let located = export::parse_markdown_located(&markdown);
        let body = located.iter().collect::<Vec<_>>();
        let title = located
            .iter()
            .find_map(|block| match &block.block {
                MarkdownBlock::Title(text) => Some((export::plain_text(text), block.range.clone())),
                _ => None,
            })
            .unwrap();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 1200.0),
            )),
            ..Default::default()
        };
        let _ = crate::test_support::run_ui(&ctx, raw, |ui| {
            let (layout, rows) = red_build_print_layout(
                ui,
                &metrics,
                &input,
                &display,
                &body,
                &title,
                &[],
                &crate::models::NumberingConfig::default(),
                &markdown,
                &crate::visual_diff::ElementMarks::default(),
                &Default::default(),
            );
            assert!(layout.pages.len() > 1, "样例正文必须溢出到第二页");
            // 与 red_build_print_layout 同一套算式：承办区红线上方再留 2mm。
            let record_height = metrics.mm(1.4) + metrics.line * rows.len().max(1) as f32;
            let body_bottom = metrics.mm(37.0 + 225.0) - record_height - metrics.mm(2.0);
            let ink_bottom = layout.pages[0]
                .fragments
                .iter()
                .map(|fragment| fragment.bottom() - metrics.line * (1.0 - red::RED_INK_RATIO))
                .fold(f32::MIN, f32::max);
            assert!(
                ink_bottom <= body_bottom + 0.5,
                "首页末行字形越过了承办区安全线：{ink_bottom} > {body_bottom}"
            );
            assert!(
                body_bottom - ink_bottom < metrics.line,
                "首页还空得下一整行却提前换页了：剩 {}",
                body_bottom - ink_bottom
            );
        });
    }

    /// 首页容量不能随缩放和屏幕 DPI 漂移。epaint 把每行行高取整到物理像素，
    /// 分页器若按 galley 的行盒累加，十几行下来会差出将近一整行：有的缩放下
    /// 首页末行被挤到下一页，红线上方空出一行。
    #[test]
    fn red_print_first_page_capacity_is_stable_across_zoom_and_dpi() {
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let mut input = draft(TemplateKind::RedHeadApproval);
        input.profile.reporting_leaders = "张三、李四".into();
        input.profile.joint_responsible_units = "甲处室、乙处室".into();
        let markdown = format!(
            "# 关于开展办公楼消防演练的请示\n\n{}",
            "为提升应急处置能力，拟开展办公楼消防演练。\n\n".repeat(20)
        );
        let located = export::parse_markdown_located(&markdown);
        let body = located.iter().collect::<Vec<_>>();
        let title = ("关于开展办公楼消防演练的请示".to_string(), 0..0);
        for pixels_per_point in [1.0f32, 1.25, 1.5, 2.0] {
            for zoom in [0.8f32, 1.0, 1.2, 1.3, 1.4, 1.49, 1.6] {
                let ctx = egui::Context::default();
                theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
                ctx.set_pixels_per_point(pixels_per_point);
                let metrics = Metrics::new(1000.0, Some(zoom));
                let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
                    let (layout, rows) = red_build_print_layout(
                        ui,
                        &metrics,
                        &input,
                        &display,
                        &body,
                        &title,
                        &["消防演练实施方案".to_string()],
                        &crate::models::NumberingConfig::default(),
                        &markdown,
                        &crate::visual_diff::ElementMarks::default(),
                        &Default::default(),
                    );
                    let record_height = metrics.mm(1.4) + metrics.line * rows.len() as f32;
                    let body_bottom = metrics.mm(37.0 + 225.0) - record_height - metrics.mm(2.0);
                    let ink_bottom = layout.pages[0]
                        .fragments
                        .iter()
                        .map(|fragment| {
                            fragment.bottom() - metrics.line * (1.0 - red::RED_INK_RATIO)
                        })
                        .fold(f32::MIN, f32::max);
                    let slack = body_bottom - ink_bottom;
                    assert!(
                        (-0.5..metrics.line).contains(&slack),
                        "缩放 {zoom}、DPI {pixels_per_point} 下首页末行位置不对：剩 {slack}"
                    );
                    // 附件概要与 Word / TeX 一样首行缩进两个汉字。
                    let attachment = layout
                        .pages
                        .iter()
                        .flat_map(|page| &page.fragments)
                        .find(|fragment| fragment.galley.text().contains("附件："))
                        .expect("附件概要应当排出");
                    assert!(
                        attachment.galley.text().starts_with(&indent(INDENT_CHARS)),
                        "附件概要缺首行缩进"
                    );
                });
            }
        }
    }

    /// 红头呈批件里的序号表按真表格排：不进首页窄栏，编号与分组行的整行合并
    /// 都在；一页放不下就在行间断开，续页先重复表头，每段都不越过版心下沿。
    #[test]
    fn red_print_preview_lays_out_numbered_tables_as_tables_across_pages() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let input = draft(TemplateKind::RedHeadApproval);
        let mut markdown = String::from(
            "# 关于报送工作情况的请示\n\n正文一段。\n\n<!-- [序号表] -->\n| 序号 | 事项 | 责任单位 |\n| --- | --- | --- |\n| 重点工作 |  |  |\n",
        );
        for index in 0..40 {
            markdown.push_str(&format!("|  | 第{index}项工作任务 | 办公室 |\n"));
        }
        let numbering = crate::models::NumberingConfig::default();
        let located = export::parse_markdown_located_with_numbering(&markdown, &numbering);
        let body = located.iter().collect::<Vec<_>>();
        let title = ("关于报送工作情况的请示".to_string(), 0..0);
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let (layout, _) = red_build_print_layout(
                ui,
                &metrics,
                &input,
                &display,
                &body,
                &title,
                &[],
                &numbering,
                &markdown,
                &crate::visual_diff::ElementMarks::default(),
                &Default::default(),
            );
            assert!(layout.pages[0].tables.is_empty(), "表格不进首页批示窄栏");
            assert!(
                layout.pages[0].fragments.iter().all(|fragment| {
                    !fragment.galley.text().contains('│')
                        && !fragment.galley.text().contains("序号")
                }),
                "表格不能再压成一行文字"
            );
            let slices = layout
                .pages
                .iter()
                .flat_map(|page| &page.tables)
                .collect::<Vec<_>>();
            assert!(slices.len() >= 2, "42 行的表一页放不下，要跨页");
            assert!(
                slices.iter().all(|slice| slice.rows[0] == 0),
                "每段都以表头打头"
            );
            let body_rows = slices
                .iter()
                .flat_map(|slice| slice.rows[1..].iter().copied())
                .collect::<Vec<_>>();
            assert_eq!(
                body_rows,
                (1..=41).collect::<Vec<_>>(),
                "表体每行恰好出现一次"
            );
            let page_bottom = metrics.mm(37.0 + 225.0);
            assert!(
                slices
                    .iter()
                    .all(|slice| slice.bottom() <= page_bottom + 0.5),
                "表格越过了版心下沿"
            );
        });
    }

    /// 正文两端对齐：除末行外每一行都撑满版心，且首行缩进不能被吃掉。
    ///
    /// egui 自带的 `LayoutJob::justify` 正是在这两点上失手，所以逐行补字距那套
    /// 实现要有回归守着——否则哪天换回 `justify`，缩进没了也不会有人发现。
    #[test]
    fn justified_body_rows_fill_the_content_width_and_keep_the_first_line_indent() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let text = "为进一步推进服务事项标准化、规范化、便利化，请各单位于2026年9月20日前报送年度标准化建设情况，材料编号ABC123，逾期不再受理。".repeat(2);
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let mut job = job(metrics.content);
            let normal = metrics.font(theme::FONT_FANGSONG, BODY_PT);
            job.append(
                &indent(INDENT_CHARS),
                0.0,
                text_format(normal.clone(), metrics.line),
            );
            append_inline(&mut job, &metrics, &text, &normal);
            let base = layout(ui, job.clone());
            assert!(base.rows.len() >= 3, "样例应折成多行");
            let rows = justified_rows(ui, &job, &base);
            assert_eq!(rows.len(), base.rows.len());

            // 首行第一个字形仍是缩进用的全角空格，位置没有被挪到版心之外。
            let first = rows[0].rows[0].glyphs.first().expect("首行应有字形");
            assert_eq!(first.chr, '\u{3000}');
            assert!(first.pos.x >= -0.5, "首行缩进被吃掉了：{}", first.pos.x);

            // 末行之外的每一行都撑到版心宽。不同 CPU 架构上的字体栅格化
            // 会产生略高于 1px 的浮点误差，因此留 2px 的取整余量。
            for (index, row) in rows.iter().enumerate().take(rows.len() - 1) {
                let width = row.rows[0].rect().width();
                assert!(
                    (width - metrics.content).abs() < 2.0,
                    "第 {index} 行未撑满版心：{width} vs {}",
                    metrics.content
                );
            }
            // 末行保持自然宽度，不被拉开。
            let last = rows.last().unwrap().rows[0].rect().width();
            assert!(last < metrics.content - 1.0, "末行不应撑满：{last}");
        });
    }

    /// 悬停与命中高亮从第一个实字起笔：行首缩进的两个全角空格不该被底色压住。
    #[test]
    fn source_line_highlight_starts_after_the_first_line_indent() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let normal = metrics.font(theme::FONT_FANGSONG, BODY_PT);

            // 顶格的无序列表项没有留白，仍从第 0 个字起笔。
            let mut flush = job(metrics.content);
            append_inline(&mut flush, &metrics, "顶格列表项。", &normal);
            let flush = layout(ui, flush);
            let flush_row = &flush.rows[0];
            assert_eq!(
                first_ink(&flush_row.glyphs, 0..flush_row.glyphs.len()),
                Some(0),
                "顶格段落的高亮不该往右缩"
            );

            let mut indented = job(metrics.content);
            indented.append(
                &indent(INDENT_CHARS),
                0.0,
                text_format(normal.clone(), metrics.line),
            );
            append_inline(&mut indented, &metrics, "各单位要抓好落实。", &normal);
            let base = layout(ui, indented.clone());
            let row = &base.rows[0];
            let ink = first_ink(&row.glyphs, 0..row.glyphs.len()).expect("这一行应有实字");
            assert_eq!(ink, INDENT_CHARS as usize, "高亮应从缩进后的第一个字起笔");

            // 起笔位置确实让开了两个字的缩进，而不是贴着版心左沿。
            let rows = justified_rows(ui, &indented, &base);
            let left = rows[0]
                .pos_from_cursor(egui::text::CCursor::new(ink))
                .left();
            assert!(
                left > metrics.pt(BODY_PT) * 1.5,
                "高亮仍压着行首缩进：{left}"
            );
        });
    }

    /// 行底色照字框取中：色块上下的留白一样厚，字不再贴着色块上沿。
    #[test]
    fn source_line_highlight_centers_on_the_glyph_box() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let normal = metrics.font(theme::FONT_FANGSONG, BODY_PT);
            let mut job = job(metrics.content);
            append_inline(&mut job, &metrics, "很多地方我们都需要权衡。", &normal);
            let base = layout(ui, job);
            let row = base.rows.first().expect("应排出一行");
            let glyph = row.glyphs.first().expect("这一行应有字形");
            let offset = row_tint_offset(row);
            assert!(
                offset < 0.0,
                "行距余量全留在字下面，底色应整块上提：{offset}"
            );
            let ink_top = glyph.pos.y - glyph.font_ascent;
            let above = ink_top - offset;
            let below = offset + row.size.y - (ink_top + glyph.font_height);
            assert!(
                (above - below).abs() < 0.5,
                "底色上下留白不等：上 {above}、下 {below}"
            );
        });
    }

    /// 真实字体下的避头尾：排出来的每一行都不能以收尾类标点起头、以开放类标点收尾。
    ///
    /// epaint 自带的断行认不出全角标点，`，`/`；`/`：`/`）` 会被甩到行首。这里用
    /// 六种前置字数为标点制造不同的落点，只要破行规则一松就会被抓住。
    #[test]
    fn preview_layout_never_puts_punctuation_at_a_row_edge() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let metrics = Metrics::new(1000.0, Some(1.0));
        let body = "为进一步推进服务事项标准化、规范化、便利化，请各单位于9月20日前报送材料（含附件1、附件2），逾期不再受理；材料编号ABC123，务必核对。";
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let normal = metrics.font(theme::FONT_FANGSONG, BODY_PT);
            for pad in 0..6 {
                let text = format!("{}{body}{body}", "汉".repeat(pad));
                let mut job = job(metrics.content);
                job.append(
                    &indent(INDENT_CHARS),
                    0.0,
                    text_format(normal.clone(), metrics.line),
                );
                append_inline(&mut job, &metrics, &text, &normal);
                let base = layout(ui, job);
                assert!(base.rows.len() >= 4, "样例应折成多行");
                for (index, row) in base.rows.iter().enumerate() {
                    let Some(first) = row.glyphs.first() else {
                        continue;
                    };
                    assert!(
                        !is_no_line_start(first.chr),
                        "第 {index} 行以“{}”起头（前置 {pad} 字）",
                        first.chr
                    );
                    let Some(last) = row.glyphs.last() else {
                        continue;
                    };
                    assert!(
                        !is_no_line_end(last.chr),
                        "第 {index} 行以“{}”收尾（前置 {pad} 字）",
                        last.chr
                    );
                }
            }
        });
    }

    #[test]
    fn official_red_preview_draws_multiple_fixed_a4_pages() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let mut input = draft(TemplateKind::RedHeadApproval);
        input.profile.reporting_leaders = "张三、李四".into();
        input.profile.signing_unit = "星海省教育厅".into();
        input.profile.joint_responsible_units = "星海省教育厅教师工作处".into();
        input.profile.joint_contacts = vec![crate::models::JointContact {
            unit: "星海省教育厅教师工作处".into(),
            name: "王五".into(),
            phone: "010-12345678".into(),
        }];
        let paragraph = "为进一步推进服务事项标准化、规范化、便利化，全面掌握各单位年度工作进展，请结合实际报送年度标准化建设情况。".repeat(8);
        let markdown = format!("# 关于报送标准化建设情况的函\n\n{paragraph}");
        let output = crate::test_support::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 2600.0),
                )),
                ..Default::default()
            },
            |ui| {
                let _ = official_preview(
                    ui,
                    &input,
                    &UnitDisplay::new(&vocabulary()),
                    &markdown,
                    PreviewScale::zoom(Some(0.8)),
                    None,
                    false,
                    &crate::models::NumberingConfig::default(),
                    false,
                    &crate::visual_diff::ElementMarks::default(),
                );
            },
        );
        let metrics = Metrics::new(1000.0, Some(0.8));
        let pages = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == theme::paper::bg() => Some(rect.rect),
                _ => None,
            })
            .filter(|rect| {
                (rect.width() - metrics.page).abs() < 1.0
                    && (rect.height() - metrics.page_height).abs() < 1.0
            })
            .count();
        assert!(
            pages >= 2,
            "长正文应绘制为多张固定 A4 页面，实际 {pages} 张"
        );
    }

    #[test]
    fn joint_issuance_puts_the_main_unit_on_the_red_header() {
        let vocabulary = vocabulary();
        let display = UnitDisplay::new(&vocabulary);
        let mut input = draft(TemplateKind::OfficialLetter);
        input.profile.joint_issuance_mode = JointIssuanceMode::Mode1;
        input.profile.joint_issuing_units = "星海省教育厅教师工作处，星海省教育厅".into();

        // 未指定主办单位时取第一个。
        assert_eq!(header_unit(&input, &display), "星海省教育厅教师工作处");

        input.profile.main_issuing_unit = "星海省教育厅".into();
        assert_eq!(header_unit(&input, &display), "星海省教育厅");

        // 单独发文时红头永远是发文单位，不看联合发文字段。
        input.profile.joint_issuance_mode = JointIssuanceMode::Single;
        assert_eq!(header_unit(&input, &display), "星海省教育厅");
    }

    /// 把一帧里画出的文字包络出来，供对齐断言用。
    fn text_bounds(output: &egui::FullOutput) -> egui::Rect {
        let mut bounds = egui::Rect::NOTHING;
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                bounds = bounds.union(shape.visual_bounding_rect());
            }
        }
        bounds
    }

    /// 画出的文字的排版框（按字宽算，与字体墨迹无关）。
    fn layout_bounds(output: &egui::FullOutput) -> egui::Rect {
        let mut bounds = egui::Rect::NOTHING;
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                bounds = bounds.union(shape.galley.rect.translate(shape.pos.to_vec2()));
            }
        }
        bounds
    }

    #[test]
    fn centered_heading_is_centered_within_the_content_width() {
        // 单行与多行的小标宋标题都要以版心宽居中，单行不能贴左缘。
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let metrics = Metrics::new(available, Some(1.0));
        for title in ["重点工作通知", "关于做好二〇二六年重点工作有关事项的通知"]
        {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(available, 1200.0),
                )),
                ..Default::default()
            };
            let output = crate::test_support::run_ui(&ctx, raw, |ui| {
                line_block(
                    ui,
                    &metrics,
                    title,
                    theme::FONT_BIAOSONG,
                    TITLE_PT,
                    Align::Center,
                );
            });
            let bounds = text_bounds(&output);
            assert!(
                bounds.is_positive(),
                "标题“{title}”应有可见文字：{bounds:?}"
            );
            let center = bounds.min.x + bounds.width() / 2.0;
            let expected = metrics.content / 2.0;
            assert!(
                (center - expected).abs() <= 1.0,
                "标题“{title}”应相对版心居中：实际中心 {center:.1}，期望 {expected:.1}（{bounds:?}）"
            );
        }
    }

    #[test]
    fn landscape_sheet_fits_the_pane_and_titles_break_at_the_wider_measure() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let portrait = Metrics::official(available, None, false);
        let landscape = Metrics::official(available, None, true);
        // 自适应缩放按横放的纸宽算：两种纸在窗格里一样宽，横页不会撑出横向滚动。
        assert!((landscape.page - portrait.page).abs() < 1.0);
        assert!(landscape.page_height < landscape.page);
        assert!((landscape.content / landscape.page - 225.0 / 297.0).abs() < 1e-3);

        // 26 个字：竖页（一行 20 字）要换行，横页（一行 28 字）放得下，与导出一致。
        let title = "关于印发全市社区养老服务设施提质改造任务分解表的通知";
        let rows = |metrics: &Metrics| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(available, 1200.0),
                )),
                ..Default::default()
            };
            crate::test_support::run_ui(&ctx, raw, |ui| fit::title_block(ui, metrics, title))
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(shape) => Some(shape.galley.rows.len()),
                    _ => None,
                })
                .sum::<usize>()
        };
        assert_eq!(rows(&portrait), 2);
        assert_eq!(rows(&landscape), 1);
    }

    #[test]
    fn document_titles_squeeze_or_wrap_at_words_like_the_export() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let metrics = Metrics::new(available, Some(1.0));
        let draw = |title: &str| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(available, 1200.0),
                )),
                ..Default::default()
            };
            crate::test_support::run_ui(&ctx, raw, |ui| fit::title_block(ui, &metrics, title))
        };
        let per_line = export::title::chars_per_line();
        // 排出来的行数：按 galley 的行数，不按文本图形个数（一个标题只一个图形）。
        let galley_rows = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(shape) => Some(shape.galley.rows.len()),
                    _ => None,
                })
                .sum::<usize>()
        };

        // 超出一字：单行横向压扁，排版框不超版心、仍相对版心居中。
        let squeezed = "一二三四五六七八九十一二三四五六七八九十一";
        assert_eq!(squeezed.chars().count(), per_line + 1);
        let output = draw(squeezed);
        assert_eq!(galley_rows(&output), 1, "压缩后应是一行");
        let bounds = layout_bounds(&output);
        // 16 px 容差：squeeze 按字数 + em 反推比例，没装中文字体的环境（CI 的 Linux
        // ARM64 容器）用 tofu 兜底，tofu 字宽比正字大 ~5%，压完可能比本机稍宽；
        // 仍远小于「压扁没生效」（那样会超出版心两倍）。
        assert!(
            bounds.width() <= metrics.content + 16.0 && bounds.width() > metrics.content * 0.9,
            "压缩后应恰好排满版心：{bounds:?}，版心 {}",
            metrics.content
        );
        assert!((bounds.center().x - metrics.content / 2.0).abs() <= 1.0);

        // 超出更多：与导出在同一处按词断行。
        let long = "关于进一步加强全市基层治理体系和治理能力现代化建设的实施方案";
        let export::title::TitlePlan::Wrapped(lines) = export::title::title_plan(long, per_line)
        else {
            panic!("应分行");
        };
        let output = draw(long);
        assert_eq!(text_of(&output), lines.join("\n"));
        assert_eq!(
            galley_rows(&output),
            lines.len(),
            "各行都放得下，不应再被折行"
        );
    }

    #[test]
    fn aligned_lines_sit_at_the_center_or_right_edge_of_the_content_width() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let metrics = Metrics::new(available, Some(1.0));
        for align in [export::LineAlign::Center, export::LineAlign::Right] {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(available, 1200.0),
                )),
                ..Default::default()
            };
            let output = crate::test_support::run_ui(&ctx, raw, |ui| {
                aligned_block(ui, &metrics, "特此**通知**", align);
            });
            // 量排版框（按字宽），不量墨迹：对齐是排版位置的事。没有中文字体的环境
            // （CI 的 Linux ARM64 容器）里汉字排成缺字方框，方框的墨迹比字宽窄，
            // 量墨迹右沿会差 4px。
            let bounds = layout_bounds(&output);
            assert!(bounds.is_positive(), "{align:?} 应有可见文字：{bounds:?}");
            match align {
                export::LineAlign::Center => {
                    let center = bounds.min.x + bounds.width() / 2.0;
                    let expected = metrics.content / 2.0;
                    assert!(
                        (center - expected).abs() <= 1.0,
                        "应相对版心居中：实际中心 {center:.1}，期望 {expected:.1}"
                    );
                }
                export::LineAlign::Right => {
                    assert!(
                        (bounds.max.x - metrics.content).abs() <= 2.0,
                        "应贴版心右沿：实际右沿 {:.1}，期望 {:.1}",
                        bounds.max.x,
                        metrics.content
                    );
                }
            }
        }
    }

    #[test]
    fn official_font_families_do_not_contain_a_separate_latin_font() {
        // 英文、数字随对应的中文字体排：字体族里不再把 Times New Roman 放在最前。
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        // 字体集要跑过一帧才就绪。
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {});
        let definitions = ctx.fonts(|fonts| fonts.definitions().clone());
        for family in [
            theme::FONT_FANGSONG,
            theme::FONT_HEITI,
            theme::FONT_KAITI,
            theme::FONT_BIAOSONG,
        ] {
            let list = definitions
                .families
                .get(&egui::FontFamily::Name(family.into()))
                .expect("官方字体族应已注册");
            assert!(
                !list.iter().any(|key| key == "gw-latin"),
                "{family} 字体族不应含单独的西文字体 gw-latin：{list:?}"
            );
        }
    }

    /// 预览的西文数字与 PDF 同一套配方：族首挂哪支拉丁字体。
    #[test]
    fn preview_families_follow_the_latin_recipe() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return;
        }
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {});
        let definitions = ctx.fonts(|fonts| fonts.definitions().clone());
        let head = |family: &str| {
            definitions
                .families
                .get(&egui::FontFamily::Name(family.into()))
                .and_then(|list| list.first().cloned())
                .unwrap_or_default()
        };
        let simsun = crate::portable_runtime::SIMSUN_LATIN_SUBSET_FILE;
        for (family, expected) in [
            // 仿宋、楷体是合成字体，族首就是它自己，不挂子集。
            (theme::FONT_FANGSONG, theme::FONT_FANGSONG),
            (theme::FONT_KAITI, theme::FONT_KAITI),
            (theme::FONT_SONGTI, simsun),
            (theme::FONT_RESEARCH_SONG, "gw-termes-regular"),
            (theme::FONT_RESEARCH_KAI, "gw-termes-regular"),
            (theme::FONT_RESEARCH_HEI_PLAIN, "gw-termes-regular"),
            (theme::FONT_RESEARCH_HEI, "gw-termes-bold"),
            (theme::FONT_RESEARCH_BIAOSONG, "gw-termes-bold"),
        ] {
            assert_eq!(head(family), expected, "{family}");
        }
        // 黑体、小标宋不挂子集。
        for family in [theme::FONT_HEITI, theme::FONT_BIAOSONG] {
            assert!(!head(family).starts_with("GW"), "{family}");
        }
        // 研究报告的弯引号、破折号归中文字体（与 PDF 的 latin-in-cjk 一致）：在研究报告
        // 宋体族里排出来，与单用方正书宋同宽；拉丁字母则来自 Termes，宽度不同。
        let song_list = definitions
            .families
            .get(&egui::FontFamily::Name(theme::FONT_RESEARCH_SONG.into()))
            .unwrap()
            .clone();
        let mut probe = definitions.clone();
        probe.families.insert(
            egui::FontFamily::Name("cjk-only".into()),
            vec![song_list[1].clone()],
        );
        let ctx = egui::Context::default();
        ctx.set_fonts(probe);
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {});
        let width = |text: &str, family: &str| {
            let font = egui::FontId::new(20.0, egui::FontFamily::Name(family.into()));
            ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(text.into(), font, egui::Color32::BLACK)
                    .size()
                    .x
            })
        };
        for shared in ["“", "”", "—", "…"] {
            assert_eq!(
                width(shared, theme::FONT_RESEARCH_SONG),
                width(shared, "cjk-only"),
                "{shared} 应由中文字体出"
            );
        }
        assert_ne!(
            width("Wax", theme::FONT_RESEARCH_SONG),
            width("Wax", "cjk-only"),
            "拉丁字母应由 Termes 出"
        );
    }

    #[test]
    fn image_block_falls_back_to_placeholder_without_panicking() {
        // 文件缺失、路径非法、PDF 三种情况都走占位卡片，且不 panic。
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let available = 1000.0;
        let metrics = Metrics::new(available, Some(1.0));
        for (alt, src) in [
            ("缺失图", "images/20260809_120000_不存在的.png"),
            ("穿越", "../etc/passwd"),
            ("PDF 附件", "images/20260809_120000_扫描件.pdf"),
        ] {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(available, 1200.0),
                )),
                ..Default::default()
            };
            let _ = crate::test_support::run_ui(&ctx, raw, |ui| {
                let mut counters = [0usize; 4];
                content_block(
                    ui,
                    &metrics,
                    &MarkdownBlock::Image {
                        alt: alt.to_string(),
                        src: src.to_string(),
                    },
                    &mut counters,
                    false,
                    &crate::models::NumberingConfig::default(),
                    None,
                );
            });
        }
    }

    #[test]
    fn image_block_loads_texture_after_background_decode() {
        // content_block 的 Image 块：后台线程解码完成后，纹理应可加载（Ready）。
        let ctx = egui::Context::default();
        theme::configure_icons(&ctx);
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let _root = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(_root.path().to_path_buf()));
        let dir = crate::images::image_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let name = format!("gw_diag_{}.png", std::process::id());
        let img_path = dir.join(&name);
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            100,
            50,
            image::Rgba([255, 0, 0, 255]),
        ))
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
        crate::images::write_image_file(&img_path, &cursor.into_inner()).unwrap();
        let src = format!("images/{name}");
        let metrics = Metrics::new(1000.0, Some(1.0));
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 1200.0),
            )),
            ..Default::default()
        };
        let _ = crate::test_support::run_ui(&ctx, raw.clone(), |ui| {
            let mut counters = [0usize; 4];
            content_block(
                ui,
                &metrics,
                &MarkdownBlock::Image {
                    alt: "图".into(),
                    src: src.clone(),
                },
                &mut counters,
                false,
                &crate::models::NumberingConfig::default(),
                None,
            );
        });
        // 后台线程解码需要时间与后续帧推进；等解码完成后重查。
        std::thread::sleep(std::time::Duration::from_millis(500));
        let uri = format!("bytes://{src}@{}", crate::images::stamp(&src));
        let mut result = ctx.try_load_texture(
            &uri,
            egui::TextureOptions::default(),
            egui::load::SizeHint::default(),
        );
        if matches!(result, Ok(egui::load::TexturePoll::Pending { .. })) {
            let _ = crate::test_support::run_ui(&ctx, raw, |_| {});
            result = ctx.try_load_texture(
                &uri,
                egui::TextureOptions::default(),
                egui::load::SizeHint::default(),
            );
        }
        let _ = std::fs::remove_file(&img_path);
        crate::storage::set_test_config_dir(None);
        match result {
            Ok(egui::load::TexturePoll::Ready { texture }) => {
                assert!(texture.size.x > 0.0 && texture.size.y > 0.0);
            }
            Ok(egui::load::TexturePoll::Pending { .. }) => {
                panic!("图片纹理应在多帧后加载完成，但仍 Pending");
            }
            Err(error) => {
                panic!("图片纹理加载失败：{error:?}");
            }
        }
    }

    #[test]
    fn official_preview_loads_image_texture() {
        // 完整走 official_preview：构造含图片的公文，多帧渲染后纹理应可加载。
        let ctx = egui::Context::default();
        theme::configure_icons(&ctx);
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let _root = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(_root.path().to_path_buf()));
        let dir = crate::images::image_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let name = format!("gw_diag2_{}.png", std::process::id());
        let img_path = dir.join(&name);
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            200,
            100,
            image::Rgba([0, 0, 255, 255]),
        ))
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
        crate::images::write_image_file(&img_path, &cursor.into_inner()).unwrap();
        let src = format!("images/{name}");
        let markdown = format!("# 关于测试的函\n\n正文。\n\n![示意图]({src})\n\n特此函告。");
        let input = draft(TemplateKind::OfficialLetter);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 2000.0),
            )),
            ..Default::default()
        };
        for _ in 0..3 {
            let _ = crate::test_support::run_ui(&ctx, raw.clone(), |ui| {
                let _ = official_preview(
                    ui,
                    &input,
                    &UnitDisplay::new(&[]),
                    &markdown,
                    PreviewScale::default(),
                    None,
                    false,
                    &crate::models::NumberingConfig::default(),
                    false,
                    &crate::visual_diff::ElementMarks::default(),
                );
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        let uri = format!("bytes://{src}@{}", crate::images::stamp(&src));
        let result = ctx.try_load_texture(
            &uri,
            egui::TextureOptions::default(),
            egui::load::SizeHint::default(),
        );
        let _ = std::fs::remove_file(&img_path);
        crate::storage::set_test_config_dir(None);
        match result {
            Ok(egui::load::TexturePoll::Ready { texture }) => {
                assert!(texture.size.x > 0.0 && texture.size.y > 0.0);
            }
            Ok(egui::load::TexturePoll::Pending { .. }) => {
                panic!("official_preview 中图片纹理应加载完成，但仍 Pending");
            }
            Err(error) => {
                panic!("official_preview 中图片纹理加载失败：{error:?}");
            }
        }
    }

    #[test]
    fn official_preview_draws_image_with_finite_size() {
        // 回归测试：含图片的公文在滚动区内渲染时，图片必须绘制为尺寸有限的
        // 带纹理矩形（旧实现默认 ImageFit::Fraction 在滚动区把高算成无穷大，
        // tessellate 后画面损坏，正是用户看不到图片的原因）。
        let ctx = egui::Context::default();
        theme::configure_icons(&ctx);
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let _root = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(_root.path().to_path_buf()));
        let dir = crate::images::image_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let name = format!("gw_diag3_{}.png", std::process::id());
        let img_path = dir.join(&name);
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            200,
            100,
            image::Rgba([0, 255, 0, 255]),
        ))
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
        crate::images::write_image_file(&img_path, &cursor.into_inner()).unwrap();
        let src = format!("images/{name}");
        let markdown = format!("# 关于测试的函\n\n正文。\n\n![示意图]({src})\n\n特此函告。");
        let input = draft(TemplateKind::OfficialLetter);
        let uri = format!("bytes://{src}@{}", crate::images::stamp(&src));
        let mut states = Vec::new();
        for frame in 0..4 {
            let full = crate::test_support::run_ui(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 2000.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    // 与真实 markdown_render 一致：official_preview 在滚动区内渲染，
                    // 滚动方向的 available_size 是无穷大，正是旧实现的崩溃点。
                    egui::ScrollArea::both().show(ui, |ui| {
                        let _ = official_preview(
                            ui,
                            &input,
                            &UnitDisplay::new(&[]),
                            &markdown,
                            PreviewScale::default(),
                            None,
                            false,
                            &crate::models::NumberingConfig::default(),
                            false,
                            &crate::visual_diff::ElementMarks::default(),
                        );
                    });
                },
            );
            let state = ctx
                .try_load_texture(
                    &uri,
                    egui::TextureOptions::default(),
                    egui::load::SizeHint::default(),
                )
                .map(|poll| match poll {
                    egui::load::TexturePoll::Ready { .. } => "ready".to_string(),
                    egui::load::TexturePoll::Pending { .. } => "pending".to_string(),
                })
                .unwrap_or_else(|e| format!("err({e:?})"));
            let textured_rects = full
                .shapes
                .iter()
                .filter(|clipped| {
                    matches!(
                        &clipped.shape,
                        egui::epaint::Shape::Rect(rect)
                            if rect.fill_texture_id() != egui::TextureId::default()
                    )
                })
                .count();
            // 图片矩形必须尺寸有限（旧实现把高算成无穷大，tessellate 后画面损坏）。
            let finite_tex_rects = full
                .shapes
                .iter()
                .filter(|clipped| {
                    matches!(
                        &clipped.shape,
                        egui::epaint::Shape::Rect(rect)
                            if rect.fill_texture_id() != egui::TextureId::default()
                                && rect.rect.width().is_finite()
                                && rect.rect.height().is_finite()
                                && rect.rect.height() > 0.0
                                && rect.rect.height() < 10000.0
                    )
                })
                .count();
            states.push(format!(
                "frame{frame}:{state}:tex_rects={textured_rects}:finite_tex_rects={finite_tex_rects}"
            ));
            if frame == 0 {
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
        }
        let _ = std::fs::remove_file(&img_path);
        crate::storage::set_test_config_dir(None);
        // 文件存在期间（循环内），图片应真正绘制：出现尺寸有限的带纹理矩形。
        // （旧实现把图片高度算成无穷大，tessellate 后画面损坏，正是用户看不到图的原因。）
        assert!(
            states
                .iter()
                .any(|s| s.contains(":finite_tex_rects=") && !s.ends_with("finite_tex_rects=0")),
            "图片应绘制尺寸有限的带纹理矩形：{states:?}"
        );
    }

    /// 判定「需要横页」的宽表（与 `export::table` 的单测同一夹具）。
    fn wide_table_markdown_row() -> String {
        "| 序号 | 事项类别 | 事项名称 | 存在问题 | 整改措施 | 责任部门 | 完成时限 | 当前状态 |\n\
         | --- | --- | --- | --- | --- | --- | --- | --- |\n\
         | 1 | 线上办理 | 行政备案事项 | 移动端部分页面显示不完整，申请人无法正常上传附件。 | 优化移动端页面适配，增加格式和大小提示并开展测试。 | 技术保障部门 | 2026年8月12日 | 已完成 |"
            .to_string()
    }

    /// 纸面几何切入横向附件页再还原：横纸按 210/297 压缩到与竖页同宽（更矮），
    /// 版心、边距、字号随缩放一起缩；`landscape`（整份横排）标志不动。
    #[test]
    fn attachment_landscape_geometry_swaps_and_restores() {
        let mut metrics = Metrics::new(1000.0, Some(1.0));
        let portrait_content = metrics.content;
        let portrait_page = metrics.page;
        let portrait_scale = metrics.scale;
        let saved = metrics.enter_attachment_landscape();
        let mm = |value: f32| value * 72.0 / 25.4 * PT;
        // 横纸（297mm 宽）压缩后应与竖页（210mm 宽）同宽。
        assert!(
            (metrics.page - portrait_page).abs() < mm(1.0),
            "横页附件纸应压缩到与竖页同宽"
        );
        assert!(
            metrics.page_height < portrait_page * 0.75,
            "横页附件纸应更矮：{}",
            metrics.page_height / (72.0 / 25.4 * PT)
        );
        assert!(
            (metrics.content - mm(225.0 * 210.0 / 297.0)).abs() < mm(1.0),
            "横页附件版心应随压缩等比缩小"
        );
        assert!(
            (metrics.margin_left - mm(35.0 * 210.0 / 297.0)).abs() < mm(1.0),
            "横页附件左边距应随压缩等比缩小"
        );
        assert!(
            (metrics.margin_top - mm(28.0 * 210.0 / 297.0)).abs() < mm(1.0),
            "横页附件上边距应随压缩等比缩小"
        );
        assert!(
            (metrics.scale - portrait_scale * 210.0 / 297.0).abs() < 1e-4,
            "横页附件缩放应乘 210/297"
        );
        assert!(
            !metrics.landscape,
            "`landscape` 仍表示整份横排，不应被附件切换"
        );
        metrics.leave_attachment_landscape(saved);
        assert!(
            (metrics.content - portrait_content).abs() < 0.01,
            "还原后版心应回到竖页值"
        );
        assert!(
            (metrics.scale - portrait_scale).abs() < 1e-6,
            "还原后缩放应复原"
        );
        assert!(metrics.page < metrics.page_height, "还原后纸应回到竖放");
    }

    fn preview_paper_output(input: &DraftInput, markdown: &str) -> egui::FullOutput {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        crate::test_support::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 4000.0),
                )),
                ..Default::default()
            },
            |ui| {
                official_preview(
                    ui,
                    input,
                    &UnitDisplay::new(&[]),
                    markdown,
                    PreviewScale::zoom(Some(1.0)),
                    None,
                    false,
                    &crate::models::NumberingConfig::default(),
                    false,
                    &crate::visual_diff::ElementMarks::default(),
                );
            },
        )
    }

    /// 渲染一帧公文预览，返回所有纸面（白底矩形）的宽高（毫米）。
    fn paper_sizes_mm(input: &DraftInput, markdown: &str) -> Vec<(f32, f32)> {
        let output = preview_paper_output(input, markdown);
        let to_mm = |px: f32| px / (72.0 / 25.4 * PT);
        fn collect(
            shape: &egui::epaint::Shape,
            out: &mut Vec<(f32, f32)>,
            to_mm: &impl Fn(f32) -> f32,
        ) {
            match shape {
                egui::epaint::Shape::Rect(rect)
                    if rect.fill == theme::paper::bg() && rect.rect.is_positive() =>
                {
                    out.push((to_mm(rect.rect.width()), to_mm(rect.rect.height())));
                }
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out, to_mm);
                    }
                }
                _ => {}
            }
        }
        let mut sizes = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut sizes, &to_mm);
        }
        sizes
    }

    /// 宽表附件：预览里这份附件应画成横纸但压缩到与竖页同宽、高度等比变矮
    /// （210/297），整篇预览一个缩放级别；窄表附件与正文仍是普通竖页。
    #[test]
    fn wide_table_attachment_renders_on_a_compressed_landscape_sheet() {
        let input = draft(TemplateKind::OfficialLetter);
        let wide = format!(
            "# 关于报送整改情况的函\n\n<!-- [正文] -->\n\n现将整改情况函告如下。\n\n<!-- [附件] -->\n\n# 问题整改清单\n\n{}",
            wide_table_markdown_row()
        );
        let sizes = paper_sizes_mm(&input, &wide);
        // 横纸压缩后与竖页同宽（210mm），高度 210×210/297 ≈ 148.5mm，明显更矮。
        assert!(
            sizes
                .iter()
                .any(|(width, height)| (width - 210.0).abs() < 2.0
                    && (height - 210.0 * 210.0 / 297.0).abs() < 5.0),
            "宽表附件应是压缩后的横纸（同宽、更矮）：{sizes:?}"
        );
        assert!(
            sizes
                .iter()
                .any(|(width, height)| (width - 210.0).abs() < 2.0 && *height > 200.0),
            "正文纸应是与横页同宽的竖纸：{sizes:?}"
        );
        assert!(
            sizes.iter().all(|(width, _)| (width - 210.0).abs() < 2.0),
            "整篇预览的纸应统一宽度：{sizes:?}"
        );

        // 对照：窄表附件不转横，两张纸同宽同高。
        let narrow = "# 关于报送整改情况的函\n\n<!-- [正文] -->\n\n现将整改情况函告如下。\n\n<!-- [附件] -->\n\n# 问题整改清单\n\n| 序号 | 状态 |\n| --- | --- |\n| 1 | 已完成 |";
        let sizes = paper_sizes_mm(&input, narrow);
        assert!(
            sizes
                .iter()
                .all(|(width, height)| (width - 210.0).abs() < 2.0 && *height > 200.0),
            "窄表附件不应转横：{sizes:?}"
        );
    }

    /// 横向附件之后的公函版记独占竖页，并位于纸面下方。
    #[test]
    fn letter_record_after_landscape_attachment_uses_a_portrait_page_bottom() {
        let input = draft(TemplateKind::OfficialLetter);
        let markdown = format!(
            "# 关于报送整改情况的函\n\n现将整改情况函告如下。\n\n<!-- [附件] -->\n\n# 问题整改清单\n\n{}",
            wide_table_markdown_row()
        );
        let sizes = paper_sizes_mm(&input, &markdown);
        assert_eq!(
            sizes.len(),
            3,
            "正文、横向附件、竖向版记各一张纸：{sizes:?}"
        );
        assert!((sizes[2].0 - 210.0).abs() < 2.0);
        assert!(
            (sizes[2].1 - 297.0).abs() < 2.0,
            "版记页应为完整 A4：{sizes:?}"
        );

        let output = preview_paper_output(&input, &markdown);
        let mut papers = Vec::new();
        let mut copies = Vec::new();
        fn collect(
            shape: &egui::Shape,
            papers: &mut Vec<egui::Rect>,
            copies: &mut Vec<egui::Pos2>,
        ) {
            match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::paper::bg() && rect.rect.is_positive() =>
                {
                    papers.push(rect.rect);
                }
                egui::Shape::Text(text) if text.galley.job.text.contains("共印") => {
                    copies.push(text.pos);
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, papers, copies);
                    }
                }
                _ => {}
            }
        }
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut papers, &mut copies);
        }
        assert_eq!(copies.len(), 1, "版记只能出现一次");
        let page = papers.last().unwrap();
        assert!(page.contains(copies[0]), "版记应位于最后的竖页内");
        assert!(
            copies[0].y > page.top() + page.height() * 0.75,
            "版记应贴近页底"
        );

        let narrow = markdown.replace(&wide_table_markdown_row(), "附件内容。");
        assert_eq!(
            paper_sizes_mm(&input, &narrow).len(),
            2,
            "竖向附件不另起版记页"
        );
        let multiple = format!("{markdown}\n\n<!-- [附件] -->\n\n# 补充说明\n\n附件内容。");
        assert_eq!(
            paper_sizes_mm(&input, &multiple).len(),
            3,
            "仅最后一份附件为横页时才另起版记页"
        );
    }

    #[test]
    #[ignore = "生成横向附件之后的版记预览样张"]
    fn letter_record_landscape_preview_sample() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let size = egui::vec2(1000.0, 3200.0);
        let input = draft(TemplateKind::OfficialLetter);
        let markdown = format!(
            "# 关于报送整改情况的函\n\n现将整改情况函告如下。\n\n<!-- [附件] -->\n\n# 问题整改清单\n\n{}",
            wide_table_markdown_row()
        );
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| {
                official_preview(
                    ui,
                    &input,
                    &UnitDisplay::new(&[]),
                    &markdown,
                    PreviewScale::zoom(Some(1.0)),
                    None,
                    false,
                    &crate::models::NumberingConfig::default(),
                    false,
                    &crate::visual_diff::ElementMarks::default(),
                );
            },
        );
        crate::ui_snapshot::Canvas::default().render(
            &ctx,
            output,
            size,
            egui::Color32::from_gray(210),
            std::path::Path::new("tmp/preview-samples/letter-record-after-landscape.png"),
        );
    }

    /// 整份横排时导出不逐个判定附件转横（附件直接接排在横页上），预览照抄：
    /// 所有纸都是横的，不因附件里的宽表再切一次几何。
    #[test]
    fn landscape_document_keeps_attachments_on_its_own_sheets() {
        let mut input = draft(TemplateKind::PlainDocument);
        input.profile.landscape = true;
        let wide = format!(
            "# 关于报送整改情况的函\n\n<!-- [正文] -->\n\n现将整改情况函告如下。\n\n<!-- [附件] -->\n\n# 问题整改清单\n\n{}",
            wide_table_markdown_row()
        );
        let sizes = paper_sizes_mm(&input, &wide);
        assert!(!sizes.is_empty());
        assert!(
            sizes.iter().all(|(width, _)| (width - 297.0).abs() < 2.0),
            "整份横排时全部纸都应是横向 A4：{sizes:?}"
        );
    }
}
