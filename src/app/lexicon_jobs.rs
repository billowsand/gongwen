//! 公文词表的刷新、扫描任务与码表导出。
//!
//! 扫描要遍历整个稿件库并逐篇分词，放后台线程；确认、改读音、导出都在毫秒级，
//! 直接在主线程做。

use crate::app::export_flow::{DestinationOffer, ExportRequest, SealOffer};
use crate::app::{GongwenApp, LexiconPreview, WorkerResult};
use crate::export::pipeline::policy::Sensitivity;
use crate::export::pipeline::seal::SealMode;
use crate::lexicon::{self, TermState, export, scan};
use crate::storage;
use eframe::egui;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

/// 词表最后一次改动之后等多久再同步给输入法。
const IME_LEXICON_SYNC_DELAY: Duration = Duration::from_secs(2);

/// 词表后台任务的结果。
pub(crate) enum LexiconJob {
    ScanProgress {
        done: usize,
        total: usize,
        current_title: String,
    },
    ScanFinished(Result<scan::ScanSummary, String>),
    /// 后台解密/读取完成后回到主线程执行收尾或重新弹密码框（复用现有 Lexicon 消息通道）。
    MainThread(Box<dyn FnOnce(&mut GongwenApp) + Send>),
}

pub(in crate::app) type InboundExtract<T> =
    Arc<dyn Fn(&[u8], &str) -> anyhow::Result<T> + Send + Sync>;
pub(in crate::app) type InboundDone<T> =
    Arc<Mutex<Option<Box<dyn FnOnce(&mut GongwenApp, T) + Send>>>>;

/// 把后台线程的结果投递到主线程事件循环。
pub(in crate::app) fn deliver_main(
    sender: &mpsc::Sender<WorkerResult>,
    ctx: &egui::Context,
    action: impl FnOnce(&mut GongwenApp) + Send + 'static,
) {
    let _ = sender.send(WorkerResult::Lexicon(LexiconJob::MainThread(Box::new(
        action,
    ))));
    ctx.request_repaint();
}

fn run_inbound_done<T>(slot: &InboundDone<T>, app: &mut GongwenApp, value: T) {
    if let Ok(mut guard) = slot.lock()
        && let Some(done) = guard.take()
    {
        done(app, value);
    }
}

/// 先试已保存导出密码在后台解开容器；密码类错误弹统一导入密码框供重试，
/// 内容/条目不符（密码已正确解开）直接报错，不再反复索要密码。
pub(in crate::app) fn start_inbound_decrypt<T: Send + 'static>(
    sender: mpsc::Sender<WorkerResult>,
    ctx: egui::Context,
    bytes: Arc<[u8]>,
    title: String,
    subtitle: String,
    extract: InboundExtract<T>,
    on_done: InboundDone<T>,
) {
    use crate::export::pipeline::inbound::is_password_error;
    let thread_extract = Arc::clone(&extract);
    let thread_done = Arc::clone(&on_done);
    std::thread::spawn(move || {
        let saved = crate::export::protection::Protection::saved_password()
            .ok()
            .flatten()
            .map(|p| p.password_text().to_owned());
        let mut hint = None;
        if let Some(password) = saved.as_deref() {
            match thread_extract(&bytes, password) {
                Ok(value) => {
                    deliver_main(&sender, &ctx, move |app| {
                        run_inbound_done(&thread_done, app, value);
                    });
                    return;
                }
                Err(error) if is_password_error(&error) => {
                    hint = Some("已保存的导出密码无法打开该包，请手动输入密码。".to_owned());
                }
                Err(error) => {
                    deliver_main(&sender, &ctx, move |app| {
                        app.status = format!("导入失败：{error:#}");
                    });
                    return;
                }
            }
        }
        let sender_for_cb = sender.clone();
        let ctx_for_cb = ctx.clone();
        deliver_main(&sender, &ctx, move |app| {
            prompt_inbound_retry(
                app,
                bytes,
                title,
                subtitle,
                String::new(),
                hint,
                extract,
                on_done,
                sender_for_cb,
                ctx_for_cb,
            );
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn prompt_inbound_retry<T: Send + 'static>(
    app: &mut GongwenApp,
    bytes: Arc<[u8]>,
    title: String,
    subtitle: String,
    initial_password: String,
    hint: Option<String>,
    extract: InboundExtract<T>,
    on_done: InboundDone<T>,
    sender: mpsc::Sender<WorkerResult>,
    ctx: egui::Context,
) {
    let prompt_subtitle = match &hint {
        Some(hint) => format!("{hint}{subtitle}"),
        None => subtitle.clone(),
    };
    app.request_inbound_password(
        title.clone(),
        prompt_subtitle,
        &initial_password,
        move |_app, password| {
            let bytes_for_prompt = Arc::clone(&bytes);
            let bytes_for_worker = Arc::clone(&bytes);
            let title_for_worker = title.clone();
            let subtitle_for_worker = subtitle.clone();
            let password_for_prompt = password.clone();
            let extract_for_worker = Arc::clone(&extract);
            let done_for_worker = Arc::clone(&on_done);
            let sender_for_prompt = sender.clone();
            let sender_for_worker = sender.clone();
            let ctx_for_prompt = ctx.clone();
            let ctx_for_worker = ctx.clone();
            std::thread::spawn(move || {
                use crate::export::pipeline::inbound::is_password_error;
                match extract_for_worker(&bytes_for_worker, &password) {
                    Ok(value) => {
                        deliver_main(&sender_for_worker, &ctx_for_worker, move |app| {
                            run_inbound_done(&done_for_worker, app, value);
                        });
                    }
                    Err(error) if is_password_error(&error) => {
                        deliver_main(&sender_for_worker, &ctx_for_worker, move |app| {
                            prompt_inbound_retry(
                                app,
                                bytes_for_prompt,
                                title_for_worker,
                                subtitle_for_worker,
                                password_for_prompt,
                                Some("密码错误，请重试。".to_owned()),
                                extract_for_worker,
                                done_for_worker,
                                sender_for_prompt,
                                ctx_for_prompt,
                            );
                        });
                    }
                    Err(error) => {
                        deliver_main(&sender_for_worker, &ctx_for_worker, move |app| {
                            app.status = format!("导入失败：{error:#}");
                        });
                    }
                }
            });
        },
    );
}

/// 从词表 7z 条目里挑出主码表（跳过「重码」报告条目）。
pub(in crate::app) fn pick_main_table_from_entries(
    entries: BTreeMap<String, Vec<u8>>,
) -> anyhow::Result<(String, Vec<u8>)> {
    let expected = export::suggested_file_name();
    let base_name = |name: &str| {
        std::path::Path::new(name)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    let mut candidates: Vec<(String, Vec<u8>)> = entries
        .into_iter()
        .filter(|(name, _)| {
            let base = base_name(name);
            let lower = base.to_ascii_lowercase();
            (lower.ends_with(".txt") || lower.ends_with(".tsv")) && !base.contains("重码")
        })
        .collect();
    anyhow::ensure!(!candidates.is_empty(), "压缩包里找不到主码表 txt 条目");
    // 先按完整文件名（含当天日期）匹配；跨天导出的日期文件名退而按主码表前缀匹配。
    let pos = candidates
        .iter()
        .position(|(name, _)| base_name(name) == expected)
        .or_else(|| {
            candidates
                .iter()
                .position(|(name, _)| base_name(name).starts_with("公文助手-四码词表-"))
        })
        .unwrap_or(0);
    Ok(candidates.swap_remove(pos))
}

impl GongwenApp {
    pub(crate) fn lexicon_review_needs_refresh(&self) -> bool {
        self.lexicon_dirty || self.lexicon_review.ime_revision != Some(self.ime.table_revision())
    }
    /// 重查概况与列表。`lexicon_dirty` 为真时由页面调用。
    pub(crate) fn refresh_lexicon(&mut self) {
        let Some(store) = self.lexicon_store.as_ref() else {
            return;
        };
        let show_existing = self.lexicon_review.show_ime_existing;
        match store.review_stats(show_existing, &|word| self.ime.covers_lexicon_word(word)) {
            Ok((stats, existing)) => {
                self.lexicon_stats = stats;
                self.lexicon_review.ime_existing = existing;
            }
            Err(error) => self.lexicon_error = Some(format!("读取词表概况失败：{error:#}")),
        }
        let listed = if show_existing {
            store.list(&self.lexicon_filter)
        } else {
            store.list_excluding(&self.lexicon_filter, &|word| {
                self.ime.covers_lexicon_word(word)
            })
        };
        match listed {
            Ok(terms) => self.lexicon_terms = terms,
            Err(error) => self.lexicon_error = Some(format!("读取词表失败：{error:#}")),
        }
        self.lexicon_dirty = false;
        self.lexicon_review.ime_revision = Some(self.ime.table_revision());
    }

    /// 导出预览。算一次要给每个词出码（几千次拼音查表），所以按口径缓存：
    /// 口径没变、词表也没动过就直接用上次的结果，不能每帧重算。
    pub(crate) fn lexicon_preview(&mut self) -> LexiconPreview {
        if let Some((options, preview)) = &self.lexicon_preview
            && *options == self.lexicon_export
        {
            return preview.clone();
        }
        let preview = self.compute_lexicon_preview();
        self.lexicon_preview = Some((self.lexicon_export.clone(), preview.clone()));
        preview
    }

    fn compute_lexicon_preview(&self) -> LexiconPreview {
        let Some(store) = self.lexicon_store.as_ref() else {
            return LexiconPreview::default();
        };
        let Ok(terms) = store.export_candidates() else {
            return LexiconPreview::default();
        };
        let built = export::build(&terms, &self.lexicon_export, &|word| {
            self.ime.suggest_codes(word)
        });
        LexiconPreview {
            written: built.written,
            truncated: built.truncated,
            conflict_codes: built.conflict_codes,
            conflict_terms: built.conflict_terms,
            saved_keys: built.saved_keys,
            failed: built
                .failed
                .iter()
                .map(|dropped| dropped.term.clone())
                .collect(),
            origins: export::origin_breakdown(&terms, &self.lexicon_export)
                .into_iter()
                .map(|(origin, count)| format!("{} {}", origin.label(), count))
                .collect::<Vec<_>>()
                .join(" · "),
        }
    }

    pub(crate) fn set_lexicon_state(&mut self, id: i64, state: TermState) {
        let Some(store) = self.lexicon_store.as_mut() else {
            return;
        };
        if let Err(error) = store.set_state(id, state) {
            self.lexicon_error = Some(format!("更新词条状态失败：{error:#}"));
            return;
        }
        self.lexicon_changed();
        // 接受/拒绝会改变 jieba 用户词典的内容，立刻换上新的，
        // 免得这一轮检索与标题断行还在用旧词典。
        self.reload_lexicon_user_dict();
    }

    /// 接受当前列表里所有还没接受的词。一条条点是二期工作台之前的权宜之计，
    /// 但没有它，第一次面对几千个候选词根本无从下手。
    pub(crate) fn accept_listed_lexicon_terms(&mut self) {
        if self.lexicon_review_needs_refresh() {
            self.refresh_lexicon();
        }
        let ids: Vec<i64> = self
            .lexicon_terms
            .iter()
            .filter(|term| term.state != TermState::Accepted)
            .map(|term| term.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let count = ids.len();
        let Some(store) = self.lexicon_store.as_mut() else {
            return;
        };
        match store.set_state_many(&ids, TermState::Accepted) {
            Ok(()) => {
                self.lexicon_changed();
                self.status = format!("已接受 {count} 个词条。");
                self.reload_lexicon_user_dict();
            }
            Err(error) => self.lexicon_error = Some(format!("批量接受失败：{error:#}")),
        }
    }

    /// 清空整张词表，连同扫描记账。下次扫描从头再来。
    pub(crate) fn clear_lexicon(&mut self) {
        let Some(store) = self.lexicon_store.as_mut() else {
            return;
        };
        match store.clear_all() {
            Ok(()) => {
                self.lexicon_changed();
                self.lexicon_scan_result = None;
                self.status = "公文词表已清空。".into();
                lexicon::segmenter::install_user_dict("");
            }
            Err(error) => self.lexicon_error = Some(format!("清空词表失败：{error:#}")),
        }
    }

    /// 输入法按基础表构词规则给词出的候选码；公文词表的编码与输入法加词出码同源。
    pub(crate) fn suggest_codes(&self, word: &str) -> Option<Vec<String>> {
        self.ime.suggest_codes(word)
    }

    pub(crate) fn set_lexicon_reading(&mut self, id: i64, pinyin: &str, code_override: &str) {
        let code = code_override.trim();
        if !code.is_empty() && (code.len() != 4 || !code.bytes().all(|b| b.is_ascii_lowercase())) {
            self.lexicon_error =
                Some("公文词条编码应为四个小写字母；留空可按读音生成编码建议。".into());
            return;
        }
        let Some(store) = self.lexicon_store.as_mut() else {
            return;
        };
        match store.set_reading(id, pinyin, code_override) {
            Ok(()) => {
                self.lexicon_changed();
            }
            Err(error) => self.lexicon_error = Some(format!("保存读音失败：{error:#}")),
        }
    }

    pub(crate) fn add_lexicon_term(&mut self) {
        let term = self.lexicon_new_term.trim().to_string();
        let Some(store) = self.lexicon_store.as_mut() else {
            return;
        };
        match store.add_manual(&term) {
            Ok(()) => {
                self.lexicon_new_term.clear();
                self.lexicon_changed();
                self.status = format!("「{term}」已加入公文词表。");
                self.reload_lexicon_user_dict();
            }
            Err(error) => self.lexicon_error = Some(format!("{error:#}")),
        }
    }

    /// 词表改了：列表要重读、导出预览作废，并排上一次输入法同步
    /// （见 [`Self::sync_lexicon_to_ime_if_due`]）。
    fn lexicon_changed(&mut self) {
        self.lexicon_dirty = true;
        self.lexicon_preview = None;
        self.ime_lexicon_changed_at = Some(std::time::Instant::now());
    }

    /// 词表改完、安静了一会儿，就把它同步给输入法，新接受的词不用重启就能打。
    ///
    /// 等一等再同步：接受 / 拒绝常常是一口气点十几下，每点一下都整份重写词库、
    /// 重载附加词库不值当。没到点就约好到点重画一帧，免得界面闲着时一直不同步。
    pub(crate) fn sync_lexicon_to_ime_if_due(&mut self, ctx: &egui::Context) {
        let Some(changed_at) = self.ime_lexicon_changed_at else {
            return;
        };
        let elapsed = changed_at.elapsed();
        if elapsed < IME_LEXICON_SYNC_DELAY {
            ctx.request_repaint_after(IME_LEXICON_SYNC_DELAY - elapsed);
            return;
        }
        self.ime_lexicon_changed_at = None;
        self.sync_lexicon_to_ime(false);
    }

    /// 把已接受的词重新挂成 jieba 用户词典。
    fn reload_lexicon_user_dict(&mut self) {
        let Some(store) = self.lexicon_store.as_ref() else {
            return;
        };
        if let Ok(dict) = store.jieba_user_dict() {
            lexicon::segmenter::install_user_dict(&dict);
        }
    }

    /// 在后台线程扫一轮语料。`rescan_all` 为真时忽略哈希记账，全部重扫。
    pub(crate) fn start_lexicon_scan(&mut self, rescan_all: bool) {
        if self.lexicon_busy {
            self.status = "词表扫描正在进行中…".into();
            return;
        }
        let Ok(db_path) = storage::manuscript_db_path() else {
            self.lexicon_error = Some("词表路径不可用。".into());
            return;
        };
        self.lexicon_busy = true;
        self.lexicon_scan_result = None;
        self.lexicon_scan_progress = Some((0, 0, String::new()));
        let mut options = self.lexicon_scan_options.clone();
        options.rescan_all = rescan_all;
        let proofread = self.config.proofread.clone();
        let vocabulary = self.config.vocabulary.clone();
        let tx = self.sender.clone();
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = scan::run_scan_with(
                db_path,
                options,
                proofread,
                vocabulary,
                move |done, total, title| {
                    let _ = progress_tx.send(WorkerResult::Lexicon(LexiconJob::ScanProgress {
                        done,
                        total,
                        current_title: title,
                    }));
                },
            )
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(WorkerResult::Lexicon(LexiconJob::ScanFinished(result)));
        });
    }

    pub(crate) fn handle_lexicon_job(&mut self, job: LexiconJob) {
        match job {
            LexiconJob::ScanProgress {
                done,
                total,
                current_title,
            } => {
                self.lexicon_scan_progress = Some((done, total, current_title));
            }
            LexiconJob::ScanFinished(result) => {
                self.lexicon_busy = false;
                self.lexicon_scan_progress = None;
                match result {
                    Ok(summary) => {
                        self.lexicon_scan_result = Some(summary.describe());
                        self.status = format!("词表扫描完成：{}。", summary.describe());
                        if !summary.failed.is_empty() {
                            self.lexicon_error = Some(
                                summary
                                    .failed
                                    .iter()
                                    .map(|(title, error)| format!("{title}：{error}"))
                                    .collect::<Vec<_>>()
                                    .join("；"),
                            );
                        }
                    }
                    Err(error) => {
                        self.lexicon_error = Some(format!("词表扫描失败：{error}"));
                        self.status = "词表扫描失败。".into();
                    }
                }
                self.lexicon_changed();
                // 扫描把标准词库的专名也并了进来，词典跟着换一次。
                self.reload_lexicon_user_dict();
            }
            LexiconJob::MainThread(action) => action(self),
        }
    }

    /// 导出公文四码词表。有重码时一并写出重码报告，文件名与码表同目录同前缀。
    pub(crate) fn export_flypy_table(&mut self) {
        let Some(store) = self.lexicon_store.as_ref() else {
            return;
        };
        let terms = match store.export_candidates() {
            Ok(terms) => terms,
            Err(error) => {
                self.lexicon_error = Some(format!("读取词表失败：{error:#}"));
                return;
            }
        };
        let built = export::build(&terms, &self.lexicon_export, &|word| {
            self.ime.suggest_codes(word)
        });
        if built.written == 0 {
            self.lexicon_error = Some("当前口径下没有可导出的词。".into());
            return;
        }
        let file_name = export::suggested_file_name();
        let report_name = export::suggested_conflict_file_name();
        let file_stem = std::path::Path::new(&file_name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "公文四码词表".into());
        let describe = built.describe();
        let table = built.table.into_bytes();
        let conflicts = built.conflicts.into_bytes();
        let has_conflicts = !conflicts.is_empty();
        let mut request = ExportRequest {
            native_ext: "txt",
            expected_single: false,
            seal_offer: SealOffer::Choose {
                default: SealMode::Archive7z,
                allow_native: false,
                allow_archive7z: true,
            },
            destination_offer: DestinationOffer::Local,
            ..ExportRequest::new(
                "导出公文四码词表",
                "导出公文四码词表（有重码报告时一并打包；选明文则把码表与重码报告一起写入所选目录）",
                Sensitivity::AuxiliarySensitive,
                file_stem,
            )
        }
        .with_memory_job(move |_input, _progress| {
            let mut entries = vec![(file_name, table)];
            if has_conflicts {
                entries.push((report_name, conflicts));
            }
            Ok(entries)
        });
        request.on_done = Some(Box::new(move |app, outcome| {
            let message = format!(
                "{describe}；{}。在「设置 → 输入法」导入四码词表即可生效。",
                outcome.message
            );
            app.lexicon_export_result = Some(message.clone());
            app.status = message;
        }));
        self.open_export_session(&egui::Context::default(), request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_and_bulk_accept_skip_existing_words_without_rejecting_them() {
        let dir = tempfile::tempdir().unwrap();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let ime_dir = dir.path().join("ime");
        std::fs::create_dir(&ime_dir).unwrap();
        std::fs::write(ime_dir.join("base.txt"), "aa,1=已有词").unwrap();
        let mut app = crate::app::management_samples::fixture();
        {
            let store = app.lexicon_store.as_mut().unwrap();
            store.clear_all().unwrap();
            store.add_manual("已有词").unwrap();
            store.add_manual("新增词").unwrap();
            for term in store.list(&lexicon::TermFilter::default()).unwrap() {
                store.set_state(term.id, TermState::Candidate).unwrap();
            }
        }
        app.refresh_lexicon();
        assert_eq!(app.lexicon_review.ime_existing, 1);
        assert_eq!(app.lexicon_stats.candidate, 1);
        assert_eq!(app.lexicon_terms.len(), 1);
        assert_eq!(app.lexicon_terms[0].term, "新增词");
        app.accept_listed_lexicon_terms();
        let all = app
            .lexicon_store
            .as_ref()
            .unwrap()
            .list(&lexicon::TermFilter::default())
            .unwrap();
        assert_eq!(
            all.iter().find(|t| t.term == "已有词").unwrap().state,
            TermState::Candidate
        );
        assert_eq!(
            all.iter().find(|t| t.term == "新增词").unwrap().state,
            TermState::Accepted
        );
        // 已接受词同步给输入法后，仍可在公文词表管理自己的记录。
        app.sync_lexicon_to_ime(false);
        app.refresh_lexicon();
        assert_eq!(app.lexicon_terms.len(), 1);
        assert_eq!(app.lexicon_terms[0].term, "新增词");
        app.lexicon_review.show_ime_existing = true;
        app.lexicon_dirty = true;
        app.refresh_lexicon();
        assert_eq!(app.lexicon_terms.len(), 2);
        assert_eq!(
            (app.lexicon_stats.candidate, app.lexicon_stats.accepted),
            (1, 1)
        );
        storage::set_test_config_dir(None);
    }

    #[test]
    fn pick_main_table_ignores_conflict_report_in_password_7z() {
        use crate::export::pipeline::inbound::{InboundLimits, read_7z_entries};
        let main_name = export::suggested_file_name();
        let report_name = export::suggested_conflict_file_name();
        let password = "Table!7zPassword";
        let archive = crate::export::pipeline::archive7z::encode_archive_memory(
            vec![
                (report_name, "aa,1=重码词\n".as_bytes().to_vec()),
                (main_name.clone(), "ab,2=主码表词\n".as_bytes().to_vec()),
            ],
            password,
        )
        .expect("生成测试 7z");
        assert!(
            read_7z_entries(&archive, "wrong-password", &InboundLimits::default()).is_err(),
            "错误密码不能解出主码表"
        );
        let entries =
            read_7z_entries(&archive, password, &InboundLimits::default()).expect("解密 7z");
        let (picked_name, picked_bytes) =
            pick_main_table_from_entries(entries).expect("挑出主码表");
        assert_eq!(picked_name, main_name);
        assert_eq!(picked_bytes, "ab,2=主码表词\n".as_bytes());
    }
}
