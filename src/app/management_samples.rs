//! 管理页的真实 UI 样张：内存数据与三帧布局，不读取用户的词库或稿件。
use super::*;
use crate::models::{ManuscriptStatus, VocabularyCategory, VocabularyEntry};

pub(crate) fn fixture() -> GongwenApp {
    let config = AppConfig {
        theme: crate::models::ThemeName::Smartisan,
        ime: crate::models::ImeConfig {
            enabled: false,
            ..Default::default()
        },
        vocabulary_setup: VocabularySetupStatus::Completed,
        ..Default::default()
    };
    let ime = crate::ime::Ime::new(session::ime_settings_of(&config.ime, false));
    let environment_draft = config.environment;
    let docs = vec![DraftSession::blank(0, &config)];
    let (sender, receiver) = mpsc::channel();
    // 内存库打开失败也不阻塞启动：记下错误，界面照常走。
    let (manuscript_store, manuscript_error) =
        match manuscript::ManuscriptStore::open(std::path::Path::new(":memory:")) {
            Ok(store) => (Some(store), None),
            Err(error) => (None, Some(format!("稿件库打开失败：{error:#}"))),
        };
    #[cfg(feature = "ai-workbench")]
    let (knowledge_store, knowledge_error) =
        match knowledge::KnowledgeStore::open(std::path::Path::new(":memory:")) {
            Ok(store) => (Some(store), None),
            Err(error) => (None, Some(format!("知识库打开失败：{error:#}"))),
        };
    let (lexicon_store, lexicon_error) =
        match lexicon::LexiconStore::open(std::path::Path::new(":memory:")) {
            Ok(store) => (Some(store), None),
            Err(error) => (None, Some(format!("词表库打开失败：{error:#}"))),
        };
    #[cfg(feature = "task-assistant")]
    let task_store = crate::task_assistant::Store::open(std::path::Path::new(":memory:")).ok();
    let work_plan_db = std::env::temp_dir().join(format!(
        "gongwen-work-plan-sample-{}.db",
        uuid::Uuid::new_v4()
    ));
    let work_plan_store = crate::work_plan::Store::open(&work_plan_db).ok();
    let mut app = GongwenApp {
        applied_theme: config.theme,
        omarchy_generation: theme::omarchy::generation(),
        config,
        ime,
        metrics: crate::metrics::Metrics::default(),
        print_dialog: None,
        next_print_dialog: 1,
        pending_file_dialogs: Vec::new(),
        export_session: None,
        export_quick_risk: None,
        export_quick_risk_queue: std::collections::VecDeque::new(),
        inbound_password: None,
        import_sessions: Vec::new(),
        deferred_import_password_cancels: Vec::new(),
        task_center: Default::default(),
        inbound_password_queue: std::collections::VecDeque::new(),
        manuscript_zip_password_queue: std::collections::VecDeque::new(),
        prompt_seq: 0,
        clipboard: super::clipboard::Clipboard::default(),
        send_package: None,
        send_package_export: None,
        macos_titlebar_metrics: None,
        docs,
        pdfs: Vec::new(),
        draft_pdfs: Default::default(),
        active_doc: 0,
        next_doc_key: 1,
        next_pdf_key: 1,
        draft_actions: Vec::new(),
        export_links: ExportLinks::default(),
        #[cfg(feature = "ai-workbench")]
        provider_status: std::collections::HashMap::new(),
        #[cfg(feature = "ai-workbench")]
        model_health: Default::default(),
        #[cfg(feature = "ai-workbench")]
        provider_edit: std::collections::HashSet::new(),
        #[cfg(feature = "ai-workbench")]
        model_filter: BTreeMap::new(),
        #[cfg(feature = "ai-workbench")]
        model_picker_show_all: std::collections::HashSet::new(),
        vocabulary_import_conflicts: None,
        vocabulary_export_busy: false,
        vocabulary_dirty: false,
        vocabulary_setup_name: String::new(),
        #[cfg(feature = "ai-workbench")]
        pi_calibration_rx: None,
        #[cfg(feature = "ai-workbench")]
        pi_calibration_cancel: None,
        #[cfg(feature = "ai-workbench")]
        pi_calibration_note: String::new(),
        #[cfg(feature = "ai-workbench")]
        pi_calibration_view_key: String::new(),
        #[cfg(feature = "ai-workbench")]
        pi_workspace_usage: None,
        #[cfg(feature = "ai-workbench")]
        pi_workspace_busy: false,
        #[cfg(feature = "ai-workbench")]
        pi_workspace_error: None,
        vocabulary_move: None,
        vocabulary_sort_undo: None,
        about_window_open: false,
        #[cfg(feature = "ai-workbench")]
        update_check: crate::update_check::UpdateCheckState::default(),
        quick_find: None,
        issue_ledger: crate::app::issue_ledger::IssueLedgerState::default(),
        modal_guard: crate::modal::ModalGuard::default(),
        vocabulary_filter: String::new(),
        vocabulary_selected: None,
        vocabulary_collapsed: BTreeSet::new(),
        vocabulary_delete_confirm: None,
        vocabulary_clear_confirm: false,
        proofread_page: ProofreadPageState::default(),
        manuscript_store,
        #[cfg(feature = "task-assistant")]
        task_store,
        #[cfg(feature = "task-assistant")]
        task_error: None,
        #[cfg(feature = "task-assistant")]
        task_ui: crate::task_ui::State::default(),
        #[cfg(feature = "task-assistant")]
        work_plan_store,
        #[cfg(feature = "task-assistant")]
        work_plan_ui: crate::work_plan_ui::State::default(),
        #[cfg(feature = "task-assistant")]
        manuscript_section: crate::app::work_plan::ManuscriptSection::Manuscripts,
        #[cfg(feature = "ai-workbench")]
        task_extraction_rx: None,
        #[cfg(feature = "ai-workbench")]
        task_fill_rx: None,
        #[cfg(feature = "ai-workbench")]
        task_extraction_job: None,
        #[cfg(feature = "ai-workbench")]
        task_fill_job: None,
        #[cfg(feature = "ai-workbench")]
        task_auto_queue: Default::default(),
        manuscript_error,
        manuscript_filter: ManuscriptFilter::default(),
        manuscript_applied: None,
        manuscript_dirty: true,
        manuscript_rows: Vec::new(),
        manuscript_selected: BTreeSet::new(),
        manuscript_count: [0; 4],
        manuscript_delete_confirm: None,
        manuscript_publish_confirm: None,
        manuscript_row_click: None,
        manuscript_active_row: None,
        manuscript_batch_delete: None,
        manuscript_pdf_export_busy: false,
        manuscript_package_export_busy: false,
        manuscript_disposal: None,
        manuscript_zip_password: None,
        remembered_zip_password: None,
        manuscript_archive_pending: None,
        manuscript_archive_job: None,
        manuscript_attachment_busy: false,
        manuscript_detail: None,
        manuscript_detail_delete_pdf: None,
        manuscript_import_preview: None,
        manuscript_import_busy: false,
        manuscript_pending_heads: Vec::new(),
        manuscript_filter_edited_at: None,
        pending_imports: Default::default(),
        pending_package_staging: Default::default(),
        package_staging_busy: false,
        pending_document_imports: Default::default(),
        document_import_book: Default::default(),
        document_import_busy: false,
        import_preparation: None,
        import_auto_probe: None,
        active_import: None,
        _instance: None,
        vault_locked: false,
        last_activity_secs: 0.0,
        lock_requested: false,
        force_relock: false,
        enable_encrypt_requested: false,
        vault_page: Default::default(),
        environment_draft,
        environment_summary: String::new(),
        environment_preview: String::new(),
        save_environment_requested: false,
        settings_dirty: false,
        #[cfg(feature = "ai-workbench")]
        ai_dirty: false,
        settings_baseline: None,
        settings_baseline_generation: 0,
        #[cfg(feature = "ai-workbench")]
        ai_baseline: None,
        #[cfg(feature = "ai-workbench")]
        ai_baseline_generation: 0,
        print_jobs_in_flight: 0,
        forwarded_requests: None,
        pending_merge: None,
        version_commit: None,
        version_diff: None,
        version_switch: None,
        switch_after_commit: None,
        revert_confirm: None,
        manuscript_versions: Vec::new(),
        manuscript_package_titles: Vec::new(),
        manuscript_referrers: Vec::new(),
        config_versions_open: false,
        config_apply_confirm: None,
        tabs: vec![TabRef::Doc(0)],
        active_tab: 0,
        close_confirm: None,
        close_confirm_running: false,
        exit_prompt: None,
        exit_confirmed: false,
        last_autosave: std::time::Instant::now(),
        last_autosave_dispatch: std::time::Instant::now() - std::time::Duration::from_secs(60),
        autosave_in_flight: false,
        autosave_requested: false,
        status: "样张数据 · 仅用于界面检查".into(),
        config_recovered_from: None,
        crash_report_pending: None,
        backup_busy: false,
        backup_restore_running: false,
        backup_restore_password: None,
        backup_restore_prompt: None,
        backup_restore_result: None,
        backup_restore_error: None,
        content_clear_confirm: false,
        #[cfg(feature = "ai-workbench")]
        busy: false,
        sender,
        receiver,
        #[cfg(feature = "ai-workbench")]
        knowledge_store,
        #[cfg(feature = "ai-workbench")]
        knowledge_error,
        #[cfg(feature = "ai-workbench")]
        wiki_store: None,
        #[cfg(feature = "ai-workbench")]
        wiki_error: None,
        #[cfg(feature = "ai-workbench")]
        wiki: Default::default(),
        #[cfg(feature = "ai-workbench")]
        wiki_frame_rx: None,
        #[cfg(feature = "ai-workbench")]
        wiki_frame_job: None,
        #[cfg(feature = "ai-workbench")]
        wiki_write_rx: None,
        #[cfg(feature = "ai-workbench")]
        wiki_write_job: None,
        #[cfg(feature = "ai-workbench")]
        wiki_doc_status: Default::default(),
        #[cfg(feature = "ai-workbench")]
        wiki_seen_doc_ids: None,
        #[cfg(feature = "ai-workbench")]
        wiki_new_doc_tip: None,
        #[cfg(feature = "ai-workbench")]
        wiki_circle: None,
        #[cfg(feature = "ai-workbench")]
        knowledge_docs: Vec::new(),
        #[cfg(feature = "ai-workbench")]
        knowledge_chunk_count: 0,
        #[cfg(feature = "ai-workbench")]
        knowledge_retrieval_elapsed: None,
        #[cfg(feature = "ai-workbench")]
        knowledge_filter_kind: None,
        #[cfg(feature = "ai-workbench")]
        knowledge_dirty: true,
        #[cfg(feature = "ai-workbench")]
        knowledge_delete_confirm: None,
        #[cfg(feature = "ai-workbench")]
        knowledge_list: Default::default(),
        #[cfg(feature = "ai-workbench")]
        knowledge_index_progress: None,
        #[cfg(feature = "ai-workbench")]
        knowledge_progress_verb: "正在建立索引",
        #[cfg(feature = "ai-workbench")]
        knowledge_index_result: None,
        #[cfg(feature = "ai-workbench")]
        knowledge_unindexed: 0,
        #[cfg(feature = "ai-workbench")]
        knowledge_test_query: String::new(),
        #[cfg(feature = "ai-workbench")]
        knowledge_test_results: Vec::new(),
        #[cfg(feature = "ai-workbench")]
        knowledge_local_results: Vec::new(),
        #[cfg(feature = "ai-workbench")]
        knowledge_local_backfill_started: false,
        #[cfg(feature = "ai-workbench")]
        knowledge_mode: KnowledgeMode::default(),
        #[cfg(feature = "ai-workbench")]
        knowledge_qa_history: Vec::new(),
        #[cfg(feature = "ai-workbench")]
        knowledge_qa_pending: None,
        #[cfg(feature = "ai-workbench")]
        knowledge_search_warnings: Vec::new(),
        #[cfg(feature = "ai-workbench")]
        knowledge_indexed_manuscripts: std::collections::HashSet::new(),
        #[cfg(feature = "ai-workbench")]
        knowledge_embed_models: Vec::new(),
        #[cfg(feature = "ai-workbench")]
        knowledge_busy: false,
        #[cfg(feature = "ai-workbench")]
        knowledge_import: None,
        lexicon_store,
        lexicon_error,
        lexicon_stats: lexicon::LexiconStats::default(),
        lexicon_terms: Vec::new(),
        lexicon_filter: lexicon::TermFilter::default(),
        lexicon_review: lexicon::ReviewView::default(),
        lexicon_dirty: true,
        lexicon_busy: false,
        lexicon_scan_options: lexicon::scan::ScanOptions::default(),
        lexicon_scan_progress: None,
        lexicon_scan_result: None,
        lexicon_export: lexicon::export::ExportOptions::default(),
        lexicon_preview: None,
        ime_lexicon_changed_at: None,
        lexicon_export_result: None,
        lexicon_new_term: String::new(),
        lexicon_clear_confirm: false,
        system_fonts: Vec::new(),
        system_fonts_busy: false,
        system_fonts_scanned: false,
        font_filter: BTreeMap::new(),
        last_content_tab: None,
        settings_section: SettingsSection::default(),
        #[cfg(feature = "ai-workbench")]
        ai_section: AiSection::default(),
        #[cfg(feature = "ai-workbench")]
        agent_settings: Default::default(),
        #[cfg(feature = "ai-workbench")]
        styles_page: Default::default(),
        #[cfg(feature = "ai-workbench")]
        rerank_verify_busy: false,
        #[cfg(feature = "ai-workbench")]
        rerank_verify_result: None,
        #[cfg(feature = "ai-workbench")]
        knowledge_preview: None,
    };
    app.manuscript_dirty = false;
    app.manuscript_applied = Some(app.manuscript_filter.clone());
    for (i, title) in [
        "年度工作总结",
        "研究报告全格式测试",
        "公文助手表格格式测试合集",
        "政策研究材料",
        "会议纪要",
        "附件边界测试",
        "数学公式排版测试",
    ]
    .iter()
    .enumerate()
    {
        app.manuscript_rows.push(manuscript::ManuscriptRow {
            id: i as i64 + 1,
            title: (*title).into(),
            kind: TemplateKind::ResearchReport,
            status: ManuscriptStatus::Draft,
            security_level: "内部".into(),
            doc_number: String::new(),
            doc_date: "2026-10-09".into(),
            updated_at: "2026-10-09 12:30:00".into(),
            archived_at: None,
        });
    }
    app.manuscript_count = [0, 7, 0, 0];
    #[cfg(feature = "ai-workbench")]
    {
        app.knowledge_dirty = false;
        for (i, title) in [
            "地震",
            "国际传播研究",
            "战略叙事：传播权力与世界秩序",
            "政策研究资料",
            "语言与权力",
            "公共管理案例",
            "组织行为研究",
            "作者的话",
        ]
        .iter()
        .enumerate()
        {
            app.knowledge_docs.push(knowledge::KnowledgeDocRow {
                id: i as i64 + 1,
                source: "external".into(),
                source_manuscript_id: None,
                source_path: String::new(),
                kind: TemplateKind::ResearchReport,
                title: (*title).into(),
                chunk_count: 132 + i as i64 * 17,
                embed_model: "sample".into(),
                created_at: "2026-10-09".into(),
                updated_at: "2026-10-09".into(),
            });
        }
        app.knowledge_chunk_count = 1848;
        app.knowledge_list.selected.insert(2);
    }
    for name in [
        "政策研究",
        "规范管理",
        "信息公开",
        "年度总结",
        "基层治理",
        "公共服务",
        "风险防控",
        "协同机制",
    ]
    .iter()
    {
        app.lexicon_store
            .as_mut()
            .unwrap()
            .add_manual(name)
            .unwrap();
    }
    app.refresh_lexicon();
    app.config.vocabulary.push(VocabularyEntry {
        id: 1,
        category: VocabularyCategory::Unit,
        code: "01".into(),
        canonical: "政策研究办公室".into(),
        duties: "政策研究、综合协调、材料报送".into(),
        ..Default::default()
    });
    for (i, name) in [
        "欧阳景澄",
        "陈景澄",
        "陈知远",
        "欧阳知远",
        "陈若衡",
        "欧阳若衡",
    ]
    .iter()
    .enumerate()
    {
        app.config.vocabulary.push(VocabularyEntry {
            id: i as u64 + 2,
            category: VocabularyCategory::Person,
            canonical: (*name).into(),
            unit: "01".into(),
            position: "政策顾问".into(),
            phone: format!("62000{}", i + 1),
            profile: "负责政策研究与资料整理，参与综合材料起草和专题分析。".into(),
            ..Default::default()
        });
    }
    units::normalize(&mut app.config.vocabulary);
    app.vocabulary_selected = Some(2);
    app
}

#[cfg(feature = "ai-workbench")]
fn seed_issue_ledger(app: &mut GongwenApp) {
    if let Some(store) = app.manuscript_store.as_mut() {
        use crate::manuscript::ledger::NewIssue;
        use crate::platform::doc::NumberingScheme;
        for (scheme, serial, title, status) in [
            (
                NumberingScheme::Letter,
                "1",
                "关于做好年度总结的通知",
                "used",
            ),
            (
                NumberingScheme::Letter,
                "3",
                "关于开展专项检查的通知",
                "used",
            ),
            (
                NumberingScheme::Approval,
                "1",
                "关于采购办公设备的请示",
                "used",
            ),
            (
                NumberingScheme::Approval,
                "2",
                "关于调整值班安排的请示",
                "reserved",
            ),
            (NumberingScheme::Minutes, "1", "局长办公会议纪要", "used"),
        ] {
            let _ = store.add_manual_issue(&NewIssue {
                unit: "政策研究办公室".into(),
                scheme,
                code: match scheme {
                    NumberingScheme::Letter => "某政函",
                    NumberingScheme::Approval => "某政呈",
                    NumberingScheme::Minutes => "某纪",
                }
                .into(),
                year: "2026".into(),
                serial: serial.into(),
                title: title.into(),
                doc_date: "2026-03-18".into(),
                security: "内部".into(),
                status: status.into(),
                note: String::new(),
            });
        }
    }
}

#[test]
#[ignore = "出五个管理页样张，手动跑"]
#[cfg(feature = "ai-workbench")]
fn smartisan_management_samples() {
    let ctx = egui::Context::default();
    theme::set_current(crate::models::ThemeName::Smartisan);
    theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
    theme::configure_icons(&ctx);
    theme::configure_style(&ctx);
    ctx.set_pixels_per_point(1.0);
    let mut app = fixture();
    seed_issue_ledger(&mut app);
    let mut canvas = crate::ui_snapshot::Canvas::default();
    for (index, (page, stem)) in [
        (NavPage::Manuscript, "manuscript"),
        (NavPage::IssueLedger, "issue-ledger"),
        (NavPage::IssueLedger, "issue-ledger-detail"),
        (NavPage::IssueLedger, "issue-ledger-add"),
        (NavPage::IssueLedger, "issue-ledger-problems"),
        (NavPage::Vocabulary, "vocabulary"),
        (NavPage::Proofread, "proofread"),
        (NavPage::Lexicon, "lexicon"),
        (NavPage::Knowledge, "knowledge"),
        (NavPage::ImeTable, "ime-table"),
        (NavPage::ImeTable, "ime-table-narrow"),
        (NavPage::Vocabulary, "vocabulary-narrow"),
        (NavPage::Manuscript, "manuscript-narrow"),
    ]
    .into_iter()
    .enumerate()
    {
        let size = egui::vec2(
            if stem.ends_with("narrow") {
                760.0
            } else {
                1280.0
            },
            820.0,
        );
        app.tabs = vec![TabRef::Page(page), TabRef::Doc(0)];
        app.active_tab = 0;
        match stem {
            "issue-ledger-detail" => app.issue_ledger.select_entry(1),
            "issue-ledger-add" => {
                let vocabulary = app.config.vocabulary.clone();
                app.issue_ledger.open_compose(&vocabulary);
            }
            "issue-ledger-problems" => app.issue_ledger.open_problems(),
            _ => {}
        }
        for frame in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(index as f64 * 4.0 + frame as f64),
                    ..Default::default()
                },
                |ui| {
                    egui::Panel::top("sample_chrome")
                        .show_separator_line(false)
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| app.window_titlebar(ui));
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| {
                            theme::smartisan::management_page(ui, |ui| match page {
                                NavPage::Manuscript => app.manuscript_ui(ui),
                                NavPage::IssueLedger => app.issue_ledger_page(ui),
                                NavPage::Vocabulary => app.vocabulary_ui(ui),
                                NavPage::Proofread => app.proofread_ui(ui),
                                NavPage::Lexicon => crate::lexicon_ui::lexicon_ui(&mut app, ui),
                                NavPage::Knowledge => {
                                    crate::knowledge_ui::knowledge_ui(&mut app, ui)
                                }
                                NavPage::ImeTable => {
                                    app.ime.page_ui(ui);
                                }
                                _ => unreachable!(),
                            });
                        });
                },
            );
            if frame < 2 {
                canvas.absorb(&mut output.textures_delta);
            } else {
                let mut output = output;
                output.textures_delta.clear();
                canvas.render(
                    &ctx,
                    output,
                    size,
                    theme::canvas(),
                    std::path::Path::new(&format!("tmp/smartisan-{stem}.png")),
                );
            }
        }
    }
    theme::set_current(crate::models::ThemeName::default());
}

#[test]
#[ignore = "出起草页取号卡样张，手动跑"]
#[cfg(feature = "ai-workbench")]
fn smartisan_draft_ledger_hint_sample() {
    let ctx = egui::Context::default();
    theme::set_current(crate::models::ThemeName::Smartisan);
    theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
    theme::configure_icons(&ctx);
    theme::configure_style(&ctx);
    ctx.set_pixels_per_point(1.0);
    let mut app = fixture();
    seed_issue_ledger(&mut app);
    let unit = app
        .config
        .vocabulary
        .iter()
        .find(|entry| entry.category == VocabularyCategory::Unit)
        .map(|entry| entry.key())
        .expect("fixture unit");
    {
        let doc = &mut app.docs[0];
        doc.draft.kind = crate::models::TemplateKind::OfficialLetter;
        doc.draft.profile = crate::models::TemplateProfile::for_kind(doc.draft.kind);
        doc.draft.profile.issuing_unit = unit;
        doc.draft.profile.department_code = "某政函".into();
        doc.draft.profile.document_year = "2026".into();
        doc.draft.profile.letter_version = crate::models::LetterVersion::Formal;
        doc.form_collapsed = false;
    }
    app.tabs = vec![TabRef::Doc(0)];
    app.active_tab = 0;
    let size = egui::vec2(1280.0, 820.0);
    let mut canvas = crate::ui_snapshot::Canvas::default();
    for frame in 0..4 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                time: Some(frame as f64),
                ..Default::default()
            },
            |ui| {
                egui::Panel::top("sample_chrome")
                    .show_separator_line(false)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| app.window_titlebar(ui));
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        app.draft_page().create_ui(ui);
                    });
            },
        );
        if frame < 3 {
            canvas.absorb(&mut output.textures_delta);
        } else {
            let mut output = output;
            output.textures_delta.clear();
            canvas.render(
                &ctx,
                output,
                size,
                theme::canvas(),
                std::path::Path::new("tmp/smartisan-draft-hint.png"),
            );
        }
    }
    theme::set_current(crate::models::ThemeName::default());
}

#[test]
#[ignore = "出界面主题设置样张，手动跑"]
fn theme_settings_samples() {
    let ctx = egui::Context::default();
    theme::set_current(crate::models::ThemeName::default());
    theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
    theme::configure_icons(&ctx);
    theme::configure_style(&ctx);
    ctx.set_pixels_per_point(1.0);
    let mut app = fixture();
    app.config.theme_follows_system = true;
    app.config.ui_scale = 1.2;
    let mut canvas = crate::ui_snapshot::Canvas::default();
    for (stem, system) in [
        ("theme-settings-light", egui::Theme::Light),
        ("theme-settings-dark", egui::Theme::Dark),
    ] {
        let size = egui::vec2(1000.0, 820.0);
        for frame in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    system_theme: Some(system),
                    time: Some(frame as f64),
                    ..Default::default()
                },
                |ui| {
                    app.sync_system_theme(ui.ctx());
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.fill(theme::surface()))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                app.theme_settings_ui(ui);
                            });
                        });
                },
            );
            if frame < 2 {
                canvas.absorb(&mut output.textures_delta);
            } else {
                let mut output = output;
                output.textures_delta.clear();
                canvas.render(
                    &ctx,
                    output,
                    size,
                    theme::canvas(),
                    std::path::Path::new(&format!("tmp/{stem}.png")),
                );
            }
        }
    }
    theme::set_current(crate::models::ThemeName::default());
}

/// 使用正式标题栏和标签事件入口出图，检查文稿工具按钮与页面标签之间的层次。
#[test]
#[ignore = "出文稿顶部样张，手动跑"]
#[cfg(feature = "ai-workbench")]
fn smartisan_document_chrome_samples() {
    let ctx = egui::Context::default();
    theme::set_current(crate::models::ThemeName::Smartisan);
    theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
    theme::configure_icons(&ctx);
    theme::configure_style(&ctx);
    let mut app = fixture();
    app.tabs = vec![TabRef::Page(NavPage::Manuscript), TabRef::Doc(0)];
    app.active_tab = 1;
    app.docs[0].draft.title_hint = "认知战前沿理论：概念之争、本体论转向与可计算化".into();
    app.docs[0].draft.kind = TemplateKind::ResearchReport;
    app.docs[0].generated_markdown =
        "# 认知战前沿理论：概念之争、本体论转向与可计算化\n\n研究材料样张。".into();
    app.config.ribbon_tab = crate::models::RibbonTab::Output;
    let mut canvas = crate::ui_snapshot::Canvas::default();
    for (width, scale, crowded) in [
        (1280.0, 1.0, false),
        (2048.0, 1.0, false),
        (760.0, 1.0, true),
        (900.0, 1.0, true),
        (1280.0, 1.25, true),
        (1280.0, 1.5, false),
        (1280.0, 2.0, false),
    ] {
        app.tabs.truncate(2);
        if crowded {
            app.tabs.extend([
                TabRef::Page(NavPage::Vocabulary),
                TabRef::Page(NavPage::Knowledge),
                TabRef::Page(NavPage::Proofread),
            ]);
        }
        let size = egui::vec2(width, 185.0);
        ctx.set_pixels_per_point(scale);
        for frame in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    egui::Panel::top("chrome_rail")
                        .show_separator_line(false)
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| app.window_titlebar(ui));
                    egui::Panel::top("chrome_ribbon")
                        .show_separator_line(false)
                        .frame(theme::panel(theme::surface(), 10))
                        .show(ui, |ui| app.draft_page().ribbon(ui));
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.fill(theme::surface()))
                        .show(ui, |_| {});
                },
            );
            if frame < 2 {
                canvas.absorb(&mut output.textures_delta);
            } else {
                let mut output = output;
                output.textures_delta.clear();
                canvas.render(
                    &ctx,
                    output,
                    size,
                    theme::canvas(),
                    std::path::Path::new(&format!(
                        "tmp/smartisan-chrome-{width}-{}.png",
                        (scale * 100.0) as u32
                    )),
                );
            }
        }
    }
    theme::set_current(crate::models::ThemeName::default());
}
/// 个人任务助手原生样张：1280px 与窄屏布局，使用内存库和真实页面函数。
#[test]
#[ignore = "生成任务助手界面样张，供人工目视检查"]
#[cfg(feature = "ai-workbench")]
fn task_assistant_samples() {
    let ctx = egui::Context::default();
    theme::set_current(crate::models::ThemeName::Smartisan);
    theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
    theme::configure_icons(&ctx);
    theme::configure_style(&ctx);
    let mut app = fixture();
    app.config.vocabulary = vec![
        VocabularyEntry {
            id: 1,
            category: VocabularyCategory::Unit,
            canonical: "办公室".into(),
            code: "0001".into(),
            abbr: "办公室".into(),
            ..Default::default()
        },
        VocabularyEntry {
            id: 2,
            category: VocabularyCategory::Unit,
            canonical: "信息中心".into(),
            code: "0002".into(),
            abbr: "信息中心".into(),
            ..Default::default()
        },
        VocabularyEntry {
            id: 11,
            category: VocabularyCategory::Person,
            canonical: "张宁".into(),
            position: "主任".into(),
            unit: "0001".into(),
            ..Default::default()
        },
        VocabularyEntry {
            id: 12,
            category: VocabularyCategory::Person,
            canonical: "李明".into(),
            position: "处长".into(),
            unit: "0002".into(),
            ..Default::default()
        },
    ];
    let mut parent = crate::task_assistant::Task::blank();
    parent.name = "跨部门专项推进与验收准备工作任务".into();
    parent.owner_id = Some(11);
    parent.owner_name = "张宁".into();
    parent.progress = "试点已启动".into();
    parent.risks = "个别单位反馈滞后；逐一提醒并预留两天补报".into();
    parent.next_step = "汇总各单位意见并形成验收清单".into();
    parent.deadline = Some("2026-11-30".into());
    let mut child = crate::task_assistant::Task::blank();
    child.name = "收集试点单位反馈".into();
    child.owner_id = Some(12);
    child.owner_name = "李明".into();
    child.progress = "已收到两家单位反馈".into();
    child.parent_id = Some(parent.id.clone());
    child.needs_review = true;
    child.next_step = "催报三家未交单位".into();
    child.deadline = Some(
        (crate::time_util::Local::now().date_naive() - crate::time_util::Duration::days(2))
            .format("%Y-%m-%d")
            .to_string(),
    );
    let mut other = crate::task_assistant::Task::blank();
    other.name = "数字政府建设年度总结".into();
    other.progress = "正在汇总年度数据".into();
    other.status = crate::task_assistant::Status::Waiting;
    if let Some(store) = app.task_store.as_mut() {
        store.add_category("专项推进").unwrap();
        parent.category = "专项推进".into();
        store.save(&parent, "创建", "样张数据").unwrap();
        store.save(&child, "创建", "样张数据").unwrap();
        store.save(&other, "创建", "样张数据").unwrap();
        store
            .record_progress(&child.id, "已收到两家单位反馈")
            .unwrap();
        let source =
            "会议要求：信息中心于11月5日前报送试点数据。办公室牵头起草数字政府建设年度总结。";
        let proposal = |kind: &str, task_id: Option<String>, evidence: &str| {
            crate::task_assistant::extract::Proposal {
                kind: kind.into(),
                task_id,
                name: None,
                goal: None,
                owner: None,
                owner_id: None,
                owner_identity: String::new(),
                progress: None,
                risks: None,
                next_step: None,
                deadline: None,
                collaborators: None,
                speaker: None,
                about: None,
                note: None,
                evidence: evidence.into(),
            }
        };
        let mut deadline = proposal(
            "deadline",
            Some(child.id.clone()),
            "信息中心于11月5日前报送试点数据",
        );
        deadline.deadline = Some("2026-11-05".into());
        let mut fresh = proposal("new_task", None, "办公室牵头起草数字政府建设年度总结");
        fresh.name = Some("起草数字政府建设年度总结".into());
        fresh.owner = Some("张宁".into());
        fresh.progress = Some("已牵头启动".into());
        fresh.owner_id = Some(11);
        let tasks = store.list(false).unwrap();
        store
            .commit_extraction(
                "调度会纪要",
                source,
                "sample",
                "pasted",
                &[deadline, fresh],
                &tasks,
            )
            .unwrap();
    }
    app.task_ui.selected = Some(child.id.clone());
    app.tabs = vec![TabRef::Page(NavPage::TaskAssistant)];
    app.active_tab = 0;
    let mut canvas = crate::ui_snapshot::Canvas::default();
    use crate::task_ui::View;
    let material = app
        .task_store
        .as_ref()
        .unwrap()
        .sources()
        .unwrap()
        .remove(0);
    for (index, (width, editing, view, filling)) in [
        (1280.0, false, View::Active, false),
        (1280.0, true, View::Active, false),
        (1280.0, false, View::Inbox, false),
        (1280.0, false, View::Materials, false),
        (900.0, false, View::Active, false),
        (760.0, true, View::Active, false),
        (600.0, false, View::Active, false),
        (600.0, false, View::Materials, false),
        (1280.0, false, View::Active, true),
        (760.0, false, View::Active, true),
    ]
    .into_iter()
    .enumerate()
    {
        app.task_ui = crate::task_ui::State::default();
        app.task_ui.selected = Some(child.id.clone());
        app.task_ui.view = view;
        if view == View::Inbox {
            // 粘贴了识别过的材料：卡片给出查看与重新识别；成功提示浮在底部，不挤动三栏。
            app.task_ui.source_text = "（与上次相同的调度会纪要原文）".into();
            app.task_ui.known_source = Some(material.clone());
            app.task_ui.notice = Some("已采纳建议，任务已更新".into());
        }
        if view == View::Materials {
            app.task_ui.material_selected = Some(material.id.clone());
        }
        if width == 600.0 && view == View::Active {
            // 窄窗口顺带看一眼「当前进展」就地更新的样子。
            app.task_ui.progress_editing = Some(child.id.clone());
        }
        app.task_ui.draft = if editing {
            app.task_store
                .as_ref()
                .unwrap()
                .list(true)
                .unwrap()
                .into_iter()
                .find(|t| t.id == child.id)
        } else {
            None
        };
        if filling {
            use crate::task_assistant::extract::{Fill, FilledValue};
            let source = "办公室要求形成方案报审，下一步征求各科室意见。另安排会议筹备。";
            let mut draft = crate::task_assistant::Task::blank();
            draft.owner_id = Some(11);
            draft.owner_name = "张宁".into();
            app.task_ui.fill_text = source.into();
            let value = |value: &str| {
                Some(FilledValue {
                    value: value.into(),
                    evidence: "办公室要求形成方案报审".into(),
                })
            };
            crate::task_ui::apply_fill(
                &mut app.task_ui,
                &mut draft,
                Fill {
                    name: value("形成方案报审"),
                    owner: None,
                    progress: value("形成方案报审"),
                    risks: None,
                    next_step: Some(FilledValue {
                        value: "征求各科室意见".into(),
                        evidence: "下一步征求各科室意见".into(),
                    }),
                    others: 1,
                    dropped: 1,
                    ..Default::default()
                },
                &app.config.vocabulary,
            );
            app.task_ui.draft = Some(draft);
        }
        let size = egui::vec2(width, 900.0);
        for frame in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some((index * 4 + frame) as f64),
                    ..Default::default()
                },
                |ui| {
                    theme::smartisan::management_page(ui, |ui| {
                        crate::task_ui::show(
                            ui,
                            app.task_store.as_mut(),
                            app.knowledge_store.as_mut(),
                            &app.config.vocabulary,
                            &mut app.task_ui,
                        )
                    });
                },
            );
            if frame < 2 {
                canvas.absorb(&mut output.textures_delta)
            } else {
                canvas.render(
                    &ctx,
                    output,
                    size,
                    theme::canvas(),
                    std::path::Path::new(&format!(
                        "tmp/task-assistant-{width}{}.png",
                        if filling {
                            "-fill"
                        } else if editing {
                            "-edit"
                        } else if view == View::Inbox {
                            "-inbox"
                        } else if view == View::Materials {
                            "-materials"
                        } else {
                            ""
                        }
                    )),
                );
            }
        }
    }
    theme::set_current(crate::models::ThemeName::default());
}

/// 工作计划标签页原生样张：只读分析视图（路线图、周台账、按任务看周）与弹窗编辑。
#[test]
#[ignore = "生成工作计划界面样张，供人工目视检查"]
#[cfg(feature = "task-assistant")]
fn work_plan_samples() {
    let ctx = egui::Context::default();
    theme::set_current(crate::models::ThemeName::Smartisan);
    theme::configure_fonts(&ctx, &crate::models::FontConfig::default());
    theme::configure_icons(&ctx);
    theme::configure_style(&ctx);
    let mut app = fixture();
    let road_bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/work-plan/路线图测试样例.xlsx"
    ))
    .unwrap();
    let road_doc = match crate::work_plan::xlsx::parse_import(&road_bytes)
        .unwrap()
        .doc
    {
        crate::work_plan::ImportedDoc::Roadmap(doc) => *doc,
        _ => panic!("应是路线图"),
    };
    let week_bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/work-plan/周报表测试样例.xlsx"
    ))
    .unwrap();
    let week_doc = match crate::work_plan::xlsx::parse_import(&week_bytes)
        .unwrap()
        .doc
    {
        crate::work_plan::ImportedDoc::Weekly(doc) => *doc,
        _ => panic!("应是周工作报表"),
    };
    let (road_ms, week_ms) = {
        let store = app.work_plan_store.as_mut().unwrap();
        let mut road = store.import_roadmap(road_doc).unwrap();
        // 勾一条检验标准，让样张同时覆盖勾选态与「部分达成 → 进行中」。
        if let Some(node) = road
            .categories
            .first_mut()
            .and_then(|c| c.tasks.first_mut())
            .and_then(|t| t.nodes.first_mut())
            && !node.acceptance_items.is_empty()
        {
            node.acceptance_items[0].done = true;
            node.sync_acceptance_text();
            node.status = node.effective_status();
            store.save_roadmap(&mut road).unwrap();
        }
        let week = store.import_weekly(week_doc).unwrap();
        (road.manuscript_id, week.manuscript_id)
    };
    app.tabs = vec![TabRef::Page(NavPage::Manuscript)];
    app.active_tab = 0;
    let mut canvas = crate::ui_snapshot::Canvas::default();
    let scenes: &[(&str, f32, f32)] = &[
        ("library", 1280.0, 900.0),
        ("library_weekly", 1280.0, 900.0),
        ("import_preview", 1280.0, 900.0),
        ("import_weekly", 1280.0, 900.0),
        ("road", 1280.0, 900.0),
        ("road_gantt", 1280.0, 900.0),
        ("road_matrix", 1280.0, 900.0),
        ("road_kanban", 1280.0, 900.0),
        ("road_kanban_expanded", 1280.0, 900.0),
        ("road_empty_task", 1280.0, 900.0),
        ("road_wrap", 1280.0, 900.0),
        ("week", 1280.0, 900.0),
        ("week_wrap", 1280.0, 900.0),
        ("matrix", 1280.0, 900.0),
        ("matrix_wrap", 1280.0, 900.0),
        ("timeline", 1280.0, 900.0),
        ("timeline_wrap", 1280.0, 900.0),
        ("owner", 1280.0, 900.0),
        ("owner_focus", 1280.0, 900.0),
        ("node_modal", 1280.0, 900.0),
        ("road_node_new_modal", 1280.0, 900.0),
        ("road_node_copy_modal", 1280.0, 900.0),
        ("road_node_delete_modal", 1280.0, 900.0),
        ("week_modal", 1280.0, 900.0),
        ("week_copy_modal", 1280.0, 900.0),
        ("week_delete_modal", 1280.0, 900.0),
        ("road_meta_modal", 1280.0, 900.0),
        ("road_category_modal", 1280.0, 900.0),
        ("road_task_modal", 1280.0, 900.0),
        ("week_meta_modal", 1280.0, 900.0),
        ("week_group_modal", 1280.0, 900.0),
        ("week_group_manage_modal", 1280.0, 900.0),
        ("versions_modal", 1280.0, 900.0),
        ("export_modal", 1280.0, 900.0),
        ("road_compact", 840.0, 578.0),
        ("road_gantt_compact", 840.0, 578.0),
        ("road_matrix_compact", 840.0, 578.0),
        ("road_kanban_compact", 840.0, 578.0),
        ("road_kanban_expanded_compact", 840.0, 578.0),
        ("road_empty_task_compact", 840.0, 578.0),
        ("road_wrap_compact", 840.0, 578.0),
        ("week_compact", 840.0, 578.0),
        ("week_wrap_compact", 840.0, 578.0),
        ("matrix_compact", 840.0, 578.0),
        ("matrix_wrap_compact", 840.0, 578.0),
        ("timeline_compact", 840.0, 578.0),
        ("timeline_wrap_compact", 840.0, 578.0),
        ("owner_compact", 840.0, 578.0),
        ("owner_focus_compact", 840.0, 578.0),
        ("node_modal_compact", 840.0, 578.0),
        ("road_node_new_modal_compact", 840.0, 578.0),
        ("road_node_copy_modal_compact", 840.0, 578.0),
        ("road_node_delete_modal_compact", 840.0, 578.0),
        ("week_modal_compact", 840.0, 578.0),
        ("week_copy_modal_compact", 840.0, 578.0),
        ("week_delete_modal_compact", 840.0, 578.0),
        ("export_modal_compact", 840.0, 578.0),
    ];
    let only = std::env::var("WORK_PLAN_SAMPLES_ONLY").ok();
    for (index, &(scene, width, height)) in scenes.iter().enumerate() {
        if only
            .as_deref()
            .is_some_and(|filter| !scene.contains(filter))
        {
            continue;
        }
        let base = scene.strip_suffix("_compact").unwrap_or(scene);
        app.work_plan_ui = crate::work_plan_ui::State::default();
        app.manuscript_section = work_plan::ManuscriptSection::Manuscripts;
        match base {
            "library" | "import_preview" | "library_weekly" | "import_weekly" => {
                app.tabs = vec![TabRef::Page(NavPage::Manuscript)];
                app.active_tab = 0;
                let weekly = matches!(base, "library_weekly" | "import_weekly");
                app.manuscript_section = if weekly {
                    work_plan::ManuscriptSection::Weekly
                } else {
                    work_plan::ManuscriptSection::Roadmap
                };
                if base == "import_preview" {
                    app.work_plan_ui.import_preview =
                        Some(crate::work_plan::xlsx::parse_import(&road_bytes).unwrap());
                } else if base == "import_weekly" {
                    app.work_plan_ui.import_preview =
                        Some(crate::work_plan::xlsx::parse_import(&week_bytes).unwrap());
                }
            }
            "road"
            | "road_empty_task"
            | "road_wrap"
            | "road_gantt"
            | "road_matrix"
            | "road_kanban"
            | "road_kanban_expanded" => {
                app.tabs = vec![TabRef::Plan(road_ms)];
                app.active_tab = 0;
                app.work_plan_ui.debug_open = Some("road_wrap");
                if base == "road_empty_task" {
                    app.work_plan_ui.debug_open = Some("road_empty_task");
                } else if base == "road" {
                    app.work_plan_ui.debug_open = None;
                } else if matches!(
                    base,
                    "road_gantt" | "road_matrix" | "road_kanban" | "road_kanban_expanded"
                ) {
                    app.work_plan_ui.debug_open = Some(base);
                }
            }
            "week" | "week_wrap" | "matrix" | "matrix_wrap" | "timeline" | "timeline_wrap"
            | "owner" | "owner_focus" => {
                app.tabs = vec![TabRef::Plan(week_ms)];
                app.active_tab = 0;
                match base {
                    "week" => {}
                    "week_wrap" => app.work_plan_ui.debug_open = Some("week_wrap"),
                    "matrix" => app.work_plan_ui.debug_open = Some("matrix"),
                    "matrix_wrap" => app.work_plan_ui.debug_open = Some("matrix_wrap"),
                    "timeline" => {
                        app.work_plan_ui.debug_open = Some("timeline");
                        app.work_plan_ui.debug_task_code = "1-1".into();
                    }
                    "timeline_wrap" => {
                        app.work_plan_ui.debug_open = Some("timeline_wrap");
                        app.work_plan_ui.debug_task_code = "1-1".into();
                    }
                    "owner" | "owner_focus" => app.work_plan_ui.debug_open = Some(base),
                    _ => {}
                }
            }
            "node_modal"
            | "road_node_new_modal"
            | "road_node_copy_modal"
            | "road_node_delete_modal"
            | "road_meta_modal"
            | "road_category_modal"
            | "road_task_modal" => {
                app.tabs = vec![TabRef::Plan(road_ms)];
                app.active_tab = 0;
                app.work_plan_ui.debug_open = Some(match base {
                    "node_modal" => "node_modal",
                    "road_node_new_modal" => "road_node_new_modal",
                    "road_node_copy_modal" => "road_node_copy_modal",
                    "road_node_delete_modal" => "road_node_delete_modal",
                    "road_meta_modal" => "road_meta_modal",
                    "road_category_modal" => "road_category_modal",
                    _ => "road_task_modal",
                });
            }
            "week_modal"
            | "week_meta_modal"
            | "week_group_modal"
            | "versions_modal"
            | "export_modal"
            | "week_copy_modal"
            | "week_delete_modal"
            | "week_group_manage_modal" => {
                app.tabs = vec![TabRef::Plan(week_ms)];
                app.active_tab = 0;
                app.work_plan_ui.debug_open = Some(base);
            }
            _ => {}
        }
        let size = egui::vec2(width, height);
        for frame in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some((index * 4 + frame) as f64),
                    ..Default::default()
                },
                |ui| match app.tabs.get(app.active_tab).copied() {
                    Some(TabRef::Plan(id)) => {
                        theme::smartisan::management_page(ui, |ui| app.plan_tab_ui(ui, id));
                    }
                    _ => {
                        if app.manuscript_section != work_plan::ManuscriptSection::Weekly {
                            app.manuscript_section = work_plan::ManuscriptSection::Roadmap;
                        }
                        app.manuscript_section_switch(ui);
                        let kind = match app.manuscript_section {
                            work_plan::ManuscriptSection::Weekly => {
                                crate::work_plan::DocKind::Weekly
                            }
                            _ => crate::work_plan::DocKind::Roadmap,
                        };
                        app.work_plan_library_ui(ui, kind);
                    }
                },
            );
            if frame < 2 {
                canvas.absorb(&mut output.textures_delta);
            } else {
                canvas.render(
                    &ctx,
                    output,
                    size,
                    theme::canvas(),
                    std::path::Path::new(&format!("tmp/work-plan-{scene}.png")),
                );
            }
        }
    }
    theme::set_current(crate::models::ThemeName::default());
}
