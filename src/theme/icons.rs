//! 图标枚举、品牌图标与图标加载。
//!
//! 由 src/theme.rs 拆分而来：本文件是模块 `theme::icons`，与其它子模块共享
//! `theme` 根模块的私有可见性（结构体与根模块类型/常量仍在根文件中）。

use crate::theme::{current, mdex, omarchy, smartisan};
use eframe::egui;
use eframe::egui::{Color32, CornerRadius};

/// 界面中反复出现的紧凑操作图标。
///
/// 图形来源：`lucide-static` 1.28.0（ISC）官方原图，以及 Tabler Icons 3.46.0（MIT）
/// 的 `file-type-doc` / `file-type-pdf` 两个带格式字母的文件类型图标。全部统一为
/// 24×24 画布、2px 圆头描边、`stroke="#ffffff"`（供 egui 按状态乘色重着色），不自绘路径。
/// 以 SVG 原始字节随应用编译，不依赖外部文件或运行时网络。
///
/// 语义边界速记（新增按钮先看这里，别凭枚举名猜图形）：
/// - `Undo`（撤销）≠ 返回上级（用 `ArrowLeft`）；`Redo` 才是重做。
/// - `Search` 查找、`Replace` 替换、`SearchClear` 清除筛选。
/// - `Check` 采纳/确认、`CheckCheck` 全部采纳、`SquareCheck` 仅审校/完成视图锚点。
/// - `Eye` 预览/查看、`Print` 真打印、`FileTypePdf`/`FileTypeDoc` 仅格式文件出口。
/// - `Open` 已改名 `ExternalLink`（`external-link`），仅用于外部/系统程序打开。
#[derive(Debug, Clone, Copy)]
pub enum Icon {
    /// 品牌折页标识（仅标题栏与关于页等品牌位置）。
    BrandMark,
    /// text-align/align-center 居中：文字或表格列水平居中。
    AlignCenter,
    /// 左对齐：文字或表格列左对齐。
    AlignLeft,
    /// 右对齐：文字或表格列右对齐。
    AlignRight,
    /// archive 收纳归档盒：稿件或任务的归档状态/归档动作。
    Archive,
    /// archive-restore 归档还原：移出归档、从归档取回（区别于回收站恢复）。
    ArchiveRestore,
    /// 向下方向箭头：移动内容行下移、在下方插入；不用于返回上级或查找下一处。
    ArrowDown,
    /// 向左箭头：返回上级列表/页面；表格左插列等明确方向动作。
    ArrowLeft,
    /// arrow-left-right 横向双向箭头：导入/导出交换、双向流动。
    ArrowLeftRight,
    /// 向右箭头：向导下一步、明确向右动作。
    ArrowRight,
    /// 向上方向箭头：移动内容行上移、在上方插入；不用于返回或查找上一处。
    ArrowUp,
    /// arrow-up-down 纵向双向箭头：精确移动、排序调整；不用于导入导出或流程图。
    ArrowUpDown,
    /// arrow-up-to-line 置顶：列表项移到最顶（与上移一位区分）。
    ArrowUpToLine,
    #[cfg(feature = "ai-workbench")]
    /// at-sign（@）符号：@ 引用文章入口。
    AtSign,
    /// ban 禁止符：已取消状态、标记任务已取消；区别于关闭用的 X。
    Ban,
    /// bell-off 关闭提醒铃铛：不再提示此类问题（写长期配置的场景）。
    BellOff,
    /// bold 加粗符号：Markdown 加粗/黑体着重。
    Bold,
    /// book-open 摊开的书：词库父菜单等泛书形；具体子词库用专用图标。
    Book,
    /// bookmark-check 书签勾：存为本文种默认预设；不用于知识库页或正文标记。
    BookmarkCheck,
    /// book-marked 带书签的书：参考文献区段/书目。
    BookMarked,
    #[cfg(feature = "ai-workbench")]
    /// book-open-text 带正文行书页：维基知识库页面身份。
    BookOpenText,
    /// book-user 书+人形：单位与人员标准词库（名册）页面身份。
    BookUser,
    #[cfg(feature = "ai-workbench")]
    /// bot 机器人头：AI 助手/AI 管理身份标识。
    Bot,
    #[cfg(feature = "ai-workbench")]
    /// braces 代码花括号：JSON/OpenAPI 数据接口；不用于公文【待核实】占位。
    Braces,
    /// brush-cleaning 扫帚清洁：确定性一键规范清洗（不调用 AI，区别于魔法棒）。
    BrushCleaning,
    /// building-2 楼宇：单位/机构节点与新增单位。
    Building,
    /// calendar 日历：日期选择、今天与逾期视图。
    Calendar,
    /// chart-gantt 甘特横道图：插入甘特图模板。
    ChartGantt,
    /// chart-pie 饼图：插入饼图模板。
    ChartPie,
    /// check 单对勾：确认、采纳、提交回答、单条通过。
    Check,
    /// check-check 双对勾：全部采纳、批量接受。
    CheckCheck,
    /// chevron-down 下尖角：下拉触发、展开面板/候选、纵向序列下一项。
    ChevronDown,
    /// chevron-left 左尖角：横向翻页、日历上月、上一篇。
    ChevronLeft,
    /// chevron-right 右尖角：横向翻页、日历下月、下一篇、子菜单/跳转。
    ChevronRight,
    /// chevron-up 上尖角：收起面板/候选、纵向序列上一项。
    ChevronUp,
    /// circle-stop 外圈方框停止符：停止 AI 生成或后台任务（全站统一停止图标）。
    CircleStop,
    /// clipboard-check 核对清单：待核对视图/常规人工核对提示（区别于错误告警）。
    ClipboardCheck,
    /// clipboard-copy 剪贴板复制：复制到系统剪贴板/外部复制（官方 Lucide 图标）。
    ClipboardCopy,
    #[cfg(feature = "ai-workbench")]
    /// clipboard-paste 剪贴板粘贴：粘贴材料文本。
    ClipboardPaste,
    /// clock 纯时钟：等待/阻塞/待处理时间状态（不带历史回卷箭头）。
    Clock,
    /// code </> 代码符号：Markdown 源码编辑视图（区别于导出源码文件包）。
    Code,
    /// columns-3 三栏：表格“列”工具等三列示意；双栏对照请用 Columns2。
    Columns,
    /// columns-2 双栏：左右分栏对照视图（源码+预览）。
    Columns2,
    /// file-diff 差异文件（含 +/−）：修订对照、花脸稿、审阅差异对照。
    Compare,
    /// copy 双页复制：复制到应用内剪贴板/普通复制。
    Copy,
    #[cfg(feature = "ai-workbench")]
    /// cpu 芯片：模型服务/模型分配。
    Cpu,
    #[cfg(feature = "ai-workbench")]
    /// database 数据库圆柱：向量索引库/建索引（区别于 AI 文本生成）。
    Database,
    /// delete 退格删除键：删除选中部分文字/片段（与整条删除 Trash 分级）。
    Delete,
    /// disc 光盘：刻录光盘/IS903 介质目标与介质选择。
    Disc,
    /// pencil 铅笔：编辑、重命名、手填修改（编辑/改名统一用此）。
    Edit,
    /// ellipsis 水平省略号：更多操作/溢出菜单入口。
    Ellipsis,
    /// eraser 橡皮擦：擦除多余空格等局部文本清理；不用于物理删除检查点。
    Eraser,
    /// external-link 外部跳转箭头：在系统程序/外部应用打开（本地目录用 FolderOpen）。
    ExternalLink,
    /// eye 眼睛：预览动作、应用内查看、显示密码（打码态）、恢复被屏蔽词条。
    Eye,
    /// eye-off 划线闭眼：隐藏密码（明文显示态）、屏蔽词条（从候选隐藏）。
    EyeOff,
    #[cfg(feature = "ai-workbench")]
    /// feather 羽毛笔：写作风格/文风。
    Feather,
    /// file-archive 压缩文件：Typst 源码 zip 等归档文件格式（.gwx 稿件包仍用 Package 对）。
    FileArchive,
    /// file-check 带勾文件：规范公文标注/合规文档处理（确定性规则）。
    FileCheck,
    /// file-code 代码文件：导出 Markdown 源码文件包（区别于 Code 源码视图）。
    FileCode,
    /// file-down 向下出文件：通用导出文件/下载模板。
    FileDown,
    #[cfg(feature = "ai-workbench")]
    /// file-input 文件进入：取回 AI 成品写入正文。
    FileInput,
    /// file-plus-2 新建文件：新建空白文档、新建页面文件；不用于新建规则词条。
    FilePlus,
    /// files 叠放多份文档：稿件管理页面身份（区别于书架 Library）。
    Files,
    /// file-text 纯文档页（无格式字母）：普通文档对象、附录区段、公文文件引用、文本材料。
    FileText,
    /// Tabler file-type-doc（含 DOC 字母）：仅用于 Word/DOCX 文件格式出口。
    FileTypeDoc,
    /// Tabler file-type-pdf（含 PDF 字母）：仅用于 PDF 文件格式导出出口（预览用 Eye）。
    FileTypePdf,
    /// file-up 向上入文件：从本地选择/导入文件、上传样稿。
    FileUp,
    /// fingerprint-pattern 指纹：指纹解锁徽标与指纹解锁按钮。
    FingerprintPattern,
    /// move-horizontal 横向双向箭头：适应页面宽度。
    FitWidth,
    #[cfg(feature = "ai-workbench")]
    /// flask-conical 烧瓶：实测验证/试一下测试台/验证重排效果（区别于测试连接插头）。
    FlaskConical,
    /// folder 闭合文件夹：选择目录/文件夹分类。
    Folder,
    /// folder-open 打开文件夹：在文件管理器中打开目录本身。
    FolderOpen,
    #[cfg(feature = "ai-workbench")]
    /// folder-tree 树状文件夹：维基框架/分类树管理。
    FolderTree,
    /// fold-vertical 纵向折叠：树节点“折叠全部”/压缩连续空行。
    FoldVertical,
    /// funnel 漏斗：筛选弹层入口。
    Funnel,
    /// git-commit-horizontal 提交节点：提交版本（区别于分支合并 GitMerge）。
    GitCommit,
    /// git-merge 分支汇合：稿件分支合并/生成合并版本。
    GitMerge,
    #[cfg(feature = "ai-workbench")]
    /// globe 地球：网络代理/公网连接；本地服务器组用 Server。
    Globe,
    /// grip-vertical 拖拽手柄：按住拖动排序。
    Grip,
    /// hard-drive-download 写入硬盘：导出全量备份到文件（区别于归档动作）。
    HardDriveDownload,
    /// hard-drive-upload 从硬盘读出：从备份文件恢复数据。
    HardDriveUpload,
    /// hash 井号：文档锚点（不用于输入法词表或饼图）。
    Hash,
    /// heading H 标题符号：标题层级/标题样式（层级项本身用纯文字）。
    Heading,
    /// history 带回卷箭头时钟：版本历史/历史会话/时间轴（不用于重扫或等待）。
    History,
    /// image 相框山形图片：插入图片（区别于附件回形针 Paperclip）。
    Image,
    /// import 汇入托盘箭头：从稿件库同步汇入台账（区别于刷新与回退）。
    Import,
    #[cfg(feature = "ai-workbench")]
    /// inbox 收件箱托盘：待整理队列/待审收件箱容器（区别于识别动作）。
    Inbox,
    #[cfg(feature = "ai-workbench")]
    /// info 信息圆标：一般说明性备注/中性提示。
    Info,
    /// italic 斜体 I：楷体强调（Ctrl/⌘+I 惯例，提示已注明排楷体不排斜体）。
    Italic,
    /// keyboard 键盘：输入法词表与输入法设置。
    Keyboard,
    #[cfg(feature = "ai-workbench")]
    /// key-round 钥匙：API Key/密钥凭据徽记（区别于防护盾 Shield）。
    KeyRound,
    /// layers 叠层：文档“部分”层级结构。
    Layers,
    /// layout-template 模板版式：按文种新建模板子菜单入口。
    LayoutTemplate,
    #[cfg(feature = "ai-workbench")]
    /// library 书架：资料库（RAG 文档库）页面身份与入库目标。
    Library,
    /// link 链环：文档内交叉引用/内部链接。
    Link,
    /// list 圆点列表：无序项目符号、普通列表视图；不用于目录标记或执行测试。
    List,
    #[cfg(feature = "ai-workbench")]
    /// list-collapse 列表折叠：压缩旧会话为摘要（区别于归档）。
    ListCollapse,
    /// list-ordered 编号列表：有序列表、序号表格、发文登记簿编号。
    ListOrdered,
    /// list-todo 待办清单：任务助手导航与待核实逐条待办。
    ListTodo,
    /// list-x 清单移除一项：从清单移出但保留原文件（区别于删除 Trash）。
    ListX,
    /// lock 闭合挂锁：应用锁/密码/只读锁定状态。
    Lock,
    /// lock-open 打开挂锁：解锁/解密提交动作。
    LockOpen,
    /// menu 三横线汉堡：全局主菜单/抽屉；局部溢出“更多”请用 Ellipsis。
    Menu,
    /// merge 汇流箭头：多篇稿件合并为一篇文件（区别于分支合并 GitMerge）。
    Merge,
    #[cfg(feature = "ai-workbench")]
    /// message-square-plus 对话气泡加号：新会话（区别于输入框加内容 Plus）。
    MessageSquarePlus,
    /// package 纸箱包：.gwx 稿件包导出、AI 技能包（不与单文件格式混用）。
    Package,
    /// package-open 打开纸箱：.gwx 稿件包导入（不与资料库/密码框混用）。
    PackageOpen,
    /// palette 调色盘：界面外观主题（顶栏与设置统一）。
    Palette,
    /// panel-left-close 左侧面板收起：仅用于左侧面板/左侧时间轴。
    PanelClose,
    /// panel-left-open 左侧面板展开：仅用于左侧面板/左侧时间轴。
    PanelOpen,
    #[cfg(feature = "ai-workbench")]
    /// panel-right-close 右侧面板收起：右侧 AI 栏、右侧“引用与依据”栏收起。
    PanelRightClose,
    #[cfg(feature = "ai-workbench")]
    /// panel-right-open 右侧面板展开：右侧 AI 栏、右侧“引用与依据”栏展开。
    PanelRightOpen,
    /// paperclip 回形针：附件/附件标记（不用于插入图片）。
    Paperclip,
    /// pencil-line 细线铅笔：撰写/手填/规范标点/AI 概括改写（纯改名请用 Edit）。
    PencilLine,
    /// pilcrow 段落符号 ¶：正文段落标记、段内编号、一行说明段落。
    Pilcrow,
    #[cfg(feature = "ai-workbench")]
    /// play 播放三角：继续执行/恢复任务/运行全部用例。
    Play,
    #[cfg(feature = "ai-workbench")]
    /// plug-zap 插头闪电：测试连接（不用于发 HTTP 请求或跑测试）。
    PlugZap,
    /// plus 加号：新增/添加一项/在表格插入行列（新建会话除外）。
    Plus,
    /// power 电源开关：立即退出程序、启用服务商/规则组。
    Power,
    /// power-off 划线电源：停用服务商/规则组。
    PowerOff,
    /// printer 打印机：真去打印的入口（预览一律用 Eye）。
    Print,
    #[cfg(feature = "ai-workbench")]
    /// puzzle 拼图块：技能（SKILL.md）专属图标。
    Puzzle,
    /// quote 双引号：文献引用/规范引号/引注；公文引用用 FileText、引文块用 TextQuote。
    Quote,
    /// redo-2 向右回勾：重做（与 Undo 的 undo-2 成对）。
    Redo,
    /// refresh-cw 顺时针循环箭头：刷新数据/重载列表/全部重扫/重新测试。
    Refresh,
    /// remove-formatting 清除格式：删转换残留（剥链接/代码围栏等标记）。
    RemoveFormatting,
    /// replace 替换图形：查找替换/替换选中文字。
    Replace,
    /// folder-search 文件夹放大镜：仅在文件管理器中定位文件（正文定位用 TextSearch）。
    Reveal,
    /// rotate-ccw 逆时针回转：恢复默认/版本回退/从头重来（不做重做，不做清空对话）。
    RotateCcw,
    /// rows-3 三行：表格行工具、纵向叠放。
    Rows,
    /// save 磁盘：保存稿件/设置/参数；另存为沿用全局习惯。
    Save,
    /// scan-text 文本扫描框：公文词表增量扫描语料。
    ScanText,
    /// search 放大镜：查找/全文检索。
    Search,
    /// search-x 放大镜打叉：清除搜索/清除筛选（不用于打开查找替换）。
    SearchClear,
    /// send 纸飞机：发送请求/传发任务单/发布稿件发出。
    Send,
    #[cfg(feature = "ai-workbench")]
    /// server 服务器主机：模型服务商端点、内网 host:port 服务器组。
    Server,
    /// settings 齿轮：主设置入口与配置项（滑块调节用 Sliders）。
    Settings,
    /// shield 盾牌：密级规则/安全防护（不用于 API Key 徽记或外设感知）。
    Shield,
    /// shield-check 带勾盾牌：设备认证/已认证信任状态。
    ShieldCheck,
    /// sigma Σ 求和符号：数学公式。
    Sigma,
    /// settings-2 滑杆：本稿版式参数调节、打印机首选项参数。
    Sliders,
    /// sliders-horizontal 横向滑杆：显示/视图选项开关菜单。
    SlidersHorizontal,
    /// sparkles 星光：AI 生成/识别/学习/语义计算动作与 AI 建议来源标记。
    Sparkles,
    /// spell-check 校订字母勾：校对词表页面身份。
    SpellCheck,
    /// square 空方框：文框等方框对象；停止请用 CircleStop。
    Square,
    /// square-check-big 大勾方框：审校/审核视图入口或已完成状态；普通采纳按钮请用 Check。
    SquareCheck,
    /// stamp 印章：OFD 版式公文/签章格式图标（按钮旁有 OFD 文字标签）。
    Stamp,
    /// superscript 上标：脚注上标序号。
    Superscript,
    /// table 表格：插入/规范表格、表格工具入口。
    Table,
    /// table-cells-split 拆分单元格：表格拆分当前单元格。
    TableCellsSplit,
    /// table-of-contents 目录：带页码点的目录标记。
    TableOfContents,
    /// tag 标签牌：区段标记父入口。
    Tag,
    /// text-quote 竖线块引文：引文块（Markdown > 引文，区别于双引号 Quote）。
    TextQuote,
    /// text-search 文本放大镜：正文内定位/跳转命中段落（区别于文件夹定位）。
    TextSearch,
    #[cfg(feature = "ai-workbench")]
    /// text-select 文本选择：用当前选区/指定选区作用范围。
    TextSelect,
    /// trash-2 垃圾桶：真删除持久记录/文件/检查点/清空（确认框用警示样式）。
    Trash,
    /// triangle-alert 警示三角：警告/错误/阻断/风险确认提示（常规待核对流程用 ClipboardCheck）。
    TriangleAlert,
    /// type 大写 T：字体/文字格式（不用于公式、引文、公文词表）。
    Type,
    /// undo-2 向左回勾撤销：撤销文本或操作、放弃未保存表单修改；不用于返回上级。
    Undo,
    /// unfold-vertical 纵向展开：树节点“展开全部”。
    UnfoldVertical,
    #[cfg(feature = "ai-workbench")]
    /// unlink 断开链环：维基红链/断链缺口清单。
    Unlink,
    /// usb USB 符号：外设感知/USB 设备。
    Usb,
    /// user 单个人形：人员词条（区别于新增人员 UserPlus）。
    User,
    /// user-plus 人形加号：新增人员动作。
    UserPlus,
    #[cfg(feature = "ai-workbench")]
    /// wand-sparkles 魔法棒：仅用于 AI 润色/优化改写文本（确定性清洗和序号表不用它）。
    WandSparkles,
    /// whole-word 整词符号：公文词表（语料分词出的候选词表）。
    WholeWord,
    /// workflow 节点流程：流程图/工作流模板入口（区别于排序 ArrowUpDown）。
    Workflow,
    /// x 叉号：关闭标签/窗口/浮层、取消内联编辑、拒绝候选；不用作真删除垃圾桶替代品。
    X,
    /// zoom-in 放大：视图放大。
    ZoomIn,
    /// zoom-out 缩小：视图缩小。
    ZoomOut,
}

impl Icon {
    pub(crate) fn source(self) -> (&'static str, &'static [u8]) {
        match self {
            Self::BrandMark => (
                "brand-mark",
                include_bytes!("../../assets/icons/brand-mark.svg"),
            ),
            Self::AlignCenter => (
                "align-center",
                include_bytes!("../../assets/icons/align-center.svg"),
            ),
            Self::AlignLeft => (
                "align-left",
                include_bytes!("../../assets/icons/align-left.svg"),
            ),
            Self::AlignRight => (
                "align-right",
                include_bytes!("../../assets/icons/align-right.svg"),
            ),
            Self::Archive => ("archive", include_bytes!("../../assets/icons/archive.svg")),
            Self::ArchiveRestore => (
                "archive-restore",
                include_bytes!("../../assets/icons/archive-restore.svg"),
            ),
            Self::ArrowDown => (
                "arrow-down",
                include_bytes!("../../assets/icons/arrow-down.svg"),
            ),
            Self::ArrowLeft => (
                "arrow-left",
                include_bytes!("../../assets/icons/arrow-left.svg"),
            ),
            Self::ArrowLeftRight => (
                "arrow-left-right",
                include_bytes!("../../assets/icons/arrow-left-right.svg"),
            ),
            Self::ArrowRight => (
                "arrow-right",
                include_bytes!("../../assets/icons/arrow-right.svg"),
            ),
            Self::ArrowUp => (
                "arrow-up",
                include_bytes!("../../assets/icons/arrow-up.svg"),
            ),
            Self::ArrowUpDown => (
                "arrow-up-down",
                include_bytes!("../../assets/icons/arrow-up-down.svg"),
            ),
            Self::ArrowUpToLine => (
                "arrow-up-to-line",
                include_bytes!("../../assets/icons/arrow-up-to-line.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::AtSign => ("at-sign", include_bytes!("../../assets/icons/at-sign.svg")),
            Self::Ban => ("ban", include_bytes!("../../assets/icons/ban.svg")),
            Self::BellOff => (
                "bell-off",
                include_bytes!("../../assets/icons/bell-off.svg"),
            ),
            Self::Bold => ("bold", include_bytes!("../../assets/icons/bold.svg")),
            Self::Book => (
                "book-open",
                include_bytes!("../../assets/icons/book-open.svg"),
            ),
            Self::BookmarkCheck => (
                "bookmark-check",
                include_bytes!("../../assets/icons/bookmark-check.svg"),
            ),
            Self::BookMarked => (
                "book-marked",
                include_bytes!("../../assets/icons/book-marked.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::BookOpenText => (
                "book-open-text",
                include_bytes!("../../assets/icons/book-open-text.svg"),
            ),
            Self::BookUser => (
                "book-user",
                include_bytes!("../../assets/icons/book-user.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::Bot => ("bot", include_bytes!("../../assets/icons/bot.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Braces => ("braces", include_bytes!("../../assets/icons/braces.svg")),
            Self::BrushCleaning => (
                "brush-cleaning",
                include_bytes!("../../assets/icons/brush-cleaning.svg"),
            ),
            Self::Building => (
                "building-2",
                include_bytes!("../../assets/icons/building-2.svg"),
            ),
            Self::Calendar => (
                "calendar",
                include_bytes!("../../assets/icons/calendar.svg"),
            ),
            Self::ChartGantt => (
                "chart-gantt",
                include_bytes!("../../assets/icons/chart-gantt.svg"),
            ),
            Self::ChartPie => (
                "chart-pie",
                include_bytes!("../../assets/icons/chart-pie.svg"),
            ),
            Self::Check => ("check", include_bytes!("../../assets/icons/check.svg")),
            Self::CheckCheck => (
                "check-check",
                include_bytes!("../../assets/icons/check-check.svg"),
            ),
            Self::ChevronDown => (
                "chevron-down",
                include_bytes!("../../assets/icons/chevron-down.svg"),
            ),
            Self::ChevronLeft => (
                "chevron-left",
                include_bytes!("../../assets/icons/chevron-left.svg"),
            ),
            Self::ChevronRight => (
                "chevron-right",
                include_bytes!("../../assets/icons/chevron-right.svg"),
            ),
            Self::ChevronUp => (
                "chevron-up",
                include_bytes!("../../assets/icons/chevron-up.svg"),
            ),
            Self::CircleStop => (
                "circle-stop",
                include_bytes!("../../assets/icons/circle-stop.svg"),
            ),
            Self::ClipboardCheck => (
                "clipboard-check",
                include_bytes!("../../assets/icons/clipboard-check.svg"),
            ),
            Self::ClipboardCopy => (
                "clipboard-copy",
                include_bytes!("../../assets/icons/clipboard-copy.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::ClipboardPaste => (
                "clipboard-paste",
                include_bytes!("../../assets/icons/clipboard-paste.svg"),
            ),
            Self::Clock => ("clock", include_bytes!("../../assets/icons/clock.svg")),
            Self::Code => ("code", include_bytes!("../../assets/icons/code.svg")),
            Self::Columns => (
                "columns-3",
                include_bytes!("../../assets/icons/columns-3.svg"),
            ),
            Self::Columns2 => (
                "columns-2",
                include_bytes!("../../assets/icons/columns-2.svg"),
            ),
            Self::Compare => (
                "file-diff",
                include_bytes!("../../assets/icons/file-diff.svg"),
            ),
            Self::Copy => ("copy", include_bytes!("../../assets/icons/copy.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Cpu => ("cpu", include_bytes!("../../assets/icons/cpu.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Database => (
                "database",
                include_bytes!("../../assets/icons/database.svg"),
            ),
            Self::Delete => ("delete", include_bytes!("../../assets/icons/delete.svg")),
            Self::Disc => ("disc", include_bytes!("../../assets/icons/disc.svg")),
            Self::Edit => ("pencil", include_bytes!("../../assets/icons/pencil.svg")),
            Self::Ellipsis => (
                "ellipsis",
                include_bytes!("../../assets/icons/ellipsis.svg"),
            ),
            Self::Eraser => ("eraser", include_bytes!("../../assets/icons/eraser.svg")),
            Self::ExternalLink => (
                "external-link",
                include_bytes!("../../assets/icons/external-link.svg"),
            ),
            Self::Eye => ("eye", include_bytes!("../../assets/icons/eye.svg")),
            Self::EyeOff => ("eye-off", include_bytes!("../../assets/icons/eye-off.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Feather => ("feather", include_bytes!("../../assets/icons/feather.svg")),
            Self::FileArchive => (
                "file-archive",
                include_bytes!("../../assets/icons/file-archive.svg"),
            ),
            Self::FileCheck => (
                "file-check",
                include_bytes!("../../assets/icons/file-check.svg"),
            ),
            Self::FileCode => (
                "file-code",
                include_bytes!("../../assets/icons/file-code.svg"),
            ),
            Self::FileDown => (
                "file-down",
                include_bytes!("../../assets/icons/file-down.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::FileInput => (
                "file-input",
                include_bytes!("../../assets/icons/file-input.svg"),
            ),
            Self::FilePlus => (
                "file-plus-2",
                include_bytes!("../../assets/icons/file-plus-2.svg"),
            ),
            Self::Files => ("files", include_bytes!("../../assets/icons/files.svg")),
            Self::FileText => (
                "file-text",
                include_bytes!("../../assets/icons/file-text.svg"),
            ),
            Self::FileTypeDoc => (
                "file-type-doc",
                include_bytes!("../../assets/icons/file-type-doc.svg"),
            ),
            Self::FileTypePdf => (
                "file-type-pdf",
                include_bytes!("../../assets/icons/file-type-pdf.svg"),
            ),
            Self::FileUp => ("file-up", include_bytes!("../../assets/icons/file-up.svg")),
            Self::FingerprintPattern => (
                "fingerprint-pattern",
                include_bytes!("../../assets/icons/fingerprint-pattern.svg"),
            ),
            Self::FitWidth => (
                "move-horizontal",
                include_bytes!("../../assets/icons/move-horizontal.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::FlaskConical => (
                "flask-conical",
                include_bytes!("../../assets/icons/flask-conical.svg"),
            ),
            Self::Folder => ("folder", include_bytes!("../../assets/icons/folder.svg")),
            Self::FolderOpen => (
                "folder-open",
                include_bytes!("../../assets/icons/folder-open.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::FolderTree => (
                "folder-tree",
                include_bytes!("../../assets/icons/folder-tree.svg"),
            ),
            Self::FoldVertical => (
                "fold-vertical",
                include_bytes!("../../assets/icons/fold-vertical.svg"),
            ),
            Self::Funnel => ("funnel", include_bytes!("../../assets/icons/funnel.svg")),
            Self::GitCommit => (
                "git-commit-horizontal",
                include_bytes!("../../assets/icons/git-commit-horizontal.svg"),
            ),
            Self::GitMerge => (
                "git-merge",
                include_bytes!("../../assets/icons/git-merge.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::Globe => ("globe", include_bytes!("../../assets/icons/globe.svg")),
            Self::Grip => (
                "grip-vertical",
                include_bytes!("../../assets/icons/grip-vertical.svg"),
            ),
            Self::HardDriveDownload => (
                "hard-drive-download",
                include_bytes!("../../assets/icons/hard-drive-download.svg"),
            ),
            Self::HardDriveUpload => (
                "hard-drive-upload",
                include_bytes!("../../assets/icons/hard-drive-upload.svg"),
            ),
            Self::Hash => ("hash", include_bytes!("../../assets/icons/hash.svg")),
            Self::Heading => ("heading", include_bytes!("../../assets/icons/heading.svg")),
            Self::History => ("history", include_bytes!("../../assets/icons/history.svg")),
            Self::Image => ("image", include_bytes!("../../assets/icons/image.svg")),
            Self::Import => ("import", include_bytes!("../../assets/icons/import.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Inbox => ("inbox", include_bytes!("../../assets/icons/inbox.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Info => ("info", include_bytes!("../../assets/icons/info.svg")),
            Self::Italic => ("italic", include_bytes!("../../assets/icons/italic.svg")),
            Self::Keyboard => (
                "keyboard",
                include_bytes!("../../assets/icons/keyboard.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::KeyRound => (
                "key-round",
                include_bytes!("../../assets/icons/key-round.svg"),
            ),
            Self::Layers => ("layers", include_bytes!("../../assets/icons/layers.svg")),
            Self::LayoutTemplate => (
                "layout-template",
                include_bytes!("../../assets/icons/layout-template.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::Library => ("library", include_bytes!("../../assets/icons/library.svg")),
            Self::Link => ("link", include_bytes!("../../assets/icons/link.svg")),
            Self::List => ("list", include_bytes!("../../assets/icons/list.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::ListCollapse => (
                "list-collapse",
                include_bytes!("../../assets/icons/list-collapse.svg"),
            ),
            Self::ListOrdered => (
                "list-ordered",
                include_bytes!("../../assets/icons/list-ordered.svg"),
            ),
            Self::ListTodo => (
                "list-todo",
                include_bytes!("../../assets/icons/list-todo.svg"),
            ),
            Self::ListX => ("list-x", include_bytes!("../../assets/icons/list-x.svg")),
            Self::Lock => ("lock", include_bytes!("../../assets/icons/lock.svg")),
            Self::LockOpen => (
                "lock-open",
                include_bytes!("../../assets/icons/lock-open.svg"),
            ),
            Self::Menu => ("menu", include_bytes!("../../assets/icons/menu.svg")),
            Self::Merge => ("merge", include_bytes!("../../assets/icons/merge.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::MessageSquarePlus => (
                "message-square-plus",
                include_bytes!("../../assets/icons/message-square-plus.svg"),
            ),
            Self::Package => ("package", include_bytes!("../../assets/icons/package.svg")),
            Self::PackageOpen => (
                "package-open",
                include_bytes!("../../assets/icons/package-open.svg"),
            ),
            Self::Palette => ("palette", include_bytes!("../../assets/icons/palette.svg")),
            Self::PanelClose => (
                "panel-left-close",
                include_bytes!("../../assets/icons/panel-left-close.svg"),
            ),
            Self::PanelOpen => (
                "panel-left-open",
                include_bytes!("../../assets/icons/panel-left-open.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::PanelRightClose => (
                "panel-right-close",
                include_bytes!("../../assets/icons/panel-right-close.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::PanelRightOpen => (
                "panel-right-open",
                include_bytes!("../../assets/icons/panel-right-open.svg"),
            ),
            Self::Paperclip => (
                "paperclip",
                include_bytes!("../../assets/icons/paperclip.svg"),
            ),
            Self::PencilLine => (
                "pencil-line",
                include_bytes!("../../assets/icons/pencil-line.svg"),
            ),
            Self::Pilcrow => ("pilcrow", include_bytes!("../../assets/icons/pilcrow.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Play => ("play", include_bytes!("../../assets/icons/play.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::PlugZap => (
                "plug-zap",
                include_bytes!("../../assets/icons/plug-zap.svg"),
            ),
            Self::Plus => ("plus", include_bytes!("../../assets/icons/plus.svg")),
            Self::Power => ("power", include_bytes!("../../assets/icons/power.svg")),
            Self::PowerOff => (
                "power-off",
                include_bytes!("../../assets/icons/power-off.svg"),
            ),
            Self::Print => ("printer", include_bytes!("../../assets/icons/printer.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Puzzle => ("puzzle", include_bytes!("../../assets/icons/puzzle.svg")),
            Self::Quote => ("quote", include_bytes!("../../assets/icons/quote.svg")),
            Self::Redo => ("redo-2", include_bytes!("../../assets/icons/redo-2.svg")),
            Self::Refresh => (
                "refresh-cw",
                include_bytes!("../../assets/icons/refresh-cw.svg"),
            ),
            Self::RemoveFormatting => (
                "remove-formatting",
                include_bytes!("../../assets/icons/remove-formatting.svg"),
            ),
            Self::Replace => ("replace", include_bytes!("../../assets/icons/replace.svg")),
            Self::Reveal => (
                "folder-search",
                include_bytes!("../../assets/icons/folder-search.svg"),
            ),
            Self::RotateCcw => (
                "rotate-ccw",
                include_bytes!("../../assets/icons/rotate-ccw.svg"),
            ),
            Self::Rows => ("rows-3", include_bytes!("../../assets/icons/rows-3.svg")),
            Self::Save => ("save", include_bytes!("../../assets/icons/save.svg")),
            Self::ScanText => (
                "scan-text",
                include_bytes!("../../assets/icons/scan-text.svg"),
            ),
            Self::Search => ("search", include_bytes!("../../assets/icons/search.svg")),
            Self::SearchClear => (
                "search-x",
                include_bytes!("../../assets/icons/search-x.svg"),
            ),
            Self::Send => ("send", include_bytes!("../../assets/icons/send.svg")),
            #[cfg(feature = "ai-workbench")]
            Self::Server => ("server", include_bytes!("../../assets/icons/server.svg")),
            Self::Settings => (
                "settings",
                include_bytes!("../../assets/icons/settings.svg"),
            ),
            Self::Shield => ("shield", include_bytes!("../../assets/icons/shield.svg")),
            Self::ShieldCheck => (
                "shield-check",
                include_bytes!("../../assets/icons/shield-check.svg"),
            ),
            Self::Sigma => ("sigma", include_bytes!("../../assets/icons/sigma.svg")),
            Self::Sliders => (
                "settings-2",
                include_bytes!("../../assets/icons/settings-2.svg"),
            ),
            Self::SlidersHorizontal => (
                "sliders-horizontal",
                include_bytes!("../../assets/icons/sliders-horizontal.svg"),
            ),
            Self::Sparkles => (
                "sparkles",
                include_bytes!("../../assets/icons/sparkles.svg"),
            ),
            Self::SpellCheck => (
                "spell-check",
                include_bytes!("../../assets/icons/spell-check.svg"),
            ),
            Self::Square => ("square", include_bytes!("../../assets/icons/square.svg")),
            Self::SquareCheck => (
                "square-check-big",
                include_bytes!("../../assets/icons/square-check-big.svg"),
            ),
            Self::Stamp => ("stamp", include_bytes!("../../assets/icons/stamp.svg")),
            Self::Superscript => (
                "superscript",
                include_bytes!("../../assets/icons/superscript.svg"),
            ),
            Self::Table => ("table", include_bytes!("../../assets/icons/table.svg")),
            Self::TableCellsSplit => (
                "table-cells-split",
                include_bytes!("../../assets/icons/table-cells-split.svg"),
            ),
            Self::TableOfContents => (
                "table-of-contents",
                include_bytes!("../../assets/icons/table-of-contents.svg"),
            ),
            Self::Tag => ("tag", include_bytes!("../../assets/icons/tag.svg")),
            Self::TextQuote => (
                "text-quote",
                include_bytes!("../../assets/icons/text-quote.svg"),
            ),
            Self::TextSearch => (
                "text-search",
                include_bytes!("../../assets/icons/text-search.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::TextSelect => (
                "text-select",
                include_bytes!("../../assets/icons/text-select.svg"),
            ),
            Self::Trash => ("trash-2", include_bytes!("../../assets/icons/trash-2.svg")),
            Self::TriangleAlert => (
                "triangle-alert",
                include_bytes!("../../assets/icons/triangle-alert.svg"),
            ),
            Self::Type => ("type", include_bytes!("../../assets/icons/type.svg")),
            Self::Undo => ("undo-2", include_bytes!("../../assets/icons/undo-2.svg")),
            Self::UnfoldVertical => (
                "unfold-vertical",
                include_bytes!("../../assets/icons/unfold-vertical.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::Unlink => ("unlink", include_bytes!("../../assets/icons/unlink.svg")),
            Self::Usb => ("usb", include_bytes!("../../assets/icons/usb.svg")),
            Self::User => ("user", include_bytes!("../../assets/icons/user.svg")),
            Self::UserPlus => (
                "user-plus",
                include_bytes!("../../assets/icons/user-plus.svg"),
            ),
            #[cfg(feature = "ai-workbench")]
            Self::WandSparkles => (
                "wand-sparkles",
                include_bytes!("../../assets/icons/wand-sparkles.svg"),
            ),
            Self::WholeWord => (
                "whole-word",
                include_bytes!("../../assets/icons/whole-word.svg"),
            ),
            Self::Workflow => (
                "workflow",
                include_bytes!("../../assets/icons/workflow.svg"),
            ),
            Self::X => ("x", include_bytes!("../../assets/icons/x.svg")),
            Self::ZoomIn => ("zoom-in", include_bytes!("../../assets/icons/zoom-in.svg")),
            Self::ZoomOut => (
                "zoom-out",
                include_bytes!("../../assets/icons/zoom-out.svg"),
            ),
        }
    }

    pub(crate) fn image(self) -> egui::Image<'static> {
        self.image_sized(16.0)
    }

    /// 指定边长的图标。文件类型图标里嵌着 PDF/DOC 这样的字母，16 px 下笔画糊成一团，
    /// 这类图标单独放大几个像素。
    pub(crate) fn image_sized(self, size: f32) -> egui::Image<'static> {
        let (name, bytes) = self.source();
        egui::Image::from_bytes(format!("bytes://icon/{name}.svg"), bytes)
            .fit_to_exact_size(egui::vec2(size, size))
    }
}

/// 直角、细描边、不投影的平面外壳，配色仍由统一主题接口提供。MDEX 两套与
/// 「跟随 Omarchy」（Hyprland 默认是直角细线边框）用它。
pub(crate) fn square_chrome() -> bool {
    matches!(
        current().label,
        mdex::LABEL | mdex::DARK_LABEL | omarchy::LABEL
    )
}

pub(crate) fn chrome_radius(default: u8) -> CornerRadius {
    if smartisan::active() {
        return CornerRadius::same(default.min(4));
    }
    CornerRadius::same(if square_chrome() { 0 } else { default })
}

/// 标题栏使用单色品牌标识，颜色随界面主题变化。
pub(crate) fn brand_image(size: f32, tint: Color32) -> egui::Image<'static> {
    Icon::BrandMark.image_sized(size).tint(tint)
}

const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/app-icon/app-icon-256.png");

pub(crate) fn app_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(APP_ICON_PNG).expect("embedded app icon must be a valid PNG")
}

/// 平台的主快捷键文案：macOS 用 Command，其他平台用 Ctrl。
pub(crate) fn primary_shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

/// 为开发运行的裸二进制设置 Dock 图标。发布包也通过 ICNS 提供系统图标。
#[cfg(target_os = "macos")]
pub(crate) fn apply_macos_dock_icon() {
    use objc2::AnyThread as _;
    use objc2::ClassType as _;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{MainThreadMarker, NSData};

    // egui 的 update 在主线程执行；若嵌入到非标准宿主则安全地放弃 Dock 更新。
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(APP_ICON_PNG);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    let application = NSApplication::sharedApplication(main_thread);
    // SAFETY: 当前线程持有 MainThreadMarker，image 在调用期间有效。
    unsafe { application.setApplicationIconImage(Some(&image)) };
}

/// 安装 egui 的 SVG 解码器。重复调用安全，但应用启动时只需调用一次。
pub(crate) fn configure_icons(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);
}
