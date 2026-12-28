//! 主标题、附件标题与居中表格格的排布，与导出同一套判定（`export::title`）：
//! 超出一行 1–2 个字宽时横向压扁字形保持单行，超出更多时按分词在词边界均衡换行。
//!
//! 判定只看纯文字与宽度，预览与导出调同一个函数、用同一份宽度（标题取版心，
//! 表格取导出的智能列宽 twip），因此分几行、断在哪、压不压与 Word/PDF 一致。
//!
//! egui 的字体没有横向缩放，压缩靠排好之后把 galley 的横坐标整体乘上比例
//! （[`squeeze`]）：字形、底色、花脸稿标记、点击命中都读同一份 galley，一起变窄。

use super::Metrics;
use super::layout::{
    job, layout, mark_gutter_rows, place, push_galley_tints, row_spans, text_format,
};
use super::marks;
use crate::export::{self, title};
use crate::theme;
use eframe::egui::{self, Align};
use std::collections::HashMap;
use std::sync::Arc;

/// 一段文字排进预览前的整理结果。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fit {
    /// 原样文字（可带花脸稿哨兵、表格格里的行内标记）；换行方案已用 `\n` 接好各行。
    pub(crate) text: String,
    /// 横向缩放，1.0 为原宽。
    pub(crate) scale: f32,
    /// true 表示 text 已是自动均衡折行剥好的纯文本（只带哨兵），渲染时不再解析行内标记。
    pub(crate) plain_lines: bool,
}

impl Fit {
    fn from_plan(marked: &str, plan: &title::TitlePlan, scale_percent: usize) -> Self {
        match plan {
            title::TitlePlan::SingleLine => Self::plain(marked),
            title::TitlePlan::Compressed => Self {
                text: marked.to_string(),
                scale: scale_percent as f32 / 100.0,
                plain_lines: false,
            },
            title::TitlePlan::Wrapped(lines) => Self {
                text: export::redline_slice_lines(marked, lines).join("\n"),
                scale: 1.0,
                plain_lines: false,
            },
        }
    }

    fn from_layout(marked: &str, layout: &title::TitleLayout) -> Self {
        if layout.lines.len() > 1 {
            return Self {
                text: export::redline_slice_lines(marked, &layout.lines).join("\n"),
                scale: 1.0,
                plain_lines: false,
            };
        }
        if layout.scale_percent < 100 {
            return Self {
                text: marked.to_string(),
                scale: layout.scale_percent as f32 / 100.0,
                plain_lines: false,
            };
        }
        Self::plain(marked)
    }

    fn plain(text: &str) -> Self {
        Self {
            text: text.to_string(),
            scale: 1.0,
            plain_lines: false,
        }
    }

    pub(crate) fn compressed(&self) -> bool {
        self.scale < 1.0
    }
}

/// 公文主标题、附件标题：二号字排满版心宽（横页按横向版心宽）。`marked` 是带
/// 哨兵的纯文本（见 [`marks::plain_keep_marks`]），哨兵不占版面，判定前先滤掉。
pub(crate) fn document_title(ctx: &egui::Context, marked: &str, landscape: bool) -> Fit {
    let key = if landscape {
        "title-landscape"
    } else {
        "title"
    };
    cached(ctx, (key, marked), || {
        let plain = export::strip_redline(marked);
        let plan = title::title_plan(&plain, title::document_chars_per_line(landscape));
        Fit::from_plan(
            marked,
            &plan,
            title::document_compressed_scale_percent(&plain, landscape),
        )
    })
}

/// 研究报告「公文格式」正文首页主标题：与普通公文主标题同一套排布（小标宋
/// 二号、竖页 156mm 版心，超出一行 1–2 字横向压缩，再多按词均衡换行），行内
/// 公式与封面题名一样整个不拆。
pub(crate) fn research_official_title(ctx: &egui::Context, marked: &str) -> Fit {
    cached(ctx, ("research-official-title", marked), || {
        let plain = export::strip_redline(marked);
        let layout = title::official_report_title_layout(&plain);
        Fit::from_layout(marked, &layout)
    })
}

/// 红头呈批件首页标题：小二号，只占批示栏左侧的窄栏。
pub(crate) fn red_approval_title(ctx: &egui::Context, marked: &str) -> Fit {
    cached(ctx, ("red-title", marked), || {
        let plain = export::strip_redline(marked);
        let plan = title::title_plan(&plain, title::red_approval_chars_per_line());
        let scale = title::compressed_scale_percent_for(
            &plain,
            title::RED_APPROVAL_TITLE_WIDTH_PT,
            title::RED_APPROVAL_TITLE_SIZE_PT,
        );
        Fit::from_plan(marked, &plan, scale)
    })
}

/// 表格格：判定见 [`export::table::cell_plan`]，与 Word、PDF 同一条——写了 `<br>`
/// 的格按手写的行分，居中格压缩或均衡换行，其余原样返回。
pub(crate) fn table_cell(
    ctx: &egui::Context,
    cell: &str,
    alignment: export::table::ColumnAlignment,
    is_name: bool,
    width_twips: usize,
) -> Fit {
    cached(
        ctx,
        ("cell", cell, alignment as u8, is_name, width_twips),
        || match export::table::cell_plan(cell, alignment, is_name, width_twips) {
            export::table::CellPlan::Plain => Fit::plain(cell),
            export::table::CellPlan::Compressed(percent) => Fit {
                text: cell.to_string(),
                scale: percent as f32 / 100.0,
                plain_lines: false,
            },
            export::table::CellPlan::Lines(lines) => Fit::plain(&lines.join("\n")),
            export::table::CellPlan::PlainLines(lines) => Fit {
                text: lines.join("\n"),
                scale: 1.0,
                plain_lines: true,
            },
        },
    )
}

/// 缓存条目上限：表格每个居中格一条，超过就整个清掉重来。
const CACHE_LIMIT: usize = 2048;

/// 分词断行要跑 jieba，预览每帧都重画看得见的标题与表格，按内容缓存判定结果。
fn cached(ctx: &egui::Context, key: impl std::hash::Hash, compute: impl FnOnce() -> Fit) -> Fit {
    let key = super::memo::key(key);
    let id = egui::Id::unique("gw-preview-fit");
    if let Some(fit) = ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<HashMap<u64, Arc<Fit>>>(id)
            .get(&key)
            .cloned()
    }) {
        return (*fit).clone();
    }
    let fit = compute();
    ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<HashMap<u64, Arc<Fit>>>(id);
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, Arc::new(fit.clone()));
    });
    fit
}

/// 把排好的 galley 横向压到 `scale` 倍（字高不变），以 galley 的 x = 0 为不动点：
/// 居中排版时那正是中线，压完仍然居中。
pub(crate) fn squeeze(galley: Arc<egui::Galley>, scale: f32) -> Arc<egui::Galley> {
    if scale >= 1.0 {
        return galley;
    }
    let mut galley = Arc::unwrap_or_clone(galley);
    for placed in &mut galley.rows {
        placed.pos.x *= scale;
        let row = Arc::make_mut(&mut placed.row);
        row.size.x *= scale;
        for glyph in &mut row.glyphs {
            glyph.pos.x *= scale;
            glyph.advance_width *= scale;
            glyph.uv_rect.offset.x *= scale;
            glyph.uv_rect.size.x *= scale;
        }
        for vertex in &mut row.visuals.mesh.vertices {
            vertex.pos.x *= scale;
        }
        squeeze_rect(&mut row.visuals.mesh_bounds, scale);
    }
    squeeze_rect(&mut galley.rect, scale);
    squeeze_rect(&mut galley.mesh_bounds, scale);
    Arc::new(galley)
}

fn squeeze_rect(rect: &mut egui::Rect, scale: f32) {
    rect.min.x *= scale;
    rect.max.x *= scale;
}

/// 按排布结果把一段带哨兵的文字排成居中 galley：换行方案各行已由 `\n` 分开；
/// 压缩方案先不限宽排成一行（按 `width` 排会被折成两行），再横向压扁。
pub(crate) fn centered_galley(
    ui: &egui::Ui,
    metrics: &Metrics,
    fit: &Fit,
    format: egui::TextFormat,
    width: f32,
) -> Arc<egui::Galley> {
    let mut job = job(if fit.compressed() {
        f32::INFINITY
    } else {
        width
    });
    job.halign = Align::Center;
    marks::append_marked_text(&mut job, metrics, &fit.text, format);
    squeeze(layout(ui, job), fit.scale)
}

/// 公文主标题、附件标题：小标宋二号，相对版心居中，排布见 [`document_title`]。
pub(crate) fn title_block(ui: &mut egui::Ui, metrics: &Metrics, marked: &str) {
    let fit = document_title(ui.ctx(), marked, metrics.landscape);
    let format = text_format(
        metrics.font(theme::FONT_BIAOSONG, super::TITLE_PT),
        metrics.line,
    );
    let galley = centered_galley(ui, metrics, &fit, format, metrics.content);
    let height = galley.size().y;
    let rows = row_spans(&galley);
    // 与 `line_block` 居中分支一样直接画在版心正中，每一行都相对版心宽居中。
    place(ui, metrics, height, |painter, rect| {
        let origin = egui::pos2(rect.left() + metrics.content / 2.0, rect.top());
        push_galley_tints(metrics, &galley, origin);
        marks::paint_galley_marks(painter, metrics, origin, &galley);
        painter.galley(origin, galley, theme::paper::ink());
        mark_gutter_rows(metrics, rect, &rows);
    });
}

/// 研究报告「公文格式」正文首页主标题：小标宋二号，居中，排布见
/// [`research_official_title`]；含行内公式时公式占位随整行一起横向压缩。
pub(crate) fn research_official_title_block(ui: &mut egui::Ui, metrics: &Metrics, marked: &str) {
    let fit = research_official_title(ui.ctx(), marked);
    let font = metrics.font(theme::FONT_BIAOSONG, super::TITLE_PT);
    if super::math_flow::has_math(&fit.text) {
        let width = if fit.compressed() {
            f32::INFINITY
        } else {
            metrics.content
        };
        let style = super::math_flow::FlowStyle::block(
            (font.clone(), font),
            super::TITLE_PT,
            metrics.line,
            width,
            None,
        );
        let mut job = job(width);
        job.halign = Align::Center;
        let mut bold_ranges = Vec::new();
        let slots = super::math_flow::append_with_math(
            ui,
            metrics,
            &mut job,
            &fit.text,
            &style,
            &mut bold_ranges,
        );
        let galley = squeeze(layout(ui, job), fit.scale);
        let height = galley.size().y;
        let rows = row_spans(&galley);
        place(ui, metrics, height, |painter, rect| {
            let origin = egui::pos2(rect.left() + metrics.content / 2.0, rect.top());
            push_galley_tints(metrics, &galley, origin);
            marks::paint_galley_marks(painter, metrics, origin, &galley);
            painter.galley(origin, galley.clone(), theme::paper::ink());
            super::math_flow::paint_slots_scaled(
                painter, metrics, origin, &galley, &slots, fit.scale,
            );
            mark_gutter_rows(metrics, rect, &rows);
        });
        return;
    }
    let format = text_format(font, metrics.line);
    let galley = centered_galley(ui, metrics, &fit, format, metrics.content);
    let height = galley.size().y;
    let rows = row_spans(&galley);
    place(ui, metrics, height, |painter, rect| {
        let origin = egui::pos2(rect.left() + metrics.content / 2.0, rect.top());
        push_galley_tints(metrics, &galley, origin);
        marks::paint_galley_marks(painter, metrics, origin, &galley);
        painter.galley(origin, galley, theme::paper::ink());
        mark_gutter_rows(metrics, rect, &rows);
    });
}

/// 公文副标题：正文字号楷体、靠右贴版心右沿，不做横向压缩；保留花脸稿标注。
/// 调用方负责排主标题与画完后的空一行间距。
pub(crate) fn subtitle_block(ui: &mut egui::Ui, metrics: &Metrics, text: &str) {
    let mut job = job(metrics.content);
    job.halign = Align::Max;
    marks::append_marked_text(
        &mut job,
        metrics,
        text,
        text_format(
            metrics.font(theme::FONT_KAITI, metrics.body_pt),
            metrics.line,
        ),
    );
    let galley = layout(ui, job);
    let height = galley.size().y;
    let rows = row_spans(&galley);
    place(ui, metrics, height, |painter, rect| {
        let origin = egui::pos2(rect.left() + metrics.content, rect.top());
        push_galley_tints(metrics, &galley, origin);
        marks::paint_galley_marks(painter, metrics, origin, &galley);
        painter.galley(origin, galley, theme::paper::ink());
        mark_gutter_rows(metrics, rect, &rows);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn galley_of(ctx: &egui::Context, text: &str, halign: Align) -> Arc<egui::Galley> {
        let mut job = job(f32::INFINITY);
        job.halign = halign;
        job.append(
            text,
            0.0,
            text_format(egui::FontId::proportional(22.0), 28.0),
        );
        ctx.fonts_mut(|fonts| fonts.layout_job(job))
    }

    #[test]
    fn long_titles_break_at_the_same_words_as_the_export() {
        let ctx = egui::Context::default();
        let text = "关于进一步加强全市基层治理体系和治理能力现代化建设的实施方案";
        let fit = document_title(&ctx, text, false);
        let title::TitlePlan::Wrapped(lines) = title::title_plan(text, title::chars_per_line())
        else {
            panic!("应分行");
        };
        assert_eq!(fit.text, lines.join("\n"));
        assert_eq!(fit.scale, 1.0);
    }

    #[test]
    fn a_small_overflow_is_squeezed_onto_one_line() {
        let ctx = egui::Context::default();
        let text = "一二三四五六七八九十一二三四五六七八九十一";
        let fit = document_title(&ctx, text, false);
        assert_eq!(fit.text, text);
        assert_eq!(
            fit.scale,
            title::document_compressed_scale_percent(text, false) as f32 / 100.0
        );
        assert!(fit.compressed());
    }

    #[test]
    fn research_official_titles_follow_the_document_title_layout() {
        let ctx = egui::Context::default();
        let compressed = "一二三四五六七八九十一二三四五六七八九十一";
        let fit = research_official_title(&ctx, compressed);
        assert_eq!(fit.text, compressed);
        assert_eq!(
            fit.scale,
            title::document_compressed_scale_percent(compressed, false) as f32 / 100.0
        );
        assert!(fit.compressed());

        let long = "关于转发国家互联网信息办公室有关网络安全和信息化工作重点任务实施方案的通知";
        let fit = research_official_title(&ctx, long);
        let title::TitlePlan::Wrapped(lines) = title::title_plan(long, title::chars_per_line())
        else {
            panic!("长标题应换行");
        };
        assert_eq!(fit.text, lines.join("\n"));
        assert_eq!(fit.scale, 1.0);

        let math =
            "关于加快构建全市一体化算力网络体系推动高质量发展的若干建议$\\sum_{i=1}^{n} x_i$";
        let fit = research_official_title(&ctx, math);
        assert_eq!(fit.text.replace('\n', ""), math);
        assert!(fit.text.contains('\n'));
        assert!(super::super::math_flow::has_math(&fit.text));
    }

    #[test]
    fn redline_sentinels_stay_on_their_lines_and_do_not_count_as_width() {
        let ctx = egui::Context::default();
        let plain = "关于进一步加强全市基层治理体系和治理能力现代化建设的实施方案";
        // 「关于」之后整段是新增：哨兵跨过断行处，各行拼回去仍是原文。
        let marked = format!("关于{}", export::mark_added(&plain["关于".len()..]));
        let fit = document_title(&ctx, &marked, false);
        assert_eq!(export::strip_redline(&fit.text).replace('\n', ""), plain);
        assert!(fit.text.contains('\n'));
    }

    #[test]
    fn short_titles_and_cells_are_left_alone() {
        let ctx = egui::Context::default();
        assert_eq!(
            document_title(&ctx, "重点工作通知", false),
            Fit::plain("重点工作通知")
        );
        // 姓名格、加粗格不参与。
        let long = "国家发展和改革委员会办公厅综合司";
        let center = export::table::ColumnAlignment::Center;
        assert_eq!(table_cell(&ctx, long, center, true, 1500), Fit::plain(long));
        let bold = format!("**{long}**");
        assert_eq!(
            table_cell(&ctx, &bold, center, false, 1500),
            Fit::plain(&bold)
        );
        assert_ne!(
            table_cell(&ctx, long, center, false, 1500),
            Fit::plain(long)
        );
        // 靠左的格不压缩、不自动断行。
        let left = export::table::ColumnAlignment::Left;
        assert_eq!(table_cell(&ctx, long, left, false, 1500), Fit::plain(long));
    }

    #[test]
    fn manual_cell_breaks_become_lines_in_every_alignment() {
        let ctx = egui::Context::default();
        for alignment in [
            export::table::ColumnAlignment::Left,
            export::table::ColumnAlignment::Center,
            export::table::ColumnAlignment::Right,
        ] {
            assert_eq!(
                table_cell(&ctx, "张某<br>电话：12345678", alignment, false, 9000),
                Fit::plain("张某\n电话：12345678")
            );
        }
        // 姓名格写了 `<br>` 也按手写的行分。
        assert_eq!(
            table_cell(
                &ctx,
                "张三<br>李四",
                export::table::ColumnAlignment::Center,
                true,
                9000
            )
            .text,
            "张三\n李四"
        );
    }

    #[test]
    fn squeezing_narrows_every_coordinate_around_the_center() {
        let ctx = egui::Context::default();
        let _ = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {});
        let galley = galley_of(&ctx, "Squeeze the glyphs", Align::Center);
        let squeezed = squeeze(galley.clone(), 0.8);
        assert!((squeezed.rect.width() - galley.rect.width() * 0.8).abs() < 0.01);
        assert!((squeezed.rect.center().x - galley.rect.center().x * 0.8).abs() < 0.01);
        assert_eq!(squeezed.rect.height(), galley.rect.height());
        let (before, after) = (&galley.rows[0], &squeezed.rows[0]);
        let last = before.glyphs.len() - 1;
        assert!(
            (after.pos.x + after.glyphs[last].max_x()
                - 0.8 * (before.pos.x + before.glyphs[last].max_x()))
            .abs()
                < 0.01
        );
        let right = |row: &egui::epaint::text::PlacedRow| {
            row.visuals
                .mesh
                .vertices
                .iter()
                .map(|vertex| row.pos.x + vertex.pos.x)
                .fold(f32::MIN, f32::max)
        };
        assert!((right(after) - 0.8 * right(before)).abs() < 0.01);
        // 不压缩时原样返回同一份。
        assert!(Arc::ptr_eq(&squeeze(galley.clone(), 1.0), &galley));
    }
}

#[cfg(test)]
mod emphasis_title_fit_tests {
    use super::*;
    use crate::export::plain_text;

    #[test]
    fn emphasis_and_literal_star_titles_wrap_on_visible_chars() {
        let ctx = egui::Context::default();
        let raw = "关于*深入贯彻落实数字政府建设与治理能力现代化*的若干工作指导意见";
        let marked = export::table::plain_keep_marks(raw);
        let fit = document_title(&ctx, &marked, false);
        assert!(fit.text.contains('\n'), "长标题应折行：{:?}", fit.text);
        assert_eq!(
            export::strip_redline(&fit.text).replace('\n', ""),
            plain_text(raw),
            "预览标题各行拼回去与导出纯文本一致"
        );

        // 跨断行点的花脸稿标记 + 行内强调混排：哨兵每行成对，无单边星号。
        let raw2 =
            "关于*深入\u{E002}贯彻数字政府建设*\u{E003}和治理能力现代化改革的若干意见".to_string();
        let marked2 = export::table::plain_keep_marks(&raw2);
        let fit2 = document_title(&ctx, &marked2, false);
        assert_eq!(
            export::strip_redline(&fit2.text).replace('\n', ""),
            plain_text(&raw2)
        );
        for line in fit2.text.split('\n') {
            let opens = line.matches('\u{E002}').count();
            let closes = line.matches('\u{E003}').count();
            assert_eq!(opens, closes, "每行花脸哨兵成对：{line:?}");
        }

        // 转义字面星号保留，不在预览里二次解析。
        let literal = export::table::plain_keep_marks(r"\*重点\*的工作与\*基层\*落实");
        let fit3 = document_title(&ctx, &literal, false);
        assert_eq!(fit3.text, "*重点*的工作与*基层*落实");
    }
}
