//! 选择文档交付介质。后台仅将内存中的成品交给选定的刻录后端。
use std::sync::mpsc::{self, Receiver};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::GongwenApp;
use super::output_guard::OutputAction;
use crate::draft_page::{DocKey, ExportKind};
use crate::modal::{self, Dismiss};
use crate::models::ExportSelection;
use crate::vault::KeyHandle;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Medium {
    Is903(crate::is903_writer::Target),
    Optical(crate::optical_burn::Drive),
}

pub(crate) struct BurnReport {
    pub(crate) file_count: usize,
    pub(crate) renamed: Vec<(String, String)>,
}

impl BurnReport {
    pub(crate) fn renamed_note(&self) -> String {
        if self.renamed.is_empty() {
            return String::new();
        }
        let pairs = self
            .renamed
            .iter()
            .map(|(original, written)| format!("{original} → {written}"))
            .collect::<Vec<_>>()
            .join("、");
        format!("；自动重命名：{pairs}")
    }
}

impl Medium {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Is903(target) => format!("IS903 虚拟光盘 · {} · {}", target.serial, target.disk),
            Self::Optical(drive) => format!("实体光盘 · {}", drive.label()),
        }
    }

    pub(crate) fn burn_files(
        &self,
        key: &KeyHandle,
        files: std::collections::BTreeMap<String, Vec<u8>>,
    ) -> Result<BurnReport> {
        let authorize = || require_workspace(key);
        authorize()?;
        match self {
            Self::Is903(target) => {
                let built = crate::optical_image::build_merged(Default::default(), files)?;
                crate::is903_writer::write_iso(target, &built.image, || {
                    authorize()?;
                    super::export_devices::require_approved(key, target)
                })?;
                Ok(BurnReport {
                    file_count: built.file_count,
                    renamed: built
                        .renamed
                        .into_iter()
                        .map(|item| (item.original, item.written))
                        .collect(),
                })
            }
            Self::Optical(drive) => {
                let existing = crate::optical_burn::read_existing(drive)?;
                let built =
                    crate::optical_image::build_merged_at(drive.next_lba(), existing, files)?;
                crate::optical_burn::burn(drive, &built.image, authorize)?;
                Ok(BurnReport {
                    file_count: built.file_count,
                    renamed: built
                        .renamed
                        .into_iter()
                        .map(|item| (item.original, item.written))
                        .collect(),
                })
            }
        }
    }
}

pub(crate) fn require_workspace(key: &KeyHandle) -> Result<()> {
    ensure!(!crate::storage::writes_blocked(), "工作区正在锁定或切换");
    let current = crate::vault::key_handle().context("工作区已锁定")?;
    ensure!(current.same_unlock(key), "工作区已变化");
    Ok(())
}

#[derive(Default)]
struct MediaScan {
    devices: Vec<Medium>,
    notices: Vec<String>,
}

type BurnAction = Box<dyn FnOnce(&mut GongwenApp, Medium, KeyHandle, egui::Context)>;

pub(super) struct Chooser {
    key: KeyHandle,
    operation: String,
    file_label: &'static str,
    /// 本次文档出口涉及的密级；`None` 表示密级无从判断，一律按涉密处理。
    markings: Option<Vec<String>>,
    /// 明文出口完成后还会立刻用系统程序打开：把打开风险并入同一次明文确认。
    plaintext_external_open: bool,
    file: OutputAction,
    burn: BurnAction,
    chosen: Option<Medium>,
    scan: Option<Receiver<MediaScan>>,
    media: MediaScan,
}

fn start_scan(ctx: &egui::Context, key: Option<KeyHandle>) -> Receiver<MediaScan> {
    let ctx = ctx.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut scan = MediaScan::default();
        match key
            .as_ref()
            .context("工作区已锁定")
            .and_then(super::export_devices::approved_targets)
        {
            Ok(targets) if targets.is_empty() => scan
                .notices
                .push("未检测到已认证的 IS903。请在「设置 → 导出」认证设备。".into()),
            Ok(targets) => scan.devices.extend(targets.into_iter().map(Medium::Is903)),
            Err(error) => scan.notices.push(format!("IS903：{error:#}")),
        }
        match crate::optical_burn::scan() {
            Ok(drives) if drives.is_empty() => scan
                .notices
                .push("未检测到可刻录的空白或可追加光盘。".into()),
            Ok(drives) => scan.devices.extend(drives.into_iter().map(Medium::Optical)),
            Err(error) => scan.notices.push(format!("实体光盘：{error:#}")),
        }
        let _ = sender.send(scan);
        ctx.request_repaint();
    });
    receiver
}

/// 交付方式对话框里文件按钮的文案：整批都不涉密就照实写明文。
pub(super) fn delivery_file_label(markings: Option<&[String]>) -> &'static str {
    if markings.is_some_and(|markings| {
        !markings
            .iter()
            .any(|marking| crate::export::protection::marking_requires_password(marking))
    }) {
        "明文导出文件…"
    } else {
        "导出密码加密文件…"
    }
}

impl GongwenApp {
    pub(super) fn choose_draft_delivery(
        &mut self,
        ctx: &egui::Context,
        document: DocKey,
        selection: ExportSelection,
        open: Option<ExportKind>,
        copy: Option<OutputAction>,
    ) {
        // 按稿件实际生效的密级判定：研究报告看 research.security，其它文种看
        // profile.security_level。公开、内部或未标密时不加密，按钮照实写成明文。
        let markings = self
            .doc_index_of_key(document)
            .map(|index| vec![self.docs[index].draft.security_marking().0.to_owned()]);
        // Word / WPS / 明文 OFD 导完会自动交给系统程序打开；明文出口在第一次确认里
        // 就把外部打开的风险一起说明，成品打开时不再弹第二次确认。
        let plaintext_external_open = open.is_some_and(|kind| {
            matches!(kind, ExportKind::Word | ExportKind::Wps | ExportKind::Ofd)
        }) && markings.as_ref().is_some_and(|markings| {
            !markings
                .iter()
                .any(|marking| crate::export::protection::marking_requires_password(marking))
        });
        let file_selection = selection.clone();
        let file = copy.unwrap_or_else(|| {
            Box::new(move |app| {
                if let Some(index) = app.doc_index_of_key(document) {
                    let credential = app.export_credential();
                    app.draft_page_at(index).start_confirmed_export(
                        file_selection,
                        open,
                        false,
                        plaintext_external_open,
                        credential,
                    );
                }
            })
        });
        let operation = if selection.referenced_vocabulary {
            "导出当前稿件，并附引用词库 Excel"
        } else {
            "导出当前稿件"
        };
        let file_label = delivery_file_label(markings.as_deref());
        self.choose_document_delivery(
            ctx,
            file_label,
            markings.map(|markings| (markings, plaintext_external_open)),
            operation.into(),
            file,
            move |app, medium, key, ctx| {
                let Some(index) = app.doc_index_of_key(document) else {
                    app.status = "稿件已关闭，已取消刻录。".into();
                    return;
                };
                app.draft_page_at(index)
                    .start_media_export(selection, medium, key, ctx);
            },
        );
    }

    /// `markings` 为稿件密级与「明文完成后是否自动外部打开」的组合；`None` 表示
    /// 密级无从判断，按涉密处理。
    pub(super) fn choose_document_delivery(
        &mut self,
        ctx: &egui::Context,
        file_label: &'static str,
        markings: Option<(Vec<String>, bool)>,
        operation: String,
        file: OutputAction,
        burn: impl FnOnce(&mut Self, Medium, KeyHandle, egui::Context) + 'static,
    ) {
        if self.media_export.is_some()
            || self.pending_output.is_some()
            || self.pending_export_password.is_some()
        {
            self.status = "请先处理当前的导出请求。".into();
            return;
        }
        let Some(key) = crate::vault::key_handle() else {
            self.status = "当前已锁定，已取消导出。".into();
            return;
        };
        let (markings, plaintext_external_open) = match markings {
            Some((markings, external_open)) => (Some(markings), external_open),
            None => (None, false),
        };
        self.media_export = Some(Chooser {
            scan: Some(start_scan(ctx, crate::vault::key_handle())),
            key,
            operation,
            file_label,
            markings,
            plaintext_external_open,
            file,
            burn: Box::new(burn),
            chosen: None,
            media: MediaScan::default(),
        });
    }

    pub(super) fn media_export_window(&mut self, ctx: &egui::Context) {
        let Some(chooser) = self.media_export.as_mut() else {
            return;
        };
        if require_workspace(&chooser.key).is_err() {
            self.media_export = None;
            self.status = "工作区已变化，已取消导出。".into();
            return;
        }
        if let Some(scan) = &chooser.scan {
            match scan.try_recv() {
                Ok(media) => {
                    chooser.media = media;
                    chooser.scan = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    chooser.media.notices.push("介质检测任务已退出。".into());
                    chooser.scan = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut cancel = false;
        let mut encrypted = false;
        let mut confirmed = false;
        let response = modal::dialog(
            ctx,
            egui::Id::unique("document_delivery"),
            "选择交付方式",
            540.0,
            Dismiss::EscOnly,
            |ui| {
                ui.label(&chooser.operation);
                encrypted = ui.button(chooser.file_label).clicked();
                ui.separator();
                ui.strong("刻录明文");
                ui.weak("获得介质的人可以读取并复制其内容。写入 IS903 会覆盖原光盘内容；实体光盘已有数据时会保留旧文件，同名新文件自动重命名，支持的刻录机写入后保持可追加状态。刻录完成前请保持所选介质插入。");
                ui.horizontal(|ui| {
                    if chooser.scan.is_some() {
                        ui.spinner();
                        ui.label("正在检测介质…");
                    } else if ui.button("重新检测").clicked() {
                        chooser.chosen = None;
                        chooser.media = MediaScan::default();
                        chooser.scan = Some(start_scan(ctx, crate::vault::key_handle()));
                    }
                });
                for notice in &chooser.media.notices {
                    ui.weak(notice);
                }
                for medium in &chooser.media.devices {
                    let selected = chooser.chosen.as_ref() == Some(medium);
                    if ui.selectable_label(selected, medium.label()).clicked() {
                        chooser.chosen = Some(medium.clone());
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    cancel = ui.button("取消").clicked();
                    confirmed = ui
                        .add_enabled(chooser.chosen.is_some(), egui::Button::new("确认刻录"))
                        .clicked();
                });
            },
        );
        if cancel || response.dismissed {
            self.media_export = None;
            self.status = "已取消导出。".into();
        } else if encrypted || confirmed {
            let Some(chooser) = self.media_export.take() else {
                return;
            };
            if encrypted {
                let plaintext_external_open = chooser.plaintext_external_open;
                match chooser.markings.as_deref() {
                    Some(markings) if plaintext_external_open => self
                        .request_document_output_for_external_open(
                            markings.iter().map(String::as_str),
                            chooser.operation,
                            chooser.file,
                        ),
                    Some(markings) => self.request_document_output_for(
                        markings.iter().map(String::as_str),
                        chooser.operation,
                        chooser.file,
                    ),
                    None => self.request_document_output(chooser.operation, chooser.file),
                }
            } else if let Some(target) = chooser.chosen {
                if self.any_busy() {
                    self.status = "请等待当前任务结束后再刻录。".into();
                    return;
                }
                (chooser.burn)(self, target, chooser.key, ctx.clone());
            }
        }
    }
}
