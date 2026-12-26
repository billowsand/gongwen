//! 标准词库 Excel 的文件、介质交付与回导。
use crate::app::GongwenApp;
use crate::app::export_flow::{DestinationOffer, ExportRequest, SealOffer};
use crate::app::file_dialog::FileDialogSpec;
use crate::app::import_flow::{
    CredentialPolicy, DecodedBody, ImportSession, ImportSource, WorkspaceGuard,
};
use crate::export::pipeline::policy::Sensitivity;
use crate::export::pipeline::seal::SealMode;
use crate::import::{ImportEntry, ImportFailure, InboundBudget};
use crate::models::VocabularySetupStatus;
use crate::vocabulary_xlsx::{self, ImportError, ImportReport};
use eframe::egui;

const VOCABULARY_IMPORT_TAG: &str = "vocabulary-xlsx";

impl GongwenApp {
    pub(crate) fn import_vocabulary_xlsx(&mut self) {
        if self.has_import_session_tag(VOCABULARY_IMPORT_TAG) {
            self.status = "已有标准词库正在导入。".into();
            return;
        }
        // 在打开文件框前捕获守卫：若用户在文件框打开期间锁定/切换工作区，回调时不写入新工作区。
        let guard = WorkspaceGuard::capture();
        self.request_file_with_context(
            FileDialogSpec::pick_file().filter("Excel 词库", &["xlsx", "7z"]),
            move |app, path, ctx| {
                let Some(path) = path else { return };
                if guard.verify().is_err() {
                    app.status = "工作区已变化，已取消本次词库导入。".into();
                    return;
                }
                app.start_vocabulary_import_session_with_guard(
                    ctx,
                    vec![ImportSource::from(path)],
                    guard,
                );
            },
        );
    }

    #[cfg(test)]
    fn start_vocabulary_import_session(
        &mut self,
        ctx: egui::Context,
        sources: Vec<ImportSource>,
    ) -> bool {
        self.start_vocabulary_import_session_with_guard(ctx, sources, WorkspaceGuard::capture())
    }

    fn start_vocabulary_import_session_with_guard(
        &mut self,
        ctx: egui::Context,
        sources: Vec<ImportSource>,
        guard: WorkspaceGuard,
    ) -> bool {
        // 注意不能用 `vault_locked` 当门禁：它表示「应用锁已启用」，解锁后的加密工作区同样为 true。
        if guard.verify().is_err() || self.has_import_session_tag(VOCABULARY_IMPORT_TAG) {
            self.status = "工作区已变化或已有词库导入任务，已取消本次导入。".into();
            return false;
        }
        let codes = vocabulary_xlsx::unit_codes(&self.config.vocabulary);
        let session = build_vocabulary_import_session(ctx, guard, sources, codes);
        self.vocabulary_import_conflicts = None;
        self.status = "正在读取 Excel 词库…".into();
        self.start_import_session(session);
        true
    }

    fn apply_vocabulary_workbook(
        &mut self,
        name: &str,
        result: Result<ImportReport, ImportError>,
    ) -> bool {
        let parsed = match result {
            Ok(parsed) => parsed,
            Err(error) => {
                if !error.conflicts.is_empty() {
                    self.vocabulary_import_conflicts = Some(error.conflicts);
                }
                self.status = format!("词库导入失败：{}", error.summary);
                return false;
            }
        };
        let count = parsed.entries.len();
        let result =
            crate::app::import_flow::commit_staged_config(self, "保存词库", |staged_config| {
                let merge = vocabulary_xlsx::merge(&mut staged_config.vocabulary, parsed.entries)?;
                crate::units::normalize(&mut staged_config.vocabulary);
                crate::units::identity::validate(&staged_config.vocabulary)?;
                if !staged_config.vocabulary.is_empty() {
                    staged_config.vocabulary_setup = VocabularySetupStatus::Completed;
                }
                Ok(merge)
            });
        match result {
            Ok(merge) => {
                self.vocabulary_dirty = false;
                self.status = format!(
                    "已从“{name}”解析 {count} 条：新增 {} 条、更新 {} 条、未变化 {} 条。",
                    merge.added, merge.updated, merge.unchanged
                );
                true
            }
            Err(error) => {
                self.status = format!("词库导入失败：{error}");
                false
            }
        }
    }

    pub(super) fn export_vocabulary_xlsx(&mut self, ctx: &egui::Context, blank: bool) {
        let (filename, file_stem, operation) = if blank {
            (
                "公文助手标准词库模板.xlsx",
                "公文助手标准词库模板",
                "导出空白词库模板（含单位编码下拉）",
            )
        } else {
            (
                "公文助手标准词库.xlsx",
                "公文助手标准词库",
                "导出标准词库 Excel（含姓名、职务、联系电话、个人简介）",
            )
        };
        let vocabulary = self.config.vocabulary.clone();
        let default_seal = if crate::vault::key_handle().is_some() {
            SealMode::NativeFile
        } else {
            SealMode::Plaintext
        };
        let mut request = ExportRequest {
            native_ext: "xlsx",
            expected_single: true,
            seal_offer: SealOffer::Choose {
                default: default_seal,
                allow_native: true,
                allow_archive7z: false,
            },
            destination_offer: DestinationOffer::LocalAndMedium,
            ..ExportRequest::new(
                operation,
                operation,
                Sensitivity::AuxiliarySensitive,
                file_stem,
            )
        }
        .with_memory_job(move |_input, _progress| {
            let entries = if blank { &[][..] } else { &vocabulary[..] };
            let bytes =
                vocabulary_xlsx::xlsx_bytes(entries, &vocabulary_xlsx::unit_codes(&vocabulary))?;
            Ok(vec![(filename.to_owned(), bytes)])
        });
        attach_workbook_busy_hooks(&mut request);
        self.open_export_session(ctx, request);
    }

    /// 通讯录 Excel：只出至少有一个号码的人员，办公电话与手机分列。
    pub(super) fn export_address_book_xlsx(&mut self) {
        let vocabulary = self.config.vocabulary.clone();
        let default_seal = if crate::vault::key_handle().is_some() {
            SealMode::NativeFile
        } else {
            SealMode::Plaintext
        };
        let mut request = ExportRequest {
            native_ext: "xlsx",
            expected_single: true,
            seal_offer: SealOffer::Choose {
                default: default_seal,
                allow_native: true,
                allow_archive7z: false,
            },
            destination_offer: DestinationOffer::Local,
            ..ExportRequest::new(
                "导出通讯录 Excel",
                "导出通讯录 Excel（办公电话与手机分列）",
                Sensitivity::AuxiliarySensitive,
                "公文助手通讯录",
            )
        }
        .with_memory_job(move |_input, _progress| {
            let bytes = crate::export::address_book::xlsx_bytes(&vocabulary)?;
            Ok(vec![("公文助手通讯录.xlsx".to_owned(), bytes)])
        });
        attach_workbook_busy_hooks(&mut request);
        self.open_export_session(&egui::Context::default(), request);
    }
}

fn attach_workbook_busy_hooks(request: &mut ExportRequest) {
    request.before_run = Some(Box::new(|app| {
        if app.vocabulary_export_busy {
            anyhow::bail!("已有词库工作簿正在导出");
        }
        app.vocabulary_export_busy = true;
        Ok(())
    }));
    request.on_done = Some(Box::new(|app, _outcome| {
        app.vocabulary_export_busy = false;
    }));
    request.on_error = Some(Box::new(|app, _error| {
        app.vocabulary_export_busy = false;
    }));
}

type WorkbookParseResult = Result<ImportReport, ImportError>;

fn build_vocabulary_import_session(
    ctx: egui::Context,
    guard: WorkspaceGuard,
    sources: Vec<ImportSource>,
    codes: Vec<String>,
) -> ImportSession {
    ImportSession::with_guard(
        guard,
        ctx,
        "导入标准词库",
        sources,
        InboundBudget::workbook(),
        CredentialPolicy {
            label: "工作簿密码".into(),
            ..Default::default()
        },
        move |payload| {
            let source_label = payload.source_label;
            let bytes = workbook_bytes_from_body(payload.body)?;
            // 业务解析错误放进内层 Result 原样交回主线程，绝不触发框架的密码重试。
            Ok((source_label, vocabulary_xlsx::parse_bytes(&bytes, &codes)))
        },
        |app, (name, result): (String, WorkbookParseResult), _guard| {
            let ok = app.apply_vocabulary_workbook(&name, result);
            let status = app.status.clone();
            if ok { Ok(status) } else { Err(status) }
        },
    )
    .with_tag(VOCABULARY_IMPORT_TAG)
}

fn workbook_bytes_from_body(body: DecodedBody) -> Result<Vec<u8>, ImportFailure> {
    match body {
        DecodedBody::Archive(entries) => pick_xlsx_from_entries(&entries),
        other => other
            .into_raw()
            .ok_or_else(|| ImportFailure::WrongFormat("不支持的词库导入内容".into())),
    }
}

fn pick_xlsx_from_entries(entries: &[ImportEntry]) -> Result<Vec<u8>, ImportFailure> {
    let candidates: Vec<&ImportEntry> = entries
        .iter()
        .filter(|entry| {
            let base = std::path::Path::new(&entry.name)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            !base.starts_with("~$") && base.to_ascii_lowercase().ends_with(".xlsx")
        })
        .collect();
    match candidates.len() {
        0 => Err(ImportFailure::Business(
            "压缩包内没有找到 .xlsx 词库工作簿（已忽略 ~$ 临时文件）".into(),
        )),
        1 => Ok(candidates[0].bytes.clone()),
        n => Err(ImportFailure::AmbiguousEntries(format!(
            "压缩包内有多份 .xlsx 工作簿（{n} 份），请只保留一份词库工作簿"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::import_flow::drive_import_test;
    use crate::models::VocabularyEntry;
    use crate::storage::{self, DataSlot};
    use std::sync::Arc;

    fn sample_entries() -> Vec<VocabularyEntry> {
        vec![
            VocabularyEntry {
                category: crate::models::VocabularyCategory::Unit,
                code: "001".into(),
                canonical: "测试单位".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: crate::models::VocabularyCategory::Person,
                unit: "001".into(),
                code: "01".into(),
                canonical: "张三".into(),
                ..Default::default()
            },
        ]
    }

    fn sample_workbook_bytes() -> Vec<u8> {
        let entries = sample_entries();
        let codes = vocabulary_xlsx::unit_codes(&entries);
        vocabulary_xlsx::xlsx_bytes(&entries, &codes).unwrap()
    }

    fn memory_source(label: &str, bytes: Vec<u8>) -> ImportSource {
        ImportSource::Bytes {
            label: label.into(),
            bytes: Arc::from(bytes),
        }
    }

    /// 当前口径：词库导入会话在跑时计入忙状态，锁定要等它结束（锁定会丢弃工作区，
    /// 晚到的导入结果不会写回）。
    #[test]
    fn pending_vocabulary_import_blocks_locking_until_it_finishes() {
        let dir = tempfile::tempdir().unwrap();
        crate::vault::clear_key_handle();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));

        let mut app = crate::app::management_samples::fixture();
        assert!(app.start_vocabulary_import_session(
            egui::Context::default(),
            vec![memory_source("词库.xlsx", sample_workbook_bytes())],
        ));
        assert!(app.has_import_session_tag(VOCABULARY_IMPORT_TAG));
        assert!(app.any_busy(), "词库导入会话在跑时应计入忙状态");
        let error = app.save_before_lock().unwrap_err().to_string();
        assert!(error.contains("仍有任务在运行"), "{error}");

        drive_import_test(&mut app, 15_000, |_| panic!("明文词库不应弹密码框"));
        assert!(!app.has_import_session_tag(VOCABULARY_IMPORT_TAG));
        assert!(!app.any_busy(), "会话结束后忙状态与标签应一并释放");

        storage::set_test_config_dir(None);
    }

    /// `vault_locked` 表示应用锁已启用（解锁后的加密工作区也为 true），不是锁屏；
    /// 不能拿它当导入门禁，否则加密工作区永远无法导入词库。
    #[test]
    fn encrypted_unlocked_workspace_can_start_vocabulary_import() {
        let dir = tempfile::tempdir().unwrap();
        crate::vault::clear_key_handle();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));

        let mut app = crate::app::management_samples::fixture();
        app.vault_locked = true;
        assert!(
            app.start_vocabulary_import_session(
                egui::Context::default(),
                vec![memory_source("词库.xlsx", sample_workbook_bytes())],
            ),
            "解锁后的加密工作区应允许导入"
        );
        assert!(
            !app.start_vocabulary_import_session(
                egui::Context::default(),
                vec![memory_source("词库2.xlsx", sample_workbook_bytes())],
            ),
            "已有导入在跑时应拒绝第二个导入"
        );
        assert_eq!(app.import_sessions.len(), 1);
        drive_import_test(&mut app, 15_000, |_| None);

        storage::set_test_config_dir(None);
    }

    #[test]
    fn vocabulary_import_rejects_a_changed_slot() {
        use crate::storage::DataSlot;
        let mut app = crate::app::management_samples::fixture();
        let mut wrong_guard = WorkspaceGuard::capture();
        wrong_guard.slot = if wrong_guard.slot == DataSlot::Real {
            DataSlot::Decoy
        } else {
            DataSlot::Real
        };
        assert!(!app.start_vocabulary_import_session_with_guard(
            egui::Context::default(),
            vec![memory_source("词库.xlsx", sample_workbook_bytes())],
            wrong_guard,
        ));
        assert_eq!(app.import_sessions.len(), 0);
    }

    #[test]
    fn encrypted_workspace_import_persists_a_sealed_config() {
        let dir = tempfile::tempdir().unwrap();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let (_, unlocked) = crate::vault::Vault::create("Test#Valid2026Lock", None, false).unwrap();
        let unlocked = unlocked.unwrap();
        crate::vault::set_key_handle_for_slot(*unlocked.dek, true, storage::DataSlot::Real);

        let mut app = crate::app::management_samples::fixture();
        app.vault_locked = true;
        app.config.vocabulary.clear();
        let report = ImportReport {
            entries: sample_entries(),
            conflicts: Vec::new(),
        };
        assert!(app.apply_vocabulary_workbook("测试.xlsx", Ok(report)));
        assert!(
            app.status.starts_with("已从"),
            "加密工作区导入应成功：{}",
            app.status
        );
        assert_eq!(app.config.vocabulary.len(), 2);
        let raw = std::fs::read(storage::config_path().unwrap()).unwrap();
        assert!(crate::vault::is_sealed_file(&raw), "配置应写成密文");
        let (loaded, _) = storage::load().unwrap();
        assert_eq!(loaded.vocabulary.len(), 2);

        crate::vault::clear_key_handle();
        storage::set_test_config_dir(None);
    }

    #[test]
    fn plain_vocabulary_workbook_imports_via_import_session_and_saves_config() {
        let dir = tempfile::tempdir().unwrap();
        crate::vault::clear_key_handle();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));

        let mut app = crate::app::management_samples::fixture();
        app.config.vocabulary.clear();
        assert!(app.start_vocabulary_import_session(
            egui::Context::default(),
            vec![memory_source("明文词库.xlsx", sample_workbook_bytes())],
        ));
        assert!(app.has_import_session_tag(VOCABULARY_IMPORT_TAG));
        drive_import_test(&mut app, 15_000, |_| panic!("明文词库导入不应弹出密码框"));

        assert!(
            !app.has_import_session_tag(VOCABULARY_IMPORT_TAG),
            "会话结束后应释放业务标签"
        );
        assert!(app.status.starts_with("已从"), "{}", app.status);
        assert_eq!(app.config.vocabulary.len(), 2);
        let (loaded, _) = storage::load().unwrap();
        assert_eq!(loaded.vocabulary.len(), 2, "合并结果应已落盘 staged config");

        storage::set_test_config_dir(None);
    }

    #[test]
    fn encrypted_agile_vocabulary_import_retries_wrong_password_via_unified_prompt() {
        const PW: &str = "Vocab#Workbook2026";
        let dir = tempfile::tempdir().unwrap();
        crate::vault::clear_key_handle();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));

        let encrypted = crate::export::protection::encrypt_office(&sample_workbook_bytes(), PW)
            .expect("应能生成原生 Office Agile 加密 xlsx");
        let mut app = crate::app::management_samples::fixture();
        app.config.vocabulary.clear();
        assert!(app.start_vocabulary_import_session(
            egui::Context::default(),
            vec![memory_source("加密词库.xlsx", encrypted)],
        ));

        let mut prompt_titles = Vec::new();
        drive_import_test(&mut app, 30_000, |title| {
            prompt_titles.push(title.to_owned());
            if prompt_titles.len() == 1 {
                Some("Wrong#Password000".to_owned())
            } else {
                Some(PW.to_owned())
            }
        });

        assert_eq!(
            prompt_titles.len(),
            2,
            "应先试错密码再输对密码，实际：{prompt_titles:?}"
        );
        assert!(
            prompt_titles
                .iter()
                .all(|t| t.contains("导入标准词库") && t.contains("工作簿密码")),
            "应使用统一导入密码框标题：{prompt_titles:?}"
        );
        assert!(!app.has_import_session_tag(VOCABULARY_IMPORT_TAG));
        assert!(app.status.starts_with("已从"), "{}", app.status);
        assert_eq!(app.config.vocabulary.len(), 2);
        let (loaded, _) = storage::load().unwrap();
        assert_eq!(loaded.vocabulary.len(), 2);

        storage::set_test_config_dir(None);
    }

    #[test]
    fn invalid_workbook_business_error_never_triggers_password_retry() {
        let dir = tempfile::tempdir().unwrap();
        crate::vault::clear_key_handle();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));

        let mut app = crate::app::management_samples::fixture();
        app.config.vocabulary.clear();
        assert!(app.start_vocabulary_import_session(
            egui::Context::default(),
            vec![memory_source(
                "坏文件.xlsx",
                b"this is not an xlsx zip".to_vec()
            )],
        ));
        drive_import_test(&mut app, 15_000, |_| panic!("格式错误不应弹密码框重试"));

        assert!(!app.has_import_session_tag(VOCABULARY_IMPORT_TAG));
        assert!(app.status.contains("词库导入失败"), "{}", app.status);
        assert!(app.vocabulary_import_conflicts.is_none());

        storage::set_test_config_dir(None);
    }

    #[test]
    fn changed_workspace_guard_drops_late_vocabulary_import_without_commit() {
        let dir = tempfile::tempdir().unwrap();
        crate::vault::clear_key_handle();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));

        let mut app = crate::app::management_samples::fixture();
        app.config.vocabulary.clear();
        let mut wrong_guard = WorkspaceGuard::capture();
        wrong_guard.slot = if wrong_guard.slot == DataSlot::Real {
            DataSlot::Decoy
        } else {
            DataSlot::Real
        };
        let session = build_vocabulary_import_session(
            egui::Context::default(),
            wrong_guard,
            vec![memory_source("迟到词库.xlsx", sample_workbook_bytes())],
            Vec::new(),
        );
        app.start_import_session(session);
        app.poll_import_sessions(&egui::Context::default());

        assert!(!app.import_sessions_active());
        assert!(
            !app.has_import_session_tag(VOCABULARY_IMPORT_TAG),
            "结束后业务标签应释放"
        );
        assert!(app.config.vocabulary.is_empty(), "工作区已变不得写入新词库");
        assert!(app.status.contains("工作区已切换或锁定"), "{}", app.status);

        storage::set_test_config_dir(None);
    }
}
