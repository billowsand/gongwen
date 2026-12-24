use anyhow::Result;
use std::path::Path;

pub(crate) mod common;
mod docx_research;
mod input;
mod parser;

/// 研究报告的 Typst 排版数据（公文助手的 Typst 引擎用）。
pub mod typst_research;

/// 生成研究报告 Word，正文先交宿主按自己的规则规范一遍（见
/// `docx_research::run_with_body_normalizer`）：宿主用它让 Word 与 PDF 的普通
/// 段落、列表出自同一套解析。
pub fn convert_research_docx_with_body_normalizer(
    input: &Path,
    output: &Path,
    normalize: impl FnOnce(&str) -> String,
) -> Result<()> {
    input::classify(input)?;
    docx_research::run_with_body_normalizer(input, output, normalize)
}
