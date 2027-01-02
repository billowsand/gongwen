//! 稿件库：SQLite 存储与 CRUD。
//!
//! 生命周期状态（`ManuscriptStatus`）决定可编辑性：归档是唯一终态，归档后
//! `update`/`set_status`/`delete` 一律拒绝，保证标题、日期、正文等关键信息不可再变；
//! PDF 附件是独立表，归档后仍可增删（附件不属于“稿件信息”）。
//! 时间戳统一 RFC3339，`updated_at` 可直接按字典序排序。
//!
//! `New`（新建）是历史遗留状态：旧版首次保存落为“新建”，现已在创建与 v2 迁移时
//! 统一升为“草稿”，不再产生新的“新建”记录（枚举保留仅为解析旧库与旧 ZIP 包）。

use crate::export::document_title;
use crate::file_limits::MAX_ATTACHMENT_BYTES;
use crate::models::{AppConfig, DraftInput, ManuscriptStatus, TemplateKind};
use crate::platform::doc::parse_doc_date_iso;
use crate::time_util::Local;
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

#[cfg(feature = "ai-workbench")]
pub(crate) mod ai_checkpoints;
#[cfg(feature = "ai-workbench")]
pub(crate) mod ai_sessions;
pub(crate) mod candidates;
pub(crate) mod disposal;
pub(crate) mod ledger;
pub(crate) mod merge;
mod plan_shell;
pub(crate) mod print_trace;
pub(crate) mod registry;
mod search;
pub(crate) mod send_package;
pub(crate) mod sync;

/// 稿件附件与稿件包内单个 PDF 使用同一上限。
fn ensure_attachment_size(bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
        bail!(
            "PDF 附件超过 {} MB 上限",
            MAX_ATTACHMENT_BYTES / 1024 / 1024
        );
    }
    Ok(())
}

/// 稿件库整包 schema 版本（含稿件核心、同步、候选、台账、资源等同一连接内
/// 统一维护的模块）。任何随包建表/补列变化都要同时递增这里的版本号。
pub(crate) const MANUSCRIPT_SCHEMA_VERSION: i64 = 3;
/// 知识库 schema 版本；`ensure_knowledge_schema` 结构变化时递增。
#[cfg(feature = "ai-workbench")]
pub(crate) const KNOWLEDGE_SCHEMA_VERSION: i64 = 1;

fn manuscript_schema_expectations() -> Vec<(&'static str, i64)> {
    let base = [
        ("manuscript", MANUSCRIPT_SCHEMA_VERSION),
        ("lexicon", crate::lexicon::LEXICON_SCHEMA_VERSION),
        ("resources", crate::resources::RESOURCES_SCHEMA_VERSION),
    ];
    #[cfg(feature = "ai-workbench")]
    {
        base.into_iter()
            .chain([
                ("knowledge", KNOWLEDGE_SCHEMA_VERSION),
                ("wiki", crate::wiki::WIKI_SCHEMA_VERSION),
            ])
            .collect()
    }
    #[cfg(not(feature = "ai-workbench"))]
    {
        base.to_vec()
    }
}

/// schema 版本 1：稿件表 + PDF 附件表。
const DDL_V1: &str = r#"
CREATE TABLE IF NOT EXISTS manuscripts (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    -- 全量 DraftInput 快照（JSON），打开续编/归档查阅时整体还原
    snapshot_json    TEXT    NOT NULL,
    -- 审校稿正文（即起草页右侧的 markdown）
    content_markdown TEXT    NOT NULL DEFAULT '',
    notes            TEXT    NOT NULL DEFAULT '',
    -- 反规范化列，用于列表与过滤（由 snapshot + content 派生，见 create/update）
    title            TEXT    NOT NULL DEFAULT '',
    kind             TEXT    NOT NULL DEFAULT 'OfficialLetter',
    status           TEXT    NOT NULL DEFAULT 'New',
    doc_number       TEXT    NOT NULL DEFAULT '',
    doc_date         TEXT    NOT NULL DEFAULT '',
    doc_date_iso     TEXT    NOT NULL DEFAULT '',
    -- 导入时保留的源库 id，用于“跳过已有记录”的去重
    source_id        INTEGER,
    created_at       TEXT    NOT NULL,
    updated_at       TEXT    NOT NULL,
    published_at     TEXT,
    archived_at      TEXT
);
CREATE INDEX IF NOT EXISTS idx_manuscripts_status  ON manuscripts(status);
CREATE INDEX IF NOT EXISTS idx_manuscripts_kind    ON manuscripts(kind);
CREATE INDEX IF NOT EXISTS idx_manuscripts_date    ON manuscripts(doc_date_iso);
CREATE INDEX IF NOT EXISTS idx_manuscripts_updated ON manuscripts(updated_at);
CREATE INDEX IF NOT EXISTS idx_manuscripts_source  ON manuscripts(source_id) WHERE source_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS pdf_attachments (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    manuscript_id INTEGER NOT NULL REFERENCES manuscripts(id) ON DELETE CASCADE,
    file_name     TEXT    NOT NULL,
    bytes         BLOB    NOT NULL,
    added_at      TEXT    NOT NULL,
    sort_order    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_pdf_attachments_manuscript ON pdf_attachments(manuscript_id);
"#;

/// schema 版本 3：稿件版本链 + 全局配置版本链。两份快照都是不可变检查点，
/// 线性编号；删除稿件时版本随外键级联清除。
const DDL_V3: &str = r#"
CREATE TABLE IF NOT EXISTS manuscript_versions (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    manuscript_id    INTEGER NOT NULL REFERENCES manuscripts(id) ON DELETE CASCADE,
    version_number   INTEGER NOT NULL,
    name             TEXT    NOT NULL,
    comment          TEXT    NOT NULL DEFAULT '',
    snapshot_json    TEXT    NOT NULL,
    content_markdown TEXT    NOT NULL,
    notes            TEXT    NOT NULL DEFAULT '',
    title            TEXT    NOT NULL DEFAULT '',
    doc_number       TEXT    NOT NULL DEFAULT '',
    doc_date         TEXT    NOT NULL DEFAULT '',
    created_at       TEXT    NOT NULL,
    UNIQUE (manuscript_id, version_number)
);
CREATE INDEX IF NOT EXISTS idx_manuscript_versions_manuscript
    ON manuscript_versions(manuscript_id, version_number);

CREATE TABLE IF NOT EXISTS config_versions (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    version_number INTEGER NOT NULL,
    name           TEXT    NOT NULL,
    comment        TEXT    NOT NULL DEFAULT '',
    config_json    TEXT    NOT NULL,
    created_at     TEXT    NOT NULL,
    UNIQUE (version_number)
);
"#;

/// schema 版本 4：上次退出时打开着的标签，用于下次启动恢复现场。
/// 只记标签的身份，内容照常从 manuscripts / 配置里读。
const DDL_V4: &str = r#"
CREATE TABLE IF NOT EXISTS open_tabs (
    ord           INTEGER PRIMARY KEY,
    kind          TEXT    NOT NULL,
    manuscript_id INTEGER,
    page          TEXT,
    is_active     INTEGER NOT NULL DEFAULT 0
);
"#;

/// schema 版本 5：知识库。独立于稿件库保存副本，按块建向量与全文索引，
/// 供 RAG 检索增强起草。FTS5 采用 external-content 模式：只索引 jieba
/// 预分词后的 tokens（unicode61 会把整段中文当成一个词，必须先分词），
/// 由 ai/ad/au 三个触发器保持与 knowledge_chunks 同步。
#[cfg(feature = "ai-workbench")]
pub(crate) const DDL_V5: &str = r#"
CREATE TABLE IF NOT EXISTS knowledge_docs (
    id                   INTEGER PRIMARY KEY AUTOINCREMENT,
    -- 'markdown' = 外部 md 文件；'manuscript' = 从稿件库勾选
    source               TEXT    NOT NULL,
    -- source='manuscript' 时记稿件库 id，仅用于展示与去重，不做外键（稿件可删）
    source_manuscript_id INTEGER,
    source_path          TEXT    NOT NULL DEFAULT '',
    kind                 TEXT    NOT NULL DEFAULT 'PlainDocument',
    title                TEXT    NOT NULL DEFAULT '',
    content_markdown     TEXT    NOT NULL DEFAULT '',
    -- 正文归一化后的哈希，用于**跨来源**去重：同一篇内容既从稿件库导入、
    -- 又从 md 文件导入时，按 source 各自去重是拦不住的，会整篇重复入库
    content_hash         TEXT    NOT NULL DEFAULT '',
    chunk_count          INTEGER NOT NULL DEFAULT 0,
    -- 嵌入所用模型名；换模型后重建索引时据此判断是否需要重算
    embed_model          TEXT    NOT NULL DEFAULT '',
    created_at           TEXT    NOT NULL,
    updated_at           TEXT    NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_knowledge_docs_kind   ON knowledge_docs(kind);
CREATE INDEX IF NOT EXISTS idx_knowledge_docs_source ON knowledge_docs(source, source_manuscript_id)
    WHERE source_manuscript_id IS NOT NULL;
-- 外部材料按来源路径查重，批量导入时避免对已导入正文反复全表扫描。
CREATE INDEX IF NOT EXISTS idx_knowledge_docs_path ON knowledge_docs(source, source_path);
-- 注意：content_hash 的索引不放这里。老库的 knowledge_docs 已经存在（IF NOT
-- EXISTS 不会补列），此处引用该列会报 no such column，统一交给
-- ensure_knowledge_schema 在补列之后建。

CREATE TABLE IF NOT EXISTS knowledge_chunks (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    doc_id     INTEGER NOT NULL REFERENCES knowledge_docs(id) ON DELETE CASCADE,
    ord        INTEGER NOT NULL,
    -- 块所在小节的标题链，如“正文 / 一、工作背景”；用于注入时标注出处
    section    TEXT    NOT NULL DEFAULT '',
    text       TEXT    NOT NULL,
    -- 块文本的 jieba 分词结果（空格分隔），仅供 FTS5 索引用，不用于展示
    tokens     TEXT    NOT NULL DEFAULT '',
    -- 原始向量，小端 f32 字节流（rag::vector::encode/decode），未嵌入时为 NULL
    embedding  BLOB,
    dims       INTEGER NOT NULL DEFAULT 0,
    UNIQUE (doc_id, ord)
);
CREATE INDEX IF NOT EXISTS idx_knowledge_chunks_doc ON knowledge_chunks(doc_id);

CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_chunks_fts USING fts5(
    tokens,
    content='knowledge_chunks',
    content_rowid='id',
    tokenize='unicode61'
);

CREATE TRIGGER IF NOT EXISTS knowledge_chunks_ai AFTER INSERT ON knowledge_chunks BEGIN
    INSERT INTO knowledge_chunks_fts(rowid, tokens) VALUES (new.id, new.tokens);
END;
CREATE TRIGGER IF NOT EXISTS knowledge_chunks_ad AFTER DELETE ON knowledge_chunks BEGIN
    INSERT INTO knowledge_chunks_fts(knowledge_chunks_fts, rowid, tokens)
        VALUES('delete', old.id, old.tokens);
END;
CREATE TRIGGER IF NOT EXISTS knowledge_chunks_au AFTER UPDATE ON knowledge_chunks BEGIN
    INSERT INTO knowledge_chunks_fts(knowledge_chunks_fts, rowid, tokens)
        VALUES('delete', old.id, old.tokens);
    INSERT INTO knowledge_chunks_fts(rowid, tokens) VALUES (new.id, new.tokens);
END;

-- 独立的整篇文字索引。不依赖向量切块，向量重建也不会替换它。
CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_local_fts USING fts5(tokens, tokenize='unicode61');
CREATE TRIGGER IF NOT EXISTS knowledge_docs_local_ad AFTER DELETE ON knowledge_docs BEGIN
    DELETE FROM knowledge_local_fts WHERE rowid = old.id;
END;
CREATE TRIGGER IF NOT EXISTS knowledge_docs_local_au AFTER UPDATE OF title, content_markdown ON knowledge_docs
WHEN old.title != new.title OR old.content_markdown != new.content_markdown BEGIN
    DELETE FROM knowledge_local_fts WHERE rowid = old.id;
END;
"#;

/// 幂等地建齐/补齐知识库表。`ManuscriptStore` 与 `KnowledgeStore` 各自打开
/// 同一个库文件时都调它，谁先到谁建。
///
/// `DDL_V5` 里的 `CREATE TABLE IF NOT EXISTS` 对**已存在**的旧表只会跳过、
/// 不会补列，所以后加的列必须单独探测再 `ALTER`——DDL 里直接引用新列会在
/// 老库上报 `no such column`。
#[cfg(feature = "ai-workbench")]
pub(crate) fn ensure_knowledge_schema(conn: &Connection) -> rusqlite::Result<()> {
    use crate::platform::db::column_exists;
    crate::platform::db::with_transaction(conn, |conn| {
        conn.execute_batch(DDL_V5)?;
        if !column_exists(conn, "knowledge_docs", "content_hash")? {
            conn.execute_batch(
                "ALTER TABLE knowledge_docs ADD COLUMN content_hash TEXT NOT NULL DEFAULT ''",
            )?;
        }
        // 用户手动改过的标题不再被导入标题修正覆盖。
        if !column_exists(conn, "knowledge_docs", "title_manual")? {
            conn.execute_batch(
                "ALTER TABLE knowledge_docs ADD COLUMN title_manual INTEGER NOT NULL DEFAULT 0",
            )?;
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_knowledge_docs_hash ON knowledge_docs(content_hash)",
        )?;
        Ok(())
    })
}

/// 知识库建表的快速入口：版本已达标时只读 `schema_meta`，不再执行 DDL。
#[cfg(feature = "ai-workbench")]
pub(crate) fn ensure_knowledge_schema_fast(conn: &Connection) -> Result<()> {
    crate::platform::db::ensure_module_schema(conn, "knowledge", KNOWLEDGE_SCHEMA_VERSION, |conn| {
        ensure_knowledge_schema(conn).map_err(Into::into)
    })
}

/// 上次退出时的一格标签。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenTab {
    /// 稿件库里的一篇稿子。
    Manuscript(i64),
    /// 一个常驻页面，名称由调用方自己解释。
    Page(String),
    /// 工作计划标签页：值为稿件壳 id（路线图 / 周工作计划）。
    Plan(i64),
}

/// 列表行：只取列表/过滤需要的轻量字段。
#[derive(Debug, Clone)]
pub struct ManuscriptRow {
    pub id: i64,
    pub title: String,
    pub kind: TemplateKind,
    pub status: ManuscriptStatus,
    /// 密级来自稿件快照；空串表示不标注密级。
    pub security_level: String,
    pub doc_number: String,
    pub doc_date: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
}

/// 完整稿件：详情页与导出/导入用。
#[derive(Debug, Clone)]
pub struct ManuscriptRecord {
    pub id: i64,
    pub snapshot: DraftInput,
    pub content_markdown: String,
    pub notes: String,
    pub title: String,
    pub kind: TemplateKind,
    pub status: ManuscriptStatus,
    pub doc_number: String,
    pub doc_date: String,
    pub source_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
    pub pdfs: Vec<PdfAttachment>,
}

/// 稿件下的 PDF 附件（扫描盖章件等）。
#[derive(Debug, Clone)]
pub struct PdfAttachment {
    pub id: i64,
    pub file_name: String,
    pub bytes: Vec<u8>,
    pub added_at: String,
}

/// 稿件版本列表行：版本历史列表展示用。
#[derive(Debug, Clone)]
pub struct VersionRow {
    pub version_number: i64,
    pub name: String,
    pub comment: String,
    pub title: String,
    pub doc_number: String,
    pub doc_date: String,
    pub created_at: String,
    pub is_latest: bool,
}

/// 稿件版本完整记录：载入编辑 / 对照时整体还原。
#[derive(Debug, Clone)]
pub struct VersionRecord {
    pub version_number: i64,
    pub name: String,
    pub comment: String,
    pub snapshot: DraftInput,
    pub content_markdown: String,
    pub notes: String,
    pub created_at: String,
}

/// 配置版本列表行。
#[derive(Debug, Clone)]
pub struct ConfigVersionRow {
    pub version_number: i64,
    pub name: String,
    pub comment: String,
    pub created_at: String,
    pub is_latest: bool,
}

#[derive(Debug, Clone, Default)]
pub struct NewManuscript {
    pub snapshot: DraftInput,
    pub content_markdown: String,
    pub notes: String,
    pub status: ManuscriptStatus,
    /// 导入时保留的原始时间戳；为 None 时取当前时间。普通保存不填。
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ManuscriptUpdate {
    pub snapshot: DraftInput,
    pub content_markdown: String,
    pub notes: String,
}

/// 列表与导出的过滤条件。空值 = 不过滤。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ManuscriptFilter {
    /// 匹配 标题 / 文号 / 备注。
    pub keyword: String,
    pub status: Option<ManuscriptStatus>,
    pub kind: Option<TemplateKind>,
    /// 成文日期范围，YYYY-MM-DD，空 = 不限。
    pub date_from: String,
    pub date_to: String,
}

/// 引用面板加载来源用的轻量投影（一次联表取活稿与最新提交版）。
pub(crate) struct CitationSourceRow {
    pub id: i64,
    pub status: ManuscriptStatus,
    pub snapshot_json: String,
    pub content_markdown: String,
    pub latest_revision: Option<i64>,
    pub version_number: Option<i64>,
    pub version_snapshot_json: Option<String>,
    pub version_content_markdown: Option<String>,
}

type VersionListCache = std::cell::RefCell<((u64, u64), HashMap<i64, Vec<VersionRow>>)>;

/// 不可变版本与版本列表的查询缓存（配合 `total_changes` 与 `PRAGMA data_version` 失效）。
#[derive(Default)]
struct VersionCaches {
    records: std::cell::RefCell<HashMap<(i64, i64), std::sync::Arc<VersionRecord>>>,
    config_records: std::cell::RefCell<HashMap<i64, std::sync::Arc<AppConfig>>>,
    /// 键为构建时的 `(total_changes, PRAGMA data_version)`，本连接或其它连接有写入即失效重查。
    lists: VersionListCache,
    config_lists: std::cell::RefCell<Option<(u64, Vec<ConfigVersionRow>)>>,
}

pub struct ManuscriptStore {
    conn: Connection,
    /// 磁盘库路径；内存库为 `None`，需要另开连接的后台检索据此决定能否并行。
    source_path: Option<std::path::PathBuf>,
    /// `manuscript_versions` / `config_versions` 只追加新版本号（全库无 UPDATE / DELETE），
    /// 缓存免去版本对照页每帧重读 SQL 并反序列化 JSON；上限满时整体清空重建。
    version_caches: VersionCaches,
}

impl ManuscriptStore {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_options(path, &crate::platform::db::DbOpenOptions::read_write())
    }

    pub(crate) fn open_with_options(
        path: &Path,
        options: &crate::platform::db::DbOpenOptions,
    ) -> Result<Self> {
        let conn = crate::platform::db::open_connection(path, options)?;
        let mut store = Self {
            conn,
            source_path: (path != Path::new(":memory:")).then(|| path.to_path_buf()),
            version_caches: VersionCaches::default(),
        };
        store.migrate()?;
        Ok(store)
    }

    /// 界面线程持有的库连接：写锁最多等 300ms，绝不睡满默认的 10 秒 busy_timeout。
    /// 遇到后台批量写入短暂占锁时快速报错，由调用方延后重试或交给用户重按。
    pub(crate) fn open_ui(path: &Path) -> Result<Self> {
        Self::open_with_options(
            path,
            &crate::platform::db::DbOpenOptions {
                busy_timeout_ms: 300,
                ..crate::platform::db::DbOpenOptions::read_write()
            },
        )
    }

    /// 后台自动保存 worker 专用连接：写锁等待容忍到 1.5 秒，避免与界面显式保存短暂交错时丢轮次。
    pub(crate) fn open_autosave(path: &Path) -> Result<Self> {
        Self::open_with_options(
            path,
            &crate::platform::db::DbOpenOptions {
                busy_timeout_ms: 1_500,
                ..crate::platform::db::DbOpenOptions::read_write()
            },
        )
    }

    /// 磁盘库路径；内存库返回 `None`。后台只读查询可据此另开连接。
    pub(crate) fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    /// 后台纯只读检索专用：按统一参数只读打开并设置当前槽位密钥，不跑迁移或重建台账。
    pub(crate) fn open_readonly_for_search(path: &Path) -> Result<Self> {
        let conn = crate::platform::db::open_connection(
            path,
            &crate::platform::db::DbOpenOptions::read_only(),
        )?;
        Ok(Self {
            conn,
            source_path: Some(path.to_path_buf()),
            version_caches: VersionCaches::default(),
        })
    }

    /// 资源对象：把一份内容写到逻辑引用下。调用方若已开 SAVEPOINT/事务，
    /// 对象与别名会跟着一起提交或回滚（稿件包导入走这条路）。
    pub(crate) fn put_resource(
        &self,
        logical: &str,
        original_name: &str,
        bytes: &[u8],
    ) -> Result<()> {
        crate::resources::put_with(&self.conn, logical, original_name, None, bytes)
    }

    /// 资源对象：这条逻辑引用当前指向的内容校验值（没有别名返回 `None`）。
    pub(crate) fn resource_sha256(&self, logical: &str) -> Result<Option<String>> {
        Ok(crate::resources::meta_with(&self.conn, logical)?.map(|meta| meta.sha256))
    }

    /// 资源对象：读取逻辑引用指向的内容（测试断言用）。
    #[cfg(test)]
    pub(crate) fn resource_bytes(&self, logical: &str) -> Result<Option<Vec<u8>>> {
        crate::resources::get_with(&self.conn, logical)
    }

    /// 资源对象：删除一条逻辑引用；对象本身由孤儿回收处理。
    pub(crate) fn remove_resource_alias(&self, logical: &str) -> Result<()> {
        crate::resources::remove_alias_with(&self.conn, logical)
    }

    /// 资源对象：回收没有引用指向的对象，返回删除的对象数。
    pub(crate) fn gc_resources(&self) -> Result<usize> {
        crate::resources::gc_objects_with(&self.conn)
    }

    fn migrate(&mut self) -> Result<()> {
        // 正常打开只做只读版本判断：标记已达标就直接返回，不重放 DDL/补列、
        // 不开写事务，减少后台高频开库时的 CPU 与锁争用。
        let expected = manuscript_schema_expectations();
        if crate::platform::db::schema_versions_current(&self.conn, &expected)? {
            return Ok(());
        }
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        // 各版本档位独立事务提交，失败回滚不留半截 DDL，user_version 不前进。
        if version < 1 {
            crate::platform::db::with_transaction(&self.conn, |conn| -> Result<()> {
                conn.execute_batch(DDL_V1)?;
                conn.execute_batch("PRAGMA user_version = 1")?;
                Ok(())
            })?;
        }
        // v2：取消“新建”状态，历史“新建”一律升为草稿。
        if version < 2 {
            crate::platform::db::with_transaction(&self.conn, |conn| -> Result<()> {
                conn.execute_batch("UPDATE manuscripts SET status='Draft' WHERE status='New'")?;
                conn.execute_batch("PRAGMA user_version = 2")?;
                Ok(())
            })?;
        }
        // v3：稿件版本链与全局配置版本链。
        if version < 3 {
            crate::platform::db::with_transaction(&self.conn, |conn| -> Result<()> {
                conn.execute_batch(DDL_V3)?;
                conn.execute_batch("PRAGMA user_version = 3")?;
                Ok(())
            })?;
        }
        // v4：记住上次打开的标签。
        if version < 4 {
            crate::platform::db::with_transaction(&self.conn, |conn| -> Result<()> {
                conn.execute_batch(DDL_V4)?;
                conn.execute_batch("PRAGMA user_version = 4")?;
                Ok(())
            })?;
        }
        // v5：知识库文档/块/全文索引。建表与补列都幂等，v5 之后的知识库
        // 列变更统一走 ensure_knowledge_schema，不再单开 user_version 档位。
        crate::platform::db::with_transaction(&self.conn, |conn| -> Result<()> {
            #[cfg(feature = "ai-workbench")]
            ensure_knowledge_schema(conn)?;
            if version < 5 {
                conn.execute_batch("PRAGMA user_version = 5")?;
            }
            Ok(())
        })?;
        // v6：公文词表（词条 / 扫描记账 / 来源级词频明细）。同样幂等建表，
        // 与知识库一致地交给 ensure_lexicon_schema，不再单开档位。
        crate::platform::db::with_transaction(&self.conn, |conn| -> Result<()> {
            crate::lexicon::ensure_lexicon_schema(conn)?;
            if version < 6 {
                conn.execute_batch("PRAGMA user_version = 6")?;
            }
            Ok(())
        })?;
        // 非版本化的幂等建表/补列统一包进一个事务；失败整批回滚。
        crate::platform::db::with_transaction(&self.conn, |conn| -> Result<()> {
            // 起草页候选区：同样幂等建表，不单开档位。
            candidates::ensure_schema(conn)?;
            // AI 侧栏会话：同样幂等建表，不单开档位。
            #[cfg(feature = "ai-workbench")]
            ai_sessions::ensure_schema(conn)?;
            // 公文登记簿：同样幂等建表，不单开档位。
            registry::ensure_schema(conn)?;
            // 正文检索索引：同样幂等建表，不单开档位。
            search::ensure_schema(conn)?;
            // 发文字号台账：同样幂等建表，不单开档位。
            ledger::ensure_schema(conn)?;
            disposal::ensure_schema(conn)?;
            // 送批材料：同样幂等建表，不单开档位。
            send_package::ensure_schema(conn)?;
            print_trace::ensure_schema(conn)?;
            // 资源对象（图片/PDF 插图/图表缓存）与稿件同库；幂等建表，不单开档位。
            crate::resources::ensure_schema(conn)?;
            // 维基知识库（框架/页面/版本/链接/资料引用）：同样幂等建表。
            #[cfg(feature = "ai-workbench")]
            crate::wiki::ensure_schema(conn)?;
            // 文档类型：普通公文 / 路线图 / 周工作计划。旧库补列，默认全部是普通公文。
            if !crate::platform::db::column_exists(conn, "manuscripts", "document_type")? {
                conn.execute_batch(
                    "ALTER TABLE manuscripts ADD COLUMN document_type TEXT NOT NULL DEFAULT 'manuscript'",
                )?;
            }
            // 旧包或旧版本可能写入了无法识别的类型，导致稿件既不在公文列表也不在计划里；
            // 统一收敛回普通公文，避免数据在界面上消失。
            conn.execute_batch(
                "UPDATE manuscripts SET document_type='manuscript'
                 WHERE document_type NOT IN ('manuscript','roadmap','weekly')",
            )?;
            Ok(())
        })?;
        // 旧库升级时补全发文字号自动台账，供按机关代字/年度取最高流水号走索引。
        // 用户改过的占号/废号状态与备注由 sync_issue_register 原样保留。
        self.sync_issue_register()?;
        // sync::migrate 内部自己开 conn.transaction()，必须留在上述事务之外调用。
        sync::migrate(&mut self.conn)?;
        // 全部子模块都成功后才写版本标记；中途失败下次仍会重跑幂等迁移。
        crate::platform::db::mark_schema_versions(&self.conn, &expected)?;
        Ok(())
    }

    /// 覆盖记录当前打开的标签。整表重写：标签不多，增量维护不划算。
    pub fn save_open_tabs(&mut self, tabs: &[OpenTab], active: usize) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM open_tabs", [])?;
        for (ord, tab) in tabs.iter().enumerate() {
            let is_active = i64::from(ord == active);
            match tab {
                OpenTab::Manuscript(id) => tx.execute(
                    "INSERT INTO open_tabs (ord, kind, manuscript_id, page, is_active)
                     VALUES (?1, 'doc', ?2, NULL, ?3)",
                    params![ord as i64, id, is_active],
                )?,
                OpenTab::Page(name) => tx.execute(
                    "INSERT INTO open_tabs (ord, kind, manuscript_id, page, is_active)
                     VALUES (?1, 'page', NULL, ?2, ?3)",
                    params![ord as i64, name, is_active],
                )?,
                OpenTab::Plan(id) => tx.execute(
                    "INSERT INTO open_tabs (ord, kind, manuscript_id, page, is_active)
                     VALUES (?1, 'plan', ?2, NULL, ?3)",
                    params![ord as i64, id, is_active],
                )?,
            };
        }
        tx.commit()?;
        Ok(())
    }

    /// 读回上次的标签与当时选中的那一格。稿件已被删除的行由调用方跳过。
    pub fn load_open_tabs(&mut self) -> Result<(Vec<OpenTab>, usize)> {
        let mut stmt = self
            .conn
            .prepare("SELECT kind, manuscript_id, page, is_active FROM open_tabs ORDER BY ord")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut tabs = Vec::new();
        let mut active = 0;
        for row in rows {
            let (kind, manuscript_id, page, is_active) = row?;
            let tab = match (kind.as_str(), manuscript_id, page) {
                ("doc", Some(id), _) => OpenTab::Manuscript(id),
                ("page", _, Some(name)) => OpenTab::Page(name),
                ("plan", Some(id), _) => OpenTab::Plan(id),
                _ => continue,
            };
            if is_active != 0 {
                active = tabs.len();
            }
            tabs.push(tab);
        }
        Ok((tabs, active))
    }

    /// 由 snapshot + 正文派生标题/文种/文号/成文日期。新建记录，返回新 id。
    pub fn create(&mut self, new: &NewManuscript, source_id: Option<i64>) -> Result<i64> {
        let snapshot_json = serde_json::to_string(&new.snapshot).context("序列化稿件快照失败")?;
        let title = document_title(&new.snapshot, &new.content_markdown);
        let doc_number = new.snapshot.profile.document_number.trim().to_string();
        let doc_date = new.snapshot.date.trim().to_string();
        let doc_date_iso = parse_doc_date_iso(&doc_date);
        let now = Local::now().to_rfc3339();
        // “新建”是历史遗留状态：任何新建一律直接落为草稿。
        let status = if new.status == ManuscriptStatus::New {
            ManuscriptStatus::Draft
        } else {
            new.status
        };
        // 导入时保留源库时间；普通保存按状态补 published_at/archived_at。
        let created_at = new.created_at.clone().unwrap_or_else(|| now.clone());
        let updated_at = new.updated_at.clone().unwrap_or_else(|| now.clone());
        let published_at = new
            .published_at
            .clone()
            .or_else(|| (status == ManuscriptStatus::Published).then(|| now.clone()));
        let archived_at = new
            .archived_at
            .clone()
            .or_else(|| (status == ManuscriptStatus::Archived).then(|| now.clone()));
        let document_uuid = uuid::Uuid::new_v4().to_string();
        // jieba/bigram 分词放在写事务外，缩短持写锁时间。
        let tokens = crate::platform::search::index_text(&title, &new.content_markdown);
        crate::platform::db::with_immediate_transaction(&self.conn, |conn| -> Result<i64> {
            conn.execute(
                "INSERT INTO manuscripts (snapshot_json, content_markdown, notes, title, kind, status, doc_number, doc_date, doc_date_iso, source_id, created_at, updated_at, published_at, archived_at, document_uuid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    snapshot_json,
                    new.content_markdown,
                    new.notes,
                    title,
                    kind_to_str(new.snapshot.kind),
                    status_to_str(status),
                    doc_number,
                    doc_date,
                    doc_date_iso,
                    source_id,
                    created_at,
                    updated_at,
                    published_at,
                    archived_at,
                    document_uuid,
                ],
            )?;
            let id = conn.last_insert_rowid();
            search::index_row_tokens(conn, id, &tokens)?;
            ledger::upsert_auto(
                conn,
                id,
                &title,
                &new.snapshot,
                status,
                None,
                &Local::now().to_rfc3339(),
            )?;
            Ok(id)
        })
    }

    /// 更新快照/正文/备注。归档稿件拒绝；历史遗留的“新建”记录在首次修改时兜底提升为草稿。
    pub fn update(&mut self, id: i64, upd: &ManuscriptUpdate) -> Result<()> {
        let title = document_title(&upd.snapshot, &upd.content_markdown);
        let tokens = crate::platform::search::index_text(&title, &upd.content_markdown);
        self.update_inner(id, upd, &title, &tokens, None)?;
        Ok(())
    }

    /// 自动保存专用条件更新（CAS）：主线程派发前只读 `updated_at`，worker 在 `BEGIN IMMEDIATE`
    /// 写锁内比对，若期间已有显式保存、版本回退、同步合并等其它写入改过库（`updated_at` 变了），
    /// 或稿件已转发布/归档/被删除，则返回 `Ok(false)` 不覆盖，交由下一轮按新状态再存。
    /// 事务内只写预分词好的 FTS 索引与台账，单事务提交保证正文、索引、台账一致。
    pub(crate) fn update_autosave_cas(
        &mut self,
        id: i64,
        upd: &ManuscriptUpdate,
        expected_updated_at: &str,
    ) -> Result<bool> {
        let title = document_title(&upd.snapshot, &upd.content_markdown);
        let tokens = crate::platform::search::index_text(&title, &upd.content_markdown);
        self.update_inner(id, upd, &title, &tokens, Some(expected_updated_at))
    }

    /// 主线程派发自动保存前的轻量预检：按主键一次取出 `(状态, updated_at, 备注)`，
    /// 不读快照 JSON 与正文 BLOB。
    pub(crate) fn autosave_row_info(
        &self,
        id: i64,
    ) -> Result<Option<(ManuscriptStatus, String, String)>> {
        let row: Option<(String, String, String)> = self
            .conn
            .query_row(
                "SELECT status, updated_at, COALESCE(notes, '') FROM manuscripts WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        Ok(row.and_then(|(status, updated_at, notes)| {
            str_to_status(&status).map(|status| (status, updated_at, notes))
        }))
    }

    fn update_inner(
        &mut self,
        id: i64,
        upd: &ManuscriptUpdate,
        title: &str,
        tokens: &str,
        expected_updated_at: Option<&str>,
    ) -> Result<bool> {
        let snapshot_json = serde_json::to_string(&upd.snapshot).context("序列化稿件快照失败")?;
        let doc_number = upd.snapshot.profile.document_number.trim().to_string();
        let doc_date = upd.snapshot.date.trim().to_string();
        let doc_date_iso = parse_doc_date_iso(&doc_date);
        let now = Local::now().to_rfc3339();
        crate::platform::db::with_immediate_transaction(&self.conn, |conn| -> Result<bool> {
            let row: Option<(String, String, String)> = conn
                .query_row(
                    "SELECT status, updated_at, document_type FROM manuscripts WHERE id=?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((status_raw, current_updated_at, document_type)) = row else {
                return match expected_updated_at {
                    Some(_) => Ok(false),
                    None => bail!("稿件不存在"),
                };
            };
            let current = str_to_status(&status_raw).context("未知稿件状态")?;
            if let Some(expected) = expected_updated_at {
                if current_updated_at != expected
                    || matches!(
                        current,
                        ManuscriptStatus::Archived | ManuscriptStatus::Published
                    )
                {
                    return Ok(false);
                }
            } else if current == ManuscriptStatus::Archived {
                bail!("归档稿件不可修改");
            }
            let status = if current == ManuscriptStatus::New {
                ManuscriptStatus::Draft
            } else {
                current
            };
            let changed = conn.execute(
                "UPDATE manuscripts SET snapshot_json=?1, content_markdown=?2, notes=?3, title=?4, kind=?5, status=?6, doc_number=?7, doc_date=?8, doc_date_iso=?9, updated_at=?10 WHERE id=?11",
                params![
                    snapshot_json,
                    upd.content_markdown,
                    upd.notes,
                    title,
                    kind_to_str(upd.snapshot.kind),
                    status_to_str(status),
                    doc_number,
                    doc_date,
                    doc_date_iso,
                    now,
                    id,
                ],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            // 路线图 / 周工作台账的计划壳不进正文索引与发文台账。
            if document_type == "manuscript" {
                search::index_row_tokens(conn, id, tokens)?;
                ledger::upsert_auto(
                    conn,
                    id,
                    title,
                    &upd.snapshot,
                    status,
                    None,
                    &Local::now().to_rfc3339(),
                )?;
            }
            Ok(true)
        })
    }

    /// 在同一事务内先更新活稿快照/正文再提交一个新版本，且仅允许 `New`/`Draft` 状态稿件。
    ///
    /// 已发布（Published）与已归档（Archived）稿件一律拒绝；任一步失败通过外层 SAVEPOINT
    /// 整体回滚，不会出现「活稿已被改写但版本没落上」的半截写入（版本提交内部的
    /// `SAVEPOINT commit_version` 作为嵌套保存点在外层事务里正常工作）。
    pub fn update_and_commit_version(
        &mut self,
        id: i64,
        upd: &ManuscriptUpdate,
        name: &str,
        comment: &str,
    ) -> Result<VersionRow> {
        self.conn
            .execute_batch("SAVEPOINT gw_update_commit_version")?;
        let run = (|| -> Result<VersionRow> {
            let status = self.status_of(id)?.context("稿件不存在，无法提交版本")?;
            if !matches!(status, ManuscriptStatus::New | ManuscriptStatus::Draft) {
                bail!("已发布或归档稿件的版本为只读；已发布稿件请先退回草稿");
            }
            self.update(id, upd)?;
            self.commit_manuscript_version(
                id,
                name,
                comment,
                &upd.snapshot,
                &upd.content_markdown,
                &upd.notes,
            )
        })();
        match run {
            Ok(row) => {
                if let Err(error) = self.conn.execute_batch("RELEASE gw_update_commit_version") {
                    return Err(error.into());
                }
                Ok(row)
            }
            Err(error) => {
                self.conn.execute_batch(
                    "ROLLBACK TO gw_update_commit_version; RELEASE gw_update_commit_version",
                )?;
                Err(error)
            }
        }
    }

    /// 状态流转。校验 `can_transition`；归档行拒绝任何改动；记录 published_at/archived_at。
    pub fn set_status(&mut self, id: i64, target: ManuscriptStatus) -> Result<()> {
        let current = self.status_of(id)?.context("稿件不存在")?;
        if current == ManuscriptStatus::Archived {
            bail!("归档稿件不可修改");
        }
        if !current.can_transition(target) {
            bail!("不允许从{}转为{}", current.label(), target.label());
        }
        let now = Local::now().to_rfc3339();
        let published_at = (target == ManuscriptStatus::Published).then(|| now.clone());
        let archived_at = (target == ManuscriptStatus::Archived).then(|| now.clone());
        // 用 SAVEPOINT 而不是 transaction：归档/同步会把 set_status 包在自己的
        // 事务或 savepoint 里，嵌套 transaction 会直接报错；savepoint 可以嵌套，
        // 外层回滚时台账状态也跟着回滚。
        self.conn.execute_batch("SAVEPOINT manuscript_status")?;
        let result = (|| -> Result<()> {
            self.conn.execute(
                "UPDATE manuscripts SET status=?1, published_at=?2, archived_at=?3, updated_at=?4 WHERE id=?5",
                params![status_to_str(target), published_at, archived_at, now, id],
            )?;
            if matches!(
                target,
                ManuscriptStatus::Published | ManuscriptStatus::Archived
            ) {
                ledger::mark_used(&self.conn, id, &now)?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.conn.execute_batch("RELEASE manuscript_status")?;
                Ok(())
            }
            Err(error) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO manuscript_status; RELEASE manuscript_status");
                Err(error)
            }
        }
    }

    /// 删除稿件（连同附件级联）。归档行拒绝删除；被已归档呈批件用作送批材料的也拒绝，
    /// 被其他呈批件用作送批材料的连同关联一起删除。
    /// 删除后清理仅被该稿件引用的孤儿图片文件（见 `purge_orphan_images`）。
    ///
    /// 界面走 [`Self::delete_preserving_live`]；这里保留给不涉及打开标签的调用与测试。
    #[cfg(test)]
    pub fn delete(&mut self, id: i64) -> Result<()> {
        self.delete_preserving_live(id, &[])
    }

    /// 删除稿件，并把界面里尚未保存的正文也当作“仍在使用图片”的证据。
    ///
    /// 未保存的新稿（例如“基于此公文新建”）在数据库里没有行，孤儿图片回收如果
    /// 只看库表，会把两边共享的图片误删。界面线程把自己的打开稿正文传进来。
    pub fn delete_preserving_live(&mut self, id: i64, live_contents: &[String]) -> Result<()> {
        let current = self.status_of(id)?.context("稿件不存在")?;
        if current == ManuscriptStatus::Archived {
            bail!("归档稿件不可删除");
        }
        // 只取正文用于删除后的孤儿图片清理：刻意不解码快照，免得一份读不出来的
        // 快照（例如旧版本遇到新文种）把删除也挡在门外。历史版本里的图片也算
        // 被这篇稿件使用过，否则删除后别名会一直留着。
        let mut deleted = self.version_contents_of(id)?;
        if let Some(content) = self.content_of(id)? {
            deleted.push(content);
        }
        let tx = self.conn.transaction()?;
        Self::delete_row_on(&tx, id)?;
        tx.commit()?;
        self.purge_orphan_images(&deleted, live_contents);
        Ok(())
    }

    /// 在给定事务内执行单篇稿件的壳删除：送批材料解绑、`manuscripts` 行删除、
    /// FTS 与发文台账清理。不接收 `self`，避免与 `self.conn.transaction()` 的可变借用冲突；
    /// 调用方负责事务提交/回滚以及提交后的孤儿图片清理。
    pub(crate) fn delete_row_on(tx: &rusqlite::Transaction<'_>, id: i64) -> Result<()> {
        send_package::detach_before_delete(tx, id)?;
        tx.execute("DELETE FROM manuscripts WHERE id=?1", [id])?;
        search::remove_row(tx, id)?;
        ledger::remove_auto(tx, id)?;
        Ok(())
    }

    /// 在同一事务里先执行 `delete_plan`（删除 `wp_*` 等外部结构化表），再删除计划壳、
    /// 历史版本（外键级联）与同步记录；任一步失败整体回滚，不会出现列表消失但壳仍在、
    /// 下次同步又从壳复活的情况。提交后再尽力回收孤儿图片，清理失败不影响已提交结果。
    /// `id <= 0` 兼容尚未建壳的旧遗留计划，只执行 `delete_plan`。
    pub(crate) fn delete_plan_with<F>(&mut self, id: i64, delete_plan: F) -> Result<()>
    where
        F: FnOnce(&Connection) -> Result<()>,
    {
        if id <= 0 {
            let tx = self.conn.transaction()?;
            delete_plan(&tx)?;
            tx.commit()?;
            return Ok(());
        }
        let current = self.status_of(id)?.context("工作计划不存在")?;
        if current == ManuscriptStatus::Archived {
            bail!("已归档的工作计划不可删除");
        }
        // 事务前收集正文供提交后孤儿图片清理使用（计划 JSON 一般不会引用图片，无匹配直接跳过）。
        let mut deleted = self.version_contents_of(id)?;
        if let Some(content) = self.content_of(id)? {
            deleted.push(content);
        }
        let tx = self.conn.transaction()?;
        let result = (|| -> Result<()> {
            delete_plan(&tx)?;
            Self::delete_row_on(&tx, id)?;
            Ok(())
        })();
        match result {
            Ok(()) => tx.commit()?,
            Err(error) => {
                drop(tx);
                return Err(error);
            }
        }
        self.purge_orphan_images(&deleted, &[]);
        Ok(())
    }

    /// 清空稿件、资料库与维基库，并回收稿件资源。
    ///
    /// 这是设置页里由用户明确确认的整库清理，刻意绕过单篇删除的归档保护；
    /// 配置、配置版本、标准词库与任务助手数据不在本方法范围内。所有表在同一
    /// 事务里删除，任一步失败都不会留下清了一半的库。
    pub fn clear_all_content(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM manuscript_fts", [])?;
        tx.execute("DELETE FROM issue_register", [])?;
        #[cfg(feature = "ai-workbench")]
        {
            // wiki_fts 不是外部内容表，没有删除触发器，必须随页面一起清空。
            tx.execute("DELETE FROM wiki_fts", [])?;
            tx.execute("DELETE FROM wiki_pages", [])?;
            tx.execute("DELETE FROM wiki_nodes", [])?;
            // chunks、局部全文索引与维基资料映射均由外键或触发器清理。
            tx.execute("DELETE FROM knowledge_docs", [])?;
        }
        tx.execute("DELETE FROM manuscripts", [])?;
        tx.execute("DELETE FROM open_tabs", [])?;
        // 工作计划的结构化表单独存放，清空全部内容时一并清掉，不留下已删除计划的正文。
        for table in [
            "wp_week_entries",
            "wp_road_nodes",
            "wp_week_tasks",
            "wp_road_tasks",
            "wp_week_groups",
            "wp_road_categories",
            "wp_docs",
        ] {
            let exists: i64 = tx.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |row| row.get(0),
            )?;
            if exists > 0 {
                tx.execute(&format!("DELETE FROM {table}"), [])?;
            }
        }
        tx.execute("DELETE FROM resource_aliases", [])?;
        tx.execute("DELETE FROM resource_objects", [])?;
        tx.commit()?;
        Ok(())
    }

    /// 原子批量删除：任一稿件不存在、已归档或被已归档呈批件用作送批材料时整批不落库。
    #[cfg(test)]
    pub fn delete_many(&mut self, ids: &[i64]) -> Result<()> {
        self.delete_many_preserving_live(ids, &[])
    }

    /// 批量删除，并把界面里尚未保存的正文也当作“仍在使用图片”的证据。
    pub fn delete_many_preserving_live(
        &mut self,
        ids: &[i64],
        live_contents: &[String],
    ) -> Result<()> {
        // 事务前先收集正文：图片清理在事务提交后进行，事务失败时不会误删文件。
        // 同样不解码快照，快照读不出来也要允许删除。历史版本里的图片也收进来。
        let mut deleted = Vec::new();
        for &id in ids {
            deleted.extend(self.version_contents_of(id)?);
            if let Some(content) = self.content_of(id)? {
                deleted.push(content);
            }
        }
        let tx = self.conn.transaction()?;
        for &id in ids {
            let status = tx
                .query_row("SELECT status FROM manuscripts WHERE id=?1", [id], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
                .and_then(|value| str_to_status(&value))
                .context("稿件不存在")?;
            if status == ManuscriptStatus::Archived {
                bail!("归档稿件不可删除");
            }
            send_package::detach_before_delete(&tx, id)?;
            tx.execute("DELETE FROM manuscripts WHERE id=?1", [id])?;
            search::remove_row(&tx, id)?;
            ledger::remove_auto(&tx, id)?;
        }
        tx.commit()?;
        self.purge_orphan_images(&deleted, live_contents);
        Ok(())
    }

    /// 一篇稿件全部历史版本的正文；删除前用来找出版本里引用过的图片。
    fn version_contents_of(&self, manuscript_id: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT content_markdown FROM manuscript_versions WHERE manuscript_id=?1")?;
        let rows = stmt.query_map([manuscript_id], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 清理孤儿图片：删除稿件后，其 markdown 引用的图片若不再被任何剩余稿件
    /// （含全部历史版本）引用，则删除资源别名，并回收没有引用指向的对象。
    /// 引用比较前统一规范化（分隔符、`./` 前缀），避免手写别名被误判为不同而
    /// 漏删；`live_contents` 是界面里尚未保存的正文，也必须算作引用，否则
    /// 未保存的新稿会丢图。清理尽力而为，失败不阻断稿件删除。
    fn purge_orphan_images(&mut self, deleted_contents: &[String], live_contents: &[String]) {
        let deleted_refs: HashSet<String> = deleted_contents
            .iter()
            .flat_map(|content| crate::images::image_refs(content))
            .map(|src| crate::images::normalize_ref(&src))
            .collect();
        if deleted_refs.is_empty() {
            return;
        }
        // 只扫正文，不解码快照：任何一份快照读不出来都不该让孤儿图片清理整个作废。
        // 历史版本也一起扫：删一篇稿件不该让别的稿件的旧版本丢图。
        let mut remaining_refs = HashSet::new();
        for content in live_contents {
            remaining_refs.extend(
                crate::images::image_refs(content)
                    .into_iter()
                    .map(|src| crate::images::normalize_ref(&src)),
            );
        }
        for sql in [
            "SELECT content_markdown FROM manuscripts",
            "SELECT content_markdown FROM manuscript_versions",
        ] {
            let Ok(mut stmt) = self.conn.prepare(sql) else {
                continue;
            };
            let Ok(contents) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
                continue;
            };
            for content in contents.flatten() {
                remaining_refs.extend(
                    crate::images::image_refs(&content)
                        .into_iter()
                        .map(|src| crate::images::normalize_ref(&src)),
                );
            }
        }
        for src in deleted_refs.difference(&remaining_refs) {
            // 新数据：删资源库别名，对象由后面的孤儿回收处理。
            let _ = self.remove_resource_alias(src);
            // 还没迁移的旧文件（迁移前就删稿件的场景）。
            if let Ok(path) = crate::images::resolve(src) {
                let _ = fs::remove_file(path);
            }
        }
        let _ = self.gc_resources();
    }

    /// 在一个只读快照里执行导出准备：后台线程读库时不会被主线程的自动保存
    /// 或编辑插进来，保证一份稿件包对应同一时刻的内容。
    pub(crate) fn with_read_snapshot<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.conn.execute_batch("BEGIN DEFERRED")?;
        let result = f(self);
        match result {
            Ok(value) => {
                if let Err(error) = self.conn.execute_batch("COMMIT") {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    return Err(error.into());
                }
                Ok(value)
            }
            Err(error) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    /// 完整读取（含 PDF 附件）。
    pub fn get(&mut self, id: i64) -> Result<Option<ManuscriptRecord>> {
        self.read_record(id, true, true)
    }

    /// 稿件资料栏仅读元数据和附件清单，打开正文或附件时再读取内容。
    pub(crate) fn get_for_detail(&self, id: i64) -> Result<Option<ManuscriptRecord>> {
        self.read_record(id, false, true)
    }

    pub(crate) fn get_for_editor(&self, id: i64) -> Result<Option<ManuscriptRecord>> {
        self.read_record(id, true, false)
    }

    fn read_record(
        &self,
        id: i64,
        include_content: bool,
        attachments: bool,
    ) -> Result<Option<ManuscriptRecord>> {
        let data = self
            .conn
            .query_row(
                "SELECT snapshot_json, CASE WHEN ?2 THEN content_markdown ELSE '' END, notes, title, kind, status, doc_number, doc_date, source_id, created_at, updated_at, published_at, archived_at
                 FROM manuscripts WHERE id=?1",
                params![id, include_content],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                        row.get::<_, String>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, Option<String>>(11)?,
                        row.get::<_, Option<String>>(12)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            snapshot_json,
            content,
            notes,
            title,
            kind,
            status,
            doc_number,
            doc_date,
            source_id,
            created,
            updated,
            published_at,
            archived_at,
        )) = data
        else {
            return Ok(None);
        };
        let snapshot = serde_json::from_str(&snapshot_json).context("稿件快照数据损坏")?;
        let mut record = ManuscriptRecord {
            id,
            snapshot,
            content_markdown: content,
            notes,
            title,
            kind: str_to_kind(&kind).unwrap_or(TemplateKind::OfficialLetter),
            status: str_to_status(&status).unwrap_or(ManuscriptStatus::Draft),
            doc_number,
            doc_date,
            source_id,
            created_at: created,
            updated_at: updated,
            published_at,
            archived_at,
            pdfs: Vec::new(),
        };
        if attachments {
            record.pdfs = self.pdfs_for(id, include_content)?;
        }
        Ok(Some(record))
    }

    /// 按过滤条件列出稿件（轻量行）。
    pub fn list(&mut self, filter: &ManuscriptFilter) -> Result<Vec<ManuscriptRow>> {
        let mut sql = String::from(
            "SELECT id, title, kind, status, doc_number, doc_date, updated_at, archived_at,
             CAST(CASE
               WHEN kind = 'ResearchReport' THEN
                 CASE WHEN json_valid(snapshot_json)
                      THEN COALESCE(json_extract(snapshot_json, '$.research.security'), '')
                      ELSE '' END
               ELSE
                 CASE WHEN json_valid(snapshot_json)
                      THEN COALESCE(json_extract(snapshot_json, '$.profile.security_level'), '')
                      ELSE '' END
             END AS TEXT)
             FROM manuscripts WHERE document_type = 'manuscript'",
        );
        let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let keyword = filter.keyword.trim();
        if !keyword.is_empty() {
            sql.push_str(
                " AND instr(lower(title || ' ' || doc_number || ' ' || notes), lower(?)) > 0",
            );
            params.push(Box::new(keyword.to_lowercase()));
        }
        if let Some(status) = filter.status {
            sql.push_str(" AND status = ?");
            params.push(Box::new(status_to_str(status).to_string()));
        }
        if let Some(kind) = filter.kind {
            sql.push_str(" AND kind = ?");
            params.push(Box::new(kind_to_str(kind).to_string()));
        }
        let from = filter.date_from.trim();
        if !from.is_empty() {
            sql.push_str(" AND doc_date_iso >= ?");
            params.push(Box::new(from.to_string()));
        }
        let to = filter.date_to.trim();
        if !to.is_empty() {
            sql.push_str(" AND doc_date_iso <= ?");
            params.push(Box::new(to.to_string()));
        }
        sql.push_str(" ORDER BY updated_at DESC, id DESC");
        let mut stmt = self.conn.prepare(&sql)?;
        let mapped = stmt.query_map(
            rusqlite::params_from_iter(params.iter().map(|p| p.as_ref())),
            |row| {
                Ok(ManuscriptRow {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    kind: str_to_kind(&row.get::<_, String>(2)?)
                        .unwrap_or(TemplateKind::OfficialLetter),
                    status: str_to_status(&row.get::<_, String>(3)?)
                        .unwrap_or(ManuscriptStatus::Draft),
                    security_level: row.get(8)?,
                    doc_number: row.get(4)?,
                    doc_date: row.get(5)?,
                    updated_at: row.get(6)?,
                    archived_at: row.get(7)?,
                })
            },
        )?;
        let mut out = Vec::new();
        for row in mapped {
            out.push(row?);
        }
        Ok(out)
    }

    /// 各状态稿件数，`[新建, 草稿, 发布, 归档]`。新建恒为 0（历史遗留，创建与迁移时统一升为草稿）。
    pub fn count_by_status(&mut self) -> Result<[i64; 4]> {
        let mut counts = [0i64; 4];
        let mut stmt = self
            .conn
            .prepare("SELECT status, COUNT(*) FROM manuscripts WHERE document_type = 'manuscript' GROUP BY status")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (status, count) = row?;
            if let Some(status) = str_to_status(&status) {
                counts[status as usize] = count;
            }
        }
        Ok(counts)
    }

    /// 同一机关代字、同一发文年度已经使用过的最高函号流水号。
    /// `excluding_id` 用于编辑已有稿件时排除自身，避免把当前值当作历史上限。
    pub fn highest_letter_serial(
        &self,
        year: &str,
        department_code: &str,
        excluding_id: Option<i64>,
    ) -> Result<Option<u64>> {
        let year = year.trim();
        let department_code = department_code.trim();
        if year.is_empty() || department_code.is_empty() {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare(
            "SELECT serial FROM issue_register
             WHERE manuscript_id IS NOT NULL
               AND scheme IN ('letter', 'approval')
               AND year = ?1
               AND code = ?2
               AND manuscript_id != COALESCE(?3, -1)",
        )?;
        let rows = stmt.query_map(params![year, department_code, excluding_id], |row| {
            row.get::<_, String>(0)
        })?;
        let mut highest = None;
        for row in rows {
            let Ok(serial) = row?.trim().parse::<u64>() else {
                continue;
            };
            highest = Some(highest.map_or(serial, |current: u64| current.max(serial)));
        }
        Ok(highest)
    }

    /// 已用过的 `source_id` 集合，供导入预览判断“与本地同源”。
    #[cfg(test)]
    pub fn source_ids(&mut self) -> Result<HashSet<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT source_id FROM manuscripts WHERE source_id IS NOT NULL")?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row?);
        }
        Ok(set)
    }

    /// 为稿件追加一个 PDF 附件（任何状态下都允许）。
    ///
    /// 附件上限与稿件包内单个 PDF 一致，保证导出的包能被重新导入。
    pub fn add_pdf(&mut self, manuscript_id: i64, file_name: &str, bytes: &[u8]) -> Result<()> {
        ensure_attachment_size(bytes)?;
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM manuscripts WHERE id=?1)",
            [manuscript_id],
            |row| row.get(0),
        )?;
        if !exists {
            bail!("稿件不存在，无法添加附件");
        }
        let now = Local::now().to_rfc3339();
        let sort: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM pdf_attachments WHERE manuscript_id=?1",
            [manuscript_id],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO pdf_attachments (manuscript_id, file_name, bytes, added_at, sort_order) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![manuscript_id, file_name, bytes, now, sort],
        )?;
        self.touch_updated_at(manuscript_id, &now)?;
        Ok(())
    }

    /// 一次性追加多个附件：先校验全部大小，再在同一个事务里写入。
    /// 中途任一附件失败都不会留下半批数据。
    pub fn add_pdfs(&mut self, manuscript_id: i64, files: &[(String, Vec<u8>)]) -> Result<usize> {
        if files.is_empty() {
            return Ok(0);
        }
        let mut total = 0u64;
        for (_, bytes) in files {
            ensure_attachment_size(bytes)?;
            total = total.saturating_add(bytes.len() as u64);
        }
        if total > crate::file_limits::MAX_ATTACHMENT_TOTAL_BYTES {
            bail!(
                "本次附件合计超过 {} MB 上限",
                crate::file_limits::MAX_ATTACHMENT_TOTAL_BYTES / 1024 / 1024
            );
        }
        let tx = self.conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM manuscripts WHERE id=?1)",
            [manuscript_id],
            |row| row.get(0),
        )?;
        if !exists {
            bail!("稿件不存在，无法添加附件");
        }
        let now = Local::now().to_rfc3339();
        let first_sort: i64 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM pdf_attachments WHERE manuscript_id=?1",
            [manuscript_id],
            |row| row.get(0),
        )?;
        for (offset, (file_name, bytes)) in files.iter().enumerate() {
            tx.execute(
                "INSERT INTO pdf_attachments (manuscript_id, file_name, bytes, added_at, sort_order) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    manuscript_id,
                    file_name,
                    bytes,
                    now,
                    first_sort + offset as i64
                ],
            )?;
        }
        tx.execute(
            "UPDATE manuscripts SET updated_at=?1 WHERE id=?2",
            params![now, manuscript_id],
        )?;
        tx.commit()?;
        Ok(files.len())
    }

    /// 读取附件清单（含字节），供导入去重等需要内容校验的场景一次读齐。
    pub(crate) fn pdf_attachments(&self, manuscript_id: i64) -> Result<Vec<PdfAttachment>> {
        self.pdfs_for(manuscript_id, true)
    }

    fn touch_updated_at(&self, manuscript_id: i64, now: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE manuscripts SET updated_at=?1 WHERE id=?2",
            params![now, manuscript_id],
        )?;
        Ok(())
    }

    pub(crate) fn pdf_content(
        &self,
        manuscript_id: i64,
        id: i64,
    ) -> Result<Option<(String, Vec<u8>)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT file_name, bytes FROM pdf_attachments WHERE manuscript_id=?1 AND id=?2",
                params![manuscript_id, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// 删除一个 PDF 附件。
    pub fn remove_pdf(&mut self, attachment_id: i64) -> Result<()> {
        let manuscript_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT manuscript_id FROM pdf_attachments WHERE id=?1",
                [attachment_id],
                |row| row.get(0),
            )
            .optional()?;
        self.conn
            .execute("DELETE FROM pdf_attachments WHERE id=?1", [attachment_id])?;
        if let Some(id) = manuscript_id {
            self.touch_updated_at(id, &Local::now().to_rfc3339())?;
        }
        Ok(())
    }

    // ---- 版本链：稿件版本 ----

    /// 稿件相对最新版本是否有内容变更（提交前的预览检查）。
    /// 首个版本要求有正文或要素；之后要求与最新版不同。
    pub fn manuscript_version_changed(
        &mut self,
        manuscript_id: i64,
        snapshot: &DraftInput,
        content_markdown: &str,
        notes: &str,
    ) -> Result<bool> {
        let snapshot_json = serde_json::to_string(snapshot).context("序列化稿件快照失败")?;
        if let Some((json, content, old_notes)) = self.latest_manuscript_content(manuscript_id)? {
            return Ok(json != snapshot_json || content != content_markdown || old_notes != notes);
        }
        Ok(!content_markdown.trim().is_empty() || !snapshot.title_hint.trim().is_empty())
    }

    /// 提交一个新稿件版本：内容必须相对最新版本有变更（否则报错）。返回新版本行。
    pub fn commit_manuscript_version(
        &mut self,
        manuscript_id: i64,
        name: &str,
        comment: &str,
        snapshot: &DraftInput,
        content_markdown: &str,
        notes: &str,
    ) -> Result<VersionRow> {
        let current = self
            .status_of(manuscript_id)?
            .context("稿件不存在，无法提交版本")?;
        if current == ManuscriptStatus::Archived {
            bail!("归档稿件不可提交版本");
        }
        if !self.manuscript_version_changed(manuscript_id, snapshot, content_markdown, notes)? {
            bail!("相对上一版本没有内容变更，不能提交");
        }
        let snapshot_json = serde_json::to_string(snapshot).context("序列化稿件快照失败")?;
        let title = document_title(snapshot, content_markdown);
        let doc_number = snapshot.profile.document_number.trim().to_string();
        let doc_date = snapshot.date.trim().to_string();
        let number = self
            .latest_manuscript_number(manuscript_id)?
            .map_or(1, |n| n + 1);
        let now = Local::now().to_rfc3339();
        self.conn.execute_batch("SAVEPOINT commit_version")?;
        let commit = (|| -> Result<()> {
            self.conn.execute(
                "INSERT INTO manuscript_versions (manuscript_id, version_number, name, comment, snapshot_json, content_markdown, notes, title, doc_number, doc_date, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    manuscript_id,
                    number,
                    name.trim(),
                    comment.trim(),
                    snapshot_json,
                    content_markdown,
                    notes,
                    title,
                    doc_number,
                    doc_date,
                    now,
                ],
            )?;
            self.append_visible_sync_revision(
                manuscript_id,
                &sync::VisibleRevision {
                    number,
                    name: name.trim(),
                    comment: comment.trim(),
                    snapshot,
                    markdown: content_markdown,
                    notes,
                },
            )
        })();
        if let Err(error) = commit {
            self.conn
                .execute_batch("ROLLBACK TO commit_version; RELEASE commit_version")?;
            return Err(error);
        }
        self.conn.execute_batch("RELEASE commit_version")?;
        Ok(VersionRow {
            version_number: number,
            name: name.trim().to_string(),
            comment: comment.trim().to_string(),
            title,
            doc_number,
            doc_date,
            created_at: now,
            is_latest: true,
        })
    }

    /// 列出一篇稿件的版本历史（升序，最新在最后）。
    pub fn list_manuscript_versions(&mut self, manuscript_id: i64) -> Result<Vec<VersionRow>> {
        // total_changes 只统计本连接写入；其他连接/进程提交版本时本连接的 total_changes 不变，
        // 必须结合 SQLite PRAGMA data_version 才能让跨连接缓存失效。
        let changes = (
            self.conn.total_changes(),
            self.conn
                .query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
                .unwrap_or(0) as u64,
        );
        {
            let mut cache = self.version_caches.lists.borrow_mut();
            if cache.0 != changes {
                cache.0 = changes;
                cache.1.clear();
            } else if let Some(rows) = cache.1.get(&manuscript_id) {
                return Ok(rows.clone());
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT version_number, name, comment, title, doc_number, doc_date, created_at
             FROM manuscript_versions WHERE manuscript_id=?1 ORDER BY version_number ASC",
        )?;
        let rows = stmt.query_map([manuscript_id], |row| {
            Ok(VersionRow {
                version_number: row.get(0)?,
                name: row.get(1)?,
                comment: row.get(2)?,
                title: row.get(3)?,
                doc_number: row.get(4)?,
                doc_date: row.get(5)?,
                created_at: row.get(6)?,
                is_latest: false,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        if let Some(last) = out.last_mut() {
            last.is_latest = true;
        }
        let mut cache = self.version_caches.lists.borrow_mut();
        if cache.1.len() >= 32 {
            cache.1.clear();
        }
        cache.1.insert(manuscript_id, out.clone());
        Ok(out)
    }

    /// 读取稿件某一版本（载入编辑 / 对照用）。
    pub fn get_manuscript_version(
        &mut self,
        manuscript_id: i64,
        version_number: i64,
    ) -> Result<Option<VersionRecord>> {
        if let Some(record) = self
            .version_caches
            .records
            .borrow()
            .get(&(manuscript_id, version_number))
        {
            return Ok(Some(record.as_ref().clone()));
        }
        let data = self
            .conn
            .query_row(
                "SELECT version_number, name, comment, snapshot_json, content_markdown, notes, created_at
                 FROM manuscript_versions WHERE manuscript_id=?1 AND version_number=?2",
                params![manuscript_id, version_number],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((version_number, name, comment, snapshot_json, content, notes, created_at)) = data
        else {
            return Ok(None);
        };
        let snapshot = serde_json::from_str(&snapshot_json).context("版本快照数据损坏")?;
        let record = VersionRecord {
            version_number,
            name,
            comment,
            snapshot,
            content_markdown: content,
            notes,
            created_at,
        };
        let mut cache = self.version_caches.records.borrow_mut();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(
            (manuscript_id, version_number),
            std::sync::Arc::new(record.clone()),
        );
        Ok(Some(record))
    }

    /// 读取活稿行的快照与正文（轻量，不带 PDF 附件），供起草页判断"有没有未提交修改"
    /// 与切回未提交内容使用。`get` 会连同附件 BLOB 一起读出来，这两个场景用不上。
    pub fn snapshot_of(&self, id: i64) -> Result<Option<(DraftInput, String)>> {
        let data = self
            .conn
            .query_row(
                "SELECT snapshot_json, content_markdown FROM manuscripts WHERE id=?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((snapshot_json, content)) = data else {
            return Ok(None);
        };
        let snapshot = serde_json::from_str(&snapshot_json).context("稿件快照数据损坏")?;
        Ok(Some((snapshot, content)))
    }

    /// 引用来源所需的稿件信息：流式逐行回调，避免一次性把全部活稿与版本正文收进内存。
    pub(crate) fn for_each_citation_source_row(
        &self,
        excluding_id: Option<i64>,
        visit: impl FnMut(CitationSourceRow) -> Result<bool>,
    ) -> Result<()> {
        self.visit_citation_source_rows(
            "WHERE (?1 IS NULL OR m.id != ?1) AND m.document_type='manuscript'",
            excluding_id,
            visit,
        )
    }

    /// 单篇稿件的引用来源信息（测试逐个核对来源用）。
    #[cfg(test)]
    pub(crate) fn citation_source_row(&self, id: i64) -> Result<Option<CitationSourceRow>> {
        let mut found = None;
        self.visit_citation_source_rows(
            "WHERE m.id = ?1 AND m.document_type='manuscript'",
            Some(id),
            |row| {
                found = Some(row);
                Ok(false)
            },
        )?;
        Ok(found)
    }

    fn visit_citation_source_rows(
        &self,
        clause: &str,
        param: Option<i64>,
        mut visit: impl FnMut(CitationSourceRow) -> Result<bool>,
    ) -> Result<()> {
        let sql = format!(
            "WITH latest AS (
                 SELECT manuscript_id, MAX(visible_number) AS visible_number
                 FROM sync_revisions
                 WHERE visible_number IS NOT NULL
                 GROUP BY manuscript_id
             )
             SELECT m.id, m.status, m.snapshot_json, m.content_markdown,
                    latest.visible_number, v.version_number,
                    v.snapshot_json, v.content_markdown
             FROM manuscripts m
             LEFT JOIN latest ON latest.manuscript_id = m.id
             LEFT JOIN manuscript_versions v
                    ON v.manuscript_id = m.id AND v.version_number = latest.visible_number
             {clause}
             ORDER BY m.updated_at DESC, m.id DESC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![param])?;
        while let Some(row) = rows.next()? {
            let item = CitationSourceRow {
                id: row.get(0)?,
                status: str_to_status(&row.get::<_, String>(1)?).unwrap_or(ManuscriptStatus::Draft),
                snapshot_json: row.get(2)?,
                content_markdown: row.get(3)?,
                latest_revision: row.get(4)?,
                version_number: row.get(5)?,
                version_snapshot_json: row.get(6)?,
                version_content_markdown: row.get(7)?,
            };
            if !visit(item)? {
                break;
            }
        }
        Ok(())
    }

    /// 读取稿件备注（轻量），供起草页提交版本预览使用。
    pub fn notes_of(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT notes FROM manuscripts WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?)
    }

    fn latest_manuscript_number(&self, manuscript_id: i64) -> Result<Option<i64>> {
        let number = self
            .conn
            .query_row(
                "SELECT version_number FROM manuscript_versions WHERE manuscript_id=?1 ORDER BY version_number DESC LIMIT 1",
                [manuscript_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(number)
    }

    /// 最新稿件版本的 (snapshot_json, content_markdown, notes)，供变更检查。
    /// 最新已提交版本的 `(要素 JSON, 正文, 备注)`；一版都没有时为 None。
    pub(crate) fn latest_manuscript_content(
        &self,
        manuscript_id: i64,
    ) -> Result<Option<(String, String, String)>> {
        let data = self
            .conn
            .query_row(
                "SELECT snapshot_json, content_markdown, notes FROM manuscript_versions
                 WHERE manuscript_id=?1 ORDER BY version_number DESC LIMIT 1",
                [manuscript_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(data)
    }

    // ---- 版本链：全局配置 ----

    /// 当前配置相对最新配置版本是否有变更（提交前的预览检查）。首个版本恒为可提交。
    pub fn config_version_changed(&self, config: &AppConfig) -> Result<bool> {
        let json = serde_json::to_string(config).context("序列化配置失败")?;
        Ok(match self.latest_config()? {
            Some((latest_json, _)) => latest_json != json,
            None => true,
        })
    }

    /// 提交一个新配置版本：内容必须相对最新版本有变更（否则报错）。返回新版本行。
    pub fn commit_config_version(
        &mut self,
        name: &str,
        comment: &str,
        config: &AppConfig,
    ) -> Result<ConfigVersionRow> {
        let json = serde_json::to_string(config).context("序列化配置版本失败")?;
        let latest = self.latest_config()?;
        if let Some((latest_json, _)) = &latest
            && latest_json == &json
        {
            bail!("相对上一配置版本没有变更，不能提交");
        }
        let number = latest.map(|(_, n)| n + 1).unwrap_or(1);
        let now = Local::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO config_versions (version_number, name, comment, config_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![number, name.trim(), comment.trim(), json, now],
        )?;
        Ok(ConfigVersionRow {
            version_number: number,
            name: name.trim().to_string(),
            comment: comment.trim().to_string(),
            created_at: now,
            is_latest: true,
        })
    }

    /// 列出配置版本历史（升序，最新在最后）。
    pub fn list_config_versions(&mut self) -> Result<Vec<ConfigVersionRow>> {
        let changes = self.conn.total_changes();
        if let Some((cached_changes, rows)) = self.version_caches.config_lists.borrow().as_ref()
            && *cached_changes == changes
        {
            return Ok(rows.clone());
        }
        let mut stmt = self.conn.prepare(
            "SELECT version_number, name, comment, created_at FROM config_versions ORDER BY version_number ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ConfigVersionRow {
                version_number: row.get(0)?,
                name: row.get(1)?,
                comment: row.get(2)?,
                created_at: row.get(3)?,
                is_latest: false,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        if let Some(last) = out.last_mut() {
            last.is_latest = true;
        }
        *self.version_caches.config_lists.borrow_mut() = Some((changes, out.clone()));
        Ok(out)
    }

    /// 读取配置某一版本，反序列化为 AppConfig（应用回滚用）。
    pub fn get_config_version(&mut self, version_number: i64) -> Result<Option<AppConfig>> {
        if let Some(config) = self
            .version_caches
            .config_records
            .borrow()
            .get(&version_number)
        {
            return Ok(Some(config.as_ref().clone()));
        }
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT config_json FROM config_versions WHERE version_number=?1",
                [version_number],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(json) => {
                let config: AppConfig = serde_json::from_str(&json).context("配置版本数据损坏")?;
                let mut cache = self.version_caches.config_records.borrow_mut();
                if cache.len() >= 64 {
                    cache.clear();
                }
                cache.insert(version_number, std::sync::Arc::new(config.clone()));
                Ok(Some(config))
            }
            None => Ok(None),
        }
    }

    /// 批量只读正文（风格样稿哈希比对用）：一次连接查完，不反序列化 `snapshot_json`。
    #[cfg(feature = "ai-workbench")]
    pub(crate) fn content_markdowns(&self, ids: &[i64]) -> Result<HashMap<i64, String>> {
        let unique: Vec<i64> = ids
            .iter()
            .copied()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let mut out = HashMap::with_capacity(unique.len());
        for chunk in unique.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT id, content_markdown FROM manuscripts WHERE id IN ({placeholders})"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, text) = row?;
                out.insert(id, text);
            }
        }
        Ok(out)
    }

    /// 最新配置版本的 (config_json, version_number)。
    fn latest_config(&self) -> Result<Option<(String, i64)>> {
        let data = self
            .conn
            .query_row(
                "SELECT config_json, version_number FROM config_versions ORDER BY version_number DESC LIMIT 1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        Ok(data)
    }

    fn status_of(&self, id: i64) -> Result<Option<ManuscriptStatus>> {
        let raw: Option<String> = self
            .conn
            .query_row("SELECT status FROM manuscripts WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(raw.and_then(|s| str_to_status(&s)))
    }

    /// 只读取正文，不解码快照。删除与孤儿图片清理只需要正文，一份读不出来的
    /// 快照不应连带把删除挡住。
    fn content_of(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT content_markdown FROM manuscripts WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?)
    }

    fn pdfs_for(&self, manuscript_id: i64, include_bytes: bool) -> Result<Vec<PdfAttachment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, file_name, CASE WHEN ?2 THEN bytes ELSE X'' END, added_at FROM pdf_attachments WHERE manuscript_id=?1 ORDER BY sort_order, id",
        )?;
        let rows = stmt.query_map(params![manuscript_id, include_bytes], |row| {
            Ok(PdfAttachment {
                id: row.get(0)?,
                file_name: row.get(1)?,
                bytes: row.get(2)?,
                added_at: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

pub(crate) fn unarchive_plan_shell_tx(
    conn: &rusqlite::Connection,
    manuscript_id: i64,
    now: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE manuscripts SET status=?1, archived_at=NULL, updated_at=?2 WHERE id=?3 AND status=?4",
        rusqlite::params![
            status_to_str(ManuscriptStatus::Draft),
            now,
            manuscript_id,
            status_to_str(ManuscriptStatus::Archived)
        ],
    )
}

fn status_to_str(status: ManuscriptStatus) -> &'static str {
    match status {
        ManuscriptStatus::New => "New",
        ManuscriptStatus::Draft => "Draft",
        ManuscriptStatus::Published => "Published",
        ManuscriptStatus::Archived => "Archived",
    }
}

fn str_to_status(s: &str) -> Option<ManuscriptStatus> {
    match s {
        "New" => Some(ManuscriptStatus::New),
        "Draft" => Some(ManuscriptStatus::Draft),
        "Published" => Some(ManuscriptStatus::Published),
        "Archived" => Some(ManuscriptStatus::Archived),
        _ => None,
    }
}

pub(crate) fn kind_to_str(kind: TemplateKind) -> &'static str {
    match kind {
        TemplateKind::OfficialLetter => "OfficialLetter",
        TemplateKind::PhoneNotice => "PhoneNotice",
        TemplateKind::PhoneRecord => "PhoneRecord",
        TemplateKind::PlainDocument => "PlainDocument",
        TemplateKind::MeetingAgenda => "MeetingAgenda",
        TemplateKind::MeetingMinutes => "MeetingMinutes",
        TemplateKind::WhitePaper => "WhitePaper",
        TemplateKind::RedHeadApproval => "RedHeadApproval",
        TemplateKind::ResearchReport => "ResearchReport",
    }
}

pub(crate) fn str_to_kind(s: &str) -> Option<TemplateKind> {
    match s {
        "OfficialLetter" => Some(TemplateKind::OfficialLetter),
        "PhoneNotice" => Some(TemplateKind::PhoneNotice),
        "PhoneRecord" => Some(TemplateKind::PhoneRecord),
        "PlainDocument" => Some(TemplateKind::PlainDocument),
        "MeetingAgenda" => Some(TemplateKind::MeetingAgenda),
        "MeetingMinutes" => Some(TemplateKind::MeetingMinutes),
        "WhitePaper" => Some(TemplateKind::WhitePaper),
        "RedHeadApproval" => Some(TemplateKind::RedHeadApproval),
        "ResearchReport" => Some(TemplateKind::ResearchReport),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TemplateProfile;

    #[test]
    fn autosave_cas_updates_fts_once_and_skips_stale_or_archived() {
        let mut store = ManuscriptStore::open(Path::new(":memory:")).unwrap();
        let snapshot = sample_snapshot(TemplateKind::OfficialLetter);
        let id = store
            .create(
                &NewManuscript {
                    snapshot: snapshot.clone(),
                    content_markdown: "初稿正文，含初始关键词".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(store.search_index_counts().unwrap(), (1, 1));
        let (status, updated_at0, _) = store.autosave_row_info(id).unwrap().unwrap();
        assert_eq!(status, ManuscriptStatus::Draft);
        assert!(!updated_at0.is_empty());

        let upd = |content: &str| ManuscriptUpdate {
            snapshot: snapshot.clone(),
            content_markdown: content.to_string(),
            notes: "备注".into(),
        };
        // 第一轮 CAS 写库成功，正文、FTS 同步更新，updated_at 前进。
        assert!(
            store
                .update_autosave_cas(id, &upd("第二稿正文，含紫阳花标记"), &updated_at0)
                .unwrap()
        );
        let (_, updated_at1, notes1) = store.autosave_row_info(id).unwrap().unwrap();
        assert_eq!(notes1, "备注");
        assert_ne!(updated_at0, updated_at1);
        assert_eq!(
            store.get_for_editor(id).unwrap().unwrap().content_markdown,
            "第二稿正文，含紫阳花标记"
        );
        assert!(!store.search_content("紫阳花", 10).unwrap().is_empty());

        // 拿旧 updated_at 再来一次 CAS（模拟后台保存期间用户按了 Ctrl+S 或回退版本）：
        // 必须跳过，不能覆盖新内容，也不污染 FTS。
        assert!(
            !store
                .update_autosave_cas(id, &upd("过期后台快照含幽灵词"), &updated_at0)
                .unwrap()
        );
        assert_eq!(
            store.get_for_editor(id).unwrap().unwrap().content_markdown,
            "第二稿正文，含紫阳花标记"
        );
        assert!(store.search_content("幽灵词", 10).unwrap().is_empty());
        assert!(!store.search_content("紫阳花", 10).unwrap().is_empty());

        // 归档后即使 updated_at 匹配也拒绝自动保存。
        store.set_status(id, ManuscriptStatus::Archived).unwrap();
        let (_, updated_at2, _) = store.autosave_row_info(id).unwrap().unwrap();
        assert!(
            !store
                .update_autosave_cas(id, &upd("归档后改动"), &updated_at2)
                .unwrap()
        );
        // 普通 update 对归档仍然报错，对不存在记录也报错（语义未变）。
        assert!(store.update(id, &upd("普通更新")).is_err());
        assert!(store.update(999_999, &upd("不存在")).is_err());
    }

    fn sample_snapshot(kind: TemplateKind) -> DraftInput {
        DraftInput {
            kind,
            title_hint: "关于召开会议的通知".into(),
            date: "2026年8月6日".into(),
            date_is_auto: false,
            meeting_time: String::new(),
            attendees: String::new(),
            profile: TemplateProfile {
                document_number: "某教函〔2026〕12号".into(),
                ..TemplateProfile::for_kind(kind)
            },
            research: Default::default(),
            phone_record: Default::default(),
            minutes: Default::default(),
        }
    }

    fn new_manuscript(kind: TemplateKind, markdown: &str) -> NewManuscript {
        NewManuscript {
            snapshot: sample_snapshot(kind),
            content_markdown: markdown.to_string(),
            notes: String::new(),
            status: ManuscriptStatus::Draft,
            ..Default::default()
        }
    }

    fn numbered_letter(year: &str, code: &str, serial: &str) -> NewManuscript {
        let mut manuscript = new_manuscript(TemplateKind::OfficialLetter, "# 函稿");
        manuscript.snapshot.profile.document_year = year.into();
        manuscript.snapshot.profile.department_code = code.into();
        manuscript.snapshot.profile.document_number = serial.into();
        manuscript
    }

    fn mem_store() -> ManuscriptStore {
        ManuscriptStore::open(Path::new(":memory:")).expect("内存库应能打开")
    }

    /// 在配置目录 images/ 下写一张测试图，返回文件名；调用方负责清理。
    fn seed_test_image(tag: &str) -> String {
        let dir = crate::images::image_dir().unwrap();
        fs::create_dir_all(&dir).unwrap();
        let name = format!("gw_purge_{}_{}.png", std::process::id(), tag);
        fs::write(dir.join(&name), format!("bytes:{tag}")).unwrap();
        name
    }

    #[test]
    fn delete_purges_orphan_images_but_keeps_shared_ones() {
        let shared = seed_test_image("shared");
        let orphan = seed_test_image("orphan");
        let mut store = mem_store();
        // A 引用 shared + orphan；B 只引用 shared。
        let a = store
            .create(
                &new_manuscript(
                    TemplateKind::OfficialLetter,
                    &format!("# A\n\n![s](images/{shared})\n\n![o](images/{orphan})"),
                ),
                None,
            )
            .unwrap();
        let b = store
            .create(
                &new_manuscript(
                    TemplateKind::OfficialLetter,
                    // 手写别名：反斜杠分隔的同义引用，规范化后应与入库引用匹配。
                    &format!("# B\n\n![s](images\\{shared})"),
                ),
                None,
            )
            .unwrap();
        let dir = crate::images::image_dir().unwrap();
        // 删除 A：orphan 不再被引用 → 清理；shared 仍被 B（手写别名）引用 → 保留。
        store.delete(a).unwrap();
        assert!(!dir.join(&orphan).exists(), "无剩余引用的孤儿图片应被清理");
        assert!(
            dir.join(&shared).exists(),
            "仍被其他稿件（含手写别名）引用的图片应保留"
        );
        // 删除 B：shared 不再被引用 → 清理。
        store.delete(b).unwrap();
        assert!(!dir.join(&shared).exists());
        let _ = fs::remove_file(dir.join(&shared));
        let _ = fs::remove_file(dir.join(&orphan));
    }

    #[test]
    fn delete_preserving_live_keeps_images_used_by_unsaved_drafts() {
        let shared = seed_test_image("unsaved_shared");
        let orphan = seed_test_image("unsaved_orphan");
        let mut store = mem_store();
        let id = store
            .create(
                &new_manuscript(
                    TemplateKind::OfficialLetter,
                    &format!("# A\n\n![s](images/{shared})\n\n![o](images/{orphan})"),
                ),
                None,
            )
            .unwrap();
        // 未保存的新稿仍引用 shared；删除原稿时不能把它回收掉。
        store
            .delete_preserving_live(id, &[format!("![s](images/{shared})")])
            .unwrap();
        let dir = crate::images::image_dir().unwrap();
        assert!(
            dir.join(&shared).exists(),
            "未保存新稿仍在引用的图片必须保留"
        );
        assert!(!dir.join(&orphan).exists(), "无人引用的孤儿图片应清理");
        let _ = fs::remove_file(dir.join(&shared));
        let _ = fs::remove_file(dir.join(&orphan));
    }

    #[test]
    fn add_pdfs_is_atomic_when_one_attachment_fails() {
        let mut store = mem_store();
        let id = store
            .create(&new_manuscript(TemplateKind::OfficialLetter, "# 甲"), None)
            .unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER reject_pdf_name BEFORE INSERT ON pdf_attachments
                 WHEN NEW.file_name = '拒绝.pdf'
                 BEGIN SELECT RAISE(ABORT, '测试拒绝附件'); END",
            )
            .unwrap();
        let files = vec![
            ("先写入.pdf".to_string(), b"%PDF-1.4 first".to_vec()),
            ("拒绝.pdf".to_string(), b"%PDF-1.4 second".to_vec()),
        ];
        assert!(store.add_pdfs(id, &files).is_err());
        assert!(store.get(id).unwrap().unwrap().pdfs.is_empty());
    }

    #[test]
    fn delete_many_purges_orphan_images_after_commit() {
        let orphan_a = seed_test_image("batch_a");
        let orphan_b = seed_test_image("batch_b");
        let mut store = mem_store();
        let a = store
            .create(
                &new_manuscript(
                    TemplateKind::OfficialLetter,
                    &format!("# A\n\n![a](images/{orphan_a})"),
                ),
                None,
            )
            .unwrap();
        let b = store
            .create(
                &new_manuscript(
                    TemplateKind::OfficialLetter,
                    &format!("# B\n\n![b](images/{orphan_b})"),
                ),
                None,
            )
            .unwrap();
        let dir = crate::images::image_dir().unwrap();
        store.delete_many(&[a, b]).unwrap();
        assert!(!dir.join(&orphan_a).exists());
        assert!(!dir.join(&orphan_b).exists());
        let _ = fs::remove_file(dir.join(&orphan_a));
        let _ = fs::remove_file(dir.join(&orphan_b));
    }

    #[test]
    fn delete_succeeds_when_snapshot_is_unreadable() {
        let mut store = mem_store();
        let id = store
            .create(
                &new_manuscript(TemplateKind::OfficialLetter, "# 待删稿"),
                None,
            )
            .unwrap();
        // 模拟快照里出现本版本不认识的 kind（旧版本打开新文种稿件时的情形）：
        // 读不出来也不该挡住删除。
        store
            .conn
            .execute(
                "UPDATE manuscripts SET snapshot_json=?1 WHERE id=?2",
                rusqlite::params![r#"{"kind":"某未来文种"}"#, id],
            )
            .unwrap();
        assert!(store.get(id).is_err(), "损坏快照应该读不出来");
        store.delete(id).unwrap();
        assert!(store.get(id).unwrap().is_none());
    }

    #[test]
    fn delete_many_succeeds_when_snapshots_are_unreadable() {
        let mut store = mem_store();
        let a = store
            .create(&new_manuscript(TemplateKind::OfficialLetter, "# A"), None)
            .unwrap();
        let b = store
            .create(&new_manuscript(TemplateKind::OfficialLetter, "# B"), None)
            .unwrap();
        store
            .conn
            .execute("UPDATE manuscripts SET snapshot_json='not json'", [])
            .unwrap();
        assert!(store.get(a).is_err());
        store.delete_many(&[a, b]).unwrap();
        assert!(store.list(&ManuscriptFilter::default()).unwrap().is_empty());
    }

    #[test]
    fn highest_letter_serial_is_scoped_by_year_and_department_code() {
        let mut store = mem_store();
        let first = store
            .create(&numbered_letter("2026", "某政函", "12"), None)
            .unwrap();
        store
            .create(&numbered_letter("2026", "某政函", "18"), None)
            .unwrap();
        store
            .create(&numbered_letter("2025", "某政函", "99"), None)
            .unwrap();
        store
            .create(&numbered_letter("2026", "另一函", "88"), None)
            .unwrap();

        assert_eq!(
            store.highest_letter_serial("2026", "某政函", None).unwrap(),
            Some(18)
        );
        assert_eq!(
            store
                .highest_letter_serial("2026", "某政函", Some(first))
                .unwrap(),
            Some(18)
        );

        let mut approval = numbered_letter("2026", "某政函", "21");
        approval.snapshot.kind = TemplateKind::RedHeadApproval;
        approval.snapshot.profile.kind = TemplateKind::RedHeadApproval;
        store.create(&approval, None).unwrap();
        assert_eq!(
            store.highest_letter_serial("2026", "某政函", None).unwrap(),
            Some(21),
            "公函与红头呈批件应共用机关代字、年度流水号池"
        );
    }

    #[test]
    fn delete_many_is_atomic_when_an_archived_record_is_included() {
        let mut store = mem_store();
        let draft = store
            .create(
                &new_manuscript(TemplateKind::OfficialLetter, "# 草稿"),
                None,
            )
            .unwrap();
        let archived = store
            .create(
                &new_manuscript(TemplateKind::OfficialLetter, "# 归档"),
                None,
            )
            .unwrap();
        store
            .set_status(archived, ManuscriptStatus::Archived)
            .unwrap();

        assert!(store.delete_many(&[draft, archived]).is_err());
        assert!(store.get(draft).unwrap().is_some());
        assert!(store.get(archived).unwrap().is_some());
    }

    #[test]
    fn crud_round_trip_and_lifecycle() {
        let mut store = mem_store();
        let id = store
            .create(
                &new_manuscript(TemplateKind::OfficialLetter, "# 关于召开会议的通知\n\n正文"),
                None,
            )
            .expect("创建应成功");

        // 首次保存即草稿，无需二次保存或 AI 生成。
        let record = store.get(id).unwrap().unwrap();
        assert_eq!(record.status, ManuscriptStatus::Draft);
        assert_eq!(record.title, "关于召开会议的通知");
        assert_eq!(record.doc_number, "某教函〔2026〕12号");

        let mut updated = record.snapshot.clone();
        updated.title_hint = "改过的标题提示".into();
        store
            .update(
                id,
                &ManuscriptUpdate {
                    snapshot: updated,
                    content_markdown: "# 关于召开会议的通知\n\n改过的正文".into(),
                    notes: "备注".into(),
                },
            )
            .unwrap();
        let record = store.get(id).unwrap().unwrap();
        assert_eq!(record.status, ManuscriptStatus::Draft);
        assert_eq!(record.notes, "备注");
        assert_eq!(record.snapshot.title_hint, "改过的标题提示");

        // 草稿 → 发布 → 归档。
        store.set_status(id, ManuscriptStatus::Published).unwrap();
        let record = store.get(id).unwrap().unwrap();
        assert_eq!(record.status, ManuscriptStatus::Published);
        assert!(record.published_at.is_some());
        assert!(record.archived_at.is_none());

        store.set_status(id, ManuscriptStatus::Draft).unwrap(); // 发布可退回草稿
        store.set_status(id, ManuscriptStatus::Archived).unwrap();
        let record = store.get(id).unwrap().unwrap();
        assert_eq!(record.status, ManuscriptStatus::Archived);
        assert!(record.archived_at.is_some());
    }

    #[test]
    fn archived_rows_reject_mutation() {
        let mut store = mem_store();
        let id = store
            .create(&new_manuscript(TemplateKind::WhitePaper, "# 呈批件"), None)
            .unwrap();
        store.set_status(id, ManuscriptStatus::Published).unwrap();
        store.set_status(id, ManuscriptStatus::Archived).unwrap();

        let upd = ManuscriptUpdate {
            snapshot: sample_snapshot(TemplateKind::WhitePaper),
            content_markdown: "# 试图改标题".into(),
            notes: String::new(),
        };
        assert!(store.update(id, &upd).is_err());
        assert!(store.set_status(id, ManuscriptStatus::Draft).is_err());
        assert!(store.delete(id).is_err());
        // 附件仍可增删（归档不锁附件）。
        store.add_pdf(id, "扫描件.pdf", b"%PDF-1.4 fake").unwrap();
        let record = store.get(id).unwrap().unwrap();
        assert_eq!(record.pdfs.len(), 1);
        store.remove_pdf(record.pdfs[0].id).unwrap();
        assert!(store.get(id).unwrap().unwrap().pdfs.is_empty());
        // 归档内容未被改动。
        assert_eq!(record.title, "呈批件");
    }

    #[test]
    fn transition_rules_are_enforced() {
        let mut store = mem_store();
        let id = store
            .create(
                &new_manuscript(TemplateKind::PhoneNotice, "# 电话通知"),
                None,
            )
            .unwrap();
        // 创建即草稿：不能退回“新建”，发布可退回草稿，归档是终态。
        assert!(store.set_status(id, ManuscriptStatus::New).is_err());
        store.set_status(id, ManuscriptStatus::Published).unwrap();
        store.set_status(id, ManuscriptStatus::Draft).unwrap();
        store.set_status(id, ManuscriptStatus::Archived).unwrap();
        assert!(store.set_status(id, ManuscriptStatus::Published).is_err());
        assert!(store.set_status(id, ManuscriptStatus::Draft).is_err());
    }

    #[test]
    fn filter_queries_match() {
        let mut store = mem_store();
        let mut secret_manuscript =
            new_manuscript(TemplateKind::OfficialLetter, "# 甲文件\n\n正文");
        secret_manuscript.snapshot.profile.security_level = "机密".into();
        let a = store.create(&secret_manuscript, None).unwrap();
        let b = store
            .create(
                &new_manuscript(TemplateKind::MeetingAgenda, "# 乙议程\n\n议程"),
                None,
            )
            .unwrap();
        let c = store
            .create(
                &new_manuscript(TemplateKind::WhitePaper, "# 丙呈批件"),
                None,
            )
            .unwrap();
        store.set_status(c, ManuscriptStatus::Published).unwrap();

        let all = store.list(&ManuscriptFilter::default()).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(
            all.iter().find(|row| row.id == a).unwrap().security_level,
            "机密"
        );

        let by_kind = store
            .list(&ManuscriptFilter {
                kind: Some(TemplateKind::MeetingAgenda),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_kind.len(), 1);
        assert_eq!(by_kind[0].id, b);

        let by_status = store
            .list(&ManuscriptFilter {
                status: Some(ManuscriptStatus::Published),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_status.len(), 1);
        assert_eq!(by_status[0].id, c);

        let by_keyword = store
            .list(&ManuscriptFilter {
                keyword: "乙议程".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_keyword.len(), 1);
        assert_eq!(by_keyword[0].id, b);

        let by_date = store
            .list(&ManuscriptFilter {
                date_from: "2026-08-01".into(),
                date_to: "2026-08-31".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_date.len(), 3);

        // 范围外日期被过滤掉。
        store
            .update(
                a,
                &ManuscriptUpdate {
                    snapshot: DraftInput {
                        date: "2025年1月1日".into(),
                        ..sample_snapshot(TemplateKind::OfficialLetter)
                    },
                    content_markdown: "# 甲文件\n\n正文".into(),
                    notes: String::new(),
                },
            )
            .unwrap();
        let by_date = store
            .list(&ManuscriptFilter {
                date_from: "2026-08-01".into(),
                date_to: "2026-08-31".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_date.len(), 2);

        // 计数（创建即草稿，c 已发布）。
        let counts = store.count_by_status().unwrap();
        assert_eq!(counts[0], 0); // 新建恒为 0
        assert_eq!(counts[1], 2); // 草稿（a、b）
        assert_eq!(counts[2], 1); // 发布

        // source_ids 去重。
        assert!(store.source_ids().unwrap().is_empty());
    }

    #[test]
    fn source_id_dedup_surfaces() {
        let mut store = mem_store();
        let id = store
            .create(
                &new_manuscript(TemplateKind::OfficialLetter, "# 甲文件"),
                Some(42),
            )
            .unwrap();
        assert_eq!(id, 1);
        assert!(store.source_ids().unwrap().contains(&42));
    }

    #[test]
    fn version_caches_refresh_lists_after_commits() {
        let mut store = mem_store();
        let id = store
            .create(&new_manuscript(TemplateKind::OfficialLetter, "# 甲"), None)
            .unwrap();
        store
            .commit_manuscript_version(id, "v1", "", &DraftInput::default(), "# 甲\n\n一版", "")
            .unwrap();
        let v1 = store.get_manuscript_version(id, 1).unwrap().unwrap();
        let v1_again = store.get_manuscript_version(id, 1).unwrap().unwrap();
        assert_eq!(v1.content_markdown, "# 甲\n\n一版");
        assert_eq!(v1_again.content_markdown, v1.content_markdown);
        assert_eq!(store.list_manuscript_versions(id).unwrap().len(), 1);

        store
            .commit_manuscript_version(id, "v2", "", &DraftInput::default(), "# 甲\n\n二版", "")
            .unwrap();
        assert_eq!(
            store.list_manuscript_versions(id).unwrap().len(),
            2,
            "提交新版本后列表缓存必须立即失效"
        );
        assert_eq!(
            store
                .get_manuscript_version(id, 2)
                .unwrap()
                .unwrap()
                .content_markdown,
            "# 甲\n\n二版"
        );

        store
            .commit_config_version("c1", "", &AppConfig::default())
            .unwrap();
        assert_eq!(store.list_config_versions().unwrap().len(), 1);
        let c1 = store.get_config_version(1).unwrap().unwrap();
        let c1_again = store.get_config_version(1).unwrap().unwrap();
        assert_eq!(
            serde_json::to_string(&c1).unwrap(),
            serde_json::to_string(&c1_again).unwrap()
        );
        store
            .commit_config_version(
                "c2",
                "",
                &AppConfig {
                    editor_font_size: 18.0,
                    ..AppConfig::default()
                },
            )
            .unwrap();
        assert_eq!(store.list_config_versions().unwrap().len(), 2);
        assert_eq!(
            store
                .get_config_version(2)
                .unwrap()
                .unwrap()
                .editor_font_size,
            18.0
        );
    }

    #[cfg(feature = "ai-workbench")]
    #[test]
    fn content_markdowns_batch_reads_only_requested_bodies() {
        let mut store = mem_store();
        let a = store
            .create(
                &new_manuscript(TemplateKind::OfficialLetter, "# 甲\n\n正文甲"),
                None,
            )
            .unwrap();
        let b = store
            .create(&new_manuscript(TemplateKind::OfficialLetter, "# 乙"), None)
            .unwrap();
        let map = store.content_markdowns(&[a, a, b, 999_999]).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map.get(&a).map(String::as_str), Some("# 甲\n\n正文甲"));
        assert_eq!(map.get(&b).map(String::as_str), Some("# 乙"));
        assert!(store.content_markdowns(&[]).unwrap().is_empty());
    }

    /// 缓存正确性的前提：版本表只按新版本号追加，绝不原地改行或删行。
    /// 若日后确需更新/删除版本行，必须同步让 `version_records` 缓存失效并改本测试。
    #[test]
    fn version_tables_stay_append_only() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![root.join("manuscript.rs")];
        if let Ok(entries) = std::fs::read_dir(root.join("manuscript")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "rs") {
                    files.push(path);
                }
            }
        }
        let forbidden = [
            ["UPDATE manuscript", "_versions"].concat(),
            ["UPDATE config", "_versions"].concat(),
            ["DELETE FROM manuscript", "_versions"].concat(),
            ["DELETE FROM config", "_versions"].concat(),
            ["INSERT OR REPLACE INTO manuscript", "_versions"].concat(),
            ["INSERT OR REPLACE INTO config", "_versions"].concat(),
        ];
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            for needle in &forbidden {
                assert!(
                    !source.contains(needle.as_str()),
                    "{} 出现 {}，会破坏 ManuscriptStore 不可变版本缓存",
                    file.display(),
                    needle
                );
            }
        }
    }

    #[test]
    fn pdf_attachments_round_trip() {
        let mut store = mem_store();
        let id = store
            .create(&new_manuscript(TemplateKind::OfficialLetter, "# 甲"), None)
            .unwrap();
        store.add_pdf(id, "扫描件.pdf", b"%PDF-1.4 first").unwrap();
        store.add_pdf(id, "盖章件.pdf", b"%PDF-1.4 second").unwrap();
        let record = store.get(id).unwrap().unwrap();
        assert_eq!(record.pdfs.len(), 2);
        assert_eq!(record.pdfs[0].file_name, "扫描件.pdf");
        assert_eq!(record.pdfs[0].bytes, b"%PDF-1.4 first");
        assert_eq!(record.pdfs[1].file_name, "盖章件.pdf");
        // 不存在的稿件不能加附件。
        assert!(store.add_pdf(999, "x.pdf", b"x").is_err());
    }

    #[test]
    fn read_snapshot_rolls_back_on_error() {
        let mut store = mem_store();
        store
            .create(&new_manuscript(TemplateKind::OfficialLetter, "# 甲"), None)
            .unwrap();
        assert!(
            store
                .with_read_snapshot(|_| -> Result<()> { Err(anyhow::anyhow!("测试失败")) })
                .is_err()
        );
        // 回滚后连接仍可正常读写，不会停在未结束的事务里。
        assert_eq!(store.list(&ManuscriptFilter::default()).unwrap().len(), 1);
    }

    #[test]
    fn list_reads_research_security_without_full_snapshot_decode() {
        let mut store = mem_store();
        let mut research = new_manuscript(TemplateKind::ResearchReport, "# 报告\n\n正文");
        research.snapshot.research.security = "内部".into();
        let id = store.create(&research, None).unwrap();
        let row = store
            .list(&ManuscriptFilter::default())
            .unwrap()
            .into_iter()
            .find(|row| row.id == id)
            .unwrap();
        assert_eq!(row.security_level, "内部");
    }

    #[test]
    fn status_and_kind_string_conversions() {
        for status in ManuscriptStatus::ALL {
            assert_eq!(str_to_status(status_to_str(status)), Some(status));
        }
        for kind in TemplateKind::ALL {
            assert_eq!(str_to_kind(kind_to_str(kind)), Some(kind));
        }
        assert_eq!(str_to_status("nope"), None);
        assert_eq!(str_to_kind("nope"), None);
    }

    #[test]
    fn open_tabs_round_trip_and_overwrite() {
        let mut store = mem_store();
        let id = store
            .create(
                &new_manuscript(
                    TemplateKind::OfficialLetter,
                    "# 甲

正文",
                ),
                None,
            )
            .unwrap();
        store
            .save_open_tabs(
                &[OpenTab::Manuscript(id), OpenTab::Page("settings".into())],
                1,
            )
            .unwrap();
        let (tabs, active) = store.load_open_tabs().unwrap();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0], OpenTab::Manuscript(id));
        assert_eq!(tabs[1], OpenTab::Page("settings".into()));
        assert_eq!(active, 1);

        // 整表重写：第二次保存不应该留下上一次的行。
        store
            .save_open_tabs(&[OpenTab::Page("vocabulary".into())], 0)
            .unwrap();
        let (tabs, active) = store.load_open_tabs().unwrap();
        assert_eq!(tabs, vec![OpenTab::Page("vocabulary".into())]);
        assert_eq!(active, 0);
    }

    #[test]
    fn open_tabs_plan_variant_roundtrips_and_legacy_rows_load() {
        let mut store = mem_store();
        let plan_id = store
            .create_plan_shell("roadmap", "会话路线图", "", "{\"id\":\"p\"}")
            .unwrap();
        store
            .save_open_tabs(
                &[
                    OpenTab::Plan(plan_id),
                    OpenTab::Page("settings".into()),
                    OpenTab::Plan(plan_id + 1),
                ],
                2,
            )
            .unwrap();
        let (tabs, active) = store.load_open_tabs().unwrap();
        assert_eq!(
            tabs,
            vec![
                OpenTab::Plan(plan_id),
                OpenTab::Page("settings".into()),
                OpenTab::Plan(plan_id + 1),
            ]
        );
        assert_eq!(active, 2);

        // 模拟旧库只含 doc/page 行（以及未知 kind 行被忽略）也能照常读取。
        store
            .conn
            .execute_batch(
                "DELETE FROM open_tabs;\
                 INSERT INTO open_tabs(ord, kind, manuscript_id, page, is_active) \
                 VALUES(0, 'doc', 42, NULL, 0), (1, 'page', NULL, 'manuscript', 1), (2, 'unknown', 9, NULL, 0);",
            )
            .unwrap();
        let (tabs, active) = store.load_open_tabs().unwrap();
        assert_eq!(
            tabs,
            vec![OpenTab::Manuscript(42), OpenTab::Page("manuscript".into())]
        );
        assert_eq!(active, 1);
    }

    #[test]
    fn manuscript_versions_commit_list_and_load() {
        let mut store = mem_store();
        let id = store
            .create(
                &new_manuscript(TemplateKind::OfficialLetter, "# 甲\n\n正文v1"),
                None,
            )
            .unwrap();
        let rec = store.get(id).unwrap().unwrap();

        // 首个版本：有正文即可提交。
        let v1 = store
            .commit_manuscript_version(
                id,
                "2026-08-07 09:00",
                "初稿",
                &rec.snapshot,
                "# 甲\n\n正文v1",
                &rec.notes,
            )
            .unwrap();
        assert_eq!(v1.version_number, 1);
        assert!(v1.is_latest);

        // 完全相同的内容 → 拒绝。
        assert!(
            store
                .commit_manuscript_version(
                    id,
                    "2026-08-07 09:30",
                    "",
                    &rec.snapshot,
                    "# 甲\n\n正文v1",
                    &rec.notes
                )
                .is_err()
        );

        // 改要素 → v2。
        let mut snapshot = rec.snapshot.clone();
        snapshot.title_hint = "改动".into();
        let v2 = store
            .commit_manuscript_version(
                id,
                "2026-08-07 10:00",
                "第二版",
                &snapshot,
                "# 甲\n\n正文v2",
                &rec.notes,
            )
            .unwrap();
        assert_eq!(v2.version_number, 2);

        let list = store.list_manuscript_versions(id).unwrap();
        assert_eq!(list.len(), 2);
        assert!(!list[0].is_latest && list[0].version_number == 1);
        assert!(list[1].is_latest && list[1].version_number == 2);
        assert_eq!(list[1].comment, "第二版");
        assert_eq!(list[1].title, "甲");

        // 载入旧版。
        let old = store.get_manuscript_version(id, 1).unwrap().unwrap();
        assert_eq!(old.content_markdown, "# 甲\n\n正文v1");
        assert_eq!(old.snapshot.title_hint, "关于召开会议的通知");
        assert!(store.get_manuscript_version(id, 99).unwrap().is_none());

        // 删除稿件 → 版本级联清除。
        store.delete(id).unwrap();
        assert!(store.list_manuscript_versions(id).unwrap().is_empty());
    }

    #[test]
    fn first_version_requires_content() {
        let mut store = mem_store();
        let id = store
            .create(
                &NewManuscript {
                    status: ManuscriptStatus::Draft,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        // 空正文 + 空要素 → 首个版本不可提交。
        assert!(
            store
                .commit_manuscript_version(id, "x", "", &DraftInput::default(), "", "")
                .is_err()
        );
    }

    #[test]
    fn archived_manuscript_rejects_version_commit() {
        let mut store = mem_store();
        let id = store
            .create(&new_manuscript(TemplateKind::WhitePaper, "# 呈批件"), None)
            .unwrap();
        store.set_status(id, ManuscriptStatus::Published).unwrap();
        store.set_status(id, ManuscriptStatus::Archived).unwrap();
        let rec = store.get(id).unwrap().unwrap();
        assert!(
            store
                .commit_manuscript_version(id, "v", "", &rec.snapshot, "# 呈批件", "")
                .is_err()
        );
    }

    #[test]
    fn clear_all_content_removes_archived_manuscripts_resources_and_knowledge() {
        let mut store = mem_store();
        let id = store
            .create(
                &new_manuscript(TemplateKind::OfficialLetter, "# 归档稿"),
                None,
            )
            .unwrap();
        store.set_status(id, ManuscriptStatus::Published).unwrap();
        store.set_status(id, ManuscriptStatus::Archived).unwrap();
        store
            .add_pdf(id, "扫描件.pdf", b"%PDF-1.4 archived")
            .unwrap();
        crate::resources::put_with(
            &store.conn,
            "images/archived",
            "归档插图.png",
            None,
            b"\x89PNG\r\n\x1a\narchived",
        )
        .unwrap();
        store.save_open_tabs(&[OpenTab::Manuscript(id)], 0).unwrap();
        store
            .commit_config_version("清空前", "应保留", &AppConfig::default())
            .unwrap();

        #[cfg(feature = "ai-workbench")]
        {
            store.conn.execute(
                "INSERT INTO knowledge_docs(source, title, content_markdown, created_at, updated_at)
                 VALUES ('markdown', '资料', '资料正文', '', '')",
                [],
            ).unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO wiki_nodes(id, name, kind, created_at, updated_at)
                 VALUES (1, '主题', 'theme', '', '')",
                    [],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO wiki_pages(seq, uuid, title, node_id, created_at, updated_at)
                 VALUES (1, 'page-1', '页面', 1, '', '')",
                    [],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO wiki_page_versions(page_id, version, body, created_at)
                 VALUES ('page-1', 1, '维基正文', '')",
                    [],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO wiki_fts(rowid, tokens) VALUES (1, '页面 维基 正文')",
                    [],
                )
                .unwrap();
        }

        store.clear_all_content().unwrap();

        assert_eq!(store.count_by_status().unwrap(), [0; 4]);
        assert!(store.get(id).unwrap().is_none());
        assert!(store.load_open_tabs().unwrap().0.is_empty());
        assert_eq!(store.list_config_versions().unwrap().len(), 1);
        for table in [
            "pdf_attachments",
            "manuscript_versions",
            "resource_aliases",
            "resource_objects",
        ] {
            let count: i64 = store
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table} 应清空");
        }
        #[cfg(feature = "ai-workbench")]
        for table in [
            "knowledge_docs",
            "knowledge_chunks",
            "knowledge_chunks_fts",
            "knowledge_local_fts",
            "wiki_pages",
            "wiki_page_versions",
            "wiki_links",
            "wiki_nodes",
            "wiki_fts",
        ] {
            let count: i64 = store
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table} 应清空");
        }
    }

    #[test]
    fn config_versions_commit_and_apply() {
        let mut store = mem_store();
        let mut config = AppConfig::default();
        assert!(store.config_version_changed(&config).unwrap());
        let v1 = store
            .commit_config_version("2026-08-07 09:00", "初始", &config)
            .unwrap();
        assert_eq!(v1.version_number, 1);

        // 相同配置 → 拒绝。
        assert!(!store.config_version_changed(&config).unwrap());
        assert!(
            store
                .commit_config_version("2026-08-07 09:30", "", &config)
                .is_err()
        );

        config.allow_free_text = false;
        assert!(store.config_version_changed(&config).unwrap());
        let v2 = store
            .commit_config_version("2026-08-07 10:00", "收紧录入", &config)
            .unwrap();
        assert_eq!(v2.version_number, 2);

        let list = store.list_config_versions().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[1].is_latest);

        let applied = store.get_config_version(1).unwrap().unwrap();
        assert!(applied.allow_free_text);
        assert!(store.get_config_version(99).unwrap().is_none());
    }
}
