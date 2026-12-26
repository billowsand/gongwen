//! validator 单元测试。

use super::*;

#[test]
fn validation_issue_converts_to_platform_check_levels() {
    let must = Check::from(ValidationIssue {
        level: IssueLevel::MustFix,
        message: "缺少标题".into(),
    });
    assert_eq!(must.rule, "validator");
    assert_eq!(must.level, PlatformCheckLevel::MustFix);
    let advise = Check::from(ValidationIssue {
        level: IssueLevel::Advisory,
        message: "建议核对日期".into(),
    });
    assert_eq!(advise.level, PlatformCheckLevel::Hint);
}

/// 孤行提示必须带着段落范围回来，审校面板才点得动。
#[test]
fn layout_notes_carry_the_paragraph_span() {
    // 首行缩进 2 字后排 26 字，其后每行 28 字；凑到 26+28+1 个字位末行只剩一个。
    let filler: String = "工作要点部署要求经研究决定开展检查评估现将有关事项通知如下请各单位遵照执行并及时反馈情况我们将根据反馈意见完善制度"
            .chars()
            .take(54)
            .collect();
    assert_eq!(filler.chars().count(), 54, "构造的段落长度要精确");
    let markdown = format!("# 标题\n\n短段落。\n\n{filler}。\n");
    let notes = estimate_layout_notes(&markdown);
    assert_eq!(notes.len(), 1, "只有末行挂字的那段该报：{notes:?}");
    let span = notes[0].span.clone().expect("提示要带上定位范围");
    assert_eq!(&markdown[span], format!("{filler}。"));
    assert!(notes[0].message.contains("第 5 行"));
}
use crate::models::{CorrespondenceScope, VocabularyCategory, VocabularyEntry};

fn rules() -> SecurityRules {
    SecurityRules::default()
}

#[test]
fn flags_alias_and_missing_letter_metadata() {
    let input = DraftInput::default();
    let vocabulary = vec![VocabularyEntry {
        category: VocabularyCategory::Unit,
        canonical: "某某省教育厅".into(),
        aliases: vec!["省教育厅".into()],
        note: String::new(),
        phone: String::new(),
        ..Default::default()
    }];
    let warnings = validate(
        &input,
        "# 标题\n\n省教育厅拟开展有关工作。",
        &vocabulary,
        &rules(),
    );
    assert!(warnings.iter().any(|w| w.contains("某某省教育厅")));
    assert!(warnings.iter().any(|w| w.contains("主送单位")));
}

#[test]
fn phone_notice_requires_only_issuing_and_recipient_metadata() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::PhoneNotice;
    let missing = validate(&input, "# 电话通知\n\n正文。", &[], &rules());
    assert!(
        missing
            .iter()
            .any(|warning| warning.contains("缺少发文单位"))
    );
    assert!(
        missing
            .iter()
            .any(|warning| warning.contains("缺少主送单位"))
    );

    input.profile.issuing_unit = "某单位".into();
    input.profile.recipient = "某部门".into();
    input.profile.contact_person = "不应校验的隐藏联系人".into();
    let warnings = validate(&input, "# 电话通知\n\n正文。", &[], &rules());
    assert!(!warnings.iter().any(|warning| warning.contains("联系电话")));
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("缺少发文单位"))
    );
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("缺少主送单位"))
    );
}

#[test]
fn red_head_approval_requires_independent_parties_and_paired_contacts() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::RedHeadApproval;
    input.profile.kind = TemplateKind::RedHeadApproval;
    input.profile.document_year = "2026".into();
    input.profile.document_number = "12".into();
    let missing = validate(&input, "# 呈批标题\n\n正文。", &[], &rules());
    for required in [
        "缺少发文单位",
        "缺少呈报领导",
        "缺少落款单位",
        "至少需要一条承办",
    ] {
        assert!(
            missing.iter().any(|warning| warning.contains(required)),
            "缺少校验：{required}，实际为 {missing:?}"
        );
    }

    input.profile.issuing_unit = "发文单位".into();
    input.profile.reporting_leaders = "张三".into();
    input.profile.signing_unit = "落款单位".into();
    input.profile.joint_responsible_units = "承办甲、承办乙".into();
    input.profile.joint_contacts = vec![
        crate::models::JointContact {
            unit: "承办甲".into(),
            name: "李四".into(),
            phone: "010-1".into(),
        },
        crate::models::JointContact {
            unit: "承办乙".into(),
            name: "王五".into(),
            phone: "010-2".into(),
        },
    ];
    let valid = validate(
        &input,
        "# 呈批标题\n\n现将有关情况呈报如下。妥否，请指示。",
        &[],
        &rules(),
    );
    assert!(
        !valid
            .iter()
            .any(|warning| warning.contains("红头呈批件缺少")
                || warning.contains("至少需要一条承办")
                || warning.contains("缺少联系电话")),
        "{valid:?}"
    );

    // 承办条目有硬上限：界面已封顶，旧稿件超限时要提示（首页承办区放不下）。
    input.profile.joint_contacts = (0..crate::models::RED_APPROVAL_MAX_RESPONSIBLE + 1)
        .map(|index| crate::models::JointContact {
            unit: format!("承办{index}处"),
            name: "李四".into(),
            phone: "010-1".into(),
        })
        .collect();
    let pairs = input
        .profile
        .joint_contacts
        .iter()
        .map(|contact| crate::models::JointResponsibleEntry {
            unit: contact.unit.clone(),
            name: contact.name.clone(),
            phone: contact.phone.clone(),
        })
        .collect::<Vec<_>>();
    crate::models::sync_joint_responsible(&mut input.profile, &pairs);
    let over = validate(&input, "# 呈批标题\n\n妥否，请指示。", &[], &rules());
    assert!(
        over.iter().any(|warning| warning.contains("承办信息最多")),
        "超过上限应提示：{over:?}"
    );
}

#[test]
fn joint_mode_one_requires_two_units_main_unit_and_contact_phones() {
    let mut input = DraftInput::default();
    input.profile.joint_issuance_mode = JointIssuanceMode::Mode1;
    input.profile.joint_issuing_units = "甲单位".into();
    input.profile.main_issuing_unit = "乙单位".into();
    input.profile.recipient = "收文单位".into();
    input.profile.joint_contacts = vec![crate::models::JointContact {
        unit: "甲单位".into(),
        name: "张三".into(),
        phone: String::new(),
    }];
    let warnings = validate(&input, "# 联合发文函\n\n正文。", &[], &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("至少需要选择两个"))
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("明确一个主发文单位"))
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("缺少联系电话"))
    );

    input.profile.joint_issuing_units = "甲单位、乙单位".into();
    input.profile.main_issuing_unit = "乙单位".into();
    input.profile.joint_contacts[0].phone = "010-12345678".into();
    let valid = validate(&input, "# 联合发文函\n\n正文。", &[], &rules());
    assert!(
        !valid
            .iter()
            .any(|warning| warning.contains("至少需要选择两个"))
    );
    assert!(
        !valid
            .iter()
            .any(|warning| warning.contains("明确一个主发文单位"))
    );
    assert!(!valid.iter().any(|warning| warning.contains("缺少联系电话")));
}

/// 校验提示是给人看的：单位与联系人一律印名称，不能把身份引用摆出来。
/// 提交 cc312be 之后 `@unit:` / `@person:` 一度直接进了提示语。
#[test]
fn contact_and_unit_warnings_use_vocabulary_names() {
    let mut vocabulary = vec![
        VocabularyEntry {
            code: "01".into(),
            canonical: "办公室".into(),
            ..Default::default()
        },
        VocabularyEntry {
            category: VocabularyCategory::Person,
            unit: "01".into(),
            code: "07".into(),
            canonical: "张三".into(),
            phone: "010-1111".into(),
            ..Default::default()
        },
    ];
    crate::units::normalize(&mut vocabulary);
    let unit = vocabulary[0].key();
    let person = vocabulary
        .iter()
        .find(|entry| entry.category == VocabularyCategory::Person)
        .unwrap()
        .key();
    let mut input = DraftInput {
        kind: TemplateKind::OfficialLetter,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::OfficialLetter),
        ..Default::default()
    };
    input.profile.issuing_unit = unit.clone();
    input.profile.recipient = "收文单位".into();
    input.profile.responsible_unit = unit.clone();
    input.profile.contact_person = person;
    input.profile.contact_phone.clear();

    let warnings = validate(&input, "# 函\n\n正文。", &vocabulary, &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("联系人“张三”缺少联系电话")),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().all(|warning| !warning.contains('@')),
        "校验提示泄漏身份引用：{warnings:?}"
    );

    // 同一单位既是发文又是主送：提示里也得是名称。
    input.profile.recipient = unit;
    let warnings = validate(&input, "# 函\n\n正文。", &vocabulary, &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("“办公室”既是发文单位又是主送单位")),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().all(|warning| !warning.contains('@')),
        "校验提示泄漏身份引用：{warnings:?}"
    );
}

#[test]
fn warns_when_copy_numbering_is_on_for_a_kind_without_a_serial_slot() {
    // 切换文种后旧配置可能仍带着这个开关，勾着却不生效，必须说出来。
    let mut input = DraftInput {
        kind: TemplateKind::WhitePaper,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::WhitePaper),
        ..Default::default()
    };
    input.profile.number_copies = true;
    input.profile.signing_unit = "某呈批单位".into();
    let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
    assert!(
        warnings.iter().any(|w| w.contains("份号位")),
        "应当提示份号不生效：{warnings:?}"
    );
}

#[test]
fn an_approval_report_does_not_require_a_request_closing() {
    // 呈批件也可能是报告；报告不要求「妥否，请指示」。
    let mut input = DraftInput {
        kind: TemplateKind::WhitePaper,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::WhitePaper),
        ..Default::default()
    };
    input.profile.reporting_leaders = "张三".into();
    input.profile.signing_unit = "某呈批单位".into();
    let report = validate(
        &input,
        "# 关于某某情况的报告\n\n现将有关情况报告如下。",
        &[],
        &rules(),
    );
    assert!(
        !report.iter().any(|w| w.contains("妥否，请指示")),
        "报告不该被要求请示结语：{report:?}"
    );
    // 自称请示时仍要求。
    let request = validate(
        &input,
        "# 关于某某事项的请示\n\n现将有关情况报告如下。",
        &[],
        &rules(),
    );
    assert!(
        request.iter().any(|w| w.contains("妥否，请指示")),
        "请示缺少结语应提示：{request:?}"
    );
}

#[test]
fn square_bracket_years_are_only_checked_in_document_numbers() {
    let input = DraftInput::default();
    let plain = validate(
        &input,
        "# 关于测试的函\n\n研究引用见[2026]。",
        &[],
        &rules(),
    );
    assert!(!plain.iter().any(|w| w.contains("方括号文号年份")));
    let number = validate(
        &input,
        "# 关于测试的函\n\n依据某办函[2026]012号办理。",
        &[],
        &rules(),
    );
    assert!(number.iter().any(|w| w.contains("方括号文号年份")));
}

#[test]
fn relative_dates_in_a_phone_record_are_not_rewritten() {
    let mut input = DraftInput {
        kind: TemplateKind::PhoneRecord,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::PhoneRecord),
        ..Default::default()
    };
    input.phone_record.institution = "本单位".into();
    let warnings = validate(
        &input,
        "# 电话记录单\n\n对方称明天报送材料。",
        &[],
        &rules(),
    );
    assert!(
        !warnings.iter().any(|w| w.contains("相对日期")),
        "电话记录原话里的相对日期不该改：{warnings:?}"
    );
}

#[test]
fn copy_numbering_on_a_letter_is_silent() {
    let mut input = DraftInput {
        kind: TemplateKind::OfficialLetter,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::OfficialLetter),
        ..Default::default()
    };
    input.profile.number_copies = true;
    let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
    assert!(!warnings.iter().any(|w| w.contains("份号位")));
}

#[test]
fn flags_period_exceeding_security_level() {
    let mut input = DraftInput::default();
    input.profile.security_level = "秘密".into();
    input.profile.security_period = "30年".into();
    let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("不得超过10年")),
        "{warnings:?}"
    );
}

/// 研究报告的附件写法与公文统一：每份附录各写一个附件标识。
#[test]
fn research_appendices_want_one_marker_each() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;
    let crowded = validate(
        &input,
        "## 研究背景\n\n正文。\n\n<!-- [附录] -->\n\n## 调查问卷\n\n问卷。\n\n## 原始数据\n\n数据。\n",
        &[],
        &rules(),
    );
    assert!(
        crowded
            .iter()
            .any(|warning| warning.contains("每份附录前各写一个")),
        "{crowded:?}"
    );

    let separated = validate(
        &input,
        "## 研究背景\n\n正文。\n\n<!-- [附录] -->\n\n## 调查问卷\n\n问卷。\n\n<!-- [附录] -->\n\n## 原始数据\n\n数据。\n",
        &[],
        &rules(),
    );
    assert!(
        !separated.iter().any(|warning| warning.contains("附录")),
        "每份附录各带标识就不该再提示：{separated:?}"
    );
}

#[test]
fn fenced_examples_do_not_satisfy_or_trigger_research_structure_checks() {
    let input = research_input();
    let only_fenced_chapter = validate(
        &input,
        "# 题名\n\n<!-- [正文] -->\n\n正文。\n\n```\n## 示例章\n```\n",
        &[],
        &rules(),
    );
    assert!(
        only_fenced_chapter
            .iter()
            .any(|w| w.contains("研究报告正文缺少")),
        "{only_fenced_chapter:?}"
    );

    let ok = validate(
        &input,
        "# 题名\n\n<!-- [正文] -->\n\n## 研究背景\n\n正文。\n\n<!-- [附录] -->\n\n## 调查问卷\n\n~~~\n<!-- [附录] -->\n## 代码里的二级标题\n~~~\n",
        &[],
        &rules(),
    );
    assert!(
        !ok.iter()
            .any(|w| w.contains("每份附录前各写一个") || w.contains("研究报告正文缺少")),
        "{ok:?}"
    );

    assert!(!body_has_markdown_list("~~~\n- 围栏列表\n~~~\n正文。"));
    assert!(body_has_markdown_list(
        "<!-- [正文] -->\n```\n<!-- [附件] -->\n```\n- 正文列表\n"
    ));
    assert!(body_has_markdown_list(
        "````\n```\n- 仍在外层围栏内\n```\n````\n- 正文列表\n"
    ));
}

fn research_input() -> DraftInput {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;
    input
}

/// 部分标识之后要有 `#`；部分段里的 `#` 不算报告题名。
#[test]
fn research_parts_want_a_heading_and_are_not_report_titles() {
    let input = research_input();
    let good = validate(
        &input,
        "# 某某问题研究报告\n\n<!-- [部分] -->\n\n# 现状分析\n\n## 研究背景\n\n正文。\n\n# 对策建议\n\n## 总体思路\n\n正文。\n",
        &[],
        &rules(),
    );
    assert!(
        !good
            .iter()
            .any(|warning| warning.contains("部分") || warning.contains("报告题名")),
        "{good:?}"
    );
    let empty = validate(
        &input,
        "## 研究背景\n\n正文。\n\n<!-- [部分] -->\n\n## 总体思路\n\n正文。\n",
        &[],
        &rules(),
    );
    assert!(
        empty
            .iter()
            .any(|warning| warning.contains("之后应写“# 部分标题”")),
        "{empty:?}"
    );
}

/// 不编号标记：悬空、挂在题名上、不编号标题带锚点，都要说出来；引到那个
/// 锚点的 `{@id}` 按悬空报。
#[test]
fn research_unnumbered_marker_misuse_is_flagged() {
    let input = research_input();
    let good = validate(
        &input,
        "# 某某问题研究报告\n\n<!-- [不编号] -->\n## 前言\n\n正文。\n\n## 研究背景\n\n正文。\n",
        &[],
        &rules(),
    );
    assert!(
        !good.iter().any(|warning| warning.contains("不编号")),
        "{good:?}"
    );

    let warnings = validate(
        &input,
        concat!(
            "<!-- [不编号] -->\n# 某某问题研究报告\n\n",
            "<!-- [不编号] -->\n## 前言 {#chap:qy}\n\n见{@chap:qy}。\n\n",
            "<!-- [不编号] -->\n正文。\n",
        ),
        &[],
        &rules(),
    );
    for expected in [
        "后面应紧跟一个标题",
        "不能写在报告题名（#）前",
        "锚点 {#chap:qy} 挂在它上面引不出编号",
        "交叉引用 {@chap:qy} 没有对应的锚点",
    ] {
        assert!(
            warnings.iter().any(|warning| warning.contains(expected)),
            "缺 {expected}：{warnings:?}"
        );
    }
}

/// 版本变更记录、参考文献的标题由区段里的首个标题充当，缺了 PDF 里就是无题的。
#[test]
fn an_unnumbered_research_section_without_a_heading_is_flagged() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;
    let warnings = validate(
        &input,
        "## 研究背景\n\n正文。\n\n<!-- [版本变更记录] -->\n\n| 版本 | 日期 |\n| --- | --- |\n| V1.0 | 2026年1月 |\n",
        &[],
        &rules(),
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("“版本变更记录”区段应以")),
        "{warnings:?}"
    );
}

/// 报告标题（#）是合法写法，但整篇只应有一个；附录里的 `#` 是附录自己的
/// 章标题，不计入。
#[test]
fn research_body_allows_one_report_title_but_not_two() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;

    let single = validate(
        &input,
        "# 某某问题研究报告\n\n## 研究背景\n\n正文。\n",
        &[],
        &rules(),
    );
    assert!(
        !single.iter().any(|warning| warning.contains("报告题名")),
        "单个报告题名不该提示：{single:?}"
    );

    let doubled = validate(
        &input,
        "# 某某问题研究报告\n\n## 研究背景\n\n正文。\n\n# 又一个标题\n",
        &[],
        &rules(),
    );
    assert!(
        doubled
            .iter()
            .any(|warning| warning.contains("报告题名（#）整篇只应有一个")),
        "{doubled:?}"
    );

    let in_appendix = validate(
        &input,
        "# 某某问题研究报告\n\n## 研究背景\n\n正文。\n\n<!-- [附录] -->\n\n# 调查问卷\n\n问卷。\n",
        &[],
        &rules(),
    );
    assert!(
        !in_appendix
            .iter()
            .any(|warning| warning.contains("报告题名")),
        "附录里的 # 是附录章标题，不该计入：{in_appendix:?}"
    );
}

/// 封面按文档要素的「文件名称」印，正文 `#` 只是兜底：两处都写了又对不上，
/// 作者改的那一份不会出现在纸上，得先说一声。
#[test]
fn a_report_title_that_differs_from_the_file_name_is_flagged() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;
    input.title_hint = "某某问题研究报告".into();

    let matched = validate(&input, "# 某某问题研究报告\n\n## 研究背景\n", &[], &rules());
    assert!(
        !matched.iter().any(|warning| warning.contains("不一致")),
        "题名与文件名称一致就不该提示：{matched:?}"
    );

    let mismatched = validate(&input, "# 另一个题名\n\n## 研究背景\n", &[], &rules());
    assert!(
        mismatched
            .iter()
            .any(|warning| warning.contains("与文档要素的文件名称")),
        "{mismatched:?}"
    );

    // 正文没写题名是常态（封面自己有），不提示。
    let no_title = validate(&input, "## 研究背景\n\n正文。\n", &[], &rules());
    assert!(
        !no_title.iter().any(|warning| warning.contains("不一致")),
        "{no_title:?}"
    );
}

/// 报告题名不落版面也就没有编号，锚点挂上去引不出号：既要提示改挂，
/// 引到它的 `{@id}` 也得按悬空报——否则预览印 `??`、校验却说没事。
#[test]
fn an_anchor_on_the_report_title_is_flagged_and_does_not_resolve() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;

    let warnings = validate(
        &input,
        "# 某某问题研究报告 {#chap:t}\n\n## 研究背景\n\n见{@chap:t}。\n",
        &[],
        &rules(),
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("锚点 {#chap:t} 挂在它上面引不出编号")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("交叉引用 {@chap:t} 没有对应的锚点")),
        "题名上的锚点不算数，引它仍是悬空：{warnings:?}"
    );

    // 同一个 id 在章上另有一处定义时，引用解析得了，只剩重复定义的提示。
    let also_on_chapter = validate(
        &input,
        "# 报告 {#chap:t}\n\n## 研究背景 {#chap:t}\n\n见{@chap:t}。\n",
        &[],
        &rules(),
    );
    assert!(
        !also_on_chapter
            .iter()
            .any(|warning| warning.contains("没有对应的锚点")),
        "{also_on_chapter:?}"
    );
    // 题名在交给 mdx 之前就被拿掉了，它和章上的同名锚点不冲突，不报重复。
    assert!(
        research_anchor_notes(
            &input,
            "# 报告 {#chap:t}\n\n## 研究背景 {#chap:t}\n\n见{@chap:t}。\n"
        )
        .is_empty()
    );
}

/// 悬空交叉引用在 PDF 里会印成 `??`，校验要抢在编译前指出来；同一个 id
/// 引用多次只报一次。
#[test]
fn dangling_crossrefs_are_flagged_once_each() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;

    let dangling = validate(
        &input,
        "# 报告\n\n## 研究背景 {#chap:bg}\n\n见{@chap:bg}章与{@chap:nope}节，再引{@chap:nope}。\n",
        &[],
        &rules(),
    );
    let nope: Vec<_> = dangling
        .iter()
        .filter(|warning| warning.contains("{@chap:nope} 没有对应的锚点 {#chap:nope}"))
        .collect();
    assert_eq!(nope.len(), 1, "同一悬空引用只报一次：{dangling:?}");
    assert!(
        !dangling
            .iter()
            .any(|warning| warning.contains("chap:bg} 没有")),
        "有锚点的引用不该报：{dangling:?}"
    );

    let resolved = validate(
        &input,
        "# 报告\n\n## 研究背景 {#chap:bg}\n\n见{@chap:bg}章。\n",
        &[],
        &rules(),
    );
    assert!(
        !resolved
            .iter()
            .any(|warning| warning.contains("没有对应的锚点")),
        "引用都有锚点就不该提示：{resolved:?}"
    );
}

/// 上标引用写在句中、句末标点后面：每处一条，位置盖住“标点 + 引用”；
/// 引号、括号后面的和叙述式 `@key` 不报。
#[test]
fn superscript_citations_after_punctuation_are_located() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;

    let markdown = "# 报告\n\n## 背景\n\n研究表明。[@a]另有，[@b; @c]\
                        规定“原文”[@d]，见文献@a。正确写法[@e]。\n";
    let notes = research_citation_notes(&input, markdown);
    let spans: Vec<&str> = notes
        .iter()
        .map(|note| &markdown[note.span.clone().expect("带位置")])
        .collect();
    assert_eq!(spans, ["。[@a]", "，[@b; @c]"]);
    assert!(
        notes[0].message.contains("按惯例放在标点前，写成“…[@a]。”"),
        "{}",
        notes[0].message
    );
    input.kind = TemplateKind::PlainDocument;
    assert!(research_citation_notes(&input, markdown).is_empty());
}

/// 同一锚点定义多次会让导出 PDF 中止：每处多出来的定义各报一条，带行号和
/// `{#id}` 的位置，第一处不报；也进必改清单。
#[test]
fn duplicate_anchors_are_located_one_note_per_extra_definition() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;

    let markdown = "# 报告\n\n## 研究背景 {#chap:bg}\n\n正文。\n\n\
                        ## 研究方法 {#chap:bg}\n\n![架构](a.png){#chap:bg}\n";
    let notes = research_anchor_notes(&input, markdown);
    let messages: Vec<&str> = notes.iter().map(|note| note.message.as_str()).collect();
    assert_eq!(notes.len(), 2, "{messages:?}");
    assert!(
        messages[0].starts_with("第 7 行的锚点 {#chap:bg} 与第 3 行重复"),
        "{messages:?}"
    );
    assert!(
        messages[1].starts_with("第 9 行的锚点 {#chap:bg} 与第 3 行重复"),
        "{messages:?}"
    );
    for note in &notes {
        let span = note.span.clone().expect("带位置");
        assert_eq!(&markdown[span], "{#chap:bg}");
    }
    assert!(
        mustfix_issues(&input, markdown, &[], &rules())
            .iter()
            .any(|issue| issue.contains("与第 3 行重复")),
    );

    let distinct = "# 报告\n\n## 研究背景 {#chap:bg}\n\n## 研究方法 {#chap:m}\n";
    assert!(research_anchor_notes(&input, distinct).is_empty());
    // 公文没有锚点语法，不查
    assert!(research_anchor_notes(&DraftInput::default(), markdown).is_empty());
}

/// 已导入 .bib 时逐键核对：正文引用的键不在文献库里要指出来，同一缺键
/// 只报一次；没导入 .bib 时走原有的粗粒度提示，不逐键报。
#[test]
fn citation_keys_are_checked_against_the_imported_bib() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;
    input.research.bibliography_content =
        "@article{wang2020, title={A}}\n@book{li2021, title={B}}\n".into();

    let missing = validate(
        &input,
        "# 报告\n\n## 研究背景\n\n综述[@wang2020; @nope]，再引[@nope]。\n",
        &[],
        &rules(),
    );
    let nope: Vec<_> = missing
        .iter()
        .filter(|warning| warning.contains("文献引用 [@nope] 不在已导入的参考文献里"))
        .collect();
    assert_eq!(nope.len(), 1, "同一缺键只报一次：{missing:?}");
    assert!(
        !missing
            .iter()
            .any(|warning| warning.contains("[@wang2020] 不在")),
        "文献库里有的键不该报：{missing:?}"
    );

    let all_known = validate(
        &input,
        "# 报告\n\n## 研究背景\n\n综述[@wang2020; @li2021]。\n",
        &[],
        &rules(),
    );
    assert!(
        !all_known
            .iter()
            .any(|warning| warning.contains("不在已导入的参考文献里")),
        "键都在文献库里就不该提示：{all_known:?}"
    );

    input.research.bibliography_content.clear();
    let no_bib = validate(
        &input,
        "# 报告\n\n## 研究背景\n\n综述[@nope]。\n",
        &[],
        &rules(),
    );
    assert!(
        !no_bib
            .iter()
            .any(|warning| warning.contains("不在已导入的参考文献里")),
        "没导入 .bib 时不逐键报：{no_bib:?}"
    );
    assert!(
        no_bib.iter().any(|warning| warning.contains("尚未导入")),
        "没导入 .bib 的粗粒度提示应保留：{no_bib:?}"
    );
}

/// .bib 有错时 PDF 导不出来，审校要带行号提前说；没错时不提。
#[test]
fn a_broken_bib_is_reported_with_its_line() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::ResearchReport;
    input.profile.kind = TemplateKind::ResearchReport;
    input.research.bibliography_content = "@article{a, title={甲}}
@book{a, title={乙}}
"
    .into();
    let text = "# 报告

## 研究背景

综述[@a]。
";
    let warnings = validate(&input, text, &[], &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.starts_with("参考文献 BibTeX 第 2 行有错")),
        "{warnings:?}"
    );
    input.research.bibliography_content = "@article{a, title={甲}}
"
    .into();
    let warnings = validate(&input, text, &[], &rules());
    assert!(
        !warnings.iter().any(|warning| warning.contains("BibTeX 第")),
        "{warnings:?}"
    );
}

/// 密级是所有文稿类型的必要填报项目：任何文种留空都应提示补填。
#[test]
fn every_kind_requires_security_level() {
    for kind in TemplateKind::ALL {
        let mut input = DraftInput::default();
        input.kind = kind;
        input.profile.kind = kind;
        if kind.is_research() {
            input.research.security.clear();
            input.research.security_years.clear();
        } else {
            input.profile.security_level.clear();
            input.profile.security_period.clear();
        }
        let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
        assert!(
            warnings.iter().any(|warning| warning.contains("缺少密级")),
            "{kind:?} 留空密级应提示补填，实际为 {warnings:?}"
        );
    }
}

/// 默认稿（未显式清空密级）应自带“机密、20年”，不产生缺少密级提示。
#[test]
fn default_draft_carries_confidential_20_years() {
    let input = DraftInput::default();
    let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
    assert!(
        !warnings.iter().any(|warning| warning.contains("缺少密级")),
        "{warnings:?}"
    );
}

#[test]
fn single_letter_checks_issuer_relationship_and_each_contact() {
    let vocabulary = vec![
        VocabularyEntry {
            canonical: "发文局".into(),
            ..Default::default()
        },
        VocabularyEntry {
            canonical: "业务处".into(),
            parent: "发文局".into(),
            ..Default::default()
        },
        VocabularyEntry {
            canonical: "综合科".into(),
            parent: "业务处".into(),
            ..Default::default()
        },
        VocabularyEntry {
            canonical: "协办局".into(),
            ..Default::default()
        },
        VocabularyEntry {
            category: VocabularyCategory::Person,
            canonical: "李四".into(),
            unit: "综合科".into(),
            phone: "010-87654321".into(),
            can_handle_parent_unit: true,
            ..Default::default()
        },
    ];
    let mut input = DraftInput::default();
    input.profile.issuing_unit = "发文局".into();
    input.profile.recipient = "收文局".into();
    input.profile.responsible_unit = "发文局".into();
    input.profile.additional_responsible_contacts = vec![
        crate::models::JointContact {
            unit: "业务处".into(),
            name: "李四".into(),
            phone: "010-87654321".into(),
        },
        crate::models::JointContact {
            unit: "综合科".into(),
            name: "李四".into(),
            phone: String::new(),
        },
        crate::models::JointContact {
            unit: "协办局".into(),
            ..Default::default()
        },
    ];
    let warnings = validate(&input, "# 标题\n\n正文。", &vocabulary, &rules());
    let related = warnings
        .iter()
        .filter(|warning| warning.contains("通常应为发文单位"))
        .collect::<Vec<_>>();
    assert_eq!(related.len(), 1, "{warnings:?}");
    assert!(related[0].contains("第 4 行") && related[0].contains("协办局"));
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("李四”缺少联系电话"))
    );
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("行承办单位“业务处”不一致"))
    );
}

#[test]
fn single_letter_warns_when_responsible_rows_exceed_the_record_limit() {
    let mut input = DraftInput::default();
    input.profile.issuing_unit = "发文局".into();
    input.profile.responsible_unit = "发文局".into();
    input.profile.additional_responsible_contacts = (0..crate::models::MAX_LETTER_RESPONSIBLE_ROWS)
        .map(|index| crate::models::JointContact {
            unit: "发文局".into(),
            name: format!("联系人{index}"),
            phone: "010-12345678".into(),
        })
        .collect();
    let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
    assert!(
        warnings.iter().any(|warning| {
            warning.contains("承办信息最多")
                && warning.contains(&format!(
                    "当前 {} 行",
                    crate::models::MAX_LETTER_RESPONSIBLE_ROWS + 1
                ))
        }),
        "{warnings:?}"
    );
}

#[test]
fn flags_contact_phone_mismatch_and_orphan_phone() {
    let vocabulary = vec![VocabularyEntry {
        category: VocabularyCategory::Person,
        canonical: "张三处长".into(),
        aliases: vec![],
        note: String::new(),
        phone: "010-12345678".into(),
        ..Default::default()
    }];
    let mut input = DraftInput::default();
    input.profile.contact_person = "张三处长".into();
    input.profile.contact_phone = "010-00000000".into();
    let warnings = validate(&input, "# 标题\n\n正文。", &vocabulary, &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("电话不一致") || warning.contains("与当前填写的")),
        "{warnings:?}"
    );

    let mut orphan = DraftInput::default();
    orphan.profile.contact_phone = "010-12345678".into();
    let warnings = validate(&orphan, "# 标题\n\n正文。", &[], &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("没有联系人"))
    );
}

#[test]
fn flags_a_unit_listed_as_both_recipient_and_copy() {
    let mut input = DraftInput::default();
    input.profile.recipient = "某某市教育局、某某市财政局".into();
    input.profile.copies_to = "某某市财政局".into();
    let warnings = validate(&input, "# 标题\n\n正文。", &[], &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("某某市财政局") && warning.contains("只能保留其一")),
        "{warnings:?}"
    );

    let mut clean = DraftInput::default();
    clean.profile.recipient = "某某市教育局".into();
    clean.profile.copies_to = "某某市财政局".into();
    let warnings = validate(&clean, "# 标题\n\n正文。", &[], &rules());
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("只能保留其一"))
    );
}

#[test]
fn flags_an_issuing_unit_that_is_also_a_recipient_or_copy() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::OfficialLetter;
    input.profile.issuing_unit = "甲单位".into();
    input.profile.recipient = "甲单位、乙单位".into();
    input.profile.copies_to = "甲单位".into();
    let warnings = validate(&input, "# 测试函\n\n正文。", &[], &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("既是发文单位又是主送单位")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("既是发文单位又是抄送单位")),
        "{warnings:?}"
    );

    // 三者互不重叠时不应报警。
    input.profile.recipient = "乙单位".into();
    input.profile.copies_to = "丙单位".into();
    let warnings = validate(&input, "# 测试函\n\n正文。", &[], &rules());
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("既是发文单位")),
        "{warnings:?}"
    );
}

#[test]
fn flags_units_outside_the_vocabulary() {
    let vocabulary = vec![VocabularyEntry {
        category: VocabularyCategory::Unit,
        canonical: "某某市教育局".into(),
        aliases: vec![],
        note: String::new(),
        phone: String::new(),
        ..Default::default()
    }];
    let mut input = DraftInput::default();
    input.profile.recipient = "某某市教育局、某某市财政局".into();
    let warnings = validate(&input, "# 标题\n\n正文。", &vocabulary, &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("某某市财政局") && warning.contains("不在标准词库")),
        "{warnings:?}"
    );
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("某某市教育局") && warning.contains("不在标准词库"))
    );
}

#[test]
fn external_letter_warns_and_falls_back_only_for_missing_external_names() {
    let vocabulary = vec![
        VocabularyEntry {
            category: VocabularyCategory::Unit,
            canonical: "甲单位".into(),
            external_name: "甲单位对外名称".into(),
            ..Default::default()
        },
        VocabularyEntry {
            category: VocabularyCategory::Unit,
            canonical: "乙单位".into(),
            ..Default::default()
        },
    ];
    let mut input = DraftInput::default();
    input.profile.issuing_unit = "甲单位".into();
    input.profile.recipient = "乙单位".into();
    input.profile.correspondence_scope = CorrespondenceScope::External;
    let warnings = validate(&input, "# 测试函\n\n正文。", &vocabulary, &rules());
    assert!(warnings.iter().any(|warning| {
        warning.contains("乙单位")
            && warning.contains("未设置外部名称")
            && warning.contains("正常名称代替")
    }));
    assert!(!warnings.iter().any(|warning| {
        warning.contains("甲单位") && warning.contains("未设置外部名称")
    }));

    input.profile.correspondence_scope = CorrespondenceScope::Internal;
    let warnings = validate(&input, "# 测试函\n\n正文。", &vocabulary, &rules());
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("未设置外部名称"))
    );
}

#[test]
fn flags_relative_and_inconsistent_dates() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::MeetingAgenda;
    input.meeting_time = "明天下午2点".into();
    input.profile.meeting_location = "第一会议室".into();
    let warnings = validate(
        &input,
        "# 会议议程\n\n会议定于明天召开，即2026年8月5日（星期四）下午14:30。",
        &[],
        &rules(),
    );
    assert!(warnings.iter().any(|warning| warning.contains("相对日期")));
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("实际为星期三"))
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("混用了时段词"))
    );
}

#[test]
fn accepts_fixed_meeting_agenda_markdown() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::MeetingAgenda;
    input.meeting_time = "2026年8月5日（星期三）14:30".into();
    input.profile.meeting_location = "3C会议室".into();
    input.attendees = "张三同志、项目组成员".into();
    input.profile.security_level = "机密".into();
    input.profile.security_period = "10年".into();
    let markdown = "# 专题研商会议议程\n\n一、时间地点：2026年8月5日（星期三）14:30，3C会议室。\n\n二、参加人员：张三同志、项目组成员。\n\n三、研讨内容：\n\n1. 汇报总体思路；\n2. 研究下一步工作。";

    let warnings = validate(&input, markdown, &[], &rules());
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn attachment_title_does_not_count_as_a_second_document_title() {
    let mut input = DraftInput::default();
    input.profile.issuing_unit = "某单位".into();
    input.profile.recipient = "某部门".into();
    let markdown =
        "# 测试函\n<!-- [正文] -->\n正文。\n<!-- [附件] -->\n# 附件1\n## 统计表\n附件内容。";
    let warnings = validate(&input, markdown, &[], &rules());
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("多个一级标题")),
        "{warnings:?}"
    );
}

#[test]
fn warns_when_attachment_marker_has_no_content() {
    let mut input = DraftInput::default();
    input.profile.issuing_unit = "某单位".into();
    input.profile.recipient = "某部门".into();
    let warnings = validate(&input, "# 测试函\n正文。\n<!-- [附件] -->", &[], &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("没有内容的附件标记")),
        "{warnings:?}"
    );
}

#[test]
fn validates_attachment_label_and_formal_title_structure() {
    let mut input = DraftInput::default();
    input.profile.issuing_unit = "某单位".into();
    input.profile.recipient = "某部门".into();
    let valid = validate(
        &input,
        "# 测试函\n正文。\n<!-- [附件] -->\n# 情况统计表\n附件内容。",
        &[],
        &rules(),
    );
    assert!(
        !valid.iter().any(|warning| warning.contains("附件正式标题")),
        "{valid:?}"
    );

    let invalid = validate(
        &input,
        "# 测试函\n正文。\n<!-- [附件] -->\n## 情况统计表\n附件内容。",
        &[],
        &rules(),
    );
    assert!(
        invalid
            .iter()
            .any(|warning| warning.contains("附件正式标题")),
        "{invalid:?}"
    );
}

#[test]
fn flags_nonstandard_meeting_agenda_markdown() {
    let mut input = DraftInput::default();
    input.kind = TemplateKind::MeetingAgenda;
    input.meeting_time = "2026年8月5日（星期三）14:30".into();
    input.profile.meeting_location = "3C会议室".into();
    input.attendees = "张三同志、项目组成员".into();
    input.profile.security_level = "机密".into();
    input.profile.security_period = "10年".into();
    let markdown = "# 专题会\n\n## 会议时间\n2026年8月5日（星期三）14:30\n\n## 议程\n- 汇报情况";

    let warnings = validate(&input, markdown, &[], &rules());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("缺少固定字段"))
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("不使用二级标题"))
    );
    // 骨架检查已取消：字段、顺序、标点各自报，不再另加一条「未完全符合骨架」。
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("固定 Markdown 骨架"))
    );
}

#[test]
fn mustfix_issues_keep_missing_facts_but_drop_style_advice() {
    let mut input = DraftInput::default();
    input.profile.issuing_unit = "某单位".into();
    input.profile.recipient = "某部门".into();
    input.profile.security_level = "机密".into();
    input.profile.security_period = "10年".into();
    let blockers = mustfix_issues(
        &input,
        "# 关于测试的函\n\n请于【待核实：具体日期】报送材料。",
        &[],
        &rules(),
    );
    assert!(blockers.iter().any(|message| message.contains("待核实")));

    let vocabulary = vec![VocabularyEntry {
        category: VocabularyCategory::Unit,
        canonical: "某某省教育厅".into(),
        aliases: vec!["省教育厅".into()],
        ..Default::default()
    }];
    let blockers = mustfix_issues(
        &input,
        "# 关于测试的函\n\n省教育厅负责办理。",
        &vocabulary,
        &rules(),
    );
    assert!(
        blockers
            .iter()
            .any(|message| message.contains("非规范名称"))
    );

    let blockers = mustfix_issues(
        &input,
        "# 关于测试的函\n\n正文使用项目符号也只是风格建议。",
        &[],
        &rules(),
    );
    assert!(blockers.iter().all(|message| !message.contains("建议")));
}

#[test]
fn restricted_kinds_flag_body_lists_but_allow_attachment_lists() {
    let list_warning = |warnings: &[String]| {
        warnings
            .iter()
            .any(|w| w.contains("正文不宜使用 Markdown 列表"))
    };
    for kind in [
        TemplateKind::MeetingMinutes,
        TemplateKind::WhitePaper,
        TemplateKind::RedHeadApproval,
    ] {
        let input = DraftInput {
            kind,
            profile: crate::models::TemplateProfile::for_kind(kind),
            ..Default::default()
        };
        for item in ["1. 压实责任", "- 压实责任", "* 压实责任"] {
            let body = format!("# 标题\n\n{item}\n");
            assert!(
                list_warning(&validate(&input, &body, &[], &rules())),
                "{kind:?} 正文列表应报警告：{item}"
            );
        }

        // 附件区段允许列表；围栏与表格里的行不误报。
        let attachment_only = "# 标题\n\n正文。\n\n<!-- [附件] -->\n\n# 清单\n\n- 附件项\n1. 附件项\n\n```\n- 代码示例\n1. 代码示例\n```\n\n| 列 |\n| --- |\n";
        assert!(
            !list_warning(&validate(&input, attachment_only, &[], &rules())),
            "{kind:?} 附件区段列表不应报警告"
        );

        // 再回到正文区段后仍要查。
        let resumed =
            "# 标题\n\n<!-- [附件] -->\n\n# 清单\n\n- 附件项\n\n<!-- [正文] -->\n\n1. 正文项\n";
        assert!(
            list_warning(&validate(&input, resumed, &[], &rules())),
            "{kind:?} 切回正文后的列表应报警告"
        );
    }
}

#[test]
fn explicit_levels_do_not_drop_hard_messages_containing_advice_words() {
    // 1. 非规范代字/名称来自动态输入，值里带「建议」二字也不能把硬项猜成软建议。
    let mut input = DraftInput::default();
    input.profile.recipient = "某部门".into();
    input.profile.issuing_unit = "某单位".into();
    let vocabulary = vec![VocabularyEntry {
        category: VocabularyCategory::Unit,
        canonical: "规范单位".into(),
        ..Default::default()
    }];
    input.profile.copies_to = "建议小组".into();
    let blockers = mustfix_issues(&input, "# 标题\n\n正文。", &vocabulary, &rules());
    assert!(
        blockers
            .iter()
            .any(|m| m.contains("建议小组") && m.contains("不在标准词库")),
        "含「建议」的动态字段值属于硬校验问题，必须进 mustfix：{blockers:?}"
    );

    // 2. 保密期限非法写法含「建议」同样是硬项。
    input.profile.security_period = "建议20年".into();
    let blockers = mustfix_issues(&input, "# 标题\n\n正文。", &vocabulary, &rules());
    assert!(
        blockers
            .iter()
            .any(|m| m.contains("保密期限") && m.contains("建议20年")),
        "非法保密期限含「建议」不能被误判为软建议：{blockers:?}"
    );

    // 3. 研究报告重复锚点的 id 含「建议」时，锚点硬错误仍进 mustfix。
    let mut research = DraftInput {
        kind: TemplateKind::ResearchReport,
        title_hint: "报告".into(),
        ..Default::default()
    };
    research.research.institution = "某单位".into();
    research.research.date = "2026年10月".into();
    let md = "## 第一章 {#a建议}\n\n内容。\n\n## 第二章 {#a建议}\n\n内容。";
    let blockers = mustfix_issues(&research, md, &[], &rules());
    assert!(
        blockers
            .iter()
            .any(|m| m.contains("锚点 {#a建议}") && m.contains("重复")),
        "锚点 id 含「建议」不能把重复锚点硬错误滤掉：{blockers:?}"
    );
}

#[test]
fn validate_issues_levels_and_public_outputs_stay_consistent() {
    let mut input = DraftInput {
        kind: TemplateKind::WhitePaper,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::WhitePaper),
        ..Default::default()
    };
    input.profile.signing_unit.clear();
    let md = "# 关于某某情况的报告\n\n- 列表事项\n\n明天报送【待核实：文号】。";
    let issues = validate_issues(&input, md, &[], &rules());
    assert!(issues.iter().any(|i| i.level == IssueLevel::Advisory));
    assert!(issues.iter().any(|i| i.level == IssueLevel::MustFix));

    let all = validate(&input, md, &[], &rules());
    let mut sorted = all.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(all, sorted, "非空正文的 validate 返回排序去重后的消息");

    let mut expected_must: Vec<String> = issues
        .into_iter()
        .filter(|i| i.level == IssueLevel::MustFix)
        .map(|i| i.message)
        .collect();
    expected_must.sort();
    let must = mustfix_issues(&input, md, &[], &rules());
    assert_eq!(
        must, expected_must,
        "mustfix_issues 恰为 MustFix 子集（无锚点时）"
    );
    assert!(must.contains(&"白头件缺少落款单位".to_string()));
}

#[test]
fn meeting_minutes_without_h1_is_not_missing_title_but_multi_h1_still_flagged() {
    let input = DraftInput {
        kind: TemplateKind::MeetingMinutes,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::MeetingMinutes),
        ..Default::default()
    };
    let minutes_tpl = include_str!("../../skills/gongwen-markdown/templates/meeting-minutes.md");
    let no_h1 = validate(&input, minutes_tpl, &[], &rules());
    assert!(
        !no_h1.iter().any(|m| m.contains("缺少一级标题")),
        "纪要可无正文一级标题：{no_h1:?}"
    );
    let no_h1_must = mustfix_issues(&input, "正文没有一级标题。\n\n第二段。", &[], &rules());
    assert!(!no_h1_must.iter().any(|m| m.contains("缺少一级标题")));

    let two_h1 = mustfix_issues(&input, "# 标题一\n\n正文。\n\n# 标题二\n", &[], &rules());
    assert!(
        two_h1.iter().any(|m| m.contains("多个一级标题")),
        "纪要正文多个一级标题仍提示：{two_h1:?}"
    );
    // 其它公文文种仍要求 `# `。
    let plain = DraftInput {
        kind: TemplateKind::OfficialLetter,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::OfficialLetter),
        ..Default::default()
    };
    assert!(
        validate(&plain, "没有标题的正文。", &[], &rules())
            .iter()
            .any(|m| m.contains("缺少一级标题"))
    );
}

#[test]
fn agenda_items_allow_closing_bracket_but_require_punctuation() {
    let mut input = DraftInput {
        kind: TemplateKind::MeetingAgenda,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::MeetingAgenda),
        ..Default::default()
    };
    input.meeting_time = "2026年8月5日14:30".into();
    input.attendees = "张三".into();
    let punct_msg = "会议议程模板要求除最后一项使用句号外，其余议程事项均以分号结尾";

    let bracketed = "# 专题会议议程\n\n一、时间地点：2026年8月5日14:30，3C会议室。\n\n二、参加人员：张三。\n\n三、研讨内容：\n\n1. 【第一项议程；】\n2. 【最后一项。】";
    let warnings = validate(&input, bracketed, &[], &rules());
    assert!(!warnings.iter().any(|m| *m == punct_msg), "{warnings:?}");
    assert!(!mustfix_issues(&input, bracketed, &[], &rules()).contains(&punct_msg.to_string()));

    let tpl = include_str!("../../skills/gongwen-markdown/templates/meeting-agenda.md");
    assert!(!validate(&input, tpl, &[], &rules()).contains(&punct_msg.to_string()));

    let missing_semi = "# 专题会议议程\n\n一、时间地点：某处\n\n二、参加人员：张三\n\n三、研讨内容：\n\n1. 【第一项议程】\n2. 【最后一项。】";
    assert!(mustfix_issues(&input, missing_semi, &[], &rules()).contains(&punct_msg.to_string()));

    let bad_last = "# 专题会议议程\n\n一、时间地点：某处\n\n二、参加人员：张三\n\n三、研讨内容：\n\n1. 第一项；\n2. 【最后一项；】";
    assert!(mustfix_issues(&input, bad_last, &[], &rules()).contains(&punct_msg.to_string()));

    // 固定字段不放宽：`【一、时间地点：】` 不被识别为固定字段行。
    let bracket_field = "# 专题会议议程\n\n【一、时间地点：】某处\n\n二、参加人员：张三\n\n三、研讨内容：\n\n1. 第一项。";
    assert!(
        mustfix_issues(&input, bracket_field, &[], &rules())
            .iter()
            .any(|m| m.contains("缺少固定字段“一、时间地点：”"))
    );
}

#[test]
fn white_paper_missing_signing_unit_is_mustfix() {
    let mut input = DraftInput {
        kind: TemplateKind::WhitePaper,
        profile: crate::models::TemplateProfile::for_kind(TemplateKind::WhitePaper),
        ..Default::default()
    };
    input.profile.reporting_leaders = "张三".into();
    input.profile.signing_unit.clear();
    let md = "# 关于某某情况的报告\n\n现将情况报告如下。";
    assert!(validate(&input, md, &[], &rules()).contains(&"白头件缺少落款单位".to_string()));
    assert!(mustfix_issues(&input, md, &[], &rules()).contains(&"白头件缺少落款单位".to_string()));

    input.profile.signing_unit = "某呈批单位".into();
    assert!(!validate(&input, md, &[], &rules()).contains(&"白头件缺少落款单位".to_string()));
}
