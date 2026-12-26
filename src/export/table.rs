//! 与 mdx official/research 共用思路的智能表格列宽分析。

use super::{ColumnAlign, TableSpan, inline_segments, table_span_at};
use crate::document::table::{cell_lines, has_cell_break};
use regex::Regex;
use std::ops::Range;
use std::sync::OnceLock;

const SHORT_TEXT_THRESHOLD: f64 = 8.0;
const LONG_TEXT_THRESHOLD: f64 = 20.0;
const NUMERIC_RATIO_THRESHOLD: f64 = 0.8;
const MIN_WIDTH_RATIO: f64 = 0.8;
const MAX_WIDTH_RATIO: f64 = 4.0;
const CJK_WIDTH_FACTOR: f64 = 1.8;
const NARROW_NUMERIC_MAX_DIGITS: usize = 2;
const NARROW_NUMERIC_WIDTH_EM: f64 = 2.0;
// 公函版心宽 156mm，附件表格为 14bp，折合约 31.6 个全角字宽。
// tabularray 默认每列左右各留约 6pt，因此另按每列 0.85em 计入横向开销。
const PORTRAIT_TABLE_WIDTH_EM: f64 = 31.6;
const COLUMN_PADDING_EM: f64 = 0.85;
const MIN_READABLE_COLUMN_EM: f64 = 2.0;
const MAX_PROSE_COLUMN_EM: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColumnAlignment {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ColumnWidth {
    Relative(f64),
    FixedEm(f64),
}

#[derive(Debug, Clone, Copy)]
struct ColumnLayout {
    alignment: ColumnAlignment,
    width: ColumnWidth,
}

#[derive(Debug, Clone, Default)]
struct ColumnStats {
    total_width: f64,
    max_width: f64,
    count: usize,
    numeric_count: usize,
    has_long_text: bool,
    has_punctuation: bool,
    all_short_digits: bool,
}

impl ColumnStats {
    /// 整列都是短数字的列按固定宽度处理：它既不参与相对宽度分配，
    /// 也不该被跨过它的合并单元格撑宽。
    fn is_fixed(&self) -> bool {
        self.count > 0 && self.all_short_digits
    }
}

/// 显示宽度。单元格有手动换行（`<br>`，或已换成 `\n` 的纯文本）时取最宽的那一行：
/// 列宽要装下的是一行，不是几行连起来的总长。
fn display_width(value: &str) -> f64 {
    cell_lines(value)
        .into_iter()
        .flat_map(|line| line.split('\n'))
        .map(|line| {
            line.chars()
                .map(|ch| if ch.is_ascii() { 1.0 } else { CJK_WIDTH_FACTOR })
                .sum::<f64>()
        })
        .fold(0.0, f64::max)
}

/// 剥掉行内 Markdown 标记、保留花脸稿哨兵的纯文本。
/// 与 plain_text 的可见字符严格一一对应（哨兵不占字符数），但哨兵位置按原文保留，
/// 因此按行切分后交给只处理哨兵的渲染器也不会把转义字面星号当成强调标记二次剥掉。
pub(crate) fn plain_keep_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let push_gap = |gap: &str, out: &mut String| {
        out.extend(
            gap.chars()
                .filter(|ch| crate::export::is_redline_sentinel(*ch)),
        );
    };
    for (source, ch, _, _) in crate::export::inline_char_spans(text) {
        push_gap(&text[cursor..source.start], &mut out);
        out.push(ch);
        cursor = source.end;
    }
    push_gap(&text[cursor.min(text.len())..], &mut out);
    out
}

/// 姓名格能否走「纯文本姓名」捷径（2 字空一字、4 字缩宽）：所有片段都是普通样式
/// （不含 kai / bold）。格内只要带局部强调或加粗就交给逐片段渲染，不能整格换字体。
pub(crate) fn is_plain_name_cell(cell: &str) -> bool {
    let segments = inline_segments(cell);
    !segments.is_empty() && segments.iter().all(|segment| !segment.bold && !segment.kai)
}

fn plain_cell_text(value: &str) -> String {
    // 滤掉花脸稿哨兵：它们不占版面，但字符数会被算进列宽，让一张表凭空变宽
    // 甚至被误判成需要横排。手动换行换成 `\n`，`<br>` 几个字符不算宽度。
    cell_lines(value)
        .into_iter()
        .map(|line| {
            inline_segments(line)
                .iter()
                .flat_map(|segment| segment.text.chars())
                .filter(|ch| !crate::export::is_redline_sentinel(*ch))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn cjk_em_width(value: &str) -> f64 {
    display_width(&plain_cell_text(value)) / CJK_WIDTH_FACTOR
}

/// TeX 通常不会在连续的西文、数字和常用连接符中间断行，这部分必须完整放进列内。
fn max_unbreakable_width_em(value: &str) -> f64 {
    let plain = plain_cell_text(value);
    let mut current = String::new();
    let mut maximum: f64 = 0.0;
    for ch in plain.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '/' | '-' | ':' | '.' | '%' | '_' | '@') {
            current.push(ch);
        } else if !current.is_empty() {
            maximum = maximum.max(display_width(&current) / CJK_WIDTH_FACTOR);
            current.clear();
        }
    }
    maximum
}

fn percentile_75(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    // nearest-rank：ceil(0.75 * n) - 1，避免两三个样本时退化成取最短值。
    values[(values.len() * 3).div_ceil(4) - 1]
}

/// 判断一张表在竖向版心内是否会因列数和列内容共同作用而过度拥挤。
///
/// 算法估算每列保持可读性所需的最小宽度：短字段按一行、普通字段按两行、
/// 含句读的长说明按三行容纳；表头最多允许两行，并保护不可断开的西文/数字串。
/// 所有列的最小宽度加上单元格内边距超过竖向版心时，横页才真正有收益。
/// 横向合并单元格的需求按跨度摊到它跨过的各列上，合并标题不会单独撑大一列。
pub(super) fn requires_landscape(
    rows: &[Vec<String>],
    spans: &[TableSpan],
    header_rows: usize,
) -> bool {
    let column_count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if column_count <= 1 {
        return false;
    }

    let required_content_width = (0..column_count)
        .map(|column_index| column_requirement(rows, spans, header_rows, column_index))
        .sum::<f64>();

    required_content_width + column_count as f64 * COLUMN_PADDING_EM > PORTRAIT_TABLE_WIDTH_EM
}

/// 单列保持可读所需的最小字宽；横向合并格的需求摊分到跨度上后与普通内容取较大值。
/// 多行表头取这一列里最宽的那格单列表头。
fn column_requirement(
    rows: &[Vec<String>],
    spans: &[TableSpan],
    header_rows: usize,
    column_index: usize,
) -> f64 {
    // 横向合并格的内容不能算到单列头上，否则合并标题会被当成“一列要装下整句”
    // 而误判成需要横排。锚点格与覆盖格都跳过，需求另由 merged_requirement 给出。
    let single_column = |row: usize| {
        table_span_at(spans, row, column_index).is_none_or(|span| span.column_span == 1)
    };
    let header = rows
        .iter()
        .enumerate()
        .take(header_rows.max(1))
        .filter(|(row_index, _)| single_column(*row_index))
        .filter_map(|(_, row)| row.get(column_index))
        .map(String::as_str)
        .max_by(|a, b| cjk_em_width(a).total_cmp(&cjk_em_width(b)))
        .unwrap_or("");
    let body = rows
        .iter()
        .enumerate()
        .skip(header_rows.max(1))
        .filter(|(row_index, _)| single_column(*row_index))
        .filter_map(|(_, row)| row.get(column_index))
        .filter(|cell| !cell.trim().is_empty())
        .collect::<Vec<_>>();

    let merged = merged_requirement(rows, spans, column_index);
    if !body.is_empty()
        && body
            .iter()
            .all(|cell| is_short_digits(&plain_cell_text(cell)))
    {
        return merged.max(NARROW_NUMERIC_WIDTH_EM);
    }

    let typical_width = percentile_75(body.iter().map(|cell| cjk_em_width(cell)).collect());
    let prose = body.iter().any(|cell| has_sentence_punctuation(cell))
        || typical_width > LONG_TEXT_THRESHOLD / CJK_WIDTH_FACTOR;
    let target_lines = if prose {
        3.0
    } else if typical_width > SHORT_TEXT_THRESHOLD / CJK_WIDTH_FACTOR {
        2.0
    } else {
        1.0
    };
    let body_width = (typical_width / target_lines).min(MAX_PROSE_COLUMN_EM);
    let header_width = cjk_em_width(header);
    let header_minimum = if header_width > 4.0 {
        header_width / 2.0
    } else {
        header_width
    };
    let unbreakable_width = std::iter::once(header)
        .chain(body.iter().map(|cell| cell.as_str()))
        .map(max_unbreakable_width_em)
        .fold(0.0, f64::max);

    MIN_READABLE_COLUMN_EM
        .max(header_minimum)
        .max(body_width)
        .max(unbreakable_width)
        .max(merged)
}

/// 横向合并格需要的总宽度按跨度摊到它跨过的**每一列**上，锚点列与覆盖列同价。
/// 只记在锚点列上的话，一个跨六列的合并表头只会撑宽最左那一列，其余五列还是
/// 按 2em 的保底算，`requires_landscape` 便会把这张表当成比实际紧凑得多。
///
/// 摊分前先扣掉 `shared_padding_em`：合并格只有一份左右留白，按列平摊会让每一列
/// 都替它多算一份，跨度越大高估越狠。
fn merged_requirement(rows: &[Vec<String>], spans: &[TableSpan], column_index: usize) -> f64 {
    let mut requirement: f64 = 0.0;
    for span in spans {
        let covered = span.column..span.column + span.column_span;
        if span.column_span <= 1 || !covered.contains(&column_index) {
            continue;
        }
        let value = rows
            .get(span.row)
            .and_then(|row| row.get(span.column))
            .map_or("", String::as_str);
        if value.trim().is_empty() {
            continue;
        }
        let per_column = (merged_cell_required_width(value, span.column_span)
            - shared_padding_em(span.column_span))
        .max(0.0)
            / span.column_span as f64;
        requirement = requirement.max(per_column);
    }
    requirement
}

pub(crate) fn numeric_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"^-?\d+\.?\d*$",
            r"^-?\d+\.?\d*%$",
            r"^-?\d+\.?\d*[万亿千百]+$",
            r"^\d+[/-]\d+[/-]?\d*$",
            r"^\d+:\d+:?\d*$",
            r"^[\d,]+.?\d*$",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("valid numeric table pattern"))
        .collect()
    })
}

fn is_numeric(value: &str) -> bool {
    let cleaned = value.replace(|ch: char| ch.is_whitespace(), "");
    !cleaned.is_empty()
        && numeric_patterns()
            .iter()
            .any(|regex| regex.is_match(&cleaned))
}

fn is_short_digits(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.chars().count() <= NARROW_NUMERIC_MAX_DIGITS
        && value.chars().all(|ch| ch.is_ascii_digit())
}

fn has_sentence_punctuation(value: &str) -> bool {
    let width = display_width(value);
    value
        .chars()
        .any(|ch| ['。', '；', '：', '.', ';'].contains(&ch))
        || (width > SHORT_TEXT_THRESHOLD && value.chars().any(|ch| ['，', '、', ','].contains(&ch)))
}

/// 横向合并格排得下所需的宽度，**单位是 em**。
///
/// 长短的判定沿用 `display_width` 的口径（与 `analyze_table` 里的 `has_long_text`
/// 一致），但返回值一律换算成 em：下限 `MIN_READABLE_COLUMN_EM` 与上限
/// `MAX_PROSE_COLUMN_EM` 都是 em 常量，拿半角单位去跟它们比，跨两列的合并格会在
/// 20 个半角宽（合 11.1em）上封顶——只比单列 prose 的 10em 多一点，补宽等于白做。
/// 调用方按物理字宽比较时自己乘回 `CJK_WIDTH_FACTOR`。
fn merged_cell_required_width(value: &str, column_span: usize) -> f64 {
    // 花脸稿哨兵不占版面，算进宽度会让合并格凭空变宽。
    let plain = plain_cell_text(value);
    let width = display_width(&plain);
    let em = width / CJK_WIDTH_FACTOR;
    let minimum = MIN_READABLE_COLUMN_EM * column_span as f64;
    if has_sentence_punctuation(&plain) || width > LONG_TEXT_THRESHOLD {
        (em / 2.0)
            .max(minimum)
            .min(MAX_PROSE_COLUMN_EM * column_span as f64)
    } else {
        em.max(minimum)
    }
}

/// 跨 `column_span` 列的合并格白捡到的横向开销：中间那几道竖线连同两侧留白都归
/// 它用。摊分需求或估算跨列宽度时都要把这块算进去，否则放得下的合并格会被判成
/// 放不下，白白撑宽一张本来就紧的表。
fn shared_padding_em(column_span: usize) -> f64 {
    column_span.saturating_sub(1) as f64 * COLUMN_PADDING_EM
}

/// `aligns` 是 Markdown 分隔行里写明的列对齐。写了冒号的列以它为准，
/// 其余列仍按内容判定——公文表格多数不写冒号，那套启发式还是主力。
///
/// 先沿用普通表格的逐列统计，再把横向合并单元格作为“跨列总宽度约束”补进去。
/// 没有合并单元格时结果与旧算法逐位一致；合并格的需求按跨度换算到物理字宽后
/// 分摊给跨过的非定宽列，而不是只把左侧锚点列撑宽。
///
/// 注意一处刻意的不对称：普通表头再长也不进 `stats`（循环从第 2 行起），但合并
/// 表头会经 `satisfy_merged_spans` 影响列宽。合并表头是横着占版面的，不撑宽就没
/// 地方排；普通表头折行即可。这不是漏网，别顺手“修”掉。
fn analyze_table(
    rows: &[Vec<String>],
    aligns: &[ColumnAlign],
    spans: &[TableSpan],
    header_rows: usize,
) -> Vec<ColumnLayout> {
    let column_count = rows.first().map_or(0, Vec::len);
    if column_count == 0 {
        return Vec::new();
    }

    let mut stats = vec![
        ColumnStats {
            all_short_digits: true,
            ..ColumnStats::default()
        };
        column_count
    ];
    for (row_index, row) in rows.iter().enumerate().skip(header_rows.max(1)) {
        for (index, value) in row.iter().take(column_count).enumerate() {
            // 横向合并格的锚点和覆盖格都不进单列统计，它们的宽度另按跨度整体核算。
            let span = table_span_at(spans, row_index, index);
            if span.is_some_and(|span| !span.is_anchor(row_index, index) || span.column_span > 1) {
                continue;
            }
            if value.trim().is_empty() {
                continue;
            }
            let width = display_width(value);
            let column = &mut stats[index];
            column.total_width += width;
            column.max_width = column.max_width.max(width);
            column.count += 1;
            column.numeric_count += usize::from(is_numeric(value));
            column.has_long_text |= width > LONG_TEXT_THRESHOLD;
            column.has_punctuation |= has_sentence_punctuation(value);
            column.all_short_digits &= is_short_digits(value);
        }
    }

    let weights = stats
        .iter()
        .map(|column| {
            let average = if column.count == 0 {
                0.0
            } else {
                column.total_width / column.count as f64
            };
            column.max_width.max(average * 1.2).max(2.0)
        })
        .collect::<Vec<_>>();
    let total_weight = weights.iter().sum::<f64>();
    // 定宽数字列的"比例"记 0，不参与相对宽度分配。
    let mut ratios = stats
        .iter()
        .enumerate()
        .map(|(index, column)| {
            if column.is_fixed() {
                0.0
            } else {
                (weights[index] / total_weight * column_count as f64)
                    .clamp(MIN_WIDTH_RATIO, MAX_WIDTH_RATIO)
            }
        })
        .collect::<Vec<_>>();
    satisfy_merged_spans(rows, &stats, spans, &mut ratios);

    stats
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let numeric = column.count > 0
                && column.numeric_count as f64 / column.count as f64 >= NUMERIC_RATIO_THRESHOLD;
            let alignment = match aligns.get(index).copied().unwrap_or_default() {
                ColumnAlign::Left => ColumnAlignment::Left,
                ColumnAlign::Center => ColumnAlignment::Center,
                ColumnAlign::Right => ColumnAlignment::Right,
                ColumnAlign::Auto if numeric => ColumnAlignment::Center,
                ColumnAlign::Auto if column.has_punctuation || column.has_long_text => {
                    ColumnAlignment::Left
                }
                ColumnAlign::Auto => ColumnAlignment::Center,
            };
            let width = if column.is_fixed() {
                ColumnWidth::FixedEm(NARROW_NUMERIC_WIDTH_EM)
            } else {
                ColumnWidth::Relative((ratios[index] * 10.0 + 0.5).floor() / 10.0)
            };
            ColumnLayout { alignment, width }
        })
        .collect()
}

/// 横向合并单元格的内容必须放得进它跨过的各列之和。这里把逐列比例换算成估算
/// 物理字宽，反复把缺口分摊给跨过的非定宽列，直到所有合并格都放得下。
/// 没有合并格时循环体一次都不会进入，旧算法结果不变。
fn satisfy_merged_spans(
    rows: &[Vec<String>],
    stats: &[ColumnStats],
    spans: &[TableSpan],
    ratios: &mut [f64],
) {
    let column_count = ratios.len();
    if column_count == 0 {
        return;
    }
    let mut merges = spans
        .iter()
        .copied()
        .filter(|span| span.column_span > 1)
        .collect::<Vec<_>>();
    // 跨得多的先定：大合并格先占住它需要的宽度，小合并格再按剩余空间补缺口。
    merges.sort_by_key(|span| (std::cmp::Reverse(span.column_span), span.row, span.column));
    if merges.is_empty() {
        return;
    }

    // 版心与定宽列都不随补宽变化，整轮迭代里是常量；比例总和会变，每处理一个
    // 合并格都要重新算，否则同一个表达式里 deficit 用旧值、current 用新值。
    let available = available_content_units(stats);
    // 每加宽一次都会抬高整表比例总和，合并格实际分到的份额略小于按比例算出的值，
    // 因此多迭代几轮收敛。
    for _ in 0..8 {
        let mut changed = false;
        for span in &merges {
            let end = (span.column + span.column_span).min(column_count);
            if span.column >= end {
                continue;
            }
            let value = rows
                .get(span.row)
                .and_then(|row| row.get(span.column))
                .map_or("", String::as_str);
            if value.trim().is_empty() {
                continue;
            }
            let relative_total = relative_ratio_total(stats, ratios);
            // merged_cell_required_width 给的是 em，这里要跟物理字宽比。
            let required = merged_cell_required_width(value, end - span.column) * CJK_WIDTH_FACTOR;
            let current =
                estimated_span_width(stats, ratios, available, relative_total, span.column..end);
            if required <= current + f64::EPSILON {
                continue;
            }
            let flexible = (span.column..end)
                .filter(|index| !stats[*index].is_fixed())
                .collect::<Vec<_>>();
            let span_relative = flexible.iter().map(|index| ratios[*index]).sum::<f64>();
            // 合并格已经占满所有可分配的相对宽度时，再摊也放不下，只能作罢。
            if flexible.is_empty()
                || relative_total <= f64::EPSILON
                || relative_total - span_relative <= f64::EPSILON
            {
                continue;
            }
            // 每 1 单位比例约合 available / relative_total 个字宽，缺多少补多少比例。
            let deficit = (required - current) * relative_total / available;
            for index in flexible {
                let share = if span_relative > 0.0 {
                    ratios[index] / span_relative
                } else {
                    1.0 / (end - span.column) as f64
                };
                ratios[index] += deficit * share;
            }
            changed = true;
        }
        if !changed {
            break;
        }
    }
}

/// 定宽数字列合起来占去的绝对版面，单位与 `display_width` 一致。
fn fixed_width_units(stats: &[ColumnStats]) -> f64 {
    stats.iter().filter(|column| column.is_fixed()).count() as f64
        * NARROW_NUMERIC_WIDTH_EM
        * CJK_WIDTH_FACTOR
}

/// 分给相对宽度列的那部分版心：扣掉单元格内边距与定宽数字列，单位同 `display_width`。
fn available_content_units(stats: &[ColumnStats]) -> f64 {
    let text_width = (PORTRAIT_TABLE_WIDTH_EM - stats.len() as f64 * COLUMN_PADDING_EM).max(0.0)
        * CJK_WIDTH_FACTOR;
    (text_width - fixed_width_units(stats)).max(1.0)
}

/// 参与相对宽度分配的各列比例之和；定宽数字列不在其中。
fn relative_ratio_total(stats: &[ColumnStats], ratios: &[f64]) -> f64 {
    ratios
        .iter()
        .enumerate()
        .filter(|(index, _)| !stats[*index].is_fixed())
        .map(|(_, ratio)| *ratio)
        .sum()
}

/// 估算一个合并格跨过这几列后能用多宽：定宽列按绝对宽度，其余按比例分摊可用
/// 版面，再加上被它吞掉的那几份列内边距（见 `shared_padding_em`）。
fn estimated_span_width(
    stats: &[ColumnStats],
    ratios: &[f64],
    available: f64,
    relative_total: f64,
    columns: Range<usize>,
) -> f64 {
    let column_span = columns.len();
    let content = columns
        .map(|index| {
            if stats[index].is_fixed() {
                NARROW_NUMERIC_WIDTH_EM * CJK_WIDTH_FACTOR
            } else if relative_total > 0.0 {
                available * ratios[index] / relative_total
            } else {
                0.0
            }
        })
        .sum::<f64>();
    content + shared_padding_em(column_span) * CJK_WIDTH_FACTOR
}

pub(super) fn to_docx_grid(
    rows: &[Vec<String>],
    aligns: &[ColumnAlign],
    spans: &[TableSpan],
    header_rows: usize,
    total_width_twips: usize,
    em_width_twips: usize,
) -> (Vec<usize>, Vec<ColumnAlignment>) {
    let columns = analyze_table(rows, aligns, spans, header_rows);
    let fixed = columns
        .iter()
        .map(|column| match column.width {
            ColumnWidth::FixedEm(em) => (em * em_width_twips as f64).round() as usize,
            ColumnWidth::Relative(_) => 0,
        })
        .collect::<Vec<_>>();
    let fixed_total = fixed.iter().sum::<usize>();
    let relative_total = columns
        .iter()
        .filter_map(|column| match column.width {
            ColumnWidth::Relative(ratio) => Some(ratio),
            ColumnWidth::FixedEm(_) => None,
        })
        .sum::<f64>();
    let last_relative = columns
        .iter()
        .rposition(|column| matches!(column.width, ColumnWidth::Relative(_)));
    let remaining = total_width_twips.saturating_sub(fixed_total);
    let mut allocated = 0usize;
    let grid = columns
        .iter()
        .enumerate()
        .map(|(index, column)| match column.width {
            ColumnWidth::FixedEm(_) => fixed[index],
            ColumnWidth::Relative(_) if Some(index) == last_relative => remaining - allocated,
            ColumnWidth::Relative(ratio) => {
                let width = (remaining as f64 * ratio / relative_total).round() as usize;
                allocated += width;
                width
            }
        })
        .collect();
    let alignments = columns.iter().map(|column| column.alignment).collect();
    (grid, alignments)
}

/// 序号表的分组行：首格写标题、整行合并的那一行（`（一）大标题`），按公文习惯
/// 靠左排**楷体**。判定与 [`resolve_cell_alignment`] 里那条靠左规则同一口径：
/// 必须是序号表、首列、且跨度铺满整行。普通表格的整行合并格（`合计` 之类）
/// 一律不算，不受影响。
pub(crate) fn is_group_cell(
    numbered: bool,
    spans: &[TableSpan],
    header_rows: usize,
    columns: usize,
    row: usize,
    column: usize,
) -> bool {
    numbered
        && row >= header_rows.max(1)
        && column == 0
        && table_span_at(spans, row, column)
            .is_some_and(|span| span.column_span >= columns && span.column_span > 1)
}

/// 返回单元格最终的水平对齐。普通/纵向合并单元格沿用所在列；横向合并跨过的
/// 各列对齐一致时继承该值，否则按合并单元格自身内容判定。
///
/// `numbered` 是序号表：它的分组行（整行跨度）按公文习惯靠左，其余表格的
/// 整行合并格不受影响，仍按下面的规则判定。
pub(crate) fn resolve_cell_alignment(
    rows: &[Vec<String>],
    spans: &[TableSpan],
    header_rows: usize,
    column_alignments: &[ColumnAlignment],
    numbered: bool,
    row: usize,
    column: usize,
) -> ColumnAlignment {
    // 表头（多行表头的每一行）一律居中。
    if row < header_rows.max(1) {
        return ColumnAlignment::Center;
    }
    let fallback = column_alignments
        .get(column)
        .copied()
        .unwrap_or(ColumnAlignment::Left);
    let Some(span) = table_span_at(spans, row, column) else {
        return fallback;
    };
    if span.column_span <= 1 {
        return fallback;
    }
    if is_group_cell(
        numbered,
        spans,
        header_rows,
        column_alignments.len(),
        row,
        column,
    ) {
        return ColumnAlignment::Left;
    }
    let end = (span.column + span.column_span).min(column_alignments.len());
    let covered = &column_alignments[span.column.min(end)..end];
    if covered.is_empty() {
        return fallback;
    }
    if covered.iter().all(|alignment| *alignment == covered[0]) {
        return covered[0];
    }
    // 花脸稿哨兵不占版面，判断内容性质前先滤掉。
    let plain = plain_cell_text(
        rows.get(span.row)
            .and_then(|row| row.get(span.column))
            .map_or("", String::as_str),
    );
    if is_numeric(&plain)
        || (!has_sentence_punctuation(&plain) && display_width(&plain) <= LONG_TEXT_THRESHOLD)
    {
        ColumnAlignment::Center
    } else {
        ColumnAlignment::Left
    }
}

/// 表格可用的版心宽度（twip）：竖页 156mm，横页 225mm。
pub(crate) fn content_width_twips(landscape: bool) -> usize {
    if landscape {
        super::docx::LANDSCAPE_CONTENT_WIDTH_TWIPS
    } else {
        super::docx::TABLE_CONTENT_WIDTH_TWIPS
    }
}

/// 公文 PDF 的实际列宽（磅，含左右留白），对应 gongwen.typ 的 table-widths。
/// 定宽列的 em 是内容宽，不能像 Word 网格那样把它当成整格宽。
pub(crate) fn typst_column_widths(
    rows: &[Vec<String>],
    aligns: &[ColumnAlign],
    spans: &[TableSpan],
    header_rows: usize,
    total_pt: f32,
) -> Vec<f32> {
    let columns = analyze_table(rows, aligns, spans, header_rows);
    let padding = 2.0 * 6.0 * 72.0 / 72.27;
    // 与模板数据相同：定宽 em 取整，相对权重保留一位小数。
    let widths = columns
        .iter()
        .map(|column| match column.width {
            ColumnWidth::FixedEm(em) => (em.round() as f32 * 14.0, 0.0),
            ColumnWidth::Relative(ratio) => (0.0, (ratio * 10.0).round() as f32 / 10.0),
        })
        .collect::<Vec<_>>();
    let fixed = widths.iter().map(|(fixed, _)| fixed).sum::<f32>();
    let ratio = widths.iter().map(|(_, ratio)| ratio).sum::<f32>();
    let available = total_pt - columns.len() as f32 * padding - fixed;
    widths
        .iter()
        .map(|(fixed, weight)| {
            padding
                + if *weight > 0.0 {
                    available * weight / ratio
                } else {
                    *fixed
                }
        })
        .collect()
}

/// Typst 模板的表格数据：智能列宽、单元格对齐、姓名列、居中格压缩 / 换行都在
/// 这里定好，模板只负责排。
/// 列宽保留 tabularray 的语义（`X` 比例按内容宽分、`Q` 定宽），由模板换算。
pub(super) fn to_typst_table(
    rows: &[Vec<String>],
    aligns: &[ColumnAlign],
    spans: &[TableSpan],
    header_rows: usize,
    numbered: bool,
    id: String,
) -> Option<crate::export::typst::data::Table> {
    use crate::export::typst::data::{Table, TableCell, TableColumn};
    use crate::export::typst::runs::{cell_runs, plain_runs};

    let header_rows = header_rows.clamp(1, rows.len().max(1));
    let columns = analyze_table(rows, aligns, spans, header_rows);
    if rows.is_empty() || columns.is_empty() {
        return None;
    }
    let align_name = |alignment: ColumnAlignment| match alignment {
        ColumnAlignment::Left => "l",
        ColumnAlignment::Center => "c",
        ColumnAlignment::Right => "r",
    };
    let cols = columns
        .iter()
        .map(|column| {
            let (kind, v) = match column.width {
                // TeX 写的是 `wd={em:.0}em`，取整与之一致。
                ColumnWidth::FixedEm(em) => ("em", em.round()),
                ColumnWidth::Relative(ratio) => ("fr", (ratio * 10.0).round() / 10.0),
            };
            TableColumn {
                kind,
                v,
                align: align_name(column.alignment),
            }
        })
        .collect::<Vec<_>>();
    let column_alignments = columns
        .iter()
        .map(|column| column.alignment)
        .collect::<Vec<_>>();
    let name_column = name_column(rows, header_rows);
    // 居中格的压缩 / 换行一律按竖页网格判定，横页（横向附件、整份横排）也一样：模板
    // 按 tabularray 的规则分列宽，与 Word 网格在横页宽度下分得不一样，按横页网格判定
    // 会把实际放不下的格判成单行。竖页网格偏保守，横页上至多多换一行。
    let (grid, _) = to_docx_grid(
        rows,
        aligns,
        spans,
        header_rows,
        super::docx::TABLE_CONTENT_WIDTH_TWIPS,
        super::docx::TABLE_SIZE * 10,
    );

    let mut out_rows = Vec::with_capacity(rows.len());
    for (row_index, row) in rows.iter().enumerate() {
        let mut cells = Vec::new();
        for (column_index, cell) in row.iter().enumerate() {
            let span = table_span_at(spans, row_index, column_index);
            if span.is_some_and(|span| !span.is_anchor(row_index, column_index)) {
                continue;
            }
            let cleaned = plain_cell_text(cell);
            // 写了 `<br>` 的姓名格按手写的行排，不再按单个姓名撑宽。
            let header = row_index < header_rows;
            let is_name = name_column == Some(column_index) && !header && !has_cell_break(cell);
            let group = is_group_cell(
                numbered,
                spans,
                header_rows,
                column_alignments.len(),
                row_index,
                column_index,
            );
            let runs = if header {
                plain_runs(&cleaned)
            } else {
                cell_runs(cell)
            };
            let alignment = resolve_cell_alignment(
                rows,
                spans,
                header_rows,
                &column_alignments,
                numbered,
                row_index,
                column_index,
            );
            let column_span = span.map_or(1, |span| span.column_span);
            let width = grid
                .iter()
                .skip(column_index)
                .take(column_span)
                .sum::<usize>();
            let mut lines = None;
            let mut scale = 1.0;
            match cell_plan(cell, alignment, is_name, width) {
                CellPlan::Plain => {}
                CellPlan::Compressed(percent) => scale = percent as f64 / 100.0,
                CellPlan::Lines(pieces) => {
                    lines = Some(
                        pieces
                            .iter()
                            .map(|piece| {
                                if header {
                                    plain_runs(&plain_cell_text(piece))
                                } else {
                                    cell_runs(piece)
                                }
                            })
                            .collect(),
                    );
                }
                CellPlan::PlainLines(pieces) => {
                    lines = Some(
                        pieces
                            .iter()
                            .map(|piece| crate::export::typst::runs::plain_marked_runs(piece))
                            .collect(),
                    );
                }
            }
            cells.push(TableCell {
                runs,
                align: align_name(alignment),
                colspan: column_span,
                rowspan: span.map_or(1, |span| span.row_span),
                lines,
                scale,
                name: (is_name && is_plain_name_cell(cell)).then_some(cleaned),
                kai: group,
            });
        }
        out_rows.push(cells);
    }
    Some(Table {
        id,
        caption: None,
        cols,
        header_rows,
        rows: out_rows,
    })
}

/// 规格 §6：表头含“姓名/联系人”的列，非表头单元格按版记的方式处理姓名宽度。
/// 多行表头逐行找。
pub(crate) fn name_column(rows: &[Vec<String>], header_rows: usize) -> Option<usize> {
    rows.iter().take(header_rows.max(1)).find_map(|header| {
        header
            .iter()
            .position(|cell| cell.contains("姓名") || cell.contains("联系人"))
    })
}

/// 一个单元格怎么排。预览、PDF（Typst）、Word 三端都调 [`cell_plan`]，
/// 分几行、断在哪、压不压由这一处定，三端只管照着画。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CellPlan {
    /// 原样排，放不下由排版自然折行。
    Plain,
    /// 横向压缩到百分之几，保持一行。
    Compressed(usize),
    /// 按手写 `<br>` 分成这几行；各行仍带行内标记与花脸稿哨兵，各自成对。
    Lines(Vec<String>),
    /// 居中格自动均衡换行切出的行：已是剥掉行内标记的纯文本（只带花脸稿哨兵），
    /// 字面星号不再按 Markdown 解析。各行拼接（不计哨兵）等于整格纯文本。
    PlainLines(Vec<String>),
}

/// 单元格排布：写了 `<br>` 的格按手写的行分，任何对齐都一样，不再压缩或自动断行；
/// 否则居中格按 [`centered_cell_plan`] 压缩或均衡换行，其余原样。
/// `is_name` 是姓名列的正文格（有手动换行时调用方不再按姓名排）。
pub(crate) fn cell_plan(
    cell: &str,
    alignment: ColumnAlignment,
    is_name: bool,
    width_twips: usize,
) -> CellPlan {
    if has_cell_break(cell) {
        return CellPlan::Lines(split_cell_lines(cell));
    }
    if alignment != ColumnAlignment::Center {
        return CellPlan::Plain;
    }
    match centered_cell_plan(cell, is_name, width_twips) {
        None | Some((super::title::TitlePlan::SingleLine, _)) => CellPlan::Plain,
        Some((super::title::TitlePlan::Compressed, percent)) => CellPlan::Compressed(percent),
        Some((super::title::TitlePlan::Wrapped(parts), _)) => {
            // parts 在剥掉标记的纯文本上算得，这里也用「可见字 + 哨兵」切，
            // 免得把星号、反斜杠算进字符数导致错位与半对强调标记。
            CellPlan::PlainLines(crate::export::redline_slice_lines(
                &plain_keep_marks(cell),
                &parts,
            ))
        }
    }
}

/// 按 `<br>` 拆行。花脸稿里一处标注可能跨过换行，拆开后每行各自补齐哨兵。
fn split_cell_lines(cell: &str) -> Vec<String> {
    let mut lines = cell_lines(cell)
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    crate::export::balance_line_marks(&mut lines);
    lines
}

/// 居中格的排布，与主标题同一套：多出 1–2 字横向压缩，再多按分词均衡换行。
/// 姓名格、含行内加粗/强调样式的格（含双下划线、单星号/下划线强调）、字面双星号格、空格不处理
/// （`None`），保持与公文「含行内加粗不自动均衡折行」一致。`width_twips` 是这一格
/// （含横向合并的各列）在智能列宽里的宽度。PDF 与预览共用这条判定。
pub(crate) fn centered_cell_plan(
    cell: &str,
    is_name: bool,
    width_twips: usize,
) -> Option<(super::title::TitlePlan, usize)> {
    let plain = plain_cell_text(cell);
    let has_styled_segment = inline_segments(cell)
        .iter()
        .any(|segment| segment.bold || segment.kai);
    if is_name || has_styled_segment || cell.contains("**") || plain.is_empty() {
        return None;
    }
    Some(super::title::cell_plan(
        &plain,
        width_twips,
        super::docx::TABLE_SIZE * 10,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_cell_breaks_drive_lines_and_widest_line_widths() {
        let rows = vec![
            vec!["单位".to_string(), "联系方式".to_string()],
            vec!["办公室".to_string(), "张某<br>电话：12345678".to_string()],
        ];
        // 任何对齐都按手写的行分，不再压缩或自动断行。
        for alignment in [
            ColumnAlignment::Left,
            ColumnAlignment::Center,
            ColumnAlignment::Right,
        ] {
            assert_eq!(
                cell_plan(&rows[1][1], alignment, false, 100),
                CellPlan::Lines(vec!["张某".into(), "电话：12345678".into()])
            );
        }
        // 列宽按最宽的一行算，`<br>` 本身不算宽度。
        assert_eq!(display_width(&rows[1][1]), display_width("电话：12345678"));
        assert_eq!(plain_cell_text(&rows[1][1]), "张某\n电话：12345678");

        let table = to_typst_table(&rows, &[], &[], 1, false, "t".into()).expect("应排成表格");
        let json = serde_json::to_value(&table.rows).unwrap();
        let lines = json[1][1]["lines"]
            .as_array()
            .expect("有手写换行的格要带 lines");
        assert_eq!(lines.len(), 2);
        assert!(json[1][0].get("lines").is_none());
    }

    /// 多行表头：模板数据带上表头行数，各条表头行都居中、不认姓名列压缩。
    #[test]
    fn typst_table_carries_header_rows() {
        let rows = vec![
            vec!["姓名".to_string(), "联系方式".into(), String::new()],
            vec![String::new(), "电话".into(), "手机".into()],
            vec!["张三".into(), "1".into(), "2".into()],
        ];
        let spans = [
            TableSpan {
                row: 0,
                column: 0,
                row_span: 2,
                column_span: 1,
            },
            TableSpan {
                row: 0,
                column: 1,
                row_span: 1,
                column_span: 2,
            },
        ];
        let table = to_typst_table(&rows, &[], &spans, 2, false, "t".into()).expect("应排成表格");
        let json = serde_json::to_value(&table).unwrap();
        assert_eq!(json["header-rows"], 2);
        // 第二条表头行只排两格（首列被上方竖跨的格子盖住）。
        let second = json["rows"][1].as_array().unwrap();
        assert_eq!(second.len(), 2);
        assert!(second.iter().all(|cell| cell["align"] == "c"));
        assert!(second.iter().all(|cell| cell.get("name").is_none()));
        assert_eq!(json["rows"][0][0]["rowspan"], 2);
        assert!(json["rows"][2][0].get("name").is_some(), "正文姓名格照常");
    }

    #[test]
    fn redline_marks_across_a_cell_break_are_closed_on_each_line() {
        let cell = format!("甲{}", crate::export::mark_added("乙<br>丙"));
        let CellPlan::Lines(lines) = cell_plan(&cell, ColumnAlignment::Left, false, 9000) else {
            panic!("应按 <br> 分行");
        };
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], format!("甲{}", crate::export::mark_added("乙")));
        assert_eq!(lines[1], crate::export::mark_added("丙"));
    }

    fn rows() -> Vec<Vec<String>> {
        vec![
            vec!["序号".into(), "名称".into(), "详细说明".into()],
            vec!["1".into(), "短项".into(), "这是一段很长的说明文字。".into()],
            vec!["2".into(), "另一项".into(), "另一段较长的说明文字。".into()],
        ]
    }

    fn typst(
        rows: &[Vec<String>],
        aligns: &[ColumnAlign],
        spans: &[TableSpan],
        numbered: bool,
    ) -> crate::export::typst::data::Table {
        to_typst_table(rows, aligns, spans, 1, numbered, "t".into()).expect("应排成表格")
    }

    fn cell_json(table: &crate::export::typst::data::Table) -> String {
        serde_json::to_string(&table.rows).unwrap()
    }

    #[test]
    fn narrow_numeric_column_is_fixed_and_docx_fills_width() {
        let (grid, _) = to_docx_grid(&rows(), &[], &[], 1, 8_844, 280);
        assert_eq!(grid[0], 560);
        assert_eq!(grid.iter().sum::<usize>(), 8_844);
        assert!(grid[2] > grid[1]);
    }

    /// 分隔行里写了冒号的列以冒号为准，其余列仍按内容判定。
    #[test]
    fn explicit_alignment_overrides_the_heuristic() {
        // 不写冒号时首列是数字列，智能列宽判它居中。
        let (_, alignments) = to_docx_grid(&rows(), &[], &[], 1, 8_844, 280);
        assert_eq!(alignments[0], ColumnAlignment::Center);
        assert_eq!(alignments[2], ColumnAlignment::Left, "长说明列左对齐");

        let aligns = [ColumnAlign::Left, ColumnAlign::Auto, ColumnAlign::Right];
        let (_, alignments) = to_docx_grid(&rows(), &aligns, &[], 1, 8_844, 280);
        assert_eq!(alignments[0], ColumnAlignment::Left);
        assert_eq!(alignments[2], ColumnAlignment::Right);
        // 没写冒号的第二列不受影响，仍按内容判定。
        assert_eq!(alignments[1], ColumnAlignment::Center);

        // 排版数据的列对齐跟着换成 l / r。
        let table = typst(&rows(), &aligns, &[], false);
        assert_eq!(table.cols[0].align, "l", "首列应左对齐");
        assert_eq!(table.cols[2].align, "r", "末列应右对齐");
    }

    #[test]
    fn typst_table_uses_smart_columns() {
        let table = typst(&rows(), &[], &[], false);
        assert_eq!(
            (table.cols[0].kind, table.cols[0].v),
            ("em", 2.0),
            "窄序号列定宽 2 字"
        );
        assert!(
            table.cols.iter().any(|c| c.kind == "fr"),
            "其余列按比例分宽"
        );
    }

    #[test]
    fn typst_table_carries_horizontal_and_vertical_spans() {
        let table = vec![
            vec!["类别".into(), "项目".into(), "说明".into()],
            vec!["横向".into(), String::new(), "备注".into()],
            vec!["纵向".into(), "事项一".into(), "甲".into()],
            vec![String::new(), "事项二".into(), "乙".into()],
        ];
        let spans = [
            TableSpan {
                row: 1,
                column: 0,
                row_span: 1,
                column_span: 2,
            },
            TableSpan {
                row: 2,
                column: 0,
                row_span: 2,
                column_span: 1,
            },
        ];
        let table = typst(&table, &[], &spans, false);
        assert_eq!(table.rows[1].len(), 2, "被覆盖格不出现");
        assert_eq!(table.rows[1][0].colspan, 2);
        assert_eq!(table.rows[2][0].rowspan, 2);
        assert_eq!(table.rows[3].len(), 2, "纵向合并的续行少一格");
    }

    /// 序号表的分组行整格换楷体（`kai`），字号不变；普通表格里同样是整行合并的
    /// 「合计」行保持原来的字面——这条规则只认序号表的分组行。
    #[test]
    fn numbered_group_row_is_kai_but_a_plain_full_row_cell_is_not() {
        let table = vec![
            vec!["序号".into(), "标题".into(), "内容".into()],
            vec!["（一）大标题".into(), String::new(), String::new()],
            vec![String::new(), "标题甲".into(), "内容甲".into()],
        ];
        let spans = [TableSpan {
            row: 1,
            column: 0,
            row_span: 1,
            column_span: 3,
        }];
        let numbered = typst(&table, &[], &spans, true);
        assert!(numbered.rows[1][0].kai, "分组行应当排楷体");
        assert!(!numbered.rows[2][0].kai, "数据行不动");
        assert!(!numbered.rows[0][0].kai, "表头不动");

        let plain = typst(&table, &[], &spans, false);
        assert!(
            !plain.rows[1][0].kai,
            "普通表格的整行合并格不该被当成分组行"
        );
        // 序列化的排版数据里只有分组行带这个标记。
        let json = cell_json(&numbered);
        assert_eq!(json.matches(r#""kai":true"#).count(), 1, "{json}");
    }

    #[test]
    fn group_cell_needs_the_numbered_marker_the_first_column_and_a_full_row_span() {
        let spans = [
            TableSpan {
                row: 1,
                column: 0,
                row_span: 1,
                column_span: 3,
            },
            TableSpan {
                row: 2,
                column: 1,
                row_span: 1,
                column_span: 2,
            },
        ];
        assert!(is_group_cell(true, &spans, 1, 3, 1, 0));
        assert!(!is_group_cell(false, &spans, 1, 3, 1, 0), "普通表格不算");
        assert!(!is_group_cell(true, &spans, 1, 3, 2, 1), "没铺满整行不算");
        assert!(!is_group_cell(true, &spans, 1, 4, 1, 0), "表头行不算");
    }

    #[test]
    fn landscape_decision_combines_column_count_and_content_width() {
        let compact = vec![
            vec![
                "序号".into(),
                "甲".into(),
                "乙".into(),
                "丙".into(),
                "丁".into(),
                "戊".into(),
                "己".into(),
                "庚".into(),
            ],
            vec![
                "1".into(),
                "是".into(),
                "否".into(),
                "是".into(),
                "否".into(),
                "是".into(),
                "否".into(),
                "是".into(),
            ],
        ];
        assert!(!requires_landscape(&compact, &[], 1));

        let crowded = vec![
            vec![
                "序号".into(),
                "事项类别".into(),
                "事项名称".into(),
                "存在问题".into(),
                "整改措施".into(),
                "责任部门".into(),
                "完成时限".into(),
                "当前状态".into(),
            ],
            vec![
                "1".into(),
                "线上办理".into(),
                "行政备案事项".into(),
                "移动端部分页面显示不完整，申请人无法正常上传附件。".into(),
                "优化移动端页面适配，增加格式和大小提示并开展测试。".into(),
                "技术保障部门".into(),
                "2026年8月12日".into(),
                "已完成".into(),
            ],
        ];
        assert!(requires_landscape(&crowded, &[], 1));
    }

    #[test]
    fn many_rows_alone_do_not_trigger_landscape() {
        let mut table = vec![vec!["序号".into(), "名称".into()]];
        for index in 1..=100 {
            table.push(vec![index.to_string(), "短项".into()]);
        }
        assert!(!requires_landscape(&table, &[], 1));
    }

    #[test]
    fn table_cells_preserve_markdown_bold_and_normalize_quotes() {
        let table = vec![
            vec!["项目".into(), "说明".into()],
            vec!["甲".into(), "\"**重点**\"内容".into()],
        ];
        let json = cell_json(&typst(&table, &[], &[], false));
        assert!(json.contains(r#""t":"重点","b":true"#), "{json}");
        assert!(json.contains("“") && json.contains("”"), "{json}");
        assert!(!json.contains("**"), "{json}");
    }

    #[test]
    fn name_column_formats_two_and_four_character_names() {
        let table = vec![
            vec!["序号".into(), "姓名".into()],
            vec!["1".into(), "张三".into()],
            vec!["2".into(), "王小明".into()],
            vec!["3".into(), "欧阳翠花".into()],
        ];
        // 姓名格交给模板：2 字中间加 1em、4 字压到 3 字宽、3 字原样。
        let json = cell_json(&typst(&table, &[], &[], false));
        for name in ["张三", "王小明", "欧阳翠花"] {
            assert!(json.contains(&format!(r#""name":"{name}""#)), "{json}");
        }
    }

    /// 合并格跨过的列本来就放得下内容时，不得把锚点列撑宽、把别的列挤窄。
    /// 旧算法直接拿合并格的字符数与列权重相加，会把首列撑到末列的两倍。
    #[test]
    fn merged_cell_does_not_widen_columns_that_already_fit() {
        let table = vec![
            vec!["甲".into(), "乙".into(), "丙".into(), "丁".into()],
            vec!["一".into(), "二".into(), "三".into(), "四".into()],
            vec![
                "横跨两列的一段较长说明文字。".into(),
                String::new(),
                "末".into(),
                "尾".into(),
            ],
        ];
        let spans = [TableSpan {
            row: 2,
            column: 0,
            row_span: 1,
            column_span: 2,
        }];
        let (grid, _) = to_docx_grid(&table, &[], &spans, 1, 8_844, 280);
        assert!(
            grid[0].abs_diff(grid[3]) < 400,
            "合并格不该把锚点列撑宽：{grid:?}"
        );
    }

    /// 合并格确实放不下时才补宽，而且只补到刚好放得下，不是无上限地撑大。
    #[test]
    fn merged_span_widens_its_columns_only_as_much_as_needed() {
        let table = vec![
            vec![
                "甲".into(),
                "乙".into(),
                "丙".into(),
                "丁".into(),
                "戊".into(),
                "己".into(),
            ],
            vec![
                "一".into(),
                "二".into(),
                "三".into(),
                "四".into(),
                "五".into(),
                "六".into(),
            ],
            vec![
                "这是一段需要跨两列才能排得下的合并说明文字。".into(),
                String::new(),
                "末".into(),
                "尾".into(),
                "甲".into(),
                "乙".into(),
            ],
        ];
        let spans = [TableSpan {
            row: 2,
            column: 0,
            row_span: 1,
            column_span: 2,
        }];
        let (grid, _) = to_docx_grid(&table, &[], &spans, 1, 8_844, 280);
        let merged_width = grid[0] + grid[1];
        // 合并格要放得下约 20 个字宽（约 3100 twips）。
        assert!(merged_width >= 3_000, "合并格没被补宽：{grid:?}");
        // 但也不能为了它把其余列挤到没法看。
        assert!(merged_width < 4_000, "合并格被补得过宽：{grid:?}");
    }

    /// 定宽数字列不参与合并格的补宽，缺口只落到跨过的非定宽列上。
    #[test]
    fn merged_span_pushes_width_into_flexible_columns_not_fixed_numeric_ones() {
        let prose = "这是一段较长的说明文字用于占满后两列的宽度。";
        let table = vec![
            vec!["序号".into(), "项目".into(), "说明".into(), "备注".into()],
            vec!["1".into(), "甲".into(), prose.into(), prose.into()],
            vec!["2".into(), "乙".into(), prose.into(), prose.into()],
            vec![
                "跨列合并的标题需要写得很长很长以便把两列的宽度都撑开一些。".into(),
                String::new(),
                "末".into(),
                "尾".into(),
            ],
        ];
        let spans = [TableSpan {
            row: 3,
            column: 0,
            row_span: 1,
            column_span: 2,
        }];
        let (grid, _) = to_docx_grid(&table, &[], &spans, 1, 8_844, 280);
        assert_eq!(grid[0], 560, "数字列必须保持 2em 定宽：{grid:?}");
        assert!(grid[1] > grid[2], "缺口应落到跨过的非定宽列：{grid:?}");
    }

    /// 合并格的需求以 em 计，上限随跨度放大。拿 `display_width` 的半角宽去跟
    /// `MAX_PROSE_COLUMN_EM` 比的话，跨两列会在 20 个半角宽（合 11.1em）上封顶——
    /// 只比单列 prose 的 10em 多一点，再长的字也换不来更宽的格子。
    #[test]
    fn merged_requirement_is_in_em_and_scales_with_span() {
        let short = merged_cell_required_width(&"说".repeat(20), 2);
        let long = merged_cell_required_width(&"说".repeat(40), 2);
        assert!(long > short, "字更多就要更宽：{short} → {long}");
        assert!(
            (long - MAX_PROSE_COLUMN_EM * 2.0).abs() < 1e-6,
            "跨两列的上限是 20em：{long}"
        );
        let single = merged_cell_required_width(&"说".repeat(40), 1);
        assert!(
            (single - MAX_PROSE_COLUMN_EM).abs() < 1e-6,
            "同样的字放进单列，上限仍是 10em：{single}"
        );
    }

    /// 上一条的版面后果：同一张表里把合并格的字加长，它跨过的两列必须真的变宽。
    #[test]
    fn a_longer_merged_cell_really_gets_a_wider_span() {
        let span_width = |chars: usize| {
            let table = vec![
                vec![
                    "甲".into(),
                    "乙".into(),
                    "丙".into(),
                    "丁".into(),
                    "戊".into(),
                    "己".into(),
                ],
                vec![
                    "一".into(),
                    "二".into(),
                    "三".into(),
                    "四".into(),
                    "五".into(),
                    "六".into(),
                ],
                vec![
                    "说".repeat(chars),
                    String::new(),
                    "末".into(),
                    "尾".into(),
                    "甲".into(),
                    "乙".into(),
                ],
            ];
            let spans = [TableSpan {
                row: 2,
                column: 0,
                row_span: 1,
                column_span: 2,
            }];
            let (grid, _) = to_docx_grid(&table, &[], &spans, 1, 8_844, 280);
            grid[0] + grid[1]
        };
        assert!(
            span_width(40) > span_width(22) + 500,
            "{} → {}",
            span_width(22),
            span_width(40)
        );
    }

    /// 合并表头的需求摊到跨过的每一列上，真放不下时照样判横排。
    /// 只记在锚点列上的话，这张表会被当成比实际紧凑得多，漏掉横排。
    #[test]
    fn a_merged_header_that_cannot_fit_still_forces_landscape() {
        let mut header = vec!["序号".to_string(), "关于".repeat(30)];
        header.resize(8, String::new());
        let table = vec![
            header,
            vec![
                "1".into(),
                "甲".into(),
                "乙".into(),
                "丙".into(),
                "丁".into(),
                "戊".into(),
                "己".into(),
                "庚".into(),
            ],
        ];
        let spans = [TableSpan {
            row: 0,
            column: 1,
            row_span: 1,
            column_span: 7,
        }];
        assert!(requires_landscape(&table, &spans, 1));
    }

    /// 合并表头只算一次：把需求按跨度摊到跨过的列上，紧凑表不会被误判成需要横排。
    #[test]
    fn merged_header_does_not_force_a_compact_table_into_landscape() {
        let table = vec![
            vec![
                "序号".into(),
                "关于重点项目推进情况与存在问题及下一步整改措施的统计表".into(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                "备注".into(),
            ],
            vec![
                "1".into(),
                "甲".into(),
                "乙".into(),
                "丙".into(),
                "丁".into(),
                "戊".into(),
                "己".into(),
                "庚".into(),
            ],
        ];
        let spans = [TableSpan {
            row: 0,
            column: 1,
            row_span: 1,
            column_span: 6,
        }];
        assert!(
            !requires_landscape(&table, &spans, 1),
            "合并表头不该触发横排"
        );
        // 同一张表若按单列硬算，表头会把一列撑到 13em，误判成需要横排。
        let mut narrow = table.clone();
        for cell in &mut narrow[0][2..7] {
            *cell = String::new();
        }
        assert!(requires_landscape(&narrow, &[], 1));
    }

    /// 横向合并格跨过的各列对齐一致时继承该值，不一致时按内容判定。
    #[test]
    fn merged_cell_alignment_follows_covered_columns_or_content() {
        let table = vec![
            vec!["甲".into(), "乙".into(), "丙".into()],
            vec!["合并".into(), String::new(), "丁".into()],
        ];
        let spans = [TableSpan {
            row: 1,
            column: 0,
            row_span: 1,
            column_span: 2,
        }];
        let alignments = [
            ColumnAlignment::Center,
            ColumnAlignment::Center,
            ColumnAlignment::Left,
        ];
        assert_eq!(
            resolve_cell_alignment(&table, &spans, 1, &alignments, false, 1, 0),
            ColumnAlignment::Center
        );

        let alignments = [
            ColumnAlignment::Left,
            ColumnAlignment::Right,
            ColumnAlignment::Left,
        ];
        // 跨过的列对齐不一致，横向合并格按自身内容判定：短文本居中。
        assert_eq!(
            resolve_cell_alignment(&table, &spans, 1, &alignments, false, 1, 0),
            ColumnAlignment::Center
        );
    }

    /// 序号表的分组行（整行合并）靠左；同样的整行合并格出现在普通表格里
    /// 仍按内容判定——「合计」这类行不会被顺手改成左对齐。
    #[test]
    fn numbered_group_row_is_left_aligned_but_plain_tables_are_not() {
        let table = vec![
            vec!["序号".into(), "标题".into(), "内容".into()],
            vec!["（一）大标题".into(), String::new(), String::new()],
            vec!["合计".into(), String::new(), String::new()],
        ];
        let spans = [
            TableSpan {
                row: 1,
                column: 0,
                row_span: 1,
                column_span: 3,
            },
            TableSpan {
                row: 2,
                column: 0,
                row_span: 1,
                column_span: 3,
            },
        ];
        let alignments = [
            ColumnAlignment::Center,
            ColumnAlignment::Left,
            ColumnAlignment::Left,
        ];
        assert_eq!(
            resolve_cell_alignment(&table, &spans, 1, &alignments, true, 1, 0),
            ColumnAlignment::Left
        );
        assert_eq!(
            resolve_cell_alignment(&table, &spans, 1, &alignments, false, 1, 0),
            ColumnAlignment::Center,
            "普通表格的整行合并格仍按内容判定"
        );
        // 非整行跨度的横向合并格不受序号表影响。
        let narrow = [TableSpan {
            row: 1,
            column: 0,
            row_span: 1,
            column_span: 2,
        }];
        assert_eq!(
            resolve_cell_alignment(&table, &narrow, 1, &alignments, true, 1, 0),
            ColumnAlignment::Center
        );
    }

    /// 序号表的分组行（整行合并）靠左；普通表格的整行合并居中。
    #[test]
    fn numbered_group_rows_are_left_aligned_in_the_typst_table() {
        let table = vec![
            vec!["序号".into(), "标题".into(), "内容".into()],
            vec!["（一）大标题".into(), String::new(), String::new()],
            vec!["标题1".into(), "内容1".into(), String::new()],
        ];
        let spans = [TableSpan {
            row: 1,
            column: 0,
            row_span: 1,
            column_span: 3,
        }];
        let numbered = typst(&table, &[], &spans, true);
        assert_eq!(numbered.rows[1].len(), 1);
        assert_eq!(numbered.rows[1][0].colspan, 3);
        assert_eq!(numbered.rows[1][0].align, "l");
        let plain = typst(&table, &[], &spans, false);
        assert_eq!(plain.rows[1][0].align, "c");
    }

    /// 全是定宽数字列的窄表不撑满版心。
    #[test]
    fn narrow_numeric_table_keeps_fixed_width_columns() {
        let table = vec![
            vec!["1".into(), "2".into()],
            vec!["3".into(), "4".into()],
            vec!["合计".into(), String::new()],
        ];
        let spans = [TableSpan {
            row: 2,
            column: 0,
            row_span: 1,
            column_span: 2,
        }];
        let table = typst(&table, &[], &spans, false);
        assert!(table.cols.iter().all(|c| c.kind == "em"), "应当全是定宽列");
    }

    #[test]
    fn centered_cell_compresses_small_overflow_and_wraps_large_at_word_boundaries() {
        let text = "国家发展和改革委员会办公厅综合司";
        let em = super::super::docx::TABLE_SIZE * 10;
        // 只差一个字：横向压缩。
        let (plan, _) = centered_cell_plan(text, false, (text.chars().count() - 1) * em + 400)
            .expect("居中格有排布方案");
        assert!(
            matches!(plan, super::super::title::TitlePlan::Compressed),
            "{plan:?}"
        );
        // 差得多：按词边界换行，词不能被拆开。
        let (plan, _) = centered_cell_plan(text, false, 9 * em).expect("居中格有排布方案");
        let super::super::title::TitlePlan::Wrapped(lines) = plan else {
            panic!("过长的居中格应按词换行：{plan:?}");
        };
        assert!(lines.len() > 1, "{lines:?}");
        assert!(!lines[0].ends_with("委员"), "词不能被拆开：{lines:?}");
        assert_eq!(lines.concat(), text);
    }
}

#[cfg(test)]
mod emphasis_wrap_tests {
    use super::*;
    use crate::export::{plain_text, strip_redline};

    #[test]
    fn plain_keep_marks_is_one_to_one_with_plain_text() {
        let cases: [&str; 4] = [
            r"\*重点\*与*楷体*和**加粗**",
            "*跨\u{E002}哨兵\u{E003}边界*与\\*字面\\*",
            "\u{E002}*关于\u{E002}数字*政府\u{E003}建设\u{E003}的通知",
            r"公式 $x*y$ 与 \_下划线\_ 和 snake_case",
        ];
        for text in cases {
            let kept = plain_keep_marks(text);
            assert_eq!(
                strip_redline(&kept),
                plain_text(text),
                "可见字符必须与 plain_text 完全一致：{text:?} -> {kept:?}"
            );
            assert_eq!(
                kept.chars()
                    .filter(|ch| !crate::export::is_redline_sentinel(*ch))
                    .count(),
                plain_text(text).chars().count()
            );
        }
    }

    #[test]
    fn centered_cell_plan_avoids_all_inline_styles_but_wraps_plain_text() {
        for cell in [
            "*强调甲乙丙丁*的长内容".to_string(),
            "_下划线强调甲乙丙丁_的长内容".to_string(),
            "__双下划线加粗__的长内容".to_string(),
            "**双星号加粗**的长内容".to_string(),
        ] {
            assert!(
                centered_cell_plan(&cell, false, 1_600).is_none(),
                "含行内样式的居中格不参与自动均衡折行：{cell}"
            );
        }
        let plain_long = "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸子丑寅卯";
        assert!(centered_cell_plan(plain_long, false, 1_600).is_some());
        // 纯数字格（非样式片段）照旧可压缩或均衡排布。
        assert!(centered_cell_plan("12345678901234567890", false, 2_000).is_some());
    }

    #[test]
    fn name_column_uses_shortcut_only_when_uniform_plain() {
        let rows = vec![
            vec!["姓名".to_string(), "职务".to_string()],
            vec!["李雷".to_string(), "处长".to_string()],
            vec!["*张明*".to_string(), "科长".to_string()],
            vec!["*张*明".to_string(), "科员".to_string()],
        ];
        let table = to_typst_table(&rows, &[], &[], 1, false, "n".into()).unwrap();
        let json = serde_json::to_value(&table.rows).unwrap();
        assert!(json[1][0]["name"].is_string(), "纯文本姓名格保留 name 捷径");
        assert!(json[2][0].get("name").is_none(), "*张明* 不能走纯文本捷径");
        assert!(json[3][0].get("name").is_none(), "*张*明 不能走纯文本捷径");

        let runs_of = |row: usize| -> Vec<(String, bool)> {
            json[row][0]["runs"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|r| {
                    r.get("t").and_then(|t| t.as_str()).map(|t| {
                        (
                            t.to_string(),
                            r.get("e").and_then(|e| e.as_bool()).unwrap_or(false),
                        )
                    })
                })
                .collect()
        };
        assert_eq!(runs_of(2), vec![("张明".to_string(), true)]);
        assert_eq!(
            runs_of(3),
            vec![("张".to_string(), true), ("明".to_string(), false)]
        );
    }

    #[test]
    fn auto_wrapped_centered_lines_do_not_reparse_literal_stars() {
        let cell = r"第一段说明文字\*甲\*后继续写更多内容\*乙\*再补充一些字";
        let cell_long = format!("{cell}{cell}");
        let CellPlan::PlainLines(lines) =
            cell_plan(&cell_long, ColumnAlignment::Center, false, 1_500)
        else {
            panic!("窄居中纯文本格应自动均衡折成 PlainLines");
        };
        assert!(lines.len() >= 2, "应有多行：{lines:?}");
        assert_eq!(strip_redline(&lines.concat()), plain_text(&cell_long));
        for line in &lines {
            assert!(!line.contains('\u{E000}') || line.contains('\u{E001}'));
        }

        // Typst 模板数据里的 lines 同样不二次解析字面星号（多列窄格强制走折行分支）。
        let long_cell = format!("{cell}{cell}{cell}");
        let rows = vec![
            vec![
                "说明".to_string(),
                "乙".to_string(),
                "丙".to_string(),
                "丁".to_string(),
            ],
            vec![long_cell.clone(), "1".into(), "2".into(), "3".into()],
        ];
        let aligns = [
            ColumnAlign::Center,
            ColumnAlign::Center,
            ColumnAlign::Center,
            ColumnAlign::Center,
        ];
        let table = to_typst_table(&rows, &aligns, &[], 1, false, "t".into()).unwrap();
        let cell_data = table.rows[1][0]
            .lines
            .as_ref()
            .unwrap_or_else(|| panic!("窄多列表长说明格应有折行 lines：{table:?}"));
        let joined: String = cell_data
            .iter()
            .flat_map(|runs| runs.iter().filter_map(|r| r.t.as_deref()))
            .collect();
        assert_eq!(
            joined,
            plain_text(&long_cell),
            "Typst lines 可见文字不得丢字面星号"
        );
    }
}

#[cfg(test)]
mod escaped_star_cell_runs_tests {
    #[test]
    fn escaped_stars_cell_runs_keep_literal_and_emphasis() {
        let runs = crate::export::typst::runs::cell_runs(r"\*强调\*与*楷体*");
        let text: String = runs.iter().filter_map(|r| r.t.as_deref()).collect();
        assert_eq!(text, "*强调*与楷体");
        // "*" 与汉字之间可能有 CJK 间距 run，按含「强调」的片段检查不排楷体。
        let em_runs: Vec<_> = runs
            .iter()
            .filter(|r| r.t.as_deref().is_some_and(|t| t.contains("强调")))
            .collect();
        assert!(
            !em_runs.is_empty() && em_runs.iter().all(|r| !r.e && !r.b),
            "{runs:?}"
        );
        assert!(
            runs.iter()
                .any(|r| r.t.as_deref() == Some("楷体") && r.e && !r.b)
        );
    }
}
