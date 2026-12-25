//! 红头/版头：发文机关标志、密级、文号与红线。
//!
//! 由 src/preview.rs 拆分而来：本文件是模块 `preview::header`，与其它子模块共享
//! `preview` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::models::{DraftInput, JointIssuanceMode, TemplateKind, split_units};
use crate::preview::{
    BODY_PT, HEADER_MAX_GAP_EM, HEADER_NUMBER_GAP_MM, HEADER_PT, HEADER_RULE_GAP_MM,
    HEADER_RULE_MM, Metrics, PREVIEW_PLACEHOLDER, WHITE_PAPER_BLANK_LINES, job, layout,
    line_galley, marks, place, single_line, text_format,
};
use crate::theme;
use crate::units::UnitDisplay;
use crate::visual_diff::ElementMarks;
use crate::visual_diff::elements::FieldMark;
use eframe::egui;
use eframe::egui::Align;

/// 联合发文模式 1：多家单位并列成文，落款与版记都改成多行。
pub(crate) fn is_joint_mode_one(input: &DraftInput) -> bool {
    input.kind == TemplateKind::OfficialLetter
        && input.profile.joint_issuance_mode == JointIssuanceMode::Mode1
}

/// 红头上印的发文机关：联合发文取主办单位，其余取发文单位，一律展开为全称。
pub(crate) fn header_unit(input: &DraftInput, display: &UnitDisplay) -> String {
    let external = input.uses_external_unit_names();
    if !is_joint_mode_one(input) {
        return display.full_name_for(&input.profile.issuing_unit, external);
    }
    let units = split_units(&input.profile.joint_issuing_units);
    let main = input.profile.main_issuing_unit.trim();
    let chosen = if units.iter().any(|unit| unit == main) {
        main.to_string()
    } else {
        units.first().cloned().unwrap_or_default()
    };
    display.full_name_for(&chosen, external)
}

/// 密级行的文字：“密级★保密期限”（“内部”件没有保密期限）；勾选指人专办时
/// 在后面空 1em 再标注，普通公文与电话记录单不标指人专办。未标注密级时返回 None，
/// 整行不排。仅用于测试断言：实际渲染在 `security_line` 里按黑体分段画。
#[cfg(test)]
pub(crate) fn security_text(input: &DraftInput) -> Option<String> {
    crate::export::element_display::security_line_text(input)
}

/// 密级行：黑体三号顶格。返回是否真的画了东西，供调用方决定要不要留后续空行。
/// 保密期限的数字随整行用黑体，不另设等宽西文字体。
///
/// 要素标注（`mark`）：密级（含保密期限）变了整字段替换，就地画删除线与新增框；
/// 指人专办照旧追加、不进标注。
pub(crate) fn security_line(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    input: &DraftInput,
    mark: &FieldMark,
) -> bool {
    let line_text = crate::export::element_display::security_line_text(input);
    if line_text.is_none() && !mark.changed() {
        return false;
    }
    let mut job = job(metrics.content);
    job.halign = Align::LEFT;
    let heiti = metrics.font(theme::FONT_HEITI, BODY_PT);
    if mark.changed() {
        marks::append_marked_text(
            &mut job,
            metrics,
            &mark.marked(),
            text_format(heiti.clone(), metrics.line),
        );
        // `mark.marked()` 只标注密级本体；指人专办后缀不进标注，但当前仍标密时要照常追加。
        if line_text.is_some() {
            let suffix = crate::export::element_display::special_handling_suffix(input);
            if !suffix.is_empty() {
                job.append(suffix, 0.0, text_format(heiti, metrics.line));
            }
        }
    } else {
        // `line_text` 已含密级、保密期限与指人专办后缀，同一黑体格式一次排入。
        job.append(
            line_text.as_deref().unwrap_or_default(),
            0.0,
            text_format(heiti.clone(), metrics.line),
        );
    }
    let galley = layout(ui, job);
    let rect = ui.add(egui::Label::new(galley.clone())).rect;
    marks::paint_galley_marks(ui.painter(), metrics, rect.left_top(), &galley);
    true
}

/// 发文字号：公函「代字〔年〕序号 号」，红头呈批件序号紧挨「号」。预览版把流水号留成
/// 1em 空位，与导出一致。
pub(crate) fn document_number(input: &DraftInput) -> String {
    let gap = if crate::export::element_display::number_space_before_hao(input.kind) {
        " "
    } else {
        ""
    };
    crate::export::element_display::official_number_text(input, PREVIEW_PLACEHOLDER, gap)
}

/// 红头（发文机关标志）：小标宋 29 磅红色，排得下就只拉开字距（上限 1em）、
/// 字形不变，排不下才缩小字号；下面是与版心等宽的红色反线。
pub(crate) fn red_header_inner(ui: &mut egui::Ui, metrics: &Metrics, unit: &str, draw_rule: bool) {
    if unit.trim().is_empty() {
        return;
    }
    let count = unit.chars().count() as f32;
    let em = metrics.pt(HEADER_PT);
    let mut format = text_format(metrics.font(theme::FONT_BIAOSONG, HEADER_PT), em * 1.2);
    format.color = theme::paper::red();

    let natural = layout(ui, single_line(unit, format.clone())).size().x;
    let mut block = natural;
    if natural < metrics.content && count > 1.0 {
        let gap = ((metrics.content - natural) / (count - 1.0)).min(em * HEADER_MAX_GAP_EM);
        format.extra_letter_spacing = gap;
        block = natural + gap * (count - 1.0);
    } else if natural > metrics.content {
        // 类里是横向压扁字形，egui 只能整体缩；两者都保证一行放得下。
        let shrunk = HEADER_PT * metrics.content / natural;
        format.font_id = metrics.font(theme::FONT_BIAOSONG, shrunk);
        block = metrics.content;
    }
    let galley = layout(ui, single_line(unit, format));
    place(ui, metrics, galley.size().y, |painter, rect| {
        let left = rect.left() + (metrics.content - block) / 2.0;
        painter.galley(
            egui::pos2(left, rect.top()),
            galley.clone(),
            theme::paper::red(),
        );
    });

    if draw_rule {
        let gap = metrics.mm(HEADER_RULE_GAP_MM);
        let thickness = metrics.mm(HEADER_RULE_MM).max(1.0);
        place(ui, metrics, gap + thickness, |painter, rect| {
            let top = rect.top() + gap;
            painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(rect.left(), top),
                    egui::vec2(metrics.content, thickness),
                ),
                0.0,
                theme::paper::red(),
            );
        });
    }
}

pub(crate) fn red_header(ui: &mut egui::Ui, metrics: &Metrics, unit: &str) {
    red_header_inner(ui, metrics, unit, true);
}

/// 份号与发文字号同一行：左端份号（黑体三号），右端“代字〔年〕序号 号”（仿宋三号）。
/// 份号类里固定为 01，导出器不覆盖，这里照排。
///
/// 发文字号的代字 / 年份 / 序号按部件标注（TeX 里文号是三个命令，同一规则）。
pub(crate) fn serial_and_number(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    input: &DraftInput,
    elements: &ElementMarks,
) {
    let number_changed = elements.number().iter().any(|part| part.changed());
    let gap = if crate::export::element_display::number_space_before_hao(input.kind) {
        " "
    } else {
        ""
    };
    let number = if number_changed {
        elements.number_marked_line(gap)
    } else {
        document_number(input)
    };
    let left = line_galley(
        ui,
        metrics,
        "01",
        metrics.font(theme::FONT_HEITI, BODY_PT),
        metrics.content,
        Align::LEFT,
    );
    let number_font = metrics.font(theme::FONT_FANGSONG, BODY_PT);
    let right = if number_changed {
        marks::marked_line_galley(
            ui,
            metrics,
            &number,
            metrics.content,
            Align::Max,
            text_format(number_font, metrics.line),
        )
    } else {
        line_galley(
            ui,
            metrics,
            &number,
            number_font,
            metrics.content,
            Align::Max,
        )
    };
    let height = left.size().y.max(right.size().y);
    // egui 把字顶贴在行顶、行距余量留在字下方，紧跟反线排会让字顶着红线；
    // 与导出一样空出一段，让字顶离反线 3mm。
    ui.add_space(metrics.mm(HEADER_NUMBER_GAP_MM));
    place(ui, metrics, height, |painter, rect| {
        painter.galley(rect.left_top(), left.clone(), theme::paper::ink());
        let right_pos = egui::pos2(rect.right(), rect.top());
        painter.galley(right_pos, right.clone(), theme::paper::ink());
        marks::paint_galley_marks(painter, metrics, right_pos, &right);
    });
}

/// 抬头：按文种排出密级、红头、份号文号，并留出与标题之间的空行。
pub(crate) fn header_block(
    ui: &mut egui::Ui,
    metrics: &Metrics,
    input: &DraftInput,
    display: &UnitDisplay,
    elements: &ElementMarks,
) {
    match input.kind {
        TemplateKind::OfficialLetter | TemplateKind::PhoneNotice => {
            red_header(ui, metrics, &header_unit(input, display));
            // 电话通知不编发文字号，只有函稿排份号那一行。
            if input.kind == TemplateKind::OfficialLetter {
                serial_and_number(ui, metrics, input, elements);
            }
            security_line(ui, metrics, input, elements.security());
            ui.add_space(metrics.line);
        }
        TemplateKind::WhitePaper => {
            security_line(ui, metrics, input, elements.security());
            ui.add_space(metrics.line * WHITE_PAPER_BLANK_LINES);
        }
        TemplateKind::RedHeadApproval => {
            // official_preview 会在进入普通 sheet 前转到专用打印分页器；这里仅作
            // 防御性回落，避免未来单独调用 header_block 时完全没有页首留白。
            security_line(ui, metrics, input, elements.security());
            ui.add_space(metrics.line * WHITE_PAPER_BLANK_LINES);
        }
        TemplateKind::MeetingMinutes => {
            crate::preview::minutes::header(ui, metrics, input, display, elements);
        }
        TemplateKind::MeetingAgenda => {
            security_line(ui, metrics, input, elements.security());
            ui.add_space(metrics.line);
        }
        TemplateKind::PlainDocument => {
            if security_line(ui, metrics, input, elements.security()) {
                ui.add_space(metrics.line);
            }
        }
        TemplateKind::ResearchReport | TemplateKind::PhoneRecord => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::LetterVersion;

    #[test]
    fn document_number_space_follows_template_kind() {
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..Default::default()
        };
        input.profile.department_code = "某函".into();
        input.profile.document_year = "2025".into();
        input.profile.document_number = "8".into();
        assert_eq!(document_number(&input), "某函〔2025〕8 号");

        input.kind = TemplateKind::RedHeadApproval;
        assert_eq!(document_number(&input), "某函〔2025〕8号");

        input.profile.letter_version = LetterVersion::Preview;
        assert_eq!(document_number(&input), "某函〔2025〕\u{2003}号");
        input.kind = TemplateKind::OfficialLetter;
        assert_eq!(document_number(&input), "某函〔2025〕\u{2003} 号");
    }

    #[test]
    fn changed_security_line_keeps_special_handling_suffix_outside_marks() {
        let mut old = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..Default::default()
        };
        old.profile.security_level = "秘密".into();
        let mut new = old.clone();
        new.profile.security_level = "机密".into();
        new.profile.special_handling = true;
        let display = UnitDisplay::new(&[]);
        let marks = crate::visual_diff::elements::element_marks(&old, &new, &display);
        assert!(marks.security().changed());

        let ctx = egui::Context::default();
        crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let mut rendered_texts = Vec::new();
        let output = crate::test_support::run_ui(&ctx, egui::RawInput::default(), |ui| {
            let metrics = Metrics::new(1000.0, Some(1.0));
            security_line(ui, &metrics, &new, marks.security());
        });
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                rendered_texts.push(text.galley.text());
            }
        }
        let all_text = rendered_texts.join("|");
        assert!(
            all_text.contains("指人专办"),
            "密级有标注时仍须排指人专办后缀：{all_text}"
        );
        assert!(
            !crate::visual_diff::elements::element_marks(&old, &new, &display)
                .security()
                .marked()
                .contains("指人专办"),
            "指人专办后缀本身不进删除/新增标注"
        );
    }
}
