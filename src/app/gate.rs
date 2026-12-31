//! 闸门外壳：锁屏 / 首次引导在前，解锁成功后才构造真正的工作区
//! （`GongwenApp`）。外壳只持有锁屏状态与启动参数；`GongwenApp` 里的全部
//! 数据都在解锁之后才会被读进内存，锁定（手动或闲置超时）时整个丢弃。
//!
//! 设计不变量（docs/security-lock-design.md）：
//! - 错误文案只有统一的「密码不正确」，不区分「没有这个密码」；
//! - 锁文件形状恒定，界面不显示「是否设置了第二密码」；
//! - 诱饵密码进入的空白系统与真实系统共用同一套界面，只是数据槽位不同。

use super::GongwenApp;
use crate::models::{DiagramTheme, EnvironmentPolicy, FontConfig, PaperMode};
use crate::storage::{self, DataSlot};
use crate::theme;
use crate::vault::{Probe, Vault};
use eframe::egui;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

mod backdrop;

/// 只存外壳外观，不存数据槽、稿件、密码或密钥。
#[derive(serde::Serialize, serde::Deserialize)]
struct ShellPreferences {
    size: [f32; 2],
    position: Option<[f32; 2]>,
    maximized: bool,
    fullscreen: bool,
    theme: crate::models::ThemeName,
    /// 手动主题还是「明暗跟随系统」。旧版本的外壳偏好没有这一项：缺省跟
    /// `AppConfig::default()` 一样跟随系统，否则升级后锁屏会停在手动主题、
    /// 解锁后工作区却按系统明暗换色。
    #[serde(default = "crate::models::follow_system_theme_default")]
    follows_system: bool,
    /// 锁屏同样按用户的界面字体排版；启用应用锁后配置密封，只能从外壳偏好取。
    /// 只记界面主字体（不记编辑器、公文各角色等其他字体路径）。
    #[serde(default)]
    ui_font: crate::models::FontChoice,
    /// 锁屏同样沿用全局界面缩放，冷启动与运行中锁定不跳比例。
    #[serde(default = "default_shell_ui_scale")]
    ui_scale: f32,
}
const SHELL_KEY: &str = "gongwen_shell_v1";

fn default_shell_ui_scale() -> f32 {
    1.0
}

impl ShellPreferences {
    fn appearance(&self) -> storage::ShellAppearance {
        storage::ShellAppearance {
            theme: self.theme,
            follows_system: self.follows_system,
            fonts: FontConfig {
                ui_font: self.ui_font.clone(),
                ..FontConfig::default()
            },
            ui_scale: clamp_shell_ui_scale(self.ui_scale),
        }
    }
}

fn clamp_shell_ui_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(crate::models::UI_SCALE_MIN, crate::models::UI_SCALE_MAX)
    } else {
        default_shell_ui_scale()
    }
}

fn default_shell_appearance() -> storage::ShellAppearance {
    storage::ShellAppearance {
        theme: crate::models::ThemeName::default(),
        follows_system: crate::models::follow_system_theme_default(),
        fonts: FontConfig::default(),
        ui_scale: default_shell_ui_scale(),
    }
}

/// 锁屏外观来源：明文配置（配置未密封时）优先，其次是上次退出记下的外壳偏好，
/// 两边都没有就按 `AppConfig` 的默认值（跟随系统明暗）。
fn shell_appearance_for(
    disk: Option<storage::ShellAppearance>,
    preferences: Option<&ShellPreferences>,
) -> storage::ShellAppearance {
    disk.or_else(|| preferences.map(ShellPreferences::appearance))
        .unwrap_or_else(default_shell_appearance)
}

/// 锁屏用哪套配色：跟随系统时按系统明暗选预设（浅色月白 / 深色北欧），
/// 否则用记录下来的手动主题。系统还没报告明暗时先用手动主题，下一帧再校正。
fn gate_theme_name(
    manual: crate::models::ThemeName,
    follows_system: bool,
    system: Option<egui::Theme>,
) -> crate::models::ThemeName {
    theme::resolve_theme(manual, follows_system, system)
}

/// 清掉控件级记忆（弹窗、焦点、编辑撤销栈、滚动位置），准备换数据槽或退回锁屏。
///
/// 不能直接把 `Memory` 换成 `egui::Memory::default()`：`Memory` 里的 `options`
/// 同时装着主题明暗偏好、亮/暗两套全局样式、界面缩放与原生标题栏跟随等**进程级
/// 外观**。整块重置后，锁屏卡片仍按 `theme::surface()` 画，输入框却退回 egui 内建
/// 配色——深色系统上就是一块纯黑底、浅色系统上是另一套灰底，明暗与卡片对不上。
/// 这里只保留外观选项，其余控件状态照旧清空。
fn reset_widget_memory(ctx: &egui::Context) {
    let options = ctx.options(|options| options.clone());
    ctx.memory_mut(|memory| {
        *memory = egui::Memory::default();
        memory.options = options;
    });
}

/// 外壳持有的启动参数：解锁成功后才交给工作区。锁屏期间双击 .gwx 之类
/// 转交进来的请求排队等解锁，不绕过闸门。
#[derive(Default)]
struct StartupBundle {
    startup_imports: Option<Vec<PathBuf>>,
    instance: Option<crate::single_instance::Instance>,
    forwarded_requests: Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
    macos_titlebar_metrics: Option<crate::macos_window::NativeTitlebarMetrics>,
}

type WorkspaceResources = (
    Vec<PathBuf>,
    Option<crate::single_instance::Instance>,
    Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
    Option<crate::macos_window::NativeTitlebarMetrics>,
);

impl StartupBundle {
    fn take_workspace_resources(&mut self) -> WorkspaceResources {
        (
            self.startup_imports.take().unwrap_or_default(),
            self.instance.take(),
            self.forwarded_requests.take(),
            self.macos_titlebar_metrics,
        )
    }

    fn retain_lifecycle(
        &mut self,
        instance: Option<crate::single_instance::Instance>,
        forwarded_requests: Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
    ) {
        self.instance = instance;
        self.forwarded_requests = forwarded_requests;
    }
}

enum ShellPhase {
    Gate(GateState),
    Unlocking(UnlockState),
    Ready(Box<GongwenApp>),
}

struct UnlockState {
    rx: std::sync::mpsc::Receiver<Result<Option<crate::vault::Unlocked>, String>>,
    veiled: bool,
    recover_environment: bool,
    /// 本次解锁来自指纹（Windows Hello + DPAPI）：错误不判为锁文件损坏，
    /// 也不允许触发停用解密或环境策略恢复。
    biometric: bool,
    /// 本次验证开始时间：指纹解锁给 2 分钟超时兜底，避免用户不处理系统弹窗时锁屏永久转圈。
    started_at: Instant,
    /// 指纹验证的主动取消句柄：用户点「改用访问密码」、按 Esc 或超时时关掉系统弹窗。
    cancel: Option<crate::biometric::BioCancelToken>,
    environment_block: Option<String>,
    environment_block_auto_clear: bool,
}

/// 启动探测和用户选择对应的界面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GateMode {
    /// 首次启动，选择是否启用应用锁。
    FirstRun,
    /// 用户主动选择加密后设置新密码。
    SetupPassword,
    /// 正常待解锁。
    Unlock,
    /// 锁文件损坏：不许猜着解锁，只能清除后重启。
    Broken,
}

struct GateState {
    mode: GateMode,
    password: String,
    confirm: String,
    plaintext_acknowledged: bool,
    decoy: String,
    decoy_confirm: String,
    with_decoy: bool,
    /// 统一的失败文案：密码错误、两次输入不一致、锁文件异常都走这里，
    /// 不区分类别。
    error: Option<String>,
    /// 中性提示（例如「已取消停用申请」），不是错误、不用危险色。
    notice: Option<String>,
    environment_block: Option<String>,
    environment_block_auto_clear: bool,
    /// 首帧把焦点放进第一个密码框。
    focused: bool,
    show_password: bool,
    show_confirm: bool,
    show_decoy: bool,
    show_decoy_confirm: bool,
    /// Runtime lock veils the existing window with unreadable abstract layout masses.
    veiled: bool,
    /// 损坏锁设置已清除：等用户重启，不再给别的出路。
    cleared: bool,
    /// 磁盘上有加密数据、但锁文件缺失/为空：没有密钥就绝不进工作区。
    /// 只给恢复指引，不提供「清除锁设置」这种会丢数据的按钮。
    lock_lost: bool,
    /// 正在后台跑的数据处理（密码校验 / 明文→密文迁移 / 停用解密）：
    /// 期间锁屏只显示进度，完成后才进工作区。
    working: Option<GateWorking>,
}

/// 闸门上的后台任务：密码派生、数据密钥搬运都不占用界面事件循环。
struct GateWorking {
    title: String,
    kind: WorkKind,
    slot: DataSlot,
    rx: std::sync::mpsc::Receiver<Result<(), String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkKind {
    /// 解锁 / 启用后的明文→密文迁移。完成后按槽位进加密工作区。
    Encrypt,
    /// 停用的最后一步：密文→明文。完成后删锁文件、进明文工作区。
    Disable,
}

impl GateState {
    /// 撤销停用申请后清掉旧错误，换成中性提示。
    fn exception_notice(&mut self) {
        self.error = None;
        self.notice = Some("已取消停用申请；请正常输入密码解锁。".into());
    }

    fn first_run() -> Self {
        Self {
            mode: GateMode::FirstRun,
            password: String::new(),
            confirm: String::new(),
            plaintext_acknowledged: false,
            decoy: String::new(),
            decoy_confirm: String::new(),
            with_decoy: false,
            error: None,
            notice: None,
            environment_block: None,
            environment_block_auto_clear: false,
            focused: false,
            show_password: false,
            show_confirm: false,
            show_decoy: false,
            show_decoy_confirm: false,
            veiled: false,
            cleared: false,
            lock_lost: false,
            working: None,
        }
    }

    fn unlock() -> Self {
        Self {
            mode: GateMode::Unlock,
            ..Self::first_run()
        }
    }

    fn setup_password() -> Self {
        Self {
            mode: GateMode::SetupPassword,
            ..Self::first_run()
        }
    }

    fn submit_password_setup(&mut self) -> Option<GateOutcome> {
        if self.password != self.confirm {
            self.error = Some("两次输入的访问密码不一致。".into());
            return None;
        }
        if self.with_decoy && self.decoy != self.decoy_confirm {
            self.error = Some("两次输入的第二密码不一致。".into());
            return None;
        }
        Some(GateOutcome::Setup {
            real: self.password.clone(),
            decoy: self.with_decoy.then(|| self.decoy.clone()),
        })
    }

    fn broken() -> Self {
        Self {
            mode: GateMode::Broken,
            ..Self::first_run()
        }
    }

    /// 锁文件丢失/为空，但磁盘上已有加密数据：拒绝进入，给恢复指引。
    fn lock_lost() -> Self {
        Self {
            mode: GateMode::Broken,
            lock_lost: true,
            ..Self::first_run()
        }
    }
}

/// 磁盘上是否已有加密形态的数据（真实槽或诱饵槽）。锁文件丢失时靠它拒绝
/// 以「没有密钥」的工作区进入，避免把密封配置当损坏文件改名、再写回明文。
fn encrypted_data_on_disk() -> bool {
    crate::vault::slot_has_encrypted_data(DataSlot::Real)
        || crate::vault::slot_has_encrypted_data(DataSlot::Decoy)
}

/// 停用应用锁会删掉锁文件；另一套密码系统的密文从此再也没有 DEK。停用前
/// 必须确认另一槽没有加密数据，否则重启会被判成「锁文件丢失」而永久进不去。
fn other_slot_has_encrypted_data(slot: DataSlot) -> bool {
    match slot {
        DataSlot::Real => crate::vault::slot_has_encrypted_data(DataSlot::Decoy),
        DataSlot::Decoy => crate::vault::slot_has_encrypted_data(DataSlot::Real),
    }
}

/// 锁屏这一次交互要外壳做的事。
enum GateOutcome {
    Unlock(String),
    Biometric,
    RecoverEnvironment(String),
    Setup { real: String, decoy: Option<String> },
    SkipSetup,
    ClearBroken,
}

struct EnvironmentLock {
    reason: String,
    error: Option<String>,
    last_save_attempt: Option<Instant>,
    confirm_exit: bool,
    exit_requested: bool,
}

#[derive(Clone, Copy)]
enum EnvironmentExitAction {
    None,
    Ask,
    Cancel,
    Exit,
}

/// 应用外壳：先过闸门，再进工作区。
pub(crate) struct AppShell {
    phase: ShellPhase,
    startup: Option<StartupBundle>,
    compact_startup: bool,
    saved_workspace_rect: Option<egui::Rect>,
    saved_maximized: bool,
    saved_fullscreen: bool,
    /// 锁屏外观是否跟随系统明暗。启用应用锁后配置是密文，锁屏读不到
    /// `theme_follows_system`，只能沿用上次退出时记下的值（解锁后再按槽位配置纠正）。
    gate_follows_system: bool,
    /// 锁屏的手动主题名（跟随系统时作为系统未报告明暗的回退）。
    gate_theme: crate::models::ThemeName,
    /// 锁屏已套用的 Omarchy 配色版本，用于后台轮询换主题时重套。
    gate_omarchy_generation: u64,
    /// 锁屏（冷启动时）沿用的界面字体与全局缩放；运行中锁定由工作区留下。
    gate_fonts: FontConfig,
    gate_ui_scale: f32,
    unlock_fade_started: Option<f64>,
    environment: crate::environment::Monitor,
    capture_guard: crate::environment::CaptureGuard,
    environment_policy: EnvironmentPolicy,
    trusted_devices: BTreeSet<crate::environment::DeviceIdentity>,
    environment_violation: Option<crate::environment::Violation>,
    environment_lock: Option<EnvironmentLock>,
    /// 本进程主窗口 HWND（非 Windows 为 0）：指纹弹窗挂到它名下，保证在界面上方且弹窗获焦。
    app_hwnd: usize,
    /// 下一次自动发起指纹验证的时间点（每次锁定周期最多一次；取消后绝不在本周期重弹）。
    auto_biometric_at: Option<Instant>,
}

/// 从 eframe 窗口句柄里取出本进程 Win32 HWND（仅用于给系统弹窗指定属主，不做跨进程操作）。
fn main_window_hwnd(cc: &eframe::CreationContext<'_>) -> usize {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
        cc.window_handle()
            .ok()
            .and_then(|handle| match handle.as_raw() {
                RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as usize),
                _ => None,
            })
            .unwrap_or(0)
    }
    #[cfg(not(windows))]
    {
        let _ = cc;
        0
    }
}

impl AppShell {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        startup_imports: Vec<PathBuf>,
        instance: Option<crate::single_instance::Instance>,
        window: crate::DeferredWindowState,
    ) -> Self {
        // 主题先装起来：锁屏也要跟随主题。此时只能只读探真实系统的配置
        // （诱饵槽位的主题等解锁后按槽位配置重套）；配置被应用锁密封时读不到，
        // 再退回上次退出时记下的外壳偏好（只有外观，不含槽位与密钥）。
        let preferences = cc
            .storage
            .and_then(|storage| eframe::get_value::<ShellPreferences>(storage, SHELL_KEY));
        let storage::ShellAppearance {
            theme: shell_theme,
            follows_system: gate_follows_system,
            fonts: gate_fonts,
            ui_scale: gate_ui_scale,
        } = shell_appearance_for(storage::peek_shell_appearance(), preferences.as_ref());
        let _ = theme::omarchy::refresh();
        let gate_omarchy_generation = theme::omarchy::generation();
        theme::set_current(gate_theme_name(
            shell_theme,
            gate_follows_system,
            cc.egui_ctx.system_theme(),
        ));
        theme::set_current_paper(PaperMode::Follow);
        crate::mermaid::set_theme(DiagramTheme::Auto);
        super::clipboard::configure(&cc.egui_ctx);
        cc.egui_ctx.options_mut(|options| {
            options.zoom_factor = gate_ui_scale;
            options.zoom_with_keyboard = false;
        });
        theme::configure_fonts(&cc.egui_ctx, &gate_fonts);
        theme::configure_icons(&cc.egui_ctx);
        theme::configure_style(&cc.egui_ctx);
        theme::omarchy::start_watcher(&cc.egui_ctx);
        let macos_titlebar_metrics = crate::macos_window::configure_native_titlebar(cc);
        // 配置目录与已知子目录收紧到仅本人可访问（Unix，尽力而为）。
        crate::storage::harden_permissions();
        // 解锁前先清一次应用自己的明文缓存（旧预览、打印副本、花脸稿预览）：
        // 崩溃/强杀留下的明文不该等下次解锁才消失。
        crate::app::manuscript_ui::purge_plaintext_caches();

        let app_hwnd = main_window_hwnd(cc);

        let startup = StartupBundle {
            startup_imports: Some(startup_imports),
            instance,
            macos_titlebar_metrics,
            ..Default::default()
        };
        let shell = Self {
            phase: ShellPhase::Gate(GateState::first_run()),
            startup: Some(startup),
            compact_startup: false,
            saved_workspace_rect: Some(egui::Rect::from_min_size(
                preferences
                    .as_ref()
                    .and_then(|p| p.position)
                    .map(egui::Pos2::from)
                    .or(window.position)
                    .unwrap_or(egui::pos2(80.0, 60.0)),
                preferences
                    .as_ref()
                    .map(|p| egui::vec2(p.size[0], p.size[1]))
                    .or(window.inner_size)
                    .unwrap_or(egui::vec2(1280.0, 820.0))
                    .max(egui::vec2(760.0, 600.0)),
            )),
            saved_maximized: preferences
                .as_ref()
                .map_or(window.maximized, |p| p.maximized),
            saved_fullscreen: preferences
                .as_ref()
                .map_or(window.fullscreen, |p| p.fullscreen),
            gate_follows_system,
            gate_theme: shell_theme,
            gate_omarchy_generation,
            gate_fonts,
            gate_ui_scale,
            unlock_fade_started: None,
            environment: crate::environment::Monitor::start(&cc.egui_ctx),
            capture_guard: crate::environment::CaptureGuard::new(cc),
            environment_policy: EnvironmentPolicy::default(),
            trusted_devices: BTreeSet::new(),
            environment_violation: None,
            environment_lock: None,
            app_hwnd,
            auto_biometric_at: None,
        };
        shell.boot_from_disk(&cc.egui_ctx)
    }

    fn boot_from_disk(mut self, ctx: &egui::Context) -> Self {
        match Vault::probe() {
            // 没有锁文件：只有在磁盘上也没有加密数据时才走首次设置；否则绝不能
            // 以「没有密钥」的工作区进入（那会把密封配置当损坏改名并写回明文）。
            Probe::Absent => {
                if encrypted_data_on_disk() {
                    self.phase = ShellPhase::Gate(GateState::lock_lost());
                }
            }
            Probe::Skipped => {
                if encrypted_data_on_disk() {
                    self.phase = ShellPhase::Gate(GateState::lock_lost());
                } else {
                    self.boot_direct_mut(ctx);
                }
            }
            Probe::Locked => {
                self.compact_gate(ctx);
                self.compact_startup = true;
                self.phase = ShellPhase::Gate(GateState::unlock());
                // 优先默认指纹：窗口尺寸/位置调整好后再弹系统指纹框，不用用户多点一次。
                self.schedule_auto_biometric(Duration::from_millis(300));
            }
            Probe::Broken(_) => {
                self.phase = ShellPhase::Gate(GateState::broken());
            }
        }
        self
    }

    /// 未启用（或用户选过跳过）：直接进工作区，等价于旧行为。
    fn boot_direct_mut(&mut self, ctx: &egui::Context) {
        self.restore_workspace_window(ctx);
        self.enter_workspace(ctx, DataSlot::Real, None);
    }

    /// 备份恢复把整个配置目录换掉之后：先按新磁盘重新 probe，再决定闸门形态。
    /// 固定回「输密码」在恢复到无锁备份时会永远提示密码不正确。
    fn gate_after_restore(&mut self, ctx: &egui::Context) {
        // 备份恢复可能换了锁与 DEK：旧的指纹凭据绑定作废（全量备份也不携带它）。
        crate::biometric::clear_binding();
        self.auto_biometric_at = None;
        match Vault::probe() {
            Probe::Locked => {
                self.phase = ShellPhase::Gate(GateState::unlock());
            }
            Probe::Broken(_) => {
                self.phase = ShellPhase::Gate(GateState::broken());
            }
            Probe::Skipped => {
                if encrypted_data_on_disk() {
                    self.phase = ShellPhase::Gate(GateState::lock_lost());
                } else {
                    self.boot_direct_mut(ctx);
                }
            }
            Probe::Absent => {
                if encrypted_data_on_disk() {
                    self.phase = ShellPhase::Gate(GateState::lock_lost());
                } else {
                    // 恢复的是从未启用锁的备份：直接进工作区。
                    self.boot_direct_mut(ctx);
                }
            }
        }
    }

    #[cfg(test)]
    fn gate(gate: GateState, startup: Option<StartupBundle>) -> Self {
        Self {
            phase: ShellPhase::Gate(gate),
            startup,
            compact_startup: false,
            saved_workspace_rect: None,
            saved_maximized: false,
            saved_fullscreen: false,
            gate_follows_system: false,
            gate_theme: crate::models::ThemeName::default(),
            gate_omarchy_generation: theme::omarchy::generation(),
            gate_fonts: FontConfig::default(),
            gate_ui_scale: default_shell_ui_scale(),
            unlock_fade_started: None,
            environment: crate::environment::Monitor::disabled_for_test(),
            capture_guard: crate::environment::CaptureGuard::disabled_for_test(),
            environment_policy: EnvironmentPolicy::default(),
            trusted_devices: BTreeSet::new(),
            environment_violation: None,
            environment_lock: None,
            app_hwnd: 0,
            auto_biometric_at: None,
        }
    }

    fn evaluate_environment(
        &mut self,
        policy: EnvironmentPolicy,
    ) -> Option<crate::environment::Violation> {
        let capture_healthy = self
            .capture_guard
            .update(policy.enabled && policy.capture_protection);
        crate::environment::evaluate(
            self.environment.snapshot(),
            &policy,
            &self.trusted_devices,
            capture_healthy,
            Instant::now(),
        )
    }

    /// 首次启用或修改策略时的准入复核：即使候选策略关闭 fail_closed，
    /// 也必须先拿到健康且未过期的外设初始样本。
    fn evaluate_initial_environment(
        &mut self,
        policy: EnvironmentPolicy,
    ) -> Option<crate::environment::Violation> {
        let capture_healthy = self
            .capture_guard
            .update(policy.enabled && policy.capture_protection);
        crate::environment::initial_admission_violation(
            self.environment.snapshot(),
            &policy,
            &self.trusted_devices,
            capture_healthy,
            Instant::now(),
        )
    }

    fn finish_settings_save(&mut self, ctx: &egui::Context) {
        let ShellPhase::Ready(app) = &mut self.phase else {
            return;
        };
        if !std::mem::take(&mut app.save_environment_requested) {
            return;
        }
        self.poll_environment(ctx);
        if self.environment_lock.is_some() {
            paint_lock_veil(ctx, 1.0);
            return;
        }
        let ShellPhase::Ready(app) = &mut self.phase else {
            return;
        };
        let previous = app.config.environment;
        let candidate = app.environment_draft;
        if candidate.enabled && candidate != previous {
            if storage::current_slot() != DataSlot::Real
                || !app.vault_locked
                || !crate::vault::current_db_key_active()
            {
                let message = "环境策略未启用：请先启用应用锁并完成数据加密。".to_owned();
                app.config.environment = previous;
                let saved = app.try_persist();
                let persist_status = app.status.clone();
                app.status = if saved {
                    message
                } else {
                    format!("{message}；其他设置也未能保存：{persist_status}")
                };
                return;
            }
            self.trusted_devices = super::export_devices::environment_approved_identities();
            let violation = self.evaluate_initial_environment(candidate);
            let ShellPhase::Ready(app) = &mut self.phase else {
                return;
            };
            if let Some(violation) = violation {
                let message = format!("环境策略未启用：{}", violation.summary());
                app.config.environment = previous;
                let saved = app.try_persist();
                let persist_status = app.status.clone();
                app.environment_preview = message.clone();
                app.status = if saved {
                    message
                } else {
                    format!("{message}；其他设置也未能保存：{persist_status}")
                };
                return;
            }
        }
        let ShellPhase::Ready(app) = &mut self.phase else {
            return;
        };
        app.config.environment = candidate;
        if !app.try_persist() {
            app.config.environment = previous;
        }
        self.poll_environment(ctx);
        if self.environment_lock.is_some() {
            paint_lock_veil(ctx, 1.0);
        }
    }

    fn poll_environment(&mut self, ctx: &egui::Context) {
        let ready = matches!(self.phase, ShellPhase::Ready(_));
        if let ShellPhase::Ready(app) = &self.phase {
            self.environment_policy = app.environment_policy();
        }
        let policy = self.environment_policy;
        let mut violation = None;
        let mut refreshed = false;
        while self.environment.poll_next() {
            if ready && !refreshed {
                self.trusted_devices = super::export_devices::environment_approved_identities();
                refreshed = true;
            }
            if ready && policy.enabled {
                // 逐条记录明确风险，缺失与过期在排空后统一判断。
                violation = violation.or_else(|| {
                    crate::environment::evaluate_observed_risk(
                        self.environment.snapshot(),
                        &policy,
                        &self.trusted_devices,
                    )
                });
            }
        }
        let current = self.evaluate_environment(policy);
        self.environment_violation = violation.or(current);
        if let ShellPhase::Gate(gate) = &mut self.phase
            && gate.environment_block.is_some()
            && gate.environment_block_auto_clear
            && self.environment_violation.is_none()
        {
            gate.environment_block = None;
            gate.notice = Some("环境风险已排除，可重新输入密码解锁。".into());
        }
        if ready && policy.enabled {
            // 后端挂起或退出时也要检查快照时效。
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if let ShellPhase::Ready(app) = &mut self.phase {
            app.set_environment_summary(self.environment.snapshot().summary());
            let mut candidate = app.environment_draft;
            candidate.enabled = true;
            let preview = crate::environment::initial_admission_violation(
                self.environment.snapshot(),
                &candidate,
                &self.trusted_devices,
                true,
                Instant::now(),
            );
            app.environment_preview = preview.map_or_else(
                || "外设预检通过。".into(),
                |reason| format!("预检未通过：{}", reason.summary()),
            );
        }
        if self.environment_lock.is_none()
            && let Some(violation) = self.environment_violation.clone()
            && let ShellPhase::Ready(app) = &mut self.phase
        {
            app.begin_environment_lock();
            self.environment_lock = Some(EnvironmentLock {
                reason: violation.summary(),
                error: None,
                last_save_attempt: None,
                confirm_exit: false,
                exit_requested: false,
            });
        }
    }

    /// 返回 true 表示本帧完全由紧急锁定接管，不得再绘制工作区。
    fn environment_lock_frame(&mut self, ctx: &egui::Context) -> bool {
        let Some(lock) = &self.environment_lock else {
            return false;
        };
        let reason = lock.reason.clone();
        let backup_restore_running = matches!(
            &self.phase,
            ShellPhase::Ready(app) if app.backup_restore_running
        );
        if ctx.input(|input| input.viewport().close_requested()) {
            let exit_confirmed = lock.exit_requested;
            if exit_confirmed && !backup_restore_running {
                // 不发送 CancelClose：让已经二次确认的关闭真正生效。
                return true;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if let Some(lock) = &mut self.environment_lock {
                lock.exit_requested = false;
                if backup_restore_running {
                    lock.error = Some("备份恢复仍在进行，完成前不能退出应用。".into());
                } else {
                    lock.confirm_exit = true;
                }
            }
            ctx.request_repaint();
        }
        paint_lock_veil(ctx, 1.0);

        let ShellPhase::Ready(app) = &mut self.phase else {
            self.environment_lock = None;
            return false;
        };
        // 不绘制工作区，但继续消费后台终态，让停止标志和忙状态能够收敛。
        app.poll_workspace_results(ctx);
        // TaskCenter 的任务也要在锁屏期间收尾。这里漏泵时，正在准备的销毁审批表
        // 会一直占用 disposal_forms_busy，使下面的保存/退出等待永远不成立。
        app.poll_background_tasks(ctx);
        #[cfg(feature = "ai-workbench")]
        app.task_auto_queue.clear();
        if app.take_force_relock() {
            self.lock_now(ctx);
            self.gate_after_restore(ctx);
            return true;
        }
        let busy = app.any_busy();
        let allow_exit = !app.backup_restore_running;
        let save_due = self.environment_lock.as_ref().is_some_and(|lock| {
            lock.last_save_attempt
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
        });
        if !busy && save_due {
            if let Some(lock) = &mut self.environment_lock {
                lock.last_save_attempt = Some(Instant::now());
            }
            match app.save_before_lock() {
                Ok(()) => {
                    self.lock_now(ctx);
                    if let ShellPhase::Gate(gate) = &mut self.phase {
                        gate.environment_block = Some(reason);
                        gate.environment_block_auto_clear = true;
                    }
                    return true;
                }
                Err(error) => {
                    if let Some(lock) = &mut self.environment_lock {
                        lock.error = Some(format!("{error:#}"));
                    }
                }
            }
        }
        let error = self
            .environment_lock
            .as_ref()
            .and_then(|lock| lock.error.clone());
        let confirm_exit = self
            .environment_lock
            .as_ref()
            .is_some_and(|lock| lock.confirm_exit);
        match paint_environment_lock_status(
            ctx,
            &reason,
            busy,
            error.as_deref(),
            confirm_exit,
            allow_exit,
        ) {
            EnvironmentExitAction::None => {}
            EnvironmentExitAction::Ask => {
                if let Some(lock) = &mut self.environment_lock {
                    lock.confirm_exit = true;
                }
            }
            EnvironmentExitAction::Cancel => {
                if let Some(lock) = &mut self.environment_lock {
                    lock.confirm_exit = false;
                }
            }
            EnvironmentExitAction::Exit => {
                if let Some(lock) = &mut self.environment_lock {
                    lock.exit_requested = true;
                    lock.confirm_exit = false;
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        ctx.request_repaint_after(if busy {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(500)
        });
        true
    }

    /// 构造工作区并切过去。`notice` 是解锁后要放进状态栏的一句话。
    fn enter_workspace(&mut self, ctx: &egui::Context, slot: DataSlot, notice: Option<String>) {
        // 不把上一工作区的弹窗、编辑撤销栈与焦点带入另一数据槽。这里只清控件
        // 状态；全局样式随后由 `GongwenApp::new` 按该槽位的配置重新套用。
        reset_widget_memory(ctx);
        ctx.data_mut(|data| data.clear());
        super::clipboard::configure(ctx);
        if slot == DataSlot::Real
            && let Some(key) = crate::vault::key_handle().filter(|key| key.db_active())
        {
            let result = storage::read_environment_policy(&key);
            self.trusted_devices = super::export_devices::environment_approved_identities();
            while self.environment.poll_next() {}
            let (blocked, auto_clear) = match result {
                Ok(policy) => {
                    self.environment_policy = policy;
                    (
                        self.evaluate_environment(policy)
                            .map(|reason| reason.summary()),
                        true,
                    )
                }
                Err(error) => (Some(format!("无法读取环境策略：{error:#}")), false),
            };
            if let Some(reason) = blocked {
                self.lock_now(ctx);
                if self.compact_startup {
                    self.restore_workspace_window(ctx);
                    self.compact_startup = false;
                }
                if let ShellPhase::Gate(gate) = &mut self.phase {
                    gate.environment_block = Some(reason);
                    gate.environment_block_auto_clear = auto_clear;
                }
                return;
            }
        }
        storage::set_current_slot(slot);
        // 进入工作区：槽位与密钥句柄都明确，恢复配置目录写入。
        storage::set_writes_blocked(false);
        // 上次崩溃/锁屏时没能落终态的 Pi 轮次仍停在 Running：在持有密钥、
        // 尚未开始新任务的窗口里纠正一次（尽力而为，失败不阻断进入工作区）。
        #[cfg(feature = "ai-workbench")]
        let reconciled = crate::pi_agent::recovery::reconcile_interrupted_runs();
        let Some(startup) = self.startup.as_mut() else {
            return;
        };
        let (imports, instance, requests, titlebar_metrics) = startup.take_workspace_resources();
        let mut app = GongwenApp::new_unlocked(ctx, imports, instance, requests, titlebar_metrics);
        if let Some(notice) = notice {
            app.status = notice;
        }
        #[cfg(feature = "ai-workbench")]
        match reconciled {
            Ok(count) if count > 0 => {
                app.status =
                    format!("已把 {count} 个中断的智能写作轮次标记为已中断，可重新接着写。");
            }
            Err(error) => {
                // 不阻断进入工作区，但要让人知道纠正失败，避免记录一直停在 Running。
                app.status = format!("纠正中断的智能写作轮次失败：{error}");
            }
            _ => {}
        }
        self.phase = ShellPhase::Ready(Box::new(app));
        // 工作区尚未绘制就先按已保存策略复核；不合格时下一帧也只显示紧急遮蔽。
        self.poll_environment(ctx);
        ctx.memory_mut(|memory| memory.surrender_focus(egui::Id::unique("gate_password_primary")));
        self.unlock_fade_started = Some(ctx.input(|input| input.time));
        if self.compact_startup {
            self.restore_workspace_window(ctx);
            self.compact_startup = false;
        }
    }

    /// 密码派生与锁文件验证放后台；主线程继续处理 Wayland 事件。
    fn begin_unlock(&mut self, ctx: &egui::Context, password: String, recover_environment: bool) {
        // 用户已选择密码路径：取消本周期尚未触发的自动指纹弹窗，避免抢焦。
        self.auto_biometric_at = None;
        let (veiled, environment_block, environment_block_auto_clear) = match &self.phase {
            ShellPhase::Gate(gate) => (
                gate.veiled,
                gate.environment_block.clone(),
                gate.environment_block_auto_clear,
            ),
            _ => (false, None, false),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        #[cfg(test)]
        let worker_config_dir = crate::storage::config_dir().ok();
        std::thread::spawn(move || {
            #[cfg(test)]
            if let Some(dir) = worker_config_dir {
                crate::storage::set_test_config_dir_in_current_thread(dir);
            }
            let result = Vault::load()
                .map_err(|error| format!("{error:#}"))
                .map(|mut vault| vault.unlock(&password));
            let _ = tx.send(result);
            wake.request_repaint();
        });
        self.phase = ShellPhase::Unlocking(UnlockState {
            rx,
            veiled,
            recover_environment,
            biometric: false,
            started_at: Instant::now(),
            cancel: None,
            environment_block,
            environment_block_auto_clear,
        });
    }

    /// 指纹解锁：先把主窗口恢复并置前，再在后台线程弹挂在本窗口名下的 Windows Hello；
    /// 验证通过后再解 DPAPI 凭据取 DEK，主线程只接收 DEK 结果并复用 `finish_unlock` 收口
    /// （不接触密码，也不恢复环境策略）。
    fn begin_biometric_unlock(&mut self, ctx: &egui::Context) {
        self.auto_biometric_at = None;
        let (veiled, environment_block, environment_block_auto_clear) = match &self.phase {
            ShellPhase::Gate(gate) => (
                gate.veiled,
                gate.environment_block.clone(),
                gate.environment_block_auto_clear,
            ),
            _ => (false, None, false),
        };
        // 先置前主窗口再弹系统框：弹窗是主窗口的属主对话框，主窗口不在前台时系统弹窗可能落到别的应用后面。
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
        crate::biometric::bring_window_front(self.app_hwnd);

        let hwnd = self.app_hwnd;
        let dir = storage::config_dir();
        let cancel = crate::biometric::BioCancelToken::default();
        let worker_cancel = cancel.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result = dir
                .map_err(|error| format!("无法确定配置目录：{error:#}"))
                .and_then(|dir| crate::biometric::unlock_for_window(&dir, hwnd, worker_cancel));
            let mapped = result.map(|opt| {
                opt.map(|dek| crate::vault::Unlocked {
                    slot: DataSlot::Real,
                    dek,
                })
            });
            let _ = tx.send(mapped);
            wake.request_repaint();
        });
        self.phase = ShellPhase::Unlocking(UnlockState {
            rx,
            veiled,
            recover_environment: false,
            biometric: true,
            started_at: Instant::now(),
            cancel: Some(cancel),
            environment_block,
            environment_block_auto_clear,
        });
    }

    /// 到点自动发起一次指纹验证；若用户已开始输密码或锁屏状态已变化则放弃本次（不自动重排）。
    fn poll_auto_biometric(&mut self, ctx: &egui::Context) {
        let Some(due) = self.auto_biometric_at else {
            return;
        };
        let eligible = matches!(&self.phase, ShellPhase::Gate(gate)
            if fingerprint_entry_visible(gate)
                && gate.working.is_none()
                && gate.password.is_empty());
        if !eligible {
            self.auto_biometric_at = None;
        } else {
            let now = Instant::now();
            if now >= due {
                self.begin_biometric_unlock(ctx);
            } else {
                ctx.request_repaint_after(due.saturating_duration_since(now));
            }
        }
    }

    /// 开启过指纹后，把「本次进入锁屏自动弹一次指纹」排上日程；到点时若用户已经在输密码、
    /// 出现环境阻断或停用申请，就自动放弃本次自动弹窗。
    fn schedule_auto_biometric(&mut self, delay: Duration) {
        if crate::biometric::platform_supported() && crate::biometric::is_enrolled() {
            self.auto_biometric_at = Some(Instant::now() + delay);
        } else {
            self.auto_biometric_at = None;
        }
    }

    /// 中途放弃指纹验证（改用密码、Esc 或超时）：关掉系统指纹弹窗、丢弃后台结果通道，
    /// 回到干净的密码表单并把焦点交给密码框。
    fn abort_biometric_to_password(&mut self, notice: Option<String>) {
        let ShellPhase::Unlocking(state) = &self.phase else {
            return;
        };
        if !state.biometric {
            return;
        }
        if let Some(token) = &state.cancel {
            token.cancel();
        }
        let mut gate = GateState::unlock();
        gate.veiled = state.veiled;
        gate.environment_block = state.environment_block.clone();
        gate.environment_block_auto_clear = state.environment_block_auto_clear;
        gate.notice = notice;
        self.phase = ShellPhase::Gate(gate);
    }

    /// 起一个闸门后台任务：数据密钥进句柄，搬运在线程里跑，锁屏显示进度。
    /// Disable 的句柄立刻按密文开库（磁盘已是密文）；Encrypt 此刻 db_active=false，
    /// 迁移完成才切 true。
    fn begin_work(
        &mut self,
        ctx: &egui::Context,
        kind: WorkKind,
        slot: DataSlot,
        dek: [u8; 32],
        title: &str,
    ) {
        let veiled = matches!(&self.phase, ShellPhase::Gate(gate) if gate.veiled);
        let wake = ctx.clone();
        // 先切槽位，再用**显式槽位**创建句柄：句柄绑定的槽位必须与磁盘路径一致，
        // 不能依赖「先设句柄、后切槽位」的调用顺序（诱饵密码会拿到 Real 句柄）。
        crate::resources::close();
        crate::storage::set_current_slot(slot);
        crate::vault::set_key_handle_for_slot(dek, kind == WorkKind::Disable, slot);
        // 迁移/停用任务要在槽位与密钥都明确之后写盘，放行配置目录写入。
        crate::storage::set_writes_blocked(false);
        let (tx, rx) = std::sync::mpsc::channel();
        // 把刚设置好的同一份句柄（保留 unlock_id）与配置目录带进搬运线程，
        // 不再用 set_key_handle_for_slot 在 worker 里重新生成 unlock_id。
        let worker_ctx = crate::app::import_flow::WorkerContextSnapshot::capture();
        std::thread::spawn(move || {
            let _worker_scope = worker_ctx.enter();
            let result = match kind {
                WorkKind::Encrypt => crate::vault::ensure_slot_encrypted(),
                WorkKind::Disable => crate::vault::decrypt_slot_files(),
            }
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
            wake.request_repaint();
        });
        let mut gate = GateState::unlock();
        gate.veiled = veiled;
        gate.working = Some(GateWorking {
            title: title.to_string(),
            kind,
            slot,
            rx,
        });
        self.phase = ShellPhase::Gate(gate);
    }

    /// 后台任务收尾：成功才切工作区；失败回到锁屏并给提示
    ///（两类迁移都幂等，重输密码会接着收拾残局）。
    fn finish_work(
        &mut self,
        ctx: &egui::Context,
        kind: WorkKind,
        slot: DataSlot,
        result: Result<(), String>,
    ) {
        match result {
            Ok(()) => match kind {
                WorkKind::Encrypt => {
                    crate::vault::activate_db_encryption();
                    self.enter_workspace(
                        ctx,
                        slot,
                        Some("密码保护已启用；现有数据已加密到磁盘。".into()),
                    );
                }
                WorkKind::Disable => {
                    // 先确认当前槽位真的没有密文残留，再删锁封套。少解一类文件
                    // （apis/配置副本等）时，这里必须失败并保留封套，不能让数据
                    // 变成「没有 DEK 的密文」。
                    if crate::vault::slot_has_encrypted_data(slot)
                        || other_slot_has_encrypted_data(slot)
                    {
                        crate::vault::clear_key_handle();
                        crate::storage::set_writes_blocked(true);
                        let mut gate = GateState::unlock();
                        gate.veiled = !self.compact_startup;
                        gate.error = Some(
                            "停用未完成：仍有加密数据没有解开（包括另一套密码系统的数据），已保留密码保护设置。请重试或从备份恢复。"
                                .into(),
                        );
                        self.phase = ShellPhase::Gate(gate);
                        return;
                    }
                    crate::vault::clear_key_handle();
                    crate::vault::clear_disable_pending();
                    let notice = match Vault::reset_file()
                        .and_then(|()| Vault::create("", None, true).map(|_| ()))
                    {
                        Ok(()) => "密码保护已停用，数据已解密。".to_string(),
                        Err(error) => format!("数据已解密，但清理锁设置失败：{error:#}"),
                    };
                    self.enter_workspace(ctx, DataSlot::Real, Some(notice));
                }
            },
            Err(message) => {
                // 迁移/停用失败后仍是锁定态：先停写再清密钥，避免晚到线程在
                // 「无密钥」状态把明文写回配置目录。
                crate::storage::set_writes_blocked(true);
                crate::vault::clear_key_handle();
                let mut gate = GateState::unlock();
                gate.veiled = !self.compact_startup;
                gate.error = Some(format!(
                    "数据处理失败：{message}\n\n如果中止的是「停用密码保护」，已有部分数据被解密成明文；请重试，或点下方「取消停用」继续保留密码保护（解锁后这些明文会被重新加密）。"
                ));
                self.phase = ShellPhase::Gate(gate);
            }
        }
    }

    /// 处理锁屏提交。所有失败都翻译成统一文案，不区分原因类别。
    fn apply_outcome(&mut self, ctx: &egui::Context, outcome: GateOutcome) {
        match outcome {
            GateOutcome::Unlock(password) => {
                self.begin_unlock(ctx, password, false);
            }
            GateOutcome::Biometric => {
                let can_start = match &self.phase {
                    ShellPhase::Gate(gate) => {
                        gate.mode == GateMode::Unlock
                            && gate.working.is_none()
                            && gate.environment_block.is_none()
                    }
                    _ => false,
                };
                if can_start
                    && Vault::probe() == Probe::Locked
                    && !crate::vault::disable_marker_present()
                    && crate::biometric::is_enrolled()
                {
                    self.begin_biometric_unlock(ctx);
                } else if let ShellPhase::Gate(gate) = &mut self.phase {
                    gate.notice = Some("指纹解锁当前不可用，请输入访问密码。".into());
                }
            }
            GateOutcome::RecoverEnvironment(password) => self.begin_unlock(ctx, password, true),
            GateOutcome::Setup { real, decoy } => {
                // 全新目录里还没有 config.json。迁移只密封已存在的文件，若不在
                // 这里先补一份默认关闭的配置，迁移后的环境闸门会把正常首设误判成
                // “已有加密工作区丢失配置”。已有数据的工作区缺配置时该函数不改
                // 磁盘，继续由环境闸门阻断并走恢复。
                if let Err(error) = storage::prepare_first_setup_config() {
                    let mut gate = GateState::setup_password();
                    gate.error = Some(format!("初始化新工作区配置失败：{error:#}"));
                    self.phase = ShellPhase::Gate(gate);
                    return;
                }
                match Vault::create(&real, decoy.as_deref(), false) {
                    Ok((_, Some(unlocked))) => {
                        self.begin_work(
                            ctx,
                            WorkKind::Encrypt,
                            DataSlot::Real,
                            *unlocked.dek,
                            "正在加密现有数据…",
                        );
                    }
                    Ok((_, None)) => {
                        let mut gate = GateState::setup_password();
                        gate.error = Some("锁设置保存失败，请重试".into());
                        self.phase = ShellPhase::Gate(gate);
                    }
                    // 密码不合要求时把**具体原因**告诉用户（哪一条不满足），
                    // 否则用户只会看到一句“保存失败”，不知道该改哪里。
                    Err(error) => {
                        let mut gate = GateState::setup_password();
                        gate.error = Some(format!("{error:#}"));
                        self.phase = ShellPhase::Gate(gate);
                    }
                }
            }
            GateOutcome::SkipSetup => {
                // 防御纵深：磁盘上已有加密数据时，「暂不设置」不能成为绕过钥匙的入口。
                if encrypted_data_on_disk() {
                    self.phase = ShellPhase::Gate(GateState::lock_lost());
                    return;
                }
                if let Err(error) = Vault::create("", None, true) {
                    let mut skipped = GateState::first_run();
                    skipped.error = Some(format!("无法保存普通模式设置，请重试：{error:#}"));
                    self.phase = ShellPhase::Gate(skipped);
                    return;
                }
                self.enter_workspace(ctx, DataSlot::Real, None);
            }
            GateOutcome::ClearBroken => match Vault::reset_file() {
                Ok(()) => {
                    let mut broken = GateState::broken();
                    broken.cleared = true;
                    self.phase = ShellPhase::Gate(broken);
                }
                Err(error) => {
                    let mut broken = GateState::broken();
                    broken.error = Some(format!("清除锁设置失败：{error:#}"));
                }
            },
        }
    }

    fn finish_unlock(
        &mut self,
        ctx: &egui::Context,
        result: Result<Option<crate::vault::Unlocked>, String>,
    ) {
        let veiled = matches!(&self.phase, ShellPhase::Unlocking(state) if state.veiled);
        let biometric = matches!(&self.phase, ShellPhase::Unlocking(state) if state.biometric);
        let mut gate = GateState::unlock();
        gate.veiled = veiled;
        if let ShellPhase::Unlocking(state) = &self.phase {
            gate.environment_block = state.environment_block.clone();
            gate.environment_block_auto_clear = state.environment_block_auto_clear;
        }
        match result {
            Ok(Some(unlocked)) => {
                let recovery = matches!(&self.phase, ShellPhase::Unlocking(state) if state.recover_environment);
                if recovery {
                    if unlocked.slot != DataSlot::Real {
                        // 与正常解锁一样，不在恢复入口区分主密码和第二密码；
                        // 诱饵密码不写任何文件，也不清除阻断。
                        gate.error = None;
                        gate.notice = Some("请重新输入密码。".into());
                    } else {
                        match storage::recover_environment_policy(&unlocked) {
                            Ok(()) => {
                                self.environment_policy = EnvironmentPolicy::default();
                                gate.environment_block = None;
                                gate.environment_block_auto_clear = false;
                                gate.notice = Some("环境策略已停用，请重新输入密码解锁。".into());
                            }
                            Err(error) => {
                                gate.error = Some(format!("恢复环境策略失败：{error:#}"));
                            }
                        }
                    }
                    self.phase = ShellPhase::Gate(gate);
                    return;
                }
                // 指纹只能做正常进入：申请停用解密在途时即便持有正确 DEK 也要求密码确认，
                // 防止按一下手指就把整库解密成明文并删除锁。
                if biometric
                    && (crate::vault::disable_marker_present()
                        || crate::vault::disable_pending(&unlocked.dek))
                {
                    gate.notice = Some("当前有密码保护变更待完成，请使用访问密码解锁。".into());
                    self.phase = ShellPhase::Gate(gate);
                    return;
                }
                // 停用标记必须由「刚解锁的 DEK」认证：伪造的明文标记
                // 一律无效。停用只对真实槽生效——用诱饵密码不能执行
                // 真实槽的解密与删锁，否则可否认性与数据都保不住。
                let disable =
                    unlocked.slot == DataSlot::Real && crate::vault::disable_pending(&unlocked.dek);
                // 停用会删锁文件；另一套密码系统若还有密文，删掉锁文件
                // 就等于把这些数据永久锁死。先要求用户清掉另一槽。
                if disable && other_slot_has_encrypted_data(unlocked.slot) {
                    gate.error = Some(
                        "无法停用密码保护：另一套密码系统仍有加密数据，停用后它们会永远打不开。请先解锁进入设置页「清除第二密码」，或从备份恢复后再停用。".into(),
                    );
                    gate.password.clear();
                    self.phase = ShellPhase::Gate(gate);
                    return;
                }
                // 没有要搬的明文数据（通常：上次解锁已迁完）就直接
                // 进工作区，不再显示「正在加密」卡片——那张卡只在
                // 真的有活干时出现。两套密码各自只看自己槽位的文件，
                // 交替解锁互不触发对方的数据搬运。
                if !disable && !crate::vault::slot_needs_encryption(unlocked.slot) {
                    crate::vault::set_key_handle_for_slot(*unlocked.dek, true, unlocked.slot);
                    self.enter_workspace(ctx, unlocked.slot, None);
                    return;
                }
                let (kind, title) = if disable {
                    (WorkKind::Disable, "正在解密数据并停用密码保护…")
                } else {
                    (WorkKind::Encrypt, "正在加密现有数据…")
                };
                self.begin_work(ctx, kind, unlocked.slot, *unlocked.dek, title);
                return;
            }
            Ok(None) if biometric => {
                gate.error = None;
                gate.notice = Some("指纹验证已取消，可重试或输入密码。".into());
            }
            Ok(None) => gate.error = Some("密码不正确".into()),
            Err(error) if biometric => {
                // 指纹硬件 / DPAPI 不可用不是锁文件损坏，不能把人踢进「锁设置损坏」页。
                gate.error = Some(error);
            }
            Err(_) => {
                // 探测之后文件变损坏（极少见）：不许猜着解锁。
                gate = GateState::broken();
            }
        }
        if gate.mode == GateMode::Broken && self.compact_startup {
            self.restore_workspace_window(ctx);
            self.compact_startup = false;
        }
        self.phase = ShellPhase::Gate(gate);
    }

    /// 测试用入口：模拟外壳下一帧接到“启用后立刻加密”的请求。
    #[cfg(test)]
    fn process_enable_encrypt_for_test(&mut self, ctx: &egui::Context) {
        let ShellPhase::Ready(app) = &mut self.phase else {
            return;
        };
        assert!(
            app.take_enable_encrypt_requested(),
            "启用密码后应发出立刻加密的请求"
        );
        app.save_before_lock().expect("启用前应能存盘");
        self.begin_enable_encrypt(ctx);
    }

    /// 刚在设置页启用了密码保护：把磁盘上的明文数据**立即**迁成密文。
    ///
    /// 顺序要紧：迁移要**换掉** manuscripts.db 文件（sqlcipher 重新导出），
    /// 工作区里的旧连接必须先关掉，否则它们会继续往已被替换的旧文件里写。
    /// 所以先丢掉工作区（与锁屏同一套丢弃逻辑），再由后台线程迁移，
    /// 最后重建工作区（此时库已是密文，`activate_db_encryption` 生效）。
    ///
    /// 不等“下次解锁”：从启用到下次解锁之间，磁盘上的正文一直是明文，
    /// 与「拷走配置目录就能翻看正文」的威胁模型直接冲突。
    fn begin_enable_encrypt(&mut self, ctx: &egui::Context) {
        let Some(handle) = crate::vault::key_handle() else {
            // 没有密钥句柄（异常态）：退回锁屏，用户重新解锁后再走迁移。
            self.lock_now(ctx);
            return;
        };
        let dek = *handle.dek();
        let slot = handle.slot();
        self.lock_now(ctx);
        self.begin_work(
            ctx,
            WorkKind::Encrypt,
            slot,
            dek,
            "正在把现有数据加密到磁盘…",
        );
    }

    /// 退回锁屏：丢掉整个工作区（数据库连接、内存数据随 Drop 释放），
    /// 数据密钥句柄一并清掉——锁定状态内存里不留密钥。
    fn lock_now(&mut self, ctx: &egui::Context) {
        self.environment_lock = None;
        self.trusted_devices.clear();
        self.unlock_fade_started = None;
        // 停写在前：被丢弃的工作区里晚到的线程不能以「无密钥」状态把明文写回
        // 配置目录；槽位复位也在 drop 之前，晚到线程至少拿到真实槽路径。
        crate::storage::set_writes_blocked(true);
        // 资源库连接随工作区一起释放：换槽、重锁与备份换入之后都必须重新打开。
        crate::resources::close();
        storage::set_current_slot(DataSlot::Real);
        // 工作区配置随下面一起 drop：先把「锁屏是否跟随系统明暗」记到外壳上，
        // 否则退回锁屏后既读不到密文配置，也不知道该不该按系统明暗换配色。
        if let ShellPhase::Ready(app) = &self.phase {
            self.gate_follows_system = app.config.theme_follows_system;
            self.gate_theme = app.config.theme;
            self.gate_omarchy_generation = theme::omarchy::generation();
            self.gate_fonts = app.config.fonts.clone();
            self.gate_ui_scale = app.config.clamped_ui_scale();
        }
        if let ShellPhase::Ready(app) = &mut self.phase {
            app.cancel_export_session_on_lock();
        }
        let previous = std::mem::replace(&mut self.phase, ShellPhase::Gate(GateState::unlock()));
        if let ShellPhase::Ready(mut app) = previous
            && let Some(startup) = self.startup.as_mut()
        {
            let (instance, receiver) = app.take_lifecycle_for_lock();
            startup.retain_lifecycle(instance, receiver);
        }
        crate::vault::clear_key_handle();
        reset_widget_memory(ctx);
        ctx.data_mut(|data| data.clear());
        super::clipboard::configure(ctx);
        // 锁定即丢弃工作区：顺手清掉应用自己的明文缓存与花脸稿预览副本。
        crate::app::manuscript_ui::purge_plaintext_caches();
        if let ShellPhase::Gate(gate) = &mut self.phase {
            gate.veiled = true;
        }
        // 手动/闲置锁定后优先默认指纹（本周期只自动弹这一次，取消后回密码框）。
        self.schedule_auto_biometric(Duration::from_millis(150));
    }

    /// 锁屏与解锁等待期套用与工作区一致的主题。
    ///
    /// 锁屏期间读不到工作区配置（应用锁会把 `config.json` 密封），只能靠外壳记住
    /// 的主题与「是否跟随系统」；系统在锁屏时切了深浅模式、或「跟随 Omarchy」的
    /// 配色被后台轮询刷新，这里每帧对一次，免得登录框停在另一套配色上。已经是
    /// 对应配色与版本时是空操作。
    fn sync_gate_theme(&mut self, ctx: &egui::Context) {
        if !self.gate_follows_system && self.gate_theme != crate::models::ThemeName::Omarchy {
            return;
        }
        let target = gate_theme_name(
            self.gate_theme,
            self.gate_follows_system,
            ctx.system_theme(),
        );
        let generation = theme::omarchy::generation();
        let omarchy_changed = target == crate::models::ThemeName::Omarchy
            && generation != self.gate_omarchy_generation;
        let already = theme::current().label == theme::by_name(target).label;
        if already && !omarchy_changed {
            return;
        }
        self.gate_omarchy_generation = generation;
        theme::set_current(target);
        theme::reconfigure_style(ctx);
    }

    fn compact_gate(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        // 开启指纹时多留一行提示的空间，取消指纹后密码框与提示都能在窗口内完整显示。
        let tall = crate::biometric::is_enrolled();
        let (w, h) = if tall { (380.0, 292.0) } else { (380.0, 250.0) };
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
            340.0,
            if tall { 270.0 } else { 220.0 },
        )));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
        if let Some(rect) = self.saved_workspace_rect {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                rect.center() - egui::vec2(w * 0.5, h * 0.5),
            ));
        }
    }

    fn restore_workspace_window(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
            760.0, 600.0,
        )));
        if let Some(rect) = self.saved_workspace_rect {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(rect.size()));
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(rect.min));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1280.0, 820.0)));
        }
        if self.saved_fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        } else if self.saved_maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
    }
}

impl AppShell {
    pub(crate) fn run(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_environment(&ctx);
        if self.environment_lock_frame(&ctx) {
            return;
        }
        self.poll_auto_biometric(&ctx);
        if matches!(self.phase, ShellPhase::Gate(_) | ShellPhase::Unlocking(_)) {
            self.sync_gate_theme(&ctx);
        }
        if matches!(self.phase, ShellPhase::Ready(_)) {
            let info = ctx.input(|input| input.viewport().clone());
            if self.unlock_fade_started.is_none() {
                self.saved_fullscreen = info.fullscreen.unwrap_or(false);
                self.saved_maximized = info.maximized.unwrap_or(false);
                if !self.saved_maximized
                    && !self.saved_fullscreen
                    && let Some(rect) = info.inner_rect
                {
                    self.saved_workspace_rect = Some(egui::Rect::from_min_size(
                        info.outer_rect.map_or(rect.min, |outer| outer.min),
                        rect.size(),
                    ));
                }
            }
        }
        // 锁屏和解锁等待共用标题栏，进入工作区后由 update_workspace 接管。
        if matches!(self.phase, ShellPhase::Gate(_) | ShellPhase::Unlocking(_)) {
            let minimal = self.compact_startup;
            let native = self.startup.as_ref().and_then(|s| s.macos_titlebar_metrics);
            let bar_rect = egui::Panel::top("gate_titlebar")
                .show_separator_line(!theme::smartisan::active())
                .frame(
                    egui::Frame::new()
                        .fill(theme::surface())
                        .inner_margin(egui::Margin::ZERO),
                )
                .show(ui, |ui| bare_titlebar(ui, minimal, native))
                .inner;
            #[cfg(target_os = "macos")]
            if native.is_some() {
                let origin_y = ctx.viewport_rect().top();
                frame.set_traffic_lights_position(
                    &ctx,
                    egui::Rangef::new(bar_rect.top() - origin_y, bar_rect.bottom() - origin_y),
                    crate::macos_window::TRAFFIC_LIGHT_LEFT_MARGIN,
                );
            }
            #[cfg(not(target_os = "macos"))]
            let _ = bar_rect;
        }

        enum After {
            Outcome(GateOutcome),
            /// 备份恢复后：目录已整体替换，必须先重新读磁盘再决定闸门形态。
            RestoreLock,
            WorkDone {
                kind: WorkKind,
                slot: DataSlot,
                result: Result<(), String>,
            },
            Unlocked(Result<Option<crate::vault::Unlocked>, String>),
            BiometricTimeout,
            BiometricCancel,
            Lock,
            /// 刚启用密码保护：丢弃工作区并把磁盘上的明文数据迁成密文。
            EnableEncrypt,
        }
        let after = match &mut self.phase {
            ShellPhase::Gate(gate) => match gate_ui(ui, gate) {
                Some(GateEvent::Submit(outcome)) => Some(After::Outcome(outcome)),
                Some(GateEvent::WorkDone { kind, slot, result }) => {
                    Some(After::WorkDone { kind, slot, result })
                }
                None => None,
            },
            ShellPhase::Unlocking(state) => {
                let mut cancel_clicked = false;
                if state.biometric {
                    let time = ctx.input(|input| input.time);
                    cancel_clicked = biometric_unlock_card(ui, state, time);
                    ctx.request_repaint_after(Duration::from_millis(33));
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add(egui::Spinner::new().size(24.0));
                            ui.add_space(12.0);
                            ui.label(
                                egui::RichText::new("正在验证密码…")
                                    .size(theme::font_sizes::HEADING)
                                    .strong()
                                    .color(theme::text()),
                            );
                            ui.add_space(2.0);
                            ui.label(
                                egui::RichText::new("请稍候，不要关闭应用。")
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_muted()),
                            );
                        });
                    });
                }
                let cancel_esc =
                    state.biometric && ctx.input(|input| input.key_pressed(egui::Key::Escape));
                if let Ok(result) = state.rx.try_recv() {
                    Some(After::Unlocked(result))
                } else if cancel_clicked || cancel_esc {
                    Some(After::BiometricCancel)
                } else if state.biometric && state.started_at.elapsed() >= Duration::from_secs(120)
                {
                    Some(After::BiometricTimeout)
                } else {
                    None
                }
            }
            ShellPhase::Ready(app) => {
                let fading = self
                    .unlock_fade_started
                    .is_some_and(|started| ctx.input(|input| input.time - started < 0.3));
                if fading {
                    ctx.input_mut(|input| {
                        input.raw.events.clear();
                        input.pointer = egui::PointerState::default();
                    });
                }
                if app.lock_requested && app.draft_pdf_is_compiling() {
                    app.poll_workspace_results(&ctx);
                } else {
                    app.update_workspace(ui, frame);
                    app.publish_approved_copy(&ctx);
                }
                if app.take_force_relock() {
                    // 备份恢复：目录已整体替换，保存会拿旧密钥覆盖新数据；
                    // 恢复后还需要按新磁盘重新 probe（可能变成无锁/跳过/损坏）。
                    paint_lock_veil(&ctx, 1.0);
                    Some(After::RestoreLock)
                } else if app.take_enable_encrypt_requested() {
                    // 启用密码保护：先把工作区存盘并丢弃，再把明文迁成密文。
                    match app.save_before_lock() {
                        Ok(()) => {
                            paint_lock_veil(&ctx, 1.0);
                            Some(After::EnableEncrypt)
                        }
                        Err(error) => {
                            // 还有任务在跑就下帧再试（存盘要在任务结束后做）；
                            // 真失败（写不动）不重试，免得每帧刷一次状态栏。
                            // 两种情况下磁盘上的数据都还没加密，下次解锁时闸门
                            // 会补上迁移（见 apply_outcome 的 slot_needs_encryption）。
                            if app.any_busy() {
                                app.request_enable_encrypt();
                                app.status = "正在等待任务结束后加密现有数据…".into();
                            } else {
                                app.status = format!(
                                    "启用密码保护前保存失败，现有数据尚未加密（下次解锁时会自动补上）：{error:#}"
                                );
                            }
                            None
                        }
                    }
                } else if app.take_lock_requested() {
                    if app.draft_pdf_is_compiling() {
                        // 排版仍可能读取当前槽位的资源。遮住工作区，等它退出后再切槽。
                        paint_lock_veil(&ctx, 1.0);
                        app.request_lock();
                        ctx.request_repaint_after(Duration::from_millis(100));
                        None
                    } else if app.ai_jobs_stopping() {
                        // Pi 的停止由后台收尾，收完结果再释放工作区与密钥。
                        app.status = "正在等待后台作业结束后锁定…".into();
                        app.request_lock();
                        None
                    } else if let Err(error) = app.save_before_lock() {
                        app.status = format!("锁定前保存失败，工作区仍保持打开：{error:#}");
                        None
                    } else {
                        // Lock was requested during workspace rendering. Cover existing egui
                        // areas in this same frame so no clear-content frame is presented.
                        paint_lock_veil(&ctx, 1.0);
                        Some(After::Lock)
                    }
                } else {
                    None
                }
            }
        };
        match after {
            Some(After::Lock) => self.lock_now(&ctx),
            Some(After::RestoreLock) => {
                self.lock_now(&ctx);
                self.gate_after_restore(&ctx);
            }
            Some(After::EnableEncrypt) => self.begin_enable_encrypt(&ctx),
            Some(After::Outcome(outcome)) => self.apply_outcome(&ctx, outcome),
            Some(After::Unlocked(result)) => self.finish_unlock(&ctx, result),
            Some(After::BiometricCancel) => self.abort_biometric_to_password(None),
            Some(After::BiometricTimeout) => {
                self.abort_biometric_to_password(Some("指纹验证超时，请重试或输入密码。".into()));
            }
            Some(After::WorkDone { kind, slot, result }) => {
                self.finish_work(&ctx, kind, slot, result)
            }
            None => self.finish_settings_save(&ctx),
        }
        // 密码框只接受直接键入；显式关闭系统输入法，避免中文预编辑或候选词进入密码。
        if matches!(self.phase, ShellPhase::Gate(_) | ShellPhase::Unlocking(_)) {
            ctx.output_mut(|output| output.ime = None);
        }
        if let Some(started) = self.unlock_fade_started {
            let elapsed = ctx.input(|input| input.time - started);
            if elapsed >= 0.3 {
                self.unlock_fade_started = None;
            } else {
                paint_lock_veil(&ctx, (1.0 - elapsed / 0.3).clamp(0.0, 1.0) as f32);
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
            }
        }
        // 锁屏期间保持后台任务（Omarchy 跟随）能推动重绘。
        if matches!(self.phase, ShellPhase::Gate(_) | ShellPhase::Unlocking(_)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }
}

/// 指纹验证等待卡片：画应用原生的指纹图标与呼吸/涟漪动画，提示语与系统弹窗一致。
/// 大窗口下系统弹窗居中覆盖本窗口正中，因此图标与文案放在弹窗上方、
/// 「改用访问密码」按钮放在弹窗下方，保证弹窗再盖过来也互不遮挡。
/// 返回 true 表示用户点击了「改用访问密码」。
fn biometric_unlock_card(ui: &mut egui::Ui, state: &UnlockState, time: f64) -> bool {
    let available = ui.available_rect_before_wrap();
    if state.veiled {
        backdrop::paint(ui.painter(), available, 1.0);
    }
    let mut cancel = false;
    let draw_cancel = |ui: &mut egui::Ui, rect: egui::Rect| -> bool {
        let mut clicked = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::centered_and_justified(
                    egui::Direction::LeftToRight,
                )),
            |ui| {
                if ui
                    .add_sized(
                        [210.0, 38.0],
                        egui::Button::new(
                            egui::RichText::new("改用访问密码（Esc）").color(theme::text()),
                        )
                        .fill(theme::surface())
                        .stroke(egui::Stroke::new(1.0, theme::border()))
                        .corner_radius(theme::chrome_radius(6)),
                    )
                    .on_hover_text("关闭系统指纹弹窗，改用访问密码解锁")
                    .clicked()
                {
                    clicked = true;
                }
            },
        );
        clicked
    };

    if available.height() >= 540.0 {
        let center = available.center();
        fingerprint_badge(ui, egui::pos2(center.x, center.y - 212.0), time);
        ui.painter().text(
            egui::pos2(center.x, center.y - 152.0),
            egui::Align2::CENTER_CENTER,
            "验证指纹以解锁公文助手",
            egui::FontId::proportional(theme::font_sizes::HEADING),
            theme::text(),
        );
        cancel = draw_cancel(
            ui,
            egui::Rect::from_center_size(
                egui::pos2(center.x, center.y + 192.0),
                egui::vec2(240.0, 38.0),
            ),
        );
    } else {
        // 紧凑启动窗口：系统弹窗几乎盖住整个小窗，用户主要跟系统弹窗交互，这里给简明确认提示。
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(available)
                .layout(egui::Layout::top_down(egui::Align::Center)),
            |ui| {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("等待指纹验证…（Esc 取消）")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                );
            },
        );
    }
    cancel
}

/// 指纹徽标：内置指纹图标 + 主题色呼吸明暗 + 外圈涟漪动画。
fn fingerprint_badge(ui: &egui::Ui, center: egui::Pos2, time: f64) {
    let painter = ui.painter();
    // 两圈错峰扩散的涟漪。
    for offset in [0.0, 0.5] {
        let phase = ((time * 0.55 + offset) % 1.0) as f32;
        let radius = 36.0 + phase * 26.0;
        let color = theme::accent().gamma_multiply((1.0 - phase) * 0.32);
        painter.circle_stroke(center, radius, egui::Stroke::new(1.6, color));
    }
    painter.circle_filled(center, 36.0, theme::surface());
    painter.circle_stroke(
        center,
        36.0,
        egui::Stroke::new(1.0, theme::accent().gamma_multiply(0.6)),
    );

    // 内置指纹图标亮度随呼吸节奏轻微起伏，保留等待扫描感。
    let alpha = 0.8 + 0.2 * ((time * 2.0).sin() * 0.5 + 0.5) as f32;
    let icon_rect = egui::Rect::from_center_size(center, egui::vec2(64.0, 64.0));
    theme::Icon::FingerprintPattern
        .image_sized(64.0)
        .tint(theme::accent().gamma_multiply(alpha))
        .paint_at(ui, icon_rect);
}

fn paint_lock_veil(ctx: &egui::Context, opacity: f32) {
    // ViewportInfo::inner_rect 是桌面坐标，绘制必须使用本地内容坐标。
    let rect = ctx.input(|input| input.content_rect());
    let id = egui::Id::unique("lock_transition_veil");
    egui::Area::new(id)
        .order(egui::Order::Tooltip)
        .fade_in(false)
        .constrain(false)
        .fixed_pos(rect.min)
        .movable(false)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            ui.interact(
                rect,
                ui.scope_id().with("input_shield"),
                egui::Sense::click_and_drag(),
            );
        });
    // Area 首帧是隐藏测量帧。直接画在已经登记的层上，保证锁定当帧也完全遮盖。
    let layer = egui::LayerId::new(egui::Order::Tooltip, id);
    ctx.move_to_top(layer);
    backdrop::paint(&ctx.layer_painter(layer), rect, opacity);
}

fn paint_environment_lock_status(
    ctx: &egui::Context,
    reason: &str,
    busy: bool,
    error: Option<&str>,
    confirm_exit: bool,
    allow_exit: bool,
) -> EnvironmentExitAction {
    let mut action = EnvironmentExitAction::None;
    egui::Window::new("环境安全保护")
        .id(egui::Id::unique("environment_lock_status"))
        // 必须高于遮罩使用的 Tooltip 层，否则说明与按钮会被点击盾牌盖住。
        .order(egui::Order::Debug)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .frame(theme::card())
        .show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(20.0));
                ui.label(
                    egui::RichText::new("环境变化，正在保护工作区")
                        .size(theme::font_sizes::HEADING)
                        .strong()
                        .color(theme::text()),
                );
            });
            ui.add_space(8.0);
            ui.label(egui::RichText::new(reason).color(theme::text()));
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(if busy {
                    "已遮蔽并停止接收操作，正在等待后台任务收尾…"
                } else {
                    "已遮蔽并停止接收操作，正在保存加密数据…"
                })
                .color(theme::text_muted()),
            );
            if let Some(error) = error {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(format!(
                        "保存尚未完成，工作区继续保持遮蔽：{error}。将自动重试。"
                    ))
                    .color(theme::danger()),
                );
            }
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            if !allow_exit {
                ui.label(
                    egui::RichText::new("备份恢复正在进行，暂不能退出应用。请等待恢复完成。")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                );
            } else if confirm_exit {
                ui.label(
                    egui::RichText::new(
                        "退出会放弃尚未保存的修改。已经落盘的稿件与配置保持加密；下次启动仍按环境策略检查。",
                    )
                    .size(theme::font_sizes::SMALL)
                    .color(theme::danger()),
                );
                ui.horizontal(|ui| {
                    if ui.button("继续等待").clicked() {
                        action = EnvironmentExitAction::Cancel;
                    }
                    if ui
                        .add(theme::warning_icon_button(
                            theme::Icon::TriangleAlert,
                            "确认退出并放弃未保存修改",
                        ))
                        .clicked()
                    {
                        action = EnvironmentExitAction::Exit;
                    }
                });
            } else if ui
                .button("任务或保存持续无法完成？退出应用…")
                .clicked()
            {
                action = EnvironmentExitAction::Ask;
            }
        });
    action
}

impl eframe::App for AppShell {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.run(ui, frame);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::canvas().to_normalized_gamma_f32()
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let rect = self.saved_workspace_rect.unwrap_or_else(|| {
            egui::Rect::from_min_size(egui::pos2(80.0, 60.0), egui::vec2(1280.0, 820.0))
        });
        // 锁屏外观要跨重启保住：应用锁把配置密封后，下次启动只能靠这份外壳偏好
        // 决定登录框的主题、字体与缩放。工作区在跑时以它的配置为准（可能刚在
        // 设置页改过），锁定期间用外壳记下的值。
        let (theme, follows_system, ui_font, ui_scale) = match &self.phase {
            ShellPhase::Ready(app) => (
                app.config.theme,
                app.config.theme_follows_system,
                app.config.fonts.ui_font.clone(),
                app.config.clamped_ui_scale(),
            ),
            _ => (
                self.gate_theme,
                self.gate_follows_system,
                self.gate_fonts.ui_font.clone(),
                self.gate_ui_scale,
            ),
        };
        eframe::set_value(
            storage,
            SHELL_KEY,
            &ShellPreferences {
                size: [rect.width(), rect.height()],
                position: Some([rect.min.x, rect.min.y]),
                maximized: self.saved_maximized,
                fullscreen: self.saved_fullscreen,
                theme,
                follows_system,
                ui_font,
                ui_scale,
            },
        );
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let ShellPhase::Ready(app) = &mut self.phase {
            app.shutdown();
        }
    }
}

/// 锁屏标题栏。macOS 的窗口控件由 AppKit 绘制，Windows / Linux 由 egui 绘制。
fn bare_titlebar(
    ui: &mut egui::Ui,
    minimal: bool,
    native: Option<crate::macos_window::NativeTitlebarMetrics>,
) -> egui::Rect {
    let ctx = ui.ctx().clone();
    let fullscreen = ctx
        .input(|input| input.viewport().fullscreen)
        .unwrap_or(false);
    let native_size = native.map(|metrics| metrics.reserved_size(&ctx, fullscreen));
    let height = if let Some(size) = native_size {
        // 与工作区顶栏同高，解锁前后红绿灯与工作区顶栏中线不跳动。
        super::chrome::RAIL_HEIGHT.max(size.y)
    } else if theme::smartisan::active() {
        30.0
    } else {
        34.0
    };
    const BTN_W: f32 = 46.0;
    let maximized = ctx
        .input(|input| input.viewport().maximized)
        .unwrap_or(false);
    let focused = ctx.input(|input| input.viewport().focused).unwrap_or(true);
    let title_color = if theme::smartisan::active() {
        theme::smartisan::chrome_ink().gamma_multiply(if focused { 1.0 } else { 0.75 })
    } else if focused {
        theme::text_soft()
    } else {
        theme::text_muted()
    };

    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    theme::smartisan::chrome(ui.painter(), rect);

    let hyprland = crate::linux_desktop::hyprland_session();
    let buttons: &[TitlebarBtn] = if native.is_some() {
        &[]
    } else if minimal || hyprland {
        &[TitlebarBtn::Close]
    } else {
        &[
            TitlebarBtn::Minimize,
            TitlebarBtn::Maximize,
            TitlebarBtn::Close,
        ]
    };
    let controls_width = buttons.len() as f32 * BTN_W;

    let title_inset = if fullscreen {
        14.0
    } else {
        native_size.map_or(14.0, |size| size.x)
    };
    let title_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + title_inset, rect.top()),
        egui::pos2(rect.right() - controls_width, rect.bottom()),
    );
    let mut text_right = title_rect.left();
    if native.is_none() && title_rect.width() > 60.0 {
        let brand_rect = egui::Rect::from_center_size(
            title_rect.left_center() + egui::vec2(9.0, 0.0),
            egui::vec2(18.0, 18.0),
        );
        let brand_color = if theme::smartisan::active() {
            title_color
        } else if focused {
            theme::accent()
        } else {
            title_color
        };
        ui.put(brand_rect, theme::brand_image(18.0, brand_color))
            .on_hover_text(crate::version::APP_TITLE);
        text_right = brand_rect.right();
    }
    if minimal && native.is_none() {
        ui.painter().text(
            egui::pos2(text_right + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            crate::version::APP_TITLE,
            egui::TextStyle::Body.resolve(ui.style()),
            title_color,
        );
    } else {
        // 应用名按整窗几何中心摆放，左右让开品牌标与窗口按钮。
        let center_x = rect.center().x;
        let half_width = (center_x - (text_right + 16.0))
            .min(rect.right() - controls_width - 16.0 - center_x)
            .max(0.0);
        if half_width > 40.0 {
            let clip = egui::Rect::from_min_max(
                egui::pos2(center_x - half_width, rect.top()),
                egui::pos2(center_x + half_width, rect.bottom()),
            );
            ui.painter().with_clip_rect(clip).text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                crate::version::APP_TITLE,
                egui::TextStyle::Body.resolve(ui.style()),
                title_color,
            );
        }
    }
    let drag = ui.interact(
        title_rect,
        ui.scope_id().with("gate_titlebar_drag"),
        egui::Sense::click_and_drag(),
    );
    if drag.double_clicked() {
        if native.is_some() {
            crate::macos_window::perform_titlebar_double_click();
        } else if !hyprland {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
    } else if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }

    let mut action: Option<TitlebarAction> = None;
    for (index, kind) in buttons.iter().copied().enumerate() {
        let btn_rect = egui::Rect::from_min_size(
            egui::pos2(
                rect.right() - (buttons.len() - index) as f32 * BTN_W,
                rect.top(),
            ),
            egui::vec2(BTN_W, height),
        );
        let response = ui
            .interact(
                btn_rect,
                ui.scope_id().with(("gate_titlebar_btn", index)),
                egui::Sense::click(),
            )
            .on_hover_text(match kind {
                TitlebarBtn::Minimize => "最小化",
                TitlebarBtn::Maximize => {
                    if maximized {
                        "还原"
                    } else {
                        "最大化"
                    }
                }
                TitlebarBtn::Close => "关闭",
            });
        let is_close = kind == TitlebarBtn::Close;
        let hovered = response.hovered();
        let pressed = response.is_pointer_button_down_on();
        let fill = if hovered {
            if is_close {
                if pressed {
                    theme::danger().gamma_multiply(0.85)
                } else {
                    theme::danger()
                }
            } else if pressed {
                theme::surface_active()
            } else {
                theme::surface_hover()
            }
        } else {
            egui::Color32::TRANSPARENT
        };
        if fill != egui::Color32::TRANSPARENT {
            ui.painter().rect_filled(btn_rect, 0.0, fill);
        }
        let icon_color = if is_close && hovered {
            egui::Color32::WHITE
        } else if hovered && theme::smartisan::active() {
            theme::text()
        } else {
            title_color
        };
        let glyph = match kind {
            TitlebarBtn::Minimize => WindowGlyph::Minimize,
            TitlebarBtn::Maximize if maximized => WindowGlyph::Restore,
            TitlebarBtn::Maximize => WindowGlyph::Maximize,
            TitlebarBtn::Close => WindowGlyph::Close,
        };
        draw_window_glyph(ui.painter(), btn_rect.center(), glyph, icon_color);
        if response.clicked() {
            action = Some(match kind {
                TitlebarBtn::Minimize => TitlebarAction::Minimize,
                TitlebarBtn::Maximize => TitlebarAction::Maximized(!maximized),
                TitlebarBtn::Close => TitlebarAction::Close,
            });
        }
    }
    match action {
        Some(TitlebarAction::Minimize) => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        Some(TitlebarAction::Maximized(next)) => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(next));
        }
        Some(TitlebarAction::Close) => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        None => {}
    }
    rect
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitlebarAction {
    Minimize,
    Maximized(bool),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitlebarBtn {
    Minimize,
    Maximize,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowGlyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// 与工作区标题栏同一套纯几何窗口符号（横线、方框、叠框、叉）。
fn draw_window_glyph(
    painter: &egui::Painter,
    center: egui::Pos2,
    glyph: WindowGlyph,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(1.4, color);
    match glyph {
        WindowGlyph::Minimize => {
            painter.rect_filled(
                egui::Rect::from_center_size(center, egui::vec2(10.0, 1.6)),
                0.0,
                color,
            );
        }
        WindowGlyph::Maximize => {
            painter.rect_stroke(
                egui::Rect::from_center_size(center, egui::vec2(11.0, 11.0)),
                egui::CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        WindowGlyph::Restore => {
            let main =
                egui::Rect::from_center_size(center + egui::vec2(1.5, 1.5), egui::vec2(10.0, 10.0));
            painter.rect_stroke(
                main,
                egui::CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            let sub =
                egui::Rect::from_center_size(center - egui::vec2(1.5, 1.5), egui::vec2(10.0, 10.0));
            painter.line_segment([sub.left_top(), sub.right_top()], stroke);
            painter.line_segment([sub.left_top(), sub.left_bottom()], stroke);
        }
        WindowGlyph::Close => {
            let d = 4.0;
            painter.line_segment(
                [center - egui::vec2(d, d), center + egui::vec2(d, d)],
                stroke,
            );
            painter.line_segment(
                [center - egui::vec2(d, -d), center + egui::vec2(d, -d)],
                stroke,
            );
        }
    }
}

/// 卡片宽度。够放 20 个汉字左右的说明与密码框，超宽屏上不至于散架。
const CARD_WIDTH: f32 = 340.0;
/// 卡片的控件统一高度：比常规行略高半档，锁屏是全场唯一焦点，按得舒服。
const GATE_CONTROL_HEIGHT: f32 = theme::CONTROL_HEIGHT + 4.0;

/// 画一屏闸门，返回这次交互要外壳做的事。
/// 锁屏这一轮交互产生的事件：用户提交，或后台任务跑完了。
enum GateEvent {
    Submit(GateOutcome),
    WorkDone {
        kind: WorkKind,
        slot: DataSlot,
        result: Result<(), String>,
    },
}

fn gate_ui(ui: &mut egui::Ui, gate: &mut GateState) -> Option<GateEvent> {
    let available = ui.available_rect_before_wrap();
    let mut event: Option<GateEvent> = None;
    if gate.veiled {
        draw_veil_masses(ui, available);
    }
    if gate.mode == GateMode::Unlock {
        if gate.working.is_some() {
            compact_working(ui, gate, &mut event);
        } else if gate.environment_block.is_some() {
            egui::ScrollArea::vertical().show(ui, |ui| unlock_form(ui, gate, &mut event));
        } else {
            unlock_form(ui, gate, &mut event);
        }
        return event;
    }
    // 用垂直布局把卡片推到视口正中（与状态栏居中模型的手法一致）。
    egui::ScrollArea::vertical()
        .id_salt("gate_setup_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(available)
                    .layout(egui::Layout::top_down(egui::Align::Center)),
                |ui| {
                    ui.add_space(((available.height() - 650.0) * 0.5).max(16.0));
                    let card = egui::Frame::new()
                        .fill(theme::surface())
                        .stroke(egui::Stroke::new(1.0, theme::border()))
                        .corner_radius(theme::chrome_radius(10))
                        .inner_margin(egui::Margin::symmetric(30, 26));
                    card.show(ui, |ui| {
                        ui.set_width(CARD_WIDTH);
                        if gate.working.is_some() {
                            working_card(ui, gate, &mut event);
                        } else {
                            event = gate_card(ui, gate).map(GateEvent::Submit);
                        }
                    });
                    ui.add_space(16.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "v{} · 离线运行 · 数据仅保存在本机",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                    );
                },
            );
        });
    event
}

/// Compact startup unlock form. Runtime lock uses it over themed abstract layout masses;
/// no screenshot pixels or readable workspace content are retained.
/// 锁屏是否展示「使用指纹解锁」按钮：仅在已开启绑定、处于正常密码解锁模式、
/// 无环境锁阻断、无停用标记在途时展示。指纹硬件/绑定细节由后台任务处理。
fn fingerprint_entry_visible(gate: &GateState) -> bool {
    gate.mode == GateMode::Unlock
        && gate.environment_block.is_none()
        && !gate.lock_lost
        && !gate.cleared
        && !crate::vault::disable_marker_present()
        && crate::biometric::platform_supported()
        && crate::biometric::is_enrolled()
}

fn unlock_form(ui: &mut egui::Ui, gate: &mut GateState, event: &mut Option<GateEvent>) {
    if !gate.focused {
        gate.focused = true;
        ui.memory_mut(|memory| memory.request_focus(egui::Id::unique("gate_password_primary")));
    }
    let available = ui.available_rect_before_wrap();
    let width = (available.width() - 48.0).clamp(180.0, 304.0);
    let show_fingerprint = fingerprint_entry_visible(gate);
    let base_height = if gate.environment_block.is_some() {
        280.0
    } else if crate::vault::disable_marker_present() {
        212.0
    } else {
        154.0
    };
    // 给底部错误/提示预留高度，保证卡片整体居中、文字不被挤出窗口底部。
    let message_height = if gate.error.is_some() { 42.0 } else { 0.0 }
        + if gate.notice.is_some() { 22.0 } else { 0.0 };
    let height = base_height + if show_fingerprint { 58.0 } else { 0.0 } + message_height;
    let form = egui::Rect::from_center_size(available.center(), egui::vec2(width, height));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(form)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.set_width(width);
            if crate::vault::disable_marker_present() {
                ui.label(
                    egui::RichText::new("输入一次密码以完成解密并停用密码保护")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                );
                ui.add_space(6.0);
            }
            ui.label(egui::RichText::new("访问密码").color(theme::text_soft()));
            let field = egui::TextEdit::singleline(&mut gate.password)
                .id(egui::Id::unique("gate_password_primary"))
                .hint_text("输入密码")
                .align(egui::Align2::LEFT_CENTER)
                .margin(egui::Margin {
                    left: 10,
                    right: 36,
                    top: 0,
                    bottom: 0,
                })
                .min_size(egui::vec2(width, 40.0));
            crate::ime::exempt(theme::password_field(
                ui,
                field,
                &mut gate.show_password,
                width,
            ));
            if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                if !gate.password.is_empty() {
                    *event = Some(GateEvent::Submit(GateOutcome::Unlock(
                        gate.password.clone(),
                    )));
                } else if show_fingerprint {
                    // 密码框为空时按 Enter 直接重试指纹（显式用户动作，不会形成自动循环）。
                    *event = Some(GateEvent::Submit(GateOutcome::Biometric));
                }
            }
            ui.add_space(10.0);
            let clicked = theme::accent_scope(ui, |ui| {
                ui.add_sized(
                    [width, 38.0],
                    theme::primary_button_widget(theme::Icon::Lock, "解锁"),
                )
            })
            .clicked();
            if clicked && !gate.password.is_empty() {
                *event = Some(GateEvent::Submit(GateOutcome::Unlock(
                    gate.password.clone(),
                )));
            }
            if show_fingerprint {
                ui.add_space(6.0);
                let fingerprint_clicked = ui
                    .add_sized(
                        [width, 38.0],
                        egui::Button::image_and_text(
                            theme::Icon::FingerprintPattern
                                .image()
                                .tint(theme::accent()),
                            egui::RichText::new("使用指纹解锁").color(theme::accent()),
                        )
                        .stroke(egui::Stroke::new(1.2, theme::accent()))
                        .corner_radius(theme::chrome_radius(6)),
                    )
                    .on_hover_text("弹出 Windows Hello 验证指纹（密码框为空时按 Enter 也可）")
                    .clicked();
                if fingerprint_clicked {
                    *event = Some(GateEvent::Submit(GateOutcome::Biometric));
                }
            }
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new("Enter")
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                );
            });
            if crate::vault::disable_marker_present() {
                ui.add_space(4.0);
                if ui
                    .button("取消停用，保留密码保护")
                    .on_hover_text("只撤销本次「停用密码保护」的申请，不改动磁盘上的任何数据。")
                    .clicked()
                {
                    crate::vault::cancel_disable();
                    gate.exception_notice();
                }
            }
            if let Some(reason) = &gate.environment_block {
                ui.label(egui::RichText::new(reason).color(theme::danger()));
                ui.label("先排除风险再解锁。确需回退策略时，可用访问密码执行恢复：配置不可读时会重建默认设置，影响范围可能超出环境策略；原密文会另存留证。");
                if ui
                    .add_enabled(
                        !gate.password.is_empty(),
                        egui::Button::new("验证密码并恢复默认环境策略"),
                    )
                    .clicked()
                {
                    *event = Some(GateEvent::Submit(GateOutcome::RecoverEnvironment(
                        std::mem::take(&mut gate.password),
                    )));
                }
            }
            if let Some(error) = gate.error.as_deref() {
                ui.label(egui::RichText::new(error).color(theme::danger()));
            }
            if let Some(notice) = gate.notice.as_deref() {
                ui.label(
                    egui::RichText::new(notice)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_soft()),
                );
            }
        },
    );
}

fn compact_working(ui: &mut egui::Ui, gate: &mut GateState, event: &mut Option<GateEvent>) {
    let Some(working) = gate.working.as_ref() else {
        return;
    };
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(ui.available_rect_before_wrap())
            .layout(egui::Layout::top_down(egui::Align::Center)),
        |ui| {
            ui.add_space(42.0);
            ui.add(egui::Spinner::new().size(24.0));
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(&working.title)
                    .strong()
                    .color(theme::text()),
            );
            ui.label(
                egui::RichText::new("请稍候，不要关闭应用。")
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_muted()),
            );
        },
    );
    if let Ok(result) = working.rx.try_recv() {
        let working = gate.working.take().expect("working 刚确认存在");
        *event = Some(GateEvent::WorkDone {
            kind: working.kind,
            slot: working.slot,
            result,
        });
    }
}

/// Opaque abstract layout masses preserve only the notion of a workspace, never its content.
fn draw_veil_masses(ui: &egui::Ui, rect: egui::Rect) {
    backdrop::paint(ui.painter(), rect, 1.0);
}

/// 后台数据处理期间的卡片：只显示进度文案，轮询完成事件。
fn working_card(ui: &mut egui::Ui, gate: &mut GateState, event: &mut Option<GateEvent>) {
    let Some(working) = gate.working.as_ref() else {
        return;
    };
    ui.vertical_centered(|ui| {
        ui.add(theme::Icon::Shield.image_sized(30.0).tint(theme::accent()));
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(&working.title)
                .size(theme::font_sizes::HEADING)
                .strong()
                .color(theme::text()),
        );
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new("请稍候，不要关闭应用。")
                .size(theme::font_sizes::SMALL)
                .color(theme::text_muted()),
        );
    });
    if let Ok(result) = working.rx.try_recv() {
        let working = gate.working.take().expect("working 刚确认存在");
        *event = Some(GateEvent::WorkDone {
            kind: working.kind,
            slot: working.slot,
            result,
        });
    }
}

/// 卡片内容：进入密码设置时聚焦第一个密码框，失败文案显示在卡片底部。
fn gate_card(ui: &mut egui::Ui, gate: &mut GateState) -> Option<GateOutcome> {
    if gate.mode == GateMode::SetupPassword && !gate.focused {
        gate.focused = true;
        ui.memory_mut(|memory| memory.request_focus(egui::Id::unique("gate_password_primary")));
    }
    let mut outcome = None;
    let heading = match gate.mode {
        GateMode::FirstRun => "选择工作区保护方式",
        GateMode::SetupPassword => "设置访问密码",
        GateMode::Unlock => "欢迎回来",
        GateMode::Broken => "锁设置已损坏",
    };
    ui.vertical_centered(|ui| {
        let (icon, icon_color) = if gate.mode == GateMode::Broken {
            (theme::Icon::TriangleAlert, theme::danger())
        } else {
            (theme::Icon::Shield, theme::accent())
        };
        ui.add(icon.image_sized(30.0).tint(icon_color));
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(heading)
                .size(theme::font_sizes::HEADING)
                .strong()
                .color(theme::text()),
        );
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(crate::version::APP_TITLE)
                .size(theme::font_sizes::SMALL)
                .color(theme::text_muted()),
        );
    });
    ui.add_space(18.0);

    match gate.mode {
        GateMode::Unlock => unreachable!("解锁由紧凑表单处理"),
        GateMode::FirstRun => {
            ui.label("应用锁尚未启用。你可以设置密码加密本机数据，也可以使用普通模式。");
            ui.add_space(12.0);
            if theme::accent_scope(ui, |ui| {
                ui.add_sized(
                    [CARD_WIDTH, GATE_CONTROL_HEIGHT],
                    theme::primary_button_widget(theme::Icon::Shield, "设置密码并启用加密"),
                )
            })
            .clicked()
            {
                *gate = GateState::setup_password();
            }
            ui.add_space(14.0);
            ui.label(egui::RichText::new("普通模式下，稿件、人员资料、模型密钥及本机配置将以明文保存。获得这些文件的人可以直接读取；以后启用加密也不能保证擦除历史副本。").color(theme::danger()));
            ui.checkbox(&mut gate.plaintext_acknowledged, "我已了解明文保存风险");
            if ui
                .add_enabled(
                    gate.plaintext_acknowledged,
                    egui::Button::new("以普通模式进入（无需密码）"),
                )
                .on_hover_text("之后随时可以在「设置 → 应用锁」里启用加密。")
                .clicked()
            {
                outcome = Some(GateOutcome::SkipSetup);
            }
        }
        GateMode::SetupPassword => {
            ui.label(
                egui::RichText::new(
                    "设置后，启动与闲置超时都要输入密码才能进入；忘记密码无法恢复数据。",
                )
                .size(theme::font_sizes::SMALL)
                .color(theme::text_soft()),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(crate::password_policy::LOCK_HINT)
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_muted()),
            );
            ui.add_space(12.0);
            password_field(
                ui,
                "gate_password_primary",
                "设置密码（长度大于 10 个字符）",
                &mut gate.password,
                &mut gate.show_password,
            );
            ui.add_space(8.0);
            password_field(
                ui,
                "gate_password_confirm",
                "再输一遍确认",
                &mut gate.confirm,
                &mut gate.show_confirm,
            );
            ui.add_space(10.0);
            ui.checkbox(&mut gate.with_decoy, "设置第二密码：输入它进入的是空白系统")
                .on_hover_text(
                    "第二密码打开一套完全独立的空白数据；两套密码都能正常进入，界面没有区别。",
                );
            if gate.with_decoy {
                ui.add_space(8.0);
                password_field(
                    ui,
                    "gate_password_decoy",
                    "第二密码",
                    &mut gate.decoy,
                    &mut gate.show_decoy,
                );
                ui.add_space(8.0);
                password_field(
                    ui,
                    "gate_password_decoy_confirm",
                    "再输一遍第二密码",
                    &mut gate.decoy_confirm,
                    &mut gate.show_decoy_confirm,
                );
            }
            ui.add_space(14.0);
            let enable = theme::accent_scope(ui, |ui| {
                ui.add_sized(
                    [CARD_WIDTH, GATE_CONTROL_HEIGHT],
                    theme::primary_button_widget(theme::Icon::Shield, "启用密码保护"),
                )
            })
            .clicked();
            if enable {
                outcome = gate.submit_password_setup();
            }
            ui.add_space(8.0);
            if ui.button("返回保护方式选择").clicked() {
                *gate = GateState::first_run();
            }
        }
        GateMode::Broken => {
            if gate.lock_lost {
                ui.label(
                    egui::RichText::new(
                        "检测到本机已有加密数据，但锁文件不存在（可能被删除、损坏或随目录迁移丢失）。",
                    )
                    .color(theme::danger()),
                );
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(
                        "没有原来的应用密码就无法打开这些数据。请不要删除数据文件，也不要重复「暂不设置」。",
                    )
                    .color(theme::text_soft()),
                );
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(
                        "恢复办法：从备份里找到同一代的 vault.dat 放回配置目录，或用全量备份恢复本机数据。",
                    )
                    .color(theme::text_soft()),
                );
            } else if gate.cleared {
                ui.label(
                    egui::RichText::new(
                        "锁设置已清除。若本机原有加密数据，它们将无法再打开；请重启应用，从备份恢复锁文件或数据。",
                    )
                    .color(theme::text_soft()),
                );
            } else {
                ui.label(
                    egui::RichText::new(
                        "锁文件读不了，无法验证密码。为防误判，本机数据在清除前保持锁定。",
                    )
                    .color(theme::text_soft()),
                );
                ui.add_space(14.0);
                if ui
                    .add(theme::warning_icon_button(
                        theme::Icon::TriangleAlert,
                        "清除锁设置（之后无法打开原有加密数据）",
                    ))
                    .on_hover_text(
                        "只删除锁文件，不删除任何数据文件；但数据密钥随锁文件一起丢失，原有加密数据将永久无法打开。仅在确认没有加密数据、或已从备份恢复时才这样做。",
                    )
                    .clicked()
                {
                    outcome = Some(GateOutcome::ClearBroken);
                }
            }
        }
    }

    if let Some(error) = gate.error.clone().filter(|_| outcome.is_none()) {
        ui.add_space(8.0);
        ui.label(egui::RichText::new(error).color(theme::danger()));
    }
    if outcome.is_some() {
        gate.error = None;
    }
    outcome
}

fn password_field(ui: &mut egui::Ui, id: &str, hint: &str, text: &mut String, show: &mut bool) {
    // 输入框按控件高度撑开后，TextEdit 默认按左上对齐排字（hint、密码点与光标一起贴在
    // 框的上沿，看着像整体偏上）。这里显式竖直居中，与解锁页的密码框取同一口径。
    crate::ime::exempt(theme::password_field(
        ui,
        egui::TextEdit::singleline(text)
            .id(egui::Id::unique(id))
            .hint_text(hint)
            .align(egui::Align2::LEFT_CENTER)
            .margin(egui::Margin {
                left: 10,
                right: 36,
                top: 0,
                bottom: 0,
            })
            .min_size(egui::vec2(CARD_WIDTH, GATE_CONTROL_HEIGHT)),
        show,
        CARD_WIDTH,
    ));
}

#[cfg(test)]
mod samples {
    use super::*;
    use crate::models::ThemeName;

    /// 锁屏样张：浅色、深色与稿纸三套主题 × 紧凑解锁、遮罩与首设形态。
    /// 手动跑：cargo test --locked gate_samples -- --ignored
    #[test]
    #[ignore = "出样张，手动跑"]
    fn gate_samples() {
        let previous = crate::models::ThemeName::ALL
            .iter()
            .copied()
            .find(|name| theme::by_name(*name).label == theme::current().label)
            .unwrap_or_default();
        for (theme_name, tag) in [
            (ThemeName::default(), "moon-white"),
            (ThemeName::GruvboxDark, "dark"),
            (ThemeName::Smartisan, "paper"),
            (ThemeName::MdexDark, "square"),
        ] {
            theme::set_current(theme_name);
            for (mode, mode_tag, size, veiled) in [
                (GateMode::Unlock, "unlock", egui::vec2(380.0, 250.0), false),
                (GateMode::Unlock, "veil", egui::vec2(1280.0, 820.0), true),
                (
                    GateMode::FirstRun,
                    "choice",
                    egui::vec2(820.0, 680.0),
                    false,
                ),
                (
                    GateMode::SetupPassword,
                    "setup",
                    egui::vec2(820.0, 680.0),
                    false,
                ),
            ] {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                let mut gate = match mode {
                    GateMode::Unlock => GateState::unlock(),
                    GateMode::FirstRun => GateState::first_run(),
                    GateMode::SetupPassword => GateState::setup_password(),
                    GateMode::Broken => GateState::broken(),
                };
                if mode == GateMode::SetupPassword {
                    gate.with_decoy = true;
                }
                gate.veiled = veiled;
                let ctx = egui::Context::default();
                theme::configure_icons(&ctx);
                theme::configure_fonts(&ctx, &FontConfig::default());
                theme::configure_style(&ctx);
                ctx.set_pixels_per_point(2.0);
                let mut canvas = crate::ui_snapshot::Canvas::default();
                let mut output = None;
                for _ in 0..12 {
                    let raw = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let mut full = ctx.run_ui(raw, |ui| {
                        egui::Panel::top("gate_titlebar")
                            .show_separator_line(!theme::smartisan::active())
                            .frame(
                                egui::Frame::new()
                                    .fill(theme::surface())
                                    .inner_margin(egui::Margin::ZERO),
                            )
                            .show(ui, |ui| {
                                bare_titlebar(
                                    ui,
                                    mode == GateMode::Unlock && !veiled,
                                    crate::macos_window::configure_native_titlebar_fallback(),
                                )
                            });
                        egui::CentralPanel::default()
                            .frame(egui::Frame::new().fill(theme::canvas()))
                            .show(ui, |central_ui| {
                                gate_ui(central_ui, &mut gate);
                            });
                    });
                    // egui 0.36 要求析构前处理纹理增量；最后一帧的清空后留形状。
                    canvas.absorb(&mut full.textures_delta);
                    full.textures_delta.clear();
                    output = Some(full);
                }
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tmp")
                    .join(format!("gate-{tag}-{mode_tag}.png"));
                canvas.render(&ctx, output.unwrap(), size, theme::canvas(), &path);
                println!("{}", path.display());
            }
        }
        theme::set_current(previous);
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    fn isolated(test: impl FnOnce()) {
        // 主题与纸面是进程级全局状态：这些用例会照槽位配置重套主题，跑完必须还回去，
        // 否则后面的界面量宽用例会按上一个用例留下的主题排版。
        let previous_theme = crate::models::ThemeName::ALL
            .iter()
            .copied()
            .find(|name| theme::by_name(*name).label == theme::current().label)
            .unwrap_or_default();
        let previous_paper = theme::current_paper();
        // 临时目录放在仓库的 `tmp/` 下（不入库，干净检出的 CI 上不存在），
        // 用前先建出来；`tempdir_in` 不会自建父目录。
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tmp");
        std::fs::create_dir_all(&root).expect("应能建立测试临时目录");
        let dir = tempfile::tempdir_in(&root).unwrap();
        storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        struct Reset(crate::models::ThemeName, crate::models::PaperMode);
        impl Drop for Reset {
            fn drop(&mut self) {
                crate::vault::clear_key_handle();
                storage::set_writes_blocked(false);
                storage::set_test_config_dir(None);
                theme::set_current(self.0);
                theme::set_current_paper(self.1);
            }
        }
        let _reset = Reset(previous_theme, previous_paper);
        test();
    }

    #[test]
    fn first_setup_requires_matching_password_confirmations() {
        let mut gate = GateState::setup_password();
        gate.password = "Test#Valid2026Lock".into();
        assert!(gate.submit_password_setup().is_none());

        gate.confirm = gate.password.clone();
        assert!(matches!(
            gate.submit_password_setup(),
            Some(GateOutcome::Setup { decoy: None, .. })
        ));

        gate.with_decoy = true;
        gate.decoy = "Test#Valid2026Decoy".into();
        assert!(gate.submit_password_setup().is_none());

        gate.decoy_confirm = gate.decoy.clone();
        assert!(matches!(
            gate.submit_password_setup(),
            Some(GateOutcome::Setup { decoy: Some(_), .. })
        ));
    }

    /// 密码框被撑到控件高度后，占位文字与密码点必须竖直居中。
    ///
    /// egui 的 `TextEdit` 默认按左上对齐排字，`add_sized` 把框拉高以后文字仍贴在
    /// 上沿，看上去就是「密码框偏上」。这里量渲染出的框与文字位置，防止再退回去。
    #[test]
    fn setup_password_field_centers_text_vertically() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 140.0));
        let mut text = String::new();
        let mut show = false;
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        password_field(ui, "center_probe", "hint text", &mut text, &mut show);
                    });
                },
            );
            // 纹理增量必须处理完再析构，否则 epaint 会 panic。
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        let frame = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - CARD_WIDTH).abs() < 0.5
                        && (rect.rect.height() - GATE_CONTROL_HEIGHT).abs() < 0.5 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("应画出一个控件高度的密码框");
        let hint = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text_shape) if text_shape.galley.text() == "hint text" => Some(
                    egui::Rect::from_min_size(text_shape.pos, text_shape.galley.size()),
                ),
                _ => None,
            })
            .expect("应画出占位文字");
        assert!(
            (hint.center().y - frame.center().y).abs() <= 2.0,
            "密码框文字应竖直居中：框 {frame:?}，文字 {hint:?}"
        );
        assert!(
            hint.left() < frame.center().x,
            "密码框文字应靠左排：框 {frame:?}，文字 {hint:?}"
        );
    }

    #[test]
    fn clean_start_can_enter_and_save_plaintext_choice_without_a_password() {
        isolated(|| {
            let ctx = egui::Context::default();
            assert_eq!(Vault::probe(), Probe::Absent);
            assert!(!encrypted_data_on_disk());

            let mut shell = start_from_disk(&ctx);
            assert!(
                matches!(&shell.phase, ShellPhase::Gate(gate) if gate.mode == GateMode::FirstRun)
            );
            shell.apply_outcome(&ctx, GateOutcome::SkipSetup);
            assert!(matches!(shell.phase, ShellPhase::Ready(_)));
            assert_eq!(Vault::probe(), Probe::Skipped);
            assert!(!encrypted_data_on_disk());
            assert!(crate::vault::key_handle().is_none());
        });
    }

    #[test]
    fn upgrade_keeps_existing_plaintext_workspace_accessible_without_a_password() {
        isolated(|| {
            let config = crate::models::AppConfig {
                output_dir: "旧版输出目录".into(),
                ..Default::default()
            };
            storage::save(&config).unwrap();
            let path = storage::manuscript_db_path().unwrap();
            let mut store = crate::manuscript::ManuscriptStore::open(&path).unwrap();
            let manuscript = crate::manuscript::NewManuscript {
                content_markdown: "旧版原稿正文。".into(),
                ..Default::default()
            };
            let id = store.create(&manuscript, None).unwrap();
            drop(store);
            assert_eq!(Vault::probe(), Probe::Absent);
            assert!(!encrypted_data_on_disk());

            let ctx = egui::Context::default();
            let mut shell = start_from_disk(&ctx);
            assert!(
                matches!(&shell.phase, ShellPhase::Gate(gate) if gate.mode == GateMode::FirstRun)
            );
            shell.apply_outcome(&ctx, GateOutcome::SkipSetup);
            assert_eq!(Vault::probe(), Probe::Skipped);
            drop(shell);

            let shell = start_from_disk(&ctx);
            let ShellPhase::Ready(mut app) = shell.phase else {
                panic!("升级后应以普通模式直接打开旧工作区");
            };
            assert!(!app.vault_locked);
            assert_eq!(app.config.output_dir, config.output_dir);
            let stored = app
                .manuscript_store
                .as_mut()
                .unwrap()
                .get(id)
                .unwrap()
                .unwrap();
            assert_eq!(stored.content_markdown, manuscript.content_markdown);
        });
    }

    fn start_from_disk(ctx: &egui::Context) -> AppShell {
        AppShell::gate(GateState::first_run(), Some(StartupBundle::default())).boot_from_disk(ctx)
    }

    #[test]
    fn lock_saves_latest_drafts_even_with_autosave_disabled() {
        isolated(|| {
            let mut app = crate::app::management_samples::fixture();
            app.config.auto_save = false;
            app.docs[0].generated_markdown = "# 原稿\n\n旧内容。".into();
            app.try_save_to_manuscript_library().unwrap();
            let id = app.docs[0].manuscript_id.unwrap();
            app.docs[0].generated_markdown = "# 原稿\n\n最新内容。".into();
            let mut new = crate::draft_page::DraftSession::blank(1, &app.config);
            new.generated_markdown = "# 尚未入库的新稿".into();
            app.docs.push(new);
            app.active_doc = 1;
            app.save_before_lock().unwrap();
            assert_eq!(app.active_doc, 1);
            assert!(app.docs[1].manuscript_id.is_some());
            assert!(app.docs.iter().all(|doc| !doc.is_dirty()));
            assert_eq!(
                app.manuscript_store
                    .as_mut()
                    .unwrap()
                    .get(id)
                    .unwrap()
                    .unwrap()
                    .content_markdown,
                "# 原稿\n\n最新内容。"
            );
        });
    }

    #[test]
    fn lock_save_failure_preserves_unsaved_work_and_active_document() {
        isolated(|| {
            let mut app = crate::app::management_samples::fixture();
            app.docs[0].generated_markdown = "# 仍在内存中的修改".into();
            app.docs[0].manuscript_id = Some(-1);
            app.docs
                .push(crate::draft_page::DraftSession::blank(1, &app.config));
            app.active_doc = 1;
            assert!(app.save_before_lock().is_err());
            assert_eq!(app.active_doc, 1);
            assert!(app.docs[0].is_dirty());
            assert_eq!(app.docs[0].generated_markdown, "# 仍在内存中的修改");
        });
    }

    #[test]
    fn environment_lock_save_failure_never_reopens_workspace() {
        isolated(|| {
            let mut app = crate::app::management_samples::fixture();
            app.docs[0].generated_markdown = "# 风险发生时仍未保存的正文".into();
            app.docs[0].manuscript_id = Some(-1);
            app.docs
                .push(crate::draft_page::DraftSession::blank(1, &app.config));
            app.active_doc = 1;
            let ctx = egui::Context::default();
            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.phase = ShellPhase::Ready(Box::new(app));
            shell.environment_lock = Some(EnvironmentLock {
                reason: "测试风险".into(),
                error: None,
                last_save_attempt: None,
                confirm_exit: false,
                exit_requested: false,
            });
            let mut handled = false;
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
                handled = shell.environment_lock_frame(&ctx);
            });
            output.textures_delta.clear();
            assert!(handled, "保存失败时本帧仍应由遮蔽层接管");
            assert!(matches!(shell.phase, ShellPhase::Ready(_)));
            assert!(
                shell
                    .environment_lock
                    .as_ref()
                    .and_then(|lock| lock.error.as_ref())
                    .is_some()
            );
            if let ShellPhase::Ready(app) = &shell.phase {
                assert_eq!(app.docs[0].generated_markdown, "# 风险发生时仍未保存的正文");
            }
        });
    }

    #[test]
    fn environment_lock_waits_for_cancelled_job_terminal() {
        isolated(|| {
            let mut app = crate::app::management_samples::fixture();
            let key = app.docs[0].key;
            app.docs[0].job_seq = 1;
            app.docs[0].in_flight = 1;
            // 取消后的状态：界面 busy 已清，真实后台任务还没有终态。
            app.docs[0].busy = false;
            let ctx = egui::Context::default();
            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.phase = ShellPhase::Ready(Box::new(app));
            shell.environment_lock = Some(EnvironmentLock {
                reason: "测试风险".into(),
                error: None,
                last_save_attempt: None,
                confirm_exit: true,
                exit_requested: false,
            });
            let mut first = ctx.run_ui(egui::RawInput::default(), |_| {
                shell.environment_lock_frame(&ctx);
            });
            first.textures_delta.clear();
            assert!(matches!(shell.phase, ShellPhase::Ready(_)));
            assert!(
                shell
                    .environment_lock
                    .as_ref()
                    .is_some_and(|lock| lock.confirm_exit),
                "没有点击取消时，退出确认不能被帧循环复位"
            );

            if let ShellPhase::Ready(app) = &shell.phase {
                app.sender
                    .send(crate::app::WorkerResult::Doc {
                        key,
                        seq: 0,
                        job: crate::app::DocJob::MemoryPrintPdf(Ok(Vec::new())),
                    })
                    .unwrap();
            }
            let mut second = ctx.run_ui(egui::RawInput::default(), |_| {
                shell.environment_lock_frame(&ctx);
            });
            second.textures_delta.clear();
            assert!(
                matches!(shell.phase, ShellPhase::Gate(_)),
                "stale 终态只结算在途任务，随后完成锁定"
            );
            storage::set_writes_blocked(false);
        });
    }

    fn protected_environment_fixture() -> (AppShell, crate::vault::Unlocked) {
        let (_, unlocked) = Vault::create("Test#Valid2026Lock", None, false).unwrap();
        let unlocked = unlocked.unwrap();
        crate::vault::set_key_handle_for_slot(*unlocked.dek, true, DataSlot::Real);
        let mut app = crate::app::management_samples::fixture();
        app.vault_locked = true;
        let mut shell = AppShell::gate(GateState::unlock(), None);
        shell.phase = ShellPhase::Ready(Box::new(app));
        (shell, unlocked)
    }

    #[test]
    fn environment_enable_requires_healthy_preflight_and_explicit_save() {
        isolated(|| {
            use crate::environment::{DeviceSnapshot, Monitor};
            let (mut shell, _) = protected_environment_fixture();
            let (monitor, sender) = Monitor::test_channel();
            shell.environment = monitor;
            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.environment_draft.enabled = true;
            app.config.output_dir = "测试输出目录".into();
            app.save_environment_requested = true;
            shell.finish_settings_save(&egui::Context::default());
            let (saved, _) = storage::load().unwrap();
            assert!(!saved.environment.enabled);
            assert_eq!(saved.output_dir, "测试输出目录");

            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.save_environment_requested = true;
            sender
                .send((Instant::now(), Ok(DeviceSnapshot::default())))
                .unwrap();
            shell.finish_settings_save(&egui::Context::default());
            assert!(storage::load().unwrap().0.environment.enabled);
        });
    }

    #[test]
    fn first_setup_writes_and_seals_initial_config_before_entering_workspace() {
        isolated(|| {
            let ctx = egui::Context::default();
            let mut shell = AppShell::gate(GateState::setup_password(), None);
            shell.apply_outcome(
                &ctx,
                GateOutcome::Setup {
                    real: "Test#Valid2026Lock".into(),
                    decoy: None,
                },
            );
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("首次设置应进入加密进度页")
            };
            let working = gate.working.as_ref().expect("应启动加密迁移");
            let result = working
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("加密迁移应完成");
            assert!(result.is_ok(), "迁移失败：{result:?}");
            shell.finish_work(&ctx, WorkKind::Encrypt, DataSlot::Real, result);
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("测试没有启动资源，应停留在闸门");
            };
            assert!(
                gate.environment_block.is_none(),
                "全新目录首设不应被误判成配置丢失：{:?}",
                gate.environment_block
            );
            let raw = std::fs::read(storage::config_path().unwrap()).unwrap();
            assert!(crate::vault::is_sealed_file(&raw), "首设配置应已加密");
            let key = crate::vault::key_handle().expect("迁移后仍有密钥句柄");
            let policy = storage::read_environment_policy(&key).unwrap();
            assert!(!policy.enabled);
        });
    }

    #[test]
    fn first_setup_ignores_app_managed_directories_left_by_normal_mode() {
        isolated(|| {
            // 普通模式跑过一次（或旧版本）就会留下这些应用自己的目录，却没有
            // config.json。首设必须仍然补默认配置，不能被它们误判成「已有工作区
            // 数据」而跳过，否则加密后环境闸门会以「配置文件缺失」永久阻断。
            let dir = storage::config_dir().unwrap();
            std::fs::create_dir_all(dir.join("images")).unwrap();
            std::fs::write(dir.join("images/old.png"), b"legacy image").unwrap();
            std::fs::create_dir_all(dir.join("ime")).unwrap();
            std::fs::write(dir.join("ime/base.txt"), b"legacy ime").unwrap();
            std::fs::create_dir_all(dir.join("pi")).unwrap();
            std::fs::write(dir.join("instance.lock"), b"").unwrap();

            let ctx = egui::Context::default();
            let mut shell = AppShell::gate(GateState::setup_password(), None);
            shell.apply_outcome(
                &ctx,
                GateOutcome::Setup {
                    real: "Test#Valid2026Lock".into(),
                    decoy: None,
                },
            );
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("首次设置应进入加密进度页")
            };
            let working = gate.working.as_ref().expect("应启动加密迁移");
            let result = working
                .rx
                .recv_timeout(Duration::from_secs(10))
                .expect("加密迁移应完成");
            assert!(result.is_ok(), "迁移失败：{result:?}");
            shell.finish_work(&ctx, WorkKind::Encrypt, DataSlot::Real, result);
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("测试没有启动资源，应停留在闸门");
            };
            assert!(
                gate.environment_block.is_none(),
                "残留的应用目录不应让首设被阻断：{:?}",
                gate.environment_block
            );
            let raw = std::fs::read(storage::config_path().unwrap()).unwrap();
            assert!(crate::vault::is_sealed_file(&raw), "首设配置应已加密");
        });
    }

    #[test]
    fn missing_config_after_first_setup_is_recoverable_with_the_password() {
        isolated(|| {
            let ctx = egui::Context::default();
            // 复现旧版首设留下的现场：锁已建立，但加密工作区里没有 config.json。
            let (_, unlocked) = Vault::create("Test#Valid2026Lock", None, false).unwrap();
            crate::vault::clear_key_handle();
            drop(unlocked);
            assert!(!storage::config_path().unwrap().exists());

            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.startup = Some(StartupBundle {
                startup_imports: None,
                instance: None,
                forwarded_requests: None,
                macos_titlebar_metrics: None,
            });
            shell.apply_outcome(&ctx, GateOutcome::Unlock("Test#Valid2026Lock".into()));
            let ShellPhase::Unlocking(state) = &shell.phase else {
                panic!("解锁应在后台校验密码")
            };
            let result = state.rx.recv_timeout(Duration::from_secs(10)).unwrap();
            shell.finish_unlock(&ctx, result);
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("缺配置应被环境闸门挡住")
            };
            assert!(
                gate.environment_block
                    .as_deref()
                    .is_some_and(|text| text.contains("配置文件缺失")),
                "应给出配置缺失的原因：{:?}",
                gate.environment_block
            );

            // 锁屏恢复入口用访问密码重建默认配置后，重新解锁应能进入。
            shell.apply_outcome(
                &ctx,
                GateOutcome::RecoverEnvironment("Test#Valid2026Lock".into()),
            );
            let ShellPhase::Unlocking(state) = &shell.phase else {
                panic!("恢复也应在后台校验密码")
            };
            let result = state.rx.recv_timeout(Duration::from_secs(10)).unwrap();
            shell.finish_unlock(&ctx, result);
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("恢复后仍需重新解锁")
            };
            assert!(gate.environment_block.is_none());
            assert!(storage::config_path().unwrap().is_file());

            shell.apply_outcome(&ctx, GateOutcome::Unlock("Test#Valid2026Lock".into()));
            let ShellPhase::Unlocking(state) = &shell.phase else {
                panic!("解锁应在后台校验密码")
            };
            let result = state.rx.recv_timeout(Duration::from_secs(10)).unwrap();
            shell.finish_unlock(&ctx, result);
            assert!(
                matches!(shell.phase, ShellPhase::Ready(_)),
                "恢复默认配置后应能进入工作区"
            );
        });
    }

    #[test]
    fn initial_preflight_requires_samples_even_when_fail_closed_is_off() {
        isolated(|| {
            use crate::environment::{DeviceSnapshot, Monitor};
            let (mut shell, _) = protected_environment_fixture();
            let (monitor, sender) = Monitor::test_channel();
            shell.environment = monitor;
            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.environment_draft.enabled = true;
            app.environment_draft.fail_closed = false;
            app.save_environment_requested = true;
            shell.finish_settings_save(&egui::Context::default());
            let (saved, _) = storage::load().unwrap();
            assert!(
                !saved.environment.enabled,
                "关闭失效锁定不能绕过首次准入的采样要求"
            );
            let ShellPhase::Ready(app) = &shell.phase else {
                unreachable!()
            };
            assert!(app.environment_preview.contains("尚未取得"));

            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.save_environment_requested = true;
            sender
                .send((Instant::now(), Ok(DeviceSnapshot::default())))
                .unwrap();
            shell.finish_settings_save(&egui::Context::default());
            assert!(storage::load().unwrap().0.environment.enabled);
        });
    }

    #[test]
    fn environment_lock_keeps_violation_followed_by_clear_snapshot() {
        isolated(|| {
            use crate::environment::{DeviceSnapshot, Monitor};
            let (mut shell, _) = protected_environment_fixture();
            let (monitor, sender) = Monitor::test_channel();
            shell.environment = monitor;
            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.config.environment.enabled = true;
            sender
                .send((Instant::now(), Ok(DeviceSnapshot::default())))
                .unwrap();
            sender
                .send((
                    Instant::now(),
                    Ok(DeviceSnapshot {
                        devices: vec![crate::environment::DeviceInfo {
                            id: "storage".into(),
                            class: crate::environment::DeviceClass::RemovableStorage,
                            identity: None,
                        }],
                    }),
                ))
                .unwrap();
            sender
                .send((Instant::now(), Ok(DeviceSnapshot::default())))
                .unwrap();
            shell.poll_environment(&egui::Context::default());
            assert_eq!(
                shell.environment_violation,
                Some(crate::environment::Violation::Device(
                    crate::environment::DeviceClass::RemovableStorage
                ))
            );
            assert!(shell.environment_lock.is_some());
        });
    }

    #[test]
    fn environment_stale_queued_snapshot_does_not_extend_freshness() {
        isolated(|| {
            use crate::environment::{DeviceSnapshot, Monitor};
            let (mut shell, _) = protected_environment_fixture();
            let (monitor, sender) = Monitor::test_channel();
            shell.environment = monitor;
            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.config.environment.enabled = true;
            let old = Instant::now() - Duration::from_secs(16);
            sender.send((old, Ok(DeviceSnapshot::default()))).unwrap();
            shell.poll_environment(&egui::Context::default());
            assert_eq!(
                shell.environment_violation,
                Some(crate::environment::Violation::DeviceMonitorUnavailable)
            );
            assert!(shell.environment_lock.is_some());
        });
    }

    #[test]
    fn environment_unlock_loads_authorization_without_new_snapshot() {
        isolated(|| {
            use crate::environment::{
                DeviceClass, DeviceIdentity, DeviceInfo, DeviceSnapshot, Monitor,
            };
            let (mut shell, unlocked) = protected_environment_fixture();
            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.config.environment.enabled = true;
            app.persist();
            let path = storage::slot_file_for(DataSlot::Real, ".export-devices").unwrap();
            crate::vault::write_path(&path, br#"[{"serial":"test-device","revision":1}]"#).unwrap();

            let (monitor, sender) = Monitor::test_channel();
            shell.environment = monitor;
            sender
                .send((
                    Instant::now(),
                    Ok(DeviceSnapshot {
                        devices: vec![DeviceInfo {
                            id: "test-storage".into(),
                            class: DeviceClass::RemovableStorage,
                            identity: Some(DeviceIdentity {
                                serial: "test-device".into(),
                                revision: 1,
                            }),
                        }],
                    }),
                ))
                .unwrap();
            shell.startup = Some(StartupBundle {
                startup_imports: None,
                instance: None,
                forwarded_requests: None,
                macos_titlebar_metrics: None,
            });
            let ctx = egui::Context::default();
            shell.lock_now(&ctx);
            shell.poll_environment(&ctx);
            shell.finish_unlock(&ctx, Ok(Some(unlocked)));
            assert!(matches!(shell.phase, ShellPhase::Ready(_)));
            assert!(shell.environment_lock.is_none());
        });
    }

    #[test]
    fn environment_recovery_preserves_encrypted_settings_and_stays_locked() {
        isolated(|| {
            let (mut shell, unlocked) = protected_environment_fixture();
            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.config.environment.enabled = true;
            app.config.auto_lock_minutes = 37;
            app.persist();

            let ctx = egui::Context::default();
            shell.lock_now(&ctx);
            // A normal unlock with no snapshots keeps the workspace closed and shows recovery.
            shell.finish_unlock(&ctx, Ok(Some(unlocked)));
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("workspace entered without a snapshot")
            };
            assert!(gate.environment_block.is_some());
            assert!(crate::vault::key_handle().is_none());

            shell.apply_outcome(
                &ctx,
                GateOutcome::RecoverEnvironment("Test#Valid2026Lock".into()),
            );
            let ShellPhase::Unlocking(state) = &shell.phase else {
                unreachable!()
            };
            let result = state.rx.recv_timeout(Duration::from_secs(10)).unwrap();
            let dek = *result.as_ref().unwrap().as_ref().unwrap().dek;
            shell.finish_unlock(&ctx, result);
            assert!(matches!(shell.phase, ShellPhase::Gate(_)));
            assert!(crate::vault::key_handle().is_none());
            assert!(storage::writes_blocked());
            let raw = std::fs::read(storage::config_path().unwrap()).unwrap();
            assert!(crate::vault::is_sealed_file(&raw));
            crate::vault::set_key_handle_for_slot(dek, true, DataSlot::Real);
            let (config, _) = storage::load().unwrap();
            assert!(!config.environment.enabled);
            assert_eq!(config.auto_lock_minutes, 37);
        });
    }

    #[test]
    fn environment_lock_finishes_disconnected_import_preparation() {
        isolated(|| {
            let mut app = crate::app::management_samples::fixture();
            let (sender, rx) = std::sync::mpsc::channel();
            app.import_preparation = Some(super::super::manuscript_ui::ImportPreparation {
                path: "test.gwx".into(),
                password: String::new(),
                remember: false,
                rx,
                workspace_guard: crate::app::import_flow::WorkspaceGuard::capture(),
            });
            drop(sender);
            let ctx = egui::Context::default();
            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.phase = ShellPhase::Ready(Box::new(app));
            shell.environment_lock = Some(EnvironmentLock {
                reason: "测试".into(),
                error: None,
                last_save_attempt: None,
                confirm_exit: false,
                exit_requested: false,
            });
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
                assert!(shell.environment_lock_frame(&ctx));
            });
            output.textures_delta.clear();
            assert!(matches!(shell.phase, ShellPhase::Gate(_)));
        });
    }

    #[test]
    fn environment_lock_drains_task_center_before_saving() {
        isolated(|| {
            let mut app = crate::app::management_samples::fixture();
            app.config.auto_save = false;
            app.manuscript_disposal = Some(crate::app::manuscript_ui::DisposalDialog::Preparing);
            let ctx = egui::Context::default();
            let (release_worker, worker) = std::sync::mpsc::channel();
            app.task_center.spawn(
                &ctx,
                move || {
                    worker.recv_timeout(Duration::from_secs(5)).unwrap();
                },
                |app, ()| app.manuscript_disposal = None,
            );
            release_worker.send(()).unwrap();

            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.phase = ShellPhase::Ready(Box::new(app));
            shell.environment_lock = Some(EnvironmentLock {
                reason: "测试".into(),
                error: None,
                last_save_attempt: None,
                confirm_exit: false,
                exit_requested: false,
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
                    shell.environment_lock_frame(&ctx);
                });
                output.textures_delta.clear();
                if matches!(shell.phase, ShellPhase::Gate(_)) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "环境锁帧必须泵 TaskCenter，准备中的销毁审批表收尾后应能保存并锁定"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        });
    }

    #[test]
    fn environment_gate_clears_block_after_healthy_snapshot() {
        isolated(|| {
            use crate::environment::{DeviceSnapshot, Monitor};
            let (mut shell, _) = protected_environment_fixture();
            shell.environment_policy.enabled = true;
            shell.environment_policy.fail_closed = true;
            let (monitor, sender) = Monitor::test_channel();
            shell.environment = monitor;
            let ctx = egui::Context::default();
            shell.lock_now(&ctx);
            if let ShellPhase::Gate(gate) = &mut shell.phase {
                gate.environment_block = Some("旧风险".into());
                gate.environment_block_auto_clear = true;
            }
            sender
                .send((Instant::now(), Ok(DeviceSnapshot::default())))
                .unwrap();
            shell.poll_environment(&ctx);
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("风险解除不能自动解锁")
            };
            assert!(gate.environment_block.is_none());
            assert!(
                gate.notice
                    .as_deref()
                    .unwrap_or_default()
                    .contains("已排除")
            );
        });
    }

    #[test]
    fn environment_gate_keeps_non_risk_block_until_recovery() {
        isolated(|| {
            use crate::environment::{DeviceSnapshot, Monitor};
            let (mut shell, _) = protected_environment_fixture();
            shell.environment_policy.enabled = true;
            let (monitor, sender) = Monitor::test_channel();
            shell.environment = monitor;
            let ctx = egui::Context::default();
            shell.lock_now(&ctx);
            if let ShellPhase::Gate(gate) = &mut shell.phase {
                gate.environment_block = Some("无法读取环境策略".into());
                gate.environment_block_auto_clear = false;
            }
            sender
                .send((Instant::now(), Ok(DeviceSnapshot::default())))
                .unwrap();
            shell.poll_environment(&ctx);
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("配置读取失败不能解锁")
            };
            assert_eq!(gate.environment_block.as_deref(), Some("无法读取环境策略"));
        });
    }

    #[test]
    fn environment_lock_exit_controls_are_reachable_above_the_veil() {
        use egui_kittest::kittest::Queryable as _;
        use std::cell::Cell;
        use std::rc::Rc;

        let ask = Rc::new(Cell::new(EnvironmentExitAction::None));
        let observed = Rc::clone(&ask);
        let mut harness = crate::test_support::harness_ui(move |ui| {
            paint_lock_veil(ui.ctx(), 1.0);
            let result =
                paint_environment_lock_status(ui.ctx(), "测试风险", true, None, false, true);
            if !matches!(result, EnvironmentExitAction::None) {
                observed.set(result);
            }
        });
        harness.run_steps(3);
        harness
            .get_by_label("任务或保存持续无法完成？退出应用…")
            .click();
        harness.run_steps(3);
        assert!(matches!(ask.get(), EnvironmentExitAction::Ask));

        let exit = Rc::new(Cell::new(EnvironmentExitAction::None));
        let observed = Rc::clone(&exit);
        let mut harness = crate::test_support::harness_ui(move |ui| {
            paint_lock_veil(ui.ctx(), 1.0);
            let result =
                paint_environment_lock_status(ui.ctx(), "测试风险", true, None, true, true);
            if !matches!(result, EnvironmentExitAction::None) {
                observed.set(result);
            }
        });
        harness.run_steps(3);
        harness.get_by_label("确认退出并放弃未保存修改").click();
        harness.run_steps(3);
        assert!(matches!(exit.get(), EnvironmentExitAction::Exit));
    }

    #[test]
    fn environment_recovery_decoy_password_stays_neutral() {
        isolated(|| {
            Vault::create("Test#Valid2026Lock", Some("Test#Valid2026Decoy"), false).unwrap();
            let mut shell = AppShell::gate(GateState::unlock(), None);
            if let ShellPhase::Gate(gate) = &mut shell.phase {
                gate.environment_block = Some("环境风险".into());
                gate.environment_block_auto_clear = false;
            }
            let ctx = egui::Context::default();
            shell.apply_outcome(
                &ctx,
                GateOutcome::RecoverEnvironment("Test#Valid2026Decoy".into()),
            );
            let result = {
                let ShellPhase::Unlocking(state) = &shell.phase else {
                    panic!("恢复密码应在后台验证")
                };
                state.rx.recv_timeout(Duration::from_secs(10)).unwrap()
            };
            shell.finish_unlock(&ctx, result);
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("诱饵密码不能进入恢复流程")
            };
            assert!(gate.error.is_none());
            assert_eq!(gate.notice.as_deref(), Some("请重新输入密码。"));
            assert_eq!(gate.environment_block.as_deref(), Some("环境风险"));
            assert!(crate::vault::key_handle().is_none());
        });
    }

    #[test]
    fn environment_missing_config_requires_password_recovery() {
        isolated(|| {
            let (mut shell, unlocked) = protected_environment_fixture();
            let ShellPhase::Ready(app) = &mut shell.phase else {
                unreachable!()
            };
            app.config.environment.enabled = true;
            app.persist();
            let ctx = egui::Context::default();
            shell.lock_now(&ctx);
            std::fs::remove_file(storage::config_path().unwrap()).unwrap();
            shell.finish_unlock(&ctx, Ok(Some(unlocked)));
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("配置缺失不能直接进入工作区")
            };
            assert!(gate.environment_block.is_some());
            assert!(!gate.environment_block_auto_clear);
            assert!(crate::vault::key_handle().is_none());

            shell.apply_outcome(
                &ctx,
                GateOutcome::RecoverEnvironment("Test#Valid2026Lock".into()),
            );
            let result = {
                let ShellPhase::Unlocking(state) = &shell.phase else {
                    panic!("恢复应在后台验证密码")
                };
                state.rx.recv_timeout(Duration::from_secs(10)).unwrap()
            };
            let dek = *result.as_ref().unwrap().as_ref().unwrap().dek;
            shell.finish_unlock(&ctx, result);
            assert!(matches!(shell.phase, ShellPhase::Gate(_)));
            assert!(storage::config_path().unwrap().is_file());
            crate::vault::set_key_handle_for_slot(dek, true, DataSlot::Real);
            let (config, _) = storage::load().unwrap();
            assert!(!config.environment.enabled);
        });
    }

    #[test]
    fn wrong_password_keeps_runtime_veil_and_clears_password() {
        isolated(|| {
            Vault::create("Test#Valid2026Lock", None, false).unwrap();
            let mut gate = GateState::unlock();
            gate.veiled = true;
            let mut shell = AppShell::gate(gate, None);
            shell.apply_outcome(
                &egui::Context::default(),
                GateOutcome::Unlock("wrong-password".into()),
            );
            let result = {
                let ShellPhase::Unlocking(state) = &shell.phase else {
                    panic!("unlock verification should run in the background")
                };
                state
                    .rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .expect("unlock worker should finish")
            };
            shell.finish_unlock(&egui::Context::default(), result);
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("wrong password unlocked workspace")
            };
            assert!(gate.veiled);
            assert!(gate.password.is_empty());
            assert_eq!(gate.error.as_deref(), Some("密码不正确"));
        });
    }

    fn set_biometric_phase(shell: &mut AppShell) {
        let (_tx, rx) = std::sync::mpsc::channel();
        shell.phase = ShellPhase::Unlocking(UnlockState {
            rx,
            veiled: false,
            recover_environment: false,
            biometric: true,
            started_at: Instant::now(),
            cancel: Some(crate::biometric::BioCancelToken::default()),
            environment_block: None,
            environment_block_auto_clear: false,
        });
    }

    #[test]
    fn biometric_error_keeps_unlock_gate_and_cancel_is_neutral_notice() {
        isolated(|| {
            storage::set_current_slot(DataSlot::Real);
            Vault::create("Test#Valid2026Lock", None, false).unwrap();
            let ctx = egui::Context::default();
            let mut shell = AppShell::gate(GateState::unlock(), None);

            set_biometric_phase(&mut shell);
            shell.finish_unlock(&ctx, Err("模拟指纹硬件暂不可用".into()));
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("指纹硬件错误不能把锁屏改成损坏页或进工作区")
            };
            assert_eq!(gate.mode, GateMode::Unlock);
            assert_eq!(gate.error.as_deref(), Some("模拟指纹硬件暂不可用"));
            assert!(crate::vault::key_handle().is_none());
            assert!(
                !fingerprint_entry_visible(gate),
                "未开启绑定时不能显示指纹按钮"
            );

            set_biometric_phase(&mut shell);
            shell.finish_unlock(&ctx, Ok(None));
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("取消指纹应保持锁屏")
            };
            assert!(gate.error.is_none());
            assert!(gate.notice.is_some(), "取消指纹给中性提示而不是密码错误");

            // 未开启绑定直接提交指纹事件也不启动解锁。
            shell.apply_outcome(&ctx, GateOutcome::Biometric);
            assert!(matches!(shell.phase, ShellPhase::Gate(_)));
        });
    }

    #[test]
    fn biometric_unlock_cannot_complete_disable_request() {
        isolated(|| {
            storage::set_current_slot(DataSlot::Real);
            let (_, unlocked) = Vault::create("Test#Valid2026Lock", None, false).unwrap();
            let unlocked = unlocked.unwrap();
            crate::vault::set_key_handle_for_slot(*unlocked.dek, true, DataSlot::Real);
            crate::vault::request_disable().unwrap();
            crate::vault::clear_key_handle();
            assert!(crate::vault::disable_marker_present());

            let mut gate = GateState::unlock();
            assert!(
                !fingerprint_entry_visible(&gate),
                "申请停用期间锁屏不出指纹入口"
            );
            gate.veiled = false;
            let ctx = egui::Context::default();
            let mut shell = AppShell::gate(gate, None);
            set_biometric_phase(&mut shell);
            shell.finish_unlock(&ctx, Ok(Some(unlocked)));

            assert!(
                matches!(&shell.phase, ShellPhase::Gate(g) if g.notice.is_some() && g.error.is_none()),
                "停用标记在途时指纹不能替用户确认解密停用"
            );
            assert!(crate::vault::key_handle().is_none());
            assert_eq!(Vault::probe(), Probe::Locked, "锁文件必须原样保留");
            crate::vault::cancel_disable();
        });
    }

    #[test]
    fn biometric_manual_abort_cancels_token_and_restores_password_gate() {
        isolated(|| {
            storage::set_current_slot(DataSlot::Real);
            Vault::create("Test#Valid2026Lock", None, false).unwrap();
            let token = crate::biometric::BioCancelToken::default();
            let mut shell = AppShell::gate(GateState::unlock(), None);
            if let ShellPhase::Gate(gate) = &mut shell.phase {
                gate.veiled = true;
                gate.password = "已输入的旧密码".into();
            }
            shell.phase = ShellPhase::Unlocking(UnlockState {
                rx: std::sync::mpsc::channel().1,
                veiled: true,
                recover_environment: false,
                biometric: true,
                started_at: Instant::now(),
                cancel: Some(token.clone()),
                environment_block: None,
                environment_block_auto_clear: false,
            });

            shell.abort_biometric_to_password(None);
            assert!(token.is_cancelled(), "放弃指纹必须同步取消系统弹窗");
            let ShellPhase::Gate(gate) = &shell.phase else {
                panic!("改用密码后应回到密码锁屏")
            };
            assert!(gate.veiled, "运行时锁定的遮蔽层必须保留");
            assert!(gate.password.is_empty(), "回密码页不带入半成品密码");
            assert!(gate.notice.is_none());
            assert!(!gate.focused, "密码框在下一帧应重新获得焦点");
        });
    }

    #[test]
    fn biometric_unlock_card_renders_without_overlap_at_both_sizes() {
        theme::set_current(crate::models::ThemeName::default());
        for size in [egui::vec2(1280.0, 566.0), egui::vec2(380.0, 258.0)] {
            let ctx = egui::Context::default();
            theme::configure_fonts(&ctx, &FontConfig::default());
            theme::configure_style(&ctx);
            let (_tx, rx) = std::sync::mpsc::channel();
            let state = UnlockState {
                rx,
                veiled: true,
                recover_environment: false,
                biometric: true,
                started_at: Instant::now(),
                cancel: None,
                environment_block: None,
                environment_block_auto_clear: false,
            };
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            for _ in 0..2 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            assert!(!biometric_unlock_card(ui, &state, 1.2));
                        });
                    },
                );
                output.textures_delta.clear();
            }
        }
    }

    #[test]
    #[cfg(windows)]
    fn pending_auto_biometric_is_dropped_once_user_starts_typing_password() {
        isolated(|| {
            storage::set_current_slot(DataSlot::Real);
            Vault::create("Test#Valid2026Lock", None, false).unwrap();
            // 造一个尺寸合法的凭据占位文件，使 is_enrolled() 为真，验证自动排程与用户输入的互斥。
            let dir = storage::config_dir().unwrap();
            std::fs::write(dir.join("vault.dat.bio"), vec![0u8; 120]).unwrap();

            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.schedule_auto_biometric(Duration::from_millis(10));
            assert!(
                shell.auto_biometric_at.is_some(),
                "开启绑定后应排上自动指纹"
            );
            // 还没输密码且没到时间：保留排程、不弹框。
            shell.poll_auto_biometric(&egui::Context::default());
            assert!(matches!(shell.phase, ShellPhase::Gate(_)));
            assert!(shell.auto_biometric_at.is_some());

            // 用户在到点前开始输密码：自动排程被撤掉，不会突然弹框抢焦。
            if let ShellPhase::Gate(gate) = &mut shell.phase {
                gate.password.push('a');
            }
            std::thread::sleep(Duration::from_millis(15));
            shell.poll_auto_biometric(&egui::Context::default());
            assert!(shell.auto_biometric_at.is_none());
            assert!(matches!(shell.phase, ShellPhase::Gate(_)));
        });
    }

    /// 启用密码保护后，磁盘上的稿件库必须**当场**变成密文：
    /// 推迟到下次解锁等于让正文在磁盘上多敞开一段时间。
    #[test]
    fn enabling_password_encrypts_the_database_right_away() {
        isolated(|| {
            // 先造一份明文库与明文配置，模拟“还没启用锁”的状态。
            let db = storage::manuscript_db_path().unwrap();
            {
                let conn = rusqlite::Connection::open(&db).unwrap();
                conn.execute_batch("CREATE TABLE t(body TEXT);").unwrap();
                conn.execute("INSERT INTO t(body) VALUES ('机密正文')", [])
                    .unwrap();
            }
            assert!(
                !crate::vault::slot_has_encrypted_data(DataSlot::Real),
                "前置条件：此时磁盘上还没有密文"
            );

            // 走设置页的“启用密码保护”。
            let mut app = crate::app::management_samples::fixture();
            app.vault_enable_with_for_test("Test#Enable2026Lock", None);

            // 外壳下一帧接到请求 → 丢弃工作区 → 后台迁移 → 重建工作区。
            let ctx = egui::Context::default();
            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.phase = ShellPhase::Ready(Box::new(app));
            shell.process_enable_encrypt_for_test(&ctx);

            // 迁移在后台线程里跑，等它完成。
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                if let ShellPhase::Gate(gate) = &shell.phase
                    && let Some(working) = &gate.working
                    && let Ok(result) = working.rx.try_recv()
                {
                    result.expect("加密迁移应当成功");
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "加密迁移应在超时前完成"
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
            }

            // 磁盘上的库已经是密文：不再能当明文 SQLite 打开。
            let head = std::fs::read(&db).unwrap();
            assert!(
                !head.starts_with(b"SQLite format 3"),
                "启用密码后稿件库不该再是明文 SQLite"
            );
            assert!(
                crate::vault::slot_has_encrypted_data(DataSlot::Real),
                "启用密码后磁盘上应能检出密文数据"
            );
        });
    }

    /// 锁定后回到密码框，输入框必须还是主题底色。
    ///
    /// 这里复现「有时输入框变成黑色」：`lock_now` 曾把整个 `egui::Memory` 换成
    /// 默认值，连 `options` 里的明暗偏好、亮/暗两套全局样式与界面缩放一起清掉。
    /// 锁屏卡片仍按 `theme::surface()` 画，输入框却退回 egui 内建配色——深色系统
    /// 上就是一块近黑的底，浅色系统上是另一套灰底，明暗与卡片对不上。
    #[test]
    fn relocking_keeps_the_themed_password_field() {
        isolated(|| {
            theme::set_current(crate::models::ThemeName::default());
            let ctx = egui::Context::default();
            theme::configure_fonts(&ctx, &FontConfig::default());
            theme::configure_style(&ctx);
            ctx.options_mut(|options| options.zoom_factor = 1.25);

            let mut app = crate::app::management_samples::fixture();
            app.config.theme = crate::models::ThemeName::default();
            app.config.theme_follows_system = false;
            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.phase = ShellPhase::Ready(Box::new(app));
            shell.lock_now(&ctx);

            assert_eq!(
                ctx.theme(),
                egui::Theme::Light,
                "锁屏不能丢掉明暗偏好，否则输入框会按系统明暗换一套内建配色"
            );
            assert_eq!(
                ctx.options(|options| options.zoom_factor),
                1.25,
                "锁屏不能顺手把界面缩放清回 100%"
            );

            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(380.0, 250.0));
            let mut field_fill = None;
            for _ in 0..2 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            if let ShellPhase::Gate(gate) = &mut shell.phase {
                                gate_ui(ui, gate);
                            }
                        });
                    },
                );
                output.textures_delta.clear();
                for clipped in &output.shapes {
                    if let egui::Shape::Rect(rect) = &clipped.shape
                        && (rect.rect.height() - 40.0).abs() < 0.5
                        && rect.rect.width() > 150.0
                    {
                        field_fill = Some(rect.fill);
                    }
                }
            }
            assert_eq!(
                field_fill.expect("锁屏应画出密码框"),
                theme::surface(),
                "锁定后的密码框必须沿用主题底色，不能退回 egui 内建配色"
            );
        });
    }

    /// 旧版本写下的外壳偏好没有 `follows_system`：缺省必须与
    /// `AppConfig::default()` 一致按「跟随系统」处理，否则锁屏会停在手动主题、
    /// 解锁后工作区却按系统明暗换色；新版本写回后要能原样读回主题、跟随开关、
    /// 字体与缩放。
    #[test]
    fn shell_preferences_round_trip_and_old_values_follow_system_default() {
        use std::collections::BTreeMap;
        struct MemoryStorage(BTreeMap<String, String>);
        impl eframe::Storage for MemoryStorage {
            fn get_string(&self, key: &str) -> Option<String> {
                self.0.get(key).cloned()
            }
            fn set_string(&mut self, key: &str, value: String) {
                self.0.insert(key.to_owned(), value);
            }
            fn remove_string(&mut self, key: &str) {
                self.0.remove(key);
            }
            fn flush(&mut self) {}
        }
        let old_ron = r#"(size:(1280.0,820.0),position:Some((80.0,60.0)),maximized:false,fullscreen:false,theme:nord)"#;
        let mut storage =
            MemoryStorage(BTreeMap::from([(SHELL_KEY.to_owned(), old_ron.to_owned())]));
        let old: ShellPreferences =
            eframe::get_value(&storage, SHELL_KEY).expect("旧版本的外壳偏好应能读取");
        assert_eq!(old.theme, crate::models::ThemeName::Nord);
        assert!(
            old.follows_system,
            "旧偏好缺跟随开关时应按 AppConfig 默认值跟随系统"
        );
        assert_eq!(old.ui_scale, 1.0);
        assert_eq!(old.ui_font, crate::models::FontChoice::default());

        let ui_font = crate::models::FontChoice {
            path: "/tmp/shell-font.ttf".into(),
            ..Default::default()
        };
        eframe::set_value(
            &mut storage,
            SHELL_KEY,
            &ShellPreferences {
                follows_system: true,
                ui_font: ui_font.clone(),
                ui_scale: 1.25,
                ..old
            },
        );
        let back: ShellPreferences =
            eframe::get_value(&storage, SHELL_KEY).expect("新版本的外壳偏好应能读取");
        assert!(
            back.follows_system && back.theme == crate::models::ThemeName::Nord,
            "跟随开关与主题都要写回并读回"
        );
        assert_eq!(back.ui_font, ui_font, "界面字体要跨重启保住");
        assert_eq!(back.ui_scale, 1.25, "界面缩放要跨重启保住");
    }

    /// 没有任何配置与外壳偏好时（全新安装或偏好丢失），锁屏外观必须与
    /// `AppConfig::default()` 一致：跟随系统明暗，而不是退回手动浅色。
    #[test]
    fn shell_appearance_fallback_follows_the_system_default() {
        let appearance = shell_appearance_for(None, None);
        assert_eq!(appearance.theme, crate::models::ThemeName::default());
        assert!(appearance.follows_system);
        assert_eq!(appearance.fonts, FontConfig::default());
        assert_eq!(appearance.ui_scale, 1.0);
    }

    /// 锁屏选配色：跟随系统时按系统明暗取预设，手动主题不随系统走；
    /// 系统还没报告明暗时先用手动主题，下一帧再校正。
    #[test]
    fn gate_theme_follows_the_system_only_when_asked() {
        use crate::models::ThemeName;
        assert_eq!(
            gate_theme_name(ThemeName::MoonWhite, true, Some(egui::Theme::Dark)),
            ThemeName::Nord
        );
        assert_eq!(
            gate_theme_name(ThemeName::Nord, true, Some(egui::Theme::Light)),
            ThemeName::MoonWhite
        );
        assert_eq!(
            gate_theme_name(ThemeName::Smartisan, false, Some(egui::Theme::Dark)),
            ThemeName::Smartisan
        );
        assert_eq!(
            gate_theme_name(ThemeName::Smartisan, true, None),
            ThemeName::Smartisan
        );
    }

    /// 锁屏期间系统切到深色，登录框也要跟着换，不能等解锁后才变。
    #[test]
    fn locked_shell_follows_a_system_dark_switch() {
        isolated(|| {
            theme::set_current(crate::models::ThemeName::default());
            let ctx = egui::Context::default();
            theme::configure_fonts(&ctx, &FontConfig::default());
            theme::configure_style(&ctx);
            let mut shell = AppShell::gate(GateState::unlock(), None);
            shell.gate_follows_system = true;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    system_theme: Some(egui::Theme::Dark),
                    ..Default::default()
                },
                |_ui| shell.sync_gate_theme(&ctx),
            );
            output.textures_delta.clear();
            assert_eq!(
                theme::current().label,
                theme::by_name(crate::models::ThemeName::Nord).label,
                "系统深色时锁屏应换成北欧，而不是停在浅色月白"
            );
        });
    }

    #[test]
    fn repeated_lock_unlock_keeps_instance_queue_but_consumes_startup_import_once() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut startup = StartupBundle {
            startup_imports: Some(vec![PathBuf::from("first.gwx")]),
            instance: None,
            forwarded_requests: Some(receiver),
            macos_titlebar_metrics: None,
        };

        let (imports, _, receiver, _) = startup.take_workspace_resources();
        assert_eq!(imports, [PathBuf::from("first.gwx")]);
        startup.retain_lifecycle(None, receiver);

        sender
            .send(vec![PathBuf::from("while-locked.gwx")])
            .unwrap();
        let (imports, _, receiver, _) = startup.take_workspace_resources();
        assert!(
            imports.is_empty(),
            "startup imports must not replay after relock"
        );
        assert_eq!(
            receiver.as_ref().unwrap().try_recv().unwrap(),
            [PathBuf::from("while-locked.gwx")],
            "the single-instance inbox must remain drained while the workspace is locked"
        );
        startup.retain_lifecycle(None, receiver);

        let (imports, _, receiver, _) = startup.take_workspace_resources();
        assert!(imports.is_empty());
        assert!(
            receiver.is_some(),
            "another lock/unlock cycle retains the inbox receiver"
        );
    }
}
