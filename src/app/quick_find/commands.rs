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
    OpenIssueLedger,
    ImportPackageGwx,
    NewFromFile,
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
        Icon::RotateCcw,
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
        Icon::Table,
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
        Icon::Paperclip,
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
        Icon::Quote,
        true,
        false
    ),
    spec!(
        InsertFlowchart,
        "插入流程图模板（Mermaid）",
        "插入",
        "mermaid liuchengtu lct 流程图 框图",
        Icon::ArrowUpDown,
        true,
        true
    ),
    spec!(
        InsertGanttChart,
        "插入甘特图模板（Mermaid）",
        "插入",
        "mermaid 甘特图 gantt 进度图 横道图",
        Icon::Calendar,
        true,
        true
    ),
    spec!(
        InsertPieChart,
        "插入饼图模板（Mermaid）",
        "插入",
        "mermaid 饼图 bingtu bt 占比图",
        Icon::Hash,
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
        Icon::WandSparkles,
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
        Icon::SearchClear,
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
        Icon::PencilLine,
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
        Icon::Columns,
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
        Icon::PencilLine,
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
    spec!(
        OpenIssueLedger,
        "打开本篇发文登记簿",
        "输出",
        "发文登记簿 文号台账 取号登记",
        Icon::Book,
        true,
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

/// 可用性复查（打开浮层生成索引时用一次，点击/回车执行前再复查一次）。
/// 返回静态原因字符串：不分配内存，方便在每次打开索引时安全调用。
pub(super) fn availability(id: CommandId, app: &GongwenApp) -> Result<(), &'static str> {
    let spec = id.spec();
    if spec.needs_draft && app.docs.is_empty() {
        return Err("当前没有打开的稿件，请先新建或打开一篇稿件。");
    }
    let target_doc = if app.docs.is_empty() {
        None
    } else if app.showing_doc() && app.active_doc < app.docs.len() {
        app.docs.get(app.active_doc)
    } else {
        // 当前停在设置/词库等非稿件页时，命令执行会切回最近编辑的稿件标签。
        app.active_doc_ref().or_else(|| app.docs.first())
    };
    if spec.edit_body {
        let Some(doc) = target_doc else {
            return Err("当前没有可编辑的稿件。");
        };
        if !doc.can_edit_body() {
            return Err("目标稿件已发布/归档只读，或正在查看 AI 工作区，不能修改正文。");
        }
    }
    if matches!(
        id,
        CommandId::CommitVersion | CommandId::ExportRedlinePdf | CommandId::ExportRedlineWord
    ) && target_doc.and_then(|d| d.manuscript_id).is_none()
    {
        return Err("请先保存稿件到稿件库（Ctrl+S），再执行此操作。");
    }
    if id == CommandId::Print && !crate::print::printing_available_cached() {
        return Err("未检测到打印服务（CUPS），请导出 PDF 后打印。");
    }
    if id == CommandId::SendPackage
        && let Some(doc) = target_doc
        && !crate::manuscript::send_package::is_owner_kind(doc.draft.kind)
    {
        return Err("送批材料只对可挂随行件的呈批文种开放。");
    }
    #[cfg(feature = "ai-workbench")]
    if id == CommandId::AiReview && !app.config.revise_model.enabled {
        return Err("文字复核小模型未启用：请到「AI 管理 → 文字复核」开启并配置模型。");
    }
    Ok(())
}

/// 生成塞进快捷查找索引的命令条目（badge 固定为「命令」，禁用的在副标题写明原因）。
pub(super) fn command_entries(app: &GongwenApp) -> Vec<Entry> {
    COMMANDS
        .iter()
        .map(|spec| {
            let (enabled, subtitle) = match availability(spec.id, app) {
                Ok(()) => (true, format!("命令 · {}", spec.group)),
                Err(reason) => (false, format!("命令 · 不可用：{reason}")),
            };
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
            let mid = app.draft_page().doc.manuscript_id;
            if let Some(id) = mid {
                app.draft_actions.push(DraftAction::OpenSendPackage(id));
            }
        }
        CommandId::OpenIssueLedger => {
            app.draft_actions.push(DraftAction::OpenIssueLedger);
        }
        CommandId::ImportPackageGwx => app.start_import_manuscript(),
        CommandId::NewFromFile => app.new_manuscript_from_document(),
    }
}

fn insert_diagram_by_index(app: &mut GongwenApp, ctx: &egui::Context, index: usize) {
    if let Some((_, _, source, caption)) = crate::draft_page::DIAGRAM_TEMPLATES.get(index) {
        app.draft_page()
            .insert_diagram_template(ctx, source, caption);
    }
}

/// 如果用户停在设置/词库等非稿件页，切回最近编辑的稿件标签（与草稿列表一致）。
fn ensure_draft_active(app: &mut GongwenApp) -> bool {
    if app.showing_doc() {
        return true;
    }
    if app.docs.is_empty() {
        return false;
    }
    let idx = app.active_doc.min(app.docs.len() - 1);
    let key = app.docs[idx].key;
    if let Some(tab_pos) = app
        .tabs
        .iter()
        .position(|tab| matches!(tab, crate::app::TabRef::Doc(k) if *k == key))
    {
        app.activate_tab(tab_pos);
        true
    } else {
        app.activate_doc(idx);
        app.showing_doc()
    }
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
        assert!(availability(CommandId::Bold, &app).is_err());
        assert!(availability(CommandId::CleanAll, &app).is_err());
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
        let warning = app
            .quick_find
            .as_ref()
            .and_then(|s| s.warning.as_deref())
            .unwrap_or("");
        assert!(
            warning.contains("不能修改正文") || warning.contains("只读"),
            "浮层内应显示禁用原因：{warning}"
        );
        assert_eq!(app.docs[0].generated_markdown, before, "正文未被改动");
    }
}
