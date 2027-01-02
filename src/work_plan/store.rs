//! 工作计划库：路线图与周工作台账的结构化表，以及它们在稿件库里的壳记录。
//!
//! 计划在 `manuscripts` 里有一条稿件壳（`document_type` 为 `roadmap` / `weekly`），
//! 与公文共用身份、状态、版本链与同步修订链；结构化数据仍在本模块的 `wp_*` 表。
//! 壳的 `content_markdown` 存整份计划的规范化 JSON，是版本与同步的载荷；本地保存时
//! 先写 `wp_*` 再更新壳并提交版本（先检查归档与冲突），壳有外部更新（gwx 导入、
//! 回退）时再反向还原成 `wp_*`。版本对比不做，只保留版本列表与回退。

use super::merge::{ImportWriteMode, merge_roadmap_incoming, merge_weekly_incoming};
use super::model::*;
use crate::manuscript::{ManuscriptStore, VersionRow};
use crate::models::ManuscriptStatus;
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

const MODULE: &str = "work_plan";
const SCHEMA_VERSION: i64 = 4;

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
  due_date TEXT NOT NULL DEFAULT '',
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
    pub tasks: usize,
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
                // v4：节点日期统一存 YYYY-MM-DD；旧列 due_ym 改名，存量 YYYY-M / YYYY-MM 补月末。
                if crate::platform::db::column_exists(conn, "wp_road_nodes", "due_ym")?
                    && !crate::platform::db::column_exists(conn, "wp_road_nodes", "due_date")?
                {
                    conn.execute_batch(
                        "ALTER TABLE wp_road_nodes RENAME COLUMN due_ym TO due_date",
                    )?;
                }
                if crate::platform::db::column_exists(conn, "wp_road_nodes", "due_date")? {
                    conn.execute_batch(
                        "UPDATE wp_road_nodes \
                         SET due_date = date(printf('%04d-%02d-01', \
                             CAST(substr(due_date, 1, 4) AS INTEGER), \
                             CAST(substr(due_date, 6) AS INTEGER)), '+1 month', '-1 day') \
                         WHERE length(due_date) IN (6, 7) \
                           AND substr(due_date, 5, 1) = '-' \
                           AND substr(due_date, 1, 4) GLOB '[0-9][0-9][0-9][0-9]' \
                           AND length(substr(due_date, 6)) BETWEEN 1 AND 2 \
                           AND substr(due_date, 6) NOT GLOB '*[^0-9]*' \
                           AND CAST(substr(due_date, 6) AS INTEGER) BETWEEN 1 AND 12",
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
                        // 结构化表 JSON 列损坏时直接报错跳过该壳，绝不拿壳覆盖抹掉现场。
                        let stored = Some(encode_roadmap(&self.load_roadmap_raw(&doc_id)?)?);
                        (PlanPayloadDoc::Roadmap(doc), stored)
                    }
                    DocKind::Weekly => {
                        let mut doc = decode_weekly(payload)?;
                        doc.id = doc_id.clone();
                        doc.manuscript_id = ms_id;
                        prepare_weekly_for_write(self.manuscripts.shared_conn(), &mut doc)?;
                        let stored = Some(encode_weekly(&self.load_weekly_raw(&doc_id)?)?);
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
                    PlanPayloadDoc::Roadmap(doc) => write_roadmap_on(&tx, doc, true, &now, None)?,
                    PlanPayloadDoc::Weekly(doc) => write_weekly_on(&tx, doc, true, &now, None)?,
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
                    PlanPayloadDoc::Roadmap(doc) => write_roadmap_on(&tx, doc, false, &now, None)?,
                    PlanPayloadDoc::Weekly(doc) => write_weekly_on(&tx, doc, false, &now, None)?,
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
                         ELSE (SELECT COUNT(*) FROM wp_week_tasks t WHERE t.doc_id=d.id AND t.archived=0) END,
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
                write_roadmap_on(conn, &mut doc, false, &now, None)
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
                write_weekly_on(conn, &mut doc, false, &now, None)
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
                write_roadmap_on(conn, &mut doc, false, &now, None)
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
                write_weekly_on(conn, &mut doc, false, &now, None)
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
            "SELECT id, name, due_date, deliverable, acceptance, responsible, status, acceptance_items FROM wp_road_nodes WHERE task_id=?1 ORDER BY sort, rowid",
        )?;
        let mut load_tasks_nodes = |tasks: &mut [RoadTask]| -> Result<()> {
            for task in tasks.iter_mut() {
                let nodes = node_stmt
                    .query_map([&task.id], |row| {
                        let node_id: String = row.get(0)?;
                        let responsible_raw: String = row.get(5)?;
                        let items_raw: String = row.get(7)?;
                        // 损坏 JSON 不能静默读成空 Vec：否则下次整份 DELETE+INSERT 会永久抹掉数据。
                        let acceptance_items = serde_json::from_str(&items_raw).map_err(|err| {
                            rusqlite::Error::FromSqlConversionFailure(
                                7,
                                rusqlite::types::Type::Text,
                                format!(
                                    "wp_road_nodes.acceptance_items JSON 损坏（节点 {node_id}）：{err}"
                                )
                                .into(),
                            )
                        })?;
                        let responsible = serde_json::from_str(&responsible_raw).map_err(|err| {
                            rusqlite::Error::FromSqlConversionFailure(
                                5,
                                rusqlite::types::Type::Text,
                                format!(
                                    "wp_road_nodes.responsible JSON 损坏（节点 {node_id}）：{err}"
                                )
                                .into(),
                            )
                        })?;
                        let due_raw: String = row.get(2)?;
                        Ok(RoadNode {
                            id: node_id,
                            name: row.get(1)?,
                            due_date: super::week::normalize_due_date(&due_raw),
                            deliverable: row.get(3)?,
                            acceptance: row.get(4)?,
                            acceptance_items,
                            responsible,
                            status: NodeStatus::parse(&row.get::<_, String>(6)?),
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .with_context(|| format!("加载路线图节点失败（任务 {}）", task.id))?;
                task.nodes = nodes;
            }
            Ok(())
        };
        for (cid, name) in &categories {
            let mut tasks = by_category.remove(cid).unwrap_or_default();
            load_tasks_nodes(&mut tasks)?;
            doc.categories.push(RoadCategory {
                id: cid.clone(),
                name: name.clone(),
                tasks,
            });
        }
        // 类别已被删除/改名的孤儿任务不能随加载丢弃：归入末尾「未分组」类别，下次保存写回合法类别。
        let mut orphan_tasks = Vec::new();
        for (_cid, mut tasks) in by_category {
            if !tasks.is_empty() {
                orphan_tasks.append(&mut tasks);
            }
        }
        if !orphan_tasks.is_empty() {
            load_tasks_nodes(&mut orphan_tasks)?;
            let orphan_id = {
                let defined_ids: std::collections::HashSet<&str> = doc
                    .categories
                    .iter()
                    .map(|category| category.id.as_str())
                    .collect();
                let mut candidate = format!("{}-orphan", doc.id);
                let mut suffix = 1usize;
                while defined_ids.contains(candidate.as_str()) {
                    candidate = format!("{}-orphan-{suffix}", doc.id);
                    suffix += 1;
                }
                candidate
            };
            doc.categories.push(RoadCategory {
                id: orphan_id,
                name: "未分组".into(),
                tasks: orphan_tasks,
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
                let task_id: String = row.get(0)?;
                let owners_raw: String = row.get(5)?;
                let owners = serde_json::from_str(&owners_raw).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(
                        5,
                        rusqlite::types::Type::Text,
                        format!("wp_week_tasks.owners JSON 损坏（任务 {task_id}）：{err}").into(),
                    )
                })?;
                Ok(WeekTask {
                    id: task_id,
                    group_id: row.get(1)?,
                    code: row.get(2)?,
                    name: row.get(3)?,
                    source: row.get(4)?,
                    owners,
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
        let expected_revision = doc.revision;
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
            |conn| write_roadmap_on(conn, doc, true, &now, Some(expected_revision)),
        )?;
        if changed {
            let (revision, updated_at) = self.doc_revision_and_time(&doc.id)?;
            doc.revision = revision;
            doc.updated_at = updated_at;
        }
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
        let expected_revision = doc.revision;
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
            |conn| write_weekly_on(conn, doc, true, &now, Some(expected_revision)),
        )?;
        if changed {
            let (revision, updated_at) = self.doc_revision_and_time(&doc.id)?;
            doc.revision = revision;
            doc.updated_at = updated_at;
        }
        Ok(changed)
    }

    fn doc_revision_and_time(&self, id: &str) -> Result<(i64, String)> {
        let (db_revision, db_updated_at): (i64, String) =
            self.manuscripts.shared_conn().query_row(
                "SELECT revision, updated_at FROM wp_docs WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
        Ok((db_revision, db_updated_at))
    }

    #[allow(dead_code)]
    pub fn save_weekly(&mut self, doc: &mut WeeklyDoc) -> Result<()> {
        self.save_weekly_with_comment(doc, "")?;
        Ok(())
    }

    pub fn apply_roadmap_import(
        &mut self,
        target_ms_id: i64,
        incoming: RoadmapDoc,
        mode: ImportWriteMode,
    ) -> Result<RoadmapDoc> {
        self.ensure_editable(target_ms_id)?;
        if self.manuscripts.document_type_of(target_ms_id)? != "roadmap" {
            bail!("目标工作计划不是路线图，不能用路线图导入更新");
        }
        let PlanDoc::Roadmap(existing) = self.open_plan(target_ms_id)? else {
            bail!("目标工作计划不是路线图，不能用路线图导入更新");
        };
        match mode {
            ImportWriteMode::Merge => {
                let (mut merged, _) = merge_roadmap_incoming(&existing, &incoming);
                self.save_roadmap_with_comment(&mut merged, "导入合并更新")?;
                Ok(merged)
            }
            ImportWriteMode::ReplaceAll => {
                let mut next = incoming;
                next.id = existing.id.clone();
                next.manuscript_id = target_ms_id;
                next.created_at = existing.created_at.clone();
                next.revision = existing.revision;
                if next.title.trim().is_empty() {
                    next.title = existing.title.clone();
                }
                self.save_roadmap_with_comment(&mut next, "导入整表替换")?;
                Ok(next)
            }
        }
    }

    pub fn apply_weekly_import(
        &mut self,
        target_ms_id: i64,
        incoming: WeeklyDoc,
        mode: ImportWriteMode,
    ) -> Result<WeeklyDoc> {
        self.ensure_editable(target_ms_id)?;
        if self.manuscripts.document_type_of(target_ms_id)? != "weekly" {
            bail!("目标工作计划不是周工作计划，不能用周工作计划导入更新");
        }
        let PlanDoc::Weekly(existing) = self.open_plan(target_ms_id)? else {
            bail!("目标工作计划不是周工作计划，不能用周工作计划导入更新");
        };
        match mode {
            ImportWriteMode::Merge => {
                let (mut merged, _) = merge_weekly_incoming(&existing, &incoming);
                self.save_weekly_with_comment(&mut merged, "导入合并更新")?;
                Ok(merged)
            }
            ImportWriteMode::ReplaceAll => {
                let mut next = incoming;
                next.id = existing.id.clone();
                next.manuscript_id = target_ms_id;
                next.created_at = existing.created_at.clone();
                next.revision = existing.revision;
                if next.title.trim().is_empty() {
                    next.title = existing.title.clone();
                }
                self.save_weekly_with_comment(&mut next, "导入整表替换")?;
                Ok(next)
            }
        }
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

    /// 删除计划：在同一事务里删结构化数据与稿件壳（版本与同步修订随外键级联），任一步失败整体回滚。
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
        self.manuscripts.delete_plan_with(ms_id, |conn| {
            match kind {
                DocKind::Roadmap => {
                    conn.execute(
                        "DELETE FROM wp_road_nodes WHERE task_id IN (SELECT id FROM wp_road_tasks WHERE doc_id=?1)",
                        [id],
                    )?;
                    conn.execute("DELETE FROM wp_road_tasks WHERE doc_id=?1", [id])?;
                    conn.execute("DELETE FROM wp_road_categories WHERE doc_id=?1", [id])?;
                }
                DocKind::Weekly => {
                    conn.execute(
                        "DELETE FROM wp_week_entries WHERE task_id IN (SELECT id FROM wp_week_tasks WHERE doc_id=?1)",
                        [id],
                    )?;
                    conn.execute("DELETE FROM wp_week_tasks WHERE doc_id=?1", [id])?;
                    conn.execute("DELETE FROM wp_week_groups WHERE doc_id=?1", [id])?;
                }
            }
            conn.execute(
                "DELETE FROM wp_docs WHERE id=?1 AND kind=?2",
                params![id, kind.as_str()],
            )?;
            Ok(())
        })
    }

    /// 归档计划（稿件壳状态改为已归档，归档后不可编辑 / 提交版本 / 删除）。
    pub fn archive(&mut self, manuscript_id: i64) -> Result<()> {
        self.manuscripts
            .set_status(manuscript_id, ManuscriptStatus::Archived)
    }

    pub fn unarchive(&mut self, manuscript_id: i64) -> Result<()> {
        if manuscript_id <= 0 {
            bail!("工作计划不存在，无法取消归档");
        }
        let status = self.manuscripts.plan_status(manuscript_id)?;
        if status != ManuscriptStatus::Archived {
            return Ok(());
        }
        let now = crate::time_util::Local::now().to_rfc3339();
        crate::platform::db::with_immediate_transaction(
            self.manuscripts.shared_conn(),
            |conn| -> Result<()> {
                crate::manuscript::unarchive_plan_shell_tx(conn, manuscript_id, &now)?;
                Ok(())
            },
        )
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
        let (existing_id, current_db_revision, existing_created_at): (String, i64, String) = self
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT id, revision, created_at FROM wp_docs WHERE manuscript_id=?1 AND kind='roadmap'",
                [manuscript_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .context("路线图的结构化数据不存在")?;
        doc.id = existing_id;
        doc.manuscript_id = manuscript_id;
        doc.revision = current_db_revision;
        doc.created_at = existing_created_at;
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
            |conn| write_roadmap_on(conn, &mut doc, true, &now, Some(current_db_revision)),
        )?;
        let (revision, updated_at) = self.doc_revision_and_time(&doc.id)?;
        doc.revision = revision;
        doc.updated_at = updated_at;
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
        let (existing_id, current_db_revision, existing_created_at): (String, i64, String) = self
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT id, revision, created_at FROM wp_docs WHERE manuscript_id=?1 AND kind='weekly'",
                [manuscript_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .context("周工作台账的结构化数据不存在")?;
        doc.id = existing_id;
        doc.manuscript_id = manuscript_id;
        doc.revision = current_db_revision;
        doc.created_at = existing_created_at;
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
            |conn| write_weekly_on(conn, &mut doc, true, &now, Some(current_db_revision)),
        )?;
        let (revision, updated_at) = self.doc_revision_and_time(&doc.id)?;
        doc.revision = revision;
        doc.updated_at = updated_at;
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
    doc.normalize_due_dates();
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
    expected_revision: Option<i64>,
) -> Result<()> {
    let title = normalize_title(&doc.title, "未命名路线图");
    doc.title = title.clone();
    if existing {
        let changed = if let Some(expected) = expected_revision {
            conn.execute(
                "UPDATE wp_docs SET title=?2, note=?3, updated_at=?4, revision=revision+1 WHERE id=?1 AND revision=?5",
                params![doc.id, title, doc.note, now, expected],
            )?
        } else {
            conn.execute(
                "UPDATE wp_docs SET title=?2, note=?3, updated_at=?4, revision=revision+1 WHERE id=?1",
                params![doc.id, title, doc.note, now],
            )?
        };
        if changed == 0 {
            let exists: i64 = conn.query_row(
                "SELECT COUNT(*) FROM wp_docs WHERE id=?1",
                [&doc.id],
                |row| row.get(0),
            )?;
            if exists > 0 {
                bail!(
                    "这份工作计划已在其他窗口或同步中更新（当前结构修订号已变化），请核对最新内容后重试"
                );
            }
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
                    "INSERT INTO wp_road_nodes(id, task_id, name, due_date, deliverable, acceptance, responsible, status, sort, acceptance_items) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![node.id, task.id, node.name, node.due_date, node.deliverable, node.acceptance, responsible, node.status.as_str(), ni as i64, items],
                )?;
            }
        }
    }
    doc.updated_at = now.to_string();
    doc.revision = conn.query_row(
        "SELECT revision FROM wp_docs WHERE id=?1",
        [&doc.id],
        |row| row.get(0),
    )?;
    Ok(())
}

fn write_weekly_on(
    conn: &Connection,
    doc: &mut WeeklyDoc,
    existing: bool,
    now: &str,
    expected_revision: Option<i64>,
) -> Result<()> {
    let title = normalize_title(&doc.title, "未命名周工作台账");
    doc.title = title.clone();
    doc.normalize_entries();
    if existing {
        let changed = if let Some(expected) = expected_revision {
            conn.execute(
                "UPDATE wp_docs SET title=?2, note=?3, updated_at=?4, revision=revision+1 WHERE id=?1 AND revision=?5",
                params![doc.id, title, doc.note, now, expected],
            )?
        } else {
            conn.execute(
                "UPDATE wp_docs SET title=?2, note=?3, updated_at=?4, revision=revision+1 WHERE id=?1",
                params![doc.id, title, doc.note, now],
            )?
        };
        if changed == 0 {
            let exists: i64 = conn.query_row(
                "SELECT COUNT(*) FROM wp_docs WHERE id=?1",
                [&doc.id],
                |row| row.get(0),
            )?;
            if exists > 0 {
                bail!(
                    "这份工作计划已在其他窗口或同步中更新（当前结构修订号已变化），请核对最新内容后重试"
                );
            }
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
    doc.revision = conn.query_row(
        "SELECT revision FROM wp_docs WHERE id=?1",
        [&doc.id],
        |row| row.get(0),
    )?;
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
    use std::path::{Path, PathBuf};

    fn store() -> (Store, PathBuf) {
        let path =
            std::env::temp_dir().join(format!("gongwen-wp-test-{}.db", uuid::Uuid::new_v4()));
        (Store::open(&path).unwrap(), path)
    }

    fn cleanup_db_files(path: &Path) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut candidate = path.as_os_str().to_os_string();
            candidate.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(candidate));
        }
    }

    fn roadmap_of(store: &Store, ms_id: i64) -> RoadmapDoc {
        let PlanDoc::Roadmap(doc) = store.open_plan(ms_id).unwrap() else {
            panic!("应为路线图");
        };
        doc
    }

    fn weekly_of(store: &Store, ms_id: i64) -> WeeklyDoc {
        let PlanDoc::Weekly(doc) = store.open_plan(ms_id).unwrap() else {
            panic!("应为周工作台账");
        };
        doc
    }

    fn plan_table_counts(store: &Store) -> Vec<i64> {
        let conn = store.manuscripts.shared_conn();
        [
            "SELECT COUNT(*) FROM wp_docs",
            "SELECT COUNT(*) FROM wp_road_categories",
            "SELECT COUNT(*) FROM wp_road_tasks",
            "SELECT COUNT(*) FROM wp_road_nodes",
            "SELECT COUNT(*) FROM manuscripts",
            "SELECT COUNT(*) FROM manuscript_versions",
            "SELECT COUNT(*) FROM sync_revisions",
        ]
        .into_iter()
        .map(|sql| conn.query_row(sql, [], |row| row.get(0)).unwrap())
        .collect()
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
                        due_date: "2026-06-30".into(),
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
                        due_date: "2026-12-31".into(),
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

    #[test]
    fn delete_plan_is_atomic_when_shell_delete_fails() {
        let (mut store, path) = store();
        let base = store.create_roadmap("原子删除路线图").unwrap();
        let ms_id = base.manuscript_id;
        let doc_id = base.id.clone();
        let mut doc = sample_roadmap();
        doc.id = doc_id.clone();
        doc.manuscript_id = ms_id;
        doc.title = "原子删除路线图".into();
        doc.revision = base.revision;
        store.save_roadmap_with_comment(&mut doc, "第二版").unwrap();
        assert!(store.versions(ms_id).unwrap().len() >= 2);

        let before = plan_table_counts(&store);
        store
            .manuscripts
            .shared_conn()
            .execute_batch(&format!(
                "CREATE TRIGGER fail_plan_shell_delete BEFORE DELETE ON manuscripts \
                 WHEN old.id={ms_id} BEGIN SELECT RAISE(FAIL, 'injected shell delete failure'); END"
            ))
            .unwrap();

        assert!(store.delete(DocKind::Roadmap, &doc_id).is_err());
        assert_eq!(
            plan_table_counts(&store),
            before,
            "壳删除触发器失败时 wp_*、壳、版本与同步记录都必须完整保留"
        );
        assert_eq!(store.list(DocKind::Roadmap).unwrap().len(), 1);
        assert!(store.open_plan(ms_id).is_ok());

        store
            .manuscripts
            .shared_conn()
            .execute_batch("DROP TRIGGER fail_plan_shell_delete")
            .unwrap();
        assert_eq!(plan_table_counts(&store), before);

        store.delete(DocKind::Roadmap, &doc_id).unwrap();
        assert!(plan_table_counts(&store).iter().all(|&count| count == 0));
        assert!(store.list(DocKind::Roadmap).unwrap().is_empty());
        assert!(store.open_plan(ms_id).is_err());

        // 兼容 ms_id<=0 的旧遗留结构化数据：同一事务只清 wp_*。
        store
            .manuscripts
            .shared_conn()
            .execute_batch(
                "INSERT INTO wp_docs(id, manuscript_id, kind, title, note, created_at, updated_at, revision) \
                 VALUES('legacy-wp-1', 0, 'weekly', '遗留周计划', '', '2026-01-01', '2026-01-01', 1);\
                 INSERT INTO wp_week_groups(id, doc_id, name, sort) VALUES('legacy-g1', 'legacy-wp-1', '组', 0);",
            )
            .unwrap();
        store.delete(DocKind::Weekly, "legacy-wp-1").unwrap();
        assert!(plan_table_counts(&store).iter().all(|&count| count == 0));

        drop(store);
        cleanup_db_files(&path);
    }

    #[test]
    fn no_change_save_keeps_revision_and_updated_at() {
        let (mut store, path) = store();
        let mut doc = store.create_roadmap("无变化路线图").unwrap();
        doc.categories = sample_roadmap().categories;
        store
            .save_roadmap_with_comment(&mut doc, "首次填报")
            .unwrap();
        let mut loaded = roadmap_of(&store, doc.manuscript_id);
        let ms_id = doc.manuscript_id;
        let doc_id = doc.id.clone();

        let sentinel = "2001-02-03T04:05:06+08:00";
        store
            .manuscripts
            .shared_conn()
            .execute(
                "UPDATE wp_docs SET updated_at=?2 WHERE id=?1",
                params![doc_id, sentinel],
            )
            .unwrap();
        store
            .manuscripts
            .shared_conn()
            .execute(
                "UPDATE manuscripts SET updated_at=?2 WHERE id=?1",
                params![ms_id, sentinel],
            )
            .unwrap();
        let revision_before: i64 = store
            .manuscripts
            .shared_conn()
            .query_row("SELECT revision FROM wp_docs WHERE id=?1", [&doc_id], |r| {
                r.get(0)
            })
            .unwrap();
        let versions_before = store.versions(ms_id).unwrap().len();

        assert!(
            !store
                .save_roadmap_with_comment(&mut loaded, "无变化再保存")
                .unwrap()
        );
        let (revision_after, wp_updated, ms_updated): (i64, String, String) = store
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT (SELECT revision FROM wp_docs WHERE id=?1), \
                        (SELECT updated_at FROM wp_docs WHERE id=?1), \
                        (SELECT updated_at FROM manuscripts WHERE id=?2)",
                params![doc_id, ms_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(revision_after, revision_before);
        assert_eq!(wp_updated, sentinel);
        assert_eq!(ms_updated, sentinel);
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_before);

        // 周台账同样不刷时间戳与修订号。
        let mut week = store.create_weekly("无变化周台账").unwrap();
        store.save_weekly_with_comment(&mut week, "首次").unwrap();
        let mut week_loaded = weekly_of(&store, week.manuscript_id);
        store
            .manuscripts
            .shared_conn()
            .execute(
                "UPDATE wp_docs SET updated_at=?2 WHERE id=?1",
                params![week_loaded.id, sentinel],
            )
            .unwrap();
        let week_rev_before: i64 = store
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT revision FROM wp_docs WHERE id=?1",
                [&week_loaded.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !store
                .save_weekly_with_comment(&mut week_loaded, "重复保存")
                .unwrap()
        );
        let (week_rev_after, week_updated): (i64, String) = store
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT revision, updated_at FROM wp_docs WHERE id=?1",
                [&week_loaded.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(week_rev_after, week_rev_before);
        assert_eq!(week_updated, sentinel);

        drop(store);
        cleanup_db_files(&path);
    }

    #[test]
    fn concurrent_save_cas_conflict() {
        let path = std::env::temp_dir().join(format!("gongwen-wp-cas-{}.db", uuid::Uuid::new_v4()));
        let mut store_a = Store::open(&path).unwrap();
        let mut initial = sample_roadmap();
        let created = store_a.create_roadmap("并发路线图").unwrap();
        initial.id = created.id.clone();
        initial.manuscript_id = created.manuscript_id;
        initial.revision = created.revision;
        store_a
            .save_roadmap_with_comment(&mut initial, "初始填报")
            .unwrap();
        let ms_id = initial.manuscript_id;

        let mut store_b = Store::open(&path).unwrap();
        let mut doc_a = roadmap_of(&store_a, ms_id);
        let mut doc_b = roadmap_of(&store_b, ms_id);
        let versions_before = store_a.versions(ms_id).unwrap().len();

        doc_a.categories[0].tasks[0].nodes[0].name = "A 修改的节点".into();
        assert!(
            store_a
                .save_roadmap_with_comment(&mut doc_a, "A 保存")
                .unwrap()
        );

        doc_b.categories[0].tasks[0].nodes[1].deliverable = "B 的成果物".into();
        let conflict = store_b.save_roadmap_with_comment(&mut doc_b, "B 基于旧版保存");
        assert!(conflict.is_err(), "基于旧 revision 的保存必须失败");
        assert!(format!("{:#}", conflict.unwrap_err()).contains("已在其他窗口或同步中更新"));

        let after_a = roadmap_of(&store_a, ms_id);
        assert_eq!(after_a.categories[0].tasks[0].nodes[0].name, "A 修改的节点");
        assert!(
            after_a.categories[0].tasks[0].nodes[1]
                .deliverable
                .is_empty(),
            "B 的冲突修改不能落进 wp_*"
        );
        assert_eq!(
            store_a.versions(ms_id).unwrap().len(),
            versions_before + 1,
            "B 失败不能多出版本"
        );
        // 壳正文与 wp_* 一致，仍为 A 的内容。
        let shell_payload: String = store_a
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT content_markdown FROM manuscripts WHERE id=?1",
                [ms_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(shell_payload.contains("A 修改的节点"));

        // B 重载最新内容（保留 A 的修改）后再保存自己的修改即可成功。
        let mut doc_b_fresh = roadmap_of(&store_b, ms_id);
        doc_b_fresh.categories[0].tasks[0].nodes[1].deliverable = "B 的成果物".into();
        assert!(
            store_b
                .save_roadmap_with_comment(&mut doc_b_fresh, "B 重载后保存")
                .unwrap()
        );
        let merged = roadmap_of(&store_a, ms_id);
        assert_eq!(merged.categories[0].tasks[0].nodes[0].name, "A 修改的节点");
        assert_eq!(
            merged.categories[0].tasks[0].nodes[1].deliverable,
            "B 的成果物"
        );
        assert_eq!(store_a.versions(ms_id).unwrap().len(), versions_before + 2);

        drop(store_b);
        drop(store_a);
        cleanup_db_files(&path);
    }

    #[test]
    fn update_from_import_preserves_id_and_adds_version() {
        let (mut store, path) = store();
        let mut original = sample_roadmap();
        original.title = "导入目标路线图".into();
        let imported_new = store.import_roadmap(original).unwrap();
        let ms_id = imported_new.manuscript_id;
        let wp_id = imported_new.id.clone();
        let before = roadmap_of(&store, ms_id);
        let versions_before = store.versions(ms_id).unwrap().len();
        assert_eq!(versions_before, 1);

        let mut from_excel = sample_roadmap();
        from_excel.id = "excel-side-id".into();
        from_excel.manuscript_id = 123456;
        from_excel.revision = 999;
        from_excel.title = "Excel 导入更新标题".into();
        from_excel.categories[0].tasks[0].nodes[0].name = "Excel 更新后的节点".into();
        let updated = store
            .apply_roadmap_import(ms_id, from_excel.clone(), ImportWriteMode::ReplaceAll)
            .unwrap();
        assert_eq!(updated.manuscript_id, ms_id);
        assert_eq!(updated.id, wp_id, "必须保留原结构化文档 id");
        assert_eq!(updated.created_at, before.created_at, "必须保留原创建时间");
        assert_eq!(updated.revision, before.revision + 1);
        assert_eq!(
            store.list(DocKind::Roadmap).unwrap().len(),
            1,
            "导入更新不得新建壳"
        );
        let versions = store.versions(ms_id).unwrap();
        assert_eq!(versions.len(), versions_before + 1);
        assert_eq!(versions.last().unwrap().comment, "导入整表替换");

        // 同名重复导入更新：内容无变化不新建壳、不产空版本。
        let repeated = store
            .apply_roadmap_import(ms_id, from_excel.clone(), ImportWriteMode::ReplaceAll)
            .unwrap();
        assert_eq!(repeated.manuscript_id, ms_id);
        assert_eq!(store.list(DocKind::Roadmap).unwrap().len(), 1);
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_before + 1);

        // 回退到导入前的第 1 版，恢复原内容且追加新版本。
        let rolled = store.rollback_roadmap(ms_id, 1).unwrap();
        assert_eq!(rolled.manuscript_id, ms_id);
        assert_eq!(rolled.id, wp_id);
        assert_eq!(rolled.title, "导入目标路线图");
        assert_eq!(rolled.categories[0].tasks[0].nodes[0].name, "形成设计文件");
        assert_eq!(
            roadmap_of(&store, ms_id).categories[0].tasks[0].nodes[0].name,
            "形成设计文件"
        );

        // 类型不匹配拒绝导入更新；周台账导入更新同样工作。
        let mut week = store.create_weekly("目标周计划").unwrap();
        week.groups.push(WeekGroup {
            id: "wg1".into(),
            name: "一组".into(),
        });
        week.tasks.push(WeekTask {
            id: "wt1".into(),
            group_id: "wg1".into(),
            name: "原任务".into(),
            ..WeekTask::default()
        });
        store
            .save_weekly_with_comment(&mut week, "周计划初始")
            .unwrap();
        assert!(
            store
                .apply_roadmap_import(
                    week.manuscript_id,
                    sample_roadmap(),
                    ImportWriteMode::ReplaceAll
                )
                .is_err()
        );
        assert!(
            store
                .apply_weekly_import(ms_id, week.clone(), ImportWriteMode::ReplaceAll)
                .is_err()
        );

        let mut week_import = week.clone();
        week_import.title = "导入更新后的周计划".into();
        week_import.tasks[0].name = "导入后的任务".into();
        week_import.revision = week.revision;
        let week_updated = store
            .apply_weekly_import(week.manuscript_id, week_import, ImportWriteMode::ReplaceAll)
            .unwrap();
        assert_eq!(week_updated.id, week.id);
        assert_eq!(week_updated.manuscript_id, week.manuscript_id);
        assert_eq!(
            weekly_of(&store, week.manuscript_id).tasks[0].name,
            "导入后的任务"
        );

        drop(store);
        cleanup_db_files(&path);
    }

    #[test]
    fn corrupt_json_column_is_not_silently_wiped() {
        let (mut store, path) = store();
        let mut doc = sample_roadmap();
        let created = store.create_roadmap("JSON 校验路线图").unwrap();
        doc.id = created.id.clone();
        doc.manuscript_id = created.manuscript_id;
        store.save_roadmap_with_comment(&mut doc, "填报").unwrap();
        let ms_id = created.manuscript_id;

        store
            .manuscripts
            .shared_conn()
            .execute(
                "UPDATE wp_road_nodes SET acceptance_items='{broken' WHERE id='n1'",
                [],
            )
            .unwrap();
        assert!(
            store.open_plan(ms_id).is_err(),
            "损坏 acceptance_items 必须报错"
        );
        drop(store);

        // 重新打开触发 sync_shells：应记 warning 跳过该壳，不能用壳 JSON 覆盖损坏现场。
        let mut reopened = Store::open(&path).unwrap();
        assert!(!reopened.take_sync_warnings().is_empty());
        assert!(reopened.open_plan(ms_id).is_err());
        let raw_items: String = reopened
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT acceptance_items FROM wp_road_nodes WHERE id='n1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raw_items, "{broken");

        reopened
            .manuscripts
            .shared_conn()
            .execute("UPDATE wp_road_nodes SET acceptance_items='[]', responsible='not-json' WHERE id='n1'", [])
            .unwrap();
        assert!(
            reopened.open_plan(ms_id).is_err(),
            "损坏 responsible 必须报错"
        );

        // 周台账 owners 损坏同理。
        let mut week = reopened.create_weekly("JSON 校验周台账").unwrap();
        week.groups.push(WeekGroup {
            id: "g-json".into(),
            name: "组".into(),
        });
        week.tasks.push(WeekTask {
            id: "t-json".into(),
            group_id: "g-json".into(),
            name: "任务".into(),
            owners: vec!["张三".into()],
            ..WeekTask::default()
        });
        reopened
            .save_weekly_with_comment(&mut week, "填报")
            .unwrap();
        reopened
            .manuscripts
            .shared_conn()
            .execute(
                "UPDATE wp_week_tasks SET owners='{bad' WHERE id='t-json'",
                [],
            )
            .unwrap();
        assert!(reopened.open_plan(week.manuscript_id).is_err());
        drop(reopened);

        let mut again = Store::open(&path).unwrap();
        assert!(again.take_sync_warnings().len() >= 2);
        let raw_owners: String = again
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT owners FROM wp_week_tasks WHERE id='t-json'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raw_owners, "{bad");
        drop(again);
        cleanup_db_files(&path);
    }

    #[test]
    fn orphan_category_tasks_survive_reload_and_save() {
        let (mut store, path) = store();
        let mut doc = sample_roadmap();
        let created = store.create_roadmap("孤儿任务路线图").unwrap();
        doc.id = created.id.clone();
        doc.manuscript_id = created.manuscript_id;
        store.save_roadmap_with_comment(&mut doc, "填报").unwrap();
        let ms_id = created.manuscript_id;

        store
            .manuscripts
            .shared_conn()
            .execute(
                "INSERT INTO wp_road_tasks(id, doc_id, category_id, code, subcategory, name, sort) \
                 VALUES('orphan-task-1', ?1, 'deleted-category-id', '9', '', '孤儿任务', 99)",
                [&created.id],
            )
            .unwrap();
        store
            .manuscripts
            .shared_conn()
            .execute(
                "INSERT INTO wp_road_nodes(id, task_id, name, due_date, deliverable, acceptance, responsible, status, sort, acceptance_items) \
                 VALUES('orphan-node-1', 'orphan-task-1', '孤儿节点', '2027-03-31', '', '', '[]', '', 0, '[]')",
                [],
            )
            .unwrap();

        let mut loaded = roadmap_of(&store, ms_id);
        let orphan_cat = loaded
            .categories
            .iter()
            .find(|cat| cat.tasks.iter().any(|task| task.id == "orphan-task-1"))
            .expect("孤儿 category_id 的任务必须读入而不是丢弃");
        assert_eq!(orphan_cat.name, "未分组");
        assert_ne!(orphan_cat.id, "c1");
        assert_ne!(orphan_cat.id, "c2");
        let task = orphan_cat
            .tasks
            .iter()
            .find(|t| t.id == "orphan-task-1")
            .unwrap();
        assert_eq!(task.nodes.len(), 1);
        assert_eq!(task.nodes[0].name, "孤儿节点");

        store.save_roadmap(&mut loaded).unwrap();
        let category_id_in_db: String = store
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT category_id FROM wp_road_tasks WHERE id='orphan-task-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(category_id_in_db, "deleted-category-id");
        let reload = roadmap_of(&store, ms_id);
        let cat_after = reload
            .categories
            .iter()
            .find(|cat| cat.id == category_id_in_db)
            .expect("保存后孤儿任务所在的未分组类别必须真实存在");
        assert_eq!(cat_after.name, "未分组");
        assert_eq!(cat_after.tasks.len(), 1);
        assert_eq!(cat_after.tasks[0].nodes[0].id, "orphan-node-1");

        drop(store);
        cleanup_db_files(&path);
    }

    #[test]
    fn schema_v4_migrates_due_ym_to_month_end_and_normalizes_legacy_shell_json() {
        let (mut store, path) = store();
        let created = store.create_roadmap("旧版迁移路线图").unwrap();
        let mut doc = sample_roadmap();
        doc.id = created.id.clone();
        doc.manuscript_id = created.manuscript_id;
        store
            .save_roadmap_with_comment(&mut doc, "初始版本")
            .unwrap();
        let ms_id = created.manuscript_id;
        let node_ids: Vec<String> = doc.categories[0].tasks[0]
            .nodes
            .iter()
            .map(|n| n.id.clone())
            .collect();
        drop(store);

        // 模拟 v3 库：列名还是 due_ym，值为 YYYY-MM，模块版本号为 3，壳里存旧 due_ym JSON。
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "ALTER TABLE wp_road_nodes RENAME COLUMN due_date TO due_ym;
                 UPDATE schema_meta SET version = 3 WHERE module = 'work_plan';",
            )
            .unwrap();
            conn.execute(
                "UPDATE wp_road_nodes SET due_ym = '2026-06' WHERE id = ?1",
                [&node_ids[0]],
            )
            .unwrap();
            conn.execute(
                "UPDATE wp_road_nodes SET due_ym = '2024-02' WHERE id = ?1",
                [&node_ids[1]],
            )
            .unwrap();
            let legacy_payload = serde_json::json!({
                "id": doc.id,
                "title": doc.title,
                "note": doc.note,
                "categories": [{
                    "id": "c1", "name": "能力线",
                    "tasks": [{
                        "id": "t1", "code": "1", "subcategory": "需求管理", "name": "迭代优化报告",
                        "nodes": [
                            {"id": node_ids[0], "name": "形成设计文件", "due_ym": "2026-06",
                             "deliverable": "文件名", "acceptance": "通过评审",
                             "responsible": [{"unit": "工程办", "owner": "张三"}], "status": "doing"},
                            {"id": node_ids[1], "name": "完成试点", "due_ym": "2024-02",
                             "deliverable": "", "acceptance": "",
                             "responsible": [], "status": "none"}
                        ]
                    }]
                }]
            })
            .to_string();
            conn.execute(
                "UPDATE manuscripts SET content_markdown = ?1 WHERE id = ?2",
                params![legacy_payload, ms_id],
            )
            .unwrap();
        }

        let store = Store::open(&path).unwrap();
        let version: i64 = store
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT version FROM schema_meta WHERE module = 'work_plan'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(version, 4);
        assert!(
            !crate::platform::db::column_exists(
                store.manuscripts.shared_conn(),
                "wp_road_nodes",
                "due_ym"
            )
            .unwrap()
        );
        assert!(
            crate::platform::db::column_exists(
                store.manuscripts.shared_conn(),
                "wp_road_nodes",
                "due_date"
            )
            .unwrap()
        );
        let loaded = roadmap_of(&store, ms_id);
        let nodes = &loaded.categories[0].tasks[0].nodes;
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].due_date, "2026-06-30");
        assert_eq!(nodes[1].due_date, "2024-02-29");
        let shell_payload: String = store
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT content_markdown FROM manuscripts WHERE id = ?1",
                [ms_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(shell_payload.contains("\"due_date\":\"2026-06-30\""));
        assert!(!shell_payload.contains("due_ym"));

        drop(store);
        cleanup_db_files(&path);
    }

    #[test]
    fn apply_weekly_import_merge_replace_noop_versions_and_guards() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut base = store.create_weekly("目标周计划").unwrap();
        base.groups = vec![WeekGroup {
            id: "g1".into(),
            name: "综合组".into(),
        }];
        base.tasks = vec![
            WeekTask {
                id: "wt1".into(),
                group_id: "g1".into(),
                code: "1-1".into(),
                name: "任务1-1".into(),
                source: "来源1".into(),
                owners: vec!["张三".into()],
                archived: false,
            },
            WeekTask {
                id: "wt2".into(),
                group_id: "g1".into(),
                code: "1-2".into(),
                name: "任务1-2".into(),
                source: "来源2".into(),
                owners: vec!["李四".into()],
                archived: false,
            },
        ];
        base.entries = vec![
            WeekEntry {
                task_id: "wt1".into(),
                week_start: "2026-11-02".into(),
                plan: "W1计划".into(),
                exec: "W1执行".into(),
                status: WeekStatus::Normal,
            },
            WeekEntry {
                task_id: "wt1".into(),
                week_start: "2026-11-09".into(),
                plan: "W2旧计划".into(),
                exec: "W2旧执行".into(),
                status: WeekStatus::Normal,
            },
            WeekEntry {
                task_id: "wt2".into(),
                week_start: "2026-11-02".into(),
                plan: "另一任务W1".into(),
                exec: String::new(),
                status: WeekStatus::Normal,
            },
        ];
        store
            .save_weekly_with_comment(&mut base, "初始填报")
            .unwrap();
        let ms_id = base.manuscript_id;
        let versions_initial = store.versions(ms_id).unwrap().len();

        let mut incoming = WeeklyDoc::blank("外部单周表");
        incoming.groups = vec![WeekGroup {
            id: "ing-g".into(),
            name: "未分组".into(),
        }];
        incoming.tasks = vec![WeekTask {
            id: "excel-t1".into(),
            group_id: "ing-g".into(),
            code: "1-1".into(),
            name: "任务1-1".into(),
            source: String::new(),
            owners: Vec::new(),
            archived: false,
        }];
        incoming.entries = vec![WeekEntry {
            task_id: "excel-t1".into(),
            week_start: "2026-11-09".into(),
            plan: "W2新计划".into(),
            exec: "W2新执行".into(),
            status: WeekStatus::Watch,
        }];

        let merged = store
            .apply_weekly_import(ms_id, incoming.clone(), ImportWriteMode::Merge)
            .unwrap();
        assert_eq!(merged.tasks.len(), 2, "Merge 保留未列出任务");
        assert_eq!(merged.groups.len(), 1, "Merge 不把未分组兜底建成新组");
        assert_eq!(merged.title, "目标周计划", "Merge 不改目标标题");
        let wt1 = merged.tasks.iter().find(|t| t.id == "wt1").unwrap();
        assert_eq!(wt1.group_id, "g1", "Merge 保持原组");
        assert_eq!(wt1.source, "来源1", "Merge 不用空来源清空原来源");
        assert_eq!(
            merged.entry("wt1", "2026-11-02").unwrap().plan,
            "W1计划",
            "Merge 保留其他周"
        );
        assert_eq!(merged.entry("wt1", "2026-11-09").unwrap().plan, "W2新计划");
        assert_eq!(
            merged.entry("wt1", "2026-11-09").unwrap().status,
            WeekStatus::Watch
        );
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_initial + 1);
        assert_eq!(
            store.versions(ms_id).unwrap().last().unwrap().comment,
            "导入合并更新"
        );

        let merged_again = store
            .apply_weekly_import(ms_id, incoming.clone(), ImportWriteMode::Merge)
            .unwrap();
        assert_eq!(merged_again.revision, merged.revision);
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_initial + 1);

        let replaced = store
            .apply_weekly_import(ms_id, incoming.clone(), ImportWriteMode::ReplaceAll)
            .unwrap();
        assert_eq!(replaced.title, "外部单周表", "ReplaceAll 采用非空导入标题");
        assert_eq!(replaced.id, base.id, "保留原结构化文档 id");
        assert_eq!(replaced.tasks.len(), 1, "ReplaceAll 删除未列出任务");
        assert!(replaced.entry("wt1", "2026-11-02").is_none());
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_initial + 2);
        assert_eq!(
            store.versions(ms_id).unwrap().last().unwrap().comment,
            "导入整表替换"
        );
        let persisted = weekly_of(&store, ms_id);
        assert_eq!(persisted.tasks.len(), 1);

        let road = store.create_roadmap("另一份路线图").unwrap();
        assert!(
            store
                .apply_weekly_import(road.manuscript_id, incoming.clone(), ImportWriteMode::Merge)
                .is_err()
        );
        assert!(
            store
                .apply_roadmap_import(ms_id, sample_roadmap(), ImportWriteMode::Merge)
                .is_err()
        );
        store.archive(ms_id).unwrap();
        assert!(
            store
                .apply_weekly_import(ms_id, incoming.clone(), ImportWriteMode::Merge)
                .is_err()
        );
        assert!(
            store
                .apply_weekly_import(ms_id, incoming, ImportWriteMode::ReplaceAll)
                .is_err()
        );
    }

    #[test]
    fn apply_roadmap_import_merge_replace_and_guards() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut base = store.create_roadmap("原路线").unwrap();
        base.categories = sample_roadmap().categories;
        store
            .save_roadmap_with_comment(&mut base, "初始填报")
            .unwrap();
        let ms_id = base.manuscript_id;
        let versions_initial = store.versions(ms_id).unwrap().len();

        let mut incoming = RoadmapDoc::blank("外部路线");
        incoming.categories = vec![RoadCategory {
            id: "excel-cat".into(),
            name: "能力线".into(),
            tasks: vec![RoadTask {
                id: "excel-task".into(),
                code: "1".into(),
                subcategory: "需求管理".into(),
                name: "迭代优化报告".into(),
                nodes: vec![RoadNode {
                    id: "excel-node".into(),
                    name: "形成设计文件".into(),
                    due_date: "2026-07-15".into(),
                    deliverable: "修订后的设计文件".into(),
                    ..RoadNode::default()
                }],
            }],
        }];

        let merged = store
            .apply_roadmap_import(ms_id, incoming.clone(), ImportWriteMode::Merge)
            .unwrap();
        assert_eq!(merged.title, "原路线", "Merge 保留目标标题");
        assert_eq!(merged.categories.len(), 2, "未列出的空类别保留");
        assert_eq!(merged.categories[0].tasks.len(), 1, "匹配任务不重复追加");
        assert_eq!(merged.categories[0].tasks[0].id, "t1", "保留原任务 UUID");
        let nodes = &merged.categories[0].tasks[0].nodes;
        assert_eq!(nodes.len(), 2, "未列出的节点 n2 保留");
        assert_eq!(nodes[0].id, "n1", "匹配节点保留原 UUID");
        assert_eq!(nodes[0].due_date, "2026-07-15");
        assert_eq!(nodes[0].deliverable, "修订后的设计文件");
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_initial + 1);
        assert_eq!(
            store.versions(ms_id).unwrap().last().unwrap().comment,
            "导入合并更新"
        );

        let merged_again = store
            .apply_roadmap_import(ms_id, incoming.clone(), ImportWriteMode::Merge)
            .unwrap();
        assert_eq!(
            merged_again.revision, merged.revision,
            "无变化 Merge 不递增修订号"
        );
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_initial + 1);

        let mut replace_doc = sample_roadmap();
        replace_doc.title = "整表替换后的标题".into();
        replace_doc.categories.truncate(1);
        let replaced = store
            .apply_roadmap_import(ms_id, replace_doc, ImportWriteMode::ReplaceAll)
            .unwrap();
        assert_eq!(replaced.title, "整表替换后的标题");
        assert_eq!(replaced.id, base.id);
        assert_eq!(replaced.categories.len(), 1);
        assert_eq!(store.versions(ms_id).unwrap().len(), versions_initial + 2);
        assert_eq!(
            store.versions(ms_id).unwrap().last().unwrap().comment,
            "导入整表替换"
        );

        let week = store.create_weekly("周目标").unwrap();
        assert!(
            store
                .apply_roadmap_import(week.manuscript_id, incoming, ImportWriteMode::ReplaceAll)
                .is_err()
        );
        store.archive(ms_id).unwrap();
        assert!(
            store
                .apply_roadmap_import(ms_id, sample_roadmap(), ImportWriteMode::Merge)
                .is_err()
        );
    }

    #[test]
    fn unarchive_restores_editability_and_clears_archived_at() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut doc = store.create_weekly("归档周计划").unwrap();
        doc.tasks.push(WeekTask {
            id: "t-unarchive".into(),
            code: "1".into(),
            name: "原任务".into(),
            ..WeekTask::default()
        });
        store.save_weekly_with_comment(&mut doc, "初始").unwrap();
        let ms_id = doc.manuscript_id;

        store.archive(ms_id).unwrap();
        assert_eq!(
            store.plan_status(ms_id).unwrap(),
            ManuscriptStatus::Archived
        );

        let mut blocked = weekly_of(&store, ms_id);
        blocked.tasks[0].name = "归档期间尝试修改".into();
        assert!(
            store
                .save_weekly_with_comment(&mut blocked, "归档后保存")
                .is_err(),
            "ensure_editable 必须拦截归档保存"
        );

        store.unarchive(ms_id).unwrap();
        assert_eq!(store.plan_status(ms_id).unwrap(), ManuscriptStatus::Draft);
        let archived_at: Option<String> = store
            .manuscripts
            .shared_conn()
            .query_row(
                "SELECT archived_at FROM manuscripts WHERE id=?1",
                [ms_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(archived_at, None, "取消归档应清空 archived_at");
        let summary = store
            .list(DocKind::Weekly)
            .unwrap()
            .into_iter()
            .find(|s| s.manuscript_id == ms_id)
            .unwrap();
        assert_eq!(summary.status, ManuscriptStatus::Draft);

        let mut editable = weekly_of(&store, ms_id);
        editable.tasks[0].name = "解档后修改".into();
        assert!(
            store
                .save_weekly_with_comment(&mut editable, "解档后保存")
                .unwrap(),
            "解档后应可正常保存并提交版本"
        );
        assert_eq!(weekly_of(&store, ms_id).tasks[0].name, "解档后修改");

        store.unarchive(ms_id).unwrap();
        assert_eq!(store.plan_status(ms_id).unwrap(), ManuscriptStatus::Draft);
        assert!(store.unarchive(999_999_999).is_err());
    }

    #[test]
    fn weekly_doc_summary_tasks_excludes_archived_tasks() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut doc = store.create_weekly("含归档任务的周计划").unwrap();
        for i in 1..=3 {
            doc.tasks.push(WeekTask {
                id: format!("task-{i}"),
                code: format!("{i}"),
                name: format!("任务{i}"),
                archived: i == 3,
                ..WeekTask::default()
            });
            doc.entries.push(WeekEntry {
                task_id: format!("task-{i}"),
                week_start: "2026-11-02".into(),
                plan: format!("第{i}项计划"),
                ..WeekEntry::default()
            });
        }
        store.save_weekly_with_comment(&mut doc, "初始").unwrap();

        let summary = store
            .list(DocKind::Weekly)
            .unwrap()
            .into_iter()
            .find(|s| s.manuscript_id == doc.manuscript_id)
            .unwrap();
        assert_eq!(summary.tasks, 2, "DocSummary.tasks 只计未归档任务");
        assert_eq!(summary.nodes, 1, "nodes 仍是已填周数（去重周）");

        let road = store.create_roadmap("路线图计数").unwrap();
        assert!(
            store
                .list(DocKind::Roadmap)
                .unwrap()
                .iter()
                .any(|s| s.manuscript_id == road.manuscript_id && s.tasks == 0)
        );

        let mut reopened = weekly_of(&store, doc.manuscript_id);
        reopened.tasks[2].archived = false;
        store
            .save_weekly_with_comment(&mut reopened, "取消任务归档")
            .unwrap();
        let after = store
            .list(DocKind::Weekly)
            .unwrap()
            .into_iter()
            .find(|s| s.manuscript_id == doc.manuscript_id)
            .unwrap();
        assert_eq!(after.tasks, 3, "恢复任务归档标记后计数同步增加");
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
