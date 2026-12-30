//! 视图栏「分类」段与窄窗口「管理分类…」弹窗。
//!
//! 宽屏在侧栏就地新增、右键改名或选迁移目标删除；窄屏没有侧栏时从列表上方下拉的
//! 「管理分类…」按钮打开弹窗。两处共用同一组 store 方法与删除迁移逻辑；「未分类」
//! 固定排在最后，不能改名或删除。
use super::nav::{View, row};
use super::{Snapshot, State};
use crate::task_assistant::Store;
use crate::theme;

pub(super) fn section(ui: &mut egui::Ui, store: &mut Store, state: &mut State, data: &Snapshot) {
    ui.horizontal(|ui| {
        theme::caption(ui, "分类");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::icon_button(ui, theme::Icon::Plus, "新增分类").clicked() {
                state.category_adding = true;
                state.category_rename = None;
                state.category_focus_pending = true;
                state.new_category.clear();
            }
        });
    });
    for name in &data.categories {
        category_row(ui, store, state, data, name);
        if state
            .category_rename
            .as_ref()
            .is_some_and(|(old, _)| old == name)
        {
            rename_editor(ui, store, state);
        }
    }
    if state.category_adding {
        add_editor(ui, store, state);
    }
}

fn category_row(
    ui: &mut egui::Ui,
    store: &mut Store,
    state: &mut State,
    data: &Snapshot,
    name: &str,
) {
    let count = data
        .tasks
        .iter()
        .filter(|t| t.category == name && View::Active.matches(&data.tasks, t, &data.today))
        .count();
    let selected = state.category == name;
    let response = row(
        ui,
        selected,
        theme::Icon::Folder,
        name,
        (count > 0).then(|| (count, theme::text_muted())),
    );
    if response.clicked() {
        state.category = if selected {
            String::new()
        } else {
            name.to_owned()
        };
        #[cfg(feature = "ai-workbench")]
        if matches!(state.view, View::Inbox | View::Materials) {
            state.view = View::Active;
        }
    }
    let fixed = name == "未分类";
    response.context_menu(|ui| {
        if fixed {
            theme::caption(ui, "默认分类，不能改名或删除");
            return;
        }
        if ui
            .add(theme::menu_item(theme::Icon::Edit, "重命名"))
            .clicked()
        {
            state.category_rename = Some((name.to_owned(), name.to_owned()));
            state.category_adding = false;
            state.category_focus_pending = true;
            ui.close();
        }
        ui.separator();
        egui::containers::menu::SubMenuButton::from_button(
            theme::menu_item(theme::Icon::Trash, "删除并迁移到")
                .right_text(egui::containers::menu::SubMenuButton::arrow_atom(None)),
        )
        .ui(ui, |ui| {
            for target in data.categories.iter().filter(|c| c.as_str() != name) {
                if ui
                    .add(theme::menu_text_item(target.clone()))
                    .on_hover_text("该分类下的任务（含归档与回收站）一并迁入")
                    .clicked()
                {
                    delete_category(store, state, name, target);
                    ui.close();
                }
            }
        });
    });
}

fn delete_category(store: &mut Store, state: &mut State, name: &str, target: &str) {
    match store.move_category(name, target) {
        Ok(()) => {
            if state.category == name {
                state.category.clear();
            }
            if state
                .category_rename
                .as_ref()
                .is_some_and(|(old, _)| old == name)
            {
                state.category_rename = None;
            }
            if state
                .category_dialog_rename
                .as_ref()
                .is_some_and(|(old, _)| old == name)
            {
                state.category_dialog_rename = None;
            }
            state.ok(format!("分类「{name}」已删除，任务迁到「{target}」"));
        }
        Err(e) => state.fail(format!("分类迁移失败：{e:#}")),
    }
}

/// 侧栏与窄屏弹窗共用的新增逻辑；空名给明确提示，不静默丢弃。
fn add_category(store: &mut Store, state: &mut State, raw: &str) -> bool {
    let name = raw.trim();
    if name.is_empty() {
        state.fail("分类名称不能为空");
        return false;
    }
    match store.add_category(name) {
        Ok(()) => {
            state.ok(format!("已新增分类「{name}」"));
            true
        }
        Err(e) => {
            state.fail(format!("新增分类失败：{e:#}"));
            false
        }
    }
}

/// 侧栏与窄屏弹窗共用的改名逻辑；空名提示后保留编辑框便于改正。
fn rename_category(store: &mut Store, state: &mut State, old: &str, raw: &str) -> bool {
    let new = raw.trim();
    if new.is_empty() {
        state.fail("分类名称不能为空");
        return false;
    }
    match store.rename_category(old, new) {
        Ok(()) => {
            if state.category == old {
                state.category = new.to_owned();
            }
            state.ok("分类已改名");
            true
        }
        Err(e) => {
            state.fail(format!("分类改名失败：{e:#}"));
            false
        }
    }
}

fn add_editor(ui: &mut egui::Ui, store: &mut Store, state: &mut State) {
    let focus_pending = std::mem::take(&mut state.category_focus_pending);
    let mut submit = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let width = (ui.available_width() - 60.0).max(48.0);
        let field = ui.add(theme::field(&mut state.new_category, "新分类名称", width));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "新分类名称"));
        if focus_pending {
            field.request_focus();
        }
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        // egui 在 begin_pass 处理 Esc 时已先撤掉输入框焦点，故查「当前焦点或本帧开始前焦点」在本框，
        // 不用 lost_focus()（它还含两帧前的焦点，点走按钮后一帧按 Esc 会误判）。
        if (field.has_focus() || ui.ctx().memory(|m| m.had_focus_last_frame(field.id)))
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            cancel = true;
        }
        if theme::icon_button(ui, theme::Icon::Check, "添加").clicked() {
            submit = true;
        }
        if theme::icon_button(ui, theme::Icon::X, "取消").clicked() {
            cancel = true;
        }
    });
    if cancel {
        state.category_adding = false;
        state.category_focus_pending = false;
        state.new_category.clear();
        return;
    }
    if submit {
        let raw = state.new_category.clone();
        if add_category(store, state, &raw) {
            state.new_category.clear();
        }
        // 回车/点添加后焦点回输入框，便于接着改错或加下一个；只是本次提交触发的单次回焦。
        state.category_focus_pending = true;
    }
}

fn rename_editor(ui: &mut egui::Ui, store: &mut Store, state: &mut State) {
    let focus_pending = std::mem::take(&mut state.category_focus_pending);
    let mut submit = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let Some((_, buffer)) = state.category_rename.as_mut() else {
            return;
        };
        let width = (ui.available_width() - 60.0).max(48.0);
        let field = ui.add(theme::field(buffer, "新名称", width));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "新名称"));
        if focus_pending {
            field.request_focus();
        }
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        // egui 在 begin_pass 处理 Esc 时已先撤掉输入框焦点，故查「当前焦点或本帧开始前焦点」在本框，
        // 不用 lost_focus()（它还含两帧前的焦点，点走按钮后一帧按 Esc 会误判）。
        if (field.has_focus() || ui.ctx().memory(|m| m.had_focus_last_frame(field.id)))
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            cancel = true;
        }
        if theme::icon_button(ui, theme::Icon::Check, "保存").clicked() {
            submit = true;
        }
        if theme::icon_button(ui, theme::Icon::X, "取消").clicked() {
            cancel = true;
        }
    });
    if cancel {
        state.category_rename = None;
        state.category_focus_pending = false;
        return;
    }
    if submit {
        let Some((old, raw)) = state.category_rename.take() else {
            return;
        };
        if !rename_category(store, state, &old, &raw) {
            state.category_rename = Some((old, raw));
            state.category_focus_pending = true;
        }
    }
}

/// 窄窗口「管理分类…」弹窗：新增、行内改名、选迁移目标删除，全部复用侧栏同一组 store 方法。
pub(super) fn dialog(ui: &mut egui::Ui, store: &mut Store, state: &mut State, data: &Snapshot) {
    if !state.category_dialog {
        return;
    }
    let screen = ui.ctx().content_rect();
    let width = (screen.width() - 32.0).clamp(240.0, 440.0);
    let list_height = (screen.height() * 0.45).clamp(140.0, 340.0);
    let mut open = true;
    egui::Window::new("管理分类")
        .id(egui::Id::unique("task_category_manager_dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .default_width(width)
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            theme::caption(ui, "新增、重命名分类，或删除分类并把任务迁入目标分类。");

            let mut add_submit = false;
            let add_focus = std::mem::take(&mut state.category_dialog_focus);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let input_width = (ui.available_width() - 88.0).max(80.0);
                let field = ui.add(theme::field(
                    &mut state.category_dialog_new,
                    "新分类名称",
                    input_width,
                ));
                field.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::TextInput, true, "新分类名称")
                });
                if add_focus {
                    field.request_focus();
                }
                if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    add_submit = true;
                }
                if ui
                    .add(theme::icon_text_button(theme::Icon::Plus, "添加"))
                    .clicked()
                {
                    add_submit = true;
                }
            });
            if add_submit {
                let raw = state.category_dialog_new.clone();
                if add_category(store, state, &raw) {
                    state.category_dialog_new.clear();
                }
                state.category_dialog_focus = true;
            }
            // 弹窗居中时页顶错误横幅可能被盖住，错误同时放在弹窗里让人看得见。
            if let Some(error) = state.error.clone() {
                ui.add(egui::Label::new(egui::RichText::new(error).color(theme::danger())).wrap());
            }

            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("task_category_manager_list")
                .max_height(list_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for name in &data.categories {
                        ui.push_id(("task_category_dialog_item", name.as_str()), |ui| {
                            if state
                                .category_dialog_rename
                                .as_ref()
                                .is_some_and(|(old, _)| old == name)
                            {
                                dialog_rename_row(ui, store, state);
                            } else {
                                dialog_category_row(ui, store, state, data, name);
                            }
                        });
                    }
                });

            ui.separator();
            if ui.button("关闭").clicked() {
                state.category_dialog = false;
            }
        });
    if !open || !state.category_dialog {
        state.category_dialog = false;
        state.category_dialog_rename = None;
        state.category_dialog_focus = false;
        state.category_dialog_rename_focus = false;
    }
}

fn dialog_category_row(
    ui: &mut egui::Ui,
    store: &mut Store,
    state: &mut State,
    data: &Snapshot,
    name: &str,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(name);
        if name == "未分类" {
            theme::caption(ui, "（默认分类，不可改名或删除）");
            return;
        }
        if ui
            .add(theme::icon_text_button(theme::Icon::Edit, "重命名"))
            .clicked()
        {
            state.category_dialog_rename = Some((name.to_owned(), name.to_owned()));
            state.category_dialog_rename_focus = true;
            state.category_dialog_focus = false;
        }
        egui::containers::menu::MenuButton::from_button(
            theme::menu_item(theme::Icon::Trash, "删除并迁移到")
                .right_text(theme::Icon::ChevronRight.image_sized(12.0)),
        )
        .ui(ui, |ui| {
            for target in data.categories.iter().filter(|c| c.as_str() != name) {
                if ui
                    .add(theme::menu_text_item(target.clone()))
                    .on_hover_text("该分类下的任务（含归档与回收站）一并迁入")
                    .clicked()
                {
                    delete_category(store, state, name, target);
                    ui.close();
                }
            }
        });
    });
}

fn dialog_rename_row(ui: &mut egui::Ui, store: &mut Store, state: &mut State) {
    let focus_pending = std::mem::take(&mut state.category_dialog_rename_focus);
    let mut submit = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        let Some((_, buffer)) = state.category_dialog_rename.as_mut() else {
            return;
        };
        let width = (ui.available_width() - 150.0).max(80.0);
        let field = ui.add(theme::field(buffer, "新名称", width));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "新名称"));
        if focus_pending {
            field.request_focus();
        }
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        // egui 在 begin_pass 处理 Esc 时已先撤掉输入框焦点，故查「当前焦点或本帧开始前焦点」在本框，
        // 不用 lost_focus()（它还含两帧前的焦点，点走按钮后一帧按 Esc 会误判）。
        if (field.has_focus() || ui.ctx().memory(|m| m.had_focus_last_frame(field.id)))
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            cancel = true;
        }
        if ui
            .add(theme::icon_text_button(theme::Icon::Check, "保存"))
            .clicked()
        {
            submit = true;
        }
        if ui.button("取消").clicked() {
            cancel = true;
        }
    });
    if cancel {
        state.category_dialog_rename = None;
        state.category_dialog_rename_focus = false;
        return;
    }
    if submit {
        let Some((old, raw)) = state.category_dialog_rename.take() else {
            return;
        };
        if rename_category(store, state, &old, &raw) {
            state.category_dialog_rename_focus = false;
        } else {
            state.category_dialog_rename = Some((old, raw));
            state.category_dialog_rename_focus = true;
        }
    }
}
