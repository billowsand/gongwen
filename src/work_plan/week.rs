//! 周的日期计算：一律以周一日期 `YYYY-MM-DD` 作为一周的键。
//!
//! 界面与报表里的「2026年第44周（11月2日–11月8日）」「2026年11月-12月」都由这里
//! 现算，不存库，避免跨年、跨月时口径漂移。

use crate::time_util::{Datelike, Duration, NaiveDate};

pub fn parse_date(value: &str) -> Option<NaiveDate> {
    let value = value.trim();
    if value.len() != 10 {
        return None;
    }
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    let round = date.format("%Y-%m-%d");
    (round == value).then_some(date)
}

pub fn format_date(date: NaiveDate) -> String {
    date.format("%Y-%m-%d")
}

/// 某天所在周的周一。
pub fn monday_of(date: NaiveDate) -> NaiveDate {
    let back = date.weekday().num_days_from_monday();
    date - Duration::days(i64::from(back))
}

pub fn add_days(date: NaiveDate, days: i64) -> NaiveDate {
    date + Duration::days(days)
}

/// 把任意一周的键规范成周一日期；不是合法日期时原样返回。
pub fn normalize_week_start(value: &str) -> String {
    parse_date(value)
        .map(|date| format_date(monday_of(date)))
        .unwrap_or_else(|| value.trim().to_string())
}

/// 这一周的周一与周日。
pub fn week_bounds(week_start: &str) -> Option<(NaiveDate, NaiveDate)> {
    let monday = parse_date(week_start)?;
    Some((monday, add_days(monday, 6)))
}

/// ISO 周号（周一为一周开始，含 1 月 4 日的那周为第 1 周）。
pub fn iso_week_number(date: NaiveDate) -> u32 {
    let year = date.year();
    let jan4 = NaiveDate::from_ymd_opt(year, 1, 4).expect("1 月 4 日总是合法日期");
    let first_monday = add_days(jan4, -i64::from(jan4.weekday().num_days_from_monday()));
    if date < first_monday {
        // 落在上一年最后一周。
        let prev_jan4 = NaiveDate::from_ymd_opt(year - 1, 1, 4).expect("1 月 4 日");
        let prev_monday = add_days(
            prev_jan4,
            -i64::from(prev_jan4.weekday().num_days_from_monday()),
        );
        let days = (date - prev_monday).num_days();
        return (days / 7 + 1) as u32;
    }
    let next_jan4 = NaiveDate::from_ymd_opt(year + 1, 1, 4).expect("1 月 4 日");
    let next_monday = add_days(
        next_jan4,
        -i64::from(next_jan4.weekday().num_days_from_monday()),
    );
    if date >= next_monday {
        return 1;
    }
    let days = (date - first_monday).num_days();
    (days / 7 + 1) as u32
}

/// ISO 周号所属的周历年：取该周星期四所在年份（跨年周不会把 2025-12-29
/// 那一周写成「2025年第1周」）。
pub fn iso_week_year(date: NaiveDate) -> i32 {
    add_days(monday_of(date), 3).year()
}

/// 界面与标题里的周标签：「2026年第44周（11-02～11-08）」。
pub fn week_label(week_start: &str) -> String {
    let Some((monday, sunday)) = week_bounds(week_start) else {
        return week_start.to_string();
    };
    let week = iso_week_number(monday);
    format!(
        "{}年第{}周（{}～{}）",
        iso_week_year(monday),
        week,
        monday.format("%m-%d"),
        sunday.format("%m-%d")
    )
}

/// 简短周标签：「第44周（11-02～11-08）」。
pub fn week_short_label(week_start: &str) -> String {
    let Some((monday, sunday)) = week_bounds(week_start) else {
        return week_start.to_string();
    };
    format!(
        "第{}周（{}～{}）",
        iso_week_number(monday),
        monday.format("%m-%d"),
        sunday.format("%m-%d")
    )
}

/// 按勾选的周生成报表标题里的期间说明：`2026年11月-12月`、`2026年11月-2027年1月`。
pub fn period_label(weeks: &[String]) -> String {
    let mut bounds = weeks.iter().filter_map(|week| week_bounds(week));
    let Some((first, _)) = bounds.next() else {
        return String::new();
    };
    let mut last = add_days(first, 6);
    for (_, sunday) in bounds {
        if sunday > last {
            last = sunday;
        }
    }
    if first.year() == last.year() {
        if first.month() == last.month() {
            format!("{}年{}月", first.year(), first.month())
        } else {
            format!("{}年{}月-{}月", first.year(), first.month(), last.month())
        }
    } else {
        format!(
            "{}年{}月-{}年{}月",
            first.year(),
            first.month(),
            last.year(),
            last.month()
        )
    }
}

/// 解析「2026年6月」「2026年\n6月」「2026.6」「2026-06」「2026/6」为 `YYYY-MM`。
pub fn parse_due_ym(raw: &str) -> Option<(i32, u32)> {
    let compact: String = raw
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .replace("年", "-")
        .replace("月", "")
        .replace(['.', '/', '．'], "-");
    let mut parts = compact.split('-').filter(|part| !part.is_empty());
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    ((1900..=2200).contains(&year) && (1..=12).contains(&month)).then_some((year, month))
}

/// `YYYY-MM` → 「2026年\n6月」；报表里样表的时间节点就是这种两行写法。
pub fn format_due_cell(due_ym: &str) -> String {
    match parse_ym(due_ym) {
        Some((year, month)) => format!("{year}年\n{month}月"),
        None => due_ym.to_string(),
    }
}

/// `YYYY-MM` → 「2026年6月」，界面显示用。
pub fn format_due_short(due_ym: &str) -> String {
    match parse_ym(due_ym) {
        Some((year, month)) => format!("{year}年{month}月"),
        None => due_ym.to_string(),
    }
}

/// 解析筛选用的年月边界：支持 `YYYY-MM`、`2026年7月`、`2026.7` 等写法；
/// 只填四位年份时，开始年月按 1 月、结束年月按 12 月处理。空串或非法输入返回 `None`。
pub fn parse_month_bound(raw: &str, end: bool) -> Option<(i32, u32)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(ym) = parse_due_ym(raw) {
        return Some(ym);
    }
    let year: i32 = raw.parse().ok()?;
    ((1900..=2200).contains(&year)).then_some((year, if end { 12 } else { 1 }))
}

pub fn parse_ym(value: &str) -> Option<(i32, u32)> {
    let value = value.trim();
    let (year, month) = value.split_once('-')?;
    let year: i32 = year.parse().ok()?;
    let month: u32 = month.parse().ok()?;
    ((1900..=2200).contains(&year) && (1..=12).contains(&month)).then_some((year, month))
}

/// 周所在的年（按周一）。
pub fn week_year(week_start: &str) -> Option<i32> {
    parse_date(week_start).map(|date| date.year())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monday_and_labels() {
        // 2026-11-02 是周一；2026-11-08 是周日。
        assert_eq!(
            monday_of(parse_date("2026-11-08").unwrap()).format("%Y-%m-%d"),
            "2026-11-02"
        );
        assert_eq!(
            monday_of(parse_date("2026-11-02").unwrap()).format("%Y-%m-%d"),
            "2026-11-02"
        );
        assert_eq!(week_label("2026-11-02"), "2026年第45周（11-02～11-08）");
        assert_eq!(week_label("2025-12-29"), "2026年第1周（12-29～01-04）");
        assert_eq!(week_label("2020-12-28"), "2020年第53周（12-28～01-03）");
        assert_eq!(
            period_label(&["2026-11-02".into(), "2026-11-30".into()]),
            "2026年11月-12月"
        );
        assert_eq!(
            period_label(&["2026-12-28".into(), "2027-01-04".into()]),
            "2026年12月-2027年1月"
        );
        assert_eq!(period_label(&["2026-11-02".into()]), "2026年11月");
    }

    #[test]
    fn due_ym_accepts_common_spellings() {
        assert_eq!(parse_due_ym("2026年\n6月"), Some((2026, 6)));
        assert_eq!(parse_due_ym("2026年11月"), Some((2026, 11)));
        assert_eq!(parse_due_ym("2026.3"), Some((2026, 3)));
        assert_eq!(parse_due_ym("2026-03"), Some((2026, 3)));
        assert_eq!(parse_due_ym("2026/12"), Some((2026, 12)));
        assert_eq!(parse_due_ym("明年"), None);
        assert_eq!(format_due_cell("2026-06"), "2026年\n6月");
    }

    #[test]
    fn month_bound_accepts_year_only_and_rejects_bad_text() {
        assert_eq!(parse_month_bound("", false), None);
        assert_eq!(parse_month_bound("2026", false), Some((2026, 1)));
        assert_eq!(parse_month_bound("2026", true), Some((2026, 12)));
        assert_eq!(parse_month_bound("2026-07", false), Some((2026, 7)));
        assert_eq!(parse_month_bound("2026年7月", true), Some((2026, 7)));
        assert_eq!(parse_month_bound("2026.7", false), Some((2026, 7)));
        assert_eq!(parse_month_bound("2026-13", false), None);
        assert_eq!(parse_month_bound("abc", true), None);
    }

    #[test]
    fn iso_weeks_at_year_edges() {
        assert_eq!(iso_week_number(parse_date("2026-01-01").unwrap()), 1);
        assert_eq!(iso_week_number(parse_date("2026-12-31").unwrap()), 53);
        assert_eq!(iso_week_number(parse_date("2026-11-02").unwrap()), 45);
    }
}
