//! 词条永久身份、唯一解析、消歧与稿件快照。名称无法唯一确定时不猜配。
use super::UnitDisplay;
use super::index::VocabularyIndex;
use crate::models::{TemplateProfile, VocabularyCategory as Category, VocabularyEntry as Entry};
use std::collections::{HashMap, HashSet};

mod document_fields;
pub(crate) use document_fields::active_keys;

pub(crate) fn assign(entries: &mut [Entry]) -> bool {
    let mut changed = false;
    for entry in entries {
        if let Ok(id) = uuid::Uuid::parse_str(&entry.identity) {
            let normalized = id.to_string();
            if entry.identity != normalized {
                entry.identity = normalized;
                changed = true;
            }
        }
        if let Ok(id) = uuid::Uuid::parse_str(&entry.owner_identity) {
            let normalized = id.to_string();
            if entry.owner_identity != normalized {
                entry.owner_identity = normalized;
                changed = true;
            }
        }
        if entry.identity.is_empty() {
            entry.identity = uuid::Uuid::new_v4().to_string();
            changed = true;
        }
    }
    changed
}

pub(crate) fn is_ref(key: &str) -> bool {
    key.starts_with("@unit:") || key.starts_with("@person:") || key.starts_with("@unresolved:")
}

/// 旧字符串只能在所有可能解释指向唯一条目时解析，不能“先编码、后首个同名”。
pub(crate) fn resolve<'a>(
    entries: &'a [Entry],
    category: Category,
    key: &str,
) -> Option<&'a Entry> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let reference = if is_ref(key) {
        let prefix = if category == Category::Unit {
            "@unit:"
        } else {
            "@person:"
        };
        Some(
            uuid::Uuid::parse_str(key.strip_prefix(prefix)?)
                .ok()?
                .to_string(),
        )
    } else {
        None
    };
    let mut matches = entries.iter().filter(|entry| {
        entry.category == category
            && if let Some(identity) = &reference {
                identity_matches(&entry.identity, identity)
            } else {
                entry.canonical.trim() == key
                    || (category == Category::Unit && !entry.code.is_empty() && entry.code == key)
            }
    });
    let entry = matches.next()?;
    matches.next().is_none().then_some(entry)
}

/// 与 `uuid::Uuid::parse_str(entry.identity) == canonical` 等价，但常规规范写法
/// 只比较忽略横线与大小写的字符，不再为每个候选做一次 UUID 解析。
fn identity_matches(candidate: &str, canonical: &str) -> bool {
    if candidate == canonical {
        return true;
    }
    let mut left = candidate
        .bytes()
        .filter(|byte| *byte != b'-')
        .map(|byte| byte.to_ascii_lowercase());
    let mut right = canonical.bytes().filter(|byte| *byte != b'-');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a == b => {}
            (Some(_), Some(_)) | (None, Some(_)) | (Some(_), None) => {
                if candidate.bytes().any(|byte| byte == b'{' || byte == b':') {
                    return uuid::Uuid::parse_str(candidate)
                        .is_ok_and(|id| id.to_string() == canonical);
                }
                return false;
            }
        }
    }
}

/// 优先永久父身份，其次明确的业务编码；真正旧格式仅兼容唯一的完整名称。
pub(crate) fn parent<'a>(entries: &'a [Entry], entry: &Entry) -> Option<&'a Entry> {
    if !entry.owner_identity.is_empty() {
        let mut found = entries
            .iter()
            .filter(|e| e.category == Category::Unit && e.identity == entry.owner_identity);
        let first = found.next()?;
        return found.next().is_none().then_some(first);
    }
    let code = if entry.category == Category::Unit {
        &entry.parent
    } else {
        &entry.unit
    };
    if code.is_empty() {
        return None;
    }
    let mut found = entries
        .iter()
        .filter(|e| e.category == Category::Unit && e.code == *code);
    let first = found.next();
    if found.next().is_some() {
        return None;
    }
    if first.is_some() {
        return first;
    }
    // 真正旧格式曾把名称写进 parent/unit：只有完全相等且唯一时兼容，不能取首个同名。
    let mut legacy = entries
        .iter()
        .filter(|e| e.category == Category::Unit && e.canonical.trim() == code.trim());
    let first = legacy.next()?;
    legacy.next().is_none().then_some(first)
}

pub(crate) fn validate(entries: &[Entry]) -> Result<(), String> {
    let mut identities = HashSet::new();
    let mut codes = HashSet::new();
    let mut names = HashSet::new();
    let mut people = HashSet::new();
    let mut unit_by_identity: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut unit_by_code: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut unit_by_canonical: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        if entry.category == Category::Unit {
            if !entry.identity.is_empty() {
                unit_by_identity
                    .entry(entry.identity.as_str())
                    .or_default()
                    .push(index);
            }
            if !entry.code.is_empty() {
                unit_by_code
                    .entry(entry.code.as_str())
                    .or_default()
                    .push(index);
            }
            unit_by_canonical
                .entry(entry.canonical.trim())
                .or_default()
                .push(index);
        }
    }
    let resolve_parent = |entry: &Entry| -> Option<usize> {
        if !entry.owner_identity.is_empty() {
            return unit_by_identity
                .get(entry.owner_identity.as_str())
                .filter(|list| list.len() == 1)
                .map(|list| list[0]);
        }
        let code = if entry.category == Category::Unit {
            entry.parent.as_str()
        } else {
            entry.unit.as_str()
        };
        if code.is_empty() {
            return None;
        }
        match unit_by_code.get(code) {
            Some(list) if list.len() == 1 => Some(list[0]),
            Some(_) => None,
            None => unit_by_canonical
                .get(code.trim())
                .filter(|list| list.len() == 1)
                .map(|list| list[0]),
        }
    };
    for (index, e) in entries.iter().enumerate() {
        if e.canonical.trim().is_empty() {
            return Err("词条名称不能为空，请补齐或删除空词条".into());
        }
        if !e.identity.is_empty() {
            let Ok(identity) = uuid::Uuid::parse_str(&e.identity) else {
                return Err(format!("身份编码无效或重复：{}", e.canonical));
            };
            if !identities.insert(identity) {
                return Err(format!("身份编码无效或重复：{}", e.canonical));
            }
        }
        if e.category == Category::Unit {
            if !e.code.is_empty() && !codes.insert(&e.code) {
                return Err(format!("单位编码重复：{}", e.code));
            }
            if !e.canonical.trim().is_empty()
                && !names.insert((e.parent.trim(), e.canonical.trim()))
            {
                return Err(format!(
                    "同一父节点下单位名称重复：{}（上级编码：{}）",
                    e.canonical, e.parent
                ));
            }
        } else if !e.code.is_empty() && !people.insert((e.unit.trim(), e.code.trim())) {
            return Err(format!("同一单位下人员编码重复：{} / {}", e.unit, e.code));
        }
        let mut visited = HashSet::new();
        let mut current = index;
        for _ in 0..=super::MAX_DEPTH {
            let entry = &entries[current];
            if !visited.insert(entry.key()) {
                return Err(format!("单位关系成环：{}", e.canonical));
            }
            let owner = if entry.category == Category::Unit {
                &entry.parent
            } else {
                &entry.unit
            };
            if owner.is_empty() {
                break;
            }
            current = resolve_parent(entry).ok_or_else(|| {
                format!(
                    "{}的所属／上级单位不存在或编码重复：{owner}",
                    entry.canonical
                )
            })?;
            if visited.len() > super::MAX_DEPTH {
                return Err("单位层级超过安全上限".into());
            }
        }
    }
    Ok(())
}

fn base(e: &Entry, external: bool) -> String {
    if external && !e.external_name.trim().is_empty() {
        e.external_name.trim().into()
    } else {
        e.canonical.trim().into()
    }
}

/// 同时扩展全部冲突项，重新检查与未冲突名称的碰撞，绝不依赖候选顺序。
pub(crate) fn labels(
    entries: &[Entry],
    selected: &[&Entry],
    external: bool,
) -> HashMap<String, String> {
    qualified_labels(entries, selected, external).0
}

/// 整份词库全部单位的消歧显示名，供预计算索引使用。
pub(crate) fn all_unit_labels(entries: &[Entry], external: bool) -> HashMap<String, String> {
    let units: Vec<_> = entries
        .iter()
        .filter(|e| e.category == Category::Unit)
        .collect();
    qualified_labels(entries, &units, external).0
}

fn qualified_labels(
    entries: &[Entry],
    selected: &[&Entry],
    external: bool,
) -> (HashMap<String, String>, HashSet<String>) {
    let mut ambiguous = HashSet::new();
    let mut names: HashMap<String, String> = selected
        .iter()
        .map(|e| (e.key(), base(e, external)))
        .collect();
    let mut cursors: HashMap<String, &Entry> = selected.iter().map(|e| (e.key(), *e)).collect();
    for _ in 0..super::MAX_DEPTH {
        let mut counts = HashMap::new();
        for name in names.values() {
            *counts.entry(name.clone()).or_insert(0usize) += 1;
        }
        let conflicts: Vec<_> = names
            .iter()
            .filter(|(_, name)| counts[*name] > 1)
            .map(|(key, _)| key.clone())
            .collect();
        if conflicts.is_empty() {
            break;
        }
        let mut progressed = false;
        for key in conflicts {
            if let Some(p) = cursors.get(&key).and_then(|e| parent(entries, e)) {
                let prefix = base(p, external);
                let name = &names[&key];
                let next = if name.starts_with(&prefix) {
                    format!("{prefix} › {name}")
                } else {
                    format!("{prefix}{name}")
                };
                names.insert(key.clone(), next);
                cursors.insert(key, p);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    let mut counts = HashMap::new();
    for name in names.values() {
        *counts.entry(name.clone()).or_insert(0usize) += 1;
    }
    for e in selected {
        if counts[&names[&e.key()]] > 1 {
            ambiguous.insert(e.key());
            let name = names[&e.key()].clone();
            names.insert(
                e.key(),
                format!(
                    "{name}〔{}〕",
                    if e.code.is_empty() {
                        &e.identity
                    } else {
                        &e.code
                    }
                ),
            );
        }
    }
    (names, ambiguous)
}

pub(crate) fn unit_label(entries: &[Entry], entry: &Entry, external: bool) -> String {
    labels(
        entries,
        &entries
            .iter()
            .filter(|e| e.category == Category::Unit)
            .collect::<Vec<_>>(),
        external,
    )
    .remove(&entry.key())
    .unwrap_or_else(|| base(entry, external))
}

pub(crate) fn person_label(entries: &[Entry], entry: &Entry) -> String {
    let name = entry.canonical.trim();
    if entries
        .iter()
        .filter(|e| e.category == Category::Person && e.canonical.trim() == name)
        .count()
        < 2
    {
        return name.into();
    }
    let unit = parent(entries, entry)
        .map(|u| unit_label(entries, u, false))
        .unwrap_or_else(|| "未挂靠单位".into());
    let role = if entry.position.is_empty() {
        String::new()
    } else {
        format!(" · {}", entry.position)
    };
    // 同单位同名也要能区分，候选显示人员编号与永久身份。
    format!(
        "{name}（{unit}{role} · {}）",
        if entry.code.is_empty() {
            &entry.identity
        } else {
            &entry.code
        }
    )
}

pub(crate) fn label(entries: &[Entry], key: &str) -> String {
    for category in [Category::Unit, Category::Person] {
        if let Some(e) = resolve(entries, category, key) {
            return if category == Category::Unit {
                unit_label(entries, e, false)
            } else {
                person_label(entries, e)
            };
        }
    }
    if let Some(text) = key.strip_prefix("@unresolved:") {
        format!("{text}（同名待核对）")
    } else if is_ref(key) {
        "〔词条失效，请重新选择〕".into()
    } else {
        key.to_owned()
    }
}

fn fields(profile: &mut TemplateProfile, mut visit: impl FnMut(&mut String, Category)) {
    for value in [
        &mut profile.issuing_unit,
        &mut profile.joint_issuing_units,
        &mut profile.main_issuing_unit,
        &mut profile.recipient,
        &mut profile.copies_to,
        &mut profile.responsible_unit,
        &mut profile.joint_responsible_units,
        &mut profile.signing_unit,
    ] {
        visit(value, Category::Unit);
    }
    for value in [&mut profile.contact_person, &mut profile.reporting_leaders] {
        visit(value, Category::Person);
    }
    for contact in profile
        .joint_contacts
        .iter_mut()
        .chain(&mut profile.additional_responsible_contacts)
    {
        visit(&mut contact.unit, Category::Unit);
        visit(&mut contact.name, Category::Person);
    }
    // 公函《传发任务单》的收件人也存人员身份；必须纳入同一份快照，
    // 否则导出时 for_input 只带表单其他字段的快照，会把刚选的人判成失效。
    for contact in &mut profile.receiving_contacts {
        visit(&mut contact.name, Category::Person);
    }
}

pub(crate) fn selected(profile: &TemplateProfile) -> Vec<String> {
    let mut keys = Vec::new();
    let mut push = |value: &str| keys.extend(crate::models::split_units(value));
    for value in [
        &profile.issuing_unit,
        &profile.joint_issuing_units,
        &profile.main_issuing_unit,
        &profile.recipient,
        &profile.copies_to,
        &profile.responsible_unit,
        &profile.joint_responsible_units,
        &profile.signing_unit,
        &profile.contact_person,
        &profile.reporting_leaders,
    ] {
        push(value);
    }
    for contact in profile
        .joint_contacts
        .iter()
        .chain(&profile.additional_responsible_contacts)
    {
        push(&contact.unit);
        push(&contact.name);
    }
    for contact in &profile.receiving_contacts {
        push(&contact.name);
    }
    keys
}

/// 只在编辑活稿时调用；历史快照绝不原地迁移。只升级唯一且无歧义的旧值。
/// 已绑定词条保留原快照，词库改名／调动／删除不会重写既有稿件。
pub(crate) fn capture(profile: &mut TemplateProfile, vocabulary: &[Entry]) {
    let keep: Vec<_> = profile
        .vocabulary_snapshot
        .iter()
        .map(|e| e.key())
        .collect();
    let index = VocabularyIndex::build(vocabulary);
    capture_with_keys_indexed(profile, vocabulary, &index, keep);
}

enum SnapshotPick {
    Old(usize),
    Vocab(usize),
}

fn capture_with_keys_indexed(
    profile: &mut TemplateProfile,
    vocabulary: &[Entry],
    index: &VocabularyIndex,
    extra: Vec<String>,
) {
    let old = std::mem::take(&mut profile.vocabulary_snapshot);
    let contact_name = profile.contact_person.clone();
    let contact_phone = profile.contact_phone.clone();
    fields(profile, |value, category| {
        let keys: Vec<_> = crate::models::split_units(value)
            .into_iter()
            .map(|key| {
                if !is_ref(&key) && index.plain_match_count(category, &key) > 1 {
                    return format!("@unresolved:{key}");
                }
                let matched = index.resolve_index(category, &key).filter(|&position| {
                    let entry = &vocabulary[position];
                    category != Category::Person
                        || key != contact_name
                        || is_ref(&key)
                        || contact_phone.is_empty()
                        || contact_phone == entry.phone
                        || contact_phone == entry.office_phone
                });
                match matched {
                    Some(position) => {
                        let entry = &vocabulary[position];
                        if index.available(position) {
                            entry.key()
                        } else {
                            format!("@unresolved:{}", entry.canonical)
                        }
                    }
                    None => key,
                }
            })
            .collect();
        let next = crate::models::join_units(&keys);
        if *value != next {
            *value = next;
        }
    });

    // 快照沿用原有“先旧快照、再当前词库”的解析顺序；键序列没变时直接放回旧快照，
    // 不再每帧克隆全部快照条目。
    let old_keys: Vec<String> = old.iter().map(Entry::key).collect();
    let mut old_lookup: HashMap<&str, usize> = HashMap::with_capacity(old_keys.len());
    for (position, key) in old_keys.iter().enumerate() {
        old_lookup.entry(key.as_str()).or_insert(position);
    }
    let mut picks = Vec::new();
    let mut seen = HashSet::new();
    for key in selected(profile)
        .into_iter()
        .chain(extra)
        .filter(|k| is_ref(k))
    {
        let Some(mut current) = old_lookup
            .get(key.as_str())
            .map(|&position| SnapshotPick::Old(position))
            .or_else(|| index.index_of_key(&key).map(SnapshotPick::Vocab))
        else {
            continue;
        };
        for _ in 0..=super::MAX_DEPTH {
            let entry_key = match current {
                SnapshotPick::Old(position) => old_keys[position].clone(),
                SnapshotPick::Vocab(position) => vocabulary[position].key(),
            };
            if !seen.insert(entry_key.clone()) {
                break;
            }
            let next = match current {
                SnapshotPick::Old(position) => {
                    picks.push(SnapshotPick::Old(position));
                    parent(&old, &old[position])
                        .and_then(|p| old.iter().position(|e| std::ptr::eq(e, p)))
                        .map(SnapshotPick::Old)
                }
                SnapshotPick::Vocab(position) => {
                    picks.push(SnapshotPick::Vocab(position));
                    if old_lookup.contains_key(entry_key.as_str()) {
                        parent(&old, &vocabulary[position])
                            .and_then(|p| old.iter().position(|e| std::ptr::eq(e, p)))
                            .map(SnapshotPick::Old)
                    } else {
                        index.parent_index(position).map(SnapshotPick::Vocab)
                    }
                }
            };
            let Some(next) = next else { break };
            current = next;
        }
    }
    let same = picks.len() == old_keys.len()
        && picks.iter().enumerate().all(|(position, pick)| match pick {
            SnapshotPick::Old(index) => old_keys[position] == old_keys[*index],
            SnapshotPick::Vocab(index) => old_keys[position] == vocabulary[*index].key(),
        });
    if same {
        profile.vocabulary_snapshot = old;
    } else {
        profile.vocabulary_snapshot = picks
            .into_iter()
            .map(|pick| match pick {
                SnapshotPick::Old(position) => old[position].clone(),
                SnapshotPick::Vocab(position) => vocabulary[position].clone(),
            })
            .collect();
    }
}

/// 补齐活稿排版副本内缺少的永久引用，优先保留随稿快照的值和归属。
pub(crate) fn complete_live_export(input: &mut crate::models::DraftInput, vocabulary: &[Entry]) {
    let keys = active_keys(input, true).into_iter().map(|(key, _, _)| key);
    let saved = &mut input.profile.vocabulary_snapshot;
    // 无快照的旧稿仍由显示层按词库解析旧文本。有快照后只按永久身份补缺。
    if saved.is_empty() {
        return;
    }
    let mut entries = std::mem::take(saved);
    let mut known: HashSet<_> = entries.iter().map(Entry::key).collect();
    let mut owners = entries
        .iter()
        .filter(|entry| !entry.owner_identity.is_empty())
        .map(|entry| format!("@unit:{}", entry.owner_identity))
        .collect::<Vec<_>>();
    owners.extend(keys);
    while let Some(key) = owners.pop() {
        let category = if key.starts_with("@unit:") {
            Category::Unit
        } else if key.starts_with("@person:") {
            Category::Person
        } else {
            continue;
        };
        if known.contains(&key) {
            continue;
        }
        let Some(entry) = resolve(vocabulary, category, &key) else {
            continue;
        };
        if !known.insert(entry.key()) {
            continue;
        }
        if let Some(owner) = parent(vocabulary, entry) {
            owners.push(owner.key());
        }
        entries.push(entry.clone());
    }
    *saved = entries;
}

/// 带永久引用的历史件必须携带这些引用的快照。无引用的旧版保留原有文字回显。
pub(crate) fn ensure_historical_references(
    input: &crate::models::DraftInput,
) -> anyhow::Result<()> {
    UnitDisplay::new(&[])
        .for_input(input)
        .ensure_resolved(input)
        .map_err(|error| anyhow::anyhow!("提交版本的词库引用需要核对：{error}"))
}

impl<'a> UnitDisplay<'a> {
    /// 当前稿没有词库快照时，沿用 `self` 的词库和预计算索引，只重建本稿实际引用
    /// 单位的显示名。返回值借用 `self`，省掉 `for_input` 每帧深拷贝整份词库并丢掉
    /// 索引的成本；有历史快照的稿件仍走 `for_input` 的 owned 路径。
    pub(crate) fn for_input_borrowed<'b>(
        &'b self,
        input: &crate::models::DraftInput,
    ) -> Option<UnitDisplay<'b>>
    where
        'a: 'b,
    {
        if !input.profile.vocabulary_snapshot.is_empty() {
            return None;
        }
        let entries: &'b [Entry] = self.vocab.as_ref();
        let keys = active_keys(input, true);
        let mut seen = HashSet::new();
        let chosen: Vec<_> = keys
            .iter()
            .filter(|(_, category, _)| *category == Category::Unit)
            .filter_map(|(key, category, _)| self.resolve_category(*category, key))
            .filter(|entry| seen.insert(entry.key()))
            .collect();
        let (labels, ambiguous) =
            qualified_labels(entries, &chosen, input.uses_external_unit_names());
        Some(UnitDisplay {
            vocab: std::borrow::Cow::Borrowed(entries),
            labels,
            ambiguous,
            internal_labels: std::sync::OnceLock::new(),
            external_labels: std::sync::OnceLock::new(),
            index: self.index,
        })
    }

    /// 历史与当前稿均优先用稿件快照，整稿同名项使用一份显示计划。
    pub(crate) fn for_input(&self, input: &crate::models::DraftInput) -> UnitDisplay<'static> {
        let entries = if input.profile.vocabulary_snapshot.is_empty() {
            self.vocab.to_vec()
        } else {
            input.profile.vocabulary_snapshot.clone()
        };
        let keys = active_keys(input, true);
        let mut seen = HashSet::new();
        let chosen: Vec<_> = keys
            .iter()
            .filter(|(_, category, _)| *category == Category::Unit)
            .filter_map(|(key, category, _)| resolve(&entries, *category, key))
            .filter(|entry| seen.insert(entry.key()))
            .collect();
        let (labels, ambiguous) =
            qualified_labels(&entries, &chosen, input.uses_external_unit_names());
        UnitDisplay {
            vocab: std::borrow::Cow::Owned(entries),
            labels,
            ambiguous,
            internal_labels: std::sync::OnceLock::new(),
            external_labels: std::sync::OnceLock::new(),
            index: None,
        }
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.vocab
    }

    pub(crate) fn person_name(&self, key: &str) -> String {
        self.resolve_category(Category::Person, key)
            .map(|e| {
                if self
                    .vocab
                    .iter()
                    .filter(|p| p.category == Category::Person && p.canonical == e.canonical)
                    .count()
                    > 1
                {
                    let unit = parent(&self.vocab, e)
                        .map(|u| self.full_name(&u.key()))
                        .unwrap_or_default();
                    format!(
                        "{unit}{}{}",
                        e.canonical,
                        if e.position.is_empty() {
                            String::new()
                        } else {
                            format!("（{}）", e.position)
                        }
                    )
                } else {
                    e.canonical.clone()
                }
            })
            .unwrap_or_else(|| {
                if is_ref(key) {
                    "〔人员失效，请重新选择〕".into()
                } else {
                    key.to_owned()
                }
            })
    }
}

/// 业务编码修改后按永久父身份恢复关联。无身份的旧关系留给旧格式迁移。
pub(crate) fn restore_owners(entries: &mut [Entry]) {
    let codes: HashMap<_, _> = entries
        .iter()
        .filter(|e| e.category == Category::Unit && !e.identity.is_empty())
        .map(|e| (e.identity.clone(), e.code.clone()))
        .collect();
    for entry in entries {
        if let Some(code) = codes.get(&entry.owner_identity) {
            if entry.category == Category::Unit {
                entry.parent = code.clone();
            } else {
                entry.unit = code.clone();
            }
        }
    }
}

pub(crate) fn update_owners(entries: &mut [Entry]) {
    let owners: Vec<_> = entries
        .iter()
        .map(|e| {
            let code = if e.category == Category::Unit {
                &e.parent
            } else {
                &e.unit
            };
            let mut found = entries
                .iter()
                .filter(|p| p.category == Category::Unit && !code.is_empty() && p.code == *code);
            let first = found.next();
            if found.next().is_none() {
                first.map(|p| p.identity.clone())
            } else {
                None
            }
        })
        .collect();
    for (entry, owner) in entries.iter_mut().zip(owners) {
        if let Some(owner) = owner {
            entry.owner_identity = owner;
        } else if entry.parent.is_empty() && entry.unit.is_empty() {
            entry.owner_identity.clear();
        }
    }
}

#[cfg(any(test, feature = "ai-workbench"))]
pub(crate) fn display_values(entries: &[Entry], value: &str) -> String {
    crate::models::split_units(value)
        .iter()
        .map(|key| label(entries, key))
        .collect::<Vec<_>>()
        .join("、")
}

impl UnitDisplay<'_> {
    pub(crate) fn ensure_resolved(&self, input: &crate::models::DraftInput) -> Result<(), String> {
        let mut errors = Vec::new();
        let keys = active_keys(input, true);
        for (key, category, field) in &keys {
            let matches = self
                .vocab
                .iter()
                .filter(|entry| {
                    entry.category == *category
                        && (entry.key() == *key
                            || entry.canonical.trim() == key
                            || (*category == Category::Unit && entry.code == *key))
                })
                .count();
            if (is_ref(key) && resolve(&self.vocab, *category, key).is_none()) || matches > 1 {
                errors.push(format!(
                    "“{field}”存在同名歧义或失效引用，请核对：{}",
                    label(&self.vocab, key)
                ));
            }
        }
        let mut seen = HashSet::new();
        let people: Vec<_> = keys
            .iter()
            .filter(|(_, category, _)| *category == Category::Person)
            .filter_map(|(key, category, _)| resolve(&self.vocab, *category, key))
            .filter(|person| seen.insert(person.key()))
            .collect();
        for person in &people {
            if people.iter().any(|other| {
                other.key() != person.key()
                    && self.person_name(&other.key()) == self.person_name(&person.key())
            }) {
                errors.push(format!(
                    "同名人员的单位和职务仍无法区分，请核对称谓：{}",
                    person.canonical
                ));
            }
        }
        use crate::models::TemplateKind;
        let pairs = match input.kind {
            TemplateKind::OfficialLetter => input.profile.letter_responsible_entries(),
            TemplateKind::RedHeadApproval => {
                crate::models::joint_responsible_entries(&input.profile)
            }
            TemplateKind::PhoneRecord => input
                .profile
                .single_responsible_rows()
                .into_iter()
                .take(1)
                .collect(),
            _ => Vec::new(),
        };
        for row in pairs {
            let (unit, person) = (row.unit, row.name);
            if !unit.is_empty()
                && person.starts_with("@person:")
                && !self
                    .responsible_people_of(&unit)
                    .iter()
                    .any(|(key, _)| key == &person)
            {
                errors.push("联系人不属于所选承办单位或没有承办上级单位权限，请重新选择".into());
            }
        }
        for key in &self.ambiguous {
            if let Some(text) = self.labels.get(key) {
                errors.push(format!(
                    "单位名称补齐全部上级后仍重名，请维护可区分的公文用名：{text}"
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }
}

fn extra_keys(input: &crate::models::DraftInput) -> Vec<String> {
    [
        &input.phone_record.institution,
        &input.phone_record.caller_unit,
        &input.phone_record.caller_person,
        &input.minutes.printing_unit,
    ]
    .into_iter()
    .flat_map(|v| crate::models::split_units(v))
    .collect()
}

pub(crate) fn capture_input(input: &mut crate::models::DraftInput, vocabulary: &[Entry]) {
    let index = VocabularyIndex::build(vocabulary);
    capture_input_with_index(input, vocabulary, &index);
}

pub(crate) fn capture_input_with_index(
    input: &mut crate::models::DraftInput,
    vocabulary: &[Entry],
    index: &VocabularyIndex,
) {
    for value in [
        &mut input.phone_record.institution,
        &mut input.phone_record.caller_unit,
        &mut input.minutes.printing_unit,
    ] {
        if let Some(position) = index.resolve_index(Category::Unit, value) {
            let unit = &vocabulary[position];
            *value = if index.available(position) {
                unit.key()
            } else {
                format!("@unresolved:{}", unit.canonical)
            };
        } else if !is_ref(value)
            && vocabulary
                .iter()
                .filter(|e| {
                    e.category == Category::Unit
                        && (e.canonical == *value || (!value.is_empty() && e.code == *value))
                })
                .count()
                > 1
        {
            *value = format!("@unresolved:{value}");
        }
    }
    let extra = extra_keys(input);
    capture_with_keys_indexed(&mut input.profile, vocabulary, index, extra);
}

pub(crate) fn readable_phone_record(
    input: &crate::models::DraftInput,
    display: &UnitDisplay<'_>,
) -> crate::models::DraftInput {
    let mut result = input.clone();
    result.phone_record.institution = display.full_name(&input.phone_record.institution);
    result.phone_record.caller_unit = display.full_name(&input.phone_record.caller_unit);
    result.phone_record.caller_person = display.person_name(&input.phone_record.caller_person);
    result.profile.responsible_unit = display.abbr(&input.profile.responsible_unit);
    result.profile.contact_person = display.person_name(&input.profile.contact_person);
    result
}

/// 只有用户明确重新选择时刷新该词条与祖先；其余已绑定快照保留。
pub(crate) fn refresh_snapshot(profile: &mut TemplateProfile, vocabulary: &[Entry], values: &str) {
    let mut refresh = HashSet::new();
    for key in crate::models::split_units(values) {
        let category = if key.starts_with("@unit:") {
            Category::Unit
        } else if key.starts_with("@person:") {
            Category::Person
        } else {
            continue;
        };
        let mut entry = resolve(vocabulary, category, &key);
        for _ in 0..=super::MAX_DEPTH {
            let Some(current) = entry else {
                break;
            };
            if !refresh.insert(current.key()) {
                break;
            }
            entry = parent(vocabulary, current);
        }
    }
    profile
        .vocabulary_snapshot
        .retain(|e| !refresh.contains(&e.key()));
}

pub(crate) fn snapshot_notice(
    input: &crate::models::DraftInput,
    vocabulary: &[Entry],
) -> Option<String> {
    let mut first: HashMap<&str, &Entry> = HashMap::with_capacity(vocabulary.len());
    for entry in vocabulary {
        first.entry(entry.identity.as_str()).or_insert(entry);
    }
    let changed = input.profile.vocabulary_snapshot.iter().any(|old| {
        first
            .get(old.identity.as_str())
            .is_none_or(|e| snapshot_entry_changed(e, old))
    });
    changed.then(|| {
        "词库资料与稿件快照不一致：当前稿仍按原快照显示；如需更新，请重新选择对应单位或人员。"
            .into()
    })
}

fn snapshot_entry_changed(entry: &Entry, old: &Entry) -> bool {
    entry.canonical != old.canonical
        || entry.external_name != old.external_name
        || entry.abbr != old.abbr
        || entry.phone != old.phone
        || entry.office_phone != old.office_phone
        || entry.position != old.position
        || entry.owner_identity != old.owner_identity
        || entry.can_handle_parent_unit != old.can_handle_parent_unit
        || entry.seal_on_behalf != old.seal_on_behalf
        || entry.department_code != old.department_code
        || entry.approval_department_code != old.approval_department_code
}

/// 词条写进正文的纯文字：单位、人员都取规范名称，不带消歧前缀与编号。
/// 正文是自由文字，纸面消歧只作用于主送、抄送、落款这些要素位。
pub(crate) fn insert_text(vocabulary: &[Entry], key: &str) -> String {
    for category in [Category::Unit, Category::Person] {
        if let Some(entry) = resolve(vocabulary, category, key) {
            return entry.canonical.trim().to_string();
        }
    }
    if is_ref(key) {
        String::new()
    } else {
        key.trim().to_string()
    }
}

/// 只读展示用的一条取值：已绑定词条转成纸面名称，`@unresolved:` 保留原文并
/// 标出待核对，失效引用给出重选提示，词库外的旧文字原样显示。
///
/// 先查稿件快照（历史稿按当时名称显示），快照里没有这条才用当前词库兜底——
/// 老稿件可能存了引用却没带上完整的快照，详情页不该因此摆出「词条失效」。
fn text_of(
    display: &UnitDisplay<'_>,
    fallback: &UnitDisplay<'_>,
    category: Category,
    key: &str,
) -> String {
    for candidate in [display, fallback] {
        if let Some(entry) = resolve(&candidate.vocab, category, key) {
            return match category {
                Category::Unit => candidate.full_name(&entry.key()),
                Category::Person => candidate.person_name(key),
            };
        }
    }
    label(&display.vocab, key)
}

fn text_list(
    display: &UnitDisplay<'_>,
    fallback: &UnitDisplay<'_>,
    category: Category,
    value: &str,
) -> String {
    crate::models::split_units(value)
        .iter()
        .map(|key| text_of(display, fallback, category, key))
        .collect::<Vec<_>>()
        .join("、")
}

/// 一份只读展示用的稿件副本：把要素里的永久身份引用换成纸面文字。
///
/// 只给界面展示（稿件详情、版本对照、校验提示、插入菜单）用，**不得写回表单**，
/// 也不得拿它的结果做身份判断。有稿件快照时按快照显示，词库改名、调动后历史稿
/// 的显示不变；`vocabulary` 只在稿件没有快照时兜底。
pub(crate) fn readable(
    input: &crate::models::DraftInput,
    vocabulary: &[Entry],
) -> crate::models::DraftInput {
    let display = UnitDisplay::new(vocabulary).for_input(input);
    let fallback = UnitDisplay::new(vocabulary);
    let mut out = input.clone();
    out.profile = readable_profile_with(&display, &fallback, &input.profile);
    let record = &mut out.phone_record;
    record.institution = text_of(
        &display,
        &fallback,
        Category::Unit,
        &input.phone_record.institution,
    );
    record.caller_unit = text_of(
        &display,
        &fallback,
        Category::Unit,
        &input.phone_record.caller_unit,
    );
    record.caller_person = text_of(
        &display,
        &fallback,
        Category::Person,
        &input.phone_record.caller_person,
    );
    out.minutes.printing_unit = text_of(
        &display,
        &fallback,
        Category::Unit,
        &input.minutes.printing_unit,
    );
    out
}

/// 只要版式要素的只读副本：配置版本对照、设置页这类没有整篇稿件的地方用。
/// 与 `readable` 同一套显示规则，`vocabulary` 应是两份版本快照的并集。
pub(crate) fn readable_profile(profile: &TemplateProfile, vocabulary: &[Entry]) -> TemplateProfile {
    let display = UnitDisplay::new(vocabulary);
    readable_profile_with(&display, &display, profile)
}

fn readable_profile_with(
    display: &UnitDisplay<'_>,
    fallback: &UnitDisplay<'_>,
    profile: &TemplateProfile,
) -> TemplateProfile {
    let mut out = profile.clone();
    for value in [
        &mut out.issuing_unit,
        &mut out.joint_issuing_units,
        &mut out.main_issuing_unit,
        &mut out.recipient,
        &mut out.copies_to,
        &mut out.responsible_unit,
        &mut out.joint_responsible_units,
        &mut out.signing_unit,
    ] {
        *value = text_list(display, fallback, Category::Unit, value.as_str());
    }
    for value in [&mut out.contact_person, &mut out.reporting_leaders] {
        *value = text_list(display, fallback, Category::Person, value.as_str());
    }
    for contact in out
        .joint_contacts
        .iter_mut()
        .chain(&mut out.additional_responsible_contacts)
    {
        contact.unit = text_list(display, fallback, Category::Unit, &contact.unit);
        contact.name = text_list(display, fallback, Category::Person, &contact.name);
    }
    out
}
