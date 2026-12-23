//! 统一导入纯逻辑层（不依赖 egui）：魔数嗅探、体积预算、容器解包与类型化错误分类。
//!
//! 设计见 `docs/unified-import-design.md`；会话与密码队列状态机在 `app/import_flow.rs`。

pub(crate) mod budget;
pub(crate) mod container;
pub(crate) mod detect;
pub(crate) mod error;

pub(crate) use budget::{InboundBudget, read_limited};
pub(crate) use container::{ImportEntry, decrypt_office, ensure_zip_entry_budget, read_7z};
#[cfg(test)]
pub(crate) use container::{decrypt_office_bytes, read_7z_entries};
pub(crate) use detect::{ContainerKind, is_office_agile_encrypted, probe_kind};
pub(crate) use error::ImportFailure;
