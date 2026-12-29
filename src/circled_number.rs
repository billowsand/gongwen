//! 带圈数字 ①–⑨⑨ 与单字符括号数字 ⑴–㊿ 的统一映射。
//!
//! 字形由 `scripts/add-circled-numbers.py` 写入随包字体：
//! - 圈号 1–20 使用标准 Unicode U+2460..=U+2473，21–35 使用 U+3251..=U+325F，
//!   36–50 使用 U+32B1..=U+32BF；51–99 没有标准码位，使用私用区 U+E900..=U+E930；
//! - 括号数字 1–20 使用标准 Unicode U+2474..=U+2487；21–99 使用私用区
//!   U+E940..=U+E98E。
//!
//! 超过上限时维持旧口径回退为半角括号数字，例如 `(100)`。

/// 圈号字形覆盖的最大编号。
pub(crate) const CIRCLED_MAX: usize = 99;

/// 括号数字覆盖的最大编号。
pub(crate) const PAREN_GLYPH_MAX: usize = 99;

/// 51 对应的圈号私用区起点；与 `scripts/add-circled-numbers.py` 保持一致。
const CIRCLE_PRIVATE_USE_START: u32 = 0xE900;

/// 21 对应的括号数字私用区起点；与 `scripts/add-circled-numbers.py` 保持一致。
const PAREN_PRIVATE_USE_START: u32 = 0xE940;

/// 编号对应的单个圈号字符；不支持 0 或超过 99 的编号。
pub(crate) fn glyph(number: usize) -> Option<char> {
    match number {
        1..=50 => {
            let code = match number {
                1..=20 => 0x2460 + number as u32 - 1,
                21..=35 => 0x3251 + number as u32 - 21,
                _ => 0x32B1 + number as u32 - 36,
            };
            char::from_u32(code)
        }
        51..=CIRCLED_MAX => char::from_u32(CIRCLE_PRIVATE_USE_START + number as u32 - 51),
        _ => None,
    }
}

/// 列表编号文本：1–99 为单个圈号字符，其余回退半角括号数字。
pub(crate) fn label(number: usize) -> String {
    glyph(number)
        .map(|ch| ch.to_string())
        .unwrap_or_else(|| format!("({number})"))
}

/// 把圈号字符反解成编号；只认上面约定的标准码位与私用区。
pub(crate) fn value(ch: char) -> Option<usize> {
    let code = ch as u32;
    let number = match code {
        0x2460..=0x2473 => code - 0x2460 + 1,
        0x3251..=0x325F => code - 0x3251 + 21,
        0x32B1..=0x32BF => code - 0x32B1 + 36,
        _ if (CIRCLE_PRIVATE_USE_START..=CIRCLE_PRIVATE_USE_START + 48).contains(&code) => {
            code - CIRCLE_PRIVATE_USE_START + 51
        }
        _ => return None,
    };
    Some(number as usize)
}

/// 编号对应的单个单字符括号数字；不支持 0 或超过 99 的编号。
pub(crate) fn paren_glyph(number: usize) -> Option<char> {
    match number {
        1..=20 => char::from_u32(0x2474 + number as u32 - 1),
        21..=PAREN_GLYPH_MAX => char::from_u32(PAREN_PRIVATE_USE_START + number as u32 - 21),
        _ => None,
    }
}

/// 单字符括号数字的列表编号文本；1–99 为单字符，其余回退半角括号数字。
pub(crate) fn paren_label(number: usize) -> String {
    paren_glyph(number)
        .map(|ch| ch.to_string())
        .unwrap_or_else(|| format!("({number})"))
}

/// 把单字符括号数字反解成编号。
pub(crate) fn paren_value(ch: char) -> Option<usize> {
    let code = ch as u32;
    let number = match code {
        0x2474..=0x2487 => code - 0x2474 + 1,
        _ if (PAREN_PRIVATE_USE_START..=PAREN_PRIVATE_USE_START + 78).contains(&code) => {
            code - PAREN_PRIVATE_USE_START + 21
        }
        _ => return None,
    };
    Some(number as usize)
}

/// 是否是扩展编号字形（圈号 11–99、括号数字 21–99）。
/// 原有 ①–⑩ 与 ⑴–⒇ 各系统字体已有，DOCX 只把扩展编号切到内嵌子集字体。
pub(crate) fn needs_embedded_font(ch: char) -> bool {
    value(ch).is_some_and(|number| number >= 11)
        || paren_value(ch).is_some_and(|number| number >= 21)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_standard_and_private_use_ranges() {
        assert_eq!(label(0), "(0)");
        assert_eq!(label(1), "①");
        assert_eq!(label(10), "⑩");
        assert_eq!(label(11), "⑪");
        assert_eq!(label(20), "⑳");
        assert_eq!(label(21), "㉑");
        assert_eq!(label(35), "㉟");
        assert_eq!(label(36), "㊱");
        assert_eq!(label(50), "㊿");
        assert_eq!(glyph(51), Some('\u{E900}'));
        assert_eq!(glyph(99), Some('\u{E930}'));
        assert_eq!(label(100), "(100)");
        for number in 1..=CIRCLED_MAX {
            let ch = glyph(number).unwrap();
            assert_eq!(label(number), ch.to_string());
            assert_eq!(value(ch), Some(number), "编号 {number}");
        }
        assert_eq!(value('①'), Some(1));
        assert_eq!(value('\u{E930}'), Some(99));
        assert_eq!(value('\u{E931}'), None);
        assert_eq!(value('A'), None);
    }

    #[test]
    fn covers_parenthesized_glyphs_to_99() {
        assert_eq!(paren_label(0), "(0)");
        assert_eq!(paren_label(1), "⑴");
        assert_eq!(paren_label(10), "⑽");
        assert_eq!(paren_label(20), "⒇");
        assert_eq!(paren_glyph(21), Some('\u{E940}'));
        assert_eq!(paren_glyph(99), Some('\u{E98E}'));
        assert_eq!(paren_label(100), "(100)");
        for number in 1..=PAREN_GLYPH_MAX {
            let ch = paren_glyph(number).unwrap();
            assert_eq!(paren_label(number), ch.to_string());
            assert_eq!(paren_value(ch), Some(number), "编号 {number}");
        }
        assert_eq!(paren_value('⑴'), Some(1));
        assert_eq!(paren_value('\u{E940}'), Some(21));
        assert_eq!(paren_value('\u{E98E}'), Some(99));
        assert_eq!(paren_value('\u{E98F}'), None);
        assert!(!needs_embedded_font('①'));
        assert!(needs_embedded_font('⑪'));
        assert!(needs_embedded_font('㉑'));
        assert!(needs_embedded_font('\u{E930}'));
        assert!(needs_embedded_font('㊿'));
        assert!(!needs_embedded_font('⒇'));
        assert!(needs_embedded_font('\u{E940}'));
    }
}
