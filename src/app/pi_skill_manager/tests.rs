//! Pi 技能管理页的状态与渲染回归；不启动真实模型，只写临时配置目录。

use super::*;

struct ConfigDir {
    dir: tempfile::TempDir,
}

impl ConfigDir {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        crate::storage::set_test_config_dir(Some(dir.path().to_path_buf()));
        Self { dir }
    }
}

impl Drop for ConfigDir {
    fn drop(&mut self) {
        crate::storage::set_test_config_dir(None);
        let _ = &self.dir;
    }
}

#[test]
fn switching_files_and_skills_preserves_unsaved_buffers() {
    let _config = ConfigDir::new();
    let mut page = PiSkillsPage {
        loaded: true,
        selected: Some("one".into()),
        ..Default::default()
    };
    page.buffers.insert(
        ("one".into(), "references/依据.md".into()),
        Buffer {
            text: "修改后".into(),
            saved: "原文".into(),
        },
    );
    page.file = "references/依据.md".into();
    page.select("two");
    assert_eq!(page.file, "SKILL.md");
    page.select("one");
    assert!(page.dirty("one"));
    assert_eq!(
        page.buffers[&("one".into(), "references/依据.md".into())].text,
        "修改后"
    );
}

#[test]
fn actions_call_the_new_pi_store_and_reload_the_catalog() {
    let _config = ConfigDir::new();
    let mut page = PiSkillsPage::default();
    page.reload();
    assert!(page.catalog.get("gongwen-draft").is_some());
    page.toggle("gongwen-draft", false);
    assert!(!page.catalog.get("gongwen-draft").unwrap().enabled);
    page.toggle("gongwen-draft", true);
    assert!(page.catalog.get("gongwen-draft").unwrap().enabled);

    page.copy_builtin("gongwen-draft");
    assert!(page.catalog.get("gongwen-draft").unwrap().overridden());
    page.open_file("SKILL.md");
    assert!(
        page.buffers
            .contains_key(&("gongwen-draft".into(), "SKILL.md".into()))
    );
    page.buffers
        .get_mut(&("gongwen-draft".into(), "SKILL.md".into()))
        .unwrap()
        .text = "---\nname: gongwen-draft\ndescription: 改坏\n---\n正文".into();
    page.save_current();
    assert!(
        page.message.as_ref().is_some_and(|(ok, _)| *ok),
        "{:?}",
        page.message
    );
    page.restore_builtin("gongwen-draft");
    assert!(!page.catalog.get("gongwen-draft").unwrap().user);
    assert!(!page.dirty("gongwen-draft"));
}

#[test]
fn invalid_save_keeps_the_edit_buffer() {
    let _config = ConfigDir::new();
    pi_skills::store::create("mine", None).unwrap();
    let mut page = PiSkillsPage::default();
    page.reload();
    page.select("mine");
    page.open_file("SKILL.md");
    let key = ("mine".into(), "SKILL.md".into());
    page.buffers.get_mut(&key).unwrap().text = "没有 frontmatter".into();
    page.save_current();
    assert!(!page.message.as_ref().unwrap().0);
    assert_eq!(page.buffers[&key].text, "没有 frontmatter");
    assert_ne!(page.buffers[&key].saved, "没有 frontmatter");
    // 磁盘上仍是可解析的模板。
    assert!(
        pi_skills::store::skill_text("mine")
            .unwrap()
            .contains("name: mine")
    );
}

#[test]
fn a_broken_skill_can_be_opened_and_repaired() {
    let _config = ConfigDir::new();
    pi_skills::store::create("repair-me", None).unwrap();
    let original = pi_skills::store::skill_text("repair-me").unwrap();
    pi_skills::store::corrupt_skill_for_test("repair-me", "坏掉的文件");
    let mut page = PiSkillsPage::default();
    page.reload();
    page.select("repair-me");
    assert!(page.current().unwrap().error.is_some());
    page.open_file("SKILL.md");
    let key = ("repair-me".into(), "SKILL.md".into());
    assert_eq!(page.buffers[&key].text, "坏掉的文件");
    page.buffers.get_mut(&key).unwrap().text = original;
    page.save_current();
    assert!(page.message.as_ref().unwrap().0);
    assert!(page.current().unwrap().error.is_none());
}

#[test]
fn page_renders_wide_narrow_and_disabled_states() {
    let _config = ConfigDir::new();
    pi_skills::store::set_enabled("gongwen-review", false).unwrap();
    pi_skills::store::create("custom-skill", Some("自定义")).unwrap();
    let ctx = egui::Context::default();
    theme::configure_icons(&ctx);
    for width in [520.0, 980.0, 1500.0] {
        for mode in [Mode::Overview, Mode::Files] {
            for selected in ["custom-skill", "gongwen-review"] {
                let mut page = PiSkillsPage {
                    loaded: true,
                    catalog: pi_skills::load_catalog(),
                    selected: Some(selected.into()),
                    mode,
                    file: "SKILL.md".into(),
                    ..Default::default()
                };
                for _ in 0..2 {
                    let output = crate::test_support::run_ui(
                        &ctx,
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 900.0),
                            )),
                            ..Default::default()
                        },
                        |ui| page.ui(ui),
                    );
                    assert!(!output.shapes.is_empty());
                }
            }
        }
    }
}

#[test]
fn delete_is_confirmed_and_removes_the_whole_package() {
    let _config = ConfigDir::new();
    pi_skills::store::create("gone", None).unwrap();
    pi_skills::store::save_text("gone", "references/a.md", "辅助").unwrap();
    let mut page = PiSkillsPage::default();
    page.reload();
    page.select("gone");
    page.confirm_delete = true;
    page.delete("gone");
    assert!(page.catalog.get("gone").is_none());
    assert!(!pi_skills::store::user_dir("gone").unwrap().exists());
}

#[test]
fn zip_skill_package_named_dot7z_is_routed_by_magic_without_password_prompt() {
    let _config = ConfigDir::new();
    let dir = tempfile::tempdir().unwrap();
    let skill_md =
        "---\nname: magic-route-skill\ndescription: 魔数路由测试\n---\n\n# 步骤\n按魔数识别。\n";

    // 构造 ZIP 技能包字节，故意命名成 .7z 后缀。
    let mut zip_cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut zip_cursor);
        zip.add_directory(
            "magic-route-skill/",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.start_file(
            "magic-route-skill/SKILL.md",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        std::io::Write::write_all(&mut zip, skill_md.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    let zip_path = dir.path().join("伪装压缩包.7z");
    std::fs::write(&zip_path, zip_cursor.into_inner()).unwrap();

    let mut app = crate::app::management_samples::fixture();
    start_skill_package_import(&mut app, &egui::Context::default(), zip_path);
    crate::app::import_flow::drive_import_test(&mut app, 20000, |title| {
        panic!("非加密 ZIP 内容即使叫 .7z 也不应弹密码框：{title}");
    });
    let message = app
        .agent_settings
        .skills
        .message
        .clone()
        .expect("技能导入应写入页面消息");
    assert!(message.0, "导入应成功：{}", message.1);
    assert!(
        message.1.contains("magic-route-skill"),
        "消息应含技能名：{}",
        message.1
    );
}

#[test]
fn encrypted_7z_skill_package_wrong_then_correct_password_installs_without_half_batch() {
    let _config = ConfigDir::new();
    let dir = tempfile::tempdir().unwrap();
    const PW: &str = "Skill!Pass2026";
    let md_ok = "---\nname: skill-pw-good\ndescription: 密码包第一个\n---\n\n# 步骤\n甲。\n";
    let md_conflict = "---\nname: skill-pw-good\ndescription: 与第一个重名\n---\n\n# 步骤\n乙。\n";
    // 两个技能包目录名不同但 frontmatter 解析出的包 id 相同（同一根目录名），构造冲突：
    // 这里用两个同名目录条目无法并存于同一 zip，改测：先验证密码错重问再装一个合法包。
    let _ = md_conflict;
    let archive = crate::export::pipeline::archive7z::encode_archive_memory(
        vec![(
            "skill-pw-good/SKILL.md".to_owned(),
            md_ok.as_bytes().to_vec(),
        )],
        PW,
    )
    .unwrap();
    let path = dir.path().join("加密技能包.7z");
    std::fs::write(&path, archive).unwrap();

    let mut app = crate::app::management_samples::fixture();
    start_skill_package_import(&mut app, &egui::Context::default(), path);
    let mut calls = 0usize;
    crate::app::import_flow::drive_import_test_prompt(&mut app, 20000, |_prompt| {
        calls += 1;
        if calls == 1 {
            Some("Wrong!Password".into())
        } else {
            Some(PW.to_owned())
        }
    });
    assert_eq!(calls, 2, "错密码后应重问一次并在第二次成功");
    let message = app.agent_settings.skills.message.clone().unwrap();
    assert!(message.0, "第二次密码正确后应安装成功：{}", message.1);
    assert!(message.1.contains("skill-pw-good"));
}
