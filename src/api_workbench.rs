//! 数据接口工作台：接口定义、OpenAPI 编译写回、导入与 AI 用例。
//!
//! 本模块服务界面「数据接口」页与 Pi 只读接口工具（`api_search` / `api_call` /
//! `api_read`），不依赖旧 `agent` 编排层；旧 agent 的 `http.call` 也单向引用这里。
//! 从 `src/agent/` 迁出后，Pi 与共享产品代码不再通过退役智能体目录取接口能力。

pub(crate) mod api;
pub(crate) mod api_import;
pub(crate) mod apidef;
pub(crate) mod argcheck;
