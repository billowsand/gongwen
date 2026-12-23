use super::extract::{MAX_OUTPUT_BYTES, auto_title, parse_fill};
use super::*;
use tempfile::tempdir;

fn task(name: &str) -> Task {
    let mut t = Task::blank();
    t.name = name.into();
    t.progress = format!("{name}目前进展");
    t
}

#[test]
fn old_task_table_migrates_repeatedly_and_remains_writable() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("old.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE tasks(id TEXT PRIMARY KEY,name TEXT NOT NULL,category TEXT NOT NULL,role TEXT NOT NULL,collaborators TEXT NOT NULL,goal TEXT NOT NULL,next_step TEXT NOT NULL,next_deadline TEXT,deadline TEXT,status TEXT NOT NULL,parent_id TEXT,needs_review INTEGER NOT NULL DEFAULT 0,archived INTEGER NOT NULL DEFAULT 0,deleted INTEGER NOT NULL DEFAULT 0,revision INTEGER NOT NULL DEFAULT 1,updated_at TEXT NOT NULL); INSERT INTO tasks(id,name,category,role,collaborators,goal,next_step,next_deadline,deadline,status,parent_id,needs_review,archived,deleted,revision,updated_at) VALUES('old','旧任务','未分类','负责','','旧目标','旧下一步',NULL,NULL,'未开始',NULL,0,0,0,1,'2026-10-01T00:00:00+08:00');") .unwrap();
    drop(conn);
    {
        let mut store = Store::open(&path).unwrap();
        let old = store.list(true).unwrap().remove(0);
        assert_eq!(old.name, "旧任务");
        assert_eq!(old.next_step, "旧下一步");
        assert_eq!(old.progress, "");
        store.save(&old, "编辑", "迁移后保存").unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.list(true).unwrap()[0].name, "旧任务");
    let columns = store
        .conn
        .prepare("PRAGMA table_info(tasks)")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    for column in ["owner_id", "owner_name", "progress", "risks"] {
        assert!(columns.iter().any(|x| x == column));
    }
}

#[test]
fn only_name_is_required_and_progress_replaces_with_history() {
    let mut store = Store::open(":memory:").unwrap();
    let mut t = Task::blank();
    t.name = "只填名称".into();
    store.save(&t, "创建", "").unwrap();
    let mut empty = t.clone();
    empty.name.clear();
    assert!(store.save(&empty, "编辑", "").is_err());
    store.record_progress(&t.id, "第一次").unwrap();
    store.record_progress(&t.id, "第二次").unwrap();
    assert_eq!(latest(&store, &t.id).progress, "第二次");
    let history = store.history_entries(&t.id).unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|e| e.action == "进展更新")
            .rev()
            .take(2)
            .map(|e| e.detail.as_str())
            .collect::<Vec<_>>(),
        ["第一次", "第二次"]
    );
    store
        .conn
        .execute("UPDATE tasks SET archived=1 WHERE id=?1", [&t.id])
        .unwrap();
    assert!(store.record_progress(&t.id, "只读").is_err());
}

#[test]
fn evidence_accepts_whitespace_and_fullwidth_punctuation_differences() {
    use super::extract::evidence_in;
    assert!(evidence_in("办公室，牵头 形成方案", "办公室,牵头形成方案"));
    assert!(evidence_in("任务　正在推进", "任务正在推进"));
    assert!(!evidence_in("任务正在推进", "任务已经完成"));
    assert!(!evidence_in("任务正在推进", ""));
    assert!(!evidence_in("任务正在推进", " \n"));
    let response = r#"{"items":[{"kind":"progress","task_id":null,"name":null,"goal":null,"next_step":"牵头","deadline":null,"collaborators":null,"evidence":"办公室,牵头"}]}"#;
    assert!(super::extract::parse_response(response, "办公室，牵头", &[]).is_ok());
    let fill = r#"{"fields":{"progress":{"value":"办公室","evidence":"不匹配"}},"others":0}"#;
    let parsed = parse_fill(fill, "办公室牵头", "2026-10-29").unwrap();
    assert_eq!(parsed.progress.unwrap().evidence, "办公室");
    let fill = r#"{"fields":{"progress":{"value":"办公室,牵头","evidence":"办公室,牵头"}}}"#;
    assert!(
        parse_fill(fill, "办公室，牵头", "2026-10-29")
            .unwrap()
            .progress
            .is_some()
    );

    let mut store = Store::open(":memory:").unwrap();
    let mut target = task("负责人任务");
    target.owner_id = Some(7);
    target.owner_name = "旧负责人".into();
    store.save(&target, "创建", "").unwrap();
    let target = latest(&store, &target.id);
    let mut candidate = proposal("owner", Some(target.id.clone()), "办公室,牵头");
    candidate.owner = Some("王敏".into());
    store
        .commit_extraction(
            "材料",
            "办公室，牵头",
            "punct-fp",
            "test",
            &[candidate],
            std::slice::from_ref(&target),
        )
        .unwrap();
    let id = store.candidates().unwrap()[0].0.clone();
    store.apply_candidate(&id, &target.id).unwrap();
    assert_eq!(latest(&store, &target.id).owner_name, "旧负责人");
}

#[test]
fn responsibility_legacy_kind_uses_owner_only_when_person_is_resolved() {
    for resolved in [false, true] {
        let mut store = Store::open(":memory:").unwrap();
        let mut target = task("任务");
        target.owner_id = Some(1);
        target.owner_name = "原负责人".into();
        store.save(&target, "创建", "").unwrap();
        let target = latest(&store, &target.id);
        let mut candidate = proposal("owner", Some(target.id.clone()), "王敏牵头");
        candidate.owner = Some("王敏".into());
        store
            .commit_extraction(
                "材料",
                "王敏牵头",
                if resolved { "resolved" } else { "unresolved" },
                "test",
                &[candidate],
                std::slice::from_ref(&target),
            )
            .unwrap();
        let (id, _, payload, _, _, _) = store.candidates().unwrap().remove(0);
        let mut p: super::extract::Proposal = serde_json::from_str(&payload).unwrap();
        p.kind = "responsibility".into();
        if resolved {
            p.owner_id = Some(8);
        }
        store
            .conn
            .execute(
                "UPDATE task_candidates SET kind='responsibility' WHERE id=?1",
                [&id],
            )
            .unwrap();
        store.edit_candidate(&id, &p).unwrap();
        store.apply_candidate(&id, &target.id).unwrap();
        let after = latest(&store, &target.id);
        if resolved {
            assert_eq!(
                (after.owner_id, after.owner_name.as_str()),
                (Some(8), "王敏")
            );
        } else {
            assert_eq!(
                (after.owner_id, after.owner_name.as_str()),
                (Some(1), "原负责人")
            );
        }
    }
}

#[test]
fn old_scope_candidates_apply_only_name_and_keep_legacy_columns() {
    let mut store = Store::open(":memory:").unwrap();
    let mut t = task("旧名称");
    t.next_step = "人工安排".into();
    store.save(&t, "创建", "").unwrap();
    let t = latest(&store, &t.id);
    let mut p = proposal("scope", Some(t.id.clone()), "调整名称");
    p.name = Some("新名称".into());
    p.goal = Some("旧目标".into());
    p.next_step = Some("不得采纳的旧字段".into());
    store
        .commit_extraction(
            "旧材料",
            "调整名称",
            "old-scope",
            "test",
            &[p],
            std::slice::from_ref(&t),
        )
        .unwrap();
    let (id, _, payload, _, _, _) = store.candidates().unwrap().remove(0);
    let p = serde_json::from_str(&payload).unwrap();
    store.edit_candidate(&id, &p).unwrap();
    store.apply_candidate(&id, &t.id).unwrap();
    let after = latest(&store, &t.id);
    assert_eq!(after.name, "新名称");
    assert_eq!(after.next_step, "人工安排");
    assert_eq!(after.progress, t.progress);
}
#[test]
fn sqlite_reopen_and_category_migration_preserve_tasks() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    {
        let mut s = Store::open(&path).unwrap();
        s.add_category("试点").unwrap();
        s.add_category("专项").unwrap();
        let categories = s.categories().unwrap();
        assert_eq!(categories.len(), 3);
        assert_eq!(categories.last().map(String::as_str), Some("未分类"));
        let mut t = task("A");
        t.category = "试点".into();
        s.save(&t, "创建", "手工").unwrap();
        s.move_category("试点", "未分类").unwrap();
    }
    {
        let s = Store::open(&path).unwrap();
        let rows = s.list(false).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].category, "未分类");
        assert_eq!(rows[0].revision, 2);
    }
}
#[test]
fn editing_task_stays_out_of_history_but_progress_update_is_recorded() {
    let mut store = Store::open(":memory:").unwrap();
    let t = task("A");
    store.save(&t, "创建", "").unwrap();
    let before = store.history_entries(&t.id).unwrap().len();
    let mut current = store.list(true).unwrap().remove(0);
    current.next_step = "改一步".into();
    store.save_edit(&current, "用户保存").unwrap();
    assert_eq!(store.history_entries(&t.id).unwrap().len(), before);
    assert_eq!(store.list(true).unwrap().remove(0).next_step, "改一步");
    store.record_progress(&t.id, "推进了一点").unwrap();
    let entries = store.history_entries(&t.id).unwrap();
    assert_eq!(entries[0].action, "进展更新");
    assert_eq!(entries[0].detail, "推进了一点");
}
#[test]
fn save_edit_records_progress_status_and_cancel_reason() {
    let mut store = Store::open(":memory:").unwrap();
    let mut t = task("任务甲");
    t.progress = "原进展".into();
    store.save(&t, "创建", "").unwrap();
    let before = store.history_entries(&t.id).unwrap().len();

    // 纯改名称与下一步：普通编辑不占时间线。
    let mut current = latest(&store, &t.id);
    current.next_step = "改一步安排".into();
    store.save_edit(&current, "用户保存").unwrap();
    assert_eq!(store.history_entries(&t.id).unwrap().len(), before);

    // 改进展：写「进展更新」，旧进展留在历史说明里。
    current = latest(&store, &t.id);
    current.progress = "已收齐三家反馈".into();
    store.save_edit(&current, "用户保存").unwrap();
    let entries = store.history_entries(&t.id).unwrap();
    assert_eq!(entries.len(), before + 1);
    assert_eq!(entries[0].action, "进展更新");
    assert!(
        entries[0].detail.contains("原进展"),
        "{}",
        entries[0].detail
    );
    assert!(entries[0].detail.contains("已收齐三家反馈"));

    // 改取消必须给理由；理由写入历史 detail，并能被全文检索命中。
    current = latest(&store, &t.id);
    current.status = Status::Cancelled;
    assert!(store.save_edit(&current, "  ").is_err());
    assert_eq!(store.history_entries(&t.id).unwrap().len(), before + 1);
    assert_ne!(latest(&store, &t.id).status, Status::Cancelled);
    store.save_edit(&current, "上级通知暂缓").unwrap();
    let entries = store.history_entries(&t.id).unwrap();
    assert_eq!(entries.len(), before + 2);
    assert_eq!(entries[0].action, "状态变更");
    assert!(entries[0].detail.contains("上级通知暂缓"));
    assert!(store.source_hits("上级通知暂缓").unwrap().contains(&t.id));

    // 状态与进展一起变：动作「状态与进展」。
    current = latest(&store, &t.id);
    current.status = Status::InProgress;
    current.progress = "按新口径重排".into();
    store.save_edit(&current, "用户保存").unwrap();
    let entries = store.history_entries(&t.id).unwrap();
    assert_eq!(entries[0].action, "状态与进展");
    assert!(entries[0].detail.contains("已取消 → 进行中"));

    // 完成再重开：本任务自己也写状态历史，不只给关联任务写依赖复核。
    current = latest(&store, &t.id);
    current.status = Status::Done;
    store.save_edit(&current, "完成").unwrap();
    let before_reopen = store.history_entries(&t.id).unwrap().len();
    current = latest(&store, &t.id);
    current.status = Status::InProgress;
    store.save_edit(&current, "重开").unwrap();
    let after_reopen = store.history_entries(&t.id).unwrap();
    assert_eq!(after_reopen.len(), before_reopen + 1);
    assert_eq!(after_reopen[0].action, "状态变更");
    assert!(after_reopen[0].detail.contains("重开"));
}

#[test]
fn history_entries_caps_at_limit_and_history_count_reports_total() {
    let mut store = Store::open(":memory:").unwrap();
    let t = task("长历史任务");
    store.save(&t, "创建", "").unwrap();
    for i in 0..105 {
        store
            .record_progress(&t.id, &format!("第 {i} 次进展"))
            .unwrap();
    }
    let entries = store.history_entries(&t.id).unwrap();
    assert_eq!(entries.len(), super::HISTORY_LIMIT);
    assert_eq!(entries[0].detail, "第 104 次进展");
    assert_eq!(store.history_count(&t.id).unwrap(), 106);
    assert_eq!(store.history_count("不存在的任务").unwrap(), 0);
}

#[test]
fn editing_cancelled_task_records_newly_typed_cancel_reason() {
    let mut store = Store::open(":memory:").unwrap();
    let mut t = task("已取消后补理由");
    t.status = Status::InProgress;
    store.save(&t, "创建", "").unwrap();
    let mut current = latest(&store, &t.id);
    current.status = Status::Cancelled;
    store.save_edit(&current, "原取消理由").unwrap();
    let before = store.history_entries(&t.id).unwrap().len();

    // 状态还是「已取消」、进展也没变，只补/改填了取消理由：不能把它丢掉。
    current = latest(&store, &t.id);
    current.next_step = "归档前再确认".into();
    store.save_edit(&current, "补充的取消理由").unwrap();
    let entries = store.history_entries(&t.id).unwrap();
    assert_eq!(entries.len(), before + 1, "新填的取消理由必须有历史可查");
    assert!(
        entries[0].detail.contains("补充的取消理由"),
        "{}",
        entries[0].detail
    );
    assert!(store.source_hits("补充的取消理由").unwrap().contains(&t.id));
}

#[test]
fn renaming_category_to_same_or_existing_name_is_a_friendly_noop_or_error() {
    let store = Store::open(":memory:").unwrap();
    store.add_category("甲类").unwrap();
    store.add_category("乙类").unwrap();
    // 不改字直接保存：成功且不产生重复分类。
    store.rename_category("甲类", "甲类").unwrap();
    assert!(store.categories().unwrap().contains(&"甲类".to_owned()));
    // 改成已存在的分类：明确提示，而不是把 SQLite UNIQUE 错误甩给用户。
    let error = store
        .rename_category("甲类", "乙类")
        .unwrap_err()
        .to_string();
    assert!(error.contains("已存在"), "{error}");
    assert!(!error.contains("UNIQUE"), "{error}");
    let categories = store.categories().unwrap();
    assert!(categories.contains(&"甲类".to_owned()) && categories.contains(&"乙类".to_owned()));
}

#[test]
fn category_crud_shared_by_sidebar_and_dialog_enforces_rules() {
    let mut store = Store::open(":memory:").unwrap();
    assert!(store.add_category("  ").is_err());
    store.add_category("综合处室").unwrap();
    assert!(store.add_category("综合处室").is_err());
    assert!(store.rename_category("未分类", "别的名字").is_err());
    assert!(store.rename_category("综合处室", "").is_err());
    let mut t = task("分类任务");
    t.category = "综合处室".into();
    store.save(&t, "创建", "").unwrap();
    store.rename_category("综合处室", "综合科").unwrap();
    assert_eq!(latest(&store, &t.id).category, "综合科");
    assert!(!store.categories().unwrap().contains(&"综合处室".to_owned()));
    assert!(store.move_category("综合科", "综合科").is_err());
    store.move_category("综合科", "未分类").unwrap();
    assert_eq!(latest(&store, &t.id).category, "未分类");
    assert!(!store.categories().unwrap().contains(&"综合科".to_owned()));
}

#[test]
fn invalid_real_calendar_date_and_name_only_is_valid() {
    let mut t = task("A");
    t.deadline = Some("2026-02-30".into());
    assert!(super::model::valid_task(&t).is_err());
    t.deadline = Some("2024-02-29".into());
    t.name.clear();
    assert!(super::model::valid_task(&t).is_err());
}
#[test]
fn combined_parent_and_prerequisite_deadlock_is_rejected() {
    let a = task("A");
    let mut b = task("B");
    b.parent_id = Some(a.id.clone());
    let mut child_depends_parent = b.clone();
    child_depends_parent.prerequisites = vec![a.id.clone()];
    assert!(
        super::relations::validate_graph(&[a.clone(), b.clone()], &child_depends_parent).is_err()
    );
    assert!(super::relations::validate_graph(&[a], &b).is_ok());
}
#[test]
fn canceled_prerequisite_and_child_do_not_satisfy_completion() {
    let mut p = task("前置");
    p.status = Status::Cancelled;
    let mut t = task("目标");
    t.prerequisites.push(p.id.clone());
    assert!(super::relations::can_enter(&[p], &t, Status::InProgress).is_err());
    let parent = task("上级");
    let mut child = task("子任务");
    child.parent_id = Some(parent.id.clone());
    child.status = Status::Cancelled;
    assert!(super::relations::can_enter(&[child], &parent, Status::Done).is_err());
}
#[test]
fn model_output_requires_existing_ids_and_real_evidence() {
    let mut t = task("已有");
    t.revision = 4;
    let text = "请于2026年12月完成试点验收。";
    let raw = format!(
        r#"{{"items":[{{"kind":"progress","task_id":"{}","name":null,"goal":null,"next_step":"验收","deadline":null,"collaborators":null,"evidence":"2026年12月完成试点验收"}}]}}"#,
        t.id
    );
    let got = super::extract::parse_response(&raw, text, &[t.clone()]).unwrap();
    assert_eq!(got.len(), 1);
    let fake = raw
        .replace("2026年12月完成试点验收", "假摘录")
        .replace("\"验收\"", "\"无关内容\"");
    assert!(super::extract::parse_response(&fake, text, &[t.clone()]).is_err());
    let alien = raw.replace(&t.id, "unknown");
    assert!(super::extract::parse_response(&alien, text, &[t]).is_err());
}
#[test]
fn extraction_snapshot_and_candidates_commit_together_and_dedupe() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path().join("tasks.db")).unwrap();
    let t = task("已有");
    s.save(&t, "创建", "").unwrap();
    let p = super::extract::Proposal {
        kind: "progress".into(),
        task_id: Some(t.id.clone()),
        name: None,
        goal: None,
        next_step: Some("落实".into()),
        deadline: None,
        collaborators: None,
        owner: None,
        owner_id: None,
        owner_identity: String::new(),
        progress: None,
        risks: None,
        speaker: None,
        about: None,
        note: None,
        evidence: "原文证据".into(),
    };
    let n = s
        .commit_extraction(
            "材料",
            "这是原文证据",
            "fingerprint",
            "test",
            &[p],
            std::slice::from_ref(&t),
        )
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(
        s.commit_extraction("材料", "这是原文证据", "fingerprint", "test", &[], &[t])
            .unwrap(),
        0
    );
    assert_eq!(s.candidates().unwrap()[0].1, "progress");
}
#[test]
fn stale_candidate_requires_explicit_recheck_and_never_overwrites_edits() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path().join("db.sqlite")).unwrap();
    let mut t = task("目标");
    s.save(&t, "创建", "").unwrap();
    let p = super::extract::Proposal {
        kind: "progress".into(),
        task_id: Some(t.id.clone()),
        name: None,
        goal: None,
        next_step: Some("模型建议".into()),
        deadline: None,
        collaborators: None,
        owner: None,
        owner_id: None,
        owner_identity: String::new(),
        progress: None,
        risks: None,
        speaker: None,
        about: None,
        note: None,
        evidence: "原文摘录".into(),
    };
    s.commit_extraction(
        "材料",
        "这是原文摘录",
        "fp",
        "test",
        &[p],
        std::slice::from_ref(&t),
    )
    .unwrap();
    let id = s.candidates().unwrap()[0].0.clone();
    t = s
        .list(true)
        .unwrap()
        .into_iter()
        .find(|x| x.id == t.id)
        .unwrap();
    t.next_step = "人工新值".into();
    s.save(&t, "编辑", "人工").unwrap();
    assert!(s.apply_candidate(&id, &t.id).is_err());
    assert_eq!(s.list(false).unwrap()[0].next_step, "人工新值");
    s.recheck_candidate(&id, &t.id).unwrap();
    s.apply_candidate(&id, &t.id).unwrap();
    assert_eq!(s.list(false).unwrap()[0].next_step, "模型建议");
}
#[test]
fn new_task_candidate_and_source_history_are_applied_together() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path().join("db.sqlite")).unwrap();
    let p = super::extract::Proposal {
        kind: "new_task".into(),
        task_id: None,
        name: Some("建议任务".into()),
        goal: None,
        next_step: Some("下一步".into()),
        deadline: None,
        collaborators: None,
        owner: None,
        owner_id: None,
        owner_identity: String::new(),
        progress: None,
        risks: None,
        speaker: None,
        about: None,
        note: None,
        evidence: "原文摘录".into(),
    };
    s.commit_extraction("材料", "这是原文摘录", "fp", "test", &[p], &[])
        .unwrap();
    let id = s.candidates().unwrap()[0].0.clone();
    let mut t = super::extract::proposal_task(
        &serde_json::from_str(&s.candidates().unwrap()[0].2).unwrap(),
    );
    t.needs_review = false;
    s.create_from_candidate(&id, &t).unwrap();
    assert_eq!(s.candidates().unwrap()[0].4, "accepted");
    assert_eq!(
        s.history_entries(&t.id).unwrap()[0].action,
        "采纳新任务候选"
    );
    // 搜索一次取全：材料原文里的词能找到据此建立的任务，历史条目带来源可点开原文。
    let hits = s.source_hits("原文摘录").unwrap();
    assert!(hits.contains(&t.id));
    assert!(s.source_hits("不存在的词").unwrap().is_empty());
    let source = s.history_entries(&t.id).unwrap()[0]
        .source_id
        .clone()
        .unwrap();
    assert_eq!(s.source(&source).unwrap().1, "这是原文摘录");
}
#[test]
fn deleting_task_unlinks_and_marks_related_tasks_for_review() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path().join("db.sqlite")).unwrap();
    let parent = task("目标");
    s.save(&parent, "创建", "").unwrap();
    let mut child = task("子任务");
    child.parent_id = Some(parent.id.clone());
    s.save(&child, "创建", "").unwrap();
    let mut next = task("后续");
    next.prerequisites.push(parent.id.clone());
    s.save(&next, "创建", "").unwrap();
    s.soft_delete(&parent.id).unwrap();
    let rows = s.list(true).unwrap();
    let child = rows.iter().find(|t| t.id == child.id).unwrap();
    let next = rows.iter().find(|t| t.id == next.id).unwrap();
    assert!(child.parent_id.is_none() && child.needs_review);
    assert!(next.prerequisites.is_empty() && next.needs_review);
}
#[test]
fn auto_organize_preference_persists_and_defaults_off() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    {
        let s = Store::open(&path).unwrap();
        assert!(!s.auto().unwrap());
        s.set_auto(true).unwrap();
    }
    {
        let s = Store::open(&path).unwrap();
        assert!(s.auto().unwrap());
    }
}

#[test]
fn task_assistant_fill_validates_fields_individually() {
    let source = "办公室牵头编制方案，完成测算后报审，2026-02-30，交领导复核。";
    let raw = serde_json::json!({"fields":{
        "name":{"value":" 编制方案 ","evidence":"办公室牵头编制方案"},
        "owner":{"value":"办公室","evidence":"办公室牵头"},
        "progress":{"value":"方案已编制","evidence":"编制方案"},
        "next_step":{"value":"完成测算","evidence":"完成测算后报审"},
        "deadline":{"value":"2026-02-30","evidence":"2026-02-30"},
        "risks":{"value":"暂无","evidence":"交领导复核"}
    },"others":2})
    .to_string();
    let fill = parse_fill(&raw, source, "2026-10-29").unwrap();
    assert_eq!(fill.name.unwrap().value, "编制方案");
    assert_eq!(fill.next_step.unwrap().value, "完成测算");
    assert!(fill.owner.is_some() && fill.progress.is_some() && fill.risks.is_some());
    assert!(fill.deadline.is_none());
    assert_eq!((fill.dropped, fill.others), (1, 2));
    // fields 内未知栏目与 host 一致仍拒绝；只有顶层多余说明字段放宽。
    let legacy = r#"{"fields":{"goal":{"value":"旧栏","evidence":"编制方案"}},"others":0}"#;
    assert!(parse_fill(legacy, source, "2026-10-29").is_err());
}

#[test]
fn task_assistant_fill_rejects_protocol_and_keeps_only_eligible_context() {
    for raw in [
        "不是JSON",
        r#"{"fields":{"status":null},"others":0}"#,
        r#"{"fields":{},"others":101}"#,
    ] {
        assert!(parse_fill(raw, "原文", "2026-10-29").is_err());
    }
    // 顶层多余说明字段不再让整轮交付失败。
    assert!(
        parse_fill(
            r#"{"fields":{},"others":0,"extra":1}"#,
            "原文",
            "2026-10-29"
        )
        .is_ok()
    );
    assert!(parse_fill(&"x".repeat(MAX_OUTPUT_BYTES + 1), "原文", "2026-10-29").is_err());
    let malformed = r#"{"fields":{"name":3},"others":0}"#;
    assert_eq!(
        parse_fill(malformed, "原文", "2026-10-29").unwrap().dropped,
        1
    );
}

#[test]
#[cfg(feature = "ai-workbench")]
fn task_fill_skill_covers_the_six_fields_and_delivery_contract() {
    use crate::pi_agent::skills;
    let text = skills::builtin_text(skills::TASK_FILL_SKILL).expect("填写技能已内置");
    for field in [
        "name",
        "owner",
        "progress",
        "next_step",
        "risks",
        "deadline",
    ] {
        assert!(text.contains(field), "技能缺少字段 {field}");
    }
    assert!(text.contains("submit_task"));
    assert!(text.contains("evidence"));
    assert!(!text.contains("collaborators"));
}

#[test]
fn task_assistant_auto_title_is_trimmed_bounded_and_stable() {
    use crate::time_util::TimeZone;
    let now = crate::time_util::Local
        .with_ymd_and_hms(2026, 10, 28, 9, 30, 0)
        .single()
        .unwrap();
    let source = "\n  《办公室关于开展专项协调工作的通知》。\n正文";
    assert_eq!(
        auto_title(source, now.clone()),
        "办公室关于开展专项协调工作的通知"
    );
    assert_eq!(
        auto_title(&"长".repeat(50), now.clone()).chars().count(),
        30
    );
    assert_eq!(
        auto_title("\n （好）。", now.clone()),
        "粘贴材料 10-28 09:30"
    );
    assert_eq!(
        auto_title(source, now.clone()),
        auto_title(source, now + crate::time_util::Duration::hours(1))
    );
}

#[test]
fn task_assistant_fill_save_source_is_atomic_reused_and_separate_from_batch() {
    use sha2::{Digest, Sha256};
    let mut store = Store::open(":memory:").unwrap();
    let t = task("任务");
    let title = "办公室交办事项";
    let source = "办公室要求形成方案报审。";
    store
        .save_with_source(&t, "创建", "填表", title, source, true)
        .unwrap();
    let first = store.history_entries(&t.id).unwrap().remove(0);
    assert!(first.source_id.is_some());
    assert_eq!(
        store.source(first.source_id.as_ref().unwrap()).unwrap().0,
        title
    );
    let batch = Sha256::digest(format!("{title}\0{source}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    assert!(store.source_by_fingerprint(&batch).unwrap().is_none());
    let before_edit = store.history_entries(&t.id).unwrap().len();
    let mut current = store.list(true).unwrap().remove(0);
    current.next_step = "送审".into();
    store
        .save_with_source(&current, "编辑", "填表", title, source, true)
        .unwrap();
    let after = store.history_entries(&t.id).unwrap();
    assert_eq!(after.len(), before_edit + 1, "编辑填表必须新增一条历史");
    assert_eq!(after[0].action, "编辑");
    assert_eq!(
        after[0].source_id, first.source_id,
        "同一原文应复用已有来源快照，且历史挂的是新写入的这条"
    );
    assert!(after[0].detail.contains("送审"));
    let sid = after[0].source_id.as_ref().unwrap();
    assert_eq!(store.source(sid).unwrap().1, source);
    let count = || {
        store
            .conn
            .query_row("SELECT count(*) FROM task_sources", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert_eq!(count(), 1);
    let mut invalid = task("无效");
    invalid.category = "不存在".into();
    assert!(
        store
            .save_with_source(&invalid, "创建", "", "另份材料", "另一份原文", true)
            .is_err()
    );
    assert_eq!(
        store
            .conn
            .query_row("SELECT count(*) FROM task_sources", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    invalid.name.clear();
    assert!(
        store
            .save_with_source(&invalid, "创建", "", "其它", "原文", true)
            .is_err()
    );
    assert_eq!(store.list(true).unwrap().len(), 1);
}

#[test]
fn save_with_source_without_history_never_writes_orphan_sources() {
    use sha2::{Digest, Sha256};
    let mut store = Store::open(":memory:").unwrap();
    let t = task("普通编辑任务");
    store.save(&t, "创建", "").unwrap();
    let history_before = store.history_entries(&t.id).unwrap().len();

    // record_history=false：纯改普通字段不写来源行，也不写来源历史，但任务正常更新。
    let mut current = latest(&store, &t.id);
    current.next_step = "手工调整下一步".into();
    store
        .save_with_source(
            &current,
            "编辑",
            "填表",
            "不应落库的标题",
            "不应落库的原文甲",
            false,
        )
        .unwrap();
    assert_eq!(latest(&store, &t.id).next_step, "手工调整下一步");
    assert_eq!(store.history_entries(&t.id).unwrap().len(), history_before);
    let fill_fp = |title: &str, content: &str| {
        Sha256::digest(format!("fill\0{title}\0{content}").as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    assert!(
        store
            .source_by_fingerprint(&fill_fp("不应落库的标题", "不应落库的原文甲"))
            .unwrap()
            .is_none()
    );
    fn source_count(s: &Store) -> i64 {
        s.conn
            .query_row("SELECT count(*) FROM task_sources", [], |r| r.get(0))
            .unwrap()
    }
    assert_eq!(source_count(&store), 0);

    // record_history=false 时若恰好改了进展，仍按 save_edit 口径保留进展历史，但不挂来源。
    current = latest(&store, &t.id);
    current.progress = "手工补充进展".into();
    store
        .save_with_source(&current, "编辑", "用户保存", "第二份标题", "原文乙", false)
        .unwrap();
    assert_eq!(source_count(&store), 0);
    assert_eq!(
        store.history_entries(&t.id).unwrap().len(),
        history_before + 1
    );
    let latest_entry = &store.history_entries(&t.id).unwrap()[0];
    assert_eq!(latest_entry.action, "进展更新");
    assert!(latest_entry.source_id.is_none());
    assert!(
        store
            .source_by_fingerprint(&fill_fp("第二份标题", "原文乙"))
            .unwrap()
            .is_none()
    );

    // record_history=true 的编辑保存：任务、来源快照与带 source_id 的历史同事务写入且原文可查。
    current = latest(&store, &t.id);
    current.next_step = "依据新材料修订".into();
    store
        .save_with_source(
            &current,
            "编辑",
            "填表",
            "补充材料",
            "原文丙：要求周三前报送",
            true,
        )
        .unwrap();
    assert_eq!(source_count(&store), 1);
    let entries = store.history_entries(&t.id).unwrap();
    assert_eq!(entries.len(), history_before + 2);
    assert_eq!(entries[0].action, "编辑");
    let sid = entries[0].source_id.clone().expect("来源历史挂 source_id");
    assert_eq!(store.source(&sid).unwrap().1, "原文丙：要求周三前报送");
    assert!(
        store.source_hits("要求周三前报送").unwrap().contains(&t.id),
        "材料原文搜索应能找到这次编辑挂上的来源"
    );
    // 填表快照不混入材料库列表。
    assert!(store.sources().unwrap().is_empty());
}

fn latest(s: &Store, id: &str) -> Task {
    s.list(true)
        .unwrap()
        .into_iter()
        .find(|t| t.id == id)
        .unwrap()
}
fn proposal(kind: &str, id: Option<String>, evidence: &str) -> super::extract::Proposal {
    super::extract::Proposal {
        kind: kind.into(),
        task_id: id,
        name: None,
        goal: None,
        next_step: None,
        deadline: None,
        collaborators: None,
        owner: None,
        owner_id: None,
        owner_identity: String::new(),
        progress: None,
        risks: None,
        speaker: None,
        about: None,
        note: None,
        evidence: evidence.into(),
    }
}

#[test]
fn manual_edit_revision_is_checked_and_archive_requires_terminal_state() {
    let mut s = Store::open(":memory:").unwrap();
    let t = task("任务");
    s.save(&t, "创建", "").unwrap();
    let mut stale = t.clone();
    stale.next_step = "旧草稿".into();
    assert!(s.save(&stale, "编辑", "").is_err());
    let mut current = latest(&s, &t.id);
    current.archived = true;
    assert!(s.save(&current, "归档", "").is_err());
    current.archived = false;
    current.status = Status::Done;
    s.save(&current, "完成", "").unwrap();
    current = latest(&s, &t.id);
    current.archived = true;
    s.save(&current, "归档", "").unwrap();
    s.restore_task(&t.id).unwrap();
    assert_eq!(latest(&s, &t.id).status, Status::Done);
    assert!(!latest(&s, &t.id).archived);
}

#[test]
fn reopening_child_marks_all_completed_ancestors_and_indirect_followers() {
    let mut s = Store::open(":memory:").unwrap();
    let root = task("总任务");
    s.save(&root, "创建", "").unwrap();
    let mut parent = task("中间任务");
    parent.parent_id = Some(root.id.clone());
    s.save(&parent, "创建", "").unwrap();
    let mut child = task("子任务");
    child.parent_id = Some(parent.id.clone());
    s.save(&child, "创建", "").unwrap();
    for id in [&child.id, &parent.id, &root.id] {
        let mut t = latest(&s, id);
        t.status = Status::Done;
        s.save(&t, "完成", "").unwrap();
    }
    let mut follower = task("后续");
    follower.prerequisites.push(root.id.clone());
    follower.status = Status::Done;
    s.save(&follower, "创建", "").unwrap();
    let mut t = latest(&s, &child.id);
    t.status = Status::Todo;
    s.save(&t, "重开", "").unwrap();
    for id in [&parent.id, &root.id, &follower.id] {
        assert!(latest(&s, id).needs_review);
    }
}

#[test]
fn existing_child_of_completed_parent_is_editable_but_new_child_is_rejected() {
    let mut s = Store::open(":memory:").unwrap();
    let p = task("父");
    s.save(&p, "创建", "").unwrap();
    let mut c = task("子");
    c.parent_id = Some(p.id.clone());
    c.status = Status::Done;
    s.save(&c, "创建", "").unwrap();
    let mut parent = latest(&s, &p.id);
    parent.status = Status::Done;
    s.save(&parent, "完成", "").unwrap();
    let mut child = latest(&s, &c.id);
    child.next_step = "补记已完成事项".into();
    s.save(&child, "编辑", "").unwrap();
    let mut new = task("新子任务");
    new.parent_id = Some(p.id);
    assert!(s.save(&new, "创建", "").is_err());
}

#[test]
fn completing_parent_requires_reviewed_children_and_cancelled_is_not_complete() {
    let p = task("父");
    let mut child = task("子");
    child.parent_id = Some(p.id.clone());
    child.status = Status::Done;
    child.needs_review = true;
    assert!(super::relations::can_enter(&[child], &p, Status::Done).is_err());
}

#[test]
fn completion_candidate_closes_task_only_on_explicit_acceptance() {
    let mut s = Store::open(":memory:").unwrap();
    let t = task("提交材料");
    s.save(&t, "创建", "").unwrap();
    let tasks = s.list(true).unwrap();
    let p = proposal("completion_evidence", Some(t.id.clone()), "材料已收悉");
    s.commit_extraction("回执", "材料已收悉", "receipt", "test", &[p], &tasks)
        .unwrap();
    assert_eq!(latest(&s, &t.id).status, Status::Todo);
    let id = s.candidates().unwrap()[0].0.clone();
    s.apply_candidate(&id, &t.id).unwrap();
    assert_eq!(latest(&s, &t.id).status, Status::Done);
    assert!(s.apply_candidate(&id, &t.id).is_err());
}

#[test]
fn ordinary_progress_keeps_relationship_review_and_opinion_can_record_while_blocked() {
    let mut s = Store::open(":memory:").unwrap();
    let mut t = task("任务");
    t.needs_review = true;
    s.save(&t, "创建", "").unwrap();
    let tasks = s.list(true).unwrap();
    let mut p = proposal("progress", Some(t.id.clone()), "已有反馈");
    p.next_step = Some("继续协调".into());
    s.commit_extraction("反馈", "已有反馈", "a", "test", &[p], &tasks)
        .unwrap();
    let id = s.candidates().unwrap()[0].0.clone();
    s.apply_candidate(&id, &t.id).unwrap();
    assert!(latest(&s, &t.id).needs_review);
    let tasks = s.list(true).unwrap();
    let p = proposal("opinion", Some(t.id.clone()), "建议先核实");
    s.commit_extraction("意见", "建议先核实", "b", "test", &[p], &tasks)
        .unwrap();
    let id = s
        .candidates()
        .unwrap()
        .into_iter()
        .find(|x| x.4 == "pending")
        .unwrap()
        .0;
    s.apply_candidate(&id, &t.id).unwrap();
    assert!(latest(&s, &t.id).needs_review);
}

#[test]
fn unresolved_target_is_reviewable_and_tentative_deadline_does_not_change_fields() {
    let t = task("任务");
    let p = proposal("progress", None, "已有反馈");
    let raw = serde_json::json!({"items":[p]}).to_string();
    assert_eq!(
        super::extract::parse_response(&raw, "已有反馈", &[]).unwrap()[0].task_id,
        None
    );
    let mut p = proposal("deadline", Some(t.id.clone()), "建议延期至2026-12-01");
    p.deadline = Some("2026-12-01".into());
    let raw = serde_json::json!({"items":[p]}).to_string();
    let parsed =
        super::extract::parse_response(&raw, "建议延期至2026-12-01", std::slice::from_ref(&t))
            .unwrap();
    assert_eq!(parsed[0].kind, "decision");
    let mut s = Store::open(":memory:").unwrap();
    s.save(&t, "创建", "").unwrap();
    let tasks = s.list(true).unwrap();
    s.commit_extraction(
        "待决",
        "建议延期至2026-12-01",
        "suggestion",
        "test",
        &parsed,
        &tasks,
    )
    .unwrap();
    let id = s.candidates().unwrap()[0].0.clone();
    s.apply_candidate(&id, &t.id).unwrap();
    assert_eq!(latest(&s, &t.id).deadline, None);
}

#[test]
fn invalid_candidate_rolls_back_entire_material_and_acceptance() {
    let mut s = Store::open(":memory:").unwrap();
    let t = task("任务");
    s.save(&t, "创建", "").unwrap();
    let tasks = s.list(true).unwrap();
    let p = proposal("progress", Some(t.id.clone()), "不存在的摘录");
    assert!(
        s.commit_extraction("材料", "原文", "invalid", "test", &[p], &tasks)
            .is_err()
    );
    assert!(s.source_by_fingerprint("invalid").unwrap().is_none());
    assert!(s.candidates().unwrap().is_empty());
    let p = proposal("completion_evidence", Some(t.id.clone()), "报称完成");
    s.commit_extraction("报告", "报称完成", "valid", "test", &[p], &tasks)
        .unwrap();
    let mut changed = latest(&s, &t.id);
    changed.needs_review = true;
    s.save(&changed, "编辑", "").unwrap();
    let id = s.candidates().unwrap()[0].0.clone();
    s.recheck_candidate(&id, &t.id).unwrap();
    assert!(s.apply_candidate(&id, &t.id).is_err());
    assert_eq!(s.candidates().unwrap()[0].4, "pending");
    assert_eq!(latest(&s, &t.id).status, Status::Todo);
    let mut oversized: super::extract::Proposal =
        serde_json::from_str(&s.candidates().unwrap()[0].2).unwrap();
    oversized.note = Some("x".repeat(super::model::MAX_TEXT + 1));
    assert!(s.edit_candidate(&id, &oversized).is_err());
}

#[test]
fn task_assistant_fill_tolerates_missing_others_count() {
    let raw = r#"{"fields":{"name":{"value":"形成方案","evidence":"形成方案"}}}"#;
    let fill = super::extract::parse_fill(raw, "要求形成方案", "2026-10-29").unwrap();
    assert_eq!(fill.others, 0);
    assert_eq!(fill.name.unwrap().value, "形成方案");
}

#[test]
fn task_assistant_batch_evidence_fallback_needs_a_long_body_field() {
    let source = "张三负责，信息中心于十一月前完成数据汇总并报送办公室。";
    // 摘录对不上、只有人名能在原文里找到：不能拿人名当出处。
    let short = r#"{"items":[{"kind":"owner","task_id":null,"name":null,"next_step":null,"deadline":null,"owner":"张三","evidence":"杜撰的摘录"}]}"#;
    assert!(super::extract::parse_response(short, source, &[]).is_err());
    // 足够长、原样出现在原文里的下一步可以顶替摘录。
    let long = r#"{"items":[{"kind":"progress","task_id":null,"name":null,"next_step":"完成数据汇总并报送办公室","deadline":null,"evidence":"杜撰的摘录"}]}"#;
    let items = super::extract::parse_response(long, source, &[]).unwrap();
    assert_eq!(items[0].evidence, "完成数据汇总并报送办公室");
}

#[test]
fn task_assistant_dates_must_match_the_source_and_the_nearest_year() {
    use super::extract::date_supported;
    let today = "2026-10-29";
    // 只写月日：必须是今天起最近的那一个，模型编的年份不认。
    assert!(date_supported("12月15日前完成", "2026-12-15", today));
    assert!(!date_supported("12月15日前完成", "2023-12-15", today));
    // 已经过去的月日顺延到明年。
    assert!(date_supported("3月1日前报送", "2027-03-01", today));
    assert!(!date_supported("3月1日前报送", "2026-03-01", today));
    // 原文写了年份或完整日期就照原文。
    assert!(date_supported("2027年1月5日启动", "2027-01-05", today));
    assert!(date_supported("截止 2026-11-15", "2026-11-15", today));
    assert!(!date_supported("2025年12月15日前完成", "2026-12-15", today));
    assert!(!date_supported("11月5日前完成", "2027-01-05", today));
    assert!(date_supported(
        "2025年12月15日启动，12月15日前完成",
        "2026-12-15",
        today
    ));
    // 原文没有这个日期：不认（相对说法如「下周五」不能被换算成某一天）。
    assert!(!date_supported("下周五前发出", "2026-11-06", today));
}

#[test]
fn task_assistant_model_output_in_code_fences_and_bare_values_still_parse() {
    let fenced = "```json\n{\"items\":[]}\n```";
    assert!(
        super::extract::parse_response(fenced, "原文", &[])
            .unwrap()
            .is_empty()
    );
    // 小模型只给值、不给摘录：值本身在原文里就接受，编出来的（如「待开始」）丢掉。
    let source = "请李明牵头，11月15日前把全市政务数据目录梳理完。";
    let bare = "```json\n{\"fields\":{\"name\":\"全市政务数据目录梳理\",\"owner\":\"李明\",\"progress\":\"待开始\",\"next_step\":null,\"risks\":null,\"deadline\":\"2026-11-15\"},\"others\":0}\n```";
    let fill = parse_fill(bare, source, "2026-10-29").unwrap();
    assert_eq!(fill.name.unwrap().value, "全市政务数据目录梳理");
    assert_eq!(fill.owner.unwrap().value, "李明");
    assert_eq!(fill.deadline.unwrap().value, "2026-11-15");
    assert!(fill.progress.is_none());
    assert_eq!(fill.dropped, 1);
}

#[test]
fn task_assistant_batch_drops_deadlines_with_invented_years() {
    let source = "会议确定由赵磊负责开展固定资产盘点，12月15日前完成。";
    let mut wrong = super::extract::Proposal {
        kind: "new_task".into(),
        task_id: None,
        name: Some("固定资产盘点".into()),
        goal: None,
        next_step: None,
        deadline: Some("2023-12-15".into()),
        collaborators: None,
        owner: None,
        owner_id: None,
        owner_identity: String::new(),
        progress: None,
        risks: None,
        speaker: None,
        about: None,
        note: None,
        evidence: "12月15日前完成".into(),
    };
    let mut only_deadline = wrong.clone();
    only_deadline.kind = "deadline".into();
    let kept = super::extract::check_proposal_dates(
        vec![wrong.clone(), only_deadline],
        source,
        "2026-10-29",
    );
    // 新任务保留、错年份的期限清空；纯「期限调整」候选没了期限就整条拿掉。
    assert_eq!(kept.len(), 1);
    assert!(kept[0].deadline.is_none());
    wrong.deadline = Some("2026-12-15".into());
    let kept = super::extract::check_proposal_dates(vec![wrong], source, "2026-10-29");
    assert_eq!(kept[0].deadline.as_deref(), Some("2026-12-15"));
}

fn named(evidence: &str) -> super::extract::Proposal {
    let mut p = proposal("new_task", None, evidence);
    p.name = Some(evidence.into());
    p
}

#[test]
fn rerun_replaces_open_suggestions_and_keeps_handled_ones() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path().join("db.sqlite")).unwrap();
    let content = "甲事项办理。乙事项办理。丙事项办理。丁事项办理。";
    s.commit_extraction(
        "纪要",
        content,
        "fp",
        "pasted",
        &[
            named("甲事项办理"),
            named("乙事项办理"),
            named("丙事项办理"),
        ],
        &[],
    )
    .unwrap();
    let rows = s.candidates().unwrap();
    let row = |e: &str| rows.iter().find(|c| c.3 == e).unwrap().clone();
    let source_id = rows[0].5.clone();
    // 甲采纳、乙忽略、丙还待核对。
    let jia = row("甲事项办理");
    let mut t = super::extract::proposal_task(&serde_json::from_str(&jia.2).unwrap());
    t.needs_review = false;
    s.create_from_candidate(&jia.0, &t).unwrap();
    s.candidate_done(&row("乙事项办理").0, "ignored").unwrap();

    let r = s
        .rerun_extraction(
            &source_id,
            &[
                named("甲事项办理"),
                named("乙事项办理"),
                named("丁事项办理"),
            ],
            &[],
        )
        .unwrap();
    assert_eq!(
        r,
        Rerun {
            replaced: 1,
            added: 1,
            skipped: 2
        }
    );
    let states = s
        .candidates()
        .unwrap()
        .into_iter()
        .map(|c| (c.3, c.4))
        .collect::<std::collections::BTreeSet<_>>();
    let want = [
        ("丁事项办理", "pending"),
        ("乙事项办理", "ignored"),
        ("甲事项办理", "accepted"),
    ]
    .into_iter()
    .map(|(a, b)| (a.to_owned(), b.to_owned()))
    .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(states, want);
    let listed = s.sources().unwrap();
    assert_eq!(
        (listed[0].pending, listed[0].accepted, listed[0].ignored),
        (1, 1, 1)
    );

    // 删掉：被任务历史引用，快照留着、只从材料库消失，没采纳的建议一并删除。
    assert!(s.delete_source(&source_id).unwrap());
    assert!(s.sources().unwrap().is_empty());
    assert_eq!(s.source(&source_id).unwrap().1, content);
    assert!(s.source_by_fingerprint("fp").unwrap().unwrap().hidden);
    assert_eq!(s.candidates().unwrap().len(), 1);
    // 重新识别后回到材料库。
    s.rerun_extraction(&source_id, &[], &[]).unwrap();
    assert_eq!(s.sources().unwrap().len(), 1);
}

#[test]
fn deleting_an_unused_material_frees_it_and_fill_snapshots_are_not_listed() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path().join("db.sqlite")).unwrap();
    let material = "请于本周报送材料。";
    s.commit_extraction("通知", material, "fp", "pasted", &[named("报送材料")], &[])
        .unwrap();
    let id = s.sources().unwrap()[0].id.clone();
    assert!(!s.delete_source(&id).unwrap());
    assert!(s.source_by_fingerprint("fp").unwrap().is_none());
    assert!(s.candidates().unwrap().is_empty());
    // 没人引用就真删了：同一份材料能再识别一次。
    assert_eq!(
        s.commit_extraction("通知", material, "fp", "pasted", &[named("报送材料")], &[])
            .unwrap(),
        1
    );
    // 表单「从文字填写」的快照不进材料库。
    let mut t = task("填表任务");
    t.progress = "已启动".into();
    s.save_with_source(&t, "创建", "", "填表材料", "已启动", true)
        .unwrap();
    assert_eq!(s.sources().unwrap().len(), 1);
}

#[test]
fn bare_arrays_from_the_model_still_parse() {
    // 实测 qwen 在无关材料上直接回 `[]`，在有内容时也会省掉外层对象。
    assert!(
        super::extract::parse_response("[]", "原文", &[])
            .unwrap()
            .is_empty()
    );
    let raw = r#"[{"kind":"new_task","task_id":null,"name":"目录梳理","next_step":null,"deadline":null,"evidence":"完成目录梳理"}]"#;
    let items = super::extract::parse_response(raw, "请完成目录梳理。", &[]).unwrap();
    assert_eq!(items[0].name.as_deref(), Some("目录梳理"));
    assert!(super::extract::parse_response("好的", "原文", &[]).is_err());
}

#[test]
fn progress_without_any_task_becomes_a_new_task_and_can_be_created() {
    // 用户实测：一项任务都没有时贴阶段总结，模型给了不挂目标的进展，人选不出目标。
    let content = "数据治理专项完成10项数据标准修订，建成高质量素材库。";
    let raw = r#"{"items":[{"kind":"progress","task_id":null,"name":null,"progress":"完成10项数据标准修订","next_step":null,"deadline":null,"evidence":"完成10项数据标准修订"}]}"#;
    let items = super::extract::parse_response(raw, content, &[]).unwrap();
    assert_eq!(items[0].kind, "new_task");
    assert_eq!(items[0].progress.as_deref(), Some("完成10项数据标准修订"));
    // 有任务时照旧是进展，由人选目标或建成新任务。
    let existing = task("别的任务");
    let items =
        super::extract::parse_response(raw, content, std::slice::from_ref(&existing)).unwrap();
    assert_eq!(items[0].kind, "progress");

    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path().join("db.sqlite")).unwrap();
    s.save(&existing, "创建", "").unwrap();
    s.commit_extraction("总结", content, "fp", "pasted", &items, &[existing])
        .unwrap();
    let (id, _, payload, _, _, _) = s.candidates().unwrap().remove(0);
    let mut t = super::extract::proposal_task(&serde_json::from_str(&payload).unwrap());
    assert_eq!(t.progress, "完成10项数据标准修订");
    t.name = "数据标准修订".into();
    t.needs_review = false;
    s.create_from_candidate(&id, &t).unwrap();
    assert_eq!(s.candidates().unwrap()[0].4, "accepted");
    assert_eq!(latest(&s, &t.id).progress, "完成10项数据标准修订");
    // 意见、待决事项只是历史里的一句话，不能借此建任务。
    let opinion = proposal("opinion", None, "数据治理专项");
    s.commit_extraction("意见", content, "fp2", "pasted", &[opinion], &[])
        .unwrap();
    let opinion_id = s
        .candidates()
        .unwrap()
        .into_iter()
        .find(|c| c.1 == "opinion")
        .unwrap()
        .0;
    assert!(s.create_from_candidate(&opinion_id, &t).is_err());
}

#[test]
fn missing_evidence_falls_back_and_same_excerpt_is_kept_once() {
    // 实测：模型漏了 evidence 字段，整批曾因此作废。
    let content = "机房搬迁存在停机窗口过长的风险，会议要求制定分批切换方案。";
    let raw = r#"{"items":[{"kind":"new_task","task_id":null,"name":null,"progress":null,"next_step":null,"deadline":null,"risks":"机房搬迁存在停机窗口过长的风险"}]}"#;
    let items = super::extract::parse_response(raw, content, &[]).unwrap();
    assert_eq!(items[0].evidence, "机房搬迁存在停机窗口过长的风险");
    // 进展与空壳完成证据摘同一段：改成新任务后只留一条。
    let raw = r#"{"items":[
        {"kind":"progress","task_id":null,"name":null,"progress":"制定分批切换方案","next_step":null,"deadline":null,"evidence":"会议要求制定分批切换方案"},
        {"kind":"completion_evidence","task_id":null,"name":null,"next_step":null,"deadline":null,"evidence":"会议要求制定分批切换方案"}
    ]}"#;
    let items = super::extract::parse_response(raw, content, &[]).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].progress.as_deref(), Some("制定分批切换方案"));
}

#[test]
fn owner_identity_round_trips_and_legacy_binding_never_overwrites_it() {
    let mut store = Store::open(":memory:").unwrap();
    let mut task = Task::blank();
    task.name = "身份回归任务".into();
    task.owner_id = Some(7);
    task.owner_name = "张宁".into();
    task.owner_identity = uuid::Uuid::new_v4().to_string();
    store.save(&task, "创建", "回归").unwrap();
    let mut entries = vec![crate::models::VocabularyEntry {
        id: 7,
        canonical: "张宁".into(),
        category: crate::models::VocabularyCategory::Person,
        ..Default::default()
    }];
    crate::units::identity::assign(&mut entries);
    store.bind_legacy_owners(&entries).unwrap();
    let restored = store.list(false).unwrap().remove(0);
    assert_eq!(restored.owner_identity, task.owner_identity);
    assert_ne!(restored.owner_identity, entries[0].identity);
}

#[test]
fn task_delivery_dispatches_by_mode_and_keeps_the_same_guards() {
    let source = "办公室牵头编制台账，11月20日前完成；责任人李四。";
    let today = "2026-11-10";
    let extract = r#"{"mode":"extract","items":[{"kind":"new_task","task_id":null,"name":"编制台账","owner":"李四","progress":null,"next_step":null,"risks":null,"deadline":"2026-11-20","speaker":null,"about":null,"note":null,"evidence":"办公室牵头编制台账"}],"notes":[]}"#;
    match super::extract::parse_task_delivery(extract, source, today, &[]).unwrap() {
        super::extract::TaskDelivery::Extract(items) => {
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].deadline.as_deref(), Some("2026-11-20"));
        }
        _ => panic!("mode=extract 必须解析成候选"),
    }
    let fill = r#"{"mode":"fill","fields":{"name":{"value":"编制台账","evidence":"编制台账"}},"others":0,"notes":[]}"#;
    match super::extract::parse_task_delivery(fill, source, today, &[]).unwrap() {
        super::extract::TaskDelivery::Fill(fill) => {
            assert_eq!(fill.name.unwrap().value, "编制台账");
        }
        _ => panic!("mode=fill 必须解析成表单填写"),
    }
    // 缺 mode、证据不在原文里、日期没有原文支撑，都照旧拒绝。
    assert!(super::extract::parse_task_delivery(r#"{"items":[]}"#, source, today, &[]).is_err());
    let alien = extract.replace("办公室牵头编制台账", "材料里没有这句");
    assert!(super::extract::parse_task_delivery(&alien, source, today, &[]).is_err());
    let far_date = extract.replace("2026-11-20", "2027-03-01");
    let items = match super::extract::parse_task_delivery(&far_date, source, today, &[]).unwrap() {
        super::extract::TaskDelivery::Extract(items) => items,
        _ => panic!("mode=extract 必须解析成候选"),
    };
    let checked = super::extract::check_proposal_dates(items, source, today);
    assert!(checked[0].deadline.is_none(), "原文没有的日期必须被清空");
}

#[test]
fn task_store_search_filters_and_caps_results() {
    let mut store = Store::open(":memory:").unwrap();
    let mut first = task("台账整理");
    first.progress = "已完成汇总".into();
    store.save(&first, "创建", "").unwrap();
    let mut second = task("专项检查");
    second.owner_name = "李四".into();
    store.save(&second, "创建", "").unwrap();
    let closed = task("台账归档");
    store.save(&closed, "创建", "").unwrap();
    store.soft_delete(&closed.id).unwrap();

    assert_eq!(
        store.search("台账", 20).unwrap().len(),
        1,
        "已删除任务不进检索"
    );
    let by_owner = store.search("李四", 20).unwrap();
    assert_eq!(by_owner.len(), 1);
    assert_eq!(by_owner[0].name, "专项检查");
    assert_eq!(store.search("", 20).unwrap().len(), 2);
    assert_eq!(store.search("", 1).unwrap().len(), 1);
    assert_eq!(store.get(&first.id).unwrap().unwrap().name, "台账整理");
    assert!(store.get("no-such").unwrap().is_none());
}
