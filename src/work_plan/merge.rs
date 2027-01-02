use super::model::*;
use super::store::PlanDoc;
use super::week;
use super::xlsx::ImportedDoc;
use anyhow::{Result, bail};
use std::collections::{BTreeMap, HashMap, HashSet};

const UNGROUPED_NAME: &str = "未分组";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImportWriteMode {
    #[default]
    Merge,
    ReplaceAll,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportDiffSummary {
    pub added_count: usize,
    pub updated_count: usize,
    pub kept_count: usize,
    pub removed_count: usize,
    pub lines: Vec<String>,
}

impl ImportDiffSummary {
    pub fn is_destructive(&self) -> bool {
        self.removed_count > 0
    }

    pub fn headline(&self) -> String {
        let mut text = format!(
            "新增 {} · 更新 {} · 保留 {}",
            self.added_count, self.updated_count, self.kept_count
        );
        if self.removed_count > 0 {
            text.push_str(&format!(" · 移除 {}", self.removed_count));
        }
        text
    }
}

fn is_fallback_ungrouped_only(incoming: &WeeklyDoc) -> bool {
    !incoming.groups.is_empty()
        && incoming
            .groups
            .iter()
            .all(|g| g.name.trim().is_empty() || g.name.trim() == UNGROUPED_NAME)
}

fn fresh_unique_id(used: &mut HashSet<String>) -> String {
    loop {
        let id = uuid::Uuid::new_v4().to_string();
        if used.insert(id.clone()) {
            return id;
        }
    }
}

fn fallback_new_task_group(work: &WeeklyDoc, code: &str) -> String {
    let code = code.trim();
    if let Some((prefix, _)) = code.split_once('-')
        && !prefix.trim().is_empty()
    {
        let prefix = prefix.trim();
        let mut groups: HashSet<&str> = HashSet::new();
        for task in &work.tasks {
            let tcode = task.code.trim();
            if let Some((tp, _)) = tcode.split_once('-')
                && tp.trim() == prefix
                && !task.group_id.is_empty()
            {
                groups.insert(task.group_id.as_str());
            }
        }
        if groups.len() == 1 {
            return groups.into_iter().next().unwrap_or_default().to_string();
        }
    }
    work.groups
        .iter()
        .find(|g| g.name.trim() == UNGROUPED_NAME)
        .map(|g| g.id.clone())
        .unwrap_or_default()
}

struct WeeklyTaskMatch {
    existing_index: Option<usize>,
    explicit_group_id: Option<String>,
}

fn match_weekly_tasks(
    existing_tasks: &[WeekTask],
    incoming: &WeeklyDoc,
    group_map: &HashMap<String, String>,
) -> Vec<WeeklyTaskMatch> {
    let mut already_matched = vec![false; existing_tasks.len()];
    let mut out = Vec::with_capacity(incoming.tasks.len());
    for task in &incoming.tasks {
        let explicit_group_id = if !task.group_id.is_empty() {
            group_map.get(&task.group_id).cloned()
        } else {
            None
        };
        let mut found: Option<usize> = None;
        if !task.id.is_empty() {
            found = existing_tasks
                .iter()
                .enumerate()
                .find(|(i, t)| !already_matched[*i] && t.id == task.id)
                .map(|(i, _)| i);
        }
        if found.is_none() {
            let code = task.code.trim();
            if !code.is_empty() {
                if let Some(gid) = explicit_group_id.as_deref() {
                    found = existing_tasks
                        .iter()
                        .enumerate()
                        .find(|(i, t)| {
                            !already_matched[*i] && t.group_id == gid && t.code.trim() == code
                        })
                        .map(|(i, _)| i)
                        .or_else(|| {
                            let mut global = existing_tasks
                                .iter()
                                .enumerate()
                                .filter(|(i, t)| !already_matched[*i] && t.code.trim() == code)
                                .map(|(i, _)| i);
                            let first = global.next();
                            if first.is_some() && global.next().is_none() {
                                first
                            } else {
                                None
                            }
                        });
                } else {
                    let mut global = existing_tasks
                        .iter()
                        .enumerate()
                        .filter(|(i, t)| !already_matched[*i] && t.code.trim() == code)
                        .map(|(i, _)| i);
                    let first = global.next();
                    if first.is_some() && global.next().is_none() {
                        found = first;
                    }
                }
            }
        }
        if found.is_none() {
            let name = task.name.trim();
            if !name.is_empty() {
                let mut candidates = existing_tasks
                    .iter()
                    .enumerate()
                    .filter(|(i, t)| {
                        !already_matched[*i]
                            && t.name.trim() == name
                            && explicit_group_id
                                .as_deref()
                                .is_none_or(|gid| t.group_id == gid)
                    })
                    .map(|(i, _)| i);
                let first = candidates.next();
                if first.is_some() && candidates.next().is_none() {
                    found = first;
                }
            }
        }
        if let Some(index) = found {
            already_matched[index] = true;
        }
        out.push(WeeklyTaskMatch {
            existing_index: found,
            explicit_group_id,
        });
    }
    out
}

fn week_entry_content_eq(a: &WeekEntry, b: &WeekEntry) -> bool {
    a.plan == b.plan && a.exec == b.exec && a.status == b.status
}

fn non_empty_entries_by_key(entries: &[WeekEntry]) -> HashMap<(String, String), &WeekEntry> {
    let mut map = HashMap::new();
    for entry in entries.iter().filter(|e| !e.is_empty()) {
        let week_start = week::normalize_week_start(&entry.week_start);
        if week::parse_date(&week_start).is_some() {
            map.insert((entry.task_id.clone(), week_start), entry);
        }
    }
    map
}

pub fn merge_weekly_incoming(
    existing: &WeeklyDoc,
    incoming: &WeeklyDoc,
) -> (WeeklyDoc, ImportDiffSummary) {
    let mut work = existing.clone();
    let fallback_ungrouped = is_fallback_ungrouped_only(incoming);
    let existing_group_count = work.groups.len();

    let mut group_ids: HashSet<String> = work.groups.iter().map(|g| g.id.clone()).collect();
    let mut incoming_group_map: HashMap<String, String> = HashMap::new();
    let mut added_group_names: Vec<String> = Vec::new();
    for group in &incoming.groups {
        if group.id.is_empty() || incoming_group_map.contains_key(&group.id) {
            continue;
        }
        let trimmed = group.name.trim();
        if fallback_ungrouped && (trimmed.is_empty() || trimmed == UNGROUPED_NAME) {
            continue;
        }
        if let Some(found) = work.groups.iter().find(|g| g.name.trim() == trimmed) {
            incoming_group_map.insert(group.id.clone(), found.id.clone());
        } else {
            let id = if !group_ids.contains(&group.id) {
                group_ids.insert(group.id.clone());
                group.id.clone()
            } else {
                fresh_unique_id(&mut group_ids)
            };
            let name = if trimmed.is_empty() {
                UNGROUPED_NAME.to_string()
            } else {
                trimmed.to_string()
            };
            work.groups.push(WeekGroup {
                id: id.clone(),
                name: name.clone(),
            });
            incoming_group_map.insert(group.id.clone(), id);
            added_group_names.push(name);
        }
    }

    let matches = match_weekly_tasks(&existing.tasks, incoming, &incoming_group_map);
    let mut task_ids: HashSet<String> = work.tasks.iter().map(|t| t.id.clone()).collect();
    let mut incoming_id_to_work_id: HashMap<String, String> = HashMap::new();

    for (pos, task) in incoming.tasks.iter().enumerate() {
        let m = &matches[pos];
        if let Some(index) = m.existing_index {
            let target = &mut work.tasks[index];
            if !task.name.is_empty() {
                target.name = task.name.clone();
            }
            if !task.code.is_empty() {
                target.code = task.code.clone();
            }
            if !task.owners.is_empty() {
                target.owners = task.owners.clone();
            }
            if !task.source.is_empty() {
                target.source = task.source.clone();
            }
            if let Some(gid) = &m.explicit_group_id
                && !gid.is_empty()
            {
                target.group_id = gid.clone();
            }
            if !task.id.is_empty() {
                incoming_id_to_work_id
                    .entry(task.id.clone())
                    .or_insert_with(|| target.id.clone());
            }
        } else {
            let id = if !task.id.is_empty() && !task_ids.contains(&task.id) {
                task_ids.insert(task.id.clone());
                task.id.clone()
            } else {
                fresh_unique_id(&mut task_ids)
            };
            let group_id = m
                .explicit_group_id
                .clone()
                .filter(|gid| !gid.is_empty())
                .unwrap_or_else(|| fallback_new_task_group(&work, &task.code));
            work.tasks.push(WeekTask {
                id: id.clone(),
                group_id,
                code: task.code.clone(),
                name: task.name.clone(),
                source: task.source.clone(),
                owners: task.owners.clone(),
                archived: task.archived,
            });
            if !task.id.is_empty() {
                incoming_id_to_work_id.insert(task.id.clone(), id);
            }
        }
    }

    let work_task_ids: HashSet<&str> = work.tasks.iter().map(|t| t.id.as_str()).collect();
    let mut upserts: BTreeMap<(String, String), WeekEntry> = BTreeMap::new();
    let mut touched_weeks: HashSet<String> = HashSet::new();
    for entry in &incoming.entries {
        let resolved_task_id = if !entry.task_id.is_empty() {
            incoming_id_to_work_id
                .get(&entry.task_id)
                .map(String::as_str)
                .or_else(|| {
                    if work_task_ids.contains(entry.task_id.as_str()) {
                        Some(entry.task_id.as_str())
                    } else {
                        None
                    }
                })
        } else {
            None
        };
        let Some(task_id) = resolved_task_id else {
            continue;
        };
        let week_start = week::normalize_week_start(&entry.week_start);
        if week::parse_date(&week_start).is_none() {
            continue;
        }
        touched_weeks.insert(week_start.clone());
        upserts.insert(
            (task_id.to_string(), week_start.clone()),
            WeekEntry {
                task_id: task_id.to_string(),
                week_start,
                plan: entry.plan.clone(),
                exec: entry.exec.clone(),
                status: entry.status,
            },
        );
    }

    let old_nonempty = non_empty_entries_by_key(&existing.entries);
    let mut untouched = Vec::new();
    let mut in_touched_weeks = Vec::new();
    for entry in std::mem::take(&mut work.entries) {
        let normalized_week = week::normalize_week_start(&entry.week_start);
        if touched_weeks.contains(&normalized_week) {
            if !upserts.contains_key(&(entry.task_id.clone(), normalized_week)) {
                in_touched_weeks.push(entry);
            }
        } else {
            untouched.push(entry);
        }
    }
    in_touched_weeks.extend(upserts.into_values());
    work.entries = in_touched_weeks;
    work.normalize_entries();
    let mut merged_entries = std::mem::take(&mut work.entries);
    merged_entries.extend(untouched);
    merged_entries.sort_by(|a, b| {
        (a.task_id.as_str(), a.week_start.as_str())
            .cmp(&(b.task_id.as_str(), b.week_start.as_str()))
    });
    work.entries = merged_entries;

    let new_nonempty = non_empty_entries_by_key(&work.entries);
    let mut added_count = 0usize;
    let mut updated_count = 0usize;
    let mut kept_count = 0usize;
    let mut cleared_count = 0usize;
    for (key, new_entry) in &new_nonempty {
        match old_nonempty.get(key) {
            None => added_count += 1,
            Some(old_entry) if week_entry_content_eq(old_entry, new_entry) => kept_count += 1,
            Some(_) => updated_count += 1,
        }
    }
    for key in old_nonempty.keys() {
        if !new_nonempty.contains_key(key) {
            updated_count += 1;
            cleared_count += 1;
        }
    }

    let tasks_added = work
        .tasks
        .iter()
        .filter(|t| !existing.tasks.iter().any(|et| et.id == t.id))
        .count();
    let mut tasks_updated = 0usize;
    for task in &work.tasks {
        if let Some(old) = existing.tasks.iter().find(|et| et.id == task.id)
            && (old.name != task.name
                || old.code != task.code
                || old.owners != task.owners
                || old.source != task.source
                || old.group_id != task.group_id)
        {
            tasks_updated += 1;
        }
    }
    let tasks_kept = existing.tasks.len().saturating_sub(tasks_updated);

    let group_line = if added_group_names.is_empty() {
        format!("组别：无新增组别，原有 {existing_group_count} 个组别全部保留")
    } else {
        format!(
            "组别：新增 {} 个（{}），原有 {existing_group_count} 个组别全部保留",
            added_group_names.len(),
            added_group_names.join("、")
        )
    };
    let mut entry_line = format!(
        "周填报（摘要计数单位）：新增 {added_count} 条、更新 {updated_count} 条、保留未变 {kept_count} 条"
    );
    if cleared_count > 0 {
        entry_line.push_str(&format!(
            "（其中按表中空白单元格清空原有填报 {cleared_count} 条）"
        ));
    }

    let lines = vec![
        group_line,
        format!(
            "任务：新增 {tasks_added} 项、更新 {tasks_updated} 项、保持原样 {tasks_kept} 项（原有任务共 {} 项，合并后共 {} 项）",
            existing.tasks.len(),
            work.tasks.len()
        ),
        entry_line,
        "未删除任何原有任务、组别或其他周填报".to_string(),
    ];

    (
        work,
        ImportDiffSummary {
            added_count,
            updated_count,
            kept_count,
            removed_count: 0,
            lines,
        },
    )
}

fn road_node_content_eq(a: &RoadNode, b: &RoadNode) -> bool {
    a.name == b.name
        && week::normalize_due_date(&a.due_date) == week::normalize_due_date(&b.due_date)
        && a.deliverable == b.deliverable
        && a.acceptance == b.acceptance
        && a.acceptance_items == b.acceptance_items
        && a.responsible == b.responsible
        && a.status == b.status
}

fn apply_incoming_node_content(target: &mut RoadNode, incoming: &RoadNode) {
    if !incoming.name.is_empty() {
        target.name = incoming.name.clone();
    }
    target.due_date = week::normalize_due_date(&incoming.due_date);
    target.deliverable = incoming.deliverable.clone();
    target.acceptance = incoming.acceptance.clone();
    target.acceptance_items = incoming.acceptance_items.clone();
    if !incoming.responsible.is_empty() {
        target.responsible = incoming.responsible.clone();
    }
    if target.acceptance_items.is_empty() {
        target.status = incoming.status;
    } else {
        target.status = target.effective_status();
    }
}

pub fn merge_roadmap_incoming(
    existing: &RoadmapDoc,
    incoming: &RoadmapDoc,
) -> (RoadmapDoc, ImportDiffSummary) {
    let mut work = existing.clone();
    let mut cat_ids: HashSet<String> = work.categories.iter().map(|c| c.id.clone()).collect();
    let mut task_ids: HashSet<String> = work
        .categories
        .iter()
        .flat_map(|c| &c.tasks)
        .map(|t| t.id.clone())
        .collect();
    let mut node_ids: HashSet<String> = work
        .categories
        .iter()
        .flat_map(|c| &c.tasks)
        .flat_map(|t| &t.nodes)
        .map(|n| n.id.clone())
        .collect();

    let mut cat_work_index: Vec<usize> = Vec::with_capacity(incoming.categories.len());
    let mut added_category_names: Vec<String> = Vec::new();
    for category in &incoming.categories {
        let trimmed_name = category.name.trim();
        let found = if !category.id.is_empty() {
            work.categories
                .iter()
                .position(|c| c.id == category.id)
                .or_else(|| {
                    if trimmed_name.is_empty() {
                        None
                    } else {
                        work.categories
                            .iter()
                            .position(|c| c.name.trim() == trimmed_name)
                    }
                })
        } else if trimmed_name.is_empty() {
            None
        } else {
            work.categories
                .iter()
                .position(|c| c.name.trim() == trimmed_name)
        };
        let index = match found {
            Some(index) => index,
            None => {
                let id = if !category.id.is_empty() && !cat_ids.contains(&category.id) {
                    cat_ids.insert(category.id.clone());
                    category.id.clone()
                } else {
                    fresh_unique_id(&mut cat_ids)
                };
                work.categories.push(RoadCategory {
                    id,
                    name: category.name.clone(),
                    tasks: Vec::new(),
                });
                added_category_names.push(if trimmed_name.is_empty() {
                    "未命名类别".to_string()
                } else {
                    trimmed_name.to_string()
                });
                work.categories.len() - 1
            }
        };
        cat_work_index.push(index);
    }

    let mut incoming_positions_by_work_cat: Vec<(usize, Vec<usize>)> = Vec::new();
    for (pos, &ci) in cat_work_index.iter().enumerate() {
        if let Some(entry) = incoming_positions_by_work_cat
            .iter_mut()
            .find(|(existing_ci, _)| *existing_ci == ci)
        {
            entry.1.push(pos);
        } else {
            incoming_positions_by_work_cat.push((ci, vec![pos]));
        }
    }

    for (ci, incoming_cat_positions) in incoming_positions_by_work_cat {
        let mut used_task_indices: HashSet<usize> = HashSet::new();
        let mut used_node_indices: HashMap<usize, HashSet<usize>> = HashMap::new();
        for inc_cat_pos in incoming_cat_positions {
            let inc_cat = &incoming.categories[inc_cat_pos];
            for task in &inc_cat.tasks {
                let ti = match find_road_task_in_cat(
                    &work.categories[ci].tasks,
                    task,
                    &used_task_indices,
                ) {
                    Some(ti) => {
                        used_task_indices.insert(ti);
                        let target = &mut work.categories[ci].tasks[ti];
                        if !task.code.is_empty() {
                            target.code = task.code.clone();
                        }
                        if !task.subcategory.is_empty() {
                            target.subcategory = task.subcategory.clone();
                        }
                        if !task.name.is_empty() {
                            target.name = task.name.clone();
                        }
                        ti
                    }
                    None => {
                        let id = if !task.id.is_empty() && !task_ids.contains(&task.id) {
                            task_ids.insert(task.id.clone());
                            task.id.clone()
                        } else {
                            fresh_unique_id(&mut task_ids)
                        };
                        work.categories[ci].tasks.push(RoadTask {
                            id,
                            code: task.code.clone(),
                            subcategory: task.subcategory.clone(),
                            name: task.name.clone(),
                            nodes: Vec::new(),
                        });
                        let ti = work.categories[ci].tasks.len() - 1;
                        used_task_indices.insert(ti);
                        ti
                    }
                };

                let target_task = &mut work.categories[ci].tasks[ti];
                let consumed = used_node_indices.entry(ti).or_default();
                for node in &task.nodes {
                    if let Some(ni) = find_road_node_in_task(&target_task.nodes, node, consumed) {
                        consumed.insert(ni);
                        let target = &mut target_task.nodes[ni];
                        apply_incoming_node_content(target, node);
                    } else {
                        let id = if !node.id.is_empty() && !node_ids.contains(&node.id) {
                            node_ids.insert(node.id.clone());
                            node.id.clone()
                        } else {
                            fresh_unique_id(&mut node_ids)
                        };
                        let mut new_node = node.clone();
                        apply_incoming_node_content(&mut new_node, node);
                        new_node.id = id;
                        target_task.nodes.push(new_node);
                    }
                }
            }
        }
    }

    let old_tasks: HashMap<&str, &RoadTask> = existing
        .categories
        .iter()
        .flat_map(|c| &c.tasks)
        .map(|t| (t.id.as_str(), t))
        .collect();
    let old_nodes: HashMap<&str, &RoadNode> = existing
        .categories
        .iter()
        .flat_map(|c| &c.tasks)
        .flat_map(|t| &t.nodes)
        .map(|n| (n.id.as_str(), n))
        .collect();

    let mut added_count = 0usize;
    let mut updated_count = 0usize;
    let mut kept_count = 0usize;
    let mut tasks_added = 0usize;
    let mut tasks_updated = 0usize;
    let mut tasks_kept = 0usize;
    for category in &work.categories {
        for task in &category.tasks {
            match old_tasks.get(task.id.as_str()) {
                None => tasks_added += 1,
                Some(old_task) => {
                    let meta_changed = old_task.code != task.code
                        || old_task.subcategory != task.subcategory
                        || old_task.name != task.name;
                    let node_changed = task.nodes.iter().any(|n| {
                        old_nodes
                            .get(n.id.as_str())
                            .is_none_or(|on| !road_node_content_eq(on, n))
                    });
                    if meta_changed || node_changed {
                        tasks_updated += 1;
                    } else {
                        tasks_kept += 1;
                    }
                }
            }
            for node in &task.nodes {
                match old_nodes.get(node.id.as_str()) {
                    None => added_count += 1,
                    Some(old_node) if road_node_content_eq(old_node, node) => kept_count += 1,
                    Some(_) => updated_count += 1,
                }
            }
        }
    }

    let total_tasks = tasks_added + tasks_updated + tasks_kept;
    let total_nodes = added_count + updated_count + kept_count;
    let cat_part = if added_category_names.is_empty() {
        "无新增类别".to_string()
    } else {
        format!(
            "新增 {} 个（{}）",
            added_category_names.len(),
            added_category_names.join("、")
        )
    };
    let lines = vec![
        format!(
            "类别：{cat_part}，原有 {} 个类别全部保留（合并后共 {} 个）",
            existing.categories.len(),
            work.categories.len()
        ),
        format!(
            "重点任务：新增 {tasks_added} 项、更新 {tasks_updated} 项、未变 {tasks_kept} 项（共 {total_tasks} 项）"
        ),
        format!(
            "节点（摘要计数单位）：新增 {added_count} 个、更新 {updated_count} 个、保留 {kept_count} 个（共 {total_nodes} 个）"
        ),
        "未删除任何原有类别、任务或节点".to_string(),
    ];

    (
        work,
        ImportDiffSummary {
            added_count,
            updated_count,
            kept_count,
            removed_count: 0,
            lines,
        },
    )
}

fn find_road_task_in_cat(
    tasks: &[RoadTask],
    incoming: &RoadTask,
    used: &HashSet<usize>,
) -> Option<usize> {
    if !incoming.id.is_empty()
        && let Some(index) = tasks
            .iter()
            .enumerate()
            .find(|(i, t)| !used.contains(i) && t.id == incoming.id)
            .map(|(i, _)| i)
            .or_else(|| tasks.iter().position(|t| t.id == incoming.id))
    {
        return Some(index);
    }
    let code = incoming.code.trim();
    if !code.is_empty()
        && let Some(index) = tasks
            .iter()
            .enumerate()
            .find(|(i, t)| !used.contains(i) && !t.code.trim().is_empty() && t.code.trim() == code)
            .map(|(i, _)| i)
    {
        return Some(index);
    }
    let name = incoming.name.trim();
    if !name.is_empty() {
        let mut candidates = tasks
            .iter()
            .enumerate()
            .filter(|(i, t)| !used.contains(i) && t.name.trim() == name)
            .map(|(i, _)| i);
        let first = candidates.next();
        if first.is_some() && candidates.next().is_none() {
            return first;
        }
    }
    None
}

fn find_road_node_in_task(
    nodes: &[RoadNode],
    incoming: &RoadNode,
    used: &HashSet<usize>,
) -> Option<usize> {
    if !incoming.id.is_empty()
        && let Some(index) = nodes
            .iter()
            .enumerate()
            .find(|(i, n)| !used.contains(i) && n.id == incoming.id)
            .map(|(i, _)| i)
    {
        return Some(index);
    }
    let name = incoming.name.trim();
    if !name.is_empty() {
        let mut candidates = nodes
            .iter()
            .enumerate()
            .filter(|(i, n)| !used.contains(i) && n.name.trim() == name)
            .map(|(i, _)| i);
        let first = candidates.next();
        if first.is_some() && candidates.next().is_none() {
            return first;
        }
    }
    None
}

fn find_cat_index(
    categories: &[RoadCategory],
    incoming: &RoadCategory,
    used: &HashSet<usize>,
) -> Option<usize> {
    if !incoming.id.is_empty()
        && let Some(index) = categories
            .iter()
            .enumerate()
            .find(|(i, c)| !used.contains(i) && c.id == incoming.id)
            .map(|(i, _)| i)
    {
        return Some(index);
    }
    let name = incoming.name.trim();
    if !name.is_empty() {
        let mut candidates = categories
            .iter()
            .enumerate()
            .filter(|(i, c)| !used.contains(i) && c.name.trim() == name)
            .map(|(i, _)| i);
        let first = candidates.next();
        if first.is_some() && candidates.next().is_none() {
            return first;
        }
    }
    None
}

pub fn preview_import_diff(
    existing: &PlanDoc,
    incoming: &ImportedDoc,
    mode: ImportWriteMode,
) -> Result<ImportDiffSummary> {
    match (existing, incoming) {
        (PlanDoc::Roadmap(existing), ImportedDoc::Roadmap(incoming)) => Ok(match mode {
            ImportWriteMode::Merge => merge_roadmap_incoming(existing, incoming).1,
            ImportWriteMode::ReplaceAll => roadmap_replace_all_summary(existing, incoming),
        }),
        (PlanDoc::Weekly(existing), ImportedDoc::Weekly(incoming)) => Ok(match mode {
            ImportWriteMode::Merge => merge_weekly_incoming(existing, incoming).1,
            ImportWriteMode::ReplaceAll => weekly_replace_all_summary(existing, incoming),
        }),
        (PlanDoc::Roadmap(_), ImportedDoc::Weekly(_)) => {
            bail!("导入文件是「周工作计划」，不能导入到「路线图」目标中，请选择类型一致的目标计划")
        }
        (PlanDoc::Weekly(_), ImportedDoc::Roadmap(_)) => {
            bail!("导入文件是「路线图」，不能导入到「周工作计划」目标中，请选择类型一致的目标计划")
        }
    }
}

fn roadmap_replace_all_summary(existing: &RoadmapDoc, incoming: &RoadmapDoc) -> ImportDiffSummary {
    let mut used_cats: HashSet<usize> = HashSet::new();
    let mut used_tasks: HashMap<usize, HashSet<usize>> = HashMap::new();
    let mut matched_task_paths: HashSet<(usize, usize)> = HashSet::new();
    let mut matched_node_paths: HashSet<(usize, usize, usize)> = HashSet::new();
    let mut used_nodes: HashMap<(usize, usize), HashSet<usize>> = HashMap::new();

    let mut added_count = 0usize;
    let mut updated_count = 0usize;
    let mut kept_count = 0usize;
    let mut added_tasks = 0usize;

    for inc_cat in &incoming.categories {
        let matched_ci = find_cat_index(&existing.categories, inc_cat, &used_cats);
        if let Some(ci) = matched_ci {
            used_cats.insert(ci);
        }
        for inc_task in &inc_cat.tasks {
            let mut matched_ti: Option<usize> = None;
            if let Some(ci) = matched_ci {
                let consumed_tasks = used_tasks.entry(ci).or_default();
                if let Some(ti) =
                    find_road_task_in_cat(&existing.categories[ci].tasks, inc_task, consumed_tasks)
                {
                    consumed_tasks.insert(ti);
                    matched_task_paths.insert((ci, ti));
                    matched_ti = Some(ti);
                }
            }
            match (matched_ci, matched_ti) {
                (Some(ci), Some(ti)) => {
                    let ext_task = &existing.categories[ci].tasks[ti];
                    let consumed_nodes = used_nodes.entry((ci, ti)).or_default();
                    for inc_node in &inc_task.nodes {
                        if let Some(ni) =
                            find_road_node_in_task(&ext_task.nodes, inc_node, consumed_nodes)
                        {
                            consumed_nodes.insert(ni);
                            if matched_node_paths.insert((ci, ti, ni)) {
                                if road_node_content_eq(&ext_task.nodes[ni], inc_node) {
                                    kept_count += 1;
                                } else {
                                    updated_count += 1;
                                }
                                continue;
                            }
                        }
                        added_count += 1;
                    }
                }
                _ => {
                    added_tasks += 1;
                    added_count += inc_task.nodes.len();
                }
            }
        }
    }

    let removed_cats = existing.categories.len().saturating_sub(used_cats.len());
    let removed_tasks = existing
        .categories
        .iter()
        .enumerate()
        .flat_map(|(ci, c)| (0..c.tasks.len()).map(move |ti| (ci, ti)))
        .filter(|path| !matched_task_paths.contains(path))
        .count();
    let removed_count = existing
        .categories
        .iter()
        .enumerate()
        .flat_map(|(ci, c)| {
            c.tasks
                .iter()
                .enumerate()
                .flat_map(move |(ti, t)| (0..t.nodes.len()).map(move |ni| (ci, ti, ni)))
        })
        .filter(|path| !matched_node_paths.contains(path))
        .count();
    let mut lines = Vec::new();
    if removed_cats > 0 || removed_tasks > 0 || removed_count > 0 {
        lines.push(format!(
            "整表替换将移除未列出的 {removed_cats} 个类别、{removed_tasks} 项重点任务、{removed_count} 个节点"
        ));
    } else {
        lines.push("整表替换不减少任何现有类别、重点任务或节点".to_string());
    }
    lines.push(format!(
        "整表替换（摘要计数单位为节点）：新增 {added_count} 个、更新 {updated_count} 个、保留 {kept_count} 个、移除 {removed_count} 个（合并后共 {} 个节点）",
        added_count + updated_count + kept_count
    ));
    lines.push(format!(
        "重点任务结构变化：新增未匹配的重点任务 {added_tasks} 项，替换后任务总数以文件为准"
    ));

    ImportDiffSummary {
        added_count,
        updated_count,
        kept_count,
        removed_count,
        lines,
    }
}

fn weekly_replace_all_summary(existing: &WeeklyDoc, incoming: &WeeklyDoc) -> ImportDiffSummary {
    let incoming_group_names: HashSet<&str> = incoming
        .groups
        .iter()
        .map(|g| g.name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    let removed_groups = existing
        .groups
        .iter()
        .filter(|g| !incoming_group_names.contains(g.name.trim()))
        .count();

    let mut group_map: HashMap<String, String> = HashMap::new();
    for ig in &incoming.groups {
        if ig.id.is_empty() {
            continue;
        }
        if let Some(eg) = existing
            .groups
            .iter()
            .find(|eg| eg.name.trim() == ig.name.trim())
        {
            group_map.insert(ig.id.clone(), eg.id.clone());
        }
    }
    let task_matches = match_weekly_tasks(&existing.tasks, incoming, &group_map);
    let mut matched_existing_task_ids: HashSet<&str> = HashSet::new();
    let mut incoming_task_id_to_existing: HashMap<&str, &str> = HashMap::new();
    for (pos, m) in task_matches.iter().enumerate() {
        if let Some(ti) = m.existing_index {
            let existing_id = existing.tasks[ti].id.as_str();
            matched_existing_task_ids.insert(existing_id);
            let incoming_id = incoming.tasks[pos].id.as_str();
            if !incoming_id.is_empty() {
                incoming_task_id_to_existing
                    .entry(incoming_id)
                    .or_insert(existing_id);
            }
        }
    }
    let removed_tasks = existing
        .tasks
        .iter()
        .filter(|t| !matched_existing_task_ids.contains(t.id.as_str()))
        .count();

    let old_nonempty = non_empty_entries_by_key(&existing.entries);
    let mut mapped_incoming: HashMap<(String, String), &WeekEntry> = HashMap::new();
    let mut unmapped_new_entries = 0usize;
    for entry in incoming.entries.iter().filter(|e| !e.is_empty()) {
        let week_start = week::normalize_week_start(&entry.week_start);
        if week::parse_date(&week_start).is_none() {
            continue;
        }
        if let Some(existing_task_id) = incoming_task_id_to_existing.get(entry.task_id.as_str()) {
            mapped_incoming.insert(((*existing_task_id).to_string(), week_start), entry);
        } else {
            unmapped_new_entries += 1;
        }
    }

    let mut added_count = unmapped_new_entries;
    let mut updated_count = 0usize;
    let mut kept_count = 0usize;
    for (key, inc_entry) in &mapped_incoming {
        match old_nonempty.get(key) {
            None => added_count += 1,
            Some(old_entry) if week_entry_content_eq(old_entry, inc_entry) => kept_count += 1,
            Some(_) => updated_count += 1,
        }
    }
    let mut removed_count = 0usize;
    let mut removed_task_entries = 0usize;
    for key in old_nonempty.keys() {
        if !mapped_incoming.contains_key(key) {
            removed_count += 1;
            if !matched_existing_task_ids.contains(key.0.as_str()) {
                removed_task_entries += 1;
            }
        }
    }
    let removed_on_kept_tasks = removed_count.saturating_sub(removed_task_entries);

    let mut lines = Vec::new();
    if removed_tasks > 0 || removed_count > 0 || removed_groups > 0 {
        lines.push(format!(
            "整表替换将移除未列出的 {removed_tasks} 项任务（含 {removed_task_entries} 周填报记录），并移除 {removed_groups} 个未列出组别"
        ));
    }
    if removed_on_kept_tasks > 0 {
        lines.push(format!(
            "整表替换还会移除已列出任务上未在文件中保留的 {removed_on_kept_tasks} 条原有周填报（未列出的周或已清空单元格）"
        ));
    }
    if lines.is_empty() {
        lines.push("整表替换不减少任何现有任务、组别或周填报".to_string());
    }
    lines.push(format!(
        "整表替换（摘要计数单位为周填报行）：新增 {added_count} 条、更新 {updated_count} 条、保留 {kept_count} 条、移除 {removed_count} 条"
    ));

    ImportDiffSummary {
        added_count,
        updated_count,
        kept_count,
        removed_count,
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_plan::xlsx::{WeeklyFilter, export_single_week_xlsx, parse_import};

    fn weeks10() -> Vec<String> {
        (0..10)
            .map(|i| format!("2026-{:02}-{:02}", 1 + i / 4, 5 + (i % 4) * 7))
            .collect()
    }

    fn sample_weekly_4x3_w10() -> WeeklyDoc {
        let mut doc = WeeklyDoc::blank("原周工作计划");
        doc.note = "原有备注".into();
        doc.id = "target-weekly-id".into();
        doc.manuscript_id = 77;
        doc.revision = 3;
        let group_names = ["综合组", "教学组", "学生组", "后勤组"];
        for (gi, gname) in group_names.iter().enumerate() {
            let gid = format!("g{}", gi + 1);
            doc.groups.push(WeekGroup {
                id: gid.clone(),
                name: (*gname).to_string(),
            });
            for ti in 0..3 {
                let code = format!("{}-{}", gi + 1, ti + 1);
                let tid = format!("task-{code}");
                doc.tasks.push(WeekTask {
                    id: tid.clone(),
                    group_id: gid.clone(),
                    code: code.clone(),
                    name: format!("任务{code}"),
                    source: format!("来源{code}"),
                    owners: vec![format!("负责人{code}")],
                    archived: gi == 3 && ti == 2,
                });
                for (wi, ws) in weeks10().iter().enumerate() {
                    doc.entries.push(WeekEntry {
                        task_id: tid.clone(),
                        week_start: ws.clone(),
                        plan: format!("{code}-W{wi}-计划"),
                        exec: format!("{code}-W{wi}-执行"),
                        status: WeekStatus::Normal,
                    });
                }
            }
        }
        doc
    }

    fn sparse_six_col_incoming_without_meta(week_start: &str) -> WeeklyDoc {
        let mut incoming = WeeklyDoc::blank("导入单周表");
        incoming.groups = vec![WeekGroup {
            id: "fallback-group-uuid".into(),
            name: UNGROUPED_NAME.into(),
        }];
        for (i, code) in ["1-1", "1-2", "2-1", "4-1"].iter().enumerate() {
            let id = format!("excel-task-{i}");
            incoming.tasks.push(WeekTask {
                id: id.clone(),
                group_id: "fallback-group-uuid".into(),
                code: (*code).to_string(),
                name: format!("导入{code}"),
                source: String::new(),
                owners: vec!["新负责人".into()],
                archived: false,
            });
            incoming.entries.push(WeekEntry {
                task_id: id,
                week_start: week_start.to_string(),
                plan: format!("W3更新计划-{code}"),
                exec: format!("W3更新执行-{code}"),
                status: if i % 2 == 0 {
                    WeekStatus::Watch
                } else {
                    WeekStatus::Lag
                },
            });
        }
        incoming.tasks.push(WeekTask {
            id: "excel-task-new".into(),
            group_id: "fallback-group-uuid".into(),
            code: "1-4".into(),
            name: "新增任务1-4".into(),
            source: String::new(),
            owners: vec!["新人".into()],
            archived: false,
        });
        incoming.entries.push(WeekEntry {
            task_id: "excel-task-new".into(),
            week_start: week_start.to_string(),
            plan: "新任务W3计划".into(),
            exec: String::new(),
            status: WeekStatus::Normal,
        });
        incoming
    }

    #[test]
    fn weekly_merge_sparse_no_meta_preserves_groups_tasks_and_other_weeks() {
        let existing = sample_weekly_4x3_w10();
        let w3 = weeks10()[2].clone();
        let incoming = sparse_six_col_incoming_without_meta(&w3);

        let (merged, summary) = merge_weekly_incoming(&existing, &incoming);

        assert_eq!(merged.id, existing.id);
        assert_eq!(merged.manuscript_id, existing.manuscript_id);
        assert_eq!(merged.revision, existing.revision);
        assert_eq!(merged.title, existing.title);
        assert_eq!(merged.note, existing.note);

        assert_eq!(merged.groups.len(), 4, "稀疏未分组回退不得新增组别");
        assert_eq!(merged.tasks.len(), 13, "12 个原任务 + 1 个新任务");
        for old_task in &existing.tasks {
            let now = merged
                .tasks
                .iter()
                .find(|t| t.id == old_task.id)
                .expect("原任务 UUID 必须保留");
            assert_eq!(
                now.group_id, old_task.group_id,
                "{} 不得被搬到未分组",
                old_task.code
            );
            assert_eq!(now.archived, old_task.archived, "归档标记不得隐式改变");
            if ["1-1", "1-2", "2-1", "4-1"].contains(&old_task.code.as_str()) {
                assert!(now.name.starts_with("导入"), "匹配任务名称按导入更新");
                assert_eq!(
                    now.source, old_task.source,
                    "6 列无来源字段时不得清空原有来源"
                );
            }
            for (wi, ws) in weeks10().iter().enumerate() {
                if wi == 2 {
                    continue;
                }
                let before = existing.entry(&old_task.id, ws).unwrap();
                let after = merged.entry(&old_task.id, ws).unwrap();
                assert_eq!(
                    before,
                    after,
                    "{} 的第 {} 周（非目标周）填报必须原样保留",
                    old_task.code,
                    wi + 1
                );
            }
        }

        let t11 = merged.tasks.iter().find(|t| t.code == "1-1").unwrap();
        let e11 = merged.entry(&t11.id, &w3).unwrap();
        assert_eq!(e11.plan, "W3更新计划-1-1");
        assert_eq!(e11.exec, "W3更新执行-1-1");
        assert_eq!(e11.status, WeekStatus::Watch);

        let new_task = merged.tasks.iter().find(|t| t.code == "1-4").unwrap();
        assert_eq!(merged.group_name(&new_task.group_id), "综合组");
        assert_eq!(
            merged.entry(&new_task.id, &w3).unwrap().plan,
            "新任务W3计划"
        );

        assert_eq!(summary.removed_count, 0);
        assert!(!summary.is_destructive());
        assert!(
            summary
                .lines
                .iter()
                .any(|l| l.contains("未删除任何原有任务、组别或其他周填报"))
        );
        assert_eq!(
            summary.headline(),
            format!(
                "新增 {} · 更新 {} · 保留 {}",
                summary.added_count, summary.updated_count, summary.kept_count
            )
        );
    }

    #[test]
    fn weekly_merge_real_single_week_roundtrip_with_and_without_meta() {
        let existing = sample_weekly_4x3_w10();
        let w3 = weeks10()[2].clone();
        let mut export_src = existing.clone();
        export_src.entries.retain(|e| e.week_start == w3);
        export_src.tasks[0].archived = true;
        export_src.tasks[0].archived = false;

        let bytes = export_single_week_xlsx(&export_src, &w3, &WeeklyFilter::default()).unwrap();
        let preview = parse_import(&bytes).unwrap();
        let ImportedDoc::Weekly(incoming_meta) = preview.doc else {
            panic!("应为周工作计划");
        };
        let mut edited = (*incoming_meta).clone();
        let t11_inc = edited
            .tasks
            .iter()
            .find(|t| t.code == "1-1")
            .unwrap()
            .id
            .clone();
        for e in &mut edited.entries {
            if e.task_id == t11_inc && e.week_start == w3 {
                e.plan = "Excel里改过的W3计划".into();
                e.status = WeekStatus::Lag;
            }
        }
        let (merged_meta, s_meta) = merge_weekly_incoming(&existing, &edited);
        assert_eq!(
            merged_meta.groups.len(),
            4,
            "有 meta 同名组别合并，不新增组别"
        );
        assert_eq!(merged_meta.tasks.len(), 12);
        assert_eq!(
            merged_meta.entry(&existing.tasks[0].id, &w3).unwrap().plan,
            "Excel里改过的W3计划"
        );
        assert_eq!(
            merged_meta
                .entry(&existing.tasks[0].id, &w3)
                .unwrap()
                .status,
            WeekStatus::Lag
        );
        assert_eq!(s_meta.removed_count, 0);

        let sheets = crate::work_plan::xlsx::read::read_workbook(&bytes).unwrap();
        let visible = sheets.iter().find(|s| !s.hidden).unwrap();
        let no_meta = crate::work_plan::xlsx::weekly::import_weekly_sheet(visible, None)
            .unwrap()
            .doc;
        let (merged_no_meta, s_no_meta) = merge_weekly_incoming(&existing, &no_meta);
        assert_eq!(
            merged_no_meta.groups.len(),
            4,
            "无 meta 未分组兜底不得新增组别"
        );
        assert_eq!(
            merged_no_meta.tasks.len(),
            12,
            "按 code 匹配不得重复新增任务"
        );
        for old_task in &existing.tasks {
            assert_eq!(
                merged_no_meta
                    .tasks
                    .iter()
                    .find(|t| t.id == old_task.id)
                    .unwrap()
                    .group_id,
                old_task.group_id,
                "无 meta 导入不得把 {} 搬出原组",
                old_task.code
            );
        }
        assert_eq!(s_no_meta.removed_count, 0);
        let preview_merge = preview_import_diff(
            &PlanDoc::Weekly(existing.clone()),
            &ImportedDoc::Weekly(Box::new(edited.clone())),
            ImportWriteMode::Merge,
        )
        .unwrap();
        let (_, direct_merge) = merge_weekly_incoming(&existing, &edited);
        assert_eq!(
            preview_merge, direct_merge,
            "Merge 预览数字必须与纯合并结果一致"
        );
    }

    #[test]
    fn weekly_replace_all_preview_reports_removed_and_merge_does_not() {
        let existing = sample_weekly_4x3_w10();
        let w3 = weeks10()[2].clone();
        let incoming = sparse_six_col_incoming_without_meta(&w3);

        let existing_pd = PlanDoc::Weekly(existing.clone());
        let incoming_id = ImportedDoc::Weekly(Box::new(incoming));

        let merge_summary =
            preview_import_diff(&existing_pd, &incoming_id, ImportWriteMode::Merge).unwrap();
        assert_eq!(merge_summary.removed_count, 0);
        assert!(!merge_summary.is_destructive());

        let replace_summary =
            preview_import_diff(&existing_pd, &incoming_id, ImportWriteMode::ReplaceAll).unwrap();
        assert!(replace_summary.removed_count > 0);
        assert!(replace_summary.is_destructive());
        assert_eq!(replace_summary.removed_count, 116);
        assert_eq!(
            replace_summary.kept_count + replace_summary.updated_count,
            4
        );
        assert_eq!(
            replace_summary.headline(),
            format!(
                "新增 {} · 更新 {} · 保留 {} · 移除 116",
                replace_summary.added_count,
                replace_summary.updated_count,
                replace_summary.kept_count
            )
        );
        let all_lines = replace_summary.lines.join("\n");
        assert!(
            all_lines.contains("整表替换将移除未列出的 8 项任务"),
            "{all_lines}"
        );

        assert!(
            preview_import_diff(
                &PlanDoc::Roadmap(RoadmapDoc::blank("路线")),
                &ImportedDoc::Weekly(Box::new(WeeklyDoc::blank("周"))),
                ImportWriteMode::Merge,
            )
            .is_err()
        );
    }

    fn sample_roadmap_two_cats() -> RoadmapDoc {
        let mut doc = RoadmapDoc::blank("原路线图");
        doc.id = "road-id".into();
        doc.manuscript_id = 55;
        doc.revision = 4;
        doc.categories = vec![
            RoadCategory {
                id: "cat-a".into(),
                name: "课程建设".into(),
                tasks: vec![
                    RoadTask {
                        id: "task-a1".into(),
                        code: "1".into(),
                        subcategory: "开发".into(),
                        name: "建设课程群".into(),
                        nodes: vec![
                            RoadNode {
                                id: "node-a1-1".into(),
                                name: "完成调研".into(),
                                due_date: "2026-06-15".into(),
                                deliverable: "调研报告".into(),
                                ..RoadNode::default()
                            },
                            RoadNode {
                                id: "node-a1-2".into(),
                                name: "完成框架".into(),
                                due_date: "2026-09-30".into(),
                                deliverable: "框架文件".into(),
                                ..RoadNode::default()
                            },
                        ],
                    },
                    RoadTask {
                        id: "task-a2".into(),
                        code: "2".into(),
                        subcategory: "评价".into(),
                        name: "评价改革".into(),
                        nodes: vec![RoadNode {
                            id: "node-a2-1".into(),
                            name: "发布细则".into(),
                            due_date: "2026-05-20".into(),
                            ..RoadNode::default()
                        }],
                    },
                ],
            },
            RoadCategory {
                id: "cat-b".into(),
                name: "队伍发展".into(),
                tasks: vec![RoadTask {
                    id: "task-b1".into(),
                    code: "3".into(),
                    subcategory: "研修".into(),
                    name: "导师制".into(),
                    nodes: vec![RoadNode {
                        id: "node-b1-1".into(),
                        name: "结对备案".into(),
                        due_date: "2026-04-10".into(),
                        ..RoadNode::default()
                    }],
                }],
            },
        ];
        doc
    }

    #[test]
    fn roadmap_merge_by_category_name_keeps_unlisted_and_updates_matched() {
        let existing = sample_roadmap_two_cats();
        let incoming = RoadmapDoc {
            id: "other-road".into(),
            title: "导入路线图标题".into(),
            categories: vec![
                RoadCategory {
                    id: "new-cat-uuid".into(),
                    name: "课程建设".into(),
                    tasks: vec![RoadTask {
                        id: "new-task-uuid".into(),
                        code: "1".into(),
                        subcategory: "课程开发".into(),
                        name: "建设跨学科课程群".into(),
                        nodes: vec![
                            RoadNode {
                                id: "new-node-uuid".into(),
                                name: "完成调研".into(),
                                due_date: "2026-06-20".into(),
                                deliverable: "调研报告（修订版）".into(),
                                ..RoadNode::default()
                            },
                            RoadNode {
                                id: "brand-new-node".into(),
                                name: "新增试点".into(),
                                due_date: "2026-10-01".into(),
                                status: NodeStatus::Doing,
                                ..RoadNode::default()
                            },
                        ],
                    }],
                },
                RoadCategory {
                    id: "cat-c-new".into(),
                    name: "数字校园".into(),
                    tasks: vec![],
                },
            ],
            ..RoadmapDoc::default()
        };

        let (merged, summary) = merge_roadmap_incoming(&existing, &incoming);
        assert_eq!(merged.id, "road-id");
        assert_eq!(merged.manuscript_id, 55);
        assert_eq!(merged.title, "原路线图", "Merge 不覆盖原目标标题");
        assert_eq!(
            merged.categories.len(),
            3,
            "课程建设按名合并不重复，数字校园新增"
        );
        assert_eq!(merged.categories[0].id, "cat-a");
        assert_eq!(
            merged.categories[0].tasks.len(),
            2,
            "未列出的重点任务 2 保留"
        );
        assert_eq!(merged.categories[0].tasks[0].id, "task-a1");
        assert_eq!(merged.categories[0].tasks[0].name, "建设跨学科课程群");
        assert_eq!(merged.categories[0].tasks[0].nodes.len(), 3);

        let n1 = &merged.categories[0].tasks[0].nodes[0];
        assert_eq!(n1.id, "node-a1-1", "匹配节点保留原 UUID");
        assert_eq!(n1.due_date, "2026-06-20");
        assert_eq!(n1.deliverable, "调研报告（修订版）");

        let n2 = &merged.categories[0].tasks[0].nodes[1];
        assert_eq!(n2.id, "node-a1-2");
        assert_eq!(n2.due_date, "2026-09-30", "未列出节点内容不动");

        let new_node = merged.categories[0].tasks[0]
            .nodes
            .iter()
            .find(|n| n.name == "新增试点")
            .unwrap();
        assert_eq!(
            new_node.status,
            NodeStatus::Doing,
            "0 条目节点保留导入的人工状态"
        );

        assert_eq!(merged.categories[1].name, "队伍发展");
        assert_eq!(merged.categories[1].tasks[0].nodes[0].id, "node-b1-1");
        assert_eq!(summary.removed_count, 0);
        assert!(
            summary
                .lines
                .iter()
                .any(|l| l.contains("未删除任何原有类别、任务或节点"))
        );

        let existing_pd = PlanDoc::Roadmap(existing.clone());
        let incoming_id = ImportedDoc::Roadmap(Box::new(incoming));
        let ra =
            preview_import_diff(&existing_pd, &incoming_id, ImportWriteMode::ReplaceAll).unwrap();
        assert_eq!(ra.removed_count, 3);
        assert!(ra.is_destructive());
        assert_eq!(ra.updated_count, 1);
        assert_eq!(ra.kept_count, 0);
        assert_eq!(ra.added_count, 1);
        let text = ra.lines.join("\n");
        assert!(
            text.contains("整表替换将移除未列出的 1 个类别、2 项重点任务、3 个节点"),
            "{text}"
        );
    }
}
