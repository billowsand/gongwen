//! 统一导出权限策略：敏感性分类、风险位标志、工作区作用域与明文许可令牌。
//!
//! 纯函数与令牌签发集中在这里，替代旧 `output_guard` 按提示文案字符串相等判断
//! 出口类别的做法。产品矩阵见 `docs/unified-export-design.md` §6.3（D1–D5 已确认）。

use std::ops::{BitOr, BitOrAssign};

use anyhow::{Result, ensure};

use crate::export::protection::{PlaintextGrant, marking_requires_password};
use crate::models::ExportPolicySettings;
use crate::storage::DataSlot;

/// 导出数据敏感性：密级只是其中一类来源，词表/接口/备份有各自的分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sensitivity {
    Classified,
    Unclassified { internal: bool },
    AuxiliarySensitive,
    DisasterBackup,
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

/// 明文释放许可：只有权限引擎（本模块）在用户完成风险确认后才能签发，
/// 且绑定签发时的槽位与解锁身份。本机明文写出与介质刻录接口都必须持有它。
pub(crate) struct PlaintextPermit {
    grant: PlaintextGrant,
    scope: WorkspaceScope,
}

impl PlaintextPermit {
    /// 只允许由统一导出会话在风险确认完成后调用。
    pub(crate) fn issue(risks: RiskFlags) -> Result<Self> {
        ensure!(!risks.is_empty(), "空风险集不能签发明文许可");
        let scope = WorkspaceScope::capture();
        scope.verify()?;
        let grant = PlaintextGrant::new()?;
        Ok(Self { grant, scope })
    }

    pub(crate) fn verify(&self) -> Result<()> {
        self.scope.verify()?;
        self.grant.check()
    }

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
        if !self.workspace_writable() || matches!(self.sensitivity, Sensitivity::DisasterBackup) {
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
    fn plaintext_permit_enforces_risk_and_workspace_identity() {
        assert!(PlaintextPermit::issue(RiskFlags(0)).is_err());
        let permit = PlaintextPermit::issue(RiskFlags::PLAINTEXT_FILE).unwrap();
        assert!(permit.verify().is_ok());
    }
}
