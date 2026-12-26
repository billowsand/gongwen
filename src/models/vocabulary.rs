//! 公文词表分类、词条与首次建库状态。
//!
//! 由 src/models.rs 拆分而来：本文件是模块 `models::vocabulary`，与其它子模块共享
//! `models` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use serde::{Deserialize, Serialize};

/// 词库只有两种节点：单位是树干，人员是挂在单位下面的末端叶子。
/// 机关代字、简称、是否代章都是单位自身的属性，不再单列分类；
/// 会议地点与规范用语已从词库中移除（前者改为直接填写，后者不再影响成稿）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum VocabularyCategory {
    #[default]
    Unit,
    Person,
}

impl VocabularyCategory {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Unit => "单位",
            Self::Person => "人员",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct VocabularyEntry {
    /// 词条稳定标识。树形界面用它记录展开与选中状态，重排序、改名都不受影响。
    /// `0` 表示尚未分配，载入词库时统一补号。
    pub id: u64,
    /// 永久身份编码。改名、改业务编码、移动与跨机交换均保留。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub identity: String,
    /// 单位的父身份／人员的所属单位身份，旧格式缺省为空。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub owner_identity: String,
    pub category: VocabularyCategory,
    /// 单位的业务／层级编码，人员在其所属单位内的编号；用户填写值保留，空值才补号。
    /// 旧两位层级编码仍兼容，永久关联使用 identity / owner_identity，不靠编号或排序辨人。
    pub code: String,
    pub canonical: String,
    /// 单位专属：对外行文时使用的名称；为空时回退正常名称并由审核给出提醒。
    pub external_name: String,
    pub aliases: Vec<String>,
    pub note: String,
    /// 手机。字段名沿用旧 `phone`，旧配置原样可读；载入时把非手机号迁到
    /// `office_phone`（见 `units::normalize`）。只对 `VocabularyCategory::Person` 有意义。
    pub phone: String,
    /// 办公电话；可以有区号、短号或不带区号，和手机分开维护。
    ///
    /// 这个词条会随稿件快照进入版本哈希。0.10.13 及更早没有这个字段，旧包里的
    /// 版本按不含它的 JSON 计算；这里没有 `skip_serializing_if`，导入旧包时由
    /// `manuscript::sync::LEGACY_VOCABULARY_FIELDS` 按旧写法兼容。新增字段若要
    /// 保持旧包可导入，要么加 `skip_serializing_if`，要么同步登记到那份清单。
    pub office_phone: String,
    /// 人员专属：职务。姓名与职务分开维护，便于白头件按职务合并呈报称谓。
    pub position: String,
    /// 单位专属：上级单位的业务编码兼容列，空串表示顶层；永久关联以 owner_identity 为准。
    /// 旧配置中可能仍是规范名称，载入后由 `units::normalize` 自动迁移。
    pub parent: String,
    /// 单位专属：本单位简称（如“新舆处”），空串时回落规范名称。
    pub abbr: String,
    /// 人员专属：所属单位的业务编码兼容列；“人随事走”按 owner_identity 解析。
    /// 旧配置中可能仍是规范名称，载入后由 `units::normalize` 自动迁移。
    pub unit: String,
    /// 人员专属：允许该人员在公函版记中担任所属单位各级上级单位的承办联系人。
    pub can_handle_parent_unit: bool,
    /// 单位专属：发函代字。保留旧字段名以兼容已有词库，公函选中发文单位时自动带出。
    pub department_code: String,
    /// 单位专属：呈批代字，红头呈批件选中发文单位时自动带出。
    pub approval_department_code: String,
    /// 单位专属：纪要代字。一个单位要么有、要么没有；有就所有纪要都带，
    /// 没有就都排成「〔2026〕3号」。与 `office_phone` 同日加入，旧包兼容规则见上方。
    pub minutes_department_code: String,
    /// 单位专属：职能任务（主要职责、分管事项）。智能体分配任务、推荐责任单位时按它对号。
    pub duties: String,
    /// 人员专属：个人简介（分管领域、专长、经历）。智能体推荐联系人、负责人时参考。
    pub profile: String,
    /// 单位专属：以该单位作为公函落款（联合发文时为主发文单位）时是否自动标注“（代章）”。
    /// 仅公函盖章；电话通知等其他文种不适用，一律不标注。
    pub seal_on_behalf: bool,
    /// 仅供 Markdown 导入合并判断该列是否真实存在；不写入本机配置。
    #[serde(skip)]
    pub(crate) seal_on_behalf_imported: bool,
    /// 同一上级下的显示顺序。层级编码负责表达上下级关系，排序值只负责界面、
    /// 下拉框与导出行的先后，二者分离后才能安全地在中间插入或拖拽排序。
    /// 旧配置没有该字段时为 0，载入整理时按原有顺序自动补齐。
    pub sort_order: u32,
}

/// 首次运行时标准词库的建库状态。单独持久化状态，避免用户已经完成建库后
/// 又清空词库时反复弹出新手引导。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VocabularySetupStatus {
    #[default]
    Pending,
    Completed,
    Skipped,
}

impl VocabularyEntry {
    /// 带类别的持久引用，不与名称、业务编码混用。旧测试／旧数据未补号前保留名称。
    pub(crate) fn key(&self) -> String {
        if self.identity.is_empty() {
            return self.canonical.trim().to_owned();
        }
        format!(
            "@{}:{}",
            if self.category == VocabularyCategory::Unit {
                "unit"
            } else {
                "person"
            },
            self.identity
        )
    }
}
