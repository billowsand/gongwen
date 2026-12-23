# 安全存储门面与后台任务守卫统一设计（架构统一阶段 2）

日期：2026-12-24

本文是 `docs/architecture-unification-plan-2026-12-24.md` 阶段 2 的设计与落地记录。目标：把分散在 `storage.rs`、`vault.rs`、`data_backup.rs` 与各业务 Store 里的槽位名单、GWA2 密封读写、SQLCipher 开库参数、补列/迁移事务、后台任务句柄注入样板各收口成一处，消除已证实的行为漂移，同时**严格保持磁盘格式、密钥派生和 AAD 字节不变**。

## 一、不可更改的兼容底线

1. **GWA2 AAD 字节与封套布局不变**：
   - 封套仍为 `magic(4) ‖ nonce(12) ‖ ciphertext+tag`，`GWA2` 魔数不变；
   - AAD 仍为 `format!("gongwen-resource-v2\0{slot}\0{kind}\0{logical_id}")`，其中 `slot` 为 `"0"`（真实）/ `"1"`（诱饵）；
   - 8 种 kind 字符串（`config`/`api`/`pi`/`image`/`mermaid`/`ime`/`skill`/`log`）一字不改。`SlotStorage` 与 `vault::write_path` / `read_path` 内部统一由 `resource_kind_for_path(path)` 推导 kind，不再让业务调用方手传 kind 字符串（已核对全部现存调用点字面值与 `resource_kind_for_path` 推导结果一致；`images.rs` 已经在用该函数推导）。
   - 逻辑 ID 计算（`resource_identity` 基于 canonicalize 相对路径首段判断槽位并剥 `alt-`）不变。
2. **SQLCipher 原始密钥语句不变**：必须继续用 `conn.pragma_update(None, "key", format!("x'{hex}'"))`（rusqlite 生成 `PRAGMA key = "x'<hex>'"`），不能改用 `hexkey` 或绑定参数（会走 PBKDF2 派生出不同的密钥）。`apply_db_key` 与 `vault::apply_key_with` 收敛到同一个底层函数 `platform::db::apply_raw_dek`。
3. **槽位物理映射不变**：槽位共享同一个 `config_dir()` 平级目录，不加槽位子目录；诱饵槽统一 `alt-` 前缀（`DECOY_PREFIX`），`slot_file_for` / `slot_relative_name` 行为保留（补 `alt-` 重复前缀防呆校验时注意：内部所有调用方传的都是逻辑名，不改既有签名语义）。共享文件 `vault.dat`、非槽目录 `recovery/` 保持共享、不加 `alt-`。
4. **非 SQLCipher / 特殊开库语义不被误套**：
   - `pi_agent/recovery.rs` 的 `host-owner.lock` 是 Node host 的 SQLite 排他锁文件，**绝不**上 `PRAGMA key` / WAL / GWA2 密封（继续列入 `is_transient_private_file`）；
   - `data_backup::validate_plain_database` 校验备份包解出的明文库，走显式明文模式（`DbKeyMode::Plain`）；
   - `data_backup::snapshot_database` 需要 `READ_WRITE` + key 但不改源库 journal mode（`journal_wal: false`）；
   - `task_assistant::Store::open_read_only` 用 `SQLITE_OPEN_READ_ONLY`，不设 `journal_mode=WAL`、不建目录、不跑 DDL；
   - `vault::migrate_database` / `verify_database_file` / `database_matches` 继续用显式 DEK + 显式 active 探测形态，`vault::export_database` 的 `ATTACH ... KEY "x'..'"` 内联字面量写法保持不动。
5. **`user_version` 档位不回退、不重编号**：共享 `manuscripts.db` 的 `user_version` 已被 `sync::migrate` 推到 `8`。`ManuscriptStore::migrate` 的 v1..v6 历史判断与 `sync::migrate`（`>=8`）保持原版本号；本次只给非事务 DDL/补列包事务，不新增与历史冲突的 `user_version` 档位（增量结构维护继续走幂等 `ensure_schema`，或在 `>8` 的新档位登记）。

## 二、现状审查确认的已证实问题（阶段 2 要一并修掉）

### 2.1 后台 worker 句柄注入破坏 `unlock_id`（数据正确性缺陷）
- `vault::set_key_handle_for_slot` 每次调用都生成新的随机 `unlock_id`，并：
  - 在 `#[cfg(test)]` 下只写当前 worker 线程的 `TEST_KEY_HANDLE`；
  - 在**非 test 生产构建**下直接写**进程全局** `KEY_HANDLE`（`tabs.rs:1349` `start_draft_document_import`、`tabs.rs:1425` `start_draft_image_import` 无条件调用！）。
- 后果一：worker 注入后调 `workspace_matches(Some(&父线程句柄), slot)` 比 `same_unlock`（比 `unlock_id`）必返回 `false` —— 加密工作区下文档/图片导入与部分后台任务必然误判「工作区已变化/已锁定」而拒绝工作。
- 后果二：`tabs.rs` 生产代码在 worker 里调它覆盖全局 `KEY_HANDLE`，会**把其它持有原句柄的组件的 `same_unlock` 全部打失效**（例如 `ExportPolicy` 保存导出密码、`app/export_devices.rs` 的审批写入、`export/protection.rs` 的 `same_unlock` 校验）。
- 正确原语已存在：`set_thread_key_handle`（原样克隆完整 `KeyHandle`，保留 `unlock_id`）目前只在导出 `launch_session_job` 的 `#[cfg(test)]` 分支用；`TEST_KEY_HANDLE` 只在 `cfg(test)` 生效，生产 worker 没有线程局部句柄机制。
- **修法**：
  - 在 `vault.rs` 增加**全构建生效**的线程局部句柄覆盖 `WORKER_KEY_HANDLE: RefCell<Option<KeyHandle>>`（生产与测试共用同一读取优先级：worker TLS 覆盖 → test 的 `TEST_KEY_HANDLE` → 全局 `KEY_HANDLE`），提供 `pub(crate) fn set_worker_key_handle(handle: Option<KeyHandle>)`（或 RAII `WorkerKeyHandleScope`， Drop 恢复/清空，防线程复用泄漏——worker 都是一次性 `thread::spawn`，`Drop` 清理更稳）；
  - `set_key_handle_for_slot` 保持给主线程解锁/启用流程用的原语义，但**后台 worker 一律改用保留 `unlock_id` 的完整 `KeyHandle` 克隆注入**（`set_thread_key_handle` 内部改调全构建可用的 worker 句柄注入，测试语义不变）；
  - 移除 `tabs.rs` 两处生产 worker 内的 `set_key_handle_for_slot`（改注入捕获的 `workspace_unlock: Option<KeyHandle>` 完整克隆 + 测试配置目录注入），消除污染全局句柄与 `unlock_id` 失配。
  - 修正测试态「在新 worker 线程里先 `key_handle()` 再 `set_key_handle_for_slot`」的无效写法（`sync_io.rs:788`、`detail.rs:1177`），统一由后台任务助手从**父线程**捕获 `KeyHandle` 与测试配置目录注入 worker。

### 2.2 多套手写名单（单表派生收口）
当前已核对的名单清单：
- 密封文件：`storage::SEALED_FILE_NAMES`（10 项，唯一源）；`SEALED_JSON_NAMES`（6 项手抄子集，非派生，新增文件时与 `SEALED_FILE_NAMES` 双向漏配会导致「永不密封」或「密文读不了」）；`wipe_slot_files` 局部 `FILES`（11 项手抄 = `manuscripts.db` + 10 项）。
- 目录名单 7 目录集合 `{apis, images, ime, logs, mermaid-cache, pi, skills}` 手写 3 遍（`wipe_slot_files::DIRS`、`APP_MANAGED_DIRS`、`harden_permissions` 匿名数组）；`APP_MANAGED_FILES`（9 项）是 `SEALED_FILE_NAMES` 减 `config.json` 的手抄版。
- vault 过程式目录名单：
  - `["pi", "ime", "skills", "logs"]` 同一数组字面写 3 遍（`:986`、`:1418`、`:1511`）；
  - `["apis", "pi", "ime", "skills", "logs"]`（5 项）在 `slot_has_encrypted_data`（`:1307`）；
  - `"apis"` 单独处理字面写于 `:953,1373,1515`（只扫顶层文件）；
  - 根目录动态副本模式 `config.json.*` / `apis.json.bak`：vault 迁移用 `ends_with("apis.json.bak")`，`wipe_slot_files` 用 `name == "apis.json.bak"`（宽度不一致！统一成一个判定函数）。
- `resource_dirs()` 的 `images`（跳过公开帮助截图）与 `mermaid-cache`：迁移/解封只扫顶层文件，`slot_has_encrypted_data` 却递归嗅探 —— 若子目录里有密文会「探测判有密文、迁移/解封漏处理」。统一 `SlotCatalog` 目录策略（顶层 or 递归）后对齐。
- `data_backup.rs` 手写双槽 DB 名（`:262,294,758`）、手写 `alt-` 判断（`:823,1055,1067,1169`）、`DECOY_LOG_DIR = "alt-logs"`、`PRIVATE_RESOURCE_DIRS` 12 项手抄 `alt-` 全名表、`is_database_sidecar` 手写 6 个库文件名、`"vault.dat"`、`vault.pending-disable` 字面量等。
- `SlotCatalog` 设计：一张逻辑条目表 `SLOT_CATALOG: &[SlotEntry]`，每项含：
  - `logical: &'static str`（逻辑相对名，如 `"config.json"`、`"manuscripts.db"`、`"pi"`）；
  - `kind: EntryKind`（`Database` / `SealedFile` / `PrivateDir` / `ResourceDir` / `SharedFile` 等）；
  - 策略标志：是否固定密封、是否 JSON 密封读写（`SEALED_JSON_NAMES` 从表过滤派生）、是否在 `workspace_has_existing_data` 计数（排除 `config.json`）、是否整棵擦除、Unix 权限收紧（0700）、备份可见性（是否排除/要求密文）、目录遍历深度（顶层/递归）、公开帮助图例外标记、停用解密时的动作（解回明文 / 直接安全擦除——`.zip-password`/`.export-password`/`.export-devices` 三件套）。
  - 对外暴露派生访问函数（返回迭代器或切片常量）替代散落的字面数组；`DECOY_PREFIX`、`manuscripts.db`、`vault.dat` 等导出单一常量供 `data_backup.rs` 等复用。所有派生结果与今天实际生效集合的等价性用单元测试逐项断言，**不改变任何既有擦除/迁移/备份过滤结果**（除明确记录的对齐点：`wipe_slot_files` 顺带清理 `-journal` 后缀与统一 `.bak` 判定宽度，均属安全清理侧收紧、无数据风险）。

### 2.3 绕过 `write_path`/`read_path` 的自拼密封读写（收口到 `SlotStorage`）
- 典型绕过点：`sealed_json.rs`（无 `max_bytes` 上限 `fs::read` + 自判名单 + 名单外直接明文写绕过 fail-closed）、`agent/apidef.rs` `read_service_file`（无上限 `fs::read`）、`storage.rs` 的 `load_remembered_zip_password`、`app/export_devices.rs`、`export/protection.rs`（16 KiB/4 KiB 上限卡封套而非明文、`same_unlock` 手写检查）、`images.rs` `read_managed_file_limited`。
- `SlotStorage` 提供：
  - 构造：`SlotStorage::current()`（捕获当前槽位 + 当前 `KeyHandle` 快照）、`SlotStorage::with_handle(handle: KeyHandle)`（绑定指定句柄，后台任务用）、`SlotStorage::unlocked_for(slot: DataSlot)`（无句柄/普通模式，仍走 fail-closed 检查）。
  - 路径方法：`file(&self, logical: &str) -> Result<PathBuf>`（走 `slot_file_for(self.slot(), logical)`，强制槽位隔离）。
  - 读写方法（kind 全部由 `resource_kind_for_path` 内部推导）：
    - `read(&self, path, max_plain_bytes)`：底层复用 `vault` 的 `read_path_with_handle(path, max_plain_bytes, handle_opt)`——读盘上限卡 `max_plain_bytes + SEALED_FILE_OVERHEAD`，密文用 `self.handle`（不是全局 `key_handle()`！）解 GWA2（兼容 GWA1），解密后再卡明文长度；明文原样返回（保留迁移窗口兼容）。对仍需 `same_unlock` 的敏感写（`.export-password`、`.export-devices`）在 `SlotStorage` 或原语内提供显式 `verify_handle_unlock` 参数/选项。
    - `write(&self, path, plain)` / `write_replacing(&self, path, plain)`：复用 vault 内部 `write_path_with_handle`，用 `self.handle` 写 GWA2；无句柄走原 fail-closed 普通工作区检查；保留 ≤1 MiB 旧密文可解预检（`write_replacing` 跳过）与原子写 `0600`/目录 `0700`。
    - `read_json` / `write_json`：`sealed_json` 改由 `SlotStorage` + 名单校验实现，加合理体积上限（例如 `MAX_JSON_BYTES = 64 MiB`），`SEALED_JSON_NAMES` 名单外若属 `SEALED_FILE_NAMES` 也只允许密封写（修复 `sealed_json::write_json` 对密封文件但非 JSON 名单时写明文的隐患——当前调用方都传 6 项内，行为不变）。
  - 不强行替换有复杂特殊语义的 `storage::load` 损坏留底流程和 `recover_environment_policy` 绕过 `writes_blocked` 的恢复写入（保留原实现，但让它们的 `open_path_bytes`/`seal_path_bytes` kind 走统一推导）。

### 2.4 统一 DB 开库（`platform::db::open_connection`）与事务化迁移
- 新增统一开库入口（`src/platform/db.rs`）：
  ```rust
  pub(crate) enum DbKeyMode { CurrentSlot, Plain, RawDek([u8; 32], bool) } // 具体按需要最小化
  pub(crate) struct DbOpenOptions {
      pub access: DbAccess,            // ReadWrite / ReadOnly（决定 open flags 与是否建目录）
      pub busy_timeout_ms: u32,        // 业务统一默认 10_000
      pub journal_wal: bool,           // 读写业务库默认 true；只读/快照 false
      pub foreign_keys: bool,          // 业务默认 true
      pub key_mode: DbKeyMode,         // CurrentSlot 调 apply_db_key；Plain 不调 key
  }
  ```
  - 顺序严格固定：建父目录（`create_parent_dir` 且非 `:memory:`）→ open → **立即应用 key**（任何 PRAGMA/读写/事务之前）→ `busy_timeout` → `foreign_keys` →（仅读写且 `journal_wal`）`journal_mode = WAL`。
  - `apply_db_key` 保留签名与语义（无句柄或 `!db_active` 不动），内部与 `vault::apply_key_with` 共用 `apply_raw_dek(conn, dek: &[u8; 32])`（`pragma_update(None, "key", format!("x'{}'", hex_encode))`）。
- 迁移点（保持各 Store 对外签名不变）：
  1. `platform::db::Db::open`（供 `ManuscriptStore`）改用 `open_connection`（`busy_timeout_ms` 统一为 10_000ms，消除 2s 与 10s 混用导致的偶发 `database is locked`）；
  2. `KnowledgeStore::open`、`LexiconStore::open`、`WikiStore::open`（补上原本漏掉的 `create_dir_all`，统一由 `open_connection` 处理）、`resources::init_at`、`task_assistant::Store::open`、`agent/writing/store.rs` `connect`；
  3. `task_assistant::Store::open_read_only` 用 `DbAccess::ReadOnly`（`journal_wal: false`、`create_dir: false`，保留不建表语义）；`lexicon/scan.rs` 纯 SELECT 连接用 `open_connection`（保持 `journal_wal: false`，`access` 选只读 flag——测试覆盖 `lexicon::scan`）；
  4. `data_backup::snapshot_database`（`ReadWrite` flags、`journal_wal: false`、`foreign_keys: false`）与 `validate_plain_database`（`DbKeyMode::Plain`）接入统一开库；
  5. 不迁移：`pi_agent/recovery.rs` `host-owner.lock`、`vault` 形态迁移/探测三处（它们通过共用 `apply_raw_dek` 已消除 SQL 拼 key 重复）。
- 事务化迁移与通用补列助手（`platform::db`）：
  - `pub(crate) fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool>`：用 `SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)` 参数绑定查询——替换 `manuscript.rs` 里硬编码 2 表白名单的私有 `column_exists`、`registry.rs` 私有副本、`task_assistant/store.rs` 两份探测 SQL。消除表名拼接 SQL 字符串。
  - `pub(crate) fn ensure_column(conn: &Connection, table: &str, column: &str, column_def: &str) -> anyhow::Result<()>`：校验 `table`/`column` 只含 `[A-Za-z0-9_]`，`column_exists` 为 false 才 `ALTER TABLE {table} ADD COLUMN {column_def}`（不吞 `duplicate column` 错误字符串——仓库现状本就不用字符串匹配，保持参数/类型化校验）。
  - `pub(crate) fn with_transaction<T>(conn: &Connection, f: impl FnOnce(&Connection) -> anyhow::Result<T>) -> anyhow::Result<T>`：若 `conn.is_autocommit()` 为 true 则开 `unchecked_transaction` 执行并 `commit`，否则（已在外层事务内）直接执行 `f(conn)`（可重入，避免嵌套 BEGIN 报错）。用它统一包裹：
    - `ManuscriptStore::migrate` 中 v1/v2/v3/v4/v5/v6 各档 DDL/DML 与 `PRAGMA user_version = N`（同一档原子提交；不改 `version` 快照比较语义），以及后续幂等 `ensure_*` 批次的整体事务包裹（注意：`sync::migrate` 自带 `conn.transaction()` 必须留在上述包裹事务**之外**调用，或者让它也走 `with_transaction`——`sync::migrate` 用的是 `&mut Connection` 的 `conn.transaction()`，在已有事务里会报嵌套 BEGIN，所以 `ManuscriptStore::migrate` 里先跑事务化的 v1..v6 + 非版本化 `ensure_*`（用 `with_transaction`），最后再单独调 `sync::migrate(&mut self.conn ...)`，或者先调 `sync::migrate` 再跑 `with_transaction` 包裹段；按现有顺序：v1..v6 → 12 个 `ensure_*`（包进一个 `with_transaction`）→ 最后 `sync::migrate` 保持事务外调用，行为等价且各段原子）。
    - `registry::ensure_schema`（DDL + 4 个 `ALTER` 一个事务）与 `task_assistant::Store::open`（`DDL` + `migrate_task_columns` + `migrate_source_columns` 一个事务）。
    - `ensure_knowledge_schema` 的补列也改用 `platform::db::ensure_column` 并在事务中执行（`ensure_knowledge_schema` 若被外层事务包裹，`with_transaction` 可重入保证不炸）。`agent/writing/store.rs` 的建表语句与查询分离或保留幂等建表但包事务（保持 `load_at` 行为兼容：建表放事务内一次跑完）。
  - `Db` 原有 `transaction` / `apply_migrations`：若仍无生产调用方，评估接入或加明确测试覆盖说明（不让 `#[allow(dead_code)]` 掩盖未接线门面；可让 `apply_migrations` 被测试和新代码使用，或在文档记录保留原因）。

### 2.5 强制 `WorkspaceGuard` 的后台任务助手（`GongwenApp`）
基于阶段 1 的 `spawn_background_task` 升级，收口 worker 上下文注入与主线程守卫，替换 7 处手写 spawn 注入样板：
- 新增（或扩展 `spawn_background_task` 为默认强制守卫）：
  ```rust
  pub(crate) fn spawn_guarded_task<R: Send + 'static>(
      &mut self,
      ctx: &egui::Context,
      work: impl FnOnce(WorkerContext) -> R + Send + 'static,
      on_done: impl FnOnce(&mut GongwenApp, R) + 'static,
      on_stale: impl FnOnce(&mut GongwenApp, R) + 'static,
  )
  ```
  - 提交时（主线程）自动捕获：
    - `WorkspaceGuard::capture()`（含 `slot` 与 `KeyHandle` 快照，校验 `current_slot`/`writes_blocked`/`same_unlock`）；
    - 当前线程测试配置目录（`#[cfg(test)]`）。
  - worker 启动时（全构建生效）通过 RAII `WorkerContext` 把捕获的 `KeyHandle`（完整克隆，**不改 `unlock_id`、绝不写全局 `KEY_HANDLE`**）和测试配置目录注入本线程，闭包结束 `Drop` 清理；`work` 内调 `key_handle()` / `config_dir()` / `read_path` / `write_path` / `open_connection` 都自动使用父线程捕获的句柄与工作区目录。
  - 主线程收到完成消息时，框架**先强制 `guard.verify()`**：
    - 通过 → 调 `on_done(app, result)`；
    - 不通过（切槽/锁定/重新解锁/写入暂停）→ 不执行 `on_done`（杜绝晚到结果写入新工作区状态或误弹 remembered password 写盘），改调 `on_stale(app, result)`（默认实现可丢弃结果并写中性提示；需要回滚临时资源的调用方如研究报告文件夹在 `on_stale` 里 `discard_refs(&created_images)`）。
  - 提供不带 `work` 参数注入糖或保留原 `spawn_background_task` 薄包装（内部转调 `spawn_guarded_task`，默认 `on_stale` 写状态栏提示并记录日志），让现有调用方自动获得守卫，再逐个迁移手写 `thread::spawn` + 注入样板的任务：
    - `tabs.rs` `start_draft_document_import` / `start_draft_image_import`（修掉生产污染全局句柄 bug；同时补上主线程完成侧守卫——注意现有主线程 `jobs.rs` 在标签已关闭时有 `discard_refs` 回滚逻辑，迁移时保留该回滚分支，在 handler 或 on_stale 中继续按标签存活情况回滚未引用图片/插入，避免泄漏资源引用）；
    - `jobs.rs` `knowledge_confirm_import`（worker 内 `KnowledgeStore::open` 移到守卫检查之后；主线程 `ImportFinished` 补工作区/任务代次核对，不串改其它批次状态）；
    - `manuscript_ui/sync_io.rs` `pump_document_imports`、`prepare_import_manuscript`、`confirm_import`（修掉 worker 内自取句柄注入的无效代码；`poll_import_preparation`、`apply_manuscript_import_done`、`finish_document_import` 在接收结果前显式核对 `WorkspaceGuard` / 工作区槽位，防止切槽后晚到预览或导入写入新槽界面/库）；
    - `manuscript_ui/detail.rs` `start_research_folder_import` 与 `pi_skill_manager/mod.rs` 目录导入改用统一助手（去掉手写注入块）；
    - `draft_page/paste.rs` 的测试目录注入样板（评估是否纳入统一上下文或保留局部，先保证测试通过）。
  - 保留 `ImportSession` 自身的泵与守卫（它已在主线程校验 `WorkspaceGuard`），但把它 worker 的测试目录/句柄需求核对一遍，保证在并行测试下一致。

## 三、实施批次与测试计划

- **批次 2A（句柄注入正确性 + `SlotStorage` + `write_path`/`read_path` kind 内部推导）**：
  - `vault` worker 线程局部句柄（全构建）+ RAII 守卫；修复 `tabs.rs` 两处生产 `set_key_handle_for_slot`；`set_thread_key_handle` 走统一 worker 注入。
  - `vault` 新增 `read_path_with_handle` / `write_path_with_handle` / `write_path_replacing_with_handle`，kind 由 `resource_kind_for_path` 内部推导（`write_path`/`read_path` 移除 `kind: &str` 参数并全量更新调用点，消除手传 kind）。
  - 新增 `src/storage/slot_storage.rs`（或 `src/vault/slot_storage.rs`，放在 `src/storage/slot_storage.rs` 并在 `storage.rs` 声明 `pub(crate) mod slot_storage`）：`SlotStorage` 包装句柄+槽位，`read`/`write`/`write_replacing`/`read_json`/`write_json`。
  - 迁移 `sealed_json.rs`（补 `max_bytes` 与名单派生）、`agent/apidef.rs`（`read_service_file`、旧 `apis.json` 迁移）、`app/export_devices.rs`、`export/protection.rs` 的 `.export-password` 读写、`images.rs` 密封文件读写助手到统一原语/`SlotStorage`（保留各自上限与 `same_unlock` 语义）。
  - 测试：GWA2 固定向量/字节兼容（同一 DEK/路径/明文经旧 `seal_path_bytes` 与 `SlotStorage` 产出的封套能互相解）、kind 不可由调用方传错、切槽/换句柄后 `SlotStorage` 拒绝跨槽写、后台 worker 句柄注入后 `same_unlock` 保持、`tabs.rs` worker 注入不改全局 `KEY_HANDLE`。
- **批次 2B（`SlotCatalog` 单表名单派生）**：
  - `src/storage/slot_catalog.rs`：单表 `SLOT_CATALOG` + 派生函数；`SEALED_FILE_NAMES`、`SEALED_JSON_NAMES` 改为派生（`const` 兼容：保留 `SEALED_FILE_NAMES` 常量值或由单表宏/常量构造，外部以 `&[...]` 使用处改为函数/常量切片，编译期或测试校验集合）；`SEALED_JSON_NAMES` 从同一表条目属性派生并加测试断言 `SEALED_JSON_NAMES ⊂ SEALED_FILE_NAMES`。
  - `storage.rs` `wipe_slot_files`/`APP_MANAGED_DIRS`/`APP_MANAGED_FILES`/`harden_permissions`/`workspace_has_existing_data`、动态副本模式判定函数统一走 `slot_catalog`；`vault.rs` 的私有目录数组、`apis` 目录、探测/迁移/解封/擦除名单与副本判定全部替换为 `slot_catalog` 派生；`data_backup.rs` 的 `alt-` 字面量、双槽 DB 名、`DECOY_LOG_DIR`、sidecar 名单、`PRIVATE_RESOURCE_DIRS` 改由 `DECOY_PREFIX` 与 `SlotCatalog` 派生。
  - 测试：各派生名单与基线快照集合完全相等（固化期望集合防误删）、`SEALED_JSON_NAMES ⊆ SEALED_FILE_NAMES`、每槽 `slot_file_for` 映射与 `slot_relative_name` 互逆、诱饵/真实槽擦除互不误伤、备份排除规则快照不变。
- **批次 2C（统一 DB 开库与事务化迁移）**：
  - `platform/db.rs`：`open_connection`、`DbOpenOptions`、`apply_raw_dek`（`apply_db_key` 与 `vault::apply_key_with` 共用）、`column_exists`、`ensure_column`、可重入 `with_transaction`。
  - 迁移第 2.4 节列出的各 Store 开库点；事务化 `ManuscriptStore::migrate` 非 sync 段、`registry::ensure_schema`、`task_assistant` 建表补列、`ensure_knowledge_schema` 补列；`manuscript.rs` 私有限白名单 `column_exists` 删除改用统一参数绑定版。
  - 测试：SQLCipher 加密库开库与 `apply_db_key` 原始 hex key 格式测试；旧 schema（低 `user_version`、缺列的 `document_registry` / `tasks` / `task_sources` / `knowledge_docs` 表）重开迁移后数据保留且幂等；补列中途失败不留半截事务（注入失败模拟）；`open_read_only` 不建表、不改 journal mode；`validate_plain_database` 明文校验不受全局句柄影响；`host-owner.lock` 测试不受影响；全量 manuscript/lexicon/wiki/knowledge/task/resources/data_backup/vault/gate 测试。
- **批次 2D（强制守卫的后台任务助手迁移）**：
  - `spawn_guarded_task` 落地；迁移 2.5 节列出的手写 spawn 注入与 `spawn_background_task` 调用点；补齐结果接收侧 `WorkspaceGuard` / 槽位核对（`finish_document_import`、`poll_import_preparation`、`apply_manuscript_import_done`、`KnowledgeJob::ImportFinished`、文档/图片插入完成 handler 的切槽守卫与资源回滚保留）。
  - 测试：切槽后晚到的文档导入/研究报告/稿件预览结果不写入新槽、不改 `manuscript_import_preview`、不写 `.zip-password`；测试并行下 worker 读到父线程测试配置目录与同一 `unlock_id` 句柄。
- **阶段末验收**：`cargo fmt --all -- --check`、默认与 `--features ai` 两套 `cargo check --all-targets` 与 `cargo clippy`（零新增告警，基线 25 条）、两套串行全量测试（除既有 `ribbon_output_does_not_scroll_when_the_row_fits` 基线失败外全绿）、Node `pi-host` 与离线判据测试、Python 自检 30/30、`cargo build --release --locked`；更新跟踪表与本设计文档后显式按路径提交。

## 四、明确不做的事

- 不改 SQLCipher raw key 语句格式、不改 GWA1/GWA2 AAD 字符串与封套魔数、不改槽位目录名（`alt-` 平级前缀）与密文文件名、不改 Node host `encryption.mjs`（其固定 kind `"pi"` 与 Rust 推导保持一致）。
- 不给 `host-owner.lock` 或 `validate_plain_database` 强行套当前密钥；不改变 `config.json` 损坏留底与锁屏环境恢复的专门语义。
- 不借本阶段做大规模数据库分库或版本表重构；保持单文件 `manuscripts.db` 多模块共享现状。

## 五、落地记录（2026-12-24，批次 2A–2D 全部完成）

实际落地的公开/内部接口与上面草案的命名出入以本节为准；磁盘格式、AAD 与 `user_version` 底线全部未变。

1. **2A（句柄注入与 `SlotStorage`）**
   - `vault`：`WORKER_KEY_HANDLE`（全构建 thread_local）+ RAII `WorkerHandleGuard` / `enter_worker_handle(handle)`；`session_key_handle()` 只读 `WORKER_KEY_HANDLE`（test 下再回落 `TEST_KEY_HANDLE`）与全局 `KEY_HANDLE`，不与 `key_handle()` 互相调用。`workspace_matches` 用 `session_key_handle()` 比较，worker 注入保留父线程 `unlock_id` 且不污染全局 `KEY_HANDLE`。原 `set_thread_key_handle` 已删除。
   - `vault::write_path(path, plain)` / `read_path(path, max_bytes)` 移除 `kind` 参数；内部走私有 `write_path_with_handle` / `read_path_with_handle`，只在真正加密/解密分支调用 `resource_kind_for_path(path)`（明文模式不要求配置目录内路径）；`kind` 对应的 AAD 推导规则与字符串均未改。
   - `platform::db::apply_raw_dek`（`Zeroizing` hex + `pragma_update(None, "key", ...)`）由 `storage::apply_db_key` 与 `vault::apply_key_with` 共用。
   - `src/storage/slot_storage.rs`：`SlotStorage`（实际构造器为 `current()` / `for_handle(KeyHandle)`；方法 `file`、`read`、`read_optional`、`read_sealed`、`write`、`write_replacing`、`write_sealed`）。`read_optional` 用 `error.downcast_ref::<io::Error>()` 判 `NotFound`（不解析中文原因串）；`write_sealed` 校验句柄 `same_unlock` 与 `resource_identity` 槽位一致后 `seal_path_bytes` + 原子写。
   - 已迁移：`sealed_json.rs`（名单改 `is_sealed_json_name`、64 MiB 上限、补 `is_sealed_file` 非名单拒密文与测试）、`agent/apidef.rs`（`read_service_file` 带 `MAX_TEXT_BYTES`）、`export/protection.rs` `ExportPolicy`、`app/export_devices.rs`（保留 `Some(MAX_BYTES)` 封套上限）、`images.rs` 托管文件写助手；其余 `write_path`/`read_path` 调用点全部改为新签名。
2. **2B（`SlotCatalog` 单表）**
   - 新增 `src/storage/slot_catalog.rs`：`SLOT_CATALOG`（18 项：1 个 Database + 10 个固定密封文件 + 7 个目录），字段含 `kind`、`seal`（`None`/`SealAndUnseal`/`SealAndEraseOnDisable`）、`sealed_json`、`skip_public_help`、`backup_tighten_dir`。
   - 原 `storage::SEALED_FILE_NAMES`、`SEALED_JSON_NAMES`、`APP_MANAGED_DIRS`、`APP_MANAGED_FILES`、`vault::SEALED_FILE_NAMES` 转出常量、`data_backup::PRIVATE_RESOURCE_DIRS` / `DECOY_LOG_DIR` 字面表全部删除，改调派生函数/谓词：`sealed_file_names()`、`is_sealed_file_name`、`sealed_json_names`（test）、`is_sealed_json_name`、`is_disable_erased_name`、`wipe_root_file_names`、`managed_dir_names`、`vault_managed_dirs`、`is_app_managed_file`、`is_config_or_api_copy_name`、`is_slot_db_rel_path`、`is_db_sidecar_name`、`is_backup_tighten_dir_part`、`slot_physical_name`、`strip_slot_prefix`。`DECOY_PREFIX` 保留为唯一 `alt-` 前缀常量，`slot_file_for` 的物理映射也走 `slot_physical_name`。
   - 明确记录的安全收紧/统一（均不涉及磁盘格式变化）：`wipe_slot_files` 的 `apis.json.bak` 判定由精确相等改为与 vault 三处一致的 `ends_with("apis.json.bak")`；`apis`、资源目录、私有树目录在 vault 的**加密、加密探测、停用解封**三处全部统一走 `for_each_regular_file` / `tree_needs_migration` 的递归、不跟随符号链接、跳过瞬时文件（含公开帮助图豁免）遍历，彻底消除「递归探测判有密文、顶层迁移漏子目录」的循环隐患。新增 `nested_managed_dir_files_seal_probe_and_unseal_symmetrically` 测试锁定闭环。
   - 各派生名单的快照等价性（10 密封、6 JSON、3 擦除、11 擦除文件、7 目录、6 备份权限目录不含 `logs` 等）均有单测断言。
3. **2C（统一开库与事务迁移）**
   - `platform::db` 落地 `DbAccess`、`DbKeyMode`（`CurrentSlot`/`Plain`）、`DbOpenOptions`（`read_write`/`read_only`/`plain_read_write`，默认 `create_parent_dir=true`、10s busy_timeout、WAL/FK 可配）、`open_connection`（先建父目录→open flags→最先 `apply_db_key`→busy_timeout→FK→仅 ReadWrite&&journal_wal 设 WAL）、参数绑定 `column_exists`、标识符白名单校验 `ensure_column(conn, table, column, column_def)`（`column_def` 含列名）与可重入 `with_transaction`。
   - `platform::db::Db::open`（busy_timeout 由 2s 统一为 10s）、`KnowledgeStore`、`LexiconStore`、`WikiStore`（补建父目录）、`resources::init_at`、`task_assistant::Store::open` 与 `open_read_only`（ReadOnly、不设 WAL、不建目录/表）、`agent/writing/store.rs`、`lexicon/scan.rs`（只读、不建表）、`data_backup::snapshot_database` 与 `validate_plain_database`（Plain key mode）均接入。
   - `ManuscriptStore::migrate` 的 v1..v6 各档与幂等 `ensure_*` 段各自包事务，`sync::migrate` 留在事务外最后调用（`user_version` 档位不变）；`registry::ensure_schema`、`task_assistant` 建表补列、`ensure_knowledge_schema`、`resources::ensure_schema`、`agent/writing/store` 建表均事务化；`manuscript.rs` 2 表白名单私有 `column_exists` 与 `registry.rs` 私有 `column_exists` 已删除。
   - 特殊语义未动：`host-owner.lock` 不加 key/WAL/GWA2；`vault` 库形态迁移/探测用显式 DEK。
4. **2D（worker 上下文快照与强制守卫任务）**
   - `import_flow::WorkerContextSnapshot`（`capture()` / `enter() -> WorkerContextScope`，全构建注入父线程 `KeyHandle` 与 test 配置目录，Drop 恢复）。
   - `GongwenApp::spawn_background_task`（保留原签名供自带回滚的调用方用）与 `spawn_guarded_task(work, on_done, on_stale)`（主线程强制 `WorkspaceGuard` 校验后分发 `on_done` / `on_stale`）。
   - `WorkerContextSnapshot` + worker `enter()` 替换了 `tabs.rs`（文档/图片导入，**修掉生产 worker 覆盖全局 `KEY_HANDLE` 缺陷**）、`jobs.rs` `knowledge_confirm_import`、`sync_io.rs`（`pump_document_imports`/`prepare_import_manuscript`/`confirm_import`）、`gate.rs` `begin_work` 的手写 `set_key_handle_for_slot` 注入；原 worker 内 `workspace_matches` 循环守卫与 `discard_refs` 回滚保留。`detail.rs` 研究报告目录导入、`pi_skill_manager` 技能目录导入改用 `spawn_guarded_task`（`on_stale` 丢弃临时图片引用并写中性提示）。
   - 补充收口：`ImportPreparation` 新增 `workspace_guard` 字段，`poll_import_preparation` 在应用预览/写记住密码/弹密码框前强制 `verify()`；`KnowledgeJob::ImportFinished` 携带 `guard`，主线程 `apply_knowledge_job` 先 `verify()` 再写 UI 或 `enqueue_task_materials`（防止旧工作区材料跨槽进入新工作区任务整理）。
