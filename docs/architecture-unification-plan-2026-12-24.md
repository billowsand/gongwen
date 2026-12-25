# 统一架构收口实施计划与进度（2026-12-24）

本文记录 2026-12-24 跨领域一致性审查后启动的分阶段架构收口。目标是消除「底层原语已统一、上层流程/策略/名单各写一套」造成的维护困难与行为漂移，提升一致性、可维护性与用户体验。

## 一、已确认的产品与架构决策（用户拍板）

1. **默认封装档统一对齐 D5**：非涉密文档在本机导出默认明文（确认一次明文风险），介质导出默认加密；秘密、机密、绝密及认不出的非空密级仍须导出密码。花脸稿、批量 PDF 不再硬编码默认 `NativeFile`。
2. **维基作业纳入全局模型门禁**：维基作业与正文写作、风格学习一样进入 `begin_writing()` 全局模型互斥门禁；任务作业不占写作门禁（2026-11-10 已确认口径）保持不变。
3. **非写作作业允许恢复（含回执重放）**：任务整理/填写、维基归纳/整编/更新、风格学习接入已有的恢复 / 回执重放能力，避免崩溃或常规失败后从零重跑。具体启用方式需保证交付通道、权限闸门与幂等回执校验不变。
4. **规则判据单一事实源放在 Rust**：
   - 应用内导出、审校、自检、AI 工具全部使用纯 Rust 实现，最终应用仍是纯 Rust 程序，**不引入 Python 运行时依赖，也不调用 Python 子进程**。
   - 外部技能包 `check_gongwen_md.py` 保留为零依赖便携 Python 脚本，但判据由 Rust 规则表生成（生成文件入库并做无 diff 校验），外部 AI 工具无需 Rust 二进制即可使用。
   - Rust 与 Python 两侧跑同一组 golden fixtures / 差分测试保证结论一致。
   - 自检 issue 带稳定 `rule_id`，`gongwen-skill-eval.py` 按 `rule_id` 归类失败模式，不再用中文提示子串匹配。

## 二、统一工程约束

- 每个阶段结束：跑 `cargo fmt --all -- --check`、`cargo clippy --locked --all-targets`（CI 在 Windows 跑 `-D warnings`；本机 macOS 基线自带 25 条存量告警，来自 `optical_burn.rs`/`optical_image.rs` 仅 Linux 用到的函数与 macOS FFI 多余 `unsafe`，为避开并行顶栏改动不在阶段 0 清理这些文件；阶段验收要求「不新增 clippy 告警」，并持续检查 `cargo check` 两特性通过）、默认与 `--features ai` 相关测试、CI 口径串行全量测试、Node `pi-host` 测试、技能包自检脚本自测；测试通过后独立提交。
- 提交信息用中文 Conventional Commits，末尾带 `Co-Authored-By: Claude Code <noreply@anthropic.com>`。
- **每次只显式 `git add <本阶段文件路径>`**，不用 `git add -A`，避免把用户或其他并行会话的改动带进提交。
- 不改磁盘加密格式、GWA2 AAD 字符串与分隔符、SQLCipher `x'...'` raw key 写法、文件 GWA1/GWA2 解密兼容性。
- 交互调整优先复用现有向导风险页和已有组件，不做界面布局改版；如后续确需视觉/布局改版，先出可点设计稿确认。
- 避开 `main` 分支上其他并行会话正在修改的顶栏/UI 文件冲突；接手新阶段前先 `git status` 核对工作区。

## 三、阶段划分与进度

| 阶段 | 范围 | 状态 | 提交 | 验证记录 |
|---|---|---|---|---|
| 阶段 0 | P0 已证实缺陷快修 + 一致性护栏测试 + `AGENTS.md` 过时引用清理 | 已完成 | `01dd9e2f` | fmt 零 diff；clippy 两特性零新增（仅基线 25 条）；两特性 `cargo check --all-targets` 通过；非 AI 串行 2476 过 / 66 忽略，AI 串行 3547 过 / 98 忽略；Node pi-host 158 例（157 过 / 1 跳过）；Python 自检 30/30；非 AI release 构建通过。两版唯一失败 `draft_page::tests::ribbon_output_does_not_scroll_when_the_row_fits` 已在干净 HEAD `938f2148` 与更早 `89b8c92b` 的独立 worktree 复现相同溢出（6.59375 点），属本机既有基线失败，与本阶段无关 |
| 阶段 1 | 统一导入框架：`src/import/`（魔数/预算/容器/错误分类）+ `src/app/import_flow.rs`（凭证队列、唯一密码框、`WorkspaceGuard`、原子提交）；迁移主要导入入口并保留 `.gwx` 流式与备份严格策略参数 | 已完成 | `97da16d9` | fmt 零 diff；clippy 两特性与基线精确一致（25 条存量，零新增）；两特性 `cargo check --all-targets` 通过；非 AI 串行 2493 过 / 66 忽略（+17 例），AI 串行 3570 过 / 98 忽略；Node pi-host 158 例（157 过 / 1 跳过 / 0 失败）与离线判据测试 22/22、eval selftest 通过；Python 自检 30/30；非 AI release 构建通过（25 条基线 warning）。两版唯一失败仍为本机既有基线 `draft_page::tests::ribbon_output_does_not_scroll_when_the_row_fits`。落地出入与明细见 `docs/unified-import-design.md` 第 6 节 |
| 阶段 2 | 安全存储门面与后台任务守卫：`SlotCatalog` 单表派生名单、绑定槽位与句柄的 `SlotStorage`（AAD kind 内部推导）、统一 DB 开库参数与事务化迁移；轻量后台任务助手强制 `WorkspaceGuard` | 已完成 | `f563048a` | fmt 零 diff；clippy 两特性与基线精确一致（bin 25 条、test 13 条重复，零新增）；两特性 `cargo check --all-targets` 通过；非 AI 串行 2511 过 / 66 忽略（+18 例），AI 串行 3588 过 / 98 忽略（+18 例）；Node pi-host 158 例（157 过 / 1 跳过 / 0 失败）、离线判据测试 22/22、Python 自检 30/30；非 AI release 构建通过（25 条基线 warning）。两版唯一失败仍为本机既有基线 `draft_page::tests::ribbon_output_does_not_scroll_when_the_row_fits`（6.59375 点）。另修复：生产 worker 覆盖全局 `KEY_HANDLE` 与换 `unlock_id`、`apis`/资源目录递归探测与顶层迁移不对称循环隐患、切槽/冻结后晚到导入预览与知识库材料跨槽写入。落地明细见 `docs/unified-storage-design.md` 第 5 节 |
| 阶段 3 | Pi 作业统一规格与生命周期：Rust `PiJobSpec`（`job_spec.rs`）+ 结构体 `RecordInit` 收口 `PiRunRecord::start` + host `job-profile.mjs`/`jobProfile` 校验与共享交付 fixtures + 轻量恢复查询入口（复用既有状态区按钮与结果通道，不另造 UI JobRegistry）；落实维基门禁、frame 工具面收窄与非写作恢复 | 已完成 | `f22b5546` | fmt 零 diff；clippy 两特性均精确回到基线（bin 25 条 / test 13 条重复，零新增）；两特性 `cargo check --all-targets` 通过；非 AI 串行 2511 过 / 66 忽略，AI 串行最终代码 3601 过 / 98 忽略，两版唯一失败仍为本机既有基线 `ribbon_output_does_not_scroll_when_the_row_fits`（6.59375 点）；Node pi-host 165 例（164 过 / 1 跳过 / 0 失败）、离线判据测试 22/22、Python 自检 30/30；随包运行时清单 `shipped_pi_runtime_manifest --ignored` 通过；非 AI release 构建通过。本机 `runtime/pi` 已同步新 host 并重算 manifest（含新增 `job-profile.mjs`）；其余平台发布前须重建随包 `runtime/pi`。落地明细见 `docs/pi-jobs-unification-design.md` 第八节 |
| 阶段 4 | 公文领域规则与 Markdown 判据 SSOT：`DocTypeSpec`（字段/必填/列表策略/能力位）、共享 `markdown_syntax` 行分类与 `cn_num`、整行文号与密级行显示统一；规则表生成 Python 判据 + golden 差分 + `rule_id` | 已完成 | `c85fb433` | fmt 零 diff；clippy 两特性均精确基线（bin 25 条 / test 13 条重复，零新增）；两特性 `cargo check --all-targets` 通过；非 AI 串行 2553 过 / 68 忽略，AI 串行 3644 过 / 100 忽略，两版唯一失败仍为既有基线 `ribbon_output_does_not_scroll_when_the_row_fits`（6.59375 点）；AI 下 `skill_pack` 12 过 / 1 忽略；Python 自检 48/48、`RULE_IDS`（48）与评测 `RULE_ID_TO_MODE`（48）集合相等、`py_compile` 通过；`markdown_check_python_diff --ignored` 通过（94 用例覆盖全部 48 个 `rule_id`，差集与白名单均空且 `message` 全等）；`typst_samples --ignored --skip us_defense` 15/15 过（`us_defense` 硬编码外部 xlsx 本机缺失）；Node pi-host 165 例（164 过 / 1 跳过）、离线判据 22/22；非 AI release 构建通过。文号/密级/纪要代字/指人专办跨 Word/Typst/预览统一（修 PDF 纪要漏代字、纪要代字花脸漏标、`内部★长期`、议程「内部」期限误报待核实），`validator` 删 `is_advisory` 改显式 78 must / 11 advise 并对齐 4 项判据，审校接入 `export_risk_warnings`（仅数据行超宽与未闭合围栏），研报表单补 `research_security` 错误行。落地明细见 `docs/markdown-rules-ssot-design.md` 第六节 |
| 阶段 5 | 统一导出收尾收口：`PolicyEngine` 单一 `ModeDecision`（D5 默认档统一）、（内存 PDF 敏感性随会话显式携带已在阶段 0 提前完成）、向导内合并 `AfterExportAction` 确认、QuickRisk 互斥队列、permit 绑定与消耗、清理非捕获写盘与误导脚手架、介质容量预检前移、PublicStatic 原子写 | 已完成 | 串行全量：默认版 2560 通过/1 既有 ribbon 基线失败/68 忽略，AI 版 3652 通过/1 同一基线失败/100 忽略；两特性 clippy bin 25 / test 13 零新增告警、check 0 error；fmt 零 diff；Python 48/48、Node 164/1 skip、离线 22/22、样张 15 过；默认 release 构建通过。明细见 `docs/unified-export-design.md` §16.6 | `05ea289d` |
| 阶段 6 | 存储快速路径 + 诊断缓存：`schema_meta` 模块版本标记与开库只读快速路径（稿件库/知识库/维基/词表/资源/任务助手）、`Lexicon` 预编译字面匹配器与 `resolved_shared` 缓存、校验共享 masked 文本、`platform::check::Check` 首批适配器 | 已完成 | fmt 零 diff；clippy 两特性零告警、两特性 `cargo check --all-targets` 通过；默认串行 2786 通过 / 1 既有 `source_nav` 基线失败 / 69 忽略，AI 串行 3878 通过 / 1 同一基线失败 / 101 忽略；Python 自检 55/55；本机 Node pi-host 139 通过 / 4 既有环境依赖失败 / 1 跳过（test/encryption、stability 的 `pi-durable/testing` 导出不匹配及两项真实 harness 用例，与本阶段无关） | `08adf939` |
| 阶段 7 | 检索与元数据性能收口：知识库本地检索候选 JOIN 直接取正文消除 N+1、摘要大小写折叠按需计算；快捷查找正文检索防抖 + 全局代次 token + `spawn_guarded_task` 后台另开库连接；发文字号最高流水改查 `issue_register(scheme, year, code, serial)` 索引并在迁移时补全自动台账；引用来源单次 CTE 联表投影消除逐篇回查 | 已完成 | fmt 零 diff；clippy 两特性零告警、两特性 `cargo check --all-targets` 通过；默认串行 2788 通过 / 1 既有 `source_nav` 基线失败 / 69 忽略，AI 串行 3880 通过 / 1 同一基线失败 / 101 忽略；Python 自检 55/55；本机 Node pi-host 139 通过 / 4 既有环境依赖失败 / 1 跳过（与阶段 6 相同） | `adc11d4e` |
| 阶段 8 | 后台任务与渲染编排：抽取 `src/app/task_center.rs`（每任务独立 channel、`try_recv` 无全局锁、`WorkspaceGuard` 守卫），迁移文件汇编、发文登记簿同步与文件复制任务并移除对应 `WorkerResult` 变体；文件汇编改由 `BatchPlan`/`RenderPlan`/`Artifact` 驱动并走 `TaskCenter`；印制追溯 `stamp_outputs` 回传加码后的主 PDF 字节，消除导出主链的二次读回。目录与连续页码仍需额外整份排版和界面选项，按不损失性能原则继续显式拒绝/后置 | 已完成 | fmt 零 diff；clippy 两特性零告警、两特性 `cargo check --all-targets` 通过；默认串行 2790 通过 / 1 既有 `source_nav` 基线失败 / 69 忽略，AI 串行 3882 通过 / 1 同一基线失败 / 101 忽略；Python 自检 55/55；本机 Node pi-host 139 通过 / 4 既有环境依赖失败 / 1 跳过（与阶段 6/7 相同） | `685c1fb4` |
| 阶段 9 | 旧 agent 边界与导入阶段协议：把数据接口工作台 `api` / `api_import` / `apidef` / `argcheck` 从 `src/agent/` 迁到顶层 `src/api_workbench/`，Pi 与界面/旧 agent 统一单向引用；`ImportSession` worker 与 `TaskCenter` 对齐，启动时捕获父线程 `WorkerContextSnapshot`（密钥句柄与测试配置目录）并进入作用域，准备阶段不再落回真实配置目录 | 已完成 | fmt 零 diff；clippy 两特性零告警、两特性 `cargo check --all-targets` 通过；`api_workbench` 迁移后 90 过 / 2 忽略；默认串行 2791 通过 / 1 既有 `source_nav` 基线失败 / 69 忽略，AI 串行 3883 通过 / 1 同一基线失败 / 101 忽略；Python 自检 55/55；本机 Node pi-host 139 通过 / 4 既有环境依赖失败 / 1 跳过（与阶段 6–8 相同） | `ff28462e` |

## 四、已确认「不要误改」的既有边界

- 文件对话框已全部走 `src/app/file_dialog.rs`，不直调 `rfd`。
- AEAD/GWA2 原语只在 `vault.rs`；`pi_agent/process.rs::run` 进程泵、SSE 解析与 `aux_chat` 主通道已统一。
- 代码 diff（`diff.rs`）与花脸稿视觉 diff（`visual_diff/`）是有意分层，不合并。
- `.gwx` 使用 `BlockDecoder` 按需读块流式处理大包是合理设计，导入统一层保留流式接口，不强改全内存 `BTreeMap`。
- 任务作业不占写作模型门禁是已拍板口径，保持不改。
