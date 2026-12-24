use anyhow::Result;
use std::path::Path;

pub(crate) mod common;
mod docx_research;
mod input;
pub(crate) mod parser;

/// 研究报告的 Typst 排版数据（公文助手的 Typst 引擎用）。
pub mod typst_research;

/// 生成研究报告 Word，正文先交宿主按自己的规则解析成块序列（见
/// `docx_research::run_with_block_builder`）：宿主用它让 Word 与 PDF 的普通
/// 段落、列表出自同一套解析。
pub fn convert_research_docx_with_blocks(
    input: &Path,
    output: &Path,
    build_blocks: impl FnOnce(&str) -> Vec<common::ast::Block>,
) -> Result<()> {
    input::classify(input)?;
    docx_research::run_with_block_builder(input, output, build_blocks)
}
