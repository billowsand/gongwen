//! 文种统一规格 `DocTypeSpec`：把散落在 `template.rs` 能力方法、`app.rs` 表单可见性
//! 判断与校验器中的文种属性收进一张纯静态规格表。
//!
//! 本表不带 `cfg`：非 AI 版与 AI 版的表单可见性、能力位与正文列表口径完全一致。
//! AI 建议范围（`element_fields::FieldId::kinds`）刻意窄于表单适用范围，两者是子集
//! 关系，由测试锁住，不在这里混成一张表。

use super::template::{MAX_LETTER_RESPONSIBLE_ROWS, RED_APPROVAL_MAX_RESPONSIBLE, TemplateKind};
use std::str::FromStr;

/// 正文区段对 Markdown 列表（`- ` / `1. `）的口径；各文种的附件区段均允许列表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListPolicy {
    /// 正文与附件区段均可使用列表。
    Allowed,
    /// 正文区段禁用列表（段内枚举写「一是、二是……」），附件区段放行。
    ForbiddenInBody,
    /// 会议议程三节骨架：仅「三、研讨内容：」之后用 `1. ` 列议程事项。
    AgendaItems,
}

/// 表单可见字段矩阵（与 `app.rs` 原 `kind_uses_*` 七张表逐文种一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FormFieldVisibility {
    /// 发文单位（`issuing_unit`）。
    pub issuing: bool,
    /// 主送单位（`recipient`）。
    pub recipient: bool,
    /// 抄送单位（`copies_to`）。
    pub copies: bool,
    /// 呈报领导（`reporting_leaders`）。
    pub leaders: bool,
    /// 落款单位（`signing_unit`）。
    pub signing: bool,
    /// 承办单位与联系人电话（`responsible_unit` 等）。
    pub responsible: bool,
    /// 会议地点（`meeting_location`）。
    pub location: bool,
}

/// 单个文种的统一静态规格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DocTypeSpec {
    /// 与 `check_gongwen_md.py` 的 `KINDS` 键一致的小写连字符标识。
    pub slug: &'static str,
    /// 短名称：`WhitePaper` 为「白头件」，其余文种与 `label()` 一致。
    pub short_label: &'static str,
    pub uses_letter_layout: bool,
    pub is_approval: bool,
    pub is_research: bool,
    pub uses_official_docx: bool,
    pub has_document_number: bool,
    pub has_minutes_number: bool,
    pub has_copy_numbering: bool,
    pub supports_landscape: bool,
    pub supports_leader_reading: bool,
    pub supports_attachments: bool,
    pub supports_lists: bool,
    pub uses_letter_version: bool,
    pub max_responsible_entries: Option<usize>,
    pub list_policy: ListPolicy,
    pub form_fields: FormFieldVisibility,
}

const fn form(
    issuing: bool,
    recipient: bool,
    copies: bool,
    leaders: bool,
    signing: bool,
    responsible: bool,
    location: bool,
) -> FormFieldVisibility {
    FormFieldVisibility {
        issuing,
        recipient,
        copies,
        leaders,
        signing,
        responsible,
        location,
    }
}

const NO_FORM: FormFieldVisibility = form(false, false, false, false, false, false, false);

/// 顺序与 `TemplateKind` 声明顺序一致，读取时按变体显式索引，不依赖判别值转换。
static SPECS: [DocTypeSpec; 9] = [
    // OfficialLetter
    DocTypeSpec {
        slug: "official-letter",
        short_label: "公函",
        uses_letter_layout: true,
        is_approval: false,
        is_research: false,
        uses_official_docx: true,
        has_document_number: true,
        has_minutes_number: false,
        has_copy_numbering: true,
        supports_landscape: false,
        supports_leader_reading: false,
        supports_attachments: true,
        supports_lists: true,
        uses_letter_version: true,
        max_responsible_entries: Some(MAX_LETTER_RESPONSIBLE_ROWS),
        list_policy: ListPolicy::Allowed,
        form_fields: form(true, true, true, false, false, true, false),
    },
    // PhoneNotice
    DocTypeSpec {
        slug: "phone-notice",
        short_label: "电话通知",
        uses_letter_layout: true,
        is_approval: false,
        is_research: false,
        uses_official_docx: true,
        has_document_number: false,
        has_minutes_number: false,
        has_copy_numbering: false,
        supports_landscape: false,
        supports_leader_reading: false,
        supports_attachments: true,
        supports_lists: true,
        uses_letter_version: true,
        max_responsible_entries: None,
        list_policy: ListPolicy::Allowed,
        form_fields: form(true, true, false, false, false, false, false),
    },
    // PhoneRecord
    DocTypeSpec {
        slug: "phone-record",
        short_label: "电话记录单",
        uses_letter_layout: false,
        is_approval: false,
        is_research: false,
        uses_official_docx: true,
        has_document_number: false,
        has_minutes_number: false,
        has_copy_numbering: false,
        supports_landscape: false,
        supports_leader_reading: false,
        supports_attachments: true,
        supports_lists: true,
        uses_letter_version: false,
        max_responsible_entries: None,
        list_policy: ListPolicy::Allowed,
        form_fields: form(false, false, false, false, false, true, false),
    },
    // PlainDocument
    DocTypeSpec {
        slug: "plain-document",
        short_label: "普通公文",
        uses_letter_layout: true,
        is_approval: false,
        is_research: false,
        uses_official_docx: true,
        has_document_number: false,
        has_minutes_number: false,
        has_copy_numbering: false,
        supports_landscape: true,
        supports_leader_reading: true,
        supports_attachments: true,
        supports_lists: true,
        uses_letter_version: false,
        max_responsible_entries: None,
        list_policy: ListPolicy::Allowed,
        form_fields: NO_FORM,
    },
    // MeetingAgenda
    DocTypeSpec {
        slug: "meeting-agenda",
        short_label: "会议议程",
        uses_letter_layout: false,
        is_approval: false,
        is_research: false,
        uses_official_docx: true,
        has_document_number: false,
        has_minutes_number: false,
        has_copy_numbering: false,
        supports_landscape: false,
        supports_leader_reading: false,
        supports_attachments: true,
        supports_lists: false,
        uses_letter_version: true,
        max_responsible_entries: None,
        list_policy: ListPolicy::AgendaItems,
        form_fields: form(false, false, false, false, false, false, true),
    },
    // MeetingMinutes
    DocTypeSpec {
        slug: "meeting-minutes",
        short_label: "会议纪要",
        uses_letter_layout: false,
        is_approval: false,
        is_research: false,
        uses_official_docx: true,
        has_document_number: false,
        has_minutes_number: true,
        has_copy_numbering: true,
        supports_landscape: false,
        supports_leader_reading: false,
        supports_attachments: true,
        supports_lists: false,
        uses_letter_version: true,
        max_responsible_entries: None,
        list_policy: ListPolicy::ForbiddenInBody,
        form_fields: form(true, false, true, false, false, false, true),
    },
    // WhitePaper
    DocTypeSpec {
        slug: "white-paper",
        short_label: "白头件",
        uses_letter_layout: false,
        is_approval: true,
        is_research: false,
        uses_official_docx: true,
        has_document_number: false,
        has_minutes_number: false,
        has_copy_numbering: false,
        supports_landscape: false,
        supports_leader_reading: false,
        supports_attachments: true,
        supports_lists: false,
        uses_letter_version: true,
        max_responsible_entries: None,
        list_policy: ListPolicy::ForbiddenInBody,
        form_fields: form(false, false, false, true, true, false, false),
    },
    // RedHeadApproval
    DocTypeSpec {
        slug: "red-head-approval",
        short_label: "红头呈批件",
        uses_letter_layout: true,
        is_approval: true,
        is_research: false,
        uses_official_docx: true,
        has_document_number: true,
        has_minutes_number: false,
        has_copy_numbering: false,
        supports_landscape: false,
        supports_leader_reading: false,
        supports_attachments: true,
        supports_lists: false,
        uses_letter_version: true,
        max_responsible_entries: Some(RED_APPROVAL_MAX_RESPONSIBLE),
        list_policy: ListPolicy::ForbiddenInBody,
        form_fields: form(true, false, false, true, true, true, false),
    },
    // ResearchReport
    DocTypeSpec {
        slug: "research-report",
        short_label: "研究报告",
        uses_letter_layout: false,
        is_approval: false,
        is_research: true,
        uses_official_docx: false,
        has_document_number: false,
        has_minutes_number: false,
        has_copy_numbering: false,
        supports_landscape: false,
        supports_leader_reading: false,
        supports_attachments: false,
        supports_lists: true,
        uses_letter_version: false,
        max_responsible_entries: None,
        list_policy: ListPolicy::Allowed,
        form_fields: NO_FORM,
    },
];

impl TemplateKind {
    pub(crate) fn spec(self) -> &'static DocTypeSpec {
        let index = match self {
            Self::OfficialLetter => 0,
            Self::PhoneNotice => 1,
            Self::PhoneRecord => 2,
            Self::PlainDocument => 3,
            Self::MeetingAgenda => 4,
            Self::MeetingMinutes => 5,
            Self::WhitePaper => 6,
            Self::RedHeadApproval => 7,
            Self::ResearchReport => 8,
        };
        &SPECS[index]
    }
}

/// 按 `DocTypeSpec::slug`（Python `KINDS` 键）解析文种。
impl FromStr for TemplateKind {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.spec().slug == s)
            .ok_or(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn slugs_match_python_kinds_keys() {
        let slugs: Vec<&str> = TemplateKind::ALL.iter().map(|k| k.spec().slug).collect();
        assert_eq!(
            slugs,
            [
                "official-letter",
                "phone-notice",
                "phone-record",
                "plain-document",
                "meeting-agenda",
                "meeting-minutes",
                "white-paper",
                "red-head-approval",
                "research-report",
            ]
        );
        assert_eq!(slugs.iter().collect::<BTreeSet<_>>().len(), 9);
        for kind in TemplateKind::ALL {
            assert_eq!(kind.spec().slug.parse::<TemplateKind>(), Ok(kind));
        }
        assert!("unknown-kind".parse::<TemplateKind>().is_err());
    }

    #[test]
    fn short_labels_and_capability_delegation_match_legacy() {
        assert_eq!(TemplateKind::WhitePaper.spec().short_label, "白头件");
        assert_eq!(TemplateKind::WhitePaper.label(), "白头件（呈批件）");
        for kind in TemplateKind::ALL {
            let spec = kind.spec();
            if kind != TemplateKind::WhitePaper {
                assert_eq!(spec.short_label, kind.label());
            }
            assert_eq!(kind.uses_letter_layout(), spec.uses_letter_layout);
            assert_eq!(kind.is_approval(), spec.is_approval);
            assert_eq!(kind.is_research(), spec.is_research);
            assert_eq!(kind.uses_official_docx(), spec.uses_official_docx);
            assert_eq!(kind.has_document_number(), spec.has_document_number);
            assert_eq!(kind.has_minutes_number(), spec.has_minutes_number);
            assert_eq!(kind.has_copy_numbering(), spec.has_copy_numbering);
            assert_eq!(kind.supports_landscape(), spec.supports_landscape);
            assert_eq!(kind.supports_leader_reading(), spec.supports_leader_reading);
            assert_eq!(kind.supports_attachments(), spec.supports_attachments);
            assert_eq!(kind.supports_lists(), spec.supports_lists);
            assert_eq!(spec.supports_lists, spec.list_policy == ListPolicy::Allowed);
            assert_eq!(kind.uses_letter_version(), spec.uses_letter_version);
            assert_eq!(kind.max_responsible_entries(), spec.max_responsible_entries);
        }
    }

    #[test]
    fn form_field_visibility_matches_legacy_tables() {
        for kind in TemplateKind::ALL {
            let f = kind.spec().form_fields;
            assert_eq!(
                f.issuing,
                matches!(
                    kind,
                    TemplateKind::OfficialLetter
                        | TemplateKind::PhoneNotice
                        | TemplateKind::RedHeadApproval
                        | TemplateKind::MeetingMinutes
                ),
                "{kind:?} issuing"
            );
            assert_eq!(
                f.recipient,
                matches!(
                    kind,
                    TemplateKind::OfficialLetter | TemplateKind::PhoneNotice
                ),
                "{kind:?} recipient"
            );
            assert_eq!(
                f.copies,
                matches!(
                    kind,
                    TemplateKind::OfficialLetter | TemplateKind::MeetingMinutes
                ),
                "{kind:?} copies"
            );
            assert_eq!(
                f.leaders,
                matches!(
                    kind,
                    TemplateKind::WhitePaper | TemplateKind::RedHeadApproval
                ),
                "{kind:?} leaders"
            );
            assert_eq!(
                f.signing,
                matches!(
                    kind,
                    TemplateKind::WhitePaper | TemplateKind::RedHeadApproval
                ),
                "{kind:?} signing"
            );
            assert_eq!(
                f.responsible,
                matches!(
                    kind,
                    TemplateKind::OfficialLetter
                        | TemplateKind::RedHeadApproval
                        | TemplateKind::PhoneRecord
                ),
                "{kind:?} responsible"
            );
            assert_eq!(
                f.location,
                matches!(
                    kind,
                    TemplateKind::MeetingAgenda | TemplateKind::MeetingMinutes
                ),
                "{kind:?} location"
            );
        }
    }
}
