//! 加密工作区向普通文件释放内容前的单次风险确认。
//! 这里只排队，不在确认前创建目录、打开保存框或启动导出线程。

use super::GongwenApp;
use crate::export::protection::{ExportCredential, Protection, SavedExportPassword};
use crate::modal::{self, Dismiss};
use eframe::egui;
use zeroize::Zeroizing;

pub(crate) const CLIPBOARD_WARNING: &str = "此操作会把内容交给系统剪贴板；系统历史记录、跨设备同步或第三方剪贴板工具可能保存副本，不受应用锁保护。锁定或清空当前剪贴板不能保证删除历史副本。";
pub(crate) const PLAINTEXT_WARNING: &str = "此次导出的文件将以明文保存，可能包含正文、图片、附件、人员和单位等敏感信息，不受应用锁或导出密码保护。复制、同步、发送或由其他软件打开后，可能留下无法撤回的副本。请确认保存位置、接收范围及传输方式。";
pub(crate) const DOCUMENT_WARNING: &str = "已选择不加密导出。此次 Word、WPS、PDF、OFD、源码包及随行单据将以普通文件保存，正文、图片、人员、单位和份号等敏感信息不受密码保护。复制、发送或同步后可能导致信息泄露，锁定应用不能撤回文件。请确认保存位置、接收范围与传输方式。";
/// 明文导出后还会立刻交给系统程序打开时，两项风险合并在一次确认里说明，
/// 避免同一个动作连续弹两次标题相同的确认框。
pub(crate) const DOCUMENT_EXTERNAL_OPEN_WARNING: &str = "已选择不加密导出，并在导出完成后用系统程序打开。此次导出的文件将以普通文件保存，正文、图片、附件、人员、单位和份号等敏感信息不受密码保护；阅读器、Office/WPS 还可能生成最近记录、缩略图、恢复文件或交换文件等明文副本。复制、发送或同步后可能导致信息泄露，锁定应用不能撤回文件。请确认保存位置、接收范围与传输方式。";
pub(crate) const PDF_ARCHIVE_WARNING: &str = "当前工作区已启用加密。此次导出的 7z 压缩包由独立密码保护，包内文件名也已加密，但解压后的 PDF 是普通文件，不受应用密码和本地加密保护。PDF 可能包含正文、图片、附件及人员等敏感信息；解压、复制、同步或发送后，可能导致信息泄露。压缩包自身的文件名和大小仍可见，请妥善保管导出密码并确认接收范围。";
pub(crate) const PRINT_WARNING: &str = "当前工作区已启用加密。打印会把明文 PDF 交给系统打印队列和打印机：队列可能自行保存副本，打印机缓存、纸件与后续处置都可能留下敏感信息，这些都不受应用密码和本地加密保护。若选择「打印到文件」或 PDF 虚拟打印机，会直接生成普通 PDF 文件，等同于明文导出。请确认接收范围与纸件/队列记录的处置方式。";
pub(crate) const EXTERNAL_OPEN_WARNING: &str = "用系统程序打开会把文档交给外部软件处理；阅读器、Office/WPS 可能生成最近记录、缩略图、恢复文件或交换文件等明文副本，不受应用锁或导出密码保护。应用无法撤回这些副本，请确认当前环境与文档接收范围。";
pub(crate) const PACKAGE_ARCHIVE_WARNING: &str = "当前工作区已启用加密。此次导出的是稿件包（7z 格式，文件内容与包内文件名均由独立密码保护），但解压后的 Markdown 正文、历史版本、图片、PDF 附件与随行件全部是普通文件，不再受应用密码和本地加密保护。稿件包还可能包含人员、单位、文号等敏感信息；复制、同步、发送或由其他软件打开后，可能导致信息泄露。压缩包自身的文件名和大小仍可见，请妥善保管导出密码并确认接收范围。";
pub(crate) const PII_EXPORT_WARNING: &str = "当前工作区已启用加密。此次导出的表格或词表是普通文件，可能包含人员姓名、职务、联系电话、个人简介、单位名称等敏感信息，以及从稿件派生出的正文用语；复制、同步、发送或由其他软件打开后，可能导致信息泄露。请确认导出范围与接收对象。";
pub(crate) const BACKUP_WARNING: &str = "全量备份的内容和包内文件名均由独立备份密码保护，内部数据还保留应用锁加密。恢复需要备份密码和备份当时的应用锁密码；程序不保存备份密码，遗失后无法恢复。外层文件名和总大小仍可见，请使用中性名称并妥善保管。";

pub(crate) type OutputAction = Box<dyn FnOnce(&mut GongwenApp)>;

fn warning_is_document(warning: &str) -> bool {
    warning == DOCUMENT_WARNING || warning == DOCUMENT_EXTERNAL_OPEN_WARNING
}

pub(super) struct PendingOutput {
    operation: String,
    warning: &'static str,
    slot: crate::storage::DataSlot,
    unlock: Option<crate::vault::KeyHandle>,
    action: OutputAction,
}

pub(super) struct PendingExportPassword {
    operation: String,
    slot: crate::storage::DataSlot,
    unlock: crate::vault::KeyHandle,
    action: OutputAction,
    password: Zeroizing<String>,
    confirm: Zeroizing<String>,
    show: bool,
    save_to_settings: bool,
    notice: String,
    checking: Option<std::sync::mpsc::Receiver<anyhow::Result<()>>>,
}

impl PendingExportPassword {
    fn new(operation: String, action: OutputAction, unlock: crate::vault::KeyHandle) -> Self {
        Self {
            operation,
            slot: crate::storage::current_slot(),
            unlock,
            action,
            password: Zeroizing::new(String::new()),
            confirm: Zeroizing::new(String::new()),
            show: false,
            save_to_settings: true,
            notice: String::new(),
            checking: None,
        }
    }

    fn matches_workspace(&self) -> bool {
        self.slot == crate::storage::current_slot()
            && crate::vault::key_handle().is_some_and(|current| current.same_unlock(&self.unlock))
    }
}

impl GongwenApp {
    /// 本次导出动作使用的凭据；没有显式设置时沿用已保存密码的旧路径。
    pub(crate) fn export_credential(&self) -> ExportCredential {
        self.active_export_credential.clone().unwrap_or_default()
    }

    fn run_output_action(&mut self, action: OutputAction, credential: ExportCredential) {
        let previous = self.active_export_credential.replace(credential);
        action(self);
        self.active_export_credential = previous;
    }
    #[cfg(test)]
    pub(crate) fn request_plaintext_output(
        &mut self,
        operation: impl Into<String>,
        action: impl FnOnce(&mut Self) + 'static,
    ) {
        self.request_sensitive_output(operation.into(), PLAINTEXT_WARNING, Box::new(action));
    }

    pub(crate) fn request_document_output(
        &mut self,
        operation: impl Into<String>,
        action: impl FnOnce(&mut Self) + 'static,
    ) {
        self.request_sensitive_output(operation.into(), DOCUMENT_WARNING, Box::new(action));
    }

    /// 密级已知的文档出口：任一密级涉密就按加密文档走（加密工作区直接用已保存的
    /// 导出密码）；「内部」、研究报告的「公开」与未标密按明文出口处理，每次先确认风险
    /// （2026-12-06 口径）。
    pub(crate) fn request_document_output_for<'a>(
        &mut self,
        markings: impl IntoIterator<Item = &'a str>,
        operation: impl Into<String>,
        action: impl FnOnce(&mut Self) + 'static,
    ) {
        self.request_document_output_for_inner(markings, operation, action, false);
    }

    /// 与 [`Self::request_document_output_for`] 相同，但这次导出完成后还会立即用系统程序
    /// 打开成品（Word / WPS / 明文 OFD、另存并打开 PDF 附件）。明文出口把两项风险合并为
    /// 一次确认；加密出口仍不弹明文确认，是否允许外部打开由后续出口单独确认。
    pub(crate) fn request_document_output_for_external_open<'a>(
        &mut self,
        markings: impl IntoIterator<Item = &'a str>,
        operation: impl Into<String>,
        action: impl FnOnce(&mut Self) + 'static,
    ) {
        self.request_document_output_for_inner(markings, operation, action, true);
    }

    fn request_document_output_for_inner<'a>(
        &mut self,
        markings: impl IntoIterator<Item = &'a str>,
        operation: impl Into<String>,
        action: impl FnOnce(&mut Self) + 'static,
        external_open: bool,
    ) {
        let classified = markings
            .into_iter()
            .any(crate::export::protection::marking_requires_password);
        let warning = if external_open && !classified {
            DOCUMENT_EXTERNAL_OPEN_WARNING
        } else {
            DOCUMENT_WARNING
        };
        self.request_sensitive_output_with(operation.into(), warning, Box::new(action), classified);
    }

    pub(crate) fn request_pdf_archive_output(
        &mut self,
        operation: impl Into<String>,
        action: impl FnOnce(&mut Self) + 'static,
    ) {
        self.request_sensitive_output(operation.into(), PDF_ARCHIVE_WARNING, Box::new(action));
    }

    /// 打印前的风险确认：加密工作区允许打印，但必须明确「队列/纸件不在保护范围内」。
    pub(crate) fn request_print_output(
        &mut self,
        operation: impl Into<String>,
        action: impl FnOnce(&mut Self) + 'static,
    ) {
        self.request_sensitive_output(operation.into(), PRINT_WARNING, Box::new(action));
    }

    /// 自定义文案的输出确认：风格档案、词库/PII 表格、全量备份这类
    /// 「不是 PDF/Word 正文但仍把用户数据写成普通文件」的出口用它。
    pub(crate) fn request_output_with_warning(
        &mut self,
        operation: impl Into<String>,
        warning: &'static str,
        action: impl FnOnce(&mut Self) + 'static,
    ) {
        self.request_sensitive_output(operation.into(), warning, Box::new(action));
    }

    fn request_sensitive_output(
        &mut self,
        operation: String,
        warning: &'static str,
        action: OutputAction,
    ) {
        let document = warning_is_document(warning);
        self.request_sensitive_output_with(operation, warning, action, document);
    }

    /// `encrypted_document`：加密工作区里是否按加密文档直接导出；为假时（内部件、
    /// 未标密）按明文出口走一次风险确认。
    fn request_sensitive_output_with(
        &mut self,
        operation: String,
        warning: &'static str,
        action: OutputAction,
        encrypted_document: bool,
    ) {
        let document = warning_is_document(warning);
        let unlock = crate::vault::key_handle();
        let has_key = unlock.is_some();
        if self.vault_locked && !has_key {
            self.status = "当前未解锁，已取消本次导出。".into();
            return;
        }
        // 稿件包、PDF 集合和全量备份始终由各自独立密码加密，无需明文风险提示。
        if warning == PDF_ARCHIVE_WARNING
            || warning == PACKAGE_ARCHIVE_WARNING
            || warning == BACKUP_WARNING
        {
            self.run_output_action(action, ExportCredential::default());
            return;
        }
        // 不覆盖另一项待处理的导出对话框，避免用户确认的对象与执行的对象不一致。
        if self.pending_export_password.is_some() {
            self.status = "请先处理当前的导出密码设置。".into();
            return;
        }
        if document && has_key && encrypted_document {
            match Protection::saved_state() {
                // 导出密码已在设置里保存，导出直接用它，不再逐次输入。
                SavedExportPassword::Ready(_) => {
                    self.run_output_action(action, ExportCredential::default());
                    return;
                }
                // 尚未设置：弹出密码设置对话框；确认后直接用本次凭据导出。
                SavedExportPassword::Missing => {
                    if self.pending_output.is_some() {
                        self.status = "请先处理当前的导出风险确认。".into();
                        return;
                    }
                    let Some(unlock) = unlock else {
                        self.status = "当前已锁定，已取消导出。".into();
                        return;
                    };
                    self.pending_export_password =
                        Some(PendingExportPassword::new(operation, action, unlock));
                    return;
                }
                // 设置损坏、失钥等不可用状态保持 fail-closed，不自动覆盖。
                SavedExportPassword::Unavailable(error) => {
                    self.status = format!("无法导出：{error:#}");
                    return;
                }
            }
        } else if !document && !has_key && warning != CLIPBOARD_WARNING {
            self.run_output_action(action, ExportCredential::default());
            return;
        }
        // 不覆盖另一项待确认操作，避免用户确认的对象与执行的对象不一致。
        if self.pending_output.is_some() {
            self.status = "请先处理当前的导出风险确认。".into();
            return;
        }
        self.pending_output = Some(PendingOutput {
            operation,
            warning,
            slot: crate::storage::current_slot(),
            unlock,
            action,
        });
    }

    pub(super) fn output_risk_window(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_output.as_ref() else {
            return;
        };
        // 锁定会丢弃整个工作区；此处还防范确认期间状态被其它入口改变。
        let unlock_matches = match (&pending.unlock, crate::vault::key_handle()) {
            (Some(expected), Some(current)) => expected.same_unlock(&current),
            (None, None) => true,
            _ => false,
        };
        if !unlock_matches || pending.slot != crate::storage::current_slot() {
            self.pending_output = None;
            self.status = "加密状态已变化，本次导出已取消。".into();
            return;
        }
        let clipboard = pending.warning == CLIPBOARD_WARNING;
        let mut confirmed = false;
        let mut cancelled = false;
        let response = modal::dialog(
            ctx,
            egui::Id::unique("plaintext_output_risk"),
            if clipboard {
                "剪贴板内容可能泄露"
            } else {
                "导出文件可能泄露信息"
            },
            480.0,
            Dismiss::EscOnly,
            |ui| {
                ui.label(&pending.operation);
                ui.add_space(8.0);
                ui.label(egui::RichText::new(pending.warning).color(crate::theme::danger()));
                ui.add_space(8.0);
                ui.weak(if clipboard { "本次确认仅用于此次操作。取消不向剪贴板释放内容；锁定应用不能撤回外部副本。" } else { "本次确认仅用于此次操作。取消不会生成文件。文件保存后，锁定应用不会撤回这些文件；已加密成果仍由独立导出密码保护。" });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    cancelled = ui.button("取消").clicked();
                    confirmed = ui.button("确认风险并继续").clicked();
                });
            },
        );
        if cancelled || response.dismissed {
            self.pending_output = None;
            self.status = if clipboard {
                "已取消剪贴板操作。"
            } else {
                "已取消导出，未生成文件。"
            }
            .into();
        } else if confirmed && let Some(pending) = self.pending_output.take() {
            self.run_output_action(pending.action, ExportCredential::default());
        }
    }

    /// 导出时补设密码：尚未保存导出密码的涉密件在这里完成设置或仅本次使用，
    /// 校验/保存在后台线程进行，确认前不创建文件、不开保存框。
    pub(super) fn output_password_window(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_export_password.as_ref() else {
            return;
        };
        if !pending.matches_workspace() {
            self.pending_export_password = None;
            self.status = "加密状态已变化，本次导出已取消。".into();
            return;
        }

        let mut completed = None;
        {
            let pending = self
                .pending_export_password
                .as_mut()
                .expect("password dialog exists");
            if let Some(rx) = &pending.checking {
                match rx.try_recv() {
                    Ok(result) => completed = Some(result),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        pending.checking = None;
                        pending.notice = "密码校验任务中断，请重试。".into();
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    }
                }
            }
        }
        if let Some(result) = completed {
            let pending = self
                .pending_export_password
                .as_mut()
                .expect("password dialog exists");
            pending.checking = None;
            match result {
                Ok(()) => {
                    let pending = self
                        .pending_export_password
                        .take()
                        .expect("password dialog exists");
                    if !pending.matches_workspace() {
                        self.status = "加密状态已变化，本次导出已取消。".into();
                        return;
                    }
                    let committed = if pending.save_to_settings {
                        crate::export::protection::save_validated_password(
                            pending.password.as_str(),
                            &pending.unlock,
                        )
                        .map(|()| ExportCredential::default())
                    } else {
                        crate::export::protection::prepare_unsaved_password_validated(
                            pending.password.as_str(),
                            &pending.unlock,
                        )
                        .map(ExportCredential::OneTime)
                    };
                    match committed {
                        Ok(credential) => self.run_output_action(pending.action, credential),
                        Err(error) => {
                            let mut pending = pending;
                            pending.notice = format!("{error:#}");
                            self.pending_export_password = Some(pending);
                        }
                    }
                }
                Err(error) => {
                    pending.notice = format!("{error:#}");
                }
            }
            return;
        }

        let mut cancel = false;
        let mut confirm = false;
        let response = {
            let pending = self
                .pending_export_password
                .as_mut()
                .expect("password dialog exists");
            let checking = pending.checking.is_some();
            modal::dialog(
                ctx,
                egui::Id::unique("export_password_setup"),
                "设置导出密码",
                520.0,
                Dismiss::EscOnly,
                |ui| {
                    ui.label(&pending.operation);
                    ui.add_space(8.0);
                    ui.label("本次导出的文件需要独立导出密码；该密码不能与登录密码相同。");
                    ui.add_space(8.0);
                    ui.add_enabled_ui(!checking, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("新导出密码");
                            ui.add(
                                egui::TextEdit::singleline(&mut *pending.password)
                                    .password(!pending.show)
                                    .desired_width(280.0),
                            )
                            .on_hover_text(crate::password_policy::EXPORT_HINT);
                            if ui
                                .button("随机生成")
                                .on_hover_text(
                                    "按音节拼读的三个词，含大小写字母、数字与符号，便于口述与记忆",
                                )
                                .clicked()
                            {
                                *pending.password = crate::export::protection::generated_password();
                                *pending.confirm = pending.password.to_string();
                                pending.show = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("确认密码");
                            ui.add(
                                egui::TextEdit::singleline(&mut *pending.confirm)
                                    .password(!pending.show)
                                    .desired_width(280.0),
                            );
                            ui.checkbox(&mut pending.show, "显示输入");
                        });
                        ui.add_space(6.0);
                        ui.checkbox(
                            &mut pending.save_to_settings,
                            "同时保存到导出加密设置，以后导出继续使用",
                        );
                        ui.weak(if pending.save_to_settings {
                            "保存后可在「设置 → 导出」查看和修改，以后加密导出不再弹出密码设置。"
                        } else {
                            "仅本次导出使用，不写入磁盘；下次导出会再次询问。"
                        });
                        ui.add_space(8.0);
                        if !pending.notice.is_empty() && !checking {
                            ui.colored_label(crate::theme::danger(), &pending.notice);
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            cancel = ui.button("取消").clicked();
                            confirm = ui.button("确认并导出").clicked();
                        });
                    });
                    if checking {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("正在校验密码…");
                        });
                    }
                },
            )
        };
        let checking = self
            .pending_export_password
            .as_ref()
            .is_some_and(|pending| pending.checking.is_some());
        // 后台校验/保存尚未返回时，Esc 不能关掉对话框造成状态不清。
        if cancel || (response.dismissed && !checking) {
            self.pending_export_password = None;
            self.status = "已取消导出，未生成文件。".into();
            return;
        }
        if confirm && !checking {
            let Some(pending) = self.pending_export_password.as_mut() else {
                return;
            };
            if pending.password != pending.confirm {
                pending.notice = "两次输入的导出密码不一致。".into();
                return;
            }
            let vault = match crate::vault::Vault::load() {
                Ok(vault) => vault,
                Err(error) => {
                    pending.notice = format!("无法校验导出密码：{error:#}");
                    return;
                }
            };
            let password = pending.password.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            pending.checking = Some(rx);
            pending.notice = "正在校验密码…".into();
            std::thread::spawn(move || {
                // 后台只做耗时的 Argon2 登录密码比对；保存/内存凭据在界面线程提交，
                // 以便用当前线程的配置目录与密钥句柄做槽位与锁状态核对。
                let result = crate::export::protection::validate_password_with_vault(
                    password.as_str(),
                    &vault,
                );
                let _ = tx.send(result);
            });
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft_page::ExportKind;

    #[test]
    fn approved_clipboard_payload_is_the_only_output_sent_to_the_platform() {
        for encrypted in [false, true] {
            let mut h = Harness::new(encrypted);
            super::super::clipboard::configure(&h.ctx);
            h.app
                .request_clipboard_export(egui::OutputCommand::CopyText("外发选区".into()));
            let pending = h
                .app
                .pending_output
                .take()
                .expect("普通与加密工作区都须确认");
            (pending.action)(&mut h.app);
            let output = crate::test_support::run_ui(&h.ctx, egui::RawInput::default(), |_| {
                h.app.handle_clipboard_input(&h.ctx);
                h.ctx.copy_text("仅应用内使用".into());
                h.app.publish_approved_copy(&h.ctx);
            });
            assert!(
                matches!(output.platform_output.commands.as_slice(), [egui::OutputCommand::CopyText(text)] if text == "外发选区")
            );
        }
    }

    #[test]
    fn memory_attachment_preview_needs_no_output_and_print_opens_dialog() {
        let mut h = Harness::new(true);
        let store = h.app.manuscript_store.as_mut().unwrap();
        let id = store
            .create(&crate::manuscript::NewManuscript::default(), None)
            .unwrap();
        store
            .add_pdf(id, "附件.pdf", b"PDF bytes stay in memory")
            .unwrap();
        let record = store.get_for_detail(id).unwrap().unwrap();
        assert!(record.pdfs[0].bytes.is_empty());
        let pdf_id = record.pdfs[0].id;
        h.app.manuscript_detail = Some(record);
        h.app.open_pdf_attachment(pdf_id);
        assert!(h.app.pending_output.is_none());
        assert!(h.app.pdfs[0].is_memory());
        assert!(!h.dir.path().join("output").exists());
        h.app.open_pdf_attachment(pdf_id);
        assert_eq!(h.app.pdfs.len(), 1, "同一附件重复打开只切换标签");
        let key = h.app.pdfs[0].key;
        h.app.apply_pdf_actions(
            vec![crate::pdf_viewer::PdfAction::ReleaseMemory {
                bytes: std::sync::Arc::new(b"PDF bytes stay in memory".to_vec()),
                request: Box::new(crate::print::PrintRequest {
                    path: std::path::PathBuf::new(),
                    title: "附件.pdf".into(),
                    page_count: 1,
                    current_page: 0,
                    hints: Default::default(),
                    pdf_key: Some(key),
                }),
                print: true,
            }],
            &h.ctx,
        );
        // 内存附件直接打印：打开对话框本身不释放内容，实际点击打印时才确认。
        assert!(h.app.pending_output.is_none());
        assert!(h.app.print_dialog.is_some());
        assert!(h.app.pending_file_dialogs.is_empty());
        assert!(!h.dir.path().join("output").exists());
        h.app.print_dialog = None;
    }

    struct Harness {
        app: GongwenApp,
        ctx: egui::Context,
        dir: tempfile::TempDir,
    }

    impl Harness {
        fn new(encrypted: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
            let mut app = super::super::management_samples::fixture();
            app.config.output_dir = dir.path().join("output").to_string_lossy().into_owned();
            let ctx = egui::Context::default();
            if encrypted {
                crate::vault::set_key_handle([31; 32], true);
            }
            Self { app, ctx, dir }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            crate::test_support::run_ui(
                &self.ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |_| {
                    self.app.print_dialog_window(&self.ctx);
                    self.app.output_risk_window(&self.ctx);
                    self.app.output_password_window(&self.ctx);
                },
            )
        }

        fn click(&mut self, label: &str) {
            self.frame(Vec::new());
            let output = self.frame(Vec::new());
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .expect("风险框应显示按钮");
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }

        fn key(&mut self, key: egui::Key) {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        }

        fn queue_file(&mut self, file: &str) -> std::path::PathBuf {
            let path = self.dir.path().join(file);
            let output = path.clone();
            self.app.request_plaintext_output("导出测试稿件", move |_| {
                std::fs::write(output, b"sensitive document").unwrap();
            });
            path
        }

        fn create_test_vault(&mut self) {
            let (_, unlocked) =
                crate::vault::Vault::create("Harbor!Stone8Pine", None, false).unwrap();
            crate::vault::set_key_handle(*unlocked.unwrap().dek, true);
        }

        fn wait_for_password_dialog(&mut self) {
            for _ in 0..300 {
                if self.app.pending_export_password.is_none() {
                    return;
                }
                self.frame(Vec::new());
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("密码设置对话框等待超时：{}", self.app.status);
        }

        fn fill_password_dialog(&mut self, password: &str, confirm: &str, save: bool) {
            let pending = self
                .app
                .pending_export_password
                .as_mut()
                .expect("应弹出密码设置对话框");
            pending.password = Zeroizing::new(password.to_owned());
            pending.confirm = Zeroizing::new(confirm.to_owned());
            pending.save_to_settings = save;
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            crate::vault::clear_key_handle();
            crate::storage::set_test_config_dir(None);
        }
    }

    #[test]
    fn encrypted_output_writes_only_after_explicit_confirmation_once() {
        let mut h = Harness::new(true);
        let path = h.queue_file("document.pdf");
        assert!(!path.exists());
        assert!(h.app.pending_file_dialogs.is_empty());
        h.frame(Vec::new());
        h.key(egui::Key::Enter);
        assert!(!path.exists(), "Enter 不能默认放行");
        h.click("确认风险并继续");
        assert_eq!(std::fs::read(&path).unwrap(), b"sensitive document");
        assert!(h.app.pending_output.is_none());
        std::fs::remove_file(&path).unwrap();
        h.frame(Vec::new());
        assert!(!path.exists(), "回调只能执行一次");
        h.queue_file("second.pdf");
        assert!(h.app.pending_output.is_some(), "第二次导出仍需确认");
    }

    #[test]
    fn cancel_and_escape_discard_output_without_creating_files() {
        let mut h = Harness::new(true);
        let path = h.queue_file("cancel.pdf");
        h.click("取消");
        assert!(h.app.pending_output.is_none());
        assert!(!path.exists());
        let path = h.queue_file("escape.docx");
        h.frame(Vec::new());
        h.frame(Vec::new());
        h.key(egui::Key::Escape);
        assert!(h.app.pending_output.is_none());
        assert!(!path.exists());
    }

    /// 加密工作区但当前没有密钥句柄：必须拒绝导出（fail-closed），不能静默放行。
    #[test]
    fn encrypted_workspace_without_key_refuses_output() {
        let mut h = Harness::new(false);
        h.app.vault_locked = true;
        crate::vault::clear_key_handle();
        let path = h.dir.path().join("blocked.pdf");
        let output = path.clone();
        h.app.request_plaintext_output("导出测试", move |_| {
            std::fs::write(output, b"sensitive").unwrap();
        });
        assert!(h.app.pending_output.is_none());
        assert!(!path.exists(), "未解锁时不得写出明文");
        assert!(h.app.status.contains("未解锁"));
    }

    #[test]
    fn external_document_open_waits_for_confirmation() {
        let mut h = Harness::new(true);
        let path = h.dir.path().join("加密文档.pdf");
        h.app.apply_pdf_actions(
            vec![crate::pdf_viewer::PdfAction::OpenExternal(path)],
            &h.ctx,
        );
        let pending = h.app.pending_output.as_ref().expect("外部打开前应确认风险");
        assert_eq!(pending.warning, EXTERNAL_OPEN_WARNING);
        h.click("取消");
        assert!(h.app.pending_output.is_none());
    }

    /// 打开打印对话框不释放内容；每次实际提交打印任务都要确认。
    #[test]
    fn encrypted_print_is_confirmed_on_every_submission() {
        let mut h = Harness::new(true);
        let request = crate::print::PrintRequest {
            path: h.dir.path().join("尚未导出.pdf"),
            title: "关于测试的请示".into(),
            page_count: 1,
            current_page: 0,
            hints: Default::default(),
            pdf_key: None,
        };
        h.app.print_dialog = Some(crate::print::PrintDialog::new(
            1,
            request,
            "",
            Default::default(),
        ));
        h.app.apply_printers_listed(
            1,
            Ok(vec![crate::print::PrinterInfo {
                name: "测试打印机".into(),
                is_default: true,
                state: crate::print::PrinterState::Unknown,
            }]),
        );
        assert!(h.app.pending_output.is_none());

        h.key(egui::Key::Enter);
        let pending = h.app.pending_output.as_ref().expect("实际打印前应确认风险");
        assert_eq!(pending.warning, PRINT_WARNING);
        assert!(pending.operation.contains("关于测试的请示"));

        // 模拟取消：没有启动打印，也没有卡在「打印中」；再次点击仍会确认。
        h.app.pending_output = None;
        h.key(egui::Key::Enter);
        assert!(h.app.pending_output.is_some());
        h.app.pending_output = None;
    }

    #[test]
    fn ordinary_output_does_not_require_confirmation() {
        let mut h = Harness::new(false);
        let path = h.queue_file("plain.pdf");
        assert!(path.exists());
        assert!(h.app.pending_output.is_none());
    }

    #[test]
    fn pending_operation_cannot_be_replaced_and_loss_of_key_cancels_it() {
        let mut h = Harness::new(true);
        let first = h.queue_file("first.pdf");
        let second = h.queue_file("second.pdf");
        h.click("确认风险并继续");
        assert!(first.exists());
        assert!(!second.exists());
        let path = h.queue_file("locked.pdf");
        crate::vault::clear_key_handle();
        h.frame(Vec::new());
        assert!(h.app.pending_output.is_none());
        assert!(!path.exists());
    }

    #[test]
    fn quick_export_queues_media_choice_without_opening_or_writing() {
        let mut h = Harness::new(true);
        h.app.docs[0].generated_markdown = "# 标题\n\n正文。".into();
        for kind in ExportKind::ALL {
            h.app.draft_page().start_export_and_open(kind);
            assert!(!h.app.docs[0].busy);
            assert!(h.app.docs[0].open_after_export.is_none());
            h.app.apply_draft_actions(&h.ctx);
            assert!(h.app.media_export.is_some());
            h.app.media_export = None;
        }
        assert!(!h.dir.path().join("output").exists());
    }

    /// 加密工作区已经保存导出密码：文档导出直接执行，不再弹出输入框。
    /// 旧版 `enabled = false` 的设置仍按加密导出处理，不降级为明文。
    #[test]
    fn encrypted_documents_export_with_the_saved_password_without_prompting() {
        let mut h = Harness::new(true);
        for enabled in [true, false] {
            let policy = crate::export::protection::ExportPolicy {
                enabled,
                password: "Jade!River7Cloud".into(),
            };
            policy.save(&crate::vault::key_handle().unwrap()).unwrap();
            h.app
                .request_document_output("导出", |app| app.status = "已执行".into());
            assert!(h.app.pending_output.is_none(), "不能弹密码框：{enabled}");
            assert_eq!(h.app.status, "已执行");
        }
    }

    /// 未设置导出密码：涉密件弹出密码设置对话框；取消不生成文件。
    #[test]
    fn missing_export_password_opens_setup_dialog_and_cancel_writes_nothing() {
        let mut h = Harness::new(true);
        let path = h.dir.path().join("blocked.pdf");
        let target = path.clone();
        h.app
            .request_document_output_for(["秘密"], "导出测试", move |_| {
                std::fs::write(target, b"must not be written").unwrap();
            });
        assert!(h.app.pending_export_password.is_some());
        assert!(h.app.pending_output.is_none());
        assert!(!path.exists());
        h.click("取消");
        assert!(h.app.pending_export_password.is_none());
        assert!(h.app.status.contains("取消"), "{}", h.app.status);
        assert!(!path.exists());
    }

    /// 不勾选保存：只用本次内存密码导出，不写入导出设置；下次导出仍会弹框。
    #[test]
    fn one_time_export_password_encrypts_without_saving() {
        const EXPORT: &str = "Jade!River7Cloud";
        let mut h = Harness::new(true);
        h.create_test_vault();
        let logical = h.dir.path().join("one-time.md");
        let expected = logical.with_extension("7z");
        let target = logical.clone();
        h.app
            .request_document_output_for(["秘密"], "导出测试", move |app| {
                let credential = app.export_credential();
                let result =
                    crate::export::protection::DocumentGuard::for_marking_with("秘密", &credential)
                        .and_then(|guard| guard.write(&target, b"secret body"));
                app.status = match result {
                    Ok(path) => format!("已导出 {}", path.display()),
                    Err(error) => format!("导出失败：{error:#}"),
                };
            });
        assert!(h.app.pending_export_password.is_some());
        h.fill_password_dialog(EXPORT, EXPORT, false);
        h.click("确认并导出");
        h.wait_for_password_dialog();
        assert!(h.app.status.contains("已导出"), "{}", h.app.status);
        assert!(expected.exists());
        assert!(!logical.exists());
        let policy_path = crate::storage::slot_file_for(
            crate::vault::key_handle().unwrap().slot(),
            crate::export::protection::PASSWORD_FILE,
        )
        .unwrap();
        assert!(!policy_path.exists(), "不保存时不能写入导出设置");
        let bytes = std::fs::read(&expected).unwrap();
        let mut cursor = std::io::Cursor::new(&bytes);
        let archive =
            sevenz_rust2::Archive::read(&mut cursor, &sevenz_rust2::Password::from(EXPORT))
                .unwrap();
        assert_eq!(archive.files.len(), 1);
        assert!(
            crate::export::protection::Protection::saved_password().is_err(),
            "一次性密码不能变成已保存密码"
        );

        // 再次导出仍需重新设置密码。
        h.app
            .request_document_output_for(["秘密"], "再次导出", |app| {
                app.status = "已再次执行".into()
            });
        assert!(h.app.pending_export_password.is_some());
    }

    /// 勾选保存：写入槽位密封导出设置，后续导出不再弹框。
    #[test]
    fn password_setup_can_save_to_settings_and_later_exports_skip_dialog() {
        const EXPORT: &str = "Jade!River7Cloud";
        let mut h = Harness::new(true);
        h.create_test_vault();
        h.app
            .request_document_output_for(["机密"], "导出测试", |app| {
                app.status = "已执行".into()
            });
        assert!(h.app.pending_export_password.is_some());
        h.fill_password_dialog(EXPORT, EXPORT, true);
        h.click("确认并导出");
        h.wait_for_password_dialog();
        assert_eq!(h.app.status, "已执行");
        let policy_path = crate::storage::slot_file_for(
            crate::vault::key_handle().unwrap().slot(),
            crate::export::protection::PASSWORD_FILE,
        )
        .unwrap();
        assert!(policy_path.exists());
        assert!(
            crate::export::protection::Protection::saved_password()
                .unwrap()
                .is_some()
        );

        h.app
            .request_document_output_for(["机密"], "再次导出", |app| {
                app.status = "已再次执行".into()
            });
        assert!(h.app.pending_export_password.is_none());
        assert_eq!(h.app.status, "已再次执行");
    }

    #[test]
    fn password_setup_rejects_mismatch_weak_and_login_password() {
        const LOGIN: &str = "Harbor!Stone8Pine";
        const EXPORT: &str = "Jade!River7Cloud";
        let mut h = Harness::new(true);
        h.create_test_vault();
        h.app
            .request_document_output_for(["秘密"], "导出测试", |app| {
                app.status = "不应执行".into()
            });
        h.fill_password_dialog(EXPORT, "Jade!River7ClouX", false);
        h.click("确认并导出");
        let pending = h.app.pending_export_password.as_ref().unwrap();
        assert!(pending.notice.contains("不一致"), "{}", pending.notice);
        assert!(pending.checking.is_none());

        h.fill_password_dialog(LOGIN, LOGIN, false);
        h.click("确认并导出");
        for _ in 0..300 {
            if h.app
                .pending_export_password
                .as_ref()
                .is_some_and(|pending| pending.checking.is_none())
            {
                break;
            }
            h.frame(Vec::new());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let pending = h.app.pending_export_password.as_ref().unwrap();
        assert!(pending.notice.contains("登录密码"), "{}", pending.notice);
        assert_ne!(h.app.status, "不应执行", "校验失败不能启动导出");
    }

    /// 导出设置损坏仍 fail-closed：不弹出补设对话框，直接在状态栏报错。
    #[test]
    fn corrupt_export_policy_does_not_offer_setup_dialog() {
        let mut h = Harness::new(true);
        let handle = crate::vault::key_handle().unwrap();
        let path =
            crate::storage::slot_file_for(handle.slot(), crate::export::protection::PASSWORD_FILE)
                .unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"corrupted").unwrap();
        h.app
            .request_document_output_for(["秘密"], "导出测试", |app| {
                app.status = "不应执行".into()
            });
        assert!(h.app.pending_export_password.is_none());
        assert!(h.app.status.contains("无法导出"), "{}", h.app.status);
        assert!(!h.app.status.contains("不应执行"));
    }

    /// 对话框打开期间锁定或切槽，自动取消且不执行导出。
    #[test]
    fn locking_closes_password_setup_dialog_without_running_export() {
        let mut h = Harness::new(true);
        let path = h.dir.path().join("locked.pdf");
        let target = path.clone();
        h.app
            .request_document_output_for(["秘密"], "导出测试", move |_| {
                std::fs::write(target, b"must not be written").unwrap();
            });
        assert!(h.app.pending_export_password.is_some());
        crate::vault::clear_key_handle();
        h.frame(Vec::new());
        assert!(h.app.pending_export_password.is_none());
        assert!(!path.exists());
        assert!(h.app.status.contains("加密状态已变化"), "{}", h.app.status);
    }

    #[test]
    fn ordinary_workspace_document_export_also_warns_before_writing() {
        let mut h = Harness::new(false);
        let path = h.dir.path().join("plain.md");
        let target = path.clone();
        h.app.request_document_output("明文导出", move |_| {
            std::fs::write(target, b"body").unwrap();
        });
        assert!(!path.exists());
        h.click("确认风险并继续");
        assert_eq!(std::fs::read(path).unwrap(), b"body");
    }

    #[test]
    fn encrypted_archives_skip_the_plaintext_risk_dialog() {
        let mut h = Harness::new(true);
        for warning in [PDF_ARCHIVE_WARNING, PACKAGE_ARCHIVE_WARNING, BACKUP_WARNING] {
            h.app
                .request_output_with_warning("加密包导出", warning, |app| {
                    app.status = "已继续导出加密包".into()
                });
            assert!(h.app.pending_output.is_none());
            assert_eq!(h.app.status, "已继续导出加密包");
        }
    }

    /// 密级闸门：加密工作区里「内部」与未标密按明文出口走一次风险确认；涉密件
    /// 缺密码时弹出密码设置对话框。
    #[test]
    fn internal_documents_wait_for_plaintext_confirmation_in_an_encrypted_workspace() {
        let mut h = Harness::new(true);
        h.app
            .request_document_output_for(["秘密"], "导出", |app| app.status = "已执行".into());
        assert!(h.app.pending_output.is_none());
        assert!(h.app.pending_export_password.is_some());
        h.click("取消");
        assert!(h.app.pending_export_password.is_none());

        for marking in ["公开", "内部", ""] {
            h.app.request_document_output_for([marking], "导出", |app| {
                app.status = "已执行".into()
            });
            assert!(
                h.app.pending_output.is_some(),
                "{marking:?} 应先确认明文风险"
            );
            h.app.pending_output = None;
        }

        h.app
            .request_document_output_for(["内部"], "导出", |app| app.status = "已执行".into());
        h.click("确认风险并继续");
        assert_eq!(h.app.status, "已执行");
        assert!(h.app.pending_output.is_none());
    }

    /// 研究报告表单改的是 `research.security`，通用 `profile.security_level` 仍是默认
    /// 「机密」。交付方式按钮和后续密级闸门都必须按封面密级走，不能因此要求导出密码。
    #[test]
    fn research_report_public_or_internal_uses_plaintext_delivery() {
        use crate::models::TemplateKind;
        use egui_kittest::kittest::Queryable;

        for marking in ["公开", "非密级公开", "内部"] {
            let mut h = Harness::new(true);
            {
                let doc = &mut h.app.docs[0];
                doc.draft.kind = TemplateKind::ResearchReport;
                doc.draft.profile.kind = TemplateKind::ResearchReport;
                doc.draft.profile.security_level = "机密".into();
                doc.draft.research.security = marking.into();
                doc.generated_markdown = "# 测试研究报告\n\n正文。".into();
            }
            h.app.draft_page().start_export_and_open(ExportKind::Pdf);
            h.app.apply_draft_actions(&h.ctx);
            assert!(h.app.media_export.is_some(), "{marking} 应先选择交付方式");

            let mut ui = crate::test_support::harness_ui_state(
                |ui, app: &mut &mut GongwenApp| app.media_export_window(ui.ctx()),
                &mut h.app,
            );
            ui.run_steps(2);
            ui.get_by_label("明文导出文件…").click();
            ui.run_steps(2);
            drop(ui);

            let pending = h.app.pending_output.as_ref().unwrap_or_else(|| {
                panic!(
                    "{marking} 应先确认明文风险，而不是要求导出密码：{}",
                    h.app.status
                )
            });
            assert_eq!(pending.warning, DOCUMENT_WARNING);
            assert!(!h.app.status.contains("导出密码"), "{}", h.app.status);
        }
    }

    /// 内部件导出 Word 等会自动交给系统程序打开的成品时，明文风险和外部打开风险
    /// 合并在同一次确认里，不能连续弹两次标题相同的确认框。
    #[test]
    fn internal_quick_export_combines_plaintext_and_external_open_warning() {
        use egui_kittest::kittest::Queryable;

        let mut h = Harness::new(true);
        {
            let doc = &mut h.app.docs[0];
            doc.draft.profile.security_level = "内部".into();
            doc.generated_markdown = "# 测试\n\n正文。".into();
        }
        h.app.draft_page().start_export_and_open(ExportKind::Word);
        h.app.apply_draft_actions(&h.ctx);
        assert!(h.app.media_export.is_some());

        let mut ui = crate::test_support::harness_ui_state(
            |ui, app: &mut &mut GongwenApp| app.media_export_window(ui.ctx()),
            &mut h.app,
        );
        ui.run_steps(2);
        ui.get_by_label("明文导出文件…").click();
        ui.run_steps(2);
        drop(ui);

        let pending = h.app.pending_output.as_ref().expect("应先确认一次合并风险");
        assert_eq!(pending.warning, DOCUMENT_EXTERNAL_OPEN_WARNING);
        h.click("取消");
        assert!(h.app.pending_output.is_none());
    }

    /// 已在明文确认里一并告知外部打开风险后，成品出来直接打开，不再要求第二次确认；
    /// 加密件的自动打开仍需单独确认外部打开风险。
    #[test]
    fn confirmed_external_open_after_export_does_not_prompt_again() {
        let mut h = Harness::new(true);
        h.app.docs[0].output_files = vec![h.dir.path().join("missing.docx")];
        h.app.open_exported(0, ExportKind::Word, true);
        assert!(
            h.app.pending_output.is_none(),
            "已并入明文确认，不应再弹外部打开确认：{}",
            h.app.status
        );
        h.app.open_exported(0, ExportKind::Word, false);
        let pending = h
            .app
            .pending_output
            .as_ref()
            .expect("未合并确认的加密件仍应确认外部打开风险");
        assert_eq!(pending.warning, EXTERNAL_OPEN_WARNING);
    }

    #[test]
    #[ignore = "生成输出风险确认框样张"]
    fn output_risk_sample() {
        let mut h = Harness::new(true);
        h.queue_file("sample.pdf");
        crate::theme::configure_fonts(&h.ctx, &crate::models::FontConfig::default());
        crate::theme::configure_style(&h.ctx);
        let size = egui::vec2(800.0, 700.0);
        let mut canvas = crate::ui_snapshot::Canvas::default();
        for frame in 0..12 {
            let mut output = h.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(frame as f64 * 0.1),
                    ..Default::default()
                },
                |_| h.app.output_risk_window(&h.ctx),
            );
            canvas.absorb(&mut output.textures_delta);
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tmp");
            std::fs::create_dir_all(&root).unwrap();
            canvas.render(
                &h.ctx,
                output,
                size,
                crate::theme::canvas(),
                &root.join("output-risk.png"),
            );
        }
    }
}
