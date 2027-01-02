//! 周的日期计算：一律以周一日期 `YYYY-MM-DD` 作为一周的键。
//!
//! 界面与报表里的「2026年第44周（11月2日–11月8日）」「2026年11月-12月」都由这里
//! 现算，不存库，避免跨年、跨月时口径漂移。

use crate::time_util::{Datelike, Duration, NaiveDate, Weekday};

/// 路线图节点日期的显示粒度：按年 / 按季度 / 按月 / 按日。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DateGranularity {
    Year,
    Quarter,
    Month,
    #[default]
    Day,
}

impl DateGranularity {
    pub const ALL: [DateGranularity; 4] = [Self::Year, Self::Quarter, Self::Month, Self::Day];

    pub fn label(self) -> &'static str {
        match self {
            Self::Year => "年",
            Self::Quarter => "季度",
            Self::Month => "月",
            Self::Day => "日",
        }
    }
}

/// 月份所属季度（1–4）。
pub fn quarter_of(month: u32) -> u32 {
    (month.saturating_sub(1) / 3) + 1
}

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

/// 某月最后一天（闰年 2 月为 29 日，平年 2 月为 28 日；限 1900–2200 年）。
pub fn last_day_of_month(year: i32, month: u32) -> Option<NaiveDate> {
    if !(1900..=2200).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(ny, nm, 1).map(|d| d - Duration::days(1))
}

/// 某季度最后一天（Q1→3月31日、Q2→6月30日、Q3→9月30日、Q4→12月31日）。
pub fn last_day_of_quarter(year: i32, quarter: u32) -> Option<NaiveDate> {
    if !(1..=4).contains(&quarter) {
        return None;
    }
    last_day_of_month(year, quarter * 3)
}

/// 严格解析规范存储格式 `YYYY-MM-DD`（限 1900–2200 且为真实日历日期）。
pub fn parse_due_date(value: &str) -> Option<NaiveDate> {
    let date = parse_date(value.trim())?;
    ((1900..=2200).contains(&date.year())).then_some(date)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DueParts {
    Day(i32, u32, u32),
    Month(i32, u32),
    Quarter(i32, u32),
    Year(i32),
}

fn parse_quarter_parts(compact: &str) -> Option<DueParts> {
    let norm = compact.replace('年', "-").replace(['.', '．', '/'], "-");
    let (body, unit_stripped) = if let Some(b) = norm.strip_suffix("季度") {
        (b, true)
    } else if let Some(b) = norm.strip_suffix('季') {
        (b, true)
    } else {
        (norm.as_str(), false)
    };
    let (y_part, q_part) = if let Some((y, q)) = body.rsplit_once('-') {
        (y, q)
    } else {
        let idx = body.find(['Q', 'q'])?;
        (&body[..idx], &body[idx..])
    };
    if y_part.len() != 4 || !y_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let year: i32 = y_part.parse().ok()?;
    if !(1900..=2200).contains(&year) {
        return None;
    }
    let quarter = if let Some(num) = q_part.strip_prefix(['Q', 'q']) {
        if num.len() != 1 {
            return None;
        }
        num.parse::<u32>().ok()?
    } else if unit_stripped {
        match q_part {
            "1" | "一" => 1,
            "2" | "二" => 2,
            "3" | "三" => 3,
            "4" | "四" => 4,
            _ => return None,
        }
    } else {
        return None;
    };
    (1..=4)
        .contains(&quarter)
        .then_some(DueParts::Quarter(year, quarter))
}

fn parse_due_parts(raw: &str) -> Option<DueParts> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let compact: String = trimmed.chars().filter(|ch| !ch.is_whitespace()).collect();
    if compact.is_empty() {
        return None;
    }
    if let Some(parts) = parse_quarter_parts(&compact) {
        return Some(parts);
    }

    // 先剥末尾单位，再统一替换内部「年 / 月」为分隔符，避免「2026年6月日」被误当月份。
    let body = if let Some(b) = compact.strip_suffix('日') {
        b.to_string()
    } else if let Some(b) = compact.strip_suffix('月') {
        b.to_string()
    } else if let Some(b) = compact.strip_suffix('年') {
        b.to_string()
    } else {
        compact.clone()
    };
    let norm = body
        .replace(['年', '月'], "-")
        .replace(['.', '．', '/'], "-");
    let parts: Vec<&str> = norm.split('-').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let parse_year = |s: &str| -> Option<i32> {
        if s.len() != 4 {
            return None;
        }
        let y: i32 = s.parse().ok()?;
        ((1900..=2200).contains(&y)).then_some(y)
    };
    match parts.as_slice() {
        [y, m, d] => {
            if m.len() > 2 || d.len() > 2 {
                return None;
            }
            let year = parse_year(y)?;
            let month: u32 = m.parse().ok()?;
            let day: u32 = d.parse().ok()?;
            NaiveDate::from_ymd_opt(year, month, day).map(|_| DueParts::Day(year, month, day))
        }
        [y, m] => {
            if m.len() > 2 {
                return None;
            }
            let year = parse_year(y)?;
            let month: u32 = m.parse().ok()?;
            last_day_of_month(year, month).map(|_| DueParts::Month(year, month))
        }
        [y] => parse_year(y).map(DueParts::Year),
        _ => None,
    }
}

/// 宽容解析节点时间输入并归一为完整日历日期（Excel 导入与节点弹窗共用）：
/// - 年月日（`2026-06-15`、`2026/6/5`、`2026年6月5日`）→ 原日；
/// - 只到月（`2026-06`、`2026年6月`、`2026年\n6月`）→ 该月最后一天；
/// - 只到季度（`2026Q2`、`2026年Q2`、`2026年2季度`、`2026年二季度`）→ 该季度最后一天；
/// - 只到年（`2026`、`2026年`）→ 该年 12 月 31 日。
///
/// 空串、非真实日期或无法识别文本返回 `None`。
pub fn parse_due_input(raw: &str) -> Option<NaiveDate> {
    match parse_due_parts(raw)? {
        DueParts::Day(y, m, d) => NaiveDate::from_ymd_opt(y, m, d),
        DueParts::Month(y, m) => last_day_of_month(y, m),
        DueParts::Quarter(y, q) => last_day_of_quarter(y, q),
        DueParts::Year(y) => last_day_of_month(y, 12),
    }
}

/// 解析起止筛选边界为完整日期（闭区间）：
/// - `end = false`（开始）：完整日期取当日，只到月取当月 1 日、只到季取季首月 1 日、只到年取 1 月 1 日；
/// - `end = true`（结束）：完整日期取当日，只到月取月末、只到季取季末、只到年取 12 月 31 日。
pub fn parse_date_bound(raw: &str, end: bool) -> Option<NaiveDate> {
    match parse_due_parts(raw)? {
        DueParts::Day(y, m, d) => NaiveDate::from_ymd_opt(y, m, d),
        DueParts::Month(y, m) if !end => NaiveDate::from_ymd_opt(y, m, 1),
        DueParts::Month(y, m) => last_day_of_month(y, m),
        DueParts::Quarter(y, q) if !end => {
            NaiveDate::from_ymd_opt(y, (q.saturating_sub(1)) * 3 + 1, 1)
        }
        DueParts::Quarter(y, q) => last_day_of_quarter(y, q),
        DueParts::Year(y) if !end => NaiveDate::from_ymd_opt(y, 1, 1),
        DueParts::Year(y) => last_day_of_month(y, 12),
    }
}

/// 规范化存储的日期字段：可识别的日期统一成 `YYYY-MM-DD`，空串保持空；
/// 无法识别的非标准时间标记（如「待定」）原样保留（折叠换行，与导入一致）。
pub fn normalize_due_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(date) = parse_due_input(trimmed) {
        return format_date(date);
    }
    trimmed.replace(['\n', '\r'], " ").trim().to_string()
}

/// 返回一段日期输入本身的精度（年 / 季度 / 月 / 日），用于提示用户补全了哪一级。
pub fn due_input_precision(raw: &str) -> Option<DateGranularity> {
    match parse_due_parts(raw)? {
        DueParts::Day(..) => Some(DateGranularity::Day),
        DueParts::Month(..) => Some(DateGranularity::Month),
        DueParts::Quarter(..) => Some(DateGranularity::Quarter),
        DueParts::Year(..) => Some(DateGranularity::Year),
    }
}

/// 按显示粒度格式化节点日期；非标准原文原样返回（空串返回空串）。
pub fn format_due_by_granularity(due_date: &str, granularity: DateGranularity) -> String {
    match parse_due_input(due_date) {
        Some(date) => match granularity {
            DateGranularity::Year => format!("{}年", date.year()),
            DateGranularity::Quarter => {
                format!("{}年Q{}", date.year(), quarter_of(date.month()))
            }
            DateGranularity::Month => format!("{}年{}月", date.year(), date.month()),
            DateGranularity::Day => {
                format!("{}年{}月{}日", date.year(), date.month(), date.day())
            }
        },
        None => due_date.trim().to_string(),
    }
}

/// 紧凑卡片日期标签（看板等）：`2026` / `2026.Q2` / `2026.06` / `2026.06.15`。
pub fn format_due_compact(due_date: &str, granularity: DateGranularity) -> String {
    match parse_due_input(due_date) {
        Some(date) => match granularity {
            DateGranularity::Year => format!("{}", date.year()),
            DateGranularity::Quarter => {
                format!("{}.Q{}", date.year(), quarter_of(date.month()))
            }
            DateGranularity::Month => format!("{}.{:02}", date.year(), date.month()),
            DateGranularity::Day => {
                format!("{}.{:02}.{:02}", date.year(), date.month(), date.day())
            }
        },
        None => {
            let t = due_date.trim();
            if t.is_empty() {
                "未排期".to_string()
            } else {
                t.to_string()
            }
        }
    }
}

/// 悬停完整提示：「2026年6月15日（星期一）」，非标准原文原样返回，空串给「未填写时间节点」。
pub fn format_due_full_tip(due_date: &str) -> String {
    match parse_due_input(due_date) {
        Some(date) => {
            let wd = match date.weekday() {
                Weekday::Mon => "一",
                Weekday::Tue => "二",
                Weekday::Wed => "三",
                Weekday::Thu => "四",
                Weekday::Fri => "五",
                Weekday::Sat => "六",
                Weekday::Sun => "日",
            };
            format!(
                "{}年{}月{}日（星期{}）",
                date.year(),
                date.month(),
                date.day(),
                wd
            )
        }
        None => {
            let t = due_date.trim();
            if t.is_empty() {
                "未填写时间节点".to_string()
            } else {
                format!("原时间标记：{t}")
            }
        }
    }
}

/// 单周简表标题里的明确期间：带完整周一/周日日期，跨年 ISO 周也不会有歧义。
pub fn single_week_period_label(week_start: &str) -> String {
    let Some((monday, sunday)) = week_bounds(week_start) else {
        return String::new();
    };
    format!(
        "（{}年第{}周 {}～{}）",
        iso_week_year(monday),
        iso_week_number(monday),
        format_date(monday),
        format_date(sunday)
    )
}

/// 从单周简表标题恢复本周周一：优先完整 `YYYY-MM-DD`，兼容旧导出标题里的 `MM-DD～MM-DD`。
pub fn parse_single_week_start(title: &str) -> Option<String> {
    static HEAD_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(\d{4})\s*年\s*第\s*(\d{1,2})\s*周").expect("固定正则")
    });
    static FULL_DATE_RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\d{4}-\d{2}-\d{2}").expect("固定正则"));
    static MD_RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(\d{1,2})-(\d{1,2})").expect("固定正则"));
    let caps = HEAD_RE.captures(title)?;
    let iso_year: i32 = caps.get(1)?.as_str().parse().ok()?;
    let iso_week: u32 = caps.get(2)?.as_str().parse().ok()?;
    for found in FULL_DATE_RE.find_iter(title) {
        if let Some(date) = parse_date(found.as_str())
            && iso_week_year(date) == iso_year
            && iso_week_number(date) == iso_week
        {
            return Some(format_date(monday_of(date)));
        }
    }
    let tail = caps.get(0)?.end();
    if let Some(md) = MD_RE.captures(&title[tail..]) {
        let month: u32 = md.get(1)?.as_str().parse().ok()?;
        let day: u32 = md.get(2)?.as_str().parse().ok()?;
        for candidate_year in [iso_year - 1, iso_year, iso_year + 1] {
            let candidate = format!("{candidate_year:04}-{month:02}-{day:02}");
            if let Some(date) = parse_date(&candidate)
                && iso_week_year(date) == iso_year
                && iso_week_number(date) == iso_week
            {
                return Some(format_date(monday_of(date)));
            }
        }
    }
    None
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
    fn date_bound_accepts_year_month_quarter_and_day() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day);
        assert_eq!(parse_date_bound("", false), None);
        assert_eq!(parse_date_bound("2026", false), d(2026, 1, 1));
        assert_eq!(parse_date_bound("2026", true), d(2026, 12, 31));
        assert_eq!(parse_date_bound("2026-07", false), d(2026, 7, 1));
        assert_eq!(parse_date_bound("2026年7月", true), d(2026, 7, 31));
        assert_eq!(parse_date_bound("2026.7", false), d(2026, 7, 1));
        assert_eq!(parse_date_bound("2026-07-15", false), d(2026, 7, 15));
        assert_eq!(parse_date_bound("2026/7/15", true), d(2026, 7, 15));
        assert_eq!(parse_date_bound("2026年7月15日", true), d(2026, 7, 15));
        assert_eq!(parse_date_bound("2026Q2", false), d(2026, 4, 1));
        assert_eq!(parse_date_bound("2026年2季度", true), d(2026, 6, 30));
        assert_eq!(parse_date_bound("2026-13", false), None);
        assert_eq!(parse_date_bound("2026-02-30", true), None);
        assert_eq!(parse_date_bound("abc", true), None);
    }

    #[test]
    fn lenient_due_input_completes_period_end_and_keeps_real_days() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day);
        // 完整年月日保留原日（含非补零写法与分隔符）。
        assert_eq!(parse_due_input("2026-06-15"), d(2026, 6, 15));
        assert_eq!(parse_due_input("2026/6/5"), d(2026, 6, 5));
        assert_eq!(parse_due_input("2026.6.5"), d(2026, 6, 5));
        assert_eq!(parse_due_input("2026年6月5日"), d(2026, 6, 5));
        assert_eq!(parse_due_input("2024-2-29"), d(2024, 2, 29));
        // 只到月补月末（含闰年 2 月）。
        assert_eq!(parse_due_input("2026-06"), d(2026, 6, 30));
        assert_eq!(parse_due_input("2026年\n6月"), d(2026, 6, 30));
        assert_eq!(parse_due_input("2026-04"), d(2026, 4, 30));
        assert_eq!(parse_due_input("2026-01"), d(2026, 1, 31));
        assert_eq!(parse_due_input("2026-02"), d(2026, 2, 28));
        assert_eq!(parse_due_input("2024-02"), d(2024, 2, 29));
        assert_eq!(parse_due_input("2026年12月"), d(2026, 12, 31));
        // 季度末与年末。
        assert_eq!(parse_due_input("2026Q1"), d(2026, 3, 31));
        assert_eq!(parse_due_input("2026年Q2"), d(2026, 6, 30));
        assert_eq!(parse_due_input("2026年2季度"), d(2026, 6, 30));
        assert_eq!(parse_due_input("2026年三季度"), d(2026, 9, 30));
        assert_eq!(parse_due_input("2026Q4"), d(2026, 12, 31));
        assert_eq!(parse_due_input("2026"), d(2026, 12, 31));
        assert_eq!(parse_due_input("2026年"), d(2026, 12, 31));
        // 非法输入拒绝。
        for bad in [
            "",
            "待定",
            "2026--1",
            "+2026-01",
            "2026-",
            "2026-13",
            "2026-02-29",
            "2026-06-31",
            "2026年6月日",
            "2026Q5",
            "2026-Q0",
            "2026-1-2-3",
            "明年",
        ] {
            assert_eq!(parse_due_input(bad), None, "{bad} 不应被识别");
        }
        assert_eq!(parse_due_date("2026-6-15"), None, "严格格式要求补零");
        assert_eq!(parse_due_date("2026-06-15"), d(2026, 6, 15));
        assert_eq!(normalize_due_date("2026年6月"), "2026-06-30");
        assert_eq!(normalize_due_date("2026-06-05"), "2026-06-05");
        assert_eq!(normalize_due_date("待定"), "待定");
        assert_eq!(normalize_due_date(" "), "");
    }

    #[test]
    fn due_formatting_supports_all_four_granularities() {
        assert_eq!(
            format_due_by_granularity("2026-06-15", DateGranularity::Day),
            "2026年6月15日"
        );
        assert_eq!(
            format_due_by_granularity("2026-06-15", DateGranularity::Month),
            "2026年6月"
        );
        assert_eq!(
            format_due_by_granularity("2026-06-15", DateGranularity::Quarter),
            "2026年Q2"
        );
        assert_eq!(
            format_due_by_granularity("2026-06-15", DateGranularity::Year),
            "2026年"
        );
        assert_eq!(
            format_due_compact("2026-06-15", DateGranularity::Day),
            "2026.06.15"
        );
        assert_eq!(
            format_due_compact("2026-06-15", DateGranularity::Month),
            "2026.06"
        );
        assert_eq!(
            format_due_compact("2026-06-15", DateGranularity::Quarter),
            "2026.Q2"
        );
        assert_eq!(
            format_due_compact("2026-06-15", DateGranularity::Year),
            "2026"
        );
        assert_eq!(format_due_full_tip("2026-06-15"), "2026年6月15日（星期一）");
        assert_eq!(format_due_compact("待定", DateGranularity::Day), "待定");
        assert_eq!(format_due_compact("", DateGranularity::Day), "未排期");
    }

    #[test]
    fn iso_weeks_at_year_edges() {
        assert_eq!(iso_week_number(parse_date("2026-01-01").unwrap()), 1);
        assert_eq!(iso_week_number(parse_date("2026-12-31").unwrap()), 53);
        assert_eq!(iso_week_number(parse_date("2026-11-02").unwrap()), 45);
    }

    #[test]
    fn single_week_period_roundtrips_even_across_iso_year_boundary() {
        for monday in ["2026-11-02", "2025-12-29", "2026-12-28"] {
            let label = format!("计划标题{}", single_week_period_label(monday));
            assert_eq!(parse_single_week_start(&label).as_deref(), Some(monday));
        }
        assert_eq!(
            parse_single_week_start("计划（2026年第1周 12-29～01-04）").as_deref(),
            Some("2025-12-29")
        );
    }
}
