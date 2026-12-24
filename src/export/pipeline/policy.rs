//! 统一导出权限策略：敏感性分类、风险位标志、工作区作用域与明文许可令牌。
//!
//! 纯函数与令牌签发集中在这里，替代旧 `output_guard` 按提示文案字符串相等判断
//! 出口类别的做法。产品矩阵见 `docs/unified-export-design.md` §6.3（D1–D5 已确认）。

use std::ops::{BitOr, BitOrAssign};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, ensure};

use super::seal::SealMode;
use crate::export::protection::{PlaintextGrant, marking_requires_password};
use crate::models::ExportPolicySettings;
use crate::storage::DataSlot;

/// 导出数据敏感性：密级只是其中一类来源，词表/接口/备份有各自的分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sensitivity {
    Classified,
    Unclassified {
        internal: bool,
    },
    AuxiliarySensitive,
    /// 纯内置静态公开内容（如内置技能包，仅 AI 版生产路径使用）：不弹业务明文风险确认、
    /// 不走 `PlaintextPermit`，直接经 `seal_public_static_batch` + `write_local` 原子写出（见 §6.1 / D4 豁免）。
    #[cfg(any(test, feature = "ai-workbench"))]
    PublicStatic,
    DisasterBackup,
}

/// 封装方式可选范围与调用方偏好；权限与目标默认档统一由 [`PolicyEngine::mode_decision`] 裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SealOffer {
    /// 默认档由策略矩阵与 D4/D5 推导（非涉密文档本机默认明文、介质默认加密）。
    Auto {
        allow_native: bool,
        allow_archive7z: bool,
    },
    /// 调用方指定业务默认档（如词表默认原生加密、纯 7z 包默认 Archive7z），仍须过权限阶梯收敛。
    Choose {
        default: SealMode,
        allow_native: bool,
        allow_archive7z: bool,
    },
    ArchiveOnly,
}

/// 导出完成后的期望动作：用于在向导内一次性合并确认风险，避免导出成功后二次弹模态框。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AfterExportAction {
    #[default]
    None,
    OpenInAppMemory,
    OpenExternal,
    Reveal,
}

impl AfterExportAction {
    /// 是否会把落盘文件交给外部系统程序打开（触发 `RiskFlags::EXTERNAL_OPEN`）。
    pub(crate) fn opens_external_program(self) -> bool {
        matches!(self, Self::OpenExternal)
    }
}

/// 单一模式裁决结果：初始默认档与当前目标下允许的三类方式，以及该默认档对应的风险位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModeDecision {
    pub(crate) default_mode: SealMode,
    pub(crate) allowed_native: bool,
    pub(crate) allowed_archive7z: bool,
    pub(crate) allowed_plaintext: bool,
    pub(crate) risk_flags: RiskFlags,
}

impl Sensitivity {
    pub(crate) fn from_markings<'a>(markings: impl IntoIterator<Item = &'a str>) -> Self {
        let mut internal = false;
        for marking in markings {
            let trimmed = marking.trim();
            if marking_requires_password(trimmed) {
                return Self::Classified;
            }
            if trimmed == "内部" {
                internal = true;
            }
        }
        Self::Unclassified { internal }
    }

    #[cfg(test)]
    pub(crate) fn is_classified(self) -> bool {
        matches!(self, Self::Classified)
    }
}

/// 外发风险位标志：确认文案与是否签发 permit 都从同一组标志生成。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct RiskFlags(pub u32);

impl RiskFlags {
    pub const PLAINTEXT_FILE: Self = Self(1 << 0);
    pub const PLAINTEXT_MEDIA: Self = Self(1 << 1);
    pub const EXTERNAL_OPEN: Self = Self(1 << 3);
    pub const PRINT_QUEUE: Self = Self(1 << 4);
    pub const CLIPBOARD: Self = Self(1 << 5);
    pub const PII_CONTENT: Self = Self(1 << 6);

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// 固定顺序生成确认条目，界面逐条展示；不用于控制逻辑分支。
    pub(crate) fn descriptions(self) -> Vec<&'static str> {
        let mut items = Vec::new();
        if self.contains(Self::PLAINTEXT_FILE) {
            items.push("文件以明文保存，正文、图片、人员、单位等敏感信息不受密码或应用锁保护，锁定应用不能撤回已写出的文件。");
        }
        if self.contains(Self::PLAINTEXT_MEDIA) {
            items.push("刻录到光盘 / IS903 的文件不加密，任何拿到介质的人都能直接读取和复制；物理介质一旦交付即不可撤回。");
        }
        if self.contains(Self::PII_CONTENT) {
            items.push(
                "内容包含人员姓名、职务、联系电话或单位名称等信息，请注意确认导出范围与接收对象。",
            );
        }
        if self.contains(Self::EXTERNAL_OPEN) {
            items.push("随后交给系统程序打开时，阅读器或 Office/WPS 可能生成最近记录、缩略图、恢复文件等副本。");
        }
        if self.contains(Self::PRINT_QUEUE) {
            items.push("打印会把明文交给系统打印队列和打印机：队列缓存、打印机缓存与纸件不受应用锁保护（虚拟打印机会生成普通 PDF）。");
        }
        if self.contains(Self::CLIPBOARD) {
            items.push("内容交给系统剪贴板后，剪贴板历史、跨设备同步或第三方工具可能保存副本，清空当前剪贴板不能保证删除历史。");
        }
        items
    }
}

impl BitOr for RiskFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for RiskFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// 捕获当前工作区身份（槽位 + 解锁句柄），供弹窗确认期间与后台写出前核对。
#[derive(Clone)]
pub(crate) struct WorkspaceScope {
    pub(crate) slot: DataSlot,
    pub(crate) unlock: Option<crate::vault::KeyHandle>,
}

impl WorkspaceScope {
    pub(crate) fn capture() -> Self {
        Self {
            slot: crate::storage::current_slot(),
            unlock: crate::vault::key_handle(),
        }
    }

    pub(crate) fn verify(&self) -> Result<()> {
        ensure!(
            crate::vault::workspace_matches(self.unlock.as_ref(), self.slot),
            "工作区已锁定或切换，已取消导出"
        );
        ensure!(
            !crate::storage::writes_blocked(),
            "工作区正在锁定，已取消导出"
        );
        Ok(())
    }
}

/// 明文释放许可：只有权限引擎在用户完成风险确认后才能签发。
/// 绑定签发时的槽位/解锁身份、风险位与目标类型（本机文件 vs 介质刻录），并在写出/刻录前单次消费；
/// 因此 `EXTERNAL_OPEN` 或打印/剪贴板确认绝不能被拿来授权写出明文文件。
pub(crate) struct PlaintextPermit {
    grant: PlaintextGrant,
    scope: WorkspaceScope,
    on_medium: bool,
    used: AtomicBool,
}

impl PlaintextPermit {
    /// 只允许由统一导出会话/封装器在风险确认完成后调用。
    /// `on_medium = false` 要求风险位含 `PLAINTEXT_FILE`，`true` 要求含 `PLAINTEXT_MEDIA`。
    pub(crate) fn issue(risks: RiskFlags, on_medium: bool) -> Result<Self> {
        ensure!(!risks.is_empty(), "空风险集不能签发明文许可");
        let target_flag = if on_medium {
            RiskFlags::PLAINTEXT_MEDIA
        } else {
            RiskFlags::PLAINTEXT_FILE
        };
        ensure!(
            risks.contains(target_flag),
            "明文许可必须包含对应目标（本机明文文件或明文刻录）的风险确认"
        );
        let scope = WorkspaceScope::capture();
        scope.verify()?;
        let grant = PlaintextGrant::new()?;
        Ok(Self {
            grant,
            scope,
            on_medium,
            used: AtomicBool::new(false),
        })
    }

    pub(crate) fn verify(&self) -> Result<()> {
        ensure!(
            !self.used.load(Ordering::SeqCst),
            "明文风险确认许可已被消费，不能重复使用"
        );
        self.scope.verify()?;
        self.grant.check()
    }

    pub(crate) fn verify_for(&self, on_medium: bool) -> Result<()> {
        self.verify()?;
        ensure!(
            self.on_medium == on_medium,
            "明文许可确认的目标类型（本机文件/介质刻录）与本次导出目标不一致"
        );
        Ok(())
    }

    /// 在一次本地写出或一次介质刻录开始前消费许可；第二次使用立即拒绝。
    pub(crate) fn consume(&self, on_medium: bool) -> Result<()> {
        self.verify_for(on_medium)?;
        ensure!(
            !self.used.swap(true, Ordering::SeqCst),
            "明文风险确认许可已被消费，不能重复使用"
        );
        Ok(())
    }

    /// 供已消费许可的 `SealedBatch` 内部逐文件执行带槽位检查的明文原子写。
    pub(crate) fn grant(&self) -> &PlaintextGrant {
        &self.grant
    }
}

/// 纯函数权限判定（不访问 egui，不修改全局状态）。
#[derive(Clone, Copy)]
pub(crate) struct PolicyEngine {
    pub sensitivity: Sensitivity,
    pub settings: ExportPolicySettings,
    pub has_unlock_key: bool,
    pub workspace_blocked: bool,
}

impl PolicyEngine {
    /// `workspace_blocked` 表示「当前正在锁定/锁屏」（纯内存状态），不是「应用锁已启用」。
    /// `has_unlock_key` 表示当前持有解锁密钥。
    pub(crate) fn new(
        sensitivity: Sensitivity,
        settings: ExportPolicySettings,
        has_unlock_key: bool,
        workspace_blocked: bool,
    ) -> Self {
        Self {
            sensitivity,
            settings,
            has_unlock_key,
            workspace_blocked,
        }
    }

    pub(crate) fn workspace_writable(&self) -> bool {
        !self.workspace_blocked
    }

    /// 明文是否被策略允许（hard rule > 本机设置）。
    pub(crate) fn allow_plaintext(&self, on_medium: bool) -> bool {
        // PublicStatic 不通过 PlaintextPermit 选明文档，走独立公开内容原子写通道。
        if !self.workspace_writable() || matches!(self.sensitivity, Sensitivity::DisasterBackup) {
            return false;
        }
        #[cfg(any(test, feature = "ai-workbench"))]
        if matches!(self.sensitivity, Sensitivity::PublicStatic) {
            return false;
        }
        if !self.has_unlock_key {
            // 无锁普通工作区只能本机明文交付（归档包仍可设密码），默认明文并确认一次（D4），
            // 但「允许本机明文导出」总开关关闭时同样生效。
            return !on_medium && self.settings.allow_plaintext_local;
        }
        if on_medium {
            self.settings.allow_plaintext_media
        } else {
            match self.sensitivity {
                Sensitivity::Classified => false,
                _ => self.settings.allow_plaintext_local,
            }
        }
    }

    /// 默认是否选明文：介质刻录一律默认加密（D2）；有锁工作区的文档按 D5 口径。
    pub(crate) fn default_plaintext(&self, on_medium: bool) -> bool {
        if !self.allow_plaintext(on_medium) || on_medium {
            return false;
        }
        if !self.has_unlock_key {
            return !matches!(self.sensitivity, Sensitivity::DisasterBackup);
        }
        matches!(self.sensitivity, Sensitivity::Unclassified { .. })
    }

    /// 明文风险标志组合。
    pub(crate) fn plaintext_risks(&self, on_medium: bool, external_open: bool) -> RiskFlags {
        let mut flags = if on_medium {
            RiskFlags::PLAINTEXT_MEDIA
        } else {
            RiskFlags::PLAINTEXT_FILE
        };
        if matches!(self.sensitivity, Sensitivity::AuxiliarySensitive) {
            flags |= RiskFlags::PII_CONTENT;
        }
        if external_open {
            flags |= RiskFlags::EXTERNAL_OPEN;
        }
        flags
    }

    /// 会话风险页统一的待确认风险位：明文方式叠加明文风险位；任何方式只要随后要交给
    /// 外部系统程序打开就叠加 `EXTERNAL_OPEN`（不再只在明文分支拼标志却从不展示）。
    pub(crate) fn session_risks(
        &self,
        mode: SealMode,
        on_medium: bool,
        external_open: bool,
    ) -> RiskFlags {
        let mut flags = if mode == SealMode::Plaintext {
            self.plaintext_risks(on_medium, false)
        } else {
            RiskFlags::default()
        };
        if external_open {
            flags |= RiskFlags::EXTERNAL_OPEN;
        }
        flags
    }

    /// 单一封装方式裁决：给定能力边界 `SealOffer` 与目标位置（本机/介质），给出唯一默认档与各档可用性。
    pub(crate) fn mode_decision(
        &self,
        offer: SealOffer,
        on_medium: bool,
        external_open: bool,
    ) -> ModeDecision {
        let (cap_native, cap_archive7z, preferred) = match offer {
            SealOffer::ArchiveOnly => (false, true, SealMode::Archive7z),
            SealOffer::Auto {
                allow_native,
                allow_archive7z,
            } => {
                let preferred = if self.default_plaintext(on_medium) {
                    SealMode::Plaintext
                } else if allow_native && self.has_unlock_key {
                    SealMode::NativeFile
                } else if allow_archive7z {
                    SealMode::Archive7z
                } else {
                    SealMode::Plaintext
                };
                (allow_native, allow_archive7z, preferred)
            }
            SealOffer::Choose {
                default,
                allow_native,
                allow_archive7z,
            } => (allow_native, allow_archive7z, default),
        };
        let mut decision = ModeDecision {
            default_mode: SealMode::Archive7z,
            allowed_native: cap_native && self.has_unlock_key,
            allowed_archive7z: cap_archive7z,
            allowed_plaintext: self.allow_plaintext(on_medium),
            risk_flags: RiskFlags::default(),
        };
        decision.default_mode = self.resolve_mode(&decision, on_medium, preferred);
        decision.risk_flags = self.session_risks(decision.default_mode, on_medium, external_open);
        decision
    }

    /// 当前所选方式不再合法（例如切介质/改设置/初始请求与权限不符）时的唯一收敛阶梯。
    /// 只要当前方式本身在 `decision` 允许范围内就原样保留，不干扰用户在界面上的显式选择。
    pub(crate) fn clamp_mode(
        &self,
        offer: SealOffer,
        current: SealMode,
        on_medium: bool,
    ) -> SealMode {
        let decision = self.mode_decision(offer, on_medium, false);
        self.resolve_mode(&decision, on_medium, current)
    }

    /// 用户在向导里切换「本机文件 ↔ 光盘/IS903」时的目标联动规则（唯一入口）：
    /// 从本机明文切到介质时退回加密默认档（D2 介质默认加密），其余按 `clamp_mode` 收敛。
    pub(crate) fn switch_target_mode(
        &self,
        offer: SealOffer,
        current: SealMode,
        new_on_medium: bool,
    ) -> SealMode {
        if new_on_medium && current == SealMode::Plaintext {
            self.clamp_mode(offer, SealMode::NativeFile, true)
        } else {
            self.clamp_mode(offer, current, new_on_medium)
        }
    }

    fn resolve_mode(
        &self,
        decision: &ModeDecision,
        on_medium: bool,
        preferred: SealMode,
    ) -> SealMode {
        let allowed = |mode: SealMode| match mode {
            SealMode::NativeFile => decision.allowed_native,
            SealMode::Archive7z => decision.allowed_archive7z,
            SealMode::Plaintext => decision.allowed_plaintext,
        };
        if allowed(preferred) {
            return preferred;
        }
        // 首选档不可用（例如无锁工作区请求 NativeFile，或禁明文时请求 Plaintext）：
        // 优先对齐策略默认明文（D4/D5），再退原生加密、7z 加密、最后才是允许的明文。
        if decision.allowed_plaintext && self.default_plaintext(on_medium) {
            return SealMode::Plaintext;
        }
        if decision.allowed_native {
            return SealMode::NativeFile;
        }
        if decision.allowed_archive7z {
            return SealMode::Archive7z;
        }
        if decision.allowed_plaintext {
            return SealMode::Plaintext;
        }
        // 任何档都不允许（如锁定过渡态）：原样保留让界面呈现禁用/提示，不静默选明文。
        preferred
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(sensitivity: Sensitivity, has_key: bool, local: bool, media: bool) -> PolicyEngine {
        PolicyEngine::new(
            sensitivity,
            ExportPolicySettings {
                allow_plaintext_local: local,
                allow_plaintext_media: media,
            },
            has_key,
            false,
        )
    }

    #[test]
    fn sensitivity_takes_max_classification_and_treats_unknown_as_classified() {
        assert_eq!(
            Sensitivity::from_markings(["公开", "秘密"]),
            Sensitivity::Classified
        );
        assert_eq!(
            Sensitivity::from_markings(["内部", "商密企业"]),
            Sensitivity::Classified
        );
        assert_eq!(
            Sensitivity::from_markings(["公开", "内部"]),
            Sensitivity::Unclassified { internal: true }
        );
        assert_eq!(
            Sensitivity::from_markings([""]),
            Sensitivity::Unclassified { internal: false }
        );
    }

    #[test]
    fn passwordless_workspace_honours_local_plaintext_switch() {
        // D4：默认开关开启时无锁工作区（含涉密标记）默认本机明文并确认风险。
        let plain_open = engine(Sensitivity::Classified, false, true, true);
        assert!(plain_open.allow_plaintext(false));
        assert!(plain_open.default_plaintext(false));
        assert!(!plain_open.allow_plaintext(true));

        // 用户显式关闭本机明文开关后，无锁工作区也不能再默认或改选明文。
        let plain_closed = engine(
            Sensitivity::Unclassified { internal: false },
            false,
            false,
            true,
        );
        assert!(!plain_closed.allow_plaintext(false));
        assert!(!plain_closed.default_plaintext(false));
    }

    #[test]
    fn policy_matrix_matches_confirmed_d1_to_d5() {
        // 涉密本机：有锁禁明文；介质默认加密但 D2 允许明文（受开关约束）。
        let secret = engine(Sensitivity::Classified, true, true, true);
        assert!(!secret.allow_plaintext(false));
        assert!(!secret.default_plaintext(false));
        assert!(secret.allow_plaintext(true));
        assert!(!secret.default_plaintext(true));

        // 介质开关关闭后连刻录明文也不可点。
        let secret_no_media = engine(Sensitivity::Classified, true, true, false);
        assert!(!secret_no_media.allow_plaintext(true));

        // 非涉密本机：D5 默认明文；介质仍默认加密。
        let internal = engine(
            Sensitivity::Unclassified { internal: true },
            true,
            true,
            true,
        );
        assert!(internal.default_plaintext(false));
        assert!(!internal.default_plaintext(true));

        // 本机明文总开关关闭：非涉密本机也不能选明文。
        let internal_locked_policy = engine(
            Sensitivity::Unclassified { internal: true },
            true,
            false,
            true,
        );
        assert!(!internal_locked_policy.allow_plaintext(false));
        assert!(internal_locked_policy.allow_plaintext(true));

        // 词表/PII：有锁默认加密可选明文；无锁默认明文且需要确认（D4）。
        let pii = engine(Sensitivity::AuxiliarySensitive, true, true, true);
        assert!(!pii.default_plaintext(false));
        assert!(pii.allow_plaintext(false));
        let pii_plain_ws = engine(Sensitivity::AuxiliarySensitive, false, true, true);
        assert!(pii_plain_ws.default_plaintext(false));
        assert_eq!(
            pii_plain_ws.plaintext_risks(false, false),
            RiskFlags::PLAINTEXT_FILE | RiskFlags::PII_CONTENT
        );

        // 备份永不提供明文。
        let backup = engine(Sensitivity::DisasterBackup, true, true, true);
        assert!(!backup.allow_plaintext(false));
        assert!(!backup.allow_plaintext(true));
    }

    #[test]
    fn plaintext_permit_enforces_target_risk_binding_and_single_use() {
        assert!(PlaintextPermit::issue(RiskFlags(0), false).is_err());
        // 只有外部打开风险的令牌不能用于本机或介质明文写出（跨用途越权防护）。
        assert!(PlaintextPermit::issue(RiskFlags::EXTERNAL_OPEN, false).is_err());
        assert!(PlaintextPermit::issue(RiskFlags::PII_CONTENT, false).is_err());

        let local = PlaintextPermit::issue(RiskFlags::PLAINTEXT_FILE, false).unwrap();
        assert!(local.verify().is_ok());
        assert!(local.verify_for(true).is_err(), "本机许可不能用于介质刻录");
        local.consume(false).unwrap();
        assert!(local.verify().is_err(), "消费后 verify 必须失败");
        assert!(local.consume(false).is_err(), "第二次消费必须失败");

        let media = PlaintextPermit::issue(RiskFlags::PLAINTEXT_MEDIA, true).unwrap();
        assert!(media.verify_for(false).is_err(), "介质许可不能用于本机写盘");
        media.consume(true).unwrap();
        assert!(media.consume(true).is_err());
    }

    #[test]
    fn mode_decision_unifies_d5_d2_defaults_and_fallback_ladders() {
        let auto = SealOffer::Auto {
            allow_native: true,
            allow_archive7z: true,
        };
        // D5：非涉密文档有锁本机默认明文、介质默认加密；涉密本机默认原生加密且禁明文。
        let non_secret = engine(
            Sensitivity::Unclassified { internal: false },
            true,
            true,
            true,
        );
        let local = non_secret.mode_decision(auto, false, false);
        assert_eq!(local.default_mode, SealMode::Plaintext);
        assert!(local.allowed_native && local.allowed_archive7z && local.allowed_plaintext);
        assert!(local.risk_flags.contains(RiskFlags::PLAINTEXT_FILE));
        let media = non_secret.mode_decision(auto, true, false);
        assert_eq!(media.default_mode, SealMode::NativeFile);
        assert!(!media.risk_flags.contains(RiskFlags::PLAINTEXT_FILE));
        assert!(
            non_secret.switch_target_mode(auto, SealMode::Plaintext, true) == SealMode::NativeFile,
            "从本机明文切到介质必须退回加密默认档（D2）"
        );

        let secret = engine(Sensitivity::Classified, true, true, true);
        let s_local = secret.mode_decision(auto, false, false);
        assert_eq!(s_local.default_mode, SealMode::NativeFile);
        assert!(!s_local.allowed_plaintext);

        // 决策 1：花脸稿/批量 PDF 传 Auto 时非涉密不再硬编码 NativeFile。
        let classified_no_key = engine(Sensitivity::Classified, false, true, true);
        assert_eq!(
            classified_no_key
                .mode_decision(auto, false, false)
                .default_mode,
            SealMode::Plaintext
        );

        // Choose 显式偏好保持可用即尊重，不可用走单一阶梯；ArchiveOnly 禁明文。
        let choose_plain = SealOffer::Choose {
            default: SealMode::Plaintext,
            allow_native: true,
            allow_archive7z: true,
        };
        assert_eq!(
            secret.clamp_mode(choose_plain, SealMode::Plaintext, false),
            SealMode::NativeFile,
            "涉密请求明文被拒后收敛到原生加密而不是另一条散写阶梯"
        );
        assert_eq!(
            secret.clamp_mode(SealOffer::ArchiveOnly, SealMode::Plaintext, false),
            SealMode::Archive7z
        );
        // 本机明文总开关关闭且无锁：NativeFile 不可用 -> 退 Archive7z，不偷写明文。
        let no_plain_no_key = engine(
            Sensitivity::Unclassified { internal: false },
            false,
            false,
            true,
        );
        assert_eq!(
            no_plain_no_key.clamp_mode(auto, SealMode::Plaintext, false),
            SealMode::Archive7z
        );

        // 加密导出 + 外部打开：风险位非空但不含明文风险位，确认后只需布尔标记无需 PlaintextPermit。
        let enc_open = secret.session_risks(SealMode::NativeFile, false, true);
        assert_eq!(enc_open, RiskFlags::EXTERNAL_OPEN);
        assert!(enc_open.contains(RiskFlags::EXTERNAL_OPEN));
    }

    #[test]
    fn public_static_skips_plaintext_permit_policy() {
        let public = engine(Sensitivity::PublicStatic, true, true, true);
        assert!(!public.allow_plaintext(false));
        assert!(!public.default_plaintext(false));
        assert!(
            public
                .session_risks(SealMode::Archive7z, false, false)
                .is_empty()
        );
    }
}
