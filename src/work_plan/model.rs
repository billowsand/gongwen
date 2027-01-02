//! 路线图与周工作台账的内存模型。
//!
//! 界面加载一份文档后就在内存里改，保存时整份事务写回；因此这里都是可克隆的
//! 纯数据，不带数据库句柄。编号、id 在新建时由程序生成，之后保持稳定。

use super::week;
use crate::time_util::NaiveDate;
use serde::{Deserialize, Serialize};

/// 节点填报状态。默认不进入路线图报表，只用于界面筛选与颜色区分。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    #[default]
    None,
    Todo,
    Doing,
    Done,
    Delayed,
}

impl NodeStatus {
    pub const ALL: [NodeStatus; 5] = [
        Self::None,
        Self::Todo,
        Self::Doing,
        Self::Done,
        Self::Delayed,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Todo => "todo",
            Self::Doing => "doing",
            Self::Done => "done",
            Self::Delayed => "delayed",
        }
    }
    pub fn parse(value: &str) -> Self {
        match value {
            "todo" => Self::Todo,
            "doing" => Self::Doing,
            "done" => Self::Done,
            "delayed" => Self::Delayed,
            _ => Self::None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "未评",
            Self::Todo => "未开始",
            Self::Doing => "进行中",
            Self::Done => "已完成",
            Self::Delayed => "逾期",
        }
    }

    pub fn from_filter_text(value: &str) -> Option<Self> {
        let value = value.trim();
        Self::ALL.into_iter().find(|status| {
            !value.is_empty()
                && (status.label() == value
                    || status.as_str() == value
                    || matches!(
                        (status, value),
                        (Self::Delayed, "延期" | "已延期")
                            | (Self::Todo, "待启")
                            | (Self::Doing, "推进")
                            | (Self::Done, "完成")
                    ))
        })
    }
}

/// 责任单位与责任人一一对应的一行；报表里按行号对齐写入两列。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Responsible {
    pub unit: String,
    pub owner: String,
}

/// 归一化后的责任对：去掉单位和责任人都为空的整空行，单位去掉首尾空白；
/// 责任人去掉首尾空白并清洗两字姓名空格（保留职务括注，存储统一用无空格姓名）。
/// 半空行与多行对应关系保持不变。导入、导出与明细网格共用这一口径。
pub fn normalized_responsible(pairs: &[Responsible]) -> Vec<Responsible> {
    pairs
        .iter()
        .filter(|pair| !(pair.unit.trim().is_empty() && pair.owner.trim().is_empty()))
        .map(|pair| Responsible {
            unit: pair.unit.trim().to_string(),
            owner: normalize_owner_spacing(pair.owner.trim()),
        })
        .collect()
}

/// 同一重点任务内连续节点的一段责任：`start..end` 为传入节点顺序的下标区间（end 不含），
/// `pairs` 为这一段归一化后的责任对。空责任节点各自成段，不参与合并。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResponsibleRun {
    pub start: usize,
    pub end: usize,
    pub pairs: Vec<Responsible>,
}

impl ResponsibleRun {
    /// 连续多个节点共享同一组非空责任时，才值得在表格里纵向合并。
    pub fn mergeable(&self) -> bool {
        self.end.saturating_sub(self.start) > 1 && !self.pairs.is_empty()
    }

    /// 责任单位、责任人两列的导出文本：按行拼接归一化后的非空责任对；空列返回空串。
    /// 责任单位列保留单位原文（可带单位括注）换行拼接；责任人列只写姓名，按展示口径给
    /// 两字姓名加全角空格、三字及以上姓名不加空格，也不写职务括注。
    pub fn columns(&self) -> (String, String) {
        let units = self
            .pairs
            .iter()
            .map(|pair| pair.unit.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let owners = self
            .pairs
            .iter()
            .map(|pair| owner_display_name(&pair.owner))
            .collect::<Vec<_>>()
            .join("\n");
        (units, owners)
    }
}

/// 按传入顺序把节点切成连续责任段：相邻节点归一化责任相同且非空才合并，
/// 空责任节点各自成段。调用方传一个重点任务的节点切片，因此段天然不跨重点任务。
pub fn responsible_runs<'a>(nodes: impl IntoIterator<Item = &'a RoadNode>) -> Vec<ResponsibleRun> {
    let mut runs: Vec<ResponsibleRun> = Vec::new();
    for (index, node) in nodes.into_iter().enumerate() {
        let pairs = normalized_responsible(&node.responsible);
        if let Some(last) = runs.last_mut()
            && !pairs.is_empty()
            && last.pairs == pairs
            && last.end == index
        {
            last.end = index + 1;
            continue;
        }
        runs.push(ResponsibleRun {
            start: index,
            end: index + 1,
            pairs,
        });
    }
    runs
}

/// 检验标准的一条细项：能否打勾确认是判断节点完成的最小粒度。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptItem {
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

/// 路线图节点：报表里的一行（D–I 列），时间节点存储精确到年月日 `YYYY-MM-DD`。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoadNode {
    pub id: String,
    /// 节点任务（样表 D 列，落在「重点任务」合并表头下）。
    pub name: String,
    /// `YYYY-MM-DD`；空表示未填。兼容读取旧版 `due_ym`（`YYYY-MM`）字段。
    #[serde(default, alias = "due_ym")]
    pub due_date: String,
    pub deliverable: String,
    pub acceptance: String,
    #[serde(default)]
    pub acceptance_items: Vec<AcceptItem>,
    pub responsible: Vec<Responsible>,
    pub status: NodeStatus,
}

impl RoadNode {
    /// 检验标准条目：优先取逐条结构，旧数据回退为按换行拆分。
    pub fn acceptance_list(&self) -> Vec<AcceptItem> {
        if !self.acceptance_items.is_empty() {
            return self.acceptance_items.clone();
        }
        self.acceptance
            .split(['\n', '\r'])
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .map(|line| AcceptItem {
                text: line.to_string(),
                done: false,
            })
            .collect()
    }

    /// 条目变化后同步回纯文本字段，保证 Excel 报表与旧数据读取一致。
    pub fn sync_acceptance_text(&mut self) {
        self.acceptance = self
            .acceptance_items
            .iter()
            .map(|item| item.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
    }

    /// 按终稿口径实时推导状态（基准日为当前本机日期）：
    /// 全部达成 → 已完成；未全部达成且到期日早于基准日（到期当天不算延期）→ 已延期；
    /// 部分达成且未过期 → 进行中；未达成且未过期 → 未开始（无检验条目时保留明确的
    /// 人工未评/进行中状态）。
    pub fn effective_status(&self) -> NodeStatus {
        let today = crate::time_util::Local::now().date_naive();
        self.effective_status_at(today)
    }

    /// 可注入基准日期的版本，供导出、同步和确定性测试共用同一规则。
    pub fn effective_status_at(&self, reference: NaiveDate) -> NodeStatus {
        let (total, done) = if !self.acceptance_items.is_empty() {
            (
                self.acceptance_items.len(),
                self.acceptance_items
                    .iter()
                    .filter(|item| item.done)
                    .count(),
            )
        } else {
            (
                self.acceptance
                    .split(['\n', '\r'])
                    .filter(|line| !line.trim().is_empty())
                    .count(),
                0,
            )
        };
        if total > 0 && done == total {
            return NodeStatus::Done;
        }
        if let Some(due) =
            week::parse_due_date(&self.due_date).or_else(|| week::parse_due_input(&self.due_date))
            && due < reference
        {
            return NodeStatus::Delayed;
        }
        if done > 0 {
            return NodeStatus::Doing;
        }
        if total > 0 {
            return NodeStatus::Todo;
        }
        self.status
    }
}

/// 未指定责任人的稳定筛选键（仅内存筛选使用，不写入业务 JSON）。
pub const UNASSIGNED_OWNER_KEY: &str = "\u{1e}unassigned";
/// 未分组周任务的稳定筛选键（空 `group_id` 本身同时代表“不限组别”，故用显式键区分）。
pub const UNGROUPED_GROUP_KEY: &str = "\u{1e}ungrouped";

/// 从第一个职务括注起始符处切开责任人文本：`.0` 为姓名部分，`.1` 为从括注起原样保留的后缀；
/// 没有括注时 `.1` 为空。姓名与括注的切分口径对短名、职务与空格清洗一致。
fn split_owner_annotation(raw: &str) -> (&str, &str) {
    match raw.find(['（', '(']) {
        Some(index) => (&raw[..index], &raw[index..]),
        None => (raw, ""),
    }
}

/// 责任人显示名：去掉表格里常见的“（职务 / 单位）”括注，保留可辨认的姓名。
pub fn owner_short_name(raw: &str) -> String {
    let raw = raw.trim();
    let short = split_owner_annotation(raw).0.trim();
    if short.is_empty() {
        raw.to_string()
    } else {
        short.to_string()
    }
}

/// 责任人括注里的职务 / 单位；没有括注时返回空串。
pub fn owner_role(raw: &str) -> String {
    let raw = raw.trim();
    let (_, annotation) = split_owner_annotation(raw);
    let role = annotation
        .strip_prefix('（')
        .or_else(|| annotation.strip_prefix('('))
        .unwrap_or(annotation);
    role.strip_suffix('）')
        .or_else(|| role.strip_suffix(')'))
        .unwrap_or(role)
        .trim()
        .to_string()
}

/// 姓名部分里的常见多人分隔符；只在这些字符处切 token，分隔符原样保留。
const OWNER_NAME_SEPARATORS: [char; 8] = ['、', '，', ',', '；', ';', '/', '\n', '\r'];

/// 按多人分隔符切分姓名部分，并用 `map_token` 改写每个姓名 token；分隔符原样保留。
fn map_owner_name_tokens(name: &str, mut map_token: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(name.len());
    let mut token = String::new();
    for ch in name.chars() {
        if OWNER_NAME_SEPARATORS.contains(&ch) {
            out.push_str(&map_token(&token));
            token.clear();
            out.push(ch);
        } else {
            token.push(ch);
        }
    }
    out.push_str(&map_token(&token));
    out
}

/// 非空白字符恰好两个的两字姓名返回（首字，次字）；其余 token 返回 `None`。
fn two_char_owner_name(token: &str) -> Option<(char, char)> {
    let mut chars = token.chars().filter(|ch| !ch.is_whitespace());
    let first = chars.next()?;
    let second = chars.next()?;
    chars.next().is_none().then_some((first, second))
}

/// 改写单个姓名 token：两字姓名用 `joiner` 连接两个字（存储传空串、展示 / 导出传全角空格），
/// 其余 token 只去首尾空白。
fn rewrite_owner_token(token: &str, joiner: &str) -> String {
    match two_char_owner_name(token) {
        Some((first, second)) => format!("{first}{joiner}{second}"),
        None => token.trim().to_string(),
    }
}

/// 清洗责任人存储文本里的两字姓名空格：只处理第一个职务括注之前的姓名部分，括注原文原样保留；
/// 姓名部分按多人分隔符切 token，非空白字符恰好两个的 token 去掉所有空白拼成两字，其余仅去首尾空白。
/// 空串或全空白返回空串。
///
/// 两字姓名的全角空格只用于展示与导出，存储统一用无空格姓名。
pub fn normalize_owner_spacing(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    let (name, annotation) = split_owner_annotation(raw);
    let name = map_owner_name_tokens(name, |token| rewrite_owner_token(token, ""));
    format!("{name}{annotation}")
}

/// 展示 / 导出用责任人姓名：先沿用 `owner_short_name` 去掉职务括注，再按同样分隔符切 token；
/// 非空白字符恰好两个的 token 输出「首字 + 全角空格 + 次字」，其余仅去首尾空白；空串返回空串。
///
/// 两字姓名的全角空格只用于展示与导出，存储统一用无空格姓名；三字及以上姓名不加空格。
pub fn owner_display_name(raw: &str) -> String {
    let short = owner_short_name(raw);
    map_owner_name_tokens(&short, |token| rewrite_owner_token(token, "\u{3000}"))
}

/// 负责人分组的稳定身份键：同名不同职务/单位不串人，完全相同的「姓名+括注」归为一组。
pub fn owner_identity_key(raw: &str) -> String {
    format!("{}\u{1f}{}", owner_short_name(raw), owner_role(raw))
}

/// 按常见分隔符拆分多人姓名，但忽略括号内的分隔符（如「张三（教务、学工）」）。
pub fn split_owner_names(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for ch in raw.chars() {
        match ch {
            '（' | '(' | '[' | '【' => {
                depth += 1;
                current.push(ch);
            }
            '）' | ')' | ']' | '】' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            '、' | '，' | ',' | '；' | ';' | '\n' | '\r' | '/' if depth == 0 => {
                let part = current.trim();
                if !part.is_empty() && !parts.iter().any(|item| item == part) {
                    parts.push(part.to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let part = current.trim();
    if !part.is_empty() && !parts.iter().any(|item| item == part) {
        parts.push(part.to_string());
    }
    parts
}

/// 周任务在展示/筛选层看到的个人负责人列表（支持一格写多人，不改原存储数组）。
pub fn week_task_owner_names(task: &WeekTask) -> Vec<String> {
    let mut names = Vec::new();
    for raw in &task.owners {
        for name in split_owner_names(raw) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// 路线图节点在展示/筛选层看到的个人负责人列表；单位仍按原 `responsible` 行保存。
pub fn road_node_owner_names(node: &RoadNode) -> Vec<String> {
    let mut names = Vec::new();
    for pair in &node.responsible {
        for name in split_owner_names(&pair.owner) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

pub fn week_task_matches_owner_key(task: &WeekTask, key: &str) -> bool {
    if key == UNASSIGNED_OWNER_KEY {
        return week_task_owner_names(task).is_empty();
    }
    week_task_owner_names(task)
        .iter()
        .any(|name| owner_identity_key(name) == key)
}

/// 重点任务：报表里编号 / 子类别 / 重点任务三列纵向合并的一组节点。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoadTask {
    pub id: String,
    pub code: String,
    pub subcategory: String,
    pub name: String,
    pub nodes: Vec<RoadNode>,
}

/// 类别：报表里单独占一行的通栏分组（如「一、能力线(15项任务，42个节点)」）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoadCategory {
    pub id: String,
    pub name: String,
    pub tasks: Vec<RoadTask>,
}

/// 一份路线图文档；年度与专项不区分，靠标题区分。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoadmapDoc {
    pub id: String,
    pub title: String,
    pub note: String,
    #[serde(skip)]
    pub created_at: String,
    #[serde(skip)]
    pub updated_at: String,
    #[serde(skip)]
    pub revision: i64,
    #[serde(skip)]
    pub manuscript_id: i64,
    #[serde(default)]
    pub categories: Vec<RoadCategory>,
}

impl RoadmapDoc {
    /// 新建一份空白路线图。
    pub fn blank(title: impl Into<String>) -> Self {
        let now = crate::time_util::Local::now().to_rfc3339();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: title.into(),
            note: String::new(),
            created_at: now.clone(),
            updated_at: now,
            revision: 1,
            manuscript_id: 0,
            categories: Vec::new(),
        }
    }

    /// 把所有节点的日期字段规范为 `YYYY-MM-DD`（旧版 `YYYY-MM` 补月末，非标准原文保留）。
    pub fn normalize_due_dates(&mut self) {
        for category in &mut self.categories {
            for task in &mut category.tasks {
                for node in &mut task.nodes {
                    node.due_date = week::normalize_due_date(&node.due_date);
                }
            }
        }
    }

    /// 文档里的任务数与节点数，供文档列表与分组计数使用。
    pub fn counts(&self) -> (usize, usize) {
        let mut tasks = 0;
        let mut nodes = 0;
        for category in &self.categories {
            tasks += category.tasks.len();
            nodes += category
                .tasks
                .iter()
                .map(|task| task.nodes.len())
                .sum::<usize>();
        }
        (tasks, nodes)
    }
}

/// 周条目的三种填报状态，对应样表图例的三色；不评则不着色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeekStatus {
    #[default]
    None,
    /// 绿：正常推进/阶段完成。
    Normal,
    /// 橙：推进有难度/需关注。
    Watch,
    /// 红：节点滞后/未完成。
    Lag,
}

impl WeekStatus {
    pub const ALL: [WeekStatus; 4] = [Self::None, Self::Normal, Self::Watch, Self::Lag];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Normal => "normal",
            Self::Watch => "watch",
            Self::Lag => "lag",
        }
    }
    pub fn parse(value: &str) -> Self {
        match value {
            "normal" => Self::Normal,
            "watch" => Self::Watch,
            "lag" => Self::Lag,
            _ => Self::None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "未评",
            Self::Normal => "正常推进/阶段完成",
            Self::Watch => "推进有难度/需关注",
            Self::Lag => "节点滞后/未完成",
        }
    }

    /// 状态列与卡片胶囊里的统一短标签。
    pub fn short_label(self) -> &'static str {
        match self {
            Self::None => "未评",
            Self::Normal => "正常",
            Self::Watch => "关注",
            Self::Lag => "滞后",
        }
    }

    pub fn from_filter_text(value: &str) -> Option<Self> {
        let value = value.trim();
        Self::ALL.into_iter().find(|status| {
            !value.is_empty()
                && (status.label() == value
                    || status.short_label() == value
                    || status.as_str() == value)
        })
    }
    /// 样表图例的三色底色。
    pub fn rgb(self) -> Option<u32> {
        match self {
            Self::Normal => Some(0x92D050),
            Self::Watch => Some(0xFFC000),
            Self::Lag => Some(0xFF3300),
            Self::None => None,
        }
    }
}

/// 周工作台账里的组别（报表 A 列纵向合并的一组）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeekGroup {
    pub id: String,
    pub name: String,
}

/// 周台账任务主档；每周的填报内容在 [`WeekEntry`] 里。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeekTask {
    pub id: String,
    pub group_id: String,
    pub code: String,
    pub name: String,
    pub source: String,
    pub owners: Vec<String>,
    pub archived: bool,
}

/// 一个任务在某一周（周一日期 `YYYY-MM-DD`）的填报内容。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeekEntry {
    pub task_id: String,
    pub week_start: String,
    pub plan: String,
    pub exec: String,
    pub status: WeekStatus,
}

impl WeekEntry {
    pub fn is_empty(&self) -> bool {
        self.plan.trim().is_empty()
            && self.exec.trim().is_empty()
            && self.status == WeekStatus::None
    }
}

/// 一份周工作台账；可建多份，按团队或业务分开维护。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeeklyDoc {
    pub id: String,
    pub title: String,
    pub note: String,
    #[serde(skip)]
    pub created_at: String,
    #[serde(skip)]
    pub updated_at: String,
    #[serde(skip)]
    pub revision: i64,
    #[serde(skip)]
    pub manuscript_id: i64,
    #[serde(default)]
    pub groups: Vec<WeekGroup>,
    #[serde(default)]
    pub tasks: Vec<WeekTask>,
    #[serde(default)]
    pub entries: Vec<WeekEntry>,
}

impl WeeklyDoc {
    pub fn blank(title: impl Into<String>) -> Self {
        let now = crate::time_util::Local::now().to_rfc3339();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: title.into(),
            note: String::new(),
            created_at: now.clone(),
            updated_at: now,
            revision: 1,
            manuscript_id: 0,
            groups: Vec::new(),
            tasks: Vec::new(),
            entries: Vec::new(),
        }
    }

    pub fn entry(&self, task_id: &str, week_start: &str) -> Option<&WeekEntry> {
        self.entries
            .iter()
            .find(|entry| entry.task_id == task_id && entry.week_start == week_start)
    }

    #[cfg(test)]
    pub fn entry_mut(&mut self, task_id: &str, week_start: &str) -> &mut WeekEntry {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.task_id == task_id && entry.week_start == week_start)
        {
            return &mut self.entries[index];
        }
        self.entries.push(WeekEntry {
            task_id: task_id.to_string(),
            week_start: week_start.to_string(),
            ..WeekEntry::default()
        });
        self.entries.last_mut().expect("刚插入的条目")
    }

    pub fn group_name(&self, group_id: &str) -> &str {
        self.groups
            .iter()
            .find(|group| group.id == group_id)
            .map(|group| group.name.as_str())
            .unwrap_or("")
    }

    /// 把周条目整理成规范形式：可解析的日期统一归到周一，去掉空条目与已删除任务留下的
    /// 孤立条目，同键重复项合并非空文本与状态（不静默丢填报），再按
    /// `(task_id, week_start)` 排序。规范化后的 JSON 载荷与数据库回读结果一致。
    pub fn normalize_entries(&mut self) {
        let tasks: std::collections::HashSet<&str> =
            self.tasks.iter().map(|task| task.id.as_str()).collect();
        let mut by_key: std::collections::BTreeMap<(String, String), WeekEntry> =
            std::collections::BTreeMap::new();
        for mut entry in std::mem::take(&mut self.entries) {
            if entry.is_empty() || !tasks.contains(entry.task_id.as_str()) {
                continue;
            }
            entry.week_start = week::normalize_week_start(&entry.week_start);
            if crate::work_plan::week::parse_date(&entry.week_start).is_none() {
                continue;
            }
            if let Some(existing) =
                by_key.get_mut(&(entry.task_id.clone(), entry.week_start.clone()))
            {
                if existing.plan.trim().is_empty() {
                    existing.plan = entry.plan;
                } else if !entry.plan.trim().is_empty() && !existing.plan.contains(&entry.plan) {
                    existing.plan = format!("{}\n{}", existing.plan, entry.plan);
                }
                if existing.exec.trim().is_empty() {
                    existing.exec = entry.exec;
                } else if !entry.exec.trim().is_empty() && !existing.exec.contains(&entry.exec) {
                    existing.exec = format!("{}\n{}", existing.exec, entry.exec);
                }
                if existing.status == WeekStatus::None && entry.status != WeekStatus::None {
                    existing.status = entry.status;
                }
            } else {
                by_key.insert((entry.task_id.clone(), entry.week_start.clone()), entry);
            }
        }
        self.entries = by_key.into_values().collect();
    }

    pub fn canonicalized(&self) -> Self {
        let mut copy = self.clone();
        copy.normalize_entries();
        copy
    }

    /// 这份台账里出现过填报内容的所有周（周一日期，升序）。
    pub fn used_weeks(&self) -> Vec<String> {
        let mut weeks: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| !entry.is_empty())
            .map(|entry| entry.week_start.clone())
            .collect();
        weeks.sort();
        weeks.dedup();
        weeks
    }
}

/// 计划版本与同步载荷：整份计划的规范化 JSON（不含时间戳、版本号与稿件壳字段）。
pub fn encode_roadmap(doc: &RoadmapDoc) -> anyhow::Result<String> {
    Ok(serde_json::to_string(doc)?)
}

pub fn encode_weekly(doc: &WeeklyDoc) -> anyhow::Result<String> {
    Ok(serde_json::to_string(&doc.canonicalized())?)
}

pub fn decode_roadmap(payload: &str) -> anyhow::Result<RoadmapDoc> {
    let mut doc: RoadmapDoc = serde_json::from_str(payload)?;
    doc.normalize_due_dates();
    Ok(doc)
}

pub fn decode_weekly(payload: &str) -> anyhow::Result<WeeklyDoc> {
    let mut doc: WeeklyDoc = serde_json::from_str(payload)?;
    doc.normalize_entries();
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_status_follows_due_day_and_acceptance_rules() {
        let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let mut node = RoadNode {
            due_date: "2026-12-31".into(),
            acceptance_items: vec![
                AcceptItem {
                    text: "甲".into(),
                    done: true,
                },
                AcceptItem {
                    text: "乙".into(),
                    done: false,
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            node.effective_status_at(day(2027, 1, 1)),
            NodeStatus::Delayed
        );
        // 到期日当天仍未过期。
        assert_eq!(
            node.effective_status_at(day(2026, 12, 31)),
            NodeStatus::Doing
        );
        assert_eq!(
            node.effective_status_at(day(2026, 12, 15)),
            NodeStatus::Doing
        );
        node.acceptance_items[1].done = true;
        assert_eq!(node.effective_status_at(day(2027, 1, 1)), NodeStatus::Done);

        let mut unassessed = RoadNode {
            due_date: "2027-06-15".into(),
            status: NodeStatus::None,
            ..Default::default()
        };
        assert_eq!(
            unassessed.effective_status_at(day(2027, 1, 1)),
            NodeStatus::None
        );
        // 手工录到 6 月 15 日的节点 6 月 16 日即延期。
        unassessed.due_date = "2027-06-15".into();
        assert_eq!(
            unassessed.effective_status_at(day(2027, 6, 15)),
            NodeStatus::None
        );
        assert_eq!(
            unassessed.effective_status_at(day(2027, 6, 16)),
            NodeStatus::Delayed
        );
        unassessed.due_date = "2026-12".into();
        assert_eq!(
            unassessed.effective_status_at(day(2026, 12, 31)),
            NodeStatus::None,
            "临时 YYYY-MM 输入也按月末兜底，月末当天未延期"
        );
        assert_eq!(
            unassessed.effective_status_at(day(2027, 1, 1)),
            NodeStatus::Delayed
        );
    }

    #[test]
    fn legacy_due_ym_json_decodes_to_month_end() {
        let payload = r#"{
            "id":"r1","title":"旧路线图","note":"",
            "categories":[{"id":"c1","name":"甲","tasks":[{"id":"t1","code":"1","subcategory":"","name":"任务",
                "nodes":[
                    {"id":"n1","name":"二月节点","due_ym":"2024-02","deliverable":"","acceptance":"","responsible":[],"status":"none"},
                    {"id":"n2","name":"六月节点","due_ym":"2026-06","deliverable":"","acceptance":"","responsible":[],"status":"none"},
                    {"id":"n3","name":"待定节点","due_ym":"待定","deliverable":"","acceptance":"","responsible":[],"status":"todo"}
                ]}]}]
        }"#;
        let doc = decode_roadmap(payload).unwrap();
        let nodes = &doc.categories[0].tasks[0].nodes;
        assert_eq!(nodes[0].due_date, "2024-02-29");
        assert_eq!(nodes[1].due_date, "2026-06-30");
        assert_eq!(nodes[2].due_date, "待定");
        let encoded = encode_roadmap(&doc).unwrap();
        assert!(encoded.contains("\"due_date\":\"2026-06-30\""));
        assert!(!encoded.contains("due_ym"));
    }

    #[test]
    fn owner_splitting_and_partial_pairs_keep_identity() {
        assert_eq!(
            split_owner_names("张三（教务、学工）、李四, 王五/赵六"),
            vec!["张三（教务、学工）", "李四", "王五", "赵六"]
        );
        assert_ne!(
            owner_identity_key("张伟（教务处）"),
            owner_identity_key("张伟（后勤处）")
        );
        let node = RoadNode {
            responsible: vec![
                Responsible {
                    unit: "工程办".into(),
                    owner: String::new(),
                },
                Responsible {
                    unit: "办公室".into(),
                    owner: "张三、李四".into(),
                },
            ],
            ..Default::default()
        };
        assert_eq!(road_node_owner_names(&node), vec!["张三", "李四"]);
        assert_eq!(node.responsible.len(), 2, "不改存储责任行数");
    }

    #[test]
    fn owner_spacing_normalization_cleans_two_char_name_whitespace_only() {
        for (raw, expected) in [
            ("周明（课程建设负责人）", "周明（课程建设负责人）"),
            ("张　三（教务处长）", "张三（教务处长）"),
            ("张　三、李　四", "张三、李四"),
            ("王敏华", "王敏华"),
            ("张　三", "张三"),
            ("张  三", "张三"),
            ("张 三", "张三"),
            ("张\t三", "张三"),
            (" 张　三 ", "张三"),
            ("张　三(教务处长)", "张三(教务处长)"),
            ("张　三（教务处长、学工处长）", "张三（教务处长、学工处长）"),
            ("张三（教 务 处）", "张三（教 务 处）"),
            (
                "张　三，李　四,王　五；赵　六;孙　七/周　八\n钱　九",
                "张三，李四,王五；赵六;孙七/周八\n钱九",
            ),
            ("王 敏 华", "王 敏 华"),
            ("  王敏华  ", "王敏华"),
            ("", ""),
            ("   \t　", ""),
        ] {
            assert_eq!(
                normalize_owner_spacing(raw),
                expected,
                "normalize_owner_spacing({raw:?})"
            );
        }
    }

    #[test]
    fn owner_display_name_adds_fullwidth_space_to_two_char_names_only() {
        for (raw, expected) in [
            ("周明（课程建设负责人）", "周　明"),
            ("张　三（教务处长）", "张　三"),
            ("张三", "张　三"),
            ("张　三", "张　三"),
            ("张  三", "张　三"),
            ("张 三", "张　三"),
            ("张\t三", "张　三"),
            ("王敏华", "王敏华"),
            ("张三、李四", "张　三、李　四"),
            (
                "张三，李四,王五；赵六;孙七/周八\n钱九",
                "张　三，李　四,王　五；赵　六;孙　七/周　八\n钱　九",
            ),
            (" 王 敏 华 ", "王 敏 华"),
            ("王　敏　华", "王　敏　华"),
            ("", ""),
            ("   ", ""),
        ] {
            assert_eq!(
                owner_display_name(raw),
                expected,
                "owner_display_name({raw:?})"
            );
        }
        assert_eq!(
            owner_short_name("周明（课程建设负责人）"),
            "周明",
            "展示口径不改写现有短名语义"
        );
        assert_eq!(owner_role("周明（课程建设负责人）"), "课程建设负责人");
    }

    #[test]
    fn responsible_projection_normalizes_pairs_and_splits_runs() {
        let pairs = vec![
            Responsible {
                unit: " 教务处 ".into(),
                owner: " 张　三 ".into(),
            },
            Responsible::default(),
            Responsible {
                unit: String::new(),
                owner: "李　四".into(),
            },
        ];
        assert_eq!(
            normalized_responsible(&pairs),
            vec![
                Responsible {
                    unit: "教务处".into(),
                    owner: "张三".into(),
                },
                Responsible {
                    unit: String::new(),
                    owner: "李四".into(),
                },
            ],
            "去掉整空对、两侧 trim，两字姓名空格清洗为无空格存储，半空对与顺序保留"
        );

        let node = |pairs: Vec<Responsible>| RoadNode {
            responsible: pairs,
            ..Default::default()
        };
        let teach = vec![Responsible {
            unit: "教务处".into(),
            owner: "张三".into(),
        }];
        let nodes = [
            node(teach.clone()),
            node(vec![Responsible {
                unit: " 教务处 ".into(),
                owner: "张　三 ".into(),
            }]),
            node(Vec::new()),
            node(Vec::new()),
            node(vec![Responsible {
                unit: "教务处".into(),
                owner: String::new(),
            }]),
            node(vec![Responsible {
                unit: "教务处".into(),
                owner: String::new(),
            }]),
        ];
        let runs = responsible_runs(nodes.iter());
        let spans: Vec<(usize, usize)> = runs.iter().map(|run| (run.start, run.end)).collect();
        assert_eq!(spans, vec![(0, 2), (2, 3), (3, 4), (4, 6)]);
        assert!(runs[0].mergeable());
        assert_eq!(
            runs[0].columns(),
            ("教务处".into(), "张　三".into()),
            "「张　三」与「张三」归一为同责任后合并，导出责任人只写姓名并按两字加全角空格"
        );
        assert!(!runs[1].mergeable(), "空责任节点各自成段且不合并");
        assert_eq!(runs[1].columns(), (String::new(), String::new()));
        assert!(!runs[2].mergeable());
        assert!(runs[3].mergeable());
        assert_eq!(runs[3].columns(), ("教务处".into(), String::new()));

        // 调用方按单个重点任务切片，相邻任务首尾同责任也不会共享责任段。
        let pair = [node(teach.clone()), node(teach)];
        let task_a = responsible_runs(pair[..1].iter());
        let task_b = responsible_runs(pair[1..].iter());
        assert_eq!(task_a.len(), 1);
        assert_eq!(task_b.len(), 1);
        assert!(!task_a[0].mergeable(), "单节点任务段不产生合并");
        assert!(!task_b[0].mergeable());
    }

    #[test]
    fn responsible_columns_export_units_verbatim_and_owner_names_only() {
        let run = ResponsibleRun {
            start: 0,
            end: 2,
            pairs: normalized_responsible(&[
                Responsible {
                    unit: " 教务处（课程建设与教学运行科） ".into(),
                    owner: " 周明（课程建设负责人） ".into(),
                },
                Responsible {
                    unit: "教研中心".into(),
                    owner: "张　三、李　四".into(),
                },
                Responsible {
                    unit: "办公室".into(),
                    owner: "王敏华".into(),
                },
                Responsible {
                    unit: "质量办".into(),
                    owner: "高 远".into(),
                },
            ]),
        };
        assert_eq!(
            run.columns(),
            (
                "教务处（课程建设与教学运行科）\n教研中心\n办公室\n质量办".to_string(),
                "周　明\n张　三、李　四\n王敏华\n高　远".to_string(),
            ),
            "导出责任人列只写姓名（两字加全角空格），单位保留原文与单位括注，责任对仍逐行对应"
        );
    }

    #[test]
    fn weekly_normalization_merges_same_monday_without_losing_text() {
        let mut doc = WeeklyDoc {
            tasks: vec![WeekTask {
                id: "t1".into(),
                name: "任务".into(),
                ..Default::default()
            }],
            entries: vec![
                WeekEntry {
                    task_id: "t1".into(),
                    week_start: "2026-11-04".into(),
                    plan: "周三补充".into(),
                    status: WeekStatus::Watch,
                    ..Default::default()
                },
                WeekEntry {
                    task_id: "t1".into(),
                    week_start: "2026-11-02".into(),
                    plan: "周一计划".into(),
                    exec: "周一执行".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        doc.normalize_entries();
        assert_eq!(doc.entries.len(), 1);
        assert_eq!(doc.entries[0].week_start, "2026-11-02");
        assert!(doc.entries[0].plan.contains("周一计划"));
        assert!(doc.entries[0].plan.contains("周三补充"));
        assert_eq!(doc.entries[0].exec, "周一执行");
        assert_eq!(doc.entries[0].status, WeekStatus::Watch);
    }
}
