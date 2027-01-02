use crate::theme;
use eframe::egui;
use std::sync::Arc;

pub(crate) const ROW_H: f32 = 38.0;
pub(crate) const HEADER_H: f32 = 34.0;
/// 单元格左右留白；截断与换行共用，行高估算也按同一净宽计算。
const CELL_PAD_X: f32 = 8.0;
/// 自动换行时上下各留的净空，避免末行贴着分隔线。
const WRAP_PAD_Y: f32 = 7.0;

#[derive(Clone, Copy)]
pub(crate) struct Col {
    pub title: &'static str,
    pub width: f32,
    pub center: bool,
}

impl Col {
    pub const fn new(title: &'static str, width: f32, center: bool) -> Self {
        Self {
            title,
            width,
            center,
        }
    }
}

pub(crate) fn total_width(cols: &[Col]) -> f32 {
    cols.iter().map(|col| col.width).sum()
}

pub(crate) fn font_title(size: f32) -> egui::FontId {
    egui::FontId::new(size, theme::official_family(theme::FONT_BIAOSONG))
}

pub(crate) fn font_h1(size: f32) -> egui::FontId {
    egui::FontId::new(size, theme::official_family(theme::FONT_HEITI))
}

pub(crate) fn font_h2(size: f32) -> egui::FontId {
    egui::FontId::new(size, theme::official_family(theme::FONT_KAITI))
}

pub(crate) fn font_body(size: f32) -> egui::FontId {
    egui::FontId::new(size, theme::official_family(theme::FONT_FANGSONG))
}

pub(crate) fn font_ui(size: f32) -> egui::FontId {
    egui::FontId::proportional(size)
}

pub(crate) fn body_cell_size() -> f32 {
    if theme::current().dark { 14.5 } else { 14.0 }
}

pub(crate) fn line_height_of(font: &egui::FontId) -> f32 {
    (font.size * 1.45 * 10.0).round() / 10.0
}

pub(crate) fn default_cell_font(bold: bool) -> egui::FontId {
    if bold { font_h1(13.0) } else { font_ui(12.5) }
}

pub(crate) fn text_cell(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    center: bool,
    bold: bool,
    color: egui::Color32,
) -> egui::Response {
    text_cell_font(
        ui,
        rect,
        text,
        default_cell_font(bold),
        center,
        color,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn text_cell_font(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    font: egui::FontId,
    center: bool,
    color: egui::Color32,
    wrap: bool,
    tip: Option<&str>,
) -> egui::Response {
    let response = ui.interact(
        rect,
        egui::Id::unique((
            "grid_cell_font_tip",
            text,
            rect.min.x.to_bits(),
            rect.min.y.to_bits(),
        )),
        egui::Sense::hover(),
    );
    if !rect.intersects(ui.clip_rect()) {
        return response;
    }
    let trimmed_raw = text.trim();
    if trimmed_raw.is_empty() {
        return response;
    }
    let had_newline = !wrap && trimmed_raw.contains(['\n', '\r']);
    let draw_text = if had_newline {
        trimmed_raw.replace(['\n', '\r'], " ")
    } else {
        trimmed_raw.to_string()
    };
    let max_w = (rect.width() - CELL_PAD_X * 2.0).max(8.0);
    let galley = layout_cell(ui, &draw_text, &font, color, max_w, wrap);
    let x = if center {
        rect.center().x - galley.size().x / 2.0
    } else {
        rect.left() + CELL_PAD_X
    };
    let y = if wrap {
        rect.top() + WRAP_PAD_Y
    } else {
        rect.center().y - galley.size().y / 2.0
    };
    ui.painter().galley(egui::pos2(x, y), galley.clone(), color);
    if galley.elided || had_newline || tip.is_some() {
        defer_tooltip(ui, rect, tip.unwrap_or(trimmed_raw));
    }
    response
}

/// 多行文本在整块区域内水平、垂直居中绘制：始终按换行排版、不省略，供路线图责任列
/// （含跨节点合并的文本块）使用。文本含换行或被省略时沿用格内悬停全文提示。
pub(crate) fn centered_wrapped_text(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    tip: Option<&str>,
) -> egui::Response {
    let response = ui.interact(
        rect,
        egui::Id::unique((
            "grid_centered_wrapped_tip",
            text,
            rect.min.x.to_bits(),
            rect.min.y.to_bits(),
        )),
        egui::Sense::hover(),
    );
    if !rect.intersects(ui.clip_rect()) {
        return response;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return response;
    }
    let max_w = (rect.width() - CELL_PAD_X * 2.0).max(8.0);
    let galley = layout_cell(ui, trimmed, &font, color, max_w, true);
    ui.painter().galley(
        egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley.clone(),
        color,
    );
    if galley.elided || tip.is_some() || trimmed.contains(['\n', '\r']) {
        defer_tooltip(ui, rect, tip.unwrap_or(trimmed));
    }
    response
}

pub(crate) fn measure_cell_height(
    ui: &egui::Ui,
    text: &str,
    cell_width: f32,
    font: &egui::FontId,
    wrap: bool,
    base: f32,
) -> f32 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return base;
    }
    let max_w = (cell_width - CELL_PAD_X * 2.0).max(8.0);
    if wrap {
        let galley = layout_cell(ui, trimmed, font, theme::text(), max_w, true);
        return (galley.size().y + WRAP_PAD_Y * 2.0).max(base);
    }
    (line_height_of(font) + WRAP_PAD_Y * 2.0).max(base)
}

fn layout_cell(
    ui: &egui::Ui,
    text: &str,
    font: &egui::FontId,
    color: egui::Color32,
    max_w: f32,
    wrap: bool,
) -> Arc<egui::Galley> {
    let lh = line_height_of(font);
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::text::TextFormat {
            font_id: font.clone(),
            color,
            line_height: Some(lh),
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(4.0);
    job.wrap.max_rows = if wrap { usize::MAX } else { 1 };
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.painter().layout_job(job)
}

/// 按可用总宽等比分配列宽：铺满页面，不产生横向滚动条。
pub(crate) fn fit_widths(cols: &[Col], available: f32) -> Vec<f32> {
    let weights: f64 = cols.iter().map(|col| col.width as f64).sum();
    let total = available.max(200.0) as f64;
    cols.iter()
        .map(|col| (col.width as f64 / weights * total) as f32)
        .collect()
}

/// 在区块结束偏移列表中选出不超过 max_budget 的最大整区块高度；整表单放得下则取内容总高。
pub(crate) fn snap_node_body_height(offsets: &[f32], total_h: f32, max_budget: f32) -> f32 {
    let cap = max_budget.max(140.0);
    if total_h <= cap {
        return total_h.clamp(80.0, cap);
    }
    for &off in offsets.iter().rev() {
        if off <= cap && off >= 120.0 {
            return off;
        }
    }
    cap.min(total_h)
}

#[cfg(test)]
mod unit_span_tests {
    #[test]
    fn snap_node_body_height_lands_on_whole_section_boundaries() {
        let offsets = [120.0, 240.0, 380.0, 520.0];
        assert!((super::snap_node_body_height(&offsets, 520.0, 400.0) - 380.0).abs() < 0.01);
        assert!((super::snap_node_body_height(&offsets, 350.0, 400.0) - 350.0).abs() < 0.01);
        assert!((super::snap_node_body_height(&[], 300.0, 150.0) - 150.0).abs() < 0.01);
    }
}

/// 宽度足够时按权重铺满；窄窗口下各列不压到低于可读宽度，超出部分交给
/// 外层横向滚动。`minimums` 必须与 `cols` 等长。
pub(crate) fn scaled_cols_min(cols: &[Col], available: f32, minimums: &[f32]) -> Vec<Col> {
    debug_assert_eq!(cols.len(), minimums.len());
    let mut widths: Vec<f32> = fit_widths(cols, available)
        .into_iter()
        .zip(cols.iter())
        .zip(minimums.iter().copied())
        .map(|((width, _), minimum)| width.max(minimum))
        .collect();
    let mut total: f32 = widths.iter().sum();
    if total > available {
        // 等比结果越过可用宽度时，只要各列保底宽度之和还能放下，就退回保底再摊余量；
        // 这比按列各自取 max（会多出零碎宽度、触发整表横向滚动）更稳。
        let minimum_total: f32 = minimums.iter().sum();
        if minimum_total <= available {
            widths = minimums.to_vec();
            total = minimum_total;
        }
    }
    if total < available && total > 0.0 {
        // 保底宽度之和仍小于可用宽度时，把余量按权重摊回去，避免表格右侧留下空隙。
        let weights: f32 = cols.iter().map(|col| col.width).sum();
        for (width, col) in widths.iter_mut().zip(cols.iter()) {
            *width += (available - total) * col.width / weights;
        }
    }
    widths
        .into_iter()
        .zip(cols.iter())
        .map(|(width, col)| Col {
            title: col.title,
            width,
            center: col.center,
        })
        .collect()
}

#[derive(Clone, Default)]
struct DeferredHoverBuffer {
    items: Vec<(egui::LayerId, egui::Rect, String)>,
}

fn hover_buffer_id() -> egui::Id {
    egui::Id::unique("work_plan_deferred_hover_buffer")
}

fn defer_tooltip(ui: &egui::Ui, rect: egui::Rect, full: &str) {
    let visible = rect.intersect(ui.clip_rect());
    if !visible.is_positive() || full.trim().is_empty() {
        return;
    }
    let layer = ui.layer_id();
    ui.ctx().data_mut(|data| {
        data.get_temp_mut_or_default::<DeferredHoverBuffer>(hover_buffer_id())
            .items
            .push((layer, visible, full.trim().to_string()));
    });
}

/// 帧末统一弹出唯一命中的截断格全文 tooltip。
pub(crate) fn flush_cell_hover(ctx: &egui::Context) {
    let items = ctx.data_mut(|data| {
        std::mem::take(
            &mut data
                .get_temp_mut_or_default::<DeferredHoverBuffer>(hover_buffer_id())
                .items,
        )
    });
    if items.is_empty() || ctx.memory(|m| m.top_modal_layer().is_some()) || ctx.any_popup_open() {
        return;
    }
    let tooltip_delay = ctx.global_style().interaction.tooltip_delay;
    let (pointer, since_move, since_click, since_scroll) = ctx.input(|input| {
        (
            input.pointer.hover_pos(),
            input.pointer.time_since_last_movement(),
            input.pointer.time_since_last_click(),
            input.time_since_last_scroll(),
        )
    });
    let Some(pointer) = pointer else {
        return;
    };
    if since_move < tooltip_delay || since_scroll < tooltip_delay || since_click < since_move + 0.1
    {
        return;
    }
    let best = items
        .into_iter()
        .filter(|(_, rect, _)| rect.contains(pointer))
        .min_by(|(_, a, _), (_, b, _)| {
            a.area()
                .partial_cmp(&b.area())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    if let Some((layer, rect, full)) = best {
        let owner_id = egui::Id::unique((
            "work_plan_deferred_cell_tip",
            rect.min.x.to_bits(),
            rect.min.y.to_bits(),
            rect.max.x.to_bits(),
            rect.max.y.to_bits(),
        ));
        egui::Tooltip::always_open(ctx.clone(), layer, owner_id, rect).show(|ui| {
            ui.set_max_width(ui.spacing().tooltip_width.max(280.0));
            ui.add(
                egui::Label::new(egui::RichText::new(full).color(theme::text()))
                    .wrap_mode(egui::TextWrapMode::Wrap),
            );
        });
    }
}

/// 固定冻结表头 + 单一 `ScrollArea::both` 表体（替代外层横向 + 内层纵向双 ScrollArea 嵌套）。
pub(crate) fn frozen_header_table<R>(
    ui: &mut egui::Ui,
    id_salt: impl egui::AsIdSalt,
    scaled_cols: &[Col],
    header_h: f32,
    add_body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let view_w = ui.available_width().max(200.0);
    let outer_h = ui.available_height().max(header_h + 80.0);
    let (outer_rect, _) = ui.allocate_exact_size(egui::vec2(view_w, outer_h), egui::Sense::hover());
    let header_rect = egui::Rect::from_min_max(
        outer_rect.min,
        egui::pos2(outer_rect.right(), outer_rect.top() + header_h),
    );
    let body_rect = egui::Rect::from_min_max(
        egui::pos2(outer_rect.left(), header_rect.bottom()),
        outer_rect.max,
    );
    let total_w = total_width(scaled_cols);
    let mut body_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    body_ui.set_clip_rect(body_rect);
    let out = egui::ScrollArea::both()
        .id_salt(id_salt)
        .max_height(body_rect.height())
        .min_scrolled_height(0.0)
        .min_scrolled_width(0.0)
        .auto_shrink([false, false])
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .show(&mut body_ui, |ui| {
            ui.set_width(total_w);
            ui.set_min_width(total_w);
            add_body(ui)
        });

    let offset_x = out.state.clamped_offset().x;
    let content_left = out.inner_rect.left();
    let mut header_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                egui::pos2(content_left - offset_x, header_rect.top()),
                egui::pos2(
                    content_left - offset_x + total_w.max(view_w) + view_w,
                    header_rect.bottom(),
                ),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    header_ui.set_clip_rect(header_rect);
    header_ui
        .painter()
        .rect_filled(header_rect, 0.0, theme::surface_sunk());
    header_row(&mut header_ui, scaled_cols, header_h);
    out.inner
}

pub(crate) fn header_row(ui: &mut egui::Ui, cols: &[Col], height: f32) {
    let width = total_width(cols);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::surface_sunk());
    let mut x = rect.left();
    for (index, col) in cols.iter().enumerate() {
        let cell_rect =
            egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(col.width, height));
        if index > 0 {
            line(
                ui,
                x,
                rect.top() + 5.0,
                x,
                rect.bottom() - 5.0,
                theme::border(),
            );
        }
        text_cell_font(
            ui,
            cell_rect,
            col.title,
            font_h1(13.5),
            true,
            theme::text(),
            false,
            Some(col.title),
        );
        x += col.width;
    }
    line(
        ui,
        rect.left(),
        rect.top(),
        rect.right(),
        rect.top(),
        theme::border(),
    );
    ui.painter().line_segment(
        [
            egui::pos2(rect.left(), rect.bottom() - 0.5),
            egui::pos2(rect.right(), rect.bottom() - 0.5),
        ],
        egui::Stroke::new(1.5, theme::border_strong()),
    );
}

pub(crate) fn line(ui: &mut egui::Ui, x1: f32, y1: f32, x2: f32, y2: f32, color: egui::Color32) {
    ui.painter().line_segment(
        [egui::pos2(x1, y1), egui::pos2(x2, y2)],
        egui::Stroke::new(1.0, color),
    );
}

fn mix_color(a: egui::Color32, b: egui::Color32, ratio_b: f32) -> egui::Color32 {
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * ratio_b).round() as u8;
    egui::Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

pub(crate) fn row_background(ui: &mut egui::Ui, rect: egui::Rect, zebra: bool, selected: bool) {
    row_background_hover(ui, rect, zebra, selected, false);
}

pub(crate) fn row_background_hover(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    zebra: bool,
    selected: bool,
    hovered: bool,
) {
    let surface = theme::surface();
    let fill = if selected {
        theme::accent_soft()
    } else if hovered {
        theme::surface_hover()
    } else if zebra && !theme::smartisan::active() {
        mix_color(surface, theme::surface_sunk(), 0.30)
    } else {
        surface
    };
    ui.painter().rect_filled(rect, 0.0, fill);
}

pub(crate) fn column_x(widths: &[f32], origin_x: f32) -> Vec<f32> {
    let mut out = vec![origin_x];
    for width in widths {
        out.push(out.last().copied().unwrap_or(origin_x) + *width);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_tables_keep_readable_minimums_and_wide_tables_fill() {
        let cols = [
            Col::new("任务", 300.0, false),
            Col::new("状态", 100.0, true),
        ];
        let minimums = [260.0, 140.0];
        let narrow = scaled_cols_min(&cols, 400.0, &minimums);
        let narrow_total: f32 = narrow.iter().map(|col| col.width).sum();
        assert!(
            (narrow_total - 400.0).abs() < 0.01,
            "保底之和能放下时仍铺满"
        );
        assert!(narrow[0].width >= minimums[0] && narrow[1].width >= minimums[1]);
        let too_narrow = scaled_cols_min(&cols, 350.0, &minimums);
        let too_narrow_total: f32 = too_narrow.iter().map(|col| col.width).sum();
        assert!(
            too_narrow_total > 350.0,
            "保底之和放不下时才交给外层横向滚动"
        );
        let wide = scaled_cols_min(&cols, 800.0, &minimums);
        let total: f32 = wide.iter().map(|col| col.width).sum();
        assert!((total - 800.0).abs() < 0.01);
        assert!(wide[0].width >= minimums[0] && wide[1].width >= minimums[1]);
    }

    #[test]
    fn document_font_roles_point_to_registered_gw_families() {
        assert_eq!(
            font_title(20.0).family,
            theme::official_family(theme::FONT_BIAOSONG)
        );
        assert_eq!(
            font_h1(13.5).family,
            theme::official_family(theme::FONT_HEITI)
        );
        assert_eq!(
            font_h2(14.0).family,
            theme::official_family(theme::FONT_KAITI)
        );
        assert_eq!(
            font_body(14.0).family,
            theme::official_family(theme::FONT_FANGSONG)
        );
    }

    #[test]
    fn measurement_and_paint_share_font_metrics() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let f = font_body(14.0);
            let h_single = measure_cell_height(ui, "一行正文", 300.0, &f, false, ROW_H);
            let h_two = measure_cell_height(
                ui,
                "这是一段很长很长很长很长很长很长很长很长很长很长的本周工作情况汇报文字用来触发折行",
                120.0,
                &f,
                true,
                ROW_H,
            );
            assert!(
                h_two > h_single,
                "多行排版高度必须大于单行（{h_two} vs {h_single}）"
            );
        });
    }
}
