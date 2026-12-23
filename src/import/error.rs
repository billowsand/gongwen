//! 导入侧类型化错误：只有 [`ImportFailure::WrongPassword`] 触发密码框重试。

use std::fmt;

/// 导入失败的结构化分类。界面与状态机按变体分支，**不解析中文原因串**。
#[derive(Debug)]
pub(crate) enum ImportFailure {
    /// 文件或包内条目/解压总量超过预算。
    TooLarge(String),
    /// 密码错误或加密头解不开：唯一允许重弹密码框的变体。
    WrongPassword,
    /// 文件头已解开后的数据块损坏、CRC/哈希不符等：密码已确认无误，不再索要密码。
    CorruptArchive(String),
    /// 不是期望的容器格式（或旧版二进制 Office 不是 Agile 加密包）。
    WrongFormat(String),
    /// 包内符合业务条件的候选条目/文件不唯一。
    AmbiguousEntries(String),
    /// 业务解析或业务规则校验失败。
    Business(String),
    /// 槽位切换、重新解锁或正在锁定，迟到结果不得写入新工作区。
    WorkspaceChanged,
}

impl ImportFailure {
    /// 是否应重新弹出密码框。刻意做成穷举之外的显式匹配：只有密码错返回 true。
    pub(crate) fn is_password_retryable(&self) -> bool {
        matches!(self, Self::WrongPassword)
    }

    /// 兼容尚未迁移的 `anyhow` 业务闭包：只有密码类标记映射为密码错，其余为业务错误。
    pub(crate) fn from_anyhow(error: anyhow::Error) -> Self {
        if super::container::is_password_error(&error) {
            Self::WrongPassword
        } else {
            Self::Business(format!("{error:#}"))
        }
    }
}

impl fmt::Display for ImportFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(detail) => write!(f, "{detail}"),
            Self::WrongPassword => f.write_str("密码不正确"),
            Self::CorruptArchive(detail) => write!(f, "压缩包内容损坏：{detail}"),
            Self::WrongFormat(detail) => write!(f, "文件格式不符：{detail}"),
            Self::AmbiguousEntries(detail) => write!(f, "包内候选文件不唯一：{detail}"),
            Self::Business(detail) => f.write_str(detail),
            Self::WorkspaceChanged => f.write_str("工作区已锁定或切换"),
        }
    }
}

impl std::error::Error for ImportFailure {}
