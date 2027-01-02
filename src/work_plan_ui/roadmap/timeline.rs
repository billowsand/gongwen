//! 战略全景与责任矩阵共用的时间窗口、时间桶与甘特落点聚簇纯逻辑。
//!
//! 窗口与桶统一用半开日期区间 `[start, end)` 表示，支持日 / 月 / 季 / 半年 / 年刻度；
//! 节点落点在桶内按真实日历日偏移。本文件不依赖 egui `Ui`，可在单元测试中直接验证。

use crate::time_util::{Datelike, Duration, NaiveDate};
use crate::work_plan::{DateGranularity, RoadmapFilter, week};
use crate::work_plan_ui::{HorizonPreset, TimelineGranularity};
use eframe::egui;

/// 自动窗口最多一次展开的月份数（10 年），避免 1900–2200 之类数据铺出几千列。
pub(super) const MAX_WINDOW_MONTHS: usize = 120;
/// 「日」刻度窗口最多一次展开的天数，避免铺出几百列日格。
pub(super) const MAX_DAY_WINDOW_DAYS: i64 = 62;

pub(super) fn first_of_month(date: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap_or(date)
}

/// 在 `date` 基础上加 `offset` 个月（日号超出目标月末时夹紧到月末）。
pub(super) fn add_months_date(date: NaiveDate, offset: i32) -> NaiveDate {
    let zero = date.year() * 12 + date.month() as i32 - 1 + offset;
    let (y, m) = (zero.div_euclid(12), (zero.rem_euclid(12) + 1) as u32);
    let last_day = week::last_day_of_month(y, m).map(|d| d.day()).unwrap_or(28);
    NaiveDate::from_ymd_opt(y, m, date.day().min(last_day)).unwrap_or(date)
}

/// `b - a` 的整月差（按年、月计算）。
pub(super) fn months_between(a: NaiveDate, b: NaiveDate) -> i32 {
    (b.year() - a.year()) * 12 + b.month() as i32 - a.month() as i32
}

pub(super) fn date_dot(date: NaiveDate) -> String {
    format!("{}.{:02}", date.year(), date.month())
}

pub(super) fn date_cn(date: NaiveDate) -> String {
    format!("{}年{}月", date.year(), date.month())
}

/// 供展示窗口起止标签：按日刻度用 `MM-DD` 起止，其余用 `YYYY.MM`。
pub(super) fn window_range_label(model: &TimelineModel) -> String {
    if model.unit == TimelineGranularity::Day {
        let s = model.first_start();
        let e = model.last_inclusive();
        if s.year() == e.year() {
            format!(
                "{}.{:02}.{:02}–{:02}.{:02}",
                s.year(),
                s.month(),
                s.day(),
                e.month(),
                e.day()
            )
        } else {
            format!("{}–{}", s.format("%Y-%m-%d"), e.format("%Y-%m-%d"))
        }
    } else {
        format!(
            "{} – {}",
            date_dot(model.first_start()),
            date_dot(model.last_inclusive())
        )
    }
}

pub(super) fn resolve_unit(
    granularity: TimelineGranularity,
    total_months: usize,
) -> TimelineGranularity {
    if granularity != TimelineGranularity::Auto {
        return granularity;
    }
    if total_months <= 15 {
        TimelineGranularity::Month
    } else if total_months <= 42 {
        TimelineGranularity::Quarter
    } else if total_months <= 72 {
        TimelineGranularity::HalfYear
    } else {
        TimelineGranularity::Year
    }
}

/// 对齐到自然桶起点：日为当天，月为当月 1 日，季为季首月 1 日，半年为 1/7 月 1 日，年为 1 月 1 日。
fn align_date_down(date: NaiveDate, unit: TimelineGranularity) -> NaiveDate {
    match unit {
        TimelineGranularity::Day => date,
        TimelineGranularity::Auto | TimelineGranularity::Month => first_of_month(date),
        TimelineGranularity::Quarter => {
            let m = ((date.month() - 1) / 3) * 3 + 1;
            NaiveDate::from_ymd_opt(date.year(), m, 1).unwrap_or(date)
        }
        TimelineGranularity::HalfYear => {
            let m = if date.month() <= 6 { 1 } else { 7 };
            NaiveDate::from_ymd_opt(date.year(), m, 1).unwrap_or(date)
        }
        TimelineGranularity::Year => NaiveDate::from_ymd_opt(date.year(), 1, 1).unwrap_or(date),
    }
}

fn next_bucket_start(date: NaiveDate, unit: TimelineGranularity) -> NaiveDate {
    match unit {
        TimelineGranularity::Day => date + Duration::days(1),
        TimelineGranularity::Auto | TimelineGranularity::Month => add_months_date(date, 1),
        TimelineGranularity::Quarter => add_months_date(date, 3),
        TimelineGranularity::HalfYear => add_months_date(date, 6),
        TimelineGranularity::Year => add_months_date(date, 12),
    }
}

pub(super) fn min_bucket_width(unit: TimelineGranularity) -> f32 {
    match unit {
        TimelineGranularity::Day => 30.0,
        TimelineGranularity::Auto | TimelineGranularity::Month => 40.0,
        TimelineGranularity::Quarter => 44.0,
        TimelineGranularity::HalfYear => 52.0,
        TimelineGranularity::Year => 76.0,
    }
}

/// 桶宽自适应铺满公式：视野够宽时刚好铺满无右余死白，过窄时退回最小可读宽横滚。
pub(super) fn bucket_width_for(
    unit: TimelineGranularity,
    timeline_view_w: f32,
    bucket_count: usize,
) -> f32 {
    let n = bucket_count.max(1) as f32;
    (timeline_view_w / n).max(min_bucket_width(unit))
}

/// 解析当前视野起止日期 `[start, end)` 与提示：日刻度窗口限制跨度，自动期限优先取合法起止筛选并受最大窗口月数约束。
pub(super) fn resolve_window(
    filter: &RoadmapFilter,
    horizon: HorizonPreset,
    granularity: TimelineGranularity,
    refs_due_minmax: Option<(NaiveDate, NaiveDate)>,
    reference: NaiveDate,
    shift: i32,
) -> (NaiveDate, NaiveDate, Option<String>) {
    let valid_filter_range = filter.validation_error().is_none();
    let from = if valid_filter_range {
        filter.start_date()
    } else {
        None
    };
    let to = if valid_filter_range {
        filter.end_date()
    } else {
        None
    };

    let fixed_months = match horizon {
        HorizonPreset::Year1 => Some(12),
        HorizonPreset::Year3 => Some(36),
        HorizonPreset::Year5 => Some(60),
        HorizonPreset::Auto => None,
    };
    if let Some(months) = fixed_months {
        let base_start = from
            .map(first_of_month)
            .or_else(|| refs_due_minmax.map(|(min, _)| first_of_month(min)))
            .unwrap_or_else(|| first_of_month(reference));
        let start = add_months_date(base_start, shift);
        return (start, add_months_date(start, months), None);
    }

    if granularity == TimelineGranularity::Day {
        let mut notice = if !valid_filter_range
            && (!filter.due_from.trim().is_empty() || !filter.due_to.trim().is_empty())
        {
            Some("起止日期格式无效，暂按匹配节点的时间范围显示".to_string())
        } else {
            None
        };
        let (base_start, span_days) = match (from, to) {
            (Some(f), Some(t)) => {
                let raw_days = (t - f).num_days().max(0) + 1;
                if raw_days > MAX_DAY_WINDOW_DAYS {
                    notice = Some(format!(
                        "起止日期跨度超过 {MAX_DAY_WINDOW_DAYS} 天，按日刻度先显示前 {MAX_DAY_WINDOW_DAYS} 天；可用「前一段 / 后一段」或起止日期浏览"
                    ));
                }
                (f, raw_days.clamp(1, MAX_DAY_WINDOW_DAYS))
            }
            (Some(f), None) => (f, 31),
            (None, Some(t)) => (t - Duration::days(30), 31),
            (None, None) => {
                if let Some((min_d, max_d)) = refs_due_minmax {
                    let raw_days = (max_d - min_d).num_days().max(0) + 1;
                    if raw_days > MAX_DAY_WINDOW_DAYS {
                        notice = Some(format!(
                            "数据时间跨度超过 {MAX_DAY_WINDOW_DAYS} 天，按日刻度先显示从最早到期日起 {MAX_DAY_WINDOW_DAYS} 天；可设置起止日期或点「前一段 / 后一段」浏览"
                        ));
                        (min_d, MAX_DAY_WINDOW_DAYS)
                    } else {
                        (min_d, raw_days.max(14))
                    }
                } else {
                    let base = first_of_month(reference);
                    let span = (add_months_date(base, 1) - base).num_days().max(1);
                    (base, span)
                }
            }
        };
        let shifted = add_months_date(base_start, shift);
        return (shifted, shifted + Duration::days(span_days), notice);
    }

    // Auto（月为单位）
    let has_due_input = !filter.due_from.trim().is_empty() || !filter.due_to.trim().is_empty();
    if has_due_input && valid_filter_range {
        match (from, to) {
            (Some(f), Some(t)) => {
                let f_m = first_of_month(f);
                let raw_span = (months_between(f_m, first_of_month(t)).max(0) as usize) + 1;
                if raw_span > MAX_WINDOW_MONTHS {
                    return (
                        add_months_date(f_m, shift),
                        add_months_date(add_months_date(f_m, shift), MAX_WINDOW_MONTHS as i32),
                        Some(
                            "起止日期跨度超过 10 年，已先显示前 120 个月；可缩小起止范围"
                                .to_string(),
                        ),
                    );
                }
                let months = raw_span.max(12);
                let start = add_months_date(f_m, shift);
                return (start, add_months_date(start, months as i32), None);
            }
            (Some(f), None) => {
                let start = add_months_date(first_of_month(f), shift);
                return (start, add_months_date(start, 12), None);
            }
            (None, Some(t)) => {
                let base = add_months_date(first_of_month(t), -11);
                let start = add_months_date(base, shift);
                return (start, add_months_date(start, 12), None);
            }
            (None, None) => {}
        }
    }

    let mut notice = if has_due_input && !valid_filter_range {
        Some("起止日期格式无效，暂按匹配节点的时间范围显示".to_string())
    } else {
        None
    };
    if let Some((min_d, max_d)) = refs_due_minmax {
        let f_m = first_of_month(min_d);
        let raw_span = (months_between(f_m, first_of_month(max_d)).max(0) as usize) + 1;
        if raw_span > MAX_WINDOW_MONTHS {
            notice = Some(
                "数据时间跨度超过 10 年，已先显示前 120 个月；可设置起止日期缩小范围".to_string(),
            );
            let start = add_months_date(f_m, shift);
            return (
                start,
                add_months_date(start, MAX_WINDOW_MONTHS as i32),
                notice,
            );
        }
        let months = raw_span.max(12);
        let start = add_months_date(f_m, shift);
        return (start, add_months_date(start, months as i32), notice);
    }

    let fallback = add_months_date(
        NaiveDate::from_ymd_opt(reference.year(), 1, 1).unwrap_or(reference),
        shift,
    );
    (fallback, add_months_date(fallback, 12), notice)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TimelineBucket {
    pub start: NaiveDate,
    /// 半开区间上界（不含）。
    pub end: NaiveDate,
}

impl TimelineBucket {
    /// 桶内最后一天（含）。
    pub fn last_day(&self) -> NaiveDate {
        self.end - Duration::days(1)
    }

    pub fn days(&self) -> i64 {
        (self.end - self.start).num_days().max(1)
    }

    pub fn is_single_day(&self) -> bool {
        self.days() == 1
    }

    pub fn is_single_month(&self) -> bool {
        self.start.day() == 1 && self.end == add_months_date(self.start, 1)
    }
}

#[derive(Clone, Debug)]
pub(super) struct TimelineModel {
    pub unit: TimelineGranularity,
    pub buckets: Vec<TimelineBucket>,
    pub bucket_w: f32,
    pub total_w: f32,
    pub window_start: NaiveDate,
    pub window_end: NaiveDate,
}

impl TimelineModel {
    pub fn new(
        window_start: NaiveDate,
        window_end: NaiveDate,
        granularity: TimelineGranularity,
        timeline_view_w: f32,
    ) -> Self {
        let approx_months = (months_between(
            first_of_month(window_start),
            first_of_month(window_end - Duration::days(1)),
        )
        .max(0) as usize)
            + 1;
        let unit = resolve_unit(granularity, approx_months);
        let mut cursor = align_date_down(window_start, unit);
        let mut buckets = Vec::new();
        while cursor < window_end && buckets.len() < 5000 {
            let next = next_bucket_start(cursor, unit);
            if next <= cursor {
                break;
            }
            buckets.push(TimelineBucket {
                start: cursor,
                end: next,
            });
            cursor = next;
        }
        if buckets.is_empty() {
            buckets.push(TimelineBucket {
                start: window_start,
                end: window_end.max(window_start + Duration::days(1)),
            });
        }
        let bucket_w = bucket_width_for(unit, timeline_view_w, buckets.len());
        let total_w = bucket_w * buckets.len() as f32;
        Self {
            unit,
            buckets,
            bucket_w,
            total_w,
            window_start,
            window_end,
        }
    }

    pub fn window_months(&self) -> usize {
        ((months_between(
            first_of_month(self.window_start),
            first_of_month(self.window_end - Duration::days(1)),
        )
        .max(0)
            + 1) as usize)
            .max(1)
    }

    pub fn window_days(&self) -> i64 {
        (self.window_end - self.window_start).num_days().max(1)
    }

    pub fn first_start(&self) -> NaiveDate {
        self.buckets
            .first()
            .map(|b| b.start)
            .unwrap_or(self.window_start)
    }

    pub fn last_inclusive(&self) -> NaiveDate {
        self.buckets
            .last()
            .map(|b| b.last_day())
            .unwrap_or(self.window_end - Duration::days(1))
    }

    pub fn bucket_index_of(&self, date: NaiveDate) -> Option<usize> {
        self.buckets
            .iter()
            .position(|b| date >= b.start && date < b.end)
    }

    /// 日期在整张时间轴上的相对像素 x（相对时间轴左缘，桶内按真实日历日比例偏移）。
    pub fn relative_x_of(&self, date: NaiveDate) -> Option<f32> {
        let bi = self.bucket_index_of(date)?;
        let bucket = &self.buckets[bi];
        let days = bucket.days().max(1) as f32;
        let off = (date - bucket.start).num_days().clamp(0, (days as i64) - 1) as f32;
        let frac = (off + 0.5) / days;
        Some(bi as f32 * self.bucket_w + frac * self.bucket_w)
    }

    /// 桶标签的候选文案（从完整到紧凑）。配合 `select_bucket_label` 按实测宽度选择。
    pub fn label_options(unit: TimelineGranularity, bucket: &TimelineBucket) -> Vec<String> {
        match unit {
            TimelineGranularity::Day => {
                let d = bucket.start.day();
                vec![format!("{d}日"), format!("{d}")]
            }
            TimelineGranularity::Auto | TimelineGranularity::Month => {
                let m = bucket.start.month();
                vec![format!("{m}月"), format!("{m}")]
            }
            TimelineGranularity::Quarter => {
                let q = (bucket.start.month() - 1) / 3 + 1;
                vec![format!("第{q}季度"), format!("Q{q}")]
            }
            TimelineGranularity::HalfYear => {
                if bucket.start.month() <= 6 {
                    vec!["上半年".to_string(), "H1".to_string()]
                } else {
                    vec!["下半年".to_string(), "H2".to_string()]
                }
            }
            TimelineGranularity::Year => {
                let y = bucket.start.year();
                vec![format!("{y} 年"), format!("{y}")]
            }
        }
    }

    /// 在当前桶宽内挑一个宽度不超槽位的标签；任何候选都超宽时逐字截断加省略号。
    pub fn select_bucket_label(
        unit: TimelineGranularity,
        bucket: &TimelineBucket,
        max_text_w: f32,
        measure: impl Fn(&str) -> f32,
    ) -> String {
        let max_w = max_text_w.max(4.0);
        let options = Self::label_options(unit, bucket);
        for option in &options {
            if measure(option) <= max_w {
                return option.clone();
            }
        }
        let last = options.last().cloned().unwrap_or_default();
        truncate_with_ellipsis(&last, max_w, measure)
    }
}

/// 纯宽度截断：保证 `measure` 返回值不超过 `max_w`。
pub(super) fn truncate_with_ellipsis(
    text: &str,
    max_w: f32,
    measure: impl Fn(&str) -> f32,
) -> String {
    if measure(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let mut low = 0usize;
    let mut high = chars.len();
    let mut best = 0usize;
    while low <= high {
        let mid = (low + high) / 2;
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if measure(&candidate) <= max_w {
            best = mid;
            low = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            high = mid - 1;
        }
    }
    if best == 0 {
        return String::new();
    }
    chars[..best].iter().collect::<String>() + "…"
}

/// 连续同属一个自然年的桶段 `(start_bucket_idx, end_bucket_idx_exclusive, year)`。
pub(super) fn year_bands(buckets: &[TimelineBucket]) -> Vec<(usize, usize, i32)> {
    let mut bands = Vec::new();
    let mut index = 0usize;
    while index < buckets.len() {
        let year = buckets[index].start.year();
        let mut end = index + 1;
        while end < buckets.len() && buckets[end].start.year() == year {
            end += 1;
        }
        bands.push((index, end, year));
        index = end;
    }
    bands
}

/// 日刻度顶栏用的连续同月桶段 `(start_idx, end_exclusive, year, month)`。
pub(super) fn month_bands(buckets: &[TimelineBucket]) -> Vec<(usize, usize, i32, u32)> {
    let mut bands = Vec::new();
    let mut index = 0usize;
    while index < buckets.len() {
        let (year, month) = (buckets[index].start.year(), buckets[index].start.month());
        let mut end = index + 1;
        while end < buckets.len()
            && buckets[end].start.year() == year
            && buckets[end].start.month() == month
        {
            end += 1;
        }
        bands.push((index, end, year, month));
        index = end;
    }
    bands
}

/// 节点日期解析（规范 `YYYY-MM-DD` 优先，兼容内存里尚未归一的常见日期输入）。
pub(super) fn node_due_date(node: &crate::work_plan::RoadNode) -> Option<NaiveDate> {
    week::parse_due_date(&node.due_date).or_else(|| week::parse_due_input(&node.due_date))
}

/// 日期桶中文短标签：单日桶为 `2026年6月15日`，单月桶为 `2026年6月`，其余为起止范围。
pub(super) fn bucket_title_cn(model: &TimelineModel, bi: usize) -> String {
    let bucket = &model.buckets[bi];
    if bucket.is_single_day() {
        return format!(
            "{}年{}月{}日",
            bucket.start.year(),
            bucket.start.month(),
            bucket.start.day()
        );
    }
    if model.unit == TimelineGranularity::Month || bucket.is_single_month() {
        return format!("{}年{}月", bucket.start.year(), bucket.start.month());
    }
    let end = bucket.last_day();
    if bucket.start.year() == end.year() && bucket.start.month() == end.month() {
        format!(
            "{}年{}月{}日–{}日",
            bucket.start.year(),
            bucket.start.month(),
            bucket.start.day(),
            end.day()
        )
    } else if bucket.start.year() == end.year() {
        format!(
            "{}年{}月–{}月",
            bucket.start.year(),
            bucket.start.month(),
            end.month()
        )
    } else {
        format!(
            "{}年{}月–{}年{}月",
            bucket.start.year(),
            bucket.start.month(),
            end.year(),
            end.month()
        )
    }
}

/// 供看板、甘特聚合弹窗等按 `DateGranularity` 格式化节点日期（非标准原文原样返回）。
pub(super) fn node_due_label(node: &crate::work_plan::RoadNode, g: DateGranularity) -> String {
    if node.due_date.trim().is_empty() {
        "未排期".to_string()
    } else {
        week::format_due_by_granularity(&node.due_date, g)
    }
}

pub(super) const GANTT_CLUSTER_GAP: f32 = 30.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct GanttCluster {
    pub center_x: f32,
    /// 成员节点在原任务中的 `node_index`（升序，不含重复）。
    pub members: Vec<usize>,
}

impl GanttCluster {
    /// 固定 28×28 点击热区：因相邻簇中心距 ≥30，任意两簇热区绝不重叠。
    pub fn hit_rect(&self, origin_x: f32, center_y: f32) -> egui::Rect {
        egui::Rect::from_center_size(
            egui::pos2(origin_x + self.center_x, center_y),
            egui::vec2(28.0, 28.0),
        )
    }
}

/// 按理想像素中心距离聚类（相邻中心距 `< 30` 归为一簇，传递聚类）。
///
/// 证明热区两两不交：对相邻两簇 A、B，排序后必有 `min(B) - max(A) >= 30`；
/// 均值中心满足 `center(B) >= min(B)`、`center(A) <= max(A)`，故 `center(B) - center(A) >= 30`，
/// 两个半宽 14 的 28px 热区之间至少留 2px 间隙。
pub(super) fn layout_gantt_clusters(points: &[(f32, usize)]) -> Vec<GanttCluster> {
    let mut sorted: Vec<(f32, usize)> = points.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut groups: Vec<Vec<(f32, usize)>> = Vec::new();
    for item in sorted {
        if let Some(last_group) = groups.last_mut()
            && let Some((last_x, _)) = last_group.last()
            && item.0 - *last_x < GANTT_CLUSTER_GAP
        {
            last_group.push(item);
            continue;
        }
        groups.push(vec![item]);
    }

    groups
        .into_iter()
        .map(|group| {
            let center_x = group.iter().map(|(x, _)| *x).sum::<f32>() / group.len() as f32;
            let mut members: Vec<usize> = group.iter().map(|(_, ni)| *ni).collect();
            members.sort_unstable();
            GanttCluster { center_x, members }
        })
        .collect()
}

pub(super) fn severity_rank(status: crate::work_plan::NodeStatus) -> u8 {
    use crate::work_plan::NodeStatus;
    match status {
        NodeStatus::Delayed => 5,
        NodeStatus::Doing => 4,
        NodeStatus::Todo => 3,
        NodeStatus::None => 2,
        NodeStatus::Done => 1,
    }
}

pub(super) const GANTT_LABEL_H: f32 = 18.0;
pub(super) const GANTT_LABEL_GAP: f32 = 6.0;

pub(super) fn gantt_label_lane_tops(row_top: f32, row_h: f32) -> [f32; 2] {
    [row_top + 4.0, row_top + row_h - GANTT_LABEL_H - 6.0]
}

pub(super) fn layout_gantt_labels(
    items: &[(f32, String, String)],
    origin_x: f32,
    lane_tops: [f32; 2],
    left_bound: f32,
    right_bound: f32,
    measure: impl Fn(&str) -> f32,
) -> Vec<(egui::Rect, String)> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| items[a].0.total_cmp(&items[b].0).then_with(|| a.cmp(&b)));
    let mut intervals: [Vec<(f32, f32)>; 2] = [Vec::new(), Vec::new()];
    let mut out = vec![(egui::Rect::NOTHING, String::new()); items.len()];

    let conflicts =
        |x: f32, w: f32, a: f32, b: f32| x < b + GANTT_LABEL_GAP && x + w + GANTT_LABEL_GAP > a;
    let push_right = |iv: &[(f32, f32)], mut x: f32, w: f32| -> f32 {
        loop {
            let mut next_x = x;
            for &(a, b) in iv {
                if conflicts(x, w, a, b) && b + GANTT_LABEL_GAP > next_x {
                    next_x = b + GANTT_LABEL_GAP;
                }
            }
            if next_x <= x {
                return x;
            }
            x = next_x;
        }
    };
    let push_left = |iv: &[(f32, f32)], mut x: f32, w: f32| -> f32 {
        loop {
            let mut next_x = x;
            for &(a, b) in iv {
                if conflicts(x, w, a, b) {
                    let cand = a - GANTT_LABEL_GAP - w;
                    if cand < next_x {
                        next_x = cand;
                    }
                }
            }
            if next_x >= x {
                return x;
            }
            x = next_x;
        }
    };

    for (rank, &idx) in order.iter().enumerate() {
        let cx = origin_x + items[idx].0;
        let pref = rank % 2;
        let other = 1 - pref;
        for text in [&items[idx].1, &items[idx].2] {
            if text.is_empty() {
                continue;
            }
            let w = measure(text) + 10.0;
            if w > right_bound - left_bound {
                continue;
            }
            let candidates = [
                (pref, push_right(&intervals[pref], cx + 10.0, w)),
                (other, push_right(&intervals[other], cx + 10.0, w)),
                (pref, push_left(&intervals[pref], cx - 10.0 - w, w)),
                (other, push_left(&intervals[other], cx - 10.0 - w, w)),
            ];
            if let Some(&(lane, x)) = candidates
                .iter()
                .find(|(_, x)| *x >= left_bound - 0.01 && *x + w <= right_bound + 0.01)
            {
                intervals[lane].push((x, x + w));
                out[idx] = (
                    egui::Rect::from_min_size(
                        egui::pos2(x, lane_tops[lane]),
                        egui::vec2(w, GANTT_LABEL_H),
                    ),
                    text.clone(),
                );
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::NodeStatus;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn reference() -> NaiveDate {
        d(2026, 1, 15)
    }

    #[test]
    fn horizon_presets_produce_expected_bucket_counts_and_granularity() {
        let filter = RoadmapFilter::default();

        let (start, end, _) = resolve_window(
            &filter,
            HorizonPreset::Year1,
            TimelineGranularity::Auto,
            None,
            reference(),
            0,
        );
        assert_eq!(start, d(2026, 1, 1));
        assert_eq!(end, d(2027, 1, 1));
        let m1 = TimelineModel::new(start, end, TimelineGranularity::Auto, 960.0);
        assert_eq!(m1.unit, TimelineGranularity::Month);
        assert_eq!(m1.buckets.len(), 12);
        assert_eq!(m1.buckets[0].start, d(2026, 1, 1));
        assert_eq!(m1.buckets[11].start, d(2026, 12, 1));
        assert_eq!(m1.bucket_index_of(d(2026, 12, 31)), Some(11));
        assert_eq!(m1.bucket_index_of(d(2025, 12, 31)), None);
        assert_eq!(m1.bucket_index_of(d(2027, 1, 1)), None);

        // 3 年：12 个 Quarter 桶，季度内按真实日比例偏移（1 月 15 日在 Q1 内靠前，2 月 15 日居中，3 月 15 日靠后）。
        let (start3, end3, _) = resolve_window(
            &filter,
            HorizonPreset::Year3,
            TimelineGranularity::Auto,
            None,
            reference(),
            0,
        );
        assert_eq!(start3, d(2026, 1, 1));
        assert_eq!(end3, d(2029, 1, 1));
        let m3 = TimelineModel::new(start3, end3, TimelineGranularity::Auto, 960.0);
        assert_eq!(m3.unit, TimelineGranularity::Quarter);
        assert_eq!(m3.buckets.len(), 12);
        let q_jan = m3.relative_x_of(d(2026, 1, 15)).unwrap() / m3.bucket_w;
        let q_feb = m3.relative_x_of(d(2026, 2, 15)).unwrap() / m3.bucket_w;
        let q_mar = m3.relative_x_of(d(2026, 3, 15)).unwrap() / m3.bucket_w;
        assert!(q_jan < q_feb && q_feb < q_mar);
        assert!(q_jan > 0.0 && q_mar < 1.0);

        // 同月不同日落点不同，同日重合。
        let j10 = m3.relative_x_of(d(2026, 1, 10)).unwrap();
        let j20 = m3.relative_x_of(d(2026, 1, 20)).unwrap();
        assert!(j20 > j10 + 1.0, "同月 10 日与 20 日落点应拉开");

        let (start5, end5, _) = resolve_window(
            &filter,
            HorizonPreset::Year5,
            TimelineGranularity::Auto,
            None,
            reference(),
            0,
        );
        let m5 = TimelineModel::new(start5, end5, TimelineGranularity::Auto, 960.0);
        assert_eq!(m5.unit, TimelineGranularity::HalfYear);
        assert_eq!(m5.buckets.len(), 10);

        let m_long = TimelineModel::new(
            d(2026, 1, 1),
            d(2034, 1, 1),
            TimelineGranularity::Auto,
            960.0,
        );
        assert_eq!(m_long.unit, TimelineGranularity::Year);
        assert_eq!(m_long.buckets.len(), 8);

        let (shifted, _, _) = resolve_window(
            &filter,
            HorizonPreset::Year1,
            TimelineGranularity::Auto,
            None,
            reference(),
            12,
        );
        assert_eq!(shifted, d(2027, 1, 1));
    }

    #[test]
    fn day_granularity_buckets_and_window_shifting() {
        let filter = RoadmapFilter {
            due_from: "2026-06-10".into(),
            due_to: "2026-06-20".into(),
            ..Default::default()
        };
        let (start, end, notice) = resolve_window(
            &filter,
            HorizonPreset::Auto,
            TimelineGranularity::Day,
            None,
            reference(),
            0,
        );
        assert_eq!((start, end), (d(2026, 6, 10), d(2026, 6, 21)));
        assert!(notice.is_none());
        let model = TimelineModel::new(start, end, TimelineGranularity::Day, 660.0);
        assert_eq!(model.unit, TimelineGranularity::Day);
        assert_eq!(model.buckets.len(), 11);
        assert!(model.buckets.iter().all(|b| b.is_single_day()));
        assert_eq!(model.bucket_index_of(d(2026, 6, 15)), Some(5));
        assert_eq!(model.bucket_index_of(d(2026, 6, 9)), None);
        assert_eq!(model.bucket_index_of(d(2026, 6, 21)), None);
        let x15 = model.relative_x_of(d(2026, 6, 15)).unwrap();
        assert!((x15 - 5.5 * model.bucket_w).abs() < 1e-3, "日桶内节点居中");

        // 平移 1 个月：仍保持固定 11 天宽度。
        let (s2, e2, _) = resolve_window(
            &filter,
            HorizonPreset::Auto,
            TimelineGranularity::Day,
            None,
            reference(),
            1,
        );
        assert_eq!(s2, d(2026, 7, 10));
        assert_eq!((e2 - s2).num_days(), 11);

        // 超过 62 天的跨度截断并给提示。
        let long_filter = RoadmapFilter {
            due_from: "2026-01-01".into(),
            due_to: "2026-12-31".into(),
            ..Default::default()
        };
        let (_, long_end, notice) = resolve_window(
            &long_filter,
            HorizonPreset::Auto,
            TimelineGranularity::Day,
            None,
            reference(),
            0,
        );
        assert_eq!((long_end - d(2026, 1, 1)).num_days(), MAX_DAY_WINDOW_DAYS);
        assert!(notice.is_some_and(|n| n.contains("62")));
    }

    #[test]
    fn bucket_width_fills_wide_view_and_respects_minimum_on_narrow_view() {
        let wide = bucket_width_for(TimelineGranularity::Month, 1000.0, 12);
        assert!((wide * 12.0 - 1000.0).abs() < 0.01);
        let narrow = bucket_width_for(TimelineGranularity::Month, 200.0, 12);
        assert_eq!(narrow, min_bucket_width(TimelineGranularity::Month));
        assert_eq!(
            min_bucket_width(TimelineGranularity::Day),
            30.0,
            "日桶最小宽小于月桶"
        );
    }

    #[test]
    fn extreme_1900_to_2200_span_is_capped_with_notice() {
        let filter = RoadmapFilter::default();
        let refs = Some((d(1900, 1, 1), d(2200, 1, 1)));
        let (start, end, notice) = resolve_window(
            &filter,
            HorizonPreset::Auto,
            TimelineGranularity::Auto,
            refs,
            reference(),
            0,
        );
        assert!((end - start).num_days() <= MAX_WINDOW_MONTHS as i64 * 31);
        assert_eq!(start, d(1900, 1, 1));
        assert!(notice.as_deref().is_some_and(|s| s.contains("120")));
        let model = TimelineModel::new(start, end, TimelineGranularity::Auto, 1000.0);
        assert_eq!(model.unit, TimelineGranularity::Year);
        assert!(model.buckets.len() <= 10);
    }

    #[test]
    fn custom_filter_range_rounds_up_to_complete_buckets() {
        let filter = RoadmapFilter {
            due_from: "2026-02".into(),
            due_to: "2027-03".into(),
            ..Default::default()
        };
        let (start, end, notice) = resolve_window(
            &filter,
            HorizonPreset::Auto,
            TimelineGranularity::Auto,
            None,
            reference(),
            0,
        );
        assert_eq!(start, d(2026, 2, 1));
        assert_eq!(end, d(2027, 4, 1));
        assert!(notice.is_none());
        let model = TimelineModel::new(start, end, TimelineGranularity::Quarter, 900.0);
        assert_eq!(model.unit, TimelineGranularity::Quarter);
        assert_eq!(model.first_start(), d(2026, 1, 1));
        assert_eq!(model.buckets.len(), 5);
        assert_eq!(model.bucket_index_of(d(2026, 2, 14)), Some(0));
        assert_eq!(model.bucket_index_of(d(2027, 3, 31)), Some(4));
        assert_eq!(model.bucket_index_of(d(2027, 4, 1)), None);
    }

    #[test]
    fn gantt_clusters_keep_all_same_month_nodes_and_disjoint_hit_rects() {
        let same = vec![(120.0, 0), (120.0, 1), (120.0, 2), (120.0, 3), (120.0, 4)];
        let clusters = layout_gantt_clusters(&same);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members, vec![0, 1, 2, 3, 4]);
        assert!((clusters[0].center_x - 120.0).abs() < 1e-4);

        let scattered = vec![
            (0.0, 0),
            (10.0, 1),
            (39.9, 2),
            (80.0, 3),
            (110.0, 4),
            (300.0, 5),
        ];
        let clusters = layout_gantt_clusters(&scattered);
        let all_members: Vec<usize> = clusters.iter().flat_map(|c| c.members.clone()).collect();
        assert_eq!(all_members.len(), 6);
        for pair in clusters.windows(2) {
            assert!(pair[1].center_x - pair[0].center_x >= 29.99);
            let r0 = pair[0].hit_rect(50.0, 200.0);
            let r1 = pair[1].hit_rect(50.0, 200.0);
            assert!(!r0.intersects(r1), "相邻簇热区不得重叠：{r0:?} vs {r1:?}");
            assert_eq!(r0.width(), 28.0);
        }
        let boundary = layout_gantt_clusters(&[(0.0, 0), (30.0, 1)]);
        assert_eq!(boundary.len(), 2);
        assert!(
            !boundary[0]
                .hit_rect(0.0, 0.0)
                .intersects(boundary[1].hit_rect(0.0, 0.0))
        );
    }

    #[test]
    fn labels_degrade_without_exceeding_bucket_slot_width() {
        let buckets = [
            TimelineBucket {
                start: d(2026, 3, 15),
                end: d(2026, 3, 16),
            },
            TimelineBucket {
                start: d(2026, 4, 1),
                end: d(2026, 5, 1),
            },
            TimelineBucket {
                start: d(2026, 4, 1),
                end: d(2026, 7, 1),
            },
            TimelineBucket {
                start: d(2026, 7, 1),
                end: d(2027, 1, 1),
            },
            TimelineBucket {
                start: d(2026, 1, 1),
                end: d(2027, 1, 1),
            },
        ];
        let units = [
            TimelineGranularity::Day,
            TimelineGranularity::Month,
            TimelineGranularity::Quarter,
            TimelineGranularity::HalfYear,
            TimelineGranularity::Year,
        ];
        for (unit, bucket) in units.iter().zip(buckets.iter()) {
            for max_w in [14.0f32, 24.0, 38.0, 48.0, 70.0] {
                let measure = |s: &str| {
                    s.chars()
                        .map(|c| if c.is_ascii() { 8.0 } else { 12.5 })
                        .sum::<f32>()
                };
                let label = TimelineModel::select_bucket_label(*unit, bucket, max_w, measure);
                assert!(
                    measure(&label) <= max_w.max(4.0) + 1e-3,
                    "{unit:?} 标签 {label:?} 超出槽宽 {max_w}"
                );
            }
        }
    }

    #[test]
    fn month_bands_group_day_buckets_by_calendar_month() {
        let model = TimelineModel::new(
            d(2026, 6, 28),
            d(2026, 7, 3),
            TimelineGranularity::Day,
            300.0,
        );
        let bands = month_bands(&model.buckets);
        assert_eq!(bands, vec![(0, 3, 2026, 6), (3, 5, 2026, 7)]);
    }

    #[test]
    fn severity_orders_delayed_first() {
        assert!(
            severity_rank(NodeStatus::Delayed) > severity_rank(NodeStatus::Doing)
                && severity_rank(NodeStatus::Doing) > severity_rank(NodeStatus::Todo)
                && severity_rank(NodeStatus::Todo) > severity_rank(NodeStatus::None)
                && severity_rank(NodeStatus::None) > severity_rank(NodeStatus::Done)
        );
    }

    #[test]
    fn fixed_horizon_overrides_day_and_anchors_to_filter_start_month() {
        let filter = RoadmapFilter {
            due_from: "2026-11-05".into(),
            due_to: "2027-10-20".into(),
            ..Default::default()
        };
        let (s, e, notice) = resolve_window(
            &filter,
            HorizonPreset::Year1,
            TimelineGranularity::Day,
            None,
            reference(),
            0,
        );
        assert_eq!((s, e), (d(2026, 11, 1), d(2027, 11, 1)));
        assert!(notice.is_none());
        let m = TimelineModel::new(s, e, TimelineGranularity::Month, 960.0);
        assert_eq!(m.bucket_index_of(d(2026, 11, 15)), Some(0));
        assert_eq!(m.bucket_index_of(d(2027, 10, 20)), Some(11));

        let (s_auto, e_auto, _) = resolve_window(
            &filter,
            HorizonPreset::Year1,
            TimelineGranularity::Auto,
            None,
            reference(),
            0,
        );
        assert_eq!((s_auto, e_auto), (d(2026, 11, 1), d(2027, 11, 1)));
        assert!(s_auto > d(2026, 1, 1), "不得回退到筛选年份 1 月 1 日");

        let (s3, e3, _) = resolve_window(
            &RoadmapFilter::default(),
            HorizonPreset::Year3,
            TimelineGranularity::Day,
            Some((d(2026, 4, 12), d(2027, 2, 1))),
            reference(),
            0,
        );
        assert_eq!((s3, e3), (d(2026, 4, 1), d(2029, 4, 1)));
        let (s_shift, _, _) = resolve_window(
            &filter,
            HorizonPreset::Year1,
            TimelineGranularity::Month,
            None,
            reference(),
            1,
        );
        assert_eq!(s_shift, d(2026, 12, 1), "shift 按月平移月锚点");
    }

    #[test]
    fn gantt_labels_never_overlap_and_stay_clear_of_diamond_and_neighbor_rows() {
        let row_top = 162.0;
        let row_h = 84.0;
        let center_y = row_top + row_h * 0.5;
        let lanes = gantt_label_lane_tops(row_top, row_h);
        assert!(lanes[0] + GANTT_LABEL_H < center_y - 7.5);
        assert!(lanes[1] > center_y + 7.5);
        assert!(lanes[1] + GANTT_LABEL_H <= row_top + row_h - 6.0 + 0.01);

        let realistic: Vec<(f32, String, String)> = (0..12)
            .map(|i| {
                let m = i + 1;
                (
                    i as f32 * 78.0 + 10.0,
                    format!("{m}月·节点简称{i}"),
                    format!("{m}月"),
                )
            })
            .collect();
        let placed = layout_gantt_labels(&realistic, 100.0, lanes, 100.0, 1060.0, |s| {
            s.chars().count() as f32 * 11.5
        });
        assert_eq!(placed.len(), realistic.len());
        for i in 0..placed.len() {
            let (rect, text) = &placed[i];
            assert!(
                rect.is_positive() && !text.is_empty(),
                "常规 1 年视野 {i} 号标签不应被丢弃"
            );
            assert!(
                rect.left() >= 99.5 && rect.right() <= 1060.5,
                "常规视野标签应留在画布左右界内：{rect:?}"
            );
            assert!(
                rect.top() >= row_top - 0.01 && rect.bottom() <= row_top + row_h - 5.9,
                "标签必须留在任务行内且不压底部分隔线：{rect:?}"
            );
            assert!(
                rect.bottom() <= center_y - 8.0 || rect.top() >= center_y + 8.0,
                "标签不得压住菱形：{rect:?}"
            );
            for (j, (other_rect, _)) in placed.iter().enumerate().skip(i + 1) {
                let other = *other_rect;
                assert!(
                    !rect.intersects(other),
                    "标签 {i} 与 {j} 重叠：{rect:?} vs {other:?}"
                );
                if (rect.top() - other.top()).abs() < 0.1 {
                    let gap = if rect.left() >= other.left() {
                        rect.left() - other.right()
                    } else {
                        other.left() - rect.right()
                    };
                    assert!(
                        gap >= GANTT_LABEL_GAP - 0.05,
                        "同泳道标签 {i} 与 {j} 间距不足：{gap}"
                    );
                }
            }
        }

        let dense: Vec<(f32, String, String)> = (0..24)
            .map(|i| {
                (
                    260.0 + (i % 4) as f32 * 8.0,
                    format!("12月·密集验收节点标签{i}"),
                    "12月".to_string(),
                )
            })
            .collect();
        let dense_placed = layout_gantt_labels(&dense, 0.0, lanes, 0.0, 300.0, |s| {
            s.chars().count() as f32 * 11.5
        });
        let valid: Vec<egui::Rect> = dense_placed
            .iter()
            .map(|(r, _)| *r)
            .filter(|r| r.is_positive())
            .collect();
        assert!(!valid.is_empty(), "拥挤场景仍应尽量放下部分紧凑标签");
        for (i, rect) in valid.iter().enumerate() {
            assert!(rect.left() >= -0.01 && rect.right() <= 300.01);
            for other in &valid[i + 1..] {
                assert!(
                    !rect.intersects(*other),
                    "拥挤场景标签重叠：{rect:?} vs {other:?}"
                );
            }
        }
    }
}
