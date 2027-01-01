//! 路线图的三种总览视图：战略全景（十六个月时间轴）、责任矩阵和推进看板。
//!
//! 三者与明细网格读取同一份 `RoadmapDoc` 和 `RoadmapFilter`，点击任务 / 节点都
//! 回到既有的节点编辑弹窗。这里只负责“看”的聚合与浏览状态，不另建数据模型或保存链。

use super::{node_matches_filter, status_color};
use crate::theme;
use crate::time_util::Datelike;
use crate::work_plan::{
    NodeStatus, RoadCategory, RoadNode, RoadTask, RoadmapDoc, RoadmapFilter, week,
};
use crate::work_plan_ui::{Modal, RoadmapView, owner_role, owner_short_name};
use eframe::egui;
use std::collections::HashSet;

const GANTT_PAGE_SIZE: usize = 10;
const KANBAN_PREVIEW: usize = 4;
const MATRIX_OWNER_W: f32 = 142.0;
const MATRIX_MONTH_W: f32 = 48.0;

type YearMonth = (i32, u32);

#[derive(Clone, Copy)]
struct NodeRef<'a> {
    category_index: usize,
    task_index: usize,
    node_index: usize,
    category: &'a RoadCategory,
    task: &'a RoadTask,
    node: &'a RoadNode,
}

#[derive(Clone, Debug)]
struct OwnerInfo {
    short: String,
    role: String,
    raw: String,
}

struct GanttItem<'a> {
    category_index: usize,
    task_index: usize,
    category: &'a RoadCategory,
    task: &'a RoadTask,
    nodes: Vec<NodeRef<'a>>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_view(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    view: RoadmapView,
    filter: &mut RoadmapFilter,
    gantt_page: &mut usize,
    matrix_cell: &mut Option<(String, String)>,
    kanban_expanded: &mut [bool; 4],
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    match view {
        RoadmapView::Gantt => gantt_view(ui, doc, filter, gantt_page, pending_modal, archived),
        RoadmapView::Matrix => matrix_view(ui, doc, filter, matrix_cell, pending_modal, archived),
        RoadmapView::Kanban => {
            kanban_view(ui, doc, filter, kanban_expanded, pending_modal, archived)
        }
        RoadmapView::Grid => {}
    }
}

fn collect_refs<'a>(doc: &'a RoadmapDoc, filter: &RoadmapFilter) -> Vec<NodeRef<'a>> {
    let mut refs = Vec::new();
    let category_filter = filter.category.trim();
    for (ci, category) in doc.categories.iter().enumerate() {
        if !category_filter.is_empty() && !category.name.contains(category_filter) {
            continue;
        }
        for (ti, task) in category.tasks.iter().enumerate() {
            for (ni, node) in task.nodes.iter().enumerate() {
                if node_matches_filter(filter, task, node) {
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

fn month_key(raw: &str) -> Option<YearMonth> {
    week::parse_ym(raw).or_else(|| week::parse_due_ym(raw))
}

fn add_months((year, month): YearMonth, offset: i32) -> YearMonth {
    let zero = year * 12 + month as i32 - 1 + offset;
    (zero.div_euclid(12), (zero.rem_euclid(12) + 1) as u32)
}

fn timeline_months(doc: &RoadmapDoc) -> Vec<YearMonth> {
    let mut bounds: Option<(YearMonth, YearMonth)> = None;
    for category in &doc.categories {
        for task in &category.tasks {
            for node in &task.nodes {
                if let Some(month) = month_key(&node.due_ym) {
                    bounds = Some(match bounds {
                        Some((min, max)) => (min.min(month), max.max(month)),
                        None => (month, month),
                    });
                }
            }
        }
    }
    let (min, max) = bounds.unwrap_or_else(|| {
        let today = crate::time_util::Local::now().date_naive();
        let current = (today.year(), today.month());
        (current, current)
    });
    let span = ((max.0 - min.0) * 12 + max.1 as i32 - min.1 as i32 + 1).max(1) as usize;
    let count = span.max(16);
    (0..count)
        .map(|offset| add_months(min, offset as i32))
        .collect()
}

fn month_string(month: YearMonth) -> String {
    format!("{:04}-{:02}", month.0, month.1)
}

fn month_cn(month: YearMonth) -> String {
    format!("{}年{}月", month.0, month.1)
}

fn month_dot(month: YearMonth) -> String {
    format!("{}.{:02}", month.0, month.1)
}

fn acceptance_counts(node: &RoadNode) -> (usize, usize) {
    let items = node.acceptance_list();
    (items.iter().filter(|item| item.done).count(), items.len())
}

fn node_soft_bg(status: NodeStatus) -> egui::Color32 {
    match status {
        NodeStatus::None | NodeStatus::Todo => theme::surface_sunk(),
        NodeStatus::Doing => theme::accent_soft(),
        NodeStatus::Done => theme::success_soft(),
        NodeStatus::Delayed => theme::danger_soft(),
    }
}

fn mix(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    egui::Color32::from_rgba_unmultiplied(
        lerp(a.r(), b.r()),
        lerp(a.g(), b.g()),
        lerp(a.b(), b.b()),
        255,
    )
}

fn view_heading(ui: &mut egui::Ui, title: &str, description: &str, stats: &[(&str, String)]) {
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(title).strong());
        ui.weak(description);
        ui.separator();
        for (label, value) in stats {
            ui.weak(format!("{label} {value}"));
        }
    });
    ui.add_space(4.0);
}

fn empty_panel(ui: &mut egui::Ui, message: &str) {
    egui::Frame::new()
        .fill(theme::surface_sunk())
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.weak(message);
        });
}

fn pager(ui: &mut egui::Ui, page: &mut usize, total: usize, page_size: usize, noun: &str) {
    if total == 0 {
        return;
    }
    let pages = total.div_ceil(page_size).max(1);
    *page = (*page).min(pages - 1);
    let from = *page * page_size + 1;
    let to = ((*page + 1) * page_size).min(total);
    ui.horizontal(|ui| {
        ui.weak(format!("第 {from}–{to} {noun}，共 {total} {noun}"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(*page + 1 < pages, egui::Button::new("下一页"))
                .clicked()
            {
                *page += 1;
            }
            ui.label(format!("{}/{}", *page + 1, pages));
            if ui
                .add_enabled(*page > 0, egui::Button::new("上一页"))
                .clicked()
            {
                *page -= 1;
            }
        });
    });
}

fn open_node(pending_modal: &mut Option<Modal>, node: &NodeRef<'_>) {
    *pending_modal = Some(Modal::Node {
        category: node.category_index,
        task: node.task_index,
        editing: Some(node.node_index),
        node: node.node.clone(),
    });
}

fn gantt_view(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    filter: &mut RoadmapFilter,
    page: &mut usize,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let refs = collect_refs(doc, filter);
    let months = timeline_months(doc);
    let mut items: Vec<GanttItem<'_>> = Vec::new();
    for node in &refs {
        if let Some(item) = items.iter_mut().find(|item| {
            item.category_index == node.category_index && item.task_index == node.task_index
        }) {
            item.nodes.push(*node);
        } else {
            items.push(GanttItem {
                category_index: node.category_index,
                task_index: node.task_index,
                category: node.category,
                task: node.task,
                nodes: vec![*node],
            });
        }
    }
    let (done, total) = refs.iter().fold((0, 0), |(done, total), node| {
        let (d, t) = acceptance_counts(node.node);
        (done + d, total + t)
    });
    let delayed = refs
        .iter()
        .filter(|node| node.node.effective_status() == NodeStatus::Delayed)
        .count();
    let unplaced = refs
        .iter()
        .filter(|node| month_key(&node.node.due_ym).is_none())
        .count();
    let mut stats = vec![
        ("任务", items.len().to_string()),
        ("节点", refs.len().to_string()),
        ("验收", format!("{done}/{total}")),
        ("延期", delayed.to_string()),
    ];
    if unplaced > 0 {
        stats.push(("未填时间", unplaced.to_string()));
    }
    view_heading(
        ui,
        "战略全景",
        "左侧任务、右侧月份时间轴；点节点标记或任务名编辑",
        &stats,
    );
    if items.is_empty() {
        empty_panel(ui, "当前筛选下没有节点；可以换一个类别、状态或关键词。");
        return;
    }
    let pages = items.len().div_ceil(GANTT_PAGE_SIZE).max(1);
    *page = (*page).min(pages - 1);
    let start = *page * GANTT_PAGE_SIZE;
    let end = (start + GANTT_PAGE_SIZE).min(items.len());
    let page_items = &items[start..end];
    let table_height = (ui.available_height() - 38.0).max(160.0);
    draw_gantt(
        ui,
        &refs,
        page_items,
        &months,
        pending_modal,
        archived,
        table_height,
    );
    ui.add_space(2.0);
    pager(ui, page, items.len(), GANTT_PAGE_SIZE, "项任务");
}

fn draw_gantt(
    ui: &mut egui::Ui,
    refs: &[NodeRef<'_>],
    items: &[GanttItem<'_>],
    months: &[YearMonth],
    pending_modal: &mut Option<Modal>,
    archived: bool,
    max_height: f32,
) {
    let width = ui.available_width();
    let task_width = if width >= 1000.0 { 330.0 } else { 270.0 };
    let month_width = 46.0;
    let total_width = task_width + months.len() as f32 * month_width;
    let header_height = 52.0;
    let band_height = 28.0;
    let row_height = 54.0;
    egui::ScrollArea::both()
        .id_salt("roadmap_gantt_scroll")
        .max_height(max_height)
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_width(total_width);
            ui.set_min_width(total_width);
            let (header, _) = ui
                .allocate_exact_size(egui::vec2(total_width, header_height), egui::Sense::hover());
            draw_gantt_header(ui, header, task_width, months, month_width);
            let mut last_category = None;
            for item in items {
                if last_category != Some(item.category_index) {
                    last_category = Some(item.category_index);
                    let (band, _) = ui.allocate_exact_size(
                        egui::vec2(total_width, band_height),
                        egui::Sense::hover(),
                    );
                    let task_count = refs
                        .iter()
                        .filter(|node| node.category_index == item.category_index)
                        .map(|node| node.task_index)
                        .collect::<HashSet<_>>()
                        .len();
                    let node_count = refs
                        .iter()
                        .filter(|node| node.category_index == item.category_index)
                        .count();
                    ui.painter().rect_filled(band, 0.0, theme::surface_sunk());
                    crate::work_plan_ui::grid::text_cell(
                        ui,
                        egui::Rect::from_min_max(
                            egui::pos2(band.left() + 8.0, band.top()),
                            egui::pos2(band.right(), band.bottom()),
                        ),
                        &format!(
                            "{} · {task_count} 项任务 · {node_count} 个节点",
                            item.category.name.trim()
                        ),
                        false,
                        true,
                        theme::text(),
                    );
                }
                let (row, _) = ui
                    .allocate_exact_size(egui::vec2(total_width, row_height), egui::Sense::hover());
                let x0 = row.left() + task_width;
                ui.painter().rect_filled(row, 0.0, theme::surface());
                for month in 0..=months.len() {
                    let x = x0 + month as f32 * month_width;
                    ui.painter().line_segment(
                        [egui::pos2(x, row.top()), egui::pos2(x, row.bottom())],
                        egui::Stroke::new(1.0, theme::border()),
                    );
                }
                ui.painter().line_segment(
                    [row.left_bottom(), row.right_bottom()],
                    egui::Stroke::new(1.0, theme::border()),
                );
                let title_rect = egui::Rect::from_min_max(
                    egui::pos2(row.left() + 8.0, row.top() + 5.0),
                    egui::pos2(x0 - 8.0, row.top() + 29.0),
                );
                crate::work_plan_ui::grid::text_cell(
                    ui,
                    title_rect,
                    &format!("{}  {}", item.task.code.trim(), item.task.name.trim()),
                    false,
                    true,
                    theme::text(),
                );
                let (done, total) = item.nodes.iter().fold((0, 0), |(done, total), node| {
                    let (d, t) = acceptance_counts(node.node);
                    (done + d, total + t)
                });
                let sub_rect = egui::Rect::from_min_max(
                    egui::pos2(row.left() + 8.0, row.top() + 29.0),
                    egui::pos2(x0 - 8.0, row.bottom() - 3.0),
                );
                crate::work_plan_ui::grid::text_cell(
                    ui,
                    sub_rect,
                    &format!(
                        "验收 {done}/{total} · 显示节点 {}/{}",
                        item.nodes.len(),
                        item.task.nodes.len()
                    ),
                    false,
                    false,
                    theme::text_muted(),
                );
                let Some(first) = item.nodes.first() else {
                    continue;
                };
                let task_response = ui.interact(
                    egui::Rect::from_min_max(row.min, egui::pos2(x0, row.max.y)),
                    ui.scope_id().with((
                        "roadmap_gantt_task",
                        item.category_index,
                        item.task_index,
                    )),
                    egui::Sense::click(),
                );
                let task_response = task_response.on_hover_text("点击查看这个任务的第一个节点");
                if !archived && (task_response.clicked() || task_response.double_clicked()) {
                    open_node(pending_modal, first);
                }
                let mut positions: Vec<(usize, &NodeRef<'_>)> = item
                    .nodes
                    .iter()
                    .filter_map(|node| {
                        month_key(&node.node.due_ym).and_then(|month| {
                            months
                                .iter()
                                .position(|value| *value == month)
                                .map(|index| (index, node))
                        })
                    })
                    .collect();
                positions.sort_by_key(|(index, node)| (*index, node.node_index));
                if let (Some((first_month, _)), Some((last_month, _))) =
                    (positions.first(), positions.last())
                {
                    let left = x0 + (*first_month as f32 + 0.5) * month_width;
                    let right = x0 + (*last_month as f32 + 0.5) * month_width;
                    let y = row.center().y + 5.0;
                    ui.painter().line_segment(
                        [egui::pos2(left, y), egui::pos2(right, y)],
                        egui::Stroke::new(2.0, theme::border_strong()),
                    );
                }
                for (month_index, node) in positions {
                    let x = x0 + (month_index as f32 + 0.5) * month_width;
                    let marker = egui::Rect::from_center_size(
                        egui::pos2(x, row.center().y + 5.0),
                        egui::vec2(22.0, 22.0),
                    );
                    let status = node.node.effective_status();
                    ui.painter().rect_filled(marker, 4.0, node_soft_bg(status));
                    ui.painter().rect_stroke(
                        marker,
                        4.0,
                        egui::Stroke::new(1.0, status_color(status)),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        marker.center(),
                        egui::Align2::CENTER_CENTER,
                        node.node_index + 1,
                        egui::FontId::proportional(12.0),
                        status_color(status),
                    );
                    let response = ui.interact(
                        marker,
                        ui.scope_id().with((
                            "roadmap_gantt_marker",
                            item.category_index,
                            item.task_index,
                            node.node_index,
                        )),
                        egui::Sense::click(),
                    );
                    let response = response.on_hover_text(format!(
                        "{}.{} · {} · {} · {}",
                        item.task.code.trim(),
                        node.node_index + 1,
                        node.node.name.trim(),
                        month_key(&node.node.due_ym)
                            .map(month_cn)
                            .unwrap_or_else(|| "时间节点未填".into()),
                        status.label()
                    ));
                    if !archived && response.clicked() {
                        open_node(pending_modal, node);
                    }
                }
            }
        });
}

fn draw_gantt_header(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    task_width: f32,
    months: &[YearMonth],
    month_width: f32,
) {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, theme::surface_sunk());
    let x0 = rect.left() + task_width;
    painter.line_segment(
        [egui::pos2(x0, rect.top()), egui::pos2(x0, rect.bottom())],
        egui::Stroke::new(1.0, theme::border()),
    );
    painter.text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "重点任务 / 节点",
        egui::FontId::proportional(12.5),
        theme::text_muted(),
    );
    let year_height = 25.0;
    let mut index = 0usize;
    while index < months.len() {
        let year = months[index].0;
        let mut end = index + 1;
        while end < months.len() && months[end].0 == year {
            end += 1;
        }
        let left = x0 + index as f32 * month_width;
        let right = x0 + end as f32 * month_width;
        painter.text(
            egui::pos2((left + right) / 2.0, rect.top() + year_height / 2.0),
            egui::Align2::CENTER_CENTER,
            format!("{year} 年"),
            egui::FontId::proportional(12.0),
            theme::text(),
        );
        if index > 0 {
            painter.line_segment(
                [
                    egui::pos2(left, rect.top()),
                    egui::pos2(left, rect.top() + year_height),
                ],
                egui::Stroke::new(1.0, theme::border()),
            );
        }
        index = end;
    }
    painter.line_segment(
        [
            egui::pos2(x0, rect.top() + year_height),
            egui::pos2(rect.right(), rect.top() + year_height),
        ],
        egui::Stroke::new(1.0, theme::border()),
    );
    for (month_index, month) in months.iter().enumerate() {
        let x = x0 + month_index as f32 * month_width;
        if month_index > 0 {
            painter.line_segment(
                [
                    egui::pos2(x, rect.top() + year_height),
                    egui::pos2(x, rect.bottom()),
                ],
                egui::Stroke::new(1.0, theme::border()),
            );
        }
        painter.text(
            egui::pos2(x + month_width / 2.0, rect.top() + 38.5),
            egui::Align2::CENTER_CENTER,
            format!("{}月", month.1),
            egui::FontId::proportional(12.0),
            theme::text(),
        );
    }
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.0, theme::border()),
    );
}

fn all_owners(doc: &RoadmapDoc) -> Vec<OwnerInfo> {
    let mut owners = Vec::new();
    for category in &doc.categories {
        for task in &category.tasks {
            for node in &task.nodes {
                for pair in &node.responsible {
                    push_owner(&mut owners, &pair.owner);
                }
            }
        }
    }
    owners
}

fn owners_from_refs(refs: &[NodeRef<'_>]) -> Vec<OwnerInfo> {
    let mut owners = Vec::new();
    for node in refs {
        for pair in &node.node.responsible {
            push_owner(&mut owners, &pair.owner);
        }
    }
    owners
}

fn push_owner(owners: &mut Vec<OwnerInfo>, raw: &str) {
    let short = owner_short_name(raw);
    if short.is_empty() || owners.iter().any(|owner| owner.short == short) {
        return;
    }
    owners.push(OwnerInfo {
        short,
        role: owner_role(raw),
        raw: raw.trim().to_string(),
    });
}

fn owners_for_node(node: &RoadNode) -> Vec<String> {
    let mut owners = Vec::new();
    for pair in &node.responsible {
        let short = owner_short_name(&pair.owner);
        if !short.is_empty() && !owners.contains(&short) {
            owners.push(short);
        }
    }
    owners
}

fn matrix_view(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    filter: &RoadmapFilter,
    matrix_cell: &mut Option<(String, String)>,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let refs = collect_refs(doc, filter);
    let months = timeline_months(doc);
    let mut owners = all_owners(doc);
    let owner_query = filter.owner.trim();
    if !owner_query.is_empty() {
        owners.retain(|owner| {
            owner.short.contains(owner_query)
                || owner.raw.contains(owner_query)
                || owner.role.contains(owner_query)
        });
        if owners.is_empty() {
            owners = owners_from_refs(&refs);
        }
    }
    let assignments = refs
        .iter()
        .map(|node| owners_for_node(node.node).len())
        .sum::<usize>();
    let (done, total) = refs.iter().fold((0, 0), |(done, total), node| {
        let (d, t) = acceptance_counts(node.node);
        (done + d, total + t)
    });
    let unplaced = refs
        .iter()
        .filter(|node| month_key(&node.node.due_ym).is_none())
        .count();
    view_heading(
        ui,
        "责任矩阵",
        "责任人 × 到期月份；点格子看当月节点，再点节点编辑",
        &[
            ("节点", refs.len().to_string()),
            ("人次", assignments.to_string()),
            ("验收", format!("{done}/{total}")),
        ],
    );
    if refs.is_empty() || owners.is_empty() {
        empty_panel(
            ui,
            if refs.is_empty() {
                "当前筛选下没有节点；可以换一个类别、责任人、状态或关键词。"
            } else {
                "当前筛选下的节点没有填写责任人，无法聚合为责任矩阵。"
            },
        );
        return;
    }
    let mut cells: Vec<Vec<Vec<usize>>> = vec![vec![Vec::new(); months.len()]; owners.len()];
    for (ri, node) in refs.iter().enumerate() {
        let Some(due) = month_key(&node.node.due_ym) else {
            continue;
        };
        let Some(mi) = months.iter().position(|month| *month == due) else {
            continue;
        };
        let names = owners_for_node(node.node);
        for (oi, owner) in owners.iter().enumerate() {
            if names.iter().any(|name| name == &owner.short) {
                cells[oi][mi].push(ri);
            }
        }
    }
    let coords_for = |owner: &str, month: &str| -> Option<(usize, usize)> {
        let oi = owners.iter().position(|item| item.short == owner)?;
        let target = week::parse_ym(month)?;
        let mi = months.iter().position(|item| *item == target)?;
        (!cells[oi][mi].is_empty()).then_some((oi, mi))
    };
    let mut selected = matrix_cell
        .as_ref()
        .and_then(|(owner, month)| coords_for(owner, month));
    if selected.is_none() {
        selected = owners.iter().enumerate().find_map(|(oi, _)| {
            cells[oi]
                .iter()
                .enumerate()
                .find(|(_, entries)| !entries.is_empty())
                .map(|(mi, _)| (oi, mi))
        });
    }
    if let Some((oi, mi)) = selected {
        *matrix_cell = Some((owners[oi].short.clone(), month_string(months[mi])));
    } else {
        *matrix_cell = None;
    }
    let wide = ui.available_width() >= 1040.0;
    if wide {
        let gap = 10.0;
        let side_width = 292.0;
        let table_width = (ui.available_width() - side_width - gap).max(480.0);
        let available_height = ui.available_height();
        let column_height = available_height.max(260.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(table_width, column_height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    draw_matrix_table(
                        ui,
                        &owners,
                        &months,
                        &refs,
                        &cells,
                        selected,
                        matrix_cell,
                        (available_height - 34.0).clamp(260.0, 540.0),
                    );
                    draw_matrix_legend(ui, unplaced);
                },
            );
            let selected = matrix_cell
                .as_ref()
                .and_then(|(owner, month)| coords_for(owner, month));
            if let Some((oi, mi)) = selected {
                ui.allocate_ui_with_layout(
                    egui::vec2(side_width, column_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        draw_matrix_side(
                            ui,
                            &owners[oi],
                            months[mi],
                            &cells[oi][mi],
                            &refs,
                            side_width,
                            (available_height - 140.0).clamp(160.0, 420.0),
                            pending_modal,
                            archived,
                        );
                    },
                );
            }
        });
    } else {
        egui::ScrollArea::vertical()
            .id_salt("roadmap_matrix_compact_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let selected = draw_matrix_table(
                    ui,
                    &owners,
                    &months,
                    &refs,
                    &cells,
                    selected,
                    matrix_cell,
                    300.0,
                );
                draw_matrix_legend(ui, unplaced);
                if let Some((oi, mi)) = selected {
                    ui.add_space(8.0);
                    draw_matrix_side(
                        ui,
                        &owners[oi],
                        months[mi],
                        &cells[oi][mi],
                        &refs,
                        ui.available_width(),
                        220.0,
                        pending_modal,
                        archived,
                    );
                }
            });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_table(
    ui: &mut egui::Ui,
    owners: &[OwnerInfo],
    months: &[YearMonth],
    refs: &[NodeRef<'_>],
    cells: &[Vec<Vec<usize>>],
    mut selected: Option<(usize, usize)>,
    matrix_cell: &mut Option<(String, String)>,
    max_height: f32,
) -> Option<(usize, usize)> {
    let table_width = MATRIX_OWNER_W + months.len() as f32 * MATRIX_MONTH_W;
    let header_height = 46.0;
    let row_height = 44.0;
    let footer_height = 28.0;
    egui::ScrollArea::both()
        .id_salt("roadmap_matrix_table")
        .max_height(max_height)
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_width(table_width);
            ui.set_min_width(table_width);
            let (header, _) = ui
                .allocate_exact_size(egui::vec2(table_width, header_height), egui::Sense::hover());
            let x0 = header.left() + MATRIX_OWNER_W;
            let painter = ui.painter();
            painter.rect_filled(header, 0.0, theme::surface_sunk());
            painter.line_segment(
                [
                    egui::pos2(x0, header.top()),
                    egui::pos2(x0, header.bottom()),
                ],
                egui::Stroke::new(1.0, theme::border()),
            );
            painter.text(
                egui::pos2(header.left() + 8.0, header.center().y),
                egui::Align2::LEFT_CENTER,
                "责任人 / 月份",
                egui::FontId::proportional(12.5),
                theme::text_muted(),
            );
            let year_height = 22.0;
            let mut index = 0usize;
            while index < months.len() {
                let year = months[index].0;
                let mut end = index + 1;
                while end < months.len() && months[end].0 == year {
                    end += 1;
                }
                let left = x0 + index as f32 * MATRIX_MONTH_W;
                let right = x0 + end as f32 * MATRIX_MONTH_W;
                painter.text(
                    egui::pos2((left + right) / 2.0, header.top() + 11.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{year} 年"),
                    egui::FontId::proportional(12.0),
                    theme::text(),
                );
                index = end;
            }
            painter.line_segment(
                [
                    egui::pos2(x0, header.top() + year_height),
                    egui::pos2(header.right(), header.top() + year_height),
                ],
                egui::Stroke::new(1.0, theme::border()),
            );
            for (mi, month) in months.iter().enumerate() {
                let x = x0 + mi as f32 * MATRIX_MONTH_W;
                if mi > 0 {
                    painter.line_segment(
                        [
                            egui::pos2(x, header.top() + year_height),
                            egui::pos2(x, header.bottom()),
                        ],
                        egui::Stroke::new(1.0, theme::border()),
                    );
                }
                painter.text(
                    egui::pos2(x + MATRIX_MONTH_W / 2.0, header.top() + 34.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{}月", month.1),
                    egui::FontId::proportional(11.5),
                    theme::text(),
                );
            }
            painter.line_segment(
                [header.left_bottom(), header.right_bottom()],
                egui::Stroke::new(1.0, theme::border()),
            );
            for (oi, owner) in owners.iter().enumerate() {
                let (row, _) = ui
                    .allocate_exact_size(egui::vec2(table_width, row_height), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(row, 0.0, theme::surface());
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        row.min,
                        egui::pos2(row.left() + MATRIX_OWNER_W, row.max.y),
                    ),
                    0.0,
                    theme::surface_sunk(),
                );
                let row_total: usize = cells[oi].iter().map(Vec::len).sum();
                painter.text(
                    egui::pos2(row.left() + 8.0, row.top() + 14.0),
                    egui::Align2::LEFT_CENTER,
                    &owner.short,
                    egui::FontId::proportional(13.0),
                    theme::text(),
                );
                painter.text(
                    egui::pos2(row.left() + 8.0, row.top() + 31.0),
                    egui::Align2::LEFT_CENTER,
                    format!("{row_total} 人次"),
                    egui::FontId::proportional(10.5),
                    theme::text_muted(),
                );
                painter.line_segment(
                    [row.left_bottom(), row.right_bottom()],
                    egui::Stroke::new(1.0, theme::border()),
                );
                painter.line_segment(
                    [
                        egui::pos2(row.left() + MATRIX_OWNER_W, row.top()),
                        egui::pos2(row.left() + MATRIX_OWNER_W, row.bottom()),
                    ],
                    egui::Stroke::new(1.0, theme::border()),
                );
                for mi in 0..months.len() {
                    let rect = egui::Rect::from_min_max(
                        egui::pos2(
                            row.left() + MATRIX_OWNER_W + mi as f32 * MATRIX_MONTH_W,
                            row.top(),
                        ),
                        egui::pos2(
                            row.left() + MATRIX_OWNER_W + (mi as f32 + 1.0) * MATRIX_MONTH_W,
                            row.bottom(),
                        ),
                    );
                    let response = ui.interact(
                        rect,
                        ui.scope_id().with(("roadmap_matrix_cell", oi, mi)),
                        egui::Sense::click(),
                    );
                    let entries = &cells[oi][mi];
                    if response.clicked() && !entries.is_empty() {
                        selected = Some((oi, mi));
                        *matrix_cell = Some((owner.short.clone(), month_string(months[mi])));
                    }
                    let count = entries.len();
                    let fill = if count == 0 {
                        theme::surface()
                    } else {
                        let strength = [0.35, 0.55, 0.75, 1.0][count.min(4) - 1];
                        mix(theme::surface(), theme::accent_soft(), strength)
                    };
                    ui.painter().rect_filled(rect, 0.0, fill);
                    if count > 0 {
                        let primary = entries
                            .iter()
                            .filter(|ri| {
                                owners_for_node(refs[**ri].node)
                                    .first()
                                    .is_some_and(|name| name == &owner.short)
                            })
                            .count();
                        let coop = count - primary;
                        ui.painter().text(
                            egui::pos2(rect.center().x, rect.top() + 15.0),
                            egui::Align2::CENTER_CENTER,
                            count.to_string(),
                            egui::FontId::proportional(14.0),
                            theme::text(),
                        );
                        ui.painter().text(
                            egui::pos2(rect.center().x, rect.top() + 31.0),
                            egui::Align2::CENTER_CENTER,
                            format!("主{primary}/协{coop}"),
                            egui::FontId::proportional(9.5),
                            theme::text_muted(),
                        );
                    } else {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "·",
                            egui::FontId::proportional(12.0),
                            theme::text_muted(),
                        );
                    }
                    if selected == Some((oi, mi)) && count > 0 {
                        ui.painter().rect_stroke(
                            rect.shrink(1.0),
                            0.0,
                            egui::Stroke::new(1.5, theme::accent()),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if mi > 0 {
                        ui.painter().line_segment(
                            [
                                egui::pos2(rect.left(), rect.top()),
                                egui::pos2(rect.left(), rect.bottom()),
                            ],
                            egui::Stroke::new(1.0, theme::border()),
                        );
                    }
                }
            }
            let (footer, _) = ui
                .allocate_exact_size(egui::vec2(table_width, footer_height), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(footer, 0.0, theme::surface_sunk());
            painter.text(
                egui::pos2(footer.left() + 8.0, footer.center().y),
                egui::Align2::LEFT_CENTER,
                "当月人次",
                egui::FontId::proportional(11.5),
                theme::text_muted(),
            );
            for (mi, _) in months.iter().enumerate() {
                let total: usize = cells.iter().map(|row| row[mi].len()).sum();
                painter.text(
                    egui::pos2(
                        footer.left() + MATRIX_OWNER_W + (mi as f32 + 0.5) * MATRIX_MONTH_W,
                        footer.center().y,
                    ),
                    egui::Align2::CENTER_CENTER,
                    total,
                    egui::FontId::proportional(11.5),
                    if total == 0 {
                        theme::text_muted()
                    } else {
                        theme::text()
                    },
                );
            }
            painter.line_segment(
                [footer.left_top(), footer.right_top()],
                egui::Stroke::new(1.0, theme::border()),
            );
        });
    selected
}

fn draw_matrix_legend(ui: &mut egui::Ui, unplaced: usize) {
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.weak("格内为当月节点数，小字为 主责 / 协作；颜色越深，当月投入越多。");
        if unplaced > 0 {
            ui.colored_label(
                theme::warn(),
                format!("另有 {unplaced} 个节点未填写或无法解析时间节点，未计入矩阵。"),
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_side(
    ui: &mut egui::Ui,
    owner: &OwnerInfo,
    month: YearMonth,
    entries: &[usize],
    refs: &[NodeRef<'_>],
    width: f32,
    list_height: f32,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let frame = egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::same(10));
    frame.show(ui, |ui| {
        ui.set_width((width - 20.0).max(180.0));
        ui.horizontal_wrapped(|ui| {
            ui.strong(&owner.short);
            if !owner.role.is_empty() {
                ui.weak(&owner.role);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak(format!("{} 个节点", entries.len()));
            });
        });
        ui.add_space(2.0);
        ui.label(egui::RichText::new(month_cn(month)).strong());
        let primary = entries
            .iter()
            .filter(|ri| {
                owners_for_node(refs[**ri].node)
                    .first()
                    .is_some_and(|name| name == &owner.short)
            })
            .count();
        ui.weak(format!(
            "本月 {} 个节点 · 主责 {} · 协作 {}",
            entries.len(),
            primary,
            entries.len() - primary
        ));
        ui.add_space(4.0);
        theme::hairline(ui);
        ui.add_space(4.0);
        let mut order = entries.to_vec();
        order.sort_by(|a, b| {
            refs[*a]
                .task
                .code
                .cmp(&refs[*b].task.code)
                .then_with(|| refs[*a].node_index.cmp(&refs[*b].node_index))
        });
        egui::ScrollArea::vertical()
            .id_salt(("roadmap_matrix_side", &owner.short, month_string(month)))
            .max_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if order.is_empty() {
                    ui.weak("这个月没有节点。");
                    return;
                }
                for ri in order {
                    let node = refs[ri];
                    let card = egui::Frame::new()
                        .fill(theme::surface_sunk())
                        .stroke(egui::Stroke::new(1.0, theme::border()))
                        .corner_radius(theme::chrome_radius(5))
                        .inner_margin(egui::Margin::same(8));
                    let is_primary = owners_for_node(node.node)
                        .first()
                        .is_some_and(|name| name == &owner.short);
                    let response = theme::clickable_card(
                        ui,
                        ("roadmap_matrix_side_node", node.node.id.as_str()),
                        card,
                        false,
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}.{}",
                                        node.task.code.trim(),
                                        node.node_index + 1
                                    ))
                                    .strong()
                                    .size(theme::font_sizes::SMALL),
                                );
                                theme::chip(
                                    ui,
                                    if is_primary { "主责" } else { "协作" },
                                    if is_primary {
                                        theme::accent()
                                    } else {
                                        theme::text_muted()
                                    },
                                    if is_primary {
                                        theme::accent_soft()
                                    } else {
                                        theme::surface()
                                    },
                                );
                                let status = node.node.effective_status();
                                theme::chip(
                                    ui,
                                    status.label(),
                                    status_color(status),
                                    node_soft_bg(status),
                                );
                            });
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(node.node.name.trim()).strong(),
                                )
                                .wrap(),
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(node.task.name.trim())
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text_muted()),
                                )
                                .truncate(),
                            )
                            .on_hover_text(node.task.name.trim());
                        },
                    )
                    .response;
                    if !archived && (response.clicked() || response.double_clicked()) {
                        open_node(pending_modal, &node);
                    }
                    ui.add_space(5.0);
                }
            });
    });
}

fn kanban_view(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    filter: &RoadmapFilter,
    expanded: &mut [bool; 4],
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let refs = collect_refs(doc, filter);
    let (done, total) = refs.iter().fold((0, 0), |(done, total), node| {
        let (d, t) = acceptance_counts(node.node);
        (done + d, total + t)
    });
    let percent = (done * 100).checked_div(total).unwrap_or(0);
    view_heading(
        ui,
        "推进看板",
        "按节点状态过会督办；点卡片编辑，展开后列内滚动",
        &[
            ("节点", refs.len().to_string()),
            ("验收", format!("{done}/{total} · {percent}%")),
        ],
    );
    if refs.is_empty() {
        empty_panel(
            ui,
            "当前筛选下没有节点；可以换一个类别、责任人、状态或关键词。",
        );
        return;
    }
    let mut specs: Vec<(NodeStatus, &'static str, &'static str)> = vec![
        (NodeStatus::Todo, "未开始", "尚未启动，等待排期"),
        (NodeStatus::Doing, "进行中", "正在推进，验收部分达成"),
        (NodeStatus::Done, "已完成", "验收条目全部达成"),
        (NodeStatus::Delayed, "已延期", "过了节点月仍未闭环"),
    ];
    if refs
        .iter()
        .any(|node| node.node.effective_status() == NodeStatus::None)
    {
        specs.insert(0, (NodeStatus::None, "未评", "尚未设定验收状态"));
    }
    let gap = 8.0;
    let count = specs.len() as f32;
    let available = (ui.available_width() - 30.0).max(300.0);
    let width = ((available - gap * (count - 1.0)) / count).clamp(220.0, 320.0);
    let total_width = count * width + gap * (count - 1.0);
    let column_height = (ui.available_height() - 4.0).max(260.0);
    egui::ScrollArea::horizontal()
        .id_salt("roadmap_kanban_scroll")
        .scroll_bar_visibility(
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
        )
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_width(total_width);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (status, label, hint) in specs {
                    let mut nodes: Vec<NodeRef<'_>> = refs
                        .iter()
                        .copied()
                        .filter(|node| node.node.effective_status() == status)
                        .collect();
                    nodes.sort_by(|a, b| {
                        month_key(&a.node.due_ym)
                            .cmp(&month_key(&b.node.due_ym))
                            .then_with(|| a.task.code.cmp(&b.task.code))
                            .then_with(|| a.node_index.cmp(&b.node_index))
                    });
                    let toggle_index = match status {
                        NodeStatus::Todo => Some(0),
                        NodeStatus::Doing => Some(1),
                        NodeStatus::Done => Some(2),
                        NodeStatus::Delayed => Some(3),
                        NodeStatus::None => None,
                    };
                    let is_expanded = toggle_index.is_none_or(|index| expanded[index]);
                    draw_kanban_column(
                        ui,
                        label,
                        hint,
                        status,
                        &nodes,
                        width,
                        column_height,
                        is_expanded,
                        toggle_index,
                        expanded,
                        pending_modal,
                        archived,
                    );
                }
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_kanban_column(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    status: NodeStatus,
    nodes: &[NodeRef<'_>],
    width: f32,
    height: f32,
    is_expanded: bool,
    toggle_index: Option<usize>,
    expanded: &mut [bool; 4],
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let frame = egui::Frame::new()
        .fill(theme::surface_sunk())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(6))
        .inner_margin(egui::Margin::same(6));
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            frame.show(ui, |ui| {
                let inner_width = (width - 12.0).max(160.0);
                let inner_height = (height - 12.0).max(160.0);
                ui.set_width(inner_width);
                ui.set_min_height(inner_height);
                ui.horizontal(|ui| {
                    ui.colored_label(status_color(status), "●");
                    ui.strong(label);
                    theme::chip(
                        ui,
                        &nodes.len().to_string(),
                        status_color(status),
                        node_soft_bg(status),
                    );
                });
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(hint)
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_muted()),
                    )
                    .truncate(),
                );
                ui.add_space(2.0);
                theme::hairline(ui);
                ui.add_space(2.0);
                let has_more = nodes.len() > KANBAN_PREVIEW && toggle_index.is_some();
                let footer_height = if has_more { 30.0 } else { 0.0 };
                let cards_height = (ui.available_height() - footer_height).max(80.0);
                let shown = if is_expanded {
                    nodes.len()
                } else {
                    nodes.len().min(KANBAN_PREVIEW)
                };
                egui::ScrollArea::vertical()
                    .id_salt(("roadmap_kanban_column", label))
                    .max_height(cards_height)
                    .scroll_bar_visibility(
                        egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if shown == 0 {
                            ui.add_space(8.0);
                            ui.weak(format!("当前筛选下没有{label}节点"));
                            return;
                        }
                        for node in &nodes[..shown] {
                            kanban_card(ui, node, width, pending_modal, archived);
                        }
                    });
                if has_more {
                    ui.add_space(1.0);
                    let label = if is_expanded {
                        "收起".to_string()
                    } else {
                        format!("展开其余 {} 项", nodes.len() - KANBAN_PREVIEW)
                    };
                    if ui
                        .add_sized(
                            egui::vec2(ui.available_width(), 26.0),
                            egui::Button::new(label),
                        )
                        .clicked()
                        && let Some(index) = toggle_index
                    {
                        expanded[index] = !expanded[index];
                    }
                }
            });
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn kanban_card(
    ui: &mut egui::Ui,
    node_ref: &NodeRef<'_>,
    column_width: f32,
    pending_modal: &mut Option<Modal>,
    archived: bool,
) {
    let node = node_ref.node;
    let frame = egui::Frame::new()
        .fill(theme::surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(5))
        .inner_margin(egui::Margin::same(5));
    let (done, total) = acceptance_counts(node);
    let response = theme::clickable_card(
        ui,
        ("roadmap_kanban_card", node.id.as_str()),
        frame,
        false,
        |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.set_width((column_width - 36.0).max(150.0));
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "{} · {}.{}",
                            node_ref.category.name.trim(),
                            node_ref.task.code.trim(),
                            node_ref.node_index + 1
                        ))
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                    )
                    .truncate(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(
                        egui::RichText::new(
                            month_key(&node.due_ym)
                                .map(month_dot)
                                .unwrap_or_else(|| "未填月".into()),
                        )
                        .size(theme::font_sizes::SMALL),
                    );
                });
            });
            ui.add(egui::Label::new(egui::RichText::new(node.name.trim()).strong()).truncate())
                .on_hover_text(node.name.trim());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(node_ref.task.name.trim())
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                )
                .truncate(),
            )
            .on_hover_text(node_ref.task.name.trim());
            ui.horizontal(|ui| {
                let bar_width = (ui.available_width() - 62.0).max(48.0);
                let (bar, _) =
                    ui.allocate_exact_size(egui::vec2(bar_width, 4.0), egui::Sense::hover());
                ui.painter().rect_filled(bar, 2.0, theme::surface_sunk());
                if total > 0 && done > 0 {
                    let ratio = done as f32 / total as f32;
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(
                            bar.min,
                            egui::vec2(bar.width() * ratio, bar.height()),
                        ),
                        2.0,
                        theme::success(),
                    );
                }
                ui.weak(format!("验收 {done}/{total}"));
            });
            let owners = owners_for_node(node);
            let units = node
                .responsible
                .iter()
                .map(|pair| pair.unit.trim())
                .filter(|unit| !unit.is_empty())
                .fold(Vec::<String>::new(), |mut values, unit| {
                    if !values.iter().any(|value| value == unit) {
                        values.push(unit.to_string());
                    }
                    values
                })
                .join(" / ");
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!(
                        "{}  {}",
                        if owners.is_empty() {
                            "未填写责任人".into()
                        } else {
                            owners.join("、")
                        },
                        if units.is_empty() {
                            "未填写责任单位".into()
                        } else {
                            units
                        }
                    ))
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_muted()),
                )
                .truncate(),
            )
            .on_hover_text(format!(
                "责任人 {}\n责任单位 {}",
                owners.join("、"),
                {
                    node.responsible
                        .iter()
                        .map(|pair| pair.unit.trim())
                        .filter(|unit| !unit.is_empty())
                        .collect::<Vec<_>>()
                        .join(" / ")
                }
            ));
        },
    )
    .response;
    if !archived && (response.clicked() || response.double_clicked()) {
        open_node(pending_modal, node_ref);
    }
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::{Responsible, RoadCategory, RoadNode, RoadTask};

    fn node(name: &str, due: &str, owners: &[&str]) -> RoadNode {
        RoadNode {
            id: name.into(),
            name: name.into(),
            due_ym: due.into(),
            responsible: owners
                .iter()
                .map(|owner| Responsible {
                    unit: "办公室".into(),
                    owner: (*owner).into(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn timeline_keeps_sixteen_months_and_expands_for_a_wider_plan() {
        let mut doc = RoadmapDoc::default();
        let nodes = vec![node("a", "2026-03", &[]), node("b", "2027-06", &[])];
        doc.categories.push(RoadCategory {
            id: "c1".into(),
            name: "课程建设".into(),
            tasks: vec![RoadTask {
                id: "t1".into(),
                code: "1".into(),
                name: "任务".into(),
                nodes,
                ..Default::default()
            }],
        });
        let months = timeline_months(&doc);
        assert_eq!(months.len(), 16);
        assert_eq!(months.first().copied(), Some((2026, 3)));
        assert_eq!(months.last().copied(), Some((2027, 6)));

        doc.categories[0].tasks[0]
            .nodes
            .push(node("wider", "2027-07", &[]));
        let months = timeline_months(&doc);
        assert_eq!(months.len(), 17);
        assert_eq!(months.last().copied(), Some((2027, 7)));
    }

    #[test]
    fn node_owners_are_deduplicated_and_keep_primary_first() {
        let node = node(
            "n1",
            "2026-03",
            &["周明（课程建设负责人）", "周明（教学运行科）", "林悦"],
        );
        assert_eq!(owners_for_node(&node), vec!["周明", "林悦"]);
    }
}
