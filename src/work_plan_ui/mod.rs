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
    DateGranularity, DocKind, RoadmapDoc, RoadmapFilter, Store, WeeklyDoc, WeeklyExportOptions,
    WeeklyFilter,
};
use eframe::egui;
use std::collections::{BTreeSet, HashMap};

/// 周工作台账的只读视图。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeeklyView {
    #[default]
    Week,
    Matrix,
    Timeline,
    Owner,
}

/// 路线图的查看方式。既有的明细网格仍是默认；战略全景、责任矩阵、推进看板
/// 读取同一份文档和筛选条件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoadmapView {
    #[default]
    Grid,
    Gantt,
    Matrix,
    Kanban,
}

impl RoadmapView {
    pub fn label(self) -> &'static str {
        match self {
            Self::Grid => "明细网格",
            Self::Gantt => "战略全景",
            Self::Matrix => "责任矩阵",
            Self::Kanban => "推进看板",
        }
    }
}

/// 战略时间视野：自动随筛选/数据期限，或固定 1 年 / 3 年 / 5 年。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HorizonPreset {
    #[default]
    Auto,
    Year1,
    Year3,
    Year5,
}

impl HorizonPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动期限",
            Self::Year1 => "1 年",
            Self::Year3 => "3 年",
            Self::Year5 => "5 年",
        }
    }
}

/// 时间轴刻度粒度；Auto 按时间跨度自动选择（日刻度为显式档）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimelineGranularity {
    #[default]
    Auto,
    Day,
    Month,
    Quarter,
    HalfYear,
    Year,
}

impl TimelineGranularity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动刻度",
            Self::Day => "日",
            Self::Month => "月",
            Self::Quarter => "季",
            Self::HalfYear => "半年",
            Self::Year => "年",
        }
    }
}

/// 页面需要应用层做的事（导出会话、后台导入）。
#[allow(clippy::enum_variant_names)]
pub enum Action {
    ExportRoadmap {
        doc: Box<RoadmapDoc>,
        filter: RoadmapFilter,
        date_granularity: DateGranularity,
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

#[derive(Clone)]
pub(crate) enum LoadedDoc {
    Roadmap(Box<RoadmapDoc>),
    Weekly(Box<WeeklyDoc>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WeeklyTextField {
    Plan,
    Exec,
    NextPlan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InlineEditState {
    pub task_id: String,
    pub field: WeeklyTextField,
    pub week_start: String,
    pub draft: String,
}

/// 等待确认的删除目标。每次确认前都会按稳定 id 重新核对位置，重载后会重绑下标。
#[derive(Clone, Debug)]
pub(crate) enum DeleteTarget {
    RoadmapCategory {
        index: usize,
    },
    RoadmapTask {
        category: usize,
        task: usize,
    },
    RoadmapNode {
        category: usize,
        task: usize,
        node: usize,
    },
    WeeklyGroup {
        index: usize,
    },
    WeeklyTask {
        index: usize,
    },
}

/// 打开着的模态编辑框草稿。
pub(crate) enum Modal {
    Metadata {
        title: String,
        note: String,
        comment: String,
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
    /// 删除前统一确认；从编辑弹窗进入时 `return_to` 保存原草稿，取消删除后原样恢复。
    ConfirmDelete {
        target: DeleteTarget,
        return_to: Option<Box<Modal>>,
    },
}

impl Modal {
    pub(crate) fn confirm_delete(target: DeleteTarget) -> Self {
        Self::ConfirmDelete {
            target,
            return_to: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LibraryStatusFilter {
    #[default]
    All,
    Active,
    Archived,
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
    /// 责任人页签独立选中项（`owner_identity_key`），None = 全部责任人；不写 `weekly_filter.owner`。
    pub owner_selected: Option<String>,
    pub owner_page: usize,
    /// 路线图当前查看方式，以及各新视图自己的轻量浏览状态。
    pub roadmap_view: RoadmapView,
    pub horizon: HorizonPreset,
    pub granularity: TimelineGranularity,
    /// 节点日期文字显示粒度（年 / 季度 / 月 / 日），四个视图与导出共用。
    pub date_granularity: DateGranularity,
    pub gantt_page: usize,
    /// `(owner_key, 桶起始日 YYYY-MM-DD)`；owner_key 为 `owner_identity_key`。
    pub matrix_cell: Option<(String, String)>,
    // 导出周选择
    pub export_panel: bool,
    pub export_candidates: Vec<String>,
    pub export_selected: BTreeSet<String>,
    // 弹窗
    pub modal: Option<Modal>,
    pub modal_error: Option<String>,
    pub selected_task: Option<String>,
    pub inline_edit: Option<InlineEditState>,
    pub undo_stack: Vec<LoadedDoc>,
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
            owner_selected: None,
            owner_page: 0,
            roadmap_view: RoadmapView::Grid,
            horizon: HorizonPreset::Auto,
            granularity: TimelineGranularity::Auto,
            date_granularity: DateGranularity::Day,
            gantt_page: 0,
            matrix_cell: None,
            export_panel: false,
            export_candidates: Vec::new(),
            export_selected: BTreeSet::new(),
            modal: None,
            modal_error: None,
            selected_task: None,
            inline_edit: None,
            undo_stack: Vec::new(),
        }
    }

    pub fn push_undo(&mut self) {
        const MAX_UNDO: usize = 20;
        if self.undo_stack.len() >= MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.doc.clone());
    }

    pub fn pop_undo(&mut self) -> Option<LoadedDoc> {
        self.undo_stack.pop()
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
    pub library_confirm_scope: String,
    pub library_confirm_delete: Option<i64>,
    pub library_confirm_archive: Option<i64>,
    /// 后台解析完等待确认的 Excel 导入。
    pub import_preview: Option<crate::work_plan::ImportPreview>,
    /// 导入目标：`None` 新建独立副本；`Some(ms_id)` 更新到指定已有计划并追加新版本。
    pub import_target: Option<i64>,
    pub import_title: String,
    pub import_modal_error: Option<String>,
    pub import_busy: bool,
    pub request_import: bool,
    pub request_import_target_ms: Option<i64>,
    pub filter_focus_requested: bool,
    pub library_selected: Option<i64>,
    pub library_rename: Option<(i64, String)>,
    pub library_status_filter: LibraryStatusFilter,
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

    pub fn request_import_into(&mut self, manuscript_id: i64) {
        self.request_import = true;
        self.request_import_target_ms = Some(manuscript_id);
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

#[derive(Clone, Debug)]
enum TargetAnchor {
    Category(String),
    RoadTask(String, String),
    RoadNode(String, String, String),
    WeeklyGroup(String),
    WeekTask(String),
}

fn find_category(doc: &RoadmapDoc, id: &str) -> Option<usize> {
    doc.categories.iter().position(|category| category.id == id)
}

fn target_anchor(doc: &LoadedDoc, target: &DeleteTarget) -> Option<TargetAnchor> {
    match (doc, target) {
        (LoadedDoc::Roadmap(doc), DeleteTarget::RoadmapCategory { index }) => Some(
            TargetAnchor::Category(doc.categories.get(*index)?.id.clone()),
        ),
        (LoadedDoc::Roadmap(doc), DeleteTarget::RoadmapTask { category, task }) => {
            let cat = doc.categories.get(*category)?;
            Some(TargetAnchor::RoadTask(
                cat.id.clone(),
                cat.tasks.get(*task)?.id.clone(),
            ))
        }
        (
            LoadedDoc::Roadmap(doc),
            DeleteTarget::RoadmapNode {
                category,
                task,
                node,
            },
        ) => {
            let cat = doc.categories.get(*category)?;
            let task_ref = cat.tasks.get(*task)?;
            Some(TargetAnchor::RoadNode(
                cat.id.clone(),
                task_ref.id.clone(),
                task_ref.nodes.get(*node)?.id.clone(),
            ))
        }
        (LoadedDoc::Weekly(doc), DeleteTarget::WeeklyGroup { index }) => Some(
            TargetAnchor::WeeklyGroup(doc.groups.get(*index)?.id.clone()),
        ),
        (LoadedDoc::Weekly(doc), DeleteTarget::WeeklyTask { index }) => {
            Some(TargetAnchor::WeekTask(doc.tasks.get(*index)?.id.clone()))
        }
        _ => None,
    }
}

fn target_from_anchor(doc: &LoadedDoc, anchor: &TargetAnchor) -> Option<DeleteTarget> {
    match (doc, anchor) {
        (LoadedDoc::Roadmap(doc), TargetAnchor::Category(id)) => {
            let index = find_category(doc, id)?;
            Some(DeleteTarget::RoadmapCategory { index })
        }
        (LoadedDoc::Roadmap(doc), TargetAnchor::RoadTask(cat_id, task_id)) => {
            let category = find_category(doc, cat_id)?;
            let task = doc.categories[category]
                .tasks
                .iter()
                .position(|task| &task.id == task_id)?;
            Some(DeleteTarget::RoadmapTask { category, task })
        }
        (LoadedDoc::Roadmap(doc), TargetAnchor::RoadNode(cat_id, task_id, node_id)) => {
            let category = find_category(doc, cat_id)?;
            let task = doc.categories[category]
                .tasks
                .iter()
                .position(|task| &task.id == task_id)?;
            let node = doc.categories[category].tasks[task]
                .nodes
                .iter()
                .position(|node| &node.id == node_id)?;
            Some(DeleteTarget::RoadmapNode {
                category,
                task,
                node,
            })
        }
        (LoadedDoc::Weekly(doc), TargetAnchor::WeeklyGroup(id)) => doc
            .groups
            .iter()
            .position(|group| &group.id == id)
            .map(|index| DeleteTarget::WeeklyGroup { index }),
        (LoadedDoc::Weekly(doc), TargetAnchor::WeekTask(id)) => doc
            .tasks
            .iter()
            .position(|task| &task.id == id)
            .map(|index| DeleteTarget::WeeklyTask { index }),
        _ => None,
    }
}

/// 外部同步/导入重载文档后，用稳定 UUID 把弹窗和删除目标重绑到新下标；绝不拿旧下标写新数据。
fn rebind_modal(old_doc: &LoadedDoc, new_doc: &LoadedDoc, modal: Modal) -> Result<Modal, String> {
    match modal {
        Modal::Metadata {
            title,
            note,
            comment,
        } => Ok(Modal::Metadata {
            title,
            note,
            comment,
        }),
        Modal::Versions { list, confirm } => Ok(Modal::Versions { list, confirm }),
        Modal::Category { editing, name } => {
            let Some(index) = editing else {
                return Ok(Modal::Category {
                    editing: None,
                    name,
                });
            };
            let (LoadedDoc::Roadmap(old), LoadedDoc::Roadmap(new)) = (old_doc, new_doc) else {
                return Err("文档类型已变化，请重新打开编辑。".into());
            };
            let anchor = TargetAnchor::Category(
                old.categories
                    .get(index)
                    .ok_or_else(|| "原类别下标已失效。".to_string())?
                    .id
                    .clone(),
            );
            let Some(DeleteTarget::RoadmapCategory { index: new_index }) =
                target_from_anchor(new_doc, &anchor)
            else {
                return Err("正在编辑的类别已被外部更新删除，已关闭弹窗并保留其他数据。".into());
            };
            let _ = (old, new);
            Ok(Modal::Category {
                editing: Some(new_index),
                name,
            })
        }
        Modal::RoadTask {
            category,
            editing,
            code,
            subcategory,
            name,
        } => {
            let (LoadedDoc::Roadmap(old), LoadedDoc::Roadmap(new)) = (old_doc, new_doc) else {
                return Err("文档类型已变化，请重新打开编辑。".into());
            };
            let cat_id = old
                .categories
                .get(category)
                .ok_or_else(|| "原所属类别已不存在。".to_string())?
                .id
                .clone();
            let Some(new_category) = find_category(new, &cat_id) else {
                return Err("所属类别已被外部更新删除，已关闭弹窗。".into());
            };
            let new_editing = match editing {
                Some(task_index) => {
                    let task_id = &old.categories[category]
                        .tasks
                        .get(task_index)
                        .ok_or_else(|| "原重点任务下标已失效。".to_string())?
                        .id;
                    let Some(found) = new.categories[new_category]
                        .tasks
                        .iter()
                        .position(|task| &task.id == task_id)
                    else {
                        return Err("正在编辑的重点任务已被外部更新删除，已关闭弹窗。".into());
                    };
                    Some(found)
                }
                None => None,
            };
            Ok(Modal::RoadTask {
                category: new_category,
                editing: new_editing,
                code,
                subcategory,
                name,
            })
        }
        Modal::Node {
            category,
            task,
            editing,
            node,
        } => {
            let (LoadedDoc::Roadmap(old), LoadedDoc::Roadmap(new)) = (old_doc, new_doc) else {
                return Err("文档类型已变化，请重新打开编辑。".into());
            };
            let cat_id = old
                .categories
                .get(category)
                .ok_or_else(|| "原所属类别已不存在。".to_string())?
                .id
                .clone();
            let Some(new_category) = find_category(new, &cat_id) else {
                return Err("节点所属类别已被外部更新删除，已关闭弹窗。".into());
            };
            let old_task = old.categories[category]
                .tasks
                .get(task)
                .ok_or_else(|| "原所属重点任务已不存在。".to_string())?;
            let Some(new_task) = new.categories[new_category]
                .tasks
                .iter()
                .position(|item| item.id == old_task.id)
            else {
                return Err("节点所属重点任务已被外部更新删除，已关闭弹窗。".into());
            };
            let new_editing = match editing {
                Some(node_index) => {
                    let node_id = &old_task
                        .nodes
                        .get(node_index)
                        .ok_or_else(|| "原节点下标已失效。".to_string())?
                        .id;
                    let Some(found) = new.categories[new_category].tasks[new_task]
                        .nodes
                        .iter()
                        .position(|item| &item.id == node_id)
                    else {
                        return Err("正在编辑的节点已被外部更新删除，已关闭弹窗。".into());
                    };
                    Some(found)
                }
                None => None,
            };
            Ok(Modal::Node {
                category: new_category,
                task: new_task,
                editing: new_editing,
                node,
            })
        }
        Modal::WeeklyGroup { editing, name } => {
            let Some(index) = editing else {
                return Ok(Modal::WeeklyGroup {
                    editing: None,
                    name,
                });
            };
            let (LoadedDoc::Weekly(old), LoadedDoc::Weekly(new)) = (old_doc, new_doc) else {
                return Err("文档类型已变化，请重新打开编辑。".into());
            };
            let id = &old
                .groups
                .get(index)
                .ok_or_else(|| "原组别下标已失效。".to_string())?
                .id;
            let Some(new_index) = new.groups.iter().position(|group| &group.id == id) else {
                return Err("正在编辑的组别已被外部更新删除，已关闭弹窗。".into());
            };
            Ok(Modal::WeeklyGroup {
                editing: Some(new_index),
                name,
            })
        }
        Modal::WeekTask {
            editing,
            task,
            week,
            plan,
            exec,
            next_plan,
            status,
        } => {
            let new_editing = match editing {
                Some(_) => {
                    let LoadedDoc::Weekly(new) = new_doc else {
                        return Err("文档类型已变化，请重新打开编辑。".into());
                    };
                    let Some(found) = new.tasks.iter().position(|item| item.id == task.id) else {
                        return Err("正在编辑的周任务已被外部更新删除，已关闭弹窗。".into());
                    };
                    Some(found)
                }
                None => None,
            };
            Ok(Modal::WeekTask {
                editing: new_editing,
                task,
                week,
                plan,
                exec,
                next_plan,
                status,
            })
        }
        Modal::ConfirmDelete { target, return_to } => {
            let anchor = target_anchor(old_doc, &target)
                .ok_or_else(|| "待删除目标的下标已失效，已取消删除。".to_string())?;
            let Some(target) = target_from_anchor(new_doc, &anchor) else {
                return Err("待删除的内容已被外部更新删除，已关闭确认框。".into());
            };
            let return_to = return_to
                .and_then(|boxed| rebind_modal(old_doc, new_doc, *boxed).ok().map(Box::new));
            Ok(Modal::ConfirmDelete { target, return_to })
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
        let next_doc = match plan {
            crate::work_plan::PlanDoc::Roadmap(doc) => {
                self.kind = DocKind::Roadmap;
                LoadedDoc::Roadmap(Box::new(doc))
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
                LoadedDoc::Weekly(Box::new(doc))
            }
        };
        if let Some(modal) = self.modal.take() {
            match rebind_modal(&self.doc, &next_doc, modal) {
                Ok(modal) => self.modal = Some(modal),
                Err(message) => {
                    self.modal = None;
                    self.modal_error = None;
                    self.error = Some(message);
                }
            }
        }
        self.doc = next_doc;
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
                "road_empty_task" => {
                    if let LoadedDoc::Roadmap(doc) = &mut tab.doc
                        && let Some(category) = doc.categories.first_mut()
                    {
                        category.tasks.push(crate::work_plan::RoadTask {
                            id: uuid::Uuid::new_v4().to_string(),
                            code: "1-9".into(),
                            subcategory: "课程".into(),
                            name: "刚建立的空白重点任务".into(),
                            nodes: Vec::new(),
                        });
                    }
                }
                "week_group_manage_modal" => {
                    // 样张专用的内存空组，用来看“新增组别名”与空组的删除入口；不写数据库。
                    if let LoadedDoc::Weekly(doc) = &mut tab.doc {
                        doc.groups.push(crate::work_plan::WeekGroup {
                            id: uuid::Uuid::new_v4().to_string(),
                            name: "专项工作".into(),
                        });
                        tab.modal = Some(Modal::WeeklyGroup {
                            editing: None,
                            name: String::new(),
                        });
                    }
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
                "owner" | "owner_focus" => {
                    tab.view = WeeklyView::Owner;
                    tab.week = "2026-11-02".into();
                    tab.owner_page = 0;
                    tab.owner_selected = if scene == "owner_focus" {
                        if let LoadedDoc::Weekly(doc) = &tab.doc {
                            doc.tasks
                                .iter()
                                .flat_map(crate::work_plan::week_task_owner_names)
                                .find(|name| crate::work_plan::owner_short_name(name) == "周明")
                                .map(|name| crate::work_plan::owner_identity_key(&name))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                }
                "road_gantt" => {
                    tab.roadmap_view = RoadmapView::Gantt;
                    tab.gantt_page = 0;
                }
                "road_gantt_1y" | "road_gantt_3y" | "road_gantt_5y" | "road_gantt_5y_months" => {
                    tab.roadmap_view = RoadmapView::Gantt;
                    tab.horizon = match scene {
                        "road_gantt_1y" => HorizonPreset::Year1,
                        "road_gantt_3y" => HorizonPreset::Year3,
                        _ => HorizonPreset::Year5,
                    };
                    tab.granularity = if scene == "road_gantt_5y_months" {
                        TimelineGranularity::Month
                    } else {
                        TimelineGranularity::Auto
                    };
                    tab.gantt_page = 0;
                }
                "road_matrix_1y" | "road_matrix_5y" => {
                    tab.roadmap_view = RoadmapView::Matrix;
                    tab.horizon = if scene == "road_matrix_1y" {
                        HorizonPreset::Year1
                    } else {
                        HorizonPreset::Year5
                    };
                    tab.granularity = TimelineGranularity::Auto;
                    tab.matrix_cell = None;
                }
                "modal_long_error" => {
                    if let LoadedDoc::Roadmap(doc) = &tab.doc
                        && let Some((ci, ti, node)) =
                            doc.categories.iter().enumerate().find_map(|(ci, c)| {
                                c.tasks.iter().enumerate().find_map(|(ti, task)| {
                                    task.nodes.first().map(|n| (ci, ti, n.clone()))
                                })
                            })
                    {
                        tab.modal = Some(Modal::Node {
                            category: ci,
                            task: ti,
                            editing: Some(0),
                            node,
                        });
                        tab.modal_error = Some(
                            "第 1 行：节点任务名称或责任单位信息与计划要求不符，请核对完整表述后再提交。\n第 2 行：时间节点格式需要调整（可填写 2026-06-15 或 2026年6月15日），起止日期范围不能倒置。\n第 3 行：即使后台写库失败，当前弹窗草稿也会保留，底部按钮位置与弹窗总高保持不变。"
                                .to_string(),
                        );
                    }
                }
                "week_modal_long_error" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc
                        && let Some(task) = doc.tasks.first()
                    {
                        let week = tab.week.clone();
                        tab.modal = Some(Modal::WeekTask {
                            editing: Some(0),
                            task: task.clone(),
                            week: week.clone(),
                            plan: String::new(),
                            exec: String::new(),
                            next_plan: String::new(),
                            status: crate::work_plan::WeekStatus::None,
                        });
                        tab.modal_error = Some(
                            "第 1 行：周任务名称不能为空，负责人请逐个核对；多人可以使用顿号分隔。\n第 2 行：本周计划与执行情况说明较长时会自动换行，但错误提示槽高度固定，不会把取消与保存按钮推出窗口。"
                                .to_string(),
                        );
                    }
                }
                "road_matrix" => {
                    tab.roadmap_view = RoadmapView::Matrix;
                    tab.matrix_cell = None;
                }
                "road_date_year" => {
                    tab.date_granularity = crate::work_plan::DateGranularity::Year;
                }
                "road_date_quarter" => {
                    tab.date_granularity = crate::work_plan::DateGranularity::Quarter;
                }
                "road_date_month" => {
                    tab.date_granularity = crate::work_plan::DateGranularity::Month;
                }
                "road_date_day_wrap" => {
                    tab.date_granularity = crate::work_plan::DateGranularity::Day;
                    tab.wrap_text = true;
                }
                "road_kanban_date_quarter" => {
                    tab.roadmap_view = RoadmapView::Kanban;
                    tab.date_granularity = crate::work_plan::DateGranularity::Quarter;
                }
                "road_gantt_day" => {
                    tab.roadmap_view = RoadmapView::Gantt;
                    tab.horizon = HorizonPreset::Auto;
                    tab.granularity = TimelineGranularity::Day;
                    tab.date_granularity = crate::work_plan::DateGranularity::Day;
                    tab.filter.due_from = "2026-06-01".into();
                    tab.filter.due_to = "2026-06-30".into();
                }
                "road_matrix_day" => {
                    tab.roadmap_view = RoadmapView::Matrix;
                    tab.horizon = HorizonPreset::Auto;
                    tab.granularity = TimelineGranularity::Day;
                    tab.date_granularity = crate::work_plan::DateGranularity::Day;
                    tab.filter.due_from = "2026-06-01".into();
                    tab.filter.due_to = "2026-06-30".into();
                    tab.matrix_cell = None;
                }
                "node_modal_due_month_hint" | "node_modal_due_bad" => {
                    if let LoadedDoc::Roadmap(doc) = &tab.doc {
                        for (ci, category) in doc.categories.iter().enumerate() {
                            if let Some((ti, task)) = category
                                .tasks
                                .iter()
                                .enumerate()
                                .find(|(_, task)| !task.nodes.is_empty())
                            {
                                let mut node = task.nodes[0].clone();
                                node.due_date = if scene == "node_modal_due_month_hint" {
                                    "2026-06".into()
                                } else {
                                    "2026-02-30".into()
                                };
                                tab.modal = Some(Modal::Node {
                                    category: ci,
                                    task: ti,
                                    editing: Some(0),
                                    node,
                                });
                                break;
                            }
                        }
                    }
                }
                "road_kanban" => {
                    tab.roadmap_view = RoadmapView::Kanban;
                }
                "road_kanban_expanded" => {
                    tab.roadmap_view = RoadmapView::Kanban;
                }
                "week_inline_edit" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc {
                        let week_now = tab.week.clone();
                        let task = doc.tasks.iter().filter(|t| !t.archived).max_by_key(|t| {
                            doc.entry(&t.id, &week_now)
                                .map(|e| e.exec.chars().count() + e.plan.chars().count())
                                .unwrap_or(0)
                        });
                        if let Some(task) = task {
                            tab.selected_task = Some(task.id.clone());
                            let edit = weekly::make_inline_edit(
                                doc,
                                &task.id,
                                WeeklyTextField::Exec,
                                &week_now,
                            );
                            weekly::request_inline_focus(ui.ctx(), &task.id, WeeklyTextField::Exec);
                            tab.inline_edit = Some(edit);
                        }
                    }
                }
                "road_node_delete_modal" => {
                    if let LoadedDoc::Roadmap(doc) = &tab.doc {
                        for (ci, category) in doc.categories.iter().enumerate() {
                            if let Some((ti, _task)) = category
                                .tasks
                                .iter()
                                .enumerate()
                                .find(|(_, task)| !task.nodes.is_empty())
                            {
                                tab.modal =
                                    Some(Modal::confirm_delete(DeleteTarget::RoadmapNode {
                                        category: ci,
                                        task: ti,
                                        node: 0,
                                    }));
                                break;
                            }
                        }
                    }
                }
                "road_node_new_modal" | "road_node_copy_modal" => {
                    let copying = scene == "road_node_copy_modal";
                    if let LoadedDoc::Roadmap(doc) = &tab.doc {
                        for (ci, category) in doc.categories.iter().enumerate() {
                            if let Some((ti, task)) = category
                                .tasks
                                .iter()
                                .enumerate()
                                .find(|(_, task)| !task.nodes.is_empty())
                            {
                                let node = if copying {
                                    roadmap::copied_node(&task.nodes[0])
                                } else {
                                    roadmap::blank_node()
                                };
                                tab.modal = Some(Modal::Node {
                                    category: ci,
                                    task: ti,
                                    editing: None,
                                    node,
                                });
                                break;
                            }
                        }
                    }
                }
                "week_modal" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc {
                        let week = tab.week.clone();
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
                "week_copy_modal" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc {
                        let week = tab.week.clone();
                        if let Some(task) = doc.tasks.first() {
                            let entry = doc.entry(&task.id, &week).cloned().unwrap_or_default();
                            let next_week = crate::work_plan::week::format_date(
                                crate::work_plan::week::add_days(
                                    crate::work_plan::week::parse_date(&week).unwrap_or_else(
                                        || {
                                            crate::work_plan::week::parse_date("2000-01-03")
                                                .expect("常量")
                                        },
                                    ),
                                    7,
                                ),
                            );
                            let next_plan = doc
                                .entry(&task.id, &next_week)
                                .map(|entry| entry.plan.clone())
                                .unwrap_or_default();
                            tab.modal = Some(weekly::duplicate_task_modal(
                                doc, task, &week, &entry, &next_plan,
                            ));
                        }
                    }
                }
                "week_delete_modal" => {
                    if let LoadedDoc::Weekly(doc) = &tab.doc
                        && !doc.tasks.is_empty()
                    {
                        tab.modal =
                            Some(Modal::confirm_delete(DeleteTarget::WeeklyTask { index: 0 }));
                    }
                }
                "road_meta_modal" => {
                    if let LoadedDoc::Roadmap(doc) = &tab.doc {
                        tab.modal = Some(Modal::Metadata {
                            title: doc.title.clone(),
                            note: doc.note.clone(),
                            comment: String::new(),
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
                            comment: String::new(),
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
                        let default_weeks = weekly::matrix_window_weeks(&tab.week);
                        tab.export_selected = candidates
                            .iter()
                            .filter(|week| default_weeks.contains(week))
                            .cloned()
                            .collect();
                        tab.export_panel = true;
                    }
                }
                "versions_modal" => {
                    tab.modal = Some(Modal::Versions {
                        list: Vec::new(),
                        confirm: None,
                    });
                }
                _ => state.debug_open = Some(scene),
            }
        }
        state.tabs.insert(manuscript_id, tab);
    }
    let mut tab = state.tabs.remove(&manuscript_id).expect("刚插入");
    if let Some(error) = tab.error.clone() {
        ui.horizontal(|ui| {
            ui.colored_label(theme::warn(), error);
            if ui.small_button("知道了").clicked() {
                tab.error = None;
            }
        });
    }
    if tab.modal.is_none() {
        let typing = ui.ctx().egui_wants_keyboard_input();
        let (undo, find) = ui.ctx().input_mut(|input| {
            (
                if typing {
                    false
                } else {
                    input.consume_key(egui::Modifiers::CTRL, egui::Key::Z)
                },
                input.consume_key(egui::Modifiers::CTRL, egui::Key::F),
            )
        });
        if find {
            state.filter_focus_requested = true;
        }
        if undo && tab.inline_edit.is_none() {
            match apply_plan_undo(&mut tab, store) {
                Ok(true) => state.ok("已撤销上一操作"),
                Ok(false) => {}
                Err(error) => tab.error = Some(error),
            }
        }
    }
    ui.scope(|ui| {
        apply_plan_input_visuals(ui);
        match tab.doc {
            LoadedDoc::Roadmap(_) => roadmap::show(ui, store, &mut tab, state),
            LoadedDoc::Weekly(_) => weekly::show(ui, store, &mut tab, state),
        }
    });
    grid::flush_cell_hover(ui.ctx());
    state.tabs.insert(manuscript_id, tab);
}

pub(crate) fn apply_plan_undo(tab: &mut PlanTab, store: &mut Store) -> Result<bool, String> {
    let Some(mut prev) = tab.pop_undo() else {
        return Ok(false);
    };
    let current_rev = match &tab.doc {
        LoadedDoc::Roadmap(doc) => doc.revision,
        LoadedDoc::Weekly(doc) => doc.revision,
    };
    match &mut prev {
        LoadedDoc::Roadmap(doc) => doc.revision = current_rev,
        LoadedDoc::Weekly(doc) => doc.revision = current_rev,
    }
    let backup = prev.clone();
    let saved = match prev {
        LoadedDoc::Roadmap(mut doc) => store
            .save_roadmap_with_comment(&mut doc, "撤销上一操作")
            .map(|_| ()),
        LoadedDoc::Weekly(mut doc) => store
            .save_weekly_with_comment(&mut doc, "撤销上一操作")
            .map(|_| ()),
    };
    match saved {
        Ok(()) => match tab.reload(store) {
            Ok(()) => Ok(true),
            Err(error) => Err(format!("撤销后刷新失败：{error:#}")),
        },
        Err(error) => {
            tab.undo_stack.push(backup);
            Err(format!("撤销失败：{error:#}"))
        }
    }
}

pub(crate) fn apply_plan_input_visuals(ui: &mut egui::Ui) {
    ui.visuals_mut().text_edit_bg_color = Some(theme::surface_sunk());
    ui.visuals_mut().extreme_bg_color = theme::surface_sunk();
    ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, theme::border_strong());
    ui.spacing_mut().scroll = plan_scroll_style();
}

fn plan_scroll_style() -> egui::style::ScrollStyle {
    let mut style = egui::style::ScrollStyle {
        floating: true,
        bar_width: 9.0,
        floating_width: 5.0,
        floating_allocated_width: 4.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 0.40,
        active_handle_opacity: 0.65,
        interact_handle_opacity: 0.85,
        ..egui::style::ScrollStyle::solid()
    };
    style.fade.strength = 0.0;
    style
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

fn modal_active_time_id() -> egui::Id {
    egui::Id::unique("work_plan_active_modal_guard")
}

fn modal_ctrl_save_id() -> egui::Id {
    egui::Id::unique("work_plan_modal_ctrl_save")
}

/// 只拦截「刚打开弹窗、且第二击落点仍在打开它的原始点击点附近」的鼠标双击第二击。
/// 键盘快捷键、点在其它控件上的立即点击都不受影响。
fn modal_click_guarded(ui: &egui::Ui) -> bool {
    ui.ctx()
        .data(|data| data.get_temp::<(f64, Option<egui::Pos2>)>(modal_active_time_id()))
        .is_some_and(|(opened_at, origin)| {
            let now = ui.input(|input| input.time);
            if now - opened_at > 0.5 {
                return false;
            }
            let Some(origin) = origin else {
                return false;
            };
            ui.input(|input| input.pointer.interact_pos())
                .is_some_and(|pos| pos.distance(origin) <= 18.0)
        })
}

fn modal_paint_divider(ui: &mut egui::Ui) {
    let (divider, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(divider, 0.0, theme::border_strong());
}

fn modal_error_slot(ui: &mut egui::Ui, error: Option<&str>) {
    let expand_id = egui::Id::unique("work_plan_modal_error_expanded");
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 40.0), egui::Sense::click());
    if let Some(error) = error.filter(|text| !text.trim().is_empty()) {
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
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(rect.left() + 23.0, rect.top() + 3.0),
                    egui::pos2(rect.right() - 6.0, rect.bottom() - 3.0),
                ))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(child.max_rect());
        child.add(
            egui::Label::new(
                egui::RichText::new(error)
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text()),
            )
            .wrap_mode(egui::TextWrapMode::Wrap),
        );
        let mut expanded = ui
            .ctx()
            .data(|data| data.get_temp::<bool>(expand_id).unwrap_or(false));
        if response.clicked() {
            expanded = !expanded;
        }
        response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("点击展开完整错误详情并复制");
        if expanded {
            egui::Area::new(egui::Id::unique("work_plan_modal_error_detail_area"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::LEFT_BOTTOM, [rect.left(), rect.top() - 6.0])
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        let max_w = (width - 24.0).max(260.0);
                        ui.set_max_width(max_w);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("错误详情（可选中复制）")
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text()),
                            );
                            if ui.small_button("复制").clicked() {
                                ui.ctx().copy_text(error.to_owned());
                            }
                            if ui.small_button("关闭").clicked() {
                                expanded = false;
                            }
                        });
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(error)
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text()),
                            )
                            .wrap_mode(egui::TextWrapMode::Wrap),
                        );
                    });
                });
        }
        ui.ctx()
            .data_mut(|data| data.insert_temp(expand_id, expanded));
    } else {
        ui.ctx().data_mut(|data| data.insert_temp(expand_id, false));
    }
}

fn modal_footer_separator(ui: &mut egui::Ui) {
    ui.add_space(4.0);
    modal_paint_divider(ui);
    ui.add_space(6.0);
}

pub(crate) fn floating_modal_with_rect<R>(
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    width: f32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> (R, bool, egui::Rect) {
    // Frame 内边距 32 + 左右描边 2 共 34px；按外框宽预留左右各 16px 安全边距。
    const FRAME_OUTER_EXTRA: f32 = 34.0;
    let outer_width =
        (width + FRAME_OUTER_EXTRA).min((ctx.content_rect().width() - 32.0).max(220.0));
    let content_width = (outer_width - FRAME_OUTER_EXTRA).max(160.0);
    let stroke_color = if theme::square_chrome() {
        theme::border_strong()
    } else {
        theme::border()
    };
    let frame = egui::Frame::new()
        .fill(theme::floating_surface())
        .stroke(egui::Stroke::new(1.0, stroke_color))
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
            let opened_key = id.with("work_plan_opened_at");
            let now = ui.input(|input| input.time);
            let pass_nr = ui.ctx().cumulative_pass_nr();
            let origin_now = ui.input(|input| input.pointer.interact_pos());
            let (_, opened_at, origin) = ui.ctx().data_mut(|data| {
                let saved = data.get_temp::<(u64, f64, Option<egui::Pos2>)>(opened_key);
                // 只有上一帧也在显示的同 ID 弹窗才是同一个打开会话；通过 handler 返回 None 关闭的
                // 弹窗不会执行 Modal::ui.close()，若不复核帧号会把旧会话时间/坐标带到下次打开。
                let next = match saved {
                    Some((last_pass, opened_at, origin))
                        if last_pass + 1 == pass_nr || last_pass == pass_nr =>
                    {
                        (pass_nr, opened_at, origin)
                    }
                    _ => (pass_nr, now, origin_now),
                };
                data.insert_temp(opened_key, next);
                next
            });
            ui.ctx().data_mut(|data| {
                data.insert_temp(modal_active_time_id(), (opened_at, origin));
                data.insert_temp(modal_ctrl_save_id(), false);
            });
            ui.set_width(content_width);
            ui.set_min_width(content_width);
            egui::containers::Sides::new()
                .height(32.0)
                .shrink_left()
                .show(
                    ui,
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(title)
                                    .font(grid::font_title(19.0))
                                    .color(theme::text()),
                            )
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
            modal_paint_divider(ui);
            ui.add_space(8.0);
            let ctrl_save =
                ui.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::Enter));
            if ctrl_save {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(modal_ctrl_save_id(), true));
            }
            ui.scope(|ui| {
                apply_plan_input_visuals(ui);
                add_contents(ui)
            })
        });
    let dismissed = response.response.should_close()
        || (response.is_top_modal
            && !response.any_popup_open
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)));
    (response.inner.inner, dismissed, response.response.rect)
}

/// 弹窗右上角的轻量关闭按钮：固定贴在标题栏右端，不随表单宽度或滚动条漂移。
fn modal_close_button(ui: &mut egui::Ui) -> egui::Response {
    let ready = !modal_click_guarded(ui);
    let response = ui.add_enabled(
        ready,
        egui::Button::image(theme::Icon::X.image_sized(14.0))
            .image_tint_follows_text_color(true)
            .frame_when_inactive(false)
            .min_size(egui::vec2(28.0, 28.0))
            .corner_radius(theme::chrome_radius(6)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "关闭"));
    response.on_hover_text("关闭（Esc）")
}

/// 模态框底部固定高度的错误槽 + 取消 / 主操作按钮条；有无错误或错误多长都不改变弹窗总高。
pub(crate) fn modal_buttons_with(
    ui: &mut egui::Ui,
    error: Option<&str>,
    enabled: bool,
    icon: theme::Icon,
    label: &str,
) -> ModalChoice {
    let mut choice = ModalChoice::None;
    modal_error_slot(ui, error);
    modal_footer_separator(ui);
    let ready = !modal_click_guarded(ui);
    let ctrl_save = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(modal_ctrl_save_id()).unwrap_or(false));
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary_icon_button_enabled(ui, enabled && ready, icon, label)
                .on_hover_text(format!("{label}（Ctrl+Enter）"))
                .clicked()
                || (enabled && ctrl_save)
            {
                choice = ModalChoice::Save;
            }
            if ui.add_enabled(ready, egui::Button::new("取消")).clicked() {
                choice = ModalChoice::Cancel;
            }
        });
    });
    choice
}

/// 编辑弹窗底部固定条：左侧删除入口（可选）、右下取消与主保存按钮，全部始终在视口内可点，
/// 不需要先滚到长表单底部找删除按钮；错误槽同样固定高度。
pub(crate) fn modal_edit_buttons(
    ui: &mut egui::Ui,
    error: Option<&str>,
    delete_label: Option<&str>,
    save_enabled: bool,
    delete_enabled: bool,
) -> ModalChoice {
    let mut choice = ModalChoice::None;
    modal_error_slot(ui, error);
    modal_footer_separator(ui);
    let ready = !modal_click_guarded(ui);
    let ctrl_save = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(modal_ctrl_save_id()).unwrap_or(false));
    ui.horizontal(|ui| {
        if let Some(label) = delete_label
            && ui
                .add_enabled(
                    delete_enabled && ready,
                    theme::warning_icon_button(theme::Icon::Trash, label),
                )
                .clicked()
        {
            choice = ModalChoice::Delete;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary_icon_button_enabled(
                ui,
                save_enabled && ready,
                theme::Icon::Save,
                "保存",
            )
            .on_hover_text("保存（Ctrl+Enter）")
            .clicked()
                || (save_enabled && ctrl_save)
            {
                choice = ModalChoice::Save;
            }
            if ui.add_enabled(ready, egui::Button::new("取消")).clicked() {
                choice = ModalChoice::Cancel;
            }
        });
    });
    choice
}

/// 删除确认弹窗底部的取消 / 删除按钮条。删除使用警示色，避免和普通保存按钮混淆；
/// `enabled` 为 false 时（例如组别里还有任务）禁用确认，只留取消。
pub(crate) fn modal_delete_buttons(
    ui: &mut egui::Ui,
    error: Option<&str>,
    enabled: bool,
) -> ModalChoice {
    let mut choice = ModalChoice::None;
    modal_error_slot(ui, error);
    modal_footer_separator(ui);
    let ready = !modal_click_guarded(ui);
    let ctrl_save = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(modal_ctrl_save_id()).unwrap_or(false));
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(
                    enabled && ready,
                    theme::warning_icon_button(theme::Icon::Trash, "确认删除"),
                )
                .clicked()
                || (enabled && ctrl_save)
            {
                choice = ModalChoice::Save;
            }
            if ui.add_enabled(ready, egui::Button::new("取消")).clicked() {
                choice = ModalChoice::Cancel;
            }
        });
    });
    choice
}

/// 只读详情 / 版本弹窗的固定底部「关闭」按钮；返回是否点击关闭。
pub(crate) fn modal_close_only_buttons(ui: &mut egui::Ui) -> bool {
    modal_footer_separator(ui);
    let ready = !modal_click_guarded(ui);
    let mut close = false;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled(ready, egui::Button::new("关闭")).clicked() {
                close = true;
            }
        });
    });
    close
}

/// 模态框底部的取消 / 保存按钮条。
pub(crate) fn modal_buttons(ui: &mut egui::Ui, error: Option<&str>) -> ModalChoice {
    modal_buttons_with(ui, error, true, theme::Icon::Save, "保存")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModalChoice {
    None,
    Save,
    Delete,
    Cancel,
}

/// 紧凑工具栏统一行高：分段器、按钮、输入框与下拉框都收在这一档高度内。
pub(crate) const TOOL_H: f32 = 28.0;

/// 筛选条里的标签：不允许在词的中间折行。
pub(crate) fn filter_tag(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
        )
        .wrap_mode(egui::TextWrapMode::Extend),
    );
}

/// 紧凑分段选项：13px 字号，颜色沿用高对比口径（选中 `text`、未选 `text_soft`）。
pub(crate) fn compact_selected_label(
    ui: &mut egui::Ui,
    selected: bool,
    label: &str,
) -> egui::Response {
    ui.selectable_label(
        selected,
        egui::RichText::new(label).size(13.0).color(if selected {
            theme::text()
        } else {
            theme::text_soft()
        }),
    )
}

/// 紧凑分段选择器：外框与内边距收薄，整组高度控制在 28px 行带内，且始终保持 LTR 顺序。
pub(crate) fn compact_segmented<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let frame = egui::Frame::new()
        .fill(theme::surface_sunk())
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(7))
        .inner_margin(egui::Margin::same(2));
    let bg_idx = ui.painter().add(egui::Shape::Noop);
    let margin_size = frame
        .widget_rect(egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::ZERO))
        .size();
    let avail = ui.available_rect_before_wrap();
    let outer_h = (TOOL_H - margin_size.y).max(18.0);
    let inner_min = egui::pos2(
        avail.left() + margin_size.x * 0.5,
        avail.top() + margin_size.y * 0.5,
    );
    let inner_max = egui::vec2((avail.width() - margin_size.x).max(420.0), outer_h);
    let mut child_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(inner_min, inner_max))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child_ui.set_clip_rect(ui.clip_rect());
    child_ui.spacing_mut().item_spacing = egui::vec2(1.0, 0.0);
    child_ui.spacing_mut().interact_size.y = outer_h;
    child_ui.spacing_mut().button_padding = egui::vec2(7.0, 1.0);
    let ret = add_contents(&mut child_ui);
    let mut content_rect = child_ui.min_rect();
    // 在 28px 行带内严格垂直居中，避免与相邻分段器/按钮出现 1–2px 高差。
    let raw_h = frame.widget_rect(content_rect).height();
    let target_top = avail.top() + (TOOL_H - raw_h).max(0.0) * 0.5;
    content_rect = content_rect.translate(egui::vec2(0.0, target_top - content_rect.top()));
    let widget_rect = frame.widget_rect(content_rect);
    ui.advance_cursor_after_rect(widget_rect);
    ui.painter().set(bg_idx, frame.paint(content_rect));
    ret
}

/// 预估一组 `compact_segmented` 标签所需的总像素宽度（含内边距、间距、描边与少量余量）。
pub(crate) fn seg_labels_width(ui: &egui::Ui, labels: &[&str]) -> f32 {
    let font = egui::FontId::proportional(13.0);
    let mut w = 8.0;
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            w += 1.0;
        }
        let galley = ui
            .painter()
            .layout_no_wrap((*label).to_string(), font.clone(), theme::text());
        w += galley.size().x + 15.0;
    }
    w + 4.0
}

/// 工具栏操作按钮：主操作（新建任务/新建）用淡强调底突出，次操作用无底幽灵按钮减少“按钮墙”噪音。
pub(crate) fn tool_action_button(
    ui: &mut egui::Ui,
    icon: theme::Icon,
    label: &str,
    primary: bool,
) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = egui::vec2(7.0, 3.0);
        let text = egui::RichText::new(label)
            .size(13.0)
            .color(theme::text())
            .strong();
        let btn = egui::Button::image_and_text(icon.image_sized(14.0), text)
            .image_tint_follows_text_color(true)
            .corner_radius(theme::chrome_radius(6))
            .min_size(egui::vec2(0.0, 26.0));
        if primary {
            ui.add(
                btn.fill(theme::accent_soft())
                    .stroke(egui::Stroke::new(1.0, theme::border())),
            )
        } else {
            ui.add(btn.frame_when_inactive(false))
        }
    })
    .inner
}

/// 工具栏紧凑纯图标按钮：26×26 外框，独立悬停提示（只挂一条 tooltip）。
pub(crate) fn tool_icon_button(
    ui: &mut egui::Ui,
    icon: theme::Icon,
    label: &str,
    tip: impl Into<String>,
) -> egui::Response {
    let tip = tip.into();
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(4.0, 2.0);
            ui.add(
                egui::Button::image(icon.image_sized(14.0))
                    .image_tint_follows_text_color(true)
                    .min_size(egui::vec2(26.0, 26.0))
                    .corner_radius(theme::chrome_radius(6)),
            )
        })
        .inner;
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    response.on_hover_text(tip)
}

/// 工具栏紧凑单行输入框：提示词直接作 hint（不再外挂文字标签占宽），13px 字号。
pub(crate) fn tool_field(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    width: f32,
    tip: Option<&str>,
) -> egui::Response {
    let resp = ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(
                egui::RichText::new(hint)
                    .size(13.0)
                    .color(theme::text_soft()),
            )
            .font(egui::FontId::proportional(13.0))
            .desired_width(width)
            .margin(egui::Margin::symmetric(7, 3)),
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, ui.is_enabled(), hint)
    });
    match tip {
        Some(tip) => resp.on_hover_text(tip),
        None => resp,
    }
}

/// 工具栏内小组之间的竖向细分隔线（1px 细线，不是通栏粗分隔条）。
pub(crate) fn tool_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(7.0, 20.0), egui::Sense::hover());
    ui.painter().vline(
        rect.center().x,
        egui::Rangef::new(rect.top() + 2.0, rect.bottom() - 2.0),
        egui::Stroke::new(1.0, theme::border()),
    );
}

/// 计算固定高度左右分栏的三块矩形 `(整栏, 左槽, 右槽)`；宽度不足时返回 `None`。
pub(crate) fn split_band_rects(
    ui: &egui::Ui,
    left_min_w: f32,
    right_w: f32,
    height: f32,
) -> Option<(egui::Rect, egui::Rect, egui::Rect)> {
    let avail_w = ui.available_width();
    if avail_w < left_min_w + right_w + 10.0 {
        return None;
    }
    let origin = ui.available_rect_before_wrap().min;
    let band_rect = egui::Rect::from_min_size(origin, egui::vec2(avail_w, height));
    let left_w = (avail_w - right_w - 10.0).max(left_min_w);
    let left_rect = egui::Rect::from_min_max(
        band_rect.min,
        egui::pos2(band_rect.left() + left_w, band_rect.bottom()),
    );
    let right_rect = egui::Rect::from_min_max(
        egui::pos2(band_rect.right() - right_w, band_rect.top()),
        band_rect.max,
    );
    Some((band_rect, left_rect, right_rect))
}

/// 在指定矩形内创建独立的 LTR 垂直居中子 Ui（自带裁切与 28px 行带，不占父游标）。
pub(crate) fn band_child_ui(ui: &mut egui::Ui, rect: egui::Rect) -> egui::Ui {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing.x = 4.0;
    child.spacing_mut().interact_size.y = TOOL_H.min(rect.height());
    child
}

/// 在指定矩形内创建独立的 RTL（右缘对齐）子 Ui：最右控件最先写，右缘严格贴合 `rect.right()`。
/// 注意分段器内部已固定 LTR，不要直接把分段器放进本槽靠右位置导致逻辑顺序误读。
pub(crate) fn band_right_child_ui(ui: &mut egui::Ui, rect: egui::Rect) -> egui::Ui {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing.x = 4.0;
    child.spacing_mut().interact_size.y = TOOL_H.min(rect.height());
    child
}

/// 固定高度的左右分栏工具带：左槽 LTR、右槽 RTL 右缘对齐，槽宽精确互不相交（左槽内部裁切/横滚），
/// 绘制后父 Ui 游标精确推进 `height`，杜绝 `horizontal_wrapped` 内 RTL 回流造成的叠字。
/// `add_right` 按「最右控件先写」的顺序添加；返回 `true` 表示左右同栏，否则不绘制并返回 `false`。
pub(crate) fn toolbar_split(
    ui: &mut egui::Ui,
    left_min_w: f32,
    right_w: f32,
    height: f32,
    add_left: impl FnOnce(&mut egui::Ui),
    add_right: impl FnOnce(&mut egui::Ui),
) -> bool {
    let Some((band_rect, left_rect, right_rect)) =
        split_band_rects(ui, left_min_w, right_w, height)
    else {
        return false;
    };
    let mut left_ui = band_child_ui(ui, left_rect);
    add_left(&mut left_ui);
    let mut right_ui = band_right_child_ui(ui, right_rect);
    add_right(&mut right_ui);
    ui.advance_cursor_after_rect(band_rect);
    true
}

/// 高对比互斥选择标签：避免 egui 默认用 `accent_active` 压 `accent_soft` 在暗色主题仅 2–4:1。
pub(crate) fn selected_label(ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
    ui.selectable_label(
        selected,
        egui::RichText::new(label).color(if selected {
            theme::text()
        } else {
            theme::text_soft()
        }),
    )
}

/// 统一状态徽标：12px 正文色 `theme::text()` 压语义软底，前置色点/空心圈或 SVG 图标提供形状冗余。
/// 整体作为一个矩形分配，外层 `horizontal_wrapped` 不会把图标和文字拆到两行。
pub(crate) fn status_badge(
    ui: &mut egui::Ui,
    text: &str,
    accent_color: egui::Color32,
    bg: egui::Color32,
    outlined: bool,
    icon: Option<theme::Icon>,
) -> egui::Response {
    let font = egui::FontId::proportional(theme::font_sizes::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, theme::text());
    let icon_slot = if icon.is_some() { 12.0 } else { 8.0 };
    let width = icon_slot + galley.size().x + 20.0;
    let size = egui::vec2(width, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, theme::chrome_radius(11), bg);
        if outlined {
            ui.painter().rect_stroke(
                rect,
                theme::chrome_radius(11),
                egui::Stroke::new(1.0, theme::border_strong()),
                egui::StrokeKind::Inside,
            );
        }
        let center_y = rect.center().y;
        if let Some(icon) = icon {
            icon.image_sized(12.0).tint(accent_color).paint_at(
                ui,
                egui::Rect::from_center_size(
                    egui::pos2(rect.left() + 6.0 + icon_slot / 2.0, center_y),
                    egui::vec2(12.0, 12.0),
                ),
            );
        } else if outlined {
            ui.painter().circle_stroke(
                egui::pos2(rect.left() + 6.0 + icon_slot / 2.0, center_y),
                3.2,
                egui::Stroke::new(1.3, accent_color),
            );
        } else {
            ui.painter().circle_filled(
                egui::pos2(rect.left() + 6.0 + icon_slot / 2.0, center_y),
                3.2,
                accent_color,
            );
        }
        let tx = rect.left() + 6.0 + icon_slot + 6.0;
        ui.painter().galley(
            egui::pos2(tx, center_y - galley.size().y / 2.0),
            galley,
            theme::text(),
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), text));
    response.on_hover_text(text)
}

/// 节点 / 周任务弹窗内容区的显示高度：正常情况下固定为设计高度，矮窗口按视口收缩到 96px 下限。
/// 高度只由窗口决定，不随文字多少、校验错误或滚动内容变化。
pub(crate) fn modal_body_height(ctx: &egui::Context, desired: f32) -> f32 {
    let available = ctx.content_rect().height();
    desired.min(available - 210.0).max(96.0)
}

/// 定高多行输入框：`desired_rows` 只是最小行数，长文本会让 egui 的 TextEdit 自己长高。
/// 这里把输入框放进固定高度的独立滚动区，内容再长也只在本框内滚动，不推动表单和弹窗。
pub(crate) fn fixed_text_area_metrics(ui: &egui::Ui, rows: usize) -> (f32, f32) {
    let row_height = ui.text_style_height(&egui::TextStyle::Body).max(1.0);
    let inner_height = (row_height * rows as f32 + 4.0).max(row_height + 4.0);
    let stroke_w = ui.visuals().widgets.inactive.bg_stroke.width;
    let outer_height = inner_height + (4.0 + stroke_w) * 2.0;
    (inner_height, outer_height)
}

pub(crate) fn fixed_text_area(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    rows: usize,
    width: f32,
    text: &mut String,
    hint: &str,
) -> egui::Response {
    let (inner_height, outer_height) = fixed_text_area_metrics(ui, rows);
    let width = width.min(ui.available_width()).max(24.0);
    let visuals = ui.visuals().clone();
    let stroke = visuals.widgets.inactive.bg_stroke;
    let horizontal_margin = 8.0;
    let vertical_margin = 4.0;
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
mod plan_shell_style_tests {
    #[test]
    fn plan_scroll_style_hides_track_and_softens_handle() {
        let s = super::plan_scroll_style();
        assert!(s.floating, "浮动滚动条不挤占表格宽度");
        assert_eq!(
            s.dormant_background_opacity, 0.0,
            "轨道背景全透明，不画全宽色条"
        );
        assert!(s.dormant_handle_opacity > 0.2 && s.dormant_handle_opacity < 0.6);
        assert!(s.active_handle_opacity > s.dormant_handle_opacity);
        assert_eq!(s.fade.strength, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::{NodeT, Queryable};

    struct PlanBench {
        store: Store,
        work_plan: State,
        manuscript_id: i64,
    }

    fn plan_harness(kind: DocKind) -> egui_kittest::Harness<'static, PlanBench> {
        let mut store = Store::open(":memory:").expect("内存工作计划库");
        let bytes = match kind {
            DocKind::Roadmap => std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/work-plan/路线图测试样例.xlsx"
            ))
            .expect("路线图样表"),
            DocKind::Weekly => std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/work-plan/周报表测试样例.xlsx"
            ))
            .expect("周报样表"),
        };
        let imported = crate::work_plan::xlsx::parse_import(&bytes)
            .expect("解析样表")
            .doc;
        let manuscript_id = match imported {
            crate::work_plan::ImportedDoc::Roadmap(doc) => {
                store
                    .import_roadmap(*doc)
                    .expect("导入路线图")
                    .manuscript_id
            }
            crate::work_plan::ImportedDoc::Weekly(doc) => {
                store.import_weekly(*doc).expect("导入周报").manuscript_id
            }
        };
        let mut harness = crate::test_support::harness_ui_state(
            |ui, bench: &mut PlanBench| {
                show_plan_tab(
                    ui,
                    bench.manuscript_id,
                    Some(&mut bench.store),
                    &mut bench.work_plan,
                );
            },
            PlanBench {
                store,
                work_plan: State::default(),
                manuscript_id,
            },
        );
        harness.set_size(egui::vec2(1280.0, 900.0));
        harness.run();
        harness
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

    fn right_click(harness: &mut egui_kittest::Harness<'_, PlanBench>, pos: egui::Pos2) {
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

    #[test]
    fn weekly_context_menu_can_copy_then_delete_after_confirmation() {
        let mut harness = plan_harness(DocKind::Weekly);
        let row = find_text_center(harness.output().shapes.as_slice(), "课表编排")
            .expect("应能定位周任务行文本");
        right_click(&mut harness, row);
        assert!(
            harness.query_by_label("复制为新任务（本周）…").is_some(),
            "周表行右键菜单应出现复制入口"
        );
        harness.get_by_label("复制为新任务（本周）…").click();
        harness.run();
        assert!(
            harness.query_by_label("新建任务").is_some(),
            "复制应打开新建弹窗"
        );
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "（副本）").is_some(),
            "复制弹窗应带入副本名称"
        );
        harness.key_press(egui::Key::Escape);
        harness.run();

        let task_count = match harness
            .state()
            .store
            .open_plan(harness.state().manuscript_id)
            .unwrap()
        {
            crate::work_plan::PlanDoc::Weekly(doc) => doc.tasks.len(),
            _ => panic!("应是周报"),
        };
        let row = find_text_center(harness.output().shapes.as_slice(), "课表编排")
            .expect("关闭复制弹窗后仍应能定位行");
        right_click(&mut harness, row);
        harness.get_by_label("删除任务…").click();
        harness.run();
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "确认删除")
                .is_some(),
            "右键删除应先出现确认框"
        );
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "确认删除")
            .click();
        harness.run();
        let after = harness
            .state()
            .store
            .open_plan(harness.state().manuscript_id)
            .unwrap();
        match after {
            crate::work_plan::PlanDoc::Weekly(doc) => {
                assert_eq!(doc.tasks.len(), task_count - 1);
                assert!(!doc.tasks.iter().any(|task| task.name.contains("课表编排")));
            }
            _ => panic!("应是周报"),
        }
    }

    #[test]
    fn roadmap_context_menu_can_add_copy_and_delete_nodes() {
        let mut harness = plan_harness(DocKind::Roadmap);
        let task = find_text_center(harness.output().shapes.as_slice(), "建设跨学科实践课程群")
            .expect("应能定位路线图重点任务文本");
        right_click(&mut harness, task);
        harness.get_by_label("在此任务下新建节点…").click();
        harness.run();
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "新建节点").is_some(),
            "任务右键应能打开新建节点弹窗"
        );
        harness.key_press(egui::Key::Escape);
        harness.run();

        // 等弹窗与菜单完全退出后再按真实节点行可交互控件矩形右键，避免点在被裁剪的 galley 位置。
        harness.run();
        harness.run();
        assert!(
            harness.query_by_label("新建节点").is_none(),
            "上一弹窗应已关闭"
        );
        let node_label = harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .filter_map(|n| n.accesskit_node().label().map(|l| l.to_string()))
            .find(|label| label.starts_with("节点 完成课程群需求调研"))
            .expect("应能找到节点行可交互按钮");
        // 右键节点名列区域（在节点行响应矩形内，且避开验收列左侧复选框热区）。
        let node = harness.get_by_label(&node_label).rect().left_center() + egui::vec2(40.0, 0.0);
        right_click(&mut harness, node);
        assert!(
            harness.query_by_label("复制节点…").is_some(),
            "右键节点行应出现复制菜单"
        );
        harness.get_by_label("复制节点…").click();
        harness.run();
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "（副本）").is_some(),
            "复制节点弹窗应带入副本名称"
        );
        harness.key_press(egui::Key::Escape);
        harness.run();

        let node_count = match harness
            .state()
            .store
            .open_plan(harness.state().manuscript_id)
            .unwrap()
        {
            crate::work_plan::PlanDoc::Roadmap(doc) => doc.categories[0].tasks[0].nodes.len(),
            _ => panic!("应是路线图"),
        };
        harness.run();
        let node = harness.get_by_label(&node_label).rect().left_center() + egui::vec2(40.0, 0.0);
        right_click(&mut harness, node);
        harness.get_by_label("删除节点…").click();
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "确认删除")
            .click();
        harness.run();
        let after = harness
            .state()
            .store
            .open_plan(harness.state().manuscript_id)
            .unwrap();
        match after {
            crate::work_plan::PlanDoc::Roadmap(doc) => {
                assert_eq!(doc.categories[0].tasks[0].nodes.len(), node_count - 1);
            }
            _ => panic!("应是路线图"),
        }
    }

    #[test]
    fn weekly_group_tab_context_menu_reaches_group_editing() {
        let mut harness = plan_harness(DocKind::Weekly);
        let tab = find_text_center(harness.output().shapes.as_slice(), "教学运行  3")
            .expect("应能定位周台账组别标签");
        right_click(&mut harness, tab);
        assert!(
            harness.query_by_label("在此组新建任务").is_some(),
            "组别标签右键应能新建任务"
        );
        assert!(
            harness.query_by_label("管理组别…").is_some(),
            "组别标签右键应能进入组别管理"
        );
        harness.get_by_label("重命名组别…").click();
        harness.run();
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "管理组别").is_some(),
            "重命名组别应打开管理组别弹窗"
        );
    }

    #[test]
    fn weekly_edit_modal_deletes_only_after_confirmation() {
        let mut harness = plan_harness(DocKind::Weekly);
        let row = find_text_center(harness.output().shapes.as_slice(), "课表编排")
            .expect("应能定位周任务行文本");
        right_click(&mut harness, row);
        harness.get_by_label("编辑本周填报…").click();
        harness.run();
        harness
            .get_by_label("删除这个任务（连同所有周的填报）")
            .click();
        harness.run();
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "确认删除")
                .is_some(),
            "编辑框里的删除也应先进入确认框"
        );
        harness.get_by_label("取消").click();
        harness.run();
        let plan = harness
            .state()
            .store
            .open_plan(harness.state().manuscript_id)
            .unwrap();
        match plan {
            crate::work_plan::PlanDoc::Weekly(doc) => {
                assert!(doc.tasks.iter().any(|task| task.name.contains("课表编排")));
            }
            _ => panic!("应是周报"),
        }
    }

    #[test]
    fn weekly_owner_view_groups_tasks_and_opens_the_shared_editor() {
        let mut harness = plan_harness(DocKind::Weekly);
        let owner_tab = find_text_center(harness.output().shapes.as_slice(), "责任人")
            .expect("应能定位周台账责任人页签");
        left_click(&mut harness, owner_tab);
        assert!(
            harness.query_by_label("按责任人查看任务分布").is_some(),
            "责任人视图应先展示全员列"
        );
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "进入个人视图").is_some(),
            "全员列中的责任人应有进入个人视图的入口"
        );
        let card = find_text_center(harness.output().shapes.as_slice(), "课表编排")
            .expect("责任人卡片应显示任务标题");
        left_click(&mut harness, card);
        assert!(
            harness.query_by_label("编辑任务与本周填报").is_some(),
            "点责任人卡片应进入既有的周任务编辑弹窗"
        );
    }

    #[test]
    fn roadmap_overview_views_render_and_open_the_shared_node_editor() {
        let mut harness = plan_harness(DocKind::Roadmap);
        let gantt = find_text_center(harness.output().shapes.as_slice(), "战略全景")
            .expect("应能定位战略全景页签");
        left_click(&mut harness, gantt);
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "重点任务 / 节点").is_some(),
            "战略全景应显示任务与月份两列"
        );
        let task = find_text_center(harness.output().shapes.as_slice(), "建设跨学科实践课程群")
            .expect("战略全景任务行应可见");
        left_click(&mut harness, task);
        assert!(
            harness.query_by_label("编辑节点").is_none()
                && harness.query_by_label("编辑重点任务").is_none(),
            "单击甘特左任务行只选中任务，不应直接打开节点编辑弹窗"
        );
        double_click_at(&mut harness, task);
        harness.run_steps(2);
        assert!(
            harness.query_by_label("编辑重点任务").is_some(),
            "双击甘特左任务行应打开重点任务编辑弹窗"
        );
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert!(
            harness.query_by_label("编辑重点任务").is_none(),
            "Esc 应关闭重点任务弹窗"
        );

        let matrix = find_text_center(harness.output().shapes.as_slice(), "责任矩阵")
            .expect("应能定位责任矩阵页签");
        left_click(&mut harness, matrix);
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "责任人 / 时段").is_some(),
            "责任矩阵应显示责任人行与时段列"
        );
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "时段人次").is_some(),
            "责任矩阵应有时段人次合计行"
        );
        let side_node = find_text_center(harness.output().shapes.as_slice(), "完成课程群需求调研")
            .expect("责任矩阵右侧应列出所选格子的节点");
        left_click(&mut harness, side_node);
        assert!(
            harness.query_by_label("编辑节点").is_some(),
            "点责任矩阵右侧节点应打开既有节点编辑弹窗"
        );
        harness.key_press(egui::Key::Escape);
        harness.run();

        let kanban = find_text_center(harness.output().shapes.as_slice(), "推进看板")
            .expect("应能定位推进看板页签");
        left_click(&mut harness, kanban);
        assert!(
            find_text_center(harness.output().shapes.as_slice(), "未开始").is_some(),
            "推进看板应显示状态列"
        );
        let card = find_text_center(
            harness.output().shapes.as_slice(),
            "发布数据资源目录管理办法",
        )
        .expect("推进看板首屏应显示未开始列第一张节点卡片");
        left_click(&mut harness, card);
        assert!(
            harness.query_by_label("编辑节点").is_none(),
            "单击看板卡片只选中卡片，不应直接打开编辑弹窗"
        );
        double_click_at(&mut harness, card);
        harness.run_steps(2);
        assert!(
            harness.query_by_label("编辑节点").is_some(),
            "双击看板卡片应打开节点编辑弹窗"
        );
    }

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

#[cfg(test)]
mod modal_rebind_tests {
    use super::*;
    use crate::work_plan::{AcceptItem, RoadCategory, RoadNode, RoadTask};

    fn road_doc_with_order(cat_ids: &[&str], task_ids: &[&str], node_ids: &[&str]) -> LoadedDoc {
        LoadedDoc::Roadmap(Box::new(RoadmapDoc {
            id: "doc".into(),
            categories: cat_ids
                .iter()
                .map(|cid| RoadCategory {
                    id: (*cid).into(),
                    name: format!("类别{cid}"),
                    tasks: task_ids
                        .iter()
                        .map(|tid| RoadTask {
                            id: format!("{cid}-{tid}"),
                            code: (*tid).into(),
                            name: format!("任务{tid}"),
                            nodes: node_ids
                                .iter()
                                .map(|nid| RoadNode {
                                    id: format!("{cid}-{tid}-{nid}"),
                                    name: (*nid).into(),
                                    acceptance_items: vec![AcceptItem {
                                        text: "验收".into(),
                                        done: false,
                                    }],
                                    ..Default::default()
                                })
                                .collect(),
                            ..Default::default()
                        })
                        .collect(),
                })
                .collect(),
            ..Default::default()
        }))
    }

    #[test]
    fn reload_rebinds_node_modal_and_delete_target_by_uuid_after_insertions() {
        let old = road_doc_with_order(&["a"], &["t1"], &["n1", "n2"]);
        // 外部更新在前面插入新类别，并在同任务前插入一个节点。
        let LoadedDoc::Roadmap(mut new_road) =
            road_doc_with_order(&["z", "a"], &["t1"], &["n0", "n1", "n2"])
        else {
            unreachable!()
        };
        new_road.categories[1].tasks[0].nodes[0].id = "a-t1-n0".into();
        new_road.categories[1].tasks[0].nodes[1].id = "a-t1-n1".into();
        new_road.categories[1].tasks[0].nodes[2].id = "a-t1-n2".into();
        let new_doc = LoadedDoc::Roadmap(new_road);

        let modal = Modal::Node {
            category: 0,
            task: 0,
            editing: Some(1),
            node: RoadNode {
                id: "a-t1-n2".into(),
                name: "未保存草稿".into(),
                ..Default::default()
            },
        };
        let Modal::Node {
            category,
            task,
            editing,
            node,
        } = rebind_modal(&old, &new_doc, modal).expect("目标仍存在应重绑")
        else {
            panic!("应仍为节点弹窗");
        };
        assert_eq!((category, task, editing), (1, 0, Some(2)));
        assert_eq!(node.name, "未保存草稿");

        let target = DeleteTarget::RoadmapNode {
            category: 0,
            task: 0,
            node: 0,
        };
        let Modal::ConfirmDelete {
            target,
            return_to: _,
        } = rebind_modal(&old, &new_doc, Modal::confirm_delete(target)).expect("删除目标仍存在")
        else {
            panic!("仍为删除确认");
        };
        assert!(matches!(
            target,
            DeleteTarget::RoadmapNode {
                category: 1,
                task: 0,
                node: 1
            }
        ));
    }

    #[test]
    fn deleted_target_closes_modal_instead_of_becoming_create_or_wrong_row() {
        let old = road_doc_with_order(&["a"], &["t1"], &["n1"]);
        let new_doc = road_doc_with_order(&["a"], &["t1"], &["other"]);
        let modal = Modal::Node {
            category: 0,
            task: 0,
            editing: Some(0),
            node: RoadNode {
                id: "a-t1-n1".into(),
                ..Default::default()
            },
        };
        assert!(rebind_modal(&old, &new_doc, modal).is_err());
        let delete = Modal::confirm_delete(DeleteTarget::RoadmapNode {
            category: 0,
            task: 0,
            node: 0,
        });
        assert!(rebind_modal(&old, &new_doc, delete).is_err());
    }

    #[test]
    fn confirm_delete_cancel_returns_original_draft_modal() {
        let old = road_doc_with_order(&["a"], &["t1"], &["n1"]);
        let draft = Modal::Category {
            editing: Some(0),
            name: "还没保存的新类别名".into(),
        };
        let confirm = Modal::ConfirmDelete {
            target: DeleteTarget::RoadmapCategory { index: 0 },
            return_to: Some(Box::new(draft)),
        };
        let Modal::ConfirmDelete { return_to, .. } =
            rebind_modal(&old, &old, confirm).expect("重绑成功")
        else {
            panic!("确认弹窗");
        };
        let restored = *return_to.expect("取消时恢复父表单");
        assert!(
            matches!(restored, Modal::Category { ref name, .. } if name == "还没保存的新类别名")
        );
    }
}

#[cfg(test)]
mod root_visual_logic_tests {
    use super::*;

    fn collect_text(shape: &egui::epaint::Shape, out: &mut String) {
        match shape {
            egui::epaint::Shape::Text(t) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            egui::epaint::Shape::Vec(items) => {
                for item in items {
                    collect_text(item, out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn truncated_cell_tooltip_works_despite_later_row_click_and_click_passes_through() {
        let ctx = egui::Context::default();
        theme::configure_style(&ctx);
        let cell_rect = egui::Rect::from_min_size(egui::pos2(30.0, 30.0), egui::vec2(76.0, 30.0));
        let full = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let row_clicks = std::cell::Cell::new(0u32);
        let right_clicks = std::cell::Cell::new(0u32);
        let mut hover_full_frames = 0u32;

        // 0..14：鼠标静止悬停，等待原生 tooltip_delay 后连续稳定显示全文；
        // 15/16：左键点击格子；18/19：右键点击格子，验证点击与右键菜单均不被 tooltip 层吞掉。
        for frame in 0..20u32 {
            let mut events = if frame == 0 {
                vec![egui::Event::PointerMoved(cell_rect.center())]
            } else {
                Vec::new()
            };
            let btn_kind = match frame {
                15 => Some((egui::PointerButton::Primary, true)),
                16 => Some((egui::PointerButton::Primary, false)),
                18 => Some((egui::PointerButton::Secondary, true)),
                19 => Some((egui::PointerButton::Secondary, false)),
                _ => None,
            };
            if let Some((button, pressed)) = btn_kind {
                events.push(egui::Event::PointerButton {
                    pos: cell_rect.center(),
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 300.0),
                    )),
                    time: Some(frame as f64 * 0.25),
                    events,
                    ..Default::default()
                },
                |ui| {
                    grid::text_cell(ui, cell_rect, full, false, false, theme::text());
                    let row = ui.interact(
                        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(360.0, 90.0)),
                        egui::Id::unique("test_covering_row"),
                        egui::Sense::click(),
                    );
                    if row.clicked() {
                        row_clicks.set(row_clicks.get() + 1);
                    }
                    if row.secondary_clicked() {
                        right_clicks.set(right_clicks.get() + 1);
                    }
                    grid::flush_cell_hover(ui.ctx());
                },
            );
            if (8..=13).contains(&frame) {
                let mut texts = String::new();
                for clipped in &output.shapes {
                    collect_text(&clipped.shape, &mut texts);
                }
                if texts.contains(full) {
                    hover_full_frames += 1;
                }
            }
            output.textures_delta.clear();
        }
        assert_eq!(
            hover_full_frames, 6,
            "静止悬停后第 8..13 帧全文 tooltip 应连续稳定显示（不被后注册的行 click 遮挡）"
        );
        assert_eq!(row_clicks.get(), 1, "tooltip 不能吞掉下面行的左键点击");
        assert_eq!(
            right_clicks.get(),
            1,
            "tooltip 不能吞掉下面行的右键点击（右键菜单必须可达）"
        );
    }
}
