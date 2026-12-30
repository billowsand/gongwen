//! 起草页的「版本对照」模式：可编辑稿件走可还原 diff；已发布 / 归档稿件委托给
//! `version_pair_view`，与稿件管理共用只读历史版本对照。
//!
//! 可编辑路径沿用两层 diff：左栏是 Markdown 源码代码 diff（`diff::manuscript_diff`）与
//! `diff_editor`，右栏把视觉 diff 引擎产出的带哨兵 Markdown 交给 `preview::official_preview`。
//! 左栏代码 diff 首次同步建块（进入当帧即可操作），后续编辑与右栏花脸稿合并为同一后台任务
//! 防抖重算，正文/要素/基准版任一变了旧结果一律丢弃；历史版本不可变，
//! 由共享组件按版本对同步计算并缓存。
//!
//! 两栏只通过源码字节范围互相定位（`version_link::ChangeLinks`）：点击互跳、
//! 悬停高亮、统一的上一处 / 下一处（F7 / Shift+F7）。

use super::diff_editor::{self, DiffEditorInput};
use super::diff_hunks;
use crate::app::{DocJob, VersionTarget, WorkerResult, summarize, truncate, version_hover};
use crate::diff;
use crate::diff_view;
use crate::draft_page::DraftPage;
use crate::models::DraftInput;
use crate::preview;
use crate::redline::{self, RedlineFormats};
use crate::theme;
use crate::units::UnitDisplay;
use crate::version_link::{ChangeLinks, line_range, line_starts};
use eframe::egui;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::thread;
use std::time::Duration;

/// 花脸稿重算的防抖：停手这么久之后才发后台任务。
const REDLINE_DEBOUNCE: f64 = 0.15;

/// 右栏预览要画的花脸稿，连同联动表。
pub(crate) struct RedlineView {
    pub(crate) doc: redline::RedlineDoc,
    pub(crate) links: ChangeLinks,
    /// 这份花脸稿对应的正文哈希；与当前正文不符说明它已过期，后台正在重算。
    pub(crate) hash: u64,
}

/// 对照基准：换稿件 / 换基准版时从库里取一次，之后每帧不再读库。
pub(crate) struct Baseline {
    id: i64,
    number: i64,
    pub(crate) snapshot: diff::ContentSnapshot,
    /// 当前稿件的备注（备注不在起草页里改，取一次即可）。
    notes: String,
}

impl Baseline {
    /// `(稿件, 基准版)`：后台花脸稿据此判断是不是对着当前基准算的。
    fn key(&self) -> (i64, i64) {
        (self.id, self.number)
    }
}

/// 一帧里两栏交互收集下来、等借用结束后再落地的动作。
#[derive(Default)]
struct Actions {
    pick_base: Option<i64>,
    revert_all: bool,
    revert_hunk: Option<usize>,
    export: Option<RedlineFormats>,
    print_preview: bool,
}

/// 正文哈希：代码 diff 与花脸稿都按它判断是否过期。
fn text_hash(text: &str) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn draft_hash_of(draft: &DraftInput) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    serde_json::to_string(draft)
        .unwrap_or_default()
        .hash(&mut hasher);
    hasher.finish()
}

/// 后台一次算好的「代码 diff + 变更块 + 花脸稿」：三者同源，一起落地才不会左右两栏错位。
#[derive(Clone)]
pub(crate) struct DraftDiffPayload {
    pub(crate) base: (i64, i64),
    pub(crate) hash: u64,
    pub(crate) draft_hash: u64,
    pub(crate) report: Box<diff::ManuscriptDiff>,
    pub(crate) hunks: Vec<super::diff_hunks::Hunk>,
    pub(crate) doc: Box<redline::RedlineDoc>,
}

/// 版本对缓存键里「工作区新侧」的内容哈希：正文 + 文档要素 + 备注，
/// 任一变了哈希就变，缓存自然失效。
fn pair_content_hash(input: &DraftInput, markdown: &str, notes: &str) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    markdown.hash(&mut hasher);
    serde_json::to_string(input).ok().hash(&mut hasher);
    notes.hash(&mut hasher);
    hasher.finish()
}

/// 新文本第 `line` 行（0 基）行首的字节位置。
fn line_offset(text: &str, line: usize) -> usize {
    line_starts(text).get(line).copied().unwrap_or(text.len())
}

impl super::DraftDiffState {
    /// 后台算好的代码 diff 与花脸稿一起回来：只收与当前基准版、正文和要素都对得上的那一份，
    /// 过期的直接丢。任务在途时换了基准版而正文没动，正文哈希照样对得上，
    /// 不核对基准版就会把旧基准的结果收下，而且之后哈希一致、再不重算。
    pub(crate) fn accept_draft_diff(
        &mut self,
        payload: DraftDiffPayload,
        current_markdown: &str,
        current_draft: &DraftInput,
    ) {
        if self.redline_in_flight == Some((payload.base, payload.hash)) {
            self.redline_in_flight = None;
        }
        if self.baseline.as_ref().map(Baseline::key) != Some(payload.base)
            || text_hash(current_markdown) != payload.hash
            || draft_hash_of(current_draft) != payload.draft_hash
        {
            return;
        }
        let was_first_redline = self.redline.is_none();
        let Some(baseline) = self.baseline.as_ref() else {
            return;
        };
        let links = ChangeLinks::new(
            &payload.report.body,
            &baseline.snapshot.content_markdown,
            &payload.doc.spans,
        );
        self.hunks = payload.hunks;
        self.cache = Some((payload.hash, *payload.report));
        self.text_hash = payload.hash;
        self.last_draft = Some(current_draft.clone());
        self.redline = Some(RedlineView {
            doc: *payload.doc,
            links,
            hash: payload.hash,
        });
        self.redline_wait = None;
        if was_first_redline {
            self.preview_target = None;
            self.preview_hover = None;
        }
    }

    /// 第 `change` 处逐行变更属于哪个可编辑变更块。
    fn unit_of_change(&self, change: usize) -> Option<usize> {
        self.hunks
            .iter()
            .position(|hunk| hunk.changes.contains(&change))
    }

    /// 可编辑变更块在花脸稿里的范围（右栏锚点）。
    fn marked_of_unit(&self, unit: usize) -> Option<Range<usize>> {
        let view = self.redline.as_ref()?;
        let hunk = self.hunks.get(unit)?;
        hunk.changes
            .clone()
            .filter_map(|change| view.links.marked_range(change))
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
    }
}

/// 「导出花脸稿」下拉菜单：三处版本对照工具栏共用同一组导出格式项。
fn redline_export_menu(ui: &mut egui::Ui) -> Option<RedlineFormats> {
    let mut export = None;
    egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
        theme::Icon::FileDown,
        "导出花脸稿",
    ))
    .ui(ui, |ui| {
        for (icon, label, formats) in [
            (theme::Icon::FileTypePdf, "导出 PDF", (true, false)),
            (theme::Icon::FileTypeDoc, "导出 Word", (false, true)),
            (theme::Icon::Files, "两者都导", (true, true)),
        ] {
            if ui.add(theme::menu_item(icon, label)).clicked() {
                export = Some(RedlineFormats {
                    pdf: formats.0,
                    docx: formats.1,
                });
                ui.close();
            }
        }
    });
    export
}

impl DraftPage<'_> {
    /// 起草页的"版本对照"模式。
    pub(crate) fn version_diff_mode_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.doc.manuscript_id else {
            self.diff_placeholder(
                ui,
                "这篇稿件还没有保存到稿件库。先点“保存到稿件库”，再提交一个版本，才有可对照的基准。",
            );
            return;
        };
        let versions = self.draft_version_rows();
        if versions.is_empty() {
            self.diff_placeholder(
                ui,
                "这篇稿件还没有提交过版本。点“提交版本”固化第一版之后，这里会逐字标出后续修改。",
            );
            return;
        }
        let latest = versions.last().map_or(1, |row| row.version_number);
        // 基准默认跟着最新版走：提交一版之后对照自动以新版为基准，不用手动换选。
        let base = self
            .doc
            .draft_diff
            .base
            .filter(|number| versions.iter().any(|row| row.version_number == *number))
            .unwrap_or(latest);

        // —— 版本时间轴（可收起）：取代旧的右侧版本抽屉 ——
        // 行数据是纯函数算出来的（draft_page::timeline::timeline_rows），
        // 选择落在工作区时走原有路径，选历史版本走只读版本对组件。
        let rows = super::timeline::timeline_rows(
            &versions,
            self.doc.draft_diff.timeline.selected,
            self.doc.draft_diff.timeline.comparison,
            self.doc.draft_diff.timeline.fixed_baseline,
        );
        let mut expanded = self.doc.draft_diff.timeline.expanded;
        let mut picked = None;
        let mut loaded = None;
        let mut close_timeline = false;
        egui::Panel::left("version_diff_timeline")
            .default_size(210.0)
            .size_range(170.0..=340.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                right: 10,
                ..egui::Margin::ZERO
            }))
            .show_collapsible(ui, &mut expanded, |ui| {
                let outcome = self.timeline_ui(ui, base, &versions, &rows);
                picked = outcome.0;
                loaded = outcome.1;
                close_timeline = outcome.2;
            });
        if close_timeline {
            expanded = false;
        }
        self.doc.draft_diff.timeline.expanded = expanded;
        if let Some(target) = picked {
            self.doc.draft_diff.timeline.selected = target;
            ui.ctx().request_repaint();
        }
        if let Some(target) = loaded {
            self.request_version_switch(target);
        }
        // 选中的历史版本被删掉后，行数据会把它回落到工作区。
        if let super::timeline::TimelineTarget::Version(number) = rows.selected {
            self.history_version_pair_mode_ui(ui, id, number, &rows);
            return;
        }
        if self.doc.read_only() {
            self.read_only_version_pair_mode_ui(ui, id, base, &versions);
            return;
        }
        self.sync_draft_diff(ui.ctx(), id, base);

        let busy = self.doc.busy;
        let mut actions = Actions::default();
        let total = self.doc.draft_diff.hunks.len();
        let timeline_expanded = self.doc.draft_diff.timeline.expanded;

        // —— 统一导航：F7 下一处、Shift+F7 上一处，两栏一起跳 ——
        // 先认 Shift+F7：egui 的 `consume_key` 按「逻辑上匹配」比修饰键，不带 Shift
        // 的那一条也会吃掉 Shift+F7，先查它「上一处」就永远变成「下一处」。
        // 有模态盖着时不跳。
        let keys = crate::modal::takes_keys(ui);
        let (previous, next) = ui.input_mut(|input| {
            if !keys {
                return (false, false);
            }
            let previous = input.consume_key(egui::Modifiers::SHIFT, egui::Key::F7);
            (
                previous,
                !previous && input.consume_key(egui::Modifiers::NONE, egui::Key::F7),
            )
        });
        let mut step: Option<bool> = next.then_some(true).or(previous.then_some(false));

        // —— 工具栏 ——
        let state = &mut self.doc.draft_diff;
        let Some((_, report)) = state.cache.as_ref() else {
            return;
        };
        let report_total = report.total();
        ui.horizontal_wrapped(|ui| {
            if !timeline_expanded
                && theme::icon_button(ui, theme::Icon::PanelOpen, "展开版本时间轴").clicked()
            {
                state.timeline.expanded = true;
            }
            ui.label("基准");
            let label = |row: &crate::manuscript::VersionRow| {
                format!(
                    "v{} · {}{}",
                    row.version_number,
                    row.name,
                    if row.is_latest { " · 最新" } else { "" }
                )
            };
            let base_label = versions
                .iter()
                .find(|row| row.version_number == base)
                .map_or_else(|| format!("v{base}"), label);
            egui::ComboBox::from_id_salt("draft_diff_base")
                .selected_text(base_label)
                .width(200.0)
                .show_ui(ui, |ui| {
                    for row in versions.iter().rev() {
                        if ui
                            .selectable_label(row.version_number == base, label(row))
                            .on_hover_text(version_hover(row))
                            .clicked()
                        {
                            actions.pick_base = Some(row.version_number);
                        }
                    }
                })
                .response
                .on_hover_text("换成更早的版本，可以看到从那一版至今累计改了什么");
            ui.label("→");
            ui.strong("当前未提交");
            ui.separator();
            theme::chip(
                ui,
                &format!("共 {report_total} 处变更"),
                theme::accent(),
                theme::accent_soft(),
            );
            if total > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "第 {} / {total} 块",
                        state.view.focus().min(total - 1) + 1
                    ))
                    .color(theme::text_muted()),
                );
                if theme::icon_button(ui, theme::Icon::ChevronUp, "上一处（Shift+F7）").clicked() {
                    step = Some(false);
                }
                if theme::icon_button(ui, theme::Icon::ChevronDown, "下一处（F7）").clicked() {
                    step = Some(true);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(theme::icon_text_button(
                        theme::Icon::RotateCcw,
                        "回退到基准版",
                    ))
                    .on_hover_text("用基准版内容覆盖当前稿件内容（需二次确认）")
                    .clicked()
                {
                    actions.revert_all = true;
                }
                let has_marks = state
                    .redline
                    .as_ref()
                    .is_some_and(|view| !view.doc.is_empty());
                ui.add_enabled_ui(has_marks && !busy, |ui| {
                    if let Some(formats) = redline_export_menu(ui) {
                        actions.export = Some(formats);
                    }
                    if ui
                        .add(theme::icon_text_button(theme::Icon::Eye, "打印预览"))
                        .on_hover_text(
                            "在内置 PDF 查看器中打开（不自动送打印机；需要打印请在预览页点「打印」）；\
                             后台真编译 PDF，左右预览的换行与分页不保证与纸面逐行相同",
                        )
                        .clicked()
                    {
                        actions.print_preview = true;
                    }
                });
            });
        });
        ui.separator();
        if let Some(forward) = step {
            state.view.step(forward, total);
            state.preview_scroll = true;
            state.preview_target = None;
            if let Some(hunk) = state.hunks.get(state.view.focus()) {
                state.editor_jump =
                    Some(line_offset(&self.doc.generated_markdown, hunk.first_line()));
            }
        }

        // —— 左栏：要素变化 + 代码 diff（可编辑 / 只读）——
        let old_label = format!("v{base}");
        let focus = (total > 0).then(|| state.view.focus().min(total - 1));
        let hover_from_preview = state.preview_hover;
        let jump = state.editor_jump.take();
        let mut left_hover: Option<usize> = None;
        let mut editor = diff_editor::DiffEditorOutput::default();
        let editor_font_size = self.config.editor_font_size.clamp(
            crate::models::EDITOR_FONT_SIZE_MIN,
            crate::models::EDITOR_FONT_SIZE_MAX,
        );
        let research = self.doc.draft.kind.is_research();
        let editor_fonts = self.config.editor_fonts;
        let text = &mut self.doc.generated_markdown;
        let highlighter = &mut self.doc.highlighter;
        let state = &mut self.doc.draft_diff;
        egui::Panel::left("version_diff_code")
            .default_size(ui.available_width() * 0.45)
            .size_range(280.0..=1400.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                right: 8,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("version_diff_code_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let Some((_, report)) = state.cache.as_ref() else {
                            return;
                        };
                        if report.is_empty() {
                            ui.weak(format!("当前内容与 {old_label} 一致，没有差异。"));
                            ui.add_space(4.0);
                        }
                        if !report.fields.is_empty() {
                            egui::CollapsingHeader::new(format!(
                                "要素变化（{} 项）",
                                report.fields.len()
                            ))
                            .default_open(true)
                            .show(ui, |ui| {
                                diff_view::field_changes_table(
                                    ui,
                                    &report.fields,
                                    &old_label,
                                    "当前",
                                )
                            });
                            ui.add_space(4.0);
                        }
                        if let Some(notes) = &report.notes {
                            egui::CollapsingHeader::new("备注变化")
                                .default_open(false)
                                .show(ui, |ui| {
                                    diff_view::field_changes_table(
                                        ui,
                                        std::slice::from_ref(notes),
                                        &old_label,
                                        "当前",
                                    )
                                });
                            ui.add_space(4.0);
                        }
                        super::editor::bind_diff_editor(ui.ctx(), self.doc.key);
                        editor = diff_editor::diff_editor(
                            ui,
                            text,
                            highlighter,
                            DiffEditorInput {
                                hunks: &state.hunks,
                                focus,
                                highlight: hover_from_preview,
                                editable: true,
                                font_size: editor_font_size,
                                fonts: &editor_fonts,
                                research,
                            },
                        );
                        // 光标跳转必须在滚动区里做：它要把目标行滚进这块滚动区。
                        if let (Some(offset), Some(output)) = (jump, &editor.output) {
                            super::find::jump_to_source_in(
                                ui,
                                output,
                                text,
                                offset,
                                super::editor::diff_editor_id(),
                            );
                        }
                        left_hover = editor.hovered;
                    });
            });

        // 左栏的交互先落地：右栏本帧就能按新的焦点画锚点。
        if editor.changed {
            ui.ctx().request_repaint();
        }
        let cursor_moved =
            editor.cursor_line.is_some() && editor.cursor_line != state.editor_cursor_line;
        if editor.cursor_line.is_some() {
            state.editor_cursor_line = editor.cursor_line;
        }
        if cursor_moved && let Some(line) = editor.cursor_line {
            match state.hunks.iter().position(|hunk| hunk.touches_line(line)) {
                // 编辑器里光标所在的变更块就是当前焦点，右栏跟着滚过去。
                Some(hunk) if focus != Some(hunk) => {
                    state.view.set_focus(hunk, false);
                    state.preview_scroll = true;
                    state.preview_target = None;
                }
                Some(_) => {}
                // 光标落在没改动的行：右栏滚到同一段。花脸稿还没按当前正文重算好时
                // 源码偏移对不上，宁可不动。
                None if !editor.changed => {
                    let text = &self.doc.generated_markdown;
                    let target = state
                        .redline
                        .as_ref()
                        .filter(|view| view.hash == state.text_hash)
                        .zip(line_range(&line_starts(text), text, line + 1))
                        .and_then(|(view, source)| view.links.marked_for_new_source(&source));
                    // 刚在预览里点过这一段、光标是被带过来的：已经在视野里，不再滚。
                    let same = target
                        .as_ref()
                        .zip(state.preview_target.as_ref())
                        .is_some_and(|(target, current)| {
                            target.start < current.end && current.start < target.end
                        });
                    if target.is_some() && !same {
                        state.preview_target = target;
                        state.preview_scroll = true;
                    }
                }
                None => {}
            }
        }
        actions.revert_hunk = editor.revert;

        // —— 右栏：花脸稿预览 ——
        let focus = (total > 0).then(|| state.view.focus().min(total - 1));
        // 锚点优先级：左栏悬停 > 点过的未改动块 > 当前焦点。
        let anchor = left_hover
            .and_then(|unit| state.marked_of_unit(unit))
            .or_else(|| state.preview_target.clone())
            .or_else(|| focus.and_then(|unit| state.marked_of_unit(unit)));
        let scroll = std::mem::take(&mut state.preview_scroll) && left_hover.is_none();
        let Some(view) = state.redline.as_ref() else {
            // 首次花脸稿在后台生成中：给出轻量占位并持续排帧，不阻塞左栏编辑。
            ui.ctx().request_repaint_after(Duration::from_millis(60));
            ui.label("正在生成花脸稿…");
            return;
        };
        let display = UnitDisplay::new(&self.config.vocabulary);
        let mut output = None;
        let mut hovered = None;
        let freeze = &mut state.preview_freeze;
        let landscape = self.doc.draft.landscape();
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("version_diff_preview_scroll")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        // 拖分隔条、收起时间轴时宽度逐帧在变：沿用落定的版面，只做
                        // 层变换，否则长稿每帧都要按新字号整篇重排。
                        let frozen =
                            preview::show_frozen(ui, freeze, None, landscape, |ui, scale| {
                                preview::official_preview(
                                    ui,
                                    &self.doc.draft,
                                    &display,
                                    &view.doc.markdown,
                                    scale,
                                    anchor.as_ref(),
                                    scroll,
                                    &self.config.numbering,
                                    false,
                                    &view.doc.elements,
                                )
                            });
                        output = Some(frozen.inner);
                        hovered = preview::hovered_source(ui.ctx());
                        ui.add_space(12.0);
                    });
            });

        // 右栏的悬停与点击：换算成导航单位，下一帧左栏描边 / 跳光标。
        let hover_unit = hovered
            .as_ref()
            .and_then(|range| view.links.change_at(range))
            .and_then(|change| state.unit_of_change(change));
        if hover_unit != state.preview_hover {
            state.preview_hover = hover_unit;
            ui.ctx().request_repaint();
        }
        if let Some(clicked) = output.and_then(|output| output.clicked) {
            let unit = view
                .links
                .change_at(&clicked)
                .and_then(|change| state.unit_of_change(change));
            match unit {
                Some(unit) => {
                    state.view.set_focus(unit, true);
                    state.preview_target = None;
                    if let Some(hunk) = state.hunks.get(unit) {
                        state.editor_jump =
                            Some(line_offset(&self.doc.generated_markdown, hunk.first_line()));
                    }
                }
                // 点在没改动的块上：预览里标亮它，左栏光标跳到同一段。
                None => {
                    if view.hash == state.text_hash
                        && let Some(source) = view.links.new_source_for_marked(&clicked)
                    {
                        state.editor_jump = Some(source.start);
                    }
                    state.preview_target = Some(clicked);
                }
            }
            ui.ctx().request_repaint();
        }

        // —— 借用结束，落地动作 ——
        if let Some(number) = actions.pick_base {
            self.doc.draft_diff.base = Some(number);
            self.doc.draft_diff.view.reset();
            self.doc.draft_diff.preview_target = None;
        }
        if actions.revert_all {
            *self.revert_confirm = Some((id, base));
        }
        if let Some(index) = actions.revert_hunk {
            self.revert_hunk(ui.ctx(), index);
        }
        if let Some(formats) = actions.export {
            self.export_redline(formats, false);
        }
        if actions.print_preview {
            self.export_redline(
                RedlineFormats {
                    pdf: true,
                    docx: false,
                },
                true,
            );
        }
    }

    /// 版本时间轴列：「当前未提交」+ 按版本号倒序的历史版本。
    /// 返回 `(选中的目标, 请求载入的版本目标, 是否点了收起)`；
    /// 「载入编辑」沿用 `request_version_switch`，有未提交修改时照旧弹三选确认。
    fn timeline_ui(
        &mut self,
        ui: &mut egui::Ui,
        base: i64,
        versions: &[crate::manuscript::VersionRow],
        rows: &super::timeline::TimelineRows,
    ) -> (
        Option<super::timeline::TimelineTarget>,
        Option<VersionTarget>,
        bool,
    ) {
        let mut select = None;
        let mut load = None;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.strong("版本");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button_with_tip(
                    ui,
                    theme::Icon::PanelClose,
                    "收起版本时间轴",
                    "收起左侧时间轴，扩大对照区",
                )
                .clicked()
                {
                    close = true;
                }
            });
        });
        ui.separator();
        // 对比方式：历史版本默认对着它的上一版（v1 旧侧为空、整篇算新增），
        // 也可以固定到同一个基准版累计看。
        {
            let timeline = &mut self.doc.draft_diff.timeline;
            let comparison = timeline.comparison;
            let label = match comparison {
                super::timeline::TimelineComparison::Previous => "对比：上一版",
                super::timeline::TimelineComparison::FixedBaseline => "对比：固定基准",
            };
            egui::ComboBox::from_id_salt("version_diff_timeline_comparison")
                .selected_text(label)
                .width(130.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            comparison == super::timeline::TimelineComparison::Previous,
                            "上一版",
                        )
                        .on_hover_text("每个历史版本与它直接的前一版比较")
                        .clicked()
                    {
                        timeline.comparison = super::timeline::TimelineComparison::Previous;
                    }
                    if ui
                        .selectable_label(
                            comparison == super::timeline::TimelineComparison::FixedBaseline,
                            "固定基准",
                        )
                        .on_hover_text("所有历史版本都与同一个基准版比较（累计改动）")
                        .clicked()
                    {
                        timeline.comparison = super::timeline::TimelineComparison::FixedBaseline;
                    }
                });
            if comparison == super::timeline::TimelineComparison::FixedBaseline {
                let latest = versions.last().map_or(1, |row| row.version_number);
                let fixed = timeline
                    .fixed_baseline
                    .filter(|number| versions.iter().any(|row| row.version_number == *number))
                    .unwrap_or(latest);
                let fixed_label = versions
                    .iter()
                    .find(|row| row.version_number == fixed)
                    .map_or_else(
                        || format!("v{fixed}"),
                        |row| format!("v{} · {}", row.version_number, row.name),
                    );
                egui::ComboBox::from_id_salt("version_diff_timeline_fixed_base")
                    .selected_text(fixed_label)
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for row in versions.iter().rev() {
                            let text = format!(
                                "v{} · {}{}",
                                row.version_number,
                                row.name,
                                if row.version_number == latest {
                                    " · 最新"
                                } else {
                                    ""
                                }
                            );
                            if ui
                                .selectable_label(row.version_number == fixed, text)
                                .on_hover_text(version_hover(row))
                                .clicked()
                            {
                                timeline.fixed_baseline = Some(row.version_number);
                            }
                        }
                    })
                    .response
                    .on_hover_text("固定基准；晚于所选历史版本时该行退回与上一版比较");
            }
        }
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("version_diff_timeline_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for row in &rows.rows {
                    let frame = if row.selected {
                        theme::card().fill(theme::accent_soft())
                    } else {
                        theme::card()
                    };
                    frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // 卡片背景不感应点击（egui 的 Ui 背景只感应悬停），
                        // 选中靠标题行这个显式可点标签。
                        match row.target {
                            super::timeline::TimelineTarget::Working => {
                                let header = ui.add(
                                    egui::Label::new(egui::RichText::new("当前未提交").strong())
                                        .sense(egui::Sense::click()),
                                );
                                if header.clicked() {
                                    select = Some(row.target);
                                }
                                ui.weak(format!("基准 v{base} → 当前内容"));
                                let load_button = egui::Button::image_and_text(
                                    theme::Icon::Edit.image(),
                                    "载入编辑",
                                )
                                .image_tint_follows_text_color(true)
                                .small();
                                if ui
                                    .add(load_button)
                                    .on_hover_text(
                                        "载回稿件库中的当前内容；有未提交修改时会先问你怎么处置",
                                    )
                                    .clicked()
                                {
                                    load = Some(VersionTarget::Working);
                                }
                            }
                            super::timeline::TimelineTarget::Version(number) => {
                                if let Some(version) =
                                    versions.iter().find(|row| row.version_number == number)
                                {
                                    ui.horizontal(|ui| {
                                        let header = ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(format!(
                                                    "v{} · {}",
                                                    version.version_number,
                                                    truncate(&version.name, 12)
                                                ))
                                                .strong(),
                                            )
                                            .sense(egui::Sense::click()),
                                        );
                                        if header.clicked() {
                                            select = Some(row.target);
                                        }
                                        if version.is_latest {
                                            theme::chip(
                                                ui,
                                                "最新",
                                                theme::success(),
                                                theme::success_soft(),
                                            );
                                        }
                                    });
                                    ui.weak(&version.created_at);
                                    if !version.comment.trim().is_empty() {
                                        ui.weak(summarize(&version.comment, 40));
                                    }
                                    let active = self.current_version_target()
                                        == VersionTarget::Version(number);
                                    let load_button = egui::Button::image_and_text(
                                        theme::Icon::Edit.image(),
                                        "载入编辑",
                                    )
                                    .image_tint_follows_text_color(true)
                                    .small();
                                    if ui
                                        .add_enabled(!active, load_button)
                                        .on_hover_text(
                                            "把这一版内容载入起草页继续改；\
                                             提交会追加为新版本；有未提交修改时会先问你怎么处置",
                                        )
                                        .clicked()
                                    {
                                        load = Some(VersionTarget::Version(number));
                                    }
                                }
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        (select, load, close)
    }

    /// 时间轴选中的历史版本：只读对照「上一版（或固定基准）→ vN」。
    /// v1 没有上一版，旧侧是空白稿，整篇按新增标注。
    fn history_version_pair_mode_ui(
        &mut self,
        ui: &mut egui::Ui,
        manuscript_id: i64,
        number: i64,
        rows: &super::timeline::TimelineRows,
    ) {
        let Some(row) = rows
            .rows
            .iter()
            .find(|row| row.target == super::timeline::TimelineTarget::Version(number))
        else {
            return;
        };
        let old_version = row.old_version;
        let key = crate::version_pair_view::VersionPairKey {
            manuscript_id,
            old_version_number: old_version,
            new_side: crate::version_pair_view::PairSide::Version(number),
        };
        if !self.doc.draft_diff.version_pair.matches(key) {
            let empty =
                || diff::ContentSnapshot::new(DraftInput::default(), String::new(), String::new());
            let old = match old_version {
                Some(old) => self
                    .store
                    .as_deref_mut()
                    .and_then(|store| store.get_manuscript_version(manuscript_id, old).ok())
                    .flatten()
                    .map(diff::ContentSnapshot::from)
                    .unwrap_or_else(empty),
                None => empty(),
            };
            let new = self
                .store
                .as_deref_mut()
                .and_then(|store| store.get_manuscript_version(manuscript_id, number).ok())
                .flatten()
                .map(diff::ContentSnapshot::from)
                .unwrap_or_else(empty);
            let display = UnitDisplay::new(&self.config.vocabulary);
            self.doc
                .draft_diff
                .version_pair
                .set_pair(key, &old, &new, &display);
        }

        let old_label = old_version.map_or_else(|| "空白稿".to_string(), |old| format!("v{old}"));
        let new_label = format!("v{number}");
        let busy = self.doc.busy;
        let has_marks = self
            .doc
            .draft_diff
            .version_pair
            .redline()
            .is_some_and(|doc| !doc.is_empty());
        let mut export = None;
        let mut print_preview = false;
        let timeline_expanded = self.doc.draft_diff.timeline.expanded;
        let mut open_timeline = false;
        ui.horizontal_wrapped(|ui| {
            if !timeline_expanded
                && theme::icon_button(ui, theme::Icon::PanelOpen, "展开版本时间轴").clicked()
            {
                open_timeline = true;
            }
            ui.strong("历史版本对照");
            if row.fixed_baseline_adjusted {
                ui.weak("固定基准不早于这一版，已退回与上一版比较");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(has_marks && !busy, |ui| {
                    if let Some(formats) = redline_export_menu(ui) {
                        export = Some(formats);
                    }
                    if ui
                        .add(theme::icon_text_button(theme::Icon::Eye, "打印预览"))
                        .on_hover_text(
                            "在内置 PDF 查看器中打开（不自动送打印机；需要打印请在预览页点「打印」）",
                        )
                        .clicked()
                    {
                        print_preview = true;
                    }
                });
            });
        });
        if open_timeline {
            self.doc.draft_diff.timeline.expanded = true;
        }

        let display = UnitDisplay::new(&self.config.vocabulary);
        // 历史版本的内容与当前正文不对应，双击定位源码没有意义，忽略返回值。
        let _jump = self.doc.draft_diff.version_pair.show(
            ui,
            egui::Id::unique(("version_diff_history_pair", key)),
            &old_label,
            &new_label,
            &display,
            &self.config.numbering,
        );
        if (export.is_some() || print_preview)
            && let (Some(doc), Some(new)) = (
                self.doc.draft_diff.version_pair.redline().cloned(),
                self.doc.draft_diff.version_pair.new_snapshot(),
            )
        {
            let formats = export.unwrap_or(RedlineFormats {
                pdf: true,
                docx: false,
            });
            // 先克隆出要素，再结束借用调用导出。
            let input = new.snapshot.clone();
            self.export_redline_document(doc, input, formats, print_preview);
        }
    }

    /// 已发布 / 归档稿件只读：用共享历史版本组件代替起草页专用渲染分支。
    fn read_only_version_pair_mode_ui(
        &mut self,
        ui: &mut egui::Ui,
        manuscript_id: i64,
        base: i64,
        versions: &[crate::manuscript::VersionRow],
    ) {
        // 新侧是工作区内容，不是某个历史版本：键用内容哈希（正文 + 要素 + 备注），
        // 内容与任意历史版本都不会撞——工作区改过，哈希变，缓存自然失效。
        let (notes, new) = {
            let notes = self
                .store
                .as_deref()
                .and_then(|store| store.notes_of(manuscript_id).ok())
                .flatten()
                .unwrap_or_default();
            let new = diff::ContentSnapshot::new(
                self.doc.draft.clone(),
                self.doc.generated_markdown.clone(),
                notes.clone(),
            );
            (notes, new)
        };
        let key = crate::version_pair_view::VersionPairKey {
            manuscript_id,
            old_version_number: Some(base),
            new_side: crate::version_pair_view::PairSide::Working(pair_content_hash(
                &new.snapshot,
                &new.content_markdown,
                &notes,
            )),
        };
        if !self.doc.draft_diff.version_pair.matches(key) {
            let old = self
                .store
                .as_deref_mut()
                .and_then(|store| store.get_manuscript_version(manuscript_id, base).ok())
                .flatten()
                .map(diff::ContentSnapshot::from)
                .unwrap_or_else(|| {
                    diff::ContentSnapshot::new(DraftInput::default(), String::new(), String::new())
                });
            let display = UnitDisplay::new(&self.config.vocabulary);
            self.doc
                .draft_diff
                .version_pair
                .set_pair(key, &old, &new, &display);
        }

        let old_label = format!("v{base}");
        let new_label = "当前";
        let state = &mut self.doc.draft_diff.version_pair;
        let busy = self.doc.busy;
        let has_marks = state.redline().is_some_and(|doc| !doc.is_empty());
        let mut picked_base = None;
        let mut export = None;
        let mut print_preview = false;
        let timeline_expanded = self.doc.draft_diff.timeline.expanded;
        let mut open_timeline = false;

        ui.horizontal_wrapped(|ui| {
            if !timeline_expanded
                && theme::icon_button(ui, theme::Icon::PanelOpen, "展开版本时间轴").clicked()
            {
                open_timeline = true;
            }
            ui.label("基准");
            let label = |row: &crate::manuscript::VersionRow| {
                format!(
                    "v{} · {}{}",
                    row.version_number,
                    row.name,
                    if row.is_latest { " · 最新" } else { "" }
                )
            };
            let base_label = versions
                .iter()
                .find(|row| row.version_number == base)
                .map_or_else(|| format!("v{base}"), label);
            egui::ComboBox::from_id_salt("draft_diff_base")
                .selected_text(base_label)
                .width(200.0)
                .show_ui(ui, |ui| {
                    for row in versions.iter().rev() {
                        if ui
                            .selectable_label(row.version_number == base, label(row))
                            .on_hover_text(version_hover(row))
                            .clicked()
                        {
                            picked_base = Some(row.version_number);
                        }
                    }
                })
                .response
                .on_hover_text("选择累计对照的旧版");
            ui.label("→");
            ui.strong("当前未提交");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled(
                    false,
                    theme::icon_text_button(theme::Icon::RotateCcw, "回退到基准版"),
                )
                .on_disabled_hover_text("只读稿件不能回退覆盖正文");
                ui.add_enabled_ui(has_marks && !busy, |ui| {
                    if let Some(formats) = redline_export_menu(ui) {
                        export = Some(formats);
                    }
                    if ui
                        .add(theme::icon_text_button(theme::Icon::Eye, "打印预览"))
                        .on_hover_text(
                            "在内置 PDF 查看器中打开（不自动送打印机；需要打印请在预览页点「打印」）",
                        )
                        .clicked()
                    {
                        print_preview = true;
                    }
                });
            });
        });
        if open_timeline {
            self.doc.draft_diff.timeline.expanded = true;
        }

        let display = UnitDisplay::new(&self.config.vocabulary);
        let jump = state.show(
            ui,
            egui::Id::unique("version_diff_code"),
            &old_label,
            new_label,
            &display,
            &self.config.numbering,
        );
        if let Some(range) = jump {
            self.jump_to_source(range);
        }
        if let Some(number) = picked_base {
            self.doc.draft_diff.base = Some(number);
            ui.ctx().request_repaint();
        }
        if (export.is_some() || print_preview)
            && let Some(doc) = self.doc.draft_diff.version_pair.redline().cloned()
        {
            let formats = export.unwrap_or(RedlineFormats {
                pdf: true,
                docx: false,
            });
            self.export_redline_document(doc, self.doc.draft.clone(), formats, print_preview);
        }
    }
    /// 逐块还原：把第 `index` 个变更块换回基准版的内容。前后各记一个撤销点，
    /// Ctrl+Z 一次就回到还原前；光标落在被还原块的起点。
    fn revert_hunk(&mut self, ctx: &egui::Context, index: usize) {
        if !self.doc.can_edit_body() {
            return;
        }
        let state = &self.doc.draft_diff;
        // diff 还在后台追赶正文时，左栏旧 hunks 的行号已不对应当前文本，拒绝按旧块还原。
        if state.text_hash != text_hash(&self.doc.generated_markdown)
            || state.last_draft.as_ref() != Some(&self.doc.draft)
        {
            *self.status = "差异正在后台更新，请稍候再还原这一块。".into();
            ctx.request_repaint();
            return;
        }
        let (Some(baseline), Some(hunk)) = (&state.baseline, state.hunks.get(index)) else {
            return;
        };
        let (reverted, cursor) = diff_hunks::revert(
            hunk,
            &baseline.snapshot.content_markdown,
            &self.doc.generated_markdown,
        );
        // 逐块还原发生在 diff 编辑框（使用独立的 diff_editor_id），撤销点写入 diff
        // 编辑框自己的撤销器，Ctrl+Z 在 diff 编辑框里一次撤回，不污染源码编辑框栈。
        super::editor::bind_diff_editor(ctx, self.doc.key);
        diff_editor::replace_with_undo_in_editor(
            ctx,
            crate::draft_page::editor::diff_editor_id(),
            &mut self.doc.generated_markdown,
            reverted,
            cursor..cursor,
        );
        self.doc.draft_diff.editor_jump = Some(cursor);
        self.doc.draft_diff.preview_scroll = true;
        *self.status = "已还原这一块（Ctrl+Z 可撤回）。".into();
        ctx.request_repaint();
    }

    /// 导出花脸稿：基准版 → 当前修订，删掉的画红色删除线、新增的套蓝框。
    ///
    /// 与定稿导出一样放后台线程——PDF 要真编译一遍，同步做会把界面卡住几秒。
    /// `print_preview` 为 true 时只出 PDF、整份留在内存里（不落盘），
    /// 编完在内置查看器里打开，不在导出目录里留文件
    /// （方案需求结论第 20 条「打印预览」）。
    /// 从「输出」分区按需导出花脸稿：不依赖版本对照视图的缓存，
    /// 按指定（或默认最新）提交版本作为基准，现场加载基准快照并生成花脸稿。
    pub(crate) fn export_redline_for_version(
        &mut self,
        base_version: Option<i64>,
        formats: RedlineFormats,
        print_preview: bool,
    ) {
        if self.doc.busy {
            *self.status = "当前已有任务正在运行，请稍后再导出花脸稿。".into();
            return;
        }
        let Some(id) = self.doc.manuscript_id else {
            *self.status =
                "这篇稿件还没保存到稿件库。先保存并提交一个版本，才能导出花脸稿。".into();
            return;
        };
        let versions = self.draft_version_rows();
        let Some(latest) = versions.iter().map(|row| row.version_number).max() else {
            *self.status = "这篇稿件还没有提交过版本，先「提交版本」后再导出花脸稿。".into();
            return;
        };
        let base = base_version
            .filter(|number| versions.iter().any(|row| row.version_number == *number))
            .unwrap_or(latest);
        let snapshot = self
            .store
            .as_deref_mut()
            .and_then(|store| store.get_manuscript_version(id, base).ok())
            .flatten()
            .map(diff::ContentSnapshot::from);
        let Some(snapshot) = snapshot else {
            *self.status = format!("读取基准版本 v{base} 失败，请确认稿件库可用。");
            return;
        };
        let display = UnitDisplay::new(&self.config.vocabulary);
        let doc = redline::build_with_inputs(
            &snapshot.content_markdown,
            &self.doc.generated_markdown,
            &snapshot.snapshot,
            &self.doc.draft,
            &display,
        );
        let input = self.doc.draft.clone();
        self.export_redline_document(doc, input, formats, print_preview);
    }

    fn export_redline(&mut self, formats: RedlineFormats, print_preview: bool) {
        let state = &self.doc.draft_diff;
        let Some(view) = &state.redline else {
            return;
        };
        // 右栏的花脸稿可能比正文晚一拍（后台防抖中）；导出必须用最新的正文。
        // 就地重算的一份同样带上新旧 DraftInput，要素标注跟着进导出。
        let doc = if view.hash == state.text_hash {
            view.doc.clone()
        } else {
            let fallback = DraftInput::default();
            let (old, old_input) = state.baseline.as_ref().map_or(("", &fallback), |baseline| {
                (
                    baseline.snapshot.content_markdown.as_str(),
                    &baseline.snapshot.snapshot,
                )
            });
            let display = UnitDisplay::new(&self.config.vocabulary);
            redline::build_with_inputs(
                old,
                &self.doc.generated_markdown,
                old_input,
                &self.doc.draft,
                &display,
            )
        };
        let input = self.doc.draft.clone();
        self.export_redline_document(doc, input, formats, print_preview);
    }

    fn export_redline_document(
        &mut self,
        doc: redline::RedlineDoc,
        input: DraftInput,
        formats: RedlineFormats,
        print_preview: bool,
    ) {
        if self.doc.busy || doc.is_empty() {
            if doc.is_empty() {
                *self.status = "当前修订与基准版一致，没有可出的花脸稿。".into();
            }
            return;
        }
        // print_preview 的花脸稿只进内存（见 jobs.rs 的 RedlinePrintPreview 处理），
        // 不落盘也不需要确认；普通文件导出统一交给导出会话。
        if !print_preview {
            self.actions
                .push(crate::app::DraftAction::OpenRedlineExport {
                    key: self.doc.key,
                    doc: Box::new(doc),
                    input: Box::new(input),
                    formats,
                });
            return;
        }
        self.start_redline_print_preview(doc, input);
    }

    fn start_redline_print_preview(&mut self, doc: redline::RedlineDoc, input: DraftInput) {
        if self.doc.busy || doc.is_empty() {
            return;
        }
        let (key, seq) = self.begin_job();
        *self.status = "正在排版花脸稿打印预览…".into();
        let vocabulary = self.config.vocabulary.clone();
        let fonts = self.config.fonts.clone();
        let numbering = self.config.numbering;
        let tx = self.sender.clone();
        thread::spawn(move || {
            let display = UnitDisplay::new(&vocabulary);
            // 与定稿导出同样先落实字体：本机字体文件不在了就退回内置字体。
            let (fonts, _warnings) = crate::system_fonts::resolve(&fonts);
            let job = DocJob::RedlinePrintPreview(
                crate::export::compile_pdf(
                    &input,
                    &doc.markdown,
                    &display,
                    &fonts,
                    &numbering,
                    &doc.elements,
                )
                .map(|out| out.pdf)
                .map_err(|e| format!("{e:#}")),
            );
            let _ = tx.send(WorkerResult::Doc { key, seq, job });
        });
    }

    /// 版本对照模式下的空状态提示。
    pub(crate) fn diff_placeholder(&self, ui: &mut egui::Ui, message: &str) {
        ui.add_space(28.0);
        ui.vertical_centered(|ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(message).color(theme::text_muted()))
                    .wrap_mode(egui::TextWrapMode::Wrap),
            );
        });
    }

    /// 让对照结果跟上当前内容：
    /// - 基准快照与备注只在换稿件 / 换基准版时读一次库；
    /// - 左栏代码 diff 在首次进入时同步算一次（当帧就有变更块可操作），后续正文或要素
    ///   改动与右栏花脸稿合并为一个后台任务，停手防抖后才发线程；
    /// - 结果带 `(基准版, 正文哈希, 要素哈希)` 回来，任一与当前不符就丢掉。
    pub(crate) fn sync_draft_diff(&mut self, ctx: &egui::Context, id: i64, base: i64) {
        let fresh_base = !self
            .doc
            .draft_diff
            .baseline
            .as_ref()
            .is_some_and(|baseline| baseline.id == id && baseline.number == base);
        if fresh_base {
            let snapshot = self
                .store
                .as_deref_mut()
                .and_then(|store| store.get_manuscript_version(id, base).ok())
                .flatten()
                .map(diff::ContentSnapshot::from)
                .unwrap_or_else(|| {
                    diff::ContentSnapshot::new(DraftInput::default(), String::new(), String::new())
                });
            let notes = self
                .store
                .as_deref()
                .and_then(|store| store.notes_of(id).ok())
                .flatten()
                .unwrap_or_default();
            let state = &mut self.doc.draft_diff;
            state.baseline = Some(Baseline {
                id,
                number: base,
                snapshot,
                notes,
            });
            state.cache = None;
            state.redline = None;
            state.redline_wait = None;
            state.redline_in_flight = None;
        }

        let hash = text_hash(&self.doc.generated_markdown);
        let draft_hash = draft_hash_of(&self.doc.draft);
        let state = &mut self.doc.draft_diff;
        let Some(baseline) = state.baseline.as_ref() else {
            return;
        };
        if state.cache.is_none() {
            let new = diff::ContentSnapshot::new(
                self.doc.draft.clone(),
                self.doc.generated_markdown.clone(),
                baseline.notes.clone(),
            );
            let report = diff::manuscript_diff(&baseline.snapshot, &new);
            state.hunks = diff_hunks::hunks(&report.body, &self.doc.generated_markdown);
            state.cache = Some((hash, report));
            state.text_hash = hash;
            state.last_draft = Some(self.doc.draft.clone());
        }

        let draft_changed = state.last_draft.as_ref() != Some(&self.doc.draft);
        let need_diff = state.text_hash != hash || draft_changed;
        let need_redline = state.redline.as_ref().is_none_or(|view| view.hash != hash);
        if !need_diff && !need_redline {
            state.redline_wait = None;
            if state.redline_in_flight.is_some() {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
            return;
        }

        // 首次进入只差花脸稿：不额外等防抖立即后台渲染；后续正文/要素改动先停手防抖。
        let immediate = state.redline.is_none() && !need_diff;
        let now = ctx.input(|input| input.time);
        let input_sig = hash ^ draft_hash.rotate_left(7);
        if !immediate {
            let since = match state.redline_wait {
                Some((waiting, since)) if waiting == input_sig => since,
                _ => {
                    state.redline_wait = Some((input_sig, now));
                    now
                }
            };
            let waited = now - since;
            if waited < REDLINE_DEBOUNCE {
                ctx.request_repaint_after(Duration::from_secs_f64(REDLINE_DEBOUNCE - waited));
                return;
            }
        }
        // 同一篇稿件同一时刻最多一个在跑的重算任务；跑完后再按最新正文排下一轮。
        if state.redline_in_flight.is_some() {
            ctx.request_repaint_after(Duration::from_millis(60));
            return;
        }

        let base_key = baseline.key();
        state.redline_in_flight = Some((base_key, hash));
        state.redline_wait = None;
        let old = baseline.snapshot.content_markdown.clone();
        let new = self.doc.generated_markdown.clone();
        let notes = baseline.notes.clone();
        // 要素标注在后台线程里对照新旧 DraftInput：旧值取基准快照，新值取当前表单。
        let old_input = baseline.snapshot.snapshot.clone();
        let old_base_snapshot = baseline.snapshot.clone();
        let new_input = self.doc.draft.clone();
        let vocabulary = self.config.vocabulary.clone();
        let key = self.doc.key;
        let tx = self.sender.clone();
        thread::spawn(move || {
            let new_snapshot = diff::ContentSnapshot::new(new_input.clone(), new.clone(), notes);
            let report = diff::manuscript_diff(&old_base_snapshot, &new_snapshot);
            let hunks = diff_hunks::hunks(&report.body, &new);
            let display = UnitDisplay::new(&vocabulary);
            let doc = redline::build_with_inputs(&old, &new, &old_input, &new_input, &display);
            let payload = DraftDiffPayload {
                base: base_key,
                hash,
                draft_hash,
                report: Box::new(report),
                hunks,
                doc: Box::new(doc),
            };
            let _ = tx.send(WorkerResult::DraftDiff {
                key,
                payload: Box::new(payload),
            });
        });
    }
}

#[cfg(test)]
mod tests {
    //! 版本对照页的端到端检查：真库（内存）、真 egui 上下文，画几帧看两栏
    //! 是否都画出来、联动是否落到同一处变更、左栏能不能改字与还原。

    use super::*;
    use crate::app::{VersionSwitchPrompt, WorkerResult};
    use crate::draft_page::{DraftAction, DraftSession, ExportLinks, LoadedVersion};
    use crate::manuscript::{ManuscriptStore, NewManuscript};
    use crate::models::{AppConfig, ManuscriptStatus};
    use std::path::Path;
    use std::sync::mpsc::{Receiver, Sender};

    const OLD: &str = "# 关于报送材料的函\n\n## 工作目标\n\n请于八月十日前报送材料。\n\n各单位要高度重视。\n\n## 工作要求\n\n多余的一段话。\n\n本通知自印发之日起施行。";
    const NEW: &str = "# 关于报送材料的函\n\n## 工作目标\n\n请于八月十五日前报送材料。\n\n各单位要高度重视。\n\n## 工作要求\n\n本通知自印发之日起施行。\n\n## 保障措施\n\n新增的保障措施。";

    struct Harness {
        ctx: egui::Context,
        doc: DraftSession,
        config: AppConfig,
        store: ManuscriptStore,
        sender: Sender<WorkerResult>,
        status: String,
        version_switch: Option<VersionSwitchPrompt>,
        revert_confirm: Option<(i64, i64)>,
        actions: Vec<DraftAction>,
        export_links: ExportLinks,
        metrics: crate::metrics::Metrics,
        clock: f64,
        receiver: Receiver<WorkerResult>,
    }

    impl Harness {
        fn new() -> Self {
            let ctx = egui::Context::default();
            theme::configure_icons(&ctx);
            theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
            let config = AppConfig::default();
            let mut store = ManuscriptStore::open(Path::new(":memory:")).unwrap();
            let snapshot = DraftInput::default();
            let id = store
                .create(
                    &NewManuscript {
                        snapshot: snapshot.clone(),
                        content_markdown: OLD.into(),
                        notes: String::new(),
                        status: ManuscriptStatus::Draft,
                        ..Default::default()
                    },
                    None,
                )
                .unwrap();
            store
                .commit_manuscript_version(id, "送审稿", "", &snapshot, OLD, "")
                .unwrap();
            let mut doc = DraftSession::with_markdown(1, &config, NEW.into());
            doc.manuscript_id = Some(id);
            doc.draft = snapshot;
            let (sender, receiver) = std::sync::mpsc::channel();
            Self {
                ctx,
                doc,
                config,
                store,
                sender,
                status: String::new(),
                version_switch: None,
                revert_confirm: None,
                actions: Vec::new(),
                export_links: ExportLinks::default(),
                metrics: crate::metrics::Metrics::default(),
                clock: 0.0,
                receiver,
            }
        }

        fn pump_worker_results(&mut self) {
            while let Ok(message) = self.receiver.try_recv() {
                if let WorkerResult::DraftDiff { payload, .. } = message {
                    self.doc.draft_diff.accept_draft_diff(
                        *payload,
                        &self.doc.generated_markdown,
                        &self.doc.draft,
                    );
                }
            }
        }

        /// 驱动若干帧直到后台 diff 与花脸稿追上当前正文（含防抖与 worker 完成）。
        fn settle_diff(&mut self) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                self.pump_worker_results();
                self.frame(Vec::new());
                self.pump_worker_results();
                let hash = text_hash(&self.doc.generated_markdown);
                let state = &self.doc.draft_diff;
                let fresh = state.text_hash == hash
                    && state.last_draft.as_ref() == Some(&self.doc.draft)
                    && state.redline.as_ref().is_some_and(|view| view.hash == hash);
                if fresh && state.redline_in_flight.is_none() {
                    self.frame(Vec::new());
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "等待后台 diff 与花脸稿更新超时"
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            self.frame_sized(1600.0, events)
        }

        fn frame_sized(&mut self, width: f32, events: Vec<egui::Event>) -> egui::FullOutput {
            self.clock += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 1000.0),
                )),
                time: Some(self.clock),
                events,
                ..Default::default()
            };
            crate::test_support::run_ui(&self.ctx, raw, |ui| {
                let mut page = DraftPage {
                    doc: &mut self.doc,
                    config: &mut self.config,
                    store: Some(&mut self.store),
                    sender: &self.sender,
                    status: &mut self.status,
                    version_switch: &mut self.version_switch,
                    revert_confirm: &mut self.revert_confirm,
                    actions: &mut self.actions,
                    export_links: &mut self.export_links,
                    metrics: &mut self.metrics,
                };
                page.version_diff_mode_ui(ui);
            })
        }

        fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) -> egui::FullOutput {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }])
        }

        fn click(&mut self, at: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(at)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }

        /// 编辑框当前的光标（字符下标）。
        fn cursor(&self) -> Option<usize> {
            egui::TextEdit::load_state(&self.ctx, super::super::editor::diff_editor_id())
                .and_then(|state| state.cursor.char_range())
                .map(|range| range.primary.index.0)
        }
    }

    fn texts(output: &egui::FullOutput) -> String {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some(shape.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 画出来的某段文字（第一份）的屏幕位置与 galley。
    fn find_text(
        output: &egui::FullOutput,
        needle: &str,
    ) -> Option<(egui::Pos2, std::sync::Arc<egui::Galley>)> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) if shape.galley.text().contains(needle) => {
                    Some((shape.pos, shape.galley.clone()))
                }
                _ => None,
            })
    }

    #[test]
    fn published_and_archived_drafts_use_the_cached_readonly_pair_view() {
        for record_status in [ManuscriptStatus::Published, ManuscriptStatus::Archived] {
            let mut harness = Harness::new();
            let id = harness.doc.manuscript_id.expect("稿件库 id");
            let snapshot = harness.doc.draft.clone();
            harness
                .store
                .commit_manuscript_version(id, "最新稿", "", &snapshot, NEW, "")
                .unwrap();
            harness.doc.record_status = record_status;
            harness.doc.loaded_version = Some(LoadedVersion {
                manuscript_id: id,
                version_number: 2,
                name: "最新稿".into(),
            });
            harness.doc.draft_diff.base = Some(1);

            let output = harness.frame(Vec::new());
            let text = texts(&output);
            assert!(text.contains("请于八月十日前报送材料。"), "{text}");
            assert!(text.contains("请于八月十五日前报送材料。"), "{text}");
            assert!(
                harness.doc.draft_diff.version_pair.matches(
                    crate::version_pair_view::VersionPairKey {
                        manuscript_id: id,
                        old_version_number: Some(1),
                        // 只读路径的新侧是工作区内容，键为内容哈希，
                        // 不是任何历史版本号。
                        new_side: crate::version_pair_view::PairSide::Working(pair_content_hash(
                            &harness.doc.draft,
                            &harness.doc.generated_markdown,
                            "",
                        )),
                    }
                ),
                "{record_status:?} 稿件应走共享只读版本对组件"
            );
            assert!(
                harness.doc.draft_diff.cache.is_none(),
                "只读路径不再使用起草页 diff 缓存"
            );

            let before = harness.doc.generated_markdown.clone();
            harness.frame(vec![egui::Event::Text("不得编辑".into())]);
            assert_eq!(harness.doc.generated_markdown, before);
        }
    }
    #[test]
    fn both_panes_render_and_share_one_change_list() {
        let mut harness = Harness::new();
        harness.settle_diff();
        let output = harness.frame(Vec::new());
        let text = texts(&output);
        // 左栏：编辑器里的新文本、空隙里的旧行都画出来了。
        assert!(text.contains("请于八月十日前报送材料。"), "{text}");
        assert!(text.contains("请于八月十五日前报送材料。"), "{text}");
        assert!(text.contains("多余的一段话。"), "{text}");
        // 右栏：花脸稿预览画出了新增框，哨兵没漏到纸上。
        let blue = output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::epaint::Shape::LineSegment { stroke, .. }
                if stroke.color == preview::marks::ADD_COLOR)
        });
        assert!(blue, "预览应画出新增框");
        assert!(
            !text.chars().any(crate::export::is_redline_sentinel),
            "{text}"
        );
        let state = &harness.doc.draft_diff;
        let view = state.redline.as_ref().expect("花脸稿已算好");
        let (_, report) = state.cache.as_ref().unwrap();
        // 每处正文变更都能在花脸稿里找到位置，每个变更块也是。空行变更除外：
        // 视觉层不标空行，它们只在左栏的代码 diff 里出现。
        let changes = report.body.blocks.iter().filter_map(|block| match block {
            diff::DiffBlock::Changed(change) => Some(change),
            diff::DiffBlock::Unchanged(_) => None,
        });
        for (change, block) in changes.enumerate() {
            if block.role == diff::BlockRole::Blank {
                continue;
            }
            assert!(
                view.links.marked_range(change).is_some(),
                "第 {change} 处变更在预览里没有落点"
            );
        }
        for unit in 0..state.hunks.len() {
            assert!(state.marked_of_unit(unit).is_some(), "第 {unit} 块");
        }
    }

    /// 已删除的旧行画在编辑器的空隙里：旧行在两条新行之间，编辑器的文本里没有它。
    #[test]
    fn deleted_lines_sit_in_a_gap_between_editor_lines() {
        let mut harness = Harness::new();
        let output = harness.frame(Vec::new());
        let (editor_pos, editor) = find_text(&output, "本通知自印发之日起施行").expect("编辑器");
        let (old_pos, _) = find_text(&output, "多余的一段话。").expect("旧行");
        assert!(
            !editor.text().contains("多余的一段话"),
            "旧行不在可编辑文本里"
        );
        // 旧行夹在「## 工作要求」与「本通知…」之间。
        let row_of = |needle: &str| {
            let char_index = editor
                .text()
                .find(needle)
                .map(|byte| editor.text()[..byte].chars().count())?;
            Some(
                editor
                    .pos_from_cursor(egui::text::CCursor::new(char_index))
                    .translate(editor_pos.to_vec2()),
            )
        };
        let above = row_of("## 工作要求").unwrap();
        let below = row_of("本通知自印发之日起施行").unwrap();
        assert!(
            old_pos.y >= above.bottom() - 0.5 && old_pos.y < below.top(),
            "{above:?} {old_pos:?} {below:?}"
        );
    }

    #[test]
    fn f7_steps_through_hunks_and_moves_the_cursor() {
        let mut harness = Harness::new();
        harness.frame(Vec::new());
        assert_eq!(harness.doc.draft_diff.view.focus(), 0);
        let total = harness.doc.draft_diff.hunks.len();
        assert!(total >= 2, "{:#?}", harness.doc.draft_diff.hunks);
        harness.key(egui::Key::F7, egui::Modifiers::NONE);
        harness.frame(Vec::new());
        assert_eq!(harness.doc.draft_diff.view.focus(), 1);
        // 光标跟到了第二块的首行。
        let line = harness.doc.draft_diff.hunks[1].first_line();
        let cursor = harness.cursor().expect("跳转后有光标");
        let start = harness.doc.generated_markdown
            [..line_offset(&harness.doc.generated_markdown, line)]
            .chars()
            .count();
        assert_eq!(cursor, start);
        // Shift+F7 往回：1 → 0 → 首尾循环到最后一块。
        harness.key(egui::Key::F7, egui::Modifiers::SHIFT);
        harness.frame(Vec::new());
        assert_eq!(harness.doc.draft_diff.view.focus(), 0, "Shift+F7 是上一处");
        harness.key(egui::Key::F7, egui::Modifiers::SHIFT);
        harness.frame(Vec::new());
        assert_eq!(harness.doc.draft_diff.view.focus(), total - 1, "首尾循环");
    }

    /// 在编辑器里点空隙下面那一行：光标落在那一行，焦点跟到这个变更块。
    #[test]
    fn clicking_the_line_below_a_gap_puts_the_cursor_there() {
        let mut harness = Harness::new();
        let output = harness.frame(Vec::new());
        let (pos, editor) = find_text(&output, "本通知自印发之日起施行").unwrap();
        let byte = editor.text().find("本通知").unwrap();
        let index = editor.text()[..byte].chars().count();
        let rect = editor
            .pos_from_cursor(egui::text::CCursor::new(index + 2))
            .translate(pos.to_vec2());
        harness.click(rect.center());
        harness.frame(Vec::new());
        let cursor = harness.cursor().expect("点过后有光标");
        assert!(
            (index..index + 4).contains(&cursor),
            "光标 {cursor} 应在「本通知」一行（{index}）"
        );
        let hunk = harness
            .doc
            .draft_diff
            .hunks
            .iter()
            .position(|hunk| {
                hunk.deleted
                    .iter()
                    .any(|row| row.text() == "多余的一段话。")
            })
            .unwrap();
        assert_eq!(harness.doc.draft_diff.view.focus(), hunk, "焦点跟着光标走");
    }

    /// 画在右栏（预览）里的某段文字：左栏编辑器占了左半边，按横坐标排除掉它。
    fn find_preview_text(
        output: &egui::FullOutput,
        needle: &str,
    ) -> Option<(egui::Pos2, std::sync::Arc<egui::Galley>)> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape)
                    if shape.pos.x > 800.0 && shape.galley.text().contains(needle) =>
                {
                    Some((shape.pos, shape.galley.clone()))
                }
                _ => None,
            })
    }

    /// 编辑器里点一行没改动的文字：右栏标亮并滚到同一段，焦点不动。
    #[test]
    fn clicking_an_unchanged_line_moves_the_preview_there() {
        let mut harness = Harness::new();
        harness.settle_diff();
        let output = harness.frame(Vec::new());
        let focus = harness.doc.draft_diff.view.focus();
        let (pos, editor) = find_text(&output, "各单位要高度重视").unwrap();
        let byte = editor.text().find("各单位").unwrap();
        let index = editor.text()[..byte].chars().count();
        let rect = editor
            .pos_from_cursor(egui::text::CCursor::new(index + 2))
            .translate(pos.to_vec2());
        harness.click(rect.center());
        harness.frame(Vec::new());
        let state = &harness.doc.draft_diff;
        let target = state.preview_target.clone().expect("右栏有标亮的段");
        let view = state.redline.as_ref().unwrap();
        let marked = crate::export::strip_redline(&view.doc.markdown[target]);
        assert!(marked.contains("各单位要高度重视"), "{marked}");
        assert_eq!(state.view.focus(), focus, "未改动的行不抢变更焦点");
    }

    /// 预览里点一段没改动的文字：左栏光标跳到那一段。
    #[test]
    fn clicking_an_unchanged_preview_block_moves_the_cursor_there() {
        let mut harness = Harness::new();
        harness.settle_diff();
        let output = harness.frame(Vec::new());
        let (pos, galley) = find_preview_text(&output, "各单位要高度重视").expect("预览里画出这段");
        let byte = galley.text().find("各单位").unwrap();
        let index = galley.text()[..byte].chars().count();
        let rect = galley
            .pos_from_cursor(egui::text::CCursor::new(index + 2))
            .translate(pos.to_vec2());
        harness.click(rect.center());
        harness.frame(Vec::new());
        harness.frame(Vec::new());
        let cursor = harness.cursor().expect("跳转后有光标");
        let text = &harness.doc.generated_markdown;
        let line = text.find("各单位要高度重视").unwrap();
        let line = text[..line].chars().count();
        assert_eq!(cursor, line, "光标落在这一段的段首");
        assert!(
            harness.doc.draft_diff.preview_target.is_some(),
            "预览里的标亮留着"
        );
    }

    /// 逐块还原：文本换回基准版那一块，该块从 diff 里消失；Ctrl+Z 一次回到还原前。
    #[test]
    fn reverting_a_hunk_is_undoable() {
        let mut harness = Harness::new();
        harness.frame(Vec::new());
        let before = harness.doc.generated_markdown.clone();
        let hunks = harness.doc.draft_diff.hunks.len();
        let first = harness.doc.draft_diff.hunks[0].clone();
        {
            let ctx = harness.ctx.clone();
            let mut page = DraftPage {
                doc: &mut harness.doc,
                config: &mut harness.config,
                store: Some(&mut harness.store),
                sender: &harness.sender,
                status: &mut harness.status,
                version_switch: &mut harness.version_switch,
                revert_confirm: &mut harness.revert_confirm,
                actions: &mut harness.actions,
                export_links: &mut harness.export_links,
                metrics: &mut harness.metrics,
            };
            page.revert_hunk(&ctx, 0);
        }
        let (expected, _) = diff_hunks::revert(&first, OLD, &before);
        assert_eq!(harness.doc.generated_markdown, expected);
        assert!(
            harness
                .doc
                .generated_markdown
                .contains("请于八月十日前报送材料。")
        );
        harness.settle_diff();
        assert_eq!(
            harness.doc.draft_diff.hunks.len(),
            hunks - 1,
            "还原的块消失了"
        );
        // 编辑框要有焦点才收快捷键。
        harness
            .ctx
            .memory_mut(|memory| memory.request_focus(super::super::editor::diff_editor_id()));
        harness.frame(Vec::new());
        harness.key(egui::Key::Z, egui::Modifiers::COMMAND);
        harness.frame(Vec::new());
        assert_eq!(harness.doc.generated_markdown, before, "Ctrl+Z 撤回还原");
    }

    /// 新增的空行也标「（空行）」：从前只有删掉的空行（画在空隙里）有，新增的
    /// 空行只是一行绿底，看不出加了什么（第 ③ 期测试 F10）。
    #[test]
    fn an_added_blank_line_shows_a_placeholder() {
        let mut harness = Harness::new();
        harness.settle_diff();
        let before = texts(&harness.frame(Vec::new()))
            .matches("（空行）")
            .count();
        harness.doc.generated_markdown = harness
            .doc
            .generated_markdown
            .replace("\n\n各单位要高度重视。", "\n\n\n各单位要高度重视。");
        harness.settle_diff();
        let output = harness.frame(Vec::new());
        let text = texts(&output);
        assert_eq!(
            text.matches("（空行）").count(),
            before + 1,
            "新增的空行补一个「（空行）」：{text}"
        );
        // 它只是画上去的标签，不进正文。
        assert!(!harness.doc.generated_markdown.contains("（空行）"));
    }

    /// 改字之后 diff 与花脸稿一起后台防抖重算：停手之前不发任务；回来的结果若已过期就丢掉。
    #[test]
    fn diff_and_redline_catch_up_in_the_background() {
        let mut harness = Harness::new();
        harness.settle_diff();
        let first_hash = harness.doc.draft_diff.redline.as_ref().unwrap().hash;
        harness.doc.generated_markdown.push_str("\n\n再加一段。");
        harness.frame(Vec::new());
        let hash = text_hash(&harness.doc.generated_markdown);
        assert_ne!(hash, first_hash);
        // 防抖期内不重算：左栏 diff、右栏花脸稿都还是旧的。
        assert_eq!(harness.doc.draft_diff.text_hash, first_hash);
        assert_eq!(
            harness.doc.draft_diff.redline.as_ref().unwrap().hash,
            first_hash
        );
        assert!(
            harness.doc.draft_diff.redline_in_flight.is_none(),
            "防抖期内不发任务"
        );
        // 差异未追上正文前，按旧 hunks 还原被拒绝。
        {
            let before = harness.doc.generated_markdown.clone();
            let ctx = harness.ctx.clone();
            let mut page = DraftPage {
                doc: &mut harness.doc,
                config: &mut harness.config,
                store: Some(&mut harness.store),
                sender: &harness.sender,
                status: &mut harness.status,
                version_switch: &mut harness.version_switch,
                revert_confirm: &mut harness.revert_confirm,
                actions: &mut harness.actions,
                export_links: &mut harness.export_links,
                metrics: &mut harness.metrics,
            };
            page.revert_hunk(&ctx, 0);
            assert_eq!(harness.doc.generated_markdown, before);
            assert!(
                harness.status.contains("差异正在后台更新"),
                "{}",
                harness.status
            );
        }
        // 停手 150ms 以上：发后台任务。
        for _ in 0..5 {
            harness.frame(Vec::new());
        }
        let base = (harness.doc.manuscript_id.unwrap(), 1);
        assert_eq!(harness.doc.draft_diff.redline_in_flight, Some((base, hash)));
        let result = harness
            .receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("后台 diff 与花脸稿结果");
        let WorkerResult::DraftDiff { payload, .. } = result else {
            panic!("应是合并 diff 结果");
        };
        assert_eq!((payload.base, payload.hash), (base, hash));
        // 过期的结果（哈希对不上）丢掉，且右栏旧花脸稿保持原样。
        let mut stale = (*payload).clone();
        stale.hash ^= 1;
        harness.doc.draft_diff.accept_draft_diff(
            stale,
            &harness.doc.generated_markdown,
            &harness.doc.draft,
        );
        assert_eq!(
            harness.doc.draft_diff.redline.as_ref().unwrap().hash,
            first_hash
        );
        harness.doc.draft_diff.accept_draft_diff(
            *payload,
            &harness.doc.generated_markdown,
            &harness.doc.draft,
        );
        let view = harness.doc.draft_diff.redline.as_ref().unwrap();
        assert_eq!(view.hash, hash);
        assert_eq!(harness.doc.draft_diff.text_hash, hash);
        assert!(crate::export::strip_redline(&view.doc.markdown).contains("再加一段"));
    }

    /// 后台任务在途时换了基准版：晚到的旧基准结果正文哈希照样对得上，
    /// 必须按基准版丢掉，右栏保持对着新基准算的那一份。
    #[test]
    fn a_late_diff_for_the_previous_baseline_is_dropped() {
        let mut harness = Harness::new();
        let id = harness.doc.manuscript_id.unwrap();
        // 再提交一版：基准默认跟最新版走（v2），v1 是更早的一版。
        let v2 = "# 关于报送材料的函\n\n## 工作目标\n\n请于八月二十日前报送材料。";
        harness
            .store
            .commit_manuscript_version(id, "二稿", "", &DraftInput::default(), v2, "")
            .unwrap();
        harness.settle_diff();
        harness.doc.generated_markdown.push_str("\n\n再加一段。");
        for _ in 0..6 {
            harness.frame(Vec::new());
        }
        let hash = text_hash(&harness.doc.generated_markdown);
        assert_eq!(
            harness.doc.draft_diff.redline_in_flight,
            Some(((id, 2), hash)),
            "对着 v2 发出后台任务"
        );
        let WorkerResult::DraftDiff { payload, .. } = harness
            .receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("后台合并 diff 结果")
        else {
            panic!("应是合并 diff 结果");
        };
        assert_eq!((payload.base, payload.hash), ((id, 2), hash));
        // 结果回来之前，用户把基准换成 v1（正文不动）。
        harness.doc.draft_diff.base = Some(1);
        harness.settle_diff();
        let expected = redline::build(OLD, &harness.doc.generated_markdown).markdown;
        assert_eq!(
            harness
                .doc
                .draft_diff
                .redline
                .as_ref()
                .unwrap()
                .doc
                .markdown,
            expected,
            "换基准后右栏对着 v1 重算"
        );
        // 晚到的 v2 结果：正文哈希对得上，但基准不对，丢掉。
        harness.doc.draft_diff.accept_draft_diff(
            *payload,
            &harness.doc.generated_markdown,
            &harness.doc.draft,
        );
        assert_eq!(
            harness
                .doc
                .draft_diff
                .redline
                .as_ref()
                .unwrap()
                .doc
                .markdown,
            expected,
            "旧基准的结果不得覆盖右栏"
        );
    }

    /// 时间轴：点历史版本进入只读版本对视图，点「当前未提交」回到可编辑视图；
    /// 只读视图里敲字不会改动任何一侧。
    #[test]
    fn timeline_selection_switches_between_readonly_pair_and_editable_view() {
        let mut harness = Harness::new();
        let id = harness.doc.manuscript_id.unwrap();
        harness
            .store
            .commit_manuscript_version(id, "二稿", "", &DraftInput::default(), NEW, "")
            .unwrap();

        // 默认选中「当前未提交」：可编辑路径在跑。
        harness.frame(Vec::new());
        assert!(harness.doc.draft_diff.cache.is_some(), "可编辑 diff 已建立");

        // 点 v2 那一行：下一帧起只读对照 v1 → v2。
        let output = harness.frame(Vec::new());
        let (pos, _) = find_text(&output, "二稿").expect("时间轴行");
        harness.click(pos + egui::vec2(4.0, 4.0));
        harness.frame(Vec::new());
        let output = harness.frame(Vec::new());
        assert!(
            harness
                .doc
                .draft_diff
                .version_pair
                .matches(crate::version_pair_view::VersionPairKey {
                    manuscript_id: id,
                    old_version_number: Some(1),
                    new_side: crate::version_pair_view::PairSide::Version(2),
                }),
            "选中历史版本后走只读版本对组件"
        );
        let text = texts(&output);
        assert!(text.contains("历史版本对照"), "{text}");
        assert!(text.contains("请于八月十日前报送材料。"), "{text}");
        assert!(text.contains("请于八月十五日前报送材料。"), "{text}");
        // 左栏只读：敲字不进正文。
        let before = harness.doc.generated_markdown.clone();
        harness.frame(vec![egui::Event::Text("不得编辑".into())]);
        assert_eq!(harness.doc.generated_markdown, before);

        // 点回「当前未提交」：回到可编辑视图（基准固定到 v1，与当前内容确有差异）。
        let output = harness.frame(Vec::new());
        let (pos, _) = find_text(&output, "当前未提交").expect("工作区行");
        harness.click(pos + egui::vec2(4.0, 4.0));
        harness.doc.draft_diff.base = Some(1);
        harness.frame(Vec::new());
        harness.frame(Vec::new());
        assert!(
            harness.doc.draft_diff.cache.is_some(),
            "回到工作区后重建可编辑 diff"
        );
        assert!(!harness.doc.draft_diff.hunks.is_empty());
    }

    /// v1 没有上一版：旧侧是空白稿，整篇按新增标注。
    #[test]
    fn timeline_first_version_compares_against_a_blank_base() {
        let mut harness = Harness::new();
        let id = harness.doc.manuscript_id.unwrap();
        let output = harness.frame(Vec::new());
        let (pos, _) = find_text(&output, "送审稿").expect("v1 行");
        harness.click(pos + egui::vec2(4.0, 4.0));
        harness.frame(Vec::new());
        let output = harness.frame(Vec::new());
        assert!(
            harness
                .doc
                .draft_diff
                .version_pair
                .matches(crate::version_pair_view::VersionPairKey {
                    manuscript_id: id,
                    old_version_number: None,
                    new_side: crate::version_pair_view::PairSide::Version(1),
                }),
            "v1 的旧侧应为空白稿"
        );
        let text = texts(&output);
        assert!(text.contains("空白稿 → v1"), "{text}");
        assert!(text.contains("请于八月十日前报送材料。"), "{text}");
    }

    /// 时间轴上的「载入编辑」：内存里的内容相对来源有改动时，照旧弹三选确认，
    /// 由用户在确认框里决定丢弃、覆盖还是另存。
    #[test]
    fn timeline_load_button_prompts_before_discarding_unsaved_edits() {
        let mut harness = Harness::new();
        let output = harness.frame(Vec::new());
        // v1 卡片里的「载入编辑」（工作区行也有一个同名按钮，取 v1 标签下面那个）。
        let (name_pos, _) = find_text(&output, "送审稿").expect("v1 行");
        let button = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) if shape.galley.text() == "载入编辑" => {
                    Some(shape.pos)
                }
                _ => None,
            })
            .filter(|pos| pos.y > name_pos.y)
            .min_by(|a, b| a.y.total_cmp(&b.y))
            .expect("v1 行的载入编辑按钮");
        harness.click(button + egui::vec2(10.0, 6.0));
        let prompt = harness
            .version_switch
            .as_ref()
            .expect("有未提交修改时应弹确认");
        assert_eq!(prompt.manuscript_id, harness.doc.manuscript_id.unwrap());
        assert!(
            matches!(prompt.target, crate::app::VersionTarget::Version(1)),
            "确认框的目标是 v1：{:?}",
            prompt.target
        );
        // 弹了确认就不会直接切走。
        assert_eq!(harness.doc.generated_markdown, NEW);
    }

    /// 回归（审查发现）：只读路径的新侧是工作区内容，却拿「最新版本号」当缓存键，
    /// 与时间轴历史视图撞键——先画只读视图再点 v2，v2 的对照里会冒出工作区
    /// 独有的内容（缓存串用）。修复后新侧按内容哈希做键，两边互不污染；
    /// 导出花脸稿吃的就是这份缓存，markdown 必须对应各自的正确内容。
    #[test]
    fn readonly_working_pair_never_bleeds_into_a_history_version_pair() {
        let mut harness = Harness::new();
        let id = harness.doc.manuscript_id.unwrap();
        harness
            .store
            .commit_manuscript_version(id, "二稿", "", &DraftInput::default(), NEW, "")
            .unwrap();
        harness.doc.record_status = ManuscriptStatus::Published;
        harness.doc.draft_diff.base = Some(1);
        let working = format!("{NEW}\n\n工作区独有的一段。");
        harness.doc.generated_markdown = working.clone();
        let vocabulary = harness.config.vocabulary.clone();
        let display = UnitDisplay::new(&vocabulary);

        // 顺序一：先画只读视图，工作区独有内容上屏。
        let output = harness.frame(Vec::new());
        let text = texts(&output);
        assert!(text.contains("工作区独有的一段。"), "{text}");
        let expected_working = redline::build_with_inputs(
            OLD,
            &working,
            &DraftInput::default(),
            &DraftInput::default(),
            &display,
        );
        let cached = harness.doc.draft_diff.version_pair.redline().unwrap();
        assert_eq!(
            cached.markdown, expected_working.markdown,
            "只读视图对工作区内容"
        );

        // 再点时间轴 v2：键换成 Version(2)，重算 v1 → v2。
        harness.doc.draft_diff.timeline.selected =
            super::super::timeline::TimelineTarget::Version(2);
        let output = harness.frame(Vec::new());
        let text = texts(&output);
        assert!(
            !text.contains("工作区独有的一段。"),
            "v2 对照里不得出现工作区独有内容：{text}"
        );
        assert!(
            harness
                .doc
                .draft_diff
                .version_pair
                .matches(crate::version_pair_view::VersionPairKey {
                    manuscript_id: id,
                    old_version_number: Some(1),
                    new_side: crate::version_pair_view::PairSide::Version(2),
                }),
            "历史视图用版本号做键"
        );
        let expected_v2 = redline::build_with_inputs(
            OLD,
            NEW,
            &DraftInput::default(),
            &DraftInput::default(),
            &display,
        );
        let cached = harness.doc.draft_diff.version_pair.redline().unwrap();
        assert_eq!(
            cached.markdown, expected_v2.markdown,
            "导出花脸稿必须是 v1→v2"
        );
        assert!(!cached.markdown.contains("工作区独有的一段。"));
    }

    /// 反向回归：先点 v2 再回只读视图，只读视图显示的必须是工作区内容，
    /// 不是 v2 的缓存。
    #[test]
    fn history_version_pair_never_bleeds_into_the_readonly_working_pair() {
        let mut harness = Harness::new();
        let id = harness.doc.manuscript_id.unwrap();
        harness
            .store
            .commit_manuscript_version(id, "二稿", "", &DraftInput::default(), NEW, "")
            .unwrap();
        harness.doc.record_status = ManuscriptStatus::Published;
        harness.doc.draft_diff.base = Some(1);
        let working = format!("{NEW}\n\n工作区独有的一段。");
        harness.doc.generated_markdown = working.clone();
        let vocabulary = harness.config.vocabulary.clone();
        let display = UnitDisplay::new(&vocabulary);

        // 先点时间轴 v2。
        harness.doc.draft_diff.timeline.selected =
            super::super::timeline::TimelineTarget::Version(2);
        let output = harness.frame(Vec::new());
        let text = texts(&output);
        assert!(!text.contains("工作区独有的一段。"), "{text}");
        let expected_v2 = redline::build_with_inputs(
            OLD,
            NEW,
            &DraftInput::default(),
            &DraftInput::default(),
            &display,
        );
        assert_eq!(
            harness
                .doc
                .draft_diff
                .version_pair
                .redline()
                .unwrap()
                .markdown,
            expected_v2.markdown
        );

        // 再回「当前未提交」：只读视图按工作区内容哈希重算。
        harness.doc.draft_diff.timeline.selected = super::super::timeline::TimelineTarget::Working;
        let output = harness.frame(Vec::new());
        let text = texts(&output);
        assert!(
            text.contains("工作区独有的一段。"),
            "只读视图必须显示工作区独有内容：{text}"
        );
        let expected_working = redline::build_with_inputs(
            OLD,
            &working,
            &DraftInput::default(),
            &DraftInput::default(),
            &display,
        );
        let cached = harness.doc.draft_diff.version_pair.redline().unwrap();
        assert_eq!(
            cached.markdown, expected_working.markdown,
            "导出花脸稿必须是 v1→工作区内容"
        );
        assert!(cached.markdown.contains("工作区独有的一段。"));
    }

    /// 窗口宽度逐帧在变（拖分隔条、收起时间轴）时，右栏沿用落定的版面缩放，
    /// 不按新字号整篇重排；宽度停下来再按精确倍率落定。
    #[test]
    fn preview_scale_stays_frozen_while_the_width_is_changing() {
        let mut harness = Harness::new();
        harness.settle_diff();
        for _ in 0..3 {
            harness.frame_sized(1600.0, Vec::new());
        }
        let settled = harness.doc.draft_diff.preview_freeze.layout_scale;
        assert!(settled > 0.0, "首帧就该落定一个倍率");
        for step in 1..=5 {
            harness.frame_sized(1600.0 + step as f32 * 4.0, Vec::new());
            assert_eq!(
                harness.doc.draft_diff.preview_freeze.layout_scale, settled,
                "拖动中版面缩放不该跟着变"
            );
        }
        // 宽度停下：下一帧量到"没变"，按精确倍率重排。
        harness.frame_sized(1620.0, Vec::new());
        harness.frame_sized(1620.0, Vec::new());
        assert!(
            harness.doc.draft_diff.preview_freeze.layout_scale > settled,
            "宽度停下后应按更宽的窗格落定更大的倍率"
        );
    }

    /// 长稿打字的帧耗时探针（人工运行：`cargo test --release --bin gongwen-assistant
    /// long_draft_typing_probe -- --ignored --nocapture`）。2000 行、100 处改动，
    /// 逐字追加并逐帧计时；花脸稿在后台，这里量的是界面线程。
    #[test]
    #[ignore]
    fn long_draft_typing_probe() {
        let old = (1..=2000)
            .map(|index| {
                format!("第{index}段，各地各校要深刻认识本项工作的重要意义，确保各项部署落到实处。")
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let new = (1..=2000)
            .map(|index| {
                if index % 20 == 0 {
                    format!("第{index}段，各地各校要充分认识本项工作的重大意义，确保部署落到实处、见到实效。")
                } else {
                    format!("第{index}段，各地各校要深刻认识本项工作的重要意义，确保各项部署落到实处。")
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut harness = Harness::new();
        let id = harness
            .store
            .create(
                &NewManuscript {
                    snapshot: DraftInput::default(),
                    content_markdown: old.clone(),
                    notes: String::new(),
                    status: ManuscriptStatus::Draft,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        harness
            .store
            .commit_manuscript_version(id, "基准", "", &DraftInput::default(), &old, "")
            .unwrap();
        harness.doc.manuscript_id = Some(id);
        harness.doc.generated_markdown = new;
        let started = std::time::Instant::now();
        harness.frame(Vec::new());
        eprintln!("首帧（含同步花脸稿）：{:?}", started.elapsed());
        eprintln!("变更块：{}", harness.doc.draft_diff.hunks.len());
        harness.frame(Vec::new());
        let mut times = Vec::new();
        for index in 0..30 {
            harness
                .doc
                .generated_markdown
                .push(if index % 2 == 0 { '加' } else { '字' });
            let started = std::time::Instant::now();
            harness.frame(Vec::new());
            times.push(started.elapsed());
        }
        times.sort();
        eprintln!(
            "打字帧耗时：中位 {:?}，最慢 {:?}",
            times[times.len() / 2],
            times[times.len() - 1]
        );
        let mut idle = Vec::new();
        for _ in 0..10 {
            let started = std::time::Instant::now();
            harness.frame(Vec::new());
            idle.push(started.elapsed());
        }
        idle.sort();
        eprintln!("空闲帧耗时：中位 {:?}", idle[idle.len() / 2]);
    }
}
