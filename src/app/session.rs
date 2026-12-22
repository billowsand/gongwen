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
    /// 内容离开加密工作区前，由外壳统一显示风险确认。
    ConfirmPlaintextOutput {
        operation: String,
        /// 与本次操作匹配的风险文案（打印前导出用合并文案，普通导出用默认明文文案）。
        warning: &'static str,
        /// 本次文档出口的密级；有值时按密级决定加密还是明文（见 `output_guard`）。
        marking: Option<String>,
        action: super::output_guard::OutputAction,
    },
    ChooseDraftDelivery {
        key: DocKey,
        selection: crate::models::ExportSelection,
        open: Option<crate::draft_page::ExportKind>,
        copy: Option<super::output_guard::OutputAction>,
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
            Some(TabRef::Page(_) | TabRef::Pdf(_) | TabRef::DraftPdf(_)) => {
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
                        .add(theme::secondary_icon_button(theme::Icon::Trash, "不保存"))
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
                manuscript::OpenTab::Page(name) => match NavPage::from_key(name) {
                    Some(page) => TabRef::Page(page),
                    None => continue,
                },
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
        self.activate_tab(restored_active.min(self.tabs.len() - 1));
        for index in 0..self.docs.len() {
            self.refresh_committed_baseline(index);
            self.draft_page_at(index).revalidate();
        }
        self.status = format!("已恢复上次打开的 {} 个标签。", self.tabs.len());
    }

    /// 把当前标签写进稿件库，供下次启动恢复。未入库的新稿没有身份，跳过。
    pub(crate) fn remember_session(&mut self) {
        let tabs: Vec<manuscript::OpenTab> = self
            .tabs
            .iter()
            .filter_map(|item| match item {
                TabRef::Doc(key) => {
                    let index = self.doc_index_of_key(*key)?;
                    let id = self.docs[index].manuscript_id?;
                    Some(manuscript::OpenTab::Manuscript(id))
                }
                TabRef::Page(page) => Some(manuscript::OpenTab::Page(page.key().to_string())),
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
                TabRef::Page(page) => tabs
                    .iter()
                    .position(|t| *t == manuscript::OpenTab::Page(page.key().to_string())),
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

    /// 定时自动保存：把有改动且已入库的稿件静默写回。
    pub(crate) fn autosave_tick(&mut self) {
        if !self.config.auto_save || self.manuscript_import_busy {
            return;
        }
        let interval =
            std::time::Duration::from_secs(self.config.clamped_auto_save_interval_secs());
        if self.last_autosave.elapsed() < interval {
            return;
        }
        self.last_autosave = std::time::Instant::now();
        self.autosave_all();
    }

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

    /// 保存整份配置；成功后同步清掉设置页与 AI 管理页的脏标。
    /// 主题、纸面、图表样式、缩放这些“点了立即生效并保存”的入口也走这里，
    /// 否则整份配置已落盘、底部还挂着“有未保存改动”。
    pub(crate) fn save_config(&mut self) -> anyhow::Result<()> {
        storage::save(&self.config)?;
        self.note_config_persisted();
        Ok(())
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
        if ctx.input_mut(|input| input.consume_shortcut(&save)) && self.showing_doc() {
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
        if ctx.input_mut(|input| input.consume_shortcut(&make_word)) {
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
        if ctx.input_mut(|input| input.consume_shortcut(&new_doc)) {
            if matches!(
                self.tabs.get(self.active_tab),
                Some(TabRef::Page(NavPage::ImeTable))
            ) {
                self.ime.open_add_word("", None);
            } else {
                self.new_blank_manuscript();
            }
        }

        if self.showing_doc() || matches!(self.tabs.get(self.active_tab), Some(TabRef::DraftPdf(_)))
        {
            let close = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::W);
            if ctx.input_mut(|input| input.consume_shortcut(&close)) {
                self.request_close_tab(self.active_tab);
            }
        }
        if self.showing_doc() && !self.docs.is_empty() {
            // macOS 的 Command+Tab 由系统用于切换应用，因此稿件前后切换特意
            // 保留 Control+Tab / Control+Shift+Tab；其他平台沿用原有组合。
            let next = egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::Tab);
            if ctx.input_mut(|input| input.consume_shortcut(&next)) {
                self.activate_doc((self.active_doc + 1) % self.docs.len());
            }
            let prev = egui::KeyboardShortcut::new(
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                egui::Key::Tab,
            );
            if ctx.input_mut(|input| input.consume_shortcut(&prev)) {
                self.activate_doc((self.active_doc + self.docs.len() - 1) % self.docs.len());
            }
        }
        // 主快捷键+1..9 直达第 N 个标签，第 9 个固定指最后一篇。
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
            if ctx.input_mut(|input| input.consume_shortcut(&shortcut)) && !self.docs.is_empty() {
                let index = if offset == 8 {
                    self.docs.len() - 1
                } else {
                    offset.min(self.docs.len() - 1)
                };
                self.activate_doc(index);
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
                self.config.editor_font_size = size.clamp(
                    crate::models::EDITOR_FONT_SIZE_MIN,
                    crate::models::EDITOR_FONT_SIZE_MAX,
                );
                if let Err(error) = self.save_config() {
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
