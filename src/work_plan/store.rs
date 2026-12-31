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
    manuscripts: ManuscriptStore,
    /// 同步壳体时跳过的坏壳说明（不阻断打开，交给界面提示）。
    sync_warnings: Vec<String>,
}

impl Store {
    /// 界面线程使用的入口：与稿件库共用同一条连接，写锁等待 300ms，不阻塞主线程。
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let manuscripts = ManuscriptStore::open_ui(path.as_ref())?;
        Self::open_with(manuscripts)
    }

    /// 后台导入线程使用的入口：允许等待正在进行的写事务更久一些。
    pub fn open_background(path: impl AsRef<Path>) -> Result<Self> {
        let manuscripts = ManuscriptStore::open(path.as_ref())?;
        Self::open_with(manuscripts)
    }

    fn open_with(manuscripts: ManuscriptStore) -> Result<Self> {
        crate::platform::db::ensure_module_schema(
            manuscripts.shared_conn(),
            MODULE,
            SCHEMA_VERSION,
            |conn| {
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
            },
        )?;
        let mut store = Self {
            manuscripts,
            sync_warnings: Vec::new(),
        };
        let warnings = store.sync_shells()?;
        store.sync_warnings.extend(warnings);
        // 把壳的标题同步回 wp_docs，供列表显示使用（gwx 导入可能只更新壳）。
        let rows = store.manuscripts.list_plan_shells()?;
        for (ms_id, _, title, _, _) in rows {
            store.manuscripts.shared_conn().execute(
                "UPDATE wp_docs SET title=(SELECT title FROM manuscripts WHERE id=?1) WHERE manuscript_id=?1 AND title<>?2",
                params![ms_id, title],
            )?;
        }
        Ok(store)
    }

    /// 取出并清空同步时收集的异常提示。
    pub fn take_sync_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.sync_warnings)
    }

    /// 把稿件库里的计划壳与 `wp_*` 表对齐：
    /// 1. 旧数据没有壳的，建壳并提交第 1 版；
    /// 2. 壳的内容比 `wp_*` 新（gwx 导入 / 外部更新）的，按壳的 JSON 还原 `wp_*`；
    /// 3. 只有壳没有结构化数据的（gwx 导入的新计划），按壳新建 `wp_*` 行。
    ///
    /// 单个坏壳（非法 JSON、冲突等）只跳过并记入提示，不拖垮整个工作计划库。
    fn sync_shells(&mut self) -> Result<Vec<String>> {
        let mut warnings = Vec::new();
        // 1. 旧数据补壳。
        let legacy = {
            let conn = self.manuscripts.shared_conn();
            let mut stmt = conn.prepare("SELECT id, kind, title, note, created_at FROM wp_docs WHERE manuscript_id IS NULL OR manuscript_id=0")?;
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
        for (id, kind, title, note, _created_at) in legacy {
            let result = (|| -> Result<()> {
                let payload = match DocKind::parse(&kind) {
                    Some(DocKind::Roadmap) => encode_roadmap(&self.load_roadmap_raw(&id)?)?,
                    Some(DocKind::Weekly) => encode_weekly(&self.load_weekly_raw(&id)?)?,
                    None => return Ok(()),
                };
                let ms_id = self
                    .manuscripts
                    .create_plan_shell(&kind, &title, &note, &payload)?;
                self.manuscripts.shared_conn().execute(
                    "UPDATE wp_docs SET manuscript_id=?2 WHERE id=?1",
                    params![id, ms_id],
                )?;
                Ok(())
            })();
            if let Err(error) = result {
                warnings.push(format!("补建旧计划「{title}」的稿件壳失败：{error:#}"));
            }
        }
        // 2/3. 壳 → 结构化数据。
        let shells = self.manuscripts.list_plan_shells()?;
        for (ms_id, doc_type, title, payload, status) in shells {
            if let Err(error) = self.sync_one_shell(ms_id, &doc_type, &title, &payload, &status) {
                warnings.push(format!(
                    "同步计划「{}」的结构化数据失败，已跳过：{error:#}",
                    title.trim()
                ));
            }
        }
        Ok(warnings)
    }

    fn sync_one_shell(
        &mut self,
        ms_id: i64,
        doc_type: &str,
        _title: &str,
        payload: &str,
        _status: &str,
    ) -> Result<()> {
        let Some(kind) = DocKind::parse(doc_type) else {
            return Ok(());
        };
        let linked: Option<String> = self
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT id FROM wp_docs WHERE manuscript_id=?1",
                [ms_id],
                |row| row.get(0),
            )
            .optional()?;
        let now = crate::time_util::Local::now().to_rfc3339();
        match linked {
            Some(doc_id) => {
                let (mut doc, stored) = match kind {
                    DocKind::Roadmap => {
                        let mut doc = decode_roadmap(payload)?;
                        doc.id = doc_id.clone();
                        doc.manuscript_id = ms_id;
                        prepare_roadmap_for_write(self.manuscripts.shared_conn(), &mut doc)?;
                        let stored = self
                            .load_roadmap_raw(&doc_id)
                            .ok()
                            .and_then(|d| encode_roadmap(&d).ok());
                        (PlanPayloadDoc::Roadmap(doc), stored)
                    }
                    DocKind::Weekly => {
                        let mut doc = decode_weekly(payload)?;
                        doc.id = doc_id.clone();
                        doc.manuscript_id = ms_id;
                        prepare_weekly_for_write(self.manuscripts.shared_conn(), &mut doc)?;
                        let stored = self
                            .load_weekly_raw(&doc_id)
                            .ok()
                            .and_then(|d| encode_weekly(&d).ok());
                        (PlanPayloadDoc::Weekly(doc), stored)
                    }
                };
                let canonical_payload = doc.encode()?;
                if stored.as_deref() == Some(canonical_payload.as_str()) {
                    if canonical_payload != payload {
                        let (title, note) = doc.title_note();
                        self.manuscripts.overwrite_plan_shell_payload(
                            ms_id,
                            &title,
                            &note,
                            &canonical_payload,
                        )?;
                    }
                    return Ok(());
                }
                // 壳更新（gwx 导入 / 回退 / 载荷规范化）：按壳的 JSON 重写 wp 表，保留原 doc_id。
                let tx = self.manuscripts.shared_conn_mut().transaction()?;
                match &mut doc {
                    PlanPayloadDoc::Roadmap(doc) => write_roadmap_on(&tx, doc, true, &now)?,
                    PlanPayloadDoc::Weekly(doc) => write_weekly_on(&tx, doc, true, &now)?,
                }
                tx.commit()?;
                if canonical_payload != payload {
                    let (title, note) = doc.title_note();
                    self.manuscripts.overwrite_plan_shell_payload(
                        ms_id,
                        &title,
                        &note,
                        &canonical_payload,
                    )?;
                }
            }
            None => {
                let mut doc = match kind {
                    DocKind::Roadmap => decode_roadmap(payload).map(PlanPayloadDoc::Roadmap),
                    DocKind::Weekly => decode_weekly(payload).map(PlanPayloadDoc::Weekly),
                }?;
                let owner: Option<i64> = self
                    .manuscripts
                    .shared_conn()
                    .query_row(
                        "SELECT manuscript_id FROM wp_docs WHERE id=?1",
                        [doc.id()],
                        |row| row.get(0),
                    )
                    .optional()?;
                // 新壳：doc id 为空或撞到已有计划（例如 gwx 复制同一份计划）时重新生成；
                // 子项 id 由 prepare_* 按全局主键冲突重新分配。
                if doc.id().is_empty() || owner.is_some() {
                    doc.set_id(uuid::Uuid::new_v4().to_string());
                }
                doc.set_manuscript_id(ms_id);
                match &mut doc {
                    PlanPayloadDoc::Roadmap(doc) => {
                        doc.revision = 1;
                        prepare_roadmap_for_write(self.manuscripts.shared_conn(), doc)?;
                    }
                    PlanPayloadDoc::Weekly(doc) => {
                        doc.revision = 1;
                        prepare_weekly_for_write(self.manuscripts.shared_conn(), doc)?;
                    }
                }
                let canonical_payload = doc.encode()?;
                let tx = self.manuscripts.shared_conn_mut().transaction()?;
                match &mut doc {
                    PlanPayloadDoc::Roadmap(doc) => write_roadmap_on(&tx, doc, false, &now)?,
                    PlanPayloadDoc::Weekly(doc) => write_weekly_on(&tx, doc, false, &now)?,
                }
                tx.commit()?;
                if canonical_payload != payload {
                    let (title, note) = doc.title_note();
                    self.manuscripts.overwrite_plan_shell_payload(
                        ms_id,
                        &title,
                        &note,
                        &canonical_payload,
                    )?;
                }
            }
        }
        Ok(())
    }

    /// 文档列表（按更新时间倒序），包含稿件壳状态，供稿件库统一列表使用。
    pub fn list(&self, kind: DocKind) -> Result<Vec<DocSummary>> {
        let conn = self.manuscripts.shared_conn();
        let mut stmt = conn.prepare(
            "SELECT d.manuscript_id, d.id, d.title, m.status, d.updated_at,
                    CASE WHEN d.kind='roadmap'
                         THEN (SELECT COUNT(*) FROM wp_road_tasks t WHERE t.doc_id=d.id)
                         ELSE (SELECT COUNT(*) FROM wp_week_tasks t WHERE t.doc_id=d.id) END,
                    CASE WHEN d.kind='roadmap'
                         THEN (SELECT COUNT(*) FROM wp_road_nodes n JOIN wp_road_tasks t ON n.task_id=t.id WHERE t.doc_id=d.id)
                         ELSE (SELECT COUNT(DISTINCT e.week_start) FROM wp_week_entries e JOIN wp_week_tasks t ON e.task_id=t.id
                               WHERE t.doc_id=d.id AND (TRIM(e.plan)<>'' OR TRIM(e.exec)<>'' OR e.status<>'')) END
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
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .map(
                |(manuscript_id, id, title, status, updated_at, tasks, nodes)| DocSummary {
                    manuscript_id,
                    id,
                    kind,
                    title,
                    status: parse_status(&status),
                    updated_at,
                    tasks: tasks.max(0) as usize,
                    nodes: nodes.max(0) as usize,
                },
            )
            .collect())
    }

    pub fn create_roadmap(&mut self, title: &str) -> Result<RoadmapDoc> {
        let title = normalize_title(title, "未命名路线图");
        let mut doc = RoadmapDoc::blank(&title);
        let payload = encode_roadmap(&doc)?;
        let now = crate::time_util::Local::now().to_rfc3339();
        let note = doc.note.clone();
        let ms_id = self.manuscripts.create_plan_shell_with(
            "roadmap",
            &title,
            &note,
            &payload,
            |conn, ms_id| {
                doc.manuscript_id = ms_id;
                write_roadmap_on(conn, &mut doc, false, &now)
            },
        )?;
        doc.manuscript_id = ms_id;
        Ok(doc)
    }

    pub fn create_weekly(&mut self, title: &str) -> Result<WeeklyDoc> {
        let title = normalize_title(title, "未命名周工作台账");
        let mut doc = WeeklyDoc::blank(&title);
        let payload = encode_weekly(&doc)?;
        let now = crate::time_util::Local::now().to_rfc3339();
        let note = doc.note.clone();
        let ms_id = self.manuscripts.create_plan_shell_with(
            "weekly",
            &title,
            &note,
            &payload,
            |conn, ms_id| {
                doc.manuscript_id = ms_id;
                write_weekly_on(conn, &mut doc, false, &now)
            },
        )?;
        doc.manuscript_id = ms_id;
        Ok(doc)
    }

    /// 从 Excel 导入新建一份路线图：建壳（第 1 版）并写结构化数据。
    pub fn import_roadmap(&mut self, mut doc: RoadmapDoc) -> Result<RoadmapDoc> {
        let title = normalize_title(&doc.title, "导入的路线图");
        doc.title = title.clone();
        if doc.id.is_empty() || self.doc_exists(&doc.id)? {
            doc.id = uuid::Uuid::new_v4().to_string();
        }
        prepare_roadmap_for_write(self.manuscripts.shared_conn(), &mut doc)?;
        let payload = encode_roadmap(&doc)?;
        doc.revision = 1;
        let now = crate::time_util::Local::now().to_rfc3339();
        let note = doc.note.clone();
        let ms_id = self.manuscripts.create_plan_shell_with(
            "roadmap",
            &title,
            &note,
            &payload,
            |conn, ms_id| {
                doc.manuscript_id = ms_id;
                write_roadmap_on(conn, &mut doc, false, &now)
            },
        )?;
        doc.manuscript_id = ms_id;
        Ok(doc)
    }

    pub fn import_weekly(&mut self, mut doc: WeeklyDoc) -> Result<WeeklyDoc> {
        let title = normalize_title(&doc.title, "导入的周工作台账");
        doc.title = title.clone();
        if doc.id.is_empty() || self.doc_exists(&doc.id)? {
            doc.id = uuid::Uuid::new_v4().to_string();
        }
        prepare_weekly_for_write(self.manuscripts.shared_conn(), &mut doc)?;
        let payload = encode_weekly(&doc)?;
        doc.revision = 1;
        let now = crate::time_util::Local::now().to_rfc3339();
        let note = doc.note.clone();
        let ms_id = self.manuscripts.create_plan_shell_with(
            "weekly",
            &title,
            &note,
            &payload,
            |conn, ms_id| {
                doc.manuscript_id = ms_id;
                write_weekly_on(conn, &mut doc, false, &now)
            },
        )?;
        doc.manuscript_id = ms_id;
        Ok(doc)
    }

    /// 计划标题（稿件库标签、标签页标题用）。
    pub fn title_of(&self, manuscript_id: i64) -> Option<String> {
        self.manuscripts
            .shared_conn()
            .query_row(
                "SELECT title FROM wp_docs WHERE manuscript_id=?1",
                [manuscript_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// 把稿件库里的计划壳与 wp 表重新对齐（gwx 导入 / 合并后调用；不在每帧调用）。
    pub fn refresh_from_shells(&mut self) -> Result<()> {
        let warnings = self.sync_shells()?;
        self.sync_warnings.extend(warnings);
        Ok(())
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
            .manuscripts
            .shared_conn()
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
            .manuscripts
            .shared_conn()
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
        let (title, note, created_at, updated_at, revision) = self.manuscripts
            .shared_conn()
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
        let mut stmt = self.manuscripts.shared_conn().prepare(
            "SELECT id, name FROM wp_road_categories WHERE doc_id=?1 ORDER BY sort, rowid",
        )?;
        let categories = stmt
            .query_map([id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut task_stmt = self.manuscripts.shared_conn().prepare(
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
        let mut node_stmt = self.manuscripts.shared_conn().prepare(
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

    fn load_weekly_raw(&self, id: &str) -> Result<WeeklyDoc> {
        let (title, note, created_at, updated_at, revision) = self.manuscripts
            .shared_conn()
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
            .manuscripts
            .shared_conn()
            .prepare("SELECT id, name FROM wp_week_groups WHERE doc_id=?1 ORDER BY sort, rowid")?;
        doc.groups = stmt
            .query_map([id], |row| {
                Ok(WeekGroup {
                    id: row.get(0)?,
                    name: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = self.manuscripts.shared_conn().prepare(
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
        let mut stmt = self.manuscripts.shared_conn().prepare(
            "SELECT e.task_id, e.week_start, e.plan, e.exec, e.status FROM wp_week_entries e JOIN wp_week_tasks t ON e.task_id=t.id WHERE t.doc_id=?1 ORDER BY e.task_id, e.week_start",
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

    /// 保存路线图：`wp_*`、稿件壳与版本在同一个事务里提交（有变化时才提交版本）。
    pub fn save_roadmap_with_comment(
        &mut self,
        doc: &mut RoadmapDoc,
        comment: &str,
    ) -> Result<bool> {
        self.ensure_editable(doc.manuscript_id)?;
        if self.doc_kind_of(&doc.id)?.as_deref() != Some("roadmap") {
            bail!("路线图的结构化数据不存在，请重新打开后重试");
        }
        let title = normalize_title(&doc.title, "未命名路线图");
        doc.title = title.clone();
        let note = doc.note.clone();
        prepare_roadmap_for_write(self.manuscripts.shared_conn(), doc)?;
        let payload = encode_roadmap(doc)?;
        let now = crate::time_util::Local::now().to_rfc3339();
        let ms_id = doc.manuscript_id;
        let changed = self.manuscripts.save_plan_shell_with(
            ms_id,
            &title,
            &note,
            &payload,
            "编辑保存",
            comment,
            |conn| write_roadmap_on(conn, doc, true, &now),
        )?;
        Ok(changed)
    }

    #[allow(dead_code)]
    pub fn save_roadmap(&mut self, doc: &mut RoadmapDoc) -> Result<()> {
        self.save_roadmap_with_comment(doc, "")?;
        Ok(())
    }

    pub fn save_weekly_with_comment(&mut self, doc: &mut WeeklyDoc, comment: &str) -> Result<bool> {
        self.ensure_editable(doc.manuscript_id)?;
        if self.doc_kind_of(&doc.id)?.as_deref() != Some("weekly") {
            bail!("周工作台账的结构化数据不存在，请重新打开后重试");
        }
        let title = normalize_title(&doc.title, "未命名周工作台账");
        doc.title = title.clone();
        let note = doc.note.clone();
        prepare_weekly_for_write(self.manuscripts.shared_conn(), doc)?;
        let payload = encode_weekly(doc)?;
        let now = crate::time_util::Local::now().to_rfc3339();
        let ms_id = doc.manuscript_id;
        let changed = self.manuscripts.save_plan_shell_with(
            ms_id,
            &title,
            &note,
            &payload,
            "编辑保存",
            comment,
            |conn| write_weekly_on(conn, doc, true, &now),
        )?;
        Ok(changed)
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

    /// `wp_docs` 里是否已有这个 id（不区分种类，主键全局唯一）。
    fn doc_exists(&self, id: &str) -> Result<bool> {
        let count: i64 = self.manuscripts.shared_conn().query_row(
            "SELECT COUNT(*) FROM wp_docs WHERE id=?1",
            [id],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    fn doc_kind_of(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .manuscripts
            .shared_conn()
            .query_row("SELECT kind FROM wp_docs WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// 删除计划：先删结构化数据，再删稿件壳（版本与同步修订随外键级联）。
    pub fn delete(&mut self, kind: DocKind, id: &str) -> Result<()> {
        let row: Option<(String, i64)> = self
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT kind, manuscript_id FROM wp_docs WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((row_kind, ms_id)) = row else {
            bail!("工作计划不存在");
        };
        if row_kind != kind.as_str() {
            bail!("工作计划类型不匹配");
        }
        if ms_id > 0 && self.manuscripts.plan_status(ms_id)? == ManuscriptStatus::Archived {
            bail!("已归档的工作计划不可删除");
        }
        let tx = self.manuscripts.shared_conn_mut().transaction()?;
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

    /// 回退路线图到指定版本：把旧版本 JSON 原子写回 `wp_*` 与稿件壳，并追加一个新版本（不抹历史）。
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
        let existing_id: String = self
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT id FROM wp_docs WHERE manuscript_id=?1 AND kind='roadmap'",
                [manuscript_id],
                |row| row.get(0),
            )
            .optional()?
            .context("路线图的结构化数据不存在")?;
        doc.id = existing_id;
        doc.manuscript_id = manuscript_id;
        doc.revision = 1;
        let title = normalize_title(&doc.title, "未命名路线图");
        doc.title = title.clone();
        let note = doc.note.clone();
        prepare_roadmap_for_write(self.manuscripts.shared_conn(), &mut doc)?;
        let payload = encode_roadmap(&doc)?;
        let now = crate::time_util::Local::now().to_rfc3339();
        self.manuscripts.save_plan_shell_with(
            manuscript_id,
            &title,
            &note,
            &payload,
            &format!("回退到第 {version_number} 版"),
            "",
            |conn| write_roadmap_on(conn, &mut doc, true, &now),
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
        let existing_id: String = self
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT id FROM wp_docs WHERE manuscript_id=?1 AND kind='weekly'",
                [manuscript_id],
                |row| row.get(0),
            )
            .optional()?
            .context("周工作台账的结构化数据不存在")?;
        doc.id = existing_id;
        doc.manuscript_id = manuscript_id;
        doc.revision = 1;
        let title = normalize_title(&doc.title, "未命名周工作台账");
        doc.title = title.clone();
        let note = doc.note.clone();
        prepare_weekly_for_write(self.manuscripts.shared_conn(), &mut doc)?;
        let payload = encode_weekly(&doc)?;
        let now = crate::time_util::Local::now().to_rfc3339();
        self.manuscripts.save_plan_shell_with(
            manuscript_id,
            &title,
            &note,
            &payload,
            &format!("回退到第 {version_number} 版"),
            "",
            |conn| write_weekly_on(conn, &mut doc, true, &now),
        )?;
        Ok(doc)
    }
}

/// 打开一份计划得到的具体文档。
pub enum PlanDoc {
    Roadmap(RoadmapDoc),
    Weekly(WeeklyDoc),
}

/// 同步壳时两种计划文档的公共外壳，便于共用解码 / 规范化逻辑。
enum PlanPayloadDoc {
    Roadmap(RoadmapDoc),
    Weekly(WeeklyDoc),
}

impl PlanPayloadDoc {
    fn id(&self) -> &str {
        match self {
            Self::Roadmap(doc) => &doc.id,
            Self::Weekly(doc) => &doc.id,
        }
    }
    fn set_id(&mut self, id: String) {
        match self {
            Self::Roadmap(doc) => doc.id = id,
            Self::Weekly(doc) => doc.id = id,
        }
    }
    fn set_manuscript_id(&mut self, id: i64) {
        match self {
            Self::Roadmap(doc) => doc.manuscript_id = id,
            Self::Weekly(doc) => doc.manuscript_id = id,
        }
    }
    fn encode(&self) -> Result<String> {
        match self {
            Self::Roadmap(doc) => encode_roadmap(doc),
            Self::Weekly(doc) => encode_weekly(doc),
        }
    }
    fn title_note(&self) -> (String, String) {
        match self {
            Self::Roadmap(doc) => (doc.title.clone(), doc.note.clone()),
            Self::Weekly(doc) => (doc.title.clone(), doc.note.clone()),
        }
    }
}

fn query_used(conn: &Connection, sql: &str, id: &str, doc_id: &str) -> Result<bool> {
    let used: i64 = conn.query_row(sql, params![id, doc_id], |row| row.get(0))?;
    Ok(used != 0)
}

/// 在写入前补齐/重排路线图的子项 id：空 id、文档内重复 id、或与其它文档主键冲突的 id
/// 一律换成新 uuid，并把任务的类别引用一起改到新 id。新文档（如 gwx 复制）因此不会
/// 抢占原计划的 `wp_*` 行。
fn prepare_roadmap_for_write(conn: &Connection, doc: &mut RoadmapDoc) -> Result<()> {
    const CAT_SQL: &str =
        "SELECT EXISTS(SELECT 1 FROM wp_road_categories WHERE id=?1 AND doc_id<>?2)";
    const TASK_SQL: &str = "SELECT EXISTS(SELECT 1 FROM wp_road_tasks WHERE id=?1 AND doc_id<>?2)";
    const NODE_SQL: &str = "SELECT EXISTS(SELECT 1 FROM wp_road_nodes n WHERE n.id=?1 AND n.task_id NOT IN (SELECT id FROM wp_road_tasks WHERE doc_id=?2))";
    let doc_id = doc.id.clone();
    let mut cat_seen = std::collections::HashSet::new();
    for cat in &mut doc.categories {
        let old = cat.id.clone();
        let used = !old.is_empty() && query_used(conn, CAT_SQL, &old, &doc_id)?;
        if old.is_empty() || cat_seen.contains(&old) || used {
            let mut new_id = uuid::Uuid::new_v4().to_string();
            while cat_seen.contains(&new_id) || query_used(conn, CAT_SQL, &new_id, &doc_id)? {
                new_id = uuid::Uuid::new_v4().to_string();
            }
            cat.id = new_id;
        }
        cat_seen.insert(cat.id.clone());
    }
    let mut task_seen = std::collections::HashSet::new();
    let mut node_seen = std::collections::HashSet::new();
    for cat in &mut doc.categories {
        for task in &mut cat.tasks {
            let old = task.id.clone();
            let used = !old.is_empty() && query_used(conn, TASK_SQL, &old, &doc_id)?;
            if old.is_empty() || task_seen.contains(&old) || used {
                let mut new_id = uuid::Uuid::new_v4().to_string();
                while task_seen.contains(&new_id) || query_used(conn, TASK_SQL, &new_id, &doc_id)? {
                    new_id = uuid::Uuid::new_v4().to_string();
                }
                task.id = new_id;
            }
            task_seen.insert(task.id.clone());
            for node in &mut task.nodes {
                let old = node.id.clone();
                let used = !old.is_empty() && query_used(conn, NODE_SQL, &old, &doc_id)?;
                if old.is_empty() || node_seen.contains(&old) || used {
                    let mut new_id = uuid::Uuid::new_v4().to_string();
                    while node_seen.contains(&new_id)
                        || query_used(conn, NODE_SQL, &new_id, &doc_id)?
                    {
                        new_id = uuid::Uuid::new_v4().to_string();
                    }
                    node.id = new_id;
                }
                node_seen.insert(node.id.clone());
            }
        }
    }
    Ok(())
}

/// 写入前补齐/重排周台账的组、任务 id（含与其它文档的主键冲突），再把周条目的
/// `task_id` 改到新 id 并规范化（去空、去孤立、排序、去重）。
fn prepare_weekly_for_write(conn: &Connection, doc: &mut WeeklyDoc) -> Result<()> {
    const GROUP_SQL: &str =
        "SELECT EXISTS(SELECT 1 FROM wp_week_groups WHERE id=?1 AND doc_id<>?2)";
    const TASK_SQL: &str = "SELECT EXISTS(SELECT 1 FROM wp_week_tasks WHERE id=?1 AND doc_id<>?2)";
    let doc_id = doc.id.clone();
    let mut group_seen = std::collections::HashSet::new();
    let mut group_remap = std::collections::HashMap::new();
    for group in &mut doc.groups {
        let old = group.id.clone();
        let used = !old.is_empty() && query_used(conn, GROUP_SQL, &old, &doc_id)?;
        if old.is_empty() || group_seen.contains(&old) || used {
            let mut new_id = uuid::Uuid::new_v4().to_string();
            while group_seen.contains(&new_id) || query_used(conn, GROUP_SQL, &new_id, &doc_id)? {
                new_id = uuid::Uuid::new_v4().to_string();
            }
            if !group_seen.contains(&old) && !group_remap.contains_key(&old) {
                group_remap.insert(old, new_id.clone());
            }
            group.id = new_id;
        }
        group_seen.insert(group.id.clone());
    }
    let mut task_seen = std::collections::HashSet::new();
    let mut task_remap = std::collections::HashMap::new();
    for task in &mut doc.tasks {
        if let Some(new_group) = group_remap.get(&task.group_id) {
            task.group_id = new_group.clone();
        }
        let old = task.id.clone();
        let used = !old.is_empty() && query_used(conn, TASK_SQL, &old, &doc_id)?;
        if old.is_empty() || task_seen.contains(&old) || used {
            let mut new_id = uuid::Uuid::new_v4().to_string();
            while task_seen.contains(&new_id) || query_used(conn, TASK_SQL, &new_id, &doc_id)? {
                new_id = uuid::Uuid::new_v4().to_string();
            }
            if !task_seen.contains(&old) && !task_remap.contains_key(&old) {
                task_remap.insert(old, new_id.clone());
            }
            task.id = new_id;
        }
        task_seen.insert(task.id.clone());
    }
    for entry in &mut doc.entries {
        if let Some(new_id) = task_remap.get(&entry.task_id) {
            entry.task_id = new_id.clone();
        }
    }
    doc.normalize_entries();
    Ok(())
}

fn write_roadmap_on(
    conn: &Connection,
    doc: &mut RoadmapDoc,
    existing: bool,
    now: &str,
) -> Result<()> {
    let title = normalize_title(&doc.title, "未命名路线图");
    doc.title = title.clone();
    if existing {
        let changed = conn.execute(
            "UPDATE wp_docs SET title=?2, note=?3, updated_at=?4, revision=revision+1 WHERE id=?1",
            params![doc.id, title, doc.note, now],
        )?;
        if changed == 0 {
            bail!("路线图 {} 不存在", doc.id);
        }
    } else {
        conn.execute(
            "INSERT INTO wp_docs(id, manuscript_id, kind, title, note, created_at, updated_at, revision)
             VALUES(?1,?2,'roadmap',?3,?4,?5,?6,?7)",
            params![
                doc.id,
                doc.manuscript_id,
                title,
                doc.note,
                if doc.created_at.is_empty() {
                    now.to_string()
                } else {
                    doc.created_at.clone()
                },
                now,
                doc.revision.max(1)
            ],
        )
        .with_context(|| format!("路线图 {} 写入失败（标识冲突）", doc.id))?;
    }
    conn.execute(
        "DELETE FROM wp_road_nodes WHERE task_id IN (SELECT id FROM wp_road_tasks WHERE doc_id=?1)",
        [&doc.id],
    )?;
    conn.execute("DELETE FROM wp_road_tasks WHERE doc_id=?1", [&doc.id])?;
    conn.execute("DELETE FROM wp_road_categories WHERE doc_id=?1", [&doc.id])?;
    for (ci, category) in doc.categories.iter().enumerate() {
        conn.execute(
            "INSERT INTO wp_road_categories(id, doc_id, name, sort) VALUES(?1,?2,?3,?4)",
            params![category.id, doc.id, category.name, ci as i64],
        )?;
        for (ti, task) in category.tasks.iter().enumerate() {
            conn.execute(
                "INSERT INTO wp_road_tasks(id, doc_id, category_id, code, subcategory, name, sort) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![task.id, doc.id, category.id, task.code, task.subcategory, task.name, ti as i64],
            )?;
            for (ni, node) in task.nodes.iter().enumerate() {
                let responsible = serde_json::to_string(&node.responsible)?;
                let items = serde_json::to_string(&node.acceptance_items)?;
                conn.execute(
                    "INSERT INTO wp_road_nodes(id, task_id, name, due_ym, deliverable, acceptance, responsible, status, sort, acceptance_items) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![node.id, task.id, node.name, node.due_ym, node.deliverable, node.acceptance, responsible, node.status.as_str(), ni as i64, items],
                )?;
            }
        }
    }
    doc.updated_at = now.to_string();
    doc.revision = if existing {
        doc.revision + 1
    } else {
        doc.revision.max(1)
    };
    Ok(())
}

fn write_weekly_on(
    conn: &Connection,
    doc: &mut WeeklyDoc,
    existing: bool,
    now: &str,
) -> Result<()> {
    let title = normalize_title(&doc.title, "未命名周工作台账");
    doc.title = title.clone();
    doc.normalize_entries();
    if existing {
        let changed = conn.execute(
            "UPDATE wp_docs SET title=?2, note=?3, updated_at=?4, revision=revision+1 WHERE id=?1",
            params![doc.id, title, doc.note, now],
        )?;
        if changed == 0 {
            bail!("周工作台账 {} 不存在", doc.id);
        }
    } else {
        conn.execute(
            "INSERT INTO wp_docs(id, manuscript_id, kind, title, note, created_at, updated_at, revision)
             VALUES(?1,?2,'weekly',?3,?4,?5,?6,?7)",
            params![
                doc.id,
                doc.manuscript_id,
                title,
                doc.note,
                if doc.created_at.is_empty() {
                    now.to_string()
                } else {
                    doc.created_at.clone()
                },
                now,
                doc.revision.max(1)
            ],
        )
        .with_context(|| format!("周工作台账 {} 写入失败（标识冲突）", doc.id))?;
    }
    conn.execute(
        "DELETE FROM wp_week_entries WHERE task_id IN (SELECT id FROM wp_week_tasks WHERE doc_id=?1)",
        [&doc.id],
    )?;
    conn.execute("DELETE FROM wp_week_tasks WHERE doc_id=?1", [&doc.id])?;
    conn.execute("DELETE FROM wp_week_groups WHERE doc_id=?1", [&doc.id])?;
    for (gi, group) in doc.groups.iter().enumerate() {
        conn.execute(
            "INSERT INTO wp_week_groups(id, doc_id, name, sort) VALUES(?1,?2,?3,?4)",
            params![group.id, doc.id, group.name, gi as i64],
        )?;
    }
    for (ti, task) in doc.tasks.iter().enumerate() {
        let owners = serde_json::to_string(&task.owners)?;
        conn.execute(
            "INSERT INTO wp_week_tasks(id, doc_id, group_id, code, name, source, owners, archived, sort) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![task.id, doc.id, task.group_id, task.code, task.name, task.source, owners, i64::from(task.archived), ti as i64],
        )?;
    }
    for entry in &doc.entries {
        conn.execute(
            "INSERT INTO wp_week_entries(task_id, week_start, plan, exec, status) VALUES(?1,?2,?3,?4,?5)",
            params![entry.task_id, entry.week_start, entry.plan, entry.exec, entry.status.as_str()],
        )?;
    }
    doc.updated_at = now.to_string();
    doc.revision = if existing {
        doc.revision + 1
    } else {
        doc.revision.max(1)
    };
    Ok(())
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

    #[test]
    fn gwx_copy_remaps_colliding_plan_and_child_ids() {
        let (mut source, _p1) = store();
        let mut doc = source.create_roadmap("原始路线图").unwrap();
        let mut body = sample_roadmap();
        body.title = "原始路线图".into();
        body.id = doc.id.clone();
        body.manuscript_id = doc.manuscript_id;
        body.revision = doc.revision;
        doc = body;
        source.save_roadmap_with_comment(&mut doc, "填报").unwrap();
        let ms_id = doc.manuscript_id;
        let pkg =
            std::env::temp_dir().join(format!("gongwen-wp-copy-{}.gwx", uuid::Uuid::new_v4()));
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

        let target_path =
            std::env::temp_dir().join(format!("gongwen-wp-copy-{}.db", uuid::Uuid::new_v4()));
        let mut target = crate::manuscript::ManuscriptStore::open(&target_path).unwrap();
        let manifest = crate::manuscript_io::read_manifest(&pkg, PASSWORD).unwrap();
        let previews = crate::manuscript_io::sync::inspect(&mut target, &manifest).unwrap();
        let hash = crate::manuscript::sync::bytes_hash(&serde_json::to_vec(&manifest).unwrap());
        crate::manuscript_io::sync::import_with_actions(
            &mut target,
            &pkg,
            PASSWORD,
            &hash,
            &[crate::manuscript_io::sync::ImportAction::New],
            &previews,
        )
        .unwrap();
        let previews = crate::manuscript_io::sync::inspect(&mut target, &manifest).unwrap();
        crate::manuscript_io::sync::import_with_actions(
            &mut target,
            &pkg,
            PASSWORD,
            &hash,
            &[crate::manuscript_io::sync::ImportAction::Copy],
            &previews,
        )
        .unwrap();
        drop(target);

        let restored = Store::open(&target_path).unwrap();
        let summaries = restored.list(DocKind::Roadmap).unwrap();
        assert_eq!(summaries.len(), 2, "原稿与副本都应保留");
        let mut doc_ids = std::collections::HashSet::new();
        let mut category_ids = std::collections::HashSet::new();
        let mut task_ids = std::collections::HashSet::new();
        let mut node_ids = std::collections::HashSet::new();
        for summary in &summaries {
            let crate::work_plan::PlanDoc::Roadmap(loaded) =
                restored.open_plan(summary.manuscript_id).unwrap()
            else {
                panic!();
            };
            assert_eq!(loaded.categories.len(), 2);
            assert_eq!(loaded.categories[0].tasks[0].nodes.len(), 2);
            assert!(doc_ids.insert(loaded.id.clone()));
            for category in &loaded.categories {
                assert!(category_ids.insert(category.id.clone()));
                for task in &category.tasks {
                    assert!(task_ids.insert(task.id.clone()));
                    for node in &task.nodes {
                        assert!(node_ids.insert(node.id.clone()));
                    }
                }
            }
        }
        assert_eq!(doc_ids.len(), 2);
        let _ = std::fs::remove_file(pkg);
    }

    #[test]
    fn sync_normalizes_weekly_payload_without_rewrite_loop() {
        let (mut store, path) = store();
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
            owners: vec!["张三".into()],
            archived: false,
        });
        doc.entry_mut("t1", "2026-11-09").plan = "A".into();
        store.save_weekly(&mut doc).unwrap();
        let versions_before = store.versions(ms_id).unwrap().len();

        // 直接写入未规范化的壳载荷（乱序、重复、孤立任务、空条目），模拟旧数据或外部导入。
        let mut raw = doc.clone();
        raw.entries = vec![
            WeekEntry {
                task_id: "t1".into(),
                week_start: "2026-11-16".into(),
                plan: "B".into(),
                ..WeekEntry::default()
            },
            WeekEntry {
                task_id: "t1".into(),
                week_start: "2026-11-09".into(),
                plan: "A".into(),
                ..WeekEntry::default()
            },
            WeekEntry {
                task_id: "t1".into(),
                week_start: "2026-11-09".into(),
                plan: "A".into(),
                ..WeekEntry::default()
            },
            WeekEntry {
                task_id: "ghost".into(),
                week_start: "2026-11-09".into(),
                plan: "孤立".into(),
                ..WeekEntry::default()
            },
            WeekEntry::default(),
        ];
        let raw_json = serde_json::to_string(&raw).unwrap();
        store
            .manuscripts
            .shared_conn()
            .execute(
                "UPDATE manuscripts SET content_markdown=?1 WHERE id=?2",
                params![raw_json, ms_id],
            )
            .unwrap();
        drop(store);

        let mut upgraded = Store::open(&path).unwrap();
        assert!(upgraded.take_sync_warnings().is_empty());
        assert_eq!(upgraded.versions(ms_id).unwrap().len(), versions_before);
        let payload: String = upgraded
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT content_markdown FROM manuscripts WHERE id=?1",
                [ms_id],
                |row| row.get(0),
            )
            .unwrap();
        let canonical = decode_weekly(&payload).unwrap();
        assert_eq!(canonical.entries.len(), 2);
        assert_eq!(canonical.entries[0].week_start, "2026-11-09");
        assert_eq!(canonical.entries[1].week_start, "2026-11-16");
        let updated_at: String = upgraded
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT updated_at FROM manuscripts WHERE id=?1",
                [ms_id],
                |row| row.get(0),
            )
            .unwrap();
        drop(upgraded);

        // 再次打开不应继续改写壳或新增版本。
        let mut reopened = Store::open(&path).unwrap();
        assert!(reopened.take_sync_warnings().is_empty());
        assert_eq!(reopened.versions(ms_id).unwrap().len(), versions_before);
        let updated_again: String = reopened
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT updated_at FROM manuscripts WHERE id=?1",
                [ms_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(updated_again, updated_at);
    }

    #[test]
    fn sync_isolates_bad_shell_and_clear_wipes_wp_tables() {
        let (mut store, path) = store();
        let good = store.create_roadmap("好计划").unwrap();
        let bad = store.create_roadmap("坏计划").unwrap();
        let good_ms = good.manuscript_id;
        let bad_ms = bad.manuscript_id;
        store
            .manuscripts
            .shared_conn()
            .execute(
                "UPDATE manuscripts SET content_markdown='{not json' WHERE id=?1",
                [bad_ms],
            )
            .unwrap();
        drop(store);

        let mut reopened = Store::open(&path).unwrap();
        let warnings = reopened.take_sync_warnings();
        assert_eq!(warnings.len(), 1, "坏壳只提示、不拖垮整个库：{warnings:?}");
        assert!(warnings[0].contains("坏计划"));
        assert_eq!(reopened.list(DocKind::Roadmap).unwrap().len(), 2);
        assert!(reopened.open_plan(good_ms).is_ok());
        assert!(
            reopened
                .manuscripts
                .list(&Default::default())
                .unwrap()
                .is_empty(),
            "计划壳不能出现在普通公文列表"
        );
        assert!(
            reopened
                .manuscripts
                .search_content("好计划", 10)
                .unwrap()
                .is_empty(),
            "计划壳不能进正文检索"
        );

        reopened.manuscripts.clear_all_content().unwrap();
        assert!(reopened.list(DocKind::Roadmap).unwrap().is_empty());
        let count: i64 = reopened
            .manuscripts
            .shared_conn()
            .query_row("SELECT COUNT(*) FROM wp_docs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "清空内容必须同时清掉 wp_* 结构化数据");
        assert!(reopened.open_plan(good_ms).is_err());
    }

    #[test]
    fn atomic_save_rolls_back_wp_writes_on_failure() {
        let (mut store, _path) = store();
        let doc = store.create_roadmap("原子保存").unwrap();
        let ms_id = doc.manuscript_id;
        let doc_id = doc.id.clone();
        let versions_before = store.versions(ms_id).unwrap().len();
        let result = store.manuscripts.save_plan_shell_with(
            ms_id,
            "原子保存",
            "",
            "{}",
            "编辑保存",
            "",
            |conn| {
                conn.execute(
                    "INSERT INTO wp_road_categories(id, doc_id, name, sort) VALUES('x', ?1, 'x', 0)",
                    [&doc_id],
                )?;
                anyhow::bail!("模拟写壳失败");
            },
        );
        assert!(result.is_err());
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_before);
        let crate::work_plan::PlanDoc::Roadmap(loaded) = store.open_plan(ms_id).unwrap() else {
            panic!();
        };
        assert!(
            loaded.categories.is_empty(),
            "事务回滚后不能留下半份结构化数据"
        );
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
