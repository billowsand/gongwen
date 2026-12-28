//! 段内编号识别（圈数字、括号数字、`1)`）与加粗平衡的文本切片。
//!
//! 与段首编号共用同一套「宁少勿错」口径：
//!
//! - 只认圈数字（①–⑳、㉑–㉟、㊱–㊿）、括号数字（`（1）`/`(1)`/混用半全角）与单括号数字
//!   （`1)`/`1）`）三族，**不在段内认裸 `1.`**（小数、日期太容易误伤）；
//! - 同一段里同一族至少两处、编号严格连号（`n`、`n+1`），且左边界是段首或句读
//!   （`。；：？！，` 等）——`按照（1）执行`、`详见（2）`、`公式（3）` 这类引用不切；
//! - 行内代码、行内公式与链接网址里的编号不切，「附件：1.××」说明行不切；
//! - 段内多级（如 `（1）…①…②…（2）…`）拆成一级 `1. ` 独立项、二级缩进子项；
//!   段内单级有引子的拆成「引子 + 紧贴不空行的列表」（成文合并成带 ①②③ 的
//!   自然段），段首直接起编号的拆成前后空行的独立列表。

use super::numbering::circled_value;
use super::{Block, Role, is_attachment_list_line, strip_bold};

/// 段内编号族。层级深浅：`Circled` 比两种阿拉伯括号/单括号深。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarkerKind {
    ArabicParen,
    ArabicStop,
    Circled,
}

#[derive(Debug, Clone, Copy)]
struct Marker {
    /// 标记首字节在纯文本里的偏移。
    start: usize,
    /// 标记（连同其后空白）末尾在纯文本里的字节偏移。
    end: usize,
    kind: MarkerKind,
    number: u32,
}

// ---------------------------------------------------------------- 加粗平衡切片

/// 去掉成对 `**` 后的纯文本与字节映射。切片时按原文位置判断加粗状态并补齐两端
/// 定界符，保证截出来的每一段 `**` 都成对。
pub(super) struct PlainIndex {
    pub(super) plain: String,
    offsets: Vec<usize>,
    /// `(开 ** 终点, 闭 ** 起点)`，加粗正文区间在原文 `md` 里的字节坐标。
    bold_ranges: Vec<(usize, usize)>,
}

impl PlainIndex {
    pub(super) fn new(md: &str) -> Self {
        let positions: Vec<usize> = md.match_indices("**").map(|(pos, _)| pos).collect();
        let mut bold_spans = Vec::new();
        let mut pair_index = 0;
        while pair_index + 1 < positions.len() {
            let (a, b) = (positions[pair_index], positions[pair_index + 1]);
            bold_spans.push((a, a + 2, b, b + 2));
            pair_index += 2;
        }
        let mut plain = String::with_capacity(md.len());
        let mut char_md_starts = Vec::new();
        let mut cursor = 0usize;
        for &(open_start, open_end, close_start, close_end) in &bold_spans {
            Self::copy_literal(md, cursor, open_start, &mut plain, &mut char_md_starts);
            Self::copy_literal(md, open_end, close_start, &mut plain, &mut char_md_starts);
            cursor = close_end;
        }
        Self::copy_literal(md, cursor, md.len(), &mut plain, &mut char_md_starts);
        let mut offsets = vec![md.len(); plain.len() + 1];
        for ((plain_off, _), md_off) in plain.char_indices().zip(char_md_starts) {
            offsets[plain_off] = md_off;
        }
        offsets[plain.len()] = md.len();
        let bold_ranges = bold_spans
            .iter()
            .map(|(_, open_end, close_start, _)| (*open_end, *close_start))
            .collect();
        Self {
            plain,
            offsets,
            bold_ranges,
        }
    }

    fn copy_literal(
        md: &str,
        from: usize,
        to: usize,
        plain: &mut String,
        char_md_starts: &mut Vec<usize>,
    ) {
        for (off, ch) in md[from..to].char_indices() {
            char_md_starts.push(from + off);
            plain.push(ch);
        }
    }

    fn in_bold_at(&self, md_pos: usize) -> bool {
        self.bold_ranges
            .iter()
            .any(|(open_end, close_start)| *open_end <= md_pos && md_pos <= *close_start)
    }

    /// 取纯文本区间 `[plain_a, plain_b)` 对应的原文片段，并补齐跨在切片外的 `**`。
    pub(super) fn slice(&self, md: &str, plain_a: usize, plain_b: usize) -> String {
        if plain_a >= plain_b
            || plain_b > self.plain.len()
            || !self.plain.is_char_boundary(plain_a)
            || !self.plain.is_char_boundary(plain_b)
        {
            return String::new();
        }
        let orig_a = self.offsets[plain_a];
        let mut orig_b = self.offsets[plain_b].min(md.len());
        // `offsets[plain_b]` 落在下一个文字字符前、已经跨过了紧邻的闭合 `**`；
        // 把紧邻末尾的定界符退回切片之外，再按加粗状态补齐。
        while orig_b >= orig_a + 2 && md.as_bytes().get(orig_b - 2..orig_b) == Some(b"**") {
            orig_b -= 2;
        }
        let inner = &md[orig_a..orig_b];
        match (self.in_bold_at(orig_a), self.in_bold_at(orig_b)) {
            (true, true) => format!("**{inner}**"),
            (true, false) => format!("**{inner}"),
            (false, true) => format!("{inner}**"),
            (false, false) => inner.to_string(),
        }
    }
}

// ---------------------------------------------------------------- 编号扫描

fn parse_arabic_digits(raw: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut count = 0;
    for ch in raw.chars() {
        let digit = match ch {
            '0'..='9' => ch as u32 - '0' as u32,
            '０'..='９' => ch as u32 - '０' as u32,
            _ => return None,
        };
        value = value * 10 + digit;
        count += 1;
    }
    ((1..=3).contains(&count) && (1..=999).contains(&value)).then_some(value)
}

fn is_digit_char(ch: char) -> bool {
    ch.is_ascii_digit() || ('０'..='９').contains(&ch)
}

/// 左边界：段首，或紧邻句读 / 冒号 / 逗号（允许中间隔空白）。
fn left_boundary_ok(plain: &str, start: usize) -> bool {
    if start == 0 {
        return true;
    }
    plain[..start]
        .trim_end()
        .chars()
        .next_back()
        .is_some_and(|ch| {
            matches!(
                ch,
                '。' | '；' | '：' | '？' | '！' | '，' | '、' | ';' | ':' | ',' | '”'
            )
        })
}

/// 行内代码、行内公式与链接网址的字节区间：落在里面的编号不当列表标记。
fn protected_ranges(plain: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let backticks: Vec<usize> = plain.match_indices('`').map(|(i, _)| i).collect();
    let mut tick_index = 0;
    while tick_index + 1 < backticks.len() {
        ranges.push((backticks[tick_index], backticks[tick_index + 1] + 1));
        tick_index += 2;
    }
    for (i, _) in plain.match_indices("](") {
        if let Some(close) = plain[i + 2..].find(')') {
            let start = plain[..i].rfind('[').unwrap_or(i);
            ranges.push((start, i + 2 + close + 1));
        }
    }
    // 行内 `$…$`：闭合 `$` 前不能是空白、后不能紧跟数字（排除价格 `$100 … $200`）。
    let dollars: Vec<usize> = plain.match_indices('$').map(|(i, _)| i).collect();
    let mut index = 0;
    while index + 1 < dollars.len() {
        let open = dollars[index];
        let close = dollars[index + 1];
        if close > open + 1 {
            let before = plain[..close].chars().next_back().unwrap_or(' ');
            let after = plain[close + 1..].chars().next();
            if !before.is_whitespace() && !after.is_some_and(|c| c.is_ascii_digit()) {
                ranges.push((open, close + 1));
                index += 2;
                continue;
            }
        }
        index += 1;
    }
    ranges.sort_unstable();
    ranges
}

fn in_ranges(pos: usize, ranges: &[(usize, usize)]) -> bool {
    ranges
        .iter()
        .any(|(start, end)| *start <= pos && pos < *end)
}

fn skip_ws(plain: &str, mut pos: usize) -> usize {
    while let Some(ch) = plain[pos..].chars().next() {
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

/// 扫出整段里的候选标记（含跳过空白后的 `end`）。命中括号数字后整组跳过，
/// 不把里面的 `1)` 再扫一遍。
fn scan_markers(plain: &str, protected: &[(usize, usize)]) -> Vec<Marker> {
    let mut out = Vec::new();
    let mut iter = plain.char_indices().peekable();
    while let Some((start, ch)) = iter.next() {
        if in_ranges(start, protected) {
            continue;
        }
        if let Some(number) = circled_value(ch) {
            out.push(Marker {
                start,
                end: skip_ws(plain, start + ch.len_utf8()),
                kind: MarkerKind::Circled,
                number,
            });
            continue;
        }
        if ch == '(' || ch == '（' {
            let digits_start = start + ch.len_utf8();
            let digits_end = digits_start
                + plain[digits_start..]
                    .chars()
                    .take_while(|&c| is_digit_char(c))
                    .map(char::len_utf8)
                    .sum::<usize>();
            let count = plain[digits_start..digits_end].chars().count();
            if let Some(close_ch) = plain[digits_end..].chars().next()
                && (1..=3).contains(&count)
                && (close_ch == ')' || close_ch == '）')
                && let Some(number) = parse_arabic_digits(&plain[digits_start..digits_end])
            {
                let end_pos = digits_end + close_ch.len_utf8();
                out.push(Marker {
                    start,
                    end: skip_ws(plain, end_pos),
                    kind: MarkerKind::ArabicParen,
                    number,
                });
                while iter.peek().is_some_and(|(pos, _)| *pos < end_pos) {
                    iter.next();
                }
                continue;
            }
        } else if is_digit_char(ch) {
            let prev_ok = plain[..start].chars().next_back().is_none_or(|prev| {
                !is_digit_char(prev) && !matches!(prev, '(' | '（' | '.' | '．')
            });
            if prev_ok {
                let digits_end = start
                    + plain[start..]
                        .chars()
                        .take_while(|&c| is_digit_char(c))
                        .map(char::len_utf8)
                        .sum::<usize>();
                if let Some(close_ch) = plain[digits_end..].chars().next()
                    && (close_ch == ')' || close_ch == '）')
                    && let Some(number) = parse_arabic_digits(&plain[start..digits_end])
                {
                    let end_pos = digits_end + close_ch.len_utf8();
                    out.push(Marker {
                        start,
                        end: skip_ws(plain, end_pos),
                        kind: MarkerKind::ArabicStop,
                        number,
                    });
                    while iter.peek().is_some_and(|(pos, _)| *pos < end_pos) {
                        iter.next();
                    }
                    continue;
                }
            }
        }
    }
    out
}

/// 某一族所有过了左边界检查的标记恰好排成一条严格 +1 链（长度 ≥ 2）才返回。
/// 跳号、倒序或断成几截时整族不切，免得只切一半把剩下的编号留在正文里。
fn one_full_chain(markers: &[Marker], kind: MarkerKind) -> Option<Vec<Marker>> {
    let filtered: Vec<Marker> = markers.iter().copied().filter(|m| m.kind == kind).collect();
    if filtered.len() < 2 {
        return None;
    }
    filtered
        .windows(2)
        .all(|pair| pair[0].number + 1 == pair[1].number)
        .then_some(filtered)
}

/// 在某个外层项区间内挑最长的内层连续圈号链。
fn pick_inner_chain(markers: &[Marker]) -> Vec<Marker> {
    chains_from_sequence(markers, MarkerKind::Circled)
        .into_iter()
        .max_by_key(|c| c.len())
        .unwrap_or_default()
}

fn chains_from_sequence(markers: &[Marker], kind: MarkerKind) -> Vec<Vec<Marker>> {
    let mut chains: Vec<Vec<Marker>> = Vec::new();
    for &m in markers.iter().filter(|m| m.kind == kind) {
        let extend = chains
            .last()
            .and_then(|c| c.last())
            .is_some_and(|last: &Marker| last.number + 1 == m.number);
        if extend {
            chains.last_mut().expect("non-empty").push(m);
        } else {
            chains.push(vec![m]);
        }
    }
    chains.retain(|c| c.len() >= 2);
    chains
}

/// 对一段普通段落尝试识别段内编号列表；认出则返回替换它的块序列。
pub(super) fn split_para_lines(lines: &[String]) -> Option<Vec<Block>> {
    let md = super::join_pieces(lines);
    if md.trim().is_empty() || md.trim_start().starts_with(['<', '#', '|', '-', '*']) {
        return None;
    }
    if is_attachment_list_line(&strip_bold(&md)) {
        return None;
    }
    let index = PlainIndex::new(&md);
    let plain = &index.plain;
    let protected = protected_ranges(plain);
    let markers: Vec<Marker> = scan_markers(plain, &protected)
        .into_iter()
        .filter(|m| left_boundary_ok(plain, m.start) && !in_ranges(m.start, &protected))
        .collect();
    if markers.len() < 2 {
        return None;
    }

    // 1. 段内多级：外层括号数字 + 内层圈号。
    let outer_chains: Vec<Vec<Marker>> = [
        one_full_chain(&markers, MarkerKind::ArabicParen),
        one_full_chain(&markers, MarkerKind::ArabicStop),
    ]
    .into_iter()
    .flatten()
    .collect();
    let inner_markers: Vec<Marker> = markers
        .iter()
        .copied()
        .filter(|m| m.kind == MarkerKind::Circled)
        .collect();
    let inner_chains = chains_from_sequence(&inner_markers, MarkerKind::Circled);
    let mut best_multi: Option<(usize, Vec<Marker>)> = None;
    for chain in &outer_chains {
        let mut score = 0usize;
        for (i, outer) in chain.iter().enumerate() {
            let seg_end = chain.get(i + 1).map_or(plain.len(), |next| next.start);
            let inside: Vec<Marker> = inner_chains
                .iter()
                .flatten()
                .copied()
                .filter(|m| m.start >= outer.end && m.start < seg_end)
                .collect();
            score += pick_inner_chain(&inside).len();
        }
        if score >= 2 && best_multi.as_ref().is_none_or(|(best, _)| score > *best) {
            best_multi = Some((score, chain.clone()));
        }
    }
    if let Some((_, chain)) = best_multi {
        let lead = index.slice(&md, 0, chain[0].start).trim().to_string();
        let mut list_lines: Vec<String> = Vec::new();
        for (i, outer) in chain.iter().enumerate() {
            let seg_end = chain.get(i + 1).map_or(plain.len(), |next| next.start);
            let seg_end = seg_end.max(outer.end);
            let inside: Vec<Marker> = inner_chains
                .iter()
                .flatten()
                .copied()
                .filter(|m| m.start >= outer.end && m.start < seg_end)
                .collect();
            let item_inner = pick_inner_chain(&inside);
            let parent_no = list_lines.iter().filter(|l| !l.starts_with(' ')).count() + 1;
            let parent_lead = item_inner
                .first()
                .map(|m| index.slice(&md, outer.end, m.start).trim().to_string())
                .unwrap_or_default();
            // 父项前导句为空时不产空壳父项：整段连同原圈号字样留在这一条里，不丢字。
            if item_inner.is_empty() || parent_lead.is_empty() {
                let whole = index.slice(&md, outer.end, seg_end).trim().to_string();
                if !whole.is_empty() {
                    list_lines.push(format!("{parent_no}. {whole}"));
                }
                continue;
            }
            list_lines.push(format!("{parent_no}. {parent_lead}"));
            let mut child_no = 0usize;
            for (j, inner) in item_inner.iter().enumerate() {
                let child_end = item_inner
                    .get(j + 1)
                    .map_or(seg_end, |next| next.start)
                    .max(inner.end);
                let child_text = index.slice(&md, inner.end, child_end).trim().to_string();
                if !child_text.is_empty() {
                    child_no += 1;
                    list_lines.push(format!("  {child_no}. {child_text}"));
                }
            }
        }
        let parents = list_lines.iter().filter(|l| !l.starts_with(' ')).count();
        if parents >= 2 {
            let has_lead = !lead.is_empty();
            let mut out = Vec::new();
            if has_lead {
                out.push(Block::Para(vec![lead]));
            }
            out.push(Block::ListUnit {
                lines: list_lines,
                tight_prev: false,
            });
            return Some(out);
        }
    }

    // 2. 单级段内编号：圈数字、括号数字、`1)` 三族里取最长的一条连续链。
    let mut best_chain: Option<Vec<Marker>> = None;
    for kind in [
        MarkerKind::ArabicParen,
        MarkerKind::ArabicStop,
        MarkerKind::Circled,
    ] {
        if let Some(chain) = one_full_chain(&markers, kind) {
            let better = best_chain
                .as_ref()
                .is_none_or(|best| chain.len() > best.len());
            if better {
                best_chain = Some(chain);
            }
        }
    }
    let chain = best_chain?;
    let lead = index.slice(&md, 0, chain[0].start).trim().to_string();
    let mut lines_out = Vec::new();
    for (i, marker) in chain.iter().enumerate() {
        let end = chain.get(i + 1).map_or(plain.len(), |next| next.start);
        let end = end.max(marker.end);
        let text = index.slice(&md, marker.end, end).trim().to_string();
        if !text.is_empty() {
            lines_out.push(format!("{}. {text}", lines_out.len() + 1));
        }
    }
    if lines_out.len() < 2 {
        return None;
    }
    let has_lead = !lead.is_empty();
    let mut out = Vec::new();
    if has_lead {
        out.push(Block::Para(vec![lead]));
    }
    out.push(Block::ListUnit {
        lines: lines_out,
        tight_prev: has_lead,
    });
    Some(out)
}

/// 把全文 `Block::Para` 里的段内编号拆开（导入、粘贴、清洗共用，保持一致）。
pub(super) fn split_inline_lists(blocks: &mut Vec<Block>) {
    let mut out = Vec::with_capacity(blocks.len());
    for block in std::mem::take(blocks) {
        match block {
            Block::Para(lines) => match split_para_lines(&lines) {
                Some(parts) => out.extend(parts),
                None => out.push(Block::Para(lines)),
            },
            // 段首本来就起 `①` / `（1）` 的同行段内序列，切块时已变成 `Item`：
            // 拿原始行重扫一遍；扫不出成组序列（只有段首一个号）时原样保留。
            Block::Item(item) if !item.styled => match split_para_lines(&item.source) {
                Some(parts) => out.extend(parts),
                None => out.push(Block::Item(item)),
            },
            other => out.push(other),
        }
    }
    *blocks = out;
}

/// 把「同层编号仅靠缩进多一层」的列表整理成规范的两级嵌套列表。
///
/// 例：`我们很好：` 下紧跟顶格 `1. 不同的任务。`、tab 缩进的 `2. 田径。`、顶格
/// `2. 很好的人生。`。这里的子项编号样式与父项完全相同（都是 `N.`），只靠缩进分层。
/// 输出保持可编辑的 Markdown 列表行（`1. …` 下挂缩进两格的 `1. …`），不写死圈号文字：
/// 第一个顶格项原本紧贴引子（中间没空行）且前面就是普通段落时，列表单元用 `tight_prev`
/// 紧贴引子排（源码不空行），渲染端据此接回引子所在自然段（父项 `1. `、子项 `①`）。
/// 子项换了编号样式（`（1）`/`①`）的不走这里，仍按原列表规则排。
pub(super) fn tighten_indented_child_lists(blocks: &mut Vec<Block>, roles: &mut Vec<Role>) {
    use super::Item;

    fn is_list_item(block: &Block, role: &Role) -> bool {
        *role == Role::List && matches!(block, Block::Item(item) if !item.styled)
    }

    let owned: Vec<(Block, Role)> = std::mem::take(blocks)
        .into_iter()
        .zip(std::mem::take(roles))
        .collect();
    let mut out: Vec<(Block, Role)> = Vec::with_capacity(owned.len());
    let mut iter = owned.into_iter().peekable();
    while let Some(first_pair) = iter.next() {
        if !is_list_item(&first_pair.0, &first_pair.1) {
            out.push(first_pair);
            continue;
        }
        let mut group = vec![first_pair];
        while iter
            .peek()
            .is_some_and(|pair| is_list_item(&pair.0, &pair.1))
        {
            if let Some(pair) = iter.next() {
                group.push(pair);
            }
        }
        let items: Vec<&Item> = group
            .iter()
            .filter_map(|pair| match &pair.0 {
                Block::Item(item) => Some(item),
                _ => None,
            })
            .collect();
        let root_level = items.iter().map(|item| item.level).min().unwrap_or(3);
        let base_indent = items.first().map_or(0, |item| item.indent);
        let is_child = |item: &Item| item.level == root_level && item.indent >= base_indent + 2;
        let has_indent_child = items.iter().any(|item| is_child(item));
        if !has_indent_child || items.iter().all(|item| is_child(item)) {
            out.extend(group);
            continue;
        }

        let tight_prev = items.first().is_some_and(|item| item.follows_tight)
            && matches!(out.last(), Some((Block::Para(lines), _)) if !lines.is_empty());
        let rendered = super::render_list_run(&items);
        let lines = rendered.split('\n').map(str::to_string).collect();
        out.push((Block::ListUnit { lines, tight_prev }, Role::Literal));
    }
    for (block, role) in out {
        blocks.push(block);
        roles.push(role);
    }
}

#[cfg(test)]
mod tests {
    use super::PlainIndex;

    #[test]
    fn plain_index_slices_keep_bold_balanced_in_every_piece() {
        let md = "**（1）加粗正文**后续普通**再粗一段**收尾。";
        let index = PlainIndex::new(md);
        assert_eq!(index.plain, "（1）加粗正文后续普通再粗一段收尾。");
        let plain = index.plain.clone();
        let cut1 = plain.find("后续").unwrap();
        let cut2 = plain.find("收尾").unwrap();
        for (a, b) in [
            (0, cut1),
            (cut1, cut2),
            (cut2, plain.len()),
            (0, plain.len()),
        ] {
            let piece = index.slice(md, a, b);
            assert_eq!(
                piece.matches("**").count() % 2,
                0,
                "piece not balanced: {piece}"
            );
        }
        let after_marker = plain.find("加粗").unwrap();
        assert_eq!(
            index.slice(md, after_marker, plain.len()),
            "**加粗正文**后续普通**再粗一段**收尾。"
        );
        // 只有标记本身是加粗（`**（1）**正文`）时，剥掉标记后正文不带多余 `**`。
        let marker_only = PlainIndex::new("**（1）**正文");
        assert_eq!(
            marker_only.slice("**（1）**正文", 7, marker_only.plain.len()),
            "正文"
        );
    }
}
