//! 输入法词表页交给应用层的事：同步词表，以及统一导出会话与文件对话框的导入导出。

use super::export_flow::{DestinationOffer, ExportRequest, SealOffer};
use super::file_dialog::FileDialogSpec;
use super::lexicon_jobs::{
    InboundDone, InboundExtract, deliver_main, pick_main_table_from_entries, start_inbound_decrypt,
};
use super::{GongwenApp, WorkerResult};
use crate::export::pipeline::inbound::{InboundLimits, is_7z, read_7z_entries};
use crate::export::pipeline::policy::Sensitivity;
use crate::export::pipeline::seal::SealMode;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};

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

/// 从个人备份 7z 条目里挑出唯一的 `.json` 备份文件。
fn pick_json_backup_from_entries(entries: BTreeMap<String, Vec<u8>>) -> anyhow::Result<Vec<u8>> {
    let mut matches: Vec<Vec<u8>> = entries
        .into_iter()
        .filter(|(name, _)| name.to_ascii_lowercase().ends_with(".json"))
        .map(|(_, bytes)| bytes)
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
                        let sender = app.sender.clone();
                        app.status = "正在读取词表…".into();
                        std::thread::spawn(move || {
                            let bytes = match crate::file_limits::read_bytes(
                                &path,
                                crate::file_limits::MAX_TEXT_BYTES,
                                "输入法词表",
                            ) {
                                Ok(bytes) => bytes,
                                Err(error) => {
                                    deliver_main(&sender, &ctx, move |app| {
                                        app.status = format!("读取词表失败：{error}");
                                    });
                                    return;
                                }
                            };
                            if is_7z(&bytes) {
                                let extract: InboundExtract<(String, Vec<u8>)> = Arc::new(
                                    |bytes: &[u8], password: &str| {
                                        let entries = read_7z_entries(
                                            bytes,
                                            password,
                                            &InboundLimits::default(),
                                        )?;
                                        pick_main_table_from_entries(entries)
                                    },
                                );
                                let on_done: InboundDone<(String, Vec<u8>)> = Arc::new(
                                    Mutex::new(Some(
                                        Box::new(
                                            move |app: &mut GongwenApp,
                                                  (name, bytes): (String, Vec<u8>)| {
                                                let text = String::from_utf8_lossy(&bytes)
                                                    .into_owned();
                                                app.ime.stage_import_text(&text, name, four);
                                            },
                                        )
                                            as Box<
                                                dyn FnOnce(&mut GongwenApp, (String, Vec<u8>)) + Send,
                                            >,
                                    )),
                                );
                                start_inbound_decrypt(
                                    sender,
                                    ctx,
                                    bytes.into(),
                                    "输入词表压缩包密码".into(),
                                    "可直接导入本软件导出的密码 7z 词表（自动跳过其中的重码报告）。".into(),
                                    extract,
                                    on_done,
                                );
                            } else {
                                deliver_main(&sender, &ctx, move |app| {
                                    app.ime.stage_import_from(&path, four);
                                });
                            }
                        });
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
                        let sender: mpsc::Sender<WorkerResult> = app.sender.clone();
                        app.status = "正在读取个人备份…".into();
                        std::thread::spawn(move || {
                            let bytes = match crate::file_limits::read_bytes(
                                &path,
                                crate::file_limits::MAX_TEXT_BYTES,
                                "个人词表备份",
                            ) {
                                Ok(bytes) => bytes,
                                Err(error) => {
                                    deliver_main(&sender, &ctx, move |app| {
                                        app.status = format!("备份读取失败：{error}");
                                    });
                                    return;
                                }
                            };
                            if is_7z(&bytes) {
                                let extract: InboundExtract<Vec<u8>> =
                                    Arc::new(|bytes: &[u8], password: &str| {
                                        let entries = read_7z_entries(
                                            bytes,
                                            password,
                                            &InboundLimits::default(),
                                        )?;
                                        pick_json_backup_from_entries(entries)
                                    });
                                let on_done: InboundDone<Vec<u8>> = Arc::new(Mutex::new(Some(
                                    Box::new(|app: &mut GongwenApp, bytes: Vec<u8>| {
                                        app.ime.stage_backup_bytes(&bytes);
                                    })
                                        as Box<dyn FnOnce(&mut GongwenApp, Vec<u8>) + Send>,
                                )));
                                start_inbound_decrypt(
                                    sender,
                                    ctx,
                                    bytes.into(),
                                    "输入个人备份压缩包密码".into(),
                                    "可直接导入本软件导出的密码 7z 个人备份。".into(),
                                    extract,
                                    on_done,
                                );
                            } else {
                                deliver_main(&sender, &ctx, move |app| {
                                    app.ime.stage_backup_from(&path);
                                });
                            }
                        });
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
        let mut entries = BTreeMap::new();
        entries.insert("说明.txt".into(), b"note".to_vec());
        assert!(pick_json_backup_from_entries(entries.clone()).is_err());
        entries.insert("个人备份.json".into(), b"{}".to_vec());
        assert_eq!(
            pick_json_backup_from_entries(entries.clone()).unwrap(),
            b"{}".to_vec()
        );
        entries.insert("副本.json".into(), b"{}".to_vec());
        assert!(pick_json_backup_from_entries(entries).is_err());
    }
}
