//! 中英文混排的断词工具。
//!
//! 英文单词在正文与表格中允许从中间断行并补一个连字符；普通单词按英语音节
//! 断（Knuth–Liang 模式，来自 Typst 同款的 `hypher`），字典给不出断点的长串
//! （全大写编号、网址、连续字母数字串）退回到任意位置强制断词，保证不会撑破
//! 表格列宽或版心。预览、Word 与 Typst 三端共用这里的判据。

/// 文字里是否含汉字（含扩展 A、兼容区与扩展 B 及以后）。
/// 纯西文行/表格格不做字距拉伸，避免单个长词断行后字母被撑散。
pub(crate) fn contains_han(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
        )
    })
}

/// 一个英文单词可断行的字符位置（字符下标，不是字节下标）。
///
/// 只在全是 ASCII 字母的单词上跑英语音节模式；其他字符（数字、标点、汉字）
/// 返回空，由调用方决定是否走强制断词的兜底。
pub(crate) fn syllable_breaks(word: &str) -> Vec<usize> {
    if word.chars().count() < 2 || !word.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let mut offset = 0usize;
    let mut chars = 0usize;
    let total = word.chars().count();
    let mut points = Vec::new();
    for syllable in hypher::hyphenate(word, hypher::Lang::English) {
        offset += syllable.len();
        chars += syllable.chars().count();
        if offset < word.len() && chars > 0 && chars < total {
            points.push(chars);
        }
    }
    points
}

/// 一个不可断词的长串的内部断点（字符下标）：
/// 有音节断点用音节断点；没有时在中间按固定长度均分，保证窄表格也能断开。
fn fallback_cuts(chars: usize, dictionary: &[usize]) -> Vec<usize> {
    if !dictionary.is_empty() {
        return dictionary.to_vec();
    }
    if chars < 2 {
        return Vec::new();
    }
    // 全大写编号、长数字串等没有音节断点：每 4 个字符给一个兜底断点，
    // 末段至少留 1 个字符。
    (4..chars).step_by(4).filter(|cut| *cut < chars).collect()
}

/// 给 Word 导出用的软连字符（U+00AD）：长英文词按音节预置可选连字符，没有
/// 音节断点的长串按固定间隔预置，Word 到行尾/格边时就能按连字符断开而不是
/// 把表格撑宽。短词不动，避免正文里塞满看不见的软连字符。
pub(crate) fn soft_hyphenate(text: &str) -> String {
    const MIN_WORD: usize = 8;
    const MIN_OPAQUE_TOKEN: usize = 16;
    let mut out = String::with_capacity(text.len());
    let chars = text.chars().collect::<Vec<_>>();
    let mut i = 0usize;
    while i < chars.len() {
        let start = i;
        while i < chars.len() && is_token_char(chars[i]) {
            i += 1;
        }
        if start == i {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let token = chars[start..i].iter().collect::<String>();
        let length = token.chars().count();
        let all_alpha = length >= 2 && token.chars().all(|ch| ch.is_ascii_alphabetic());
        let has_alpha = token.chars().any(|ch| ch.is_ascii_alphabetic());
        let dictionary = if all_alpha {
            syllable_breaks(&token)
        } else {
            Vec::new()
        };
        let cuts = if all_alpha && !dictionary.is_empty() {
            if length >= MIN_WORD {
                // 音节断点之间超过 4 个字时补兜底断点，窄表格里也能断开。
                let mut cuts = dictionary;
                let mut previous = 0usize;
                let mut extra = Vec::new();
                for cut in cuts.iter().copied().chain(std::iter::once(length)) {
                    let mut at = previous + 4;
                    while at < cut {
                        extra.push(at);
                        at += 4;
                    }
                    previous = cut;
                }
                cuts.extend(extra);
                cuts.sort_unstable();
                cuts.dedup();
                cuts
            } else {
                Vec::new()
            }
        } else if has_alpha && length >= MIN_OPAQUE_TOKEN {
            // 纯数字、电话号码、短编号不塞软连字符；只有长字母数字串需要兜底断词。
            fallback_cuts(length, &[])
        } else {
            Vec::new()
        };
        for (index, ch) in token.chars().enumerate() {
            if cuts.contains(&index) {
                out.push('\u{00AD}');
            }
            out.push(ch);
        }
    }
    out
}

/// 能参与软连字符切分的字符：ASCII 字母数字和常见英文连接符。
/// 汉字、全角标点不在其中，遇到即断开，避免把软连字符塞进中文词里。
fn is_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(
            ch,
            '-' | '_' | '.' | '/' | ':' | '@' | '#' | '%' | '&' | '?' | '=' | '+' | '~'
        )
}

/// 对一段连续的不可断词（字符下标 `start..end`）计算所有候选断点：
/// 先音节断点，再兜底等距断点。结果按位置升序。
pub(crate) fn word_break_candidates(token: &str) -> Vec<usize> {
    let chars = token.chars().count();
    let dictionary = syllable_breaks(token);
    let mut cuts = fallback_cuts(chars, &dictionary);
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}

/// 把一段不可断词的候选断点换成在给定宽度下的最终断点（字符下标，相对词首）。
/// `prefix_width` 给从词首到 `cut` 的宽度；`hyphen_width` 是行尾连字符宽。
pub(crate) fn choose_word_cut(
    token: &str,
    width: f32,
    hyphen_width: f32,
    mut prefix_width: impl FnMut(usize) -> f32,
) -> Option<usize> {
    let chars = token.chars().count();
    if chars < 2 {
        return None;
    }
    let mut best = None;
    for cut in word_break_candidates(token) {
        if cut == 0 || cut >= chars {
            continue;
        }
        if prefix_width(cut) + hyphen_width <= width {
            best = Some(cut);
        }
    }
    if best.is_some() {
        return best;
    }
    // 连最靠前的音节断点都放不下：逐字兜底，保证至少有一个字能排进去。
    for cut in 1..chars {
        if prefix_width(cut) + hyphen_width <= width {
            best = Some(cut);
        }
    }
    best.or(Some(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn han_detection_ignores_latin_only_text() {
        assert!(contains_han("中文"));
        assert!(contains_han("English 中文"));
        assert!(!contains_han("internationalization 2026"));
    }

    #[test]
    fn english_syllables_are_available() {
        let points = syllable_breaks("internationalization");
        assert!(points.len() >= 3, "{points:?}");
        assert!(points.iter().all(|p| *p > 0 && *p < 20));
        assert!(syllable_breaks("ABCXYZ").is_empty());
        assert!(syllable_breaks("2026").is_empty());
    }

    #[test]
    fn choose_cut_prefers_syllable_that_fits() {
        let token = "internationalization";
        let cut = choose_word_cut(token, 6.0, 0.5, |cut| cut as f32).unwrap();
        assert_eq!(cut, 5);
    }

    #[test]
    fn opaque_token_gets_fallback_cuts() {
        let token = "0123456789ABCDEFGHIJ";
        let cuts = word_break_candidates(token);
        assert!(cuts.is_empty() || cuts.iter().all(|cut| *cut > 0 && *cut < 20));
        assert_eq!(choose_word_cut(token, 3.0, 0.5, |cut| cut as f32), Some(2));
    }

    #[test]
    fn soft_hyphens_only_go_into_long_english_tokens() {
        assert_eq!(soft_hyphenate("中文 abc 123"), "中文 abc 123");
        assert_eq!(
            soft_hyphenate("010-87654321 GCB-0027"),
            "010-87654321 GCB-0027"
        );
        let out = soft_hyphenate("internationalization");
        assert!(out.contains('\u{00AD}'));
        assert_eq!(out.replace('\u{00AD}', ""), "internationalization");
        let code = soft_hyphenate("ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        assert_eq!(code.replace('\u{00AD}', ""), "ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        // 每段连续字符不超过 4 个，窄表格也一定能在软连字符处断开。
        assert!(
            code.split('\u{00AD}')
                .all(|piece| piece.chars().count() <= 4),
            "{code:?}"
        );
    }
}
