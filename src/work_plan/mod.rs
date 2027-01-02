//! 工作计划：路线图与周工作台账的数据模型、SQLite 存储与 Excel 读写。
//!
//! 两份样表（`examples/工作计划_路线图_测试样例.xlsx`、`examples/工作计划_周报表_测试样例.xlsx`）是导出时的
//! 版式，不是存储结构。路线图按「类别 → 重点任务 → 节点」三层存，周工作台账按
//! 「组别 → 任务 → 每周条目」存；报表由这里的导出函数按样表版式生成。设计见
//! `docs/work-plan-design.md`。

mod merge;
mod model;
mod store;
pub mod week;
pub mod xlsx;

pub use merge::*;
pub use model::*;
pub use store::{DocKind, DocSummary, PlanDoc, Store};
pub use week::DateGranularity;
pub use xlsx::{ImportPreview, ImportedDoc, RoadmapFilter, WeeklyExportOptions, WeeklyFilter};
