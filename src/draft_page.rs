//! 起草页：一篇打开的稿件对应一个 [`DraftSession`]，页面本身是借用一组
//! 应用级资源的 [`DraftPage`]。多篇稿件同时打开时，会话之间互不干扰，
//! 只有配置、稿件库和后台任务通道是共享的。
//!
//! 各功能域已拆分到 `draft_page/` 子模块（表单、Ribbon、编辑器、Markdown、
//! 表格、查找替换、版本、页面外壳、后台任务），这里保留 `DraftSession` /
//! `DraftPage` 结构体、`ExportLinks` 与共享类型/常量的再导出。

use crate::app::{DraftAction, VersionSwitchPrompt, WorkerResult};
use crate::export;
use crate::highlight::MarkdownHighlighter;
use crate::manuscript::ManuscriptStore;
use crate::manuscript::ledger::IssueEntry;
#[cfg(feature = "ai-workbench")]
use crate::models::GeneratedDraft;
use crate::models::{
    AppConfig, DraftInput, ExportSelection, ManuscriptStatus, ResearchMetadata, ReviewNote,
    TemplateKind, TemplateProfile,
};
use crate::platform::doc::NumberingScheme;
use crate::theme;
use eframe::egui;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

mod bib_marks;
mod candidate_panel;
mod candidates;
mod caret;
mod citation_marks;
mod diff_editor;
mod diff_gaps;
pub(crate) mod diff_hunks;
#[cfg(feature = "ai-workbench")]
pub(crate) use editor::paint_editor_line_numbers;
#[cfg(test)]
pub(crate) use markdown::toggle_bullet;
pub(crate) mod editor;
mod editor_keys;
mod find;
mod form;
mod format_clean;
mod heading_focus;
mod image_dialog;
mod image_hover;
mod list_keys;
mod list_period;
mod markdown;
mod mermaid_templates;
pub(crate) use mermaid_templates::DIAGRAM_TEMPLATES;
mod navigator;
mod page;
mod paste;
mod phone_record;
mod references;
mod revise;
mod ribbon;
mod selection;
mod selection_toolbar;
mod source_nav;
mod statistics;
mod table;
mod tasks;
mod timeline;
mod version_diff;
pub(crate) use version_diff::DraftDiffPayload;
mod versions;
#[cfg(feature = "ai-workbench")]
pub(crate) mod writing;

#[allow(unused_imports)]
pub(crate) use diff_editor::{replace_with_undo, replace_with_undo_for_key};
pub(crate) use editor::{PreviewAnchor, editor_id};
pub(crate) use find::{
    DraftDiffState, FileAction, LoadedVersion, MarkdownFindState, blank_line_padding,
    jump_to_source, select_source_range,
};
pub(crate) use form::FormSectionState;
pub(crate) use markdown::{
    continue_ordered_list, display_width, editor_cursor, editor_selection, is_table_separator_line,
    is_table_source_line, line_at_byte, line_ranges, markdown_heading_level, split_row,
    tidy_blank_lines,
};
// test-only names: only compiled in test builds
#[cfg(test)]
pub(crate) use markdown::table_column_count;
pub(crate) use navigator::PreviewScroll;
pub(crate) use source_nav::{SourceMinimap, SourceOutline};
pub(crate) use table::{TableOp, table_grid_picker};
#[cfg(feature = "ai-workbench")]
pub(crate) use tasks::review_notes;
#[cfg(feature = "ai-workbench")]
pub(crate) use tasks::reviewed_draft;
pub(crate) use timeline::VersionTimelineState;
// test-only names: only compiled in test builds (kept for the root test modules)
#[cfg(test)]
pub(crate) use find::{expanded_replacement, markdown_matches, markdown_matches_mode};
#[cfg(test)]
pub(crate) use form::{
    FormSection, check_form, document_number_row, field_error, layout_thumbnail,
    required_row_label, section_header_ui,
};
#[cfg(test)]
pub(crate) use markdown::{map_lines, set_heading, toggle_bold, toggle_emphasis};
#[cfg(test)]
pub(crate) use table::{
    NUMBERED_TABLE_MARKER, blank_table, numbered_table_at, numbered_table_skeleton, render_table,
    table_at,
};

/// 功能区「输出」分区里的成品入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExportKind {
    Pdf,
    Word,
    Wps,
    Ofd,
    Typst,
}

impl ExportKind {
    pub(crate) const ALL: [Self; 5] = [Self::Pdf, Self::Word, Self::Wps, Self::Ofd, Self::Typst];

    /// 悬停说明里用的格式名。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Word => "Word",
            Self::Wps => "WPS",
            Self::Ofd => "OFD",
            Self::Typst => "Typst 包",
        }
    }

    fn icon(self) -> theme::Icon {
        match self {
            Self::Pdf => theme::Icon::FileTypePdf,
            Self::Word => theme::Icon::FileTypeDoc,
            Self::Wps => theme::Icon::FileTypeWps,
            Self::Ofd => theme::Icon::FileTypeOfd,
            Self::Typst => theme::Icon::Package,
        }
    }

    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Word => "docx",
            Self::Wps => "wps",
            Self::Ofd => "ofd",
            Self::Typst => "zip",
        }
    }

    /// 只出这一种格式；导出始终覆盖同名文件，保留旧参数用于配置兼容。
    ///
    /// 签收记录单随 PDF / Word 一起出：单格式快捷导出继承设置里的勾选，Typst 包
    /// 不含签收单（包里只有公文模板与数据），所以不继承。
    pub(crate) fn selection(self, overwrite: bool, receipt: bool) -> ExportSelection {
        ExportSelection {
            print_trace: Default::default(),
            markdown: false,
            docx: self == Self::Word,
            wps: self == Self::Wps,
            pdf: self == Self::Pdf,
            ofd: self == Self::Ofd,
            typst: self == Self::Typst,
            receipt: receipt && matches!(self, Self::Pdf | Self::Word),
            referenced_vocabulary: false,
            overwrite,
        }
    }

    /// 文件是不是这种成品。zip 只认 Typst 包，源码包与两种随行单据
    /// （签收记录单、传发任务单）都不能混进来。
    fn matches_file(self, path: &Path) -> bool {
        let name = path.file_name().and_then(|name| name.to_str());
        if name.is_some_and(crate::export::is_supporting_form_file_name) {
            return false;
        }
        let extension_matches = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case(self.extension())
                    || (self == Self::Typst && ext.eq_ignore_ascii_case("7z"))
                    || (self == Self::Ofd
                        && ext.eq_ignore_ascii_case("7z")
                        && name.is_some_and(|name| name.ends_with(".ofd.7z")))
            });
        extension_matches
            && (self != Self::Typst
                || name.is_some_and(|name| {
                    name.ends_with("-Typst包.zip") || name.ends_with("-Typst包.7z")
                }))
    }

    /// 一次导出产出的文件里这种成品的那一份。
    pub(crate) fn find_in(self, files: &[PathBuf]) -> Option<&PathBuf> {
        files.iter().find(|file| self.matches_file(file))
    }
}

/// 当前稿件固定导出目录里的最近成品。按目录名筛选，按文件修改时间取最新；
/// 缓存按目录、稿件和节流时间刷新，导出完成时由外壳作废。
#[derive(Default)]
pub(crate) struct ExportLinks {
    dir: String,
    /// 当前文稿的导出主干前缀（`document_stem_prefix`）；换文稿后缓存自动作废。
    stem: Option<String>,
    scanned_at: Option<Instant>,
    pdf: Option<PathBuf>,
    docx: Option<PathBuf>,
    wps: Option<PathBuf>,
    ofd: Option<PathBuf>,
    typst: Option<PathBuf>,
}

impl ExportLinks {
    const TTL: Duration = Duration::from_secs(3);
    /// 导出目录会随时间攒下很多子目录，只翻最近的这些，免得功能区拖慢整帧。
    const MAX_DIRS: usize = 24;

    pub(crate) fn invalidate(&mut self) {
        self.scanned_at = None;
    }

    pub(crate) fn path(&self, kind: ExportKind) -> Option<&Path> {
        match kind {
            ExportKind::Pdf => self.pdf.as_deref(),
            ExportKind::Word => self.docx.as_deref(),
            ExportKind::Wps => self.wps.as_deref(),
            ExportKind::Ofd => self.ofd.as_deref(),
            ExportKind::Typst => self.typst.as_deref(),
        }
    }

    /// 目录条目是否属于当前绑定的文稿：未绑定时全部认；绑定时按导出主干前缀
    /// 匹配——`stem` 本身、`stem-版本名称`（或“待提交”，重复导出可追加编号），
    /// 或摊在根目录的 `stem.<ext>` 成品。用 `-`/`.` 作分界而不是裸前缀，
    /// 避免“关于X”误匹配“关于X的补充”这类邻居。
    fn matches(&self, file_name: &std::ffi::OsStr) -> bool {
        let Some(stem) = self.stem.as_deref() else {
            return true;
        };
        let Some(name) = file_name.to_str() else {
            return false;
        };
        name == stem
            || name
                .strip_prefix(stem)
                .is_some_and(|suffix| suffix.starts_with('-') || suffix.starts_with('.'))
    }

    fn refresh(&mut self, dir: &str, stem: Option<&str>) {
        let fresh = self.dir == dir
            && self.stem.as_deref() == stem
            && self.scanned_at.is_some_and(|at| at.elapsed() < Self::TTL);
        if fresh {
            return;
        }
        self.dir = dir.to_owned();
        self.stem = stem.map(str::to_owned);
        self.scanned_at = Some(Instant::now());
        // 每种成品都要清：漏掉哪一格，右键「复制 / 定位」就会指向上一次
        // 扫描或别的稿件的文件。
        self.pdf = None;
        self.docx = None;
        self.wps = None;
        self.ofd = None;
        self.typst = None;

        let root = Path::new(dir.trim());
        if dir.trim().is_empty() || !root.is_dir() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        let mut dirs: Vec<(std::time::SystemTime, String, PathBuf)> = Vec::new();
        let mut loose: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                if self.matches(&entry.file_name()) {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let path = entry.path();
                    // 同一个版本覆盖导出时，目录自身的修改时间可能不变，必须也看成品。
                    // 标题截短后，文件名可能不同于目录名，按实际产物扫描。
                    let modified = std::fs::read_dir(&path)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|file| {
                            let file_path = file.path();
                            let file_name = file.file_name();
                            let file_name = file_name.to_string_lossy();
                            let is_product = ExportKind::ALL
                                .into_iter()
                                .any(|kind| kind.matches_file(&file_path))
                                || file_name.ends_with("-源码包.zip");
                            if !is_product {
                                return None;
                            }
                            let metadata = file.metadata().ok()?;
                            metadata
                                .is_file()
                                .then(|| metadata.modified().ok())
                                .flatten()
                        })
                        .chain(meta.modified().ok())
                        .max()
                        .unwrap_or(std::time::UNIX_EPOCH);
                    dirs.push((modified, name, path));
                }
            } else if self.matches(&entry.file_name()) {
                loose.push(entry.path());
            }
        }
        // 修改时间相同时按名称排序，使结果稳定；新旧命名的目录都可识别。
        dirs.sort_by(|(a_modified, a_name, _), (b_modified, b_name, _)| {
            b_modified.cmp(a_modified).then_with(|| b_name.cmp(a_name))
        });
        for (_, _, dir) in dirs.iter().take(Self::MAX_DIRS) {
            if self.complete() {
                return;
            }
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            // 同一目录里可能并存截短规则改动前后的两份同类成品（覆盖导出时旧名不会被盖掉），
            // 目录内也按修改时间从新到旧取。
            let mut files = entries
                .flatten()
                .map(|entry| {
                    let modified = entry
                        .metadata()
                        .and_then(|meta| meta.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    (modified, entry.path())
                })
                .collect::<Vec<_>>();
            files.sort_by(|(a, _), (b, _)| b.cmp(a));
            for (_, path) in files {
                self.take(&path);
            }
        }
        // 兜底：有人把成品直接摊在输出目录根下时也认，但排在子目录之后。
        for path in loose {
            self.take(&path);
        }
    }

    fn complete(&self) -> bool {
        self.pdf.is_some()
            && self.docx.is_some()
            && self.wps.is_some()
            && self.ofd.is_some()
            && self.typst.is_some()
    }

    /// 先到先得：调用顺序已经保证是从新到旧。
    fn take(&mut self, path: &Path) {
        if !path.is_file() {
            return;
        }
        let Some(kind) = ExportKind::ALL.into_iter().find(|k| k.matches_file(path)) else {
            return;
        };
        let slot = match kind {
            ExportKind::Pdf => &mut self.pdf,
            ExportKind::Word => &mut self.docx,
            ExportKind::Wps => &mut self.wps,
            ExportKind::Ofd => &mut self.ofd,
            ExportKind::Typst => &mut self.typst,
        };
        if slot.is_none() {
            *slot = Some(path.to_path_buf());
        }
    }
}

/// 功能区控件统一高度：按钮、下拉框、状态标签共用一个交互高度，
/// 免得较高的控件把整行基线撑歪。
pub(crate) const TOOLBAR_CONTROL_HEIGHT: f32 = 28.0;

/// 功能区分组之间的竖线。自绘 1.5px 的 `border_strong` 竖线并留更宽间距，
/// 比 egui 默认的浅色细线分隔感强得多——功能区二十来个按钮靠它分组，
/// 太细了扫一眼看不出边界。
pub(crate) fn toolbar_separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(12.0, TOOLBAR_CONTROL_HEIGHT),
        egui::Sense::hover(),
    );
    ui.painter().vline(
        rect.center().x,
        rect.top() + 6.0..=rect.bottom() - 6.0,
        egui::Stroke::new(1.5, theme::border_strong()),
    );
}

/// 打开的稿件在本次运行中的唯一标识。稿件库 id 不够用：尚未入库的新稿没有
/// id，后台任务回投时也需要区分“同一篇稿件的前后两次任务”。
pub(crate) type DocKey = u64;

/// AI 返回但尚未落入正文的修改提案。接受前复用版本对照视图，并对关键事实变化
/// 另设确认门槛。
#[cfg(feature = "ai-workbench")]
pub(crate) struct AiProposal {
    pub(crate) before: String,
    pub(crate) result: GeneratedDraft,
    pub(crate) label: String,
    pub(crate) fact_changes: Vec<crate::ai_guard::FactChange>,
    pub(crate) fact_changes_confirmed: bool,
    /// 勾选「我已逐项核对」时核对的那份事实清单。排除 / 恢复变更块会让清单变化，
    /// 变了就把勾选作废，按新清单重新确认（审阅窗帧首比对）。
    pub(crate) confirmed_facts: Vec<crate::ai_guard::FactChange>,
    /// 用户在审阅窗里排除的变更块（按 `diff_hunks::hunks` 的序号）。提案正文变了
    /// （答完核实题、撤回概括等会在已完成的提案上继续修订）就清空，按新的块重新挑——
    /// `install_ai_proposal` 每次装提案都新建 `AiProposal`，天然满足这一点。
    pub(crate) excluded: BTreeSet<usize>,
    pub(crate) view: crate::diff_view::DiffViewState,
    pub(crate) open: bool,
    /// 侧栏里点了缺口所在句：下一帧在审阅窗里把这句所在的改动滚进视野。
    pub(crate) locate: Option<String>,
    /// 对照 diff / 变更块 / 排除合并与事实清单缓存：提案未变时审阅窗与侧栏对照共用，免每帧重算。
    pub(crate) diff_cache: Option<AiProposalDiffCache>,
}

#[cfg(feature = "ai-workbench")]
pub(crate) struct AiProposalDiffCache {
    before: String,
    result_md: String,
    pub(crate) report: crate::diff::ManuscriptDiff,
    pub(crate) hunks: Vec<diff_hunks::Hunk>,
    excluded: BTreeSet<usize>,
    pub(crate) merged: String,
    vocab_key: u64,
    pub(crate) facts: Vec<crate::ai_guard::FactChange>,
}

#[cfg(feature = "ai-workbench")]
impl AiProposal {
    /// 确保对照缓存与当前提案正文、排除集及词库一致；内容未变时不重算 diff 或事实表。
    pub(crate) fn ensure_compare_cache(
        &mut self,
        draft: &crate::models::DraftInput,
        vocabulary: &[crate::models::VocabularyEntry],
    ) {
        let report_dirty = self.diff_cache.as_ref().is_none_or(|cache| {
            cache.before != self.before || cache.result_md != self.result.markdown
        });
        if report_dirty {
            let old = crate::diff::ContentSnapshot::new(
                draft.clone(),
                self.before.clone(),
                String::new(),
            );
            let new = crate::diff::ContentSnapshot::new(
                draft.clone(),
                self.result.markdown.clone(),
                String::new(),
            );
            let report = crate::diff::manuscript_diff(&old, &new);
            let hunks = diff_hunks::hunks(&report.body, &self.result.markdown);
            self.diff_cache = Some(AiProposalDiffCache {
                before: self.before.clone(),
                result_md: self.result.markdown.clone(),
                report,
                hunks,
                excluded: self.excluded.clone(),
                merged: String::new(),
                vocab_key: u64::MAX,
                facts: Vec::new(),
            });
        }
        let vocab_key = if self.excluded.is_empty() {
            0
        } else {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            for entry in vocabulary {
                (&entry.id, &entry.canonical, &entry.identity).hash(&mut hasher);
            }
            hasher.finish()
        };
        let cache = self.diff_cache.as_mut().expect("刚填充或原本已存在");
        if report_dirty || cache.excluded != self.excluded || cache.vocab_key != vocab_key {
            let merged = diff_hunks::merge_excluding(
                &self.before,
                &self.result.markdown,
                &cache.hunks,
                &self.excluded,
            );
            cache.facts = if self.excluded.is_empty() {
                self.fact_changes.clone()
            } else {
                crate::ai_guard::compare_key_facts(&self.before, &merged, vocabulary)
            };
            cache.merged = merged;
            cache.excluded = self.excluded.clone();
            cache.vocab_key = vocab_key;
        }
    }
}

/// 文号行取号卡的数据。只缓存当前池，单位/年度/方案一变就重新查。
#[derive(Default, Clone)]
pub(crate) struct IssueHint {
    /// 当前池的签名（单位写法 + 方案 + 年度）；对不上说明缓存过期。
    pub(crate) signature: String,
    pub(crate) pool_label: String,
    pub(crate) entries: Vec<IssueEntry>,
    pub(crate) error: Option<String>,
}

/// 起草页请应用层查一次台账池；查询在 `form_ui` 之后执行，避免界面线程每帧开库。
pub(crate) struct IssueHintRequest {
    pub(crate) signature: String,
    pub(crate) unit_keys: Vec<String>,
    pub(crate) pool_label: String,
    pub(crate) scheme: NumberingScheme,
    pub(crate) year: String,
}

/// 一篇打开的稿件：内容、审校结果与这篇稿子自己的视图状态。
/// 一次大批量改写（清洗、全部替换）后的限时「撤销本次」入口。
///
/// 正文又被人手改过（不再等于 after_markdown）时自动失效，绝不覆盖用户的新修改。
pub(crate) struct BatchEditUndo {
    pub(crate) label: String,
    pub(crate) before_markdown: String,
    pub(crate) after_markdown: String,
    pub(crate) caret_before: usize,
    pub(crate) created_at: f64,
}

impl BatchEditUndo {
    pub(crate) const TTL_SECS: f64 = 60.0;

    pub(crate) fn valid_for(&self, markdown: &str, now: f64) -> bool {
        markdown == self.after_markdown && now - self.created_at <= Self::TTL_SECS
    }

    pub(crate) fn remaining(&self, now: f64) -> f64 {
        (Self::TTL_SECS - (now - self.created_at)).max(0.0)
    }
}

/// 文种切换前的要素快照：只在切换后文种与要素未再被改动时允许一键撤销。
pub(crate) struct KindSwitchUndo {
    pub(crate) previous_kind: TemplateKind,
    pub(crate) previous_profile: TemplateProfile,
    pub(crate) previous_manual_fields: std::collections::BTreeSet<String>,
    pub(crate) previous_research_security: String,
    pub(crate) previous_research_security_years: String,
    pub(crate) switched_kind: TemplateKind,
    pub(crate) switched_profile: TemplateProfile,
    pub(crate) switched_manual_fields: std::collections::BTreeSet<String>,
    pub(crate) switched_research_security: String,
    pub(crate) switched_research_security_years: String,
}

impl KindSwitchUndo {
    /// 文种、版式要素、手工字段标记与研究报告封面密级/保密期限均未再改动时才可一键撤销，
    /// 与按钮文案「切换后未再改要素时可恢复」严格一致。
    pub(crate) fn valid_for(&self, doc: &DraftSession) -> bool {
        doc.draft.kind == self.switched_kind
            && doc.draft.profile == self.switched_profile
            && doc.manual_fields == self.switched_manual_fields
            && doc.draft.research.security == self.switched_research_security
            && doc.draft.research.security_years == self.switched_research_security_years
    }
}

/// 后台导入发起时记录的插入锚点：字节位置 + 两侧一小段原文指纹。
///
/// 转换文档可能要几秒，期间用户仍可在正文里打字、粘贴或删除；完成时若只拿旧的
/// 字节偏移直接插进新正文，位置可能落到别的词句中间甚至表格结构里。`resolve`
/// 用原来光标两侧的上下文在当前正文里重新定位；上下文已变动或出现歧义时不猜，
/// 返回 None 由调用方保守地追加到文末。
#[derive(Clone, Debug, Default)]
pub(crate) struct InsertionAnchor {
    pub(crate) byte: usize,
    pub(crate) before: String,
    pub(crate) after: String,
}

impl InsertionAnchor {
    const CONTEXT_CHARS: usize = 24;

    pub(crate) fn capture(text: &str, byte: usize) -> Self {
        let mut pos = byte.min(text.len());
        while pos > 0 && !text.is_char_boundary(pos) {
            pos -= 1;
        }
        let before_start = text[..pos]
            .char_indices()
            .rev()
            .nth(Self::CONTEXT_CHARS - 1)
            .map_or(0, |(index, _)| index);
        let after_end = text[pos..]
            .char_indices()
            .nth(Self::CONTEXT_CHARS)
            .map_or(text.len(), |(offset, _)| pos + offset);
        Self {
            byte: pos,
            before: text[before_start..pos].to_string(),
            after: text[pos..after_end].to_string(),
        }
    }

    /// 当前正文里的锚点。上下文唯一出现则返回其中间位置；没出现（被改掉/删掉）
    /// 或出现多次无法判断哪一处是原来那个光标时返回 None。
    pub(crate) fn resolve(&self, current: &str) -> Option<usize> {
        if self.before.is_empty() && self.after.is_empty() {
            return Some(0);
        }
        let needle = format!("{}{}", self.before, self.after);
        let mut found = None;
        let mut occurrences = 0usize;
        for (offset, _) in current.match_indices(&needle) {
            occurrences += 1;
            found = Some(offset + self.before.len());
        }
        if occurrences == 1 {
            return found;
        }
        if occurrences == 0 {
            return None;
        }
        // 上下文重复出现：只有原字节位置仍然正落在同一上下文里才认它。
        (self.byte <= current.len()
            && current.is_char_boundary(self.byte)
            && current[..self.byte].ends_with(&self.before)
            && current[self.byte..].starts_with(&self.after))
        .then_some(self.byte)
    }
}

pub(crate) struct DraftSession {
    pub(crate) key: DocKey,
    /// 对应稿件库记录；为 None 时首次保存会新建记录。
    pub(crate) manuscript_id: Option<i64>,
    pub(crate) draft: DraftInput,
    pub(crate) generated_markdown: String,
    /// 当前稿件的中英文统计与实际分页缓存。
    pub(crate) statistics: statistics::DocumentStatistics,
    pub(crate) warnings: Vec<ReviewNote>,
    /// 上一次编译由孤行探针实测出来的提示，以及它对应的正文快照。孤行是排版
    /// 结果，只对那一份正文成立；正文一改这批提示立即作废，等下次编译再报。
    pub(crate) proof_warnings: Vec<ReviewNote>,
    pub(crate) proof_markdown: String,
    pub(crate) output_files: Vec<PathBuf>,
    /// 最近一次导出失败的原因；成功导出或换稿后清空。
    pub(crate) export_error: Option<String>,
    /// 点了「打印…」：这次导出结束后打开 PDF 并弹打印对话框。导出失败、
    /// 排版失败或没导出 PDF 时由外壳清掉，不打印。
    pub(crate) print_after_export: bool,
    /// 点了「输出」分区的某一种格式按钮：这次导出结束后打开这份成品
    /// （PDF 在应用内、Word 交给系统程序、Typst 包在文件管理器里定位）。
    /// 导出失败或没出这种成品时由外壳清掉。
    pub(crate) open_after_export: Option<ExportKind>,
    /// 这次「导出后打开」已在导出前的明文确认里一并告知系统程序打开风险，
    /// 成品出来后直接打开，不再弹第二次确认。
    pub(crate) open_after_export_external_confirmed: bool,
    /// 当前编辑内容来自的版本（起草页横幅）。
    pub(crate) loaded_version: Option<LoadedVersion>,
    /// 起草页“版本对照”模式的状态。
    pub(crate) draft_diff: DraftDiffState,
    /// 已切换为“手工输入”的字段 id；其余字段一律从标准词库选择。
    pub(crate) manual_fields: BTreeSet<String>,
    /// 大批量改写后的限时撤销入口（仅内存，不随稿件持久化）。
    pub(crate) batch_edit_undo: Option<BatchEditUndo>,
    /// 文种切换的一键撤销快照（仅内存）。
    pub(crate) kind_switch_undo: Option<KindSwitchUndo>,
    /// 正在等待用户确认处置已填要素的目标文种。
    pub(crate) pending_kind_switch: Option<TemplateKind>,
    /// 「插入图片」选好文件后待确认图注与页码的状态（仅内存）。
    pub(crate) image_insert: Option<image_dialog::ImageInsertState>,
    /// 图片行右键「编辑图注 / PDF 页码」对话框状态（仅内存）。
    pub(crate) image_line_edit: Option<image_dialog::ImageLineEditState>,
    /// 源码模式图片行悬停预览的计时状态；只存在内存里，离开源码模式即清空。
    pub(crate) image_hover: image_hover::HoverState,
    /// 文号行取号卡的缓存与查询请求。只在内存里，不随稿件存盘。
    pub(crate) issue_hint: IssueHint,
    pub(crate) issue_hint_request: Option<IssueHintRequest>,
    /// 左侧的文档要素填报区是否已收起。默认收起。
    pub(crate) form_collapsed: bool,
    /// 要素区三段（版头/主体/版记）的展开状态与待跳转目标。
    pub(crate) form_sections: FormSectionState,
    /// 审校区当前的显示方式。
    pub(crate) preview_mode: PreviewMode,
    /// 审校提示的按需右侧抽屉。导出成品不进抽屉，走「输出」分区的三枚格式入口。
    pub(crate) result_drawer_open: bool,
    /// “清空审校稿”的二次确认。清空会同时丢掉审校提示、查找状态和导出结果，
    /// 必须由模态框拦住，不能在拥挤的功能区里单击即执行。
    pub(crate) clear_review_confirm: bool,
    /// 打开着的标题聚焦编辑对话框；None 表示没开。
    pub(crate) heading_focus: Option<heading_focus::HeadingFocus>,
    /// 公文引用插入与管理弹窗，插入点在打开时冻结。
    pub(crate) reference_picker: Option<references::ReferencePicker>,
    /// 公文引用的来源清单：源码编辑框据此给引用画线、出悬停卡片。用到时才读稿件库，
    /// 引用面板关闭或在卡片里登记后换新。
    pub(crate) citation_index: Option<references::CitationIndex>,
    /// 这次打开稿件后 .bib 是从哪个文件读进来的，文档要素的「重新读入」用。不存盘：
    /// 稿件里只存文件名与内容，换台机器路径就不作数了。
    pub(crate) bibliography_source: Option<std::path::PathBuf>,
    /// 候选区：写稿时暂时移出正文、以后可能还要用的文字。按稿件各存一份。
    pub(crate) candidates: candidates::CandidateState,
    /// 公文预览的缩放倍率；None 表示按面板宽度自适应。
    pub(crate) preview_zoom: Option<f32>,
    /// 上一帧自适应算出的倍率，用作手动加减档的起点。
    pub(crate) preview_fit_scale: f32,
    /// 拖动分隔条、缩放窗口时冻结版面的缩放状态（见 `preview::freeze`）。
    pub(crate) preview_freeze: crate::preview::ScaleFreeze,
    /// 公文预览滚动区上一帧的滚动位置与内容总高。右缘的导航刻度靠它把标题的
    /// 版面位置换算成刻度条上的位置，也靠它判断当前滚到了哪一节。
    pub(crate) preview_scroll: PreviewScroll,
    /// 源码模式的标题目录缓存；正文改变时重建。
    pub(crate) source_outline: SourceOutline,
    /// 源码模式的全文缩略图与编辑器滚动量。
    pub(crate) source_minimap: SourceMinimap,
    /// 在公文预览里点中的那一块：预览和源码两边都会给它铺底色。
    pub(crate) preview_anchor: Option<PreviewAnchor>,
    /// 分栏模式里编辑器的非空文字选区；预览按可见字符映射它，不复用整行锚点。
    pub(crate) preview_selection: Option<Range<usize>>,
    /// 源码编辑框的稳定选区。egui 在编辑框失焦时会把选区收成光标，功能区
    /// 切换、下拉菜单等都会触发；选区由这一份按稿件保存，其他界面不改它。
    pub(crate) editor_selection: selection::StableSelection,
    /// 源码编辑框选区悬浮工具条的显隐与格式状态。只在内存里，不随稿件存盘。
    pub(crate) selection_toolbar: selection_toolbar::State,
    /// 源码编辑框中正在拖动的文字选区；按稿件隔离，避免切换标签后误改别篇。
    pub(crate) text_drag: Option<editor::TextDrag>,
    /// 正在后台读取及转换的外部粘贴；不随稿件存盘。
    pub(crate) pending_paste: Option<paste::PendingPaste>,
    /// 待处理的“跳到源码”请求，编辑框下次绘制时把光标挪过去并滚动到位。
    pub(crate) pending_source_jump: Option<usize>,
    /// 查找命中需要选中完整范围；普通预览点击仍只移动光标。
    pub(crate) pending_source_selection: Option<Range<usize>>,
    /// 查找导航后，公文预览下一帧滚动到当前命中所在的版式块。
    pub(crate) pending_render_jump: bool,
    /// 分栏模式中上一次同步到预览的 Markdown 行首；只在跨行时触发滚动。
    pub(crate) preview_cursor_line: Option<usize>,
    /// 切换显示方式后，源码编辑框下一帧把光标滚回视野并恢复焦点：换模式
    /// 重排后光标可能落在滚动区外，不拉回来用户就找不到刚才编辑的位置。
    pub(crate) pending_source_reveal: bool,
    /// 审校区查找/替换条的状态。
    pub(crate) markdown_find: MarkdownFindState,
    /// 「插入 → 表格」里手填的行列数，记住上一次填的值。行数含表头。
    pub(crate) table_size: (usize, usize),
    /// 审校区的语法高亮缓存。
    pub(crate) highlighter: MarkdownHighlighter,
    /// 本篇正在跑生成/优化/导出。任务按篇计数，切到别的稿件照常编辑。
    pub(crate) busy: bool,
    /// 已发起但尚未收到终态的后台任务数；取消会作废旧结果，但不会提前清零。
    pub(crate) in_flight: usize,
    /// 本篇已发起的后台任务序号；结果回投时对不上就说明已被新任务取代。
    pub(crate) job_seq: u64,
    /// 本次优化用的提示词名称，只用于完成后的状态栏文案。
    #[cfg(feature = "ai-workbench")]
    pub(crate) ai_prompt_last_label: String,
    /// 后台任务开始时冻结的审校稿；需要审阅的 AI 结果回来后与它做差异对照。
    #[cfg(feature = "ai-workbench")]
    pub(crate) ai_review_baseline: Option<String>,
    /// 尚未接受的 AI 修改提案。提案不参与自动保存，也不能直接导出。
    #[cfg(feature = "ai-workbench")]
    pub(crate) ai_proposal: Option<AiProposal>,
    /// 右侧 AI 侧栏：输入区、任务流与停止开关。按稿件各存一份，只在内存里。
    #[cfg(feature = "ai-workbench")]
    pub(crate) ai_panel: crate::ai_panel::AiPanel,
    /// 独立于聊天的固定六阶段写作任务。
    #[cfg(feature = "ai-workbench")]
    pub(crate) writing: writing::WritingPanel,
    /// 本篇待确认的修订建议。词表、文档规则与模型检查器共用这一份。
    pub(crate) revisions: crate::revision::RevisionSet,
    /// 逐句复核的结论缓存：句子指纹 → 模型原话。改了别处的句子不必重问一遍，
    /// 这是「一轮几十次本地推理」能反复跑的前提。
    #[cfg(feature = "ai-workbench")]
    pub(crate) revise_cache: std::collections::BTreeMap<u64, Option<String>>,
    /// 上次写入稿件库时的内容基线：`(要素, 正文)`。为 None 表示这篇
    /// 还没入过库。脏判定就是拿它和当前内容比；不再每帧序列化要素 JSON。
    pub(crate) saved_baseline: Option<(DraftInput, String)>,
    /// 静默/后台自动保存后推迟跑 `revalidate` 的截止时刻：不跟着每次自动保存全量重跑，
    /// 合并成保存安静期后的一次校验。到期前界面继续编辑也不受影响。
    pub(crate) revalidate_due_at: Option<std::time::Instant>,
    /// 最新已提交版本的内容基线，判断“已存库但还没固化成版本”。
    /// 为 None 表示这篇一个版本都还没提交过。
    pub(crate) committed_baseline: Option<(DraftInput, String)>,
    /// 稿件库里这条记录的生命周期状态。发布与归档的稿件开成只读标签。
    pub(crate) record_status: ManuscriptStatus,
    /// 标签刚打开时的内容基线。“第一次改动才自动入库”靠它区分
    /// “刚复制过来还没动” 和 “真的改了”。
    opened_baseline: (DraftInput, String),
}

impl DraftSession {
    /// 新开一篇空白稿件。文种与版式沿用配置里最近一次使用的。
    pub(crate) fn blank(key: DocKey, config: &AppConfig) -> Self {
        Self::with_markdown(key, config, String::new())
    }

    /// 按指定文种新建一篇空白稿（主菜单「按文种新建」子菜单用，不改全局默认文种配置）。
    pub(crate) fn blank_of_kind(key: DocKey, config: &AppConfig, kind: TemplateKind) -> Self {
        let mut profile = config.profile(kind);
        if profile.document_year.trim().is_empty() {
            profile.document_year = crate::time_util::Local::now().format("%Y").to_string();
        }
        let mut draft = DraftInput {
            kind,
            profile,
            ..Default::default()
        };
        if kind == TemplateKind::PhoneRecord && draft.phone_record.call_time.trim().is_empty() {
            draft.phone_record.call_time = crate::time_util::Local::now()
                .format("%Y年%-m月%-d日")
                .to_string();
        }
        Self::from_parts(key, None, draft, String::new())
    }

    /// 新开一篇以现成正文打底的稿件（从外部文档导入）。要素仍按配置留空，
    /// 只有正文是给定的；内容指纹算在正文之上，所以“导入完还没动”不算改过。
    pub(crate) fn with_markdown(key: DocKey, config: &AppConfig, markdown: String) -> Self {
        let kind = config.last_template;
        let mut profile = config.profile(kind);
        if profile.document_year.trim().is_empty() {
            profile.document_year = crate::time_util::Local::now().format("%Y").to_string();
        }
        Self::from_parts(
            key,
            None,
            DraftInput {
                kind,
                profile,
                ..Default::default()
            },
            markdown,
        )
    }

    /// 从文件夹导入一篇研究报告。研究报告元数据与正文分别保存，正文资源已在
    /// 导入阶段复制入应用资源库。
    pub(crate) fn with_research_markdown(
        key: DocKey,
        markdown: String,
        title: String,
        research: ResearchMetadata,
    ) -> Self {
        Self::from_parts(
            key,
            None,
            DraftInput {
                kind: TemplateKind::ResearchReport,
                title_hint: title,
                profile: TemplateProfile::for_kind(TemplateKind::ResearchReport),
                research,
                ..Default::default()
            },
            markdown,
        )
    }

    pub(crate) fn from_parts(
        key: DocKey,
        manuscript_id: Option<i64>,
        mut draft: DraftInput,
        generated_markdown: String,
    ) -> Self {
        if (draft.kind.has_document_number() || draft.kind.has_minutes_number())
            && draft.profile.document_year.trim().is_empty()
        {
            draft.profile.document_year = draft.document_year();
        }
        #[cfg(feature = "ai-workbench")]
        let writing = writing::WritingPanel::new(draft.kind);
        let mut session = Self {
            key,
            manuscript_id,
            draft,
            generated_markdown,
            statistics: statistics::DocumentStatistics::default(),
            warnings: Vec::new(),
            proof_warnings: Vec::new(),
            proof_markdown: String::new(),
            output_files: Vec::new(),
            export_error: None,
            print_after_export: false,
            open_after_export: None,
            open_after_export_external_confirmed: false,
            loaded_version: None,
            draft_diff: DraftDiffState::default(),
            manual_fields: BTreeSet::new(),
            batch_edit_undo: None,
            kind_switch_undo: None,
            pending_kind_switch: None,
            image_insert: None,
            image_line_edit: None,
            image_hover: image_hover::HoverState::default(),
            issue_hint: IssueHint::default(),
            issue_hint_request: None,
            // 打开稿件第一眼就是满屏审校稿；要改抬头文号再展开要素区。
            form_collapsed: true,
            form_sections: FormSectionState::default(),
            preview_mode: PreviewMode::Source,
            result_drawer_open: false,
            clear_review_confirm: false,
            heading_focus: None,
            reference_picker: None,
            citation_index: None,
            bibliography_source: None,
            candidates: candidates::CandidateState::default(),
            preview_zoom: None,
            preview_fit_scale: 1.0,
            preview_freeze: crate::preview::ScaleFreeze::default(),
            preview_scroll: PreviewScroll::default(),
            source_outline: SourceOutline::default(),
            source_minimap: SourceMinimap::default(),
            preview_anchor: None,
            preview_selection: None,
            editor_selection: selection::StableSelection::default(),
            selection_toolbar: selection_toolbar::State::default(),
            text_drag: None,
            pending_paste: None,
            pending_source_jump: None,
            pending_source_selection: None,
            pending_render_jump: false,
            preview_cursor_line: None,
            pending_source_reveal: false,
            markdown_find: MarkdownFindState::default(),
            table_size: (3, 3),
            highlighter: MarkdownHighlighter::default(),
            busy: false,
            in_flight: 0,
            job_seq: 0,
            #[cfg(feature = "ai-workbench")]
            ai_prompt_last_label: String::new(),
            #[cfg(feature = "ai-workbench")]
            ai_review_baseline: None,
            #[cfg(feature = "ai-workbench")]
            ai_proposal: None,
            #[cfg(feature = "ai-workbench")]
            ai_panel: crate::ai_panel::AiPanel::default(),
            #[cfg(feature = "ai-workbench")]
            writing,
            revisions: crate::revision::RevisionSet::default(),
            #[cfg(feature = "ai-workbench")]
            revise_cache: std::collections::BTreeMap::new(),
            saved_baseline: None,
            revalidate_due_at: None,
            committed_baseline: None,
            record_status: ManuscriptStatus::Draft,
            opened_baseline: (DraftInput::default(), String::new()),
        };
        session.opened_baseline = session.current_baseline();
        session
    }

    /// 要素里不写入 JSON 的导入期标记不参与基线比较。
    fn sanitize_baseline(draft: &mut DraftInput) {
        for entry in &mut draft.profile.vocabulary_snapshot {
            entry.seal_on_behalf_imported = false;
        }
    }

    fn current_baseline(&self) -> (DraftInput, String) {
        let mut draft = self.draft.clone();
        Self::sanitize_baseline(&mut draft);
        (draft, self.generated_markdown.clone())
    }

    fn draft_differs(&self, baseline: &DraftInput) -> bool {
        if self
            .draft
            .profile
            .vocabulary_snapshot
            .iter()
            .any(|entry| entry.seal_on_behalf_imported)
        {
            let mut current = self.draft.clone();
            Self::sanitize_baseline(&mut current);
            current != *baseline
        } else {
            self.draft != *baseline
        }
    }

    fn content_matches(&self, baseline: &(DraftInput, String)) -> bool {
        baseline.1 == self.generated_markdown && !self.draft_differs(&baseline.0)
    }

    /// 已发布或已归档：整篇只读，改不动也存不进去。
    pub(crate) fn read_only(&self) -> bool {
        self.manuscript_id.is_some()
            && matches!(
                self.record_status,
                ManuscriptStatus::Published | ManuscriptStatus::Archived
            )
    }

    /// 程序性命令（清洗、格式、插入、查找替换、修订采纳等）能否改写正文。
    ///
    /// 比 [`Self::read_only`] 多排除 AI 工作区视图：那个视图里的正文是暂存稿，
    /// 不能由起草页普通编辑按钮就地覆盖。所有程序写入口在执行层也要查这一道，
    /// 不能只靠按钮置灰（只读稿的 Ctrl+F、旧状态残留面板都可能绕过界面禁用）。
    pub(crate) fn can_edit_body(&self) -> bool {
        !self.read_only() && !self.ai_workspace_open()
    }

    /// 打开之后真的动过内容——尚未入库的新稿据此决定要不要自动建记录。
    pub(crate) fn touched(&self) -> bool {
        !self.content_matches(&self.opened_baseline)
    }

    /// 把当前内容记为“已保存”。载入稿件、保存成功、载入版本之后都要调。
    pub(crate) fn mark_saved(&mut self) {
        let baseline = self.current_baseline();
        self.opened_baseline = baseline.clone();
        self.saved_baseline = Some(baseline);
    }

    /// 起草页点了「打印…」：记下「导出完自动打开并弹打印对话框」。导出真开始了
    /// 才记；导出失败或没排出 PDF 时由外壳清掉。
    #[cfg(test)]
    pub(crate) fn request_print_after_export(&mut self) {
        self.print_after_export = true;
    }

    /// 取走「导出后打印」标记：取一次就清，免得下一次无关的导出又弹一次。
    pub(crate) fn take_print_after_export(&mut self) -> bool {
        std::mem::take(&mut self.print_after_export)
    }

    /// 取走「导出后打开」的成品种类与「外部打开风险已确认」标记：取一次就清。
    pub(crate) fn take_open_after_export(&mut self) -> Option<(ExportKind, bool)> {
        let confirmed = std::mem::take(&mut self.open_after_export_external_confirmed);
        self.open_after_export.take().map(|kind| (kind, confirmed))
    }

    /// 相对稿件库里的记录有没有未写入的改动。尚未入库的稿子，只要动过就算脏。
    pub(crate) fn is_dirty(&self) -> bool {
        if self.read_only() {
            return false;
        }
        match &self.saved_baseline {
            // 正文是大头，先比它；一致时再逐字段比要素，不做序列化。
            Some(baseline) => !self.content_matches(baseline),
            None => {
                !self.generated_markdown.trim().is_empty()
                    || !self.draft.title_hint.trim().is_empty()
            }
        }
    }

    /// 已经写进稿件库，但相对最新提交版本还有变化——该固化一个版本了。
    /// 尚未入库的稿子不算：它连库里的记录都还没有，谈不上提交版本。
    pub(crate) fn has_uncommitted(&self) -> bool {
        if self.manuscript_id.is_none() || self.read_only() || self.is_dirty() {
            return false;
        }
        match &self.committed_baseline {
            Some(baseline) => !self.content_matches(baseline),
            // 一版都没提交过：只要有正文，就还欠一个版本。
            None => !self.generated_markdown.trim().is_empty(),
        }
    }

    /// 标签上的状态标记：实心点=有改动没写库，空心圈=已存库但没提交版本。
    pub(crate) fn dirty_mark(&self) -> &'static str {
        if self.is_dirty() {
            "●"
        } else if self.has_uncommitted() {
            "○"
        } else {
            ""
        }
    }

    /// 记下最新已提交版本的内容，作为“未提交版本”判定的基线。
    pub(crate) fn set_committed_baseline(&mut self, latest: Option<(String, String)>) {
        self.committed_baseline = latest.and_then(|(json, content)| {
            serde_json::from_str::<DraftInput>(&json)
                .ok()
                .map(|mut draft| {
                    Self::sanitize_baseline(&mut draft);
                    (draft, content)
                })
        });
    }

    /// 后台自动保存落库后，把已写入的要素 JSON 记成基线；解析失败保持原基线（仍脏）。
    pub(crate) fn set_saved_baseline_from_json(&mut self, json: &str, content: String) {
        if let Ok(mut draft) = serde_json::from_str::<DraftInput>(json) {
            Self::sanitize_baseline(&mut draft);
            self.saved_baseline = Some((draft, content));
        }
    }

    /// 标签的悬停说明：完整标题加上身份与保存状态。
    pub(crate) fn tab_hover(&self) -> String {
        let mut lines = vec![self.title()];
        lines.push(format!("文种：{}", self.draft.kind.label()));
        let number_label = export::element_display::official_number_label(&self.draft);
        if !number_label.is_empty() {
            lines.push(format!("文号：{number_label}"));
        }
        lines.push(match self.manuscript_id {
            Some(id) => format!("稿件库记录 #{id} · {}", self.record_status.label()),
            None => "尚未保存到稿件库".to_string(),
        });
        if let Some(loaded) = &self.loaded_version {
            lines.push(format!(
                "来自版本 v{}《{}》",
                loaded.version_number, loaded.name
            ));
        }
        if self.is_dirty() {
            lines.push("● 有未保存的改动".to_string());
        } else if self.has_uncommitted() {
            lines.push("○ 已存库，但相对最新版本有改动".to_string());
        }
        lines.join(
            "
",
        )
    }

    /// 标签与状态栏用的短标题，口径见 [`export::document_title`]。
    pub(crate) fn title(&self) -> String {
        let title = export::document_title(&self.draft, &self.generated_markdown);
        if title.trim().is_empty() {
            "未命名公文".to_string()
        } else {
            title
        }
    }

    pub(crate) fn ai_running(&self) -> bool {
        #[cfg(feature = "ai-workbench")]
        {
            self.ai_panel.running()
        }
        #[cfg(not(feature = "ai-workbench"))]
        {
            false
        }
    }

    pub(crate) fn ai_workspace_open(&self) -> bool {
        #[cfg(feature = "ai-workbench")]
        {
            self.ai_panel.workspace_view.is_some()
        }
        #[cfg(not(feature = "ai-workbench"))]
        {
            false
        }
    }

    pub(crate) fn writing_history_open(&self) -> bool {
        #[cfg(feature = "ai-workbench")]
        {
            self.writing.open
        }
        #[cfg(not(feature = "ai-workbench"))]
        {
            false
        }
    }

    /// 换稿（载入别的记录或别的版本）后要清掉的一次性状态。
    pub(crate) fn reset_transient(&mut self) {
        self.output_files.clear();
        self.export_error = None;
        self.clear_review_confirm = false;
        self.heading_focus = None;
        #[cfg(feature = "ai-workbench")]
        {
            self.ai_review_baseline = None;
            self.ai_proposal = None;
        }
        // 建议锚在正文上，换了正文就全部失效；忽略记录也只对这一篇成立。
        self.revisions.clear();
        #[cfg(feature = "ai-workbench")]
        self.revise_cache.clear();
        self.preview_anchor = None;
        self.preview_selection = None;
        self.editor_selection.clear();
        self.selection_toolbar.reset();
        self.image_hover.reset();
        self.pending_source_jump = None;
        self.pending_source_selection = None;
        self.pending_render_jump = false;
        self.preview_cursor_line = None;
        self.pending_source_reveal = false;
    }
}

/// 起草页一帧的执行上下文：一篇会话 + 它需要的应用级资源。
/// 用借用而不是 `&mut GongwenApp`，多篇稿件才能各自独立地拿到可变引用。
pub(crate) struct DraftPage<'a> {
    pub(crate) doc: &'a mut DraftSession,
    pub(crate) config: &'a mut AppConfig,
    pub(crate) store: Option<&'a mut ManuscriptStore>,
    pub(crate) sender: &'a Sender<WorkerResult>,
    pub(crate) status: &'a mut String,
    /// 版本切换的三选确认框（全局浮窗，由应用外壳渲染）。
    pub(crate) version_switch: &'a mut Option<VersionSwitchPrompt>,
    /// 等待二次确认的“回退到该版本”。
    pub(crate) revert_confirm: &'a mut Option<(i64, i64)>,
    /// 检查器埋点。采纳、忽略、撤销都要记一笔，否则没法判断哪个检查器在帮倒忙。
    pub(crate) metrics: &'a mut crate::metrics::Metrics,
    /// 需要由应用外壳执行的动作，帧末统一处理。
    pub(crate) actions: &'a mut Vec<DraftAction>,
    /// 导出目录的成品索引，多篇稿件共用一份。
    pub(crate) export_links: &'a mut ExportLinks,
}

/// 审校区的显示方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewMode {
    /// 带语法高亮的 Markdown 源码，导出以它为准。
    Source,
    /// 按公文字体与行距渲染的版式预览。
    Rendered,
    /// 左源码、右版式。
    Split,
    /// 左最新提交版本、右当前未提交内容的修订对照。
    VersionDiff,
}

// ── 功能区的文本操作 ────────────────────────────────────────────────────────
// 下面这一组都是纯字符串函数：功能区的按钮只负责取光标位置、调用它们、把结果
// 写回审校稿。逻辑不碰 egui，所以能单独测。

#[cfg(test)]
mod menu_safety_tests;
#[cfg(test)]
mod split_resize_tests;
#[cfg(test)]
mod tests;
