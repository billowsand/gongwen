//! 表格编辑：定位、渲染、行列插入与对齐。
//!
//! 由 src/draft_page.rs 拆分而来：本文件是模块 `draft_page::table`，与其它子模块共享
//! `draft_page` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::accent;
use crate::draft_page::{
    DraftPage, display_width, editor_cursor, is_table_separator_line, is_table_source_line,
    line_at_byte, line_ranges, split_row,
};
use crate::export::{
    ColumnAlign, TableSpan, parse_numbered_table_marker, parse_table_cells, table_span_at,
};
use crate::theme;
use eframe::egui;
use std::ops::Range;
/// 光标所在的那张 GFM 表格：解析出的单元格、列对齐，以及它在源码里的位置。
pub(crate) struct TableEdit {
    /// 表头也在内，但不含分隔行。
    pub(crate) rows: Vec<Vec<String>>,
    /// 表头行数（至少 1）：分隔行之前的各行。
    pub(crate) header_rows: usize,
    pub(crate) aligns: Vec<ColumnAlign>,
    pub(crate) spans: Vec<TableSpan>,
    /// 整张表在源码中的字节范围（表头行首到最后一行数据的行尾）。
    span: Range<usize>,
    /// 光标所在的行在 `rows` 中的下标（落在分隔行上时算表头）与列下标。
    pub(crate) row: usize,
    pub(crate) column: usize,
}

impl TableEdit {
    pub(crate) fn columns(&self) -> usize {
        self.aligns.len()
    }
}

/// 光标落在表格里就把它解析出来；不在表格里、或那几行不是合法的表格
/// （表头各行之后必须紧跟分隔行）时返回 None。
pub(crate) fn table_at(text: &str, cursor: usize) -> Option<TableEdit> {
    let ranges = line_ranges(text);
    let lines = ranges
        .iter()
        .map(|range| &text[range.clone()])
        .collect::<Vec<_>>();
    let at = line_at_byte(&ranges, cursor);
    if !is_table_source_line(lines[at]) {
        return None;
    }
    let mut first = at;
    while first > 0 && is_table_source_line(lines[first - 1]) {
        first -= 1;
    }
    let mut last = at;
    while last + 1 < lines.len() && is_table_source_line(lines[last + 1]) {
        last += 1;
    }
    // 分隔行之前都是表头（多行表头）；首行就是分隔行的不成表。
    let separator = (first + 1..=last).find(|index| is_table_separator_line(lines[*index]))?;
    let header_rows = separator - first;
    let mut aligns = split_row(lines[separator])
        .iter()
        .map(|cell| ColumnAlign::parse(cell))
        .collect::<Vec<_>>();
    let columns = aligns.len().max(split_row(lines[first]).len()).max(1);
    aligns.resize(columns, ColumnAlign::Auto);
    let mut source_rows: Vec<String> = Vec::new();
    // 每个源码行对应 `rows` 里的哪一行；分隔行算在表头最后一行上。
    let mut row_of_line: Vec<usize> = Vec::new();
    for (offset, line) in lines[first..=last].iter().enumerate() {
        if offset == header_rows {
            row_of_line.push(header_rows - 1);
            continue;
        }
        row_of_line.push(source_rows.len());
        source_rows.push((*line).to_string());
    }
    let (rows, spans) = parse_table_cells(&source_rows, columns, header_rows);
    // 列：数一数光标之前有几根竖线。行首那根不算一列的开始。
    let line_start = ranges[at].start;
    let mut cut = cursor.clamp(line_start, ranges[at].end);
    while cut > line_start && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let before = &text[line_start..cut];
    let column = before
        .matches('|')
        .count()
        .saturating_sub(1)
        .min(columns - 1);
    Some(TableEdit {
        rows,
        header_rows,
        aligns,
        spans,
        span: ranges[first].start..ranges[last].end,
        row: row_of_line[at - first],
        column,
    })
}

/// 光标所在实际表格源码单元格范围。分隔行、竖线边界、行首/行尾的装饰竖线、
/// 转义竖线与反引号代码跨度内的竖线都不会被当作单元格边界。
pub(crate) fn source_cell_at(text: &str, cursor: usize) -> Option<Range<usize>> {
    table_at(text, cursor)?;
    let before_line = text.get(..cursor)?.rfind('\n').map_or(0, |index| index + 1);
    let mut fence: Option<(u8, usize)> = None;
    for line in text[..before_line].lines() {
        let trimmed = line.trim_start();
        let marker = trimmed.as_bytes().first().copied();
        if !matches!(marker, Some(b'`' | b'~')) {
            continue;
        }
        let run = trimmed
            .bytes()
            .take_while(|byte| Some(*byte) == marker)
            .count();
        if let Some((active, length)) = fence {
            if marker == Some(active) && run >= length && trimmed[run..].trim().is_empty() {
                fence = None;
            }
        } else if run >= 3 {
            fence = Some((marker?, run));
        }
    }
    if fence.is_some() {
        return None;
    }
    // 源码围栏中的示例表格不是真表格，必须与正式解析器的块类型一致。
    if !crate::export::parse_markdown_located(text)
        .iter()
        .any(|located| {
            matches!(located.block, crate::export::MarkdownBlock::Table { .. })
                && located.range.contains(&cursor)
        })
    {
        return None;
    }
    let ranges = line_ranges(text);
    let line_index = line_at_byte(&ranges, cursor);
    let line_range = ranges.get(line_index)?.clone();
    let line = text.get(line_range.clone())?;
    if is_table_separator_line(line) {
        return None;
    }
    let delimiters = table_pipe_positions(line);
    if delimiters.contains(&cursor.saturating_sub(line_range.start)) {
        return None;
    }
    if delimiters.len() < 2 {
        return None;
    }

    let first_pipe = *delimiters.first()?;
    let last_pipe = *delimiters.last()?;
    let has_opening_pipe = line.get(..first_pipe)?.trim().is_empty();
    let has_closing_pipe = line.get(last_pipe + 1..)?.trim().is_empty();
    let mut boundaries = Vec::with_capacity(delimiters.len() + 2);
    if !has_opening_pipe {
        boundaries.push(None);
    }
    boundaries.extend(delimiters.iter().copied().map(Some));
    if !has_closing_pipe {
        boundaries.push(None);
    }
    for pair in boundaries.windows(2) {
        let start = match pair[0] {
            Some(pipe) => pipe + 1,
            None => 0,
        };
        let end = pair[1].unwrap_or(line.len());
        let absolute_start = line_range.start + start;
        let absolute_end = line_range.start + end;
        if cursor < absolute_start || cursor > absolute_end {
            continue;
        }
        let content = line.get(start..end)?.trim();
        // MultiMarkdown 的 `^^` 是上一格的纵向合并标记，不是可编辑的独立单元格。
        if content == "^^" {
            return None;
        }
        return Some(absolute_start..absolute_end);
    }
    None
}

/// 找出 Markdown 表格里的结构竖线：忽略奇数个反斜线转义的竖线，及代码跨度中的竖线。
fn table_pipe_positions(line: &str) -> Vec<usize> {
    let bytes = line.as_bytes();
    let mut positions = Vec::new();
    let mut index = 0;
    let mut code_ticks: Option<usize> = None;
    while index < bytes.len() {
        match bytes[index] {
            b'`' => {
                let mut slashes = 0;
                let mut before = index;
                while before > 0 && bytes[before - 1] == b'\\' {
                    slashes += 1;
                    before -= 1;
                }
                if slashes % 2 == 1 {
                    index += 1;
                    continue;
                }
                let start = index;
                while index < bytes.len() && bytes[index] == b'`' {
                    index += 1;
                }
                let run = index - start;
                match code_ticks {
                    Some(active) if active == run => code_ticks = None,
                    None => code_ticks = Some(run),
                    _ => {}
                }
            }
            b'|' if code_ticks.is_none() => {
                let mut slashes = 0;
                let mut before = index;
                while before > 0 && bytes[before - 1] == b'\\' {
                    slashes += 1;
                    before -= 1;
                }
                if slashes % 2 == 0 {
                    positions.push(index);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    positions
}

/// 把单元格重排成对齐好的 Markdown。列宽取该列最宽的一格，最少三格
/// （分隔行要放得下 `:-:`）。分隔行写在前 `header_rows` 行（表头）之后。
pub(crate) fn render_table(
    rows: &[Vec<String>],
    header_rows: usize,
    aligns: &[ColumnAlign],
    spans: &[TableSpan],
) -> String {
    let header_rows = header_rows.clamp(1, rows.len().max(1));
    let widths = aligns
        .iter()
        .enumerate()
        .map(|(column, align)| {
            rows.iter()
                .enumerate()
                .map(|(row_index, row)| {
                    let span = table_span_at(spans, row_index, column);
                    if span.is_some_and(|span| !span.is_anchor(row_index, column)) {
                        return 0;
                    }
                    let cell = row.get(column).map_or("", String::as_str);
                    let columns = span.map_or(1, |span| span.column_span);
                    display_width(cell).div_ceil(columns)
                })
                .max()
                .unwrap_or(0)
                // 列宽还要放得下这一列的分隔行：写了冒号的列去掉冒号后仍需三条短横，
                // 否则整张表在解析时就不成表了。
                .max(align.min_width())
        })
        .collect::<Vec<_>>();
    let mut lines: Vec<String> = Vec::with_capacity(rows.len() + 1);
    for (index, row) in rows.iter().enumerate() {
        let mut line = String::from("|");
        for (column, _width) in widths.iter().copied().enumerate() {
            let span = table_span_at(spans, index, column);
            if span.is_some_and(|span| span.column != column) {
                line.push('|');
                continue;
            }
            let cell = match span {
                Some(span) if span.row != index => "^^",
                _ => row.get(column).map_or("", String::as_str),
            };
            let column_span = span.map_or(1, |span| span.column_span);
            let combined_width = widths[column..column + column_span].iter().sum::<usize>()
                + 2 * column_span.saturating_sub(1);
            line.push(' ');
            line.push_str(cell);
            line.push_str(&" ".repeat(combined_width.saturating_sub(display_width(cell))));
            line.push_str(" |");
        }
        lines.push(line);
        if index + 1 == header_rows {
            let mut separator = String::new();
            for (column, width) in widths.iter().copied().enumerate() {
                separator.push_str("| ");
                separator.push_str(&aligns[column].render(width));
                separator.push(' ');
            }
            separator.push('|');
            lines.push(separator);
        }
    }
    lines.join("\n")
}

/// 空白的 `rows` 行 `columns` 列表格，行数含表头。
///
/// 最少两列：GFM 的表格判定要求分隔行至少切出两格，一列的「表格」谁都不认，
/// 导出时会退化成普通段落。
pub(crate) fn blank_table(rows: usize, columns: usize) -> String {
    let columns = columns.max(2);
    let cells = vec![vec![String::new(); columns]; rows.max(1)];
    render_table(&cells, 1, &vec![ColumnAlign::Auto; columns], &[])
}

/// 序号表格的骨架：标记行 + 表头 + 一条分组行 + 两条数据行。
///
/// 首列一个数字都不写——编号由解析器按组生成（见
/// `export::parse::normalize_numbered_table`）。分组行只写标题：前面手写的
/// `（一）` 会被清掉再重新编，写与不写结果一样。
pub(crate) fn numbered_table_skeleton(columns: usize) -> String {
    let columns = columns.max(2);
    let mut rows = vec![vec![String::new(); columns]; 4];
    rows[0][0] = "序号".to_string();
    rows[1][0] = "（一）分组标题".to_string();
    let table = render_table(&rows, 1, &vec![ColumnAlign::Auto; columns], &[]);
    format!("{NUMBERED_TABLE_MARKER}\n{table}")
}

/// 序号表的标记行。
pub(crate) const NUMBERED_TABLE_MARKER: &str = "<!-- [序号表] -->";

/// 表格上方最近的非空行若是序号表标记，返回它的行号。
fn numbered_table_marker_line(text: &str, ranges: &[Range<usize>], first: usize) -> Option<usize> {
    (0..first)
        .rev()
        .find(|index| !text[ranges[*index].clone()].trim().is_empty())
        .filter(|index| parse_numbered_table_marker(&text[ranges[*index].clone()]))
}

/// 光标所在的表格是不是序号表格。
pub(crate) fn numbered_table_at(text: &str, cursor: usize) -> Option<bool> {
    let table = table_at(text, cursor)?;
    let ranges = line_ranges(text);
    let first = line_at_byte(&ranges, table.span.start);
    Some(numbered_table_marker_line(text, &ranges, first).is_some())
}

/// 「插入」分区里对光标所在表格的编辑动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableOp {
    InsertRowAbove,
    InsertRowBelow,
    DeleteRow,
    InsertColumnLeft,
    InsertColumnRight,
    DeleteColumn,
    MergeRight,
    MergeDown,
    SplitCell,
    Align(ColumnAlign),
}

fn effective_span(spans: &[TableSpan], row: usize, column: usize) -> TableSpan {
    table_span_at(spans, row, column).unwrap_or(TableSpan {
        row,
        column,
        row_span: 1,
        column_span: 1,
    })
}

fn retain_real_spans(spans: &mut Vec<TableSpan>) {
    spans.retain(|span| span.row_span > 1 || span.column_span > 1);
    spans.sort_by_key(|span| (span.row, span.column));
}

/// 在第 `at` 行处插一行。插在某条表头行之上就是多一行表头。
fn insert_table_row(table: &mut TableEdit, at: usize) {
    if at < table.header_rows {
        table.header_rows += 1;
    }
    table.rows.insert(at, vec![String::new(); table.columns()]);
    for span in &mut table.spans {
        if at <= span.row {
            span.row += 1;
        } else if at < span.row + span.row_span {
            span.row_span += 1;
        }
    }
}

fn delete_table_row(table: &mut TableEdit, at: usize) {
    let mut transfers = Vec::new();
    let mut next = Vec::new();
    for mut span in table.spans.drain(..) {
        if at < span.row {
            span.row -= 1;
            next.push(span);
        } else if at >= span.row + span.row_span {
            next.push(span);
        } else if span.row_span > 1 {
            if at == span.row {
                transfers.push((
                    span.row,
                    span.column,
                    table.rows[span.row][span.column].clone(),
                ));
            }
            span.row_span -= 1;
            next.push(span);
        }
    }
    table.rows.remove(at);
    if at < table.header_rows {
        table.header_rows -= 1;
    }
    table.spans = next;
    for (row, column, text) in transfers {
        if let Some(cell) = table.rows.get_mut(row).and_then(|row| row.get_mut(column)) {
            *cell = text;
        }
    }
    retain_real_spans(&mut table.spans);
}

fn insert_table_column(table: &mut TableEdit, at: usize) {
    for row in &mut table.rows {
        row.insert(at, String::new());
    }
    table.aligns.insert(at, ColumnAlign::Auto);
    for span in &mut table.spans {
        if at <= span.column {
            span.column += 1;
        } else if at < span.column + span.column_span {
            span.column_span += 1;
        }
    }
}

fn delete_table_column(table: &mut TableEdit, at: usize) {
    let mut transfers = Vec::new();
    let mut next = Vec::new();
    for mut span in table.spans.drain(..) {
        if at < span.column {
            span.column -= 1;
            next.push(span);
        } else if at >= span.column + span.column_span {
            next.push(span);
        } else if span.column_span > 1 {
            if at == span.column {
                transfers.push((
                    span.row,
                    span.column,
                    table.rows[span.row][span.column].clone(),
                ));
            }
            span.column_span -= 1;
            next.push(span);
        }
    }
    for row in &mut table.rows {
        row.remove(at);
    }
    table.aligns.remove(at);
    table.spans = next;
    for (row, column, text) in transfers {
        if let Some(cell) = table.rows.get_mut(row).and_then(|row| row.get_mut(column)) {
            *cell = text;
        }
    }
    retain_real_spans(&mut table.spans);
}

fn extend_span(table: &mut TableEdit, span: TableSpan, down: bool) -> Result<(), &'static str> {
    let (target_rows, target_columns) = if down {
        let target = span.row + span.row_span;
        // 表头内部可以纵向合并（多行表头），跨过表头与正文的分界不行。
        if target == table.header_rows {
            return Err("表头不能与正文纵向合并。");
        }
        if target >= table.rows.len() {
            return Err("下方没有可合并的单元格。");
        }
        (
            target..target + 1,
            span.column..span.column + span.column_span,
        )
    } else {
        let target = span.column + span.column_span;
        if target >= table.columns() {
            return Err("右侧没有可合并的单元格。");
        }
        (span.row..span.row + span.row_span, target..target + 1)
    };

    for row in target_rows.clone() {
        for column in target_columns.clone() {
            if !table.rows[row][column].trim().is_empty()
                || table_span_at(&table.spans, row, column).is_some()
            {
                return Err("目标单元格含有内容或已经合并，请先清空或拆分。");
            }
        }
    }

    if let Some(existing) = table
        .spans
        .iter_mut()
        .find(|item| item.row == span.row && item.column == span.column)
    {
        if down {
            existing.row_span += 1;
        } else {
            existing.column_span += 1;
        }
    } else {
        table.spans.push(TableSpan {
            row_span: span.row_span + usize::from(down),
            column_span: span.column_span + usize::from(!down),
            ..span
        });
    }
    retain_real_spans(&mut table.spans);
    Ok(())
}

/// 「表格」下拉里的网格选择器：8×8 的小方格，鼠标划到哪就亮到哪，
/// 点一下插入对应大小的表格。返回 `(行数, 列数)`，行数含表头。
pub(crate) fn table_grid_picker(ui: &mut egui::Ui) -> Option<(usize, usize)> {
    const MAX_ROWS: usize = 8;
    const MAX_COLUMNS: usize = 8;
    const CELL: f32 = 18.0;
    const GAP: f32 = 3.0;

    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(
            MAX_COLUMNS as f32 * (CELL + GAP),
            MAX_ROWS as f32 * (CELL + GAP),
        ),
        egui::Sense::click(),
    );
    let pointer = response
        .hover_pos()
        .or_else(|| response.interact_pointer_pos());
    let picked = pointer.map(|pos| {
        let column = (((pos.x - rect.left()) / (CELL + GAP)) as usize).min(MAX_COLUMNS - 1);
        let row = (((pos.y - rect.top()) / (CELL + GAP)) as usize).min(MAX_ROWS - 1);
        // 一列的表格不成表（见 `blank_table`），所以最少亮两列。
        (row + 1, (column + 1).max(2))
    });
    {
        let painter = ui.painter();
        for row in 0..MAX_ROWS {
            for column in 0..MAX_COLUMNS {
                let cell = egui::Rect::from_min_size(
                    rect.min + egui::vec2(column as f32 * (CELL + GAP), row as f32 * (CELL + GAP)),
                    egui::vec2(CELL, CELL),
                );
                let lit = picked.is_some_and(|(rows, columns)| row < rows && column < columns);
                painter.rect(
                    cell,
                    theme::chrome_radius(2),
                    if lit {
                        theme::accent_soft()
                    } else {
                        theme::surface_sunk()
                    },
                    egui::Stroke::new(1.0, if lit { accent() } else { theme::border() }),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
    ui.label(
        egui::RichText::new(match picked {
            Some((rows, columns)) => format!("{rows} 行 × {columns} 列（首行为表头）"),
            None => "在网格上划出表格大小".to_string(),
        })
        .color(theme::text_muted()),
    );
    response.clicked().then_some(picked).flatten()
}

impl DraftPage<'_> {
    /// 在光标处插入一张空白表格。
    pub(crate) fn insert_table(&mut self, ctx: &egui::Context, rows: usize, columns: usize) {
        if !self.doc.can_edit_body() {
            return;
        }
        let markdown = blank_table(rows, columns);
        let (updated, position) = self.block_insertion(ctx, &markdown);
        // 光标落进表头第一格，接着就能打字。
        let caret = (position + 2).min(updated.len());
        self.write_markdown_with_undo(ctx, updated, caret..caret);
        *self.status = format!("已插入 {rows} 行 {columns} 列表格。");
    }

    /// 在光标处插入一张序号表格：标记行 + 表头 + 一条分组行 + 两条数据行。
    pub(crate) fn insert_numbered_table(&mut self, ctx: &egui::Context, columns: usize) {
        if !self.doc.can_edit_body() {
            return;
        }
        let markdown = numbered_table_skeleton(columns);
        let (updated, position) = self.block_insertion(ctx, &markdown);
        // 光标落进表头第一格：先跨过标记行与行首的 "| "。
        let marker = NUMBERED_TABLE_MARKER.len() + 1;
        let caret = (position + marker + 2).min(updated.len());
        self.write_markdown_with_undo(ctx, updated, caret..caret);
        *self.status = "已插入序号表格：首列编号与分组行由程序生成。".into();
    }

    /// 把光标所在的表格设为（或取消）序号表格——在表格上方插入或删掉标记行。
    pub(crate) fn set_numbered_table(&mut self, ctx: &egui::Context, numbered: bool) {
        if !self.doc.can_edit_body() {
            return;
        }
        let Some(table) = self.table_at_cursor(ctx) else {
            *self.status = "把光标放进表格里再用这个按钮。".into();
            return;
        };
        let ranges = line_ranges(&self.doc.generated_markdown);
        let first = line_at_byte(&ranges, table.span.start);
        let marked = numbered_table_marker_line(&self.doc.generated_markdown, &ranges, first);
        if marked.is_some() == numbered {
            *self.status = if numbered {
                "这张表已经是序号表格。".into()
            } else {
                "这张表本来就不是序号表格。".into()
            };
            return;
        }
        let cursor = editor_cursor(ctx, &self.doc.generated_markdown).unwrap_or(table.span.start);
        let (at, removed) = match marked {
            // 取消：连同行尾换行一起删掉，不留空行。
            Some(line) => (
                ranges[line].start,
                ranges
                    .get(line + 1)
                    .map_or(ranges[line].end, |next| next.start)
                    - ranges[line].start,
            ),
            None => (ranges[first].start, 0),
        };
        let mut updated = self.doc.generated_markdown.clone();
        let inserted = if marked.is_none() {
            updated.insert_str(at, &format!("{NUMBERED_TABLE_MARKER}\n"));
            NUMBERED_TABLE_MARKER.len() + 1
        } else {
            updated.replace_range(at..at + removed, "");
            0
        };
        // 光标跟着正文一起平移，转换完还停在原来那一行。
        let shift = inserted as isize - removed as isize;
        let moved = (cursor as isize + shift).clamp(0, updated.len() as isize) as usize;
        self.write_markdown_with_undo(ctx, updated, moved..moved);
        *self.status = if numbered {
            "已设为序号表格：首列自动编号，首格写标题、其余留空的行整行合并并靠左。".into()
        } else {
            "已取消序号表格。".into()
        };
    }

    /// 光标所在的那张表格；不在表格里返回 None。
    pub(crate) fn table_at_cursor(&self, ctx: &egui::Context) -> Option<TableEdit> {
        let cursor = editor_cursor(ctx, &self.doc.generated_markdown)?;
        table_at(&self.doc.generated_markdown, cursor)
    }

    /// 光标所在的表格是不是序号表格；不在表格里返回 None。
    pub(crate) fn numbered_table_at_cursor(&self, ctx: &egui::Context) -> Option<bool> {
        let cursor = editor_cursor(ctx, &self.doc.generated_markdown)?;
        numbered_table_at(&self.doc.generated_markdown, cursor)
    }

    /// 表格的行列增删与列对齐。改完整张表按最宽的单元格重新对齐竖线，
    /// 让源码保持能读——手工维护的表格几行之后就会歪得没法看。
    pub(crate) fn apply_table_op(&mut self, ctx: &egui::Context, op: TableOp) {
        if !self.doc.can_edit_body() {
            *self.status = "当前稿件只读或正在查看 AI 工作区，不能修改表格。".into();
            return;
        }
        let Some(mut table) = self.table_at_cursor(ctx) else {
            *self.status = "把光标放进表格里再用这几个按钮。".into();
            return;
        };
        let columns = table.columns();
        let message = match op {
            TableOp::InsertRowAbove | TableOp::InsertRowBelow => {
                // 光标在表头里时插的是表头行（多行表头）；在正文里插的是数据行。
                let in_header = table.row < table.header_rows;
                let at = if op == TableOp::InsertRowAbove {
                    table.row
                } else {
                    table.row + 1
                };
                insert_table_row(&mut table, at);
                // 插在表头最后一行之下也还算表头。
                if in_header && at == table.header_rows {
                    table.header_rows += 1;
                }
                table.row = at;
                if in_header {
                    "已插入一行表头。".to_string()
                } else {
                    "已插入一行。".to_string()
                }
            }
            TableOp::DeleteRow => {
                if table.row < table.header_rows && table.header_rows == 1 {
                    *self.status = "表头删不得；要去掉整张表就把那几行选中删掉。".into();
                    return;
                }
                let row = table.row;
                delete_table_row(&mut table, row);
                table.row = table.row.min(table.rows.len() - 1);
                "已删除一行。".to_string()
            }
            TableOp::InsertColumnLeft | TableOp::InsertColumnRight => {
                let at = if op == TableOp::InsertColumnLeft {
                    table.column
                } else {
                    table.column + 1
                };
                insert_table_column(&mut table, at);
                table.column = at;
                "已插入一列。".to_string()
            }
            TableOp::DeleteColumn => {
                // 只剩两列时不能再删：一列的表格不成表，导出会退化成普通段落。
                if columns <= 2 {
                    *self.status = "表格至少要两列，删不了。".into();
                    return;
                }
                let column = table.column;
                delete_table_column(&mut table, column);
                table.column = table.column.min(table.aligns.len() - 1);
                "已删除一列。".to_string()
            }
            TableOp::MergeRight | TableOp::MergeDown => {
                let span = effective_span(&table.spans, table.row, table.column);
                let down = op == TableOp::MergeDown;
                if let Err(message) = extend_span(&mut table, span, down) {
                    *self.status = message.into();
                    return;
                }
                if down {
                    "已向下合并一个单元格。".to_string()
                } else {
                    "已向右合并一个单元格。".to_string()
                }
            }
            TableOp::SplitCell => {
                let span = effective_span(&table.spans, table.row, table.column);
                let before = table.spans.len();
                table
                    .spans
                    .retain(|item| item.row != span.row || item.column != span.column);
                if table.spans.len() == before {
                    *self.status = "当前单元格没有合并。".into();
                    return;
                }
                table.row = span.row;
                table.column = span.column;
                "已拆分单元格。".to_string()
            }
            TableOp::Align(align) => {
                table.aligns[table.column] = align;
                format!("第 {} 列已设为{}。", table.column + 1, align.label())
            }
        };
        let rendered = render_table(&table.rows, table.header_rows, &table.aligns, &table.spans);
        // 光标回到原来那一行的第一格里，接着改。分隔行在表头之后占一行。
        let target_line = if table.row < table.header_rows {
            table.row
        } else {
            table.row + 1
        };
        let offset = rendered
            .split('\n')
            .take(target_line)
            .map(|line| line.len() + 1)
            .sum::<usize>();
        let start = table.span.start;
        let mut updated = self.doc.generated_markdown.clone();
        updated.replace_range(table.span.clone(), &rendered);
        let caret = start + offset + 2;
        self.write_markdown_with_undo(ctx, updated, caret..caret);
        *self.status = message;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editable_table() -> TableEdit {
        TableEdit {
            rows: vec![
                vec!["类别".into(), "项目".into(), "说明".into()],
                vec!["综合".into(), String::new(), String::new()],
                vec![String::new(), String::new(), String::new()],
            ],
            header_rows: 1,
            aligns: vec![ColumnAlign::Auto; 3],
            spans: Vec::new(),
            span: 0..0,
            row: 1,
            column: 0,
        }
    }

    #[test]
    fn merge_survives_insert_and_delete_inside_span() {
        let mut table = editable_table();
        let cell = effective_span(&table.spans, 1, 0);
        extend_span(&mut table, cell, false).unwrap();
        let cell = effective_span(&table.spans, 1, 0);
        extend_span(&mut table, cell, true).unwrap();
        assert_eq!(
            table.spans[0],
            TableSpan {
                row: 1,
                column: 0,
                row_span: 2,
                column_span: 2,
            }
        );

        insert_table_column(&mut table, 1);
        insert_table_row(&mut table, 2);
        assert_eq!(table.spans[0].column_span, 3);
        assert_eq!(table.spans[0].row_span, 3);

        delete_table_column(&mut table, 1);
        delete_table_row(&mut table, 2);
        assert_eq!(table.spans[0].column_span, 2);
        assert_eq!(table.spans[0].row_span, 2);
        assert_eq!(table.rows[1][0], "综合");
    }

    /// 多行表头：光标在第一条表头行也认得出整张表，重排后分隔行仍在表头之后；
    /// 表头里插行多一行表头、删行少一行表头，表头内可以向下合并。
    #[test]
    fn multi_row_header_survives_editing() {
        let source = "| 项目 | 金额 ||\n| ^^ | 计划 | 完成 |\n| --- | --- | --- |\n| 甲 | 1 | 2 |";
        let mut table = table_at(source, 2).expect("光标在首条表头行");
        assert_eq!(table.header_rows, 2);
        assert_eq!(table.row, 0);
        assert_eq!(table.spans.len(), 2, "{:?}", table.spans);
        let rendered = render_table(&table.rows, table.header_rows, &table.aligns, &table.spans);
        assert!(
            is_table_separator_line(rendered.lines().nth(2).unwrap()),
            "{rendered}"
        );
        let again = table_at(&rendered, 0).expect("重排后仍是表格");
        assert_eq!(again.rows, table.rows);
        assert_eq!(again.spans, table.spans);
        assert_eq!(again.header_rows, 2);
        let on_separator = source.find("---").unwrap();
        assert_eq!(table_at(source, on_separator).unwrap().row, 1);

        insert_table_row(&mut table, 1);
        assert_eq!(table.header_rows, 3, "插在表头行之上是表头");
        assert_eq!(table.spans[0].row_span, 3, "竖跨表头的格子跟着变高");
        delete_table_row(&mut table, 1);
        assert_eq!(table.header_rows, 2);

        // 表头内向下合并可以，越过表头与正文的分界不行。
        let first = effective_span(&table.spans, 0, 0);
        assert_eq!(
            extend_span(&mut table, first, true),
            Err("表头不能与正文纵向合并。")
        );
        table.spans.clear();
        table.rows[1][0].clear();
        let cell = effective_span(&table.spans, 0, 0);
        assert!(extend_span(&mut table, cell, true).is_ok());
    }

    #[test]
    fn merge_refuses_content_and_header_body_crossing() {
        let mut table = editable_table();
        table.rows[1][1] = "已有内容".into();
        let cell = effective_span(&table.spans, 1, 0);
        assert!(extend_span(&mut table, cell, false).is_err());

        let header = effective_span(&table.spans, 0, 0);
        assert_eq!(
            extend_span(&mut table, header, true),
            Err("表头不能与正文纵向合并。")
        );
    }
}
