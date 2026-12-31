//! 工作计划标签页界面：中间是只读分析视图（筛选、统计、表格），增删改全部走悬浮弹窗。
//!
//! 计划已从任务助手迁到稿件库：左栏文档列表不再存在，入口是稿件管理的「路线图 /
//! 周工作计划」分类与打开后的计划标签页。编辑弹窗用 `egui::Modal` + `ModalGuard`
//! 遮罩拦截背景，带阴影与略透明的浮起表面；保存即提交版本，可回退，不做版本对照。

mod grid;
mod roadmap;
mod weekly;

use crate::manuscript::VersionRow;
use crate::theme;
use crate::work_plan::{
    DocKind, RoadmapDoc, RoadmapFilter, Store, WeeklyDoc, WeeklyExportOptions, WeeklyFilter,
};
use eframe::egui;
use std::collections::{BTreeSet, HashMap};

/// 周工作台账的两种只读视图。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeeklyView {
    #[default]
    Week,
    Matrix,
    Timeline,
}

/// 页面需要应用层做的事（导出会话、后台导入）。
#[allow(clippy::enum_variant_names)]
pub enum Action {
    ExportRoadmap {
        doc: Box<RoadmapDoc>,
        filter: RoadmapFilter,
    },
    ExportWeekly {
        doc: Box<WeeklyDoc>,
        options: WeeklyExportOptions,
    },
    ExportSingleWeek {
        doc: Box<WeeklyDoc>,
        week: String,
        filter: WeeklyFilter,
    },
}

pub(crate) enum LoadedDoc {
    Roadmap(Box<RoadmapDoc>),
    Weekly(Box<WeeklyDoc>),
}

/// 打开着的模态编辑框草稿。
pub(crate) enum Modal {
    Metadata {
        title: String,
        note: String,
    },
    Category {
        /// 正在改的下标；None = 新建。
        editing: Option<usize>,
        name: String,
    },
    RoadTask {
        category: usize,
        editing: Option<usize>,
        code: String,
        subcategory: String,
        name: String,
    },
    Node {
        category: usize,
        task: usize,
        editing: Option<usize>,
        node: crate::work_plan::RoadNode,
    },
    WeeklyGroup {
        editing: Option<usize>,
        name: String,
    },
    WeekTask {
        editing: Option<usize>,
        task: crate::work_plan::WeekTask,
        week: String,
        plan: String,
        exec: String,
        next_plan: String,
        status: crate::work_plan::WeekStatus,
    },
    Versions {
        list: Vec<VersionRow>,
        confirm: Option<i64>,
    },
}

pub(crate) struct PlanTab {
    pub kind: DocKind,
    pub manuscript_id: i64,
    pub doc: LoadedDoc,
    pub archived: bool,
    pub error: Option<String>,
    // 路线图筛选
    pub filter: RoadmapFilter,
    /// 路线图当前展开的类别 tab 下标。
    pub category_tab: usize,
    /// 周台账（按周表 / 周矩阵）当前选中的组别标签下标。
    pub week_group_tab: usize,
    /// 文字显示模式：false = 单行省略截断，true = 自动换行显示全文。
    pub wrap_text: bool,
    // 周台账查看
    pub week: String,
    pub weekly_filter: WeeklyFilter,
    pub week_status_filter: String,
    pub view: WeeklyView,
    pub timeline_task: Option<String>,
    // 导出周选择
    pub export_panel: bool,
    pub export_candidates: Vec<String>,
    pub export_selected: BTreeSet<String>,
    // 弹窗
    pub modal: Option<Modal>,
    pub modal_error: Option<String>,
}

impl PlanTab {
    fn new(kind: DocKind, manuscript_id: i64, doc: LoadedDoc, archived: bool) -> Self {
        let today = crate::time_util::Local::now().date_naive();
        let mut week =
            crate::work_plan::week::format_date(crate::work_plan::week::monday_of(today));
        if let LoadedDoc::Weekly(doc) = &doc
            && let Some(last) = doc
                .used_weeks()
                .into_iter()
                .rev()
                .find(|item| crate::work_plan::week::week_bounds(item).is_some())
        {
            week = last;
        }
        Self {
            kind,
            manuscript_id,
            doc,
            archived,
            error: None,
            filter: RoadmapFilter::default(),
            category_tab: 0,
            week_group_tab: 0,
            wrap_text: false,
            week,
            weekly_filter: WeeklyFilter::default(),
            week_status_filter: String::new(),
            view: WeeklyView::Week,
            timeline_task: None,
            export_panel: false,
            export_candidates: Vec::new(),
            export_selected: BTreeSet::new(),
            modal: None,
            modal_error: None,
        }
    }
}

#[derive(Default)]
pub struct State {
    tabs: HashMap<i64, PlanTab>,
    pub notice: Option<String>,
    pub error: Option<String>,
    pub action: Option<Action>,
    /// 稿件管理工作计划分类里的搜索与确认状态。
    pub library_query: String,
    pub library_confirm_delete: Option<i64>,
    pub library_confirm_archive: Option<i64>,
    /// 后台解析完等待确认的 Excel 导入。
    pub import_preview: Option<crate::work_plan::ImportPreview>,
    pub import_busy: bool,
    pub request_import: bool,
    #[cfg(test)]
    pub debug_open: Option<&'static str>,
    #[cfg(test)]
    pub debug_task_code: String,
}

impl State {
    pub(crate) fn with_error(error: Option<String>) -> Self {
        Self {
            error,
            ..Default::default()
        }
    }
    pub fn ok(&mut self, text: impl Into<String>) {
        self.error = None;
        self.notice = Some(text.into());
    }
    pub fn fail(&mut self, text: impl Into<String>) {
        self.notice = None;
        self.error = Some(text.into());
    }
    /// 关闭标签时丢掉页面状态。
    pub fn forget_tab(&mut self, manuscript_id: i64) {
        self.tabs.remove(&manuscript_id);
    }

    /// 重新读取打开着的计划标签页；`changed` 为 None 时全部重载。
    pub fn reload_tabs(&mut self, store: &Store, changed: Option<&[i64]>) {
        for (manuscript_id, tab) in self.tabs.iter_mut() {
            if changed.is_none_or(|ids| ids.contains(manuscript_id))
                && let Err(error) = tab.reload(store)
            {
                tab.error = Some(error);
            }
        }
    }
}

impl PlanTab {
    fn reload(&mut self, store: &Store) -> Result<(), String> {
        let plan = store
            .open_plan(self.manuscript_id)
            .map_err(|error| format!("读取工作计划失败：{error:#}"))?;
        self.archived = store
            .plan_status(self.manuscript_id)
            .map(|status| status == crate::models::ManuscriptStatus::Archived)
            .unwrap_or(false);
        match plan {
            crate::work_plan::PlanDoc::Roadmap(doc) => {
                self.kind = DocKind::Roadmap;
                self.doc = LoadedDoc::Roadmap(Box::new(doc));
            }
            crate::work_plan::PlanDoc::Weekly(doc) => {
                if crate::work_plan::week::week_bounds(&self.week).is_none() {
                    let today = crate::time_util::Local::now().date_naive();
                    self.week = doc
                        .used_weeks()
                        .into_iter()
                        .rev()
                        .find(|item| crate::work_plan::week::week_bounds(item).is_some())
                        .unwrap_or_else(|| {
                            crate::work_plan::week::format_date(crate::work_plan::week::monday_of(
                                today,
                            ))
                        });
                }
                self.kind = DocKind::Weekly;
                self.doc = LoadedDoc::Weekly(Box::new(doc));
            }
        }
        Ok(())
    }
}

/// 渲染一个计划标签页。
#[allow(clippy::map_entry)]
pub(crate) fn show_plan_tab(
    ui: &mut egui::Ui,
    manuscript_id: i64,
    store: Option<&mut Store>,
    state: &mut State,
) {
    let Some(store) = store else {
        ui.colored_label(theme::warn(), "工作计划数据库不可用。");
        return;
    };
    if !state.tabs.contains_key(&manuscript_id) {
        let loaded = match store.open_plan(manuscript_id) {
            Ok(plan) => plan,
            Err(error) => {
                ui.colored_label(theme::warn(), format!("打开工作计划失败：{error:#}"));
                return;
            }
        };
        let archived = store
            .plan_status(manuscript_id)
            .map(|status| status == crate::models::ManuscriptStatus::Archived)
            .unwrap_or(false);
        let (kind, doc) = match loaded {
            crate::work_plan::PlanDoc::Roadmap(doc) => {
                (DocKind::Roadmap, LoadedDoc::Roadmap(Box::new(doc)))
            }
            crate::work_plan::PlanDoc::Weekly(doc) => {
                (DocKind::Weekly, LoadedDoc::Weekly(Box::new(doc)))
            }
        };
        #[allow(unused_mut)]
        let mut tab = PlanTab::new(kind, manuscript_id, doc, archived);
        #[cfg(test)]
        if let Some(scene) = state.debug_open.take() {
            match scene {
                "road_wrap" => {
                    tab.wrap_text = true;
                }
                "week_wrap" => {
                    tab.wrap_text = true;
                    // 样张从首周看起，覆盖长计划 / 长执行内容的真实换行。
                    if let LoadedDoc::Weekly(doc) = &tab.doc
                        && doc.used_weeks().iter().any(|week| week == "2026-11-02")
                    {
                        tab.week = "2026-11-02".into();
                    }
                }
                "matrix" => {
                    tab.view = WeeklyView::Matrix;
                    tab.week = "2026-11-02".into();
                }
                "matrix_wrap" => {
                    tab.view = WeeklyView::Matrix;
                    tab.week = "2026-11-02".into();
                    tab.wrap_text = true;
                }
                "timeline" => {
                    tab.view = WeeklyView::Timeline;
                    tab.week = "2026-11-02".into();
                    if let LoadedDoc::Weekly(doc) = &tab.doc {
                        tab.timeline_task = doc
                            .tasks
                            .iter()
                            .find(|task| task.code == state.debug_task_code)
                            .map(|task| task.id.clone());
                    }
                }
                "timeline_wrap" => {
                    tab.view = WeeklyView::Timeline;
                    tab.week = "2026-11-02".into();
                    tab.wrap_text = true;
                    if let LoadedDoc::Weekly(doc) = &tab.doc {
                        tab.timeline_task = doc
                            .tasks
                            .iter()
                            .find(|task| task.code == state.debug_task_code)
                            .map(|task| task.id.clone());
                    }
                }
                "node_modal" => {
                    if let LoadedDoc::Roadmap(doc) = &tab.doc {
                        for (ci, category) in doc.categories.iter().enumerate() {
                            if let Some((ti, task)) = category
                                .tasks
                                .iter()
                                .enumerate()
                                .find(|(_, task)| !task.nodes.is_empty())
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
                "week_modal" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc {
                        let week = doc
                            .used_weeks()
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "2026-11-02".into());
                        let entry = doc
                            .entry(&doc.tasks[0].id, &week)
                            .cloned()
                            .unwrap_or_default();
                        let next_week =
                            crate::work_plan::week::format_date(crate::work_plan::week::add_days(
                                crate::work_plan::week::parse_date(&week).unwrap_or_else(|| {
                                    crate::work_plan::week::parse_date("2000-01-03").expect("常量")
                                }),
                                7,
                            ));
                        let next_plan = doc
                            .entry(&doc.tasks[0].id, &next_week)
                            .map(|e| e.plan.clone())
                            .unwrap_or_default();
                        tab.modal = Some(Modal::WeekTask {
                            editing: Some(0),
                            task: doc.tasks[0].clone(),
                            week,
                            plan: entry.plan,
                            exec: entry.exec,
                            next_plan,
                            status: entry.status,
                        });
                    }
                }
                "road_meta_modal" => {
                    if let LoadedDoc::Roadmap(doc) = &tab.doc {
                        tab.modal = Some(Modal::Metadata {
                            title: doc.title.clone(),
                            note: doc.note.clone(),
                        });
                    }
                }
                "road_category_modal" => {
                    if let LoadedDoc::Roadmap(doc) = &tab.doc
                        && let Some(category) = doc.categories.first()
                    {
                        tab.modal = Some(Modal::Category {
                            editing: Some(0),
                            name: category.name.clone(),
                        });
                    }
                }
                "road_task_modal" => {
                    if let LoadedDoc::Roadmap(doc) = &tab.doc
                        && let Some(task) = doc.categories.first().and_then(|c| c.tasks.first())
                    {
                        tab.modal = Some(Modal::RoadTask {
                            category: 0,
                            editing: Some(0),
                            code: task.code.clone(),
                            subcategory: task.subcategory.clone(),
                            name: task.name.clone(),
                        });
                    }
                }
                "week_meta_modal" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc {
                        tab.modal = Some(Modal::Metadata {
                            title: doc.title.clone(),
                            note: doc.note.clone(),
                        });
                    }
                }
                "week_group_modal" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc
                        && let Some(group) = doc.groups.first()
                    {
                        tab.modal = Some(Modal::WeeklyGroup {
                            editing: Some(0),
                            name: group.name.clone(),
                        });
                    }
                }
                "export_modal" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc {
                        let mut candidates = doc.used_weeks();
                        candidates.sort();
                        candidates.dedup();
                        tab.export_candidates = candidates.clone();
                        tab.export_selected = candidates.into_iter().collect();
                        tab.export_panel = true;
                    }
                }
                "versions_modal" => {
                    tab.modal = Some(Modal::Versions {
                        list: Vec::new(),
                        confirm: None,
                    });
                }
                _ => {}
            }
        }
        state.tabs.insert(manuscript_id, tab);
    }
    let mut tab = state.tabs.remove(&manuscript_id).expect("刚插入");
    if let Some(error) = state.error.take() {
        tab.error = Some(error);
    }
    if let Some(error) = tab.error.clone() {
        ui.horizontal(|ui| {
            ui.colored_label(theme::warn(), error);
            if ui.small_button("知道了").clicked() {
                tab.error = None;
            }
        });
    }
    match tab.doc {
        LoadedDoc::Roadmap(_) => roadmap::show(ui, store, &mut tab, state),
        LoadedDoc::Weekly(_) => weekly::show(ui, store, &mut tab, state),
    }
    state.tabs.insert(manuscript_id, tab);
}

/// 模态浮窗外框：半透明表面 + 阴影 + 遮罩，背景不可操作。
pub(crate) fn floating_modal<R>(
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    width: f32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> (R, bool) {
    let (inner, dismissed, _) = floating_modal_with_rect(ctx, id, title, width, add_contents);
    (inner, dismissed)
}

fn floating_modal_with_rect<R>(
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    width: f32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> (R, bool, egui::Rect) {
    // 窄窗口下不让弹窗顶到或超出屏幕边缘；实际内容宽度始终由同一份宽度约束，
    // 标题栏、表单和底部按钮因此共用一条右边线。
    let width = width.min((ctx.content_rect().width() - 56.0).max(280.0));
    let frame = egui::Frame::new()
        .fill(theme::floating_surface())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(12))
        .shadow(theme::float_shadow(if theme::current().dark {
            80
        } else {
            40
        }))
        .inner_margin(egui::Margin::same(16));
    let response = egui::Modal::new(id)
        .backdrop_color(if theme::current().dark {
            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 130)
        } else {
            egui::Color32::from_rgba_unmultiplied(24, 24, 24, 96)
        })
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            egui::containers::Sides::new()
                .height(32.0)
                .shrink_left()
                .show(
                    ui,
                    |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(title).heading())
                                .wrap_mode(egui::TextWrapMode::Truncate),
                        );
                    },
                    |ui| {
                        if modal_close_button(ui).clicked() {
                            ui.close();
                        }
                    },
                );
            ui.add_space(4.0);
            // 标题栏与表单之间的分隔线用明确的边框色画出一条 1px 实线，避免浅色
            // 主题里默认 separator 过淡、看不清标题栏边界。
            let (divider, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(divider, 0.0, theme::border_strong());
            ui.add_space(8.0);
            add_contents(ui)
        });
    let dismissed = response.response.should_close()
        || (response.is_top_modal
            && !response.any_popup_open
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)));
    (response.inner, dismissed, response.response.rect)
}

/// 弹窗右上角的轻量关闭按钮：固定贴在标题栏右端，不随表单宽度或滚动条漂移。
fn modal_close_button(ui: &mut egui::Ui) -> egui::Response {
    let response = ui.add(
        egui::Button::image(theme::Icon::X.image_sized(14.0))
            .image_tint_follows_text_color(true)
            .frame_when_inactive(false)
            .min_size(egui::vec2(28.0, 28.0))
            .corner_radius(theme::chrome_radius(6)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "关闭"));
    response.on_hover_text("关闭（Esc）")
}

/// 模态框底部的取消 / 主操作按钮条。
pub(crate) fn modal_buttons_with(
    ui: &mut egui::Ui,
    error: Option<&str>,
    enabled: bool,
    icon: theme::Icon,
    label: &str,
) -> ModalChoice {
    let mut choice = ModalChoice::None;
    if let Some(error) = error {
        ui.add(
            egui::Label::new(egui::RichText::new(error).color(theme::warn()))
                .wrap_mode(egui::TextWrapMode::Wrap),
        );
    }
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary_icon_button_enabled(ui, enabled, icon, label).clicked() {
                choice = ModalChoice::Save;
            }
            if ui.button("取消").clicked() {
                choice = ModalChoice::Cancel;
            }
        });
    });
    choice
}

/// 模态框底部的取消 / 保存按钮条。
pub(crate) fn modal_buttons(ui: &mut egui::Ui, error: Option<&str>) -> ModalChoice {
    modal_buttons_with(ui, error, true, theme::Icon::Save, "保存")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModalChoice {
    None,
    Save,
    Cancel,
}

/// 筛选条里的标签：不允许在词的中间折行。
pub(crate) fn filter_tag(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Extend));
}

/// 节点 / 周任务弹窗内容区的显示高度：正常情况下固定为设计高度，窄窗口才按视口收缩。
/// 高度只由窗口决定，不随文字多少、校验错误或滚动内容变化。
pub(crate) fn modal_body_height(ctx: &egui::Context, desired: f32) -> f32 {
    let available = ctx.input(|input| input.viewport_rect().height());
    desired.min((available - 190.0).max(220.0))
}

/// 定高多行输入框：`desired_rows` 只是最小行数，长文本会让 egui 的 TextEdit 自己长高。
/// 这里把输入框放进固定高度的独立滚动区，内容再长也只在本框内滚动，不推动表单和弹窗。
pub(crate) fn fixed_text_area(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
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
    let horizontal_margin = 8.0;
    let vertical_margin = 4.0;
    let outer_height = inner_height + (vertical_margin + stroke.width) * 2.0;
    // 外框直接按给定矩形绘制并固定宽高；内部滚动内容多少都不能反过来改变外框尺寸。
    // 这比用 Frame 包内容可靠：Frame 的尺寸由内容决定，长文本或滚动条状态会差几像素。
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, outer_height), egui::Sense::hover());
    ui.painter().rect(
        rect,
        visuals.widgets.inactive.corner_radius,
        visuals.text_edit_bg_color(),
        stroke,
        egui::StrokeKind::Inside,
    );
    let content_rect = rect.shrink2(egui::vec2(
        horizontal_margin + stroke.width,
        vertical_margin + stroke.width,
    ));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(content_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(content_rect.intersect(ui.clip_rect()));
    let inner_width = content_rect.width();
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(inner_height)
        .min_scrolled_height(inner_height)
        .auto_shrink([false, false])
        .scroll([false, true])
        .show(&mut child, |ui| {
            ui.add(
                egui::TextEdit::multiline(text)
                    .hint_text(hint.to_owned())
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_width(inner_width)
                    .desired_rows(rows),
            )
        });
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_size_stays_fixed_with_long_edited_content() {
        let ctx = egui::Context::default();
        let mut text = "短文本".to_string();
        let mut widths = Vec::new();
        let mut heights = Vec::new();
        let mut field_heights = Vec::new();
        for frame in 0..12 {
            if frame == 1 {
                // 模拟连续输入后内容骤增：包含超长无空格串与多段中文。
                text = format!(
                    "{}超长内容{}",
                    "A".repeat(1200),
                    "这是一段会触发多行换行的编辑内容。".repeat(30)
                );
            } else if frame == 6 {
                text = "短文本".to_string();
            } else if frame == 7 {
                text = "这是一段会触发多行换行的编辑内容。".repeat(30);
            }
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 900.0),
                )),
                ..Default::default()
            };
            let mut modal_width = 0.0;
            let mut modal_height = 0.0;
            let mut field_height = 0.0;
            let mut output = ctx.run_ui(raw, |ui| {
                let ctx = ui.ctx().clone();
                let (_, _, rect) = floating_modal_with_rect(
                    &ctx,
                    egui::Id::unique("test_modal_width"),
                    "编辑节点",
                    720.0,
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("test_modal_scroll")
                            .auto_shrink([false, false])
                            .scroll([false, true])
                            .max_height(300.0)
                            .min_scrolled_height(300.0)
                            .show(ui, |ui| {
                                let width = ui.available_width();
                                let response = fixed_text_area(
                                    ui,
                                    "test_modal_field",
                                    2,
                                    width,
                                    &mut text,
                                    "",
                                );
                                field_height = response.rect.height();
                            });
                    },
                );
                modal_width = rect.width();
                modal_height = rect.height();
            });
            output.textures_delta.clear();
            widths.push(modal_width);
            heights.push(modal_height);
            field_heights.push(field_height);
        }
        assert!(
            widths[1..]
                .iter()
                .all(|width| (*width - widths[1]).abs() < 0.5),
            "弹窗宽度不应随内容或帧数变化：{widths:?}"
        );
        assert!(
            heights[1..]
                .iter()
                .all(|height| (*height - heights[1]).abs() < 0.5),
            "弹窗高度不应随内容或帧数变化：{heights:?}"
        );
        assert!(
            field_heights[1..]
                .iter()
                .all(|height| (*height - field_heights[1]).abs() < 0.5),
            "多行输入框高度不应随内容变化：{field_heights:?}"
        );
        assert!(
            widths[0] <= 755.0,
            "固定 720 内容宽 + 32 内边距，实际：{widths:?}"
        );
    }
}
