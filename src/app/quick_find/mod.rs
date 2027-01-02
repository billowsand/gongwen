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
use std::sync::atomic::{AtomicU64, Ordering};

/// 正文检索后台任务代次：每次需求变化都换新号，晚到的旧结果直接丢弃。
static BODY_SEARCH_TOKEN: AtomicU64 = AtomicU64::new(1);
/// 正文检索串行执行：排队中的任务拿到锁后先核对代次，已过期的直接跳过不再扫库。
static BODY_SEARCH_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// 输入停顿多久后才真正发起正文检索，避免逐键全库 FTS。
const BODY_SEARCH_DEBOUNCE_SECS: f64 = 0.12;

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
    #[cfg(feature = "task-assistant")]
    Plan(i64),
    #[cfg(feature = "task-assistant")]
    PlanLibrary {
        weekly: bool,
    },
}

pub(super) struct QuickFind {
    entries: Vec<Entry>,
    /// 标题/页面等固定条目数；正文命中追加在它后面，换查询时截掉。
    base_count: usize,
    /// 当前正文命中对应的查询；空串表示还没查过。
    content_query: String,
    /// 正文检索防抖/在途状态；token 不等于当前值时旧回调忽略。
    body_token: u64,
    body_scheduled: Option<String>,
    body_due_at: Option<f64>,
    body_in_flight: Option<String>,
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
            body_token: 0,
            body_scheduled: None,
            body_due_at: None,
            body_in_flight: None,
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

    /// 作废待发/在途的正文检索；之后到达的旧任务结果不再写回列表。
    fn cancel_body_search(&mut self) {
        // 同时推进全局代次，让已出队但尚未拿到检索锁的旧 worker 提前退出。
        BODY_SEARCH_TOKEN.fetch_add(1, Ordering::Relaxed);
        self.body_token = 0;
        self.body_scheduled = None;
        self.body_due_at = None;
        self.body_in_flight = None;
    }

    /// 为 `query` 登记一次防抖正文检索；已在等待或同词在途时不重复登记。
    fn schedule_body_search(&mut self, query: &str, now: f64) {
        if self.body_scheduled.as_deref() == Some(query)
            || self.body_in_flight.as_deref() == Some(query)
        {
            return;
        }
        self.body_token = BODY_SEARCH_TOKEN.fetch_add(1, Ordering::Relaxed);
        self.body_scheduled = Some(query.to_string());
        self.body_due_at = Some(now + BODY_SEARCH_DEBOUNCE_SECS);
        self.body_in_flight = None;
    }

    /// 防抖到点后取出本次要查的查询与代次。
    fn take_due_body_search(&mut self, now: f64) -> Option<(String, u64)> {
        let due = self.body_due_at?;
        if now < due {
            return None;
        }
        let query = self.body_scheduled.take()?;
        self.body_due_at = None;
        self.body_in_flight = Some(query.clone());
        Some((query, self.body_token))
    }

    /// 后台正文检索回包：只有代次仍匹配当前查询时采纳。
    fn apply_body_search_result(
        &mut self,
        query: &str,
        token: u64,
        result: anyhow::Result<Vec<crate::platform::search::SearchHit>>,
    ) -> bool {
        if self.body_token != token || self.body_in_flight.as_deref() != Some(query) {
            return false;
        }
        self.body_in_flight = None;
        match result {
            Ok(hits) => {
                if self
                    .warning
                    .as_deref()
                    .is_some_and(|warning| warning.starts_with("正文检索失败："))
                {
                    self.warning = None;
                }
                self.set_content_hits(query, hits);
            }
            Err(error) => {
                self.set_content_hits(query, Vec::new());
                self.warning = Some(format!("正文检索失败：{error:#}"));
            }
        }
        true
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
                    #[cfg(feature = "task-assistant")]
                    if let Ok(plan_rows) = store.search_plan_rows() {
                        for row in plan_rows {
                            let id = row.manuscript_id;
                            let is_weekly = row.is_weekly;
                            let archived = row.archived;
                            let title = row.title;
                            let kind_label = if is_weekly {
                                "周工作计划"
                            } else {
                                "路线图"
                            };
                            let title = if title.trim().is_empty() {
                                format!("未命名{kind_label}")
                            } else {
                                title
                            };
                            let subtitle = if archived {
                                format!("{kind_label} · 已归档")
                            } else {
                                kind_label.to_string()
                            };
                            let extra_aliases = if is_weekly {
                                "周计划 周工作 周台账 台账 weekly"
                            } else {
                                "年度路线图 路线 roadmap"
                            };
                            let aliases = format!("{kind_label} 计划 {extra_aliases}");
                            entries.push(
                                Entry::new(title, subtitle, &aliases, Target::Plan(id))
                                    .with_badge(if archived { "已归档" } else { "计划" }),
                            );
                        }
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
                    crate::models::VocabularyCategory::Person => crate::theme::Icon::User,
                }),
            );
        }
        for page in [
            NavPage::Manuscript,
            NavPage::IssueLedger,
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
        #[cfg(feature = "task-assistant")]
        for (weekly, title, aliases) in [
            (
                true,
                "周工作计划",
                "周计划 周工作 周台账 计划列表 计划分类 weekly",
            ),
            (false, "路线图", "年度路线图 路线 计划列表 计划分类 roadmap"),
        ] {
            entries.push(Entry::new(
                title.into(),
                "常用页面 · 稿件管理 · 计划分类".into(),
                aliases,
                Target::PlanLibrary { weekly },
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

        let Some(state) = self.quick_find.as_mut() else {
            return;
        };
        let now = ctx.input(|input| input.time);
        let mut launch: Option<(String, u64)> = None;
        let mut wait = None;
        if query.chars().count() < 2 {
            if !state.content_query.is_empty() || state.body_token != 0 {
                // 短查询清掉旧正文命中，并让在途旧结果作废。
                state.clear_content_hits();
                state.cancel_body_search();
                ctx.request_repaint();
            }
        } else if state.content_query != query && self.manuscript_store.is_some() {
            // 新词还没查完前先撤下旧词的正文命中，避免回车打开旧关键词定位。
            state.clear_content_hits();
            if state.body_scheduled.as_deref() == Some(query.as_str()) {
                if let Some((due_query, token)) = state.take_due_body_search(now) {
                    launch = Some((due_query, token));
                } else if let Some(due) = state.body_due_at {
                    wait = Some((due - now).max(0.001));
                }
            } else if state.body_in_flight.as_deref() != Some(query.as_str()) {
                state.schedule_body_search(&query, now);
                wait = Some(BODY_SEARCH_DEBOUNCE_SECS);
            }
        } else if state.body_token != 0 {
            // 结果已采纳；清掉可能残留的旧调度。
            state.cancel_body_search();
        }
        if let Some(seconds) = wait {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(seconds));
        }
        if let Some((body_query, token)) = launch {
            self.start_quick_find_body_search(ctx, body_query, token);
        }
    }

    /// 正文检索放后台：磁盘库另开连接避免占用 UI 线程；内存库（测试/极小库）留在本线程。
    fn start_quick_find_body_search(&mut self, ctx: &egui::Context, query: String, token: u64) {
        let Some(store) = self.manuscript_store.as_ref() else {
            if let Some(state) = self.quick_find.as_mut()
                && state.body_token == token
            {
                state.body_in_flight = None;
            }
            ctx.request_repaint();
            return;
        };
        if let Some(path) = store.source_path().map(std::path::Path::to_path_buf) {
            let work_query = query.clone();
            let done_query = query.clone();
            self.spawn_guarded_task(
                ctx,
                move || {
                    if BODY_SEARCH_TOKEN.load(Ordering::Relaxed) != token {
                        return Ok(Vec::new());
                    }
                    let _serial = BODY_SEARCH_MUTEX
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if BODY_SEARCH_TOKEN.load(Ordering::Relaxed) != token {
                        return Ok(Vec::new());
                    }
                    let store =
                        crate::manuscript::ManuscriptStore::open_readonly_for_search(&path)?;
                    store.search_content(&work_query, 20)
                },
                move |app, result| {
                    if let Some(state) = app.quick_find.as_mut() {
                        state.apply_body_search_result(&done_query, token, result);
                    }
                },
                move |app, _result| {
                    // 工作区已切换或锁定：结果丢弃，只清掉在途标记。
                    if let Some(state) = app.quick_find.as_mut()
                        && state.body_token == token
                    {
                        state.body_in_flight = None;
                    }
                },
            );
            return;
        }
        let result = store.search_content(&query, 20);
        if let Some(state) = self.quick_find.as_mut() {
            state.apply_body_search_result(&query, token, result);
        }
        ctx.request_repaint();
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
            Target::Plan(id) => self.open_plan_tab(id),
            #[cfg(feature = "task-assistant")]
            Target::PlanLibrary { weekly } => {
                self.manuscript_section = if weekly {
                    crate::app::work_plan::ManuscriptSection::Weekly
                } else {
                    crate::app::work_plan::ManuscriptSection::Roadmap
                };
                self.open_page(NavPage::Manuscript);
                self.remember_session();
            }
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
    fn body_search_debounces_then_ignores_stale_results() {
        let mut state = QuickFind::new(Vec::new(), None);
        state.query = "防汛".into();
        state.schedule_body_search("防汛", 1.0);
        assert_eq!(state.take_due_body_search(1.05), None, "防抖未到不发查询");
        let (query, token) = state.take_due_body_search(1.2).expect("到点应发出查询");
        assert_eq!(query, "防汛");

        // 模拟查询已改：代次不同，晚到的旧结果不得覆盖当前列表。
        state.schedule_body_search("防汛预案", 1.3);
        assert!(
            !state.apply_body_search_result(
                &query,
                token,
                Ok(vec![body_hit(9, "正文：旧的防汛结果")]),
            ),
            "旧代次结果必须忽略"
        );
        let (next_query, next_token) = state.take_due_body_search(1.5).expect("新查询到点");
        assert_eq!(next_query, "防汛预案");
        assert!(state.apply_body_search_result(
            &next_query,
            next_token,
            Ok(vec![body_hit(3, "正文：防汛预案")]),
        ));
        assert_eq!(state.entries.len(), 1);
        assert_eq!(
            state.selected_target(),
            Some(Target::ManuscriptBody {
                id: 3,
                query: "防汛预案".into(),
            })
        );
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
    fn switching_body_query_drops_old_hits_and_cancel_invalidates_worker_token() {
        let mut state = QuickFind::new(Vec::new(), None);
        state.query = "防汛".into();
        state.set_content_hits("防汛", vec![body_hit(2, "正文：防汛值班")]);
        state.schedule_body_search("防汛", 1.0);
        let (_, inflight_token) = state.take_due_body_search(2.0).unwrap();

        // 改词重新登记后撤下旧命中：旧正文条目不可再选，新调度不受影响。
        state.query = "安全生产".into();
        state.schedule_body_search("安全生产", 2.1);
        state.clear_content_hits();
        assert_eq!(state.selected_target(), None);
        assert_eq!(state.entries.len(), state.base_count);
        assert_eq!(state.body_scheduled.as_deref(), Some("安全生产"));

        state.cancel_body_search();
        assert_ne!(
            BODY_SEARCH_TOKEN.load(Ordering::Relaxed),
            inflight_token,
            "取消后全局代次必须推进，使排队中的旧 worker 跳过执行"
        );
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

    #[cfg(feature = "task-assistant")]
    fn plan_fixture() -> (tempfile::TempDir, GongwenApp) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plans.db");
        let mut app = crate::app::management_samples::fixture();
        app.manuscript_store = Some(crate::manuscript::ManuscriptStore::open_ui(&path).unwrap());
        app.work_plan_store = Some(crate::work_plan::Store::open(&path).unwrap());
        (dir, app)
    }

    #[cfg(feature = "task-assistant")]
    #[test]
    fn quick_find_indexes_plans_and_opens_plan_tabs_and_plan_sections() {
        use crate::app::work_plan::ManuscriptSection;
        let (_dir, mut app) = plan_fixture();
        let doc_id = app
            .manuscript_store
            .as_mut()
            .unwrap()
            .create(
                &crate::manuscript::NewManuscript {
                    content_markdown: "# 普通公文通知\n\n正文".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let (weekly_ms, road_ms, archived_ms) = {
            let store = app.work_plan_store.as_mut().unwrap();
            let w = store
                .create_weekly("安全生产周工作计划")
                .unwrap()
                .manuscript_id;
            let r = store
                .create_roadmap("数字化转型路线图")
                .unwrap()
                .manuscript_id;
            let a = store.create_weekly("归档的旧周计划").unwrap().manuscript_id;
            store.archive(a).unwrap();
            (w, r, a)
        };

        app.open_quick_find();
        let entries = &app.quick_find.as_ref().unwrap().entries;
        assert!(entries.iter().any(|e| e.target == Target::Plan(weekly_ms)));
        assert!(entries.iter().any(|e| e.target == Target::Plan(road_ms)));
        assert!(
            entries
                .iter()
                .any(|e| e.target == Target::Plan(archived_ms)),
            "已归档计划也应能在快捷查找中搜到定位"
        );
        assert!(
            entries
                .iter()
                .any(|e| e.target == Target::Manuscript(doc_id))
        );
        assert!(
            !entries
                .iter()
                .any(|e| e.target == Target::Manuscript(weekly_ms)
                    || e.target == Target::Manuscript(road_ms)),
            "计划壳不能作为普通公文 Target::Manuscript 出现"
        );

        {
            let state = app.quick_find.as_mut().unwrap();
            state.query = "周工作计划".into();
            state.ranked_query.clear();
            state.refresh_results();
            let targets: Vec<Target> = state
                .results
                .iter()
                .map(|&i| state.entries[i].target.clone())
                .collect();
            assert!(
                targets.contains(&Target::PlanLibrary { weekly: true }),
                "{targets:?}"
            );
            assert!(targets.contains(&Target::Plan(weekly_ms)), "{targets:?}");
        }
        {
            let state = app.quick_find.as_mut().unwrap();
            state.query = "路线图".into();
            state.ranked_query.clear();
            state.refresh_results();
            let targets: Vec<Target> = state
                .results
                .iter()
                .map(|&i| state.entries[i].target.clone())
                .collect();
            assert!(
                targets.contains(&Target::PlanLibrary { weekly: false }),
                "{targets:?}"
            );
            assert!(targets.contains(&Target::Plan(road_ms)), "{targets:?}");
        }

        app.quick_find = None;
        let ctx = egui::Context::default();
        app.open_quick_find_target(Target::Plan(weekly_ms), &ctx);
        assert_eq!(
            app.tabs.get(app.active_tab),
            Some(&crate::app::TabRef::Plan(weekly_ms))
        );

        app.open_quick_find_target(Target::PlanLibrary { weekly: false }, &ctx);
        assert_eq!(app.manuscript_section, ManuscriptSection::Roadmap);
        assert_eq!(
            app.tabs.get(app.active_tab),
            Some(&crate::app::TabRef::Page(NavPage::Manuscript))
        );

        app.open_quick_find_target(Target::PlanLibrary { weekly: true }, &ctx);
        assert_eq!(app.manuscript_section, ManuscriptSection::Weekly);
        assert_eq!(
            app.tabs.get(app.active_tab),
            Some(&crate::app::TabRef::Page(NavPage::Manuscript))
        );
    }

    #[cfg(feature = "task-assistant")]
    #[test]
    fn quick_find_plan_commands_create_open_and_request_import() {
        let (_dir, mut app) = plan_fixture();
        let ctx = egui::Context::default();
        let weekly_before = app
            .work_plan_store
            .as_ref()
            .unwrap()
            .list(crate::work_plan::DocKind::Weekly)
            .unwrap()
            .len();
        let roadmap_before = app
            .work_plan_store
            .as_ref()
            .unwrap()
            .list(crate::work_plan::DocKind::Roadmap)
            .unwrap()
            .len();

        app.open_quick_find();
        let has_cmd = |app: &GongwenApp, id: CommandId| {
            app.quick_find
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .any(|e| e.target == Target::Command(id) && e.enabled)
        };
        assert!(has_cmd(&app, CommandId::NewWeeklyPlan));
        assert!(has_cmd(&app, CommandId::NewRoadmapPlan));
        assert!(has_cmd(&app, CommandId::ImportPlanExcel));
        assert!(
            !has_cmd(&app, CommandId::ExportCurrentPlanExcel),
            "未在计划标签页时导出当前计划命令不可用"
        );
        app.quick_find = None;

        app.open_quick_find_target(Target::Command(CommandId::NewWeeklyPlan), &ctx);
        assert_eq!(
            app.work_plan_store
                .as_ref()
                .unwrap()
                .list(crate::work_plan::DocKind::Weekly)
                .unwrap()
                .len(),
            weekly_before + 1
        );
        assert!(matches!(
            app.tabs.get(app.active_tab),
            Some(crate::app::TabRef::Plan(_))
        ));

        app.open_quick_find_target(Target::Command(CommandId::NewRoadmapPlan), &ctx);
        assert_eq!(
            app.work_plan_store
                .as_ref()
                .unwrap()
                .list(crate::work_plan::DocKind::Roadmap)
                .unwrap()
                .len(),
            roadmap_before + 1
        );

        assert!(commands::availability(CommandId::ExportCurrentPlanExcel, &app).is_ok());

        app.open_page(NavPage::Settings);
        app.open_quick_find_target(Target::Command(CommandId::ImportPlanExcel), &ctx);
        assert!(app.work_plan_ui.request_import);
        assert!(app.work_plan_ui.request_import_target_ms.is_none());
        assert!(
            app.pending_file_dialogs.is_empty(),
            "命令本身不直接同步打开系统文件框"
        );
    }
}
