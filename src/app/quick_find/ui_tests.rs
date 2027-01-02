//! 检索浮层行为：展开收起、稳定位置、定位及输入法提交。
use super::super::index::Entry;
use super::*;
use crate::app::NavPage;
use crate::models::TemplateKind;
use crate::test_support::{harness_ui, harness_ui_state};
use egui_kittest::kittest::Queryable;

#[test]
fn keyboard_opens_selected_result_and_empty_search_never_opens() {
    let mut state = QuickFind::new(
        vec![
            Entry::new("甲稿".into(), "草稿".into(), "", Target::Manuscript(1)),
            Entry::new("乙稿".into(), "草稿".into(), "", Target::Manuscript(2)),
        ],
        None,
    );
    state.query = "稿".into();
    let mut opened = None;
    let mut harness = harness_ui(|ui| {
        if let Some(target) = state.ui(ui).0 {
            opened = Some(target);
        }
    });
    harness.run();
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    drop(harness);
    assert_eq!(opened, Some(Target::Manuscript(2)));
    state.query = "完全没有匹配项".into();
    opened = None;
    let mut harness = harness_ui(|ui| {
        if let Some(target) = state.ui(ui).0 {
            opened = Some(target);
        }
    });
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    drop(harness);
    assert_eq!(opened, None);
}

#[test]
fn clicking_a_page_result_returns_its_identity() {
    let mut state = QuickFind::new(
        vec![Entry::new(
            "设置".into(),
            "常用页面".into(),
            "",
            Target::Page(NavPage::Settings),
        )],
        None,
    );
    state.query = "设置".into();
    let mut opened = None;
    let mut harness = harness_ui(|ui| {
        if let Some(target) = state.ui(ui).0 {
            opened = Some(target);
        }
    });
    harness.run();
    harness.get_by_label("设置\n常用页面").click();
    harness.run();
    drop(harness);
    assert_eq!(opened, Some(Target::Page(NavPage::Settings)));
}

#[test]
fn ime_commit_does_not_open_a_result_until_the_next_enter() {
    let mut state = QuickFind::new(
        vec![Entry::new(
            "设置".into(),
            "常用页面".into(),
            "",
            Target::Page(NavPage::Settings),
        )],
        None,
    );
    let mut opened = None;
    let mut harness = harness_ui(|ui| {
        if let Some(target) = state.ui(ui).0 {
            opened = Some(target);
        }
    });
    harness.run();
    harness.event(egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "设置".into(),
        active_range_chars: None,
    }));
    harness.run();
    // event()/key_press() 会逐个事件各跑一帧；这里需要模拟同一帧的选字提交。
    harness.input_mut().events.extend([
        egui::Event::Ime(egui::ImeEvent::Commit("设置".into())),
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    harness.run();
    drop(harness);
    assert_eq!(opened, None);
    let mut harness = harness_ui(|ui| {
        if let Some(target) = state.ui(ui).0 {
            opened = Some(target);
        }
    });
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    drop(harness);
    assert_eq!(opened, Some(Target::Page(NavPage::Settings)));
}

#[test]
fn empty_query_collapses_and_expanding_keeps_the_search_box_in_place() {
    let state = QuickFind::new(
        vec![Entry::new(
            "设置".into(),
            "常用页面".into(),
            "",
            Target::Page(NavPage::Settings),
        )],
        None,
    );
    let mut harness = harness_ui_state(
        |ui, (state, opened): &mut (QuickFind, Option<Target>)| {
            let response = modal(ui.ctx()).show(ui.ctx(), |ui| state.ui(ui));
            if let Some(target) = response.inner.0 {
                *opened = Some(target);
            }
        },
        (state, None),
    );
    harness.set_size(egui::vec2(900.0, 650.0));
    harness.run();
    // Area 在窗口尺寸改变后需要下一帧更新锚点。
    harness.run();
    let empty_rect = harness.ctx.read_response(search_id()).unwrap().rect;
    assert!(harness.query_by_label("设置\n常用页面").is_none());
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(harness.state().1, None);
    harness.state_mut().0.query = "设".into();
    harness.run();
    assert!(harness.query_by_label("设置\n常用页面").is_some());
    let expanded_rect = harness.ctx.read_response(search_id()).unwrap().rect;
    assert!(
        (empty_rect.top() - expanded_rect.top()).abs() < 0.5,
        "空输入：{empty_rect:?}；展开：{expanded_rect:?}"
    );
    assert!((empty_rect.left() - expanded_rect.left()).abs() < 0.5);
    harness.state_mut().0.query = "   ".into();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(harness.query_by_label("设置\n常用页面").is_none());
    assert_eq!(harness.state().1, None);
    assert!(harness.state().0.results.is_empty());
}

#[test]
fn escape_and_keycap_both_close_the_modal() {
    let state = QuickFind::new(Vec::new(), None);
    let mut harness = harness_ui_state(
        |ui, (state, closed): &mut (QuickFind, bool)| {
            let response = modal(ui.ctx()).show(ui.ctx(), |ui| state.ui(ui));
            *closed |= response.inner.1 || response.should_close();
        },
        (state, false),
    );
    harness.run();
    harness.get_by_label("关闭快捷查找").click();
    harness.run();
    assert!(harness.state().1);
    harness.state_mut().1 = false;
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().1);
}

use super::super::commands;

fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn count_pressed(input: &egui::InputState, key: egui::Key) -> usize {
    input
        .events
        .iter()
        .filter(
            |event| matches!(event, egui::Event::Key { key: k, pressed: true, .. } if *k == key),
        )
        .count()
}

#[test]
fn command_notice_clears_on_arrow_selection_change_but_warning_survives() {
    let mut state = QuickFind::new(
        vec![
            Entry::new("甲稿".into(), "草稿".into(), "", Target::Manuscript(1)),
            Entry::new("乙稿".into(), "草稿".into(), "", Target::Manuscript(2)),
        ],
        Some("初始加载警告".into()),
    );
    state.query = "稿".into();
    let ctx = egui::Context::default();
    let run_frame = |events: Vec<egui::Event>, state: &mut QuickFind| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 650.0),
            )),
            events,
            ..Default::default()
        };
        crate::test_support::run_ui(&ctx, raw, |ui| {
            modal(ui.ctx()).show(ui.ctx(), |ui| state.ui(ui));
        });
    };
    // 首帧先完成初次排序（refresh_results 会重置提示），之后在无输入帧中提示应保留。
    run_frame(vec![], &mut state);
    state.command_notice = Some("命令不可用原因".into());
    run_frame(vec![], &mut state);
    assert_eq!(state.selected, 0);
    assert!(state.command_notice.is_some(), "无操作时命令提示保留");

    run_frame(vec![key_event(egui::Key::ArrowDown)], &mut state);
    assert_eq!(state.selected, 1, "下键移动选中项");
    assert!(state.command_notice.is_none(), "下键改变选中后命令提示清空");
    assert_eq!(state.warning.as_deref(), Some("初始加载警告"));

    state.command_notice = Some("再次提示".into());
    run_frame(vec![key_event(egui::Key::ArrowUp)], &mut state);
    assert_eq!(state.selected, 0, "上键移回第一项");
    assert!(state.command_notice.is_none(), "上键改变选中后命令提示清空");
    assert_eq!(state.warning.as_deref(), Some("初始加载警告"));
}

#[test]
fn higher_modal_blocks_quick_find_enter_arrows_and_keeps_key_events_for_upper_modal() {
    let mut state = QuickFind::new(
        vec![
            Entry::new("甲稿".into(), "草稿".into(), "", Target::Manuscript(1)),
            Entry::new("乙稿".into(), "草稿".into(), "", Target::Manuscript(2)),
        ],
        None,
    );
    state.query = "稿".into();
    let ctx = egui::Context::default();

    // 返回 (本帧产生的 target, 帧末 input 中残留的 Enter/ArrowDown/Escape 按下事件数)。
    let run_frame = |events: Vec<egui::Event>, upper: bool, state: &mut QuickFind| {
        let mut target = None;
        let mut remaining = (0usize, 0usize, 0usize);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 650.0),
            )),
            events,
            ..Default::default()
        };
        crate::test_support::run_ui(&ctx, raw, |ui| {
            let response = modal(ui.ctx()).show(ui.ctx(), |ui| state.ui(ui));
            target = response.inner.0;
            if upper {
                egui::Modal::new(egui::Id::unique("quick_find_test_upper_modal")).show(
                    ui.ctx(),
                    |ui| {
                        ui.label("上层密码确认框");
                    },
                );
            }
            // 在帧内、上层模态画完之后检查：上层模态（或密码框）应仍能收到这些按键。
            remaining = ui.ctx().input(|input| {
                (
                    count_pressed(input, egui::Key::Enter),
                    count_pressed(input, egui::Key::ArrowDown),
                    count_pressed(input, egui::Key::Escape),
                )
            });
        });
        (target, remaining)
    };

    // 无上层模态时的正向对照：下键与回车都归命令面板。
    for _ in 0..3 {
        run_frame(vec![], false, &mut state);
    }
    let (target, _) = run_frame(vec![key_event(egui::Key::ArrowDown)], false, &mut state);
    assert_eq!(state.selected, 1);
    assert!(target.is_none());
    let (target, remaining) = run_frame(vec![key_event(egui::Key::Enter)], false, &mut state);
    assert_eq!(
        target,
        Some(Target::Manuscript(2)),
        "顶层时回车正常打开选中项"
    );
    assert_eq!(remaining.0, 0, "顶层时回车已被命令面板消费");

    // 叠一层更高层模态：按 egui::Modal 规则连画几帧，让上一帧 top_modal_layer 生效。
    state.selected = 0;
    for _ in 0..3 {
        run_frame(vec![], true, &mut state);
    }

    let (target, remaining) = run_frame(vec![key_event(egui::Key::ArrowDown)], true, &mut state);
    assert_eq!(state.selected, 0, "被上层模态盖住时 selected 不变");
    assert!(target.is_none(), "被盖住时回车/方向键不产生命令 target");
    assert_eq!(remaining.1, 1, "ArrowDown 未被消费，仍留给上层模态");

    let (target, remaining) = run_frame(vec![key_event(egui::Key::Enter)], true, &mut state);
    assert_eq!(state.selected, 0);
    assert!(target.is_none(), "被盖住时回车不执行命令");
    assert_eq!(remaining.0, 1, "Enter 未被消费，仍留给上层密码框/模态");

    // 组句期间被盖住：IME 状态照常更新，但 Escape 也不被本浮层吞掉。
    run_frame(
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".into(),
            active_range_chars: None,
        })],
        true,
        &mut state,
    );
    assert!(state.composing, "被盖住时 IME 组句状态仍正常更新");
    let (target, remaining) = run_frame(vec![key_event(egui::Key::Escape)], true, &mut state);
    assert!(target.is_none());
    assert_eq!(remaining.2, 1, "被盖住时组句期的 Escape 也留给上层模态");
    run_frame(
        vec![egui::Event::Ime(egui::ImeEvent::Commit("你".into()))],
        true,
        &mut state,
    );
    assert!(!state.composing, "被盖住时 IME 提交后组句状态照常清除");

    // 上层模态关闭后再给两帧恢复，命令面板重新接管按键。
    for _ in 0..3 {
        run_frame(vec![], false, &mut state);
    }
    let (target, remaining) = run_frame(vec![key_event(egui::Key::Enter)], false, &mut state);
    assert_eq!(target, Some(Target::Manuscript(1)));
    assert_eq!(remaining.0, 0);
}

#[test]
fn app_palette_under_upper_modal_does_not_run_command() {
    use crate::models::ManuscriptStatus;

    let mut app = crate::app::management_samples::fixture();
    app.docs[0].record_status = ManuscriptStatus::Draft;
    app.docs[0].generated_markdown = "原文。".into();
    app.open_quick_find();
    let ctx = egui::Context::default();
    crate::theme::configure_icons(&ctx);
    crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());

    let run_frame = |events: Vec<egui::Event>, app: &mut crate::app::GongwenApp, upper: bool| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        crate::test_support::run_ui(&ctx, raw, |ui| {
            app.quick_find_window(ui.ctx());
            if upper {
                egui::Modal::new(egui::Id::unique("app_quick_find_upper_modal")).show(
                    ui.ctx(),
                    |ui| {
                        ui.label("风险确认");
                    },
                );
            }
        });
    };

    run_frame(vec![], &mut app, false);
    {
        let state = app.quick_find.as_mut().unwrap();
        state.query = "插入表格".into();
        state.content_query = "插入表格".into();
        state.ranked_query.clear();
        state.refresh_results();
        let pos = state
            .results
            .iter()
            .position(|&i| {
                matches!(
                    state.entries[i].target,
                    Target::Command(commands::CommandId::InsertTable)
                )
            })
            .expect("搜到插入表格命令");
        state.selected = pos;
    }
    run_frame(vec![], &mut app, true);
    run_frame(vec![], &mut app, true);
    run_frame(vec![], &mut app, true);

    let before = app.docs[0].generated_markdown.clone();
    let selected_before = app.quick_find.as_ref().unwrap().selected;
    run_frame(vec![key_event(egui::Key::ArrowDown)], &mut app, true);
    run_frame(vec![key_event(egui::Key::Enter)], &mut app, true);

    assert!(
        app.quick_find.is_some(),
        "被上层模态盖住时回车不关闭命令面板"
    );
    assert_eq!(app.quick_find.as_ref().unwrap().selected, selected_before);
    assert_eq!(
        app.docs[0].generated_markdown, before,
        "命令未被执行，正文不变"
    );
    assert!(app.draft_actions.is_empty(), "没有推动任何命令动作");
}

fn toc_marker_fixture(kind: TemplateKind) -> crate::app::GongwenApp {
    let mut app = crate::app::management_samples::fixture();
    app.docs[0].draft.kind = kind;
    app.docs[0].draft.profile = app.config.profile(kind);
    app.docs[0].generated_markdown = "正文。".into();
    app
}

/// 跑一帧真实的命令面板窗口（与用户按 Ctrl+K 时同一条 `quick_find_window` 路径）。
fn toc_marker_palette_frame(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    app: &mut crate::app::GongwenApp,
) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        events,
        ..Default::default()
    };
    crate::test_support::run_ui(ctx, raw, |ui| app.quick_find_window(ui.ctx()));
}

/// 打开命令面板、把「目录标记」像打字一样送进检索框，返回当前选中的条目。
/// 输入事件、排序（`refresh_results`）与选中项都由真实 UI 帧产生，不手改 `query`。
fn toc_marker_palette_search(
    ctx: &egui::Context,
    app: &mut crate::app::GongwenApp,
) -> Option<Target> {
    app.open_quick_find();
    // 首帧请求检索框焦点，随后几帧让焦点落定，文字事件才能被 TextEdit 接住。
    for _ in 0..3 {
        toc_marker_palette_frame(ctx, vec![], app);
    }
    toc_marker_palette_frame(ctx, vec![egui::Event::Text("目录标记".into())], app);
    toc_marker_palette_frame(ctx, vec![], app);
    let state = app
        .quick_find
        .as_ref()
        .expect("检索框有输入时命令面板应保持打开");
    assert_eq!(
        state.query, "目录标记",
        "文字事件应真正写进检索框，而不是由测试直接改 query"
    );
    state.selected_target()
}

fn toc_marker_palette_ctx() -> egui::Context {
    let ctx = egui::Context::default();
    crate::theme::configure_icons(&ctx);
    crate::theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
    ctx
}

/// 命令面板输入「目录标记」→ 回车执行：真实插入一次；再搜再回车不重复插入。
#[test]
fn toc_marker_command_palette_search_and_enter_inserts_once() {
    let mut app = toc_marker_fixture(TemplateKind::ResearchReport);
    let ctx = toc_marker_palette_ctx();

    let selected = toc_marker_palette_search(&ctx, &mut app);
    assert_eq!(
        selected,
        Some(Target::Command(commands::CommandId::InsertTocMarker)),
        "搜「目录标记」应选中目录标记命令；实际结果：{:?}",
        app.quick_find
            .as_ref()
            .map(|state| {
                state
                    .results
                    .iter()
                    .map(|&i| state.entries[i].title.as_str())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    );

    toc_marker_palette_frame(&ctx, vec![key_event(egui::Key::Enter)], &mut app);
    assert!(
        app.quick_find.is_none(),
        "回车执行目录标记命令后命令面板应关闭"
    );
    let markdown = app.docs[0].generated_markdown.clone();
    assert!(
        markdown.contains("<!-- [目录] -->"),
        "命令面板回车应插入目录标记：{markdown}"
    );
    assert_eq!(
        markdown.matches("<!-- [目录] -->").count(),
        1,
        "首次执行只插入一个目录标记：{markdown}"
    );
    assert!(
        app.status.contains("已插入目录标记"),
        "状态栏应确认插入：{}",
        app.status
    );

    // 再搜一次、再回车：入口还在，但目录标记不得重复插入。
    let selected = toc_marker_palette_search(&ctx, &mut app);
    assert_eq!(
        selected,
        Some(Target::Command(commands::CommandId::InsertTocMarker)),
        "第二次搜索「目录标记」仍应选中同一条命令"
    );
    toc_marker_palette_frame(&ctx, vec![key_event(egui::Key::Enter)], &mut app);
    assert!(
        app.quick_find.is_none(),
        "第二次回车同样应执行并关闭命令面板"
    );
    let markdown = app.docs[0].generated_markdown.clone();
    assert_eq!(
        markdown.matches("<!-- [目录] -->").count(),
        1,
        "重复执行不得重复插入：{markdown}"
    );
    assert!(
        app.status.contains("不重复插入"),
        "状态栏应说明目录标记已在稿中：{}",
        app.status
    );
}

/// 公文里搜「目录标记」：命令仍可搜到但被禁用并写明原因，回车只给提示、不写正文。
#[test]
fn toc_marker_command_palette_refuses_non_research_report() {
    let mut app = toc_marker_fixture(TemplateKind::OfficialLetter);
    let ctx = toc_marker_palette_ctx();

    let selected = toc_marker_palette_search(&ctx, &mut app);
    {
        let state = app.quick_find.as_ref().unwrap();
        assert!(
            state.entries.iter().any(|entry| matches!(
                entry.target,
                Target::Command(commands::CommandId::InsertTocMarker)
            )),
            "命令面板应登记目录标记命令，才能在公文里说明它只用于研究报告"
        );
        let toc = state
            .entries
            .iter()
            .position(|entry| {
                matches!(
                    entry.target,
                    Target::Command(commands::CommandId::InsertTocMarker)
                )
            })
            .unwrap();
        assert!(
            !state.entries[toc].enabled,
            "公文里目录标记命令应为禁用状态"
        );
        assert!(
            state.entries[toc].subtitle.contains("研究报告"),
            "禁用原因应写明只用于研究报告：{}",
            state.entries[toc].subtitle
        );
    }
    assert_eq!(
        selected,
        Some(Target::Command(commands::CommandId::InsertTocMarker)),
        "被禁用的目录标记命令仍应被搜到并选中，回车才能看到原因"
    );

    toc_marker_palette_frame(&ctx, vec![key_event(egui::Key::Enter)], &mut app);
    let state = app
        .quick_find
        .as_ref()
        .expect("禁用命令回车后命令面板应保持打开");
    assert!(
        state
            .command_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("研究报告")),
        "命令面板应显示只用于研究报告的原因：{:?}",
        state.command_notice
    );
    assert_eq!(state.query, "目录标记", "回车被拒后查询保持不变");
    assert_eq!(
        app.docs[0]
            .generated_markdown
            .matches("<!-- [目录] -->")
            .count(),
        0,
        "公文正文不得插入目录标记：{}",
        app.docs[0].generated_markdown
    );
}
