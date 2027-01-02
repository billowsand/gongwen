//! 路线图标签页：类别横向 tab + 自适应宽度明细网格（原生复选框逐条勾选确认）。
//!
//! 明细网格的责任列按归一化责任对逐行显示「责任单位（责任人）」单行（单位取短单位名，
//! 括号内只写姓名，两字姓名中间加全角空格），始终居中；
//! 同一重点任务内连续且责任相同的节点只绘制一个跨行文本块并省略内部横线，
//! 判定与 Excel 导出共用 `work_plan::model::responsible_runs`，不跨重点任务合并。
//! 也承载路线图的类别 / 重点任务 / 节点编辑弹窗、删除确认与版本说明持久化；
//! 战略全景、责任矩阵与推进看板在 `overview`，时间桶与碰撞纯逻辑在 `timeline`。

use super::grid::{self, Col, HEADER_H};
use super::{
    Action, DeleteTarget, LoadedDoc, Modal, ModalChoice, PlanTab, RoadmapView, State, TOOL_H,
    band_child_ui, band_right_child_ui, compact_segmented, compact_selected_label, filter_tag,
    fixed_text_area, floating_modal, modal_body_height, modal_buttons, modal_close_only_buttons,
    modal_delete_buttons, modal_edit_buttons, seg_labels_width, selected_label, split_band_rects,
    tool_action_button, tool_divider, tool_field, tool_icon_button, toolbar_split,
};
use crate::theme;
use crate::work_plan::{
    AcceptItem, DateGranularity, NodeStatus, Responsible, ResponsibleRun, RoadCategory, RoadNode,
    RoadTask, RoadmapDoc, RoadmapFilter, Store, normalized_responsible, owner_display_name,
    responsible_runs, week,
};
use eframe::egui;

mod date_input;
mod overview;
mod timeline;

/// 列宽权重；实际渲染时按页面可用宽度等比缩放，铺满页面、不产生横向滚动条。
const ROAD_COLS: [Col; 8] = [
    Col::new("编号", 56.0, true),
    Col::new("子类别", 96.0, false),
    Col::new("重点任务", 190.0, false),
    Col::new("节点任务", 240.0, false),
    Col::new("时间节点", 112.0, true),
    Col::new("成果形式", 140.0, false),
    Col::new("检验标准（勾选表示已达成）", 330.0, false),
    Col::new("责任单位 · 责任人", 190.0, true),
];

/// 840 宽紧凑窗口仍能完整放下八列的可读下限；再窄时改由横向滚动承载。
const ROAD_MIN_COLS: [f32; 8] = [40.0, 64.0, 96.0, 144.0, 104.0, 88.0, 190.0, 132.0];

const ROAD_ROW_H: f32 = 48.0;
const ACCEPT_ITEM_PITCH: f32 = 24.0;
const COMPACT_ACCEPT_PREVIEW: usize = 2;
const COMPACT_ACCEPT_SUMMARY_H: f32 = 20.0;
const COMPACT_ACCEPT_MAX_H: f32 = 96.0;
const ACCEPT_TEXT_LEFT_INSET: f32 = 18.0;
const ACCEPT_TEXT_RIGHT_INSET: f32 = 6.0;

pub(super) fn ensure_official_fonts(ctx: &egui::Context) {
    let target = theme::official_family(theme::FONT_HEITI);
    let registered = ctx.fonts(|f| f.families().contains(&target));
    if !registered {
        theme::configure_fonts(ctx, &crate::models::FontConfig::default());
    }
}

fn modal_name_text_id(manuscript_id: i64, kind: &str) -> egui::Id {
    egui::Id::unique(("road_modal_name_focus", manuscript_id, kind))
}

fn modal_name_focus_key(manuscript_id: i64, kind: &str) -> egui::Id {
    egui::Id::unique(("road_modal_name_focused_once", manuscript_id, kind))
}

fn sync_modal_focus_session(ctx: &egui::Context, manuscript_id: i64, open_modal: Option<&Modal>) {
    let active_kind = match open_modal {
        Some(Modal::Category { .. }) => Some("category"),
        Some(Modal::RoadTask { .. }) => Some("task"),
        Some(Modal::Node { .. }) => Some("node"),
        _ => None,
    };
    for kind in ["category", "task", "node"] {
        if active_kind != Some(kind) {
            ctx.data_mut(|d| d.remove_temp::<bool>(modal_name_focus_key(manuscript_id, kind)));
        }
    }
}

fn request_modal_name_focus_once(
    ctx: &egui::Context,
    manuscript_id: i64,
    kind: &str,
    name_id: egui::Id,
) {
    let key = modal_name_focus_key(manuscript_id, kind);
    let done = ctx.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    if !done {
        ctx.memory_mut(|m| m.request_focus(name_id));
        ctx.data_mut(|d| d.insert_temp(key, true));
    }
}

pub(crate) const ALL_CATEGORIES_TAB: usize = 0;

pub(crate) fn active_category_index(category_tab: usize, category_count: usize) -> Option<usize> {
    if category_tab == ALL_CATEGORIES_TAB || category_count == 0 {
        None
    } else {
        Some((category_tab - 1).min(category_count - 1))
    }
}

pub(crate) fn active_category_filter(tab: &PlanTab) -> Option<usize> {
    let count = match &tab.doc {
        LoadedDoc::Roadmap(doc) => doc.categories.len(),
        _ => 0,
    };
    active_category_index(tab.category_tab, count)
}

pub(crate) fn category_tab_for_real(ci: usize) -> usize {
    ci.saturating_add(1)
}

pub(crate) fn resolve_effective_filter(
    filter: &RoadmapFilter,
    last_valid_dates: Option<&(String, String)>,
) -> (RoadmapFilter, bool, Option<(String, String)>) {
    if filter.validation_error().is_none() {
        let pair = (filter.due_from.clone(), filter.due_to.clone());
        return (filter.clone(), false, Some(pair));
    }
    let mut effective = filter.clone();
    match last_valid_dates {
        Some((from, to)) => {
            effective.due_from = from.clone();
            effective.due_to = to.clone();
        }
        None => {
            effective.due_from.clear();
            effective.due_to.clear();
        }
    }
    (effective, true, last_valid_dates.cloned())
}

fn has_grid_node_filters(filter: &RoadmapFilter) -> bool {
    !filter.due_from.trim().is_empty()
        || !filter.due_to.trim().is_empty()
        || !filter.subcategory.trim().is_empty()
        || !filter.owner.trim().is_empty()
        || !filter.unit.trim().is_empty()
        || !filter.status.trim().is_empty()
        || !filter.keyword.trim().is_empty()
}

pub(crate) type GridVisibleGroup<'a> = (usize, &'a RoadCategory, Vec<(usize, usize, &'a RoadNode)>);

pub(crate) fn grid_visible_groups<'a>(
    doc: &'a RoadmapDoc,
    filter: &RoadmapFilter,
    active_cat: Option<usize>,
) -> Vec<GridVisibleGroup<'a>> {
    let indices: Vec<usize> = match active_cat {
        Some(ci) if ci < doc.categories.len() => vec![ci],
        _ => (0..doc.categories.len()).collect(),
    };
    let filter_empty = !has_grid_node_filters(filter);
    let mut groups = Vec::new();
    for ci in indices {
        let category = &doc.categories[ci];
        let visible_nodes: Vec<(usize, usize, &RoadNode)> = category
            .tasks
            .iter()
            .enumerate()
            .flat_map(|(ti, task)| {
                task.nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, node)| node_matches_filter(filter, category, task, node))
                    .map(move |(ni, node)| (ti, ni, node))
            })
            .collect();
        if filter_empty || !visible_nodes.is_empty() {
            groups.push((ci, category, visible_nodes));
        }
    }
    groups
}

pub(crate) fn build_roadmap_export_filter(
    filter: &RoadmapFilter,
    doc: &RoadmapDoc,
    view: RoadmapView,
    active_cat: Option<usize>,
) -> RoadmapFilter {
    let mut out = filter.clone();
    if view == RoadmapView::Grid {
        if let Some(ci) = active_cat.filter(|&i| i < doc.categories.len()) {
            let cat = &doc.categories[ci];
            out.category_id = cat.id.clone();
            out.category = cat.name.trim().to_string();
        } else {
            out.category_id.clear();
            out.category.clear();
        }
    }
    out
}

pub(crate) fn strip_display_index_prefix(text: &str) -> &str {
    let trimmed = text.trim_start();
    let digit_end = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    if digit_end == 0 {
        return trimmed;
    }
    let after = &trimmed[digit_end..];
    let rest = after
        .strip_prefix('、')
        .or_else(|| after.strip_prefix('.'))
        .or_else(|| after.strip_prefix('．'));
    let Some(rest) = rest else {
        return trimmed;
    };
    let rest_trim = rest.trim_start();
    if rest_trim.is_empty() || rest_trim.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return trimmed;
    }
    rest_trim
}

pub(crate) fn short_unit_name(unit: &str) -> &str {
    let t = unit.trim();
    for (idx, ch) in t.char_indices() {
        if ch == '（' || ch == '(' {
            let head = t[..idx].trim();
            return if head.is_empty() { t } else { head };
        }
    }
    t
}

pub(crate) fn grid_due_text(due_date: &str, g: DateGranularity) -> String {
    if g == DateGranularity::Day {
        if let Some(date) = week::parse_due_input(due_date) {
            return week::format_date(date);
        }
        return due_date.trim().to_string();
    }
    week::format_due_by_granularity(due_date, g)
}

fn acceptance_cell_height(ui: &egui::Ui, items: &[AcceptItem], width: f32, wrap: bool) -> f32 {
    let non_empty: Vec<&AcceptItem> = items
        .iter()
        .filter(|item| !item.text.trim().is_empty())
        .collect();
    if !wrap {
        let shown = non_empty.len().min(COMPACT_ACCEPT_PREVIEW) as f32;
        let summary_h = if non_empty.len() > COMPACT_ACCEPT_PREVIEW {
            COMPACT_ACCEPT_SUMMARY_H
        } else {
            0.0
        };
        return (shown * ACCEPT_ITEM_PITCH + summary_h + 10.0)
            .clamp(ROAD_ROW_H, COMPACT_ACCEPT_MAX_H);
    }
    let font = grid::font_body(grid::body_cell_size());
    if non_empty.is_empty() {
        return grid::measure_cell_height(
            ui,
            "未设检验标准（可在编辑弹窗中手动设定状态）",
            width,
            &font,
            true,
            ROAD_ROW_H,
        );
    }
    let text_w = (width - ACCEPT_TEXT_LEFT_INSET - ACCEPT_TEXT_RIGHT_INSET).max(24.0);
    non_empty
        .iter()
        .map(|item| {
            grid::measure_cell_height(
                ui,
                strip_display_index_prefix(&item.text),
                text_w,
                &font,
                true,
                ACCEPT_ITEM_PITCH,
            )
        })
        .sum::<f32>()
        + 10.0
}

/// 行内右键/菜单触发的即时结构调整；统一在表格借用结束后落库并 reload，避免半截内存态。
#[derive(Clone, Debug)]
enum RoadEditAction {
    SwapCategory(usize, usize),
    SwapTask(usize, usize, usize),
    SwapNode(usize, usize, usize, usize),
    CopyTask(usize, usize),
}

// ───────────────────────────── 状态色与徽标 ─────────────────────────────

/// 状态图形色（用于色点、图标、描边与进度条填充；正文文字不用它）。
pub(super) fn status_color(status: NodeStatus) -> egui::Color32 {
    match status {
        NodeStatus::None => theme::text_soft(),
        NodeStatus::Todo => theme::text(),
        // 用统一语义 info 蓝而非各主题 accent：MDEX 等主题 accent==success 会让「进行中」与「已完成」撞色，
        // Smartisan accent 棕也与弱色 Todo 太近；info 蓝在各主题均与 success 绿、warn/danger 区分。
        NodeStatus::Doing => theme::info(),
        NodeStatus::Done => theme::success(),
        NodeStatus::Delayed => theme::danger(),
    }
}

fn soft_tint(fg: egui::Color32, ratio: f32) -> egui::Color32 {
    let bg = theme::surface();
    let r = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * ratio).round() as u8;
    egui::Color32::from_rgba_unmultiplied(
        r(bg.r(), fg.r()),
        r(bg.g(), fg.g()),
        r(bg.b(), fg.b()),
        255,
    )
}

pub(super) fn status_soft_bg(status: NodeStatus) -> egui::Color32 {
    match status {
        NodeStatus::None => theme::surface(),
        NodeStatus::Todo => theme::surface_sunk(),
        NodeStatus::Doing => soft_tint(
            theme::info(),
            if theme::current().dark { 0.12 } else { 0.14 },
        ),
        NodeStatus::Done => theme::success_soft(),
        NodeStatus::Delayed => theme::danger_soft(),
    }
}

pub(super) fn status_icon(status: NodeStatus) -> Option<theme::Icon> {
    match status {
        NodeStatus::None | NodeStatus::Todo => None,
        NodeStatus::Doing => Some(theme::Icon::Clock),
        NodeStatus::Done => Some(theme::Icon::Check),
        NodeStatus::Delayed => Some(theme::Icon::TriangleAlert),
    }
}

pub(super) fn status_menu_icon(status: NodeStatus) -> theme::Icon {
    match status {
        NodeStatus::None => theme::Icon::Square,
        NodeStatus::Todo => theme::Icon::ArrowRight,
        NodeStatus::Doing => theme::Icon::Clock,
        NodeStatus::Done => theme::Icon::Check,
        NodeStatus::Delayed => theme::Icon::TriangleAlert,
    }
}

/// 网格/卡片内短状态徽标：`fg` 恒为 `theme::text()`，前置色点/空心圈或 SVG 图标，悬停显示完整 `label()`。
pub(super) fn node_status_badge(ui: &mut egui::Ui, status: NodeStatus) -> egui::Response {
    node_status_badge_with_text(ui, status, status.label(), status.label())
}

fn node_status_badge_with_text(
    ui: &mut egui::Ui,
    status: NodeStatus,
    badge_text: &str,
    hover_text: &str,
) -> egui::Response {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(badge_text.to_string(), font, theme::text());
    let icon = status_icon(status);
    let icon_slot = if icon.is_some() { 12.0 } else { 8.0 };
    let width = icon_slot + galley.size().x + 20.0;
    let size = egui::vec2(width, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, theme::chrome_radius(11), status_soft_bg(status));
        let outlined = status == NodeStatus::None;
        let stroke_color = if outlined {
            theme::border_strong()
        } else {
            status_soft_bg(status)
        };
        ui.painter().rect_stroke(
            rect,
            theme::chrome_radius(11),
            egui::Stroke::new(if outlined { 1.0 } else { 0.0 }, stroke_color),
            egui::StrokeKind::Inside,
        );
        let center_y = rect.center().y;
        let cx = rect.left() + 6.0 + icon_slot / 2.0;
        if let Some(icon) = icon {
            icon.image_sized(12.0).tint(status_color(status)).paint_at(
                ui,
                egui::Rect::from_center_size(egui::pos2(cx, center_y), egui::vec2(12.0, 12.0)),
            );
        } else if outlined {
            ui.painter().circle_stroke(
                egui::pos2(cx, center_y),
                3.2,
                egui::Stroke::new(1.3, status_color(status)),
            );
        } else {
            ui.painter()
                .circle_filled(egui::pos2(cx, center_y), 3.2, status_color(status));
        }
        let tx = rect.left() + 6.0 + icon_slot + 6.0;
        ui.painter().galley(
            egui::pos2(tx, center_y - galley.size().y / 2.0),
            galley,
            theme::text(),
        );
    }
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), hover_text));
    response.on_hover_text(hover_text)
}

/// 在任意固定矩形位置画一枚短状态徽标（供自绘网格单元格使用，不推进外层光标）。
pub(super) fn paint_node_status_badge_at(
    ui: &mut egui::Ui,
    top_left: egui::Pos2,
    width: f32,
    status: NodeStatus,
) {
    let rect = egui::Rect::from_min_size(top_left, egui::vec2(width.max(20.0), 22.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_clip_rect(child.clip_rect().intersect(rect));
    node_status_badge(&mut child, status);
}

// ───────────────────────────── 纯模型工具函数 ─────────────────────────────

pub(super) fn blank_node() -> RoadNode {
    RoadNode {
        id: uuid::Uuid::new_v4().to_string(),
        ..Default::default()
    }
}

/// 新建弹窗预填一条空验收行方便用户直接录入；空文本行在保存时会剔除，不影响手动状态。
fn blank_node_with_default_item() -> RoadNode {
    let mut node = blank_node();
    node.acceptance_items = vec![AcceptItem::default()];
    node
}

/// 复制为同一重点任务下的新节点：新 id、名称加“（副本）”，保留原验收条目与勾选态及手动状态。
pub(super) fn copied_node(node: &RoadNode) -> RoadNode {
    let mut copy = node.clone();
    copy.id = uuid::Uuid::new_v4().to_string();
    copy.name = format!("{}（副本）", node.name.trim());
    copy.acceptance_items = node.acceptance_list();
    if !copy.acceptance_items.is_empty() {
        copy.sync_acceptance_text();
        copy.status = copy.effective_status();
    } else {
        copy.acceptance_items = Vec::new();
        copy.acceptance = node.acceptance.clone();
    }
    copy
}

/// 深复制重点任务：任务与所有节点换发新 UUID，名称加“（副本）”；编号由调用方去重。
fn copied_task(task: &RoadTask) -> RoadTask {
    let mut copy = task.clone();
    copy.id = uuid::Uuid::new_v4().to_string();
    copy.name = format!("{}（副本）", task.name.trim());
    copy.code = format!("{}-副本", task.code.trim());
    copy.nodes = task
        .nodes
        .iter()
        .map(|node| {
            let mut n = node.clone();
            n.id = uuid::Uuid::new_v4().to_string();
            n.acceptance_items = node.acceptance_list();
            if !n.acceptance_items.is_empty() {
                n.sync_acceptance_text();
            }
            n
        })
        .collect();
    copy
}

/// 文档内未占用的任务编号（优先针对指定类别去重；跨类别移动时只要求目标类别内唯一）。
fn unique_task_code(doc: &RoadmapDoc, category: usize, preferred: &str) -> String {
    let code = preferred.trim();
    let base = if code.is_empty() { "1" } else { code };
    let used = |c: &str| -> bool {
        doc.categories
            .get(category)
            .is_some_and(|cat| cat.tasks.iter().any(|t| t.code.trim() == c))
    };
    if !used(base) {
        return base.to_string();
    }
    let mut candidate = format!("{base}-副本");
    if !used(&candidate) {
        return candidate;
    }
    let mut n = 2usize;
    loop {
        candidate = format!("{base}-副本{n}");
        if !used(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// 自动重点任务编号：扫描全文档纯数字编号最大值 +1；无数字编号时用「任务总数 +1」并去重。
pub(super) fn next_road_task_code(doc: &RoadmapDoc) -> String {
    let mut max_num: Option<u64> = None;
    let mut all_codes = std::collections::HashSet::new();
    let mut total_tasks = 0usize;
    for cat in &doc.categories {
        for task in &cat.tasks {
            total_tasks += 1;
            let code = task.code.trim();
            all_codes.insert(code.to_string());
            if !code.is_empty()
                && code.chars().all(|c| c.is_ascii_digit())
                && let Ok(n) = code.parse::<u64>()
            {
                max_num = Some(max_num.map_or(n, |m| m.max(n)));
            }
        }
    }
    let mut candidate = max_num
        .map(|n| (n + 1).to_string())
        .unwrap_or_else(|| (total_tasks + 1).to_string());
    while all_codes.contains(&candidate) {
        let next: u64 = candidate.parse::<u64>().unwrap_or(0) + 1;
        candidate = next.to_string();
    }
    candidate
}

/// 在切片内把 `index` 处的元素与相邻 `index + delta` 交换；越界不动并返回 false。
fn move_within<T>(items: &mut [T], index: usize, delta: isize) -> bool {
    let other = index as isize + delta;
    if index >= items.len() || other < 0 || other >= items.len() as isize {
        return false;
    }
    items.swap(index, other as usize);
    true
}

fn clean_acceptance_items(items: &[AcceptItem]) -> Vec<AcceptItem> {
    items
        .iter()
        .map(|item| AcceptItem {
            text: item.text.split_whitespace().collect::<Vec<_>>().join(" "),
            done: item.done,
        })
        .filter(|item| !item.text.is_empty())
        .collect()
}

/// 类别保存：同名拒绝、越界 `editing` 返回 Err 且绝不落入 push；原子替换 doc。
fn apply_category_save(
    doc: &mut RoadmapDoc,
    editing: Option<usize>,
    name: &str,
) -> Result<usize, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("类别名称不能为空".into());
    }
    if let Some(index) = editing
        && index >= doc.categories.len()
    {
        return Err("正在编辑的类别已不存在，未执行新增".into());
    }
    if doc
        .categories
        .iter()
        .enumerate()
        .any(|(i, cat)| Some(i) != editing && cat.name.trim() == trimmed)
    {
        return Err(format!("已有同名类别「{trimmed}」，请换一个名称"));
    }

    let mut temp = doc.clone();
    let result = match editing {
        Some(index) => {
            let cat = temp
                .categories
                .get_mut(index)
                .ok_or_else(|| "正在编辑的类别已不存在".to_string())?;
            cat.name = trimmed.to_string();
            index
        }
        None => {
            let index = temp.categories.len();
            temp.categories.push(RoadCategory {
                id: uuid::Uuid::new_v4().to_string(),
                name: trimmed.to_string(),
                tasks: Vec::new(),
            });
            index
        }
    };
    *doc = temp;
    Ok(result)
}

/// 重点任务保存：校验编号/名称非空、原父类别与目标任务类别都存在、目标类别内编号不重复；
/// 支持把任务移动到其它类别（`target_category`）。返回最终的 `(category, task)` 下标。
#[allow(clippy::too_many_arguments)]
fn apply_task_save(
    doc: &mut RoadmapDoc,
    category: usize,
    editing: Option<usize>,
    code: &str,
    subcategory: &str,
    name: &str,
    target_category: usize,
) -> Result<(usize, usize), String> {
    let code_trim = code.trim();
    if code_trim.is_empty() {
        return Err("编号不能为空".into());
    }
    let name_trim = name.trim();
    if name_trim.is_empty() {
        return Err("重点任务名称不能为空".into());
    }
    if doc.categories.get(category).is_none() {
        return Err("原所属类别已不存在，未保存更改".into());
    }
    if doc.categories.get(target_category).is_none() {
        return Err("目标所属类别已不存在，未保存更改".into());
    }

    let mut temp = doc.clone();
    let moving_id: Option<String> = match editing {
        Some(ti) => {
            let task = temp.categories[category]
                .tasks
                .get(ti)
                .ok_or_else(|| "原重点任务已不存在（下标越界），未执行新增".to_string())?;
            Some(task.id.clone())
        }
        None => None,
    };

    let code_conflict = temp.categories[target_category]
        .tasks
        .iter()
        .any(|task| Some(&task.id) != moving_id.as_ref() && task.code.trim() == code_trim);
    if code_conflict {
        return Err(format!(
            "该类别下已有编号为「{code_trim}」的重点任务，请换一个编号"
        ));
    }

    let sub_trim = subcategory.trim().to_string();
    match editing {
        Some(ti) => {
            if target_category != category {
                let mut task = temp.categories[category].tasks.remove(ti);
                task.code = code_trim.to_string();
                task.subcategory = sub_trim;
                task.name = name_trim.to_string();
                let new_ti = temp.categories[target_category].tasks.len();
                temp.categories[target_category].tasks.push(task);
                *doc = temp;
                Ok((target_category, new_ti))
            } else {
                let task = &mut temp.categories[category].tasks[ti];
                task.code = code_trim.to_string();
                task.subcategory = sub_trim;
                task.name = name_trim.to_string();
                *doc = temp;
                Ok((category, ti))
            }
        }
        None => {
            let new_ti = temp.categories[target_category].tasks.len();
            temp.categories[target_category].tasks.push(RoadTask {
                id: uuid::Uuid::new_v4().to_string(),
                code: code_trim.to_string(),
                subcategory: sub_trim,
                name: name_trim.to_string(),
                nodes: Vec::new(),
            });
            *doc = temp;
            Ok((target_category, new_ti))
        }
    }
}

/// 节点保存（F08 / F10 / F21）：
/// - 编辑时按 `node.id` 核对目标位置，下标漂移时在原任务或全文档按 `node.id` 重定位，找不到返回 Err；
/// - 支持跨类别/跨任务移动（保持 `node.id` 不变），新建/复制时若目标已有同 `id` 节点则换发新 UUID；
/// - `normalize_items = true` 时清洗条目（折空格、去空行）、同步文本并推导状态（0 条时保留手动 `status`）；
/// - `normalize_items = false` 表示用户未触碰原无显式条目的节点验收：保留原 `acceptance_items` / `acceptance` 文本与手动 `node.status`；
/// - `due_date` 接受常见写法并规范为 `YYYY-MM-DD`（只到月/季/年补对应期末最后一天）；空串允许；
///   非空且非标准仅当等于 `original_due` 时宽容保留。
#[allow(clippy::too_many_arguments)]
fn apply_node_save(
    doc: &mut RoadmapDoc,
    orig_category: usize,
    orig_task: usize,
    editing: Option<usize>,
    target_category: usize,
    target_task: usize,
    node: &RoadNode,
    normalize_items: bool,
    original_due: Option<&str>,
) -> Result<(usize, usize, usize), String> {
    if doc
        .categories
        .get(target_category)
        .and_then(|c| c.tasks.get(target_task))
        .is_none()
    {
        return Err("目标所属重点任务已不存在，未保存更改".into());
    }
    let name_trim = node.name.trim();
    if name_trim.is_empty() {
        return Err("节点任务名称不能为空".into());
    }

    let mut temp = doc.clone();
    let mut out = node.clone();
    out.name = name_trim.to_string();

    let due_trim = out.due_date.trim().to_string();
    if due_trim.is_empty() {
        out.due_date.clear();
    } else if let Some(date) = week::parse_due_input(&due_trim) {
        out.due_date = week::format_date(date);
    } else if original_due.is_some_and(|orig| orig.trim() == due_trim) {
        out.due_date = due_trim;
    } else {
        return Err("时间节点应为 YYYY-MM-DD（如 2026-06-15），只写到月会自动补为月末".into());
    }

    let mut source_pos: Option<(usize, usize, usize)> = None;
    if let Some(orig_ni) = editing {
        let direct_ok = !out.id.is_empty()
            && temp
                .categories
                .get(orig_category)
                .and_then(|c| c.tasks.get(orig_task))
                .and_then(|t| t.nodes.get(orig_ni))
                .is_some_and(|n| n.id == out.id);
        if direct_ok {
            source_pos = Some((orig_category, orig_task, orig_ni));
        } else if !out.id.is_empty() {
            // 下标漂移：先在原 task 找 node.id，再在文档内按 node.id 找（可能刚被外部移动到别任务）。
            if let Some(task) = temp
                .categories
                .get(orig_category)
                .and_then(|c| c.tasks.get(orig_task))
                && let Some(local_ni) = task.nodes.iter().position(|n| n.id == out.id)
            {
                source_pos = Some((orig_category, orig_task, local_ni));
            } else {
                'outer: for (ci, cat) in temp.categories.iter().enumerate() {
                    for (ti, task) in cat.tasks.iter().enumerate() {
                        if let Some(ni) = task.nodes.iter().position(|n| n.id == out.id) {
                            source_pos = Some((ci, ti, ni));
                            break 'outer;
                        }
                    }
                }
            }
        }
        if source_pos.is_none() {
            return Err("正在编辑的节点已不存在或标识不符，未覆盖其它节点".into());
        }
    }

    if let Some((src_c, src_t, src_ni)) = source_pos {
        let orig_node = temp.categories[src_c].tasks[src_t].nodes[src_ni].clone();
        if normalize_items {
            out.acceptance_items = clean_acceptance_items(&out.acceptance_items);
            out.sync_acceptance_text();
            if !out.acceptance_items.is_empty() {
                out.status = out.effective_status();
            }
        } else {
            out.acceptance_items = orig_node.acceptance_items.clone();
            out.acceptance = orig_node.acceptance.clone();
        }
        let removed = temp.categories[src_c].tasks[src_t].nodes.remove(src_ni);
        out.id = removed.id;
        let target_nodes = &mut temp.categories[target_category].tasks[target_task].nodes;
        let insert_at = if src_c == target_category && src_t == target_task {
            src_ni.min(target_nodes.len())
        } else {
            target_nodes.len()
        };
        target_nodes.insert(insert_at, out);
        *doc = temp;
        return Ok((target_category, target_task, insert_at));
    }

    // 新建或复制：确保 id 非空且不在目标父任务（或全文）撞车。
    if out.id.is_empty()
        || temp.categories.iter().any(|c| {
            c.tasks
                .iter()
                .any(|t| t.nodes.iter().any(|n| n.id == out.id))
        })
    {
        out.id = uuid::Uuid::new_v4().to_string();
    }
    out.acceptance_items = clean_acceptance_items(&out.acceptance_items);
    if !out.acceptance_items.is_empty() {
        out.sync_acceptance_text();
        out.status = out.effective_status();
    } else if normalize_items {
        out.sync_acceptance_text();
    } else if !out.acceptance.trim().is_empty() {
        // 宽容导入的回退文本保留原文。
        out.acceptance = node.acceptance.clone();
    }
    let target_nodes = &mut temp.categories[target_category].tasks[target_task].nodes;
    let new_ni = target_nodes.len();
    target_nodes.push(out);
    *doc = temp;
    Ok((target_category, target_task, new_ni))
}

fn apply_delete_target(doc: &mut RoadmapDoc, target: &DeleteTarget) -> bool {
    match target {
        DeleteTarget::RoadmapCategory { index } => {
            *index < doc.categories.len() && {
                doc.categories.remove(*index);
                true
            }
        }
        DeleteTarget::RoadmapTask { category, task } => {
            doc.categories.get_mut(*category).is_some_and(|category| {
                *task < category.tasks.len() && {
                    category.tasks.remove(*task);
                    true
                }
            })
        }
        DeleteTarget::RoadmapNode {
            category,
            task,
            node,
        } => doc
            .categories
            .get_mut(*category)
            .and_then(|category| category.tasks.get_mut(*task))
            .is_some_and(|task| {
                *node < task.nodes.len() && {
                    task.nodes.remove(*node);
                    true
                }
            }),
        DeleteTarget::WeeklyGroup { .. } | DeleteTarget::WeeklyTask { .. } => false,
    }
}

fn target_expected_id(doc: &RoadmapDoc, target: &DeleteTarget) -> Option<String> {
    match target {
        DeleteTarget::RoadmapCategory { index } => doc.categories.get(*index).map(|c| c.id.clone()),
        DeleteTarget::RoadmapTask { category, task } => doc
            .categories
            .get(*category)
            .and_then(|c| c.tasks.get(*task))
            .map(|t| t.id.clone()),
        DeleteTarget::RoadmapNode {
            category,
            task,
            node,
        } => doc
            .categories
            .get(*category)
            .and_then(|c| c.tasks.get(*task))
            .and_then(|t| t.nodes.get(*node))
            .map(|n| n.id.clone()),
        DeleteTarget::WeeklyGroup { .. } | DeleteTarget::WeeklyTask { .. } => None,
    }
}

/// 按目标类型与稳定 UUID 在文档中找当前最新位置；下标漂移也不删错行。
fn find_target_by_id(
    doc: &RoadmapDoc,
    like: &DeleteTarget,
    expected_id: &str,
) -> Option<DeleteTarget> {
    if expected_id.is_empty() {
        return None;
    }
    match like {
        DeleteTarget::RoadmapCategory { index } => {
            let resolved = doc
                .categories
                .get(*index)
                .filter(|c| c.id == expected_id)
                .map(|_| *index)
                .or_else(|| doc.categories.iter().position(|c| c.id == expected_id))?;
            Some(DeleteTarget::RoadmapCategory { index: resolved })
        }
        DeleteTarget::RoadmapTask { category, task } => {
            let direct = doc
                .categories
                .get(*category)
                .and_then(|c| c.tasks.get(*task))
                .is_some_and(|t| t.id == expected_id);
            if direct {
                return Some(DeleteTarget::RoadmapTask {
                    category: *category,
                    task: *task,
                });
            }
            for (ci, cat) in doc.categories.iter().enumerate() {
                if let Some(ti) = cat.tasks.iter().position(|t| t.id == expected_id) {
                    return Some(DeleteTarget::RoadmapTask {
                        category: ci,
                        task: ti,
                    });
                }
            }
            None
        }
        DeleteTarget::RoadmapNode {
            category,
            task,
            node,
        } => {
            let direct = doc
                .categories
                .get(*category)
                .and_then(|c| c.tasks.get(*task))
                .and_then(|t| t.nodes.get(*node))
                .is_some_and(|n| n.id == expected_id);
            if direct {
                return Some(DeleteTarget::RoadmapNode {
                    category: *category,
                    task: *task,
                    node: *node,
                });
            }
            for (ci, cat) in doc.categories.iter().enumerate() {
                for (ti, t) in cat.tasks.iter().enumerate() {
                    if let Some(ni) = t.nodes.iter().position(|n| n.id == expected_id) {
                        return Some(DeleteTarget::RoadmapNode {
                            category: ci,
                            task: ti,
                            node: ni,
                        });
                    }
                }
            }
            None
        }
        DeleteTarget::WeeklyGroup { .. } | DeleteTarget::WeeklyTask { .. } => None,
    }
}

/// 原子删除：先在临时副本中按 `expected_id` 重定位再删除，目标不存在时 doc 完全不变并返回 Err。
fn resolve_and_remove(
    doc: &mut RoadmapDoc,
    target: &DeleteTarget,
    expected_id: &str,
) -> Result<(), String> {
    let resolved = find_target_by_id(doc, target, expected_id)
        .ok_or_else(|| "待删除内容已不存在，未删除其它数据".to_string())?;
    let mut temp = doc.clone();
    if !apply_delete_target(&mut temp, &resolved) {
        return Err("待删除内容已不存在，未删除其它数据".into());
    }
    *doc = temp;
    Ok(())
}

fn move_within_doc(
    doc: &mut RoadmapDoc,
    action: &RoadEditAction,
) -> Result<Option<String>, String> {
    // 返回移动后仍应选中的类别 id（针对类别交换）。
    match action {
        RoadEditAction::SwapCategory(a, b) => {
            let other = (*b as isize)
                .checked_add(0)
                .ok_or_else(|| "类别下标无效".to_string())? as usize;
            let _ = other;
            let target_idx = *b;
            if *a >= doc.categories.len() || target_idx >= doc.categories.len() {
                return Err("类别位置已变化，未移动".into());
            }
            let keep_id = doc.categories.get(target_idx).map(|c| c.id.clone());
            doc.categories.swap(*a, target_idx);
            Ok(keep_id)
        }
        RoadEditAction::SwapTask(ci, ti, other_ti) => {
            let cat = doc
                .categories
                .get_mut(*ci)
                .ok_or_else(|| "类别不存在".to_string())?;
            if *ti >= cat.tasks.len() || *other_ti >= cat.tasks.len() {
                return Err("重点任务位置已变化，未移动".into());
            }
            cat.tasks.swap(*ti, *other_ti);
            Ok(None)
        }
        RoadEditAction::SwapNode(ci, ti, ni, other_ni) => {
            let task = doc
                .categories
                .get_mut(*ci)
                .and_then(|c| c.tasks.get_mut(*ti))
                .ok_or_else(|| "重点任务不存在".to_string())?;
            if *ni >= task.nodes.len() || *other_ni >= task.nodes.len() {
                return Err("节点位置已变化，未移动".into());
            }
            task.nodes.swap(*ni, *other_ni);
            Ok(None)
        }
        RoadEditAction::CopyTask(ci, ti) => {
            let orig = doc
                .categories
                .get(*ci)
                .and_then(|c| c.tasks.get(*ti))
                .cloned()
                .ok_or_else(|| "待复制重点任务不存在".to_string())?;
            let mut copy = copied_task(&orig);
            copy.code = unique_task_code(doc, *ci, &copy.code);
            let insert_at = (ti + 1).min(doc.categories[*ci].tasks.len());
            doc.categories[*ci].tasks.insert(insert_at, copy);
            Ok(None)
        }
    }
}

fn visible_task_order(
    category: &RoadCategory,
    visible_nodes: &[(usize, usize, &RoadNode)],
    filter_empty: bool,
) -> Vec<usize> {
    if filter_empty {
        (0..category.tasks.len()).collect()
    } else {
        let mut order: Vec<usize> = Vec::new();
        for (ti, _, _) in visible_nodes {
            if !order.contains(ti) {
                order.push(*ti);
            }
        }
        order
    }
}

fn node_matches_filter(
    filter: &RoadmapFilter,
    category: &RoadCategory,
    task: &RoadTask,
    node: &RoadNode,
) -> bool {
    filter.matches_node(category, task, node)
}

/// 状态统计基于「除 status 外其它筛选全部满足」的当前类别节点集合（V02）。
/// 返回 `(五态计数, 含 status 筛选后的可见节点数, 含 status 筛选后的可见任务数)`。
pub(super) fn status_counts_excluding_status(
    category: &RoadCategory,
    filter: &RoadmapFilter,
) -> ([usize; 5], usize, usize) {
    status_counts_for_categories(std::iter::once(category), filter)
}

pub(super) fn status_counts_for_categories<'a>(
    categories: impl Iterator<Item = &'a RoadCategory>,
    filter: &RoadmapFilter,
) -> ([usize; 5], usize, usize) {
    let mut base_filter = filter.clone();
    base_filter.status.clear();
    let mut counts = [0usize; 5];
    let mut visible_node_count = 0usize;
    let mut visible_task_set = std::collections::HashSet::new();
    for (ci, category) in categories.enumerate() {
        for (ti, task) in category.tasks.iter().enumerate() {
            for node in &task.nodes {
                if node_matches_filter(&base_filter, category, task, node) {
                    let st = node.effective_status();
                    if let Some(idx) = NodeStatus::ALL.iter().position(|s| *s == st) {
                        counts[idx] += 1;
                    }
                    if node_matches_filter(filter, category, task, node) {
                        visible_node_count += 1;
                        visible_task_set.insert((ci, ti));
                    }
                }
            }
        }
    }
    (counts, visible_node_count, visible_task_set.len())
}

// ───────────────────────────── 主入口 ─────────────────────────────

#[allow(clippy::too_many_arguments)]
pub(super) fn show(ui: &mut egui::Ui, store: &mut Store, tab: &mut PlanTab, state: &mut State) {
    ensure_official_fonts(ui.ctx());
    #[cfg(test)]
    apply_debug_scene(state, tab);

    let previous_view = tab.roadmap_view;
    let mut road_view = previous_view;
    let archived = tab.archived;
    let manuscript_id = tab.manuscript_id;

    if let LoadedDoc::Roadmap(doc) = &tab.doc {
        tab.category_tab = tab.category_tab.min(doc.categories.len());
    }

    let mut pending_modal: Option<Modal> = None;
    let mut want_export = false;
    let mut want_import = false;
    let mut toggle_request: Option<(String, usize)> = None;
    let mut edit_action: Option<RoadEditAction> = None;
    let mut filter_focus_requested = state.filter_focus_requested;

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        if let LoadedDoc::Roadmap(doc) = &tab.doc {
            let mut wrap_text = tab.wrap_text;
            roadmap_top_bar(
                ui,
                doc,
                archived,
                &mut road_view,
                &mut wrap_text,
                tab.category_tab,
                &tab.filter.category_id,
                tab.selected_task.as_deref(),
                &mut pending_modal,
                &mut want_export,
                &mut want_import,
            );
            tab.wrap_text = wrap_text;
        }

        if road_view == RoadmapView::Grid {
            if previous_view != RoadmapView::Grid
                && let LoadedDoc::Roadmap(doc) = &tab.doc
            {
                if !tab.filter.category_id.trim().is_empty() {
                    if let Some(index) = doc
                        .categories
                        .iter()
                        .position(|c| c.id == tab.filter.category_id)
                    {
                        tab.category_tab = category_tab_for_real(index);
                    }
                } else if !tab.filter.category.trim().is_empty()
                    && let Some(index) = doc
                        .categories
                        .iter()
                        .position(|c| c.name.trim() == tab.filter.category.trim())
                {
                    tab.category_tab = category_tab_for_real(index);
                }
            }
            tab.filter.category_id.clear();
            tab.filter.category.clear();
        } else if let LoadedDoc::Roadmap(doc) = &tab.doc
            && !tab.filter.category_id.trim().is_empty()
            && doc
                .categories
                .iter()
                .all(|c| c.id != tab.filter.category_id)
        {
            tab.filter.category_id.clear();
            tab.filter.category.clear();
        }
        tab.roadmap_view = road_view;
    });

    let date_cache_key = egui::Id::unique(("road_last_valid_due_range", manuscript_id));
    let last_valid_dates = ui
        .ctx()
        .data(|d| d.get_temp::<(String, String)>(date_cache_key));
    let (effective_filter, buffered_dates, next_cache) =
        resolve_effective_filter(&tab.filter, last_valid_dates.as_ref());
    if let Some(pair) = next_cache {
        ui.ctx().data_mut(|d| d.insert_temp(date_cache_key, pair));
    }

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        if let LoadedDoc::Roadmap(doc) = &tab.doc {
            let categories: Vec<(String, String)> = doc
                .categories
                .iter()
                .map(|c| (c.id.clone(), c.name.clone()))
                .collect();
            let summary = overview::filter_summary(doc, &effective_filter, road_view);
            let show_date_granularity =
                road_view == RoadmapView::Grid || road_view == RoadmapView::Kanban;
            roadmap_filter_bar(
                ui,
                &mut tab.filter,
                &mut tab.date_granularity,
                &categories,
                road_view == RoadmapView::Kanban,
                show_date_granularity,
                summary,
                &mut filter_focus_requested,
                buffered_dates,
                manuscript_id,
            );
        }
        ui.add_space(2.0);
    });
    state.filter_focus_requested = filter_focus_requested;

    let mut selected_task = tab.selected_task.clone();
    if road_view == RoadmapView::Grid {
        if let LoadedDoc::Roadmap(doc) = &tab.doc {
            if doc.categories.is_empty() {
                egui::Frame::new()
                    .fill(theme::surface_sunk())
                    .corner_radius(theme::chrome_radius(6))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(
                                "这份路线图还没有类别。可新建类别或直接导入 Excel。",
                            )
                            .color(theme::text_soft()),
                        );
                        if !archived
                            && ui
                                .add(theme::secondary_icon_button(
                                    theme::Icon::Plus,
                                    "新建第一个类别",
                                ))
                                .clicked()
                        {
                            pending_modal = Some(Modal::Category {
                                editing: None,
                                name: String::new(),
                            });
                        }
                    });
            } else {
                category_filter_bar(
                    ui,
                    doc,
                    manuscript_id,
                    &mut tab.category_tab,
                    &mut tab.filter,
                    &effective_filter,
                    archived,
                    &mut edit_action,
                    &mut pending_modal,
                );
                let active_cat = active_category_filter(tab);
                let groups = grid_visible_groups(doc, &effective_filter, active_cat);
                let filter_empty = !has_grid_node_filters(&effective_filter);
                let wrap_text = tab.wrap_text;
                grid_table(
                    ui,
                    &groups,
                    archived,
                    filter_empty,
                    wrap_text,
                    tab.date_granularity,
                    &mut pending_modal,
                    &mut toggle_request,
                    &mut edit_action,
                    &mut selected_task,
                );
            }
        }
    } else if let LoadedDoc::Roadmap(doc) = &tab.doc {
        overview::show_view(
            ui,
            doc,
            road_view,
            &mut tab.filter,
            &effective_filter,
            &mut tab.horizon,
            &mut tab.granularity,
            tab.date_granularity,
            &mut tab.gantt_page,
            &mut tab.matrix_cell,
            &mut selected_task,
            &mut pending_modal,
            archived,
            manuscript_id,
        );
    }
    tab.selected_task = selected_task;

    let mut did_toggle = false;
    if let Some((node_id, item_index)) = toggle_request.take() {
        let can_toggle = match &tab.doc {
            LoadedDoc::Roadmap(doc) => doc
                .categories
                .iter()
                .flat_map(|c| c.tasks.iter())
                .flat_map(|t| t.nodes.iter())
                .find(|n| n.id == node_id)
                .and_then(|n| n.acceptance_list().get(item_index).cloned())
                .is_some_and(|item| !item.text.trim().is_empty()),
            _ => false,
        };
        if can_toggle {
            tab.push_undo();
            if let LoadedDoc::Roadmap(doc) = &mut tab.doc {
                let mut changed = false;
                for cat in &mut doc.categories {
                    for task in &mut cat.tasks {
                        if let Some(node) = task.nodes.iter_mut().find(|node| node.id == node_id) {
                            let mut items = node.acceptance_list();
                            if let Some(item) = items.get_mut(item_index) {
                                item.done = !item.done;
                                node.acceptance_items = items;
                                node.sync_acceptance_text();
                                node.status = node.effective_status();
                                changed = true;
                            }
                            break;
                        }
                    }
                }
                did_toggle = changed;
                if changed {
                    match store.save_roadmap_with_comment(doc, "检验标准确认") {
                        Ok(_) => state.ok("已更新检验标准确认"),
                        Err(error) => state.fail(format!("保存检验标准确认失败：{error:#}")),
                    }
                }
            }
        }
    }
    if did_toggle && let Err(error) = tab.reload(store) {
        tab.error = Some(format!("重新读取计划失败：{error}"));
    }

    let mut edit_actions: Vec<RoadEditAction> = edit_action.take().into_iter().collect();
    let mut manual_status_actions: Vec<(String, NodeStatus)> = Vec::new();
    for act in overview::drain_actions(ui.ctx()) {
        match act {
            overview::OverviewAction::EditRoadTask(edit) => edit_actions.push(edit),
            overview::OverviewAction::SetManualStatus { node_id, status } => {
                manual_status_actions.push((node_id, status));
            }
        }
    }

    for (node_id, status) in manual_status_actions {
        let can_apply = match &tab.doc {
            LoadedDoc::Roadmap(doc) => doc
                .categories
                .iter()
                .flat_map(|c| c.tasks.iter())
                .flat_map(|t| t.nodes.iter())
                .find(|n| n.id == node_id)
                .is_some_and(overview::manual_status_editable),
            _ => false,
        };
        if !can_apply {
            continue;
        }
        tab.push_undo();
        if let LoadedDoc::Roadmap(doc) = &mut tab.doc {
            for cat in &mut doc.categories {
                let mut hit = false;
                for task in &mut cat.tasks {
                    if let Some(node) = task.nodes.iter_mut().find(|n| n.id == node_id) {
                        node.status = status;
                        hit = true;
                        break;
                    }
                }
                if hit {
                    break;
                }
            }
        }
        if let Err(err) = save_and_reload(store, tab, state, "调整节点状态") {
            state.fail(err);
        }
    }

    for action in edit_actions {
        let mut prepared = None;
        if let LoadedDoc::Roadmap(doc) = &tab.doc {
            let mut temp = doc.clone();
            match move_within_doc(&mut temp, &action) {
                Ok(keep_cat_id) => {
                    prepared = Some(Ok((
                        temp,
                        keep_cat_id,
                        matches!(action, RoadEditAction::CopyTask(..)),
                        if let RoadEditAction::CopyTask(ci, _) = &action {
                            Some(*ci)
                        } else {
                            None
                        },
                    )))
                }
                Err(err) => prepared = Some(Err(err)),
            }
        }
        match prepared {
            Some(Ok((temp, keep_cat_id, is_copy_task, copy_ci))) => {
                tab.push_undo();
                if let LoadedDoc::Roadmap(doc) = &mut tab.doc {
                    *doc = temp;
                }
                let comment = if is_copy_task {
                    "复制重点任务"
                } else {
                    "调整排序"
                };
                if save_and_reload(store, tab, state, comment).is_ok()
                    && let LoadedDoc::Roadmap(doc) = &tab.doc
                {
                    if is_copy_task {
                        if let Some(copy_ci) = copy_ci {
                            let ci = copy_ci.min(doc.categories.len().saturating_sub(1));
                            tab.category_tab = category_tab_for_real(ci);
                        }
                    } else if let Some(id) = keep_cat_id
                        && let Some(idx) = doc.categories.iter().position(|c| c.id == id)
                    {
                        tab.category_tab = category_tab_for_real(idx);
                    }
                }
            }
            Some(Err(err)) => state.fail(err),
            None => {}
        }
    }

    if want_export && let LoadedDoc::Roadmap(doc) = &tab.doc {
        if let Some(err) = tab.filter.validation_error() {
            state.fail(format!("无法导出：{err}"));
        } else {
            let export_filter = build_roadmap_export_filter(
                &tab.filter,
                doc,
                road_view,
                active_category_filter(tab),
            );
            let filtered = export_filter.apply(doc);
            let matched_nodes: usize = filtered
                .categories
                .iter()
                .flat_map(|c| c.tasks.iter())
                .map(|t| t.nodes.len())
                .sum();
            if !export_filter.is_empty() && matched_nodes == 0 {
                state.fail("当前筛选下没有可导出的节点，请调整筛选条件");
            } else {
                state.action = Some(Action::ExportRoadmap {
                    doc: doc.clone(),
                    filter: export_filter,
                    date_granularity: tab.date_granularity,
                });
            }
        }
    }

    if want_import {
        state.request_import_into(manuscript_id);
    }

    let modal = tab.modal.take().or(pending_modal);
    sync_modal_focus_session(ui.ctx(), manuscript_id, modal.as_ref());
    if let Some(modal) = modal {
        let keep = handle_modal(ui, store, tab, state, modal);
        if let Some(modal) = keep {
            tab.modal = Some(modal);
        }
    }
}

/// 测试/样张专用内存场景：不写数据库。
///
/// 注意 `show_plan_tab` 在创建 tab 时会 `state.debug_open.take()` 消费未知场景名，
/// 因此同时支持通过未被消费的 `state.debug_task_code` 传入场景名（两者任一命中即执行）。
#[cfg(test)]
fn apply_debug_scene(state: &mut State, tab: &mut PlanTab) {
    // 仅保留主线程 mod.rs 未处理的自定义场景，避免重复处理。
    const SCENES: [&str; 3] = [
        "road_kanban_none",
        "road_gantt_overlap",
        "archived_road_modal",
    ];
    let mut scene: Option<&'static str> = None;
    if let Some(open) = state.debug_open
        && SCENES.contains(&open)
    {
        scene = state.debug_open.take();
    }
    if scene.is_none() && SCENES.contains(&state.debug_task_code.as_str()) {
        let found = SCENES
            .iter()
            .find(|s| **s == state.debug_task_code.as_str())
            .copied();
        if found.is_some() {
            state.debug_task_code.clear();
        }
        scene = found;
    }
    let Some(scene) = scene else {
        return;
    };
    match scene {
        "road_kanban_none" => {
            tab.roadmap_view = RoadmapView::Kanban;
            if let LoadedDoc::Roadmap(doc) = &mut tab.doc {
                let mut added = 0usize;
                for cat in &mut doc.categories {
                    for task in &mut cat.tasks {
                        for node in &mut task.nodes {
                            if added < 6 {
                                node.acceptance.clear();
                                node.acceptance_items.clear();
                                node.status = NodeStatus::None;
                                node.due_date = "2099-12-31".into();
                                added += 1;
                            }
                        }
                    }
                }
            }
        }
        "road_gantt_overlap" => {
            tab.roadmap_view = RoadmapView::Gantt;
            tab.horizon = crate::work_plan_ui::HorizonPreset::Year1;
            if let LoadedDoc::Roadmap(doc) = &mut tab.doc
                && let Some(task) = doc
                    .categories
                    .iter_mut()
                    .flat_map(|c| c.tasks.iter_mut())
                    .find(|t| !t.nodes.is_empty())
            {
                let base = task.nodes[0].clone();
                let due = if base.due_date.trim().is_empty() {
                    "2026-06-15".to_string()
                } else {
                    base.due_date.clone()
                };
                task.nodes[0].due_date = due.clone();
                for i in 1..5 {
                    let mut n = base.clone();
                    n.id = uuid::Uuid::new_v4().to_string();
                    n.due_date = due.clone();
                    n.name = format!("{}（同月{i}）", base.name.trim());
                    task.nodes.push(n);
                }
            }
        }
        "archived_road_modal" => {
            tab.archived = true;
            if let LoadedDoc::Roadmap(doc) = &tab.doc {
                for (ci, cat) in doc.categories.iter().enumerate() {
                    if let Some((ti, task)) = cat
                        .tasks
                        .iter()
                        .enumerate()
                        .find(|(_, t)| !t.nodes.is_empty())
                    {
                        tab.modal = Some(Modal::Node {
                            category: ci,
                            task: ti,
                            editing: Some(0),
                            node: task.nodes[0].clone(),
                        });
                        break;
                    }
                }
            }
        }
        _ => {}
    }
}

// ───────────────────────────── 工具条 / 视图切换 / 筛选条 ─────────────────────────────

#[allow(clippy::too_many_arguments)]
fn roadmap_top_bar(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    archived: bool,
    view: &mut RoadmapView,
    wrap_text: &mut bool,
    category_tab: usize,
    filter_category_id: &str,
    selected_task: Option<&str>,
    pending_modal: &mut Option<Modal>,
    want_export: &mut bool,
    want_import: &mut bool,
) {
    let title = if doc.title.trim().is_empty() {
        "未命名路线图"
    } else {
        doc.title.trim()
    };
    let view_labels = ["明细网格", "战略全景", "责任矩阵", "推进看板"];
    let view_w = seg_labels_width(ui, &view_labels);
    let wrap_w = if *view == RoadmapView::Grid {
        seg_labels_width(ui, &["单行", "换行"]) + 4.0
    } else {
        0.0
    };
    let actions_w = if archived { 110.0 } else { 248.0 };

    // 右槽为 right_to_left 布局：按最右先写顺序 -> 元数据、版本、导出、新建（视觉左到右：新建…元数据）。
    let mut emit_actions_rtl = |ui: &mut egui::Ui| {
        let more_btn = tool_icon_button(
            ui,
            theme::Icon::Ellipsis,
            "更多操作",
            "更多操作：导入、版本、元数据",
        );
        egui::Popup::menu(&more_btn).width(250.0).show(|ui| {
            ui.set_min_width(236.0);
            if ui
                .add_enabled(
                    !archived,
                    theme::menu_item(theme::Icon::Import, "从 Excel 导入更新到当前计划…"),
                )
                .on_hover_text(if archived {
                    "已归档计划为只读，不能导入更新"
                } else {
                    "选择 Excel 文件并预填更新到当前计划（追加新版本）"
                })
                .clicked()
            {
                *want_import = true;
                ui.close();
            }
            ui.separator();
            if ui
                .add(theme::menu_item(theme::Icon::History, "版本"))
                .clicked()
            {
                *pending_modal = Some(Modal::Versions {
                    list: Vec::new(),
                    confirm: None,
                });
                ui.close();
            }
            if ui
                .add_enabled(!archived, theme::menu_item(theme::Icon::Edit, "元数据"))
                .on_hover_text("编辑标题、备注与版本说明")
                .clicked()
            {
                *pending_modal = Some(Modal::Metadata {
                    title: doc.title.clone(),
                    note: doc.note.clone(),
                    comment: String::new(),
                });
                ui.close();
            }
        });
        let export_btn = ui
            .scope(|ui| {
                ui.spacing_mut().button_padding = egui::vec2(9.0, 3.0);
                ui.add(
                    egui::Button::image_and_text(
                        theme::Icon::FileDown.image_sized(14.0),
                        egui::RichText::new("导出")
                            .size(13.0)
                            .color(theme::text())
                            .strong(),
                    )
                    .image_tint_follows_text_color(true)
                    .fill(theme::surface())
                    .stroke(egui::Stroke::new(1.0, theme::border_strong()))
                    .corner_radius(theme::chrome_radius(6))
                    .min_size(egui::vec2(0.0, 26.0)),
                )
            })
            .inner
            .on_hover_text("按当前筛选条件导出 Excel");
        if export_btn.clicked() {
            *want_export = true;
        }
        if !archived {
            let new_btn = ui
                .scope(|ui| {
                    ui.spacing_mut().button_padding = egui::vec2(8.0, 3.0);
                    ui.add(
                        egui::Button::image_and_text(
                            theme::Icon::Plus.image_sized(14.0),
                            egui::RichText::new("新建")
                                .size(13.0)
                                .color(theme::text())
                                .strong(),
                        )
                        .right_text(theme::Icon::ChevronDown.image_sized(12.0))
                        .image_tint_follows_text_color(true)
                        .fill(theme::accent_soft())
                        .stroke(egui::Stroke::new(1.0, theme::border()))
                        .corner_radius(theme::chrome_radius(6))
                        .min_size(egui::vec2(0.0, 26.0)),
                    )
                })
                .inner
                .on_hover_text("新建类别、重点任务或节点");
            egui::Popup::menu(&new_btn).show(|ui| {
                if ui
                    .add(theme::menu_item(theme::Icon::Folder, "新建类别"))
                    .clicked()
                {
                    *pending_modal = Some(Modal::Category {
                        editing: None,
                        name: String::new(),
                    });
                    ui.close();
                }
                if ui
                    .add(theme::menu_item(theme::Icon::Plus, "新建重点任务…"))
                    .clicked()
                {
                    if doc.categories.is_empty() {
                        *pending_modal = Some(Modal::Category {
                            editing: None,
                            name: String::new(),
                        });
                    } else {
                        let ci = default_category_index(doc, category_tab, filter_category_id);
                        *pending_modal = Some(Modal::RoadTask {
                            category: ci,
                            editing: None,
                            code: next_road_task_code(doc),
                            subcategory: String::new(),
                            name: String::new(),
                        });
                    }
                    ui.close();
                }
                if ui
                    .add(theme::menu_item(theme::Icon::FilePlus, "新建节点…"))
                    .clicked()
                {
                    if let Some((ci, ti)) = super::roadmap::default_node_parent(
                        doc,
                        category_tab,
                        filter_category_id,
                        selected_task,
                    ) {
                        *pending_modal = Some(Modal::Node {
                            category: ci,
                            task: ti,
                            editing: None,
                            node: blank_node_with_default_item(),
                        });
                    } else if !doc.categories.is_empty() {
                        let ci = default_category_index(doc, category_tab, filter_category_id);
                        *pending_modal = Some(Modal::RoadTask {
                            category: ci,
                            editing: None,
                            code: next_road_task_code(doc),
                            subcategory: String::new(),
                            name: String::new(),
                        });
                    } else {
                        *pending_modal = Some(Modal::Category {
                            editing: None,
                            name: String::new(),
                        });
                    }
                    ui.close();
                }
            });
        }
    };

    let emit_title = |ui: &mut egui::Ui, max_w: f32| {
        let chip_room = if archived { 68.0 } else { 4.0 };
        let title_w = (max_w - chip_room).max(48.0);
        ui.allocate_ui_with_layout(
            egui::vec2(title_w, TOOL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().interact_size.y = TOOL_H;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(title)
                            .font(grid::font_title(18.0))
                            .color(theme::text()),
                    )
                    .truncate(),
                )
                .on_hover_text(title);
            },
        );
        if archived {
            ui.add(
                egui::Label::new(
                    egui::RichText::new("已归档")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .wrap_mode(egui::TextWrapMode::Extend),
            );
        }
    };

    let mut emit_views = |ui: &mut egui::Ui| {
        ui.spacing_mut().interact_size.y = TOOL_H;
        compact_segmented(ui, |ui| {
            for value in [
                RoadmapView::Grid,
                RoadmapView::Gantt,
                RoadmapView::Matrix,
                RoadmapView::Kanban,
            ] {
                if compact_selected_label(ui, *view == value, value.label()).clicked() {
                    *view = value;
                }
            }
        });
        if *view == RoadmapView::Grid {
            tool_divider(ui);
            compact_segmented(ui, |ui| {
                if compact_selected_label(ui, !*wrap_text, "单行")
                    .on_hover_text("单行省略显示")
                    .clicked()
                {
                    *wrap_text = false;
                }
                if compact_selected_label(ui, *wrap_text, "换行")
                    .on_hover_text("自动换行显示全文")
                    .clicked()
                {
                    *wrap_text = true;
                }
            });
        }
    };

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let avail_w = ui.available_width();
        let single_min = view_w + wrap_w + actions_w + 240.0;
        if avail_w >= single_min
            && let Some((band, l_rect, r_rect)) = split_band_rects(ui, 200.0, actions_w, TOOL_H)
        {
            {
                let mut l_ui = band_child_ui(ui, l_rect);
                l_ui.spacing_mut().item_spacing.x = 6.0;
                let title_room = (l_rect.width() - view_w - wrap_w - 30.0).max(80.0);
                emit_title(&mut l_ui, title_room);
                if title_room > 110.0 {
                    tool_divider(&mut l_ui);
                }
                emit_views(&mut l_ui);
            }
            {
                let mut r_ui = band_right_child_ui(ui, r_rect);
                emit_actions_rtl(&mut r_ui);
            }
            ui.advance_cursor_after_rect(band);
        } else {
            toolbar_split(
                ui,
                110.0,
                actions_w,
                TOOL_H,
                |ui| {
                    let w = ui.available_width();
                    emit_title(ui, w);
                },
                |ui| emit_actions_rtl(ui),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = TOOL_H;
                emit_views(ui);
            });
        }
    });
}

/// 类别（分类）筛选下拉：筛选行与总览右侧图例栏共用同一套精确匹配逻辑与悬浮菜单。
pub(super) fn category_filter_dropdown(
    ui: &mut egui::Ui,
    filter: &mut RoadmapFilter,
    categories: &[(String, String)],
    width: f32,
) {
    let current_name = if !filter.category_id.trim().is_empty() {
        categories
            .iter()
            .find(|(id, _)| id == &filter.category_id)
            .map(|(_, name)| name.trim().to_string())
            .unwrap_or_else(|| filter.category.trim().to_string())
    } else if !filter.category.trim().is_empty() {
        filter.category.trim().to_string()
    } else {
        String::new()
    };
    let full_label = if current_name.is_empty() {
        "全部类别".to_string()
    } else {
        current_name.clone()
    };
    let text_room = (width - 34.0).max(40.0);
    let shown = ellipsize_width(ui, &full_label, text_room, 12.5);
    let btn = ui
        .add(theme::dropdown_button(shown, width).min_size(egui::vec2(width, 26.0)))
        .on_hover_text(format!(
            "分类（类别筛选）：{full_label}\n精确匹配类别（不与同名片段串组）"
        ));
    egui::Popup::menu(&btn)
        .width(200.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_min_width(180.0);
            if selected_label(ui, filter.category_id.trim().is_empty(), "全部类别").clicked() {
                filter.category_id.clear();
                filter.category.clear();
                ui.close();
            }
            ui.set_max_width(240.0);
            for (id, name) in categories {
                let display = ellipsize_width(ui, name.trim(), 210.0, 13.0);
                if selected_label(
                    ui,
                    filter.category_id == id.as_str() && !filter.category_id.is_empty(),
                    &display,
                )
                .on_hover_text(name.trim())
                .clicked()
                {
                    filter.category_id = id.clone();
                    filter.category = name.trim().to_string();
                    ui.close();
                }
            }
        });
}

fn default_category_index(
    doc: &RoadmapDoc,
    category_tab: usize,
    filter_category_id: &str,
) -> usize {
    if !filter_category_id.trim().is_empty()
        && let Some(idx) = doc
            .categories
            .iter()
            .position(|c| c.id == filter_category_id)
    {
        return idx;
    }
    active_category_index(category_tab, doc.categories.len())
        .unwrap_or(ALL_CATEGORIES_TAB)
        .min(doc.categories.len().saturating_sub(1))
}

fn default_node_parent(
    doc: &RoadmapDoc,
    category_tab: usize,
    filter_category_id: &str,
    selected_task: Option<&str>,
) -> Option<(usize, usize)> {
    if let Some(sel) = selected_task.map(str::trim).filter(|s| !s.is_empty()) {
        for (ci, cat) in doc.categories.iter().enumerate() {
            for (ti, t) in cat.tasks.iter().enumerate() {
                if t.id == sel {
                    return Some((ci, ti));
                }
            }
            for (ti, t) in cat.tasks.iter().enumerate() {
                if t.nodes.iter().any(|n| n.id == sel) {
                    return Some((ci, ti));
                }
            }
        }
    }
    let preferred_ci = default_category_index(doc, category_tab, filter_category_id);
    if let Some(cat) = doc.categories.get(preferred_ci)
        && !cat.tasks.is_empty()
    {
        return Some((preferred_ci, 0));
    }
    for (ci, cat) in doc.categories.iter().enumerate() {
        if !cat.tasks.is_empty() {
            return Some((ci, 0));
        }
    }
    None
}

/// 按像素宽度截断字符串（末尾加省略号），保证下拉按钮不被超长类别名撑爆。
pub(super) fn ellipsize_width(ui: &egui::Ui, text: &str, max_w: f32, font_size: f32) -> String {
    let font = egui::FontId::proportional(font_size);
    let measure = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_string(), font.clone(), theme::text())
            .size()
            .x
    };
    timeline::truncate_with_ellipsis(text, max_w, measure)
}

/// 路线图第 2 栏：紧凑筛选行（起止日期合成区间组 + 日期显示粒度切换，其余条件 hint 内置），右侧可附当前视图计数摘要。
#[allow(clippy::too_many_arguments)]
fn roadmap_filter_bar(
    ui: &mut egui::Ui,
    filter: &mut RoadmapFilter,
    date_granularity: &mut DateGranularity,
    categories: &[(String, String)],
    show_category: bool,
    show_date_granularity: bool,
    summary: Option<String>,
    filter_focus_requested: &mut bool,
    buffered_dates: bool,
    manuscript_id: i64,
) {
    let roomy = ui.available_width() >= 1080.0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
        ui.spacing_mut().interact_size.y = TOOL_H;
        filter_tag(ui, "筛选");
        if show_category {
            category_filter_dropdown(ui, filter, categories, if roomy { 120.0 } else { 106.0 });
            tool_divider(ui);
        }

        let date_w = if roomy { 88.0 } else { 80.0 };
        let date_group_w = date_w * 2.0 + 86.0;
        ui.allocate_ui_with_layout(
            egui::vec2(date_group_w, TOOL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.spacing_mut().interact_size.y = TOOL_H;
                tool_field(
                    ui,
                    &mut filter.due_from,
                    "开始日期",
                    date_w,
                    Some("含当天：可填 2026-07-15；只填 2026-07 按 1 日，只填 2026 按 1 月 1 日；右侧按钮日历点选"),
                );
                date_input::compact_picker(
                    ui,
                    egui::Id::unique(("road_filter_due_from_cal", manuscript_id)),
                    &mut filter.due_from,
                    "选择开始日期",
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new("~")
                            .size(12.0)
                            .color(theme::text_soft()),
                    )
                    .wrap_mode(egui::TextWrapMode::Extend),
                );
                tool_field(
                    ui,
                    &mut filter.due_to,
                    "结束日期",
                    date_w,
                    Some("含当天：可填 2026-07-15；只填 2026-07 按当月最后一天，只填 2026 按 12 月 31 日；右侧按钮日历点选"),
                );
                date_input::compact_picker(
                    ui,
                    egui::Id::unique(("road_filter_due_to_cal", manuscript_id)),
                    &mut filter.due_to,
                    "选择结束日期",
                );
            },
        );

        if show_date_granularity {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().interact_size.y = TOOL_H;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new("日期显示")
                            .size(12.0)
                            .color(theme::text_soft()),
                    )
                    .wrap_mode(egui::TextWrapMode::Extend),
                );
                egui::ComboBox::from_id_salt("roadmap_date_granularity")
                    .selected_text(
                        egui::RichText::new(format!("按{}", date_granularity.label()))
                            .size(12.5)
                            .color(theme::text()),
                    )
                    .width(if roomy { 82.0 } else { 76.0 })
                    .show_ui(ui, |ui| {
                        for option in DateGranularity::ALL {
                            let text = format!("按{}", option.label());
                            if selected_label(ui, *date_granularity == option, &text).clicked() {
                                *date_granularity = option;
                                ui.close();
                            }
                        }
                    })
                    .response
                    .on_hover_text(
                        "节点日期在界面上的显示粒度（明细网格与看板生效）；导出 Excel 恒写完整年月日、不丢日精度；悬停日期可看完整年月日",
                    );
            });
        }

        tool_field(
            ui,
            &mut filter.subcategory,
            "子类别",
            if roomy { 78.0 } else { 66.0 },
            Some("按子类别筛选"),
        );
        tool_field(
            ui,
            &mut filter.owner,
            "责任人",
            if roomy { 78.0 } else { 66.0 },
            Some("按责任人姓名关键字筛选"),
        );
        tool_field(
            ui,
            &mut filter.unit,
            "单位",
            if roomy { 82.0 } else { 66.0 },
            Some("按责任单位关键字筛选"),
        );

        let status_text = if filter.status.trim().is_empty() {
            "全部状态".to_string()
        } else {
            filter.status.trim().to_string()
        };
        egui::ComboBox::from_id_salt("roadmap_filter_status")
            .selected_text(
                egui::RichText::new(status_text)
                    .size(12.5)
                    .color(theme::text()),
            )
            .width(if roomy { 106.0 } else { 98.0 })
            .show_ui(ui, |ui| {
                if selected_label(ui, filter.status.trim().is_empty(), "全部状态").clicked() {
                    filter.status.clear();
                    ui.close();
                }
                for option in NodeStatus::ALL {
                    if selected_label(
                        ui,
                        NodeStatus::from_filter_text(&filter.status) == Some(option)
                            || filter.status.trim() == option.label(),
                        option.label(),
                    )
                    .clicked()
                    {
                        filter.status = option.label().to_string();
                        ui.close();
                    }
                }
            });

        let keyword_w = if roomy { 122.0 } else { 96.0 };
        let kw_resp = ui.add(
            egui::TextEdit::singleline(&mut filter.keyword)
                .hint_text(
                    egui::RichText::new("关键词")
                        .size(13.0)
                        .color(theme::text_soft()),
                )
                .font(grid::font_ui(13.0))
                .desired_width(keyword_w)
                .margin(egui::Margin::symmetric(7, 3)),
        );
        if *filter_focus_requested {
            kw_resp.request_focus();
            *filter_focus_requested = false;
        }
        kw_resp.on_hover_text("搜索任务、节点、成果、检验标准、类别、责任单位与责任人");

        let mut clear_clicked = false;
        if !filter.is_empty() || !filter.category_id.trim().is_empty() {
            clear_clicked = tool_action_button(ui, theme::Icon::SearchClear, "清空筛选", false)
                .on_hover_text("清空全部筛选条件（含类别与状态）")
                .clicked();
        }
        if clear_clicked {
            *filter = RoadmapFilter::default();
        }

        if let Some(err) = filter.validation_error() {
            let (tip_text, font) = if buffered_dates {
                (
                    "日期输入未完成，暂按原日期范围筛选".to_string(),
                    grid::font_ui(12.0),
                )
            } else {
                ("起止日期无效".to_string(), grid::font_ui(12.0))
            };
            let galley = ui.painter().layout_no_wrap(
                tip_text.clone(),
                font,
                theme::warn(),
            );
            let pill_w = galley.size().x + 32.0;
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(pill_w.max(96.0), 26.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, theme::chrome_radius(6), theme::surface());
            ui.painter().rect_stroke(
                rect,
                theme::chrome_radius(6),
                egui::Stroke::new(1.0, theme::warn()),
                egui::StrokeKind::Inside,
            );
            theme::Icon::TriangleAlert
                .image_sized(13.0)
                .tint(theme::warn())
                .paint_at(
                    ui,
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 14.0, rect.center().y),
                        egui::vec2(13.0, 13.0),
                    ),
                );
            ui.painter().galley(
                egui::pos2(
                    rect.left() + 24.0,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                theme::warn(),
            );
            ui.interact(
                rect,
                egui::Id::unique(("road_filter_err_tip", manuscript_id)),
                egui::Sense::hover(),
            )
            .on_hover_text(format!("{tip_text}\n{err}"));
        }

        if roomy && let Some(summary) = summary {
            let summary_tip = summary.clone();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().interact_size.y = TOOL_H;
                tool_divider(ui);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(summary)
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    )
                    .wrap_mode(egui::TextWrapMode::Truncate),
                )
                .on_hover_text(summary_tip);
            });
        }
    });
}

// ───────────────────────────── 类别 tab ─────────────────────────────

fn category_tabs_total_w(ui: &egui::Ui, doc: &RoadmapDoc, archived: bool) -> f32 {
    let font = egui::FontId::proportional(13.0);
    let total_tasks: usize = doc.categories.iter().map(|c| c.tasks.len()).sum();
    let all_galley =
        ui.painter()
            .layout_no_wrap(format!("全部  {total_tasks}"), font.clone(), theme::text());
    let mut w = (if archived { 4.0 } else { 32.0 }) + (all_galley.size().x + 16.0).max(56.0) + 4.0;
    for category in &doc.categories {
        let label = format!("{}  {}", category.name.trim(), category.tasks.len());
        let galley = ui
            .painter()
            .layout_no_wrap(label, font.clone(), theme::text());
        let tw = galley.size().x.min(220.0);
        w += (tw + 16.0).max(48.0) + 4.0;
    }
    w
}

/// 轻量类别标签条：24px 高页签，保留角色 Tab 无障碍信息、左右方向键、双击编辑、右键菜单与横滚。
#[allow(clippy::too_many_arguments)]
fn category_tabs_strip(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    manuscript_id: i64,
    category_tab: &mut usize,
    archived: bool,
    edit_action: &mut Option<RoadEditAction>,
    pending_modal: &mut Option<Modal>,
    in_scroll: bool,
) {
    let last_key = egui::Id::unique(("road_cat_tab_last_selected", manuscript_id));
    let last_selected = ui.ctx().data(|d| d.get_temp::<usize>(last_key));

    let mut render_strip = |ui: &mut egui::Ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().interact_size.y = 26.0;
            let mut tab_ids: Vec<egui::Id> =
                vec![egui::Id::unique(("road_category_tab_all", manuscript_id))];
            tab_ids.extend(doc.categories.iter().map(|category| {
                egui::Id::unique(("road_category_tab_id", manuscript_id, category.id.as_str()))
            }));
            let focused_idx = ui.ctx().memory(|m| {
                m.focused()
                    .and_then(|fid| tab_ids.iter().position(|id| *id == fid))
            });

            {
                let total_tasks: usize = doc.categories.iter().map(|c| c.tasks.len()).sum();
                let selected = *category_tab == ALL_CATEGORIES_TAB;
                let label = format!("全部  {total_tasks}");
                let text_color = if selected {
                    theme::text()
                } else {
                    theme::text_soft()
                };
                let font = egui::FontId::proportional(13.0);
                let galley = ui.painter().layout_no_wrap(label, font, text_color);
                let size = egui::vec2((galley.size().x + 16.0).max(56.0), 24.0);
                let id = tab_ids[0];
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let resp = ui
                    .interact(rect, id, egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Tab, ui.is_enabled(), selected, "全部")
                });
                let bg = if selected {
                    theme::accent_soft()
                } else if resp.hovered() {
                    theme::surface_hover()
                } else {
                    theme::surface_sunk()
                };
                ui.painter().rect_filled(rect, theme::chrome_radius(5), bg);
                let stroke_color = if selected {
                    theme::border_strong()
                } else {
                    theme::border()
                };
                ui.painter().rect_stroke(
                    rect,
                    theme::chrome_radius(5),
                    egui::Stroke::new(1.0, stroke_color),
                    egui::StrokeKind::Inside,
                );
                ui.painter().galley(
                    egui::pos2(
                        rect.center().x - galley.size().x / 2.0,
                        rect.center().y - galley.size().y / 2.0,
                    ),
                    galley,
                    text_color,
                );
                if selected && (last_selected != Some(ALL_CATEGORIES_TAB) || resp.has_focus()) {
                    resp.scroll_to_me(Some(egui::Align::Center));
                }
                let resp = resp.on_hover_text(
                    "全部类别：跨类别显示所有重点任务与匹配节点\n单击切换 · 左右方向键切换",
                );
                if resp.clicked() {
                    *category_tab = ALL_CATEGORIES_TAB;
                    resp.request_focus();
                }
                if !archived {
                    egui::Popup::context_menu(&resp).show(|ui| {
                        if ui
                            .add(theme::menu_item(theme::Icon::Folder, "新建类别"))
                            .clicked()
                        {
                            *pending_modal = Some(Modal::Category {
                                editing: None,
                                name: String::new(),
                            });
                            ui.close();
                        }
                    });
                }
            }

            for (ci, category) in doc.categories.iter().enumerate() {
                let enc = category_tab_for_real(ci);
                let selected = *category_tab == enc;
                let label = format!("{}  {}", category.name.trim(), category.tasks.len());
                let text_color = if selected {
                    theme::text()
                } else {
                    theme::text_soft()
                };
                let font = egui::FontId::proportional(13.0);
                let galley = ui
                    .painter()
                    .layout_no_wrap(label.clone(), font.clone(), text_color);
                let max_label_w = 220.0;
                let draw_galley = if galley.size().x > max_label_w {
                    let short = ellipsize_width(ui, &label, max_label_w, 13.0);
                    ui.painter().layout_no_wrap(short, font.clone(), text_color)
                } else {
                    galley
                };
                let size = egui::vec2((draw_galley.size().x + 16.0).max(48.0), 24.0);
                let id = tab_ids[enc];
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let resp = ui.interact(rect, id, egui::Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::Tab,
                        ui.is_enabled(),
                        selected,
                        category.name.trim(),
                    )
                });
                let bg = if selected {
                    theme::accent_soft()
                } else if resp.hovered() {
                    theme::surface_hover()
                } else {
                    theme::surface_sunk()
                };
                ui.painter().rect_filled(rect, theme::chrome_radius(5), bg);
                let (stroke_w, stroke_c) = if resp.has_focus() {
                    (1.5, theme::accent())
                } else if selected {
                    (1.0, theme::border_strong())
                } else {
                    (1.0, theme::border())
                };
                ui.painter().rect_stroke(
                    rect,
                    theme::chrome_radius(5),
                    egui::Stroke::new(stroke_w, stroke_c),
                    egui::StrokeKind::Inside,
                );
                ui.painter().galley(
                    egui::pos2(
                        rect.center().x - draw_galley.size().x / 2.0,
                        rect.center().y - draw_galley.size().y / 2.0,
                    ),
                    draw_galley,
                    if resp.hovered() && !selected {
                        theme::text()
                    } else {
                        text_color
                    },
                );
                if selected && (last_selected != Some(enc) || resp.has_focus()) {
                    resp.scroll_to_me(Some(egui::Align::Center));
                }

                let tip = if archived {
                    format!("{}\n已归档只读", category.name.trim())
                } else {
                    format!(
                        "{}\n单击切换 · 双击编辑 · 左右方向键切换 · 右键更多操作",
                        category.name.trim()
                    )
                };
                let resp = resp.on_hover_text(tip);
                if resp.clicked() {
                    *category_tab = enc;
                    resp.request_focus();
                }
                if resp.double_clicked() && !archived {
                    *pending_modal = Some(Modal::Category {
                        editing: Some(ci),
                        name: category.name.clone(),
                    });
                }

                if !archived {
                    egui::Popup::context_menu(&resp).show(|ui| {
                        if ui
                            .add(theme::menu_item(theme::Icon::Edit, "编辑类别"))
                            .clicked()
                        {
                            *pending_modal = Some(Modal::Category {
                                editing: Some(ci),
                                name: category.name.clone(),
                            });
                            ui.close();
                        }
                        if ui
                            .add(theme::menu_item(theme::Icon::Plus, "在此类别新建重点任务"))
                            .clicked()
                        {
                            *pending_modal = Some(Modal::RoadTask {
                                category: ci,
                                editing: None,
                                code: next_road_task_code(doc),
                                subcategory: String::new(),
                                name: String::new(),
                            });
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(ci > 0, theme::menu_item(theme::Icon::ArrowUp, "上移类别"))
                            .clicked()
                        {
                            *edit_action = Some(RoadEditAction::SwapCategory(ci, ci - 1));
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                ci + 1 < doc.categories.len(),
                                theme::menu_item(theme::Icon::ArrowDown, "下移类别"),
                            )
                            .clicked()
                        {
                            *edit_action = Some(RoadEditAction::SwapCategory(ci, ci + 1));
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add(theme::menu_danger_item(theme::Icon::Trash, "删除类别…"))
                            .clicked()
                        {
                            *pending_modal =
                                Some(Modal::confirm_delete(DeleteTarget::RoadmapCategory {
                                    index: ci,
                                }));
                            ui.close();
                        }
                    });
                }
            }

            if let Some(cur) = focused_idx {
                let left =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
                let right =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
                let next_enc = if left {
                    cur.checked_sub(1).or(Some(0))
                } else if right {
                    Some((cur + 1).min(doc.categories.len()))
                } else {
                    None
                };
                if let Some(next_enc) = next_enc {
                    *category_tab = next_enc;
                    ui.ctx().memory_mut(|m| m.request_focus(tab_ids[next_enc]));
                }
            }

            if !archived
                && tool_icon_button(ui, theme::Icon::Plus, "新建类别", "新建类别").clicked()
            {
                *pending_modal = Some(Modal::Category {
                    editing: None,
                    name: String::new(),
                });
            }
        });
    };

    if in_scroll {
        egui::ScrollArea::horizontal()
            .id_salt(("road_category_tabs", manuscript_id))
            .scroll_bar_visibility(
                egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
            )
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.style_mut().always_scroll_the_only_direction = true;
                render_strip(ui);
            });
    } else {
        render_strip(ui);
    }
    ui.ctx()
        .data_mut(|d| d.insert_temp(last_key, *category_tab));
}

// ───────────────────────────── 状态统计与筛选胶囊（图例） ─────────────────────────────

fn road_pill_width_from_galley(galley_w: f32) -> f32 {
    galley_w + 25.0
}

fn status_filter_pill(
    ui: &mut egui::Ui,
    status: NodeStatus,
    count: usize,
    selected: bool,
) -> egui::Response {
    let label = format!("{} {}", status.label(), count);
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(label.clone(), font, theme::text());
    let width = road_pill_width_from_galley(galley.size().x);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let widget_label = format!("筛选状态：{}", status.label());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            selected,
            widget_label.clone(),
        )
    });

    let fill = status_soft_bg(status);
    ui.painter()
        .rect_filled(rect, theme::chrome_radius(11), fill);
    let stroke = if selected {
        egui::Stroke::new(2.0, theme::accent())
    } else if resp.hovered() {
        egui::Stroke::new(1.2, theme::accent())
    } else {
        egui::Stroke::new(1.0, theme::border())
    };
    ui.painter().rect_stroke(
        rect,
        theme::chrome_radius(11),
        stroke,
        egui::StrokeKind::Inside,
    );
    let cx = rect.left() + 10.0;
    let cy = rect.center().y;
    if let Some(icon) = status_icon(status) {
        icon.image_sized(12.0).tint(status_color(status)).paint_at(
            ui,
            egui::Rect::from_center_size(egui::pos2(cx, cy), egui::vec2(12.0, 12.0)),
        );
    } else if status == NodeStatus::None {
        ui.painter().circle_stroke(
            egui::pos2(cx, cy),
            3.5,
            egui::Stroke::new(1.4, status_color(status)),
        );
    } else {
        ui.painter()
            .circle_filled(egui::pos2(cx, cy), 3.5, status_color(status));
    }
    ui.painter().galley(
        egui::pos2(rect.left() + 18.0, cy - galley.size().y / 2.0),
        galley,
        theme::text(),
    );
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.shrink(2.0),
            theme::chrome_radius(9),
            egui::Stroke::new(1.5, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
    resp
}

fn road_status_pills_row(
    ui: &mut egui::Ui,
    category_name: &str,
    stats: ([usize; 5], usize, usize),
    filter: &mut RoadmapFilter,
    archived: bool,
    rtl: bool,
    show_summary: bool,
) {
    let (status_counts, visible_node_count, visible_task_count) = stats;
    ui.spacing_mut().interact_size.y = TOOL_H;
    ui.spacing_mut().item_spacing.x = 4.0;
    let summary_text = format!("{visible_task_count} 任务 · {visible_node_count} 节点");
    let hint = if archived {
        "点击查看详情"
    } else {
        "双击编辑 · 勾选确认 · 右键更多"
    };
    let emit_summary = |ui: &mut egui::Ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(summary_text.as_str())
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            )
            .wrap_mode(egui::TextWrapMode::Extend),
        )
        .on_hover_text(format!(
            "{category_name} · {visible_task_count} 项重点任务 · {visible_node_count} 个节点\n{hint}；点右侧胶囊可按状态筛选"
        ));
    };

    if rtl && show_summary {
        emit_summary(ui);
    }
    if rtl {
        for status in NodeStatus::ALL.iter().rev().copied() {
            emit_road_status_pill(ui, filter, status, &status_counts);
        }
    } else {
        for status in NodeStatus::ALL {
            emit_road_status_pill(ui, filter, status, &status_counts);
        }
    }
    if !rtl && show_summary {
        emit_summary(ui);
    }
}

fn emit_road_status_pill(
    ui: &mut egui::Ui,
    filter: &mut RoadmapFilter,
    status: NodeStatus,
    status_counts: &[usize; 5],
) {
    let idx = NodeStatus::ALL
        .iter()
        .position(|s| *s == status)
        .unwrap_or(0);
    let count = status_counts[idx];
    let selected = NodeStatus::from_filter_text(&filter.status) == Some(status)
        || (!filter.status.trim().is_empty() && filter.status.trim() == status.label());
    if status_filter_pill(ui, status, count, selected)
        .on_hover_text(if selected {
            format!("已筛选：{}\n再次点击取消状态筛选", status.label())
        } else {
            format!("点击只看「{}」节点（计数不受状态筛选影响）", status.label())
        })
        .clicked()
    {
        if selected {
            filter.status.clear();
        } else {
            filter.status = status.label().to_string();
        }
    }
}

fn road_pills_band_w(ui: &egui::Ui, stats: &([usize; 5], usize, usize), show_summary: bool) -> f32 {
    let (status_counts, visible_node_count, visible_task_count) = *stats;
    let mut w = 0.0;
    for (i, status) in NodeStatus::ALL.iter().enumerate() {
        let text = format!("{} {}", status.label(), status_counts[i]);
        let galley = ui.painter().layout_no_wrap(
            text,
            egui::FontId::proportional(theme::font_sizes::SMALL),
            theme::text(),
        );
        w += road_pill_width_from_galley(galley.size().x) + 4.0;
    }
    let summary_text = format!("{visible_task_count} 任务 · {visible_node_count} 节点");
    let summary_w = ui
        .painter()
        .layout_no_wrap(
            summary_text,
            egui::FontId::proportional(theme::font_sizes::SMALL),
            theme::text_soft(),
        )
        .size()
        .x;
    if show_summary {
        w + summary_w + 16.0
    } else {
        w + 12.0
    }
}

/// 明细网格第 3 栏：左侧类别页签（分类），右侧状态图例胶囊（兼作筛选）与任务/节点计数。
#[allow(clippy::too_many_arguments)]
fn category_filter_bar(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    manuscript_id: i64,
    category_tab: &mut usize,
    filter: &mut RoadmapFilter,
    effective_filter: &RoadmapFilter,
    archived: bool,
    edit_action: &mut Option<RoadEditAction>,
    pending_modal: &mut Option<Modal>,
) {
    if doc.categories.is_empty() {
        return;
    }
    let stats_and_name = |cat_tab: usize| -> (String, ([usize; 5], usize, usize)) {
        match active_category_index(cat_tab, doc.categories.len()) {
            Some(ci) => {
                let cat = &doc.categories[ci];
                let name = if cat.name.trim().is_empty() {
                    "未命名类别".to_string()
                } else {
                    cat.name.trim().to_string()
                };
                let stats = status_counts_excluding_status(cat, effective_filter);
                (name, stats)
            }
            None => {
                let cats: Vec<&RoadCategory> = doc.categories.iter().collect();
                let stats = status_counts_for_categories(cats.iter().copied(), effective_filter);
                ("全部类别".to_string(), stats)
            }
        }
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let (_, initial_stats) = stats_and_name(*category_tab);
        let avail_w = ui.available_width();
        let show_summary = avail_w >= 1080.0;
        let right_w = road_pills_band_w(ui, &initial_stats, show_summary);
        let tabs_w = category_tabs_total_w(ui, doc, archived);

        if avail_w >= 170.0 + right_w + 10.0
            && tabs_w <= avail_w - right_w - 16.0
            && let Some((band, l_rect, r_rect)) = split_band_rects(ui, 160.0, right_w, TOOL_H)
        {
            {
                let mut l_ui = band_child_ui(ui, l_rect);
                category_tabs_strip(
                    &mut l_ui,
                    doc,
                    manuscript_id,
                    category_tab,
                    archived,
                    edit_action,
                    pending_modal,
                    false,
                );
            }
            // 左侧类别 tab 可能刚切换，右侧状态图例按最新选中类别即时统计。
            let (fresh_name, fresh_stats) = stats_and_name(*category_tab);
            {
                let mut r_ui = band_right_child_ui(ui, r_rect);
                road_status_pills_row(
                    &mut r_ui,
                    &fresh_name,
                    fresh_stats,
                    filter,
                    archived,
                    true,
                    show_summary,
                );
            }
            ui.advance_cursor_after_rect(band);
        } else {
            category_tabs_strip(
                ui,
                doc,
                manuscript_id,
                category_tab,
                archived,
                edit_action,
                pending_modal,
                true,
            );
            let (fresh_name, fresh_stats) = stats_and_name(*category_tab);
            ui.horizontal(|ui| {
                road_status_pills_row(ui, &fresh_name, fresh_stats, filter, archived, false, true);
            });
        }
        ui.add_space(2.0);
    });
}

// ───────────────────────────── 明细网格 ─────────────────────────────

/// 责任列文本：按归一化责任对顺序，每个责任对合并为一行「责任单位（责任人）」；
/// 单位取明细网格已有的短单位名，姓名按展示口径写（两字姓名中间加全角空格，不显示职务括注）。
/// 仅单位或仅姓名时只写对应一侧，空值不占行；多个责任对逐行拼接，不用分号。
fn responsible_lines(pairs: &[Responsible]) -> String {
    let mut lines = Vec::new();
    for pair in normalized_responsible(pairs) {
        let unit = short_unit_name(&pair.unit);
        let owner = owner_display_name(&pair.owner);
        match (unit.is_empty(), owner.is_empty()) {
            (false, false) => lines.push(format!("{unit}（{owner}）")),
            (false, true) => lines.push(unit.to_string()),
            (true, false) => lines.push(owner),
            (true, true) => {}
        }
    }
    lines.join("\n")
}

fn responsible_text(node: &RoadNode) -> String {
    responsible_lines(&node.responsible)
}

fn responsible_run_at(runs: &[ResponsibleRun], offset: usize) -> Option<&ResponsibleRun> {
    runs.iter()
        .find(|run| run.start <= offset && offset < run.end)
}

fn open_node_modal(
    pending_modal: &mut Option<Modal>,
    ci: usize,
    ti: usize,
    ni: usize,
    node: &RoadNode,
) {
    *pending_modal = Some(Modal::Node {
        category: ci,
        task: ti,
        editing: Some(ni),
        node: node.clone(),
    });
}

fn status_badge_natural_width(ui: &egui::Ui, status: NodeStatus) -> f32 {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(status.label().to_string(), font, theme::text());
    let icon_slot = if status_icon(status).is_some() {
        12.0
    } else {
        8.0
    };
    icon_slot + galley.size().x + 20.0
}

#[allow(clippy::too_many_arguments)]
fn grid_table(
    ui: &mut egui::Ui,
    groups: &[GridVisibleGroup<'_>],
    archived: bool,
    filter_empty: bool,
    wrap: bool,
    date_granularity: DateGranularity,
    pending_modal: &mut Option<Modal>,
    toggle_request: &mut Option<(String, usize)>,
    edit_action: &mut Option<RoadEditAction>,
    selected_task: &mut Option<String>,
) {
    let avail_w = ui.available_width().max(300.0);
    let scaled = grid::scaled_cols_min(&ROAD_COLS, avail_w, &ROAD_MIN_COLS);
    let widths: Vec<f32> = scaled.iter().map(|c| c.width).collect();
    let total_w: f32 = widths.iter().sum();
    let show_cat_band = groups.len() > 1;
    #[allow(clippy::too_many_arguments)]
    fn calc_task_rows(
        ui: &egui::Ui,
        task: &RoadTask,
        nodes_for_task: &[(usize, &RoadNode)],
        runs: &[ResponsibleRun],
        widths: &[f32],
        wrap: bool,
        date_granularity: DateGranularity,
        archived: bool,
    ) -> (Vec<f32>, f32) {
        let code_font = grid::font_ui(12.5);
        let sub_font = grid::font_h2(13.5);
        let task_font = grid::font_h1(13.0);
        let body_font = grid::font_body(grid::body_cell_size());
        let resp_texts: Vec<String> = runs
            .iter()
            .map(|run| responsible_lines(&run.pairs))
            .collect();
        let mut node_heights: Vec<f32> = nodes_for_task
            .iter()
            .enumerate()
            .map(|(i, (_, node))| {
                let status = node.effective_status();
                let badge_nat = status_badge_natural_width(ui, status);
                let name_w = (widths[3] - 8.0 - badge_nat).max(40.0);
                let items = node.acceptance_list();
                let mut h = ROAD_ROW_H
                    .max(grid::measure_cell_height(
                        ui,
                        node.name.trim(),
                        name_w,
                        &body_font,
                        wrap,
                        ROAD_ROW_H,
                    ))
                    .max(grid::measure_cell_height(
                        ui,
                        node.deliverable.trim(),
                        widths[5],
                        &body_font,
                        wrap,
                        ROAD_ROW_H,
                    ))
                    .max(acceptance_cell_height(ui, &items, widths[6], wrap))
                    .max(grid::measure_cell_height(
                        ui,
                        &grid_due_text(&node.due_date, date_granularity),
                        widths[4],
                        &code_font,
                        false,
                        ROAD_ROW_H,
                    ));
                if !wrap {
                    h = h.min(COMPACT_ACCEPT_MAX_H);
                }
                // 责任列始终按完整多行文本排版（每个责任对一行）：单节点段把整块文本高度计入本行
                // （不受紧凑模式封顶影响）；多节点合并段先只算其它列，稍后按整段补足，
                // 避免每行重复计入整块高度。
                if let Some(run) = responsible_run_at(runs, i)
                    && !run.mergeable()
                {
                    h = h.max(grid::measure_cell_height(
                        ui,
                        &responsible_text(node),
                        widths[7],
                        &body_font,
                        true,
                        ROAD_ROW_H,
                    ));
                }
                h
            })
            .collect();
        for (run, text) in runs.iter().zip(resp_texts.iter()) {
            if !run.mergeable() {
                continue;
            }
            let needed =
                grid::measure_cell_height(ui, text, widths[7], &body_font, true, ROAD_ROW_H);
            let current: f32 = node_heights[run.start..run.end].iter().sum();
            if needed > current {
                let share = (needed - current) / (run.end - run.start) as f32;
                for height in &mut node_heights[run.start..run.end] {
                    *height += share;
                }
                let adjusted: f32 = node_heights[run.start..run.end].iter().sum();
                if let Some(last) = node_heights.get_mut(run.end - 1) {
                    *last += (needed - adjusted).max(0.0);
                }
            }
        }
        let mut group_h: f32 = node_heights.iter().sum::<f32>().max(ROAD_ROW_H);
        let task_text_h = if wrap {
            [
                grid::measure_cell_height(
                    ui,
                    task.code.trim(),
                    widths[0],
                    &code_font,
                    true,
                    ROAD_ROW_H,
                ),
                grid::measure_cell_height(
                    ui,
                    task.subcategory.trim(),
                    widths[1],
                    &sub_font,
                    true,
                    ROAD_ROW_H,
                ),
                grid::measure_cell_height(
                    ui,
                    task.name.trim(),
                    widths[2],
                    &task_font,
                    true,
                    ROAD_ROW_H,
                ),
            ]
            .into_iter()
            .fold(ROAD_ROW_H, f32::max)
        } else {
            ROAD_ROW_H
        };
        let add_btn_reserve = if archived { 0.0 } else { 32.0 };
        let min_task_h = task_text_h + add_btn_reserve;
        if min_task_h > group_h {
            if nodes_for_task.is_empty() {
                group_h = min_task_h;
            } else if let Some(last) = node_heights.last_mut() {
                *last += min_task_h - group_h;
                group_h = min_task_h;
            }
        }
        (node_heights, group_h)
    }

    grid::frozen_header_table(ui, "road_table_frozen_body", &scaled, HEADER_H, |ui| {
        ui.set_width(total_w);
        ui.set_min_width(total_w);
        if groups.is_empty() {
            let (msg_rect, _) =
                ui.allocate_exact_size(egui::vec2(total_w, ROAD_ROW_H), egui::Sense::hover());
            grid::text_cell_font(
                ui,
                msg_rect,
                "当前筛选条件下没有节点。",
                grid::font_ui(13.0),
                false,
                theme::text_soft(),
                false,
                None,
            );
            return;
        }
        let mut zebra_row = 0usize;
        for (ci_real, category, group_nodes) in groups {
            let ci_real = *ci_real;
            let group_nodes: &[(usize, usize, &RoadNode)] = group_nodes.as_slice();
            if show_cat_band {
                let (band_rect, _) =
                    ui.allocate_exact_size(egui::vec2(total_w, 28.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(band_rect, 0.0, theme::surface_sunk());
                let band_label = format!(
                    "{}（{} 项重点任务）",
                    category.name.trim(),
                    category.tasks.len()
                );
                grid::text_cell_font(
                    ui,
                    band_rect,
                    &band_label,
                    grid::font_h1(13.5),
                    false,
                    theme::text(),
                    false,
                    None,
                );
                ui.painter().line_segment(
                    [band_rect.left_bottom(), band_rect.right_bottom()],
                    egui::Stroke::new(1.5, theme::border_strong()),
                );
            }
            let task_order = visible_task_order(category, group_nodes, filter_empty);
            if task_order.is_empty() {
                let msg = if filter_empty {
                    "这个类别下还没有重点任务。可右键上方类别 tab 或点右上角「新建」新建重点任务。"
                } else {
                    "当前筛选条件下没有节点。"
                };
                let (msg_rect, _) =
                    ui.allocate_exact_size(egui::vec2(total_w, 34.0), egui::Sense::hover());
                grid::text_cell_font(
                    ui,
                    msg_rect,
                    msg,
                    grid::font_body(13.5),
                    false,
                    theme::text_soft(),
                    false,
                    None,
                );
                continue;
            }
            for ti in &task_order {
                let task = &category.tasks[*ti];
                let nodes_for_task: Vec<(usize, &RoadNode)> = group_nodes
                    .iter()
                    .filter(|(t, _, _)| t == ti)
                    .map(|(_, ni, node)| (*ni, *node))
                    .collect();

                let code_font = grid::font_ui(12.5);
                let sub_font = grid::font_h2(13.5);
                let task_font = grid::font_h1(13.0);
                let body_font = grid::font_body(grid::body_cell_size());
                // 按当前可见节点顺序切段；调用方只传本任务的节点，因此段不跨重点任务。
                let runs = responsible_runs(nodes_for_task.iter().map(|(_, node)| *node));
                let resp_texts: Vec<String> = runs
                    .iter()
                    .map(|run| responsible_lines(&run.pairs))
                    .collect();
                let (node_heights, group_h) = calc_task_rows(
                    ui,
                    task,
                    &nodes_for_task,
                    &runs,
                    &widths,
                    wrap,
                    date_granularity,
                    archived,
                );
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(total_w, group_h), egui::Sense::hover());
                let is_selected = selected_task.as_deref() == Some(task.id.as_str());
                grid::row_background_hover(ui, rect, zebra_row % 2 == 1, is_selected, false);
                zebra_row += 1;
                let xs = grid::column_x(&widths, rect.left());

                // 先注册合并父格与各行点击响应，再绘制文字与子控件（V04/V05）。
                let parent_rect =
                    egui::Rect::from_min_max(rect.min, egui::pos2(xs[3], rect.bottom()));
                let parent_resp = ui.interact(
                    parent_rect,
                    egui::Id::unique(("road_parent_cell", task.id.as_str())),
                    egui::Sense::click(),
                );
                let parent_resp = parent_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                parent_resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        ui.is_enabled(),
                        format!("重点任务 {}", task.name.trim()),
                    )
                });

                let mut row_resps = Vec::with_capacity(nodes_for_task.len());
                let mut y_cursor = rect.top();
                for (offset, (_, node)) in nodes_for_task.iter().enumerate() {
                    let row_h = node_heights[offset];
                    let row_rect = egui::Rect::from_min_max(
                        egui::pos2(xs[3], y_cursor),
                        egui::pos2(rect.right(), y_cursor + row_h),
                    );
                    let resp = ui.interact(
                        row_rect,
                        egui::Id::unique(("road_node_row", node.id.as_str())),
                        egui::Sense::click(),
                    );
                    row_resps.push((row_rect, resp));
                    y_cursor += row_h;
                }

                let parent_fonts = [&code_font, &sub_font, &task_font];
                for (col_index, text) in [
                    (0usize, task.code.trim()),
                    (1, task.subcategory.trim()),
                    (2, task.name.trim()),
                ] {
                    let bottom = if col_index == 2 && !archived {
                        rect.bottom() - 32.0
                    } else {
                        rect.bottom()
                    };
                    let cell_rect = egui::Rect::from_min_max(
                        egui::pos2(xs[col_index], rect.top()),
                        egui::pos2(xs[col_index + 1], bottom.max(rect.top() + 20.0)),
                    );
                    grid::text_cell_font(
                        ui,
                        cell_rect,
                        text,
                        parent_fonts[col_index].clone(),
                        ROAD_COLS[col_index].center,
                        theme::text(),
                        wrap,
                        None,
                    );
                }

                if parent_resp.clicked() {
                    *selected_task = Some(task.id.clone());
                }
                if !archived && parent_resp.double_clicked() {
                    *selected_task = Some(task.id.clone());
                    *pending_modal = Some(Modal::RoadTask {
                        category: ci_real,
                        editing: Some(*ti),
                        code: task.code.clone(),
                        subcategory: task.subcategory.clone(),
                        name: task.name.clone(),
                    });
                }
                if !archived {
                    egui::Popup::context_menu(&parent_resp).show(|ui| {
                        if ui
                            .add(theme::menu_item(theme::Icon::Edit, "编辑重点任务"))
                            .clicked()
                        {
                            *pending_modal = Some(Modal::RoadTask {
                                category: ci_real,
                                editing: Some(*ti),
                                code: task.code.clone(),
                                subcategory: task.subcategory.clone(),
                                name: task.name.clone(),
                            });
                            ui.close();
                        }
                        if ui
                            .add(theme::menu_item(theme::Icon::Plus, "在此任务下新建节点…"))
                            .clicked()
                        {
                            *pending_modal = Some(Modal::Node {
                                category: ci_real,
                                task: *ti,
                                editing: None,
                                node: blank_node_with_default_item(),
                            });
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add(theme::menu_item(theme::Icon::Copy, "复制重点任务"))
                            .on_hover_text("深复制任务及全部节点（生成新编号与 UUID）")
                            .clicked()
                        {
                            *edit_action = Some(RoadEditAction::CopyTask(ci_real, *ti));
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                *ti > 0,
                                theme::menu_item(theme::Icon::ArrowUp, "上移重点任务"),
                            )
                            .clicked()
                        {
                            *edit_action = Some(RoadEditAction::SwapTask(ci_real, *ti, *ti - 1));
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                *ti + 1 < category.tasks.len(),
                                theme::menu_item(theme::Icon::ArrowDown, "下移重点任务"),
                            )
                            .clicked()
                        {
                            *edit_action = Some(RoadEditAction::SwapTask(ci_real, *ti, *ti + 1));
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add(theme::menu_danger_item(
                                theme::Icon::Trash,
                                "删除这项重点任务…",
                            ))
                            .clicked()
                        {
                            *pending_modal =
                                Some(Modal::confirm_delete(DeleteTarget::RoadmapTask {
                                    category: ci_real,
                                    task: *ti,
                                }));
                            ui.close();
                        }
                    });
                }

                if !archived {
                    let btn_w = (widths[2] - 12.0).clamp(64.0, 104.0);
                    let btn_rect = egui::Rect::from_min_size(
                        egui::pos2(xs[2] + 6.0, rect.bottom() - 28.0),
                        egui::vec2(btn_w, 22.0),
                    );
                    let btn_resp = ui
                        .interact(
                            btn_rect,
                            egui::Id::unique(("road_task_add_node_btn", task.id.as_str())),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let btn_label = format!("{}：添加节点", task.name.trim());
                    btn_resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, btn_label.clone())
                    });
                    ui.painter().rect(
                        btn_rect,
                        theme::chrome_radius(5),
                        if btn_resp.hovered() {
                            theme::surface_hover()
                        } else {
                            theme::surface()
                        },
                        egui::Stroke::new(1.0, theme::border_strong()),
                        egui::StrokeKind::Inside,
                    );
                    let font = grid::font_ui(11.5);
                    let galley =
                        ui.painter()
                            .layout_no_wrap("＋ 添加节点".to_string(), font, theme::text());
                    ui.painter().galley(
                        egui::pos2(
                            btn_rect.center().x - galley.size().x / 2.0,
                            btn_rect.center().y - galley.size().y / 2.0,
                        ),
                        galley,
                        theme::text(),
                    );
                    let btn_resp = btn_resp.on_hover_text("在这项重点任务下新建节点");
                    if btn_resp.clicked() {
                        *selected_task = Some(task.id.clone());
                        *pending_modal = Some(Modal::Node {
                            category: ci_real,
                            task: *ti,
                            editing: None,
                            node: blank_node_with_default_item(),
                        });
                    }
                }

                if nodes_for_task.is_empty() {
                    let hint_rect = egui::Rect::from_min_max(
                        egui::pos2(xs[3], rect.top()),
                        egui::pos2(xs[6], rect.bottom()),
                    );
                    grid::text_cell_font(
                        ui,
                        hint_rect,
                        if archived {
                            "暂无节点"
                        } else {
                            "暂无节点 · 可点左侧「＋ 添加节点」或右键重点任务新建"
                        },
                        body_font.clone(),
                        false,
                        theme::text_soft(),
                        wrap,
                        None,
                    );
                    if !archived {
                        let btn_w = 116.0;
                        let btn_rect = egui::Rect::from_center_size(
                            egui::pos2(rect.right() - btn_w / 2.0 - 16.0, rect.center().y),
                            egui::vec2(btn_w, 28.0),
                        );
                        if ui
                            .put(
                                btn_rect,
                                theme::icon_text_button(theme::Icon::Plus, "添加节点"),
                            )
                            .clicked()
                        {
                            *pending_modal = Some(Modal::Node {
                                category: ci_real,
                                task: *ti,
                                editing: None,
                                node: blank_node_with_default_item(),
                            });
                        }
                    }
                }

                for (offset, (ni, node)) in nodes_for_task.iter().enumerate() {
                    let (row_rect_ref, node_resp) = &row_resps[offset];
                    let node_resp: &egui::Response = node_resp;
                    let row_rect = *row_rect_ref;
                    let status = node.effective_status();
                    let pointer_over_checkbox_slot = row_rect.left() < row_rect.right()
                        && ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| {
                            // 检验标准列左侧复选框槽位一带不触发行双击。
                            let cb_zone = egui::Rect::from_min_max(
                                egui::pos2(xs[6], row_rect.top()),
                                egui::pos2(xs[6] + ACCEPT_TEXT_LEFT_INSET, row_rect.bottom()),
                            );
                            cb_zone.contains(p)
                        });

                    let badge_nat = status_badge_natural_width(ui, status);
                    paint_node_status_badge_at(
                        ui,
                        egui::pos2(xs[3] + 5.0, row_rect.center().y - 11.0),
                        badge_nat,
                        status,
                    );
                    let name_left = (xs[3] + 8.0 + badge_nat).min(xs[4] - 20.0);
                    let name_cell_rect = egui::Rect::from_min_max(
                        egui::pos2(name_left, row_rect.top()),
                        egui::pos2(xs[4], row_rect.bottom()),
                    );
                    grid::text_cell_font(
                        ui,
                        name_cell_rect,
                        node.name.trim(),
                        body_font.clone(),
                        false,
                        theme::text(),
                        wrap,
                        None,
                    );

                    let due = grid_due_text(&node.due_date, date_granularity);
                    let due_tip = week::format_due_full_tip(&node.due_date);
                    let date_cell_rect = egui::Rect::from_min_max(
                        egui::pos2(xs[4], row_rect.top()),
                        egui::pos2(xs[5], row_rect.bottom()),
                    );
                    grid::text_cell_font(
                        ui,
                        date_cell_rect,
                        &due,
                        code_font.clone(),
                        ROAD_COLS[4].center,
                        theme::text(),
                        false,
                        if !node.due_date.trim().is_empty() {
                            Some(&due_tip)
                        } else {
                            None
                        },
                    );
                    let del_cell_rect = egui::Rect::from_min_max(
                        egui::pos2(xs[5], row_rect.top()),
                        egui::pos2(xs[6], row_rect.bottom()),
                    );
                    grid::text_cell_font(
                        ui,
                        del_cell_rect,
                        node.deliverable.trim(),
                        body_font.clone(),
                        false,
                        theme::text(),
                        wrap,
                        None,
                    );

                    let accept_rect = egui::Rect::from_min_max(
                        egui::pos2(xs[6], row_rect.top()),
                        egui::pos2(xs[7], row_rect.bottom()),
                    );
                    let cb_rects = paint_acceptance(
                        ui,
                        accept_rect,
                        &node.acceptance_list(),
                        wrap,
                        &node.id,
                        archived,
                        toggle_request,
                    );
                    let over_any_cb = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| {
                        cb_rects.iter().any(|r| r.contains(p)) || pointer_over_checkbox_slot
                    });

                    // 网格细线画在行内容下层不遮文字，画在线条用极细边框色。
                    // 同一责任合并段内部行只在责任列左侧画横线，段末才画到整行右端。
                    let merged_internal = responsible_run_at(&runs, offset)
                        .is_some_and(|run| run.mergeable() && offset + 1 < run.end);
                    grid::line(
                        ui,
                        xs[3],
                        row_rect.bottom(),
                        if merged_internal { xs[7] } else { rect.right() },
                        row_rect.bottom(),
                        theme::border(),
                    );

                    if archived {
                        if (node_resp.clicked() || node_resp.double_clicked()) && !over_any_cb {
                            open_node_modal(pending_modal, ci_real, *ti, *ni, node);
                        }
                        egui::Popup::context_menu(node_resp).show(|ui| {
                            if ui
                                .add(theme::menu_item(theme::Icon::Eye, "查看节点详情"))
                                .clicked()
                            {
                                open_node_modal(pending_modal, ci_real, *ti, *ni, node);
                                ui.close();
                            }
                        });
                    } else {
                        node_resp.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                ui.is_enabled(),
                                format!("节点 {}", node.name.trim()),
                            )
                        });
                        if node_resp.double_clicked() && !over_any_cb {
                            open_node_modal(pending_modal, ci_real, *ti, *ni, node);
                        }
                        egui::Popup::context_menu(node_resp).show(|ui| {
                            if ui
                                .add(theme::menu_item(theme::Icon::Edit, "编辑节点"))
                                .clicked()
                            {
                                open_node_modal(pending_modal, ci_real, *ti, *ni, node);
                                ui.close();
                            }
                            if ui
                                .add(theme::menu_item(theme::Icon::Plus, "在此任务下新建节点…"))
                                .clicked()
                            {
                                *pending_modal = Some(Modal::Node {
                                    category: ci_real,
                                    task: *ti,
                                    editing: None,
                                    node: blank_node_with_default_item(),
                                });
                                ui.close();
                            }
                            if ui
                                .add(theme::menu_item(theme::Icon::Copy, "复制节点…"))
                                .clicked()
                            {
                                *pending_modal = Some(Modal::Node {
                                    category: ci_real,
                                    task: *ti,
                                    editing: None,
                                    node: copied_node(node),
                                });
                                ui.close();
                            }
                            if ui
                                .add(theme::menu_item(theme::Icon::Copy, "复制到其他任务…"))
                                .on_hover_text("打开节点表单，在「所属重点任务」中选择目标后保存")
                                .clicked()
                            {
                                *pending_modal = Some(Modal::Node {
                                    category: ci_real,
                                    task: *ti,
                                    editing: None,
                                    node: copied_node(node),
                                });
                                ui.close();
                            }
                            if ui
                                .add(theme::menu_item(theme::Icon::ArrowRight, "移动到其他任务…"))
                                .on_hover_text("在弹窗顶部修改「所属类别 / 所属重点任务」并保存")
                                .clicked()
                            {
                                open_node_modal(pending_modal, ci_real, *ti, *ni, node);
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .add_enabled(
                                    *ni > 0,
                                    theme::menu_item(theme::Icon::ArrowUp, "上移节点"),
                                )
                                .clicked()
                            {
                                *edit_action =
                                    Some(RoadEditAction::SwapNode(ci_real, *ti, *ni, *ni - 1));
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    *ni + 1 < task.nodes.len(),
                                    theme::menu_item(theme::Icon::ArrowDown, "下移节点"),
                                )
                                .clicked()
                            {
                                *edit_action =
                                    Some(RoadEditAction::SwapNode(ci_real, *ti, *ni, *ni + 1));
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .add(theme::menu_danger_item(theme::Icon::Trash, "删除节点…"))
                                .clicked()
                            {
                                *pending_modal =
                                    Some(Modal::confirm_delete(DeleteTarget::RoadmapNode {
                                        category: ci_real,
                                        task: *ti,
                                        node: *ni,
                                    }));
                                ui.close();
                            }
                        });
                    }
                }
                // 责任列：每个连续责任段只绘制一个文本块（合并段跨越整段行高），每个责任对
                // 排成一行「单位（姓名）」，整块始终居中；空责任段不绘制文本。
                let mut run_top = rect.top();
                for (run, text) in runs.iter().zip(resp_texts.iter()) {
                    let run_h: f32 = node_heights[run.start..run.end].iter().sum();
                    if !text.is_empty() {
                        let block_rect = egui::Rect::from_min_max(
                            egui::pos2(xs[7], run_top),
                            egui::pos2(rect.right(), run_top + run_h),
                        );
                        grid::centered_wrapped_text(
                            ui,
                            block_rect,
                            text,
                            body_font.clone(),
                            theme::text(),
                            None,
                        );
                    }
                    run_top += run_h;
                }
                grid::line(
                    ui,
                    rect.left(),
                    rect.bottom(),
                    rect.right(),
                    rect.bottom(),
                    theme::border(),
                );
                for x in &xs[1..xs.len()] {
                    grid::line(ui, *x, rect.top(), *x, rect.bottom(), theme::border());
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_acceptance(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    items: &[AcceptItem],
    wrap: bool,
    node_id: &str,
    archived: bool,
    toggle_request: &mut Option<(String, usize)>,
) -> Vec<egui::Rect> {
    let mut cb_rects = Vec::new();
    let non_empty: Vec<(usize, &AcceptItem)> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| !i.text.trim().is_empty())
        .collect();
    let body_font = grid::font_body(grid::body_cell_size());
    if non_empty.is_empty() {
        grid::text_cell_font(
            ui,
            rect,
            "未设检验标准（可在编辑弹窗中手动设定状态）",
            body_font,
            false,
            theme::text_soft(),
            wrap,
            None,
        );
        return cb_rects;
    }

    let full_list_text = non_empty
        .iter()
        .enumerate()
        .map(|(ord, (_, item))| format!("{}、{}", ord + 1, item.text.trim()))
        .collect::<Vec<_>>()
        .join("\n");
    let text_left = rect.left() + ACCEPT_TEXT_LEFT_INSET;
    let text_right = rect.right() - ACCEPT_TEXT_RIGHT_INSET;
    let text_w = (text_right - text_left).max(24.0);

    let mut y = rect.top() + 5.0;
    let limit = if wrap {
        non_empty.len()
    } else {
        non_empty.len().min(COMPACT_ACCEPT_PREVIEW)
    };
    for (display_ord, (index, item)) in non_empty.iter().take(limit).enumerate() {
        let text = strip_display_index_prefix(&item.text);
        let item_h = if wrap {
            grid::measure_cell_height(ui, text, text_w, &body_font, true, ACCEPT_ITEM_PITCH)
        } else {
            ACCEPT_ITEM_PITCH
        };
        let cb_slot = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 2.0, y + 1.0),
            egui::pos2(rect.left() + 22.0, (y + item_h - 1.0).min(y + 25.0)),
        );
        let label = format!("检验标准{}：{}", display_ord + 1, item.text.trim());
        let mut checked = item.done;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cb_slot).layout(
            egui::Layout::centered_and_justified(egui::Direction::TopDown),
        ));
        child.set_clip_rect(child.clip_rect().intersect(rect));
        if archived {
            child.disable();
        }
        let resp = child.add(egui::Checkbox::new(&mut checked, ""));
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::CheckBox, !archived, label.clone())
        });
        let tip = if archived {
            "已归档计划只读，不能修改检验标准"
        } else {
            "确认 / 取消达成（按验收与到期日期自动判定状态）"
        };
        let resp = resp.on_hover_text(tip);
        if !archived && resp.clicked() {
            *toggle_request = Some((node_id.to_string(), *index));
        }
        cb_rects.push(resp.rect);

        let text_rect =
            egui::Rect::from_min_max(egui::pos2(text_left, y), egui::pos2(text_right, y + item_h));
        grid::text_cell_font(
            ui,
            text_rect,
            text,
            body_font.clone(),
            false,
            if item.done {
                theme::text_soft()
            } else {
                theme::text()
            },
            wrap,
            if wrap { None } else { Some(&full_list_text) },
        );
        y += item_h;
    }
    if !wrap && non_empty.len() > COMPACT_ACCEPT_PREVIEW {
        let summary_rect = egui::Rect::from_min_max(
            egui::pos2(text_left, y),
            egui::pos2(
                text_right,
                (y + COMPACT_ACCEPT_SUMMARY_H).min(rect.bottom()),
            ),
        );
        let summary_text = format!("…共 {} 条（悬停看全部）", non_empty.len());
        grid::text_cell_font(
            ui,
            summary_rect,
            &summary_text,
            grid::font_ui(12.0),
            false,
            theme::text_soft(),
            false,
            Some(&full_list_text),
        );
        ui.interact(
            summary_rect,
            egui::Id::unique(("road_accept_summary_tip", node_id)),
            egui::Sense::hover(),
        )
        .on_hover_text(&full_list_text);
    }
    cb_rects
}

// ───────────────────────────── 弹窗入口与保存链 ─────────────────────────────

fn handle_modal(
    ui: &mut egui::Ui,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    modal: Modal,
) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    // 归档保护：节点请求统一转只读详情；其它编辑/删除弹窗不进入可保存表单。
    if tab.archived {
        return match modal {
            Modal::Node {
                category,
                task,
                editing,
                node,
            } => readonly_node_modal(&ctx, tab, true, category, task, editing, &node),
            Modal::Versions { list, mut confirm } => {
                let mut list = list;
                if list.is_empty() {
                    match store.versions(tab.manuscript_id) {
                        Ok(versions) => list = versions,
                        Err(error) => tab.modal_error = Some(format!("读取版本失败：{error:#}")),
                    }
                }
                versions_modal(&ctx, store, tab, state, &list, &mut confirm)
            }
            _ => {
                state.fail("已归档的工作计划为只读，不能新增、修改或删除。");
                tab.modal_error = None;
                None
            }
        };
    }

    match modal {
        Modal::Metadata {
            title,
            note,
            comment,
        } => metadata_modal(&ctx, store, tab, state, title, note, comment),
        Modal::Category { editing, name } => category_modal(&ctx, store, tab, state, editing, name),
        Modal::RoadTask {
            category,
            editing,
            code,
            subcategory,
            name,
        } => task_modal(
            &ctx,
            store,
            tab,
            state,
            category,
            editing,
            code,
            subcategory,
            name,
        ),
        Modal::Node {
            category,
            task,
            editing,
            node,
        } => node_modal(&ctx, store, tab, state, category, task, editing, node),
        Modal::ConfirmDelete { target, return_to } => {
            delete_confirm_modal(&ctx, store, tab, state, target, return_to)
        }
        Modal::Versions {
            mut list,
            mut confirm,
        } => {
            if list.is_empty() {
                match store.versions(tab.manuscript_id) {
                    Ok(versions) => list = versions,
                    Err(error) => tab.modal_error = Some(format!("读取版本失败：{error:#}")),
                }
            }
            versions_modal(&ctx, store, tab, state, &list, &mut confirm)
        }
        other => {
            // 周计划弹窗误传时不留在 tab.modal 里空转。
            let _ = other;
            None
        }
    }
}

fn save_and_reload(
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    comment: &str,
) -> Result<(), String> {
    let result = {
        let LoadedDoc::Roadmap(doc) = &mut tab.doc else {
            return Err("文档类型不符".into());
        };
        store
            .save_roadmap_with_comment(doc, comment)
            .map_err(|error| format!("保存失败：{error:#}"))
    };
    let created = match result {
        Ok(created) => created,
        Err(message) => {
            if let Err(reload_error) = tab.reload(store) {
                tab.error = Some(format!("保存失败后重新读取失败：{reload_error}"));
            }
            tab.modal_error = Some(message.clone());
            return Err(message);
        }
    };
    tab.reload(store)?;
    state.ok(if created {
        "已保存并提交新版本"
    } else {
        "已保存（内容无变化，未产生新版本）"
    });
    Ok(())
}

fn delete_target_key(target: &DeleteTarget) -> (u8, usize, usize, usize) {
    match target {
        DeleteTarget::RoadmapCategory { index } => (0, *index, 0, 0),
        DeleteTarget::RoadmapTask { category, task } => (1, *category, *task, 0),
        DeleteTarget::RoadmapNode {
            category,
            task,
            node,
        } => (2, *category, *task, *node),
        DeleteTarget::WeeklyGroup { index } => (3, *index, 0, 0),
        DeleteTarget::WeeklyTask { index } => (4, *index, 0, 0),
    }
}

/// 删除前统一确认。取消/Esc 恢复 `return_to` 草稿；确认时按首次进入确认框记录的稳定 id 定位删除。
#[allow(clippy::too_many_arguments)]
fn delete_confirm_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    target: DeleteTarget,
    return_to: Option<Box<Modal>>,
) -> Option<Modal> {
    let session_key = egui::Id::unique(("road_delete_expected", tab.manuscript_id));
    let current_key = delete_target_key(&target);
    let expected_id: String =
        ctx.data_mut(
            |d| match d.get_temp::<((u8, usize, usize, usize), String)>(session_key) {
                Some((stored_key, id)) if stored_key == current_key => id,
                _ => {
                    let id = match &tab.doc {
                        LoadedDoc::Roadmap(doc) => target_expected_id(doc, &target),
                        _ => None,
                    }
                    .unwrap_or_default();
                    d.insert_temp(session_key, (current_key, id.clone()));
                    id
                }
            },
        );

    let (comment, title, detail) = {
        let LoadedDoc::Roadmap(doc) = &tab.doc else {
            return None;
        };
        let resolved = find_target_by_id(doc, &target, &expected_id);
        let node_like = &target;
        match resolved {
            Some(DeleteTarget::RoadmapCategory { index }) => {
                let category = &doc.categories[index];
                let nodes = category.tasks.iter().map(|t| t.nodes.len()).sum::<usize>();
                (
                    "删除类别",
                    format!("类别「{}」", category.name.trim()),
                    format!(
                        "其下 {} 项重点任务、{} 个节点会一并删除。",
                        category.tasks.len(),
                        nodes
                    ),
                )
            }
            Some(DeleteTarget::RoadmapTask { category, task }) => {
                let road_task = &doc.categories[category].tasks[task];
                (
                    "删除重点任务",
                    format!("重点任务「{}」", road_task.name.trim()),
                    format!("其下 {} 个节点会一并删除。", road_task.nodes.len()),
                )
            }
            Some(DeleteTarget::RoadmapNode {
                category,
                task,
                node,
            }) => {
                let road_node = &doc.categories[category].tasks[task].nodes[node];
                (
                    "删除节点",
                    format!("节点「{}」", road_node.name.trim()),
                    format!(
                        "其 {} 条检验标准与责任单位 / 责任人对应会一并删除。",
                        road_node.acceptance_list().len()
                    ),
                )
            }
            _ => {
                let _ = node_like;
                return None;
            }
        }
    };

    let target_exists_now = {
        let LoadedDoc::Roadmap(doc) = &tab.doc else {
            return None;
        };
        find_target_by_id(doc, &target, &expected_id).is_some()
    };

    let return_to_opt = return_to;
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("road_delete_confirm", tab.manuscript_id)),
        "确认删除",
        460.0,
        |ui| {
            ui.label(egui::RichText::new(format!("确定删除{title}？")).color(theme::text()));
            ui.add(egui::Label::new(egui::RichText::new(detail).color(theme::text_soft())).wrap());
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new("删除后会立即保存并提交新版本，可在「版本」中回退。")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .wrap(),
            );
            let err = if !target_exists_now {
                Some("待删除内容已不存在，可能已被其他窗口删除。")
            } else {
                tab.modal_error.as_deref()
            };
            modal_delete_buttons(ui, err, target_exists_now)
        },
    );

    if dismissed || choice == ModalChoice::Cancel {
        ctx.data_mut(|d| d.remove_temp::<((u8, usize, usize, usize), String)>(session_key));
        tab.modal_error = None;
        return return_to_opt.map(|b| *b);
    }
    if choice == ModalChoice::Save {
        let selected_cat_id = match &tab.doc {
            LoadedDoc::Roadmap(doc) => {
                active_category_index(tab.category_tab, doc.categories.len())
                    .and_then(|ci| doc.categories.get(ci))
                    .map(|c| c.id.clone())
            }
            _ => None,
        };
        let removed = match &mut tab.doc {
            LoadedDoc::Roadmap(doc) => resolve_and_remove(doc, &target, &expected_id),
            _ => Err("文档类型不符".into()),
        };
        if let Err(msg) = removed {
            tab.modal_error = Some(msg);
            return Some(Modal::ConfirmDelete {
                target,
                return_to: return_to_opt,
            });
        }
        if save_and_reload(store, tab, state, comment).is_ok() {
            if let LoadedDoc::Roadmap(doc) = &tab.doc {
                tab.category_tab = selected_cat_id
                    .as_deref()
                    .and_then(|id| doc.categories.iter().position(|c| c.id == id))
                    .map(category_tab_for_real)
                    .unwrap_or(ALL_CATEGORIES_TAB);
            }
            ctx.data_mut(|d| d.remove_temp::<((u8, usize, usize, usize), String)>(session_key));
            tab.modal_error = None;
            return None;
        }
        // 保存失败已 reload：按 expected_id 重新绑定最新下标，保留确认框与 return_to。
        let rebound = match &tab.doc {
            LoadedDoc::Roadmap(doc) => {
                find_target_by_id(doc, &target, &expected_id).unwrap_or(target)
            }
            _ => target,
        };
        let rebound_key = delete_target_key(&rebound);
        ctx.data_mut(|d| d.insert_temp(session_key, (rebound_key, expected_id)));
        return Some(Modal::ConfirmDelete {
            target: rebound,
            return_to: return_to_opt,
        });
    }
    Some(Modal::ConfirmDelete {
        target,
        return_to: return_to_opt,
    })
}

fn metadata_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    mut title: String,
    mut note: String,
    mut comment: String,
) -> Option<Modal> {
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("road_meta_modal", tab.manuscript_id)),
        "编辑路线图元数据",
        480.0,
        |ui| {
            ui.label("标题");
            ui.add(egui::TextEdit::singleline(&mut title).desired_width(ui.available_width()));
            ui.add_space(6.0);
            ui.label("备注");
            fixed_text_area(
                ui,
                ("road_meta_note", tab.manuscript_id),
                4,
                ui.available_width(),
                &mut note,
                "",
            );
            ui.add_space(6.0);
            ui.label("版本说明（可选，随本次版本一起保存）");
            ui.add(egui::TextEdit::singleline(&mut comment).desired_width(ui.available_width()));
            modal_buttons(ui, tab.modal_error.as_deref())
        },
    );
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Save {
        if title.trim().is_empty() {
            tab.modal_error = Some("标题不能为空".into());
            return Some(Modal::Metadata {
                title,
                note,
                comment,
            });
        }
        if let LoadedDoc::Roadmap(doc) = &mut tab.doc {
            doc.title = title.trim().to_string();
            doc.note = note.clone();
        }
        if save_and_reload(store, tab, state, &comment).is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::Metadata {
            title,
            note,
            comment,
        });
    }
    Some(Modal::Metadata {
        title,
        note,
        comment,
    })
}

fn category_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    editing: Option<usize>,
    mut name: String,
) -> Option<Modal> {
    ensure_official_fonts(ctx);
    let mut delete = false;
    let mut enter_save = false;
    let name_id = modal_name_text_id(tab.manuscript_id, "category");
    let body_h = modal_body_height(ctx, 120.0);
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("road_category_modal", tab.manuscript_id)),
        if editing.is_some() {
            "编辑类别"
        } else {
            "新建类别"
        },
        480.0,
        |ui| {
            egui::ScrollArea::vertical()
                .id_salt("road_category_modal_scroll")
                .max_height(body_h)
                .auto_shrink([false, false])
                .scroll([false, true])
                .show(ui, |ui| {
                    ui.label("类别名称（报表里的通栏分组，如「能力线」）");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut name)
                            .id(name_id)
                            .desired_width(ui.available_width()),
                    );
                    request_modal_name_focus_once(ui.ctx(), tab.manuscript_id, "category", name_id);
                    // 单行 TextEdit 遇到 Enter 会先 surrender_focus（egui 官方 Enter 提交写法为 lost_focus + key_pressed）。
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        enter_save = true;
                    }
                });
            let save_enabled = !name.trim().is_empty();
            let mut choice = modal_edit_buttons(
                ui,
                tab.modal_error.as_deref(),
                if editing.is_some() {
                    Some("删除这个类别（连同其下任务与节点）")
                } else {
                    None
                },
                save_enabled,
                editing.is_some(),
            );
            if enter_save && save_enabled {
                choice = ModalChoice::Save;
            }
            choice
        },
    );
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Delete {
        delete = true;
    }
    if delete {
        if let Some(index) = editing {
            let form_modal = Modal::Category { editing, name };
            tab.modal_error = None;
            return Some(Modal::ConfirmDelete {
                target: DeleteTarget::RoadmapCategory { index },
                return_to: Some(Box::new(form_modal)),
            });
        }
        return None;
    }
    if choice == ModalChoice::Save {
        let result = match &mut tab.doc {
            LoadedDoc::Roadmap(doc) => apply_category_save(doc, editing, &name),
            _ => Err("文档类型不符".into()),
        };
        match result {
            Ok(index) => {
                let comment = if editing.is_some() {
                    "编辑类别"
                } else {
                    "新建类别"
                };
                if save_and_reload(store, tab, state, comment).is_ok() {
                    tab.modal_error = None;
                    if let LoadedDoc::Roadmap(doc) = &tab.doc
                        && !doc.categories.is_empty()
                    {
                        tab.category_tab =
                            category_tab_for_real(index.min(doc.categories.len() - 1));
                    }
                    return None;
                }
            }
            Err(err) => {
                tab.modal_error = Some(err);
            }
        }
    }
    Some(Modal::Category { editing, name })
}

#[allow(clippy::too_many_arguments)]
fn task_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    category: usize,
    editing: Option<usize>,
    mut code: String,
    mut subcategory: String,
    mut name: String,
) -> Option<Modal> {
    ensure_official_fonts(ctx);
    let mut delete = false;
    let mut enter_save = false;
    let name_id = modal_name_text_id(tab.manuscript_id, "task");
    let target_cat_key = egui::Id::unique((
        "road_task_target_cat",
        tab.manuscript_id,
        category,
        editing.unwrap_or(usize::MAX),
    ));
    let mut target_category = ctx
        .data(|d| d.get_temp::<usize>(target_cat_key))
        .unwrap_or(category);
    if let LoadedDoc::Roadmap(doc) = &tab.doc {
        if doc.categories.is_empty() {
            target_category = 0;
        } else if target_category >= doc.categories.len() {
            target_category = category.min(doc.categories.len() - 1);
        }
    }

    // 原任务当前真实位置（供删除定位，不受目标类别下拉影响）。
    let original_task_pos = match (&tab.doc, editing) {
        (LoadedDoc::Roadmap(doc), Some(ti)) => {
            let by_id = doc
                .categories
                .get(category)
                .and_then(|c| c.tasks.get(ti))
                .map(|t| t.id.clone())
                .and_then(|id| {
                    doc.categories.iter().enumerate().find_map(|(ci, cat)| {
                        cat.tasks.iter().position(|t| t.id == id).map(|ti| (ci, ti))
                    })
                });
            by_id.or_else(|| {
                doc.categories
                    .get(category)
                    .filter(|c| c.tasks.get(ti).is_some())
                    .map(|_| (category, ti))
            })
        }
        _ => None,
    };

    let body_h = modal_body_height(ctx, 300.0);
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("road_task_modal", tab.manuscript_id)),
        if editing.is_some() {
            "编辑重点任务"
        } else {
            "新建重点任务"
        },
        560.0,
        |ui| {
            let can_save = match &tab.doc {
                LoadedDoc::Roadmap(doc) => {
                    !doc.categories.is_empty() && doc.categories.get(target_category).is_some()
                }
                _ => false,
            };
            egui::ScrollArea::vertical()
                .id_salt("road_task_modal_scroll")
                .max_height(body_h)
                .min_scrolled_height(body_h)
                .auto_shrink([false, false])
                .scroll([false, true])
                .show(ui, |ui| {
                    let cats: Vec<String> = match &tab.doc {
                        LoadedDoc::Roadmap(doc) => doc
                            .categories
                            .iter()
                            .map(|c| c.name.trim().to_string())
                            .collect(),
                        _ => Vec::new(),
                    };
                    ui.label("所属类别（可移动或新建到其它类别）");
                    let cat_label = cats
                        .get(target_category)
                        .map(|s| s.as_str())
                        .unwrap_or("（无类别）")
                        .to_string();
                    egui::ComboBox::from_id_salt(("road_task_target_cat_combo", tab.manuscript_id))
                        .selected_text(ellipsize_width(ui, &cat_label, 320.0, 13.0))
                        .width((ui.available_width() - 8.0).min(360.0))
                        .show_ui(ui, |ui| {
                            for (ci, cname) in cats.iter().enumerate() {
                                if selected_label(
                                    ui,
                                    target_category == ci,
                                    &ellipsize_width(ui, cname, 300.0, 13.0),
                                )
                                .clicked()
                                {
                                    target_category = ci;
                                }
                            }
                        });
                    ui.add_space(6.0);

                    let total = ui.available_width();
                    let spacing = ui.spacing().item_spacing.x;
                    if total < 340.0 {
                        ui.label("编号");
                        ui.add(egui::TextEdit::singleline(&mut code).desired_width(total));
                        ui.add_space(4.0);
                        ui.label("子类别");
                        ui.add(egui::TextEdit::singleline(&mut subcategory).desired_width(total));
                    } else {
                        let code_w = ((total - spacing) * 0.28).max(72.0);
                        let sub_w = (total - spacing - code_w).max(80.0);
                        ui.horizontal_top(|ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(code_w, 56.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.label("编号");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut code).desired_width(code_w),
                                    );
                                },
                            );
                            ui.allocate_ui_with_layout(
                                egui::vec2(sub_w, 56.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.label("子类别");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut subcategory)
                                            .desired_width(sub_w),
                                    );
                                },
                            );
                        });
                    }
                    ui.add_space(6.0);
                    ui.label("重点任务名称");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut name)
                            .id(name_id)
                            .hint_text("输入重点任务名称")
                            .desired_width(ui.available_width()),
                    );
                    request_modal_name_focus_once(ui.ctx(), tab.manuscript_id, "task", name_id);
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        enter_save = true;
                    }
                });
            let save_enabled = can_save && !code.trim().is_empty() && !name.trim().is_empty();
            let mut choice = modal_edit_buttons(
                ui,
                tab.modal_error.as_deref(),
                if editing.is_some() {
                    Some("删除这项重点任务（连同其下节点）")
                } else {
                    None
                },
                save_enabled,
                editing.is_some(),
            );
            if enter_save && save_enabled {
                choice = ModalChoice::Save;
            }
            choice
        },
    );
    ctx.data_mut(|d| d.insert_temp(target_cat_key, target_category));

    if dismissed || choice == ModalChoice::Cancel {
        ctx.data_mut(|d| d.remove_temp::<usize>(target_cat_key));
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Delete {
        delete = true;
    }
    if delete {
        if let Some((ci, ti)) = original_task_pos {
            let form_modal = Modal::RoadTask {
                category,
                editing,
                code,
                subcategory,
                name,
            };
            tab.modal_error = None;
            return Some(Modal::ConfirmDelete {
                target: DeleteTarget::RoadmapTask {
                    category: ci,
                    task: ti,
                },
                return_to: Some(Box::new(form_modal)),
            });
        }
        return None;
    }
    let form = Modal::RoadTask {
        category,
        editing,
        code: code.clone(),
        subcategory: subcategory.clone(),
        name: name.clone(),
    };
    if choice == ModalChoice::Save {
        let result = match &mut tab.doc {
            LoadedDoc::Roadmap(doc) => apply_task_save(
                doc,
                category,
                editing,
                &code,
                &subcategory,
                &name,
                target_category,
            ),
            _ => Err("文档类型不符".into()),
        };
        match result {
            Ok((ci, _)) => {
                let comment = if editing.is_some() {
                    "编辑重点任务"
                } else {
                    "新建重点任务"
                };
                if save_and_reload(store, tab, state, comment).is_ok() {
                    tab.modal_error = None;
                    tab.category_tab = category_tab_for_real(ci);
                    ctx.data_mut(|d| d.remove_temp::<usize>(target_cat_key));
                    return None;
                }
                // 保存失败已 reload 回原位置：保留表单字段草稿（category 保持源类别）。
                return Some(form);
            }
            Err(err) => {
                tab.modal_error = Some(err);
            }
        }
    }
    Some(form)
}

// ───────────────────────────── 节点弹窗会话与编辑表单 ─────────────────────────────

#[derive(Clone, Default)]
struct NodeModalSession {
    node_id: String,
    editing: Option<usize>,
    /// 打开弹窗时编辑器初始条目（`acceptance_list()` 结果），用于精确判断用户是否改过验收。
    initial_items: Vec<AcceptItem>,
    had_explicit_items: bool,
    original_due: String,
    original_status: NodeStatus,
}

fn find_node_location(doc: &RoadmapDoc, node_id: &str) -> Option<(usize, usize, usize)> {
    if node_id.is_empty() {
        return None;
    }
    for (ci, cat) in doc.categories.iter().enumerate() {
        for (ti, task) in cat.tasks.iter().enumerate() {
            if let Some(ni) = task.nodes.iter().position(|n| n.id == node_id) {
                return Some((ci, ti, ni));
            }
        }
    }
    None
}

fn fixed_text_area_outer_height(ui: &egui::Ui, rows: usize) -> f32 {
    let row_height = ui.text_style_height(&egui::TextStyle::Body).max(1.0);
    let inner_height = (row_height * rows as f32 + 4.0).max(row_height + 4.0);
    let stroke = ui.visuals().widgets.inactive.bg_stroke.width;
    inner_height + (4.0 + stroke) * 2.0
}

fn fixed_text_area_with_id(
    ui: &mut egui::Ui,
    widget_id: egui::Id,
    id_salt: impl egui::AsIdSalt,
    rows: usize,
    width: f32,
    text: &mut String,
    hint: &str,
) -> egui::Response {
    let row_height = ui.text_style_height(&egui::TextStyle::Body).max(1.0);
    let inner_height = (row_height * rows as f32 + 4.0).max(row_height + 4.0);
    let width = width.min(ui.available_width()).max(24.0);
    let visuals = ui.visuals().clone();
    let stroke = visuals.widgets.inactive.bg_stroke;
    let outer_height = inner_height + (4.0 + stroke.width) * 2.0;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, outer_height), egui::Sense::hover());
    ui.painter().rect(
        rect,
        visuals.widgets.inactive.corner_radius,
        visuals.text_edit_bg_color(),
        stroke,
        egui::StrokeKind::Inside,
    );
    let content_rect = rect.shrink2(egui::vec2(8.0 + stroke.width, 4.0 + stroke.width));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(content_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(content_rect.intersect(ui.clip_rect()));
    let inner_width = content_rect.width();
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .max_height(inner_height)
        .min_scrolled_height(inner_height)
        .auto_shrink([false, false])
        .scroll([false, true])
        .show(&mut child, |ui| {
            ui.add(
                egui::TextEdit::multiline(text)
                    .id(widget_id)
                    .hint_text(hint.to_owned())
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_width(inner_width)
                    .desired_rows(rows),
            )
        });
    response
}

fn put_icon_btn(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    enabled: bool,
    icon: theme::Icon,
    label: &str,
) -> egui::Response {
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::centered_and_justified(
                egui::Direction::TopDown,
            )),
        |ui| theme::icon_button_enabled(ui, enabled, icon, label),
    )
    .inner
}

/// 三个紧凑图标按钮（上移/下移/删除）作为整体固定排布，绝不拆行。
#[allow(clippy::too_many_arguments)]
fn draw_triple_controls(
    ui: &mut egui::Ui,
    controls_rect: egui::Rect,
    index: usize,
    len: usize,
    top_label: &str,
    bottom_label: &str,
    remove_label: &str,
    _danger_remove: bool,
) -> (bool, bool, bool) {
    let mut up = false;
    let mut down = false;
    let mut remove = false;
    let n = 3.0f32;
    let gap = 4.0;
    let slot_w = ((controls_rect.width() - gap * (n - 1.0)) / n).max(16.0);
    let h = controls_rect.height().min(30.0);
    for i in 0..3 {
        let left = controls_rect.left() + i as f32 * (slot_w + gap);
        let r = egui::Rect::from_min_size(
            egui::pos2(left, controls_rect.center().y - h / 2.0),
            egui::vec2(slot_w, h),
        );
        let resp = match i {
            0 => put_icon_btn(
                ui,
                r,
                index > 0,
                theme::Icon::ArrowUp,
                &format!("上移{top_label} {}", index + 1),
            ),
            1 => put_icon_btn(
                ui,
                r,
                index + 1 < len,
                theme::Icon::ArrowDown,
                &format!("下移{bottom_label} {}", index + 1),
            ),
            _ => put_icon_btn(ui, r, true, theme::Icon::X, remove_label),
        };
        match i {
            0 => up = resp.clicked(),
            1 => down = resp.clicked(),
            _ => remove = resp.clicked(),
        }
    }
    (up, down, remove)
}

#[allow(clippy::too_many_arguments)]
fn node_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    mut category: usize,
    mut task: usize,
    editing: Option<usize>,
    mut node: RoadNode,
) -> Option<Modal> {
    ensure_official_fonts(ctx);
    let session_key = egui::Id::unique(("road_node_modal_session", tab.manuscript_id));
    let doc_node_pos = match &tab.doc {
        LoadedDoc::Roadmap(doc) => find_node_location(doc, &node.id),
        _ => None,
    };
    let is_new_session = ctx
        .data(|d| d.get_temp::<NodeModalSession>(session_key))
        .map(|s| s.node_id != node.id || s.editing != editing)
        .unwrap_or(true);
    let session = if is_new_session {
        let (initial_items, had_explicit, original_due, original_status) =
            match (&tab.doc, doc_node_pos, editing) {
                (LoadedDoc::Roadmap(doc), Some((ci, ti, ni)), Some(_)) => {
                    let orig = &doc.categories[ci].tasks[ti].nodes[ni];
                    (
                        orig.acceptance_list(),
                        !orig.acceptance_items.is_empty(),
                        orig.due_date.clone(),
                        orig.status,
                    )
                }
                _ => (
                    node.acceptance_list(),
                    !node.acceptance_items.is_empty(),
                    node.due_date.clone(),
                    node.status,
                ),
            };
        let session = NodeModalSession {
            node_id: node.id.clone(),
            editing,
            initial_items,
            had_explicit_items: had_explicit,
            original_due,
            original_status,
        };
        // 首次打开把编辑器缓冲初始化为初始条目；之后跨帧保留用户编辑。
        node.acceptance_items = session.initial_items.clone();
        if node
            .acceptance_items
            .iter()
            .all(|i| i.text.trim().is_empty())
            && node.status == NodeStatus::None
        {
            node.status = session.original_status;
        }
        ctx.data_mut(|d| d.insert_temp(session_key, session.clone()));
        session
    } else {
        ctx.data(|d| d.get_temp::<NodeModalSession>(session_key))
            .expect("刚确认存在会话")
    };

    // 目标父下拉合法化。
    let mut delete = false;
    let mut remove_item: Option<usize> = None;
    let mut move_item_req: Option<(usize, isize)> = None;
    let mut remove_pair: Option<usize> = None;
    let mut move_pair_req: Option<(usize, isize)> = None;

    let max_budget = (ctx.content_rect().height() - 190.0).clamp(140.0, 520.0);
    let snap_h_id = session_key.with("node_body_snap_h");
    let snap_locked_id = session_key.with("node_body_snap_locked");
    let budget_id = session_key.with("node_body_snap_budget");
    let stored_budget = ctx.data(|d| d.get_temp::<f32>(budget_id));
    let needs_reset = is_new_session || stored_budget != Some(max_budget);
    if needs_reset {
        ctx.data_mut(|d| {
            d.insert_temp(snap_locked_id, false);
            d.insert_temp(snap_h_id, max_budget);
            d.insert_temp(budget_id, max_budget);
        });
    }
    let budget = ctx.data(|d| d.get_temp::<f32>(budget_id).unwrap_or(max_budget));
    let snap_locked = ctx.data(|d| d.get_temp::<bool>(snap_locked_id).unwrap_or(false));
    let body_height = ctx.data(|d| d.get_temp::<f32>(snap_h_id).unwrap_or(budget));
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("road_node_modal", tab.manuscript_id)),
        if editing.is_some() {
            "编辑节点"
        } else {
            "新建节点"
        },
        720.0,
        |ui| {
            let (cat_names, cat_task_names, can_save): (Vec<String>, Vec<String>, bool) =
                match &tab.doc {
                    LoadedDoc::Roadmap(doc) => {
                        if doc.categories.is_empty() {
                            (Vec::new(), Vec::new(), false)
                        } else {
                            let cat_names = doc
                                .categories
                                .iter()
                                .map(|c| c.name.trim().to_string())
                                .collect::<Vec<_>>();
                            let ci = category.min(cat_names.len() - 1);
                            let task_names = doc.categories[ci]
                                .tasks
                                .iter()
                                .map(|t| format!("{} · {}", t.code.trim(), t.name.trim()))
                                .collect::<Vec<_>>();
                            let ok = !doc.categories[ci].tasks.is_empty()
                                && doc.categories[ci].tasks.get(task).is_some();
                            (cat_names, task_names, ok)
                        }
                    }
                    _ => (Vec::new(), Vec::new(), false),
                };

            let sec_ends_cell: std::cell::RefCell<(Vec<f32>, f32)> =
                std::cell::RefCell::new((Vec::new(), body_height));
            let sa = egui::ScrollArea::vertical()
                .id_salt("road_node_modal_scroll")
                .scroll([false, true])
                .auto_shrink([false, false])
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let content_top_y = ui.cursor().top();
                    let mut local_ends: Vec<f32> = Vec::new();
                    // 所属类别 / 所属重点任务联动下拉（含 0 节点空任务）。
                    let total_w = ui.available_width();
                    let two_col = total_w >= 380.0;
                    let col_gap = ui.spacing().item_spacing.x;
                    if two_col {
                        let cw = ((total_w - col_gap) * 0.42).max(100.0);
                        let tw = (total_w - col_gap - cw).max(100.0);
                        ui.horizontal_top(|ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(cw, 52.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.label("所属类别");
                                    let cur = cat_names
                                        .get(category)
                                        .map(|s| s.as_str())
                                        .unwrap_or("（无类别）");
                                    egui::ComboBox::from_id_salt((
                                        "node_target_cat",
                                        tab.manuscript_id,
                                    ))
                                    .selected_text(ellipsize_width(
                                        ui,
                                        cur,
                                        (cw - 28.0).max(40.0),
                                        13.0,
                                    ))
                                    .width(cw)
                                    .show_ui(ui, |ui| {
                                        for (ci, name) in cat_names.iter().enumerate() {
                                            if selected_label(
                                                ui,
                                                category == ci,
                                                &ellipsize_width(
                                                    ui,
                                                    name,
                                                    220.0,
                                                    13.0,
                                                ),
                                            )
                                            .clicked()
                                            {
                                                category = ci;
                                            }
                                        }
                                    });
                                },
                            );
                            ui.allocate_ui_with_layout(
                                egui::vec2(tw, 52.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.label("所属重点任务");
                                    let cur = cat_task_names
                                        .get(task)
                                        .cloned()
                                        .unwrap_or_else(|| "（该类别暂无重点任务）".into());
                                    egui::ComboBox::from_id_salt((
                                        "node_target_task",
                                        tab.manuscript_id,
                                    ))
                                    .selected_text(ellipsize_width(
                                        ui,
                                        &cur,
                                        (tw - 28.0).max(40.0),
                                        13.0,
                                    ))
                                    .width(tw)
                                    .show_ui(ui, |ui| {
                                        if cat_task_names.is_empty() {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(
                                                        "该类别下还没有重点任务，请先在类别下新建。",
                                                    )
                                                    .color(theme::text_soft()),
                                                )
                                                .wrap(),
                                            );
                                        }
                                        for (ti, name) in cat_task_names.iter().enumerate() {
                                            if selected_label(
                                                ui,
                                                task == ti,
                                                &ellipsize_width(
                                                    ui,
                                                    name,
                                                    280.0,
                                                    13.0,
                                                ),
                                            )
                                            .clicked()
                                            {
                                                task = ti;
                                            }
                                        }
                                    });
                                },
                            );
                        });
                    } else {
                        ui.label("所属类别");
                        egui::ComboBox::from_id_salt(("node_target_cat", tab.manuscript_id))
                            .selected_text(ellipsize_width(
                                ui,
                                cat_names.get(category).map(|s| s.as_str()).unwrap_or("（无类别）"),
                                (total_w - 32.0).max(40.0),
                                13.0,
                            ))
                            .width(total_w.min(300.0))
                            .show_ui(ui, |ui| {
                                for (ci, name) in cat_names.iter().enumerate() {
                                    if selected_label(ui, category == ci, name).clicked() {
                                        category = ci;
                                    }
                                }
                            });
                        ui.label("所属重点任务");
                        let cur = cat_task_names
                            .get(task)
                            .cloned()
                            .unwrap_or_else(|| "（该类别暂无重点任务）".into());
                        egui::ComboBox::from_id_salt(("node_target_task", tab.manuscript_id))
                            .selected_text(ellipsize_width(
                                ui,
                                &cur,
                                (total_w - 32.0).max(40.0),
                                13.0,
                            ))
                            .width(total_w.min(300.0))
                            .show_ui(ui, |ui| {
                                for (ti, name) in cat_task_names.iter().enumerate() {
                                    if selected_label(ui, task == ti, name).clicked() {
                                        task = ti;
                                    }
                                }
                            });
                    }
                    if !can_save {
                        ui.label(
                            egui::RichText::new(
                                "目标类别下还没有重点任务，无法保存节点；请先选择有任务的类别或新建重点任务。",
                            )
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text()),
                        );
                    }
                    ui.add_space(6.0);
                    local_ends.push(ui.cursor().top() - content_top_y);

                    ui.label("节点任务");
                    let name_id = modal_name_text_id(tab.manuscript_id, "node");
                    fixed_text_area_with_id(
                        ui,
                        name_id,
                        "road_node_name_field",
                        2,
                        ui.available_width(),
                        &mut node.name,
                        "",
                    );
                    request_modal_name_focus_once(ui.ctx(), tab.manuscript_id, "node", name_id);
                    ui.add_space(6.0);
                    local_ends.push(ui.cursor().top() - content_top_y);

                    // 时间节点（年月日录入 + 中文日历 + 月末快捷）+ 宽容提示 + 状态区。
                    let full_w = ui.available_width();
                    ui.horizontal(|ui| {
                        ui.label("时间节点");
                        let edit_w = (full_w - 86.0).clamp(110.0, 210.0);
                        date_input::field(
                            ui,
                            egui::Id::unique(("road_node_due_input", tab.manuscript_id)),
                            &mut node.due_date,
                            edit_w,
                            true,
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.add_space(0.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new("正常录入请选到年月日；留空表示未排期")
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                            )
                            .wrap_mode(egui::TextWrapMode::Extend),
                        );
                    });
                    date_input::hint(ui, &node.due_date, &session.original_due);

                    // 状态显示：有非空验收条目 -> 自动推导只读徽标；无有效条目 -> 手动状态下拉。
                    let cleaned_items = clean_acceptance_items(&node.acceptance_items);
                    if !cleaned_items.is_empty() {
                        let mut preview = node.clone();
                        preview.acceptance_items = cleaned_items;
                        let preview_status = preview.effective_status();
                        ui.horizontal(|ui| {
                            ui.label("状态：");
                            node_status_badge(ui, preview_status);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new("由验收达成与到期日期自动推导")
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text_soft()),
                                )
                                .wrap_mode(egui::TextWrapMode::Extend),
                            );
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label("手动状态（无检验标准）：");
                            egui::ComboBox::from_id_salt((
                                "node_manual_status",
                                tab.manuscript_id,
                            ))
                            .selected_text(node.status.label())
                            .width(110.0)
                            .show_ui(ui, |ui| {
                                for st in NodeStatus::ALL {
                                    if selected_label(
                                        ui,
                                        node.status == st,
                                        st.label(),
                                    )
                                    .clicked()
                                    {
                                        node.status = st;
                                    }
                                }
                            });
                        });
                    }
                    ui.add_space(6.0);
                    local_ends.push(ui.cursor().top() - content_top_y);

                    ui.label("成果形式");
                    fixed_text_area(
                        ui,
                        "road_node_deliverable_field",
                        2,
                        ui.available_width(),
                        &mut node.deliverable,
                        "",
                    );
                    ui.add_space(6.0);
                    local_ends.push(ui.cursor().top() - content_top_y);

                    ui.label("检验标准（可留空；勾选表示已达成，状态自动推导）");
                    let item_count = node.acceptance_items.len();
                    #[cfg(test)]
                    let mut test_accept_rects: Vec<egui::Rect> = Vec::new();
                    let area_h = fixed_text_area_outer_height(ui, 2);
                    for (ii, item) in node.acceptance_items.iter_mut().enumerate() {
                        let w = ui.available_width();
                        let gap = ui.spacing().item_spacing.x;
                        let cb_slot_w = 26.0f32;
                        let controls_w = 104.0f32;
                        if w >= cb_slot_w + controls_w + 160.0 {
                            let edit_w = (w - cb_slot_w - controls_w - gap * 2.0).max(80.0);
                            let row_result = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                let (cb_slot_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(cb_slot_w, area_h),
                                    egui::Sense::hover(),
                                );
                                let cb_resp = ui
                                    .scope_builder(
                                        egui::UiBuilder::new()
                                            .max_rect(cb_slot_rect)
                                            .layout(egui::Layout::centered_and_justified(
                                                egui::Direction::TopDown,
                                            )),
                                        |ui| ui.add(egui::Checkbox::new(&mut item.done, "")),
                                    )
                                    .inner;
                                cb_resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::CheckBox,
                                        true,
                                        format!("节点检验标准{}达成", ii + 1),
                                    )
                                });
                                let edit_resp = fixed_text_area(
                                    ui,
                                    ("road_node_acceptance_field", ii),
                                    2,
                                    edit_w,
                                    &mut item.text,
                                    "一条可检验的标准",
                                );
                                let _ = edit_resp.rect;
                                let cw = ui.available_width().min(controls_w).max(40.0);
                                let (controls_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(cw, area_h),
                                    egui::Sense::hover(),
                                );
                                let triple = draw_triple_controls(
                                    ui,
                                    controls_rect,
                                    ii,
                                    item_count,
                                    "检验标准",
                                    "检验标准",
                                    &format!("删除检验标准 {}", ii + 1),
                                    false,
                                );
                                #[cfg(test)]
                                {
                                    test_accept_rects.push(cb_slot_rect);
                                    test_accept_rects.push(edit_resp.rect);
                                    test_accept_rects.push(controls_rect);
                                }
                                triple
                            });
                            let (up, down, remove) = row_result.inner;
                            if up {
                                move_item_req = Some((ii, -1));
                            }
                            if down {
                                move_item_req = Some((ii, 1));
                            }
                            if remove {
                                remove_item = Some(ii);
                            }
                        } else {
                            let edit_w = (w - cb_slot_w - gap).max(60.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                let (cb_slot_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(cb_slot_w, area_h),
                                    egui::Sense::hover(),
                                );
                                let cb_resp = ui
                                    .scope_builder(
                                        egui::UiBuilder::new()
                                            .max_rect(cb_slot_rect)
                                            .layout(egui::Layout::centered_and_justified(
                                                egui::Direction::TopDown,
                                            )),
                                        |ui| ui.add(egui::Checkbox::new(&mut item.done, "")),
                                    )
                                    .inner;
                                cb_resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::CheckBox,
                                        true,
                                        format!("节点检验标准{}达成", ii + 1),
                                    )
                                });
                                let edit_resp = fixed_text_area(
                                    ui,
                                    ("road_node_acceptance_field", ii),
                                    2,
                                    edit_w,
                                    &mut item.text,
                                    "一条可检验的标准",
                                );
                                let _ = edit_resp.rect;
                                #[cfg(test)]
                                {
                                    test_accept_rects.push(cb_slot_rect);
                                    test_accept_rects.push(edit_resp.rect);
                                }
                            });
                            let cw = controls_w.min(w).max(40.0);
                            let (controls_rect, _) = ui.allocate_exact_size(
                                egui::vec2(cw, 28.0),
                                egui::Sense::hover(),
                            );
                            let (up, down, remove) = draw_triple_controls(
                                ui,
                                controls_rect,
                                ii,
                                item_count,
                                "检验标准",
                                "检验标准",
                                &format!("删除检验标准 {}", ii + 1),
                                false,
                            );
                            #[cfg(test)]
                            test_accept_rects.push(controls_rect);
                            if up {
                                move_item_req = Some((ii, -1));
                            }
                            if down {
                                move_item_req = Some((ii, 1));
                            }
                            if remove {
                                remove_item = Some(ii);
                            }
                        }
                        ui.add_space(8.0);
                        local_ends.push(ui.cursor().top() - content_top_y);
                    }
                    ui.add_space(6.0);
                    let add_accept_resp = ui
                        .add(theme::icon_text_button(
                            theme::Icon::Plus,
                            "添加检验标准",
                        ))
                        .on_hover_text("添加一条可检验标准");
                    #[cfg(test)]
                    test_accept_rects.push(add_accept_resp.rect);
                    #[cfg(test)]
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(
                            egui::Id::unique(("road_test_node_accept_rects", tab.manuscript_id)),
                            test_accept_rects,
                        )
                    });
                    if add_accept_resp.clicked() {
                        node.acceptance_items.push(AcceptItem::default());
                    }
                    ui.add_space(6.0);
                    local_ends.push(ui.cursor().top() - content_top_y);

                    // 责任单位 / 责任人。
                    ui.label("责任单位 / 责任人（一一对应，填报顺序首位为主责）");
                    ui.label(
                        egui::RichText::new("多人用顿号分隔；可用右侧按钮调整顺序")
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    );
                    let pair_count = node.responsible.len();
                    for (pi, pair) in node.responsible.iter_mut().enumerate() {
                        let w = ui.available_width();
                        let gap = ui.spacing().item_spacing.x;
                        if w >= 420.0 {
                            let controls_w = 104.0f32;
                            let between_w = 28.0f32;
                            let safe = (w - controls_w - between_w - gap * 5.0).max(140.0);
                            let unit_w = (safe * 0.52).max(50.0);
                            let owner_w = (safe - unit_w).max(50.0);
                            let row_out = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                ui.add(
                                    egui::TextEdit::singleline(&mut pair.unit)
                                        .hint_text("责任单位")
                                        .desired_width(unit_w),
                                );
                                ui.label(
                                    egui::RichText::new("对应")
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text_soft()),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut pair.owner)
                                        .hint_text("责任人")
                                        .desired_width(owner_w),
                                );
                                let cw = ui.available_width().min(controls_w).max(40.0);
                                let (controls_rect, _) =
                                    ui.allocate_exact_size(egui::vec2(cw, 30.0), egui::Sense::hover());
                                draw_triple_controls(
                                    ui,
                                    controls_rect,
                                    pi,
                                    pair_count,
                                    "责任人行",
                                    "责任人行",
                                    &format!("移除这对 {}", pi + 1),
                                    false,
                                )
                            });
                            let (up, down, remove) = row_out.inner;
                            if up {
                                move_pair_req = Some((pi, -1));
                            }
                            if down {
                                move_pair_req = Some((pi, 1));
                            }
                            if remove {
                                remove_pair = Some(pi);
                            }
                        } else {
                            ui.add(
                                egui::TextEdit::singleline(&mut pair.unit)
                                    .hint_text("责任单位")
                                    .desired_width(w),
                            );
                            let row_out = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                let cw = 104.0f32;
                                let ow = (w - cw - gap * 2.0).max(60.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut pair.owner)
                                        .hint_text("责任人")
                                        .desired_width(ow),
                                );
                                let avail_cw = ui.available_width().min(cw).max(40.0);
                                let (controls_rect, _) =
                                    ui.allocate_exact_size(egui::vec2(avail_cw, 30.0), egui::Sense::hover());
                                draw_triple_controls(
                                    ui,
                                    controls_rect,
                                    pi,
                                    pair_count,
                                    "责任人行",
                                    "责任人行",
                                    &format!("移除这对 {}", pi + 1),
                                    false,
                                )
                            });
                            let (up, down, remove) = row_out.inner;
                            if up {
                                move_pair_req = Some((pi, -1));
                            }
                            if down {
                                move_pair_req = Some((pi, 1));
                            }
                            if remove {
                                remove_pair = Some(pi);
                            }
                        }
                        ui.add_space(4.0);
                        local_ends.push(ui.cursor().top() - content_top_y);
                    }
                    if ui
                        .add(theme::icon_text_button(
                            theme::Icon::Plus,
                            "添加单位与责任人",
                        ))
                        .on_hover_text("添加一行责任单位与责任人对应关系")
                        .clicked()
                    {
                        node.responsible.push(Responsible::default());
                    }
                    local_ends.push(ui.cursor().top() - content_top_y);
                    let total_h = local_ends.last().copied().unwrap_or(body_height);
                    *sec_ends_cell.borrow_mut() = (local_ends, total_h);
                });
            let (sec_vec, total_h) = sec_ends_cell.take();
            if !snap_locked {
                let next_h = grid::snap_node_body_height(&sec_vec, total_h, budget);
                ctx.data_mut(|d| {
                    d.insert_temp(snap_h_id, next_h);
                    if (next_h - body_height).abs() < 0.5 {
                        d.insert_temp(snap_locked_id, true);
                    }
                });
            }
            ui.painter().line_segment(
                [
                    egui::pos2(sa.inner_rect.left(), sa.inner_rect.bottom()),
                    egui::pos2(sa.inner_rect.right(), sa.inner_rect.bottom()),
                ],
                egui::Stroke::new(1.0, theme::border_strong()),
            );
            ui.add_space(4.0);
            let slot_top = ui.cursor().top();
            let slot_rect = egui::Rect::from_min_max(
                egui::pos2(sa.inner_rect.left(), slot_top),
                egui::pos2(sa.inner_rect.right(), slot_top + 40.0),
            );
            let save_enabled = can_save && !node.name.trim().is_empty();
            let choice = modal_edit_buttons(
                ui,
                tab.modal_error.as_deref(),
                if editing.is_some() {
                    Some("删除这个节点")
                } else {
                    None
                },
                save_enabled,
                editing.is_some(),
            );
            if tab
                .modal_error
                .as_deref()
                .is_none_or(|e| e.trim().is_empty())
            {
                ui.painter().text(
                    egui::pos2(slot_rect.left() + 2.0, slot_rect.top() + 11.0),
                    egui::Align2::LEFT_CENTER,
                    "提示：Ctrl+Enter 保存 · 勾选检验标准自动推导状态，留空可手动设定",
                    egui::FontId::proportional(theme::font_sizes::SMALL),
                    theme::text_soft(),
                );
            }
            choice
        },
    );

    // 把下拉改动后的 category/task 落到 Modal 字段跨帧持久。
    if let LoadedDoc::Roadmap(doc) = &tab.doc {
        if doc.categories.is_empty() {
            category = 0;
            task = 0;
        } else {
            category = category.min(doc.categories.len() - 1);
            if doc.categories[category].tasks.is_empty() {
                task = 0;
            } else {
                task = task.min(doc.categories[category].tasks.len() - 1);
            }
        }
    }
    if let Some(ii) = remove_item
        && ii < node.acceptance_items.len()
    {
        node.acceptance_items.remove(ii);
    }
    if let Some((ii, delta)) = move_item_req {
        move_within(&mut node.acceptance_items, ii, delta);
    }
    if let Some(pi) = remove_pair
        && pi < node.responsible.len()
    {
        node.responsible.remove(pi);
    }
    if let Some((pi, delta)) = move_pair_req {
        move_within(&mut node.responsible, pi, delta);
    }

    let form_modal = Modal::Node {
        category,
        task,
        editing,
        node: node.clone(),
    };

    if dismissed || choice == ModalChoice::Cancel {
        ctx.data_mut(|d| d.remove_temp::<NodeModalSession>(session_key));
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Delete {
        delete = true;
    }
    if delete {
        if let Some(orig_editing) = editing {
            // 删除目标按原始节点 id 在文档中的真实位置构造，不受目标下拉影响。
            let pos = match &tab.doc {
                LoadedDoc::Roadmap(doc) => find_node_location(doc, &node.id).or_else(|| {
                    doc.categories
                        .get(category)
                        .and_then(|c| c.tasks.get(task))
                        .and_then(|t| t.nodes.get(orig_editing))
                        .map(|_| (category, task, orig_editing))
                }),
                _ => None,
            };
            if let Some((ci, ti, ni)) = pos {
                tab.modal_error = None;
                return Some(Modal::ConfirmDelete {
                    target: DeleteTarget::RoadmapNode {
                        category: ci,
                        task: ti,
                        node: ni,
                    },
                    return_to: Some(Box::new(form_modal)),
                });
            }
        }
        return None;
    }
    if choice == ModalChoice::Save {
        // 精确判据：当前编辑器清洗后的条目与打开时 initial_items 是否不同。
        let cleaned_now = clean_acceptance_items(&node.acceptance_items);
        let initial_clean = clean_acceptance_items(&session.initial_items);
        let items_changed = cleaned_now != initial_clean;
        let normalize_items = items_changed || session.had_explicit_items;
        let due_for_save = session.original_due.clone();
        let result = match &mut tab.doc {
            LoadedDoc::Roadmap(doc) => apply_node_save(
                doc,
                category,
                task,
                editing,
                category,
                task,
                &node,
                normalize_items,
                Some(&due_for_save),
            ),
            _ => Err("文档类型不符".into()),
        };
        match result {
            Ok((_ci, _ti, _ni)) => {
                let comment = if editing.is_some() {
                    "编辑节点"
                } else {
                    "新建节点"
                };
                if save_and_reload(store, tab, state, comment).is_ok() {
                    ctx.data_mut(|d| d.remove_temp::<NodeModalSession>(session_key));
                    tab.modal_error = None;
                    return None;
                }
                // 保存失败 doc 已 reload；跨帧条目缓冲仍保留用户当前编辑。
            }
            Err(err) => {
                tab.modal_error = Some(err);
            }
        }
    }
    Some(form_modal)
}

/// 归档或只读查看用的完整节点详情：全文换行展示，无任何保存/删除按钮。
fn readonly_node_modal(
    ctx: &egui::Context,
    tab: &mut PlanTab,
    archived: bool,
    category: usize,
    task: usize,
    editing: Option<usize>,
    node: &RoadNode,
) -> Option<Modal> {
    let mut close = false;
    let title = if archived {
        "查看节点详情（已归档只读）"
    } else {
        "查看节点详情（只读）"
    };
    let (_, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("road_node_readonly", tab.manuscript_id)),
        title,
        680.0,
        |ui| {
            let body_h = modal_body_height(ctx, 460.0);
            egui::ScrollArea::vertical()
                .id_salt("road_node_readonly_scroll")
                .max_height(body_h)
                .min_scrolled_height(body_h)
                .auto_shrink([false, false])
                .scroll([false, true])
                .show(ui, |ui| {
                    let (cat_name, task_label) = match &tab.doc {
                        LoadedDoc::Roadmap(doc) => {
                            let cname = doc
                                .categories
                                .get(category)
                                .map(|c| c.name.trim().to_string())
                                .unwrap_or_else(|| "未知类别".into());
                            let tlabel = doc
                                .categories
                                .get(category)
                                .and_then(|c| c.tasks.get(task))
                                .map(|t| {
                                    format!(
                                        "{} · {} · {}",
                                        t.code.trim(),
                                        t.subcategory.trim(),
                                        t.name.trim()
                                    )
                                })
                                .unwrap_or_else(|| "未知重点任务".into());
                            (cname, tlabel)
                        }
                        _ => (String::new(), String::new()),
                    };
                    ui.label(
                        egui::RichText::new(format!("所属类别：{cat_name}"))
                            .color(theme::text_soft())
                            .size(theme::font_sizes::SMALL),
                    );
                    ui.label(
                        egui::RichText::new(format!("所属重点任务：{task_label}"))
                            .color(theme::text_soft())
                            .size(theme::font_sizes::SMALL),
                    );
                    if let Some(ni) = editing {
                        ui.label(
                            egui::RichText::new(format!("节点序号：第 {} 项", ni + 1))
                                .color(theme::text_soft())
                                .size(theme::font_sizes::SMALL),
                        );
                    }
                    ui.add_space(6.0);

                    let status = node.effective_status();
                    ui.horizontal(|ui| {
                        ui.label("节点状态：");
                        node_status_badge(ui, status);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(status.label()).color(theme::text()),
                            )
                            .wrap(),
                        );
                    });
                    let due_label = week::format_due_full_tip(&node.due_date);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("时间节点：{due_label}"))
                                .color(theme::text()),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);

                    ui.label(
                        egui::RichText::new("节点任务")
                            .strong()
                            .color(theme::text()),
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(if node.name.trim().is_empty() {
                                "（未填写）"
                            } else {
                                node.name.trim()
                            })
                            .size(14.0)
                            .color(theme::text()),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new("成果形式")
                            .strong()
                            .color(theme::text()),
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(if node.deliverable.trim().is_empty() {
                                "（未填写）"
                            } else {
                                node.deliverable.trim()
                            })
                            .color(theme::text()),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);

                    ui.label(
                        egui::RichText::new("检验标准")
                            .strong()
                            .color(theme::text()),
                    );
                    let items = node.acceptance_list();
                    if items.is_empty() {
                        ui.label(
                            egui::RichText::new("（无检验标准条目）").color(theme::text_soft()),
                        );
                    } else {
                        for item in &items {
                            if item.text.trim().is_empty() {
                                continue;
                            }
                            ui.horizontal_top(|ui| {
                                let icon = if item.done {
                                    theme::Icon::SquareCheck
                                } else {
                                    theme::Icon::Square
                                };
                                let icon_rect = egui::Rect::from_center_size(
                                    egui::pos2(ui.cursor().min.x + 8.0, ui.cursor().min.y + 8.0),
                                    egui::vec2(15.0, 15.0),
                                );
                                icon.image_sized(15.0)
                                    .tint(if item.done {
                                        theme::success()
                                    } else {
                                        theme::text_soft()
                                    })
                                    .paint_at(ui, icon_rect);
                                ui.add_space(22.0);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(item.text.trim()).color(theme::text()),
                                    )
                                    .wrap(),
                                );
                            });
                        }
                    }
                    ui.add_space(8.0);

                    ui.label(
                        egui::RichText::new("责任单位 / 责任人")
                            .strong()
                            .color(theme::text()),
                    );
                    let non_empty_pairs: Vec<&Responsible> = node
                        .responsible
                        .iter()
                        .filter(|p| !p.unit.trim().is_empty() || !p.owner.trim().is_empty())
                        .collect();
                    if non_empty_pairs.is_empty() {
                        ui.label(egui::RichText::new("（未填写）").color(theme::text_soft()));
                    } else {
                        for pair in non_empty_pairs {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "{}  ·  {}",
                                        if pair.unit.trim().is_empty() {
                                            "（未填单位）"
                                        } else {
                                            pair.unit.trim()
                                        },
                                        if pair.owner.trim().is_empty() {
                                            "（未填责任人）"
                                        } else {
                                            pair.owner.trim()
                                        }
                                    ))
                                    .color(theme::text()),
                                )
                                .wrap(),
                            );
                        }
                    }
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(if archived {
                            "已归档计划只读，不可修改。如需编辑请先在计划库中取消归档。"
                        } else {
                            "只读查看，不可修改。"
                        })
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                    );
                });
            close = modal_close_only_buttons(ui);
        },
    );
    if dismissed || close {
        tab.modal_error = None;
        return None;
    }
    Some(Modal::Node {
        category,
        task,
        editing,
        node: node.clone(),
    })
}

fn versions_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    list: &[crate::manuscript::VersionRow],
    confirm: &mut Option<i64>,
) -> Option<Modal> {
    let mut rollback: Option<i64> = None;
    let mut close_clicked = false;
    let list_height = modal_body_height(ctx, 320.0);
    let (_, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("plan_versions_modal", tab.manuscript_id)),
        "版本历史",
        560.0,
        |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(
                        "每次保存自动提交一个版本；可以回退到任一旧版本（回退会追加一个新版本，不抹掉历史）。",
                    )
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("plan_versions_scroll")
                .max_height(list_height)
                .min_scrolled_height(list_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if list.is_empty() {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new("暂无历史版本。").color(theme::text_soft()),
                            )
                            .wrap(),
                        );
                    }
                    for version in list.iter().rev() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(format!("第 {} 版", version.version_number))
                                    .strong()
                                    .color(theme::text()),
                            );
                            if version.is_latest {
                                ui.label(
                                    egui::RichText::new("当前")
                                        .color(theme::text())
                                        .background_color(theme::accent_soft()),
                                );
                            }
                            ui.label(
                                egui::RichText::new(
                                    version
                                        .created_at
                                        .get(..16)
                                        .unwrap_or(&version.created_at)
                                        .replace('T', " "),
                                )
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text_soft()),
                            );
                        });
                        if !version.name.trim().is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(version.name.trim()).color(theme::text()),
                                )
                                .wrap(),
                            );
                        }
                        if !version.comment.trim().is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "说明：{}",
                                        version.comment.trim()
                                    ))
                                    .color(theme::text()),
                                )
                                .wrap(),
                            );
                        }
                        if !version.is_latest && !tab.archived {
                            if *confirm == Some(version.version_number) {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new(
                                            "确定回退到这个版本？当前内容会作为旧版本保留。",
                                        )
                                        .color(theme::text()),
                                    );
                                    if ui.button("确认回退").clicked() {
                                        rollback = Some(version.version_number);
                                    }
                                    if ui.button("再想想").clicked() {
                                        *confirm = None;
                                    }
                                });
                            } else if ui.small_button("回退到此版本").clicked() {
                                *confirm = Some(version.version_number);
                            }
                        }
                        ui.separator();
                    }
                });
            // 固定高度错误槽，回退失败不撑高弹窗。
            let width = ui.available_width();
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(width, 32.0), egui::Sense::hover());
            if let Some(error) = tab.modal_error.as_deref().filter(|s| !s.trim().is_empty()) {
                ui.painter()
                    .rect_filled(rect, theme::chrome_radius(5), theme::danger_soft());
                theme::Icon::TriangleAlert
                    .image_sized(14.0)
                    .tint(theme::danger())
                    .paint_at(
                        ui,
                        egui::Rect::from_center_size(
                            egui::pos2(rect.left() + 12.0, rect.center().y),
                            egui::vec2(14.0, 14.0),
                        ),
                    );
                let font = egui::FontId::proportional(theme::font_sizes::SMALL);
                let short = ellipsize_width(ui, error, width - 40.0, theme::font_sizes::SMALL);
                ui.painter().text(
                    egui::pos2(rect.left() + 24.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    short,
                    font,
                    theme::text(),
                );
                resp.on_hover_text(error);
            }
            close_clicked = modal_close_only_buttons(ui);
        },
    );
    if let Some(version_number) = rollback {
        let result = {
            let LoadedDoc::Roadmap(_) = &tab.doc else {
                return None;
            };
            store.rollback_roadmap(tab.manuscript_id, version_number)
        };
        match result {
            Ok(_) => {
                if tab.reload(store).is_ok() {
                    state.ok(format!("已回退到第 {version_number} 版"));
                }
                tab.modal_error = None;
                return None;
            }
            Err(error) => {
                tab.modal_error = Some(format!("回退失败：{error:#}"));
                *confirm = None;
            }
        }
    }
    if dismissed || close_clicked {
        tab.modal_error = None;
        return None;
    }
    Some(Modal::Versions {
        list: list.to_vec(),
        confirm: *confirm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::{RoadCategory, RoadmapDoc};
    use crate::work_plan_ui::TimelineGranularity;
    use egui_kittest::kittest::{NodeT, Queryable};

    fn node(id: &str, name: &str) -> RoadNode {
        RoadNode {
            id: id.to_string(),
            name: name.to_string(),
            acceptance_items: vec![AcceptItem {
                text: "完成验收".into(),
                done: true,
            }],
            ..Default::default()
        }
    }

    fn roadmap_fixture() -> RoadmapDoc {
        let mut doc = RoadmapDoc::blank("测试路线图");
        doc.categories = vec![
            RoadCategory {
                id: "c1".into(),
                name: "课程建设".into(),
                tasks: vec![RoadTask {
                    id: "t1".into(),
                    code: "1".into(),
                    subcategory: "课程".into(),
                    name: "重点任务一".into(),
                    nodes: vec![node("n1", "节点一")],
                }],
            },
            RoadCategory {
                id: "c2".into(),
                name: "队伍发展".into(),
                tasks: vec![RoadTask {
                    id: "t2".into(),
                    code: "2".into(),
                    subcategory: "队伍".into(),
                    name: "重点任务二".into(),
                    nodes: vec![node("n2", "节点二"), node("n3", "节点三")],
                }],
            },
        ];
        doc
    }

    #[test]
    fn copied_node_gets_new_identity_and_keeps_contents() {
        let source = node("n1", "节点一");
        let copy = copied_node(&source);
        assert_ne!(copy.id, source.id);
        assert_eq!(copy.name, "节点一（副本）");
        assert_eq!(copy.acceptance_list(), source.acceptance_list());
        assert_eq!(copy.effective_status(), source.effective_status());
    }

    #[test]
    fn empty_task_is_listed_for_adding_first_node_only_without_filters() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks.push(RoadTask {
            id: "t-empty".into(),
            code: "1-空".into(),
            subcategory: "课程".into(),
            name: "尚未添加节点的重点任务".into(),
            nodes: Vec::new(),
        });
        let category = &doc.categories[0];
        let visible = vec![(0usize, 0usize, &category.tasks[0].nodes[0])];
        assert_eq!(visible_task_order(category, &visible, true), vec![0, 1]);
        assert_eq!(visible_task_order(category, &visible, false), vec![0]);
    }

    #[test]
    fn delete_targets_remove_expected_roadmap_children() {
        let mut doc = roadmap_fixture();
        assert!(apply_delete_target(
            &mut doc,
            &DeleteTarget::RoadmapNode {
                category: 1,
                task: 0,
                node: 1,
            }
        ));
        assert_eq!(doc.categories[1].tasks[0].nodes.len(), 1);
        assert_eq!(doc.categories[1].tasks[0].nodes[0].id, "n2");

        assert!(apply_delete_target(
            &mut doc,
            &DeleteTarget::RoadmapTask {
                category: 0,
                task: 0,
            }
        ));
        assert!(doc.categories[0].tasks.is_empty());

        assert!(apply_delete_target(
            &mut doc,
            &DeleteTarget::RoadmapCategory { index: 1 }
        ));
        assert_eq!(doc.categories.len(), 1);
        assert_eq!(doc.categories[0].id, "c1");

        assert!(!apply_delete_target(
            &mut doc,
            &DeleteTarget::RoadmapCategory { index: 9 }
        ));
        assert!(!apply_delete_target(
            &mut doc,
            &DeleteTarget::WeeklyTask { index: 0 }
        ));
    }

    #[test]
    fn category_save_rejects_duplicates_and_never_pushes_on_invalid_editing() {
        let mut doc = roadmap_fixture();
        let original = doc.clone();

        assert!(apply_category_save(&mut doc, Some(99), "新名字").is_err());
        assert_eq!(doc, original, "越界 editing 必须 Err 且 doc 不变");

        assert!(apply_category_save(&mut doc, Some(0), "队伍发展").is_err());
        assert_eq!(doc, original, "同名拒绝且不修改 doc");

        assert!(apply_category_save(&mut doc, None, "  队伍发展 ").is_err());
        let idx = apply_category_save(&mut doc, None, "  新类别  ").expect("新建成功");
        assert_eq!(idx, 2);
        assert_eq!(doc.categories[2].name, "新类别");

        apply_category_save(&mut doc, Some(0), "  课程改革  ").expect("改名成功");
        assert_eq!(doc.categories[0].name, "课程改革");
        assert_eq!(doc.categories[1].id, "c2");
    }

    #[test]
    fn task_save_validates_parent_and_code_and_moves_across_categories() {
        let mut doc = roadmap_fixture();
        let original = doc.clone();

        assert!(apply_task_save(&mut doc, 0, Some(5), "9", "", "新任务", 0).is_err());
        assert_eq!(doc, original);
        assert!(
            apply_task_save(&mut doc, 0, None, "", "课", "新任务", 0).is_err(),
            "空编号拒绝"
        );
        assert!(
            apply_task_save(&mut doc, 5, None, "9", "", "新任务", 0).is_err(),
            "不存在的源类别拒绝"
        );
        assert!(
            apply_task_save(&mut doc, 0, None, "9", "", "新任务", 9).is_err(),
            "不存在的目标类别拒绝"
        );
        // 类别 0 已有编号 1，重复拒绝。
        assert!(apply_task_save(&mut doc, 0, None, "1", "", "新任务", 0).is_err());
        assert_eq!(doc, original);

        // 新建到目标类别 1（自动编号不与 1 冲突，用 7）。
        let (ci, ti) = apply_task_save(&mut doc, 0, None, "7", "实践", "跨类新建", 1)
            .expect("新建到指定类别成功");
        assert_eq!((ci, ti), (1, 1));

        // 把类别 0 的 ti=0 移动到类别 1；自动换 code 若冲突——原 code "1" 在类别 1 无冲突。
        let (nci, nti) = apply_task_save(&mut doc, 0, Some(0), "1", "课程", "移动后的任务", 1)
            .expect("跨类别移动成功");
        assert_eq!((nci, nti), (1, 2));
        assert_eq!(doc.categories[0].tasks.len(), 0);
        assert_eq!(doc.categories[1].tasks[2].id, "t1");
        assert_eq!(doc.categories[1].tasks[2].name, "移动后的任务");
    }

    #[test]
    fn node_save_keeps_uuid_on_move_and_never_overwrites_by_stale_index() {
        let mut doc = roadmap_fixture();
        let original = doc.clone();

        // 目标父任务不存在：拒绝且 doc 完全不变。
        let err = apply_node_save(
            &mut doc,
            0,
            0,
            Some(0),
            1,
            9,
            &node("n1", "改名"),
            true,
            None,
        );
        assert!(err.is_err());
        assert_eq!(doc, original);

        // 原位置下标 0 现在是 n1，但传入的 node.id 是 n2 —— 应按 node.id 找到类别1/任务0里的 n2，
        // 绝不用下标 0 覆盖 n1！
        let mut moving = node("n2", "跨任务移动后的节点二");
        moving.due_date = "2026-05-20".into();
        let (ci, ti, ni) = apply_node_save(&mut doc, 0, 0, Some(0), 0, 0, &moving, true, None)
            .expect("按 node.id 重定位移动");
        // n2 从类别 1 移到类别 0 末尾（下标 1），n1 在下标 0 完全未被覆盖。
        assert_eq!((ci, ti, ni), (0, 0, 1));
        assert_eq!(doc.categories[0].tasks[0].nodes.len(), 2);
        assert_eq!(doc.categories[0].tasks[0].nodes[0].id, "n1");
        assert_eq!(doc.categories[0].tasks[0].nodes[0].name, "节点一");
        assert_eq!(doc.categories[0].tasks[0].nodes[1].id, "n2");
        assert_eq!(
            doc.categories[0].tasks[0].nodes[1].name,
            "跨任务移动后的节点二"
        );
        assert_eq!(doc.categories[1].tasks[0].nodes.len(), 1);
        assert_eq!(doc.categories[1].tasks[0].nodes[0].id, "n3");
    }

    #[test]
    fn node_save_cross_task_move_preserves_id_and_missing_id_rejected() {
        let mut doc = roadmap_fixture();
        // 把类别 0 / 任务 0 的 n1 移动到类别 1 / 任务 0（该任务已有 n2、n3）。
        let mut payload = doc.categories[0].tasks[0].nodes[0].clone();
        payload.name = "移动到队伍发展".into();
        let (ci, ti, ni) = apply_node_save(&mut doc, 0, 0, Some(0), 1, 0, &payload, true, None)
            .expect("跨任务移动成功");
        assert_eq!((ci, ti, ni), (1, 0, 2));
        assert_eq!(doc.categories[0].tasks[0].nodes.len(), 0);
        assert_eq!(doc.categories[1].tasks[0].nodes.len(), 3);
        assert_eq!(doc.categories[1].tasks[0].nodes[2].id, "n1");

        // 编辑不存在的 id 时即使下标 0 有其它节点也拒绝且不覆盖。
        let before = doc.clone();
        let ghost = node("ghost-id", "幽灵节点");
        assert!(apply_node_save(&mut doc, 1, 0, Some(0), 1, 0, &ghost, true, None).is_err());
        assert_eq!(doc, before);

        // 新建时若携带的 id 已存在于目标父任务，防御性换发新 UUID。
        let mut dup = payload.clone();
        dup.name = "重复 id 的新节点".into();
        let (_, _, new_ni) = apply_node_save(&mut doc, 1, 0, None, 1, 0, &dup, true, None).unwrap();
        let new_node = &doc.categories[1].tasks[0].nodes[new_ni];
        assert_ne!(new_node.id, "n1");
        assert_eq!(new_node.name, "重复 id 的新节点");
    }

    #[test]
    fn resolve_and_remove_locates_by_expected_id_after_insertions() {
        let mut doc = roadmap_fixture();
        let target = DeleteTarget::RoadmapNode {
            category: 1,
            task: 0,
            node: 1, // n3
        };
        // 模拟确认框打开期间前面插入了新类别/新节点导致下标漂移。
        doc.categories.insert(
            0,
            RoadCategory {
                id: "c0".into(),
                name: "插入的新类别".into(),
                tasks: vec![RoadTask {
                    id: "t0".into(),
                    code: "0".into(),
                    subcategory: "课程".into(),
                    name: "新任务".into(),
                    nodes: vec![node("n0", "其它新节点")],
                }],
            },
        );
        // 下标 (1,0,1) 现在指向别的节点；必须按 expected_id "n3" 找到并删除 n3。
        resolve_and_remove(&mut doc, &target, "n3").expect("按 id 删除 n3");
        assert!(
            !doc.categories
                .iter()
                .any(|c| { c.tasks.iter().any(|t| t.nodes.iter().any(|n| n.id == "n3")) })
        );
        assert!(
            doc.categories
                .iter()
                .any(|c| { c.tasks.iter().any(|t| t.nodes.iter().any(|n| n.id == "n0")) })
        );
        assert!(
            doc.categories
                .iter()
                .any(|c| { c.tasks.iter().any(|t| t.nodes.iter().any(|n| n.id == "n2")) })
        );

        let snapshot = doc.clone();
        assert!(resolve_and_remove(&mut doc, &target, "missing-id").is_err());
        assert_eq!(doc, snapshot);
    }

    #[test]
    fn copied_task_and_swap_and_code_helpers() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks[0]
            .nodes
            .push(node("n-extra", "额外节点"));
        let orig = &doc.categories[0].tasks[0];
        let copy = copied_task(orig);
        assert_ne!(copy.id, orig.id);
        assert!(copy.name.ends_with("（副本）"));
        assert_eq!(copy.nodes.len(), orig.nodes.len());
        for (a, b) in orig.nodes.iter().zip(copy.nodes.iter()) {
            assert_ne!(a.id, b.id);
            assert_eq!(a.name, b.name);
            assert_eq!(a.acceptance_list(), b.acceptance_list());
        }

        // 深复制后所有新 UUID 互不相同。
        let mut ids: Vec<&str> = vec![copy.id.as_str()];
        ids.extend(copy.nodes.iter().map(|n| n.id.as_str()));
        let unique: std::collections::HashSet<&&str> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());

        // 自动编号：现有纯数字 1、2，最大为 2 -> 3。
        assert_eq!(next_road_task_code(&doc), "3");

        // 上移下移交换位置且不越界。
        assert!(move_within(&mut doc.categories[1].tasks[0].nodes, 1, -1));
        assert_eq!(doc.categories[1].tasks[0].nodes[0].id, "n3");
        assert!(!move_within(&mut doc.categories[1].tasks[0].nodes, 0, -1));
        assert_eq!(doc.categories[1].tasks[0].nodes[0].id, "n3");
    }

    #[test]
    fn lenient_due_and_manual_status_preserved_until_items_touched() {
        let mut doc = roadmap_fixture();
        // 构造导入风格节点：due_date="待定"，0 显式验收条目，人工 status=Doing，仅 fallback 空文本。
        let imported = RoadNode {
            id: "imp-1".into(),
            name: "导入节点".into(),
            due_date: "待定".into(),
            deliverable: "旧成果".into(),
            acceptance: String::new(),
            acceptance_items: Vec::new(),
            responsible: Vec::new(),
            status: NodeStatus::Doing,
        };
        doc.categories[0].tasks[0].nodes.push(imported);

        // 未改验收与 due_date，只改 deliverable：normalize_items=false，original_due=Some("待定")。
        let mut edited = doc.categories[0].tasks[0].nodes[1].clone();
        edited.deliverable = "新成果".into();
        apply_node_save(&mut doc, 0, 0, Some(1), 0, 0, &edited, false, Some("待定"))
            .expect("保留原非标准 due_date 保存成功");
        let saved = &doc.categories[0].tasks[0].nodes[1];
        assert_eq!(saved.due_date, "待定");
        assert_eq!(saved.deliverable, "新成果");
        assert_eq!(saved.acceptance_items.len(), 0);
        assert_eq!(saved.status, NodeStatus::Doing);
        assert_eq!(saved.effective_status(), NodeStatus::Doing);

        // 用户新改成非法值 "bad"：报错且 doc 不变。
        let mut bad = edited.clone();
        bad.due_date = "bad".into();
        let before = doc.clone();
        assert!(apply_node_save(&mut doc, 0, 0, Some(1), 0, 0, &bad, false, Some("待定")).is_err());
        assert_eq!(doc, before);

        // 勾选一条后（normalize_items=true 且条目 done=true）按规则变 Done；due 规范化为 YYYY-MM-DD。
        let mut checked = edited.clone();
        checked.due_date = "2026-6".into();
        checked.acceptance_items = vec![AcceptItem {
            text: "  完成\n材料  ".into(),
            done: true,
        }];
        apply_node_save(&mut doc, 0, 0, Some(1), 0, 0, &checked, true, Some("待定"))
            .expect("规范时间保存成功");
        let after = &doc.categories[0].tasks[0].nodes[1];
        assert_eq!(after.due_date, "2026-06-30");
        assert_eq!(after.acceptance_items[0].text, "完成 材料");
        assert_eq!(after.status, NodeStatus::Done);
        assert_eq!(after.effective_status(), NodeStatus::Done);
    }

    #[test]
    fn node_save_completes_partial_dates_to_period_end_and_keeps_full_day() {
        let cases = [
            ("2026-06", "2026-06-30"),
            ("2026年2月", "2026-02-28"),
            ("2024-02", "2024-02-29"),
            ("2026Q2", "2026-06-30"),
            ("2026", "2026-12-31"),
            ("2026/6/5", "2026-06-05"),
            ("2026年6月15日", "2026-06-15"),
            ("", ""),
        ];
        for (input, expected) in cases {
            let mut doc = roadmap_fixture();
            let mut payload = doc.categories[0].tasks[0].nodes[0].clone();
            payload.due_date = input.to_string();
            apply_node_save(&mut doc, 0, 0, Some(0), 0, 0, &payload, false, None)
                .unwrap_or_else(|e| panic!("{input} 应可保存：{e}"));
            assert_eq!(
                doc.categories[0].tasks[0].nodes[0].due_date, expected,
                "{input}"
            );
        }
    }

    #[test]
    fn status_counts_ignore_status_filter_and_keep_zero_states() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks[0].nodes.push(RoadNode {
            id: "n-todo".into(),
            name: "未开始节点".into(),
            due_date: "2099-12-31".into(),
            acceptance_items: vec![AcceptItem {
                text: "未达成".into(),
                done: false,
            }],
            ..Default::default()
        });
        let filter = RoadmapFilter {
            status: NodeStatus::Done.label().to_string(),
            ..Default::default()
        };
        let (counts, visible_nodes, visible_tasks) =
            status_counts_excluding_status(&doc.categories[0], &filter);
        // Done 计数 1、Todo 计数 1、其余状态（未评/进行中/已延期）计数为 0 但仍返回 5 项。
        assert_eq!(counts.len(), 5);
        assert_eq!(counts[3], 1, "Done 计数应为 1");
        assert_eq!(counts[1], 1, "Todo 计数应为 1");
        assert_eq!(counts[0], 0, "未评计数为 0 仍返回");
        assert_eq!(visible_nodes, 1, "当前状态筛选 Done 只显示 1 个节点");
        assert_eq!(visible_tasks, 1);
    }

    #[test]
    fn filter_matches_node_is_identical_to_export_filter_apply() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks[0].nodes[0].due_date = "2026-06-15".into();
        doc.categories[1].tasks[0].nodes[0].due_date = "2026-09-10".into();

        let f = RoadmapFilter {
            keyword: "节点".into(),
            due_from: "2026-05".into(),
            due_to: "2026-08".into(),
            category_id: "c1".into(),
            category: "课程建设".into(),
            ..Default::default()
        };

        let mut ui_ids: Vec<String> = Vec::new();
        for cat in &doc.categories {
            for task in &cat.tasks {
                for n in &task.nodes {
                    if node_matches_filter(&f, cat, task, n) {
                        ui_ids.push(n.id.clone());
                    }
                }
            }
        }
        ui_ids.sort();
        let applied = f.apply(&doc);
        let mut export_ids: Vec<String> = applied
            .categories
            .iter()
            .flat_map(|c| c.tasks.iter())
            .flat_map(|t| t.nodes.iter())
            .map(|n| n.id.clone())
            .collect();
        export_ids.sort();
        assert_eq!(ui_ids, export_ids);
        assert_eq!(ui_ids, vec!["n1".to_string()]);

        // 按日精确边界：结束日期 2026-06-14 排除 06-15 的节点，改 06-15 则包含。
        let day_filter = RoadmapFilter {
            due_from: "2026-06-01".into(),
            due_to: "2026-06-14".into(),
            ..Default::default()
        };
        assert_eq!(day_filter.apply(&doc).counts().1, 0);
        let inclusive = RoadmapFilter {
            due_to: "2026-06-15".into(),
            ..day_filter
        };
        assert_eq!(inclusive.apply(&doc).counts().1, 1);
    }

    // ───────────────────── egui_kittest 自包含测试台 ─────────────────────

    struct PlanBench {
        store: Store,
        work_plan: State,
        manuscript_id: i64,
    }

    fn plan_harness_from_doc(doc: RoadmapDoc) -> egui_kittest::Harness<'static, PlanBench> {
        let mut store = Store::open(":memory:").expect("内存工作计划库");
        let ms_id = store
            .import_roadmap(doc)
            .expect("导入测试路线图")
            .manuscript_id;
        let mut harness = crate::test_support::harness_ui_state(
            |ui, bench: &mut PlanBench| {
                crate::work_plan_ui::show_plan_tab(
                    ui,
                    bench.manuscript_id,
                    Some(&mut bench.store),
                    &mut bench.work_plan,
                );
            },
            PlanBench {
                store,
                work_plan: State::default(),
                manuscript_id: ms_id,
            },
        );
        harness.set_size(egui::vec2(1280.0, 900.0));
        harness.run();
        harness
    }

    fn plan_harness() -> egui_kittest::Harness<'static, PlanBench> {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/work-plan/路线图测试样例.xlsx"
        ))
        .expect("路线图样表");
        let imported = crate::work_plan::xlsx::parse_import(&bytes)
            .expect("解析样表")
            .doc;
        let crate::work_plan::ImportedDoc::Roadmap(doc) = imported else {
            panic!("样表应为路线图");
        };
        plan_harness_from_doc(*doc)
    }

    fn find_text_center(shapes: &[egui::epaint::ClippedShape], needle: &str) -> Option<egui::Pos2> {
        fn find_in_shape(
            shape: &egui::epaint::Shape,
            clip: egui::Rect,
            needle: &str,
        ) -> Option<egui::Pos2> {
            match shape {
                egui::epaint::Shape::Text(text) if text.galley.text().contains(needle) => {
                    let rect =
                        egui::Rect::from_min_size(text.pos, text.galley.size()).intersect(clip);
                    (rect.is_positive() && rect.area() > 4.0).then(|| rect.center())
                }
                egui::epaint::Shape::Vec(items) => items
                    .iter()
                    .find_map(|shape| find_in_shape(shape, clip, needle)),
                _ => None,
            }
        }
        shapes
            .iter()
            .find_map(|clipped| find_in_shape(&clipped.shape, clipped.clip_rect, needle))
    }

    fn left_click(harness: &mut egui_kittest::Harness<'_, PlanBench>, pos: egui::Pos2) {
        harness.event(egui::Event::PointerMoved(pos));
        harness.run();
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run();
        }
        harness.run();
    }

    #[test]
    fn grid_checkbox_real_click_toggles_done_saves_and_double_click_never_opens_modal() {
        let mut harness = plan_harness();
        let ms_id = harness.state().manuscript_id;
        let (before_done, item_label) = {
            let store = &harness.state().store;
            let crate::work_plan::PlanDoc::Roadmap(doc) = store.open_plan(ms_id).expect("读取计划")
            else {
                panic!("应为路线图");
            };
            let node0 = &doc.categories[0].tasks[0].nodes[0];
            let items = node0.acceptance_list();
            assert!(!items.is_empty(), "样表首个节点应有检验标准");
            (
                items[0].done,
                format!("检验标准1：{}", items[0].text.trim()),
            )
        };

        let cb_rect = {
            let node = harness.get_by_role_and_label(egui::accesskit::Role::CheckBox, &item_label);
            node.rect()
        };
        left_click(&mut harness, cb_rect.center());

        let after_done = {
            let store = &harness.state().store;
            let crate::work_plan::PlanDoc::Roadmap(doc) = store.open_plan(ms_id).expect("读取计划")
            else {
                panic!("应为路线图");
            };
            doc.categories[0].tasks[0].nodes[0].acceptance_list()[0].done
        };
        assert_ne!(
            after_done, before_done,
            "点击原生 Checkbox 应翻转 done 并落库"
        );
        assert!(
            harness
                .state()
                .work_plan
                .tabs
                .get(&ms_id)
                .and_then(|t| t.modal.as_ref())
                .is_none(),
            "点击勾选框不应打开节点弹窗"
        );
        let version_count = {
            let bench = harness.state_mut();
            let ms = bench.manuscript_id;
            bench.store.versions(ms).expect("版本列表").len()
        };
        assert!(version_count >= 2, "勾选确认应提交一个新版本");

        // 在勾选框中心快速连击两次（一帧内两对按下/抬起 = 双击时序），也不得打开编辑弹窗。
        for _ in 0..2 {
            for pressed in [true, false] {
                harness.event(egui::Event::PointerButton {
                    pos: cb_rect.center(),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        }
        harness.run();
        harness.run();
        assert!(
            harness
                .state()
                .work_plan
                .tabs
                .get(&ms_id)
                .and_then(|t| t.modal.as_ref())
                .is_none(),
            "双击勾选框区域也不能误开编辑弹窗"
        );
    }

    #[test]
    fn gantt_overlap_cluster_popup_opens_second_node_by_index() {
        let mut doc = RoadmapDoc::blank("甘特聚合测试");
        let due = "2099-06-15";
        let nodes = (0..5)
            .map(|i| RoadNode {
                id: format!("ov-{i}"),
                name: format!("同月节点第{}号", i + 1),
                due_date: due.into(),
                acceptance_items: vec![AcceptItem {
                    text: "验收".into(),
                    done: false,
                }],
                ..Default::default()
            })
            .collect();
        doc.categories = vec![RoadCategory {
            id: "c-ov".into(),
            name: "集中攻坚".into(),
            tasks: vec![RoadTask {
                id: "t-ov".into(),
                code: "1".into(),
                subcategory: "专项".into(),
                name: "同月多节点任务".into(),
                nodes,
            }],
        }];
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        if let Some(tab) = harness.state_mut().work_plan.tabs.get_mut(&ms_id) {
            tab.roadmap_view = RoadmapView::Gantt;
            tab.horizon = crate::work_plan_ui::HorizonPreset::Year1;
        }
        harness.run_steps(2);

        // 同一月 5 个节点聚成 1 个聚合徽标。
        let cluster_label = "5 个节点聚合（首项 1）";
        let cluster = harness.get_by_role_and_label(egui::accesskit::Role::Button, cluster_label);
        let pos = cluster.rect().center();
        left_click(&mut harness, pos);
        harness.run();

        assert!(
            harness
                .query_by_label("同月节点第2号 · 2099年6月15日")
                .is_some()
                || find_text_center(harness.output().shapes.as_slice(), "同月节点第2号",).is_some(),
            "点击聚合徽标应弹出完整节点列表"
        );
        // 第 2 项（index=1 对应 editing=Some(1)）。
        let item2 = harness.get_by_role_and_label(egui::accesskit::Role::Button, "聚合项 2");
        item2.click();
        harness.run();

        let modal = harness
            .state()
            .work_plan
            .tabs
            .get(&ms_id)
            .and_then(|t| t.modal.as_ref());
        match modal {
            Some(Modal::Node { editing, node, .. }) => {
                assert_eq!(*editing, Some(1), "第 2 项应打开 node_index=1 的节点");
                assert_eq!(node.id, "ov-1");
            }
            other => panic!("应打开节点编辑弹窗，实际：{:?}", other.is_some()),
        }
    }

    #[test]
    fn node_modal_delete_then_cancel_restores_unsaved_draft() {
        let mut harness = plan_harness();
        let ms_id = harness.state().manuscript_id;
        let orig_node = match harness.state().store.open_plan(ms_id).expect("读取计划") {
            crate::work_plan::PlanDoc::Roadmap(doc) => doc.categories[0].tasks[0].nodes[0].clone(),
            _ => panic!("应为路线图"),
        };
        if let Some(tab) = harness.state_mut().work_plan.tabs.get_mut(&ms_id) {
            tab.modal = Some(Modal::Node {
                category: 0,
                task: 0,
                editing: Some(0),
                node: orig_node.clone(),
            });
        }
        harness.run_steps(2);

        let new_name = format!("{}-未保存的新草稿名", orig_node.name.trim());
        // 在弹窗中找到当前显示原名称的多行输入框并设置新值。
        {
            let fields: Vec<_> = harness
                .query_all_by_role(egui::accesskit::Role::MultilineTextInput)
                .collect();
            let field = fields
                .into_iter()
                .find(|n| n.value().as_deref() == Some(orig_node.name.trim()))
                .or_else(|| {
                    harness
                        .query_all_by_role(egui::accesskit::Role::MultilineTextInput)
                        .next()
                })
                .expect("节点名称输入框应存在");
            field.click();
            field.set_text_value_accesskit(&new_name);
        }
        harness.run_steps(2);

        let draft_now = match harness
            .state()
            .work_plan
            .tabs
            .get(&ms_id)
            .and_then(|t| t.modal.as_ref())
        {
            Some(Modal::Node { node, .. }) => node.name.clone(),
            _ => panic!("编辑弹窗应处于打开状态"),
        };
        assert_eq!(draft_now, new_name, "输入框新值应写入弹窗草稿");

        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "删除这个节点")
            .click();
        harness.run();
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "确认删除",)
                .is_some(),
            "点击删除后应进入确认框"
        );

        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "取消")
            .click();
        harness.run();

        match harness
            .state()
            .work_plan
            .tabs
            .get(&ms_id)
            .and_then(|t| t.modal.as_ref())
        {
            Some(Modal::Node { node, editing, .. }) => {
                assert_eq!(*editing, Some(0));
                assert_eq!(node.name, new_name, "取消删除应完整恢复未保存草稿名称");
            }
            _ => panic!("取消删除后应回到节点编辑弹窗"),
        }
        assert!(
            find_text_center(harness.output().shapes.as_slice(), &new_name).is_some()
                || harness.query_by_value(&new_name).is_some(),
            "恢复后的输入框仍显示草稿名称"
        );
    }

    #[test]
    fn archived_kanban_card_opens_readonly_detail_with_full_name_and_no_save() {
        let mut doc = roadmap_fixture();
        let long_name =
            "这是一条用于验证归档计划只读详情完整显示的超长节点任务名称不能截断也不能提供保存按钮";
        {
            let n = &mut doc.categories[0].tasks[0].nodes[0];
            n.name = long_name.into();
            n.due_date = "2099-01-15".into(); // 未过期 -> 未开始第一列，且在列内按到期日排第一必在预览内
            n.acceptance_items = vec![AcceptItem {
                text: "验收标准".into(),
                done: false,
            }];
            n.sync_acceptance_text();
            n.status = n.effective_status();
        }
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        {
            let bench = harness.state_mut();
            bench.store.archive(ms_id).expect("归档计划");
            bench.work_plan.reload_tabs(&bench.store, None);
            if let Some(tab) = bench.work_plan.tabs.get_mut(&ms_id) {
                tab.roadmap_view = RoadmapView::Kanban;
            }
        }
        harness.run_steps(2);

        let card_pos = find_text_center(harness.output().shapes.as_slice(), "超长节点任务名称")
            .or_else(|| find_text_center(harness.output().shapes.as_slice(), "这是一条用于验证"))
            .expect("看板卡片应显示节点名");
        left_click(&mut harness, card_pos);
        harness.run_steps(2);
        assert!(
            harness
                .state()
                .work_plan
                .tabs
                .get(&ms_id)
                .and_then(|t| t.modal.as_ref())
                .is_none(),
            "归档看板卡片单击不应打开详情弹窗"
        );

        double_click_at(&mut harness, card_pos);
        harness.run_steps(2);

        assert!(
            find_text_center(harness.output().shapes.as_slice(), "查看节点详情").is_some(),
            "归档节点详情弹窗标题应可见"
        );
        assert!(
            find_text_center(harness.output().shapes.as_slice(), long_name).is_some()
                || harness.query_by_label(long_name).is_some(),
            "只读详情必须显示完整长节点名（galley 含全文）"
        );
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "保存")
                .is_none(),
            "只读弹窗不得有保存按钮"
        );
        assert!(harness.query_by_label("保存").is_none());
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "确认删除",)
                .is_none()
        );
        assert!(
            harness
                .query_all_by_role(egui::accesskit::Role::Button)
                .filter(|n| n.accesskit_node().label().as_deref() == Some("关闭"))
                .count()
                >= 1,
            "只读弹窗底部有固定关闭按钮"
        );
    }

    #[test]
    fn modal_height_stays_fixed_with_long_multiline_error_on_short_viewport() {
        for viewport in [egui::vec2(1024.0, 537.6), egui::vec2(760.0, 600.0)] {
            let ctx = egui::Context::default();
            let mut heights = Vec::new();
            for frame in 0..8u32 {
                let error = if frame >= 2 && frame % 2 == 1 {
                    Some(
                        "第一条错误：节点名称或检验标准需要补充完整。\n第二条错误：时间节点格式不正确且起止范围不能倒置。\n第三条错误：保存失败时草稿仍保留且弹窗总高不变。"
                            .to_string(),
                    )
                } else {
                    None
                };
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, viewport)),
                        time: Some(frame as f64 * 0.2),
                        ..Default::default()
                    },
                    |ui| {
                        let ctx = ui.ctx().clone();
                        let (_, _, rect) = crate::work_plan_ui::floating_modal_with_rect(
                            &ctx,
                            egui::Id::unique("road_modal_height_fixed_test"),
                            "编辑节点",
                            720.0,
                            |ui| {
                                let body_h = modal_body_height(&ctx, 512.0);
                                egui::ScrollArea::vertical()
                                    .id_salt("height_test_body")
                                    .max_height(body_h)
                                    .min_scrolled_height(body_h)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        ui.label("节点任务名称");
                                    });
                                modal_buttons(ui, error.as_deref());
                            },
                        );
                        heights.push(rect);
                    },
                );
                output.textures_delta.clear();
            }
            let rects: Vec<egui::Rect> = heights[2..].to_vec();
            for rect in &rects {
                assert!(
                    rect.top() >= -1.0
                        && rect.bottom() <= viewport.y + 1.0
                        && rect.left() >= -1.0
                        && rect.right() <= viewport.x + 1.0,
                    "弹窗外框应完整落在视口 {viewport:?} 内：{rect:?}"
                );
            }
            assert!(
                rects
                    .windows(2)
                    .all(|pair| (pair[0].height() - pair[1].height()).abs() < 0.5),
                "视口 {viewport:?} 下长错误不应改变弹窗总高：{rects:?}"
            );
        }
    }

    #[test]
    fn kanban_five_columns_render_horizontally_in_order_not_stacked() {
        let mut harness = plan_harness();
        harness.state_mut().work_plan.debug_open = Some("road_kanban_none");
        harness.run();
        harness.run();

        fn collect_pos(shape: &egui::epaint::Shape, label: &str, out: &mut Vec<egui::Pos2>) {
            match shape {
                egui::epaint::Shape::Text(t) if t.galley.text() == label => {
                    out.push(t.pos);
                }
                egui::epaint::Shape::Vec(v) => {
                    for item in v {
                        collect_pos(item, label, out);
                    }
                }
                _ => {}
            }
        }
        let shapes = &harness.output().shapes;
        let labels = NodeStatus::ALL.map(|s| s.label());
        let candidates: Vec<Vec<egui::Pos2>> = labels
            .iter()
            .map(|label| {
                let mut v = Vec::new();
                for cs in shapes {
                    collect_pos(&cs.shape, label, &mut v);
                }
                v
            })
            .collect();
        for (label, v) in labels.iter().zip(candidates.iter()) {
            assert!(!v.is_empty(), "看板应绘制列头「{label}」");
        }
        let mut found_row = false;
        'outer: for a in &candidates[0] {
            for b in &candidates[1] {
                if (b.y - a.y).abs() > 2.0 || b.x <= a.x {
                    continue;
                }
                for c in &candidates[2] {
                    if (c.y - a.y).abs() > 2.0 || c.x <= b.x {
                        continue;
                    }
                    for d in &candidates[3] {
                        if (d.y - a.y).abs() > 2.0 || d.x <= c.x {
                            continue;
                        }
                        for e in &candidates[4] {
                            if (e.y - a.y).abs() <= 2.0 && e.x > d.x {
                                found_row = true;
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
        assert!(
            found_row,
            "未评/未开始/进行中/已完成/已延期 5 个列头必须同一行从左到右依次排列：{candidates:?}"
        );
    }

    #[test]
    fn status_colors_distinct_across_all_six_presets() {
        let saved_palette = theme::current();
        let presets = [
            crate::models::ThemeName::MoonWhite,
            crate::models::ThemeName::Mdex,
            crate::models::ThemeName::Smartisan,
            crate::models::ThemeName::Nord,
            crate::models::ThemeName::GruvboxDark,
            crate::models::ThemeName::MdexDark,
        ];
        let statuses = [
            NodeStatus::Todo,
            NodeStatus::Doing,
            NodeStatus::Done,
            NodeStatus::Delayed,
        ];
        for preset in presets {
            theme::set_current(preset);
            for i in 0..statuses.len() {
                for j in (i + 1)..statuses.len() {
                    let a = status_color(statuses[i]).to_array();
                    let b = status_color(statuses[j]).to_array();
                    let dist = ((a[0] as f32 - b[0] as f32).powi(2)
                        + (a[1] as f32 - b[1] as f32).powi(2)
                        + (a[2] as f32 - b[2] as f32).powi(2))
                    .sqrt();
                    assert!(
                        dist >= 40.0,
                        "主题 {preset:?} 状态 {:?} 与 {:?} 颜色距离过近（{dist:.1}）：{:?} vs {:?}",
                        statuses[i],
                        statuses[j],
                        a,
                        b
                    );
                }
            }
        }
        theme::set_theme_palette_for_test(saved_palette);
    }

    fn double_click_at(harness: &mut egui_kittest::Harness<'_, PlanBench>, pos: egui::Pos2) {
        harness.event(egui::Event::PointerMoved(pos));
        harness.run();
        let t0 = harness.ctx.input(|i| i.time) + 2.0;
        harness.input_mut().time = Some(t0);
        harness.input_mut().predicted_dt = 0.05;
        for pressed in [true, false, true, false] {
            harness.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        harness.step();
        harness.input_mut().time = None;
        harness.run_steps(2);
    }

    fn right_click_at(harness: &mut egui_kittest::Harness<'_, PlanBench>, pos: egui::Pos2) {
        harness.event(egui::Event::PointerMoved(pos));
        harness.run();
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run();
        }
        harness.run();
    }

    fn collect_text_rects(
        shapes: &[egui::epaint::ClippedShape],
        needle: &str,
    ) -> Vec<(egui::Rect, bool)> {
        fn walk(
            s: &egui::epaint::Shape,
            clip: egui::Rect,
            needle: &str,
            out: &mut Vec<(egui::Rect, bool)>,
        ) {
            match s {
                egui::epaint::Shape::Text(t) if t.galley.text().contains(needle) => {
                    let r = egui::Rect::from_min_size(t.pos, t.galley.size()).intersect(clip);
                    if r.is_positive() {
                        out.push((r, t.galley.elided));
                    }
                }
                egui::epaint::Shape::Vec(v) => {
                    for item in v {
                        walk(item, clip, needle, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for cs in shapes {
            walk(&cs.shape, cs.clip_rect, needle, &mut out);
        }
        out
    }

    fn has_text(shapes: &[egui::epaint::ClippedShape], needle: &str) -> bool {
        !collect_text_rects(shapes, needle).is_empty()
    }

    fn current_tab_has_modal(harness: &egui_kittest::Harness<'_, PlanBench>) -> bool {
        let ms = harness.state().manuscript_id;
        harness
            .state()
            .work_plan
            .tabs
            .get(&ms)
            .and_then(|t| t.modal.as_ref())
            .is_some()
    }

    fn set_tab_filter_or_view(
        harness: &mut egui_kittest::Harness<'_, PlanBench>,
        f: impl FnOnce(&mut PlanTab),
    ) {
        let ms = harness.state().manuscript_id;
        if let Some(tab) = harness.state_mut().work_plan.tabs.get_mut(&ms) {
            f(tab);
        }
    }

    fn current_tab<'a>(
        harness: &'a egui_kittest::Harness<'_, PlanBench>,
        ms_id: i64,
    ) -> Option<&'a PlanTab> {
        harness.state().work_plan.tabs.get(&ms_id)
    }

    #[test]
    fn strip_index_prefix_and_responsible_multiline_and_due_text_pure() {
        assert_eq!(strip_display_index_prefix("1. 完成材料"), "完成材料");
        assert_eq!(strip_display_index_prefix("  2、提交报告"), "提交报告");
        assert_eq!(strip_display_index_prefix("3、 验收"), "验收");
        assert_eq!(strip_display_index_prefix("12．试点"), "试点");
        assert_eq!(strip_display_index_prefix("1.5 倍增长"), "1.5 倍增长");
        assert_eq!(strip_display_index_prefix("2026 年完成"), "2026 年完成");
        assert_eq!(strip_display_index_prefix("无序号标准"), "无序号标准");

        let mut n = node("nr", "责任测试");
        n.responsible = vec![
            Responsible {
                unit: "教务处（课程建设与教学评价改革专项工作办公室）".into(),
                owner: "周明（课程建设负责人）".into(),
            },
            Responsible {
                unit: "教研中心".into(),
                owner: "林悦（课程开发专员）".into(),
            },
            Responsible {
                unit: String::new(),
                owner: String::new(),
            },
        ];
        let text = responsible_text(&n);
        assert_eq!(
            text, "教务处（周　明）\n教研中心（林　悦）",
            "每个责任对一行「单位（姓名）」：单位取短单位名，括号里只写姓名并按两字加全角空格，不显示职务括注"
        );
        assert!(
            !text.contains([';', '；']),
            "多个责任对逐行排列，不用分号拼接：{text:?}"
        );
        assert!(
            !text.contains("课程建设负责人") && !text.contains("课程开发专员"),
            "职务括注只留在存储里，不进入明细网格：{text:?}"
        );
        let multi = RoadNode {
            responsible: vec![
                Responsible {
                    unit: "科研处".into(),
                    owner: "张三、李四".into(),
                },
                Responsible {
                    unit: "办公室".into(),
                    owner: "王敏华".into(),
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            responsible_text(&multi),
            "科研处（张　三、李　四）\n办公室（王敏华）",
            "多人姓名在同一行内按分隔符展开，三字及以上姓名不加空格；多个责任对逐行"
        );
        let half_empty = RoadNode {
            responsible: vec![
                Responsible {
                    unit: String::new(),
                    owner: "张三".into(),
                },
                Responsible {
                    unit: "教务处".into(),
                    owner: String::new(),
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            responsible_text(&half_empty),
            "张　三\n教务处",
            "仅姓名或仅单位时只写对应一侧"
        );
        assert!(ROAD_COLS[7].center, "责任列水平居中");
        assert_eq!(short_unit_name("教务处(职责描述)"), "教务处");

        assert_eq!(
            grid_due_text("2026-12-31", DateGranularity::Day),
            "2026-12-31"
        );
        assert_eq!(ROAD_MIN_COLS[4], 104.0);
        assert!(grid_due_text("2026-12-31", DateGranularity::Month).contains("2026"));
    }

    #[test]
    fn half_typed_date_buffer_pure_rules() {
        let base = RoadmapFilter {
            due_from: "2026-03-01".into(),
            due_to: "2026-09-30".into(),
            ..Default::default()
        };
        let (eff, buffered, cache) = resolve_effective_filter(&base, None);
        assert!(!buffered && eff == base);
        assert_eq!(cache, Some(("2026-03-01".into(), "2026-09-30".into())));

        let mut half = base.clone();
        half.due_from = "2026-".into();
        half.keyword = "课".into();
        let (eff2, buffered2, _) = resolve_effective_filter(&half, cache.as_ref());
        assert!(buffered2, "半截日期应进入缓冲提示");
        assert_eq!(eff2.due_from, "2026-03-01");
        assert_eq!(eff2.due_to, "2026-09-30");
        assert_eq!(eff2.keyword, "课", "非日期筛选不受日期缓冲影响");

        let (eff_none, buffered_none, _) = resolve_effective_filter(&half, None);
        assert!(buffered_none && eff_none.due_from.is_empty() && eff_none.due_to.is_empty());

        half.due_from.clear();
        let (eff_clear, buffered_clear, _) = resolve_effective_filter(&half, cache.as_ref());
        assert!(!buffered_clear && eff_clear.due_from.is_empty());
    }

    #[test]
    fn all_and_specific_category_tab_grid_ids_equal_export_filter_ids() {
        let mut doc = roadmap_fixture();
        doc.categories[1].tasks[0].code = "1".into();
        let filter = RoadmapFilter {
            keyword: "节点".into(),
            ..Default::default()
        };
        for cat_tab in [ALL_CATEGORIES_TAB, 1usize, 2usize] {
            let active_cat = active_category_index(cat_tab, doc.categories.len());
            let groups = grid_visible_groups(&doc, &filter, active_cat);
            let mut grid_ids: Vec<String> = groups
                .iter()
                .flat_map(|(_, _, nodes)| nodes.iter().map(|(_, _, n)| n.id.clone()))
                .collect();
            grid_ids.sort();

            let ef = build_roadmap_export_filter(&filter, &doc, RoadmapView::Grid, active_cat);
            let applied = ef.apply(&doc);
            let mut export_ids: Vec<String> = applied
                .categories
                .iter()
                .flat_map(|c| c.tasks.iter())
                .flat_map(|t| t.nodes.iter())
                .map(|n| n.id.clone())
                .collect();
            export_ids.sort();

            let mut matched_ids: Vec<String> = Vec::new();
            for cat in &doc.categories {
                for task in &cat.tasks {
                    for n in &task.nodes {
                        if ef.matches_node(cat, task, n) {
                            matched_ids.push(n.id.clone());
                        }
                    }
                }
            }
            matched_ids.sort();
            assert_eq!(
                grid_ids, export_ids,
                "cat_tab={cat_tab} Grid 可见集须等于导出 apply 集"
            );
            assert_eq!(
                grid_ids, matched_ids,
                "cat_tab={cat_tab} matches_node 须一致"
            );
        }

        assert_eq!(active_category_index(0, 2), None);
        assert_eq!(active_category_index(1, 2), Some(0));
        assert_eq!(active_category_index(2, 2), Some(1));
        assert_eq!(category_tab_for_real(0), 1);
    }

    #[test]
    fn default_node_parent_prefers_selected_task_then_active_category() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks.push(RoadTask {
            id: "t-second".into(),
            code: "9".into(),
            name: "第二任务".into(),
            ..Default::default()
        });
        assert_eq!(
            default_node_parent(&doc, 2, "", Some("t-second")),
            Some((0, 1)),
            "选中重点任务优先作为新建节点默认父任务"
        );
        assert_eq!(
            default_node_parent(&doc, 2, "", Some("n3")),
            Some((1, 0)),
            "选中节点时定位其所在任务"
        );
        assert_eq!(
            default_node_parent(&doc, 2, "", None),
            Some((1, 0)),
            "未选任务时按具体类别页签首任务"
        );
        assert_eq!(
            default_node_parent(&doc, ALL_CATEGORIES_TAB, "", None),
            Some((0, 0)),
            "全部页签未选任务时退回首类别首任务"
        );
        let mut empty_cat_doc = doc.clone();
        empty_cat_doc.categories[0].tasks.clear();
        assert_eq!(
            default_node_parent(&empty_cat_doc, 1, "", None),
            Some((1, 0)),
            "首选类别无任务时回退到有任务的类别"
        );
    }

    #[test]
    fn half_typed_date_ui_keeps_nodes_valid_filters_clear_restores_and_export_guarded() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks[0].nodes[0].due_date = "2026-06-15".into();
        doc.categories[1].tasks[0].nodes[0].due_date = "2026-09-10".into();
        doc.categories[1].tasks[0].nodes[1].due_date = "2026-10-20".into();
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;

        set_tab_filter_or_view(&mut harness, |tab| {
            tab.filter.due_from = "2026-06-01".into();
        });
        harness.run_steps(2);

        let visible_count = |h: &egui_kittest::Harness<'_, PlanBench>| {
            let tab = current_tab(h, ms_id).unwrap();
            let LoadedDoc::Roadmap(doc) = &tab.doc else {
                return 0usize;
            };
            let last_valid = h.ctx.data(|d| {
                d.get_temp::<(String, String)>(egui::Id::unique((
                    "road_last_valid_due_range",
                    ms_id,
                )))
            });
            let (eff, _, _) = resolve_effective_filter(&tab.filter, last_valid.as_ref());
            grid_visible_groups(doc, &eff, active_category_filter(tab))
                .iter()
                .map(|(_, _, nodes)| nodes.len())
                .sum::<usize>()
        };
        assert_eq!(visible_count(&harness), 3);

        let due_from_input = harness
            .query_all_by_role(egui::accesskit::Role::TextInput)
            .find(|n| n.value().as_deref() == Some("2026-06-01"))
            .expect("找到开始日期输入框");
        due_from_input.set_text_value_accesskit("2026-");
        harness.run_steps(3);

        {
            let tab = current_tab(&harness, ms_id).unwrap();
            assert_eq!(tab.filter.due_from, "2026-", "半截文本应已写入筛选草稿");
            assert!(tab.filter.validation_error().is_some());
        }
        assert_eq!(
            visible_count(&harness),
            3,
            "输入半截 2026- 不得把屏幕可见节点数掉到 0"
        );
        assert!(
            has_text(
                &harness.output().shapes,
                "日期输入未完成，暂按原日期范围筛选"
            ),
            "半截日期期间应显示 warn 缓冲提示"
        );

        harness.state_mut().work_plan.action = None;
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "导出")
            .click();
        harness.run_steps(2);
        assert!(
            harness.state().work_plan.action.is_none(),
            "半截非法日期不得发出导出动作"
        );

        let due_from_input = harness
            .query_all_by_role(egui::accesskit::Role::TextInput)
            .find(|n| n.value().as_deref() == Some("2026-"))
            .expect("找到仍含半截日期的输入框");
        due_from_input.set_text_value_accesskit("2026-07-01");
        harness.run_steps(3);
        assert_eq!(visible_count(&harness), 2, "完整合法日期应立即生效筛选");
        assert!(!has_text(
            &harness.output().shapes,
            "日期输入未完成，暂按原日期范围筛选"
        ));

        let due_from_input = harness
            .query_all_by_role(egui::accesskit::Role::TextInput)
            .find(|n| n.value().as_deref() == Some("2026-07-01"))
            .expect("找到合法日期输入框");
        due_from_input.set_text_value_accesskit("");
        harness.run_steps(3);
        assert_eq!(visible_count(&harness), 3, "清空日期应立即恢复全部节点");
    }

    #[test]
    fn keyword_focus_and_date_granularity_visibility_and_narrow_topbar() {
        let mut harness = plan_harness_from_doc(roadmap_fixture());
        let ms_id = harness.state().manuscript_id;
        harness.state_mut().work_plan.filter_focus_requested = true;
        harness.run_steps(2);
        assert!(
            !harness.state().work_plan.filter_focus_requested,
            "关键词框应消费 filter_focus_requested"
        );
        assert!(
            harness.ctx.memory(|m| m.focused()).is_some(),
            "Ctrl+F 后关键词框获得焦点"
        );
        harness
            .input_mut()
            .events
            .push(egui::Event::Text("节点".to_string()));
        harness.run_steps(2);
        assert_eq!(
            current_tab(&harness, ms_id).unwrap().filter.keyword,
            "节点",
            "聚焦后直接键入文本进入关键词筛选"
        );

        for (view, expect_date_show) in [
            (RoadmapView::Grid, true),
            (RoadmapView::Kanban, true),
            (RoadmapView::Gantt, false),
            (RoadmapView::Matrix, false),
        ] {
            set_tab_filter_or_view(&mut harness, |tab| tab.roadmap_view = view);
            harness.run_steps(3);
            assert_eq!(
                has_text(&harness.output().shapes, "日期显示"),
                expect_date_show,
                "视图 {view:?} 日期显示下拉显隐不符合约定"
            );
        }

        set_tab_filter_or_view(&mut harness, |tab| {
            tab.roadmap_view = RoadmapView::Grid;
            tab.filter = RoadmapFilter::default();
        });
        for width in [760.0, 840.0] {
            harness.set_size(egui::vec2(width, 900.0));
            harness.run_steps(3);
            let mut rects = Vec::new();
            for label in [
                "新建",
                "导出",
                "明细网格",
                "战略全景",
                "责任矩阵",
                "推进看板",
            ] {
                let found = collect_text_rects(&harness.output().shapes, label);
                assert!(!found.is_empty(), "宽 {width} 工具条应显示「{label}」");
                rects.push(found[0].0);
            }
            for (i, a) in rects.iter().enumerate() {
                for b in &rects[i + 1..] {
                    assert!(
                        !a.intersects(*b),
                        "宽 {width} 工具条文字重叠：{a:?} vs {b:?}"
                    );
                }
            }
            let min_y = rects
                .iter()
                .map(|r| r.center().y)
                .fold(f32::INFINITY, f32::min);
            let max_y = rects
                .iter()
                .map(|r| r.center().y)
                .fold(f32::NEG_INFINITY, f32::max);
            assert!(
                max_y - min_y <= 40.0,
                "宽 {width} 工具条不应折成 3 行以上（纵向跨度 {:.1}）：{rects:?}",
                max_y - min_y
            );
        }
    }

    #[test]
    fn grid_all_categories_cross_category_tab_switch_and_day_date_compact_acceptance() {
        let mut doc = roadmap_fixture();
        doc.categories[1].tasks[0].code = "1".into();
        doc.categories[0].tasks[0].nodes[0].due_date = "2026-12-31".into();
        doc.categories[0].tasks[0].nodes[0].acceptance_items = (0..6)
            .map(|i| AcceptItem {
                text: format!("{}、完成验收细则第{}条", i + 1, i + 1),
                done: i < 2,
            })
            .collect();
        doc.categories[0].tasks[0].nodes[0].sync_acceptance_text();
        doc.categories[0].tasks[0].nodes[0].status = NodeStatus::Doing;
        let raw_first_item = doc.categories[0].tasks[0].nodes[0].acceptance_items[0]
            .text
            .clone();

        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        harness.set_size(egui::vec2(780.0, 900.0));
        harness.run_steps(3);

        assert_eq!(
            current_tab(&harness, ms_id).unwrap().category_tab,
            ALL_CATEGORIES_TAB,
            "默认页签即全部类别（编码 0）"
        );
        assert!(
            has_text(&harness.output().shapes, "课程建设（")
                && has_text(&harness.output().shapes, "队伍发展（"),
            "全部页签 Grid 应显示跨类别分组带"
        );
        assert!(
            has_text(&harness.output().shapes, "节点二"),
            "全部页签 Grid 应同时显示其它类别节点"
        );

        let date_rects = collect_text_rects(&harness.output().shapes, "2026-12-31");
        assert!(!date_rects.is_empty(), "应绘制按日 YYYY-MM-DD 日期文本");
        for (r, elided) in &date_rects {
            assert!(!elided, "日期格不得带省略号截断：{r:?}");
            assert!(
                r.width() + 16.0 <= 110.0,
                "日期 galley 宽应在 104px 列宽内：{r:?}"
            );
        }
        assert!(
            has_text(&harness.output().shapes, "…共 6 条（悬停看全部）"),
            "单行模式超过 2 条检验标准应显示汇总行"
        );
        assert!(
            !has_text(&harness.output().shapes, "完成验收细则第4条"),
            "单行紧凑模式不应画出第 4 条及以后条目正文"
        );
        assert!(
            has_text(&harness.output().shapes, "完成验收细则第1条"),
            "第 1 条应剥掉手写前缀后显示"
        );

        let n1_row = harness.get_by_role_and_label(egui::accesskit::Role::Button, "节点 节点一");
        assert!(
            n1_row.rect().height() <= COMPACT_ACCEPT_MAX_H + 0.5,
            "单行 6 条验收节点行高应封顶 ≤96px，实测 {}",
            n1_row.rect().height()
        );

        let cb_rect = harness
            .get_by_role_and_label(
                egui::accesskit::Role::CheckBox,
                &format!("检验标准1：{raw_first_item}"),
            )
            .rect();
        let stripped_rects = collect_text_rects(&harness.output().shapes, "完成验收细则第1条");
        let stripped_text_x = stripped_rects
            .iter()
            .map(|(r, _)| r.left())
            .min_by(|a, b| a.total_cmp(b))
            .unwrap();
        let cb_text_gap = stripped_text_x - cb_rect.right();
        assert!(
            (2.0..=12.0).contains(&cb_text_gap),
            "复选框右缘到文本起点间距应约 6px（2..12），实测 {cb_text_gap:.1}"
        );

        {
            let tab = current_tab(&harness, ms_id).unwrap();
            let LoadedDoc::Roadmap(doc) = &tab.doc else {
                panic!("应为路线图")
            };
            assert_eq!(
                doc.categories[0].tasks[0].nodes[0].acceptance_items[0].text, raw_first_item,
                "剥序号仅用于显示，存储原文保持不变"
            );
        }

        harness
            .get_by_role_and_label(egui::accesskit::Role::Tab, "队伍发展")
            .click();
        harness.run_steps(3);
        assert_eq!(
            current_tab(&harness, ms_id).unwrap().category_tab,
            category_tab_for_real(1),
            "点击第 2 个类别页签编码必须为 ci+1"
        );
        assert!(
            has_text(&harness.output().shapes, "节点二")
                && !has_text(&harness.output().shapes, "节点一"),
            "具体类别页签只显示该类别节点"
        );
        harness.key_press(egui::Key::ArrowLeft);
        harness.run_steps(3);
        assert_eq!(
            current_tab(&harness, ms_id).unwrap().category_tab,
            1,
            "焦点页签按左方向键回到编码 1（第 1 个类别）"
        );
    }

    fn collect_exact_galleys(
        shapes: &[egui::epaint::ClippedShape],
        exact: &str,
    ) -> Vec<egui::Rect> {
        fn walk(s: &egui::epaint::Shape, clip: egui::Rect, exact: &str, out: &mut Vec<egui::Rect>) {
            match s {
                egui::epaint::Shape::Text(t) if t.galley.text() == exact => {
                    let r = egui::Rect::from_min_size(t.pos, t.galley.size()).intersect(clip);
                    if r.is_positive() {
                        out.push(r);
                    }
                }
                egui::epaint::Shape::Vec(v) => {
                    for item in v {
                        walk(item, clip, exact, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for cs in shapes {
            walk(&cs.shape, cs.clip_rect, exact, &mut out);
        }
        out
    }

    fn open_store_roadmap(harness: &egui_kittest::Harness<'_, PlanBench>) -> RoadmapDoc {
        let ms = harness.state().manuscript_id;
        match harness.state().store.open_plan(ms).expect("读取计划") {
            crate::work_plan::PlanDoc::Roadmap(doc) => doc,
            _ => panic!("应为路线图"),
        }
    }

    fn find_node_in_doc<'a>(doc: &'a RoadmapDoc, id: &str) -> Option<&'a RoadNode> {
        doc.categories
            .iter()
            .flat_map(|c| c.tasks.iter())
            .flat_map(|t| t.nodes.iter())
            .find(|n| n.id == id)
    }

    fn assert_rects_pairwise_disjoint(rects: &[egui::Rect], label: &str) {
        for (i, a) in rects.iter().enumerate() {
            assert!(
                a.width() > 4.0 && a.height() > 4.0,
                "{label} 存在退化/0px 矩形：{a:?}"
            );
            for b in &rects[i + 1..] {
                assert!(!a.intersects(*b), "{label} 矩形重叠：{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn node_modal_acceptance_rows_nonoverlap_two_sizes_initial_focus_and_hints() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks[0].nodes[0].acceptance_items = (0..4)
            .map(|i| AcceptItem {
                text: format!("检验标准条目第{}条", i + 1),
                done: false,
            })
            .collect();
        doc.categories[0].tasks[0].nodes[0].responsible = vec![Responsible {
            unit: "教务处".into(),
            owner: "周明".into(),
        }];
        let orig = doc.categories[0].tasks[0].nodes[0].clone();
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;

        for size in [egui::vec2(1280.0, 900.0), egui::vec2(760.0, 600.0)] {
            set_tab_filter_or_view(&mut harness, |tab| tab.modal = None);
            harness.run_steps(2);
            harness.set_size(size);
            set_tab_filter_or_view(&mut harness, |tab| {
                tab.modal = Some(Modal::Node {
                    category: 0,
                    task: 0,
                    editing: Some(0),
                    node: orig.clone(),
                });
                tab.modal_error = None;
            });
            harness.run_steps(4);

            let rects = harness
                .ctx
                .data(|d| {
                    d.get_temp::<Vec<egui::Rect>>(egui::Id::unique((
                        "road_test_node_accept_rects",
                        ms_id,
                    )))
                })
                .expect("节点弹窗记录验收行矩形");
            assert!(rects.len() >= 4, "{size:?} 验收行控件应已渲染");
            assert_rects_pairwise_disjoint(&rects, "验收行槽位");

            let btn_rect = harness
                .get_by_role_and_label(egui::accesskit::Role::Button, "添加检验标准")
                .rect();
            for r in &rects {
                if (r.min.x - btn_rect.min.x).abs() < 0.1 && (r.min.y - btn_rect.min.y).abs() < 0.1
                {
                    continue;
                }
                assert!(
                    !r.intersects(btn_rect),
                    "{size:?} 添加检验标准按钮与验收槽位重叠：{btn_rect:?} vs {r:?}"
                );
            }
            assert!(
                btn_rect.right() <= size.x + 1.0 && btn_rect.left() >= -1.0,
                "{size:?} 添加检验标准按钮应在视口宽度内：{btn_rect:?}"
            );

            assert_eq!(
                harness.ctx.memory(|m| m.focused()),
                Some(modal_name_text_id(ms_id, "node")),
                "{size:?} 节点弹窗首次打开应聚焦节点任务名称框"
            );

            let cb =
                harness.get_by_role_and_label(egui::accesskit::Role::CheckBox, "节点检验标准1达成");
            cb.click();
            harness.run_steps(3);
            assert_ne!(
                harness.ctx.memory(|m| m.focused()),
                Some(modal_name_text_id(ms_id, "node")),
                "{size:?} 用户点击复选框后名称框不得抢回焦点"
            );
            assert!(
                has_text(
                    &harness.output().shapes,
                    "检验标准（可留空；勾选表示已达成，状态自动推导）"
                ),
                "应显示更正后的检验标准提示文案"
            );
            assert!(
                harness
                    .query_by_label("责任单位 / 责任人（一一对应，填报顺序首位为主责）")
                    .is_some(),
                "应显示顶部一次性的责任人说明"
            );

            let add_btn =
                harness.get_by_role_and_label(egui::accesskit::Role::Button, "添加检验标准");
            add_btn.scroll_to_me();
            harness.run_steps(3);
            harness
                .get_by_role_and_label(egui::accesskit::Role::Button, "添加检验标准")
                .click();
            harness.run_steps(4);
            let after_rects = harness
                .ctx
                .data(|d| {
                    d.get_temp::<Vec<egui::Rect>>(egui::Id::unique((
                        "road_test_node_accept_rects",
                        ms_id,
                    )))
                })
                .unwrap();
            assert_rects_pairwise_disjoint(&after_rects, "新增条目后验收行槽位");
        }
    }

    #[test]
    fn category_and_task_modal_focus_enter_save_and_delete_enabled_when_name_empty() {
        let mut harness = plan_harness_from_doc(roadmap_fixture());
        let ms_id = harness.state().manuscript_id;

        set_tab_filter_or_view(&mut harness, |tab| {
            tab.modal = Some(Modal::Category {
                editing: None,
                name: "Enter新建类别".into(),
            });
        });
        harness.run_steps(3);
        assert_eq!(
            harness.ctx.memory(|m| m.focused()),
            Some(modal_name_text_id(ms_id, "category")),
            "类别弹窗首帧聚焦类别名称框"
        );
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(
            !current_tab_has_modal(&harness),
            "类别名有效时普通 Enter 直接保存关闭"
        );
        {
            let tab = current_tab(&harness, ms_id).unwrap();
            let LoadedDoc::Roadmap(doc) = &tab.doc else {
                panic!("路线图")
            };
            let ci = doc
                .categories
                .iter()
                .position(|c| c.name == "Enter新建类别")
                .expect("新类别已入库");
            assert_eq!(tab.category_tab, category_tab_for_real(ci));
        }

        set_tab_filter_or_view(&mut harness, |tab| {
            tab.modal = Some(Modal::RoadTask {
                category: 0,
                editing: None,
                code: "88".into(),
                subcategory: "子类".into(),
                name: "Enter重点任务".into(),
            });
        });
        harness.run_steps(3);
        assert_eq!(
            harness.ctx.memory(|m| m.focused()),
            Some(modal_name_text_id(ms_id, "task")),
            "重点任务弹窗首帧聚焦重点任务名称框"
        );
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(
            !current_tab_has_modal(&harness),
            "重点任务有效时普通 Enter 保存关闭"
        );
        {
            let tab = current_tab(&harness, ms_id).unwrap();
            let LoadedDoc::Roadmap(doc) = &tab.doc else {
                panic!("路线图")
            };
            assert!(
                doc.categories[0]
                    .tasks
                    .iter()
                    .any(|t| t.name == "Enter重点任务"),
                "重点任务已入库"
            );
            assert_eq!(tab.category_tab, 1);
        }

        set_tab_filter_or_view(&mut harness, |tab| {
            tab.modal = Some(Modal::Category {
                editing: Some(0),
                name: String::new(),
            });
        });
        harness.run_steps(3);
        harness
            .get_by_role_and_label(
                egui::accesskit::Role::Button,
                "删除这个类别（连同其下任务与节点）",
            )
            .click();
        harness.run_steps(3);
        assert!(
            matches!(
                current_tab(&harness, ms_id).unwrap().modal,
                Some(Modal::ConfirmDelete { .. })
            ),
            "空草稿名称不得禁用删除按钮"
        );
    }

    #[test]
    fn gantt_left_row_select_vs_double_click_marker_click_and_labels_nonoverlap() {
        let mut doc = RoadmapDoc::blank("甘特交互测试");
        let mk_node = |id: &str, name: &str, due: &str| RoadNode {
            id: id.into(),
            name: name.into(),
            due_date: due.into(),
            acceptance_items: vec![AcceptItem {
                text: "验收".into(),
                done: false,
            }],
            ..Default::default()
        };
        doc.categories = vec![RoadCategory {
            id: "c-g".into(),
            name: "甘特类别".into(),
            tasks: vec![
                RoadTask {
                    id: "t-g0".into(),
                    code: "1".into(),
                    name: "唯一节点任务".into(),
                    nodes: vec![mk_node("gn0", "六月调研里程碑", "2026-06-15")],
                    ..Default::default()
                },
                RoadTask {
                    id: "t-g1".into(),
                    code: "2".into(),
                    name: "多节点排期任务".into(),
                    nodes: vec![
                        mk_node("gn1", "三月启动节点", "2026-03-10"),
                        mk_node("gn2", "七月推进节点", "2026-07-15"),
                        mk_node("gn3", "十月验收节点", "2026-10-20"),
                    ],
                    ..Default::default()
                },
            ],
        }];
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        set_tab_filter_or_view(&mut harness, |tab| {
            tab.roadmap_view = RoadmapView::Gantt;
            tab.horizon = crate::work_plan_ui::HorizonPreset::Auto;
            tab.granularity = TimelineGranularity::Auto;
        });
        harness.set_size(egui::vec2(1280.0, 900.0));
        harness.run_steps(3);

        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "日")
            .click();
        harness.run_steps(2);
        assert_eq!(
            current_tab(&harness, ms_id).unwrap().granularity,
            TimelineGranularity::Day
        );
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "1 年")
            .click();
        harness.run_steps(2);
        assert_eq!(
            current_tab(&harness, ms_id).unwrap().horizon,
            crate::work_plan_ui::HorizonPreset::Year1
        );
        assert_eq!(
            current_tab(&harness, ms_id).unwrap().granularity,
            TimelineGranularity::Auto,
            "点击 1 年固定视野必须将 Day 刻度复位为 Auto"
        );

        let (_, _, _, _, label_rows) = harness
            .ctx
            .data(|d| {
                d.get_temp::<(
                    egui::Id,
                    egui::Rect,
                    f32,
                    f32,
                    Vec<(egui::Rect, Vec<egui::Rect>)>,
                )>(egui::Id::unique(("road_test_gantt_debug", ms_id)))
            })
            .expect("甘特测试几何已记录");
        assert!(!label_rows.is_empty(), "应有关键任务行绘制标签");
        for (row_rect, labels) in &label_rows {
            assert!(!labels.is_empty(), "任务行标签默认开启应有标签");
            for (i, lr) in labels.iter().enumerate() {
                assert!(
                    row_rect.left() - 0.5 <= lr.left()
                        && lr.right() <= row_rect.right() + 0.5
                        && row_rect.top() <= lr.top() + 0.5
                        && lr.bottom() <= row_rect.bottom() - 5.0,
                    "标签 {lr:?} 必须在任务行 {row_rect:?} 内且离底分隔线 ≥5px"
                );
                let cy = row_rect.center().y;
                assert!(
                    lr.bottom() <= cy - 8.0 || lr.top() >= cy + 8.0,
                    "标签不得压菱形中心线：{lr:?} vs cy={cy}"
                );
                for other in &labels[i + 1..] {
                    assert!(!lr.intersects(*other), "甘特标签重叠：{lr:?} vs {other:?}");
                }
            }
        }

        let task_row =
            harness.get_by_role_and_label(egui::accesskit::Role::Button, "甘特任务 多节点排期任务");
        let row_rect = task_row.rect();
        let click_pt = egui::pos2(row_rect.left() + 40.0, row_rect.top() + 14.0);
        left_click(&mut harness, click_pt);
        harness.run_steps(2);
        assert!(
            !current_tab_has_modal(&harness),
            "甘特左任务行单击不得打开节点弹窗"
        );
        assert_eq!(
            current_tab(&harness, ms_id)
                .unwrap()
                .selected_task
                .as_deref(),
            Some("t-g1"),
            "甘特左任务行单击应写入 selected_task"
        );

        double_click_at(&mut harness, click_pt);
        harness.run_steps(2);
        assert!(
            matches!(
                current_tab(&harness, ms_id).unwrap().modal,
                Some(Modal::RoadTask { category: 0, editing: Some(1), ref name, .. }) if name == "多节点排期任务"
            ),
            "甘特左任务行双击应打开 RoadTask 编辑弹窗"
        );

        set_tab_filter_or_view(&mut harness, |tab| tab.modal = None);
        harness.run_steps(2);

        let marker_pos = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 1.1 六月调研里程碑")
            .rect()
            .center();
        left_click(&mut harness, marker_pos);
        harness.run_steps(3);
        assert!(
            matches!(
                current_tab(&harness, ms_id).unwrap().modal,
                Some(Modal::Node { ref node, editing: Some(0), .. }) if node.id == "gn0"
            ),
            "单击甘特菱形 marker 应打开对应节点编辑弹窗"
        );
    }

    #[test]
    fn frozen_left_column_wheel_scrolls_gantt_and_matrix() {
        let mut doc = RoadmapDoc::blank("冻结滚轮测试");
        let tasks: Vec<RoadTask> = (0..12)
            .map(|i| RoadTask {
                id: format!("tw-{i}"),
                code: format!("{}", i + 1),
                name: format!("滚动测试任务{i}"),
                nodes: vec![RoadNode {
                    id: format!("nw-{i}"),
                    name: format!("滚动节点{i}"),
                    due_date: "2026-06-15".into(),
                    acceptance_items: vec![AcceptItem {
                        text: "验收".into(),
                        done: false,
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            })
            .collect();
        doc.categories = vec![RoadCategory {
            id: "cw".into(),
            name: "滚轮类别".into(),
            tasks,
        }];
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        harness.set_size(egui::vec2(1100.0, 680.0));
        set_tab_filter_or_view(&mut harness, |tab| {
            tab.roadmap_view = RoadmapView::Gantt;
            tab.horizon = crate::work_plan_ui::HorizonPreset::Year1;
            tab.granularity = TimelineGranularity::Auto;
        });
        harness.run_steps(3);

        let (gantt_scroll_id, inner_rect, task_w, off_before, _) = harness
            .ctx
            .data(|d| {
                d.get_temp::<(
                    egui::Id,
                    egui::Rect,
                    f32,
                    f32,
                    Vec<(egui::Rect, Vec<egui::Rect>)>,
                )>(egui::Id::unique(("road_test_gantt_debug", ms_id)))
            })
            .unwrap();
        let pt = egui::pos2(
            inner_rect.left() + task_w * 0.5,
            (inner_rect.top() + 52.0 + 90.0).min(inner_rect.bottom() - 20.0),
        );
        harness.event(egui::Event::PointerMoved(pt));
        harness.run_steps(2);
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            delta: egui::vec2(0.0, -320.0),
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(8);
        let off_after = egui::containers::scroll_area::State::load(&harness.ctx, gantt_scroll_id)
            .map(|s| s.clamped_offset().y)
            .unwrap_or(0.0);
        assert!(
            off_after > off_before + 20.0,
            "鼠标悬停在甘特冻结左列上滚轮也必须滚动主表体：before={off_before}, after={off_after}"
        );

        let mut mdoc = RoadmapDoc::blank("矩阵滚轮测试");
        let nodes: Vec<RoadNode> = (0..25)
            .map(|i| RoadNode {
                id: format!("mn-{i}"),
                name: format!("矩阵节点{i}"),
                due_date: "2026-06-15".into(),
                responsible: vec![Responsible {
                    unit: "单位".into(),
                    owner: format!("责任人{i:02}"),
                }],
                acceptance_items: vec![AcceptItem {
                    text: "验收".into(),
                    done: false,
                }],
                ..Default::default()
            })
            .collect();
        mdoc.categories = vec![RoadCategory {
            id: "cm".into(),
            name: "矩阵类".into(),
            tasks: vec![RoadTask {
                id: "tm".into(),
                code: "1".into(),
                name: "矩阵任务".into(),
                nodes,
                ..Default::default()
            }],
        }];
        let mut mh = plan_harness_from_doc(mdoc);
        let mms = mh.state().manuscript_id;
        mh.set_size(egui::vec2(900.0, 680.0));
        set_tab_filter_or_view(&mut mh, |tab| {
            tab.roadmap_view = RoadmapView::Matrix;
            tab.horizon = crate::work_plan_ui::HorizonPreset::Year1;
            tab.granularity = TimelineGranularity::Auto;
        });
        mh.run_steps(3);

        let (_, _, _, _, matrix_scroll_id, minner, mowner_w) =
            mh.ctx
                .data(|d| {
                    d.get_temp::<(f32, f32, f32, f32, egui::Id, egui::Rect, f32)>(egui::Id::unique(
                        ("road_test_matrix_geometry", mms),
                    ))
                })
                .unwrap();
        let mpt = egui::pos2(
            minner.left() + mowner_w * 0.5,
            (minner.top() + 50.0 + 70.0).min(minner.bottom() - 20.0),
        );
        let m_off_before = egui::containers::scroll_area::State::load(&mh.ctx, matrix_scroll_id)
            .map(|s| s.clamped_offset().y)
            .unwrap_or(0.0);
        mh.event(egui::Event::PointerMoved(mpt));
        mh.run_steps(2);
        mh.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            delta: egui::vec2(0.0, -300.0),
            modifiers: egui::Modifiers::NONE,
        });
        mh.run_steps(8);
        let m_off_after = egui::containers::scroll_area::State::load(&mh.ctx, matrix_scroll_id)
            .map(|s| s.clamped_offset().y)
            .unwrap_or(0.0);
        assert!(
            m_off_after > m_off_before + 20.0,
            "鼠标悬停在矩阵冻结左列上滚轮也必须滚动矩阵表体：before={m_off_before}, after={m_off_after}"
        );
    }

    #[test]
    fn matrix_wide_1y_no_spurious_hscroll_double_click_context_menu_and_narrow_esc() {
        let doc = RoadmapDoc {
            categories: vec![RoadCategory {
                id: "cmx".into(),
                name: "矩阵类别".into(),
                tasks: vec![RoadTask {
                    id: "tmx".into(),
                    code: "1".into(),
                    name: "矩阵任务".into(),
                    nodes: vec![
                        RoadNode {
                            id: "mx1".into(),
                            name: "矩阵独苗甲".into(),
                            due_date: "2026-03-10".into(),
                            responsible: vec![Responsible {
                                unit: "单位".into(),
                                owner: "赵甲".into(),
                            }],
                            ..Default::default()
                        },
                        RoadNode {
                            id: "mx2".into(),
                            name: "矩阵独苗乙".into(),
                            due_date: "2026-08-10".into(),
                            responsible: vec![Responsible {
                                unit: "单位".into(),
                                owner: "钱乙".into(),
                            }],
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }],
            }],
            ..RoadmapDoc::blank("矩阵几何测试")
        };
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        harness.set_size(egui::vec2(1280.0, 900.0));
        set_tab_filter_or_view(&mut harness, |tab| {
            tab.roadmap_view = RoadmapView::Matrix;
            tab.horizon = crate::work_plan_ui::HorizonPreset::Year1;
            tab.granularity = TimelineGranularity::Auto;
        });
        harness.run_steps(4);

        let (model_total_w, inner_time_w, offset_x, h_excess, _, _, _) = harness
            .ctx
            .data(|d| {
                d.get_temp::<(f32, f32, f32, f32, egui::Id, egui::Rect, f32)>(egui::Id::unique((
                    "road_test_matrix_geometry",
                    ms_id,
                )))
            })
            .unwrap();
        assert!(
            model_total_w <= inner_time_w + 2.0 && h_excess <= 0.5 && offset_x.abs() < 0.5,
            "1280×900 1 年视野不应出现多余横向滚动：total_w={model_total_w}, inner_time_w={inner_time_w}, h_excess={h_excess}"
        );

        let one_cell = harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .find(|n| {
                n.accesskit_node()
                    .label()
                    .as_deref()
                    .is_some_and(|l| l.starts_with("责任人 ") && l.ends_with(" 1 个节点"))
            })
            .expect("存在仅 1 个节点的矩阵格");
        let cell_pos = one_cell.rect().center();
        double_click_at(&mut harness, cell_pos);
        harness.run_steps(3);
        assert!(
            matches!(
                current_tab(&harness, ms_id).unwrap().modal,
                Some(Modal::Node { .. })
            ),
            "宽屏双击单节点矩阵格应直接打开节点弹窗"
        );
        set_tab_filter_or_view(&mut harness, |tab| tab.modal = None);
        harness.run_steps(2);

        harness.set_size(egui::vec2(760.0, 800.0));
        harness.run_steps(3);
        let pane_key = egui::Id::unique(("road_matrix_narrow_pane", ms_id));
        harness.ctx.data_mut(|d| d.insert_temp(pane_key, true));
        harness.run_steps(3);
        assert!(
            has_text(&harness.output().shapes, "返回矩阵"),
            "窄屏 Detail 子视图应有返回矩阵按钮"
        );
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert_eq!(
            harness.ctx.data(|d| d.get_temp::<bool>(pane_key)),
            Some(false),
            "窄屏 Detail 按 Esc 且无弹窗时应切回矩阵 Grid"
        );

        let cell_pos = harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .find(|n| {
                n.accesskit_node()
                    .label()
                    .as_deref()
                    .is_some_and(|l| l.starts_with("责任人 ") && l.contains("个节点"))
            })
            .map(|cell| cell.rect().center())
            .expect("窄屏矩阵格存在");
        right_click_at(&mut harness, cell_pos);
        harness.run_steps(3);
        let menu_item = harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .find(|n| {
                n.accesskit_node()
                    .label()
                    .as_deref()
                    .is_some_and(|l| l.contains("矩阵独苗") || l.contains("个节点 · "))
            });
        assert!(menu_item.is_some(), "右键矩阵格应弹出该时段节点列表菜单");
    }

    #[test]
    fn kanban_all_cards_scrollable_no_expand_and_narrow_anchor_and_measured_hint() {
        let mut doc = RoadmapDoc::blank("看板八卡测试");
        let nodes: Vec<RoadNode> = (1..=8)
            .map(|i| RoadNode {
                id: format!("kb-{i}"),
                name: format!("看板第{i}号"),
                due_date: "2099-12-31".into(),
                acceptance_items: vec![AcceptItem {
                    text: "未达成标准".into(),
                    done: false,
                }],
                ..Default::default()
            })
            .collect();
        doc.categories = vec![RoadCategory {
            id: "ckb".into(),
            name: "看板类别".into(),
            tasks: vec![RoadTask {
                id: "tkb".into(),
                code: "1".into(),
                name: "看板任务".into(),
                nodes,
                ..Default::default()
            }],
        }];
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        set_tab_filter_or_view(&mut harness, |tab| tab.roadmap_view = RoadmapView::Kanban);
        harness.set_size(egui::vec2(1280.0, 900.0));
        harness.run_steps(3);

        assert!(
            !has_text(&harness.output().shapes, "展开其余"),
            "看板不再出现「展开其余」按钮"
        );
        for i in 1..=5 {
            assert!(
                has_text(&harness.output().shapes, &format!("看板第{i}号")),
                "前 5 张以上卡片首屏应直接渲染（第 {i} 张缺失）"
            );
        }
        let (col_scroll_id, list_rect, content_h) = harness
            .ctx
            .data(|d| {
                d.get_temp::<(egui::Id, egui::Rect, f32)>(egui::Id::unique((
                    "road_test_kanban_col_scroll",
                    NodeStatus::Todo.as_str(),
                )))
            })
            .expect("记录未开始列纵向滚动区");
        assert!(
            content_h > list_rect.height() + 20.0,
            "8 张卡片总内容高应超过列视口高、形成纵向滚动：content_h={content_h}, list_h={}",
            list_rect.height()
        );
        harness.event(egui::Event::PointerMoved(list_rect.center()));
        harness.run_steps(2);
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            delta: egui::vec2(0.0, -900.0),
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(10);
        let off_y = egui::containers::scroll_area::State::load(&harness.ctx, col_scroll_id)
            .map(|s| s.clamped_offset().y)
            .unwrap_or(0.0);
        assert!(off_y > 40.0, "列内滚轮向下滚动生效：offset_y={off_y}");
        assert!(
            has_text(&harness.output().shapes, "看板第8号"),
            "滚动到底后第 8 张卡片应可见可达"
        );
        assert!(!has_text(&harness.output().shapes, "展开其余"));

        harness.set_size(egui::vec2(760.0, 900.0));
        harness.run_steps(3);
        let (vp_rect, _) = harness
            .ctx
            .data(|d| {
                d.get_temp::<(egui::Rect, f32)>(egui::Id::unique((
                    "road_test_kanban_viewport",
                    ms_id,
                )))
            })
            .unwrap();
        let overdue_header_before = harness.get_by_label("看板列标题 逾期").rect();
        assert!(
            overdue_header_before.left() > vp_rect.right(),
            "窄屏初始横向未滚动时逾期列头在视口右侧之外：header={overdue_header_before:?}, vp={vp_rect:?}"
        );
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "定位到逾期列")
            .click();
        harness.run_steps(4);
        let overdue_header_after = harness.get_by_label("看板列标题 逾期").rect();
        assert!(
            overdue_header_after.left() >= vp_rect.left() - 1.5
                && overdue_header_after.right() <= vp_rect.right() + 1.5,
            "点击「逾期」锚点胶囊后逾期列头必须完整滚入可见视口：header={overdue_header_after:?}, vp={vp_rect:?}"
        );
    }

    #[test]
    fn kanban_subtitle_pixel_width_progress_track_and_zero_item_no_00() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks[0].nodes.clear();
        doc.categories[0].tasks[0].nodes = vec![
            RoadNode {
                id: "n-prog".into(),
                name: "进度完整节点".into(),
                due_date: "2099-12-31".into(),
                acceptance_items: vec![
                    AcceptItem {
                        text: "达成项".into(),
                        done: true,
                    },
                    AcceptItem {
                        text: "未达成项".into(),
                        done: false,
                    },
                ],
                responsible: vec![Responsible {
                    unit: "教务处".into(),
                    owner: "周明".into(),
                }],
                ..Default::default()
            },
            RoadNode {
                id: "n-zero".into(),
                name: "零标准手动态节点".into(),
                due_date: "2099-12-31".into(),
                deliverable: String::new(),
                acceptance_items: Vec::new(),
                acceptance: String::new(),
                status: NodeStatus::Doing,
                responsible: vec![Responsible {
                    unit: "教研中心".into(),
                    owner: "林悦".into(),
                }],
            },
        ];
        let mut harness = plan_harness_from_doc(doc);
        harness.set_size(egui::vec2(1280.0, 900.0));
        set_tab_filter_or_view(&mut harness, |tab| tab.roadmap_view = RoadmapView::Kanban);
        harness.run_steps(3);
        harness.remove_cursor();
        harness.run_steps(2);

        let label_rect = collect_exact_galleys(&harness.output().shapes, "进行中")
            .into_iter()
            .next()
            .expect("应画出进行中列头");
        let hint_rect = collect_text_rects(&harness.output().shapes, "正在推进")
            .into_iter()
            .map(|(r, _)| r)
            .find(|r| (r.center().y - label_rect.center().y).abs() < 4.0)
            .expect("列头宽度允许时应绘制副提示且不被误挤出");
        let hint_gap = hint_rect.left() - label_rect.right();
        assert!(
            (0.0..=20.0).contains(&hint_gap),
            "副提示应紧贴实测标签右缘（约 6px，非字节宽误算的 80+px）：gap={hint_gap:.1}"
        );

        let prog_card = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "看板卡片 进度完整节点")
            .rect();
        let zero_card = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "看板卡片 零标准手动态节点")
            .rect();

        assert!(
            !has_text(&harness.output().shapes, "验收 0/0"),
            "0 条检验标准不得出现 验收 0/0"
        );
        assert!(
            collect_text_rects(&harness.output().shapes, "未设检验标准")
                .iter()
                .any(|(r, _)| zero_card.contains(r.center())),
            "0 条标准卡片应显示「未设检验标准」文字"
        );

        let mut strong_stroke_rects = Vec::new();
        fn collect_stroke_rects(
            s: &egui::epaint::Shape,
            stroke_color: egui::Color32,
            out: &mut Vec<egui::Rect>,
        ) {
            match s {
                egui::epaint::Shape::Rect(r)
                    if r.stroke.width >= 0.9 && r.stroke.color == stroke_color =>
                {
                    out.push(r.rect);
                }
                egui::epaint::Shape::Vec(v) => {
                    for item in v {
                        collect_stroke_rects(item, stroke_color, out);
                    }
                }
                _ => {}
            }
        }
        for cs in &harness.output().shapes {
            collect_stroke_rects(&cs.shape, theme::border_strong(), &mut strong_stroke_rects);
        }
        assert!(
            !strong_stroke_rects
                .iter()
                .any(|r| zero_card.shrink(3.0).contains(r.center()) && r.height() < 12.0),
            "0 条检验标准卡片内部不得绘制假进度轨道"
        );
        assert!(
            strong_stroke_rects
                .iter()
                .any(|r| prog_card.shrink(3.0).contains(r.center())
                    && r.height() >= 6.0
                    && r.height() <= 10.0),
            "有检验标准卡片应绘制带 border_strong 描边的进度轨道"
        );
        assert!(
            collect_text_rects(&harness.output().shapes, "检验达成 1/2")
                .iter()
                .any(|(r, _)| prog_card.contains(r.center())),
            "有检验标准卡片显示「检验达成 done/total」明确标签"
        );
    }

    #[test]
    fn kanban_manual_status_context_persists_undo_and_derived_status_not_faked() {
        let mut doc = roadmap_fixture();
        doc.categories[0].tasks[0].nodes = vec![
            RoadNode {
                id: "km-man".into(),
                name: "手动状态节点".into(),
                due_date: "2099-12-31".into(),
                acceptance_items: Vec::new(),
                acceptance: String::new(),
                status: NodeStatus::Todo,
                ..Default::default()
            },
            RoadNode {
                id: "km-der".into(),
                name: "验收推导节点".into(),
                due_date: "2099-12-31".into(),
                acceptance_items: vec![AcceptItem {
                    text: "自动推导验收".into(),
                    done: false,
                }],
                ..Default::default()
            },
        ];
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        set_tab_filter_or_view(&mut harness, |tab| tab.roadmap_view = RoadmapView::Kanban);
        harness.set_size(egui::vec2(1280.0, 900.0));
        harness.run_steps(3);

        let man_rect = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "看板卡片 手动状态节点")
            .rect();
        left_click(&mut harness, man_rect.center());
        harness.run_steps(2);
        assert!(
            !current_tab_has_modal(&harness),
            "看板单击卡片只选中不打开弹窗"
        );

        right_click_at(&mut harness, man_rect.center());
        harness.run_steps(3);
        harness.get_by_label("设为进行中").click();
        harness.run_steps(5);

        let saved = open_store_roadmap(&harness);
        let n = find_node_in_doc(&saved, "km-man").expect("库中仍有手动节点");
        assert_eq!(n.status, NodeStatus::Doing, "右键设为进行中已写入库");
        assert_eq!(
            n.effective_status(),
            NodeStatus::Doing,
            "无验收条目时生效状态即为手动状态"
        );
        assert!(
            !current_tab(&harness, ms_id).unwrap().undo_stack.is_empty(),
            "快捷状态保存前已调用 push_undo 压入撤销栈"
        );

        for _ in 0..6 {
            if harness.ctx.memory(|m| m.focused()).is_none() {
                break;
            }
            harness.ctx.memory_mut(|m| {
                if let Some(fid) = m.focused() {
                    m.surrender_focus(fid);
                }
            });
            harness.run_steps(1);
        }
        assert_eq!(harness.ctx.memory(|m| m.focused()), None);
        let t_now = harness.ctx.input(|i| i.time) + 5.0;
        {
            let input = harness.input_mut();
            input.time = Some(t_now);
            input
                .events
                .push(egui::Event::ModifiersChanged(egui::Modifiers::CTRL));
            input.events.push(egui::Event::Key {
                key: egui::Key::Z,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
                physical_key: None,
            });
        }
        harness.step();
        harness.input_mut().time = None;
        harness.run_steps(4);
        let undone = open_store_roadmap(&harness);
        assert_eq!(
            find_node_in_doc(&undone, "km-man").unwrap().status,
            NodeStatus::Todo,
            "Ctrl+Z 应撤销刚才的手动状态修改"
        );
        assert!(
            harness
                .state()
                .work_plan
                .notice
                .as_deref()
                .is_some_and(|s| s.contains("已撤销上一操作")),
            "撤销走 root Ctrl+Z 处理器成功保存新版本"
        );
        assert!(
            current_tab(&harness, ms_id).unwrap().undo_stack.is_empty(),
            "撤销后撤销栈应弹出对应快照"
        );

        let der_rect = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "看板卡片 验收推导节点")
            .rect();
        right_click_at(&mut harness, der_rect.center());
        harness.run_steps(3);
        assert!(
            harness.query_by_label("设为进行中").is_none(),
            "有检验标准节点右键不得提供会被自动推导覆盖的假状态切换"
        );
        harness.get_by_label("打开并确认检验标准").click();
        harness.run_steps(3);
        assert!(
            matches!(
                current_tab(&harness, ms_id).unwrap().modal,
                Some(Modal::Node { ref node, .. }) if node.id == "km-der"
            ),
            "打开并确认检验标准应打开该节点编辑弹窗"
        );
    }

    fn responsible_node(id: &str, name: &str, pairs: &[(&str, &str)]) -> RoadNode {
        let mut node = node(id, name);
        node.responsible = pairs
            .iter()
            .map(|(unit, owner)| Responsible {
                unit: (*unit).to_string(),
                owner: (*owner).to_string(),
            })
            .collect();
        node
    }

    fn collect_line_segments(shapes: &[egui::epaint::ClippedShape]) -> Vec<[egui::Pos2; 2]> {
        fn walk(shape: &egui::epaint::Shape, out: &mut Vec<[egui::Pos2; 2]>) {
            match shape {
                egui::epaint::Shape::LineSegment { points, .. } => out.push(*points),
                egui::epaint::Shape::Vec(items) => {
                    for item in items {
                        walk(item, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// 从绘制出的任务竖向分隔线取责任列（最右一列）的实际矩形，避免测试硬编码列宽。
    fn responsibility_column_rect(
        shapes: &[egui::epaint::ClippedShape],
        row: egui::Rect,
    ) -> egui::Rect {
        let lines = collect_line_segments(shapes);
        let mut xs: Vec<f32> = lines
            .iter()
            .filter(|points| (points[0].x - points[1].x).abs() < 0.5)
            .filter(|points| {
                points[0].y.min(points[1].y) <= row.top() + 1.0
                    && points[0].y.max(points[1].y) >= row.bottom() - 1.0
            })
            .filter(|points| points[0].x >= row.left() - 1.0 && points[0].x <= row.right() + 1.0)
            .map(|points| points[0].x)
            .collect();
        xs.sort_by(|a, b| a.total_cmp(b));
        xs.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        assert!(
            xs.len() >= 2,
            "找不到任务竖向分隔线，无法定位责任列：{xs:?}"
        );
        egui::Rect::from_min_max(
            egui::pos2(xs[xs.len() - 2], row.top()),
            egui::pos2(xs[xs.len() - 1], row.bottom()),
        )
    }

    fn horizontal_segments_at(
        shapes: &[egui::epaint::ClippedShape],
        y: f32,
        x_min: f32,
        x_max: f32,
    ) -> Vec<(f32, f32)> {
        collect_line_segments(shapes)
            .into_iter()
            .filter(|points| {
                (points[0].y - points[1].y).abs() < 0.5
                    && (points[0].y - y).abs() < 0.6
                    && points[0].x.min(points[1].x) >= x_min - 0.6
                    && points[0].x.max(points[1].x) <= x_max + 0.6
            })
            .map(|points| (points[0].x.min(points[1].x), points[0].x.max(points[1].x)))
            .collect()
    }

    #[test]
    fn responsible_grid_merges_same_task_nodes_only_centers_text_and_keeps_row_lines() {
        let mut doc = RoadmapDoc::blank("责任合并网格测试");
        doc.categories = vec![RoadCategory {
            id: "c-resp".into(),
            name: "职责类别".into(),
            tasks: vec![
                RoadTask {
                    id: "t-a".into(),
                    code: "1".into(),
                    subcategory: "子".into(),
                    name: "任务甲".into(),
                    nodes: vec![
                        responsible_node("ra1", "甲一", &[("教务处", "周明")]),
                        responsible_node("ra2", "甲二", &[("教务处", "周明")]),
                        responsible_node("ra3", "甲三", &[("科研处", "林悦")]),
                    ],
                },
                RoadTask {
                    id: "t-b".into(),
                    code: "2".into(),
                    subcategory: "子".into(),
                    name: "任务乙".into(),
                    nodes: vec![
                        // 与上一重点任务末节点甲三同责任，但不得跨任务合并。
                        responsible_node("rb1", "乙一", &[("科研处", "林悦")]),
                        responsible_node("rb2", "乙二", &[("科研处", "林悦")]),
                        node("rc1", "丙一"),
                        node("rc2", "丙二"),
                    ],
                },
            ],
        }];
        let mut harness = plan_harness_from_doc(doc);
        harness.run_steps(2);
        let shapes = &harness.output().shapes;
        let teach = collect_exact_galleys(shapes, "教务处（周　明）");
        assert_eq!(
            teach.len(),
            1,
            "同一重点任务内相邻同责任节点只画一个跨行责任文本块"
        );
        let teach = teach[0];
        let research = collect_exact_galleys(shapes, "科研处（林　悦）");
        assert_eq!(
            research.len(),
            2,
            "不同责任不合并；跨重点任务边界即使责任相同也不合并"
        );
        assert!(
            collect_exact_galleys(shapes, "教务处\n周明").is_empty()
                && collect_exact_galleys(shapes, "科研处\n林悦").is_empty(),
            "旧的「单位换行姓名」两行格式不再出现"
        );
        let mut research = research;
        research.sort_by(|a, b| a.top().total_cmp(&b.top()));

        let row_a1 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 甲一")
            .rect();
        let row_a2 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 甲二")
            .rect();
        let row_a3 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 甲三")
            .rect();
        let row_b1 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 乙一")
            .rect();
        let row_b2 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 乙二")
            .rect();
        let row_c1 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 丙一")
            .rect();
        let row_c2 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 丙二")
            .rect();
        assert!((row_a2.top() - row_a1.bottom()).abs() <= 0.6);
        assert!((row_b2.top() - row_b1.bottom()).abs() <= 0.6);

        let resp_col = responsibility_column_rect(shapes, row_a1);
        let expected_center_x = resp_col.center().x;
        let expected_center_y = (row_a1.top() + row_a2.bottom()) / 2.0;
        assert!(
            teach.top() >= row_a1.top() - 0.6 && teach.bottom() <= row_a2.bottom() + 0.6,
            "责任文本块应跨甲一、甲二两行：{teach:?} vs {row_a1:?}/{row_a2:?}"
        );
        assert!(
            (teach.center().y - expected_center_y).abs() <= 1.0,
            "跨行责任文本块应垂直居中：{:?} vs {expected_center_y}",
            teach.center()
        );
        assert!(
            (teach.center().x - expected_center_x).abs() <= 1.0,
            "责任文本块应水平居中：{:?} vs {expected_center_x}",
            teach.center()
        );
        assert!(
            teach.height() < 32.0,
            "每个责任对只占一行「单位（姓名）」，不再排成单位、责任人两行：{:?}",
            teach.height()
        );

        // 不同责任与跨任务边界都按各自行绘制；单节点段在自己的行内居中。
        assert!(
            research[0].top() >= row_a3.top() - 0.6
                && research[0].bottom() <= row_a3.bottom() + 0.6,
            "甲三单独绘制在自身行内：{:?} vs {row_a3:?}",
            research[0]
        );
        assert!((research[0].center().y - row_a3.center().y).abs() <= 1.0);
        assert!(
            (research[0].center().x - expected_center_x).abs() <= 1.0,
            "单节点责任文本同样水平居中"
        );
        assert!(
            research[1].top() >= row_b1.top() - 0.6
                && research[1].bottom() <= row_b2.bottom() + 0.6,
            "乙一/乙二只在任务乙内合并，不向上吞并甲三：{:?}",
            research[1]
        );
        assert!(
            (research[1].center().y - (row_b1.top() + row_b2.bottom()) / 2.0).abs() <= 1.0,
            "任务乙合并块垂直居中"
        );

        // 合并段内部行在责任列不画横线，段末画满整行。
        let internal =
            horizontal_segments_at(shapes, row_a1.bottom(), row_a1.left(), row_a1.right());
        assert!(
            internal.iter().any(|&(left, right)| {
                (left - row_a1.left()).abs() <= 0.6 && (right - resp_col.left()).abs() <= 0.6
            }),
            "合并段内部行横线应止于责任列左界：{internal:?}，责任列左界 {}",
            resp_col.left()
        );
        assert!(
            internal
                .iter()
                .all(|&(_, right)| right <= resp_col.left() + 0.6),
            "合并段内部行不得在责任列画横向分隔线：{internal:?}"
        );
        let run_end =
            horizontal_segments_at(shapes, row_a2.bottom(), row_a2.left(), row_a2.right());
        assert!(
            run_end.iter().any(|&(left, right)| {
                (left - row_a2.left()).abs() <= 0.6 && (right - row_a2.right()).abs() <= 0.6
            }),
            "合并段末行应画满整行横线：{run_end:?}"
        );
        // 空责任节点仍是正常行，不崩、不占责任文本。
        assert!(row_c1.height() >= ROAD_ROW_H - 0.5 && row_c2.height() >= ROAD_ROW_H - 0.5);
    }

    #[test]
    fn responsible_grid_heights_fit_multiline_text_under_compact_cap() {
        let pairs = [
            ("教务处", "张三"),
            ("科研处", "李四"),
            ("人事处", "王五"),
            ("办公室", "赵六"),
            ("财务处", "钱七"),
            ("审计处", "孙八"),
        ];
        let text = "教务处（张　三）\n科研处（李　四）\n人事处（王　五）\n办公室（赵　六）\n财务处（钱　七）\n审计处（孙　八）";
        let mut doc = RoadmapDoc::blank("责任行高测试");
        doc.categories = vec![RoadCategory {
            id: "c-h".into(),
            name: "职责类别".into(),
            tasks: vec![
                RoadTask {
                    id: "t-single".into(),
                    code: "1".into(),
                    subcategory: "子".into(),
                    name: "单节点任务".into(),
                    nodes: vec![responsible_node("hs", "单节点多行", &pairs)],
                },
                RoadTask {
                    id: "t-merged".into(),
                    code: "2".into(),
                    subcategory: "子".into(),
                    name: "合并任务".into(),
                    nodes: vec![
                        responsible_node("hm1", "合并一", &pairs),
                        responsible_node("hm2", "合并二", &pairs),
                    ],
                },
            ],
        }];
        let mut harness = plan_harness_from_doc(doc);
        let ms_id = harness.state().manuscript_id;
        harness.set_size(egui::vec2(1280.0, 1400.0));
        harness.run_steps(3);
        assert!(
            !current_tab(&harness, ms_id).unwrap().wrap_text,
            "默认是紧凑（截断）模式，责任列仍必须多行完整显示"
        );
        let shapes = &harness.output().shapes;
        let inline = collect_text_rects(shapes, "教务处（张　三）");
        assert_eq!(inline.len(), 2, "单节点段与合并段各一块责任文本");
        assert!(
            inline.iter().all(|(_, elided)| !elided),
            "截断模式下责任列不得折回单行省略：{inline:?}"
        );
        assert!(
            collect_exact_galleys(shapes, "教务处\n张三").is_empty(),
            "高度测试同样使用「单位（姓名）」单行格式"
        );
        let mut galleys = collect_exact_galleys(shapes, text);
        assert_eq!(galleys.len(), 2);
        galleys.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let single_text = galleys[0];
        let merged_text = galleys[1];

        let single_row = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 单节点多行")
            .rect();
        assert!(
            single_text.height() > 110.0,
            "6 行责任文本应完整排版：{:?}",
            single_text.height()
        );
        assert!(
            single_row.height() > COMPACT_ACCEPT_MAX_H + 0.5,
            "紧凑模式 96px 封顶不得裁切责任文本，实测行高 {}",
            single_row.height()
        );
        assert!(
            (single_row.height() - (single_text.height() + 14.0)).abs() <= 1.5,
            "单节点行高应贴合整块责任文本高度：行高 {}，文本高 {}",
            single_row.height(),
            single_text.height()
        );
        assert!(
            single_text.top() >= single_row.top() + 4.0
                && single_text.bottom() <= single_row.bottom() - 4.0,
            "责任文本不得被行边界裁切：{single_text:?} vs {single_row:?}"
        );
        assert!(
            (single_text.center().y - single_row.center().y).abs() <= 1.0,
            "单节点责任文本垂直居中"
        );

        let row_m1 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 合并一")
            .rect();
        let row_m2 = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 合并二")
            .rect();
        assert!((row_m2.top() - row_m1.bottom()).abs() <= 0.6);
        let segment_h = row_m2.bottom() - row_m1.top();
        assert!(
            merged_text.top() >= row_m1.top() + 4.0
                && merged_text.bottom() <= row_m2.bottom() - 4.0,
            "合并段整块责任文本不得被裁切：{merged_text:?} vs {row_m1:?}/{row_m2:?}"
        );
        assert!(
            (merged_text.center().y - (row_m1.top() + row_m2.bottom()) / 2.0).abs() <= 1.0,
            "合并段责任文本垂直居中"
        );
        assert!(
            (segment_h - (merged_text.height() + 14.0)).abs() <= 1.5,
            "合并段总高应等于整块文本所需高度，不能每行重复测量：段高 {segment_h}，文本高 {}",
            merged_text.height()
        );
        assert!(
            row_m1.height() < single_row.height() - 10.0,
            "合并段把高度分摊到两行，不应每行都按整块文本增高：单行 {} / 单节点行 {}",
            row_m1.height(),
            single_row.height()
        );
        assert!(
            (segment_h - single_row.height()).abs() <= 1.5,
            "相同责任文本的单节点与合并段总高度应一致：{segment_h} vs {}",
            single_row.height()
        );
    }

    #[test]
    fn responsible_grid_wraps_long_unit_name_inside_column_and_centers() {
        let long_unit = "教务处课程建设与教学评价改革专项工作办公室";
        let mut doc = RoadmapDoc::blank("责任长单位折行测试");
        doc.categories = vec![RoadCategory {
            id: "c-wrap".into(),
            name: "职责类别".into(),
            tasks: vec![RoadTask {
                id: "t-wrap".into(),
                code: "1".into(),
                subcategory: "子".into(),
                name: "长单位任务".into(),
                nodes: vec![responsible_node(
                    "lw1",
                    "长单位节点",
                    &[(long_unit, "张三")],
                )],
            }],
        }];
        let mut harness = plan_harness_from_doc(doc);
        harness.run_steps(2);
        let shapes = &harness.output().shapes;
        let row = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 长单位节点")
            .rect();
        let col = responsibility_column_rect(shapes, row);
        let rects = collect_text_rects(shapes, long_unit);
        assert_eq!(rects.len(), 1, "长单位名应作为一整块责任文本绘制");
        let (text_rect, elided) = rects[0];
        assert!(!elided, "长单位名在列宽内折行而不是省略");
        assert!(
            text_rect.width() <= col.width() - 2.0,
            "折行后文本宽度不得越过责任列：{text_rect:?} vs {col:?}"
        );
        assert!(
            text_rect.height() > 40.0,
            "长单位名折行后高度应超过单行：{:?}",
            text_rect.height()
        );
        assert!(
            row.height() > ROAD_ROW_H + 0.5,
            "折行后的责任文本应撑高所在行，实测 {}",
            row.height()
        );
        assert!(
            text_rect.top() >= row.top() + 4.0 && text_rect.bottom() <= row.bottom() - 4.0,
            "折行责任文本不得被裁切：{text_rect:?} vs {row:?}"
        );
        assert!(
            (text_rect.center().x - col.center().x).abs() <= 1.0,
            "折行文本水平居中：{:?} vs {col:?}",
            text_rect.center()
        );
        assert!(
            (text_rect.center().y - row.center().y).abs() <= 1.0,
            "折行文本垂直居中：{:?} vs {row:?}",
            text_rect.center()
        );
    }

    #[test]
    fn responsible_grid_groups_by_visible_node_order_after_filter() {
        let mut doc = RoadmapDoc::blank("责任筛选切段测试");
        doc.categories = vec![RoadCategory {
            id: "c-filter".into(),
            name: "职责类别".into(),
            tasks: vec![RoadTask {
                id: "t-filter".into(),
                code: "1".into(),
                subcategory: "子".into(),
                name: "筛选任务".into(),
                nodes: vec![
                    responsible_node("fa1", "保留甲", &[("教务处", "周明")]),
                    responsible_node("fa2", "过滤掉", &[("科研处", "林悦")]),
                    responsible_node("fa3", "保留乙", &[("教务处", "周明")]),
                ],
            }],
        }];
        let mut harness = plan_harness_from_doc(doc);
        {
            let shapes = &harness.output().shapes;
            assert_eq!(
                collect_exact_galleys(shapes, "教务处（周　明）").len(),
                2,
                "未筛选时相同责任被中间节点隔开，不合并"
            );
            assert_eq!(collect_exact_galleys(shapes, "科研处（林　悦）").len(), 1);
        }
        set_tab_filter_or_view(&mut harness, |tab| tab.filter.keyword = "保留".into());
        harness.run_steps(3);
        let shapes = &harness.output().shapes;
        assert!(
            collect_exact_galleys(shapes, "科研处（林　悦）").is_empty(),
            "被筛掉的节点不再绘制"
        );
        let blocks = collect_exact_galleys(shapes, "教务处（周　明）");
        assert_eq!(
            blocks.len(),
            1,
            "筛选后按当前可见节点顺序切段，原本隔开的相同责任相邻合并"
        );
        let row_a = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 保留甲")
            .rect();
        let row_b = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "节点 保留乙")
            .rect();
        assert!(
            blocks[0].top() >= row_a.top() - 0.6 && blocks[0].bottom() <= row_b.bottom() + 0.6,
            "筛选后的合并块跨越两个可见节点行"
        );
        assert!(
            (blocks[0].center().y - (row_a.top() + row_b.bottom()) / 2.0).abs() <= 1.0,
            "筛选后合并块垂直居中"
        );
    }
}
