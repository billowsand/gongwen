//! 主题色板（明暗/强调色/纸面家族）与全局颜色存取入口。
//!
//! 由 src/theme.rs 拆分而来：本文件是模块 `theme::palette`，与其它子模块共享
//! `theme` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::models::{PaperMode, ThemeName};
use crate::theme::{CURRENT, CURRENT_PAPER, REVISION, mdex, omarchy, smartisan};
use eframe::egui::Color32;
use std::sync::atomic::Ordering;

/// Markdown 审校区的语法高亮取色。整体保持低饱和，只让结构性符号跳出来。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct MdPalette {
    /// 普通正文。
    pub body: Color32,
    /// `#` 等标记符号。
    pub marker: Color32,
    /// 文档标题 `# `。
    pub title: Color32,
    /// 二级标题 `## `。
    pub heading2: Color32,
    /// 三级标题 `### `。
    pub heading3: Color32,
    /// 四级及以下小标题文字。
    pub heading: Color32,
    /// 加粗内容。
    pub strong: Color32,
    pub strong_bg: Color32,
    /// 列表符号。
    pub bullet: Color32,
    /// 表格竖线。
    pub table_pipe: Color32,
    /// 表格分隔行 `|---|`。
    pub table_rule: Color32,
    /// 表格单元内容。
    pub table_cell: Color32,
    /// HTML 注释、区段标记、`<div>`。
    pub comment: Color32,
    pub comment_bg: Color32,
    /// 待核实占位【…】。
    pub todo: Color32,
    pub todo_bg: Color32,
    /// 行内代码。
    pub code: Color32,
    /// 中文引号内的内容。
    pub quoted: Color32,
    /// 在公文预览里点中的那一块，在源码里对应的底色。
    pub anchor_bg: Color32,
    /// 查找条的普通命中；当前命中仍用更醒目的 `anchor_bg`。
    pub search_bg: Color32,
}

/// 屏幕上的公文纸面家族。
///
/// 纸面只承接界面主题的明暗与冷暖，不直接复制主题的强调色，避免公文看起来
/// 像普通换肤界面。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PaperFamily {
    /// 本色：纯白纸、纯黑字。
    Original,
    /// 宣纸白：低饱和暖白。
    Parchment,
    /// 夜墨蓝：冷深色纸面。
    NightBlue,
    /// 檀黑棕：暖深色纸面。
    Sandalwood,
    /// 灰绿墨纸：MDEX 夜墨专用。
    GreenInk,
}

impl PaperFamily {
    pub(crate) const fn is_dark(self) -> bool {
        matches!(self, Self::NightBlue | Self::Sandalwood | Self::GreenInk)
    }
}

/// 一套完整的界面配色。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    /// 设置页展示的主题名。
    pub label: &'static str,
    /// 是否深色主题。决定 egui 走哪套内建 visuals。
    pub dark: bool,
    /// 「跟随主题」时使用的纸面家族。
    pub(crate) paper_family: PaperFamily,
    /// 用户显式选择「深色纸面」时使用的冷或暖深色家族。
    pub(crate) dark_paper_family: PaperFamily,
    /// 窗口与面板的底色。
    pub canvas: Color32,
    /// 卡片、编辑区等前景纸面。
    pub surface: Color32,
    /// 次级底色：输入框、表头、分组底。
    pub surface_sunk: Color32,
    /// 悬停时的底色。
    pub surface_hover: Color32,
    /// 按下时的底色。
    pub surface_active: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    /// 主文字。
    pub text: Color32,
    /// 次级文字（说明、标签）。
    pub text_soft: Color32,
    /// 弱化文字（提示、占位）。
    pub text_muted: Color32,
    /// 强调色：主按钮、选中态、链接。
    pub accent: Color32,
    /// 主按钮悬停态：比强调色略亮，提示「可点」。
    pub accent_hover: Color32,
    pub accent_active: Color32,
    /// 强调色的淡底，用于选中项背景、行内高亮。
    pub accent_soft: Color32,
    /// 强调色实底（主按钮三态）上的文字与图标。
    pub on_accent: Color32,
    pub warn: Color32,
    pub warn_soft: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub success: Color32,
    /// 成功色的淡底，用于版本对照里新增文字的衬底。
    pub success_soft: Color32,
    pub info: Color32,
    /// Markdown 审校区语法高亮色。
    pub md: MdPalette,
}

impl Theme {
    /// 默认：月白冷底、墨蓝文字、青瓷强调，朱砂只用于风险与待核实项。
    pub(crate) const fn moon_white() -> Self {
        Self {
            label: "月白",
            dark: false,
            paper_family: PaperFamily::Original,
            dark_paper_family: PaperFamily::NightBlue,
            canvas: Color32::from_rgb(0xEA, 0xF2, 0xF4),
            surface: Color32::from_rgb(0xF8, 0xFB, 0xFB),
            surface_sunk: Color32::from_rgb(0xDF, 0xEB, 0xEE),
            surface_hover: Color32::from_rgb(0xD2, 0xE4, 0xE8),
            surface_active: Color32::from_rgb(0xBE, 0xD8, 0xDE),
            border: Color32::from_rgb(0xC2, 0xD5, 0xDA),
            border_strong: Color32::from_rgb(0x91, 0xB1, 0xBA),
            text: Color32::from_rgb(0x10, 0x2D, 0x3A),
            text_soft: Color32::from_rgb(0x36, 0x55, 0x63),
            text_muted: Color32::from_rgb(0x61, 0x7C, 0x87),
            accent: Color32::from_rgb(0x00, 0x74, 0x7A),
            accent_hover: Color32::from_rgb(0x00, 0x7F, 0x86),
            accent_active: Color32::from_rgb(0x00, 0x5C, 0x64),
            accent_soft: Color32::from_rgb(0xD5, 0xEF, 0xF0),
            on_accent: Color32::WHITE,
            warn: Color32::from_rgb(0x86, 0x64, 0x14),
            warn_soft: Color32::from_rgb(0xF7, 0xF0, 0xD9),
            danger: Color32::from_rgb(0xA1, 0x32, 0x2A),
            danger_soft: Color32::from_rgb(0xF9, 0xE4, 0xE2),
            success: Color32::from_rgb(0x23, 0x71, 0x51),
            success_soft: Color32::from_rgb(0xDF, 0xF0, 0xE7),
            info: Color32::from_rgb(0x31, 0x5D, 0x9A),
            md: MdPalette {
                body: Color32::from_rgb(0x17, 0x37, 0x43),
                marker: Color32::from_rgb(0x54, 0x8B, 0x96),
                title: Color32::from_rgb(0x1C, 0x69, 0x73),
                heading2: Color32::from_rgb(0x2D, 0x57, 0xA0),
                heading3: Color32::from_rgb(0x8C, 0x3E, 0x72),
                heading: Color32::from_rgb(0x45, 0x4B, 0x25),
                strong: Color32::from_rgb(0x96, 0x52, 0x0F),
                strong_bg: Color32::from_rgb(0xFB, 0xE7, 0xCE),
                bullet: Color32::from_rgb(0x1D, 0x7D, 0x7E),
                table_pipe: Color32::from_rgb(0x87, 0x93, 0xA1),
                table_rule: Color32::from_rgb(0x68, 0x9A, 0xA1),
                table_cell: Color32::from_rgb(0x29, 0x65, 0x3E),
                comment: Color32::from_rgb(0x50, 0x70, 0x84),
                comment_bg: Color32::from_rgb(0xE6, 0xF0, 0xF2),
                todo: Color32::from_rgb(0xA2, 0x32, 0x2D),
                todo_bg: Color32::from_rgb(0xF9, 0xE4, 0xE2),
                code: Color32::from_rgb(0x6A, 0x3B, 0x8C),
                quoted: Color32::from_rgb(0x59, 0x58, 0x7B),
                anchor_bg: Color32::from_rgb(0xCD, 0xE8, 0xEB),
                search_bg: Color32::from_rgb(0xF2, 0xE6, 0xA7),
            },
        }
    }

    // ── 以下借鉴终端配色方案：先取一整组互相协调的色相（红绿黄蓝品红青），再把
    // 它们分派到强调、语义与 Markdown 各个角色上，而不是只换掉一个强调色。

    /// 北欧：Nord。冷灰蓝打底，饱和度最低，适合整天开着。
    const fn nord() -> Self {
        Self {
            label: "北欧",
            dark: true,
            paper_family: PaperFamily::NightBlue,
            dark_paper_family: PaperFamily::NightBlue,
            canvas: Color32::from_rgb(0x2E, 0x34, 0x40),
            surface: Color32::from_rgb(0x3B, 0x42, 0x52),
            surface_sunk: Color32::from_rgb(0x29, 0x2E, 0x39),
            surface_hover: Color32::from_rgb(0x43, 0x4C, 0x5E),
            surface_active: Color32::from_rgb(0x4C, 0x56, 0x6A),
            border: Color32::from_rgb(0x3F, 0x48, 0x59),
            border_strong: Color32::from_rgb(0x4C, 0x56, 0x6A),
            text: Color32::from_rgb(0xEC, 0xEF, 0xF4),
            text_soft: Color32::from_rgb(0xD8, 0xDE, 0xE9),
            text_muted: Color32::from_rgb(0x7B, 0x87, 0x9C),
            accent: Color32::from_rgb(0x88, 0xC0, 0xD0),
            accent_hover: Color32::from_rgb(0x9B, 0xD0, 0xDE),
            accent_active: Color32::from_rgb(0x6E, 0x92, 0xBD),
            accent_soft: Color32::from_rgb(0x33, 0x41, 0x4F),
            // 浅蓝实底上用深墨，白色只有 2:1；按下态调亮一点，保证三态都在 4.5 以上。
            on_accent: Color32::from_rgb(0x1B, 0x20, 0x29),
            warn: Color32::from_rgb(0xEB, 0xCB, 0x8B),
            warn_soft: Color32::from_rgb(0x3D, 0x3A, 0x2C),
            danger: Color32::from_rgb(0xBF, 0x61, 0x6A),
            danger_soft: Color32::from_rgb(0x3C, 0x2E, 0x33),
            success: Color32::from_rgb(0xA3, 0xBE, 0x8C),
            success_soft: Color32::from_rgb(0x31, 0x3D, 0x30),
            info: Color32::from_rgb(0x81, 0xA1, 0xC1),
            md: MdPalette {
                body: Color32::from_rgb(0xE5, 0xE9, 0xF0),
                marker: Color32::from_rgb(0x7E, 0x8E, 0xA0),
                title: Color32::from_rgb(0x8B, 0xC0, 0xD2),
                heading2: Color32::from_rgb(0xAC, 0xD3, 0xF9),
                heading3: Color32::from_rgb(0xF4, 0x9E, 0xD2),
                heading: Color32::from_rgb(0xC4, 0xC4, 0x5F),
                strong: Color32::from_rgb(0xEB, 0xCB, 0x8C),
                strong_bg: Color32::from_rgb(0x3D, 0x3A, 0x2C),
                bullet: Color32::from_rgb(0x82, 0xA2, 0xC2),
                table_pipe: Color32::from_rgb(0x57, 0x96, 0xA6),
                table_rule: Color32::from_rgb(0x7D, 0x8B, 0xB9),
                table_cell: Color32::from_rgb(0x95, 0xC2, 0x95),
                comment: Color32::from_rgb(0xAD, 0xAC, 0xBB),
                comment_bg: Color32::from_rgb(0x33, 0x3A, 0x49),
                todo: Color32::from_rgb(0xEB, 0xA5, 0x9F),
                todo_bg: Color32::from_rgb(0x3C, 0x2E, 0x33),
                code: Color32::from_rgb(0xE8, 0xC0, 0xEE),
                quoted: Color32::from_rgb(0xBC, 0xB0, 0xE2),
                anchor_bg: Color32::from_rgb(0x3A, 0x4A, 0x5C),
                search_bg: Color32::from_rgb(0x4A, 0x45, 0x2F),
            },
        }
    }

    /// 复古暗：Gruvbox Dark。独立暖色暗色方案，暖褐底 + 橙强调。
    const fn gruvbox_dark() -> Self {
        Self {
            label: "复古暗",
            dark: true,
            paper_family: PaperFamily::Sandalwood,
            dark_paper_family: PaperFamily::Sandalwood,
            canvas: Color32::from_rgb(0x1D, 0x20, 0x21),
            surface: Color32::from_rgb(0x28, 0x28, 0x28),
            surface_sunk: Color32::from_rgb(0x32, 0x30, 0x2F),
            surface_hover: Color32::from_rgb(0x3C, 0x38, 0x36),
            surface_active: Color32::from_rgb(0x50, 0x49, 0x45),
            border: Color32::from_rgb(0x3C, 0x38, 0x36),
            border_strong: Color32::from_rgb(0x50, 0x49, 0x45),
            text: Color32::from_rgb(0xEB, 0xDB, 0xB2),
            text_soft: Color32::from_rgb(0xD5, 0xC4, 0xA1),
            text_muted: Color32::from_rgb(0x92, 0x83, 0x74),
            accent: Color32::from_rgb(0xFE, 0x80, 0x19),
            accent_hover: Color32::from_rgb(0xFF, 0x96, 0x45),
            accent_active: Color32::from_rgb(0xE0, 0x6C, 0x1A),
            accent_soft: Color32::from_rgb(0x3B, 0x2D, 0x1F),
            // 亮橙实底上用深墨；按下态比旧值略亮，避免深墨在 #D65D0E 上掉到 4.2。
            on_accent: Color32::from_rgb(0x1D, 0x20, 0x21),
            warn: Color32::from_rgb(0xFA, 0xBD, 0x2F),
            warn_soft: Color32::from_rgb(0x3C, 0x33, 0x20),
            danger: Color32::from_rgb(0xFB, 0x49, 0x34),
            danger_soft: Color32::from_rgb(0x3C, 0x26, 0x22),
            success: Color32::from_rgb(0xB8, 0xBB, 0x26),
            success_soft: Color32::from_rgb(0x32, 0x34, 0x1C),
            info: Color32::from_rgb(0x83, 0xA5, 0x98),
            md: MdPalette {
                body: Color32::from_rgb(0xEB, 0xDB, 0xB2),
                marker: Color32::from_rgb(0x91, 0x83, 0x74),
                title: Color32::from_rgb(0xE9, 0x9E, 0x49),
                heading2: Color32::from_rgb(0x74, 0xB7, 0xE7),
                heading3: Color32::from_rgb(0xE7, 0xB4, 0xBD),
                heading: Color32::from_rgb(0xB5, 0xC6, 0x43),
                strong: Color32::from_rgb(0xEC, 0xBF, 0x42),
                strong_bg: Color32::from_rgb(0x3B, 0x33, 0x21),
                bullet: Color32::from_rgb(0xC7, 0xAF, 0x38),
                table_pipe: Color32::from_rgb(0x97, 0x65, 0x5E),
                table_rule: Color32::from_rgb(0x85, 0x71, 0x70),
                table_cell: Color32::from_rgb(0x83, 0xC3, 0x83),
                comment: Color32::from_rgb(0x9C, 0x97, 0x89),
                comment_bg: Color32::from_rgb(0x32, 0x30, 0x2F),
                todo: Color32::from_rgb(0xF3, 0x94, 0x8F),
                todo_bg: Color32::from_rgb(0x3C, 0x26, 0x22),
                code: Color32::from_rgb(0xD6, 0x9B, 0xCC),
                quoted: Color32::from_rgb(0xAD, 0xAD, 0xBC),
                anchor_bg: Color32::from_rgb(0x45, 0x3A, 0x25),
                search_bg: Color32::from_rgb(0x4A, 0x42, 0x20),
            },
        }
    }
}

/// 按配置里的主题名取色板；旧主题名在配置反序列化时回退默认主题。
/// 「跟随 Omarchy」还没读到配色（不在 Omarchy 上、读失败）时也回退默认主题。
pub(crate) fn by_name(name: ThemeName) -> Theme {
    match name {
        ThemeName::MoonWhite => Theme::moon_white(),
        ThemeName::Mdex => mdex::palette(),
        ThemeName::Smartisan => smartisan::palette(),
        ThemeName::MdexDark => mdex::dark_palette(),
        ThemeName::Nord => Theme::nord(),
        ThemeName::GruvboxDark => Theme::gruvbox_dark(),
        ThemeName::Omarchy => omarchy::palette().unwrap_or_else(Theme::moon_white),
    }
}

/// 切换并立即生效的当前主题。
pub(crate) fn set_current(name: ThemeName) {
    *CURRENT
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = by_name(name);
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// 测试专用：注入一套派生色板（例如 Omarchy fixture），生产构建不编译。
#[cfg(test)]
pub(crate) fn set_theme_palette_for_test(palette: Theme) {
    *CURRENT
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = palette;
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// 当前主题（字段均为 `Copy`，整体拷出开销可忽略）。
pub(crate) fn current() -> Theme {
    *CURRENT
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 当前纸面显示模式。测试在全局状态跑完后按它还原，免得后续用例换一种排版。
#[cfg(test)]
pub(crate) fn current_paper() -> PaperMode {
    *CURRENT_PAPER
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 切换并立即生效的纸面显示模式。
pub(crate) fn set_current_paper(mode: PaperMode) {
    *CURRENT_PAPER
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = mode;
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// 当前配色版本号，供缓存了颜色的地方做缓存键。
pub(crate) fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// 窗口与面板的底色。
pub(crate) fn canvas() -> Color32 {
    current().canvas
}

/// 卡片、编辑区等前景纸面。
pub(crate) fn surface() -> Color32 {
    current().surface
}

/// 次级底色：输入框、表头、分组底。
pub(crate) fn surface_sunk() -> Color32 {
    current().surface_sunk
}

/// 悬停时的底色。
pub(crate) fn surface_hover() -> Color32 {
    current().surface_hover
}

/// 按下时的底色。
pub(crate) fn surface_active() -> Color32 {
    current().surface_active
}

pub(crate) fn border() -> Color32 {
    current().border
}

pub(crate) fn border_strong() -> Color32 {
    current().border_strong
}

/// 主文字。
pub(crate) fn text() -> Color32 {
    current().text
}

/// 次级文字（说明、标签）。
pub(crate) fn text_soft() -> Color32 {
    current().text_soft
}

/// 弱化文字（提示、占位）。
pub(crate) fn text_muted() -> Color32 {
    current().text_muted
}

/// 强调色：主按钮、选中态、链接。
pub(crate) fn accent() -> Color32 {
    current().accent
}

/// 主按钮悬停态：比强调色略亮，提示「可点」。
pub(crate) fn accent_hover() -> Color32 {
    current().accent_hover
}

pub(crate) fn accent_active() -> Color32 {
    current().accent_active
}

/// 强调色的淡底，用于选中项背景、行内高亮。
pub(crate) fn accent_soft() -> Color32 {
    current().accent_soft
}

pub(crate) fn warn() -> Color32 {
    current().warn
}

pub(crate) fn warn_soft() -> Color32 {
    current().warn_soft
}

pub(crate) fn danger() -> Color32 {
    current().danger
}

pub(crate) fn danger_soft() -> Color32 {
    current().danger_soft
}

pub(crate) fn success() -> Color32 {
    current().success
}

/// 成功色的淡底，用于版本对照里新增文字的衬底。
pub(crate) fn success_soft() -> Color32 {
    current().success_soft
}

pub(crate) fn info() -> Color32 {
    current().info
}

/// Markdown 配色体检：内容角色要彼此拉开距离，结构符号要退居二线但不能看不见，
/// 链接式高亮底色之间也不能糊成一片。
///
/// `strict` 用于六套固定主题：内容角色至少差 8、结构符号离内容至少差 6、所有
/// 高亮底色两两至少差 3。跟随 Omarchy 的主题允许只有灰阶或两三种色相，源色板
/// 本身无法支撑这么严的门槛，使用略低但仍足以目视区分的标准。
#[cfg(test)]
pub(crate) fn markdown_palette_problems(theme: &Theme, strict: bool) -> Vec<String> {
    use crate::theme::md;
    use crate::theme::omarchy::derive::{contrast, delta_e};

    let palette = theme.md;
    let content = [
        ("正文", palette.body),
        ("一级标题", palette.title),
        ("二级标题", palette.heading2),
        ("三级标题", palette.heading3),
        ("小标题", palette.heading),
        ("加粗", palette.strong),
        ("表格内容", palette.table_cell),
        ("行内代码", palette.code),
        ("引文", palette.quoted),
        ("待核实", palette.todo),
    ];
    let structural = [
        ("标记", palette.marker),
        ("列表符号", palette.bullet),
        ("表格竖线", palette.table_pipe),
        ("表格分隔行", palette.table_rule),
        ("注释", palette.comment),
    ];
    let mut problems = Vec::new();
    let content_distance = if strict { 8.0 } else { 6.5 };
    let structural_distance = if strict { 6.0 } else { 4.0 };
    let background_visibility = if strict { 2.0 } else { 1.5 };
    for (index, (left_name, left)) in content.iter().enumerate() {
        for (right_name, right) in content.iter().skip(index + 1) {
            let distance = delta_e(*left, *right);
            if distance < content_distance {
                problems.push(format!(
                    "内容角色 {left_name}/{right_name} 只差 ΔE {distance:.1}"
                ));
            }
        }
        let ratio = contrast(*left, theme.surface);
        if ratio < 4.5 {
            problems.push(format!("{left_name}/卡片 对比度 {ratio:.2} < 4.5"));
        }
    }
    for (ground_name, ground) in [("查找底", palette.search_bg), ("锚点底", palette.anchor_bg)]
    {
        let ratio = contrast(palette.body, ground);
        if ratio < 4.5 {
            problems.push(format!("正文/{ground_name} 对比度 {ratio:.2} < 4.5"));
        }
    }
    for (left_name, left) in structural {
        let ratio = contrast(left, theme.surface);
        if ratio < 3.0 {
            problems.push(format!("{left_name}/卡片 对比度 {ratio:.2} < 3.0"));
        }
        for (content_name, color) in content {
            let distance = delta_e(left, color);
            if distance < structural_distance {
                problems.push(format!(
                    "结构符号 {left_name}/{content_name} 只差 ΔE {distance:.1}"
                ));
            }
        }
    }
    for (index, (left_name, left)) in structural.iter().enumerate() {
        for (right_name, right) in structural.iter().skip(index + 1) {
            let distance = delta_e(*left, *right);
            if distance < 4.0 {
                problems.push(format!(
                    "结构符号 {left_name}/{right_name} 只差 ΔE {distance:.1}"
                ));
            }
        }
    }
    for (label, foreground, background, ground_name) in [
        ("加粗", palette.strong, palette.strong_bg, "加粗底"),
        ("行内代码", palette.code, palette.comment_bg, "注释底"),
        ("待核实", palette.todo, palette.todo_bg, "待核实底"),
        ("注释", palette.comment, palette.comment_bg, "注释底"),
    ] {
        let ratio = contrast(foreground, background);
        if ratio < 4.5 {
            problems.push(format!("{label}/{ground_name} 对比度 {ratio:.2} < 4.5"));
        }
    }
    let backgrounds = [
        ("加粗底", palette.strong_bg),
        ("注释底", palette.comment_bg),
        ("待核实底", palette.todo_bg),
        ("锚点底", palette.anchor_bg),
        ("查找底", palette.search_bg),
        (
            "选区底",
            md::selection_bg_for(palette.anchor_bg, theme.dark),
        ),
    ];
    for (label, background) in backgrounds {
        let distance = delta_e(background, theme.surface);
        if distance < background_visibility {
            problems.push(format!("{label}/卡片 只差 ΔE {distance:.1}"));
        }
    }
    if strict {
        for (index, (left_name, left)) in backgrounds.iter().enumerate() {
            for (right_name, right) in backgrounds.iter().skip(index + 1) {
                let distance = delta_e(*left, *right);
                if distance < 3.0 {
                    problems.push(format!(
                        "高亮底色 {left_name}/{right_name} 只差 ΔE {distance:.1}"
                    ));
                }
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ThemeName;

    #[test]
    fn every_fixed_theme_keeps_markdown_roles_distinct_and_readable() {
        for name in ThemeName::ALL {
            let theme = crate::theme::by_name(name);
            let problems = markdown_palette_problems(&theme, true);
            assert!(problems.is_empty(), "{name:?}: {}", problems.join("；"));
        }
    }

    #[test]
    fn body_text_on_status_soft_backgrounds_meets_45_in_fixed_themes() {
        use crate::theme::omarchy::derive::contrast;
        for name in ThemeName::ALL {
            let theme = crate::theme::by_name(name);
            for (label, bg) in [
                ("accent_soft", theme.accent_soft),
                ("success_soft", theme.success_soft),
                ("warn_soft", theme.warn_soft),
                ("danger_soft", theme.danger_soft),
                ("surface", theme.surface),
                ("surface_sunk", theme.surface_sunk),
            ] {
                let ratio = contrast(theme.text, bg);
                assert!(ratio >= 4.5, "{name:?} theme.text on {label} = {ratio:.2}");
            }
            for (label, bg) in [
                ("surface", theme.surface),
                ("canvas", theme.canvas),
                ("surface_sunk", theme.surface_sunk),
            ] {
                let soft_ratio = contrast(theme.text_soft, bg);
                assert!(
                    soft_ratio >= 4.5,
                    "{name:?} theme.text_soft on {label} = {soft_ratio:.2}"
                );
            }
        }
    }
}
