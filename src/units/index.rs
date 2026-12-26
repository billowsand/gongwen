//! 词库派生索引：把表单与预览每帧反复要做的身份解析、上级链、可用性、
//! 消歧显示名与候选项预先算好；词库内容变化时重建一次。
//!
//! 不持有词条副本：所有方法都接收同一份 `&[VocabularyEntry]`，索引里只存下标
//! 与预计算字符串。调用方必须保证索引与该词库切片对应（UI 侧用内容哈希缓存）。

use super::{MAX_DEPTH, approval_department_codes, identity};
use crate::models::{DraftInput, VocabularyCategory as Category, VocabularyEntry as Entry};
use std::collections::HashMap;

/// 起草页单位候选池的一行，由 `app::widgets` 转成下拉框选项。
#[derive(Debug, Clone)]
pub(crate) struct UnitPoolItem {
    pub(crate) key: String,
    pub(crate) parent: String,
    pub(crate) full: String,
    pub(crate) label: String,
    pub(crate) search_terms: String,
}

#[derive(Debug)]
pub(crate) struct VocabularyIndex {
    /// 精确 `entry.key()` → 下标（首次出现）。
    by_key: HashMap<String, usize>,
    /// 永久身份（原始写法与规范 UUID 文本都登记）→ 下标列表。
    unit_identity: HashMap<String, Vec<usize>>,
    person_identity: HashMap<String, Vec<usize>>,
    /// 名称／编码 → 下标列表，唯一时才解析。
    unit_plain: HashMap<String, Vec<usize>>,
    person_plain: HashMap<String, Vec<usize>>,
    /// 上级链查找用。
    unit_by_identity: HashMap<String, Vec<usize>>,
    unit_by_code: HashMap<String, Vec<usize>>,
    unit_by_canonical: HashMap<String, Vec<usize>>,
    parent: Vec<Option<usize>>,
    available: Vec<bool>,
    person_name_counts: HashMap<String, usize>,
    /// 原始 identity → 首次出现下标（旧稿件快照按 identity 找当前词条）。
    first_by_raw_identity: HashMap<String, usize>,
    labels_internal: HashMap<String, String>,
    labels_external: HashMap<String, String>,
    approval_codes: Vec<String>,
    pool_internal: Vec<UnitPoolItem>,
    pool_external: Vec<UnitPoolItem>,
}

fn push_unique(list: &mut Vec<usize>, index: usize) {
    if !list.contains(&index) {
        list.push(index);
    }
}

fn unique(map: &HashMap<String, Vec<usize>>, key: &str) -> Option<usize> {
    map.get(key)
        .filter(|list| list.len() == 1)
        .map(|list| list[0])
}

fn base_name(entry: &Entry, external: bool) -> String {
    if external && !entry.external_name.trim().is_empty() {
        entry.external_name.trim().to_string()
    } else {
        entry.canonical.trim().to_string()
    }
}

impl VocabularyIndex {
    pub(crate) fn build(vocab: &[Entry]) -> Self {
        let mut by_key = HashMap::with_capacity(vocab.len());
        let mut unit_identity: HashMap<String, Vec<usize>> = HashMap::new();
        let mut person_identity: HashMap<String, Vec<usize>> = HashMap::new();
        let mut unit_plain: HashMap<String, Vec<usize>> = HashMap::new();
        let mut person_plain: HashMap<String, Vec<usize>> = HashMap::new();
        let mut unit_by_identity: HashMap<String, Vec<usize>> = HashMap::new();
        let mut unit_by_code: HashMap<String, Vec<usize>> = HashMap::new();
        let mut unit_by_canonical: HashMap<String, Vec<usize>> = HashMap::new();
        let mut identity_counts: HashMap<String, usize> = HashMap::new();
        let mut person_unit_code_counts: HashMap<(String, String), usize> = HashMap::new();
        let mut unit_code_counts: HashMap<String, usize> = HashMap::new();
        let mut unit_parent_name_counts: HashMap<(String, String), usize> = HashMap::new();
        let mut person_name_counts: HashMap<String, usize> = HashMap::new();
        let mut first_by_raw_identity = HashMap::with_capacity(vocab.len());

        for (index, entry) in vocab.iter().enumerate() {
            by_key.entry(entry.key()).or_insert(index);
            first_by_raw_identity
                .entry(entry.identity.clone())
                .or_insert(index);
            if !entry.identity.is_empty() {
                push_unique(
                    unit_or_person_mut(&mut unit_identity, &mut person_identity, entry.category)
                        .entry(entry.identity.clone())
                        .or_default(),
                    index,
                );
                if let Ok(id) = uuid::Uuid::parse_str(&entry.identity) {
                    let normalized = id.to_string();
                    if normalized != entry.identity {
                        push_unique(
                            unit_or_person_mut(
                                &mut unit_identity,
                                &mut person_identity,
                                entry.category,
                            )
                            .entry(normalized)
                            .or_default(),
                            index,
                        );
                    }
                }
                *identity_counts.entry(entry.identity.clone()).or_insert(0) += 1;
            }
            let canonical = entry.canonical.trim().to_string();
            push_unique(
                unit_or_person_mut(&mut unit_plain, &mut person_plain, entry.category)
                    .entry(canonical.clone())
                    .or_default(),
                index,
            );
            match entry.category {
                Category::Unit => {
                    if !entry.identity.is_empty() {
                        push_unique(
                            unit_by_identity.entry(entry.identity.clone()).or_default(),
                            index,
                        );
                    }
                    if !entry.code.is_empty() {
                        push_unique(unit_by_code.entry(entry.code.clone()).or_default(), index);
                        push_unique(unit_plain.entry(entry.code.clone()).or_default(), index);
                    }
                    push_unique(
                        unit_by_canonical.entry(canonical.clone()).or_default(),
                        index,
                    );
                    *unit_code_counts.entry(entry.code.clone()).or_insert(0) += 1;
                    *unit_parent_name_counts
                        .entry((entry.parent.clone(), canonical))
                        .or_insert(0) += 1;
                }
                Category::Person => {
                    if !entry.code.is_empty() {
                        *person_unit_code_counts
                            .entry((entry.unit.clone(), entry.code.clone()))
                            .or_insert(0) += 1;
                    }
                    *person_name_counts
                        .entry(entry.canonical.trim().to_string())
                        .or_insert(0) += 1;
                }
            }
        }

        // 上级：优先永久父身份，其次唯一业务编码，最后仅兼容唯一的完整名称。
        let mut parent = vec![None; vocab.len()];
        for (index, entry) in vocab.iter().enumerate() {
            parent[index] = if !entry.owner_identity.is_empty() {
                unique(&unit_by_identity, &entry.owner_identity)
            } else {
                let code = if entry.category == Category::Unit {
                    &entry.parent
                } else {
                    &entry.unit
                };
                if code.is_empty() {
                    None
                } else {
                    match unit_by_code.get(code) {
                        Some(list) if list.len() == 1 => Some(list[0]),
                        Some(_) => None,
                        None => unique(&unit_by_canonical, code.trim()),
                    }
                }
            };
        }

        // 可用性：任意祖先存在冲突或断链时整支不可选，与原 `available` 判据一致。
        let mut available = vec![false; vocab.len()];
        for (start, _) in vocab.iter().enumerate() {
            let mut current = Some(start);
            let mut visited = Vec::new();
            for _ in 0..=MAX_DEPTH {
                let Some(index) = current else { break };
                if visited.contains(&index) {
                    break;
                }
                visited.push(index);
                let entry = &vocab[index];
                if !entry.identity.is_empty()
                    && identity_counts.get(&entry.identity).copied() != Some(1)
                {
                    break;
                }
                if entry.category == Category::Person
                    && !entry.code.is_empty()
                    && person_unit_code_counts
                        .get(&(entry.unit.clone(), entry.code.clone()))
                        .copied()
                        != Some(1)
                {
                    break;
                }
                if entry.category == Category::Unit {
                    if unit_code_counts.get(&entry.code).copied() != Some(1) {
                        break;
                    }
                    if unit_parent_name_counts
                        .get(&(entry.parent.clone(), entry.canonical.trim().to_string()))
                        .copied()
                        != Some(1)
                    {
                        break;
                    }
                }
                let owner_empty = if entry.category == Category::Unit {
                    entry.parent.is_empty()
                } else {
                    entry.unit.is_empty()
                };
                if owner_empty {
                    available[start] = true;
                    break;
                }
                match parent[index] {
                    Some(up) => current = Some(up),
                    None => break,
                }
            }
        }

        let available_units = vocab
            .iter()
            .enumerate()
            .filter(|(index, entry)| {
                entry.category == Category::Unit
                    && !entry.canonical.trim().is_empty()
                    && available[*index]
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();

        let labels_internal = identity::all_unit_labels(vocab, false);
        let labels_external = identity::all_unit_labels(vocab, true);

        let pool_internal = build_pool(vocab, &available_units, &parent, &labels_internal, false);
        let pool_external = build_pool(vocab, &available_units, &parent, &labels_external, true);

        Self {
            by_key,
            unit_identity,
            person_identity,
            unit_plain,
            person_plain,
            unit_by_identity,
            unit_by_code,
            unit_by_canonical,
            parent,
            available,
            person_name_counts,
            first_by_raw_identity,
            labels_internal,
            labels_external,
            approval_codes: approval_department_codes(vocab),
            pool_internal,
            pool_external,
        }
    }

    pub(crate) fn resolve_index(&self, category: Category, key: &str) -> Option<usize> {
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        if identity::is_ref(key) {
            let prefix = if category == Category::Unit {
                "@unit:"
            } else {
                "@person:"
            };
            let normalized = uuid::Uuid::parse_str(key.strip_prefix(prefix)?)
                .ok()?
                .to_string();
            let map = if category == Category::Unit {
                &self.unit_identity
            } else {
                &self.person_identity
            };
            unique(map, &normalized)
        } else {
            let map = if category == Category::Unit {
                &self.unit_plain
            } else {
                &self.person_plain
            };
            unique(map, key)
        }
    }

    pub(crate) fn resolve<'a>(
        &self,
        vocab: &'a [Entry],
        category: Category,
        key: &str,
    ) -> Option<&'a Entry> {
        self.resolve_index(category, key).map(|index| &vocab[index])
    }

    /// 名称／编码（非引用）能匹配到的条目数，用于区分“同名歧义”。
    pub(crate) fn plain_match_count(&self, category: Category, key: &str) -> usize {
        let key = key.trim();
        let map = if category == Category::Unit {
            &self.unit_plain
        } else {
            &self.person_plain
        };
        map.get(key).map_or(0, Vec::len)
    }

    pub(crate) fn available(&self, index: usize) -> bool {
        self.available.get(index).copied().unwrap_or(false)
    }

    pub(crate) fn parent_index(&self, index: usize) -> Option<usize> {
        self.parent.get(index).copied().flatten()
    }

    /// 与 `identity::parent` 同判据，但不扫描整个词库。
    pub(crate) fn parent_entry<'a>(&self, vocab: &'a [Entry], entry: &Entry) -> Option<&'a Entry> {
        let index = if !entry.owner_identity.is_empty() {
            unique(&self.unit_by_identity, &entry.owner_identity)
        } else {
            let code = if entry.category == Category::Unit {
                &entry.parent
            } else {
                &entry.unit
            };
            if code.is_empty() {
                None
            } else {
                match self.unit_by_code.get(code) {
                    Some(list) if list.len() == 1 => Some(list[0]),
                    Some(_) => None,
                    None => unique(&self.unit_by_canonical, code.trim()),
                }
            }
        }?;
        vocab.get(index)
    }

    pub(crate) fn index_of_key(&self, key: &str) -> Option<usize> {
        self.by_key.get(key).copied()
    }

    pub(crate) fn entry_for_identity<'a>(
        &self,
        vocab: &'a [Entry],
        identity: &str,
    ) -> Option<&'a Entry> {
        self.first_by_raw_identity
            .get(identity)
            .and_then(|index| vocab.get(*index))
    }

    pub(crate) fn labels(&self, external: bool) -> &HashMap<String, String> {
        if external {
            &self.labels_external
        } else {
            &self.labels_internal
        }
    }

    pub(crate) fn pool(&self, external: bool) -> &[UnitPoolItem] {
        if external {
            &self.pool_external
        } else {
            &self.pool_internal
        }
    }

    pub(crate) fn approval_department_codes(&self) -> &[String] {
        &self.approval_codes
    }

    /// 单位词条的消歧显示名：有索引时直接用预计算结果。
    pub(crate) fn unit_name(&self, entry: &Entry, external: bool) -> String {
        self.labels(external)
            .get(&entry.key())
            .cloned()
            .unwrap_or_else(|| base_name(entry, external))
    }

    fn person_label_at(&self, vocab: &[Entry], index: usize) -> String {
        let entry = &vocab[index];
        let name = entry.canonical.trim();
        if self.person_name_counts.get(name).copied().unwrap_or(0) < 2 {
            return name.to_string();
        }
        let unit = self
            .parent_index(index)
            .map(|up| self.unit_name(&vocab[up], false))
            .unwrap_or_else(|| "未挂靠单位".to_string());
        let role = if entry.position.is_empty() {
            String::new()
        } else {
            format!(" · {}", entry.position)
        };
        format!(
            "{name}（{unit}{role} · {}）",
            if entry.code.is_empty() {
                &entry.identity
            } else {
                &entry.code
            }
        )
    }

    /// 与 `identity::label` 同判据，但解析与单位消歧都读预计算结果。
    pub(crate) fn label(&self, vocab: &[Entry], key: &str) -> String {
        for category in [Category::Unit, Category::Person] {
            if let Some(index) = self.resolve_index(category, key) {
                return if category == Category::Unit {
                    self.unit_name(&vocab[index], false)
                } else {
                    self.person_label_at(vocab, index)
                };
            }
        }
        if let Some(text) = key.strip_prefix("@unresolved:") {
            format!("{text}（同名待核对）")
        } else if identity::is_ref(key) {
            "〔词条失效，请重新选择〕".into()
        } else {
            key.to_owned()
        }
    }

    pub(crate) fn display_values(&self, vocab: &[Entry], value: &str) -> String {
        crate::models::split_units(value)
            .iter()
            .map(|key| self.label(vocab, key))
            .collect::<Vec<_>>()
            .join("、")
    }

    /// 与 `identity::snapshot_notice` 同判据，按 identity 直接取当前词条。
    pub(crate) fn snapshot_notice(&self, vocab: &[Entry], input: &DraftInput) -> Option<String> {
        let changed = input.profile.vocabulary_snapshot.iter().any(|old| {
            self.entry_for_identity(vocab, &old.identity)
                .is_none_or(|entry| {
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
                })
        });
        changed.then(|| {
            "词库资料与稿件快照不一致：当前稿仍按原快照显示；如需更新，请重新选择对应单位或人员。"
                .into()
        })
    }
}

fn unit_or_person_mut<'a>(
    units: &'a mut HashMap<String, Vec<usize>>,
    people: &'a mut HashMap<String, Vec<usize>>,
    category: Category,
) -> &'a mut HashMap<String, Vec<usize>> {
    if category == Category::Unit {
        units
    } else {
        people
    }
}

fn build_pool(
    vocab: &[Entry],
    available_units: &[usize],
    parent: &[Option<usize>],
    labels: &HashMap<String, String>,
    external: bool,
) -> Vec<UnitPoolItem> {
    available_units
        .iter()
        .map(|&index| {
            let entry = &vocab[index];
            let key = entry.key();
            let full = labels
                .get(&key)
                .cloned()
                .unwrap_or_else(|| base_name(entry, external));
            UnitPoolItem {
                parent: parent[index].map(|up| vocab[up].key()).unwrap_or_default(),
                search_terms: format!(
                    "{} {} {} {}",
                    entry.external_name,
                    entry.abbr,
                    entry.code,
                    entry.aliases.join(" ")
                ),
                label: full.clone(),
                full,
                key,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::{UnitDisplay, identity, identity_tests::fixture};

    #[test]
    fn index_matches_linear_resolution_parent_and_labels() {
        let entries = fixture();
        let index = VocabularyIndex::build(&entries);
        let mut probes: Vec<(Category, String)> = Vec::new();
        for entry in &entries {
            probes.push((entry.category, entry.key()));
            probes.push((entry.category, entry.code.clone()));
            probes.push((entry.category, entry.canonical.clone()));
        }
        probes.push((
            Category::Unit,
            "@unit:00000000-0000-0000-0000-000000000000".into(),
        ));
        probes.push((Category::Unit, "@unresolved:办公室".into()));
        probes.push((Category::Person, "不存在的人".into()));
        for (category, key) in &probes {
            assert_eq!(
                index
                    .resolve_index(*category, key)
                    .map(|position| entries[position].key()),
                identity::resolve(&entries, *category, key).map(Entry::key),
                "{category:?} {key}"
            );
            assert_eq!(
                index.label(&entries, key),
                identity::label(&entries, key),
                "{category:?} {key}"
            );
        }
        for (position, entry) in entries.iter().enumerate() {
            assert_eq!(
                index.parent_entry(&entries, entry).map(Entry::key),
                identity::parent(&entries, entry).map(Entry::key),
                "{}",
                entry.canonical
            );
            assert!(index.available(position), "{}", entry.canonical);
        }
        assert_eq!(
            index.labels(false),
            &identity::all_unit_labels(&entries, false)
        );
        assert_eq!(
            index.labels(true),
            &identity::all_unit_labels(&entries, true)
        );
        assert_eq!(
            index.approval_department_codes(),
            super::super::approval_department_codes(&entries).as_slice()
        );
    }

    #[test]
    fn indexed_unit_display_matches_plain_display() {
        let entries = fixture();
        let index = VocabularyIndex::build(&entries);
        let plain = UnitDisplay::new(&entries);
        let indexed = UnitDisplay::with_index(&entries, &index);
        let unit_keys: Vec<String> = entries
            .iter()
            .filter(|entry| entry.category == Category::Unit)
            .map(Entry::key)
            .collect();
        for entry in &entries {
            let key = entry.key();
            for external in [false, true] {
                assert_eq!(
                    indexed.full_name_for(&key, external),
                    plain.full_name_for(&key, external)
                );
                assert_eq!(
                    indexed.name_for(&key, external),
                    plain.name_for(&key, external)
                );
            }
            assert_eq!(indexed.abbr(&key), plain.abbr(&key));
            assert_eq!(
                indexed.reporting_leaders(&key),
                plain.reporting_leaders(&key)
            );
        }
        for key in &unit_keys {
            assert_eq!(indexed.people_of(key), plain.people_of(key));
            assert_eq!(
                indexed.responsible_people_of(key),
                plain.responsible_people_of(key)
            );
            assert_eq!(indexed.leaders_of(key), plain.leaders_of(key));
        }
    }

    #[test]
    fn availability_matches_conflict_rules() {
        let unit = |identity: &str, code: &str, parent: &str, name: &str| Entry {
            identity: identity.into(),
            code: code.into(),
            parent: parent.into(),
            canonical: name.into(),
            ..Default::default()
        };
        let entries = vec![
            unit("a", "A", "", "甲市"),
            unit("a", "A", "", "甲市重复编码"),
            unit("c", "A01", "A", "下级"),
            unit("d", "B", "", "同名"),
            unit("e", "C", "", "同名"),
        ];
        let index = VocabularyIndex::build(&entries);
        assert!(!index.available(0));
        assert!(!index.available(1));
        assert!(!index.available(2));
        assert!(!index.available(3));
        assert!(!index.available(4));
        assert_eq!(index.pool(false).len(), 0);
    }
}
