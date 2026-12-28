# 公文领域规则与 Markdown 判据单一事实源（阶段 4 设计与落地记录）

日期：2026-12-24。承接 `docs/architecture-unification-plan-2026-12-24.md` 阶段 4 与用户决策 4。
本文件同时作为各并行分片的实施契约与完工记录。

## 一、目标与边界（已拍板）

1. **判据单一事实源在 Rust**：应用内导出、审校、自检、AI 工具全部走纯 Rust；最终程序仍是纯 Rust，
   **不引入 Python 运行时、不在运行逻辑或默认测试中调用 Python 子进程**。
   （唯一例外：显式 `--ignored` 的可选差分测试，手动/CI 有 Python 时才跑，仿照
   `model_outputs_survive` 与 `typst_samples` 先例。）
2. **外部 `check_gongwen_md.py` 保持零依赖单文件便携**：纯数据判据（文种键/别名、标记集合、
   手写编号模式、相对日期词表、议程标签等）由 Rust 表序列化成 Python 字面量，内联写进脚本内
   `# BEGIN GENERATED RULES` … `# END GENERATED RULES` 区间，**不新增磁盘文件、不改
   `skill_pack::FILES` 文件清单**。
   - 写回动作走显式 ignored 测试（带环境变量确认写回，仿 `typst_samples`）。
   - 默认 `cargo test` 跑**纯 Rust 漂移测试**：读磁盘脚本比对标记区间内容 == Rust 序列化结果，
     CI 无需 Python 即可锁住漂移。
3. **`rule_id` 稳定归类**：
   - Python `Report` 内部携带 `rule_id`，新增 `--json` 输出 `[{"rule_id","level","line","message"}]`；
     **默认 stdout 格式 `LEVEL\t第N行\tmessage` 与消息正文保持不变**，`--selftest` 继续通过。
   - `scripts/gongwen-skill-eval.py` 的 `run_check` 改调 `--json`，失败模式优先按 `rule_id`
     映射（手写编号中「数字+空格」单列使用独立 `rule_id`），保留中文子串函数仅作历史缓存
     JSON（无 `rule_id`）的回退路径。
   - Rust 自检判据带稳定 `rule_id` 与目录表，并有「发出的 ID 全部登记」测试（仿
     `src/proofread_rules/catalog.rs`）。

## 二、分片 A：中文数字与行级 Markdown 纯函数层

### `src/cn_num.rs`（新建，`main.rs` 挂 `mod cn_num;`）

- `to_cn(n: u64) -> String`：`0 -> "零"`，支持十/百/千/万/亿（节算法，0 在中间补零正确）。
- `to_cn_ordinal(n: u64) -> Option<String>`：公文序号专用，`0 -> None`，`1->"一"`、`10->"十"`
  （去「一十」的「一」）、`11->"十一"`、`20->"二十"`、`100->"一百"`。
- `from_cn(text: &str) -> Option<u64>`：识别半/全角纯阿拉伯数字；中文数字支持
  `零〇两`、大写 `壹~玖`、小写 `一~九`、单位 `十拾百佰千仟万萬亿億`。
  **修复** `doc_import/structure/numbering.rs` 注释支持千、代码漏千分支的 bug。
- 替换点（保留原函数名与签名为薄委托）：
  - `src/export/text.rs::number_to_chinese`（`0` 原返回空串保持 `unwrap_or_default()`；`>=100`
    改为规范汉字并在测试中明确）；
  - `src/doc_import/structure/numbering.rs::chinese_number`（改走 `from_cn`，补 `百/千`）；
  - `src/proofread_rules.rs::chinese_to_number`（改走 `from_cn`，修复 `>=40` 与 `零` 漏检；
    跑全量 `proofread` 测试确认 `RULE-SEQ` 预期，必要时同步补测试断言而非放宽判据）；
  - `src/agent/tools/calc.rs` 的中文转换与解析在等价的前提下委托或交叉对拍测试（保留其
    符号/小数/万亿对外接口）。
- **不合并**：`src/ime/encoder.rs`（输入法编码专用 `两` 与回退规则）。
- 注：`src/mdx/common/numbering.rs` 当时因 mdx 是独立 path crate、反向依赖根 crate 会成环
  而只做本地小改；2026-12-24 mdx 已内化为 `src/mdx/` 内置模块，后续可再评估是否并入
  `src/cn_num.rs`。

### `src/markdown_syntax.rs`（新建，`main.rs` 挂 `mod markdown_syntax;`）

纯文本行分类与共享判据，不依赖 egui。`src/export/parse.rs` 与 `src/export/headings.rs`
对已有公开路径保留 `pub(crate) use` / 薄委托，既有调用方一行不用改。

收编内容：
- 标题：`parse_heading`（1..=6 级解析与现有导出行为一致；validator 对六级标题的规则另在
  `markdown_check`/validator 判据处理）、`clean_heading_number`、**`has_manual_number`（纯检测，不剥除）**。
  - 手写编号模式表统一 10 条，带 `DECIMAL_TAILS` 保护：`3.2个百分点`、`2027 年度` 不被剥除或误判；
    `clean_heading_number` 循环剥除到不动点，修掉 `一、（一）标题` 剥一次剩 `（一）标题` 的残余。
  - `src/mdx/common/heading.rs` 补同款 `DECIMAL_TAILS` 保护 + 测试矩阵（mdx 本地修改，
    不引根 crate）。
- 表格：`is_table_row`、`is_table_separator`（统一「忽略冒号与空格后每段 `-` >= 3」口径；
  导入清洗前的宽松识别如需 1 个 `-` 用显式命名的 `is_loose_table_separator` 区分，禁止同名不同义）、
  单元格切分（含 `\|` 转义可选参数）。`draft_page/markdown.rs`、`highlight.rs`、`rich_paste/syntax.rs`
  表格高亮/判定的重复实现改为调用它。
- 列表：`parse_list_item` 项目符号后分隔空白统一支持半角空格、tab、全角空格（修 `- \t` /
  `-　` 绕过纪要列表禁令与正文排版不一致）；`parse_ordered_item` 同步统一空白口径，
  跑解析回归测试确认快照无意外变化。
- 围栏：`FenceTracker`（支持 ` ``` ` 与 `~~~` 配对关闭、关闭行只允许标记与空白），供
  `format_clean.rs` 与 `doc_import/clean.rs` 合并两份逐字相同的 `fence_marker`、validator 跳过围栏检查。
  - **不改** `export/parse.rs` `parse_markdown` 的 `code_fences=false` 纸面行为（避免未拍板改变导出排版），
    公文正文出现普通代码围栏的问题交给带 `rule_id` 的检查判据报告。
  - `is_mermaid_open` 支持 ```` ```mermaid ```` 与 ```` ``` mermaid ````（与 Python 正则一致），
    `mermaid::is_open` 委托它。
- 标记：`OFFICIAL_MARKERS` / `RESEARCH_MARKERS` 常量表、`parse_section_marker`、
  `is_official_marker`、`parse_research_marker`；`last_char_orphan.rs` 的重复 marker 判断委托它。
  - `parse_research_marker` 与 `src/mdx/common/markers.rs` 英文标记集合差异先核对
    mdx 测试预期再定，不盲并导致研究报告标记失效。

## 三、分片 B：`DocTypeSpec`、字段矩阵与文号/密级行统一

### `src/models/doc_type_spec.rs`（新建）

- `TemplateKind` 枚举本体与变体名不动（serde、`kind_to_str`、`catalog.rs` `{:?}` 配置 key 依赖）。
- `TemplateKind::spec(self) -> &'static DocTypeSpec`：
  - `slug`（与 Python `KINDS` 键一致：`official-letter` 等）、`short_label`（`WhitePaper` 短名统一「白头件」）。
  - 能力位单表：`uses_letter_layout`、`is_approval`、`is_research`、`uses_official_docx`、
    `has_document_number`、`has_minutes_number`、`has_copy_numbering`、`supports_landscape`、
    `supports_leader_reading`、`supports_attachments`、`supports_lists`、`uses_letter_version`、
    `max_responsible_entries`。`template.rs` 原方法保留签名、改为读 `self.spec()`（外部零改动）。
  - `list_policy: ListPolicy`（`Allowed` / `ForbiddenInBody` / `AgendaItems`），表达
    「纪要/白头/呈批正文禁列表但附件区放行」「议程仅第三项后 `1. `」。
  - **表单可见矩阵** `form_fields`（发文、主送、抄送、呈报领导、落款、承办联系、地点）：取代
    `app.rs` 的 `kind_uses_*` 独立表（`app.rs` 私有函数改为调 `spec` 保留函数名）。
  - **AI 建议矩阵**仍在 `element_fields::FieldId`（刻意比表单窄，如 PhoneRecord 单一承办不进
    AI 建议、`CopiesTo` AI 只建议公函）：注释明确「AI 建议范围是表单适用范围的子集」，并加测试
    断言 `FieldId::kinds()` 每项都是 `spec().form_fields` 的子集。
- 修已核实的不一致：
  - `app.rs` 切文种 `department_code`：`merge_reusable_profile` 在目标 `has_minutes_number()` 时也按
    新发文单位用 `UnitDisplay::minutes_department_code_of` 重算纪要代字；序号仍按既有设计不跨文种搬运。
  - `kind_switch_uncarried_fields`：目标既无 `has_document_number()` 又无 `has_minutes_number()`
    才报代字丢失；若目标是纪要则标签用 `"纪要代字"`（核对相关测试断言后同步）。
  - `form.rs` 研报密级重复检查去重（若有）。
- 检查 `FieldId` 上的 `#[cfg(any(test, feature = "ai-workbench"))]`：统一表放不带 cfg 的 `DocTypeSpec`，
  `FieldId` 原 cfg 不动以免非 AI 版 dead_code。

### 文号与密级行显示唯一入口（扩展 `src/export/element_display.rs`）

- 文号：
  - `minutes_number_text` 唯一放 `export/minutes.rs`（已存在），`src/export/typst/frame.rs` 纪要编号
    改调它——**修掉 PDF 纪要编号丢代字 `code` 的 bug**（同时核对签字/盖章/预览版序号占位语义不变）。
  - 普通文号 `document_number_text(input)`（公函/红头呈批件）：统一「`code` 为空时仍保留 `〔year〕序号`」
    与「盖章版序号前空格、签字版/预览占位」规则；替换 `typst/receipt.rs`（修 code 空丢 `〔year〕`）、
    预览、Word、Typst 框、prompt 等处重复拼接（逐一比对各端原本签字/盖章差异，避免把盖章占位印到签字版）。
- 密级行：`security_line_text(input) -> Option<String>` 唯一入口（`security_display` 内部委托）：
  - `内部` 不拼 `★保密期限`（修 `内部★长期`）；
  - 「指人专办」文种白名单与分隔空格统一一套（先核对四处现状选与公文版式一致的规则，四处全委托：
    `typst/frame.rs`、`preview/header.rs`、`docx/paragraphs.rs`、`docx/content.rs`），出样张或跑
    导出快照测试确认变化符合预期。
- P0 校验判据对齐（`validator.rs`）：
  - **会议纪要豁免「缺少一级标题」**：官方模板与 Python 都以表单「纪要标志」作标题、正文无 `# `；
    `MeetingMinutes` 不报 `body_h1_count == 0` 的缺失（用户若误写多个一级标题仍保留多标题提示）。
    同步检查 `skill_pack` 模板基线告警相减逻辑与相关测试。
  - **议程标点判据**：检查行尾 `；` / `。` 前允许收尾 `】`（对齐 Python `rstrip("】")` 与官方模板
    `1. 【第一项议程；】` 写法，修 Rust 把官方模板报 must-fix 的误报）。
  - **白头件落款单位**：`check_form` 与 `FieldId::required` 均要求白头件 `signing_unit` 必填，
    `validator` WhitePaper 分支补缺失告警（文案沿用「白头件缺少落款单位」；检查并补齐 validator
    内 WhitePaper 测试草稿缺的 `signing_unit` 夹具值，不放宽规则）。

## 四、分片 C：`validator` 显式软硬级别 + `markdown_check` rule_id + Python 生成与 golden

### 1. `validator` 去掉中文子串猜软硬（守红线 3）

- 现状：`validator.rs` 仅 87 处 `warnings.push`，`is_advisory(message)` 只在 `mustfix_issues` 用
  `"疑似"/"建议"/"不宜"/"请确认"/"未单独填写"` 子串分类。
- 改为内部结构 `Issue { level: IssueLevel /* MustFix | Advisory */, message: String }` 与收集器
  `IssueList`（提供 `must(...)`、`advise(...)`）：
  - 机械迁移 87 处 `warnings.push`：先用脚本按现有 `is_advisory` 判据计算每条的字面级别并断言迁移后
    逐条等价（对动态 format! 消息按静态文本部分判定，禁止把动态内容里的「建议」误判为级别）；
    之后新代码只能显式选 `must`/`advise`，删除或私有化旧子串猜测函数。
  - `validate(...) -> Vec<String>` 与 `mustfix_issues(...) -> Vec<String>` **签名与排序去重行为完全不变**；
    新增 `pub(crate) fn validate_issues(...) -> Vec<ValidationIssue>`（带 `level`）供新结构化路径使用。
  - 保留 `mustfix_issues` 现有测试，并加测试证明含「建议」字样的硬性缺项不再被误判为软建议。

### 2. `src/markdown_check.rs`：带 `rule_id` 的行级语法检查器与规则目录

- 新模块 `src/markdown_check.rs`（纯 Rust，无 UI）：
  - `pub(crate) struct MarkdownIssue { pub rule_id: &'static str, pub level: CheckLevel /* Error | Warn */, pub line: Option<usize>, pub message: String }`。
  - `pub(crate) fn check_markdown(text: &str, kind_slug_or_kind: ...) -> Vec<MarkdownIssue>`：面向公文
    Markdown 行级语法判据（与外部 Python 共用语义），底层直接调 `markdown_syntax` / `cn_num` 共享函数。
  - `RULE_CATALOG` 目录表：登记所有 `rule_id`（稳定大写蛇形字符串如 `MD-H1-MISSING`、`MD-MANUAL-NUMBER`、
    `MD-MANUAL-NUMBER-DIGIT`（对应 eval 的 `number-space-title`）、`MD-TABLE-COLUMNS`、`MD-LIST-BANNED` 等），
    测试断言检查器输出的每个 `rule_id` 都在目录中且分类互斥。
- 不强行让 `validator` 所有表单/词库/星期检查在 Python 重实现；差分白名单显式区分：
  - 双方共有行级判据（编号、标题层级、表格结构、列表禁令、围栏/标记、附件标记、首行标题等）→ 要求
    `(rule_id, line, level)` 一致（同一规则先统一「以谁为准」，见下）；
  - Rust 独有（表单必填、星期合法性、词库/密级规则）与 Python 独有或刻意不同的项 → 在差分白名单
    逐项写明原因，不在白名单里的差异一律判失败。

### 3. 先统一「以谁为准」，再固化 golden（避免把矛盾拍成快照）

以下 4 个明确分歧在本阶段一次性定案并两端同步：
1. 纪要 `# ` 一级标题：以官方模板为准——可无 `# `，Python 已如此，`validator` 豁免（见分片 B）；
   `markdown_check` 对纪要 `body_h1_count == 0` 不报 `MD-H1-MISSING`。
2. 议程 `1. 【…；】`：以官方模板为准——允许尾部 `】`，`validator` 与 `markdown_check`、Python 一致。
3. 表格列数多于表头：导出当前静默截断是既成排版口径（`markdown-syntax.md` 已写明），但静默丢数据对
   用户不友好——`markdown_check` 报 WARN（不拦导出，与文档一致）；Python 目前是 ERROR。
   **决策**：统一为 ERROR 还是 WARN 以「不悄悄丢列」为原则——保留 Python ERROR（模型产出多列是格式错误，
   应在自检阶段拦住），`markdown-syntax.md` 的「多出来会被丢掉」说明同步改成「自检报 ERROR，导出兜底截断」。
4. 未闭合代码围栏 / 公文正文普通代码围栏：
   - 未闭合围栏：Python 目前静默豁免到 EOF 是漏洞，`markdown_check` 报 `MD-FENCE-UNCLOSED` ERROR，
     Python 同步补同 `rule_id` 判据与 selftest 用例。
   - 表格分隔行：统一 `markdown_syntax` >=3 `-` 口径，Python 已如此（核对 PY 正则）。
其余「Python 独有提示 vs Rust validator 已有不同职责项」列入差分白名单，不追求两个函数逐字合并：
`markdown_check` 负责公文 Markdown 自检并与 Python 对齐，UI 表单要素提示继续由 `validator` 负责。

### 4. Python 生成块 + 双层 golden

- Rust 侧 `python_rules_block() -> String`（放 `markdown_check` 或 `markdown_syntax` 内）序列化共享数据表
  为 Python 字面量（纯 Rust 字符串转义，不加依赖）。
- ignored 写回测试（如 `write_python_rules_block`，仅当环境变量 `GONGWEN_WRITE_MARKDOWN_RULES=1` 时
  写 `skills/gongwen-markdown/scripts/check_gongwen_md.py` 标记区间）；默认测试比对无 diff。
- Python `check_gongwen_md.py`：
  - 标记表、文种/别名表、手写编号正则表等纯数据改用生成块变量；
  - `Report`/`finding` 带 `rule_id`，`--json` 输出 JSON 数组；默认 stdout 与消息文案保持原样；
  - `--selftest` 既有 30 条全过，新增用例自动计入 `len(cases)`。
- `tests/fixtures/markdown-check/cases.json`：抽取 Python selftest 30 条 + 上述分歧最小复现样例 +
  边界样例（tab/全角列表、未闭合围栏、纪要 `#`、`【…；】`、`3.2个百分点`、`一、（一）`、多列表格），
  每条含 `kind`、`text`、`expect`（期望出现的 `(rule_id, line, level)` 或禁止出现的 rule_id）。
  默认 Rust 测试跑 `markdown_check` 断言 golden（零外部进程）。
- ignored 差分测试 `markdown_check_python_diff`（有 `python3` 时手动/CI 跑）：对同一批 cases 调
  Python `--json`，按 `(rule_id, line, level)` 多重集合比对，只容忍代码中显式列出的白名单。
- `scripts/gongwen-skill-eval.py`：`run_check` 调 `--json` 并带 `rule_id` 解析，`classify_check_message`
  优先走 `rule_id -> mode` 映射表，跑通脚本语法与内联判据检查。

## 五、技能包与文档同步（收尾必做）

- 若行分类/标题编号/表格截断说明变化，同步：
  - `skills/gongwen-markdown/references/`（或对应 `.md`：`markdown-syntax.md`、`document-types.md`、
    标题编号与列表规则文档）与 `SKILL.md`（如提及）；
  - `AGENTS.md`「清洗分区」「公文 Markdown」相关口径如需同步；
  - `src/skill_pack.rs` 若有模板基线/解析判据测试受影响则修正（`every_file_on_disk_is_embedded` 与
    archive 测试要求文件清单不变——本方案不新增 `skills/gongwen-markdown/` 下文件）。
- 必跑验证：
  - `cargo test --locked skill_pack` 与 `--features ai` 下 skill_pack 测试；
  - `python3 skills/gongwen-markdown/scripts/check_gongwen_md.py --selftest`；
  - `cargo test --locked markdown_check`（含漂移测试与 golden）；
  - 显式 ignored 差分测试一次（本机有 Python）；
  - 两特性 `cargo check --all-targets`、clippy（基线零新增）、两版串行全量测试；
  - 版式/文号/密级显示有改动时跑 `cargo test --locked typst_samples -- --ignored` 出样张核对关键字段。

## 六、落地记录（完工后回填）

### 1. 模块与单一事实源落点

- `src/cn_num.rs`（无条件编译，纯 Rust）：`to_cn`、`to_cn_ordinal`（0 返回 `None`）、`from_cn`
  （支持全/半角阿拉伯数字、大小写汉字数字、checked 运算，裸「万/亿」无数字返回 `None`）。
  `export/text.rs::number_to_chinese`、`proofread_rules` 的汉字数字转数值均委托到这里
  （`proofread_rules` 前置排除含阿拉伯数字串以保护 `（10）` 第四层语义；`RULE-SEQ` 覆盖 ≥40 序号）。
  `agent/tools/calc.rs` 加交叉对拍测试，对外行为不变。
- `src/markdown_syntax.rs`（无条件编译，纯 Rust）：`clean_heading_number`、`ManualNumber`
  （`Number` / `DigitSpace`）、`manual_number`（前 9 条含点号/小数保护判 `Number`，仅第 10 条
  `^\d{1,3}\s+` 判 `DigitSpace`）、`has_manual_number`、`FenceTracker`（``` 与 `~~~` 同字符配对、
  闭围栏长度 ≥ 开围栏、闭行只准标记+空白）、`is_table_row` / `is_table_separator` /
  `is_loose_table_*` / `table_cells` / `parse_table_*`、`parse_list_item` / `parse_ordered_item`、
  `parse_heading`（严格 ASCII 空白、1..=6 级）、`OFFICIAL_MARKERS` / `RESEARCH_MARKERS` 与标记解析。
  委托方：`export/text.rs`、`export/headings.rs`、`export/parse.rs`（`pub(crate) use` 保持旧路径）、
  `doc_import/structure/numbering.rs`、`doc_import/clean.rs`、`draft_page/format_clean.rs`、
  `draft_page/markdown.rs`、`mermaid.rs`、`highlight.rs`、`last_char_orphan.rs`、
  `src/mdx/common/heading.rs`（本地 `DECIMAL_TAILS` 保护 + `^\d{1,3}\s+` 收紧，mdx lib 196 过）。
- `src/models/doc_type_spec.rs`：`DocTypeSpec` 静态 `SPECS` 覆盖全部 **9 个 `TemplateKind`**，
  `slug` 与 Python `KINDS` 9 个 slug 一一对应，`TemplateKind::spec()` / `FromStr`（按 slug）/
  `label()` 及 13 个文种能力方法全部改读 `spec()`。含 `list_policy`（`Allowed` / `ForbiddenInBody` /
  `AgendaItems`）与 `form_fields: FormFieldVisibility`（`issuing` / `recipient` / `copies` /
  `leaders` / `signing` / `responsible` / `location`）、`max_responsible_entries`。
  - `app.rs` 七个 `kind_uses_*` 改读 `spec().form_fields.*`；切文种合并档案时目标为纪要文种按
    `UnitDisplay::minutes_department_code_of(issuing)` 重算纪要代字，目标有纪要编号时不再把代字
    报为丢失字段。
  - `element_fields.rs` 加 `field_kinds_are_subset_of_form_fields` 子集测试（8 个 `FieldId` 的
    `kinds()` 全部落在 `form_fields` 内，0 例外），AI 建议字段权限不越出表单可见矩阵。

### 2. 文号、纪要编号与密级行显示统一

- `export/element_display.rs` 新增/统一：`security_parts` 在密级为空或「内部」时清掉保密期限（修
  `内部★长期`）；`official_number_line`（`{code}〔{year}〕{serial}{gap}号`，code 空仍保留
  `〔year〕`）、`official_number_serial_display`、`official_number_tail`、`official_number_text`、
  `security_line_text`、`allows_special_handling`（白头件 `PlainDocument` 与电话记录 `PhoneRecord`
  不允许）与 `special_handling_suffix`（统一 em space `\u{2003}`）。
- `export/minutes.rs` 拆出 `minutes_number_parts` 供整段与三段拼装共用。Typst `frame.rs` 纪要编号
  改走 `minutes_number_parts` + 三段 `element_runs`，**修复 PDF 纪要漏印代字**（样张已目视确认
  「某民函〔2026〕3号」）；`security_runs` 与 Word/议程/预览统一走 `allows_special_handling` /
  `special_handling_suffix` / `security_line_text`。
- Word `signature.rs` / `paragraphs.rs` / `content.rs`、Typst `receipt.rs`（修 code 空丢 `〔year〕`）、
  预览 `header.rs` 全部改走统一函数；议程「内部」在 Word 也不再补 `【待核实：保密期限】`。
- Word 纪要花脸稿 `export/docx/minutes.rs` 把代字变化 `code_mark.changed()` 纳入标红判断（原先只改
  代字不标花脸），附回归测试 `meeting_minutes_docx_marks_department_code_only_change` 与
  `meeting_agenda_internal_security_never_prints_star_or_pending_period`。

### 3. `validator` 显式软硬级别与三处 P0 判据对齐

- 新增 `IssueLevel { MustFix, Advisory }` 与 `ValidationIssue { level, message }`，内部 `IssueList`
  共 **89 处**（`must` 78 处、`advise` 11 处）；**删除 `is_advisory` 中文子串猜软硬函数**（守红线 3
  「界面与状态机不解析中文原因串判断类别」）。
- `validate_issues` 非空路径按 `message` 稳定排序（同 `message` MustFix 在前）后按 `message` 去重；
  空正文分支保留原顺序不排序去重。`validate() -> Vec<String>` 与 `mustfix_issues() -> Vec<String>`
  对外签名不变；`mustfix_issues` 直接取 `IssueLevel::MustFix` 项 + `research_anchor_notes` 消息
  （修掉锚点 id 含「建议」被误过滤的 bug）。迁移用 2052 组 golden 语料与迁移前输出 100% 逐字节相等
  （对拍临时测试验证后删除）。
- 拍板对齐的 4 项：
  1. 纪要豁免缺一级标题（多个 `#` 仍报）；
  2. 议程条目末尾标点判据允许末尾 `】`（`trim_end_matches('】').ends_with(expected)`），固定字段
     `startswith` 不放宽；
  3. 白头件补 `must("白头件缺少落款单位")`（同步修 2 处测试夹具补落款，未放宽断言）；
  4. 禁列表分支统一判 `kind.spec().list_policy == ListPolicy::ForbiddenInBody`（文案不变）。
- 表单侧：`DraftPage::revalidate`（`src/draft_page/form.rs:854` 起）在既有审校之后追加
  `markdown_check::export_risk_warnings`（按 `note.message` 去重，复用 `ReviewNote` warnings
  列表，不改界面布局骨架）；研报表单密级行补 `field_error(..., "research_security")`
  （`src/draft_page/form/research.rs:70`），`check_form` 的 key 保持兼容。

### 4. `markdown_check`、48 个 `rule_id` 与 Python 生成块

- `src/markdown_check.rs`：`MarkdownIssue { rule_id: &'static str, level: CheckLevel, line: Option<usize>, message: String }`
  （`line: None` ↔ Python `line = 0`，返回前按 `line` 稳定排序）；`RULE_CATALOG` 共 **48 项**
  （`rule_id`、`level`、`export_risk`）。`export_risk` 仅 2 项为 true：`MD-TABLE-COLUMNS`
  （仅数据行超宽，表头超宽仍只由 Python/检查器报错）与新增 `MD-FENCE-UNCLOSED`（报在开围栏行）。
  文种 slug 直接取 `kind.spec().slug`，无第二份映射。
- `skills/gongwen-markdown/scripts/check_gongwen_md.py`：`# BEGIN GENERATED RULES` …
  `# END GENERATED RULES` 内联块由 Rust `python_rules_block()` 生成（`MANUAL_NUMBER_PATTERNS`、
  `DECIMAL_TAILS`、`OFFICIAL_MARKERS`、`RESEARCH_MARKERS`、`RULE_IDS` 共 48 项），未新增技能包文件。
  `Finding` 带 `rule_id` 并断言在 `RULE_IDS` 内；新增 `--json` 输出；默认文本格式、stderr 汇总与
  退出码完全不变。Python 围栏改为与 Rust `FenceTracker` 一致的类实现，新增 `MD-FENCE-UNCLOSED`
  ERROR，自检从 39 扩到 **48/48**（含全部 48 个 `rule_id` 覆盖）。
- 差分与 golden：`tests/fixtures/markdown-check/cases.json` 共 **94 个用例**（`exact: true`，
  覆盖全部 48 个 `rule_id`），默认测试离线跑 Rust `check_markdown` 断言 golden 与生成块无漂移；
  ignored 测试 `markdown_check_python_diff` 调 `python3` 比对 `(rule_id, level, line)` 多重集合且
  额外断言 `message` 全等，`DIFF_WHITELIST = &[]`（空）。开发期另跑 400 组随机语料四元组全等。
- `scripts/gongwen-skill-eval.py`：`RULE_ID_TO_MODE` **48 项**与 `RULE_IDS` 集合精确相等；
  `classify_check_message` 优先 `rule_id` 映射，中文子串匹配仅保留在 `_classify_check_message_legacy`
  供历史缓存回退；`run_check` 走 `--json`。纯 Rust 底线不变：默认检查路径不启动任何子进程，
  `python3` 只出现在 ignored 差分测试与双门控（`--ignored` + `GONGWEN_WRITE_MARKDOWN_RULES=1`）
  生成块写回测试中。
- 技能包文档同步：`references/markdown-syntax.md` 与 `references/research-report.md` 补
  `MD-TABLE-COLUMNS`（数据行超宽 ERROR，导出会截断）与 `MD-FENCE-UNCLOSED` 说明，未增删文件。

### 5. 汇合验证数字（macOS，主线程汇合后统一复跑）

- `cargo fmt --all -- --check`：零 diff。
- `cargo clippy --locked --all-targets`（默认与 `--features ai`）：均精确基线 bin 25 条 / test 13 条
  （13 duplicates），零新增；`cargo check --all-targets` 两特性同样 25 / 13。
- 串行全量 `cargo test --locked --all-targets -- --test-threads=1`：
  - 默认版：**2553 通过 / 1 失败 / 68 忽略**；
  - AI 版（`--features ai`）：**3644 通过 / 1 失败 / 100 忽略**；
  - 两版唯一失败均为既有本机基线 `draft_page::tests::ribbon_output_does_not_scroll_when_the_row_fits`
    （宽 760 溢出 6.59375 点），与本次改动无关、未改动该测试。
- `cargo test --locked --features ai skill_pack`：12 通过 / 0 失败 / 1 忽略。
- `python3 skills/gongwen-markdown/scripts/check_gongwen_md.py --selftest`：`自查 48/48 条通过。`；
  `py_compile` 通过；`RULE_IDS`（48）与评测 `RULE_ID_TO_MODE`（48）集合相等断言通过。
- `cargo test --locked --bin gongwen-assistant markdown_check_python_diff -- --ignored`：1 通过（差集 0）。
- `cargo test --locked typst_samples -- --ignored --skip us_defense`：15 通过 / 0 失败
  （`typst_samples_us_defense` 硬编码读取本机不存在的 `output/us-defense-vocabulary-test/…xlsx`，
  属已知外部数据缺失）。
- Node：pi-host 测试 165 例（164 过 / 1 跳过 / 0 失败），离线判据测试 22/22；`cargo build --release --locked` 通过。
- 待真机验收项：界面「审校」中新增的表格超宽/围栏未闭合两条提醒、研报表单密级行内红字提示、
  各端文号/密级/指人专办与纪要代字样张目视。

## 七、跨分片固定 API 契约（并行实现共同遵守）

以下函数签名固定写在 `src/markdown_syntax.rs`，由分片 A 实现并测试；其他分片（如 validator / markdown_check）
需要时按此契约调用（不要另写同名不同行为的私有函数）：

- `pub(crate) fn clean_heading_number(text: &str) -> String`（循环剥除至不动点 + `DECIMAL_TAILS` 保护）；
  `src/export/headings.rs` 或 `src/export/parse.rs` 保留同名 `pub(crate) use` / 薄委托，既有路径不断。
- `pub(crate) enum ManualNumber { Number, DigitSpace }`（`DigitSpace` 对应「数字+空格」标题，供
  `rule_id` 区分 `MD-MANUAL-NUMBER` 与 `MD-MANUAL-NUMBER-DIGIT`；若 `Number` 模式与 `DigitSpace` 有交集，
  以剥除后标题是否变成数字空串边界等原 Python 分支为准，注释写清判定顺序）。
- `pub(crate) fn manual_number(text: &str) -> Option<ManualNumber>`；
  `pub(crate) fn has_manual_number(text: &str) -> bool`。
- `pub(crate) struct FenceTracker`：
  - `pub(crate) fn new() -> Self`（派生 `Default` 亦可）；
  - `pub(crate) fn feed(&mut self, line: &str) -> bool`：**返回 `true` 表示「本行属于围栏块或就是围栏标记行，
    调用方应跳过（`if tracker.feed(line) { continue; }`）」**，关闭围栏的那一行也返回 `true` 并随后退出
    围栏状态；支持 ``` 与 ~~~ 同字符配对关闭（关闭行只允许标记与空白），开围栏长度 >= 关闭行长度等细节按
    CommonMark 简版规则并在 doc 注释写清。
- 表格：`is_table_row(line: &str) -> bool`、`is_table_separator(line: &str) -> bool`（>=3 `-` 口径）、
  `is_loose_table_separator(line: &str) -> bool`（仅导入清洗用）。
- 列表：`parse_list_item` 与 `parse_ordered_item` 保留原返回类型与路径兼容（bullet 后空白支持半角空格、
  tab、全角空格）。

`src/main.rs` 的 `mod cn_num;`、`mod markdown_syntax;`、`mod markdown_check;` 由**主线程统一挂载**（无条件
编译，非 AI 版也要用），各子代理一律不改 `src/main.rs`，也不执行 `git add` / `git commit`。


### `rule_id` 清单（Wave 1 初定 47 个，A3 并入 `MD-FENCE-UNCLOSED` 后最终 48 个，已落地）

主线程已完成 `check_gongwen_md.py` 与 `scripts/gongwen-skill-eval.py` 的 `rule_id` / `--json` 改造（Wave 1 阶段自检 39/39 通过，随后 A3 扩至 48/48；普通坏稿默认 stdout/stderr/退出码与改造前零差异；30,000 条 `has_manual_number` 模糊测试零差异）。

- `Finding(level, line, rule_id, message)`，`as_dicts()` 输出 `{"rule_id", "level", "line", "message"}`；CLI 加 `--json` 时 stdout 只输出 JSON 数组（stderr 仍打印 `共 N 个错误、M 个提醒。`），默认文本输出格式不变。
- 手写编号判定与 `markdown_syntax::manual_number` 等价（`manual_number_kind(text) -> "number" | "digit_space" | None`）：索引 `7`（`DOTTED_MANUAL_NUMBER`，`^\d+(?:\.\d+)+[.．]?\s*`）单独匹配并排除小数/百分号/千分比与 `DECIMAL_TAILS` 单位开头（判为 `"number"`）；索引 `9`（`PLAIN_SPACE_NUMBER`，`^\d{1,3}\s+`）判为 `"digit_space"`；其余合并正则 `MANUAL_NUMBER`（排除索引 7、9）判为 `"number"`。自检手写编号行按 `manual_number_kind(content) == "digit_space"` 区分 `MD-MANUAL-NUMBER-DIGIT` 与 `MD-MANUAL-NUMBER`。
- 最终自检 `selftest()` 为 **48 条**（39 条 + 补齐全部 `rule_id` 覆盖与 `MD-FENCE-UNCLOSED` 用例），输出 `自查 48/48 条通过。`。

现行 `RULE_IDS`（47 个；Wave 1 时 48 个，2026-12-28 起白头件、红头呈批件与会议纪要正文允许 Markdown 列表，`MD-LIST-APPROVAL` 与 `MD-LIST-MINUTES` 退役）：

- `MD-AGENDA-EXTRA`
- `MD-AGENDA-HEADING`
- `MD-AGENDA-ITEM-PUNCT`
- `MD-AGENDA-LAST-PUNCT`
- `MD-AGENDA-LIST-TABLE`
- `MD-AGENDA-ORDER`
- `MD-AGENDA-ROW-MISSING`
- `MD-ANCHOR-DUP`
- `MD-ATTACHMENT-SUMMARY`
- `MD-ATTACHMENT-TITLE`
- `MD-ATTACHMENT-TITLE-NUMBER`
- `MD-BLOCKQUOTE`
- `MD-CODE-FENCE`
- `MD-CODE-FENCE-START`
- `MD-DATE-LINE`
- `MD-ELEMENT-LINE`
- `MD-EMPTY`
- `MD-FENCE-UNCLOSED`
- `MD-FOOTNOTE`
- `MD-FOOTNOTE-SYNTAX`
- `MD-FORMULA`
- `MD-H1-DUPLICATE`
- `MD-HALF-QUOTE`
- `MD-HEADING-LEVEL`
- `MD-HEADING-PERIOD`
- `MD-HEADING-SKIP`
- `MD-HR-LINE`
- `MD-HTML-TAG`
- `MD-IMAGE-LINE`
- `MD-LEADING-SPACE`
- `MD-LINK`
- `MD-MANUAL-NUMBER`
- `MD-MANUAL-NUMBER-DIGIT`
- `MD-MINUTES-LINE`
- `MD-MINUTES-TITLE`
- `MD-REF-MISSING`
- `MD-RELATIVE-DATE`
- `MD-REQUEST-CLOSING`
- `MD-TABLE-COLUMNS`
- `MD-TABLE-HEADER-WIDTH`
- `MD-TABLE-NO-SEPARATOR`
- `MD-TABLE-SEPARATOR`
- `MD-TIME-24H`
- `MD-TITLE-FIRST-LINE`
- `MD-UNKNOWN-MARKER`
- `MD-YAML-FRONTMATTER`
