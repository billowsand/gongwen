//! 路线图节点日期输入：文本框照常可键入（支持 2026-06-15 / 2026年6月15日 / 2026-06 等），
//! 旁边日历按钮弹出中文月历点选具体日，另有「月末」快捷按钮一键填当月最后一天。
//! 复用任务助手中文月历的交互口径，不引入英文 DatePickerButton；颜色全取主题语义槽位保证高对比。

use crate::theme;
use crate::time_util::{Datelike, Duration, NaiveDate};
use crate::work_plan::{DateGranularity, week};

const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
const DAY_CELL_W: f32 = 26.0;
const DAY_CELL_H: f32 = 24.0;

pub(super) fn field(
    ui: &mut egui::Ui,
    id_salt: egui::Id,
    value: &mut String,
    width: f32,
    enabled: bool,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.add_enabled_ui(enabled, |ui| {
            ui.add(
                egui::TextEdit::singleline(value)
                    .hint_text("YYYY-MM-DD")
                    .desired_width(width.max(110.0)),
            );
            let button = theme::icon_button(ui, theme::Icon::Calendar, "选择日期")
                .on_hover_text("打开中文日历选择年月日");
            #[cfg(test)]
            ui.data_mut(|d| {
                d.insert_temp(egui::Id::unique("test_due_calendar_btn_rect"), button.rect)
            });
            if button.clicked() {
                let month_id = month_id_of(id_salt);
                ui.data_mut(|d| d.remove::<NaiveDate>(month_id));
            }
            let popup_frame = egui::Frame::new()
                .fill(theme::surface_sunk())
                .stroke(egui::Stroke::new(1.0, theme::border_strong()))
                .corner_radius(theme::chrome_radius(8))
                .shadow(theme::float_shadow(if theme::current().dark {
                    96
                } else {
                    40
                }))
                .inner_margin(egui::Margin::symmetric(10, 8));
            egui::Popup::menu(&button)
                .id(egui::Id::unique((id_salt, "due_calendar_popup")))
                .frame(popup_frame)
                .width(DAY_CELL_W * 7.0 + 6.0 * 4.0)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| calendar(ui, id_salt, value));
            if ui
                .add_enabled(!value.trim().is_empty(), egui::Button::new("月末"))
                .on_hover_text("把当前已填年月的日期改为该月最后一天（未填则按本月）")
                .clicked()
            {
                let base = week::parse_due_input(value)
                    .unwrap_or_else(|| crate::time_util::Local::now().date_naive());
                if let Some(last) = week::last_day_of_month(base.year(), base.month()) {
                    *value = week::format_date(last);
                }
            }
        });
    });
}

/// 输入框下方的即时提示：宽容补全预告、原非标准标记说明或非法格式报错。
pub(super) fn hint(ui: &mut egui::Ui, value: &str, original_due: &str) {
    let t = value.trim();
    if t.is_empty() {
        return;
    }
    match week::due_input_precision(t) {
        Some(DateGranularity::Day) => {
            if let Some(date) = week::parse_due_input(t) {
                let canonical = week::format_date(date);
                if canonical != t {
                    soft_hint(ui, &format!("保存时将规范为 {canonical}"));
                }
            }
        }
        Some(DateGranularity::Month) => {
            if let Some(date) = week::parse_due_input(t) {
                soft_hint(
                    ui,
                    &format!(
                        "只写到月，保存时补为该月最后一天：{}",
                        week::format_date(date)
                    ),
                );
            }
        }
        Some(DateGranularity::Quarter) => {
            if let Some(date) = week::parse_due_input(t) {
                soft_hint(
                    ui,
                    &format!(
                        "只写到季度，保存时补为该季度最后一天：{}",
                        week::format_date(date)
                    ),
                );
            }
        }
        Some(DateGranularity::Year) => {
            if let Some(date) = week::parse_due_input(t) {
                soft_hint(
                    ui,
                    &format!(
                        "只写到年，保存时补为该年 12 月 31 日：{}",
                        week::format_date(date)
                    ),
                );
            }
        }
        None => {
            if t == original_due.trim() {
                soft_hint(ui, "保留原非标准时间标记，不会显示在时间轴上");
            } else {
                // 与弹窗底部错误槽同口径：danger_soft 底 + 主文字色 text()，保证暗色主题对比度 ≥4.5。
                egui::Frame::new()
                    .fill(theme::danger_soft())
                    .corner_radius(theme::chrome_radius(5))
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let icon_rect = ui.allocate_exact_size(
                                egui::vec2(14.0, 14.0),
                                egui::Sense::hover(),
                            );
                            theme::Icon::TriangleAlert
                                .image_sized(14.0)
                                .tint(theme::text())
                                .paint_at(ui, icon_rect.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(
                                        "日期格式不正确：请填 YYYY-MM-DD（如 2026-06-15），或点日历按钮选择",
                                    )
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text()),
                                )
                                .wrap(),
                            );
                        });
                    });
            }
        }
    }
}

fn soft_hint(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(theme::font_sizes::SMALL)
            .color(theme::text_soft()),
    );
}

fn month_id_of(id_salt: egui::Id) -> egui::Id {
    egui::Id::unique((id_salt, "due_calendar_month"))
}

fn first_of_month(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

fn day_button(
    ui: &mut egui::Ui,
    date: NaiveDate,
    month: NaiveDate,
    today: NaiveDate,
    picked: Option<NaiveDate>,
) -> bool {
    let is_selected = picked == Some(date);
    let is_today = date == today;
    let label = date.day().to_string();
    if is_selected {
        return theme::accent_scope(ui, |ui| {
            ui.add_sized(
                egui::vec2(DAY_CELL_W, DAY_CELL_H),
                egui::Button::new(
                    egui::RichText::new(&label)
                        .size(theme::font_sizes::SMALL)
                        .color(theme::accent_text())
                        .strong(),
                )
                .corner_radius(theme::chrome_radius(5)),
            )
            .clicked()
        });
    }
    let text_color = if date.month() != month.month() {
        theme::text_soft()
    } else {
        theme::text()
    };
    let mut rich = egui::RichText::new(label)
        .size(theme::font_sizes::SMALL)
        .color(text_color);
    if is_today {
        rich = rich.strong();
    }
    let mut button = egui::Button::new(rich)
        .frame_when_inactive(false)
        .corner_radius(theme::chrome_radius(5));
    if is_today {
        button = button.stroke(egui::Stroke::new(1.2, theme::accent()));
    }
    ui.add_sized(egui::vec2(DAY_CELL_W, DAY_CELL_H), button)
        .clicked()
}

fn calendar(ui: &mut egui::Ui, id_salt: egui::Id, value: &mut String) {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = egui::vec2(4.0, 1.0);
        ui.spacing_mut().interact_size.y = DAY_CELL_H;
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
        let grid_w = DAY_CELL_W * 7.0 + 6.0 * 4.0;
        ui.set_width(grid_w);
        ui.set_max_width(grid_w);

        let today = crate::time_util::Local::now().date_naive();
        let picked = week::parse_due_input(value);
        let month_key = month_id_of(id_salt);
        let mut month = ui
            .data(|d| d.get_temp::<NaiveDate>(month_key))
            .unwrap_or_else(|| first_of_month(picked.unwrap_or(today)));

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if theme::icon_button(ui, theme::Icon::ChevronLeft, "上个月").clicked() {
                month = first_of_month(month - Duration::days(1));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::icon_button(ui, theme::Icon::ChevronRight, "下个月").clicked() {
                    month = first_of_month(month + Duration::days(32));
                }
                let remaining = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(remaining.max(60.0), DAY_CELL_H),
                    egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                    |ui| {
                        ui.label(
                            egui::RichText::new(format!("{}年{}月", month.year(), month.month()))
                                .size(theme::font_sizes::SMALL)
                                .color(theme::text())
                                .strong(),
                        );
                    },
                );
            });
        });

        let lead = month.weekday().num_days_from_monday() as i64;
        let start = month - Duration::days(lead);
        egui::Grid::new((id_salt, "due_calendar_grid"))
            .striped(false)
            .spacing([4.0, 3.0])
            .show(ui, |ui| {
                for name in WEEKDAYS {
                    ui.allocate_ui_with_layout(
                        egui::vec2(DAY_CELL_W, 20.0),
                        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                        |ui| {
                            ui.label(
                                egui::RichText::new(name)
                                    .size(theme::font_sizes::SMALL)
                                    .color(theme::text_soft()),
                            );
                        },
                    );
                }
                ui.end_row();
                for week_row in 0..6 {
                    for day in 0..7 {
                        let date = start + Duration::days(week_row * 7 + day);
                        if day_button(ui, date, month, today, picked) {
                            *value = week::format_date(date);
                            ui.close();
                        }
                    }
                    ui.end_row();
                }
            });

        ui.separator();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if ui
                .add_sized(egui::vec2(48.0, DAY_CELL_H), egui::Button::new("今天"))
                .clicked()
            {
                *value = week::format_date(today);
                ui.close();
            }
            if ui
                .add_sized(egui::vec2(48.0, DAY_CELL_H), egui::Button::new("月末"))
                .on_hover_text("填入当前显示月份的最后一天")
                .clicked()
            {
                if let Some(last) = week::last_day_of_month(month.year(), month.month()) {
                    *value = week::format_date(last);
                }
                ui.close();
            }
            if ui
                .add_sized(egui::vec2(48.0, DAY_CELL_H), egui::Button::new("清除"))
                .clicked()
            {
                value.clear();
                ui.close();
            }
        });
        ui.data_mut(|d| d.insert_temp(month_key, month));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ThemeName;
    use crate::work_plan_ui::roadmap::overview::contrast_ratio;

    #[test]
    fn date_input_semantic_colors_keep_high_contrast_across_all_themes() {
        for name in ThemeName::ALL {
            theme::set_current(name);
            assert!(
                contrast_ratio(theme::text(), theme::danger_soft()) >= 4.5,
                "主题 {name:?} 错误文字/danger_soft 对比度不足"
            );
            assert!(
                contrast_ratio(theme::text(), theme::surface_sunk()) >= 4.5,
                "主题 {name:?} 日历主文字/surface_sunk 对比度不足"
            );
            assert!(
                contrast_ratio(theme::text_soft(), theme::surface_sunk()) >= 4.5,
                "主题 {name:?} 日历次级文字/surface_sunk 对比度不足"
            );
            assert!(
                contrast_ratio(theme::accent_text(), theme::accent()) >= 4.5,
                "主题 {name:?} 选中日 on_accent/accent 对比度不足"
            );
        }
        theme::set_current(ThemeName::default());
    }
}
