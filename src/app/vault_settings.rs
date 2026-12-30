//! 设置页「应用锁」分区：启用 / 停用、改主密码、设置与清除第二密码、
//! 闲置自动锁定时限。设计见 docs/security-lock-design.md。
//!
//! 两条硬约束：
//! - 界面**不显示**「是否设置了第二密码」——锁文件里那个槽是真是假看不出来，
//!   这里也只能提供「设置（覆盖）」与「清除」两个盲操作；
//! - 诱饵系统（第二密码进入的空白系统）不显示本分区：它的「设置页」里
//!   没有应用锁这一项才符合「另一台机器」的样子。

use super::GongwenApp;
use super::settings::{setting_note, setting_row};
use crate::storage::{self, DataSlot};
use crate::theme;
use crate::vault::{Probe, Vault};
use eframe::egui;

/// 分区里的一句话提示：成功绿、失败红，样式与设置页弱化小字一致。
fn setting_note_colored(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.label(
        egui::RichText::new(text)
            .size(theme::font_sizes::SMALL)
            .color(color),
    );
}

/// 设置页「应用锁」分区的输入草稿与会话内提示。
#[derive(Default)]
pub(crate) struct VaultPageState {
    pub(super) export: super::export_password::PasswordSettings,
    pub(super) export_devices: super::export_devices::DeviceSettings,
    /// 启用表单：主密码与确认。
    enable_real: String,
    enable_real_confirm: String,
    show_enable_real: bool,
    show_enable_real_confirm: bool,
    /// 启用表单：要不要同时设第二密码。
    with_decoy: bool,
    enable_decoy: String,
    enable_decoy_confirm: String,
    show_enable_decoy: bool,
    show_enable_decoy_confirm: bool,
    /// 已启用后的修改表单。
    change_real: String,
    change_real_confirm: String,
    show_change_real: bool,
    show_change_real_confirm: bool,
    decoy_new: String,
    decoy_new_confirm: String,
    show_decoy_new: bool,
    show_decoy_new_confirm: bool,
    /// 停用 / 清除第二密码的行内二次确认。
    disable_confirm: bool,
    clear_decoy_confirm: bool,
    /// 指纹解锁开启表单（当前仅 Windows 展示）与后台任务。
    bio_password: String,
    show_bio_password: bool,
    bio_confirm_no_decoy: bool,
    bio_task: Option<BioEnrollTask>,
    /// 刚开启成功：给「立即锁定体验」一键直达按钮，免掉用户去菜单找锁定的步骤。
    bio_just_enabled: bool,
    /// 操作结果：一句话提示（成功或失败文案都走这里，失败另标红）。
    notice: Option<(String, bool)>,
}

/// 设置页「开启指纹解锁」的后台任务：主密码 Argon2id 派生与 DPAPI 封装都在 worker 线程。
struct BioEnrollTask {
    rx: std::sync::mpsc::Receiver<Result<String, String>>,
}

/// 闲置自动锁定的候选项（分钟；0 = 永不）。
const AUTO_LOCK_OPTIONS: [(u32, &str); 5] = [
    (0, "永不"),
    (5, "5 分钟"),
    (15, "15 分钟"),
    (30, "30 分钟"),
    (60, "1 小时"),
];

impl GongwenApp {
    pub(crate) fn vault_section_ui(&mut self, ui: &mut egui::Ui) {
        if storage::current_slot() == DataSlot::Decoy {
            // 诱饵系统：当作「这台机器没启用过应用锁」。
            ui.label(egui::RichText::new("本机未启用应用锁。").color(theme::text_soft()));
            return;
        }
        let probe = Vault::probe();
        match probe {
            Probe::Locked => self.vault_enabled_ui(ui),
            Probe::Absent | Probe::Skipped => self.vault_disabled_ui(ui),
            Probe::Broken(reason) => {
                ui.label(
                    egui::RichText::new(format!("锁设置已损坏：{reason}。请到锁屏清除后重启。"))
                        .color(theme::danger()),
                );
            }
        }
    }

    /// 未启用：引导启用，表单与首次启动的锁屏一致。
    fn vault_disabled_ui(&mut self, ui: &mut egui::Ui) {
        setting_row(
            ui,
            "主密码",
            Some(crate::password_policy::LOCK_HINT),
            |ui| {
                crate::ime::exempt(theme::password_field(
                    ui,
                    egui::TextEdit::singleline(&mut self.vault_page.enable_real)
                        .margin(theme::password_field_margin()),
                    &mut self.vault_page.show_enable_real,
                    220.0,
                ));
            },
        );
        setting_row(ui, "确认主密码", None, |ui| {
            crate::ime::exempt(theme::password_field(
                ui,
                egui::TextEdit::singleline(&mut self.vault_page.enable_real_confirm)
                    .margin(theme::password_field_margin()),
                &mut self.vault_page.show_enable_real_confirm,
                220.0,
            ));
        });
        ui.add_space(4.0);
        setting_row(
            ui,
            "第二密码",
            Some("可选。输入第二密码进入的是空白系统；设不设，磁盘上看不出区别。"),
            |ui| {
                ui.checkbox(&mut self.vault_page.with_decoy, "同时设置第二密码")
                    .on_hover_text(
                        "两套密码都能正常进入，界面没有区别；两套数据完全独立、互不越界。",
                    );
            },
        );
        if self.vault_page.with_decoy {
            setting_row(ui, "第二密码", None, |ui| {
                crate::ime::exempt(theme::password_field(
                    ui,
                    egui::TextEdit::singleline(&mut self.vault_page.enable_decoy)
                        .margin(theme::password_field_margin()),
                    &mut self.vault_page.show_enable_decoy,
                    220.0,
                ));
            });
            setting_row(ui, "确认第二密码", None, |ui| {
                crate::ime::exempt(theme::password_field(
                    ui,
                    egui::TextEdit::singleline(&mut self.vault_page.enable_decoy_confirm)
                        .margin(theme::password_field_margin()),
                    &mut self.vault_page.show_enable_decoy_confirm,
                    220.0,
                ));
            });
        }
        ui.add_space(8.0);
        self.vault_notice(ui);
        ui.add_space(4.0);
        setting_row(ui, "", None, |ui| {
            if theme::primary_icon_button(ui, theme::Icon::Lock, "启用密码保护")
                .on_hover_text("启用后立即迁移加密现有数据，启动与闲置超时都要输入密码。")
                .clicked()
            {
                self.vault_apply_enable();
            }
        });
    }

    /// 已启用：改密、第二密码、自动锁定、停用。
    fn vault_enabled_ui(&mut self, ui: &mut egui::Ui) {
        setting_note(ui, "已启用。启动时要输入密码；菜单里也可以随时手动锁定。");
        ui.add_space(10.0);

        if crate::vault::disable_marker_present() {
            setting_note_colored(
                ui,
                "已申请停用：锁定后输入一次密码完成解密；重启未完成前可在此取消。",
                theme::text_soft(),
            );
            ui.add_space(4.0);
            setting_row(ui, "", None, |ui| {
                if ui.button("取消停用").clicked() {
                    crate::vault::cancel_disable();
                    self.notice_vault("已取消停用，密码保护保持启用。".into());
                }
            });
            ui.add_space(10.0);
        }

        setting_row(
            ui,
            "闲置自动锁定",
            Some("没有任何键盘 / 鼠标输入超过这个时长就退回锁屏。"),
            |ui| {
                let current = self.config.auto_lock_minutes;
                let label = AUTO_LOCK_OPTIONS
                    .iter()
                    .find(|(minutes, _)| *minutes == current)
                    .map_or("15 分钟", |(_, label)| label);
                egui::ComboBox::from_id_salt("vault_auto_lock_minutes")
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for (minutes, label) in AUTO_LOCK_OPTIONS {
                            if ui.selectable_label(current == minutes, label).clicked()
                                && current != minutes
                            {
                                self.config.auto_lock_minutes = minutes;
                                self.notice_vault(format!("闲置 {label} 后自动锁定"));
                            }
                        }
                    });
            },
        );
        if crate::biometric::platform_supported() {
            ui.add_space(10.0);
            self.vault_biometric_ui(ui);
        }
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);

        setting_row(
            ui,
            "修改主密码",
            Some("立即生效；忘记密码无法恢复数据。"),
            |ui| {
                crate::ime::exempt(theme::password_field(
                    ui,
                    egui::TextEdit::singleline(&mut self.vault_page.change_real)
                        .hint_text("新主密码")
                        .margin(theme::password_field_margin()),
                    &mut self.vault_page.show_change_real,
                    200.0,
                ));
            },
        );
        setting_row(ui, "", None, |ui| {
            crate::ime::exempt(theme::password_field(
                ui,
                egui::TextEdit::singleline(&mut self.vault_page.change_real_confirm)
                    .hint_text("再输一遍")
                    .margin(theme::password_field_margin()),
                &mut self.vault_page.show_change_real_confirm,
                200.0,
            ));
            if ui
                .add(theme::icon_text_button(theme::Icon::Lock, "修改主密码"))
                .clicked()
            {
                self.vault_apply_change_real();
            }
        });
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);

        setting_row(
            ui,
            "第二密码",
            Some("输入第二密码进入的是空白系统；这里看不出当前是否已设置。"),
            |ui| {
                crate::ime::exempt(theme::password_field(
                    ui,
                    egui::TextEdit::singleline(&mut self.vault_page.decoy_new)
                        .hint_text("新第二密码")
                        .margin(theme::password_field_margin()),
                    &mut self.vault_page.show_decoy_new,
                    200.0,
                ));
            },
        );
        setting_row(ui, "", None, |ui| {
            crate::ime::exempt(theme::password_field(
                ui,
                egui::TextEdit::singleline(&mut self.vault_page.decoy_new_confirm)
                    .hint_text("再输一遍")
                    .margin(theme::password_field_margin()),
                &mut self.vault_page.show_decoy_new_confirm,
                200.0,
            ));
            if ui
                .add(theme::icon_text_button(theme::Icon::Lock, "设置第二密码"))
                .on_hover_text("设置或覆盖；与主密码不能相同。会重置第二密码系统的数据。")
                .clicked()
            {
                self.vault_apply_set_decoy();
            }
        });
        setting_row(ui, "", None, |ui| {
            if self.vault_page.clear_decoy_confirm {
                if ui
                    .add(theme::warning_icon_button(theme::Icon::Trash, "确认清除"))
                    .on_hover_text("清除后该密码立即失效，第二密码系统的数据一并删除。")
                    .clicked()
                {
                    self.vault_apply_clear_decoy();
                }
                if ui.button("取消").clicked() {
                    self.vault_page.clear_decoy_confirm = false;
                }
            } else if ui
                .button("清除第二密码")
                .on_hover_text("无论之前是否设置过，都把第二密码槽位置成空白。")
                .clicked()
            {
                self.vault_page.clear_decoy_confirm = true;
            }
        });
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);

        self.vault_notice(ui);
        ui.add_space(4.0);
        setting_row(
            ui,
            "停用密码保护",
            Some(
                "锁定后输入一次密码，把全部本机数据解密回明文并删除应用锁。历史副本、SSD 残留与系统快照不能撤回；停用后同机其他用户或拿到磁盘的人可直接读取。",
            ),
            |ui| {
                if self.vault_page.disable_confirm {
                    ui.colored_label(
                        theme::danger(),
                        "停用会一次性解除所有数据的加密；如有第二密码系统，必须先清除第二密码。",
                    );
                    if ui
                        .add(theme::warning_icon_button(
                            theme::Icon::TriangleAlert,
                            "确认停用",
                        ))
                        .clicked()
                    {
                        self.vault_apply_disable();
                    }
                    if ui.button("取消").clicked() {
                        self.vault_page.disable_confirm = false;
                    }
                } else if ui.button("停用密码保护…").clicked() {
                    self.vault_page.disable_confirm = true;
                }
            },
        );
    }

    fn vault_notice(&mut self, ui: &mut egui::Ui) {
        if let Some((text, ok)) = self.vault_page.notice.clone() {
            let color = if ok {
                theme::success()
            } else {
                theme::danger()
            };
            setting_note_colored(ui, &text, color);
        }
    }

    fn notice_vault(&mut self, text: String) {
        self.vault_page.notice = Some((text, true));
    }

    fn fail_vault(&mut self, error: impl std::fmt::Display) {
        self.vault_page.notice = Some((error.to_string(), false));
    }

    /// 刚在设置页启用了密码保护：立即把磁盘上的明文数据迁成密文。
    ///
    /// 迁移要换掉稿件库文件（SQLCipher 重新导出），工作区里的连接必须先关掉，
    /// 所以这条请求由**外壳**执行（见 `AppShell::run`）：先存盘 → 丢弃工作区 →
    /// 后台迁移 → 重建工作区。推迟到下次解锁等于让磁盘上的正文多敞开一段时间，
    /// 与「拷走配置目录就能翻看正文」的威胁模型直接冲突。
    fn vault_apply_enable(&mut self) {
        self.vault_apply_enable_inner();
    }

    /// 测试用入口：填好主/第二密码后走“启用密码保护”。
    #[cfg(test)]
    pub(crate) fn vault_enable_with_for_test(&mut self, real: &str, decoy: Option<&str>) {
        self.vault_page.enable_real = real.to_string();
        self.vault_page.enable_real_confirm = real.to_string();
        self.vault_page.with_decoy = decoy.is_some();
        if let Some(decoy) = decoy {
            self.vault_page.enable_decoy = decoy.to_string();
            self.vault_page.enable_decoy_confirm = decoy.to_string();
        }
        self.vault_apply_enable_inner();
    }

    fn vault_apply_enable_inner(&mut self) {
        let page = &mut self.vault_page;
        if page.enable_real != page.enable_real_confirm {
            page.notice = Some(("两次输入的主密码不一致。".into(), false));
            return;
        }
        if page.with_decoy && page.enable_decoy != page.enable_decoy_confirm {
            page.notice = Some(("两次输入的第二密码不一致。".into(), false));
            return;
        }
        // 密码强度先在本地校验一遍，给出具体是哪一条不满足。
        if let Err(error) = crate::password_policy::validate_lock(&page.enable_real) {
            self.fail_vault(format!("主密码不合要求：{error}"));
            return;
        }
        if page.with_decoy
            && let Err(error) = crate::password_policy::validate_lock(&page.enable_decoy)
        {
            self.fail_vault(format!("第二密码不合要求：{error}"));
            return;
        }
        let real = page.enable_real.clone();
        let decoy = page
            .with_decoy
            .then(|| page.enable_decoy.clone())
            .filter(|password| !password.is_empty());
        match Vault::create(&real, decoy.as_deref(), false) {
            Ok((_, Some(unlocked))) => {
                // 全新 DEK 意味着旧诱饵数据从此不可读。**先立锁成功、再擦旧文件**：
                // 密码不合规或写盘失败时不能先把旧诱饵数据毁掉。
                if decoy.is_some() {
                    storage::wipe_slot_files(DataSlot::Decoy);
                }
                // 本会话继续按明文开库（磁盘数据还没迁）；配置类文件从下一次
                // 保存起就密封。数据迁移安排在下次解锁，由闸门完成。
                crate::vault::set_key_handle_for_slot(*unlocked.dek, false, DataSlot::Real);
                self.vault_locked = true;
                let page = &mut self.vault_page;
                page.enable_real.clear();
                page.enable_real_confirm.clear();
                page.enable_decoy.clear();
                page.enable_decoy_confirm.clear();
                page.notice = Some(("密码保护已启用；正在把现有数据加密到磁盘。".into(), true));
                // 立刻加密，不等下次解锁。
                self.request_enable_encrypt();
            }
            Ok((_, None)) => self.fail_vault("锁设置保存失败，请重试"),
            Err(error) => self.fail_vault(format!("{error:#}")),
        }
    }

    fn vault_apply_change_real(&mut self) {
        let page = &mut self.vault_page;
        if page.change_real != page.change_real_confirm {
            page.notice = Some(("两次输入的主密码不一致。".into(), false));
            return;
        }
        // 新密码按同一套强度规则校验（改密不能成为绕过强度要求的口子）。
        if let Err(error) = crate::password_policy::validate_lock(&page.change_real) {
            self.fail_vault(format!("新主密码不合要求：{error}"));
            return;
        }
        let password = page.change_real.clone();
        // 改密只换包裹：把当前 DEK 用新密码裹回去，数据文件一个都不动。
        let Some(handle) = crate::vault::key_handle() else {
            self.fail_vault("当前状态无法修改密码，请重启应用后再试");
            return;
        };
        let current_dek = *handle.dek();
        match Vault::load()
            .and_then(|mut vault| vault.set_password(DataSlot::Real, &password, Some(&current_dek)))
        {
            Ok(_) => {
                let page = &mut self.vault_page;
                page.change_real.clear();
                page.change_real_confirm.clear();
                page.notice = Some(("主密码已修改。".into(), true));
            }
            Err(error) => self.fail_vault(format!("{error:#}")),
        }
    }

    fn vault_apply_set_decoy(&mut self) {
        let page = &mut self.vault_page;
        if page.decoy_new != page.decoy_new_confirm {
            page.notice = Some(("两次输入的第二密码不一致。".into(), false));
            return;
        }
        // 第二密码同样按强度规则校验：它也是一把真钥匙，弱密码等于白设。
        if let Err(error) = crate::password_policy::validate_lock(&page.decoy_new) {
            self.fail_vault(format!("第二密码不合要求：{error}"));
            return;
        }
        let password = page.decoy_new.clone();
        let had_bio = crate::biometric::is_enrolled();
        page.bio_just_enabled = false;
        // 第二密码总是配一把全新 DEK——等于重置第二密码系统。先设置成功再擦
        // 旧诱饵数据：密码校验失败或写盘失败时不能毁掉原有诱饵系统。
        match Vault::load()
            .and_then(|mut vault| vault.set_password(DataSlot::Decoy, &password, None))
        {
            Ok(_) => {
                storage::wipe_slot_files(DataSlot::Decoy);
                let page = &mut self.vault_page;
                page.decoy_new.clear();
                page.decoy_new_confirm.clear();
                page.notice = Some((
                    if had_bio {
                        "第二密码已设置；指纹解锁已自动关闭。"
                    } else {
                        "第二密码已设置。"
                    }
                    .into(),
                    true,
                ));
            }
            Err(error) => self.fail_vault(format!("{error:#}")),
        }
    }

    fn vault_apply_clear_decoy(&mut self) {
        match Vault::load().and_then(|mut vault| vault.clear_decoy()) {
            Ok(()) => {
                self.vault_page.clear_decoy_confirm = false;
                self.notice_vault("第二密码已清除，诱饵系统的数据文件已删除。".into());
            }
            Err(error) => self.fail_vault(format!("{error:#}")),
        }
    }

    fn vault_apply_disable(&mut self) {
        // 停用 = 解密回明文：先标记，再锁定；锁屏输入一次密码完成数据库解密，
        // 之后删锁文件、写「暂不设置」标记，回到无密码状态。
        //
        // 第二密码系统若还有加密数据，停用删锁后那些数据永远解不开，应用下次
        // 启动还会被判成「锁文件丢失」。必须先清掉第二密码（或从备份恢复）。
        if crate::vault::slot_has_encrypted_data(crate::storage::DataSlot::Decoy) {
            self.fail_vault(
                "第二密码系统仍有加密数据：请先点「清除第二密码」，或从备份恢复后再停用密码保护。",
            );
            return;
        }
        match crate::vault::request_disable() {
            Ok(()) => {
                self.vault_page.disable_confirm = false;
                self.notice_vault("已申请停用：应用即将锁定，输入一次密码完成解密。".into());
                self.request_lock();
            }
            Err(error) => self.fail_vault(format!("{error:#}")),
        }
    }

    /// 「指纹解锁」行（仅 Windows 调用）：已开启可关闭；未开启时用主密码 + 未设第二密码确认开启。
    fn vault_biometric_ui(&mut self, ui: &mut egui::Ui) {
        self.poll_bio_enroll(ui);
        if self.vault_page.bio_task.is_some() {
            setting_row(ui, "指纹解锁", None, |ui| {
                ui.spinner();
                ui.label("正在验证主密码并生成指纹凭据…");
            });
            ui.add_space(10.0);
            return;
        }
        if crate::biometric::is_enrolled() {
            setting_row(
                ui,
                "指纹解锁",
                Some(
                    "已开启并默认优先：启动与锁定会自动弹一次指纹验证；取消后可直接输密码。改主密码不影响；设置第二密码会自动关闭。",
                ),
                |ui| {
                    if ui
                        .add(theme::icon_text_button(theme::Icon::Lock, "立即锁定体验"))
                        .on_hover_text("立即保存并锁定工作区，随即弹出指纹验证")
                        .clicked()
                    {
                        self.vault_page.bio_just_enabled = false;
                        self.request_lock();
                    }
                    if ui.button("关闭指纹解锁").clicked() {
                        crate::biometric::clear_binding();
                        self.vault_page.bio_just_enabled = false;
                        self.notice_vault("指纹解锁已关闭，锁屏将只使用访问密码。".into());
                    }
                },
            );
            ui.add_space(10.0);
            return;
        }
        if crate::vault::disable_marker_present() {
            setting_row(
                ui,
                "指纹解锁",
                Some("已申请停用密码保护，请先完成或取消停用后再设置指纹解锁。"),
                |_ui| {},
            );
            ui.add_space(10.0);
            return;
        }
        setting_row(
            ui,
            "指纹解锁",
            Some(
                "用笔记本指纹通过 Windows Hello 解锁，不用每次输入长密码。仅限未设置第二密码时开启。",
            ),
            |ui| {
                crate::ime::exempt(theme::password_field(
                    ui,
                    egui::TextEdit::singleline(&mut self.vault_page.bio_password)
                        .hint_text("输入当前主密码确认")
                        .margin(theme::password_field_margin()),
                    &mut self.vault_page.show_bio_password,
                    220.0,
                ));
            },
        );
        setting_row(ui, "", None, |ui| {
            ui.checkbox(
                &mut self.vault_page.bio_confirm_no_decoy,
                "确认未设置第二密码",
            )
            .on_hover_text(
                "指纹解锁只绑定主密码系统；若设过第二密码，请先点下方「清除第二密码」。",
            );
            let ready =
                self.vault_page.bio_confirm_no_decoy && !self.vault_page.bio_password.is_empty();
            if ui
                .add_enabled(ready, egui::Button::new("开启指纹解锁"))
                .on_hover_text(
                    "由本机 Windows 账户保护凭据；开启后锁定优先弹指纹。若之后设置第二密码会自动关闭。",
                )
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.vault_apply_enable_biometric(&ctx);
            }
        });
        setting_note(
            ui,
            "安全提示：凭据由本机 DPAPI 绑定当前 Windows 账户，换机或拷走配置目录解不开；他人能使用你的 Windows 会话时，安全边界等同于 Windows 登录。",
        );
        ui.add_space(10.0);
    }

    fn poll_bio_enroll(&mut self, ui: &mut egui::Ui) {
        let Some(task) = self.vault_page.bio_task.as_ref() else {
            return;
        };
        match task.rx.try_recv() {
            Ok(Ok(message)) => {
                self.vault_page.bio_task = None;
                self.vault_page.bio_confirm_no_decoy = false;
                self.vault_page.bio_just_enabled = true;
                self.notice_vault(message);
            }
            Ok(Err(error)) => {
                self.vault_page.bio_task = None;
                self.vault_page.bio_just_enabled = false;
                self.fail_vault(error);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(200));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.vault_page.bio_task = None;
                self.fail_vault("指纹解锁设置任务异常中断，请重试");
            }
        }
    }

    fn vault_apply_enable_biometric(&mut self, ctx: &egui::Context) {
        let page = &mut self.vault_page;
        if page.bio_task.is_some() {
            return;
        }
        if !page.bio_confirm_no_decoy {
            page.notice = Some(("请先勾选确认当前没有设置第二密码。".into(), false));
            return;
        }
        if page.bio_password.is_empty() {
            page.notice = Some(("请输入当前主密码以开启指纹解锁。".into(), false));
            return;
        }
        let password = std::mem::take(&mut self.vault_page.bio_password);
        let dir = match storage::config_dir() {
            Ok(dir) => dir,
            Err(error) => {
                self.fail_vault(format!("无法确定配置目录：{error:#}"));
                return;
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            // 先确认系统 Windows Hello 真能用再写凭据：否则每次锁屏自动弹必失败的验证框。
            let result = if !crate::biometric::hello_available() {
                Err("未检测到可用的 Windows Hello。请先在 Windows「设置 → 账户 → 登录选项」中录入指纹并设置 PIN，再回来开启。".to_string())
            } else {
                crate::biometric::enroll_in_dir(&dir, &password).map(|()| {
                    "指纹解锁已开启：启动与锁定将优先弹出指纹验证，访问密码始终可用。".to_string()
                })
            };
            let _ = tx.send(result);
            wake.request_repaint();
        });
        self.vault_page.bio_task = Some(BioEnrollTask { rx });
    }
}
