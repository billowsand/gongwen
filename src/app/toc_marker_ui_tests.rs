//! 研究报告「目录标记」的进程内界面验收：从真实控件点进功能区入口，并核对
//! 只给研究报告、重复点击不重复插入。命令面板的「搜索 → 回车执行」在
//! `quick_find/ui_tests.rs`。
//!
//! 这里刻意不直接调 `commands::run`：入口没登记时逻辑级用例仍然通过，只有从
//! 真实控件点进去才会失败（efd867fb / 99a646a1 缺入口的教训）。无障碍断言沿用
//! `test_support` 的关闭决定，不改生产端的 AccessKit 产品口径。

use super::*;
use crate::models::{RibbonTab, TemplateKind};
use crate::test_support::harness_ui_state;
use egui_kittest::kittest::Queryable;

fn research_report(markdown: &str) -> GongwenApp {
    let mut app = management_samples::fixture();
    app.docs[0].draft.kind = TemplateKind::ResearchReport;
    app.docs[0].draft.profile = app.config.profile(TemplateKind::ResearchReport);
    app.docs[0].generated_markdown = markdown.into();
    app
}

fn toc_marker_count(app: &GongwenApp) -> usize {
    app.docs[0]
        .generated_markdown
        .matches("<!-- [目录] -->")
        .count()
}

/// 从「插入」功能区的常驻按钮点一次、再点一次：第一次插入，第二次不重复插入。
#[test]
fn toc_marker_insert_ribbon_button_inserts_once_through_real_ui() {
    let mut app = research_report("正文。");
    app.config.ribbon_tab = RibbonTab::Insert;
    let mut panel = harness_ui_state(|ui, app: &mut GongwenApp| app.draft_page().ribbon(ui), app);
    crate::theme::configure_fonts(&panel.ctx, &crate::models::FontConfig::default());
    crate::theme::configure_style(&panel.ctx);
    panel.set_size(egui::vec2(2200.0, 400.0));
    panel.run();
    assert!(
        panel.query_by_label("目录标记").is_some(),
        "研究报告的「插入」功能区应提供「目录标记」按钮"
    );
    panel.get_by_label("目录标记").click();
    panel.run();
    {
        let app = panel.state();
        assert_eq!(
            toc_marker_count(app),
            1,
            "点击「目录标记」应插入一个目录标记：{}",
            app.docs[0].generated_markdown
        );
        assert!(
            app.status.contains("已插入目录标记"),
            "状态栏应确认插入：{}",
            app.status
        );
    }

    panel.get_by_label("目录标记").click();
    panel.run();
    {
        let app = panel.state();
        assert_eq!(
            toc_marker_count(app),
            1,
            "再次点击不得重复插入：{}",
            app.docs[0].generated_markdown
        );
        assert!(
            app.status.contains("不重复插入"),
            "状态栏应说明目录标记已在稿中：{}",
            app.status
        );
    }
}

/// 从「研报」功能区的「区段标记」下拉里点「目录」：第一次插入，第二次不重复插入。
#[test]
fn toc_marker_research_ribbon_menu_inserts_once_through_real_ui() {
    let mut app = research_report("正文。");
    app.config.ribbon_tab = RibbonTab::Research;
    let mut panel = harness_ui_state(|ui, app: &mut GongwenApp| app.draft_page().ribbon(ui), app);
    crate::theme::configure_fonts(&panel.ctx, &crate::models::FontConfig::default());
    crate::theme::configure_style(&panel.ctx);
    panel.set_size(egui::vec2(1600.0, 600.0));
    panel.run();
    assert!(
        panel.query_by_label("区段标记").is_some(),
        "研究报告的「研报」功能区应提供「区段标记」下拉"
    );
    panel.get_by_label("区段标记").click();
    panel.run();
    assert!(
        panel.query_by_label("目录").is_some(),
        "「区段标记」下拉应提供「目录」项"
    );
    panel.get_by_label("目录").click();
    panel.run();
    {
        let app = panel.state();
        assert_eq!(
            toc_marker_count(app),
            1,
            "从「区段标记 → 目录」应插入一个目录标记：{}",
            app.docs[0].generated_markdown
        );
        // 菜单项自己的叫法是「目录」，按钮的叫法是「目录标记」，两种入口的状态文案都算确认。
        assert!(
            app.status.contains("已插入目录"),
            "状态栏应确认插入：{}",
            app.status
        );
    }

    panel.get_by_label("区段标记").click();
    panel.run();
    assert!(
        panel.query_by_label("目录").is_some(),
        "再次打开「区段标记」下拉仍应提供「目录」项"
    );
    panel.get_by_label("目录").click();
    panel.run();
    {
        let app = panel.state();
        assert_eq!(
            toc_marker_count(app),
            1,
            "再次从菜单点「目录」不得重复插入：{}",
            app.docs[0].generated_markdown
        );
        assert!(
            app.status.contains("不重复插入"),
            "状态栏应说明目录标记已在稿中：{}",
            app.status
        );
    }
}

/// 把 kittest 每帧的纹理增量交给现有 `ui_snapshot::Canvas`：参考图必须在真实控件
/// 点开下拉之后的那一帧落盘，而 `Canvas::render` 只接受 `FullOutput`。这个适配器
/// 只服务下面的 ignored 参考图用例，不是另一套截图框架。
struct CanvasTextures(std::rc::Rc<std::cell::RefCell<crate::ui_snapshot::Canvas>>);

impl egui_kittest::TestRenderer for CanvasTextures {
    fn handle_delta(&mut self, delta: &mut egui::TexturesDelta) {
        self.0.borrow_mut().absorb(delta);
    }
}

/// 参考图（入库）：`.dsh/skills/verify-gongwen/references/research-toc.png`。
/// 画面由当前代码经 `ui_snapshot::Canvas` 渲染：研究报告 + Smartisan 主题 + 标题栏 +
/// 「研报」功能区，点开「区段标记」下拉显示「目录」项。重生成命令见
/// `.dsh/skills/verify-gongwen/SKILL.md`；不做自动像素 diff。
#[test]
#[ignore = "生成研究报告「目录标记」参考图（写回 .dsh/skills/verify-gongwen/references/）"]
fn research_toc_reference_png_sample() {
    crate::theme::set_current(crate::models::ThemeName::Smartisan);
    let canvas = std::rc::Rc::new(std::cell::RefCell::new(
        crate::ui_snapshot::Canvas::default(),
    ));
    let mut app =
        research_report("# 认知战前沿理论：概念之争、本体论转向与可计算化\n\n研究材料样张。");
    app.docs[0].draft.title_hint = "认知战前沿理论：概念之争、本体论转向与可计算化".into();
    app.tabs = vec![TabRef::Page(NavPage::Manuscript), TabRef::Doc(0)];
    app.active_tab = 1;
    app.config.ribbon_tab = RibbonTab::Research;
    let size = egui::vec2(1280.0, 620.0);
    let mut harness = egui_kittest::Harness::builder()
        .allow_missing_glyphs()
        .with_accessibility_check(false)
        .renderer(CanvasTextures(canvas.clone()))
        .build_ui_state(
            |ui: &mut egui::Ui, app: &mut GongwenApp| {
                egui::Panel::top("research_toc_chrome_rail")
                    .show_separator_line(false)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| app.window_titlebar(ui));
                egui::Panel::top("research_toc_chrome_ribbon")
                    .show_separator_line(false)
                    .frame(theme::panel(theme::surface(), 10))
                    .show(ui, |ui| app.draft_page().ribbon(ui));
                egui::containers::panel::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(theme::surface()))
                    .show(ui, |_| {});
            },
            app,
        );
    harness.set_size(size);
    crate::theme::configure_fonts(&harness.ctx, &crate::models::FontConfig::default());
    crate::theme::configure_icons(&harness.ctx);
    crate::theme::configure_style(&harness.ctx);
    harness.ctx.set_pixels_per_point(1.0);
    harness.run();
    assert!(
        harness.query_by_label("区段标记").is_some(),
        "参考图应渲染研究报告的「研报」功能区"
    );
    harness.get_by_label("区段标记").click();
    harness.run();
    assert!(
        harness.query_by_label("目录").is_some(),
        "参考图应展开「区段标记」下拉并显示「目录」项"
    );
    let output = harness.output().clone();
    let path = std::path::Path::new(".dsh/skills/verify-gongwen/references/research-toc.png");
    canvas
        .borrow_mut()
        .render(&harness.ctx, output, size, theme::canvas(), path);
    crate::theme::set_current(crate::models::ThemeName::default());
    assert!(path.is_file(), "参考图应写到 {}", path.display());
}
