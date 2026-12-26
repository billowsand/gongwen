//! 全文检索公共类型与分词查询助手：命中（`SearchHit`/`Snippet`）、索引分词与
//! FTS5 查询拼装。稿件搜索与快速查找共用这里的分词与转义口径。

use crate::models::TemplateKind;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snippet {
    pub text: String,
    /// 命中片段在原文里的字节区间，供编辑器跳转/高亮用。
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SearchHit {
    pub manuscript_id: i64,
    pub title: String,
    pub kind: TemplateKind,
    pub doc_date: String,
    pub score: f32,
    pub snippets: Vec<Snippet>,
}

/// 索引文本：jieba 词 + 连续汉字二元组。二元组防专名被切碎后漏召回；
/// 分词器用 `lexicon::segmenter`，已挂公文词表。
pub(crate) fn index_text(title: &str, content: &str) -> String {
    tokenize(&format!("{title}\n{content}"))
}

pub(crate) fn tokenize(text: &str) -> String {
    let mut tokens = crate::lexicon::segmenter::tokenize(text)
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut run = Vec::new();
    for ch in text.chars() {
        if is_han(ch) {
            run.push(ch);
        } else {
            push_bigrams(&run, &mut tokens);
            run.clear();
        }
    }
    push_bigrams(&run, &mut tokens);
    tokens.sort();
    tokens.dedup();
    tokens.join(" ")
}

/// 查询词：沿用同一分词器；去掉空白与纯标点，最多 32 组。
pub(crate) fn query_tokens(query: &str) -> Vec<String> {
    let mut tokens = crate::lexicon::segmenter::tokenize(query)
        .split_whitespace()
        .filter(|token| token.chars().any(|ch| ch.is_alphanumeric() || is_han(ch)))
        .map(str::to_string)
        .collect::<Vec<_>>();
    tokens.truncate(32);
    tokens.dedup();
    tokens
}

/// 拼 FTS5 查询：每个词加引号、组间 AND，用户输入不会被当成运算符。
pub(crate) fn fts_query(query: &str) -> Option<String> {
    let tokens = query_tokens(query);
    if tokens.is_empty() {
        return None;
    }
    Some(
        tokens
            .iter()
            .map(|token| format!("\"{}\"", token.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND "),
    )
}

fn push_bigrams(run: &[char], out: &mut Vec<String>) {
    if run.len() < 2 {
        return;
    }
    for pair in run.windows(2) {
        out.push(pair.iter().collect());
    }
}

fn is_han(ch: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&ch)
}
