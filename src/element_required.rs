//! 表单就地体检与审校共用的「必填要素」单一事实源。
//!
//! 历史上 `draft_page::form::check_form`（表单每帧进度徽章与字段下红字）手抄
//! `validator::validate_issues` 的判据，注释写着「一一对应」，实际研究报告多算了
//! 隐藏的 `profile.security_level`，审校软提示与表单必填口径也没有集中对照。
//! 这里用纯数据表统一给出字段键、纸面分段、是否已填与两侧文案：
//! - `validator` 按 `hard` 决定 `must` / `advise` 并使用 `issue_message`；
//! - `check_form` 按 `section` 计入分段进度并使用 `form_message`；
//! - 本模块不依赖 egui 与 `draft_page` 的 `FormSection`（纯逻辑层不反向依赖 UI）。

use crate::models::{DraftInput, JointIssuanceMode, TemplateKind, split_units};

/// 对应表单版头 / 主体 / 版记三个分段；由 `draft_page::form` 映射到自己的 `FormSection`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ElementSection {
    Header,
    Body,
    Record,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequiredElement {
    /// `FormCheck::errors` 使用的字段 id（与表单 `field_error` 传入的一致）。
    pub(crate) id: &'static str,
    pub(crate) section: ElementSection,
    pub(crate) filled: bool,
    /// `true`：审校硬提示（`IssueLevel::MustFix`）；`false`：审校软建议
    /// （会议议程三项允许留空由模型从素材提取，但表单进度仍要求人工核对）。
    pub(crate) hard: bool,
    pub(crate) issue_message: &'static str,
    pub(crate) form_message: &'static str,
}

fn filled(value: &str) -> bool {
    !value.trim().is_empty()
}

pub(crate) fn required_elements(input: &DraftInput) -> Vec<RequiredElement> {
    use ElementSection::{Body, Header, Record};

    let profile = &input.profile;
    let mut items = Vec::new();
    let mut push = |id, section, is_filled, hard, issue_message, form_message| {
        items.push(RequiredElement {
            id,
            section,
            filled: is_filled,
            hard,
            issue_message,
            form_message,
        });
    };

    // 研究报告的密级在封面元数据 research.security；通用 profile.security_level
    // 的密级输入框不属于研究报告表单，不能拿它计入必填或进度。
    if !input.kind.is_research() {
        push(
            "security_level",
            Header,
            filled(&profile.security_level),
            true,
            "缺少密级：密级是所有文稿类型的必要填报项目，默认机密、保密期限20年",
            "密级是所有文稿类型的必填项",
        );
    }

    match input.kind {
        TemplateKind::PhoneRecord => {
            for (id, value, label, issue) in [
                (
                    "record_institution",
                    &input.phone_record.institution,
                    "本单位名称",
                    "电话记录单缺少本单位名称",
                ),
                (
                    "record_unit",
                    &input.phone_record.caller_unit,
                    "来电单位",
                    "电话记录单缺少来电单位",
                ),
                (
                    "record_person",
                    &input.phone_record.caller_person,
                    "谈话人",
                    "电话记录单缺少谈话人",
                ),
                (
                    "record_time",
                    &input.phone_record.call_time,
                    "通话时间",
                    "电话记录单缺少通话时间",
                ),
            ] {
                push(id, Body, filled(value), true, issue, label);
            }
        }
        TemplateKind::OfficialLetter => {
            let joint = profile.joint_issuance_mode == JointIssuanceMode::Mode1;
            let issuing = if joint {
                &profile.joint_issuing_units
            } else {
                &profile.issuing_unit
            };
            push(
                "issuing_unit",
                Header,
                filled(issuing),
                true,
                "公函缺少发文单位",
                "公函必须有发文单位",
            );
            if joint {
                let units = split_units(&profile.joint_issuing_units);
                push(
                    "joint_issuing_units_count",
                    Header,
                    units.len() >= 2,
                    true,
                    "联合发文模式1至少需要选择两个发文单位",
                    "联合发文模式1至少需要两个发文单位",
                );
                push(
                    "main_issuing_unit",
                    Header,
                    units
                        .iter()
                        .any(|unit| unit == profile.main_issuing_unit.trim()),
                    true,
                    "联合发文模式1必须从发文单位中明确一个主发文单位",
                    "须从发文单位中指定一个主发文单位",
                );
            }
            push(
                "recipient",
                Body,
                filled(&profile.recipient),
                true,
                "公函缺少主送单位",
                "公函必须有主送单位",
            );
        }
        TemplateKind::PhoneNotice => {
            push(
                "phone_notice_issuing_unit",
                Header,
                filled(&profile.issuing_unit),
                true,
                "电话通知缺少发文单位",
                "电话通知必须有发文单位",
            );
            push(
                "phone_notice_recipient",
                Body,
                filled(&profile.recipient),
                true,
                "电话通知缺少主送单位",
                "电话通知必须有主送单位",
            );
        }
        TemplateKind::PlainDocument => {}
        TemplateKind::MeetingAgenda => {
            push(
                "meeting_time",
                Body,
                filled(&input.meeting_time),
                false,
                "会议时间未单独填写：请确认生成结果确已从素材中正确提取",
                "留空则由模型从素材提取，生成后需人工核对",
            );
            push(
                "meeting_location",
                Body,
                filled(&profile.meeting_location),
                false,
                "会议地点未单独填写：请确认生成结果确已从素材中正确提取",
                "留空则由模型从素材提取，生成后需人工核对",
            );
            push(
                "attendees",
                Body,
                filled(&input.attendees),
                false,
                "参加人员未单独填写：请确认生成结果确已从素材中正确归纳",
                "留空则由模型从素材归纳，生成后需人工核对",
            );
        }
        TemplateKind::MeetingMinutes => {
            push(
                "minutes_issuing_unit",
                Header,
                filled(&profile.issuing_unit),
                true,
                "会议纪要缺少发文单位",
                "会议纪要必须有发文单位",
            );
            push(
                "minutes_attendees",
                Body,
                filled(&input.attendees),
                true,
                "会议纪要缺少出席人员",
                "会议纪要必须列出出席人员",
            );
            push(
                "minutes_printing_unit",
                Record,
                !input.minutes_printing_unit().is_empty(),
                true,
                "会议纪要缺少印发机关",
                "会议纪要必须有印发机关",
            );
            push(
                "minutes_date",
                Record,
                filled(&input.date),
                true,
                "会议纪要缺少印发日期",
                "会议纪要必须有印发日期",
            );
        }
        TemplateKind::WhitePaper => {
            push(
                "reporting_leaders",
                Body,
                filled(&profile.reporting_leaders),
                true,
                "白头件缺少呈报领导",
                "白头件必须有呈报领导",
            );
            push(
                "signing_unit",
                Record,
                filled(&profile.signing_unit),
                true,
                "白头件缺少落款单位",
                "白头件必须有落款单位",
            );
        }
        TemplateKind::RedHeadApproval => {
            push(
                "red_approval_issuing_unit",
                Header,
                filled(&profile.issuing_unit),
                true,
                "红头呈批件缺少发文单位",
                "红头呈批件必须有发文单位",
            );
            push(
                "red_approval_reporting_leaders",
                Body,
                filled(&profile.reporting_leaders),
                true,
                "红头呈批件缺少呈报领导",
                "红头呈批件必须有呈报领导",
            );
            push(
                "red_approval_signing_unit",
                Record,
                filled(&profile.signing_unit),
                true,
                "红头呈批件缺少落款单位",
                "红头呈批件必须有落款单位",
            );
            push(
                "red_approval_responsible",
                Record,
                !crate::models::joint_responsible_entries(profile).is_empty(),
                true,
                "红头呈批件至少需要一条承办单位、联系人和电话",
                "至少需要一条承办单位、联系人和电话",
            );
        }
        TemplateKind::ResearchReport => {
            push(
                "research_security",
                Header,
                filled(&input.research.security),
                true,
                "研究报告缺少密级",
                "研究报告必须填写密级",
            );
            push(
                "research_file_type",
                Header,
                filled(&input.research.file_type),
                true,
                "研究报告缺少文件类型",
                "研究报告必须填写文件类型",
            );
            push(
                "research_title",
                Body,
                filled(&input.title_hint),
                true,
                "研究报告缺少文件名称",
                "研究报告必须填写文件名称",
            );
            push(
                "research_institution",
                Body,
                filled(&input.research.institution),
                true,
                "研究报告缺少撰写单位",
                "研究报告必须填写撰写单位",
            );
            push(
                "research_date",
                Body,
                filled(&input.research.date),
                true,
                "研究报告缺少撰写时间",
                "研究报告必须填写撰写时间",
            );
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SecurityRules;
    use crate::validator::{IssueLevel, validate_issues};

    #[test]
    fn research_security_comes_only_from_cover_metadata() {
        let mut input = DraftInput {
            kind: TemplateKind::ResearchReport,
            title_hint: "年度信息化总结".into(),
            ..Default::default()
        };
        input.profile.security_level.clear();
        input.research.security = "公开".into();
        input.research.file_type = "研究类".into();
        input.research.institution = "某信息中心".into();
        input.research.date = "2026年12月".into();

        let items = required_elements(&input);
        assert!(items.iter().all(|item| item.id != "security_level"));
        assert!(items.iter().all(|item| item.filled));
        let issues = validate_issues(&input, "正文内容", &[], &SecurityRules::default());
        assert!(
            !issues
                .iter()
                .any(|issue| issue.message.contains("密级是所有文稿类型的必要填报项目")),
            "研究报告不应被通用密级必填误伤：{issues:?}"
        );

        input.research.security.clear();
        let issues = validate_issues(&input, "正文内容", &[], &SecurityRules::default());
        assert!(
            issues
                .iter()
                .any(|issue| issue.level == IssueLevel::MustFix
                    && issue.message == "研究报告缺少密级")
        );
    }

    #[test]
    fn every_missing_item_is_reported_by_validator_with_matching_level() {
        let rules = SecurityRules::default();
        for kind in TemplateKind::ALL {
            let input = DraftInput {
                kind,
                ..Default::default()
            };
            let issues = validate_issues(&input, "正文段落。\n\n# 标题", &[], &rules);
            for item in required_elements(&input) {
                if item.filled {
                    continue;
                }
                let expected_level = if item.hard {
                    IssueLevel::MustFix
                } else {
                    IssueLevel::Advisory
                };
                assert!(
                    issues.iter().any(|issue| issue.level == expected_level
                        && issue.message == item.issue_message),
                    "{kind:?} 缺少字段 {}（{}），审校未按对应级别报出：{issues:?}",
                    item.id,
                    item.issue_message
                );
            }
        }
    }

    #[test]
    fn filled_letter_and_joint_letter_have_no_missing_required_items() {
        let mut input = DraftInput {
            kind: TemplateKind::OfficialLetter,
            ..Default::default()
        };
        input.profile.security_level = "机密".into();
        input.profile.issuing_unit = "某厅".into();
        input.profile.recipient = "某局".into();
        assert!(required_elements(&input).iter().all(|item| item.filled));

        input.profile.joint_issuance_mode = JointIssuanceMode::Mode1;
        input.profile.joint_issuing_units = "甲局、乙局".into();
        assert!(
            required_elements(&input)
                .iter()
                .any(|item| item.id == "main_issuing_unit" && !item.filled)
        );
        input.profile.main_issuing_unit = "甲局".into();
        assert!(required_elements(&input).iter().all(|item| item.filled));
    }
}
