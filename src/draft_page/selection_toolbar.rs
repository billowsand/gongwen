//! 源码编辑框的选区悬浮工具条：选中文字后用一排图标就近完成加粗、楷体、
//! 居中/居右与两种复制。动作全部复用现有的格式写回与剪贴板入口，这里只负责
//! 显隐判定、定位与主题化的外观。

use crate::draft_page::markdown::{governing_align_marker, line_at_byte, line_ranges};
use crate::draft_page::{DraftPage, editor_id};
use crate::export::{self, LineAlign};
use crate::theme;
use eframe::egui;
use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use std::ops::Range;

const BUTTON_SIZE: f32 = 30.0;
const ICON_SIZE: f32 = 16.0;
const BUTTON_GAP: f32 = 2.0;
const SEPARATOR_WIDTH: f32 = 9.0;
const PAD_X: f32 = 6.0;
const PAD_Y: f32 = 4.0;
const BAR_GAP: f32 = 8.0;
const SCREEN_MARGIN: f32 = 8.0;

/// 浮条上一个按钮对应的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Bold,
    Emphasis,
    Align(LineAlign),
    Copy,
    CopyToSystem,
}

/// 选区当前对应的格式状态，用来点亮浮条上的按钮。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FormatFlags {
    pub bold: bool,
    pub emphasis: bool,
    pub align: Option<LineAlign>,
}

/// 编辑框在一帧里采集到的浮条输入；矩形都在屏幕坐标系。
pub(crate) struct Capture {
    pub selection: Option<Range<usize>>,
    pub rects: Vec<Rect>,
    pub clip_rect: Rect,
    pub pointer_in_editor: bool,
    pub pointer: Option<Pos2>,
    pub primary_pressed: bool,
    pub primary_down: bool,
    pub primary_released: bool,
    pub secondary_pressed: bool,
    pub text_changed: bool,
}

impl Capture {
    pub(crate) fn frame<'a>(
        &'a self,
        popup_open: bool,
        ime_composing: bool,
        text_dragging: bool,
        escape_dismiss: bool,
    ) -> FrameInfo<'a> {
        FrameInfo {
            selection: self.selection.clone(),
            rects: &self.rects,
            clip_rect: self.clip_rect,
            pointer_in_editor: self.pointer_in_editor,
            pointer: self.pointer,
            primary_pressed: self.primary_pressed,
            primary_down: self.primary_down,
            primary_released: self.primary_released,
            secondary_pressed: self.secondary_pressed,
            popup_open,
            ime_composing,
            text_dragging,
            text_changed: self.text_changed,
            escape_dismiss,
        }
    }
}

/// 浮条在一帧里拿到的输入。几何坐标都是屏幕坐标。
pub(crate) struct FrameInfo<'a> {
    pub selection: Option<Range<usize>>,
    pub rects: &'a [Rect],
    pub clip_rect: Rect,
    pub pointer_in_editor: bool,
    pub pointer: Option<Pos2>,
    pub primary_pressed: bool,
    pub primary_down: bool,
    pub primary_released: bool,
    pub secondary_pressed: bool,
    pub popup_open: bool,
    pub ime_composing: bool,
    pub text_dragging: bool,
    pub text_changed: bool,
    pub escape_dismiss: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelectionKey {
    range: Range<usize>,
    text_len: usize,
}

struct SelectionCache {
    range: Range<usize>,
    text_len: usize,
    non_whitespace: bool,
    flags: FormatFlags,
}

/// 每篇稿件各一份的浮条状态，只在内存里。
#[derive(Default)]
pub(crate) struct State {
    /// 主键已在编辑框内按下，正在等松开后决定要不要弹出。
    armed: bool,
    visible: bool,
    /// 按 Esc 或右键收起后，同一份选区不再自动弹出；选区变化即作废。
    dismissed: Option<SelectionKey>,
    /// 上一帧浮条外框；判断点击是在浮条上还是别处。
    last_bar_rect: Option<Rect>,
    cache: Option<SelectionCache>,
}

impl State {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn invalidate_cache(&mut self) {
        self.cache = None;
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(crate) fn flags(&self) -> FormatFlags {
        self.cache.as_ref().map_or_default(|cache| cache.flags)
    }

    /// 更新显隐与格式缓存；返回本帧是否应当绘制浮条。
    pub(crate) fn update(&mut self, frame: &FrameInfo<'_>, text: &str) -> bool {
        let selection = frame.selection.clone().filter(|range| {
            !range.is_empty()
                && range.start < range.end
                && range.end <= text.len()
                && text.is_char_boundary(range.start)
                && text.is_char_boundary(range.end)
        });
        let key = selection.as_ref().map(|range| SelectionKey {
            range: range.clone(),
            text_len: text.len(),
        });
        if self
            .dismissed
            .as_ref()
            .is_some_and(|dismissed| Some(dismissed) != key.as_ref())
        {
            self.dismissed = None;
        }

        let pointer_in_editor = frame.pointer_in_editor;
        let pointer_on_bar = frame
            .pointer
            .is_some_and(|pos| self.last_bar_rect.is_some_and(|rect| rect.contains(pos)));

        // 鼠标停在浮条上时工具提示本身也是 egui 弹层，不能因此把浮条藏掉。
        let blocking_popup = frame.popup_open && !pointer_on_bar;
        if blocking_popup || frame.secondary_pressed {
            if frame.secondary_pressed {
                self.dismissed = key.clone();
            }
            self.hide();
            self.armed = false;
        }
        if frame.escape_dismiss {
            self.dismissed = key.clone();
            self.hide();
            self.armed = false;
        }
        if frame.ime_composing || frame.text_dragging {
            self.hide();
            self.armed = false;
        }
        // 按下时 TextEdit 往往先把旧选区收成光标，这一帧的 `selection`
        // 是空的；必须先把「在编辑框里按下」记到 `armed`，否则拖选松开时
        // 永远等不到浮条。
        if frame.primary_pressed {
            if pointer_on_bar {
                // 点浮条自身不算重新选字。
                self.armed = false;
            } else {
                self.hide();
                self.armed = pointer_in_editor;
            }
        }
        if frame.primary_down && !pointer_on_bar {
            self.hide();
        }

        let Some(selection) = selection else {
            self.hide();
            if frame.primary_released && !pointer_on_bar {
                self.armed = false;
            }
            return false;
        };

        if frame.primary_released && !pointer_on_bar {
            let non_whitespace = text
                .get(selection.clone())
                .is_some_and(|selected| !selected.trim().is_empty());
            if self.armed
                && !frame.text_dragging
                && !frame.ime_composing
                && self.dismissed.as_ref() != key.as_ref()
                && non_whitespace
            {
                self.visible = true;
            }
            self.armed = false;
        }

        if self.visible {
            let refresh = frame.text_changed
                || self
                    .cache
                    .as_ref()
                    .is_none_or(|cache| cache.range != selection || cache.text_len != text.len());
            if refresh {
                self.cache = Some(SelectionCache {
                    range: selection.clone(),
                    text_len: text.len(),
                    non_whitespace: text
                        .get(selection.clone())
                        .is_some_and(|selected| !selected.trim().is_empty()),
                    flags: format_flags(text, &selection),
                });
            }
            let cache = self.cache.as_ref().expect("cache was just ensured");
            if !cache.non_whitespace
                || blocking_popup
                || frame.secondary_pressed
                || frame.escape_dismiss
                || frame.ime_composing
                || frame.text_dragging
            {
                self.hide();
            }
        }
        self.visible && !frame.rects.is_empty()
    }

    fn hide(&mut self) {
        self.visible = false;
        self.cache = None;
    }
}

/// 选区覆盖文字的格式状态：加粗/楷体看行内解析结果，对齐看所在行的管辖标记。
pub(crate) fn format_flags(text: &str, range: &Range<usize>) -> FormatFlags {
    if range.is_empty() || range.end > text.len() {
        return FormatFlags::default();
    }
    let Some(selected) = text.get(range.clone()) else {
        return FormatFlags::default();
    };
    if selected.is_empty() {
        return FormatFlags::default();
    }
    let mut covered = 0usize;
    let mut all_bold = true;
    let mut all_emphasis = true;
    for (span, _, bold, emphasis) in export::inline_char_spans(text) {
        if span.end > range.start && span.start < range.end {
            covered += 1;
            all_bold &= bold;
            all_emphasis &= emphasis;
        }
    }
    let bold = covered > 0 && all_bold;
    let emphasis = covered > 0 && all_emphasis;

    let lines = line_ranges(text);
    let first = line_at_byte(&lines, range.start);
    let last_byte = range
        .end
        .saturating_sub(1)
        .min(text.len().saturating_sub(1));
    let last = line_at_byte(&lines, last_byte);
    let mut align = None;
    let mut first_non_empty = true;
    for line in first..=last {
        let Some(source) = text.get(lines[line].clone()) else {
            continue;
        };
        if source.trim().is_empty() {
            continue;
        }
        let current = governing_align_marker(text, &lines, line).map(|(_, align)| align);
        if first_non_empty {
            align = current;
            first_non_empty = false;
        } else if current != align {
            align = None;
            break;
        }
    }
    FormatFlags {
        bold,
        emphasis,
        align,
    }
}

/// 把选区每行的矩形裁到编辑框可见区域里，只留下看得见的部分。
pub(crate) fn clip_selection_rects(rects: impl IntoIterator<Item = Rect>, clip: Rect) -> Vec<Rect> {
    rects
        .into_iter()
        .filter_map(|rect| {
            let clipped = rect.intersect(clip);
            (clipped.width() > 0.0 && clipped.height() > 0.0).then_some(clipped)
        })
        .collect()
}

/// 浮条尺寸；只按按钮数量算，避免为了定位先渲染一帧才知道宽高。
pub(crate) fn bar_size(editable: bool) -> Vec2 {
    let (buttons, separators) = if editable { (6usize, 2usize) } else { (2, 0) };
    let items = buttons + separators;
    let width = PAD_X * 2.0
        + buttons as f32 * BUTTON_SIZE
        + separators as f32 * SEPARATOR_WIDTH
        + items.saturating_sub(1) as f32 * BUTTON_GAP;
    Vec2::new(width, BUTTON_SIZE + PAD_Y * 2.0)
}

/// 默认放在选区上方居中；上方放不下就翻到下方，最后夹在窗口安全边距内。
pub(crate) fn place_bar(rects: &[Rect], clip_rect: Rect, screen: Rect, size: Vec2) -> Option<Pos2> {
    let first = *rects.first()?;
    let last = *rects.last()?;
    let union = rects.iter().fold(first, |union, rect| union.union(*rect));
    let min_left = screen.left() + SCREEN_MARGIN;
    let max_left = (screen.right() - SCREEN_MARGIN - size.x).max(min_left);
    let left = (union.center().x - size.x * 0.5).clamp(min_left, max_left);
    let min_top = screen.top() + SCREEN_MARGIN;
    let max_top = (screen.bottom() - SCREEN_MARGIN - size.y).max(min_top);
    let above = first.top() - BAR_GAP - size.y;
    let below = last.bottom() + BAR_GAP;
    let clip_top = clip_rect.top().max(min_top);
    let clip_bottom = clip_rect.bottom().min(screen.bottom() - SCREEN_MARGIN);
    let top = if above >= clip_top {
        above
    } else if below + size.y <= clip_bottom {
        below
    } else if above >= min_top {
        above
    } else if below <= max_top {
        below
    } else {
        above
    };
    Some(Pos2::new(left, top.clamp(min_top, max_top)))
}

fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

fn bar_fill() -> Color32 {
    with_alpha(
        theme::surface(),
        if theme::current().dark { 238 } else { 242 },
    )
}

fn bar_stroke() -> Color32 {
    // 直角外壳没有投影，描边要更实一点，否则浅色纸面上会糊掉。
    if theme::square_chrome() {
        with_alpha(theme::border_strong(), 232)
    } else {
        with_alpha(theme::border_strong(), 165)
    }
}

/// 按当前主题与选区状态画出悬浮工具条；点中按钮时返回动作和点击当时的选区。
pub(crate) fn show(
    ctx: &egui::Context,
    state: &mut State,
    frame: &FrameInfo<'_>,
    editable: bool,
    selection: Range<usize>,
) -> Option<(Action, Range<usize>)> {
    let size = bar_size(editable);
    let pos = place_bar(frame.rects, frame.clip_rect, ctx.content_rect(), size)?;
    let flags = state.flags();
    let mut action = None;
    let dark = theme::current().dark;
    let bar_rect = egui::Area::new(egui::Id::unique("gw-selection-toolbar"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .interactable(true)
        .show(ctx, |ui| {
            let outer = egui::Frame::new()
                .fill(bar_fill())
                .stroke(Stroke::new(1.0, bar_stroke()))
                .corner_radius(theme::chrome_radius(10))
                .shadow(theme::float_shadow(if dark { 96 } else { 28 }))
                .inner_margin(egui::Margin {
                    left: PAD_X as i8,
                    right: PAD_X as i8,
                    top: PAD_Y as i8,
                    bottom: PAD_Y as i8,
                });
            outer
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(BUTTON_GAP, 0.0);
                    ui.horizontal(|ui| {
                        if editable {
                            if toolbar_button(
                                ui,
                                theme::Icon::Bold,
                                flags.bold,
                                "加粗",
                                &format!("加粗（{}），再点一次取消", theme::primary_shortcut("B")),
                            )
                            .clicked()
                            {
                                action = Some(Action::Bold);
                            }
                            if toolbar_button(
                                ui,
                                theme::Icon::Italic,
                                flags.emphasis,
                                "楷体",
                                &format!(
                                    "楷体强调（{}），排楷体、不排斜体；再点一次取消",
                                    theme::primary_shortcut("I")
                                ),
                            )
                            .clicked()
                            {
                                action = Some(Action::Emphasis);
                            }
                            bar_separator(ui);
                            if toolbar_button(
                                ui,
                                theme::Icon::AlignCenter,
                                flags.align == Some(LineAlign::Center),
                                "居中",
                                "把选中的几行居中排，再点一次取消",
                            )
                            .clicked()
                            {
                                action = Some(Action::Align(LineAlign::Center));
                            }
                            if toolbar_button(
                                ui,
                                theme::Icon::AlignRight,
                                flags.align == Some(LineAlign::Right),
                                "居右",
                                "把选中的几行居右排，再点一次取消",
                            )
                            .clicked()
                            {
                                action = Some(Action::Align(LineAlign::Right));
                            }
                            bar_separator(ui);
                        }
                        if toolbar_button(
                            ui,
                            theme::Icon::Copy,
                            false,
                            "复制",
                            &format!(
                                "复制到应用内剪贴板，仅本程序内可粘贴（{}）",
                                theme::primary_shortcut("C")
                            ),
                        )
                        .clicked()
                        {
                            action = Some(Action::Copy);
                        }
                        if toolbar_button(
                            ui,
                            theme::Icon::ClipboardCopy,
                            false,
                            "外部复制",
                            &format!(
                                "复制到系统剪贴板，可粘贴到其他程序（{}）；外发前按安全策略确认",
                                theme::primary_shortcut("Shift+C")
                            ),
                        )
                        .clicked()
                        {
                            action = Some(Action::CopyToSystem);
                        }
                    });
                })
                .response
                .rect
        })
        .inner;
    state.last_bar_rect = Some(bar_rect);
    action.map(|action| (action, selection))
}

fn toolbar_button(
    ui: &mut egui::Ui,
    icon: theme::Icon,
    active: bool,
    label: &str,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(BUTTON_SIZE), egui::Sense::click());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if active {
        let base = if pressed {
            theme::accent_soft().lerp_to_gamma(theme::accent(), 0.18)
        } else if hovered {
            theme::accent_soft().lerp_to_gamma(theme::accent(), 0.08)
        } else {
            theme::accent_soft()
        };
        with_alpha(base, 238)
    } else if pressed {
        with_alpha(theme::surface_active(), 240)
    } else if hovered {
        with_alpha(theme::surface_hover(), 232)
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, theme::chrome_radius(6), fill);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            theme::chrome_radius(6),
            egui::Stroke::new(1.5, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
    let tint = if active {
        theme::accent()
    } else if hovered || pressed {
        theme::text()
    } else {
        theme::text_soft()
    };
    icon.image_sized(ICON_SIZE).tint(tint).paint_at(
        ui,
        Rect::from_center_size(rect.center(), Vec2::splat(ICON_SIZE)),
    );
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    response.on_hover_text(tooltip)
}

fn bar_separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(SEPARATOR_WIDTH, 18.0), egui::Sense::hover());
    ui.painter().rect_filled(
        Rect::from_center_size(rect.center(), egui::vec2(1.0, 18.0)),
        0.0,
        theme::border(),
    );
}

impl DraftPage<'_> {
    /// 执行悬浮工具条上的动作。动作按点击当时记下的选区快照执行，先把选区恢复到
    /// 编辑框状态再交给现有按钮入口，保证格式写回、撤销点与剪贴板边界完全一致。
    pub(crate) fn run_selection_toolbar_action(
        &mut self,
        ctx: &egui::Context,
        action: Action,
        selection: Range<usize>,
    ) {
        let text = &self.doc.generated_markdown;
        if selection.is_empty()
            || selection.end > text.len()
            || !text.is_char_boundary(selection.start)
            || !text.is_char_boundary(selection.end)
        {
            return;
        }
        crate::draft_page::editor::bind_editor(ctx, self.doc.key);
        ctx.memory_mut(|memory| memory.request_focus(editor_id()));
        let start = text[..selection.start].chars().count();
        let end = text[..selection.end].chars().count();
        let range = egui::text::CCursorRange::two(
            egui::text::CCursor::new(start),
            egui::text::CCursor::new(end),
        );
        let mut state = egui::TextEdit::load_state(ctx, editor_id()).unwrap_or_default();
        state.cursor.set_char_range(Some(range));
        state.store(ctx, editor_id());
        match action {
            Action::Bold => self.toggle_bold(ctx),
            Action::Emphasis => self.toggle_emphasis(ctx),
            Action::Align(align) => self.toggle_align(ctx, align),
            Action::Copy => {
                let selected = self.doc.generated_markdown[selection].to_string();
                ctx.copy_text(selected);
                *self.status = "已复制到应用内剪贴板（仅本程序内可粘贴）。".into();
            }
            Action::CopyToSystem => {
                let selected = self.doc.generated_markdown[selection].to_string();
                crate::app::clipboard::request_system_copy(ctx, selected);
            }
        }
        self.doc.selection_toolbar.invalidate_cache();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
    }

    fn frame<'a>(selection: Option<Range<usize>>, rects: &'a [Rect]) -> FrameInfo<'a> {
        FrameInfo {
            selection,
            rects,
            clip_rect: rect(0.0, 0.0, 600.0, 400.0),
            pointer_in_editor: true,
            pointer: Some(egui::pos2(50.0, 10.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            secondary_pressed: false,
            popup_open: false,
            ime_composing: false,
            text_dragging: false,
            text_changed: false,
            escape_dismiss: false,
        }
    }

    #[test]
    fn bar_sits_above_the_selection_centred() {
        let rects = [rect(100.0, 160.0, 120.0, 20.0)];
        let screen = rect(0.0, 0.0, 800.0, 600.0);
        let size = bar_size(true);
        let pos = place_bar(&rects, rect(0.0, 0.0, 800.0, 600.0), screen, size).unwrap();
        assert_eq!(pos.x, 160.0 - size.x / 2.0);
        assert_eq!(pos.y, 160.0 - BAR_GAP - size.y);
    }

    #[test]
    fn bar_flips_below_when_top_is_crowded_and_stays_inside_screen() {
        let size = bar_size(true);
        let screen = rect(0.0, 0.0, 800.0, 600.0);
        let rects = [rect(0.0, 10.0, 80.0, 20.0)];
        let pos = place_bar(&rects, screen, screen, size).unwrap();
        assert_eq!(pos.y, 10.0 + 20.0 + BAR_GAP, "上方放不下时应翻到选区下方");
        assert_eq!(pos.x, SCREEN_MARGIN, "左侧不能越过窗口安全边距");

        let rects = [rect(760.0, 560.0, 40.0, 20.0)];
        let pos = place_bar(&rects, screen, screen, size).unwrap();
        assert_eq!(pos.x, 800.0 - SCREEN_MARGIN - size.x);
        assert!(pos.y + size.y <= 600.0 - SCREEN_MARGIN + 0.01);
    }

    #[test]
    fn empty_selection_rects_cannot_place_the_bar() {
        let screen = rect(0.0, 0.0, 800.0, 600.0);
        assert!(place_bar(&[], screen, screen, bar_size(true)).is_none());
    }

    #[test]
    fn clipping_keeps_only_visible_parts_of_multiline_selection() {
        let clip = rect(0.0, 50.0, 600.0, 200.0);
        let parts = clip_selection_rects(
            [
                rect(10.0, 20.0, 100.0, 20.0),
                rect(10.0, 70.0, 100.0, 20.0),
                rect(10.0, 300.0, 100.0, 20.0),
            ],
            clip,
        );
        assert_eq!(parts, vec![rect(10.0, 70.0, 100.0, 20.0)]);
    }

    #[test]
    fn bar_size_matches_button_groups() {
        assert_eq!(bar_size(true), egui::vec2(224.0, 38.0));
        assert_eq!(bar_size(false), egui::vec2(74.0, 38.0));
    }

    #[test]
    fn format_flags_report_bold_emphasis_and_alignment() {
        let text = "**重点**和*楷体*";
        let bold_start = text.find("重点").unwrap();
        let bold = format_flags(text, &(bold_start..bold_start + "重点".len()));
        assert!(bold.bold && !bold.emphasis);

        let kai_start = text.find("楷体").unwrap();
        let kai = format_flags(text, &(kai_start..kai_start + "楷体".len()));
        assert!(!kai.bold && kai.emphasis);

        let aligned = "<!-- [居中] -->\n甲乙\n丙丁";
        let start = aligned.find("甲乙").unwrap();
        let flags = format_flags(aligned, &(start..aligned.len()));
        assert_eq!(flags.align, Some(LineAlign::Center));
    }

    #[test]
    fn mouse_selection_reveals_on_release_and_stays_hidden_while_dragging() {
        let text = "甲乙丙丁";
        let rects = [rect(20.0, 100.0, 80.0, 20.0)];
        let mut state = State::default();
        let mut f = frame(Some(0..12), &rects);
        f.pointer = Some(egui::pos2(50.0, 110.0));
        f.primary_pressed = true;
        f.primary_down = true;
        assert!(!state.update(&f, text), "按下拖选时不应弹出");
        f.primary_pressed = false;
        f.primary_down = false;
        f.primary_released = true;
        assert!(state.update(&f, text), "松开后应弹出");
        // 后续普通帧保持显示。
        f.primary_released = false;
        assert!(state.update(&f, text));
    }

    #[test]
    fn drag_selection_reveals_even_though_press_frame_collapses_the_old_selection() {
        // 真实 TextEdit 在按下的那一帧会先把光标落到点击处，选区为空；
        // 后面拖动几帧才有非空选区，松开时仍应记得这次是在编辑框里按下的。
        let text = "甲乙丙丁";
        let rects = [rect(20.0, 100.0, 80.0, 20.0)];
        let mut state = State::default();

        let mut press = frame(None, &[]);
        press.pointer_in_editor = true;
        press.primary_pressed = true;
        press.primary_down = true;
        assert!(!state.update(&press, text));

        let mut dragging = frame(Some(0..6), &rects);
        dragging.pointer_in_editor = true;
        dragging.primary_down = true;
        assert!(!state.update(&dragging, text), "拖动中不应弹出");

        let mut release = frame(Some(0..12), &rects);
        release.pointer_in_editor = true;
        release.primary_released = true;
        assert!(state.update(&release, text), "松开后应弹出");
    }

    #[test]
    fn programmatic_or_whitespace_selection_does_not_reveal() {
        let rects = [rect(20.0, 100.0, 80.0, 20.0)];
        let mut state = State::default();
        let f = frame(Some(0..3), &rects);
        assert!(!state.update(&f, "甲乙丙丁"), "没有鼠标松开就不弹出");

        let mut f = frame(Some(0..1), &rects);
        f.pointer = Some(egui::pos2(50.0, 110.0));
        f.primary_pressed = true;
        f.primary_released = true;
        assert!(!state.update(&f, "  甲乙"), "空白选区不弹出");
    }

    #[test]
    fn escape_and_right_click_dismiss_until_the_selection_changes() {
        let text = "甲乙丙丁";
        let rects = [rect(20.0, 100.0, 80.0, 20.0)];
        let mut state = State::default();
        let mut f = frame(Some(0..6), &rects);
        f.pointer = Some(egui::pos2(50.0, 110.0));
        f.primary_pressed = true;
        f.primary_released = true;
        assert!(state.update(&f, text));
        f.primary_pressed = false;
        f.primary_released = false;

        f.escape_dismiss = true;
        assert!(!state.update(&f, text));
        f.escape_dismiss = false;
        assert!(!state.update(&f, text), "同一份选区不应自动再弹出");

        // 新选区重新选一次仍能出现。
        let mut fresh = frame(Some(6..12), &rects);
        fresh.pointer = Some(egui::pos2(50.0, 110.0));
        fresh.primary_pressed = true;
        fresh.primary_released = true;
        assert!(state.update(&fresh, text));

        let mut right = frame(Some(6..12), &rects);
        right.secondary_pressed = true;
        assert!(!state.update(&right, text));
        right.secondary_pressed = false;
        assert!(!state.update(&right, text));
    }

    #[test]
    fn invisible_selection_suspends_but_keeps_the_bar_state() {
        let text = "甲乙丙丁";
        let rects = [rect(20.0, 100.0, 80.0, 20.0)];
        let mut state = State::default();
        let mut f = frame(Some(0..6), &rects);
        f.pointer = Some(egui::pos2(50.0, 110.0));
        f.primary_pressed = true;
        f.primary_released = true;
        assert!(state.update(&f, text));
        f.primary_pressed = false;
        f.primary_released = false;
        let hidden = frame(Some(0..6), &[]);
        assert!(!state.update(&hidden, text));
        assert!(state.update(&f, text), "滚回可见区域后应恢复显示");
    }
}
