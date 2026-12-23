//! 统一导出管线：纯逻辑层（不依赖 egui）。
//!
//! 设计见 `docs/unified-export-design.md`。第 1 期先落地加密原语底座：
//! - `archive7z`：统一的 7z AES-256（2^19 KDF、内容 + 文件名加密）参数与写入函数；
//! - `seal`：按扩展名能力分发的纯内存封装（由 `Protection::encode` 调用，
//!   后续第 2/3 期接入显式 `SealPlan` 与权限引擎）。

pub(crate) mod archive7z;
pub(crate) mod seal;
