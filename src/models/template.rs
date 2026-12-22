//! 文种、发文方向、联合行文与模板档案。
//!
//! 由 src/models.rs 拆分而来：本文件是模块 `models::template`，与其它子模块共享
//! `models` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::models::{DraftInput, StyleMode, split_units};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TemplateKind {
    #[default]
    OfficialLetter,
    PhoneNotice,
    PhoneRecord,
    PlainDocument,
    MeetingAgenda,
    MeetingMinutes,
    WhitePaper,
    RedHeadApproval,
    ResearchReport,
}

impl TemplateKind {
    pub const ALL: [Self; 9] = [
        Self::OfficialLetter,
        Self::PhoneNotice,
        Self::PhoneRecord,
        Self::PlainDocument,
        Self::MeetingAgenda,
        Self::MeetingMinutes,
        Self::WhitePaper,
        Self::RedHeadApproval,
        Self::ResearchReport,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::OfficialLetter => "公函",
            Self::PhoneNotice => "电话通知",
            Self::PhoneRecord => "电话记录单",
            Self::PlainDocument => "普通公文",
            Self::MeetingAgenda => "会议议程",
            Self::MeetingMinutes => "会议纪要",
            Self::WhitePaper => "白头件（呈批件）",
            Self::RedHeadApproval => "红头呈批件",
            Self::ResearchReport => "研究报告",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::OfficialLetter => "适用于商洽、征求意见、告知、答复等平行行文",
            Self::PhoneNotice => "沿用函稿版式，但不编函号和底部版记",
            Self::PhoneRecord => "记录收到的电话通知，含来电信息、首长批示栏和拟办建议",
            Self::PlainDocument => "无红头、发文单位、主送单位、落款和版记的纯正文公文",
            Self::MeetingAgenda => "适用于会议时间地点、参会人员和议程安排",
            Self::MeetingMinutes => {
                "红头纪要标志与编号，正文后列出席名单，底部分送、抄送、印发版记"
            }
            Self::WhitePaper => "适用于内部情况报告、请示和领导呈批",
            Self::RedHeadApproval => "带发文单位红头、文号和首页批示栏的内部呈批件",
            Self::ResearchReport => {
                "支持经典研究报告、研究终端与公文格式；封面按文件类型分项目类、研究类，公文格式正文按普通公文排版"
            }
        }
    }

    pub(crate) fn uses_letter_layout(self) -> bool {
        matches!(
            self,
            Self::OfficialLetter | Self::PhoneNotice | Self::PlainDocument | Self::RedHeadApproval
        )
    }

    /// 使用“呈报领导—请示正文”业务结构的文种。
    pub(crate) fn is_approval(self) -> bool {
        matches!(self, Self::WhitePaper | Self::RedHeadApproval)
    }

    /// 研究报告使用独立的 Markdown 扩展、封面元数据和排版模板。
    pub(crate) fn is_research(self) -> bool {
        self == Self::ResearchReport
    }

    /// 走公文 Word 排版链（`export::docx`）的文种；研究报告的 Word 另由 mdx
    /// 的 research 转换器生成，封面与 PDF 同一张网格。
    pub(crate) fn uses_official_docx(self) -> bool {
        !self.is_research()
    }

    /// 使用机关代字、发文年份和发文序号的文种。
    pub(crate) fn has_document_number(self) -> bool {
        matches!(self, Self::OfficialLetter | Self::RedHeadApproval)
    }

    /// 只有年份与序号、没有机关代字的编号（会议纪要的「〔2026〕3号」）。
    /// 与 [`Self::has_document_number`] 分开，免得表单和校验去找代字。
    pub(crate) fn has_minutes_number(self) -> bool {
        self == Self::MeetingMinutes
    }

    /// 版头带份号位的文种。
    ///
    /// 公函的份号排在文号左端；会议纪要的份号顶格占版心第 1 行、密级在第 2 行。
    /// 红头呈批件版式里没有份号位；白头件、会议议程、普通公文的抬头只有密级。
    /// 给它们加份号位是改版式，风险另计，没有一并做。
    pub(crate) fn has_copy_numbering(self) -> bool {
        matches!(self, Self::OfficialLetter | Self::MeetingMinutes)
    }

    /// 可以整份改排横页的文种。只有普通公文：它没有红头、版记和落款，横排不牵动
    /// 这些按竖版心标定过的部件。
    pub(crate) fn supports_landscape(self) -> bool {
        matches!(self, Self::PlainDocument)
    }

    /// 可以排成领导阅件（大字版）的文种。只有普通公文：它没有红头、版记，
    /// 改行距与字号不牵动按竖版心标定过的抬头部件。
    pub(crate) fn supports_leader_reading(self) -> bool {
        matches!(self, Self::PlainDocument)
    }

    /// 是否允许使用内嵌附件区段（`<!-- [附件] -->`）。
    ///
    /// 2026-12-22 用户确认口径：八种公文文种全部允许排版附件区段；研究报告使用
    /// 自己的「附录」（`<!-- [附录] -->`）机制，不叫附件区段。
    pub(crate) fn supports_attachments(self) -> bool {
        !self.is_research()
    }

    /// 是否允许在**正文区段**中通过工具插入 Markdown 列表（`- ` / `1. `）。
    ///
    /// 白头件、红头呈批件与会议纪要段内枚举写「一是、二是……」，会议议程三节骨架只用
    /// `1. ` 议程项，均不开放正文列表工具；各文种的 `<!-- [附件] -->` 附件区段不受此限，
    /// 由功能区按光标所在区段另行放行（与 `check_gongwen_md.py` 的 not in_attachment 一致）。
    pub(crate) fn supports_lists(self) -> bool {
        !matches!(
            self,
            Self::WhitePaper | Self::RedHeadApproval | Self::MeetingMinutes | Self::MeetingAgenda
        )
    }

    /// 是否区分「签字版 / 盖章版」状态（电话记录单、普通公文、研究报告不区分）。
    pub(crate) fn uses_letter_version(self) -> bool {
        !matches!(
            self,
            Self::PhoneRecord | Self::PlainDocument | Self::ResearchReport
        )
    }

    /// 承办条目数量上限。红头呈批件的承办区在首页底部、每条占一行，条目过多会
    /// 把批示框和正文区压没，因此限定 4 条；公函版记同样每条占一行，超过上限
    /// 会把版记挤出页面（PDF）或跨页拆开（Word）；其他文种没有版记承办行。
    pub(crate) fn max_responsible_entries(self) -> Option<usize> {
        match self {
            Self::RedHeadApproval => Some(RED_APPROVAL_MAX_RESPONSIBLE),
            Self::OfficialLetter => Some(MAX_LETTER_RESPONSIBLE_ROWS),
            _ => None,
        }
    }
}

impl fmt::Display for TemplateKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// 带落款稿件的输出状态。预览版保留正式文号和日期位置，但不写入流水号及具体日期。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LetterVersion {
    Preview,
    #[default]
    Formal,
}

impl LetterVersion {
    pub const ALL: [Self; 2] = [Self::Preview, Self::Formal];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Preview => "签字版",
            Self::Formal => "盖章版",
        }
    }
}

/// 公函发文组织方式。预留枚举以便后续继续增加联合发文模式2等规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum JointIssuanceMode {
    #[default]
    Single,
    Mode1,
}

impl JointIssuanceMode {
    pub const ALL: [Self; 2] = [Self::Single, Self::Mode1];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Single => "单独发文",
            Self::Mode1 => "联合发文模式1",
        }
    }
}

/// 联合发文模式 1 是否按“多家单位并列”排版落款：发文单位多于 1 个时才并列。
/// 只剩 1 个（或 0 个）发文单位时回落单独发文的右侧落款，避免孤零零的单位
/// 挤在联合落款的左列。红头、版记等其他联合逻辑不受此函数影响。
pub(crate) fn is_joint_signature(input: &DraftInput) -> bool {
    input.kind == TemplateKind::OfficialLetter
        && input.profile.joint_issuance_mode == JointIssuanceMode::Mode1
        && split_units(&input.profile.joint_issuing_units).len() > 1
}

/// 函稿的行文范围。内部函使用单位正常名称，外部函优先使用单位维护的外部名称。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CorrespondenceScope {
    #[default]
    Internal,
    External,
}

impl CorrespondenceScope {
    pub const ALL: [Self; 2] = [Self::Internal, Self::External];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Internal => "内部",
            Self::External => "外部",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct JointContact {
    /// 承办单位（成对录入时与联系人一一对应）。旧稿件没有该字段时为空串，
    /// 渲染端按索引回落 `joint_responsible_units` 的第 N 个。
    pub unit: String,
    pub name: String,
    pub phone: String,
}

impl JointContact {
    pub(crate) fn has_values(&self) -> bool {
        [&self.unit, &self.name, &self.phone]
            .into_iter()
            .any(|value| !value.trim().is_empty())
    }
}

/// 承办单位、联系人、电话一一对应。
pub type JointResponsibleEntry = JointContact;

/// 公函收件人：每个接收单位一条，收件人与电话填进《传发任务单》。
///
/// 与承办条目一样按单位配对：单位取词条编码（手填时是单位名），姓名取词条
/// 编码，电话随姓名绑定。没有登记收件人的单位留空，导出时留出手写横线。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReceivingContact {
    /// 接收单位（与主送、抄送里的单位一致）。
    pub unit: String,
    /// 收件人（词条编码）。
    pub name: String,
    /// 联系电话（与收件人绑定，也可手填改写）。
    pub phone: String,
}

/// 红头呈批件承办条目数量上限：首页底部承办区每条占一行，超过 4 条会把批示框
/// 和首页正文区挤没，界面按此上限封顶，旧稿件超限时由校验提示。
pub const RED_APPROVAL_MAX_RESPONSIBLE: usize = 4;

/// 公函版记承办信息行数上限。每条占一行、行高约 6.81mm；超过后 Typst 版记会
/// 超出页面被裁掉、Word 版记表可能跨页拆开，界面按此上限封顶，旧稿件超限时
/// 由校验提示。
pub const MAX_LETTER_RESPONSIBLE_ROWS: usize = 8;

/// 传输任务类型（《传发任务单》的题名）默认项。
///
/// 题名说的是「这次传的是什么任务」，不是公文标题——公文标题印在表内的
/// 「标题」一栏里。默认三项：涉密信息加密、公开信息明文、公开信息密文。
/// 用户可在设置页增删，改的是这份字典。
pub const DEFAULT_TRANSMIT_TASKS: [&str; 3] = [
    "涉密信息加密传发任务单",
    "公开信息明文传发任务单",
    "公开信息密文传发任务单",
];

/// 没有登记密级时用的传输任务：公开信息明文。
const TRANSMIT_TASK_PUBLIC: &str = "公开信息明文传发任务单";

/// 有密级时用的传输任务：涉密信息加密。
const TRANSMIT_TASK_SECRET: &str = "涉密信息加密传发任务单";

/// 这份公函用哪个传输任务：取值顺序是——
///
/// 1. 稿件里选过题名（旧稿件遗留的逐稿选择）就用它；
/// 2. 设置页「加密传输单」里选了默认题名就用它；
/// 3. 都没选按密级自动带（有密级 → 涉密信息加密，没密级 → 公开信息明文）。
///
/// 题名选择权在设置页，表单不再逐稿改；这里保留稿件字段只为旧稿件不重出。
pub(crate) fn resolve_transmit_task(
    profile: &TemplateProfile,
    defaults: &crate::models::config::TransmitDefaults,
) -> String {
    for chosen in [profile.transmit_task.trim(), defaults.task.trim()] {
        if !chosen.is_empty() {
            return chosen.to_string();
        }
    }
    if profile.security_level.trim().is_empty() {
        TRANSMIT_TASK_PUBLIC.to_string()
    } else {
        TRANSMIT_TASK_SECRET.to_string()
    }
}

/// 把联合发文承办单位列表与联系人列表归一化成成对条目。
/// 旧稿件联系人未绑承办单位（`unit` 为空）时，按索引回落
/// `joint_responsible_units` 的第 N 个单位，保持版记配对关系。
/// 行数取两者较大值：旧稿件承办单位可能多于联系人，多出来的单位仍要进版记，
/// 不能因为没配联系人就被丢掉。
/// 完全空白（单位与联系人都没填）的占位行会被过滤，避免版记出现空行。
pub(crate) fn joint_responsible_entries(profile: &TemplateProfile) -> Vec<JointResponsibleEntry> {
    profile
        .joint_responsible_rows()
        .into_iter()
        .filter(|entry| !entry.unit.trim().is_empty() || !entry.name.trim().is_empty())
        .collect()
}

/// 从成对承办条目同步 `joint_responsible_units` 与 `joint_contacts`。
pub(crate) fn sync_joint_responsible(
    profile: &mut TemplateProfile,
    entries: &[JointResponsibleEntry],
) {
    profile.joint_contacts = entries.to_vec();
    for row in &mut profile.joint_contacts {
        row.unit = row.unit.trim().to_string();
    }
    profile.joint_responsible_units = profile
        .joint_contacts
        .iter()
        .map(|entry| entry.unit.as_str())
        .filter(|unit| !unit.is_empty())
        .collect::<Vec<_>>()
        .join("、");
}

/// 收文单位清单：主送在前、抄送在后，按身份去重。
///
/// 《传发任务单》与《公文签收记录单》都以它为准：每家单位一份电子传输单，
/// 纸质签收单按它逐行列单位。返回的是身份引用（词条编码或手填的单位名），
/// 显示名由 [`crate::units::UnitDisplay`] 换算。
pub(crate) fn receiving_units(profile: &TemplateProfile) -> Vec<String> {
    let mut units: Vec<String> = Vec::new();
    for unit in split_units(&profile.recipient)
        .into_iter()
        .chain(split_units(&profile.copies_to))
    {
        let unit = unit.trim().to_string();
        if unit.is_empty() || units.iter().any(|seen| seen == &unit) {
            continue;
        }
        units.push(unit);
    }
    units
}

/// 某个接收单位登记的收件人条目。
pub(crate) fn receiving_contact_of<'a>(
    profile: &'a TemplateProfile,
    unit: &str,
) -> Option<&'a ReceivingContact> {
    profile
        .receiving_contacts
        .iter()
        .find(|contact| contact.unit.trim() == unit.trim())
}

/// 按接收单位清单对齐收件人条目：单位还在就保留已填的收件人，新单位补一条空条目，
/// 清单里没有的单位（主送、抄送改动后）被丢弃。返回对齐后的条目。
pub(crate) fn sync_receiving_contacts(
    profile: &mut TemplateProfile,
    units: &[String],
) -> Vec<ReceivingContact> {
    let previous = profile.receiving_contacts.clone();
    let mut synced = Vec::with_capacity(units.len());
    for unit in units {
        let kept = previous
            .iter()
            .find(|contact| contact.unit.trim() == unit.trim())
            .cloned()
            .unwrap_or_default();
        synced.push(ReceivingContact {
            unit: unit.clone(),
            name: kept.name,
            phone: kept.phone,
        });
    }
    profile.receiving_contacts = synced.clone();
    synced
}

/// 份号位宽固定两位；超过 99 份才用三位，避免版头忽宽忽窄。
pub(crate) fn format_copy_number(value: u32) -> String {
    if value < 100 {
        format!("{value:02}")
    } else {
        value.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TemplateProfile {
    pub kind: TemplateKind,
    pub profile_name: String,
    /// 身份引用使用的词条与祖先快照；空时保持旧版本序列化结果。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vocabulary_snapshot: Vec<crate::models::VocabularyEntry>,
    /// 仅函稿使用：内部行文使用正常名称，外部行文优先使用单位外部名称。
    pub correspondence_scope: CorrespondenceScope,
    pub joint_issuance_mode: JointIssuanceMode,
    pub issuing_unit: String,
    pub joint_issuing_units: String,
    pub main_issuing_unit: String,
    pub department_code: String,
    pub recipient: String,
    pub copies_to: String,
    pub responsible_unit: String,
    pub joint_responsible_units: String,
    pub contact_person: String,
    pub contact_phone: String,
    pub joint_contacts: Vec<JointContact>,
    /// 单独发文公函的续行。首行仍用原有的三个字段，兼容旧稿件和单值表单字段。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub additional_responsible_contacts: Vec<JointContact>,
    /// 公函收件人清单：按接收单位（主送 + 抄送）逐个记收件人与电话，
    /// 导出《传发任务单》时按单位取用。空时导出留白手写。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receiving_contacts: Vec<ReceivingContact>,
    /// 本篇公函用的传输任务（《传发任务单》的题名），取自设置页的传输任务字典。
    /// 空时按密级自动带（见 [`resolve_transmit_task`]）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub transmit_task: String,
    pub reporting_leaders: String,
    pub signing_unit: String,
    /// 白头件落款是否使用简称。勾选后落款单位显示词库简称（未维护简称的
    /// 单位回落规范名称）；显示文本少于 5 字时分散对齐到 5 字宽。白头件和红头呈批件生效。
    pub use_short_name_for_signature: bool,
    pub security_level: String,
    pub security_period: String,
    /// 指人专办：勾选后在密级后空一个全角空格并以黑体标注“指人专办”。
    pub special_handling: bool,
    /// 发文字号中的年份。旧稿未保存该字段时由成文日期兼容推导。
    pub document_year: String,
    pub document_number: String,
    pub meeting_location: String,
    pub letter_version: LetterVersion,
    /// 正文排版风格：正常 / 全局紧缩 / 节内紧缩。
    /// 公函、电话通知、白头件、红头呈批件、会议议程均生效。
    pub style_mode: StyleMode,
    /// 函稿按双面方式排版页码：奇数页靠右、偶数页靠左。
    pub duplex_printing: bool,
    /// 逐份编制份号。默认关闭，关闭时版头固定排 01，与从前一致。
    ///
    /// 份数不单独设置——就是版记里那个「共印 N 份」（主送＋抄送＋承办），
    /// 本来就是这份文要印几份，再让人填一遍只会两处对不上。
    pub number_copies: bool,
    /// 整份横页排版（只对普通公文生效，见 [`TemplateKind::supports_landscape`]）：
    /// 横向 A4、左侧装订，正文与附件一律横排。关闭时不写入快照，旧稿校验值不变。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub landscape: bool,
    /// 领导阅件（只对普通公文生效，见 [`TemplateKind::supports_leader_reading`]）：
    /// 呈阅领导的大字版，正文与层级标题改小二、宋体，行距 31.85 磅；主标题与表格
    /// 不变。关闭时不写入快照，旧稿校验值不变。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub leader_reading: bool,
    /// 领导阅件的正文段落整体加粗（行内加粗随之不再另行区分）；不勾不加粗。
    /// 只在 `leader_reading` 打开时生效。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub leader_reading_bold: bool,
}

impl Default for TemplateProfile {
    fn default() -> Self {
        Self {
            kind: TemplateKind::OfficialLetter,
            profile_name: "默认配置".into(),
            vocabulary_snapshot: Vec::new(),
            correspondence_scope: CorrespondenceScope::Internal,
            joint_issuance_mode: JointIssuanceMode::Single,
            issuing_unit: String::new(),
            joint_issuing_units: String::new(),
            main_issuing_unit: String::new(),
            department_code: String::new(),
            recipient: String::new(),
            copies_to: String::new(),
            responsible_unit: String::new(),
            joint_responsible_units: String::new(),
            contact_person: String::new(),
            contact_phone: String::new(),
            joint_contacts: Vec::new(),
            additional_responsible_contacts: Vec::new(),
            receiving_contacts: Vec::new(),
            transmit_task: String::new(),
            reporting_leaders: String::new(),
            signing_unit: String::new(),
            use_short_name_for_signature: false,
            // 密级是所有文稿类型的必要填报项目：默认机密、保密期限 20 年。
            security_level: "机密".into(),
            security_period: "20年".into(),
            special_handling: false,
            document_year: String::new(),
            document_number: String::new(),
            meeting_location: String::new(),
            letter_version: LetterVersion::Formal,
            style_mode: StyleMode::Normal,
            duplex_printing: false,
            number_copies: false,
            landscape: false,
            leader_reading: false,
            leader_reading_bold: false,
        }
    }
}

impl TemplateProfile {
    pub(crate) fn joint_responsible_rows(&self) -> Vec<JointResponsibleEntry> {
        let units = split_units(&self.joint_responsible_units);
        let bound = self
            .joint_contacts
            .iter()
            .map(|entry| entry.unit.trim())
            .filter(|unit| !unit.is_empty());
        if units.iter().map(String::as_str).eq(bound) {
            return self.joint_contacts.clone();
        }
        // 旧版列表按索引配对。现代条目自身带单位，投影省略空单位，不能用于填补空行。
        (0..units.len().max(self.joint_contacts.len()))
            .map(|index| {
                let mut row = self.joint_contacts.get(index).cloned().unwrap_or_default();
                if row.unit.trim().is_empty() {
                    row.unit = units.get(index).cloned().unwrap_or_default();
                }
                row
            })
            .collect()
    }

    pub(crate) fn single_responsible_rows(&self) -> Vec<JointResponsibleEntry> {
        std::iter::once(JointContact {
            unit: self.responsible_unit.clone(),
            name: self.contact_person.clone(),
            phone: self.contact_phone.clone(),
        })
        .chain(self.additional_responsible_contacts.iter().cloned())
        .collect()
    }

    pub(crate) fn single_responsible_entries(&self) -> Vec<JointResponsibleEntry> {
        self.single_responsible_rows()
            .into_iter()
            .filter(JointContact::has_values)
            .collect()
    }

    pub(crate) fn set_single_responsible_rows(&mut self, rows: Vec<JointResponsibleEntry>) {
        let mut rows = rows.into_iter();
        let first = rows.next().unwrap_or_default();
        self.responsible_unit = first.unit;
        self.contact_person = first.name;
        self.contact_phone = first.phone;
        self.additional_responsible_contacts = rows.collect();
    }

    pub(crate) fn letter_responsible_entries(&self) -> Vec<JointResponsibleEntry> {
        if self.joint_issuance_mode == JointIssuanceMode::Mode1 {
            joint_responsible_entries(self)
        } else {
            self.single_responsible_entries()
        }
    }

    /// 版记印数与份号清单共用的承办单位顺序。
    pub(crate) fn letter_responsible_units(&self) -> Vec<String> {
        if self.joint_issuance_mode == JointIssuanceMode::Mode1 {
            split_units(&self.joint_responsible_units)
        } else {
            self.single_responsible_rows()
                .iter()
                .flat_map(|row| split_units(&row.unit))
                .collect()
        }
    }

    pub(crate) fn for_kind(kind: TemplateKind) -> Self {
        Self {
            kind,
            ..Default::default()
        }
    }
}
