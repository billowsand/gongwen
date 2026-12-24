//! 编号转换：中文数字、罗马数字、字母序号。

/// 1..=99 转中文数字（"一" / "十一" / "二十一"）；超出区间退化为阿拉伯数字。
pub fn number_to_chinese(num: usize) -> String {
    let chinese_nums = [
        "", "一", "二", "三", "四", "五", "六", "七", "八", "九", "十",
    ];
    if num <= 10 {
        chinese_nums[num].to_string()
    } else if num < 20 {
        format!("十{}", chinese_nums[num - 10])
    } else if num < 100 {
        let tens = num / 10;
        let ones = num % 10;
        if ones == 0 {
            format!("{}十", chinese_nums[tens])
        } else {
            format!("{}十{}", chinese_nums[tens], chinese_nums[ones])
        }
    } else {
        num.to_string()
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

/// 与宿主 `HeadingNumbering` 的 serde 名称一一对应。研究报告的公文格式
/// 把用户设置经 front matter 传进来，PDF 数据和 Word 都按这一份编号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeadingNumbering {
    #[default]
    Chinese,
    ChineseParen,
    FullDigitParen,
    HalfDigitParen,
    DecimalDot,
    ChapterDigit,
    ChapterChinese,
    Part,
    SectionDigit,
}

impl HeadingNumbering {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim() {
            "chinese" => Self::Chinese,
            "chinese_paren" => Self::ChineseParen,
            "full_digit_paren" => Self::FullDigitParen,
            "half_digit_paren" => Self::HalfDigitParen,
            "decimal_dot" => Self::DecimalDot,
            "chapter_digit" => Self::ChapterDigit,
            "chapter_chinese" => Self::ChapterChinese,
            "part" => Self::Part,
            "section_digit" => Self::SectionDigit,
            _ => return None,
        })
    }

    pub fn render(self, number: usize) -> String {
        match self {
            Self::Chinese => format!("{}、", number_to_chinese(number)),
            Self::ChineseParen => format!("（{}）", number_to_chinese(number)),
            Self::FullDigitParen => format!("（{number}）"),
            Self::HalfDigitParen => format!("({number})"),
            Self::DecimalDot => format!("{number}."),
            Self::ChapterDigit => format!("第{number}章　"),
            Self::ChapterChinese => format!("第{}章　", number_to_chinese(number)),
            Self::Part => format!("第{}部分　", number_to_chinese(number)),
            Self::SectionDigit => format!("第{number}节　"),
        }
    }
}

/// 研究报告四级标题的编号样式，顺序与宿主的 `NumberingConfig` 一致：
/// `##`、`###`、`####`、`#####` 对应 `heading1`–`heading4`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResearchHeadingNumbering([HeadingNumbering; 4]);

impl ResearchHeadingNumbering {
    pub fn parse(value: &str) -> Option<Self> {
        let styles: Vec<HeadingNumbering> = value
            .split(',')
            .map(|part| HeadingNumbering::parse(part.trim()))
            .collect::<Option<Vec<_>>>()?;
        if styles.len() != 4 {
            return None;
        }
        let styles: [HeadingNumbering; 4] = styles.try_into().ok()?;
        Some(Self(styles))
    }

    /// `level` 是 Markdown 的标题层级（`##` 为 2）。
    pub fn style(self, level: u8) -> HeadingNumbering {
        match level {
            2 => self.0[0],
            3 => self.0[1],
            4 => self.0[2],
            _ => self.0[3],
        }
    }

    pub fn render(self, level: u8, number: usize) -> String {
        self.style(level).render(number)
    }
}

impl Default for ResearchHeadingNumbering {
    fn default() -> Self {
        Self([
            HeadingNumbering::Chinese,
            HeadingNumbering::ChineseParen,
            HeadingNumbering::DecimalDot,
            HeadingNumbering::HalfDigitParen,
        ])
    }
}

/// 章标题在交叉引用里用的编号：默认「一、」引作「一」，换成其他样式时
/// 去掉尾部标点或间隔，保留括号等前缀。
pub fn heading_anchor(prefix: &str) -> String {
    prefix
        .trim_end_matches(['、', '.', '．', '　', ' '])
        .to_string()
}

/// 公文 6 级列表前缀循环：①②③ → ⑴⑵⑶ → a.b.c. → I.II.III. → (A)(B) → 1)2)
///
/// 与 `ListState::next_prefix` 表达同一份循环表，但不依赖
/// 状态机；emitter 拿到 1..=6 的 level 和该 level 的 1-based 计数即可。
#[allow(dead_code)]
pub fn list_prefix(level: u8, count: usize) -> String {
    const CIRCLE_NUMBERS_2: &[&str] = &[
        "①", "②", "③", "④", "⑤", "⑥", "⑦", "⑧", "⑨", "⑩", "⑪", "⑫", "⑬", "⑭", "⑮", "⑯", "⑰", "⑱",
        "⑲", "⑳",
    ];
    const CIRCLE_NUMBERS_1: &[&str] = &[
        "⑴", "⑵", "⑶", "⑷", "⑸", "⑹", "⑺", "⑻", "⑼", "⑽", "⑾", "⑿", "⒀", "⒁", "⒂", "⒃", "⒄", "⒅",
        "⒆", "⒇",
    ];
    match level {
        1 => CIRCLE_NUMBERS_2
            .get(count - 1)
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("({})", count)),
        2 => CIRCLE_NUMBERS_1
            .get(count - 1)
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("({})", count)),
        3 => {
            let ch = (b'a' + ((count - 1) % 26) as u8) as char;
            format!("{}.", ch)
        }
        4 => format!("{}.", int_to_roman(count)),
        5 => format!("({})", number_to_uppercase_letter(count)),
        6 => format!("{})", count),
        _ => String::new(),
    }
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
        assert_eq!(number_to_chinese(100), "100");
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
    fn list_prefix_levels() {
        assert_eq!(list_prefix(1, 1), "①");
        assert_eq!(list_prefix(2, 1), "⑴");
        assert_eq!(list_prefix(3, 1), "a.");
        assert_eq!(list_prefix(3, 27), "a.");
        assert_eq!(list_prefix(4, 4), "IV.");
        assert_eq!(list_prefix(5, 1), "(A)");
        assert_eq!(list_prefix(6, 7), "7)");
    }

    #[test]
    fn research_heading_numbering_round_trips_host_names() {
        let styles = ResearchHeadingNumbering::parse(
            "chapter_digit,full_digit_paren,chinese_paren,section_digit",
        )
        .unwrap();
        assert_eq!(styles.render(2, 3), "第3章　");
        assert_eq!(styles.render(3, 2), "（2）");
        assert_eq!(styles.render(4, 4), "（四）");
        assert_eq!(styles.render(5, 5), "第5节　");
        assert_eq!(heading_anchor("第3章　"), "第3章");
        assert_eq!(heading_anchor("（一）"), "（一）");
        assert!(ResearchHeadingNumbering::parse("chinese").is_none());
        assert!(ResearchHeadingNumbering::parse("unknown,x,y,z").is_none());
    }
}
