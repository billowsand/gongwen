//! 文档要素（表单字段）元数据审校：密级、文号、承办信息与各文种单位代字核对。

use super::*;

pub(super) fn validate_metadata(
    input: &DraftInput,
    vocabulary: &[VocabularyEntry],
    rules: &SecurityRules,
    warnings: &mut IssueList,
) {
    if input.kind.is_research() {
        let metadata = &input.research;
        for (label, value) in [
            ("文件名称", input.title_hint.as_str()),
            ("密级", metadata.security.as_str()),
            ("文件类型", metadata.file_type.as_str()),
            ("撰写单位", metadata.institution.as_str()),
            ("撰写时间", metadata.date.as_str()),
        ] {
            if value.trim().is_empty() {
                warnings.must(format!("研究报告缺少{label}"));
            }
        }
        if !metadata.bibliography_name.trim().is_empty()
            && metadata.bibliography_content.trim().is_empty()
        {
            warnings.must("研究报告参考文献文件为空，请重新导入 BibTeX");
        }
        return;
    }
    let profile = &input.profile;
    let unit_display = crate::units::UnitDisplay::new(vocabulary).for_input(input);
    if let Err(error) = unit_display.ensure_resolved(input) {
        warnings.must(error);
    }
    let vocabulary = if input.profile.vocabulary_snapshot.is_empty() {
        vocabulary
    } else {
        &input.profile.vocabulary_snapshot
    };
    let marking = profile.security_level.trim();
    let level = SecurityLevel::from_marking(marking);
    if marking.is_empty() {
        warnings.must("缺少密级：密级是所有文稿类型的必要填报项目，默认机密、保密期限20年");
    } else if level == SecurityLevel::Unmarked {
        warnings.must(format!(
            "密级“{marking}”不是规范写法，应为内部、秘密、机密或绝密"
        ));
    }
    if let Some(message) = rules.check(level, &profile.security_period) {
        warnings.must(message);
    }
    if profile.special_handling && marking.is_empty() {
        warnings
            .must("已勾选“指人专办”，但未选择密级；密级为空时指人专办不会出现在成稿中".to_string());
    }

    // 份号只有公函的版头有位置放。切换文种后旧配置可能仍带着这个开关，
    // 那样勾着却不生效，必须说出来，别让人以为印出来是编了号的。
    if profile.number_copies && !input.kind.has_copy_numbering() {
        warnings.must(format!(
            "已勾选“逐份编号”，但{}的版头没有份号位，导出仍只有一份且不编号",
            input.kind.label()
        ));
    }

    if input.kind.has_document_number() || input.kind.has_minutes_number() {
        let year = input.document_year();
        if year.len() != 4 || !year.chars().all(|ch| ch.is_ascii_digit()) {
            warnings.must("文号发文年份应填写为四位数字，例如“2026”".to_string());
        }
        let serial = profile.document_number.trim();
        if profile.letter_version == crate::models::LetterVersion::Formal
            && !serial.is_empty()
            && !serial.chars().all(|ch| ch.is_ascii_digit())
        {
            warnings.must("发文序号只能填写数字，不要包含“号”或完整函号".to_string());
        }
    }

    let single_letter = input.kind == TemplateKind::OfficialLetter
        && profile.joint_issuance_mode == JointIssuanceMode::Single;
    let responsible_entries = match input.kind {
        TemplateKind::OfficialLetter if single_letter => profile.single_responsible_rows(),
        TemplateKind::OfficialLetter => profile.letter_responsible_entries(),
        TemplateKind::RedHeadApproval => crate::models::joint_responsible_entries(profile),
        _ => Vec::new(),
    };
    let resolve_unit = |unit: &str| {
        crate::units::identity::resolve(vocabulary, VocabularyCategory::Unit, unit).is_some()
    };
    for (index, entry) in responsible_entries.iter().enumerate() {
        if !entry.has_values() {
            continue;
        }
        let unit = entry.unit.trim();
        let name = entry.name.trim();
        let phone = entry.phone.trim();
        let row = index + 1;
        if unit.is_empty() {
            warnings.must(format!("第 {row} 行承办单位未填写"));
        } else if single_letter
            && resolve_unit(unit)
            && resolve_unit(&profile.issuing_unit)
            && !unit_display.is_unit_or_descendant(unit, &profile.issuing_unit)
        {
            warnings.must(format!(
                "第 {row} 行承办单位“{}”通常应为发文单位或其下级单位，请核对",
                unit_display.full_name(unit)
            ));
        }
        let displayed_name = unit_display.person_name(name);
        if phone.is_empty() && (!name.is_empty() || !single_letter) {
            warnings.must(format!("联系人“{displayed_name}”缺少联系电话"));
        } else if name.is_empty() && !phone.is_empty() {
            warnings.must(format!(
                "第 {row} 行填写了联系电话“{phone}”但没有联系人，二者必须成对填写"
            ));
        }
        if let Some(person) =
            crate::units::identity::resolve(vocabulary, VocabularyCategory::Person, name)
        {
            let contact = crate::platform::doc::contact_of(person);
            let expected = [contact.office.as_str(), contact.mobile.as_str()]
                .into_iter()
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>();
            if !expected.is_empty() && !expected.contains(&phone) {
                warnings.must(format!(
                    "联系人“{displayed_name}”在标准词库中的电话为“{}”，与当前填写的“{phone}”不一致",
                    expected.join(" / ")
                ));
            }
            if !person.unit.trim().is_empty()
                && !unit.is_empty()
                && !unit_display
                    .responsible_people_of(unit)
                    .iter()
                    .any(|(key, _)| *key == person.key())
            {
                warnings.must(format!(
                    "联系人“{displayed_name}”属于“{}”，与第 {row} 行承办单位“{}”不一致",
                    unit_display.full_name(&person.unit),
                    unit_display.full_name(unit)
                ));
            }
        }
    }
    // 版记每条承办信息占一行；超过上限会挤出页面（PDF）或跨页拆开（Word）。
    // 红头呈批件的同类检查在它自己的分支里，这里只补公函。
    if input.kind == TemplateKind::OfficialLetter
        && responsible_entries.len() > crate::models::MAX_LETTER_RESPONSIBLE_ROWS
    {
        warnings.must(format!(
            "公函承办信息最多 {} 行，当前 {} 行，版记会超出页面或跨页拆开，请合并或删减",
            crate::models::MAX_LETTER_RESPONSIBLE_ROWS,
            responsible_entries.len()
        ));
    }
    let contact_names = responsible_entries
        .iter()
        .map(|entry| entry.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .collect::<Vec<_>>()
        .join("、");

    match input.kind {
        TemplateKind::OfficialLetter => {
            check_units(
                if profile.joint_issuance_mode == JointIssuanceMode::Mode1 {
                    &profile.joint_issuing_units
                } else {
                    &profile.issuing_unit
                },
                &[VocabularyCategory::Unit],
                "发文单位",
                vocabulary,
                warnings,
            );
            check_department_code(&profile.department_code, vocabulary, warnings, false);
            let mut bound = profile.clone();
            crate::element_fields::sync_letter_department_code(&mut bound, vocabulary);
            if !bound.department_code.is_empty()
                && profile.department_code.trim() != bound.department_code
            {
                warnings.must(format!(
                    "发函代字应与发文单位绑定为“{}”，请在文档要素中核对",
                    bound.department_code
                ));
            }
            check_units(
                &profile.recipient,
                &[VocabularyCategory::Unit],
                "主送单位",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.copies_to,
                &[VocabularyCategory::Unit],
                "抄送单位",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.letter_responsible_units().join("、"),
                &[VocabularyCategory::Unit],
                "承办单位",
                vocabulary,
                warnings,
            );
            check_units(
                &contact_names,
                &[VocabularyCategory::Person],
                "联系人",
                vocabulary,
                warnings,
            );
            if input.uses_external_unit_names() {
                let mut external_units = if profile.joint_issuance_mode == JointIssuanceMode::Mode1
                {
                    split_units(&profile.joint_issuing_units)
                } else {
                    split_units(&profile.issuing_unit)
                };
                external_units.extend(split_units(&profile.recipient));
                external_units.extend(split_units(&profile.copies_to));
                for unit in unit_display.missing_external_names(&external_units) {
                    warnings.must(format!(
                        "外部函使用的单位“{unit}”未设置外部名称，当前将以正常名称代替"
                    ));
                }
            }
            // 规格 §2.4：同一单位只能占发文、主送、抄送三者之一。
            let recipients = split_units(&profile.recipient);
            for unit in split_units(&profile.copies_to) {
                if recipients.contains(&unit) {
                    warnings.must(format!(
                        "“{}”同时出现在主送单位和抄送单位中，只能保留其一",
                        unit_display.full_name(&unit)
                    ));
                }
            }
            let issuing = if profile.joint_issuance_mode == JointIssuanceMode::Mode1 {
                split_units(&profile.joint_issuing_units)
            } else {
                split_units(&profile.issuing_unit)
            };
            for unit in &issuing {
                if recipients.contains(unit) {
                    warnings.must(format!(
                        "“{}”既是发文单位又是主送单位，不能给自己发文",
                        unit_display.full_name(unit)
                    ));
                }
                if split_units(&profile.copies_to).contains(unit) {
                    warnings.must(format!(
                        "“{}”既是发文单位又是抄送单位，只能保留其一",
                        unit_display.full_name(unit)
                    ));
                }
            }
        }
        TemplateKind::PhoneNotice => {
            check_units(
                &profile.issuing_unit,
                &[VocabularyCategory::Unit],
                "发文单位",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.recipient,
                &[VocabularyCategory::Unit],
                "主送单位",
                vocabulary,
                warnings,
            );
        }
        TemplateKind::PhoneRecord => {}
        TemplateKind::PlainDocument => {}
        // 会议地点直接填写，不入词库，因此无需校验。
        TemplateKind::MeetingAgenda => {}
        // 出席、列席、请假、分送是人员，词库里不一定都有（外单位来人、临时列席），
        // 只校验单位。
        TemplateKind::MeetingMinutes => {
            check_minutes_department_code(&profile.department_code, vocabulary, warnings);
            check_units(
                &profile.issuing_unit,
                &[VocabularyCategory::Unit],
                "发文单位",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.copies_to,
                &[VocabularyCategory::Unit],
                "抄送单位",
                vocabulary,
                warnings,
            );
        }
        TemplateKind::WhitePaper => {
            check_units(
                &profile.reporting_leaders,
                &[VocabularyCategory::Person],
                "呈报领导",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.signing_unit,
                &[VocabularyCategory::Unit],
                "落款单位",
                vocabulary,
                warnings,
            );
        }
        TemplateKind::RedHeadApproval => {
            check_units(
                &profile.issuing_unit,
                &[VocabularyCategory::Unit],
                "发文单位",
                vocabulary,
                warnings,
            );
            check_department_code(&profile.department_code, vocabulary, warnings, true);
            check_units(
                &profile.reporting_leaders,
                &[VocabularyCategory::Person],
                "呈报领导",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.joint_responsible_units,
                &[VocabularyCategory::Unit],
                "承办单位",
                vocabulary,
                warnings,
            );
            check_units(
                &contact_names,
                &[VocabularyCategory::Person],
                "联系人",
                vocabulary,
                warnings,
            );
            check_units(
                &profile.signing_unit,
                &[VocabularyCategory::Unit],
                "落款单位",
                vocabulary,
                warnings,
            );
        }
        TemplateKind::ResearchReport => {}
    }
}

/// 词库里已经维护了该类词条时，才提示表单中出现的词库外名称；
/// 词库为空说明用户尚未建库，不打扰。
fn check_units(
    value: &str,
    categories: &[VocabularyCategory],
    field: &str,
    vocabulary: &[VocabularyEntry],
    warnings: &mut IssueList,
) {
    if !vocabulary
        .iter()
        .any(|entry| categories.contains(&entry.category))
    {
        return;
    }
    for key in split_units(value) {
        if !categories
            .iter()
            .any(|category| crate::units::identity::resolve(vocabulary, *category, &key).is_some())
        {
            warnings.must(format!(
                "{field}“{}”不在标准词库中或存在同名歧义，请重新选择",
                crate::units::identity::label(vocabulary, &key)
            ));
        }
    }
}

/// 机关代字绑定在单位上。词库里已经有单位绑定了代字时，才提示表单中出现的陌生代字。
fn check_department_code(
    value: &str,
    vocabulary: &[VocabularyEntry],
    warnings: &mut IssueList,
    approval: bool,
) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    let (known, label) = if approval {
        (
            crate::units::approval_department_codes(vocabulary),
            "呈批代字",
        )
    } else {
        (crate::units::department_codes(vocabulary), "发函代字")
    };
    check_known_code(value, &known, label, warnings);
}

/// 纪要代字绑定在单位上；单位没有代字时表单留空，不在这里要求补。
fn check_minutes_department_code(
    value: &str,
    vocabulary: &[VocabularyEntry],
    warnings: &mut IssueList,
) {
    let known = crate::units::minutes_department_codes(vocabulary);
    check_known_code(value, &known, "纪要代字", warnings);
}

fn check_known_code(value: &str, known: &[String], label: &str, warnings: &mut IssueList) {
    let value = value.trim();
    if value.is_empty() || known.is_empty() || known.iter().any(|code| code == value) {
        return;
    }
    warnings.must(format!(
        "{label}“{value}”没有绑定到任何单位，请核对或在标准词库中补入"
    ));
}
