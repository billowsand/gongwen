//! 时间与日期的统一封装。
//!
//! 项目原先直接使用 chrono；chrono 已被 RustSec 标记为不再维护
//! （RUSTSEC-2026-0543），底层改用 jiff 1.x。这里只保留项目实际用到的
//! 一小片接口：本机时间、RFC3339、民用日期、星期与天数加减，调用方不直接
//! 依赖具体时间库。

use jiff::civil::{Date, Weekday as JiffWeekday};
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::{Offset, TimeZone as JiffTimeZone};
use jiff::{Span, ZonedDateTime};
use std::fmt;
use std::marker::PhantomData;
use std::ops::{Add, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    fn from_jiff(day: JiffWeekday) -> Self {
        match day {
            JiffWeekday::Monday => Self::Mon,
            JiffWeekday::Tuesday => Self::Tue,
            JiffWeekday::Wednesday => Self::Wed,
            JiffWeekday::Thursday => Self::Thu,
            JiffWeekday::Friday => Self::Fri,
            JiffWeekday::Saturday => Self::Sat,
            JiffWeekday::Sunday => Self::Sun,
        }
    }

    pub fn num_days_from_monday(self) -> u32 {
        self as u32
    }
}

pub trait Datelike {
    fn year(&self) -> i32;
    fn month(&self) -> u32;
    fn day(&self) -> u32;
    fn weekday(&self) -> Weekday;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NaiveDate(Date);

impl NaiveDate {
    pub fn from_ymd_opt(year: i32, month: u32, day: u32) -> Option<Self> {
        let year = i16::try_from(year).ok()?;
        let month = i8::try_from(month).ok()?;
        let day = i8::try_from(day).ok()?;
        Date::new(year, month, day).ok().map(Self)
    }

    pub fn parse_from_str(value: &str, format: &str) -> Result<Self, String> {
        Date::strptime(format, value)
            .map(Self)
            .map_err(|e| e.to_string())
    }

    pub fn format(&self, format: &str) -> String {
        self.0.strftime(format).to_string()
    }

    pub fn with_day(&self, day: u32) -> Option<Self> {
        let day = i8::try_from(day).ok()?;
        Date::new(self.0.year(), self.0.month(), day).ok().map(Self)
    }

    pub fn pred_opt(&self) -> Option<Self> {
        self.0.yesterday().ok().map(Self)
    }
}

impl fmt::Display for NaiveDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl Datelike for NaiveDate {
    fn year(&self) -> i32 {
        i32::from(self.0.year())
    }
    fn month(&self) -> u32 {
        self.0.month() as u32
    }
    fn day(&self) -> u32 {
        self.0.day() as u32
    }
    fn weekday(&self) -> Weekday {
        Weekday::from_jiff(self.0.weekday())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Duration(Span);

#[allow(dead_code)]
impl Duration {
    pub fn days(days: i64) -> Self {
        Self(Span::new().days(days))
    }

    pub fn hours(hours: i64) -> Self {
        Self(Span::new().hours(hours))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Days(Span);

impl Days {
    pub fn num_days(self) -> i64 {
        i64::from(self.0.get_days())
    }
}

impl Add<Duration> for NaiveDate {
    type Output = Self;
    fn add(self, rhs: Duration) -> Self {
        Self(self.0 + rhs.0)
    }
}

impl std::ops::AddAssign<Duration> for NaiveDate {
    fn add_assign(&mut self, rhs: Duration) {
        *self = *self + rhs;
    }
}

impl Sub<Duration> for NaiveDate {
    type Output = Self;
    fn sub(self, rhs: Duration) -> Self {
        Self(self.0 - rhs.0)
    }
}

impl Sub for NaiveDate {
    type Output = Days;
    fn sub(self, rhs: Self) -> Days {
        Days(self.0 - rhs.0)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FixedOffset(Offset);

#[allow(dead_code)]
impl FixedOffset {
    pub fn east_opt(seconds: i32) -> Option<Self> {
        Offset::from_seconds(seconds).ok().map(Self)
    }
}

impl fmt::Display for FixedOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.0.seconds();
        let sign = if seconds < 0 { '-' } else { '+' };
        let seconds = seconds.abs();
        write!(
            f,
            "{sign}{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Local;

#[allow(dead_code)]
pub trait TimeZone: Sized {
    fn convert(&self, zoned: &ZonedDateTime) -> ZonedDateTime;
    fn zoned_from_civil(
        &self,
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> Option<ZonedDateTime>;
    fn with_ymd_and_hms(
        &self,
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> LocalResult<DateTime<Self>> {
        LocalResult(
            self.zoned_from_civil(year, month, day, hour, minute, second)
                .map(DateTime::from_zoned),
        )
    }
}

#[allow(dead_code)]
fn civil_to_zoned(
    time_zone: JiffTimeZone,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<ZonedDateTime> {
    let civil = jiff::civil::DateTime::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
        i8::try_from(hour).ok()?,
        i8::try_from(minute).ok()?,
        i8::try_from(second).ok()?,
        0,
    )
    .ok()?;
    civil.to_zoned_datetime(time_zone).ok()
}

impl TimeZone for Local {
    fn convert(&self, zoned: &ZonedDateTime) -> ZonedDateTime {
        zoned.timestamp().to_zoned_datetime(JiffTimeZone::system())
    }

    fn zoned_from_civil(
        &self,
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> Option<ZonedDateTime> {
        civil_to_zoned(
            JiffTimeZone::system(),
            year,
            month,
            day,
            hour,
            minute,
            second,
        )
    }
}

impl TimeZone for FixedOffset {
    fn convert(&self, zoned: &ZonedDateTime) -> ZonedDateTime {
        zoned
            .timestamp()
            .to_zoned_datetime(JiffTimeZone::fixed(self.0))
    }

    fn zoned_from_civil(
        &self,
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> Option<ZonedDateTime> {
        civil_to_zoned(
            JiffTimeZone::fixed(self.0),
            year,
            month,
            day,
            hour,
            minute,
            second,
        )
    }
}

pub struct LocalResult<T>(Option<T>);

#[allow(dead_code)]
impl<T> LocalResult<T> {
    pub fn single(self) -> Option<T> {
        self.0
    }

    pub fn unwrap(self) -> T {
        self.0.expect("本地时间不存在或不唯一")
    }
}

#[derive(Clone, Debug)]
pub struct DateTime<Tz> {
    inner: ZonedDateTime,
    zone: PhantomData<Tz>,
}

impl Local {
    pub fn now() -> DateTime<Local> {
        DateTime::from_zoned(ZonedDateTime::now())
    }
}

impl DateTime<Local> {
    #[allow(dead_code)]
    pub fn fixed_offset(&self) -> DateTime<FixedOffset> {
        DateTime::from_zoned(
            self.inner
                .timestamp()
                .to_zoned_datetime(JiffTimeZone::fixed(self.inner.offset())),
        )
    }
}

fn rfc3339_offset(value: &str) -> Offset {
    if value.ends_with('Z') || value.ends_with('z') {
        return Offset::UTC;
    }
    if value.len() < 6 {
        return Offset::UTC;
    }
    let (head, tail) = value.split_at(value.len() - 6);
    let sign = match tail.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return Offset::UTC,
    };
    let (hours, minutes) = tail[1..].split_once(':').unwrap_or(("", ""));
    let parse = |part: &str| part.parse::<i32>().ok();
    match (parse(hours), parse(minutes)) {
        (Some(hours), Some(minutes)) => {
            let seconds = sign * (hours * 3600 + minutes * 60);
            Offset::from_seconds(seconds).unwrap_or(Offset::UTC)
        }
        _ => {
            let _ = head;
            Offset::UTC
        }
    }
}

impl DateTime<FixedOffset> {
    pub fn parse_from_rfc3339(value: &str) -> Result<Self, String> {
        let timestamp: jiff::Timestamp = value.parse().map_err(|e: jiff::Error| e.to_string())?;
        let zoned = timestamp.to_zoned_datetime(JiffTimeZone::fixed(rfc3339_offset(value)));
        Ok(Self::from_zoned(zoned))
    }
}

impl<Tz> DateTime<Tz> {
    fn from_zoned(inner: ZonedDateTime) -> Self {
        Self {
            inner,
            zone: PhantomData,
        }
    }

    pub fn format(&self, format: &str) -> String {
        self.inner.strftime(format).to_string()
    }

    pub fn to_rfc3339(&self) -> String {
        let mut buf = Vec::new();
        DateTimePrinter::new()
            .print_timestamp_with_offset(&self.inner.timestamp(), self.inner.offset(), &mut buf)
            .expect("RFC3339 输出失败");
        String::from_utf8(buf).expect("RFC3339 时间只包含 ASCII")
    }

    pub fn date_naive(&self) -> NaiveDate {
        NaiveDate(self.inner.date())
    }

    #[allow(dead_code)]
    pub fn offset(&self) -> FixedOffset {
        FixedOffset(self.inner.offset())
    }

    pub fn with_timezone<Tz2: TimeZone>(&self, zone: &Tz2) -> DateTime<Tz2> {
        DateTime::from_zoned(zone.convert(&self.inner))
    }
}

impl<Tz> Datelike for DateTime<Tz> {
    fn year(&self) -> i32 {
        i32::from(self.inner.date().year())
    }
    fn month(&self) -> u32 {
        self.inner.date().month() as u32
    }
    fn day(&self) -> u32 {
        self.inner.date().day() as u32
    }
    fn weekday(&self) -> Weekday {
        Weekday::from_jiff(self.inner.date().weekday())
    }
}

impl<Tz> Add<Duration> for DateTime<Tz> {
    type Output = Self;
    fn add(self, rhs: Duration) -> Self {
        Self::from_zoned(self.inner + rhs.0)
    }
}

impl<Tz> Sub<Duration> for DateTime<Tz> {
    type Output = Self;
    fn sub(self, rhs: Duration) -> Self {
        Self::from_zoned(self.inner - rhs.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_parse_format_and_calendar_math_match_expectations() {
        let date = NaiveDate::parse_from_str("2026年8月4日", "%Y年%-m月%-d日").unwrap();
        assert_eq!(date.format("%Y-%m-%d"), "2026-08-04");
        assert_eq!(date.weekday(), Weekday::Tue);
        assert_eq!(
            NaiveDate::from_ymd_opt(2026, 10, 8).unwrap().weekday(),
            Weekday::Thu
        );
        let next = date + Duration::days(10);
        assert_eq!((next - date).num_days(), 10);
    }

    #[test]
    fn rfc3339_round_trips_with_local_offset() {
        let local = Local::now();
        let text = local.to_rfc3339();
        assert!(text.contains('T'));
        assert!(!text.contains('['));
        let parsed = DateTime::parse_from_rfc3339("2026-08-04T21:30:00+08:00").unwrap();
        assert_eq!(parsed.format("%H:%M:%S"), "21:30:00");
        let beijing = FixedOffset::east_opt(8 * 3600).unwrap();
        let shifted = parsed.with_timezone(&beijing);
        assert_eq!(shifted.date_naive().format("%Y-%m-%d"), "2026-08-04");
        assert_eq!(shifted.offset().to_string(), "+08:00");
    }

    #[test]
    fn constructing_local_times_and_adding_hours_works() {
        let at = Local.with_ymd_and_hms(2026, 9, 23, 10, 0, 1).unwrap();
        assert_eq!(at.format("%Y-%m-%d %H:%M:%S"), "2026-09-23 10:00:01");
        let later = at + Duration::hours(1);
        assert_eq!(later.format("%H:%M:%S"), "11:00:01");
    }
}
