//! 路线图与周工作台账的内存模型。
//!
//! 界面加载一份文档后就在内存里改，保存时整份事务写回；因此这里都是可克隆的
//! 纯数据，不带数据库句柄。编号、id 在新建时由程序生成，之后保持稳定。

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
            Self::Delayed => "延期",
        }
    }
}

/// 责任单位与责任人一一对应的一行；报表里按行号对齐写入两列。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Responsible {
    pub unit: String,
    pub owner: String,
}

/// 检验标准的一条细项：能否打勾确认是判断节点完成的最小粒度。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptItem {
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

/// 路线图节点：报表里的一行（D–I 列），时间节点只精确到年月。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoadNode {
    pub id: String,
    /// 节点任务（样表 D 列，落在「重点任务」合并表头下）。
    pub name: String,
    /// `YYYY-MM`；空表示未填。
    pub due_ym: String,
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

    /// 节点完成状态由检验标准条目达成情况决定：全部达成 = 已完成，部分达成 = 进行中，
    /// 未达成 = 未开始；还没有条目时沿用人工填写的状态。
    pub fn effective_status(&self) -> NodeStatus {
        let items = self.acceptance_list();
        if items.is_empty() {
            return self.status;
        }
        let total = items.len();
        let done = items.iter().filter(|item| item.done).count();
        if done == total {
            NodeStatus::Done
        } else if done > 0 {
            NodeStatus::Doing
        } else {
            NodeStatus::Todo
        }
    }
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

    /// 把周条目整理成规范形式：去掉空条目与已删除任务留下的孤立条目，去重并按
    /// `(task_id, week_start)` 排序。规范化后的 JSON 载荷与数据库回读结果一致，
    /// 否则同步比对会反复认为壳被改动而整份重写 `wp_*`。
    pub fn normalize_entries(&mut self) {
        let tasks: std::collections::HashSet<&str> =
            self.tasks.iter().map(|task| task.id.as_str()).collect();
        let mut entries: Vec<WeekEntry> = std::mem::take(&mut self.entries)
            .into_iter()
            .filter(|entry| !entry.is_empty() && tasks.contains(entry.task_id.as_str()))
            .collect();
        entries.sort_by(|a, b| {
            (a.task_id.as_str(), a.week_start.as_str())
                .cmp(&(b.task_id.as_str(), b.week_start.as_str()))
        });
        entries.dedup_by(|a, b| a.task_id == b.task_id && a.week_start == b.week_start);
        self.entries = entries;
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
    let doc: RoadmapDoc = serde_json::from_str(payload)?;
    Ok(doc)
}

pub fn decode_weekly(payload: &str) -> anyhow::Result<WeeklyDoc> {
    let mut doc: WeeklyDoc = serde_json::from_str(payload)?;
    doc.normalize_entries();
    Ok(doc)
}
