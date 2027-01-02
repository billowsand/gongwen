//! 起草页可搜索命令表与执行器（第四期）：让 Ctrl+K 快捷查找同时是「命令面板」。
//!
//! 每个命令在一张表里声明标题、分组、别名、图标与启用条件；索引、禁用原因展示
//! 和执行前复查共用这一份元数据。执行时不另写业务逻辑，全部调用功能区/右键菜单
//! 已经在用的 DraftPage 方法与 DraftAction 队列，保证权限门禁与撤销记录不分裂。

use super::Target;
use super::index::Entry;
use crate::app::{DraftAction, GongwenApp, VersionScope};
use crate::draft_page::{ExportKind, PreviewMode};
use crate::theme::Icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommandId {
    Save,
    Undo,
    Redo,
    CopyFullSystem,
    Bold,
    Emphasis,
    Heading1,
    HeadingBody,
    HeadingFocus,
    InsertTable,
    InsertNumberedTable,
    InsertCaption,
    InsertImage,
    ImportDocument,
    InsertReference,
    InsertFlowchart,
    InsertGanttChart,
    InsertPieChart,
    InsertBodyMarker,
    InsertAttachmentMarker,
    InsertAppendixMarker,
    InsertTocMarker,
    InsertTodo,
    CleanAll,
    Revalidate,
    #[cfg(feature = "ai-workbench")]
    AiReview,
    FindReplace,
    OpenReviewDrawer,
    ViewSource,
    ViewRendered,
    ViewSplit,
    ViewVersionDiff,
    ExportPdf,
    ExportWord,
    ExportMarkdown,
    PreviewPdf,
    Print,
    CommitVersion,
    ExportRedlinePdf,
    ExportRedlineWord,
    SendPackage,
    #[cfg(feature = "ai-workbench")]
    OpenLegacyWriting,
    OpenIssueLedger,
    ImportPackageGwx,
    NewFromFile,
    #[cfg(feature = "task-assistant")]
    NewWeeklyPlan,
    #[cfg(feature = "task-assistant")]
    NewRoadmapPlan,
    #[cfg(feature = "task-assistant")]
    ImportPlanExcel,
    #[cfg(feature = "task-assistant")]
    ExportCurrentPlanExcel,
}

pub(super) struct CommandSpec {
    pub id: CommandId,
    pub title: &'static str,
    pub group: &'static str,
    pub aliases: &'static str,
    pub icon: Icon,
    /// 需要至少有一篇打开的稿件（执行时若当前停在设置/词库页，会自动切回最近编辑的稿件标签）。
    pub needs_draft: bool,
    /// 需要当前稿件正文可写（非只读且不在 AI 工作区视图）。
    pub edit_body: bool,
}

macro_rules! spec {
    ($id:ident, $title:expr, $group:expr, $aliases:expr, $icon:expr, $draft:expr, $edit:expr) => {
        CommandSpec {
            id: CommandId::$id,
            title: $title,
            group: $group,
            aliases: $aliases,
            icon: $icon,
            needs_draft: $draft,
            edit_body: $edit,
        }
    };
}

pub(super) const COMMANDS: &[CommandSpec] = &[
    // 文件与版本
    spec!(
        Save,
        "保存稿件",
        "文件与版本",
        "save baocun 写库 入库",
        Icon::Save,
        true,
        false
    ),
    spec!(
        CommitVersion,
        "提交版本",
        "文件与版本",
        "commit tjbb 固化版本 新建版本",
        Icon::GitCommit,
        true,
        false
    ),
    spec!(
        NewFromFile,
        "从文件新建文档",
        "文件与版本",
        "import new 导入新建 打开文件",
        Icon::FileUp,
        false,
        false
    ),
    spec!(
        ImportPackageGwx,
        "导入稿件包（.gwx）",
        "文件与版本",
        "gwx zip daoru baoguo 导入包",
        Icon::PackageOpen,
        false,
        false
    ),
    // 编辑与撤销
    spec!(
        Undo,
        "撤销",
        "编辑",
        "undo chexiao 回退上一步",
        Icon::Undo,
        true,
        true
    ),
    spec!(
        Redo,
        "重做",
        "编辑",
        "redo chongzuo 恢复下一步",
        Icon::Redo,
        true,
        true
    ),
    spec!(
        CopyFullSystem,
        "复制全文到系统剪贴板",
        "编辑",
        "copy quanwen 拷贝全文 复制整篇",
        Icon::Copy,
        true,
        false
    ),
    spec!(
        Bold,
        "加粗选中文本",
        "编辑",
        "bold jiacu b 黑体着重",
        Icon::Bold,
        true,
        true
    ),
    spec!(
        Emphasis,
        "楷体强调选中文本",
        "编辑",
        "italic kaiti kt i 楷体斜体",
        Icon::Italic,
        true,
        true
    ),
    spec!(
        Heading1,
        "设为一级标题（##）",
        "编辑",
        "heading biaoti yiji bt 大标题",
        Icon::Heading,
        true,
        true
    ),
    spec!(
        HeadingBody,
        "当前段落降为正文",
        "编辑",
        "paragraph zhengwen zw 正文样式 去掉标题",
        Icon::RemoveFormatting,
        true,
        true
    ),
    spec!(
        HeadingFocus,
        "标题聚焦编辑",
        "编辑",
        "heading focus 集中改标题 调整节顺序",
        Icon::Heading,
        true,
        true
    ),
    // 插入
    spec!(
        InsertTable,
        "插入表格",
        "插入",
        "table biaoge bg 新建表格",
        Icon::Table,
        true,
        true
    ),
    spec!(
        InsertNumberedTable,
        "插入序号表格",
        "插入",
        "table 序号表 分组表 自动编号表",
        Icon::ListOrdered,
        true,
        true
    ),
    spec!(
        InsertCaption,
        "插入表题（表：）",
        "插入",
        "caption biaoti 表题 表格题名",
        Icon::Table,
        true,
        true
    ),
    spec!(
        InsertImage,
        "插入图片 / PDF 插图",
        "插入",
        "image picture tupian tp pdf插图 插图",
        Icon::Image,
        true,
        true
    ),
    spec!(
        ImportDocument,
        "导入文档到光标处",
        "插入",
        "word pdf 导入word 插入文档 daoru",
        Icon::FileUp,
        true,
        true
    ),
    spec!(
        InsertReference,
        "插入或核对公文引用",
        "插入",
        "引用 来文 文号引用 公文引用",
        Icon::FileText,
        true,
        false
    ),
    spec!(
        InsertFlowchart,
        "插入流程图模板（Mermaid）",
        "插入",
        "mermaid liuchengtu lct 流程图 框图",
        Icon::Workflow,
        true,
        true
    ),
    spec!(
        InsertGanttChart,
        "插入甘特图模板（Mermaid）",
        "插入",
        "mermaid 甘特图 gantt 进度图 横道图",
        Icon::ChartGantt,
        true,
        true
    ),
    spec!(
        InsertPieChart,
        "插入饼图模板（Mermaid）",
        "插入",
        "mermaid 饼图 bingtu bt 占比图",
        Icon::ChartPie,
        true,
        true
    ),
    spec!(
        InsertBodyMarker,
        "插入正文标记（<!-- [正文] -->）",
        "插入",
        "标记 区段 正文标记 正文区段 body marker biaoti",
        Icon::Pilcrow,
        true,
        true
    ),
    spec!(
        InsertAttachmentMarker,
        "插入附件标记（<!-- [附件] -->）",
        "插入",
        "标记 区段 附件标记 附件区段 attachment fujian",
        Icon::Paperclip,
        true,
        true
    ),
    spec!(
        InsertAppendixMarker,
        "插入附录标记（<!-- [附录] -->）",
        "插入",
        "标记 区段 附录标记 附录区段 appendix fulu",
        Icon::FileText,
        true,
        true
    ),
    spec!(
        InsertTocMarker,
        "插入目录标记（<!-- [目录] -->）",
        "插入",
        "目录 目录页 目次 目录标记 markdown toc mulu",
        Icon::TableOfContents,
        true,
        true
    ),
    spec!(
        InsertTodo,
        "插入待核实占位【待核实：】",
        "插入",
        "待核实 占位 placeholder 待补 缺口",
        Icon::TriangleAlert,
        true,
        true
    ),
    // 清洗与审校
    spec!(
        CleanAll,
        "一键规范清洗正文",
        "清洗",
        "清洗 一键规范 格式化正文 规范markdown qygf",
        Icon::BrushCleaning,
        true,
        true
    ),
    spec!(
        Revalidate,
        "重新执行规则校验",
        "审校",
        "校验 重新检查 规则校验 jiaoyan",
        Icon::Refresh,
        true,
        false
    ),
    #[cfg(feature = "ai-workbench")]
    spec!(
        AiReview,
        "AI 文字复核",
        "审校",
        "复核 语病检查 AI校对 wenzi fuhe",
        Icon::Sparkles,
        true,
        true
    ),
    spec!(
        FindReplace,
        "打开查找与替换",
        "审校",
        "find replace 搜索正文 替换 查找",
        Icon::Replace,
        true,
        false
    ),
    spec!(
        OpenReviewDrawer,
        "打开审校提示抽屉",
        "审校",
        "审校提示 修订建议 错误清单 tishi",
        Icon::SquareCheck,
        true,
        false
    ),
    // 视图
    spec!(
        ViewSource,
        "切换到 Markdown 源码视图",
        "视图",
        "源码 markdown 编辑视图 markdown",
        Icon::Code,
        true,
        false
    ),
    spec!(
        ViewRendered,
        "切换到公文预览视图",
        "视图",
        "预览 公文预览 排版预览 yulan",
        Icon::Eye,
        true,
        false
    ),
    spec!(
        ViewSplit,
        "切换到 Markdown 对照视图",
        "视图",
        "分栏 对照 左右对照 duizhao",
        Icon::Columns2,
        true,
        false
    ),
    spec!(
        ViewVersionDiff,
        "打开版本对照与历史时间轴",
        "视图",
        "版本对照 历史版本 时间轴 banben",
        Icon::History,
        true,
        false
    ),
    // 输出
    spec!(
        ExportPdf,
        "导出 PDF 并打开",
        "输出",
        "pdf 导出pdf dc pdf",
        Icon::FileTypePdf,
        true,
        false
    ),
    spec!(
        ExportWord,
        "导出 Word 并打开",
        "输出",
        "word docx 导出word 导出文档",
        Icon::FileTypeDoc,
        true,
        false
    ),
    spec!(
        ExportMarkdown,
        "导出 Markdown 源码包",
        "输出",
        "markdown 源码包 md zip 源码",
        Icon::FileCode,
        true,
        false
    ),
    spec!(
        PreviewPdf,
        "PDF 分页预览（不落盘）",
        "输出",
        "分页预览 pdf预览 看分页 yulan",
        Icon::Eye,
        true,
        false
    ),
    spec!(
        Print,
        "打印当前稿件",
        "输出",
        "print dayin 打印 打印机",
        Icon::Print,
        true,
        false
    ),
    spec!(
        ExportRedlinePdf,
        "导出花脸稿 PDF",
        "输出",
        "花脸稿 修订对照 redline 红线稿",
        Icon::FileTypePdf,
        true,
        false
    ),
    spec!(
        ExportRedlineWord,
        "导出花脸稿 Word",
        "输出",
        "花脸稿 word 修订对照 红线稿",
        Icon::FileTypeDoc,
        true,
        false
    ),
    spec!(
        SendPackage,
        "打开送批材料面板",
        "输出",
        "送批材料 随行件 呈批附件",
        Icon::Package,
        true,
        false
    ),
    #[cfg(feature = "ai-workbench")]
    spec!(
        OpenLegacyWriting,
        "旧分阶段写作（历史）…",
        "输出",
        "旧分阶段写作 历史 ai写作 旧任务",
        Icon::History,
        true,
        false
    ),
    spec!(
        OpenIssueLedger,
        "打开本篇发文登记簿",
        "输出",
        "发文登记簿 文号台账 取号登记",
        Icon::ListOrdered,
        true,
        false
    ),
    #[cfg(feature = "task-assistant")]
    spec!(
        NewWeeklyPlan,
        "新建周工作计划",
        "工作计划",
        "新建周计划 周工作 周台账 新计划 weekly new",
        Icon::Plus,
        false,
        false
    ),
    #[cfg(feature = "task-assistant")]
    spec!(
        NewRoadmapPlan,
        "新建路线图",
        "工作计划",
        "新建年度路线图 年度路线图 路线图 路线 roadmap new",
        Icon::Plus,
        false,
        false
    ),
    #[cfg(feature = "task-assistant")]
    spec!(
        ImportPlanExcel,
        "导入工作计划 Excel",
        "工作计划",
        "导入excel 导入表格 xlsx 导入周计划 导入路线图 excel daoru",
        Icon::Import,
        false,
        false
    ),
    #[cfg(feature = "task-assistant")]
    spec!(
        ExportCurrentPlanExcel,
        "导出当前计划 Excel",
        "工作计划",
        "导出excel 导出表格 xlsx 导出周计划 导出路线图 export",
        Icon::FileDown,
        false,
        false
    ),
];

impl CommandId {
    pub(super) fn spec(self) -> &'static CommandSpec {
        COMMANDS
            .iter()
            .find(|spec| spec.id == self)
            .unwrap_or(&COMMANDS[0])
    }

    pub(super) fn icon(self) -> Icon {
        self.spec().icon
    }
}

/// 目标稿件在 docs 中的下标：与 ensure_draft_active 切回的标签严格一致，
/// 保证 availability 检查的那篇稿件就是 run 实际作用的那篇。
fn target_doc_index(app: &GongwenApp) -> Option<usize> {
    if app.docs.is_empty() {
        None
    } else if app.active_doc < app.docs.len() {
        Some(app.active_doc)
    } else {
        // 下标越界的兜底：退回第一篇，与 active_doc_ref().or_else(|| docs.first()) 一致。
        Some(0)
    }
}

/// 可用性复查（打开浮层生成索引时用一次，浮层绘制时每帧同步，点击/回车执行前再复查一次）。
/// 返回静态原因字符串：不分配内存，方便在每次打开索引时安全调用。
pub(super) fn availability(id: CommandId, app: &GongwenApp) -> Result<(), &'static str> {
    let spec = id.spec();
    if spec.needs_draft && app.docs.is_empty() {
        return Err("当前没有打开的稿件，请先新建或打开一篇稿件。");
    }
    // 当前停在设置/词库等非稿件页时，命令执行会切回最近编辑的稿件标签（active_doc）。
    let target_doc = target_doc_index(app).map(|idx| &app.docs[idx]);
    if spec.edit_body {
        let Some(doc) = target_doc else {
            return Err("当前没有可编辑的稿件。");
        };
        if !doc.can_edit_body() {
            return Err("目标稿件已发布/归档只读，或正在查看 AI 工作区，不能修改正文。");
        }
    }
    // 保存与顶栏/文件菜单 can_save 口径一致（!read_only()）；AI 工作区视图仍允许入库。
    if id == CommandId::Save
        && let Some(doc) = target_doc
        && doc.read_only()
    {
        return Err("已发布或归档稿件只读，不能保存修改；请先退回草稿。");
    }
    if matches!(
        id,
        CommandId::CommitVersion | CommandId::ExportRedlinePdf | CommandId::ExportRedlineWord
    ) && target_doc.and_then(|d| d.manuscript_id).is_none()
    {
        return Err("请先保存稿件到稿件库（Ctrl+S），再执行此操作。");
    }
    // 提交版本另与文件菜单 can_commit 一致：已发布/归档稿先退回草稿才能提交新版本。
    if id == CommandId::CommitVersion
        && let Some(doc) = target_doc
        && doc.read_only()
    {
        return Err("已发布或归档稿件为只读，请先退回草稿后再提交版本");
    }
    // 导出 / PDF 分页预览 / 打印与功能区 ready_export（正文非空且未在忙）对齐。
    if matches!(
        id,
        CommandId::ExportPdf
            | CommandId::ExportWord
            | CommandId::ExportMarkdown
            | CommandId::PreviewPdf
            | CommandId::Print
    ) && let Some(doc) = target_doc
    {
        if doc.busy {
            return Err("当前稿件有任务正在运行，请稍后再试。");
        }
        if doc.generated_markdown.trim().is_empty() {
            return Err("正文为空，请先生成草稿或输入正文后再导出或预览。");
        }
    }
    if id == CommandId::Print && !crate::print::printing_available_cached() {
        return Err("未检测到打印服务（CUPS），请导出 PDF 后打印。");
    }
    if id == CommandId::HeadingFocus
        && let Some(doc) = target_doc
        && !matches!(doc.preview_mode, PreviewMode::Source | PreviewMode::Split)
    {
        return Err("标题聚焦编辑只在 Markdown 源码或对照视图下可用");
    }
    if id == CommandId::SendPackage
        && let Some(doc) = target_doc
    {
        if !crate::manuscript::send_package::is_owner_kind(doc.draft.kind) {
            return Err("送批材料只对可挂随行件的呈批文种开放。");
        }
        if doc.manuscript_id.is_none() {
            return Err("请先保存到稿件库后再打开送批材料");
        }
    }
    #[cfg(feature = "ai-workbench")]
    if id == CommandId::AiReview {
        if !app.config.revise_model.enabled {
            return Err("文字复核小模型未启用：请到「AI 管理 → 文字复核」开启并配置模型。");
        }
        if let Some(doc) = target_doc {
            if doc.busy {
                return Err("当前稿件有任务正在运行，请稍后再试。");
            }
            if doc.generated_markdown.trim().is_empty() {
                return Err("正文为空，没有可复核的内容。");
            }
        }
    }
    if id == CommandId::InsertTocMarker
        && let Some(doc) = target_doc
        && !doc.draft.kind.is_research()
    {
        return Err("目录标记只用于研究报告。");
    }
    if id == CommandId::Revalidate
        && let Some(doc) = target_doc
        && doc.generated_markdown.trim().is_empty()
    {
        return Err("正文为空，没有可校验的内容。");
    }
    #[cfg(feature = "task-assistant")]
    match id {
        CommandId::NewWeeklyPlan | CommandId::NewRoadmapPlan => {
            if app.work_plan_store.is_none() {
                return Err("工作计划数据库不可用。");
            }
        }
        CommandId::ImportPlanExcel => {
            if app.work_plan_store.is_none() {
                return Err("工作计划数据库不可用。");
            }
            if app.work_plan_ui.import_busy {
                return Err("已有 Excel 导入任务正在执行，请稍后再试。");
            }
        }
        CommandId::ExportCurrentPlanExcel => {
            if !matches!(
                app.tabs.get(app.active_tab),
                Some(crate::app::TabRef::Plan(_))
            ) {
                return Err("请先打开一份工作计划标签页，再导出当前计划。");
            }
            if app.work_plan_store.is_none() {
                return Err("工作计划数据库不可用。");
            }
        }
        _ => {}
    }
    if id == CommandId::CopyFullSystem
        && let Some(doc) = target_doc
        && doc.generated_markdown.trim().is_empty()
    {
        return Err("当前稿件正文为空，没有可复制的内容。");
    }
    #[cfg(feature = "ai-workbench")]
    if id == CommandId::OpenLegacyWriting
        && let Some(doc) = target_doc
        && !doc.writing.has_history()
    {
        return Err("当前稿件没有旧分阶段写作历史。");
    }
    Ok(())
}

fn command_enabled_and_subtitle(id: CommandId, app: &GongwenApp) -> (bool, String) {
    match availability(id, app) {
        Ok(()) => (true, format!("命令 · {}", id.spec().group)),
        Err(reason) => (false, format!("命令 · 不可用：{reason}")),
    }
}

/// 生成塞进快捷查找索引的命令条目（badge 固定为「命令」，禁用的在副标题写明原因）。
pub(super) fn command_entries(app: &GongwenApp) -> Vec<Entry> {
    COMMANDS
        .iter()
        .map(|spec| {
            let (enabled, subtitle) = command_enabled_and_subtitle(spec.id, app);
            Entry::new(
                spec.title.to_string(),
                subtitle,
                spec.aliases,
                Target::Command(spec.id),
            )
            .with_badge("命令")
            .with_enabled(enabled)
        })
        .collect()
}

/// 浮层开着期间每帧按当前应用状态刷新命令条目的 enabled 与副标题，避免初始快照过期。
pub(super) fn refresh_command_availability(app: &GongwenApp, entries: &mut [Entry]) {
    for entry in entries {
        let Target::Command(id) = entry.target else {
            continue;
        };
        let (enabled, subtitle) = command_enabled_and_subtitle(id, app);
        entry.enabled = enabled;
        entry.subtitle = subtitle;
    }
}

/// 执行命令：先过可用性复查，再确保目标稿件标签在前台，最后走功能区同一条代码路径。
pub(super) fn run(app: &mut GongwenApp, id: CommandId, ctx: &egui::Context) {
    if let Err(reason) = availability(id, app) {
        app.status = reason.to_string();
        return;
    }
    if id.spec().needs_draft && !ensure_draft_active(app) {
        app.status = "没有可切换到的稿件标签，请先打开一篇稿件。".into();
        return;
    }

    match id {
        CommandId::Save => app.save_to_manuscript_library_with_ctx(ctx),
        CommandId::Undo => app.draft_page().editor_undo_redo(ctx, true),
        CommandId::Redo => app.draft_page().editor_undo_redo(ctx, false),
        CommandId::CopyFullSystem => {
            // 复制不是编辑正文，保留旧版开始栏对只读稿与 AI 工作区视图的支持。
            let text = app.draft_page().doc.generated_markdown.clone();
            crate::app::clipboard::request_system_copy(ctx, text);
            app.status = "已请求复制全文到系统剪贴板，请按提示确认外发风险。".into();
        }
        CommandId::Bold => app.draft_page().toggle_bold(ctx),
        CommandId::Emphasis => app.draft_page().toggle_emphasis(ctx),
        CommandId::Heading1 => app.draft_page().apply_heading(ctx, 2, "一级标题"),
        CommandId::HeadingBody => app.draft_page().apply_heading(ctx, 0, "正文"),
        CommandId::HeadingFocus => app.draft_page().open_heading_focus(ctx),
        CommandId::InsertTable => {
            let (rows, cols) = app.draft_page().doc.table_size;
            app.draft_page().insert_table(ctx, rows, cols);
        }
        CommandId::InsertNumberedTable => {
            let cols = app.draft_page().doc.table_size.1;
            app.draft_page().insert_numbered_table(ctx, cols);
        }
        CommandId::InsertCaption => app.draft_page().insert_table_caption(ctx),
        CommandId::InsertImage => {
            let key = app.draft_page().doc.key;
            app.draft_actions.push(DraftAction::InsertImages { key });
        }
        CommandId::ImportDocument => {
            let key = app.draft_page().doc.key;
            app.draft_actions.push(DraftAction::ImportDocument { key });
        }
        CommandId::InsertReference => app.draft_page().open_reference_picker(ctx),
        CommandId::InsertFlowchart => insert_diagram_by_index(app, ctx, 0),
        CommandId::InsertGanttChart => insert_diagram_by_index(app, ctx, 2),
        CommandId::InsertPieChart => insert_diagram_by_index(app, ctx, 3),
        CommandId::InsertBodyMarker => {
            app.draft_page()
                .insert_section_marker(ctx, "<!-- [正文] -->", "正文标记");
        }
        CommandId::InsertAttachmentMarker => {
            app.draft_page()
                .insert_section_marker(ctx, "<!-- [附件] -->", "附件标记");
        }
        CommandId::InsertAppendixMarker => {
            app.draft_page()
                .insert_section_marker(ctx, "<!-- [附录] -->", "附录标记");
        }
        CommandId::InsertTocMarker => {
            app.draft_page()
                .insert_section_marker(ctx, "<!-- [目录] -->", "目录标记");
        }
        CommandId::InsertTodo => {
            app.draft_page()
                .insert_inline(ctx, "【待核实：】", "】".len(), "待核实占位")
        }
        CommandId::CleanAll => app.draft_page().run_clean_all_command(ctx),
        CommandId::Revalidate => {
            {
                let mut page = app.draft_page();
                page.revalidate();
                if !page.doc.warnings.is_empty() || !page.doc.revisions.is_empty() {
                    page.open_result_drawer();
                }
            }
            app.status = "已重新执行规则校验。".into();
        }
        #[cfg(feature = "ai-workbench")]
        CommandId::AiReview => app.draft_page().start_model_review(),
        CommandId::FindReplace => {
            let doc = app.doc_mut();
            doc.markdown_find.open = true;
            doc.markdown_find.focus_query = true;
        }
        CommandId::OpenReviewDrawer => {
            app.draft_page().open_result_drawer();
        }
        #[cfg(feature = "ai-workbench")]
        CommandId::OpenLegacyWriting => {
            app.draft_page().open_legacy_writing();
        }
        CommandId::ViewSource => app.draft_page().switch_preview_mode(PreviewMode::Source),
        CommandId::ViewRendered => app.draft_page().switch_preview_mode(PreviewMode::Rendered),
        CommandId::ViewSplit => app.draft_page().switch_preview_mode(PreviewMode::Split),
        CommandId::ViewVersionDiff => {
            app.draft_page()
                .switch_preview_mode(PreviewMode::VersionDiff);
            app.draft_page().doc.draft_diff.timeline.expanded = true;
        }
        CommandId::ExportPdf => app.draft_page().start_export_and_open(ExportKind::Pdf),
        CommandId::ExportWord => app.draft_page().start_export_and_open(ExportKind::Word),
        CommandId::ExportMarkdown => {
            app.draft_page()
                .start_export_with(crate::models::ExportSelection {
                    markdown: true,
                    docx: false,
                    pdf: false,
                    ..Default::default()
                });
        }
        CommandId::PreviewPdf => {
            let key = app.draft_page().doc.key;
            app.draft_actions.push(DraftAction::PreviewPdf(key));
        }
        CommandId::Print => app.draft_page().start_export_for_print(),
        CommandId::CommitVersion => {
            let mid = app.draft_page().doc.manuscript_id;
            if let Some(id) = mid {
                app.draft_actions
                    .push(DraftAction::OpenVersionCommit(VersionScope::Manuscript(id)));
            } else {
                app.status = "请先保存稿件到稿件库（Ctrl+S），再执行此操作。".into();
            }
        }
        CommandId::ExportRedlinePdf => app.draft_page().export_redline_for_version(
            None,
            crate::redline::RedlineFormats {
                pdf: true,
                docx: false,
            },
            false,
        ),
        CommandId::ExportRedlineWord => app.draft_page().export_redline_for_version(
            None,
            crate::redline::RedlineFormats {
                pdf: false,
                docx: true,
            },
            false,
        ),
        CommandId::SendPackage => {
            let doc = &app.docs[app.active_doc];
            let mid = doc.manuscript_id;
            let owner_kind = crate::manuscript::send_package::is_owner_kind(doc.draft.kind);
            if let Some(id) = mid.filter(|_| owner_kind) {
                app.draft_actions.push(DraftAction::OpenSendPackage(id));
            } else if mid.is_none() {
                app.status = "请先保存到稿件库后再打开送批材料。".into();
            } else {
                app.status = "送批材料只对可挂随行件的呈批文种开放。".into();
            }
        }
        CommandId::OpenIssueLedger => {
            app.draft_actions.push(DraftAction::OpenIssueLedger);
        }
        CommandId::ImportPackageGwx => app.start_import_manuscript(),
        CommandId::NewFromFile => app.new_manuscript_from_document(ctx),
        #[cfg(feature = "task-assistant")]
        CommandId::NewWeeklyPlan => app.create_plan_and_open(crate::work_plan::DocKind::Weekly),
        #[cfg(feature = "task-assistant")]
        CommandId::NewRoadmapPlan => app.create_plan_and_open(crate::work_plan::DocKind::Roadmap),
        #[cfg(feature = "task-assistant")]
        CommandId::ImportPlanExcel => {
            app.work_plan_ui.request_import_target_ms = None;
            app.work_plan_ui.request_import = true;
        }
        #[cfg(feature = "task-assistant")]
        CommandId::ExportCurrentPlanExcel => {
            if let Some(crate::app::TabRef::Plan(id)) = app.tabs.get(app.active_tab).copied() {
                app.export_plan_excel_for_tab(id, ctx);
            }
        }
    }
}

fn insert_diagram_by_index(app: &mut GongwenApp, ctx: &egui::Context, index: usize) {
    if let Some((_, _, source, caption)) = crate::draft_page::DIAGRAM_TEMPLATES.get(index) {
        app.draft_page()
            .insert_diagram_template(ctx, source, caption);
    }
}

/// 确保 availability 检查的目标稿件处于前台活动标签，返回是否已就位。
/// 即使当前标签显示的是别的稿件，或停在设置页，也切到 target_doc_index 那一篇，
/// 保证随后的 draft_page()/doc() 操作的正是 availability 检查过的文档。
fn ensure_draft_active(app: &mut GongwenApp) -> bool {
    let Some(idx) = target_doc_index(app) else {
        return false;
    };
    if app.showing_doc() && app.active_doc == idx {
        return true;
    }
    let key = app.docs[idx].key;
    if let Some(tab_pos) = app
        .tabs
        .iter()
        .position(|tab| matches!(tab, crate::app::TabRef::Doc(k) if *k == key))
    {
        app.activate_tab(tab_pos);
    } else {
        app.activate_doc(idx);
    }
    app.showing_doc() && app.active_doc == idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::NavPage;
    use crate::models::TemplateKind;

    #[test]
    fn command_titles_unique_and_index_matches_keywords_and_pinyin() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].draft.kind = TemplateKind::OfficialLetter;
        app.docs[0].manuscript_id = Some(1);
        app.docs[0].record_status = crate::models::ManuscriptStatus::Draft;
        let entries = command_entries(&app);
        assert!(entries.len() >= 30, "命令面板应收录一批常用命令");
        let mut titles = std::collections::HashSet::new();
        for entry in &entries {
            assert_eq!(entry.badge, Some("命令"));
            assert!(
                titles.insert(entry.title.clone()),
                "命令标题重复：{}",
                entry.title
            );
            assert!(matches!(entry.target, Target::Command(_)));
        }

        let mut matcher = nucleo_matcher::Matcher::new(nucleo_matcher::Config::DEFAULT);
        // 中文别名命中：「花脸稿」应排到含「花脸稿」的命令
        let ranked = super::super::index::rank(&entries, "花脸稿", &mut matcher);
        assert!(ranked.len() >= 2);
        let first_title = &entries[ranked[0]].title;
        assert!(
            first_title.contains("花脸稿"),
            "搜「花脸稿」首条应命中花脸稿命令：{first_title}"
        );

        // 拼音首字母命中：「yjg f」或「yjgh」一键规范（先确认简称本身可拼出 yjgf）
        let ranked_clean = super::super::index::rank(&entries, "yjgh", &mut matcher);
        assert!(
            ranked_clean
                .iter()
                .any(|&i| matches!(entries[i].target, Target::Command(CommandId::CleanAll))),
            "拼音首字母 yjgh 应能找到「一键规范清洗正文」"
        );
    }

    #[test]
    fn read_only_availability_blocks_edit_commands_but_allows_view_and_export() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].manuscript_id = Some(9);
        app.docs[0].record_status = crate::models::ManuscriptStatus::Published;
        app.docs[0].generated_markdown = "正文内容。".to_string();
        assert!(availability(CommandId::Bold, &app).is_err());
        assert!(availability(CommandId::CleanAll, &app).is_err());
        assert!(availability(CommandId::Save, &app).is_err());
        assert!(availability(CommandId::CommitVersion, &app).is_err());
        assert!(availability(CommandId::Revalidate, &app).is_ok());
        assert!(availability(CommandId::ExportPdf, &app).is_ok());
        assert!(availability(CommandId::InsertReference, &app).is_ok());
        let entries = command_entries(&app);
        let bold_entry = entries
            .iter()
            .find(|e| matches!(e.target, Target::Command(CommandId::Bold)))
            .unwrap();
        assert!(!bold_entry.enabled);
        assert!(
            bold_entry.subtitle.contains("不可用"),
            "禁用命令副标题写原因：{}",
            bold_entry.subtitle
        );
        let pdf_entry = entries
            .iter()
            .find(|e| matches!(e.target, Target::Command(CommandId::ExportPdf)))
            .unwrap();
        assert!(pdf_entry.enabled);

        // 即使绕过入口直接调用 run，执行层复查也挡住且正文不变
        let before = app.docs[0].generated_markdown.clone();
        let ctx = eframe::egui::Context::default();
        run(&mut app, CommandId::Bold, &ctx);
        assert_eq!(app.docs[0].generated_markdown, before);
        assert!(app.status.contains("只读") || app.status.contains("不能"));
    }

    #[test]
    fn command_insert_table_then_undo_round_trips_body() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].manuscript_id = None;
        app.docs[0].record_status = crate::models::ManuscriptStatus::Draft;
        app.docs[0].generated_markdown = "普通正文。".to_string();
        let original = app.docs[0].generated_markdown.clone();
        let ctx = eframe::egui::Context::default();

        run(&mut app, CommandId::InsertTable, &ctx);
        assert_ne!(app.docs[0].generated_markdown, original);
        assert!(app.docs[0].generated_markdown.contains("---"));

        run(&mut app, CommandId::Undo, &ctx);
        assert_eq!(
            app.docs[0].generated_markdown, original,
            "命令插入表格后通过命令撤销应恢复原文"
        );
    }

    #[test]
    fn non_draft_page_command_switches_back_to_draft_or_reports_missing() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].manuscript_id = None;
        app.docs[0].record_status = crate::models::ManuscriptStatus::Draft;
        app.docs[0].generated_markdown = "原文。".to_string();
        // 切到设置页标签（模拟用户不在稿件页打开 Ctrl+K）
        app.open_page(NavPage::Settings);
        let ctx = eframe::egui::Context::default();
        run(&mut app, CommandId::InsertTable, &ctx);
        assert!(app.showing_doc(), "执行需要稿件的命令应切回稿件标签");
        assert!(
            app.docs[0].generated_markdown.contains("|"),
            "正文已插入表格"
        );

        // 完全没有稿件时给清晰提示且不崩
        app.docs.clear();
        app.tabs
            .retain(|t| !matches!(t, crate::app::TabRef::Doc(_)));
        run(&mut app, CommandId::Bold, &ctx);
        assert!(app.status.contains("没有打开的稿件"));
    }

    #[test]
    fn open_quick_find_indexes_commands_for_fuzzy_search() {
        let mut app = crate::app::management_samples::fixture();
        app.open_quick_find();
        let state = app.quick_find.as_mut().expect("快捷查找浮层已打开");
        assert!(
            state
                .entries
                .iter()
                .any(|e| matches!(e.target, Target::Command(_))),
            "快捷查找基础索引里应包含命令条目"
        );
        state.query = "导出pdf".into();
        state.refresh_results();
        assert!(
            state.results.iter().any(|&idx| matches!(
                state.entries[idx].target,
                Target::Command(CommandId::ExportPdf)
            )),
            "输入「导出pdf」应能搜到导出 PDF 命令"
        );
    }

    #[test]
    fn disabled_command_enter_keeps_palette_open_and_shows_reason() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].manuscript_id = Some(9);
        app.docs[0].record_status = crate::models::ManuscriptStatus::Published;
        let before = app.docs[0].generated_markdown.clone();
        app.open_quick_find();
        let ctx = eframe::egui::Context::default();
        crate::theme::configure_icons(&ctx);
        crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());

        let base_input = |events: Vec<eframe::egui::Event>| eframe::egui::RawInput {
            screen_rect: Some(eframe::egui::Rect::from_min_size(
                eframe::egui::Pos2::ZERO,
                eframe::egui::vec2(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        // 预热帧让弹层与检索框渲染出来并拿到焦点
        crate::test_support::run_ui(&ctx, base_input(vec![]), |_| app.quick_find_window(&ctx));
        ctx.memory_mut(|m| m.request_focus(super::super::ui::search_id()));
        crate::test_support::run_ui(&ctx, base_input(vec![]), |_| app.quick_find_window(&ctx));

        {
            let state = app.quick_find.as_mut().unwrap();
            state.query = "加粗选中文本".to_string();
            state.ranked_query.clear();
            state.refresh_results();
            let pos = state
                .results
                .iter()
                .position(|&idx| {
                    matches!(state.entries[idx].target, Target::Command(CommandId::Bold))
                })
                .expect("只读时「加粗选中文本」命令仍出现在结果里（置灰展示）");
            state.selected = pos;
        }

        let enter = eframe::egui::Event::Key {
            key: eframe::egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: eframe::egui::Modifiers::NONE,
        };
        crate::test_support::run_ui(&ctx, base_input(vec![enter]), |_| {
            app.quick_find_window(&ctx)
        });

        assert!(
            app.quick_find.is_some(),
            "对禁用命令按回车不应关闭浮层（这样用户能看到不可用原因）"
        );
        let state = app.quick_find.as_ref().unwrap();
        let notice = state.command_notice.as_deref().unwrap_or("");
        assert!(
            notice.contains("不能修改正文") || notice.contains("只读"),
            "浮层内应显示禁用原因：{notice}"
        );
        assert!(
            state.warning.is_none(),
            "命令不可用原因不能写进初始加载警告 warning：{:?}",
            state.warning
        );
        assert_eq!(app.docs[0].generated_markdown, before, "正文未被改动");
    }

    #[test]
    fn commit_version_blocked_for_published_and_archived_read_only_docs() {
        use crate::models::ManuscriptStatus;
        let ctx = eframe::egui::Context::default();
        crate::theme::configure_icons(&ctx);
        crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
        let base_input = |events: Vec<eframe::egui::Event>| eframe::egui::RawInput {
            screen_rect: Some(eframe::egui::Rect::from_min_size(
                eframe::egui::Pos2::ZERO,
                eframe::egui::vec2(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        };

        for status in [ManuscriptStatus::Published, ManuscriptStatus::Archived] {
            let mut app = crate::app::management_samples::fixture();
            app.docs[0].manuscript_id = Some(9);
            app.docs[0].record_status = status;
            app.docs[0].generated_markdown = "已发布正文".to_string();

            let reason = availability(CommandId::CommitVersion, &app)
                .expect_err("已发布/归档稿不可用提交版本");
            assert!(
                reason.contains("只读") && reason.contains("退回草稿"),
                "{reason}"
            );
            let entries = command_entries(&app);
            let entry = entries
                .iter()
                .find(|e| matches!(e.target, Target::Command(CommandId::CommitVersion)))
                .unwrap();
            assert!(!entry.enabled);
            assert!(entry.subtitle.contains("不可用") && entry.subtitle.contains("只读"));

            // 直接 run：不推 OpenVersionCommit 动作、不弹提交版本窗口。
            run(&mut app, CommandId::CommitVersion, &ctx);
            assert!(
                !app.draft_actions
                    .iter()
                    .any(|a| matches!(a, DraftAction::OpenVersionCommit(_))),
                "只读稿不得推 OpenVersionCommit"
            );
            assert!(app.version_commit.is_none(), "只读稿不得弹出提交版本窗口");
            assert!(app.status.contains("只读") || app.status.contains("退回草稿"));

            // 命令面板按回车：浮层不关、给原因，也不推动作、不弹窗。
            app.open_quick_find();
            crate::test_support::run_ui(&ctx, base_input(vec![]), |_| app.quick_find_window(&ctx));
            ctx.memory_mut(|m| m.request_focus(super::super::ui::search_id()));
            crate::test_support::run_ui(&ctx, base_input(vec![]), |_| app.quick_find_window(&ctx));
            {
                let state = app.quick_find.as_mut().unwrap();
                state.query = "提交版本".to_string();
                state.content_query = "提交版本".to_string();
                state.ranked_query.clear();
                state.refresh_results();
                let pos = state
                    .results
                    .iter()
                    .position(|&idx| {
                        matches!(
                            state.entries[idx].target,
                            Target::Command(CommandId::CommitVersion)
                        )
                    })
                    .expect("只读时提交版本仍作为置灰命令出现在结果里");
                state.selected = pos;
            }
            let enter = eframe::egui::Event::Key {
                key: eframe::egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: eframe::egui::Modifiers::NONE,
            };
            crate::test_support::run_ui(&ctx, base_input(vec![enter]), |_| {
                app.quick_find_window(&ctx)
            });
            assert!(app.quick_find.is_some(), "只读提交版本回车后浮层保持打开");
            assert!(
                app.quick_find
                    .as_ref()
                    .and_then(|s| s.command_notice.as_deref())
                    .is_some_and(|n| n.contains("只读") || n.contains("退回草稿"))
            );
            assert!(
                !app.draft_actions
                    .iter()
                    .any(|a| matches!(a, DraftAction::OpenVersionCommit(_)))
            );
            assert!(app.version_commit.is_none());
        }

        // 正向对照：草稿且已入库时可以提交版本。
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].manuscript_id = Some(9);
        app.docs[0].record_status = ManuscriptStatus::Draft;
        assert!(availability(CommandId::CommitVersion, &app).is_ok());
        run(&mut app, CommandId::CommitVersion, &ctx);
        assert!(app.draft_actions.iter().any(|a| matches!(
            a,
            DraftAction::OpenVersionCommit(VersionScope::Manuscript(9))
        )));
    }

    #[test]
    fn save_command_availability_and_target_doc_consistency() {
        use crate::models::ManuscriptStatus;
        let ctx = eframe::egui::Context::default();
        for status in [ManuscriptStatus::Published, ManuscriptStatus::Archived] {
            let mut app = crate::app::management_samples::fixture();
            app.docs[0].manuscript_id = Some(9);
            app.docs[0].record_status = status;
            let reason = availability(CommandId::Save, &app).expect_err("只读稿不能保存修改");
            assert!(reason.contains("只读") && reason.contains("退回草稿"));
            run(&mut app, CommandId::Save, &ctx);
            assert!(app.status.contains("只读"));
        }

        // 目标一致性：两篇稿件，当前停在设置页，active_doc 指向第二篇，保存必须只作用第二篇。
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].generated_markdown = "# 第一篇\n\n第一篇正文。".into();
        app.docs[0].manuscript_id = None;
        let second = crate::draft_page::DraftSession::with_markdown(
            1,
            &app.config,
            "# 第二篇\n\n第二篇正文。".into(),
        );
        app.docs.push(second);
        let second_key = app.docs[1].key;
        app.tabs.push(crate::app::TabRef::Doc(second_key));
        app.next_doc_key = 2;
        app.active_doc = 1;
        app.open_page(NavPage::Settings);
        assert!(!app.showing_doc());
        assert!(availability(CommandId::Save, &app).is_ok());
        run(&mut app, CommandId::Save, &ctx);
        assert!(app.showing_doc(), "保存后应切回稿件标签");
        assert_eq!(
            app.active_doc, 1,
            "保存作用的必须是 availability 检查的第二篇"
        );
        assert!(app.docs[1].manuscript_id.is_some(), "第二篇已保存入库");
        assert!(app.docs[0].manuscript_id.is_none(), "第一篇未被误存");
    }

    #[test]
    fn send_package_availability_and_run_fallback_status() {
        let ctx = eframe::egui::Context::default();
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].draft.kind = TemplateKind::WhitePaper;
        app.docs[0].manuscript_id = None;
        let reason = availability(CommandId::SendPackage, &app).expect_err("未入库不能送批");
        assert!(
            reason.contains("请先保存到稿件库后再打开送批材料"),
            "{reason}"
        );
        run(&mut app, CommandId::SendPackage, &ctx);
        assert!(
            app.status.contains("请先保存"),
            "兜底状态提示：{}",
            app.status
        );
        assert!(
            !app.draft_actions
                .iter()
                .any(|a| matches!(a, DraftAction::OpenSendPackage(_)))
        );

        app.docs[0].manuscript_id = Some(5);
        assert!(availability(CommandId::SendPackage, &app).is_ok());
        run(&mut app, CommandId::SendPackage, &ctx);
        assert!(
            app.draft_actions
                .iter()
                .any(|a| matches!(a, DraftAction::OpenSendPackage(5)))
        );

        app.draft_actions.clear();
        app.docs[0].draft.kind = TemplateKind::OfficialLetter;
        assert!(availability(CommandId::SendPackage, &app).is_err());
        app.status.clear();
        run(&mut app, CommandId::SendPackage, &ctx);
        assert!(!app.status.is_empty(), "非送批文种 run 兜底不静默");
        assert!(
            !app.draft_actions
                .iter()
                .any(|a| matches!(a, DraftAction::OpenSendPackage(_)))
        );
    }

    #[test]
    fn preview_export_print_and_heading_focus_availability_match_ribbon() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].generated_markdown = "正文内容。".into();
        for id in [
            CommandId::PreviewPdf,
            CommandId::ExportPdf,
            CommandId::ExportWord,
            CommandId::ExportMarkdown,
        ] {
            assert!(availability(id, &app).is_ok(), "{id:?} 正常稿可用");
        }

        app.docs[0].busy = true;
        for id in [
            CommandId::PreviewPdf,
            CommandId::ExportPdf,
            CommandId::ExportWord,
            CommandId::ExportMarkdown,
            CommandId::Print,
        ] {
            let reason = availability(id, &app).expect_err("忙碌时不可用");
            assert!(reason.contains("正在运行"), "{id:?}: {reason}");
        }

        app.docs[0].busy = false;
        app.docs[0].generated_markdown = "   \n  ".into();
        for id in [
            CommandId::PreviewPdf,
            CommandId::ExportPdf,
            CommandId::ExportWord,
            CommandId::ExportMarkdown,
            CommandId::Print,
        ] {
            let reason = availability(id, &app).expect_err("空正文不可用");
            assert!(reason.contains("正文为空"), "{id:?}: {reason}");
        }

        app.docs[0].generated_markdown = "# 标题\n\n正文。".into();
        for mode in [
            PreviewMode::Source,
            PreviewMode::Split,
            PreviewMode::Rendered,
            PreviewMode::VersionDiff,
        ] {
            app.docs[0].preview_mode = mode;
            let page_available = app.draft_page().heading_focus_available();
            let result = availability(CommandId::HeadingFocus, &app);
            assert_eq!(
                result.is_ok(),
                page_available,
                "标题聚焦命令可用性必须与 heading_focus_available 一致（{mode:?}）"
            );
            if !page_available {
                assert!(result.unwrap_err().contains("Markdown 源码或对照视图"));
            }
        }

        // run 从设置页执行时先激活目标稿件，再判断/打开标题聚焦。
        app.docs[0].preview_mode = PreviewMode::Source;
        app.open_page(NavPage::Settings);
        let ctx = eframe::egui::Context::default();
        run(&mut app, CommandId::HeadingFocus, &ctx);
        assert!(app.showing_doc(), "执行标题聚焦后目标稿件标签在前台");
        assert_eq!(app.active_doc, 0);
    }

    #[cfg(feature = "ai-workbench")]
    #[test]
    fn legacy_writing_command_keeps_its_history_gate() {
        let mut app = crate::app::management_samples::fixture();
        assert!(availability(CommandId::OpenLegacyWriting, &app).is_err());
        app.docs[0].writing.task.topic = "历史任务".into();
        app.docs[0].record_status = crate::models::ManuscriptStatus::Published;
        assert!(availability(CommandId::OpenLegacyWriting, &app).is_ok());
        let doc = app.doc_mut();
        doc.form_collapsed = false;
        doc.ai_panel.open = true;
        doc.result_drawer_open = true;
        let ctx = eframe::egui::Context::default();
        run(&mut app, CommandId::OpenLegacyWriting, &ctx);
        assert!(app.docs[0].writing.open);
        assert!(app.docs[0].form_collapsed);
        assert!(!app.docs[0].ai_panel.open);
        assert!(!app.docs[0].result_drawer_open);
    }

    #[cfg(feature = "ai-workbench")]
    #[test]
    fn copy_all_remains_available_for_readonly_and_ai_workspace_views() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].generated_markdown = "   ".into();
        assert!(availability(CommandId::CopyFullSystem, &app).is_err());
        app.docs[0].generated_markdown = "正文。".into();
        app.docs[0].record_status = crate::models::ManuscriptStatus::Published;
        assert!(availability(CommandId::CopyFullSystem, &app).is_ok());
        app.docs[0].record_status = crate::models::ManuscriptStatus::Draft;
        let ctx = eframe::egui::Context::default();
        app.doc_mut()
            .ai_panel
            .push_turn("起草".into(), "写稿".into(), vec![], None);
        let turn_id = app.docs[0].ai_panel.turns[0].id;
        app.doc_mut().ai_panel.workspace_view = Some(turn_id);
        assert!(availability(CommandId::CopyFullSystem, &app).is_ok());
        for label in ["复制全文到系统剪贴板", "旧分阶段写作（历史）…"] {
            assert!(
                command_entries(&app)
                    .iter()
                    .any(|entry| entry.title == label)
            );
        }
        run(&mut app, CommandId::CopyFullSystem, &ctx);
        assert!(app.status.contains("复制全文"));
        app.doc_mut().generated_markdown.clear();
        run(&mut app, CommandId::CopyFullSystem, &ctx);
        assert!(app.status.contains("正文为空"));
    }

    #[cfg(feature = "ai-workbench")]
    #[test]
    fn ai_review_availability_includes_busy_and_non_empty_body() {
        let mut app = crate::app::management_samples::fixture();
        app.config.revise_model.enabled = true;
        app.docs[0].generated_markdown = "这是一句正文。".into();
        assert!(availability(CommandId::AiReview, &app).is_ok());

        app.docs[0].busy = true;
        assert!(
            availability(CommandId::AiReview, &app)
                .unwrap_err()
                .contains("正在运行")
        );

        app.docs[0].busy = false;
        app.docs[0].generated_markdown = "".into();
        assert!(
            availability(CommandId::AiReview, &app)
                .unwrap_err()
                .contains("正文为空")
        );

        app.docs[0].generated_markdown = "这是一句正文。".into();
        app.config.revise_model.enabled = false;
        assert!(
            availability(CommandId::AiReview, &app)
                .unwrap_err()
                .contains("未启用")
        );
    }

    #[test]
    fn toc_marker_command_requires_research_report_and_inserts_once() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].generated_markdown = "正文。".into();
        let ctx = egui::Context::default();
        assert!(
            availability(CommandId::InsertTocMarker, &app)
                .unwrap_err()
                .contains("研究报告")
        );
        app.docs[0].draft.kind = TemplateKind::ResearchReport;
        assert!(availability(CommandId::InsertTocMarker, &app).is_ok());
        run(&mut app, CommandId::InsertTocMarker, &ctx);
        assert!(
            app.docs[0].generated_markdown.contains("<!-- [目录] -->"),
            "命令应插入目录标记：{}",
            app.docs[0].generated_markdown
        );
        run(&mut app, CommandId::InsertTocMarker, &ctx);
        assert_eq!(
            app.docs[0]
                .generated_markdown
                .matches("<!-- [目录] -->")
                .count(),
            1,
            "目录标记不得重复插入"
        );
    }

    #[test]
    fn marker_commands_insert_section_markers_into_body() {
        let mut app = crate::app::management_samples::fixture();
        app.docs[0].generated_markdown = "正文。".into();
        let ctx = egui::Context::default();
        for (id, marker) in [
            (CommandId::InsertBodyMarker, "<!-- [正文] -->"),
            (CommandId::InsertAttachmentMarker, "<!-- [附件] -->"),
            (CommandId::InsertAppendixMarker, "<!-- [附录] -->"),
        ] {
            assert!(availability(id, &app).is_ok());
            run(&mut app, id, &ctx);
            assert!(
                app.docs[0].generated_markdown.contains(marker),
                "命令应插入 {marker}：{}",
                app.docs[0].generated_markdown
            );
        }
    }
}
