//! 输入法词表页交给应用层的事：同步词表，以及统一导出会话与文件对话框的导入导出。

use super::GongwenApp;
use super::export_flow::{DestinationOffer, ExportRequest, SealOffer};
use super::file_dialog::FileDialogSpec;
use super::import_flow::{CredentialPolicy, DecodedBody, ImportSession, ImportSource};
use super::lexicon_jobs::pick_main_table_from_entries;
use crate::export::pipeline::policy::Sensitivity;
use crate::export::pipeline::seal::SealMode;
use crate::import::{ImportFailure, InboundBudget};

fn text_export_request(title: &str, file_name: &'static str, text: String) -> ExportRequest {
    let file_stem = file_name.trim_end_matches(".txt").to_owned();
    ExportRequest {
        native_ext: "txt",
        expected_single: true,
        seal_offer: SealOffer::Choose {
            default: SealMode::Archive7z,
            allow_native: false,
            allow_archive7z: true,
        },
        destination_offer: DestinationOffer::Local,
        ..ExportRequest::new(
            title,
            format!("{title}（默认密码 7z 包，也可选明文 txt）"),
            Sensitivity::AuxiliarySensitive,
            file_stem,
        )
    }
    .with_memory_job(move |_input, _progress| Ok(vec![(file_name.to_owned(), text.into_bytes())]))
}

fn json_export_request(
    title: &str,
    file_name: &'static str,
    value: &impl serde::Serialize,
) -> anyhow::Result<ExportRequest> {
    let bytes = serde_json::to_vec_pretty(value)?;
    let file_stem = file_name.trim_end_matches(".json").to_owned();
    Ok(ExportRequest {
        native_ext: "json",
        expected_single: true,
        seal_offer: SealOffer::Choose {
            default: SealMode::Archive7z,
            allow_native: false,
            allow_archive7z: true,
        },
        destination_offer: DestinationOffer::Local,
        ..ExportRequest::new(
            title,
            format!("{title}（默认密码 7z 包，也可选明文 json）"),
            Sensitivity::AuxiliarySensitive,
            file_stem,
        )
    }
    .with_memory_job(move |_input, _progress| Ok(vec![(file_name.to_owned(), bytes)])))
}

/// 词表导入预算：单条目与明文文件上限均为 `MAX_TEXT_BYTES`（64 MiB），总解压 128 MiB
/// （主码表 + 重码报告两份），保证 33 MB 这类明文能导、压缩成 7z 后也能导回。
fn word_table_budget() -> InboundBudget {
    InboundBudget::text_table().with_max_file_bytes(crate::file_limits::MAX_TEXT_BYTES)
}

/// 个人备份导入预算：导出端只写一份 `词表输入法-个人备份.json`，上限与明文读取一致。
fn personal_backup_budget() -> InboundBudget {
    InboundBudget::personal_backup().with_max_file_bytes(crate::file_limits::MAX_TEXT_BYTES)
}

/// 从个人备份 7z 条目里挑出唯一的 `.json` 备份文件。
fn pick_json_backup_from_entries(
    entries: Vec<crate::import::ImportEntry>,
) -> anyhow::Result<Vec<u8>> {
    let mut matches: Vec<Vec<u8>> = entries
        .into_iter()
        .filter(|entry| entry.name.to_ascii_lowercase().ends_with(".json"))
        .map(|entry| entry.bytes)
        .collect();
    anyhow::ensure!(
        matches.len() == 1,
        "压缩包里应恰好有一份 .json 个人备份，实际有 {} 份",
        matches.len()
    );
    Ok(matches.remove(0))
}

impl GongwenApp {
    /// 处理输入法词表页登记的动作。
    pub(crate) fn apply_ime_page_action(&mut self, action: crate::ime::PageAction) {
        use crate::ime::PageAction;
        match action {
            PageAction::SyncLexicon => self.sync_lexicon_to_ime(true),
            PageAction::ImportWordTable { four } => {
                self.request_file_with_context(
                    FileDialogSpec::pick_file().filter("词表", &["txt", "tsv", "7z"]),
                    move |app, path, ctx| {
                        let Some(path) = path else {
                            return;
                        };
                        app.status = "正在读取词表…".into();
                        let session = ImportSession::new(
                            ctx,
                            "输入法词表",
                            vec![ImportSource::from(path)],
                            word_table_budget(),
                            CredentialPolicy {
                                label: "压缩包密码".into(),
                                ..Default::default()
                            },
                            |payload| {
                                let name = payload.source_label.clone();
                                match payload.body {
                                    DecodedBody::Archive(entries) => {
                                        let (picked_name, bytes) =
                                            pick_main_table_from_entries(entries)
                                                .map_err(ImportFailure::from_anyhow)?;
                                        Ok((picked_name, crate::text_file::decode(&bytes).0))
                                    }
                                    DecodedBody::Raw(bytes) | DecodedBody::Office(bytes) => {
                                        Ok((name, crate::text_file::decode(&bytes).0))
                                    }
                                }
                            },
                            move |app, (name, text): (String, String), _guard| {
                                app.ime.stage_import_text(&text, name, four);
                                Ok("已解析词表，请在预览确认后导入。".into())
                            },
                        );
                        app.start_import_session(session);
                    },
                );
            }
            PageAction::RestoreWordTableBackup => {
                self.request_file_with_context(
                    FileDialogSpec::pick_file().filter("词表备份", &["json", "7z"]),
                    |app, path, ctx| {
                        let Some(path) = path else {
                            return;
                        };
                        app.status = "正在读取个人备份…".into();
                        let session = ImportSession::new(
                            ctx,
                            "个人词表备份",
                            vec![ImportSource::from(path)],
                            personal_backup_budget(),
                            CredentialPolicy {
                                label: "压缩包密码".into(),
                                ..Default::default()
                            },
                            |payload| match payload.body {
                                DecodedBody::Archive(entries) => {
                                    pick_json_backup_from_entries(entries)
                                        .map_err(ImportFailure::from_anyhow)
                                }
                                DecodedBody::Raw(bytes) | DecodedBody::Office(bytes) => Ok(bytes),
                            },
                            |app, bytes: Vec<u8>, _guard| {
                                app.ime.stage_backup_bytes(&bytes);
                                Ok("已读取个人备份，请在确认框中决定是否恢复。".into())
                            },
                        );
                        app.start_import_session(session);
                    },
                );
            }
            PageAction::ExportWordTable { filtered } => {
                let (title, file_name) = if filtered {
                    ("导出输入法筛选结果词表", "词表输入法-筛选结果.txt")
                } else {
                    ("导出输入法生效词表", "词表输入法-生效词表.txt")
                };
                let text = self.ime.export_word_table_text(filtered);
                let request = text_export_request(title, file_name, text);
                self.open_export_session(&eframe::egui::Context::default(), request);
            }
            PageAction::ExportPersonalSettings => {
                let personal = self.ime.export_personal_snapshot();
                match json_export_request(
                    "导出输入法个人设置",
                    "词表输入法-个人设置.json",
                    &personal,
                ) {
                    Ok(request) => {
                        self.open_export_session(&eframe::egui::Context::default(), request);
                    }
                    Err(error) => {
                        self.status = format!("个人设置序列化失败：{error}");
                    }
                }
            }
            PageAction::ExportFinalWordTable => {
                let text = self.ime.export_word_table_text(false);
                let request =
                    text_export_request("导出输入法最终词表", "词表输入法-最终词表.txt", text);
                self.open_export_session(&eframe::egui::Context::default(), request);
            }
            PageAction::ExportPersonalBackup => {
                let personal = self.ime.export_personal_snapshot();
                match json_export_request(
                    "导出输入法个人备份（词表与设置）",
                    "词表输入法-个人备份.json",
                    &personal,
                ) {
                    Ok(request) => {
                        self.open_export_session(&eframe::egui::Context::default(), request);
                    }
                    Err(error) => {
                        self.status = format!("个人备份序列化失败：{error}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_entry_picker_rejects_missing_or_duplicate_json() {
        let entry = |name: &str, bytes: &[u8]| crate::import::ImportEntry {
            name: name.to_owned(),
            bytes: bytes.to_vec(),
        };
        let note = || vec![entry("说明.txt", b"note")];
        assert!(pick_json_backup_from_entries(note()).is_err());
        let one = vec![entry("说明.txt", b"note"), entry("个人备份.json", b"{}")];
        assert_eq!(pick_json_backup_from_entries(one).unwrap(), b"{}".to_vec());
        let two = vec![entry("个人备份.json", b"{}"), entry("副本.json", b"{}")];
        assert!(pick_json_backup_from_entries(two).is_err());
    }

    #[test]
    fn ime_7z_limits_cover_plain_text_limit_and_companion_report() {
        let word = word_table_budget();
        assert_eq!(word.max_entry_bytes, crate::file_limits::MAX_TEXT_BYTES);
        assert_eq!(word.max_total_bytes, crate::file_limits::MAX_TEXT_BYTES * 2);
        let entries = [
            ("主码表.txt".to_owned(), "code=词\n".as_bytes().to_vec()),
            ("重码报告.txt".to_owned(), "code,1=词\n".as_bytes().to_vec()),
        ];
        let archive = crate::export::pipeline::archive7z::encode_archive_memory(
            entries.into_iter().collect(),
            "pw-123456",
        )
        .unwrap();
        let list = crate::import::read_7z(&archive, "pw-123456", &word).expect("两份条目在预算内");
        assert_eq!(list.len(), 2);
        // 映射为词表挑选器入口同样能跳过重码报告拿到主表。
        assert_eq!(
            pick_main_table_from_entries(list).unwrap().1,
            "code=词\n".as_bytes()
        );

        let backup = personal_backup_budget();
        assert_eq!(backup.max_entry_bytes, crate::file_limits::MAX_TEXT_BYTES);
        assert_eq!(backup.max_total_bytes, crate::file_limits::MAX_TEXT_BYTES);
    }

    #[test]
    fn ime_word_table_7z_and_plain_route_through_import_session() {
        use crate::app::management_samples::fixture;
        let ctx = eframe::egui::Context::default();
        // 加密 7z 词表（含重码报告）密码导入后进入暂存预览。
        let archive = crate::export::pipeline::archive7z::encode_archive_memory(
            vec![
                ("重码报告.txt".to_owned(), b"ab,1=x\n".to_vec()),
                ("主码表.txt".to_owned(), "ab=汉字\n".as_bytes().to_vec()),
            ],
            "ime-pw",
        )
        .unwrap();
        let mut app = fixture();
        let session = ImportSession::new(
            ctx.clone(),
            "测试输入法词表",
            vec![ImportSource::Bytes {
                label: "词表.7z".into(),
                bytes: std::sync::Arc::from(archive),
            }],
            word_table_budget(),
            CredentialPolicy {
                try_saved_password: false,
                label: "压缩包密码".into(),
                ..Default::default()
            },
            |payload| {
                let entries = payload
                    .body
                    .into_archive()
                    .ok_or_else(|| ImportFailure::Business("应为 7z".into()))?;
                pick_main_table_from_entries(entries).map_err(ImportFailure::from_anyhow)
            },
            |_app, (name, bytes): (String, Vec<u8>), _| {
                Ok(format!("{}|{}", name, String::from_utf8_lossy(&bytes)))
            },
        );
        app.start_import_session(session);
        let mut calls = 0;
        crate::app::import_flow::drive_import_test(&mut app, 15000, |_| {
            calls += 1;
            (calls == 1).then(|| "ime-pw".to_owned())
        });
        assert_eq!(calls, 1, "第一次输对密码即应成功，不再重复弹框");
        assert_eq!(app.status, "主码表.txt|ab=汉字\n");
    }
}
