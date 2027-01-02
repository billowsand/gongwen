---
name: verify-gongwen
description: 对 gongwen（公文助手）研究报告「目录标记」做进程内验证闭环：运行固定 toc_marker 验收测试、从真实控件点击与命令面板搜索回车执行、回放 efd867fb/99a646a1 式缺入口缺陷并核对红绿日志与参考图。改动目录标记的功能区/命令面板入口，或要向用户证明该锚点有真实 UI 回归保护时使用。
---

# verify-gongwen：研究报告目录标记验证闭环

锚点：研究报告的「目录标记」（`<!-- [目录] -->`）**只用于研究报告**，可从**功能区**或**命令面板搜索后回车**执行，重复执行**不重复插入**。入口、断言矩阵与本次实测记录见 [features/research-toc.md](features/research-toc.md)；参考图见 [references/research-toc.png](references/research-toc.png)。feature 索引与新增约定见 [features/README.md](features/README.md)。

## 何时用

- 改动 `src/draft_page/ribbon.rs` 的「目录标记」按钮或「区段标记」下拉的「目录」项，或 `src/app/quick_find/commands.rs` 的 `InsertTocMarker` 登记 / `availability` / `run` 分支之后。
- 需要证明这个锚点有**真实界面**回归保护（而不只是直接调 `commands::run` 的逻辑测试）时。
- 需要把一次红/绿证据落盘给用户复核时。

## 环境与隔离（先读）

- 在**隔离 worktree 的仓库根**运行（`git worktree list` / `git branch --show-current` 先确认：不在用户正在工作的主仓库目录里做临时改动）。不要改动或切换用户的工作目录，不要 push、不要 merge、不要 `cargo clean`。
- 若主仓库/本 worktree 已有构建缓存，可把 `CARGO_TARGET_DIR` 指向它来复用依赖产物（本机约 95GB，别清）；不设就按默认 `target/` 重编。首次在 worktree 编 test binary 会重编 vendor 与注册表依赖（本次约 19 分钟），之后每次改源码重编 + 链接约 4–9 分钟。共享 target 被别的构建占用时会出现 `Blocking waiting for file lock on build directory`，等即可。
- `--test-threads=1` 必带：本仓库测试有全局主题/密钥句柄串行要求（见根 `AGENTS.md` 常用命令），红绿回放还会临时改源码。
- 不跑全量测试（`gongwen` 全量有约 5 个已知环境敏感失败，见根 `AGENTS.md`）。
- 不新增依赖、不打开 eframe 的 AccessKit、不改生产无障碍；测试辅助沿用 `src/test_support.rs` 的 `harness_ui_state`（`with_accessibility_check(false)` + `allow_missing_glyphs`）与 `run_ui`。

## 固定验收入口（在仓库根原样跑）

```powershell
# 可选：复用已有缓存
# $env:CARGO_TARGET_DIR='<已有构建缓存目录，例如主仓库的 target>'
cargo test --locked --bin gongwen-assistant toc_marker -- --test-threads=1
```

过滤器按完整测试名匹配，命中 **7** 条（6 条执行 + 1 条 ignored）。默认版实测（2027-01-02）：**6 passed; 0 failed; 1 ignored; 3279 filtered out**，`EXIT=0`。预期必须出现的 7 条：

| 测试全名 | 来源 | 覆盖 |
| --- | --- | --- |
| `app::toc_marker_ui_tests::toc_marker_insert_ribbon_button_inserts_once_through_real_ui` | 新增 | 「插入」功能区真实点击「目录标记」→ 插入一次；再点不重复、状态栏说明已在稿中 |
| `app::toc_marker_ui_tests::toc_marker_research_ribbon_menu_inserts_once_through_real_ui` | 新增 | 「研报」功能区真实点击「区段标记 → 目录」→ 插入一次；再点不重复 |
| `app::quick_find::ui::tests::toc_marker_command_palette_search_and_enter_inserts_once` | 新增 | 命令面板用文字事件真实输入「目录标记」→ 选中该命令 → 回车执行；再搜再回车不重复 |
| `app::quick_find::ui::tests::toc_marker_command_palette_refuses_non_research_report` | 新增 | 公文里该命令可搜到但禁用并写明只用于研究报告；回车只给提示、面板不关、正文不变 |
| `app::quick_find::commands::tests::toc_marker_command_requires_research_report_and_inserts_once` | 既有 | 逻辑级：直接调 `availability` / `run`。**抓不住缺入口**，保留作互补 |
| `mdx::parser::tests::detects_toc_marker_in_place` | 既有 | 解析器把 `<!-- [目录] -->` 识别为原位目录标记；名字恰含 `toc_marker` 被同一过滤器带入 |
| `app::toc_marker_ui_tests::research_toc_reference_png_sample` | 新增 | `#[ignore]` 参考图捕获，默认只显示 `ignored`，不执行 |

AI 版（可选，时间允许；同过滤器）：

```powershell
cargo test --locked --no-default-features --features ai,linux-gtk-dialogs --bin gongwen-assistant toc_marker -- --test-threads=1
```

期望同样是 6 passed / 0 failed / 1 ignored。**本次 AI 版未跑完**：2027-01-02 发起后因构建耗时过长，在收尾时主动中止（非编译失败；`target/verify/gongwen/green-ai.log` 只有 `Compiling …` 行与 `EXIT=1`，没有测试结果或编译错误文本）；属于未完成，不能当作失败证据或通过证据。默认版是必跑项且已全绿。若时间允许，按上面命令重跑并把结果追加到该日志。

既有可见性守卫（不在固定过滤内；改功能区时顺手一起跑）：`marker_menu_tests` → 1 passed（`src/app.rs::marker_menu_tests::insert_and_research_menus_keep_appendix_and_attachment_markers` 只断言「插入」区与「区段标记」菜单可见，不点击、不执行）。

## 覆盖边界（别把旧用例当新覆盖）

- 新增的 4 条才覆盖「从真实控件点击 / 命令面板搜索并回车」；它们走 `ribbon()` 与 `quick_find_window()` 真实帧，**不直接调 `commands::run`**。
- 既有 `toc_marker_command_requires_research_report_and_inserts_once` 只直接调 `availability`/`run`；入口没登记时它仍然通过（红 B 日志已证明）。
- 既有 `marker_menu_tests` 只看菜单可见性；不点击、不执行、不在 `toc_marker` 过滤内。
- 仍是在 egui_kittest / `Context::run_ui` 的进程内帧里跑，不是 `cargo run` 真机窗口；无障碍断言关闭。

## 红绿回放（真实历史缺陷会变红）

目的：证明固定命令能抓住 `efd867fb`（补齐目录标记功能区/命令面板入口）与 `99a646a1`（恢复附录/附件标记入口）那一类「入口没登记」回归，且**失败必须是断言失败**。

> **恢复安全**：不要用 `git checkout -- <file>` / `git restore <file>` 来恢复临时改动——那会连用户在同一文件里的其它未提交改动一起丢掉。**先备份、改后从备份拷回**（或对临时改动做反向 apply），并在开始前用 `git diff -- <file>` 记录/确认文件原始状态。备份放在 gitignored 的 `target/verify/gongwen/backup/`。

1. **备份并跑基线**：`Copy-Item src/draft_page/ribbon.rs,src/app/quick_find/commands.rs target/verify/gongwen/backup/`（先建目录）；跑固定命令，确认当前是 6 passed / 0 failed / 1 ignored。
2. **红 A：功能区缺入口。** 在 `src/draft_page/ribbon.rs` 临时删除两处登记（都不影响编译）：
   - `ribbon_insert` 里 `if research && ui.add(theme::icon_text_button(theme::Icon::TableOfContents, "目录标记")) ... { self.insert_section_marker(...); }` 整块；
   - `ribbon_research` 的 `markers` 数组第一项 `(theme::Icon::TableOfContents, "<!-- [目录] -->", "目录", ...)`。
   重跑固定命令，应得到 **4 passed; 2 failed; 1 ignored**：失败的是两条功能区 UI 用例，断言信息分别是「研究报告的「插入」功能区应提供「目录标记」按钮」与「「区段标记」下拉应提供「目录」项」；两条命令面板用例、既有逻辑级用例仍通过。不得出现编译错误。把 `git diff -- src/draft_page/ribbon.rs` 存进证据目录，结果写进 `target/verify/gongwen/red-ribbon-missing.log`。
3. **红 B：命令面板缺登记。** 从备份恢复 `ribbon.rs`（`Copy-Item target/verify/gongwen/backup/ribbon.rs src/draft_page/ribbon.rs -Force`，并确认 `git diff --quiet -- src/draft_page/ribbon.rs`）；在 `src/app/quick_find/commands.rs` 的 `COMMANDS` 里临时删掉 `spec!(InsertTocMarker, "插入目录标记（<!-- [目录] -->）", ...)` 整项。**保留** `CommandId::InsertTocMarker` 枚举、`availability` 与 `run` 分支（缺登记而不是缺编译符号）。重跑固定命令，应得到 **4 passed; 2 failed; 1 ignored**：失败的是两条 `toc_marker_command_palette_*`（实测「实际结果：[]」与「命令面板应登记目录标记命令…」）；两条功能区用例、既有逻辑级用例仍通过。不得出现编译错误。
4. **恢复并变绿。** 从备份拷回两个文件，确认 `git diff --quiet -- src/draft_page/ribbon.rs src/app/quick_find/commands.rs`，重跑固定命令应回到 **6 passed; 0 failed; 1 ignored**。`git status --short` 只能留下预期文件（本闭环：`src/app.rs`、`src/app/toc_marker_ui_tests.rs`、`src/app/quick_find/ui_tests.rs`、`.dsh/skills/verify-gongwen/**`）；备份与日志都在 `target/`（gitignored），不提交。

### 本次实测证据（相对仓库根 `target/verify/gongwen/`，已 gitignore，不入库）

| 日志 | 内容 | 实测结果 |
| --- | --- | --- |
| `red-ribbon-missing.log` | 红 A：临时删 `ribbon.rs` 两处登记（`src/draft_page/ribbon.rs \| 19 deletions`） | 4 passed; 2 failed; 1 ignored；失败=两条功能区用例；既有逻辑级用例仍通过；`EXIT=101` |
| `red-palette-missing.log` | 红 B：临时删 `commands.rs` 的 `InsertTocMarker` 登记（`src/app/quick_find/commands.rs \| 9 deletions`） | 4 passed; 2 failed; 1 ignored；失败=两条命令面板用例；既有逻辑级用例仍通过；`EXIT=101` |
| `green-default.log` | 恢复后固定命令（默认版） | 6 passed; 0 failed; 1 ignored; 3279 filtered out；`EXIT=0` |
| `green-ai.log` | AI 版固定命令（`--no-default-features --features ai,linux-gtk-dialogs`） | **未跑完**：构建耗时过长，收尾时主动中止（非编译失败）；仅 `Compiling …` 行 + `EXIT=1`，无测试结果、无错误文本（见上节） |
| `ignored-reference-png.log` | 参考图重生成 | 1 passed; 0 failed; 0 ignored（3285 filtered out）；`EXIT=0` |
| `existing-marker-menu-tests.log` | 既有 `marker_menu_tests` 可见性守卫 | 1 passed；`EXIT=0` |

## 参考图（入库，人工基准）

- 文件：[references/research-toc.png](references/research-toc.png)，**1280×620**，Smartisan 主题，2027-01-02 由当前代码渲染。
- 画面：标题栏（「稿件管理」+ 研究报告标签）→ 功能区卡（「研报」高亮）→ 已展开的「区段标记」下拉，第一组「前置部分」下的第一项即「目录」。用来给复核者一眼确认入口在真实界面里长什么样。
- 重生成（只跑这一条 ignored 用例，会覆盖同名 PNG；在仓库根执行）：

  ```powershell
  cargo test --locked --bin gongwen-assistant research_toc_reference_png_sample -- --ignored --test-threads=1
  ```

- 捕获方式：`src/app/toc_marker_ui_tests.rs::research_toc_reference_png_sample` 用 `egui_kittest` 真实点开「区段标记」下拉，再取当前帧的 `FullOutput` 交给**现有** `crate::ui_snapshot::Canvas::render` 落盘；测试内 `CanvasTextures` 只是一个约 10 行的 `TestRenderer` 适配器，把 kittest 每帧的纹理增量转交 `Canvas::absorb`（`Canvas::render` 只收 `FullOutput`）。不是手工拼图，也没有新的截图框架。

## 已知限制

- **不做自动像素 diff**，也没有视觉模型裁决；参考图只作人工目视基准，不参与断言。改像素不会让固定命令变红。
- **无障碍断言关闭**：沿用 `test_support.rs` 的 `with_accessibility_check(false)`（并 `allow_missing_glyphs`）。egui_kittest 仍用测试端的 AccessKit 树按标签找控件，但生产 eframe 不启用 accesskit；该测试不验证屏幕阅读器可用性，也不改变产品无障碍口径。
- **进程内帧，不是真机**：不覆盖真实窗口、输入法候选窗、系统剪贴板、GPU/字体差异；测试机缺中文字体也不影响断言（标签来自控件文本）。
- **不替代根 `AGENTS.md` 的视觉验收**：凡涉及界面/文稿样式的改动，仍必须 `cargo run` 真机截图 + 视觉模型 `PASS` + 证据留 `tmp/visual-verify/<任务>/`。本次锚点只加测试与参考图，没有改界面样式，所以没有走该流程；不要拿这张参考图当样式验收结论。
- 过滤词 `toc_marker` 会顺带匹配 `mdx::parser::tests::detects_toc_marker_in_place`（既有解析器测试），也会把同模块的 ignored 参考图用例列出来（显示 ignored）；后者默认不执行。
- 只覆盖目录标记这一个锚点；其它标记、其它命令与其入口不在本闭环内。
- 共享 `CARGO_TARGET_DIR` 会与其他 worktree/用户的构建互相等锁；本次红 B 就出现过 `Blocking waiting for file lock on build directory`，属于等待不是失败。绝不 `cargo clean`。
- AI 版本次未验证；新增测试不含 `cfg(feature)` 分支、默认版已编译通过，但不能据此声称 AI 版已跑过。

## 清理与提交

- 证据日志、备份、临时 diff 都在 `target/verify/gongwen/`（已 gitignore，位于本 worktree 的 `target/` 下）；可整体删除，不影响源码与共享依赖产物。**不要**删共享的构建缓存目录（例如主仓库的 `target/`）。
- 参考图在仓库内（`.dsh/skills/verify-gongwen/references/research-toc.png`），重生成会覆盖并可能产生 diff；提交前确认图像仍符合当前界面。
- 提交应只包含：`src/app.rs`（仅挂载测试模块）、`src/app/toc_marker_ui_tests.rs`（新增）、`src/app/quick_find/ui_tests.rs`（新增两条面板用例）、`.dsh/skills/verify-gongwen/SKILL.md`、`.dsh/skills/verify-gongwen/features/README.md`、`.dsh/skills/verify-gongwen/features/research-toc.md`、`.dsh/skills/verify-gongwen/references/research-toc.png`。`Cargo.toml` / `Cargo.lock` 不动。
- 提交后 `git status --short` 应为空；不 push、不 merge。
