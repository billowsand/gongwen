//! 任务助手的后台作业：材料整理与单任务填写都交给 Pi 智能体。
//!
//! 界面线程只做内存校验、组装请求与状态切换；模型运行时定位、材料快照、host 启动、
//! 交付 JSON 的确定性复核都在后台线程。进度与停止信号通过 [`TaskJobUi`] 与界面共享，
//! 结果仍走原来的 mpsc 通道交回，采纳与否由界面决定——这里不写数据库。
//!
//! 与旧的一次性调用相比，材料不再受单次请求窗口限制：整份原文按 Pi 的材料上限分块，
//! 模型用 `task_search` / `task_read` 核对现有任务，不再只看到最近 50 项。

use crate::task_assistant::extract::{Fill, MAX_SOURCE_BYTES, Proposal};
use anyhow::{Result, bail};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::TryRecvError;
use std::sync::{Arc, Mutex};

pub(super) struct Extraction {
    source_fingerprint: String,
    source_title: String,
    source_text: String,
    items: Vec<Proposal>,
    source_ref: String,
    /// 同标题同正文的材料之前识别过：没启动 Pi，`items` 为空，交给界面让人选查看还是重新识别。
    known: Option<crate::task_assistant::SourceRow>,
    /// 重新识别：结果替换这份已存材料的未处理建议，不另存一份。
    rerun: Option<String>,
}

enum Material {
    Text(String, String, String),
    Knowledge(i64),
    /// 按材料库里存的快照重新识别。
    Rerun(String),
}

pub(super) struct TaskFillOutput {
    draft_id: String,
    text: String,
    result: Result<Fill, String>,
}

/// 一轮后台作业的进度与停止信号。界面每帧读一次进度，停止只置标志。
pub(crate) struct TaskJobUi {
    progress: Arc<Mutex<String>>,
    cancel: Arc<AtomicBool>,
}

impl TaskJobUi {
    pub(super) fn start() -> (Self, Arc<Mutex<String>>, Arc<AtomicBool>) {
        let progress = Arc::new(Mutex::new(String::new()));
        let cancel = Arc::new(AtomicBool::new(false));
        let ui = Self {
            progress: Arc::clone(&progress),
            cancel: Arc::clone(&cancel),
        };
        (ui, progress, cancel)
    }

    /// 最近一条进度；还没收到任何事件时为空串。
    pub(super) fn line(&self) -> String {
        self.progress
            .lock()
            .map(|line| line.clone())
            .unwrap_or_default()
    }

    /// 请求停止：在途的工具与模型调用在阶段边界收手，迟到结果不采纳。
    pub(super) fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// 进度写入：后台线程只改这一格字符串，界面每帧读。
pub(super) fn progress_sink(progress: &Arc<Mutex<String>>) -> impl FnMut(String) + 'static {
    let slot = Arc::clone(progress);
    move |line: String| {
        if let Ok(mut current) = slot.lock() {
            *current = line;
        }
    }
}

/// 导入线程先限量，再克隆正文，避免超大批次在交给队列之前耗尽内存。
pub(super) fn can_add_material(items: &[(String, String, String)], text: &str) -> bool {
    text.len() <= MAX_SOURCE_BYTES
        && items.len() < 32
        && items
            .iter()
            .map(|(_, body, _)| body.len())
            .sum::<usize>()
            .saturating_add(text.len())
            <= 2 * MAX_SOURCE_BYTES
}

impl super::GongwenApp {
    pub(crate) fn start_task_fill(&mut self, request: crate::task_ui::FillRequest) {
        if self.lock_requested {
            return;
        }
        if self.task_fill_rx.is_some() {
            self.task_ui.fill_error = Some("上一次识别还没结束，请等待后重试。".into());
            return;
        }
        let setup = (|| -> Result<_> {
            if self.task_store.is_none() {
                bail!("任务数据库不可用");
            }
            Ok((
                Arc::new(self.config.clone()),
                crate::storage::manuscript_db_path()?,
            ))
        })();
        let (config, path) = match setup {
            Ok(value) => value,
            Err(error) => {
                self.task_ui.fill_error = Some(format!("无法开始填写：{error:#}"));
                return;
            }
        };
        let (ui, progress, cancel) = TaskJobUi::start();
        let (tx, rx) = std::sync::mpsc::channel();
        self.task_fill_rx = Some(rx);
        self.task_fill_job = Some(ui);
        self.task_ui.fill_busy = true;
        self.task_ui.fill_discard = false;
        self.task_ui.fill_error = None;
        self.task_ui.fill_progress = None;
        let text = request.text.clone();
        let current = request.current.clone();
        std::thread::spawn(move || {
            let result = crate::pi_agent::task_jobs::fill(
                config,
                path,
                text.clone(),
                current,
                cancel,
                progress_sink(&progress),
            )
            .map(|done| done.fill)
            .map_err(|error| format!("识别失败，可重试：{error}"));
            let _ = tx.send(TaskFillOutput {
                draft_id: request.draft_id,
                text,
                result,
            });
        });
    }

    /// 继续上次未完成的一次表单填写：沿用原工作区恢复，只合并进当前打开的草稿。
    pub(crate) fn resume_task_fill(&mut self) {
        use crate::pi_agent::job_spec::PiJobKind;
        if self.lock_requested {
            return;
        }
        if self.task_fill_rx.is_some() {
            self.task_ui.fill_error = Some("上一次识别还没结束，请等待后重试。".into());
            return;
        }
        let Some(draft) = self.task_ui.draft.as_ref() else {
            return;
        };
        let draft_id = draft.id.clone();
        let Some(record) = crate::pi_agent::job_spec::find_recoverable(PiJobKind::TaskFill) else {
            self.task_ui.fill_error = Some("没有找到可继续的填写作业，请重新识别。".into());
            return;
        };
        let setup = (|| -> Result<_> {
            if self.task_store.is_none() {
                bail!("任务数据库不可用");
            }
            Ok((
                Arc::new(self.config.clone()),
                crate::storage::manuscript_db_path()?,
            ))
        })();
        let (config, path) = match setup {
            Ok(value) => value,
            Err(error) => {
                self.task_ui.fill_error = Some(format!("无法继续填写：{error:#}"));
                return;
            }
        };
        let workspace_label = record.workspace;
        // 启动前先在本地核对这条可恢复填写属于哪张草稿（读恢复上下文并校验材料哈希，不启动模型），
        // 防止用户在草稿 A 中断后切到草稿 B 点「继续」，把 A 的提案填进 B。
        let (bound_id, text) = match crate::pi_agent::task_jobs::resume_job_source(&workspace_label)
        {
            Ok(value) => value,
            Err(error) => {
                self.task_ui.fill_error = Some(format!("无法恢复上次填写：{error}"));
                return;
            }
        };
        if bound_id != draft_id {
            self.task_ui.fill_error = Some(
                "这条未完成的填写属于另一项任务，请先打开对应任务的「从文字填写」表单再继续。"
                    .into(),
            );
            return;
        }
        let (ui, progress, cancel) = TaskJobUi::start();
        let (tx, rx) = std::sync::mpsc::channel();
        self.task_fill_rx = Some(rx);
        self.task_fill_job = Some(ui);
        self.task_ui.fill_busy = true;
        self.task_ui.fill_discard = false;
        self.task_ui.fill_error = None;
        self.task_ui.fill_progress = None;
        std::thread::spawn(move || {
            let result = crate::pi_agent::task_jobs::resume_fill(
                config,
                path,
                &workspace_label,
                cancel,
                progress_sink(&progress),
            )
            .map(|done| done.fill)
            .map_err(|error| format!("识别失败，可重试：{error}"));
            let _ = tx.send(TaskFillOutput {
                draft_id,
                text,
                result,
            });
        });
    }

    pub(crate) fn poll_task_fill(&mut self, ctx: &eframe::egui::Context) {
        if let Some(job) = &self.task_fill_job {
            if std::mem::take(&mut self.task_ui.request_stop_fill) || !self.task_ui.fill_busy {
                job.stop();
            } else {
                self.task_ui.fill_progress = Some(job.line());
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        let Some(rx) = self.task_fill_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(output) => {
                self.task_fill_rx = None;
                self.task_fill_job = None;
                self.task_ui.fill_progress = None;
                crate::task_ui::receive_fill(
                    &mut self.task_ui,
                    &output.draft_id,
                    &output.text,
                    output.result,
                    &self.config.vocabulary,
                );
                ctx.request_repaint();
            }
            Err(TryRecvError::Disconnected) => {
                self.task_fill_rx = None;
                self.task_fill_job = None;
                self.task_ui.fill_progress = None;
                if self.task_ui.fill_busy {
                    self.task_ui.fill_busy = false;
                    self.task_ui.fill_discard = false;
                    self.task_ui.fill_error = Some("识别线程意外退出，请重试。".into());
                }
                ctx.request_repaint();
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    pub(crate) fn enqueue_task_materials(&mut self, materials: Vec<(String, String, String)>) {
        let mut bytes: usize = self
            .task_auto_queue
            .iter()
            .map(|(_, text, _)| text.len())
            .sum();
        let mut skipped = 0;
        for material in materials {
            if material.1.len() > MAX_SOURCE_BYTES
                || self.task_auto_queue.len() >= 32
                || bytes.saturating_add(material.1.len()) > 2 * MAX_SOURCE_BYTES
            {
                skipped += 1;
                continue;
            }
            bytes += material.1.len();
            self.task_auto_queue.push_back(material);
        }
        if skipped > 0 {
            self.task_ui.extraction_error = Some(format!(
                "{skipped} 篇材料超过自动队列的大小或数量上限，仍保存在知识库，可分批手工整理。"
            ));
        }
    }

    pub(crate) fn poll_task_extraction(&mut self, ctx: &eframe::egui::Context) {
        if let Some(job) = &self.task_extraction_job {
            self.task_ui.extraction_progress = Some(job.line());
            if std::mem::take(&mut self.task_ui.request_stop_extraction) {
                job.stop();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        let Some(rx) = self.task_extraction_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.task_extraction_rx = None;
                self.task_extraction_job = None;
                self.task_ui.extraction_progress = None;
                self.task_ui.extraction_busy = false;
                if std::mem::take(&mut self.task_ui.discard_extraction) {
                    crate::task_ui::receive_extraction(
                        &mut self.task_ui,
                        crate::task_ui::ExtractionOutcome::Discarded,
                    );
                } else {
                    let outcome = result.and_then(|data| {
                        use crate::task_ui::ExtractionOutcome;
                        if let Some(source) = data.known {
                            // 识别过的材料不重复调用模型：选「重新识别」才启动新的作业。
                            return Ok(ExtractionOutcome::Known {
                                source,
                                text: data.source_text,
                            });
                        }
                        let store = self
                            .task_store
                            .as_mut()
                            .ok_or_else(|| anyhow::anyhow!("任务数据库不可用"))?;
                        let tasks = store.list(true)?;
                        if let Some(source_id) = data.rerun {
                            let result = store.rerun_extraction(&source_id, &data.items, &tasks)?;
                            return Ok(ExtractionOutcome::Rerun {
                                source_id,
                                title: data.source_title,
                                result,
                            });
                        }
                        let added = store.commit_extraction(
                            &data.source_title,
                            &data.source_text,
                            &data.source_fingerprint,
                            &data.source_ref,
                            &data.items,
                            &tasks,
                        )?;
                        let source_id = store
                            .source_by_fingerprint(&data.source_fingerprint)?
                            .map(|row| row.id)
                            .unwrap_or_default();
                        Ok(ExtractionOutcome::Saved {
                            source_id,
                            title: data.source_title,
                            text: data.source_text,
                            added,
                        })
                    });
                    match outcome {
                        Ok(outcome) => {
                            crate::task_ui::receive_extraction(&mut self.task_ui, outcome)
                        }
                        Err(e) => {
                            self.task_ui.extraction_error =
                                Some(format!("材料整理失败，可重试：{e:#}"))
                        }
                    }
                }
                ctx.request_repaint();
            }
            Err(TryRecvError::Disconnected) => {
                self.task_extraction_rx = None;
                self.task_extraction_job = None;
                self.task_ui.extraction_progress = None;
                self.task_ui.extraction_busy = false;
                self.task_ui.discard_extraction = false;
                self.task_ui.extraction_error = Some("识别线程意外退出，可重试。".into());
                ctx.request_repaint();
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    pub(crate) fn start_task_extraction(
        &mut self,
        title: String,
        source: String,
        source_ref: String,
    ) {
        self.start_task_material(Material::Text(title, source, source_ref));
    }

    pub(crate) fn start_task_knowledge_extraction(&mut self, id: i64) {
        self.start_task_material(Material::Knowledge(id));
    }

    pub(crate) fn start_task_rerun(&mut self, source_id: String) {
        self.start_task_material(Material::Rerun(source_id));
    }

    fn start_task_material(&mut self, material: Material) {
        if self.lock_requested {
            return;
        }
        if self.task_extraction_rx.is_some() {
            self.task_ui.extraction_error = Some("已有材料正在识别，请等待结束后再整理。".into());
            return;
        }
        let setup = (|| -> Result<_> {
            if self.task_store.is_none() {
                bail!("任务数据库不可用");
            }
            Ok((
                Arc::new(self.config.clone()),
                crate::storage::manuscript_db_path()?,
            ))
        })();
        let (config, path) = match setup {
            Ok(value) => value,
            Err(error) => {
                self.task_ui.extraction_error =
                    Some(format!("无法开始识别，请检查任务库：{error:#}"));
                return;
            }
        };
        let (ui, progress, cancel) = TaskJobUi::start();
        let (tx, rx) = std::sync::mpsc::channel();
        self.task_extraction_rx = Some(rx);
        self.task_extraction_job = Some(ui);
        self.task_ui.extraction_busy = true;
        self.task_ui.discard_extraction = false;
        self.task_ui.extraction_error = None;
        self.task_ui.extraction_progress = None;
        std::thread::spawn(move || {
            let result = (|| -> Result<Extraction> {
                let mut rerun = None;
                let (title, source, source_ref) = match material {
                    Material::Text(title, text, source_ref) => (title, text, source_ref),
                    Material::Rerun(id) => {
                        let (title, text) = crate::task_assistant::Store::open(&path)?
                            .source(&id)
                            .map_err(|_| anyhow::anyhow!("这份材料已不存在"))?;
                        rerun = Some(id);
                        (title, text, String::new())
                    }
                    Material::Knowledge(id) => {
                        let mut store = crate::knowledge::KnowledgeStore::open(&path)?;
                        let (title, text) = store
                            .get_doc_content(id)?
                            .ok_or_else(|| anyhow::anyhow!("所选资料已不存在"))?;
                        (title, text, format!("knowledge:{id}"))
                    }
                };
                if title.trim().is_empty() || title.chars().count() > 200 {
                    bail!("材料标题不能为空且最多 200 字");
                }
                if source.trim().is_empty() || source.len() > MAX_SOURCE_BYTES {
                    bail!(
                        "材料须非空且不超过 {} MiB，请拆分后再整理；系统不会截断原文",
                        MAX_SOURCE_BYTES / (1024 * 1024)
                    );
                }
                let fingerprint = source_fingerprint(&title, &source);
                let known = if rerun.is_some() {
                    None
                } else {
                    crate::task_assistant::Store::open(&path)?
                        .source_by_fingerprint(&fingerprint)?
                };
                let items = if known.is_some() {
                    Vec::new()
                } else {
                    let done = crate::pi_agent::task_jobs::extract_with_origin(
                        Arc::clone(&config),
                        path.clone(),
                        crate::pi_agent::task_jobs::ExtractOrigin {
                            title: title.clone(),
                            source: source.clone(),
                            source_ref: source_ref.clone(),
                            rerun: rerun.clone(),
                        },
                        cancel,
                        progress_sink(&progress),
                    )
                    .map_err(|error| anyhow::anyhow!(error))?;
                    done.proposals
                };
                Ok(Extraction {
                    source_fingerprint: fingerprint,
                    source_title: title,
                    source_text: source,
                    items,
                    source_ref,
                    known,
                    rerun,
                })
            })()
            .map_err(|error| anyhow::anyhow!("{error:#}"));
            let _ = tx.send(result);
        });
    }
}

impl super::GongwenApp {
    /// 继续上次未完成的材料整理：fresh 与 resume 最终都按 `rerun` 分流到 `rerun_extraction` 或
    /// `commit_extraction`（并保留 `source_ref`），不再一律退化成 `commit_extraction`。
    pub(crate) fn resume_task_extraction(&mut self) {
        use crate::pi_agent::job_spec::PiJobKind;
        if self.lock_requested {
            return;
        }
        if self.task_extraction_rx.is_some() {
            self.task_ui.extraction_error = Some("已有材料正在识别，请等待结束后再整理。".into());
            return;
        }
        let Some(record) = crate::pi_agent::job_spec::find_recoverable(PiJobKind::TaskExtract)
        else {
            self.task_ui.extraction_error = Some("没有找到可继续的整理作业，请重新发起。".into());
            return;
        };
        let setup = (|| -> Result<_> {
            if self.task_store.is_none() {
                bail!("任务数据库不可用");
            }
            Ok((
                Arc::new(self.config.clone()),
                crate::storage::manuscript_db_path()?,
            ))
        })();
        let (config, path) = match setup {
            Ok(value) => value,
            Err(error) => {
                self.task_ui.extraction_error =
                    Some(format!("无法继续识别，请检查任务库：{error:#}"));
                return;
            }
        };
        let workspace_label = record.workspace;
        // 启动模型前先在本地读回完整上下文并核对 `rerun` 目标仍在本库且与本轮材料一致，
        // 避免材料已删或跨槽位串号时白跑一轮、或把结果写进别份材料。
        let origin = match crate::pi_agent::task_jobs::resume_extract_context(&workspace_label) {
            Ok(origin) => origin,
            Err(error) => {
                self.task_ui.extraction_error = Some(format!("无法恢复上次整理：{error}"));
                return;
            }
        };
        if let Err(error) = validate_extract_resume_origin(&path, &origin) {
            self.task_ui.extraction_error = Some(format!("无法继续识别：{error:#}"));
            return;
        }
        let (ui, progress, cancel) = TaskJobUi::start();
        let (tx, rx) = std::sync::mpsc::channel();
        self.task_extraction_rx = Some(rx);
        self.task_extraction_job = Some(ui);
        self.task_ui.extraction_busy = true;
        self.task_ui.discard_extraction = false;
        self.task_ui.extraction_error = None;
        self.task_ui.extraction_progress = None;
        std::thread::spawn(move || {
            let result = (|| -> Result<Extraction> {
                let done = crate::pi_agent::task_jobs::resume_extract(
                    config,
                    path,
                    &workspace_label,
                    cancel,
                    progress_sink(&progress),
                )
                .map_err(|error| anyhow::anyhow!(error))?;
                Ok(extraction_from_resume_origin(origin, done.proposals))
            })()
            .map_err(|error| anyhow::anyhow!("{error:#}"));
            let _ = tx.send(result);
        });
    }
}

/// 校验材料整理恢复上下文与当前任务库的绑定：`rerun` 指向的材料必须仍存在，且标题与正文
/// 与本轮材料哈希快照对应的原文一致（防跨库/跨槽位把 A 的重识别结果写进 B）。`source_ref` 原样保留。
fn validate_extract_resume_origin(
    store_path: &std::path::Path,
    origin: &crate::pi_agent::task_jobs::ExtractOrigin,
) -> Result<()> {
    if let Some(source_id) = origin.rerun.as_deref() {
        let (row_title, row_text) = crate::task_assistant::Store::open(store_path)?
            .source(source_id)
            .map_err(|_| {
                anyhow::anyhow!(
                    "原「重新识别」的材料已不存在，不能继续本次重新识别；请重新发起整理"
                )
            })?;
        if row_title != origin.title || row_text != origin.source {
            bail!("「重新识别」的目标材料与本轮材料不一致，不能串到别的材料上；请重新发起识别");
        }
    }
    Ok(())
}

/// 由恢复上下文组装 `Extraction`：字段与 fresh `start_task_material` 的产物逐项对应，
/// 供 `poll_task_extraction` 按同一个 `rerun` 分支调用 `rerun_extraction` / `commit_extraction`。
fn extraction_from_resume_origin(
    origin: crate::pi_agent::task_jobs::ExtractOrigin,
    items: Vec<Proposal>,
) -> Extraction {
    Extraction {
        source_fingerprint: source_fingerprint(&origin.title, &origin.source),
        source_title: origin.title,
        source_text: origin.source,
        items,
        source_ref: origin.source_ref,
        known: None,
        rerun: origin.rerun,
    }
}

/// fresh 与 resume 共用的材料指纹（`title\0source` 的 SHA-256，十六进制）。
fn source_fingerprint(title: &str, source: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("{title}\0{source}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_assistant_lock_cancels_both_jobs_and_clears_the_queue() {
        let mut app = super::super::management_samples::fixture();
        app.vault_locked = true;
        let (fill, _, fill_cancel) = TaskJobUi::start();
        let (extraction, _, extraction_cancel) = TaskJobUi::start();
        app.task_fill_job = Some(fill);
        app.task_extraction_job = Some(extraction);
        app.enqueue_task_materials(vec![("标题".into(), "正文".into(), String::new())]);

        app.request_lock();

        assert!(fill_cancel.load(Ordering::Relaxed));
        assert!(extraction_cancel.load(Ordering::Relaxed));
        assert!(app.task_ui.fill_discard && app.task_ui.discard_extraction);
        assert!(app.task_auto_queue.is_empty());
    }

    #[test]
    fn task_assistant_import_queue_limits_before_cloning_materials() {
        assert!(!can_add_material(&[], &"x".repeat(MAX_SOURCE_BYTES + 1)));
        let many = vec![(String::new(), String::new(), String::new()); 32];
        assert!(!can_add_material(&many, "正文"));
        let full = vec![(String::new(), "x".repeat(MAX_SOURCE_BYTES), String::new()); 2];
        assert!(!can_add_material(&full, "正文"));
        assert!(can_add_material(&[], "正文"));
    }

    fn resume_proposals(name: &str, evidence: &str) -> Vec<Proposal> {
        serde_json::from_value(serde_json::json!([
            { "kind": "new_task", "name": name, "evidence": evidence }
        ]))
        .unwrap()
    }

    #[test]
    fn resume_extraction_keeps_rerun_branch_and_source_ref_with_binding_checks() {
        use crate::pi_agent::task_jobs::ExtractOrigin;
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("tasks.sqlite");
        let mut store = crate::task_assistant::Store::open(&db).unwrap();
        let title = "季度台账核对";
        let source = "办公室负责台账核对工作，12月31日前完成。";
        let fingerprint = source_fingerprint(title, source);
        let tasks = store.list(true).unwrap();
        store
            .commit_extraction(
                title,
                source,
                &fingerprint,
                "knowledge:5",
                &resume_proposals("初次识别事项", "办公室负责台账核对工作"),
                &tasks,
            )
            .unwrap();
        let row = store.source_by_fingerprint(&fingerprint).unwrap().unwrap();

        // 1) 「重新识别」恢复：rerun 回填 -> 走 rerun_extraction 替换未处理建议；
        //    对照证明同一份结果若误入 commit_extraction 会因指纹已存在返回 0 而静默丢弃。
        let rerun_origin = ExtractOrigin {
            title: title.to_string(),
            source: source.to_string(),
            source_ref: String::new(),
            rerun: Some(row.id.clone()),
        };
        validate_extract_resume_origin(&db, &rerun_origin).unwrap();
        let rerun_items = resume_proposals("重新识别事项", "12月31日前完成");
        let rerun_data = extraction_from_resume_origin(rerun_origin, rerun_items.clone());
        assert_eq!(rerun_data.rerun.as_deref(), Some(row.id.as_str()));
        assert_eq!(
            store
                .commit_extraction(
                    &rerun_data.source_title,
                    &rerun_data.source_text,
                    &rerun_data.source_fingerprint,
                    &rerun_data.source_ref,
                    &rerun_data.items,
                    &tasks,
                )
                .unwrap(),
            0,
            "旧行为（commit_extraction）确实会丢掉重识别结果"
        );
        let rerun_result = store
            .rerun_extraction(
                rerun_data.rerun.as_deref().unwrap(),
                &rerun_data.items,
                &tasks,
            )
            .unwrap();
        assert_eq!(rerun_result.replaced, 1);
        assert_eq!(rerun_result.added, 1);
        assert_eq!(
            store.sources().unwrap().len(),
            1,
            "rerun 替换原条目而不另存材料"
        );

        // 2) 知识库来源 fresh 整理恢复：rerun=None -> commit_extraction 分支且 source_ref 保留。
        let kb_origin = ExtractOrigin {
            title: "制度材料".to_string(),
            source: "知识库里的另一份制度材料，需要建立目录。".to_string(),
            source_ref: "knowledge:42".to_string(),
            rerun: None,
        };
        validate_extract_resume_origin(&db, &kb_origin).unwrap();
        let kb_data = extraction_from_resume_origin(
            kb_origin,
            resume_proposals("建立制度目录", "需要建立目录"),
        );
        assert!(kb_data.rerun.is_none());
        assert_eq!(kb_data.source_ref, "knowledge:42");
        let added = store
            .commit_extraction(
                &kb_data.source_title,
                &kb_data.source_text,
                &kb_data.source_fingerprint,
                &kb_data.source_ref,
                &kb_data.items,
                &tasks,
            )
            .unwrap();
        assert_eq!(added, 1);
        let kb_row = store
            .source_by_fingerprint(&kb_data.source_fingerprint)
            .unwrap()
            .unwrap();
        assert_eq!(
            kb_row.source_ref, "knowledge:42",
            "恢复后 source_ref 不能丢成空串"
        );

        // 3) rerun 指向不存在的材料（已删除或跨槽库无此行）：前置拒绝。
        assert!(
            validate_extract_resume_origin(
                &db,
                &ExtractOrigin {
                    title: title.to_string(),
                    source: source.to_string(),
                    source_ref: String::new(),
                    rerun: Some("missing-source-id".to_string()),
                },
            )
            .is_err()
        );
        // rerun 指向存在的材料，但上下文原文与该材料不一致（防串材料/跨库 id 巧合）：拒绝。
        assert!(
            validate_extract_resume_origin(
                &db,
                &ExtractOrigin {
                    title: "别的标题".to_string(),
                    source: "另一份完全不相干的材料正文。".to_string(),
                    source_ref: String::new(),
                    rerun: Some(row.id.clone()),
                },
            )
            .is_err()
        );
    }
}
