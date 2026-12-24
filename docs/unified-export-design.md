# 统一导出框架设计

状态：**第 1–5 期已于 2026-12-23 全部实施完成**（D1–D5 推荐口径经用户确认）。验证：双特性（AI / 默认）`cargo clippy --locked --all-targets -- -D warnings` 零警告，Linux portal 两种变体 `cargo check` 通过；AI 版全量串行测试 **3492 通过 / 0 失败 / 98 忽略**，默认非 AI 版全量串行测试 **2436 通过 / 0 失败 / 66 忽略**；统一向导配置页与明文确认页软件渲染样张已目视检查。真机（实体刻录机、IS903 真盘、Office/WPS/阅读器打开加密文件）验收仍按仓库惯例单独进行。前置现状提交为 `55ebd8c5`。

读者与范围：覆盖「起草页」「稿件管理（文稿管理）」「词表管理（标准词库、公文四码词表、校对词表、输入法词表与个人备份）」「全量备份」四个指定域，并把已经接入或部分接入现有保护函数的相邻出口（送批材料、花脸稿、销毁审批表、发文登记簿、PDF 附件另存、接口 OpenAPI 定义、风格档案、用户自定义技能、剪贴板/打印/外部打开）纳入同一张权限地图，避免新框架留旁路。

---

## 1. 一页结论（先说什么该统一、什么不该统一）

**核心判断：统一的是「权限判定、加密原语、密码凭据生命周期、交付流水线与交互状态机」，而不是把所有东西压成同一种文件格式、同一个密码或同一种内存写法。**

1. **三个正交维度必须拆开**（今天把它们揉在一起了）：
   - **交付位置（Destination）**：本机文件 / 目录、已认证 IS903、实体光盘、系统程序外部打开、打印队列、剪贴板、应用内预览。
   - **保护封装（SealMode）**：`NativeFile`（PDF 密码 / Office Agile，扩展名不变，单文件可直接打开）/ `Archive7z`（7z AES-256 + 文件名加密，多文件或 OFD/TXT/JSON 归一成一个包）/ `Plaintext`（明文，必须持有效许可令牌）。
   - **密码来源（Credential）**：导出密码（已保存或本次一次性，交给收件人）/ 自定义一次性归档密码（仅 7z 容器类）/ 备份专用密码（只用于全量备份，强制手输、不落盘）。
2. **密码域只保留「对内」与「对外」两条铁律**：
   - **对内永不外发**：应用登录密码、应用锁 DEK（SQLCipher / GWA2）只用于本机静态数据加密与备份内层快照，绝不拿来加密交付给别人的文件。
   - **对外一个默认密码**：所有日常交付（起草页文档、词表、PDF、介质刻录）默认共用「导出密码」（已保存直接用，缺密码弹一次补设框），消灭现在 `.gwx` / 批量 PDF 每次敲两遍密码而普通 Word/PDF 又不敲的割裂。用户仍可选「本次换用其他密码」（一次性，不写设置）。
   - **唯一例外是全量备份**：备份包含 `vault.dat` 与 DEK 密文库，恢复需要「备份当时的登录密码」，威胁模型与一次性外发不同。备份继续用**独立手输备份密码**（不默认复用导出密码、不保存到本机），外层 7z 加密，**内层必须保留应用锁密文，永不提供明文选项**。
3. **明文选择权限做成显式策略 + 许可令牌，而不是字符串判断和散落的 if**：
   - 密级判定仍严格沿用 2026-12-06 口径（`DraftInput::security_marking()`，秘密/机密/绝密/未知非空必须加密；内部/公开/未标密可在确认风险后明文），但把「能否选明文」收进一张纯函数权限矩阵。
   - 新增**明文许可令牌 `PlaintextPermit`**：只能由统一策略引擎在用户完成一次合并风险确认后签发，绑定工作区槽位、解锁身份与本次导出意图哈希。本机明文写出、介质明文刻录都必须消费它——从类型与接口上消灭「绕过确认直接刻明文盘」的旁路。
4. **每次导出只走一个会话状态机**：用 `Option<ExportSession>` 替换 `media_export`、`pending_output`、`pending_export_password`、`manuscript_zip_password`、`manuscript_pdf_export` 之间手工互斥的做法；弹窗嵌在**同一个向导窗口**里换页，不再叠三层模态。
5. **凡本软件导出的可回导数据，本软件必须能直接导回**：今天校对词表、四码词表、输入法词表、输入法个人备份导出后是 `.7z`，导入端却只认明文文件。统一框架包含一个薄的「导入侧容器识别层」，按魔数直接读 7z / Office 加密文件，在内存解出条目喂给原有解析器。
6. **备份不做「全内存加密」这种过度统一**：全量备份上限 8 GiB，必须保留流式快照与临时文件原子改名；统一框架同时支持**内存载荷**（文档、词表、介质刻录）与**流式载荷**（备份、超大 7z 包）两条通道，共享同一套门禁、参数与凭据。

---

## 2. 实施前现状盘点与证据（历史快照，落地后的模块结构见第 13 节）

### 2.1 现有四套半成品公共件

| 公共件 | 位置 | 解决了什么 | 留下的缝隙 |
|---|---|---|---|
| `Protection` / `DocumentGuard` | `src/export/protection.rs:255-322, 455-521` | PDF AES-256、Office Agile、7z 内存/落盘编码；`PlaintextGrant` 槽位与解锁校验 | 按扩展名隐式改后缀；`DocumentGuard` 绑定「写本地路径」；管不到 `Medium::burn_files`；内部递归调用又用无凭据的 `for_marking` |
| `output_guard` 风险门禁 | `src/app/output_guard.rs:24-246` | 涉密走保存/补设导出密码，非涉密弹明文确认，缺密码补设对话框 | 用 `warning == ...` 字符串相等判断出口类别；`PDF_ARCHIVE_WARNING`/`PACKAGE_ARCHIVE_WARNING`/`BACKUP_WARNING` 特判**直接执行不弹框**；`PII_EXPORT_WARNING` 等在无 `key_handle` 时直接放行；`active_export_credential` 只做同步栈注入 |
| `choose_document_delivery` / `Medium::burn_files` | `src/app/media_export.rs` | 本机 vs 介质选择、介质扫描、IS903 审批与刻录回读 | 靠 `BurnMode`、`file_manages_own_password` 两组布尔拼行为；文件按钮和刻录按钮走两套密码体系；明文刻录点击后直接执行、无 `pending_output` 确认令牌 |
| `request_protected_archive` / `auxiliary_requires_protection` | `src/app/auxiliary_export.rs` | 辅助数据（词表、风格、API、技能）统一打成 7z | 与文档导出完全平行的一套入口；`auxiliary_requires_protection` 判据是 `vault_locked \|\| key_handle.is_some()`，与文档的 `encryption_enabled()`（仅 `key_handle.is_some()`）不一致；明文分支各业务自己写盘 |
| `PackageWriter` / `data_backup::archive` / `Protection::encrypt_archive` | `src/manuscript_io/archive.rs:15-67`、`src/data_backup/archive.rs:15-26`、`src/export/protection.rs:558` | 都是 `sevenz_rust2` AES + `2^19` KDF + 头部加密 | **三份独立的 7z 编码器构造代码**，压缩策略、条目组织与读取器各自维护 |

### 2.2 四个域的导出矩阵（现状）

| 域 / 出口 | 产物与容器 | 加密算法 | 密码来源 | 明文权限与确认现状 | 介质 / 其他出口 |
|---|---|---|---|---|---|
| 起草页定稿（PDF/Word/WPS/OFD/Typst/MD，含词库 xlsx、签收/传发单） | 散装多文件；加密时 PDF/DOCX/XLSX/WPS 保持原后缀，OFD→`.ofd.7z`、ZIP/TXT→`.7z` | PDF AES-256；Office Agile；7z AES | 保存导出密码或补设一次性密码 | 涉密强制加密；内部/公开/未标密明文 + 一次确认（外部打开已合并为一次确认，2026-12-20） | 文件出口走 `choose_document_delivery`；**刻录恒明文、无二次确认框** |
| 起草页另存单格式、AI 写作成果 MD、花脸稿 | 单文件或同批附属文件 | 同上（`guard.write`/`persist`） | 导出密码凭据 | 同上；花脸稿不走 `choose_document_delivery` | 花脸稿只有本机文件；内存花脸稿打印预览不落盘 |
| 起草页打印 / 稿件合并为一篇 PDF | 内存 PDF | 不加密 | 无 | 生成与预览无门禁；实际打印前 `request_print_output` 确认一次 | 打印队列、纸件 |
| 起草页复制文件 | 已存在的成品文件字节进剪贴板 | 原文件是什么就复制什么 | 无新密码 | `CLIPBOARD_WARNING` 弹一次确认 | 系统剪贴板 |
| 稿件包 `.gwx`（按筛选 / 按勾选） | 7z 格式内容加 `.gwx` 后缀；含 manifest、正文/历史版本、图片、PDF、词库 JSON | 7z AES-256 + 头部加密 | `ZipPasswordDialog` **每次手输两遍**；导出时记住密码勾选被禁用（`can_remember` 只开 Import） | 恒加密；`PACKAGE_ARCHIVE_WARNING` 在 `output_guard` 被直接放行、无风险确认弹窗；**不查包内密级**（反正恒密） | 仅本机文件；导入密码框强制非空 |
| 批量 PDF 到本机 | `.7z`（内容与文件名加密），内装**裸 PDF 字节**（PDF 自身无打开密码） | 外层 7z AES-256 | 独立弹窗密码（两遍） | 恒加密；`PDF_ARCHIVE_WARNING` 直接放行 | 仅本机文件 |
| 批量 PDF 到光盘 / IS903（刚实现） | 介质上是一组 `.pdf` 文件 | 默认逐份 PDF AES-256；可勾选明文 | 导出密码（保存/一次性） | 默认加密；勾选不加密后直接烧，无额外确认弹窗 | 同一 `choose_document_delivery` 窗口里的文件分支又回到「独立弹窗密码 7z」 |
| 送批材料合并 PDF（+ 词库 Excel） | 单 PDF + 可选 `.xlsx` | PDF AES / xlsx Office Agile 共用同一 `guard` | 导出密码凭据 | 任一件涉密或未知则整份加密；全非涉密明文确认 | 刻录走 `PlaintextOnly`（恒明文） |
| PDF 附件另存 / 销毁审批表 / 发文登记簿 | 单 PDF / 目录下 1–2 个 `.docx` / 单 `.xlsx` | 按密级 `DocumentGuard` | 导出密码凭据 | 按密级（销毁表按用户预览表改后的密级；发文簿任一行涉密） | 本机文件或目录 |
| 标准词库 / 空白模板 / 通讯录 | `.xlsx` | Office Agile（复用导出密码） | 导出密码凭据 | 加密工作区经 `choose_document_delivery`；非加密走 `PII_EXPORT_WARNING`（无 key 时直接执行） | 标准词库支持介质刻录（**刻录明文 xlsx**）；通讯录无介质 |
| 四码词表（公文词表 `lexicon`） | 明文：`.txt` + 推导同目录的重码报告 `.txt`（直接 `std::fs::write`）；加密：`.7z` 内装裸 txt | 外层 7z（用导出密码） | 导出密码凭据 | 明文走 `PII_EXPORT_WARNING`（无 key 直接放行） | 仅本机；**导出的 7z 不能直接被导入端识别** |
| 校对词表 | 明文 `.xlsx` 直接 `workbook.save`；加密 `.7z` 内装裸 `.xlsx` | 外层 7z（用导出密码） | 导出密码凭据 | 同上 | 导入只认明文 `.xlsx`，**加密导出物不能直接回导** |
| 输入法词表 / 个人设置 JSON / 个人备份 JSON | 明文 txt/json（`src/ime/data.rs:14` 裸写，依赖外层确认）；加密 `.7z` | 外层 7z（用导出密码） | 导出密码凭据 | 明文走 `PLAINTEXT_WARNING`（无 key 直接放行） | 导入/恢复只认明文 txt/json，**7z 不能直接回导** |
| 全量备份 | `.7z`（内容 + 文件名加密 + `backup-format.json` 标识），**内层全是 SQLCipher / GWA2 密文** | 外层 7z AES-256 + 内层应用锁 DEK 双层 | 独立 `BackupExport` 密码弹窗两遍输入，不保存 | 强制密文、强制已启用应用锁且 `db_active()`；`BACKUP_WARNING` 直接放行 | 仅本机；恢复解到同级暂存校验后换入，恢复后强制重解锁 |
| 其他已在保护圈附近的出口 | 接口 OpenAPI、风格档案、用户技能（`request_protected_archive` → 7z）；用户技能另有 `SkillPackage::write_zip` 明文 ZIP/目录直写 | 7z 或裸 ZIP | 导出密码凭据或无 | 自定义技能有直写路径未过 `output_guard` | 内置静态技能包 `.skill` 不含用户数据，可保持原样 |

### 2.3 根因归纳（为什么现在越补越碎）

1. **渲染、捕获、加密、落盘四件事耦合在生成函数内部**：`export_artifacts`（`src/export/mod.rs:451-505`）与 `redline::export_files`（`src/redline.rs:107-125`）在函数内部检查 `!mdx::memory_files::output_is_captured()`，再自己构造默认 `DocumentGuard::for_marking` 递归调用并 `guard.persist` 写盘。外层 `draft_page/tasks.rs` 又包一层 `capture_outputs` + `guard.persist`。能不能被内存捕获取决于一个线程局部环境开关 `output_is_captured()`，调用者稍不注意就会写出一批明文文件。
2. **凭据靠隐式全局/栈状态传递**：`active_export_credential` 只在 `run_output_action` 同步执行闭包期间有效（`output_guard.rs:79-83`）。一旦闭包里再开异步文件框或起后台线程，就必须人肉 `let credential = app.export_credential()` 抢救出来传下去；内层函数若再调 `DocumentGuard::for_marking`（不带 `_with`）就会丢了一次性密码去用 Saved。真实案例：`redline.rs:110` 的内层回退分支用的就是默认 `for_marking`；稿件 PDF 介质加密则被迫在 `sync_io.rs` 里手写一段 `Protection::encode` 循环绕过 `DocumentGuard`。
3. **风险确认按文案字符串判断逻辑类别**：`warning_is_document` 比较两个常量字符串，`request_sensitive_output_with` 再比较三个归档常量决定是否跳过弹窗。新增一种出口就要发明一个新字符串常量并猜会不会命中特判，于是出现了「`.gwx` 和批量 7z 注释说不弹明文确认是因为有密码保护，代码直接放行；而明文刻录连一次弹窗确认也没有」的观感与安全不一致。
4. **加密封装方式被扩展名和布尔开关代替**：`Protection::encode` 看到 `.ofd` 就改 `.ofd.7z`、看到 `.txt` 就改 `.7z`；`media_export.rs` 用 `file_manages_own_password` 决定要不要跳过导出密码门禁。于是同一批数据在本机走 7z 裸内容 + 独立密码，到了光盘又变成逐份 PDF 密码或全明文。
5. **一次性密码加密的 PDF 在「导出后应用内打开」会断链**：起草页导出 PDF 后 `open_exported` → `reopen_exported_pdf` 是从磁盘路径重开（`src/app/tabs.rs:297`），`PdfSession` 最终走 `Protection::pdf_for_use`（`src/pdf_viewer.rs:1599`），而它只用**已保存的导出密码**（`protection.rs:583-597`）解密。若用户这次用的是补设框里「仅本次使用」的临时密码，刚导出的 PDF 在应用内预览会打不开。框架应把「应用内预览」改为直接消费内存里的 PDF 字节，与落盘成品解耦。

---

## 3. 目标、非目标与不可退让的边界

### 3.1 目标

- 四个指定域（外加已在用保护件的相邻出口）共用**一套导出会话状态机、一张权限矩阵、一套内存保护原语、一套 7z 编码参数、一套介质写入与授权检查**。
- 加密格式与密码来源对用户透明可选、默认值安全：日常交付默认可一键完成（已保存导出密码），需要明文时有清晰、一致、不可绕过的确认。
- 导出物与导入端闭环：加密/明文导出的词表都能被本软件直接识别并导回；旧 `.gwx`、旧 7z PDF 包、旧加密 PDF/Office、旧备份照常读取。
- 全程纯 Rust、同步代码 + 后台线程 + `WorkerResult` 消息回投，**不引入 async、不引外部规则引擎**，不把文件框放到主线程阻塞（继续走 `src/app/file_dialog.rs` 的 `request_file`）。

### 3.2 非目标（明确不做）

- **不做多用户角色权限系统（RBAC）**：本应用是单机桌面软件，这里的「明文密文选择权限」指**密级硬规则 + 工作区/设备安全策略 + 用户单次选择授权**三层，不是账号角色审批流。
- **不改 `.gwx` 包内 manifest 结构、稿件 UUID/版本图/双父合并规则**（离线同步语义不动，见 `docs/offline-sync-redesign.md`）。
- **不改备份恢复的事务模型**（暂存校验、留底改名、失败回滚、恢复后清 DEK 强制重解锁）。
- **不把 OFD 默认改成 GM/T 0099 原生加密**：阅读器兼容性未真机验证的结论不变（见 `docs/encrypted-export-design.md`），OFD 加密仍走 `.ofd.7z`（在框架里就是显式的 `Archive7z`）。
- **不追求多文件写盘的文件系统级事务**：与现状一致，保证「单个文件不半写、未过门禁不写出、写出的密文件绝不夹杂明文」，磁盘故障可能留下部分已加密文件并在状态里如实说明。

### 3.3 不可退让的安全不变量（写进框架断言与测试）

1. 应用锁锁定、锁文件存在但无密钥（`Locked/Broken` 过渡态）、`storage::writes_blocked()`、切槽或解锁身份变化 → **任何落盘/刻录一律 fail-closed**，不退化为普通明文工作区。
2. 登录密码与 DEK 永远不作为交付外层密码；新设导出/容器密码必须过 `password_policy::validate_export`（≥10 字符、≥3 类字符等），NativeFile 类另受 **≤127 UTF-8 字节** 上限，且与两套登录验证器做后台只读 Argon2 比对、拒绝相同。
3. 所有密码与一次性凭据内存用 `Zeroizing` 持有；锁定、切槽、会话取消即释放；后台线程显式持有凭据副本（`Protection` 自带句柄并每次 `check_slot`），不靠 `GongwenApp` 字段跨线程共享。
4. 密码输入框继续调用 `crate::ime::exempt(...)`，禁止明文候选窗泄露密码。
5. 任何外部读入（导入、恢复）先做体积与条目预算，防 ZipSlip（拒绝 `..`、盘符、绝对路径、控制字符）、符号链接、重复条目；导入解密后的明文只进内存解析，不写临时目录（全量备份恢复是唯一例外，且只解到同级受限暂存目录，并校验内层密文封套）。
6. 密级唯一来源 `DraftInput::security_marking()`（研究报告看 `research.security`），认不出的非空密级按涉密处理；多件合成/批量导出按**集合最高密级**判定（任一件涉密或未知 → 整批涉密）。

---

## 4. 分层架构与模块归属

```mermaid
flowchart LR
  subgraph UI[界面层（egui，仅主线程改状态）]
    A1[起草页] --> S[ExportSession<br/>统一导出向导状态机]
    A2[稿件管理 / 送批 / 登记簿] --> S
    A3[词表 / 词库 / 输入法] --> S
    A4[设置 · 全量备份] --> S
    S --> PW[内嵌页：密码补设 / 风险确认 / 选介质 / 等保存框]
  end
  subgraph Core[纯逻辑层（不依赖 egui，可单测）]
    S --> PE[PolicyEngine<br/>纯函数：密级/类别 × 目的地 × 策略 → GatePlan]
    S --> SPEC[ExportSpec<br/>冻结的数据范围、敏感性、用户意图]
    SPEC --> GEN[领域 Exporter<br/>只产字节，不写目标目录]
    GEN --> PR[Protector<br/>SealMode × Credential → 封装字节]
    PE -->|签发| PP[PlaintextPermit<br/>绑定 WorkspaceScope + 意图哈希]
    PR --> SNK[Sink 交付出口]
    PP --> SNK
  end
  subgraph Out[交付后端]
    SNK --> F[LocalFileSink<br/>内存/流式 → 同目录临时文件 → 原子改名]
    SNK --> M[MediumSink<br/>复用 Medium 与 IS903 审批 / burn_files]
    SNK --> X[Preview / ExternalOpen / Print / Clipboard]
  end
  subgraph IO[横切不变量]
    W[WorkspaceScope<br/>slot + same_unlock + writes_blocked]
  end
  PE --- W
  PR --- W
  SNK --- W
```

### 4.1 目录与文件划分（避免再造一个 2000 行大文件）

新增纯逻辑目录 `src/export/pipeline/`（放在 `src/export/` 下，复用 `protection` 的密码与编码原语，但在 `mod.rs` 明确**纯逻辑、不引用 egui**）：

- `mod.rs`：对外类型重导出。
- `spec.rs`：`ExportPurpose`（领域枚举）、`Sensitivity`、`SealMode`、`DeliveryTarget`、`ExportIntent`（用户可选项快照）、`Payload`（内存或流式生成器）。
- `policy.rs`：`PolicyEngine::evaluate(&ExportSpec, &WorkspaceFacts, &LocalExportPolicy) -> GatePlan` 纯函数；`PlaintextPermit`（构造器 `pub(super)`，只有 `policy.rs` 能签发）；`RiskFlags` 位标志集合与确认文案生成。
- `credential.rs`：`ExportCredential` 迁入或在此封装；`CustomArchiveKey`（`Zeroizing<String>` + slot 绑定）；`ResolvedCredential`（后台任务可持有的只读句柄）；一次性凭据与保存凭据统一接口 `protection() -> Result<Protection>`。
- `seal.rs`：`Protector::seal_memory(entries, &SealPlan) -> Result<SealedBatch>` 与 `Protector::seal_streaming(...)`；按产物显式给定 `SealMode`，不再靠扩展名猜测用户意图（扩展名只用于在已选 `SealMode` 内选算法与算输出文件名）。
- `archive7z.rs`：统一 7z 编码器参数与构造（内存 `Cursor<Vec<u8>>` 与 `File` 两种 `Write + Seek` 泛型流共用同一套方法表生成代码），`CompressionHint` 区分可压缩文本与已压缩 PDF/图片。
- `sink.rs`：`LocalFileSink`（复用 `storage::atomic_write`、覆盖策略、明文扩展名残留清理与导出文件清单）、`MediumSink`（调用 `Medium`，强制工作区与 permit 校验）、`DeliveryReceipt` / `ExportReceipt`。
- `inbound.rs`：导入侧统一容器识别（7z / ZIP / Office CFB / 明文），有界读取、路径校验、内存解包，供四个域的导入函数共用。

UI 侧只建 `src/app/export_flow.rs`（必要时拆 `src/app/export_flow/` 子目录）：持有 `pub(crate) export_session: Option<ExportSession>`，负责把 `GatePlan` 渲染成向导页、发起后台任务（线程 + `mpsc`）、处理锁定取消、渲染全局浮窗。旧 `media_export.rs` 的扫描与对话框 UI 在迁移完成后并入这里，保留 `Medium` / `BurnReport` / `require_workspace` 作为底层原语。

---

## 5. 统一加密体系：封装方式与密码来源解耦

### 5.1 保护封装 `SealMode`

```rust
/// 加密后「长什么样」，由用户显式选或由领域默认，不再由扩展名隐式变魔法。
pub enum SealMode {
    /// 原生文件加密：PDF 密码 / Office Agile，保留扩展名与系统关联图标。
    NativeFile,
    /// 7z AES-256（内容 + 文件名加密），适合多文件打包与无原生加密格式的文件。
    Archive7z { keep_compression_hint: bool },
    /// 明文。只能在持有 PlaintextPermit 时构造出对应的 SealPlan。
    Plaintext,
}
```

**显式能力表**（替代 `Protection::encode` 里的 `match ext` 隐式规则）：

| 业务产物 | `NativeFile`（文件原生加密） | `Archive7z`（7z 密码包） | `Plaintext`（需 permit） |
|---|---|---|---|
| PDF / 合并 PDF / 送批合并 PDF / 批量 PDF 每一份 | `.pdf` 不变，PDF AES-256 V5/R6 打开密码（user=owner=密码） | 裸 PDF 原字节装进一个 `.7z`（批量）或 `.pdf.7z`（单文件防歧义，推荐后者见注） | 原 `.pdf` 字节 |
| DOCX / WPS / XLSX（含词库、通讯录、校对词表、销毁表、发文登记簿） | `.docx` / `.wps` / `.xlsx` 不变，Office Agile AES-256-CBC + SHA-512 | 原 OOXML 字节装进 7z（多文件打包场景用） | 原扩展名裸文件 |
| OFD | **不支持**（UI 不显示此选项并说明「OFD 阅读器兼容性原因采用 7z 密码包」） | `.ofd` 装进 7z；单文件命名 `xxx.ofd.7z`，多文件打包时包内为 `xxx.ofd` | 原 `.ofd`（仅非涉密且确认后） |
| Markdown / Typst 源码包、份号清单 `.txt`、四码词表 `.txt`、输入法 JSON/TXT | **不支持**（无通用原生口令格式） | 单文件 `.zip` → 拆条目入 `.7z`；单 `.txt`/`.json` → 内容入同名 `.txt.7z`（或批量统一进一个 `.7z`）；多文件 → 一个 `.7z` | 原字节 |
| `.gwx` 同步包 | **不支持**（多文件归档容器） | 容器格式不变：内部仍是 `manifests.json` + `vocabulary.json` + `pdf/...` + `images/...` 的 7z，外部后缀 `.gwx` | **不支持**（D3 已确认：`.gwx` 恒加密） |
| 全量备份 | **不支持** | 备份专用 7z（内层 DEK 密文 + 外层备份密码 + `backup-format.json`） | **永久禁止** |

> 单文件 7z 命名统一约定：当某次导出的交付物本身就是一个容器时，命名规则必须提前展示给用户（界面按钮与文件框过滤器直接写 `.7z` / `.ofd.7z` / `.gwx`），不能先让用户选 `.pdf` 保存框再悄悄改名。`seal` 层只接受**已经定好逻辑目标名**的条目，封装返回 `SealedFile { logical_name, file_name, bytes }`，调用方与 Sink 看到的名字始终一致。

### 5.2 已加密输入的处理（盖章 PDF 附件已带密码）

盖章附件可能是外单位扫描时已加密的 PDF。统一规则：

- `Archive7z` / `Plaintext` 模式：原字节打包或原样写出（密码栏只有导出端自己加的那层）。
- `NativeFile` 模式：检测到 PDF 已加密时**默认原样保留字节，绝不重复加密导致整批失败**（沿用刚提交实现的行为），但在 `ExportReceipt` 里单列 `pre_encrypted_files: Vec<String>`，成功提示写明「其中 N 份盖章附件沿用其原密码，非本次导出密码」。若用户希望所有 PDF 都用同一导出密码打开，只能请用户先在 PDF 工具中去除原密码后再添加附件（不为此引入猜测原密码或暴力破解）。

### 5.3 统一 `Archive7zCodec`（消灭三份 7z 编码器）

- 参数收敛为一份常量与构造函数：`AES-256`（`AesEncoderOptions`）、`num_cycles_power = 2^19`（19）、`set_encrypt_header(true)`、文本/JSON 用 `LZMA2 level 1`、PDF/图片/已压缩附件用 `COPY`（与 `PackageWriter` 现有优化一致，避免 PDF 白压一遍还膨胀 CPU）。
- 每个条目独立成块并重新生成 salt/IV（沿用 `manuscript_io/archive.rs` 的逐条目 `set_content_methods` 做法，`Protection::encrypt_archive` 目前也已经这么做；备份流式逐文件写也改成逐条目独立参数——**注意：这会改变备份 7z 内部块布局，但仍是标准 7z 格式，需验证旧版读取器/本版 `ArchiveReader` 可读**，验收时做新旧交叉读取测试）。若第 1 期想绝对零格式风险，备份流式编码可先只复用常量与 `methods` 构造函数、不改块结构，放第 5 期再统一。
- 提供两个入口：
  - 内存入口 `encode_entries_memory(entries, key) -> Result<Vec<u8>>`（词表 7z、源码包 7z、单文件转 7z；受 `MAX_PACKAGE_BYTES` 上限约束）。
  - 流式文件入口 `encode_entries_to_file(writer: W, entries: impl Iterator<...>, key, budget)`（备份、`gwx` 大打包，边读边写 `NamedTempFile`，不把 8 GiB 拉进内存）。
- 读取侧：`.gwx` 继续用 `PackageReader` 的按条目有界解码（支持固实包按需读指定条目）；通用词表/辅助 7z 导入用新的 `read_archive_entries_bounded(bytes, password, max_entries, max_total_bytes)`（基于 `Cursor<Vec<u8>>` + `ArchiveReader`，限 64 MiB 解码内存窗口、禁链接/目录/反条目、总量超限整包拒绝）。旧 `.gwx`（任意密码的 7z）与旧备份（流式 7z）读取路径原样保留。

### 5.4 凭据与密码域模型

```rust
pub enum PasswordSource {
    /// 默认：使用已保存导出密码；未保存时弹统一补设框（可选“仅本次”或“保存到设置”）。
    SavedExportPassword,
    /// 本次临时指定的导出密码（补设框输入、不保存到设置，或用户选“本次换用其他密码”）。
    OneTimeExportPassword,
    /// 归档容器自定义密码（仅在政策允许容器独立密码时使用，例如自定义 7z 密码）。
    CustomArchivePassword(Zeroizing<String>),
    /// 全量备份专用密码（强制手输两遍，不保存，绝不与 SavedExportPassword 混用）。
    BackupPassword,
}
```

**各密码域的处理规则**：

| 凭据 | 保存位置 | 校验 | 使用范围 | 解锁/预览能力 |
|---|---|---|---|---|
| 已保存导出密码 `SavedExportPassword` | 槽位目录 `.export-password`（GWA2 密文，`ExportPolicy { enabled, password }`） | 强度 + ≤127 字节 + 不等于登录密码（保存时后台 Argon2 只读比对） | 所有日常 NativeFile / Archive7z 加密的默认密码 | 应用内预览旧加密 PDF（`pdf_for_use`）、导入默认尝试密码之一 |
| 一次性导出密码 `OneTimeExportPassword` | 只在内存（`Protection` 内部 `Zeroizing` + 句柄），随会话/后台任务结束释放 | 同上（后台校验） | 本次整条导出链（正文 + 词库 + 单据 / 多份 PDF / 刻录全部文件）共用一把 | 应用内预览直接看内存原字节，不依赖它重开磁盘 |
| 自定义归档密码 `CustomArchivePassword` | 不落盘、不记密码（如保留 `remembered_zip_password` 也只服务导入预填，绝不预填导出） | 强度 `validate_export`（7z 无 PDF 127 字节限制，但统一 ≤127 字节可减少用户混淆，建议同样 ≤127） | 仅 `Archive7z` 与 `.gwx` 用户显式选「本次用独立密码」时 | 导入框手输同一个密码即可 |
| 备份密码 `BackupPassword` | 从不落盘（恢复暂存期间以 `Zeroizing` 存于当前恢复任务字段） | 强度 `validate_export`、导出两次一致 | 仅全量备份导出与恢复检查 | 无自动记忆；恢复另需备份当时的登录密码 |

**废除 `active_export_credential` 栈注入**：`ResolvedCredential`（`enum { Export(Protection), Archive(ArchiveKey) }`）作为 `AuthorizedJob` 的普通字段在会话状态机里逐级移交，最后整体 `move` 进后台线程闭包。任何渲染/封装函数签名都显式接收 `&SealPlan` 或 `&Protection`，不再存在隐式读取全局字段的 `DocumentGuard::for_marking` 无凭据版本。

---

## 6. 明文 / 密文选择权限模型

### 6.1 数据敏感性分类 `Sensitivity`

密级字段只是敏感性来源之一，词表和备份没有公文密级但同样敏感，因此统一为五类：

```rust
pub enum Sensitivity {
    /// 秘密、机密、绝密，以及任何认不出的非空密级写法（商密等）。
    Classified,
    /// 内部、公开、未标密（已按 DraftInput::security_marking 归一）。
    Unclassified { has_internal: bool }, // has_internal 仅用于文案提示（内部资料）
    /// 无公文密级但含人员/单位/口令规则/接口地址/内部笔记等敏感数据：词库、词表、风格、API 等。
    AuxiliarySensitive,
    /// 纯内置静态公开内容（如内置 AI 技能包 `.skill`），不弹业务明文风险确认。
    PublicStatic,
    /// 灾难恢复备份（含 vault.dat 与 DEK 密文库）。
    DisasterBackup,
}
```

计算规则集中在一处 `Sensitivity::of_markings(iter)`：任一 `marking_requires_password` → `Classified`；无密级/认不出归属的旧稿 → 按产品口径（文档类密级无从判断 → `Classified`）；全为公开/内部 → `Unclassified`（其中含「内部」标记 `has_internal=true`）。这样 `.gwx`、批量 PDF、发文登记簿、销毁表、送批材料不再各写一套「有没有涉密」。

### 6.2 三层权限：硬规则 > 本机/环境策略 > 单次选择

1. **硬规则（代码常量，界面无开关）**
   - 锁定/切槽/写入冻结中：任何写盘与刻录都拒绝。
   - `DisasterBackup`：必须加密，且必须外层独立备份密码 + 内层 DEK 密文；明文按钮永不渲染。
   - `Protected` 加密工作区的涉密文档导出到**本机文件时强制加密**；刻录到介质**默认加密**，按已确认 D2 口径允许勾选明文，但必须经一次明文风险确认拿到 `PlaintextPermit` 才能执行。
   - IS903：必须是当前工作区已认证、身份完整唯一匹配的目标（继续走 `export_devices::approved_targets` 与 `require_approved`）；刻录开始前后均校验 `WorkspaceScope`。
2. **本机导出策略 `LocalExportPolicy`（设置页可配，预留受管策略覆盖）**
   - 新增设置项「**允许明文导出**」（默认开启，保持现状可用性）：关闭后，一切非强制密文场景里的「不加密」选项全部禁用并提示「已在设置 → 导出与交付中关闭明文导出」。锁定/导出会话进行中不可修改（沿用现有设置防切锁逻辑 `settings.rs:1667`）。
   - 介质交付策略（默认全开，保持现状）：是否允许未加密刻录（可独立于本机明文开关）。考虑到 IS903 认证设备的物理专属性，给一个合理默认值并让用户调：**默认允许未加密刻录但涉密默认加密**（与刚提交的稿件 PDF 行为一致）。
   - 预留 `PolicyOrigin::Managed`：未来若做单位集中下发配置或接 `environment` 外设策略，可在受管模式下覆盖本机开关，用户界面只读显示「由单位安全策略设定」。本期只留接口字段，不实现远端下发。
3. **单次用户选择与确认令牌**
   - 用户在向导里显式选「不加密（明文）」，且权限矩阵允许 → 策略引擎返回 `NeedPlaintextConfirm(RiskFlags)`。
   - 用户在确认页点「确认风险并继续」→ `PolicyEngine::issue_plaintext_permit(&scope, &intent, risk_flags, now) -> PlaintextPermit`。
   - `PlaintextPermit` 不可克隆出会话外（`pub(crate)` 字段私有、`Drop` 时使令牌失效或由会话持有所有权移交），携带 `scope`、`intent_hash`（由目的域、条目数与逻辑文件名摘要、目标类型算出，不含正文内容）与 `risk_flags`。Sink 消费时校验 `scope` 与 `intent_hash` 匹配。**确认的是 A 动作就绝不可能执行 B 动作**。

### 6.3 权限矩阵（已确认产品口径）

已确认的 D1–D5 口径：① `.gwx` 与批量 PDF 7z 默认用已保存导出密码，可选「本次换用其他密码」；② 介质刻录统一**默认加密**，允许勾选不加密但**必须经一次明文风险确认**（设置页另有「允许未加密刻录」开关，可整体关闭明文刻录）；③ `.gwx` 永不提供明文导出；④ 无锁普通工作区的业务数据明文导出（文档、词表、输入法、辅助数据）**与文档对齐，均确认一次明文风险**（`PublicStatic` 纯内置公开内容除外）；⑤ 非涉密文档**本机导出默认仍为明文**（每次确认一次风险，延续 2026-12-06 口径），与介质刻录默认加密互不冲突。

记号：**默认**= 向导初始选中；**可选明文**= 用户可切到明文；**确认**= 需要一次合并风险确认。

| 场景 | 敏感性 / 工作区 | 默认选择 | 可否选明文 | 密码门禁 | 明文时的确认（一次） | 备注 |
|---|---|---|---|---|---|---|
| 单篇文档导出、另存、花脸稿、AI 成果 MD、附件另存、送批合并、销毁表、发文簿（本机文件） | `Classified`（秘密/机密/绝密/未知）+ 有锁工作区 | `NativeFile`（不支持原生格式的条目自动在计划里归组为 `Archive7z`，见下注） | **否** | 导出密码（Saved 直接过；Missing 内嵌补设页） | 无 | 沿用 12-06 口径 |
| 同上 | `Unclassified` + 有锁工作区 | **明文**（D5 确认沿用 2026-12-06 默认） | 是（可选加密） | 选加密才查导出密码 | `PLAINTEXT_SAVE`（+ `EXTERNAL_OPEN` 若自动外部打开） | 选加密时不弹明文确认 |
| 同上（无锁普通工作区） | 业务数据 | 明文 | 是 | 无锁工作区本机导出维持明文交付（与现状一致；NativeFile 加密依赖工作区句柄） | `PLAINTEXT_FILE` 确认一次（D4 确认：文档与词表等业务数据统一对齐，`PublicStatic` 除外） | 若需加密外发，可在设置中启用应用锁后走加密导出 |
| 所有文档/词表刻录到光盘 / IS903 | `Classified` / `Unclassified` / `AuxiliarySensitive` + 有锁已解锁 | **加密刻录**（D2 确认：起草页、送批、词库刻录不再恒明文，统一默认加密） | 可勾选明文（受「允许未加密刻录」设置开关约束，D2） | 加密刻录走导出密码 | 明文刻录 → `PLAINTEXT_MEDIA`（+ `PII_CONTENT` 若适用）确认一次后签发 `PlaintextPermit` | 统一消除四类业务刻录默认行为不一致 |
| 批量 PDF 本机导出 | 任一涉密 | 加密（默认 `Archive7z` 单包或 `NativeFile` 目录逐份） | **否** | 默认已保存导出密码（D1），可选本次自定义密码 | 无 | `Archive7z` 选单个保存文件；`NativeFile` 选目标目录 |
| 批量 PDF 本机导出 | 全非涉密 | 加密（保持批量包默认） | 是 | 同上 | `PLAINTEXT_SAVE` | 明文多 PDF 落所选目录 |
| `.gwx` 稿件包导出 | 任意（包内含历史与词库） | `Archive7z`（容器格式 `.gwx` 不变） | **否（永不提供）**（D3） | 默认用导出密码（D1），可选「本次用其他密码」（自定义归档密码） | 不适用（恒密） | 导入端永远兼容旧任意密码 `.gwx` |
| 标准词库 / 空白模板 / 通讯录 | `AuxiliarySensitive` | `NativeFile` 加密 `.xlsx` | 是（受「允许明文导出」开关约束） | 导出密码 | `PLAINTEXT_SAVE + PII_DATA` | 标准词库导入已支持明文与加密 xlsx |
| 校对词表 | `AuxiliarySensitive` | 第 4 期起统一为 `NativeFile` 加密 `.xlsx`（与标准词库一致） | 是 | 导出密码 | 同上 | 导入端补 Office 解密后即可直接回导；同时保留读旧 7z |
| 四码词表（含重码报告）/ 输入法词表 / 个人 JSON | `AuxiliarySensitive` | `Archive7z`（包内保持原 txt/json 条目名） | 是 | 导出密码 | `PLAINTEXT_SAVE`（+ 提示重码报告会一并写出到所选目录） | 导入端通过 `inbound` 直接读 7z 回导；明文写出改走 `FileSink` 原子写，弃用 `ime/data.rs` 裸写与 `lexicon_jobs` 散装 `std::fs::write` |
| 接口 OpenAPI / 风格档案 / 用户技能 | `AuxiliarySensitive` | `Archive7z`（或风格/接口 JSON 按 7z） | 是 | 导出密码 | 同上 | 把 `request_protected_archive` 与用户技能 `SkillPackage::write_zip` 直写路径收编进框架；内置静态技能包属 `PublicStatic` 不管 |
| 全量备份 | `DisasterBackup` | 强制加密 7z | **永不** | **独立 `BackupPassword`**（两遍手输） | 无（外层有独立密码，内层已全密文） | 恢复时输入备份密码 + 备份当时的登录密码重解锁 |
| 剪贴板复制文件 / 打印 | 已存在文件 / 内存 PDF | 原样 / 内存 PDF | 天然是外部明文释放边界 | 不需要 | `CLIPBOARD` / `PRINT_QUEUE` 各确认一次（不变） | 统一进 `RiskFlags` 文案生成器，但仍走快速确认框不进完整向导（打印/复制无需选 SealMode） |

> 混合格式单篇导出（例如勾选 Word + OFD + 引用词库，其中 OFD 只能 `Archive7z`）如何处理：
> - 文件后缀不变的原生格式走 `NativeFile`；OFD 单独封装成它自己的 `.ofd.7z`（**内部装的是该 OFD 的明文字节，外层 7z 用同一把导出密码**）——与现状一致。
> - 在导出计划里体现为一个 `SealPlan { default_mode: NativeFile, overrides: { ofd => Archive7z } }`，由能力表自动生成，不需要各业务自己写 if。所有产物同属一个 `SealPlan`、共用同一把 `Protection`，绝不会出现「正文密文、随行单据明文」混落（现状 `render_export_to` 和 `write_document_with_workbook` 守住的这条底线在新框架由结构保证）。

---

## 7. 风险确认的统一：`RiskFlags` 取代字符串常量匹配

把 `DOCUMENT_WARNING`、`PII_EXPORT_WARNING`、`PACKAGE_ARCHIVE_WARNING`、`EXTERNAL_OPEN_WARNING` 等静态长字符串替换成位标志组合，文案与是否弹窗都从同一个结构生成：

```rust
// 不为此加依赖（Cargo.toml 当前没有 bitflags）：一个 30 行的新类型包装 u32 即可。
pub struct RiskFlags(u32);
impl RiskFlags {
    pub const PLAINTEXT_FILE:  Self = Self(1 << 0); // 普通文件明文落盘
    pub const PLAINTEXT_MEDIA: Self = Self(1 << 1); // 光盘 / IS903 明文可读出
    pub const ARCHIVE_CONTENT: Self = Self(1 << 2); // 外层虽加密，但解压后内层为明文
    pub const EXTERNAL_OPEN:   Self = Self(1 << 3); // 交系统阅读器/Office 打开会留缓存
    pub const PRINT_QUEUE:     Self = Self(1 << 4); // 打印队列 / 纸件 / 打印机缓存
    pub const CLIPBOARD:       Self = Self(1 << 5); // 系统剪贴板历史 / 同步
    pub const PII_CONTENT:     Self = Self(1 << 6); // 人员姓名、电话、单位等 PII 字段
    // 另实现 BitOr / contains / is_empty / 固定顺序迭代即可。
}
```

规则：
- 只有当 `RiskFlags` 非空且策略要求确认时才弹确认页；确认页逐条列出命中的风险项（固定顺序，避免每次文案跳动），底部说明「本次确认仅对当前这次导出有效，锁定应用不会撤回已交付内容」。
- 加密文件导出到本机：外层文件与文件名都加密、且不自动用外部软件打开时，`RiskFlags` 为空 → 不弹确认（沿用现状「加密不提示」）。
- `Archive7z` 加密包导出到本机：外层加密且有独立密码，**不弹明文风险确认**，但在导出按钮旁静态写明「解压后包内文件为普通文件」。这保留了现在 `.gwx`/7z 的实际行为，同时不再用 `warning == PDF_ARCHIVE_WARNING` 这种黑魔法分支。
- 明文刻录（光盘 / IS903）：`PLAINTEXT_MEDIA`（+ `PII_CONTENT` 若适用）非空 → **必须生成一次 `PlaintextPermit`**。这改变了目前「刻录按钮点完直接烧、只看过界面小字」的做法：确认作为向导**内嵌子页**在点「继续明文刻录」后展示一次，用户在内嵌页确认即签发 permit 并进入刻录，不再叠第二个模态窗口（D2 已确认）。
- 明文 Word/WPS 导出后自动系统打开：`PLAINTEXT_FILE | EXTERNAL_OPEN` 一起确认一次，传给后台任务的 `AuthorizedJob` 携带 `external_open_confirmed: true`，后续不再弹第二次（对齐 2026-12-20 口径）。
- 剪贴板复制和打印：因为没有「加密方式/目的地」要配，不进完整四区块向导，直接弹 `RiskConfirm` 单页快确认（同样由 `RiskFlags` 驱动），确认后拿 `PlaintextPermit` 执行。

---

## 8. 导出会话状态机与执行流水线

### 8.1 会话状态机（替代多个 `Option` 手工互斥）

```mermaid
stateDiagram-v2
  [*] --> Configuring: 用户点击导出<br/>冻结 ExportIntent（id 列表/筛选/格式/密码意图）
  Configuring --> GateCheck: 点击下一步或主按钮
  GateCheck --> ChoosingMedia: 未选具体介质且允许多介质
  ChoosingMedia --> Configuring: 选定目标回填
  GateCheck --> PasswordSetup: 需要密码但未就绪（Missing / 自定义密码）
  GateCheck --> RiskConfirm: 明文许可待确认
  GateCheck --> PickTarget: 本机文件/目录目标未就绪
  PasswordSetup --> GateCheck: 校验通过（后台 Argon2 线程完成）
  RiskConfirm --> GateCheck: 签发 PlaintextPermit
  PickTarget --> Running: request_file 异步返回路径
  PickTarget --> Cancelled: 用户取消保存框 / Esc
  GateCheck --> Running: 条件齐备（加密就绪或已持 permit）
  Running --> Done: WorkerResult 返回 ExportReceipt
  Running --> Failed: 返回结构化错误（刻录中途失败标“未完成”）
  Configuring --> Cancelled: 取消
  GateCheck --> Cancelled: 工作区锁定 / 切槽 / writes_blocked
  PasswordSetup --> Cancelled: 锁定（drop Zeroizing 密码）
  RiskConfirm --> Cancelled: 锁定 / permit 作用域失效
  Running --> Failed: 工作区在写出前变化 → 写出前最终校验失败
```

要点：
- `GongwenApp` 上只保留一个 `export_session: Option<ExportSession>`。`any_busy()` 把 `export_session.is_some_and(ExportSession::is_running)` 计入（现在 `manuscript_pdf_export_busy` 等标志在迁移期保留桥接，迁完删除）。
- 全局窗口渲染顺序里只调用一次 `self.export_session_window(&ctx)`，替换 `zip_password_window`（导出部分）、`media_export_window`、`output_risk_window`、`output_password_window` 四块；导入密码框与备份恢复密码框可共用内嵌密码组件但挂各自会话（导入不属于外发权限）。
- 文件对话框：仍然 `app.request_file(...)` 异步发起，回调回来后检查会话令牌 ID 是否仍是当前会话（防止用户在系统保存框开着时取消会话或锁定后，迟到路径又触发导出）。回调签名升级为携带会话 ID 或用闭包捕获 `session_id` 比对。

### 8.2 核心数据结构草图（纯设计示意）

```rust
/// 用户在选择项页面冻结的意图；后续改筛选、改勾选不影响本次导出。
pub struct ExportIntent {
    pub purpose: ExportPurpose,
    pub sensitivity: Sensitivity,
    pub markings: Vec<String>,            // 仅用于审计与文案摘要（可去重存最高级）
    pub items_summary: String,            // 如「3 篇稿件（盖章件 + 非盖章件）」
    pub seal_preference: SealPreference,  // NativeFile / Archive7z / Plaintext
    pub password_source: PasswordSourceChoice,
    pub target_choice: TargetChoice,      // LocalFile / LocalDir / Medium(MediumId) / ExternalOpen / ...
}

pub enum Payload {
    /// 已由后台线程生成的明文逻辑文件集（相对路径 -> 字节）。仅限有上限的批。
    Memory(BTreeMap<String, Vec<u8>>),
    /// 后台线程内惰性逐份生成并回调，供流式写 7z 或直接烧盘前攒批使用。
    Stream(StreamProducer),
    /// 备份这类特殊快照目录源（流式遍历 + 预算检查），不暴露给普通导出器。
    WorkspaceSnapshot(BackupSnapshotSpec),
}

pub struct SealPlan {
    pub default_mode: EffectiveSealMode,   // 解析掉不支持的格式后的结果
    pub per_extension: Vec<(String, EffectiveSealMode)>,
    pub credential: ResolvedCredential,    // 已解析好的 Protection 或 ArchiveKey
    pub plaintext_permit: Option<PlaintextPermit>, // 明文时必有；非明文时 None
}

/// 进入后台任务前在主线程组装完毕的唯一凭证包。
pub struct AuthorizedExport {
    pub session_id: u64,
    pub scope: WorkspaceScope,             // slot + KeyHandle + 代次信息
    pub purpose: ExportPurpose,
    pub plan: SealPlan,
    pub payload: Payload,
    pub target: DeliveryTarget,            // 具体落盘路径、介质对象或动作参数
    pub after: AfterExportAction,          // None / OpenInAppMemory / OpenExternal / Reveal
}
```

**后台执行顺序（铁律：先全部封装成功，再写出/刻录）**：
1. 工作线程启动即校验 `scope` 与 `writes_blocked`。
2. 运行 `Payload` 生成器产出明文文件集（在虚拟内存文件系统或内存回调里，绝不写 `config.output_dir`）。这一步要改造 `export_artifacts` / `redline::export_files`：删掉它们内部的 `if !output_is_captured() { DocumentGuard...persist }` 分支，让纯渲染函数**永远只产字节**。
3. `Protector::seal` 在内存中按 `SealPlan` 完成全部条目加密与改名映射（如 `.ofd` → 包内路径，单文件 `.ofd.7z`）。任一条目加密失败 → 整批返回 Err，磁盘和光盘一个字节都没写。
4. 交付前再次校验 `scope`、`PlaintextPermit`（若走明文分支）与 IS903 授权。
5. 交给 Sink：
   - 内存载荷本机写出：同目录 `storage::atomic_write`（先写隐藏临时文件再 rename），按映射更新 `OutputManifest` 并清理上一次明文同名兄弟文件（复用 `naming::remove_replaced_plaintext` 的安全规则）。
   - 流式载荷（备份 / 大 7z）：直接由 `Archive7zCodec` 流式写入目标目录下的 `NamedTempFile`，`sync_all` 后 `persist` 原子改名；失败删除临时文件，不碰已有目标。
   - 介质刻录：把封装后的 `BTreeMap<String, Vec<u8>>` 交给 `MediumSink`（底层仍是 `Medium::burn_files`，签名加 `permit: &DeliveryPermit` 参数，其中 `DeliveryPermit` 分 `EncryptedVerified`（凭据保护已应用且 scope 通过）与 `Plaintext(PlaintextPermit)` 两种构造来源，外部无法伪造）。刻录失败文案统一「刻录未完成：…（介质中可能已有部分数据）」，成功后报告回读校验文件数与重命名列表。

### 8.3 预览与外部打开规则（顺带修掉一次性密码预览断链）

- `AfterExportAction::OpenInAppPreview`：后台任务把未加密的 PDF 字节（或原字节）一并通过 `WorkerResult` 带回主线程（大文件注意上限：PDF 成品上限按现有 `file_limits` / 内存预算执行，若超过阈值则退回「不自动预览、只提示已导出」），主线程调 `open_pdf_memory` 打开——**不再从磁盘重读密文再解**。应用内 PDF 预览只展示本次刚生成的内存字节，不落盘临时 PDF。
- `AfterExportAction::OpenExternal`：只有落盘成品路径交给系统程序。若成品本身是加密文件，系统阅读器/Word 会要求输入导出密码——这是正常且期望的行为；弹一次合并确认里的 `EXTERNAL_OPEN` 项即可（加密文件不弹明文风险，只说明将交给外部软件）。OFD 加密包维持「在文件管理器中定位」行为，不直接拿 7z 去关联 OFD 阅读器。

---

## 9. 四个业务域迁移映射

### 9.1 起草页（含花脸稿、送批材料、打印、复制）

- **格式与内容选择仍在起草页工具栏/菜单**：点击 PDF/Word 等按钮生成 `ExportIntent`（`purpose = DraftFormats`，冻结 `selection`、`draft`、正文、`marking`、是否附词库、是否附单据）。普通点「导出 PDF 并在应用内打开」属于高频轻操作：
  - 默认行为建议保持顺滑：当密级涉密（走默认导出密码加密）时，可继续「直接导出到默认输出目录 + 应用内内存预览」，或仍弹一次统一交付窗口？现状是加密工作区点导出会弹 `choose_document_delivery`（选择本机还是刻录）。为保持现有工作流不突兀，**迁移期保持入口触发统一向导但记住上次选择的目标类型（本机/介质）**，用户若选本机只需点一次主按钮；若选「本机文件夹」甚至可直接按默认输出目录一键完成（具体交互在第 3 期做 UI 原型时按用户习惯微调，不改安全门禁）。
- **渲染纯化**：把 `draft_page/tasks.rs` 里三处重复的 `mdx::memory_files::capture_outputs(export_and_compile...)` + 文件名提取代码合并为一个领域函数 `render_draft_bundle(...) -> BTreeMap<String, Vec<u8>>`（只负责生成虚拟文件并拍平成唯一文件名集合，同名冲突显式报错）。`render_export_to`（另存）也调同一个 `render_draft_bundle`，区别只在 `SealPlan` 与 Sink 目标路径，不再维护两套捕获逻辑。
- **随行词库与单据**：同批条目交给同一个 `SealPlan`，加密时 PDF 用 PDF AES、词库 xlsx 用 Office Agile、单据 PDF 用 PDF AES；若用户显式选 `Archive7z` 整包模式，则可把整个批次（正文 + 词库 + 单据）打进一个 7z（新增的可选便利，不默认改变习惯）。
- **花脸稿**：接入同一 `ExportIntent`（`purpose = Redline`），渲染函数改为 `render_redline_bundle -> BTreeMap<...>`；保留「花脸稿打印预览（纯内存）」不经过 SealPlan。
- **打印与复制**：走 `RiskFlags` 快确认 + `PlaintextPermit` 对接打印/剪贴板，内存 PDF 字节复用同一渲染产物。

### 9.2 稿件管理（文稿管理）

- **导出弹窗统一**：合并 `PdfExportDialog`、`ZipPasswordDialog` 导出分支、`choose_document_delivery` 为一个 `ExportSession` 向导：
  - 「导出内容」区：单选 **PDF 文件**（默认，可选盖章件/非盖章件）或 **公文同步包 `.gwx`**（可勾连同送批材料、显示条数）。
  - 选「按筛选导出」或「批量操作 → 导出所选」只是预填不同的冻结范围（`ids` 或 `ManuscriptFilter`），后面的交付流程完全同一套。这样「按筛选导出」也自然支持了光盘 / IS903（当前只做了勾选的 PDF 刻录）。
- **`.gwx` 导出**：
  - 后台复用 `prepare_package` 快照与版本图 `ensure_sync_heads` 逻辑（注意：当前 `prepare_package` 读 `ManuscriptStore` 是在后台线程开只读事务，新框架保留在后台准备快照，不在主线程做 1 GiB 读取）。
  - 编码走统一 7z 流式编码器写临时文件后原子改名；密码按 D1 默认取已保存导出密码，也可选「本次用其他密码」（自定义归档密码，两遍输入，不写设置）。
  - 按 D3 **不提供明文 `.gwx`**：同步包含历史版本、图片与整库词表，恒走加密 7z 容器；导入端现有密码门禁不变，旧版任意密码 `.gwx` 永久兼容。
- **批量 PDF**：
  - `Archive7z`：本机选一个 `.7z` 路径；介质刻录则直接把 `.7z` 作为单个文件烧上去（若用户希望盘上就是散装 PDF 也能选，默认推荐介质散装 PDF 便于即插即读）。
  - `NativeFile`：本机选一个目标目录（弹 `pick_folder` 走 `request_file` 目录模式，遵守后台线程开框规则）；介质刻录则每份 PDF 独立 NativeFile 加密（即刚提交的行为，代码里的 `encode_media_pdf_files` 和 `pdf_failure_details` 整体收编进 `Protector` / `PolicyEngine` 删除重复实现）。
- **附件另存、销毁审批表、发文登记簿**：全部改为构造 `ExportIntent` 交给 `ExportSession`：
  - 附件另存单 PDF：默认本机路径 `guard` 替换为 `SealPlan`。
  - 销毁审批表：保留预览与可编辑密级（权限引擎读取预览改后的 `markings`），导出目标为本机目录（选目录）或光盘/IS903（若开放刻录则同样进介质选择），同一批次先全部生成加密 docx 再写盘/烧盘，预留光盘编号逻辑不变。
  - 发文登记簿：单 `.xlsx`，删掉 `issue_ledger.rs:611-615` 手写 `encryption_enabled() && classified` 分支，由 `PolicyEngine` 统一给默认 SealMode 与确认要求。

### 9.3 词表管理（四类词表/词库 + 辅助出口 + 回导闭环）

统一原则：**同类的 Excel 词表用同一种加密形态；导入端认识本软件导出的每一种形态。**

| 词表种类 | 导出默认（有锁加密工作区） | 明文可选 | 导入端同步改造（本方案含） |
|---|---|---|---|
| 标准词库 / 空白模板 / 通讯录 | `NativeFile` `.xlsx`（Office Agile） | 是（PII 确认） | 标准词库已支持；通讯录无需回导（业务上是输出报表） |
| 校对词表 `.xlsx` | 由「7z 装裸 xlsx」改为 **`NativeFile` `.xlsx`** | 是 | 导入 `proofread_xlsx` 支持从 `&[u8]` 解析：先按魔数识别 Office CFB → 弹统一密码框（或先试已保存导出密码、失败再弹手输）→ `office::decrypt` → 解析；同时通过 `inbound` 兼容读旧版 `.7z` 校对词表 |
| 四码词表（主码表 + 重码报告） | `Archive7z`（内装原 `.txt` 条目；也可提供「导出为单个 xlsx 两个工作表」作为新可选项，默认不改习惯） | 是（两文件同一批原子写出到所选目录；不再在用户未指定的固定文件名上裸写第二份报告而不提示——选目录时明确显示将写出哪两个文件名） | `ImportWordTable` 识别 `.7z`：弹一次密码框 → 内存解包列出条目 → 自动选主码表 txt、重码报告仅作提示不入库（按现有导入规则），喂给现有 `stage_import` 字节解析逻辑 |
| 输入法词表 txt / 个人备份 JSON | `Archive7z`（包内 `.txt` / `.json`） | 是 | 输入法导入与个人备份恢复识别 `.7z` → 内存取出对应 `.txt` / `.json` → 走现有暂存与预览确认流程，不写明文临时文件 |

- 删除 `src/app/auxiliary_export.rs` 的 `auxiliary_requires_protection` 双轨布尔判断；所有分支统一由 `LocalExportPolicy` + `Sensitivity` 决定。
- `src/ime/data.rs` 的裸写函数只保留内部私有写临时缓冲/测试用途，业务导出一律由 `FileSink` 原子写出并持有 `PlaintextPermit` 或 `SealPlan` 结果。同理清理 `lexicon_jobs.rs:356-372` 和 `proofread_xlsx.rs:64` 的直接落盘，让底层只产 `Vec<u8>`（`to_xlsx_bytes`）。

### 9.4 全量备份与恢复

- **接入框架的部分**：
  - 入口改用统一 `ExportSession`（`purpose = FullBackup`）：界面只显示「范围：全部本机配置与数据库（内部保持应用锁密文）」「外层密码：独立备份密码（不保存）」，**没有明文选项、没有介质刻录选项、没有导出密码自动复用**。
  - 密码输入复用统一密码子组件（强度提示、显示/隐藏、随机生成可选？备份密码用户需抄写保管，提供「随机生成」按钮对备份很实用，可沿用 `generated_password()` 拼读口令，默认不随机只提供按钮）。强度校验、两次一致、后台 Argon2 非登录密码比对（备份密码同样建议拒绝与登录密码相同，现状只校验了强度没查登录密码——列入备份加固点，失败提示「备份密码不能与登录密码相同」）在后台线程跑。
  - 7z 编码参数复用 `archive7z` 常量与构造器；任务状态与 `WorkspaceScope` 检查、凭据 `Zeroizing` 生命周期由框架托管；完成回执 `ExportReceipt` 统一格式。
- **保留专用实现的部分（不强行抽象）**：
  - `data_backup.rs` 的数据库一致快照（当前槽 `sqlcipher_export` 带 DEK、非当前槽无 WAL 且两次 SHA-256 一致）、`ensure_encrypted_payload` 逐文件 GWA2 校验、`vault.dat` 打包前后字节比对防换钥、`BACKUP_LIMITS` 预检与恢复共用预算、目标不在配置目录内的 canonicalize 检查、流式 `NamedTempFile` 原子落盘。
  - 恢复端（解到同级受限暂存目录、恢复时 `ensure_encrypted_payload` 与 `vault.dat` 封套/`wrapped` 结构检查、当前目录改名留底、失败回滚、完成后 `clear_key_handle` 强制重解锁）维持原流程，只把密码输入弹窗换成统一密码组件。
  - 补充一点已知的备份边界写进文档即可：备份密码若遗忘无法恢复；若更换过应用锁登录密码，恢复旧备份后必须用**备份当时的旧登录密码**解锁。导出向导的说明文案里明确写这句话（现在只在恢复提示里写，用户导出时往往没意识到）。

---

## 10. 导入侧统一识别层 `inbound`（支撑「可回导」闭环）

不是所有导出都要回导（如发文登记簿、销毁表是外发报表），但**凡是定位为用户可备份/迁移数据的导出，导入端必须认自己的格式**。

`src/export/pipeline/inbound.rs` 提供纯字节接口：

```rust
pub enum ContainerKind { Plain, Zip, SevenZ, OfficeEncrypted }
pub enum DecryptHint<'a> {
    TrySavedExportPassword,               // 先试已保存导出密码，失败再让用户输
    PromptPassword(&'a str),              // 直接弹统一导入密码框（标题带文件名）
}

/// 输入外部文件字节（已过体积上限）→ 识别容器 → 必要时弹一次密码 → 输出内存条目。
pub fn open_inbound(
    file_name: &str,
    bytes: &[u8],
    limits: &InboundLimits,               // 最大条目数、单条上限、总解压上限、允许的扩展名白名单
    hint: DecryptHint<'_>,
) -> Result<InboundOpenResult, InboundError>; // InboundError::NeedsPassword(PasswordPromptSpec) 驱动 UI
```

- 密码错误不直接报错终结：返回 `NeedsPassword`（带 `wrong_password = true`），界面在同一个密码框里显示「密码错误，请重试」，用户改密码重试即可，不用关掉重新选文件。
- 未加密 ZIP / 未加密 7z 不需要密码直接开（判断 `Archive` 条目是否加密，而非简单看密码空不空）。
- 把 `.gwx` 的 `PackageReader` 保留给同步导入专用（它要处理 schema 1/2/3 manifest 与固实块随机访问），但底层的密码框 UI、强度/非空提示文案与 `inbound` 共用组件。

---

## 11. 设置页与界面整合

- 设置页原「导出格式」下的导出加密区整理为「**导出与交付**」分组：
  1. **导出密码**：现有查看（30 秒自动隐藏）、设置/修改、随机生成、重置损坏设置逻辑原样保留；文案改为「用于文档、PDF、词表及光盘加密的默认密码」。
  2. **明文与介质权限**：「允许明文导出到本机文件」（默认开）、「允许未加密刻录到光盘 / IS903」（默认开，涉密仍默认加密）两个开关；下方固定说明：秘密/机密/绝密文档按现行硬规则加密，全量备份始终加密。
  3. **IS903 设备认证**：现有认证列表与认证/撤销按钮不搬家，只是跟介质选项更靠近。
- 全局「重置导出密码」与「停用应用锁」清理逻辑保持现状（`.export-password` 文件在停用应用锁时清除）。
- 统一导出向导弹窗宽度建议 560–600 pt（比当前 540 略宽，给三列封装选项留位），窄窗口下自动竖排单选；所有禁用项都必须带 `on_disabled_hover_text` 说明原因（权限规则不写死灰按钮让人猜）。

---

## 12. 测试与验收策略

### 12.1 自动化测试（纯逻辑层不碰全局 GUI，速度快）

1. **权限矩阵表驱动测试**：遍历 `Sensitivity` × `WorkspaceMode`（无锁、有锁已解锁、有锁无密钥锁定态、`writes_blocked`）× `DeliveryTarget`（本机、介质 IS903/实体盘、外部打开、打印、剪贴板）× `SealMode`，断言默认选择、是否允许明文、需要哪个密码域、`RiskFlags` 组合与是否签发 `PlaintextPermit` 完全一致。重点覆盖现行 12-06、12-17（研究报告 `research.security`）、12-20（合并外部打开确认）三条口径。
2. **凭据与锁定测试**：`PlaintextPermit` 跨槽位、跨解锁身份、`writes_blocked=true` 时一律拒绝；一次性凭据在 `Protection::encode` 的 `check_slot` 中失效；锁定后会话与密码缓冲区被丢弃。
3. **加密格式独立库交叉验证**（沿用 `protection.rs` 测试现有手段）：
   - PDF 密文：`lopdf` 带正确密码可读、错密码/无密码不可读，`hayro` 能渲染正确密码的页数。
   - Office 密文：`office-crypto` / `office` 模块独立解密还原原始字节。
   - 7z 密文：`Archive::read_with_memory_limit` 与 `ArchiveReader` 无密码读不出目录头（验证文件名加密），错误密码失败。
4. **统一 7z 编码器新旧交叉兼容测试**：新 `Archive7zCodec` 产出的 `.gwx` 用现有 `read_manifest` / `PackageReader` 读取；现有旧格式字节流用新 `inbound` 读取；备份流式 7z 改动前后用旧/新 `inspect_backup` 互读（若第 1 期改块参数）。`.gwx` schema 1/2/3 与旧 ZIP 包测试原样保留。
5. **回导闭环测试**：四类词表各自跑「明文导出 → 直接导入」「加密导出 → 不手动解压直接导入」往返；校对词表补「旧 7z 格式导入兼容」测试；四码词表重码报告不污染主码表导入。
6. **混合产物不混明文测试**：起草页 Word + PDF + 词库 + 单据，涉密导出时检查 Sink 收到的**每一个**文件都不是明文头（`PK` 是未加密的 OOXML/ZIP 头——加密 Office 应以 CFB `D0 CF 11 E0` 开头，7z 应以 `7z BC AF` 开头，PDF 密文以 `%PDF` 头但 trailer 含 `/Encrypt`；测试逐字节验证）。这条断言能直接防住「主件加密了、附属词库/单据漏加密」。
7. **异步取消与迟到回调测试**：打开系统保存框时锁定工作区，之后模拟路径返回 → 断言不写任何文件；密码校验后台线程未返回时锁定 → 返回后丢弃结果不写 `.export-password`。
8. **UI 测试（`egui_kittest` + 软件渲染样张）**：迁移沿用 `output_guard` 现有 kittest 点击范式；对统一向导的四种典型状态（涉密默认加密、非涉密可选明文、缺密码内嵌补设页、明文确认展开页）出 PNG 样张目视检查排版与对比度。UI 测试禁用「靠字符串查找按钮就能绕过状态」的假阳性：断言状态机字段与实际副作用（是否创建文件、是否发出任务）。

### 12.2 双版本与 CI 检查

每期收尾至少跑：
- `cargo fmt --all -- --check`
- `cargo clippy --locked --all-targets -- -D warnings`
- `cargo clippy --locked --features ai --all-targets -- -D warnings`（Linux 专有代码不随 Windows CI 编译，按 AGENTS 要求本机补 `cargo check --locked --no-default-features --features ai,linux-portal-dialogs` / `task-assistant,linux-portal-dialogs`）
- 相关测试按 `--test-threads=1` 串行跑；每期迁移涉及谁，就跑谁与其调用方的测试文件，不无谓全量重跑慢套件。

### 12.3 真机验收清单（自动化替代不了的部分）

- 真实 Word / WPS 打开 Office Agile 加密 `.docx` / `.xlsx` / `.wps` 并保存重开；主流 PDF 阅读器（系统阅读器、福昕/Adobe 等目标环境）打开 PDF AES-256。
- 三平台实体光盘刻录与追加、IS903 覆盖写入与回读、IS903 拔插后重连身份复核、加密 PDF 在另一台电脑直接打开。
- 备份与恢复在真实加密工作区往返：备份期间尝试改主密码触发代次不一致拒绝；恢复后要求旧登录密码重解锁、旧库/图片/词表完整可用。
- 一次性密码加密的 PDF 在导出后应用内直接预览成功、打印不二次确认明文（只确认打印风险）。

---

## 13. 分期迁移路线（每期可独立合入、不留双轨烂尾）

原则：每期结束时要么删干净旧路径，要么只保留明确的兼容适配层并在下一期清单里排定删除；每步 `clean cutover`，迁移完一个调用方就删掉它的旧写法。

| 期次 | 范围与改动 | 主要触碰文件 | 删除 / 收口目标 | 验收门槛 |
|---|---|---|---|---|
| **第 0 期：口径确认**（已完成 2026-12-23） | 用户已确认采纳第 14 节 D1–D5 全部推荐方案 | 本文档 | — | 口径已固化 |
| **第 1 期：加密原语与 7z 底座统一**（已完成 2026-12-23） | 新建 `pipeline/archive7z.rs`（泛型 `W: Write+Seek`）与 `seal.rs` 纯内存封装函数；`Protection::encode` 改为调用新原语的薄封装；`manuscript_io/archive.rs` 与 `data_backup/archive.rs` 共用参数构造函数；补交叉读取测试（含按块解码器读新编码器、高层独立 `ArchiveReader` 读 `PackageWriter`） | `src/export/protection.rs`、`src/manuscript_io/archive.rs`、`src/data_backup/archive.rs`、新 `src/export/pipeline/` | 消除三份重复的 `AesEncoderOptions` / `num_cycles_power=19` / `set_encrypt_header` 参数散落 | 已验证：双特性 clippy 零警告；pipeline 5、protection 23、manuscript_io 62、data_backup 11 个测试全绿 |
| **第 2 期：权限引擎、凭据显式传递与明文令牌**（已完成 2026-12-23） | 实现 `pipeline/policy.rs`（`Sensitivity`、`PolicyEngine`、`RiskFlags`、`PlaintextPermit`、`WorkspaceScope`）与 `pipeline/credential.rs`（`ExportKey`）；明文许可与 `ExportKey` 显式传入统一后台任务；介质刻录只收 `SealedBatch` | `src/export/pipeline/{policy,credential,seal}.rs`、`media_export.rs`、`export_flow.rs` | 明文刻录必须先拿 `PlaintextPermit`；删除字符串比较 | 权限矩阵表驱动测试、`PlaintextPermit` 锁定失效测试通过 |
| **第 3 期：起草页 + 稿件管理迁入统一 `ExportSession`**（已完成 2026-12-23） | 实现 `src/app/export_flow.rs` 向导窗口（内容勾选/本机与介质/封装 radio/密码方式与内嵌输入、内嵌明文确认页）+ `sink::write_local` + `Medium::burn_sealed`；`export_artifacts` 纯化为只产原始字节；起草页保留原目录层级并继续登记 `.gongwen-exports.json` 与清理替换的旧明文；迁移起草页定稿/另存/花脸稿/送批/稿件包 `.gwx`/批量 PDF/附件另存/销毁表/发文簿 | `src/export/mod.rs`、`redline.rs`、`draft_page/tasks.rs`、`version_diff.rs`、`app/export_flow.rs`、`tabs.rs`、`manuscript_ui/*`、`send_package_ui.rs`、`issue_ledger.rs` | 删除 `PdfExportDialog`、`manuscript_pdf_export` 字段、`choose_document_delivery` / `choose_draft_delivery` 与 `media_export` 旧浮窗；`ZipPasswordPurpose` 只剩 `Import` / `BackupImport` | 会话 kittest（确认前不写盘、明文内嵌确认、保存密码加密 7z 链路）与配置页/风险页样张目视通过 |
| **第 4 期：词表/词库/输入法/辅助出口 + 回导闭环**（已完成 2026-12-23） | 实现 `pipeline/inbound.rs`；迁移标准词库、模板、通讯录、校对词表（默认原生加密 xlsx）、四码词表、输入法词表与个人 JSON、OpenAPI、风格档案、用户自定义技能；导入端直接识别密码 7z 与 Office Agile 文件，先试已保存导出密码再走 `request_inbound_password` 统一密码框 | `vocabulary/exchange.rs`、`lexicon_jobs.rs`、`proofread_ui.rs`、`proofread_xlsx.rs`、`ime_page.rs`、`ime/data.rs`、`ime/manage.rs`、`ime/page/quick.rs`、`api_settings.rs`、`style_settings.rs`、`pi_skill_manager/mod.rs`、`ai_services/{style,skill_package}.rs` | 删除 `auxiliary_export.rs` 整文件与 `request_protected_archive` / `auxiliary_requires_protection`；删除业务明文裸写盘出口 | 词表明密往返与 7z / 加密 xlsx 回导测试通过 |
| **第 5 期：全量备份接入与最终清理**（已完成 2026-12-23） | 备份导出接入 `ExportSession`（`PasswordOffer::Backup` 独立密码、无明文 radio，校验不与登录密码相同）并保留 `data_backup.rs` 全部快照/内层密文/代次/恢复回滚内核；恢复密码框继续用仅保留导入用途的 `ZipPasswordDialog` | `data_safety.rs`、`data_backup.rs`（内核不动）、`manuscript_ui/{import,detail,sync_io}.rs` | 删除 `output_guard.rs`（含 `warning == ...` 特判、`active_export_credential` 栈注入、`pending_output` / `pending_export_password` 字段）、`DocumentGuard`、`write_final*`、`ZipPasswordPurpose` 全部导出变体；打印/剪贴板/外部打开改走 `open_export_risk_confirm` + `PlaintextPermit`；更新 `AGENTS.md`、`docs/encrypted-export-design.md`、`docs/optical-export.md` | 全仓 grep 无 `output_guard` / `DocumentGuard` / `active_export_credential` 残留（文档历史叙述除外） |

---

## 14. 已确认决策记录（2026-12-23 用户拍板：全部采纳推荐方案）

1. **D1（已确认）**：`.gwx` 稿件包与批量 PDF 7z 默认统一用已保存的**导出密码**加密，不再每次敲两遍独立密码；向导保留「本次换用其他密码…」展开项。跨机导入端与旧 `.gwx` 兼容完全不变。全量备份仍用独立备份密码，不适用本条。
2. **D2（已确认）**：所有业务介质刻录（起草页、送批材料、稿件 PDF、标准词库）统一**默认加密刻录**；用户可勾选「不加密（明文刻录）」，但必须经一次明文风险确认签发 `PlaintextPermit` 后才执行。设置页新增「允许未加密刻录到光盘 / IS903」开关（默认开），关闭后全部介质刻录强制加密。
3. **D3（已确认）**：`.gwx` 稿件同步包**永不提供明文导出**，保持加密 7z 容器（后缀 `.gwx`）与现有导入兼容。
4. **D4（已确认）**：无应用锁的普通工作区中，文档、词表、输入法与辅助数据的**业务明文导出统一确认一次明文风险**（纯内置静态公开内容如内置技能包除外）。此项在第 2 期生效，属明确的行为收紧（消除 `PII_EXPORT_WARNING` 等在 `!has_key` 时静默直写的不一致）。
5. **D5（已确认）**：非涉密（内部/公开/未标密）文档导出到**本机文件**默认仍为**明文**、每次确认一次风险（延续 2026-12-06 口径）；导出到**介质刻录**默认加密（D2），两个默认值互不干扰。

---

## 15. 实施时最容易踩的坑（提前备忘）

- **不要在内存框架里把备份和大附件包一次性塞进 `BTreeMap<String, Vec<u8>>`**：备份 8 GiB、`.gwx` 单批 1 GiB 是现有硬上限。内存载荷只给「单篇/小批文档、单表词库、介质刻录（受 ISO 镜像与 `MAX_IMAGE_BYTES` 等上限约束）」用；批量 7z 与备份走流式临时文件通道。
- **写盘清单与扩展名替换**：Typst/MD 加密后是 `.7z`、OFD 加密后是 `.ofd.7z`。`Protection::persist` 返回的路径映射目前同时用于清理旧明文同名文件（`naming::remove_replaced_plaintext`）与更新导出清单（`record_outputs`）。迁移到 `LocalFileSink` 时必须把「逻辑输入路径 → 实际落盘文件名」映射原样带回，不能丢。
- **已打开的未保存工作稿**：`.gwx` 导出前现有 `save_open_manuscripts_for_zip` 会把打开的脏草稿写回库（非草稿拒绝）。新会话把这一步放在 `AuthorizedExport` 之前的准备阶段（主线程确认，后台只读快照），不能为了纯函数让导出悄悄漏掉正在编辑的最新正文。
- **后台线程 SQLCipher / 资源库密钥句柄**：单测里 `KeyHandle` 是线程局部的，现有 worker 都有 `#[cfg(test)]` 传播 key handle 的代码块。新框架把「后台任务上下文」封装成一个统一的 `spawn_export_worker(scope, move |ctx| ...)`，在内部处理测试句柄传播、正式环境作用域校验和 `request_repaint`，各业务不再复制粘贴这段样板。
- **GTK 与 portal 文件框差异**：选目录（NativeFile 批量 PDF / 销毁表）同样走 `file_dialog::request_file` 体系（`FileDialogSpec::pick_folder()` 在 `src/app/file_dialog.rs:58` 已有，直接复用），不能在页面里直接调 `rfd` 阻塞 Wayland 主线程（AGENTS 明确红线）。

---

## 16. 收尾收口：单一模式裁决、用途绑定许可与动作合并确认（2026-12-24，架构统一阶段 5）

本节是阶段 4 审查后对第 6–8 节落地差距的统一收口，优先级高于上文过渡期的散落实现描述。
依据跟踪文档 `docs/architecture-unification-plan-2026-12-24.md` 已确认决策 1：默认封装档统一对齐 D5，
花脸稿、批量 PDF 不再硬编码默认 `NativeFile`。

### 16.1 单一 `ModeDecision` 与唯一收敛阶梯（`src/export/pipeline/policy.rs`）

- `SealOffer` 从 `export_flow.rs` 移入 `policy.rs`（`export_flow.rs` 以 `pub(crate) use` 保持原路径不断）：
  - `Auto { allow_native, allow_archive7z }`：默认档完全由 `PolicyEngine` 按 D4/D5 与目标介质推导。
    文档类入口（定稿导出、另存、花脸稿、写作成果 MD、内存 PDF 附件另存、发文登记簿、送批合并、
    销毁审批表、批量 PDF、单篇 PDF）统一改用 `Auto`；本机非涉密默认明文、介质默认加密，
    涉密有锁本机默认原生加密且禁明文。
  - `Choose { default, allow_native, allow_archive7z }`：保留给有明确业务默认档的特定格式
    （词表 `.xlsx` 原生加密、用户技能 7z/目录、输入法 7z 等），`default` 仍须经同一收敛阶梯过滤。
  - `ArchiveOnly`：永不提供明文选项。
- `PolicyEngine::mode_decision(offer, on_medium, external_open) -> ModeDecision` 同时给出
  `default_mode`、`allowed_native` / `allowed_archive7z` / `allowed_plaintext` 与 `risk_flags`。
  `clamp_mode`（当前档不可用时的唯一收敛顺序：`default_plaintext(on_medium)` → `NativeFile` →
  `Archive7z` → 允许的 `Plaintext`，原档仍合法时原样保留）与 `switch_target_mode`（本机明文切到介质
  退回加密默认档）取代原先 `open_export_session`、`normalize_choices`、
  `continue_session_after_gates_inner` 与 `render_configure` 介质 radio 四处各写一套的阶梯。

### 16.2 `PlaintextPermit` 用途绑定与单次消费（堵跨用途越权）

- 结构字段绑定 `on_medium: bool` 与 `used: AtomicBool`，持有 `grant`、`scope`。
- `PlaintextPermit::issue(risks, on_medium)` 强制要求风险位含对应目标的明文位
  （本机 `PLAINTEXT_FILE`、介质 `PLAINTEXT_MEDIA`）；只含 `EXTERNAL_OPEN` / `PII_CONTENT` 的确认
  无法再签出明文许可（原先 `seal_batch(Plaintext)` 只调 `permit.verify()` 造成越权写明文）。
- `seal_batch(..., on_medium)` 在 `Plaintext` 分支校验 `permit.verify_for(on_medium)`；
  `SealedBatch` 内部显式记录 `BatchProtection::{Encrypted, Plaintext, PublicStatic}`（不再用
  `permit.is_none()` 反推是否加密），并在 Sink/刻录真正交付前调用一次 `consume_sink_permit`：
  - `sink::write_local` 在整批写出前 `permit.consume(false)` 一次（多文件共用一次确认），逐文件仍由
    `PlaintextGrant::write` 做槽位/锁定复核与原子写；第二次使用同一许可立即报错。
  - `Medium::burn_sealed` 在刻录前 `permit.consume(true)`，本机明文许可不能拿去刻录。
- QuickRisk（打印、剪贴板、打开已存在文件）不再持有或签发 `PlaintextPermit`：回调签名改为
  `FnOnce(&mut GongwenApp)`，确认通过只做当前风险动作本身。

### 16.3 `AfterExportAction` 与向导内一次合并确认

- `ExportRequest` 用 `after: AfterExportAction`（`None` / `OpenInAppMemory` / `OpenExternal` / `Reveal`）
  取代布尔 `external_open_after`；`AfterExportAction::opens_external_program()` 决定是否加
  `RiskFlags::EXTERNAL_OPEN`。
- `PolicyEngine::session_risks(mode, on_medium, external_open)` 统一汇总向导风险位：明文方式叠加
  明文风险位，任何封装方式只要 `external_open` 为真都叠加 `EXTERNAL_OPEN`（修复旧代码只在明文分支
  拼 `EXTERNAL_OPEN`、加密方式永远进不了 Risk 页的问题）。
- 进入 Risk 页的判据改为 `!session.risk_confirmed && !session_risks.is_empty()`：加密导出但需外部打开
  也进一次 Risk 页；确认后加密分支只置 `session.external_open_confirmed = true`（布尔状态随
  `FlowOutcome.external_open_confirmed` 交给完成回调），**不签许可、导出完成后不再弹第二个模态框**。
  旧 `open_export_risk_confirm_after_success` 已删除；回调里仅保留「未在向导确认过」的防御性兜底。

### 16.4 QuickRisk 互斥 FIFO 队列

- `GongwenApp` 新增 `export_quick_risk_queue: VecDeque<QuickRiskConfirm>`（上限 `MAX_QUEUED_PROMPTS = 16`）：
  已有活动 QuickRisk 时新请求排入队尾，不再直接覆盖当前弹窗与闭包；取消/确认/当前项作用域失效后按
  FIFO 弹出下一项；锁定/切槽时当前项与队列一起清空。
- `export_quick_risk_window` 在导出向导、导入密码框或旧压缩包密码框打开时直接让步不渲染，杜绝同帧
  叠放模态。

### 16.5 `PublicStatic`、介质容量预检与非捕获脚手架清理

- `Sensitivity::PublicStatic` 补齐第五变体：纯内置静态公开内容（内置 Pi 技能 zip、`skill_pack` 的
  `.skill` 归档与 `gongwen-markdown` 目录展开）不弹业务明文确认、不签 `PlaintextPermit`。其中内置
  Pi 技能 zip 经 `seal_public_static_batch(entries, Sensitivity::PublicStatic)`（内部显式校验传入
  的敏感性确为 `PublicStatic`，防止把其它敏感性塞进免许可通道）+ `write_local` 原子落盘；`skill_pack`
  的归档与目录展开用内存压缩 / `storage::atomic_write` 原子落盘。`PublicStatic` 不进介质刻录，
  `write_local` / `burn_sealed` 也会拒绝对 `PublicStatic` 批次刻介质。因内置技能包属 AI 版专有功能，
  `Sensitivity::PublicStatic`、`BatchProtection::PublicStatic` 与 `seal_public_static_batch` 标
  `#[cfg(any(test, feature = "ai-workbench"))]`（沿用 `FieldId` 惯例）：AI 生产真实构造与使用、
  默认非 AI 生产构建零死代码告警、两版测试都照常覆盖。遗留无调用方的旧直写接口已清理（见 16.6）。
- 介质容量预检前移：worker 在 `seal_batch` 加密前调用 `Medium::precheck_entries_capacity`，对
  `Plaintext`（字节精确）与 `NativeFile` 下不压缩的原生加密格式（`.pdf`/`.docx`/`.xlsx`/`.wps`，按
  +1% + 32 KiB 上界）先 fail-fast；`Archive7z` 与转 7z 压缩的扩展名因压缩率未知跳过预估（避免误杀高
  压缩率文本），封装后 `ensure_capacity` 与刻录内终检原样保留。
- 非捕获（`!mdx::memory_files::output_is_captured()`）直接写盘的遗留脚手架按「先证无非捕获生产调用方，
  再纯化」原则逐函数清理（明细见本节末尾落地记录），过期注释（`seal.rs` 头部「第 3 期再接入」、
  `protection.rs` 引用已删除的 `DocumentGuard`）同步清理。

### 16.6 落地记录与验证数字（2026-12-24）

**三工作面实际落地**

1. **策略与流程面（`policy.rs` / `seal.rs` / `sink.rs` / `export_flow.rs` / `media_export.rs` / 调用方）**：
   - 文档类 5 组入口（`tabs.rs` 定稿导出、写作成果、起草页导出/另存、花脸稿导出）及 `issue_ledger.rs`
     （发文登记簿）、`send_package_ui.rs`（送批合并）、`manuscript_ui/disposal.rs`（销毁审批表）、
     `manuscript_ui/sync_io.rs`（批量 PDF 与单篇 PDF）默认 `seal_offer` 统一 `SealOffer::Auto`。
   - `open_export_session` 默认档、`normalize_choices` 归一、`continue_session_after_gates_inner`、
     `render_configure` 模式可用性与本机/介质切换全部改调 `mode_decision` / `clamp_mode` /
     `switch_target_mode`；切换模式或介质即 `reset_risk_confirmation` 清空旧许可与确认布尔位。
   - `PlaintextPermit` 全链路单次消费（`write_local` 整批消费一次、`burn_sealed` 刻录前消费）与
     `on_medium` 绑定；`QuickRiskActionFn` 改 `Box<dyn FnOnce(&mut GongwenApp)>`（`printing.rs`、
     `clipboard.rs`、`tabs.rs` 三处调用方同步更新），`export_quick_risk_queue` 队列上限 16，
     设置页 `can_change_export` 同时检查队列非空；锁定同时清空当前 QuickRisk 与队列。
2. **纯内存渲染与非捕获脚手架清理面（先逐一核查非捕获生产调用点，确认在 `capture_outputs` 内再纯化）**：
   - `redline.rs::write_files`：删除非捕获 `create_dir_all` 分支，唯一调用方在 `capture_outputs` 内。
   - `export/vocabulary.rs::write_workbook`：统一走 `mdx::memory_files::write_output`。
   - `export/typst/package.rs::write_package_with_base`：统一 `write_output`。
   - `export/print_trace.rs::stamp_outputs`：统一 `write_output`，删除非捕获失败删盘补偿（内存 map 整批失败即弃）。
   - `export/mod.rs::export_artifacts`：删除非捕获 `fs::create_dir_all` 与非捕获 `naming::record_outputs`
     分支（正式份号清单统一由落盘完成后的 `record_draft_export_manifest` 写）；保留 `write_pdf` 内的
     `output_is_captured` 分支——`sample_tests.rs` / `layout_checks.rs` / `identity_tests.rs` 及 `redline.rs`
     调用外部 `pdftotext` 的 ignored 样张/版面测试是真实的非捕获测试调用方，需真实 PDF 文件。
   - 非测试生产旁路 `export_all` / `export_all_with_numbering` 确认所有调用点均在 `#[cfg(test)]` 模块后，
     去掉 `#[allow(dead_code)]` 改为显式 `#[cfg(test)]` 封死生产旁路（不再新增 `#[allow]`）。
3. **公开静态技能与旧直写接口收口面**：
   - `pi_skill_manager/mod.rs::export_skill`（内置技能 zip）改为 `package.zip_bytes(name)` 内存压缩 →
     `seal_public_static_batch(..., Sensitivity::PublicStatic)` → `write_local(SingleFile)` 原子落盘；
     同文件用户技能导出从误传 `Context::default()` 修正为传入真实 `ctx` 打开 `ExportSession`。
   - 删除 `pi_agent/skills/store.rs` 旧非原子直写 `export`（生产唯一调用方已改走 `PublicStatic` 通道）。
   - `ai_services/skill_package.rs` 新增 `Package::zip_bytes` 内存压缩；`write_zip` 改 `zip_bytes` +
     `storage::atomic_write`、`write_dir` 逐文件 `atomic_write`；核实仅测试与 `#[cfg(test)]` 模块
     `agent/skill_files/package.rs` 使用后，标为 `#[cfg(test)]`（原任务书以为 `agent/skill_files/package.rs`
     是生产模块，核实其为 `#[cfg(test)]` 挂载，保留作测试辅助，无生产死代码）。
   - `skill_pack.rs::write_archive` 先在 `Cursor<Vec<u8>>` 内存压缩再 `storage::atomic_write`，
     `write_directory` 默认闭包改 `atomic_write`（保留 GWA2 密封写闭包路径）。

**主线程汇合验证数字（macOS，全部实测）**

- `cargo fmt --all -- --check` 零 diff；两特性 `cargo check --locked --all-targets` 0 error。
- 两特性 `cargo clippy --locked --all-targets --message-format short`：bin 25 条、test 13 条
  （与阶段 4 精确基线一致，逐条核对全部落在 `optical_image`/`optical_burn`/`macos_window`/
  `file_clipboard`/`theme/icons` 基线文件，阶段 5 改动文件 0 告警、无 `#[allow(dead_code)]` 压告警）。
- 串行全量 `cargo test --locked --all-targets -- --test-threads=1`：
  默认非 AI 版 **2560 通过 / 1 失败 / 68 忽略**；AI 版 `--features ai` **3652 通过 / 1 失败 / 100 忽略**。
  唯一失败均为既有基线 `draft_page::tests::ribbon_output_does_not_scroll_when_the_row_fits`
  （宽 760 溢出 6.59375 点，未改动未放宽）；阶段 5 新增策略/许可/队列/预检/内置技能原子导出单测
  在两版串行全局句柄环境下全部通过。
- 定向抽查确认已实际执行并通过：`mode_decision_unifies_d5_d2_defaults_and_fallback_ladders`、
  `plaintext_permit_enforces_target_risk_binding_and_single_use`、`public_static_skips_plaintext_permit_policy`、
  `precheck_before_sealing_is_exact_for_plaintext_and_skips_compressible_7z`、
  `quick_risk_queue_never_overwrites_and_drains_in_fifo_order`、`quick_risk_does_not_overlap_open_export_session`、
  `encrypted_external_open_session_confirms_risk_once_inside_wizard`、
  `builtin_skill_exports_public_static_zip_atomically`；`export_flow` 定向 17 通过 / 1 忽略。
- Python 自检 `check_gongwen_md.py --selftest`：`自查 48/48 条通过。`；Node pi-host 165 例
  （164 通过 / 1 跳过 / 0 失败）、离线写作判据 22/22；`typst_samples -- --ignored --skip us_defense`
  15 通过（`us_defense` 因硬编码本机 xlsx 路径不存在跳过）；`cargo build --release --locked` 通过。

**待真机验收（GUI）**

1. D5 默认档：非涉密定稿/花脸稿/批量 PDF 本机默认明文并只确认一次风险；切到光盘/IS903 自动退回加密默认档；
   秘密及以上有锁本机仍默认原生加密且不可选明文。
2. 加密导出并外部打开：向导 Risk 页合并显示一次「确认外部打开风险」，确认后不再弹第二个模态框。
3. QuickRisk 连续触发（如打印风险与打开已存在文件风险紧邻）：FIFO 逐项弹出、不覆盖当前弹窗，锁定后全部清空。
4. 内置技能 zip 导出与 `.skill` 包导出覆盖同名旧文件时原子替换，明文介质导出超容在加密前即拦截提示。
