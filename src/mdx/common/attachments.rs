//! 研究报告公文格式的附件：与普通公文同一套标识、说明与名称提取。
//!
//! 只有 `<!-- [附件] -->`（含 `attachment` / `attachments`）走这里；
//! `<!-- [附录] -->` 仍是研究报告附录。

use super::ast::{Block, MarkerKind};

/// 附件页标识：只有一份写「附件」，多份按顺序写「附件1」「附件2」……
pub(crate) fn label(index: usize, total: usize) -> String {
    if total <= 1 {
        "附件".to_string()
    } else {
        format!("附件{index}")
    }
}

/// 正文末尾的附件说明各行，与普通公文同口径：
/// 单个「附件：名称」；多个从「附件1：名称」起，续行用两个全角空格占位对齐。
pub(crate) fn summary_lines(names: &[String]) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            if names.len() == 1 {
                format!("附件：{name}")
            } else if index == 0 {
                format!("附件1：{name}")
            } else {
                format!("\u{3000}\u{3000}{}：{name}", index + 1)
            }
        })
        .collect()
}

/// 按 `<!-- [附件] -->` 标记收集各附件的正式标题（标记后的首个 `#` 标题）。
/// 没有正式标题的附件不进入说明清单，与普通公文的 `attachment_names` 一致。
pub(crate) fn names(blocks: &[Block]) -> Vec<String> {
    let mut names = Vec::new();
    let mut pending = false;
    for block in blocks {
        match block {
            Block::Marker(MarkerKind::Attachment) => pending = true,
            Block::Marker(_) => pending = false,
            Block::Heading { level: 1, text, .. } if pending => {
                names.push(crate::mdx::common::inline::flatten(
                    &crate::mdx::common::inline::parse(text),
                ));
                pending = false;
            }
            _ => {}
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_summary_lines_match_gongwen_attachments() {
        assert_eq!(label(1, 1), "附件");
        assert_eq!(label(1, 2), "附件1");
        assert_eq!(label(2, 2), "附件2");
        assert_eq!(
            summary_lines(&["表一".into()]),
            vec!["附件：表一".to_string()]
        );
        assert_eq!(
            summary_lines(&["表一".into(), "表二".into()]),
            vec![
                "附件1：表一".to_string(),
                "\u{3000}\u{3000}2：表二".to_string()
            ]
        );
    }
}
