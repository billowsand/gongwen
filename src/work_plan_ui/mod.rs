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
    #[cfg(test)]
    pub(crate) fn debug_open_week_matrix(&mut self, _ms: i64) {
        self.debug_open = Some("matrix");
    }
    #[cfg(test)]
    pub(crate) fn debug_open_week_timeline(&mut self, _ms: i64, code: &str) {
        self.debug_open = Some("timeline");
        self.debug_task_code = code.to_string();
    }
    #[cfg(test)]
    pub(crate) fn debug_open_node_modal(&mut self, _ms: i64) {
        self.debug_open = Some("node_modal");
    }
    #[cfg(test)]
    pub(crate) fn debug_open_week_modal(&mut self, _ms: i64) {
        self.debug_open = Some("week_modal");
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
                "matrix" => {
                    tab.view = WeeklyView::Matrix;
                    tab.week = "2026-11-02".into();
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
            ui.horizontal(|ui| {
                ui.heading(title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::icon_button(ui, theme::Icon::X, "关闭").clicked() {
                        ui.close();
                    }
                });
            });
            ui.add_space(6.0);
            add_contents(ui)
        });
    let dismissed = response.response.should_close()
        || (response.is_top_modal
            && !response.any_popup_open
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)));
    (response.inner, dismissed)
}

/// 模态框底部的取消 / 保存按钮条。
pub(crate) fn modal_buttons(ui: &mut egui::Ui, error: Option<&str>) -> ModalChoice {
    let mut choice = ModalChoice::None;
    if let Some(error) = error {
        ui.colored_label(theme::warn(), error);
    }
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary_icon_button(ui, theme::Icon::Save, "保存").clicked() {
                choice = ModalChoice::Save;
            }
            if ui.button("取消").clicked() {
                choice = ModalChoice::Cancel;
            }
        });
    });
    choice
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
