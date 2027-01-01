//! 路线图标签页：类别横向 tab + 自适应宽度只读网格（检验标准逐条勾选确认）。

use super::grid::{self, Col, HEADER_H, ROW_H};
use super::{
    Action, DeleteTarget, LoadedDoc, Modal, ModalChoice, PlanTab, State, filter_tag,
    fixed_text_area, floating_modal, modal_body_height, modal_buttons, modal_delete_buttons,
};
use crate::theme;
use crate::work_plan::{
    AcceptItem, NodeStatus, Responsible, RoadNode, RoadTask, RoadmapDoc, RoadmapFilter, Store, week,
};
use crate::work_plan_ui::RoadmapView;
use eframe::egui;

mod overview;

/// 列宽权重；实际渲染时按页面可用宽度等比缩放，铺满页面、不产生横向滚动条。
const ROAD_COLS: [Col; 8] = [
    Col::new("编号", 52.0, true),
    Col::new("子类别", 90.0, false),
    Col::new("重点任务", 180.0, false),
    Col::new("节点任务", 210.0, false),
    Col::new("时间节点", 88.0, true),
    Col::new("成果形式", 150.0, false),
    Col::new("检验标准（勾选表示已达成）", 330.0, false),
    Col::new("责任单位 · 责任人", 190.0, false),
];

/// 840 宽紧凑窗口仍能完整放下八列的可读下限；再窄时改由横向滚动承载。
const ROAD_MIN_COLS: [f32; 8] = [40.0, 58.0, 92.0, 108.0, 64.0, 84.0, 194.0, 128.0];

pub(super) fn blank_node() -> RoadNode {
    RoadNode {
        id: uuid::Uuid::new_v4().to_string(),
        ..Default::default()
    }
}

/// 复制为同一重点任务下的新节点：新 id、名称加“（副本）”，保留成果、负责人和
/// 已达成条目；状态在保存时仍由 `effective_status` 重新推导。
pub(super) fn copied_node(node: &RoadNode) -> RoadNode {
    let mut copy = node.clone();
    copy.id = uuid::Uuid::new_v4().to_string();
    copy.name = format!("{}（副本）", node.name.trim());
    copy.acceptance_items = node.acceptance_list();
    copy.sync_acceptance_text();
    copy.status = copy.effective_status();
    copy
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

fn visible_task_order(
    category: &crate::work_plan::RoadCategory,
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

pub(super) fn show(ui: &mut egui::Ui, store: &mut Store, tab: &mut PlanTab, state: &mut State) {
    let mut pending_modal: Option<Modal> = None;
    let mut want_export = false;
    let mut toggle_request: Option<(String, usize)> = None;
    let did_toggle;
    let previous_view = tab.roadmap_view;
    let mut road_view = previous_view;
    let mut gantt_page = tab.gantt_page;
    let mut matrix_cell = tab.matrix_cell.clone();
    let mut kanban_expanded = tab.kanban_expanded;
    let category_count = match &tab.doc {
        LoadedDoc::Roadmap(doc) => doc.categories.len(),
        _ => 0,
    };
    if category_count == 0 {
        tab.category_tab = 0;
    } else if tab.category_tab >= category_count {
        tab.category_tab = category_count - 1;
    }

    {
        let LoadedDoc::Roadmap(doc) = &mut tab.doc else {
            return;
        };
        toolbar(ui, doc, tab.archived, &mut pending_modal, &mut want_export);
        view_bar(ui, &mut road_view);
        ui.add_space(4.0);
        let categories: Vec<String> = doc.categories.iter().map(|c| c.name.clone()).collect();
        filter_bar(
            ui,
            &mut tab.filter,
            &categories,
            road_view != RoadmapView::Grid,
        );
        if road_view == RoadmapView::Grid && previous_view != RoadmapView::Grid {
            let selected = tab.filter.category.trim();
            if !selected.is_empty()
                && let Some(index) = doc
                    .categories
                    .iter()
                    .position(|category| category.name.trim() == selected)
            {
                tab.category_tab = index;
            }
            tab.filter.category.clear();
        }
        ui.add_space(4.0);
        if road_view == RoadmapView::Grid {
            let mut selected_tab = tab.category_tab;
            category_tabs(ui, doc, &mut selected_tab, tab.archived, &mut pending_modal);
            tab.category_tab = selected_tab;
            ui.add_space(4.0);
            let filter_empty = tab.filter.is_empty();
            if doc.categories.is_empty() {
                egui::Frame::new()
                    .fill(theme::surface_sunk())
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.weak("这份路线图还没有类别。可新建类别或直接导入 Excel。");
                        if ui.small_button("新建第一个类别").clicked() {
                            pending_modal = Some(Modal::Category {
                                editing: None,
                                name: String::new(),
                            });
                        }
                    });
            } else {
                let selected = tab.category_tab.min(doc.categories.len() - 1);
                let category = &doc.categories[selected];
                let visible_nodes: Vec<(usize, usize, &RoadNode)> = category
                    .tasks
                    .iter()
                    .enumerate()
                    .flat_map(|(ti, task)| {
                        task.nodes
                            .iter()
                            .enumerate()
                            .filter(|(_, node)| {
                                filter_empty || node_matches_filter(&tab.filter, task, node)
                            })
                            .map(move |(ni, node)| (ti, ni, node))
                    })
                    .collect();
                let mut wrap_text = tab.wrap_text;
                info_strip(
                    ui,
                    category,
                    &visible_nodes,
                    &mut tab.filter,
                    &mut wrap_text,
                );
                tab.wrap_text = wrap_text;
                grid_table(
                    ui,
                    selected,
                    category,
                    &visible_nodes,
                    tab.archived,
                    filter_empty,
                    wrap_text,
                    &mut pending_modal,
                    &mut toggle_request,
                );
            }
        } else {
            overview::show_view(
                ui,
                doc,
                road_view,
                &mut tab.filter,
                &mut gantt_page,
                &mut matrix_cell,
                &mut kanban_expanded,
                &mut pending_modal,
                tab.archived,
            );
        }

        // 检验标准勾选确认立即落库并提交版本。
        did_toggle = toggle_request.is_some();
        if let Some((node_id, item_index)) = toggle_request.take() {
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
            if changed {
                match store.save_roadmap_with_comment(doc, "检验标准确认") {
                    Ok(_) => state.ok("已更新检验标准确认"),
                    Err(error) => state.fail(format!("保存检验标准确认失败：{error:#}")),
                }
            }
        }
    }
    tab.roadmap_view = road_view;
    tab.gantt_page = gantt_page;
    tab.matrix_cell = matrix_cell;
    tab.kanban_expanded = kanban_expanded;
    if did_toggle {
        let _ = tab.reload(store);
    }

    if want_export && let LoadedDoc::Roadmap(doc) = &tab.doc {
        state.action = Some(Action::ExportRoadmap {
            doc: doc.clone(),
            filter: tab.filter.clone(),
        });
    }

    let modal = tab.modal.take().or(pending_modal);
    if let Some(modal) = modal {
        let keep = handle_modal(ui, store, tab, state, modal);
        if let Some(modal) = keep {
            tab.modal = Some(modal);
        }
    }
}

fn toolbar(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    want_export: &mut bool,
) {
    // 路线图标题往往比周台账长。紧凑窗口把标题行与操作按钮分两行，避免长标题
    // 压到右侧“元数据 / 版本 / 导出”；宽窗口仍保持原来的一行。
    let stacked = ui.available_width() < 980.0;
    if stacked {
        ui.horizontal_wrapped(|ui| draw_toolbar_title(ui, doc, archived));
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                draw_toolbar_actions(ui, doc, archived, pending_modal, want_export);
            });
        });
    } else {
        ui.horizontal(|ui| {
            draw_toolbar_title(ui, doc, archived);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                draw_toolbar_actions(ui, doc, archived, pending_modal, want_export);
            });
        });
    }
}

fn draw_toolbar_title(ui: &mut egui::Ui, doc: &RoadmapDoc, archived: bool) {
    let title = if doc.title.trim().is_empty() {
        "未命名路线图"
    } else {
        doc.title.trim()
    };
    ui.label(egui::RichText::new(title).heading());
    theme::chip(ui, "路线图", theme::accent(), theme::accent_soft());
    if archived {
        ui.colored_label(theme::text_muted(), "已归档");
    }
}

fn draw_toolbar_actions(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    archived: bool,
    pending_modal: &mut Option<Modal>,
    want_export: &mut bool,
) {
    if ui
        .add(theme::secondary_icon_button(
            theme::Icon::HardDriveDownload,
            "导出",
        ))
        .clicked()
    {
        *want_export = true;
    }
    if ui
        .add(theme::secondary_icon_button(theme::Icon::History, "版本"))
        .on_hover_text("历史版本与回退")
        .clicked()
    {
        *pending_modal = Some(Modal::Versions {
            list: Vec::new(),
            confirm: None,
        });
    }
    if !archived
        && ui
            .add(theme::secondary_icon_button(theme::Icon::Edit, "元数据"))
            .on_hover_text("编辑标题与备注")
            .clicked()
    {
        *pending_modal = Some(Modal::Metadata {
            title: doc.title.clone(),
            note: doc.note.clone(),
        });
    }
}

fn view_bar(ui: &mut egui::Ui, view: &mut RoadmapView) {
    ui.horizontal_wrapped(|ui| {
        ui.weak("视图");
        theme::segmented(ui, |ui| {
            for value in [
                RoadmapView::Grid,
                RoadmapView::Gantt,
                RoadmapView::Matrix,
                RoadmapView::Kanban,
            ] {
                if ui.selectable_label(*view == value, value.label()).clicked() {
                    *view = value;
                }
            }
        });
    });
}

/// 标签与输入框作为一块参与换行，窗口收窄时不会出现标签留在上一行、
/// 输入框掉到下一行的孤标签。块宽按标签实际排版宽度加输入框宽度计算。
#[allow(clippy::too_many_arguments)]
fn labeled_text_filter(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    hint: &str,
    width: f32,
    hover: Option<&str>,
) {
    let label_width = ui
        .painter()
        .layout_no_wrap(
            label.to_string(),
            egui::FontId::proportional(14.0),
            theme::text(),
        )
        .size()
        .x;
    let gap = ui.spacing().item_spacing.x;
    let group_width = label_width + gap + width + 4.0;
    ui.allocate_ui_with_layout(
        egui::vec2(group_width, 30.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            filter_tag(ui, label);
            let response = ui.add(
                egui::TextEdit::singleline(value)
                    .hint_text(hint)
                    .desired_width(width),
            );
            if let Some(text) = hover {
                response.on_hover_text(text);
            }
        },
    );
}

fn filter_bar(
    ui: &mut egui::Ui,
    filter: &mut RoadmapFilter,
    categories: &[String],
    show_category: bool,
) {
    ui.horizontal_wrapped(|ui| {
        filter_tag(ui, "筛选");
        if show_category {
            egui::ComboBox::from_id_salt("roadmap_filter_category")
                .selected_text(if filter.category.trim().is_empty() {
                    "全部类别".to_string()
                } else {
                    filter.category.clone()
                })
                .width(128.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(filter.category.trim().is_empty(), "全部类别")
                        .clicked()
                    {
                        filter.category.clear();
                    }
                    for category in categories {
                        if ui
                            .selectable_label(filter.category == *category, category)
                            .clicked()
                        {
                            filter.category = category.clone();
                        }
                    }
                });
        }
        labeled_text_filter(
            ui,
            "开始年月",
            &mut filter.due_from,
            "2026-01",
            84.0,
            Some("含当月：可填 2026-07、2026年7月，或只填年份 2026（按 1 月算）"),
        );
        labeled_text_filter(
            ui,
            "结束年月",
            &mut filter.due_to,
            "2026-12",
            84.0,
            Some("含当月：可填 2026-07、2026年7月，或只填年份 2026（按 12 月算）"),
        );
        labeled_text_filter(ui, "子类别", &mut filter.subcategory, "", 84.0, None);
        labeled_text_filter(ui, "责任人", &mut filter.owner, "", 70.0, None);
        labeled_text_filter(ui, "单位", &mut filter.unit, "", 80.0, None);
        // 状态直接写在选择框里，不再有一个会单独掉到上一行的“状态”标签。
        // 这也与周台账的“全部状态”选择框保持同一说法。
        egui::ComboBox::from_id_salt("roadmap_filter_status")
            .selected_text(if filter.status.is_empty() {
                "全部状态"
            } else {
                filter.status.as_str()
            })
            .width(86.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(filter.status.is_empty(), "全部状态")
                    .clicked()
                {
                    filter.status.clear();
                }
                for option in NodeStatus::ALL {
                    if ui
                        .selectable_label(filter.status == option.label(), option.label())
                        .clicked()
                    {
                        filter.status = option.label().to_string();
                    }
                }
            });
        ui.add(
            egui::TextEdit::singleline(&mut filter.keyword)
                .hint_text("关键词")
                .desired_width(100.0),
        );
        if !filter.is_empty() && ui.small_button("清空").clicked() {
            *filter = RoadmapFilter::default();
        }
        let from_invalid = !filter.due_from.trim().is_empty() && filter.start_ym().is_none();
        let to_invalid = !filter.due_to.trim().is_empty() && filter.end_ym().is_none();
        if from_invalid || to_invalid {
            ui.colored_label(theme::warn(), "年月格式应为 YYYY-MM（如 2026-07）");
        } else if let (Some(from), Some(to)) = (filter.start_ym(), filter.end_ym())
            && from > to
        {
            ui.colored_label(theme::warn(), "开始年月晚于结束年月");
        }
    });
}

fn category_tabs(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    category_tab: &mut usize,
    archived: bool,
    pending_modal: &mut Option<Modal>,
) {
    egui::ScrollArea::horizontal()
        .id_salt("road_category_tabs")
        .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (ci, category) in doc.categories.iter().enumerate() {
                    let selected = *category_tab == ci;
                    let label = format!("{}  {}", category.name.trim(), category.tasks.len());
                    let text_color = if selected {
                        theme::text()
                    } else {
                        theme::text_muted()
                    };
                    let font = egui::FontId::proportional(13.0);
                    let galley = ui.painter().layout_no_wrap(label.clone(), font, text_color);
                    let size = egui::vec2(galley.size().x + 28.0, 32.0);
                    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                    let bg = if selected {
                        theme::surface_sunk()
                    } else {
                        theme::surface()
                    };
                    ui.painter().rect_filled(rect, 4.0, bg);
                    ui.painter().rect_stroke(
                        rect,
                        4.0,
                        egui::Stroke::new(
                            1.0,
                            if selected {
                                theme::accent()
                            } else {
                                theme::border()
                            },
                        ),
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
                    if selected {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                egui::pos2(rect.left() + 6.0, rect.bottom() - 3.0),
                                egui::vec2(rect.width() - 12.0, 3.0),
                            ),
                            1.0,
                            theme::accent(),
                        );
                    }
                    let resp = resp.on_hover_text(format!(
                        "{}\n双击编辑类别，右键更多操作",
                        category.name.trim()
                    ));
                    if resp.clicked() {
                        *category_tab = ci;
                    }
                    if resp.double_clicked() && !archived {
                        *pending_modal = Some(Modal::Category {
                            editing: Some(ci),
                            name: category.name.clone(),
                        });
                    }
                    if !archived {
                        egui::Popup::context_menu(&resp).show(|ui| {
                            if ui.button("编辑类别").clicked() {
                                *pending_modal = Some(Modal::Category {
                                    editing: Some(ci),
                                    name: category.name.clone(),
                                });
                                ui.close();
                            }
                            if ui.button("在此类别新建重点任务").clicked() {
                                *pending_modal = Some(Modal::RoadTask {
                                    category: ci,
                                    editing: None,
                                    code: String::new(),
                                    subcategory: String::new(),
                                    name: String::new(),
                                });
                                ui.close();
                            }
                            if ui
                                .add(theme::menu_danger_item(theme::Icon::Trash, "删除类别…"))
                                .clicked()
                            {
                                *pending_modal = Some(Modal::ConfirmDelete {
                                    target: DeleteTarget::RoadmapCategory { index: ci },
                                });
                                ui.close();
                            }
                        });
                    }
                }
                if !archived
                    && ui
                        .add(egui::Button::new("＋"))
                        .on_hover_text("新建类别")
                        .clicked()
                {
                    *pending_modal = Some(Modal::Category {
                        editing: None,
                        name: String::new(),
                    });
                }
            });
        });
    ui.separator();
}

fn info_strip(
    ui: &mut egui::Ui,
    category: &crate::work_plan::RoadCategory,
    nodes: &[(usize, usize, &RoadNode)],
    filter: &mut RoadmapFilter,
    wrap_text: &mut bool,
) {
    let mut status_counts = [0usize; 5];
    for (_, _, node) in nodes {
        if let Some(i) = NodeStatus::ALL
            .iter()
            .position(|s| *s == node.effective_status())
        {
            status_counts[i] += 1;
        }
    }
    let category_name = category.name.trim();
    let task_count = if filter.is_empty() {
        category.tasks.len()
    } else {
        nodes
            .iter()
            .map(|(ti, _, _)| *ti)
            .collect::<std::collections::HashSet<usize>>()
            .len()
    };
    ui.horizontal_wrapped(|ui| {
        ui.weak(format!(
            "{} · {} 项重点任务 · {} 个节点",
            if category_name.is_empty() {
                "未命名类别"
            } else {
                category_name
            },
            task_count,
            nodes.len()
        ));
        ui.separator();
        for (index, status) in NodeStatus::ALL.iter().enumerate() {
            let count = status_counts[index];
            if count == 0 {
                continue;
            }
            ui.colored_label(status_color(*status), "●");
            if ui
                .button(egui::RichText::new(format!("{} {}", status.label(), count)).size(12.0))
                .on_hover_text("点击按此状态筛选")
                .clicked()
            {
                if filter.status == status.label() {
                    filter.status.clear();
                } else {
                    filter.status = status.label().to_string();
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            theme::segmented(ui, |ui| {
                if ui
                    .selectable_label(!*wrap_text, "截断")
                    .on_hover_text("单行省略显示")
                    .clicked()
                {
                    *wrap_text = false;
                }
                if ui
                    .selectable_label(*wrap_text, "换行")
                    .on_hover_text("自动换行显示全文")
                    .clicked()
                {
                    *wrap_text = true;
                }
            });
            ui.add_space(6.0);
            ui.weak("双击编辑 · 勾选确认 · 右键更多");
        });
    });
    ui.add_space(4.0);
}

/// 状态色全部取主题语义色，随主题自适应。
fn status_color(status: NodeStatus) -> egui::Color32 {
    match status {
        NodeStatus::None | NodeStatus::Todo => theme::text_muted(),
        NodeStatus::Doing => theme::accent(),
        NodeStatus::Done => theme::success(),
        NodeStatus::Delayed => theme::danger(),
    }
}

fn node_matches_filter(filter: &RoadmapFilter, task: &RoadTask, node: &RoadNode) -> bool {
    if !filter.due_in_range(&node.due_ym) {
        return false;
    }
    if !filter.subcategory.trim().is_empty()
        && !task.subcategory.contains(filter.subcategory.trim())
    {
        return false;
    }
    if !filter.owner.trim().is_empty()
        && !node
            .responsible
            .iter()
            .any(|pair| pair.owner.contains(filter.owner.trim()))
    {
        return false;
    }
    if !filter.unit.trim().is_empty()
        && !node
            .responsible
            .iter()
            .any(|pair| pair.unit.contains(filter.unit.trim()))
    {
        return false;
    }
    if !filter.status.trim().is_empty()
        && !node
            .effective_status()
            .label()
            .contains(filter.status.trim())
    {
        return false;
    }
    let keyword = filter.keyword.trim();
    keyword.is_empty()
        || [
            &task.code,
            &task.subcategory,
            &task.name,
            &node.name,
            &node.deliverable,
            &node.acceptance,
        ]
        .iter()
        .any(|text| text.contains(keyword))
        || node
            .responsible
            .iter()
            .any(|pair| pair.unit.contains(keyword) || pair.owner.contains(keyword))
}

#[allow(clippy::too_many_arguments)]
fn grid_table(
    ui: &mut egui::Ui,
    ci_real: usize,
    category: &crate::work_plan::RoadCategory,
    visible_nodes: &[(usize, usize, &RoadNode)],
    archived: bool,
    filter_empty: bool,
    wrap: bool,
    pending_modal: &mut Option<Modal>,
    toggle_request: &mut Option<(String, usize)>,
) {
    let avail_w = (ui.available_width() - 16.0).max(300.0);
    let scaled = grid::scaled_cols_min(&ROAD_COLS, avail_w, &ROAD_MIN_COLS);
    let widths: Vec<f32> = scaled.iter().map(|c| c.width).collect();
    let total_w: f32 = widths.iter().sum();
    let needs_hscroll = total_w > avail_w + 0.5;
    let scrollbar_room = if needs_hscroll { 12.0 } else { 0.0 };
    let avail_h = (ui.available_height() - HEADER_H - 8.0 - scrollbar_room).max(120.0);
    egui::ScrollArea::horizontal()
        .id_salt("road_table_h")
        .scroll_bar_visibility(if needs_hscroll {
            egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
        } else {
            egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden
        })
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_width(total_w);
            grid::header_row(ui, &scaled, HEADER_H);
            egui::ScrollArea::vertical()
                .id_salt("road_table_v")
                .scroll([false, true])
                .max_height(avail_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(total_w);
                    ui.set_min_width(total_w);
                    // 无筛选时按任务顺序列出全部重点任务，包含尚未添加节点的任务。
                    // 否则新建的空任务在表格里看不见，也就无法通过右键给它添加第一个节点。
                    let task_order = visible_task_order(category, visible_nodes, filter_empty);
                    if task_order.is_empty() {
                        ui.weak(if filter_empty {
                    "这个类别下还没有重点任务。双击上方类别 tab 可编辑类别，右键 tab 新建重点任务。"
                } else {
                    "当前筛选条件下没有节点。"
                });
                        return;
                    }
                    for (row_index, ti) in task_order.iter().enumerate() {
                        let task = &category.tasks[*ti];
                        let nodes_for_task: Vec<(usize, &RoadNode)> = visible_nodes
                            .iter()
                            .filter(|(t, _, _)| t == ti)
                            .map(|(_, ni, node)| (*ni, *node))
                            .collect();
                        let responsible_text = |node: &RoadNode| {
                            node.responsible
                                .iter()
                                .map(|pair| match (pair.unit.trim(), pair.owner.trim()) {
                                    ("", "") => String::new(),
                                    (u, "") => u.to_string(),
                                    ("", o) => o.to_string(),
                                    (u, o) => format!("{u} / {o}"),
                                })
                                .filter(|line| !line.is_empty())
                                .collect::<Vec<_>>()
                                .join("\n")
                        };
                        // 每个节点一行。换行模式按各列真实排版高度取最大值；截断模式按检验
                        // 标准条数计，其余各列单行省略。
                        let mut node_heights: Vec<f32> = nodes_for_task
                            .iter()
                            .map(|(_, node)| {
                                let items = node.acceptance_list();
                                if wrap {
                                    let mut h = grid::measure_height_bold(
                                        ui, &node.name, widths[3], true, ROW_H,
                                    );
                                    h = h.max(grid::measure_height(
                                        ui,
                                        &node.deliverable,
                                        widths[5],
                                        true,
                                        ROW_H,
                                    ));
                                    let item_h: f32 = items
                                        .iter()
                                        .map(|item| {
                                            grid::measure_height(
                                                ui,
                                                &item.text,
                                                (widths[6] - 27.0).max(30.0),
                                                true,
                                                24.0,
                                            )
                                        })
                                        .sum::<f32>()
                                        + 12.0;
                                    h = h.max(item_h);
                                    h = h.max(grid::measure_height(
                                        ui,
                                        &responsible_text(node),
                                        widths[7],
                                        true,
                                        ROW_H,
                                    ));
                                    h
                                } else {
                                    let lines = items
                                        .iter()
                                        .filter(|item| !item.text.trim().is_empty())
                                        .count()
                                        .max(1)
                                        as f32;
                                    (lines * 21.0 + 12.0).max(ROW_H)
                                }
                            })
                            .collect();
                        let mut group_h: f32 = node_heights.iter().sum::<f32>().max(ROW_H);
                        // 合并绘制的编号 / 子类别 / 重点任务也要换行出完整高度；不足时补到
                        // 最后一个节点，让右侧节点列与左侧合并单元格同底。
                        let task_text_h = if wrap {
                            [
                                grid::measure_height_bold(
                                    ui,
                                    task.code.trim(),
                                    widths[0],
                                    true,
                                    ROW_H,
                                ),
                                grid::measure_height(
                                    ui,
                                    task.subcategory.trim(),
                                    widths[1],
                                    true,
                                    ROW_H,
                                ),
                                grid::measure_height_bold(
                                    ui,
                                    task.name.trim(),
                                    widths[2],
                                    true,
                                    ROW_H,
                                ),
                            ]
                            .into_iter()
                            .fold(ROW_H, f32::max)
                        } else {
                            ROW_H
                        };
                        if task_text_h > group_h {
                            if let Some(last) = node_heights.last_mut() {
                                *last += task_text_h - group_h;
                            }
                            group_h = task_text_h;
                        }
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(total_w, group_h),
                            egui::Sense::hover(),
                        );
                        grid::row_background(ui, rect, row_index % 2 == 1, false);
                        let xs = grid::column_x(&widths, rect.left());
                        for (col_index, text) in [
                            (0usize, task.code.trim()),
                            (1, task.subcategory.trim()),
                            (2, task.name.trim()),
                        ] {
                            let cell_rect = egui::Rect::from_min_max(
                                egui::pos2(xs[col_index], rect.top()),
                                egui::pos2(xs[col_index + 1], rect.bottom()),
                            );
                            grid::text_cell_mode(
                                ui,
                                cell_rect,
                                text,
                                ROAD_COLS[col_index].center,
                                col_index != 1,
                                theme::text(),
                                wrap,
                            );
                        }
                        let parent_rect =
                            egui::Rect::from_min_max(rect.min, egui::pos2(xs[3], rect.bottom()));
                        let parent_resp = ui.interact(
                            parent_rect,
                            egui::Id::unique(("road_parent_cell", task.id.as_str(), row_index)),
                            egui::Sense::click(),
                        );
                        if !archived && parent_resp.double_clicked() {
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
                                if ui.button("编辑重点任务").clicked() {
                                    *pending_modal = Some(Modal::RoadTask {
                                        category: ci_real,
                                        editing: Some(*ti),
                                        code: task.code.clone(),
                                        subcategory: task.subcategory.clone(),
                                        name: task.name.clone(),
                                    });
                                    ui.close();
                                }
                                if ui.button("在此任务下新建节点…").clicked() {
                                    *pending_modal = Some(Modal::Node {
                                        category: ci_real,
                                        task: *ti,
                                        editing: None,
                                        node: blank_node(),
                                    });
                                    ui.close();
                                }
                                if ui
                                    .add(theme::menu_danger_item(
                                        theme::Icon::Trash,
                                        "删除这项重点任务…",
                                    ))
                                    .clicked()
                                {
                                    *pending_modal = Some(Modal::ConfirmDelete {
                                        target: DeleteTarget::RoadmapTask {
                                            category: ci_real,
                                            task: *ti,
                                        },
                                    });
                                    ui.close();
                                }
                            });
                        }
                        if nodes_for_task.is_empty() && !archived {
                            let hint_rect = egui::Rect::from_min_max(
                                egui::pos2(xs[3], rect.top()),
                                egui::pos2(rect.right(), rect.bottom()),
                            );
                            grid::text_cell_mode(
                                ui,
                                hint_rect,
                                "暂无节点 · 右键任务名新建第一个节点",
                                false,
                                true,
                                theme::text_muted(),
                                wrap,
                            );
                        }

                        let mut y = rect.top();
                        for (offset, (ni, node)) in nodes_for_task.iter().enumerate() {
                            let row_h = node_heights[offset];
                            let row_rect = egui::Rect::from_min_max(
                                egui::pos2(xs[3], y),
                                egui::pos2(rect.right(), y + row_h),
                            );
                            let status = node.effective_status();
                            let color = status_color(status);
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(
                                    egui::pos2(xs[3] + 1.0, y + 4.0),
                                    egui::vec2(3.0, row_h - 8.0),
                                ),
                                0.0,
                                color,
                            );
                            // 节点任务 / 时间节点 / 成果形式。
                            let due = week::format_due_short(&node.due_ym);
                            for (col_index, value) in [
                                (3usize, node.name.trim()),
                                (4, due.as_str()),
                                (5, node.deliverable.trim()),
                            ] {
                                let cell_rect = egui::Rect::from_min_size(
                                    egui::pos2(xs[col_index], y),
                                    egui::vec2(xs[col_index + 1] - xs[col_index], row_h),
                                );
                                grid::text_cell_mode(
                                    ui,
                                    cell_rect,
                                    value,
                                    ROAD_COLS[col_index].center,
                                    col_index == 3,
                                    theme::text(),
                                    wrap,
                                );
                            }
                            // 检验标准逐条：复选框 + 文本。
                            let accept_rect = egui::Rect::from_min_max(
                                egui::pos2(xs[6], y),
                                egui::pos2(xs[7], y + row_h),
                            );
                            paint_acceptance(
                                ui,
                                accept_rect,
                                &node.acceptance_list(),
                                wrap,
                                &node.id,
                                archived,
                                toggle_request,
                            );
                            // 责任单位与责任人合并为一列，保持对应关系：「单位 → 责任人」。
                            let pairs_text = responsible_text(node);
                            let pair_cell = egui::Rect::from_min_max(
                                egui::pos2(xs[7], y),
                                egui::pos2(rect.right(), y + row_h),
                            );
                            grid::text_cell_mode(
                                ui,
                                pair_cell,
                                &pairs_text,
                                false,
                                false,
                                theme::text(),
                                wrap,
                            );
                            let node_resp = ui.interact(
                                row_rect,
                                egui::Id::unique((
                                    "road_node_row",
                                    node.id.as_str(),
                                    row_index,
                                    *ni,
                                )),
                                egui::Sense::click(),
                            );
                            if !archived && node_resp.double_clicked() {
                                *pending_modal = Some(Modal::Node {
                                    category: ci_real,
                                    task: *ti,
                                    editing: Some(*ni),
                                    node: (*node).clone(),
                                });
                            }
                            if !archived {
                                egui::Popup::context_menu(&node_resp).show(|ui| {
                                    if ui.button("编辑节点").clicked() {
                                        *pending_modal = Some(Modal::Node {
                                            category: ci_real,
                                            task: *ti,
                                            editing: Some(*ni),
                                            node: (*node).clone(),
                                        });
                                        ui.close();
                                    }
                                    if ui.button("在此任务下新建节点…").clicked() {
                                        *pending_modal = Some(Modal::Node {
                                            category: ci_real,
                                            task: *ti,
                                            editing: None,
                                            node: blank_node(),
                                        });
                                        ui.close();
                                    }
                                    if ui.button("复制节点…").clicked() {
                                        *pending_modal = Some(Modal::Node {
                                            category: ci_real,
                                            task: *ti,
                                            editing: None,
                                            node: copied_node(node),
                                        });
                                        ui.close();
                                    }
                                    if ui
                                        .add(theme::menu_danger_item(
                                            theme::Icon::Trash,
                                            "删除节点…",
                                        ))
                                        .clicked()
                                    {
                                        *pending_modal = Some(Modal::ConfirmDelete {
                                            target: DeleteTarget::RoadmapNode {
                                                category: ci_real,
                                                task: *ti,
                                                node: *ni,
                                            },
                                        });
                                        ui.close();
                                    }
                                });
                            }
                            y += row_h;
                            grid::line(ui, xs[3], y, rect.right(), y, theme::border());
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
                });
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
) {
    let items = if items.is_empty() {
        vec![AcceptItem::default()]
    } else {
        items.to_vec()
    };
    let mut y = rect.top() + 6.0;
    for (index, item) in items.iter().enumerate() {
        if item.text.trim().is_empty() && items.len() == 1 {
            return;
        }
        // 复选框占 5 + 13 + 5，右侧留 4；高度估算与绘制使用同一段文字净宽。
        let text_cell_width = (rect.width() - 27.0).max(30.0);
        let item_h = if wrap {
            grid::measure_height(ui, &item.text, text_cell_width, true, 24.0)
        } else {
            21.0
        };
        let box_size = 13.0;
        let box_rect = egui::Rect::from_min_size(
            egui::pos2(
                rect.left() + 5.0,
                y + (item_h - box_size).max(0.0) / 2.0 - if wrap { 0.0 } else { 2.0 },
            ),
            egui::vec2(box_size, box_size),
        );
        ui.painter().rect_filled(
            box_rect,
            2.0,
            if item.done {
                theme::success()
            } else {
                theme::surface()
            },
        );
        ui.painter().rect_stroke(
            box_rect,
            2.0,
            egui::Stroke::new(
                1.0,
                if item.done {
                    theme::success()
                } else {
                    theme::border_strong()
                },
            ),
            egui::StrokeKind::Inside,
        );
        if item.done {
            // 用勾而不是字形，避免字体缺字。
            let p1 = box_rect.left_top() + egui::vec2(2.5, 6.5);
            let p2 = box_rect.left_top() + egui::vec2(5.5, 10.0);
            let p3 = box_rect.left_top() + egui::vec2(10.8, 2.8);
            ui.painter()
                .line_segment([p1, p2], egui::Stroke::new(2.0, egui::Color32::WHITE));
            ui.painter()
                .line_segment([p2, p3], egui::Stroke::new(2.0, egui::Color32::WHITE));
        }
        let text_rect = egui::Rect::from_min_max(
            egui::pos2(box_rect.right() + 5.0, y),
            egui::pos2(rect.right() - 4.0, y + item_h),
        );
        grid::text_cell_mode(
            ui,
            text_rect,
            &item.text,
            false,
            item.done,
            if item.done {
                theme::text_muted()
            } else {
                theme::text()
            },
            wrap,
        );
        if !archived {
            let click_rect =
                egui::Rect::from_min_size(box_rect.min, egui::vec2(box_rect.width() + 6.0, item_h));
            if ui
                .interact(
                    click_rect,
                    egui::Id::unique(("accept_toggle", node_id, index)),
                    egui::Sense::click(),
                )
                .on_hover_text("点击切换检验标准是否达成（自动判定节点状态）")
                .clicked()
            {
                *toggle_request = Some((node_id.to_string(), index));
            }
        }
        y += item_h;
    }
}

fn handle_modal(
    ui: &mut egui::Ui,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    modal: Modal,
) -> Option<Modal> {
    let ctx = ui.ctx().clone();
    match modal {
        Modal::Metadata { title, note } => metadata_modal(&ctx, store, tab, state, title, note),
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
        Modal::ConfirmDelete { target } => delete_confirm_modal(&ctx, store, tab, state, target),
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
            tab.modal = Some(other);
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

/// 删除前统一确认。与旧版“在编辑弹窗里一按就删”不同，所有删除入口都先落到这里，
/// 并把连带影响（子任务 / 节点 / 检验标准）和版本可回退一起说清楚。
fn delete_confirm_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    target: DeleteTarget,
) -> Option<Modal> {
    let (comment, title, detail) = {
        let LoadedDoc::Roadmap(doc) = &tab.doc else {
            return None;
        };
        match &target {
            DeleteTarget::RoadmapCategory { index } => {
                let category = doc.categories.get(*index)?;
                let nodes = category
                    .tasks
                    .iter()
                    .map(|task| task.nodes.len())
                    .sum::<usize>();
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
            DeleteTarget::RoadmapTask { category, task } => {
                let road_task = doc
                    .categories
                    .get(*category)
                    .and_then(|category| category.tasks.get(*task))?;
                (
                    "删除重点任务",
                    format!("重点任务「{}」", road_task.name.trim()),
                    format!("其下 {} 个节点会一并删除。", road_task.nodes.len()),
                )
            }
            DeleteTarget::RoadmapNode {
                category,
                task,
                node,
            } => {
                let road_node = doc
                    .categories
                    .get(*category)
                    .and_then(|category| category.tasks.get(*task))
                    .and_then(|task| task.nodes.get(*node))?;
                (
                    "删除节点",
                    format!("节点「{}」", road_node.name.trim()),
                    format!(
                        "其 {} 条检验标准与责任单位 / 责任人对应会一并删除。",
                        road_node.acceptance_list().len()
                    ),
                )
            }
            DeleteTarget::WeeklyGroup { .. } | DeleteTarget::WeeklyTask { .. } => return None,
        }
    };
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("road_delete_confirm", tab.manuscript_id)),
        "确认删除",
        460.0,
        |ui| {
            ui.colored_label(theme::warn(), format!("确定删除{title}？"));
            ui.add(egui::Label::new(detail).wrap_mode(egui::TextWrapMode::Wrap));
            ui.add_space(6.0);
            ui.weak("删除后会立即保存并提交新版本，可在「版本」中回退。");
            modal_delete_buttons(ui, tab.modal_error.as_deref(), true)
        },
    );
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if choice == ModalChoice::Save {
        let removed = {
            let LoadedDoc::Roadmap(doc) = &mut tab.doc else {
                return None;
            };
            apply_delete_target(doc, &target)
        };
        if !removed {
            tab.modal_error = Some("待删除的内容已不存在，可能已被其他窗口删除。".into());
            return Some(Modal::ConfirmDelete { target });
        }
        if save_and_reload(store, tab, state, comment).is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::ConfirmDelete { target });
    }
    Some(Modal::ConfirmDelete { target })
}

fn metadata_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    mut title: String,
    mut note: String,
) -> Option<Modal> {
    let mut comment = String::new();
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("road_meta_modal", tab.manuscript_id)),
        "编辑路线图元数据",
        480.0,
        |ui| {
            ui.label("标题");
            ui.add(egui::TextEdit::singleline(&mut title).desired_width(f32::INFINITY));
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
            ui.label("版本说明（可选）");
            ui.add(egui::TextEdit::singleline(&mut comment).desired_width(f32::INFINITY));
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
            return Some(Modal::Metadata { title, note });
        }
        if let LoadedDoc::Roadmap(doc) = &mut tab.doc {
            doc.title = title.trim().to_string();
            doc.note = note.clone();
        }
        let comment = comment.clone();
        if save_and_reload(store, tab, state, &comment).is_ok() {
            tab.modal_error = None;
            return None;
        }
        return Some(Modal::Metadata { title, note });
    }
    Some(Modal::Metadata { title, note })
}

fn category_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    editing: Option<usize>,
    mut name: String,
) -> Option<Modal> {
    let mut delete = false;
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
            ui.label("类别名称（报表里的通栏分组，如「能力线」）");
            ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
            if editing.is_some() {
                ui.add_space(8.0);
                if ui
                    .add(theme::warning_icon_button(
                        theme::Icon::Trash,
                        "删除这个类别（连同其下任务与节点）",
                    ))
                    .clicked()
                {
                    delete = true;
                }
            }
            modal_buttons(ui, tab.modal_error.as_deref())
        },
    );
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if delete {
        if let Some(index) = editing {
            tab.modal_error = None;
            return Some(Modal::ConfirmDelete {
                target: DeleteTarget::RoadmapCategory { index },
            });
        }
        return None;
    }
    if choice == ModalChoice::Save {
        if name.trim().is_empty() {
            tab.modal_error = Some("类别名称不能为空".into());
            return Some(Modal::Category { editing, name });
        }
        if let LoadedDoc::Roadmap(doc) = &mut tab.doc {
            match editing {
                Some(index) if index < doc.categories.len() => {
                    doc.categories[index].name = name.trim().to_string()
                }
                _ => doc.categories.push(crate::work_plan::RoadCategory {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: name.trim().to_string(),
                    tasks: Vec::new(),
                }),
            }
        }
        if save_and_reload(store, tab, state, "").is_ok() {
            return None;
        }
        return Some(Modal::Category { editing, name });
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
    let mut delete = false;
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
            ui.horizontal_top(|ui| {
                let spacing = ui.spacing().item_spacing.x;
                let total = ui.available_width();
                let code_width = (total * 0.22).clamp(84.0, 120.0);
                let subcategory_width = (total - code_width - spacing).max(140.0);
                ui.vertical(|ui| {
                    ui.set_width(code_width);
                    ui.label("编号");
                    ui.add(egui::TextEdit::singleline(&mut code).desired_width(code_width));
                });
                ui.vertical(|ui| {
                    ui.set_width(subcategory_width);
                    ui.label("子类别");
                    ui.add(
                        egui::TextEdit::singleline(&mut subcategory)
                            .desired_width(subcategory_width),
                    );
                });
            });
            ui.add_space(6.0);
            ui.label("重点任务名称");
            fixed_text_area(
                ui,
                ("road_task_name", tab.manuscript_id),
                2,
                ui.available_width(),
                &mut name,
                "",
            );
            if editing.is_some() {
                ui.add_space(8.0);
                if ui
                    .add(theme::warning_icon_button(
                        theme::Icon::Trash,
                        "删除这项重点任务（连同其下节点）",
                    ))
                    .clicked()
                {
                    delete = true;
                }
            }
            modal_buttons(ui, tab.modal_error.as_deref())
        },
    );
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if delete {
        if let Some(index) = editing {
            tab.modal_error = None;
            return Some(Modal::ConfirmDelete {
                target: DeleteTarget::RoadmapTask {
                    category,
                    task: index,
                },
            });
        }
        return None;
    }
    if choice == ModalChoice::Save {
        if name.trim().is_empty() {
            tab.modal_error = Some("重点任务名称不能为空".into());
            return Some(Modal::RoadTask {
                category,
                editing,
                code,
                subcategory,
                name,
            });
        }
        if let LoadedDoc::Roadmap(doc) = &mut tab.doc
            && let Some(cat) = doc.categories.get_mut(category)
        {
            match editing {
                Some(index) if index < cat.tasks.len() => {
                    let task = &mut cat.tasks[index];
                    task.code = code.trim().to_string();
                    task.subcategory = subcategory.trim().to_string();
                    task.name = name.trim().to_string();
                }
                _ => cat.tasks.push(RoadTask {
                    id: uuid::Uuid::new_v4().to_string(),
                    code: code.trim().to_string(),
                    subcategory: subcategory.trim().to_string(),
                    name: name.trim().to_string(),
                    nodes: Vec::new(),
                }),
            }
        }
        if save_and_reload(store, tab, state, "").is_ok() {
            return None;
        }
        return Some(Modal::RoadTask {
            category,
            editing,
            code,
            subcategory,
            name,
        });
    }
    Some(Modal::RoadTask {
        category,
        editing,
        code,
        subcategory,
        name,
    })
}

#[allow(clippy::too_many_arguments)]
fn node_modal(
    ctx: &egui::Context,
    store: &mut Store,
    tab: &mut PlanTab,
    state: &mut State,
    category: usize,
    task: usize,
    editing: Option<usize>,
    mut node: RoadNode,
) -> Option<Modal> {
    let mut delete = false;
    let mut remove_pair: Option<usize> = None;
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
            let body_height = modal_body_height(ctx, 512.0);
            egui::ScrollArea::vertical()
                .id_salt("road_node_modal_scroll")
                .scroll([false, true])
                .auto_shrink([false, false])
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .show(ui, |ui| {
                    ui.label("节点任务");
                    fixed_text_area(
                        ui,
                        "road_node_name_field",
                        2,
                        ui.available_width(),
                        &mut node.name,
                        "",
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("时间节点");
                        ui.add(
                            egui::TextEdit::singleline(&mut node.due_ym)
                                .hint_text("2026-06")
                                .desired_width(86.0),
                        );
                        if !node.due_ym.trim().is_empty()
                            && crate::work_plan::week::parse_ym(&node.due_ym).is_none()
                        {
                            ui.colored_label(theme::warn(), "格式应为 YYYY-MM");
                        }
                        ui.label(format!(
                            "状态：{}（按检验标准达成情况自动判定）",
                            node.effective_status().label()
                        ));
                    });
                    ui.add_space(6.0);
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
                    if node.acceptance_items.is_empty() {
                        node.acceptance_items = node.acceptance_list();
                    }
                    ui.label("检验标准（逐条维护与确认；达成情况自动决定节点状态）");
                    let mut remove_item: Option<usize> = None;
                    for (ii, item) in node.acceptance_items.iter_mut().enumerate() {
                        ui.horizontal_top(|ui| {
                            // 复选框与输入框首行基线相齐，避免多行标准时沉到文字中部。
                            ui.vertical(|ui| {
                                ui.add_space(7.0);
                                ui.checkbox(&mut item.done, "");
                            });
                            let spacing = ui.spacing().item_spacing.x;
                            // 图标按钮实际占位 36（含主题的内边距与斜面），预留少了会让
                            // 第一行把父布局挤宽 8px，第二行的输入框和删除按钮就跟着右移。
                            let remove_width = 36.0;
                            let edit_width =
                                (ui.available_width() - spacing - remove_width).max(120.0);
                            fixed_text_area(
                                ui,
                                ("road_node_acceptance_field", ii),
                                2,
                                edit_width,
                                &mut item.text,
                                "一条可检验的标准",
                            );
                            if theme::icon_button(ui, theme::Icon::X, "删除这条标准").clicked()
                            {
                                remove_item = Some(ii);
                            }
                        });
                    }
                    if let Some(ii) = remove_item {
                        node.acceptance_items.remove(ii);
                    }
                    if ui.button("＋添加一条检验标准").clicked() {
                        node.acceptance_items.push(AcceptItem::default());
                    }
                    ui.add_space(6.0);
                    ui.label("责任单位 / 责任人（一一对应）");
                    for (pi, pair) in node.responsible.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            let spacing = ui.spacing().item_spacing.x;
                            let remove_width = 36.0;
                            let between_width = 26.0;
                            let fields_width = (ui.available_width()
                                - remove_width
                                - between_width
                                - spacing * 3.0)
                                .max(180.0);
                            let unit_width = (fields_width * 0.58).max(96.0);
                            let owner_width = (fields_width - unit_width).max(80.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut pair.unit)
                                    .hint_text("责任单位")
                                    .desired_width(unit_width),
                            );
                            ui.add_sized(
                                egui::vec2(between_width, 30.0),
                                egui::Label::new(egui::RichText::new("对应").weak()),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut pair.owner)
                                    .hint_text("责任人")
                                    .desired_width(owner_width),
                            );
                            if theme::icon_button(ui, theme::Icon::X, "移除这对").clicked() {
                                remove_pair = Some(pi);
                            }
                        });
                    }
                    if ui.button("＋责任单位 / 责任人").clicked() {
                        node.responsible.push(Responsible::default());
                    }
                    if editing.is_some() {
                        ui.add_space(8.0);
                        if ui
                            .add(theme::warning_icon_button(
                                theme::Icon::Trash,
                                "删除这个节点",
                            ))
                            .clicked()
                        {
                            delete = true;
                        }
                    }
                });
            modal_buttons(ui, tab.modal_error.as_deref())
        },
    );
    if let Some(pi) = remove_pair {
        node.responsible.remove(pi);
    }
    if dismissed || choice == ModalChoice::Cancel {
        tab.modal_error = None;
        return None;
    }
    if delete {
        if let Some(index) = editing {
            tab.modal_error = None;
            return Some(Modal::ConfirmDelete {
                target: DeleteTarget::RoadmapNode {
                    category,
                    task,
                    node: index,
                },
            });
        }
        return None;
    }
    if choice == ModalChoice::Save {
        if node.name.trim().is_empty() {
            tab.modal_error = Some("节点任务名称不能为空".into());
            return Some(Modal::Node {
                category,
                task,
                editing,
                node,
            });
        }
        if !node.due_ym.trim().is_empty()
            && crate::work_plan::week::parse_ym(&node.due_ym).is_none()
        {
            tab.modal_error = Some("时间节点格式应为 YYYY-MM（如 2026-06）".into());
            return Some(Modal::Node {
                category,
                task,
                editing,
                node,
            });
        }
        node.due_ym = node.due_ym.trim().to_string();
        node.acceptance_items
            .retain(|item| !item.text.trim().is_empty());
        if node.acceptance_items.is_empty() {
            tab.modal_error = Some("至少需要一条检验标准".into());
            return Some(Modal::Node {
                category,
                task,
                editing,
                node,
            });
        }
        node.sync_acceptance_text();
        node.status = node.effective_status();
        node.responsible
            .retain(|pair| !(pair.unit.trim().is_empty() && pair.owner.trim().is_empty()));
        if let LoadedDoc::Roadmap(doc) = &mut tab.doc
            && let Some(cat) = doc.categories.get_mut(category)
            && let Some(task) = cat.tasks.get_mut(task)
        {
            match editing {
                Some(index) if index < task.nodes.len() => task.nodes[index] = node.clone(),
                _ => task.nodes.push(node.clone()),
            }
        }
        if save_and_reload(store, tab, state, "").is_ok() {
            return None;
        }
        return Some(Modal::Node {
            category,
            task,
            editing,
            node,
        });
    }
    Some(Modal::Node {
        category,
        task,
        editing,
        node,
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
    let (choice, dismissed) = floating_modal(
        ctx,
        egui::Id::unique(("plan_versions_modal", tab.manuscript_id)),
        "版本历史",
        560.0,
        |ui| {
            ui.weak("每次保存自动提交一个版本；可以回退到任一旧版本（回退会追加一个新版本，不抹掉历史）。");
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("plan_versions_scroll")
                .max_height(320.0)
                .show(ui, |ui| {
                    for version in list.iter().rev() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(format!("第 {} 版", version.version_number))
                                    .strong(),
                            );
                            if version.is_latest {
                                ui.colored_label(theme::accent(), "当前");
                            }
                            ui.weak(
                                version
                                    .created_at
                                    .get(..16)
                                    .unwrap_or(&version.created_at)
                                    .replace('T', " "),
                            );
                        });
                        if !version.name.trim().is_empty() {
                            ui.add(
                                egui::Label::new(version.name.trim())
                                    .wrap_mode(egui::TextWrapMode::Wrap),
                            );
                        }
                        if !version.comment.trim().is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "说明：{}",
                                        version.comment.trim()
                                    ))
                                    .weak(),
                                )
                                .wrap_mode(egui::TextWrapMode::Wrap),
                            );
                        }
                        if !version.is_latest && !tab.archived {
                            if *confirm == Some(version.version_number) {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(
                                        theme::warn(),
                                        "确定回退到这个版本？当前内容会作为旧版本保留。",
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
            if let Some(error) = tab.modal_error.as_deref() {
                ui.add(
                    egui::Label::new(egui::RichText::new(error).color(theme::warn()))
                        .wrap_mode(egui::TextWrapMode::Wrap),
                );
            }
            ModalChoice::None
        },
    );
    let _ = choice;
    if let Some(version_number) = rollback {
        let result = {
            let LoadedDoc::Roadmap(doc) = &mut tab.doc else {
                return None;
            };
            let _ = doc;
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
    if dismissed {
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
}
