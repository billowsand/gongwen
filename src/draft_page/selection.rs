//! 源码编辑框选区的稳定副本。
//!
//! egui 0.37 的 `TextEdit` 在没有焦点时会把选区收成主光标。切换功能区分区、
//! 打开下拉菜单、点一下文档要素区，都会让焦点离开编辑框；如果只信 `TextEdit`
//! 存的状态，用户刚才选好的文字就会「失效」。这里把选区连同正文快照按稿件
//! 记下来：编辑器每帧对账，界面其他部分只读不改；正文一变，旧选区立即作废。

use eframe::egui;

use super::editor_id;

/// 本帧编辑器要如何对待已有选区。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectionRequest {
    /// 保持：只有用户在编辑框里的操作才能改变选区。
    Preserve,
    /// 光标被程序移走（查找跳转等），旧选区清空。
    Caret,
    /// 刚刚明确设置过选区（查找命中、加粗等），按编辑框当前状态记下来。
    Select,
}

/// 源码编辑框最近一次非空选区，以及记录时的正文快照。
#[derive(Default)]
pub(crate) struct StableSelection {
    range: Option<egui::text::CCursorRange>,
    text: String,
}

impl StableSelection {
    /// 记下当前选区；空选区表示用户已经取消或移动了选段，一起清掉旧记录。
    pub(crate) fn remember(&mut self, range: Option<egui::text::CCursorRange>, text: &str) {
        let Some(range) = range.filter(|range| !range.is_empty()) else {
            self.clear();
            return;
        };
        if self.text != text {
            self.text = text.to_owned();
        }
        self.range = Some(range);
    }

    /// 清掉选区记录。换稿、清空审校稿、进入版本对照时调用。
    pub(crate) fn clear(&mut self) {
        self.range = None;
        self.text.clear();
    }

    /// 记录还适用于这份正文时返回选区；正文改过就视为过期。
    pub(crate) fn range_in(&self, text: &str) -> Option<egui::text::CCursorRange> {
        let range = self.range?;
        (self.text == text).then_some(range)
    }

    /// 每帧与编辑框对账。
    ///
    /// - `editor_focused` 表示本帧绘制编辑框时它有没有焦点。没焦点时，egui 已经
    ///   把编辑框状态里的选区收成光标，所以要把刚记下的选区放回去；
    /// - 有焦点时，编辑框状态就是用户操作的最终结果；右击菜单恢复的选区也算在
    ///   这里，所以必须在所有菜单动作之后再对账一次；
    /// - `Select` / `Caret` 只用于查找跳转、功能区改字这类程序动作，避免旧选区
    ///   盖住程序刚设的光标。
    pub(crate) fn reconcile(
        &mut self,
        ctx: &egui::Context,
        text: &str,
        editor_focused: bool,
        request: SelectionRequest,
    ) -> Option<egui::text::CCursorRange> {
        let current = editor_char_range(ctx);
        match request {
            SelectionRequest::Caret => {
                self.clear();
                None
            }
            SelectionRequest::Select => {
                self.remember(current, text);
                self.range_in(text)
            }
            SelectionRequest::Preserve => {
                if editor_focused {
                    self.remember(current, text);
                    return self.range_in(text);
                }
                if let Some(range) = current.filter(|range| !range.is_empty()) {
                    self.remember(Some(range), text);
                    return self.range_in(text);
                }
                if let Some(range) = self.range_in(text) {
                    store_editor_range(ctx, range);
                    Some(range)
                } else {
                    self.clear();
                    None
                }
            }
        }
    }
}

/// 编辑框状态里当前的字选择区（字符下标，保留正反方向）。
fn editor_char_range(ctx: &egui::Context) -> Option<egui::text::CCursorRange> {
    egui::TextEdit::load_state(ctx, editor_id())?
        .cursor
        .char_range()
}

/// 把选区写回编辑框状态，下一帧 egui 会按它继续处理输入和选字。
pub(crate) fn store_editor_range(ctx: &egui::Context, range: egui::text::CCursorRange) {
    let mut state = egui::TextEdit::load_state(ctx, editor_id()).unwrap_or_default();
    if state.cursor.char_range() == Some(range) {
        return;
    }
    state.cursor.set_char_range(Some(range));
    state.store(ctx, editor_id());
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::text::{CCursor, CCursorRange};

    fn two(start: usize, end: usize) -> CCursorRange {
        CCursorRange::two(CCursor::new(start), CCursor::new(end))
    }

    fn range(start: usize, end: usize) -> Option<CCursorRange> {
        Some(two(start, end))
    }

    #[test]
    fn remembered_selection_is_tied_to_the_text_it_was_taken_from() {
        let mut selection = StableSelection::default();
        selection.remember(range(1, 3), "甲乙丙丁");
        assert_eq!(selection.range_in("甲乙丙丁"), range(1, 3));
        assert_eq!(selection.range_in("甲乙丙丁戊"), None);
        assert_eq!(selection.range_in(""), None);
    }

    #[test]
    fn recollecting_the_same_selection_keeps_the_snapshot() {
        let mut selection = StableSelection::default();
        selection.remember(range(1, 3), "甲乙丙丁");
        let expected = selection.range_in("甲乙丙丁");
        selection.remember(range(1, 3), "甲乙丙丁");
        assert_eq!(selection.range_in("甲乙丙丁"), expected);

        selection.remember(range(2, 4), "甲乙丙丁");
        assert_eq!(selection.range_in("甲乙丙丁"), range(2, 4));
    }

    #[test]
    fn empty_selection_clears_the_memory() {
        let mut selection = StableSelection::default();
        selection.remember(range(1, 3), "甲乙丙丁");
        selection.remember(Some(CCursorRange::one(CCursor::new(2))), "甲乙丙丁");
        assert_eq!(selection.range_in("甲乙丙丁"), None);
    }

    #[test]
    fn unfocused_editor_gets_the_selection_back_while_the_text_is_unchanged() {
        let ctx = egui::Context::default();
        let mut selection = StableSelection::default();
        selection.remember(range(1, 3), "甲乙丙丁");
        // egui 在失焦的一帧把选区收成了主光标。
        store_editor_range(&ctx, CCursorRange::one(CCursor::new(1)));

        assert_eq!(
            selection.reconcile(&ctx, "甲乙丙丁", false, SelectionRequest::Preserve),
            range(1, 3)
        );
        assert_eq!(editor_char_range(&ctx), range(1, 3));
    }

    #[test]
    fn focused_editor_clears_the_memory_when_the_user_collapses_the_selection() {
        let ctx = egui::Context::default();
        let mut selection = StableSelection::default();
        selection.remember(range(1, 3), "甲乙丙丁");
        store_editor_range(&ctx, CCursorRange::one(CCursor::new(1)));

        assert_eq!(
            selection.reconcile(&ctx, "甲乙丙丁", true, SelectionRequest::Preserve),
            None
        );
        assert_eq!(selection.range_in("甲乙丙丁"), None);
    }

    #[test]
    fn changed_text_drops_the_old_selection() {
        let ctx = egui::Context::default();
        let mut selection = StableSelection::default();
        selection.remember(range(1, 3), "甲乙丙丁");
        store_editor_range(&ctx, CCursorRange::one(CCursor::new(1)));

        assert_eq!(
            selection.reconcile(&ctx, "甲乙丙丁戊", false, SelectionRequest::Preserve),
            None
        );
        assert_eq!(selection.range_in("甲乙丙丁戊"), None);
    }

    #[test]
    fn programmatic_selection_is_recorded_against_the_new_text() {
        let ctx = egui::Context::default();
        let mut selection = StableSelection::default();
        selection.remember(range(1, 3), "旧正文");
        store_editor_range(&ctx, two(0, 2));

        assert_eq!(
            selection.reconcile(&ctx, "新正文", false, SelectionRequest::Select),
            range(0, 2)
        );
        assert_eq!(selection.range_in("新正文"), range(0, 2));
    }
}
