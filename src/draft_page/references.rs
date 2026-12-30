//! 公文引用面板：「选择来文」帮用户把《名称》（文号）打对后插进正文；「本篇引用」
//! 从正文识别出全部引用，与稿件库、公文登记簿逐条比对，给出规范写法、改为来源写法、
//! 登记等操作。
//!
//! 正文里只有普通文字（见 `document_reference`），来源关联每次打开面板时现比对，
//! 不存任何 ID。弹窗打开时冻结正文与插入点，正文在弹窗外被改过就拒绝写入。

use crate::document_reference::{self, Citation};
use crate::draft_page::{DraftPage, diff_editor, editor_selection};
use crate::manuscript::ManuscriptStore;
use crate::models::{DraftInput, ManuscriptStatus};
use crate::{export, theme};
use anyhow::{Context, anyhow, ensure};
use eframe::egui;
use std::ops::Range;

/// 弹窗内容宽度。
const WIDTH: f32 = 520.0;
/// 候选列表固定高度：搜索时列表变短，弹窗不跟着跳。
const LIST_HEIGHT: f32 = 248.0;
const ROW_HEIGHT: f32 = 30.0;

/// 来源在本机的位置。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum SourceKey {
    Manuscript(i64),
    Registry(i64),
}

/// 一份可引用的文件：稿件库里的稿件，或公文登记簿里的一条。
pub(crate) struct Source {
    pub(crate) key: SourceKey,
    title: String,
    /// 规范后的发文字号；无文号或未编号为空。
    number: String,
    /// 「本篇引用」里的短标签。
    pub(crate) origin: String,
    /// 选中时预览下方的说明：取自哪一版等。
    note: String,
    /// 更正前的写法（只有登记簿有）。
    aliases: Vec<(String, String)>,
    /// 登记簿制度的有效性提示（已废止/被替代）；稿件来源为 None。
    effectiveness: Option<String>,
}

impl Source {
    pub(crate) fn text(&self) -> String {
        document_reference::display(&self.title, &self.number)
    }
}

/// 正文里一条引用与来源的比对结果（`usize` 是 `sources` 下标）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Match {
    /// 名称、文号与来源一致。
    Exact(usize),
    /// 写的是登记簿里更正前的写法。
    Outdated(usize),
    /// 文号或名称只对上一半。
    Differs(usize),
    Unregistered,
}

/// 「本篇引用」的一条：同一份文件在正文里的全部出现处。
pub(crate) struct Group {
    pub(crate) title: String,
    pub(crate) number: String,
    pub(crate) ranges: Vec<Range<usize>>,
    /// 写法不规范的出现处。
    pub(crate) nonstandard: Vec<Range<usize>>,
    pub(crate) status: Match,
}

impl Group {
    pub(crate) fn text(&self) -> String {
        document_reference::display(&self.title, &self.number)
    }

    /// 排序用：有问题的在前，未登记其次，一致的最后。
    fn rank(&self) -> u8 {
        match self.status {
            Match::Outdated(_) | Match::Differs(_) => 0,
            _ if !self.nonstandard.is_empty() => 0,
            Match::Unregistered => 1,
            Match::Exact(_) => 2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// 从列表选一份文件插入。
    Browse,
    /// 手工填写名称与文号插入。
    Manual,
    /// 更正公文登记簿里的一条。
    EditRegistry(i64),
    /// 本篇已有引用。
    Current,
}

enum Action {
    Close,
    Choose(usize),
    Commit,
    Insert(String),
    Locate(Range<usize>),
    /// 把这些位置的文字换成新写法；`&str` 是状态栏里的动作名。
    Rewrite(Vec<(Range<usize>, String)>, &'static str),
    Register(Vec<(String, String)>),
    OpenSource(i64),
    EditRegistry(i64),
    DeleteRegistry(i64),
    Back,
}

pub(crate) struct ReferencePicker {
    view: View,
    search: String,
    focus_search: bool,
    index: CitationIndex,
    /// 弹窗冻结期间正文若在别处变动，拒绝用旧字节位置写入。
    baseline: String,
    selection: Range<usize>,
    /// 列表里选中的来源（`sources` 下标）。
    chosen: Option<usize>,
    title: String,
    number: String,
    no_number: bool,
    /// 手工填写时同时存入公文登记簿。
    register: bool,
    registry_status: String,
    registry_replaced_by: String,
    registry_effective_date: String,
    registry_abolished_date: String,
    /// 删除登记要再点一次确认。
    confirm_delete: bool,
    error: Option<String>,
}

impl ReferencePicker {
    fn fill_form(&mut self, title: &str, number: &str, no_number: bool) {
        self.title = title.to_owned();
        self.number = number.to_owned();
        self.no_number = no_number;
        self.error = None;
        self.confirm_delete = false;
    }

    fn browse(&mut self) {
        self.view = View::Browse;
        self.chosen = None;
        self.fill_form("", "", false);
        self.focus_search = true;
    }

    fn form_view(&self) -> bool {
        matches!(self.view, View::Manual | View::EditRegistry(_))
    }

    /// 预览：列表视图是选中来源的写法，表单视图按当前输入（文号已规范）。
    fn preview(&self) -> Option<String> {
        if self.form_view() {
            let title = document_reference::clean_title(&self.title);
            if title.is_empty() {
                return None;
            }
            let number = if self.no_number {
                String::new()
            } else {
                document_reference::normalize_number(&self.number)
            };
            Some(document_reference::display(&title, &number))
        } else {
            self.chosen.map(|index| self.index.sources[index].text())
        }
    }
}

/// 可引用的来源清单与比对。面板和编辑器共用：编辑器拿它给正文里的引用画线、出悬停卡片。
#[derive(Default)]
pub(crate) struct CitationIndex {
    sources: Vec<Source>,
    /// 来源清单内容指纹：编辑器按 (指纹, 正文) 缓存分组结果，不必每帧重识别。
    revision: u64,
}

impl CitationIndex {
    pub(crate) fn load(store: &mut ManuscriptStore, own: Option<i64>) -> anyhow::Result<Self> {
        let sources = load_sources(store, own)?;
        let revision = Self::sources_revision(&sources);
        Ok(Self { sources, revision })
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    fn sources_revision(sources: &[Source]) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        sources.len().hash(&mut hasher);
        for source in sources {
            source.key.hash(&mut hasher);
            source.title.hash(&mut hasher);
            source.number.hash(&mut hasher);
            source.origin.hash(&mut hasher);
            source.aliases.hash(&mut hasher);
        }
        hasher.finish()
    }

    /// 已知的无文号文件名称：只有这些单独的书名号才认作引用。
    fn untitled(&self, title: &str) -> bool {
        self.sources
            .iter()
            .any(|source| source.number.is_empty() && source.title == title)
    }

    fn citations(&self, markdown: &str) -> Vec<Citation> {
        document_reference::detect(markdown, |title| self.untitled(title))
    }

    /// 按文号为主、名称为辅比对来源。
    fn matching(&self, title: &str, number: &str) -> Match {
        let find = |predicate: &dyn Fn(&Source) -> bool| self.sources.iter().position(predicate);
        if let Some(index) = find(&|source| source.title == title && source.number == number) {
            return Match::Exact(index);
        }
        if let Some(index) = find(&|source| {
            source
                .aliases
                .iter()
                .any(|(old_title, old_number)| old_title == title && old_number == number)
        }) {
            return Match::Outdated(index);
        }
        if !number.is_empty()
            && let Some(index) = find(&|source| source.number == number)
        {
            return Match::Differs(index);
        }
        if let Some(index) = find(&|source| source.title == title && !source.number.is_empty()) {
            return Match::Differs(index);
        }
        Match::Unregistered
    }

    /// 比对上的来源；未登记为空。
    pub(crate) fn source(&self, status: Match) -> Option<&Source> {
        match status {
            Match::Exact(index) | Match::Outdated(index) | Match::Differs(index) => {
                self.sources.get(index)
            }
            Match::Unregistered => None,
        }
    }

    pub(crate) fn groups(&self, markdown: &str) -> Vec<Group> {
        let mut groups: Vec<Group> = Vec::new();
        for citation in self.citations(markdown) {
            let standard = citation.standard(markdown);
            let index = match groups.iter().position(|group| {
                group.title == citation.title && group.number == citation.normalized
            }) {
                Some(index) => index,
                None => {
                    groups.push(Group {
                        status: self.matching(&citation.title, &citation.normalized),
                        title: citation.title.clone(),
                        number: citation.normalized.clone(),
                        ranges: Vec::new(),
                        nonstandard: Vec::new(),
                    });
                    groups.len() - 1
                }
            };
            if !standard {
                groups[index].nonstandard.push(citation.range.clone());
            }
            groups[index].ranges.push(citation.range);
        }
        groups.sort_by_key(Group::rank);
        groups
    }
}

impl DraftPage<'_> {
    pub(crate) fn open_reference_picker(&mut self, ctx: &egui::Context) {
        // 读选区前先绑定到本篇稿件：源编辑框是共用的，可能还留着另一篇的状态。
        crate::draft_page::editor::bind_editor(ctx, self.doc.key);
        let baseline = self.doc.generated_markdown.clone();
        let selection = editor_selection(ctx, &baseline).unwrap_or(baseline.len()..baseline.len());
        let own = self.doc.manuscript_id;
        let (index, error) = match self.store.as_deref_mut() {
            Some(store) => match CitationIndex::load(store, own) {
                Ok(index) => (index, None),
                Err(err) => (
                    CitationIndex::default(),
                    Some(format!("读取稿件库失败：{err}")),
                ),
            },
            None => (CitationIndex::default(), None),
        };
        let mut picker = ReferencePicker {
            view: View::Browse,
            search: String::new(),
            focus_search: true,
            index,
            baseline,
            selection,
            chosen: None,
            title: String::new(),
            number: String::new(),
            no_number: false,
            register: true,
            registry_status: "active".into(),
            registry_replaced_by: String::new(),
            registry_effective_date: String::new(),
            registry_abolished_date: String::new(),
            confirm_delete: false,
            error,
        };
        // 正文里已有引用、又没选中文字时，多半是来核对的，直接看「本篇引用」。
        if picker.selection.is_empty() && !picker.index.citations(&picker.baseline).is_empty() {
            picker.view = View::Current;
        }
        self.doc.reference_picker = Some(picker);
    }

    fn picker_store(&mut self) -> anyhow::Result<&mut ManuscriptStore> {
        self.store
            .as_deref_mut()
            .ok_or_else(|| anyhow!("稿件库未打开"))
    }

    fn reload_sources(&mut self, picker: &mut ReferencePicker) -> anyhow::Result<()> {
        let own = self.doc.manuscript_id;
        let chosen = picker.chosen.map(|index| picker.index.sources[index].key);
        picker.index = CitationIndex::load(self.picker_store()?, own)?;
        picker.chosen = chosen.and_then(|key| {
            picker
                .index
                .sources
                .iter()
                .position(|source| source.key == key)
        });
        Ok(())
    }

    /// 在冻结的插入点写入引用文字（有选区则替换选区）。
    fn insert_reference(
        &mut self,
        ctx: &egui::Context,
        picker: &ReferencePicker,
        text: &str,
    ) -> anyhow::Result<()> {
        ensure!(
            self.doc.can_edit_body(),
            "当前稿件只读或正在查看 AI 工作区，不能修改正文"
        );
        ensure!(
            self.doc.generated_markdown == picker.baseline,
            "正文已变化，请关闭后重新选择插入位置。"
        );
        let mut updated = picker.baseline.clone();
        updated.replace_range(picker.selection.clone(), text);
        let cursor = picker.selection.start + text.len();
        diff_editor::replace_with_undo_for_key(
            ctx,
            self.doc.key,
            true,
            &mut self.doc.generated_markdown,
            updated,
            cursor..cursor,
        );
        self.doc.pending_source_jump = Some(cursor);
        *self.status = "已插入公文引用，可按 Ctrl+Z 撤销。".into();
        Ok(())
    }

    /// 改写正文里若干处引用。弹窗不关，冻结的正文与插入点随之更新，便于连着处理下一条。
    fn rewrite_references(
        &mut self,
        ctx: &egui::Context,
        picker: &mut ReferencePicker,
        mut edits: Vec<(Range<usize>, String)>,
    ) -> anyhow::Result<usize> {
        ensure!(
            self.doc.can_edit_body(),
            "当前稿件只读或正在查看 AI 工作区，不能修改正文"
        );
        ensure!(
            self.doc.generated_markdown == picker.baseline,
            "正文已变化，请关闭后重新打开公文引用。"
        );
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        let mut updated = picker.baseline.clone();
        let mut shift = 0isize;
        for (range, text) in &edits {
            if range.end <= picker.selection.start {
                shift += text.len() as isize - range.len() as isize;
            }
            updated.replace_range(range.clone(), text);
        }
        let move_by = |at: usize| at.saturating_add_signed(shift).min(updated.len());
        picker.selection = move_by(picker.selection.start)..move_by(picker.selection.end);
        let cursor = edits.last().map_or(0, |(range, _)| range.start);
        diff_editor::replace_with_undo_for_key(
            ctx,
            self.doc.key,
            true,
            &mut self.doc.generated_markdown,
            updated.clone(),
            cursor..cursor,
        );
        picker.baseline = updated;
        Ok(edits.len())
    }

    /// 主按钮。返回 `true` 表示完成、关闭弹窗。
    fn commit_reference(
        &mut self,
        ctx: &egui::Context,
        picker: &mut ReferencePicker,
        editable: bool,
    ) -> anyhow::Result<bool> {
        match picker.view {
            View::EditRegistry(id) => {
                let store = self.picker_store()?;
                store.update_registered(id, &picker.title, &picker.number, picker.no_number)?;
                store.update_registry_meta(
                    id,
                    &picker.registry_status,
                    &picker.registry_replaced_by,
                    &picker.registry_effective_date,
                    &picker.registry_abolished_date,
                )?;
                self.reload_sources(picker)?;
                picker.view = View::Browse;
                picker.chosen = picker
                    .index
                    .sources
                    .iter()
                    .position(|source| source.key == SourceKey::Registry(id));
                *self.status = "已更正登记；引用了旧写法的文稿会在「本篇引用」里提示更新。".into();
                Ok(false)
            }
            View::Browse => {
                ensure!(
                    editable && self.doc.can_edit_body(),
                    "当前稿件只读或正在查看 AI 工作区，不能插入引用"
                );
                let index = picker
                    .chosen
                    .ok_or_else(|| anyhow!("请先在列表里选一份文件"))?;
                let text = picker.index.sources[index].text();
                self.insert_reference(ctx, picker, &text)?;
                Ok(true)
            }
            View::Manual => {
                ensure!(
                    editable && self.doc.can_edit_body(),
                    "当前稿件只读或正在查看 AI 工作区，不能插入引用"
                );
                ensure!(
                    self.doc.generated_markdown == picker.baseline,
                    "正文已变化，请关闭后重新选择插入位置。"
                );
                let (title, number) =
                    document_reference::validate(&picker.title, &picker.number, picker.no_number)?;
                if picker.register {
                    self.picker_store()?
                        .register_document(&title, &number, number.is_empty())?;
                }
                let text = document_reference::display(&title, &number);
                self.insert_reference(ctx, picker, &text)?;
                Ok(true)
            }
            View::Current => Ok(false),
        }
    }

    pub(crate) fn reference_picker_modal(&mut self, ctx: &egui::Context) {
        let Some(mut picker) = self.doc.reference_picker.take() else {
            return;
        };
        // 插入与改写正文一律要求 can_edit_body()（排除 AI 工作区暂存视图）；
        // 只读稿仍允许查看、定位与维护公文登记簿（登记分支走 registry 旁路）。
        let editable = self.doc.can_edit_body();
        let mut actions = Vec::new();
        let response = egui::Modal::new(egui::Id::unique((
            "document_reference_picker",
            self.doc.key,
        )))
        .frame(theme::card().inner_margin(egui::Margin::same(18)))
        .show(ctx, |ui| {
            reference_picker_contents(ui, &mut picker, editable, &mut actions);
        });
        let mut close = response.should_close();
        for action in actions {
            let result = match action {
                Action::Close => {
                    close = true;
                    Ok(())
                }
                Action::Choose(index) => {
                    picker.chosen = Some(index);
                    picker.error = None;
                    picker.confirm_delete = false;
                    Ok(())
                }
                Action::Commit => self
                    .commit_reference(ctx, &mut picker, editable)
                    .map(|done| close |= done),
                Action::Insert(text) => self
                    .insert_reference(ctx, &picker, &text)
                    .map(|()| close = true),
                Action::Locate(range) => {
                    self.doc.pending_source_selection = Some(range.clone());
                    self.doc.pending_source_jump = Some(range.start);
                    self.doc.pending_source_reveal = true;
                    if self.doc.preview_mode == super::PreviewMode::Rendered {
                        self.doc.preview_mode = super::PreviewMode::Split;
                    }
                    close = true;
                    Ok(())
                }
                Action::Rewrite(edits, label) => self
                    .rewrite_references(ctx, &mut picker, edits)
                    .map(|count| {
                        *self.status = format!("已{label} {count} 处引用，可按 Ctrl+Z 撤销。");
                    }),
                Action::Register(items) => (|| {
                    let store = self.picker_store()?;
                    for (title, number) in &items {
                        store.register_document(title, number, number.is_empty())?;
                    }
                    self.reload_sources(&mut picker)?;
                    *self.status = format!("已登记 {} 份文件到公文登记簿。", items.len());
                    Ok(())
                })(),
                Action::OpenSource(id) => {
                    self.actions
                        .push(crate::app::DraftAction::OpenManuscript(id));
                    close = true;
                    Ok(())
                }
                Action::EditRegistry(id) => self.picker_store().and_then(|store| {
                    let document = store
                        .get_registered(id)?
                        .ok_or_else(|| anyhow!("登记已不存在"))?;
                    picker.view = View::EditRegistry(id);
                    let no_number = document.number.is_empty();
                    picker.fill_form(&document.title, &document.number, no_number);
                    picker.registry_status = document.status.clone();
                    picker.registry_replaced_by = document.replaced_by.clone();
                    picker.registry_effective_date = document.effective_date.clone();
                    picker.registry_abolished_date = document.abolished_date.clone();
                    Ok(())
                }),
                Action::DeleteRegistry(id) => (|| {
                    self.picker_store()?.delete_registered(id)?;
                    picker.chosen = None;
                    self.reload_sources(&mut picker)?;
                    picker.browse();
                    *self.status = "已删除登记；正文里的引用文字不受影响。".into();
                    Ok(())
                })(),
                Action::Back => {
                    let chosen = match picker.view {
                        View::EditRegistry(id) => picker
                            .index
                            .sources
                            .iter()
                            .position(|source| source.key == SourceKey::Registry(id)),
                        _ => None,
                    };
                    picker.browse();
                    picker.chosen = chosen;
                    Ok(())
                }
            };
            if let Err(error) = result {
                picker.error = Some(error.to_string());
            }
        }
        if close {
            // 面板里刚读过稿件库、可能还登记过，编辑框直接用这份清单。
            self.doc.citation_index = Some(picker.index);
        } else {
            self.doc.reference_picker = Some(picker);
        }
    }
}

fn reference_picker_contents(
    ui: &mut egui::Ui,
    picker: &mut ReferencePicker,
    editable: bool,
    actions: &mut Vec<Action>,
) {
    ui.set_width(WIDTH);
    let groups = picker.index.groups(&picker.baseline);
    let heading = match picker.view {
        View::EditRegistry(_) => "更正登记",
        _ => "公文引用",
    };
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(heading)
                .size(theme::font_sizes::HEADING - 1.0)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            theme::segmented(ui, |ui| {
                // 右到左排布：先加的在最右。
                let current = picker.view == View::Current;
                if ui
                    .selectable_label(current, format!("本篇引用 {}", groups.len()))
                    .clicked()
                    && !current
                {
                    picker.view = View::Current;
                    picker.error = None;
                }
                if ui.selectable_label(!current, "选择来文").clicked() && current {
                    picker.browse();
                }
            });
        });
    });
    ui.add_space(12.0);

    match picker.view {
        View::Current => {
            current_ui(ui, picker, &groups, editable, actions);
            return;
        }
        View::Browse => browse_ui(ui, picker, actions),
        View::Manual | View::EditRegistry(_) => {
            if picker.view == View::Manual {
                if ui.add(egui::Link::new(small("从列表选择"))).clicked() {
                    picker.browse();
                }
                ui.add_space(8.0);
            }
            let enabled = editable || matches!(picker.view, View::EditRegistry(_));
            ui.add_enabled_ui(enabled, |ui| form_ui(ui, picker));
        }
    }
    footer_ui(ui, picker, editable, actions);
}

fn list_frame() -> egui::Frame {
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, theme::border()))
        .corner_radius(theme::chrome_radius(theme::PANE_RADIUS))
        .inner_margin(egui::Margin::same(4))
}

fn small(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(theme::font_sizes::SMALL)
}

fn browse_ui(ui: &mut egui::Ui, picker: &mut ReferencePicker, actions: &mut Vec<Action>) {
    let search = ui.add(theme::field(
        &mut picker.search,
        "搜索名称或文号",
        f32::INFINITY,
    ));
    if std::mem::take(&mut picker.focus_search) {
        search.request_focus();
    }
    ui.add_space(8.0);
    list_frame().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("reference_candidates")
            .auto_shrink([false, false])
            .min_scrolled_height(LIST_HEIGHT)
            .max_height(LIST_HEIGHT)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let query = picker.search.trim().to_lowercase();
                let mut count = 0;
                for (index, source) in picker.index.sources.iter().enumerate() {
                    if !query.is_empty()
                        && !format!("{} {}", source.title, source.number)
                            .to_lowercase()
                            .contains(&query)
                    {
                        continue;
                    }
                    count += 1;
                    let tag = matches!(source.key, SourceKey::Registry(_)).then_some("登记簿");
                    let response = source_row(
                        ui,
                        picker.chosen == Some(index),
                        &source.title,
                        &source.number,
                        tag,
                    );
                    if response.clicked() {
                        actions.push(Action::Choose(index));
                    }
                    if response.double_clicked() {
                        actions.push(Action::Commit);
                    }
                }
                if count == 0 {
                    ui.add_space(LIST_HEIGHT / 2.0 - 20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new(if picker.index.sources.is_empty() {
                                "稿件库和公文登记簿里还没有可引用的文件"
                            } else {
                                "没有匹配的文件"
                            })
                            .color(theme::text_muted()),
                        );
                    });
                }
            });
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .add(egui::Link::new(small("列表里没有？手工填写")))
            .clicked()
        {
            // 搜不到时多半刚输了名称，带过去省得再打一遍。
            let search = picker.search.trim().to_owned();
            picker.browse();
            picker.view = View::Manual;
            picker.title = search;
            picker.register = true;
        }
        let chosen = picker.chosen.map(|index| picker.index.sources[index].key);
        if let Some(SourceKey::Registry(id)) = chosen {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if picker.confirm_delete {
                    if ui
                        .add(egui::Link::new(small("确认删除").color(theme::danger())))
                        .clicked()
                    {
                        actions.push(Action::DeleteRegistry(id));
                    }
                } else if ui
                    .add(egui::Link::new(small("删除登记")))
                    .on_hover_text("从公文登记簿删除；正文里的引用文字不受影响")
                    .clicked()
                {
                    picker.confirm_delete = true;
                }
                if ui.add(egui::Link::new(small("更正登记"))).clicked() {
                    actions.push(Action::EditRegistry(id));
                }
            });
        }
    });
}

fn registry_status_label(status: &str) -> &'static str {
    match status {
        "abolished" => "已废止",
        "replaced" => "被替代",
        _ => "现行有效",
    }
}

fn form_ui(ui: &mut egui::Ui, picker: &mut ReferencePicker) {
    let width = ui.available_width() - 72.0;
    egui::Grid::new("reference_form")
        .num_columns(2)
        .spacing([12.0, 10.0])
        .show(ui, |ui| {
            ui.label("公文名称");
            ui.add(theme::field(&mut picker.title, "不用加书名号", width));
            ui.end_row();

            ui.label("发文字号");
            let number = ui.add_enabled(
                !picker.no_number,
                theme::field(&mut picker.number, "某办函[2026]12号，括号可省略", width),
            );
            if number.lost_focus() {
                picker.number = document_reference::normalize_number(&picker.number);
            }
            ui.end_row();

            ui.label("");
            ui.checkbox(&mut picker.no_number, "该文件没有发文字号");
            ui.end_row();

            if matches!(picker.view, View::EditRegistry(_)) {
                ui.label("制度状态");
                egui::ComboBox::from_id_salt("registry_status")
                    .selected_text(registry_status_label(&picker.registry_status))
                    .width(width)
                    .show_ui(ui, |ui| {
                        for (value, label) in [
                            ("active", "现行有效"),
                            ("abolished", "已废止"),
                            ("replaced", "被替代"),
                        ] {
                            ui.selectable_value(
                                &mut picker.registry_status,
                                value.to_string(),
                                label,
                            );
                        }
                    });
                ui.end_row();

                if picker.registry_status == "replaced" {
                    ui.label("替代文件");
                    ui.add(theme::field(
                        &mut picker.registry_replaced_by,
                        "新文件名称或文号",
                        width,
                    ));
                    ui.end_row();
                }

                ui.label("生效日期");
                ui.add(
                    egui::TextEdit::singleline(&mut picker.registry_effective_date)
                        .hint_text("可空，YYYY-MM-DD")
                        .desired_width(width),
                );
                ui.end_row();

                ui.label("废止日期");
                ui.add(
                    egui::TextEdit::singleline(&mut picker.registry_abolished_date)
                        .hint_text("可空，YYYY-MM-DD")
                        .desired_width(width),
                );
                ui.end_row();
            }
        });
    if picker.view == View::Manual {
        ui.add_space(4.0);
        ui.checkbox(&mut picker.register, "存入公文登记簿，其他文稿也能直接选用");
    }
}

fn footer_ui(
    ui: &mut egui::Ui,
    picker: &ReferencePicker,
    editable: bool,
    actions: &mut Vec<Action>,
) {
    ui.add_space(14.0);
    theme::hairline(ui);
    ui.add_space(10.0);
    let registry = matches!(picker.view, View::EditRegistry(_));
    let (label, empty) = match picker.view {
        View::EditRegistry(_) => ("登记为", "填写名称后在这里预览"),
        View::Manual => ("将插入", "填写名称后在这里预览"),
        _ => ("将插入", "在列表里选一份文件"),
    };
    theme::caption(ui, label);
    let preview = picker.preview();
    match &preview {
        Some(text) => {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .font(egui::FontId::new(
                            17.0,
                            theme::official_family(theme::FONT_FANGSONG),
                        ))
                        .color(theme::text()),
                )
                .wrap(),
            );
        }
        None => {
            ui.label(egui::RichText::new(empty).color(theme::text_muted()));
        }
    }
    let note = match picker.view {
        View::Browse => picker
            .chosen
            .map(|index| picker.index.sources[index].note.as_str()),
        View::EditRegistry(_) => Some("更正后，引用了旧写法的文稿会提示更新，确认后才改正文。"),
        _ => None,
    };
    if let Some(note) = note {
        ui.add_space(2.0);
        theme::caption(ui, note);
    }
    if let Some(error) = &picker.error {
        ui.add_space(4.0);
        ui.colored_label(theme::danger(), error);
    }
    ui.add_space(14.0);
    let (primary, icon) = if registry {
        ("保存登记", theme::Icon::Save)
    } else if picker.selection.is_empty() {
        ("插入", theme::Icon::FileText)
    } else {
        ("替换选中文字", theme::Icon::Replace)
    };
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let enabled = preview.is_some() && (editable || registry);
            if theme::primary_icon_button_enabled(ui, enabled, icon, primary).clicked() {
                actions.push(Action::Commit);
            }
            // 更正登记是二级步骤，次按钮退回列表；其余关闭弹窗。
            if registry {
                if ui.button("返回").clicked() {
                    actions.push(Action::Back);
                }
            } else if ui.button("取消").clicked() {
                actions.push(Action::Close);
            }
        });
    });
}

fn current_ui(
    ui: &mut egui::Ui,
    picker: &ReferencePicker,
    groups: &[Group],
    editable: bool,
    actions: &mut Vec<Action>,
) {
    if groups.is_empty() {
        ui.allocate_ui(egui::vec2(WIDTH, 150.0), |ui| {
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new(
                        "正文里还没有公文引用。\n直接写《名称》（发文字号）就能识别，\
                         也可以到「选择来文」里选一份插入。",
                    )
                    .color(theme::text_muted()),
                );
            });
        });
    } else {
        let nonstandard = groups
            .iter()
            .flat_map(|group| {
                let text = group.text();
                group
                    .nonstandard
                    .iter()
                    .map(move |range| (range.clone(), text.clone()))
            })
            .collect::<Vec<_>>();
        let unregistered = groups
            .iter()
            .filter(|group| group.status == Match::Unregistered && !group.number.is_empty())
            .map(|group| (group.title.clone(), group.number.clone()))
            .collect::<Vec<_>>();
        if editable && (nonstandard.len() > 1 || unregistered.len() > 1) {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if unregistered.len() > 1
                        && ui
                            .add(egui::Link::new(small(&format!(
                                "全部登记（{}）",
                                unregistered.len()
                            ))))
                            .clicked()
                    {
                        actions.push(Action::Register(unregistered.clone()));
                    }
                    if nonstandard.len() > 1
                        && ui
                            .add(egui::Link::new(small(&format!(
                                "全部改为规范写法（{}）",
                                nonstandard.len()
                            ))))
                            .clicked()
                    {
                        actions.push(Action::Rewrite(nonstandard.clone(), "规范"));
                    }
                });
            });
            ui.add_space(4.0);
        }
        list_frame().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("current_references")
                .auto_shrink([false, true])
                .max_height(340.0)
                .show(ui, |ui| {
                    for (index, group) in groups.iter().enumerate() {
                        if index > 0 {
                            theme::hairline(ui);
                        }
                        ui.push_id(index, |ui| {
                            current_row(ui, picker, group, editable, actions);
                        });
                    }
                });
        });
    }
    if let Some(error) = &picker.error {
        ui.add_space(6.0);
        ui.colored_label(theme::danger(), error);
    }
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("关闭").clicked() {
                actions.push(Action::Close);
            }
        });
    });
}

/// 「本篇引用」的一行：引用文字、来源标签、出现处数、定位 / 再次插入；
/// 有要处理的问题才多一行说明和操作。
fn current_row(
    ui: &mut egui::Ui,
    picker: &ReferencePicker,
    group: &Group,
    editable: bool,
    actions: &mut Vec<Action>,
) {
    let text = group.text();
    let source = picker.index.source(group.status);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if editable
                && theme::icon_button(ui, theme::Icon::FileText, "在光标处再次插入").clicked()
            {
                actions.push(Action::Insert(text.clone()));
            }
            if theme::icon_button(ui, theme::Icon::TextSearch, "定位到正文").clicked() {
                actions.push(Action::Locate(
                    group
                        .ranges
                        .iter()
                        .find(|range| range.start > picker.selection.start)
                        .or_else(|| group.ranges.first())
                        .cloned()
                        .unwrap_or_default(),
                ));
            }
            ui.add_space(6.0);
            theme::caption(ui, &format!("{} 处", group.ranges.len()));
            ui.add_space(6.0);
            let (label, fg, bg) = match group.status {
                Match::Exact(_) => (
                    source.map_or("", |source| source.origin.as_str()),
                    theme::text_soft(),
                    theme::surface_sunk(),
                ),
                Match::Outdated(_) => ("来源已变", theme::warn(), theme::warn_soft()),
                Match::Differs(_) => ("与来源不一致", theme::warn(), theme::warn_soft()),
                Match::Unregistered => ("未登记", theme::text_muted(), theme::surface_sunk()),
            };
            theme::chip(ui, label, fg, bg);
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(&text).truncate());
            });
        });
    });
    // 每条问题一行：说明文字 + 一个操作。
    let mut problems: Vec<(String, &str, Action, bool)> = Vec::new();
    if !group.nonstandard.is_empty() {
        problems.push((
            format!("有 {} 处写法不规范", group.nonstandard.len()),
            "改为规范写法",
            Action::Rewrite(
                group
                    .nonstandard
                    .iter()
                    .map(|range| (range.clone(), text.clone()))
                    .collect(),
                "规范",
            ),
            true,
        ));
    }
    if let (Some(source), Match::Outdated(_) | Match::Differs(_)) = (source, group.status) {
        let lead = if matches!(group.status, Match::Outdated(_)) {
            "登记已更正为"
        } else {
            "来源为"
        };
        problems.push((
            format!("{lead} {}", source.text()),
            "改为来源写法",
            Action::Rewrite(
                group
                    .ranges
                    .iter()
                    .map(|range| (range.clone(), source.text()))
                    .collect(),
                "更新",
            ),
            true,
        ));
    }
    if group.status == Match::Unregistered && !group.number.is_empty() {
        problems.push((
            "稿件库和公文登记簿里都没有".into(),
            "登记",
            Action::Register(vec![(group.title.clone(), group.number.clone())]),
            false,
        ));
    }
    if let Some(source) = source
        && let Some(notice) = source.effectiveness.as_deref()
        && let SourceKey::Registry(id) = source.key
    {
        problems.push((
            format!("登记簿提示：{notice}"),
            "编辑登记",
            Action::EditRegistry(id),
            false,
        ));
    }
    let open = match source.map(|source| source.key) {
        Some(SourceKey::Manuscript(id)) => Some(id),
        _ => None,
    };
    for (index, (message, label, action, warning)) in problems.into_iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(6.0);
            let color = if warning {
                theme::warn()
            } else {
                theme::text_muted()
            };
            ui.label(small(&message).color(color));
            if editable && ui.add(egui::Link::new(small(label))).clicked() {
                actions.push(action);
            }
            if index == 0
                && let Some(id) = open
                && ui.add(egui::Link::new(small("打开来源"))).clicked()
            {
                actions.push(Action::OpenSource(id));
            }
        });
    }
    ui.add_space(4.0);
}

/// 候选列表的一行：整行可点，只显示插入后的样子，登记簿的条目右侧标出来。
fn source_row(
    ui: &mut egui::Ui,
    selected: bool,
    title: &str,
    number: &str,
    tag: Option<&str>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_HEIGHT),
        egui::Sense::click(),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let fill = if selected {
        theme::accent_soft()
    } else if response.hovered() {
        theme::surface_hover()
    } else {
        egui::Color32::TRANSPARENT
    };
    painter.rect_filled(rect, theme::chrome_radius(6), fill);
    if selected {
        let bar = egui::Rect::from_min_size(
            rect.min + egui::vec2(0.0, 6.0),
            egui::vec2(3.0, rect.height() - 12.0),
        );
        painter.rect_filled(bar, 1.5, theme::accent());
    }
    let mut right = rect.right() - 10.0;
    if let Some(tag) = tag {
        let galley = painter.layout_no_wrap(
            tag.to_owned(),
            egui::FontId::proportional(theme::font_sizes::SMALL),
            theme::text_muted(),
        );
        right -= galley.size().x;
        painter.galley(
            egui::pos2(right, rect.center().y - galley.size().y / 2.0),
            galley,
            theme::text_muted(),
        );
        right -= 12.0;
    }
    let font = egui::FontId::proportional(theme::font_sizes::BODY);
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &format!("《{title}》"),
        0.0,
        egui::TextFormat::simple(font.clone(), theme::text()),
    );
    if !number.is_empty() {
        job.append(
            &format!("（{number}）"),
            0.0,
            egui::TextFormat::simple(font, theme::text_muted()),
        );
    }
    let left = rect.left() + 12.0;
    job.wrap = egui::text::TextWrapping {
        max_width: (right - left).max(0.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = painter.layout_job(job);
    let elided = galley.elided;
    painter.galley(
        egui::pos2(left, rect.center().y - galley.size().y / 2.0),
        galley,
        theme::text(),
    );
    if elided {
        return response.on_hover_text(document_reference::display(title, number));
    }
    response
}

/// 可引用的文件：登记簿在前（专为引用而登记），稿件按已发布 / 已归档优先。
fn load_sources(store: &mut ManuscriptStore, own: Option<i64>) -> anyhow::Result<Vec<Source>> {
    let mut sources = store
        .list_registry()?
        .into_iter()
        .map(|document| {
            let effectiveness = document.effectiveness_notice();
            Source {
                key: SourceKey::Registry(document.id),
                title: document.title,
                number: document.number,
                origin: "登记簿".into(),
                note: "取自公文登记簿".into(),
                aliases: document.aliases,
                effectiveness,
            }
        })
        .collect::<Vec<_>>();
    let mut manuscripts = Vec::new();
    // 活稿、最新提交版与版本内容一次联表取齐，逐行转换后立即释放正文。
    store.for_each_citation_source_row(own, |row| {
        let formal = matches!(
            row.status,
            ManuscriptStatus::Published | ManuscriptStatus::Archived
        );
        if let Some(source) = source_from_row(row)? {
            manuscripts.push((!formal, source));
        }
        Ok(true)
    })?;
    manuscripts.sort_by_key(|(draft, _)| *draft);
    sources.extend(manuscripts.into_iter().map(|(_, source)| source));
    Ok(sources)
}

/// 稿件作为来源：默认取最新提交版，没有提交版时取工作稿并说明。
#[cfg(test)]
fn manuscript_source(store: &mut ManuscriptStore, id: i64) -> anyhow::Result<Option<Source>> {
    match store.citation_source_row(id)? {
        Some(row) => source_from_row(row),
        None => Ok(None),
    }
}

fn source_from_row(row: crate::manuscript::CitationSourceRow) -> anyhow::Result<Option<Source>> {
    let live: DraftInput = serde_json::from_str(&row.snapshot_json).context("稿件快照数据损坏")?;
    let (input, markdown, origin, note) = if let Some(number) = row.latest_revision {
        let version_json = row
            .version_snapshot_json
            .as_deref()
            .filter(|_| row.version_number == Some(number))
            .ok_or_else(|| anyhow!("来源版本已不存在"))?;
        let version_snapshot: DraftInput =
            serde_json::from_str(version_json).context("版本快照数据损坏")?;
        let version_markdown = row.version_content_markdown.unwrap_or_default();
        let changed = version_snapshot != live || version_markdown != row.content_markdown;
        (
            version_snapshot,
            version_markdown,
            format!("稿件 v{number}"),
            format!(
                "取自最新提交版 v{number}{}",
                if changed {
                    "；来源有未提交修改，本次不采用"
                } else {
                    ""
                }
            ),
        )
    } else {
        (
            live,
            row.content_markdown,
            "稿件 工作稿".into(),
            "尚无提交版本：取当前工作稿的名称与文号".into(),
        )
    };
    let title = document_reference::clean_title(&export::plain_text(&export::document_title(
        &input, &markdown,
    )));
    if title.is_empty() {
        return Ok(None);
    }
    Ok(Some(Source {
        key: SourceKey::Manuscript(row.id),
        title,
        number: reference_number(&input),
        origin,
        note,
        aliases: Vec::new(),
        effectiveness: None,
    }))
}

fn reference_number(input: &crate::models::DraftInput) -> String {
    if !input.kind.has_document_number() {
        return String::new();
    }
    let (code, year, serial) = export::element_display::number_display_parts(input);
    if code.is_empty() || year.is_empty() || serial.is_empty() {
        String::new()
    } else {
        document_reference::normalize_number(&format!("{code}〔{year}〕{serial}号"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manuscript::{ManuscriptStore, ManuscriptUpdate, NewManuscript};
    use crate::models::{DraftInput, TemplateKind, TemplateProfile};
    use egui_kittest::kittest::Queryable;

    fn source(key: SourceKey, title: &str, number: &str, aliases: &[(&str, &str)]) -> Source {
        Source {
            key,
            title: title.into(),
            number: number.into(),
            origin: String::new(),
            note: String::new(),
            aliases: aliases
                .iter()
                .map(|(title, number)| ((*title).into(), (*number).into()))
                .collect(),
            effectiveness: None,
        }
    }

    #[test]
    fn citations_group_and_match_sources_by_number_then_title() {
        let sources = vec![
            source(
                SourceKey::Registry(1),
                "关于调整安全检查的函",
                "某办函〔2026〕13号",
                &[("关于开展安全检查的函", "某办函〔2026〕12号")],
            ),
            source(
                SourceKey::Manuscript(7),
                "建设实施方案",
                "项办函〔2026〕56号",
                &[],
            ),
            source(SourceKey::Manuscript(8), "关于报请审定的请示", "", &[]),
        ];
        let index = CitationIndex {
            revision: CitationIndex::sources_revision(&sources),
            sources,
        };
        let markdown = "根据《建设实施方案》（项办函〔2026〕56号）和《建设实施方案》(项办函[2026]56号)，\
                        参照《关于开展安全检查的函》（某办函〔2026〕12号）、\
                        《建设方案》（项办函〔2026〕56号）、《新来文》（某局函〔2026〕1号），\
                        报《关于报请审定的请示》，学习《保守国家秘密法》。";
        let groups = index.groups(markdown);
        let find = |text: &str| {
            groups
                .iter()
                .find(|group| group.text() == text)
                .unwrap_or_else(|| panic!("缺少 {text}"))
        };
        assert_eq!(groups.len(), 5, "法律名称不认作引用");
        let plan = find("《建设实施方案》（项办函〔2026〕56号）");
        assert_eq!(plan.ranges.len(), 2);
        assert_eq!(plan.nonstandard.len(), 1);
        assert_eq!(plan.status, Match::Exact(1));
        assert_eq!(
            find("《关于开展安全检查的函》（某办函〔2026〕12号）").status,
            Match::Outdated(0)
        );
        assert_eq!(
            find("《建设方案》（项办函〔2026〕56号）").status,
            Match::Differs(1)
        );
        assert_eq!(
            find("《新来文》（某局函〔2026〕1号）").status,
            Match::Unregistered
        );
        assert_eq!(find("《关于报请审定的请示》").status, Match::Exact(2));
        // 有问题的排前面，一致且规范的排最后。
        let last = groups.last().unwrap();
        assert!(last.nonstandard.is_empty());
        assert!(matches!(last.status, Match::Exact(_)));
    }

    #[test]
    fn manuscript_source_uses_committed_version_and_explicit_working_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ManuscriptStore::open(&dir.path().join("source.db")).unwrap();
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            profile: TemplateProfile::for_kind(TemplateKind::OfficialLetter),
            ..Default::default()
        };
        input.profile.department_code = "某办函".into();
        input.profile.document_year = "2026".into();
        input.profile.document_number = "12".into();
        let markdown = "# 关于开展检查的函\n\n正文。";
        let id = store
            .create(
                &NewManuscript {
                    snapshot: input.clone(),
                    content_markdown: markdown.into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let working = manuscript_source(&mut store, id).unwrap().unwrap();
        assert_eq!(working.text(), "《关于开展检查的函》（某办函〔2026〕12号）");
        assert!(working.note.contains("工作稿"));
        store
            .commit_manuscript_version(id, "提交", "", &input, markdown, "")
            .unwrap();
        input.profile.document_number = "13".into();
        store
            .update(
                id,
                &ManuscriptUpdate {
                    snapshot: input.clone(),
                    content_markdown: "# 关于调整检查的函\n\n修改。".into(),
                    notes: String::new(),
                },
            )
            .unwrap();
        let committed = manuscript_source(&mut store, id).unwrap().unwrap();
        assert_eq!(committed.text(), working.text());
        assert_eq!(committed.origin, "稿件 v1");
        assert!(committed.note.contains("未提交修改"));
        let latest = store.get(id).unwrap().unwrap();
        store
            .commit_manuscript_version(
                id,
                "再提交",
                "",
                &latest.snapshot,
                &latest.content_markdown,
                "",
            )
            .unwrap();
        let updated = manuscript_source(&mut store, id).unwrap().unwrap();
        assert_eq!(updated.text(), "《关于调整检查的函》（某办函〔2026〕13号）");

        input.kind = TemplateKind::WhitePaper;
        input.profile = TemplateProfile::for_kind(input.kind);
        let no_number_id = store
            .create(
                &NewManuscript {
                    snapshot: input,
                    content_markdown: "# 关于报请审定的请示\n\n正文。".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let no_number = manuscript_source(&mut store, no_number_id)
            .unwrap()
            .unwrap();
        assert_eq!(no_number.text(), "《关于报请审定的请示》");
    }

    #[test]
    fn load_sources_batches_manuscripts_and_excludes_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ManuscriptStore::open(&dir.path().join("bulk.db")).unwrap();
        let input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            profile: TemplateProfile::for_kind(TemplateKind::OfficialLetter),
            ..Default::default()
        };
        let markdown = "# 关于测试批量来源的函\n\n正文。";
        let own = store
            .create(
                &NewManuscript {
                    snapshot: input.clone(),
                    content_markdown: "# 自己\n\n不进入来源。".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let other = store
            .create(
                &NewManuscript {
                    snapshot: input.clone(),
                    content_markdown: markdown.into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        store
            .commit_manuscript_version(other, "提交", "", &input, markdown, "")
            .unwrap();
        let sources = load_sources(&mut store, Some(own)).unwrap();
        assert_eq!(sources.len(), 1, "只加载非自身稿件");
        assert_eq!(sources[0].key, SourceKey::Manuscript(other));
        assert_eq!(sources[0].origin, "稿件 v1");
        assert_eq!(sources[0].text(), "《关于测试批量来源的函》");
    }

    struct PickerHarness {
        ctx: egui::Context,
        doc: crate::draft_page::DraftSession,
        config: crate::models::AppConfig,
        store: ManuscriptStore,
        sender: std::sync::mpsc::Sender<crate::app::WorkerResult>,
        _rx: std::sync::mpsc::Receiver<crate::app::WorkerResult>,
        status: String,
        version_switch: Option<crate::app::VersionSwitchPrompt>,
        revert_confirm: Option<(i64, i64)>,
        metrics: crate::metrics::Metrics,
        actions: Vec<crate::app::DraftAction>,
        export_links: crate::draft_page::ExportLinks,
    }

    impl PickerHarness {
        fn new(markdown: &str) -> Self {
            let config = crate::models::AppConfig::default();
            let doc =
                crate::draft_page::DraftSession::with_markdown(1, &config, markdown.to_string());
            let store = ManuscriptStore::open(std::path::Path::new(":memory:")).unwrap();
            let (sender, _rx) = std::sync::mpsc::channel();
            Self {
                ctx: egui::Context::default(),
                doc,
                config,
                store,
                sender,
                _rx,
                status: String::new(),
                version_switch: None,
                revert_confirm: None,
                metrics: crate::metrics::Metrics::default(),
                actions: Vec::new(),
                export_links: crate::draft_page::ExportLinks::default(),
            }
        }

        fn page(&mut self) -> DraftPage<'_> {
            DraftPage {
                doc: &mut self.doc,
                config: &mut self.config,
                store: Some(&mut self.store),
                sender: &self.sender,
                status: &mut self.status,
                version_switch: &mut self.version_switch,
                revert_confirm: &mut self.revert_confirm,
                metrics: &mut self.metrics,
                actions: &mut self.actions,
                export_links: &mut self.export_links,
            }
        }

        /// 打开引用面板并把弹窗切到「本篇引用」，返回冻结的弹窗状态。
        fn open_current_picker(&mut self) -> ReferencePicker {
            let ctx = self.ctx.clone();
            {
                let mut page = self.page();
                page.open_reference_picker(&ctx);
            }
            let mut picker = self.doc.reference_picker.take().expect("弹窗已打开");
            picker.view = View::Current;
            picker
        }
    }

    const NONSTANDARD_MARKDOWN: &str = "根据《建设实施方案》(项办函[2026]56号) 执行。";

    fn assert_insert_and_rewrite_rejected(h: &mut PickerHarness) {
        let ctx = h.ctx.clone();
        let mut picker = h.open_current_picker();
        let body_before = h.doc.generated_markdown.clone();
        let baseline_before = picker.baseline.clone();

        let insert_err = h
            .page()
            .insert_reference(&ctx, &picker, "插入内容")
            .expect_err("只读或 AI 工作区视图必须拒绝插入引用");
        assert!(
            insert_err.to_string().contains("不能修改正文"),
            "错误原因要说明不能修改正文：{insert_err:#}"
        );

        let start = body_before.find("项办函[2026]56号").unwrap();
        let end = start + "项办函[2026]56号".len();
        let rewrite_err = h
            .page()
            .rewrite_references(&ctx, &mut picker, vec![(start..end, "新文号".into())])
            .expect_err("只读或 AI 工作区视图必须拒绝改写引用");
        assert!(
            rewrite_err.to_string().contains("不能修改正文"),
            "错误原因要说明不能修改正文：{rewrite_err:#}"
        );

        assert_eq!(h.doc.generated_markdown, body_before, "正文一个字都不能变");
        assert_eq!(picker.baseline, baseline_before, "冻结基线不能被改写");
        assert!(h.doc.pending_source_jump.is_none(), "不能产生光标跳转");
        assert!(h.actions.is_empty(), "不能向后端推送正文修改动作");
    }

    #[test]
    fn published_and_archived_reference_body_writes_rejected_everywhere() {
        use crate::test_support::harness_ui_state;

        for status in [ManuscriptStatus::Published, ManuscriptStatus::Archived] {
            let mut h = PickerHarness::new(NONSTANDARD_MARKDOWN);
            h.doc.manuscript_id = Some(9);
            h.doc.record_status = status;
            assert!(h.doc.read_only() && !h.doc.can_edit_body());
            assert_insert_and_rewrite_rejected(&mut h);

            // 主按钮路径同样被拒：Browse / Manual 走 commit_reference。
            {
                let ctx = h.ctx.clone();
                let mut browse = h.open_current_picker();
                browse.view = View::Browse;
                browse.chosen = Some(0);
                browse.index.sources.push(source(
                    SourceKey::Registry(1),
                    "建设实施方案",
                    "项办函〔2026〕56号",
                    &[],
                ));
                let can_edit = h.doc.can_edit_body();
                let err = h
                    .page()
                    .commit_reference(&ctx, &mut browse, can_edit)
                    .expect_err("只读稿 Browse 主按钮不能插入");
                assert!(err.to_string().contains("不能插入引用"));

                browse.view = View::Manual;
                browse.title = "建设实施方案".into();
                browse.number = "项办函〔2026〕56号".into();
                let before_count = h.store.list_registry().unwrap().len();
                let can_edit = h.doc.can_edit_body();
                let err = h
                    .page()
                    .commit_reference(&ctx, &mut browse, can_edit)
                    .expect_err("只读稿 Manual 主按钮不能插入");
                assert!(err.to_string().contains("不能插入引用"));
                assert_eq!(
                    h.store.list_registry().unwrap().len(),
                    before_count,
                    "手动插入被拒时也不能顺手污染登记簿"
                );
                assert_eq!(h.doc.generated_markdown, NONSTANDARD_MARKDOWN);
            }

            // 界面层：「本篇引用」不给出改写正文链接；「更正登记」仍可用且能保存。
            let picker = h.open_current_picker();
            h.doc.reference_picker = Some(picker);
            let mut harness = harness_ui_state(
                |ui, h: &mut PickerHarness| {
                    h.page().reference_picker_modal(ui.ctx());
                },
                h,
            );
            harness.run();
            assert!(
                harness.query_by_label("改为规范写法").is_none(),
                "只读稿「本篇引用」不能出现「改为规范写法」入口"
            );
        }
    }

    #[test]
    fn read_only_reference_registry_maintenance_still_works() {
        use crate::test_support::harness_ui_state;

        let mut h = PickerHarness::new(NONSTANDARD_MARKDOWN);
        h.doc.manuscript_id = Some(9);
        h.doc.record_status = ManuscriptStatus::Published;
        let reg = h
            .store
            .register_document("建设实施方案", "项办函〔2026〕56号", false)
            .unwrap();

        let mut picker = h.open_current_picker();
        picker.view = View::EditRegistry(reg.id);
        picker.fill_form("更正后的方案名称", "项办函〔2026〕56号", false);
        picker.registry_status = "active".into();
        h.doc.reference_picker = Some(picker);

        let mut harness = harness_ui_state(
            |ui, h: &mut PickerHarness| {
                h.page().reference_picker_modal(ui.ctx());
            },
            h,
        );
        harness.run();
        harness.get_by_label("保存登记").click();
        harness.run();

        let updated = harness
            .state()
            .store
            .get_registered(reg.id)
            .unwrap()
            .expect("登记仍存在");
        assert_eq!(
            updated.title, "更正后的方案名称",
            "只读稿仍可更正公文登记簿"
        );
        assert_eq!(
            harness.state().doc.generated_markdown,
            NONSTANDARD_MARKDOWN,
            "更正登记不能顺带改正文"
        );
    }

    #[cfg(feature = "ai-workbench")]
    #[test]
    fn ai_workspace_view_blocks_reference_body_writes_but_allows_after_return() {
        use crate::test_support::harness_ui_state;

        let mut h = PickerHarness::new(NONSTANDARD_MARKDOWN);
        h.doc.manuscript_id = Some(9);
        h.doc.record_status = ManuscriptStatus::Draft;
        h.doc.ai_panel.workspace_view = Some(1);
        assert!(!h.doc.read_only(), "AI 工作区视图不等于整稿只读");
        assert!(!h.doc.can_edit_body(), "但 AI 工作区视图不能写正文");
        assert_insert_and_rewrite_rejected(&mut h);

        // 界面层：AI 工作区视图下「本篇引用」不给出改写正文入口。
        let picker = h.open_current_picker();
        h.doc.reference_picker = Some(picker);
        let mut harness = harness_ui_state(
            |ui, h: &mut PickerHarness| {
                h.page().reference_picker_modal(ui.ctx());
            },
            h,
        );
        harness.run();
        assert!(
            harness.query_by_label("改为规范写法").is_none(),
            "AI 工作区视图下「改为规范写法」入口隐藏"
        );
        assert_eq!(harness.state().doc.generated_markdown, NONSTANDARD_MARKDOWN);

        // 切回正文视图后恢复可编辑，同一篇稿的引用改写入口重新出现。
        {
            let h = harness.state_mut();
            h.doc.ai_panel.workspace_view = None;
            let picker = h.open_current_picker();
            h.doc.reference_picker = Some(picker);
        }
        harness.run();
        assert!(
            harness.query_by_label("改为规范写法").is_some(),
            "回到正文视图后「改为规范写法」入口恢复"
        );
    }
}
