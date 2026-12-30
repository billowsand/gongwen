//! 分阶段写作界面与后台任务桥接；正式正文只通过既有提案入口写入。

#[cfg(test)]
mod live_tests;
mod materials;
mod pages;
#[cfg(test)]
mod tests;
mod validation;

use crate::agent::writing::{
    self, Action, Coverage, SourceRole, SourceSnapshot, Stage, WritingTask,
};
use crate::ai_services::backend::LmBackend;
use crate::draft_page::DraftPage;
use crate::models::{AppConfig, TemplateKind};
use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use materials::{MaterialPicker, SourceViewer};

/// 旧「分阶段写作」执行入口的退役开关（统一写作第五阶段）。
///
/// 打开时：面板只能查看、导出和「复制为新的 Pi 任务」，老的六阶段流程不再启动。
/// 实现先保留到主代理真机验收后删除；临时回退把它改成 `false` 即可。
const LEGACY_WRITING_RETIRED: bool = true;

/// 会丢掉成果或替换人工修改的操作，先弹框确认再做。
enum Confirm {
    RemoveSource(String),
    RemoveSection(String),
    Repolish,
}

enum Update {
    Progress(Box<WritingTask>),
    Finished(Box<WritingTask>, Option<String>),
    Imported(Vec<SourceSnapshot>, Vec<String>),
}

/// 每篇稿件独立持有，后台执行时编辑缓冲冻结，避免旧结果覆盖人工输入。
pub(crate) struct WritingPanel {
    pub(crate) open: bool,
    pub(crate) task: WritingTask,
    pub(crate) running: bool,
    pub(crate) proposal_turn: Option<u64>,
    loaded_for: Option<i64>,
    dirty: bool,
    last_edit: Option<Instant>,
    pub(crate) save_error: Option<String>,
    load_failed: bool,
    receiver: Option<Receiver<Update>>,
    cancel: Arc<AtomicBool>,
    pub(crate) section: usize,
    artifact_tab: usize,
    revise: String,
    /// 每节各自的修改要求，切换章节不串。
    rewrite_drafts: HashMap<String, String>,
    picker: Option<MaterialPicker>,
    source_viewer: Option<SourceViewer>,
    evidence_open: bool,
    import_errors: Vec<String>,
    readiness: [Option<String>; 6],
    /// 已有成果时主题先改在这里，用户点「应用」才写进任务。
    topic_draft: Option<String>,
    confirm: Option<Confirm>,
    readiness_valid: bool,
    delivery_cache: Option<(u64, Vec<String>)>,
    /// 正在看的阶段；运行中进度更新只改任务阶段，不把用户拉回去。
    pub(crate) view_stage: Stage,
    view_manual: bool,
    /// 覆盖率按任务修订号缓存：每帧重算 MB 级材料的切块与哈希会卡帧。
    coverage_cache: Option<CoverageCache>,
    revision: u64,
    #[cfg(test)]
    coverage_computations: usize,
}

struct CoverageCache {
    revision: u64,
    topic: Coverage,
    sources: HashMap<String, Coverage>,
}

impl WritingPanel {
    /// 打开旧分阶段写作任务的历史界面，保留现有的侧栏切换与权限入口。
    #[cfg(feature = "ai-workbench")]
    pub(crate) fn open_legacy(&mut self) {
        self.open = true;
    }

    pub(crate) fn has_history(&self) -> bool {
        self.load_failed
            || !self.task.topic.trim().is_empty()
            || !self.task.sources.is_empty()
            || !self.task.sections.is_empty()
            || !self.task.final_markdown.is_empty()
    }
    pub(crate) fn new(kind: TemplateKind) -> Self {
        Self {
            open: false,
            task: WritingTask::new(kind),
            running: false,
            proposal_turn: None,
            loaded_for: None,
            dirty: false,
            last_edit: None,
            save_error: None,
            load_failed: false,
            receiver: None,
            cancel: Arc::new(AtomicBool::new(false)),
            section: 0,
            artifact_tab: 0,
            revise: String::new(),
            rewrite_drafts: HashMap::new(),
            picker: None,
            source_viewer: None,
            evidence_open: true,
            import_errors: Vec::new(),
            readiness: std::array::from_fn(|_| None),
            readiness_valid: false,
            topic_draft: None,
            confirm: None,
            delivery_cache: None,
            view_stage: Stage::Prepare,
            view_manual: false,
            coverage_cache: None,
            revision: 0,
            #[cfg(test)]
            coverage_computations: 0,
        }
    }

    fn invalidate_caches(&mut self) {
        self.readiness_valid = false;
        self.delivery_cache = None;
        self.coverage_cache = None;
        self.revision = self.revision.wrapping_add(1);
    }

    fn changed(&mut self) {
        self.invalidate_caches();
        self.dirty = true;
        self.last_edit = Some(Instant::now());
        self.task.error = None;
    }

    /// 覆盖率缓存命中时不重切材料、不算哈希；任务变化后自动重算。
    pub(crate) fn coverage(&mut self) -> Coverage {
        self.ensure_coverage_cache();
        self.coverage_cache
            .as_ref()
            .map(|cache| cache.topic)
            .unwrap_or_default()
    }

    /// 单份材料的提炼 / 分析进度，同样按修订号缓存（素材列表、阶段勾与调用估算每帧都要）。
    pub(crate) fn source_coverage(&mut self, source_id: &str) -> Coverage {
        self.ensure_coverage_cache();
        if let Some(coverage) = self
            .coverage_cache
            .as_ref()
            .and_then(|cache| cache.sources.get(source_id))
        {
            return *coverage;
        }
        let coverage = self.task.source_coverage(source_id);
        if let Some(cache) = self.coverage_cache.as_mut() {
            cache.sources.insert(source_id.to_string(), coverage);
        }
        coverage
    }

    /// 阶段是否已经完成（用于阶段导航的勾）。
    pub(crate) fn stage_complete(&mut self, stage: Stage) -> bool {
        match stage {
            Stage::Prepare => {
                !self.task.topic.trim().is_empty()
                    && self
                        .task
                        .sources
                        .iter()
                        .any(|source| source.role == SourceRole::Content)
            }
            Stage::Extract => {
                let coverage = self.coverage();
                if coverage.total == 0 || coverage.pending > 0 || coverage.failed > 0 {
                    return false;
                }
                let sources: Vec<String> = self
                    .task
                    .sources
                    .iter()
                    .filter(|source| source.role != SourceRole::Content)
                    .map(|source| source.id.clone())
                    .collect();
                sources.iter().all(|id| {
                    let progress = self.source_coverage(id);
                    progress.total == 0 || (progress.pending == 0 && progress.failed == 0)
                })
            }
            Stage::Outline => !self.task.sections.is_empty() && self.task.outline_confirmed,
            Stage::Collect => {
                !self.task.sections.is_empty()
                    && self
                        .task
                        .sections
                        .iter()
                        .all(|section| self.task.section_assigned(section))
            }
            Stage::Write => {
                !self.task.sections.is_empty()
                    && self.task.sections.iter().all(|section| {
                        !section.markdown.trim().is_empty()
                            && matches!(
                                section.status,
                                crate::agent::writing::SectionStatus::Done
                                    | crate::agent::writing::SectionStatus::ManualDone
                                    | crate::agent::writing::SectionStatus::ReviewReady
                            )
                    })
            }
            Stage::Review => !self.task.final_markdown.trim().is_empty(),
        }
    }

    /// 这一阶段有失败块或失效的成果，需要用户回来看一眼。
    pub(crate) fn stage_attention(&mut self, stage: Stage) -> bool {
        match stage {
            Stage::Extract => {
                let coverage = self.coverage();
                coverage.failed > 0 || (coverage.done > 0 && coverage.pending > 0)
            }
            // 提纲确认过、但有章节在改纲或重新提炼后还没重新分配素材。
            Stage::Collect => {
                self.task.outline_confirmed
                    && self
                        .task
                        .sections
                        .iter()
                        .any(|section| !section.assigned_query.is_empty())
                    && self
                        .task
                        .sections
                        .iter()
                        .any(|section| !self.task.section_assigned(section))
            }
            Stage::Outline => !self.task.sections.is_empty() && !self.task.outline_confirmed,
            Stage::Write => {
                self.task.stale_reason.is_some()
                    && self
                        .task
                        .sections
                        .iter()
                        .any(|section| !section.markdown.trim().is_empty())
            }
            Stage::Prepare | Stage::Review => false,
        }
    }

    /// 长任务的总进度：主题提炼 + 各节分配素材 + 各节正文。
    pub(crate) fn overall_progress(&mut self) -> (usize, usize) {
        use crate::agent::writing::SectionStatus;
        let topic = self.coverage();
        let sections = self.task.sections.len();
        let assigned = self
            .task
            .sections
            .iter()
            .filter(|section| self.task.section_assigned(section))
            .count();
        let written = self
            .task
            .sections
            .iter()
            .filter(|section| {
                !section.markdown.trim().is_empty()
                    && matches!(
                        section.status,
                        SectionStatus::Done
                            | SectionStatus::ManualDone
                            | SectionStatus::ReviewReady
                    )
            })
            .count();
        (topic.done + assigned + written, topic.total + sections * 2)
    }

    /// 主操作旁的预计模型调用次数；口径写在悬停说明里。
    pub(crate) fn estimated_calls(&mut self) -> Option<(String, String)> {
        let basis = "按当前材料量与上次运行的块宽粗估：内容材料按约半个模型窗口一批投送，每份样稿一次；\
                     实际批数随模型窗口变化，失败重试另计";
        match self.task.stage {
            Stage::Prepare => {
                let coverage = self.coverage();
                if coverage.total == 0 {
                    return None;
                }
                let content: usize = self
                    .task
                    .sources
                    .iter()
                    .filter(|source| source.role == SourceRole::Content)
                    .map(|source| source.text.len())
                    .sum();
                let batches = content.div_ceil(self.task.chunk_bytes.max(1)).max(1);
                let samples = self
                    .task
                    .sources
                    .iter()
                    .filter(|source| source.role != SourceRole::Content)
                    .count();
                Some((
                    format!(
                        "开始提炼前：预计约 {} 次模型调用（内容 {} 批 + 样稿 {} 份）",
                        batches + samples,
                        batches,
                        samples
                    ),
                    basis.to_string(),
                ))
            }
            Stage::Outline => Some((
                "确认提纲后：从已提炼的素材分配各节，约 1 次模型调用，不再重读原文".into(),
                basis.to_string(),
            )),
            Stage::Collect => {
                let total: usize = self.task.sections.iter().map(|s| s.target_chars).sum();
                let text = if total <= crate::agent::writing::ONE_SHOT_MAX_CHARS {
                    format!("开始写作前：全文约 {total} 字，整篇一次写成，约 1 次模型调用")
                } else {
                    format!(
                        "开始写作前：全文约 {total} 字，超过一次成文上限，逐节写约 {} 次以上模型调用",
                        self.task.sections.len()
                    )
                };
                Some((text, basis.to_string()))
            }
            Stage::Extract | Stage::Write | Stage::Review => None,
        }
    }

    fn ensure_coverage_cache(&mut self) {
        if self
            .coverage_cache
            .as_ref()
            .is_some_and(|cache| cache.revision == self.revision)
        {
            return;
        }
        let topic = self.task.coverage();
        #[cfg(test)]
        {
            self.coverage_computations += 1;
        }
        self.coverage_cache = Some(CoverageCache {
            revision: self.revision,
            topic,
            sources: HashMap::new(),
        });
    }

    fn ready(&mut self, stage: Stage) -> Result<(), String> {
        if !self.readiness_valid {
            self.readiness = std::array::from_fn(|index| {
                self.task
                    .ready_for(Stage::ALL[index])
                    .err()
                    .map(|error| error.to_string())
            });
            self.readiness_valid = true;
        }
        self.readiness[stage.index()].clone().map_or(Ok(()), Err)
    }

    pub(crate) fn pause(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn waiting_to_save(&self) -> bool {
        self.dirty
    }

    /// 不依赖当前标签是否可见，应用层每帧收取结果并保存编辑。
    pub(crate) fn sync(&mut self, id: Option<i64>, force: bool) {
        if let Some(id) = id
            && self.loaded_for != Some(id)
        {
            let adopt = self.loaded_for.is_none() && self.dirty;
            self.loaded_for = Some(id);
            if !adopt {
                match writing::store::load(id) {
                    Ok(Some(task)) => {
                        self.task = task;
                        self.view_stage = self.task.stage;
                        self.view_manual = false;
                        self.topic_draft = None;
                        self.invalidate_caches();
                    }
                    Ok(None) => {}
                    Err(error) => {
                        self.load_failed = true;
                        self.save_error = Some(format!("读取写作任务失败：{error:#}"));
                    }
                }
            }
        }
        let mut updates = Vec::new();
        let mut disconnected = false;
        if let Some(receiver) = &self.receiver {
            loop {
                match receiver.try_recv() {
                    Ok(update) => updates.push(update),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        for update in updates {
            self.invalidate_caches();
            match update {
                Update::Progress(task) => {
                    let old_stage = self.task.stage;
                    self.task = *task;
                    if !self.view_manual || self.view_stage == old_stage {
                        self.view_stage = self.task.stage;
                        self.view_manual = false;
                    }
                }
                Update::Finished(task, error) => {
                    let old_stage = self.task.stage;
                    self.task = *task;
                    self.task.error = error;
                    if !self.view_manual || self.view_stage == old_stage {
                        self.view_stage = self.task.stage;
                        self.view_manual = false;
                    }
                    self.running = false;
                    self.receiver = None;
                    self.dirty = true;
                    self.last_edit = None;
                }
                Update::Imported(sources, errors) => {
                    for source in sources {
                        self.task.add_source(source);
                    }
                    self.import_errors = errors;
                    self.running = false;
                    self.receiver = None;
                    self.changed();
                    self.last_edit = None;
                }
            }
        }
        if disconnected && self.running {
            self.running = false;
            self.receiver = None;
            self.task.error =
                Some("后台任务提前结束；已完成的处理单元保留，可以接着跑或重试导入".into());
        }
        let Some(id) = id else {
            if force && self.dirty {
                self.save_error = Some("写作任务尚未关联稿件，请先保存本篇稿件后再离开".into());
            }
            return;
        };
        if self.load_failed || self.running || !self.dirty {
            return;
        }
        if !force
            && self
                .last_edit
                .is_some_and(|time| time.elapsed() < Duration::from_millis(600))
        {
            return;
        }
        match writing::store::save(id, &self.task) {
            Ok(()) => {
                self.dirty = false;
                self.save_error = None;
            }
            Err(error) => {
                self.save_error = Some(format!("保存写作任务失败：{error:#}"));
                self.last_edit = Some(Instant::now());
            }
        }
    }

    pub(crate) fn import_files(
        &mut self,
        paths: Vec<PathBuf>,
        role: SourceRole,
        ctx: egui::Context,
    ) {
        if self.running {
            return;
        }
        self.running = true;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        self.task.status = "正在导入材料…".into();
        std::thread::spawn(move || {
            let mut sources = Vec::new();
            let mut errors = Vec::new();
            for path in paths {
                if cancel.load(Ordering::Relaxed) {
                    errors.push("导入已停止，未完成的文件需要重新导入".into());
                    break;
                }
                let title = crate::doc_import::file_label(&path);
                let result = crate::doc_import::to_knowledge_markdown(&path)
                    .and_then(|text| SourceSnapshot::new(title.clone(), role, text));
                match result {
                    Ok(source) => sources.push(source),
                    Err(error) => errors.push(format!("《{title}》：{error:#}")),
                }
            }
            let _ = sender.send(Update::Imported(sources, errors));
            ctx.request_repaint();
        });
    }

    fn start(
        &mut self,
        id: i64,
        config: AppConfig,
        action: Action,
        ctx: egui::Context,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(!self.running && !self.load_failed, "当前任务尚不可运行");
        writing::store::save(id, &self.task)?;
        self.dirty = false;
        self.save_error = None;
        self.picker = None;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let mut task = self.task.clone();
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        self.running = true;
        self.task.error = None;
        std::thread::spawn(move || {
            let model = LmBackend::new(&config, cancel.clone());
            let result = writing::run(&mut task, action, &model, &mut |task| {
                writing::store::save(id, task)?;
                sender
                    .send(Update::Progress(Box::new(task.clone())))
                    .map_err(|_| anyhow::anyhow!("写作界面已关闭，进度已保存"))?;
                ctx.request_repaint();
                Ok(())
            });
            let mut error = result.err().map(|error| format!("{error:#}"));
            if cancel.load(Ordering::Relaxed) {
                task.status = "已暂停，可从已保存的位置继续".into();
            }
            task.error.clone_from(&error);
            if let Err(save) = writing::store::save(id, &task) {
                error = Some(format!("{}；保存失败：{save:#}", error.unwrap_or_default()));
            }
            let _ = sender.send(Update::Finished(Box::new(task), error));
            ctx.request_repaint();
        });
        Ok(())
    }
}

impl DraftPage<'_> {
    fn writing_confirm_modal(&mut self, ctx: &egui::Context, action: &mut Option<Action>) {
        let Some(confirm) = &self.doc.writing.confirm else {
            return;
        };
        let task = &self.doc.writing.task;
        let (title, message, button, icon) = match confirm {
            Confirm::RemoveSource(id) => {
                let Some(source) = task.sources.iter().find(|s| &s.id == id) else {
                    self.doc.writing.confirm = None;
                    return;
                };
                let (cards, chunks) = task.source_impact(id);
                let after = if source.role == SourceRole::Content {
                    "提纲需要重新确认；其他材料已完成的提炼与备料照常保留。"
                } else {
                    "下次提炼时按剩余样稿重新归纳（人工改过的风格与框架保留）。"
                };
                (
                    "移除材料",
                    format!(
                        "移除《{}》后，它的 {cards} 张素材卡与 {chunks} 块处理记录一并删除，不能恢复。{after}",
                        source.title
                    ),
                    "移除",
                    crate::theme::Icon::Trash,
                )
            }
            Confirm::RemoveSection(id) => {
                let Some(section) = task.sections.iter().find(|s| &s.id == id) else {
                    self.doc.writing.confirm = None;
                    return;
                };
                (
                    "删除章节",
                    format!(
                        "删除「{}」后，本节正文移入「历史提纲中的章节」，可以恢复为一节，但恢复后需要重新备料。提纲需要重新确认。",
                        section.title
                    ),
                    "删除本节",
                    crate::theme::Icon::Trash,
                )
            }
            Confirm::Repolish => (
                "重新统稿",
                "重新统稿会用新的统稿结果替换你在统稿页上的修改。当前稿会存入「统稿历史」，可以随时恢复。"
                    .to_string(),
                "重新统稿",
                crate::theme::Icon::Sparkles,
            ),
        };
        let dialog = crate::modal::dialog(
            ctx,
            egui::Id::unique(("writing_confirm", self.doc.key)),
            title,
            400.0,
            crate::modal::Dismiss::EscOrBackdrop,
            |ui| {
                ui.label(message);
                ui.add_space(10.0);
                let mut confirmed = false;
                ui.horizontal(|ui| {
                    if ui
                        .add(crate::theme::warning_icon_button(icon, button))
                        .clicked()
                    {
                        confirmed = true;
                    }
                    if ui.button("取消").clicked() {
                        ui.close();
                    }
                });
                confirmed
            },
        );
        if dialog.inner {
            let task = &mut self.doc.writing.task;
            match self.doc.writing.confirm.take() {
                Some(Confirm::RemoveSource(id)) => {
                    task.remove_source(&id);
                }
                Some(Confirm::RemoveSection(id)) => task.remove_section(&id),
                Some(Confirm::Repolish) => *action = Some(Action::Polish),
                None => {}
            }
            self.doc.writing.changed();
        } else if dialog.dismissed {
            self.doc.writing.confirm = None;
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

fn format_elapsed(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Drop for WritingPanel {
    fn drop(&mut self) {
        self.pause();
    }
}

impl DraftPage<'_> {
    /// 与管理页共用便签纸面，内部面板继续使用原有布局和交互。
    pub(crate) fn writing_workspace(&mut self, ui: &mut egui::Ui) {
        crate::theme::smartisan::management_page(ui, |ui| {
            self.writing_header(ui);
            ui.separator();
            self.writing_ui(ui);
        });
    }

    pub(crate) fn writing_header(&mut self, ui: &mut egui::Ui) {
        let was_open = self.doc.writing.open;
        ui.horizontal(|ui| {
            if ui
                .add(crate::theme::icon_text_button(
                    crate::theme::Icon::ArrowLeft,
                    "返回正文",
                ))
                .clicked()
            {
                self.doc.writing.open = false;
            }
            ui.strong("旧分阶段写作（历史）");
            ui.weak("第五阶段起新任务统一走右侧「智能写作」；这里只查看、导出与迁移旧任务。");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.doc.writing.open {
                    let form_collapsed = self.doc.form_collapsed;
                    let form_icon = if form_collapsed {
                        crate::theme::Icon::PanelOpen
                    } else {
                        crate::theme::Icon::PanelClose
                    };
                    if ui
                        .add(
                            egui::Button::image_and_text(form_icon.image(), "公文要素")
                                .image_tint_follows_text_color(true)
                                .selected(!form_collapsed)
                                .frame_when_inactive(!form_collapsed),
                        )
                        .on_hover_text(if form_collapsed {
                            "展开公文要素"
                        } else {
                            "收起公文要素"
                        })
                        .clicked()
                    {
                        self.doc.form_collapsed = !form_collapsed;
                    }
                    ui.checkbox(&mut self.doc.writing.evidence_open, "写作依据");
                    if let Some(error) = &self.doc.writing.save_error {
                        ui.colored_label(crate::theme::warn(), error);
                    } else if self.doc.writing.running {
                        ui.weak("任务进行中 · 每个处理单元保存进度");
                    } else if self.doc.writing.dirty {
                        ui.weak("保存中…");
                    } else {
                        ui.weak("已保存");
                    }
                }
            });
        });
        if was_open && !self.doc.writing.open {
            self.doc.writing.sync(self.doc.manuscript_id, true);
        }
    }

    pub(crate) fn writing_ui(&mut self, ui: &mut egui::Ui) {
        if LEGACY_WRITING_RETIRED {
            self.writing_history_ui(ui);
            return;
        }
        let mut action = None;
        let mut migrate = false;
        let editable = !self.doc.read_only() && !self.doc.writing.running;
        // 文种在外部表单里改了：立刻按新文种收窄失效、更新默认写法，不必等用户点运行。
        if !self.doc.writing.running
            && !self.doc.read_only()
            && self.doc.writing.task.kind != self.doc.draft.kind
        {
            self.doc.writing.task.sync_kind(self.doc.draft.kind);
            self.doc.writing.changed();
        }
        if !self.doc.writing.running
            && !self.doc.writing.view_manual
            && self.doc.writing.view_stage != self.doc.writing.task.stage
        {
            self.doc.writing.view_stage = self.doc.writing.task.stage;
        }
        let stage = self.doc.writing.view_stage;
        let running = self.doc.writing.running;
        ui.horizontal_wrapped(|ui| {
            for next in Stage::ALL {
                let ready = self.doc.writing.ready(next);
                // 运行中允许翻看其他阶段（只读），不被就绪条件挡在门外。
                let available = running || next == Stage::Prepare || ready.is_ok();
                let done = self.doc.writing.stage_complete(next);
                let attention = !done && self.doc.writing.stage_attention(next);
                let mark = if done {
                    " √"
                } else if attention {
                    " ⚠"
                } else {
                    ""
                };
                let response = ui.add_enabled(
                    available,
                    egui::Button::new(format!("{} {}{}", next.index() + 1, next.label(), mark))
                        .selected(stage == next),
                );
                let response = match &ready {
                    Err(reason) if !running => response.on_disabled_hover_text(reason.as_str()),
                    _ => response,
                };
                if response.clicked() {
                    self.doc.writing.view_stage = next;
                    if running {
                        self.doc.writing.view_manual = next != self.doc.writing.task.stage;
                    } else {
                        self.doc.writing.task.stage = next;
                        self.doc.writing.view_manual = false;
                        self.doc.writing.changed();
                    }
                }
            }
        });
        ui.separator();
        if let Some(reason) = &self.doc.writing.task.stale_reason {
            ui.colored_label(crate::theme::warn(), reason);
        }
        if let Some(error) = &self.doc.writing.task.error {
            ui.colored_label(crate::theme::warn(), error);
        }
        if self.doc.writing.load_failed {
            if ui.button("重试读取写作任务").clicked() {
                self.doc.writing.loaded_for = None;
                self.doc.writing.load_failed = false;
            }
            return;
        }
        let panel_frame = if crate::theme::smartisan::active() {
            crate::theme::panel(crate::theme::surface(), 8)
        } else {
            egui::Frame::side_top_panel(ui.style())
        };
        egui::Panel::bottom(egui::Id::unique(("writing_footer", self.doc.key)))
            .frame(panel_frame)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&self.doc.writing.task.status);
                    if self.doc.writing.running {
                        ui.spinner();
                        if ui.button("暂停").clicked() {
                            self.doc.writing.pause();
                        }
                    } else {
                        if let Some(resume) = &self.doc.writing.task.resume_action
                            && ui
                                .add_enabled(false, egui::Button::new("接着跑"))
                                .on_disabled_hover_text(
                                    "旧流程已停止运行；请用右侧「智能写作」，或把这一份复制为新的 Pi 任务",
                                )
                                .clicked()
                        {
                            action = Some(resume.clone());
                        }
                        // 旧流程不再从这里运行：新任务一律走右侧 Pi（统一写作第五阶段）。
                        self.writing_primary_action(ui, false, &mut action);
                        if ui
                            .button("复制为新的 Pi 任务")
                            .on_hover_text(
                                "把主题、素材（按原用途）与归纳的写法 / 结构搬进右侧「智能写作」，检查后发送；旧任务历史仍保留",
                            )
                            .clicked()
                        {
                            migrate = true;
                        }
                    }
                    if let Some((estimate, basis)) = self.doc.writing.estimated_calls() {
                        ui.weak(estimate).on_hover_text(basis);
                    }
                });
                if self.doc.writing.running
                    || (self.doc.writing.task.started_at_unix.is_some()
                        && self.doc.writing.task.resume_action.is_some())
                {
                    let (done, total) = self.doc.writing.overall_progress();
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::ProgressBar::new(if total == 0 {
                                0.0
                            } else {
                                done as f32 / total as f32
                            })
                            .desired_width(240.0)
                            .text(format!("总进度 {done} / {total}")),
                        );
                        if self.doc.writing.running
                            && let Some(started) = self.doc.writing.task.started_at_unix
                        {
                            ui.weak(format!("已用 {}", format_elapsed(unix_now() - started)));
                        }
                    });
                }
            });
        let inline_evidence = self.doc.writing.evidence_open && ui.available_width() <= 850.0;
        if self.doc.writing.evidence_open && !inline_evidence {
            egui::Panel::right(egui::Id::unique(("writing_evidence", self.doc.key)))
                .frame(panel_frame)
                .default_size(280.0)
                .size_range(240.0..=360.0)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("writing_evidence_scroll")
                        .show(ui, |ui| self.writing_evidence(ui));
                });
        }
        egui::ScrollArea::vertical()
            .id_salt(("writing_stage", self.doc.key, stage.index()))
            .show(ui, |ui| {
                if !writing::supports(self.doc.draft.kind) {
                    ui.colored_label(
                        crate::theme::warn(),
                        format!(
                            "{}有固定骨架或如实记录要求，不适合分阶段写作；已有成果可以查看，不能继续运行。",
                            self.doc.draft.kind.label()
                        ),
                    );
                }
                ui.add_enabled_ui(editable, |ui| match stage {
                    Stage::Prepare => self.writing_prepare(ui),
                    Stage::Extract => self.writing_artifacts(ui, &mut action),
                    Stage::Outline => self.writing_outline(ui, &mut action),
                    Stage::Collect => self.writing_collection(ui, &mut action),
                    Stage::Write => self.writing_sections(ui, &mut action),
                    Stage::Review => self.writing_review(ui, &mut action),
                });
                if inline_evidence {
                    ui.collapsing("写作依据与待处理事项", |ui| {
                        self.writing_evidence(ui)
                    });
                }
            });
        self.writing_material_modal(ui.ctx());
        self.writing_confirm_modal(ui.ctx(), &mut action);
        if migrate {
            self.copy_writing_task_to_pi();
            return;
        }
        if let Some(action) = action {
            self.start_writing(action, ui.ctx());
        }
    }

    /// 旧流程已停止：新任务一律走右侧「智能写作」（Pi）。
    ///
    /// 入口按钮已经置灰，但阶段页里的修改操作（重新提炼、整篇重写……）仍会走到这里，
    /// 所以这里再拦一遭：旧的六阶段流程不再启动、不再接着跑，只保留查看、导出与迁移。
    ///
    /// 实现（`writing::run` 与它下面的一整套）在统一写作第五阶段退役，但暂时保留到主代理
    /// 真机验收后再删：`LEGACY_WRITING_RETIRED` 改成 `false` 可临时回退，不影响历史数据。
    fn start_writing(&mut self, action: Action, ctx: &egui::Context) {
        if LEGACY_WRITING_RETIRED {
            self.doc.writing.task.error = Some(
                "旧的分阶段写作已停止运行：新任务请用右侧「智能写作」，或点「复制为新的 Pi 任务」把这一份搬过去。"
                    .into(),
            );
            return;
        }
        self.start_writing_legacy(action, ctx);
    }

    /// 历史面板只读显示，复制/导出不改任务；所有模型操作交给新 Pi 入口。
    fn writing_history_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("旧分阶段写作历史");
        ui.label("原任务只读保留，可查看、复制或导出。新任务统一使用右侧智能写作。");
        if ui
            .add_enabled(
                !self.doc.read_only() && !self.doc.busy,
                egui::Button::new("复制为新的 Pi 任务"),
            )
            .clicked()
        {
            self.copy_writing_task_to_pi();
            return;
        }
        if let Some(error) = &self.doc.writing.save_error {
            ui.label(error);
        }
        let task = &self.doc.writing.task;
        ui.label(format!("主题：{}", task.topic));
        egui::ScrollArea::vertical()
            .id_salt("legacy-writing-history")
            .show(ui, |ui| {
                if !task.topic_cards.is_empty() {
                    egui::CollapsingHeader::new("提炼素材").show(ui, |ui| {
                        let text = task
                            .topic_cards
                            .iter()
                            .map(|card| {
                                format!(
                                    "## {}\n\n> {}\n\n来源：{}（{}–{}）",
                                    card.point, card.quote, card.source_id, card.start, card.end
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        history_artifact(
                            ui,
                            self.doc.key,
                            self.actions,
                            "全部摘记",
                            "legacy-notes.md",
                            &text,
                        );
                    });
                }
                for (index, source) in task.sources.iter().enumerate() {
                    history_artifact(
                        ui,
                        self.doc.key,
                        self.actions,
                        &format!("材料 {} · {}", index + 1, source.title),
                        &format!("legacy-source-{}.md", index + 1),
                        &source.text,
                    );
                }
                history_artifact(
                    ui,
                    self.doc.key,
                    self.actions,
                    "归纳的写法",
                    "legacy-style.md",
                    &task.style_md,
                );
                history_artifact(
                    ui,
                    self.doc.key,
                    self.actions,
                    "归纳的结构",
                    "legacy-framework.md",
                    &task.framework_md,
                );
                for (index, section) in task.sections.iter().enumerate() {
                    let text = format!(
                        "## {}\n\n{}\n\n{}",
                        section.title, section.points, section.markdown
                    );
                    history_artifact(
                        ui,
                        self.doc.key,
                        self.actions,
                        &format!("章节 {} · {}", index + 1, section.title),
                        &format!("legacy-section-{}.md", index + 1),
                        &text,
                    );
                    for (version, previous) in section.revision_history.iter().enumerate() {
                        history_artifact(
                            ui,
                            self.doc.key,
                            self.actions,
                            &format!("章节 {} 历史 {}", index + 1, version + 1),
                            &format!("legacy-section-{}-{}.md", index + 1, version + 1),
                            previous,
                        );
                    }
                }
                history_artifact(
                    ui,
                    self.doc.key,
                    self.actions,
                    "统稿成果",
                    "legacy-final.md",
                    &task.final_markdown,
                );
                for (index, previous) in task.final_history.iter().enumerate() {
                    history_artifact(
                        ui,
                        self.doc.key,
                        self.actions,
                        &format!("统稿历史 {}", index + 1),
                        &format!("legacy-final-{}.md", index + 1),
                        previous,
                    );
                }
            });
    }

    fn start_writing_legacy(&mut self, action: Action, ctx: &egui::Context) {
        if self.doc.busy || self.doc.ai_panel.running() || self.doc.read_only() {
            self.doc.writing.task.error = Some("请先完成其他任务，且仅在草稿中运行写作".into());
            return;
        }
        if !writing::supports(self.doc.draft.kind) {
            self.doc.writing.task.error = Some(format!(
                "{}不适合分阶段写作，请改用 AI 侧栏起草",
                self.doc.draft.kind.label()
            ));
            return;
        }
        let Some(id) = self.doc.manuscript_id else {
            self.actions.push(crate::app::DraftAction::SaveToLibrary);
            self.doc.writing.task.error = Some("正在为本篇稿件保存身份，请稍后继续".into());
            return;
        };
        // 入口在界面上每帧也会同步文种；这里再收敛一次，防止启动瞬间外部表单刚改过。
        self.doc.writing.task.sync_kind(self.doc.draft.kind);
        match self
            .doc
            .writing
            .start(id, self.config.clone(), action, ctx.clone())
        {
            Ok(()) => self.doc.busy = true,
            Err(error) => self.doc.writing.task.error = Some(format!("{error:#}")),
        }
    }
}

fn history_artifact(
    ui: &mut egui::Ui,
    key: crate::draft_page::DocKey,
    actions: &mut Vec<crate::app::DraftAction>,
    title: &str,
    name: &str,
    text: &str,
) {
    if text.trim().is_empty() {
        return;
    }
    egui::CollapsingHeader::new(title)
        .id_salt(name)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add(crate::theme::icon_text_button(
                        crate::theme::Icon::Copy,
                        "复制 Markdown",
                    ))
                    .clicked()
                {
                    ui.ctx().copy_text(text.to_string());
                }
                if ui
                    .add(crate::theme::icon_text_button(
                        crate::theme::Icon::FileDown,
                        "导出 Markdown…",
                    ))
                    .clicked()
                {
                    actions.push(crate::app::DraftAction::ExportWritingArtifact {
                        key,
                        name: name.to_string(),
                        text: text.to_string(),
                    });
                }
            });
            ui.label(text.chars().take(2_000).collect::<String>());
            if text.chars().count() > 2_000 {
                ui.weak("预览仅显示前2000字，复制或导出可取得全文。");
            }
        });
}
