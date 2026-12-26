//! 公文要素的纸面显示值。
//!
//! 纸上印的不是 `DraftInput` 字段的原始值：主送 / 抄送要经 `UnitDisplay` 层级展开，
//! 落款按文种取全称或简称，成文日期要切成年月日，密级要拼保密期限，发文字号要拼
//! 机关代字〔年份〕序号。这些变换原先散在 TeX（`export::latex`）、Word
//! （`export::docx`）与预览（`preview::header` / `preview::tail`）三处渲染里，
//! 本模块把每个字段的显示值抽成一个函数：三处渲染与要素标注
//! （`visual_diff::elements`）都调用它，保证三端看的是同一张纸。
//!
//! 函数只做**显示变换**，不做转义、不做样式：TeX 转义（`tex_escape`）、预览版
//! 留白的占位写法（全角空格 / `\makebox`）、落款少于 5 字的分散对齐都是各载体
//! 自己的事，留在渲染处。

use crate::models::{DraftInput, LetterVersion, TemplateKind, split_units};
use crate::units::UnitDisplay;

/// 预览版留白占位：文号序号与成文日期「日」位留空待填。预览与 Word 用一个全角
/// 空格，TeX 写 `\makebox[1em][c]{}`（规格 §3.3 统一 1em 宽），由导出器转换。
pub(crate) const PREVIEW_PLACEHOLDER: &str = "\u{2003}";

/// 预览版（送审稿）：序号与「日」留白。
pub(crate) fn is_preview_version(input: &DraftInput) -> bool {
    input.profile.letter_version == LetterVersion::Preview
}

/// 主送机关位的纸面显示值：函稿 / 电话通知是主送机关，白头件 / 红头呈批件是
/// 呈报领导；其余文种没有这一位。返回值不含结尾的「：」（版式自己加）。
pub(crate) fn addressee_display(input: &DraftInput, display: &UnitDisplay) -> String {
    let scoped_display = display.for_input(input);
    let display = &scoped_display;
    let text = match input.kind {
        TemplateKind::OfficialLetter | TemplateKind::PhoneNotice => display.join_hierarchical_for(
            &split_units(&input.profile.recipient),
            input.uses_external_unit_names(),
        ),
        TemplateKind::WhitePaper | TemplateKind::RedHeadApproval => {
            display.reporting_leaders(&input.profile.reporting_leaders)
        }
        TemplateKind::PhoneRecord
        | TemplateKind::PlainDocument
        | TemplateKind::MeetingAgenda
        | TemplateKind::MeetingMinutes
        | TemplateKind::ResearchReport => String::new(),
    };
    text.trim().trim_end_matches('：').to_string()
}

/// 抄送机关的纸面显示值（不含「抄送：」标签，只有单位串）。
pub(crate) fn copies_to_display(input: &DraftInput, display: &UnitDisplay) -> String {
    let scoped_display = display.for_input(input);
    let display = &scoped_display;
    display.join_hierarchical_for(
        &split_units(&input.profile.copies_to),
        input.uses_external_unit_names(),
    )
}

/// 成文日期的纸面显示部件：能按「年月日」切开时是（年，月，日）三个部件，
/// 自由文本日期切不开时整串一个部件。部件不含「年月日」三个字——那是版式
/// 写死的（类文件 / 预览 / Word 各自拼）。
pub(crate) fn date_display_parts(input: &DraftInput) -> Vec<String> {
    match crate::export::chinese_date_parts(&input.date) {
        Some((year, month, day)) => {
            vec![year.to_string(), month.to_string(), day.to_string()]
        }
        None => vec![input.date.trim().to_string()],
    }
}

/// 成文日期整行的纸面显示值（含「年月日」），切不开时就是整串原文。
/// 预览版的「日」位换 [`PREVIEW_PLACEHOLDER`]。
pub(crate) fn date_display_line(input: &DraftInput) -> String {
    let parts = date_display_parts(input);
    if parts.len() == 3 {
        let day = if is_preview_version(input) {
            PREVIEW_PLACEHOLDER
        } else {
            parts[2].as_str()
        };
        format!("{}年{}月{day}日", parts[0], parts[1])
    } else {
        parts[0].clone()
    }
}

/// 发文字号的纸面显示部件：机关代字、年份、序号。版式把它们拼成
/// 「代字〔年份〕序号 号」——函稿序号与「号」之间留一个西文空格（TeX 是 `~`），
/// 红头呈批件紧挨着不空。预览版的序号留白由调用方按各自载体换占位。
pub(crate) fn number_display_parts(input: &DraftInput) -> (String, String, String) {
    (
        input.profile.department_code.trim().to_string(),
        input.document_year(),
        input.profile.document_number.trim().to_string(),
    )
}

/// 序号与「号」之间是否留一个空格：公函留一个空格（PDF 用不断行空格），
/// 红头呈批件序号紧挨「号」。预览、Word 与 PDF 共用这条口径。
pub(crate) fn number_space_before_hao(kind: TemplateKind) -> bool {
    matches!(kind, TemplateKind::OfficialLetter)
}

/// 普通发文字号的序号显示值：预览版返回调用方给的留白占位（如 [`PREVIEW_PLACEHOLDER`]），
/// 盖章版返回去首尾空白后的序号。
pub(crate) fn official_number_serial_display(input: &DraftInput, placeholder: &str) -> String {
    if is_preview_version(input) {
        placeholder.to_string()
    } else {
        input.profile.document_number.trim().to_string()
    }
}

/// 普通发文字号「号」之前的结尾（含 `gap`）：分段渲染的最后一个 run 与整串拼接共用。
pub(crate) fn official_number_tail(gap: &str) -> String {
    format!("{gap}号")
}

/// 普通发文字号整行：「代字〔年份〕序号{gap}号」。机关代字留空时仍保留「〔年份〕序号号」。
/// `serial_display` 由调用方给定（盖章版序号、预览版占位，或 Typst 的 1em 占位段）。
pub(crate) fn official_number_line(input: &DraftInput, serial_display: &str, gap: &str) -> String {
    let (code, year, _) = number_display_parts(input);
    format!(
        "{code}〔{year}〕{serial_display}{}",
        official_number_tail(gap)
    )
}

/// 普通发文字号整串：序号留白占位由调用方按载体指定（界面 / Word 用 [`PREVIEW_PLACEHOLDER`]）。
pub(crate) fn official_number_text(input: &DraftInput, placeholder: &str, gap: &str) -> String {
    let serial = official_number_serial_display(input, placeholder);
    official_number_line(input, &serial, gap)
}

/// 元数据与标签悬停里给人看的完整文号：带机关代字、年份与「号」，公函序号与
/// 「号」之间按纸面规则留空；不套预览版的序号留白占位（标识一篇稿件是谁要用真序号）。
/// 序号（`profile.document_number`）为空时返回空串，由调用方显示破折号或隐藏该行。
pub(crate) fn official_number_label(input: &DraftInput) -> String {
    let (_, _, serial) = number_display_parts(input);
    if serial.is_empty() {
        return String::new();
    }
    let gap = if number_space_before_hao(input.kind) {
        " "
    } else {
        ""
    };
    official_number_line(input, &serial, gap)
}

/// 落款单位的纸面显示值，每行一个单位：白头件 / 红头呈批件多单位自上而下分行，
/// 其余文种一行。行的显示按文种取全称或简称（规格 §2.5 / §3.1）；联合发文模式 1
/// 只剩 1 个发文单位时回落右侧单列，单位取该唯一发文单位。
pub(crate) fn signing_unit_display(input: &DraftInput, display: &UnitDisplay) -> Vec<String> {
    let scoped_display = display.for_input(input);
    let display = &scoped_display;
    match input.kind {
        TemplateKind::WhitePaper | TemplateKind::RedHeadApproval => {
            display.white_paper_signature_units(input)
        }
        TemplateKind::PhoneNotice => vec![display.abbr_spaced(&signing_unit_raw(input))],
        _ => {
            vec![display.full_name_for(&signing_unit_raw(input), input.uses_external_unit_names())]
        }
    }
}

/// 落款单位的原始取值：留空时回落发文单位（联合发文模式 1 回落唯一发文单位）。
fn signing_unit_raw(input: &DraftInput) -> String {
    let signing = input.profile.signing_unit.trim();
    if !signing.is_empty() {
        return signing.to_string();
    }
    if input.kind == TemplateKind::OfficialLetter
        && input.profile.joint_issuance_mode == crate::models::JointIssuanceMode::Mode1
    {
        // 联合发文的单位存在 joint_issuing_units，issuing_unit 是空的。
        return split_units(&input.profile.joint_issuing_units)
            .into_iter()
            .next()
            .unwrap_or_else(|| input.profile.issuing_unit.trim().to_string());
    }
    input.profile.issuing_unit.trim().to_string()
}

/// 密级（含保密期限）的纸面显示值：「密级★保密期限」；「内部」件没有保密期限，
/// 只印密级二字、不出「★」。未标密级返回 None，整行不排。指人专办不在其中
/// （那是另一个要素），由调用方按自己的版式追加。
pub(crate) fn security_display(input: &DraftInput) -> Option<String> {
    let (level, period) = security_parts(input);
    if level.is_empty() {
        return None;
    }
    Some(if period.is_empty() {
        level.to_string()
    } else {
        format!("{level}★{period}")
    })
}

/// 密级的显示两段：（密级，保密期限），各自去首尾空白。密级为空或为「内部」时
/// 保密期限归一为空串——「内部」不是国家秘密，旧稿残留的期限（如「长期」）不得拼出
/// 「内部★长期」。按样式分段渲染的路径从这里取值，拼好的整串见 [`security_display`]。
pub(crate) fn security_parts(input: &DraftInput) -> (&str, &str) {
    let level = input.profile.security_level.trim();
    let period = if level.is_empty() || level == "内部" {
        ""
    } else {
        input.profile.security_period.trim()
    };
    (level, period)
}

/// 该文种是否允许标注「指人专办」：普通公文与电话记录单不标，其余文种可标。
/// 三端渲染都按这一白名单判定，避免各写各的文种排除漏掉电话记录单。
pub(crate) fn allows_special_handling(kind: TemplateKind) -> bool {
    !matches!(
        kind,
        TemplateKind::PlainDocument | TemplateKind::PhoneRecord
    )
}

/// 「指人专办」后缀（含前导 1em em space）：允许且勾选时返回 `"\u{2003}指人专办"`，
/// 否则返回空串。PDF 因占位盒分段排版可只取 [`allows_special_handling`] 与标签文字。
pub(crate) fn special_handling_suffix(input: &DraftInput) -> &'static str {
    if allows_special_handling(input.kind) && input.profile.special_handling {
        "\u{2003}指人专办"
    } else {
        ""
    }
}

/// 版头密级整行的纯文本：「密级★保密期限」加可选的「指人专办」后缀。未标密级返回 None。
/// 要素标注只作用于密级本体（`security_display`），指人专办不进标注。
pub(crate) fn security_line_text(input: &DraftInput) -> Option<String> {
    let mut text = security_display(input)?;
    text.push_str(special_handling_suffix(input));
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::LetterVersion;

    #[test]
    fn number_space_matches_template_kind() {
        assert!(number_space_before_hao(TemplateKind::OfficialLetter));
        assert!(!number_space_before_hao(TemplateKind::RedHeadApproval));
    }

    #[test]
    fn official_number_label_keeps_full_number_even_for_preview_version() {
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..Default::default()
        };
        assert_eq!(official_number_label(&input), "");
        input.profile.department_code = " 星教函 ".into();
        input.profile.document_year = "2026".into();
        input.profile.document_number = " 12 ".into();
        input.profile.letter_version = LetterVersion::Preview;
        assert_eq!(official_number_label(&input), "星教函〔2026〕12 号");

        input.kind = TemplateKind::RedHeadApproval;
        assert_eq!(official_number_label(&input), "星教函〔2026〕12号");

        input.profile.document_number = "  ".into();
        assert_eq!(official_number_label(&input), "");
    }

    #[test]
    fn official_number_keeps_year_brackets_and_blanks_preview_serial() {
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..Default::default()
        };
        input.profile.document_year = "2026".into();
        input.profile.document_number = " 8 ".into();
        assert_eq!(
            official_number_text(&input, PREVIEW_PLACEHOLDER, " "),
            "〔2026〕8 号"
        );

        input.profile.department_code = " 某函 ".into();
        assert_eq!(
            official_number_text(&input, PREVIEW_PLACEHOLDER, " "),
            "某函〔2026〕8 号"
        );
        assert_eq!(
            official_number_text(&input, PREVIEW_PLACEHOLDER, "\u{a0}"),
            "某函〔2026〕8\u{a0}号"
        );

        input.kind = TemplateKind::RedHeadApproval;
        assert_eq!(
            official_number_text(&input, PREVIEW_PLACEHOLDER, ""),
            "某函〔2026〕8号"
        );

        input.profile.letter_version = LetterVersion::Preview;
        assert_eq!(
            official_number_text(&input, PREVIEW_PLACEHOLDER, ""),
            "某函〔2026〕\u{2003}号"
        );
        assert_eq!(
            official_number_text(&input, PREVIEW_PLACEHOLDER, " "),
            "某函〔2026〕\u{2003} 号"
        );
    }

    #[test]
    fn security_parts_drop_period_for_internal_and_blank_level() {
        let mut input = DraftInput::default();
        input.profile.security_level = " 内部 ".into();
        input.profile.security_period = " 长期 ".into();
        assert_eq!(security_parts(&input), ("内部", ""));
        assert_eq!(security_display(&input).as_deref(), Some("内部"));

        input.profile.security_level = " 秘密 ".into();
        input.profile.security_period = " 10年 ".into();
        assert_eq!(security_parts(&input), ("秘密", "10年"));
        assert_eq!(security_display(&input).as_deref(), Some("秘密★10年"));

        input.profile.security_level.clear();
        assert_eq!(security_parts(&input), ("", ""));
        assert_eq!(security_display(&input), None);
    }

    #[test]
    fn special_handling_whitelist_and_line_text_unify_suffix() {
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..Default::default()
        };
        input.profile.security_level = "秘密".into();
        input.profile.security_period = "10年".into();
        input.profile.special_handling = true;
        assert!(allows_special_handling(input.kind));
        assert_eq!(
            security_line_text(&input).as_deref(),
            Some("秘密★10年\u{2003}指人专办")
        );

        for kind in [TemplateKind::PlainDocument, TemplateKind::PhoneRecord] {
            input.kind = kind;
            assert!(!allows_special_handling(kind));
            assert_eq!(special_handling_suffix(&input), "");
            assert_eq!(security_line_text(&input).as_deref(), Some("秘密★10年"));
        }

        // 未标密级时整行不排，即使勾了指人专办也不单独出后缀。
        input.kind = TemplateKind::OfficialLetter;
        input.profile.security_level.clear();
        assert_eq!(security_line_text(&input), None);
    }
}
