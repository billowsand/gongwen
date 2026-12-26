//! 单位层级解析：标准词库中单位词条可设置 `parent`（上级单位）与 `abbr`（简称），
//! 人员词条可设置 `unit`（所属单位）。生成提示词与 DOCX/LaTeX 导出共用同一套解析，
//! 确保界面上看到的显示结果与最终成品一致。
//!
//! 规格 §2.1/2.2/2.3/3.1：
//! - 单位规范名与对外名各自维护全称，层级仅用于排序、筛选与重复前缀省略；
//! - 同属一个上级的下级单位用顿号连接且后续不重复上级，跨上级单位用逗号分隔；
//! - 人员绑定所属单位，按承办单位过滤（“人随事走”）；获授权人员也可承办其上级单位；
//! - 公函落款用全称、承办单位用简称、电话通知落款用简称且少于 5 字时逐字加空格；
//! - 白头件落款可选简称（少于 5 字分散对齐到 5 字宽），多单位分行、行间空一行、整体右对齐，
//!   呈报领导候选取落款单位及其各级上级单位的领导。

use crate::models::{VocabularyCategory, VocabularyEntry};
use std::borrow::Cow;
use std::collections::HashMap;
pub(crate) mod identity;
#[cfg(test)]
mod identity_tests;
pub(crate) mod index;

use index::VocabularyIndex;

/// 层级编码每一级占用的位数。超过 99 个同级单位时该级会自动加宽，
/// 因此解析上下级关系一律用“最长前缀匹配”，不要按固定位数切片。
pub const CODE_WIDTH: usize = 2;

/// 新增或移动词条时在同级列表中的目标位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiblingPosition {
    First,
    Last,
    Before(u64),
    After(u64),
}

/// 单位层级的最大深度保护值，防止上级关系成环时无限递归。
const MAX_DEPTH: usize = 16;

/// 下一个可用的词条 id。
pub fn next_id(vocab: &[VocabularyEntry]) -> u64 {
    vocab.iter().map(|entry| entry.id).max().unwrap_or(0) + 1
}

/// 为新单位生成当前父级下不会冲突的层级编码。编码只表达层级关系，实际显示
/// 顺序由 sort_order 决定，因此在中间插入时无需重写其它单位的编码。
pub fn next_unit_code(vocab: &[VocabularyEntry], parent: &str) -> String {
    let parent = parent.trim();
    let mut number = if parent.is_empty() { 0usize } else { 1usize };
    loop {
        let suffix = format!("{number:0width$}", width = CODE_WIDTH);
        let candidate = format!("{parent}{suffix}");
        if !vocab.iter().any(|entry| {
            entry.category == VocabularyCategory::Unit && entry.code.trim() == candidate
        }) {
            return candidate;
        }
        number += 1;
    }
}

/// 给尚未编号（`id == 0`）的词条补号。
pub fn assign_missing_ids(vocab: &mut [VocabularyEntry]) {
    identity::assign(vocab);
    let mut next = vocab.iter().map(|entry| entry.id).max().unwrap_or(0) + 1;
    for entry in vocab.iter_mut() {
        if entry.id == 0 {
            entry.id = next;
            next += 1;
        }
    }
}

/// 旧词库只有一个“联系电话”：手机号留在 `phone`，其余（区号、短号、8 位固话）
/// 迁到 `office_phone` 并清空 `phone`；已经是两列的保持原样。幂等。
fn migrate_person_phones(vocab: &mut [VocabularyEntry]) {
    for entry in vocab
        .iter_mut()
        .filter(|entry| entry.category == VocabularyCategory::Person)
    {
        if entry.office_phone.trim().is_empty()
            && !entry.phone.trim().is_empty()
            && !crate::platform::doc::PersonContact::is_mobile(&entry.phone)
        {
            entry.office_phone = entry.phone.trim().to_string();
            entry.phone.clear();
        }
    }
}

/// 把词库整理成与树形界面一致的顺序，并重新生成层级编码：
/// 单位深度优先排列，每个单位后面紧跟它的人员，再排下级单位。
/// 单位使用层级编码；人员在各自所属单位内使用独立的两位顺序编码（01、02……）。
/// 上级单位不存在或自环的单位按顶层处理，无归属人员排在最后。
/// 词库顺序同时决定起草页下拉框和多选字段的输出顺序，所以任何增删改动之后都要调用。
pub fn normalize(vocab: &mut Vec<VocabularyEntry>) {
    normalize_preserving_codes(vocab);
}

/// 把词库整理成与树形界面一致的顺序：**用户填的层级编码原样保留**，
/// 只有编码为空的单位才在 walk 中按位置生成。
/// 旧版的 `normalize` 全量重排会导致用户手工维护的编码被覆盖；本函数保留它们的字面值，
/// 树形层级仍由编码前缀表达，同级顺序由独立的 `sort_order` 给出。
///
/// 第一步仍把空 code 的单位分配 `@{id}` 占位，是为了在排序与 walk 时把它们聚合在一起；
/// 占位编码以 `@` 结尾，不会与用户填的合法编码（`^[A-Za-z0-9._\-]+$`）冲突。
pub fn normalize_preserving_codes(vocab: &mut Vec<VocabularyEntry>) {
    migrate_person_phones(vocab);
    assign_missing_ids(vocab);
    ensure_sort_orders(vocab);
    let mut source = std::mem::take(vocab);

    // 旧配置可能完全没有编码。先给空 code 单位放入临时占位编码，
    // 后续 walk 时才按位置生成正式编码；用户填的合法编码不会被替换。
    for entry in source
        .iter_mut()
        .filter(|entry| entry.category == VocabularyCategory::Unit && entry.code.trim().is_empty())
    {
        entry.code = format!("@{}", entry.id);
    }

    identity::restore_owners(&mut source);

    // `parent` / `unit` 现在以单位编码关联。兼容旧配置：若字段不是现有编码，
    // 仅在单位名称唯一时把名称迁移为编码；同名旧数据无法可靠猜测，按未挂靠处理。
    let unit_codes = source
        .iter()
        .filter(|entry| entry.category == VocabularyCategory::Unit)
        .map(|entry| entry.code.trim())
        .filter(|code| !code.is_empty())
        .collect::<Vec<_>>();
    let resolve_ref = |value: &str| -> Option<String> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        if unit_codes.contains(&value) {
            return Some(value.to_string());
        }
        let matches = source
            .iter()
            .filter(|entry| entry.category == VocabularyCategory::Unit)
            .filter(|entry| entry.canonical.trim() == value)
            .map(|entry| entry.code.trim())
            .filter(|code| !code.is_empty())
            .collect::<Vec<_>>();
        (matches.len() == 1).then(|| matches[0].to_string())
    };

    let mut roots: Vec<usize> = Vec::new();
    let mut children: HashMap<String, Vec<usize>> = HashMap::new();
    let mut people: HashMap<String, Vec<usize>> = HashMap::new();
    let mut orphan_people: Vec<usize> = Vec::new();

    for (index, entry) in source.iter().enumerate() {
        match entry.category {
            VocabularyCategory::Unit => {
                let parent = resolve_ref(&entry.parent);
                let self_code = entry.code.trim();
                if let Some(parent) = parent.filter(|parent| parent != self_code) {
                    children.entry(parent).or_default().push(index);
                } else {
                    roots.push(index);
                }
            }
            VocabularyCategory::Person => {
                if let Some(unit) = resolve_ref(&entry.unit) {
                    people.entry(unit).or_default().push(index);
                } else {
                    orphan_people.push(index);
                }
            }
        }
    }

    // 结构关系仍由 parent / unit 决定；显示和输出顺序只看 sort_order。
    // 下标作为相同 sort_order 时的稳定兜底，确保旧数据迁移不跳动。
    let by_order = |left: &usize, right: &usize| {
        source[*left]
            .sort_order
            .cmp(&source[*right].sort_order)
            .then_with(|| left.cmp(right))
    };
    roots.sort_by(by_order);
    for siblings in children.values_mut() {
        siblings.sort_by(by_order);
    }
    for siblings in people.values_mut() {
        siblings.sort_by(by_order);
    }

    let mut slots: Vec<Option<VocabularyEntry>> = source.into_iter().map(Some).collect();
    let mut output = Vec::with_capacity(slots.len());
    let mut root_order = 0;
    let mut place_root = |index: usize,
                          slots: &mut Vec<Option<VocabularyEntry>>,
                          output: &mut Vec<VocabularyEntry>| {
        if slots[index].is_none() {
            return;
        }
        let Some(entry) = slots[index].as_ref() else {
            return;
        };
        let placeholder = format!("@{}", entry.id);
        let is_placeholder = entry.code.trim() == placeholder;
        if is_placeholder {
            walk(
                index,
                &format!("{root_order:0width$}", width = CODE_WIDTH),
                slots,
                &children,
                &people,
                output,
                None,
            );
        } else {
            // 用户已填真实编码：保留它的字面值进入 walk，但 child/people
            // 仍按 placeholder 收集的人员树走完。
            let code = entry.code.trim().to_string();
            walk_preserve_code(index, &code, slots, &children, &people, output, None);
        }
        root_order += 1;
    };
    for index in roots {
        place_root(index, &mut slots, &mut output);
    }
    // 上级关系成环 / 父级缺失的单位不会被上面的深度优先遍历访问到，兜底按顶层补回。
    for index in 0..slots.len() {
        if !orphan_people.contains(&index) {
            place_root(index, &mut slots, &mut output);
        }
    }
    for index in orphan_people {
        if let Some(entry) = slots[index].take() {
            output.push(entry);
        }
    }
    identity::update_owners(&mut output);
    *vocab = output;
    // 整理完后再按编码前缀回填 parent（占位编码已被替换为真实编码，前缀关系可直接读出）。
    rebuild_parents_from_codes(vocab);
}

/// 给旧配置和导入条目补齐同级排序值。已有非零排序值保持不变；新条目排在
/// 当前同组末尾。分组使用现有 parent / unit 字面值，载入时名称到编码的迁移
/// 随后的 normalize 会继续处理，不影响同组内的相对顺序。
pub fn ensure_sort_orders(vocab: &mut [VocabularyEntry]) {
    let mut next_by_group: HashMap<(VocabularyCategory, String), u32> = HashMap::new();

    for entry in vocab.iter() {
        if entry.sort_order == 0 {
            continue;
        }
        let owner = match entry.category {
            VocabularyCategory::Unit => entry.parent.trim(),
            VocabularyCategory::Person => entry.unit.trim(),
        };
        let next = next_by_group
            .entry((entry.category, owner.to_string()))
            .or_insert(10);
        *next = (*next).max(entry.sort_order.saturating_add(10));
    }

    for entry in vocab.iter_mut() {
        if entry.sort_order != 0 {
            continue;
        }
        let owner = match entry.category {
            VocabularyCategory::Unit => entry.parent.trim(),
            VocabularyCategory::Person => entry.unit.trim(),
        };
        let next = next_by_group
            .entry((entry.category, owner.to_string()))
            .or_insert(10);
        entry.sort_order = *next;
        *next = next.saturating_add(10);
    }
}

/// 把一组同级词条按给定 id 顺序重新编号。调用方负责保证 ids 属于同一组；
/// 找不到的 id 会被忽略，组外词条完全不动。
pub fn apply_sibling_order(vocab: &mut [VocabularyEntry], ids: &[u64]) {
    for (position, id) in ids.iter().enumerate() {
        if let Some(entry) = vocab.iter_mut().find(|entry| entry.id == *id) {
            entry.sort_order = ((position + 1) as u32).saturating_mul(10);
        }
    }
}

/// 返回某个词条所属同级组的 id，顺序与当前界面一致。
pub fn sibling_ids(vocab: &[VocabularyEntry], id: u64) -> Vec<u64> {
    let Some(entry) = vocab.iter().find(|entry| entry.id == id) else {
        return Vec::new();
    };
    let mut siblings = vocab
        .iter()
        .enumerate()
        .filter(|(_, candidate)| match entry.category {
            VocabularyCategory::Unit => {
                candidate.category == VocabularyCategory::Unit
                    && candidate.parent.trim() == entry.parent.trim()
            }
            VocabularyCategory::Person => {
                candidate.category == VocabularyCategory::Person
                    && candidate.unit.trim() == entry.unit.trim()
            }
        })
        .collect::<Vec<_>>();
    siblings.sort_by(|(left_index, left), (right_index, right)| {
        left.sort_order
            .cmp(&right.sort_order)
            .then_with(|| left_index.cmp(right_index))
    });
    siblings.into_iter().map(|(_, entry)| entry.id).collect()
}

/// 把词条放到同级组中的精确位置。Before / After 的参照项必须与词条同级，
/// 否则返回错误，避免一次错误拖放悄悄改变组织关系。
pub fn place_sibling(
    vocab: &mut Vec<VocabularyEntry>,
    id: u64,
    position: SiblingPosition,
) -> Result<(), String> {
    ensure_sort_orders(vocab);
    let mut siblings = sibling_ids(vocab, id);
    let Some(current) = siblings.iter().position(|candidate| *candidate == id) else {
        return Err("找不到要移动的词条".into());
    };
    siblings.remove(current);
    let target = match position {
        SiblingPosition::First => 0,
        SiblingPosition::Last => siblings.len(),
        SiblingPosition::Before(anchor) => siblings
            .iter()
            .position(|candidate| *candidate == anchor)
            .ok_or_else(|| "参照词条与当前词条不在同一级".to_string())?,
        SiblingPosition::After(anchor) => siblings
            .iter()
            .position(|candidate| *candidate == anchor)
            .map(|index| index + 1)
            .ok_or_else(|| "参照词条与当前词条不在同一级".to_string())?,
    };
    siblings.insert(target, id);
    apply_sibling_order(vocab, &siblings);
    normalize(vocab);
    Ok(())
}

/// 把单位移到新的上级下，或把人员改挂到新的所属单位，并可同时指定落点。
/// 单位跨层级移动时会成组改写整棵子树的编码及人员引用，避免出现界面看似移动、
/// 下次整理后又回到原处的情况。
pub fn relocate_entry(
    vocab: &mut Vec<VocabularyEntry>,
    id: u64,
    destination: &str,
    position: SiblingPosition,
) -> Result<(), String> {
    let mut staged = vocab.clone();
    relocate_staged(&mut staged, id, destination, position)?;
    *vocab = staged;
    Ok(())
}

fn relocate_staged(
    vocab: &mut Vec<VocabularyEntry>,
    id: u64,
    destination: &str,
    position: SiblingPosition,
) -> Result<(), String> {
    normalize(vocab);
    let destination = destination.trim().to_string();
    let index = vocab
        .iter()
        .position(|entry| entry.id == id)
        .ok_or_else(|| "找不到要移动的词条".to_string())?;
    let category = vocab[index].category;
    if category == VocabularyCategory::Unit
        && vocab.iter().any(|e| {
            e.id != id
                && e.category == VocabularyCategory::Unit
                && e.parent.trim() == destination
                && e.canonical.trim() == vocab[index].canonical.trim()
        })
    {
        return Err("目标父节点下已有同名单位".into());
    }

    if !destination.is_empty()
        && !vocab.iter().any(|entry| {
            entry.category == VocabularyCategory::Unit && entry.code.trim() == destination
        })
    {
        return Err("目标单位不存在".into());
    }

    match category {
        VocabularyCategory::Person => {
            vocab[index].owner_identity = vocab
                .iter()
                .find(|e| e.category == VocabularyCategory::Unit && e.code == destination)
                .map(|e| e.identity.clone())
                .unwrap_or_default();
            vocab[index].code.clear();
            vocab[index].unit = destination;
            vocab[index].sort_order = 0;
            normalize(vocab);
            place_sibling(vocab, id, position)
        }
        VocabularyCategory::Unit => {
            let old_parent = vocab[index].parent.trim().to_string();
            if old_parent == destination {
                return place_sibling(vocab, id, position);
            }

            let subtree = subtree_indices(vocab, index);
            let subtree_unit_codes = subtree
                .iter()
                .filter_map(|subtree_index| {
                    let entry = &vocab[*subtree_index];
                    (entry.category == VocabularyCategory::Unit)
                        .then(|| entry.code.trim().to_string())
                })
                .collect::<Vec<_>>();
            if subtree_unit_codes.iter().any(|code| code == &destination) {
                return Err("不能把单位移动到自身或自己的下级单位中".into());
            }

            let old_code = vocab[index].code.trim().to_string();
            if old_code.is_empty() {
                return Err("当前单位没有有效层级编码，请先整理词库".into());
            }
            let new_code = next_unit_code(vocab, &destination);
            let mut code_map = HashMap::new();
            code_map.insert(old_code.clone(), new_code.clone());

            let mut descendants: Vec<_> = subtree_unit_codes
                .iter()
                .filter(|code| *code != &old_code)
                .cloned()
                .collect();
            while !descendants.is_empty() {
                let Some(index) = descendants.iter().position(|code| {
                    vocab
                        .iter()
                        .find(|e| e.category == VocabularyCategory::Unit && e.code == *code)
                        .is_some_and(|e| code_map.contains_key(&e.parent))
                }) else {
                    return Err("下级单位关系成环或缺失，请先核对词库".into());
                };
                let code = descendants.remove(index);
                let entry = vocab
                    .iter()
                    .find(|e| e.category == VocabularyCategory::Unit && e.code == code)
                    .ok_or_else(|| "下级单位不存在".to_string())?;
                let parent = &code_map[&entry.parent];
                let occupied = |candidate: &str| {
                    code_map.values().any(|v| v == candidate)
                        || vocab.iter().any(|e| {
                            e.category == VocabularyCategory::Unit
                                && !subtree_unit_codes.contains(&e.code)
                                && e.code == candidate
                        })
                };
                let preferred = code
                    .strip_prefix(&old_code)
                    .map(|suffix| format!("{new_code}{suffix}"));
                let replacement =
                    if let Some(preferred) = preferred.filter(|candidate| !occupied(candidate)) {
                        preferred
                    } else {
                        let mut number = 1;
                        loop {
                            let candidate = format!("{parent}{number:02}");
                            if !occupied(&candidate) {
                                break candidate;
                            }
                            number += 1;
                        }
                    };
                code_map.insert(code, replacement);
            }
            let subtree_ids = subtree
                .iter()
                .map(|subtree_index| vocab[*subtree_index].id)
                .collect::<Vec<_>>();
            if code_map.values().any(|replacement| {
                vocab.iter().any(|entry| {
                    entry.category == VocabularyCategory::Unit
                        && !subtree_ids.contains(&entry.id)
                        && entry.code.trim() == replacement
                })
            }) {
                return Err("目标层级已有冲突编码，请先整理目标单位后重试".into());
            }

            for entry in vocab.iter_mut() {
                match entry.category {
                    VocabularyCategory::Unit => {
                        let old = entry.code.trim().to_string();
                        if let Some(replacement) = code_map.get(&old) {
                            entry.code = replacement.clone();
                        }
                        if entry.id == id {
                            entry.parent = destination.clone();
                            entry.sort_order = 0;
                        } else {
                            let parent = entry.parent.trim().to_string();
                            if let Some(replacement) = code_map.get(&parent) {
                                entry.parent = replacement.clone();
                            }
                        }
                    }
                    VocabularyCategory::Person => {
                        let unit = entry.unit.trim().to_string();
                        if let Some(replacement) = code_map.get(&unit) {
                            entry.unit = replacement.clone();
                        }
                    }
                }
            }
            identity::update_owners(vocab);
            normalize(vocab);
            place_sibling(vocab, id, position)
        }
    }
}

fn walk(
    index: usize,
    code: &str,
    slots: &mut [Option<VocabularyEntry>],
    children: &HashMap<String, Vec<usize>>,
    people: &HashMap<String, Vec<usize>>,
    output: &mut Vec<VocabularyEntry>,
    parent_code: Option<&str>,
) {
    let Some(mut entry) = slots[index].take() else {
        return;
    };
    let old_code = entry.code.trim().to_string();
    let code = if old_code.starts_with('@') {
        fresh_code(slots, output, parent_code.unwrap_or_default(), code)
    } else {
        old_code.clone()
    };
    entry.code = code.clone();
    if let Some(parent) = parent_code {
        entry.parent = parent.to_string();
    }
    output.push(entry);

    // 人员是单位的末端子节点，编码只表示其在本单位内的顺序。
    let mut used: std::collections::HashSet<String> = people
        .get(&old_code)
        .into_iter()
        .flatten()
        .filter_map(|i| slots[*i].as_ref())
        .map(|e| e.code.clone())
        .filter(|c| !c.is_empty())
        .collect();
    for person in people.get(&old_code).into_iter().flatten() {
        if let Some(mut entry) = slots[*person].take() {
            if entry.code.trim().is_empty() {
                let mut number = 1;
                while used.contains(&format!("{number:02}")) {
                    number += 1;
                }
                entry.code = format!("{number:02}");
                used.insert(entry.code.clone());
            }
            entry.unit = code.to_string();
            output.push(entry);
        }
    }
    for (order, child) in children.get(&old_code).into_iter().flatten().enumerate() {
        walk(
            *child,
            &format!("{code}{:0width$}", order + 1, width = CODE_WIDTH),
            slots,
            children,
            people,
            output,
            Some(&code),
        );
    }
}

/// 用户填的合法编码：原样保留。child 子树里若有空 code 单位（占位），按位置生成；
/// 若子单位也有真实编码，则同样保留。下级人员的所属单位由 walk 路径上的真实编码负责写回。
fn walk_preserve_code(
    index: usize,
    code: &str,
    slots: &mut [Option<VocabularyEntry>],
    children: &HashMap<String, Vec<usize>>,
    people: &HashMap<String, Vec<usize>>,
    output: &mut Vec<VocabularyEntry>,
    parent_code: Option<&str>,
) {
    let Some(mut entry) = slots[index].take() else {
        return;
    };
    let old_code = entry.code.trim().to_string();
    let code = if old_code.starts_with('@') {
        // 占位：按位置生成（仅顶层 / 父级缺失时由 place_root 决定）
        fresh_code(slots, output, parent_code.unwrap_or_default(), code)
    } else {
        old_code.clone()
    };
    entry.code = code.clone();
    if let Some(parent) = parent_code {
        entry.parent = parent.to_string();
    }
    output.push(entry);

    let mut used: std::collections::HashSet<String> = people
        .get(&old_code)
        .into_iter()
        .flatten()
        .filter_map(|i| slots[*i].as_ref())
        .map(|e| e.code.clone())
        .filter(|c| !c.is_empty())
        .collect();
    for person in people.get(&old_code).into_iter().flatten() {
        if let Some(mut entry) = slots[*person].take() {
            if entry.code.trim().is_empty() {
                let mut number = 1;
                while used.contains(&format!("{number:02}")) {
                    number += 1;
                }
                entry.code = format!("{number:02}");
                used.insert(entry.code.clone());
            }
            entry.unit = code.clone();
            output.push(entry);
        }
    }
    for (order, child) in children.get(&old_code).into_iter().flatten().enumerate() {
        let child_placeholder = slots[*child].as_ref().map(|c| c.code.trim().to_string());
        let child_is_placeholder = child_placeholder
            .as_deref()
            .is_some_and(|c| c.starts_with('@'));
        if child_is_placeholder {
            walk(
                *child,
                &format!("{code}{:0width$}", order + 1, width = CODE_WIDTH),
                slots,
                children,
                people,
                output,
                Some(&code),
            );
        } else {
            walk_preserve_code(*child, "", slots, children, people, output, Some(&code));
        }
    }
}

/// 依据层级编码重建上级关系：某个单位的上级，是编码为它最长真前缀的那个单位。
/// Markdown 导入时用它把表格里的编码列还原成树。
pub fn rebuild_parents_from_codes(vocab: &mut [VocabularyEntry]) {
    identity::restore_owners(vocab);
    let units: Vec<(String, String)> = vocab
        .iter()
        .filter(|entry| entry.category == VocabularyCategory::Unit)
        .map(|entry| {
            (
                entry.code.trim().to_string(),
                entry.canonical.trim().to_string(),
            )
        })
        .filter(|(code, _)| !code.is_empty())
        .collect();
    for entry in vocab
        .iter_mut()
        .filter(|entry| entry.category == VocabularyCategory::Unit)
    {
        let code = entry.code.trim().to_string();
        if !entry.owner_identity.is_empty()
            || code.is_empty()
            || (!entry.parent.is_empty() && !units.iter().any(|(code, _)| *code == entry.parent))
        {
            continue;
        }
        let parent = units
            .iter()
            .filter(|(candidate, _)| {
                candidate.len() < code.len() && code.starts_with(candidate.as_str())
            })
            .max_by_key(|(candidate, _)| candidate.len())
            .map(|(candidate, _)| candidate.clone());
        if let Some(parent) = parent {
            entry.parent = parent;
        }
    }
    // 兼容旧模板：人员表若填写的是所属单位名称，只在名称唯一时迁移为编码。
    for entry in vocab
        .iter_mut()
        .filter(|entry| entry.category == VocabularyCategory::Person)
    {
        let value = entry.unit.trim();
        if value.is_empty() || units.iter().any(|(code, _)| code == value) {
            continue;
        }
        let matches = units
            .iter()
            .filter(|(_, name)| name == value)
            .map(|(code, _)| code)
            .collect::<Vec<_>>();
        if matches.len() == 1 {
            entry.unit = matches[0].clone();
        }
    }
}

/// 词库中出现过的发函代字，按单位的层级顺序去重。
pub fn department_codes(vocab: &[VocabularyEntry]) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    for entry in vocab
        .iter()
        .filter(|entry| entry.category == VocabularyCategory::Unit)
    {
        let code = entry.department_code.trim();
        if !code.is_empty() && !codes.iter().any(|existing| existing == code) {
            codes.push(code.to_string());
        }
    }
    codes
}

/// 词库中出现过的呈批代字，按单位的层级顺序去重。
pub fn approval_department_codes(vocab: &[VocabularyEntry]) -> Vec<String> {
    let mut codes = Vec::new();
    for entry in vocab
        .iter()
        .filter(|entry| entry.category == VocabularyCategory::Unit)
    {
        let code = entry.approval_department_code.trim();
        if !code.is_empty() && !codes.iter().any(|existing| existing == code) {
            codes.push(code.to_string());
        }
    }
    codes
}

/// 词库中出现过的纪要代字，按单位的层级顺序去重。
pub fn minutes_department_codes(vocab: &[VocabularyEntry]) -> Vec<String> {
    let mut codes = Vec::new();
    for entry in vocab
        .iter()
        .filter(|entry| entry.category == VocabularyCategory::Unit)
    {
        let code = entry.minutes_department_code.trim();
        if !code.is_empty() && !codes.iter().any(|existing| existing == code) {
            codes.push(code.to_string());
        }
    }
    codes
}

/// 指定单位的直属下级单位在词库中的下标，按词库顺序。
pub fn child_units(vocab: &[VocabularyEntry], unit_code: &str) -> Vec<usize> {
    let unit_code = unit_code.trim();
    vocab
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.category == VocabularyCategory::Unit && entry.parent.trim() == unit_code
        })
        .map(|(index, _)| index)
        .collect()
}

/// 指定单位的直属人员在词库中的下标，按词库顺序。
pub fn unit_people(vocab: &[VocabularyEntry], unit_code: &str) -> Vec<usize> {
    let unit_code = unit_code.trim();
    vocab
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.category == VocabularyCategory::Person && entry.unit.trim() == unit_code
        })
        .map(|(index, _)| index)
        .collect()
}

/// 删除单位时要一并清掉的整棵子树：单位自身、全部下级单位，以及它们名下的人员。
pub fn subtree_indices(vocab: &[VocabularyEntry], index: usize) -> Vec<usize> {
    let mut collected = vec![index];
    let mut frontier = vec![vocab[index].code.trim().to_string()];
    let mut guard = 0;
    while let Some(code) = frontier.pop() {
        guard += 1;
        if guard > vocab.len() + MAX_DEPTH {
            break;
        }
        for child in child_units(vocab, &code) {
            if !collected.contains(&child) {
                collected.push(child);
                frontier.push(vocab[child].code.trim().to_string());
            }
        }
        for person in unit_people(vocab, &code) {
            if !collected.contains(&person) {
                collected.push(person);
            }
        }
    }
    collected.sort_unstable();
    collected
}

/// 词库层级解析器。`vocab` 仅借用，不持有。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeKind {
    Letter,
    Approval,
    Minutes,
}

#[derive(Debug, Clone)]
pub struct UnitDisplay<'a> {
    vocab: Cow<'a, [VocabularyEntry]>,
    labels: HashMap<String, String>,
    ambiguous: std::collections::HashSet<String>,
    internal_labels: std::sync::OnceLock<HashMap<String, String>>,
    external_labels: std::sync::OnceLock<HashMap<String, String>>,
    index: Option<&'a VocabularyIndex>,
}

impl<'a> UnitDisplay<'a> {
    pub fn new(vocab: &'a [VocabularyEntry]) -> Self {
        Self {
            vocab: Cow::Borrowed(vocab),
            labels: HashMap::new(),
            ambiguous: std::collections::HashSet::new(),
            internal_labels: std::sync::OnceLock::new(),
            external_labels: std::sync::OnceLock::new(),
            index: None,
        }
    }

    /// 借用预计算索引的构造器：解析、上级链与消歧名都不再临时扫描词库。
    pub(crate) fn with_index(vocab: &'a [VocabularyEntry], index: &'a VocabularyIndex) -> Self {
        Self {
            vocab: Cow::Borrowed(vocab),
            labels: HashMap::new(),
            ambiguous: std::collections::HashSet::new(),
            internal_labels: std::sync::OnceLock::new(),
            external_labels: std::sync::OnceLock::new(),
            index: Some(index),
        }
    }

    fn resolve_category(
        &self,
        category: VocabularyCategory,
        key: &str,
    ) -> Option<&VocabularyEntry> {
        let key = key.trim();
        match self.index {
            Some(index) => index.resolve(&self.vocab, category, key),
            None => identity::resolve(&self.vocab, category, key),
        }
    }

    fn find(&self, key: &str) -> Option<&VocabularyEntry> {
        self.resolve_category(VocabularyCategory::Unit, key)
    }

    fn find_person(&self, key: &str) -> Option<&VocabularyEntry> {
        self.resolve_category(VocabularyCategory::Person, key)
    }

    fn parent_of(&self, entry: &VocabularyEntry) -> Option<&VocabularyEntry> {
        match self.index {
            Some(index) => index.parent_entry(&self.vocab, entry),
            None => identity::parent(&self.vocab, entry),
        }
    }

    fn name_entry(entry: &VocabularyEntry, external: bool) -> &str {
        if external && !entry.external_name.trim().is_empty() {
            entry.external_name.trim()
        } else {
            entry.canonical.trim()
        }
    }

    /// 候选池共用一次消歧计算；只查电话／代字时不构建名称缓存。
    fn cached_name(&self, entry: &VocabularyEntry, external: bool) -> String {
        if let Some(index) = self.index {
            return index.unit_name(entry, external);
        }
        let cache = if external {
            &self.external_labels
        } else {
            &self.internal_labels
        };
        let labels = cache.get_or_init(|| {
            let units: Vec<_> = self
                .vocab
                .iter()
                .filter(|e| e.category == VocabularyCategory::Unit)
                .collect();
            identity::labels(&self.vocab, &units, external)
        });
        labels
            .get(&entry.key())
            .cloned()
            .unwrap_or_else(|| Self::name_entry(entry, external).to_owned())
    }

    /// 完整名称；同名时补齐足以区分身份的祖先前缀。
    pub fn full_name(&self, key: &str) -> String {
        self.full_name_for(key, false)
    }

    /// 外部模式优先使用本单位的外部全称，未设置则回退规范全称。
    pub fn full_name_for(&self, key: &str, external: bool) -> String {
        let Some(entry) = self.find(key) else {
            return if identity::is_ref(key) {
                "〔单位失效，请重新选择〕".into()
            } else {
                key.trim().to_string()
            };
        };
        self.labels
            .get(&entry.key())
            .cloned()
            .unwrap_or_else(|| self.cached_name(entry, external))
    }

    /// 本级显示名称，不拼接上级。
    pub fn name_for(&self, key: &str, external: bool) -> String {
        self.find(key)
            .map(|entry| self.cached_name(entry, external))
            .unwrap_or_else(|| identity::label(&[], key))
    }

    /// 两个引用是否指向同一单位；兼容“编码”和旧“名称”混用的配置。
    pub fn same_unit(&self, left: &str, right: &str) -> bool {
        match (self.find(left), self.find(right)) {
            (Some(left), Some(right)) => left.key() == right.key(),
            _ => false,
        }
    }

    /// 同一单位或词库明确登记的下级单位。
    pub(crate) fn is_unit_or_descendant(&self, unit: &str, parent: &str) -> bool {
        self.find(parent).is_some_and(|parent| {
            let parent_key = parent.key();
            self.same_unit(unit, &parent_key) || self.ancestor_keys(unit).contains(&parent_key)
        })
    }

    /// 简称：优先取词条 `abbr`，空则回落规范名称。
    pub fn abbr(&self, key: &str) -> String {
        if let Some(entry) = self.find(key) {
            let short = if entry.abbr.is_empty() {
                &entry.canonical
            } else {
                &entry.abbr
            };
            if self.vocab.iter().any(|other| {
                other.category == VocabularyCategory::Unit
                    && other.key() != entry.key()
                    && (other.canonical == *short
                        || other.abbr == *short
                        || other.canonical == entry.canonical)
            }) {
                return self.full_name(key);
            }
        }
        self.find(key)
            .and_then(|entry| {
                let abbr = entry.abbr.trim();
                (!abbr.is_empty()).then(|| abbr.to_string())
            })
            .unwrap_or_else(|| self.full_name(key))
    }

    /// 电话通知落款用简称：字符数少于 5 时逐字插入半角空格（“网信办” → “网 信 办”）。
    pub fn abbr_spaced(&self, key: &str) -> String {
        let abbr = self.abbr(key);
        let chars = abbr.chars().collect::<Vec<_>>();
        if chars.len() < 5 {
            chars
                .iter()
                .map(char::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            abbr
        }
    }

    /// 落款单位显示文本：使用简称时优先词条 `abbr`（空串回落规范名称），
    /// 否则用规范名称。白头件“使用简称”选项只改这里，排版由各导出端负责。
    pub fn signature_name(&self, key: &str, use_abbr: bool) -> String {
        if use_abbr {
            self.abbr(key)
        } else {
            self.full_name(key)
        }
    }

    /// 白头件落款单位显示行：每个单位一行，按需简称/全称；落款单位留空时
    /// 回落发文单位。多单位时由调用方逐行排布（行间空一行、整体右对齐）。
    pub fn white_paper_signature_units(&self, input: &crate::models::DraftInput) -> Vec<String> {
        let raw = crate::models::split_units(&input.profile.signing_unit);
        let names = if raw.is_empty() {
            vec![input.profile.issuing_unit.trim().to_string()]
        } else {
            raw
        };
        names
            .iter()
            .map(|unit| self.signature_name(unit, input.profile.use_short_name_for_signature))
            .collect()
    }

    /// 主送、抄送按输入顺序显示；只有连续单位的共同上级能证明前缀归属时才省略。
    #[cfg(test)]
    pub fn join_hierarchical(&self, canonicals: &[String]) -> String {
        self.join_hierarchical_for(canonicals, false)
    }

    /// 名称不拼接。连续同属一个上级范围的单位，首项全称、后项省略共同前缀；
    /// 复合组与其他单位用逗号分开。不跨越中间单位重组，不猜测无层级依据的简称。
    pub fn join_hierarchical_for(&self, canonicals: &[String], external: bool) -> String {
        let mut items: Vec<(String, String)> = Vec::new();
        for key in canonicals
            .iter()
            .map(|key| key.trim())
            .filter(|key| !key.is_empty())
        {
            let identity = self
                .find(key)
                .map(|e| e.key())
                .unwrap_or_else(|| key.to_owned());
            if !items.iter().any(|(seen, _)| seen == &identity) {
                items.push((identity, self.full_name_for(key, external)));
            }
        }
        let mut groups: Vec<(String, bool)> = Vec::new();
        let mut index = 0;
        while index < items.len() {
            let (key, full) = &items[index];
            let mut group = vec![full.clone()];
            if !self
                .find(key)
                .is_some_and(|e| self.full_name_for(key, external) != Self::name_entry(e, external))
                && let Some((next_key, next_full)) = items.get(index + 1)
                && let Some((ancestor, prefix)) =
                    self.shared_prefix(key, next_key, full, next_full, external)
            {
                for (candidate, name) in items.iter().skip(index + 1) {
                    if !self.ancestor_keys(candidate).contains(&ancestor) {
                        break;
                    }
                    let Some(short) = name
                        .strip_prefix(&prefix)
                        .filter(|short| !short.is_empty() && Self::can_omit_prefix(name, &prefix))
                    else {
                        break;
                    };
                    // 同一组不能同时缩写祖先与后代，也不能缩写成两个同名收文对象。
                    // 跨组同名由各组首项全称和逗号确定归属，不应全局禁止省略。
                    if items[index..index + group.len()].iter().any(|(seen, _)| {
                        self.ancestor_keys(candidate).contains(seen)
                            || self.ancestor_keys(seen).contains(candidate)
                    }) {
                        break;
                    }
                    if items.iter().filter(|(_, other)| *other == *name).count() > 1 {
                        break;
                    }
                    group.push(short.to_string());
                }
            }
            index += group.len();
            groups.push((group.join("、"), group.len() > 1));
        }
        let separator = if groups.iter().any(|(_, compound)| *compound) {
            "，"
        } else {
            "、"
        };
        groups
            .into_iter()
            .map(|(text, _)| text)
            .collect::<Vec<_>>()
            .join(separator)
    }

    /// parent 已由编码最长前缀重建；使用真实祖先链，不能把编码的字符公共前缀当祖先。
    fn ancestor_keys(&self, key: &str) -> Vec<String> {
        let mut ancestors = Vec::new();
        let origin = self.find(key).map(|e| e.key());
        let mut current = self.find(key);
        for _ in 0..MAX_DEPTH {
            let Some(parent) = current.and_then(|e| self.parent_of(e)) else {
                break;
            };
            let key = parent.key();
            if origin.as_ref() == Some(&key) || ancestors.contains(&key) {
                break;
            }
            ancestors.push(key);
            current = Some(parent);
        }
        ancestors
    }

    fn shared_prefix(
        &self,
        left: &str,
        right: &str,
        left_name: &str,
        right_name: &str,
        external: bool,
    ) -> Option<(String, String)> {
        let right_ancestors = self.ancestor_keys(right);
        // 祖先与后代同时被主送时，两者都是收文对象，不把后代缩成祖先的内部清单。
        if right_ancestors.contains(&left.to_string())
            || self.ancestor_keys(left).contains(&right.to_string())
        {
            return None;
        }
        for ancestor in self.ancestor_keys(left) {
            if !right_ancestors.contains(&ancestor) {
                continue;
            }
            let ancestor_name = self.full_name_for(&ancestor, external);
            let common: String = left_name
                .chars()
                .zip(right_name.chars())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect();
            let mut prefix: String = ancestor_name
                .chars()
                .zip(left_name.chars())
                .zip(right_name.chars())
                .take_while(|((a, b), c)| a == b && b == c)
                .map(|((a, _), _)| a)
                .collect();
            // 公共字符前缀可能停在词语中间，例如“甲市人民医院 / 甲市人民检察院”。
            // 先确认机关或地域边界，不删除“人民”等词的一部分。
            if prefix == ancestor_name
                && (!Self::can_omit_prefix(left_name, &prefix)
                    || !Self::can_omit_prefix(right_name, &prefix))
            {
                prefix.clear();
            } else if prefix != ancestor_name {
                let boundary = prefix
                    .char_indices()
                    .filter(|(_, ch)| "省市县区镇乡盟旗州".contains(*ch))
                    .map(|(offset, ch)| offset + ch.len_utf8())
                    .next_back();
                prefix.truncate(boundary.unwrap_or(0));
            }
            // 国家/地域前缀也可能没有“省、市”后缀，例如“美国陆军部、海军部”。
            // 使用默认词典的地名词边界，避免已接受的单位全称成为用户词典整词后改变结果。
            static PLACES: std::sync::OnceLock<jieba_rs::Jieba> = std::sync::OnceLock::new();
            // 默认词典会把“美国国防部”识别成一个机构词，需单独核对公共前缀
            // 内的完整地名，不能要求全称分词后第一项就是“美国”。
            for end in common
                .char_indices()
                .skip(1)
                .map(|(offset, ch)| offset + ch.len_utf8())
            {
                let candidate = &common[..end];
                if end <= prefix.len() || !ancestor_name.starts_with(candidate) {
                    continue;
                }
                let tags = PLACES
                    .get_or_init(jieba_rs::Jieba::new)
                    .tag(candidate, false);
                if tags.len() == 1 && tags[0].tag == "ns" {
                    prefix = candidate.to_string();
                }
            }
            let abbr = self.abbr(&ancestor);
            // 上级全称不一定包含在下级名称中。维护的简称能确认中间层级被省略后的
            // 机关边界：“美国联合秘书处…”对应“美国联合参谋部联合秘书处”。
            if !abbr.is_empty() {
                for (offset, _) in common.match_indices(&abbr) {
                    let end = offset + abbr.len();
                    if end > prefix.len()
                        && Self::can_omit_prefix(left_name, &common[..end])
                        && Self::can_omit_prefix(right_name, &common[..end])
                    {
                        prefix = common[..end].to_string();
                    }
                }
            }
            // 最近共同上级负责分组，前缀边界可由更高一级确认。例如助理部长办公室
            // 的名称不含政策次长办公室，但完整含有更上级“美国国防部”。
            for upper in self.ancestor_keys(left) {
                if right_ancestors.contains(&upper) {
                    let full = self.full_name_for(&upper, external);
                    if full.len() > prefix.len()
                        && common.starts_with(&full)
                        && Self::can_omit_prefix(left_name, &full)
                        && Self::can_omit_prefix(right_name, &full)
                    {
                        prefix = full;
                    }
                }
            }
            // 允许“甲市人民政府”下的“甲市教育局、财政局”；不删一个碰巧相同的汉字。
            if (prefix.chars().count() >= 2 || prefix == ancestor_name)
                && !prefix.is_empty()
                && prefix != left_name
                && prefix != right_name
            {
                return Some((ancestor, prefix));
            }
        }
        None
    }

    /// “国防部”不能从“国防部长”里截走，否则后项会变成“长办公室”。
    /// 同样保护处置、部队等跨越机关后缀的词语。
    fn can_omit_prefix(name: &str, prefix: &str) -> bool {
        let Some(short) = name.strip_prefix(prefix).filter(|short| !short.is_empty()) else {
            return false;
        };
        !matches!(
            (prefix.chars().last(), short.chars().next()),
            (Some('部'), Some('长' | '队'))
                | (Some('厅'), Some('长'))
                | (Some('局'), Some('长' | '势'))
                | (Some('处'), Some('长' | '置'))
                | (Some('科'), Some('长'))
                | (Some('室'), Some('主'))
        )
    }

    /// 外部全称按本单位维护，只提示选中单位自身缺失的名称，不要求上级也维护。
    pub fn missing_external_names(&self, keys: &[String]) -> Vec<String> {
        let mut missing = Vec::new();
        for key in keys {
            if let Some(entry) = self.find(key)
                && entry.external_name.trim().is_empty()
            {
                let name = entry.canonical.trim().to_string();
                if !missing.contains(&name) {
                    missing.push(name);
                }
            }
        }
        missing
    }

    /// 返回属于指定单位的人员（姓名、电话）对，用于“人随事走”过滤。
    pub fn people_of(&self, unit: &str) -> Vec<(String, String)> {
        if let Some(index) = self.index {
            let Some(selected) = index.resolve_index(VocabularyCategory::Unit, unit) else {
                return Vec::new();
            };
            return self.people_of_index(index, selected);
        }
        let Some(selected) = self.find(unit) else {
            return Vec::new();
        };
        let selected_key = selected.key();
        self.vocab
            .iter()
            .filter(|e| e.category == VocabularyCategory::Person)
            .filter(|person| {
                self.parent_of(person)
                    .is_some_and(|owner| owner.key() == selected_key)
            })
            .map(|person| {
                let contact = crate::platform::doc::contact_of(person);
                (person.key(), contact.preferred_office_first().to_string())
            })
            .collect()
    }

    fn people_of_index(&self, index: &VocabularyIndex, selected: usize) -> Vec<(String, String)> {
        self.vocab
            .iter()
            .enumerate()
            .filter(|(position, entry)| {
                entry.category == VocabularyCategory::Person
                    && index.parent_index(*position) == Some(selected)
            })
            .map(|(_, person)| {
                let contact = crate::platform::doc::contact_of(person);
                (person.key(), contact.preferred_office_first().to_string())
            })
            .collect()
    }

    /// 某个接收单位的收件人：优先取表单登记的收件人；没登记时，该单位在标准词库
    /// 里只登记了一个人就用他（连同绑定的电话）。有多个或一个都没有就留空，
    /// 由人在《传发任务单》上手写——程序不替人挑收件人。
    pub(crate) fn receiver_contact(
        &self,
        profile: &crate::models::TemplateProfile,
        unit: &str,
    ) -> Option<(String, String)> {
        if let Some(contact) = crate::models::receiving_contact_of(profile, unit) {
            let name = contact.name.trim();
            if !name.is_empty() {
                return Some((name.to_string(), contact.phone.trim().to_string()));
            }
        }
        let people = self.responsible_people_of(unit);
        if people.len() == 1 {
            return Some(people[0].clone());
        }
        None
    }

    /// 返回可在指定单位公函版记中担任联系人的人员。
    ///
    /// 直属人员始终可选；勾选“承办上级单位”的人员，还可在其所属单位的任一级
    /// 上级单位中被选中。该权限只用于公函版记，不影响白头件呈报领导过滤。
    pub fn responsible_people_of(&self, unit: &str) -> Vec<(String, String)> {
        if let Some(index) = self.index {
            let Some(selected) = index.resolve_index(VocabularyCategory::Unit, unit) else {
                return Vec::new();
            };
            return self
                .vocab
                .iter()
                .enumerate()
                .filter(|(position, entry)| {
                    if entry.category != VocabularyCategory::Person {
                        return false;
                    }
                    let mut current = index.parent_index(*position);
                    for _ in 0..=MAX_DEPTH {
                        let Some(owner) = current else {
                            return false;
                        };
                        if owner == selected {
                            return true;
                        }
                        if !entry.can_handle_parent_unit {
                            return false;
                        }
                        current = index.parent_index(owner);
                    }
                    false
                })
                .map(|(_, person)| {
                    let contact = crate::platform::doc::contact_of(person);
                    (person.key(), contact.preferred_office_first().to_string())
                })
                .collect();
        }
        let Some(selected) = self.find(unit) else {
            return Vec::new();
        };
        let selected_key = selected.key();
        self.vocab
            .iter()
            .filter(|e| e.category == VocabularyCategory::Person)
            .filter(|person| {
                let mut current = self.parent_of(person);
                for _ in 0..=MAX_DEPTH {
                    let Some(owner) = current else {
                        return false;
                    };
                    if owner.key() == selected_key {
                        return true;
                    }
                    if !person.can_handle_parent_unit {
                        return false;
                    }
                    current = self.parent_of(owner);
                }
                false
            })
            .map(|person| {
                let contact = crate::platform::doc::contact_of(person);
                (person.key(), contact.preferred_office_first().to_string())
            })
            .collect()
    }

    /// 白头件呈报领导候选：落款单位及其各级上级单位的直属人员（去重）。
    /// 沿 `parent` 链逐级收集，与 `responsible_people_of` 的“承办上级单位”
    /// 授权方向不同——这里直接列出上级单位的领导，不受个人勾选影响。
    pub fn leaders_of(&self, unit: &str) -> Vec<(String, String)> {
        let mut result = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut visited = std::collections::HashSet::new();
        if let Some(index) = self.index {
            let mut visited_indices = std::collections::HashSet::new();
            let mut current = index.resolve_index(VocabularyCategory::Unit, unit);
            for _ in 0..=MAX_DEPTH {
                let Some(owner) = current else {
                    break;
                };
                if !visited_indices.insert(owner) {
                    break;
                }
                for person in self.people_of_index(index, owner) {
                    if seen.insert(person.0.clone()) {
                        result.push(person);
                    }
                }
                current = index.parent_index(owner);
            }
            return result;
        }
        let mut current = self.find(unit);
        for _ in 0..=MAX_DEPTH {
            let Some(owner) = current else {
                break;
            };
            if !visited.insert(owner.key()) {
                break;
            }
            for person in self.people_of(&owner.key()) {
                if seen.insert(person.0.clone()) {
                    result.push(person);
                }
            }
            current = self.parent_of(owner);
        }
        result
    }

    /// 白头件呈报领导称谓：按词库中的人员顺序，把相同职务合并为一组。
    /// 每人只取姓名首字作为姓；同职务用顿号，不同职务用逗号，职务放在本组末尾。
    /// 词库外的手填值或未维护职务的人员保持原样，并以顿号连接。
    pub fn reporting_leaders(&self, selected: &str) -> String {
        let selected = crate::models::split_units(selected);
        if selected.is_empty() {
            return String::new();
        }

        let selected_keys: std::collections::HashSet<String> = selected
            .iter()
            .filter_map(|key| self.find_person(key).map(|entry| entry.key()))
            .collect();
        let mut ordered = self
            .vocab
            .iter()
            .filter(|entry| {
                entry.category == VocabularyCategory::Person && selected_keys.contains(&entry.key())
            })
            .collect::<Vec<_>>();
        // 旧配置中的词库外值保持勾选/手填时的相对顺序，并排在已编码人员之后。
        let unknown = selected
            .iter()
            .filter(|name| self.find_person(name).is_none())
            .cloned()
            .collect::<Vec<_>>();

        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for entry in ordered.drain(..) {
            let label = self.person_name(&entry.key());
            let name = label.as_str();
            let position = if label != entry.canonical {
                ""
            } else {
                entry.position.trim()
            };
            if position.is_empty() {
                match groups.iter_mut().find(|(title, _)| title.is_empty()) {
                    Some((_, names)) => names.push(name.to_string()),
                    None => groups.push((String::new(), vec![name.to_string()])),
                }
                continue;
            }
            let surname = if self
                .vocab
                .iter()
                .filter(|p| {
                    p.category == VocabularyCategory::Person
                        && selected_keys.contains(&p.key())
                        && person_surname(&p.canonical) == person_surname(&entry.canonical)
                })
                .count()
                > 1
            {
                name.to_string()
            } else {
                person_surname(name)
            };
            match groups.iter_mut().find(|(title, _)| title == position) {
                Some((_, names)) => names.push(surname),
                None => groups.push((position.to_string(), vec![surname])),
            }
        }
        for name in unknown {
            let name = identity::label(&[], &name);
            match groups.iter_mut().find(|(title, _)| title.is_empty()) {
                Some((_, names)) => names.push(name),
                None => groups.push((String::new(), vec![name])),
            }
        }

        groups
            .into_iter()
            .map(|(position, names)| format!("{}{position}", names.join("、")))
            .collect::<Vec<_>>()
            .join("，")
    }

    /// 单位绑定的发函代字。处室通常不自编代字，用的是所在机关的代字，
    /// 因此本级没有绑定时逐级向上找；整棵链都没有绑定才返回空串。
    pub fn department_code_of(&self, key: &str) -> String {
        self.department_code_of_kind(key, CodeKind::Letter)
    }

    /// 红头呈批件使用的代字，沿单位层级继承，与发函代字分别维护。
    pub fn approval_department_code_of(&self, key: &str) -> String {
        self.department_code_of_kind(key, CodeKind::Approval)
    }

    /// 会议纪要使用的代字；单位没有就返回空串，编号保持「〔2026〕3号」。
    pub fn minutes_department_code_of(&self, key: &str) -> String {
        self.department_code_of_kind(key, CodeKind::Minutes)
    }

    fn department_code_of_kind(&self, key: &str, kind: CodeKind) -> String {
        let mut current = self.find(key);
        for _ in 0..MAX_DEPTH {
            let Some(entry) = current else {
                return String::new();
            };
            let code = match kind {
                CodeKind::Letter => entry.department_code.trim(),
                CodeKind::Approval => entry.approval_department_code.trim(),
                CodeKind::Minutes => entry.minutes_department_code.trim(),
            };
            if !code.is_empty() {
                return code.to_string();
            }
            current = self.parent_of(entry);
        }
        String::new()
    }

    /// 指定单位是否配置为代章单位。代章是单位自身属性，不随上级单位继承。
    pub fn seals_on_behalf(&self, key: &str) -> bool {
        self.find(key).is_some_and(|entry| entry.seal_on_behalf)
    }
}

/// 常见复姓保留两个字，其余姓名取首字。
fn person_surname(name: &str) -> String {
    const COMPOUND_SURNAMES: &[&str] = &[
        "欧阳", "司马", "上官", "诸葛", "东方", "皇甫", "尉迟", "公孙", "慕容", "令狐", "宇文",
        "长孙", "司徒", "司空", "夏侯", "独孤", "南宫", "万俟", "闻人", "赫连", "澹台", "濮阳",
        "淳于", "单于", "申屠", "轩辕", "钟离", "端木", "百里", "呼延",
    ];
    let name = name.trim();
    COMPOUND_SURNAMES
        .iter()
        .find(|surname| name.starts_with(**surname))
        .map(|surname| (*surname).to_string())
        .or_else(|| name.chars().next().map(|ch| ch.to_string()))
        .unwrap_or_default()
}

/// 落款单位分散对齐到 5 字宽的每处字距（单位：em）。
///
/// 显示文本少于 5 个字时返回字间距，使总宽正好为 5 个字：
/// 3 字 → 每处 1em、4 字 → 每处 1/3em、2 字 → 每处 3em。
/// 5 字及以上、或只有 1 个字无法均匀分散时返回 `None`，按自然宽度排版。
pub fn spread_gap(text: &str) -> Option<f32> {
    let count = text.chars().count();
    if count >= 5 || count <= 1 {
        return None;
    }
    Some((5 - count) as f32 / (count - 1) as f32)
}

#[cfg(test)]
#[path = "units/prefix_tests.rs"]
mod prefix_tests;

/// 给缺码单位补号时跳过已占用编码，不因排序位置而覆盖另一个节点。
fn fresh_code(
    slots: &[Option<VocabularyEntry>],
    output: &[VocabularyEntry],
    parent: &str,
    preferred: &str,
) -> String {
    let occupied = |code: &str| {
        slots
            .iter()
            .filter_map(Option::as_ref)
            .chain(output.iter())
            .any(|e| e.category == VocabularyCategory::Unit && e.code == code)
    };
    if !preferred.is_empty() && !occupied(preferred) {
        return preferred.into();
    }
    let mut number = if parent.is_empty() { 0 } else { 1 };
    loop {
        let code = format!("{parent}{number:02}");
        if !occupied(&code) {
            return code;
        }
        number += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::models::VocabularyEntry;

    fn vocab() -> Vec<VocabularyEntry> {
        vec![
            VocabularyEntry {
                canonical: "中央网信办".into(),
                abbr: "网信办".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "中央网信办新闻舆论处".into(),
                parent: "中央网信办".into(),
                abbr: "新舆处".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "中央网信办信访接待处".into(),
                parent: "中央网信办".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "中央宣传部".into(),
                abbr: "中宣部".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "中央宣传部网络信息处".into(),
                parent: "中央宣传部".into(),
                abbr: "网信处".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "张三".into(),
                category: VocabularyCategory::Person,
                unit: "中央网信办新闻舆论处".into(),
                phone: "010-1".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "李四".into(),
                category: VocabularyCategory::Person,
                unit: "中央网信办信访接待处".into(),
                phone: "010-2".into(),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn full_names_and_prefix_omission_follow_hierarchy_and_order() {
        let mut v = vec![
            VocabularyEntry {
                code: "00".into(),
                canonical: "甲市人民政府".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "0001".into(),
                parent: "00".into(),
                canonical: "甲市教育局".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "0002".into(),
                parent: "00".into(),
                canonical: "甲市财政局".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "01".into(),
                canonical: "乙市人民政府".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "0101".into(),
                parent: "01".into(),
                canonical: "乙市财政局".into(),
                ..Default::default()
            },
        ];
        let display = UnitDisplay::new(&v);
        assert_eq!(display.full_name("0001"), "甲市教育局");
        assert_eq!(
            display.join_hierarchical(&["0001".into(), "0002".into()]),
            "甲市教育局、财政局"
        );
        assert_eq!(
            display.join_hierarchical(&["0001".into(), "01".into(), "0002".into()]),
            "甲市教育局、乙市人民政府、甲市财政局"
        );
        assert_eq!(
            display.join_hierarchical(&["00".into(), "0001".into()]),
            "甲市人民政府、甲市教育局"
        );
        assert_eq!(
            display.join_hierarchical(&["0001".into(), "0002".into(), "0101".into()]),
            "甲市教育局、财政局，乙市财政局"
        );
        assert_eq!(
            display.join_hierarchical(&["0001".into(), "甲市教育局".into(), "0002".into()]),
            "甲市教育局、财政局"
        );
        // 没有共同上级时，即使文本前缀相同也不能缩写。
        v[2].parent.clear();
        assert_eq!(
            UnitDisplay::new(&v).join_hierarchical(&["0001".into(), "0002".into()]),
            "甲市教育局、甲市财政局"
        );
        // 本级外部名称独立维护，不从上级外部名称拼出。
        v[1].external_name = "甲市教育委员会".into();
        assert_eq!(
            UnitDisplay::new(&v).full_name_for("0001", true),
            "甲市教育委员会"
        );
        v[1].canonical = "甲市人民医院".into();
        v[2].canonical = "甲市人民检察院".into();
        v[2].parent = "00".into();
        assert_eq!(
            UnitDisplay::new(&v).join_hierarchical(&["0001".into(), "0002".into()]),
            "甲市人民医院、人民检察院"
        );
    }

    #[test]
    fn full_name_uses_independent_canonical() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        assert_eq!(
            display.full_name("中央网信办新闻舆论处"),
            "中央网信办新闻舆论处"
        );
        assert_eq!(display.full_name("中央网信办"), "中央网信办");
        assert_eq!(
            display.full_name("中央宣传部网络信息处"),
            "中央宣传部网络信息处"
        );
        assert_eq!(display.full_name("不在词库的单位"), "不在词库的单位");
    }

    #[test]
    fn external_full_names_fall_back_to_own_canonical() {
        let mut v = vocab();
        v[0].external_name = "国家互联网信息办公室".into();
        v[1].external_name = "国家互联网信息办公室新闻传播管理处".into();
        let display = UnitDisplay::new(&v);
        assert_eq!(
            display.full_name_for("中央网信办新闻舆论处", true),
            "国家互联网信息办公室新闻传播管理处"
        );
        // 本级未维护外部名称时回退自己的规范全称。
        assert_eq!(
            display.full_name_for("中央网信办信访接待处", true),
            "中央网信办信访接待处"
        );
        assert_eq!(display.abbr("中央网信办新闻舆论处"), "新舆处");
        assert_eq!(
            display.missing_external_names(&["中央网信办信访接待处".into()]),
            ["中央网信办信访接待处"]
        );
    }

    #[test]
    fn abbr_falls_back_to_canonical() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        assert_eq!(display.abbr("中央网信办新闻舆论处"), "新舆处");
        assert_eq!(display.abbr("中央网信办信访接待处"), "中央网信办信访接待处");
        assert_eq!(display.abbr("中央宣传部"), "中宣部");
    }

    #[test]
    fn abbr_spaced_adds_spaces_below_five_chars() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        // 简称“中宣部”3 字，逐字加半角空格。
        assert_eq!(display.abbr_spaced("中央宣传部"), "中 宣 部");
        // 无简称且满 5 字的单位不插空格。
        assert_eq!(
            display.abbr_spaced("中央网信办信访接待处"),
            "中央网信办信访接待处"
        );
    }

    #[test]
    fn spread_gap_scales_short_texts_to_five_characters() {
        // 2 字 → 每处 3em、3 字 → 每处 1em、4 字 → 每处 1/3em。
        assert_eq!(spread_gap("星教"), Some(3.0));
        assert_eq!(spread_gap("网信办"), Some(1.0));
        assert_eq!(spread_gap("某某某处"), Some(0.33333334));
        // 5 字及以上、或单字无法均匀分散，按自然宽度。
        assert_eq!(spread_gap("处"), None);
        assert_eq!(spread_gap("星海省教育厅"), None);
    }

    #[test]
    fn signature_name_switches_between_full_and_abbr() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        assert_eq!(
            display.signature_name("中央网信办新闻舆论处", false),
            "中央网信办新闻舆论处"
        );
        assert_eq!(
            display.signature_name("中央网信办新闻舆论处", true),
            "新舆处"
        );
        // 未维护简称的单位回落规范名称。
        assert_eq!(
            display.signature_name("中央网信办信访接待处", true),
            "中央网信办信访接待处"
        );
    }

    #[test]
    fn white_paper_signature_units_apply_abbr_and_fallback() {
        use crate::models::DraftInput;
        let v = vocab();
        let display = UnitDisplay::new(&v);
        let mut input = DraftInput {
            kind: crate::models::TemplateKind::WhitePaper,
            ..Default::default()
        };
        input.profile.signing_unit = "中央宣传部、中央宣传部网络信息处".into();
        assert_eq!(
            display.white_paper_signature_units(&input),
            ["中央宣传部", "中央宣传部网络信息处"]
        );
        input.profile.use_short_name_for_signature = true;
        assert_eq!(
            display.white_paper_signature_units(&input),
            ["中宣部", "网信处"]
        );
        // 落款单位留空时回落发文单位（简称开关不影响回落单位）。
        input.profile.use_short_name_for_signature = false;
        input.profile.signing_unit.clear();
        input.profile.issuing_unit = "中央网信办新闻舆论处".into();
        assert_eq!(
            display.white_paper_signature_units(&input),
            ["中央网信办新闻舆论处"]
        );
    }

    #[test]
    fn leaders_of_collects_unit_and_all_superiors() {
        let v = vec![
            VocabularyEntry {
                canonical: "省教育厅".into(),
                code: "00".into(),
                abbr: "省教厅".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "教师工作处".into(),
                code: "0001".into(),
                parent: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "王庭".into(),
                category: VocabularyCategory::Person,
                unit: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "李强".into(),
                category: VocabularyCategory::Person,
                unit: "0001".into(),
                ..Default::default()
            },
        ];
        let display = UnitDisplay::new(&v);
        let names = display
            .leaders_of("教师工作处")
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["李强", "王庭"], "应先列直属、再沿上级链逐级列出");
        // 顶层单位只有直属人员，不再向上。
        assert_eq!(
            display
                .leaders_of("省教育厅")
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>(),
            ["王庭"]
        );
    }

    #[test]
    fn same_parent_children_join_with_ton() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        let selected = vec![
            "中央网信办新闻舆论处".to_string(),
            "中央网信办信访接待处".to_string(),
        ];
        assert_eq!(
            display.join_hierarchical(&selected),
            "中央网信办新闻舆论处、信访接待处"
        );
    }

    #[test]
    fn different_parents_join_with_comma() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        let selected = vec![
            "中央网信办新闻舆论处".to_string(),
            "中央网信办信访接待处".to_string(),
            "中央宣传部网络信息处".to_string(),
        ];
        assert_eq!(
            display.join_hierarchical(&selected),
            "中央网信办新闻舆论处、信访接待处，中央宣传部网络信息处"
        );
    }

    #[test]
    fn ordinary_units_use_ideographic_comma() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        let selected = vec!["中央网信办".to_string(), "中央宣传部网络信息处".to_string()];
        assert_eq!(
            display.join_hierarchical(&selected),
            "中央网信办、中央宣传部网络信息处"
        );
    }

    #[test]
    fn compound_child_group_uses_comma_between_issuing_units() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        let selected = vec![
            "中央网信办新闻舆论处".to_string(),
            "中央网信办信访接待处".to_string(),
            "中央宣传部".to_string(),
        ];
        assert_eq!(
            display.join_hierarchical(&selected),
            "中央网信办新闻舆论处、信访接待处，中央宣传部"
        );
    }

    #[test]
    fn people_are_filtered_by_their_unit() {
        let v = vocab();
        let display = UnitDisplay::new(&v);
        assert_eq!(
            display.people_of("中央网信办新闻舆论处"),
            vec![("张三".to_string(), "010-1".to_string())]
        );
        assert!(display.people_of("不存在").is_empty());
    }

    #[test]
    fn authorized_people_can_handle_parent_units_in_records() {
        let mut v = vocab();
        let zhang = v
            .iter_mut()
            .find(|entry| entry.canonical == "张三")
            .unwrap();
        zhang.can_handle_parent_unit = true;
        let display = UnitDisplay::new(&v);

        assert_eq!(
            display.responsible_people_of("中央网信办新闻舆论处"),
            vec![("张三".to_string(), "010-1".to_string())]
        );
        assert_eq!(
            display.responsible_people_of("中央网信办"),
            vec![("张三".to_string(), "010-1".to_string())]
        );
        assert!(display.responsible_people_of("中央宣传部").is_empty());
        // 原有直属人员过滤保持不变，供白头件呈报领导使用。
        assert!(display.people_of("中央网信办").is_empty());
    }

    #[test]
    fn normalize_orders_depth_first_and_numbers_the_tree() {
        let mut list = vocab();
        normalize(&mut list);
        let order = list
            .iter()
            .map(|entry| format!("{}{}", entry.code, entry.canonical))
            .collect::<Vec<_>>();
        assert_eq!(
            order,
            [
                "00中央网信办",
                "0001中央网信办新闻舆论处",
                "01张三",
                "0002中央网信办信访接待处",
                "01李四",
                "01中央宣传部",
                "0101中央宣传部网络信息处",
            ]
        );
        // 层级编码按字典序排列即得到树形顺序。
        let mut codes = list
            .iter()
            .filter(|entry| entry.category == VocabularyCategory::Unit)
            .map(|entry| entry.code.clone())
            .collect::<Vec<_>>();
        let sorted = {
            let mut copy = codes.clone();
            copy.sort();
            copy
        };
        codes.dedup();
        assert_eq!(codes, sorted);
    }

    #[test]
    fn people_are_numbered_within_each_unit_and_leader_titles_are_grouped() {
        let mut list = vec![
            VocabularyEntry {
                canonical: "办公室".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Person,
                canonical: "王庭".into(),
                position: "主任".into(),
                unit: "办公室".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Person,
                canonical: "文强".into(),
                position: "副主任".into(),
                unit: "办公室".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Person,
                canonical: "夏天".into(),
                position: "副主任".into(),
                unit: "办公室".into(),
                ..Default::default()
            },
        ];
        normalize(&mut list);
        let people = list
            .iter()
            .filter(|entry| entry.category == VocabularyCategory::Person)
            .map(|entry| (entry.code.as_str(), entry.canonical.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(people, [("01", "王庭"), ("02", "文强"), ("03", "夏天")]);

        // 勾选顺序不影响结果；按人员编码排序，再按职务归组。
        let display = UnitDisplay::new(&list);
        assert_eq!(
            display.reporting_leaders("文强、王庭、夏天"),
            "王主任，文、夏副主任"
        );
        assert_eq!(person_surname("欧阳明"), "欧阳");
    }

    #[test]
    fn normalize_keeps_orphans_and_breaks_cycles() {
        let mut list = vec![
            VocabularyEntry {
                canonical: "甲".into(),
                parent: "乙".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "乙".into(),
                parent: "甲".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "丙处".into(),
                parent: "查无此单位".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "无归属的人".into(),
                category: VocabularyCategory::Person,
                ..Default::default()
            },
        ];
        normalize(&mut list);
        assert_eq!(list.len(), 4);
        // 上级查不到的单位按顶层处理，成环的两个单位也都保留下来。
        assert!(list.iter().all(|entry| entry.id != 0));
        assert_eq!(list.last().unwrap().canonical, "无归属的人");
        assert!(list.last().unwrap().code.is_empty());
    }

    #[test]
    fn parents_are_rebuilt_from_hierarchy_codes() {
        let mut list = vec![
            VocabularyEntry {
                canonical: "中央网信办".into(),
                code: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "中央网信办新闻舆论处".into(),
                code: "0001".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "舆情组".into(),
                code: "000101".into(),
                ..Default::default()
            },
        ];
        rebuild_parents_from_codes(&mut list);
        assert_eq!(list[0].parent, "");
        assert_eq!(list[1].parent, "00");
        assert_eq!(list[2].parent, "0001");
    }

    #[test]
    fn duplicate_names_in_deep_branches_are_linked_by_code() {
        let mut list = vec![
            VocabularyEntry {
                code: "00".into(),
                canonical: "甲厅".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "0001".into(),
                canonical: "办公室".into(),
                parent: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "000101".into(),
                canonical: "综合科".into(),
                parent: "0001".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "01".into(),
                canonical: "乙厅".into(),
                ..Default::default()
            },
            VocabularyEntry {
                code: "0101".into(),
                canonical: "办公室".into(),
                parent: "01".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Person,
                code: "01".into(),
                canonical: "张三".into(),
                unit: "0101".into(),
                ..Default::default()
            },
        ];
        normalize(&mut list);
        let display = UnitDisplay::new(&list);
        assert_eq!(display.full_name("000101"), "综合科");
        assert_eq!(display.full_name("0101"), "乙厅办公室");
        assert_eq!(display.person_name(&display.people_of("0101")[0].0), "张三");
        let depths = list
            .iter()
            .filter(|entry| entry.category == VocabularyCategory::Unit)
            .map(|entry| entry.code.len() / CODE_WIDTH - 1)
            .collect::<Vec<_>>();
        assert_eq!(depths, [0, 1, 2, 0, 1]);
    }

    #[test]
    fn subtree_collects_descendants_and_their_people() {
        let mut list = vocab();
        normalize(&mut list);
        let index = list
            .iter()
            .position(|entry| entry.canonical == "中央网信办")
            .unwrap();
        let names = subtree_indices(&list, index)
            .into_iter()
            .map(|index| list[index].canonical.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "中央网信办",
                "中央网信办新闻舆论处",
                "张三",
                "中央网信办信访接待处",
                "李四"
            ]
        );
    }

    #[test]
    fn department_codes_are_collected_from_units() {
        let mut list = vocab();
        list[0].department_code = "网信函".into();
        list[3].department_code = "宣函".into();
        assert_eq!(department_codes(&list), ["网信函", "宣函"]);
    }

    #[test]
    fn approval_and_letter_codes_are_independent() {
        let mut list = vocab();
        list[0].department_code = "网信函".into();
        list[0].approval_department_code = "网信呈".into();
        list[1].approval_department_code = "新舆呈".into();
        assert_eq!(department_codes(&list), ["网信函"]);
        assert_eq!(approval_department_codes(&list), ["网信呈", "新舆呈"]);
        let display = UnitDisplay::new(&list);
        assert_eq!(display.department_code_of("中央网信办新闻舆论处"), "网信函");
        assert_eq!(
            display.approval_department_code_of("中央网信办新闻舆论处"),
            "新舆呈"
        );
        assert_eq!(display.approval_department_code_of("中央网信办"), "网信呈");
    }

    #[test]
    fn department_code_falls_back_to_the_parent_unit() {
        let mut list = vocab();
        list[0].department_code = "X政函".into();
        let display = UnitDisplay::new(&list);
        assert_eq!(display.department_code_of("中央网信办"), "X政函");
        // 处室不自编代字，沿用所在机关的。
        assert_eq!(display.department_code_of("中央网信办新闻舆论处"), "X政函");
        // 本级绑定的优先于上级。
        list[1].department_code = "新舆函".into();
        let display = UnitDisplay::new(&list);
        assert_eq!(display.department_code_of("中央网信办新闻舆论处"), "新舆函");
        // 整条链都没有绑定，或单位不在词库中，返回空串。
        assert_eq!(display.department_code_of("中央宣传部网络信息处"), "");
        assert_eq!(display.department_code_of("查无此单位"), "");
    }

    /// 用户填的层级编码即事实：导入或重排后字面值不被覆盖；同级显示顺序
    /// 由 sort_order 决定，旧数据则沿用原有 Vec 顺序。
    /// 新规则允许编码是任意 `^[A-Za-z0-9._\-]+$` 字符，旧版的两位进制数字只是惯例。
    #[test]
    fn normalize_preserves_user_provided_codes() {
        let mut list = vec![
            VocabularyEntry {
                canonical: "中央网信办".into(),
                code: "XHQ".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "中央网信办新闻舆论处".into(),
                code: "XHQ-01".into(),
                parent: "XHQ".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "网信处".into(),
                code: "XHQ.02".into(),
                parent: "XHQ".into(),
                ..Default::default()
            },
        ];
        normalize(&mut list);
        let pair = list
            .iter()
            .filter(|e| e.category == VocabularyCategory::Unit)
            .map(|e| (e.code.clone(), e.canonical.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            pair,
            [
                ("XHQ".into(), "中央网信办".into()),
                ("XHQ-01".into(), "中央网信办新闻舆论处".into()),
                ("XHQ.02".into(), "网信处".into()),
            ]
        );
        // 父子关系仍然按编码前缀还原。
        let parent_of = |code: &str| {
            list.iter()
                .find(|e| e.category == VocabularyCategory::Unit && e.code == code)
                .map(|e| e.parent.clone())
        };
        assert_eq!(parent_of("XHQ-01"), Some("XHQ".into()));
        assert_eq!(parent_of("XHQ.02"), Some("XHQ".into()));
    }

    /// 用户填的编码与"未填而自动补"的编码能在同一棵树里共存。
    #[test]
    fn normalize_mixes_user_and_generated_codes() {
        let mut list = vec![
            VocabularyEntry {
                canonical: "顶层甲".into(),
                code: "A1".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "自动补的处".into(),
                parent: "顶层甲".into(),
                ..Default::default()
            },
            VocabularyEntry {
                canonical: "顶层乙".into(),
                code: "B2".into(),
                ..Default::default()
            },
        ];
        normalize(&mut list);
        let order = list
            .iter()
            .filter(|e| e.category == VocabularyCategory::Unit)
            .map(|e| format!("{}-{}", e.code, e.canonical))
            .collect::<Vec<_>>();
        // 用户填的保留字面；未填的按位置生成。
        assert_eq!(order, ["A1-顶层甲", "A101-自动补的处", "B2-顶层乙"]);
    }

    #[test]
    fn legacy_entries_receive_stable_sibling_orders() {
        let mut list = vec![
            VocabularyEntry {
                id: 1,
                canonical: "根单位".into(),
                code: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 2,
                canonical: "甲处".into(),
                code: "0001".into(),
                parent: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 3,
                canonical: "乙处".into(),
                code: "0002".into(),
                parent: "00".into(),
                ..Default::default()
            },
        ];
        normalize(&mut list);
        let children = child_units(&list, "00")
            .into_iter()
            .map(|index| (list[index].canonical.clone(), list[index].sort_order))
            .collect::<Vec<_>>();
        assert_eq!(children, [("甲处".into(), 10), ("乙处".into(), 20)]);
    }

    #[test]
    fn placing_sibling_changes_order_without_changing_codes() {
        let mut list = vec![
            VocabularyEntry {
                id: 1,
                canonical: "根单位".into(),
                code: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 2,
                canonical: "甲处".into(),
                code: "0001".into(),
                parent: "00".into(),
                sort_order: 10,
                ..Default::default()
            },
            VocabularyEntry {
                id: 3,
                canonical: "乙处".into(),
                code: "0002".into(),
                parent: "00".into(),
                sort_order: 20,
                ..Default::default()
            },
            VocabularyEntry {
                id: 4,
                canonical: "丙处".into(),
                code: "0003".into(),
                parent: "00".into(),
                sort_order: 30,
                ..Default::default()
            },
        ];
        normalize(&mut list);
        place_sibling(&mut list, 4, SiblingPosition::Before(3)).unwrap();
        let children = child_units(&list, "00")
            .into_iter()
            .map(|index| (list[index].canonical.clone(), list[index].code.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            children,
            [
                ("甲处".into(), "0001".into()),
                ("丙处".into(), "0003".into()),
                ("乙处".into(), "0002".into()),
            ]
        );
    }

    #[test]
    fn new_unit_code_is_unique_even_when_inserted_in_the_middle() {
        let list = vec![
            VocabularyEntry {
                category: VocabularyCategory::Unit,
                code: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Unit,
                code: "0001".into(),
                parent: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                category: VocabularyCategory::Unit,
                code: "0002".into(),
                parent: "00".into(),
                ..Default::default()
            },
        ];
        assert_eq!(next_unit_code(&list, "00"), "0003");
    }

    #[test]
    fn relocating_unit_rewrites_the_whole_subtree_and_person_references() {
        let mut list = vec![
            VocabularyEntry {
                id: 1,
                canonical: "甲局".into(),
                code: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 2,
                canonical: "乙局".into(),
                code: "01".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 3,
                canonical: "办公室".into(),
                code: "0001".into(),
                parent: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 4,
                canonical: "秘书科".into(),
                code: "000101".into(),
                parent: "0001".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 5,
                category: VocabularyCategory::Person,
                canonical: "王某".into(),
                unit: "000101".into(),
                ..Default::default()
            },
        ];
        normalize(&mut list);
        relocate_entry(&mut list, 3, "01", SiblingPosition::First).unwrap();

        let office = list.iter().find(|entry| entry.id == 3).unwrap();
        let section = list.iter().find(|entry| entry.id == 4).unwrap();
        let person = list.iter().find(|entry| entry.id == 5).unwrap();
        assert_eq!(office.parent, "01");
        assert_eq!(office.code, "0101");
        assert_eq!(section.parent, "0101");
        assert_eq!(section.code, "010101");
        assert_eq!(person.unit, "010101");
    }

    #[test]
    fn legacy_phone_splits_landline_to_office_and_keeps_mobile() {
        let mut list = vec![
            VocabularyEntry {
                id: 1,
                canonical: "甲单位".into(),
                code: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 2,
                category: VocabularyCategory::Person,
                canonical: "张三".into(),
                unit: "00".into(),
                phone: "010-1234".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 3,
                category: VocabularyCategory::Person,
                canonical: "李四".into(),
                unit: "00".into(),
                phone: "13812345678".into(),
                ..Default::default()
            },
        ];
        normalize(&mut list);
        let zhang = list.iter().find(|entry| entry.canonical == "张三").unwrap();
        assert_eq!(zhang.office_phone, "010-1234");
        assert_eq!(zhang.phone, "");
        let li = list.iter().find(|entry| entry.canonical == "李四").unwrap();
        assert_eq!(li.office_phone, "");
        assert_eq!(li.phone, "13812345678");
    }

    #[test]
    fn relocating_unit_rejects_its_own_descendant() {
        let mut list = vec![
            VocabularyEntry {
                id: 1,
                canonical: "根".into(),
                code: "00".into(),
                ..Default::default()
            },
            VocabularyEntry {
                id: 2,
                canonical: "下级".into(),
                code: "0001".into(),
                parent: "00".into(),
                ..Default::default()
            },
        ];
        normalize(&mut list);
        let error = relocate_entry(&mut list, 1, "0001", SiblingPosition::Last).unwrap_err();
        assert!(error.contains("自身或自己的下级"));
    }
}
