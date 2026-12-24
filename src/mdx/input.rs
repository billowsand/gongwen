use anyhow::{Context, Result};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use walkdir::WalkDir;

/// 校验输入路径并区分单文件/目录
pub fn classify(input: &Path) -> Result<InputKind> {
    if crate::memory_io::active() {
        anyhow::ensure!(crate::memory_io::is_file(input), "内存输入不存在");
        return Ok(InputKind::File);
    }
    if !input.exists() {
        anyhow::bail!("找不到输入路径 '{}'", input.display());
    }
    if input.is_dir() {
        return Ok(InputKind::Directory);
    }
    if input.is_file()
        && input
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("md"))
            .unwrap_or(false)
    {
        return Ok(InputKind::File);
    }
    anyhow::bail!("'{}' 必须是目录或 .md 文件", input.display());
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InputKind {
    File,
    Directory,
}

/// 把输入路径合并成单一字符串（目录则按文件名升序拼接所有 .md）
pub fn collect_raw(input: &Path) -> Result<String> {
    match classify(input)? {
        InputKind::File => read_markdown(input),
        InputKind::Directory => merge_dir(input),
    }
}

/// 读取单个 Markdown 文件，并移除 UTF-8 BOM。
///
/// 目录输入会把多个文件串接起来；若只在合并后的整段文本开头去 BOM，第二个及
/// 后续文件的 BOM 会残留在首行，导致 `## 标题` 实际变成 `\u{feff}## 标题`，
/// 从而被解析器误判为普通段落。因此必须在合并前逐文件处理。
fn read_markdown(path: &Path) -> Result<String> {
    let content = crate::memory_io::read_to_string(path)
        .with_context(|| format!("读取文件 {} 失败", path.display()))?;
    Ok(content
        .strip_prefix('\u{feff}')
        .unwrap_or(&content)
        .to_owned())
}

/// 删除整行只剩 `---` / `----` …… 的水平分隔线。
///
/// 表格分隔行（如 `|---|---|`）以 `|` 起始，正则不会命中；不影响表格解析。
pub(crate) fn strip_horizontal_rules(content: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^\s*-{3,}\s*$").expect("invalid hr regex"));
    content
        .lines()
        .filter(|line| !re.is_match(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn merge_dir(dir: &Path) -> Result<String> {
    let mut md_files: Vec<PathBuf> = WalkDir::new(dir)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type().is_file()
                && e.path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.eq_ignore_ascii_case("md"))
                    .unwrap_or(false)
        })
        .map(|e| e.path().to_path_buf())
        .collect();

    if md_files.is_empty() {
        anyhow::bail!("在目录 '{}' 中未找到任何 .md 文件", dir.display());
    }

    md_files.sort_by(|a, b| {
        let na = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let nb = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
        na.cmp(nb)
    });

    println!("找到 {} 个 markdown 文件:", md_files.len());
    for f in &md_files {
        println!(
            "  - {}",
            f.file_name().unwrap_or_default().to_string_lossy()
        );
    }

    let mut merged = String::new();
    for path in &md_files {
        let content = read_markdown(path)?;
        merged.push_str(&content);
        merged.push_str("\n\n");
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn collect_raw_preserves_opening_front_matter() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("paper.md");
        fs::write(&md, "---\nbibliography: refs.bib\n---\n正文\n").unwrap();

        let raw = collect_raw(&md).unwrap();

        assert!(raw.starts_with("---\nbibliography: refs.bib\n---"));
    }

    #[test]
    fn collect_raw_strips_bom_from_every_directory_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("01.md"), "\u{feff}## 第一章 标题\n").unwrap();
        fs::write(dir.path().join("02.md"), "\u{feff}## 第二章 标题\n").unwrap();

        let raw = collect_raw(dir.path()).unwrap();
        let headings: Vec<(u8, String)> = crate::mdx::parser::parse(&raw)
            .into_iter()
            .filter_map(|block| match block {
                crate::mdx::common::ast::Block::Heading { level, text, .. } => Some((level, text)),
                _ => None,
            })
            .collect();

        assert!(!raw.contains('\u{feff}'));
        assert_eq!(
            headings,
            vec![(2, "标题".to_string()), (2, "标题".to_string())]
        );
    }
}
