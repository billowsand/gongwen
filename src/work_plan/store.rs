//! 工作计划库：路线图与周工作台账的结构化表，以及它们在稿件库里的壳记录。
//!
//! 计划在 `manuscripts` 里有一条稿件壳（`document_type` 为 `roadmap` / `weekly`），
//! 与公文共用身份、状态、版本链与同步修订链；结构化数据仍在本模块的 `wp_*` 表。
//! 壳的 `content_markdown` 存整份计划的规范化 JSON，是版本与同步的载荷；本地保存时
//! 先写 `wp_*` 再更新壳并提交版本（先检查归档与冲突），壳有外部更新（gwx 导入、
//! 回退）时再反向还原成 `wp_*`。版本对比不做，只保留版本列表与回退。

use super::model::*;
use crate::manuscript::{ManuscriptStore, VersionRow};
use crate::models::ManuscriptStatus;
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

const MODULE: &str = "work_plan";
const SCHEMA_VERSION: i64 = 3;

const DDL: &str = "\
CREATE TABLE IF NOT EXISTS wp_docs(
  id TEXT PRIMARY KEY,
  manuscript_id INTEGER NOT NULL DEFAULT 0,
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  revision INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS wp_road_categories(
  id TEXT PRIMARY KEY,
  doc_id TEXT NOT NULL,
  name TEXT NOT NULL,
  sort INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS wp_road_tasks(
  id TEXT PRIMARY KEY,
  doc_id TEXT NOT NULL,
  category_id TEXT NOT NULL,
  code TEXT NOT NULL DEFAULT '',
  subcategory TEXT NOT NULL DEFAULT '',
  name TEXT NOT NULL DEFAULT '',
  sort INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS wp_road_nodes(
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL,
  name TEXT NOT NULL DEFAULT '',
  due_ym TEXT NOT NULL DEFAULT '',
  deliverable TEXT NOT NULL DEFAULT '',
  acceptance TEXT NOT NULL DEFAULT '',
  acceptance_items TEXT NOT NULL DEFAULT '[]',
  responsible TEXT NOT NULL DEFAULT '[]',
  status TEXT NOT NULL DEFAULT '',
  sort INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS wp_week_groups(
  id TEXT PRIMARY KEY,
  doc_id TEXT NOT NULL,
  name TEXT NOT NULL,
  sort INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS wp_week_tasks(
  id TEXT PRIMARY KEY,
  doc_id TEXT NOT NULL,
  group_id TEXT NOT NULL,
  code TEXT NOT NULL DEFAULT '',
  name TEXT NOT NULL DEFAULT '',
  source TEXT NOT NULL DEFAULT '',
  owners TEXT NOT NULL DEFAULT '[]',
  archived INTEGER NOT NULL DEFAULT 0,
  sort INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS wp_week_entries(
  task_id TEXT NOT NULL,
  week_start TEXT NOT NULL,
  plan TEXT NOT NULL DEFAULT '',
  exec TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT '',
  PRIMARY KEY(task_id, week_start)
);
CREATE INDEX IF NOT EXISTS wp_road_tasks_doc ON wp_road_tasks(doc_id);
CREATE INDEX IF NOT EXISTS wp_road_nodes_task ON wp_road_nodes(task_id);
CREATE INDEX IF NOT EXISTS wp_week_tasks_doc ON wp_week_tasks(doc_id);
CREATE INDEX IF NOT EXISTS wp_week_entries_week ON wp_week_entries(week_start);
";

/// 文档类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocKind {
    Roadmap,
    Weekly,
}

impl DocKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Roadmap => "roadmap",
            Self::Weekly => "weekly",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "roadmap" => Some(Self::Roadmap),
            "weekly" => Some(Self::Weekly),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Roadmap => "路线图",
            Self::Weekly => "周工作计划",
        }
    }
}

/// 稿件库列表里的一行计划摘要。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocSummary {
    /// 稿件壳 id（稿件库、版本、标签页都按它识别）。
    pub manuscript_id: i64,
    pub id: String,
    pub kind: DocKind,
    pub title: String,
    pub status: ManuscriptStatus,
    pub updated_at: String,
    /// 路线图：重点任务数；周台账：任务数。
    pub tasks: usize,
    /// 路线图：节点数；周台账：已填周数。
    pub nodes: usize,
}

pub struct Store {
    pub(super) conn: Connection,
    manuscripts: ManuscriptStore,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let manuscripts = ManuscriptStore::open(path)?;
        let conn = crate::platform::db::open_connection(
            path,
            &crate::platform::db::DbOpenOptions::read_write(),
        )?;
        crate::platform::db::ensure_module_schema(&conn, MODULE, SCHEMA_VERSION, |conn| {
            conn.execute_batch(DDL).context("初始化工作计划表失败")?;
            if !crate::platform::db::column_exists(conn, "wp_docs", "manuscript_id")? {
                conn.execute_batch(
                    "ALTER TABLE wp_docs ADD COLUMN manuscript_id INTEGER NOT NULL DEFAULT 0",
                )?;
            }
            if !crate::platform::db::column_exists(conn, "wp_road_nodes", "acceptance_items")? {
                conn.execute_batch(
                    "ALTER TABLE wp_road_nodes ADD COLUMN acceptance_items TEXT NOT NULL DEFAULT '[]'",
                )?;
            }
            Ok(())
        })?;
        let mut store = Self { conn, manuscripts };
        store.sync_shells()?;
        // 把壳的更新时间同步回 wp_docs，供列表排序使用（gwx 导入可能只更新壳）。
        let rows = store.manuscripts.list_plan_shells()?;
        for (ms_id, _, title, _, _) in rows {
            store.conn.execute(
                "UPDATE wp_docs SET title=(SELECT title FROM manuscripts WHERE id=?1) WHERE manuscript_id=?1 AND title<>?2",
                params![ms_id, title],
            )?;
        }
        Ok(store)
    }

    /// 把稿件库里的计划壳与 `wp_*` 表对齐：
    /// 1. 旧数据没有壳的，建壳并提交第 1 版；
    /// 2. 壳的内容比 `wp_*` 新（gwx 导入 / 外部更新）的，按壳的 JSON 还原 `wp_*`；
    /// 3. 只有壳没有结构化数据的（gwx 导入的新计划），按壳新建 `wp_*` 行。
    fn sync_shells(&mut self) -> Result<()> {
        // 1. 旧数据补壳。
        let legacy = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, kind, title, note, created_at FROM wp_docs WHERE manuscript_id IS NULL OR manuscript_id=0")?;
            stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, kind, title, note, created_at) in legacy {
            let payload = match DocKind::parse(&kind) {
                Some(DocKind::Roadmap) => encode_roadmap(&self.load_roadmap_raw(&id)?)?,
                Some(DocKind::Weekly) => encode_weekly(&self.load_weekly_raw(&id)?)?,
                None => continue,
            };
            let ms_id = self
                .manuscripts
                .create_plan_shell(&kind, &title, &note, &payload)?;
            self.conn.execute(
                "UPDATE wp_docs SET manuscript_id=?2 WHERE id=?1",
                params![id, ms_id],
            )?;
            let _ = created_at;
        }
        // 2/3. 壳 → 结构化数据。
        let shells = self.manuscripts.list_plan_shells()?;
        for (ms_id, doc_type, _title, payload, _status) in shells {
            let Some(kind) = DocKind::parse(&doc_type) else {
                continue;
            };
            let linked: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM wp_docs WHERE manuscript_id=?1",
                    [ms_id],
                    |row| row.get(0),
                )
                .optional()?;
            match linked {
                Some(doc_id) => {
                    let current_payload = match kind {
                        DocKind::Roadmap => self
                            .load_roadmap_raw(&doc_id)
                            .ok()
                            .and_then(|doc| encode_roadmap(&doc).ok()),
                        DocKind::Weekly => self
                            .load_weekly_raw(&doc_id)
                            .ok()
                            .and_then(|doc| encode_weekly(&doc).ok()),
                    };
                    if current_payload.as_deref() != Some(payload.as_str()) {
                        // 壳更新（gwx 导入 / 回退）：按壳的 JSON 重写 wp 表，保留原 doc_id。
                        match kind {
                            DocKind::Roadmap => {
                                let mut doc = decode_roadmap(&payload)?;
                                doc.id = doc_id;
                                doc.manuscript_id = ms_id;
                                self.write_roadmap_tx(&mut doc, true)?;
                            }
                            DocKind::Weekly => {
                                let mut doc = decode_weekly(&payload)?;
                                doc.id = doc_id;
                                doc.manuscript_id = ms_id;
                                self.write_weekly_tx(&mut doc, true)?;
                            }
                        }
                    }
                }
                None => match kind {
                    DocKind::Roadmap => {
                        let mut doc = decode_roadmap(&payload)?;
                        doc.manuscript_id = ms_id;
                        doc.revision = 1;
                        self.write_roadmap_tx(&mut doc, false)?;
                    }
                    DocKind::Weekly => {
                        let mut doc = decode_weekly(&payload)?;
                        doc.manuscript_id = ms_id;
                        doc.revision = 1;
                        self.write_weekly_tx(&mut doc, false)?;
                    }
                },
            }
        }
        Ok(())
    }

    /// 文档列表（按更新时间倒序），包含稿件壳状态，供稿件库统一列表使用。
    pub fn list(&self, kind: DocKind) -> Result<Vec<DocSummary>> {
        let mut stmt = self.conn.prepare(
            "SELECT d.manuscript_id, d.id, d.title, m.status, d.updated_at
             FROM wp_docs d JOIN manuscripts m ON m.id = d.manuscript_id
             WHERE d.kind=?1 ORDER BY d.updated_at DESC, d.id",
        )?;
        let rows = stmt
            .query_map([kind.as_str()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (manuscript_id, id, title, status, updated_at) in rows {
            let (tasks, nodes) = self.counts(kind, &id)?;
            out.push(DocSummary {
                manuscript_id,
                id,
                kind,
                title,
                status: parse_status(&status),
                updated_at,
                tasks,
                nodes,
            });
        }
        Ok(out)
    }

    fn counts(&self, kind: DocKind, id: &str) -> Result<(usize, usize)> {
        match kind {
            DocKind::Roadmap => {
                let tasks: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM wp_road_tasks WHERE doc_id=?1",
                    [id],
                    |row| row.get(0),
                )?;
                let nodes: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM wp_road_nodes n JOIN wp_road_tasks t ON n.task_id=t.id WHERE t.doc_id=?1",
                    [id],
                    |row| row.get(0),
                )?;
                Ok((tasks as usize, nodes as usize))
            }
            DocKind::Weekly => {
                let tasks: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM wp_week_tasks WHERE doc_id=?1",
                    [id],
                    |row| row.get(0),
                )?;
                let weeks: i64 = self.conn.query_row(
                    "SELECT COUNT(DISTINCT e.week_start) FROM wp_week_entries e JOIN wp_week_tasks t ON e.task_id=t.id WHERE t.doc_id=?1 AND (TRIM(e.plan)<>'' OR TRIM(e.exec)<>'' OR e.status<>'')",
                    [id],
                    |row| row.get(0),
                )?;
                Ok((tasks as usize, weeks as usize))
            }
        }
    }

    pub fn create_roadmap(&mut self, title: &str) -> Result<RoadmapDoc> {
        let title = normalize_title(title, "未命名路线图");
        let mut doc = RoadmapDoc::blank(title);
        let payload = encode_roadmap(&doc)?;
        let ms_id = self
            .manuscripts
            .create_plan_shell("roadmap", &doc.title, &doc.note, &payload)?;
        doc.manuscript_id = ms_id;
        self.write_roadmap_tx(&mut doc, false)?;
        Ok(doc)
    }

    pub fn create_weekly(&mut self, title: &str) -> Result<WeeklyDoc> {
        let title = normalize_title(title, "未命名周工作台账");
        let mut doc = WeeklyDoc::blank(title);
        let payload = encode_weekly(&doc)?;
        let ms_id = self
            .manuscripts
            .create_plan_shell("weekly", &doc.title, &doc.note, &payload)?;
        doc.manuscript_id = ms_id;
        self.write_weekly_tx(&mut doc, false)?;
        Ok(doc)
    }

    /// 从 Excel 导入新建一份路线图：建壳（第 1 版）并写结构化数据。
    pub fn import_roadmap(&mut self, mut doc: RoadmapDoc) -> Result<RoadmapDoc> {
        let title = normalize_title(&doc.title, "导入的路线图");
        doc.title = title.clone();
        if doc.id.is_empty() || self.doc_exists(&doc.id, "roadmap")? {
            doc.id = uuid::Uuid::new_v4().to_string();
        }
        ensure_child_ids(&mut doc);
        let payload = encode_roadmap(&doc)?;
        let ms_id = self
            .manuscripts
            .create_plan_shell("roadmap", &title, &doc.note, &payload)?;
        doc.manuscript_id = ms_id;
        doc.revision = 1;
        self.write_roadmap_tx(&mut doc, false)?;
        Ok(doc)
    }

    pub fn import_weekly(&mut self, mut doc: WeeklyDoc) -> Result<WeeklyDoc> {
        let title = normalize_title(&doc.title, "导入的周工作台账");
        doc.title = title.clone();
        if doc.id.is_empty() || self.doc_exists(&doc.id, "weekly")? {
            doc.id = uuid::Uuid::new_v4().to_string();
        }
        ensure_child_ids_weekly(&mut doc);
        let payload = encode_weekly(&doc)?;
        let ms_id = self
            .manuscripts
            .create_plan_shell("weekly", &title, &doc.note, &payload)?;
        doc.manuscript_id = ms_id;
        doc.revision = 1;
        self.write_weekly_tx(&mut doc, false)?;
        Ok(doc)
    }

    /// 计划标题（稿件库标签、标签页标题用）。
    pub fn title_of(&self, manuscript_id: i64) -> Option<String> {
        self.conn
            .query_row(
                "SELECT title FROM wp_docs WHERE manuscript_id=?1",
                [manuscript_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// gwx 导入之后把壳还原成结构化数据。
    pub fn refresh_from_shells(&mut self) -> Result<()> {
        self.sync_shells()
    }

    /// 按稿件 id 打开一份计划（稿件库列表、标签页用）。
    pub fn open_plan(&self, manuscript_id: i64) -> Result<PlanDoc> {
        let kind_text = self.manuscripts.document_type_of(manuscript_id)?;
        match DocKind::parse(&kind_text) {
            Some(DocKind::Roadmap) => {
                Ok(PlanDoc::Roadmap(self.load_roadmap_by_shell(manuscript_id)?))
            }
            Some(DocKind::Weekly) => Ok(PlanDoc::Weekly(self.load_weekly_by_shell(manuscript_id)?)),
            _ => bail!("这不是一份工作计划"),
        }
    }

    fn load_roadmap_by_shell(&self, manuscript_id: i64) -> Result<RoadmapDoc> {
        let doc_id: String = self
            .conn
            .query_row(
                "SELECT id FROM wp_docs WHERE manuscript_id=?1 AND kind='roadmap'",
                [manuscript_id],
                |row| row.get(0),
            )
            .optional()?
            .context("工作计划的结构化数据不存在")?;
        let mut doc = self.load_roadmap_raw(&doc_id)?;
        doc.manuscript_id = manuscript_id;
        Ok(doc)
    }

    fn load_weekly_by_shell(&self, manuscript_id: i64) -> Result<WeeklyDoc> {
        let doc_id: String = self
            .conn
            .query_row(
                "SELECT id FROM wp_docs WHERE manuscript_id=?1 AND kind='weekly'",
                [manuscript_id],
                |row| row.get(0),
            )
            .optional()?
            .context("工作计划的结构化数据不存在")?;
        let mut doc = self.load_weekly_raw(&doc_id)?;
        doc.manuscript_id = manuscript_id;
        Ok(doc)
    }

    fn load_roadmap_raw(&self, id: &str) -> Result<RoadmapDoc> {
        let (title, note, created_at, updated_at, revision) = self
            .conn
            .query_row(
                "SELECT title, note, created_at, updated_at, revision FROM wp_docs WHERE id=?1 AND kind='roadmap'",
                [id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?
            .with_context(|| format!("路线图 {id} 不存在"))?;
        let mut doc = RoadmapDoc {
            id: id.to_string(),
            title,
            note,
            created_at,
            updated_at,
            revision,
            manuscript_id: 0,
            categories: Vec::new(),
        };
        let mut stmt = self.conn.prepare(
            "SELECT id, name FROM wp_road_categories WHERE doc_id=?1 ORDER BY sort, rowid",
        )?;
        let categories = stmt
            .query_map([id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut task_stmt = self.conn.prepare(
            "SELECT id, category_id, code, subcategory, name FROM wp_road_tasks WHERE doc_id=?1 ORDER BY sort, rowid",
        )?;
        let rows = task_stmt
            .query_map([id], |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    RoadTask {
                        id: row.get(0)?,
                        code: row.get(2)?,
                        subcategory: row.get(3)?,
                        name: row.get(4)?,
                        nodes: Vec::new(),
                    },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut by_category: std::collections::BTreeMap<String, Vec<RoadTask>> =
            std::collections::BTreeMap::new();
        for (category_id, task) in rows {
            by_category.entry(category_id).or_default().push(task);
        }
        let mut node_stmt = self.conn.prepare(
            "SELECT id, name, due_ym, deliverable, acceptance, responsible, status, acceptance_items FROM wp_road_nodes WHERE task_id=?1 ORDER BY sort, rowid",
        )?;
        for (cid, name) in &categories {
            let mut tasks = by_category.remove(cid).unwrap_or_default();
            for task in &mut tasks {
                let nodes = node_stmt
                    .query_map([&task.id], |row| {
                        let responsible: String = row.get(5)?;
                        let items_raw: String = row.get(7)?;
                        Ok(RoadNode {
                            id: row.get(0)?,
                            name: row.get(1)?,
                            due_ym: row.get(2)?,
                            deliverable: row.get(3)?,
                            acceptance: row.get(4)?,
                            acceptance_items: serde_json::from_str(&items_raw).unwrap_or_default(),
                            responsible: serde_json::from_str(&responsible).unwrap_or_default(),
                            status: NodeStatus::parse(&row.get::<_, String>(6)?),
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                task.nodes = nodes;
            }
            doc.categories.push(RoadCategory {
                id: cid.clone(),
                name: name.clone(),
                tasks,
            });
        }
        Ok(doc)
    }

    fn write_roadmap_tx(&mut self, doc: &mut RoadmapDoc, existing: bool) -> Result<()> {
        let title = normalize_title(&doc.title, "未命名路线图");
        doc.title = title.clone();
        let now = crate::time_util::Local::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        if existing {
            tx.execute(
                "UPDATE wp_docs SET title=?2, note=?3, updated_at=?4, revision=revision+1 WHERE id=?1",
                params![doc.id, title, doc.note, now],
            )?;
        } else {
            // 导入或新建：同 id 已存在则覆盖（导入同名壳时按壳还原）。
            tx.execute(
                "INSERT INTO wp_docs(id, manuscript_id, kind, title, note, created_at, updated_at, revision)
                 VALUES(?1,?2,'roadmap',?3,?4,?5,?6,?7)
                 ON CONFLICT(id) DO UPDATE SET manuscript_id=excluded.manuscript_id, title=excluded.title, note=excluded.note, updated_at=excluded.updated_at, revision=revision+1",
                params![
                    doc.id,
                    doc.manuscript_id,
                    title,
                    doc.note,
                    if doc.created_at.is_empty() { now.clone() } else { doc.created_at.clone() },
                    now,
                    doc.revision.max(1)
                ],
            )?;
        }
        tx.execute("DELETE FROM wp_road_nodes WHERE task_id IN (SELECT id FROM wp_road_tasks WHERE doc_id=?1)", [&doc.id])?;
        tx.execute("DELETE FROM wp_road_tasks WHERE doc_id=?1", [&doc.id])?;
        tx.execute("DELETE FROM wp_road_categories WHERE doc_id=?1", [&doc.id])?;
        for (ci, category) in doc.categories.iter().enumerate() {
            tx.execute(
                "INSERT INTO wp_road_categories(id, doc_id, name, sort) VALUES(?1,?2,?3,?4)",
                params![category.id, doc.id, category.name, ci as i64],
            )?;
            for (ti, task) in category.tasks.iter().enumerate() {
                tx.execute(
                    "INSERT INTO wp_road_tasks(id, doc_id, category_id, code, subcategory, name, sort) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![task.id, doc.id, category.id, task.code, task.subcategory, task.name, ti as i64],
                )?;
                for (ni, node) in task.nodes.iter().enumerate() {
                    let responsible = serde_json::to_string(&node.responsible)?;
                    let items = serde_json::to_string(&node.acceptance_items)?;
                    tx.execute(
                        "INSERT INTO wp_road_nodes(id, task_id, name, due_ym, deliverable, acceptance, responsible, status, sort, acceptance_items) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                        params![node.id, task.id, node.name, node.due_ym, node.deliverable, node.acceptance, responsible, node.status.as_str(), ni as i64, items],
                    )?;
                }
            }
        }
        tx.commit()?;
        doc.updated_at = now;
        doc.revision = if existing {
            doc.revision + 1
        } else {
            doc.revision.max(1)
        };
        Ok(())
    }

    fn write_weekly_tx(&mut self, doc: &mut WeeklyDoc, existing: bool) -> Result<()> {
        let title = normalize_title(&doc.title, "未命名周工作台账");
        doc.title = title.clone();
        let now = crate::time_util::Local::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        if existing {
            tx.execute(
                "UPDATE wp_docs SET title=?2, note=?3, updated_at=?4, revision=revision+1 WHERE id=?1",
                params![doc.id, title, doc.note, now],
            )?;
        } else {
            tx.execute(
                "INSERT INTO wp_docs(id, manuscript_id, kind, title, note, created_at, updated_at, revision)
                 VALUES(?1,?2,'weekly',?3,?4,?5,?6,?7)
                 ON CONFLICT(id) DO UPDATE SET manuscript_id=excluded.manuscript_id, title=excluded.title, note=excluded.note, updated_at=excluded.updated_at, revision=revision+1",
                params![
                    doc.id,
                    doc.manuscript_id,
                    title,
                    doc.note,
                    if doc.created_at.is_empty() { now.clone() } else { doc.created_at.clone() },
                    now,
                    doc.revision.max(1)
                ],
            )?;
        }
        tx.execute(
            "DELETE FROM wp_week_entries WHERE task_id IN (SELECT id FROM wp_week_tasks WHERE doc_id=?1)",
            [&doc.id],
        )?;
        tx.execute("DELETE FROM wp_week_tasks WHERE doc_id=?1", [&doc.id])?;
        tx.execute("DELETE FROM wp_week_groups WHERE doc_id=?1", [&doc.id])?;
        for (gi, group) in doc.groups.iter().enumerate() {
            tx.execute(
                "INSERT INTO wp_week_groups(id, doc_id, name, sort) VALUES(?1,?2,?3,?4)",
                params![group.id, doc.id, group.name, gi as i64],
            )?;
        }
        for (ti, task) in doc.tasks.iter().enumerate() {
            let owners = serde_json::to_string(&task.owners)?;
            tx.execute(
                "INSERT INTO wp_week_tasks(id, doc_id, group_id, code, name, source, owners, archived, sort) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![task.id, doc.id, task.group_id, task.code, task.name, task.source, owners, i64::from(task.archived), ti as i64],
            )?;
        }
        for entry in &doc.entries {
            if entry.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT INTO wp_week_entries(task_id, week_start, plan, exec, status) VALUES(?1,?2,?3,?4,?5)",
                params![entry.task_id, entry.week_start, entry.plan, entry.exec, entry.status.as_str()],
            )?;
        }
        tx.commit()?;
        doc.updated_at = now;
        doc.revision = if existing {
            doc.revision + 1
        } else {
            doc.revision.max(1)
        };
        Ok(())
    }

    fn load_weekly_raw(&self, id: &str) -> Result<WeeklyDoc> {
        let (title, note, created_at, updated_at, revision) = self
            .conn
            .query_row(
                "SELECT title, note, created_at, updated_at, revision FROM wp_docs WHERE id=?1 AND kind='weekly'",
                [id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?
            .with_context(|| format!("周工作台账 {id} 不存在"))?;
        let mut doc = WeeklyDoc {
            id: id.to_string(),
            title,
            note,
            created_at,
            updated_at,
            revision,
            manuscript_id: 0,
            groups: Vec::new(),
            tasks: Vec::new(),
            entries: Vec::new(),
        };
        let mut stmt = self
            .conn
            .prepare("SELECT id, name FROM wp_week_groups WHERE doc_id=?1 ORDER BY sort, rowid")?;
        doc.groups = stmt
            .query_map([id], |row| {
                Ok(WeekGroup {
                    id: row.get(0)?,
                    name: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = self.conn.prepare(
            "SELECT id, group_id, code, name, source, owners, archived FROM wp_week_tasks WHERE doc_id=?1 ORDER BY sort, rowid",
        )?;
        doc.tasks = stmt
            .query_map([id], |row| {
                let owners: String = row.get(5)?;
                Ok(WeekTask {
                    id: row.get(0)?,
                    group_id: row.get(1)?,
                    code: row.get(2)?,
                    name: row.get(3)?,
                    source: row.get(4)?,
                    owners: serde_json::from_str(&owners).unwrap_or_default(),
                    archived: row.get::<_, i64>(6)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = self.conn.prepare(
            "SELECT e.task_id, e.week_start, e.plan, e.exec, e.status FROM wp_week_entries e JOIN wp_week_tasks t ON e.task_id=t.id WHERE t.doc_id=?1",
        )?;
        doc.entries = stmt
            .query_map([id], |row| {
                Ok(WeekEntry {
                    task_id: row.get(0)?,
                    week_start: row.get(1)?,
                    plan: row.get(2)?,
                    exec: row.get(3)?,
                    status: WeekStatus::parse(&row.get::<_, String>(4)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(doc)
    }

    /// 保存路线图：写 `wp_*`、更新稿件壳并提交版本（有变化时）。`comment` 为版本说明。
    pub fn save_roadmap_with_comment(
        &mut self,
        doc: &mut RoadmapDoc,
        comment: &str,
    ) -> Result<bool> {
        self.ensure_editable(doc.manuscript_id)?;
        let existing = self.doc_exists(&doc.id, "roadmap")?;
        self.write_roadmap_tx(doc, existing)?;
        let payload = encode_roadmap(doc)?;
        let created = self.manuscripts.save_plan_shell(
            doc.manuscript_id,
            &doc.title,
            &doc.note,
            &payload,
            "编辑保存",
            comment,
        )?;
        Ok(created)
    }

    #[allow(dead_code)]
    pub fn save_roadmap(&mut self, doc: &mut RoadmapDoc) -> Result<()> {
        self.save_roadmap_with_comment(doc, "")?;
        Ok(())
    }

    pub fn save_weekly_with_comment(&mut self, doc: &mut WeeklyDoc, comment: &str) -> Result<bool> {
        self.ensure_editable(doc.manuscript_id)?;
        let existing = self.doc_exists(&doc.id, "weekly")?;
        self.write_weekly_tx(doc, existing)?;
        let payload = encode_weekly(doc)?;
        let created = self.manuscripts.save_plan_shell(
            doc.manuscript_id,
            &doc.title,
            &doc.note,
            &payload,
            "编辑保存",
            comment,
        )?;
        Ok(created)
    }

    #[allow(dead_code)]
    pub fn save_weekly(&mut self, doc: &mut WeeklyDoc) -> Result<()> {
        self.save_weekly_with_comment(doc, "")?;
        Ok(())
    }

    fn ensure_editable(&self, manuscript_id: i64) -> Result<()> {
        if manuscript_id <= 0 {
            bail!("这份工作计划还没有对应的稿件记录，请重新打开后重试");
        }
        let status = self.manuscripts.plan_status(manuscript_id)?;
        if status == ManuscriptStatus::Archived {
            bail!("已归档的工作计划不可修改");
        }
        Ok(())
    }

    fn doc_exists(&self, id: &str, kind: &str) -> Result<bool> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM wp_docs WHERE id=?1 AND kind=?2",
            params![id, kind],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// 删除计划：先删结构化数据，再删稿件壳（版本与同步修订随外键级联）。
    pub fn delete(&mut self, kind: DocKind, id: &str) -> Result<()> {
        let ms_id: i64 = self
            .conn
            .query_row(
                "SELECT manuscript_id FROM wp_docs WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if ms_id > 0 && self.manuscripts.plan_status(ms_id)? == ManuscriptStatus::Archived {
            bail!("已归档的工作计划不可删除");
        }
        let tx = self.conn.transaction()?;
        match kind {
            DocKind::Roadmap => {
                tx.execute(
                    "DELETE FROM wp_road_nodes WHERE task_id IN (SELECT id FROM wp_road_tasks WHERE doc_id=?1)",
                    [id],
                )?;
                tx.execute("DELETE FROM wp_road_tasks WHERE doc_id=?1", [id])?;
                tx.execute("DELETE FROM wp_road_categories WHERE doc_id=?1", [id])?;
            }
            DocKind::Weekly => {
                tx.execute(
                    "DELETE FROM wp_week_entries WHERE task_id IN (SELECT id FROM wp_week_tasks WHERE doc_id=?1)",
                    [id],
                )?;
                tx.execute("DELETE FROM wp_week_tasks WHERE doc_id=?1", [id])?;
                tx.execute("DELETE FROM wp_week_groups WHERE doc_id=?1", [id])?;
            }
        }
        tx.execute(
            "DELETE FROM wp_docs WHERE id=?1 AND kind=?2",
            params![id, kind.as_str()],
        )?;
        tx.commit()?;
        if ms_id > 0 {
            self.manuscripts.delete_preserving_live(ms_id, &[])?;
        }
        Ok(())
    }

    /// 归档计划（稿件壳状态改为已归档，归档后不可编辑 / 提交版本 / 删除）。
    pub fn archive(&mut self, manuscript_id: i64) -> Result<()> {
        self.manuscripts
            .set_status(manuscript_id, ManuscriptStatus::Archived)
    }

    /// 计划壳状态（草稿 / 归档）。
    pub fn plan_status(&self, manuscript_id: i64) -> Result<ManuscriptStatus> {
        self.manuscripts.plan_status(manuscript_id)
    }

    /// 版本列表（只用于展示与回退）。
    pub fn versions(&mut self, manuscript_id: i64) -> Result<Vec<VersionRow>> {
        self.manuscripts.list_manuscript_versions(manuscript_id)
    }

    /// 回退路线图到指定版本：把旧版本 JSON 写回 `wp_*`，并追加一个新版本（不抹历史）。
    pub fn rollback_roadmap(
        &mut self,
        manuscript_id: i64,
        version_number: i64,
    ) -> Result<RoadmapDoc> {
        self.ensure_editable(manuscript_id)?;
        let payload = self
            .manuscripts
            .plan_version_payload(manuscript_id, version_number)?;
        let mut doc = decode_roadmap(&payload)?;
        let existing_id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM wp_docs WHERE manuscript_id=?1 AND kind='roadmap'",
                [manuscript_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = existing_id {
            doc.id = id;
        }
        doc.manuscript_id = manuscript_id;
        doc.revision = 1;
        self.write_roadmap_tx(&mut doc, true)?;
        self.manuscripts.save_plan_shell(
            manuscript_id,
            &doc.title,
            &doc.note,
            &encode_roadmap(&doc)?,
            &format!("回退到第 {version_number} 版"),
            "",
        )?;
        Ok(doc)
    }

    pub fn rollback_weekly(
        &mut self,
        manuscript_id: i64,
        version_number: i64,
    ) -> Result<WeeklyDoc> {
        self.ensure_editable(manuscript_id)?;
        let payload = self
            .manuscripts
            .plan_version_payload(manuscript_id, version_number)?;
        let mut doc = decode_weekly(&payload)?;
        let existing_id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM wp_docs WHERE manuscript_id=?1 AND kind='weekly'",
                [manuscript_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = existing_id {
            doc.id = id;
        }
        doc.manuscript_id = manuscript_id;
        doc.revision = 1;
        self.write_weekly_tx(&mut doc, true)?;
        self.manuscripts.save_plan_shell(
            manuscript_id,
            &doc.title,
            &doc.note,
            &encode_weekly(&doc)?,
            &format!("回退到第 {version_number} 版"),
            "",
        )?;
        Ok(doc)
    }
}

/// 打开一份计划得到的具体文档。
pub enum PlanDoc {
    Roadmap(RoadmapDoc),
    Weekly(WeeklyDoc),
}

fn ensure_child_ids(doc: &mut RoadmapDoc) {
    for category in &mut doc.categories {
        if category.id.is_empty() {
            category.id = uuid::Uuid::new_v4().to_string();
        }
        for task in &mut category.tasks {
            if task.id.is_empty() {
                task.id = uuid::Uuid::new_v4().to_string();
            }
            for node in &mut task.nodes {
                if node.id.is_empty() {
                    node.id = uuid::Uuid::new_v4().to_string();
                }
            }
        }
    }
}

fn ensure_child_ids_weekly(doc: &mut WeeklyDoc) {
    let mut remap: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for group in &mut doc.groups {
        if group.id.is_empty() {
            group.id = uuid::Uuid::new_v4().to_string();
        }
    }
    for task in &mut doc.tasks {
        if task.id.is_empty() {
            let new_id = uuid::Uuid::new_v4().to_string();
            remap.insert(task.id.clone(), new_id.clone());
            task.id = new_id;
        }
    }
    for entry in &mut doc.entries {
        if let Some(new_id) = remap.get(&entry.task_id) {
            entry.task_id = new_id.clone();
        }
    }
}

fn normalize_title(title: &str, fallback: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_status(value: &str) -> ManuscriptStatus {
    match value {
        "Archived" => ManuscriptStatus::Archived,
        "Published" => ManuscriptStatus::Published,
        _ => ManuscriptStatus::Draft,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn store() -> (Store, PathBuf) {
        let path =
            std::env::temp_dir().join(format!("gongwen-wp-test-{}.db", uuid::Uuid::new_v4()));
        (Store::open(&path).unwrap(), path)
    }

    fn sample_roadmap() -> RoadmapDoc {
        let mut doc = RoadmapDoc::blank("测试路线图");
        doc.categories.push(RoadCategory {
            id: "c1".into(),
            name: "能力线".into(),
            tasks: vec![RoadTask {
                id: "t1".into(),
                code: "1".into(),
                subcategory: "需求管理".into(),
                name: "迭代优化报告".into(),
                nodes: vec![
                    RoadNode {
                        id: "n1".into(),
                        name: "形成设计文件".into(),
                        due_ym: "2026-06".into(),
                        deliverable: "文件名".into(),
                        acceptance: "通过评审".into(),
                        acceptance_items: vec![AcceptItem {
                            text: "通过评审".into(),
                            done: false,
                        }],
                        responsible: vec![Responsible {
                            unit: "工程办".into(),
                            owner: "张三".into(),
                        }],
                        status: NodeStatus::Doing,
                    },
                    RoadNode {
                        id: "n2".into(),
                        name: "完成试点".into(),
                        due_ym: "2026-12".into(),
                        ..RoadNode::default()
                    },
                ],
            }],
        });
        doc.categories.push(RoadCategory {
            id: "c2".into(),
            name: "空类别".into(),
            tasks: Vec::new(),
        });
        doc
    }

    #[test]
    fn create_save_version_rollback() {
        let (mut store, path) = store();
        let mut doc = store.create_roadmap("新建路线图").unwrap();
        assert!(doc.manuscript_id > 0);
        // 新建壳提交第 1 版。
        let versions = store.versions(doc.manuscript_id).unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].name, "创建");

        let mut first = sample_roadmap();
        first.id = doc.id.clone();
        first.manuscript_id = doc.manuscript_id;
        first.revision = doc.revision;
        doc = first;
        store
            .save_roadmap_with_comment(&mut doc, "第一次填报")
            .unwrap();
        assert_eq!(store.versions(doc.manuscript_id).unwrap().len(), 2);

        // 无变化再保存不产生新版本。
        store
            .save_roadmap_with_comment(&mut doc, "重复保存")
            .unwrap();
        assert_eq!(store.versions(doc.manuscript_id).unwrap().len(), 2);

        // 改动并保存。
        doc.categories[0].tasks[0].nodes[0].name = "改成新名字".into();
        doc.categories[0].tasks[0].nodes.pop();
        store.save_roadmap(&mut doc).unwrap();
        assert_eq!(store.versions(doc.manuscript_id).unwrap().len(), 3);

        // 回退到第 2 版：节点恢复两条，且追加新版本。
        let rolled = store.rollback_roadmap(doc.manuscript_id, 2).unwrap();
        let loaded = store.open_plan(doc.manuscript_id).unwrap();
        let crate::work_plan::PlanDoc::Roadmap(restored) = loaded else {
            panic!("应为路线图");
        };
        assert_eq!(restored.categories.len(), 2, "空类别也要恢复");
        assert_eq!(restored.categories[1].name, "空类别");
        assert_eq!(restored.categories[0].tasks[0].nodes.len(), 2);
        assert_eq!(
            restored.categories[0].tasks[0].nodes[0].name,
            "形成设计文件"
        );
        assert_eq!(
            restored.categories[0].tasks[0].nodes[0].responsible[0].owner,
            "张三"
        );
        let versions = store.versions(doc.manuscript_id).unwrap();
        assert_eq!(versions.len(), 4);
        assert!(versions.last().unwrap().name.contains("回退到第 2 版"));
        let _ = (rolled, path);
    }

    #[test]
    fn weekly_save_and_archive_rules() {
        let (mut store, _path) = store();
        let mut doc = store.create_weekly("周台账").unwrap();
        let ms_id = doc.manuscript_id;
        doc.groups.push(WeekGroup {
            id: "g1".into(),
            name: "工程建设".into(),
        });
        doc.tasks.push(WeekTask {
            id: "t1".into(),
            group_id: "g1".into(),
            code: "1-1".into(),
            name: "任务".into(),
            source: "业务工作".into(),
            owners: vec!["张三".into(), "李四".into()],
            archived: false,
        });
        doc.entry_mut("t1", "2026-11-02").plan = "计划 A".into();
        doc.entry_mut("t1", "2026-11-02").exec = "执行 A".into();
        doc.entry_mut("t1", "2026-11-02").status = WeekStatus::Watch;
        store.save_weekly_with_comment(&mut doc, "").unwrap();
        let crate::work_plan::PlanDoc::Weekly(loaded) = store.open_plan(ms_id).unwrap() else {
            panic!();
        };
        assert_eq!(
            loaded.tasks[0].owners,
            vec!["张三".to_string(), "李四".to_string()]
        );
        assert_eq!(
            loaded.entry("t1", "2026-11-02").unwrap().status,
            WeekStatus::Watch
        );
        assert_eq!(store.versions(ms_id).unwrap().len(), 2);

        // 归档后拒绝保存、回退与删除。
        store.archive(ms_id).unwrap();
        assert!(store.save_weekly(&mut doc).is_err());
        assert!(store.rollback_weekly(ms_id, 1).is_err());
        assert!(store.delete(DocKind::Weekly, &doc.id).is_err());
        let summaries = store.list(DocKind::Weekly).unwrap();
        assert_eq!(summaries[0].status, ManuscriptStatus::Archived);
    }

    #[test]
    fn gwx_roundtrip_restores_plan_and_versions() {
        let (mut source, _p1) = store();
        let mut doc = source.create_roadmap("同步路线图").unwrap();
        let mut body = sample_roadmap();
        body.title = "同步路线图".into();
        body.id = doc.id.clone();
        body.manuscript_id = doc.manuscript_id;
        body.revision = doc.revision;
        doc = body;
        source.save_roadmap_with_comment(&mut doc, "填报").unwrap();
        let ms_id = doc.manuscript_id;

        let dir = std::env::temp_dir();
        let pkg = dir.join(format!("gongwen-wp-test-{}.gwx", uuid::Uuid::new_v4()));
        const PASSWORD: &str = "Jade!River7Cloud";
        crate::manuscript_io::export_zip_selected(
            &mut source.manuscripts,
            &[ms_id],
            &[],
            &pkg,
            PASSWORD,
            false,
        )
        .unwrap();

        let target_path = dir.join(format!("gongwen-wp-test-{}.db", uuid::Uuid::new_v4()));
        let mut target_store = crate::manuscript::ManuscriptStore::open(&target_path).unwrap();
        let manifest = crate::manuscript_io::read_manifest(&pkg, PASSWORD).unwrap();
        let previews = crate::manuscript_io::sync::inspect(&mut target_store, &manifest).unwrap();
        let manifest_hash =
            crate::manuscript::sync::bytes_hash(&serde_json::to_vec(&manifest).unwrap());
        let actions = vec![crate::manuscript_io::sync::ImportAction::New; previews.len()];
        crate::manuscript_io::sync::import_with_actions(
            &mut target_store,
            &pkg,
            PASSWORD,
            &manifest_hash,
            &actions,
            &previews,
        )
        .unwrap();
        drop(target_store);
        let mut restored = Store::open(&target_path).unwrap();
        let summaries = restored.list(DocKind::Roadmap).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].title, "同步路线图");
        let crate::work_plan::PlanDoc::Roadmap(loaded) =
            restored.open_plan(summaries[0].manuscript_id).unwrap()
        else {
            panic!();
        };
        assert_eq!(loaded.categories.len(), 2);
        assert_eq!(loaded.categories[0].tasks[0].nodes.len(), 2);
        assert_eq!(
            loaded.categories[0].tasks[0].nodes[0].responsible[0].unit,
            "工程办"
        );
        assert!(restored.versions(summaries[0].manuscript_id).unwrap().len() >= 2);
        let _ = std::fs::remove_file(pkg);
    }
}

#[cfg(test)]
mod checklist_tests {
    use super::*;

    #[test]
    fn acceptance_items_drive_status_and_persist() {
        let path = std::env::temp_dir().join(format!("gongwen-wp-cl-{}.db", uuid::Uuid::new_v4()));
        let mut store = Store::open(&path).unwrap();
        let mut doc = store.create_roadmap("清单路线图").unwrap();
        let node_id = "node-check-1".to_string();
        doc.categories.push(RoadCategory {
            id: "cat".into(),
            name: "类别".into(),
            tasks: vec![RoadTask {
                id: "task".into(),
                code: "1".into(),
                subcategory: "子类".into(),
                name: "重点任务".into(),
                nodes: vec![RoadNode {
                    id: node_id.clone(),
                    name: "节点".into(),
                    acceptance: "第一条标准\n第二条标准".into(),
                    acceptance_items: Vec::new(),
                    ..RoadNode::default()
                }],
            }],
        });
        let items = doc.categories[0].tasks[0].nodes[0].acceptance_list();
        assert_eq!(items.len(), 2);
        doc.categories[0].tasks[0].nodes[0].acceptance_items = items;
        doc.categories[0].tasks[0].nodes[0].sync_acceptance_text();
        store.save_roadmap(&mut doc).unwrap();

        // 默认未达成 → 未开始。
        let crate::work_plan::PlanDoc::Roadmap(loaded) =
            store.open_plan(doc.manuscript_id).unwrap()
        else {
            panic!()
        };
        let n = &loaded.categories[0].tasks[0].nodes[0];
        assert_eq!(n.effective_status(), NodeStatus::Todo);
        assert_eq!(n.acceptance_items.len(), 2);

        // 达成一条 → 进行中；全达成 → 已完成。
        let mut doc2 = loaded;
        doc2.categories[0].tasks[0].nodes[0].acceptance_items[0].done = true;
        let effective = doc2.categories[0].tasks[0].nodes[0].effective_status();
        assert_eq!(effective, NodeStatus::Doing);
        doc2.categories[0].tasks[0].nodes[0].status = effective;
        store.save_roadmap(&mut doc2).unwrap();
        let crate::work_plan::PlanDoc::Roadmap(l2) = store.open_plan(doc.manuscript_id).unwrap()
        else {
            panic!()
        };
        assert_eq!(
            l2.categories[0].tasks[0].nodes[0].effective_status(),
            NodeStatus::Doing
        );
        doc2 = l2;
        doc2.categories[0].tasks[0].nodes[0].acceptance_items[1].done = true;
        assert_eq!(
            doc2.categories[0].tasks[0].nodes[0].effective_status(),
            NodeStatus::Done
        );
        // 历史版本里仍能找到未确认时的状态。
        let v1 = store
            .manuscripts
            .plan_version_payload(doc.manuscript_id, 1)
            .unwrap();
        assert!(!v1.is_empty());
    }
}
