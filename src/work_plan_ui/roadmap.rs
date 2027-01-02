//! 路线图标签页：类别横向 tab + 自适应宽度明细网格（原生复选框逐条勾选确认）。
//!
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
    AcceptItem, DateGranularity, NodeStatus, Responsible, RoadCategory, RoadNode, RoadTask,
    RoadmapDoc, RoadmapFilter, Store, week,
};
use eframe::egui;

mod date_input;
mod overview;
mod timeline;

/// 列宽权重；实际渲染时按页面可用宽度等比缩放，铺满页面、不产生横向滚动条。
const ROAD_COLS: [Col; 8] = [
    Col::new("编号", 52.0, true),
    Col::new("子类别", 90.0, false),
    Col::new("重点任务", 180.0, false),
    Col::new("节点任务", 210.0, false),
    Col::new("时间节点", 106.0, true),
    Col::new("成果形式", 150.0, false),
    Col::new("检验标准（勾选表示已达成）", 330.0, false),
    Col::new("责任单位 · 责任人", 190.0, false),
];

/// 840 宽紧凑窗口仍能完整放下八列的可读下限；再窄时改由横向滚动承载。
const ROAD_MIN_COLS: [f32; 8] = [40.0, 58.0, 92.0, 108.0, 90.0, 84.0, 194.0, 128.0];

/// 节点行基础行高：容纳第 4 列上方 22px 状态徽标 + 下方节点名首行（或 1–2 条勾选行）。
const ROAD_ROW_H: f32 = 52.0;
const ACCEPT_ITEM_PITCH: f32 = 28.0;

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
        NodeStatus::None => theme::Icon::Ellipsis,
        NodeStatus::Todo => theme::Icon::ArrowRight,
        NodeStatus::Doing => theme::Icon::Clock,
        NodeStatus::Done => theme::Icon::Check,
        NodeStatus::Delayed => theme::Icon::TriangleAlert,
    }
}

/// 网格/卡片内短状态徽标：`fg` 恒为 `theme::text()`，前置色点/空心圈或 SVG 图标，悬停显示完整 `label()`。
pub(super) fn node_status_badge(ui: &mut egui::Ui, status: NodeStatus) -> egui::Response {
    node_status_badge_with_text(ui, status, status.short_label(), status.label())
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
    let mut base_filter = filter.clone();
    base_filter.status.clear();
    let mut counts = [0usize; 5];
    let mut visible_node_count = 0usize;
    let mut visible_task_set = std::collections::HashSet::new();
    for (ti, task) in category.tasks.iter().enumerate() {
        for node in &task.nodes {
            if node_matches_filter(&base_filter, category, task, node) {
                let st = node.effective_status();
                if let Some(idx) = NodeStatus::ALL.iter().position(|s| *s == st) {
                    counts[idx] += 1;
                }
                if node_matches_filter(filter, category, task, node) {
                    visible_node_count += 1;
                    visible_task_set.insert(ti);
                }
            }
        }
    }
    (counts, visible_node_count, visible_task_set.len())
}

// ───────────────────────────── 主入口 ─────────────────────────────

#[allow(clippy::too_many_arguments)]
pub(super) fn show(ui: &mut egui::Ui, store: &mut Store, tab: &mut PlanTab, state: &mut State) {
    #[cfg(test)]
    apply_debug_scene(state, tab);

    let previous_view = tab.roadmap_view;
    let mut road_view = previous_view;
    let archived = tab.archived;
    let manuscript_id = tab.manuscript_id;

    // 类别 tab 下标先夹紧。
    if let LoadedDoc::Roadmap(doc) = &tab.doc {
        if doc.categories.is_empty() {
            tab.category_tab = 0;
        } else if tab.category_tab >= doc.categories.len() {
            tab.category_tab = doc.categories.len() - 1;
        }
    }

    let mut pending_modal: Option<Modal> = None;
    let mut want_export = false;
    let mut toggle_request: Option<(String, usize)> = None;
    let mut edit_action: Option<RoadEditAction> = None;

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
                &mut pending_modal,
                &mut want_export,
            );
            tab.wrap_text = wrap_text;
        }

        // 视图切换与类别筛选一致性（F20）：
        // Grid 模式按类别 tab 限定当前类别，清空下拉类别条件；从总览切回时先定位对应类别 tab。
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
                        tab.category_tab = index;
                    }
                } else if !tab.filter.category.trim().is_empty()
                    && let Some(index) = doc
                        .categories
                        .iter()
                        .position(|c| c.name.trim() == tab.filter.category.trim())
                {
                    tab.category_tab = index;
                }
            }
            tab.filter.category_id.clear();
            tab.filter.category.clear();
        } else if let LoadedDoc::Roadmap(doc) = &tab.doc {
            // 类别被删除导致 category_id 失效时清空。
            if !tab.filter.category_id.trim().is_empty()
                && doc
                    .categories
                    .iter()
                    .all(|c| c.id != tab.filter.category_id)
            {
                tab.filter.category_id.clear();
                tab.filter.category.clear();
            }
        }
        tab.roadmap_view = road_view;

        if let LoadedDoc::Roadmap(doc) = &tab.doc {
            let categories: Vec<(String, String)> = doc
                .categories
                .iter()
                .map(|c| (c.id.clone(), c.name.clone()))
                .collect();
            let summary = overview::filter_summary(doc, &tab.filter, road_view);
            // 类别下拉：推进看板无独立分类栏放筛选行；明细网格用类别 tab；战略全景/责任矩阵放到右侧与图例同栏。
            roadmap_filter_bar(
                ui,
                &mut tab.filter,
                &mut tab.date_granularity,
                &categories,
                road_view == RoadmapView::Kanban,
                summary,
            );
        }
        ui.add_space(2.0);
    });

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
                    archived,
                    &mut edit_action,
                    &mut pending_modal,
                );
                let selected = tab.category_tab.min(doc.categories.len() - 1);
                let category = &doc.categories[selected];
                let filter_empty = tab.filter.is_empty()
                    && tab.filter.category_id.trim().is_empty()
                    && tab.filter.category.trim().is_empty();
                let visible_nodes: Vec<(usize, usize, &RoadNode)> = category
                    .tasks
                    .iter()
                    .enumerate()
                    .flat_map(|(ti, task)| {
                        task.nodes
                            .iter()
                            .enumerate()
                            .filter(|(_, node)| {
                                node_matches_filter(&tab.filter, category, task, node)
                            })
                            .map(move |(ni, node)| (ti, ni, node))
                    })
                    .collect();
                let wrap_text = tab.wrap_text;
                grid_table(
                    ui,
                    selected,
                    category,
                    &visible_nodes,
                    archived,
                    filter_empty,
                    wrap_text,
                    tab.date_granularity,
                    &mut pending_modal,
                    &mut toggle_request,
                    &mut edit_action,
                );
            }
        }
    } else if let LoadedDoc::Roadmap(doc) = &tab.doc {
        overview::show_view(
            ui,
            doc,
            road_view,
            &mut tab.filter,
            &mut tab.horizon,
            &mut tab.granularity,
            tab.date_granularity,
            &mut tab.gantt_page,
            &mut tab.matrix_cell,
            &mut tab.kanban_expanded,
            &mut pending_modal,
            archived,
            manuscript_id,
        );
    }

    // 勾选确认即时落库。
    let mut did_toggle = false;
    if let Some((node_id, item_index)) = toggle_request.take()
        && let LoadedDoc::Roadmap(doc) = &mut tab.doc
    {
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
    if did_toggle && let Err(error) = tab.reload(store) {
        tab.error = Some(format!("重新读取计划失败：{error}"));
    }

    // 右键上移/下移/复制任务：原子改内存副本并提交版本。
    if let Some(action) = edit_action.take() {
        let mut apply_result = None;
        if let LoadedDoc::Roadmap(doc) = &mut tab.doc {
            let mut temp = doc.clone();
            match move_within_doc(&mut temp, &action) {
                Ok(keep_cat_id) => {
                    *doc = temp;
                    apply_result = Some(Ok(keep_cat_id));
                }
                Err(err) => apply_result = Some(Err(err)),
            }
        }
        match apply_result {
            Some(Ok(keep_cat_id)) => {
                let comment = match action {
                    RoadEditAction::CopyTask(..) => "复制重点任务",
                    _ => "调整排序",
                };
                if save_and_reload(store, tab, state, comment).is_ok()
                    && let LoadedDoc::Roadmap(doc) = &tab.doc
                {
                    if let Some(id) = keep_cat_id
                        && let Some(idx) = doc.categories.iter().position(|c| c.id == id)
                    {
                        tab.category_tab = idx;
                    }
                    if let RoadEditAction::CopyTask(copy_ci, _) = &action {
                        tab.category_tab = (*copy_ci).min(doc.categories.len().saturating_sub(1));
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
            let filtered = tab.filter.apply(doc);
            let matched_nodes: usize = filtered
                .categories
                .iter()
                .flat_map(|c| c.tasks.iter())
                .map(|t| t.nodes.len())
                .sum();
            if !tab.filter.is_empty() && matched_nodes == 0 {
                state.fail("当前筛选下没有可导出的节点，请调整筛选条件");
            } else {
                state.action = Some(Action::ExportRoadmap {
                    doc: doc.clone(),
                    filter: tab.filter.clone(),
                    date_granularity: tab.date_granularity,
                });
            }
        }
    }

    let modal = tab.modal.take().or(pending_modal);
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

/// 路线图第 1 栏：标题 + 视图切换 +（明细网格）截断/换行 + 右侧新建/导出/版本/元数据同一栏。
#[allow(clippy::too_many_arguments)]
fn roadmap_top_bar(
    ui: &mut egui::Ui,
    doc: &RoadmapDoc,
    archived: bool,
    view: &mut RoadmapView,
    wrap_text: &mut bool,
    category_tab: usize,
    filter_category_id: &str,
    pending_modal: &mut Option<Modal>,
    want_export: &mut bool,
) {
    let title = if doc.title.trim().is_empty() {
        "未命名路线图"
    } else {
        doc.title.trim()
    };
    let view_labels = ["明细网格", "战略全景", "责任矩阵", "推进看板"];
    let view_w = seg_labels_width(ui, &view_labels);
    let wrap_w = if *view == RoadmapView::Grid {
        seg_labels_width(ui, &["截断", "换行"]) + 4.0
    } else {
        0.0
    };
    let actions_w = if archived { 156.0 } else { 312.0 };

    // 右槽为 right_to_left 布局：按最右先写顺序 -> 元数据、版本、导出、新建（视觉左到右：新建…元数据）。
    let mut emit_actions_rtl = |ui: &mut egui::Ui| {
        if !archived
            && tool_action_button(ui, theme::Icon::Edit, "元数据", false)
                .on_hover_text("编辑标题、备注与版本说明")
                .clicked()
        {
            *pending_modal = Some(Modal::Metadata {
                title: doc.title.clone(),
                note: doc.note.clone(),
                comment: String::new(),
            });
        }
        if tool_action_button(ui, theme::Icon::History, "版本", false)
            .on_hover_text("历史版本与回退")
            .clicked()
        {
            *pending_modal = Some(Modal::Versions {
                list: Vec::new(),
                confirm: None,
            });
        }
        if tool_action_button(ui, theme::Icon::FileDown, "导出", false)
            .on_hover_text("按当前筛选条件导出 Excel")
            .clicked()
        {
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
                    if let Some((ci, ti)) =
                        default_node_parent(doc, category_tab, filter_category_id)
                    {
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
        let chip_room = if archived { 120.0 } else { 66.0 };
        let title_w = (max_w - chip_room).max(48.0);
        ui.allocate_ui_with_layout(
            egui::vec2(title_w, TOOL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().interact_size.y = TOOL_H;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(title)
                            .size(15.0)
                            .strong()
                            .color(theme::text()),
                    )
                    .truncate(),
                )
                .on_hover_text(title);
            },
        );
        theme::chip(ui, "路线图", theme::text(), theme::accent_soft());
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
                if compact_selected_label(ui, !*wrap_text, "截断")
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
    category_tab.min(doc.categories.len().saturating_sub(1))
}

fn default_node_parent(
    doc: &RoadmapDoc,
    category_tab: usize,
    filter_category_id: &str,
) -> Option<(usize, usize)> {
    let preferred_ci = default_category_index(doc, category_tab, filter_category_id);
    if let Some(cat) = doc.categories.get(preferred_ci)
        && !cat.tasks.is_empty()
    {
        return Some((preferred_ci, 0));
    }
    doc.categories.iter().enumerate().find_map(|(ci, cat)| {
        if cat.tasks.is_empty() {
            None
        } else {
            Some((ci, 0))
        }
    })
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
fn roadmap_filter_bar(
    ui: &mut egui::Ui,
    filter: &mut RoadmapFilter,
    date_granularity: &mut DateGranularity,
    categories: &[(String, String)],
    show_category: bool,
    summary: Option<String>,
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

        // 起止日期区间组（原子不拆行）。
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            ui.spacing_mut().interact_size.y = TOOL_H;
            let date_w = if roomy { 94.0 } else { 84.0 };
            tool_field(
                ui,
                &mut filter.due_from,
                "开始日期",
                date_w,
                Some("含当天：可填 2026-07-15；只填 2026-07 按当月 1 日，只填 2026 按 1 月 1 日"),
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
                Some("含当天：可填 2026-07-15；只填 2026-07 按当月最后一天，只填 2026 按 12 月 31 日"),
            );
        });

        // 日期文字显示粒度（年 / 季度 / 月 / 日），四视图联动并影响导出时间节点列。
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
                    "节点日期显示粒度：明细网格、看板、矩阵明细与导出 Excel 的时间节点列同步变化；悬停日期可看完整年月日",
                );
        });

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

        tool_field(
            ui,
            &mut filter.keyword,
            "关键词",
            if roomy { 122.0 } else { 96.0 },
            Some("搜索任务、节点、成果、检验标准、类别、责任单位与责任人"),
        );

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
            let short = if err.contains("晚于") || err.contains("倒置") {
                "开始晚于结束"
            } else {
                "起止日期无效"
            };
            let (rect, _) = ui.allocate_exact_size(egui::vec2(112.0, 26.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, theme::chrome_radius(6), theme::danger_soft());
            theme::Icon::TriangleAlert
                .image_sized(13.0)
                .tint(theme::danger())
                .paint_at(
                    ui,
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 13.0, rect.center().y),
                        egui::vec2(13.0, 13.0),
                    ),
                );
            let font = egui::FontId::proportional(theme::font_sizes::SMALL);
            ui.painter().text(
                egui::pos2(rect.left() + 23.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                short,
                font,
                theme::text(),
            );
            ui.interact(
                rect,
                egui::Id::unique(("road_filter_err_tip", short)),
                egui::Sense::hover(),
            )
            .on_hover_text(err);
        }

        if roomy && let Some(summary) = summary {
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
                    .wrap_mode(egui::TextWrapMode::Extend),
                );
            });
        }
    });
}

// ───────────────────────────── 类别 tab ─────────────────────────────

fn category_tabs_total_w(ui: &egui::Ui, doc: &RoadmapDoc, archived: bool) -> f32 {
    let font = egui::FontId::proportional(13.0);
    let mut w = if archived { 4.0 } else { 32.0 };
    for (i, category) in doc.categories.iter().enumerate() {
        let label = format!("{}  {}", category.name.trim(), category.tasks.len());
        let galley = ui
            .painter()
            .layout_no_wrap(label, font.clone(), theme::text());
        let tw = galley.size().x.min(220.0);
        w += (tw + 16.0).max(48.0) + if i > 0 { 4.0 } else { 0.0 };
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
            let tab_ids: Vec<egui::Id> = doc
                .categories
                .iter()
                .map(|category| {
                    egui::Id::unique(("road_category_tab_id", manuscript_id, category.id.as_str()))
                })
                .collect();
            let focused_idx = ui.ctx().memory(|m| {
                m.focused()
                    .and_then(|fid| tab_ids.iter().position(|id| *id == fid))
            });

            for (ci, category) in doc.categories.iter().enumerate() {
                let selected = *category_tab == ci;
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
                let id = tab_ids[ci];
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
                if selected && (last_selected != Some(ci) || resp.has_focus()) {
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
                    *category_tab = ci;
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

            // 类别 tab 焦点在 strip 上时支持左右方向键切换。
            if let Some(cur) = focused_idx {
                let left =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
                let right =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
                let next = if left {
                    cur.checked_sub(1).or(Some(0))
                } else if right {
                    Some((cur + 1).min(doc.categories.len().saturating_sub(1)))
                } else {
                    None
                };
                if let Some(next_ci) = next {
                    *category_tab = next_ci;
                    ui.ctx().memory_mut(|m| m.request_focus(tab_ids[next_ci]));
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
    category: &RoadCategory,
    filter: &mut RoadmapFilter,
    archived: bool,
    rtl: bool,
    show_summary: bool,
) {
    let (status_counts, visible_node_count, visible_task_count) =
        status_counts_excluding_status(category, filter);
    ui.spacing_mut().interact_size.y = TOOL_H;
    ui.spacing_mut().item_spacing.x = 4.0;
    let category_name = if category.name.trim().is_empty() {
        "未命名类别"
    } else {
        category.name.trim()
    };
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

fn road_pills_band_w(
    ui: &egui::Ui,
    category: &RoadCategory,
    filter: &RoadmapFilter,
    show_summary: bool,
) -> f32 {
    let (status_counts, visible_node_count, visible_task_count) =
        status_counts_excluding_status(category, filter);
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
    archived: bool,
    edit_action: &mut Option<RoadEditAction>,
    pending_modal: &mut Option<Modal>,
) {
    if doc.categories.is_empty() {
        return;
    }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let selected = (*category_tab).min(doc.categories.len() - 1);
        let avail_w = ui.available_width();
        let show_summary = avail_w >= 1080.0;
        let right_w = road_pills_band_w(ui, &doc.categories[selected], filter, show_summary);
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
            let fresh_idx = (*category_tab).min(doc.categories.len() - 1);
            {
                let mut r_ui = band_right_child_ui(ui, r_rect);
                road_status_pills_row(
                    &mut r_ui,
                    &doc.categories[fresh_idx],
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
            let fresh_idx = (*category_tab).min(doc.categories.len() - 1);
            ui.horizontal(|ui| {
                road_status_pills_row(
                    ui,
                    &doc.categories[fresh_idx],
                    filter,
                    archived,
                    false,
                    true,
                );
            });
        }
        ui.add_space(2.0);
    });
}

// ───────────────────────────── 明细网格 ─────────────────────────────

fn responsible_text(node: &RoadNode) -> String {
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

#[allow(clippy::too_many_arguments)]
fn grid_table(
    ui: &mut egui::Ui,
    ci_real: usize,
    category: &RoadCategory,
    visible_nodes: &[(usize, usize, &RoadNode)],
    archived: bool,
    filter_empty: bool,
    wrap: bool,
    date_granularity: DateGranularity,
    pending_modal: &mut Option<Modal>,
    toggle_request: &mut Option<(String, usize)>,
    edit_action: &mut Option<RoadEditAction>,
) {
    let avail_w = (ui.available_width() - 16.0).max(300.0);
    let scaled = grid::scaled_cols_min(&ROAD_COLS, avail_w, &ROAD_MIN_COLS);
    let widths: Vec<f32> = scaled.iter().map(|c| c.width).collect();
    let total_w: f32 = widths.iter().sum();
    grid::frozen_header_table(
        ui,
        ("road_table_frozen_body", ci_real),
        &scaled,
        HEADER_H,
        |ui| {
            ui.set_width(total_w);
            ui.set_min_width(total_w);
            let task_order = visible_task_order(category, visible_nodes, filter_empty);
            if task_order.is_empty() {
                let msg = if filter_empty {
                    "这个类别下还没有重点任务。可右键上方类别 tab 或点右上角「新建」新建重点任务。"
                } else {
                    "当前筛选条件下没有节点。"
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(msg)
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    )
                    .wrap(),
                );
                return;
            }
            for (row_index, ti) in task_order.iter().enumerate() {
                let task = &category.tasks[*ti];
                let nodes_for_task: Vec<(usize, &RoadNode)> = visible_nodes
                    .iter()
                    .filter(|(t, _, _)| t == ti)
                    .map(|(_, ni, node)| (*ni, *node))
                    .collect();

                // 行高预算：第 4 列上方短状态徽标 25px + 下方名称高度；其它列照常换行测量。
                let mut node_heights: Vec<f32> = nodes_for_task
                    .iter()
                    .map(|(_, node)| {
                        let items = node.acceptance_list();
                        if wrap {
                            let mut h = 25.0
                                + grid::measure_height_bold(ui, &node.name, widths[3], true, 22.0);
                            h = h.max(grid::measure_height(
                                ui,
                                &node.deliverable,
                                widths[5],
                                true,
                                ROAD_ROW_H,
                            ));
                            let item_h: f32 = items
                                .iter()
                                .filter(|item| !item.text.trim().is_empty())
                                .map(|item| {
                                    grid::measure_height(
                                        ui,
                                        &item.text,
                                        (widths[6] - 44.0).max(30.0),
                                        true,
                                        ACCEPT_ITEM_PITCH,
                                    )
                                })
                                .sum::<f32>()
                                + 12.0;
                            h = h.max(item_h);
                            h = h.max(grid::measure_height(
                                ui,
                                &week::format_due_by_granularity(&node.due_date, date_granularity),
                                widths[4],
                                true,
                                ROAD_ROW_H,
                            ));
                            h = h.max(grid::measure_height(
                                ui,
                                &responsible_text(node),
                                widths[7],
                                true,
                                ROAD_ROW_H,
                            ));
                            h.max(ROAD_ROW_H)
                        } else {
                            let lines = items
                                .iter()
                                .filter(|item| !item.text.trim().is_empty())
                                .count()
                                .max(1) as f32;
                            (lines * ACCEPT_ITEM_PITCH + 12.0).max(ROAD_ROW_H)
                        }
                    })
                    .collect();
                let mut group_h: f32 = node_heights.iter().sum::<f32>().max(ROAD_ROW_H);
                let task_text_h = if wrap {
                    [
                        grid::measure_height_bold(
                            ui,
                            task.code.trim(),
                            widths[0],
                            true,
                            ROAD_ROW_H,
                        ),
                        grid::measure_height(
                            ui,
                            task.subcategory.trim(),
                            widths[1],
                            true,
                            ROAD_ROW_H,
                        ),
                        grid::measure_height_bold(
                            ui,
                            task.name.trim(),
                            widths[2],
                            true,
                            ROAD_ROW_H,
                        ),
                    ]
                    .into_iter()
                    .fold(ROAD_ROW_H, f32::max)
                } else {
                    ROAD_ROW_H
                };
                if task_text_h > group_h {
                    if nodes_for_task.is_empty() {
                        group_h = task_text_h;
                    } else if let Some(last) = node_heights.last_mut() {
                        *last += task_text_h - group_h;
                        group_h = task_text_h;
                    }
                }
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(total_w, group_h), egui::Sense::hover());
                grid::row_background(ui, rect, row_index % 2 == 1, false);
                let xs = grid::column_x(&widths, rect.left());

                // 先注册合并父格与各行点击响应，再绘制文字与子控件（V04/V05）。
                let parent_rect =
                    egui::Rect::from_min_max(rect.min, egui::pos2(xs[3], rect.bottom()));
                let parent_resp = ui.interact(
                    parent_rect,
                    egui::Id::unique(("road_parent_cell", task.id.as_str(), row_index)),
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

                // 左侧合并三列文本（先画点击响应后画 cell）。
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

                if nodes_for_task.is_empty() {
                    let hint_rect = egui::Rect::from_min_max(
                        egui::pos2(xs[3], rect.top()),
                        egui::pos2(rect.right(), rect.bottom()),
                    );
                    grid::text_cell_mode(
                        ui,
                        hint_rect,
                        if archived {
                            "暂无节点"
                        } else {
                            "暂无节点 · 右键重点任务可新建节点"
                        },
                        false,
                        false,
                        theme::text_soft(),
                        wrap,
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
                                egui::pos2(xs[6] + 36.0, row_rect.bottom()),
                            );
                            cb_zone.contains(p)
                        });

                    // 第 4 列：顶部短状态徽标 + 下方节点任务名，绝不重叠。
                    paint_node_status_badge_at(
                        ui,
                        egui::pos2(xs[3] + 8.0, row_rect.top() + 4.0),
                        (widths[3] - 16.0).max(40.0),
                        status,
                    );
                    let name_cell_rect = egui::Rect::from_min_max(
                        egui::pos2(xs[3], row_rect.top() + 25.0),
                        egui::pos2(xs[4], row_rect.bottom()),
                    );
                    grid::text_cell_mode(
                        ui,
                        name_cell_rect,
                        node.name.trim(),
                        ROAD_COLS[3].center,
                        true,
                        theme::text(),
                        wrap,
                    );

                    let due = week::format_due_by_granularity(&node.due_date, date_granularity);
                    let due_tip = week::format_due_full_tip(&node.due_date);
                    for (col_index, value) in [(4usize, due.as_str()), (5, node.deliverable.trim())]
                    {
                        let cell_rect = egui::Rect::from_min_size(
                            egui::pos2(xs[col_index], row_rect.top()),
                            egui::vec2(xs[col_index + 1] - xs[col_index], row_rect.height()),
                        );
                        if col_index == 4 && !node.due_date.trim().is_empty() {
                            grid::text_cell_mode_with_tip(
                                ui,
                                cell_rect,
                                value,
                                ROAD_COLS[col_index].center,
                                false,
                                theme::text(),
                                wrap,
                                Some(&due_tip),
                            );
                        } else {
                            grid::text_cell_mode(
                                ui,
                                cell_rect,
                                value,
                                ROAD_COLS[col_index].center,
                                false,
                                theme::text(),
                                wrap,
                            );
                        }
                    }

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

                    grid::text_cell_mode(
                        ui,
                        egui::Rect::from_min_max(
                            egui::pos2(xs[7], row_rect.top()),
                            egui::pos2(rect.right(), row_rect.bottom()),
                        ),
                        &responsible_text(node),
                        false,
                        false,
                        theme::text(),
                        wrap,
                    );

                    // 网格细线画在行内容下层不遮文字，画在线条用极细边框色。
                    grid::line(
                        ui,
                        xs[3],
                        row_rect.bottom(),
                        rect.right(),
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
        },
    );
}

/// 用原生 `egui::Checkbox` 绘制逐条验收勾选；返回本行所有 checkbox 矩形供行双击避让。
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
    let non_empty_count = items.iter().filter(|i| !i.text.trim().is_empty()).count();
    if non_empty_count == 0 {
        grid::text_cell_mode(
            ui,
            rect,
            "未设检验标准（可在编辑弹窗中手动设定状态）",
            false,
            false,
            theme::text_soft(),
            wrap,
        );
        return cb_rects;
    }

    let mut y = rect.top() + 5.0;
    for (index, item) in items.iter().enumerate() {
        if item.text.trim().is_empty() {
            continue;
        }
        let text_width = (rect.width() - 44.0).max(30.0);
        let item_h = if wrap {
            grid::measure_height(ui, &item.text, text_width + 12.0, true, ACCEPT_ITEM_PITCH)
                .max(ACCEPT_ITEM_PITCH)
        } else {
            ACCEPT_ITEM_PITCH
        };
        let box_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, y + 1.0),
            egui::vec2(28.0, 28.0),
        );
        let label = format!("检验标准{}：{}", index + 1, item.text.trim());
        let mut checked = item.done;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(box_rect).layout(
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
        if archived {
            resp.on_hover_text("已归档计划只读，不能修改检验标准");
        } else {
            let clicked = resp.clicked();
            resp.on_hover_text("确认 / 取消达成（按验收与到期日期自动判定状态）");
            if clicked {
                *toggle_request = Some((node_id.to_string(), index));
            }
        }
        cb_rects.push(box_rect);

        let text_rect = egui::Rect::from_min_max(
            egui::pos2(box_rect.right() + 4.0, y),
            egui::pos2(rect.right() - 6.0, y + item_h),
        );
        grid::text_cell_mode(
            ui,
            text_rect,
            &item.text,
            false,
            false,
            if item.done {
                theme::text_soft()
            } else {
                theme::text()
            },
            wrap,
        );
        y += item_h;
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
            LoadedDoc::Roadmap(doc) => doc.categories.get(tab.category_tab).map(|c| c.id.clone()),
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
                    .unwrap_or_else(|| {
                        tab.category_tab.min(doc.categories.len().saturating_sub(1))
                    });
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
    let mut delete = false;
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
                    ui.add(
                        egui::TextEdit::singleline(&mut name).desired_width(ui.available_width()),
                    );
                });
            modal_edit_buttons(
                ui,
                tab.modal_error.as_deref(),
                if editing.is_some() {
                    Some("删除这个类别（连同其下任务与节点）")
                } else {
                    None
                },
                !name.trim().is_empty(),
                true,
            )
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
                        tab.category_tab = index.min(doc.categories.len() - 1);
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
    let mut delete = false;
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
                    fixed_text_area(
                        ui,
                        ("road_task_name", tab.manuscript_id),
                        2,
                        ui.available_width(),
                        &mut name,
                        "输入重点任务名称",
                    );
                });
            modal_edit_buttons(
                ui,
                tab.modal_error.as_deref(),
                if editing.is_some() {
                    Some("删除这项重点任务（连同其下节点）")
                } else {
                    None
                },
                can_save,
                true,
            )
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
                    tab.category_tab = ci;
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

/// 在指定屏幕矩形内放置一个定宽多行输入框，不改变外框尺寸。
fn place_acceptance_field(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    id_salt: impl egui::AsIdSalt,
    text: &mut String,
    hint: &str,
) -> egui::Response {
    // 多行自动换行：换行只发生在字符边界，不会像横向滚动单行框那样把末尾汉字切掉半个偏旁；
    // 外框高度按完整 2 行预留，常见标准 2 行内完整显示无需内滚动条。
    ui.put(
        rect,
        egui::TextEdit::multiline(text)
            .id(egui::Id::unique(id_salt))
            .hint_text(hint.to_owned())
            .desired_rows(2)
            .margin(egui::Margin::symmetric(8, 4)),
    )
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

    let body_height = modal_body_height(ctx, 512.0);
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

            egui::ScrollArea::vertical()
                .id_salt("road_node_modal_scroll")
                .scroll([false, true])
                .auto_shrink([false, false])
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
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

                    // 检验标准编辑区。
                    ui.label("检验标准（可留空；勾选状态在明细网格确认，状态自动推导）");
                    let item_count = node.acceptance_items.len();
                    for (ii, item) in node.acceptance_items.iter_mut().enumerate() {
                        let w = ui.available_width();
                        let spacing = ui.spacing().item_spacing.x;
                        if w >= 420.0 {
                            // 单行：checkbox + 定宽文本框 + 右侧固定控制组。
                            let controls_w = 112.0;
                            let cb_w = 30.0;
                            let edit_w = (w - cb_w - controls_w - spacing * 2.0).max(80.0);
                            let edit_h = (ui.text_style_height(&egui::TextStyle::Body) * 2.0 + 14.0)
                                .max(44.0);
                            let (row_rect, _) =
                                ui.allocate_exact_size(egui::vec2(w, edit_h + 6.0), egui::Sense::hover());
                            let cb_rect = egui::Rect::from_center_size(
                                egui::pos2(
                                    row_rect.left() + 14.0,
                                    row_rect.center().y,
                                ),
                                egui::vec2(28.0, 28.0),
                            );
                            let edit_rect = egui::Rect::from_center_size(
                                egui::pos2(
                                    cb_rect.right() + spacing + edit_w / 2.0,
                                    row_rect.center().y,
                                ),
                                egui::vec2(edit_w, edit_h),
                            );
                            let controls_rect = egui::Rect::from_center_size(
                                egui::pos2(
                                    edit_rect.right() + spacing + controls_w / 2.0,
                                    row_rect.center().y,
                                ),
                                egui::vec2(controls_w, 30.0),
                            );
                            ui.put(cb_rect, egui::Checkbox::new(&mut item.done, ""));
                            place_acceptance_field(
                                ui,
                                edit_rect,
                                ("road_node_acceptance_field", ii),
                                &mut item.text,
                                "一条可检验的标准",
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
                            // 窄弹窗两行小组：第一行 checkbox + 满宽文本框，第二行右侧控制组。
                            let edit_h = (ui.text_style_height(&egui::TextStyle::Body) * 2.0 + 14.0)
                                .max(44.0);
                            let row_h = edit_h + 34.0 + 4.0;
                            let (row_rect, _) =
                                ui.allocate_exact_size(egui::vec2(w, row_h), egui::Sense::hover());
                            let cb_rect = egui::Rect::from_min_size(
                                egui::pos2(row_rect.left(), row_rect.top() + 8.0),
                                egui::vec2(28.0, 28.0),
                            );
                            let edit_rect = egui::Rect::from_min_size(
                                egui::pos2(cb_rect.right() + spacing, row_rect.top()),
                                egui::vec2(
                                    (row_rect.right() - (cb_rect.right() + spacing)).max(40.0),
                                    edit_h,
                                ),
                            );
                            let controls_rect = egui::Rect::from_min_size(
                                egui::pos2(row_rect.right() - 112.0, edit_rect.bottom() + 4.0),
                                egui::vec2(112.0, 30.0),
                            );
                            ui.put(cb_rect, egui::Checkbox::new(&mut item.done, ""));
                            place_acceptance_field(
                                ui,
                                edit_rect,
                                ("road_node_acceptance_field", ii),
                                &mut item.text,
                                "一条可检验的标准",
                            );
                            ui.painter().text(
                                egui::pos2(row_rect.left() + 6.0, controls_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                format!("第 {} 条", ii + 1),
                                egui::FontId::proportional(theme::font_sizes::SMALL),
                                theme::text_soft(),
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
                    }
                    if ui
                        .add(theme::icon_text_button(
                            theme::Icon::Plus,
                            "添加检验标准",
                        ))
                        .on_hover_text("添加一条可检验标准")
                        .clicked()
                    {
                        node.acceptance_items.push(AcceptItem::default());
                    }
                    ui.add_space(6.0);

                    // 责任单位 / 责任人。
                    ui.label("责任单位 / 责任人（一一对应）");
                    ui.label(
                        egui::RichText::new("多人用顿号分隔；填报首位为主责，可用右侧按钮调整顺序")
                            .size(theme::font_sizes::SMALL)
                            .color(theme::text_soft()),
                    );
                    let pair_count = node.responsible.len();
                    for (pi, pair) in node.responsible.iter_mut().enumerate() {
                        let w = ui.available_width();
                        let spacing = ui.spacing().item_spacing.x;
                        if w >= 380.0 {
                            let controls_w = 112.0;
                            let between_w = 30.0;
                            let row_h = 32.0;
                            let (row_rect, _) =
                                ui.allocate_exact_size(egui::vec2(w, row_h + 4.0), egui::Sense::hover());
                            let controls_rect = egui::Rect::from_min_size(
                                egui::pos2(row_rect.right() - controls_w, row_rect.top()),
                                egui::vec2(controls_w, row_h - 2.0),
                            );
                            let left_fields_w =
                                (controls_rect.left() - spacing - row_rect.left()).max(80.0);
                            let unit_w = ((left_fields_w - between_w - spacing * 2.0) * 0.52).max(40.0);
                            let unit_rect = egui::Rect::from_min_size(
                                egui::pos2(row_rect.left(), row_rect.top()),
                                egui::vec2(unit_w, row_h - 2.0),
                            );
                            let between_rect = egui::Rect::from_min_size(
                                egui::pos2(unit_rect.right() + spacing, row_rect.top()),
                                egui::vec2(between_w, row_h - 2.0),
                            );
                            let owner_left = between_rect.right() + spacing;
                            let owner_rect = egui::Rect::from_min_size(
                                egui::pos2(owner_left, row_rect.top()),
                                egui::vec2(
                                    (controls_rect.left() - spacing - owner_left).max(40.0),
                                    row_h - 2.0,
                                ),
                            );
                            ui.put(
                                unit_rect,
                                egui::TextEdit::singleline(&mut pair.unit)
                                    .hint_text("责任单位")
                                    .desired_width(unit_w),
                            );
                            ui.put(
                                between_rect,
                                egui::Label::new(
                                    egui::RichText::new("对应")
                                        .size(theme::font_sizes::SMALL)
                                        .color(theme::text_soft()),
                                ),
                            );
                            ui.put(
                                owner_rect,
                                egui::TextEdit::singleline(&mut pair.owner)
                                    .hint_text("责任人")
                                    .desired_width(owner_rect.width()),
                            );
                            let (up, down, remove) = draw_triple_controls(
                                ui,
                                controls_rect,
                                pi,
                                pair_count,
                                "责任人行",
                                "责任人行",
                                &format!("移除这对 {}", pi + 1),
                                false,
                            );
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
                            // 窄于 380：第一行单位整宽，第二行责任人 + 右侧固定控制组。
                            let controls_w = 112.0;
                            let (row_rect, _) =
                                ui.allocate_exact_size(egui::vec2(w, 70.0), egui::Sense::hover());
                            let unit_rect = egui::Rect::from_min_size(
                                row_rect.min,
                                egui::vec2(w, 30.0),
                            );
                            let owner_rect = egui::Rect::from_min_size(
                                egui::pos2(row_rect.left(), row_rect.top() + 36.0),
                                egui::vec2(
                                    (w - controls_w - spacing).max(40.0),
                                    30.0,
                                ),
                            );
                            let controls_rect = egui::Rect::from_min_size(
                                egui::pos2(row_rect.right() - controls_w, row_rect.top() + 36.0),
                                egui::vec2(controls_w, 30.0),
                            );
                            ui.put(
                                unit_rect,
                                egui::TextEdit::singleline(&mut pair.unit)
                                    .hint_text("责任单位")
                                    .desired_width(unit_rect.width()),
                            );
                            ui.put(
                                owner_rect,
                                egui::TextEdit::singleline(&mut pair.owner)
                                    .hint_text("责任人")
                                    .desired_width(owner_rect.width()),
                            );
                            let (up, down, remove) = draw_triple_controls(
                                ui,
                                controls_rect,
                                pi,
                                pair_count,
                                "责任人行",
                                "责任人行",
                                &format!("移除这对 {}", pi + 1),
                                false,
                            );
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

                });
            modal_edit_buttons(
                ui,
                tab.modal_error.as_deref(),
                if editing.is_some() {
                    Some("删除这个节点")
                } else {
                    None
                },
                can_save,
                true,
            )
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
}
