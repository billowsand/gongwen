//! 导出执行阶段统一持有的密码凭据（只在内存存在，绝不写日志或配置明文）。

use zeroize::Zeroizing;

use super::policy::WorkspaceScope;
use crate::export::protection::Protection;

pub(crate) enum ExportKey {
    /// 带工作区句柄的导出密码（已保存或一次性导出密码）：可做文件原生加密与 7z。
    Protection(Protection),
    /// 自定义 7z 归档密码（不依赖 DEK 句柄，只做 7z 容器加密；无锁工作区也可用）。
    Archive {
        password: Zeroizing<String>,
        scope: WorkspaceScope,
    },
    /// 全量备份专用独立密码（只用于备份流式 7z，不进入普通封装器）。
    Backup {
        password: Zeroizing<String>,
        scope: WorkspaceScope,
    },
}

impl ExportKey {
    pub(crate) fn from_protection(protection: Protection) -> Self {
        Self::Protection(protection)
    }

    pub(crate) fn custom_archive(password: Zeroizing<String>, scope: WorkspaceScope) -> Self {
        Self::Archive { password, scope }
    }

    pub(crate) fn backup(password: Zeroizing<String>, scope: WorkspaceScope) -> Self {
        Self::Backup { password, scope }
    }

    pub(crate) fn password_text(&self) -> &str {
        match self {
            Self::Protection(protection) => protection.password_text(),
            Self::Archive { password, .. } | Self::Backup { password, .. } => password,
        }
    }

    pub(crate) fn protection(&self) -> Option<&Protection> {
        match self {
            Self::Protection(protection) => Some(protection),
            _ => None,
        }
    }

    pub(crate) fn check_scope(&self) -> Result<(), anyhow::Error> {
        match self {
            Self::Protection(protection) => protection.check_slot(),
            Self::Archive { scope, .. } | Self::Backup { scope, .. } => scope.verify(),
        }
    }
}
