//! 通用 UI 部件与辅助函数（表单行、下拉、截断、文件打开等）。
//!
//! 由 src/app.rs 拆分而来：本文件是模块 `app::widgets`，与其它子模块共享
//! `app` 根模块的私有可见性（`GongwenApp` 结构体与根模块常量仍在 app.rs 中）。

use crate::app::{CONTENT_WIDTH, FORM_CONTROL_HEIGHT, LABEL_WIDTH, MANUAL_BACK_WIDTH, warn};
use crate::export;
use crate::manuscript;
use crate::models::{
    DraftInput, ExportSelection, FontConfig, ManuscriptStatus, NumberingConfig, ReviewNote,
    SecurityLevel, VocabularyCategory, VocabularyEntry, join_units, split_units,
};
use crate::orphan_probe;
use crate::system_fonts;
use crate::theme;
use crate::units::UnitDisplay;
use crate::units::index::VocabularyIndex;
use eframe::egui;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 词库内容指纹，用来做索引与候选池的缓存键。
pub(crate) fn vocabulary_key(vocabulary: &[VocabularyEntry]) -> u64 {
    crate::preview::memo::key(vocabulary)
}

/// 当前词库的派生索引：按词库内容哈希缓存在 egui 临时数据里，词库改动才重建。
pub(crate) fn vocabulary_index(
    ctx: &egui::Context,
    vocabulary: &[VocabularyEntry],
) -> Arc<VocabularyIndex> {
    let key = vocabulary_key(vocabulary);
    vocabulary_index_for_key(ctx, vocabulary, key)
}

pub(crate) fn vocabulary_index_for_key(
    ctx: &egui::Context,
    vocabulary: &[VocabularyEntry],
    key: u64,
) -> Arc<VocabularyIndex> {
    crate::preview::memo::memo(ctx, "vocabulary-index", key, || {
        VocabularyIndex::build(vocabulary)
    })
}

/// 起草页单位候选池（已按层级摆放）：词库没变时整份复用，不再每帧克隆与重排。
pub(crate) fn unit_options(
    ctx: &egui::Context,
    vocab_key: u64,
    index: &VocabularyIndex,
    external: bool,
) -> Arc<Vec<SelectOption>> {
    crate::preview::memo::memo(
        ctx,
        "unit-options",
        crate::preview::memo::key((vocab_key, external)),
        || {
            let pool: Vec<SelectOption> = index
                .pool(external)
                .iter()
                .map(|item| SelectOption {
                    value: item.key.clone(),
                    label: item.label.clone(),
                    full: item.full.clone(),
                    search_terms: item.search_terms.clone(),
                    parent: item.parent.clone(),
                    depth: 0,
                })
                .collect();
            layout_options(&pool, None)
        },
    )
}

mod selection_search;
use selection_search::search_options;

pub(crate) fn row_label(ui: &mut egui::Ui, label: &str) {
    form_row_label(ui, label);
}

/// 说明直接附在字段名称上，悬停文字即可查看，不额外占用图标宽度。
pub(crate) fn row_label_with_info(ui: &mut egui::Ui, label: &str, tip: impl Into<String>) {
    form_row_label(ui, label).on_hover_text(tip.into());
}

pub(crate) fn form_row_label(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let height = if label.contains('\n') {
        FORM_CONTROL_HEIGHT + 14.0
    } else {
        FORM_CONTROL_HEIGHT
    };
    ui.add_sized(
        [LABEL_WIDTH, height],
        egui::Label::new(label).wrap_mode(egui::TextWrapMode::Wrap),
    )
}

/// 表格单元格默认不换行，长说明必须给定宽度并显式开启换行，
/// 否则会把整个可调整面板顶宽。
pub(crate) fn wrapped_hint(ui: &mut egui::Ui, text: impl Into<String>, width: f32) {
    ui.add_sized(
        [sane_width(width), 18.0],
        egui::Label::new(egui::RichText::new(text.into()).weak())
            .wrap_mode(egui::TextWrapMode::Wrap),
    );
}

/// `available_width()` 在部分容器里会是无穷大，直接交给 `add_sized` 会让布局失效。
pub(crate) fn sane_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(80.0, 2000.0)
    } else {
        *CONTENT_WIDTH.end()
    }
}

pub(crate) fn present_or_dash(value: &str) -> &str {
    if value.trim().is_empty() {
        "—"
    } else {
        value
    }
}

pub(crate) fn joined_metadata(values: &[&str]) -> String {
    let joined = values
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    if joined.is_empty() {
        "—".into()
    } else {
        joined
    }
}

pub(crate) fn metadata_grid_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(egui::RichText::new(label).color(theme::text_muted()));
    ui.add(egui::Label::new(present_or_dash(value)).wrap_mode(egui::TextWrapMode::Wrap));
    ui.end_row();
}

/// 稿件状态的徽标颜色：新建（仅历史遗留）灰、草稿蓝、发布绿、归档橙。
pub(crate) fn status_color(status: ManuscriptStatus) -> egui::Color32 {
    match status {
        ManuscriptStatus::New => theme::text_muted(),
        ManuscriptStatus::Draft => theme::accent(),
        ManuscriptStatus::Published => theme::success(),
        ManuscriptStatus::Archived => theme::info(),
    }
}

/// 稿件列表密级颜色：由蓝到红逐级增强；未标密使用弱化文字。
pub(crate) fn security_level_color(level: SecurityLevel) -> egui::Color32 {
    match level {
        SecurityLevel::Unmarked => theme::text_muted(),
        SecurityLevel::Internal => theme::info(),
        SecurityLevel::Secret => theme::warn(),
        SecurityLevel::Confidential => theme::accent_active(),
        SecurityLevel::TopSecret => theme::danger(),
    }
}

/// 表格表头：文字在单元格内水平居中，与居中显示的数据列对齐。
pub(crate) fn centered_header(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.centered_and_justified(|ui| ui.strong(text)).inner
}

/// 表格数据单元格：可点击的文字铺满单元格宽度、居中显示，过长时截断。
///
/// 用 `add_sized` 撑满整格，悬停底色覆盖整个单元格，各列宽窄不一时
/// 文字也都落在列中线上，和 [`centered_header`] 的表头对齐。小按钮去掉
/// 竖向内边距与主题的最小控件高度，避免超过行高后下沉、被单元格裁切。
pub(crate) fn centered_cell_text(
    ui: &mut egui::Ui,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    ui.add_sized(
        ui.available_size(),
        egui::Button::selectable(false, text).small().truncate(),
    )
}

/// 表格空值占位：在单元格正中画一段短而淡的细线，表示“无”。
///
/// 不直接写“—”字符：中文字体里的破折号又粗又宽、颜色和粗细随字体走，
/// 放进左对齐单元格还会贴着左边，跟有值的行对不齐。这里吃满单元格宽度并
/// 带点击感知，整行单击/双击照常生效；线宽和颜色固定，各列观感一致。
pub(crate) fn empty_cell_placeholder(ui: &mut egui::Ui) -> egui::Response {
    let height = ui.spacing().interact_size.y.min(20.0);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let half = 5.0;
        let center = rect.center();
        ui.painter().line_segment(
            [
                egui::pos2(center.x - half, center.y),
                egui::pos2(center.x + half, center.y),
            ],
            egui::Stroke::new(1.5, theme::text_muted().gamma_multiply(0.7)),
        );
    }
    response
}

/// 时间显示：中文成文日期原样返回；RFC3339/ISO 日期只取前 10 位（YYYY-MM-DD）。
pub(crate) fn short_date(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return "—".to_string();
    }
    if value.contains('年') {
        return value.to_string();
    }
    value.chars().take(10).collect()
}

/// 截断字符串并追加省略号，避免把表格/预览行撑得过宽。
/// 中部省略。公文标题两头都有信息量——开头是事由、结尾是文种，
/// 掐掉尾巴会让"…的函"和"…的通知"看起来一模一样。
pub(crate) fn truncate_middle(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    let head = max.div_ceil(2) - 1;
    let tail = max - head - 1;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

pub(crate) fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// 多行文本的单行摘要：先把换行和连续空白压成单个空格，再截断。
/// 提示词指令通常带手写换行，直接 `truncate` 会把列表撑成几行高。
pub(crate) fn summarize(text: &str, max: usize) -> String {
    let flattened = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&flattened, max)
}

/// 版本名默认值：时间戳精确到分。
pub(crate) fn default_version_name() -> String {
    crate::time_util::Local::now()
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// 给默认版本名去重：同名时追加 `-2`、`-3`……
pub(crate) fn unique_version_name(existing: &[String], base: &str) -> String {
    if !existing.iter().any(|name| name == base) {
        return base.to_string();
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base}-{index}");
        if !existing.iter().any(|name| name == &candidate) {
            return candidate;
        }
        index += 1;
    }
}

/// 版本下拉里的一行悬停详情。
pub(crate) fn version_hover(row: &manuscript::VersionRow) -> String {
    let mut out = format!("v{} · {}\n", row.version_number, row.name);
    if !row.comment.is_empty() {
        out.push_str(&format!("注释：{}\n", row.comment));
    }
    out.push_str(&format!(
        "该版标题：{}\n文号：{}\n成文日期：{}\n提交于 {}",
        row.title,
        if row.doc_number.is_empty() {
            "—"
        } else {
            &row.doc_number
        },
        if row.doc_date.is_empty() {
            "—"
        } else {
            &row.doc_date
        },
        short_date(&row.created_at),
    ));
    out
}

/// 版本下拉的选中文案。
pub(crate) fn version_label(rows: &[manuscript::VersionRow], number: i64) -> String {
    rows.iter()
        .find(|row| row.version_number == number)
        .map_or_else(
            || format!("v{number}"),
            |row| {
                format!(
                    "v{} · {}{}",
                    row.version_number,
                    row.name,
                    if row.is_latest { " · 最新" } else { "" }
                )
            },
        )
}

pub(crate) fn vocabulary_matches(entry: &VocabularyEntry, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    format!(
        "{} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
        entry.code,
        entry.canonical,
        entry.external_name,
        entry.abbr,
        entry.department_code,
        entry.approval_department_code,
        entry.minutes_department_code,
        entry.parent,
        entry.unit,
        entry.aliases.join(" "),
        entry.note,
        entry.phone,
        entry.office_phone,
        entry.position,
        if entry.seal_on_behalf { "代章" } else { "" }
    )
    .to_lowercase()
    .contains(filter)
}

/// 新建词条时给一个便于立即编辑的占位名称；正式关联使用单位编码，同名是允许的。
pub(crate) fn unique_name(
    vocab: &[VocabularyEntry],
    category: VocabularyCategory,
    base: &str,
    owner: &str,
) -> String {
    let taken = |candidate: &str| {
        vocab.iter().any(|entry| {
            entry.category == category
                && (if category == VocabularyCategory::Unit {
                    entry.parent.trim() == owner
                } else {
                    entry.unit.trim() == owner
                })
                && entry.canonical.trim() == candidate
        })
    };
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|suffix| format!("{base}{suffix}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| base.to_string())
}

/// 标准词库树在界面上的缩进深度。单位以编码关联上级，人员以所属单位编码挂靠，
/// 因此名称是否重复不会影响任意层级的显示。
pub(crate) fn vocabulary_depths(vocab: &[VocabularyEntry]) -> Vec<usize> {
    let mut depth_by_unit: std::collections::HashMap<&str, usize> =
        std::collections::HashMap::new();
    vocab
        .iter()
        .map(|entry| match entry.category {
            VocabularyCategory::Unit => {
                let parent = entry.parent.trim();
                let depth = if parent.is_empty() {
                    0
                } else {
                    depth_by_unit
                        .get(parent)
                        .map(|depth| depth + 1)
                        .unwrap_or(0)
                };
                depth_by_unit.insert(entry.code.trim(), depth);
                depth
            }
            VocabularyCategory::Person => depth_by_unit
                .get(entry.unit.trim())
                .map(|depth| depth + 1)
                .unwrap_or(0),
        })
        .collect()
}

/// 表单中的多行输入限制可见高度，长文本在框内滚动。
/// `desired_rows` 只是最小行数，不能阻止粘贴内容把后面的操作挤出视区。
#[cfg(feature = "ai-workbench")]
pub(crate) fn bounded_text_edit(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    max_rows: usize,
    edit: egui::TextEdit<'_>,
) -> egui::Response {
    let row_height = ui
        .text_style_height(&egui::TextStyle::Body)
        .max(ui.text_style_height(&egui::TextStyle::Monospace));
    let height = (row_height * max_rows as f32 + 12.0)
        .min((ui.clip_rect().height() * 0.5).max(row_height + 12.0));
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(height)
        // 表格单元格和左右栏常以 0 高度开始布局，内层滚动区仍须分到可见高度。
        .min_scrolled_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| ui.add(edit))
        .inner
}

/// 按当前可见高度换算编辑框行数；必须在进入 `ScrollArea` 之前调用。
pub(crate) fn visible_rows(ui: &egui::Ui) -> usize {
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace).max(1.0);
    let height = ui.available_height();
    if !height.is_finite() {
        return 24;
    }
    (((height - 12.0) / row_height).floor() as i64).clamp(8, 200) as usize
}

/// 起草页下拉框中的一个候选项。
/// 单位按层级显示：本列表中没有上级的显示全称，有上级的缩进一级、只显示本级名称，
/// 与成文时“同一上级不重复、跨上级用逗号”的写法对应。
/// 人员、机关代字等没有层级的字段用 `plain_options` 生成，层级一律为 0。
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SelectOption {
    /// 写入配置的值；单位／人员使用带类别的永久身份引用，标签不参与关联。
    pub(crate) value: String,
    /// 下拉列表中显示的文字。
    pub(crate) label: String,
    /// 展开后的完整名称，用于收起后的选中项和已选标签。
    pub(crate) full: String,
    /// 只用于检索的简称、别名与编码，不参与显示或写值。
    pub(crate) search_terms: String,
    /// 上级单位的永久身份引用，空串表示顶层；只有单位候选项会用到。
    pub(crate) parent: String,
    /// 缩进层级，只相对本列表中可见的上级计算。
    pub(crate) depth: usize,
}

/// 没有层级的候选项：标签就是取值本身。
pub(crate) fn plain_options(values: &[String]) -> Vec<SelectOption> {
    values
        .iter()
        .map(|value| SelectOption {
            value: value.clone(),
            label: value.clone(),
            full: value.clone(),
            search_terms: String::new(),
            parent: String::new(),
            depth: 0,
        })
        .collect()
}

/// 按层级摆放候选项：`allowed` 为 `Some` 时只保留其中的取值。
/// 缩进只相对“列表里还在的上级”计算——找得到上级的缩进一级、只显示本级名称，
/// 找不到的排在顶层、显示完整名称，这样过滤之后也不会出现没有上级却缩进的孤儿项。
pub(crate) fn layout_options(
    pool: &[SelectOption],
    allowed: Option<&[String]>,
) -> Vec<SelectOption> {
    let by_value: HashMap<&str, &SelectOption> = pool
        .iter()
        .map(|option| (option.value.as_str(), option))
        .collect();
    let allowed: Option<std::collections::HashSet<&str>> = allowed.map(|items| {
        items
            .iter()
            .map(|item| item.trim())
            .collect::<std::collections::HashSet<_>>()
    });
    let mut placed_depth: HashMap<&str, usize> = HashMap::with_capacity(pool.len());
    let mut placed: Vec<SelectOption> = Vec::with_capacity(pool.len());
    for option in pool.iter().filter(|option| {
        allowed
            .as_ref()
            .is_none_or(|allowed| allowed.contains(option.value.as_str()))
    }) {
        let mut ancestor = option.parent.as_str();
        let mut parent_depth = None;
        while !ancestor.is_empty() {
            if let Some(depth) = placed_depth.get(ancestor) {
                parent_depth = Some(*depth);
                break;
            }
            let Some(next) = by_value.get(ancestor) else {
                break;
            };
            if next.parent == ancestor {
                break;
            }
            ancestor = next.parent.as_str();
        }
        let (depth, label) = match parent_depth {
            Some(depth) => (depth + 1, option.label.clone()),
            None => (0, option.full.clone()),
        };
        placed_depth.insert(option.value.as_str(), depth);
        placed.push(SelectOption {
            label,
            depth,
            ..option.clone()
        });
    }
    placed
}

/// 下拉列表中的显示文字。缩进写进文字本身，而不是靠嵌套布局，
/// 这样下拉框里整行仍然可以点击。用全角空格保证中文字体下的缩进宽度一致。
pub(crate) fn indented_label(option: &SelectOption) -> String {
    format!("{}{}", "　".repeat(option.depth), option.label)
}

/// 从标准词库中单选。允许手工输入时，右侧的“手填/选择”按钮在下拉与文本框之间切换。
#[allow(clippy::too_many_arguments)] // Shared form helper; call sites keep these options explicit.
pub(crate) fn single_select(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut String,
    options: &[SelectOption],
    vocabulary: &[VocabularyEntry],
    manual_fields: &mut BTreeSet<String>,
    allow_free_text: bool,
    width: f32,
    hint: &str,
) -> bool {
    let mut changed = false;
    // 词库里没有候选项时只能手写，否则字段将无法填写。
    let manual = manual_fields.contains(id) || options.is_empty();
    if manual
        && crate::units::identity::is_ref(value)
        && let Some(option) = options.iter().find(|o| o.value == *value)
    {
        *value = option.full.clone();
    }
    // 收起状态显示完整名称，让下级单位也能一眼看出挂在哪个机关下面。
    let selected_text = if value.trim().is_empty() {
        "（未选择）".to_string()
    } else {
        options
            .iter()
            .find(|option| option.value == *value)
            .map(|option| option.full.clone())
            // 词条已从候选池消失（历史稿按快照显示、或词条已删）时也显示名称，
            // 不能把身份引用原样摆在下拉框上。
            .unwrap_or_else(|| crate::units::identity::label(vocabulary, value))
    };
    ui.horizontal(|ui| {
        if manual {
            if options.is_empty() && !allow_free_text {
                ui.colored_label(warn(), "标准词库中暂无该类词条，请先到“标准词库”页维护");
                return;
            }
            // 手填态才借走图标按钮那一格，其余时候整行宽度都归输入控件。
            let back = !options.is_empty();
            let text_width = if back {
                (width - MANUAL_BACK_WIDTH - 6.0).max(90.0)
            } else {
                width
            };
            // 手填态不能把身份引用原样摆进输入框：能解析的显示规范名称（只显示、
            // 不回写，回写会丢掉身份），解析不了的留空提示重填。
            let mut shown = if crate::units::identity::is_ref(value) {
                crate::units::identity::insert_text(vocabulary, value)
            } else {
                value.clone()
            };
            let hint = if shown.is_empty() && crate::units::identity::is_ref(value) {
                "原词条已失效，请重新选择或手填"
            } else {
                hint
            };
            if ui
                .add(
                    egui::TextEdit::singleline(&mut shown)
                        .hint_text(hint)
                        .desired_width(text_width),
                )
                .changed()
            {
                *value = shown;
                changed = true;
            }
            if back {
                back_to_select_button(ui, id, manual_fields);
            }
        } else {
            egui::ComboBox::from_id_salt(id)
                .selected_text(selected_text)
                .width(width)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    let filtered = search_options(ui, id, options, width);
                    if ui
                        .selectable_label(value.trim().is_empty(), "（未选择）")
                        .clicked()
                    {
                        value.clear();
                        changed = true;
                        ui.close();
                    }
                    for option in &filtered {
                        let response =
                            ui.selectable_label(*value == option.value, indented_label(option));
                        let response = if option.full == option.label {
                            response
                        } else {
                            response.on_hover_text(&option.full)
                        };
                        if response.clicked() {
                            *value = option.value.clone();
                            changed = true;
                            ui.close();
                        }
                    }
                    if allow_free_text {
                        manual_entry_item(ui, id, manual_fields);
                    }
                });
        }
    });
    changed
}

/// 承办单位、联系人和电话逐行配对。联系人按同行承办单位过滤。
#[allow(clippy::too_many_arguments)]
pub(crate) fn responsible_editor(
    ui: &mut egui::Ui,
    profile: &mut crate::models::TemplateProfile,
    kind: crate::models::TemplateKind,
    unit_options: &[SelectOption],
    vocabulary: &[VocabularyEntry],
    vocabulary_index: &VocabularyIndex,
    manual_fields: &mut BTreeSet<String>,
    allow_free_text: bool,
    width: f32,
) {
    use crate::models::{JointIssuanceMode, TemplateKind, sync_joint_responsible};
    let single = kind == TemplateKind::OfficialLetter
        && profile.joint_issuance_mode == JointIssuanceMode::Single;
    let mut entries = if single {
        profile.single_responsible_rows()
    } else {
        profile.joint_responsible_rows()
    };
    let mode = if single { "single" } else { "joint" };
    let display = crate::units::UnitDisplay::with_index(vocabulary, vocabulary_index);
    let mut changed = false;
    let mut refresh = Vec::new();
    let mut remove_index = None;
    let max_rows = kind.max_responsible_entries();
    ui.vertical(|ui| {
        let row_count = entries.len();
        let unit_width = ((width - 40.0) * 0.52).max(120.0);
        let contact_width = (width - unit_width - 40.0).max(96.0);
        if row_count > 0 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_sized(
                    [unit_width, 16.0],
                    egui::Label::new("承办单位").halign(egui::Align::Min),
                );
                ui.label("联系人");
            });
        }
        for (index, entry) in entries.iter_mut().enumerate() {
            let unit_key = format!("{mode}_resp_unit_{index}");
            let contact_key = format!("{mode}_resp_contact_{index}");
            let mut manual_contact = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let mut unit = entry.unit.clone();
                if single_select(
                    ui,
                    &unit_key,
                    &mut unit,
                    unit_options,
                    vocabulary,
                    manual_fields,
                    allow_free_text,
                    unit_width,
                    "承办单位",
                ) {
                    let still_eligible = display
                        .responsible_people_of(&unit)
                        .iter()
                        .any(|(name, _)| name == &entry.name);
                    if unit != entry.unit && !still_eligible {
                        entry.name.clear();
                        entry.phone.clear();
                    }
                    refresh.push(unit.clone());
                    entry.unit = unit;
                    changed = true;
                }
                let people = if single && entry.unit.trim().is_empty() {
                    vocabulary
                        .iter()
                        .filter(|person| {
                            person.category == crate::models::VocabularyCategory::Person
                        })
                        .map(|person| {
                            let contact = crate::platform::doc::contact_of(person);
                            (person.key(), contact.preferred_office_first().to_string())
                        })
                        .collect()
                } else {
                    display.responsible_people_of(&entry.unit)
                };
                let names = person_options(&people, vocabulary, vocabulary_index);
                manual_contact = single
                    && allow_free_text
                    && (manual_fields.contains(&contact_key) || names.is_empty());
                if names.is_empty() && !manual_contact {
                    let name = if entry.name.trim().is_empty() {
                        "暂无可选联系人".into()
                    } else {
                        display.person_name(&entry.name)
                    };
                    egui::ComboBox::from_id_salt(&contact_key)
                        .selected_text(name)
                        .width(contact_width)
                        .show_ui(ui, |ui| {
                            ui.weak("该单位下暂无可选联系人");
                            if (!entry.name.trim().is_empty() || !entry.phone.trim().is_empty())
                                && ui.selectable_label(false, "清除联系人").clicked()
                            {
                                entry.name.clear();
                                entry.phone.clear();
                                changed = true;
                            }
                        });
                } else {
                    let mut person = entry.name.clone();
                    if single_select(
                        ui,
                        &contact_key,
                        &mut person,
                        &names,
                        vocabulary,
                        manual_fields,
                        single && allow_free_text,
                        contact_width,
                        "联系人",
                    ) {
                        if !manual_contact {
                            entry.phone = people
                                .iter()
                                .find(|(name, _)| name == &person)
                                .map_or_else(String::new, |(_, phone)| phone.clone());
                        }
                        refresh.push(person.clone());
                        entry.name = person;
                        changed = true;
                    }
                }
                if row_count > 1
                    && theme::danger_icon_button(ui, theme::Icon::Trash, "删除该行").clicked()
                {
                    remove_index = Some(index);
                }
            });
            ui.horizontal(|ui| {
                ui.label("电话");
                if manual_contact {
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut entry.phone)
                                .hint_text("座机或手机")
                                .desired_width((width - 40.0).max(110.0)),
                        )
                        .changed();
                } else if entry.phone.trim().is_empty() {
                    ui.weak("选择联系人后自动带出");
                } else {
                    ui.label(&entry.phone);
                }
            });
            if remove_index.is_some() {
                break;
            }
        }
        if let Some(index) = remove_index {
            entries.remove(index);
            changed = true;
        }
        let full = max_rows.is_some_and(|max| entries.len() >= max);
        let response = ui.add_enabled(
            !full,
            theme::icon_text_button(theme::Icon::Plus, "添加一行"),
        );
        if full && let Some(max) = max_rows {
            let reason = if kind == TemplateKind::RedHeadApproval {
                "首页承办区放不下更多"
            } else {
                "版记放不下更多"
            };
            response.on_hover_text(format!("最多 {max} 条承办信息，{reason}"));
        } else if response.clicked() {
            entries.push(Default::default());
            changed = true;
        }
    });
    for key in refresh {
        crate::units::identity::refresh_snapshot(profile, vocabulary, &key);
    }
    if changed {
        if single {
            profile.set_single_responsible_rows(entries);
        } else {
            sync_joint_responsible(profile, &entries);
        }
    }
}

/// 主送、抄送等多值字段：勾选多个规范名称，界面上以标签形式回显，配置中以顿号分隔存储。
/// `excluded` 中的候选项已被另一个字段占用（主送与抄送互斥），只展示不可勾选。
#[allow(clippy::too_many_arguments)]
pub(crate) fn multi_select(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut String,
    options: &[SelectOption],
    vocabulary: &[VocabularyEntry],
    excluded: &[String],
    excluded_reason: &str,
    manual_fields: &mut BTreeSet<String>,
    allow_free_text: bool,
    width: f32,
) -> bool {
    let mut changed = false;
    let manual = manual_fields.contains(id) || options.is_empty();
    if manual
        && crate::units::identity::is_ref(value)
        && let Some(option) = options.iter().find(|o| o.value == *value)
    {
        *value = option.full.clone();
    }
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            if manual {
                if options.is_empty() && !allow_free_text {
                    ui.colored_label(warn(), "标准词库中暂无该类词条，请先到“标准词库”页维护");
                    return;
                }
                let back = !options.is_empty();
                let text_width = if back {
                    (width - MANUAL_BACK_WIDTH - 6.0).max(90.0)
                } else {
                    width
                };
                // 手填态不能把身份引用原样摆进输入框：能解析的显示规范名称
                // （只显示、不回写，回写会丢身份），解析不了的整项留空。
                let mut shown = split_units(value)
                    .into_iter()
                    .map(|part| {
                        if crate::units::identity::is_ref(&part) {
                            crate::units::identity::insert_text(vocabulary, &part)
                        } else {
                            part
                        }
                    })
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("、");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut shown)
                            .hint_text("多个单位用顿号“、”分隔")
                            .desired_width(text_width),
                    )
                    .changed()
                {
                    *value = shown;
                    changed = true;
                }
                if back {
                    back_to_select_button(ui, id, manual_fields);
                }
            } else {
                let mut selected = split_units(value);
                egui::ComboBox::from_id_salt(id)
                    // 收起态直接报第一个已选项加计数：“已选 3 个”本身没有信息量，
                    // 而下面的标签行在折叠或滚动出屏时看不见。
                    .selected_text(match selected.len() {
                        0 => "（未选择）".to_string(),
                        1 => options
                            .iter()
                            .find(|option| option.value == selected[0])
                            .map(|option| option.full.clone())
                            // 词条不在候选池（历史稿快照里的、或已从词库删掉）时
                            // 也显示名称，不能把身份引用原样摆在下拉框上。
                            .unwrap_or_else(|| {
                                crate::units::identity::label(vocabulary, &selected[0])
                            }),
                        n => {
                            let first = options
                                .iter()
                                .find(|option| option.value == selected[0])
                                .map(|option| option.label.clone())
                                .unwrap_or_else(|| {
                                    crate::units::identity::label(vocabulary, &selected[0])
                                });
                            format!("{first} 等 {n} 个")
                        }
                    })
                    .width(width)
                    // 多选需要连续勾选，点一次就收起会很难用。
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show_ui(ui, |ui| {
                        let filtered = search_options(ui, id, options, width);
                        for option in &filtered {
                            let label = indented_label(option);
                            let mut checked = selected.contains(&option.value);
                            if !checked && excluded.contains(&option.value) {
                                // 互斥规则是硬约束，原因写在条目右边，不藏在悬停里。
                                ui.horizontal(|ui| {
                                    ui.add_enabled(false, egui::Checkbox::new(&mut false, label));
                                    ui.weak(egui::RichText::new(excluded_reason).size(11.0));
                                });
                                continue;
                            }
                            let response = ui.checkbox(&mut checked, label);
                            if option.full != option.label {
                                response.clone().on_hover_text(&option.full);
                            }
                            if response.changed() {
                                if checked {
                                    selected.push(option.value.clone());
                                } else {
                                    selected.retain(|item| *item != option.value);
                                }
                                changed = true;
                            }
                        }
                        if allow_free_text {
                            manual_entry_item(ui, id, manual_fields);
                        }
                    });
                // 无论是刚勾选还是配置里的旧值，一律按词库顺序回写：
                // 导出内容取决于词库排序，而不是勾选的先后顺序。
                let ordered = sort_by_vocabulary(selected, options);
                if ordered != split_units(value) {
                    *value = join_units(&ordered);
                    changed = true;
                }
            }
        });

        if !manual {
            let selected = split_units(value);
            if !selected.is_empty() {
                let mut remove = None;
                ui.set_max_width(width);
                ui.horizontal_wrapped(|ui| {
                    for (index, item) in selected.iter().enumerate() {
                        let known = options.iter().find(|option| option.value == *item);
                        // 已选标签显示完整名称，免得只看到“办公室”分不清是哪家的。
                        let fallback = crate::units::identity::label(vocabulary, item);
                        let display = known
                            .map(|option| option.full.as_str())
                            .unwrap_or(&fallback);
                        let known = known.is_some();
                        let button = theme::removable_tag_button(display, !known);
                        let response = ui.add(button);
                        let response = if known {
                            response.on_hover_text("点击移除")
                        } else {
                            response.on_hover_text("该名称不在标准词库中，点击移除")
                        }
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if response.clicked() {
                            remove = Some(index);
                        }
                    }
                });
                if let Some(index) = remove {
                    let mut selected = selected;
                    selected.remove(index);
                    *value = join_units(&sort_by_vocabulary(selected, options));
                    changed = true;
                }
            }
        }
    });
    changed
}

/// 按标准词库中的先后顺序（即单位层级顺序）排列已选项；
/// 词库里没有的旧值保持原有相对顺序排在最后。
pub(crate) fn sort_by_vocabulary(mut units: Vec<String>, options: &[SelectOption]) -> Vec<String> {
    units.sort_by_key(|item| {
        options
            .iter()
            .position(|option| option.value == *item)
            .unwrap_or(usize::MAX)
    });
    units
}

/// 公函收件人：按接收单位（主送 + 抄送）逐个选收件人。
///
/// 导出《传发任务单》时按单位取用：收件人姓名与电话都印在单子上。单位在词库里
/// 只登记了一个人时自动带出他；登记了多人要人来挑，没登记的留白，单子上手写。
/// 每家单位名前标「主送」「抄送」，接收单位清单本来就是两者合并，标出来才不混。
///
/// 返回是否改过。写值走 [`crate::models::sync_receiving_contacts`]：单位清单变了
/// （主送、抄送改了）时，多余的条目被丢弃，新单位补一条空条目。
pub(crate) fn receiving_contacts_editor(
    ui: &mut egui::Ui,
    profile: &mut crate::models::TemplateProfile,
    units: &[String],
    vocabulary: &[VocabularyEntry],
    index: &VocabularyIndex,
    external_names: bool,
    width: f32,
) -> bool {
    let display = crate::units::UnitDisplay::with_index(vocabulary, index);
    // 先按当前单位清单对齐：单位改了，条目跟着增删。
    let mut entries: Vec<crate::models::ReceivingContact> =
        crate::models::sync_receiving_contacts(profile, units);
    let mut changed = false;
    let name_width = (width * 0.46).max(120.0);
    let recipients = crate::models::split_units(&profile.recipient);
    let copies = crate::models::split_units(&profile.copies_to);
    let role_of = |unit: &str| {
        if recipients.iter().any(|seen| seen.trim() == unit.trim()) {
            "主送"
        } else if copies.iter().any(|seen| seen.trim() == unit.trim()) {
            "抄送"
        } else {
            ""
        }
    };
    ui.vertical(|ui| {
        for entry in entries.iter_mut() {
            let unit_label = display.full_name_for(&entry.unit, external_names);
            let people = display.responsible_people_of(&entry.unit);
            let chosen = entry.name.trim().to_string();
            let selected_text = if chosen.is_empty() {
                "（未选，单子上手写）".to_string()
            } else {
                index.label(vocabulary, &chosen)
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let role = role_of(&entry.unit);
                if !role.is_empty() {
                    ui.label(
                        egui::RichText::new(role)
                            .size(theme::font_sizes::SMALL)
                            .color(if role == "主送" {
                                theme::accent_text()
                            } else {
                                theme::text_muted()
                            }),
                    );
                }
                ui.label(
                    egui::RichText::new(unit_label)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                );
                egui::ComboBox::from_id_salt(format!("recv_contact_{}", entry.unit))
                    .selected_text(selected_text)
                    .width(name_width)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(chosen.is_empty(), "（未选，单子上手写）")
                            .clicked()
                        {
                            entry.name.clear();
                            entry.phone.clear();
                            changed = true;
                            ui.close();
                        }
                        if people.is_empty() {
                            ui.weak("该单位下暂无可选收件人");
                        }
                        for (person, phone) in &people {
                            let label = index.label(vocabulary, person);
                            if ui.selectable_label(chosen == *person, label).clicked() {
                                entry.name = person.clone();
                                entry.phone = phone.clone();
                                changed = true;
                                ui.close();
                            }
                        }
                    });
            });
        }
    });
    if changed {
        profile.receiving_contacts = entries;
        // 选择后立即保存人员及祖先快照；导出不能只依赖表单下一帧再补齐。
        crate::units::identity::capture(profile, vocabulary);
    }
    changed
}

fn person_options(
    contacts: &[(String, String)],
    vocabulary: &[VocabularyEntry],
    index: &VocabularyIndex,
) -> Vec<SelectOption> {
    contacts
        .iter()
        .map(|(key, _)| {
            let label = index.label(vocabulary, key);
            SelectOption {
                value: key.clone(),
                label: label.clone(),
                full: label,
                search_terms: key.clone(),
                parent: String::new(),
                depth: 0,
            }
        })
        .collect()
}

/// 联系人与电话是一组：从词库选人时自动带出绑定电话，电话框只读回显。
/// 带出电话走的是 `element_fields::apply_profile_field`，与 AI 建议采纳同一条写值路径；
/// 手填的人名不查词库、不动电话。
#[allow(clippy::too_many_arguments)]
pub(crate) fn contact_pair(
    ui: &mut egui::Ui,
    profile: &mut crate::models::TemplateProfile,
    kind: crate::models::TemplateKind,
    contacts: &[(String, String)],
    vocabulary: &[VocabularyEntry],
    index: &VocabularyIndex,
    manual_fields: &mut BTreeSet<String>,
    allow_free_text: bool,
    width: f32,
) {
    let names = person_options(contacts, vocabulary, index);
    let manual = manual_fields.contains("contact_person") || names.is_empty();
    ui.vertical(|ui| {
        if single_select(
            ui,
            "contact_person",
            &mut profile.contact_person,
            &names,
            vocabulary,
            manual_fields,
            allow_free_text,
            width,
            "姓名标准写法",
        ) && !manual
        {
            let person = profile.contact_person.clone();
            crate::element_fields::apply_profile_field(
                profile,
                kind,
                crate::element_fields::FieldId::ContactPerson,
                &person,
                vocabulary,
            );
        }
        ui.horizontal(|ui| {
            ui.label("电话");
            if manual {
                ui.add(
                    egui::TextEdit::singleline(&mut profile.contact_phone)
                        .hint_text("座机或手机")
                        .desired_width((width - 40.0).max(110.0)),
                );
            } else if profile.contact_phone.trim().is_empty() {
                ui.colored_label(
                    warn(),
                    if profile.contact_person.trim().is_empty() {
                        "选择联系人后自动带出".to_string()
                    } else {
                        format!(
                            "“{}”在词库中未维护电话",
                            index.display_values(vocabulary, &profile.contact_person)
                        )
                    },
                );
            } else {
                ui.label(profile.contact_phone.as_str())
                    .on_hover_text("电话与联系人在标准词库中绑定，改电话请到“标准词库”页");
            }
        });
    });
}

/// 下拉列表末尾的“临时手填”入口。手填不推荐、也很少用，却曾经在每一行占着
/// 72px 的常驻按钮——把它收进候选项列表末尾：用户翻开下拉、确认里面没有想要的
/// 词条，才会看见这一项，位置正好在“我找不到”的那一刻。
pub(crate) fn manual_entry_item(ui: &mut egui::Ui, id: &str, manual_fields: &mut BTreeSet<String>) {
    ui.separator();
    if ui
        .add(theme::menu_item(
            theme::Icon::PencilLine,
            "词库里没有？临时手填…",
        ))
        .on_hover_text("临时手工输入（不推荐，容易写错名称；正式用法请到“标准词库”页维护）")
        .clicked()
    {
        manual_fields.insert(id.to_string());
        ui.close();
    }
}

/// 手填态下切回下拉选择的窄按钮：只占一个图标的位置。
pub(crate) fn back_to_select_button(
    ui: &mut egui::Ui,
    id: &str,
    manual_fields: &mut BTreeSet<String>,
) {
    if theme::icon_button(ui, theme::Icon::Book, "改回从标准词库选择").clicked() {
        manual_fields.remove(id);
    }
}

/// 用系统默认程序打开文件或文件夹。
pub(crate) fn open_in_os(path: &Path) -> Result<(), String> {
    // 传给外部程序的是绝对路径：以 `-` 开头的相对路径会被当成选项，
    // 绝对路径没有这个歧义。
    let path = std::fs::canonicalize(path).map_err(|error| format!("无法解析路径：{error}"))?;
    #[cfg(target_os = "windows")]
    {
        // explorer 成功时也可能返回非 0 退出码，只看能否启动。
        std::process::Command::new("explorer")
            .arg(&path)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("--")
            .arg(&path)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg("--")
            .arg(&path)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// 打开输出目录：目录不存在就先创建，结果写进状态栏。
/// 设置页与起草页共用；它只依赖配置与状态栏，不需要起草会话。
pub(crate) fn open_output_dir(configured_dir: &str, status: &mut String) {
    let dir = PathBuf::from(configured_dir.trim());
    if dir.as_os_str().is_empty() {
        *status = "尚未设置输出目录。".into();
        return;
    }
    if let Err(error) = std::fs::create_dir_all(&dir) {
        *status = format!("无法创建输出目录：{error}");
        return;
    }
    match open_in_os(&dir) {
        Ok(()) => *status = format!("已打开输出目录 {}。", dir.display()),
        Err(error) => *status = format!("打开输出目录失败：{error}"),
    }
}

/// 在文件管理器中定位并选中文件。
pub(crate) fn reveal_in_os(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // explorer 的 /select 参数不吃常规转义，必须整体作为原始命令行传入；
        // 路径里的引号会把命令行拆开，只能拒绝这种路径。
        let path = std::fs::canonicalize(path).map_err(|error| format!("无法解析路径：{error}"))?;
        let text = path.to_string_lossy();
        if text.contains('"') {
            return Err("路径里有引号，无法在资源管理器中定位".to_string());
        }
        // explorer 成功时也可能返回非 0 退出码，只看能否启动。
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{text}\""))
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let path = std::fs::canonicalize(path).map_err(|error| format!("无法解析路径：{error}"))?;
        std::process::Command::new("open")
            .arg("-R")
            .arg("--")
            .arg(&path)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = path.parent().unwrap_or(path);
        open_in_os(target)
    }
}

/// 一次导出的结果。孤行提示单独拿出来：它是编译实测的产物，只对当时那份正文
/// 有效，正文一改就该作废，所以不能和其他审校提示混在一起长期留着。
#[derive(Debug, Clone, Default)]
pub(crate) struct ExportOutcome {
    pub(crate) files: Vec<PathBuf>,
    pub(crate) warnings: Vec<String>,
    pub(crate) proof_warnings: Vec<ReviewNote>,
    /// 这次是否真的排完版量到了数据。为空的 `proof_warnings` 有两种含义——
    /// “量过，没有孤行”和“压根没排版”，前者该压住粗估提示，后者不该。
    pub(crate) proof_measured: bool,
    /// 导出本身成功但 PDF 排版失败时填这个；走审校抽屉顶部的红色框，
    /// 不与"缺少一级标题"这类样式提示混在一起。
    pub(crate) compile_error: Option<String>,
    /// 公函两类随行单据的份数。状态栏据此把「出了哪些单据」说清楚。
    pub(crate) sheets: crate::export::SheetOutputs,
}

/// 导出全部勾选格式。PDF 由 Typst 在进程内排出；排版失败不阻断导出，记到
/// `compile_error` 上走红色提示框，已写好的 md/docx 照常保留。
#[allow(clippy::too_many_arguments)]
pub(crate) fn export_and_compile(
    output_dir: &Path,
    input: &DraftInput,
    markdown: &str,
    selection: &ExportSelection,
    vocabulary: &[VocabularyEntry],
    fonts: &FontConfig,
    numbering: &NumberingConfig,
    transmit_defaults: &crate::models::TransmitDefaults,
    version_name: Option<&str>,
    mut progress: impl FnMut(&str),
) -> anyhow::Result<ExportOutcome> {
    progress(if selection.pdf {
        "正在生成导出文件，排版 PDF…"
    } else {
        "正在生成导出文件…"
    });
    // 成品用更正后的副本排版；列表末尾整篇判断仍只在保存时做。
    let markdown = &crate::punctuation::normalize_for_preview_text(markdown);
    let display = UnitDisplay::new(vocabulary);
    // 本机字体在排版之前就要落实：文件不在了还来得及退回内置字体。
    let (fonts, mut warnings) = system_fonts::resolve(fonts);
    let mut proof_warnings: Vec<ReviewNote> = Vec::new();
    let mut proof_measured = false;
    let artifacts = export::export_artifacts(
        output_dir,
        input,
        markdown,
        selection,
        &display,
        &fonts,
        numbering,
        version_name,
        transmit_defaults,
    )?;
    let compile_error = artifacts.compile_error;
    let files = artifacts.files;
    if selection.referenced_vocabulary
        && !files.iter().any(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"))
        })
    {
        warnings.push("本稿没有可随附的标准词库引用。".into());
    }
    let sheets = artifacts.sheets;
    if let Some(outcome) = artifacts.typst {
        // 孤行只有排完版才知道：模板在段首段尾留下位置，拼成探针报告。
        if let Some(report) = &outcome.proof {
            proof_measured = true;
            // 研究报告只量标题分页，段末字数仍沿用原来的粗估提示。
            if input.kind.is_research() {
                proof_warnings.extend(crate::validator::estimate_layout_notes(markdown));
            }
            proof_warnings.extend(
                orphan_probe::find_hanging_headings(report)
                    .iter()
                    .map(|metric| orphan_probe::heading_warning(metric, markdown)),
            );
            proof_warnings.extend(orphan_probe::find_orphans(report).iter().map(|metric| {
                let message = orphan_probe::format_warning(metric, markdown);
                // 带上这一段的字节范围，审校面板里点一下就能选中它。
                match export::block_span_for_line(markdown, metric.source_line) {
                    Some(span) => ReviewNote::located(message, span),
                    None => ReviewNote::from(message),
                }
            }));
        }
        warnings.extend(outcome.warnings);
        progress("正在整理导出结果…");
    }
    Ok(ExportOutcome {
        files,
        warnings,
        proof_warnings,
        proof_measured,
        compile_error,
        sheets,
    })
}
