use super::model::{Task, valid_task};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

/// 单任务历史一次最多取出的条数（按时间倒序取最近的几条）。
pub const HISTORY_LIMIT: usize = 100;
const DDL: &str = "CREATE TABLE IF NOT EXISTS task_categories(name TEXT PRIMARY KEY); CREATE TABLE IF NOT EXISTS tasks(id TEXT PRIMARY KEY,name TEXT NOT NULL,category TEXT NOT NULL,role TEXT NOT NULL DEFAULT '',collaborators TEXT NOT NULL DEFAULT '',goal TEXT NOT NULL DEFAULT '',next_step TEXT NOT NULL,next_deadline TEXT,deadline TEXT,status TEXT NOT NULL,parent_id TEXT,needs_review INTEGER NOT NULL DEFAULT 0,archived INTEGER NOT NULL DEFAULT 0,deleted INTEGER NOT NULL DEFAULT 0,revision INTEGER NOT NULL DEFAULT 1,updated_at TEXT NOT NULL,owner_id INTEGER,owner_name TEXT NOT NULL DEFAULT '',progress TEXT NOT NULL DEFAULT '',risks TEXT NOT NULL DEFAULT ''); CREATE TABLE IF NOT EXISTS task_prerequisites(task_id TEXT NOT NULL, prerequisite_id TEXT NOT NULL, PRIMARY KEY(task_id,prerequisite_id)); CREATE TABLE IF NOT EXISTS task_history(id INTEGER PRIMARY KEY, task_id TEXT NOT NULL, happened_at TEXT NOT NULL, action TEXT NOT NULL, detail TEXT NOT NULL, source_id TEXT); CREATE TABLE IF NOT EXISTS task_sources(id TEXT PRIMARY KEY,title TEXT NOT NULL,content TEXT NOT NULL,fingerprint TEXT NOT NULL UNIQUE,source_ref TEXT NOT NULL,created_at TEXT NOT NULL); CREATE TABLE IF NOT EXISTS task_candidates(id TEXT PRIMARY KEY,source_id TEXT NOT NULL,task_id TEXT,task_revision INTEGER,kind TEXT NOT NULL,payload TEXT NOT NULL,evidence TEXT NOT NULL,state TEXT NOT NULL DEFAULT 'pending',created_at TEXT NOT NULL,FOREIGN KEY(source_id) REFERENCES task_sources(id)); CREATE TABLE IF NOT EXISTS task_preferences(key TEXT PRIMARY KEY,value TEXT NOT NULL); INSERT OR IGNORE INTO task_categories(name) VALUES('未分类');";
/// 候选一行：id、类型、内容 JSON、摘录、状态、所属材料 id。
#[cfg(any(test, feature = "ai-workbench"))]
pub type CandidateRow = (String, String, String, String, String, String);
/// 材料库里的一份材料，带它产生的建议计数（`pending` 含「稍后处理」）。
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(any(test, feature = "ai-workbench"))]
pub struct SourceRow {
    pub id: String,
    pub title: String,
    pub source_ref: String,
    pub created_at: String,
    /// 删掉但被任务历史引用：快照保留，不再列进材料库。
    pub hidden: bool,
    pub pending: usize,
    pub accepted: usize,
    pub ignored: usize,
}
/// 重新识别的结果：替换了几条未处理的建议、新增几条、几条与已处理的相同而跳过。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(any(test, feature = "ai-workbench"))]
pub struct Rerun {
    pub replaced: usize,
    pub added: usize,
    pub skipped: usize,
}
#[cfg(any(test, feature = "ai-workbench"))]
const SOURCE_COLUMNS: &str = "s.id,s.title,s.source_ref,s.created_at,s.hidden,(SELECT COUNT(*) FROM task_candidates c WHERE c.source_id=s.id AND c.state IN ('pending','later')),(SELECT COUNT(*) FROM task_candidates c WHERE c.source_id=s.id AND c.state='accepted'),(SELECT COUNT(*) FROM task_candidates c WHERE c.source_id=s.id AND c.state='ignored')";
#[cfg(any(test, feature = "ai-workbench"))]
fn source_row(r: &rusqlite::Row) -> rusqlite::Result<SourceRow> {
    Ok(SourceRow {
        id: r.get(0)?,
        title: r.get(1)?,
        source_ref: r.get(2)?,
        created_at: r.get(3)?,
        hidden: r.get(4)?,
        pending: r.get::<_, i64>(5)? as usize,
        accepted: r.get::<_, i64>(6)? as usize,
        ignored: r.get::<_, i64>(7)? as usize,
    })
}
pub struct Store {
    pub(super) conn: Connection,
    /// 每次打开连接取一个新号；数据库恢复后重开连接，界面缓存据此整体失效。
    instance: u64,
}
/// 任务历史的一条，`source_id` 指向当时依据的材料快照。
pub struct HistoryEntry {
    pub at: String,
    pub action: String,
    pub detail: String,
    pub source_id: Option<String>,
}
impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path).context("打开任务助手数据库失败")?;
        crate::storage::apply_db_key(&conn)?;
        conn.busy_timeout(std::time::Duration::from_millis(10_000))
            .context("设置任务数据库等待时间失败")?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .context("启用任务助手外键失败")?;
        conn.execute_batch(DDL).context("初始化任务助手表失败")?;
        migrate_task_columns(&conn)?;
        migrate_source_columns(&conn)?;
        Ok(Self::wrap(conn))
    }
    /// 只读打开（Pi 任务检索用）：不建表、不补列，避免把只读查询变成写事务。
    #[cfg(feature = "ai-workbench")]
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .context("只读打开任务助手数据库失败")?;
        crate::storage::apply_db_key(&conn)?;
        conn.busy_timeout(std::time::Duration::from_millis(10_000))
            .context("设置任务数据库等待时间失败")?;
        Ok(Self::wrap(conn))
    }
    fn wrap(conn: Connection) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let instance = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self { conn, instance }
    }
    /// 数据代号：本连接累计改动行数随任何写入增长（含回滚的写入，只会多刷新一次）。
    /// 界面按它判断缓存是否过期，代号不变的帧不查库。
    pub fn data_key(&self) -> (u64, u64) {
        (self.instance, self.conn.total_changes())
    }
    pub fn list(&self, include_closed: bool) -> Result<Vec<Task>> {
        load_tasks(&self.conn, include_closed)
    }
    /// 任务作业的只读检索：匹配名称、分类、进展、下一步、风险与负责人。
    ///
    /// 只返回未归档、未删除的任务；空查询直接给出最近更新的几项。个人任务量小，
    /// 这里在内存里筛，不为一个只读工具再加索引与迁移。
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Task>> {
        let query = query.trim();
        let mut tasks = self.list(false)?;
        if !query.is_empty() {
            let terms: Vec<&str> = query.split_whitespace().collect();
            tasks.retain(|t| {
                let haystack = [
                    t.name.as_str(),
                    t.category.as_str(),
                    t.progress.as_str(),
                    t.next_step.as_str(),
                    t.risks.as_str(),
                    t.owner_name.as_str(),
                ];
                terms
                    .iter()
                    .all(|term| haystack.iter().any(|value| value.contains(term)))
            });
        }
        tasks.truncate(limit.clamp(1, 20));
        Ok(tasks)
    }
    /// 按 id 读一项任务；已删除的当作不存在。
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn get(&self, id: &str) -> Result<Option<Task>> {
        Ok(self
            .list(true)?
            .into_iter()
            .find(|task| task.id == id && !task.deleted))
    }
    pub fn save(&mut self, t: &Task, action: &str, detail: &str) -> Result<()> {
        valid_task(t).map_err(anyhow::Error::msg)?;
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        save_task(&tx, t, action, detail, None, true)?;
        tx.commit()?;
        Ok(())
    }
    /// 保存已有任务的编辑：名称、下一步等普通字段修改不占时间线；
    /// 当前进展或状态变化时在同一事务写一条「进展更新」「状态变更」或「状态与进展」历史，
    /// 取消理由经 `detail` 拼入历史说明，不丢弃。
    pub fn save_edit(&mut self, t: &Task, detail: &str) -> Result<()> {
        valid_task(t).map_err(anyhow::Error::msg)?;
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = load_tasks(&tx, true)?;
        let (status_changed, progress_changed) = current
            .iter()
            .find(|old| old.id == t.id)
            .map_or((false, false), |old| {
                (old.status != t.status, old.progress != t.progress)
            });
        let (action, mut record_history) = match (status_changed, progress_changed) {
            (true, true) => ("状态与进展", true),
            (true, false) => ("状态变更", true),
            (false, true) => ("进展更新", true),
            (false, false) => ("编辑", false),
        };
        // 已取消任务再次编辑时，表单里的「取消理由」只存在历史 detail 里（库里没有
        // 专列）。状态没变也不能把新填的理由丢掉：有非空说明就补记一条历史。
        if t.status == super::model::Status::Cancelled && !detail.trim().is_empty() {
            record_history = true;
        }
        save_task(&tx, t, action, detail, None, record_history)?;
        tx.commit()?;
        Ok(())
    }
    /// 填表来源与任务原子保存，指纹空间与批量整理分离。
    /// `record_history` 为 true 时写入（或按指纹复用）来源快照并记一条带 `source_id` 的历史；
    /// 为 false 时不写任何来源快照，按普通编辑保存，绝不产生无历史引用的孤儿来源。
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn save_with_source(
        &mut self,
        t: &Task,
        action: &str,
        detail: &str,
        title: &str,
        content: &str,
        record_history: bool,
    ) -> Result<()> {
        if !record_history {
            return self.save_edit(t, detail);
        }
        valid_task(t).map_err(anyhow::Error::msg)?;
        if title.trim().is_empty()
            || title.chars().count() > 200
            || content.trim().is_empty()
            || content.len() > super::extract::MAX_SOURCE_BYTES
        {
            bail!("填表来源为空或超过长度上限");
        }
        use sha2::{Digest, Sha256};
        let fingerprint = Sha256::digest(format!("fill\0{title}\0{content}").as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let new_id = uuid::Uuid::new_v4().to_string();
        tx.execute("INSERT OR IGNORE INTO task_sources(id,title,content,fingerprint,source_ref,created_at) VALUES(?1,?2,?3,?4,'fill',?5)",params![new_id,title,content,fingerprint,crate::time_util::Local::now().to_rfc3339()])?;
        let source_id: String = tx.query_row(
            "SELECT id FROM task_sources WHERE fingerprint=?1",
            [fingerprint],
            |r| r.get(0),
        )?;
        save_task(&tx, t, action, detail, Some(&source_id), record_history)?;
        tx.commit()?;
        Ok(())
    }
    pub fn categories(&self) -> Result<Vec<String>> {
        let mut s = self
            .conn
            .prepare("SELECT name FROM task_categories ORDER BY (name = '未分类') ASC, name")?;
        Ok(s.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn add_category(&self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            bail!("分类名称不能为空且最多 80 字")
        }
        self.conn
            .execute("INSERT INTO task_categories(name) VALUES(?1)", [name])
            .context("分类已存在或无法保存")?;
        Ok(())
    }
    pub fn move_category(&mut self, from: &str, to: &str) -> Result<()> {
        if from == "未分类" || from == to {
            bail!("不能删除未分类或迁移到自身")
        }
        let tx = self.conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_categories WHERE name=?1)",
            [to],
            |r| r.get(0),
        )?;
        if !exists {
            bail!("迁移目标分类不存在")
        }
        let now = crate::time_util::Local::now().to_rfc3339();
        tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail) SELECT id,?1,'分类迁移',?2 FROM tasks WHERE category=?3",params![now,format!("分类从「{from}」迁移到「{to}」"),from])?;
        tx.execute(
            "UPDATE tasks SET category=?1,revision=revision+1,updated_at=?2 WHERE category=?3",
            params![to, now, from],
        )?;
        tx.execute("DELETE FROM task_categories WHERE name=?1", [from])?;
        tx.commit()?;
        Ok(())
    }
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn set_auto(&self, on: bool) -> Result<()> {
        self.conn.execute("INSERT INTO task_preferences(key,value) VALUES('auto_organize',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[if on{"1"}else{"0"}])?;
        Ok(())
    }
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn auto(&self) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT value='1' FROM task_preferences WHERE key='auto_organize'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }
}
fn migrate_source_columns(conn: &Connection) -> Result<()> {
    let has_hidden: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('task_sources') WHERE name='hidden')",
        [],
        |r| r.get(0),
    )?;
    if !has_hidden {
        conn.execute_batch(
            "ALTER TABLE task_sources ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0",
        )?;
    }
    Ok(())
}
fn migrate_task_columns(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(tasks)")?;
    let columns = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    for (name, ddl) in [
        ("owner_id", "INTEGER"),
        ("owner_identity", "TEXT NOT NULL DEFAULT ''"),
        ("owner_name", "TEXT NOT NULL DEFAULT ''"),
        ("progress", "TEXT NOT NULL DEFAULT ''"),
        ("risks", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if !columns.contains(name) {
            conn.execute_batch(&format!("ALTER TABLE tasks ADD COLUMN {name} {ddl}"))?;
        }
    }
    Ok(())
}
fn parse_status(s: &str) -> super::model::Status {
    match s {
        "进行中" => super::model::Status::InProgress,
        "等待" => super::model::Status::Waiting,
        "阻塞" => super::model::Status::Blocked,
        "已完成" => super::model::Status::Done,
        "已取消" => super::model::Status::Cancelled,
        _ => super::model::Status::Todo,
    }
}
impl Store {
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn candidates(&self) -> Result<Vec<CandidateRow>> {
        let mut s = self.conn.prepare(
            "SELECT id,kind,payload,evidence,state,source_id FROM task_candidates ORDER BY created_at DESC",
        )?;
        Ok(s.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn candidate_done(&self, id: &str, state: &str) -> Result<()> {
        if !["pending", "later", "ignored"].contains(&state) {
            bail!("非法候选状态")
        }
        self.conn.execute(
            "UPDATE task_candidates SET state=?1 WHERE id=?2 AND state!='accepted'",
            rusqlite::params![state, id],
        )?;
        Ok(())
    }
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn apply_candidate(&mut self, id: &str, chosen_task_id: &str) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        use super::extract::Proposal;
        let (recorded_task, recorded_revision, payload, evidence, source_id, source_content): (Option<String>,Option<i64>,String,String,String,String)=tx.query_row("SELECT c.task_id,c.task_revision,c.payload,c.evidence,c.source_id,s.content FROM task_candidates c JOIN task_sources s ON s.id=c.source_id WHERE c.id=?1 AND c.state!='accepted'",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
        if evidence.trim().is_empty() || !super::extract::evidence_in(&source_content, &evidence) {
            bail!("来源摘录校验失败，不能采纳");
        }
        if recorded_task
            .as_deref()
            .is_some_and(|target| target != chosen_task_id)
        {
            bail!("候选已有匹配目标，请先重新核对");
        }
        let proposal: Proposal = serde_json::from_str(&payload)?;
        let is_note = matches!(proposal.kind.as_str(), "opinion" | "decision");
        let mut tasks = load_tasks(&tx, true)?;
        let Some(index) = tasks
            .iter()
            .position(|t| t.id == chosen_task_id && !t.deleted && !t.archived)
        else {
            bail!("目标任务不存在、已归档或已删除");
        };
        if recorded_task.is_some() && recorded_revision != Some(tasks[index].revision) {
            bail!("候选已过期：目标任务在识别后发生了人工修改，请重新整理材料");
        }
        let mut task = tasks[index].clone();
        if let Some(name) = proposal.name {
            task.name = name;
        }
        if proposal.kind != "scope" {
            if let Some(progress) = proposal.progress {
                task.progress = progress;
            }
            if let Some(risks) = proposal.risks {
                task.risks = risks;
            }
            if let Some(owner_id) = proposal.owner_id {
                task.owner_id = Some(owner_id);
                task.owner_identity = proposal.owner_identity.clone();
                task.owner_name = proposal.owner.unwrap_or_default();
            }
            if let Some(next) = proposal.next_step {
                task.next_step = next;
            }
            if let Some(deadline) = proposal.deadline {
                task.deadline = Some(deadline);
            }
        }
        if proposal.kind == "completion_evidence" {
            task.status = super::model::Status::Done;
        }
        if !is_note {
            super::model::valid_task(&task).map_err(anyhow::Error::msg)?;
            super::relations::validate_graph(&tasks, &task).map_err(anyhow::Error::msg)?;
            super::relations::can_enter(&tasks, &task, task.status).map_err(anyhow::Error::msg)?;
        }
        let actual: Option<i64> = tx
            .query_row(
                "SELECT revision FROM tasks WHERE id=?1",
                [chosen_task_id],
                |r| r.get(0),
            )
            .optional()?;
        let pending: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM task_candidates WHERE id=?1 AND state IN ('pending','later'))",[id],|r|r.get(0))?;
        if !pending {
            bail!("候选已处理，请先恢复到待整理");
        }
        if actual != Some(tasks[index].revision) {
            bail!("任务已变化，请重新核对候选");
        }
        let next_revision = tasks[index].revision + 1;
        let now = crate::time_util::Local::now().to_rfc3339();
        if is_note {
            let detail = format!(
                "提出主体：{}；针对：{}；意见/待决：{}；摘录：{}",
                proposal.speaker.as_deref().unwrap_or("未注明"),
                proposal.about.as_deref().unwrap_or(&tasks[index].name),
                proposal.note.as_deref().unwrap_or("（无结构化意见内容）"),
                evidence
            );
            tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail,source_id) VALUES(?1,?2,?3,?4,?5)",params![chosen_task_id,now,if proposal.kind=="decision"{"记录待决事项"}else{"记录来源意见"},detail,source_id])?;
            tx.execute(
                "UPDATE task_candidates SET state='accepted' WHERE id=?1",
                [id],
            )?;
            tx.commit()?;
            return Ok(());
        }
        tx.execute("UPDATE tasks SET name=?1,owner_id=?2,owner_name=?3,progress=?4,risks=?5,next_step=?6,deadline=?7,status=?8,category=?9,parent_id=?10,needs_review=?11,revision=?12,updated_at=?13 WHERE id=?14",params![task.name,task.owner_id.map(|id| id as i64),task.owner_name,task.progress,task.risks,task.next_step,task.deadline,task.status.as_str(),task.category,task.parent_id,task.needs_review,next_revision,now,chosen_task_id])?;
        tx.execute(
            "UPDATE tasks SET owner_identity=?1 WHERE id=?2",
            params![task.owner_identity, chosen_task_id],
        )?;
        tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail,source_id) VALUES(?1,?2,'采纳材料建议',?3,?4)",params![chosen_task_id,now,change_detail(Some(&tasks[index]), &task, &evidence),source_id])?;
        tx.execute(
            "UPDATE task_candidates SET state='accepted' WHERE id=?1",
            [id],
        )?;
        tx.commit()?;
        tasks[index].revision = next_revision;
        Ok(())
    }
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn recheck_candidate(&mut self, id: &str, chosen_task_id: &str) -> Result<()> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND deleted=0 AND archived=0)",
            [chosen_task_id],
            |r| r.get(0),
        )?;
        if !exists {
            bail!("重新核对目标不存在或只读");
        }
        let revision: i64 = self.conn.query_row(
            "SELECT revision FROM tasks WHERE id=?1",
            [chosen_task_id],
            |r| r.get(0),
        )?;
        let changed=self.conn.execute("UPDATE task_candidates SET task_id=?1,task_revision=?2,state='pending' WHERE id=?3 AND state!='accepted'",params![chosen_task_id,revision,id])?;
        if changed == 0 {
            bail!("候选已采纳或不存在");
        }
        Ok(())
    }
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn edit_candidate(&self, id: &str, proposal: &super::extract::Proposal) -> Result<()> {
        let (old_kind,evidence,source):(String,String,String)=self.conn.query_row("SELECT c.kind,c.evidence,s.content FROM task_candidates c JOIN task_sources s ON s.id=c.source_id WHERE c.id=?1 AND c.state!='accepted'",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        if proposal.kind != old_kind
            || proposal.evidence != evidence
            || !super::extract::evidence_in(&source, &evidence)
        {
            bail!("候选类型或来源证据不一致，不能保存");
        }
        let envelope = serde_json::json!({"items":[proposal]}).to_string();
        super::extract::parse_response(&envelope, &source, &self.list(true)?)?;
        let payload = serde_json::to_string(proposal)?;
        self.conn.execute(
            "UPDATE task_candidates SET payload=?1 WHERE id=?2",
            params![payload, id],
        )?;
        Ok(())
    }
    /// 最近最多 `HISTORY_LIMIT` 条历史，新的在前；总条数用 `history_count` 查。
    pub fn history_entries(&self, task_id: &str) -> Result<Vec<HistoryEntry>> {
        let mut q = self.conn.prepare("SELECT happened_at,action,detail,source_id FROM task_history WHERE task_id=?1 ORDER BY id DESC LIMIT ?2")?;
        Ok(
            q.query_map(rusqlite::params![task_id, HISTORY_LIMIT as i64], |r| {
                Ok(HistoryEntry {
                    at: r.get(0)?,
                    action: r.get(1)?,
                    detail: r.get(2)?,
                    source_id: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        )
    }
    /// 任务历史总条数，供界面判断是否被 `HISTORY_LIMIT` 截断。
    pub fn history_count(&self, task_id: &str) -> Result<usize> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM task_history WHERE task_id=?1",
            [task_id],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }
    pub fn source(&self, source_id: &str) -> Result<(String, String)> {
        Ok(self.conn.query_row(
            "SELECT title,content FROM task_sources WHERE id=?1",
            [source_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
    /// 关键词命中材料来源或历史说明的任务集合，一条查询取全，取代逐任务查询。
    pub fn source_hits(&self, query: &str) -> Result<std::collections::HashSet<String>> {
        let pattern = format!("%{}%", query.replace('%', "\\%").replace('_', "\\_"));
        let mut q = self.conn.prepare("SELECT DISTINCT h.task_id FROM task_history h LEFT JOIN task_sources s ON s.id=h.source_id WHERE s.title LIKE ?1 ESCAPE '\\' OR s.content LIKE ?1 ESCAPE '\\' OR h.detail LIKE ?1 ESCAPE '\\' UNION SELECT id FROM tasks WHERE owner_name LIKE ?1 ESCAPE '\\' OR progress LIKE ?1 ESCAPE '\\' OR risks LIKE ?1 ESCAPE '\\'")?;
        Ok(q.query_map([pattern], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn record_progress(&self, task_id: &str, detail: &str) -> Result<()> {
        if detail.chars().count() > super::model::MAX_TEXT {
            bail!("当前进展不能超过 {} 字", super::model::MAX_TEXT);
        }
        let tx = self.conn.unchecked_transaction()?;
        let now = crate::time_util::Local::now().to_rfc3339();
        let changed=tx.execute("UPDATE tasks SET progress=?1,revision=revision+1,updated_at=?2 WHERE id=?3 AND archived=0 AND deleted=0",params![detail,now,task_id])?;
        if changed == 0 {
            bail!("任务不存在或只读，不能记进展");
        }
        tx.execute(
            "INSERT INTO task_history(task_id,happened_at,action,detail) VALUES(?1,?2,'进展更新',?3)",
            [task_id, &now, detail],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn soft_delete(&mut self, id: &str) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let tasks = load_tasks(&tx, true)?;
        let task = tasks
            .iter()
            .find(|t| t.id == id && !t.deleted)
            .ok_or_else(|| anyhow::anyhow!("任务不存在或已删除"))?;
        let now = crate::time_util::Local::now().to_rfc3339();
        tx.execute("UPDATE tasks SET deleted=1,parent_id=NULL,needs_review=1,revision=revision+1,updated_at=?1 WHERE id=?2",params![now,id])?;
        for related in tasks.iter().filter(|t| {
            !t.deleted
                && (t.parent_id.as_deref() == Some(id)
                    || t.prerequisites.iter().any(|p| p == id)
                    || Some(&t.id) == task.parent_id.as_ref())
        }) {
            tx.execute("UPDATE tasks SET parent_id=CASE WHEN parent_id=?1 THEN NULL ELSE parent_id END,needs_review=1,revision=revision+1,updated_at=?2 WHERE id=?3",params![id,now,related.id])?;
            tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail) VALUES(?1,?2,'关系解除',?3)",params![related.id,now,format!("关联任务「{}」移入回收站，关系已解除，请重新核对安排",task.name)])?;
        }
        tx.execute(
            "DELETE FROM task_prerequisites WHERE task_id=?1 OR prerequisite_id=?1",
            [id],
        )?;
        tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail) VALUES(?1,?2,'删除','用户确认删除；恢复不自动重建关系')",params![id,now])?;
        tx.commit()?;
        Ok(())
    }
    pub fn rename_category(&self, old: &str, new: &str) -> Result<()> {
        if old == "未分类" {
            bail!("未分类不可重命名")
        }
        let new = new.trim();
        if new.is_empty() || new.chars().count() > 80 {
            bail!("新分类名称不能为空且最多 80 字");
        }
        if new == old {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_categories WHERE name=?1)",
            [new],
            |r| r.get(0),
        )?;
        if exists {
            bail!("分类「{new}」已存在，请换一个名称，或改用「删除并迁移到」合并分类");
        }
        tx.execute("INSERT INTO task_categories(name) VALUES(?1)", [new])
            .with_context(|| format!("新增分类「{new}」失败"))?;
        let now = crate::time_util::Local::now().to_rfc3339();
        tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail) SELECT id,?1,'分类重命名',?2 FROM tasks WHERE category=?3",params![now,format!("分类从「{old}」改为「{new}」"),old])?;
        tx.execute(
            "UPDATE tasks SET category=?1,revision=revision+1,updated_at=?2 WHERE category=?3",
            rusqlite::params![new, now, old],
        )?;
        tx.execute("DELETE FROM task_categories WHERE name=?1", [old])?;
        tx.commit()?;
        Ok(())
    }
}

impl Store {
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn create_from_candidate(&mut self, id: &str, task: &Task) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (kind,payload,evidence,source_id,source_content):(String,String,String,String,String)=tx.query_row("SELECT c.kind,c.payload,c.evidence,c.source_id,s.content FROM task_candidates c JOIN task_sources s ON s.id=c.source_id WHERE c.id=?1 AND c.state IN ('pending','later')",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        let proposal: super::extract::Proposal = serde_json::from_str(&payload)?;
        // 没挂目标的进展、风险等候选也可以由人建成新任务：材料讲的工作还没有对应任务。
        if proposal.task_id.is_some()
            || !(kind == "new_task" || super::extract::converts_to_new_task(&kind))
        {
            bail!("此候选不是待人工创建的新任务");
        }
        if evidence.trim().is_empty() || !super::extract::evidence_in(&source_content, &evidence) {
            bail!("来源摘录校验失败，不能采纳");
        }
        if task.status == super::model::Status::Cancelled {
            bail!("请先创建任务，再填写理由取消");
        }
        super::model::valid_task(task).map_err(anyhow::Error::msg)?;
        let current = load_tasks(&tx, true)?;
        super::relations::validate_graph(&current, task).map_err(anyhow::Error::msg)?;
        super::relations::can_enter(&current, task, task.status).map_err(anyhow::Error::msg)?;
        let category_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_categories WHERE name=?1)",
            [&task.category],
            |r| r.get(0),
        )?;
        if !category_exists {
            bail!("所选分类不存在");
        }
        let now = crate::time_util::Local::now().to_rfc3339();
        tx.execute("INSERT INTO tasks(id,name,category,role,collaborators,goal,next_step,next_deadline,deadline,status,parent_id,needs_review,archived,deleted,revision,updated_at,owner_id,owner_name,progress,risks) VALUES(?1,?2,?3,'','', '',?4,NULL,?5,?6,?7,?8,0,0,1,?9,?10,?11,?12,?13)",params![task.id,task.name,task.category,task.next_step,task.deadline,task.status.as_str(),task.parent_id,task.needs_review,now,task.owner_id.map(|id| id as i64),task.owner_name,task.progress,task.risks])?;
        tx.execute(
            "UPDATE tasks SET owner_identity=?1 WHERE id=?2",
            params![task.owner_identity, task.id],
        )?;
        for prerequisite in &task.prerequisites {
            tx.execute(
                "INSERT INTO task_prerequisites(task_id,prerequisite_id) VALUES(?1,?2)",
                params![task.id, prerequisite],
            )?;
        }
        tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail,source_id) VALUES(?1,?2,'采纳新任务候选',?3,?4)",params![task.id,now,evidence,source_id])?;
        tx.execute(
            "UPDATE task_candidates SET state='accepted' WHERE id=?1",
            [id],
        )?;
        tx.commit()?;
        Ok(())
    }
    /// 原文快照与全部候选一次提交；模型失败不会留下去重标记。
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn commit_extraction(
        &mut self,
        title: &str,
        content: &str,
        fingerprint: &str,
        source_ref: &str,
        items: &[super::extract::Proposal],
        tasks: &[Task],
    ) -> Result<usize> {
        if title.trim().is_empty()
            || title.chars().count() > 200
            || content.trim().is_empty()
            || content.len() > super::extract::MAX_SOURCE_BYTES
        {
            bail!("材料标题、原文为空或超过上限");
        }
        let envelope = serde_json::json!({"items":items}).to_string();
        let validated = super::extract::parse_response(&envelope, content, tasks)?;
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_sources WHERE fingerprint=?1)",
            [fingerprint],
            |r| r.get(0),
        )?;
        if exists {
            return Ok(0);
        }
        let source_id = uuid::Uuid::new_v4().to_string();
        tx.execute("INSERT INTO task_sources(id,title,content,fingerprint,source_ref,created_at) VALUES(?1,?2,?3,?4,?5,?6)",params![source_id,title,content,fingerprint,source_ref,crate::time_util::Local::now().to_rfc3339()])?;
        for p in &validated {
            let id = uuid::Uuid::new_v4().to_string();
            let revision = p
                .task_id
                .as_ref()
                .and_then(|id| tasks.iter().find(|t| &t.id == id))
                .map(|t| t.revision);
            let payload = serde_json::to_string(p)?;
            tx.execute("INSERT INTO task_candidates(id,source_id,task_id,task_revision,kind,payload,evidence,state,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8)",params![id,source_id,p.task_id,revision,p.kind,payload,p.evidence,crate::time_util::Local::now().to_rfc3339()])?;
        }
        tx.commit()?;
        Ok(validated.len())
    }

    /// 材料库：批量整理识别过的材料，新的在前。表单「从文字填写」的快照挂在任务历史上，
    /// 不列在这里；删掉但仍被引用的也不列。
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn sources(&self) -> Result<Vec<SourceRow>> {
        let mut s = self.conn.prepare(&format!(
            "SELECT {SOURCE_COLUMNS} FROM task_sources s WHERE s.source_ref!='fill' AND s.hidden=0 ORDER BY s.created_at DESC"
        ))?;
        Ok(s.query_map([], source_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 按指纹找已识别过的材料（含已从材料库删掉、只为历史保留的）。
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn source_by_fingerprint(&self, fingerprint: &str) -> Result<Option<SourceRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {SOURCE_COLUMNS} FROM task_sources s WHERE s.fingerprint=?1"),
                [fingerprint],
                source_row,
            )
            .optional()?)
    }

    /// 重新识别一份已存的材料：它还没处理（待核对、稍后）的建议换成这次的结果；
    /// 已采纳、已忽略的留作记录，这次结果里与它们同类型、同目标、同摘录的不再生成。
    /// 删掉过的材料重新识别后回到材料库。
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn rerun_extraction(
        &mut self,
        source_id: &str,
        items: &[super::extract::Proposal],
        tasks: &[Task],
    ) -> Result<Rerun> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let content: String = tx
            .query_row(
                "SELECT content FROM task_sources WHERE id=?1",
                [source_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("材料已不存在"))?;
        let envelope = serde_json::json!({"items":items}).to_string();
        let validated = super::extract::parse_response(&envelope, &content, tasks)?;
        let replaced = tx.execute(
            "DELETE FROM task_candidates WHERE source_id=?1 AND state IN ('pending','later')",
            [source_id],
        )?;
        let handled = {
            let mut q = tx.prepare(
                "SELECT kind,COALESCE(task_id,''),evidence FROM task_candidates WHERE source_id=?1",
            )?;
            q.query_map([source_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?
        };
        let (mut added, mut skipped) = (0, 0);
        let now = crate::time_util::Local::now().to_rfc3339();
        for p in &validated {
            let key = (
                p.kind.clone(),
                p.task_id.clone().unwrap_or_default(),
                p.evidence.clone(),
            );
            if handled.contains(&key) {
                skipped += 1;
                continue;
            }
            let revision = p
                .task_id
                .as_ref()
                .and_then(|id| tasks.iter().find(|t| &t.id == id))
                .map(|t| t.revision);
            tx.execute("INSERT INTO task_candidates(id,source_id,task_id,task_revision,kind,payload,evidence,state,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8)",params![uuid::Uuid::new_v4().to_string(),source_id,p.task_id,revision,p.kind,serde_json::to_string(p)?,p.evidence,now])?;
            added += 1;
        }
        tx.execute("UPDATE task_sources SET hidden=0 WHERE id=?1", [source_id])?;
        tx.commit()?;
        Ok(Rerun {
            replaced,
            added,
            skipped,
        })
    }

    /// 从材料库删掉一份材料，连同它没采纳的建议。任务历史或已采纳的建议还引用它时，
    /// 快照留着（历史里的「原文」照样能看），只是不再列进材料库；返回是否这样保留了。
    #[cfg(any(test, feature = "ai-workbench"))]
    pub fn delete_source(&mut self, source_id: &str) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM task_candidates WHERE source_id=?1 AND state!='accepted'",
            [source_id],
        )?;
        let cited: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_history WHERE source_id=?1) OR EXISTS(SELECT 1 FROM task_candidates WHERE source_id=?1)",
            [source_id],
            |r| r.get(0),
        )?;
        if cited {
            tx.execute("UPDATE task_sources SET hidden=1 WHERE id=?1", [source_id])?;
        } else {
            tx.execute("DELETE FROM task_sources WHERE id=?1", [source_id])?;
        }
        tx.commit()?;
        Ok(cited)
    }
}

fn load_tasks(conn: &Connection, include_closed: bool) -> Result<Vec<Task>> {
    let mut s=conn.prepare("SELECT id,name,category,next_step,deadline,status,parent_id,needs_review,archived,deleted,revision,updated_at,owner_id,owner_name,progress,risks,owner_identity FROM tasks WHERE (?1=1 OR (archived=0 AND deleted=0)) ORDER BY updated_at DESC")?;
    let rows = s.query_map([include_closed], |r| {
        let id: String = r.get(0)?;
        let mut t = Task {
            id: id.clone(),
            name: r.get(1)?,
            category: r.get(2)?,
            next_step: r.get(3)?,
            deadline: r.get(4)?,
            status: parse_status(&r.get::<_, String>(5)?),
            parent_id: r.get(6)?,
            prerequisites: vec![],
            needs_review: r.get(7)?,
            archived: r.get(8)?,
            deleted: r.get(9)?,
            revision: r.get(10)?,
            updated_at: r.get(11)?,
            owner_id: r.get::<_, Option<i64>>(12)?.map(|id| id as u64),
            owner_name: r.get(13)?,
            owner_identity: r.get(16)?,
            progress: r.get(14)?,
            risks: r.get(15)?,
        };
        let _ = &mut t;
        Ok(t)
    })?;
    let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    for t in &mut out {
        let mut q =
            conn.prepare("SELECT prerequisite_id FROM task_prerequisites WHERE task_id=?1")?;
        t.prerequisites = q
            .query_map([&t.id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
    }
    Ok(out)
}

impl Store {
    pub fn restore_task(&mut self, id: &str) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = crate::time_util::Local::now().to_rfc3339();
        let n=tx.execute("UPDATE tasks SET deleted=0,archived=0,needs_review=CASE WHEN deleted=1 THEN 1 ELSE needs_review END,revision=revision+1,updated_at=?1 WHERE id=?2 AND (deleted=1 OR archived=1)",params![now,id])?;
        if n != 1 {
            bail!("任务不存在或无需恢复");
        }
        tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail) VALUES(?1,?2,'恢复','保留原状态；回收站已解除的关系须重新核对设置')",params![id,now])?;
        tx.commit()?;
        Ok(())
    }
    #[cfg(feature = "ai-workbench")]
    pub fn candidate_source(&self, id: &str) -> Result<(String, String)> {
        Ok(self.conn.query_row("SELECT s.title,s.content FROM task_sources s JOIN task_candidates c ON c.source_id=s.id WHERE c.id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?)))?)
    }
}

fn change_detail(old: Option<&Task>, t: &Task, note: &str) -> String {
    let mut changes = Vec::new();
    if !note.trim().is_empty() {
        changes.push(note.to_owned());
    }
    if let Some(old) = old {
        for (label, a, b) in [
            ("名称", old.name.clone(), t.name.clone()),
            ("负责人", old.owner_name.clone(), t.owner_name.clone()),
            ("当前进展", old.progress.clone(), t.progress.clone()),
            ("下一步", old.next_step.clone(), t.next_step.clone()),
            ("风险与措施", old.risks.clone(), t.risks.clone()),
            (
                "状态",
                old.status.as_str().to_owned(),
                t.status.as_str().to_owned(),
            ),
            (
                "任务期限",
                old.deadline.clone().unwrap_or_default(),
                t.deadline.clone().unwrap_or_default(),
            ),
            ("分类", old.category.clone(), t.category.clone()),
            (
                "上级",
                old.parent_id.clone().unwrap_or_default(),
                t.parent_id.clone().unwrap_or_default(),
            ),
            (
                "前置",
                old.prerequisites.join("、"),
                t.prerequisites.join("、"),
            ),
        ] {
            if a != b {
                changes.push(format!("{label}：{a} → {b}"));
            }
        }
    } else {
        changes.push(t.name.clone());
    }
    changes.join("\n")
}

fn save_task(
    tx: &rusqlite::Transaction<'_>,
    t: &Task,
    action: &str,
    detail: &str,
    source_id: Option<&str>,
    record_history: bool,
) -> Result<()> {
    valid_task(t).map_err(anyhow::Error::msg)?;
    let current = load_tasks(tx, true)?;
    if let Some(old) = current.iter().find(|old| old.id == t.id) {
        if old.archived || old.deleted {
            bail!("已归档或已删除任务只读，请先恢复");
        }
        if old.revision != t.revision {
            bail!("任务在编辑后已变化，请重新打开编辑，避免覆盖新内容");
        }
    } else if t.revision != 0 {
        bail!("任务不存在，不能用旧草稿重建");
    }
    if t.deleted {
        bail!("删除须走回收站确认流程");
    }
    if t.archived && !t.status.terminal() {
        bail!("仅已完成或取消的任务可以归档");
    }
    super::relations::validate_graph(&current, t).map_err(anyhow::Error::msg)?;
    super::relations::can_enter(&current, t, t.status).map_err(anyhow::Error::msg)?;
    let category_exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_categories WHERE name=?1)",
        [&t.category],
        |r| r.get(0),
    )?;
    if !category_exists {
        bail!("所选分类不存在，请重新选择");
    }
    let old: Option<i64> = tx
        .query_row("SELECT revision FROM tasks WHERE id=?1", [&t.id], |r| {
            r.get(0)
        })
        .optional()?;
    let old_status: Option<String> = tx
        .query_row("SELECT status FROM tasks WHERE id=?1", [&t.id], |r| {
            r.get(0)
        })
        .optional()?;
    if t.status == super::model::Status::Cancelled
        && old_status.as_deref() != Some("已取消")
        && detail.trim().is_empty()
    {
        bail!("取消任务必须填写理由");
    }
    let revision = old.unwrap_or(0) + 1;
    let now = crate::time_util::Local::now().to_rfc3339();
    tx.execute("INSERT INTO tasks(id,name,category,role,collaborators,goal,next_step,next_deadline,deadline,status,parent_id,needs_review,archived,deleted,revision,updated_at,owner_id,owner_name,progress,risks) VALUES(?1,?2,?3,'','', '',?4,NULL,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16) ON CONFLICT(id) DO UPDATE SET name=excluded.name,category=excluded.category,next_step=excluded.next_step,deadline=excluded.deadline,status=excluded.status,parent_id=excluded.parent_id,needs_review=excluded.needs_review,archived=excluded.archived,deleted=excluded.deleted,revision=excluded.revision,updated_at=excluded.updated_at,owner_id=excluded.owner_id,owner_name=excluded.owner_name,progress=excluded.progress,risks=excluded.risks",params![t.id,t.name,t.category,t.next_step,t.deadline,t.status.as_str(),t.parent_id,t.needs_review,t.archived,t.deleted,revision,now,t.owner_id.map(|id| id as i64),t.owner_name,t.progress,t.risks])?;
    tx.execute(
        "UPDATE tasks SET owner_identity=?1 WHERE id=?2",
        params![t.owner_identity, t.id],
    )?;
    tx.execute("DELETE FROM task_prerequisites WHERE task_id=?1", [&t.id])?;
    for p in &t.prerequisites {
        tx.execute(
            "INSERT INTO task_prerequisites(task_id,prerequisite_id) VALUES(?1,?2)",
            params![t.id, p],
        )?;
    }
    if old_status.as_deref() == Some("已完成")
        && (t.status != super::model::Status::Done || t.needs_review)
    {
        for (id, dependency) in super::relations::reopening_impact(&current, &t.id) {
            tx.execute("UPDATE tasks SET needs_review=CASE WHEN status='已完成' OR ?1 THEN 1 ELSE needs_review END,status=CASE WHEN ?1 AND status='进行中' THEN '阻塞' ELSE status END,revision=revision+1,updated_at=?2 WHERE id=?3",params![dependency,now,id])?;
            tx.execute("INSERT INTO task_history(task_id,happened_at,action,detail) VALUES(?1,?2,'依赖复核',?3)",params![id,now,format!("关联任务「{}」已重开或待核对，请重新检查安排",t.name)])?;
        }
    }
    if record_history {
        tx.execute(
            "INSERT INTO task_history(task_id,happened_at,action,detail,source_id) VALUES(?1,?2,?3,?4,?5)",
            params![
                t.id,
                now,
                action,
                change_detail(current.iter().find(|old| old.id == t.id), t, detail),
                source_id
            ],
        )?;
    }
    Ok(())
}

impl Store {
    /// 只补旧本机负责人身份，不按同名人员重绑；已有永久身份绝不覆盖。
    pub(crate) fn bind_legacy_owners(
        &mut self,
        vocabulary: &[crate::models::VocabularyEntry],
    ) -> Result<()> {
        let people: Vec<_> = vocabulary
            .iter()
            .filter(|e| {
                e.category == crate::models::VocabularyCategory::Person && !e.identity.is_empty()
            })
            .collect();
        if people.is_empty() {
            return Ok(());
        }
        let mut query = self.conn.prepare("SELECT id,owner_id,owner_name FROM tasks WHERE owner_identity='' AND owner_id IS NOT NULL")?;
        let rows = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        for (task, id, name) in rows {
            let matched: Vec<_> = people
                .iter()
                .filter(|e| e.id == id as u64 && e.canonical == name)
                .collect();
            if matched.len() == 1 {
                tx.execute(
                    "UPDATE tasks SET owner_identity=?1 WHERE id=?2 AND owner_identity=''",
                    params![matched[0].identity, task],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}
