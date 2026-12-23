//! 统一导入预算：原始文件、包内条目、总解压量与 ZIP 内层预算一处声明。
//!
//! 硬约束：本软件在某分类下能导出的包，在相同分类下 100% 可回导（例如明文单条目 64 MiB
//! 上限对应的 7z 条目上限也必须是 64 MiB，而不是比明文更低的 32 MiB）。

use std::io::Read as _;
use std::path::Path;

use super::error::ImportFailure;
use crate::file_limits;

pub(crate) const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InboundBudget {
    pub max_file_bytes: u64,
    pub max_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
    pub max_zip_uncompressed: u64,
    pub max_zip_entries: usize,
    pub allow_dir_entries: bool,
}

impl Default for InboundBudget {
    fn default() -> Self {
        Self::archive_default()
    }
}

impl InboundBudget {
    /// 文本/词表类：单条目与文件上限对齐 `MAX_TEXT_BYTES`（64 MiB），总解压 128 MiB。
    pub const fn text_table() -> Self {
        Self {
            max_file_bytes: file_limits::MAX_TEXT_BYTES * 4,
            max_entries: 512,
            max_entry_bytes: file_limits::MAX_TEXT_BYTES,
            max_total_bytes: file_limits::MAX_TEXT_BYTES * 2,
            max_zip_uncompressed: file_limits::MAX_TEXT_BYTES,
            max_zip_entries: 512,
            allow_dir_entries: true,
        }
    }

    /// 个人词表备份：单份 JSON 与条目 64 MiB。
    pub const fn personal_backup() -> Self {
        Self {
            max_file_bytes: file_limits::MAX_TEXT_BYTES * 4,
            max_entries: 512,
            max_entry_bytes: file_limits::MAX_TEXT_BYTES,
            max_total_bytes: file_limits::MAX_TEXT_BYTES,
            max_zip_uncompressed: file_limits::MAX_TEXT_BYTES,
            max_zip_entries: 512,
            allow_dir_entries: true,
        }
    }

    /// Excel 工作簿（标准词库、校对词表）：外层与内层解压 32 MiB。
    pub const fn workbook() -> Self {
        Self {
            max_file_bytes: crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES,
            max_entries: 512,
            max_entry_bytes: crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES,
            max_total_bytes: crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES,
            max_zip_uncompressed: crate::vocabulary_xlsx::MAX_WORKBOOK_BYTES,
            max_zip_entries: 1024,
            allow_dir_entries: true,
        }
    }

    /// 单文档（PDF / Word / 加密 Office）：256 MiB。
    pub const fn document() -> Self {
        Self {
            max_file_bytes: file_limits::MAX_DOCUMENT_BYTES,
            max_entries: 512,
            max_entry_bytes: file_limits::MAX_DOCUMENT_BYTES,
            max_total_bytes: file_limits::MAX_DOCUMENT_BYTES,
            max_zip_uncompressed: file_limits::MAX_DOCUMENT_BYTES,
            max_zip_entries: 4096,
            allow_dir_entries: true,
        }
    }

    /// 通用小容器默认预算：外层 128 MiB、单条目 32 MiB、总解压 64 MiB。
    pub const fn archive_default() -> Self {
        Self {
            max_file_bytes: 128 * MIB,
            max_entries: 512,
            max_entry_bytes: 32 * MIB,
            max_total_bytes: 64 * MIB,
            max_zip_uncompressed: 64 * MIB,
            max_zip_entries: 1024,
            allow_dir_entries: true,
        }
    }

    /// 接口定义/环境配置：单个 YAML/JSON 上限 64 MiB，压缩包未压缩总量上限 256 MiB
    /// （外层压缩文件同上限；既能容纳大批量服务导出回导，又避免解压 4 GiB 驻留内存）。
    #[cfg(feature = "ai-workbench")]
    pub const fn api_config() -> Self {
        Self {
            max_file_bytes: 256 * MIB,
            max_entries: 512,
            max_entry_bytes: 64 * MIB,
            max_total_bytes: 256 * MIB,
            max_zip_uncompressed: 256 * MIB,
            max_zip_entries: 512,
            allow_dir_entries: true,
        }
    }

    /// 技能包 7z：与原 `skill_7z_limits` 一致。
    #[cfg(feature = "ai-workbench")]
    pub const fn skill_package() -> Self {
        Self {
            max_file_bytes: 128 * MIB,
            max_entries: 2048,
            max_entry_bytes: 8 * MIB,
            max_total_bytes: 64 * MIB,
            max_zip_uncompressed: 64 * MIB,
            max_zip_entries: 4096,
            allow_dir_entries: true,
        }
    }

    pub const fn with_max_file_bytes(mut self, max_file_bytes: u64) -> Self {
        self.max_file_bytes = max_file_bytes;
        self
    }

    #[cfg(test)]
    pub const fn with_max_entry_bytes(mut self, max_entry_bytes: u64) -> Self {
        self.max_entry_bytes = max_entry_bytes;
        self
    }

    #[cfg(test)]
    pub const fn with_max_total_bytes(mut self, max_total_bytes: u64) -> Self {
        self.max_total_bytes = max_total_bytes;
        self
    }
}

/// 读文件并卡 `max_bytes`：先句柄 metadata 快速拒绝，再 `take(max+1)` 按实际字节二次封顶。
/// 超限统一映射为 [`ImportFailure::TooLarge`]`。
pub(crate) fn read_limited(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, ImportFailure> {
    let file = std::fs::File::open(path)
        .map_err(|error| ImportFailure::Business(format!("打开{label}失败：{error}")))?;
    if let Ok(meta) = file.metadata()
        && meta.len() > max_bytes
    {
        return Err(ImportFailure::TooLarge(format!(
            "{label}超过 {} MiB 上限",
            max_bytes / MIB
        )));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| ImportFailure::Business(format!("读取{label}失败：{error}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(ImportFailure::TooLarge(format!(
            "{label}超过 {} MiB 上限",
            max_bytes / MIB
        )));
    }
    Ok(bytes)
}
