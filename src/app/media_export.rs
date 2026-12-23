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
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Is903(target) => format!("IS903 虚拟光盘 · {} · {}", target.serial, target.disk),
            Self::Optical(drive) => format!("实体光盘 · {}", drive.label()),
        }
    }

    /// 统一导出会话专用：只接受经 `seal_batch` 封装或许可校验过的批次。
    pub(crate) fn burn_sealed(
        &self,
        key: &KeyHandle,
        batch: crate::export::pipeline::seal::SealedBatch,
    ) -> Result<BurnReport> {
        require_workspace(key)?;
        self.burn_files(key, batch.into_files())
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
                let report = crate::optical_burn::append_files(drive, files, authorize)?;
                Ok(BurnReport {
                    file_count: report.file_count,
                    renamed: report.renamed,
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
pub(crate) struct MediaScan {
    pub(crate) devices: Vec<Medium>,
    pub(crate) notices: Vec<String>,
}

/// 刻录是否允许在介质上保留密码加密：起草页既有口径是刻录明文；
/// 稿件管理 PDF 刻录允许默认加密、也可勾选不加密。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BurnMode {
    PlaintextOnly,
    OptionalEncryption,
}

pub(super) struct DeliveryOptions {
    pub file_label: &'static str,
    pub burn_mode: BurnMode,
    /// 文件出口自行弹密码框（如稿件批量 PDF 的 7z），不再走导出密码门禁。
    pub file_manages_own_password: bool,
}

impl Default for DeliveryOptions {
    fn default() -> Self {
        Self {
            file_label: "导出密码加密文件…",
            burn_mode: BurnMode::PlaintextOnly,
            file_manages_own_password: false,
        }
    }
}

/// 刻录回调的 `bool` 参数为 `true` 表示先用导出密码加密成品再刻录，`false` 表示明文刻录。
type BurnAction = Box<dyn FnOnce(&mut GongwenApp, Medium, KeyHandle, bool, egui::Context)>;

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
    burn_mode: BurnMode,
    /// `BurnMode::OptionalEncryption` 下用户勾选「不加密」的状态，默认加密。
    burn_plaintext: bool,
    file_manages_own_password: bool,
    chosen: Option<Medium>,
    scan: Option<Receiver<MediaScan>>,
    media: MediaScan,
}

pub(crate) fn start_scan(ctx: &egui::Context, key: Option<KeyHandle>) -> Receiver<MediaScan> {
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

impl Chooser {
    /// 本次「确认刻录」是否先按导出密码加密成品；明文专用模式恒为 false。
    fn burn_encrypts(&self) -> bool {
        matches!(self.burn_mode, BurnMode::OptionalEncryption) && !self.burn_plaintext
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
            markings.map(|markings| (markings, plaintext_external_open)),
            operation.into(),
            file,
            move |app, medium, key, _encrypt, ctx| {
                let Some(index) = app.doc_index_of_key(document) else {
                    app.status = "稿件已关闭，已取消刻录。".into();
                    return;
                };
                app.draft_page_at(index)
                    .start_media_export(selection, medium, key, ctx);
            },
            DeliveryOptions {
                file_label,
                ..DeliveryOptions::default()
            },
        );
    }

    /// `markings` 为稿件密级与「明文完成后是否自动外部打开」的组合；`None` 表示
    /// 密级无从判断，按涉密处理。
    pub(super) fn choose_document_delivery(
        &mut self,
        ctx: &egui::Context,
        markings: Option<(Vec<String>, bool)>,
        operation: String,
        file: OutputAction,
        burn: impl FnOnce(&mut Self, Medium, KeyHandle, bool, egui::Context) + 'static,
        options: DeliveryOptions,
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
            file_label: options.file_label,
            markings,
            plaintext_external_open,
            file,
            burn: Box::new(burn),
            burn_mode: options.burn_mode,
            burn_plaintext: false,
            file_manages_own_password: options.file_manages_own_password,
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
                match chooser.burn_mode {
                    BurnMode::PlaintextOnly => {
                        ui.strong("刻录明文");
                        ui.weak("获得介质的人可以读取并复制其内容。写入 IS903 会覆盖原光盘内容；实体光盘会自动识别已有数据为 ISO 9660 / Joliet 或 UDF 并继续追加（UDF 追加目前支持 Windows），同名新文件自动重命名，支持的刻录机写入后保持可追加状态。刻录完成前请保持所选介质插入。");
                    }
                    BurnMode::OptionalEncryption => {
                        ui.strong("刻录到光盘 / IS903");
                        ui.checkbox(
                            &mut chooser.burn_plaintext,
                            "不加密（介质上保存可直接打开的明文 PDF）",
                        );
                        if chooser.burn_plaintext {
                            ui.weak("明文刻录：获得介质的人无需密码即可读取并复制全部 PDF。写入 IS903 会覆盖原光盘内容；实体光盘支持继续追加（UDF 追加目前支持 Windows），同名新文件自动重命名。刻录完成前请保持所选介质插入。");
                        } else {
                            ui.weak("加密刻录：先用导出密码加密每份 PDF（保留 .pdf 后缀，阅读时输入导出密码）再写入介质。写入 IS903 会覆盖原光盘内容；实体光盘支持继续追加（UDF 追加目前支持 Windows），同名新文件自动重命名。刻录完成前请保持所选介质插入。");
                        }
                    }
                }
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
                    let burn_label = match chooser.burn_mode {
                        BurnMode::PlaintextOnly => "确认刻录",
                        BurnMode::OptionalEncryption if chooser.burn_plaintext => "明文刻录",
                        BurnMode::OptionalEncryption => "加密刻录",
                    };
                    confirmed = ui
                        .add_enabled(chooser.chosen.is_some(), egui::Button::new(burn_label))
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
            let burn_encrypts = chooser.burn_encrypts();
            if encrypted {
                if chooser.file_manages_own_password {
                    (chooser.file)(self);
                } else {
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
                }
            } else if let Some(target) = chooser.chosen {
                if self.any_busy() {
                    self.status = "请等待当前任务结束后再刻录。".into();
                    return;
                }
                if burn_encrypts {
                    // 加密刻录必须经过导出密码门禁：已保存直接用，缺密码先补设；
                    // 一次性密码在回调里通过 app.export_credential() 读取。
                    let wake = ctx.clone();
                    self.request_document_output(chooser.operation, move |app| {
                        (chooser.burn)(app, target, chooser.key, true, wake);
                    });
                } else {
                    (chooser.burn)(self, target, chooser.key, false, ctx.clone());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::protection::ExportPolicy;
    use crate::storage;
    use crate::test_support::harness_ui_state;
    use egui_kittest::kittest::Queryable;

    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            crate::vault::clear_key_handle();
            storage::set_test_config_dir(None);
        }
    }

    fn encrypted_app(with_password: bool) -> (GongwenApp, tempfile::TempDir, Reset) {
        let dir = tempfile::tempdir().unwrap();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        crate::vault::set_key_handle([29; 32], true);
        if with_password {
            ExportPolicy {
                enabled: true,
                password: "Jade!River7Cloud".into(),
            }
            .save(&crate::vault::key_handle().unwrap())
            .unwrap();
        }
        (crate::app::management_samples::fixture(), dir, Reset)
    }

    #[test]
    fn optional_encryption_defaults_to_encrypted_and_checkbox_opts_out() {
        let (mut app, _dir, _reset) = encrypted_app(true);
        let ctx = egui::Context::default();
        app.choose_document_delivery(
            &ctx,
            None,
            "测试刻录".into(),
            Box::new(|_| {}),
            |_, _, _, _, _| {},
            DeliveryOptions {
                file_label: "导出加密 7z 包…",
                burn_mode: BurnMode::OptionalEncryption,
                file_manages_own_password: true,
            },
        );
        // 关掉后台介质扫描接收器，避免进度环让固定步数的测试不稳定。
        app.media_export.as_mut().unwrap().scan = None;
        assert!(app.media_export.as_ref().unwrap().burn_encrypts());

        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.media_export_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness
                .get_by_label("不加密（介质上保存可直接打开的明文 PDF）")
                .click();
            harness.run_steps(2);
        }
        assert!(app.media_export.as_ref().unwrap().burn_plaintext);
        assert!(!app.media_export.as_ref().unwrap().burn_encrypts());
        assert!(app.media_export.is_some());
        app.media_export = None;
    }

    #[test]
    fn own_password_file_button_skips_export_password_prompt() {
        let (mut app, _dir, _reset) = encrypted_app(false);
        let ctx = egui::Context::default();
        app.choose_document_delivery(
            &ctx,
            None,
            "测试导出".into(),
            Box::new(|app| app.status = "已打开 7z 密码框".into()),
            |_, _, _, _, _| {},
            DeliveryOptions {
                file_label: "导出加密 7z 包…",
                burn_mode: BurnMode::OptionalEncryption,
                file_manages_own_password: true,
            },
        );
        app.media_export.as_mut().unwrap().scan = None;
        {
            let mut harness = harness_ui_state(
                |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.media_export_window(ui.ctx()),
                &mut app,
            );
            harness.run_steps(2);
            harness.get_by_label("导出加密 7z 包…").click();
            harness.run_steps(2);
        }
        assert_eq!(app.status, "已打开 7z 密码框");
        assert!(app.pending_export_password.is_none());
        assert!(app.pending_output.is_none());
        assert!(app.media_export.is_none());
    }

    #[test]
    fn plaintext_only_mode_keeps_draft_delivery_labels_and_never_encrypts() {
        let (mut app, _dir, _reset) = encrypted_app(true);
        let ctx = egui::Context::default();
        app.choose_document_delivery(
            &ctx,
            None,
            "测试起草页刻录".into(),
            Box::new(|_| {}),
            |_, _, _, _, _| {},
            DeliveryOptions::default(),
        );
        {
            let chooser = app.media_export.as_mut().unwrap();
            chooser.scan = None;
            chooser.burn_plaintext = true;
            assert!(!chooser.burn_encrypts(), "明文专用模式不得加密刻录");
        }
        let mut harness = harness_ui_state(
            |ui: &mut egui::Ui, app: &mut &mut GongwenApp| app.media_export_window(ui.ctx()),
            &mut app,
        );
        harness.run_steps(2);
        assert!(harness.query_by_label("刻录明文").is_some());
        assert!(harness.query_by_label("确认刻录").is_some());
        drop(harness);
        app.media_export = None;
    }

    #[test]
    #[ignore = "渲染介质交付弹窗样张到 tmp/，供人工目视检查"]
    fn optional_encryption_delivery_snapshot() {
        let (mut app, _dir, _reset) = encrypted_app(true);
        let size = egui::vec2(720.0, 520.0);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        for (name, plaintext) in [
            ("media-delivery-encrypted", false),
            ("media-delivery-plaintext", true),
        ] {
            app.media_export = None;
            let ctx = egui::Context::default();
            crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
            crate::theme::configure_icons(&ctx);
            crate::theme::configure_style(&ctx);
            ctx.set_pixels_per_point(1.0);
            app.choose_document_delivery(
                &ctx,
                None,
                "导出 3 篇稿件的 PDF".into(),
                Box::new(|_| {}),
                |_, _, _, _, _| {},
                DeliveryOptions {
                    file_label: "导出加密 7z 包…",
                    burn_mode: BurnMode::OptionalEncryption,
                    file_manages_own_password: true,
                },
            );
            {
                let chooser = app.media_export.as_mut().unwrap();
                chooser.scan = None;
                chooser.burn_plaintext = plaintext;
                chooser.media.notices = vec![
                    "未检测到已认证的 IS903。请在「设置 → 导出」认证设备。".into(),
                    "未检测到可刻录的空白或可追加光盘。".into(),
                ];
            }
            let mut canvas = crate::ui_snapshot::Canvas::default();
            for _ in 0..30 {
                let mut output = ctx.run_ui(raw.clone(), |ui| {
                    ui.heading("稿件管理");
                    app.media_export_window(ui.ctx());
                });
                canvas.absorb(&mut output.textures_delta);
            }
            let mut output = ctx.run_ui(raw.clone(), |ui| {
                ui.heading("稿件管理");
                app.media_export_window(ui.ctx());
            });
            canvas.absorb(&mut output.textures_delta);
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tmp")
                .join(format!("{name}.png"));
            canvas.render(&ctx, output, size, crate::theme::canvas(), &path);
        }
        app.media_export = None;
    }
}
