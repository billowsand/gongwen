//! 审校区的查找/替换、正则展开与源码跳转状态。
//!
//! 由 src/draft_page.rs 拆分而来：本文件是模块 `draft_page::find`，与其它子模块共享
//! `draft_page` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::warn;
use crate::diff;
use crate::diff_view::DiffViewState;
use crate::draft_page::{DraftPage, PreviewAnchor, editor_id};
use crate::theme;
use eframe::egui;
use std::ops::Range;
use std::path::PathBuf;

/// 文件按钮不能在借用 `self` 的过程中直接改 `self`，先记下来再执行。
pub(crate) enum FileAction {
    Reveal(PathBuf),
    /// 把文件本身放进系统剪贴板，随后可在文件管理器等处直接粘贴。
    CopyToClipboard(PathBuf),
    /// 弹出保存框，另存一份到用户选的位置。
    SaveAs(crate::draft_page::ExportKind),
}

/// 起草页横幅：当前编辑内容来自哪一版本。
pub(crate) struct LoadedVersion {
    pub(crate) manuscript_id: i64,
    pub(crate) version_number: i64,
    pub(crate) name: String,
}

/// 起草页"版本对照"模式的状态：左侧基准版本 + 视图状态 + diff 缓存。
#[derive(Default)]
pub(crate) struct DraftDiffState {
    /// 左侧基准版本号；None 表示跟最新版比（每次提交后自动跟上）。
    pub(crate) base: Option<i64>,
    pub(crate) view: DiffViewState,
    /// 历史版本只读对照组件：按稿件与版本对缓存。
    pub(crate) version_pair: crate::version_pair_view::VersionPairViewState,
    /// 当前时间轴选择、对比方式与展开状态。
    pub(crate) timeline: crate::draft_page::VersionTimelineState,
    /// 上一次算出的 diff 及其输入指纹。这个模式每帧都要渲染，
    /// 内容没动就直接复用，长稿才不会边打字边重算。
    pub(crate) cache: Option<(u64, diff::ManuscriptDiff)>,
    /// 与 `cache` 同一次重算的花脸稿与联动表（右栏预览用）。
    pub(crate) redline: Option<super::version_diff::RedlineView>,
    /// 下一帧把右栏预览的锚点滚进视野（导航、点左栏之后置位，画完清掉）。
    pub(crate) preview_scroll: bool,
    /// 右栏预览临时标亮的块（点了未改动的块时）；为 None 时标亮当前焦点变更。
    pub(crate) preview_target: Option<Range<usize>>,
    /// 上一帧右栏预览里悬停的变更，左栏据此描边。
    pub(crate) preview_hover: Option<usize>,
    /// 拖动分隔条、收起时间轴时冻结右栏版面的缩放状态（见 `preview::freeze`）。
    pub(crate) preview_freeze: crate::preview::ScaleFreeze,
    /// 对照基准（换稿件 / 换基准版时读一次库）。
    pub(crate) baseline: Option<super::version_diff::Baseline>,
    /// 当前正文聚成的变更块（可编辑统一 diff 的数据）。
    pub(crate) hunks: Vec<super::diff_hunks::Hunk>,
    /// `cache` 对应的正文哈希。
    pub(crate) text_hash: u64,
    /// `cache` 对应的文档要素：要素没变就不重算字段对照。
    pub(crate) last_draft: Option<crate::models::DraftInput>,
    /// 花脸稿与差异块重算防抖：`(输入哈希（正文+要素）, 开始等待的时刻)`。
    pub(crate) redline_wait: Option<(u64, f64)>,
    /// 正在后台算的花脸稿：`((稿件, 基准版), 正文哈希)`。
    pub(crate) redline_in_flight: Option<((i64, i64), u64)>,
    /// 下一帧把编辑器光标移到这个字节位置并滚过去（F7、点右栏、还原之后）。
    pub(crate) editor_jump: Option<usize>,
    /// 上一帧编辑器光标所在的源码行。光标真的换了行才让焦点跟过去——
    /// F7 刚发出跳转的那一帧，光标还停在旧行，不能把焦点拉回去。
    pub(crate) editor_cursor_line: Option<usize>,
}

/// 审校区的查找/替换条。匹配结果按（正文哈希+长度、查询、大小写、正则）缓存，
/// 编辑或改查询后自动失效，避免每帧在查找条与编辑器里各跑一次正则编译与全文匹配。
#[derive(Default)]
pub(crate) struct MarkdownFindState {
    pub(crate) open: bool,
    pub(crate) query: String,
    pub(crate) replacement: String,
    pub(crate) case_sensitive: bool,
    pub(crate) regex: bool,
    pub(crate) current: usize,
    pub(crate) focus_query: bool,
    /// 上次替用户选中命中时的（序号、查询、大小写、正则）。只在它变了才重新选中，
    /// 否则每帧都把光标拽回命中处，用户在别处点击、输入都会被抢回去。
    pub(crate) synced: Option<(usize, String, bool, bool)>,
    match_cache: std::cell::RefCell<Option<FindMatchCache>>,
}

struct FindMatchCache {
    text_hash: u64,
    text_len: usize,
    query: String,
    case_sensitive: bool,
    regex: bool,
    matches: std::sync::Arc<Vec<Range<usize>>>,
    error: Option<String>,
}

impl MarkdownFindState {
    /// 当前查询下的非重叠匹配与正则编译错误；输入未变时复用同一份 `Arc`。
    pub(crate) fn matches(
        &self,
        text: &str,
    ) -> (std::sync::Arc<Vec<Range<usize>>>, Option<String>) {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let text_hash = hasher.finish();
        let mut slot = self.match_cache.borrow_mut();
        if let Some(cached) = slot.as_ref()
            && cached.text_hash == text_hash
            && cached.text_len == text.len()
            && cached.query == self.query
            && cached.case_sensitive == self.case_sensitive
            && cached.regex == self.regex
        {
            return (std::sync::Arc::clone(&cached.matches), cached.error.clone());
        }
        let (matches, error) =
            match markdown_matches_mode(text, &self.query, self.case_sensitive, self.regex) {
                Ok(found) => (std::sync::Arc::new(found), None),
                Err(error) => (std::sync::Arc::new(Vec::new()), Some(error)),
            };
        *slot = Some(FindMatchCache {
            text_hash,
            text_len: text.len(),
            query: self.query.clone(),
            case_sensitive: self.case_sensitive,
            regex: self.regex,
            matches: std::sync::Arc::clone(&matches),
            error: error.clone(),
        });
        (matches, error)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum FindAction {
    Previous,
    Next,
    Replace,
    ReplaceAll,
}

pub(crate) fn find_query_id() -> egui::Id {
    egui::Id::unique("gw-markdown-find-query")
}

/// 返回非重叠匹配的 UTF-8 字节范围，正好可以安全交给 `String::replace_range`。
#[cfg(test)]
pub(crate) fn markdown_matches(text: &str, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    markdown_matches_mode(text, query, case_sensitive, false).unwrap_or_default()
}

/// 按普通文本或正则表达式返回非重叠匹配；正则无效时把编译错误交给界面展示。
pub(crate) fn markdown_matches_mode(
    text: &str,
    query: &str,
    case_sensitive: bool,
    regex_mode: bool,
) -> Result<Vec<Range<usize>>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = if regex_mode {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let regex = regex::RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .build()
        .map_err(|error| error.to_string())?;
    Ok(regex
        .find_iter(text)
        .map(|matched| matched.start()..matched.end())
        .collect())
}

pub(crate) fn expanded_replacement(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    regex_mode: bool,
    range: &Range<usize>,
) -> String {
    if !regex_mode {
        return replacement.to_string();
    }
    let Ok(regex) = regex::RegexBuilder::new(query)
        .case_insensitive(!case_sensitive)
        .build()
    else {
        return replacement.to_string();
    };
    let Some(captures) = regex.captures_at(text, range.start) else {
        return replacement.to_string();
    };
    if captures.get(0).map(|matched| matched.range()) != Some(range.clone()) {
        return replacement.to_string();
    }
    let mut expanded = String::new();
    captures.expand(replacement, &mut expanded);
    expanded
}

/// 把编辑框的光标挪到源码的 `offset` 字节处，聚焦并滚动到可见位置。
pub(crate) fn jump_to_source(
    ui: &mut egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    offset: usize,
) {
    jump_to_source_in(ui, output, text, offset, editor_id());
}

/// 与 [`jump_to_source`] 相同，但把光标写入指定的 TextEdit 状态 Id（版本对照 diff 编辑框用
/// `diff_editor_id()`，不写进源码编辑框状态）。
pub(crate) fn jump_to_source_in(
    ui: &mut egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    offset: usize,
    state_id: egui::Id,
) {
    // egui 的光标按字符计，源码范围按字节计，这里换算一次；
    // 位置退到最近的字符边界，避免正文已改动时从半个汉字中间切开。
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let index = text[..offset].chars().count();
    let cursor = egui::text::CCursor::new(index);
    let mut state = output.state.clone();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
    state.store(ui.ctx(), state_id);
    ui.ctx().memory_mut(|memory| memory.request_focus(state_id));
    // egui 只在光标“变化”时自动滚动，程序设定的光标不算，只能自己滚。
    let rect = output
        .galley
        .pos_from_cursor(cursor)
        .translate(output.galley_pos.to_vec2());
    ui.scroll_to_rect(rect, Some(egui::Align::Center));
}

/// 在插入点的一侧要补几个换行，才能让插入的块级内容独占段落。
///
/// `before` 为真时看的是插入点之前那半段（补在它后面），否则看之后那半段。
/// 那一侧已经是空的（插在文首/文末）就什么都不补。
pub(crate) fn blank_line_padding(side: &str, before: bool) -> &'static str {
    if side.is_empty() {
        return "";
    }
    let (one, two) = if before {
        (side.ends_with('\n'), side.ends_with("\n\n"))
    } else {
        (side.starts_with('\n'), side.starts_with("\n\n"))
    };
    match (two, one) {
        (true, _) => "",
        (false, true) => "\n",
        (false, false) => "\n\n",
    }
}

/// 选中查找命中的完整字节范围，并把当前命中滚动到编辑器中央。
pub(crate) fn select_source_range(
    ui: &mut egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    range: Range<usize>,
) {
    if range.is_empty()
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return;
    }
    let start = egui::text::CCursor::new(text[..range.start].chars().count());
    let end = egui::text::CCursor::new(text[..range.end].chars().count());
    let mut state = output.state.clone();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(start, end)));
    state.store(ui.ctx(), editor_id());
    let rect = output
        .galley
        .pos_from_cursor(end)
        .translate(output.galley_pos.to_vec2());
    ui.scroll_to_rect(rect, Some(egui::Align::Center));
}

impl DraftPage<'_> {
    /// 审校区顶栏：显示方式切换、缩放、以及作用于当前稿件的几个动作。
    /// VS Code 风格的紧凑查找/替换条：Enter / Shift+Enter 在命中间移动，
    /// 当前命中同时选中源码，并在公文预览中标亮它所在的版式块。
    pub(crate) fn markdown_find_ui(&mut self, ui: &mut egui::Ui) {
        // 有模态盖着时 Esc 归模态，不能先被查找条吃掉。
        if crate::modal::takes_keys(ui)
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.close_markdown_find();
            return;
        }

        let (matches, regex_error) = self.doc.markdown_find.matches(&self.doc.generated_markdown);
        if matches.is_empty() {
            self.doc.markdown_find.current = 0;
        } else {
            self.doc.markdown_find.current = self.doc.markdown_find.current.min(matches.len() - 1);
        }
        let sync_key = (
            self.doc.markdown_find.current,
            self.doc.markdown_find.query.clone(),
            self.doc.markdown_find.case_sensitive,
            self.doc.markdown_find.regex,
        );
        if !matches.is_empty() && self.doc.markdown_find.synced.as_ref() != Some(&sync_key) {
            self.select_find_match(matches.get(self.doc.markdown_find.current).cloned());
            self.doc.markdown_find.synced = Some(sync_key);
        }

        let mut action = None;
        let mut query_changed = false;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.strong("查找");
            let input_width = (ui.available_width() - 250.0).clamp(120.0, 300.0);
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.doc.markdown_find.query)
                    .id(find_query_id())
                    .desired_width(input_width)
                    .hint_text("输入要查找的文字"),
            );
            if self.doc.markdown_find.focus_query {
                response.request_focus();
                self.doc.markdown_find.focus_query = false;
            }
            query_changed = response.changed();
            if response.has_focus() {
                if ui.input_mut(|input| input.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter))
                {
                    action = Some(FindAction::Previous);
                } else if ui
                    .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
                {
                    action = Some(FindAction::Next);
                }
            }

            let count = if self.doc.markdown_find.query.is_empty() {
                "无结果".to_string()
            } else if matches.is_empty() {
                "0 个结果".to_string()
            } else {
                format!("{} / {}", self.doc.markdown_find.current + 1, matches.len())
            };
            ui.label(egui::RichText::new(count).color(theme::text_muted()));
            if theme::icon_button_enabled(
                ui,
                !matches.is_empty(),
                theme::Icon::ChevronUp,
                "上一个匹配（Shift+Enter）",
            )
            .clicked()
            {
                action = Some(FindAction::Previous);
            }
            if theme::icon_button_enabled(
                ui,
                !matches.is_empty(),
                theme::Icon::ChevronDown,
                "下一个匹配（Enter）",
            )
            .clicked()
            {
                action = Some(FindAction::Next);
            }
            let case_response = ui
                .add(
                    egui::Button::new("Aa")
                        .selected(self.doc.markdown_find.case_sensitive)
                        .min_size(egui::vec2(28.0, 26.0)),
                )
                .on_hover_text("区分大小写");
            if case_response.clicked() {
                self.doc.markdown_find.case_sensitive = !self.doc.markdown_find.case_sensitive;
                query_changed = true;
            }
            let regex_response = ui
                .add(
                    egui::Button::new(".*")
                        .selected(self.doc.markdown_find.regex)
                        .min_size(egui::vec2(28.0, 26.0)),
                )
                .on_hover_text("使用正则表达式；替换内容支持 $1 和 $name 捕获组");
            if regex_response.clicked() {
                self.doc.markdown_find.regex = !self.doc.markdown_find.regex;
                query_changed = true;
            }
            if theme::icon_button(ui, theme::Icon::X, "关闭查找（Esc）").clicked() {
                close = true;
            }
        });
        if let Some(error) = &regex_error {
            ui.colored_label(warn(), format!("正则表达式无效：{error}"));
        }
        let body_editable = self.doc.can_edit_body();
        ui.horizontal(|ui| {
            ui.strong("替换");
            let can_replace = body_editable && !matches.is_empty();
            if !body_editable {
                ui.weak("只读仅可查找");
            }
            let input_width = (ui.available_width() - 260.0).clamp(120.0, 300.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.doc.markdown_find.replacement)
                    .desired_width(input_width)
                    .hint_text("输入替换文字")
                    .interactive(body_editable),
            );
            if ui
                .add_enabled(can_replace, egui::Button::new("替换"))
                .on_disabled_hover_text("只读稿件不能替换正文")
                .clicked()
            {
                action = Some(FindAction::Replace);
            }
            if ui
                .add_enabled(can_replace, egui::Button::new("全部替换"))
                .on_disabled_hover_text("只读稿件不能替换正文")
                .clicked()
            {
                action = Some(FindAction::ReplaceAll);
            }
            self.batch_edit_undo_ui(ui);
        });

        if close {
            self.close_markdown_find();
            return;
        }
        if query_changed {
            self.doc.markdown_find.current = 0;
            let (refreshed, _) = self.doc.markdown_find.matches(&self.doc.generated_markdown);
            self.select_find_match(refreshed.first().cloned());
            return;
        }
        if let Some(action) = action {
            self.run_find_action(ui.ctx(), action, matches.as_ref().clone());
        }
    }

    pub(crate) fn close_markdown_find(&mut self) {
        self.doc.markdown_find.open = false;
        self.doc.markdown_find.synced = None;
        self.doc.pending_source_selection = None;
        self.doc.pending_render_jump = false;
        self.doc.preview_anchor = None;
    }

    pub(crate) fn select_find_match(&mut self, range: Option<Range<usize>>) {
        self.doc.pending_source_jump = None;
        let Some(range) = range else {
            self.doc.preview_anchor = None;
            self.doc.preview_cursor_line = None;
            self.doc.pending_source_selection = None;
            self.doc.pending_render_jump = false;
            return;
        };
        self.doc.pending_source_selection = Some(range.clone());
        self.doc.pending_render_jump = true;
        // 记下命中所在的段：单栏模式里光标离开这一段时撤销高亮（对照模式
        // 则由光标跟随每帧重写），不登记的话查找高亮会被当成残留立即清掉。
        self.doc.preview_cursor_line = Some(
            self.doc.generated_markdown[..range.start.min(self.doc.generated_markdown.len())]
                .rfind('\n')
                .map_or(0, |index| index + 1),
        );
        self.doc.preview_anchor =
            self.doc
                .generated_markdown
                .get(range.clone())
                .map(|text| PreviewAnchor {
                    range,
                    text: text.to_owned(),
                });
    }

    pub(crate) fn run_find_action(
        &mut self,
        ctx: &egui::Context,
        action: FindAction,
        matches: Vec<Range<usize>>,
    ) {
        if matches.is_empty() {
            return;
        }
        match action {
            FindAction::Previous => {
                self.doc.markdown_find.current = if self.doc.markdown_find.current == 0 {
                    matches.len() - 1
                } else {
                    self.doc.markdown_find.current - 1
                };
                self.select_find_match(matches.get(self.doc.markdown_find.current).cloned());
            }
            FindAction::Next => {
                self.doc.markdown_find.current =
                    (self.doc.markdown_find.current + 1) % matches.len();
                self.select_find_match(matches.get(self.doc.markdown_find.current).cloned());
            }
            FindAction::Replace => {
                if !self.doc.can_edit_body() {
                    *self.status = "只读稿件不能替换正文。".into();
                    return;
                }
                let range = matches[self.doc.markdown_find.current].clone();
                let replacement = self.find_replacement(&range);
                let mut updated = self.doc.generated_markdown.clone();
                updated.replace_range(range.clone(), &replacement);
                let next_offset = range.start + replacement.len();
                let refreshed = markdown_matches_mode(
                    &updated,
                    &self.doc.markdown_find.query,
                    self.doc.markdown_find.case_sensitive,
                    self.doc.markdown_find.regex,
                )
                .unwrap_or_default();
                self.doc.markdown_find.current = refreshed
                    .iter()
                    .position(|candidate| candidate.start >= next_offset)
                    .unwrap_or(0);
                crate::draft_page::diff_editor::replace_with_undo_for_key(
                    ctx,
                    self.doc.key,
                    true,
                    &mut self.doc.generated_markdown,
                    updated,
                    next_offset..next_offset,
                );
                self.select_find_match(refreshed.get(self.doc.markdown_find.current).cloned());
                *self.status = "已替换当前匹配。".into();
            }
            FindAction::ReplaceAll => {
                if !self.doc.can_edit_body() {
                    *self.status = "只读稿件不能替换正文。".into();
                    return;
                }
                let count = matches.len();
                let before = self.doc.generated_markdown.clone();
                let mut updated = before.clone();
                if self.doc.markdown_find.regex {
                    let pattern = self.doc.markdown_find.query.clone();
                    if let Ok(regex) = regex::RegexBuilder::new(&pattern)
                        .case_insensitive(!self.doc.markdown_find.case_sensitive)
                        .build()
                    {
                        updated = regex
                            .replace_all(&before, self.doc.markdown_find.replacement.as_str())
                            .into_owned();
                    }
                } else {
                    for range in matches.into_iter().rev() {
                        updated.replace_range(range, &self.doc.markdown_find.replacement);
                    }
                }
                if updated == before {
                    *self.status = "替换内容与原文字相同，未做修改。".into();
                    return;
                }
                let caret_before = crate::draft_page::editor_cursor(ctx, &before)
                    .unwrap_or(0)
                    .min(before.len());
                crate::draft_page::diff_editor::replace_with_undo_for_key(
                    ctx,
                    self.doc.key,
                    true,
                    &mut self.doc.generated_markdown,
                    updated.clone(),
                    caret_before.min(updated.len())..caret_before.min(updated.len()),
                );
                self.doc.batch_edit_undo = Some(crate::draft_page::BatchEditUndo {
                    label: "全部替换".to_string(),
                    before_markdown: before,
                    after_markdown: updated,
                    caret_before,
                    created_at: ctx.input(|input| input.time),
                });
                self.doc.markdown_find.current = 0;
                self.select_find_match(None);
                *self.status = format!("已替换 {count} 处匹配（可按 Ctrl+Z 撤销）。");
            }
        }
    }

    pub(crate) fn find_replacement(&self, range: &Range<usize>) -> String {
        expanded_replacement(
            &self.doc.generated_markdown,
            &self.doc.markdown_find.query,
            &self.doc.markdown_find.replacement,
            self.doc.markdown_find.case_sensitive,
            self.doc.markdown_find.regex,
            range,
        )
    }
}

#[cfg(test)]
mod find_cache_tests {
    use super::MarkdownFindState;
    use std::sync::Arc;

    #[test]
    fn find_matches_reuse_arc_until_input_changes() {
        let mut state = MarkdownFindState {
            query: "重点".to_string(),
            ..Default::default()
        };
        let text = "重点一，普通段落；重点二。";
        let (first, err1) = state.matches(text);
        let (second, err2) = state.matches(text);
        assert!(err1.is_none() && err2.is_none());
        assert_eq!(first.len(), 2);
        assert!(Arc::ptr_eq(&first, &second), "未改输入应命中缓存");

        state.query = "普通".into();
        let (third, _) = state.matches(text);
        assert!(!Arc::ptr_eq(&first, &third));
        assert_eq!(third.len(), 1);

        state.case_sensitive = true;
        state.regex = true;
        state.query = "[".into();
        let (bad, err_bad) = state.matches(text);
        assert!(bad.is_empty() && err_bad.is_some());
        let (bad_again, _) = state.matches(text);
        assert!(Arc::ptr_eq(&bad, &bad_again), "正则错误也走缓存");
    }
}
