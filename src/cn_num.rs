//! 中文数字转换与解析统一模块（架构统一阶段 4 分片 A）。
//!
//! 纯文本纯函数，不依赖 UI 或输入法码表；输入法编码专用规则仍在 `ime/encoder.rs`。

const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
// 覆盖整个 u64 区间（最大约 1.84 × 10^19）的分节单位。
const BIG_UNITS: [&str; 5] = ["", "万", "亿", "万亿", "亿亿"];

fn group_words(group: u32) -> String {
    let parts = [
        group / 1000,
        (group / 100) % 10,
        (group / 10) % 10,
        group % 10,
    ];
    let units = [Some('千'), Some('百'), Some('十'), None];
    let mut out = String::new();
    let mut zero = false;
    let mut started = false;
    for (digit, unit) in parts.iter().zip(units) {
        if *digit == 0 {
            zero = started;
            continue;
        }
        if zero {
            out.push('零');
            zero = false;
        }
        out.push(DIGITS[*digit as usize]);
        if let Some(unit) = unit {
            out.push(unit);
        }
        started = true;
    }
    out
}

/// 整数转规范中文小写：0 →「零」，10 →「十」（去「一十」的「一」），1001 →「一千零一」。
/// 按万、亿分节，节间与节内该补「零」时只补一个「零」。
pub(crate) fn to_cn(n: u64) -> String {
    if n == 0 {
        return "零".to_string();
    }
    let mut groups = Vec::new();
    let mut rest = n;
    while rest > 0 {
        groups.push((rest % 10_000) as u32);
        rest /= 10_000;
    }
    let mut out = String::new();
    let mut need_zero = false;
    for (index, group) in groups.iter().enumerate().rev() {
        if *group == 0 {
            need_zero = !out.is_empty();
            continue;
        }
        if (need_zero || (!out.is_empty() && *group < 1000)) && !out.ends_with('零') {
            out.push('零');
        }
        out.push_str(&group_words(*group));
        out.push_str(BIG_UNITS[index.min(BIG_UNITS.len() - 1)]);
        need_zero = false;
    }
    match out.strip_prefix("一十") {
        Some(rest) => format!("十{rest}"),
        None => out,
    }
}

/// 公文中文序号：0 返回 `None`，其余与 [`to_cn`] 一致（1→一、10→十、20→二十、100→一百）。
pub(crate) fn to_cn_ordinal(n: u64) -> Option<String> {
    if n == 0 { None } else { Some(to_cn(n)) }
}

fn digit_value(ch: char) -> Option<u64> {
    match ch {
        '零' | '〇' => Some(0),
        '一' | '壹' => Some(1),
        '二' | '两' | '贰' => Some(2),
        '三' | '叁' => Some(3),
        '四' | '肆' => Some(4),
        '五' | '伍' => Some(5),
        '六' | '陆' => Some(6),
        '七' | '柒' => Some(7),
        '八' | '捌' => Some(8),
        '九' | '玖' => Some(9),
        _ => None,
    }
}

fn unit_value(ch: char) -> Option<u64> {
    match ch {
        '十' | '拾' => Some(10),
        '百' | '佰' => Some(100),
        '千' | '仟' => Some(1_000),
        '万' | '萬' => Some(10_000),
        '亿' | '億' => Some(100_000_000),
        _ => None,
    }
}

/// 解析中文数字或半/全角纯阿拉伯数字，非法字或超出 `u64` 返回 `None`。
/// 支持 `零〇两`、大写 `壹~玖`、小写 `一~九` 与 `十拾百佰千仟万萬亿億`。
pub(crate) fn from_cn(text: &str) -> Option<u64> {
    let s = text.trim();
    if s.is_empty() {
        return None;
    }
    // 半/全角纯阿拉伯数字整串解析。
    if s.chars()
        .all(|ch| ch.is_ascii_digit() || ('０'..='９').contains(&ch))
    {
        let mut value = 0u64;
        for ch in s.chars() {
            let digit = if ch.is_ascii_digit() {
                ch as u64 - '0' as u64
            } else {
                ch as u64 - '０' as u64
            };
            value = value.checked_mul(10)?.checked_add(digit)?;
        }
        return Some(value);
    }

    let (mut total, mut section, mut current) = (0u64, 0u64, 0u64);
    let mut seen = false;
    for ch in s.chars() {
        if let Some(d) = digit_value(ch) {
            current = d;
            seen = true;
            continue;
        }
        let unit = unit_value(ch)?;
        seen = true;
        if unit >= 10_000 {
            if section == 0 && current == 0 {
                // 光写「万／亿」或连写大单位而没有数字，不是合法数值。
                return None;
            }
            section = section.checked_add(current)?.checked_mul(unit)?;
            total = total.checked_add(section)?;
            section = 0;
        } else {
            // 「十」「百」前无数字时按 1 计（「十」→ 10）。
            let factor = if current == 0 { 1 } else { current };
            section = section.checked_add(factor.checked_mul(unit)?)?;
        }
        current = 0;
    }
    if !seen {
        return None;
    }
    total.checked_add(section)?.checked_add(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_cn_covers_zero_small_and_large_numbers() {
        let cases = [
            (0, "零"),
            (1, "一"),
            (9, "九"),
            (10, "十"),
            (11, "十一"),
            (12, "十二"),
            (20, "二十"),
            (99, "九十九"),
            (100, "一百"),
            (105, "一百零五"),
            (110, "一百一十"),
            (999, "九百九十九"),
            (1000, "一千"),
            (1001, "一千零一"),
            (1010, "一千零一十"),
            (3000, "三千"),
            (10_000, "一万"),
            (10_001, "一万零一"),
            (10_010, "一万零一十"),
            (100_000, "十万"),
            (1_000_000, "一百万"),
            (100_010_001, "一亿零一万零一"),
            (123_456_789, "一亿二千三百四十五万六千七百八十九"),
            (1_200_000, "一百二十万"),
            (10_010, "一万零一十"),
            (1_000_000_000_000, "一万亿"),
        ];
        for (n, expected) in cases {
            assert_eq!(to_cn(n), expected, "to_cn({n})");
        }
    }

    #[test]
    fn to_cn_ordinal_matches_official_sequence_rules() {
        assert_eq!(to_cn_ordinal(0), None);
        assert_eq!(to_cn_ordinal(1).as_deref(), Some("一"));
        assert_eq!(to_cn_ordinal(10).as_deref(), Some("十"));
        assert_eq!(to_cn_ordinal(11).as_deref(), Some("十一"));
        assert_eq!(to_cn_ordinal(20).as_deref(), Some("二十"));
        assert_eq!(to_cn_ordinal(100).as_deref(), Some("一百"));
        assert_eq!(to_cn_ordinal(105).as_deref(), Some("一百零五"));
    }

    #[test]
    fn from_cn_parses_arabic_fullwidth_and_chinese_variants() {
        assert_eq!(from_cn("0"), Some(0));
        assert_eq!(from_cn("105"), Some(105));
        assert_eq!(from_cn(" １２３ "), Some(123));
        assert_eq!(from_cn("０７"), Some(7));
        assert_eq!(from_cn("零"), Some(0));
        assert_eq!(from_cn("〇"), Some(0));
        assert_eq!(from_cn("两百三十五"), Some(235));
        assert_eq!(from_cn("壹佰零伍"), Some(105));
        assert_eq!(from_cn("一百零五"), Some(105));
        assert_eq!(from_cn("三千"), Some(3000));
        assert_eq!(from_cn("三千零五"), Some(3005));
        assert_eq!(from_cn("十"), Some(10));
        assert_eq!(from_cn("拾伍"), Some(15));
        assert_eq!(from_cn("十万"), Some(100_000));
        assert_eq!(from_cn("一亿零五万"), Some(100_050_000));
        assert_eq!(from_cn("贰拾"), Some(20));
        assert_eq!(from_cn("叁仟壹佰"), Some(3_100));
        assert_eq!(from_cn("萬"), None);
        assert_eq!(from_cn("亿"), None);
        assert_eq!(from_cn("一万萬"), None);
    }

    #[test]
    fn from_cn_rejects_invalid_or_overflowing_input() {
        assert_eq!(from_cn(""), None);
        assert_eq!(from_cn("   "), None);
        assert_eq!(from_cn("一百零五元"), None);
        assert_eq!(from_cn("12a"), None);
        assert_eq!(from_cn("１２a"), None);
        assert_eq!(from_cn("-5"), None);
        assert_eq!(from_cn("18446744073709551616"), None);
        assert_eq!(from_cn("99999999999999999999"), None);
    }

    #[test]
    fn round_trip_for_representative_values() {
        for n in [
            1, 7, 10, 11, 19, 20, 100, 105, 999, 1001, 10_005, 1_000_001, 99_999_999,
        ] {
            assert_eq!(from_cn(&to_cn(n)), Some(n), "{n} -> {} 应能往返", to_cn(n));
        }
    }
}
