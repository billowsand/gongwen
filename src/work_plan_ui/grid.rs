//! 只读分析表格的共用绘制：固定列宽、单行截断、网格线与表头。
//!
//! 路线图汇总表与周表 / 周矩阵共用这一套绘制，保证列宽和行高各视图一致，
//! 不出现卡片长短不一的问题。文字统一省略号截断、悬停显示全文。

use crate::theme;
use eframe::egui;

#[derive(Clone, Default)]
struct TruncCache {
    map: std::collections::HashMap<u64, (String, String)>,
}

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

/// 按列宽把文字压缩成一行（超长省略号），画出并返回带悬停全文的 Response。
pub(crate) fn text_cell(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    center: bool,
    bold: bool,
    color: egui::Color32,
) -> egui::Response {
    text_cell_mode(ui, rect, text, center, bold, color, false)
}

/// 按可用总宽等比分配列宽：铺满页面，不产生横向滚动条。
pub(crate) fn fit_widths(cols: &[Col], available: f32) -> Vec<f32> {
    let weights: f64 = cols.iter().map(|col| col.width as f64).sum();
    let total = available.max(200.0) as f64;
    cols.iter()
        .map(|col| (col.width as f64 / weights * total) as f32)
        .collect()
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

/// 估算一个单元格在给定整格宽度下需要的高度。宽度必须传整格宽，函数内部统一扣除
/// 与 [`text_cell_mode`] 相同的左右留白；截断模式按显式换行数计，换行模式按真实排版
/// 结果计，避免估算偏乐观把最后一行裁掉。
pub(crate) fn measure_height(
    ui: &egui::Ui,
    text: &str,
    cell_width: f32,
    wrap: bool,
    base: f32,
) -> f32 {
    measure_height_styled(ui, text, cell_width, wrap, false, base)
}

/// 与 [`measure_height`] 相同，但按加粗字号估算，用于任务名、编号等加粗单元格。
pub(crate) fn measure_height_bold(
    ui: &egui::Ui,
    text: &str,
    cell_width: f32,
    wrap: bool,
    base: f32,
) -> f32 {
    measure_height_styled(ui, text, cell_width, wrap, true, base)
}

fn measure_height_styled(
    ui: &egui::Ui,
    text: &str,
    cell_width: f32,
    wrap: bool,
    bold: bool,
    base: f32,
) -> f32 {
    let text = text.trim();
    if text.is_empty() {
        return base;
    }
    let font = egui::FontId::proportional(if bold { 13.0 } else { 12.5 });
    if wrap {
        let max_w = (cell_width - CELL_PAD_X * 2.0).max(8.0);
        let galley = ui
            .painter()
            .layout(text.to_string(), font, theme::text(), max_w);
        return (galley.size().y + WRAP_PAD_Y * 2.0).max(base);
    }
    let lines = text.split('\n').count().max(1) as f32;
    (lines * 21.0 + 12.0).max(base)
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
/// 走 egui 原生 `Tooltip`（`Order::Tooltip` 层，纯文本非交互自动 `interactable(false)`），
/// 锚定在格子外侧留 gap，既不遮挡格子，也不拦截下面行/单元格的左键点击与右键菜单。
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
    // 与原生 should_show_tooltip 相同的延迟与「刚点击完不立即弹」抑制规则。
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
            ui.set_max_width(ui.spacing().tooltip_width);
            ui.add(egui::Label::new(full));
        });
    }
}

pub(crate) fn text_cell_mode(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    center: bool,
    bold: bool,
    color: egui::Color32,
    wrap: bool,
) -> egui::Response {
    text_cell_mode_with_tip(ui, rect, text, center, bold, color, wrap, None)
}

/// 与 `text_cell_mode` 相同，但可指定自定义悬停提示（用于按月/季显示时悬停给出完整日期）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn text_cell_mode_with_tip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    center: bool,
    bold: bool,
    color: egui::Color32,
    wrap: bool,
    tip: Option<&str>,
) -> egui::Response {
    if wrap {
        let response = ui.interact(rect, ui.next_auto_id(), egui::Sense::hover());
        let full = text.trim();
        if full.is_empty() || !rect.intersects(ui.clip_rect()) {
            return response;
        }
        let font = egui::FontId::proportional(if bold { 13.0 } else { 12.5 });
        let max_w = (rect.width() - CELL_PAD_X * 2.0).max(8.0);
        let galley = ui.painter().layout(full.to_string(), font, color, max_w);
        let x = if center {
            rect.center().x - galley.size().x / 2.0
        } else {
            rect.left() + CELL_PAD_X
        };
        // 换行模式统一顶端对齐，保证同一行各列首行基线一致。
        let y = rect.top() + WRAP_PAD_Y;
        ui.painter().galley(egui::pos2(x, y), galley, color);
        defer_tooltip(ui, rect, tip.unwrap_or(full));
        return response;
    }
    text_cell_inner_with_tip(ui, rect, text, center, bold, color, tip)
}

fn text_cell_inner_with_tip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    center: bool,
    bold: bool,
    color: egui::Color32,
    tip: Option<&str>,
) -> egui::Response {
    let response = ui.interact(rect, ui.next_auto_id(), egui::Sense::hover());
    if !rect.intersects(ui.clip_rect()) {
        return response;
    }
    let had_newline = text.contains(['\n', '\r']);
    let full = text.trim().replace(['\n', '\r'], " ");
    if full.is_empty() {
        return response;
    }
    let font = if bold {
        egui::FontId::proportional(13.0)
    } else {
        egui::FontId::proportional(12.5)
    };
    let inset = if center { 4.0 } else { CELL_PAD_X };
    let max_w = (rect.width() - inset * 2.0).max(8.0);
    let galley = ui
        .painter()
        .layout_no_wrap(full.clone(), font.clone(), color);
    let truncated = galley.size().x > max_w || had_newline;
    let (draw_galley, draw_x) = if galley.size().x <= max_w {
        let x = if center {
            rect.center().x - galley.size().x / 2.0
        } else {
            rect.left() + inset
        };
        (galley, x)
    } else {
        // 每帧对同一格重新二分测量会反复排版；按「全文 + 可用宽度 + 粗细」缓存
        // 截断结果（只缓存短文本，条目有上限），只留最后一次排版。
        let cacheable = full.len() <= 2048;
        let key = if cacheable {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            full.hash(&mut hasher);
            max_w.to_bits().hash(&mut hasher);
            bold.hash(&mut hasher);
            Some(hasher.finish())
        } else {
            None
        };
        let cached = key.and_then(|key| {
            ui.ctx().data_mut(|data| {
                let cache = data.get_temp_mut_or_default::<TruncCache>(egui::Id::unique(
                    "work_plan_grid_trunc_cache",
                ));
                match cache.map.get(&key) {
                    Some((source, trimmed)) if *source == full => Some(trimmed.clone()),
                    _ => None,
                }
            })
        });
        let trimmed = if let Some(trimmed) = cached {
            trimmed
        } else {
            let chars: Vec<char> = full.chars().collect();
            let mut low = 0usize;
            let mut high = chars.len().saturating_sub(1);
            let mut best = 0usize;
            while low <= high {
                let mid = (low + high) / 2;
                let candidate: String = chars[..mid].iter().collect::<String>() + "…";
                let g = ui.painter().layout_no_wrap(candidate, font.clone(), color);
                if g.size().x <= max_w {
                    best = mid;
                    low = mid + 1;
                } else {
                    if mid == 0 {
                        break;
                    }
                    high = mid - 1;
                }
            }
            let trimmed: String = chars[..best].iter().collect::<String>() + "…";
            if let Some(key) = key {
                ui.ctx().data_mut(|data| {
                    let cache = data.get_temp_mut_or_default::<TruncCache>(egui::Id::unique(
                        "work_plan_grid_trunc_cache",
                    ));
                    const MAX_ENTRIES: usize = 4096;
                    if cache.map.len() >= MAX_ENTRIES && !cache.map.contains_key(&key) {
                        cache.map.clear();
                    }
                    cache.map.insert(key, (full.clone(), trimmed.clone()));
                });
            }
            trimmed
        };
        let g = ui.painter().layout_no_wrap(trimmed, font.clone(), color);
        let x = if center {
            rect.center().x - g.size().x / 2.0
        } else {
            rect.left() + inset
        };
        (g, x)
    };
    let y = rect.center().y - draw_galley.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(draw_x, y), draw_galley, color);
    if truncated || had_newline || tip.is_some() {
        defer_tooltip(ui, rect, tip.unwrap_or(text));
    }
    response
}

/// 固定冻结表头 + 单一 `ScrollArea::both` 表体（替代外层横向 + 内层纵向双 ScrollArea 嵌套）。
///
/// 外层横向套内层纵向时，内层纵向行常会画进外层横向滚动条区域；本助手把表体放进唯一双向滚动区，
/// 表头在同一外框顶部用当前 `clamped_offset().x` 与 `out.inner_rect` 同步横向平移，表头区域与滚动条严格不相交。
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
    header_ui.painter().line_segment(
        [header_rect.left_top(), header_rect.right_top()],
        egui::Stroke::new(1.0, theme::border()),
    );
    out.inner
}

/// 绘制固定宽度的表头（列名只出现一次）。
pub(crate) fn header_row(ui: &mut egui::Ui, cols: &[Col], height: f32) {
    let width = total_width(cols);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::surface_sunk());
    let mut x = rect.left();
    for (index, col) in cols.iter().enumerate() {
        let cell_rect =
            egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(col.width, height));
        if index > 0 {
            line(ui, x, rect.top(), x, rect.bottom(), theme::border());
        }
        text_cell(ui, cell_rect, col.title, true, true, theme::text());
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
    line(
        ui,
        rect.left(),
        rect.bottom(),
        rect.right(),
        rect.bottom(),
        theme::border(),
    );
}

pub(crate) fn line(ui: &mut egui::Ui, x1: f32, y1: f32, x2: f32, y2: f32, color: egui::Color32) {
    ui.painter().line_segment(
        [egui::pos2(x1, y1), egui::pos2(x2, y2)],
        egui::Stroke::new(1.0, color),
    );
}

pub(crate) fn row_background(ui: &mut egui::Ui, rect: egui::Rect, zebra: bool, selected: bool) {
    let fill = if selected {
        theme::surface_active()
    } else if zebra {
        theme::surface()
    } else {
        theme::surface_sunk()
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
}
