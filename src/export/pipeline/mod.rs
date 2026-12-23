//! 统一导出管线：纯逻辑层（不依赖 egui）。
//!
//! 设计见 `docs/unified-export-design.md`：
//! - `archive7z`：统一的 7z AES-256（2^19 KDF、内容 + 文件名加密）参数与写入函数；
//! - `seal`：保护封装原语与不可伪造的 `SealedBatch` 批次；
//! - `policy`：敏感性、风险位标志、权限矩阵与明文许可令牌；
//! - `sink` / `inbound`：本地原子写出与导入侧容器识别。

pub(crate) mod archive7z;
pub(crate) mod credential;
pub(crate) mod inbound;
pub(crate) mod policy;
pub(crate) mod seal;
pub(crate) mod sink;
