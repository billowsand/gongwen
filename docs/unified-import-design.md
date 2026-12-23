# 统一导入框架设计（`src/import/` + `ImportSession`）

> 2026-12-24 立项。对标统一导出框架「`export/pipeline` 纯逻辑 + `app/export_flow.rs` 会话状态机」两层结构，
> 消除导入侧 6 套密码重试、3 个密码窗口、体积预算漏限、魔数/扩展名混用、主线程耗时解析与提交原子性不一。
> 实施与进度记录在 `docs/architecture-unification-plan-2026-12-24.md`。

## 1. 边界与非目标

- **纯 Rust 实现**：应用内不调用 Python、不解压到明文临时目录，全程内存字节 + 有界预算。
- **不强行统一业务挑条目规则**：输入法挑非重码主表、备份挑唯一 JSON、校对挑唯一非临时 xlsx、接口收全部 json/yaml/yml、技能拆多包 `SKILL.md` —— 这些是合理业务差异，由业务提供 `extract` 闭包决定。
- **保留 `.gwx` 流式读取**：`.gwx` 最大 4 GiB，继续用 `BlockDecoder` 按需读块与 `receive_import_package` 汇聚入口、预览哈希和单事务落库；只补齐魔数兜底与统一密码会话接口，不改成全内存 `BTreeMap`。
- **保留全量备份的隔离校验回滚**：`data_backup/archive.rs` 拒绝目录项/属性项的严格策略作为策略参数保留，不放宽。
- **交互不重新设计视觉**：统一后的密码框直接复用现有 `inbound_password_window` 外观，只修复 `notice` 错误提示与 `on_cancel` 取消回调；提交原子性、错误文案统一。

## 2. 第 1 层：`src/import/` 纯逻辑（无 egui 依赖）

原 `src/export/pipeline/inbound.rs` 的容器读取/解密原语迁入 `src/import/`；`export::pipeline::inbound` 保留 `pub(crate) use` 薄转发一段时间或同步改完调用点（以编译期零残留为准）。

### 2.1 `detect.rs` —— 唯一容器嗅探

```rust
pub(crate) enum ContainerKind {
    SevenZ,
    Zip,             // 含普通 ZIP 与 OOXML（docx/xlsx 未加密）
    OfficeCompound,  // CFB 复合文档：加密 Office（Agile）或旧 .doc/.xls
    Pdf,
    Text,
    Unknown,
}

pub(crate) fn probe_kind(bytes: &[u8]) -> ContainerKind;
```

- 7z 魔数 `37 7A BC AF 27 1C`、ZIP `PK\x03\x04` / `PK\x05\x06` / `PK\x07\x08`、CFB `D0 CF 11 E0 A1 B1 1A E1`、`%PDF-`。
- 文件后缀只用于系统文件对话框过滤器与提示文案，不再用 `eq_ignore_ascii_case("7z")` 路由内容处理。
- 区分「Office Compound 是原生加密 OOXML 还是旧版 .doc/.xls」由 Office 解密层或 anydoc 格式探测处理，不在魔数层误判。
- 文件对话框按扩展名过滤后，对用户显式选择的文件允许魔数兜底（例如 7z 被改名 `.json` 仍按 7z 走；`.gwx` 用户显式选中但后缀不符时进魔数探测，拖放悬停提示可保留轻量后缀快筛）。

### 2.2 `budget.rs` —— 统一预算与导出回导闭环保证

```rust
pub(crate) struct InboundBudget {
    pub max_file_bytes: u64,          // 原始文件大小上限
    pub max_entries: usize,           // 7z 条目数上限
    pub max_entry_bytes: u64,         // 7z 单条目解压后上限
    pub max_total_bytes: u64,         // 7z 全部条目总解压上限
    pub max_zip_uncompressed: u64,    // ZIP/OOXML 内层总解压上限（Xlsx/docx 前预检）
    pub max_zip_entries: usize,
    pub allow_dir_entries: bool,      // 第三方 7-Zip 目录占位允许与否
}

impl InboundBudget {
    pub const fn text_table() -> Self;      // 单条目/文件 64 MiB，总 128 MiB（与明文 MAX_TEXT_BYTES 对齐，保证导出 7z 必能回导）
    pub const fn personal_backup() -> Self; // 64 MiB
    pub const fn workbook() -> Self;        // 外层 32 MiB，内层 ZIP 32 MiB、1024 项
    pub const fn document() -> Self;        // 256 MiB（PDF 与 Word/Excel 全路径统一）
    pub const fn archive_default() -> Self; // 外层 128 MiB、单条目 32 MiB、总 64 MiB
    pub const fn api_config() -> Self;      // 32 MiB（明文与 7z 内条目同口径）
}
```

- 所有入口读文件统一 `read_limited(path, budget.max_file_bytes)`（句柄 metadata + `take(max+1)` 二次卡实际字节）。
- `check_zip_entry_budget(reader, &budget)` 供标准词库与校对词表共用（阶段 0 已建，迁入此处）；技能包 ZIP 在 `ZipArchive::new` 前先做文件大小与 EOCD 预检（复用 `.gwx` `ensure_zip_entry_budget` 思路提取共用）。
- 硬约束：**本软件导出的容器在相同产品分类下 100% 可回导**（对每对导出/导入写往返测试：明文上限 == 导出 7z 单条目上限）。

### 2.3 `error.rs` —— 类型化错误，只有密码错才触发重试

```rust
pub(crate) enum ImportFailure {
    TooLarge(String),
    WrongPassword,                  // 唯一会触发重弹密码框的变体
    CorruptArchive(String),         // 头已解开后的数据块损坏、哈希失败等
    WrongFormat(String),            // 不是期望格式 / 后缀嗅探不符且魔数也非已知
    AmbiguousEntries(String),       // 包内候选不唯一
    Business(String),               // 业务解析失败
    WorkspaceChanged,               // 槽位或解锁身份已变
    Cancelled,
}

impl ImportFailure {
    pub(crate) fn is_password_retryable(&self) -> bool {
        matches!(self, Self::WrongPassword)
    }
}
```

- 7z 头部解密失败 -> `WrongPassword`（`ArchivePasswordError` 转换而来）；条目读取/数据块校验失败 -> `CorruptArchive`；预算超限 -> `TooLarge`；路径非法/符号链接 -> `WrongFormat` 或 `Business`。
- Office Agile 解密错误经 `OfficePasswordError` 映射为 `WrongPassword`，其余为 `CorruptArchive`。
- 对未立即迁移的旧 `anyhow` 调用保留适配器 `from_anyhow(err)`：内部调 `is_password_error` 映射 `WrongPassword`，其余映射 `Business`，严禁再写 `Err(_) => (true, ...)`。

### 2.4 `container.rs` —— 统一有界解包与 Office 解密

- `read_7z(data: &[u8], password: &str, budget: &InboundBudget) -> Result<Vec<ImportEntry>, ImportFailure>`（`ImportEntry { name: String, bytes: Vec<u8> }`，内存小预算用；大包容器提供流式回调变体 `for_each_7z_entry` 或保留给 `.gwx` 专用流式通道）。
- `decrypt_office(data: &[u8], password: &str) -> Result<Vec<u8>, ImportFailure>`。
- 提供 `probe_and_open` 便捷函数：给原始字节 + 可选密码，自动按魔数分流 7z / Office / 普通 ZIP / 明文。

## 3. 第 2 层：`src/app/import_flow.rs` 会话与调度

### 3.1 通用工作区守卫（提升为跨模块公共组件）

把分散在 `sync_io.rs` / `exchange.rs` / `proofread_ui.rs` 的守卫收敛成统一 `WorkspaceGuard`（可放 `src/app/import_flow.rs` 或 `src/storage.rs` 旁的公共模块）：

```rust
#[derive(Clone)]
pub(crate) struct WorkspaceGuard {
    slot: DataSlot,
    unlock: Option<crate::vault::KeyHandle>,
}

impl WorkspaceGuard {
    pub(crate) fn capture() -> Self;
    pub(crate) fn verify(&self) -> Result<(), ImportFailure>; // workspace_matches + !writes_blocked
}
```

worker 开始前、回主线程提交前各验一次；锁定或切槽（含主槽切诱饵槽）后迟到结果直接丢弃并提示，绝不写进新工作区。

### 3.2 凭证策略与批队列

```rust
pub(crate) struct CredentialPolicy {
    pub try_saved_password: bool,     // 默认 true：先试已保存导出密码（.gwx 额外试记住密码保留原链）
    pub label: String,                // 「导出密码」等文案
    pub empty_password_probe: bool,   // 未加密 7z 先试空密码
}

pub(crate) struct ImportRequest<T> {
    pub title: String,
    pub source: Vec<PathBuf>,         // 单包也是长度 1 的批量队列
    pub budget: InboundBudget,
    pub credentials: CredentialPolicy,
    pub guard: WorkspaceGuard,
    // worker 内执行：拿已卡预算的字节、容器探测/解密结果（由框架处理密码重试），解析业务预览；不碰 UI、不改 self.config
    pub prepare: Arc<dyn Fn(&PreparedPayload<'_>) -> Result<T, ImportFailure> + Send + Sync>,
    // 主线程执行：先 guard.verify()，再走 StagedConfig 或单事务提交
    pub on_ready: Box<dyn FnOnce(&mut GongwenApp, T, &WorkspaceGuard) -> Result<String, String>>,
    pub on_cancel: Option<Box<dyn FnOnce(&mut GongwenApp)>>,
}
```

批量推进状态机（`ImportSession`）：
- `queue: VecDeque<ItemState>`；每个包独立记录尝试上下文（已试过保存密码否、当前错误提示）。
- 单包 worker 流程：`read_limited` -> 魔数 `probe_kind` -> 先试保存密码（若策略开）-> 返回 `Ok(T)` / `WrongPassword` / 其它错误。
- `WrongPassword`：进入密码请求，调用统一密码框；密码框结果回到主线程后**再起 worker 线程解密**（不在密码框回调的主线程里同步解密，修掉现在校对加密分支 `on_done` 在主线程解析 xlsx 的隐患）。
- 单包输错密码：重弹该包密码框（`notice` 显示「密码不正确，请重试」，不预填上次错密码），业务内容错误直接记为该包失败并推进下一包。
- 点密码框「取消」：触发 `on_cancel` / 明确提示「已取消后续密码输入：已导入 N 项保留，剩余 M 项未导入」，队列中剩余项不再静默丢弃。每个密码框弹出前在状态栏写清进度。
- 结果投递：用类型化 `WorkerResult` 变体或会话自有的 `mpsc::Receiver` + `ctx.request_repaint()` 轮询，**新代码不再往 `WorkerResult` 塞 `LexiconJob::MainThread` 闭包**。

### 3.3 统一密码窗口增强（改 `export_flow.rs` 现有弹窗，不改布局）

给 `InboundPasswordPrompt` 补：
- `notice` 实际赋值（`request_inbound_password` 增加内部扩展版 `request_inbound_password_full(title, subtitle, notice, initial_password, on_submit, on_cancel)`，原公开签名作为薄包装保留兼容）。
- `on_cancel`：用户点取消或关闭窗口时执行一次（不能丢弃闭包后无回调）。
- 模态互斥：弹密码框前检查 `export_session`、`export_quick_risk`、`manuscript_zip_password`、词库自设密码框是否打开；冲突时进现有 `inbound_password_queue` FIFO 排队，不再同帧叠画多个密码模态。

### 3.4 原子提交助手

- `commit_staged_config(app, update: impl FnOnce(&mut AppConfig)) -> Result<String, String>`：统一封装「克隆 `app.config` -> update -> `storage::save(&staged)` -> 成功赋回 `app.config` 并 `note_config_persisted()`」，供校对、风格、词库等使用（风格档案因存在独立 `StyleBook` 文件，提供 `commit_staged_style_book` 同样先存盘后换内存）。

## 4. 阶段 1 内部迁移批次（每批跑测试，阶段末一次提交）

- **批次 1A（骨架与密码会话）**：建 `src/import/{mod,detect,budget,error,container}.rs`（吸收 `inbound.rs` 与 `ensure_zip_entry_budget`），注册进 `src/main.rs`；建 `src/app/import_flow.rs` 与 `WorkspaceGuard` / `commit_staged_config`；增强 `export_flow.rs` 的 `request_inbound_password` 带 `notice`/`on_cancel` 与模态排队。单测覆盖魔数嗅探、预算、错误分类、守卫验证。
- **批次 1B（词表与风格/接口迁移）**：
  - 迁移校对词表（`proofread_ui.rs`）与输入法词表（`ime_page.rs`）到 `ImportSession`，让明文与加密分支在同一后台 worker 完成读取+解密+解析；输入法消除「后台读完回主线程再读一遍」。
  - 迁移风格档案导入与接口 7z 批量导入，退役自写的 `password_retryable` 循环与 `Api7zPasswordQueue` 专用队列（改用统一批队列），保留阶段 0 已修好的不丢包与原子保存语义。
  - 标准词库（`vocabulary/exchange.rs`）Office 加密分支接入统一密码框与自动试保存密码（替换自建第 3 个密码窗 `vocabulary_workbook_password` 的密码收集逻辑；保留它的预览确认界面）。
  - 清理 `lexicon_jobs.rs` 中为导入服务的 `start_inbound_decrypt` 与导入 `MainThread` 用法（保留扫描任务与 `deliver_main` 中非导入用途如确需保留则记录）。
- **批次 1C（魔数分流、原生加密 Office 回导与技能包收口）**：
  - `api_settings`、`pi_skill_manager`、`ime_page` 改为魔数 `probe_kind` 路由容器，不再按扩展名判 7z。
  - `doc_import` 遇到 `OfficeCompound` 且是原生加密 OOXML（或本软件导出的加密 docx/wps/xlsx）时，先经 `ImportSession` 密码流程调 `decrypt_office` 解开，再把解出的字节交给 anydoc/图片转换；修复本软件导出加密 `.docx` 无法从起草页「新建/插入/导入文档」回导的问题。旧版二进制 `.doc`/`.xls`（同为 CFB）区分：先尝试 `decrypt_office`，非 Agile 加密包或解密报非密码格式错时回落原 anydoc 解析（或检测 CFB 内是否含 `EncryptedPackage` 流——读 `export/protection/office.rs` 或 `inbound` 判断方式对齐），不破坏旧 `.doc` 导入。
  - 技能包导入（`pi_skill_manager`）：ZIP 用 EOCD/大小预检；非 7z ZIP/目录导入的读取与打包校验移到后台 worker（安装写盘若依赖密钥句柄线程上下文，则后台只产出解析/校验后的纯内存安装包集合，主线程一次合并写出）；修 `store.rs` `install_packages` 多次全量重写 bundles 导致半批生效的问题（改一次读取、全部 insert、一次 `write_bundles` 写出，保留原「不合规全不写」承诺）。注意 `store.rs` 可写 `cfg` 限制（确认活代码在 `pi_agent/skills/store.rs` 还是 `ai_services/skill_package.rs`）。
  - 研究报告文件夹导入（`detail.rs`）：加文件夹总预算，后台读盘解析，图片入库跟踪 `created_images` 并在失败/空结果时 `discard_refs`（消除先入库图片后 bail 的孤儿引用）；长事务写库若涉及 SQLCipher 句柄按既有线程句柄规则处理。
  - 全链路补齐 `WorkspaceGuard`。

## 5. 测试与验收标准

- 新增纯逻辑单测：魔数嗅探优先级、预算边界、错误分类矩阵（密码错 vs 头解开后的损坏 vs 超限 vs 路径非法）、`WorkspaceGuard` 跨槽拒绝。
- 会话状态测试（用可控 worker/同步 executor 注入测试）：保存密码自动命中不弹框；错密码重试不预填；内容错误不弹密码框；多包不同密码各自解出；取消时剩余包提示且已导入项保留；工作区切换丢弃迟到结果。
- 往返测试矩阵（导出的每一种加密格式都能从对应导入入口读回）：Office Agile docx（新增）/ xlsx（标准词库、校对词库）/ PDF 只读附件链、7z 输入法 64MiB 边界、风格档案、接口多包不同密码、技能 7z。
- 阶段末全量：fmt 无 diff、clippy 无新增告警、非 AI 与 AI 两套 `cargo test --locked --all-targets -- --test-threads=1`、Node 测试、Python 自检脚本自测、`--features ai` release 构建（或 CI 口径非 AI release 构建）。
