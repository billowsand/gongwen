//! 功能区（Ribbon）各分区：开始/插入/研报/格式/清洗/审校/输出。
//! 「研报」只在研究报告下出现，其余各分区所有文种都在；显示开关集中在状态栏右端。
//!
//! 由 src/draft_page.rs 拆分而来：本文件是模块 `draft_page::ribbon`，与其它子模块共享
//! `draft_page` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::warn;
use crate::doc_import::clean;
#[cfg(feature = "ai-workbench")]
use crate::draft_page::editor_selection;
use crate::draft_page::{
    DraftPage, ExportKind, PreviewMode, TOOLBAR_CONTROL_HEIGHT, TableOp, format_clean,
    table_grid_picker, tidy_blank_lines, toolbar_separator,
};
use crate::export;
use crate::models::RibbonTab;
use crate::preview::{self, LabelKind, LabelTarget};
use crate::storage;
use crate::theme;
use eframe::egui;
use egui::AtomExt;

mod citation;
mod output;

/// 功能区溢出菜单按钮占用的宽度：放到行尾之前就把这段宽度从可用空间里扣掉，
/// 免得命令刚好铺满后才发现没地方放下箭头。
const RIBBON_OVERFLOW_WIDTH: f32 = 28.0;
/// 与 [`toolbar_separator`] 分配的宽度一致；组前分隔线只在下一组确实排得下时才画。
const RIBBON_SEPARATOR_WIDTH: f32 = 12.0;

/// 一行功能区命令的排版方式。
///
/// 正常排版时只画排得下的前几组，其余命令记下序号、按下箭头后在同一分区里
/// 重新排成竖排菜单；这样不必给每个分区写两套命令清单，动作与提示仍只有一份。
enum RibbonFlowMode {
    /// 行内排版：`remaining` 是扣掉溢出按钮后剩余的水平空间。
    Inline { remaining: f32 },
    /// 溢出菜单：跳过前 `skip` 组，其余按纵向排。
    Overflow { skip: usize },
}

struct RibbonFlow {
    mode: RibbonFlowMode,
    /// 已处理过（含被折叠的）命令组数。
    index: usize,
    /// 已实际画出的命令组数。
    shown: usize,
    rendered_any: bool,
    pending_separator: bool,
    stopped: bool,
}

impl RibbonFlow {
    fn inline(ui: &egui::Ui) -> Self {
        let spacing = ui.spacing().item_spacing.x;
        Self {
            mode: RibbonFlowMode::Inline {
                remaining: (ui.available_width() - RIBBON_OVERFLOW_WIDTH - spacing).max(0.0),
            },
            index: 0,
            shown: 0,
            rendered_any: false,
            pending_separator: false,
            stopped: false,
        }
    }

    /// 不折叠、全部排下的模式，供只渲染某一分区的独立调用点使用。
    #[cfg(test)]
    fn inline_all(ui: &egui::Ui) -> Self {
        let mut flow = Self::inline(ui);
        flow.mode = RibbonFlowMode::Inline {
            remaining: f32::INFINITY,
        };
        flow
    }

    fn overflow(skip: usize) -> Self {
        Self {
            mode: RibbonFlowMode::Overflow { skip },
            index: 0,
            shown: 0,
            rendered_any: false,
            pending_separator: false,
            stopped: false,
        }
    }

    fn has_overflow(&self) -> bool {
        self.index > self.shown
    }

    fn shown(&self) -> usize {
        self.shown
    }

    /// 一组命令之间的分隔线。实际是否画要等下一组排下后再定，避免行尾留下
    /// 一条孤零零的竖线。
    fn separator(&mut self) {
        self.pending_separator = true;
    }

    /// 画一组命令；排不下时整组留给溢出菜单。
    fn group(&mut self, ui: &mut egui::Ui, mut add: impl FnMut(&mut egui::Ui)) {
        let index = self.index;
        self.index += 1;
        match &mut self.mode {
            RibbonFlowMode::Inline { remaining } => {
                if self.stopped {
                    return;
                }
                let spacing = ui.spacing().item_spacing.x;
                // 在不可见的子界面里先量一遍。子界面禁用，所以按钮不会触发点击，
                // 只负责告诉行内排布这组需要多宽。
                let width = measure_ribbon_group(ui, index, &mut add);
                let mut need = width;
                if self.rendered_any {
                    need += spacing;
                    if self.pending_separator {
                        need += RIBBON_SEPARATOR_WIDTH + spacing;
                    }
                }
                if need > *remaining + 0.01 {
                    self.stopped = true;
                    return;
                }
                let before = ui.cursor().min.x;
                if self.rendered_any && self.pending_separator {
                    toolbar_separator(ui);
                }
                self.pending_separator = false;
                add(ui);
                *remaining -= (ui.cursor().min.x - before).max(0.0);
                self.shown += 1;
                self.rendered_any = true;
            }
            RibbonFlowMode::Overflow { skip } => {
                if index < *skip {
                    return;
                }
                if self.rendered_any && self.pending_separator {
                    ui.separator();
                }
                self.pending_separator = false;
                add(ui);
                self.shown += 1;
                self.rendered_any = true;
            }
        }
    }

    /// 行尾贴右对齐的一组命令。空间够时仍贴在行尾；不够就整组进溢出菜单。
    fn group_right(&mut self, ui: &mut egui::Ui, mut add: impl FnMut(&mut egui::Ui)) {
        let index = self.index;
        self.index += 1;
        match &mut self.mode {
            RibbonFlowMode::Inline { remaining } => {
                if self.stopped {
                    return;
                }
                let spacing = ui.spacing().item_spacing.x;
                let width = measure_ribbon_group(ui, index, &mut add);
                let need = width + if self.rendered_any { spacing } else { 0.0 };
                if need > *remaining + 0.01 {
                    self.stopped = true;
                    return;
                }
                let rect = ui.available_rect_before_wrap();
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                add(&mut child);
                self.shown += 1;
                self.rendered_any = true;
                *remaining = 0.0;
            }
            RibbonFlowMode::Overflow { skip } => {
                if index < *skip {
                    return;
                }
                if self.rendered_any && self.pending_separator {
                    ui.separator();
                }
                self.pending_separator = false;
                add(ui);
                self.shown += 1;
                self.rendered_any = true;
            }
        }
    }
}

/// 在禁用、不可见的子界面里渲染一组命令并返回它占用的宽度。
fn measure_ribbon_group(
    ui: &mut egui::Ui,
    index: usize,
    add: &mut impl FnMut(&mut egui::Ui),
) -> f32 {
    let height = ui
        .available_height()
        .max(crate::draft_page::TOOLBAR_CONTROL_HEIGHT);
    let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(4096.0, height));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("ribbon_group_measure", index))
            .max_rect(rect)
            .invisible(),
    );
    add(&mut child);
    child.min_rect().width()
}

#[cfg(test)]
thread_local! {
    /// 最近一帧功能区横向滚动区比视口宽出的量。
    ///
    /// 输出分区把「PDF 预览 / 最近成品」贴右缘排，内容会一直铺到视口右边；
    /// 一旦取整让内容多出半个像素，滚动条就会在明明放得下的时候冒出来。
    /// 回归测试读这个值断言功能区没有这类溢出。
    pub(crate) static RIBBON_OVERFLOW: std::cell::Cell<Option<egui::Vec2>> =
        const { std::cell::Cell::new(None) };
    /// 最近一帧功能区承托面外框矩形，供测试断言背景与边框通栏而不随按钮数量收缩。
    pub(crate) static RIBBON_TRAY_RECT: std::cell::Cell<Option<egui::Rect>> =
        const { std::cell::Cell::new(None) };
}

/// 「研报」分区里选中的插入动作：区段标记、锚点、交叉引用、文献引用、脚注、
/// 表题、引文与文框。
///
/// 下拉闭包借着 `self.doc` 取候选（锚点清单、BibTeX 键），插入要的却是
/// `&mut self`，两件事不能同时发生：闭包里只记下选了什么，等闭包结束再动正文。
enum MarkupInsert {
    /// 区段标记（`<!-- [正文] -->` 等）与它在提示语里的叫法。
    Marker(&'static str, &'static str),
    /// 行尾锚点 ` {#}`。
    Label,
    /// 表题 `表：`，独占一行。
    Caption,
    /// 插在光标处的行内标记：内容、光标从末尾回退的字节数、叫法。
    Snippet(String, usize, &'static str),
    /// 引文（None）或文框（名称），见 `markdown::toggle_quote_region`。
    Quote(Option<&'static str>),
    /// 文献引用：这些键插成一组，光标在已有的一组里就并进去。
    Citation(Vec<String>),
    /// 文框下拉里输入的自定义名称。
    CustomBox(String),
    /// 研报独立公式段（$$…$$）。
    MathBlock,
    /// 文献引用下拉里点了「导入 .bib…」。
    ImportBibliography,
}

/// 「文框」下拉里列的名称。名称写什么印什么、每种各编各的号，这里只列常用的；
/// 别的名称插进来后直接改方括号里的字。
const BOX_NAMES: [(&str, &str); 4] = [
    (
        "专栏",
        "国外经验、背景材料等与主线分开的成段材料；锚点前缀 box:",
    ),
    ("案例", "典型案例、外地做法；锚点前缀 case:"),
    ("例子", "举例说明；锚点前缀 ex:"),
    ("做法", "某地、某部门的具体做法"),
];

/// 「清洗」分区里点下的动作。按钮只记下选了什么，等闭包结束再动正文——
/// 否则取 `&mut self` 与借 `self.doc` 会在同一个闭包里打架。
///
/// 分区里的命令只做正向转换：把不合公文助手 Markdown 标准的写法改成合规写法。
/// 「Markdown 退回公文编号」「剥掉 Markdown 标记」「清除全部编号」这类反向操作
/// 已经去掉——那些方向把已经成形的结构拆散，与清洗的目的正相反。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CleanAction {
    /// 结构总纲：段首公文编号转成标题与列表，再修标题、列表与表格。
    NormalizeStructure,
    /// 只修标题：剥手写编号、层级不跳级、正文区不留第二个一级标题。
    NormalizeHeadings,
    /// 只修列表：把程序不认的列表写法改成标准写法。
    NormalizeLists,
    /// 清理多余空格与全角数字、字母。
    NormalizeSpaces,
    /// 中文语境里的半角标点改全角。
    NormalizePunctuation,
    /// 删目录、链接、脚注、代码围栏与分隔线等转换噪音。
    StripConverterNoise,
    /// 表格按分隔行补齐列数、规范单元格。
    NormalizeTables,
    /// 按固定顺序把上面几步全跑一遍。
    CleanAll,
    /// 直引号统一成配对的中文引号。
    NormalizeQuotes,
    /// 连续空行压成一行、去行尾空格。
    TidyBlankLines,
}

impl DraftPage<'_> {
    /// 起草页功能区：第一行是分区卡与常驻入口，第二行是当前分区的按钮。
    ///
    /// 仿 Word 的分区卡，把过去挤在一条里的二十来个入口按用途分区，腾出的位置
    /// 留给插入表格、标题层级这类更细的操作。分区卡与折叠状态记在配置里，换稿
    /// 件不重置——切分区是「现在要干哪一类活」，换篇稿子通常还在干同一类。
    /// 只有「研报」跟着文种走：它那组按钮公文一条都用不上。
    pub(crate) fn ribbon(&mut self, ui: &mut egui::Ui) {
        // 背景先占绘制位置，等上下两行排版结束后回填，避免遮挡文字或点击反馈。
        let ribbon_background = ui.painter().add(egui::Shape::Noop);
        // 「研报」只在研究报告下出现：配置里存着它、这篇却是公文时，落回「插入」，
        // 否则第二行会画一组这个文种根本用不上的按钮，分区卡还没有哪个是亮的。
        if !self.config.ribbon_tab.shown_for(self.doc.draft.kind) {
            self.config.ribbon_tab = RibbonTab::Insert;
        }
        let selected_tab_rect = self.ribbon_tabs(ui);
        if self.config.ribbon_collapsed {
            return;
        }
        ui.add_space(1.0);
        let tray = theme::ribbon_tray_layout().show(ui, |ui| {
            // `Frame` 的 `response.rect` 按 `min_rect`（实际内容宽）结算；溢出菜单
            // 改成 `ui.horizontal` 后内容不铺满整行，须显式声明最小宽度占满可用宽，
            // 否则承托面的底色与包裹边框会在最后一个按钮处提前收边。
            ui.set_min_width(ui.available_width());
            ui.scope(|ui| {
                theme::configure_ribbon_controls(ui);
                ui.spacing_mut().interact_size.y = TOOLBAR_CONTROL_HEIGHT;
                ui.spacing_mut().item_spacing.x = 4.0;
                // 窗口窄下来时不折行、也不横向滚动：排得下的命令留在行内，
                // 其余收进行尾的下箭头菜单，功能区的高度始终固定两行。
                let tab = self.config.ribbon_tab;
                ui.horizontal(|ui| {
                    let mut flow = RibbonFlow::inline(ui);
                    self.ribbon_section(ui, tab, &mut flow);
                    if flow.has_overflow() {
                        let hidden = flow.shown();
                        let response = theme::icon_button_with_tip(
                            ui,
                            theme::Icon::ChevronDown,
                            "更多功能区命令",
                            "当前分区还有未显示的命令",
                        );
                        egui::Popup::menu(&response)
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                            .show(|ui| {
                                ui.set_min_width(220.0);
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let mut overflow = RibbonFlow::overflow(hidden);
                                self.ribbon_section(ui, tab, &mut overflow);
                            });
                    }
                });
                #[cfg(test)]
                RIBBON_OVERFLOW.with(|slot| slot.set(Some(egui::Vec2::ZERO)));
            });
        });
        #[cfg(test)]
        RIBBON_TRAY_RECT.with(|slot| slot.set(Some(tray.response.rect)));
        if let Some(tab_rect) = selected_tab_rect {
            ui.painter().set(
                ribbon_background,
                theme::connected_ribbon_shape(tab_rect, tray.response.rect),
            );
        }
    }

    /// 按当前分区画一组功能区命令；行内与溢出菜单共用这一份命令定义。
    fn ribbon_section(&mut self, ui: &mut egui::Ui, tab: RibbonTab, flow: &mut RibbonFlow) {
        match tab {
            RibbonTab::Home => self.ribbon_home(ui, flow),
            RibbonTab::Insert => self.ribbon_insert(ui, flow),
            RibbonTab::Research => self.ribbon_research(ui, flow),
            RibbonTab::Format => self.ribbon_format(ui, flow),
            RibbonTab::Clean => self.ribbon_clean(ui, flow),
            RibbonTab::Review => self.ribbon_review(ui, flow),
            RibbonTab::Output => self.ribbon_output_with_flow(ui, flow),
        }
    }

    /// 分区卡那一行。左端常驻文档要素填报区的开关，右端常驻四个视图模式和
    /// 收起功能区的箭头——这三样都不属于任何一个分区，切分区卡时必须一直在。
    /// 右侧按钮先贴着右缘占好位置，左侧分区卡条拿剩余宽度；窗口窄下来时分区卡条
    /// 横向滚动（与第二行 ribbon_items 一致），不会盖到右侧按钮上。
    ///
    /// 整行必须包在 `ui.horizontal` 里：egui 0.37 的 right_to_left 布局只把垂直
    /// 居中记在 cross_align 上，实现上是把每个控件的框撑到「全部剩余高度」再
    /// 居中，`with_layout` 直接挂在顶面板上时没有任何东西拦住它——面板高度又由
    /// 内容决定，行高便逐帧上涨、直到功能区铺满整窗，分区卡沉到窗口正中
    /// （2026-11-25 真机回归）。`ui.horizontal` 会先把行的矩形收到
    /// interact_size.y，右侧贴缘、左侧滚动的排法原样保留。
    pub(crate) fn ribbon_tabs(&mut self, ui: &mut egui::Ui) -> Option<egui::Rect> {
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 26.0;
            ui.spacing_mut().item_spacing.x = 2.0;
            let mut selected_rect = None;
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let collapsed = self.config.ribbon_collapsed;
                    if theme::icon_button_with_tip(ui, if collapsed {
                            theme::Icon::ChevronDown
                        } else {
                            theme::Icon::ChevronUp
                        }, if collapsed {
                            "展开功能区"
                        } else {
                            "收起功能区"
                        }, "也可以双击当前分区卡收起或展开")
                    .clicked()
                    {
                        self.config.ribbon_collapsed = !collapsed;
                        self.persist_ribbon();
                    }
                    toolbar_separator(ui);
                    // 视图入口仿 Zed 收到最右侧，只保留稳定的图标锚点。
                    for (mode, icon, label, tip) in [
                        (
                            PreviewMode::VersionDiff,
                            theme::Icon::History,
                            "版本对照",
                            "版本对照与历史：比较提交版本与当前修订、查看版本时间轴（提交新版本用左上角提交图标）",
                        ),
                        (
                            PreviewMode::Split,
                            theme::Icon::Columns2,
                            "Markdown 对照",
                            "Markdown 对照：左边编辑源码，右边同步显示打印分页",
                        ),
                        (
                            PreviewMode::Rendered,
                            theme::Icon::Eye,
                            "公文预览",
                            "公文预览：按导出后的字体与行距排版",
                        ),
                        (
                            PreviewMode::Source,
                            theme::Icon::Code,
                            "Markdown",
                            "Markdown：带语法高亮的源码，导出以此为准",
                        ),
                    ] {
                        if theme::view_icon_button_with_tip(ui, self.doc.preview_mode == mode, icon, label, tip)
                            .clicked()
                        {
                            self.switch_preview_mode(mode);
                        }
                    }
                    // 分区卡的悬停底色要与相邻的选中轮廓留出清晰间隔。
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let collapsed = self.doc.form_collapsed;
                        let icon = if collapsed {
                            theme::Icon::PanelOpen
                        } else {
                            theme::Icon::PanelClose
                        };
                        if theme::nav_button(ui, !collapsed, icon, "文档要素")
                            .on_hover_text(if collapsed {
                                "展开文档要素填报区"
                            } else {
                                "收起文档要素填报区"
                            })
                            .clicked()
                        {
                            self.doc.form_collapsed = !collapsed;
                        }
                        toolbar_separator(ui);

                        let current = self.config.ribbon_tab;
                        let kind = self.doc.draft.kind;
                        let tabs: Vec<RibbonTab> = RibbonTab::ALL
                            .into_iter()
                            .filter(|tab| tab.shown_for(kind))
                            .collect();
                        let spacing = ui.spacing().item_spacing.x;
                        let widths: Vec<f32> = tabs
                            .iter()
                            .enumerate()
                            .map(|(index, tab)| {
                                measure_ribbon_group(ui, 1000 + index, &mut |ui| {
                                    theme::ribbon_tab_button(ui, false, tab.label());
                                })
                            })
                            .collect();
                        let full = ui.available_width();
                        let total_all = widths.iter().sum::<f32>()
                            + spacing * widths.len().saturating_sub(1) as f32;
                        let mut visible = vec![false; tabs.len()];
                        let mut used = 0.0;
                        let available = if total_all <= full {
                            full
                        } else {
                            (full - RIBBON_OVERFLOW_WIDTH - spacing).max(0.0)
                        };
                        for (index, width) in widths.iter().enumerate() {
                            let need = used + (if used > 0.0 { spacing } else { 0.0 }) + *width;
                            if need <= available {
                                visible[index] = true;
                                used = need;
                            } else {
                                break;
                            }
                        }
                        // 当前分区卡必须始终留在行内：若它落在折叠区，就从行尾
                        // 让出几张卡，把它换到可见位置。
                        let selected_index = tabs
                            .iter()
                            .position(|tab| *tab == current)
                            .unwrap_or(0);
                        if !visible.get(selected_index).copied().unwrap_or(false) {
                            while used
                                + (if used > 0.0 { spacing } else { 0.0 })
                                + widths.get(selected_index).copied().unwrap_or(0.0)
                                > available
                            {
                                let Some(last) = visible.iter().rposition(|show| *show) else {
                                    break;
                                };
                                visible[last] = false;
                                used = visible
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, show)| **show)
                                    .map(|(index, _)| widths[index])
                                    .sum::<f32>();
                                let shown = visible.iter().filter(|show| **show).count();
                                if shown > 0 {
                                    used += spacing * (shown - 1) as f32;
                                }
                            }
                            if let Some(slot) = visible.get_mut(selected_index) {
                                *slot = true;
                            }
                        }

                        let mut picked = None;
                        let mut toggle_collapse = false;
                        for (index, tab) in tabs.iter().enumerate() {
                            if !visible[index] {
                                continue;
                            }
                            // 双击当前分区卡收起/展开功能区（与 Word 一致），在悬停提示里
                            // 写明，不然这个手势几乎不可能被发现。
                            let tip = if current == *tab {
                                format!("{}（双击收起/展开功能区）", tab.hint())
                            } else {
                                tab.hint().to_string()
                            };
                            let response =
                                theme::ribbon_tab_button(ui, current == *tab, tab.label())
                                    .on_hover_text(tip);
                            if current == *tab {
                                selected_rect = Some(response.rect);
                            }
                            // 双击当前分区卡收起第二行，与 Word 一致。
                            if response.double_clicked() && current == *tab {
                                toggle_collapse = true;
                            } else if response.clicked() {
                                picked = Some(*tab);
                            }
                        }
                        if visible.iter().any(|show| !*show) {
                            let hidden: Vec<RibbonTab> = tabs
                                .iter()
                                .enumerate()
                                .filter(|(index, _)| !visible[*index])
                                .map(|(_, tab)| *tab)
                                .collect();
                            let response = theme::icon_button_with_tip(
                                ui,
                                theme::Icon::ChevronDown,
                                "更多分区",
                                "显示其余未排下的分区卡",
                            );
                            egui::Popup::menu(&response).show(|ui| {
                                ui.set_min_width(120.0);
                                for tab in hidden {
                                    if ui
                                        .add(theme::menu_selectable_item(current == tab, tab.label()))
                                        .on_hover_text(tab.hint())
                                        .clicked()
                                    {
                                        picked = Some(tab);
                                        ui.close();
                                    }
                                }
                            });
                        }
                        if let Some(tab) = picked
                            && tab != current
                        {
                            self.config.ribbon_tab = tab;
                            self.persist_ribbon();
                        }
                        if toggle_collapse {
                            self.config.ribbon_collapsed = !self.config.ribbon_collapsed;
                            self.persist_ribbon();
                        }
                    });
                });
            });
            selected_rect
        })
        .inner
    }

    /// 分区卡与折叠状态立刻落盘，与设置页里切主题的处理一致。
    pub(crate) fn persist_ribbon(&mut self) {
        let (collapsed, tab, outline, minimap, line_numbers, pline, pnav) = (
            self.config.ribbon_collapsed,
            self.config.ribbon_tab,
            self.config.show_source_outline,
            self.config.show_source_minimap,
            self.config.show_editor_line_numbers,
            self.config.show_preview_line_numbers,
            self.config.show_preview_navigator,
        );
        let _ = storage::save_fields(move |c| {
            c.ribbon_collapsed = collapsed;
            c.ribbon_tab = tab;
            c.show_source_outline = outline;
            c.show_source_minimap = minimap;
            c.show_editor_line_numbers = line_numbers;
            c.show_preview_line_numbers = pline;
            c.show_preview_navigator = pnav;
        });
    }

    /// 开始：日常写作保留九个入口。其余能力仍在各自分区与命令面板，
    /// 不把低频检查和额外输出平铺到开始栏。
    fn ribbon_home(&mut self, ui: &mut egui::Ui, flow: &mut RibbonFlow) {
        let editable = self.doc.can_edit_body();
        let has_draft = !self.doc.generated_markdown.trim().is_empty();
        let ready_export = has_draft && !self.doc.busy;
        // 九项都保留完整标签。最小窗宽下每项留 6px 水平内边距（给下拉尖角留位）、彼此留 3px，
        // 仅本栏收紧边距与间隙。按钮按 style 的内边距计算，不能只改 spacing_mut。
        ui.style_mut().spacing.button_padding.x = 6.0;
        ui.spacing_mut().item_spacing.x = 3.0;

        // 一、撤销与重做：两个独立动作，不合并成带下拉的切换按钮。
        flow.group(ui, |ui| {
            if ui
                .add_enabled(editable, theme::icon_text_button(theme::Icon::Undo, "撤销"))
                .on_hover_text(format!(
                    "撤销上一次修改（也可按 {}；编辑区右键同样有撤销）",
                    theme::primary_shortcut("Z")
                ))
                .clicked()
            {
                self.editor_undo_redo(ui.ctx(), true);
            }
            if ui
                .add_enabled(editable, theme::icon_text_button(theme::Icon::Redo, "重做"))
                .on_hover_text(format!(
                    "重做已撤销的修改（{}）",
                    theme::primary_shortcut("Shift+Z")
                ))
                .clicked()
            {
                self.editor_undo_redo(ui.ctx(), false);
            }
        });
        flow.separator();

        // 二、标题层级。行内加粗、楷体由选区工具条与格式分区提供。
        let current_heading = self.heading_level_at_cursor(ui.ctx());
        let research = self.doc.draft.kind.is_research();
        let mut picked_heading: Option<(u8, String)> = None;
        flow.group(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                    theme::Icon::Heading,
                    "标题层级",
                ))
                .ui(ui, |ui| {
                    ui.set_min_width(210.0);
                    let items: [(u8, String); 6] = [
                        (
                            1,
                            if research {
                                "报告题名（#）".to_string()
                            } else {
                                "公文标题（#）".to_string()
                            },
                        ),
                        (
                            2,
                            if research {
                                "章标题（##，自动编第 N 章）".to_string()
                            } else {
                                "一级标题（##，自动编号）".to_string()
                            },
                        ),
                        (
                            3,
                            if research {
                                "节标题（###，自动编号）".to_string()
                            } else {
                                "二级标题（自动编号）".to_string()
                            },
                        ),
                        (
                            4,
                            if research {
                                "小节标题（####，自动编号）".to_string()
                            } else {
                                "三级标题（自动编号）".to_string()
                            },
                        ),
                        (
                            5,
                            if research {
                                "四级标题（#####）".to_string()
                            } else {
                                "四级标题（自动编号）".to_string()
                            },
                        ),
                        (0, "降为正文（去掉 # 标记）".to_string()),
                    ];
                    for (level, label) in items {
                        if ui
                            .add(theme::menu_selectable_item(
                                current_heading == Some(level),
                                &label,
                            ))
                            .clicked()
                        {
                            picked_heading = Some((level, label));
                            ui.close();
                        }
                    }
                });
            });
        });
        if let Some((level, label)) = picked_heading {
            self.apply_heading(ui.ctx(), level, &label);
        }
        flow.separator();

        // 三、表格与图片。公文引用与其余构件仍在插入分区。
        let (table_rows, table_cols) = self.doc.table_size;
        flow.group(ui, |ui| {
            if ui
                .add_enabled(
                    editable,
                    theme::icon_text_button(theme::Icon::Table, "表格"),
                )
                .on_hover_text(format!(
                    "在光标处插入 {table_rows} 行 × {table_cols} 列表格（行列定制与序号表在「插入」）"
                ))
                .clicked()
            {
                self.insert_table(ui.ctx(), table_rows, table_cols);
            }
            if ui
                .add_enabled(
                    editable,
                    theme::icon_text_button(theme::Icon::Image, "图片"),
                )
                .on_hover_text("选择图片或 PDF 插入，随后可填写图注与 PDF 页码")
                .clicked()
            {
                self.insert_images(ui.ctx());
            }
        });
        flow.separator();

        // 四、查找。规则校验、结果抽屉与提示徽章仍在审校分区。
        flow.group(ui, |ui| {
            if ui
                .add(theme::icon_text_button(
                    if editable {
                        theme::Icon::Replace
                    } else {
                        theme::Icon::Search
                    },
                    if editable { "查找替换" } else { "查找" },
                ))
                .on_hover_text(format!(
                    "{}（{}）",
                    if editable {
                        "在审校稿里查找并替换"
                    } else {
                        "只读稿件仅支持查找定位"
                    },
                    theme::primary_shortcut("F")
                ))
                .clicked()
            {
                self.doc.markdown_find.open = true;
                self.doc.markdown_find.focus_query = true;
            }
        });
        flow.separator();

        // 五、导出 PDF。Word、PDF 预览、打印、版本与清空不再占用开始栏。
        flow.group(ui, |ui| {
            if ui
                .add_enabled(
                    ready_export,
                    theme::icon_text_button(theme::Icon::FileTypePdf, "导出 PDF"),
                )
                .on_hover_text(
                    "按当前正文与文档要素导出 PDF 并在应用内打开（其他格式与打印在「输出」）",
                )
                .clicked()
            {
                self.start_export_and_open(ExportKind::Pdf);
            }
        });
        #[cfg(feature = "ai-workbench")]
        {
            flow.separator();
            flow.group(ui, |ui| {
                if theme::primary_icon_button_enabled(
                    ui,
                    editable,
                    theme::Icon::Sparkles,
                    "智能写作",
                )
                .on_hover_text(if self.doc.ai_panel.open {
                    "收起右侧智能写作侧栏；若选中了正文再点，会把选区交给 Pi"
                } else {
                    "打开右侧智能写作侧栏（Pi 执行内核）；选中正文再点会把选区一起交给它"
                })
                .clicked()
                {
                    let selection = editor_selection(ui.ctx(), &self.doc.generated_markdown);
                    self.toggle_ai_panel(selection);
                }
            });
        }
    }

    /// 从命令面板打开旧写作历史时沿用原来的侧栏布局，不改变稿件状态。
    #[cfg(feature = "ai-workbench")]
    pub(crate) fn open_legacy_writing(&mut self) {
        self.doc.writing.open_legacy();
        self.doc.form_collapsed = true;
        self.doc.ai_panel.open = false;
        self.doc.result_drawer_open = false;
    }

    /// 校验提示的计数徽章：纯文字计数，不重复画警示三角（主按钮已有状态图标）。
    /// 有提示才出现，点一下开抽屉。
    pub(crate) fn warning_badge(&mut self, ui: &mut egui::Ui) {
        let count = self.doc.warnings.len() + self.doc.revisions.pending_count();
        if count == 0 {
            return;
        }
        if ui
            .add(
                egui::Button::new(egui::RichText::new(format!("{count} 条提示")).color(warn()))
                    .fill(theme::warn_soft())
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(theme::chrome_radius(7)),
            )
            .on_hover_text("打开审校提示")
            .clicked()
        {
            self.open_result_drawer();
        }
    }

    /// 插入：往光标处放东西。功能区扩容之后最主要的受益者。
    fn ribbon_insert(&mut self, ui: &mut egui::Ui, flow: &mut RibbonFlow) {
        let editable = !self.doc.read_only() && !self.doc.ai_workspace_open();
        let research = self.doc.draft.kind.is_research();
        flow.group(ui, |ui| {
            if ui
                .add(theme::icon_text_button(theme::Icon::FileText, "公文引用"))
                .clicked()
            {
                self.open_reference_picker(ui.ctx());
            }
        });
        flow.separator();

        // 一、区段与附件标记。放在插入分区最前，任何窗宽下都不必横向滚动才能看到；
        // 公文与研究报告可用的标记都在这里（研报的目录/附录/附件也保留在「研报」分区）。
        let supports_att = self.doc.draft.kind.supports_attachments();
        flow.group(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                if research
                    && ui
                        .add(theme::icon_text_button(
                            theme::Icon::TableOfContents,
                            "目录标记",
                        ))
                        .on_hover_text(
                            "插入“<!-- [目录] -->”：研究报告有这个标记才排目录，目录排在标记所在处；已在稿中则不重复插入",
                        )
                        .clicked()
                {
                    self.insert_section_marker(ui.ctx(), "<!-- [目录] -->", "目录标记");
                }
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::Pilcrow,
                    "正文标记",
                ))
                .on_hover_text("插入“<!-- [正文] -->”，声明正式标题之后的正文区段起点")
                .clicked()
            {
                self.insert_section_marker(ui.ctx(), "<!-- [正文] -->", "正文标记");
            }
            if ui
                .add(theme::icon_text_button(theme::Icon::Paperclip, "附件标记"))
                .on_hover_text(if research {
                    "插入“<!-- [附件] -->”：研报公文格式按公文附件另起页排版；经典/终端模板按附录处理"
                } else {
                    "插入“<!-- [附件] -->”，其后用 # 附件正式标题，另起页排入完整附件全文（八种公文文种通用）"
                })
                .clicked()
            {
                self.insert_section_marker(ui.ctx(), "<!-- [附件] -->", "附件标记");
            }
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::FileText,
                    "附录标记",
                ))
                .on_hover_text(if research {
                    "插入“<!-- [附录] -->”，把其后内容切换为附录区段。每份附录各插一个，其后紧跟“## 附录标题”"
                } else {
                    "插入“<!-- [附录] -->”，公文按附件区段处理；正式附件建议用「附件标记」"
                })
                .clicked()
            {
                self.insert_section_marker(ui.ctx(), "<!-- [附录] -->", "附录标记");
            }
            if !research
                && supports_att
                && ui
                    .add(theme::icon_text_button(
                        theme::Icon::Pilcrow,
                        "附件说明行",
                    ))
                    .on_hover_text("只插一行文字「附件：」，用于提示随附材料但不内嵌全文；已写内嵌附件区段时不要再加")
                    .clicked()
            {
                self.insert_standalone_line(
                    ui.ctx(),
                    "附件：",
                    "附件说明行（在冒号后填附件名，不要手写序号清单）",
                );
            }
            if !research
                && ui
                    .add(theme::icon_text_button(
                        theme::Icon::TriangleAlert,
                        "待核实占位",
                    ))
                    .on_hover_text("插入「【待核实：…】」占位；程序在审校中逐条跟踪，送审前提醒必须补齐")
                    .clicked()
            {
                self.insert_inline(ui.ctx(), "【待核实：】", "】".len(), "待核实占位");
            }
            });
        });
        flow.separator();

        // 二、表格新建（改已有表的行列/合并/对齐在「格式 → 表格工具」或表格内右键）
        let mut size = self.doc.table_size;
        let mut insert_table: Option<(usize, usize)> = None;
        let mut insert_numbered = false;
        let mut insert_caption = false;
        flow.group(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                    theme::Icon::Table,
                    "表格",
                ))
                .ui(ui, |ui| {
                ui.set_min_width(216.0);
                if let Some(picked) = table_grid_picker(ui) {
                    insert_table = Some(picked);
                    ui.close();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut size.0).range(1..=60).speed(0.15));
                    ui.label("行 ×");
                    ui.add(egui::DragValue::new(&mut size.1).range(2..=20).speed(0.15));
                    ui.label("列");
                    if ui
                        .add(theme::icon_text_button(theme::Icon::Plus, "插入"))
                        .clicked()
                    {
                        insert_table = Some(size);
                        ui.close();
                    }
                });
                ui.separator();
                if ui
                    .add(theme::menu_item(theme::Icon::ListOrdered, "插入序号表格"))
                    .on_hover_text(
                        "首列编号与分组行都由程序生成：首格写标题、其余留空的行整行合并并靠左，\
                         组内序号从 1 重排。列数取上面的「列」",
                    )
                    .clicked()
                {
                    insert_numbered = true;
                    ui.close();
                }
                if ui
                    .add(theme::menu_item(theme::Icon::Table, "插入表题（表：）"))
                    .on_hover_text("在表格上方插一行独占的「表：」，冒号后填题名；公文与研究报告都按全文自动编表号")
                    .clicked()
                {
                    insert_caption = true;
                    ui.close();
                }
                ui.weak("首行是表头；光标放进表格后右键或到「格式 → 表格工具」可改行列与合并。");
                });
            });
        });
        self.doc.table_size = size;
        if let Some((rows, columns)) = insert_table {
            self.insert_table(ui.ctx(), rows, columns);
        }
        if insert_numbered {
            self.insert_numbered_table(ui.ctx(), size.1);
        }
        if insert_caption {
            self.insert_table_caption(ui.ctx());
        }
        flow.separator();

        // 三、图片、现成文档与流程图
        let mut diagram_pick: Option<usize> = None;
        flow.group(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                if ui
                    .add(theme::icon_text_button(theme::Icon::Image, "图片"))
                .on_hover_text(
                    "选择图片（PNG / JPG / WebP / BMP / GIF）或 PDF 文件；选好后可逐张填写图注与 PDF 页码，图注留空则不编号",
                )
                .clicked()
            {
                self.insert_images(ui.ctx());
            }
            if ui
                .add(theme::icon_text_button(theme::Icon::FileUp, "导入文档"))
                .on_hover_text(
                    "从已有的 Word / Excel / PPT / ODF / RTF / EPUB / CSV / PDF（电子版）文件提取内容，\
                     后台转成 Markdown 插到光标处（不卡界面）；PDF 不保留版式，导入后请核对正文结构",
                )
                .clicked()
            {
                self.import_document(ui.ctx());
            }
                egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                    theme::Icon::Workflow,
                    "流程图",
                ))
                .ui(ui, |ui| {
                ui.set_min_width(260.0);
                for (idx, (label, hint, _source, _caption)) in
                    super::mermaid_templates::DIAGRAM_TEMPLATES.iter().enumerate()
                {
                    if ui
                        .add(theme::menu_text_item(*label))
                        .on_hover_text(*hint)
                        .clicked()
                    {
                        diagram_pick = Some(idx);
                        ui.close();
                    }
                }
                ui.separator();
                ui.weak("Mermaid 图表，公文与研究报告通用；图题行自动编「图 N」。");
                })
                .0
                .on_hover_text("插入 Mermaid 流程图 / 序列图 / 甘特图 / 饼图 / 时间线模板（公文与研究报告都支持）");
            });
        });
        if let Some(idx) = diagram_pick {
            let (_, _, source, caption) = super::mermaid_templates::DIAGRAM_TEMPLATES[idx];
            self.insert_diagram_template(ui.ctx(), source, caption);
        }
    }

    /// 「研报」分区：mdx research 独有的区段标记与行内标记。
    ///
    /// 这些语法只有研究报告认，摆进「插入」会让公文用户面对一排用不上的按钮，
    /// 所以自成一个分区卡（见 [`RibbonTab::shown_for`]），按 区段标记 / 行内标记
    /// / 表题 / 引文与文框 分四组。
    ///
    /// 两份候选清单（交叉引用的锚点、文献引用的 BibTeX 键）都放在下拉展开时
    /// 才算：功能区每帧重画，把全文逐行跑一遍正则、再把整份 `.bib` 扫一遍，
    /// 长稿子上就是每帧白烧一次。下拉没展开，这两份清单一次都不算。
    fn ribbon_research(&mut self, ui: &mut egui::Ui, flow: &mut RibbonFlow) {
        let editable = !self.doc.read_only() && !self.doc.ai_workspace_open();
        // 下拉闭包借着 `self.doc` 取候选，插入要的是 `&mut self`：闭包里只记下
        // 选了什么，等这一组画完再动正文。
        let mut action: Option<MarkupInsert> = None;

        // 一、区段标记收进一个下拉（前置 / 正文与结构 / 附录与后置），不再平铺 8 枚挤占行宽。
        flow.group(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                theme::Icon::Tag,
                "区段标记",
            ))
            .ui(ui, |ui| {
                ui.set_min_width(240.0);
                let markers = [
                    (
                        theme::Icon::TableOfContents,
                        "<!-- [目录] -->",
                        "目录",
                        "插入“<!-- [目录] -->”：有这个标记才排目录，目录排在标记所在处，单用大写罗马页码（I、II、III），不占正文页号",
                    ),
                    (
                        theme::Icon::FileText,
                        "<!-- [摘要] -->",
                        "摘要",
                        "插入“<!-- [摘要] -->”，把其后内容切换为摘要区段",
                    ),
                    (
                        theme::Icon::Pilcrow,
                        "<!-- [正文] -->",
                        "正文",
                        "插入“<!-- [正文] -->”，声明摘要之后的正文区段起点",
                    ),
                    (
                        theme::Icon::Layers,
                        "<!-- [部分] -->",
                        "部分",
                        "插入“<!-- [部分] -->”：其后每个“# 部分标题”开一个部分，独占一页、编号“第一部分”由程序生成，章号跨部分连续",
                    ),
                    (
                        theme::Icon::Heading,
                        "<!-- [不编号] -->",
                        "不编号",
                        "插入“<!-- [不编号] -->”：紧跟其后的那个标题连同它的下级标题都不编号，照样进目录；插在标题上一行",
                    ),
                    (
                        theme::Icon::FileText,
                        "<!-- [附录] -->",
                        "附录",
                        "插入“<!-- [附录] -->”，把其后内容切换为附录区段。每份附录各插一个，其后紧跟“## 附录标题”",
                    ),
                    (
                        theme::Icon::Paperclip,
                        "<!-- [附件] -->",
                        "附件",
                        "插入“<!-- [附件] -->”：研报公文格式按公文附件另起页排版；经典/终端模板按附录处理",
                    ),
                    (
                        theme::Icon::History,
                        "<!-- [版本变更记录] -->",
                        "版本变更记录",
                        "插入“<!-- [版本变更记录] -->”，声明版本变更记录区段",
                    ),
                    (
                        theme::Icon::BookMarked,
                        "<!-- [参考文献] -->",
                        "参考文献",
                        "插入“<!-- [参考文献] -->”，声明参考文献区段",
                    ),
                    (
                        theme::Icon::ListOrdered,
                        "<!-- [文献列表] -->",
                        "文献列表",
                        "插入“<!-- [文献列表] -->”：紧随其后的第一组列表按 [1] [2] … 编号（只对顶层条目生效）",
                    ),
                ];
                for (idx, (icon, text, label, tip)) in markers.into_iter().enumerate() {
                    if idx == 0 {
                        ui.weak("前置部分");
                    } else if idx == 2 {
                        ui.separator();
                        ui.weak("正文与结构");
                    } else if idx == 5 {
                        ui.separator();
                        ui.weak("附录与后置部分");
                    }
                    if ui
                        .add(theme::menu_item(icon, label))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        action = Some(MarkupInsert::Marker(text, label));
                        ui.close();
                    }
                }
            });
            });
        });
        flow.separator();

        // 二、行内标记：锚点定义引用目标，两个下拉从现成的锚点/文献键里挑。
        flow.group(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                if ui
                    .add(theme::icon_text_button(theme::Icon::Hash, "锚点"))
                    .on_hover_text(
                        "给光标所在的章节标题、图片、表格或文框挂一个锚点，供交叉引用。\
                     id 自动起：前缀按对象（chap: sec: fig: tbl: box: case:……）、\
                     后面是标题拼音，全文不重复；光标在表格或文框里时挂到表题或首行上",
                    )
                    .clicked()
                {
                    action = Some(MarkupInsert::Label);
                }
                egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                    theme::Icon::Link,
                    "交叉引用",
                ))
                // 下拉里要切筛选组，点一下就收起就没法用了；选中目标时再手动关。
                .config(
                    egui::containers::menu::MenuConfig::default()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                )
                .ui(ui, |ui| {
                    if let Some(id) = crossref_menu(ui, &self.doc.generated_markdown) {
                        action = Some(MarkupInsert::Snippet(format!("{{@{id}}}"), 0, "交叉引用"));
                        ui.close();
                    }
                })
                .0
                .on_hover_text("插入 {@id} 交叉引用：预览与 PDF 中印成被引对象的编号");
                egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                    theme::Icon::Quote,
                    "文献引用",
                ))
                // 下拉里要搜索、切筛选组、勾选几条，点一下就收起就没法用了；选中时再手动关。
                .config(
                    egui::containers::menu::MenuConfig::default()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                )
                .ui(ui, |ui| {
                    let markdown = &self.doc.generated_markdown;
                    let library = export::bibliography::library(
                        &self.doc.draft.research.bibliography_content,
                    );
                    let cited = preview::research_citations(
                        ui.ctx(),
                        markdown,
                        &self.doc.draft.research.bibliography_content,
                    );
                    let cursor = crate::draft_page::editor_cursor(ui.ctx(), markdown);
                    match citation::citation_menu(ui, markdown, &library, &cited, cursor) {
                        Some(citation::CitationPick::Insert(keys)) => {
                            action = Some(MarkupInsert::Citation(keys));
                            ui.close();
                        }
                        Some(citation::CitationPick::Import) => {
                            action = Some(MarkupInsert::ImportBibliography);
                            ui.close();
                        }
                        None => {}
                    }
                })
                .0
                .on_hover_text(
                    "插入 [@key] 文献引用：预览与 PDF 中印成上标方括号序号（按首次引用先后编号）；\
                 序号作句子成分时手写 @key，与正文平排。\
                 可搜索作者、题名、年份；勾选几条一起插成 [@a; @b]",
                );
                if ui
                    .add(theme::icon_text_button(theme::Icon::Superscript, "脚注"))
                    .on_hover_text(
                        "插入行内脚注 [^id]:(内容)，光标留在 id 处；\
                     冒号与括号写成全角“：（）”也认",
                    )
                    .clicked()
                {
                    action = Some(MarkupInsert::Snippet(
                        "[^]:(内容)".to_string(),
                        "]:(内容)".len(),
                        "脚注",
                    ));
                }
                egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                    theme::Icon::Sigma,
                    "公式",
                ))
                .ui(ui, |ui| {
                    if ui
                        .add(theme::menu_text_item("行内公式 $…$"))
                        .on_hover_text("在光标处插入一对 $…$，光标落在中间；仅研究报告排版支持")
                        .clicked()
                    {
                        action = Some(MarkupInsert::Snippet("$$".to_string(), 1, "行内公式"));
                        ui.close();
                    }
                    if ui
                        .add(theme::menu_text_item("独立公式 $$…$$"))
                        .on_hover_text(
                            "插入单独成段的 $$…$$ 公式，光标落在中间空行；仅研究报告排版支持",
                        )
                        .clicked()
                    {
                        action = Some(MarkupInsert::MathBlock);
                        ui.close();
                    }
                })
                .0
                .on_hover_text(
                    "插入 LaTeX 数学公式（行内 $…$ 或独立 $$…$$）；公式内引号不受清洗引号转换影响",
                );
            });
        });
        flow.separator();

        // 三、表题。表格与图片本身在「插入」分区，这里只管表题这条 mdx 写法。
        flow.group(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                if ui
                    .add(theme::icon_text_button(theme::Icon::Table, "表题"))
                    .on_hover_text(
                        "在光标所在行之上插入独占一行的“表：”，写在表格上一行；\
                     表号由程序生成，行尾可再加 {#id} 锚点",
                    )
                    .clicked()
                {
                    action = Some(MarkupInsert::Caption);
                }
            });
        });
        flow.separator();

        // 四、引文与文框：`>` 引用块。选中几行就包成块，光标在空行上插模板，
        // 在已有的块里再点一次去掉标记。
        flow.group(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                if ui
                    .add(theme::icon_text_button(theme::Icon::TextQuote, "引文"))
                .on_hover_text(
                    "把选中的几行设为引文（行首加“> ”）：楷体、左右各缩进两字，                     “——”开头的一行是出处、靠右排；光标在空行上时插一个模板，                     在引文里再点一次恢复成普通段落",
                )
                .clicked()
            {
                action = Some(MarkupInsert::Quote(None));
            }
            egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                theme::Icon::Square,
                "文框",
            ))
            .config(
                egui::containers::menu::MenuConfig::default()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
            )
            .ui(ui, |ui| {
                for (name, tip) in BOX_NAMES {
                    if ui
                        .add(theme::menu_text_item(name))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        action = Some(MarkupInsert::Quote(Some(name)));
                        ui.close();
                    }
                }
                ui.separator();
                ui.weak("自定义名称（写什么印什么，各名称独立编号）：");
                let custom_id = egui::Id::unique("research_custom_box_name");
                let mut custom_name: String = ui
                    .ctx()
                    .data(|d| d.get_temp::<String>(custom_id))
                    .unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut custom_name)
                            .hint_text("如：名词解释")
                            .desired_width(110.0),
                    );
                    if ui
                        .add(theme::icon_text_button(theme::Icon::Plus, "插入文框"))
                        .clicked()
                    {
                        let cleaned: String = custom_name
                            .trim()
                            .chars()
                            .filter(|c| !matches!(c, '[' | ']' | '\n' | '>'))
                            .take(24)
                            .collect();
                        if !cleaned.is_empty() {
                            action = Some(MarkupInsert::CustomBox(cleaned));
                            custom_name.clear();
                            ui.close();
                        }
                    }
                });
                ui.ctx().data_mut(|d| d.insert_temp(custom_id, custom_name));
            })
            .0
            .on_hover_text(
                "把选中的几行包成文框（首行“> [!案例] 标题”）：细框、浅灰底，                 标题行印“案例 2.1　标题”，每种名称各编各的号；光标在空行上时插一个模板，                 在文框里选另一个名称就改名，选同一个名称恢复成普通段落",
            );
            });
        });

        match action {
            Some(MarkupInsert::Marker(text, label)) => {
                self.insert_section_marker(ui.ctx(), text, label);
            }
            Some(MarkupInsert::Label) => self.insert_label(ui.ctx()),
            Some(MarkupInsert::Caption) => self.insert_table_caption(ui.ctx()),
            Some(MarkupInsert::Quote(name)) => self.toggle_quote(ui.ctx(), name),
            Some(MarkupInsert::CustomBox(name)) => self.toggle_quote(ui.ctx(), Some(&name)),
            Some(MarkupInsert::MathBlock) => self.insert_math_block(ui.ctx()),
            Some(MarkupInsert::Snippet(text, back, label)) => {
                self.insert_inline(ui.ctx(), &text, back, label);
            }
            Some(MarkupInsert::Citation(keys)) => self.insert_citations(ui.ctx(), &keys),
            Some(MarkupInsert::ImportBibliography) => self.import_bibliography(None),
            None => {}
        }
    }

    /// 格式：改已有文字的 Markdown 标记。这里只放导出器认识的语法。
    fn ribbon_format(&mut self, ui: &mut egui::Ui, flow: &mut RibbonFlow) {
        let editable = !self.doc.read_only() && !self.doc.ai_workspace_open();
        let current = self.heading_level_at_cursor(ui.ctx());
        let lists_ok = self.can_use_list_tool(ui.ctx());
        let mut heading: Option<(u8, &'static str)> = None;
        let mut bold = false;
        let mut emphasis = false;
        let mut bullet = false;
        let mut inline_ordered = false;
        let mut ordered = false;
        let mut align: Option<export::LineAlign> = None;
        let current_align = self.align_at_cursor(ui.ctx());

        // 一、标题层级。公文按钮上写的是公文层级而不是 h2/h3：用的人脑子里想的是
        // 「这是一级标题」，编号由导出器统一生成；研究报告则按章/节/小节起名，
        // 导出时自动编「第N章」「N.M」这类序号。
        let research = self.doc.draft.kind.is_research();
        ui.add_enabled_ui(editable, |ui| {
            flow.group(ui, |ui| {
            let title_tip = if research {
                "报告题名（#）：整篇至多一个，印在封面上，正文版面不排"
            } else {
                "公文标题（#）：整篇只应有一个"
            };
            if ui
                .add(
                    egui::Button::new("标题")
                        .selected(current == Some(1))
                        .min_size(egui::vec2(40.0, TOOLBAR_CONTROL_HEIGHT)),
                )
                .on_hover_text(title_tip)
                .clicked()
            {
                heading = Some((1, "标题"));
            }
            let levels: [(&str, u8, &str); 4] = if research {
                [
                    ("章", 2u8, "章标题（##）：导出时自动编号为「第N章」"),
                    ("节", 3, "节标题（###）：自动编号为「N.M」"),
                    ("小节", 4, "小节标题（####）：自动编号为「N.M.K」"),
                    ("四级", 5, "四级标题（#####）：自动编号为「N.M.K.L」"),
                ]
            } else {
                [
                    ("一、", 2u8, "一级标题（##）：导出时自动编号为「一、」"),
                    ("（一）", 3, "二级标题（###）：自动编号为「（一）」"),
                    ("1.", 4, "三级标题（####）：自动编号为「1.」"),
                    ("（1）", 5, "四级标题（#####）：自动编号为「（1）」"),
                ]
            };
            for (label, level, tip) in levels {
                if ui
                    .add(
                        egui::Button::new(label)
                            .selected(current == Some(level))
                            .min_size(egui::vec2(40.0, TOOLBAR_CONTROL_HEIGHT)),
                    )
                    .on_hover_text(tip)
                    .clicked()
                {
                    heading = Some((level, label));
                }
            }
            if ui
                .add(
                    egui::Button::new("降为正文")
                        .selected(current == Some(0))
                        .min_size(egui::vec2(40.0, TOOLBAR_CONTROL_HEIGHT)),
                )
                .on_hover_text("去掉行首的 # 标记，变回正文段落")
                .clicked()
            {
                heading = Some((0, "正文"));
            }
            self.heading_focus_button(ui);
            });
            flow.separator();

            // 二、字符与段落
            flow.group(ui, |ui| {
            if ui
                .add(theme::icon_text_button(theme::Icon::Bold, "加粗"))
                .on_hover_text(format!(
                    "给选中的文字加 `**`（{}）；已加粗的再点一次去掉",
                    theme::primary_shortcut("B")
                ))
                .clicked()
            {
                bold = true;
            }
            if ui
                .add(theme::icon_text_button(theme::Icon::Italic, "楷体"))
                .on_hover_text(format!(
                    "给选中的文字加 `*`（{}），排楷体、不排斜体；已加楷体强调的再点一次去掉",
                    theme::primary_shortcut("I")
                ))
                .clicked()
            {
                emphasis = true;
            }
            if ui
                .add_enabled(
                    lists_ok,
                    theme::icon_text_button(theme::Icon::List, "列表项"),
                )
                .on_hover_text("当前行加上 - ；已经是列表项的再点一次去掉。成文时按设置里的列表编号样式排")
                .on_disabled_hover_text("该文种行文规范不使用 Markdown 列表：段内枚举请写「一是……；二是……」（附件区段内不受此限）")
                .clicked()
            {
                bullet = true;
            }
            if ui
                .add_enabled(
                    lists_ok,
                    theme::icon_text_button(
                        theme::Icon::Pilcrow,
                        "段内编号",
                    ),
                )
                .on_disabled_hover_text("该文种正文行文规范不使用 Markdown 列表：段内枚举请写「一是……；二是……」（附件区段内不受此限）")
                .on_hover_text("选中列表行并紧接上方正文；排版为①②③圈号（附件区段内可用）")
                .clicked()
            {
                inline_ordered = true;
            }
            if ui
                .add_enabled(
                    lists_ok,
                    theme::icon_text_button(
                        theme::Icon::ListOrdered,
                        "有序列表",
                    ),
                )
                .on_disabled_hover_text("该文种正文行文规范不使用 Markdown 列表：段内枚举请写「一是……；二是……」（附件区段内不受此限）")
                .on_hover_text("选中列表行并在前面保留空行；排版为1.2.3.（附件区段内可用）")
                .clicked()
            {
                ordered = true;
            }
            });
            flow.separator();

            // 三、整行对齐：插一行 `<!-- [居中] -->` / `<!-- [居右] -->`，管到空行为止。
            flow.group(ui, |ui| {
            for (icon, label, which) in [
                (theme::Icon::AlignCenter, "居中", export::LineAlign::Center),
                (theme::Icon::AlignRight, "居右", export::LineAlign::Right),
            ] {
                if ui
                    .add(theme::icon_text_button(icon, label).selected(current_align == Some(which)))
                    .on_hover_text(format!(
                        "在选中的几行（或光标所在行）上方插一行“{}”：直到空行为止，\
                         每行单独成行、不缩进，整行{label}排，预览、Word、PDF 一致；\
                         已经{label}的再点一次取消",
                        crate::draft_page::markdown::align_marker(which)
                    ))
                    .clicked()
                {
                    align = Some(which);
                }
            }
            // 四、表格工具（改已有表格：光标在表格内才亮；表格内右键也有同款）
            let in_table_now = self.table_at_cursor(ui.ctx()).is_some();
            let mut table_op: Option<TableOp> = None;
            let mut toggle_numbered = false;
            egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                theme::Icon::Table,
                "表格工具",
            ))
            .ui(ui, |ui| {
                ui.set_min_width(210.0);
                if !in_table_now {
                    ui.weak("把光标放进表格里，这里的工具就会亮起。");
                }
                ui.add_enabled_ui(in_table_now, |ui| {
                    egui::containers::menu::SubMenuButton::from_button(
                        theme::menu_item(theme::Icon::Rows, "行")
                            .right_text(egui::containers::menu::SubMenuButton::arrow_atom(None)),
                    )
                    .ui(ui, |ui| {
                        for (icon, label, action) in [
                            (theme::Icon::Plus, "在上方插入行", TableOp::InsertRowAbove),
                            (theme::Icon::Plus, "在下方插入行", TableOp::InsertRowBelow),
                            (theme::Icon::Trash, "删除本行", TableOp::DeleteRow),
                        ] {
                            if ui.add(theme::menu_item(icon, label)).clicked() {
                                table_op = Some(action);
                            }
                        }
                    });
                    egui::containers::menu::SubMenuButton::from_button(
                        theme::menu_item(theme::Icon::Columns, "列")
                            .right_text(egui::containers::menu::SubMenuButton::arrow_atom(None)),
                    )
                    .ui(ui, |ui| {
                        for (icon, label, action) in [
                            (theme::Icon::Plus, "在左侧插入列", TableOp::InsertColumnLeft),
                            (theme::Icon::Plus, "在右侧插入列", TableOp::InsertColumnRight),
                            (theme::Icon::Trash, "删除本列", TableOp::DeleteColumn),
                        ] {
                            if ui.add(theme::menu_item(icon, label)).clicked() {
                                table_op = Some(action);
                            }
                        }
                    });
                    egui::containers::menu::SubMenuButton::from_button(
                        theme::menu_item(theme::Icon::Table, "合并与拆分")
                            .right_text(egui::containers::menu::SubMenuButton::arrow_atom(None)),
                    )
                    .ui(ui, |ui| {
                        ui.weak("目标格必须为空；拆分不会恢复已清除的内容");
                        for (icon, label, action) in [
                            (theme::Icon::Columns, "向右合并一格", TableOp::MergeRight),
                            (theme::Icon::Rows, "向下合并一格", TableOp::MergeDown),
                            (
                                theme::Icon::TableCellsSplit,
                                "拆分当前单元格",
                                TableOp::SplitCell,
                            ),
                        ] {
                            if ui.add(theme::menu_item(icon, label)).clicked() {
                                table_op = Some(action);
                            }
                        }
                    });
                    egui::containers::menu::SubMenuButton::from_button(
                        theme::menu_item(theme::Icon::AlignLeft, "列对齐")
                            .right_text(egui::containers::menu::SubMenuButton::arrow_atom(None)),
                    )
                    .ui(ui, |ui| {
                        for (align, icon) in [
                            (crate::export::ColumnAlign::Auto, theme::Icon::Table),
                            (crate::export::ColumnAlign::Left, theme::Icon::AlignLeft),
                            (crate::export::ColumnAlign::Center, theme::Icon::AlignCenter),
                            (crate::export::ColumnAlign::Right, theme::Icon::AlignRight),
                        ] {
                            if ui
                                .add(theme::menu_item(icon, align.label()))
                                .clicked()
                            {
                                table_op = Some(TableOp::Align(align));
                            }
                        }
                    });
                    ui.separator();
                    let cur_numbered = self.numbered_table_at_cursor(ui.ctx()).unwrap_or(false);
                    if ui
                        .add(
                            theme::menu_item(
                                if cur_numbered {
                                    theme::Icon::Table
                                } else {
                                    theme::Icon::ListOrdered
                                },
                                if cur_numbered {
                                    "取消序号表格"
                                } else {
                                    "设为序号表格"
                                },
                            )
                            .selected(cur_numbered),
                        )
                        .clicked()
                    {
                        toggle_numbered = true;
                    }
                });
            })
            .0
            .on_hover_text("增删行列、合并拆分单元格、设置列对齐（光标在表格内可用）");
            if let Some(op) = table_op {
                self.apply_table_op(ui.ctx(), op);
            }
            if toggle_numbered {
                let cur = self.numbered_table_at_cursor(ui.ctx()).unwrap_or(false);
                self.set_numbered_table(ui.ctx(), !cur);
            }
            });

            flow.separator();
            flow.group(ui, |ui| {
            if !self.doc.draft.kind.is_research() {
                let kind = self.doc.draft.kind;
                egui::containers::menu::MenuButton::from_button(theme::dropdown_icon_text_button(
                    theme::Icon::Sliders,
                    "本稿版式",
                ))
                .config(
                    egui::containers::menu::MenuConfig::default()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                )
                .ui(ui, |ui| {
                    ui.set_min_width(250.0);
                    ui.weak("与左侧「文档要素」表单同步，随稿件保存");
                    ui.separator();
                    if kind.uses_letter_layout()
                        || matches!(
                            kind,
                            crate::models::TemplateKind::WhitePaper
                                | crate::models::TemplateKind::MeetingMinutes
                        )
                    {
                        ui.checkbox(
                            &mut self.doc.draft.profile.duplex_printing,
                            "双面打印页码（奇右偶左）",
                        )
                        .on_hover_text("页码按装订外侧排布；影响预览与 PDF/Word 页码位置");
                    }
                    if kind.supports_landscape() {
                        ui.checkbox(
                            &mut self.doc.draft.profile.landscape,
                            "横页排版（含附件横向 A4）",
                        );
                    }
                    if kind.supports_leader_reading() {
                        ui.checkbox(
                            &mut self.doc.draft.profile.leader_reading,
                            "领导阅件（大字版）",
                        )
                        .on_hover_text("正文与层级标题改小二宋体、行距 31.85 磅");
                        ui.add_enabled_ui(self.doc.draft.profile.leader_reading, |ui| {
                            ui.checkbox(
                                &mut self.doc.draft.profile.leader_reading_bold,
                                "阅件正文加粗",
                            );
                        });
                    }
                    if kind.has_copy_numbering() {
                        ui.checkbox(
                            &mut self.doc.draft.profile.number_copies,
                            "逐份编制份号",
                        )
                        .on_hover_text("PDF 会排出 N 份不同份号；打印时份数设 1、页码选全部，Word 只出 1 份");
                    }
                });
            }
            });
        });

        if let Some((level, label)) = heading {
            self.apply_heading(ui.ctx(), level, label);
        }
        if bold {
            self.toggle_bold(ui.ctx());
        }
        if emphasis {
            self.toggle_emphasis(ui.ctx());
        }
        if bullet {
            self.apply_bullet_list(ui.ctx());
        }
        if inline_ordered {
            self.apply_ordered_list(ui.ctx(), true);
        }
        if ordered {
            self.apply_ordered_list(ui.ctx(), false);
        }
        if let Some(which) = align {
            self.toggle_align(ui.ctx(), which);
        }
    }

    /// 清洗：把不合公文助手 Markdown 标准的写法改成合规写法。
    ///
    /// 这里的命令全是确定性的文本替换：只改审校稿 `generated_markdown`，改完重新
    /// 校验。只读稿件与 AI 工作区视图下整组禁用——那种视图里的正文不许就地改。
    ///
    /// 分区里的命令只做正向转换：把可能不合标准的 Markdown 变成合规的 Markdown。
    /// 反向操作（Markdown 退回公文编号、剥掉 Markdown 标记、清除全部编号）已经
    /// 去掉——它们把已经成形的结构拆散，与清洗的目的正相反。
    fn ribbon_clean(&mut self, ui: &mut egui::Ui, flow: &mut RibbonFlow) {
        let editable = !self.doc.read_only() && !self.doc.ai_workspace_open();
        let mut action = None;
        ui.add_enabled_ui(editable, |ui| {
            // 一、结构标注：把不合标准的标注改成公文助手认的标注。
            flow.group(ui, |ui| {
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::FileCheck,
                    "规范公文标注",
                ))
                .on_hover_text(
                    "按「段首公文编号转标题与列表 → 修标题 → 修列表 → 修表格」的顺序把全文改成合规的公文 Markdown 标注",
                )
                .clicked()
            {
                action = Some(CleanAction::NormalizeStructure);
            }
            if ui
                .add(theme::icon_text_button(theme::Icon::Heading, "规范标题"))
                .on_hover_text(
                    "剥掉标题行首手写的编号、层级不跳级时降一级、正文区不留第二个一级标题、末尾不加句号",
                )
                .clicked()
            {
                action = Some(CleanAction::NormalizeHeadings);
            }
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::ListOrdered,
                    "规范列表",
                ))
                .on_hover_text("把程序不认的列表写法（+ 内容、-内容、1.内容、1)内容）改成 1. 内容 / - 内容")
                .clicked()
            {
                action = Some(CleanAction::NormalizeLists);
            }
            if ui
                .add(theme::icon_text_button(theme::Icon::Table, "规范表格"))
                .on_hover_text("缺分隔行的表格补上分隔行，按分隔行补齐或截断列数，单元格里的换行统一写成 <br>")
                .clicked()
            {
                action = Some(CleanAction::NormalizeTables);
            }
            });
            flow.separator();

            // 二、文本格式：都复用导入端同一套清洗函数，不另写一份规则。
            flow.group(ui, |ui| {
            if ui
                .add(theme::icon_text_button(theme::Icon::Eraser, "清理空格"))
                .on_hover_text("清理多余空格、汉字之间的空格、全角数字与全角字母")
                .clicked()
            {
                action = Some(CleanAction::NormalizeSpaces);
            }
            if ui
                .add(theme::icon_text_button(theme::Icon::PencilLine, "规范标点"))
                .on_hover_text("把中文语境里的半角逗号、句号、冒号、括号等统一成全角标点")
                .clicked()
            {
                action = Some(CleanAction::NormalizePunctuation);
            }
            if ui
                .add(theme::icon_text_button(theme::Icon::Quote, "规范引号"))
                .on_hover_text("把全文的直引号、方向错乱的引号统一成配对的中文引号")
                .clicked()
            {
                action = Some(CleanAction::NormalizeQuotes);
            }
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::RemoveFormatting,
                    "删转换残留",
                ))
                .on_hover_text("删掉目录行、链接地址、脚注定义、代码围栏与分隔线，只留文字")
                .clicked()
            {
                action = Some(CleanAction::StripConverterNoise);
            }
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::FoldVertical,
                    "清理空行",
                ))
                .on_hover_text("连续空行压成一行，去掉行尾空格")
                .clicked()
            {
                action = Some(CleanAction::TidyBlankLines);
            }
            });
            flow.separator();

            // 三、一键：把上面几步按固定顺序全跑一遍。
            flow.group(ui, |ui| {
            if ui
                .add(theme::icon_text_button(
                    theme::Icon::BrushCleaning,
                    "一键规范",
                ))
                .on_hover_text(
                    "按「删转换残留 → 清理空格 → 规范标点 → 规范引号 → 规范公文标注 → 清理空行」的顺序全跑一遍",
                )
                .clicked()
            {
                action = Some(CleanAction::CleanAll);
            }
            });
        });
        flow.group(ui, |ui| self.batch_edit_undo_ui(ui));
        if let Some(action) = action {
            self.apply_clean(ui.ctx(), action);
        }
    }

    /// 执行「清洗」分区的一条命令：只改审校稿，有变化才写回并重新校验。
    /// 供快捷查找命令面板调用的一键规范（与「清洗 → 一键规范」完全同一条实现与撤销路径）。
    pub(crate) fn run_clean_all_command(&mut self, ctx: &egui::Context) {
        self.apply_clean(ctx, CleanAction::CleanAll);
    }

    fn apply_clean(&mut self, ctx: &egui::Context, action: CleanAction) {
        // 按钮在只读与 AI 工作区视图下已经禁用；这里再挡一道，免得以后有人
        // 从别处调用时把不该改的稿子改了。
        if !self.doc.can_edit_body() {
            return;
        }
        let before = self.doc.generated_markdown.clone();
        let research = self.doc.draft.kind.is_research();
        let after = match action {
            CleanAction::NormalizeStructure => format_clean::normalize_structure(&before, research),
            CleanAction::NormalizeHeadings => format_clean::normalize_headings(&before, research),
            CleanAction::NormalizeLists => format_clean::normalize_lists(&before),
            CleanAction::NormalizeSpaces => clean::normalize_spaces(&before),
            CleanAction::NormalizePunctuation => clean::normalize_punctuation(&before),
            CleanAction::StripConverterNoise => clean::strip_converter_noise(&before),
            CleanAction::NormalizeTables => format_clean::normalize_tables(&before),
            CleanAction::CleanAll => {
                let text = clean::clean_before_structure(&before);
                // 引号只规范代码/公式/网址之外的普通文字，避免把 Mermaid 饼图的英文双引号
                // 和公式撇号改成中文弯引号。
                let text = crate::punctuation::normalize_quotes_outside_code(&text);
                let text = format_clean::normalize_structure(&text, research);
                tidy_blank_lines(&text)
            }
            CleanAction::NormalizeQuotes => {
                crate::punctuation::normalize_quotes_outside_code(&before)
            }
            CleanAction::TidyBlankLines => tidy_blank_lines(&before),
        };
        if after == before {
            *self.status = "没有可清理的内容。".into();
            return;
        }
        let changed = changed_line_count(&before, &after);
        let status = match action {
            CleanAction::NormalizeStructure => format!(
                "已按公文 Markdown 标准整理全文（{} 个正文标题，{changed} 行有变化）。",
                format_clean::heading_line_count(&after)
            ),
            CleanAction::NormalizeHeadings => format!(
                "已规范标题（{} 个正文标题，{changed} 行有变化）。",
                format_clean::heading_line_count(&after)
            ),
            CleanAction::NormalizeLists => format!("已规范列表写法（{changed} 行有变化）。"),
            CleanAction::NormalizeSpaces => format!("已清理 {changed} 行的多余空格与全角字符。"),
            CleanAction::NormalizePunctuation => format!("已规范 {changed} 行的标点。"),
            CleanAction::StripConverterNoise => format!("已删掉转换残留（{changed} 行有变化）。"),
            CleanAction::NormalizeTables => format!("已规范表格（{changed} 行有变化）。"),
            CleanAction::CleanAll => format!("已按顺序完成一轮规范（{changed} 行有变化）。"),
            CleanAction::NormalizeQuotes => {
                "已把正文引号规范为中文引号（代码与公式保持原样）。".to_string()
            }
            CleanAction::TidyBlankLines => "已清理多余空行与行尾空格。".to_string(),
        };
        let caret_before = crate::draft_page::editor_cursor(ctx, &before)
            .unwrap_or(0)
            .min(before.len());
        let caret_after = caret_before.min(after.len());
        if self.write_markdown_with_undo(ctx, after.clone(), caret_after..caret_after) {
            self.doc.batch_edit_undo = Some(crate::draft_page::BatchEditUndo {
                label: "本次规范".to_string(),
                before_markdown: before,
                after_markdown: after,
                caret_before,
                created_at: ctx.input(|input| input.time),
            });
            self.revalidate();
            *self.status = format!("{status}（可按 Ctrl+Z 或点右侧「撤销本次规范」恢复）");
        }
    }

    /// 审校：校验、文字复核、结果抽屉、查找替换与版本对照（字数统一在状态栏显示）。
    fn ribbon_review(&mut self, ui: &mut egui::Ui, flow: &mut RibbonFlow) {
        let has_draft = !self.doc.generated_markdown.trim().is_empty();

        flow.group(ui, |ui| {
            if ui
                .add_enabled(
                    has_draft,
                    theme::icon_text_button(theme::Icon::Refresh, "重新校验"),
                )
                .on_hover_text("按当前文档要素与规则重新检查一遍审校稿")
                .clicked()
            {
                self.revalidate();
                if !self.doc.warnings.is_empty() || !self.doc.revisions.is_empty() {
                    self.open_result_drawer();
                }
                *self.status = "已重新执行规则校验。".into();
            }
            // 复核紧挨着校验：两者产出的都是同一条总线上的建议，只是一个靠词表、
            // 一个靠小模型，用户不该为了它们跑两个地方。
            #[cfg(feature = "ai-workbench")]
            {
                let review_ready = has_draft
                    && self.doc.can_edit_body()
                    && self.config.revise_model.enabled
                    && !self.doc.busy;
                if ui
                    .add_enabled(
                        review_ready,
                        theme::icon_text_button(theme::Icon::Sparkles, "AI 文字复核"),
                    )
                    .on_hover_text("用小模型逐句检查语病，结果进修订建议，逐条确认后才改正文")
                    .on_disabled_hover_text(if self.config.revise_model.enabled {
                        "需要先有正文，且当前没有正在运行的任务"
                    } else {
                        "未启用：请在「AI 管理 → 文字复核」中配置复核用的小模型"
                    })
                    .clicked()
                {
                    self.start_model_review();
                }
            }
            let drawer_open = self.doc.result_drawer_open;
            let warnings_count = self.doc.warnings.len() + self.doc.revisions.pending_count();
            if ui
                .add(
                    theme::icon_text_button(
                        if warnings_count > 0 {
                            theme::Icon::TriangleAlert
                        } else {
                            theme::Icon::SquareCheck
                        },
                        "校验结果",
                    )
                    .selected(drawer_open),
                )
                .on_hover_text("开关右侧的审校提示抽屉")
                .clicked()
            {
                self.doc.result_drawer_open = !drawer_open;
            }
            self.warning_badge(ui);
        });
        flow.separator();

        flow.group(ui, |ui| {
            if ui
                .add(theme::icon_text_button(
                    if self.doc.can_edit_body() {
                        theme::Icon::Replace
                    } else {
                        theme::Icon::Search
                    },
                    if self.doc.can_edit_body() {
                        "查找替换"
                    } else {
                        "查找"
                    },
                ))
                .on_hover_text(format!(
                    "{}（{}）",
                    if self.doc.can_edit_body() {
                        "在审校稿里查找并替换"
                    } else {
                        "只读稿件仅支持查找定位"
                    },
                    theme::primary_shortcut("F")
                ))
                .clicked()
            {
                self.doc.markdown_find.open = true;
                self.doc.markdown_find.focus_query = true;
            }
        });
        flow.separator();

        // 字数统一由状态栏展示（只保留一个口径，不再在这里显示第二套含标点字符数）。
        flow.group(ui, |ui| {
            let diff_on = self.doc.preview_mode == PreviewMode::VersionDiff;
            if ui
                .add(theme::icon_text_button(theme::Icon::History, "版本对照").selected(diff_on))
                .on_hover_text(
                    "打开版本对照：左边看变更块与基准比较，右边看花脸稿预览；再点一次回到源码编辑",
                )
                .clicked()
            {
                if diff_on {
                    self.switch_preview_mode(PreviewMode::Source);
                } else {
                    self.switch_preview_mode(PreviewMode::VersionDiff);
                }
            }
        });
    }
}

/// 交叉引用下拉的三个筛选组：文章结构（部分、章、节、小节）、图、表。
#[derive(Clone, Copy, PartialEq, Eq)]
enum CrossrefGroup {
    Structure,
    Figure,
    Table,
    Box,
}

impl CrossrefGroup {
    const ALL: [Self; 4] = [Self::Structure, Self::Figure, Self::Table, Self::Box];

    fn of(kind: LabelKind) -> Self {
        match kind {
            LabelKind::Figure => Self::Figure,
            LabelKind::Table => Self::Table,
            LabelKind::Box => Self::Box,
            LabelKind::Part | LabelKind::Chapter | LabelKind::Section | LabelKind::Subsection => {
                Self::Structure
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Structure => "结构",
            Self::Figure => "图",
            Self::Table => "表",
            Self::Box => "文框",
        }
    }

    fn empty_hint(self) -> &'static str {
        match self {
            Self::Structure => "还没有带锚点的编号标题。在章、节标题行尾加 {#id}。",
            Self::Figure => "还没有带锚点的图。在有图注的图片行尾加 {#id}。",
            Self::Table => "还没有带锚点的表。在表题行尾加 {#id}。",
            Self::Box => "还没有带锚点的文框。在 `> [!专栏] 标题` 这类首行行尾加 {#id}。",
        }
    }
}

/// 交叉引用下拉的内容，返回选中目标的 id。
///
/// 候选在下拉展开时现算：`label_targets` 只走一遍解析、不排版，功能区每帧重画，
/// 下拉收着就一次都不算。选过的筛选组记在 egui 临时内存里，下次展开还停在那组。
fn crossref_menu(ui: &mut egui::Ui, markdown: &str) -> Option<String> {
    ui.set_min_width(320.0);
    let targets = preview::research_label_targets(markdown);
    // 挂在不编号标题、无图注图片或普通段落上的锚点没有号可引，不列出，只报个数。
    let unreferable = export::crossref::label_ids(markdown)
        .len()
        .saturating_sub(targets.len());
    if targets.is_empty() {
        ui.weak(if unreferable == 0 {
            "稿中还没有锚点。先用「锚点」在标题、表题、图片或文框首行行尾写一个。"
        } else {
            "稿中的锚点都不在编号标题、图注、表题或文框上，引用会印成 ??。"
        });
        return None;
    }

    let count = |group: CrossrefGroup| {
        targets
            .iter()
            .filter(|t| CrossrefGroup::of(t.kind) == group)
            .count()
    };
    let memory = egui::Id::unique("research-crossref-group");
    let mut group = ui
        .data(|data| data.get_temp::<CrossrefGroup>(memory))
        .or_else(|| {
            CrossrefGroup::ALL
                .into_iter()
                .find(|group| count(*group) > 0)
        })
        .unwrap_or(CrossrefGroup::Structure);
    theme::segmented(ui, |ui| {
        for candidate in CrossrefGroup::ALL {
            let label = format!("{} {}", candidate.label(), count(candidate));
            if ui.selectable_label(group == candidate, label).clicked() {
                group = candidate;
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(memory, group));
    ui.add_space(4.0);

    let mut chosen = None;
    let mut shown = targets
        .iter()
        .filter(|target| CrossrefGroup::of(target.kind) == group)
        .peekable();
    if shown.peek().is_none() {
        ui.weak(group.empty_hint());
    } else {
        theme::popup_scroll(320.0).show(ui, |ui| {
            for target in shown {
                if ui
                    .add(crossref_row(target, ui.available_width()))
                    .on_hover_text(format!("{{@{}}}", target.id))
                    .clicked()
                {
                    chosen = Some(target.id.clone());
                }
            }
        });
    }
    if unreferable > 0 {
        ui.separator();
        ui.weak(format!(
            "另有 {unreferable} 个锚点不在编号标题、图注或表题上，引用会印成 ??，未列出。"
        ));
    }
    // 重复定义的锚点菜单里只列第一处；多出来的会让导出 PDF 中止，这里也说一声，
    // 具体位置在审校抽屉里（`validator::research_anchor_notes`）。
    let duplicated = export::crossref::label_definitions(markdown)
        .len()
        .saturating_sub(export::crossref::label_ids(markdown).len());
    if duplicated > 0 {
        ui.separator();
        ui.colored_label(
            theme::warn(),
            format!("有 {duplicated} 处锚点与前面的 id 重复，导出 PDF 会中止；位置见审校提示。"),
        );
    }
    chosen
}

/// 一条可引目标：编号（加粗）、题名（淡色，过长截断）、右侧淡色分类。
/// 结构组按层级缩进，与导航大纲读起来是同一棵树。
fn crossref_row(target: &LabelTarget, width: f32) -> egui::Button<'static> {
    let indent = match target.kind {
        LabelKind::Section => 14.0,
        LabelKind::Subsection => 28.0,
        _ => 0.0,
    };
    let mut atoms = egui::Atoms::default();
    if indent > 0.0 {
        atoms.push_right(egui::Atom::default().atom_size(egui::vec2(indent, 0.0)));
    }
    atoms.push_right(egui::RichText::new(target.number.clone()).strong());
    atoms.push_right(
        egui::RichText::new(target.title.clone())
            .weak()
            .atom_shrink(true),
    );
    egui::Button::new(atoms)
        .right_text(egui::RichText::new(target.kind.label()).weak().small())
        .truncate()
        .corner_radius(theme::chrome_radius(5))
        .min_size(egui::vec2(width, 26.0))
}

/// 数一数两次文本之间有多少行发生了变化（含多出/少掉的行）。
///
/// 清洗命令只用来在状态栏报个大概的改动数，不要求精确到字符；行数不一致时
/// 把差出来的行也算进去。
fn changed_line_count(before: &str, after: &str) -> usize {
    let before: Vec<&str> = before.split('\n').collect();
    let after: Vec<&str> = after.split('\n').collect();
    let mut changed = before.len().abs_diff(after.len());
    changed += before
        .iter()
        .zip(after.iter())
        .filter(|(old, new)| old != new)
        .count();
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::FontConfig;

    /// 在一帧里画出交叉引用下拉，返回每段文字的（内容，左缘，右缘，纵坐标）。
    fn menu_texts(markdown: &str) -> Vec<(String, f32, f32, f32)> {
        let ctx = egui::Context::default();
        theme::configure_fonts(&ctx, &FontConfig::default());
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 800.0),
            )),
            ..Default::default()
        };
        let output = crate::test_support::run_ui(&ctx, raw, |ui| {
            ui.set_max_width(320.0);
            let _ = crossref_menu(ui, markdown);
        });
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_string(),
                    text.pos.x,
                    text.pos.x + text.galley.size().x,
                    text.pos.y,
                )),
                _ => None,
            })
            .collect()
    }

    fn left_of(texts: &[(String, f32, f32, f32)], text: &str) -> f32 {
        texts
            .iter()
            .find(|(t, ..)| t == text)
            .unwrap_or_else(|| panic!("没画出「{text}」：{texts:?}"))
            .1
    }

    /// 结构组按层级缩进；长题名截断在分类标签之前，不压到它身上。
    #[test]
    fn structure_rows_indent_by_level_and_long_titles_stop_before_the_tag() {
        let long = "一个非常非常非常非常非常非常非常长的小节标题用来测试截断";
        let markdown = format!(
            "<!-- [正文] -->\n\n## 研究背景 {{#b}}\n\n### 研究方法 {{#c}}\n\n\
             #### {long} {{#d}}\n\n![架构](a.png){{#e}}\n\n段落 {{#p}}\n"
        );
        let texts = menu_texts(&markdown);
        for tab in ["结构 3", "图 1", "表 0"] {
            left_of(&texts, tab);
        }
        let chapter = left_of(&texts, "第1章");
        let section = left_of(&texts, "1.1");
        let subsection = left_of(&texts, "1.1.1");
        assert!(chapter < section && section < subsection, "{texts:?}");
        let title_right = texts.iter().find(|(t, ..)| t == long).expect("长题名").2;
        assert!(title_right <= left_of(&texts, "小节"), "{texts:?}");
        // 图不在结构组里；挂在段落上的锚点只报个数。
        assert!(!texts.iter().any(|(t, ..)| t == "图 1.1"), "{texts:?}");
        assert!(texts.iter().any(|(t, ..)| t.starts_with("另有 1 个锚点")));
    }
}
