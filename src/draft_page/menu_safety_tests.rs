//! 起草页菜单与面板命令的安全边界回归测试（第一期）。
//!
//! 覆盖：只读稿不可被程序命令改写、写回统一带独立撤销点、清洗不破坏代码与公式引号、
//! 行内脚注不被当转换残留整行删、文种切换保留要素与一键撤销。

use super::*;
use crate::models::{AppConfig, ManuscriptStatus};
use crate::proofread::Level;
use std::sync::mpsc::{Receiver, Sender, channel};

struct Harness {
    ctx: egui::Context,
    doc: DraftSession,
    config: AppConfig,
    sender: Sender<WorkerResult>,
    status: String,
    version_switch: Option<VersionSwitchPrompt>,
    revert_confirm: Option<(i64, i64)>,
    actions: Vec<DraftAction>,
    export_links: ExportLinks,
    metrics: crate::metrics::Metrics,
    _keep: Receiver<WorkerResult>,
}

impl Harness {
    fn new(doc: DraftSession, config: AppConfig) -> Self {
        // 本模块测试只调用纯逻辑与文本状态接口，不绘制 UI，刻意不碰全局字体/主题配置，
        // 避免给并行测试的全局主题状态引入额外串扰。
        let ctx = egui::Context::default();
        let (sender, _keep) = channel();
        Self {
            ctx,
            doc,
            config,
            sender,
            status: String::new(),
            version_switch: None,
            revert_confirm: None,
            actions: Vec::new(),
            export_links: ExportLinks::default(),
            metrics: crate::metrics::Metrics::default(),
            _keep,
        }
    }

    fn page(&mut self) -> DraftPage<'_> {
        DraftPage {
            doc: &mut self.doc,
            config: &mut self.config,
            store: None,
            sender: &self.sender,
            status: &mut self.status,
            version_switch: &mut self.version_switch,
            revert_confirm: &mut self.revert_confirm,
            metrics: &mut self.metrics,
            actions: &mut self.actions,
            export_links: &mut self.export_links,
        }
    }

    fn run_find(&mut self, action: find::FindAction, matches: Vec<std::ops::Range<usize>>) {
        let ctx = self.ctx.clone();
        self.page().run_find_action(&ctx, action, matches);
    }

    fn accept_one(&mut self, id: crate::revision::RevisionId) {
        let ctx = self.ctx.clone();
        self.page().accept_revision(&ctx, id);
    }

    fn accept_must(&mut self) {
        let ctx = self.ctx.clone();
        self.page().accept_all(&ctx, Level::MustFix);
    }

    fn undo_rev(&mut self) {
        let ctx = self.ctx.clone();
        self.page().undo_revision(&ctx);
    }
}

fn read_only_doc(markdown: &str, status: ManuscriptStatus) -> DraftSession {
    let mut doc = DraftSession::with_markdown(1, &AppConfig::default(), markdown.to_string());
    doc.manuscript_id = Some(42);
    doc.record_status = status;
    doc
}

#[test]
fn published_and_archived_find_replace_cannot_write_body() {
    for status in [ManuscriptStatus::Published, ManuscriptStatus::Archived] {
        let doc = read_only_doc("# 标题\n\n原文甲与原文乙。\n", status);
        let original = doc.generated_markdown.clone();
        let mut h = Harness::new(doc, AppConfig::default());
        h.doc.markdown_find.open = true;
        h.doc.markdown_find.query = "原文".into();
        h.doc.markdown_find.replacement = "篡改".into();
        let matches = find::markdown_matches_mode(&original, "原文", false, false).unwrap();
        assert_eq!(matches.len(), 2);
        h.run_find(find::FindAction::Replace, matches.clone());
        h.run_find(find::FindAction::ReplaceAll, matches);
        assert_eq!(
            h.doc.generated_markdown, original,
            "只读稿查找替换绝不能改正文"
        );
        assert!(
            h.status.contains("只读"),
            "状态栏应说明只读不能替换：{}",
            h.status
        );
    }
}

#[test]
fn published_and_archived_revision_accept_cannot_write_body() {
    for status in [ManuscriptStatus::Published, ManuscriptStatus::Archived] {
        let doc = read_only_doc("# 标题\n\n按上级布署办理。\n", status);
        let original = doc.generated_markdown.clone();
        let mut h = Harness::new(doc, AppConfig::default());
        h.page().revalidate();
        let ids: Vec<_> = h.doc.revisions.items().iter().map(|item| item.id).collect();
        assert!(
            !ids.is_empty(),
            "规则校验应当产生修订建议，否则测试没覆盖到采纳路径"
        );
        for id in ids {
            h.accept_one(id);
        }
        h.accept_must();
        h.undo_rev();
        assert_eq!(
            h.doc.generated_markdown, original,
            "只读稿采纳修订绝不能改正文"
        );
    }
}

#[test]
fn replace_all_is_one_undo_step_and_has_timed_undo_entry() {
    let original = "# 标题\n\n甲错、乙错、丙错。\n".to_string();
    let doc = DraftSession::with_markdown(1, &AppConfig::default(), original.clone());
    let mut h = Harness::new(doc, AppConfig::default());
    h.doc.markdown_find.query = "错".into();
    h.doc.markdown_find.replacement = "对".into();
    h.doc.markdown_find.open = true;
    let matches = find::markdown_matches_mode(&original, "错", false, false).unwrap();
    h.run_find(find::FindAction::ReplaceAll, matches);
    assert_eq!(h.doc.generated_markdown, "# 标题\n\n甲对、乙对、丙对。\n");

    // 用 egui TextEdit 自带撤销器验证：一次 undo 回到整批替换之前。
    let state = egui::TextEdit::load_state(&h.ctx, editor_id()).expect("替换后已建立编辑框状态");
    let current = (
        state.cursor.char_range().unwrap_or_default(),
        h.doc.generated_markdown.clone(),
    );
    let undone = state
        .undoer()
        .undo(&current)
        .map(|(_, text)| text.clone())
        .expect("替换前状态应可撤销");
    assert_eq!(undone, original, "一次撤销应整批退回全部替换之前");

    h.doc.generated_markdown = original.clone();
    h.doc.markdown_find.query = "错".into();
    h.doc.markdown_find.replacement = "对".into();
    let matches = find::markdown_matches_mode(&original, "错", false, false).unwrap();
    h.run_find(find::FindAction::ReplaceAll, matches);
    assert!(
        h.doc.batch_edit_undo.is_some(),
        "全部替换后应留下限时撤销入口"
    );
}

#[test]
fn clean_quotes_preserve_mermaid_pie_and_math_primes() {
    let markdown = "```mermaid\npie title 构成\n  \"人员经费\" : 45\n```\n\n公式 $f'(x)$ 与 $\\text{\"甲\"}$ 保留。\n";
    let out = crate::punctuation::normalize_quotes_outside_code(markdown);
    assert!(
        out.contains("\"人员经费\" : 45"),
        "饼图英文双引号必须保留：{out}"
    );
    assert!(out.contains("$f'(x)$"), "公式撇号不能被改成弯引号：{out}");
    assert!(
        out.contains("$\\text{\"甲\"}$"),
        "公式内英文引号必须保留：{out}"
    );
    assert_eq!(out, markdown);
}

#[test]
fn strip_noise_keeps_line_start_research_inline_footnote() {
    let line = "[^s1]:(样本采集时间为2025年。)这是正文。\n";
    let out = crate::doc_import::clean::strip_converter_noise(line);
    assert_eq!(
        out.trim_end(),
        line.trim_end(),
        "行首行内脚注不得整行丢弃：{out}"
    );
}

#[test]
fn kind_switch_preserves_fields_and_undo_restores_previous() {
    let config = AppConfig::default();
    let mut doc = DraftSession::with_markdown(1, &config, "# 标题\n\n正文。\n".to_string());
    doc.draft.kind = TemplateKind::OfficialLetter;
    doc.draft.profile = config.profile(TemplateKind::OfficialLetter);
    doc.draft.profile.issuing_unit = "某机关办公室".into();
    doc.draft.profile.recipient = "某下属单位".into();
    doc.draft.profile.document_number = "15".into();
    let before_profile = doc.draft.profile.clone();

    let mut h = Harness::new(doc, config);
    let uncarried = crate::app::kind_switch_uncarried_fields(
        &h.doc.draft.profile,
        TemplateKind::OfficialLetter,
        TemplateKind::PhoneNotice,
    );
    assert!(uncarried.contains(&"发文序号"), "{uncarried:?}");
    h.page().apply_kind_switch(TemplateKind::PhoneNotice, true);
    assert_eq!(h.doc.draft.kind, TemplateKind::PhoneNotice);
    assert_eq!(h.doc.draft.profile.issuing_unit, "某机关办公室");
    assert_eq!(h.doc.draft.profile.recipient, "某下属单位");
    assert!(h.doc.draft.profile.document_number.is_empty());

    h.page().undo_kind_switch();
    assert_eq!(h.doc.draft.kind, TemplateKind::OfficialLetter);
    assert_eq!(
        h.doc.draft.profile, before_profile,
        "一键撤销应完整恢复原 profile"
    );
}

#[test]
fn kind_switch_bridges_security_into_research_instead_of_public() {
    let mut config = AppConfig::default();
    let mut draft = crate::models::DraftInput {
        kind: TemplateKind::OfficialLetter,
        profile: config.profile(TemplateKind::OfficialLetter),
        ..Default::default()
    };
    draft.profile.security_level = "秘密".into();
    draft.profile.security_period = "10年".into();
    draft.kind = TemplateKind::ResearchReport;
    crate::app::switch_template_profile(
        &mut config,
        &mut draft,
        "# 报告\n",
        TemplateKind::OfficialLetter,
        true,
    );
    assert_eq!(
        draft.research.security, "秘密",
        "涉密公文切研报不能默认降级成公开"
    );
    assert_eq!(draft.research.security_years, "10年");
}

#[test]
fn editor_undo_redo_separates_menu_action_from_previous_typing() {
    let config = AppConfig::default();
    let doc = DraftSession::with_markdown(1, &config, "初始。".to_string());
    let mut h = Harness::new(doc, config);
    let ctx = h.ctx.clone();

    crate::draft_page::diff_editor::replace_with_undo(
        &ctx,
        &mut h.doc.generated_markdown,
        "初始。打字内容".to_string(),
        "初始。打字内容".len(),
    );

    let mut state = egui::TextEdit::load_state(&ctx, editor_id()).unwrap_or_default();
    let c1 = egui::text::CCursor::new("初始。".chars().count());
    let c2 = egui::text::CCursor::new("初始。打字内容".chars().count());
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(c1, c2)));
    state.store(&ctx, editor_id());

    h.page().toggle_bold(&ctx);
    assert_eq!(h.doc.generated_markdown, "初始。**打字内容**");

    h.page().editor_undo_redo(&ctx, true);
    assert_eq!(
        h.doc.generated_markdown, "初始。打字内容",
        "右键撤销菜单加粗时不得把刚打的字一起撤掉"
    );
    h.page().editor_undo_redo(&ctx, false);
    assert_eq!(
        h.doc.generated_markdown, "初始。**打字内容**",
        "右键重做应恢复加粗"
    );
}

#[test]
fn background_import_insert_is_undoable_and_guarded() {
    let config = AppConfig::default();
    let doc = DraftSession::with_markdown(1, &config, "前文。\n".to_string());
    let mut h = Harness::new(doc, config);
    let ctx = h.ctx.clone();

    h.page().finish_background_images_insert(
        &ctx,
        &["![](images/a)".to_string(), "![](images/b)".to_string()],
    );
    assert!(
        h.doc
            .generated_markdown
            .contains("![](images/a)\n![](images/b)")
    );

    // 只读稿拒绝后台迟到插入
    h.doc.manuscript_id = Some(99);
    h.doc.record_status = ManuscriptStatus::Published;
    let readonly_before = h.doc.generated_markdown.clone();
    h.page()
        .finish_background_images_insert(&ctx, &["![](images/c)".to_string()]);
    assert_eq!(h.doc.generated_markdown, readonly_before);

    // 普通草稿后台文档转换插入
    let doc2 = DraftSession::with_markdown(2, &AppConfig::default(), "已有。\n".to_string());
    let mut h2 = Harness::new(doc2, AppConfig::default());
    let dir = tempfile::tempdir().unwrap();
    let txt = dir.path().join("材料.txt");
    std::fs::write(&txt, "第一段导入文字。\n第二段导入文字。\n").unwrap();
    let imported = crate::doc_import::to_draft_markdown(&txt, false).unwrap();
    let ctx2 = h2.ctx.clone();
    h2.page()
        .finish_background_doc_insert(&ctx2, &txt, imported);
    assert!(h2.doc.generated_markdown.contains("已有。"), "原有正文保留");
    assert!(
        h2.doc.generated_markdown.contains("第一段导入文字"),
        "导入正文已插入"
    );
}

#[test]
fn ribbon_tab_serde_and_hints_match_current_structure() {
    for tab in crate::models::RibbonTab::ALL {
        let json = serde_json::to_string(&tab).unwrap();
        let back: crate::models::RibbonTab = serde_json::from_str(&json).unwrap();
        assert_eq!(back, tab);
    }
    let legacy: crate::models::RibbonTab = serde_json::from_str("\"View\"").unwrap();
    assert_eq!(
        legacy,
        crate::models::RibbonTab::Home,
        "旧配置里的 View 别名仍应兼容"
    );

    use crate::models::RibbonTab;
    assert!(RibbonTab::Home.hint().contains("加粗"));
    assert!(!RibbonTab::Home.hint().contains("AI 起草与优化"));
    assert!(!RibbonTab::Insert.hint().contains("词库词条"));
    assert!(!RibbonTab::Format.hint().contains("引号与空行"));
    assert!(RibbonTab::Format.hint().contains("表格工具"));
    assert!(RibbonTab::Review.hint().contains("文字复核"));
}

#[test]
fn blank_of_kind_sets_kind_without_touching_last_template() {
    let config = AppConfig {
        last_template: TemplateKind::OfficialLetter,
        ..AppConfig::default()
    };
    assert_eq!(TemplateKind::ALL.len(), 9);
    for kind in TemplateKind::ALL {
        let session = DraftSession::blank_of_kind(0, &config, kind);
        assert_eq!(session.draft.kind, kind);
        assert_eq!(session.draft.profile.kind, kind);
        assert!(session.generated_markdown.is_empty());
    }
    assert_eq!(config.last_template, TemplateKind::OfficialLetter);
}

#[test]
fn every_ribbon_tab_renders_across_kinds_and_readonly() {
    // 整个测试只用一个 Context、只配一次字体与图标，避免在循环里反复触碰全局字体状态
    // 干扰并行测试（如锁屏密码框配色测试）。
    let ctx = egui::Context::default();
    crate::theme::configure_icons(&ctx);
    crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
    let kinds = [
        TemplateKind::OfficialLetter,
        TemplateKind::WhitePaper,
        TemplateKind::MeetingMinutes,
        TemplateKind::MeetingAgenda,
        TemplateKind::PhoneRecord,
        TemplateKind::ResearchReport,
    ];
    for kind in kinds {
        for status in [ManuscriptStatus::Draft, ManuscriptStatus::Published] {
            let mut config = AppConfig {
                ribbon_collapsed: false,
                ..AppConfig::default()
            };
            let mut doc = DraftSession::with_markdown(
                1,
                &config,
                "# 测试标题\n\n<!-- [正文] -->\n\n正文段落。\n\n| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n".to_string(),
            );
            doc.draft.kind = kind;
            doc.draft.profile = config.profile(kind);
            if status == ManuscriptStatus::Published {
                doc.manuscript_id = Some(55);
            }
            doc.record_status = status;

            for tab in crate::models::RibbonTab::ALL {
                config.ribbon_tab = tab;
                let (sender, _keep) = channel();
                let mut status_msg = String::new();
                let mut version_switch = None;
                let mut revert_confirm = None;
                let mut actions = Vec::new();
                let mut export_links = ExportLinks::default();
                let mut metrics = crate::metrics::Metrics::default();

                for _ in 0..2 {
                    let raw = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1280.0, 200.0),
                        )),
                        ..Default::default()
                    };
                    crate::test_support::run_ui(&ctx, raw, |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            let mut page = DraftPage {
                                doc: &mut doc,
                                config: &mut config,
                                store: None,
                                sender: &sender,
                                status: &mut status_msg,
                                version_switch: &mut version_switch,
                                revert_confirm: &mut revert_confirm,
                                metrics: &mut metrics,
                                actions: &mut actions,
                                export_links: &mut export_links,
                            };
                            page.ribbon(ui);
                        });
                    });
                }
            }
        }
    }
    assert!(!crate::models::RibbonTab::Research.shown_for(TemplateKind::OfficialLetter));
    assert!(crate::models::RibbonTab::Research.shown_for(TemplateKind::ResearchReport));
}
