//! 文件对话框请求参数（纯数据，不依赖 `GongwenApp` 或具体对话框后端）。
//!
//! 供非 UI 层（图片入库、文档导入等）构造请求参数；后台调度与 `rfd` 开窗仍在
//! `app::file_dialog`，通过 `FileDialogSpec` 的 `start` 扩展实现读取这些字段。

use std::path::PathBuf;

/// 对话框要做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileDialogKind {
    /// 挑一个文件。
    PickFile,
    /// 挑多个文件。
    PickFiles,
    /// 挑一个目录。
    PickFolder,
    /// 挑一个保存位置。
    SaveFile,
}

/// 一次文件对话框的请求参数。
#[derive(Debug, Clone)]
pub(crate) struct FileDialogSpec {
    pub(crate) kind: FileDialogKind,
    pub(crate) title: Option<String>,
    pub(crate) filters: Vec<(String, Vec<String>)>,
    pub(crate) file_name: Option<String>,
    pub(crate) directory: Option<PathBuf>,
}

impl FileDialogSpec {
    /// 挑一个文件。
    pub(crate) fn pick_file() -> Self {
        Self::of(FileDialogKind::PickFile)
    }

    /// 挑多个文件。
    pub(crate) fn pick_files() -> Self {
        Self::of(FileDialogKind::PickFiles)
    }

    /// 挑一个目录。
    pub(crate) fn pick_folder() -> Self {
        Self::of(FileDialogKind::PickFolder)
    }

    /// 挑一个保存位置。
    pub(crate) fn save_file() -> Self {
        Self::of(FileDialogKind::SaveFile)
    }

    fn of(kind: FileDialogKind) -> Self {
        Self {
            kind,
            title: None,
            filters: Vec::new(),
            file_name: None,
            directory: None,
        }
    }

    /// 对话框标题。
    #[cfg(feature = "ai-workbench")]
    pub(crate) fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// 加一个按扩展名过滤的分组。
    pub(crate) fn filter(mut self, name: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters.push((
            name.into(),
            extensions.iter().map(|ext| (*ext).to_string()).collect(),
        ));
        self
    }

    /// 默认文件名（保存时用）。
    pub(crate) fn file_name(mut self, name: impl Into<String>) -> Self {
        self.file_name = Some(name.into());
        self
    }

    /// 对话框打开时的起始目录。
    pub(crate) fn directory(mut self, path: impl Into<PathBuf>) -> Self {
        self.directory = Some(path.into());
        self
    }
}
