//! 编辑器绘制：行号、混合装饰、Markdown 编辑器、版式渲染与审校提示。
//!
//! 由 src/draft_page.rs 拆分而来：本文件是模块 `draft_page::editor`，与其它子模块共享
//! `draft_page` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::visible_rows;
use crate::draft_page::candidates;
use crate::draft_page::caret::show_with_glyph_caret;
use crate::draft_page::citation_marks::CardAction;
use crate::draft_page::markdown::byte_at_char;
use crate::draft_page::references::CitationIndex;
use crate::draft_page::selection::{SelectionRequest, store_editor_range};
use crate::draft_page::selection_toolbar;
use crate::draft_page::{
    DraftPage, PreviewMode, PreviewScroll, continue_ordered_list, editor_cursor, editor_selection,
    jump_to_source, select_source_range,
};
use crate::export;
use crate::models::{EDITOR_FONT_SIZE_MAX, EDITOR_FONT_SIZE_MIN, EditorFontScheme};
use crate::preview;
use crate::storage;
use crate::theme;
use crate::units::UnitDisplay;
use eframe::egui;
use std::cell::RefCell;
use std::ops::Range;
use std::sync::Arc;

/// 正文还空着的时候，源码区画的那句提示。
///
/// 空目录面板的图标提示也用这一句，改口径时两处一起变。
pub(crate) const EMPTY_HINT: &str = "输入 # 标题后，目录会自动出现";

/// 当前帧 TextEdit 的实际选区；拖拽期间不能只读上一帧存下的光标状态。
fn output_selection(text: &str, output: &egui::text_edit::TextEditOutput) -> Option<Range<usize>> {
    let range = output.cursor_range?;
    let primary = byte_at_char(text, range.primary.index.0);
    let secondary = byte_at_char(text, range.secondary.index.0);
    (primary != secondary).then_some(primary.min(secondary)..primary.max(secondary))
}

/// 无焦点时把保留下来的选区画在文字下面。
///
/// egui 只在编辑框有焦点时画选区。这里按 galley 的行几何算出选区的矩形，
/// 交给编辑框事先占好的绘制槽位，避免重复绘制文字、盖住语法高亮。
fn selection_rects(
    galley: &egui::Galley,
    range: egui::text::CCursorRange,
    origin: egui::Pos2,
) -> Vec<egui::Rect> {
    let [min, max] = range.sorted_cursors();
    let min = galley.layout_from_cursor(min);
    let max = galley.layout_from_cursor(max);
    let text_origin = origin.to_vec2() - egui::vec2(galley.rect.left(), 0.0);
    let mut rects = Vec::new();
    for row_index in min.row..=max.row {
        let Some(placed) = galley.rows.get(row_index) else {
            break;
        };
        let row = &placed.row;
        let left = if row_index == min.row {
            row.x_offset(min.column)
        } else {
            0.0
        };
        let right = if row_index == max.row {
            row.x_offset(max.column)
        } else {
            row.size.x
                + if placed.ends_with_newline {
                    row.size.y * 0.5
                } else {
                    0.0
                }
        };
        let rect = egui::Rect::from_min_max(egui::pos2(left, 0.0), egui::pos2(right, row.size.y))
            .translate(placed.pos.to_vec2())
            .translate(text_origin);
        rects.push(rect);
    }
    rects
}

/// TextEdit 目前只支持拖动选区端点，按在已有选区里仍会重新选字。
/// 这里保存按下时的选区，在松开前恢复它，并在落点确定后一次性移动正文。
pub(crate) struct TextDrag {
    source: Range<usize>,
    original: String,
    press_cursor: egui::text::CCursor,
    press_pos: egui::Pos2,
    moved: bool,
}

fn restore_drag_selection(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    range: egui::text::CCursorRange,
) {
    let mut state = output.state.clone();
    state.cursor.set_char_range(Some(range));
    state.store(ui.ctx(), editor_id());
}

/// 从屏幕坐标换算成 Markdown 字符位置，软换行也复用 TextEdit 的 galley。
fn drag_cursor_at(
    output: &egui::text_edit::TextEditOutput,
    pos: egui::Pos2,
) -> egui::text::CCursor {
    output.galley.cursor_from_pos(pos - output.galley_pos)
}

struct DropLocation {
    byte: usize,
    caret: egui::Rect,
}

/// 落点只认编辑框的可见区域，避免鼠标移到侧栏或滚动区外时误插入。
fn drag_drop_location(
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    visible: egui::Rect,
    pos: egui::Pos2,
) -> Option<DropLocation> {
    if !visible.contains(pos) {
        return None;
    }
    let cursor = drag_cursor_at(output, pos);
    Some(DropLocation {
        byte: byte_at_char(text, cursor.index.0),
        caret: output
            .galley
            .pos_from_cursor(cursor)
            .translate(output.galley_pos.to_vec2()),
    })
}

/// 浮卡只显示一个短摘录；换行用可见符号表示，不让长段正文盖住落点。
fn drag_excerpt(selected: &str) -> (String, String) {
    let mut excerpt = String::new();
    let mut shown = 0usize;
    for ch in selected.chars() {
        if ch == '\r' {
            continue;
        }
        if shown == 18 {
            excerpt.push('…');
            break;
        }
        excerpt.push(if ch == '\n' { '↵' } else { ch });
        shown += 1;
    }
    let lines = selected.split('\n').count();
    let chars = selected.chars().filter(|ch| !ch.is_whitespace()).count();
    let detail = if lines > 1 {
        format!("{lines} 行 · {chars} 字")
    } else {
        format!("{chars} 字")
    };
    (excerpt, detail)
}

fn drag_card_rect(pointer: egui::Pos2, size: egui::Vec2, screen: egui::Rect) -> egui::Rect {
    let mut left = pointer.x + 16.0;
    if left + size.x > screen.right() - 8.0 {
        left = pointer.x - size.x - 16.0;
    }
    let mut top = pointer.y + 18.0;
    if top + size.y > screen.bottom() - 8.0 {
        top = pointer.y - size.y - 14.0;
    }
    let left = left.clamp(
        screen.left() + 8.0,
        (screen.right() - size.x - 8.0).max(screen.left() + 8.0),
    );
    let top = top.clamp(
        screen.top() + 8.0,
        (screen.bottom() - size.y - 8.0).max(screen.top() + 8.0),
    );
    egui::Rect::from_min_size(egui::pos2(left, top), size)
}

/// 浮卡不参与命中测试；鼠标点仍直接交给编辑器的 galley 决定落点。
fn paint_drag_card(
    ctx: &egui::Context,
    pointer: egui::Pos2,
    selected: &str,
    status: &str,
    valid: bool,
) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("gw-markdown-drag-card"),
    ));
    let (excerpt, detail) = drag_excerpt(selected);
    let first = painter.layout_no_wrap(excerpt, egui::FontId::proportional(13.0), theme::text());
    let second = painter.layout_no_wrap(
        format!("{detail} · {status}"),
        egui::FontId::proportional(11.0),
        theme::text_muted(),
    );
    let size = egui::vec2(
        first.size().x.max(second.size().x) + 24.0,
        first.size().y + second.size().y + 20.0,
    );
    let rect = drag_card_rect(pointer, size, ctx.content_rect());
    painter.rect_filled(
        rect.translate(egui::vec2(0.0, 3.0)),
        theme::chrome_radius(7),
        egui::Color32::from_black_alpha(32),
    );
    painter.rect_filled(rect, theme::chrome_radius(7), theme::surface());
    painter.rect_stroke(
        rect,
        theme::chrome_radius(7),
        egui::Stroke::new(
            1.0,
            if valid {
                theme::accent()
            } else {
                theme::border_strong()
            },
        ),
        egui::StrokeKind::Inside,
    );
    let second_y = 10.0 + first.size().y;
    painter.galley(rect.min + egui::vec2(12.0, 8.0), first, theme::text());
    painter.galley(
        rect.min + egui::vec2(12.0, second_y),
        second,
        theme::text_muted(),
    );
}

fn scroll_drag_edge(ui: &egui::Ui, visible: egui::Rect, pos: egui::Pos2) {
    if pos.x < visible.left()
        || pos.x > visible.right()
        || pos.y < visible.top() - 20.0
        || pos.y > visible.bottom() + 20.0
    {
        return;
    }
    let band = 28.0;
    let near_top = ((visible.top() + band - pos.y) / band).clamp(0.0, 1.0);
    let near_bottom = ((pos.y - visible.bottom() + band) / band).clamp(0.0, 1.0);
    let delta = (near_top - near_bottom) * 14.0;
    if delta.abs() > 0.5 {
        ui.scroll_with_delta(egui::vec2(0.0, delta));
    }
}

fn paint_drop_marker(ui: &egui::Ui, visible: egui::Rect, caret: egui::Rect) {
    let painter = ui.painter_at(visible);
    let x = caret.left();
    let top = caret.top();
    painter.line_segment(
        [egui::pos2(x, top + 4.0), egui::pos2(x, caret.bottom())],
        egui::Stroke::new(2.0, theme::accent()),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(x - 4.0, top),
            egui::pos2(x + 4.0, top),
            egui::pos2(x, top + 5.0),
        ],
        theme::accent(),
        egui::Stroke::NONE,
    ));
}

/// 返回移动后的全文与新选区。落在原选区内（含两端）不改正文。
fn moved_text(text: &str, source: Range<usize>, target: usize) -> Option<(String, Range<usize>)> {
    if source.is_empty()
        || source.end > text.len()
        || target > text.len()
        || !text.is_char_boundary(source.start)
        || !text.is_char_boundary(source.end)
        || !text.is_char_boundary(target)
        || (source.start..=source.end).contains(&target)
    {
        return None;
    }
    let selected = &text[source.clone()];
    let insert_at = if target > source.end {
        target - selected.len()
    } else {
        target
    };
    let mut updated = text.to_owned();
    updated.replace_range(source, "");
    updated.insert_str(insert_at, selected);
    Some((updated, insert_at..insert_at + selected.len()))
}

/// 每帧在 TextEdit 绘制后处理按下、拖动、松开；返回需要提交的单次编辑。
fn handle_text_drag(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    drag: &mut Option<TextDrag>,
    before: Option<egui::text::CCursorRange>,
    editable: bool,
    paint: Option<(&Arc<egui::Galley>, egui::Color32)>,
) -> Option<(String, Range<usize>)> {
    if !editable {
        *drag = None;
        return None;
    }
    let (pressed, down, released, pos, shift) = ui.input(|input| {
        (
            input.pointer.button_pressed(egui::PointerButton::Primary),
            input.pointer.button_down(egui::PointerButton::Primary),
            input.pointer.button_released(egui::PointerButton::Primary),
            input.pointer.latest_pos(),
            input.modifiers.shift,
        )
    });
    let visible = output.response.rect.intersect(ui.clip_rect());
    if pressed
        && !shift
        && let (Some(pos), Some(range)) = (pos, before.filter(|range| !range.is_empty()))
        && visible.contains(pos)
    {
        let cursor = drag_cursor_at(output, pos);
        let [start, end] = range.sorted_cursors();
        if (start.index.0..end.index.0).contains(&cursor.index.0) {
            *drag = Some(TextDrag {
                source: byte_at_char(text, start.index.0)..byte_at_char(text, end.index.0),
                original: text.to_owned(),
                press_cursor: cursor,
                press_pos: pos,
                moved: false,
            });
        }
    }
    if drag.is_none()
        && let (Some(pos), Some(range)) = (pos, before.filter(|range| !range.is_empty()))
        && visible.contains(pos)
    {
        let index = drag_cursor_at(output, pos).index.0;
        let [start, end] = range.sorted_cursors();
        if (start.index.0..end.index.0).contains(&index) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
        }
    }
    let active = drag.as_mut()?;
    if active.original != text {
        *drag = None;
        return None;
    }
    let start = egui::text::CCursor::new(text[..active.source.start].chars().count());
    let end = egui::text::CCursor::new(text[..active.source.end].chars().count());
    let selection = egui::text::CCursorRange::two(start, end);
    if down {
        if pos.is_some_and(|pos| pos.distance(active.press_pos) > 4.0) {
            active.moved = true;
        }
        restore_drag_selection(ui, output, selection);
        // TextEdit 本帧已画了它自己的拖选范围。用布局器留的干净 galley
        // 覆画原选区，避免源文字在拖动中消失或出现另一块错误选区。
        if let Some((clean_galley, background)) = paint {
            let painter = ui.painter_at(output.text_clip_rect);
            painter.rect_filled(output.text_clip_rect, 0.0, background);
            let mut galley = Arc::clone(clean_galley);
            egui::text_selection::visuals::paint_text_selection(
                &mut galley,
                ui.visuals(),
                &selection,
                None,
            );
            painter.galley(
                output.galley_pos - egui::vec2(galley.rect.left(), 0.0),
                galley,
                theme::text(),
            );
        }
        if active.moved
            && let Some(pos) = pos
        {
            scroll_drag_edge(ui, visible, pos);
            let location = drag_drop_location(output, text, visible, pos);
            let valid = location.as_ref().is_some_and(|location| {
                !(active.source.start..=active.source.end).contains(&location.byte)
            });
            if valid && let Some(location) = location {
                paint_drop_marker(ui, visible, location.caret);
            }
            let status = if valid {
                "移到此处"
            } else if visible.contains(pos) {
                "原位置"
            } else {
                "移出编辑区"
            };
            paint_drag_card(
                ui.ctx(),
                pos,
                &active.original[active.source.clone()],
                status,
                valid,
            );
            ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
        }
        ui.ctx().request_repaint();
        return None;
    }
    let active = drag.take()?;
    if !released {
        return None;
    }
    if !active.moved {
        restore_drag_selection(
            ui,
            output,
            egui::text::CCursorRange::one(active.press_cursor),
        );
        return None;
    }
    restore_drag_selection(ui, output, selection);
    let location = drag_drop_location(output, text, visible, pos?)?;
    moved_text(text, active.source, location.byte)
}

#[cfg(test)]
mod text_drag_tests {
    use super::*;

    #[test]
    fn moving_chinese_selection_adjusts_the_destination() {
        let text = "甲乙丙丁戊";
        assert_eq!(
            moved_text(text, 3..9, text.len()),
            Some(("甲丁戊乙丙".to_owned(), 9..15))
        );
        assert_eq!(
            moved_text(text, 6..12, 0),
            Some(("丙丁甲乙戊".to_owned(), 0..6))
        );
        assert_eq!(moved_text(text, 3..9, 6), None);
        assert_eq!(moved_text(text, 3..9, 3), None);
        assert_eq!(moved_text(text, 3..9, 9), None);
        assert_eq!(moved_text(text, 1..9, 0), None);
    }

    #[test]
    fn drag_card_stays_on_screen_and_summarizes_long_text() {
        let (excerpt, detail) = drag_excerpt("第一行\n第二行很长很长很长很长很长很长很长");
        assert!(excerpt.contains('↵'));
        assert!(excerpt.ends_with('…'));
        assert!(detail.starts_with("2 行"));
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let card = drag_card_rect(egui::pos2(390.0, 290.0), egui::vec2(180.0, 44.0), screen);
        assert!(screen.contains_rect(card));
        assert!(card.right() < 390.0);
        assert!(card.bottom() < 290.0);
    }

    #[test]
    fn pointer_drag_moves_existing_selection() {
        let ctx = egui::Context::default();
        let mut text = "甲乙丙丁".to_owned();
        let mut drag = None;
        let mut clock = 0.0;
        {
            let mut frame = |events: Vec<egui::Event>| {
                clock += 0.05;
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 300.0),
                    )),
                    time: Some(clock),
                    events,
                    ..Default::default()
                };
                let mut positions = [egui::Pos2::ZERO; 3];
                let output = crate::test_support::run_ui(&ctx, raw, |ui| {
                    let before = candidates::selection_before_show(ui.ctx(), editor_id());
                    let output = egui::TextEdit::multiline(&mut text)
                        .id(editor_id())
                        .desired_width(400.0)
                        .show(ui);
                    for (slot, index) in [(0, 1), (1, 2), (2, 4)] {
                        positions[slot] = output
                            .galley
                            .pos_from_cursor(egui::text::CCursor::new(index))
                            .min
                            + output.galley_pos.to_vec2()
                            + egui::vec2(2.0, 5.0);
                    }
                    if let Some((updated, range)) =
                        handle_text_drag(ui, &output, &text, &mut drag, before, true, None)
                    {
                        crate::draft_page::diff_editor::replace_with_undo(
                            ui.ctx(),
                            &mut text,
                            updated,
                            range.end,
                        );
                    }
                });
                (positions, output, text.clone())
            };
            let [start, middle, end] = frame(Vec::new()).0;
            let mut state = egui::TextEdit::load_state(&ctx, editor_id()).unwrap();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(1),
                    egui::text::CCursor::new(3),
                )));
            state.store(&ctx, editor_id());
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
            let (_, inside, _) = frame(vec![egui::Event::PointerMoved(middle)]);
            assert!(inside.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains("原位置"))
            }));
            assert_eq!(frame(vec![button(middle, false)]).2, "甲乙丙丁");
            let outside = egui::pos2(500.0, 250.0);
            frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
            let (_, outside_frame, _) = frame(vec![egui::Event::PointerMoved(outside)]);
            assert!(outside_frame.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains("移出编辑区"))
            }));
            assert_eq!(frame(vec![button(outside, false)]).2, "甲乙丙丁");
            frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
            let (_, dragging, _) = frame(vec![egui::Event::PointerMoved(end)]);
            assert!(dragging.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains("移到此处"))
            }));
            frame(vec![button(end, false)]);
        }
        assert_eq!(text, "甲丁乙丙");
    }
}

/// 在公文预览里点中的那一块：记下它在 Markdown 中的字节范围，以及点击当时
/// 这段范围里的原文。
pub(crate) struct PreviewAnchor {
    pub(crate) range: Range<usize>,
    pub(crate) text: String,
}

impl PreviewAnchor {
    /// 正文改过之后，旧的字节范围可能越界、落在字符中间，或者已经指向别的内容。
    /// 只有范围内的原文仍与点击时一致，才认为锚点还指着同一段；`str::get`
    /// 顺带挡掉越界和非字符边界，避免把半个汉字切开。
    pub(crate) fn range_in(&self, text: &str) -> Option<Range<usize>> {
        (text.get(self.range.clone()) == Some(self.text.as_str())).then(|| self.range.clone())
    }
}

/// 审校区编辑框的固定 id：预览点击回跳时要按它取回光标状态。
pub(crate) fn editor_id() -> egui::Id {
    egui::Id::unique("gw-markdown-editor")
}

/// 版本对照里的可编辑 diff 编辑框使用独立 Id：不与源码编辑框共用光标与撤销器，
/// 避免在版本对照里编辑/撤销污染正文源码编辑器（也避免 Ctrl+I 等全局快捷键误判焦点）。
pub(crate) fn diff_editor_id() -> egui::Id {
    egui::Id::unique("gw-diff-editor")
}

const EDITOR_OWNER_KEY: &str = "gw_editor_owner_doc_key";
const DIFF_EDITOR_OWNER_KEY: &str = "gw_diff_editor_owner_doc_key";

fn doc_editor_state_id(key: crate::draft_page::DocKey) -> egui::Id {
    egui::Id::unique(("gw_doc_editor_state", key))
}

fn doc_diff_editor_state_id(key: crate::draft_page::DocKey) -> egui::Id {
    egui::Id::unique(("gw_doc_diff_editor_state", key))
}

/// 当前源码编辑框状态绑定的稿件 DocKey（未绑定过则为 None）。
pub(crate) fn current_editor_owner(ctx: &egui::Context) -> Option<crate::draft_page::DocKey> {
    ctx.data(|data| data.get_temp::<u64>(egui::Id::unique(EDITOR_OWNER_KEY)))
}

/// 把共用 widget Id 的源码编辑框状态绑定到指定稿件（全版本通用，不受 ai-workbench 限制）。
///
/// 切换前把 `editor_id()` 的当前 TextEditState（含撤销器、光标）按旧稿件 DocKey 存入
/// egui 临时数据；切到目标稿件时恢复目标稿件存档（首次绑定且无旧主时沿用当前状态）。
pub(crate) fn bind_editor(ctx: &egui::Context, key: crate::draft_page::DocKey) {
    let owner_id = egui::Id::unique(EDITOR_OWNER_KEY);
    let previous = ctx.data(|data| data.get_temp::<u64>(owner_id));
    if previous == Some(key) {
        return;
    }
    if let Some(prev_key) = previous {
        if let Some(state) = egui::TextEdit::load_state(ctx, editor_id()) {
            ctx.data_mut(|data| data.insert_temp(doc_editor_state_id(prev_key), state));
        }
        let restored = ctx
            .data(|data| data.get_temp::<egui::text_edit::TextEditState>(doc_editor_state_id(key)))
            .unwrap_or_default();
        restored.store(ctx, editor_id());
    } else if let Some(saved) =
        ctx.data(|data| data.get_temp::<egui::text_edit::TextEditState>(doc_editor_state_id(key)))
    {
        saved.store(ctx, editor_id());
    }
    ctx.data_mut(|data| data.insert_temp(owner_id, key));
}

/// 把版本对照 diff 编辑框的状态（光标、选区、撤销器）也按稿件 DocKey 隔离。
///
/// diff 编辑框有独立 widget Id，不复用源码编辑框；但同样不能一篇稿一个全局
/// 撤销器——切稿后按 Ctrl+Z 会把上一篇留在 Undoer 里的正文恢复到当前稿。
/// 每篇稿件有自己的存档；没打开过版本对照的稿件从空状态开始，绝不继承别的稿。
pub(crate) fn bind_diff_editor(ctx: &egui::Context, key: crate::draft_page::DocKey) {
    let owner_id = egui::Id::unique(DIFF_EDITOR_OWNER_KEY);
    let previous = ctx.data(|data| data.get_temp::<u64>(owner_id));
    if previous == Some(key) {
        return;
    }
    if let Some(prev_key) = previous {
        if let Some(state) = egui::TextEdit::load_state(ctx, diff_editor_id()) {
            ctx.data_mut(|data| data.insert_temp(doc_diff_editor_state_id(prev_key), state));
        }
        let restored = ctx
            .data(|data| {
                data.get_temp::<egui::text_edit::TextEditState>(doc_diff_editor_state_id(key))
            })
            .unwrap_or_default();
        restored.store(ctx, diff_editor_id());
    } else if let Some(saved) = ctx
        .data(|data| data.get_temp::<egui::text_edit::TextEditState>(doc_diff_editor_state_id(key)))
    {
        saved.store(ctx, diff_editor_id());
    } else {
        // 首次打开 diff 编辑框：清掉可能残留的全局状态，以空撤销器起步。
        egui::text_edit::TextEditState::default().store(ctx, diff_editor_id());
    }
    ctx.data_mut(|data| data.insert_temp(owner_id, key));
}

/// 在属于 `key` 的 TextEditState 上执行操作。
///
/// - `active_now = true`：`key` 是当前前台展示的稿件，先把源码编辑框绑定到 `key`，
///   修改 `editor_id()` 对应状态并写回；
/// - `active_now = false`：`key` 是后台标签（如后台导入完成回调），只读写它在内存里
///   的独立存档，**绝不加载、修改或覆盖前台 `editor_id()` 的状态与撤销器**。
pub(crate) fn with_doc_editor_state<R>(
    ctx: &egui::Context,
    key: crate::draft_page::DocKey,
    active_now: bool,
    f: impl FnOnce(&mut egui::text_edit::TextEditState) -> R,
) -> R {
    if active_now {
        bind_editor(ctx, key);
        let mut state = egui::TextEdit::load_state(ctx, editor_id()).unwrap_or_default();
        let out = f(&mut state);
        state.store(ctx, editor_id());
        out
    } else {
        let mut state = ctx
            .data(|data| data.get_temp::<egui::text_edit::TextEditState>(doc_editor_state_id(key)))
            .unwrap_or_default();
        let out = f(&mut state);
        ctx.data_mut(|data| data.insert_temp(doc_editor_state_id(key), state));
        out
    }
}

pub(crate) fn source_line_at_char(text: &str, char_index: usize) -> usize {
    text.chars()
        .take(char_index.min(text.chars().count()))
        .filter(|ch| *ch == '\n')
        .count()
}

/// 编辑光标所在 Markdown 源码行的字节范围，不包含行尾换行符。
pub(crate) fn source_line_range_at_char(text: &str, char_index: usize) -> Range<usize> {
    let offset = text
        .char_indices()
        .nth(char_index)
        .map_or(text.len(), |(offset, _)| offset);
    let start = text[..offset].rfind('\n').map_or(0, |index| index + 1);
    let end = text[offset..]
        .find('\n')
        .map_or(text.len(), |index| offset + index);
    let current = start..end;
    if text
        .get(current.clone())
        .is_some_and(|line| !line.trim().is_empty())
    {
        return current;
    }
    let lines = export::source_lines(text);
    lines
        .iter()
        .find(|(line_start, line)| *line_start > start && !line.trim().is_empty())
        .or_else(|| {
            lines
                .iter()
                .rev()
                .find(|(line_start, line)| *line_start < start && !line.trim().is_empty())
        })
        .map_or(current, |(line_start, line)| {
            *line_start..*line_start + line.len()
        })
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) struct EditorLineVisual {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
}

#[cfg(test)]
pub(crate) fn editor_line_visuals(
    output: &egui::text_edit::TextEditOutput,
) -> Vec<EditorLineVisual> {
    let mut lines = Vec::new();
    let mut top = None;
    let mut bottom = output.galley_pos.y;
    for placed in &output.galley.rows {
        let row_top = output.galley_pos.y + placed.pos.y;
        let row_bottom = row_top + placed.size.y;
        top.get_or_insert(row_top);
        bottom = row_bottom;
        if placed.ends_with_newline {
            let top = top.take().unwrap_or(row_top);
            lines.push(EditorLineVisual { top, bottom });
        }
    }
    if let Some(top) = top {
        lines.push(EditorLineVisual { top, bottom });
    }
    lines
}

/// 按 galley 的实际行高绘制源码行号。一个 Markdown 段落自动换行时，
/// 只在第一个视觉行旁显示编号，不把软换行误当成新的源码行。
/// 行号字号跟随编辑器正文字号（略小两档），避免调大正文后行号显得突兀；
/// `family` 由调用方按模式给定——源码模式用编辑器字体族，行号和正文的数字
/// 才是同一副字面。
pub(crate) fn paint_editor_line_numbers(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    font_size: f32,
    family: egui::FontFamily,
) {
    let x = output.galley_pos.x - 10.0;
    let painter = ui.painter();
    let font = egui::FontId::new(font_size, family);
    // 只画裁剪框内的视觉行：长文档几千行时不再每帧 layout 全部行号。
    let clip_top = ui.clip_rect().top() - output.galley_pos.y;
    let clip_bottom = ui.clip_rect().bottom() - output.galley_pos.y;
    // partition_point 按行底部坐标单调递增求可视起点。
    let start_row = output
        .galley
        .rows
        .partition_point(|row| row.pos.y + row.size.y < clip_top);
    let end_row = output
        .galley
        .rows
        .partition_point(|row| row.pos.y <= clip_bottom)
        .max(start_row);
    // index 与原全量遍历同步：原逻辑在 first（首行或上一行末尾换行）时先 index += 1 再画。
    let newline_before = output.galley.rows[..start_row]
        .iter()
        .filter(|row| row.ends_with_newline)
        .count();
    let mut index = newline_before;
    let mut first = start_row == 0 || output.galley.rows[start_row - 1].ends_with_newline;
    for row in &output.galley.rows[start_row..end_row] {
        if first {
            index += 1;
            let number =
                painter.layout_no_wrap(index.to_string(), font.clone(), theme::text_muted());
            let number_baseline = number.rows[0].glyphs[0].pos.y;
            let baseline = row.glyphs.iter().map(|glyph| glyph.pos.y).reduce(f32::max);
            let y = output.galley_pos.y
                + row.pos.y
                + baseline.map_or_else(
                    || (row.size.y - number.size().y) * 0.5,
                    |baseline| baseline - number_baseline,
                );
            painter.galley(
                egui::pos2(x - number.size().x, y),
                number,
                theme::text_muted(),
            );
        }
        first = row.ends_with_newline;
    }
}

/// 空稿时在正文原点画一句提示。
///
/// 不用 `TextEdit::hint_text`：那份提示固定按界面默认字体与行高排、贴行框顶端，
/// 既不吃编辑器字体方案，也不吃主题行距，看着像别人正文里的一行字。这里按正文的
/// 排版排一遍、落在同一个原点，所以调字号、换字面、切主题它都跟着正文走，各主题也
/// 是同一句、同一副样子。
///
/// 提示占的是 `hint_slot` 这个先占下的绘制位：光标与输入法候选由后面绘制的编辑框
/// 盖在上面，点进空稿时光标不会被提示语遮住。
fn paint_editor_empty_hint(
    ui: &egui::Ui,
    hint_slot: egui::layers::ShapeIdx,
    output: &egui::text_edit::TextEditOutput,
    wrap_width: f32,
    font_size: f32,
    scheme: &EditorFontScheme,
) {
    let color = theme::text_muted();
    let galley =
        crate::highlight::placeholder_galley(ui, EMPTY_HINT, wrap_width, font_size, scheme, color);
    ui.painter().set(
        hint_slot,
        egui::Shape::Text(egui::epaint::TextShape::new(
            output.galley_pos,
            galley,
            color,
        )),
    );
}

/// 是否走「同一张纸 + 贴边纸签」的 AI 写作版面。
///
/// 锤子稿纸是纸面隐喻的主题：正文与 AI 工作稿必须落在同一张纸上，切换才不会
/// 从纸掉到木纹上。版式模式本身是一张虚拟 A4，只在正看 AI 稿时借用这张纸；
/// 其它主题保持原来的标签行，不动它们的界面语义。
#[cfg(feature = "ai-workbench")]
pub(super) fn uses_workspace_sheet(
    smartisan: bool,
    preview: PreviewMode,
    has_workspace: bool,
    workspace_open: bool,
) -> bool {
    smartisan && has_workspace && (preview == PreviewMode::Source || workspace_open)
}

impl DraftPage<'_> {
    pub(crate) fn open_result_drawer(&mut self) {
        self.doc.result_drawer_open = true;
    }

    pub(crate) fn preview_ui(&mut self, ui: &mut egui::Ui) {
        if self.doc.markdown_find.open && !self.doc.ai_workspace_open() {
            egui::Panel::top("preview_find")
                .frame(theme::panel(theme::surface(), 12))
                .show(ui, |ui| self.markdown_find_ui(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::canvas()))
            .show(ui, |ui| {
                // 木纹先占槽位垫在最底下，等正文排完、知道哪块被卡片盖住再填。
                let wood = ui.painter().add(egui::Shape::Noop);
                let region = ui.max_rect();
                // 候选区挂在编辑区底部，对照模式下横跨源码与版式两栏。
                // 没有条目时不画：编辑区底缘不再留出空条，状态栏入口也
                // 一并隐藏；用户移入第一条之后，面板和入口自动出现。
                if self.candidates_available() && !self.doc.candidates.items.is_empty() {
                    self.candidate_panel_ui(ui);
                }
                let cover = self.preview_body_ui(ui);
                theme::smartisan::wood_around(ui.painter(), wood, region, cover);
            });
    }

    /// 返回正文里不透明、会把底板整片盖住的区域。
    fn preview_body_ui(&mut self, ui: &mut egui::Ui) -> Option<egui::Rect> {
        #[cfg(feature = "ai-workbench")]
        if uses_workspace_sheet(
            theme::smartisan::active(),
            self.doc.preview_mode,
            self.doc.ai_panel.workspace_turn_id().is_some(),
            self.doc.ai_panel.workspace_view.is_some(),
        ) && let Some(paper) = self.smartisan_workspace_sheet_ui(ui)
        {
            return Some(paper);
        }
        #[cfg(feature = "ai-workbench")]
        if self.ai_workspace_ui(ui) {
            return None;
        }
        match self.doc.preview_mode {
            PreviewMode::Source => return Some(self.source_editor_ui(ui, theme::PANE_GAP)),
            PreviewMode::Rendered => {
                let region = ui.max_rect();
                self.markdown_render(ui);
                // 必须排在预览之后：标题的屏幕位置是回查预览本帧注册的
                // widget 得来的，先画就只能拿到上一帧的版面。
                self.navigator_overlay(ui, region);
            }
            PreviewMode::VersionDiff => self.version_diff_mode_ui(ui),
            PreviewMode::Split => {
                // 锤子主题下两栏窗格不填底色，透出的就是外层那张木纹，不再各铺一层。
                theme::configure_comparison_scroll(ui);
                let source = egui::Panel::left("preview_split")
                    .default_size(420.0)
                    .size_range(280.0..=900.0)
                    .frame(theme::comparison_pane(false))
                    .show(ui, |ui| self.markdown_editor(ui));
                if theme::square_chrome() || theme::smartisan::active() {
                    // 面板保留原生分隔线与调宽热区，三个小点仅提示它可以拖动。
                    let center = source.response.rect.right_center();
                    for offset in [-4.0, 0.0, 4.0] {
                        ui.painter().circle_filled(
                            center + egui::vec2(0.0, offset),
                            1.0,
                            theme::text_muted().gamma_multiply(0.5),
                        );
                    }
                }
                egui::CentralPanel::default()
                    .frame(theme::comparison_pane(true))
                    .show(ui, |ui| {
                        let region = ui.max_rect();
                        self.markdown_render(ui);
                        self.navigator_overlay(ui, region);
                    });
            }
        }
        None
    }

    /// 返回是否点了关闭按钮——关闭请求由 `create_ui` 在面板动画之外落地，
    /// 闭包内直接改 `self.doc.result_drawer_open` 会被局部副本写回覆盖。
    pub(crate) fn result_drawer_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut close_requested = false;
        let mut copy_all = false;
        // 标题与关闭按钮独占一行——右侧抽屉只有 300 点上下，挤不下一整排。
        ui.horizontal(|ui| {
            // 抽屉里现在有两类东西：能一键改的修订建议，和只能提请注意的要素
            // 提示。标题按两者之和数，否则用户看见徽章写 8 条、点进来只数出 3 条。
            let total = self.doc.warnings.len() + self.doc.revisions.pending_count();
            ui.strong(if total == 0 {
                "审校提示".to_string()
            } else {
                format!("审校提示 {total}")
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(ui, theme::Icon::X, "关闭审校提示（Esc）").clicked() {
                    close_requested = true;
                }
                // 提示常要贴给别人或贴进聊天里问，逐条右键复制之外再给一个整份复制。
                let copyable = self.doc.export_error.is_some() || !self.doc.warnings.is_empty();
                if copyable
                    && theme::icon_button_with_tip(
                        ui,
                        theme::Icon::ClipboardCopy,
                        "复制全部审校提示",
                        "复制到系统剪贴板，方便粘贴到外部聊天或文档（外发前按安全策略确认）",
                    )
                    .clicked()
                {
                    copy_all = true;
                }
            });
        });
        if copy_all {
            crate::app::clipboard::request_system_copy(ui.ctx(), self.warnings_text());
            *self.status = "已请求复制审校提示到系统剪贴板，请按提示确认外发风险。".into();
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("warning_result_scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                // 导出失败的原因原先挂在"导出文件"页上，那一页去掉后改挂这里，
                // 否则只剩状态栏一闪而过的一行，看不到全文。
                if let Some(error) = &self.doc.export_error {
                    egui::Frame::new()
                        .fill(theme::danger_soft())
                        .stroke(egui::Stroke::new(1.0, theme::danger().gamma_multiply(0.35)))
                        .corner_radius(theme::chrome_radius(8))
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                egui::RichText::new("导出失败")
                                    .color(theme::danger())
                                    .strong(),
                            );
                            let response = ui
                                .add(
                                    egui::Label::new(
                                        egui::RichText::new(error).color(theme::text_soft()),
                                    )
                                    .wrap_mode(egui::TextWrapMode::Wrap),
                                )
                                .on_hover_text("右键可复制错误详情");
                            copy_menu(&response, error, self.status);
                        });
                    ui.add_space(8.0);
                }
                // 修订建议排在最前面：它是这个抽屉里唯一「点一下就能改好」的
                // 部分，压在一串只能看的提示下面等于没有。
                let has_revisions = self.doc.revisions.pending_count() > 0
                    || self.doc.revisions.applied_count() > 0;
                self.revisions_ui(ui);
                // 两段都在时才分栏标注，否则空抽屉里会出现「要素与版式提示 0」
                // 紧跟着「暂无审校提示」这种自相矛盾的两行。
                if has_revisions {
                    if self.doc.warnings.is_empty() {
                        return;
                    }
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.strong(format!("要素与版式提示 {}", self.doc.warnings.len()));
                    ui.add_space(4.0);
                }
                self.warnings_ui(ui);
            });
        close_requested
    }

    /// Markdown 源码编辑框，带语法高亮。
    pub(crate) fn markdown_editor(&mut self, ui: &mut egui::Ui) {
        bind_editor(ui.ctx(), self.doc.key);
        let source_mode = self.doc.preview_mode == PreviewMode::Source;
        let source_scroll_request = source_mode
            .then(|| self.doc.source_minimap.requested_offset.take())
            .flatten();
        let mut source_content = crate::draft_page::source_nav::SourceMiniContent::default();
        // 行数必须在进入 ScrollArea 之前算：滚动方向上的 available_height
        // 是无穷大，拿进去算会得到 usize::MAX 行，整个界面将无法布局。
        let rows = visible_rows(ui);
        let editable = self.doc.can_edit_body();
        // 规范键入的列表编号标点，由 TextEdit 正常写入正文并管理光标与撤销。
        super::list_period::normalize_editor_events(ui, &self.doc.generated_markdown, editable);
        // 空列表项与空标题的层级快捷键在 TextEdit 之前处理；边界提示写入状态栏。
        if let Some(message) =
            super::list_keys::handle_tab(ui, &mut self.doc.generated_markdown, editable)
            && !message.is_empty()
        {
            *self.status = message.to_string();
        }
        // 合法表格单元格内的普通 Enter 写入 Markdown 硬换行；先于 TextEdit 消费，
        // 由 replace_with_undo 记录成一个撤销步骤。Shift+Enter 与 IME 提交不接管。
        super::editor_keys::table_enter(ui, &mut self.doc.generated_markdown, editable);
        // TextEdit 本身只会插入普通换行；在焦点确实位于有序列表、且没有选区时，
        // 抢在它之前消费 Enter，完成 Markdown 编辑器惯用的续号/空项退出行为。
        let editor_focused = ui.ctx().memory(|memory| memory.has_focus(editor_id()));
        let ime_composing =
            super::editor_keys::ime_composition_blocks_input(ui.ctx(), editor_focused);
        let ordered_enter = if editable
            && editor_focused
            && !ime_composing
            && ui.input(|input| {
                input.key_pressed(egui::Key::Enter) && input.modifiers == egui::Modifiers::NONE
            })
            && editor_selection(ui.ctx(), &self.doc.generated_markdown)
                .is_some_and(|range| range.is_empty())
        {
            editor_cursor(ui.ctx(), &self.doc.generated_markdown)
                .and_then(|cursor| continue_ordered_list(&self.doc.generated_markdown, cursor))
        } else {
            None
        };
        if let Some((updated, cursor)) = ordered_enter
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        {
            crate::draft_page::diff_editor::replace_with_undo(
                ui.ctx(),
                &mut self.doc.generated_markdown,
                updated,
                cursor,
            );
            self.doc.pending_source_jump = Some(cursor);
        }
        // 拆开借用：编辑框要可变借文本，布局器要可变借高亮缓存。
        let jump = self.doc.pending_source_jump.take();
        let selection = self.doc.pending_source_selection.take();
        let reveal = std::mem::take(&mut self.doc.pending_source_reveal);
        let selection_requested = selection.as_ref().is_some_and(|range| !range.is_empty());
        let jump_requested = jump.is_some() && !selection_requested;
        let programmatic_source_move = jump.is_some() || selection.is_some();
        // 编辑框可能上一帧还停着选区、这一帧焦点已经被功能区拿走。先按稿件记下的
        // 选区把编辑框状态补回去，后面的选字、拖选与右键菜单才能接着用。
        if !programmatic_source_move
            && !ui.ctx().memory(|memory| memory.has_focus(editor_id()))
            && let Some(range) = self
                .doc
                .editor_selection
                .range_in(&self.doc.generated_markdown)
        {
            store_editor_range(ui.ctx(), range);
        }
        let selected_before = if self.doc.preview_mode == PreviewMode::Split {
            editor_selection(ui.ctx(), &self.doc.generated_markdown)
                .filter(|range| !range.is_empty())
                .or_else(|| selection.clone().filter(|range| !range.is_empty()))
        } else {
            None
        };
        let anchor = selected_before
            .is_none()
            .then(|| {
                self.doc
                    .preview_anchor
                    .as_ref()
                    .and_then(|anchor| anchor.range_in(&self.doc.generated_markdown))
            })
            .flatten();
        let search_matches = if self.doc.markdown_find.open {
            self.doc
                .markdown_find
                .matches(&self.doc.generated_markdown)
                .0
        } else {
            std::sync::Arc::new(Vec::new())
        };
        let show_line_numbers = self.config.show_editor_line_numbers;
        let editor_font_size = self
            .config
            .editor_font_size
            .clamp(EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX);
        let line_number_size = (editor_font_size - 2.0).max(9.0);
        // 公文引用的来源清单：第一次用到时读稿件库，读不出来就按空清单只画线。
        if self.doc.citation_index.is_none() {
            let own = self.doc.manuscript_id;
            self.doc.citation_index = Some(
                self.store
                    .as_deref_mut()
                    .and_then(|store| CitationIndex::load(store, own).ok())
                    .unwrap_or_default(),
            );
        }
        let citation_index = self.doc.citation_index.as_ref();
        let mut citation_action = None;
        // 研究报告的 `[@key]` 画线与悬停卡要看文献库；库按 .bib 内容缓存，这里只取一下。
        let research_uses_bib =
            self.doc.draft.kind.is_research() && self.doc.generated_markdown.contains('@');
        let bib = &self.doc.draft.research.bibliography_content;
        let bib_library =
            research_uses_bib.then(|| crate::export::bibliography::library_with_hash(bib));
        let text = &mut self.doc.generated_markdown;
        let selection_memory = &mut self.doc.editor_selection;
        let highlighter = &mut self.doc.highlighter;
        let editor_fonts = self.config.editor_fonts;
        // 研究报告的 mdx 扩展标记（{#id}、{@id}、[@key]、[^id]:(…)）只在
        // 源码高亮里上色；在闭包外先算成 bool，避免闭包再去借 self.doc。
        let research = self.doc.draft.kind.is_research();
        let mut cursor_follow = None;
        let mut selected_after = None;
        let mut drag_move = None;
        let selection_before = candidates::selection_before_show(ui.ctx(), editor_id());
        let mut menu_action = None;
        let clean_galley = RefCell::new(None);
        // 无焦点时 egui 不画选区。这里先在正文下面占一个槽位，等选区和正文对完账，
        // 再把要保留的选区铺进去，不覆盖文字和语法高亮。
        let mut selection_backdrop = None;
        let mut selection_background = None;
        let mut selection_geometry = None;
        let mut editor_focused_at_draw = false;
        let mut toolbar_capture: Option<selection_toolbar::Capture> = None;
        // 空稿提示语按正文的换行宽度排，与真敲出来的字同一行宽。
        let wrap_width = std::cell::Cell::new(f32::INFINITY);
        let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, width: f32| {
            wrap_width.set(width);
            let galley = highlighter.layout(
                ui,
                buffer.as_str(),
                width,
                editor_font_size,
                anchor.as_ref(),
                search_matches.as_slice(),
                &editor_fonts,
                research,
            );
            *clean_galley.borrow_mut() = Some(Arc::clone(&galley));
            galley
        };

        // 直角外壳的外层窗格已描边，正文只保留填色与留白，避免双层边框。
        let source_frame = if theme::smartisan::active() && source_mode {
            // 源码模式外层已是一整张稿本，正文不再加第二层纸框和阴影。
            egui::Frame::NONE.inner_margin(egui::Margin {
                left: 18,
                right: 12,
                top: 18,
                bottom: 16,
            })
        } else if theme::smartisan::active() {
            theme::smartisan::source_frame()
        } else if theme::square_chrome() {
            theme::card().stroke(egui::Stroke::NONE)
        } else {
            theme::card()
        };
        let source_scroll = source_frame
            .show(ui, |ui| {
                if theme::smartisan::active() && source_mode {
                    ui.spacing_mut().scroll.bar_width = 5.0;
                }
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt("preview_scroll")
                    .auto_shrink([false; 2]);
                if source_mode
                    && (self.doc.source_minimap.visible
                        || (theme::smartisan::active() && text.trim().is_empty()))
                {
                    scroll = scroll.scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                    );
                }
                if let Some(offset) = source_scroll_request {
                    scroll = scroll.vertical_scroll_offset(offset);
                }
                let scrolled = scroll.show(ui, |ui| {
                    let paper_slot = ui.painter().add(egui::Shape::Noop);
                    let paper_rect = egui::Rect::from_min_max(
                        ui.max_rect().min,
                        egui::pos2(ui.max_rect().right(), ui.clip_rect().bottom()),
                    );
                    let mut show_editor = |ui: &mut egui::Ui| {
                        selection_backdrop = Some(ui.painter().add(egui::Shape::Noop));
                        let (output, selection_bg) = ui
                            .scope(|ui| {
                                if self.doc.preview_mode == PreviewMode::Split {
                                    ui.visuals_mut().selection.bg_fill = theme::md::selection_bg();
                                    ui.visuals_mut().selection.stroke.color = theme::text();
                                }
                                let hint_slot = ui.painter().add(egui::Shape::Noop);
                                let output = show_with_glyph_caret(ui, editable, |ui| {
                                    egui::TextEdit::multiline(text)
                                        .id(editor_id())
                                        .interactive(editable)
                                        .frame(egui::Frame::NONE)
                                        .code_editor()
                                        .layouter(&mut layouter)
                                        .desired_width(f32::INFINITY)
                                        .desired_rows(rows)
                                        .show(ui)
                                });
                                if editable && text.is_empty() {
                                    paint_editor_empty_hint(
                                        ui,
                                        hint_slot,
                                        &output,
                                        wrap_width.get(),
                                        editor_font_size,
                                        &editor_fonts,
                                    );
                                }
                                (output, ui.visuals().selection.bg_fill)
                            })
                            .inner;
                        selection_background = Some(selection_bg);
                        output
                    };
                    let output = if show_line_numbers || theme::smartisan::manuscript_active() {
                        ui.horizontal_top(|ui| {
                            ui.add_space(38.0);
                            show_editor(ui)
                        })
                        .inner
                    } else {
                        show_editor(ui)
                    };
                    editor_focused_at_draw = output.response.has_focus();
                    selection_geometry = Some((output.galley.clone(), output.galley_pos));
                    theme::smartisan::manuscript(
                        ui.painter(),
                        paper_slot,
                        paper_rect,
                        &output,
                        show_line_numbers,
                    );
                    // 菜单上下文只在右键按下那一帧算一次并缓存，菜单后续帧直接读缓存，
                    // 避免普通帧每帧查表格解析或图片元数据。
                    let menu_cache_id = egui::Id::unique(("gw-editor-menu-context", self.doc.key));
                    if output.response.secondary_clicked()
                        || menu_ctx_cached(ui.ctx(), menu_cache_id).is_none()
                    {
                        let cursor_byte = editor_cursor(ui.ctx(), text);
                        let img_info =
                            cursor_byte.and_then(|b| super::image_dialog::image_line_info(text, b));
                        let in_table = cursor_byte
                            .and_then(|b| super::table::table_at(text, b))
                            .is_some();
                        let numbered_table = cursor_byte
                            .and_then(|b| super::table::numbered_table_at(text, b))
                            .unwrap_or(false);
                        let ctx_snapshot = candidates::EditorMenuContext {
                            in_table,
                            numbered_table,
                            image_line: img_info.is_some(),
                            image_is_pdf: img_info.is_some_and(|(pdf, _)| pdf),
                            image_has_caption: img_info.is_some_and(|(_, alt)| alt),
                            has_local_clipboard: crate::app::clipboard::has_local_clipboard(
                                ui.ctx(),
                            ),
                        };
                        ui.ctx().data_mut(|data| {
                            data.insert_temp(menu_cache_id, ctx_snapshot);
                        });
                    }
                    let menu_ctx = menu_ctx_cached(ui.ctx(), menu_cache_id).unwrap_or_default();
                    menu_action = candidates::editor_context_menu(
                        ui,
                        &output,
                        selection_before,
                        editable,
                        menu_ctx,
                    );
                    drag_move = handle_text_drag(
                        ui,
                        &output,
                        text,
                        &mut self.doc.text_drag,
                        selection_before,
                        editable,
                        clean_galley
                            .borrow()
                            .as_ref()
                            .map(|galley| (galley, theme::surface())),
                    );
                    if let Some(index) = citation_index
                        && self.doc.text_drag.is_none()
                    {
                        citation_action =
                            super::citation_marks::show(ui, &output, text, index, editable);
                    }
                    if let Some((library, bib_hash)) = &bib_library
                        && self.doc.text_drag.is_none()
                    {
                        let ctx = ui.ctx().clone();
                        let markdown: &str = text;
                        super::bib_marks::show(ui, &output, markdown, library, *bib_hash, || {
                            crate::preview::research_citations(&ctx, markdown, bib)
                        });
                    }
                    // 图片悬停缩略预览只在源码单栏模式开启；对照、版式预览与版本对照都不弹。
                    if source_mode {
                        super::image_hover::show(
                            ui,
                            &output,
                            text,
                            self.doc.text_drag.is_some(),
                            &mut self.doc.image_hover,
                        );
                    } else {
                        self.doc.image_hover.reset();
                    }
                    // Ctrl+滚轮调整源码字号：按住 Ctrl（mac 为 Cmd）时 egui 把滚动量
                    // 报成 zoom_delta，滚动区不会同时滚动，两者天然不冲突。
                    let zoom_delta = ui.ctx().input(|input| input.zoom_delta());
                    if zoom_delta != 1.0 && output.response.hovered() {
                        let size = ((editor_font_size * zoom_delta * 2.0).round() / 2.0)
                            .clamp(EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX);
                        if size != self.config.editor_font_size {
                            self.config.editor_font_size = size;
                            // 滚轮连续变化合并到后台一次写盘，不占界面线程序列化整份配置。
                            let _ = storage::schedule_preference_save(move |c| {
                                c.editor_font_size = size
                            });
                        }
                    }
                    if show_line_numbers {
                        paint_editor_line_numbers(
                            ui,
                            &output,
                            line_number_size,
                            egui::FontFamily::Name(theme::EDITOR_FONT_FAMILY.into()),
                        );
                    }
                    if source_mode {
                        source_content = self.doc.source_minimap.capture_rows(
                            text,
                            &output,
                            &self.doc.source_outline,
                            clean_galley.borrow().clone(),
                        );
                    }
                    if let Some(range) = selection {
                        select_source_range(ui, &output, text, range);
                    } else if let Some(offset) = jump {
                        jump_to_source(ui, &output, text, offset);
                    }
                    // 查找命中、功能区加粗等程序动作会明确重设选区或光标；其余时候
                    // 编辑框失焦只是焦点去了功能区，选区必须原样保留。
                    let request = if selection_requested {
                        SelectionRequest::Select
                    } else if jump_requested {
                        SelectionRequest::Caret
                    } else {
                        SelectionRequest::Preserve
                    };
                    let live_selection = selection_memory.reconcile(
                        ui.ctx(),
                        text,
                        output.response.has_focus(),
                        request,
                    );
                    let visible_clip = ui.clip_rect().intersect(ui.ctx().content_rect());
                    let live_range = live_selection.filter(|range| !range.is_empty());
                    let rects = live_range.map_or_else(Vec::new, |range| {
                        selection_toolbar::clip_selection_rects(
                            selection_rects(&output.galley, range, output.galley_pos),
                            visible_clip,
                        )
                    });
                    let pointer = ui.input(|input| {
                        (
                            input
                                .pointer
                                .interact_pos()
                                .or_else(|| input.pointer.latest_pos()),
                            input.pointer.button_pressed(egui::PointerButton::Primary),
                            input.pointer.primary_down(),
                            input.pointer.primary_released(),
                            input.pointer.button_pressed(egui::PointerButton::Secondary),
                        )
                    });
                    toolbar_capture = Some(selection_toolbar::Capture {
                        selection: live_range
                            .map(|range| candidates::ccursor_range_bytes(text, range)),
                        rects,
                        clip_rect: visible_clip,
                        pointer_in_editor: output.response.contains_pointer(),
                        pointer: pointer.0,
                        primary_pressed: pointer.1,
                        primary_down: pointer.2,
                        primary_released: pointer.3,
                        secondary_pressed: pointer.4,
                        text_changed: output.response.changed(),
                    });
                    if reveal {
                        // 换模式重排后光标可能滚出了视野：拉回来并恢复焦点，
                        // 让用户接着刚才的位置改。本帧另有跳转/选区请求时以
                        // 它们为准，它们自己会滚动。
                        ui.ctx()
                            .memory_mut(|memory| memory.request_focus(editor_id()));
                        if !programmatic_source_move
                            && let Some(cursor) = output.cursor_range.map(|range| range.primary)
                        {
                            let rect = output
                                .galley
                                .pos_from_cursor(cursor)
                                .translate(output.galley_pos.to_vec2());
                            ui.scroll_to_rect(rect, None);
                        }
                    }
                    if !programmatic_source_move
                        && self.doc.preview_mode == PreviewMode::Split
                        && output.response.has_focus()
                    {
                        selected_after = output_selection(text, &output);
                        cursor_follow = selected_after
                            .is_none()
                            .then(|| {
                                output.cursor_range.map(|range| {
                                    source_line_range_at_char(text, range.primary.index.0)
                                })
                            })
                            .flatten();
                    } else if self.doc.preview_mode == PreviewMode::Split {
                        selected_after = output_selection(text, &output).or_else(|| {
                            editor_selection(ui.ctx(), text).filter(|range| !range.is_empty())
                        });
                    }
                });
                (
                    scrolled.state.clamped_offset().y,
                    scrolled.content_size.y,
                    scrolled.inner_rect.top(),
                    scrolled.inner_rect.height(),
                )
            })
            .inner;
        if source_mode {
            let first_layout =
                self.doc.source_minimap.rows.is_empty() && !source_content.rows.is_empty();
            self.doc.source_minimap.update(
                source_content,
                source_scroll.0,
                source_scroll.1,
                source_scroll.2,
                source_scroll.3,
            );
            if first_layout {
                ui.ctx().request_repaint();
            }
        }
        let drag_move_pending = drag_move.is_some();
        if let Some((updated, range)) = drag_move {
            crate::draft_page::diff_editor::replace_with_undo(ui.ctx(), text, updated, range.end);
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), editor_id()) {
                let start = egui::text::CCursor::new(text[..range.start].chars().count());
                let end = egui::text::CCursor::new(text[..range.end].chars().count());
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(start, end)));
                state.store(ui.ctx(), editor_id());
            }
            ui.ctx().request_repaint();
        }
        if self.doc.preview_mode == PreviewMode::Split {
            if self.doc.preview_selection != selected_after {
                self.doc.preview_selection = selected_after;
                ui.ctx().request_repaint();
            }
            if self.doc.preview_selection.is_some() {
                self.doc.pending_render_jump = false;
            }
        }
        if let Some(range) = cursor_follow {
            let line_changed = self.doc.preview_cursor_line != Some(range.start);
            self.doc.preview_cursor_line = Some(range.start);
            if let Some(text) = self.doc.generated_markdown.get(range.clone()) {
                self.doc.preview_anchor = Some(PreviewAnchor {
                    range,
                    text: text.to_owned(),
                });
                if line_changed {
                    self.doc.pending_render_jump = true;
                    ui.ctx().request_repaint();
                }
            }
        }
        // Markdown 源码单栏模式没有光标跟随，同步高亮不会自己更新：光标离开它
        // 所在的段时把它撤掉，否则从对照模式带过来的旧高亮会一直留在版面上，
        // 选在别处也不消失。
        if self.doc.preview_mode != PreviewMode::Split && !programmatic_source_move {
            let focused = ui.ctx().memory(|memory| memory.has_focus(editor_id()));
            let source = &self.doc.generated_markdown;
            let cursor_line = focused
                .then(|| editor_cursor(ui.ctx(), source))
                .flatten()
                .map(|byte| source[..byte].rfind('\n').map_or(0, |index| index + 1));
            if let (Some(anchor_line), Some(cursor_line)) =
                (self.doc.preview_cursor_line, cursor_line)
                && cursor_line != anchor_line
            {
                self.doc.preview_anchor = None;
                self.doc.preview_cursor_line = None;
                ui.ctx().request_repaint();
            }
        }
        let menu_action_pending = menu_action.is_some();
        if let Some((action, selection)) = menu_action {
            self.run_editor_menu_action(ui.ctx(), action, selection);
        }
        let citation_action_pending = citation_action.is_some();
        if let Some(action) = citation_action {
            self.run_citation_card_action(ui.ctx(), action);
        }
        // 右键菜单、拖选、引用改写等动作可能刚换过正文或选区，收尾再对一次账，
        // 保证下一帧从功能区回来时用的还是最后这一份选区。
        let selection = self.doc.editor_selection.reconcile(
            ui.ctx(),
            &self.doc.generated_markdown,
            editor_focused_at_draw,
            SelectionRequest::Preserve,
        );
        if !editor_focused_at_draw
            && let (Some(slot), Some((galley, origin)), Some(background), Some(range)) = (
                selection_backdrop,
                selection_geometry,
                selection_background,
                selection,
            )
        {
            let shapes = selection_rects(&galley, range, origin)
                .into_iter()
                .map(|rect| egui::Shape::rect_filled(rect, 0.0, background))
                .collect();
            ui.painter().set(slot, egui::Shape::Vec(shapes));
        }
        if let Some(capture) = toolbar_capture {
            let popup_open = ui.ctx().any_popup_open();
            let escape_pressed = ui.input(|input| input.key_pressed(egui::Key::Escape));
            // egui 会在本帧开始处理输入时因 Esc 清掉焦点，不能再用
            // `editor_focused_at_draw` 判断；浮条可见且没有别的弹层时，Esc 就是收起浮条。
            let escape_dismiss =
                self.doc.selection_toolbar.is_visible() && escape_pressed && !popup_open;
            if escape_dismiss {
                ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
                });
            }
            let frame = capture.frame(
                popup_open,
                ime_composing,
                self.doc.text_drag.is_some() || drag_move_pending,
                escape_dismiss,
            );
            let show_now = self
                .doc
                .selection_toolbar
                .update(&frame, &self.doc.generated_markdown);
            if show_now
                && !menu_action_pending
                && !citation_action_pending
                && let Some(range) = capture.selection.clone()
                && let Some((action, range)) = selection_toolbar::show(
                    ui.ctx(),
                    &mut self.doc.selection_toolbar,
                    &frame,
                    editable,
                    range,
                )
            {
                self.run_selection_toolbar_action(ui.ctx(), action, range);
            }
        }
    }

    /// 执行源码编辑框里公文引用卡片上点的操作。
    fn run_citation_card_action(&mut self, ctx: &egui::Context, action: CardAction) {
        match action {
            CardAction::Rewrite(edits) => {
                let count = edits.len();
                let (updated, cursor) =
                    super::citation_marks::rewrite(&self.doc.generated_markdown, edits);
                crate::draft_page::diff_editor::replace_with_undo(
                    ctx,
                    &mut self.doc.generated_markdown,
                    updated,
                    cursor,
                );
                *self.status = format!("已改写 {count} 处公文引用，可按 Ctrl+Z 撤销。");
            }
            CardAction::Register(title, number) => {
                let own = self.doc.manuscript_id;
                let Some(store) = self.store.as_deref_mut() else {
                    *self.status = "稿件库未打开，无法登记。".into();
                    return;
                };
                *self.status = match store.register_document(&title, &number, number.is_empty()) {
                    Ok(_) => {
                        self.doc.citation_index = CitationIndex::load(store, own).ok();
                        format!("已登记《{title}》到公文登记簿。")
                    }
                    Err(error) => format!("登记失败：{error}"),
                };
            }
            CardAction::OpenSource(id) => {
                self.actions
                    .push(crate::app::DraftAction::OpenManuscript(id));
            }
            CardAction::OpenPanel => self.open_reference_picker(ctx),
        }
    }

    /// 切换审校显示方式。离开对照模式时清掉光标跟随高亮——它锚在旧段落上，
    /// 单栏模式不会随光标更新，留着就是一块甩不掉的底色；切到带源码编辑框的
    /// 模式时请求下一帧把光标滚回视野并恢复焦点，否则换栏宽重排后刚才改到
    /// 哪儿就看不到了。查找条开着时不抢输入焦点。
    pub(crate) fn switch_preview_mode(&mut self, mode: PreviewMode) {
        self.doc.selection_toolbar.reset();
        // 版本对照复用同一个编辑框 id，却是在比较旧版与当前内容；不能把普通
        // 源码编辑时的选区带过去，回到源码模式时也不能凭空恢复。
        if mode == PreviewMode::VersionDiff {
            self.doc.editor_selection.clear();
        }
        if self.doc.preview_mode == PreviewMode::Split && mode != PreviewMode::Split {
            self.doc.preview_anchor = None;
            self.doc.preview_selection = None;
            self.doc.preview_cursor_line = None;
        }
        self.doc.preview_mode = mode;
        if matches!(mode, PreviewMode::Source | PreviewMode::Split) && !self.doc.markdown_find.open
        {
            self.doc.pending_source_reveal = true;
        }
    }

    /// 公文版式预览。正文为空时也照排——红头、密级、文号、主送、落款这些
    /// 行文要素来自表单，填完就能先看版式。
    pub(crate) fn markdown_render(&mut self, ui: &mut egui::Ui) {
        let selection = (self.doc.preview_mode == PreviewMode::Split)
            .then(|| self.doc.preview_selection.clone())
            .flatten()
            .filter(|range| {
                !range.is_empty() && self.doc.generated_markdown.get(range.clone()).is_some()
            });
        // 预览用更正后的副本排版；源码不动。更正结果按文本缓存，帧间没变就不重算。
        let correction = preview::preview_correction_cached(ui.ctx(), &self.doc.generated_markdown);
        preview::set_preview_correction(ui.ctx(), correction.clone());
        let preview_markdown = correction
            .as_ref()
            .map_or(self.doc.generated_markdown.as_str(), |correction| {
                correction.text()
            });
        let preview_selection = selection.clone().map(|range| {
            correction
                .as_ref()
                .map_or(range.clone(), |correction| correction.to_new(range.clone()))
        });
        preview::set_text_selection(ui.ctx(), preview_markdown, preview_selection);
        // 对照模式下源码编辑框有焦点、光标就在跟随高亮的那一行里时，版面上也画
        // 出光标竖线；查找命中、点版面带过去的高亮不跟光标走，不画。
        let caret = (self.doc.preview_mode == PreviewMode::Split && selection.is_none())
            .then(|| {
                ui.ctx()
                    .memory(|memory| memory.has_focus(editor_id()))
                    .then(|| editor_cursor(ui.ctx(), &self.doc.generated_markdown))
                    .flatten()
            })
            .flatten()
            .filter(|byte| {
                self.doc
                    .preview_anchor
                    .as_ref()
                    .and_then(|anchor| anchor.range_in(&self.doc.generated_markdown))
                    .is_some_and(|range| range.start <= *byte && *byte <= range.end)
            });
        let preview_caret = caret.map(|byte| {
            correction
                .as_ref()
                .map_or(byte, |correction| correction.byte_to_new(byte))
        });
        preview::set_text_cursor(ui.ctx(), preview_markdown, preview_caret);
        let vocab_key = crate::app::widgets::vocabulary_key(&self.config.vocabulary);
        let vocabulary_index = crate::app::widgets::vocabulary_index_for_key(
            ui.ctx(),
            &self.config.vocabulary,
            vocab_key,
        );
        let scrolled = egui::ScrollArea::both()
            .id_salt("render_scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let display = UnitDisplay::with_index(&self.config.vocabulary, &vocabulary_index);
                let anchor = selection.or_else(|| {
                    self.doc
                        .preview_anchor
                        .as_ref()
                        .and_then(|anchor| anchor.range_in(&self.doc.generated_markdown))
                });

                // 宽度还在变的帧里不重排版面，缩放交给层变换（见 `preview::freeze`）。
                let frozen = preview::show_frozen(
                    ui,
                    &mut self.doc.preview_freeze,
                    self.doc.preview_zoom,
                    self.doc.draft.landscape(),
                    |ui, scale| {
                        preview::official_preview(
                            ui,
                            &self.doc.draft,
                            &display,
                            &self.doc.generated_markdown,
                            scale,
                            anchor.as_ref(),
                            self.doc.pending_render_jump,
                            &self.config.numbering,
                            self.config.show_preview_line_numbers,
                            &crate::visual_diff::ElementMarks::default(),
                        )
                    },
                );
                let output = frozen.inner;
                let target = frozen.target;

                self.doc.pending_render_jump = false;
                // 加减档以"眼睛看到的倍率"为起点，而不是本帧用来排版的那个。
                self.doc.preview_fit_scale = target;
                // 点中版式上的某一块：源码里同步高亮，并把光标带过去。
                if let Some(range) = output.clicked {
                    let line_start = range.start;
                    self.doc.preview_selection = None;
                    self.doc.pending_source_selection = None;
                    self.doc.pending_source_jump = Some(line_start);
                    self.doc.preview_anchor =
                        self.doc
                            .generated_markdown
                            .get(range.clone())
                            .map(|text| PreviewAnchor {
                                range,
                                text: text.to_owned(),
                            });
                    self.doc.preview_cursor_line = Some(line_start);
                    ui.ctx().request_repaint();
                }
                ui.add_space(12.0);
            });
        preview::set_text_selection(ui.ctx(), &self.doc.generated_markdown, None);
        preview::set_text_cursor(ui.ctx(), &self.doc.generated_markdown, None);
        // 右缘导航刻度要把标题的版面位置换算成刻度条上的位置，量度只有滚动区知道。
        self.doc.preview_scroll = PreviewScroll {
            offset_y: scrolled.state.clamped_offset().y,
            content_height: scrolled.content_size.y,
            viewport_top: scrolled.inner_rect.top(),
            viewport_height: scrolled.inner_rect.height(),
        };
    }

    pub(crate) fn warnings_ui(&mut self, ui: &mut egui::Ui) {
        if self.doc.warnings.is_empty() {
            ui.horizontal(|ui| {
                theme::dot(ui, theme::success());
                ui.add_space(2.0);
                ui.label(egui::RichText::new("暂无审校提示").color(theme::text_muted()));
            });
            return;
        }
        // 点中的定位目标要等渲染完再处理：循环里借着 &self.doc，跳转要 &mut self。
        let mut jump = None;
        egui::Frame::new()
            .fill(theme::warn_soft())
            .stroke(egui::Stroke::new(1.0, theme::warn().gamma_multiply(0.35)))
            .corner_radius(theme::chrome_radius(8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // 条数由抽屉标题写，这里不再重复一遍。
                for warning in &self.doc.warnings {
                    // 提示往往很长，必须显式换行，否则会把底部面板顶宽。
                    let text = egui::RichText::new(format!("· {}", warning.message));
                    let Some(span) = warning.span.clone() else {
                        let response = ui.add(
                            egui::Label::new(text.color(theme::text_soft()))
                                .wrap_mode(egui::TextWrapMode::Wrap),
                        );
                        copy_menu(&response, &warning.message, self.status);
                        continue;
                    };
                    // 能定位到正文的提示（孤行等）做成可点的：点一下切回 Markdown
                    // 视图并选中那一段，省得用户自己按行号数过去。
                    // sense 显式写出来：egui 默认给 Label 加的是"可选中文本"那套
                    // 感知，关掉 selectable_labels 就没了，不能指望它。
                    let response = ui
                        .add(
                            egui::Label::new(text.color(theme::accent()))
                                .wrap_mode(egui::TextWrapMode::Wrap)
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("点击定位到正文中的这一段，右键可复制");
                    if response.clicked() {
                        jump = Some(span);
                    }
                    copy_menu(&response, &warning.message, self.status);
                }
            });
        if let Some(span) = jump {
            self.jump_to_source(span);
        }
    }

    /// 抽屉里全部提示的纯文本：导出失败原因在前，要素与版式提示逐条一行。
    fn warnings_text(&self) -> String {
        let mut lines = Vec::new();
        if let Some(error) = &self.doc.export_error {
            lines.push(format!("导出失败：{error}"));
        }
        lines.extend(
            self.doc
                .warnings
                .iter()
                .map(|warning| format!("· {}", warning.message)),
        );
        lines.join("\n")
    }
}

/// 给一条提示挂右键菜单「复制到系统剪贴板」。可点的提示左键用来定位正文，外发复制只能放右键。
fn copy_menu(response: &egui::Response, text: &str, status: &mut String) {
    response.context_menu(|ui| {
        if ui
            .add(theme::menu_text_item("复制到系统剪贴板"))
            .on_hover_text("复制后可粘贴到外部程序；外发前按安全策略确认风险")
            .clicked()
        {
            crate::app::clipboard::request_system_copy(ui.ctx(), text.to_owned());
            *status = "已请求复制到系统剪贴板，请按提示确认外发风险。".into();
            ui.close();
        }
    });
}

#[cfg(test)]
mod source_cursor_tests {
    use super::*;

    #[test]
    fn cursor_range_tracks_the_exact_markdown_source_line() {
        let text = "第一行\n第二行\n第三行";
        assert_eq!(source_line_range_at_char(text, 0), 0.."第一行".len());
        let second_char = "第一行\n第".chars().count();
        let second_start = "第一行\n".len();
        assert_eq!(
            source_line_range_at_char(text, second_char),
            second_start..second_start + "第二行".len()
        );
        let blank = "第一行\n\n## 下一节";
        let blank_char = "第一行\n".chars().count();
        let heading_start = "第一行\n\n".len();
        assert_eq!(
            source_line_range_at_char(blank, blank_char),
            heading_start..blank.len()
        );
    }
}

fn menu_ctx_cached(
    ctx: &egui::Context,
    id: egui::Id,
) -> Option<super::candidates::EditorMenuContext> {
    ctx.data(|data| data.get_temp::<super::candidates::EditorMenuContext>(id))
}
