//! `structure` 的单元测试：编号定级、结构还原、版头版记与段内枚举。
//!
//! 从 `mod.rs` 拆出来（只移动，不改行为），免得一个文件又长回两千行。

use super::*;

fn clean(markdown: &str) -> String {
    restructure(markdown, &Options::import(true, false))
}

#[test]
fn chinese_numbered_paragraphs_become_headings_with_run_in_body() {
    let raw = "一、总体要求\n\n坚持稳中求进。\n\n\
               （一）加强组织领导。各单位要高度重视，明确责任分工。\n\n\
               （二）工作目标：到2027年基本建成。\n\n\
               **二、主要任务**";
    assert_eq!(
        clean(raw),
        "## 总体要求\n\n坚持稳中求进。\n\n\
         ### 加强组织领导\n各单位要高度重视，明确责任分工。\n\n\
         ### 工作目标\n到2027年基本建成。\n\n\
         ## 主要任务"
    );
}

#[test]
fn long_first_sentence_stays_a_paragraph() {
    let raw = "一、根据市委市政府关于进一步加强和改进新形势下安全生产工作的部署要求和全年工作安排，现将有关事项通知如下。";
    assert_eq!(clean(raw), raw);
    // 冒号前带逗号的是正文引语，不是标题。
    let raw = "一、根据工作安排，现将有关事项通知如下：";
    assert_eq!(clean(raw), raw);
}

#[test]
fn short_items_become_a_list() {
    let raw = "请报送以下材料：\n\n1.工作总结；\n\n2.统计报表；\n\n3.典型案例。\n\n以上材料请于5月10日前报送。";
    assert_eq!(
        clean(raw),
        "请报送以下材料：\n\n1. 工作总结；\n2. 统计报表；\n3. 典型案例。\n\n以上材料请于5月10日前报送。"
    );
}

#[test]
fn items_with_paragraphs_under_them_become_level_three_headings() {
    let raw = "（一）重点任务\n\n1.排查隐患\n\n各单位要全面排查。\n\n\
               2.整改落实\n\n对排查出的问题限期整改。";
    assert_eq!(
        clean(raw),
        "### 重点任务\n\n#### 排查隐患\n\n各单位要全面排查。\n\n\
         #### 整改落实\n\n对排查出的问题限期整改。"
    );
}

#[test]
fn run_in_items_with_long_bodies_become_headings() {
    let raw = "1.加强组织领导。各单位要高度重视，成立工作专班，明确责任分工，确保各项任务落到实处。\n\n\
               2.强化经费保障。财政部门要统筹安排专项资金，加强资金监管，提高资金使用效益和管理水平。";
    assert_eq!(
        clean(raw),
        "#### 加强组织领导\n各单位要高度重视，成立工作专班，明确责任分工，确保各项任务落到实处。\n\n\
         #### 强化经费保障\n财政部门要统筹安排专项资金，加强资金监管，提高资金使用效益和管理水平。"
    );
}

#[test]
fn colon_items_with_short_bodies_stay_a_list() {
    let raw = "1.会议时间：5月10日上午9时。\n\n2.会议地点：市政府3楼会议室。";
    assert_eq!(
        clean(raw),
        "1. 会议时间：5月10日上午9时。\n2. 会议地点：市政府3楼会议室。"
    );
}

#[test]
fn sub_items_make_their_parent_a_heading() {
    let raw = "1.检查内容\n\n（1）制度建设情况；\n\n（2）台账管理情况。\n\n2.检查方式\n\n采取实地查看方式。";
    assert_eq!(
        clean(raw),
        "#### 检查内容\n\n1. 制度建设情况；\n2. 台账管理情况。\n\n#### 检查方式\n\n采取实地查看方式。"
    );
}

#[test]
fn word_auto_numbering_labels_map_to_levels() {
    let raw = "- 1、 总体要求\n\n正文。\n\n- （1） 指导思想\n\n正文。\n\n\
               1\\. 排查隐患\n\n- （1） 制度建设\n- （2） 台账管理";
    // `1.排查隐患` 下紧跟纯干条 `（1）`（中间没有正文段）按多级列表统一：
    // 一级 `1. ` 独立编号、二级缩进子项成文时走段内编号。
    assert_eq!(
        clean(raw),
        "## 总体要求\n\n正文。\n\n### 指导思想\n\n正文。\n\n\
         1. 排查隐患\n  1. 制度建设\n  2. 台账管理"
    );
}

#[test]
fn styled_headings_are_relevelled_by_their_numbering() {
    let raw = "# 关于做好防汛工作的通知\n\n# 一、总体要求\n\n正文。\n\n## （一）指导思想\n\n正文。";
    assert_eq!(
        clean(raw),
        "# 关于做好防汛工作的通知\n\n## 总体要求\n\n正文。\n\n### 指导思想\n\n正文。"
    );
}

#[test]
fn document_title_is_detected_and_joined() {
    let raw = "关于做好2026年防汛工作\n\n的通知\n\n各区县人民政府：\n\n一、总体要求";
    assert_eq!(
        clean(raw),
        "# 关于做好2026年防汛工作的通知\n\n各区县人民政府：\n\n## 总体要求"
    );
    let off = restructure(
        "关于做好防汛工作的通知\n\n正文。",
        &Options {
            detect_title: false,
            ..Default::default()
        },
    );
    assert_eq!(off, "关于做好防汛工作的通知\n\n正文。");
}

#[test]
fn attachment_label_becomes_marker() {
    let raw = "正文。\n\n附件1\n\n2026年防汛物资清单\n\n一、物资种类\n\n正文。";
    assert_eq!(
        clean(raw),
        "正文。\n\n<!-- [附件] -->\n\n# 2026年防汛物资清单\n\n## 物资种类\n\n正文。"
    );
}

#[test]
fn enumerations_and_decimals_are_not_numbering() {
    for raw in [
        "一、二季度全市经济运行平稳。",
        "2、3月份降水偏多。",
        "1.5亿元资金已下达。",
        "1.1倍增长。",
        "2.3万元支出。",
        // 孤立的点分编号不认：没有第二处，谈不上体系。
        "3.2.1 技术路线",
    ] {
        assert_eq!(clean(raw), raw, "{raw}");
    }
}

/// 认错点分编号会把数字删掉，这几种都得原样留着。
#[test]
fn dates_and_quantities_are_not_dotted_numbering() {
    for raw in [
        // 日期：只在一个顶层号下，顶层又不是 1。
        "10.1 国庆假期安排如下。\n\n10.2 恢复正常上班。",
        // 跳号不算衔接：1.2→1.5 只是两个数。
        "1.2 个百分点的增长来自消费。\n\n1.5 个百分点来自投资。",
        // 上级没有着落：从 3.2 起的片段（也可能是数量），不认。
        "3.2 万人次参加活动。\n\n3.3 万人次参加培训。",
    ] {
        assert_eq!(clean(raw), raw, "{raw}");
    }
    // 有顶层编号行兜底时，从中间开始的点分编号照样认。
    assert_eq!(
        clean("3 下步打算\n\n3.2 加强统筹\n\n3.3 强化保障"),
        "## 下步打算\n\n### 加强统筹\n\n### 强化保障"
    );
}

#[test]
fn dotted_numbering_scheme_sets_levels_and_strips_numbers() {
    let raw = "1 总体要求\n\n正文。\n\n1.1 指导思想\n\n正文。\n\n\
               1.1.1 基本原则\n\n正文。\n\n1.2 工作目标\n\n正文。\n\n\
               2 主要任务\n\n正文。\n\n2.1 排查隐患\n\n正文。";
    assert_eq!(
        clean(raw),
        "## 总体要求\n\n正文。\n\n### 指导思想\n\n正文。\n\n\
         #### 基本原则\n\n正文。\n\n### 工作目标\n\n正文。\n\n\
         ## 主要任务\n\n正文。\n\n### 排查隐患\n\n正文。"
    );
    // 点分方案下标题同样拆「标题。正文」，编号由程序重编。
    assert_eq!(
        clean("1.1 加强组织领导。各单位要高度重视，明确责任分工。\n\n1.2 强化督导检查。"),
        "### 加强组织领导\n各单位要高度重视，明确责任分工。\n\n### 强化督导检查"
    );
}

#[test]
fn roman_and_letter_numbering_follow_their_levels() {
    // 全角罗马数字是最浅一层，与「第X章」同级。
    assert_eq!(
        clean("Ⅰ、总体要求\n\n正文。\n\nⅡ、主要任务\n\n正文。"),
        "## 总体要求\n\n正文。\n\n## 主要任务\n\n正文。"
    );
    // ASCII 罗马数字要成组出现才认。
    assert_eq!(
        clean("I. 总体要求\n\n正文。\n\nII. 主要任务\n\n正文。"),
        "## 总体要求\n\n正文。\n\n## 主要任务\n\n正文。"
    );
    let lone = "I. 这是一句英文。";
    assert_eq!(clean(lone), lone);
    // 字母编号在第六层，压不进 `#####` 就当列表。
    assert_eq!(
        clean("A. 制度建设\n\nB. 台账管理"),
        "1. 制度建设\n2. 台账管理"
    );
    // 只有 `A.` 一行也不认（要成组）。
    let lone = "A. 一家单位的情况。";
    assert_eq!(clean(lone), lone);
}

#[test]
fn inline_enumeration_recognizes_diyi_and_shouxian() {
    assert_eq!(
        clean(
            "会议强调，第一，加强组织领导，明确责任分工；\
             第二，强化督导检查，确保任务落实；第三，严格考核问责，倒逼工作落地。"
        ),
        "会议强调，\n\n**第一**，加强组织领导，明确责任分工；\n\n\
         **第二**，强化督导检查，确保任务落实；\n\n\
         **第三**，严格考核问责，倒逼工作落地。"
    );
    assert_eq!(
        clean("会议要求，首先，压实责任；其次，加强督导；最后，严格问责。"),
        "会议要求，\n\n**首先**，压实责任；\n\n**其次**，加强督导；\n\n\
         **最后**，严格问责。"
    );
    // 单独的「最后，」与「第一条」「第一章」都不拆段。
    let alone = "最后，请各单位抓好落实。";
    assert_eq!(clean(alone), alone);
    assert_eq!(
        clean("第一条　为规范管理，制定本办法。"),
        "**第一条**　为规范管理，制定本办法。"
    );
}

#[test]
fn number_jumps_are_reported() {
    let (markdown, report) = restructure_with_report(
        "一、总体要求\n\n正文。\n\n三、主要任务\n\n正文。",
        &Options::import(true, false),
    );
    assert_eq!(markdown, "## 总体要求\n\n正文。\n\n## 主要任务\n\n正文。");
    assert_eq!(
        report.jumps().to_vec(),
        [NumberJump {
            from: "一、".into(),
            to: "三、".into()
        }]
    );

    // 点分编号只在同一个父前缀下比。
    let (_, report) = restructure_with_report(
        "1.1 背景\n\n正文。\n\n1.2 现状\n\n正文。\n\n1.4 方法\n\n正文。",
        &Options::import(false, false),
    );
    assert_eq!(
        report.jumps().to_vec(),
        [NumberJump {
            from: "1.2".into(),
            to: "1.4".into()
        }]
    );

    // 顺着写的没有跳号。
    let (_, report) = restructure_with_report(
        "一、总体要求\n\n正文。\n\n二、主要任务\n\n正文。",
        &Options::import(true, false),
    );
    assert!(report.jumps().is_empty(), "{:?}", report.jumps());
}

#[test]
fn bold_lead_run_is_the_title() {
    let raw = "**（一）坚持问题导向，突出工作重点。**各地要聚焦薄弱环节。";
    assert_eq!(
        clean(raw),
        "### 坚持问题导向，突出工作重点\n各地要聚焦薄弱环节。"
    );
}

#[test]
fn soft_return_separates_title_from_body() {
    let raw = "一、总体要求\\\n坚持稳中求进工作总基调。";
    assert_eq!(clean(raw), "## 总体要求\n坚持稳中求进工作总基调。");
}

#[test]
fn tables_code_and_markers_are_untouched() {
    let raw = "| 1. 序号 | 名称 |\n| --- | --- |\n| 1 | 甲 |\n\n```\n一、不是标题\n```\n\n<!-- [附件] -->";
    assert_eq!(clean(raw), raw);
}

#[test]
fn plain_text_lines_are_paragraphs() {
    let raw = "关于开展安全检查的通知\n各单位：\n一、检查范围\n全市所有生产经营单位。";
    let cleaned = restructure(raw, &Options::import(true, true));
    assert_eq!(
        cleaned,
        "# 关于开展安全检查的通知\n\n各单位：\n\n## 检查范围\n\n全市所有生产经营单位。"
    );
}

#[test]
fn circled_items_are_always_a_list() {
    let raw = "检查内容包括：\n\n①制度建设；\n\n②台账管理。";
    assert_eq!(clean(raw), "检查内容包括：\n\n1. 制度建设；\n2. 台账管理。");
}

/// 清洗的产物要能被起草页解析器读成预期的块：标题、列表、段落。
#[test]
fn output_parses_as_expected_blocks() {
    use crate::export::{MarkdownBlock, parse_markdown};
    let cleaned = clean(
        "一、总体要求\n\n（一）加强组织领导。各单位要高度重视。\n\n\
         请报送以下材料：\n\n1.工作总结；\n\n2.统计报表。",
    );
    let blocks = parse_markdown(&cleaned);
    let headings = blocks
        .iter()
        .filter(|block| matches!(block, MarkdownBlock::Heading(..)))
        .count();
    let items = blocks
        .iter()
        .filter(|block| matches!(block, MarkdownBlock::OrderedListItem { .. }))
        .count();
    assert_eq!((headings, items), (2, 2), "{cleaned}\n{blocks:#?}");
}

#[test]
fn inline_enumeration_splits_and_bolds_each_lead() {
    let raw = "会议强调，一是加强组织领导，明确责任分工；二是强化督导检查，确保任务落实；\
               三是严格考核问责，倒逼工作落地。";
    assert_eq!(
        clean(raw),
        "会议强调，\n\n**一是加强组织领导**，明确责任分工；\n\n\
         **二是强化督导检查**，确保任务落实；\n\n\
         **三是严格考核问责**，倒逼工作落地。"
    );
}

#[test]
fn unnumbered_short_heading_is_bolded() {
    let raw = "一、总体要求\n\n各单位要高度重视，明确责任分工，确保各项任务落到实处。\n\n\
               工作目标\n\n到2027年基本建成，重点领域和关键环节取得实质性进展，形成一批可复制可推广的经验做法。";
    assert_eq!(
        clean(raw),
        "## 总体要求\n\n各单位要高度重视，明确责任分工，确保各项任务落到实处。\n\n\
         **工作目标**\n\n到2027年基本建成，重点领域和关键环节取得实质性进展，形成一批可复制可推广的经验做法。"
    );
}

#[test]
fn article_labels_are_bolded_not_promoted() {
    let raw = "第一条　为规范管理，制定本办法。\n\n第二条　本办法适用于本单位。";
    assert_eq!(
        clean(raw),
        "**第一条**　为规范管理，制定本办法。\n\n**第二条**　本办法适用于本单位。"
    );
}

#[test]
fn layout_head_and_tail_are_stripped() {
    let raw = "000123\n\n秘密★1年\n\n××市人民政府文件\n\n\
               ×政发〔2026〕12号\n\n签发人：张三\n\n\
               关于做好防汛工作的通知\n\n各区县人民政府：\n\n正文。\n\n\
               ××市人民政府办公室\n\n2026年5月10日\n\n\
               抄送：市委办公室。\n\n××市人民政府办公室　2026年5月10日印发";
    assert_eq!(
        clean(raw),
        "# 关于做好防汛工作的通知\n\n各区县人民政府：\n\n正文。"
    );
}

#[test]
fn chapter_headings_are_recognized() {
    let raw = "第一章 总则\n\n正文。\n\n一、总体要求\n\n正文。";
    assert_eq!(clean(raw), "## 总则\n\n正文。\n\n### 总体要求\n\n正文。");
}

#[test]
fn full_width_digits_and_half_paren_numbering_are_recognized() {
    assert_eq!(
        parse_prefix("１．总体要求", false, Numbering::default()).map(|prefix| prefix.level),
        Some(3)
    );
    assert_eq!(
        parse_prefix("1)具体事项", false, Numbering::default()).map(|prefix| prefix.level),
        Some(4)
    );
    assert_eq!(
        parse_prefix("第一章　总则", false, Numbering::default()).map(|prefix| prefix.level),
        Some(0)
    );
    assert!(parse_prefix("第一条　为规范管理", false, Numbering::default()).is_none());
}

#[test]
fn skipped_third_level_is_compressed_under_its_parent() {
    let raw = "一、总体要求\n\n正文。\n\n1.具体任务\n\n正文。";
    assert_eq!(
        clean(raw),
        "## 总体要求\n\n正文。\n\n### 具体任务\n\n正文。"
    );
}

#[test]
fn same_line_attachment_and_title_suffix_are_handled() {
    let raw = "关于做好防汛工作的通知\n\n（征求意见稿）\n\n正文。\n\n\
               附件1：2026年防汛物资清单\n\n一、物资种类\n\n正文。";
    assert_eq!(
        clean(raw),
        "# 关于做好防汛工作的通知（征求意见稿）\n\n正文。\n\n\
         <!-- [附件] -->\n\n# 2026年防汛物资清单\n\n## 物资种类\n\n正文。"
    );
}

#[test]
fn attachment_description_line_is_dropped_when_content_follows() {
    let raw = "正文。\n\n附件：1.物资清单 2.责任分工\n\n附件1\n\n物资清单\n\n内容。";
    assert_eq!(
        clean(raw),
        "正文。\n\n<!-- [附件] -->\n\n# 物资清单\n\n内容。"
    );
}

#[test]
fn ribbon_restructure_keeps_title_and_layout() {
    // 对已有稿子做结构整理：不认标题、不剥版头版记、不拆段内枚举。
    let raw = "关于做好防汛工作的通知\n\n一、总体要求\n\n一是加强领导；二是强化督导。";
    assert_eq!(
        restructure(raw, &Options::restructure_only()),
        "关于做好防汛工作的通知\n\n## 总体要求\n\n一是加强领导；二是强化督导。"
    );
}

// ---------------------------------------------------------------- 多级统一与段内编号

use crate::export::{MarkdownBlock, parse_markdown};

fn clean_keep_all(markdown: &str) -> String {
    restructure(markdown, &Options::restructure_only())
}

fn ordered_items(markdown: &str) -> Vec<(usize, String)> {
    parse_markdown(markdown)
        .into_iter()
        .filter_map(|block| match block {
            MarkdownBlock::OrderedListItem { number, text, .. } => Some((number, text)),
            _ => None,
        })
        .collect()
}

#[test]
fn independent_and_inline_multilevel_converge_to_identical_markdown() {
    let independent = "具体安排如下：\n\n（1）动员部署：\n①制定方案；\n②宣传发动。\n（2）全面实施：\n①集中攻坚；\n②验收总结。";
    let inline =
        "具体安排如下：（1）动员部署：①制定方案；②宣传发动。（2）全面实施：①集中攻坚；②验收总结。";
    let expected_md = "具体安排如下：\n\n\
                       1. 动员部署：\n  1. 制定方案；\n  2. 宣传发动。\n\
                       2. 全面实施：\n  1. 集中攻坚；\n  2. 验收总结。";
    assert_eq!(clean(independent), expected_md);
    assert_eq!(clean(inline), expected_md);
    // 段内多级与独立多级成文解析完全一致：一级独立列表项，二级 ①② 接在父项里。
    for source in [independent, inline] {
        let blocks = parse_markdown(&clean(source));
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, MarkdownBlock::Paragraph(p) if p == "具体安排如下：")),
            "{blocks:#?}"
        );
        let items = ordered_items(&clean(source));
        assert_eq!(items.len(), 2, "{items:#?}");
        assert_eq!(items[0].0, 1);
        assert!(
            items[0].1.contains("①制定方案；②宣传发动"),
            "{}",
            items[0].1
        );
        assert!(
            items[1].1.contains("①集中攻坚；②验收总结"),
            "{}",
            items[1].1
        );
    }
}

#[test]
fn independent_multilevel_combinations_pair_shallowest_two_levels() {
    // `1.` + `（1）`
    let a = "1.制定方案\n（1）明确分工\n（2）落实责任\n2.宣传发动\n（1）集中宣讲";
    assert_eq!(
        clean_keep_all(a),
        "1. 制定方案\n  1. 明确分工\n  2. 落实责任\n2. 宣传发动\n  1. 集中宣讲"
    );
    // `1.` + `①`
    let b = "1.制定方案\n①明确分工\n②落实责任\n2.宣传发动";
    assert_eq!(
        clean_keep_all(b),
        "1. 制定方案\n  1. 明确分工\n  2. 落实责任\n2. 宣传发动"
    );
    // `（1）` + `①`：父项原本就是列表级编号时不再硬升标题，二级接成段内 ①②。
    let c = "（1）制定方案\n①明确分工\n②落实责任\n（2）宣传发动";
    let cleaned = clean_keep_all(c);
    assert_eq!(
        cleaned,
        "1. 制定方案\n  1. 明确分工\n  2. 落实责任\n2. 宣传发动"
    );
    let items = ordered_items(&cleaned);
    assert_eq!(items.len(), 2);
    assert!(items[0].1.contains("①明确分工②落实责任"), "{}", items[0].1);

    // 跳号的原文序号由程序按 1 起连续重编。
    assert_eq!(clean_keep_all("2.甲\n\n3.乙"), "1. 甲\n2. 乙");
    // 单级 `①` 独立段落仍是独立列表。
    let solo_circled = clean_keep_all("检查内容包括：\n\n①制度建设；\n\n②台账管理。");
    assert_eq!(
        solo_circled,
        "检查内容包括：\n\n1. 制度建设；\n2. 台账管理。"
    );
    assert_eq!(ordered_items(&solo_circled).len(), 2);
}

#[test]
fn multilevel_third_tier_folds_into_child_without_losing_text() {
    let raw = "1.父项\n（1）子项\n①小点一；\n②小点二。";
    let cleaned = clean_keep_all(raw);
    let lines: Vec<&str> = cleaned.lines().collect();
    assert_eq!(lines.len(), 2, "{cleaned}");
    assert_eq!(lines[0], "1. 父项");
    assert!(lines[1].starts_with("  1. "), "{lines:#?}");
    assert!(
        lines[1].contains("子项") && lines[1].contains("①小点一") && lines[1].contains("小点二"),
        "{lines:#?}"
    );
}

#[test]
fn inline_multilevel_without_parent_lead_does_not_make_empty_shell() {
    let raw = "安排：（1）①制定方案；②宣传发动。（2）组织实施：①集中办公；②每日调度。";
    let cleaned = clean_keep_all(raw);
    let items = ordered_items(&cleaned);
    assert_eq!(items.len(), 2, "{cleaned}\n{items:#?}");
    // 第一个父项没有引子：不产空壳父项，原圈号字样保留在该父项文字里。
    assert!(
        items[0].1.contains("①制定方案") && items[0].1.contains("②宣传发动"),
        "{}",
        items[0].1
    );
    assert!(
        items[1].1.contains("①集中办公") && items[1].1.contains("②每日调度"),
        "{}",
        items[1].1
    );
}

#[test]
fn inline_single_level_follows_plan_a_for_lead_and_standalone() {
    // 有引子：引子下一行直接接列表（不空行），成文合并成一个带 ①②③ 的自然段。
    let with_lead = "具体要求如下：①制定方案，明确分工；②落实责任，限时办结。";
    let cleaned = clean(with_lead);
    assert_eq!(
        cleaned,
        "具体要求如下：\n1. 制定方案，明确分工；\n2. 落实责任，限时办结。"
    );
    let blocks = parse_markdown(&cleaned);
    assert_eq!(blocks.len(), 1, "{blocks:#?}");
    let MarkdownBlock::Paragraph(text) = &blocks[0] else {
        panic!("expected merged paragraph, got {blocks:#?}");
    };
    assert!(
        text.contains("具体要求如下：") && text.contains("①制定方案") && text.contains("②落实责任"),
        "{text}"
    );

    // 段首直接起编号（无引子）：独立列表，前后空行，不并进上一段。
    let standalone = "上一段已经收尾。\n\n①制定方案；②落实责任。";
    let cleaned = clean(standalone);
    assert_eq!(cleaned, "上一段已经收尾。\n\n1. 制定方案；\n2. 落实责任。");
    let items = ordered_items(&cleaned);
    assert_eq!(items.len(), 2, "{items:#?}");

    // 括号数字与 `1)`：半角、全角、混用、全角数字都认成同一族。
    for (raw, lead) in [
        ("要求：(1)制定方案；(2)落实责任。", true),
        ("要求：（１）制定方案；（２）落实责任。", true),
        ("要求：(1）制定方案；（2)落实责任。", true),
        ("要求：1)制定方案；2）落实责任。", true),
        ("①制定方案；②落实责任。", false),
    ] {
        let cleaned = clean_keep_all(raw);
        if lead {
            assert!(
                cleaned.starts_with("要求：\n1. 制定方案；\n2. 落实责任。"),
                "{raw} -> {cleaned}"
            );
        } else {
            assert_eq!(cleaned, "1. 制定方案；\n2. 落实责任。");
        }
    }
    // 不从 1 起但严格连号（②③④）也认。
    assert_eq!(
        clean_keep_all("要求：②甲；③乙；④丙。"),
        "要求：\n1. 甲；\n2. 乙；\n3. 丙。"
    );
}

#[test]
fn inline_number_anti_false_positives_leave_text_untouched() {
    let cases = [
        "详见（1）执行，第（2）项不再适用。",
        "按照（1）的口径填报，公式（2）同理。",
        "只有（1）这一处编号出现在段中间，别处没有。",
        "今年任务重：①牵头抓总。",
        "年份标注为（2024），另一处写（2025）。",
        "进展如下：①甲已落实，③乙仍在推进。",
        "进展如下：（1）甲已完成；（3）丙未完成；（4）丁未启动。",
        "进展如下：（1）甲；（2）乙；（4）丙。",
        "顺序如下：2)甲先写，1）乙后写。",
        "运行 `①甲；②乙` 与 `（1）甲；（2）乙` 命令。",
        "代入 $（1）+（2）$ 与 $（1）-（2）$ 计算。",
        "[参见](https://example.com/a?x=（1）&y=（2）)说明。",
        "附件：（1）物资清单 （2）责任分工",
        "```\n①甲；②乙。\n```",
        "| ①甲 | ②乙 |\n| --- | --- |",
    ];
    for raw in cases {
        assert_eq!(clean_keep_all(raw), raw, "不应拆的写法被拆了：{raw}");
    }
}

#[test]
fn inline_bold_survives_in_lists_and_heading_bodies_with_balanced_delims() {
    let list_raw = "（1）制定方案，**突出实战**、明确时限。\n（2）加强督导，**压实责任**。";
    let cleaned = clean_keep_all(list_raw);
    assert!(
        cleaned.contains("1. 制定方案，**突出实战**、明确时限。"),
        "{cleaned}"
    );
    assert!(cleaned.contains("2. 加强督导，**压实责任**。"), "{cleaned}");

    let heading = "一、总体要求\n\n（一）加强领导。各单位要**压实责任**。";
    let cleaned = clean(heading);
    assert!(cleaned.contains("**压实责任**"), "{cleaned}");

    // 加粗记号包住编号本身：剥编号后不能留下孤 `**`。
    let bold_marker = "**（1）加粗正文**后续说明。\n（2）普通项。";
    let cleaned = clean_keep_all(bold_marker);
    for line in cleaned.lines() {
        assert_eq!(line.matches("**").count() % 2, 0, "孤 ** 定界符：{line}");
    }
    assert!(cleaned.contains("**加粗正文**"), "{cleaned}");
}

#[test]
fn import_paste_and_clean_options_share_inline_and_multilevel_rules() {
    let raw = "具体安排如下：（1）动员部署：①制定方案；②宣传发动。（2）全面实施：①集中攻坚；②验收总结。\n\n\
               总体要求如下：①统一思想；②压实责任。";
    let a = restructure(raw, &Options::import(true, false));
    let b = restructure(raw, &Options::paste(false, false, false));
    let c = restructure(raw, &Options::restructure_only());
    assert_eq!(a, b);
    assert_eq!(b, c);
}

#[test]
fn indented_same_marker_subitems_render_inline_with_lead() {
    let source = "我们很好：\n1. 不同的任务。\n  1. 田径。\n2. 很好的人生。";
    let rendered = "我们很好：1.不同的任务。①田径。2.很好的人生。";
    for raw in [
        "我们很好：\n1. 不同的任务。\n\t2. 田径。\n2. 很好的人生。",
        "我们很好：\n1. 不同的任务。\n    2. 田径。\n2. 很好的人生。",
        "我们很好：\n1. 不同的任务。\n  2. 田径。\n2. 很好的人生。",
    ] {
        for options in [
            Options::import(true, false),
            Options::restructure_only(),
            Options::paste(true, true, false),
        ] {
            let cleaned = restructure(raw, &options);
            assert_eq!(cleaned, source, "options mismatch on:\n{raw}");
            let blocks = parse_markdown(&cleaned);
            assert_eq!(
                blocks,
                vec![MarkdownBlock::Paragraph(rendered.to_string())],
                "{cleaned}"
            );
        }
    }

    // 引子与列表之间原本空了一行：保持独立列表，不并进引子段。
    let spaced = restructure(
        "我们很好：\n\n1. 不同的任务。\n\t2. 田径。\n2. 很好的人生。",
        &Options::restructure_only(),
    );
    assert!(spaced.starts_with("我们很好：\n\n1. "), "{spaced}");
}

#[test]
fn indented_same_marker_subitems_support_multiple_children_and_bold() {
    let raw = "措施如下：\n1. **加强领导**。\n\t1. 成立专班；\n\t2. 制定方案。\n2. 督导检查。\n\t3. 定期通报。";
    let source = "措施如下：\n1. **加强领导**。\n  1. 成立专班；\n  2. 制定方案。\n2. 督导检查。\n  1. 定期通报。";
    let rendered = "措施如下：1.**加强领导**。①成立专班；②制定方案。2.督导检查。①定期通报。";
    assert_eq!(clean_keep_all(raw), source);
    let blocks = parse_markdown(&clean_keep_all(raw));
    assert_eq!(blocks, vec![MarkdownBlock::Paragraph(rendered.to_string())]);

    // 不同编号族的多级（`1.` 下挂 `（1）`）不受这条规则影响，仍是独立列表+段内子项。
    let diff_tier = "1. 制定方案\n（1）明确分工\n（2）落实责任\n2. 宣传发动";
    assert_eq!(
        clean_keep_all(diff_tier),
        "1. 制定方案\n  1. 明确分工\n  2. 落实责任\n2. 宣传发动"
    );
}
