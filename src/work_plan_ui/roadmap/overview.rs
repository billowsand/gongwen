//! 路线图的三种总览视图：战略全景（甘特）、责任矩阵和推进看板。
//!
//! 三者与明细网格共用 `RoadmapFilter::matches_node` 谓词（`node_matches_filter`），
//! 甘特与责任矩阵共用 `timeline` 的时间窗口、时间桶和粒度自适应。
//! 打开节点统一走 `Modal::Node`：未归档为编辑弹窗，归档由 `handle_modal` 转只读详情。

use super::timeline::{self, TimelineModel};
use super::{
    RoadEditAction, blank_node, category_filter_dropdown, copied_node, ellipsize_width,
    ensure_official_fonts, grid_due_text, next_road_task_code, node_matches_filter,
    node_status_badge, status_color, status_menu_icon, status_soft_bg,
};
use crate::theme;
use crate::time_util::{Datelike, NaiveDate};
use crate::work_plan::{
    DateGranularity, NodeStatus, RoadCategory, RoadNode, RoadTask, RoadmapDoc, RoadmapFilter,
    UNASSIGNED_OWNER_KEY, owner_identity_key, owner_role, owner_short_name, road_node_owner_names,
    week,
};
use crate::work_plan_ui::grid;
use crate::work_plan_ui::{
    DeleteTarget, HorizonPreset, Modal, RoadmapView, TOOL_H, TimelineGranularity, band_child_ui,
    band_right_child_ui, compact_segmented, compact_selected_label, seg_labels_width,
    split_band_rects, tool_icon_button,
};
use eframe::egui;
use std::collections::HashMap;

const GANTT_PAGE_SIZE: usize = 10;
const GANTT_HEADER_H: f32 = 52.0;
const GANTT_BAND_H: f32 = 28.0;
const GANTT_ROW_H: f32 = 84.0;
const GANTT_COMPACT_ROW_H: f32 = 56.0;
const KANBAN_CARD_H: f32 = 134.0;
const KANBAN_CARD_SLOT_H: f32 = 142.0;
const MATRIX_HEADER_H: f32 = 50.0;
const MATRIX_ROW_H: f32 = 52.0;
const MATRIX_FOOTER_H: f32 = 28.0;

#[derive(Clone, Debug)]
pub(super) enum OverviewAction {
    EditRoadTask(RoadEditAction),
    SetManualStatus { node_id: String, status: NodeStatus },
}

fn overview_actions_key() -> egui::Id {
    egui::Id::unique("road_overview_action_queue")
}

fn queue_action(ctx: &egui::Context, action: OverviewAction) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<OverviewAction>>(overview_actions_key())
            .push(action);
    });
}

pub(super) fn drain_actions(ctx: &egui::Context) -> Vec<OverviewAction> {
    ctx.data_mut(|d| {
        std::mem::take(d.get_temp_mut_or_default::<Vec<OverviewAction>>(overview_actions_key()))
    })
}

pub(super) fn manual_status_editable(node: &RoadNode) -> bool {
    node.acceptance_list().is_empty()
}

#[derive(Clone, Copy)]
struct NodeRef<'a> {
    category_index: usize,
    task_index: usize,
    node_index: usize,
    category: &'a RoadCategory,
    task: &'a RoadTask,
    node: &'a RoadNode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GanttTaskRow {
    pub category_index: usize,
    pub task_index: usize,
    /// 匹配筛选的节点在 `task.nodes` 中的下标。
    pub node_indices: Vec<usize>,
}

enum GanttLine {
    Band { label: String, y_off: f32, h: f32 },
    Task { row_idx: usize, y_off: f32, h: f32 },
}

impl GanttLine {
    fn y_off(&self) -> f32 {
        match self {
            Self::Band { y_off, .. } | Self::Task { y_off, .. } => *y_off,
        }
    }

    fn height(&self) -> f32 {
        match self {
            Self::Band { h, .. } | Self::Task { h, .. } => *h,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OwnerInfo {
    key: String,
    short: String,
    role: String,
    is_unassigned: bool,
}

#[derive(Clone, Debug, Default)]
struct MatrixCell {
    entries: Vec<usize>,
    primary: usize,
    coop: usize,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_view(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    view: RoadmapView,
    filter: &mut RoadmapFilter,
    effective_filter: &RoadmapFilter,
    horizon: &mut HorizonPreset,
    granularity: &mut TimelineGranularity,
    date_granularity: DateGranularity,
    gantt_page: &mut usize,
    matrix_cell: &mut Option<(String, String)>,
    selected_task: &mut Option<String>,
    pending_modal: &mut Option<Modal>,
    archived: bool,
    manuscript_id: i64,
) {
    ensure_official_fonts(ui.ctx());
    match view {
        RoadmapView::Gantt => gantt_view(
            ui,
            doc,
            filter,
            effective_filter,
            horizon,
            granularity,
            date_granularity,
            gantt_page,
            selected_task,
            pending_modal,
            archived,
            manuscript_id,
        ),
        RoadmapView::Matrix => matrix_view(
            ui,
            doc,
            filter,
            effective_filter,
            horizon,
            granularity,
            date_granularity,
            matrix_cell,
            pending_modal,
            archived,
            manuscript_id,
        ),
        RoadmapView::Kanban => kanban_view(
            ui,
            doc,
            filter,
            effective_filter,
            date_granularity,
            selected_task,
            pending_modal,
            archived,
            manuscript_id,
        ),
        RoadmapView::Grid => {}
    }
}

// ───────────────────────────── 纯筛选与聚合 ─────────────────────────────

fn node_matches(
    filter: &RoadmapFilter,
    category: &RoadCategory,
    task: &RoadTask,
    node: &RoadNode,
) -> bool {
    node_matches_filter(filter, category, task, node)
}

fn collect_refs<'a>(doc: &'a RoadmapDoc, filter: &RoadmapFilter) -> Vec<NodeRef<'a>> {
    let mut refs = Vec::new();
    for (ci, category) in doc.categories.iter().enumerate() {
        for (ti, task) in category.tasks.iter().enumerate() {
            for (ni, node) in task.nodes.iter().enumerate() {
                if node_matches(filter, category, task, node) {
                    refs.push(NodeRef {
                        category_index: ci,
                        task_index: ti,
                        node_index: ni,
                        category,
                        task,
                        node,
                    });
                }
            }
        }
    }
    refs
}

fn has_non_category_filter(filter: &RoadmapFilter) -> bool {
    !filter.due_from.trim().is_empty()
        || !filter.due_to.trim().is_empty()
        || !filter.subcategory.trim().is_empty()
        || !filter.owner.trim().is_empty()
        || !filter.unit.trim().is_empty()
        || !filter.status.trim().is_empty()
        || !filter.keyword.trim().is_empty()
}

fn category_skeleton_matches(filter: &RoadmapFilter, category: &RoadCategory) -> bool {
    if !filter.category_id.trim().is_empty() {
        return filter.category_id == category.id;
    }
    let cname = filter.category.trim();
    cname.is_empty() || category.name.contains(cname)
}

/// 甘特行集合：
/// - 仅有类别筛选（或无筛选）时包含类别下所有重点任务，**含 0 节点空任务**，新建后立即在甘特可见；
/// - 带节点字段/状态/负责人/时间/关键词筛选时只列出有匹配节点的任务。
pub(super) fn collect_gantt_tasks(doc: &RoadmapDoc, filter: &RoadmapFilter) -> Vec<GanttTaskRow> {
    let node_filtered = has_non_category_filter(filter);
    let mut rows = Vec::new();
    for (ci, category) in doc.categories.iter().enumerate() {
        if !category_skeleton_matches(filter, category) {
            continue;
        }
        for (ti, task) in category.tasks.iter().enumerate() {
            let node_indices: Vec<usize> = task
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| node_matches(filter, category, task, n))
                .map(|(ni, _)| ni)
                .collect();
            if !node_filtered || !node_indices.is_empty() {
                rows.push(GanttTaskRow {
                    category_index: ci,
                    task_index: ti,
                    node_indices,
                });
            }
        }
    }
    rows
}

fn node_due(node: &RoadNode) -> Option<NaiveDate> {
    timeline::node_due_date(node)
}

fn date_iso(date: NaiveDate) -> String {
    week::format_date(date)
}

fn today_date() -> NaiveDate {
    crate::time_util::Local::now().date_naive()
}

fn acceptance_counts(node: &RoadNode) -> (usize, usize) {
    let items = node.acceptance_list();
    (items.iter().filter(|item| item.done).count(), items.len())
}

fn refs_due_minmax(refs: &[NodeRef<'_>]) -> Option<(NaiveDate, NaiveDate)> {
    let mut bounds: Option<(NaiveDate, NaiveDate)> = None;
    for r in refs {
        if let Some(d) = node_due(r.node) {
            bounds = Some(match bounds {
                Some((min, max)) => (min.min(d), max.max(d)),
                None => (d, d),
            });
        }
    }
    bounds
}

fn owners_from_refs(refs: &[NodeRef<'_>]) -> Vec<OwnerInfo> {
    let mut owners: Vec<OwnerInfo> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut has_unassigned = false;
    for r in refs {
        let names = road_node_owner_names(r.node);
        if names.is_empty() {
            has_unassigned = true;
        }
        for raw in names {
            let key = owner_identity_key(&raw);
            if seen.contains_key(&key) {
                continue;
            }
            let idx = owners.len();
            seen.insert(key.clone(), idx);
            owners.push(OwnerInfo {
                key,
                short: owner_short_name(&raw),
                role: owner_role(&raw),
                is_unassigned: false,
            });
        }
    }
    if has_unassigned {
        owners.push(OwnerInfo {
            key: UNASSIGNED_OWNER_KEY.to_string(),
            short: "未指派".to_string(),
            role: "未填写责任人".to_string(),
            is_unassigned: true,
        });
    }
    owners
}

fn build_matrix_cells(
    refs: &[NodeRef<'_>],
    owners: &[OwnerInfo],
    model: &TimelineModel,
) -> (Vec<Vec<MatrixCell>>, usize) {
    let mut cells = vec![vec![MatrixCell::default(); model.buckets.len()]; owners.len()];
    let mut owner_idx: HashMap<&str, usize> = HashMap::new();
    for (oi, o) in owners.iter().enumerate() {
        owner_idx.entry(o.key.as_str()).or_insert(oi);
    }
    let unassigned_idx = owners.iter().position(|o| o.is_unassigned);
    let mut unassigned_total = 0usize;

    for (ri, r) in refs.iter().enumerate() {
        let Some(due) = node_due(r.node) else {
            continue;
        };
        let Some(bi) = model.bucket_index_of(due) else {
            continue;
        };
        let names = road_node_owner_names(r.node);
        if names.is_empty() {
            unassigned_total += 1;
            if let Some(oi) = unassigned_idx {
                cells[oi][bi].entries.push(ri);
            }
            continue;
        }
        let mut keys: Vec<String> = Vec::with_capacity(names.len());
        for name in &names {
            let k = owner_identity_key(name);
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        for (ki, k) in keys.iter().enumerate() {
            if let Some(&oi) = owner_idx.get(k.as_str()) {
                let cell = &mut cells[oi][bi];
                cell.entries.push(ri);
                if ki == 0 {
                    cell.primary += 1;
                } else {
                    cell.coop += 1;
                }
            }
        }
    }
    (cells, unassigned_total)
}

/// 页脚各桶合计、总人次与各行合计；页脚各列之和恒等于总人次。
fn matrix_totals(
    cells: &[Vec<MatrixCell>],
    bucket_count: usize,
) -> (Vec<usize>, usize, Vec<usize>) {
    let mut per_bucket = vec![0usize; bucket_count];
    let mut per_row = vec![0usize; cells.len()];
    for (oi, row) in cells.iter().enumerate() {
        for (bi, cell) in row.iter().enumerate() {
            if bi < bucket_count {
                per_bucket[bi] += cell.entries.len();
                per_row[oi] += cell.entries.len();
            }
        }
    }
    let grand: usize = per_bucket.iter().sum();
    (per_bucket, grand, per_row)
}

// ───────────────────────────── 配色与对比度纯函数 ─────────────────────────────

fn mix_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    egui::Color32::from_rgba_unmultiplied(
        lerp(a.r(), b.r()),
        lerp(a.g(), b.g()),
        lerp(a.b(), b.b()),
        255,
    )
}

fn channel_linear(v: u8) -> f32 {
    let x = v as f32 / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(c: egui::Color32) -> f32 {
    0.2126 * channel_linear(c.r()) + 0.7152 * channel_linear(c.g()) + 0.0722 * channel_linear(c.b())
}

pub(super) fn contrast_ratio(a: egui::Color32, b: egui::Color32) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let hi = la.max(lb);
    let lo = la.min(lb);
    (hi + 0.05) / (lo + 0.05)
}

/// 矩阵格底色：轻混 `accent`（0 / 0.07 / 0.12 / 0.17），保证正文色 `text` 在 6 套预设均 ≥4.5。
pub(super) fn matrix_cell_bg(
    surface: egui::Color32,
    accent: egui::Color32,
    count: usize,
) -> egui::Color32 {
    let strength = [0.0, 0.05, 0.09, 0.13, 0.17][count.min(4)];
    mix_color(surface, accent, strength)
}

pub(super) fn matrix_bar_fg(
    accent: egui::Color32,
    text_soft: egui::Color32,
    bg: egui::Color32,
) -> egui::Color32 {
    if contrast_ratio(accent, bg) >= 3.0 {
        accent
    } else {
        text_soft
    }
}

// ───────────────────────────── 通用绘制小组件 ─────────────────────────────

/// 总览视图的关键计数摘要（替代原先独立的标题说明行，放进筛选栏右侧剩余空间）。
pub(super) fn filter_summary(
    doc: &RoadmapDoc,
    filter: &RoadmapFilter,
    view: RoadmapView,
) -> Option<String> {
    match view {
        RoadmapView::Gantt => {
            let refs = collect_refs(doc, filter);
            let rows = collect_gantt_tasks(doc, filter);
            let (done, total) = refs.iter().fold((0, 0), |(done, total), node| {
                let (d, t) = acceptance_counts(node.node);
                (done + d, total + t)
            });
            let delayed = refs
                .iter()
                .filter(|n| n.node.effective_status() == NodeStatus::Delayed)
                .count();
            Some(format!(
                "任务 {} · 节点 {} · 检验达成 {}/{} · 逾期 {}",
                rows.len(),
                refs.len(),
                done,
                total,
                delayed
            ))
        }
        RoadmapView::Kanban => {
            let refs = collect_refs(doc, filter);
            let (done, total) = refs.iter().fold((0, 0), |(done, total), node| {
                let (d, t) = acceptance_counts(node.node);
                (done + d, total + t)
            });
            let percent = (done * 100).checked_div(total).unwrap_or(0);
            Some(format!(
                "节点 {} · 检验达成 {}/{} · 检验达成率 {percent}%",
                refs.len(),
                done,
                total,
            ))
        }
        _ => None,
    }
}

fn open_node(pending_modal: &mut Option<Modal>, node: &NodeRef<'_>) {
    *pending_modal = Some(Modal::Node {
        category: node.category_index,
        task: node.task_index,
        editing: Some(node.node_index),
        node: node.node.clone(),
    });
}

fn open_node_indices(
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

fn node_card_context_menu(
    ui: &egui::Ui,
    response: &egui::Response,
    node: &NodeRef<'_>,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let _ = ui;
    egui::Popup::context_menu(response).show(|ui| {
        if archived {
            if ui
                .add(theme::menu_item(theme::Icon::Eye, "查看节点详情"))
                .clicked()
            {
                open_node(pending_modal, node);
                ui.close();
            }
            return;
        }
        if ui
            .add(theme::menu_item(theme::Icon::Edit, "编辑节点"))
            .clicked()
        {
            open_node(pending_modal, node);
            ui.close();
        }
        if ui
            .add(theme::menu_item(theme::Icon::Copy, "复制节点"))
            .clicked()
        {
            *pending_modal = Some(Modal::Node {
                category: node.category_index,
                task: node.task_index,
                editing: None,
                node: copied_node(node.node),
            });
            ui.close();
        }
        if ui
            .add(theme::menu_item(theme::Icon::Copy, "复制到其他任务…"))
            .clicked()
        {
            *pending_modal = Some(Modal::Node {
                category: node.category_index,
                task: node.task_index,
                editing: None,
                node: copied_node(node.node),
            });
            ui.close();
        }
        if ui
            .add(theme::menu_item(theme::Icon::ArrowRight, "移动到其他任务…"))
            .clicked()
        {
            open_node(pending_modal, node);
            ui.close();
        }
        ui.separator();
        if manual_status_editable(node.node) {
            for st in [NodeStatus::Todo, NodeStatus::Doing, NodeStatus::Done] {
                let text = format!("设为{}", st.label());
                if ui
                    .add(theme::menu_item(status_menu_icon(st), &text))
                    .on_hover_text("无检验标准节点：直接修改手动状态并保存版本（Ctrl+Z 可撤销）")
                    .clicked()
                {
                    queue_action(
                        ui.ctx(),
                        OverviewAction::SetManualStatus {
                            node_id: node.node.id.clone(),
                            status: st,
                        },
                    );
                    ui.close();
                }
            }
        } else if ui
            .add(theme::menu_item(
                theme::Icon::SquareCheck,
                "打开并确认检验标准",
            ))
            .on_hover_text("有检验标准的节点状态由勾选自动推导，打开节点逐条确认达成情况")
            .clicked()
        {
            open_node(pending_modal, node);
            ui.close();
        }
        ui.separator();
        if ui
            .add(theme::menu_danger_item(theme::Icon::Trash, "删除节点…"))
            .clicked()
        {
            *pending_modal = Some(Modal::confirm_delete(DeleteTarget::RoadmapNode {
                category: node.category_index,
                task: node.task_index,
                node: node.node_index,
            }));
            ui.close();
        }
    });
}

/// 居中空态卡片：清除筛选 / 新建节点，占满预留高度居中显示。
fn draw_overview_empty(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    filter: &mut RoadmapFilter,
    pending_modal: &mut Option<Modal>,
    archived: bool,
    reserve_bottom: f32,
) {
    let avail_w = ui.available_width();
    let avail_h = (ui.available_height() - reserve_bottom).max(120.0);
    let (panel_rect, _) =
        ui.allocate_exact_size(egui::vec2(avail_w, avail_h), egui::Sense::hover());
    ui.painter()
        .rect_filled(panel_rect, theme::chrome_radius(8), theme::surface_sunk());
    ui.painter().rect_stroke(
        panel_rect,
        theme::chrome_radius(8),
        egui::Stroke::new(1.0, theme::border()),
        egui::StrokeKind::Inside,
    );
    let card_w = (panel_rect.width() - 32.0).min(460.0);
    let card_h = 168.0f32.min((panel_rect.height() - 20.0).max(96.0));
    let card_rect = egui::Rect::from_center_size(panel_rect.center(), egui::vec2(card_w, card_h));
    ui.painter()
        .rect_filled(card_rect, theme::chrome_radius(8), theme::surface());
    ui.painter().rect_stroke(
        card_rect,
        theme::chrome_radius(8),
        egui::Stroke::new(1.0, theme::border()),
        egui::StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(card_rect.shrink2(egui::vec2(18.0, 14.0)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(child.clip_rect().intersect(card_rect));
    child.vertical_centered(|ui| {
        ui.label(
            egui::RichText::new("当前筛选下没有节点")
                .size(15.0)
                .strong()
                .color(theme::text()),
        );
    });
    child.add_space(4.0);
    child.add(
        egui::Label::new(
            egui::RichText::new("可以清除筛选条件查看全部节点，或新建一条节点补充计划。")
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
        )
        .wrap(),
    );
    child.add_space(8.0);
    child.horizontal(|ui| {
        if ui
            .add(theme::secondary_icon_button(
                theme::Icon::SearchClear,
                "清除筛选",
            ))
            .clicked()
        {
            *filter = RoadmapFilter::default();
        }
        if !archived && theme::primary_icon_button(ui, theme::Icon::Plus, "新建节点").clicked()
        {
            if let Some((ci, ti)) = first_task_location(doc) {
                *pending_modal = Some(Modal::Node {
                    category: ci,
                    task: ti,
                    editing: None,
                    node: blank_node(),
                });
            } else if !doc.categories.is_empty() {
                *pending_modal = Some(Modal::RoadTask {
                    category: 0,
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
        }
    });
}

fn first_task_location(doc: &RoadmapDoc) -> Option<(usize, usize)> {
    doc.categories.iter().enumerate().find_map(|(ci, cat)| {
        if cat.tasks.is_empty() {
            None
        } else {
            Some((ci, 0))
        }
    })
}

#[derive(Clone, Copy)]
struct ShiftState {
    manuscript: i64,
    horizon: HorizonPreset,
    shift: i32,
}

fn read_shift(ctx: &egui::Context, key: egui::Id, manuscript: i64, horizon: HorizonPreset) -> i32 {
    ctx.data(|d| d.get_temp::<ShiftState>(key))
        .filter(|s| s.manuscript == manuscript && s.horizon == horizon)
        .map(|s| s.shift)
        .unwrap_or(0)
}

fn write_shift(
    ctx: &egui::Context,
    key: egui::Id,
    manuscript: i64,
    horizon: HorizonPreset,
    shift: i32,
) {
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            ShiftState {
                manuscript,
                horizon,
                shift,
            },
        )
    });
}

struct TimelineControlOutcome {
    shift_delta: i32,
    reset_shift: bool,
    horizon_changed: bool,
    jump_outside: bool,
}

#[derive(Clone, Copy)]
enum TimelineLegend {
    Gantt,
    Matrix { unassigned: usize, unplaced: usize },
}

/// 甘特 / 责任矩阵第 3 栏：左侧视野·刻度·时间窗平移，右侧「图例 + 分类下拉」贴右同栏。
/// 宽度充裕时严格左右单栏（互不重叠），窄屏时拆成上下两行；各子组按显式宽度参与整组换行。
#[allow(clippy::too_many_arguments)]
fn timeline_bar(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    filter: &mut RoadmapFilter,
    effective_filter: &RoadmapFilter,
    horizon: &mut HorizonPreset,
    granularity: &mut TimelineGranularity,
    range_label: &str,
    range_tip: &str,
    outside_count: usize,
    unplaced_refs: &[NodeRef<'_>],
    pending_modal: &mut Option<Modal>,
    legend: TimelineLegend,
    gantt_labels_toggle: Option<(egui::Id, bool)>,
) -> TimelineControlOutcome {
    let categories: Vec<(String, String)> = doc
        .categories
        .iter()
        .map(|c| (c.id.clone(), c.name.clone()))
        .collect();
    let legend_tip = match legend {
        TimelineLegend::Gantt => {
            "图例与口径说明\n· 菱形：节点到期里程碑；实心绿=已完成、实心蓝=进行中、实心红=逾期、空心深色=未开始、空心灰=未评\n· 淡虚线：同一任务首末节点参考跨度（非工期，也不代表依赖关系）\n· 落点按真实日期偏移，位置接近的节点聚合成计数徽标，单击展开完整列表；里程碑文字标签默认上下两排错开\n· 视野外 / 未排期节点不计入图上落点，可用左侧按钮跳转或查看"
                .to_string()
        }
        TimelineLegend::Matrix { unassigned, unplaced } => {
            let mut extra = String::new();
            if unassigned > 0 {
                extra.push_str(&format!(
                    "\n· 当前 {unassigned} 个节点未填责任人，已归入「未指派」行"
                ));
            }
            if unplaced > 0 || outside_count > 0 {
                extra.push_str(&format!(
                    "\n· 当前视野另有未填/非标准时间 {unplaced} 个、桶外 {outside_count} 个节点未计入格"
                ));
            }
            format!(
                "强度与口径说明\n· 格内数字为该时段内节点人次，底部色段为投入档位（0–4+）\n· 「主 m · 协 c」（窄格简写 m:c）表示主责 m 人次、协作 c 人次；主责 = 填报顺序首位责任人（可在节点弹窗调整顺序）\n· 只列出当前筛选下有节点的责任人；底行「时段人次（合计）」各时段之和等于总人次{extra}"
            )
        }
    };

    let hor_w = seg_labels_width(ui, &["自动", "1 年", "3 年", "5 年"]) + 28.0;
    let gran_w = seg_labels_width(ui, &["自动", "日", "月", "季", "半年", "年"]) + 28.0;
    let range_txt = range_label.replace(" – ", "–");
    let range_txt_w = ui
        .painter()
        .layout_no_wrap(range_txt, egui::FontId::proportional(12.0), theme::text())
        .size()
        .x;
    let mut range_w = range_txt_w + 3.0 * 26.0 + 32.0;
    if outside_count > 0 {
        range_w += ui
            .painter()
            .layout_no_wrap(
                format!("视野外 {outside_count}"),
                egui::FontId::proportional(12.5),
                theme::text(),
            )
            .size()
            .x
            + 22.0;
    }
    if !unplaced_refs.is_empty() {
        range_w += ui
            .painter()
            .layout_no_wrap(
                format!("未排期 {}", unplaced_refs.len()),
                egui::FontId::proportional(12.5),
                theme::text(),
            )
            .size()
            .x
            + 22.0;
    }
    let left_est = hor_w + gran_w + range_w + 26.0;
    let labels_w = if gantt_labels_toggle.is_some() {
        seg_labels_width(ui, &["标签"]) + 16.0
    } else {
        0.0
    };
    let left_est = left_est + labels_w;
    let right_w = legend_right_w(ui, legend);

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let avail_w = ui.available_width();
        if avail_w >= left_est + right_w
            && let Some((band, l_rect, r_rect)) = split_band_rects(ui, 280.0, right_w, TOOL_H)
        {
            let outcome = {
                let mut l_ui = band_child_ui(ui, l_rect);
                l_ui.spacing_mut().item_spacing.x = 10.0;
                render_tl_left_groups(
                    &mut l_ui,
                    horizon,
                    granularity,
                    range_label,
                    range_tip,
                    outside_count,
                    unplaced_refs,
                    pending_modal,
                    false,
                    (hor_w, gran_w, range_w, labels_w),
                    gantt_labels_toggle,
                )
            };
            {
                let mut r_ui = band_right_child_ui(ui, r_rect);
                r_ui.spacing_mut().item_spacing.x = 4.0;
                render_legend_category_rtl(&mut r_ui, filter, &categories, legend, &legend_tip);
            }
            ui.advance_cursor_after_rect(band);
            ui.add_space(3.0);
            return outcome;
        }

        let outcome = ui
            .horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 4.0);
                ui.spacing_mut().interact_size.y = TOOL_H;
                render_tl_left_groups(
                    ui,
                    horizon,
                    granularity,
                    range_label,
                    range_tip,
                    outside_count,
                    unplaced_refs,
                    pending_modal,
                    true,
                    (hor_w, gran_w, range_w, labels_w),
                    gantt_labels_toggle,
                )
            })
            .inner;
        if let Some((band, l_rect, r_rect)) = split_band_rects(ui, 0.0, right_w, TOOL_H) {
            if avail_w < 1080.0
                && let TimelineLegend::Gantt = legend
                && let Some(text) = filter_summary(doc, effective_filter, RoadmapView::Gantt)
            {
                let mut l_ui = band_child_ui(ui, l_rect);
                small_caption(&mut l_ui, &text);
            }
            {
                let mut r_ui = band_right_child_ui(ui, r_rect);
                r_ui.spacing_mut().item_spacing.x = 4.0;
                render_legend_category_rtl(&mut r_ui, filter, &categories, legend, &legend_tip);
            }
            ui.advance_cursor_after_rect(band);
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                ui.spacing_mut().interact_size.y = TOOL_H;
                category_filter_dropdown(ui, filter, &categories, 108.0);
                render_legend_ltr_inline(ui, legend);
            });
        }
        ui.add_space(3.0);
        outcome
    })
    .inner
}

fn run_tl_sub(ui: &mut egui::Ui, w: f32, atomic: bool, add: impl FnOnce(&mut egui::Ui)) {
    if atomic {
        ui.allocate_ui_with_layout(
            egui::vec2(w, TOOL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().interact_size.y = TOOL_H;
                add(ui);
            },
        );
    } else {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().interact_size.y = TOOL_H;
            add(ui);
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_tl_left_groups(
    ui: &mut egui::Ui,
    horizon: &mut HorizonPreset,
    granularity: &mut TimelineGranularity,
    range_label: &str,
    range_tip: &str,
    outside_count: usize,
    unplaced_refs: &[NodeRef<'_>],
    pending_modal: &mut Option<Modal>,
    atomic: bool,
    widths: (f32, f32, f32, f32),
    gantt_labels_toggle: Option<(egui::Id, bool)>,
) -> TimelineControlOutcome {
    let mut outcome = TimelineControlOutcome {
        shift_delta: 0,
        reset_shift: false,
        horizon_changed: false,
        jump_outside: false,
    };

    run_tl_sub(ui, widths.0, atomic, |ui| {
        small_caption(ui, "视野");
        compact_segmented(ui, |ui| {
            for (value, short) in [
                (HorizonPreset::Auto, "自动"),
                (HorizonPreset::Year1, "1 年"),
                (HorizonPreset::Year3, "3 年"),
                (HorizonPreset::Year5, "5 年"),
            ] {
                if compact_selected_label(ui, *horizon == value, short)
                    .on_hover_text(format!("切换视野：{}", value.label()))
                    .clicked()
                    && *horizon != value
                {
                    *horizon = value;
                    if value != HorizonPreset::Auto && *granularity == TimelineGranularity::Day {
                        *granularity = TimelineGranularity::Auto;
                    }
                    outcome.horizon_changed = true;
                    outcome.reset_shift = true;
                }
            }
        });
    });

    run_tl_sub(ui, widths.1, atomic, |ui| {
        small_caption(ui, "刻度");
        compact_segmented(ui, |ui| {
            for (value, short) in [
                (TimelineGranularity::Auto, "自动"),
                (TimelineGranularity::Day, "日"),
                (TimelineGranularity::Month, "月"),
                (TimelineGranularity::Quarter, "季"),
                (TimelineGranularity::HalfYear, "半年"),
                (TimelineGranularity::Year, "年"),
            ] {
                if compact_selected_label(ui, *granularity == value, short)
                    .on_hover_text(if value == TimelineGranularity::Day {
                        "时间刻度：按日（每列 1 天，窗口最长 62 天，前后段按月平移）".to_string()
                    } else {
                        format!("时间刻度：{}", value.label())
                    })
                    .clicked()
                    && *granularity != value
                {
                    *granularity = value;
                    outcome.reset_shift = true;
                    if value == TimelineGranularity::Day && *horizon != HorizonPreset::Auto {
                        *horizon = HorizonPreset::Auto;
                        outcome.horizon_changed = true;
                    }
                }
            }
        });
    });

    if let Some((labels_key, cur_labels)) = gantt_labels_toggle {
        run_tl_sub(ui, widths.3, atomic, |ui| {
            if compact_selected_label(ui, cur_labels, "标签")
                .on_hover_text("显示 / 隐藏里程碑文字标签（开启时按上下两排错开避免重叠）")
                .clicked()
            {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(labels_key, !cur_labels));
            }
        });
    }

    run_tl_sub(ui, widths.2, atomic, |ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(range_label.replace(" – ", "–"))
                    .size(theme::font_sizes::SMALL)
                    .strong()
                    .color(theme::text()),
            )
            .wrap_mode(egui::TextWrapMode::Extend),
        )
        .on_hover_text(range_tip);
        let step_months = if *granularity == TimelineGranularity::Day {
            1
        } else {
            12
        };
        if tool_icon_button(
            ui,
            theme::Icon::ChevronLeft,
            "前一段",
            if *granularity == TimelineGranularity::Day {
                "窗口向前平移 1 个月"
            } else {
                "窗口向前平移 12 个月"
            },
        )
        .clicked()
        {
            outcome.shift_delta = -step_months;
        }
        if tool_icon_button(
            ui,
            theme::Icon::ChevronRight,
            "后一段",
            if *granularity == TimelineGranularity::Day {
                "窗口向后平移 1 个月"
            } else {
                "窗口向后平移 12 个月"
            },
        )
        .clicked()
        {
            outcome.shift_delta = step_months;
        }
        if tool_icon_button(ui, theme::Icon::Refresh, "复位", "回到未平移的初始窗口").clicked()
        {
            outcome.reset_shift = true;
        }

        if outside_count > 0
            && mini_action(ui, &format!("视野外 {outside_count}"))
                .on_hover_text("有节点的到期月不在当前视野桶内；点击跳到最早未显示节点所在区间")
                .clicked()
        {
            outcome.jump_outside = true;
        }
        if !unplaced_refs.is_empty() {
            let btn = ui
                .scope(|ui| {
                    ui.spacing_mut().button_padding = egui::vec2(6.0, 2.0);
                    ui.add(
                        egui::Button::new(
                            egui::RichText::new(format!("未排期 {}", unplaced_refs.len()))
                                .size(12.5)
                                .color(theme::text()),
                        )
                        .fill(theme::surface())
                        .stroke(egui::Stroke::new(1.0, theme::border()))
                        .corner_radius(theme::chrome_radius(6))
                        .min_size(egui::vec2(0.0, 26.0)),
                    )
                })
                .inner
                .on_hover_text("查看未排期或时间标记非标准日期的节点");
            btn.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    ui.is_enabled(),
                    format!("未排期 {} 个", unplaced_refs.len()),
                )
            });
            egui::Popup::menu(&btn).width(340.0).show(|ui| {
                ui.set_min_width(300.0);
                ui.label(
                    egui::RichText::new("未排期或时间标记非标准日期的节点")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                );
                egui::ScrollArea::vertical()
                    .id_salt("road_unplaced_popup_list")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for nr in unplaced_refs.iter() {
                            let raw_due = if nr.node.due_date.trim().is_empty() {
                                "未填时间".to_string()
                            } else {
                                nr.node.due_date.trim().to_string()
                            };
                            let text = format!(
                                "{} · {}.{} {}",
                                raw_due,
                                nr.task.code.trim(),
                                nr.node_index + 1,
                                timeline::truncate_with_ellipsis(nr.node.name.trim(), 180.0, |s| s
                                    .chars()
                                    .count()
                                    as f32
                                    * 12.0,)
                            );
                            let full = format!(
                                "{}\n{} / {} · {raw_due}",
                                nr.node.name.trim(),
                                nr.category.name.trim(),
                                nr.task.name.trim()
                            );
                            if ui
                                .add_sized(
                                    egui::vec2(ui.available_width(), 28.0),
                                    theme::menu_item(theme::Icon::Calendar, &text),
                                )
                                .on_hover_text(full)
                                .clicked()
                            {
                                open_node(pending_modal, nr);
                                ui.close();
                            }
                        }
                    });
            });
        }
    });

    outcome
}

fn render_legend_category_rtl(
    ui: &mut egui::Ui,
    filter: &mut RoadmapFilter,
    categories: &[(String, String)],
    legend: TimelineLegend,
    legend_tip: &str,
) {
    ui.spacing_mut().interact_size.y = TOOL_H;
    ui.spacing_mut().item_spacing.x = 4.0;
    // 右槽 RTL：最右为「分类」下拉，向左依次为图例说明与图例项（每项为单个 LTR 绘制控件，图标恒在左）。
    category_filter_dropdown(ui, filter, categories, 112.0);
    let _ = tool_icon_button(
        ui,
        theme::Icon::Ellipsis,
        "图例说明",
        legend_tip.to_string(),
    );
    match legend {
        TimelineLegend::Gantt => {
            for st in [
                NodeStatus::None,
                NodeStatus::Delayed,
                NodeStatus::Todo,
                NodeStatus::Doing,
                NodeStatus::Done,
            ] {
                paint_gantt_legend_item(ui, st);
            }
        }
        TimelineLegend::Matrix { .. } => {
            for (level, count_for) in [(4, 4usize), (3, 3), (2, 2), (1, 1), (0, 0)] {
                paint_matrix_legend_item(ui, level, count_for);
            }
            small_caption(ui, "强度");
        }
    }
}

fn paint_gantt_legend_item(ui: &mut egui::Ui, status: NodeStatus) {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(status.label().to_string(), font, theme::text());
    let w = galley.size().x + 20.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 22.0), egui::Sense::hover());
    let cy = rect.center().y;
    paint_diamond(ui.painter(), egui::pos2(rect.left() + 8.0, cy), 6.0, status);
    ui.painter().galley(
        egui::pos2(rect.left() + 16.0, cy - galley.size().y / 2.0),
        galley,
        theme::text(),
    );
    resp.on_hover_text(status.label());
}

fn paint_matrix_legend_item(ui: &mut egui::Ui, level: usize, count_for: usize) {
    let label = match level {
        0 => "0",
        1 => "1",
        2 => "2",
        3 => "3",
        _ => "4+",
    };
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, theme::text());
    let w = galley.size().x + 31.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 22.0), egui::Sense::hover());
    let swatch = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - 7.0),
        egui::vec2(24.0, 14.0),
    );
    paint_intensity_swatch(ui.painter(), swatch, count_for);
    ui.painter().galley(
        egui::pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0),
        galley,
        theme::text(),
    );
}

fn render_legend_ltr_inline(ui: &mut egui::Ui, legend: TimelineLegend) {
    match legend {
        TimelineLegend::Gantt => {
            for st in [
                NodeStatus::Done,
                NodeStatus::Doing,
                NodeStatus::Todo,
                NodeStatus::Delayed,
                NodeStatus::None,
            ] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    paint_status_marker(ui, st);
                    ui.label(
                        egui::RichText::new(st.label())
                            .size(12.0)
                            .color(theme::text()),
                    );
                });
            }
        }
        TimelineLegend::Matrix { .. } => {
            small_caption(ui, "强度");
            for (level, count_for) in [(0, 0usize), (1, 1), (2, 2), (3, 3), (4, 4)] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    draw_intensity_sample(ui, count_for);
                    let label = match level {
                        0 => "0",
                        1 => "1",
                        2 => "2",
                        3 => "3",
                        _ => "4+",
                    };
                    ui.label(egui::RichText::new(label).size(12.0).color(theme::text()));
                });
            }
        }
    }
}

fn small_caption(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
        )
        .wrap_mode(egui::TextWrapMode::Extend),
    );
}

fn mini_action(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = egui::vec2(6.0, 2.0);
        ui.add(
            egui::Button::new(egui::RichText::new(label).size(12.5).color(theme::text()))
                .fill(theme::surface())
                .stroke(egui::Stroke::new(1.0, theme::border()))
                .corner_radius(theme::chrome_radius(6))
                .min_size(egui::vec2(0.0, 26.0)),
        )
    })
    .inner
}

fn paint_status_marker(ui: &mut egui::Ui, status: NodeStatus) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    paint_diamond(ui.painter(), rect.center(), 5.5, status);
}

pub(super) fn paint_diamond(
    painter: &egui::Painter,
    center: egui::Pos2,
    half: f32,
    status: NodeStatus,
) {
    let cx = center.x;
    let cy = center.y;
    let pts = vec![
        egui::pos2(cx, cy - half),
        egui::pos2(cx + half, cy),
        egui::pos2(cx, cy + half),
        egui::pos2(cx - half, cy),
    ];
    let fg = status_color(status);
    let filled = matches!(
        status,
        NodeStatus::Doing | NodeStatus::Done | NodeStatus::Delayed
    );
    let (fill, stroke) = if filled {
        (fg, egui::Stroke::new(1.0, theme::surface()))
    } else {
        (theme::surface(), egui::Stroke::new(1.7, fg))
    };
    painter.add(egui::Shape::convex_polygon(pts, fill, stroke));
}

fn legend_right_w(ui: &egui::Ui, legend: TimelineLegend) -> f32 {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let measure = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_string(), font.clone(), theme::text())
            .size()
            .x
    };
    let mut w = 26.0 + 112.0 + 34.0;
    match legend {
        TimelineLegend::Gantt => {
            for st in [
                NodeStatus::Done,
                NodeStatus::Doing,
                NodeStatus::Todo,
                NodeStatus::Delayed,
                NodeStatus::None,
            ] {
                w += measure(st.label()) + 24.0;
            }
        }
        TimelineLegend::Matrix { .. } => {
            w += measure("强度") + 8.0;
            for label in ["0", "1", "2", "3", "4+"] {
                w += 31.0 + measure(label) + 4.0;
            }
        }
    }
    w
}

/// 在时间轴上方或表头 Area 内绘制年份带与桶标签（调用前已设置好裁剪矩形）。
fn paint_timeline_axis(ui: &egui::Ui, x_tl: f32, y_top: f32, header_h: f32, model: &TimelineModel) {
    let painter = ui.painter();
    let clip = ui.clip_rect();
    let top_band_h = 23.0f32;
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);

    if model.unit == TimelineGranularity::Day {
        for (s, e, year, month) in timeline::month_bands(&model.buckets) {
            let bx0 = x_tl + s as f32 * model.bucket_w;
            let bx1 = x_tl + e as f32 * model.bucket_w;
            if bx1 < clip.left() || bx0 > clip.right() {
                continue;
            }
            let max_text_w = ((bx1 - bx0) - 8.0).max(8.0);
            let label = timeline::truncate_with_ellipsis(
                &format!("{year}年{month}月"),
                max_text_w,
                |s| {
                    painter
                        .layout_no_wrap(s.to_string(), font.clone(), theme::text())
                        .size()
                        .x
                },
            );
            painter.text(
                egui::pos2(
                    ((bx0.max(clip.left())) + (bx1.min(clip.right()))) / 2.0,
                    y_top + top_band_h / 2.0,
                ),
                egui::Align2::CENTER_CENTER,
                label,
                font.clone(),
                theme::text(),
            );
            if s > 0 {
                painter.line_segment(
                    [egui::pos2(bx0, y_top), egui::pos2(bx0, y_top + top_band_h)],
                    egui::Stroke::new(1.0, theme::border_strong()),
                );
            }
        }
        painter.line_segment(
            [
                egui::pos2(clip.left(), y_top + top_band_h),
                egui::pos2(clip.right(), y_top + top_band_h),
            ],
            egui::Stroke::new(1.0, theme::border()),
        );
    } else if model.unit != TimelineGranularity::Year {
        for (s, e, year) in timeline::year_bands(&model.buckets) {
            let bx0 = x_tl + s as f32 * model.bucket_w;
            let bx1 = x_tl + e as f32 * model.bucket_w;
            if bx1 < clip.left() || bx0 > clip.right() {
                continue;
            }
            let max_text_w = ((bx1 - bx0) - 8.0).max(8.0);
            let label = timeline::truncate_with_ellipsis(&format!("{year} 年"), max_text_w, |s| {
                painter
                    .layout_no_wrap(s.to_string(), font.clone(), theme::text())
                    .size()
                    .x
            });
            painter.text(
                egui::pos2(
                    ((bx0.max(clip.left())) + (bx1.min(clip.right()))) / 2.0,
                    y_top + top_band_h / 2.0,
                ),
                egui::Align2::CENTER_CENTER,
                label,
                font.clone(),
                theme::text(),
            );
            if s > 0 {
                painter.line_segment(
                    [egui::pos2(bx0, y_top), egui::pos2(bx0, y_top + top_band_h)],
                    egui::Stroke::new(1.0, theme::border()),
                );
            }
        }
        painter.line_segment(
            [
                egui::pos2(clip.left(), y_top + top_band_h),
                egui::pos2(clip.right(), y_top + top_band_h),
            ],
            egui::Stroke::new(1.0, theme::border()),
        );
    }

    for (bi, bucket) in model.buckets.iter().enumerate() {
        let bx0 = x_tl + bi as f32 * model.bucket_w;
        let bx1 = bx0 + model.bucket_w;
        if bx1 < clip.left() || bx0 > clip.right() {
            continue;
        }
        let label = TimelineModel::select_bucket_label(
            model.unit,
            bucket,
            (model.bucket_w - 6.0).max(4.0),
            |s| {
                painter
                    .layout_no_wrap(s.to_string(), font.clone(), theme::text())
                    .size()
                    .x
            },
        );
        let center_y = if model.unit == TimelineGranularity::Year {
            y_top + header_h / 2.0
        } else {
            y_top + top_band_h + (header_h - top_band_h) / 2.0
        };
        painter.text(
            egui::pos2((bx0 + bx1) / 2.0, center_y),
            egui::Align2::CENTER_CENTER,
            label,
            font.clone(),
            theme::text(),
        );
        if bi > 0 {
            let prev = model.buckets[bi - 1].start;
            let is_year_edge = prev.year() != bucket.start.year()
                || (model.unit == TimelineGranularity::Day && prev.month() != bucket.start.month());
            painter.line_segment(
                [
                    egui::pos2(
                        bx0,
                        if is_year_edge {
                            y_top
                        } else {
                            y_top + top_band_h
                        },
                    ),
                    egui::pos2(bx0, y_top + header_h),
                ],
                egui::Stroke::new(
                    if is_year_edge { 1.5 } else { 1.0 },
                    if is_year_edge {
                        theme::border_strong()
                    } else {
                        theme::border()
                    },
                ),
            );
        }
    }
}

fn draw_dashed_hline(painter: &egui::Painter, y: f32, x1: f32, x2: f32, color: egui::Color32) {
    if x2 <= x1 {
        return;
    }
    let mut x = x1;
    while x < x2 {
        let end = (x + 4.0).min(x2);
        painter.line_segment(
            [egui::pos2(x, y), egui::pos2(end, y)],
            egui::Stroke::new(1.0, color),
        );
        x += 7.0;
    }
}

// placeholder

// ───────────────────────────── 战略全景（甘特） ─────────────────────────────

/// 计算把窗口平移到包含 `target` 日期所需的 `shift` 步数（日刻度为月步长，其余为月）。
fn shift_for_target_date(
    filter: &RoadmapFilter,
    horizon: HorizonPreset,
    granularity: TimelineGranularity,
    refs_minmax: Option<(NaiveDate, NaiveDate)>,
    target: NaiveDate,
) -> i32 {
    let (base_start, _, _) =
        timeline::resolve_window(filter, horizon, granularity, refs_minmax, today_date(), 0);
    let mut guess = timeline::months_between(base_start, target);
    for _ in 0..24 {
        let (ws, we, _) = timeline::resolve_window(
            filter,
            horizon,
            granularity,
            refs_minmax,
            today_date(),
            guess,
        );
        if target >= ws && target < we {
            break;
        }
        if target < ws {
            guess -= 1;
        } else {
            guess += 1;
        }
    }
    guess
}

fn paint_task_code_and_name(ui: &egui::Ui, rect: egui::Rect, code: &str, name: &str) {
    let code_font = grid::font_ui(12.5);
    let name_font = grid::font_h1(13.0);
    let lh = grid::line_height_of(&name_font);
    let mut job = egui::text::LayoutJob::default();
    if !code.trim().is_empty() {
        job.append(
            &format!("{}  ", code.trim()),
            0.0,
            egui::text::TextFormat {
                font_id: code_font,
                color: theme::text_soft(),
                line_height: Some(lh),
                ..Default::default()
            },
        );
    }
    job.append(
        name.trim(),
        0.0,
        egui::text::TextFormat {
            font_id: name_font,
            color: theme::text(),
            line_height: Some(lh),
            ..Default::default()
        },
    );
    job.wrap.max_width = (rect.width() - 14.0).max(16.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    let pos = egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(pos, galley, theme::text());
}

#[allow(clippy::too_many_arguments)]
fn gantt_view(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    filter: &mut RoadmapFilter,
    effective_filter: &RoadmapFilter,
    horizon: &mut HorizonPreset,
    granularity: &mut TimelineGranularity,
    date_granularity: DateGranularity,
    page: &mut usize,
    selected_task: &mut Option<String>,
    pending_modal: &mut Option<Modal>,
    archived: bool,
    manuscript_id: i64,
) {
    // 筛选签名变化时重置页码。
    let sig_key = egui::Id::unique(("road_gantt_filter_sig", manuscript_id));
    let sig = format!("{effective_filter:?}");
    let prev_sig = ui.ctx().data(|d| d.get_temp::<String>(sig_key));
    if prev_sig.as_deref() != Some(sig.as_str()) {
        *page = 0;
        ui.ctx().data_mut(|d| d.insert_temp(sig_key, sig));
    }

    let refs = collect_refs(doc, effective_filter);
    let all_rows = collect_gantt_tasks(doc, effective_filter);
    let unplaced_refs: Vec<NodeRef<'_>> = refs
        .iter()
        .copied()
        .filter(|n| node_due(n.node).is_none())
        .collect();

    let shift_key = egui::Id::unique(("road_gantt_window_shift", manuscript_id));
    let mut shift = read_shift(ui.ctx(), shift_key, manuscript_id, *horizon);
    let view_w = ui.available_width();
    let task_w = if view_w < 960.0 {
        190.0
    } else if view_w < 1400.0 {
        240.0
    } else {
        280.0
    };
    let timeline_view_w = (view_w - task_w - 14.0).max(160.0);

    let build_model =
        |filter: &RoadmapFilter, shift_val: i32, h: HorizonPreset, g: TimelineGranularity| {
            let (start, end, notice) = timeline::resolve_window(
                filter,
                h,
                g,
                refs_due_minmax(&refs),
                today_date(),
                shift_val,
            );
            let model = TimelineModel::new(start, end, g, timeline_view_w);
            let outside = refs
                .iter()
                .filter(|n| node_due(n.node).is_some_and(|d| model.bucket_index_of(d).is_none()))
                .count();
            (model, notice, outside)
        };

    let (preview_model, _, outside_preview) =
        build_model(effective_filter, shift, *horizon, *granularity);
    let labels_key = egui::Id::unique(("road_gantt_labels_on", manuscript_id));
    let auto_labels_on = preview_model.window_months() <= 18 || preview_model.bucket_w >= 44.0;
    let labels_on_pre = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(labels_key))
        .unwrap_or(auto_labels_on);
    let range_label = timeline::window_range_label(&preview_model);
    let range_tip = if preview_model.unit == TimelineGranularity::Day {
        format!(
            "当前窗口 {} 至 {}（共 {} 天）；刻度：日（每列 1 天，节点按真实日期落点）",
            week::format_date(preview_model.first_start()),
            week::format_date(preview_model.last_inclusive()),
            preview_model.window_days()
        )
    } else {
        format!(
            "当前窗口 {} 起 {} 个月；刻度：{}（节点按真实日期在桶内偏移）",
            timeline::date_cn(preview_model.first_start()),
            preview_model.window_months(),
            preview_model.unit.label()
        )
    };
    let outcome = timeline_bar(
        ui,
        doc,
        filter,
        effective_filter,
        horizon,
        granularity,
        &range_label,
        &range_tip,
        outside_preview,
        &unplaced_refs,
        pending_modal,
        TimelineLegend::Gantt,
        Some((labels_key, labels_on_pre)),
    );
    let labels_on = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(labels_key))
        .unwrap_or(labels_on_pre);
    if outcome.horizon_changed || outcome.reset_shift {
        shift = 0;
        *page = 0;
    }
    shift += outcome.shift_delta;

    let (mut model, mut notice, _) = build_model(effective_filter, shift, *horizon, *granularity);
    if outcome.jump_outside {
        // 找最早一个视野外节点日期并跳到它所在区间。
        let mut outside_dates: Vec<NaiveDate> = refs
            .iter()
            .filter_map(|n| node_due(n.node))
            .filter(|d| model.bucket_index_of(*d).is_none())
            .collect();
        outside_dates.sort();
        if let Some(target_d) = outside_dates.first().copied() {
            shift = shift_for_target_date(
                effective_filter,
                *horizon,
                *granularity,
                refs_due_minmax(&refs),
                target_d,
            );
            let (rebuilt_model, rebuilt_notice, _) =
                build_model(effective_filter, shift, *horizon, *granularity);
            model = rebuilt_model;
            notice = rebuilt_notice;
        }
    }
    write_shift(ui.ctx(), shift_key, manuscript_id, *horizon, shift);

    if let Some(note_text) = &notice {
        ui.add(
            egui::Label::new(
                egui::RichText::new(note_text)
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text()),
            )
            .wrap(),
        )
        .on_hover_text(note_text.as_str());
    }
    ui.add_space(4.0);

    if all_rows.is_empty() {
        draw_overview_empty(ui, doc, filter, pending_modal, archived, 38.0);
        draw_fixed_pager(ui, page, 0, GANTT_PAGE_SIZE);
        return;
    }

    let pages = all_rows.len().div_ceil(GANTT_PAGE_SIZE).max(1);
    *page = (*page).min(pages - 1);
    let start_idx = *page * GANTT_PAGE_SIZE;
    let end_idx = (start_idx + GANTT_PAGE_SIZE).min(all_rows.len());
    let page_rows = &all_rows[start_idx..end_idx];

    let mut lines: Vec<GanttLine> = Vec::new();
    let mut last_ci: Option<usize> = None;
    let mut y_off = 0.0f32;
    let task_row_h = if labels_on {
        GANTT_ROW_H
    } else {
        GANTT_COMPACT_ROW_H
    };
    for (page_idx, row) in page_rows.iter().enumerate() {
        if last_ci != Some(row.category_index) {
            last_ci = Some(row.category_index);
            let cat = &doc.categories[row.category_index];
            let matching_tasks_in_cat = all_rows
                .iter()
                .filter(|r| r.category_index == row.category_index)
                .count();
            let matching_nodes_in_cat = refs
                .iter()
                .filter(|n| n.category_index == row.category_index)
                .count();
            let label = format!(
                "{} · {matching_tasks_in_cat} 项任务 · {matching_nodes_in_cat} 个节点",
                cat.name.trim()
            );
            lines.push(GanttLine::Band {
                label,
                y_off,
                h: GANTT_BAND_H,
            });
            y_off += GANTT_BAND_H;
        }
        lines.push(GanttLine::Task {
            row_idx: page_idx,
            y_off,
            h: task_row_h,
        });
        y_off += task_row_h;
    }

    let body_h = y_off;
    let content_w = task_w + model.total_w;
    let content_h = GANTT_HEADER_H + body_h;
    let pager_h = 34.0;
    // 表体高度按完整行前缀收口：底部落在组条/任务行边界上，不切半行文字；并为横向滚动条预留精确厚度。
    let bar_use = ui.spacing().scroll.allocated_width();
    let raw_avail_h = ui.available_height();
    let max_body_rows_h = (raw_avail_h - pager_h - 4.0 - GANTT_HEADER_H - bar_use - 4.0)
        .max(GANTT_BAND_H + task_row_h);
    let mut fit_body_h = 0.0f32;
    for line in &lines {
        let h = line.height();
        if fit_body_h + h > max_body_rows_h + 0.5 && fit_body_h > 0.0 {
            break;
        }
        fit_body_h += h;
        if fit_body_h > max_body_rows_h + 0.5 {
            break;
        }
    }
    let fit_content_h = GANTT_HEADER_H + fit_body_h;
    let panel_h = (fit_content_h + bar_use + 4.0)
        .min((raw_avail_h - pager_h - 4.0).max(GANTT_HEADER_H + 60.0));

    let left_row_parts = |row_screen: egui::Rect,
                          has_nodes: bool,
                          unplaced_n: usize|
     -> (
        egui::Rect,
        egui::Rect,
        Option<egui::Rect>,
        Option<egui::Rect>,
    ) {
        let top_pad = ((row_screen.height() - 50.0) * 0.5).max(4.0);
        let title_top = row_screen.top() + top_pad;
        let sub_top = title_top + 26.0;
        let title_rect = egui::Rect::from_min_max(
            egui::pos2(row_screen.left(), title_top),
            egui::pos2(row_screen.right() - 6.0, title_top + 24.0),
        );
        if !has_nodes {
            let text_rect = egui::Rect::from_min_max(
                egui::pos2(row_screen.left(), sub_top),
                egui::pos2(row_screen.right() - 92.0, sub_top + 20.0),
            );
            let btn = if archived {
                None
            } else {
                Some(egui::Rect::from_min_size(
                    egui::pos2(row_screen.right() - 86.0, sub_top - 1.0),
                    egui::vec2(78.0, 22.0),
                ))
            };
            (title_rect, text_rect, btn, None)
        } else {
            let btn_reserve = if unplaced_n == 0 { 0.0 } else { 76.0 };
            let sub_rect = egui::Rect::from_min_max(
                egui::pos2(row_screen.left(), sub_top),
                egui::pos2(row_screen.right() - 8.0 - btn_reserve, sub_top + 20.0),
            );
            let unplaced_btn = if unplaced_n > 0 {
                Some(egui::Rect::from_min_size(
                    egui::pos2(row_screen.right() - btn_reserve - 4.0, sub_top),
                    egui::vec2((btn_reserve - 4.0).max(44.0), 21.0),
                ))
            } else {
                None
            };
            (title_rect, sub_rect, None, unplaced_btn)
        }
    };

    let mut canvas_min = egui::Pos2::ZERO;
    #[cfg(test)]
    let mut test_gantt_label_rows: Vec<(egui::Rect, Vec<egui::Rect>)> = Vec::new();
    let out = egui::ScrollArea::both()
        .id_salt(("roadmap_gantt_scroll", manuscript_id))
        .max_height(panel_h)
        .min_scrolled_height(0.0)
        .auto_shrink([false, false])
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(content_w, content_h));
            ui.set_width(content_w);
            let (canvas, _) =
                ui.allocate_exact_size(egui::vec2(content_w, content_h), egui::Sense::hover());
            canvas_min = canvas.min;
            let origin = canvas.min;
            let clip = ui.clip_rect();
            let x_tl = origin.x + task_w;
            let view_bottom = canvas.bottom();

            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    origin,
                    egui::pos2(canvas.right(), origin.y + GANTT_HEADER_H),
                ),
                0.0,
                theme::surface_sunk(),
            );
            ui.painter().rect_filled(
                egui::Rect::from_min_max(origin, egui::pos2(x_tl, view_bottom)),
                0.0,
                theme::surface(),
            );
            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x_tl, origin.y + GANTT_HEADER_H),
                    egui::pos2(canvas.right(), view_bottom),
                ),
                0.0,
                theme::surface(),
            );

            // 时间轴网格竖线（跳过视野外列，年界加粗贯通）。
            for (bi, bucket) in model.buckets.iter().enumerate() {
                let bx = x_tl + bi as f32 * model.bucket_w;
                if bx < clip.left() - 1.0 || bx > clip.right() + 1.0 {
                    continue;
                }
                let is_year_edge = bi > 0
                    && (model.buckets[bi - 1].start.year() != bucket.start.year()
                        || (model.unit == TimelineGranularity::Day
                            && model.buckets[bi - 1].start.month() != bucket.start.month()));
                ui.painter().line_segment(
                    [
                        egui::pos2(bx, origin.y + GANTT_HEADER_H),
                        egui::pos2(bx, view_bottom),
                    ],
                    egui::Stroke::new(
                        if is_year_edge { 1.5 } else { 1.0 },
                        if is_year_edge {
                            theme::border_strong()
                        } else {
                            theme::border()
                        },
                    ),
                );
            }

            let vis_timeline = egui::Rect::from_min_max(
                egui::pos2(x_tl, origin.y + GANTT_HEADER_H),
                egui::pos2(canvas.right(), canvas.bottom()),
            )
            .intersect(clip);

            for line in &lines {
                let y0 = origin.y + GANTT_HEADER_H + line.y_off();
                let y1 = y0 + line.height();
                if y1 < clip.top() || y0 > clip.bottom() {
                    continue;
                }
                match line {
                    GanttLine::Band { .. } => {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(origin.x, y0),
                                egui::pos2(canvas.right(), y1),
                            ),
                            0.0,
                            theme::surface_sunk(),
                        );
                        ui.painter().line_segment(
                            [egui::pos2(x_tl, y1), egui::pos2(canvas.right(), y1)],
                            egui::Stroke::new(1.0, theme::border()),
                        );
                    }
                    GanttLine::Task { row_idx, .. } => {
                        let row = &page_rows[*row_idx];
                        let task = &doc.categories[row.category_index].tasks[row.task_index];
                        ui.painter().rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(x_tl, y0),
                                egui::pos2(canvas.right(), y1),
                            ),
                            0.0,
                            theme::surface(),
                        );
                        let cy = (y0 + y1) / 2.0;
                        let mut points: Vec<(f32, usize)> = Vec::new();
                        for &ni in &row.node_indices {
                            let Some(d) = node_due(&task.nodes[ni]) else {
                                continue;
                            };
                            if let Some(rel_x) = model.relative_x_of(d) {
                                points.push((rel_x, ni));
                            }
                        }
                        points.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                        if points.len() >= 2 {
                            let first_x = x_tl + points.first().unwrap().0;
                            let last_x = x_tl + points.last().unwrap().0;
                            if last_x - first_x >= 8.0 {
                                let subtle = mix_color(theme::surface(), theme::text_soft(), 0.28);
                                draw_dashed_hline(ui.painter(), cy, first_x, last_x, subtle);
                            }
                        }
                        let clusters = timeline::layout_gantt_clusters(&points);
                        for cluster in &clusters {
                            let hit_rect = cluster.hit_rect(x_tl, cy);
                            if !hit_rect.intersects(vis_timeline) {
                                continue;
                            }
                            draw_gantt_cluster(
                                ui,
                                &hit_rect,
                                task,
                                row.category_index,
                                row.task_index,
                                cluster,
                                date_granularity,
                                pending_modal,
                                archived,
                            );
                        }
                        if labels_on {
                            let mut label_items: Vec<(f32, String, String)> =
                                Vec::with_capacity(clusters.len());
                            for cluster in &clusters {
                                let first_node = &task.nodes[cluster.members[0]];
                                let due = node_due(first_node);
                                let (full, compact) = if cluster.members.len() == 1 {
                                    let prefix: String =
                                        first_node.name.trim().chars().take(6).collect();
                                    match due {
                                        Some(d) if model.unit == TimelineGranularity::Day => (
                                            format!("{}月{}日·{}", d.month(), d.day(), prefix),
                                            format!("{}日", d.day()),
                                        ),
                                        Some(d) => (
                                            format!("{}月·{}", d.month(), prefix),
                                            format!("{}月", d.month()),
                                        ),
                                        None => (prefix.clone(), prefix),
                                    }
                                } else {
                                    let m = due.map(|d| d.month()).unwrap_or(1);
                                    (
                                        format!("{m}月·{}个节点", cluster.members.len()),
                                        format!("{m}月·{}", cluster.members.len()),
                                    )
                                };
                                label_items.push((cluster.center_x, full, compact));
                            }
                            let lane_tops = timeline::gantt_label_lane_tops(y0, y1 - y0);
                            let label_font = grid::font_ui(11.5);
                            let measure = |s: &str| {
                                ui.painter()
                                    .layout_no_wrap(
                                        s.to_string(),
                                        label_font.clone(),
                                        theme::text(),
                                    )
                                    .size()
                                    .x
                            };
                            let placed = timeline::layout_gantt_labels(
                                &label_items,
                                x_tl,
                                lane_tops,
                                x_tl + 2.0,
                                (x_tl + model.total_w - 2.0).max(x_tl + 20.0),
                                measure,
                            );
                            #[cfg(test)]
                            let mut row_label_rects = Vec::new();
                            for (label_rect, text) in placed {
                                if !label_rect.is_positive() || text.is_empty() {
                                    continue;
                                }
                                #[cfg(test)]
                                row_label_rects.push(label_rect);
                                if !label_rect.intersects(vis_timeline) {
                                    continue;
                                }
                                ui.painter().rect_filled(label_rect, 3.0, theme::surface());
                                let g = ui.painter().layout_no_wrap(
                                    text,
                                    label_font.clone(),
                                    theme::text(),
                                );
                                ui.painter().galley(
                                    egui::pos2(
                                        label_rect.center().x - g.size().x * 0.5,
                                        label_rect.center().y - g.size().y * 0.5,
                                    ),
                                    g,
                                    theme::text(),
                                );
                            }
                            #[cfg(test)]
                            test_gantt_label_rows.push((
                                egui::Rect::from_min_max(
                                    egui::pos2(x_tl, y0),
                                    egui::pos2(x_tl + model.total_w, y1),
                                ),
                                row_label_rects,
                            ));
                        }
                        ui.painter().line_segment(
                            [egui::pos2(x_tl, y1), egui::pos2(canvas.right(), y1)],
                            egui::Stroke::new(1.0, theme::border()),
                        );
                    }
                }
            }
            // 冻结左列的交互命中注册在主 ScrollArea 同一 LayerId 上（左 Area 保持 interactable(false)
            // 不进入 layer_id_at 与 hit_test，滚轮穿透滚动；行点击/双击/右键菜单与按钮在主层正常命中）。
            let left_hit_x0 = clip.left();
            let left_hit_clip = egui::Rect::from_min_max(
                egui::pos2(left_hit_x0, clip.top() + GANTT_HEADER_H),
                egui::pos2(left_hit_x0 + task_w, clip.bottom()),
            );
            for line in &lines {
                let GanttLine::Task { row_idx, .. } = line else {
                    continue;
                };
                let y0 = origin.y + GANTT_HEADER_H + line.y_off();
                let y1 = y0 + line.height();
                let row_screen = egui::Rect::from_min_max(
                    egui::pos2(left_hit_x0, y0),
                    egui::pos2(left_hit_x0 + task_w, y1),
                );
                let row_hit_rect = row_screen.intersect(left_hit_clip);
                if row_hit_rect.height() < 4.0 {
                    continue;
                }
                let row = &page_rows[*row_idx];
                let ci = row.category_index;
                let ti = row.task_index;
                let task = &doc.categories[ci].tasks[ti];
                let row_resp = ui.interact(
                    row_hit_rect,
                    egui::Id::unique(("road_gantt_left_row", task.id.as_str())),
                    egui::Sense::click(),
                );
                row_resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        ui.is_enabled(),
                        format!("甘特任务 {}", task.name.trim()),
                    )
                });
                let row_resp = row_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(
                        "单击选中任务行 · 双击编辑重点任务 · 单击右侧菱形查看节点 · 右键更多操作",
                    );
                if row_resp.clicked() {
                    *selected_task = Some(task.id.clone());
                }
                if row_resp.double_clicked() && !archived {
                    *selected_task = Some(task.id.clone());
                    *pending_modal = Some(Modal::RoadTask {
                        category: ci,
                        editing: Some(ti),
                        code: task.code.clone(),
                        subcategory: task.subcategory.clone(),
                        name: task.name.clone(),
                    });
                }
                egui::Popup::context_menu(&row_resp).show(|ui| {
                    if !archived {
                        if ui
                            .add(theme::menu_item(theme::Icon::Edit, "编辑重点任务…"))
                            .clicked()
                        {
                            *selected_task = Some(task.id.clone());
                            *pending_modal = Some(Modal::RoadTask {
                                category: ci,
                                editing: Some(ti),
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
                            *selected_task = Some(task.id.clone());
                            *pending_modal = Some(Modal::Node {
                                category: ci,
                                task: ti,
                                editing: None,
                                node: blank_node(),
                            });
                            ui.close();
                        }
                        if ui
                            .add(theme::menu_item(theme::Icon::Copy, "复制重点任务"))
                            .clicked()
                        {
                            queue_action(
                                ui.ctx(),
                                OverviewAction::EditRoadTask(RoadEditAction::CopyTask(ci, ti)),
                            );
                            ui.close();
                        }
                        if ui
                            .add(theme::menu_danger_item(theme::Icon::Trash, "删除重点任务…"))
                            .clicked()
                        {
                            *pending_modal =
                                Some(Modal::confirm_delete(DeleteTarget::RoadmapTask {
                                    category: ci,
                                    task: ti,
                                }));
                            ui.close();
                        }
                        ui.separator();
                    }
                    ui.label(
                        egui::RichText::new(format!("{} 的匹配节点", task.name.trim()))
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    );
                    egui::ScrollArea::vertical()
                        .id_salt(("road_gantt_task_menu", task.id.as_str()))
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for &ni in &row.node_indices {
                                let n = &task.nodes[ni];
                                let label = format!(
                                    "{}.{} · {} · {}",
                                    task.code.trim(),
                                    ni + 1,
                                    ellipsize_width(ui, n.name.trim(), 180.0, 12.0),
                                    timeline::node_due_label(n, date_granularity)
                                );
                                if ui
                                    .add(theme::menu_item(theme::Icon::FileText, &label))
                                    .on_hover_text(format!(
                                        "{}\n到期：{}",
                                        n.name.trim(),
                                        week::format_due_full_tip(&n.due_date)
                                    ))
                                    .clicked()
                                {
                                    open_node_indices(pending_modal, ci, ti, ni, n);
                                    ui.close();
                                }
                            }
                        });
                });

                let unplaced_ni: Vec<usize> = row
                    .node_indices
                    .iter()
                    .copied()
                    .filter(|&ni| node_due(&task.nodes[ni]).is_none())
                    .collect();
                let (_, _, add_btn_rect, unplaced_btn_rect) =
                    left_row_parts(row_screen, !row.node_indices.is_empty(), unplaced_ni.len());
                if let Some(btn_rect) = add_btn_rect {
                    let hit = btn_rect.intersect(left_hit_clip);
                    if hit.height() >= 6.0 {
                        let btn_resp = ui.interact(
                            hit,
                            egui::Id::unique(("gantt_empty_add_node_btn", task.id.as_str())),
                            egui::Sense::click(),
                        );
                        btn_resp.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, "添加节点")
                        });
                        let btn_resp = btn_resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("在这项任务下新建节点");
                        if btn_resp.clicked() {
                            *pending_modal = Some(Modal::Node {
                                category: ci,
                                task: ti,
                                editing: None,
                                node: blank_node(),
                            });
                        }
                    }
                }
                if let Some(btn_rect) = unplaced_btn_rect {
                    let hit = btn_rect.intersect(left_hit_clip);
                    if hit.height() >= 6.0 {
                        let btn = ui.interact(
                            hit,
                            egui::Id::unique(("gantt_unplaced_menu_btn", task.id.as_str())),
                            egui::Sense::click(),
                        );
                        btn.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                format!("未排期 {}", unplaced_ni.len()),
                            )
                        });
                        egui::Popup::menu(&btn).show(|ui| {
                            for &ni in &unplaced_ni {
                                let n = &task.nodes[ni];
                                let due_str = if n.due_date.trim().is_empty() {
                                    "未填".into()
                                } else {
                                    n.due_date.trim().to_string()
                                };
                                if ui
                                    .add(theme::menu_item(
                                        theme::Icon::Calendar,
                                        &format!(
                                            "{}.{} · {}（{due_str}）",
                                            task.code.trim(),
                                            ni + 1,
                                            ellipsize_width(ui, n.name.trim(), 170.0, 12.0)
                                        ),
                                    ))
                                    .clicked()
                                {
                                    open_node_indices(pending_modal, ci, ti, ni, n);
                                    ui.close();
                                }
                            }
                        });
                    }
                }
            }
        });

    // 固定左列、顶表头、左上角三个 Area：位置公式与 ScrollArea 内 canvas 完全一致。
    // ScrollArea 内容原点 canvas_min = inner.min - offset；左列 Area 行 y = canvas_min.y + HEADER_H + row_y，
    // 顶表头桶 k 的屏幕 x = canvas_min.x + task_w + k*bucket_w，与内容绘制公式逐项相等。
    let inner = out.inner_rect;
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            egui::Id::unique(("road_test_gantt_debug", manuscript_id)),
            (
                out.id,
                inner,
                task_w,
                out.state.clamped_offset().y,
                test_gantt_label_rows,
            ),
        );
    });
    let ctx = ui.ctx().clone();

    let left_area_h = (inner.height() - GANTT_HEADER_H).max(0.0);
    egui::Area::new(egui::Id::unique(("roadmap_gantt_left_body", manuscript_id)))
        .order(egui::Order::Middle)
        .movable(false)
        // 冻结覆盖层自身不参与 layer_id_at 命中：滚轮落在上面的指针仍属于主 ScrollArea，
        // 滚轮滚动不再被左列 Area 劫持；子控件（行 click / 按钮 / 右键菜单）走 hit_test 照常可点。
        .interactable(false)
        .constrain(false)
        .fixed_pos(egui::pos2(inner.left(), inner.top() + GANTT_HEADER_H))
        .show(&ctx, |ui| {
            fn paint_cell_line(
                ui: &egui::Ui,
                rect: egui::Rect,
                text: &str,
                font: egui::FontId,
                color: egui::Color32,
            ) {
                if text.trim().is_empty() {
                    return;
                }
                let lh = grid::line_height_of(&font);
                let mut job = egui::text::LayoutJob::single_section(
                    text.to_owned(),
                    egui::text::TextFormat {
                        font_id: font,
                        color,
                        line_height: Some(lh),
                        ..Default::default()
                    },
                );
                job.wrap.max_width = (rect.width() - 12.0).max(8.0);
                job.wrap.max_rows = 1;
                job.wrap.overflow_character = Some('…');
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5),
                    galley,
                    color,
                );
            }

            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(task_w, left_area_h), egui::Sense::hover());
            let vis_clip = rect.intersect(ui.clip_rect());
            ui.set_clip_rect(vis_clip);
            let pointer = ui.input(|i| i.pointer.hover_pos());
            let focused_id = ui.ctx().memory(|m| m.focused());
            ui.painter().rect_filled(rect, 0.0, theme::surface());
            for line in &lines {
                let sy0 = canvas_min.y + GANTT_HEADER_H + line.y_off();
                let sy1 = sy0 + line.height();
                if sy1 < vis_clip.top() || sy0 > vis_clip.bottom() {
                    continue;
                }
                match line {
                    GanttLine::Band { label, .. } => {
                        let band_rect = egui::Rect::from_min_max(
                            egui::pos2(rect.left(), sy0),
                            egui::pos2(rect.right(), sy1),
                        );
                        ui.painter()
                            .rect_filled(band_rect, 0.0, theme::surface_sunk());
                        paint_cell_line(ui, band_rect, label, grid::font_h1(13.0), theme::text());
                        ui.painter().line_segment(
                            [egui::pos2(rect.left(), sy1), egui::pos2(rect.right(), sy1)],
                            egui::Stroke::new(1.0, theme::border()),
                        );
                    }
                    GanttLine::Task { row_idx, .. } => {
                        let row = &page_rows[*row_idx];
                        let ci = row.category_index;
                        let ti = row.task_index;
                        let task = &doc.categories[ci].tasks[ti];
                        let row_screen = egui::Rect::from_min_max(
                            egui::pos2(rect.left(), sy0),
                            egui::pos2(rect.right(), sy1),
                        );
                        let is_sel = selected_task.as_deref() == Some(task.id.as_str());
                        let row_hovered = pointer.is_some_and(|p| row_screen.contains(p));
                        let fill = if is_sel {
                            theme::accent_soft()
                        } else if row_hovered {
                            theme::surface_hover()
                        } else {
                            theme::surface()
                        };
                        ui.painter().rect_filled(row_screen, 0.0, fill);
                        if is_sel {
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(
                                    row_screen.min,
                                    egui::vec2(3.0, row_screen.height()),
                                ),
                                0.0,
                                theme::accent(),
                            );
                        }

                        let unplaced_n = row
                            .node_indices
                            .iter()
                            .filter(|&&ni| node_due(&task.nodes[ni]).is_none())
                            .count();
                        let (title_rect, sub_rect, add_btn_rect, unplaced_btn_rect) =
                            left_row_parts(row_screen, !row.node_indices.is_empty(), unplaced_n);
                        paint_task_code_and_name(ui, title_rect, &task.code, &task.name);

                        let (done, total) = row.node_indices.iter().fold((0, 0), |acc, &ni| {
                            let (d, t) = acceptance_counts(&task.nodes[ni]);
                            (acc.0 + d, acc.1 + t)
                        });
                        if row.node_indices.is_empty() {
                            paint_cell_line(
                                ui,
                                sub_rect,
                                "暂无节点",
                                grid::font_ui(11.5),
                                theme::text_soft(),
                            );
                            if let Some(btn_rect) = add_btn_rect {
                                let btn_hovered = pointer.is_some_and(|p| btn_rect.contains(p));
                                ui.painter().rect(
                                    btn_rect,
                                    theme::chrome_radius(6),
                                    if btn_hovered {
                                        theme::surface_hover()
                                    } else {
                                        theme::surface()
                                    },
                                    egui::Stroke::new(1.0, theme::border_strong()),
                                    egui::StrokeKind::Inside,
                                );
                                ui.painter().text(
                                    btn_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "添加节点",
                                    egui::FontId::proportional(theme::font_sizes::SMALL),
                                    theme::text(),
                                );
                            }
                        } else {
                            paint_cell_line(
                                ui,
                                sub_rect,
                                &format!("检验达成 {done}/{total}"),
                                grid::font_ui(11.5),
                                theme::text_soft(),
                            );
                            if let Some(btn_rect) = unplaced_btn_rect {
                                let btn_hovered = pointer.is_some_and(|p| btn_rect.contains(p));
                                ui.painter().rect(
                                    btn_rect,
                                    theme::chrome_radius(5),
                                    if btn_hovered {
                                        theme::surface_hover()
                                    } else {
                                        theme::surface()
                                    },
                                    egui::Stroke::new(1.0, theme::border()),
                                    egui::StrokeKind::Inside,
                                );
                                ui.painter().text(
                                    btn_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    format!("未排期 {unplaced_n}"),
                                    egui::FontId::proportional(theme::font_sizes::SMALL),
                                    theme::text(),
                                );
                            }
                        }

                        ui.painter().line_segment(
                            [egui::pos2(rect.left(), sy1), egui::pos2(rect.right(), sy1)],
                            egui::Stroke::new(1.0, theme::border()),
                        );
                        let row_id = egui::Id::unique(("road_gantt_left_row", task.id.as_str()));
                        if focused_id == Some(row_id) {
                            ui.painter().rect_stroke(
                                row_screen.shrink(1.0),
                                0.0,
                                egui::Stroke::new(1.5, theme::accent()),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                }
            }
            ui.painter().line_segment(
                [
                    egui::pos2(rect.right(), rect.top()),
                    egui::pos2(rect.right(), rect.bottom()),
                ],
                egui::Stroke::new(1.5, theme::border_strong()),
            );
        });

    // 顶部时间表头 Area。
    let header_area_w = (inner.width() - task_w).max(0.0);
    egui::Area::new(egui::Id::unique(("roadmap_gantt_header", manuscript_id)))
        .order(egui::Order::Middle)
        .movable(false)
        .interactable(false)
        .constrain(false)
        .fixed_pos(egui::pos2(inner.left() + task_w, inner.top()))
        .show(&ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(header_area_w, GANTT_HEADER_H),
                egui::Sense::hover(),
            );
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            ui.painter().rect_filled(rect, 0.0, theme::surface_sunk());
            paint_timeline_axis(
                ui,
                canvas_min.x + task_w,
                inner.top(),
                GANTT_HEADER_H,
                &model,
            );
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left(), rect.bottom()),
                    egui::pos2(rect.right(), rect.bottom()),
                ],
                egui::Stroke::new(1.5, theme::border_strong()),
            );
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left(), rect.top()),
                    egui::pos2(rect.left(), rect.bottom()),
                ],
                egui::Stroke::new(1.5, theme::border_strong()),
            );
            ui.interact(
                rect,
                egui::Id::unique(("road_gantt_header_tip", manuscript_id)),
                egui::Sense::hover(),
            )
            .on_hover_text(if model.unit == TimelineGranularity::Day {
                format!(
                    "当前刻度：日 · 桶宽 {:.1}px · 窗口 {} 天",
                    model.bucket_w,
                    model.window_days()
                )
            } else {
                format!(
                    "当前刻度：{} · 桶宽 {:.1}px · 窗口 {} 个月",
                    model.unit.label(),
                    model.bucket_w,
                    model.window_months()
                )
            });
        });

    // 左上角 Area（最后画，盖在交界处，盖住向上滚动的任务名）。
    egui::Area::new(egui::Id::unique(("roadmap_gantt_corner", manuscript_id)))
        .order(egui::Order::Middle)
        .movable(false)
        .interactable(false)
        .constrain(false)
        .fixed_pos(inner.min)
        .show(&ctx, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(task_w, GANTT_HEADER_H), egui::Sense::hover());
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            ui.painter().rect_filled(rect, 0.0, theme::surface_sunk());
            ui.painter().text(
                egui::pos2(rect.left() + 10.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "重点任务 / 节点",
                egui::FontId::proportional(13.0),
                theme::text(),
            );
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left(), rect.bottom()),
                    egui::pos2(rect.right(), rect.bottom()),
                ],
                egui::Stroke::new(1.5, theme::border_strong()),
            );
            ui.painter().line_segment(
                [
                    egui::pos2(rect.right(), rect.top()),
                    egui::pos2(rect.right(), rect.bottom()),
                ],
                egui::Stroke::new(1.5, theme::border_strong()),
            );
        });

    draw_fixed_pager(ui, page, all_rows.len(), GANTT_PAGE_SIZE);
}

fn draw_fixed_pager(ui: &mut egui::Ui, page: &mut usize, total: usize, page_size: usize) {
    let avail_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(avail_w, 34.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_top(), rect.right_top()],
        egui::Stroke::new(1.0, theme::border()),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(4.0, 3.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            if total == 0 {
                ui.label(
                    egui::RichText::new("共 0 项任务")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                );
                return;
            }
            let pages = total.div_ceil(page_size).max(1);
            *page = (*page).min(pages - 1);
            let from = *page * page_size + 1;
            let to = ((*page + 1) * page_size).min(total);
            ui.label(
                egui::RichText::new(format!("第 {from}–{to} 项任务，共 {total} 项任务"))
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            );
            if pages > 1 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            *page + 1 < pages,
                            theme::icon_text_button(theme::Icon::ChevronRight, "下一页"),
                        )
                        .clicked()
                    {
                        *page += 1;
                    }
                    ui.label(
                        egui::RichText::new(format!("{}/{}", *page + 1, pages))
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text()),
                    );
                    if ui
                        .add_enabled(
                            *page > 0,
                            theme::icon_text_button(theme::Icon::ChevronLeft, "上一页"),
                        )
                        .clicked()
                    {
                        *page = page.saturating_sub(1);
                    }
                });
            }
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_gantt_cluster(
    ui: &mut egui::Ui,
    hit_rect: &egui::Rect,
    task: &RoadTask,
    ci: usize,
    ti: usize,
    cluster: &timeline::GanttCluster,
    date_granularity: DateGranularity,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let painter = ui.painter();
    let first_ni = cluster.members[0];
    let first_node = &task.nodes[first_ni];
    let k = cluster.members.len();
    let center = hit_rect.center();

    if k == 1 {
        let node = first_node;
        let status = node.effective_status();
        paint_diamond(painter, center, 7.5, status);
        let resp = ui.interact(
            *hit_rect,
            egui::Id::unique(("road_gantt_node_marker", task.id.as_str(), first_ni)),
            egui::Sense::click(),
        );
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                ui.is_enabled(),
                format!(
                    "节点 {}.{} {}",
                    task.code.trim(),
                    first_ni + 1,
                    node.name.trim()
                ),
            )
        });
        if resp.hovered() || resp.has_focus() {
            painter.rect_stroke(
                hit_rect.shrink(1.0),
                6.0,
                egui::Stroke::new(1.5, theme::accent()),
                egui::StrokeKind::Inside,
            );
        }
        let owners = road_node_owner_names(node).join("、");
        let tip = format!(
            "{}.{} · {}\n到期：{} · 状态：{}\n负责人：{}\n单击{}，右键更多操作",
            task.code.trim(),
            first_ni + 1,
            node.name.trim(),
            week::format_due_full_tip(&node.due_date),
            status.label(),
            if owners.is_empty() {
                "未填写".to_string()
            } else {
                owners
            },
            if archived {
                "查看只读详情"
            } else {
                "编辑"
            }
        );
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        if resp.clicked() {
            open_node_indices(pending_modal, ci, ti, first_ni, node);
        }
        egui::Popup::context_menu(&resp).show(|ui| {
            if archived {
                if ui
                    .add(theme::menu_item(theme::Icon::Eye, "查看节点详情"))
                    .clicked()
                {
                    open_node_indices(pending_modal, ci, ti, first_ni, node);
                    ui.close();
                }
                return;
            }
            if ui
                .add(theme::menu_item(theme::Icon::Edit, "编辑节点"))
                .clicked()
            {
                open_node_indices(pending_modal, ci, ti, first_ni, node);
                ui.close();
            }
            if ui
                .add(theme::menu_item(theme::Icon::Copy, "复制节点"))
                .clicked()
            {
                *pending_modal = Some(Modal::Node {
                    category: ci,
                    task: ti,
                    editing: None,
                    node: copied_node(node),
                });
                ui.close();
            }
            if ui
                .add(theme::menu_item(theme::Icon::ArrowRight, "移动到其他任务…"))
                .clicked()
            {
                open_node_indices(pending_modal, ci, ti, first_ni, node);
                ui.close();
            }
            if ui
                .add(theme::menu_danger_item(theme::Icon::Trash, "删除节点…"))
                .clicked()
            {
                *pending_modal = Some(Modal::confirm_delete(DeleteTarget::RoadmapNode {
                    category: ci,
                    task: ti,
                    node: first_ni,
                }));
                ui.close();
            }
        });
        return;
    }

    // 聚合徽标：30×24 视觉尺寸 + 最高严重度色顶条与描边，点击弹完整节点列表。
    let top_status = cluster
        .members
        .iter()
        .map(|&ni| task.nodes[ni].effective_status())
        .max_by_key(|s| timeline::severity_rank(*s))
        .unwrap_or(NodeStatus::None);
    let rect = egui::Rect::from_center_size(center, egui::vec2(30.0, 24.0));
    painter.rect_filled(rect, 5.0, status_soft_bg(top_status));
    painter.rect_stroke(
        rect,
        5.0,
        egui::Stroke::new(1.5, status_color(top_status)),
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, rect.top()),
            egui::vec2(rect.width() - 8.0, 2.5),
        ),
        1.0,
        status_color(top_status),
    );
    painter.text(
        center + egui::vec2(0.0, 1.0),
        egui::Align2::CENTER_CENTER,
        format!("{k}"),
        egui::FontId::proportional(12.0),
        theme::text(),
    );
    let resp = ui.interact(
        *hit_rect,
        egui::Id::unique(("road_gantt_cluster_marker", task.id.as_str(), first_ni, k)),
        egui::Sense::click(),
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            ui.is_enabled(),
            format!("{} 个节点聚合（首项 {}）", k, first_ni + 1),
        )
    });
    if resp.hovered() || resp.has_focus() {
        painter.rect_stroke(
            hit_rect.shrink(1.0),
            6.0,
            egui::Stroke::new(1.5, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "位置接近的 {k} 个节点（首个：{}；{}）\n单击展开完整列表逐个打开",
            task.nodes[first_ni].name.trim(),
            week::format_due_full_tip(&task.nodes[first_ni].due_date),
        ));
    let _ = resp.clicked();
    egui::Popup::menu(&resp).width(320.0).show(|ui| {
        ui.set_min_width(300.0);
        egui::ScrollArea::vertical()
            .id_salt(("road_gantt_cluster_list", task.id.as_str(), first_ni))
            .max_height(240.0)
            .show(ui, |ui| {
                for (ord, &ni) in cluster.members.iter().enumerate() {
                    let node = &task.nodes[ni];
                    let status = node.effective_status();
                    let due_label = timeline::node_due_label(node, date_granularity);
                    let short_name = ellipsize_width(ui, node.name.trim(), 150.0, 12.0);
                    let row_text = format!(
                        "{}.{} · {} · {}",
                        task.code.trim(),
                        ni + 1,
                        short_name,
                        due_label
                    );
                    let item_resp = ui.add_sized(
                        egui::vec2(ui.available_width().max(280.0), 28.0),
                        theme::menu_item(status_menu_icon(status), &row_text),
                    );
                    item_resp.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            ui.is_enabled(),
                            format!("聚合项 {}", ord + 1),
                        )
                    });
                    if item_resp
                        .on_hover_text(format!(
                            "{}\n状态：{}\n到期：{}",
                            node.name.trim(),
                            status.label(),
                            week::format_due_full_tip(&node.due_date)
                        ))
                        .clicked()
                    {
                        open_node_indices(pending_modal, ci, ti, ni, node);
                        ui.close();
                    }
                }
            });
    });
}

// ───────────────────────────── 责任矩阵 ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum NarrowMatrixPane {
    Grid,
    Detail,
}

pub(super) fn matrix_layout_widths(
    view_w: f32,
    owner_w: f32,
    bar_use: f32,
) -> (bool, f32, f32, f32, f32) {
    let wide = view_w >= 1120.0;
    let side_w = if wide {
        (view_w * 0.27).clamp(268.0, 348.0)
    } else {
        0.0
    };
    let gap = if wide { 10.0 } else { 0.0 };
    let table_w = if wide {
        (view_w - side_w - gap).max(480.0)
    } else {
        view_w
    };
    let timeline_budget = (table_w - 2.0 - owner_w - bar_use - 4.0).max(160.0);
    (wide, side_w, table_w, timeline_budget, gap)
}

#[allow(clippy::too_many_arguments)]
fn matrix_view(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    filter: &mut RoadmapFilter,
    effective_filter: &RoadmapFilter,
    horizon: &mut HorizonPreset,
    granularity: &mut TimelineGranularity,
    date_granularity: DateGranularity,
    matrix_cell: &mut Option<(String, String)>,
    pending_modal: &mut Option<Modal>,
    archived: bool,
    manuscript_id: i64,
) {
    let refs = collect_refs(doc, effective_filter);
    let owners = owners_from_refs(&refs);
    let shift_key = egui::Id::unique(("road_matrix_window_shift", manuscript_id));
    let mut shift = read_shift(ui.ctx(), shift_key, manuscript_id, *horizon);
    let view_w = ui.available_width();
    let bar_use = ui.spacing().scroll.allocated_width();
    let owner_w = if view_w < 560.0 { 140.0 } else { 158.0 };
    let (wide_layout, side_w, table_w, timeline_budget, side_gap) =
        matrix_layout_widths(view_w, owner_w, bar_use);

    let build_model =
        |model_filter: &RoadmapFilter, shift_val: i32, h: HorizonPreset, g: TimelineGranularity| {
            let (start, end, notice) = timeline::resolve_window(
                model_filter,
                h,
                g,
                refs_due_minmax(&refs),
                today_date(),
                shift_val,
            );
            let mut model = TimelineModel::new(start, end, g, timeline_budget);
            model.bucket_w = model.bucket_w.max(56.0);
            model.total_w = model.bucket_w * model.buckets.len() as f32;
            let outside = refs
                .iter()
                .filter(|n| node_due(n.node).is_some_and(|d| model.bucket_index_of(d).is_none()))
                .count();
            (model, notice, outside)
        };

    let (preview_model, _, outside_preview) =
        build_model(effective_filter, shift, *horizon, *granularity);
    let unplaced_refs: Vec<NodeRef<'_>> = refs
        .iter()
        .copied()
        .filter(|n| node_due(n.node).is_none())
        .collect();
    let unplaced_count = unplaced_refs.len();

    let range_label = timeline::window_range_label(&preview_model);

    let (_, preview_unassigned) = build_matrix_cells(&refs, &owners, &preview_model);
    let range_tip = if preview_model.unit == TimelineGranularity::Day {
        format!(
            "当前矩阵窗口 {} 至 {}（共 {} 天）；刻度：日（每格 1 天）",
            week::format_date(preview_model.first_start()),
            week::format_date(preview_model.last_inclusive()),
            preview_model.window_days()
        )
    } else {
        format!(
            "当前矩阵窗口 {} 起 {} 个月；刻度：{}（桶按窗口对齐，桶标签按宽度降级）",
            timeline::date_cn(preview_model.first_start()),
            preview_model.window_months(),
            preview_model.unit.label()
        )
    };
    let outcome = timeline_bar(
        ui,
        doc,
        filter,
        effective_filter,
        horizon,
        granularity,
        &range_label,
        &range_tip,
        outside_preview,
        &unplaced_refs,
        pending_modal,
        TimelineLegend::Matrix {
            unassigned: preview_unassigned,
            unplaced: unplaced_count,
        },
        None,
    );
    if outcome.horizon_changed || outcome.reset_shift {
        shift = 0;
    }
    shift += outcome.shift_delta;
    let (mut model, _, _) = build_model(effective_filter, shift, *horizon, *granularity);
    if outcome.jump_outside {
        let mut dates_out: Vec<NaiveDate> = refs
            .iter()
            .filter_map(|n| node_due(n.node))
            .filter(|d| model.bucket_index_of(*d).is_none())
            .collect();
        dates_out.sort();
        if let Some(target_d) = dates_out.first().copied() {
            shift = shift_for_target_date(
                effective_filter,
                *horizon,
                *granularity,
                refs_due_minmax(&refs),
                target_d,
            );
            model = build_model(effective_filter, shift, *horizon, *granularity).0;
        }
    }
    write_shift(ui.ctx(), shift_key, manuscript_id, *horizon, shift);

    let (cells, _unassigned_owner_nodes) = build_matrix_cells(&refs, &owners, &model);
    let (per_bucket_total, _grand_total, per_row_total) =
        matrix_totals(&cells, model.buckets.len());

    if refs.is_empty() {
        draw_overview_empty(ui, doc, filter, pending_modal, archived, 0.0);
        return;
    }

    // 定位选中桶：(owner_identity_key, 桶起始 "YYYY-MM")。
    let coords_for = |owner_key: &str, bucket_str: &str| -> Option<(usize, usize)> {
        let oi = owners.iter().position(|o| o.key == owner_key)?;
        if model.buckets.is_empty() {
            return None;
        }
        let bi = model
            .buckets
            .iter()
            .position(|b| date_iso(b.start) == bucket_str)
            .or_else(|| week::parse_date(bucket_str).and_then(|d| model.bucket_index_of(d)))
            .unwrap_or(0);
        Some((oi, bi))
    };

    let mut selected = matrix_cell
        .as_ref()
        .and_then(|(key, bkey)| coords_for(key, bkey));
    if selected.is_none() {
        selected = owners.iter().enumerate().find_map(|(oi, _)| {
            cells[oi]
                .iter()
                .enumerate()
                .find(|(_, c)| !c.entries.is_empty())
                .map(|(bi, _)| (oi, bi))
        });
        if selected.is_none() && !owners.is_empty() && !model.buckets.is_empty() {
            selected = Some((0, 0));
        }
    }
    if let Some((oi, bi)) = selected {
        *matrix_cell = Some((owners[oi].key.clone(), date_iso(model.buckets[bi].start)));
    }

    let avail_w = view_w;
    if wide_layout {
        let gap = side_gap;
        let panel_h = ui.available_height().max(160.0);
        let mut wide_double: Option<(usize, usize)> = None;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                egui::vec2(table_w, panel_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    wide_double = draw_matrix_table_panel(
                        ui,
                        &owners,
                        &model,
                        &refs,
                        &cells,
                        &per_bucket_total,
                        &per_row_total,
                        &mut selected,
                        matrix_cell,
                        pending_modal,
                        owner_w,
                        table_w,
                        panel_h,
                        manuscript_id,
                    );
                },
            );
            ui.allocate_ui_with_layout(
                egui::vec2(side_w, panel_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    draw_matrix_side_panel(
                        ui,
                        selected,
                        &owners,
                        &model,
                        &refs,
                        &cells,
                        side_w,
                        panel_h,
                        date_granularity,
                        pending_modal,
                        archived,
                    );
                },
            );
        });
        // 同步宽屏点击后 matrix_cell。
        if let Some((oi, bi)) = selected {
            *matrix_cell = Some((owners[oi].key.clone(), date_iso(model.buckets[bi].start)));
        }
        let hint_key = egui::Id::unique("road_matrix_double_hint_global");
        if let Some((oi, bi)) = wide_double {
            let entries = &cells[oi][bi].entries;
            if entries.len() == 1 {
                open_node(pending_modal, &refs[entries[0]]);
                ui.ctx().data_mut(|d| d.remove_temp::<String>(hint_key));
            } else if entries.len() > 1 {
                let text = format!(
                    "该时段有 {} 个匹配节点，已在右侧明细面板列出（单击卡片打开）",
                    entries.len()
                );
                ui.ctx().data_mut(|d| d.insert_temp(hint_key, text));
            }
        }
    } else {
        let pane_key = egui::Id::unique(("road_matrix_narrow_pane", manuscript_id));
        let mut pane = ui.ctx().data(|d| {
            d.get_temp::<bool>(pane_key)
                .map(|detail| {
                    if detail {
                        NarrowMatrixPane::Detail
                    } else {
                        NarrowMatrixPane::Grid
                    }
                })
                .unwrap_or(NarrowMatrixPane::Grid)
        });
        if pane == NarrowMatrixPane::Detail
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
            && ui.ctx().memory(|m| m.top_modal_layer().is_none())
            && !ui.ctx().egui_wants_keyboard_input()
        {
            pane = NarrowMatrixPane::Grid;
        }
        match pane {
            NarrowMatrixPane::Grid => {
                // 严格按当前可用高度扣除底部固定信息条后给表体面板，绝不用 .max(130) 把表体强撑进底部横条。
                let avail_before_table = ui.available_height();
                let bottom_bar_h = 32.0;
                let below_reserve = bottom_bar_h + ui.spacing().item_spacing.y + 8.0;
                let table_panel_h = (avail_before_table - below_reserve)
                    .max(64.0)
                    .min(avail_before_table.max(64.0));
                let double_clicked = draw_matrix_table_panel(
                    ui,
                    &owners,
                    &model,
                    &refs,
                    &cells,
                    &per_bucket_total,
                    &per_row_total,
                    &mut selected,
                    matrix_cell,
                    pending_modal,
                    owner_w,
                    avail_w,
                    table_panel_h,
                    manuscript_id,
                );
                if double_clicked.is_some() {
                    pane = NarrowMatrixPane::Detail;
                }
                // 固定单行高 32px 底部信息条：不换行不撑高，文字省略号、按钮完整可见，绝不被表体覆盖。
                let (bar_rect, _) =
                    ui.allocate_exact_size(egui::vec2(avail_w, bottom_bar_h), egui::Sense::hover());
                let mut bar_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(bar_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                bar_ui.set_clip_rect(bar_rect);
                bar_ui.spacing_mut().item_spacing.x = 8.0;
                let btn_w = 118.0;
                let text_w = (bar_rect.width() - btn_w - 12.0).max(60.0);
                if let Some((oi, bi)) = selected {
                    let owner_label = &owners[oi];
                    let range = bucket_range_text(&model, bi);
                    bar_ui.allocate_ui_with_layout(
                        egui::vec2(text_w, bottom_bar_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "已选：{} · {range}（{} 个节点）",
                                        owner_label.short,
                                        cells[oi][bi].entries.len()
                                    ))
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text()),
                                )
                                .truncate(),
                            );
                        },
                    );
                    if bar_ui
                        .add(theme::secondary_icon_button(
                            theme::Icon::ArrowRight,
                            "查看时段明细",
                        ))
                        .clicked()
                    {
                        pane = NarrowMatrixPane::Detail;
                    }
                }
            }
            NarrowMatrixPane::Detail => {
                if ui
                    .add(theme::icon_text_button(theme::Icon::ArrowLeft, "返回矩阵"))
                    .clicked()
                {
                    pane = NarrowMatrixPane::Grid;
                }
                let list_h = (ui.available_height() - 8.0).max(100.0);
                egui::ScrollArea::vertical()
                    .id_salt(("road_matrix_narrow_detail", manuscript_id))
                    .max_height(list_h)
                    .min_scrolled_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        draw_matrix_side_body(
                            ui,
                            selected,
                            &owners,
                            &model,
                            &refs,
                            &cells,
                            date_granularity,
                            pending_modal,
                            archived,
                        );
                    });
            }
        }
        ui.ctx()
            .data_mut(|d| d.insert_temp(pane_key, pane == NarrowMatrixPane::Detail));
    }
}

fn bucket_range_text(model: &TimelineModel, bi: usize) -> String {
    timeline::bucket_title_cn(model, bi)
}

// placeholder2

fn draw_intensity_sample(ui: &mut egui::Ui, sample_count: usize) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(30.0, 16.0), egui::Sense::hover());
    paint_intensity_swatch(ui.painter(), rect, sample_count);
}

fn paint_intensity_swatch(painter: &egui::Painter, rect: egui::Rect, sample_count: usize) {
    let bg = matrix_cell_bg(theme::surface(), theme::accent(), sample_count);
    painter.rect_filled(rect, 2.0, bg);
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(0.8, theme::border()),
        egui::StrokeKind::Inside,
    );
    draw_cell_segments(painter, rect, sample_count);
}

fn draw_cell_segments(painter: &egui::Painter, rect: egui::Rect, count: usize) {
    let level = count.min(4);
    let bar_h = 3.5f32;
    let y = rect.bottom() - 6.5;
    let total_w = (rect.width() - 12.0).max(8.0);
    let gap = 2.0f32;
    let seg_w = ((total_w - gap * 3.0) / 4.0).max(2.0);
    let bg = matrix_cell_bg(theme::surface(), theme::accent(), count);
    let bar_fg = matrix_bar_fg(theme::accent(), theme::text_soft(), bg);
    for s in 0..4 {
        let x0 = rect.left() + 6.0 + s as f32 * (seg_w + gap);
        let r = egui::Rect::from_min_size(egui::pos2(x0, y), egui::vec2(seg_w, bar_h));
        if s < level {
            painter.rect_filled(r, 1.0, bar_fg);
        } else {
            painter.rect_stroke(
                r,
                1.0,
                egui::Stroke::new(0.8, theme::border_strong()),
                egui::StrokeKind::Inside,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_table_panel(
    ui: &mut egui::Ui,
    owners: &[OwnerInfo],
    model: &TimelineModel,
    refs: &[NodeRef<'_>],
    cells: &[Vec<MatrixCell>],
    per_bucket_total: &[usize],
    per_row_total: &[usize],
    selected: &mut Option<(usize, usize)>,
    matrix_cell: &mut Option<(String, String)>,
    pending_modal: &mut Option<Modal>,
    owner_w: f32,
    panel_w: f32,
    panel_h: f32,
    manuscript_id: i64,
) -> Option<(usize, usize)> {
    let outer_frame = egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(6));
    let mut prepared = outer_frame.begin(ui);
    prepared.content_ui.set_width(panel_w - 2.0);
    let real_view_h = prepared
        .content_ui
        .available_height()
        .min((panel_h - 2.0).max(40.0));
    let double_clicked = draw_matrix_table_inner(
        &mut prepared.content_ui,
        owners,
        model,
        refs,
        cells,
        per_bucket_total,
        per_row_total,
        selected,
        matrix_cell,
        pending_modal,
        owner_w,
        (panel_w - 2.0).max(100.0),
        real_view_h,
        manuscript_id,
    );
    prepared.end(ui);
    double_clicked
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_table_inner(
    ui: &mut egui::Ui,
    owners: &[OwnerInfo],
    model: &TimelineModel,
    refs: &[NodeRef<'_>],
    cells: &[Vec<MatrixCell>],
    per_bucket_total: &[usize],
    per_row_total: &[usize],
    selected: &mut Option<(usize, usize)>,
    matrix_cell: &mut Option<(String, String)>,
    pending_modal: &mut Option<Modal>,
    owner_w: f32,
    view_w: f32,
    view_h: f32,
    manuscript_id: i64,
) -> Option<(usize, usize)> {
    if owners.is_empty() || model.buckets.is_empty() {
        ui.label(
            egui::RichText::new("当前筛选下没有可显示的负责人或时间桶。")
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
        );
        return None;
    }

    let bucket_count = model.buckets.len();
    let bucket_w = model.bucket_w;
    let content_w = owner_w + model.total_w;
    let body_h = owners.len() as f32 * MATRIX_ROW_H;
    let content_h = MATRIX_HEADER_H + body_h;
    let item_gap_y = ui.spacing().item_spacing.y;
    // 直接用自然剩余高度：首行下方留出舒展空白再出现下一行/独立滚动条轨道，不用整数行强行收缩挤压首行色段。
    let scroll_h = (view_h - MATRIX_FOOTER_H - item_gap_y - 2.0).max(32.0);

    // 方向键移动选中格：在矩阵悬停且无文本输入焦点，或矩阵格获得焦点时响应。
    let mut double_clicked_pos: Option<(usize, usize)> = None;

    let mut canvas_min = egui::Pos2::ZERO;
    let mut owner_row_clicked: Option<usize> = None;
    let out = egui::ScrollArea::both()
        .id_salt(("roadmap_matrix_table", manuscript_id))
        .animated(false)
        .max_height(scroll_h)
        .min_scrolled_height(0.0)
        .auto_shrink([false, false])
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(content_w, content_h));
            ui.set_width(content_w);
            let (canvas, _) =
                ui.allocate_exact_size(egui::vec2(content_w, content_h), egui::Sense::hover());
            canvas_min = canvas.min;
            let origin = canvas.min;
            let clip = ui.clip_rect();
            let x_tl = origin.x + owner_w;

            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    origin,
                    egui::pos2(canvas.right(), origin.y + MATRIX_HEADER_H),
                ),
                0.0,
                theme::surface_sunk(),
            );
            let body_fill_bottom = canvas.bottom().max(clip.bottom());
            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x_tl, origin.y + MATRIX_HEADER_H),
                    egui::pos2(canvas.right(), body_fill_bottom),
                ),
                0.0,
                theme::surface(),
            );

            let vis_cells = egui::Rect::from_min_max(
                egui::pos2(x_tl, origin.y + MATRIX_HEADER_H),
                egui::pos2(canvas.right(), canvas.bottom()),
            )
            .intersect(clip);

            let mut cell_ids: Vec<egui::Id> = Vec::with_capacity(owners.len() * bucket_count);
            for owner in owners {
                for bi in 0..bucket_count {
                    cell_ids.push(egui::Id::unique((
                        "road_matrix_cell_id",
                        manuscript_id,
                        owner.key.as_str(),
                        bi,
                    )));
                }
            }

            // 键盘方向键：若焦点在本矩阵任一格上（或鼠标在矩阵内且无控件焦点）。
            let focused_id = ui.ctx().memory(|m| m.focused());
            let focus_in_matrix = focused_id.is_some_and(|fid| cell_ids.contains(&fid));
            let pointer_in_matrix = ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| clip.contains(p));
            let mut arrow_delta: Option<(isize, isize)> = None;
            if focus_in_matrix || (pointer_in_matrix && focused_id.is_none()) {
                let right =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
                let left =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
                let down =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
                let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
                if right {
                    arrow_delta = Some((0, 1));
                } else if left {
                    arrow_delta = Some((0, -1));
                } else if down {
                    arrow_delta = Some((1, 0));
                } else if up {
                    arrow_delta = Some((-1, 0));
                }
            }

            for (oi, _) in owners.iter().enumerate() {
                let row_y0 = origin.y + MATRIX_HEADER_H + oi as f32 * MATRIX_ROW_H;
                let row_y1 = row_y0 + MATRIX_ROW_H;
                if row_y1 < clip.top() || row_y0 > clip.bottom() {
                    continue;
                }
                if oi % 2 == 1 {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(x_tl, row_y0),
                            egui::pos2(canvas.right(), row_y1),
                        ),
                        0.0,
                        mix_color(theme::surface(), theme::surface_sunk(), 0.35),
                    );
                }
                for (bi, _bucket) in model.buckets.iter().enumerate() {
                    let rx0 = x_tl + bi as f32 * bucket_w;
                    let rx1 = rx0 + bucket_w;
                    if rx1 < clip.left() || rx0 > clip.right() {
                        continue;
                    }
                    let rect =
                        egui::Rect::from_min_max(egui::pos2(rx0, row_y0), egui::pos2(rx1, row_y1));
                    let cell = &cells[oi][bi];
                    let count = cell.entries.len();
                    let fill = matrix_cell_bg(theme::surface(), theme::accent(), count);
                    ui.painter().rect_filled(rect, 0.0, fill);

                    if rx0 > x_tl + 0.5 {
                        let is_year_edge = bi > 0
                            && (model.buckets[bi - 1].start.year()
                                != model.buckets[bi].start.year()
                                || (model.unit == TimelineGranularity::Day
                                    && model.buckets[bi - 1].start.month()
                                        != model.buckets[bi].start.month()));
                        if is_year_edge {
                            ui.painter().line_segment(
                                [egui::pos2(rx0, rect.top()), egui::pos2(rx0, rect.bottom())],
                                egui::Stroke::new(1.5, theme::border_strong()),
                            );
                        }
                    }

                    let cell_vis = rect.intersect(egui::Rect::from_min_max(
                        egui::pos2(clip.left() + owner_w, clip.top()),
                        clip.max,
                    ));
                    if cell_vis.width() < 8.0
                        || cell_vis.height() < 8.0
                        || !rect.intersects(vis_cells)
                    {
                        continue;
                    }

                    let resp = ui.interact(
                        cell_vis,
                        cell_ids[oi * bucket_count + bi],
                        egui::Sense::click(),
                    );
                    let owner_label = &owners[oi];
                    let range_text = bucket_range_text(model, bi);
                    let tip = if count > 0 {
                        format!(
                            "{} · {range_text}\n{count} 个节点（主责 {}，协作 {}）\n点击查看明细",
                            owner_label.short, cell.primary, cell.coop
                        )
                    } else {
                        format!("{}\n0 个节点\n点击查看该时段空态", owner_label.short)
                    };
                    let widget_label = format!(
                        "责任人 {} {} {} 个节点",
                        owner_label.short,
                        date_iso(model.buckets[bi].start),
                        count
                    );
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            ui.is_enabled(),
                            widget_label.clone(),
                        )
                    });
                    let resp = resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tip);
                    if resp.clicked() {
                        *selected = Some((oi, bi));
                        *matrix_cell =
                            Some((owners[oi].key.clone(), date_iso(model.buckets[bi].start)));
                        resp.request_focus();
                        ui.ctx().data_mut(|d| {
                            d.remove_temp::<String>(egui::Id::unique(
                                "road_matrix_double_hint_global",
                            ))
                        });
                    }
                    if resp.double_clicked() {
                        *selected = Some((oi, bi));
                        *matrix_cell =
                            Some((owners[oi].key.clone(), date_iso(model.buckets[bi].start)));
                        double_clicked_pos = Some((oi, bi));
                    }
                    {
                        let ctx_menu_ui = &resp;
                        egui::Popup::context_menu(ctx_menu_ui).show(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {}",
                                    owner_label.short, range_text
                                ))
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text_soft()),
                            );
                            if cell.entries.is_empty() {
                                ui.label(
                                    egui::RichText::new("该时段暂无匹配节点")
                                        .color(theme::text_soft()),
                                );
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt(("road_matrix_cell_menu", manuscript_id, oi, bi))
                                    .max_height(240.0)
                                    .show(ui, |ui| {
                                        for &ri in &cell.entries {
                                            let nr = &refs[ri];
                                            let label = format!(
                                                "{} · {}",
                                                nr.node.name.trim(),
                                                timeline::node_due_label(
                                                    nr.node,
                                                    DateGranularity::Day
                                                )
                                            );
                                            if ui
                                                .add(theme::menu_item(
                                                    theme::Icon::FileText,
                                                    &ellipsize_width(ui, &label, 280.0, 12.5),
                                                ))
                                                .on_hover_text(&label)
                                                .clicked()
                                            {
                                                open_node(pending_modal, nr);
                                                ui.close();
                                            }
                                        }
                                    });
                            }
                        });
                    }
                    if resp.hovered() {
                        ui.painter().rect_stroke(
                            rect.shrink(0.5),
                            0.0,
                            egui::Stroke::new(1.2, theme::accent()),
                            egui::StrokeKind::Inside,
                        );
                    }

                    // 文字（不超出格宽）。
                    let font_top = egui::FontId::proportional(14.0);
                    let font_sub = egui::FontId::proportional(theme::font_sizes::SMALL);
                    ui.painter().text(
                        egui::pos2(rect.center().x, rect.top() + 16.0),
                        egui::Align2::CENTER_CENTER,
                        count.to_string(),
                        font_top.clone(),
                        if count == 0 {
                            theme::text_soft()
                        } else {
                            theme::text()
                        },
                    );
                    if count > 0 {
                        let sub_text = if owner_label.is_unassigned {
                            "未指派".to_string()
                        } else {
                            let full = format!("主 {} · 协 {}", cell.primary, cell.coop);
                            let gw = ui
                                .painter()
                                .layout_no_wrap(full.clone(), font_sub.clone(), theme::text_soft())
                                .size()
                                .x;
                            if gw <= bucket_w - 4.0 {
                                full
                            } else {
                                format!("{}:{}", cell.primary, cell.coop)
                            }
                        };
                        let gw = ui
                            .painter()
                            .layout_no_wrap(sub_text.clone(), font_sub.clone(), theme::text_soft())
                            .size()
                            .x;
                        if gw <= bucket_w - 4.0 {
                            ui.painter().text(
                                egui::pos2(rect.center().x, rect.top() + 34.0),
                                egui::Align2::CENTER_CENTER,
                                sub_text,
                                font_sub.clone(),
                                theme::text_soft(),
                            );
                        }
                    } else if owner_label.is_unassigned && bucket_w >= 44.0 {
                        ui.painter().text(
                            egui::pos2(rect.center().x, rect.top() + 34.0),
                            egui::Align2::CENTER_CENTER,
                            "未指派",
                            font_sub.clone(),
                            theme::text_soft(),
                        );
                    }

                    draw_cell_segments(ui.painter(), rect, count);
                    ui.painter().line_segment(
                        [egui::pos2(rect.left(), rect.bottom()), rect.right_bottom()],
                        egui::Stroke::new(1.0, theme::border()),
                    );
                    if *selected == Some((oi, bi)) {
                        ui.painter().rect_stroke(
                            rect.shrink(1.0),
                            0.0,
                            egui::Stroke::new(2.0, theme::accent()),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if resp.has_focus() {
                        ui.painter().rect_stroke(
                            rect.shrink(3.0),
                            0.0,
                            egui::Stroke::new(1.0, theme::text_soft()),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
            }

            if let Some((do_dy, do_dx)) = arrow_delta
                && let Some((oi_ref, bi_ref)) = selected
            {
                let noi = (*oi_ref as isize + do_dy).clamp(0, owners.len() as isize - 1) as usize;
                let nbi = (*bi_ref as isize + do_dx).clamp(0, bucket_count as isize - 1) as usize;
                *selected = Some((noi, nbi));
                *matrix_cell = Some((owners[noi].key.clone(), date_iso(model.buckets[nbi].start)));
                let next_id = cell_ids[noi * bucket_count + nbi];
                ui.ctx().memory_mut(|m| m.request_focus(next_id));
                let nx0 = origin.x + owner_w + nbi as f32 * bucket_w;
                let ny0 = origin.y + MATRIX_HEADER_H + noi as f32 * MATRIX_ROW_H;
                let adjusted = egui::Rect::from_min_max(
                    egui::pos2(nx0 - owner_w, ny0 - MATRIX_HEADER_H),
                    egui::pos2(nx0 + bucket_w, ny0 + MATRIX_ROW_H),
                );
                ui.scroll_to_rect(adjusted, None);
            }

            let owner_hit_x0 = clip.left();
            let owner_hit_clip = egui::Rect::from_min_max(
                egui::pos2(owner_hit_x0, clip.top() + MATRIX_HEADER_H),
                egui::pos2(owner_hit_x0 + owner_w, clip.bottom()),
            );
            for (oi, owner) in owners.iter().enumerate() {
                let sy0 = origin.y + MATRIX_HEADER_H + oi as f32 * MATRIX_ROW_H;
                let sy1 = sy0 + MATRIX_ROW_H;
                let row_screen = egui::Rect::from_min_max(
                    egui::pos2(owner_hit_x0, sy0),
                    egui::pos2(owner_hit_x0 + owner_w, sy1),
                );
                let hit_rect = row_screen.intersect(owner_hit_clip);
                if hit_rect.height() < 4.0 {
                    continue;
                }
                let resp = ui.interact(
                    hit_rect,
                    egui::Id::unique(("road_matrix_owner_row", manuscript_id, owner.key.as_str())),
                    egui::Sense::click(),
                );
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        ui.is_enabled(),
                        format!("责任人 {}", owner.short),
                    )
                });
                let resp = resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "{} {}\n点击选中该负责人首个时段",
                        owner.short, owner.role
                    ));
                if resp.clicked() {
                    owner_row_clicked = Some(oi);
                }
            }
        });

    let inner = out.inner_rect;
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            egui::Id::unique(("road_test_matrix_geometry", manuscript_id)),
            (
                model.total_w,
                (inner.width() - owner_w).max(0.0),
                out.state.clamped_offset().x,
                (out.content_size.x - inner.width()).max(0.0),
                out.id,
                inner,
                owner_w,
            ),
        );
    });
    let offset = out.state.clamped_offset();
    let ctx = ui.ctx().clone();

    // 冻结左列 Area（按 offset.y 偏移，行 y 公式与 canvas 完全相等）。
    let left_h = (inner.height() - MATRIX_HEADER_H).max(0.0);
    egui::Area::new(egui::Id::unique((
        "roadmap_matrix_left_area",
        manuscript_id,
    )))
    .order(egui::Order::Middle)
    .movable(false)
    .interactable(false)
    .constrain(false)
    .fixed_pos(egui::pos2(inner.left(), inner.top() + MATRIX_HEADER_H))
    .show(&ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(owner_w, left_h), egui::Sense::hover());
        let vis_clip = rect.intersect(ui.clip_rect());
        ui.set_clip_rect(vis_clip);
        ui.painter().rect_filled(rect, 0.0, theme::surface_sunk());

        let short_counts = {
            let mut m: HashMap<&str, usize> = HashMap::new();
            for o in owners {
                *m.entry(o.short.as_str()).or_insert(0) += 1;
            }
            m
        };

        for (oi, owner) in owners.iter().enumerate() {
            let sy0 = canvas_min.y + MATRIX_HEADER_H + oi as f32 * MATRIX_ROW_H;
            let sy1 = sy0 + MATRIX_ROW_H;
            if sy1 < vis_clip.top() || sy0 > vis_clip.bottom() {
                continue;
            }
            let row_screen = egui::Rect::from_min_max(
                egui::pos2(rect.left(), sy0),
                egui::pos2(rect.right(), sy1),
            );
            let row_hovered = ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| row_screen.contains(p));
            if row_hovered {
                ui.painter()
                    .rect_filled(row_screen, 0.0, theme::surface_hover());
            }
            let dup_short = short_counts.get(owner.short.as_str()).copied().unwrap_or(0) > 1;
            let first_line = if dup_short && !owner.role.is_empty() {
                format!("{}·{}", owner.short, owner.role)
            } else {
                owner.short.clone()
            };
            let font1 = egui::FontId::proportional(13.0);
            let galley1 =
                ui.painter()
                    .layout_no_wrap(first_line.clone(), font1.clone(), theme::text());
            let draw1 = if galley1.size().x > owner_w - 16.0 {
                ellipsize_width(ui, &first_line, owner_w - 16.0, 13.0)
            } else {
                first_line.clone()
            };
            ui.painter().text(
                egui::pos2(row_screen.left() + 8.0, row_screen.top() + 17.0),
                egui::Align2::LEFT_CENTER,
                draw1,
                font1,
                theme::text(),
            );
            ui.painter().text(
                egui::pos2(row_screen.left() + 8.0, row_screen.top() + 37.0),
                egui::Align2::LEFT_CENTER,
                format!("{} 人次", per_row_total.get(oi).copied().unwrap_or(0)),
                egui::FontId::proportional(theme::font_sizes::SMALL),
                theme::text_soft(),
            );
            ui.painter().line_segment(
                [
                    egui::pos2(row_screen.left(), row_screen.bottom()),
                    egui::pos2(row_screen.right(), row_screen.bottom()),
                ],
                egui::Stroke::new(1.0, theme::border()),
            );
        }
        ui.painter().line_segment(
            [
                egui::pos2(rect.right(), rect.top()),
                egui::pos2(rect.right(), rect.bottom()),
            ],
            egui::Stroke::new(1.5, theme::border_strong()),
        );
    });

    if let Some(oi) = owner_row_clicked {
        let first_bi = cells[oi]
            .iter()
            .position(|c| !c.entries.is_empty())
            .unwrap_or(0);
        *selected = Some((oi, first_bi));
        *matrix_cell = Some((
            owners[oi].key.clone(),
            date_iso(model.buckets[first_bi].start),
        ));
    }

    // 顶部时间表头 Area。
    let header_area_w = (inner.width() - owner_w).max(0.0);
    egui::Area::new(egui::Id::unique((
        "roadmap_matrix_header_area",
        manuscript_id,
    )))
    .order(egui::Order::Middle)
    .movable(false)
    .interactable(false)
    .constrain(false)
    .fixed_pos(egui::pos2(inner.left() + owner_w, inner.top()))
    .show(&ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(header_area_w, MATRIX_HEADER_H),
            egui::Sense::hover(),
        );
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        ui.painter().rect_filled(rect, 0.0, theme::surface_sunk());
        paint_timeline_axis(
            ui,
            canvas_min.x + owner_w,
            inner.top(),
            MATRIX_HEADER_H,
            model,
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.left(), rect.bottom()),
                egui::pos2(rect.right(), rect.bottom()),
            ],
            egui::Stroke::new(1.5, theme::border_strong()),
        );
    });

    // 左上角表头 Area。
    egui::Area::new(egui::Id::unique((
        "roadmap_matrix_corner_area",
        manuscript_id,
    )))
    .order(egui::Order::Middle)
    .movable(false)
    .interactable(false)
    .constrain(false)
    .fixed_pos(inner.min)
    .show(&ctx, |ui| {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(owner_w, MATRIX_HEADER_H), egui::Sense::hover());
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        ui.painter().rect_filled(rect, 0.0, theme::surface_sunk());
        ui.painter().text(
            egui::pos2(rect.left() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            "责任人 / 时段",
            egui::FontId::proportional(12.0),
            theme::text(),
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.left(), rect.bottom()),
                egui::pos2(rect.right(), rect.bottom()),
            ],
            egui::Stroke::new(1.5, theme::border_strong()),
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.right(), rect.top()),
                egui::pos2(rect.right(), rect.bottom()),
            ],
            egui::Stroke::new(1.5, theme::border_strong()),
        );
    });

    let (footer_rect, footer_resp) =
        ui.allocate_exact_size(egui::vec2(view_w, MATRIX_FOOTER_H), egui::Sense::hover());
    let footer_clip = egui::Rect::from_min_max(
        egui::pos2(out.inner_rect.left(), footer_rect.top()),
        egui::pos2(out.inner_rect.right(), footer_rect.bottom()),
    );
    ui.painter()
        .rect_filled(footer_clip, 0.0, theme::surface_sunk());
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            footer_clip.left_top(),
            egui::pos2(
                (footer_clip.left() + owner_w).min(footer_clip.right()),
                footer_clip.bottom(),
            ),
        ),
        0.0,
        theme::surface_sunk(),
    );
    ui.painter().line_segment(
        [
            egui::pos2(footer_clip.left(), footer_clip.top()),
            egui::pos2(footer_clip.right(), footer_clip.top()),
        ],
        egui::Stroke::new(1.5, theme::border_strong()),
    );
    ui.painter().text(
        egui::pos2(footer_clip.left() + 8.0, footer_clip.center().y),
        egui::Align2::LEFT_CENTER,
        "时段人次",
        egui::FontId::proportional(12.0),
        theme::text(),
    );
    let font_t = egui::FontId::proportional(12.0);
    for bi in 0..bucket_count {
        let left = footer_clip.left() + owner_w + bi as f32 * bucket_w - offset.x;
        if left + bucket_w < footer_clip.left() + owner_w || left > footer_clip.right() {
            continue;
        }
        // 只在不被左列盖住的区域绘制合计文字。
        let cx = left + bucket_w / 2.0;
        if cx < footer_clip.left() + owner_w + 4.0 || cx > footer_clip.right() - 2.0 {
            continue;
        }
        ui.painter().text(
            egui::pos2(cx, footer_clip.center().y),
            egui::Align2::CENTER_CENTER,
            per_bucket_total.get(bi).copied().unwrap_or(0).to_string(),
            font_t.clone(),
            theme::text(),
        );
    }
    footer_resp.on_hover_text(
        "时段合计：每列合计为该时段内所有负责人的人次之和，各时段之和等于顶部总人次。",
    );
    double_clicked_pos
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_side_panel(
    ui: &mut egui::Ui,
    selected: Option<(usize, usize)>,
    owners: &[OwnerInfo],
    model: &TimelineModel,
    refs: &[NodeRef<'_>],
    cells: &[Vec<MatrixCell>],
    width: f32,
    height: f32,
    date_granularity: DateGranularity,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let frame = egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .inner_margin(egui::Margin::same(10))
        .corner_radius(theme::chrome_radius(6));
    let mut prepared = frame.begin(ui);
    let inner_ui = &mut prepared.content_ui;
    let content_w = (width - 22.0).max(80.0);
    let content_h = (height - 22.0).max(60.0);
    inner_ui.set_width(content_w);
    inner_ui.set_min_height(content_h);
    draw_matrix_side_body_inner(
        inner_ui,
        selected,
        owners,
        model,
        refs,
        cells,
        date_granularity,
        pending_modal,
        archived,
        Some((content_w, content_h)),
    );
    prepared.end(ui);
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_side_body(
    ui: &mut egui::Ui,
    selected: Option<(usize, usize)>,
    owners: &[OwnerInfo],
    model: &TimelineModel,
    refs: &[NodeRef<'_>],
    cells: &[Vec<MatrixCell>],
    date_granularity: DateGranularity,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    draw_matrix_side_body_inner(
        ui,
        selected,
        owners,
        model,
        refs,
        cells,
        date_granularity,
        pending_modal,
        archived,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_side_body_inner(
    ui: &mut egui::Ui,
    selected: Option<(usize, usize)>,
    owners: &[OwnerInfo],
    model: &TimelineModel,
    refs: &[NodeRef<'_>],
    cells: &[Vec<MatrixCell>],
    date_granularity: DateGranularity,
    pending_modal: &mut Option<Modal>,
    archived: bool,
    fixed_slot: Option<(f32, f32)>,
) {
    ui.set_width(ui.available_width());
    let Some((oi, bi)) =
        selected.filter(|(oi, bi)| *oi < owners.len() && *bi < model.buckets.len())
    else {
        ui.label(
            egui::RichText::new("未选择时段")
                .strong()
                .color(theme::text()),
        );
        ui.label(
            egui::RichText::new("在左侧矩阵点击任意格子查看对应责任人的时段明细。")
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
        )
        .on_hover_text("点击左侧矩阵任意格子查看该时段节点明细");
        ui.add_space(6.0);
        // 顺便展示未排期节点，消灭右栏空白。
        let unplaced: Vec<(usize, NodeRef<'_>)> = refs
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, r)| node_due(r.node).is_none())
            .collect();
        if !unplaced.is_empty() {
            ui.label(
                egui::RichText::new(format!("未排期节点（{} 个）：", unplaced.len()))
                    .strong()
                    .color(theme::text()),
            );
            for (_, nr) in unplaced.iter().take(30) {
                draw_matrix_node_card(ui, nr, None, date_granularity, pending_modal, archived);
            }
        }
        return;
    };

    let owner = &owners[oi];
    let bucket = &model.buckets[bi];
    let bucket_title = bucket_range_text(model, bi);
    let cell = &cells[oi][bi];

    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(&owner.short)
                .strong()
                .color(theme::text()),
        );
        if !owner.role.is_empty() {
            ui.label(
                egui::RichText::new(&owner.role)
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
            );
        }
    });
    ui.label(
        egui::RichText::new(&bucket_title)
            .strong()
            .color(theme::text()),
    );
    if owner.is_unassigned {
        ui.label(
            egui::RichText::new(format!("本时段 {} 个未指派节点", cell.entries.len()))
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
        );
    } else {
        ui.label(
            egui::RichText::new(format!(
                "本时段 {} 个节点 · 主责 {} · 协作 {}",
                cell.entries.len(),
                cell.primary,
                cell.coop
            ))
            .size(theme::font_sizes::SMALL)
            .color(theme::text_soft()),
        );
    }
    if let Some(hint) = ui
        .ctx()
        .data(|d| d.get_temp::<String>(egui::Id::unique("road_matrix_double_hint_global")))
    {
        ui.label(
            egui::RichText::new(hint)
                .size(theme::font_sizes::SMALL)
                .color(theme::text()),
        );
    }
    ui.add_space(4.0);
    theme::hairline(ui);
    ui.add_space(4.0);

    let mut order = cell.entries.clone();
    order.sort_by(|a, b| {
        refs[*a]
            .task
            .code
            .cmp(&refs[*b].task.code)
            .then_with(|| refs[*a].node_index.cmp(&refs[*b].node_index))
    });

    let mut draw_cards = |ui: &mut egui::Ui| {
        if order.is_empty() {
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new("该时段暂无匹配节点。").color(theme::text_soft()),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new("可点击其它非空格查看节点，或调整上方筛选/视野条件。")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .wrap(),
            );
            return;
        }
        for ri in &order {
            let nr = refs[*ri];
            let is_primary = if owner.is_unassigned {
                false
            } else {
                road_node_owner_names(nr.node)
                    .first()
                    .map(|n| owner_identity_key(n) == owner.key)
                    .unwrap_or(false)
            };
            draw_matrix_node_card(
                ui,
                &nr,
                Some(is_primary),
                date_granularity,
                pending_modal,
                archived,
            );
        }
    };

    if let Some((w, _h)) = fixed_slot {
        // 宽屏：固定外框内三段式（上方信息已画，底部固定提示条，中部列表滚动）。
        // 用 allocate_exact_size 在父 ui 上推进游标与 min_rect，保证 Frame 高度精确等于外框高度。
        let item_gap = ui.spacing().item_spacing.y;
        let bottom_info_h = 26.0f32;
        let after_header_y = ui.cursor().min.y;
        let footer_top_target = ui.max_rect().bottom() - bottom_info_h - item_gap;
        let list_h = (footer_top_target - after_header_y - item_gap).max(30.0);
        let (list_rect, _) = ui.allocate_exact_size(egui::vec2(w, list_h), egui::Sense::hover());
        let mut list_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(list_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        list_ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical()
            .id_salt((
                "roadmap_matrix_side_scroll",
                owner.key.as_str(),
                date_iso(bucket.start),
            ))
            .max_height(list_h)
            .min_scrolled_height(list_h)
            .auto_shrink([false, false])
            .show(&mut list_ui, draw_cards);

        ui.add_space(2.0);
        let (footer_rect, _) =
            ui.allocate_exact_size(egui::vec2(w, bottom_info_h), egui::Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(footer_rect.left(), footer_rect.top()),
                egui::pos2(footer_rect.right(), footer_rect.top()),
            ],
            egui::Stroke::new(1.0, theme::border()),
        );
        ui.painter().text(
            egui::pos2(footer_rect.left() + 2.0, footer_rect.center().y),
            egui::Align2::LEFT_CENTER,
            if archived {
                "只读模式 · 点击查看详情"
            } else {
                "单击卡片打开 · 右键复制/移动"
            },
            egui::FontId::proportional(theme::font_sizes::SMALL),
            theme::text_soft(),
        );
    } else {
        // 窄屏 Detail：内容直接画在调用方唯一的外层 ScrollArea 里，不嵌套内层 ScrollArea。
        draw_cards(ui);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_node_card(
    ui: &mut egui::Ui,
    node: &NodeRef<'_>,
    is_primary: Option<bool>,
    date_granularity: DateGranularity,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let frame = egui::Frame::new()
        .fill(theme::surface_sunk())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(5))
        .inner_margin(egui::Margin::same(8));
    let card = theme::clickable_card(
        ui,
        ("roadmap_matrix_side_node", node.node.id.as_str()),
        frame,
        false,
        |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{}.{}",
                        node.task.code.trim(),
                        node.node_index + 1
                    ))
                    .strong()
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text()),
                );
                if let Some(primary) = is_primary {
                    theme::chip(
                        ui,
                        if primary { "主责" } else { "协作" },
                        theme::text(),
                        if primary {
                            theme::accent_soft()
                        } else {
                            theme::surface()
                        },
                    );
                }
                node_status_badge(ui, node.node.effective_status());
                ui.label(
                    egui::RichText::new(if node.node.due_date.trim().is_empty() {
                        "未排期".to_string()
                    } else {
                        week::format_due_compact(&node.node.due_date, date_granularity)
                    })
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_soft()),
                )
                .on_hover_text(week::format_due_full_tip(&node.node.due_date));
            });
            ui.add(
                egui::Label::new(
                    egui::RichText::new(node.node.name.trim())
                        .strong()
                        .color(theme::text()),
                )
                .wrap(),
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(node.task.name.trim())
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                )
                .truncate(),
            )
            .on_hover_text(node.task.name.trim());
        },
    );
    let response = card.response;
    node_card_context_menu(ui, &response, node, pending_modal, archived);
    if response.clicked() {
        open_node(pending_modal, node);
    }
    ui.add_space(4.0);
}

// ───────────────────────────── 推进看板 ─────────────────────────────

fn kanban_selected_key(manuscript_id: i64) -> egui::Id {
    egui::Id::unique(("road_kanban_selected_card", manuscript_id))
}

#[allow(clippy::too_many_arguments)]
fn kanban_view(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    filter: &mut RoadmapFilter,
    effective_filter: &RoadmapFilter,
    date_granularity: DateGranularity,
    selected_task: &mut Option<String>,
    pending_modal: &mut Option<Modal>,
    archived: bool,
    manuscript_id: i64,
) {
    let refs = collect_refs(doc, effective_filter);
    if refs.is_empty() {
        draw_overview_empty(ui, doc, filter, pending_modal, archived, 0.0);
        return;
    }

    let hints = [
        "尚未评定验收状态",
        "尚未启动，等待排期",
        "正在推进，检验部分达成",
        "检验条目全部达成",
        "已过到期日仍未闭环",
    ];
    let specs: Vec<(NodeStatus, &'static str)> = NodeStatus::ALL.into_iter().zip(hints).collect();

    let columns_nodes: Vec<Vec<NodeRef<'_>>> = specs
        .iter()
        .map(|(status, _)| {
            let mut nodes: Vec<NodeRef<'_>> = refs
                .iter()
                .copied()
                .filter(|node| node.node.effective_status() == *status)
                .collect();
            nodes.sort_by(|a, b| {
                let da = node_due(a.node);
                let db = node_due(b.node);
                (da.is_none(), da, a.task.code.trim(), a.node_index).cmp(&(
                    db.is_none(),
                    db,
                    b.task.code.trim(),
                    b.node_index,
                ))
            });
            nodes
        })
        .collect();

    let narrow = ui.available_width() < 1000.0;
    let gap = if narrow { 6.0f32 } else { 8.0f32 };
    let n = specs.len();
    let avail_w = ui.available_width().max(1.0);
    let width = if narrow {
        236.0
    } else {
        ((avail_w - gap * (n as f32 - 1.0)) / n as f32).max(176.0)
    };

    let mut scroll_to_col: Option<usize> = None;
    if narrow {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().item_spacing.y = 0.0;
            for (ci, (status, _)) in specs.iter().enumerate() {
                let label = status.label();
                let count = columns_nodes[ci].len();
                let chip_text = format!("{label} {count}");
                let font = grid::font_ui(11.5);
                let galley = ui.painter().layout_no_wrap(chip_text, font, theme::text());
                let pill_w = (galley.size().x + 24.0).max(54.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(pill_w, 24.0), egui::Sense::hover());
                let resp = ui
                    .interact(
                        rect,
                        egui::Id::unique(("road_kanban_anchor", manuscript_id, ci)),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, format!("定位到{label}列"))
                });
                ui.painter()
                    .rect_filled(rect, 12.0, status_soft_bg(*status));
                ui.painter().rect_stroke(
                    rect,
                    12.0,
                    egui::Stroke::new(
                        1.0,
                        if *status == NodeStatus::None {
                            theme::border_strong()
                        } else {
                            theme::border()
                        },
                    ),
                    egui::StrokeKind::Inside,
                );
                ui.painter().circle_filled(
                    egui::pos2(rect.left() + 8.0, rect.center().y),
                    3.0,
                    status_color(*status),
                );
                ui.painter().galley(
                    egui::pos2(rect.left() + 14.0, rect.center().y - galley.size().y * 0.5),
                    galley,
                    theme::text(),
                );
                let resp = resp.on_hover_text(format!("滚动定位到「{label}」列（{count} 个节点）"));
                if resp.clicked() {
                    scroll_to_col = Some(ci);
                }
            }
        });
        ui.add_space(4.0);
    }

    let avail_h = ui.available_height().max(100.0);
    let mut selected_card = ui
        .ctx()
        .data(|d| d.get_temp::<Option<String>>(kanban_selected_key(manuscript_id)))
        .flatten();

    let out = egui::ScrollArea::horizontal()
        .id_salt(("roadmap_kanban_scroll", manuscript_id))
        .animated(false)
        .scroll([true, false])
        .max_height(avail_h)
        .min_scrolled_height(0.0)
        .auto_shrink([false, false])
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .show(ui, |ui| {
            let column_height = (ui.available_height() - 4.0).max(60.0);
            ui.spacing_mut().item_spacing.x = gap;
            ui.spacing_mut().item_spacing.y = 0.0;
            let col_rects: Vec<egui::Rect> = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut rects = Vec::with_capacity(specs.len());
                    for ((status, hint), nodes) in specs.iter().zip(columns_nodes.iter()) {
                        let col_rect = draw_kanban_column(
                            ui,
                            *status,
                            hint,
                            nodes,
                            width,
                            column_height,
                            date_granularity,
                            &mut selected_card,
                            selected_task,
                            pending_modal,
                            archived,
                        );
                        rects.push(col_rect);
                    }
                    rects
                })
                .inner;
            if let Some(ci) = scroll_to_col
                && let Some(target) = col_rects.get(ci)
            {
                ui.scroll_to_rect(*target, Some(egui::Align::Min));
            }
        });

    if ui.ctx().memory(|m| m.top_modal_layer().is_none())
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.input(|i| i.key_pressed(egui::Key::Enter))
        && let Some(sel_id) = selected_card.as_deref()
        && let Some(nr) = refs.iter().find(|r| r.node.id == sel_id)
    {
        open_node(pending_modal, nr);
    }

    let _ = out.inner_rect;
    ui.ctx().data_mut(|d| {
        d.insert_temp(kanban_selected_key(manuscript_id), selected_card);
        #[cfg(test)]
        d.insert_temp(
            egui::Id::unique(("road_test_kanban_viewport", manuscript_id)),
            (out.inner_rect, out.state.clamped_offset().x),
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_kanban_column(
    ui: &mut egui::Ui,
    status: NodeStatus,
    hint: &str,
    nodes: &[NodeRef<'_>],
    width: f32,
    height: f32,
    date_granularity: DateGranularity,
    selected_card: &mut Option<String>,
    selected_task: &mut Option<String>,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) -> egui::Rect {
    let label = status.label();
    let (col_rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let inner = col_rect.shrink2(egui::vec2(6.0, 6.0));
    let bg = if status == NodeStatus::Delayed {
        mix_color(theme::surface_sunk(), theme::danger_soft(), 0.35)
    } else {
        theme::surface_sunk()
    };
    ui.painter()
        .rect_filled(col_rect, theme::chrome_radius(7), bg);
    ui.painter().rect_stroke(
        col_rect,
        theme::chrome_radius(7),
        egui::Stroke::new(
            1.0,
            if status == NodeStatus::Delayed {
                theme::danger()
            } else {
                theme::border()
            },
        ),
        egui::StrokeKind::Inside,
    );

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(child.clip_rect().intersect(inner));

    // 固定头部：色点/图标 + 标题 + 内联提示 + 计数徽标，底部 hairline。
    let header_rect =
        egui::Rect::from_min_max(inner.min, egui::pos2(inner.right(), inner.top() + 30.0));
    // 用五种不同状态图标代替四枚同形圆点：即使某主题相近色也不只靠颜色区分状态。
    if status == NodeStatus::None {
        child.painter().circle_stroke(
            egui::pos2(header_rect.left() + 10.0, header_rect.center().y),
            5.0,
            egui::Stroke::new(1.6, status_color(NodeStatus::None)),
        );
    } else {
        status_menu_icon(status)
            .image_sized(14.0)
            .tint(status_color(status))
            .paint_at(
                &child,
                egui::Rect::from_center_size(
                    egui::pos2(header_rect.left() + 10.0, header_rect.center().y),
                    egui::vec2(14.0, 14.0),
                ),
            );
    }
    let header_label_font = grid::font_h1(13.5);
    let label_galley =
        child
            .painter()
            .layout_no_wrap(label.to_owned(), header_label_font, theme::text());
    let label_w = label_galley.size().x;
    child.painter().galley(
        egui::pos2(
            header_rect.left() + 21.0,
            header_rect.center().y - label_galley.size().y * 0.5,
        ),
        label_galley,
        theme::text(),
    );
    // 计数胶囊（文字高对比 text）。
    let count_text = nodes.len().to_string();
    let font12 = egui::FontId::proportional(theme::font_sizes::SMALL);
    let cnt_galley =
        child
            .painter()
            .layout_no_wrap(count_text.clone(), font12.clone(), theme::text());
    let pill_w = (cnt_galley.size().x + 14.0).max(28.0);
    let pill_rect = egui::Rect::from_center_size(
        egui::pos2(
            header_rect.right() - pill_w / 2.0 - 2.0,
            header_rect.center().y,
        ),
        egui::vec2(pill_w, 20.0),
    );
    child
        .painter()
        .rect_filled(pill_rect, 10.0, status_soft_bg(status));
    child.painter().rect_stroke(
        pill_rect,
        10.0,
        egui::Stroke::new(
            1.0,
            if status == NodeStatus::None {
                theme::border_strong()
            } else {
                status_soft_bg(status)
            },
        ),
        egui::StrokeKind::Inside,
    );
    child.painter().galley(
        egui::pos2(
            pill_rect.center().x - cnt_galley.size().x / 2.0,
            header_rect.center().y - cnt_galley.size().y / 2.0,
        ),
        cnt_galley,
        theme::text(),
    );
    // 中间位置在宽度允许时写简短提示。
    let hint_left = header_rect.left() + 21.0 + label_w + 6.0;
    let hint_right = pill_rect.left() - 8.0;
    if hint_right - hint_left >= 36.0 {
        let hint_show = ellipsize_width(
            &child,
            hint,
            hint_right - hint_left,
            theme::font_sizes::SMALL,
        );
        child.painter().text(
            egui::pos2(hint_left, header_rect.center().y),
            egui::Align2::LEFT_CENTER,
            hint_show,
            font12.clone(),
            theme::text_soft(),
        );
    }
    child.painter().line_segment(
        [
            egui::pos2(inner.left(), header_rect.bottom()),
            egui::pos2(inner.right(), header_rect.bottom()),
        ],
        egui::Stroke::new(1.0, theme::border()),
    );
    let head_resp = child.interact(
        header_rect,
        egui::Id::unique(("road_kanban_head", status.as_str())),
        egui::Sense::hover(),
    );
    head_resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Label,
            ui.is_enabled(),
            format!("看板列标题 {label}"),
        )
    });
    head_resp.on_hover_text(format!("{label}：{hint}（{count_text} 项）"));

    let list_top = header_rect.bottom() + 4.0;
    let list_bottom = inner.bottom();
    let whole_slots = ((list_bottom - list_top) / KANBAN_CARD_SLOT_H)
        .floor()
        .max(1.0) as usize;
    let visible_slots = whole_slots.min(nodes.len().max(1));
    let snapped_h = (visible_slots as f32 * KANBAN_CARD_SLOT_H).min(list_bottom - list_top);
    let list_bottom = if nodes.is_empty() {
        list_bottom
    } else {
        (list_top + snapped_h).min(list_bottom)
    };
    let list_rect = egui::Rect::from_min_max(
        egui::pos2(inner.left(), list_top),
        egui::pos2(inner.right(), list_bottom),
    );
    let list_h = list_rect.height().max(20.0);

    let mut list_ui = child.new_child(
        egui::UiBuilder::new()
            .max_rect(list_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    list_ui.set_clip_rect(list_rect.intersect(child.clip_rect()));
    let col_scroll = egui::ScrollArea::vertical()
        .id_salt(("roadmap_kanban_column", status.as_str()))
        .max_height(list_h)
        .min_scrolled_height(list_h)
        .auto_shrink([false, false])
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .show_viewport(&mut list_ui, |ui, viewport| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if nodes.is_empty() {
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("当前筛选下无{label}节点"))
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    )
                    .wrap(),
                );
                return;
            }
            let total_n = nodes.len();
            let first = ((viewport.min.y / KANBAN_CARD_SLOT_H).floor().max(0.0) as usize)
                .saturating_sub(1)
                .min(total_n);
            let end = (((viewport.max.y / KANBAN_CARD_SLOT_H).ceil().max(0.0) as usize) + 1)
                .min(total_n)
                .max(first);
            let card_w = ui.available_width();
            if first > 0 {
                ui.allocate_exact_size(
                    egui::vec2(card_w, first as f32 * KANBAN_CARD_SLOT_H),
                    egui::Sense::hover(),
                );
            }
            for node in nodes.iter().take(end).skip(first) {
                let (slot_rect, _) = ui.allocate_exact_size(
                    egui::vec2(card_w, KANBAN_CARD_SLOT_H),
                    egui::Sense::hover(),
                );
                kanban_card(
                    ui,
                    slot_rect,
                    node,
                    selected_card,
                    selected_task,
                    date_granularity,
                    pending_modal,
                    archived,
                );
            }
            if end < total_n {
                ui.allocate_exact_size(
                    egui::vec2(card_w, (total_n - end) as f32 * KANBAN_CARD_SLOT_H),
                    egui::Sense::hover(),
                );
            }
        });
    let _ = col_scroll.content_size.y;
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            egui::Id::unique(("road_test_kanban_col_scroll", status.as_str())),
            (col_scroll.id, list_rect, col_scroll.content_size.y),
        );
    });

    col_rect
}

fn draw_card_text_slot(
    ui: &mut egui::Ui,
    h: f32,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    max_rows: usize,
) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    if text.trim().is_empty() {
        return;
    }
    let lh = grid::line_height_of(&font);
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::text::TextFormat {
            font_id: font,
            color,
            line_height: Some(lh),
            ..Default::default()
        },
    );
    job.wrap.max_width = rect.width().max(8.0);
    job.wrap.max_rows = max_rows.max(1);
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(rect.min, galley, color);
}

#[allow(clippy::too_many_arguments)]
fn kanban_card(
    ui: &mut egui::Ui,
    slot_rect: egui::Rect,
    node_ref: &NodeRef<'_>,
    selected_card: &mut Option<String>,
    selected_task: &mut Option<String>,
    date_granularity: DateGranularity,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let node = node_ref.node;
    let card_rect = egui::Rect::from_min_max(
        slot_rect.min,
        egui::pos2(
            slot_rect.right(),
            (slot_rect.top() + KANBAN_CARD_H).min(slot_rect.bottom()),
        ),
    );
    let selected = selected_card.as_deref() == Some(node.id.as_str());
    let card_resp = ui.interact(
        card_rect,
        egui::Id::unique(("roadmap_kanban_card", node.id.as_str())),
        egui::Sense::click(),
    );
    let fill = if selected {
        theme::accent_soft()
    } else if card_resp.hovered() {
        theme::surface_hover()
    } else {
        theme::surface()
    };
    let stroke_c = if selected {
        theme::accent()
    } else if card_resp.hovered() {
        theme::border_strong()
    } else {
        theme::border()
    };
    ui.painter()
        .rect_filled(card_rect, theme::chrome_radius(6), fill);
    ui.painter().rect_stroke(
        card_rect,
        theme::chrome_radius(6),
        egui::Stroke::new(if selected { 1.8 } else { 1.0 }, stroke_c),
        egui::StrokeKind::Inside,
    );
    let card_label = format!("看板卡片 {}", node.name.trim());
    card_resp
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, card_label.clone()));

    let (done, total) = acceptance_counts(node);
    let status = node.effective_status();

    let inner_rect = card_rect.shrink2(egui::vec2(10.0, 6.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(card_rect.intersect(ui.clip_rect()));
    child.style_mut().interaction.selectable_labels = false;
    child.spacing_mut().item_spacing.y = 2.0;
    child.spacing_mut().interact_size.y = 16.0;

    {
        let (meta_rect, _) = child.allocate_exact_size(
            egui::vec2(child.available_width(), 16.0),
            egui::Sense::hover(),
        );
        let due_text = if node.due_date.trim().is_empty() {
            "未排期".to_string()
        } else {
            grid_due_text(&node.due_date, date_granularity)
        };
        let date_font = grid::font_ui(11.5);
        let date_g =
            child
                .painter()
                .layout_no_wrap(due_text.clone(), date_font.clone(), theme::text_soft());
        let date_x = (meta_rect.right() - date_g.size().x).max(meta_rect.left() + 20.0);
        let left_text = format!(
            "{} · {}",
            node_ref.category.name.trim(),
            node_ref.task.code.trim()
        );
        let left_font = grid::font_ui(11.0);
        let mut job = egui::text::LayoutJob::single_section(
            left_text,
            egui::text::TextFormat {
                font_id: left_font,
                color: theme::text_soft(),
                line_height: Some(16.0),
                ..Default::default()
            },
        );
        job.wrap.max_width = (date_x - meta_rect.left() - 8.0).max(24.0);
        job.wrap.max_rows = 1;
        job.wrap.overflow_character = Some('…');
        let left_g = child.painter().layout_job(job);
        child
            .painter()
            .galley(meta_rect.min, left_g, theme::text_soft());
        child.painter().galley(
            egui::pos2(date_x, meta_rect.center().y - date_g.size().y * 0.5),
            date_g,
            theme::text_soft(),
        );
        let date_hit = egui::Rect::from_min_max(
            egui::pos2(date_x, meta_rect.top()),
            meta_rect.right_bottom(),
        );
        child
            .interact(
                date_hit,
                egui::Id::unique(("road_kanban_due_hover", node.id.as_str())),
                egui::Sense::hover(),
            )
            .on_hover_text(week::format_due_full_tip(&node.due_date));
    }

    let title_font = grid::font_body(13.5);
    let title_h = grid::line_height_of(&title_font) * 2.0;
    draw_card_text_slot(
        &mut child,
        title_h,
        node.name.trim(),
        title_font,
        theme::text(),
        2,
    );

    draw_card_text_slot(
        &mut child,
        17.5,
        &format!("任务：{}", node_ref.task.name.trim()),
        grid::font_ui(12.0),
        theme::text_soft(),
        1,
    );

    let mut owner_names: Vec<String> = Vec::new();
    for raw in road_node_owner_names(node) {
        let short = owner_short_name(&raw);
        if !owner_names.contains(&short) {
            owner_names.push(short);
        }
    }
    let owners_display = if owner_names.is_empty() {
        "未填责任人".to_string()
    } else {
        owner_names.join("、")
    };
    draw_card_text_slot(
        &mut child,
        17.5,
        &owners_display,
        grid::font_ui(12.0),
        theme::text(),
        1,
    );

    {
        let (slot, _) = child.allocate_exact_size(
            egui::vec2(child.available_width(), 18.0),
            egui::Sense::hover(),
        );
        if total > 0 {
            let label_text = format!("检验达成 {done}/{total}");
            let label_font = grid::font_ui(11.5);
            let lg = child
                .painter()
                .layout_no_wrap(label_text, label_font, theme::text());
            let track_w = (slot.width() - lg.size().x - 8.0).max(32.0);
            let track = egui::Rect::from_min_size(
                egui::pos2(slot.left(), slot.center().y - 4.0),
                egui::vec2(track_w, 8.0),
            );
            child
                .painter()
                .rect_filled(track, 3.0, theme::surface_sunk());
            child.painter().rect_stroke(
                track,
                3.0,
                egui::Stroke::new(1.0, theme::border_strong()),
                egui::StrokeKind::Inside,
            );
            if done > 0 {
                let it = track.shrink(1.0);
                let ratio = (done as f32 / total as f32).clamp(0.0, 1.0);
                let fw = (it.width() * ratio).max(2.5).min(it.width());
                child.painter().rect_filled(
                    egui::Rect::from_min_size(it.min, egui::vec2(fw, it.height())),
                    2.0,
                    status_color(status),
                );
            }
            child.painter().galley(
                egui::pos2(track.right() + 6.0, slot.center().y - lg.size().y * 0.5),
                lg,
                theme::text(),
            );
        } else {
            let font = grid::font_ui(11.5);
            child.painter().text(
                egui::pos2(slot.left(), slot.center().y),
                egui::Align2::LEFT_CENTER,
                format!("未设检验标准 · {}", status.label()),
                font,
                theme::text_soft(),
            );
        }
    }

    let owners_full = road_node_owner_names(node).join("、");
    let units_full = node
        .responsible
        .iter()
        .map(|p| p.unit.trim())
        .filter(|u| !u.is_empty())
        .collect::<Vec<_>>()
        .join("、");
    let status_hint = format!(
        "{}\n类别：{} · 任务：{}\n状态：{} · 到期：{}\n责任人：{}\n责任单位：{}\n单击选中，双击或 Enter {}",
        node.name.trim(),
        node_ref.category.name.trim(),
        node_ref.task.name.trim(),
        status.label(),
        week::format_due_full_tip(&node.due_date),
        if owners_full.is_empty() {
            "未填写".to_string()
        } else {
            owners_full
        },
        if units_full.is_empty() {
            "未填写".to_string()
        } else {
            units_full
        },
        if archived {
            "查看只读详情"
        } else {
            "编辑"
        }
    );
    let response = card_resp.on_hover_text(status_hint);
    node_card_context_menu(ui, &response, node_ref, pending_modal, archived);
    if response.clicked() {
        *selected_card = Some(node.id.clone());
        *selected_task = Some(node_ref.task.id.clone());
        response.request_focus();
    }
    if response.double_clicked() && !crate::work_plan_ui::modal_click_guarded(ui) {
        open_node(pending_modal, node_ref);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ThemeName;
    use crate::work_plan::{AcceptItem, Responsible};

    fn node(name: &str, due: &str, owners: &[&str]) -> RoadNode {
        RoadNode {
            id: name.into(),
            name: name.into(),
            due_date: week::normalize_due_date(due),
            responsible: owners
                .iter()
                .map(|owner| Responsible {
                    unit: "办公室".into(),
                    owner: (*owner).into(),
                })
                .collect(),
            acceptance_items: vec![AcceptItem {
                text: "验收".into(),
                done: false,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn collect_gantt_tasks_includes_empty_tasks_without_filters_but_not_when_filtered() {
        let mut doc = RoadmapDoc::blank("空任务甘特测试");
        doc.categories = vec![RoadCategory {
            id: "c1".into(),
            name: "课程".into(),
            tasks: vec![
                RoadTask {
                    id: "t1".into(),
                    code: "1".into(),
                    name: "有节点任务".into(),
                    nodes: vec![node("n1", "2026-03", &[])],
                    ..Default::default()
                },
                RoadTask {
                    id: "t-empty".into(),
                    code: "2".into(),
                    name: "空任务".into(),
                    nodes: Vec::new(),
                    ..Default::default()
                },
            ],
        }];
        let empty_filter = RoadmapFilter::default();
        let rows = collect_gantt_tasks(&doc, &empty_filter);
        assert_eq!(rows.len(), 2);
        assert!(
            rows[1].node_indices.is_empty(),
            "0 节点空任务在无筛选时应显示"
        );

        let filtered = RoadmapFilter {
            keyword: "有节点".into(),
            ..Default::default()
        };
        let rows_filtered = collect_gantt_tasks(&doc, &filtered);
        assert_eq!(rows_filtered.len(), 1);
        assert_eq!(rows_filtered[0].task_index, 0);
    }

    #[test]
    fn owners_use_identity_key_and_matrix_footer_sums_match_heading_total() {
        let doc_node1 = node("a", "2026-03", &["周明（教务处）", "林悦"]);
        let doc_node2 = node("b", "2026-04", &["周明（学工部）"]);
        let doc_node3 = node("c", "2026-03", &[]); // 未指派
        let cat = RoadCategory {
            id: "c1".into(),
            name: "类别".into(),
            tasks: vec![RoadTask {
                id: "t1".into(),
                code: "1".into(),
                name: "任务".into(),
                nodes: vec![doc_node1, doc_node2, doc_node3],
                ..Default::default()
            }],
        };
        let doc = RoadmapDoc {
            categories: vec![cat],
            ..RoadmapDoc::default()
        };
        let refs = collect_refs(&doc, &RoadmapFilter::default());
        let owners = owners_from_refs(&refs);
        // 两个同名不同括注的「周明」分成两行，再加「林悦」与「未指派」虚拟行，共 4 行。
        assert_eq!(
            owners.len(),
            4,
            "同名不同角色应分行，且包含未指派行：{owners:?}"
        );
        assert!(owners.iter().any(|o| o.is_unassigned));

        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
        let model = TimelineModel::new(
            d(2026, 1, 1),
            d(2027, 1, 1),
            TimelineGranularity::Month,
            960.0,
        );
        let (cells, unassigned_count) = build_matrix_cells(&refs, &owners, &model);
        assert_eq!(unassigned_count, 1);
        let (per_bucket, grand_total, per_row) = matrix_totals(&cells, model.buckets.len());
        // 人次：节点 a 有 2 人计 2 人次，节点 b 1 人计 1，未指派节点 c 计 1 -> 总 4。
        assert_eq!(grand_total, 4);
        assert_eq!(per_bucket.iter().sum::<usize>(), grand_total);
        assert_eq!(per_row.iter().sum::<usize>(), grand_total);
        let mar_idx = model.bucket_index_of(d(2026, 3, 1)).expect("含 3 月桶");
        let apr_idx = model.bucket_index_of(d(2026, 4, 1)).expect("含 4 月桶");
        assert_eq!(
            per_bucket[mar_idx], 3,
            "3 月桶应有 a 的两人 + c 的未指派共 3 格计数"
        );
        assert_eq!(per_bucket[apr_idx], 1, "4 月桶应有 b 的 1 格计数");
        for (oi, row) in cells.iter().enumerate() {
            for cell in row {
                if !owners[oi].is_unassigned {
                    assert_eq!(cell.primary + cell.coop, cell.entries.len());
                }
            }
        }
    }

    #[test]
    fn matrix_tints_and_bars_keep_contrast_across_all_six_presets() {
        for name in ThemeName::ALL {
            let palette = theme::by_name(name);
            for count in [0usize, 1, 2, 3, 4, 7, 20] {
                let bg = matrix_cell_bg(palette.surface, palette.accent, count);
                let text_ratio = contrast_ratio(palette.text, bg);
                assert!(
                    text_ratio >= 4.5,
                    "主题 {:?} count={count} 正文对比 {text_ratio:.2} < 4.5",
                    name
                );
                let bar_fg = matrix_bar_fg(palette.accent, palette.text_soft, bg);
                let bar_ratio = contrast_ratio(bar_fg, bg);
                assert!(
                    bar_ratio >= 3.0,
                    "主题 {:?} count={count} 强度条对比 {bar_ratio:.2} < 3.0",
                    name
                );
            }
        }
    }

    #[test]
    fn gantt_and_matrix_share_timeline_buckets_for_1_3_5_year_horizons() {
        let filter = RoadmapFilter::default();
        for (preset, expect_buckets, expect_unit) in [
            (HorizonPreset::Year1, 12usize, TimelineGranularity::Month),
            (HorizonPreset::Year3, 12usize, TimelineGranularity::Quarter),
            (HorizonPreset::Year5, 10usize, TimelineGranularity::HalfYear),
        ] {
            let (start, end, _) = timeline::resolve_window(
                &filter,
                preset,
                TimelineGranularity::Auto,
                None,
                NaiveDate::from_ymd_opt(2026, 1, 15).unwrap(),
                0,
            );
            let model = TimelineModel::new(start, end, TimelineGranularity::Auto, 960.0);
            assert_eq!(model.buckets.len(), expect_buckets);
            assert_eq!(model.unit, expect_unit);
        }
    }

    #[test]
    fn manual_status_editable_matrix_width_budget_and_summary_labels_pure() {
        let mut n = node("n-status", "2026-06", &["周明"]);
        assert!(!manual_status_editable(&n), "有验收条目时状态由检验推导");
        n.acceptance_items.clear();
        n.acceptance = "旧文本标准".into();
        assert!(
            !manual_status_editable(&n),
            "acceptance 文本回退仍产生条目时 effective_status 也非纯手动"
        );
        n.acceptance.clear();
        assert!(
            manual_status_editable(&n),
            "无条目无回退文本时是手动状态节点"
        );

        let (wide, side_w, table_w, budget, gap) = matrix_layout_widths(1256.0, 158.0, 4.0);
        assert!(wide);
        assert!(
            (budget - (table_w - 2.0 - 158.0 - 4.0 - 4.0)).abs() < 0.01,
            "模型时间预算须留出外框与滚动条安全余量：budget={budget}, table_w={table_w}"
        );
        let table_actual_inner_w = (table_w - 2.0 - 158.0 - 4.0).max(160.0);
        assert!(
            budget <= table_actual_inner_w,
            "预算不超真实 ScrollArea 内时间区宽度"
        );
        assert!(side_w + gap + table_w <= 1256.0 + 0.01);

        let mut doc = RoadmapDoc::blank("摘要测试");
        doc.categories.push(RoadCategory {
            id: "cs".into(),
            name: "类".into(),
            tasks: vec![RoadTask {
                id: "ts".into(),
                code: "1".into(),
                name: "任务".into(),
                nodes: vec![node("sn", "2026-06-15", &[])],
                ..Default::default()
            }],
        });
        let s = filter_summary(&doc, &RoadmapFilter::default(), RoadmapView::Kanban)
            .expect("看板摘要存在");
        assert!(
            s.contains("检验达成率") && !s.contains("验收 0/0"),
            "摘要标签清晰：{s}"
        );
        let g = filter_summary(&doc, &RoadmapFilter::default(), RoadmapView::Gantt)
            .expect("甘特摘要存在");
        assert!(
            g.contains("检验达成") && g.contains("逾期"),
            "甘特摘要标签清晰：{g}"
        );

        assert!(drain_actions_test_empty_isolated());
    }

    fn drain_actions_test_empty_isolated() -> bool {
        let ctx = egui::Context::default();
        assert!(drain_actions(&ctx).is_empty());
        queue_action(
            &ctx,
            OverviewAction::SetManualStatus {
                node_id: "q-node".into(),
                status: NodeStatus::Doing,
            },
        );
        let drained = drain_actions(&ctx);
        assert_eq!(drained.len(), 1);
        assert!(drain_actions(&ctx).is_empty());
        true
    }
}
