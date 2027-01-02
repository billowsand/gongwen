//! 旁边日历按钮弹出中文月历点选具体日，另有「月末」快捷按钮一键填当月最后一天。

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
            show_calendar_popup(&button, id_salt, value);
            month_end_button(ui, id_salt, value);
        });
    });
}

pub(super) fn compact_picker(
    ui: &mut egui::Ui,
    id_salt: egui::Id,
    value: &mut String,
    label: &str,
) {
    let button = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(3.0, 1.0);
            ui.spacing_mut().interact_size.y = 26.0;
            ui.add(
                egui::Button::image(theme::Icon::Calendar.image_sized(13.0))
                    .image_tint_follows_text_color(true)
                    .frame_when_inactive(false)
                    .corner_radius(theme::chrome_radius(5))
                    .min_size(egui::vec2(24.0, 26.0)),
            )
        })
        .inner;
    button.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label.to_string())
    });
    if button.clicked() {
        ui.data_mut(|d| d.remove::<NaiveDate>(month_id_of(id_salt)));
    }
    let tip = format!("{label}：打开中文日历点选日期");
    let button = button.on_hover_text(tip);
    show_calendar_popup(&button, id_salt, value);
}

fn show_calendar_popup(button: &egui::Response, id_salt: egui::Id, value: &mut String) {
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
    egui::Popup::menu(button)
        .id(egui::Id::unique((id_salt, "due_calendar_popup")))
        .frame(popup_frame)
        .width(DAY_CELL_W * 7.0 + 6.0 * 4.0 + 8.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| calendar(ui, id_salt, value));
}

fn month_end_button(ui: &mut egui::Ui, id_salt: egui::Id, value: &mut String) {
    let calendar_month = ui.data(|d| d.get_temp::<NaiveDate>(month_id_of(id_salt)));
    let today = crate::time_util::Local::now().date_naive();
    let target = month_end_target(value, calendar_month, today);
    let enabled = target.is_ok();
    let tip = match &target {
        Ok(_) if value.trim().is_empty() => "填入日历当前显示月份的最后一天（默认本月）",
        Ok(_) => "把当前已填年月的日期改为该月最后一天",
        Err(msg) => *msg,
    };
    if ui
        .add_enabled(enabled, egui::Button::new("月末"))
        .on_hover_text(tip)
        .clicked()
        && let Ok(last) = target
    {
        *value = week::format_date(last);
    }
}

pub(super) fn month_end_target(
    value: &str,
    calendar_month: Option<NaiveDate>,
    today: NaiveDate,
) -> Result<NaiveDate, &'static str> {
    let t = value.trim();
    if t.is_empty() {
        let base = calendar_month.unwrap_or(today);
        return week::last_day_of_month(base.year(), base.month()).ok_or("无法计算该月月末日期");
    }
    let Some(parsed) = week::parse_due_input(t) else {
        return Err("先改正日期格式或使用日历选择后再点月末");
    };
    week::last_day_of_month(parsed.year(), parsed.month()).ok_or("无法计算该月月末日期")
}

pub(super) fn calendar_nav_target(
    current: NaiveDate,
    key: egui::Key,
    shift: bool,
) -> Option<NaiveDate> {
    match key {
        egui::Key::ArrowLeft => Some(current - Duration::days(1)),
        egui::Key::ArrowRight => Some(current + Duration::days(1)),
        egui::Key::ArrowUp => Some(current - Duration::days(7)),
        egui::Key::ArrowDown => Some(current + Duration::days(7)),
        egui::Key::PageUp => Some(super::timeline::add_months_date(
            current,
            if shift { -12 } else { -1 },
        )),
        egui::Key::PageDown => Some(super::timeline::add_months_date(
            current,
            if shift { 12 } else { 1 },
        )),
        _ => None,
    }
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

fn cursor_id_of(id_salt: egui::Id) -> egui::Id {
    egui::Id::unique((id_salt, "due_calendar_cursor"))
}

fn first_of_month(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

fn day_button_id(id_salt: egui::Id, date: NaiveDate) -> egui::Id {
    egui::Id::unique((id_salt, "day_cell", date))
}

fn day_button(
    ui: &mut egui::Ui,
    id_salt: egui::Id,
    date: NaiveDate,
    month: NaiveDate,
    today: NaiveDate,
    picked: Option<NaiveDate>,
    is_cursor: bool,
) -> egui::Response {
    let is_selected = picked == Some(date);
    let is_today = date == today;
    let label = date.day().to_string();
    let (alloc_rect, _) =
        ui.allocate_exact_size(egui::vec2(DAY_CELL_W, DAY_CELL_H), egui::Sense::hover());
    let mut cell_ui = ui.new_child(
        egui::UiBuilder::new()
            .scope_id(day_button_id(id_salt, date))
            .max_rect(alloc_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    cell_ui.set_clip_rect(alloc_rect.intersect(ui.clip_rect()));
    cell_ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    cell_ui.spacing_mut().button_padding = egui::vec2(4.0, 1.0);
    cell_ui.spacing_mut().interact_size.y = DAY_CELL_H;
    let resp = if is_selected {
        theme::accent_scope(&mut cell_ui, |ui| {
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
        })
    } else {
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
        cell_ui.add_sized(egui::vec2(DAY_CELL_W, DAY_CELL_H), button)
    };
    if (is_cursor || resp.has_focus()) && !is_selected {
        ui.painter().rect_stroke(
            resp.rect.shrink(1.0),
            theme::chrome_radius(5),
            egui::Stroke::new(1.4, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            ui.is_enabled(),
            format!("{}年{}月{}日", date.year(), date.month(), date.day()),
        )
    });
    resp
}

fn calendar(ui: &mut egui::Ui, id_salt: egui::Id, value: &mut String) {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = egui::vec2(4.0, 1.0);
        ui.spacing_mut().interact_size.y = DAY_CELL_H;
        ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
        let grid_w = DAY_CELL_W * 7.0 + 6.0 * 4.0;
        ui.set_width(grid_w);
        ui.set_max_width(grid_w);

        let today = crate::time_util::Local::now().date_naive();
        let picked = week::parse_due_input(value);
        let month_key = month_id_of(id_salt);
        let cursor_key = cursor_id_of(id_salt);
        let mut month = ui
            .data(|d| d.get_temp::<NaiveDate>(month_key))
            .unwrap_or_else(|| first_of_month(picked.unwrap_or(today)));
        let mut cursor = ui
            .data(|d| d.get_temp::<NaiveDate>(cursor_key))
            .unwrap_or_else(|| picked.unwrap_or(month));

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if theme::icon_button(ui, theme::Icon::ChevronLeft, "上个月")
                .on_hover_text("上个月（键盘 PageUp）")
                .clicked()
            {
                month = first_of_month(month - Duration::days(1));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::icon_button(ui, theme::Icon::ChevronRight, "下个月")
                    .on_hover_text("下个月（键盘 PageDown）")
                    .clicked()
                {
                    month = first_of_month(month + Duration::days(32));
                }
                let remaining = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(remaining.max(110.0), DAY_CELL_H),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        let year_text = format!("{}年", month.year());
                        let year_combo = egui::ComboBox::from_id_salt((id_salt, "cal_year_combo"))
                            .selected_text(
                                egui::RichText::new(year_text)
                                    .size(12.0)
                                    .color(theme::text()),
                            )
                            .width(62.0)
                            .show_ui(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(210.0)
                                    .show(ui, |ui| {
                                        for y in (month.year() - 15)..=(month.year() + 15) {
                                            if ui
                                                .selectable_label(
                                                    y == month.year(),
                                                    format!("{y}年"),
                                                )
                                                .clicked()
                                            {
                                                month =
                                                    NaiveDate::from_ymd_opt(y, month.month(), 1)
                                                        .unwrap_or(month);
                                                ui.close();
                                            }
                                        }
                                    });
                            });
                        let _ = year_combo;
                        egui::ComboBox::from_id_salt((id_salt, "cal_month_combo"))
                            .selected_text(
                                egui::RichText::new(format!("{}月", month.month()))
                                    .size(12.0)
                                    .color(theme::text()),
                            )
                            .width(46.0)
                            .show_ui(ui, |ui| {
                                for m in 1..=12u32 {
                                    if ui
                                        .selectable_label(m == month.month(), format!("{m}月"))
                                        .clicked()
                                    {
                                        month = NaiveDate::from_ymd_opt(month.year(), m, 1)
                                            .unwrap_or(month);
                                        ui.close();
                                    }
                                }
                            });
                    },
                );
            });
        });

        let lead = month.weekday().num_days_from_monday() as i64;
        let start = month - Duration::days(lead);
        let mut day_ids: Vec<(NaiveDate, egui::Id)> = Vec::with_capacity(42);
        let grid_resp = egui::Grid::new((id_salt, "due_calendar_grid"))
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
                        let resp =
                            day_button(ui, id_salt, date, month, today, picked, cursor == date);
                        day_ids.push((date, resp.id));
                        if resp.clicked() {
                            cursor = date;
                            *value = week::format_date(date);
                            ui.close();
                        }
                    }
                    ui.end_row();
                }
            });

        let focused_id = ui.ctx().memory(|m| m.focused());
        let day_focused = focused_id.is_some_and(|fid| day_ids.iter().any(|(_, id)| *id == fid));
        let pointer_on_grid = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| grid_resp.response.rect.contains(p));
        if day_focused || (pointer_on_grid && focused_id.is_none()) {
            let shift = ui.input(|i| i.modifiers.shift);
            let mut nav_target: Option<NaiveDate> = None;
            for key in [
                egui::Key::ArrowLeft,
                egui::Key::ArrowRight,
                egui::Key::ArrowUp,
                egui::Key::ArrowDown,
                egui::Key::PageUp,
                egui::Key::PageDown,
            ] {
                let mods = if shift && matches!(key, egui::Key::PageUp | egui::Key::PageDown) {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                };
                if ui.input_mut(|i| i.consume_key(mods, key))
                    && let Some(next) = calendar_nav_target(cursor, key, shift)
                {
                    nav_target = Some(next);
                    break;
                }
            }
            if let Some(next) = nav_target {
                cursor = next;
                month = first_of_month(cursor);
                if let Some((_, id)) = day_ids.iter().find(|(d, _)| *d == cursor) {
                    ui.ctx().memory_mut(|m| m.request_focus(*id));
                }
            } else if !day_focused
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            {
                *value = week::format_date(cursor);
                ui.close();
            }
        }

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
        ui.data_mut(|d| {
            d.insert_temp(month_key, month);
            d.insert_temp(cursor_key, cursor);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ThemeName;
    use crate::work_plan_ui::roadmap::overview::contrast_ratio;
    use egui_kittest::kittest::Queryable;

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

    #[test]
    fn month_end_never_silently_uses_today_on_invalid_text() {
        let today = NaiveDate::from_ymd_opt(2026, 8, 9).unwrap();
        let cal_month = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        assert_eq!(
            month_end_target("", Some(cal_month), today),
            Ok(NaiveDate::from_ymd_opt(2026, 5, 31).unwrap())
        );
        assert_eq!(
            month_end_target("  ", None, today),
            Ok(NaiveDate::from_ymd_opt(2026, 8, 31).unwrap())
        );
        assert_eq!(
            month_end_target("2026-02-10", None, today),
            Ok(NaiveDate::from_ymd_opt(2026, 2, 28).unwrap())
        );
        assert!(
            month_end_target("2026-13-", Some(cal_month), today).is_err(),
            "非法非空文本必须拒绝月末覆盖"
        );
        assert!(month_end_target("2026-", None, today).is_err());
    }

    #[test]
    fn calendar_keyboard_navigation_steps_days_weeks_months_and_years() {
        let jan31 = NaiveDate::from_ymd_opt(2026, 1, 31).unwrap();
        assert_eq!(
            calendar_nav_target(jan31, egui::Key::ArrowRight, false),
            Some(NaiveDate::from_ymd_opt(2026, 2, 1).unwrap())
        );
        assert_eq!(
            calendar_nav_target(jan31, egui::Key::ArrowDown, false),
            Some(NaiveDate::from_ymd_opt(2026, 2, 7).unwrap())
        );
        assert_eq!(
            calendar_nav_target(jan31, egui::Key::PageDown, false),
            Some(NaiveDate::from_ymd_opt(2026, 2, 28).unwrap()),
            "1 月 31 日 PageDown 到 2 月应夹紧到月末"
        );
        assert_eq!(
            calendar_nav_target(jan31, egui::Key::PageDown, true),
            Some(NaiveDate::from_ymd_opt(2027, 1, 31).unwrap())
        );
        assert_eq!(
            calendar_nav_target(jan31, egui::Key::PageUp, true),
            Some(NaiveDate::from_ymd_opt(2025, 1, 31).unwrap())
        );
    }

    #[test]
    fn calendar_year_dropdown_and_arrow_keys_update_value() {
        let mut value = "2026-01-31".to_string();
        let mut harness = crate::test_support::harness_ui_state(
            move |ui, v: &mut String| {
                calendar(ui, egui::Id::unique("test_cal_direct"), v);
            },
            value.clone(),
        );
        harness.set_size(egui::vec2(420.0, 460.0));
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "2026年1月31日")
            .click();
        harness.run();
        value = harness.state().clone();
        assert_eq!(value, "2026-01-31");

        harness.key_press(egui::Key::ArrowRight);
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(
            harness.state().as_str(),
            "2026-02-01",
            "方向键跨月移动游标后 Enter 应回填新月日期"
        );

        let year_combo = harness
            .query_all_by_role(egui::accesskit::Role::ComboBox)
            .next()
            .expect("年份下拉应存在");
        year_combo.click();
        harness.run();
        harness.get_by_label("2030年").scroll_to_me();
        harness.run_steps(3);
        harness.get_by_label("2030年").click();
        harness.run();
        assert!(
            find_text_in_shapes(&harness.output().shapes, "2030年"),
            "年份下拉选择 2030 后月历标题应显示 2030年"
        );
    }

    fn find_text_in_shapes(shapes: &[egui::epaint::ClippedShape], needle: &str) -> bool {
        fn inner(s: &egui::epaint::Shape, needle: &str) -> bool {
            match s {
                egui::epaint::Shape::Text(t) => t.galley.text().contains(needle),
                egui::epaint::Shape::Vec(v) => v.iter().any(|s| inner(s, needle)),
                _ => false,
            }
        }
        shapes.iter().any(|c| inner(&c.shape, needle))
    }
}
