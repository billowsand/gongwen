//! Markdown 文档规则与共享文档原语：引用块、表格（含合并单元格）与插图尺寸。
//!
//! 原先这些规则住在独立的研究报告转换模块里；内化后由公文预览、导出与研究报告
//! 共用同一份实现，避免两边各认一套写法。

pub(crate) mod figure_size;
pub(crate) mod quote;
pub(crate) mod table;

/// 叙述式文献引用 `@key` 的 `@` 前一个字符的要求：预览、审校、导出共用同一条规则。
pub(crate) fn text_citation_is_live(text: &str, at: usize) -> bool {
    crate::mdx::common::inline::text_citation_is_live(text, at)
}

/// 一段行内 Markdown 的可见文字（强调/加粗/代码定界符剥掉，链接只留文字，公式拼回
/// `$…$` 源码，花脸稿哨兵原样保留）。标题类固定字面在预览与导出之间共用。
pub(crate) fn visible_inline_text(text: &str) -> String {
    crate::mdx::common::inline::flatten(&crate::mdx::common::inline::parse(text))
}
