//! 全局快捷查找与命令面板：可打开已有对象/页面，也可执行当前可用的起草页命令。
//! 命令统一走 DraftPage 与 DraftAction 既有路径，不绕过只读、密级确认或撤销保护。

mod commands;
mod index;
mod ui;
mod view;

pub(super) use ui::search_id;

use super::{GongwenApp, ManuscriptFilter, NavPage};
use crate::draft_page::DocKey;
use crate::models::ManuscriptStatus;
use commands::CommandId;
use eframe::egui;
use index::Entry;
use nucleo_matcher::{Config, Matcher};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Document(DocKey),
    Manuscript(i64),
    /// 正文命中：打开稿件后把查找条定位到这句。
    ManuscriptBody {
        id: i64,
        query: String,
    },
    Vocabulary(u64),
    Page(NavPage),
    NewDocument,
    Command(CommandId),
    #[cfg(feature = "task-assistant")]
    Task(String),
}

pub(super) struct QuickFind {
    entries: Vec<Entry>,
    /// 标题/页面等固定条目数；正文命中追加在它后面，换查询时截掉。
    base_count: usize,
    /// 当前正文命中对应的查询；空串表示还没查过。
    content_query: String,
    query: String,
    ranked_query: String,
    results: Vec<usize>,
    selected: usize,
    matcher: Matcher,
    focus_search: bool,
    pub(super) previous_focus: Option<egui::Id>,
    composing: bool,
    /// 稿件库/任务库/正文检索等加载警告。
    warning: Option<String>,
    /// 禁用命令执行被拒后的临时提示；改查询或上下键换选中项即清除。
    command_notice: Option<String>,
}

impl QuickFind {
    fn new(entries: Vec<Entry>, warning: Option<String>) -> Self {
        let base_count = entries.len();
        Self {
            entries,
            base_count,
            content_query: String::new(),
            query: String::new(),
            ranked_query: String::new(),
            results: Vec::new(),
            selected: 0,
            matcher: Matcher::new(Config::DEFAULT),
            focus_search: true,
            previous_focus: None,
            composing: false,
            warning,
            command_notice: None,
        }
    }

    fn refresh_results(&mut self) {
        if self.query == self.ranked_query {
            return;
        }
        self.command_notice = None;
        self.results = if self.query.trim().is_empty() {
            Vec::new()
        } else {
            index::rank(&self.entries, &self.query, &mut self.matcher)
        };
        self.results.truncate(ui::MAX_RESULTS);
        self.ranked_query.clone_from(&self.query);
        self.selected = 0;
    }

    /// 把正文命中追加到固定条目后面；同一查询不重复追加。
    fn set_content_hits(&mut self, query: &str, hits: Vec<crate::platform::search::SearchHit>) {
        if self.content_query == query {
            return;
        }
        self.entries.truncate(self.base_count);
        for hit in hits {
            let snippet = hit
                .snippets
                .first()
                .map(|snippet| snippet.text.as_str())
                .unwrap_or("");
            let subtitle = if snippet.is_empty() {
                "正文命中".to_string()
            } else {
                format!("正文：{snippet}")
            };
            self.entries.push(
                Entry::new(
                    hit.title,
                    subtitle,
                    &format!("{query} {snippet}"),
                    Target::ManuscriptBody {
                        id: hit.manuscript_id,
                        query: query.to_string(),
                    },
                )
                .with_badge("正文"),
            );
        }
        self.content_query = query.to_string();
        self.ranked_query.clear();
        self.refresh_results();
    }

    fn clear_content_hits(&mut self) {
        if self.content_query.is_empty() && self.entries.len() == self.base_count {
            return;
        }
        self.entries.truncate(self.base_count);
        self.content_query.clear();
        self.ranked_query.clear();
        self.refresh_results();
    }

    fn selected_target(&self) -> Option<Target> {
        let index = *self.results.get(self.selected)?;
        Some(self.entries.get(index)?.target.clone())
    }
}

impl GongwenApp {
    pub(crate) fn open_quick_find(&mut self) {
        let mut entries = Vec::new();
        // 打开的工作稿排在前面，查找的是当前标题，不是上一次落库的旧标题。
        for doc in &self.docs {
            let number = if doc.draft.kind.has_document_number()
                && !doc.draft.profile.document_number.trim().is_empty()
            {
                let year = doc.draft.document_year();
                if year.is_empty() {
                    format!(
                        "{}{}号",
                        doc.draft.profile.department_code.trim(),
                        doc.draft.profile.document_number.trim()
                    )
                } else {
                    format!(
                        "{}〔{}〕{}号",
                        doc.draft.profile.department_code.trim(),
                        year,
                        doc.draft.profile.document_number.trim()
                    )
                }
            } else {
                doc.draft.kind.label().to_string()
            };
            entries.push(
                Entry::new(
                    doc.title(),
                    format!("{} · {}", number, doc.record_status.label()),
                    &format!(
                        "{} {} {}",
                        doc.draft.profile.department_code,
                        doc.draft.document_year(),
                        doc.draft.profile.document_number
                    ),
                    Target::Document(doc.key),
                )
                .with_badge(
                    if matches!(
                        doc.record_status,
                        ManuscriptStatus::Published | ManuscriptStatus::Archived
                    ) {
                        "只读"
                    } else {
                        "已打开"
                    },
                ),
            );
        }
        let warning = match self.manuscript_store.as_ref() {
            Some(store) => match store.search_rows() {
                Ok(rows) => {
                    for row in rows {
                        if self
                            .docs
                            .iter()
                            .any(|doc| doc.manuscript_id == Some(row.id))
                        {
                            continue;
                        }
                        let number = if row.kind.has_document_number() {
                            row.number_label()
                        } else {
                            row.kind.label().to_string()
                        };
                        let title = if row.title.trim().is_empty() {
                            "未命名公文".to_string()
                        } else {
                            row.title
                        };
                        let entry = Entry::new(
                            title,
                            format!("{} · {} · {}", number, row.status.label(), row.doc_date),
                            &format!("{} {}", number, row.doc_date),
                            Target::Manuscript(row.id),
                        );
                        entries.push(
                            if matches!(
                                row.status,
                                ManuscriptStatus::Published | ManuscriptStatus::Archived
                            ) {
                                entry.with_badge("只读")
                            } else {
                                entry
                            },
                        );
                    }
                    None
                }
                Err(error) => Some(format!(
                    "稿件列表读取失败：{error:#}。仍可查找已打开稿件、词库、页面和命令。"
                )),
            },
            None => Some("稿件库不可用，仍可查找已打开稿件、词库、页面和命令。".to_string()),
        };
        #[cfg(feature = "task-assistant")]
        let mut warning = warning;
        #[cfg(feature = "task-assistant")]
        if let Some(store) = self.task_store.as_ref() {
            match store.list(false) {
                Ok(tasks) => {
                    for task in tasks {
                        entries.push(Entry::new(
                            task.name,
                            format!("任务助手 · {} · {}", task.status.as_str(), task.next_step),
                            &format!("{} {}", task.owner_name, task.category),
                            Target::Task(task.id),
                        ));
                    }
                }
                Err(error) => {
                    warning = Some(format!("任务列表读取失败：{error:#}。仍可查找其他对象。"))
                }
            }
        } else if warning.is_none() {
            warning = Some("任务助手数据库不可用。".into());
        }
        for entry in &self.config.vocabulary {
            entries.push(
                Entry::new(
                    entry.canonical.clone(),
                    format!("{} · 标准词库", entry.category.label()),
                    &format!(
                        "{} {} {}",
                        entry.external_name,
                        entry.aliases.join(" "),
                        entry.code
                    ),
                    Target::Vocabulary(entry.id),
                )
                .with_icon(match entry.category {
                    crate::models::VocabularyCategory::Unit => crate::theme::Icon::Building,
                    crate::models::VocabularyCategory::Person => crate::theme::Icon::UserPlus,
                }),
            );
        }
        for page in [
            NavPage::Manuscript,
            NavPage::Vocabulary,
            NavPage::Proofread,
            NavPage::Lexicon,
            NavPage::ImeTable,
            #[cfg(feature = "ai-workbench")]
            NavPage::Knowledge,
            #[cfg(feature = "ai-workbench")]
            NavPage::Wiki,
            #[cfg(feature = "task-assistant")]
            NavPage::TaskAssistant,
            #[cfg(feature = "ai-workbench")]
            NavPage::AiPrompts,
            NavPage::Settings,
        ] {
            // 四张词表在主菜单里收进了「词库」子菜单，副标题点明位置，
            // 别名让「词库」「错别字」「码表」这类说法也能搜到。
            let (path, aliases) = match page {
                NavPage::Vocabulary => ("常用页面 · 词库", "词库 单位 人员 联系人 规范名称"),
                NavPage::Proofread => ("常用页面 · 词库", "词库 错别字 纠错 建议写法"),
                NavPage::Lexicon => ("常用页面 · 词库", "词库 公文用词 语料"),
                NavPage::ImeTable => ("常用页面 · 词库", "词库 输入法 编码 查码 码表"),
                #[cfg(feature = "task-assistant")]
                NavPage::TaskAssistant => ("任务与进展", "任务 下一步 期限 阻塞 待办"),
                _ => ("常用页面", ""),
            };
            entries.push(Entry::new(
                page.label().into(),
                path.into(),
                aliases,
                Target::Page(page),
            ));
        }
        entries.push(Entry::new(
            "新建空白文档".into(),
            "常用操作".into(),
            "新建公文",
            Target::NewDocument,
        ));
        // 起草页命令表：标题、拼音与首字母都由 Entry 统一索引；禁用的命令带原因展示。
        entries.extend(commands::command_entries(self));
        self.quick_find = Some(QuickFind::new(entries, warning));
    }

    pub(crate) fn quick_find_window(&mut self, ctx: &egui::Context) {
        if let Some(mut state) = self.quick_find.take() {
            // 浮层开着期间后台任务/入库/只读状态可能变化，每帧同步命令可用性快照。
            commands::refresh_command_availability(self, &mut state.entries);
            self.quick_find = Some(state);
        }
        let Some(state) = self.quick_find.as_mut() else {
            return;
        };
        if state.focus_search {
            state.previous_focus = ctx.memory(|memory| memory.focused());
        }
        let response = ui::modal(ctx).show(ctx, |ui| state.ui(ui));
        let (query, target, close) = (
            state.query.trim().to_string(),
            response.inner.0.clone(),
            response.inner.1 || response.should_close(),
        );
        let previous_focus = state.previous_focus;
        let needs_body = query.chars().count() >= 2 && state.content_query != query;
        let clear_body = query.chars().count() < 2 && !state.content_query.is_empty();

        if let Some(Target::Command(id)) = target
            && let Err(reason) = commands::availability(id, self)
        {
            // 禁用的命令不执行也不关闭浮层，在列表上方单独给出原因，不覆盖加载警告。
            if let Some(state) = self.quick_find.as_mut() {
                state.command_notice = Some(reason.to_string());
            }
            ctx.request_repaint();
            return;
        }

        if target.is_some() || close {
            self.quick_find = None;
            ctx.memory_mut(|memory| {
                memory.surrender_focus(ui::search_id());
                if target.is_none()
                    && let Some(id) = previous_focus
                {
                    memory.request_focus(id);
                }
            });
            if let Some(target) = target {
                self.open_quick_find_target(target, ctx);
            }
            return;
        }

        if needs_body {
            let result = self
                .manuscript_store
                .as_ref()
                .map(|store| store.search_content(&query, 20));
            if let Some(state) = self.quick_find.as_mut() {
                match result {
                    Some(Ok(hits)) => state.set_content_hits(&query, hits),
                    Some(Err(error)) => {
                        state.set_content_hits(&query, Vec::new());
                        state.warning = Some(format!("正文检索失败：{error:#}"));
                    }
                    None => {}
                }
            }
            ctx.request_repaint();
        } else if clear_body {
            if let Some(state) = self.quick_find.as_mut() {
                state.clear_content_hits();
            }
            ctx.request_repaint();
        }
    }

    fn open_quick_find_target(&mut self, target: Target, ctx: &egui::Context) {
        match target {
            Target::Document(key) => {
                if let Some(index) = self.docs.iter().position(|doc| doc.key == key) {
                    if self.docs[index].record_status == ManuscriptStatus::Archived
                        && let Some(id) = self.docs[index].manuscript_id
                    {
                        self.open_page(NavPage::Manuscript);
                        self.refresh_detail(id);
                    } else {
                        self.activate_doc(index);
                    }
                }
            }
            Target::Manuscript(id) => {
                // 打开时重新核对状态，查找列表不能绕过归档限制。
                let result = self
                    .manuscript_store
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("稿件库不可用"))
                    .and_then(|store| store.manuscript_brief(id));
                match result {
                    Ok(Some(record)) if record.status == ManuscriptStatus::Archived => {
                        self.manuscript_filter = ManuscriptFilter::default();
                        self.manuscript_filter_edited_at = None;
                        self.manuscript_dirty = true;
                        self.open_page(NavPage::Manuscript);
                        self.refresh_detail(id);
                    }
                    Ok(Some(_)) => self.open_in_editor(id),
                    Ok(None) => self.status = "稿件不存在或已被删除，请重新查找。".into(),
                    Err(error) => self.status = format!("打开稿件失败：{error:#}"),
                }
            }
            Target::ManuscriptBody { id, query } => self.open_in_editor_at_query(id, &query),
            Target::Vocabulary(id) => {
                self.vocabulary_filter.clear();
                self.vocabulary_selected = Some(id);
                self.open_page(NavPage::Vocabulary);
            }
            Target::Page(page) => self.open_page(page),
            Target::NewDocument => self.new_blank_manuscript(),
            Target::Command(id) => commands::run(self, id, ctx),
            #[cfg(feature = "task-assistant")]
            Target::Task(id) => {
                self.open_page(NavPage::TaskAssistant);
                self.task_ui.selected = Some(id);
                if self.task_ui.draft.is_some() {
                    self.task_ui.notice =
                        Some("已保留未保存草稿；保存或放弃编辑后可查看所选任务。".into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TemplateKind;
    use crate::platform::search::{SearchHit, Snippet};

    fn body_hit(id: i64, snippet: &str) -> SearchHit {
        SearchHit {
            manuscript_id: id,
            title: format!("稿件 {id}"),
            kind: TemplateKind::OfficialLetter,
            doc_date: "2026-01-01".into(),
            score: -1.0,
            snippets: vec![Snippet {
                text: snippet.into(),
                span: 0..snippet.len(),
            }],
        }
    }

    #[test]
    fn body_hits_append_after_base_entries_and_clear_back() {
        let entries = vec![Entry::new(
            "甲稿".into(),
            "草稿".into(),
            "",
            Target::Manuscript(1),
        )];
        let mut state = QuickFind::new(entries, None);
        state.query = "防汛".into();
        state.set_content_hits("防汛", vec![body_hit(2, "正文：防汛值班")]);
        assert_eq!(state.entries.len(), 2);
        assert_eq!(
            state.selected_target(),
            Some(Target::ManuscriptBody {
                id: 2,
                query: "防汛".into(),
            })
        );

        state.clear_content_hits();
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.content_query, "");
    }

    #[test]
    fn command_notice_preserves_load_warning_and_clears_on_query_change() {
        use crate::models::ManuscriptStatus;
        let ctx = egui::Context::default();
        crate::theme::configure_icons(&ctx);
        crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let raw = |events: Vec<egui::Event>| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        };

        // 同时制造「初始加载警告」（稿件库不可用）与「只读稿禁用命令」。
        let mut app = crate::app::management_samples::fixture();
        app.manuscript_store = None;
        app.docs[0].manuscript_id = Some(9);
        app.docs[0].record_status = ManuscriptStatus::Published;
        app.docs[0].generated_markdown = "正文。".into();
        app.open_quick_find();
        let initial_warning = app.quick_find.as_ref().unwrap().warning.clone();
        assert!(initial_warning.is_some(), "无稿件库时应有初始加载警告");
        assert!(app.quick_find.as_ref().unwrap().command_notice.is_none());

        crate::test_support::run_ui(&ctx, raw(vec![]), |_| app.quick_find_window(&ctx));
        {
            let state = app.quick_find.as_mut().unwrap();
            state.query = "加粗选中文本".to_string();
            state.ranked_query.clear();
            state.refresh_results();
            assert!(
                state.command_notice.is_none(),
                "查询变化触发 refresh_results 时清空旧的命令提示"
            );
            let pos = state
                .results
                .iter()
                .position(|&i| {
                    matches!(
                        state.entries[i].target,
                        Target::Command(commands::CommandId::Bold)
                    )
                })
                .unwrap();
            state.selected = pos;
        }
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        crate::test_support::run_ui(&ctx, raw(vec![enter]), |_| app.quick_find_window(&ctx));

        {
            let state = app.quick_find.as_ref().unwrap();
            assert!(
                state.command_notice.is_some(),
                "禁用原因写入 command_notice"
            );
            assert_eq!(
                state.warning, initial_warning,
                "命令不可用原因绝不能覆盖初始加载警告 warning"
            );
        }

        // 修改查询后 command_notice 被清掉，warning 依旧保留。
        {
            let state = app.quick_find.as_mut().unwrap();
            state.query = "保存稿件".to_string();
        }
        crate::test_support::run_ui(&ctx, raw(vec![]), |_| app.quick_find_window(&ctx));
        let state = app.quick_find.as_ref().unwrap();
        assert!(state.command_notice.is_none(), "改查询后命令提示清空");
        assert_eq!(state.warning, initial_warning, "加载警告继续保留");
    }

    #[test]
    fn command_entries_refresh_enabled_and_subtitle_live() {
        use crate::models::ManuscriptStatus;
        let ctx = egui::Context::default();
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].manuscript_id = None;
        app.docs[0].record_status = ManuscriptStatus::Draft;
        app.docs[0].generated_markdown = "正文。".into();
        app.open_quick_find();

        let bold_state = |app: &GongwenApp| {
            app.quick_find
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .find(|e| matches!(e.target, Target::Command(commands::CommandId::Bold)))
                .map(|e| (e.enabled, e.subtitle.clone()))
                .unwrap()
        };
        assert!(bold_state(&app).0, "草稿初始加粗可用");

        // 浮层不关，后台把稿件变成已发布只读：下一帧命令面板条目同步变灰并写原因。
        app.docs[0].record_status = ManuscriptStatus::Published;
        app.docs[0].manuscript_id = Some(9);
        crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {
            app.quick_find_window(&ctx)
        });
        let (enabled, subtitle) = bold_state(&app);
        assert!(!enabled, "状态变为只读后加粗命令应立即同步为禁用");
        assert!(subtitle.contains("不可用"), "副标题同步原因：{subtitle}");

        // 退回草稿后下一帧恢复可用。
        app.docs[0].record_status = ManuscriptStatus::Draft;
        crate::test_support::run_ui(&ctx, egui::RawInput::default(), |_| {
            app.quick_find_window(&ctx)
        });
        let (enabled, subtitle) = bold_state(&app);
        assert!(enabled, "退回草稿后加粗命令恢复可用");
        assert!(!subtitle.contains("不可用"));
    }
}
