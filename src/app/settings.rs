//! 设置页：左侧分区主菜单 + 右侧当前分区，平板式的两栏布局。
//!
//! 分区的名字、图标与说明都挂在 [`SettingsSection`] 上，菜单项和右栏标题共用
//! 同一份；新增一个分区只要加一个枚举成员、在 `MENU_GROUPS` 里归组，
//! 再在 `settings_detail_ui` 的 match 里接上画法。
//!
//! 由 src/app.rs 拆分而来：本文件是模块 `app::settings`，与其它子模块共享
//! `app` 根模块的私有可见性（`GongwenApp` 结构体与根模块常量仍在 app.rs 中）。

use super::file_dialog::FileDialogSpec;
use crate::app::GongwenApp;
#[cfg(feature = "ai-workbench")]
use crate::models::ProxyMode;
use crate::models::{
    BoldStyle, DiagramTheme, EditorFontFace, EditorFontPreset, EditorFontSlot, FontRole,
    HeadingNumbering, ListNumbering, PaperMode, ThemeName,
};
use crate::storage;
use crate::system_fonts;
use crate::theme;
use eframe::egui;

/// 左栏主菜单的宽度。容得下最长的分区名「标题与列表编号」加图标和选中底色的
/// 内边距，再宽就只是白占正文的地方。
pub(super) const MENU_WIDTH: f32 = 188.0;
/// 左栏连同沉底面板左右内边距一起占掉的宽度。
pub(super) const MENU_COLUMN_WIDTH: f32 = MENU_WIDTH + 2.0 * MENU_PANEL_MARGIN as f32;
/// 左栏沉底面板的左右内边距。
pub(super) const MENU_PANEL_MARGIN: i8 = 6;
/// 右栏正文的最大宽度。设置项都是「标签 + 控件」的窄表单，铺满超宽屏只会让
/// 标签和控件隔着半个屏幕，反而更难读。
pub(super) const DETAIL_MAX_WIDTH: f32 = 760.0;
/// 底部操作条的高度。操作条只在有未保存改动时出现；出现时两栏先把这块高度让出来，
/// 「保存设置」才不会被内容顶出视区。操作条紧接在两栏之后画，这里多留的高度落在
/// 按钮下方，把它和状态栏隔开。
pub(super) const FOOTER_HEIGHT: f32 = 62.0;
#[derive(Clone, Default)]
struct TransmitTasksEditor {
    edit: Option<TransmitTitleEdit>,
}

#[derive(Clone)]
struct TransmitTitleEdit {
    index: Option<usize>,
    title: String,
    focus: bool,
}

/// 设置页表单行的标签列宽。比起草页的窄标签宽，容得下「单轮送检句数上限」这类
/// 完整的设置项名称，不再被截断成半截。
const SETTING_LABEL_WIDTH: f32 = 132.0;
/// 表单行的行高。标签列按这个高度分配，右边的按钮、下拉框也是这个高度，
/// 标签文字才和控件对在同一条中线上——标签列比控件矮，文字就会贴到行的上沿。
const SETTING_ROW_HEIGHT: f32 = theme::CONTROL_HEIGHT;

/// 设置页的分区：左侧主菜单的一项对应右侧一屏设置项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsSection {
    /// 网络代理（访问模型服务走的通道）。非 AI 版不联网，整个分区不编译。
    #[cfg(feature = "ai-workbench")]
    Network,
    /// 输出与录入（输出目录、编辑器选项）。
    Output,
    /// 界面主题、公文纸面与图表样式。
    #[default]
    Theme,
    /// 界面字体与编译字体。
    Font,
    /// 标题与列表编号样式。
    Numbering,
    /// 导出。
    Export,
    /// 加密传输单（《传发任务单》）的默认填写内容。
    Transmit,
    /// 保存与现场。
    Persistence,
    /// 数据备份与恢复。
    Backup,
    /// 密级与保密期限规则。
    Security,
    /// 应用锁：启动密码、空白系统第二密码与闲置自动锁定。
    Vault,
    /// 网络、外设与窗口防护的环境安全检测。
    Environment,
    /// 输入法（应用内词表查询）。
    Input,
}

/// 左侧主菜单的分组。分组名只是小字标题，不可点击——十几项平铺成一列时，
/// 找一项要从头扫到尾；按「配什么」分成几摞，眼睛一次只在一摞里找。
const MENU_GROUPS: &[(&str, &[SettingsSection])] = &[
    (
        "外观",
        &[
            SettingsSection::Theme,
            SettingsSection::Font,
            SettingsSection::Input,
        ],
    ),
    (
        "公文排版",
        &[SettingsSection::Numbering, SettingsSection::Transmit],
    ),
    (
        "安全",
        &[
            SettingsSection::Vault,
            SettingsSection::Environment,
            SettingsSection::Security,
        ],
    ),
    (
        "文件与现场",
        &[
            SettingsSection::Output,
            SettingsSection::Export,
            SettingsSection::Persistence,
            SettingsSection::Backup,
        ],
    ),
    #[cfg(feature = "ai-workbench")]
    ("网络", &[SettingsSection::Network]),
];

impl SettingsSection {
    /// 左侧主菜单里显示的中文名，同时是右栏的标题。
    pub(crate) fn label(self) -> &'static str {
        match self {
            #[cfg(feature = "ai-workbench")]
            SettingsSection::Network => "网络代理",
            SettingsSection::Output => "输出与录入",
            SettingsSection::Theme => "界面主题",
            SettingsSection::Font => "字体",
            SettingsSection::Numbering => "标题与列表编号",
            SettingsSection::Export => "导出",
            SettingsSection::Transmit => "加密传输单",
            SettingsSection::Persistence => "保存与现场",
            SettingsSection::Backup => "数据备份",
            SettingsSection::Security => "密级规则",
            SettingsSection::Vault => "应用锁",
            SettingsSection::Environment => "外设感知",
            SettingsSection::Input => "输入法",
        }
    }

    /// 菜单项与右栏标题共用的图标。
    fn icon(self) -> theme::Icon {
        match self {
            #[cfg(feature = "ai-workbench")]
            SettingsSection::Network => theme::Icon::Globe,
            SettingsSection::Output => theme::Icon::Folder,
            SettingsSection::Theme => theme::Icon::Palette,
            SettingsSection::Font => theme::Icon::Type,
            SettingsSection::Numbering => theme::Icon::ListOrdered,
            SettingsSection::Export => theme::Icon::FileDown,
            SettingsSection::Transmit => theme::Icon::Send,
            SettingsSection::Persistence => theme::Icon::Save,
            SettingsSection::Backup => theme::Icon::Archive,
            SettingsSection::Security => theme::Icon::Shield,
            SettingsSection::Vault => theme::Icon::Lock,
            SettingsSection::Environment => theme::Icon::Usb,
            SettingsSection::Input => theme::Icon::Keyboard,
        }
    }

    /// 右栏标题下的说明。原先这些话只挂在标题的悬停提示里——没人会去悬停一个
    /// 看起来没有交互的标题，等于没写；这里改成常显的小字。
    fn description(self) -> &'static str {
        match self {
            #[cfg(feature = "ai-workbench")]
            SettingsSection::Network => {
                "配置网络请求使用的代理，支持 HTTP、HTTPS 和 SOCKS。本机地址始终直连。"
            }
            SettingsSection::Output => {
                "PDF 由内置 Typst 引擎在程序里直接排版，公文与研究报告都是，不依赖本机安装任何排版软件。"
            }
            SettingsSection::Theme => {
                "界面配色（默认跟随系统明暗）、界面缩放与屏幕上的纸色，改动立即生效并保存。\
                 导出的公文不受影响，仍按规范为白纸黑字红头。"
            }
            SettingsSection::Font => "界面、Markdown 编辑器与公文编译三处字体分别设置，互不牵连。",
            SettingsSection::Numbering => {
                "各级标题与列表项的编号样式。导出的 PDF、Word 与界面预览统一使用，\
                 保证预览所见即导出所得。"
            }
            SettingsSection::Export => {
                "成品的随行件、加密与存放。起草页点哪种格式就直接导出那一种；同一稿件使用固定目录，同名文件直接替换。"
            }
            SettingsSection::Transmit => {
                "公函导出时随《传发任务单》一同印出的内容：题名（传输任务，留空按密级自动带）、\
                 传字、签批人、时效要求、发后处理、备注与保密负责单位。留空的仍在单子上留白手写。"
            }
            SettingsSection::Persistence => {
                "新建的稿件在第一次真正改动时自动入库；下次启动会恢复本次打开的标签。"
            }
            SettingsSection::Backup => "导出加密 7z 备份。恢复前会自动留底当前数据。",
            SettingsSection::Security => {
                "默认取自《保守国家秘密法》第十五条：绝密级不超过三十年、机密级不超过二十年、\
                 秘密级不超过十年。本单位口径不同的，直接改下面三个上限。"
            }
            SettingsSection::Vault => {
                "启动要输入密码；可另设一个进入空白系统的第二密码。忘记密码无法恢复数据，\
                 闲置超时自动退回锁屏。"
            }
            SettingsSection::Environment => {
                "持续检测移动存储、便携设备、人机接口等外部设备；风险出现时先遮蔽，再保存并锁定。"
            }
            SettingsSection::Input => {
                "词表输入法按编码查找基础表与公文四码词表，维护后立即生效。单击 Shift 切中英。"
            }
        }
    }
}

/// 设置页表单行的标签。固定列宽让同一屏里的控件左边缘对齐；说明挂在标签的
/// 悬停提示上，不额外占行。
pub(super) fn setting_label(ui: &mut egui::Ui, label: &str, tip: Option<&str>) {
    let response = ui.add_sized(
        [SETTING_LABEL_WIDTH, SETTING_ROW_HEIGHT],
        egui::Label::new(label).wrap_mode(egui::TextWrapMode::Extend),
    );
    if let Some(tip) = tip {
        response.on_hover_text(tip.to_owned());
    }
}

/// 一行设置项：左列标签，右列控件。
pub(super) fn setting_row<R>(
    ui: &mut egui::Ui,
    label: &str,
    tip: Option<&str>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.horizontal(|ui| {
        setting_label(ui, label, tip);
        add(ui)
    })
    .inner
}

/// 续行：左列留白，右列接着排。用于挂在某一设置项下面的说明、按钮和统计。
///
/// 内容排在一个**限定了宽度的子 Ui** 里，而不是直接 `horizontal_wrapped` 加空格：
/// 后者换行后会退回整行的左边缘，长说明的第二行就跑到标签列底下，和上一行对不齐。
pub(super) fn setting_continuation<R>(
    ui: &mut egui::Ui,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let indent = SETTING_LABEL_WIDTH + ui.spacing().item_spacing.x;
    let width = (ui.available_width() - indent).max(160.0);
    ui.horizontal(|ui| {
        ui.add_space(indent);
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.0),
            egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true),
            add,
        )
        .inner
    })
    .inner
}

/// 设置页右列的弱化小字：状态、统计、一句话说明。放在 `setting_row` 里时与同一行的
/// 按钮竖直居中（`setting_continuation` 按顶端排，小字会比按钮飘高一截）。
pub(super) fn setting_note(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(
        egui::RichText::new(text)
            .size(theme::font_sizes::SMALL)
            .color(theme::text_muted()),
    )
}

/// 开关行：左列标签，右列复选框。开关和别的控件一样从右列起排，不贴最左边。
fn setting_toggle(
    ui: &mut egui::Ui,
    label: &str,
    tip: Option<&str>,
    value: &mut bool,
    text: &str,
) -> egui::Response {
    setting_row(ui, label, tip, |ui| ui.checkbox(value, text))
}

/// 翻页键在界面上的写法：`"-="` → `"- 与 ="`。
fn page_keys_label(keys: &str) -> String {
    let mut chars = keys.trim().chars();
    match (chars.next(), chars.next()) {
        (Some(up), Some(down)) => format!("{up} 与 {down}"),
        _ => keys.to_owned(),
    }
}

/// 一行文本输入设置项。
///
/// 这里的字段全是接口地址、API Key、代理地址这类只收 ASCII 的值，不走应用内输入法。
/// 一行设置项：左列标签，右列可编辑的单行文本。仅 AI 版的分区用到。
#[cfg(feature = "ai-workbench")]
pub(super) fn setting_field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) {
    setting_row(ui, label, None, |ui| {
        crate::ime::exempt(ui.add(theme::field(value, hint, f32::INFINITY)));
    });
}

/// 分区内的小标题。比右栏大标题低一级，用来把一屏里的设置项再分成几摞；
/// 带 `tip` 时补充说明挂在标题的悬停提示上。
pub(super) fn sub_heading(ui: &mut egui::Ui, text: &str, tip: Option<&str>) {
    ui.add_space(14.0);
    let response = ui.label(egui::RichText::new(text).strong().color(theme::text_soft()));
    if let Some(tip) = tip {
        response.on_hover_text(tip.to_owned());
    }
    ui.add_space(6.0);
}

/// 左栏的一个分区条目。整行可点：平板上的设置菜单点哪儿都能进，
/// 只让文字那几个像素可点是桌面端才有的坏习惯。
pub(super) fn settings_menu_item(
    ui: &mut egui::Ui,
    selected: bool,
    icon: theme::Icon,
    label: &str,
) -> egui::Response {
    let width = ui.available_width();
    ui.add(
        egui::Button::new((
            icon.image().fit_to_exact_size(egui::vec2(16.0, 16.0)),
            label,
            // 末尾放一个可伸张的空原子，图标和文字才会靠左，不会被居中到行中间。
            egui::Atom::grow(),
        ))
        .image_tint_follows_text_color(true)
        .selected(selected)
        .frame_when_inactive(selected)
        .corner_radius(theme::chrome_radius(7))
        .min_size(egui::vec2(width, 30.0)),
    )
}

/// 字体选择行对应的配置槽位：浏览字体文件的结果要写回这里。
#[derive(Clone, Copy)]
enum FontSlot {
    /// 应用界面字体。
    Ui,
    /// 应用内输入法候选窗字体。
    Ime,
    /// Markdown 源码编辑器字体。
    Editor,
    /// 公文版式里的某个角色。
    Role(FontRole),
}

impl FontSlot {
    /// 槽位对应的字体选择。
    fn slot_choice_mut(
        self,
        fonts: &mut crate::models::FontConfig,
    ) -> &mut crate::models::FontChoice {
        match self {
            FontSlot::Ui => &mut fonts.ui_font,
            FontSlot::Ime => &mut fonts.ime_font,
            FontSlot::Editor => &mut fonts.editor_font,
            FontSlot::Role(role) => fonts.choice_mut(role),
        }
    }
}

/// 字体选择行这一帧的结果。
#[derive(Clone, Copy, PartialEq, Eq)]
enum FontRowOutcome {
    /// 这一帧没有要处理的事。
    Idle,
    /// 用户点了「浏览字体文件」，要开文件对话框。
    Browse,
}

/// 一个位置的字体选择行：下拉选本机字体，或浏览一个字体文件。
///
/// `key` 只用于下拉框的 id，`label` 是行标题，`default_label` 是未选择时显示的
/// 完整名称（例如“系统默认（微软雅黑）”或“内置（仿宋）”），`hint` 是悬停说明。
/// 浏览字体文件要开系统对话框，由调用方拿着 `&mut GongwenApp` 去开：这一行自己
/// 够不到应用状态，只能把「用户要浏览字体」这件事报回去。
#[allow(clippy::too_many_arguments)] // Shared form helper; call sites keep these options explicit.
fn font_choice_row(
    ui: &mut egui::Ui,
    key: &str,
    label: &str,
    default_label: &str,
    hint: &str,
    choice: &mut crate::models::FontChoice,
    available: &[system_fonts::SystemFont],
    filter: &mut String,
) -> FontRowOutcome {
    let mut outcome = FontRowOutcome::Idle;
    ui.horizontal(|ui| {
        setting_label(ui, label, None);
        let selected = if choice.is_set() {
            choice.label().to_string()
        } else {
            default_label.to_string()
        };
        // 不用 ComboBox：筛选会让弹层变矮，ComboBox 自带的滚动区卡在矮的高度上长不
        // 回去（见 `theme::dropdown_button`）。
        let button = ui
            .push_id(format!("font_role_{key}"), |ui| {
                ui.add(theme::dropdown_button(selected, 300.0))
            })
            .inner
            .on_hover_text(hint);
        egui::Popup::menu(&button)
            .width(300.0)
            // 弹层顶上有筛选框，不能用默认的 `CloseOnClick`：那条规则把弹层里的
            // **任何**一次点击都当成"选完了"，点进筛选框的那一下就先把弹层关掉，
            // 一个字都打不进去。改成只有点在弹层外面才关，选中字体后再由
            // `ui.close()` 主动关。
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(ui.available_width());
                let search = ui.add(theme::field(filter, "输入字体名筛选", 280.0));
                // 弹层一打开就把光标放进筛选框：本机常有上百支字体，打开下拉多半
                // 就是为了搜，没必要再让人多点一下。只在没有别的控件持有焦点时抢，
                // 否则会跟用户自己点进来的那一下打架。
                if !search.has_focus() && ui.memory(|memory| memory.focused().is_none()) {
                    search.request_focus();
                }
                ui.separator();
                if ui
                    .selectable_label(!choice.is_set(), default_label)
                    .clicked()
                {
                    *choice = crate::models::FontChoice::default();
                    ui.close();
                }
                let mut list = theme::popup_scroll(260.0);
                // 改了筛选词就把列表滚回顶部：上一次停在几百行之下，换词后看到的
                // 是末尾几条，很容易以为"没搜着"。
                if search.changed() {
                    list = list.vertical_scroll_offset(0.0);
                }
                list.show(ui, |ui| {
                    // 字体名不折行：中英文名并列时宁可截断也别把一行拆成两行。
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    let needle = filter.trim().to_lowercase();
                    let mut shown = 0usize;
                    for font in available.iter().filter(|font| {
                        needle.is_empty()
                            || font.display.to_lowercase().contains(&needle)
                            || font.family.to_lowercase().contains(&needle)
                    }) {
                        shown += 1;
                        // 中文名和英文名不一致时两个都显示：写进 TeX 的是英文名。
                        let label = if font.display == font.family {
                            font.family.clone()
                        } else {
                            format!("{}（{}）", font.display, font.family)
                        };
                        let picked = choice.family == font.family;
                        if ui.selectable_label(picked, label).clicked() {
                            *choice = font.to_choice();
                            ui.close();
                        }
                    }
                    if shown == 0 {
                        ui.weak("没有匹配的字体。");
                    }
                });
            });
        if theme::icon_button(ui, theme::Icon::FileUp, "浏览字体文件").clicked() {
            outcome = FontRowOutcome::Browse;
        }
        if choice.is_set()
            && theme::icon_button(ui, theme::Icon::RotateCcw, "恢复默认字体").clicked()
        {
            *choice = crate::models::FontChoice::default();
        }
    });
    if choice.is_set() {
        setting_continuation(ui, |ui| {
            ui.weak(choice.path.clone());
        });
    }
    outcome
}

fn compensated_min_inner_size(old_zoom: f32, new_zoom: f32) -> egui::Vec2 {
    let old = if old_zoom.is_finite() && old_zoom > 0.0 {
        old_zoom
    } else {
        1.0
    };
    let new = if new_zoom.is_finite() && new_zoom > 0.0 {
        new_zoom
    } else {
        1.0
    };
    egui::vec2(760.0 * new / old, 600.0 * new / old)
}

impl GongwenApp {
    /// 切换主题并立即生效：写入配置、刷新全局样式与窗口图标、保存。
    /// 设置页的主题卡片与应用菜单的「外观主题」子菜单共用这一入口。
    ///
    /// 手动点选任何一套配色都意味着「不再跟随系统明暗」；想重新跟随，勾回
    /// 上面的「明暗跟随系统」开关即可。
    ///
    /// 「跟随 Omarchy」每点一次就重读一次 Omarchy 当前主题；平时 Omarchy 换主题
    /// 由后台轮询跟上（见 [`Self::sync_omarchy_theme`]），点一下是手动兜底。
    /// 读失败而手里还有上一份配色时照用上一份。
    pub(crate) fn apply_theme(&mut self, ctx: &egui::Context, name: ThemeName) {
        let omarchy_error = if name == ThemeName::Omarchy {
            match theme::omarchy::refresh() {
                Ok(()) => None,
                Err(error) if theme::omarchy::available() => Some(error),
                Err(error) => {
                    self.status = format!("无法跟随 Omarchy：{error}");
                    return;
                }
            }
        } else {
            None
        };
        self.config.theme = name;
        self.config.theme_follows_system = false;
        self.applied_theme = name;
        self.omarchy_generation = theme::omarchy::generation();
        theme::set_current(name);
        theme::reconfigure_style(ctx);
        self.status = match (&omarchy_error, theme::omarchy::theme_name()) {
            (Some(error), _) => format!("Omarchy 主题重读失败，沿用上一次读到的配色：{error}"),
            (None, Some(omarchy)) if name == ThemeName::Omarchy => {
                format!("界面主题已改为跟随 Omarchy，当前是「{omarchy}」。")
            }
            _ => format!("界面主题已切换为「{}」。", theme::by_name(name).label),
        };
        if let Err(error) = self.save_preference(|c| {
            c.theme = name;
            c.theme_follows_system = false;
        }) {
            self.status = format!("界面主题已在本次生效，但配置保存失败：{error:#}");
        }
    }

    /// 开 / 关「明暗跟随系统」。开启时立刻按当前系统明暗选一套配色；关闭时保留
    /// 屏幕上正在用的那一套，并把它写回手动主题，免得下次启动跳回配置文件里
    /// 上一次手动选的那套。
    pub(crate) fn apply_theme_follow_system(&mut self, ctx: &egui::Context, follow: bool) {
        self.config.theme_follows_system = follow;
        if follow {
            self.sync_system_theme(ctx);
        } else {
            self.config.theme = self.applied_theme;
        }
        self.status = if follow {
            match ctx.system_theme() {
                Some(system) => {
                    let system = if system == egui::Theme::Dark {
                        "深色"
                    } else {
                        "浅色"
                    };
                    format!("界面明暗已改为跟随系统（当前系统为{system}）。")
                }
                None => "界面明暗已改为跟随系统；系统暂未报告明暗，先沿用当前主题。".into(),
            }
        } else {
            format!(
                "界面明暗已改为手动选择：{}。",
                theme::by_name(self.config.theme).label
            )
        };
        let manual_theme = self.config.theme;
        if let Err(error) = self.save_preference(move |c| {
            c.theme_follows_system = follow;
            c.theme = manual_theme;
        }) {
            self.status = format!("界面明暗设置已在本次生效，但配置保存失败：{error:#}");
        }
    }

    /// 系统明暗变了（或刚启动、刚打开跟随开关）时，把界面换到对应明暗的预设。
    ///
    /// 只在采用「跟随系统」时动手，也不写配置——配置里记的是跟随开关和手动
    /// 主题，系统明暗由桌面决定。已经是对应配色时是空操作，每帧调用无开销。
    pub(crate) fn sync_system_theme(&mut self, ctx: &egui::Context) {
        if !self.config.theme_follows_system {
            return;
        }
        let Some(system) = ctx.system_theme() else {
            return;
        };
        let name = theme::follow_system_theme(system == egui::Theme::Dark);
        if self.applied_theme == name {
            return;
        }
        self.applied_theme = name;
        theme::set_current(name);
        theme::reconfigure_style(ctx);
    }

    /// 后台轮询读到 Omarchy 换了主题（版本号变了），且界面正跟随 Omarchy 时重套
    /// 样式并在状态栏说一声。不写配置：配置里记的只是「跟随 Omarchy」。版本号没变
    /// 是空操作，每帧调用无开销。
    pub(crate) fn sync_omarchy_theme(&mut self, ctx: &egui::Context) {
        let generation = theme::omarchy::generation();
        if generation == self.omarchy_generation {
            return;
        }
        self.omarchy_generation = generation;
        if self.applied_theme != ThemeName::Omarchy {
            return;
        }
        theme::set_current(ThemeName::Omarchy);
        theme::reconfigure_style(ctx);
        if let Some(omarchy) = theme::omarchy::theme_name() {
            self.status = format!("Omarchy 换了主题，界面已跟上：「{omarchy}」。");
        }
    }

    /// 切换纸面显示模式并立即生效。只影响屏幕预览，导出结果不变。
    pub(crate) fn apply_paper_mode(&mut self, mode: PaperMode) {
        self.config.paper = mode;
        theme::set_current_paper(mode);
        self.status = format!("公文纸面已切换为「{}」。", mode.label());
        if let Err(error) = self.save_preference(|c| c.paper = mode) {
            self.status = format!("纸面显示已在本次生效，但配置保存失败：{error:#}");
        }
    }

    /// 切换图表样式并立即生效：预览下一帧按新配色重画，导出也跟着换。
    /// 设置页与应用菜单的「图表样式」子菜单共用这一入口。
    pub(crate) fn apply_diagram_theme(&mut self, diagram_theme: DiagramTheme) {
        self.config.diagram_theme = diagram_theme;
        crate::mermaid::set_theme(diagram_theme);
        self.status = format!("图表样式已切换为「{}」。", diagram_theme.label());
        if let Err(error) = self.save_preference(|c| c.diagram_theme = diagram_theme) {
            self.status = format!("图表样式已在本次生效，但配置保存失败：{error:#}");
        }
    }

    /// 调整全局界面缩放并立即生效。下一步重排就按新的 `zoom_factor` 计算；
    /// 保存失败只写状态栏，当前这次缩放仍然有效。
    pub(crate) fn apply_ui_scale(&mut self, ctx: &egui::Context, scale: f32) {
        use crate::models::{UI_SCALE_MAX, UI_SCALE_MIN};
        let scale = if scale.is_finite() {
            scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX)
        } else {
            1.0
        };
        self.config.ui_scale = scale;
        // set_zoom_factor 在下一帧 begin_pass 才写入 options.zoom_factor，而本帧末的
        // MinInnerSize 命令仍按旧 ppp 换算物理像素；先按比例补偿，避免缩放 1.5 后窗口还能
        // 被拖小到 506×400pt，或缩小缩放后仍锁在旧物理最小尺寸。
        let old_zoom = ctx.zoom_factor();
        ctx.set_zoom_factor(scale);
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            compensated_min_inner_size(old_zoom, scale),
        ));
        ctx.request_repaint();
        self.status = format!("界面缩放已调整为 {:.0}%。", scale * 100.0);
        if let Err(error) = self.save_preference(|c| c.ui_scale = scale) {
            self.status = format!("界面缩放已在本次生效，但配置保存失败：{error:#}");
        }
    }

    /// 画一张图表样式卡：白纸上一框、一菱形、一框的缩略流程。「按文种自动」
    /// 左右各画公文与研究报告的实际配色。
    fn diagram_theme_card(&self, ui: &mut egui::Ui, diagram_theme: DiagramTheme) -> egui::Response {
        use crate::mermaid::{Style, palette};
        let selected = diagram_theme == self.config.diagram_theme;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(168.0, 92.0), egui::Sense::click());
        if ui.is_rect_visible(rect) {
            let painter = ui.painter_at(rect);
            // 卡片底恒为白纸：配色是给纸面用的，不随界面明暗变。
            painter.rect_filled(rect, theme::chrome_radius(10), egui::Color32::WHITE);
            let stroke = if selected {
                egui::Stroke::new(2.0, theme::accent())
            } else {
                egui::Stroke::new(1.0, theme::border_strong())
            };
            painter.rect_stroke(
                rect,
                theme::chrome_radius(10),
                stroke,
                egui::StrokeKind::Inside,
            );
            let color = |hex: &str| egui::Color32::from_hex(hex).unwrap_or(egui::Color32::GRAY);
            let sketch = rect
                .shrink2(egui::vec2(12.0, 10.0))
                .with_max_y(rect.top() + 58.0);
            let halves = match diagram_theme {
                DiagramTheme::Auto => vec![
                    (sketch.split_left_right_at_fraction(0.5).0, Style::Official),
                    (sketch.split_left_right_at_fraction(0.5).1, Style::Research),
                ],
                _ => vec![(sketch, Style::Research)],
            };
            for (area, style) in halves {
                let palette = palette(diagram_theme, style);
                let (fill, border, line) = (
                    color(palette.fill),
                    color(palette.stroke),
                    color(palette.line),
                );
                let node = egui::vec2((area.width() * 0.26).min(34.0), 14.0);
                let y = area.center().y;
                let left =
                    egui::Rect::from_center_size(egui::pos2(area.left() + node.x / 2.0, y), node);
                let right =
                    egui::Rect::from_center_size(egui::pos2(area.right() - node.x / 2.0, y), node);
                let center = egui::pos2(area.center().x, y);
                let radius = 13.0_f32.min(area.width() * 0.16);
                let diamond = vec![
                    center + egui::vec2(0.0, -radius),
                    center + egui::vec2(radius, 0.0),
                    center + egui::vec2(0.0, radius),
                    center + egui::vec2(-radius, 0.0),
                ];
                let line_stroke = egui::Stroke::new(1.0, line);
                painter.arrow(
                    egui::pos2(left.right(), y),
                    egui::vec2(center.x - radius - left.right(), 0.0),
                    line_stroke,
                );
                painter.arrow(
                    egui::pos2(center.x + radius, y),
                    egui::vec2(right.left() - center.x - radius, 0.0),
                    line_stroke,
                );
                for node in [left, right] {
                    painter.rect_filled(node, 1.0, fill);
                    painter.rect_stroke(
                        node,
                        1.0,
                        egui::Stroke::new(1.0, border),
                        egui::StrokeKind::Inside,
                    );
                }
                painter.add(egui::Shape::convex_polygon(
                    diamond,
                    color(palette.decision),
                    egui::Stroke::new(1.0, border),
                ));
            }
            painter.text(
                egui::pos2(rect.left() + 12.0, rect.bottom() - 10.0),
                egui::Align2::LEFT_BOTTOM,
                diagram_theme.label(),
                egui::FontId::proportional(14.0),
                egui::Color32::from_rgb(0x22, 0x22, 0x22),
            );
            if selected {
                let galley = painter.layout_no_wrap(
                    "当前".to_owned(),
                    egui::FontId::proportional(12.0),
                    theme::accent(),
                );
                let text_size = galley.size();
                let bottom = rect.bottom() - 10.0;
                let text_left = rect.right() - 12.0 - text_size.x;
                let icon_rect = egui::Rect::from_center_size(
                    egui::pos2(text_left - 4.0 - 6.0, bottom - text_size.y * 0.5),
                    egui::vec2(12.0, 12.0),
                );
                theme::Icon::Check
                    .image_sized(12.0)
                    .tint(theme::accent())
                    .paint_at(ui, icon_rect);
                painter.galley(
                    egui::pos2(text_left, bottom - text_size.y),
                    galley,
                    theme::accent(),
                );
            }
        }
        response.on_hover_text(diagram_theme.hint())
    }

    /// 界面缩放与主题：缩放按预设档位点选；配色默认跟随系统明暗，也可手动
    /// 点选。两者都立即生效并保存。公文纸面单独一项，且只作用于屏幕——导出
    /// 永远是白纸黑字红头。
    pub(crate) fn theme_settings_ui(&mut self, ui: &mut egui::Ui) {
        sub_heading(
            ui,
            "界面缩放",
            Some("整个界面按比例放大或缩小，不影响导出的公文版式。点选常用档位后立即生效并保存。"),
        );
        let mut pending_scale = None;
        let current_scale = self.config.ui_scale;
        setting_row(ui, "缩放比例", None, |ui| {
            let current_percent = (current_scale * 100.0).round() as u32;
            let mut options = crate::models::UI_SCALE_PRESETS.to_vec();
            // 旧配置里可能是 85%、125% 这类手填值：把当前值补进档位，免得界面
            // 上一个按钮都没选中，看起来像设置丢了。
            if !options.contains(&current_percent) {
                options.push(current_percent);
                options.sort_unstable();
            }
            theme::segmented(ui, |ui| {
                for percent in options {
                    let scale = percent as f32 / 100.0;
                    let selected = (current_scale - scale).abs() < 0.001;
                    if ui
                        .selectable_label(selected, format!("{percent}%"))
                        .clicked()
                        && !selected
                    {
                        pending_scale = Some(scale);
                    }
                }
            });
        });
        if let Some(scale) = pending_scale {
            self.apply_ui_scale(ui.ctx(), scale);
        }
        setting_continuation(ui, |ui| {
            ui.weak("高分屏上字太小或窗口装不下两栏时，先调这里。");
        });

        sub_heading(ui, "界面主题", None);
        ui.label(
            egui::RichText::new(
                "配色预设与「明暗跟随系统」在窗口右上角的换肤按钮里切换，点选立即生效并保存。",
            )
            .size(theme::font_sizes::SMALL)
            .color(theme::text_muted()),
        );

        sub_heading(
            ui,
            "公文纸面",
            Some(
                "只改屏幕上预览的纸色，方便深色主题下长时间盯屏。导出的 DOCX 与 PDF 一律仍是白纸黑字红头，不受此项影响。",
            ),
        );
        ui.horizontal_wrapped(|ui| {
            for mode in PaperMode::ALL {
                let selected = mode == self.config.paper;
                if ui
                    .add(theme::menu_selectable_item(selected, mode.label()))
                    .on_hover_text(match mode {
                        PaperMode::Follow => "按主题冷暖与明暗匹配克制的公文纸色",
                        PaperMode::Light => "始终白纸黑字，与打印稿一致",
                        PaperMode::Dark => "始终深色纸，长时间盯屏更省眼",
                    })
                    .clicked()
                    && !selected
                {
                    self.apply_paper_mode(mode);
                }
            }
        });

        sub_heading(
            ui,
            "图表样式",
            Some(
                "Mermaid 图表的配色与线型，预览与导出的 Word、PDF 一致。覆盖流程（泳道）、序列、甘特、饼、时间线五种图。字体与字号随文种：公文用仿宋小四，研究报告用黑体五号；刻度与标签同号，超大图会提示调整布局。",
            ),
        );
        let mut pending = None;
        ui.horizontal_wrapped(|ui| {
            for diagram_theme in DiagramTheme::ALL {
                if self.diagram_theme_card(ui, diagram_theme).clicked()
                    && self.config.diagram_theme != diagram_theme
                {
                    pending = Some(diagram_theme);
                }
            }
        });
        if let Some(diagram_theme) = pending {
            self.apply_diagram_theme(diagram_theme);
        }
    }

    /// 打开字体文件对话框：用户挑完把字体写回对应槽位，挑到不支持的文件就提示一句。
    fn browse_font_file(&mut self, ctx: &egui::Context, slot: FontSlot, label: &str) {
        let ctx = ctx.clone();
        let label = label.to_string();
        self.request_file(
            FileDialogSpec::pick_file().filter("字体文件", system_fonts::SUPPORTED_EXTENSIONS),
            move |app, path| {
                let Some(path) = path else {
                    return;
                };
                match system_fonts::read_font(&path) {
                    Some(font) => {
                        *slot.slot_choice_mut(&mut app.config.fonts) = font.to_choice();
                        theme::configure_fonts(&ctx, &app.config.fonts);
                    }
                    None => {
                        app.status = format!(
                            "无法把「{}」用作{label}：只支持 ttf 与 otf，字体集合（ttc）需要额外指定字面序号，暂不支持。",
                            path.display(),
                        );
                    }
                }
            },
        );
    }

    /// 字体设置：界面与 Markdown 源码编辑器字体可分别个性化，五个编译位置也可分别换成本机字体。
    pub(crate) fn font_settings_ui(&mut self, ui: &mut egui::Ui) {
        // 界面字体和编译字体共用本机字体列表；进入字体设置后只扫描一次。
        if !self.system_fonts_scanned && !self.system_fonts_busy {
            self.start_system_font_scan(ui.ctx());
        }
        let before = self.config.fonts.clone();

        sub_heading(
            ui,
            "界面与编辑器",
            Some(
                "应用窗口、菜单与列表使用的字体。Windows 默认使用微软雅黑，Linux 默认使用 Noto Sans SC；可在此选择其他本机字体，字体文件失效时自动回退系统默认。",
            ),
        );
        let default_ui_label = format!("系统默认（{}）", theme::default_ui_font_label());
        let outcome = {
            let filter = self.font_filter.entry("ui").or_default();
            font_choice_row(
                ui,
                "ui",
                "界面字体",
                &default_ui_label,
                "只影响应用窗口、菜单与列表，不影响公文预览和导出字体",
                &mut self.config.fonts.ui_font,
                &self.system_fonts,
                filter,
            )
        };
        if outcome == FontRowOutcome::Browse {
            self.browse_font_file(ui.ctx(), FontSlot::Ui, "界面字体");
        }
        let outcome = {
            let filter = self.font_filter.entry("ime").or_default();
            font_choice_row(
                ui,
                "ime",
                "输入法字体",
                "跟随界面字体",
                "应用内输入法候选窗使用的字体，包含候选字词、编码与提示",
                &mut self.config.fonts.ime_font,
                &self.system_fonts,
                filter,
            )
        };
        if outcome == FontRowOutcome::Browse {
            self.browse_font_file(ui.ctx(), FontSlot::Ime, "输入法字体");
        }
        // Markdown 源码编辑器单独一项：留空即跟随界面字体。
        let outcome = {
            let filter = self.font_filter.entry("editor").or_default();
            font_choice_row(
                ui,
                "editor",
                "编辑器字体",
                "跟随界面字体",
                "只影响 Markdown 源码编辑模式的字体，不影响界面、公文预览和导出字体",
                &mut self.config.fonts.editor_font,
                &self.system_fonts,
                filter,
            )
        };
        if outcome == FontRowOutcome::Browse {
            self.browse_font_file(ui.ctx(), FontSlot::Editor, "编辑器字体");
        }
        // 字号紧挨着字体：同一件事（编辑器看着舒不舒服）不该拆到两个分区里找。
        setting_row(ui, "编辑器字号", None, |ui| {
            ui.add(
                egui::DragValue::new(&mut self.config.editor_font_size)
                    .range(
                        crate::models::EDITOR_FONT_SIZE_MIN..=crate::models::EDITOR_FONT_SIZE_MAX,
                    )
                    .speed(0.1)
                    .suffix(" px"),
            )
            .on_hover_text(
                "Markdown 源码编辑器的字号；编辑器里也可用 Ctrl+滚轮或 Ctrl± 调整，Ctrl+0 复位",
            );
        });
        setting_continuation(ui, |ui| {
            if ui
                .add_enabled(
                    !self.system_fonts_busy,
                    theme::icon_text_button(theme::Icon::Refresh, "重新扫描本机字体"),
                )
                .clicked()
            {
                self.start_system_font_scan(ui.ctx());
            }
            if self.system_fonts_busy {
                ui.weak("正在扫描…");
            } else {
                ui.weak(format!("已收录 {} 个字体", self.system_fonts.len()));
            }
        });

        self.editor_font_scheme_ui(ui);

        sub_heading(
            ui,
            "公文编译字体",
            Some(
                "默认使用随应用分发的内置字体：标题方正小标宋、一级标题方正黑体、二级标题方正楷体、正文方正仿宋、页码方正书宋，全部覆盖 GBK；西文与数字保持国标字面：仿宋、楷体是合成字体，非汉字取仿宋_GB2312 / 楷体_GB2312；页码数字用宋体字面（随包拉丁子集）。改用本机字体后，排版 PDF 时按文件加载所选字体。只列出 ttf 与 otf。字体集合（ttc，例如 simsun.ttc）一个文件里装着多个字面，按文件加载必须额外指定是哪一个，因此不在可选范围内。研究报告的字体固定，不受这里影响。",
            ),
        );
        ui.checkbox(&mut self.config.fonts.use_system_fonts, "使用本机字体编译")
            .on_hover_text(
                "不勾选时下面的选择仍然保留，只是不生效，方便和内置版式来回对照；\
                 加粗排法与兜底字体两项例外，它们不受这个开关约束",
            );

        // 加粗排法不受上面的本机字体开关约束：它决定的是「怎么加粗」，
        // 预览、Word 与 TeX 三端同时生效。
        ui.add_space(8.0);
        setting_row(ui, "加粗文字", None, |ui| {
            for style in BoldStyle::ALL {
                ui.selectable_value(&mut self.config.fonts.bold_style, style, style.label())
                    .on_hover_text(style.hint());
            }
        });

        // 兜底字体不受上面的本机字体开关约束：它只在别的字体排不出某个字时顶上，
        // 关掉不会换回另一种版式，只会让生僻字重新从纸面上消失。
        ui.add_space(4.0);
        {
            let role = FontRole::Fallback;
            let outcome = {
                let filter = self.font_filter.entry(role.key()).or_default();
                font_choice_row(
                    ui,
                    role.key(),
                    role.label(),
                    &format!("内置（{}）", role.bundled_label()),
                    role.hint(),
                    self.config.fonts.choice_mut(role),
                    &self.system_fonts,
                    filter,
                )
            };
            if outcome == FontRowOutcome::Browse {
                self.browse_font_file(ui.ctx(), FontSlot::Role(role), role.label());
            }
        }

        if self.config.fonts.use_system_fonts {
            ui.add_space(4.0);
            for role in FontRole::TYPESETTING {
                let filter = self.font_filter.entry(role.key()).or_default();
                let default_label = format!("内置（{}）", role.bundled_label());
                let outcome = font_choice_row(
                    ui,
                    role.key(),
                    role.label(),
                    &default_label,
                    role.hint(),
                    self.config.fonts.choice_mut(role),
                    &self.system_fonts,
                    filter,
                );
                if outcome == FontRowOutcome::Browse {
                    self.browse_font_file(ui.ctx(), FontSlot::Role(role), role.label());
                }
            }
        }

        if self.config.fonts != before {
            // 预览也跟着换，否则屏幕上的版式和编译出来的 PDF 对不上。
            theme::configure_fonts(ui.ctx(), &self.config.fonts);
        }
    }

    /// 源码编辑器里各处 Markdown 元素分别用哪支字面。
    ///
    /// 设这一项是给不熟悉 Markdown 的人用的：`#` 换成小标宋、`##` 换成黑体之后，
    /// 源码里看到的层级就是成稿上的层级，不必再在脑子里把标记换算成版式。默认
    /// 仍是六处全用编辑器字体，老用户什么都不会变。
    fn editor_font_scheme_ui(&mut self, ui: &mut egui::Ui) {
        sub_heading(
            ui,
            "源码编辑器的 Markdown 字面",
            Some(
                "只改 Markdown 源码模式里的字面，字号、行距与导出结果都不受影响；\
                 公文字面与预览、导出同源，选了仿宋就是预览里那支仿宋。",
            ),
        );
        setting_row(
            ui,
            "模板",
            Some("挑一套就够用，也可以在下面逐项改"),
            |ui| {
                let current = EditorFontPreset::matching(&self.config.editor_fonts);
                for preset in EditorFontPreset::ALL {
                    let selected = current == Some(preset);
                    if ui
                        .add(theme::menu_selectable_item(selected, preset.label()))
                        .on_hover_text(preset.hint())
                        .clicked()
                        && !selected
                    {
                        self.config.editor_fonts = preset.scheme();
                    }
                }
                if current.is_none() {
                    ui.weak("自定义");
                }
            },
        );
        for slot in EditorFontSlot::ALL {
            setting_row(ui, slot.label(), Some(slot.hint()), |ui| {
                let face = self.config.editor_fonts.face_mut(slot);
                egui::ComboBox::from_id_salt(format!("editor_font_slot_{slot:?}"))
                    .selected_text(face.label())
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for option in EditorFontFace::ALL {
                            ui.selectable_value(face, option, option.label());
                        }
                    });
            });
        }
    }

    /// 标题与列表编号：各级标题、段内列表与独立列表分别选择编号样式。
    ///
    /// 选择立即写入配置并在保存时生效；预览与导出的 PDF、Word 共用同一套选择，
    /// 保证所见即所得。
    pub(crate) fn numbering_settings_ui(&mut self, ui: &mut egui::Ui) {
        sub_heading(ui, "标题编号", None);
        for (key, label, style) in [
            (
                "heading1",
                "一级标题（##）",
                &mut self.config.numbering.heading1,
            ),
            (
                "heading2",
                "二级标题（###）",
                &mut self.config.numbering.heading2,
            ),
            (
                "heading3",
                "三级标题（####）",
                &mut self.config.numbering.heading3,
            ),
            (
                "heading4",
                "四级标题（#####）",
                &mut self.config.numbering.heading4,
            ),
        ] {
            setting_row(ui, label, None, |ui| {
                egui::ComboBox::from_id_salt(format!("heading_numbering_{key}"))
                    .selected_text(style.label())
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        for option in HeadingNumbering::ALL {
                            ui.selectable_value(style, option, option.label());
                        }
                    });
            });
        }

        sub_heading(ui, "列表编号", None);
        for (key, label, style) in [
            (
                "list1",
                "段内列表（含独立列表的子项）",
                &mut self.config.numbering.list1,
            ),
            ("list2", "独立列表", &mut self.config.numbering.list2),
        ] {
            setting_row(ui, label, None, |ui| {
                egui::ComboBox::from_id_salt(format!("list_numbering_{key}"))
                    .selected_text(style.label())
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        for option in ListNumbering::ALL {
                            ui.selectable_value(style, option, option.label());
                        }
                    });
            });
        }
        setting_continuation(ui, |ui| {
            ui.weak("会议议程的事项编号固定为“1. 2. 3.”，不受列表编号设置影响。");
        });

        sub_heading(ui, "表格编号", None);
        setting_row(ui, "序号表格分组", None, |ui| {
            egui::ComboBox::from_id_salt("table_group_numbering")
                .selected_text(self.config.numbering.table_group.label())
                .width(240.0)
                .show_ui(ui, |ui| {
                    for option in HeadingNumbering::ALL {
                        ui.selectable_value(
                            &mut self.config.numbering.table_group,
                            option,
                            option.label(),
                        );
                    }
                });
        });
        setting_continuation(ui, |ui| {
            ui.weak("只影响序号表格（表前一行 <!-- [序号表] -->）里分组行的（一）（二）。");
        });
    }

    /// 设置页：左侧分区主菜单 + 右侧当前分区内容的平板式两栏布局，
    /// 底部一条只在有未保存改动时才出现的操作条。
    ///
    /// 两栏的高度先扣掉操作条再分配，是因为**两个滚动区会把父容器吃光**：
    /// 右栏内容一长，`ScrollArea` 就把可用高度全占了，「保存设置」被顶到视区
    /// 之外，改完设置反而找不到保存的地方。操作条不出现时这块高度还给内容区。
    pub(crate) fn settings_ui(&mut self, ui: &mut egui::Ui) {
        // 离开设置页期间，别的入口（顶栏视图偏好、打印偏好、字号快捷键等）也可能把
        // 整份配置写盘；写盘代次变了就说明脏标已过期，不必等用户再点一次保存。
        if self.settings_dirty && storage::save_generation() != self.settings_baseline_generation {
            self.note_config_persisted();
        }
        let show_footer = self.settings_dirty;
        let body_height =
            (ui.available_height() - if show_footer { FOOTER_HEIGHT } else { 0.0 }).max(240.0);
        // 只在还没脏时维护基线：设置页自己改动了配置（或环境策略草稿）才算
        // 「有未保存的改动」，别的页面改配置不该把保存条叫出来。这一帧里已经
        // 落盘的改动（缩放、纸面、图表样式、字体）也不算。
        //
        // 基线只在进页面或配置刚写盘后克隆一次；之后每帧只做比较，不再复制
        // 整份配置（含词库与提供商清单）。写盘会让保存代次变化，下一帧自动重取。
        let generation = storage::save_generation();
        if !self.settings_dirty
            && (self.settings_baseline.is_none() || self.settings_baseline_generation != generation)
        {
            self.settings_baseline = Some((self.config.clone(), self.environment_draft));
            self.settings_baseline_generation = generation;
        }
        let body_width = ui.available_width();
        ui.allocate_ui(egui::vec2(body_width, body_height), |ui| {
            ui.horizontal_top(|ui| {
                // 两栏都要显式换回自上而下的布局：`Frame::show` 沿用父 Ui 的方向，
                // 直接在 horizontal 里画框，框里的菜单会横着排成一条。
                ui.allocate_ui_with_layout(
                    egui::vec2(MENU_COLUMN_WIDTH, body_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.settings_menu_ui(ui),
                );
                ui.add_space(10.0);
                let detail_width = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(detail_width, body_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.settings_detail_ui(ui),
                );
            });
        });
        if !self.settings_dirty
            && storage::save_generation() == generation
            && let Some((config, environment)) = self.settings_baseline.as_ref()
            && (self.config != *config || self.environment_draft != *environment)
        {
            self.settings_dirty = true;
        }
        if show_footer {
            self.settings_footer_ui(ui);
        }
    }

    /// 左栏主菜单：沉底面板上按组竖排的分区列表，整行可点，选中项常显底色。
    fn settings_menu_ui(&mut self, ui: &mut egui::Ui) {
        #[cfg(feature = "ai-workbench")]
        let mut open_ai_page = false;
        egui::Frame::new()
            .fill(theme::surface_sunk())
            .corner_radius(theme::chrome_radius(10))
            .inner_margin(egui::Margin::symmetric(MENU_PANEL_MARGIN, 8))
            .show(ui, |ui| {
                ui.set_width(MENU_WIDTH);
                egui::ScrollArea::vertical()
                    .id_salt("settings_menu_scroll")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        // 模型、技能这些设置搬去了 AI 管理页，老用户会先来这里找，
                        // 在菜单顶上留一条去那边的路。
                        #[cfg(feature = "ai-workbench")]
                        if settings_menu_item(
                            ui,
                            false,
                            theme::Icon::Bot,
                            "AI 设置在「AI 管理」",
                        )
                        .on_hover_text(
                            "模型服务、文字复核、知识库检索、技能、数据接口与风格都已移到 AI 管理页",
                        )
                        .clicked()
                        {
                            open_ai_page = true;
                        }
                        #[cfg(feature = "ai-workbench")]
                        ui.add_space(10.0);
                        for (index, (group, sections)) in MENU_GROUPS.iter().enumerate() {
                            if index > 0 {
                                ui.add_space(10.0);
                            }
                            ui.label(
                                egui::RichText::new(*group)
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_muted()),
                            );
                            ui.add_space(2.0);
                            for section in *sections {
                                let selected = self.settings_section == *section;
                                if settings_menu_item(ui, selected, section.icon(), section.label()).clicked() {
                                    self.settings_section = *section;
                                }
                            }
                        }
                    });
            });
        #[cfg(feature = "ai-workbench")]
        if open_ai_page {
            self.open_page(super::NavPage::AiPrompts);
        }
    }

    /// 右栏：当前分区的标题、说明与设置项。滚动位置按分区各自记忆，
    /// 来回切换不会丢掉看到一半的位置。
    fn settings_detail_ui(&mut self, ui: &mut egui::Ui) {
        let section = self.settings_section;
        theme::card()
            .inner_margin(egui::Margin::symmetric(18, 14))
            .corner_radius(theme::chrome_radius(10))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(format!("settings_scroll_{section:?}"))
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        ui.set_max_width(DETAIL_MAX_WIDTH.min(ui.available_width()));
                        ui.horizontal(|ui| {
                            ui.add(
                                section
                                    .icon()
                                    .image()
                                    .tint(theme::accent())
                                    .fit_to_exact_size(egui::vec2(20.0, 20.0)),
                            );
                            let heading = ui.heading(section.label());
                            if section == SettingsSection::Backup {
                                heading.on_hover_text(section.description());
                            }
                        });
                        if !matches!(section, SettingsSection::Export | SettingsSection::Backup) {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(section.description())
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_muted()),
                            );
                        }
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(8.0);
                        match section {
                            #[cfg(feature = "ai-workbench")]
                            SettingsSection::Network => self.network_section_ui(ui),
                            SettingsSection::Output => self.output_section_ui(ui),
                            SettingsSection::Theme => self.theme_settings_ui(ui),
                            SettingsSection::Font => self.font_settings_ui(ui),
                            SettingsSection::Numbering => self.numbering_settings_ui(ui),
                            SettingsSection::Export => self.export_section_ui(ui),
                            SettingsSection::Transmit => self.transmit_section_ui(ui),
                            SettingsSection::Persistence => self.persistence_section_ui(ui),
                            SettingsSection::Backup => self.backup_section_ui(ui),
                            SettingsSection::Security => self.security_section_ui(ui),
                            SettingsSection::Vault => self.vault_section_ui(ui),
                            SettingsSection::Environment => self.environment_section_ui(ui),
                            SettingsSection::Input => self.ime_section_ui(ui),
                        }
                        ui.add_space(8.0);
                    });
            });
    }

    /// 底部操作条：只在有未保存改动时出现，出现时无论在哪个分区保存都在同一个位置。
    fn settings_footer_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            // 与右侧设置卡片的内边距一致，避免按钮贴着窗口左边缘。
            ui.add_space(18.0);
            if theme::primary_icon_button(ui, theme::Icon::Save, "保存设置").clicked() {
                self.save_environment_requested = true;
            }
            ui.add_space(8.0);
            ui.weak("主题、纸面与字体改完立即生效；其余各项要保存后才写入配置文件。");
        });
    }

    /// 网络代理分区：直连 / 跟随系统 / 自定义代理。非 AI 版没有网络请求，分区不编译。
    ///
    /// 改动每帧同步给 [`crate::net`]，不必保存就能点「测试连接」验证。
    #[cfg(feature = "ai-workbench")]
    fn network_section_ui(&mut self, ui: &mut egui::Ui) {
        let proxy = &mut self.config.proxy;
        sub_heading(ui, "通道", None);
        setting_row(ui, "连接方式", None, |ui| {
            for mode in ProxyMode::ALL {
                let tip = match mode {
                    ProxyMode::Direct => "不走任何代理，连环境变量里设的也不认",
                    ProxyMode::System => {
                        "先看 HTTPS_PROXY / HTTP_PROXY / ALL_PROXY 环境变量，没设再读 Windows「设置 → 网络和 Internet → 代理」里的手动代理。不支持 PAC 自动配置脚本"
                    }
                    ProxyMode::Custom => "用下面填的代理地址",
                };
                ui.radio_value(&mut proxy.mode, mode, mode.label())
                    .on_hover_text(tip);
            }
        });
        if proxy.mode == ProxyMode::Custom {
            setting_field(
                ui,
                "代理地址",
                &mut proxy.url,
                "http://127.0.0.1:7890 或 socks5h://127.0.0.1:1080",
            );
            setting_continuation(ui, |ui| {
                match crate::net::parse_proxy_url(&proxy.url) {
                Ok(_) => ui.label(
                    egui::RichText::new(
                        "协议可用 http、https、socks4、socks4a、socks5、socks5h；没写协议按 http。需要认证时写成 socks5://用户名:密码@主机:端口。socks5h 由代理端解析域名，本机 DNS 不可靠时用它。",
                    )
                    .size(theme::font_sizes::SMALL)
                    .color(theme::text_muted()),
                ),
                Err(error) => ui.label(
                    egui::RichText::new(format!("{error:#}"))
                        .size(theme::font_sizes::SMALL)
                        .color(theme::danger()),
                ),
            }
            });
            setting_row(
                ui,
                "不走代理",
                Some("逗号分隔。域名含其子域，也可以写 IP 或网段，如 intranet.gov.cn, 10.0.0.0/8"),
                |ui| {
                    ui.add(theme::field(
                        &mut proxy.bypass,
                        "如 intranet.gov.cn, 10.0.0.0/8",
                        f32::INFINITY,
                    ));
                },
            );
        }

        #[cfg(feature = "ai-workbench")]
        sub_heading(ui, "验证", None);
        #[cfg(feature = "ai-workbench")]
        setting_row(ui, "写作模型", None, |ui| {
            if ui
                .add_enabled(
                    !self.busy,
                    theme::icon_text_button(theme::Icon::PlugZap, "测试连接"),
                )
                .on_hover_text(
                    "按当前的代理设置访问写作模型所属的提供商（「AI 管理 → 模型服务商管理」），读取模型列表",
                )
                .clicked()
            {
                let pid = self.config.pi_model.provider_id.clone();
                if pid.is_empty() {
                    self.start_all_provider_probes(ui.ctx());
                } else {
                    self.start_provider_probe(&pid, ui.ctx());
                }
            }
        });

        sub_heading(
            ui,
            "更新检查",
            Some("关于窗里的「检查更新」按这个地址读取最新发布；只在点击时请求一次。"),
        );
        setting_field(
            ui,
            "更新检查地址",
            &mut self.config.update_check_url,
            crate::update_check::DEFAULT_UPDATE_CHECK_URL,
        );
        setting_continuation(ui, |ui| {
            ui.weak("内网可改成镜像地址；留空则检查时提示未配置。");
        });
    }

    /// 打开输出目录（设置页入口）。只依赖配置与状态栏，不借起草会话。
    pub(crate) fn open_output_dir(&mut self) {
        super::widgets::open_output_dir(&self.config.output_dir, &mut self.status);
    }

    /// 输出与录入分区：输出目录、字段录入方式与编辑器选项。
    fn output_section_ui(&mut self, ui: &mut egui::Ui) {
        setting_row(ui, "输出目录", None, |ui| {
            ui.text_edit_singleline(&mut self.config.output_dir);
            if theme::icon_button(ui, theme::Icon::Folder, "选择输出目录").clicked() {
                self.request_file(FileDialogSpec::pick_folder(), |app, path| {
                    let Some(path) = path else {
                        return;
                    };
                    app.config.output_dir = path.display().to_string();
                });
            }
            if theme::icon_button(ui, theme::Icon::FolderOpen, "打开输出目录").clicked() {
                // 设置页没有起草会话，不能借 draft_page（空列表会越界崩溃）。
                self.open_output_dir();
            }
        });

        sub_heading(ui, "录入与编辑器", None);
        ui.checkbox(
            &mut self.config.allow_free_text,
            "允许在标准词库之外手工填写单位、联系人等字段",
        )
        .on_hover_text("取消勾选后，起草页这些字段只能从词库中选，杜绝临时手写造成的名称错误");
        ui.checkbox(
            &mut self.config.show_editor_line_numbers,
            "Markdown 源码模式显示行号",
        )
        .on_hover_text("行号只用于定位，不会写入稿件或导出文件");
        ui.checkbox(
            &mut self.config.show_source_outline,
            "Markdown 源码模式显示标题目录",
        )
        .on_hover_text("目录与预览使用相同的标题和编号；点标题跳转，点箭头收放下级");
        ui.checkbox(
            &mut self.config.show_source_minimap,
            "Markdown 源码模式显示右侧缩略图",
        )
        .on_hover_text("缩略图可用滚轮浏览长稿；点击或拖动可快速定位");
        ui.checkbox(
            &mut self.config.show_preview_navigator,
            "公文预览与对照模式显示右缘导航刻度",
        )
        .on_hover_text(
            "刻度一条一个标题，当前所在那条高亮；鼠标靠近右缘展开成标题列表，点一条跳到那一节",
        );
        ui.checkbox(
            &mut self.config.show_preview_line_numbers,
            "公文预览在左页边给正文标行号",
        )
        .on_hover_text(
            "投屏对稿时用：号码只标正文这些改得动的行，红头、主送、落款、版记不编号；\
             点一下号码把光标带到那一行。行号只在屏幕上，不会写进稿件或导出文件",
        );
        ui.add_space(4.0);
        ui.weak("这几项也能从起草页状态栏右端的「源码显示」与倍率入口随时切换，改哪边都立即记住。");
        ui.weak("编辑器的字体与字号在「字体」一节设置。");
    }

    fn transmit_tasks_editor(&mut self, ui: &mut egui::Ui) {
        let state_id = ui.make_persistent_id("transmit_tasks_editor");
        let open = ui
            .add(theme::icon_text_button(theme::Icon::List, "管理题名…"))
            .clicked();
        let ctx = ui.ctx();
        let mut editor = ctx.data_mut(|data| data.get_temp::<TransmitTasksEditor>(state_id));
        if open {
            editor = Some(TransmitTasksEditor::default());
        }
        let Some(mut editor) = editor else {
            return;
        };
        let width = (ctx.content_rect().width() - 48.0).clamp(240.0, 420.0);
        let list_height = (ctx.content_rect().height() * 0.4).min(280.0);
        let edit_id = state_id.with("title");
        let tasks = &mut self.config.transmit_tasks;
        let default = &mut self.config.transmit_defaults.task;
        let response = crate::modal::dialog(
            ctx,
            state_id,
            "管理传输题名",
            width,
            crate::modal::Dismiss::EscOnly,
            |ui| {
                egui::ScrollArea::vertical()
                    .max_height(list_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if tasks.is_empty() {
                            ui.weak("暂无自定义题名");
                        }
                        let mut remove = None;
                        for (index, task) in tasks.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.add_enabled_ui(editor.edit.is_none(), |ui| {
                                    if theme::icon_button(ui, theme::Icon::Edit, "编辑题名")
                                        .clicked()
                                    {
                                        editor.edit = Some(TransmitTitleEdit {
                                            index: Some(index),
                                            title: task.clone(),
                                            focus: true,
                                        });
                                    }
                                    if theme::danger_icon_button(ui, theme::Icon::Trash, "删除题名")
                                        .clicked()
                                    {
                                        remove = Some(index);
                                    }
                                });
                                ui.add(egui::Label::new(task).truncate())
                                    .on_hover_text(task);
                            });
                        }
                        if let Some(index) = remove {
                            let removed = tasks.remove(index);
                            if default.trim() == removed.trim()
                                && !tasks.iter().any(|task| task.trim() == removed.trim())
                            {
                                default.clear();
                            }
                        }
                    });

                if let Some(edit) = &mut editor.edit {
                    let (save, cancel) = ui
                        .horizontal_wrapped(|ui| {
                            let input = ui.add(
                                egui::TextEdit::singleline(&mut edit.title)
                                    .id(edit_id)
                                    .hint_text("输入传发任务单题名")
                                    .desired_width((width - 116.0).max(120.0)),
                            );
                            if std::mem::take(&mut edit.focus) {
                                input.request_focus();
                            }
                            let title = edit.title.trim();
                            let duplicate = tasks.iter().enumerate().any(|(index, task)| {
                                Some(index) != edit.index && task.trim() == title
                            });
                            let can_save = !title.is_empty() && !duplicate;
                            let save = ui
                                .add_enabled(can_save, egui::Button::new("保存"))
                                .on_disabled_hover_text(if duplicate {
                                    "已有同名题名"
                                } else {
                                    "请输入题名"
                                })
                                .clicked()
                                || (can_save
                                    && input.lost_focus()
                                    && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                            (save, ui.button("取消").clicked())
                        })
                        .inner;
                    if save {
                        let title = edit.title.trim().to_owned();
                        if let Some(index) = edit.index {
                            if default.trim() == tasks[index].trim() {
                                default.clone_from(&title);
                            }
                            tasks[index] = title;
                        } else {
                            tasks.push(title);
                        }
                    }
                    if save || cancel {
                        editor.edit = None;
                    }
                    false
                } else {
                    ui.horizontal(|ui| {
                        if ui
                            .add(theme::icon_text_button(theme::Icon::Plus, "添加题名"))
                            .clicked()
                        {
                            editor.edit = Some(TransmitTitleEdit {
                                index: None,
                                title: String::new(),
                                focus: true,
                            });
                        }
                        ui.button("完成").clicked()
                    })
                    .inner
                }
            },
        );
        ctx.data_mut(|data| {
            if response.dismissed || response.inner {
                data.remove::<TransmitTasksEditor>(state_id);
            } else {
                data.insert_temp(state_id, editor);
            }
        });
    }

    fn export_section_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.checkbox(
            &mut self.config.export.receipt,
            "同时导出签收记录单与传发任务单（仅公函）",
        )
        .on_hover_text(
            "公函勾选后每次导出都出两类随行单据：纸质《公文签收记录单》一份（收件人手写签名），\
             电子《传发任务单》每家接收单位一份（只出 PDF，不用签字）。都与原公函分开成文件；其他文种不生成",
        );
        ui.checkbox(
            &mut self.config.export.referenced_vocabulary,
            "随文附引用词库（Excel）",
        )
        .on_hover_text(
            "另附稿件要素所引用的单位、人员及必要的上级单位。词库可能包含人员电话和简介。",
        );
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        let can_change_export = !self.any_busy()
            && self.export_session.is_none()
            && self.export_quick_risk.is_none()
            && self.export_quick_risk_queue.is_empty()
            && self.inbound_password.is_none()
            && self.pending_file_dialogs.is_empty();
        ui.add_enabled_ui(can_change_export, |ui| {
            self.vault_page.export.ui(ui);
            ui.add_space(8.0);
            let mut changed = false;
            changed |= ui
                .checkbox(
                    &mut self.config.export_policy.allow_plaintext_local,
                    "允许明文导出到本机文件（加密工作区内秘密、机密、绝密文件仍强制加密；普通工作区按明文确认规则处理）",
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut self.config.export_policy.allow_plaintext_media,
                    "允许未加密刻录到光盘 / IS903（关闭后介质刻录只能加密）",
                )
                .changed();
            let policy = self.config.export_policy;
            if changed && let Err(error) = self.save_preference(|c| c.export_policy = policy) {
                self.status = format!("保存明文导出设置失败：{error:#}");
            }
        });
        ui.separator();
        self.vault_page.export_devices.ui(ui, can_change_export);
        self.print_trace_settings_ui(ui);
    }

    /// 加密传输单（《传发任务单》）的默认填写内容。
    ///
    /// 这些内容程序不替人编造，但每次手填一遍太折腾：做成默认配置，导出时照填。
    /// 留空的仍在单子上留白手写——位置要留着，人签字、填号。
    fn transmit_section_ui(&mut self, ui: &mut egui::Ui) {
        sub_heading(ui, "题名", None);
        setting_row(
            ui,
            "传输任务",
            Some(
                "《传发任务单》的题名：说清这次传的是什么任务。留空则按密级自动带（有密级为涉密信息加密，无密级为公开信息明文）。",
            ),
            |ui| {
                let current = self.config.transmit_defaults.task.trim().to_string();
                let shown = if current.is_empty() {
                    "按密级自动".to_string()
                } else {
                    current.clone()
                };
                egui::ComboBox::from_id_salt("transmit_default_task")
                    .selected_text(&shown)
                    .width(240.0)
                    .truncate()
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(current.is_empty(), "按密级自动")
                            .clicked()
                        {
                            self.config.transmit_defaults.task.clear();
                        }
                        for task in &self.config.transmit_tasks {
                            if ui.selectable_label(current == *task, task).clicked() {
                                self.config.transmit_defaults.task = task.clone();
                            }
                        }
                    })
                    .response
                    .on_hover_text(shown);
                self.transmit_tasks_editor(ui);
            },
        );

        let defaults = &mut self.config.transmit_defaults;

        sub_heading(ui, "单据抬头", None);
        setting_row(ui, "传字", None, |ui| {
            crate::ime::exempt(ui.add(theme::field(
                &mut defaults.serial_prefix,
                "如「传」",
                200.0,
            )));
        });
        setting_continuation(ui, |ui| {
            ui.weak("印在右上角「传　　号」里，传字照填、不加方括号，号码留白手写。");
        });

        sub_heading(ui, "签批", None);
        setting_row(ui, "签批人", None, |ui| {
            crate::ime::exempt(ui.add_enabled(
                !defaults.signatory_blank,
                theme::field(&mut defaults.signatory, "如「张三」", 200.0),
            ));
        });
        setting_continuation(ui, |ui| {
            ui.checkbox(&mut defaults.signatory_blank, "留空手签（纸质手签）");
        });
        setting_continuation(ui, |ui| {
            ui.weak("勾上时这一栏留白，由人在单子上签名；取消勾选才印上面填的姓名。");
        });

        sub_heading(ui, "涉密信息要素", None);
        setting_row(ui, "时效要求", None, |ui| {
            crate::ime::exempt(ui.add(theme::field(&mut defaults.urgency, "如「急」", 200.0)));
        });
        setting_continuation(ui, |ui| {
            ui.weak("留空则这一栏留白手写。");
        });
        setting_row(ui, "发后处理", None, |ui| {
            for disposal in crate::models::TransmitDisposal::ALL {
                ui.radio_value(&mut defaults.disposal, disposal, disposal.label())
                    .on_hover_text(match disposal {
                        crate::models::TransmitDisposal::Destroy => "传输后销毁原件",
                        crate::models::TransmitDisposal::Return => "传输后退回原件",
                    });
            }
        });

        sub_heading(ui, "备注与保密", None);
        setting_row(ui, "备注", None, |ui| {
            crate::ime::exempt(
                ui.add(
                    egui::TextEdit::multiline(&mut defaults.remark)
                        .desired_width(f32::INFINITY)
                        .desired_rows(4)
                        .margin(egui::Margin::symmetric(8, 4))
                        .hint_text("可粘多行，印在单子的备注栏；留空则那一栏留白手写"),
                ),
            );
        });
        setting_row(ui, "保密单位", None, |ui| {
            crate::ime::exempt(ui.add(theme::field(
                &mut defaults.security_unit,
                "如「某某市保密局」",
                200.0,
            )));
        });
        setting_continuation(ui, |ui| {
            ui.weak("保密负责单位，印在单子末行；留空则保留模板上的「【保密单位】」字样。");
        });

        setting_continuation(ui, |ui| {
            ui.weak(
                "这些内容对所有公函的传发任务单生效；单据本身在「设置 → 导出」里勾选随文生成。",
            );
        });
    }

    /// 词表输入法设置：查询行为、候选窗与词表维护。
    fn ime_section_ui(&mut self, ui: &mut egui::Ui) {
        let mut enabled = self.ime_settings().enabled;
        let tip = self
            .vault_locked
            .then_some("加密工作区自动启用内置输入法。");
        if setting_row(ui, "启用", tip, |ui| {
            ui.add_enabled(
                !self.vault_locked,
                egui::Checkbox::new(&mut enabled, "应用内词表输入法"),
            )
        })
        .changed()
        {
            self.config.ime.enabled = enabled;
        }
        if let Some(brief) = self.ime.data_brief() {
            setting_note(ui, &brief);
        } else {
            setting_note(ui, "请导入基础词表；未就绪时使用系统输入法");
        }
        setting_toggle(
            ui,
            "全角标点",
            Some("中文模式使用全角标点；顿号键盘上没有半角位，按反斜杠出。"),
            &mut self.config.ime.full_width_punctuation,
            "中文模式使用全角标点",
        );
        setting_toggle(
            ui,
            "四码上屏",
            Some("完整四码只有一个有效候选时自动上屏，单字和词组一致。"),
            &mut self.config.ime.auto_commit,
            "四码唯一候选自动上屏",
        );
        setting_toggle(
            ui,
            "第五码",
            Some("四码后再输入一个字母：先上屏当前候选，再开始下一编码；无码不顶屏。"),
            &mut self.config.ime.fifth_commit,
            "第五码顶屏",
        );
        self.ime_candidates_ui(ui);
        sub_heading(ui, "编码提示", None);
        setting_toggle(
            ui,
            "简码提示",
            Some("候选还有更短的编码时，在词后用小字标出，如「‹vd›」。"),
            &mut self.config.ime.code_hint,
            "标出更短的编码",
        );
        setting_toggle(
            ui,
            "词组提示",
            Some("逐字打出的几个字正好是词表里的词时，在状态栏提示它的编码。"),
            &mut self.config.ime.phrase_hint,
            "逐字打词时提示词组编码",
        );
        setting_toggle(
            ui,
            "逐码提示",
            Some(
                "二、三码时，在精确候选之后列出以它开头的候选，并标出还要打的码；\
                 一码只列编码正好是这一码的字词。空格仍只上屏精确候选，按数字或展开才选得到它们。\
                 两码起按向下、下一页或点候选窗的向下箭头可展开浏览，不打开此项也能用。",
            ),
            &mut self.config.ime.prefix_hint,
            "列出后续编码的候选",
        );
        sub_heading(ui, "词表管理", None);
        setting_note(
            ui,
            "词条增删改、导入导出、检查与修改记录都在「输入法词表」页。\
             公文词表中已接受且编码为四码的词自动加载。",
        );
        ui.horizontal(|ui| {
            if ui.button("打开输入法词表").clicked() {
                self.open_page(super::NavPage::ImeTable);
            }
            if ui.button("立即同步公文词表").clicked() {
                self.sync_lexicon_to_ime(true);
            }
        });
        sub_heading(ui, "按键速查", None);
        setting_note(
            ui,
            "Shift 切中英；空格选择高亮，1–9 选候选；设置的翻页键或 PageUp / PageDown 翻页；Esc 清码；回车原样上屏编码；方向键、退格、Delete 编辑编码；Ctrl+Delete 屏蔽高亮候选；Ctrl+Shift+A 造词（取选区或最近上屏的字），正文右键可加词、查编码；候选上点右键可置顶、调序、屏蔽。全角标点下顿号按反斜杠出。",
        );
    }
    fn ime_candidates_ui(&mut self, ui: &mut egui::Ui) {
        sub_heading(ui, "候选窗", None);
        setting_row(ui, "每页候选", None, |ui| {
            egui::ComboBox::from_id_salt("ime_page_size")
                .selected_text(format!("{} 个", self.config.ime.page_size))
                .show_ui(ui, |ui| {
                    for size in 1..=crate::ime::MAX_PAGE_SIZE {
                        ui.selectable_value(
                            &mut self.config.ime.page_size,
                            size,
                            format!("{size} 个"),
                        );
                    }
                });
        });
        setting_row(ui, "翻页键", None, |ui| {
            egui::ComboBox::from_id_salt("ime_page_keys")
                .selected_text(page_keys_label(&self.config.ime.page_keys))
                .show_ui(ui, |ui| {
                    for keys in crate::ime::PAGE_KEY_OPTIONS {
                        ui.selectable_value(
                            &mut self.config.ime.page_keys,
                            keys.to_string(),
                            page_keys_label(keys),
                        );
                    }
                });
        });
        setting_row(ui, "排列", None, |ui| {
            ui.selectable_value(&mut self.config.ime.candidate_vertical, false, "横排");
            ui.selectable_value(&mut self.config.ime.candidate_vertical, true, "竖排");
        });
        setting_row(
            ui,
            "字号",
            Some("相对正文字号放大，看不清候选时调大一档。"),
            |ui| {
                egui::ComboBox::from_id_salt("ime_candidate_font")
                    .selected_text(format!("{}%", self.config.ime.candidate_font_percent))
                    .show_ui(ui, |ui| {
                        for percent in crate::ime::FONT_PERCENT_OPTIONS {
                            ui.selectable_value(
                                &mut self.config.ime.candidate_font_percent,
                                percent,
                                format!("{percent}%"),
                            );
                        }
                    });
            },
        );
    }

    pub(crate) fn sync_lexicon_to_ime(&mut self, announce: bool) {
        let terms = match self.lexicon_store.as_ref() {
            Some(store) => store.export_candidates().unwrap_or_default(),
            None => Vec::new(),
        };
        match self.ime.sync_lexicon(&terms) {
            Ok(written) if announce => {
                self.status = format!("已把 {written} 条词表词交给输入法。");
            }
            Ok(_) => {}
            Err(error) => self.status = format!("同步输入法词库失败：{error:#}"),
        }
    }

    /// 保存与现场分区：自动保存到稿件库的开关与间隔。
    fn persistence_section_ui(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.config.auto_save, "自动保存到稿件库")
            .on_hover_text(
                "按下方设置的间隔以及切换标签、关闭窗口前，把改动静默写回稿件库。
自动保存不会提交版本——版本链什么时候留痕，始终由你决定。",
            );
        let enabled = self.config.auto_save;
        setting_row(ui, "自动保存间隔", None, |ui| {
            ui.add_enabled(
                enabled,
                egui::DragValue::new(&mut self.config.auto_save_interval_secs)
                    .range(
                        crate::models::AUTO_SAVE_INTERVAL_MIN_SECS
                            ..=crate::models::AUTO_SAVE_INTERVAL_MAX_SECS,
                    )
                    .speed(5)
                    .suffix(" 秒"),
            )
            .on_hover_text("范围 30–600 秒，默认 120 秒（2 分钟）；改完立即按新间隔计时");
        });
    }

    /// 密级规则分区：三级密级的保密期限上限与「长期」标注开关。
    fn security_section_ui(&mut self, ui: &mut egui::Ui) {
        setting_row(ui, "秘密级上限（年）", None, |ui| {
            ui.add(
                egui::DragValue::new(&mut self.config.security_rules.secret_max_years)
                    .range(1..=100),
            );
        });
        setting_row(ui, "机密级上限（年）", None, |ui| {
            ui.add(
                egui::DragValue::new(&mut self.config.security_rules.confidential_max_years)
                    .range(1..=100),
            );
        });
        setting_row(ui, "绝密级上限（年）", None, |ui| {
            ui.add(
                egui::DragValue::new(&mut self.config.security_rules.top_secret_max_years)
                    .range(1..=100),
            );
        });
        ui.add_space(6.0);
        ui.checkbox(
            &mut self.config.security_rules.allow_long_term,
            "期限无法确定时允许标注“长期”",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::FontChoice;
    use std::path::PathBuf;

    #[test]
    fn transmit_title_editor_updates_default_and_saves_empty_dictionary() {
        use egui_kittest::kittest::Queryable;

        let mut app = crate::app::management_samples::fixture();
        app.config.transmit_tasks = vec!["原题名".into()];
        app.config.transmit_defaults.task = "原题名".into();
        let mut harness =
            crate::test_support::harness_ui_state(|ui, app| app.transmit_section_ui(ui), app);
        harness.run();
        harness.get_by_label("管理题名…").click();
        harness.run();
        harness.get_by_label("编辑题名").click();
        harness.run();
        harness.key_press(egui::Key::End);
        harness.event(egui::Event::Text("修订".into()));
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().config.transmit_tasks, ["原题名修订"]);
        assert_eq!(harness.state().config.transmit_defaults.task, "原题名修订");

        harness.get_by_label("删除题名").click();
        harness.run();
        assert!(harness.state().config.transmit_defaults.task.is_empty());
        let config = serde_json::to_string(&harness.state().config).unwrap();
        let restored: crate::models::AppConfig = serde_json::from_str(&config).unwrap();
        assert!(restored.transmit_tasks.is_empty());

        harness.get_by_label("添加题名").click();
        harness.run();
        harness.event(egui::Event::Text("新增题名".into()));
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().config.transmit_tasks, ["新增题名"]);
    }

    fn font(family: &str, display: &str) -> system_fonts::SystemFont {
        system_fonts::SystemFont {
            family: family.to_string(),
            display: display.to_string(),
            path: PathBuf::from(format!("C:/Windows/Fonts/{family}.ttf")),
        }
    }

    /// 这一帧画在屏幕上的每段文字，连同它的位置——用来找控件、也用来判断
    /// 弹层还在不在。
    fn texts(output: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) => Some((
                    text.galley.text().to_string(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                )),
                _ => None,
            })
            .collect()
    }

    fn position_of(drawn: &[(String, egui::Rect)], needle: &str) -> Option<egui::Pos2> {
        drawn
            .iter()
            .find(|(text, _)| text.contains(needle))
            .map(|(_, rect)| rect.center())
    }

    fn click_events(at: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ]
    }

    /// 画一帧字体选择行。`events` 是这一帧喂进去的鼠标事件。
    fn frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        choice: &mut FontChoice,
        filter: &mut String,
        fonts: &[system_fonts::SystemFont],
    ) -> Vec<(String, egui::Rect)> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            events,
            ..Default::default()
        };
        let output = crate::test_support::run_ui(ctx, raw, |ui| {
            font_choice_row(
                ui,
                "test",
                "界面字体",
                "系统默认",
                "选一支界面字体",
                choice,
                fonts,
                filter,
            );
        });
        texts(&output)
    }

    /// 字体下拉里的筛选框要能点得进去。
    ///
    /// egui 给 `ComboBox` 的默认关闭策略是 `CloseOnClick`：弹层里**任何**一次
    /// 点击都算"选完了"，点进筛选框的那一下会先把弹层关掉，一个字也打不进去。
    #[test]
    fn clicking_the_font_filter_does_not_close_the_dropdown() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let fonts = [font("Songti", "宋体"), font("Heiti", "黑体")];
        let mut choice = FontChoice::default();
        let mut filter = String::new();

        let closed = frame(&ctx, vec![], &mut choice, &mut filter, &fonts);
        let combo = position_of(&closed, "系统默认").expect("下拉按钮上应当写着当前选择");
        frame(&ctx, click_events(combo), &mut choice, &mut filter, &fonts);
        let opened = frame(&ctx, vec![], &mut choice, &mut filter, &fonts);
        let search = position_of(&opened, "输入字体名筛选").expect("弹层里应当有筛选框");

        // 弹层一开就该能直接打字：光标是自动放进筛选框的。
        frame(
            &ctx,
            vec![egui::Event::Text("Z".into())],
            &mut choice,
            &mut filter,
            &fonts,
        );
        assert_eq!(filter, "Z", "弹层打开后光标应当已经在筛选框里");
        filter.clear();

        frame(&ctx, click_events(search), &mut choice, &mut filter, &fonts);
        let after = frame(&ctx, vec![], &mut choice, &mut filter, &fonts);
        assert!(
            position_of(&after, "输入字体名筛选").is_some(),
            "点一下筛选框不该把弹层关掉"
        );

        // 点进去之后还得真能打字，并且打完字列表按词筛选。
        frame(
            &ctx,
            vec![egui::Event::Text("Songti".into())],
            &mut choice,
            &mut filter,
            &fonts,
        );
        assert_eq!(filter, "Songti", "筛选框要收得到键盘输入");
        let filtered = frame(&ctx, vec![], &mut choice, &mut filter, &fonts);
        assert!(
            position_of(&filtered, "宋体（Songti）").is_some(),
            "命中的字体要留在列表里"
        );
        assert!(
            position_of(&filtered, "黑体（Heiti）").is_none(),
            "没命中的字体要被筛掉"
        );
    }

    /// 选中一支字体后，弹层要自己关掉——改成「点外面才关」之后，这一步得由
    /// `ui.close()` 接管。
    #[test]
    fn picking_a_font_closes_the_dropdown() {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let fonts = [font("Songti", "宋体"), font("Heiti", "黑体")];
        let mut choice = FontChoice::default();
        let mut filter = String::new();

        let closed = frame(&ctx, vec![], &mut choice, &mut filter, &fonts);
        let combo = position_of(&closed, "系统默认").expect("下拉按钮上应当写着当前选择");
        frame(&ctx, click_events(combo), &mut choice, &mut filter, &fonts);
        let opened = frame(&ctx, vec![], &mut choice, &mut filter, &fonts);
        let entry = position_of(&opened, "宋体（Songti）").expect("弹层里应当列出字体");

        frame(&ctx, click_events(entry), &mut choice, &mut filter, &fonts);
        let after = frame(&ctx, vec![], &mut choice, &mut filter, &fonts);
        assert_eq!(choice.family, "Songti", "点中的那支字体要选上");
        assert!(
            position_of(&after, "输入字体名筛选").is_none(),
            "选完字体弹层要关上"
        );
    }

    /// 底部的保存条只在有未保存改动时出现：没改动时那 62px 还给内容区。
    #[test]
    fn save_bar_shows_up_only_after_an_unsaved_change() {
        use egui_kittest::kittest::Queryable;

        // 这个用例会真的走到「即时保存」，配置文件写到临时目录，别碰本机配置。
        let dir = tempfile::tempdir().expect("临时配置目录");
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        let mut app = crate::app::management_samples::fixture();
        app.settings_section = SettingsSection::Output;
        let mut harness = crate::test_support::harness_ui_state(|ui, app| app.settings_ui(ui), app);
        harness.run();
        assert!(!harness.state().settings_dirty, "没改动时不该有未保存标记");
        assert!(
            harness.query_by_label_contains("保存设置").is_none(),
            "没改动时不该出现保存条"
        );

        // 纸面这类「点了立即生效」的入口只保存自己：没别的未保存改动时保存条不出现。
        let original_paper = harness.state().config.paper;
        harness.state_mut().apply_paper_mode(PaperMode::Dark);
        harness.run();
        assert!(
            !harness.state().settings_dirty,
            "只改已即时落盘的纸面不该算未保存"
        );
        assert!(
            harness.query_by_label_contains("保存设置").is_none(),
            "只改纸面时保存条不该出现"
        );

        harness.get_by_label("Markdown 源码模式显示行号").click();
        harness.run();
        assert!(
            harness.state().settings_dirty,
            "改了要保存才生效的设置后要有未保存标记"
        );
        harness.run();
        assert!(
            harness.query_by_label_contains("保存设置").is_some(),
            "有未保存改动时保存条要出现"
        );
        let read_disk = || -> crate::models::AppConfig {
            let path = crate::storage::config_path().unwrap();
            let bytes = crate::vault::read_path(&path, 64 * 1024 * 1024).unwrap();
            serde_json::from_slice(&bytes).unwrap()
        };
        let lines_on_disk_before = read_disk().show_editor_line_numbers;

        // 再切纸面：纸面照常落盘，但不能把未保存的行号设置夹带进磁盘，也不能清掉它的脏标。
        harness.state_mut().apply_paper_mode(PaperMode::Light);
        harness.run();
        let disk_after_paper = read_disk();
        assert_eq!(disk_after_paper.paper, PaperMode::Light, "纸面应立即落盘");
        assert_eq!(
            disk_after_paper.show_editor_line_numbers, lines_on_disk_before,
            "纸面即时保存不得夹带未保存的行号设置"
        );
        assert!(
            harness.state().settings_dirty,
            "行号设置仍未保存，脏标不能被纸面保存清掉"
        );

        // 显式全量保存后才整份落盘并收起保存条（按钮标志由外层宿主消费，这里直接调保存入口）。
        harness.state_mut().save_config().unwrap();
        harness.run();
        assert!(!harness.state().settings_dirty, "显式保存后脏标应清除");
        assert_eq!(
            read_disk().show_editor_line_numbers,
            harness.state().config.show_editor_line_numbers
        );
        harness.state_mut().apply_paper_mode(original_paper);
        crate::storage::set_test_config_dir(None);
    }
}

#[cfg(test)]
mod ui_scale_min_size_tests {
    use super::compensated_min_inner_size;

    #[test]
    fn compensated_min_size_produces_target_physical_points() {
        for (old, new, native) in [(1.0f32, 1.5f32, 1.0f32), (1.5, 0.8, 1.25), (1.0, 1.75, 1.5)] {
            let cmd = compensated_min_inner_size(old, new);
            assert!((cmd.x * native * old - 760.0 * native * new).abs() < 0.01);
            assert!((cmd.y * native * old - 600.0 * native * new).abs() < 0.01);
        }
    }
}
