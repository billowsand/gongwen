# Pi 作业统一规格、门禁与恢复设计（架构统一阶段 3）

日期：2026-12-24

本文是 `docs/architecture-unification-plan-2026-12-24.md` 阶段 3 的设计与落地记录。目标：把七类 Pi 作业（正文写作、任务整理、任务填写、维基框架、维基整编、维基更新、风格学习，外加能力校准）在 Rust 与 host 两侧分散的「类型判定、交付通道、工具白名单、记录初始化、门禁与恢复」收口到单表与统一装配原语，并落实三项已拍板口径：

1. 维基作业纳入 `begin_writing()` 全局模型互斥门禁（与写作、风格学习、能力测试一致）；任务作业不占写作门禁不变。
2. 非写作作业（任务、维基、风格学习）开放 `resume` / 回执重放能力，并提供不改动现有布局的恢复入口。
3. 判据与规则不引入 Python 运行时；阶段 3 所有交付校验仍在 host / Rust 现有确定性闸门执行。

## 一、兼容与不变底线

- `PROTOCOL_VERSION = 4` 与 `HOST_VERSION = "0.5.2"` 保持不变：`jobProfile` 在 init 中作为可选字段加入，`validateInit` 与 Rust `InitMessage` 双向兼容旧对端（旧 host 忽略该字段按 `skill`/`kind` 推导；新 host 收到缺省 `jobProfile` 时按同一 `deriveProfileFromTask` 规则归一化）。不升版本号，避免切断现有可恢复正文轮次的 `host_version` 一致性检查。
- `PiRunRecord` 落盘 JSON 字段名与 serde 兼容规则不变（新增字段必须 `#[serde(default)]`）；`user_version`、GWA2 AAD、SQLCipher key 语句不动。
- 三类交付权限红线不变：写作技能交 `document`/`report`、风格只交 `style` 且只进设置页编辑器、任务与维基交 `task`；`submit_task` 不做事实核查，确定性证据/日期/候选/目标 ID 复核仍在 Rust 原解析器执行。
- UI 不改动布局：恢复入口只复用现有卡片/状态区的按钮与文字位置。

## 二、Rust 单一作业分类 `PiJobKind`（`src/pi_agent/job_spec.rs`）

- `PiJobKind`：`Writing` / `TaskExtract` / `TaskFill` / `WikiFrame` / `WikiWrite` / `WikiUpdate` / `StyleLearn` / `Calibration`（snake_case 稳定英文标识）。
- `DeliveryProfile`：`Document` / `Report` / `Style` / `Task`，映射 receipt kind 字符串与提交工具名（`submit_document` / `finish_report` / `submit_style` / `submit_task`）。
- 由 `classify(skill: Option<&str>, kind_label: &str)` 单一函数推导分类；以下属性全部由分类派生（不再散落字面数组）：
  - 固定中文 `kind` 标签（`"任务整理"`/`"任务填写"`/`"维基框架"`/`"维基整编"`/`"维基更新"`/`"风格档案"`）；
  - `DeliveryProfile` 与回执 `receiptKinds`（写作类为 `["document", "report"]` 兼容回执，风格 `["style"]`，任务/维基 `["task"]`）；
  - 是否占写作门禁 `uses_writing_gate()`（Writing/StyleLearn/Wiki*/Calibration = true；TaskExtract/TaskFill = false）；
  - 保留目录键 `reserved_doc_key()`（复用 `task_jobs` / `wiki_jobs` / `style_learning` 导出的常量，禁两处写数值）；
  - `ToolProfile`（写作全集 / 任务四工具+维基只读 / 维基框架三工具 / 维基整编更新含维基只读 / 风格无领域工具）与 host `jobProfile.domainTools` 对齐；`wiki_frame` 工具白名单统一为 `kb_search`/`kb_read`/`current_date`（修正此前 Rust 允许 wiki 工具而 host 不给的漂移）。
- `process.rs` 准入检查（选区/材料）与 `Submitted` 回执 `expected_kind` 推导、准入标签全部改调 `job_spec`，消除同模块重复推导 `is_task_skill` / `is_wiki_skill` / `STYLE_SKILL`。

## 三、Host `jobProfile`（`pi-host/src/job-profile.mjs`）

- 单模块导出交付类型、提交工具名映射、内置技能名集合、`WIKI_DELIVERY` 表、`DOMAIN_TOOL_NAMES`（测试对账或常量列表）、`resolveJobProfile(task, explicit)` / `profileOf(task)`。
- 规范化输出字段：`{ kind, delivery, submitTool, deliverFile, domainTools, receiptKinds, reportLike, phasedAllowed }`。
  - `explicit`（init 传来的 `jobProfile`）若存在：逐项校验枚举与字段白名单，并与按 `task.skill`/`task.kind` 推导的权威结果核对 `delivery`、`deliverFile`、`domainTools`、`receiptKinds` 完全一致——**禁止调用方借 `jobProfile` 提权或绕开技能交付白名单**；不一致抛错并由 `validateInit` 包装为 `ProtocolError`。
  - `explicit` 缺省时返回与旧 host 各分支逐项等价的归一化结果。`task.jobProfile` 也挂到规范化 task 上，供 `systemPrompt`/`userPrompt`/`budget.mjs`/`style.mjs`/`task.mjs` 经 `profileOf(task)` 使用。
- `agent.mjs`（工具组、submit 准入、`expectedKinds`、补交提示）、`budget.mjs`（`isReportTask`）、`style.mjs`（`isStyleTask`、`submit_style` 名与工具准入）、`task.mjs`（`isTaskTask`、`isJsonTask`、`wikiDelivery`、技能名常量）、`prompt.mjs`（正文/清单技能名单复用常量）统一从 `job-profile.mjs` 派生。host 提示正文不改字面值，避免影响既有模型行为与提示测试。

## 四、`RecordInit` 与非写作 `resume`

- `PiRunRecord::start(init: RecordInit)` 替代 17 个位置参数；各调用点（写作 fresh/restart、任务、风格、维基三作业、能力校准及各测试）改传 `RecordInit`。
- 非写作 `resume`（复用原 `run_id`/`request_id`/工作区目录，用 `PiWorkspace::reopen` + `PiRunRecord::read_from` + `reconcile_run_record` + `check_resume(label, run_id, "")` + 工作区文件与技能快照校验 + 当前模型与记录模型一致校验）：
  - 记录日志一律 `PiRunLog::open_existing`（禁止用 `PiRunLog::open` 把旧记录覆盖写回 `Running`）；
  - `PiTask` 的 `request`/`kind`/`system_date`/`skill`/`materials`/`strategy`/`capability` 全部沿用 `record`（保证 `input/request.md` 哈希与 host `ProgressRegistry.identityOf` 一致），风格保留原 `input/style-guide.json` 不动；
  - `job.resume = true`、`before = ""`、`base = ""`；工具 `PiToolContext` 严格按原作业类型重建（含 `task_only`/`wiki_job`/`wiki_frame_job`/`wiki` 挂载差异）；
  - 任务交付复核日期用 `record.system_date`（防止跨午夜恢复导致日期基准漂移）；维基/任务/风格交付仍走原 `parse_*` / `validate_draft` / `profile_from_draft` 确定性校验，所需上下文从原工作区 `input/` 与 `record` 重建；
  - 显式用户恢复时 `Delivered` 可凭已落盘 `receipt.json` 由 host 直接重放（不调模型），伪造 `recovered` 标记仍被 `preexisting_receipt` 拦截。
- 找回入口：`recovery::find_recoverable_job_run(doc_key, kind_label)` 扫描对应保留目录键下的 `run-*`，先 `reconcile_run_record` 纠正无主 `Running`，只挑 `Failed`/`Interrupted`/`Parked` 且未 `delivery_rejected` 的最近一条（避免把几周前已 `Delivered` 的旧作业反复捞出）。
- 作业一旦交付成功，运行记录转入 `Delivered` 终态，`find_recoverable_job_run` 只捞 `Failed`/`Interrupted`/`Parked`，因此恢复入口在重跑成功后自动收敛，不额外把非正文交付标成「正文已写入」的 `Accepted`（`consume_run` 保持只服务正文写入路径）。

## 五、维基门禁与 UI 接线

- `src/app/wiki.rs` 的 `start_wiki_frame` / `start_wiki_write` / `start_wiki_update` 在 UI 线程同步调用 `begin_writing()`，失败写现有 wiki 错误字段并返回，成功后把 `PiWritingGuard` move 进 worker 线程闭包持有至 `run` 结束。不在 `wiki_jobs.rs` 内二次获取（`begin_writing` 不可重入）。
- 门禁报错文案、注释与 `AGENTS.md` / `docs/wiki-knowledge-base-design.md` 的「维基不占写作门禁」旧表述同步更新；`docs/release-notes` 历史记录不改。
- 各非写作页面在现有状态/错误文案旁复用现有按钮样式加「恢复作业」（存在可恢复运行时显示）：点击后走与 fresh 完全相同的 worker channel 与主线程结果处理分支；成功后按原交付处理函数收尾（维基进提案/审核台、任务整理进 `commit_extraction`、填写经 `fill_result_matches` 校验、风格进编辑器且保存才生效），状态转 `Delivered` 后恢复按钮自然消失。

## 六、共享交付 fixtures 与跨侧对账测试

- 新增 `tests/fixtures/pi_delivery/`（入库，仅测试引用；host 运行时不读 fixtures）：
  - 风格档案 golden 用例（合法与各类越界/未知字段/重复编号）：Rust `style_learning::validate_draft` 与 host `validateStyleDraft` 跑同一组用例断言 accept/reject 完全一致；
  - 任务交付用例（带原样 `source` 原文与连续 `evidence`）：host `validateTaskPayload` 与 Rust `task_jobs` 交付解析器跑同一组用例断言一致（若 Rust 证据/日期规则比 host 结构校验严，用例按两者共同契约设计并在文件注明差异点）。
- `pi-host/test/` 补：
  - `jobProfile` 校验与回退等价测试、非写作 resume 回执重放（0 模型请求返回 `style`/`task` 回执、错 kind 回执报 `receipt_kind_mismatch`、无回执续交提示用 `submit_task`/`submit_style`）；
  - Rust 与 host 常量对账补全：提问 `2` 批 / `3` 题、维基工具上限 `12` 与 `WIKI_TOOLS` 名单、内置 5 正文技能与 `gongwen-extract` 名单对账。

## 七、本地验证与随包运行时

- host 测试直接读 `pi-host/src`（`runtime/pi/bin/node --test`）；Rust 真 host 集成验证设 `GONGWEN_PI_RUNTIME_DIR=<repo>/tmp/pi-runtime`（其 `host` 软链指向 `pi-host/src`）与 `GONGWEN_PI_NODE`。
- `runtime/pi/` 是 gitignore 的本机运行目录：把改后的 `pi-host/src/*.mjs` 同步到本机 `runtime/pi/host/` 并运行 `scripts/pi-runtime-manifest.mjs` 重算本机 manifest，保证本机 bundled 模式与随包 `shipped_pi_runtime_manifest`（可选）一致；版本号不变。发布时其他平台仍须按发布流程重建对应平台运行时（写入 `AGENTS.md` 口径）。

## 八、落地补充（与实现逐项核对后的最终口径）

1. **`RecordInit` 收口**：`recovery.rs` 定义 `pub(crate) struct RecordInit<'a>`（**16 个字段**，与原
   位置参数一一对应、全部带中文 doc）；`PiRunRecord::start(init: RecordInit<'_>)` 内部解构后按原顺序算
   baseline/base/input/input_request 哈希，字节行为不变。改前全仓实际有 **16 处**原有调用全部迁移，
   加测试夹具后共 17 处 `start(` 全部传单个结构体。
2. **恢复上下文文件 `job-context.json`**：
   - 放在宿主运行目录 `workspace.run/job-context.json`（与 `run.json` 同级，**不在 `input/` 快照目录内**），
     因此写读它不触发 `check_workspace_files` 的 `input/` 哈希误报，模型侧也没有写它的工具权限。
   - 读写走 `crate::vault::write_path` 与 `recovery` 的有界读取（GWA2 工作区自动密封一致），JSON 带 `kind`
     标识（`task_extract` / `task_fill` / `style_learn` / `wiki_frame` / `wiki_write` / `wiki_update`）。
   - 读取时不盲信上下文里的 `source` / `samples`：重新切分材料并核对 SHA-256 与 `record.materials` 一致，
     不一致直接中文 Err；`resume` 前置统一过 `prepare_job_resume`（工作区归属、`kind`/`skill` 匹配、
     可恢复状态、非 `delivery_rejected`、模型 provider/model 一致、原 `input/` 文件快照校验），全部通过才启动 host。
3. **`find_recoverable` 与 `has_recoverable` 分离**：
   - `job_spec::find_recoverable(kind)` 无缓存，供点击「继续」真正执行时二次确认工作区引用。
   - `job_spec::has_recoverable(kind) -> bool` 带 1.5 秒 `thread_local!` 缓存，专供按钮可见性每帧查询，
     避免 egui 每帧扫盘读 `run.json`；成功后状态转 `Delivered`，1.5 秒内恢复按钮自然消失。
4. **任务填写恢复与草稿强绑定（防串草稿）**：`TaskFillContext` 额外持久化 `draft_id`（即 `current.id`），
   `resume_job_source` 对填写作业返回 `(draft_id, source)`。`resume_task_fill` 在置 `fill_busy` 与启动
   worker **之前**先在本地读取并核对 `bound_id == 当前打开草稿.id`：不一致直接显示「这条未完成的填写属于
   另一项任务，请先打开对应任务的「从文字填写」表单再继续。」且不启动作业；一致才启动，结果仍走原
   `fill_result_matches` 与 `apply_from` 链。恢复材料整理同样沿用原 `Extraction` → `commit_extraction` 链
   （`source_fingerprint` 抽成 fresh/resume 共用的 `title\0source` SHA-256 函数）。
5. **跨语言 `jobProfile` 黄金夹具**：新增 `tests/fixtures/pi_jobs/job_profiles.json`（15 条：无 skill、
   空串 `""`、5 个正文技能、`gongwen-extract`、用户自定义技能、任务 2、维基 3、风格 1）。Rust 测试
   `wire_profile与host共享黄金夹具逐字段一致` 断言 `serde_json::to_value(wire_profile(skill))` 逐字节等于
   夹具 `profile`；Node 测试断言 `deriveProfile({ skill })` 与夹具 `deepEqual`，并逐项验证
   `resolveJobProfile` 接受真值、拒绝篡改。同时修掉 `Some("")` 空串在 Rust 归 `Custom` 而 host 归 `writing`
   的边界差异（Rust 现在把空串技能与无技能一致处理）。风格交付共享夹具在
   `tests/fixtures/pi_delivery/style/`（17 条），Rust `validate_draft` 与 host `validateStyleDraft` 同判。
6. **非写作恢复测试覆盖**：E 侧已覆盖任务整理失败→resume 假 host 端到端成功、`deadline` 取
   `record.system_date`（而非真实今天）的回执重放、风格 `submit_style` 回执重放且 `input/` 字节不变、
   六类上下文 serde 往返不破坏 `check_workspace_files`、篡改 `source` 拒读。维基三作业恢复有前置拒绝与
   上下文往返测试（未跑真资料库命中的假 host 端到端，真机验收时重点核对「继续未完成的整编/更新」）。
