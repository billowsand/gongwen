//! 平台内核：通用数据与纯算法。
//!
//! 文号方案与代字（`doc`）、统一开库与模块级 schema 版本（`db`）、校验项
//! （`check`）、检索命中与分词（`search`）。调用方
//! 按子模块路径引用，不在此处集中重导出，也不用模块级 `allow` 掩盖死代码。
//!
//! 约定：本模块不依赖 UI，也不依赖 `ai-workbench` 特性；后台线程、非 AI 版都能用。

pub(crate) mod check;
pub(crate) mod db;
pub(crate) mod doc;
pub(crate) mod search;

#[cfg(test)]
mod tests {
    #[test]
    fn platform_stays_allow_free_and_dialog_spec_has_no_app_dependency() {
        // 用 concat! 拆开探针字面量，避免测试源码里的字符串被 include_str! 自指匹配。
        let allow_dead = concat!("allow(", "dead_code)");
        let allow_unused_imports = concat!("allow(unused_", "imports)");
        let allow_unused = concat!("allow(", "unused)");

        let main_src = include_str!("../main.rs");
        let main_guard = format!("#[{allow_dead}]\nmod platform;");
        assert!(
            !main_src.contains(&main_guard),
            "mod platform 声明上方不得加 dead_code 豁免属性"
        );
        for (name, src) in [
            ("mod.rs", include_str!("mod.rs")),
            ("check.rs", include_str!("check.rs")),
            ("db.rs", include_str!("db.rs")),
            ("doc.rs", include_str!("doc.rs")),
            ("search.rs", include_str!("search.rs")),
        ] {
            assert!(
                !src.contains(allow_dead)
                    && !src.contains(allow_unused_imports)
                    && !src.contains(allow_unused),
                "platform/{name} 不应再加 dead_code 或 unused 豁免属性"
            );
        }
        assert!(
            !include_str!("../images.rs").contains("use crate::app::"),
            "images 资源层不得反向依赖 app 层"
        );
        assert!(
            !include_str!("../doc_import.rs").contains("use crate::app::file_dialog"),
            "doc_import 应从 file_dialog_spec 取对话框参数，不依赖 app::file_dialog"
        );
    }
}
