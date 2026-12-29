//! 编号转换：中文数字、罗马数字、字母序号。

/// 中文小写数字：与公文统一的 [`crate::cn_num::to_cn`] 同源；0 保持空串。
pub fn number_to_chinese(num: usize) -> String {
    if num == 0 {
        String::new()
    } else {
        crate::cn_num::to_cn(num as u64)
    }
}

/// 阿拉伯数字 → 大写罗马数字（"I"/"II"/"IX"/...）。
pub fn int_to_roman(num: usize) -> String {
    let val = [1000, 900, 500, 400, 100, 90, 50, 40, 10, 9, 5, 4, 1];
    let syms = [
        "M", "CM", "D", "CD", "C", "XC", "L", "XL", "X", "IX", "V", "IV", "I",
    ];
    let mut num = num;
    let mut result = String::new();
    for i in 0..val.len() {
        while num >= val[i] {
            result.push_str(syms[i]);
            num -= val[i];
        }
    }
    result
}

/// 1..=26 → "A".."Z"；27 → "AA"，依此类推（Excel 列名风格）。
pub fn number_to_uppercase_letter(num: usize) -> String {
    let mut num = num;
    let mut result = String::new();
    while num > 0 {
        let remainder = (num - 1) % 26;
        result.insert(0, (b'A' + remainder as u8) as char);
        num = (num - 1) / 26;
    }
    result
}

/// 单字符括号数字 ⑴..⒇ 及 21–99 扩展字形（21–99 为随包字体私用区码位），
/// 超出 99 退成 `(100)`；研究报告一级列表与文框列表共用。
pub fn paren_circled(count: usize) -> String {
    crate::circled_number::paren_label(count)
}

/// 带圈数字 ①..⑨⑨（1–50 标准 Unicode，51–99 随包字体私用区字形），
/// 超出 99 退成 `(100)`；研究报告二级列表共用。
pub fn circled(count: usize) -> String {
    crate::circled_number::label(count)
}

/// 研究报告正文列表前缀（`md2tex.cls` 的六级循环，不带尾随空格）：
/// ⑴ → ① → (A) → (a) → I. → i.。Word、Typst 与预览共用同一份。
pub fn research_list_label(level: u8, count: usize) -> String {
    match level {
        1 => paren_circled(count),
        2 => circled(count),
        3 => format!("({})", number_to_uppercase_letter(count)),
        4 => format!("({})", number_to_uppercase_letter(count).to_lowercase()),
        5 => format!("{}.", int_to_roman(count)),
        _ => format!("{}.", int_to_roman(count).to_lowercase()),
    }
}

/// 文框（引用块）内列表项前缀：与正文一级列表相同，带一个尾随空格。
pub fn quote_list_prefix(count: usize) -> String {
    format!("{} ", paren_circled(count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_numbers() {
        assert_eq!(number_to_chinese(1), "一");
        assert_eq!(number_to_chinese(10), "十");
        assert_eq!(number_to_chinese(11), "十一");
        assert_eq!(number_to_chinese(20), "二十");
        assert_eq!(number_to_chinese(25), "二十五");
        assert_eq!(number_to_chinese(99), "九十九");
        assert_eq!(number_to_chinese(100), "一百");
        assert_eq!(number_to_chinese(105), "一百零五");
    }

    #[test]
    fn roman_numerals() {
        assert_eq!(int_to_roman(1), "I");
        assert_eq!(int_to_roman(4), "IV");
        assert_eq!(int_to_roman(9), "IX");
        assert_eq!(int_to_roman(40), "XL");
        assert_eq!(int_to_roman(2024), "MMXXIV");
    }

    #[test]
    fn excel_columns() {
        assert_eq!(number_to_uppercase_letter(1), "A");
        assert_eq!(number_to_uppercase_letter(26), "Z");
        assert_eq!(number_to_uppercase_letter(27), "AA");
        assert_eq!(number_to_uppercase_letter(52), "AZ");
        assert_eq!(number_to_uppercase_letter(53), "BA");
    }

    #[test]
    fn research_list_levels() {
        assert_eq!(research_list_label(1, 1), "⑴");
        assert_eq!(research_list_label(1, 20), "⒇");
        assert_eq!(research_list_label(1, 21), "\u{E940}");
        assert_eq!(research_list_label(1, 99), "\u{E98E}");
        assert_eq!(research_list_label(1, 100), "(100)");
        assert_eq!(research_list_label(2, 1), "①");
        assert_eq!(research_list_label(2, 21), "㉑");
        assert_eq!(research_list_label(2, 50), "㊿");
        assert_eq!(research_list_label(2, 51), "\u{E900}");
        assert_eq!(research_list_label(2, 99), "\u{E930}");
        assert_eq!(research_list_label(2, 100), "(100)");
        assert_eq!(circled(0), "(0)");
        assert_eq!(research_list_label(3, 1), "(A)");
        assert_eq!(research_list_label(3, 27), "(AA)");
        assert_eq!(research_list_label(4, 1), "(a)");
        assert_eq!(research_list_label(5, 4), "IV.");
        assert_eq!(research_list_label(6, 4), "iv.");
        assert_eq!(quote_list_prefix(1), "⑴ ");
        assert_eq!(quote_list_prefix(21), "\u{E940} ");
        assert_eq!(quote_list_prefix(99), "\u{E98E} ");
        assert_eq!(quote_list_prefix(100), "(100) ");
    }
}
