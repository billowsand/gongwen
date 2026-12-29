//! 独立列表的缩进子项：并进父项成段内列表，只分两级。

use super::*;

fn item(number: usize, text: &str) -> MarkdownBlock {
    MarkdownBlock::OrderedListItem {
        number,
        text: text.into(),
        reference_list: false,
    }
}

/// 块里生成编号占的字符，逐个取出来，便于直接看。
fn labels(located: &LocatedBlock) -> Vec<String> {
    let text = match &located.block {
        MarkdownBlock::OrderedListItem { text, .. } | MarkdownBlock::Paragraph(text) => text,
        _ => return Vec::new(),
    };
    let chars: Vec<char> = plain_text_of(text).chars().collect();
    located
        .generated_prefixes
        .iter()
        .map(|range| chars[range.clone()].iter().collect())
        .collect()
}

fn plain_text_of(text: &str) -> String {
    crate::export::plain_text(text)
}

#[test]
fn indented_items_under_a_standalone_item_join_it_as_inline_list() {
    let source = "1. 主要任务：\n   1. 完善制度；\n   1. 强化督查，\n2. 保障措施；\n3. 工作要求";
    let located = parse_markdown_located(source);
    let blocks: Vec<_> = located.iter().map(|l| l.block.clone()).collect();
    assert_eq!(
        blocks,
        vec![
            item(1, "主要任务：①完善制度；②强化督查，"),
            item(2, "保障措施；"),
            item(3, "工作要求"),
        ]
    );
    // 父项的源码范围覆盖到最后一个子项，点击预览回跳整段。
    assert_eq!(
        &source[located[0].range.clone()],
        "1. 主要任务：\n   1. 完善制度；\n   1. 强化督查，"
    );
    assert_eq!(labels(&located[0]), ["①", "②"]);
    assert!(located[1].generated_prefixes.is_empty());
}

#[test]
fn children_restart_per_parent_and_use_the_inline_numbering_style() {
    let numbering = NumberingConfig {
        list1: crate::models::ListNumbering::FullParen,
        ..Default::default()
    };
    let source = "- 甲：\n    - 子一\n    - 子二\n- 乙：\n\t3. 子三\n\t- 子四";
    let blocks = parse_markdown_with_numbering(source, &numbering);
    assert_eq!(
        blocks,
        vec![
            item(1, "甲：（1）子一（2）子二"),
            item(2, "乙：（3）子三（4）子四"),
        ]
    );
}

#[test]
fn deeper_indentation_stays_in_the_same_child_group() {
    let blocks = parse_markdown("1. 甲：\n  1. 子一，\n      1. 孙一，\n  1. 子二，\n2. 乙。");
    assert_eq!(
        blocks,
        vec![item(1, "甲：①子一，②孙一，③子二，"), item(2, "乙。")]
    );
}

#[test]
fn one_column_of_indentation_is_not_a_child() {
    let blocks = parse_markdown("1. 甲\n 1. 乙");
    assert_eq!(blocks, vec![item(1, "甲"), item(2, "乙")]);
}

#[test]
fn indented_group_without_a_parent_stays_standalone() {
    let blocks = parse_markdown("说明：\n\n    1. 甲；\n    1. 乙");
    assert_eq!(
        blocks,
        vec![
            MarkdownBlock::Paragraph("说明：".into()),
            item(1, "甲；"),
            item(2, "乙"),
        ]
    );
}

#[test]
fn inline_list_after_a_paragraph_without_children_uses_circled_numbers() {
    let blocks = parse_markdown("要求如下：\n1. 甲；\n2. 乙");
    assert_eq!(
        blocks,
        vec![MarkdownBlock::Paragraph("要求如下：①甲；②乙".into())]
    );
}

#[test]
fn tight_list_with_indented_children_keeps_two_levels_in_one_paragraph() {
    // 子项源码写的序号（2.）不重排进圈号序列：子项一律从 ① 起编，父项保留 `1.` 字样且编号后不空。
    let blocks = parse_markdown("我们很好：\n1. 不同的任务。\n\t2. 田径。\n2. 很好的人生。");
    assert_eq!(
        blocks,
        vec![MarkdownBlock::Paragraph(
            "我们很好：1.不同的任务。①田径。2.很好的人生。".into()
        )]
    );
    // 父项序号从组首起连续（首项写几就从几起），子项各从 ① 起。
    let blocks = parse_markdown(
        "我们很好：\n1. 目前的科学体系包括。\n  1. 很多工作都很重要。\n3. 天下大的问题还有。",
    );
    assert_eq!(
        blocks,
        vec![MarkdownBlock::Paragraph(
            "我们很好：1.目前的科学体系包括。①很多工作都很重要。2.天下大的问题还有。".into()
        )]
    );
    // 段内列表编号样式配置只影响子项圈号，不影响父项 `list2` 样式。
    let numbering = NumberingConfig {
        list1: crate::models::ListNumbering::FullParen,
        ..Default::default()
    };
    let blocks =
        parse_markdown_with_numbering("我们很好：\n1. 甲\n  2. 子一\n  3. 子二\n2. 乙", &numbering);
    assert_eq!(
        blocks,
        vec![MarkdownBlock::Paragraph(
            "我们很好：1.甲（1）子一（2）子二2.乙".into()
        )]
    );
}

#[test]
fn parent_without_punctuation_keeps_its_text_and_bold_survives() {
    let source = "1. **主要任务**\n   1. 甲\n   1. **乙**";
    let located = parse_markdown_located(source);
    assert_eq!(located[0].block, item(1, "**主要任务**①甲②**乙**"));
    assert_eq!(labels(&located[0]), ["①", "②"]);
}

#[test]
fn nested_punctuation_keeps_parent_and_uses_inline_rule_for_children() {
    let nested = |head: &str, children: &[&str]| NestedItem {
        head: head.to_string(),
        children: children.iter().map(|child| child.to_string()).collect(),
    };
    // 独立列表：带子项的父项有标点原样保留、无标点补冒号；子项按段内规则
    // （中间分号、末项句号），没有子项的一级项每项句号。
    assert_eq!(
        normalize_nested_item_punctuation(
            &[
                nested("主要任务：", &["甲，", "乙"]),
                nested("保障措施；", &[]),
                nested("要求", &[]),
                nested("工作安排", &["丙"]),
                nested("组织领导；", &["丁"]),
            ],
            false
        ),
        vec![
            nested("主要任务：", &["甲；", "乙。"]),
            nested("保障措施。", &[]),
            nested("要求。", &[]),
            nested("工作安排：", &["丙。"]),
            nested("组织领导；", &["丁。"]),
        ]
    );
    // 子项正文中间出现句号：整组子项都用句号。
    assert_eq!(
        normalize_nested_item_punctuation(
            &[
                nested("主要任务：", &["甲。另有说明", "乙"]),
                nested("保障措施；", &[]),
            ],
            false
        ),
        vec![
            nested("主要任务：", &["甲。另有说明。", "乙。"]),
            nested("保障措施。", &[]),
        ]
    );
    // 段内多级列表：没有子项的一级项一律句号（不再落分号）；父项有标点保留、
    // 无标点补冒号。
    assert_eq!(
        normalize_nested_item_punctuation(
            &[
                nested("主要任务：", &["甲，", "乙"]),
                nested("保障措施；", &[]),
                nested("要求", &[]),
                nested("工作安排", &["丙"]),
            ],
            true
        ),
        vec![
            nested("主要任务：", &["甲；", "乙。"]),
            nested("保障措施。", &[]),
            nested("要求。", &[]),
            nested("工作安排：", &["丙。"]),
        ]
    );
}

#[test]
fn source_punctuation_follows_the_nested_rule() {
    let source = "1. 主要任务：\n    1. 甲；\n    1. 乙\n2. 保障措施；\n3. 要求\n\n正文：\n1. 引出：\n   1. 子\n   1. 子二\n2. 乙项";
    assert_eq!(
        normalize_ordered_list_punctuation(source),
        "1. 主要任务：\n    1. 甲；\n    1. 乙。\n2. 保障措施。\n3. 要求。\n\n正文：\n1. 引出：\n   1. 子；\n   1. 子二。\n2. 乙项。"
    );
}

#[test]
fn unordered_lists_follow_standalone_and_inline_rules() {
    let standalone = "- 甲\n- 乙；\n- 丙";
    assert_eq!(
        normalize_ordered_list_punctuation(standalone),
        "- 甲。\n- 乙。\n- 丙。"
    );
    let inline = "说明：\n- 甲\n- 乙\n- 丙";
    assert_eq!(
        normalize_ordered_list_punctuation(inline),
        "说明：\n- 甲；\n- 乙；\n- 丙。"
    );
    let inline_with_period = "说明：\n- 甲\n- 乙。另有说明\n- 丙";
    assert_eq!(
        normalize_ordered_list_punctuation(inline_with_period),
        "说明：\n- 甲。\n- 乙。另有说明。\n- 丙。"
    );
}

#[test]
fn inline_list_with_any_inner_period_switches_the_whole_group_to_periods() {
    let source = "说明：\n1. 第一项；\n1. 第二项。另需记录\n1. 第三项";
    assert_eq!(
        normalize_ordered_list_punctuation(source),
        "说明：\n1. 第一项。\n1. 第二项。另需记录。\n1. 第三项。"
    );
}

#[test]
fn fenced_code_lists_are_not_touched() {
    let source = "```md\n1。 示例\n1. 示例\n```\n\n1. 父项：\n   1. 子项。\n";
    assert_eq!(normalize_ordered_list_punctuation(source), source);
}

#[test]
fn inline_multi_level_top_items_follow_parent_and_period_rules() {
    let source = "请抓好落实：\n1. 主要任务：\n   1. 完善制度，\n   1. 强化督查\n2. 保障措施\n   1. 加强培训，\n   1. 落实经费\n3. 压实责任；\n4. 督导问效";
    assert_eq!(
        normalize_ordered_list_punctuation(source),
        "请抓好落实：\n1. 主要任务：\n   1. 完善制度；\n   1. 强化督查。\n2. 保障措施：\n   1. 加强培训；\n   1. 落实经费。\n3. 压实责任。\n4. 督导问效。"
    );
}

#[test]
fn standalone_multi_level_parent_keeps_punctuation_or_gains_colon() {
    let source = "1. 主要任务\n   1. 完善制度；\n   1. 强化督查\n2. 保障措施；\n   1. 加强培训\n3. 压实责任；\n4. 督导问效";
    assert_eq!(
        normalize_ordered_list_punctuation(source),
        "1. 主要任务：\n   1. 完善制度；\n   1. 强化督查。\n2. 保障措施；\n   1. 加强培训。\n3. 压实责任。\n4. 督导问效。"
    );
}

#[test]
fn child_inner_period_switches_only_the_child_group_to_periods() {
    let source = "1. 主要任务：\n   1. 甲。另有说明，\n   1. 乙\n2. 保障措施";
    assert_eq!(
        normalize_ordered_list_punctuation(source),
        "1. 主要任务：\n   1. 甲。另有说明。\n   1. 乙。\n2. 保障措施。"
    );
}

#[test]
fn source_renumbering_numbers_children_per_parent() {
    let source = "1. 甲\n    1. 子\n    1. 子\n1. 乙\n    5. 子\n    1. 子\n1. 丙\r\n\n正文：\n1. 段内\n   1. 拉平\n1. 段内二";
    assert_eq!(
        renumber_ordered_groups(source),
        "1. 甲\n    1. 子\n    2. 子\n2. 乙\n    5. 子\n    6. 子\n3. 丙\r\n\n正文：\n1. 段内\n   1. 拉平\n2. 段内二"
    );
}

#[test]
fn source_rewrites_agree_with_the_parser() {
    let source = "1. 主要任务：\n    1. 甲，\n    1. 乙，\n1. 保障措施，\n\t1. 丙\n1. 要求";
    let normalized = normalize_ordered_list_punctuation(source);
    let rewritten = renumber_ordered_groups(&normalized);
    assert_eq!(parse_markdown(&normalized), parse_markdown(&rewritten));
}

#[test]
fn list_item_number_ranges_put_the_own_number_first() {
    assert_eq!(
        list_item_number_ranges(2, &[5..6, 8..9]),
        vec![0..2, 7..8, 10..11]
    );
    assert_eq!(list_item_number_ranges(2, &[]), vec![0..2]);
}

#[test]
fn tight_nested_labels_with_paren_style_use_body_font_not_paren_kai() {
    let numbering = NumberingConfig {
        list2: crate::models::ListNumbering::FullParen,
        ..Default::default()
    };
    let located = parse_markdown_located_with_numbering(
        "我们很好：\n1. 不同的任务。\n  2. 田径。\n2. 很好的人生。",
        &numbering,
    );
    assert_eq!(located.len(), 1);
    assert!(located[0].inline_nested_numbers);
    let text = match &located[0].block {
        MarkdownBlock::Paragraph(text) => text.as_str(),
        other => panic!("expected paragraph, got {other:?}"),
    };
    assert_eq!(text, "我们很好：（1）不同的任务。①田径。（2）很好的人生。");
    assert_eq!(labels(&located[0]), ["（1）", "①", "（2）"]);
    // 不标编号范围时，（1）会被当成行内括号（套楷体四号、比正文小一号）；标了则保持正文字面。
    assert!(
        crate::export::numbered_inline_segments(text, &[])
            .iter()
            .any(|piece| piece.segment.parenthesized)
    );
    assert!(
        crate::export::numbered_inline_segments(text, &located[0].generated_prefixes)
            .iter()
            .all(|piece| !piece.segment.parenthesized)
    );
}
