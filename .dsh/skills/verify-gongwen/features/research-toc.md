# 研究报告目录标记（research-toc）

返回 [SKILL.md](../SKILL.md)；参考图 [references/research-toc.png](../references/research-toc.png)。

## 锚点契约

研究报告的「目录标记」是 `<!-- [目录] -->`：研究报告正文里有这个独占一行的标记才排目录，目录排在标记所在处（单用大写罗马页码）。对用户可观察的约定：

1. **只给研究报告**：公文（非 `TemplateKind::ResearchReport`）里功能区不出现目录标记入口；命令面板里该命令可搜到但禁用并写明原因「目录标记只用于研究报告。」。
2. **功能区可点**：「插入」功能区有常驻「目录标记」按钮；「研报」功能区的「区段标记」下拉里也有「目录」项。两者最终都调 `DraftPage::insert_section_marker(ctx, "<!-- [目录] -->", ...)`。
3. **命令面板可搜并回车执行**：标题「插入目录标记（<!-- [目录] -->）」，分组「插入」，别名 `目录 目录页 目次 目录标记 markdown toc mulu`，`CommandId::InsertTocMarker`。
4. **重复执行不重复插入**：目录标记全篇只允许一个；再次点击/回车不再新增，状态栏写「…已在稿中，不重复插入。」。

对应代码事实（本验证基线 `20727ed1`）：

| 环节 | 位置 |
| --- | --- |
| 插入/去重实现 | `src/draft_page/markdown.rs::insert_section_marker`（单实例标记在稿中即早退） |
| 「插入」功能区按钮 | `src/draft_page/ribbon.rs::ribbon_insert`（`research &&`「目录标记」） |
| 「研报」功能区菜单 | `src/draft_page/ribbon.rs::ribbon_research` 的 `markers[0]`（「目录」） |
| 命令登记 | `src/app/quick_find/commands.rs` 的 `COMMANDS`：`spec!(InsertTocMarker, "插入目录标记（<!-- [目录] -->）", …)` |
| 可用性 | 同文件 `availability`：非研报返回 `Err("目录标记只用于研究报告。")` |
| 执行 | 同文件 `run`：`CommandId::InsertTocMarker => insert_section_marker(..., "<!-- [目录] -->", "目录标记")` |

历史缺陷：`efd867fb`「fix: 补齐目录标记的插入功能区与命令面板入口」之前，插入功能区按钮与命令面板条目都不存在；`99a646a1`「fix: 恢复插入分区与命令面板的附录附件标记入口」是同类回归。因此只断言菜单可见或只直接调 `commands::run` 都不够，必须有「从真实控件点/搜进去」的用例。

## 固定验收入口

```powershell
# 在仓库根执行；可选：$env:CARGO_TARGET_DIR='<已有构建缓存目录>'
cargo test --locked --bin gongwen-assistant toc_marker -- --test-threads=1
```

必须串行（`--test-threads=1`）；不要跑全量测试；不要改 `Cargo.toml`/`Cargo.lock`；不要打开生产 AccessKit。AI 版可选：

```powershell
cargo test --locked --no-default-features --features ai,linux-gtk-dialogs --bin gongwen-assistant toc_marker -- --test-threads=1
```

## 测试矩阵

| 测试 | 来源 | 走真实 UI 吗 | 钉住什么 |
| --- | --- | --- | --- |
| `app::toc_marker_ui_tests::toc_marker_insert_ribbon_button_inserts_once_through_real_ui` | 新增 | 是：`harness_ui_state` 渲染 `ribbon()`，用 kittest 点「目录标记」两次 | 插入功能区入口存在；第一次插 1 个、状态栏确认；第二次仍 1 个且提示「不重复插入」 |
| `app::toc_marker_ui_tests::toc_marker_research_ribbon_menu_inserts_once_through_real_ui` | 新增 | 是：点「区段标记」展开下拉，再点「目录」两次 | 研报菜单入口存在；点击菜单项真的走插入路径；不重复插入 |
| `app::quick_find::ui::tests::toc_marker_command_palette_search_and_enter_inserts_once` | 新增 | 是：`open_quick_find()` → `quick_find_window()` 真帧；`Event::Text("目录标记")` 写进检索框，`Enter` 执行；断言 `state.query == "目录标记"` 且选中 `Target::Command(InsertTocMarker)` | 命令面板能搜到并选中该命令；回车真的插入且只插一次；再搜再回车不重复 |
| `app::quick_find::ui::tests::toc_marker_command_palette_refuses_non_research_report` | 新增 | 是：公文稿上同样搜「目录标记」并回车 | 非研报：命令可搜到但 `enabled == false`、副标题含「研究报告」；回车只写 `command_notice`、面板保持打开、正文 0 个标记 |
| `app::quick_find::commands::tests::toc_marker_command_requires_research_report_and_inserts_once` | 既有 | 否：直接 `availability`/`run` | 逻辑层：非研报拒绝、研报插入、再执行不重复。**入口缺失时仍通过** |
| `mdx::parser::tests::detects_toc_marker_in_place` | 既有 | 否：纯解析 | 解析器把目录标记解析成 `Block::Toc`，不原样印成段落；被 `toc_marker` 过滤器顺带命中 |

「测试名含 `toc_marker`」是固定过滤器的前提（模块名 `toc_marker_ui_tests` 与四个函数名都满足）。新增用例的无障碍断言沿用 `test_support.rs` 的关闭决定，不新增依赖与测试框架。

## 本次实测（2027-01-02）

- 默认版固定命令：**6 passed; 0 failed; 1 ignored; 3279 filtered out**（`target/verify/gongwen/green-default.log`，`EXIT=0`）。
- 提交前分支已 rebase 到 `20727ed1`；相对回放基线 `85ff81cd` 的变化只涉及版本号、README、发布说明与文档截图，不涉及本锚点源码。rebase 后默认版固定命令复跑仍为 **6 passed; 0 failed; 1 ignored**，`green-default.log` 是这次复跑的输出。
- AI 版固定命令：**本次未跑完**。2027-01-02 发起后因构建耗时过长，在收尾时主动中止（非编译失败）；`target/verify/gongwen/green-ai.log` 只有 `Compiling …` 行与 `EXIT=1`，没有测试结果或编译错误文本；按未完成处理，不构成通过或失败证据。默认版是必跑项且已全绿；时间允许时按 [SKILL.md](../SKILL.md) 的 AI 版命令重跑。
- 参考图重生成：`research_toc_reference_png_sample -- --ignored` → 1 passed（`target/verify/gongwen/ignored-reference-png.log`）。
- 既有 `marker_menu_tests`：1 passed（`target/verify/gongwen/existing-marker-menu-tests.log`）。

### 红绿回放结果

| 回放 | 临时改动 | 固定命令结果 | 失败点 |
| --- | --- | --- | --- |
| 红 A（功能区缺入口） | 删 `ribbon_insert` 的目录标记按钮块 + `ribbon_research` 的「目录」菜单项；`ribbon.rs` 少 19 行 | 4 passed; 2 failed; 1 ignored（`red-ribbon-missing.log`，`EXIT=101`） | 两条功能区 UI 用例断言失败：「研究报告的「插入」功能区应提供「目录标记」按钮」「「区段标记」下拉应提供「目录」项」。既有逻辑级用例、两条命令面板用例通过 |
| 红 B（命令面板缺登记） | 恢复 `ribbon.rs` 后，删 `COMMANDS` 的 `spec!(InsertTocMarker, …)`；`commands.rs` 少 9 行；枚举/`availability`/`run` 分支保留 | 4 passed; 2 failed; 1 ignored（`red-palette-missing.log`，`EXIT=101`） | 两条命令面板 UI 用例失败：「搜「目录标记」应选中目录标记命令；实际结果：[]」「命令面板应登记目录标记命令，才能在公文里说明它只用于研究报告」。两条功能区用例、既有逻辑级用例通过 |
| 绿（恢复） | 从回放前的备份拷回 `ribbon.rs` 与 `commands.rs`（安全步骤见 [SKILL.md](../SKILL.md)「红绿回放」，不要用 `git checkout --` 丢弃未提交改动），`git diff` 对两文件为空 | 6 passed; 0 failed; 1 ignored（`green-default.log`，`EXIT=0`） | — |

日志目录（相对仓库根）：`target/verify/gongwen/`（gitignored，不入库；本次实测环境的绝对路径见交付报告）。临时改动未提交，恢复后 `git status --short` 只余本闭环的源码/技能文件。

## 参考图

- 入库文件：[references/research-toc.png](../references/research-toc.png)（1280×620，80237 字节，Smartisan 主题）。
- 内容：标题栏（「稿件管理」+ 研究报告标签）→ 功能区卡（「研报」高亮）→ 展开的「区段标记」下拉；「前置部分」第一项即「目录」（左侧目录图标）。同一帧里还能看到「正文与结构」「附录与后置部分」的其余标记项。
- 生成：`research_toc_reference_png_sample`（`#[ignore]`）经 `egui_kittest` 真点开下拉后，把当前帧 `FullOutput` 交给仓库现有 `ui_snapshot::Canvas::render` 写回上表路径；测试内 `CanvasTextures` 仅把 kittest 纹理增量转交 `Canvas::absorb`。命令与步数见 [SKILL.md](../SKILL.md)「参考图」一节。不是伪造或手工拼图，也不做自动像素 diff。

## 边界

- 本闭环是进程内 egui 帧（kittest / `run_ui`），不是 `cargo run` 真机窗口；无障碍断言关闭，不验证生产 AccessKit（产品口径本来就是不启用）。
- 参考图只作人工目视基准，不替代根 `AGENTS.md` 的「真机截图 + 视觉模型 PASS + `tmp/visual-verify/<任务>/` 留证」流程；改界面/文稿样式仍须走那一套。
- 只钉目录标记这一个锚点；其它标记、命令与导出排版不在内。
- 固定过滤器会顺带列出 ignored 参考图用例（显示 ignored）与既有解析器用例；前者默认不执行，后者不是本次新增覆盖。
- AI 版构建本次未完成（见上）；新增测试代码不含 `cfg(feature)` 分支且默认版已编过，但不能据此声称 AI 版已验证。
