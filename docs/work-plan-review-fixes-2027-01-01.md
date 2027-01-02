# 工作计划 / 路线图最新变更审查与逐项修复清单（2027-01-01）

## 审查范围与方法

- 审查对象：`HEAD = b96fb1aa`（`feat: 补齐工作计划责任人视图与路线图总览`），并追踪其依赖的
  `src/work_plan/{model,store,week,xlsx}`、`src/work_plan_ui/*`、`src/app/work_plan.rs`、稿件壳版本与
  `.gwx` 导入合并链。
- 并行独立审查智能体：
  - `layout-review`：桌面尺寸链、最大化留白、最小窗口/高 DPI 自适应、1/3/5 年战略视野、滚动与弹窗几何；
  - `theme-review`：6 套固定预设 + 23 套 Omarchy 派生色板（共 29 套）WCAG 对比度/色盲模拟、字体 `cmap` 字形、
    egui 0.38 命中测试顺序、图标与组件一致性；
  - `crud-review`：增删改查、筛选/清空/跨视图联动、Excel/gwx 导入导出闭环、事务/并发/版本链与纯逻辑复算。
- 主线程独立复核 + 修改前真实 egui 排版样张：`tmp/visual-verify/work-plan-review/baseline/`（57 张）。
  基线测试 `cargo test --locked work_plan -- --test-threads=1` 为 44 通过、0 失败，说明旧测试未覆盖下列交互与边界。
- 严重级别：P0 = 核心功能直接失效或确定性静默丢/错数据；P1 = 严重功能损坏、写错/删错行、口径失真、最小窗不可达；
  P2 = 交互/一致性/性能/边界缺陷；P3 = 规范与细节打磨。
- 状态标记：`[x]` 已修并通过对应自动化测试/编译门禁，`[V]` 已修并通过对应测试且被视觉模型多尺寸多主题渲染样张验收 PASS 覆盖；
  `[ ]`/`[~]` 本轮均未遗留。L14 的缩放 `MinInnerSize` 物理像素补偿以公式单测+双特性编译验证，分段 LTR 已由视觉样张覆盖；
  V05 截断 tooltip 因静态截图不捕获悬停态，采用帧级 kittest 验证全文 galley 稳定显示与左/右键点击穿透。

## 一、桌面布局、自适应与战略视野（layout-review + 主线程复核）

| 状态 | 编号 | 级别 | 问题与代码证据 | 修正方案 | 验证方式 |
|---|---|---|---|---|---|
| [V] | L01 | P0 | 甘特同任务同月多个节点画在同一坐标完全重叠，只剩最后节点可见可点（`overview.rs` 原 428–495） | 同一重叠簇固定行高内纵向堆叠（至多 3 槽，超出为 `+N` 聚合徽标）+ 锚定 `Popup` 完整节点列表；热区 ≥28px | 纯布局单测断言所有徽标矩形两两不交且每个节点可达；kittest 点列表第 2 项打开对应节点 id |
| [V] | L02 | P1 | 时间轴取全文档最早~最晚且至少 16 个月、月宽写死 46/48，与起止筛选脱钩；1/3/5 年无压缩扩张（`overview.rs:104–128, 311–315, 815`） | 新增 `HorizonPreset`（自动/1年/3年/5年）与 `TimelineGranularity`（自动/月/季/半年/年）+ 视图工具条控件；1 年月刻度铺满，3 年季刻度、5 年半年刻度默认自适应铺满，超宽或手动粒度允许受控横滚；节点在桶内按真实月份偏移；极端 1900–2200 跨度不一次铺 3601 月（默认窗口平移 + 视口外计数/跳转），矩阵与甘特共用时间桶 | 纯函数单测覆盖 1/3/5 年、过滤起止、1900~2200、月/季/半年/年切换、落点偏移与桶外节点提示；1280、1920、2560、760 宽截图 |
| [V] | L03 | P1 | 甘特/责任矩阵/周矩阵左列、表头（和矩阵合计行）都在 ScrollArea 内随滚动消失 | 单一原生 `ScrollArea` 获取 `offset`，上方固定 `Area` 重绘并截获左列、顶表头（和底合计行）交互；无多滚动区同步延迟 | kittest 滚动后任务名/责任人/刻度仍位于固定矩形，点击左列打开正确目标 |
| [V] | L04 | P1 | 甘特无筛选页码复位、分页悬空、空态只是顶贴小灰条、无图例；首末粗实线易被误解为工期（模型仅有到期月） | 预留底部固定分页栏；记录筛选签名变化重置页码；空态居中卡片带「清除筛选 / 新建」；状态图例 + 首末细虚线注明「首末节点月份跨度」；方块编号/序号与 tooltip 口径一致；未排期节点给可点「未排期 N」入口；视野外节点提示「视野外 N」并可一键显示全部 | 纯状态测试 + 1280×900、空筛选、未排期截图 |
| [V] | L05 | P1 | 责任矩阵行取全文档责任人，筛选后残留大量 0 人次行；同名不同单位合并；姓名无截断；格内每 entry 重复分配 String；主/协臆造未说明；空格不刷新详情；紧凑三滚区嵌套、详情掉首屏外；宽屏 540/420 高度封顶导致右框比左表高 210px | 行由过滤后 refs 生成，身份键用 `owner_identity_key`（同名不同括注分行显示角色，同名页签加短注）；预计算 `(owner_key, bucket)` 计数/主责/协作索引，姓名截断 + tooltip，跳过视口外绘制/interact；点击空格也更新右侧「该桶暂无节点」；图例写明「按责任填报顺序首位为主责」与未计入（未填人/未填时间）数量；宽屏 `avail_w >= 1120` 同高双栏到底、无 540 封顶；窄屏取消三滚区嵌套，用「矩阵 / 格内明细」子切换或单外层竖滚 | 单测核对 owners 集合、页脚人次和=heading 人次；760/840/1280/1920 截图无双竖条、左右底边差 ≤2px |
| [V] | L06 | P1 | 看板列宽封顶 320 在 2560 宽右侧空约 1200px；卡片压列底按钮与列内滚动条；矮窗只露 1 张预览卡；「未评」列恒全展开不可收；4 列在 840 紧凑把「已延期」切半 | 列宽弹性铺满不封顶（窄于最小可读宽才横滚，宽 ≥708 时 4 列直接全放下）；显式三段 rect（固定头、列表、固定底按钮 34px）不重叠；矮高用紧凑预览卡保证最小视口露 ≥3 张；`kanban_expanded: [bool; 5]` 含「未评」默认预览 4 可展开；卡片宽度取 `ui.available_width()`；进度轨道描边与状态填充 | kittest 断言卡片与底按钮不交、2560 铺满右余 ≤24px、未评列可展开收起；多尺寸截图 |
| [V] | L07 | P1 | 责任人列封顶 262 导致 3 人右侧空 434px；Frame 外扩 +2 与卡片手减像素引发 13px 假横滚；列按内容长高底脚不齐；个人页 ≥940 才双列且 1 项时列表强撑全高 | 按可用宽度减真实滚动条预留弹性铺满（移除 262 上限）；固定外框精确 rect，不手减宽度；所有列等高且底部固定 footer 槽位同 y；个人视图 ≥700 双列，列表 `auto_shrink([false, true])` 让分页贴内容 | kittest 几何断言列宽和精确铺满、无假横滚、底脚 y 差 ≤1px；1280/840 截图 |
| [V] | L08 | P1 | 责任人列头 RTL 内套 vertical 左漂、徽标盖截断文字尾、滞后与关注整串涂红且缺未评计数 | 卡片首行用 `Sides::shrink_left()` 左 truncate+tooltip、右固定徽标；列头左固定宽 + 右 `Align::Max`；滞后/关注/正常/未评分独立徽标且统计和=总数 | kittest 断言左 Label 右缘 ≤ chip 左缘−2、统计右缘对齐；长职务截图 |
| [V] | L09 | P1 | 周工具条从不堆叠，长标题压 5 个按钮；多处 `horizontal_wrapped` 内嵌 `right_to_left` 不回行造成左压右叠字 | 周/路线工具条按可用宽或 `<1080` 分行，标题 `Label::truncate` + hover；信息行测左右组宽不足即分上下行，或用 `Sides` 限制左右区域 | 40 字长标题在 760×600（月白/Smartisan）、1024×640 截图无 rect 相交 |
| [V] | L10 | P1 | 弹窗高度与错误提示失控：组别列表无滚动（10 组保存按钮掉屏外），错误在定高滚动体外撑高弹窗，`modal_body_height` 220 下限顶破矮屏，版本框固定 320 且无关闭按钮；宽外扩 34px 边距算错 | 统一「固定头 + 受限滚动体 + 固定底栏」；错误放进预留固定高度错误槽（不撑高）或滚动体底部；组别列表独立 ScrollArea 限高；版本列表按视口比例限高并补关闭按钮；`body_h` 下限 96 按视口结算；按外框宽预留左右各 ≥16px | kittest 参数化视口 `(760,600)`、`(1024,537.6)`、组别 0/8/20/60、3 行长错误，断言弹窗总高恒定且保存/取消在 `content_rect` 内 |
| [V] | L11 | P1 | 表单横向硬下限溢出：周任务三列下限 352、负责人框与移除按钮在 `horizontal_wrapped` 中被拆到两行、节点责任人行最小 270 溢出窄弹窗 | 三列按断点切两行或比例分配；`TextEdit + 移除钮` 包成不可拆 30px 组再参与 wrap；责任人行窄时单位/责任人两行，移除按钮固定精确宽度；所有 `f32::INFINITY` 输入框改 `ui.available_width()` | kittest 在宽 1024/600/434/380 下断言所有框与按钮在弹窗内且移除钮与对应框 y 相交 |
| [V] | L12 | P2 | 换行模式垂直居中导致同行文字高低不一、合并格悬在中点；Timeline 表高多扣 50px 在表下留死带（`weekly.rs:1724`） | wrap 统一顶端对齐（单行仍垂直居中）；Timeline 去掉 `-50.0`，扣真实表头/滚动条 | 单测/像素行高断言首行 y 差 ≤2px；紧凑截图无 50px 死带 |
| [V] | L13 | P1 | 周矩阵左五列 410 写死不冻结、周宽 176 致 7 周首屏只露约 4.5 周、铺全文档稀疏周、月份带按周一且无年份与 ISO 周错位、离屏格仍全量排版/interact | 冻结精简左列（编号 + 任务名称，来源/责任人短名放副行或 tooltip）；默认以当前周为中心连续 7 周窗口（可翻页/横滚看其它周），周宽在 104–176 间自适应；月份带按周四归月、跨年首带写年份；非连续周给间隔提示；空筛选出可清除空态；跳过视口外绘制与 interact，保留行高总长稳定 | kittest 断言 1280 宽 7 周标签全在可视 clip、横滚左列不动；跨年周测试；52 周性能测试只注册可视列 |
| [x] | L14 | P2 | 类别/组别 tab `AlwaysHidden` 横滚且普通竖轮不滚；RTL 下 `segmented` 顺序反转成「换行｜截断」；UI 缩放改变后不重发物理 `MinInnerSize` | tab strip 局部 `always_scroll_the_only_direction = true` + 可见细滚动条/左右按钮，选中变化 `scroll_to_me`；`theme::segmented` 固定 `left_to_right`；`apply_ui_scale` 后下一帧重发 `MinInnerSize(760,600)` | kittest 纯 delta.y 滚轮改变 tab offset.x；segmented LTR 测试；缩放 1.0↔1.5 真机最小尺寸检查 |

## 二、主题、配色、图标与可读性（theme-review）

| 状态 | 编号 | 级别 | 问题与证据 | 修正方案 | 验证方式 |
|---|---|---|---|---|---|
| [V] | V01 | P1 | 状态只靠圆点/3px 色条/浅底色区分；色盲模拟 Watch–Lag ΔE 3.04，Nord 灰点/红点对比 2.46–2.77 | 周状态格改「色点/图标 + 短标签（正常/关注/滞后/未评）」胶囊；路线节点任务格加短状态徽标；周矩阵格内补短状态字；路线网格补短状态文本 | 灰阶/色盲主题（Nord、MDEX、Omarchy white）截图 + 视觉模型逐项核验 |
| [V] | V02 | P1 | `None` 与 `Todo` 同色，MDEX `accent==success` 致 Doing=Done 同 Hex；延期文案不一；路线图状态胶囊按已过滤结果计数，点一个其它全消失；周状态胶囊计数不看其它筛选且隐藏未评 | `None` 用描边空心胶囊 + Ellipsis，`Todo` 实心点 + 淡底；Doing/Done 必须有不同文字/图标（Doing 时钟/箭头、Done Check）；统一 `NodeStatus::label()`（已延期）与 `short_label()`；状态计数基于「除 status 外其它筛选后集合」，胶囊常驻全部状态并显示选中态 | 纯函数计数测试 + MDEX/月白/Nord 点选切换 kittest |
| [V] | V03 | P1 | `selectable_label` 选中字色 `accent_active` 压 `accent_soft` 在 Nord 3.24、rose-pine 2.22 | 所有分段、下拉项、页签、单选显式传 `RichText`：选中 `theme::text()`，未选 `theme::text_soft()` | 29 套色板组合测试断言对比 ≥4.5（固定/Omarchy 抽样）+ Nord 截图 |
| [V] | V04 | P0 | 自绘勾选框被后注册整行 `node_resp` 抢命中：点方框不翻转、双击误开弹窗；白勾压 `success()` 在暗色仅 1.5–2.06；完成文字用 `text_muted` | **先注册行 `node_resp` 再绘制/注册子件**；勾选框换原生 `egui::Checkbox`（自带焦点/键盘/对比度，`widget_info` 标注）或 `on_accent` 勾色；完成文字改 `text_soft`；行热区排除 checkbox | kittest 真实点勾选框中心：done 翻转、保存一次、不开弹窗；双击行其它区域才开弹窗 |
| [x] | V05 | P1 | `grid::text_cell` 的 `Sense::hover()` 早于覆盖它的行 `Sense::click()` 注册，所有截断全文 tooltip 恒不弹 | 统一先注册行/格点击响应，再绘制 cell hover 响应；或在行 response 上按命中列显式显示该格全文；补截断文本 tooltip 测试 | kittest 移动鼠标到截断单元格断言 tooltip 包含完整文本 |
| [V] | V06 | P1 | `text_muted`/`ui.weak` 大量用于表头、未选 tab、图例、9.5/10.5px 小字，对比 2.77–4.3；Smartisan 未选 tab 与纸底同为 `surface` | 功能性说明/表头/次级文字统一 `theme::text_soft()`；字号最小 `font_sizes::SMALL`(12)；未选 tab 用 `text_soft` + `surface_sunk`/清晰描边；胶囊一律 `fg = theme::text()` + 语义软底，未评胶囊用 `surface` 底 + `border` 描边防在 sunk 卡内隐形 | 对比度测试（text 在各 soft 底 ≥4.5）+ 6 套预设与关键 Omarchy 截图 |
| [V] | V07 | P1 | Gantt 连接条 `border_strong` 对比 1.36–2.44 近乎隐形；进度轨道对比 1.12–1.35；矩阵色阶向 `accent_soft` 混色相邻 ΔE 0.3 几乎同色；无图例/格子 hover | 连接跨度改清晰虚线（≥3:1 色）并配图例；进度条轨道加描边或高对比槽色、填充按状态；矩阵强度改用朝 `accent()` 的多档填充色并保证文字对比（或数字为主 + 底部 1–4 档强度条 + 轻底色），非空格加 hover 与 tooltip | 单测/计算关键组合对比 ≥3:1；Nord/月白截图验 0/1/2/3/4+ 档肉眼可辨 |
| [V] | V08 | P2 | 手写 `●`、`＋`、`→`、`.frame(false)` 链接；普通右键菜单无图标而删除红图标权重倒挂；自绘点击件无 hover/焦点框/手型光标；卡片 `clicked() \|\| double_clicked()` 使双击第二击落到弹窗按钮 | 用 `theme::dot`（放进同一按钮热区）、`Icon::Plus`、`theme::icon_text_button` / 右箭头图标；普通菜单统一 `theme::menu_item`，危险项 `menu_danger_item`；自绘件补 hover、2px accent 焦点框与 `PointingHand`；卡片统一单击开弹窗并在打开后 250ms 内屏蔽弹窗底部/关闭按钮误触；Ctrl+Enter 保存、首输入框 `request_focus` | kittest 模拟 100ms 双击卡片弹窗保持打开；按钮 widget_info 与图标一致；菜单截图 |
| [V] | V09 | P3 | 错误/校验文字直接用 `warn()` 或 `danger()` 小字在部分主题 <4.5；表单弹窗点遮罩行为与文档不一致 | 错误提示统一高对比容器：淡底 + 左侧色条/图标 + `theme::text()` 正文；表单弹窗保持点遮罩不误关以保护草稿，文档同步写明 Esc/取消关闭 | 对比度测试 + 长错误截图 |

## 三、增删改查、筛选、导入导出、持久化与同步（crud-review + 主线程复核）

| 状态 | 编号 | 级别 | 问题与证据 | 修正方案 | 验证方式 |
|---|---|---|---|---|---|
| [x] | F01 | P0 | 周报导入固定 `row += 2`：连续两行「计划」把第二任务计划覆盖到第一任务并跳过第二任务，`warnings=0`（`weekly.rs:612–730`） | 改为按「状态管理」角色与新任务标识驱动的状态机：新任务头/新计划行先结算上一任务；执行行并入当前任务；重复角色不覆盖（另起或告警保留）；无配对说明行给警告不污染填报 | 连续计划、连续执行、单行无配对、底部说明行单测全过 |
| [x] | F02 | P0 | 路线导出只写验收文本不写 `done`，重导勾选全清零、状态退回未开始；`note` 丢；多行单条标准拆散 | 可见单元格始终是用户编辑权威；新增隐藏 `_gongwen_plan_meta` 工作表记录非可见元数据（逐行节点标识、`done`、原 `status`、`note`、行边界等），导入只在文字匹配时继承 `done`（改动过的标准默认未完成）；单条标准内换行保存时折空格 | `export_roadmap_xlsx` → `parse_import` 全未勾/部分/全勾/延期/改文本后重导测试，done 与状态精确保持 |
| [x] | F03 | P0 | 责任单位/责任人按列 join 后 `split_lines` 过滤全部空行，半空 pair 后续跨行错配（张三挂到工程办） | `split_lines` 保留内部空行位置，只去各自末尾空串，再按 `max(len)` 对齐，缺失侧补空串并仅在原本两列行数确不符时告警 | 首空单位、中空责任人、尾空责任人、仅一侧 4 组 round-trip `responsible` 逐项相等 |
| [x] | F04 | P1 | `export_single_week_xlsx` 六列表缺「状态管理」被本程序 `parse_import` 拒绝；「下周计划」无回填路径 | `looks_like_weekly`/`import_weekly` 支持六列单周格式；从标题明确日期/ISO 周恢复本周，下周计划写 `week+7` 的 `plan`；隐藏 meta 保留组别、来源、状态（外部无 meta 文件归入未分组并给说明警告）；导出标题带完整周日期 | 单周导出→`parse_import`→导入 Store 的闭环测试；外部手工六列表（含跨年 ISO 周标题）测试 |
| [x] | F05 | P1 | 周报年份取标题第一个 4 位数，`2025-2026学年…（2026年1月-3月）` 把 2026 的周漂到 2025（首周 2024-12-30） | 年份优先级：标题末尾明确期间括号年份/起止年月 > 月份带显式年份 > 标题中贴近期间的年份；月份回退跨年单调递增逻辑按所选起始年锚定 | 学年标题、跨年标题、普通标题精确周一日期测试 |
| [x] | F06 | P1 | `Store::delete` 先提交 wp_* 事务再删壳；第二步失败列表消失但重启/同步从壳 JSON 复活 | `ManuscriptStore` 提供同事务计划删除入口：在一个 `BEGIN IMMEDIATE` 里删 wp_*、detach、删 manuscripts、FTS/台账清理；提交后再 best-effort 回收孤儿图片 | `BEFORE DELETE ON manuscripts RAISE(FAIL)` 触发器注入失败后 wp_*、壳、版本完整保留 |
| [x] | F07 | P1 | `.gwx` 计划走单行 JSON 文本三方合并或 `markdown_override` 不校验，产非法 JSON 入版本表使壳与 wp_* 永久分叉；`document_type=None` 会把计划降级为公文 | 计划壳禁走行级文本合并（冲突转为保留双方的安全副本/明确整份选择，绝不静默丢一方）；Merge 与 `merge_pending` 对计划载荷写库前强制 `decode_*` 并规范化编码，非法整事务回滚；禁止把计划壳 `document_type` 隐式改回 `manuscript` | 非法 override 原子回滚测试、两端改动均保留测试、类型不降级测试 |
| [x] | F08 | P1 | Modal/DeleteTarget 只存 usize 下标，拖入 `.gwx` 触发 `reload_tabs` 替换 doc 后弹窗仍开，下标指向别的节点；越界 `editing` 在 Category 落 `_` 变新增、在 Node/Task 跳过写入仍报保存成功 | `PlanTab::reload` 在替换 doc 前后按稳定 UUID 重绑所有弹窗与 `return_to`/DeleteTarget 下标；目标已删则关弹窗并明确提示；所有保存用纯 `apply_*` 按目标 id 定位并返回 `Result`，找不到报错保留草稿，**绝不 fallback push 或假成功**；`Node` 额外核对目标位置原 node.id | 重排/插入/删除目标后 reload 的弹窗测试与纯 apply 越界测试（doc 不变、Err） |
| [x] | F09 | P1 | 编辑弹窗点「删除」直接替换为确认框，取消/Esc 把未保存表单草稿一并丢掉 | `ConfirmDelete { target, return_to: Option<Box<Modal>> }`；从编辑弹窗进入时保存当前完整草稿，取消/关闭确认框恢复 `return_to` 与草稿，确认删除成功才清空 | kittest/纯状态测试：改草稿→进删除→取消恢复全部字段；确认删除后弹窗关闭且目标消失 |
| [x] | F10 | P1 | 节点弹窗强制 ≥1 检验标准且严格 `due_ym` 拒存，和宽容导入（允许空验收、保留「待定」）冲突；渲染时初始化 items 改写状态 | 允许 0 条标准（显示手动状态下拉：未评/未开始/进行中/已完成/已延期；有条目时显示自动推导只读状态）；`due_ym` 用 `parse_due_ym` 接受常见写法并规范为 `YYYY-MM`，原本非法值未改动时不阻塞其它字段保存（提示格式），新改成非法值才报错；不在渲染闭包里悄悄改写状态 | 导入「待定」+空验收节点改成果保存成功且状态不被洗；`2026-6` 存为 `2026-06` 测试 |
| [x] | F11 | P1 | 周导出丢当前组别 tab 与状态筛选；Matrix/Timeline 不应用 `week_status_filter`（假筛选）；状态筛选条件各视图不一 | `WeeklyFilter` 增加 `group_id`、`owner_exact`、`week_status` 与 `matches_in_week(doc,task,week)`；`WeeklyExportOptions` 增加 `current_week`；四视图统一按当前 `tab.week` 状态筛任务，UI 用统一 `effective_weekly_filter` 构建导出 filter 与 options（组别 tab 映射 group_id、Timeline 下拉映射 group_id、责任人页签映射 `owner_exact`） | 2 组别×4 状态×3 视图纯函数测试：屏幕任务 id 集=导出任务 id 集；四视图同一 status filter 结果一致 |
| [x] | F12 | P1 | Owner 把选中页签写进共享 `filter.owner`，模糊 contains 改写（输入「王敏」会选中「王敏华」）；未指派任务在全员视图整屏消失；0 匹配人员占几十列；同名不同单位合并；多人分隔符不解析 | 使用已冻结的 `PlanTab.owner_selected: Option<String>`（存 `owner_identity_key` 或 `UNASSIGNED_OWNER_KEY`），绝不改写 `filter.owner`；追加「未指派」虚拟列/页签；人员列由当前非 owner 筛选后的任务集合生成（选中者即使 0 项也保留），页签 >12 或超高时收进横向滚动/下拉不无限折行；展示层用 `week_task_owner_names` 拆分多人但不改存储数组 | 纯函数 + kittest：带 `filter.owner="王"` 进出 Owner 不变；未指派任务可见可编辑；王敏/王敏华精准分开；50 人筛剩 1 人只出 1 列 |
| [x] | F13 | P1 | 路线图 `Delayed` 从未有任何构造点，延期列/筛选/统计恒 0（主线程与两 agent 均证实） | 已落地 `effective_status_at`（按终稿：全达成 Done；未全达成且到期月早于基准月 Delayed；部分达成 Doing；其余 Todo/未评回退）并由各处统一调用；导入与弹窗保存同步状态 | 注入固定基准月单测（已过线）+ 筛选/看板/Gantt 延期数量一致测试 |
| [x] | F14 | P1 | 元数据「版本说明」局部变量每帧清空打不了字；周计划版本说明硬编码 `""` | 已冻结 `Modal::Metadata { title, note, comment }`，两视图均用持久 `comment` 字段并传 `save_*_with_comment` | 跨帧状态往返 comment 不丢，保存后版本列表 `comment` 等于输入 |
| [x] | F15 | P2 | 路线导入丢空重点任务；33 类起「三十三、」字节索引 >6 剥不掉导致序号累加；跳行先污染 `carry_*`；相邻同码同名任务被并；通栏漏判串组；卡片无右键/新建入口；总览无右键复制/删除 | 导出空任务写明确占位「（暂无节点）」并在导入识别（用户在占位行填入节点则当普通节点）；meta 记录导出任务起始行边界区分相邻同码任务；中文序号按字符范围剥除；校验通过后才更新 carry；放宽通栏判断；总览补「新建」下拉、卡片右键（编辑/复制到任务/删除），重点任务的深复制新 UUID | 空任务/33~100 类连续两次 round-trip、跳行后归属、相邻同名任务、深复制 UUID 全测试 |
| [x] | F16 | P2 | 多 sheet 只导第一个其余静默忽略；异类型 sheet 不提；警告无 sheet/列名、200 截断挤压；预览警告不能复制 | 按识别类型处理所有匹配 sheet（合并进预览文档，类别/组别重名带 sheet 名区分并逐项告知）或明确列出忽略项（实现选合并同类型 + 明确警告）；警告格式带工作表/行/字段名；保留结构警告配额并准确报告省略条数；预览提供「复制提示」按钮（egui 剪贴板命令） | 双 sheet/混合类型/250 条警告测试，剪贴板命令测试 |
| [x] | F17 | P2 | `read.rs` 不解析日期 numFmt/date1904，把 Excel 日期读成 `46188`；无缓存公式空串静默跳行；`t="e"` 当文本；无 `r` 属性格丢弃 | 读取 styles 日期格式与 workbook date1904，把日期数值转 ISO 日期/年月；含 `<f>` 且无缓存 `<v>` 给专门警告；`t="e"` 提示错误值并留空而非当正文；无 `r` 按当前列游标推进；日号读日期序列时取日号而非丢弃整周 | 构造带日期样式、无缓存公式、错误值、无 r 单元格 xlsx 的解析测试 |
| [x] | F18 | P2 | 无变化保存也刷 `updated_at`/`revision` 并把列表顶到最前；`wp_docs.revision` 无乐观锁，多窗口后写整份覆盖先写；回滚把 `doc.revision` 写 1；JSON 列损坏 `unwrap_or_default` 下次保存永久清空；孤儿 `category_id` 任务读入即丢 | `changed==false` 不写库不改时间/revision；事务内 `UPDATE ... WHERE id=? AND revision=?` CAS，失败报冲突并 reload 最新 doc 保留弹窗草稿；回滚以当前 DB revision 为基准；JSON 列解析失败返回 Err 阻止覆盖写；孤儿任务归入「未分组」类别保留而非丢弃 | 无变化保存时间/revision 不变、双 Store 连接 CAS 冲突不丢 A 数据、坏 JSON 拒写、孤儿任务保留测试 |
| [x] | F19 | P2 | 整份库级删除/归档/新建错误被 `drain_plan_status` 同帧取走导致横幅 1 帧或 0 帧；`.gwx` 导出忽略搜索框；库确认删除/归档两态可同时挂；新建固定同名；导入同名静默新建副本；导入失败 `import_preview` 已被 take 丢失 | `drain_plan_status` 只消费 notice，error 由持久横幅展示到用户点「知道了」；`.gwx` 导出按当前 `library_query` 过滤后的 id 集合并显示数量（无匹配禁用）；搜索/切类清空确认态，开始删除清归档确认（反之亦然），删除文案注明「整份删除不可在版本里回退」；新建自动去重标题；`ImportPreview` 可 Clone，预览弹窗提供「新建独立副本（默认）/ 更新到已有同名计划（追加新版本可回退）」选择（`State.import_target`），后台写失败恢复 `import_preview` 并在弹窗内显示 `import_modal_error` 可重试 | 状态跨帧测试、library_query 导出 id 纯函数测试、导入更新/失败恢复测试（Store 层与 UI 状态层） |
| [x] | F20 | P2 | 导出文件名恒定易覆盖；非法年月 `due_in_range` 反回 true 导致全量误导出；起止倒置路线导出空表；UI 与导出关键词集合不同；下拉值用子串 contains 串类别 | `RoadmapFilter::matches_node` 成为 UI 与导出唯一谓词（含 `category_id` 精确匹配、大小写无关 keyword、统一 status 文本），`validation_error`/`due_in_range` 对非空非法输入 fail-closed 并在导出前返回明确错误；周筛选下拉按 `group_id` 精确；默认导出文件名带清理后的计划标题与周次/期间 | UI 可见集合与 `filter.apply` 集合相等测试；非法日期/倒置不静默全量导出测试；文件名清理测试 |
| [x] | F21 | P2 | 弹窗/编辑能力缺口：重点任务不能整体复制；节点不能跨任务移动/复制到别任务；类别/任务/节点/验收/责任 pair 无上下移动（主责顺序不可控）；`WeekTask.archived` 死字段造成组别 0 项却不能删；Timeline 空填报无添加入口；关键词不搜填报正文 | 任务右键加「复制重点任务」（深拷贝新 UUID）；节点弹窗加所属「类别 / 重点任务」下拉支持移动或复制到目标（改 id 不动，跨父移除+插入），右键加「复制到其他任务…」；类别 tab/任务格/节点行右键加上移下移，弹窗内验收项与责任 pair 加上移下移按钮；组别删除只按未归档任务阻断（组内归档任务移到未分组保留归档）并在组别管理中列出可恢复的归档任务；Timeline 空态加「添加本周填报」；周 keyword 纳入本周 plan/exec 与下周 plan | 深复制、跨任务移动保持 id/父归属、上下移动交换位置、归档组删除规则、keyword 搜正文测试 |
| [x] | F22 | P2 | `.gwx` Copy 副本只有不可见同步节点、0 个可见版本（首改无法回退副本初始态）；New 计划先按普通公文写 FTS 再改类型，留下 `manuscript_fts` JSON 孤儿；重启丢 `TabRef::Plan` 会话标签 | Copy 在同事务提交 1 个可见「创建」版本（可回退）；非公文 `set_document_type` 清理对应 FTS 行（或 create 前先定类型）并测试普通公文 FTS 正常；`OpenTab` 持久化支持计划标签及激活位置（serde 向后兼容） | Copy 后版本数=1 且回退成功；计划 FTS 行数为 0 公文对照正常；会话序列化往返含 Plan |
| [x] | F23 | P3 | 裸 `--no-default-features` 因 `manuscript_io.rs` 和测试 fixture 未 cfg `work_plan` 编译断；模型仅 `due_ym` 不伪造工期/依赖/批量状态 | 给非 task-assistant 构建补正确 cfg 与降级提示；模型不支持的工期条/依赖线不伪造（虚线跨度明确说明）；全量多选批量编辑属新增大块交互，本轮先修齐单项/右键全链路并在报告中明示边界 | `cargo check --locked --no-default-features` 与默认/AI 特性 `cargo check` |

## 四、既定口径与边界（避免借修缺陷之名改产品方向）

1. **延期口径**：采用终稿 README:177–181 与原型 `roadmap.js:50–56` 的规则，基准月为运行当天本机年月；到期当月不算延期，次月 1 日起未完成算延期。`effective_status_at` 供确定性测试。
2. **负责人**：存储仍是一行 `Responsible { unit, owner }` 与 `WeekTask.owners: Vec<String>`，不为聚合强拆改变 Excel 单位/责任人对应行数；展示聚合层把顿号/逗号分隔的多人识别为个人。同名不同括注角色用 `owner_identity_key` 区分；只有短名且全组唯一角色时不误并不同部门同名者。
3. **Excel 可回导与线下编辑并存**：可见单元格永远是用户文本修改的权威来源；隐藏 meta 只补充可见表格没有表达的勾选态、备注、边界与非单周组别/来源/状态，且只在标准文本未变时继承 `done`，绝不把旧 JSON 整份盖回用户改过的表格。
4. **甘特条含义**：模型只有节点到期月 `due_ym`，没有开始日期、持续工期、前置依赖或里程碑类型；图上连接只画「首末节点月份跨度」虚线并在图例明示，不画假工期条和假依赖线。
5. **弹窗防误关**：带草稿表单点遮罩保持不误关（与项目 `modal.rs` `EscOnly` 原则一致），Esc/取消/关闭按钮关闭；文档修正「点遮罩视同取消」的旧表述。编辑弹窗进删除确认后取消，恢复原表单草稿。

## 五、验证与视觉验收记录

### 5.1 编译与静态门禁（均与 `.github/workflows/ci.yml` Windows 门禁对齐，最终代码实测）

- `cargo fmt --all -- --check`：**rc = 0**。
- `cargo clippy --locked --all-targets -- -D warnings`（默认非 AI 版）：**rc = 0，0 警告**。
- `cargo clippy --locked --no-default-features --features ai,linux-gtk-dialogs --all-targets -- -D warnings`（AI 版）：**rc = 0，0 警告**。
- `cargo check --locked --no-default-features --all-targets`（裸特性全目标）：**rc = 0，0 警告**。
- `git diff --check`：无空白/补丁格式错误；未执行任何 `git commit`。

### 5.2 单元与集成测试（全部 `--test-threads=1` 串行）

- 默认非 AI 全量 `cargo test --locked --all-targets -- --test-threads=1`：**3122 passed, 0 failed, 82 ignored**（耗时 215.61s，rc = 0）。
- AI 版全量 `cargo test --locked --no-default-features --features ai,linux-gtk-dialogs --all-targets -- --test-threads=1`：**4232 passed, 0 failed, 114 ignored**（耗时 303.40s，rc = 0）。
- 专项迭代中的定向测试（后均已包含在上述全量 0 失败结果内）：`work_plan` 过滤组 122 项通过（含真实点勾选框翻转保存与双击不误开、同月聚合第 2 项打开对应节点、跨连接 `PRAGMA data_version` 版本缓存失效 CAS、原子删除故障回滚、无变化保存保 revision/时间、四视图统一筛选、Owner 隔离/未指派/同名分行、看板五列横排与多列横排自检、五状态色在全部 6 套预设下两两颜色距离 ≥40 等）；
  `manuscript_io` 68 项、`session` 46 项、`theme` 51 项、`ui_scale_min_size` 1 项全过。
- 补齐的新增回归测试：同类型多 sheet 合并 `entries.task_id` 重映射不串与未分组任务不丢、混合路线+周报 sheet 报错列出两类表名、250 条提示截断精确省略计数与结构提示优先配额，以及状态色跨主题区分单测；状态相关用例到期月固定为过去 `"2001-01"`/极远未来 `"2098-..."`，不随 CI 机器时钟漂移。

### 5.3 多尺寸、多主题渲染样张

- 官方 `ui_snapshot` 软件渲染样张路径（`visual-verify` 技能允许的测试辅助真实渲染路径）：
  - 多尺寸×多主题视觉矩阵 **72 张**：`tmp/visual-verify/work-plan-review/matrix/`（生成测试 `app::management_samples::work_plan_visual_matrix`）；
  - 常规回归样张 **57 张**：`tmp/visual-verify/work-plan-review/after-regression/`（生成测试 `app::management_samples::work_plan_samples`）；
  - 修改前基线 57 张归档：`tmp/visual-verify/work-plan-review/baseline/`。
- 覆盖窗口尺寸：`1280×900`、`760×600`（最小窗）、`1920×1080`、`2560×1440` 最大化、`1024×538`（1080p@150% DPI+UI125% 有效高）；外壳按真实尺寸链模拟（顶 40/41、底 31，非 Smartisan 四边 8pt 内边距，Smartisan 走真实 `management_page` 纸边）。
- 覆盖主题：6 套固定预设（月白、MDEX、Smartisan、Nord、Gruvbox Dark、MDEX 夜墨）+ Omarchy `rose-pine`、`catppuccin-latte`、纯白灰阶 `white` 注入色板。
- 矩阵渲染样张与测试过程中额外揪出并修复的真实缺陷（首轮 kittest/单测未暴露）：
  1. 看板 `ScrollArea` 内层继承 `top_down` 导致 5 列竖向堆叠只露 1 列 → 改为显式 `ui.horizontal` 横向排布 + kittest 五列同排 x 递增测试；
  2. `segmented` 用 `with_layout` 撑满剩余全高把列表/ribbon 挤出视口（曾导致全量测试中 8 个非计划页用例失败）→ 改为紧凑行带 + `Frame` 精确外接框绘制与手动游标推进，恢复全部 3122/4232 全量 0 失败，并保证 RTL 下 LTR 与 snug 宽度；
  3. 嵌套横向+纵向 `ScrollArea` 与 `min_scrolled_height == max_height` 叠加导致外框比预算高出一条横向滚动条厚度，出现滚动条压行、看板「展开其余」底框被裁、「当月人次」合计行被裁半 → 引入单 `ScrollArea` 冻结表头助手 `frozen_header_table` 并将 `min_scrolled_height(0.0)` 收口；
  4. 甘特同任务 5 年虚线跨度、节点序号与聚合徽标外，空任务「添加节点」按钮因子 Ui 裁剪框小于按钮自身高度被切掉底框 → 改为 `interact` 精确矩形 + painter 绘制闭合圆角外框；
  5. 窄屏路线筛选条横向滚动把「不限」输入框硬切在右缘 → 改为按原子整组换行；窄屏周报「截断/换行」被行尾 `ui.scope` 窄槽裁掉 → 去 scope + 自换行 `ui.end_row()`；
  6. 看板「进行中」取 `accent` 在 MDEX（`accent==success`）与「已完成」同色、Smartisan 与未开始近色 → 改统一 `info` 语义蓝 + 看板五枚不同状态图标冗余 + 6 预设颜色距离单测；导入预览标题输入框在 Nord 暗色下底框与弹窗同色不可辨 → 自绘 `surface_sunk` + `border_strong` 输入框外框。

### 5.4 视觉模型验收（模型、接口、轮次、PASS 结论与证据路径）

- **视觉模型**：`magpie/kimi/k3.2-flash`（Kimi K3.2 Flash，多模态视觉模型，通过隔离上下文子智能体逐张调用 `read_image` 工具把图片真实读入视觉模型上下文）。
- **为何使用等价独立视觉接口**：`scripts/vision-verify.py` 的 OpenAI 兼容 HTTP 密钥未配置（无 `GONGWEN_VISION_*`、`DMXAPI`、QNY、SiliconFlow 环境密钥，仓库根无 `model_api_test.md.txt`），本机 LM Studio（`127.0.0.1:1234`）与 Ollama（`127.0.0.1:11434`）均无监听。依 `visual-verify` 技能「或者等价的独立视觉模型接口」与 AGENTS 规范，改用**隔离上下文、盲测、只准调用 `read_image` 看图的视觉子智能体**（不读源码、不告知前轮结论，严格首行 `VERDICT: PASS` / `VERDICT: FAIL`）。
- **轮次与修复闭环**：
  - 第 1 轮：14 批次盲测，5 批次直接 PASS，9 批次 FAIL 给出精确坐标级问题；期间还发现样张场景覆盖不足（`road_kanban_expanded` 只展开未评空列、`owner_unassigned` 未进入未指派桶）并修正样张场景；
  - 第 2 轮：对修复后/哈希变化后的批次复检，修复剩余「添加节点」底框、`min_scrolled_height` 溢出、暗色输入框辨识度等问题（期间含第 3 轮过渡复检）；
  - 第 3–4 轮：对甘特空任务「添加节点」按钮外框与最后受影响批次复检直至全部 PASS；
  - **最终结论：14/14 批次 `PASS`，且每个批次 `winning_round` 的 PASS 均通过脚本核对其验收图片的 SHA-256 与当前 `matrix/` 文件逐字节一致（`sha256_verified_against_canonical_matrix = true`），没有任何批次拿旧图像的 PASS 顶替新图像。**
- **证据路径**：
  - 总汇总（机器可读，含全部 14 批次模型、轮次、结论、每张图绝对路径与 SHA-256）：`tmp/visual-verify/work-plan-review/verdict.json`（同 `tmp/visual-verify/work-plan-review/verdicts/ALL_PASS_summary.json`）；
  - 各批次裁决 JSON（`<batch>.verdict.json` 为哈希核对过的 PASS；历史各轮 `<batch>.r1/.r2/.r3/.r4.json` 原样保留）与各批次原始完整回答文本（`.txt`）：`tmp/visual-verify/work-plan-review/verdicts/`；
  - 原始回答 `.txt` 与 `verdict.json` 中的 `raw_response`/`response` 字段内容一致，未做删改。

### 5.5 本机安装包（`package no-ai`）与安装后真机视觉验收（2027-01-01）

- **打包与安装**：按 `package` 技能原样执行 `package-local.ps1 no-ai`（未加任何跳过/不安装参数），脚本返回 `rc=0`，识别 `Windows · 0.10.30-dev · no-ai`；安装向导由用户手动完成，脚本默认路径校验与主线程独立运行 `--build-edition` 均确认 `no-ai`。
  - 安装包：`dist/gongwen-assistant-0.10.30-dev-win-x64-setup.exe`（63,839,337 字节，生成时间 `2027-01-01 22:35:54`，SHA-256 `d7c658ff83fcac444323bfd76d3848414c5d5fa6ebabf3ce2749a077f9030a99`）；
  - 安装二进制：`%LOCALAPPDATA%/Programs/GongwenAssistantNoAi/gongwen-assistant.exe`（`2027-01-01 22:34:26`，`--build-edition` = `no-ai`）。
- **安装后真机视觉验收结论**：**12/12 张已安装 release 二进制真实窗口截图 PASS（`overall_verdict: PASS`）**，视觉模型仍为 `magpie/kimi/k3.2-flash`（隔离盲测子智能体逐张 `read_image`），并已核对 12 张图片 SHA-256 与磁盘文件一致。
  - 覆盖：周工作计划库、按周表、周矩阵、按任务看周、责任人（同名括注分行与固定底按钮）、导入预览弹窗、路线图明细网格（含 `done` 勾选回导状态恢复）、战略全景甘特（自动期限/1 年/3 年/5 年与「添加节点」闭合按钮）、路线责任矩阵（同名分行与底部「当月人次」固定行）、推进看板（五列五图标与固定「展开其余」按钮）。
  - 证据目录：`tmp/visual-verify/work-plan-review/installed-real/`（总汇总 `verdict.json`；分组原始裁决 `verdict-batch-a.{txt,json}`、`verdict-batch-b.{txt,json}`）。
- **真实库清理核验**：经用户授权临时导入的测试路线图均已通过应用「删除… → 确认删除」删除，临时打开的标签已关闭；核验截图 `26-verify-weekly-untouched.png`（用户周计划仍为 1 份、11 项任务、修改时间仍为 `2027-01-01 22:37`）与 `27-final-resting-state.png`（仅剩原 `稿件管理` 标签且停在「稿件」页）确认零用户数据改动。
