//! 视图栏「分类」段：标题旁加号就地新增，右键分类改名或迁移删除。
//!
//! 不再单独弹「管理分类」窗口；「未分类」固定排在最后，不能改名或删除。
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
            .add(theme::menu_item(theme::Icon::PencilLine, "重命名"))
            .clicked()
        {
            state.category_rename = Some((name.to_owned(), name.to_owned()));
            state.category_adding = false;
            ui.close();
        }
        ui.separator();
        ui.menu_button("删除并迁移到", |ui| {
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
            state.ok(format!("分类「{name}」已删除，任务迁到「{target}」"));
        }
        Err(e) => state.fail(format!("分类迁移失败：{e:#}")),
    }
}

fn add_editor(ui: &mut egui::Ui, store: &mut Store, state: &mut State) {
    let mut submit = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let width = (ui.available_width() - 60.0).max(48.0);
        let field = ui.add(theme::field(&mut state.new_category, "新分类名称", width));
        field.request_focus();
        if field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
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
        state.new_category.clear();
        return;
    }
    if submit {
        let name = state.new_category.trim().to_owned();
        if name.is_empty() {
            return;
        }
        match store.add_category(&name) {
            Ok(()) => {
                state.ok(format!("已新增分类「{name}」"));
                state.new_category.clear();
            }
            Err(e) => state.fail(format!("新增分类失败：{e:#}")),
        }
    }
}

fn rename_editor(ui: &mut egui::Ui, store: &mut Store, state: &mut State) {
    let Some((_, buffer)) = state.category_rename.as_mut() else {
        return;
    };
    let mut submit = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let width = (ui.available_width() - 60.0).max(48.0);
        let field = ui.add(theme::field(buffer, "新名称", width));
        field.request_focus();
        if field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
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
        return;
    }
    if submit {
        let Some((old, new)) = state.category_rename.take() else {
            return;
        };
        let new = new.trim().to_owned();
        match store.rename_category(&old, &new) {
            Ok(()) => {
                if state.category == old {
                    state.category = new;
                }
                state.ok("分类已改名");
            }
            Err(e) => {
                state.fail(format!("分类改名失败：{e:#}"));
                state.category_rename = Some((old, new));
            }
        }
    }
}
