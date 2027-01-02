//! 会话恢复、自动保存、关闭确认与全局快捷键。
//!
//! 由 src/app.rs 拆分而来：本文件是模块 `app::session`，与其它子模块共享
//! `app` 根模块的私有可见性（`GongwenApp` 结构体与根模块常量仍在 app.rs 中）。

use crate::app::{
    GongwenApp, NavPage, TabRef, VersionCommitDraft, VersionScope, default_version_name,
    unique_version_name,
};
use crate::draft_page::{DocKey, DraftSession, editor_id};
use crate::manuscript;
use crate::modal::{self, Dismiss};
use crate::storage;
use crate::theme;
use eframe::egui;
use std::path::PathBuf;

/// 静默保存后的 `revalidate` 防抖窗口：连续自动保存/打字只合并跑一次。
const QUIET_REVALIDATE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(1_500);
/// 切标签触发的自动保存最小派发间隔，避免连续点标签连发 worker。
const TAB_SWITCH_AUTOSAVE_MIN_GAP: std::time::Duration = std::time::Duration::from_secs(2);

struct AutosaveJobItem {
    doc_key: DocKey,
    manuscript_id: i64,
    expected_updated_at: String,
    draft_json: String,
    content: String,
    snapshot: crate::models::DraftInput,
    notes: String,
}

enum AutosaveItemResult {
    Saved {
        doc_key: DocKey,
        manuscript_id: i64,
        draft_json: String,
        content: String,
    },
    Skipped,
}

/// 在 worker 线程内逐篇执行 CAS 写库。`update_autosave_cas` 内部单事务提交正文、
/// 预分词 FTS 与台账；CAS 未中（期间有其它写入改了库）或临时失败只跳过该篇。
fn run_autosave_items(
    store: &mut crate::manuscript::ManuscriptStore,
    items: Vec<AutosaveJobItem>,
) -> Vec<AutosaveItemResult> {
    items
        .into_iter()
        .map(
            |AutosaveJobItem {
                 doc_key,
                 manuscript_id,
                 expected_updated_at,
                 draft_json,
                 content,
                 snapshot,
                 notes,
             }| {
                let upd = crate::manuscript::ManuscriptUpdate {
                    snapshot,
                    content_markdown: content.clone(),
                    notes,
                };
                match store.update_autosave_cas(manuscript_id, &upd, &expected_updated_at) {
                    Ok(true) => AutosaveItemResult::Saved {
                        doc_key,
                        manuscript_id,
                        draft_json,
                        content,
                    },
                    Ok(false) | Err(_) => AutosaveItemResult::Skipped,
                }
            },
        )
        .collect()
}

/// 退出前的汇总确认。上区必须处理，下区只是提醒。
///
/// 记的是稿件 `key` 而不是 `docs` 下标：汇总框开着时 `docs` 仍可能增删，
/// 下标一错位就会把勾选作用到别的稿件上。
pub(crate) struct ExitPrompt {
    /// 有改动没写库的稿件：`(稿件 key, 是否勾选保存)`。默认全勾。
    unsaved: Vec<(DocKey, bool)>,
    /// 已存库但没提交版本的稿件：`(稿件 key, 是否勾选提交)`。默认不勾。
    uncommitted: Vec<(DocKey, bool)>,
}

/// 起草页需要外壳代办的事：这些动作要么改的是外壳自己的状态，要么会
/// 重排 `docs`，在借出会话的那一帧里做不了，统一延到帧末。
pub(crate) enum DraftAction {
    /// 保存当前稿件到稿件库（新建或更新）。
    SaveToLibrary,
    /// 查看当前稿件的内存 PDF。
    PreviewPdf(DocKey),
    /// 打开提交版本对话框。
    OpenVersionCommit(VersionScope),
    /// 打开某篇呈批件的送批材料面板。
    OpenSendPackage(i64),
    /// 查看引用来源稿件，沿用稿件库的只读与标签规则。
    OpenManuscript(i64),
    /// 按当前稿件的单位/方案/年度打开发文登记簿。
    OpenIssueLedger,
    /// 到 AI 管理页「风格」。
    #[cfg(feature = "ai-workbench")]
    OpenStyleSettings,
    /// 把已发布的稿件退回草稿，好继续编辑。
    RevertToDraft(i64),
    /// 把某个已提交版本载入当前起草页。
    LoadManuscriptVersion {
        manuscript_id: i64,
        version_number: i64,
    },
    /// 把当前版式记进配置并落盘。
    Persist,
    /// 打开起草页定稿多格式统一导出会话。
    OpenDraftExport {
        key: DocKey,
        selection: crate::models::ExportSelection,
        open: Option<crate::draft_page::ExportKind>,
    },
    /// 打开花脸稿本机统一导出会话。
    OpenRedlineExport {
        key: DocKey,
        doc: Box<crate::redline::RedlineDoc>,
        input: Box<crate::models::DraftInput>,
        formats: crate::redline::RedlineFormats,
    },
    /// 后台把已有成品放进系统剪贴板；Linux 的外部剪贴板工具不在主线程等待。
    CopyFile { path: PathBuf },
    /// 导入文档：应用层开文件框，选好后把正文插进这篇稿件。
    ImportDocument { key: DocKey },
    /// 给分阶段写作添加原文快照；系统文件框仍由应用层调度。
    #[cfg(feature = "ai-workbench")]
    ImportWritingSources {
        key: DocKey,
        role: crate::agent::writing::SourceRole,
    },
    /// 导出本次任务的风格或框架 Markdown，文件框仍在应用层打开。
    #[cfg(feature = "ai-workbench")]
    ExportWritingArtifact {
        key: DocKey,
        name: String,
        text: String,
    },
    /// 插入图片：应用层开文件框，选好后把图片插进这篇稿件。
    InsertImages { key: DocKey },
    /// 用户确认图注与页码后后台入库并插入图片（应用层起后台线程，不占主线程）。
    ImportImagesWithOptions {
        key: DocKey,
        items: Vec<(PathBuf, String, u32)>,
    },
    /// 重新导出当前成品：应用层开保存框，选好后后台生成。
    SaveExportCopy {
        key: DocKey,
        kind: crate::draft_page::ExportKind,
        name: String,
    },
    /// 导入 .bib 文献库：应用层开文件框，选好后读进这篇稿件。
    ImportBibliography { key: DocKey },
}

impl GongwenApp {
    /// 关闭标签。有未保存改动、或者还有 Pi 任务在跑时先弹确认，别把人写了一半的
    /// 稿子直接扔掉，也别在用户不知情时停掉正在跑的那一轮。
    pub(crate) fn request_close_tab(&mut self, tab: usize) {
        match self.tabs.get(tab) {
            Some(TabRef::Doc(key)) => {
                let Some(index) = self.doc_index_of_key(*key) else {
                    self.close_tab(tab);
                    return;
                };
                // 任务在跑时即使正文没改也要确认：关闭会把这一轮取消，未交付的成品不再写入。
                let running = self.docs[index].busy || self.docs[index].ai_running();
                if running || self.docs[index].is_dirty() {
                    self.close_confirm = Some(*key);
                    self.close_confirm_running = running;
                } else {
                    self.close_confirm_running = false;
                    self.close_tab(tab);
                }
            }
            Some(TabRef::Page(_) | TabRef::Pdf(_) | TabRef::DraftPdf(_) | TabRef::Plan(_)) => {
                self.close_confirm_running = false;
                self.close_tab(tab);
            }
            None => {}
        }
    }

    pub(crate) fn close_tab(&mut self, tab: usize) {
        if tab >= self.tabs.len() {
            return;
        }
        let closing = self.tabs[tab];
        let closing_active = tab == self.active_tab;
        if let TabRef::Doc(key) = closing
            && let Some(index) = self.doc_index_of_key(key)
        {
            // 候选区里还没来得及写下去的字，关标签前补写一次。
            let id = self.docs[index].manuscript_id;
            if let Some(error) =
                self.docs[index]
                    .candidates
                    .sync(id, self.manuscript_store.as_mut(), true)
            {
                self.status = error;
            }
            // AI 会话同理（跑着的那一轮下次打开时标「已中断」）。
            #[cfg(feature = "ai-workbench")]
            if let Some(error) =
                save_ai_session(&mut self.docs[index], self.manuscript_store.as_mut())
            {
                self.status = error;
            }
            #[cfg(feature = "ai-workbench")]
            let manuscript_id = self.docs[index].manuscript_id;
            #[cfg(feature = "ai-workbench")]
            self.docs[index].writing.sync(manuscript_id, true);
            #[cfg(feature = "ai-workbench")]
            if let Some(error) = &self.docs[index].writing.save_error
                && self.docs[index].writing.waiting_to_save()
            {
                self.status = error.clone();
                return;
            }
            self.docs.remove(index);
            if index < self.active_doc {
                self.active_doc -= 1;
            }
            self.active_doc = self.active_doc.min(self.docs.len().saturating_sub(1));
        }
        if let TabRef::Pdf(key) = closing
            && let Some(index) = self.pdf_index_of_key(key)
        {
            self.pdfs.remove(index);
        }
        if let TabRef::DraftPdf(key) = closing {
            self.draft_pdfs.tabs.remove(&key);
        }
        #[cfg(feature = "task-assistant")]
        if let TabRef::Plan(id) = closing {
            self.work_plan_ui.forget_tab(id);
        }
        self.tabs.remove(tab);
        let mut next = self.active_tab - usize::from(tab < self.active_tab);
        if let TabRef::Doc(key) = closing
            && let Some(preview_tab) = self
                .tabs
                .iter()
                .position(|item| *item == TabRef::DraftPdf(key))
        {
            self.draft_pdfs.tabs.remove(&key);
            self.tabs.remove(preview_tab);
            next -= usize::from(preview_tab < next);
        }
        if self.tabs.is_empty() {
            // 一格不剩就回到稿件管理，而不是停在空白页。
            self.open_page(NavPage::Manuscript);
            return;
        }
        if closing_active
            && let TabRef::DraftPdf(key) = closing
            && let Some(source) = self.tabs.iter().position(|item| *item == TabRef::Doc(key))
        {
            next = source;
        }
        // 关掉当前这格时顺位接管后一格；关掉前面的则保持指着同一格。
        self.activate_tab(next.min(self.tabs.len() - 1));
        self.remember_session();
    }

    /// 关闭未保存稿件 / 还有任务在跑的稿件的二次确认。按稿件 `key` 绑定，每帧重新定位，
    /// 确认期间别的标签关掉、`docs` 下标错位也不会处理到别的稿件。
    pub(crate) fn close_confirm_window(&mut self, ctx: &egui::Context) {
        let Some(key) = self.close_confirm else {
            return;
        };
        let Some(index) = self.doc_index_of_key(key) else {
            // 稿件已经不在了（比如被别处关掉），确认失去对象，直接撤掉。
            self.close_confirm = None;
            self.close_confirm_running = false;
            return;
        };
        let title = self.docs[index].title();
        let dirty = self.docs[index].is_dirty();
        let running = self.close_confirm_running;
        let dialog = modal::dialog(
            ctx,
            egui::Id::unique("close_confirm"),
            "关闭稿件",
            360.0,
            Dismiss::EscOrBackdrop,
            |ui| {
                if dirty {
                    ui.label(format!("《{title}》有未保存的改动。"));
                } else {
                    ui.label(format!("要关闭《{title}》吗？"));
                }
                if running {
                    ui.add_space(4.0);
                    ui.label(
                        "这篇稿件还有 Pi 任务在跑，关闭会停止任务，未交付的成品不再写入正文。",
                    );
                }
                ui.add_space(10.0);
                let mut save = None;
                ui.horizontal(|ui| {
                    if theme::primary_icon_button(ui, theme::Icon::Save, "保存并关闭").clicked()
                    {
                        save = Some(true);
                    }
                    if ui
                        .add(theme::secondary_icon_button(theme::Icon::X, "不保存"))
                        .clicked()
                    {
                        save = Some(false);
                    }
                    if ui.button("取消").clicked() {
                        ui.close();
                    }
                });
                save
            },
        );
        let Some(save) = dialog.inner else {
            if dialog.dismissed {
                self.close_confirm = None;
                self.close_confirm_running = false;
            }
            return;
        };
        self.close_confirm = None;
        if save {
            let Some(index) = self.doc_index_of_key(key) else {
                self.close_confirm_running = false;
                return;
            };
            let previous = self.active_doc;
            self.active_doc = index;
            self.save_to_manuscript_library();
            let saved = !self.docs[index].is_dirty();
            self.active_doc = previous;
            if !saved {
                // 保存失败（归档稿、库不可用等），保留标签，状态栏已说明原因。
                self.close_confirm_running = false;
                return;
            }
        }
        // 关标签不会等后台线程：先置取消标志、断开问答通道，否则 host 会跑到超时，
        // 还可能把成品写进一篇已经不在的稿件。
        if self.close_confirm_running
            && let Some(index) = self.doc_index_of_key(key)
        {
            self.stop_doc_tasks(index);
        }
        self.close_confirm_running = false;
        if let Some(tab) = self.tabs.iter().position(|item| *item == TabRef::Doc(key)) {
            self.close_tab(tab);
        }
    }

    /// 取消这一篇稿件正在跑的任务（关标签前、退出前）：置取消标志、断开问答通道、
    /// 让在途回执作废，并释放「忙碌」。只改字段，不借道起草页。
    pub(crate) fn stop_doc_tasks(&mut self, index: usize) {
        let Some(doc) = self.docs.get_mut(index) else {
            return;
        };
        #[cfg(feature = "ai-workbench")]
        if let Some(cancel) = doc.ai_panel.cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        #[cfg(feature = "ai-workbench")]
        {
            doc.ai_panel.pi_bridge = None;
            doc.ai_panel.pi_ask = None;
        }
        doc.job_seq = doc.job_seq.wrapping_add(1);
        doc.busy = false;
    }

    /// 关窗请求的入口。有未保存或未提交的稿件就先拦下来问一次。
    pub(crate) fn handle_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|input| input.viewport().close_requested()) {
            return;
        }
        // 恢复备份时后台线程正在替换文件，这时退出会留下半成品。
        if self.backup_restore_running {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = "正在恢复备份，请等待完成后再退出。".into();
            return;
        }
        // 恢复已完成：当前内存里是旧数据，既不能自动保存，也不能再攒退出确认。
        if self.backup_restore_result.is_some() {
            self.exit_confirmed = true;
            return;
        }
        if self.exit_confirmed {
            return;
        }
        #[cfg(feature = "ai-workbench")]
        for doc in &mut self.docs {
            doc.writing.sync(doc.manuscript_id, true);
            if let Some(error) = &doc.writing.save_error
                && doc.writing.waiting_to_save()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.status.clone_from(error);
                return;
            }
        }
        // 开着自动保存时先静默存一轮，能不打扰就不打扰。
        self.autosave_all();
        let unsaved: Vec<(DocKey, bool)> = self
            .docs
            .iter()
            .filter(|doc| doc.is_dirty())
            .map(|doc| (doc.key, true))
            .collect();
        let uncommitted: Vec<(DocKey, bool)> = self
            .docs
            .iter()
            .filter(|doc| doc.has_uncommitted())
            .map(|doc| (doc.key, false))
            .collect();
        if unsaved.is_empty() && uncommitted.is_empty() {
            self.remember_session();
            self.exit_confirmed = true;
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // 汇总框覆盖了所有稿件，单篇的关闭确认让位，免得两个模态叠在一起。
        self.close_confirm = None;
        self.close_confirm_running = false;
        self.exit_prompt = Some(ExitPrompt {
            unsaved,
            uncommitted,
        });
    }

    /// 退出汇总框：上区未保存必须处理，下区未提交版本只是提醒。
    pub(crate) fn exit_prompt_window(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.exit_prompt.take() else {
            return;
        };
        // 汇总框开着时已经关掉的稿件不再列出，也不再处理。
        prompt
            .unsaved
            .retain(|(key, _)| self.doc_index_of_key(*key).is_some());
        prompt
            .uncommitted
            .retain(|(key, _)| self.doc_index_of_key(*key).is_some());
        let dialog = modal::dialog(
            ctx,
            egui::Id::unique("exit_prompt"),
            "退出公文助手",
            420.0,
            Dismiss::EscOrBackdrop,
            |ui| {
                if !prompt.unsaved.is_empty() {
                    ui.label(egui::RichText::new("以下稿件有未保存的改动").strong());
                    for (key, keep) in prompt.unsaved.iter_mut() {
                        let title = self.doc_title_of_key(*key);
                        ui.checkbox(keep, format!("保存《{title}》"));
                    }
                    ui.add_space(6.0);
                }
                if !prompt.uncommitted.is_empty() {
                    ui.label(
                        egui::RichText::new("以下稿件已存库，但相对最新版本还有改动").strong(),
                    );
                    ui.weak("不处理也可以，下次打开继续改；勾选则退出前顺手固化一个版本。");
                    for (key, commit) in prompt.uncommitted.iter_mut() {
                        let title = self.doc_title_of_key(*key);
                        ui.checkbox(commit, format!("提交《{title}》的新版本"));
                    }
                    ui.add_space(6.0);
                }
                ui.separator();
                let mut apply = None;
                ui.horizontal(|ui| {
                    if theme::primary_icon_button(ui, theme::Icon::Save, "处理所选并退出").clicked()
                    {
                        apply = Some(true);
                    }
                    if ui
                        .add(theme::secondary_icon_button(theme::Icon::X, "直接退出"))
                        .on_hover_text("放弃所有未保存的改动")
                        .clicked()
                    {
                        apply = Some(false);
                    }
                    if ui.button("取消").clicked() {
                        ui.close();
                    }
                });
                apply
            },
        );
        let Some(apply) = dialog.inner else {
            if !dialog.dismissed {
                self.exit_prompt = Some(prompt);
            }
            return;
        };
        if apply {
            self.apply_exit_actions(&prompt);
        }
        self.remember_session();
        self.exit_confirmed = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// 按汇总框的勾选逐篇保存、逐篇提交版本。
    pub(crate) fn apply_exit_actions(&mut self, prompt: &ExitPrompt) {
        let previous = self.active_doc;
        for (key, keep) in &prompt.unsaved {
            if !*keep {
                continue;
            }
            if let Some(index) = self.doc_index_of_key(*key) {
                self.active_doc = index;
                self.save_to_manuscript_library();
            }
        }
        for (key, commit) in &prompt.uncommitted {
            if !*commit {
                continue;
            }
            let Some(id) = self
                .doc_index_of_key(*key)
                .and_then(|index| self.docs[index].manuscript_id)
            else {
                continue;
            };
            let existing = self
                .manuscript_store
                .as_mut()
                .and_then(|store| store.list_manuscript_versions(id).ok())
                .unwrap_or_default()
                .into_iter()
                .map(|row| row.name)
                .collect::<Vec<_>>();
            let draft = VersionCommitDraft {
                scope: VersionScope::Manuscript(id),
                name: unique_version_name(&existing, &default_version_name()),
                comment: "退出前自动提交".into(),
                error: None,
            };
            if let Err(error) = self.run_version_commit(&draft) {
                self.status = format!("退出前提交版本失败：{error:#}");
            }
        }
        self.active_doc = previous.min(self.docs.len().saturating_sub(1));
    }

    /// 启动时按上次退出的标签重建现场。稿件已被删掉的行静默跳过；
    /// 一格都恢复不出来就保留启动时那篇空白稿。
    pub(crate) fn restore_session(&mut self) {
        let Some(store) = self.manuscript_store.as_mut() else {
            return;
        };
        let Ok((saved, active)) = store.load_open_tabs() else {
            return;
        };
        if saved.is_empty() {
            return;
        }
        let mut tabs: Vec<TabRef> = Vec::new();
        let mut docs: Vec<DraftSession> = Vec::new();
        let mut next_key = 0;
        let mut restored_active = 0;
        #[cfg(feature = "task-assistant")]
        let mut restored_section: Option<crate::app::work_plan::ManuscriptSection> = None;
        for (ord, tab) in saved.iter().enumerate() {
            let item = match tab {
                manuscript::OpenTab::Manuscript(id) => {
                    let Some(store) = self.manuscript_store.as_mut() else {
                        continue;
                    };
                    let Ok(Some(record)) = store.get_for_editor(*id) else {
                        continue;
                    };
                    let mut session = DraftSession::from_parts(
                        next_key,
                        Some(record.id),
                        record.snapshot,
                        record.content_markdown,
                    );
                    session.record_status = record.status;
                    session.mark_saved();
                    next_key += 1;
                    let key = session.key;
                    docs.push(session);
                    TabRef::Doc(key)
                }
                manuscript::OpenTab::Page(name) => {
                    let (key, query) = name
                        .split_once('?')
                        .map(|(key, query)| (key, Some(query)))
                        .unwrap_or((name.as_str(), None));
                    #[cfg(feature = "task-assistant")]
                    if key == NavPage::Manuscript.key()
                        && let Some(section) = query
                            .and_then(|q| q.strip_prefix("section="))
                            .and_then(crate::app::work_plan::ManuscriptSection::parse)
                    {
                        restored_section = Some(section);
                    }
                    match NavPage::from_key(key) {
                        Some(page) => TabRef::Page(page),
                        None => continue,
                    }
                }
                manuscript::OpenTab::Plan(id) => {
                    // 只恢复稿件行仍存在且确实是计划壳（roadmap / weekly）的计划标签。
                    let Some(store) = self.manuscript_store.as_ref() else {
                        continue;
                    };
                    let Ok(doc_type) = store.document_type_of(*id) else {
                        continue;
                    };
                    if !matches!(doc_type.as_str(), "roadmap" | "weekly") {
                        continue;
                    }
                    TabRef::Plan(*id)
                }
            };
            if ord == active {
                restored_active = tabs.len();
            }
            tabs.push(item);
        }
        if tabs.is_empty() {
            return;
        }
        self.docs = docs;
        self.tabs = tabs;
        self.next_doc_key = next_key;
        #[cfg(feature = "task-assistant")]
        if let Some(section) = restored_section {
            self.manuscript_section = section;
        }
        self.activate_tab(restored_active.min(self.tabs.len() - 1));
        for index in 0..self.docs.len() {
            self.refresh_committed_baseline(index);
            self.draft_page_at(index).revalidate();
        }
        self.status = format!("已恢复上次打开的 {} 个标签。", self.tabs.len());
    }

    /// 把当前标签写进稿件库，供下次启动恢复。未入库的新稿没有身份，跳过。
    pub(crate) fn remember_session(&mut self) {
        let page_open_tab = |page: NavPage| -> manuscript::OpenTab {
            #[cfg(feature = "task-assistant")]
            if page == NavPage::Manuscript {
                return manuscript::OpenTab::Page(format!(
                    "{}?section={}",
                    page.key(),
                    self.manuscript_section.as_str()
                ));
            }
            manuscript::OpenTab::Page(page.key().to_string())
        };
        let tabs: Vec<manuscript::OpenTab> = self
            .tabs
            .iter()
            .filter_map(|item| match item {
                TabRef::Doc(key) => {
                    let index = self.doc_index_of_key(*key)?;
                    let id = self.docs[index].manuscript_id?;
                    Some(manuscript::OpenTab::Manuscript(id))
                }
                TabRef::Page(page) => Some(page_open_tab(*page)),
                TabRef::Plan(id) => Some(manuscript::OpenTab::Plan(*id)),
                TabRef::Pdf(_) | TabRef::DraftPdf(_) => None,
            })
            .collect();
        // 过滤掉未入库的稿件后下标会错位，按身份重新定位当前这一格。
        let active = self
            .tabs
            .get(self.active_tab)
            .and_then(|item| match item {
                TabRef::Doc(key) => {
                    let index = self.doc_index_of_key(*key)?;
                    let id = self.docs[index].manuscript_id?;
                    tabs.iter()
                        .position(|t| *t == manuscript::OpenTab::Manuscript(id))
                }
                TabRef::Plan(id) => tabs
                    .iter()
                    .position(|t| *t == manuscript::OpenTab::Plan(*id)),
                TabRef::Page(page) => {
                    let target = page_open_tab(*page);
                    tabs.iter().position(|t| *t == target)
                }
                TabRef::Pdf(_) | TabRef::DraftPdf(_) => None,
            })
            .unwrap_or(0);
        if let Some(store) = self.manuscript_store.as_mut() {
            let _ = store.save_open_tabs(&tabs, active);
        }
        // 候选区里正在打的字等不到停手了：切标签、关窗前一并写下去。
        for doc in &mut self.docs {
            #[cfg(feature = "ai-workbench")]
            doc.writing.sync(doc.manuscript_id, true);
            #[cfg(feature = "ai-workbench")]
            if let Some(error) = &doc.writing.save_error {
                self.status.clone_from(error);
            }
            let id = doc.manuscript_id;
            if let Some(error) = doc
                .candidates
                .sync(id, self.manuscript_store.as_mut(), true)
            {
                self.status = error;
            }
            #[cfg(feature = "ai-workbench")]
            if let Some(error) = save_ai_session(doc, self.manuscript_store.as_mut()) {
                self.status = error;
            }
        }
    }

    /// 尚未入库的新稿，一旦真的动过就静默建一条草稿记录。此后它就有了身份，
    /// 自动保存、会话恢复、版本链才有落脚点。
    pub(crate) fn auto_create_touched_doc(&mut self) {
        if !self.showing_doc() {
            return;
        }
        let Some(doc) = self.docs.get(self.active_doc) else {
            return;
        };
        if doc.manuscript_id.is_some() || doc.busy || !doc.touched() {
            return;
        }
        self.save_to_manuscript_library_quiet();
        self.remember_session();
    }

    /// 定时或切标签触发的自动保存：主线程只收集脏稿快照与 `updated_at` 预检，
    /// 写库、jieba 分词、FTS 更新全部放到后台 worker；磁盘库后台执行，内存库（测试）同步执行。
    pub(crate) fn autosave_tick(&mut self, ctx: &egui::Context) {
        if !self.config.auto_save || self.manuscript_import_busy {
            self.autosave_requested = false;
            return;
        }
        if self.autosave_in_flight {
            return;
        }
        let now = std::time::Instant::now();
        let interval =
            std::time::Duration::from_secs(self.config.clamped_auto_save_interval_secs());
        let timer_due = now.duration_since(self.last_autosave) >= interval;
        // 切标签挂起的请求最多每 2 秒派发一轮，避免连续点标签连发 worker。
        let kick_due = self.autosave_requested
            && now.duration_since(self.last_autosave_dispatch) >= TAB_SWITCH_AUTOSAVE_MIN_GAP;
        if !timer_due && !kick_due {
            return;
        }
        self.autosave_requested = false;
        self.last_autosave = now;
        self.last_autosave_dispatch = now;
        self.run_autosave_round(ctx);
    }

    fn run_autosave_round(&mut self, ctx: &egui::Context) {
        let items = {
            let store = self.manuscript_store.as_ref();
            let mut items = Vec::new();
            for doc in &self.docs {
                let Some(id) = doc.manuscript_id else {
                    continue;
                };
                if !doc.is_dirty() || doc.busy || doc.read_only() {
                    continue;
                }
                let Some(store) = store else {
                    break;
                };
                // 预检只读主键索引上的 (status, updated_at, notes)，不解码快照与正文。
                let Ok(Some((status, updated_at, notes))) = store.autosave_row_info(id) else {
                    continue;
                };
                if matches!(
                    status,
                    crate::models::ManuscriptStatus::Archived
                        | crate::models::ManuscriptStatus::Published
                ) {
                    continue;
                }
                items.push(AutosaveJobItem {
                    doc_key: doc.key,
                    manuscript_id: id,
                    expected_updated_at: updated_at,
                    draft_json: serde_json::to_string(&doc.draft).unwrap_or_default(),
                    content: doc.generated_markdown.clone(),
                    snapshot: doc.draft.clone(),
                    notes,
                });
            }
            items
        };
        if items.is_empty() {
            return;
        }
        let db_path = self
            .manuscript_store
            .as_ref()
            .and_then(|store| store.source_path())
            .map(PathBuf::from);
        if let Some(path) = db_path {
            self.autosave_in_flight = true;
            self.spawn_guarded_task_with_abort(
                ctx,
                move || match crate::manuscript::ManuscriptStore::open_autosave(&path) {
                    Ok(mut store) => run_autosave_items(&mut store, items),
                    Err(_) => items
                        .into_iter()
                        .map(|_| AutosaveItemResult::Skipped)
                        .collect(),
                },
                |app, results| {
                    app.autosave_in_flight = false;
                    app.apply_autosave_results(results);
                },
                |app, _results| {
                    // 工作区已切槽/锁定：绝不把旧工作区的写库结果套进新工作区内存。
                    app.autosave_in_flight = false;
                },
                |app| {
                    app.autosave_in_flight = false;
                },
            );
        } else if let Some(store) = self.manuscript_store.as_mut() {
            let results = run_autosave_items(store, items);
            self.apply_autosave_results(results);
        }
    }

    fn apply_autosave_results(&mut self, results: Vec<AutosaveItemResult>) {
        let mut any_saved = false;
        for result in results {
            let AutosaveItemResult::Saved {
                doc_key,
                manuscript_id,
                draft_json,
                content,
            } = result
            else {
                continue;
            };
            let Some(doc) = self
                .docs
                .iter_mut()
                .find(|doc| doc.key == doc_key && doc.manuscript_id == Some(manuscript_id))
            else {
                continue;
            };
            // 只把已落库的快照记成基线：绝不回写 generated_markdown 或 draft。
            // 若用户在后台写库期间又改了字，当前内容仍与基线不同，保持脏标下轮再存。
            doc.set_saved_baseline_from_json(&draft_json, content);
            doc.revalidate_due_at = Some(std::time::Instant::now() + QUIET_REVALIDATE_DEBOUNCE);
            any_saved = true;
        }
        if any_saved {
            self.manuscript_dirty = true;
        }
    }

    /// 静默保存后的校验防抖：到期后在主线程跑一次（含 `capture_input` 等既有副作用），
    /// 若本次保存后文档没有被继续改动，重跑校验前后都是干净基线，不让校验副作用把脏标顶回来。
    pub(crate) fn schedule_quiet_revalidation(&mut self, index: usize) {
        if let Some(doc) = self.docs.get_mut(index) {
            doc.revalidate_due_at = Some(std::time::Instant::now() + QUIET_REVALIDATE_DEBOUNCE);
        }
    }

    pub(crate) fn has_pending_revalidation(&self) -> bool {
        self.docs.iter().any(|doc| doc.revalidate_due_at.is_some())
    }

    pub(crate) fn flush_due_revalidations(&mut self) {
        let now = std::time::Instant::now();
        let due: Vec<usize> = self
            .docs
            .iter()
            .enumerate()
            .filter(|(_, doc)| doc.revalidate_due_at.is_some_and(|at| at <= now))
            .map(|(index, _)| index)
            .collect();
        for index in due {
            let was_clean = !self.docs[index].is_dirty();
            self.draft_page_at(index).revalidate();
            let doc = &mut self.docs[index];
            doc.revalidate_due_at = None;
            if was_clean {
                doc.mark_saved();
            }
        }
    }

    /// 同步静默保存全部脏稿：只留给关窗前兜底落盘这类「下一行代码就要判断 is_dirty」的路径。
    /// 平时切标签与定时自动保存都走 [`Self::autosave_tick`] 的后台派发。
    pub(crate) fn autosave_all(&mut self) {
        if !self.config.auto_save || self.manuscript_import_busy {
            return;
        }
        let targets: Vec<usize> = (0..self.docs.len())
            .filter(|&index| {
                let doc = &self.docs[index];
                doc.manuscript_id.is_some() && doc.is_dirty() && !doc.busy
            })
            .collect();
        let previous = self.active_doc;
        for index in targets {
            self.active_doc = index;
            self.save_to_manuscript_library_quiet();
        }
        self.active_doc = previous.min(self.docs.len().saturating_sub(1));
    }

    pub(crate) fn persist(&mut self) {
        self.try_persist();
    }

    /// 配置已经整份写盘：设置页与 AI 管理页都不再算“有未保存改动”。
    /// 基线一并作废，下一帧按新配置重取，避免拿旧基线比出新脏标。
    pub(crate) fn note_config_persisted(&mut self) {
        self.settings_dirty = false;
        self.settings_baseline = None;
        #[cfg(feature = "ai-workbench")]
        {
            self.ai_dirty = false;
            self.ai_baseline = None;
        }
    }

    /// 显式全量保存配置；成功后同步清掉设置页与 AI 管理页的脏标。
    /// 词库全表校验放在显式保存这一层（而不是底层 `storage::save`），
    /// 避免旧词库历史不一致或连续偏好微调把后台/旁路保存卡死。
    pub(crate) fn save_config(&mut self) -> anyhow::Result<()> {
        crate::units::identity::validate(&self.config.vocabulary).map_err(anyhow::Error::msg)?;
        storage::save(&self.config)?;
        self.note_config_persisted();
        Ok(())
    }

    /// 只保存一项/一组偏好字段：不把设置页尚未保存的其他改动顺带写盘，
    /// 也不清除设置页/AI 管理页的脏标（已保存字段同步进基线，仍只比未保存项）。
    pub(crate) fn save_preference(
        &mut self,
        patch: impl Fn(&mut crate::models::AppConfig) + Copy,
    ) -> anyhow::Result<()> {
        storage::save_fields(|c| patch(c))?;
        self.apply_pref_patch_to_baselines(&patch);
        Ok(())
    }

    pub(crate) fn apply_pref_patch_to_baselines(
        &mut self,
        patch: &impl Fn(&mut crate::models::AppConfig),
    ) {
        if let Some((cfg, _)) = self.settings_baseline.as_mut() {
            patch(cfg);
        }
        #[cfg(feature = "ai-workbench")]
        if let Some(cfg) = self.ai_baseline.as_mut() {
            patch(cfg);
        }
    }

    pub(super) fn try_persist(&mut self) -> bool {
        // 设置页可在没有任何稿件标签时打开（关掉全部 Doc 标签后 docs 为空），
        // 此时不能索引 docs[active_doc]，否则越界 panic 直接退出进程。
        // 先取出所需的不变数据结束对 docs 的借用，再写回 config。
        let current = self
            .active_doc_ref()
            .map(|doc| (doc.draft.kind, doc.draft.profile.clone()));
        if let Some((kind, profile)) = current {
            self.config.last_template = kind;
            self.config.upsert_profile(profile);
        }
        if !self.vault_locked {
            self.config.environment.enabled = false;
        }
        match self.save_config() {
            Ok(()) => {
                self.status = "配置已保存到本机。".into();
                true
            }
            Err(error) => {
                self.status = format!("保存配置失败：{error:#}");
                false
            }
        }
    }

    /// 当前工作区的输入法设置。每帧调一次，设置页改动可当场生效。
    pub(crate) fn ime_settings(&self) -> crate::ime::ImeSettings {
        ime_settings_of(&self.config.ime, self.vault_locked)
    }

    /// 应用级快捷键要在各个文本框处理输入前消费，避免保存/查找
    /// 被当前聚焦的编辑控件吞掉。
    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // 有模态盖着时快捷键一律不作用于背后的稿件；唯一例外是查找浮层自己的
        // 开关键，它要能用同一组键把浮层关掉。
        if self.modal_guard.active() && self.quick_find.is_none() {
            return;
        }
        let quick_find = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
        if ctx.input_mut(|input| input.consume_shortcut(&quick_find)) {
            if let Some(state) = self.quick_find.take() {
                ctx.memory_mut(|memory| {
                    memory.surrender_focus(super::quick_find::search_id());
                    if let Some(id) = state.previous_focus {
                        memory.request_focus(id);
                    }
                });
            } else {
                self.open_quick_find();
            }
            return;
        }
        // 查找浮层打开时，快捷键只作用于浮层，不能新建、保存或关闭背后的稿件。
        if self.quick_find.is_some() {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            // macOS 标准窗口快捷键：交给 winit/AppKit 执行，状态会通过
            // ViewportInfo 回流，和绿色按钮、菜单栏触发的结果保持一致。
            let minimize = egui::KeyboardShortcut::new(egui::Modifiers::MAC_CMD, egui::Key::M);
            if ctx.input_mut(|input| input.consume_shortcut(&minimize)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }

            let toggle_fullscreen = egui::KeyboardShortcut::new(
                egui::Modifiers::MAC_CMD | egui::Modifiers::CTRL,
                egui::Key::F,
            );
            if ctx.input_mut(|input| input.consume_shortcut(&toggle_fullscreen)) {
                let fullscreen = ctx
                    .input(|input| input.viewport().fullscreen)
                    .unwrap_or(false);
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            }
        }

        let save = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S);
        if self.showing_doc() && ctx.input_mut(|input| input.consume_shortcut(&save)) {
            self.save_to_manuscript_library_with_ctx(ctx);
        }

        // 主快捷键+P：打印。系统惯例，哪个模式都能用，不必先切到「输出」分区；
        // 没有打印服务时不消费按键，留给系统。
        let print = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::P);
        if self.showing_doc()
            && self.print_dialog.is_none()
            && crate::print::printing_available_cached()
            && ctx.input_mut(|input| input.consume_shortcut(&print))
        {
            self.draft_page().start_export_for_print();
        }

        // 主快捷键+B 与功能区「格式 → 加粗」是同一件事。这里必须确认焦点
        // 确实在审校稿编辑框上，避免焦点在要素表单或查找框时改到正文。
        // egui 的 matches_logically 会忽略多余的 Shift/Alt，先精确核对修饰键再消费按键，
        // 避免 Ctrl+Shift+B / Ctrl+Alt+B 被当成加粗吞掉；只在没有更严白名单冲突的前台源码视图处理。
        let plain_command_i_or_b =
            ctx.input(|i| i.modifiers.command && !i.modifiers.alt && !i.modifiers.shift);
        let bold = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::B);
        if plain_command_i_or_b
            && self.showing_doc()
            && ctx.memory(|memory| memory.has_focus(editor_id()))
            && ctx.input_mut(|input| input.consume_shortcut(&bold))
        {
            self.draft_page().toggle_bold(ctx);
        }

        // 主快捷键+I 与功能区「格式 → 楷体」是同一件事：Markdown 斜体写法排楷体。
        // 只在消费 pending_source_* 的源码/对照视图处理，避免版本对照 diff 编辑框遗留过期选区。
        let emphasis = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::I);
        if plain_command_i_or_b
            && self.showing_doc()
            && matches!(
                self.active_doc_ref().map(|doc| doc.preview_mode),
                Some(
                    crate::draft_page::PreviewMode::Source | crate::draft_page::PreviewMode::Split
                )
            )
            && ctx.memory(|memory| memory.has_focus(editor_id()))
            && ctx.input_mut(|input| input.consume_shortcut(&emphasis))
        {
            self.draft_page().toggle_emphasis(ctx);
        }

        // 主快捷键+Shift+H：标题聚焦编辑，把光标所在这一级的标题集中起来改。
        // 只在 Markdown 与 Markdown 对照模式下生效，其余模式不消费这组按键。
        let heading_focus = egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::H,
        );
        if self.showing_doc()
            && self.draft_page().heading_focus_available()
            && ctx.input_mut(|input| input.consume_shortcut(&heading_focus))
        {
            self.draft_page().open_heading_focus(ctx);
        }

        // 主快捷键+Shift+X：把正文选区移入候选区。Windows 上 winit 把带 Shift 的
        // Ctrl+X 也报成一次「剪切」事件，不一并吃掉的话编辑框会先把选区剪走。
        let to_candidates = egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::X,
        );
        if self.showing_doc()
            && ctx.memory(|memory| memory.has_focus(editor_id()))
            && ctx.input_mut(|input| input.consume_shortcut(&to_candidates))
        {
            ctx.input_mut(|input| {
                input
                    .events
                    .retain(|event| !matches!(event, egui::Event::Cut))
            });
            self.draft_page().move_selection_to_candidates(ctx);
        }

        // 主快捷键+Shift+A：造词。有选区取选区；没有就取输入法最近上屏的一段汉字。
        let make_word = egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::A,
        );
        if !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|input| input.consume_shortcut(&make_word))
        {
            let selected = ctx
                .memory(|memory| memory.focused())
                .and_then(|id| egui::TextEdit::load_state(ctx, id).map(|state| (id, state)))
                .and_then(|(id, state)| {
                    let range = state
                        .cursor
                        .char_range()
                        .filter(|range| !range.is_empty())?;
                    (id == editor_id() && self.showing_doc())
                        .then(|| range.slice_str(&self.doc().generated_markdown).to_owned())
                })
                .filter(|text| !text.contains('\n') && text.chars().count() <= 40);
            match selected {
                Some(text) => self.ime.open_add_word(&text, None),
                None if self.ime.open_make_word() => {}
                None => {
                    self.status = "先选中要加的词，或用输入法打出它再按造词快捷键。".into();
                }
            }
        }

        let new_doc = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::N);
        let on_plan_tab = matches!(self.tabs.get(self.active_tab), Some(TabRef::Plan(_)));
        if !on_plan_tab && ctx.input_mut(|input| input.consume_shortcut(&new_doc)) {
            if matches!(
                self.tabs.get(self.active_tab),
                Some(TabRef::Page(NavPage::ImeTable))
            ) {
                self.ime.open_add_word("", None);
            } else {
                self.new_blank_manuscript();
            }
        }

        let close = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::W);
        if ctx.input_mut(|input| input.consume_shortcut(&close)) {
            self.request_close_tab(self.active_tab);
        }
        if self.tabs.len() > 1 {
            // macOS 的 Command+Tab 由系统用于切换应用，这里保留 Control+Tab / Control+Shift+Tab。
            // 直接按 Event::Key 自带修饰键精确匹配：egui consume_shortcut 的 matches_logically 会忽略
            // Shift，把 Ctrl+Shift+Tab 误当成 Ctrl+Tab；只凭 Event::Key 判断也避免依赖独立 ModifiersChanged。
            let tab_dir = ctx.input_mut(|input| {
                let mut dir: Option<i32> = None;
                input.events.retain(|ev| {
                    if let egui::Event::Key {
                        key: egui::Key::Tab,
                        pressed: true,
                        modifiers,
                        ..
                    } = ev
                    {
                        let plain_ctrl = modifiers.ctrl
                            && !modifiers.shift
                            && !modifiers.alt
                            && !modifiers.mac_cmd;
                        let shift_ctrl = modifiers.ctrl
                            && modifiers.shift
                            && !modifiers.alt
                            && !modifiers.mac_cmd;
                        if plain_ctrl {
                            dir = Some(1);
                            return false;
                        }
                        if shift_ctrl {
                            dir = Some(-1);
                            return false;
                        }
                    }
                    true
                });
                dir
            });
            if let Some(dir) = tab_dir {
                let target = if dir > 0 {
                    (self.active_tab + 1) % self.tabs.len()
                } else {
                    (self.active_tab + self.tabs.len() - 1) % self.tabs.len()
                };
                self.activate_tab(target);
            }
        }
        for (offset, key) in [
            egui::Key::Num1,
            egui::Key::Num2,
            egui::Key::Num3,
            egui::Key::Num4,
            egui::Key::Num5,
            egui::Key::Num6,
            egui::Key::Num7,
            egui::Key::Num8,
            egui::Key::Num9,
        ]
        .into_iter()
        .enumerate()
        {
            let shortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, key);
            if !self.tabs.is_empty() && ctx.input_mut(|input| input.consume_shortcut(&shortcut)) {
                let index = if offset == 8 {
                    self.tabs.len() - 1
                } else {
                    offset.min(self.tabs.len() - 1)
                };
                self.activate_tab(index);
            }
        }

        let find = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F);
        if self.showing_doc() && ctx.input_mut(|input| input.consume_shortcut(&find)) {
            if !self.doc().markdown_find.open
                && let Some(state) = egui::TextEdit::load_state(ctx, editor_id())
                && let Some(range) = state.cursor.char_range()
                && !range.is_empty()
            {
                let selected = range.slice_str(&self.doc().generated_markdown);
                if !selected.contains('\n') && selected.chars().count() <= 200 {
                    self.doc_mut().markdown_find.query = selected.to_owned();
                    self.doc_mut().markdown_find.current = 0;
                }
            }
            self.doc_mut().markdown_find.open = true;
            self.doc_mut().markdown_find.focus_query = true;
        }

        // 主快捷键 + / - / 0 调整源码编辑器字号，与编辑器里 Ctrl+滚轮等价。
        // Ctrl+= 与 Ctrl+Shift+=（即 Ctrl++）都算放大。
        if self.showing_doc() {
            let zoom_in = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Equals);
            let zoom_in_shift = egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Equals,
            );
            let zoom_out = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Minus);
            let zoom_reset = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Num0);
            let current = self.config.editor_font_size;
            let next = ctx.input_mut(|input| {
                if input.consume_shortcut(&zoom_in) || input.consume_shortcut(&zoom_in_shift) {
                    Some(current + 1.0)
                } else if input.consume_shortcut(&zoom_out) {
                    Some(current - 1.0)
                } else if input.consume_shortcut(&zoom_reset) {
                    Some(14.0)
                } else {
                    None
                }
            });
            if let Some(size) = next {
                let size = size.clamp(
                    crate::models::EDITOR_FONT_SIZE_MIN,
                    crate::models::EDITOR_FONT_SIZE_MAX,
                );
                self.config.editor_font_size = size;
                if let Err(error) = self.save_preference(|c| c.editor_font_size = size) {
                    self.status = format!("字号已在本次生效，但配置保存失败：{error:#}");
                }
            }
        }

        // 查找条与结果抽屉同时打开时，Esc 先交给查找条；否则收起结果抽屉。
        if self.showing_doc()
            && self.doc().result_drawer_open
            && !self.doc().markdown_find.open
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.doc_mut().result_drawer_open = false;
        }
    }
}

/// 加密工作区总是启用内置输入法，普通工作区沿用用户设置。
pub(crate) fn ime_settings_of(
    ime: &crate::models::ImeConfig,
    vault_locked: bool,
) -> crate::ime::ImeSettings {
    let mut settings = crate::ime::ImeSettings::from_config(ime);
    settings.enabled |= vault_locked;
    settings
}

#[cfg(test)]
#[test]
fn encrypted_workspace_enables_ime_without_changing_the_plain_workspace_preference() {
    let mut config = crate::models::ImeConfig {
        enabled: false,
        ..Default::default()
    };
    assert!(!ime_settings_of(&config, false).enabled);
    assert!(ime_settings_of(&config, true).enabled);
    assert!(!ime_settings_of(&config, false).enabled);
    config.enabled = true;
    assert!(ime_settings_of(&config, false).enabled);
}

/// 立即写下一篇稿件的 AI 会话（关标签、关窗前）。
#[cfg(feature = "ai-workbench")]
pub(super) fn save_ai_session(
    doc: &mut crate::draft_page::DraftSession,
    store: Option<&mut crate::manuscript::ManuscriptStore>,
) -> Option<String> {
    use crate::ai_panel::session::SavedProposal;
    let pending = doc.ai_proposal.as_ref();
    // 只在真有提案时才构造快照对象；没有提案时闭包不会被调用，真被调用
    // 就给一份空快照，不让「保存会话」把程序带崩。
    let make = || match pending {
        Some(proposal) => SavedProposal::of(proposal),
        None => SavedProposal {
            before: String::new(),
            markdown: String::new(),
            label: String::new(),
            truncated: false,
        },
    };
    doc.ai_panel.save_session(
        doc.manuscript_id,
        store,
        pending
            .is_some()
            .then_some(&make as &dyn Fn() -> SavedProposal),
        true,
    )
}

#[cfg(test)]
mod autosave_tests {
    use super::*;
    use crate::app::management_samples::fixture;
    use crate::manuscript::{ManuscriptStore, NewManuscript};
    use crate::models::ManuscriptStatus;

    fn content_in_db(app: &mut GongwenApp, id: i64) -> String {
        app.manuscript_store
            .as_ref()
            .unwrap()
            .get_for_editor(id)
            .unwrap()
            .unwrap()
            .content_markdown
    }

    #[test]
    fn activate_tab_only_queues_request_and_tick_saves_with_deferred_revalidate() {
        let mut app = fixture();
        app.config.auto_save = true;
        app.doc_mut().draft.title_hint = "切标签自动保存测试".into();
        app.doc_mut().generated_markdown = "初稿".into();
        app.try_save_to_manuscript_library().unwrap();
        let id = app.doc().manuscript_id.unwrap();
        app.doc_mut().revalidate_due_at = None;

        app.doc_mut().generated_markdown = "用户编辑后的第二稿".into();
        app.open_page(NavPage::Settings);
        // 切标签绝不在 UI 线程同步写库：数据库里仍是旧稿，只挂了请求。
        assert_eq!(content_in_db(&mut app, id), "初稿");
        assert!(app.autosave_requested);

        let ctx = egui::Context::default();
        app.autosave_tick(&ctx);
        assert!(!app.autosave_requested);
        assert_eq!(content_in_db(&mut app, id), "用户编辑后的第二稿");
        let doc = &app.docs[0];
        assert!(!doc.is_dirty(), "内存库分支已同步落库并更新基线");
        assert!(
            doc.revalidate_due_at.is_some(),
            "静默保存后 revalidate 应挂防抖而非立即跑"
        );

        app.docs[0].revalidate_due_at = Some(std::time::Instant::now());
        app.flush_due_revalidations();
        assert!(app.docs[0].revalidate_due_at.is_none());
        assert!(!app.docs[0].is_dirty());

        // 显式保存仍立即 revalidate 且清掉待执行的防抖项。
        app.doc_mut().generated_markdown = "第三稿，用户主动保存。".into();
        app.save_to_manuscript_library();
        assert!(app.docs[0].revalidate_due_at.is_none());
        assert!(!app.docs[0].is_dirty());
    }

    #[test]
    fn background_autosave_updates_baseline_without_clobbering_later_typing() {
        let mut app = fixture();
        app.doc_mut().draft.title_hint = "CAS 测试".into();
        app.doc_mut().generated_markdown = "第一稿".into();
        app.try_save_to_manuscript_library().unwrap();
        let id = app.doc().manuscript_id.unwrap();
        app.doc_mut().revalidate_due_at = None;
        let (_, updated_at0, notes) = app
            .manuscript_store
            .as_ref()
            .unwrap()
            .autosave_row_info(id)
            .unwrap()
            .unwrap();

        let item = AutosaveJobItem {
            doc_key: app.doc().key,
            manuscript_id: id,
            expected_updated_at: updated_at0,
            draft_json: serde_json::to_string(&app.doc().draft).unwrap(),
            content: "后台快照A".into(),
            snapshot: app.doc().draft.clone(),
            notes,
        };
        // 后台写库期间用户继续在编辑器里敲字。
        app.doc_mut().generated_markdown = "后台快照A 又加了一句新字".into();
        let results = run_autosave_items(app.manuscript_store.as_mut().unwrap(), vec![item]);
        app.apply_autosave_results(results);

        assert_eq!(content_in_db(&mut app, id), "后台快照A");
        assert_eq!(app.doc().generated_markdown, "后台快照A 又加了一句新字");
        assert!(app.doc().is_dirty(), "快照之后的新输入必须保持脏标");
        assert_eq!(
            app.doc()
                .saved_baseline
                .as_ref()
                .map(|pair| pair.1.as_str()),
            Some("后台快照A")
        );
        assert!(app.docs[0].revalidate_due_at.is_some());
    }

    #[test]
    fn stale_autosave_snapshot_is_skipped_after_explicit_save() {
        let mut app = fixture();
        app.doc_mut().draft.title_hint = "CAS 冲突测试".into();
        app.doc_mut().generated_markdown = "第一稿".into();
        app.try_save_to_manuscript_library().unwrap();
        let id = app.doc().manuscript_id.unwrap();
        app.doc_mut().revalidate_due_at = None;
        let (_, updated_at0, notes) = app
            .manuscript_store
            .as_ref()
            .unwrap()
            .autosave_row_info(id)
            .unwrap()
            .unwrap();

        let stale_item = AutosaveJobItem {
            doc_key: app.doc().key,
            manuscript_id: id,
            expected_updated_at: updated_at0,
            draft_json: serde_json::to_string(&app.doc().draft).unwrap(),
            content: "过期的自动保存快照".into(),
            snapshot: app.doc().draft.clone(),
            notes,
        };
        // worker 写库前，用户已经显式保存了更新的内容。
        app.doc_mut().generated_markdown = "用户显式保存的新版本B".into();
        app.try_save_to_manuscript_library().unwrap();

        let results = run_autosave_items(app.manuscript_store.as_mut().unwrap(), vec![stale_item]);
        app.apply_autosave_results(results);

        assert_eq!(content_in_db(&mut app, id), "用户显式保存的新版本B");
        assert_eq!(app.doc().generated_markdown, "用户显式保存的新版本B");
        assert!(
            !app.doc().is_dirty(),
            "过期快照被拒绝后不应把文档改回脏状态"
        );
    }

    #[test]
    fn background_autosave_worker_persists_to_disk_store_off_ui_thread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manuscripts.db");
        let mut store = ManuscriptStore::open_ui(&path).unwrap();
        let mut app = fixture();
        app.config.auto_save = true;
        let id = store
            .create(
                &NewManuscript {
                    snapshot: app.doc().draft.clone(),
                    content_markdown: "磁盘初稿".into(),
                    status: ManuscriptStatus::Draft,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        app.manuscript_store = Some(store);
        app.doc_mut().manuscript_id = Some(id);
        app.doc_mut().generated_markdown = "磁盘初稿".into();
        app.doc_mut().mark_saved();
        app.doc_mut().generated_markdown = "后台 worker 写进磁盘的正文".into();
        app.autosave_requested = true;

        let ctx = egui::Context::default();
        app.autosave_tick(&ctx);
        assert!(app.autosave_in_flight, "磁盘库自动保存应派发后台 worker");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.autosave_in_flight && std::time::Instant::now() < deadline {
            app.poll_background_tasks(&ctx);
            if app.autosave_in_flight {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        assert!(
            !app.autosave_in_flight,
            "后台自动保存应按时完成并回主线程收尾"
        );

        // 另开全新连接读磁盘库，确认不是内存假象；FTS 也已一并入库。
        let reader = ManuscriptStore::open_ui(&path).unwrap();
        assert_eq!(
            reader.get_for_editor(id).unwrap().unwrap().content_markdown,
            "后台 worker 写进磁盘的正文"
        );
        assert!(!reader.search_content("磁盘", 10).unwrap().is_empty());
        assert!(!app.docs[0].is_dirty());
    }
}

#[cfg(test)]
mod session_plan_tests {
    use super::*;
    use crate::app::management_samples::fixture;

    fn create_plan_shell(app: &mut GongwenApp, kind: &str, title: &str) -> i64 {
        app.manuscript_store
            .as_mut()
            .unwrap()
            .create_plan_shell(kind, title, "", "{\"id\":\"session-test\"}")
            .unwrap()
    }

    #[test]
    fn session_with_plan_tab_roundtrips_and_restores_active() {
        let mut app = fixture();
        let p1 = create_plan_shell(&mut app, "roadmap", "路线图一");
        let p2 = create_plan_shell(&mut app, "weekly", "周计划二");
        let p3 = create_plan_shell(&mut app, "roadmap", "路线图三");
        let expected_tabs = vec![
            TabRef::Plan(p1),
            TabRef::Page(NavPage::Settings),
            TabRef::Plan(p2),
            TabRef::Plan(p3),
        ];

        // Plan 位于首、中、尾，且活动标签分别指向各个 Plan。
        for active in [0usize, 2, 3] {
            app.tabs = expected_tabs.clone();
            app.active_tab = active;
            app.remember_session();

            // 模拟重启前内存标签不同。
            app.tabs = vec![TabRef::Page(NavPage::Manuscript)];
            app.active_tab = 0;
            app.restore_session();

            assert_eq!(
                app.tabs, expected_tabs,
                "活动下标 {active} 恢复标签列表不一致"
            );
            assert_eq!(app.active_tab, active, "活动标签必须指回原计划标签");
            assert!(matches!(app.tabs[app.active_tab], TabRef::Plan(_)));
        }

        // 其中一个计划后来被删除：恢复时只跳过已删除的计划，其余与活动位置保持正确。
        app.manuscript_store
            .as_mut()
            .unwrap()
            .shared_conn()
            .execute("DELETE FROM manuscripts WHERE id=?1", [p2])
            .unwrap();
        app.tabs = vec![TabRef::Plan(p1), TabRef::Plan(p2), TabRef::Plan(p3)];
        app.active_tab = 2;
        app.remember_session();
        app.tabs = vec![TabRef::Page(NavPage::Manuscript)];
        app.active_tab = 0;
        app.restore_session();
        assert_eq!(app.tabs, vec![TabRef::Plan(p1), TabRef::Plan(p3)]);
        assert_eq!(app.active_tab, 1);
    }

    #[test]
    fn legacy_open_tabs_rows_without_plan_still_restore() {
        let mut app = fixture();
        let ms_id = app
            .manuscript_store
            .as_mut()
            .unwrap()
            .create(
                &crate::manuscript::NewManuscript {
                    snapshot: crate::models::DraftInput {
                        title_hint: "旧会话公文".into(),
                        ..Default::default()
                    },
                    content_markdown: "# 旧会话公文\n\n正文".into(),
                    status: crate::models::ManuscriptStatus::Draft,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        // 直接写旧版只有 doc / page 的 open_tabs 行，模拟升级前数据库。
        app.manuscript_store
            .as_mut()
            .unwrap()
            .shared_conn()
            .execute_batch(&format!(
                "DELETE FROM open_tabs;\
                 INSERT INTO open_tabs(ord, kind, manuscript_id, page, is_active) \
                 VALUES(0, 'doc', {ms_id}, NULL, 0), (1, 'page', NULL, 'settings', 1);"
            ))
            .unwrap();

        app.tabs = vec![TabRef::Page(NavPage::Manuscript)];
        app.active_tab = 0;
        app.restore_session();
        assert_eq!(app.tabs.len(), 2);
        assert!(matches!(app.tabs[0], TabRef::Doc(_)));
        assert_eq!(app.tabs[1], TabRef::Page(NavPage::Settings));
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.docs[0].manuscript_id, Some(ms_id));

        // 新保存写入 Plan 再读回同样保持顺序与活动标记。
        let plan_ms = create_plan_shell(&mut app, "weekly", "后续新建周计划");
        app.manuscript_store
            .as_mut()
            .unwrap()
            .save_open_tabs(
                &[
                    manuscript::OpenTab::Manuscript(ms_id),
                    manuscript::OpenTab::Plan(plan_ms),
                    manuscript::OpenTab::Page("settings".into()),
                ],
                1,
            )
            .unwrap();
        app.restore_session();
        assert_eq!(
            app.tabs,
            vec![
                TabRef::Doc(app.docs[0].key),
                TabRef::Plan(plan_ms),
                TabRef::Page(NavPage::Settings),
            ]
        );
        assert_eq!(app.active_tab, 1);
    }
}

#[cfg(all(test, feature = "task-assistant"))]
mod shortcut_plan_tests {
    use super::*;
    use crate::app::management_samples::fixture;
    use crate::app::work_plan::ManuscriptSection;

    fn key_down(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn run_shortcut(app: &mut GongwenApp, ctx: &egui::Context, event: egui::Event) -> bool {
        let tracked_key = match &event {
            egui::Event::Key { key, .. } => Some(*key),
            _ => None,
        };
        let consumed = std::cell::Cell::new(false);
        crate::test_support::run_ui(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events: vec![event],
                ..Default::default()
            },
            |ui| {
                app.handle_shortcuts(ui.ctx());
                consumed.set(tracked_key.is_none_or(|k| {
                    !ctx.input(|input| {
                        input.events.iter().any(|e| {
                            matches!(e, egui::Event::Key { key, pressed: true, .. } if *key == k)
                        })
                    })
                }));
            },
        );
        consumed.get()
    }

    #[test]
    fn plan_tab_shortcuts_close_with_ctrl_w_but_keep_ctrl_s_n_f_for_plan() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let (ms_a, ms_b) = {
            let store = app.work_plan_store.as_mut().unwrap();
            let a = store.create_weekly("周计划 A").unwrap().manuscript_id;
            let b = store.create_roadmap("路线 B").unwrap().manuscript_id;
            (a, b)
        };
        app.tabs = vec![
            TabRef::Page(NavPage::Settings),
            TabRef::Plan(ms_a),
            TabRef::Plan(ms_b),
        ];
        app.active_tab = 1;
        app.docs[0].generated_markdown = "未保存正文".into();

        assert!(
            !run_shortcut(
                &mut app,
                &ctx,
                key_down(egui::Key::S, egui::Modifiers::COMMAND)
            ),
            "计划标签下 Ctrl+S 不应被全局处理吞掉"
        );
        assert!(
            !run_shortcut(
                &mut app,
                &ctx,
                key_down(egui::Key::N, egui::Modifiers::COMMAND)
            ),
            "计划标签下 Ctrl+N 应留给计划视图新建任务/节点"
        );
        assert_eq!(app.docs.len(), 1, "Ctrl+N 不应在计划标签下新建公文");
        assert!(
            !run_shortcut(
                &mut app,
                &ctx,
                key_down(egui::Key::F, egui::Modifiers::COMMAND)
            ),
            "计划标签下 Ctrl+F 不应被公文查找吞掉"
        );

        assert!(
            run_shortcut(
                &mut app,
                &ctx,
                key_down(egui::Key::W, egui::Modifiers::COMMAND)
            ),
            "Ctrl+W 应关闭当前计划标签"
        );
        assert_eq!(
            app.tabs,
            vec![TabRef::Page(NavPage::Settings), TabRef::Plan(ms_b)],
            "Ctrl+W 关闭当前计划标签后由后一格接管"
        );
        assert_eq!(app.active_tab, 1);
    }

    #[test]
    fn ctrl_tab_and_ctrl_digits_follow_tab_strip_order_not_doc_index() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        let doc_key = app.docs[0].key;
        app.tabs = vec![
            TabRef::Doc(doc_key),
            TabRef::Page(NavPage::Settings),
            TabRef::Plan(77),
            TabRef::Page(NavPage::Vocabulary),
        ];
        app.active_tab = 0;

        assert!(run_shortcut(
            &mut app,
            &ctx,
            key_down(egui::Key::Tab, egui::Modifiers::CTRL)
        ));
        assert_eq!(app.active_tab, 1, "Ctrl+Tab 应切到第 2 格页面标签");
        assert!(run_shortcut(
            &mut app,
            &ctx,
            key_down(egui::Key::Tab, egui::Modifiers::CTRL)
        ));
        assert_eq!(app.active_tab, 2, "Ctrl+Tab 应跨到第 3 格计划标签");
        assert!(run_shortcut(
            &mut app,
            &ctx,
            key_down(
                egui::Key::Tab,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT
            )
        ));
        assert_eq!(app.active_tab, 1, "Ctrl+Shift+Tab 应回切一格");

        assert!(run_shortcut(
            &mut app,
            &ctx,
            key_down(egui::Key::Num2, egui::Modifiers::COMMAND)
        ));
        assert_eq!(
            app.active_tab, 1,
            "Ctrl+2 应激活 self.tabs 第 2 格（尽管 docs 里只有 1 篇公文）"
        );
        assert!(run_shortcut(
            &mut app,
            &ctx,
            key_down(egui::Key::Num4, egui::Modifiers::COMMAND)
        ));
        assert_eq!(app.active_tab, 3, "Ctrl+4 应切到第 4 格页面标签");
        assert!(run_shortcut(
            &mut app,
            &ctx,
            key_down(egui::Key::Num9, egui::Modifiers::COMMAND)
        ));
        assert_eq!(app.active_tab, 3, "Ctrl+9 固定切到最后一格标签");
    }

    #[test]
    fn make_word_shortcut_is_not_consumed_while_text_input_focused() {
        let ctx = egui::Context::default();
        let mut app = fixture();
        crate::test_support::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut app.work_plan_ui.library_query)
                        .id(egui::Id::unique("test_focused_library_query")),
                );
                resp.request_focus();
            },
        );
        crate::test_support::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.work_plan_ui.library_query)
                        .id(egui::Id::unique("test_focused_library_query")),
                );
            },
        );
        assert!(ctx.egui_wants_keyboard_input());
        assert!(
            !run_shortcut(
                &mut app,
                &ctx,
                key_down(
                    egui::Key::A,
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                ),
            ),
            "输入框聚焦时 Ctrl+Shift+A 造词不应被全局弹窗抢走"
        );
    }

    #[test]
    fn manuscript_section_roundtrips_in_session_and_active_index_survives() {
        let mut app = fixture();
        app.manuscript_section = ManuscriptSection::Weekly;
        app.tabs = vec![
            TabRef::Page(NavPage::Manuscript),
            TabRef::Page(NavPage::Settings),
        ];
        app.active_tab = 0;
        app.remember_session();

        app.manuscript_section = ManuscriptSection::Roadmap;
        app.tabs = vec![TabRef::Page(NavPage::Settings)];
        app.active_tab = 0;
        app.restore_session();
        assert_eq!(app.manuscript_section, ManuscriptSection::Weekly);
        assert_eq!(
            app.tabs,
            vec![
                TabRef::Page(NavPage::Manuscript),
                TabRef::Page(NavPage::Settings)
            ]
        );
        assert_eq!(app.active_tab, 0);

        app.tabs = vec![TabRef::Page(NavPage::Settings)];
        app.active_tab = 0;
        app.remember_session();
        app.tabs = vec![TabRef::Page(NavPage::Manuscript)];
        app.restore_session();
        assert_eq!(app.tabs, vec![TabRef::Page(NavPage::Settings)]);
    }
}
