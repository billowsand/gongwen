//! 一个开库口、一张迁移表。
//!
//! 所有打开 `manuscripts.db` 的路径都从这里走：目录、SQLCipher 密钥、WAL、
//! `busy_timeout`、外键只有一份。后台线程各开各的连接（`rusqlite::Connection`
//! 不能跨线程共享），但入口相同。
//!
//! 各 Store 的模块级 schema 版本走 `schema_meta`（`ensure_module_schema` /
//! `schema_versions_current` / `mark_schema_versions`），不改整库 `user_version`。

use crate::storage;
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::fs;
use std::path::Path;
use std::time::Duration;

/// 用原始 32 字节数据密钥（DEK）设置 SQLCipher key：统一为
/// `PRAGMA key = "x'<hex>'"` 原始密钥字面量，避免 `hexkey` 或绑定参数
/// 触发 PBKDF2 口令派生。`storage::apply_db_key` 与 `vault::apply_key_with` 共用。
pub(crate) fn apply_raw_dek(conn: &Connection, dek: &[u8; 32]) -> Result<()> {
    let hex = zeroize::Zeroizing::new(hex_encode_lower(dek));
    conn.pragma_update(None, "key", format!("x'{}'", hex.as_str()))
        .context("数据库密钥应用失败")?;
    Ok(())
}

fn hex_encode_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// 连接以读写还是只读权限打开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DbAccess {
    ReadWrite,
    ReadOnly,
}

/// 密钥来源：当前槽位数据密钥（`apply_db_key`），或明文库（不设 key）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DbKeyMode {
    CurrentSlot,
    Plain,
}

/// 统一开库参数。顺序固定：建父目录 → open → key → busy_timeout → FK → WAL。
pub(crate) struct DbOpenOptions {
    pub access: DbAccess,
    pub busy_timeout_ms: u32,
    pub journal_wal: bool,
    pub foreign_keys: bool,
    pub key_mode: DbKeyMode,
    pub create_parent_dir: bool,
}

impl Default for DbOpenOptions {
    fn default() -> Self {
        Self {
            access: DbAccess::ReadWrite,
            busy_timeout_ms: 10_000,
            journal_wal: true,
            foreign_keys: true,
            key_mode: DbKeyMode::CurrentSlot,
            create_parent_dir: true,
        }
    }
}

impl DbOpenOptions {
    pub(crate) fn read_write() -> Self {
        Self::default()
    }

    pub(crate) fn read_only() -> Self {
        Self {
            access: DbAccess::ReadOnly,
            journal_wal: false,
            create_parent_dir: false,
            ..Self::default()
        }
    }

    /// 明文库读写打开（如备份恢复时校验明文库），绝不设置数据密钥、不开 WAL。
    pub(crate) fn plain_read_write() -> Self {
        Self {
            key_mode: DbKeyMode::Plain,
            journal_wal: false,
            ..Self::default()
        }
    }
}

/// 统一开库入口：各 Store 共用目录创建、SQLCipher 密钥、busy_timeout、外键与 WAL 设置。
pub(crate) fn open_connection(path: &Path, options: &DbOpenOptions) -> Result<Connection> {
    if options.create_parent_dir
        && path != Path::new(":memory:")
        && let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).context("创建数据库目录失败")?;
    }
    let conn = match options.access {
        DbAccess::ReadWrite => Connection::open(path),
        DbAccess::ReadOnly => Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY),
    }
    .with_context(|| format!("无法打开数据库 {}", path.display()))?;
    // SQLCipher 密钥必须在任何 PRAGMA / 读写之前设置。
    if options.key_mode == DbKeyMode::CurrentSlot {
        storage::apply_db_key(&conn)?;
    }
    conn.busy_timeout(Duration::from_millis(u64::from(options.busy_timeout_ms)))?;
    if options.foreign_keys {
        conn.execute_batch("PRAGMA foreign_keys = ON")?;
    }
    if options.access == DbAccess::ReadWrite && options.journal_wal {
        conn.execute_batch("PRAGMA journal_mode = WAL")?;
    }
    Ok(conn)
}

/// 模块 schema 版本标记表。多个 Store 共用同一个库文件时（稿件库、知识库、
/// 维基、词表、任务助手），各自只记录自己这一块的版本，避免把局部版本误当成
/// 整库版本；正常打开时只读版本号，达到目标就不再执行 DDL。
const SCHEMA_META_DDL: &str = "CREATE TABLE IF NOT EXISTS schema_meta (
    module  TEXT PRIMARY KEY,
    version INTEGER NOT NULL
)";

/// 这些模块是否都已达到目标版本。表不存在或版本落后返回 `false`。
///
/// 只读查询，不开事务；供各 Store 的 `open` 走快速路径。
pub(crate) fn schema_versions_current(conn: &Connection, expected: &[(&str, i64)]) -> Result<bool> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_meta')",
        [],
        |row| row.get::<_, i64>(0).map(|value| value != 0),
    )?;
    if !has_table {
        return Ok(false);
    }
    let mut stmt = conn.prepare("SELECT version FROM schema_meta WHERE module=?1")?;
    for &(module, target) in expected {
        let version: Option<i64> = stmt.query_row([module], |row| row.get(0)).optional()?;
        if version.unwrap_or(0) < target {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 记录若干模块已应用到指定版本。标记表按需创建，只在迁移成功后调用。
pub(crate) fn mark_schema_versions(conn: &Connection, versions: &[(&str, i64)]) -> Result<()> {
    with_transaction(conn, |conn| -> Result<()> {
        conn.execute_batch(SCHEMA_META_DDL)?;
        for &(module, version) in versions {
            conn.execute(
                "INSERT INTO schema_meta(module, version) VALUES (?1, ?2)
                 ON CONFLICT(module) DO UPDATE SET version = excluded.version
                 WHERE excluded.version > schema_meta.version",
                params![module, version],
            )?;
        }
        Ok(())
    })
}

/// 按模块版本执行一次迁移的快捷入口：已达标时只做只读版本判断，不建表、
/// 不补列、不开写事务；落后时开 IMMEDIATE 写事务（先拿写锁再读版本快照，
/// 避免 Deferred 事务持旧读快照二次确认无效并触发不可重试的 BUSY_SNAPSHOT），
/// 在事务里再确认一次后执行 `apply` 并记录版本。
pub(crate) fn ensure_module_schema(
    conn: &Connection,
    module: &str,
    target: i64,
    apply: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    if schema_versions_current(conn, &[(module, target)])? {
        return Ok(());
    }
    with_immediate_transaction(conn, |conn| -> Result<()> {
        if schema_versions_current(conn, &[(module, target)])? {
            return Ok(());
        }
        apply(conn)?;
        mark_schema_versions(conn, &[(module, target)])
    })
}

/// 参数绑定查询列是否存在（不拼表名进 SQL，也不限表名白名单）。
pub(crate) fn column_exists(
    conn: &Connection,
    table: &str,
    column: &str,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        params![table, column],
        |row| row.get::<_, i64>(0).map(|n| n != 0),
    )
}

/// 缺列时执行 `ALTER TABLE {table} ADD COLUMN {column_def}`。
/// `table`/`column` 只接受 ASCII 字母数字下划线，`column_def` 由调用方给常量字面量。
pub(crate) fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    column_def: &str,
) -> Result<()> {
    let valid_ident =
        |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid_ident(table) || !valid_ident(column) || column_def.trim().is_empty() {
        bail!("非法的补列标识或定义：{table}.{column}");
    }
    if !column_exists(conn, table, column)? {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column_def}"))?;
    }
    Ok(())
}

/// 嵌套事务隔离：已在外层事务里时，内层闭包包在独立 SAVEPOINT 中执行。
/// 内层中途报错只回滚到该 SAVEPOINT，不把半截 SQL 写进外层事务；外层可自行决定
/// 忽略内层错误继续提交其余部分。名称只含常量前缀与原子序号（非用户输入）。
fn run_in_nested_savepoint<T, E>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<rusqlite::Error>,
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);

    let name = format!("gw_db_tx_{}", SEQ.fetch_add(1, Ordering::Relaxed));
    conn.execute_batch(&format!("SAVEPOINT {name}"))?;
    match f(conn) {
        Ok(out) => {
            if let Err(error) = conn.execute_batch(&format!("RELEASE {name}")) {
                let _ = conn.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
                return Err(E::from(error));
            }
            Ok(out)
        }
        Err(error) => {
            let _ = conn.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
            Err(error)
        }
    }
}

/// 可重入事务：不在事务里时开 `unchecked_transaction` 并提交；已在外层事务里用
/// SAVEPOINT 隔离，内层失败回滚内层而不污染外层。
pub(crate) fn with_transaction<T, E>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<rusqlite::Error>,
{
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    } else {
        run_in_nested_savepoint(conn, f)
    }
}

/// 可重入 IMMEDIATE 写事务：不在事务里时开 `BEGIN IMMEDIATE`（进事务即拿写锁，
/// `busy_timeout` 正常重试，事务内读的是最新已提交快照）；已在外层事务里用
/// SAVEPOINT 隔离，内层失败回滚内层而不污染外层。
pub(crate) fn with_immediate_transaction<T, E>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<rusqlite::Error>,
{
    if conn.is_autocommit() {
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    } else {
        run_in_nested_savepoint(conn, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_schema_fast_path_skips_apply_when_current() {
        let conn = Connection::open_in_memory().unwrap();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        assert!(!schema_versions_current(&conn, &[("demo", 1)]).unwrap());
        ensure_module_schema(&conn, "demo", 1, |conn| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            conn.execute_batch("CREATE TABLE demo_item(id INTEGER)")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(schema_versions_current(&conn, &[("demo", 1)]).unwrap());

        // 已达标时不再执行建表闭包，也不再开写事务。
        ensure_module_schema(&conn, "demo", 1, |_| {
            anyhow::bail!("已达标时不应再执行迁移");
        })
        .unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(!schema_versions_current(&conn, &[("demo", 2)]).unwrap());
    }

    #[test]
    fn nested_transactions_roll_back_only_inner_writes_on_error() {
        for use_immediate in [false, true] {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch("CREATE TABLE items(v INTEGER NOT NULL)")
                .unwrap();
            let outer = |conn: &Connection| -> anyhow::Result<()> {
                conn.execute("INSERT INTO items VALUES(1)", [])?;
                // 内层先写一行再报错：外层捕获后应只回滚这半截内层写入。
                let inner_failed = if use_immediate {
                    with_immediate_transaction(conn, |c| -> anyhow::Result<()> {
                        c.execute("INSERT INTO items VALUES(99)", [])?;
                        anyhow::bail!("内层主动失败")
                    })
                } else {
                    with_transaction(conn, |c| -> anyhow::Result<()> {
                        c.execute("INSERT INTO items VALUES(99)", [])?;
                        anyhow::bail!("内层主动失败")
                    })
                };
                assert!(inner_failed.is_err());

                // 内层成功路径应随外层一起提交。
                if use_immediate {
                    with_immediate_transaction(conn, |c| -> anyhow::Result<()> {
                        c.execute("INSERT INTO items VALUES(2)", [])?;
                        Ok(())
                    })?;
                } else {
                    with_transaction(conn, |c| -> anyhow::Result<()> {
                        c.execute("INSERT INTO items VALUES(2)", [])?;
                        Ok(())
                    })?;
                }
                conn.execute("INSERT INTO items VALUES(3)", [])?;
                Ok(())
            };
            let result = if use_immediate {
                with_immediate_transaction(&conn, outer)
            } else {
                with_transaction(&conn, outer)
            };
            result.unwrap();
            let values: Vec<i64> = {
                let mut stmt = conn.prepare("SELECT v FROM items ORDER BY v").unwrap();
                stmt.query_map([], |row| row.get(0))
                    .unwrap()
                    .map(|r| r.unwrap())
                    .collect()
            };
            assert_eq!(values, vec![1, 2, 3], "immediate={use_immediate}");
            assert!(conn.is_autocommit());

            // 外层整体失败时，所有内外层写入都应回滚干净。
            let outer_fail = if use_immediate {
                with_immediate_transaction(&conn, |c| -> anyhow::Result<()> {
                    c.execute("INSERT INTO items VALUES(4)", [])?;
                    let _ = with_transaction(c, |ic| -> anyhow::Result<()> {
                        ic.execute("INSERT INTO items VALUES(5)", [])?;
                        Ok(())
                    });
                    anyhow::bail!("外层失败")
                })
            } else {
                with_transaction(&conn, |c| -> anyhow::Result<()> {
                    c.execute("INSERT INTO items VALUES(4)", [])?;
                    let _ = with_immediate_transaction(c, |ic| -> anyhow::Result<()> {
                        ic.execute("INSERT INTO items VALUES(5)", [])?;
                        Ok(())
                    });
                    anyhow::bail!("外层失败")
                })
            };
            assert!(outer_fail.is_err());
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 3, "外层回滚后不应残留新行 immediate={use_immediate}");
            assert!(conn.is_autocommit());
        }
    }

    #[test]
    fn open_connection_read_only_does_not_create_or_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("sample.db");
        // 只读打开不建父目录、不建库文件
        assert!(open_connection(&path, &DbOpenOptions::read_only()).is_err());
        assert!(!path.exists());

        {
            let rw = open_connection(&path, &DbOpenOptions::read_write()).unwrap();
            rw.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES(1);")
                .unwrap();
        }
        let ro = open_connection(&path, &DbOpenOptions::read_only()).unwrap();
        assert!(ro.execute("INSERT INTO t VALUES(2)", []).is_err());
        let journal: String = ro
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal, "wal", "只读打开不应改变源库 journal mode");
    }

    #[test]
    fn plain_key_mode_does_not_set_key_on_encrypted_db() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("enc.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(
                None,
                "key",
                "x'000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20'",
            )
            .unwrap();
            conn.execute_batch("CREATE TABLE secret(v); INSERT INTO secret VALUES(1);")
                .unwrap();
        }
        let plain = open_connection(&path, &DbOpenOptions::plain_read_write()).unwrap();
        assert!(
            plain
                .query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
                .is_err(),
            "Plain 模式绝不能给加密库设置密钥"
        );
    }

    #[test]
    fn ensure_column_checks_identifier_and_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE items(id INTEGER);")
            .unwrap();
        ensure_column(&conn, "items", "note", "note TEXT NOT NULL DEFAULT ''").unwrap();
        ensure_column(&conn, "items", "note", "note TEXT NOT NULL DEFAULT ''").unwrap();
        assert!(column_exists(&conn, "items", "note").unwrap());
        assert!(ensure_column(&conn, "items; DROP TABLE items", "x", "INTEGER").is_err());
        assert!(ensure_column(&conn, "items", "bad-col", "INTEGER").is_err());
        assert!(ensure_column(&conn, "items", "x", "").is_err());
        let count: i64 = conn
            .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn with_transaction_rolls_back_and_reenters() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t(x INTEGER);").unwrap();
        let failed: anyhow::Result<()> = with_transaction(&conn, |c| {
            c.execute("INSERT INTO t VALUES(1)", [])?;
            anyhow::bail!("故意失败");
        });
        assert!(failed.is_err());
        let count: i64 = conn
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "闭包失败必须整体回滚");

        // 外层事务内再调 with_transaction 不应报嵌套 BEGIN
        let tx = conn.transaction().unwrap();
        with_transaction(&tx, |c| {
            c.execute("INSERT INTO t VALUES(2)", [])?;
            Ok::<(), rusqlite::Error>(())
        })
        .unwrap();
        tx.commit().unwrap();
        let count: i64 = conn
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn ensure_module_schema_immediate_second_connection_sees_fresh_commit_and_skips_apply() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("concurrent-schema.db");
        // WAL 切换必须在主线程串行完成：SQLite 并发切入 WAL 时第二连接会不走 busy
        // handler 直接返回 SQLITE_BUSY，若放进子线程 panic 会把对端永久卡在 Barrier 上。
        let open_conn = || -> Connection {
            let conn = Connection::open(&path).unwrap();
            conn.busy_timeout(Duration::from_secs(30)).unwrap();
            conn.execute_batch("PRAGMA journal_mode = WAL").unwrap();
            conn
        };
        let c1 = open_conn();
        let c2 = open_conn();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let applied = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        // 子线程进闭包先过 Barrier（此前无任何可 panic 步骤），Barrier 后的锁等待受
        // 30 秒 busy_timeout 约束，任何失败都走返回值而不是把对端挂死。
        let run = |conn: Connection,
                   barrier: std::sync::Arc<std::sync::Barrier>,
                   applied: std::sync::Arc<std::sync::atomic::AtomicUsize>|
         -> Result<()> {
            barrier.wait();
            ensure_module_schema(&conn, "demo-module", 3, |c| {
                applied.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                c.execute_batch("CREATE TABLE IF NOT EXISTS demo_t(x INTEGER)")?;
                Ok(())
            })
        };
        let h1 = std::thread::spawn({
            let (barrier, applied) = (barrier.clone(), applied.clone());
            move || run(c1, barrier, applied)
        });
        let h2 = std::thread::spawn({
            let applied = applied.clone();
            move || run(c2, barrier, applied)
        });
        h1.join().unwrap().unwrap();
        h2.join().unwrap().unwrap();

        assert_eq!(
            applied.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "IMMEDIATE 事务内二次确认必须看到另一连接已提交的版本并跳过迁移"
        );
        let check = Connection::open(dir.path().join("concurrent-schema.db")).unwrap();
        assert!(schema_versions_current(&check, &[("demo-module", 3)]).unwrap());
        assert!(!schema_versions_current(&check, &[("demo-module", 4)]).unwrap());
    }
}
