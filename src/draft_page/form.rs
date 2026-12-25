//! 文档要素填报区：公文分段表单、研究报告封面信息、必填校验与版面缩略图。
//!
//! 由 src/draft_page.rs 拆分而来：本文件是模块 `draft_page::form`，与其它子模块共享
//! `draft_page` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::app::{
    CONTENT_WIDTH, DraftAction, FORM_CONTROL_HEIGHT, FORM_FIELD_MIN_WIDTH, FORM_LAYOUT_GUTTER,
    LABEL_WIDTH, SelectOption, kind_switch_uncarried_fields, layout_options, multi_select,
    plain_options, responsible_editor, row_label, row_label_with_info, single_select,
    switch_template_profile, warn,
};
use crate::draft_page::DraftPage;
use crate::element_fields::{self, FieldId};
use crate::manuscript::ledger;
use crate::models::{
    CorrespondenceScope, DraftInput, JointIssuanceMode, LetterVersion, ReviewNote, SecurityLevel,
    StyleMode, TemplateKind, VocabularyCategory, VocabularyEntry, split_units,
};
use crate::platform::doc::NumberingScheme;
use crate::proofread;
use crate::proofread_rules;
use crate::theme;
use crate::units;
use crate::units::UnitDisplay;
use crate::validator;
use eframe::egui;
use std::collections::{BTreeMap, BTreeSet, HashSet};

mod research;

/// 文档要素按纸面部位分成的段。填表的人脑子里是一张纸：先版头、再主体、
/// 最后版记。表单顺序与打印出来的纸一致，比按数据类型分组好找得多——
/// 密级印在纸的最上面，就不该排在表单第三节。
///
/// 「传输单」是例外：它不在公文纸上，而是公函随行的《传发任务单》，数据
/// 归属不属于主体也不属于版记，单列一段跟在版记后面，只有公函显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormSection {
    /// 密级、发文机关标志（红头）、文号。
    Header,
    /// 主送单位、标题、正文体例。
    Body,
    /// 抄送、承办、落款、成文日期、印发。
    Record,
    /// 收件人（《传发任务单》按主送、抄送单位逐个登记收件人）。仅公函。
    Transmit,
}

impl FormSection {
    pub(crate) const ALL: [Self; 4] = [Self::Header, Self::Body, Self::Record, Self::Transmit];

    pub(crate) fn index(self) -> usize {
        match self {
            Self::Header => 0,
            Self::Body => 1,
            Self::Record => 2,
            Self::Transmit => 3,
        }
    }

    /// 这一段在该文种下是否显示。传输单只有公函导出随行单据，其余文种不渲染，
    /// 进度与导航也一并跳过。
    pub(crate) fn visible(self, kind: TemplateKind) -> bool {
        match self {
            Self::Transmit => kind == TemplateKind::OfficialLetter,
            _ => true,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Header => "版头",
            Self::Body => "主体",
            Self::Record => "版记",
            Self::Transmit => "传输单",
        }
    }

    /// 副标题写这一段在纸上对应哪几样东西，让分组名不必自我解释。
    pub(crate) fn hint(self, kind: TemplateKind) -> &'static str {
        match (self, kind) {
            (Self::Header, TemplateKind::PhoneRecord) => "密级 · 保密期限",
            (Self::Body, TemplateKind::PhoneRecord) => "来电单位 · 谈话人 · 通话时间",
            (Self::Record, TemplateKind::PhoneRecord) => "拟办建议 · 承办联系",
            (Self::Header, TemplateKind::ResearchReport) => "密级 · 类型 · 编号 · 版本",
            (Self::Body, TemplateKind::ResearchReport) => "名称 · 单位 · 时间",
            (Self::Record, TemplateKind::ResearchReport) => "参考文献",
            (Self::Header, TemplateKind::PlainDocument) => "密级",
            (Self::Header, TemplateKind::MeetingAgenda) => "密级",
            (Self::Header, TemplateKind::MeetingMinutes) => "密级 · 纪要标志 · 编号",
            (Self::Header, _) => "密级 · 红头 · 文号",
            (Self::Body, TemplateKind::MeetingAgenda) => "会议时间 · 地点 · 人员",
            (Self::Body, TemplateKind::MeetingMinutes) => "会议时间 · 地点 · 出席名单",
            (Self::Body, TemplateKind::WhitePaper | TemplateKind::RedHeadApproval) => {
                "呈报领导 · 标题"
            }
            (Self::Body, TemplateKind::PlainDocument) => "标题 · 体例",
            (Self::Body, _) => "主送 · 标题",
            (Self::Record, TemplateKind::PlainDocument) => "打印方式",
            (Self::Record, TemplateKind::PhoneNotice | TemplateKind::MeetingAgenda) => "成文日期",
            (Self::Record, TemplateKind::MeetingMinutes) => "分送 · 抄送 · 印发",
            (Self::Record, TemplateKind::WhitePaper | TemplateKind::RedHeadApproval) => {
                "落款 · 承办 · 成文日期"
            }
            (Self::Record, _) => "抄送 · 承办 · 成文日期",
            (Self::Transmit, _) => "收件人",
        }
    }

    pub(crate) fn icon(self) -> theme::Icon {
        match self {
            Self::Header => theme::Icon::Building,
            Self::Body => theme::Icon::Type,
            Self::Record => theme::Icon::Rows,
            Self::Transmit => theme::Icon::Package,
        }
    }
}

/// 各段的展开状态，外加缩略导航图点下的待跳转目标。
pub(crate) struct FormSectionState {
    open: [bool; 4],
    pending_jump: Option<FormSection>,
}

impl Default for FormSectionState {
    fn default() -> Self {
        Self {
            // 默认全开：要素区本来就默认收起，展开它的人就是来看全貌的。
            open: [true; 4],
            pending_jump: None,
        }
    }
}

/// 一段的填报进度。`total` 只数必填项——把选填项也算进分母，进度条永远到不了头。
#[derive(Default, Clone, Copy)]
pub(crate) struct SectionProgress {
    done: usize,
    total: usize,
}

impl SectionProgress {
    pub(crate) fn missing(self) -> usize {
        self.total.saturating_sub(self.done)
    }
}

/// 填报体检结果：每段的进度，以及"必填但还空着"的字段与说明。
///
/// 规则与 [`validator`] 里的必填校验一一对应，区别只在时机：那边是生成/审校
/// 时才跑、结果进右侧抽屉，这边每帧就地算，直接标在字段下面。
#[derive(Default)]
pub(crate) struct FormCheck {
    pub(crate) progress: [SectionProgress; 4],
    pub(crate) errors: std::collections::BTreeMap<&'static str, String>,
}

impl FormCheck {
    /// 记一个必填项。`filled` 为假时把说明挂到字段 id 上，渲染时就地显示。
    pub(crate) fn require(
        &mut self,
        section: FormSection,
        id: &'static str,
        filled: bool,
        message: &str,
    ) {
        let progress = &mut self.progress[section.index()];
        progress.total += 1;
        if filled {
            progress.done += 1;
        } else {
            self.errors.insert(id, message.to_string());
        }
    }

    pub(crate) fn get(&self, id: &str) -> Option<&String> {
        self.errors.get(id)
    }
}

/// 按当前文种算出必填清单。判定条件照抄 [`validator::validate`] 里对应的分支，
/// 避免表单说"齐了"、审校又报"缺少主送单位"。
pub(crate) fn check_form(draft: &DraftInput) -> FormCheck {
    let mut check = FormCheck::default();
    let profile = &draft.profile;
    let filled = |value: &str| !value.trim().is_empty();

    // 密级是所有文种的必填项。
    check.require(
        FormSection::Header,
        "security_level",
        filled(&profile.security_level),
        "密级是所有文稿类型的必填项",
    );

    match draft.kind {
        TemplateKind::PhoneRecord => {
            for (id, value, label) in [
                (
                    "record_institution",
                    &draft.phone_record.institution,
                    "本单位名称",
                ),
                ("record_unit", &draft.phone_record.caller_unit, "来电单位"),
                ("record_person", &draft.phone_record.caller_person, "谈话人"),
                ("record_time", &draft.phone_record.call_time, "通话时间"),
            ] {
                check.require(FormSection::Body, id, filled(value), label);
            }
        }
        TemplateKind::OfficialLetter => {
            let joint = profile.joint_issuance_mode == JointIssuanceMode::Mode1;
            let issuing = if joint {
                &profile.joint_issuing_units
            } else {
                &profile.issuing_unit
            };
            check.require(
                FormSection::Header,
                "issuing_unit",
                filled(issuing),
                "公函必须有发文单位",
            );
            if joint {
                let units = split_units(&profile.joint_issuing_units);
                check.require(
                    FormSection::Header,
                    "joint_issuing_units_count",
                    units.len() >= 2,
                    "联合发文模式1至少需要两个发文单位",
                );
                check.require(
                    FormSection::Header,
                    "main_issuing_unit",
                    units
                        .iter()
                        .any(|unit| unit == profile.main_issuing_unit.trim()),
                    "须从发文单位中指定一个主发文单位",
                );
            }
            check.require(
                FormSection::Body,
                "recipient",
                filled(&profile.recipient),
                "公函必须有主送单位",
            );
        }
        TemplateKind::PhoneNotice => {
            check.require(
                FormSection::Header,
                "phone_notice_issuing_unit",
                filled(&profile.issuing_unit),
                "电话通知必须有发文单位",
            );
            check.require(
                FormSection::Body,
                "phone_notice_recipient",
                filled(&profile.recipient),
                "电话通知必须有主送单位",
            );
        }
        TemplateKind::PlainDocument => {}
        TemplateKind::MeetingAgenda => {
            // 议程三项可留空由模型提取，但留空就意味着要人工核对，仍按必填计数。
            check.require(
                FormSection::Body,
                "meeting_time",
                filled(&draft.meeting_time),
                "留空则由模型从素材提取，生成后需人工核对",
            );
            check.require(
                FormSection::Body,
                "meeting_location",
                filled(&profile.meeting_location),
                "留空则由模型从素材提取，生成后需人工核对",
            );
            check.require(
                FormSection::Body,
                "attendees",
                filled(&draft.attendees),
                "留空则由模型从素材归纳，生成后需人工核对",
            );
        }
        TemplateKind::MeetingMinutes => {
            check.require(
                FormSection::Header,
                "minutes_issuing_unit",
                filled(&profile.issuing_unit),
                "会议纪要必须有发文单位",
            );
            check.require(
                FormSection::Body,
                "minutes_attendees",
                filled(&draft.attendees),
                "会议纪要必须列出出席人员",
            );
            check.require(
                FormSection::Record,
                "minutes_printing_unit",
                !draft.minutes_printing_unit().is_empty(),
                "会议纪要必须有印发机关",
            );
            check.require(
                FormSection::Record,
                "minutes_date",
                filled(&draft.date),
                "会议纪要必须有印发日期",
            );
        }
        TemplateKind::WhitePaper => {
            check.require(
                FormSection::Body,
                "reporting_leaders",
                filled(&profile.reporting_leaders),
                "白头件必须有呈报领导",
            );
            check.require(
                FormSection::Record,
                "signing_unit",
                filled(&profile.signing_unit),
                "白头件必须有落款单位",
            );
        }
        TemplateKind::RedHeadApproval => {
            check.require(
                FormSection::Header,
                "red_approval_issuing_unit",
                filled(&profile.issuing_unit),
                "红头呈批件必须有发文单位",
            );
            check.require(
                FormSection::Body,
                "red_approval_reporting_leaders",
                filled(&profile.reporting_leaders),
                "红头呈批件必须有呈报领导",
            );
            check.require(
                FormSection::Record,
                "red_approval_signing_unit",
                filled(&profile.signing_unit),
                "红头呈批件必须有落款单位",
            );
            check.require(
                FormSection::Record,
                "red_approval_responsible",
                !crate::models::joint_responsible_entries(profile).is_empty(),
                "至少需要一条承办单位、联系人和电话",
            );
        }
        TemplateKind::ResearchReport => {
            check.require(
                FormSection::Header,
                "research_security",
                filled(&draft.research.security),
                "研究报告必须填写密级",
            );
            check.require(
                FormSection::Header,
                "research_file_type",
                filled(&draft.research.file_type),
                "研究报告必须填写文件类型",
            );
            check.require(
                FormSection::Body,
                "research_title",
                filled(&draft.title_hint),
                "研究报告必须填写文件名称",
            );
            check.require(
                FormSection::Body,
                "research_institution",
                filled(&draft.research.institution),
                "研究报告必须填写撰写单位",
            );
            check.require(
                FormSection::Body,
                "research_date",
                filled(&draft.research.date),
                "研究报告必须填写撰写时间",
            );
        }
    }
    check
}

/// 一段的折叠头：图标 + 名称 + 副标题 + 完成度徽章，整行可点。徽章的意义在于
/// 折叠状态下也能看出哪一段还缺东西，不必逐段展开找。
pub(crate) fn section_header_ui(
    ui: &mut egui::Ui,
    section: FormSection,
    kind: TemplateKind,
    open: &mut bool,
    progress: SectionProgress,
) -> egui::Response {
    let chevron = if *open {
        theme::Icon::ChevronDown
    } else {
        theme::Icon::ChevronRight
    };
    let inner = ui.horizontal(|ui| {
        ui.add(
            chevron
                .image()
                .tint(theme::text_soft())
                .fit_to_exact_size(egui::vec2(13.0, 13.0)),
        );
        ui.add(
            section
                .icon()
                .image()
                .tint(theme::accent())
                .fit_to_exact_size(egui::vec2(15.0, 15.0)),
        );
        ui.strong(section.label());
        ui.label(
            egui::RichText::new(section.hint(kind))
                .size(11.0)
                .color(theme::text_muted()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if progress.total == 0 {
                return;
            }
            let missing = progress.missing();
            let (color, text) = if missing == 0 {
                (
                    theme::success(),
                    format!("{} / {}", progress.done, progress.total),
                )
            } else {
                (theme::danger(), format!("缺 {missing} 项"))
            };
            ui.colored_label(color, egui::RichText::new(text).size(11.0));
        });
    });
    let response = inner.response.interact(egui::Sense::click());
    if response.clicked() {
        *open = !*open;
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 必填字段的标签：名称后跟一个红星。必填与否是填表时最想先知道的事，
/// 不该等到点了生成、在右侧抽屉里才发现。
pub(crate) fn required_row_label(ui: &mut egui::Ui, label: &str, tip: Option<&str>) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.append(
        label,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color: theme::text(),
            ..Default::default()
        },
    );
    job.append(
        " *",
        0.0,
        egui::TextFormat {
            font_id: font,
            color: theme::danger(),
            ..Default::default()
        },
    );
    let height = if label.contains('\n') {
        FORM_CONTROL_HEIGHT + 14.0
    } else {
        FORM_CONTROL_HEIGHT
    };
    let response = ui.add_sized(
        [LABEL_WIDTH, height],
        egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap),
    );
    if let Some(tip) = tip {
        response.on_hover_text(tip.to_string());
    }
}

/// 必填但还空着时，在字段正下方补一行红字。必须在 `end_row` 之后调用：
/// 它自己占满一整行（标签列留空）。
pub(crate) fn field_error(ui: &mut egui::Ui, check: &FormCheck, id: &str) {
    let Some(message) = check.get(id) else {
        return;
    };
    ui.label("");
    ui.horizontal(|ui| {
        ui.add(
            theme::Icon::TriangleAlert
                .image()
                .tint(theme::danger())
                .fit_to_exact_size(egui::vec2(13.0, 13.0)),
        );
        ui.colored_label(
            theme::danger(),
            egui::RichText::new(message.as_str()).size(11.0),
        );
    });
    ui.end_row();
}

/// 文号那一行。机关代字、年份、序号本来就拼成一个东西（X政函〔2026〕12号），
/// 拆成三行既占地方，又看不出拼起来长什么样，所以并作一行并在下面给出成品。
#[allow(clippy::too_many_arguments)]
pub(crate) fn document_number_row(
    ui: &mut egui::Ui,
    profile: &mut crate::models::TemplateProfile,
    department_codes: &[SelectOption],
    manual_fields: &mut BTreeSet<String>,
    allow_free_text: bool,
    field_width: f32,
    code_hint: &str,
    code_id: &'static str,
) {
    row_label_with_info(
        ui,
        "文号",
        "机关代字、发文年份与序号合成一个文号；序号只在「盖章版」下可填。",
    );
    let year_width = 42.0;
    let seq_width = 34.0;
    let code_width = (field_width - year_width - seq_width - 62.0).max(72.0);
    let formal = profile.letter_version == LetterVersion::Formal;
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if code_id == "department_code" {
                ui.add_enabled(
                    false,
                    egui::TextEdit::singleline(&mut profile.department_code)
                        .desired_width(code_width)
                        .hint_text("随发文单位"),
                )
                    .on_hover_text("发函代字绑定发文单位（联合发文取主发文单位），请在标准词库维护；年份和序号由人填写。");
            } else {
                single_select(
                    ui,
                    code_id,
                    &mut profile.department_code,
                    department_codes,
                    &[],
                    manual_fields,
                    allow_free_text,
                    code_width,
                    code_hint,
                );
            }
            ui.label("〔");
            ui.add(
                egui::TextEdit::singleline(&mut profile.document_year)
                    .hint_text("2026")
                    .char_limit(4)
                    .desired_width(year_width),
            );
            ui.label("〕");
            ui.add_enabled(
                formal,
                egui::TextEdit::singleline(&mut profile.document_number)
                    .hint_text("12")
                    .desired_width(seq_width),
            );
            ui.label("号");
        });
        let code = profile.department_code.trim();
        let year = profile.document_year.trim();
        if !code.is_empty() && !year.is_empty() {
            let number = profile.document_number.trim();
            let text = if !formal {
                format!("签字版：{code}〔{year}〕 号（流水号留空）")
            } else if number.is_empty() {
                format!("成文后显示为 {code}〔{year}〕□号")
            } else {
                format!("成文后显示为 {code}〔{year}〕{number}号")
            };
            ui.label(
                egui::RichText::new(text)
                    .size(11.0)
                    .color(theme::text_muted()),
            );
        }
    });
    ui.end_row();
}

/// 会议纪要编号：单位有纪要代字就带出，没有就只排「〔2026〕3号」。
/// 代字是单位属性，这里只读展示，不在表单里逐篇切换。
fn minutes_number_row(ui: &mut egui::Ui, profile: &mut crate::models::TemplateProfile) {
    row_label_with_info(
        ui,
        "编号",
        "纪要代字绑定发文单位：单位有就带出，没有就排成「〔2026〕3号」；序号只在「盖章版」下可填。",
    );
    let formal = profile.letter_version == LetterVersion::Formal;
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if profile.department_code.trim().is_empty() {
                ui.add_enabled(
                    false,
                    egui::TextEdit::singleline(&mut profile.department_code)
                        .desired_width(96.0)
                        .hint_text("本单位无纪要代字"),
                )
                .on_hover_text("如需带代字，请在标准词库的单位上填「纪要代字」");
            } else {
                ui.add_enabled(
                    false,
                    egui::TextEdit::singleline(&mut profile.department_code).desired_width(96.0),
                )
                .on_hover_text("纪要代字随发文单位带出，不能在单篇稿里改");
            }
            ui.label("〔");
            ui.add(
                egui::TextEdit::singleline(&mut profile.document_year)
                    .hint_text("2026")
                    .char_limit(4)
                    .desired_width(42.0),
            );
            ui.label("〕");
            ui.add_enabled(
                formal,
                egui::TextEdit::singleline(&mut profile.document_number)
                    .hint_text("3")
                    .desired_width(34.0),
            );
            ui.label("号");
        });
        let code = profile.department_code.trim();
        let year = profile.document_year.trim();
        if !year.is_empty() {
            let number = profile.document_number.trim();
            let prefix = if code.is_empty() { "" } else { code };
            let text = if !formal {
                format!("签字版：{prefix}〔{year}〕 号（序号留空）")
            } else if number.is_empty() {
                format!("成文后显示为 {prefix}〔{year}〕□号")
            } else {
                format!("成文后显示为 {prefix}〔{year}〕{number}号")
            };
            ui.label(
                egui::RichText::new(text)
                    .size(11.0)
                    .color(theme::text_muted()),
            );
        }
    });
    ui.end_row();
}

/// 版面缩略导航图：把公文画成一张小纸，三块分别是版头、主体和版记，点哪块跳哪段。
/// 表单再怎么分组也不如直接指着纸说"我要改这儿"——公文的字段本就一一对应纸上
/// 的固定位置，缩略图是这层对应关系最省事的表达。
pub(crate) fn layout_thumbnail(
    ui: &mut egui::Ui,
    kind: TemplateKind,
    check: &FormCheck,
) -> Option<FormSection> {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(76.0, 106.0), egui::Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, theme::chrome_radius(4), theme::surface());
    painter.rect_stroke(
        rect,
        theme::chrome_radius(4),
        egui::Stroke::new(1.0, theme::border_strong()),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink(5.0);
    // 版头最高、版记最矮，大致是公文在纸上的实际比例。传输单不在纸上，
    // 在缩略图下方单独画一张小单据。
    let ratios = [0.38, 0.36, 0.26];
    let show_transmit = FormSection::Transmit.visible(kind);
    let slip_height = if show_transmit { 13.0 } else { 0.0 };
    let paper_height = inner.height() - slip_height - if show_transmit { 4.0 } else { 0.0 };
    let mut picked = None;
    let mut top = inner.top();
    for (index, section) in [FormSection::Header, FormSection::Body, FormSection::Record]
        .into_iter()
        .enumerate()
    {
        let height = paper_height * ratios[index] - 3.0;
        let zone = egui::Rect::from_min_size(
            egui::pos2(inner.left(), top),
            egui::vec2(inner.width(), height),
        );
        top += height + 4.5;
        let response = ui.interact(
            zone,
            ui.scope_id().with(("form_thumbnail", index)),
            egui::Sense::click(),
        );
        let hovered = response.hovered();
        painter.rect_filled(
            zone,
            theme::chrome_radius(3),
            if hovered {
                theme::accent_soft()
            } else {
                theme::surface_sunk()
            },
        );
        if hovered {
            painter.rect_stroke(
                zone,
                theme::chrome_radius(3),
                egui::Stroke::new(1.0, theme::accent()),
                egui::StrokeKind::Inside,
            );
        }
        thumbnail_marks(&painter, zone, section, kind);
        if check.progress[index].missing() > 0 {
            painter.circle_filled(
                egui::pos2(zone.right() - 4.0, zone.top() + 4.0),
                2.5,
                theme::danger(),
            );
        }
        if response
            .on_hover_text(format!("{}：{}", section.label(), section.hint(kind)))
            .clicked()
        {
            picked = Some(section);
        }
    }
    if show_transmit {
        let zone = egui::Rect::from_min_size(
            egui::pos2(inner.left(), top),
            egui::vec2(inner.width(), slip_height),
        );
        let response = ui.interact(
            zone,
            ui.scope_id()
                .with(("form_thumbnail", FormSection::Transmit.index())),
            egui::Sense::click(),
        );
        let hovered = response.hovered();
        painter.rect_filled(
            zone,
            theme::chrome_radius(2),
            if hovered {
                theme::accent_soft()
            } else {
                theme::surface_sunk()
            },
        );
        if hovered {
            painter.rect_stroke(
                zone,
                theme::chrome_radius(2),
                egui::Stroke::new(1.0, theme::accent()),
                egui::StrokeKind::Inside,
            );
        }
        thumbnail_marks(&painter, zone, FormSection::Transmit, kind);
        if response
            .on_hover_text(format!(
                "{}：{}",
                FormSection::Transmit.label(),
                FormSection::Transmit.hint(kind)
            ))
            .clicked()
        {
            picked = Some(FormSection::Transmit);
        }
    }
    picked
}

/// 缩略图每一块里的示意笔画：版头画红色的机关标志和反线，主体画标题与正文行，
/// 版记画几条短线。没有这些笔画，三个色块看不出是一张公文。
pub(crate) fn thumbnail_marks(
    painter: &egui::Painter,
    zone: egui::Rect,
    section: FormSection,
    kind: TemplateKind,
) {
    let line = |y: f32, left: f32, width: f32, thickness: f32, color: egui::Color32| {
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(zone.left() + left, y),
                egui::vec2(width, thickness),
            ),
            egui::CornerRadius::same(1),
            color,
        );
    };
    let w = zone.width();
    let muted = theme::text_muted();
    match section {
        FormSection::Header => {
            // 密级在左上角，红头居中，下面一条红色反线。
            line(zone.top() + 4.0, 5.0, w * 0.24, 2.0, muted);
            if kind.uses_letter_layout() || kind == TemplateKind::RedHeadApproval {
                line(zone.top() + 12.0, w * 0.16, w * 0.68, 4.5, theme::danger());
                line(zone.bottom() - 9.0, 5.0, w - 10.0, 1.5, theme::danger());
                line(zone.bottom() - 5.0, w * 0.34, w * 0.32, 2.0, muted);
            } else {
                line(zone.top() + 13.0, w * 0.22, w * 0.56, 3.0, muted);
            }
        }
        FormSection::Body => {
            // 主送顶格，标题居中，正文三行。
            line(zone.top() + 4.0, 5.0, w * 0.4, 2.0, muted);
            line(
                zone.top() + 11.0,
                w * 0.28,
                w * 0.44,
                3.0,
                theme::text_soft(),
            );
            for row in 0..3 {
                line(
                    zone.top() + 20.0 + row as f32 * 5.0,
                    5.0,
                    if row == 2 { w * 0.6 } else { w - 10.0 },
                    1.5,
                    muted,
                );
            }
        }
        FormSection::Record => {
            line(zone.top() + 4.0, 5.0, w * 0.46, 1.5, muted);
            line(zone.top() + 10.0, 5.0, w * 0.72, 1.5, muted);
            line(zone.top() + 16.0, 5.0, w * 0.3, 1.5, muted);
        }
        FormSection::Transmit => {
            // 随行单据：居中题名红线，下面两行三列的表格框。
            line(zone.top() + 3.0, w * 0.3, w * 0.4, 1.5, theme::danger());
            let top = zone.top() + 7.0;
            let height = zone.bottom() - 2.0 - top;
            painter.rect_stroke(
                egui::Rect::from_min_size(
                    egui::pos2(zone.left() + 4.0, top),
                    egui::vec2(w - 8.0, height),
                ),
                egui::CornerRadius::same(1),
                egui::Stroke::new(0.75, muted),
                egui::StrokeKind::Inside,
            );
            line(top + height / 2.0, zone.left() + 4.0, w - 8.0, 0.75, muted);
            for column in 1..3 {
                let x = zone.left() + 4.0 + (w - 8.0) * column as f32 / 3.0;
                painter.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(x, top), egui::vec2(0.75, height)),
                    egui::CornerRadius::ZERO,
                    muted,
                );
            }
        }
    }
}

impl DraftPage<'_> {
    pub(crate) fn revalidate(&mut self) {
        crate::units::identity::capture_input(&mut self.doc.draft, &self.config.vocabulary);
        self.doc.warnings = validator::validate(
            &self.doc.draft,
            &self.doc.generated_markdown,
            &self.config.vocabulary,
            &self.config.security_rules,
        )
        .into_iter()
        .map(ReviewNote::from)
        .collect();
        // 重复锚点逐处报、带位置：点一下跳到多出来的那个 `{#id}`。
        self.doc.warnings.extend(validator::research_anchor_notes(
            &self.doc.draft,
            &self.doc.generated_markdown,
        ));
        // 写在标点后面的上标文献引用：点一下跳到那处。
        self.doc.warnings.extend(validator::research_citation_notes(
            &self.doc.draft,
            &self.doc.generated_markdown,
        ));
        // Markdown 行级隐患中 `validator` 未覆盖、又会在导出时静默丢内容的两项
        // （表格数据行多列被截断、代码围栏未闭合吞正文），复用 markdown_check 判据补充提醒。
        for message in crate::markdown_check::export_risk_warnings(
            &self.doc.generated_markdown,
            self.doc.draft.kind,
        ) {
            if !self.doc.warnings.iter().any(|note| note.message == message) {
                self.doc.warnings.push(ReviewNote::from(message));
            }
        }
        // 文字校对与要素校验并列：前者管词语用法，后者管必填与互斥。两边的提示
        // 都带 span，抽屉里点一下就能跳到出问题的那几个字。
        // 用合并过用户覆盖层的词表，而不是内置种子——否则词表页上改了不生效。
        let lexicon = proofread::Lexicon::resolved_shared(&self.config.proofread);
        // 词表自身有问题（列数不对、正则编译不过）时必须说出来。静默少跑几条
        // 规则，用户只会以为"校对没查出问题"，比报错更糟。
        self.doc.warnings.extend(
            lexicon
                .load_warnings
                .iter()
                .map(|warning| ReviewNote::from(format!("校对词表：{warning}"))),
        );
        // 词表与文档级规则的命中不再挤进 `warnings`：它们带 span、有的还带
        // 替换写法，属于「可以逐条确认的修订建议」，走 `revision` 那条总线。
        // `warnings` 只留要素校验、版式实测这类没有改法、只能提请注意的提示。
        //
        // 文档级规则（标题规范、文种越界、数字用法、层级序号、附件一致性）
        // 依赖文档要素，改不得也删不掉，所以不进词表，但同样产出建议。
        let markdown = std::mem::take(&mut self.doc.generated_markdown);
        let masked = crate::document_reference::masked(&markdown);
        let ignored = std::mem::take(&mut self.config.proofread.ignored);
        self.doc.revisions.begin_rule_pass(&markdown);
        self.doc.revisions.push_notes(
            lexicon.check_masked(masked.as_ref()),
            false,
            &markdown,
            &ignored,
        );
        self.doc.revisions.push_notes(
            proofread_rules::check_with_config_masked(
                &self.doc.draft,
                &markdown,
                masked.as_ref(),
                &self.config.proofread,
            ),
            true,
            &markdown,
            &ignored,
        );
        self.doc.revisions.end_rule_pass();
        self.config.proofread.ignored = ignored;
        self.doc.generated_markdown = markdown;
        if self.doc.draft.kind.has_document_number()
            && self.doc.draft.profile.letter_version == LetterVersion::Formal
        {
            let year = self.doc.draft.document_year();
            let code = self.doc.draft.profile.department_code.trim();
            let serial = self
                .doc
                .draft
                .profile
                .document_number
                .trim()
                .parse::<u64>()
                .ok();
            if !year.is_empty()
                && !code.is_empty()
                && let Some(serial) = serial
                && let Some(highest) = self.store.as_deref().and_then(|store| {
                    store
                        .highest_letter_serial(&year, code, self.doc.manuscript_id)
                        .ok()
                        .flatten()
                })
                && serial < highest
            {
                self.doc.warnings.push(
                    format!(
                        "文号流水号 {serial} 低于机关代字“{code}”{year}年度已有最高序号 {highest}"
                    )
                    .into(),
                );
            }
        }
        // 孤行提示来自上一次编译的实测坐标，正文没动过才还算数；正文改过就退回
        // 纯字符宽度的粗估，等下次导出编译再拿准数。两者只能取其一，同时显示
        // 会对同一段落报出两条口径不同的提示。
        if self.doc.proof_markdown == self.doc.generated_markdown
            && !self.doc.proof_markdown.is_empty()
        {
            self.doc
                .warnings
                .extend(self.doc.proof_warnings.iter().cloned());
        } else {
            self.doc.proof_warnings.clear();
            self.doc.proof_markdown.clear();
            self.doc.warnings.extend(validator::estimate_layout_notes(
                &self.doc.generated_markdown,
            ));
        }
        // 只按文案排序去重：同一条提示不该因为 span 差一个字节就重复两遍。
        self.doc.warnings.sort_by(|a, b| a.message.cmp(&b.message));
        self.doc.warnings.dedup_by(|a, b| a.message == b.message);
    }

    /// 起草页各单位下拉框的候选池，按词库的树形顺序排列。
    /// 缩进和标签由 `layout_options` 按实际参与的子集算，这里只提供取值、全称和上级。
    pub(crate) fn unit_pool(&self, external: bool) -> Vec<SelectOption> {
        let display = UnitDisplay::new(&self.config.vocabulary);
        self.config
            .vocabulary
            .iter()
            .filter(|entry| entry.category == VocabularyCategory::Unit)
            .filter(|entry| {
                !entry.canonical.trim().is_empty()
                    && crate::units::identity::available(&self.config.vocabulary, entry)
            })
            .map(|entry| SelectOption {
                full: display.full_name_for(&entry.key(), external),
                parent: crate::units::identity::parent(&self.config.vocabulary, entry)
                    .map(|p| p.key())
                    .unwrap_or_default(),
                label: display.name_for(&entry.key(), external),
                value: entry.key(),
                search_terms: format!(
                    "{} {} {} {}",
                    entry.external_name,
                    entry.abbr,
                    entry.code,
                    entry.aliases.join(" ")
                ),
                depth: 0,
            })
            .collect()
    }

    /// 联系人及其绑定电话，两者始终成对取用。
    pub(crate) fn contacts(&self) -> Vec<(String, String)> {
        self.config
            .vocabulary
            .iter()
            .filter(|entry| entry.category == VocabularyCategory::Person)
            .map(|entry| (entry.key(), entry.phone.trim().to_string()))
            .filter(|(name, _)| !name.is_empty())
            .collect()
    }

    /// 呈报领导取落款单位及其各级上级单位的领导。
    fn leaders_for_signing_units(&self, units: &[String]) -> Vec<(String, String)> {
        if units.is_empty() {
            return self.contacts();
        }
        let display = UnitDisplay::new(&self.config.vocabulary);
        let mut seen = HashSet::new();
        units
            .iter()
            .flat_map(|unit| display.leaders_of(unit))
            .filter(|(name, _)| seen.insert(name.clone()))
            .collect()
    }

    /// 顶部常驻区：文种、稿件版本、套版和版面缩略导航图。这几样决定"这是什么文、
    /// 下面三段里有哪些字段"，属于导航而不是填报，所以不跟着表单一起滚。
    pub(crate) fn form_header_ui(&mut self, ui: &mut egui::Ui, available_width: f32) {
        {
            let style = ui.style_mut();
            style.spacing.interact_size.y = FORM_CONTROL_HEIGHT;
            style.visuals.widgets.inactive.bg_fill = theme::surface();
            style.visuals.widgets.inactive.weak_bg_fill = theme::surface();
        }
        let content_width = available_width.clamp(*CONTENT_WIDTH.start(), *CONTENT_WIDTH.end());
        let field_width =
            (content_width - LABEL_WIDTH - FORM_LAYOUT_GUTTER).max(FORM_FIELD_MIN_WIDTH);
        let old_kind = self.doc.draft.kind;
        let mut chosen_kind = old_kind;

        egui::Grid::new("template_grid")
            .num_columns(2)
            .striped(false)
            .min_row_height(FORM_CONTROL_HEIGHT)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                row_label_with_info(ui, "文档类型", self.doc.draft.kind.description());
                ui.horizontal(|ui| {
                    // 「签字版/盖章版」是整篇稿子的状态而不是纸上的某个部位，
                    // 跟文种并排放在导航区，不占下面三段的行。
                    let versioned = chosen_kind.uses_letter_version();
                    let version_width = if versioned { 92.0 } else { 0.0 };
                    let kind_width = if versioned {
                        (field_width - version_width - 34.0).max(96.0)
                    } else {
                        field_width
                    };
                    egui::ComboBox::from_id_salt("template_kind")
                        .selected_text(chosen_kind.label())
                        .width(kind_width)
                        .show_ui(ui, |ui| {
                            for kind in TemplateKind::ALL {
                                ui.selectable_value(&mut chosen_kind, kind, kind.label());
                            }
                        });
                    if versioned {
                        let tip = match self.doc.draft.kind {
                            TemplateKind::OfficialLetter => {
                                "签字版自动留空函号流水号和成文日期的“日”；盖章版使用填写值。"
                            }
                            TemplateKind::PhoneNotice | TemplateKind::WhitePaper => {
                                "签字版自动留空落款成文日期的“日”；盖章版使用完整日期。"
                            }
                            TemplateKind::RedHeadApproval => {
                                "签字版自动留空发文序号和落款成文日期的“日”；盖章版使用填写值。"
                            }
                            TemplateKind::MeetingAgenda => {
                                "会议议程无落款日期，稿件版本仅用于与其他文种保持一致。"
                            }
                            TemplateKind::MeetingMinutes => {
                                "签字版自动留空纪要编号的序号和印发日期的“日”；盖章版使用填写值。"
                            }
                            // 不能是 unreachable：`versioned` 在文种下拉框渲染之前求值，
                            // 用户点选“普通公文”的那一帧里 kind 已变、versioned 还是旧值 true，
                            // 版本下拉框会残留渲染这一帧，命中这里直接崩溃（曾因 unreachable 崩过）。
                            TemplateKind::PhoneRecord => "电话记录单按实际通话时间记录，不使用公文落款日期。",
                            TemplateKind::PlainDocument => {
                                "普通公文无落款成文日期，稿件版本仅用于与其他文种保持一致。"
                            }
                            TemplateKind::ResearchReport => {
                                "研究报告不使用公文签字版、盖章版状态。"
                            }
                        };
                        egui::ComboBox::from_id_salt("letter_version")
                            .selected_text(self.doc.draft.profile.letter_version.label())
                            .width(version_width)
                            .show_ui(ui, |ui| {
                                for version in LetterVersion::ALL {
                                    ui.selectable_value(
                                        &mut self.doc.draft.profile.letter_version,
                                        version,
                                        version.label(),
                                    );
                                }
                            })
                            .response
                            .on_hover_text(tip);
                    }
                });
                ui.end_row();

                // 套版：原先这个按钮埋在表单最底下，要滚到底才看得见。它其实是
                // 整个填报里最省事的一步——同一个处室发的文，八成字段年年一样。
                if !self.doc.draft.kind.is_research() {
                    row_label_with_info(
                        ui,
                        "套版",
                        "把当前要素存成本文种的默认值；下次新建同类公文自动带出，只需改文号和主送。",
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .add(theme::icon_text_button(
                                theme::Icon::BookmarkCheck,
                                "存为本文种默认",
                            ))
                            .on_hover_text("下次新建本文种时自动带出当前这些要素")
                            .clicked()
                        {
                            self.actions.push(DraftAction::Persist);
                        }
                    });
                    ui.end_row();
                }
            });

        if chosen_kind != old_kind {
            let uncarried =
                kind_switch_uncarried_fields(&self.doc.draft.profile, old_kind, chosen_kind);
            if uncarried.is_empty() {
                self.apply_kind_switch(chosen_kind, true);
            } else {
                self.doc.pending_kind_switch = Some(chosen_kind);
            }
        }
        self.kind_switch_undo_ui(ui);

        if self.doc.draft.kind.is_research() {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("研究报告按内置研究报告规范排版，生成 PDF 与 Word。")
                    .size(11.0)
                    .color(theme::text_soft()),
            );
            return;
        }

        ui.add_space(8.0);
        let check = check_form(&self.doc.draft);
        let kind = self.doc.draft.kind;
        ui.horizontal(|ui| {
            if let Some(section) = layout_thumbnail(ui, kind, &check) {
                self.doc.form_sections.pending_jump = Some(section);
                self.doc.form_sections.open[section.index()] = true;
            }
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new("点纸上的部位，直接跳到那一段要素")
                        .size(11.0)
                        .color(theme::text_soft()),
                );
                ui.add_space(4.0);
                for section in FormSection::ALL {
                    let progress = check.progress[section.index()];
                    if progress.total == 0 {
                        continue;
                    }
                    let missing = progress.missing();
                    let (color, text) = if missing == 0 {
                        (theme::success(), format!("{} 齐了", section.label()))
                    } else {
                        (
                            theme::danger(),
                            format!("{} 缺 {missing} 项", section.label()),
                        )
                    };
                    ui.colored_label(color, egui::RichText::new(text).size(11.0));
                }
            });
        });
        ui.add_space(4.0);
    }

    pub(crate) fn form_ui(&mut self, ui: &mut egui::Ui, available_width: f32) {
        crate::units::identity::capture_input(&mut self.doc.draft, &self.config.vocabulary);
        if let Some(notice) =
            crate::units::identity::snapshot_notice(&self.doc.draft, &self.config.vocabulary)
        {
            ui.colored_label(warn(), notice);
        }
        // 左侧是输入表单，不使用表格的交替行底色。所有可交互控件统一为白色表面和
        // 相同最小高度，避免下拉框与条纹背景融在一起。
        {
            let style = ui.style_mut();
            style.spacing.interact_size.y = FORM_CONTROL_HEIGHT;
            style.visuals.widgets.inactive.bg_fill = theme::surface();
            style.visuals.widgets.inactive.weak_bg_fill = theme::surface();
        }
        if self.doc.draft.kind.is_research() {
            self.research_form_ui(ui, available_width);
            return;
        }
        if self.doc.draft.kind == TemplateKind::PhoneRecord {
            self.phone_record_form_ui(ui, available_width);
            crate::units::identity::capture_input(&mut self.doc.draft, &self.config.vocabulary);
            return;
        }
        let free_text = self.config.allow_free_text;
        // 单位共用一份名录：发文、主送、抄送、承办、落款都从这里选，一律按层级缩进显示。
        let external_names = self.doc.draft.kind == TemplateKind::OfficialLetter
            && self.doc.draft.profile.correspondence_scope == CorrespondenceScope::External;
        let unit_pool = self.unit_pool(external_names);
        let units = layout_options(&unit_pool, None);
        // 公函与红头呈批件分别使用各自的代字，不混用候选项。
        let approval_department_codes =
            plain_options(&units::approval_department_codes(&self.config.vocabulary));
        // 规格 §2.4：一个单位只能占发文、主送、抄送三者之一，勾选时互相禁用。
        let picked_as_recipient = split_units(&self.doc.draft.profile.recipient);
        let picked_as_copy = split_units(&self.doc.draft.profile.copies_to);
        let picked_as_issuing =
            if self.doc.draft.profile.joint_issuance_mode == JointIssuanceMode::Mode1 {
                split_units(&self.doc.draft.profile.joint_issuing_units)
            } else {
                split_units(&self.doc.draft.profile.issuing_unit)
            };
        let blocked_for_recipient = [picked_as_copy.clone(), picked_as_issuing.clone()].concat();
        let blocked_for_copies = [picked_as_recipient.clone(), picked_as_issuing].concat();
        // 规格 §2.3“人随事走”：联系人按承办单位过滤，呈报领导按落款单位过滤。
        let approval = self.doc.draft.kind.is_approval();
        let signing_units = split_units(&self.doc.draft.profile.signing_unit);
        let contacts = if approval {
            self.leaders_for_signing_units(&signing_units)
        } else {
            Vec::new()
        };
        let people_filter_note = if approval && !signing_units.is_empty() {
            match self.doc.draft.kind {
                TemplateKind::WhitePaper => {
                    let units = split_units(&self.doc.draft.profile.signing_unit);
                    if units.is_empty() {
                        None
                    } else {
                        Some(format!(
                            "呈报领导已按落款单位“{}”及其上级领导过滤。",
                            crate::units::identity::display_values(
                                &self.config.vocabulary,
                                &units.join("、")
                            )
                        ))
                    }
                }
                TemplateKind::RedHeadApproval => {
                    let units = split_units(&self.doc.draft.profile.signing_unit);
                    if units.is_empty() {
                        None
                    } else {
                        Some(format!(
                            "呈报领导已按落款单位“{}”及其上级领导过滤；承办联系人在各承办条目内按单位过滤。",
                            crate::units::identity::display_values(
                                &self.config.vocabulary,
                                &units.join("、")
                            )
                        ))
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        let leader_options = contacts
            .iter()
            .map(|(name, _)| {
                let entry = crate::units::identity::resolve(
                    &self.config.vocabulary,
                    VocabularyCategory::Person,
                    name,
                );
                let position = entry.map(|entry| entry.position.trim()).unwrap_or_default();
                let code = entry.map(|entry| entry.code.trim()).unwrap_or_default();
                let label = crate::units::identity::label(&self.config.vocabulary, name);
                let full = if position.is_empty() {
                    label
                } else {
                    format!("{label} {position}")
                };
                let label = if code.is_empty() {
                    full.clone()
                } else {
                    format!("{code} {full}")
                };
                SelectOption {
                    value: name.clone(),
                    search_terms: String::new(),
                    label,
                    full,
                    parent: String::new(),
                    depth: 0,
                }
            })
            .collect::<Vec<_>>();
        let rules = self.config.security_rules.clone();
        let content_width = available_width.clamp(*CONTENT_WIDTH.start(), *CONTENT_WIDTH.end());
        let field_width =
            (content_width - LABEL_WIDTH - FORM_LAYOUT_GUTTER).max(FORM_FIELD_MIN_WIDTH);
        let kind = self.doc.draft.kind;
        let check = check_form(&self.doc.draft);
        let jump = self.doc.form_sections.pending_jump.take();

        // ================= 版头：密级、红头、文号 =================
        let mut open = self.doc.form_sections.open[FormSection::Header.index()];
        let response = section_header_ui(
            ui,
            FormSection::Header,
            kind,
            &mut open,
            check.progress[FormSection::Header.index()],
        );
        if jump == Some(FormSection::Header) {
            response.scroll_to_me(Some(egui::Align::TOP));
        }
        self.doc.form_sections.open[FormSection::Header.index()] = open;
        if open {
            egui::Grid::new("header_grid")
                .num_columns(2)
                .striped(false)
                .min_row_height(FORM_CONTROL_HEIGHT)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    // 密级印在纸的最上面，表单里也放在最上面。密级与保密期限本来
                    // 就是一句话（“机密★20年”），拆成两行只是白白多占一行。
                    let mut level =
                        SecurityLevel::from_marking(&self.doc.draft.profile.security_level);
                    let previous = level;
                    required_row_label(
                        ui,
                        "密级",
                        Some("所有文稿类型必填，默认机密、保密期限20年；不支持“不标注密级”。"),
                    );
                    let half = ((field_width - 6.0) * 0.5).max(84.0);
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("security_level")
                            .selected_text(level.label())
                            .width(half)
                            .show_ui(ui, |ui| {
                                for option in SecurityLevel::ALL {
                                    if option == SecurityLevel::Unmarked {
                                        continue;
                                    }
                                    ui.selectable_value(&mut level, option, option.label());
                                }
                            });
                        if level != previous {
                            self.doc.draft.profile.security_level = level.marking().to_string();
                            self.doc.draft.profile.security_period = rules.default_period(level);
                        }
                        let options = rules.period_options(level);
                        if options.is_empty() {
                            self.doc.draft.profile.security_period.clear();
                        } else {
                            let max_tip = rules.max_years(level).map(|max| {
                                format!(
                                    "{}级公文的保密期限不得超过 {} 年；期限无法确定时选“长期”。",
                                    level.label(),
                                    max
                                )
                            });
                            let period = &mut self.doc.draft.profile.security_period;
                            let combo = egui::ComboBox::from_id_salt("security_period")
                                .selected_text(if period.trim().is_empty() {
                                    "（未选保密期限）"
                                } else {
                                    period.as_str()
                                })
                                .width(half)
                                .show_ui(ui, |ui| {
                                    for option in &options {
                                        if ui
                                            .selectable_label(period.as_str() == option, option)
                                            .clicked()
                                        {
                                            *period = option.clone();
                                        }
                                    }
                                });
                            if let Some(tip) = max_tip {
                                combo.response.on_hover_text(tip);
                            }
                        }
                    });
                    ui.end_row();
                    field_error(ui, &check, "security_level");

                    if let Some(message) =
                        rules.check(level, &self.doc.draft.profile.security_period)
                    {
                        ui.label("");
                        ui.add_sized(
                            [field_width, 20.0],
                            egui::Label::new(egui::RichText::new(message).color(warn()))
                                .wrap_mode(egui::TextWrapMode::Wrap),
                        );
                        ui.end_row();
                    }

                    if kind != TemplateKind::PlainDocument {
                        row_label_with_info(
                            ui,
                            "指人专办",
                            "启用后在密级后空一个全角空格，并以黑体标注“指人专办”；未选择密级时不可用。",
                        );
                        let enabled = level != SecurityLevel::Unmarked;
                        ui.add_enabled(
                            enabled,
                            egui::Checkbox::new(
                                &mut self.doc.draft.profile.special_handling,
                                "启用",
                            ),
                        );
                        ui.end_row();
                    }

                    match kind {
                        TemplateKind::OfficialLetter => {
                            row_label_with_info(
                                ui,
                                "行文范围",
                                "对外行文使用单位规范全称，对内可用惯用简称；它同时决定红头和主送的写法。",
                            );
                            egui::ComboBox::from_id_salt("correspondence_scope")
                                .selected_text(
                                    self.doc.draft.profile.correspondence_scope.label(),
                                )
                                .width(field_width)
                                .show_ui(ui, |ui| {
                                    for scope in CorrespondenceScope::ALL {
                                        ui.selectable_value(
                                            &mut self.doc.draft.profile.correspondence_scope,
                                            scope,
                                            scope.label(),
                                        );
                                    }
                                });
                            ui.end_row();

                            row_label_with_info(
                                ui,
                                "发文方式",
                                "联合发文会把“发文单位”改成多选，并要求指定一个主发文单位用于红头。",
                            );
                            egui::ComboBox::from_id_salt("joint_issuance_mode")
                                .selected_text(self.doc.draft.profile.joint_issuance_mode.label())
                                .width(field_width)
                                .show_ui(ui, |ui| {
                                    for mode in JointIssuanceMode::ALL {
                                        ui.selectable_value(
                                            &mut self.doc.draft.profile.joint_issuance_mode,
                                            mode,
                                            mode.label(),
                                        );
                                    }
                                });
                            ui.end_row();

                            let joint = self.doc.draft.profile.joint_issuance_mode
                                == JointIssuanceMode::Mode1;
                            required_row_label(ui, "发文单位", Some("印在红头上的发文机关标志。"));
                            if joint {
                                if multi_select(
                                    ui,
                                    "joint_issuing_units",
                                    &mut self.doc.draft.profile.joint_issuing_units,
                                    &units,
                                    &self.config.vocabulary,
                                    &[],
                                    "",
                                    &mut self.doc.manual_fields,
                                    free_text,
                                    field_width,
                                ) {
                                    let value = self.doc.draft.profile.joint_issuing_units.clone();
                                    crate::units::identity::refresh_snapshot(&mut self.doc.draft.profile, &self.config.vocabulary, &value);
                                }
                            } else if single_select(
                                ui,
                                "issuing_unit",
                                &mut self.doc.draft.profile.issuing_unit,
                                &units,
                                &self.config.vocabulary,
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                                "使用标准全称",
                            ) {
                                // 规格 §2.1 的代字带出与 §2.4 的互斥剔除都在
                                // apply_field 里，与 AI 建议采纳是同一条写值路径。
                                let value = self.doc.draft.profile.issuing_unit.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::IssuingUnit,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, "issuing_unit");
                            field_error(ui, &check, "joint_issuing_units_count");

                            if joint {
                                let selected_issuing =
                                    split_units(&self.doc.draft.profile.joint_issuing_units);
                                if !selected_issuing
                                    .iter()
                                    .any(|unit| unit == &self.doc.draft.profile.main_issuing_unit)
                                {
                                    self.doc.draft.profile.main_issuing_unit =
                                        selected_issuing.first().cloned().unwrap_or_default();
                                }
                                let display = UnitDisplay::new(&self.config.vocabulary);
                                let issuing_preview = selected_issuing.iter()
                                    .map(|unit| display.full_name_for(unit, external_names))
                                    .collect::<Vec<_>>().join("、");
                                required_row_label(
                                    ui,
                                    "主发文\n单位",
                                    Some(&if issuing_preview.is_empty() {
                                        "用于确定红头主单位；选择联合发文单位后可在此指定。"
                                            .to_string()
                                    } else {
                                        format!("用于确定红头主单位；落款将显示为：{issuing_preview}")
                                    }),
                                );
                                single_select(
                                    ui,
                                    "main_issuing_unit",
                                    &mut self.doc.draft.profile.main_issuing_unit,
                                    &layout_options(&unit_pool, Some(&selected_issuing)),
                                    &self.config.vocabulary,
                                    &mut self.doc.manual_fields,
                                    false,
                                    field_width,
                                    "用于红头",
                                );
                                ui.end_row();
                                field_error(ui, &check, "main_issuing_unit");
                            }

                            element_fields::sync_letter_department_code(
                                &mut self.doc.draft.profile,
                                &self.config.vocabulary,
                            );
                            document_number_row(
                                ui,
                                &mut self.doc.draft.profile,
                                &[],
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                                "例如：X政函",
                                "department_code",
                            );
                            self.issue_number_hint_row(ui, NumberingScheme::Letter, field_width);
                        }
                        TemplateKind::PhoneNotice => {
                            required_row_label(
                                ui,
                                "发文单位",
                                Some("电话通知不设置机关代字、发文序号、抄送及承办联系版记。"),
                            );
                            if single_select(
                                ui,
                                "phone_notice_issuing_unit",
                                &mut self.doc.draft.profile.issuing_unit,
                                &units,
                                &self.config.vocabulary,
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                                "使用标准全称",
                            ) {
                                let value = self.doc.draft.profile.issuing_unit.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::IssuingUnit,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, "phone_notice_issuing_unit");
                        }
                        TemplateKind::RedHeadApproval => {
                            required_row_label(
                                ui,
                                "发文单位",
                                Some("用于首页红色发文机关标志；与承办单位、落款单位分别维护。"),
                            );
                            if single_select(
                                ui,
                                "red_approval_issuing_unit",
                                &mut self.doc.draft.profile.issuing_unit,
                                &units,
                                &self.config.vocabulary,
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                                "使用标准全称",
                            ) {
                                // 呈批代字的带出与互斥剔除都在 apply_field 里。
                                let value = self.doc.draft.profile.issuing_unit.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::IssuingUnit,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, "red_approval_issuing_unit");

                            document_number_row(
                                ui,
                                &mut self.doc.draft.profile,
                                &approval_department_codes,
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                                "例如：X政呈",
                                "red_approval_department_code",
                            );
                            self.issue_number_hint_row(ui, NumberingScheme::Approval, field_width);
                        }
                        TemplateKind::MeetingMinutes => {
                            required_row_label(
                                ui,
                                "发文单位",
                                Some("纪要标志与印发机关默认随它带出。"),
                            );
                            if single_select(
                                ui,
                                "minutes_issuing_unit",
                                &mut self.doc.draft.profile.issuing_unit,
                                &units,
                                &self.config.vocabulary,
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                                "使用标准全称",
                            ) {
                                let value = self.doc.draft.profile.issuing_unit.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::IssuingUnit,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, "minutes_issuing_unit");

                            row_label_with_info(
                                ui,
                                "纪要标志",
                                "版头红字。留空时为「发文单位＋会议纪要」，也可写成「××局局长办公会议纪要」。",
                            );
                            let default_heading = format!(
                                "{}会议纪要",
                                self.doc.draft.profile.issuing_unit.trim()
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.doc.draft.minutes.heading)
                                    .hint_text(default_heading)
                                    .desired_width(field_width),
                            );
                            ui.end_row();

                            minutes_number_row(ui, &mut self.doc.draft.profile);
                            self.issue_number_hint_row(ui, NumberingScheme::Minutes, field_width);
                        }
                        TemplateKind::PhoneRecord | TemplateKind::PlainDocument
                        | TemplateKind::MeetingAgenda
                        | TemplateKind::WhitePaper
                        | TemplateKind::ResearchReport => {
                            ui.label("");
                            ui.weak(match kind {
                                TemplateKind::WhitePaper => "白头件不设红头和文号。",
                                TemplateKind::MeetingAgenda => "会议议程不设红头和文号。",
                                TemplateKind::ResearchReport => "研究报告使用独立封面。",
                                _ => "普通公文不设红头、文号和版记。",
                            });
                            ui.end_row();
                        }
                    }
                });
        }

        ui.add_space(10.0);

        // ================= 主体：主送、标题、正文体例 =================
        let mut open = self.doc.form_sections.open[FormSection::Body.index()];
        let response = section_header_ui(
            ui,
            FormSection::Body,
            kind,
            &mut open,
            check.progress[FormSection::Body.index()],
        );
        if jump == Some(FormSection::Body) {
            response.scroll_to_me(Some(egui::Align::TOP));
        }
        self.doc.form_sections.open[FormSection::Body.index()] = open;
        if open {
            egui::Grid::new("body_grid")
                .num_columns(2)
                .striped(false)
                .min_row_height(FORM_CONTROL_HEIGHT)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    match kind {
                        TemplateKind::OfficialLetter => {
                            let recipient_preview = UnitDisplay::new(&self.config.vocabulary)
                                .join_hierarchical_for(
                                    &split_units(&self.doc.draft.profile.recipient),
                                    external_names,
                                );
                            required_row_label(
                                ui,
                                "主送单位",
                                Some(&if recipient_preview.is_empty() {
                                    "可从标准词库多选；成文时会按单位层级整理名称。".to_string()
                                } else {
                                    format!("成文时将显示为：{recipient_preview}")
                                }),
                            );
                            if multi_select(
                                ui,
                                "recipient",
                                &mut self.doc.draft.profile.recipient,
                                &units,
                                &self.config.vocabulary,
                                &blocked_for_recipient,
                                "已在发文或抄送中选择",
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            ) {
                                let value = self.doc.draft.profile.recipient.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::Recipient,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, "recipient");
                        }
                        TemplateKind::PhoneNotice => {
                            required_row_label(ui, "主送单位", None);
                            if multi_select(
                                ui,
                                "phone_notice_recipient",
                                &mut self.doc.draft.profile.recipient,
                                &units,
                                &self.config.vocabulary,
                                &[],
                                "",
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            ) {
                                let value = self.doc.draft.profile.recipient.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::Recipient,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, "phone_notice_recipient");
                        }
                        TemplateKind::MeetingAgenda => {
                            required_row_label(
                                ui,
                                "会议时间",
                                Some("留空时模型将从写作素材中提取，依据不足时标记待核实。"),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.doc.draft.meeting_time)
                                    .hint_text("例如：2026年8月5日（星期三）14:30")
                                    .desired_width(field_width),
                            );
                            ui.end_row();
                            field_error(ui, &check, "meeting_time");

                            required_row_label(ui, "会议地点", None);
                            ui.add(
                                egui::TextEdit::singleline(
                                    &mut self.doc.draft.profile.meeting_location,
                                )
                                .hint_text("会议室或线上会议")
                                .desired_width(field_width),
                            );
                            ui.end_row();
                            field_error(ui, &check, "meeting_location");

                            required_row_label(ui, "参加人员", None);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.doc.draft.attendees)
                                    .hint_text("人员/单位及范围")
                                    .desired_width(field_width),
                            );
                            ui.end_row();
                            field_error(ui, &check, "attendees");
                        }
                        TemplateKind::MeetingMinutes => {
                            row_label_with_info(
                                ui,
                                "会议时间",
                                "模型据此写正文首段；留空时从素材提取，依据不足时标记待核实。",
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.doc.draft.meeting_time)
                                    .hint_text("例如：2026年8月5日（星期三）14:30")
                                    .desired_width(field_width),
                            );
                            ui.end_row();

                            row_label(ui, "会议地点");
                            ui.add(
                                egui::TextEdit::singleline(
                                    &mut self.doc.draft.profile.meeting_location,
                                )
                                .hint_text("会议室或线上会议")
                                .desired_width(field_width),
                            );
                            ui.end_row();

                            required_row_label(
                                ui,
                                "出席",
                                Some("顿号分隔。都是三字以内的姓名时每行 6 人对齐排列，否则连排。"),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.doc.draft.attendees)
                                    .hint_text("例如：张三、李四、王小明")
                                    .desired_width(field_width),
                            );
                            ui.end_row();
                            field_error(ui, &check, "minutes_attendees");

                            row_label_with_info(ui, "列席", "顿号分隔；留空则不印这一行。");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.doc.draft.minutes.nonvoting)
                                    .hint_text("可留空")
                                    .desired_width(field_width),
                            );
                            ui.end_row();

                            row_label_with_info(ui, "请假", "顿号分隔；留空则不印这一行。");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.doc.draft.minutes.absent)
                                    .hint_text("可留空")
                                    .desired_width(field_width),
                            );
                            ui.end_row();
                        }
                        TemplateKind::WhitePaper | TemplateKind::RedHeadApproval => {
                            let leaders_display = UnitDisplay::new(&self.config.vocabulary)
                                .reporting_leaders(&self.doc.draft.profile.reporting_leaders);
                            let mut leader_tip = people_filter_note.clone().unwrap_or_else(|| {
                                "呈报领导从标准词库中的人员条目选择，可为落款单位的领导或其上级领导。"
                                    .to_string()
                            });
                            if !leaders_display.is_empty() {
                                leader_tip.push_str(&format!(" 成文称谓：{leaders_display}"));
                            }
                            let id = if kind == TemplateKind::WhitePaper {
                                "reporting_leaders"
                            } else {
                                "red_approval_reporting_leaders"
                            };
                            required_row_label(ui, "呈报领导", Some(&leader_tip));
                            if multi_select(
                                ui,
                                id,
                                &mut self.doc.draft.profile.reporting_leaders,
                                &leader_options,
                                &self.config.vocabulary,
                                &[],
                                "",
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            ) {
                                let value = self.doc.draft.profile.reporting_leaders.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::ReportingLeaders,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, id);
                        }
                        TemplateKind::PhoneRecord | TemplateKind::PlainDocument | TemplateKind::ResearchReport => {}
                    }

                    row_label_with_info(
                        ui,
                        "标题提示",
                        "留空则由模型拟题；正文里写了“# 标题”时以正文为准。",
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.doc.draft.title_hint)
                            .hint_text("可留空，由模型拟题")
                            .desired_width(field_width),
                    );
                    ui.end_row();

                    row_label_with_info(
                        ui,
                        "排版风格",
                        "全局紧缩会合并全文最深级标题与紧随正文；节内紧缩以 ## 为边界，合并每节内各自最深级的标题与紧随正文。标题与正文之间不空行才合并，空一行则标题照常单独成段。",
                    );
                    egui::ComboBox::from_id_salt("style_mode")
                        .selected_text(self.doc.draft.profile.style_mode.label())
                        .width(field_width)
                        .show_ui(ui, |ui| {
                            for mode in StyleMode::ALL {
                                ui.selectable_value(
                                    &mut self.doc.draft.profile.style_mode,
                                    mode,
                                    mode.label(),
                                );
                            }
                        });
                    ui.end_row();
                });
        }

        ui.add_space(10.0);

        // ================= 版记：抄送、承办、落款、成文日期 =================
        let mut open = self.doc.form_sections.open[FormSection::Record.index()];
        let response = section_header_ui(
            ui,
            FormSection::Record,
            kind,
            &mut open,
            check.progress[FormSection::Record.index()],
        );
        if jump == Some(FormSection::Record) {
            response.scroll_to_me(Some(egui::Align::TOP));
        }
        self.doc.form_sections.open[FormSection::Record.index()] = open;
        if open {
            egui::Grid::new("record_grid")
                .num_columns(2)
                .striped(false)
                .min_row_height(FORM_CONTROL_HEIGHT)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    match kind {
                        TemplateKind::OfficialLetter => {
                            let copies_preview = UnitDisplay::new(&self.config.vocabulary)
                                .join_hierarchical_for(
                                    &split_units(&self.doc.draft.profile.copies_to),
                                    external_names,
                                );
                            row_label_with_info(
                                ui,
                                "抄送单位",
                                if copies_preview.is_empty() {
                                    "可从标准词库多选；已作为发文或主送单位的名称不能重复选择。"
                                        .to_string()
                                } else {
                                    format!("成文时将显示为：{copies_preview}")
                                },
                            );
                            if multi_select(
                                ui,
                                "copies_to",
                                &mut self.doc.draft.profile.copies_to,
                                &units,
                                &self.config.vocabulary,
                                &blocked_for_copies,
                                "已在发文或主送中选择",
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            ) {
                                let value = self.doc.draft.profile.copies_to.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::CopiesTo,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();

                            let single = self.doc.draft.profile.joint_issuance_mode == JointIssuanceMode::Single;
                            let mut responsible_units = Vec::new();
                            if single && let Some(issuing) = units::identity::resolve(
                                &self.config.vocabulary,
                                VocabularyCategory::Unit,
                                &self.doc.draft.profile.issuing_unit,
                            ) {
                                let issuing_key = issuing.key();
                                // 候选池按树形顺序排列，上级总在下级之前。
                                let mut subtree = HashSet::new();
                                for unit in &unit_pool {
                                    if unit.value == issuing_key || subtree.contains(unit.parent.as_str()) {
                                        subtree.insert(unit.value.as_str());
                                    }
                                }
                                let (mut preferred, other): (Vec<_>, Vec<_>) = units.iter().cloned()
                                    .partition(|unit| subtree.contains(unit.value.as_str()));
                                if let Some(root) = preferred.first_mut() {
                                    let depth = root.depth;
                                    root.label = root.full.clone();
                                    for unit in &mut preferred {
                                        unit.depth = unit.depth.saturating_sub(depth);
                                    }
                                }
                                preferred.extend(other);
                                responsible_units = preferred;
                            }
                            let responsible_units = if responsible_units.is_empty() { &units } else { &responsible_units };
                            row_label_with_info(ui, "承办信息", if single {
                                "每行填写一组承办单位、联系人和电话。优先列出发文单位及其下级单位。"
                            } else {
                                "每行填写一组承办单位、联系人和电话。"
                            });
                            responsible_editor(
                                ui,
                                &mut self.doc.draft.profile,
                                TemplateKind::OfficialLetter,
                                responsible_units,
                                &self.config.vocabulary,
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            );
                            ui.end_row();
                        }
                        TemplateKind::RedHeadApproval => {
                            row_label_with_info(
                                ui,
                                "承办信息",
                                "每行一组承办单位、联系人和电话，最多 4 条；条目增加时首页底栏向上扩展。单位名放不下时自动横向压缩，不换行。",
                            );
                            responsible_editor(
                                ui,
                                &mut self.doc.draft.profile,
                                TemplateKind::RedHeadApproval,
                                &units,
                                &self.config.vocabulary,
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            );
                            ui.end_row();
                            field_error(ui, &check, "red_approval_responsible");

                            required_row_label(
                                ui,
                                "落款单位",
                                Some("与发文单位、承办单位相互独立；落款固定从第二页开始。"),
                            );
                            if multi_select(
                                ui,
                                "red_approval_signing_unit",
                                &mut self.doc.draft.profile.signing_unit,
                                &units,
                                &self.config.vocabulary,
                                &[],
                                "",
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            ) {
                                let value = self.doc.draft.profile.signing_unit.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::SigningUnit,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, "red_approval_signing_unit");

                            row_label_with_info(
                                ui,
                                "落款名称",
                                "可按白头件规则使用单位简称；未维护简称时回落规范名称。",
                            );
                            ui.checkbox(
                                &mut self.doc.draft.profile.use_short_name_for_signature,
                                "使用简称",
                            );
                            ui.end_row();
                        }
                        TemplateKind::WhitePaper => {
                            required_row_label(
                                ui,
                                "落款单位",
                                Some("支持多单位：成文时各单位自上而下分行、行间空一行，便于分别签字。"),
                            );
                            if multi_select(
                                ui,
                                "signing_unit",
                                &mut self.doc.draft.profile.signing_unit,
                                &units,
                                &self.config.vocabulary,
                                &[],
                                "",
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            ) {
                                let value = self.doc.draft.profile.signing_unit.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::SigningUnit,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();
                            field_error(ui, &check, "signing_unit");

                            row_label_with_info(
                                ui,
                                "落款名称",
                                "勾选“使用简称”后落款单位显示词库简称（未维护简称的单位回落规范名称）；\
                                 显示文本少于 5 字时分散对齐到 5 字宽，便于签字。",
                            );
                            ui.horizontal(|ui| {
                                ui.checkbox(
                                    &mut self.doc.draft.profile.use_short_name_for_signature,
                                    "使用简称",
                                );
                                let display = UnitDisplay::new(&self.config.vocabulary);
                                let example = split_units(&self.doc.draft.profile.signing_unit)
                                    .into_iter()
                                    .filter(|unit| !unit.trim().is_empty())
                                    .map(|unit| {
                                        display.signature_name(
                                            &unit,
                                            self.doc.draft.profile.use_short_name_for_signature,
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join("、");
                                if !example.is_empty() {
                                    ui.weak(format!("落款将显示为：{example}"));
                                }
                            });
                            ui.end_row();
                        }
                        TemplateKind::PhoneNotice => {
                            ui.label("");
                            ui.weak("电话通知不设抄送、承办联系版记。");
                            ui.end_row();
                        }
                        TemplateKind::MeetingMinutes => {
                            row_label_with_info(
                                ui,
                                "分送",
                                "分送的领导或人员，顿号分隔；留空则不印这一行。",
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.doc.draft.minutes.distribute)
                                    .hint_text("可留空")
                                    .desired_width(field_width),
                            );
                            ui.end_row();

                            row_label_with_info(
                                ui,
                                "抄送单位",
                                "可从标准词库多选；留空则不印这一行。",
                            );
                            if multi_select(
                                ui,
                                "minutes_copies_to",
                                &mut self.doc.draft.profile.copies_to,
                                &units,
                                &self.config.vocabulary,
                                &[],
                                "",
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                            ) {
                                let value = self.doc.draft.profile.copies_to.clone();
                                element_fields::apply_field(
                                    &mut self.doc.draft,
                                    FieldId::CopiesTo,
                                    &value,
                                    &self.config.vocabulary,
                                );
                            }
                            ui.end_row();

                            required_row_label(
                                ui,
                                "印发机关",
                                Some("留空时取发文单位，一般填办公室。"),
                            );
                            if single_select(
                                ui,
                                "minutes_printing_unit",
                                &mut self.doc.draft.minutes.printing_unit,
                                &units,
                                &self.config.vocabulary,
                                &mut self.doc.manual_fields,
                                free_text,
                                field_width,
                                "留空取发文单位",
                            ) {
                                let value = self.doc.draft.minutes.printing_unit.clone();
                                crate::units::identity::refresh_snapshot(&mut self.doc.draft.profile, &self.config.vocabulary, &value);
                            }
                            ui.end_row();
                            field_error(ui, &check, "minutes_printing_unit");
                        }
                        TemplateKind::PhoneRecord
                        | TemplateKind::MeetingAgenda
                        | TemplateKind::PlainDocument
                        | TemplateKind::ResearchReport => {}
                    }

                    if kind != TemplateKind::PlainDocument {
                        // 会议纪要没有落款，这个日期印在版记里，叫印发日期。
                        if kind == TemplateKind::MeetingMinutes {
                            required_row_label(ui, "印发日期", None);
                        } else {
                            row_label(ui, "成文日期");
                        }
                        ui.horizontal(|ui| {
                            let enabled = !self.doc.draft.date_is_auto;
                            ui.add_enabled(
                                enabled,
                                egui::TextEdit::singleline(&mut self.doc.draft.date)
                                    .hint_text("例如：2026年8月5日")
                                    .desired_width((field_width - 96.0).max(110.0)),
                            );
                            ui.checkbox(&mut self.doc.draft.date_is_auto, "本机日期")
                                .on_hover_text("勾选后每次生成都按本机当天日期刷新");
                        });
                        ui.end_row();
                        field_error(ui, &check, "minutes_date");
                    }

                    if kind.uses_letter_layout()
                        || matches!(kind, TemplateKind::WhitePaper | TemplateKind::MeetingMinutes)
                    {
                        row_label(ui, "打印方式");
                        ui.checkbox(&mut self.doc.draft.profile.duplex_printing, "双面打印")
                            .on_hover_text(
                                "勾选后页码按装订外侧排布：奇数页靠右、偶数页靠左；不勾选时页码居中",
                            );
                        ui.end_row();
                    }

                    if kind.supports_landscape() {
                        row_label(ui, "页面方向");
                        ui.checkbox(&mut self.doc.draft.profile.landscape, "横页排版")
                            .on_hover_text(
                                "勾选后整份文件（含附件）排成横向 A4，装订边在左侧；\
                                 PDF、Word 与预览一致。双面打印请选「短边翻转」",
                            );
                        ui.end_row();
                    }

                    if kind.supports_leader_reading() {
                        row_label(ui, "阅件模式");
                        ui.horizontal(|ui| {
                            let profile = &mut self.doc.draft.profile;
                            ui.checkbox(&mut profile.leader_reading, "领导阅件")
                                .on_hover_text(
                                    "呈阅领导的大字版：正文与层级标题改小二宋体、行距 31.85 磅；\
                                     主标题仍是二号方正小标宋，表格不变。PDF、Word 与预览一致",
                                );
                            ui.add_enabled(
                                profile.leader_reading,
                                egui::Checkbox::new(&mut profile.leader_reading_bold, "加粗"),
                            )
                            .on_hover_text("正文段落整体加粗，行内加粗不再另行区分；层级标题不加粗");
                        });
                        ui.end_row();
                    }

                    // 份号只有公函的版头有位置放，其余文种不显示这一行。
                    if kind.has_copy_numbering() {
                        row_label_with_info(
                            ui,
                            "份号",
                            "涉密件须逐份编号：印几份，纸上就是 01、02……与登记簿一一对应。\
                             不勾选时版头固定排 01，与从前一致。",
                        );
                        // 份数不另设：就是版记那个「共印 N 份」。让人再填一遍，
                        // 两处迟早对不上，而对不上就意味着纸上的份号与登记簿数不齐。
                        let count = crate::export::copy_count(&self.doc.draft);
                        let source = if kind == TemplateKind::MeetingMinutes {
                            "随出席、列席、分送人员与抄送单位自动变"
                        } else {
                            "随主送、抄送、承办单位自动变"
                        };
                        ui.checkbox(&mut self.doc.draft.profile.number_copies, "逐份编号")
                            .on_hover_text(format!("份数取版记的「共印 N 份」，{source}"));
                        ui.end_row();
                        if self.doc.draft.profile.number_copies {
                            ui.label("");
                            ui.weak(format!(
                                "共印 {count} 份 → 导出的 PDF 含 {count} 份，份号 01 至 {}；\
                                 打印时份数请设为 1，否则每份的份号会一模一样。\
                                 Word 版没有份号位，只出一份。",
                                crate::models::format_copy_number(count),
                            ));
                            ui.end_row();
                        }
                    }
                });
        }

        // ================= 传输单：收件人 =================
        // 不在公文纸上，是随公函导出的《传发任务单》：每家接收单位（主送 + 抄送）
        // 登记一个收件人。题名等固定内容在设置页「加密传输单」里维护。
        if FormSection::Transmit.visible(kind) {
            ui.add_space(10.0);
            let mut open = self.doc.form_sections.open[FormSection::Transmit.index()];
            let response = section_header_ui(
                ui,
                FormSection::Transmit,
                kind,
                &mut open,
                check.progress[FormSection::Transmit.index()],
            );
            if jump == Some(FormSection::Transmit) {
                response.scroll_to_me(Some(egui::Align::TOP));
            }
            self.doc.form_sections.open[FormSection::Transmit.index()] = open;
            if open {
                egui::Grid::new("transmit_grid")
                    .num_columns(2)
                    .striped(false)
                    .min_row_height(FORM_CONTROL_HEIGHT)
                    .spacing([10.0, 8.0])
                    .show(ui, |ui| {
                        // 收件人：每家接收单位一个，导出《传发任务单》时按单位带出。
                        let receiving_units =
                            crate::models::receiving_units(&self.doc.draft.profile);
                        if receiving_units.is_empty() {
                            row_label(ui, "收件人");
                            ui.weak("先在主体里填主送单位、在版记里填抄送单位，这里按单位登记收件人。");
                            ui.end_row();
                        } else {
                            // 收件人不算必填：没登记的单子上留白手写，所以不标星号。
                            row_label_with_info(
                                ui,
                                "收件人",
                                "《传发任务单》上的收件人：按单位选人，电话随词条带出；没登记的留白，单子上手写。"
                                    .to_string(),
                            );
                            crate::app::widgets::receiving_contacts_editor(
                                ui,
                                &mut self.doc.draft.profile,
                                &receiving_units,
                                &self.config.vocabulary,
                                external_names,
                                field_width,
                            );
                            ui.end_row();
                        }
                    });
            }
        }

        if kind == TemplateKind::MeetingAgenda {
            ui.add_space(6.0);
            ui.collapsing("查看会议议程固定 Markdown 格式", |ui| {
                ui.monospace(MEETING_AGENDA_MARKDOWN_TEMPLATE);
            });
        }
        ui.add_space(8.0);
        crate::units::identity::capture_input(&mut self.doc.draft, &self.config.vocabulary);
    }
}

impl DraftPage<'_> {
    /// 文号行下方的取号卡：按「单位 + 方案 + 年度」查一次池，显示已用到几号、
    /// 下一号、缺号，并把选中的号写回序号字段。查询请求交给 `create_ui` 在
    /// `form_ui` 之后执行，避免在表单绘制中间开库。
    fn issue_number_hint_row(&mut self, ui: &mut egui::Ui, scheme: NumberingScheme, width: f32) {
        ui.label("");
        ui.vertical(|ui| {
            ui.set_max_width(width);
            ui.set_width(width);
            let unit = ledger::effective_issue_unit(&self.doc.draft).to_string();
            if unit.trim().is_empty() {
                ui.weak("选发文单位后，可按本年台账看已用到几号、下一号是几号。");
                return;
            }
            let year = self.doc.draft.document_year();
            if year.len() != 4 || !year.chars().all(|ch| ch.is_ascii_digit()) {
                ui.weak("填好四位发文年度后，可按台账取号。");
                return;
            }
            let unit_keys = issue_unit_keys(&self.config.vocabulary, &unit);
            let signature = format!("{}|{}|{}", unit_keys.join("\u{1f}"), scheme.as_str(), year);
            if self.doc.issue_hint_request.is_none() && self.doc.issue_hint.signature != signature {
                let display = UnitDisplay::new(&self.config.vocabulary);
                self.doc.issue_hint_request = Some(crate::draft_page::IssueHintRequest {
                    signature,
                    unit_keys,
                    pool_label: format!(
                        "{} · {} · {}",
                        display.full_name(&unit),
                        issue_scheme_label(scheme),
                        year
                    ),
                    scheme,
                    year: year.clone(),
                });
            }
            if self.doc.issue_hint_request.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("正在查台账…");
                });
                return;
            }
            let entries = self.doc.issue_hint.entries.clone();
            let error = self.doc.issue_hint.error.clone();
            let pool_label = self.doc.issue_hint.pool_label.clone();
            if let Some(error) = error {
                ui.colored_label(theme::danger(), error);
                return;
            }
            let current = self.doc.draft.profile.document_number.trim().to_string();
            let formal = self.doc.draft.profile.letter_version == LetterVersion::Formal;
            let mut last: Option<u32> = None;
            let mut present = HashSet::new();
            let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
            for entry in &entries {
                let Ok(value) = entry.serial.trim().parse::<u32>() else {
                    continue;
                };
                last = Some(last.map_or(value, |last| last.max(value)));
                present.insert(value);
                if entry.status != "void" {
                    *counts.entry(value).or_default() += 1;
                }
            }
            let next = last.map_or(1, |last| last + 1);
            let gaps: Vec<u32> = (1..=last.unwrap_or(0))
                .filter(|value| !present.contains(value))
                .take(4)
                .collect();
            let conflict = if current.is_empty() {
                None
            } else {
                entries
                    .iter()
                    .find(|entry| {
                        entry.serial.trim() == current
                            && entry.status != "void"
                            && entry.manuscript_id != self.doc.manuscript_id
                    })
                    .map(|entry| entry.title.clone())
            };
            let duplicates: Vec<u32> = counts
                .iter()
                .filter(|(_, count)| **count > 1)
                .map(|(value, _)| *value)
                .collect();
            let last_text = last.map_or_else(|| "—".to_string(), |last| last.to_string());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("{pool_label} 已用到 {last_text} · 下一号 {next}"))
                        .size(theme::font_sizes::SMALL)
                        .color(theme::text_muted()),
                )
                .wrap(),
            );
            ui.horizontal_wrapped(|ui| {
                if formal {
                    if ui.small_button(format!("填入 {next}")).clicked() {
                        self.doc.draft.profile.document_number = next.to_string();
                    }
                    for gap in &gaps {
                        if ui
                            .small_button(format!("缺号 {gap}"))
                            .on_hover_text("这个号没有登记，可以直接填入")
                            .clicked()
                        {
                            self.doc.draft.profile.document_number = gap.to_string();
                        }
                    }
                }
                if ui.link("打开登记簿").clicked() {
                    self.actions.push(DraftAction::OpenIssueLedger);
                }
            });
            if let Some(conflict) = conflict {
                ui.colored_label(
                    theme::warn(),
                    format!(
                        "当前序号 {current} 已登记给《{}》",
                        if conflict.trim().is_empty() {
                            "同号条目"
                        } else {
                            conflict.trim()
                        }
                    ),
                );
            }
            if !duplicates.is_empty() {
                ui.colored_label(
                    theme::warn(),
                    format!("本池重号：{}", summarize_issue_numbers(&duplicates)),
                );
            }
            if !formal {
                ui.weak("签字版不填序号；切到盖章版后可在这里取号。");
            }
        });
        ui.end_row();
    }

    /// 查一次台账池，填进 `doc.issue_hint`。返回是否真的查过（查过就让界面再画一帧）。
    pub(crate) fn resolve_issue_hint(&mut self) -> bool {
        let Some(request) = self.doc.issue_hint_request.take() else {
            return false;
        };
        let result = self.store.as_deref().map(|store| {
            store.issue_pool_entries(&request.unit_keys, request.scheme, &request.year)
        });
        let hint = match result {
            Some(Ok(entries)) => crate::draft_page::IssueHint {
                signature: request.signature,
                pool_label: request.pool_label,
                entries,
                error: None,
            },
            Some(Err(error)) => crate::draft_page::IssueHint {
                signature: request.signature,
                pool_label: request.pool_label,
                entries: Vec::new(),
                error: Some(format!("查台账失败：{error:#}")),
            },
            None => crate::draft_page::IssueHint {
                signature: request.signature,
                pool_label: request.pool_label,
                entries: Vec::new(),
                error: Some("稿件库不可用，暂时查不了台账。".into()),
            },
        };
        self.doc.issue_hint = hint;
        true
    }

    /// 挂着送批材料的呈批件改成别的文种时提示一句：清单不删，只是面板隐藏，
    /// 改回白头件或红头呈批件即恢复。只在文种切换那一刻查一次库。
    fn notice_hidden_send_package(&mut self, old_kind: TemplateKind) {
        use crate::manuscript::send_package::is_owner_kind;
        if !is_owner_kind(old_kind) || is_owner_kind(self.doc.draft.kind) {
            return;
        }
        let (Some(id), Some(store)) = (self.doc.manuscript_id, self.store.as_deref()) else {
            return;
        };
        let count = store
            .send_package_items(id)
            .map(|items| items.len())
            .unwrap_or(0);
        if count > 0 {
            *self.status = format!(
                "本件挂着 {count} 件送批材料：改成{}后送批材料暂不显示，改回白头件或红头呈批件即恢复。",
                self.doc.draft.kind.label()
            );
        }
    }
}

pub(crate) const MEETING_AGENDA_MARKDOWN_TEMPLATE: &str = r#"# 【会议标题】

一、时间地点：【YYYY年M月D日（星期X）HH:MM，会议地点。】

二、参加人员：【参加人员。】

三、研讨内容：

1. 【第一项议程；】
2. 【第二项议程；】
3. 【最后一项议程。】"#;

fn issue_unit_keys(vocabulary: &[VocabularyEntry], unit: &str) -> Vec<String> {
    let mut keys = vec![unit.trim().to_string()];
    if let Some(entry) = crate::units::identity::resolve(vocabulary, VocabularyCategory::Unit, unit)
    {
        keys.push(entry.key());
        keys.push(entry.canonical.trim().to_string());
        if !entry.code.trim().is_empty() {
            keys.push(entry.code.trim().to_string());
        }
    }
    keys.retain(|key| !key.is_empty());
    keys.sort();
    keys.dedup();
    keys
}

fn issue_scheme_label(scheme: NumberingScheme) -> &'static str {
    match scheme {
        NumberingScheme::Letter => "公函",
        NumberingScheme::Approval => "红头呈批件",
        NumberingScheme::Minutes => "会议纪要",
    }
}

fn summarize_issue_numbers(numbers: &[u32]) -> String {
    numbers
        .iter()
        .take(8)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("、")
}

impl DraftPage<'_> {
    /// 执行文种切换：记录切换前的要素快照（供一键撤销），按用户选择保留或套用默认要素。
    pub(crate) fn apply_kind_switch(&mut self, new_kind: TemplateKind, preserve_filled: bool) {
        if self.doc.read_only() {
            *self.status = "只读稿件不能切换文种，请先退回草稿。".into();
            return;
        }
        if self.doc.draft.kind == new_kind {
            return;
        }
        let old_kind = self.doc.draft.kind;
        let previous_profile = self.doc.draft.profile.clone();
        let previous_manual_fields = self.doc.manual_fields.clone();
        let previous_research_security = self.doc.draft.research.security.clone();
        let previous_research_security_years = self.doc.draft.research.security_years.clone();

        self.doc.draft.kind = new_kind;
        self.doc.proof_warnings.clear();
        self.doc.proof_markdown.clear();
        self.doc.warnings = switch_template_profile(
            self.config,
            &mut self.doc.draft,
            &self.doc.generated_markdown,
            old_kind,
            preserve_filled,
        )
        .into_iter()
        .map(ReviewNote::from)
        .collect();
        self.doc.warnings.extend(validator::estimate_layout_notes(
            &self.doc.generated_markdown,
        ));
        self.doc.output_files.clear();
        self.doc.export_error = None;
        self.notice_hidden_send_package(old_kind);
        self.doc.kind_switch_undo = Some(crate::draft_page::KindSwitchUndo {
            previous_kind: old_kind,
            previous_profile,
            previous_manual_fields,
            previous_research_security,
            previous_research_security_years,
            switched_kind: new_kind,
            switched_profile: self.doc.draft.profile.clone(),
            switched_manual_fields: self.doc.manual_fields.clone(),
            switched_research_security: self.doc.draft.research.security.clone(),
            switched_research_security_years: self.doc.draft.research.security_years.clone(),
        });
        *self.status = format!("已切换为「{}」。", new_kind.label());
    }

    fn kind_switch_undo_ui(&mut self, ui: &mut egui::Ui) {
        if self.doc.read_only() {
            return;
        }
        let valid = self
            .doc
            .kind_switch_undo
            .as_ref()
            .is_some_and(|undo| undo.valid_for(self.doc));
        if !valid {
            self.doc.kind_switch_undo = None;
            return;
        }
        let to_label = self.doc.draft.kind.label();
        ui.horizontal(|ui| {
            if ui
                .small_button("撤销文种切换")
                .on_hover_text(format!("恢复切换到「{to_label}」之前的文种与要素"))
                .clicked()
            {
                self.undo_kind_switch();
            }
            ui.weak(format!("已切换为「{to_label}」，切换后未再改要素时可恢复"));
        });
    }

    pub(crate) fn undo_kind_switch(&mut self) {
        if self.doc.read_only() {
            *self.status = "只读稿件不能撤销文种切换。".into();
            return;
        }
        let Some(undo) = self.doc.kind_switch_undo.take() else {
            return;
        };
        if !undo.valid_for(self.doc) {
            *self.status =
                "文种切换后要素又改动过（含密级或保密期限），没有自动覆盖，请手动核对。".into();
            return;
        }
        self.doc.draft.kind = undo.previous_kind;
        self.doc.draft.profile = undo.previous_profile;
        self.doc.manual_fields = undo.previous_manual_fields;
        self.doc.draft.research.security = undo.previous_research_security;
        self.doc.draft.research.security_years = undo.previous_research_security_years;
        self.config.upsert_profile(self.doc.draft.profile.clone());
        self.doc.proof_warnings.clear();
        self.doc.proof_markdown.clear();
        self.revalidate();
        *self.status = format!(
            "已撤销文种切换，恢复为「{}」。",
            self.doc.draft.kind.label()
        );
    }

    /// 切换文种会丢带不走已填要素时弹确认：让用户在「保留可用要素」与「套用默认套版」之间选。
    pub(crate) fn kind_switch_modal(&mut self, ctx: &egui::Context) {
        let Some(target_kind) = self.doc.pending_kind_switch else {
            return;
        };
        let uncarried =
            kind_switch_uncarried_fields(&self.doc.draft.profile, self.doc.draft.kind, target_kind);
        let mut choice: Option<u8> = None;
        let response = egui::Modal::new(egui::Id::unique(("kind_switch_confirm", self.doc.key)))
            .frame(theme::card())
            .show(ctx, |ui| {
                ui.set_width(430.0);
                ui.heading(format!("切换为「{}」？", target_kind.label()));
                ui.add_space(4.0);
                ui.label("以下当前已填内容不会原样带入新文种的对应字段：");
                ui.add_space(4.0);
                for label in &uncarried {
                    ui.label(format!("· {label}"));
                }
                ui.add_space(6.0);
                ui.weak("原文种已填内容会记入它的默认套版，切回原时可以找回；正文 Markdown 不受切换影响。");
                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    if theme::primary_icon_button(ui, theme::Icon::Check, "保留可用要素并切换").clicked() {
                        choice = Some(1);
                        ui.close();
                    }
                    if ui.button("套用目标文种默认配置").clicked() {
                        choice = Some(2);
                        ui.close();
                    }
                    if ui.button("取消").clicked() {
                        choice = Some(0);
                        ui.close();
                    }
                });
            });
        match choice {
            Some(1) => {
                self.doc.pending_kind_switch = None;
                self.apply_kind_switch(target_kind, true);
            }
            Some(2) => {
                self.doc.pending_kind_switch = None;
                self.apply_kind_switch(target_kind, false);
            }
            _ if response.should_close() => {
                self.doc.pending_kind_switch = None;
            }
            _ => {}
        }
    }
}
