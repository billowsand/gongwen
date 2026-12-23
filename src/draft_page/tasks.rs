//! 后台任务与导入导出：生成/优化/导出/文件导入。
//!
//! 由 src/draft_page.rs 拆分而来：本文件是模块 `draft_page::tasks`，与其它子模块共享
//! `draft_page` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::{DocJob, DraftAction, WorkerResult, export_and_compile, reveal_in_os};
use crate::doc_import;
use crate::draft_page::{DocKey, DraftPage, ExportKind, FileAction};
use crate::export;
use crate::models::{DraftInput, ExportSelection, ManuscriptStatus, ReviewNote};
#[cfg(feature = "ai-workbench")]
use crate::revise_model;
use crate::validator;
#[cfg(feature = "ai-workbench")]
use crate::{models::GeneratedDraft, prompt};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::thread;

/// 模型原文 → 可落入正文的 Markdown：剥思考与围栏、按文种规整、补齐版式要素。
/// 所有 AI 产物（单次起草、润色、研究式起草）都走这一条，不另起一套。
#[cfg(feature = "ai-workbench")]
pub(crate) fn prepare_model_markdown(input: &DraftInput, raw: &str) -> String {
    let cleaned = prompt::sanitize_model_markdown(raw);
    let cleaned = crate::ai_services::citations::delivery_markdown(
        &cleaned,
        &input.research.bibliography_content,
    );
    let normalized = prompt::normalize_generated_markdown(input, &cleaned);
    export::finalize_markdown(input, &normalized)
}

/// 定稿后的确定性复查：要素校验与研究报告的锚点、引用检查。
#[cfg(feature = "ai-workbench")]
pub(crate) fn review_notes(
    input: &DraftInput,
    config: &crate::models::AppConfig,
    markdown: &str,
) -> Vec<ReviewNote> {
    validator::validate(input, markdown, &config.vocabulary, &config.security_rules)
        .into_iter()
        .map(ReviewNote::from)
        .chain(validator::research_anchor_notes(input, markdown))
        .chain(validator::research_citation_notes(input, markdown))
        .collect()
}

/// 不导出的 AI 产物收尾：定稿、复查、版式粗估，撞了输出上限再记一条。
/// 结果只进提案，由用户接受后才落入正文。
#[cfg(feature = "ai-workbench")]
pub(crate) fn reviewed_draft(
    input: &DraftInput,
    config: &crate::models::AppConfig,
    raw: &str,
    truncated: bool,
) -> GeneratedDraft {
    let markdown = prepare_model_markdown(input, raw);
    let title = export::document_title(input, &markdown);
    let mut warnings = review_notes(input, config, &markdown);
    warnings.extend(validator::estimate_layout_notes(&markdown));
    if truncated {
        warnings.push(ReviewNote::from(format!(
            "{}可在设置里调大「最大输出」后重新生成。",
            crate::ai_panel::TRUNCATED_NOTE
        )));
    }
    GeneratedDraft {
        markdown,
        title,
        warnings,
        proof_warnings: Vec::new(),
        proof_measured: false,
        files: Vec::new(),
    }
}

/// 把设置页的全局附加项并入本次导出选择：词库 Excel 不随打印或 Markdown 源码包附带，
/// 追溯码只跟随非打印导出（由导出器决定哪些格式实际使用）。
pub(crate) fn apply_global_export_addons(
    selection: &mut ExportSelection,
    configured: &ExportSelection,
    print: bool,
) {
    selection.print_trace = configured.print_trace.clone();
    selection.referenced_vocabulary =
        !print && !selection.markdown && configured.referenced_vocabulary;
}

/// 生成的是调用时传入的正文与要素快照；旧成品不参与另存。
fn render_export_to(
    input: &DraftInput,
    markdown: &str,
    config: &crate::models::AppConfig,
    kind: ExportKind,
    target: &Path,
    guard: &export::protection::DocumentGuard,
) -> anyhow::Result<crate::app::widgets::ExportOutcome> {
    let memory_root = Path::new("memory-export");
    let mut selection = kind.selection(true, config.export.receipt);
    selection.print_trace = config.export.print_trace.clone();
    selection.referenced_vocabulary = !selection.markdown && config.export.referenced_vocabulary;
    let (result, mut files) = mdx::memory_files::capture_outputs(|| {
        export_and_compile(
            memory_root,
            input,
            markdown,
            &selection,
            &config.vocabulary,
            &config.fonts,
            &config.numbering,
            &config.transmit_defaults,
            None,
            |_| {},
        )
    });
    let mut outcome = result?;
    if let Some(error) = &outcome.compile_error {
        anyhow::bail!("{error}");
    }
    let source = kind
        .find_in(&outcome.files)
        .ok_or_else(|| anyhow::anyhow!("未生成导出文件"))?;
    let bytes = files
        .remove(source)
        .ok_or_else(|| anyhow::anyhow!("内存中未生成所选格式"))?;
    // 加密时写哪个文件由逻辑名的扩展名决定（见 `protection::encode`），而保存框
    // 里填的是最终的加密文件名：Typst 包是 `.7z`、OFD 是 `.ofd.7z`。先折回明文的
    // `.zip` / `.ofd`，加密后的落盘路径才与用户选的一致。
    let logical_target = match kind {
        ExportKind::Typst => target.with_extension("zip"),
        ExportKind::Ofd if guard.encrypts() => ofd_plaintext_target(target),
        _ => target.to_path_buf(),
    };
    // 另存与直接导出遵循同一套附加项规则：勾选词库就写同名词库 Excel；公函 PDF/Word
    // 勾选随行单据时把签收单、传发任务单写到所选位置同目录。所有文件放进同一批
    // guard.persist：涉密时随行单据同样加密，绝不出现正文密文而单据明文混落一盘。
    let mut to_write = std::collections::HashMap::new();
    to_write.insert(logical_target.clone(), bytes);
    let dir = logical_target.parent().unwrap_or_else(|| Path::new(""));
    for (path, extra_bytes) in files {
        let is_workbook = selection.referenced_vocabulary
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"));
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let is_receipt =
            selection.receipt && (name.contains("_签收记录单.") || name.starts_with("传发任务单-"));
        let target_path = if is_workbook {
            let stem = logical_target
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("公文");
            dir.join(format!("{stem}{}", export::vocabulary::FILE_SUFFIX))
        } else if is_receipt {
            let Some(file_name) = path.file_name() else {
                continue;
            };
            dir.join(file_name)
        } else {
            continue;
        };
        // 主成品与附加项共用同一批 persist：绝不能用 HashMap 同键覆盖主成品或另一附加项。
        anyhow::ensure!(
            target_path != logical_target && !to_write.contains_key(&target_path),
            "导出附加项文件名与主成品或其它输出重名（{}）：请更换主成品文件名或关闭对应附加项",
            target_path.display()
        );
        to_write.insert(target_path, extra_bytes);
    }
    let mut paths = guard.persist(to_write)?;
    let document = paths
        .remove(&logical_target)
        .ok_or_else(|| anyhow::anyhow!("成品路径缺失"))?;
    let mut written = vec![document];
    let mut extras: Vec<PathBuf> = paths.into_values().collect();
    extras.sort();
    written.extend(extras);
    outcome.files = written;
    Ok(outcome)
}

/// 加密工作区另存 OFD 时，保存框里的名字已经是最终的 `.ofd.7z`；加密按扩展名
/// 决定做法，所以先去掉 `.7z` 还原成明文的 `.ofd` 逻辑名。名字没带 `.ofd` 的
/// 补上后缀，免得加密后落在一个陌生扩展名的文件上。
fn ofd_plaintext_target(target: &Path) -> PathBuf {
    let stripped = target
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".7z"))
        .map_or_else(|| target.to_path_buf(), |stem| target.with_file_name(stem));
    if stripped
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ofd"))
    {
        stripped
    } else {
        stripped.with_extension("ofd")
    }
}

impl DraftPage<'_> {
    /// 归档成品只用归档快照，活稿可按永久身份补齐。
    fn live_vocabulary_for_export(&self) -> &[crate::models::VocabularyEntry] {
        if self.doc.record_status == ManuscriptStatus::Archived {
            &[]
        } else {
            &self.config.vocabulary
        }
    }

    /// 发起一次后台任务：记在本篇名下并推进序号，结果只认这一对标识。
    pub(crate) fn begin_job(&mut self) -> (DocKey, u64) {
        self.doc.busy = true;
        self.doc.in_flight += 1;
        self.doc.job_seq += 1;
        (self.doc.key, self.doc.job_seq)
    }

    /// 「打印…」：更新一份 PDF，导完由外壳打开并弹打印对话框。
    /// 走的就是 [`Self::start_export_with`]，不另写一条导出路径。
    pub(crate) fn start_export_for_print(&mut self) {
        self.request_export(
            ExportKind::Pdf.selection(self.config.export.overwrite, self.config.export.receipt),
            None,
            true,
        );
    }

    /// 「输出」分区的成品命令：只导这一种，导完由外壳打开
    /// （PDF 在应用内、Word 用系统程序、Typst 包在文件管理器里定位）。
    pub(crate) fn start_export_and_open(&mut self, kind: ExportKind) {
        self.request_export(
            kind.selection(self.config.export.overwrite, self.config.export.receipt),
            Some(kind),
            false,
        );
    }

    /// 按给定格式导出。「输出」分区里的「仅 Word」等入口用它临时只出一种格式，
    /// 不动设置页里勾好的常用格式。
    pub(crate) fn start_export_with(&mut self, selection: ExportSelection) {
        self.request_export(selection, None, false);
    }

    fn request_export(
        &mut self,
        mut selection: ExportSelection,
        open: Option<ExportKind>,
        print: bool,
    ) {
        apply_global_export_addons(&mut selection, &self.config.export, print);
        if self.doc.busy || self.doc.generated_markdown.trim().is_empty() || !selection.any() {
            // 沿用原入口的错误提示，不为不会启动的任务弹风险框。
            self.start_confirmed_export(
                selection,
                open,
                print,
                false,
                export::protection::ExportCredential::default(),
            );
            return;
        }
        if print {
            self.start_confirmed_export(
                selection,
                None,
                true,
                false,
                export::protection::ExportCredential::default(),
            );
            return;
        }
        if crate::vault::key_handle().is_some() {
            self.actions.push(DraftAction::ChooseDraftDelivery {
                key: self.doc.key,
                selection,
                open,
                copy: None,
            });
            return;
        }
        {
            let key = self.doc.key;
            let mut formats = Vec::new();
            if selection.pdf {
                formats.push("PDF");
            }
            if selection.docx {
                formats.push("Word");
            }
            if selection.wps {
                formats.push("WPS 兼容文件");
            }
            if selection.ofd {
                formats.push("OFD");
            }
            if selection.markdown {
                formats.push("Markdown 源码包");
            }
            if selection.typst {
                formats.push("Typst 源码包");
            }
            if selection.receipt {
                formats.push("随行单据");
            }
            if selection.referenced_vocabulary {
                formats.push("引用词库 Excel");
            }
            let operation = format!(
                "导出当前稿件\n格式：{}\n输出目录：{}",
                formats.join("、"),
                self.config.output_dir,
            );
            let warning = super::super::app::output_guard::DOCUMENT_WARNING;
            self.actions.push(DraftAction::ConfirmPlaintextOutput {
                operation,
                warning,
                marking: None,
                action: Box::new(move |app| {
                    if let Some(index) = app.doc_index_of_key(key) {
                        let credential = app.export_credential();
                        app.draft_page_at(index)
                            .start_confirmed_export(selection, open, print, false, credential);
                    }
                }),
            });
        }
    }

    /// 仅由统一确认回调或未启用加密的入口调用，不持久化任何“已确认”状态。
    pub(crate) fn start_confirmed_export(
        &mut self,
        selection: ExportSelection,
        open: Option<ExportKind>,
        print: bool,
        external_open_confirmed: bool,
        credential: export::protection::ExportCredential,
    ) {
        if self.doc.busy {
            return;
        }
        if self.doc.generated_markdown.trim().is_empty() {
            *self.status = "还没有可导出的内容：请先生成草稿，或直接在右侧粘贴稿件。".into();
            return;
        }
        if crate::storage::writes_blocked() {
            *self.status = "工作区正在锁定，已取消导出。".into();
            return;
        }
        if !selection.any() {
            *self.status = "这一次没有要导出的格式。".into();
            return;
        }
        // 这里没有校验闸门，是想清楚了的：缺主送单位、名称不规范这类问题决定的是
        // 这份稿子能不能签发，不决定 PDF 能不能排出来——而看版式、请人过目，靠的
        // 恰恰就是这份 PDF。真正做不出成品的只有「正文为空」，上面那一条已经拦下了。
        // 要素问题照样要让人看见，所以弹开审校抽屉；具体条目由导出结束后的
        // revalidate 统一算，不必在这里先塞一份进去。
        if !validator::mustfix_issues(
            &self.doc.draft,
            &self.doc.generated_markdown,
            &self.config.vocabulary,
            &self.config.security_rules,
        )
        .is_empty()
        {
            self.doc.result_drawer_open = true;
        }
        // 成文日期只在导出这一刻查。编辑期间日期本来就该是旧的，那时候弹提示
        // 纯属打扰；而稿子做好放了几天才签发、日期还停在上周，是真出过的事。
        if let Some(message) = crate::proofread_rules::check_doc_date(
            &self.doc.draft,
            crate::time_util::Local::now().date_naive(),
        ) {
            self.doc.warnings.push(ReviewNote::from(message));
            self.doc.result_drawer_open = true;
        }

        // 按稿件实际生效的密级决定加密还是明文（研究报告看 research.security）：
        // 秘密/机密/绝密必须用导出密码，「内部」、公开与未标密直接明文。打印只在
        // 内存里排版，不走这里。
        let guard = if print {
            None
        } else {
            match export::protection::DocumentGuard::for_marking_with(
                self.doc.draft.security_marking().0,
                &credential,
            ) {
                Ok(guard) => Some(guard),
                Err(error) => {
                    *self.status = format!("无法导出：{error:#}");
                    return;
                }
            }
        };
        let (key, seq) = self.begin_job();
        *self.status = "正在导出当前审校稿…".into();
        self.doc.open_after_export = open;
        self.doc.open_after_export_external_confirmed = open.is_some() && external_open_confirmed;
        if print {
            *self.status = "正在内存中排版 PDF，排好后打开打印对话框…".into();
        } else if let Some(kind) = open {
            *self.status = format!("正在导出 {}，导完自动打开…", kind.label());
        }
        self.doc.output_files.clear();
        self.doc.export_error = None;
        let input = self.doc.draft.clone();
        let output_dir = PathBuf::from(&self.config.output_dir);
        let markdown = self.doc.generated_markdown.clone();
        let vocabulary = self.live_vocabulary_for_export().to_vec();
        let fonts = self.config.fonts.clone();
        let numbering = self.config.numbering;
        // 设置页「加密传输单」里的默认填写内容：传发任务单上照填。
        let transmit_defaults = self.config.transmit_defaults.clone();
        let tx = self.sender.clone();
        thread::spawn(move || {
            if print {
                let (result, mut files) = mdx::memory_files::capture_outputs(|| {
                    export_and_compile(
                        Path::new("memory-print"),
                        &input,
                        &markdown,
                        &selection,
                        &vocabulary,
                        &fonts,
                        &numbering,
                        &transmit_defaults,
                        None,
                        |_| {},
                    )
                });
                let result = result
                    .and_then(|outcome| {
                        if let Some(error) = outcome.compile_error {
                            anyhow::bail!("{error}");
                        }
                        let path = ExportKind::Pdf
                            .find_in(&outcome.files)
                            .ok_or_else(|| anyhow::anyhow!("未生成打印 PDF"))?;
                        files
                            .remove(path)
                            .ok_or_else(|| anyhow::anyhow!("内存打印 PDF 不存在"))
                    })
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(WorkerResult::Doc {
                    key,
                    seq,
                    job: DocJob::MemoryPrintPdf(result),
                });
                return;
            }
            let render = || {
                export_and_compile(
                    &output_dir,
                    &input,
                    &markdown,
                    &selection,
                    &vocabulary,
                    &fonts,
                    &numbering,
                    &transmit_defaults,
                    None,
                    |message| {
                        let _ = tx.send(WorkerResult::Doc {
                            key,
                            seq,
                            job: DocJob::ExportProgress(message.into()),
                        });
                    },
                )
            };
            let result = if let Some(guard) = guard.filter(|guard| guard.captures()) {
                let (result, files) = mdx::memory_files::capture_outputs(render);
                result.and_then(|mut outcome| {
                    let paths = guard.persist(files)?;
                    for path in &mut outcome.files {
                        *path = paths
                            .get(path)
                            .cloned()
                            .ok_or_else(|| anyhow::anyhow!("加密输出缺失：{}", path.display()))?;
                    }
                    for path in paths.into_values() {
                        if !outcome.files.contains(&path) {
                            outcome.files.push(path);
                        }
                    }
                    Ok(outcome)
                })
            } else {
                render()
            }
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(WorkerResult::Doc {
                key,
                seq,
                job: DocJob::Exported(result),
            });
        });
    }

    pub(crate) fn start_media_export(
        &mut self,
        mut selection: ExportSelection,
        medium: crate::app::media_export::Medium,
        workspace: crate::vault::KeyHandle,
        wake: egui::Context,
    ) {
        if self.doc.busy || self.doc.generated_markdown.trim().is_empty() || !selection.any() {
            *self.status = "当前稿件没有可刻录的内容。".into();
            return;
        }
        selection.overwrite = true;
        let (key, seq) = self.begin_job();
        let input = self.doc.draft.clone();
        let markdown = self.doc.generated_markdown.clone();
        let mut config = self.config.clone();
        if self.doc.record_status == ManuscriptStatus::Archived {
            config.vocabulary.clear();
        }
        let tx = self.sender.clone();
        *self.status = "正在内存中生成刻录文件…".into();
        thread::spawn(move || {
            let result = (|| {
                use anyhow::{Context as _, ensure};
                crate::app::media_export::require_workspace(&workspace)?;
                let (result, captured) = mdx::memory_files::capture_outputs(|| {
                    export_and_compile(
                        Path::new("media-export"),
                        &input,
                        &markdown,
                        &selection,
                        &config.vocabulary,
                        &config.fonts,
                        &config.numbering,
                        &config.transmit_defaults,
                        None,
                        |_| {},
                    )
                });
                let outcome = result?;
                if let Some(error) = outcome.compile_error {
                    anyhow::bail!("生成 PDF 失败：{error}");
                }
                ensure!(!captured.is_empty(), "未生成任何刻录文件");
                let mut files = std::collections::BTreeMap::new();
                for (path, data) in captured {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .context("刻录文件名无效")?;
                    ensure!(
                        files.insert(name.to_owned(), data).is_none(),
                        "刻录文件同名：{name}"
                    );
                }
                let _ = tx.send(WorkerResult::Doc {
                    key,
                    seq,
                    job: DocJob::ExportProgress("正在读取光盘并刻录校验…".into()),
                });
                wake.request_repaint();
                let report = medium.burn_files(&workspace, files)?;
                Ok::<_, anyhow::Error>(report)
            })()
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(WorkerResult::Doc {
                key,
                seq,
                job: DocJob::MediaExported(result),
            });
            wake.request_repaint();
        });
    }

    /// 发起一轮小模型逐句文字复核。
    ///
    /// 与起草、优化的根本区别：它**不产出正文**，只产出待确认的建议。所以既不
    /// 需要事实闸门那一套（没有整篇改写可言），也不会触发自动导出——复核结果
    /// 在用户逐条点过之前，正文一个字都没变。
    #[cfg(feature = "ai-workbench")]
    pub(crate) fn start_model_review(&mut self) {
        if self.doc.busy {
            return;
        }
        if !self.doc.can_edit_body() {
            *self.status = "只读稿件不需要文字复核；如需复核请先退回草稿。".into();
            return;
        }
        if !self.config.revise_model.enabled {
            *self.status =
                "文字复核未启用：请先在「AI 管理 → 模型服务」配置复核用的小模型。".into();
            return;
        }
        let markdown = self.doc.generated_markdown.clone();
        if markdown.trim().is_empty() {
            *self.status = "还没有可复核的正文。".into();
            return;
        }
        let cfg = self.config.revise_model.clone();
        let tasks = cfg.enabled_tasks();
        if tasks.is_empty() {
            *self.status = "没有启用任何检查器：请在「AI 管理 → 文字复核」中至少开启一项。".into();
            return;
        }
        let sentences = revise_model::segment_sentences(&markdown, cfg.max_sentence_chars);
        if sentences.is_empty() {
            *self.status = "正文里没有可逐句复核的句子（标题、表格和过短的句子不送检）。".into();
            return;
        }

        let (key, seq) = self.begin_job();
        // 调用次数是句数乘检查器数，说清楚才不会让人以为卡住了。
        *self.status = format!(
            "正在逐句复核：{} 句 × {} 个检查器…",
            sentences.len().min(cfg.max_sentences),
            tasks.len()
        );
        let model = match self.config.revise_chat(false) {
            Ok(model) => model,
            Err(error) => {
                *self.status = error.to_string();
                return;
            }
        };
        let lexicon = crate::proofread::Lexicon::resolved(&self.config.proofread);
        let vocabulary = self.config.vocabulary.clone();
        let cache = self.doc.revise_cache.clone();
        let tx = self.sender.clone();
        thread::spawn(move || {
            let progress = {
                let tx = tx.clone();
                move |done: usize, total: usize| {
                    let _ = tx.send(WorkerResult::Doc {
                        key,
                        seq,
                        job: DocJob::ExportProgress(format!("正在逐句复核 {done}/{total}…")),
                    });
                }
            };
            let result = revise_model::review(
                revise_model::ReviewRequest {
                    cfg: &cfg,
                    model: &model,
                    lexicon: &lexicon,
                    vocabulary: &vocabulary,
                    markdown: &markdown,
                    cache: &cache,
                    tasks: &tasks,
                },
                &progress,
            )
            .map_err(|error: anyhow::Error| format!("{error:#}"));
            let _ = tx.send(WorkerResult::Doc {
                key,
                seq,
                job: DocJob::Reviewed(result),
            });
        });
    }

    /// 「输出目录」要定位的成品：本篇这次运行里最近一次导出的文件优先，
    /// 其次是导出目录里扫到的本篇最近成品（PDF、Word、Typst 包依次取）。
    pub(crate) fn latest_output_file(&self) -> Option<PathBuf> {
        self.doc
            .output_files
            .iter()
            .find(|file| file.is_file())
            .cloned()
            .or_else(|| {
                ExportKind::ALL
                    .into_iter()
                    .find_map(|kind| self.export_links.path(kind))
                    .map(Path::to_path_buf)
            })
    }

    /// 在文件管理器里选中本篇最近导出的成品；还没导出过就打开输出目录本身。
    pub(crate) fn reveal_latest_output(&mut self) {
        match self.latest_output_file() {
            Some(path) => self.run_file_action(FileAction::Reveal(path)),
            None => self.open_output_dir(),
        }
    }

    pub(crate) fn open_output_dir(&mut self) {
        crate::app::widgets::open_output_dir(&self.config.output_dir, self.status);
    }

    pub(crate) fn run_file_action(&mut self, action: FileAction) {
        let (result, path, verb) = match action {
            FileAction::Reveal(path) => (reveal_in_os(&path), path, "定位"),
            FileAction::CopyToClipboard(path) => {
                self.actions.push(DraftAction::CopyFile { path });
                return;
            }
            FileAction::SaveAs(kind) => {
                self.save_export_copy(kind);
                return;
            }
        };
        match result {
            Ok(()) => {
                *self.status = format!(
                    "已{verb} {}。",
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("文件")
                )
            }
            Err(error) => *self.status = format!("{verb}失败：{error}"),
        }
    }

    /// 右键“导出到…”：先选位置，再从当前正文和表单重新生成。
    pub(crate) fn save_export_copy(&mut self, kind: ExportKind) {
        if self.doc.busy || self.doc.generated_markdown.trim().is_empty() {
            return;
        }
        let title = export::document_title(&self.doc.draft, &self.doc.generated_markdown);
        let name = match export::suggested_file_name(&self.doc.draft, &title, kind) {
            Ok(name) => name,
            Err(error) => {
                *self.status = format!("无法导出：{error:#}");
                return;
            }
        };
        self.actions.push(DraftAction::SaveExportCopy {
            key: self.doc.key,
            kind,
            name,
        });
    }

    /// 由应用层单次明文输出确认和异步文件框回调进入；后台重新生成，绝不复制旧缓存。
    pub(crate) fn export_current_to(
        &mut self,
        kind: ExportKind,
        target: PathBuf,
        referenced_vocabulary: bool,
        guard: export::protection::DocumentGuard,
    ) {
        if self.doc.busy || self.doc.generated_markdown.trim().is_empty() {
            return;
        }
        let input = self.doc.draft.clone();
        let markdown = self.doc.generated_markdown.clone();
        let mut config = self.config.clone();
        config.export.referenced_vocabulary = referenced_vocabulary;
        if self.doc.record_status == ManuscriptStatus::Archived {
            config.vocabulary.clear();
        }
        let (key, seq) = self.begin_job();
        self.doc.open_after_export = None;
        self.doc.open_after_export_external_confirmed = false;
        self.doc.output_files.clear();
        self.doc.export_error = None;
        *self.status = "正在按当前内容重新导出…".into();
        let tx = self.sender.clone();
        thread::spawn(move || {
            let result = render_export_to(&input, &markdown, &config, kind, &target, &guard)
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(WorkerResult::Doc {
                key,
                seq,
                job: DocJob::Exported(result),
            });
        });
    }

    /// 功能区“导入文档”：选一个现成文档，转成 markdown 插到编辑器光标处。
    ///
    /// 文件框由应用层在后台线程开（主线程不能等），这里只把请求交出去。
    pub(crate) fn import_document(&mut self, _ctx: &egui::Context) {
        if self.doc.read_only() {
            return;
        }
        self.actions
            .push(DraftAction::ImportDocument { key: self.doc.key });
    }

    /// 功能区“插入图片”：选 png/jpg/pdf 等文件，复制入库后把 markdown 图片引用
    /// 插到编辑器光标处，多文件按行分隔。
    ///
    /// 图片宽度不写进 markdown，预览与导出统一按页面（版心）宽度等比缩放。
    pub(crate) fn insert_images(&mut self, _ctx: &egui::Context) {
        if self.doc.read_only() {
            return;
        }
        self.actions
            .push(DraftAction::InsertImages { key: self.doc.key });
    }

    /// 后台文档转换完成后在主线程执行：按发起时锚点块级插入、记一次撤销点并重新校验。
    /// `active_now = false`（用户已切到别的标签）时只写目标稿及其存档撤销器，不碰前台光标与撤销器。
    pub(crate) fn finish_background_doc_insert(
        &mut self,
        ctx: &egui::Context,
        active_now: bool,
        anchor: &crate::draft_page::InsertionAnchor,
        path: &Path,
        imported: crate::doc_import::DraftImport,
    ) {
        if !self.doc.can_edit_body() {
            crate::images::discard_refs(&imported.created_images);
            *self.status = "稿件已变为只读或正在查看 AI 工作区，已取消导入插入。".into();
            return;
        }
        let (anchor_byte, relocated) = match anchor.resolve(&self.doc.generated_markdown) {
            Some(at) => (at, false),
            None => (self.doc.generated_markdown.len(), true),
        };
        let (updated, position) = self.block_insertion_at(Some(anchor_byte), &imported.markdown);
        let caret = (position + imported.markdown.len()).min(updated.len());
        if !self.write_markdown_with_undo_for_key(ctx, active_now, updated, caret..caret) {
            crate::images::discard_refs(&imported.created_images);
            *self.status = "导入结果未写入正文，已回滚本次导入的图片资源（正文未改动）。".into();
            return;
        }
        self.revalidate();
        *self.status = format!(
            "已从 {} 导入 {} 字（可按 Ctrl+Z 撤销）。",
            doc_import::file_label(path),
            imported.markdown.chars().count()
        );
        self.status.push_str(&imported.images.notice());
        self.status.push_str(doc_import::import_notice(path));
        if relocated {
            self.status
                .push_str(" 原插入点的上下文已变动，已改插到文末，请核对位置。");
        }
        if !self.doc.warnings.is_empty() || !self.doc.revisions.is_empty() {
            self.open_result_drawer();
        }
    }

    /// 后台图片入库完成后在主线程执行：一次插入全部图片引用（只占一个撤销步骤）。
    pub(crate) fn finish_background_images_insert(
        &mut self,
        ctx: &egui::Context,
        active_now: bool,
        anchor: &crate::draft_page::InsertionAnchor,
        markdowns: &[String],
    ) {
        if markdowns.is_empty() {
            *self.status =
                "没有可插入的图片文件（支持 PNG / JPG / WebP / BMP / GIF / PDF）。".into();
            return;
        }
        if !self.doc.can_edit_body() {
            // 图片已入库但正文不能插入：回滚刚建立的别名并回收无引用对象，不留下孤儿资源。
            crate::images::discard_markdown_refs(markdowns);
            *self.status = "稿件已变为只读，已取消图片插入并清理本次已导入的图片资源。".into();
            return;
        }
        let joined = markdowns.join("\n");
        let (anchor_byte, relocated) = match anchor.resolve(&self.doc.generated_markdown) {
            Some(at) => (at, false),
            None => (self.doc.generated_markdown.len(), true),
        };
        let (updated, position) = self.block_insertion_at(Some(anchor_byte), &joined);
        let caret = (position + joined.len()).min(updated.len());
        if !self.write_markdown_with_undo_for_key(ctx, active_now, updated, caret..caret) {
            crate::images::discard_markdown_refs(markdowns);
            *self.status = "图片插入未写入正文，已回滚本次导入的图片资源。".into();
            return;
        }
        self.revalidate();
        *self.status = format!(
            "已插入 {} 张图片（图注按确认内容写入，可按 Ctrl+Z 撤销）。",
            markdowns.len()
        );
        if relocated {
            self.status
                .push_str(" 原插入点的上下文已变动，已改插到文末，请核对位置。");
        }
    }
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    use crate::models::TemplateKind;

    /// 加密工作区「另存为 OFD」：保存框里的 `.ofd.7z` 要折回 `.ofd` 再加密，
    /// 否则加密按 `.7z` 判断会直接报「该文件格式尚不支持加密导出」。
    #[test]
    fn encrypted_ofd_save_as_keeps_the_chosen_ofd_7z_name() {
        assert_eq!(
            ofd_plaintext_target(Path::new("C:/out/正文.ofd.7z")),
            PathBuf::from("C:/out/正文.ofd")
        );
        assert_eq!(
            ofd_plaintext_target(Path::new("C:/out/正文.ofd")),
            PathBuf::from("C:/out/正文.ofd")
        );
        // 只填名字时补上 .ofd，加密后就是保存框里那个「名字.ofd.7z」。
        assert_eq!(
            ofd_plaintext_target(Path::new("C:/out/正文")),
            PathBuf::from("C:/out/正文.ofd")
        );
    }

    #[test]
    fn captured_exports_leave_no_document_directory_or_hidden_export_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let virtual_root = dir.path().join("must-not-exist");
        let config = crate::models::AppConfig::default();
        let input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            title_hint: "不应出现在磁盘目录的标题".into(),
            ..Default::default()
        };
        for kind in ExportKind::ALL {
            // PDF / OFD 要随包字体；没有 runtime/fonts 的环境（CI）排不了版，
            // 只跑其余格式——「内存导出不在磁盘落目录」在 Word、WPS 与 Typst 包上照样成立。
            if matches!(kind, ExportKind::Pdf | ExportKind::Ofd)
                && crate::portable_runtime::find_font_dir().is_none()
            {
                continue;
            }
            let (result, files) = mdx::memory_files::capture_outputs(|| {
                export_and_compile(
                    &virtual_root,
                    &input,
                    "# 内存测试标题\n\n内存生成的正文。",
                    &kind.selection(true, false),
                    &config.vocabulary,
                    &config.fonts,
                    &config.numbering,
                    &config.transmit_defaults,
                    None,
                    |_| {},
                )
            });
            let outcome = result.unwrap();
            assert!(outcome.compile_error.is_none());
            let path = kind.find_in(&outcome.files).unwrap();
            assert!(!files[path].is_empty());
            assert!(
                !virtual_root.exists(),
                "连隐藏导出清单或空的业务目录也不能落盘"
            );
        }
    }

    #[test]
    fn markdown_selection_never_attaches_reference_workbook() {
        let mut configured = ExportSelection {
            referenced_vocabulary: true,
            ..ExportSelection::default()
        };
        configured.print_trace.enabled = true;
        let mut md_sel = ExportSelection {
            markdown: true,
            docx: false,
            pdf: false,
            receipt: false,
            referenced_vocabulary: false,
            ..ExportSelection::default()
        };
        apply_global_export_addons(&mut md_sel, &configured, false);
        assert!(
            !md_sel.referenced_vocabulary,
            "源码包不得随全局开关夹带词库 Excel"
        );

        let mut pdf_sel = ExportKind::Pdf.selection(true, true);
        apply_global_export_addons(&mut pdf_sel, &configured, false);
        assert!(pdf_sel.referenced_vocabulary);
        assert!(
            pdf_sel.receipt,
            "公函 PDF 快捷导出继续继承设置里的随行单据勾选"
        );
    }

    #[test]
    fn meeting_agenda_with_attachment_compiles_pdf_with_extra_pages() {
        if crate::portable_runtime::find_font_dir().is_none() {
            return; // 无随包字体的环境跳过（与相邻 Typst 用例同一约定）
        }
        let dir = tempfile::tempdir().unwrap();
        let virtual_root = dir.path().join("must-not-exist");
        let tmpl_kind = crate::models::TemplateKind::MeetingAgenda;
        let input = DraftInput {
            kind: tmpl_kind,
            profile: crate::models::TemplateProfile::for_kind(tmpl_kind),
            title_hint: "附件编译测试".into(),
            ..Default::default()
        };
        let markdown = concat!(
            "# 附件编译测试会议\n\n",
            "一、时间地点：2026年8月20日（星期四）14:30，三楼会议室。\n\n",
            "二、参加人员：各处室负责人。\n\n",
            "三、研讨内容：\n\n1. 汇报进展；\n2. 研究事项。\n\n",
            "<!-- [附件] -->\n\n# 附件明细表\n\n这是另起一页的附件正文，不应被丢弃。\n"
        );
        let selection = ExportKind::Pdf.selection(true, false);
        let config = crate::models::AppConfig::default();
        let (result, files) = mdx::memory_files::capture_outputs(|| {
            export_and_compile(
                &virtual_root,
                &input,
                markdown,
                &selection,
                &config.vocabulary,
                &config.fonts,
                &config.numbering,
                &config.transmit_defaults,
                None,
                |_| {},
            )
        });
        let outcome = result.expect("会议议程含附件导出应成功");
        assert!(
            outcome.compile_error.is_none(),
            "编译报错：{:?}",
            outcome.compile_error
        );
        let path = ExportKind::Pdf
            .find_in(&outcome.files)
            .expect("应有 PDF 成品路径");
        let bytes = files.get(path).expect("捕获文件里应有 PDF 字节");
        let pdf = lopdf::Document::load_mem(bytes).expect("导出的 PDF 可被 lopdf 解析");
        assert!(
            pdf.get_pages().len() >= 2,
            "会议议程附件应另起页，PDF 至少两页"
        );
        assert!(!virtual_root.exists(), "内存编译不得落业务目录");
    }

    #[test]
    fn export_to_regenerates_current_body_and_elements_and_replaces_target() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("最新.docx");
        std::fs::write(&target, b"old cached file").unwrap();
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..Default::default()
        };
        input.profile.department_code = "某办函".into();
        input.profile.document_number = "99".into();
        let outcome = render_export_to(
            &input,
            "# 最新标题\n\n这是修改后的最新正文。",
            &crate::models::AppConfig::default(),
            ExportKind::Word,
            &target,
            &export::protection::DocumentGuard::for_marking("内部").unwrap(),
        )
        .unwrap();
        assert_eq!(outcome.files, vec![target.clone()]);
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&target).unwrap()).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains("这是修改后的最新正文。"));
        assert!(xml.contains("某办函"));
        assert!(xml.contains("99"));
        // 指定位置只留下所选成品，不遗留额外目录、源码包或清单。
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    #[cfg(feature = "ai-workbench")]
    fn proposal_delivery_removes_internal_marks_and_preserves_research_syntax() {
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            ..DraftInput::default()
        };
        input.research.bibliography_content = "@book{K2, title = {真实文献}}".into();
        let body = concat!(
            "# 研究报告\n\n<!-- [正文] -->\n\n## 背景 {#chap:bg}\n\n",
            "已有结论，见第{@chap:bg}章[@K2]。补充说明[^n]:(来源说明)。\n\n",
            "$x^2$，尚需确认【待核实：统计口径】。\n"
        );
        let ai = body.replace("已有结论", "已有结论[@K1][K3; K4]【K5；6】");
        let draft = reviewed_draft(&input, &crate::models::AppConfig::default(), &ai, false);
        assert_eq!(draft.markdown, prepare_model_markdown(&input, body));
        assert!(ai.contains("[@K1]"), "AI 原稿保留来源标识");
        assert!(
            draft
                .warnings
                .iter()
                .any(|note| note.message.contains("待核实"))
        );
        assert!(
            !draft
                .warnings
                .iter()
                .any(|note| note.message.contains("[@K1]"))
        );
    }

    #[test]
    #[cfg(feature = "ai-workbench")]
    fn non_research_proposals_also_remove_internal_source_marks() {
        let input = DraftInput::default();
        let body = "# 工作通知\n\n各单位加强巡查。";
        assert_eq!(
            prepare_model_markdown(&input, "# 工作通知\n\n各单位加强巡查[@K2][K3; K4]。"),
            prepare_model_markdown(&input, body)
        );
    }
}
