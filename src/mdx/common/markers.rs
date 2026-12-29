//! 区段切换标记的识别：HTML 注释 `<!-- [摘要] -->` 等。
//!
//! docx_research / tex_official / tex_research 等 emitter 用标记切换模式；
//! 公文导出直接忽略标记块（公文不使用区段分段）。

use super::ast::{LineAlign, MarkerKind};

/// 把一行尝试解析成 [`MarkerKind`]。
///
/// 接受形式（容忍前后空白、`[]` 内的中英括号变体；也兼容 pandoc
/// Lua filter 原先接受的无方括号英文/中文标记）：
/// - `<!-- [摘要] -->`
/// - `<!--[附录]-->`
/// - `<!-- [版本变更记录] -->`
/// - `<!-- [正文] -->`
/// - `<!-- [参考文献] -->`
/// - `<!-- [部分] -->`
/// - `<!-- abstract -->`
pub fn detect(line: &str) -> Option<MarkerKind> {
    let inner = comment_label(line)?;
    match inner.to_ascii_lowercase().as_str() {
        "摘要" | "abstract" => Some(MarkerKind::Abstract),
        "附录" | "appendix" => Some(MarkerKind::Appendix),
        "附件" | "attachment" | "attachments" => Some(MarkerKind::Attachment),
        "版本变更记录" | "changelog" => Some(MarkerKind::Changelog),
        "正文" => Some(MarkerKind::Body),
        "参考文献" | "reference" | "references" => Some(MarkerKind::Reference),
        "部分" | "part" => Some(MarkerKind::Part),
        _ => None,
    }
}

/// 序号表标记 `<!-- [序号表] -->`（含「序号表格」与英文变体），只对紧随其后的
/// 第一张表格生效，中间只许隔空行。与公文助手 `parse_numbered_table_marker` 同一套写法。
pub fn is_numbered_table(line: &str) -> bool {
    comment_label(line).is_some_and(|inner| {
        matches!(
            inner.to_ascii_lowercase().as_str(),
            "序号表" | "序号表格" | "numbered-table" | "numbered_table" | "numberedtable"
        )
    })
}

/// 文献列表标记 `<!-- [文献列表] -->`（含「参考文献列表」与英文变体），只对紧
/// 随其后的第一组列表生效，中间只许隔空行。
pub fn is_reference_list(line: &str) -> bool {
    comment_label(line).is_some_and(|inner| {
        matches!(
            inner.to_ascii_lowercase().as_str(),
            "文献列表" | "参考文献列表" | "reference-list" | "reference_list" | "referencelist"
        )
    })
}

/// 目录标记 `<!-- [目录] -->`（含英文变体）：研究报告只在出现这个标记时才排目录，
/// 目录排在标记所在的位置，单独一套大写罗马页码（I、II、III）。
pub fn is_toc(line: &str) -> bool {
    comment_label(line).is_some_and(|inner| {
        matches!(
            inner.to_ascii_lowercase().as_str(),
            "目录" | "toc" | "contents" | "tableofcontents"
        )
    })
}

/// 不编号标记 `<!-- [不编号] -->`（含英文变体）：紧随其后的标题连同它的整棵
/// 子树都不编号，遇到同级或更高一级的标题恢复编号。与公文助手
/// `parse_unnumbered_marker` 同一套写法。
pub fn is_unnumbered(line: &str) -> bool {
    comment_label(line).is_some_and(|inner| {
        matches!(
            inner.to_ascii_lowercase().as_str(),
            "不编号" | "unnumbered" | "nonumber" | "no-number" | "no_number"
        )
    })
}

/// 不编号子树状态机：标记交给紧随其后的标题并以它为根，更深的标题都在子树里，
/// 遇到同级或更高一级的标题（或区段标记）子树结束。
#[derive(Default, Clone, Copy, Debug)]
pub struct UnnumberedState {
    pending: bool,
    root: Option<u8>,
}

impl UnnumberedState {
    pub fn mark(&mut self) {
        self.pending = true;
    }

    pub fn clear_pending(&mut self) {
        self.pending = false;
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn take_pending(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }

    pub fn reset_root(&mut self) {
        self.root = None;
    }

    /// 这个标题是否落在不编号子树里；读到时消费待绑定的标记。
    pub fn covers(&mut self, level: u8) -> bool {
        if std::mem::take(&mut self.pending) {
            self.root = Some(level);
            true
        } else if self.root.is_some_and(|root| level > root) {
            true
        } else {
            self.root = None;
            false
        }
    }
}

/// 居中 / 居右标记 `<!-- [居中] -->`、`<!-- [居右] -->`（含「右对齐」与英文变体）：
/// 其下方直到空行的各行整行居中或靠右。与公文助手 `parse_align_marker` 同一套写法。
pub fn align(line: &str) -> Option<LineAlign> {
    let inner = comment_label(line)?;
    match inner.to_ascii_lowercase().as_str() {
        "居中" | "center" => Some(LineAlign::Center),
        "居右" | "右对齐" | "right" => Some(LineAlign::Right),
        _ => None,
    }
}

/// 独占一行的 HTML 注释里写的标签：去掉 `<!-- -->` 和两侧的 `[]`/`【】`。
fn comment_label(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if !trimmed.starts_with("<!--") || !trimmed.ends_with("-->") {
        return None;
    }
    let inner = trimmed[4..trimmed.len() - 3].trim();
    // 去掉两侧 `[]` 或 `【】`
    let inner = inner
        .strip_prefix('[')
        .or_else(|| inner.strip_prefix('【'))
        .unwrap_or(inner);
    let inner = inner
        .strip_suffix(']')
        .or_else(|| inner.strip_suffix('】'))
        .unwrap_or(inner)
        .trim();
    Some(inner)
}
