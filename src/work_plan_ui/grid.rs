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

pub(crate) fn scaled_cols(cols: &[Col], available: f32) -> Vec<Col> {
    fit_widths(cols, available)
        .into_iter()
        .zip(cols.iter())
        .map(|(width, col)| Col {
            title: col.title,
            width,
            center: col.center,
        })
        .collect()
}

/// 估算一个单元格在给定宽度下需要的高度（截断模式下按显式换行数计）。
pub(crate) fn measure_height(
    ui: &mut egui::Ui,
    text: &str,
    width: f32,
    wrap: bool,
    base: f32,
) -> f32 {
    let text = text.trim();
    if text.is_empty() {
        return base;
    }
    let font = egui::FontId::proportional(12.5);
    if wrap {
        let galley = ui
            .painter()
            .layout(text.to_string(), font, theme::text(), width);
        return (galley.size().y + 14.0).max(base);
    }
    let lines = text.split('\n').count().max(1) as f32;
    (lines * 20.0 + 10.0).max(base)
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
    if wrap {
        let response = ui.interact(rect, ui.next_auto_id(), egui::Sense::hover());
        let full = text.trim();
        if full.is_empty() {
            return response;
        }
        let font = egui::FontId::proportional(12.5);
        let inset = 8.0;
        let max_w = (rect.width() - inset * 2.0).max(16.0);
        let galley = ui.painter().layout(full.to_string(), font, color, max_w);
        let x = if center {
            rect.center().x - galley.size().x / 2.0
        } else {
            rect.left() + inset
        };
        let y = rect.center().y - galley.size().y / 2.0;
        ui.painter().galley(egui::pos2(x, y), galley, color);
        if response.hovered() {
            response.clone().on_hover_text(full);
        }
        return response;
    }
    text_cell_inner(ui, rect, text, center, bold, color)
}

fn text_cell_inner(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    center: bool,
    bold: bool,
    color: egui::Color32,
) -> egui::Response {
    let response = ui.interact(rect, ui.next_auto_id(), egui::Sense::hover());
    let full = text.trim().replace(['\n', '\r'], " ");
    if full.is_empty() {
        return response;
    }
    let font = if bold {
        egui::FontId::proportional(13.0)
    } else {
        egui::FontId::proportional(12.5)
    };
    let inset = if center { 4.0 } else { 8.0 };
    let max_w = (rect.width() - inset * 2.0).max(8.0);
    let galley = ui
        .painter()
        .layout_no_wrap(full.clone(), font.clone(), color);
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
    if response.hovered() {
        response.clone().on_hover_text(text.trim());
    }
    response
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
