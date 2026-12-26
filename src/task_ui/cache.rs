//! 页面读到的任务数据，按 `Store::data_key` 失效。
//!
//! egui 每次鼠标移动都会重绘；不缓存时任务、候选、分类、历史每帧各查一遍，
//! 搜索还要逐任务查一次材料来源。改成代号不变就不查库，写入后下一帧整体重取。
#[cfg(feature = "ai-workbench")]
use crate::task_assistant::{CandidateRow, SourceRow};
use crate::task_assistant::{HistoryEntry, Store, Task};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Cache {
    key: Option<(u64, u64)>,
    pub tasks: Vec<Task>,
    pub categories: Vec<String>,
    #[cfg(feature = "ai-workbench")]
    pub candidates: Vec<CandidateRow>,
    #[cfg(feature = "ai-workbench")]
    pub sources: Vec<SourceRow>,
    #[cfg(feature = "ai-workbench")]
    pub auto: bool,
    hits: Option<(String, HashSet<String>)>,
    field_hits: Option<(String, HashSet<String>)>,
    owner_bind_key: Option<((u64, u64), u64)>,
    #[cfg(test)]
    pub owner_bind_calls: usize,
    history: Option<(String, Vec<HistoryEntry>, usize)>,
}

impl Cache {
    /// 代号变了才重取；读失败也记下代号，免得每帧重试同一个错误。
    pub fn refresh(&mut self, store: &Store) -> Result<(), String> {
        let key = store.data_key();
        if self.key == Some(key) {
            return Ok(());
        }
        self.key = Some(key);
        self.hits = None;
        self.field_hits = None;
        self.history = None;
        let mut errors = Vec::new();
        match store.list(true) {
            Ok(v) => self.tasks = v,
            Err(e) => errors.push(format!("读取任务失败：{e:#}")),
        }
        match store.categories() {
            Ok(v) => self.categories = v,
            Err(e) => errors.push(format!("读取分类失败：{e:#}")),
        }
        #[cfg(feature = "ai-workbench")]
        match store.candidates() {
            Ok(v) => self.candidates = v,
            Err(e) => errors.push(format!("读取待整理建议失败：{e:#}")),
        }
        #[cfg(feature = "ai-workbench")]
        match store.sources() {
            Ok(v) => self.sources = v,
            Err(e) => errors.push(format!("读取材料失败：{e:#}")),
        }
        #[cfg(feature = "ai-workbench")]
        match store.auto() {
            Ok(v) => self.auto = v,
            Err(e) => errors.push(format!("读取自动整理设置失败：{e:#}")),
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }

    /// 迁移旧负责人身份：只在库数据代号或人员身份映射变化时再跑，不每帧扫全词库和任务表。
    pub fn ensure_owners_bound(
        &mut self,
        store: &mut Store,
        vocabulary: &[crate::models::VocabularyEntry],
    ) -> anyhow::Result<()> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for entry in vocabulary.iter().filter(|e| {
            e.category == crate::models::VocabularyCategory::Person && !e.identity.is_empty()
        }) {
            (&entry.id, &entry.canonical).hash(&mut hasher);
        }
        let people_hash = hasher.finish();
        let before = store.data_key();
        if self.owner_bind_key == Some((before, people_hash)) {
            return Ok(());
        }
        #[cfg(test)]
        {
            self.owner_bind_calls += 1;
        }
        store.bind_legacy_owners(vocabulary)?;
        self.owner_bind_key = Some((store.data_key(), people_hash));
        Ok(())
    }

    /// 任务自身六个字段（名称/下一步/负责人/进展/风险/分类）命中关键词的任务 ID 集；
    /// 与材料来源 `hits` 一样随 `refresh` 的数据代号失效，查询词不变不重做小写化。
    pub fn field_hits(&mut self, tasks: &[Task], query: &str) -> &HashSet<String> {
        if self.field_hits.as_ref().is_none_or(|(q, _)| q != query) {
            let found = tasks
                .iter()
                .filter(|t| {
                    [
                        &t.name,
                        &t.next_step,
                        &t.owner_name,
                        &t.progress,
                        &t.risks,
                        &t.category,
                    ]
                    .iter()
                    .any(|s| s.to_lowercase().contains(query))
                })
                .map(|t| t.id.clone())
                .collect();
            self.field_hits = Some((query.to_owned(), found));
        }
        &self.field_hits.as_ref().expect("刚写入").1
    }

    /// 材料来源或历史说明命中关键词的任务；关键词或数据变了才重查。
    pub fn hits(&mut self, store: &Store, query: &str) -> Result<&HashSet<String>, String> {
        if self.hits.as_ref().is_none_or(|(q, _)| q != query) {
            let found = store
                .source_hits(query)
                .map_err(|e| format!("搜索材料来源失败：{e:#}"))?;
            self.hits = Some((query.to_owned(), found));
        }
        Ok(&self.hits.as_ref().expect("刚写入").1)
    }

    /// 返回（最近若干条历史, 历史总条数），与任务列表一样按数据代号失效。
    pub fn history(
        &mut self,
        store: &Store,
        task_id: &str,
    ) -> Result<(&[HistoryEntry], usize), String> {
        if self.history.as_ref().is_none_or(|(id, _, _)| id != task_id) {
            let entries = store
                .history_entries(task_id)
                .map_err(|e| format!("读取历史失败：{e:#}"))?;
            let total = store
                .history_count(task_id)
                .map_err(|e| format!("读取历史条数失败：{e:#}"))?;
            self.history = Some((task_id.to_owned(), entries, total));
        }
        let (_, entries, total) = self.history.as_ref().expect("刚写入");
        Ok((entries, *total))
    }
}
