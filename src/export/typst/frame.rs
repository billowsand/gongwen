//! 各文种的版头、落款与版记 → 模板数据。逐项对应 TeX 路径
//! （`latex::official` / `latex::papers`）里写进类文件命令的那些取值：同一套
//! 显示变换（`element_display`）、同一套要素标注与预览版占位。

use crate::time_util::Datelike;

use super::body::{attachment_summary, main_title, sections, subtitle_data, title_data};
use super::data::{
    Block, Closing, Doc, Header, JointRow, Leader, Minutes, MinutesRecord, Record, RecordRow, Red,
    RosterRow, Run, Runs, Title,
};
use super::runs::{marked_runs, plain_runs, with_cjk_latin_gaps, with_enumeration_kai};
use crate::export::element_display::{
    addressee_display, allows_special_handling, copies_to_display, date_display_parts,
    is_preview_version, number_display_parts, official_number_tail, signing_unit_display,
};
use crate::export::title;
use crate::export::{MarkdownBlock, parse_markdown_with_lines_and_prefixes};
use crate::models::{
    DraftInput, JointIssuanceMode, ListNumbering, NumberingConfig, TemplateKind, split_units,
};
use crate::typst_engine::FontFamilies;
use crate::units::UnitDisplay;
use crate::visual_diff::ElementMarks;
use crate::visual_diff::elements::{DateMarks, FieldMark};

/// 预览版留白（规格 §3.3：统一 1em 宽）。
fn placeholder() -> Runs {
    vec![Run::placeholder(1.0)]
}

/// 要素取值：变了整字段删旧插新，没变走原生构造。
fn element_runs(mark: &FieldMark, native: impl FnOnce() -> Runs) -> Runs {
    if mark.changed() {
        marked_runs(&mark.marked())
    } else {
        native()
    }
}

fn concat(parts: impl IntoIterator<Item = Runs>) -> Runs {
    with_cjk_latin_gaps(parts.into_iter().flatten().collect())
}

/// 密级行：「密级★保密期限」+ 可选的 1em 空位 + 「指人专办」（普通公文与电话记录单不标）。
fn security_runs(input: &DraftInput, mark: &FieldMark) -> Option<Runs> {
    let (level, period) = crate::export::element_display::security_parts(input);
    if level.is_empty() && !mark.changed() {
        return None;
    }
    let special = allows_special_handling(input.kind) && input.profile.special_handling;
    let mut runs = if mark.changed() {
        marked_runs(&mark.marked())
    } else if period.is_empty() {
        plain_runs(level)
    } else {
        plain_runs(&format!("{level}★{period}"))
    };
    if special {
        runs.push(Run::placeholder(1.0));
        runs.push(Run::text("指人专办"));
    }
    Some(runs)
}

/// 发文字号「代字〔年份〕序号 号」。函稿序号与「号」之间是不断行空格，红头呈批件紧挨。
fn number_runs(input: &DraftInput, elements: &ElementMarks, space_before_hao: bool) -> Runs {
    let (code, year, serial) = number_display_parts(input);
    let [code_mark, year_mark, serial_mark] = elements.number();
    let serial_native = if is_preview_version(input) {
        placeholder()
    } else {
        plain_runs(&serial)
    };
    let gap = if space_before_hao { "\u{a0}" } else { "" };
    concat([
        element_runs(code_mark, || plain_runs(&code)),
        vec![Run::text("〔")],
        element_runs(year_mark, || plain_runs(&year)),
        vec![Run::text("〕")],
        element_runs(serial_mark, || serial_native),
        vec![Run::text(official_number_tail(gap))],
    ])
}

/// 成文日期整行。`class_default`：日期切不开且没有标注时，白头件 / 红头呈批件
/// 沿用类文件默认（当年、当月、日留空），函稿则三段都留空（与 TeX 一致）。
fn date_runs(input: &DraftInput, elements: &ElementMarks, class_default: bool) -> Runs {
    let preview = is_preview_version(input);
    let parts = date_display_parts(input);
    let day_native = |day: &str| {
        if preview {
            placeholder()
        } else {
            plain_runs(day)
        }
    };
    let (year, month, day): (Runs, Runs, Runs) = match (elements.date(), parts.as_slice()) {
        (marks, [y, m, d]) if marks.changed() => match marks {
            DateMarks::Parts(marks) => (
                element_runs(&marks[0], || plain_runs(y)),
                element_runs(&marks[1], || plain_runs(m)),
                element_runs(&marks[2], || day_native(d)),
            ),
            DateMarks::Whole(whole) => (marked_runs(&whole.marked()), Vec::new(), Vec::new()),
        },
        (DateMarks::Whole(whole), _) if whole.changed() => {
            (marked_runs(&whole.marked()), Vec::new(), Vec::new())
        }
        (_, [y, m, d]) => (plain_runs(y), plain_runs(m), day_native(d)),
        _ if class_default => {
            let now = crate::time_util::Local::now();
            (
                plain_runs(&now.year().to_string()),
                plain_runs(&now.month().to_string()),
                placeholder(),
            )
        }
        _ => (Vec::new(), Vec::new(), Vec::new()),
    };
    concat([
        year,
        vec![Run::text("年")],
        month,
        vec![Run::text("月")],
        day,
        vec![Run::text("日")],
    ])
}

/// 落款单位一行少于 5 字时逐字分散到 5 字宽（`tex_spread_signature`）。
fn spread_runs(unit: &str) -> Runs {
    match crate::units::spread_gap(unit) {
        Some(gap) => {
            let mut runs = Vec::new();
            for (index, ch) in unit.chars().enumerate() {
                if index > 0 {
                    runs.push(Run::placeholder(gap as f64));
                }
                runs.push(Run::text(ch.to_string()));
            }
            runs
        }
        None => plain_runs(unit),
    }
}

/// 带签字空间的落款（白头件、红头呈批件）。
fn room_closing(input: &DraftInput, display: &UnitDisplay, elements: &ElementMarks) -> Closing {
    let units = signing_unit_display(input, display)
        .into_iter()
        .filter(|unit| !unit.trim().is_empty())
        .collect::<Vec<_>>();
    let marks = elements.signing_units();
    let mut lines: Vec<Runs> = units
        .iter()
        .enumerate()
        .map(|(index, unit)| match marks.get(index) {
            Some(mark) if mark.changed() => marked_runs(&mark.marked()),
            _ => spread_runs(unit),
        })
        .collect();
    for mark in marks.iter().skip(units.len()) {
        if mark.changed() {
            lines.push(marked_runs(&mark.marked()));
        }
    }
    let width = if marks.iter().any(|mark| mark.changed()) {
        let marked = marks
            .iter()
            .map(|mark| crate::export::strip_redline(&mark.marked()))
            .collect::<Vec<_>>();
        crate::export::red_signature_unit_width_mm(&marked)
    } else {
        crate::export::red_signature_unit_width_mm(&units)
    };
    Closing::Room {
        units: lines,
        unit_width_mm: f64::from(width),
        date: date_runs(input, elements, true),
    }
}

/// 联合发文模式 1 的成文日期压在主发文单位那一列下。
fn joint_closing(input: &DraftInput, display: &UnitDisplay, date: Runs) -> Closing {
    let units = split_units(&input.profile.joint_issuing_units);
    let main_index = crate::export::joint_seal_index(input, display);
    let odd_last = units.len() > 2 && units.len() % 2 == 1;
    let row_count = units.len().div_ceil(2).max(1);
    let mut rows = Vec::new();
    for (row_index, pair) in units.chunks(2).enumerate() {
        let base = row_index * 2;
        let name = |offset: usize| {
            let mut name = display.full_name_for(
                pair.get(offset).map_or("", String::as_str),
                input.uses_external_unit_names(),
            );
            if Some(base + offset) == main_index {
                name.push_str("（代章）");
            }
            plain_runs(&name)
        };
        if odd_last && row_index + 1 == row_count {
            rows.push(JointRow {
                left: name(0),
                right: None,
            });
        } else {
            rows.push(JointRow {
                left: name(0),
                right: Some(name(1)),
            });
        }
    }
    Closing::Joint {
        rows,
        gaps: units.len() > 2,
        date,
        date_column: crate::export::joint_main_column(input).map(|c| c as u8),
    }
}

/// 函稿 / 电话通知：版头、落款与版记。
fn letter_frame(input: &DraftInput, display: &UnitDisplay, elements: &ElementMarks, doc: &mut Doc) {
    let phone = input.kind == TemplateKind::PhoneNotice;
    let joint_mode_one = input.kind == TemplateKind::OfficialLetter
        && input.profile.joint_issuance_mode == JointIssuanceMode::Mode1;
    let issuing = if joint_mode_one {
        let units = split_units(&input.profile.joint_issuing_units);
        let main = input.profile.main_issuing_unit.trim();
        let chosen = if units.iter().any(|unit| unit == main) {
            main.to_string()
        } else {
            units.first().cloned().unwrap_or_default()
        };
        display.full_name_for(&chosen, input.uses_external_unit_names())
    } else {
        display.full_name_for(
            &input.profile.issuing_unit,
            input.uses_external_unit_names(),
        )
    };
    doc.header = Some(Header {
        issuing,
        number: (!phone).then(|| number_runs(input, elements, true)),
    });

    let recipient_display = addressee_display(input, display);
    doc.recipient = Some(element_runs(elements.recipient(), || {
        plain_runs(&recipient_display)
    }));

    let date = date_runs(input, elements, false);
    doc.closing = Some(if crate::models::is_joint_signature(input) {
        joint_closing(input, display, date)
    } else {
        let signature_display = signing_unit_display(input, display)
            .into_iter()
            .next()
            .unwrap_or_default();
        let mut unit = match elements.signing_units().first() {
            Some(mark) if mark.changed() => marked_runs(&mark.marked()),
            _ => plain_runs(&signature_display),
        };
        if crate::export::seals_on_behalf(input, display) {
            unit.extend(plain_runs("（代章）"));
        }
        Closing::Letter { unit, date }
    });

    if phone {
        return;
    }
    // 版记。
    let copies_display = copies_to_display(input, display);
    let copies_to = if elements.copies_to().changed() {
        Some(marked_runs(&elements.copies_to().marked()))
    } else if copies_display.trim().is_empty() {
        None
    } else {
        Some(plain_runs(&copies_display))
    };
    let copy_numbering = input.profile.number_copies && input.kind.has_copy_numbering();
    let print_copies = if copy_numbering {
        crate::export::copy_count(input)
    } else {
        crate::export::automatic_print_copies(input) as u32
    };
    let mut entries = input.profile.letter_responsible_entries();
    if entries.is_empty() {
        entries.push(Default::default());
    }
    let rows = entries
        .into_iter()
        .map(|entry| RecordRow {
            unit: display.abbr(&entry.unit),
            contact: display.person_name(&entry.name),
            phone: entry.phone.trim().to_string(),
        })
        .collect();
    doc.record = Some(Record {
        copies_to,
        print_copies,
        rows,
        joint: joint_mode_one,
    });
    if copy_numbering {
        doc.copies = (1..=crate::export::copy_count(input))
            .map(crate::models::format_copy_number)
            .collect();
    }
}

/// 红头呈批件的版头与首页承办区。
fn red_frame(input: &DraftInput, display: &UnitDisplay, elements: &ElementMarks, doc: &mut Doc) {
    doc.header = Some(Header {
        issuing: display.full_name(&input.profile.issuing_unit),
        number: Some(number_runs(input, elements, false)),
    });
    let leaders = addressee_display(input, display);
    doc.recipient = Some(element_runs(elements.recipient(), || plain_runs(&leaders)));
    doc.closing = Some(room_closing(input, display, elements));
    let entries = crate::models::joint_responsible_entries(&input.profile);
    let fallback = crate::models::JointResponsibleEntry::default();
    let entries = if entries.is_empty() {
        std::slice::from_ref(&fallback).to_vec()
    } else {
        entries
    };
    // 联系人姓名导出时留空给经办人手写签字（预览仍显示），栏宽同样按留空后的行算。
    let rows = entries
        .iter()
        .map(|entry| {
            [
                display.abbr(&entry.unit),
                String::new(),
                entry.phone.clone(),
            ]
        })
        .collect::<Vec<_>>();
    let columns = crate::export::red_record_signing_columns(&rows);
    doc.red = Some(Red {
        rows: rows
            .into_iter()
            .map(|[unit, contact, phone]| RecordRow {
                unit,
                contact,
                phone,
            })
            .collect(),
        cols_mm: [
            f64::from(crate::export::RedRecordColumns::mm(columns.unit)),
            f64::from(crate::export::RedRecordColumns::mm(columns.contact)),
            f64::from(crate::export::RedRecordColumns::mm(columns.phone)),
        ],
    });
}

/// 会议纪要：纪要标志、编号、名单与版记。
fn minutes_frame(
    input: &DraftInput,
    display: &UnitDisplay,
    elements: &ElementMarks,
    doc: &mut Doc,
) {
    let heading = crate::export::minutes::minutes_heading(input, display);
    // 编号与预览 / Word 共用 minutes_number_parts：有纪要代字时带代字（如「某纪」），
    // 预览版序号换 1em 占位盒；代字、年份、序号按要素标注分段。
    let (code, year, serial) = crate::export::minutes::minutes_number_parts(input);
    let [code_mark, year_mark, serial_mark] = elements.number();
    let serial_native = if is_preview_version(input) {
        placeholder()
    } else {
        plain_runs(&serial)
    };
    let number = concat([
        element_runs(code_mark, || plain_runs(&code)),
        vec![Run::text("〔")],
        element_runs(year_mark, || plain_runs(&year)),
        vec![Run::text("〕")],
        element_runs(serial_mark, || serial_native),
        vec![Run::text("号")],
    ]);
    let roster = crate::export::minutes::roster(input)
        .into_iter()
        .map(|line| RosterRow {
            label: line.label,
            names: line.names,
            grid: line.grid,
        })
        .collect();

    let copies_display = copies_to_display(input, display);
    let copies_to = if elements.copies_to().changed() {
        Some(marked_runs(&elements.copies_to().marked()))
    } else if copies_display.trim().is_empty() {
        None
    } else {
        Some(plain_runs(&copies_display))
    };
    let distribute = split_units(&input.minutes.distribute);
    let copy_numbering = input.profile.number_copies && input.kind.has_copy_numbering();
    let print_copies = if copy_numbering {
        crate::export::copy_count(input)
    } else {
        u32::try_from(crate::export::automatic_print_copies(input)).unwrap_or(u32::MAX)
    };
    let mut printing_date = date_runs(input, elements, false);
    printing_date.extend(plain_runs("印发"));
    doc.minutes = Some(Minutes {
        heading,
        number,
        roster,
        record: MinutesRecord {
            distribute: (!distribute.is_empty()).then(|| plain_runs(&distribute.join("、"))),
            copies_to,
            print_copies,
            printing_unit: plain_runs(&display.full_name(input.minutes_printing_unit())),
            printing_date: with_cjk_latin_gaps(printing_date),
        },
    });
    if copy_numbering {
        doc.copies = (1..=crate::export::copy_count(input))
            .map(crate::models::format_copy_number)
            .collect();
    }
}

/// 组装一份文档的模板数据。`markdown` 是已经物化过 Mermaid 的正文。
pub(crate) fn document(
    input: &DraftInput,
    markdown: &str,
    display: &UnitDisplay,
    numbering: &NumberingConfig,
    elements: &ElementMarks,
    fonts: FontFamilies,
) -> Doc {
    let scoped_display = display.for_input(input);
    let display = &scoped_display;
    let kind = input.kind;
    // 会议议程事项固定「1. 2. 3.」，不随设置里的列表编号样式变化。
    let mut numbering = *numbering;
    if kind == TemplateKind::MeetingAgenda {
        numbering.list1 = ListNumbering::DecimalDot;
        numbering.list2 = ListNumbering::DecimalDot;
    }
    let (mut blocks, lines, prefixes) =
        parse_markdown_with_lines_and_prefixes(markdown, &numbering);
    let title_text = blocks
        .iter()
        .find_map(|block| match block {
            MarkdownBlock::Title(title) => Some(title.as_str()),
            _ => None,
        })
        .unwrap_or(input.title_hint.as_str())
        .to_string();
    let red = kind == TemplateKind::RedHeadApproval;
    let minutes = kind == TemplateKind::MeetingMinutes;
    // 会议纪要的标题可选：正文没写 `# 标题` 就不排，红线下直接接正文。
    let untitled_minutes = minutes
        && !blocks
            .iter()
            .any(|block| matches!(block, MarkdownBlock::Title(_)));
    let subtitle = if kind == TemplateKind::PlainDocument {
        crate::export::main_subtitle_text(&blocks)
            .map(subtitle_data)
            .unwrap_or_default()
    } else {
        // 非副标题版式文种：退回普通正文段再进正文流，文字不丢。
        for block in &mut blocks {
            if let MarkdownBlock::Subtitle(text) = block.clone() {
                *block = MarkdownBlock::Paragraph(text);
            }
        }
        Vec::new()
    };
    let parts = sections(
        &blocks,
        &lines,
        &prefixes,
        input.profile.style_mode,
        red,
        &numbering,
        input.landscape(),
    );
    let title = if untitled_minutes {
        Title {
            lines: Vec::new(),
            scale: 1.0,
        }
    } else if red {
        title_data(&title_text, title::red_approval_chars_per_line(), |plain| {
            title::compressed_scale_percent_for(
                plain,
                title::RED_APPROVAL_TITLE_WIDTH_PT,
                title::RED_APPROVAL_TITLE_SIZE_PT,
            )
        })
    } else {
        main_title(&title_text, input.landscape())
    };
    let mut doc = Doc {
        kind: match kind {
            TemplateKind::OfficialLetter => "letter",
            TemplateKind::PhoneNotice => "phone",
            TemplateKind::PhoneRecord => "phone-record",
            TemplateKind::PlainDocument => "plain",
            TemplateKind::WhitePaper => "whitepaper",
            TemplateKind::RedHeadApproval => "redapproval",
            TemplateKind::MeetingAgenda => "agenda",
            TemplateKind::MeetingMinutes => "minutes",
            TemplateKind::ResearchReport => "plain",
        },
        duplex: input.profile.duplex_printing,
        landscape: input.landscape(),
        leader: input
            .leader_reading()
            .map(|leader| Leader { bold: leader.bold }),
        probe: true,
        fonts,
        security: security_runs(input, elements.security()),
        header: None,
        title,
        subtitle,
        recipient: None,
        body: if minutes {
            parts
                .body
                .into_iter()
                .map(|block| match block {
                    Block::Par { runs, line } => Block::Par {
                        runs: with_enumeration_kai(runs),
                        line,
                    },
                    other => other,
                })
                .collect()
        } else {
            parts.body
        },
        // 八种公文文种统一允许附件区段：附件说明在落款前按 GB/T 9704 排，
        // 附件页另起页排在文末（会议议程此前在这里被静默丢弃，现已对齐）。
        summary: attachment_summary(&blocks),
        attachments: parts.attachments,
        closing: None,
        record: None,
        copies: Vec::new(),
        red: None,
        minutes: None,
        phone_record: (kind == TemplateKind::PhoneRecord)
            .then(|| crate::units::identity::readable_phone_record(input, display).phone_record),
        phone_record_contact: (kind == TemplateKind::PhoneRecord).then(|| RecordRow {
            unit: display.abbr(&input.profile.responsible_unit),
            contact: display.person_name(&input.profile.contact_person),
            phone: input.profile.contact_phone.clone(),
        }),
    };
    match kind {
        TemplateKind::OfficialLetter | TemplateKind::PhoneNotice => {
            letter_frame(input, display, elements, &mut doc)
        }
        TemplateKind::WhitePaper => {
            let leaders = addressee_display(input, display);
            doc.recipient = Some(element_runs(elements.recipient(), || plain_runs(&leaders)));
            doc.closing = Some(room_closing(input, display, elements));
        }
        TemplateKind::RedHeadApproval => red_frame(input, display, elements, &mut doc),
        TemplateKind::MeetingMinutes => minutes_frame(input, display, elements, &mut doc),
        TemplateKind::PhoneRecord
        | TemplateKind::PlainDocument
        | TemplateKind::MeetingAgenda
        | TemplateKind::ResearchReport => {}
    }
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_signature_units_are_spread_to_five_chars() {
        let runs = spread_runs("民政局");
        let gaps: Vec<_> = runs.iter().filter_map(|r| r.w).collect();
        assert_eq!(gaps, [1.0, 1.0]);
        assert_eq!(spread_runs("某某市民政局").len(), 1);
    }
    #[test]
    fn all_official_kinds_keep_attachments_in_template_data() {
        let fonts = crate::typst_engine::FontFamilies {
            title: "title".into(),
            heading1: "hei".into(),
            heading2: "kai".into(),
            body: "fang".into(),
            page_number: "num".into(),
            bold: None,
            page_number_latin: None,
            fallback: Vec::new(),
        };
        let numbering = NumberingConfig::default();
        let elements = crate::visual_diff::ElementMarks::default();
        let display = UnitDisplay::new(&[]);
        let plain_md = "# 主标题\n\n<!-- [正文] -->\n\n正文。\n\n<!-- [附件] -->\n\n# 附件明细表\n\n| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n";
        let agenda_md = "# 会议标题\n\n一、时间地点：2026年8月20日（星期四）14:30，三楼会议室。\n\n二、参加人员：各处室负责人。\n\n三、研讨内容：\n\n1. 汇报进展；\n2. 研究事项。\n\n<!-- [附件] -->\n\n# 附件明细表\n\n附件正文。\n";
        for kind in TemplateKind::ALL
            .into_iter()
            .filter(|k| k.supports_attachments())
        {
            let input = DraftInput {
                kind,
                profile: crate::models::TemplateProfile::for_kind(kind),
                ..Default::default()
            };
            let markdown = if kind == TemplateKind::MeetingAgenda {
                agenda_md
            } else {
                plain_md
            };
            let doc = document(
                &input,
                markdown,
                &display,
                &numbering,
                &elements,
                fonts.clone(),
            );
            assert_eq!(
                doc.attachments.len(),
                1,
                "{kind:?} 的 PDF 模板数据应包含附件"
            );
            assert!(!doc.summary.is_empty(), "{kind:?} 的 PDF 附件说明不应为空");
        }
    }

    /// 把 runs 里的可见文字按纸面顺序拼回字符串：1em 占位盒还原成预览占位符，
    /// 中西文间隙 `g` 只是排版间距不算文字。
    fn runs_visible_text(runs: &[Run]) -> String {
        let mut text = String::new();
        for run in runs {
            if let Some(t) = &run.t {
                text.push_str(t);
            } else if run.w.is_some() {
                text.push_str(crate::export::element_display::PREVIEW_PLACEHOLDER);
            }
        }
        text
    }

    fn sample_fonts() -> FontFamilies {
        FontFamilies {
            title: "title".into(),
            heading1: "hei".into(),
            heading2: "kai".into(),
            body: "fang".into(),
            page_number: "num".into(),
            bold: None,
            page_number_latin: None,
            fallback: Vec::new(),
        }
    }

    #[test]
    fn typst_minutes_number_includes_department_code_like_other_ends() {
        let display = UnitDisplay::new(&[]);
        let numbering = NumberingConfig::default();
        let elements = crate::visual_diff::ElementMarks::default();
        let mut input = DraftInput {
            kind: TemplateKind::MeetingMinutes,
            profile: crate::models::TemplateProfile::for_kind(TemplateKind::MeetingMinutes),
            ..Default::default()
        };
        input.profile.department_code = "某纪".into();
        input.profile.document_year = "2026".into();
        input.profile.document_number = "3".into();
        input.profile.security_level = "内部".into();
        input.profile.security_period = "长期".into();

        let minutes_md = "# 办公会纪要\n\n会议认为，工作有成效。\n";
        let doc = document(
            &input,
            minutes_md,
            &display,
            &numbering,
            &elements,
            sample_fonts(),
        );
        let minutes = doc.minutes.expect("纪要应有 minutes 版头数据");
        assert_eq!(
            runs_visible_text(&minutes.number),
            crate::export::minutes::minutes_number_text(&input)
        );
        assert_eq!(runs_visible_text(&minutes.number), "某纪〔2026〕3号");
        // 「内部」残留的保密期限不得在 PDF 密级行拼出「★长期」。
        assert_eq!(runs_visible_text(&doc.security.unwrap()), "内部");

        // 预览版：PDF 用 1em 占位盒，还原后与 minutes_number_text 的留白文字一致。
        input.profile.letter_version = crate::models::LetterVersion::Preview;
        let doc = document(
            &input,
            minutes_md,
            &display,
            &numbering,
            &elements,
            sample_fonts(),
        );
        let minutes = doc.minutes.unwrap();
        assert_eq!(
            runs_visible_text(&minutes.number),
            crate::export::minutes::minutes_number_text(&input)
        );
    }

    #[test]
    fn typst_official_number_runs_match_official_number_text() {
        let elements = crate::visual_diff::ElementMarks::default();
        let mut input = DraftInput::default();
        input.profile.department_code = "某函".into();
        input.profile.document_year = "2026".into();
        input.profile.document_number = "18".into();
        for (kind, space_before_hao, gap) in [
            (TemplateKind::OfficialLetter, true, "\u{a0}"),
            (TemplateKind::RedHeadApproval, false, ""),
        ] {
            input.kind = kind;
            for version in [
                crate::models::LetterVersion::Formal,
                crate::models::LetterVersion::Preview,
            ] {
                input.profile.letter_version = version;
                let runs = number_runs(&input, &elements, space_before_hao);
                assert_eq!(
                    runs_visible_text(&runs),
                    crate::export::element_display::official_number_text(
                        &input,
                        crate::export::element_display::PREVIEW_PLACEHOLDER,
                        gap,
                    )
                );
            }
            // 代字为空仍保留〔年份〕。
            input.profile.department_code.clear();
            let runs = number_runs(&input, &elements, space_before_hao);
            assert_eq!(
                runs_visible_text(&runs),
                crate::export::element_display::official_number_text(
                    &input,
                    crate::export::element_display::PREVIEW_PLACEHOLDER,
                    gap,
                )
            );
        }
    }
}
