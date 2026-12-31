//! 路线图 / 周工作计划作为「特殊稿件」的壳记录。
//!
//! 计划的结构化数据在 `wp_*` 表；稿件壳在 `manuscripts` 表里与公文共用身份、状态、
//! 版本链与同步修订链。壳的 `content_markdown` 存整份计划的规范化 JSON，`snapshot_json`
//! 是占位用的最小 `DraftInput`（标题放 `title_hint`，供标题回退与版本哈希使用）。
//! 每次保存更新壳并提交一个版本（无变化不提交）；回退读旧版本 JSON 写回 `wp_*`。

use super::ManuscriptStore;
use crate::models::{DraftInput, ManuscriptStatus, TemplateKind};
use crate::time_util::Local;
use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, params};

/// 计划壳行：(稿件 id, 文档类型, 标题, 内容 JSON, 状态)。
pub type PlanShellRow = (i64, String, String, String, String);

impl ManuscriptStore {
    /// 计划壳的占位快照：类型为普通公文，标题取 title_hint；不进入公文列表与导出。
    fn plan_placeholder(title: &str) -> DraftInput {
        DraftInput {
            kind: TemplateKind::PlainDocument,
            title_hint: title.trim().to_string(),
            ..Default::default()
        }
    }

    /// 新建一份计划壳记录并提交第 1 版；返回稿件 id。`document_type` 为 `roadmap` / `weekly`。
    pub fn create_plan_shell(
        &mut self,
        document_type: &str,
        title: &str,
        notes: &str,
        payload: &str,
    ) -> Result<i64> {
        if !matches!(document_type, "roadmap" | "weekly") {
            bail!("未知的工作计划类型：{document_type}");
        }
        let snapshot = Self::plan_placeholder(title);
        let snapshot_json = serde_json::to_string(&snapshot)?;
        let now = Local::now().to_rfc3339();
        let document_uuid = uuid::Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO manuscripts (snapshot_json, content_markdown, notes, title, kind, status,
                doc_number, doc_date, doc_date_iso, created_at, updated_at, document_uuid, document_type)
             VALUES (?1, ?2, ?3, ?4, 'PlainDocument', 'Draft', '', '', '', ?5, ?6, ?7, ?8)",
            params![
                snapshot_json,
                payload,
                notes,
                title.trim(),
                now,
                now,
                document_uuid,
                document_type
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.commit_manuscript_version(id, "创建", "", &snapshot, payload, notes)?;
        Ok(id)
    }

    /// 更新计划壳并（有变化时）提交新版本。返回是否产生了新版本。
    pub fn save_plan_shell(
        &mut self,
        id: i64,
        title: &str,
        notes: &str,
        payload: &str,
        version_name: &str,
        comment: &str,
    ) -> Result<bool> {
        let status = self.status_of(id)?.context("工作计划不存在")?;
        if status == ManuscriptStatus::Archived {
            bail!("已归档的工作计划不可修改");
        }
        let snapshot = Self::plan_placeholder(title);
        let changed = self.manuscript_version_changed(id, &snapshot, payload, notes)?;
        let snapshot_json = serde_json::to_string(&snapshot)?;
        let now = Local::now().to_rfc3339();
        self.conn.execute(
            "UPDATE manuscripts SET title=?2, snapshot_json=?3, content_markdown=?4, notes=?5, updated_at=?6 WHERE id=?1",
            params![id, title.trim(), snapshot_json, payload, notes, now],
        )?;
        if changed {
            self.commit_manuscript_version(id, version_name, comment, &snapshot, payload, notes)?;
        }
        Ok(changed)
    }

    pub fn document_type_of(&self, id: i64) -> Result<String> {
        Ok(self
            .conn
            .query_row(
                "SELECT document_type FROM manuscripts WHERE id=?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_else(|| "manuscript".to_string()))
    }

    /// 计划壳记录的状态（草稿 / 归档）。
    pub fn plan_status(&self, id: i64) -> Result<ManuscriptStatus> {
        self.status_of(id)?.context("工作计划不存在")
    }

    /// 读取某一版本的计划 JSON 载荷（回退用）。
    pub fn plan_version_payload(&mut self, id: i64, version_number: i64) -> Result<String> {
        let record = self
            .get_manuscript_version(id, version_number)?
            .context("版本不存在")?;
        Ok(record.content_markdown)
    }

    /// 标记一条稿件记录是普通公文还是工作计划（路线图 / 周工作计划）。
    pub fn set_document_type(&self, id: i64, document_type: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE manuscripts SET document_type=?2 WHERE id=?1",
            params![id, document_type],
        )?;
        Ok(())
    }

    /// 所有计划壳（供工作计划模块把外部导入的壳还原成结构化数据）。
    pub fn list_plan_shells(&self) -> Result<Vec<PlanShellRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, document_type, title, content_markdown, status FROM manuscripts
             WHERE document_type IN ('roadmap','weekly') ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
