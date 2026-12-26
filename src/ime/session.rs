//! 词表输入法的焦点、按键与上屏处理。预编辑仅画在候选窗中。
use super::{
    ImeSettings, data,
    keys::{self, Action, Key, Route},
    table::{self, Entry, Personal, Table},
};
use eframe::egui;
use std::collections::HashSet;
use std::time::{Duration, Instant};
const SHIFT_TAP_MAX: Duration = Duration::from_millis(500);
/// 普通候选条的逐码预览上限。
const PREFIX_HINT_LIMIT: usize = 18;

/// 候选窗里的一格：候选、它所在的编码与附注。
#[derive(Debug, Clone)]
pub(crate) struct Slot {
    pub text: String,
    pub sources: Vec<String>,
    pub code: String,
    pub hint: Option<Hint>,
}

/// 候选后的小字附注。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hint {
    /// 这个词还有更短的码（简码提示）。
    Shorter(String),
    /// 逐码提示：还要再打的码。
    Rest(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Preedit {
    pub text: String,
    pub caret: usize,
}
pub(super) struct Outcome {
    pub consumed: bool,
    pub commit: Option<String>,
    pub recompose: bool,
}
impl Outcome {
    const PASSTHROUGH: Self = Self {
        consumed: false,
        commit: None,
        recompose: false,
    };
    const CHANGED: Self = Self {
        consumed: true,
        commit: None,
        recompose: true,
    };
    const NAVIGATED: Self = Self {
        consumed: true,
        commit: None,
        recompose: false,
    };
    fn commit(text: String) -> Self {
        Self {
            consumed: true,
            commit: Some(text),
            recompose: true,
        }
    }
}

pub(crate) struct Ime {
    pub(super) settings: ImeSettings,
    pub(super) table: Table,
    pub(super) manager: super::manage::Manager,
    pub(super) encoder: super::encoder::Encoder,
    pub(super) add_word: super::add_word::AddWord,
    pub(super) lookup: super::lookup::Lookup,
    pub(super) page: super::page::Page,
    /// 最近几次上屏的文字，造词时取尾部的汉字。改正文的其他按键、点鼠标、换焦点都会清空。
    recent: Vec<String>,
    pub(super) storage_ok: bool,
    pub(super) load_error: Option<String>,
    pub(super) layout: Vec<Slot>,
    /// 布局前多少个是精确匹配的候选，后面是逐码提示补出来的。
    pub(super) exact: usize,
    pub(super) browser: super::browser::Browser,
    pub(super) highlight: usize,
    /// 高亮是使用者用方向键、翻页挪过去的；只有这样空格才上屏逐码提示的候选。
    highlight_moved: bool,
    pub(super) preedit: Preedit,
    pub(super) english: bool,
    pub(super) pending_commit: Option<String>,
    window_size: Option<egui::Vec2>,
    rows_width: Option<f32>,
    editable_focus: bool,
    pub(super) focus_id: Option<egui::Id>,
    exempt: HashSet<egui::Id>,
    /// 上一帧焦点控件向 egui 申报了密码用途（`IMEPurpose::Password`）。
    /// 框架级兜底：即使漏写 `ime::exempt`，密码框也不会被当成普通正文接管。
    purpose_password: bool,
    pub(super) anchor: Option<egui::Rect>,
    shift_alone: bool,
    shift_pressed_at: Instant,
    system_ime_off: bool,
    pub(super) notice: Option<String>,
    quote_open: bool,
    single_quote_open: bool,
}

impl Ime {
    pub(crate) fn new(settings: ImeSettings) -> Self {
        let mut ime = Self::bare(settings);
        match data::load_base() {
            Ok(entries) => ime.table.base = entries,
            Err(error) => ime.load_error = Some(error.to_string()),
        }
        match data::directory().map(|dir| dir.join("tables.json")) {
            Ok(path) if path.exists() => match data::load_internal_bytes(&path)
                .and_then(|bytes| Ok(serde_json::from_slice::<Personal>(&bytes)?))
            {
                Ok(personal) => ime.table.personal = personal,
                Err(error) => {
                    ime.storage_ok = false;
                    ime.load_error = Some(format!("个人词表读取失败，保留原文件：{error}"));
                }
            },
            Err(error) => {
                ime.storage_ok = false;
                ime.load_error = Some(error.to_string());
            }
            _ => {}
        }
        ime.table.rebuild();
        ime.rebuild_encoder();
        ime
    }
    pub(super) fn bare(settings: ImeSettings) -> Self {
        Self {
            settings,
            table: Table::default(),
            manager: Default::default(),
            encoder: Default::default(),
            add_word: Default::default(),
            lookup: Default::default(),
            page: Default::default(),
            recent: Vec::new(),
            storage_ok: true,
            load_error: None,
            layout: Vec::new(),
            exact: 0,
            browser: Default::default(),
            highlight: 0,
            highlight_moved: false,
            preedit: Default::default(),
            english: false,
            pending_commit: None,
            window_size: None,
            rows_width: None,
            editable_focus: false,
            focus_id: None,
            exempt: HashSet::new(),
            purpose_password: false,
            anchor: None,
            shift_alone: false,
            shift_pressed_at: Instant::now(),
            system_ime_off: false,
            notice: None,
            quote_open: false,
            single_quote_open: false,
        }
    }
    pub(crate) fn available(&self) -> bool {
        !self.table.base.is_empty()
    }

    /// 公文词表审阅只排除其他来源已提供的词，避免自己同步后把自己藏掉。
    pub(crate) fn covers_lexicon_word(&self, word: &str) -> bool {
        self.table.review_contains(word)
    }

    pub(crate) fn table_revision(&self) -> u64 {
        self.table.revision()
    }
    pub(crate) fn active(&self) -> bool {
        self.settings.enabled && self.available()
    }
    pub(crate) fn english(&self) -> bool {
        self.english
    }
    pub(crate) fn toggle_english(&mut self) {
        self.drop_composition();
        self.english = !self.english;
    }
    pub(crate) fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
    pub(crate) fn data_brief(&self) -> Option<String> {
        self.available().then(|| {
            format!(
                "基础表 {} 条 · 公文表 {} 条",
                self.table.base.len(),
                self.table.document.len()
            )
        })
    }
    pub(crate) fn apply_settings(&mut self, settings: ImeSettings) {
        if self.settings == settings {
            return;
        }
        self.settings = settings;
        self.drop_composition();
    }
    pub(super) fn window_size(&self) -> Option<egui::Vec2> {
        self.window_size
    }
    pub(super) fn remember_window(&mut self, size: egui::Vec2) {
        self.window_size = Some(size);
    }
    pub(super) fn rows_width(&self) -> Option<f32> {
        self.rows_width
    }
    pub(super) fn remember_rows_width(&mut self, width: f32) {
        self.rows_width = Some(width);
    }
    pub(super) fn forget_window(&mut self) {
        self.window_size = None;
        self.rows_width = None;
    }
    pub(crate) fn focus_exempt(&self) -> bool {
        self.purpose_password || self.focus_id.is_some_and(|id| self.exempt.contains(&id))
    }
    fn record_focus(&mut self, anchor: Option<egui::Rect>) {
        self.editable_focus = anchor.is_some();
        self.anchor = anchor;
    }
    fn composing(&self) -> bool {
        !self.preedit.text.is_empty()
    }
    fn drop_composition(&mut self) {
        self.preedit = Default::default();
        self.layout.clear();
        self.exact = 0;
        self.browser = Default::default();
        self.highlight = 0;
        self.highlight_moved = false;
        self.pending_commit = None;
        self.forget_window();
    }
    pub(super) fn refresh(&mut self, reset: bool) {
        if reset {
            self.browser = Default::default();
        }
        let code = self.preedit.text.clone();
        let exact = self.table.lookup(&code);
        self.exact = exact.len();
        self.layout = exact
            .into_iter()
            .map(|candidate| {
                // 简码提示：这个词还有更短的码就标出来，位置不在首位时带上位置。
                let hint = self
                    .settings
                    .code_hint
                    .then(|| self.table.codes_of(&candidate.text))
                    .and_then(|codes| codes.into_iter().find(|(c, ..)| c.len() < code.len()))
                    .map(|(short, position, _)| {
                        if position == 1 {
                            Hint::Shorter(short)
                        } else {
                            Hint::Shorter(format!("{short}·{position}"))
                        }
                    });
                Slot {
                    text: candidate.text,
                    sources: candidate.sources,
                    code: code.clone(),
                    hint,
                }
            })
            .collect();
        let limit = if self.browser.open {
            usize::MAX
        } else if self.settings.prefix_hint && (super::browser::MIN_CODE..4).contains(&code.len()) {
            PREFIX_HINT_LIMIT
        } else {
            0
        };
        if limit > 0 && !code.is_empty() {
            for (full, candidate) in self.table.extended(&code, limit) {
                self.layout.push(Slot {
                    hint: Some(Hint::Rest(full[code.len()..].to_string())),
                    text: candidate.text,
                    sources: candidate.sources,
                    code: full,
                });
            }
        }
        if self.browser.open {
            self.keep_characters();
        }
        let mut known = HashSet::new();
        self.layout.retain(|slot| known.insert(slot.text.clone()));
        if reset || self.highlight >= self.layout.len() {
            self.highlight = 0;
            self.highlight_moved = false;
        }
    }

    pub(crate) fn sync_lexicon(
        &mut self,
        terms: &[crate::lexicon::LexiconTerm],
    ) -> anyhow::Result<usize> {
        self.table.document = terms
            .iter()
            .filter(|term| term.state == crate::lexicon::TermState::Accepted)
            .filter_map(|term| {
                let code = term.code_with(&|word| self.suggest_codes(word)).ok()?;
                table::valid_code(&code, true).then(|| Entry {
                    code,
                    text: term.term.clone(),
                })
            })
            .collect();
        self.table.rebuild();
        self.manager.dirty = true;
        self.refresh(true);
        Ok(self.table.document.len())
    }
    /// 兼容旧短语，只迁移一次；超长编码保留在旧配置中，不加入四码输入。
    pub(crate) fn apply_phrases(&mut self, phrases: &[crate::models::ImePhrase]) {
        if self.table.personal.migrated_phrases || !self.storage_ok {
            return;
        }
        let mut personal = self.table.personal.clone();
        for phrase in phrases.iter().filter(|p| {
            p.enabled
                && table::valid_code(&p.code, false)
                && !p.text.is_empty()
                && !p.text.contains(['\r', '\n', '\t'])
        }) {
            let entry = Entry {
                code: phrase.code.clone(),
                text: phrase.text.clone(),
            };
            if !personal.entries.contains(&entry) {
                personal.entries.push(entry);
            }
        }
        personal.migrated_phrases = true;
        if let Err(error) = self.save_personal(personal, "迁移旧短语") {
            self.notice = Some(format!("旧短语迁移失败：{error}"));
        }
    }
    /// 按基础表与手动规则重建出码器。基础表或规则变了才需要。
    pub(super) fn rebuild_encoder(&mut self) {
        let custom = self
            .table
            .personal
            .rules
            .as_ref()
            .and_then(super::encoder::Rules::parse);
        self.encoder = super::encoder::Encoder::build(&self.table.base, custom.as_ref());
    }
    /// 按基础表构词规则给词组出的候选码，可能性高的在前。基础表未就绪或出不了码时为 None。
    pub(crate) fn suggest_codes(&self, word: &str) -> Option<Vec<String>> {
        if !self.available() {
            return None;
        }
        let suggestions = self.encoder.encode(word).ok()?;
        Some(suggestions.into_iter().map(|s| s.code).collect())
    }
    /// 最近上屏的尾部连续汉字，最多八个。
    pub(crate) fn recent_han(&self) -> String {
        let joined: String = self.recent.concat();
        let mut tail: Vec<char> = joined
            .chars()
            .rev()
            .take_while(|c| is_han(*c))
            .take(super::add_word::MAX_RECENT_CHARS)
            .collect();
        tail.reverse();
        tail.into_iter().collect()
    }
    pub(super) fn remember_commit(&mut self, text: &str) {
        self.recent.push(text.to_string());
        if self.recent.len() > 16 {
            self.recent.remove(0);
        }
        if self.settings.phrase_hint
            && let Some(hint) = self.phrase_hint()
        {
            self.notice = Some(hint);
        }
    }
    /// 词组提示：最近几次都是逐个单字上屏，连起来正好是表里的词，就提示它的编码。
    fn phrase_hint(&self) -> Option<String> {
        let singles: Vec<&str> = self
            .recent
            .iter()
            .rev()
            .take_while(|text| text.chars().count() == 1 && text.chars().all(is_han))
            .take(super::add_word::MAX_RECENT_CHARS)
            .map(String::as_str)
            .collect();
        (2..=singles.len()).rev().find_map(|len| {
            let word: String = singles[..len].iter().rev().copied().collect();
            let (code, position, _) = self.table.codes_of(&word).into_iter().next()?;
            Some(if position == 1 {
                format!("「{word}」可直接打 {code}")
            } else {
                format!("「{word}」可打 {code}，第 {position} 位")
            })
        })
    }
    /// 帧首：接管键盘。要在任何控件跑之前调用。
    pub(crate) fn begin_frame(&mut self, ctx: &egui::Context) {
        if !self.active() {
            return;
        }
        let focused = ctx.memory(|memory| memory.focused());
        let focus_changed = focused != self.focus_id;
        if focus_changed {
            self.focus_id = focused;
            self.drop_composition();
            self.recent.clear();
        }
        // 焦点刚换过地方的那一帧不接键盘：这时 `editable_focus` 还是上一帧的，
        // 而按键已经该归新控件了；不然回车、空格这类键会被白白吃掉。
        // 声明过不走输入法的字段（密码、接口地址）同样不接：按键原样交给文本框。
        if focus_changed || !self.editable_focus || self.focus_exempt() {
            self.drop_composition();
            return;
        }
        ctx.input_mut(|input| {
            let events = std::mem::take(&mut input.events);
            let mut routed = self.route_events(events);
            // 鼠标点选的候选：这一帧的文本框已经画完了，只能排到队首，
            // 下一帧最早落笔。注在分流之后，免得又被当成按键喂回引擎。
            if let Some(text) = self.pending_commit.take() {
                routed.insert(0, egui::Event::Text(text));
            }
            input.events = routed;
        });
    }

    /// 帧尾：记下光标矩形当候选窗锚点，并关掉系统输入法。要在所有控件跑完之后调用。
    pub(crate) fn end_frame(&mut self, ctx: &egui::Context) {
        self.purpose_password = ctx.output(|output| {
            output
                .ime
                .as_ref()
                .is_some_and(|ime| ime.purpose == egui::IMEPurpose::Password)
        });
        // 本帧控件的声明留给下一帧帧首用；不管接不接管都要取走，别越攒越多。
        self.exempt = super::exempt::take(ctx);
        if !self.active() {
            // 不接管键盘：光标矩形照旧报给系统输入法。
            self.system_ime_off = false;
            let anchor = ctx.output(|output| output.ime.map(|ime| ime.cursor_rect));
            self.record_focus(anchor);
            super::follow_cursor(ctx);
            return;
        }
        // `take` 掉就是关掉系统输入法：egui-winit 见 `output.ime` 为 `None` 会调
        // `Window::set_ime_allowed(false)`，Windows 落到 `ImmAssociateContextEx`，
        // Linux / macOS 落到各自的 text-input 协议。只影响本窗口。
        let anchor = ctx.output_mut(|output| output.ime.take().map(|ime| ime.cursor_rect));
        self.record_focus(anchor);

        if !self.system_ime_off {
            // 窗口默认是开着系统输入法的，而 winit 只在 `output.ime` 由 Some 变 None 时
            // 才会调 `set_ime_allowed`：第一帧之前得显式关一次，否则会漏进系统输入法。
            ctx.send_viewport_cmd(egui::ViewportCommand::IMEAllowed(false));
            self.system_ime_off = true;
        }
    }

    /// 走一遍本帧的事件：该吃的吃掉，该上屏的塞回去。
    fn route_events(&mut self, events: Vec<egui::Event>) -> Vec<egui::Event> {
        let mut kept = Vec::with_capacity(events.len() + 2);
        for mut event in events {
            // macOS 即使关闭系统预编辑，也可能送来已转换的中文标点。
            // 英文模式在入口统一还原，兼顾一次提交多个字符；粘贴不经过转换。
            if self.english {
                match &mut event {
                    egui::Event::Text(text) | egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                        *text = english_punctuation(text);
                    }
                    _ => {}
                }
            }
            let consumed = match &event {
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    repeat,
                    ..
                } => self.route_key(*key, *pressed, *repeat, *modifiers, &mut kept),
                // 字符走 `Text`：`Key` 事件对纯字母没有插入语义，两边都处理会插两次。
                // 按着 Shift 点鼠标、滚滚轮是扩选，不是单击 Shift
                egui::Event::PointerButton { pressed: true, .. } => {
                    self.shift_alone = false;
                    self.pointer_pressed();
                    false
                }
                egui::Event::MouseWheel { .. } => {
                    self.shift_alone = false;
                    false
                }
                // 剪切、粘贴不走 `Key` 事件（egui-winit 直接换成这两个事件），也改正文：
                // 与快捷键同样处理，组码中先把编码原样上屏。复制不动正文，不管。
                egui::Event::Cut | egui::Event::Paste(_) => {
                    self.shift_alone = false;
                    self.handle(Key::Shortcut, &mut kept)
                }
                egui::Event::Text(text) => match single_char(text) {
                    Some(c) => {
                        // 字符也要按掉「Shift 单击」：Shift、字母、Shift 这个序列里
                        // 字母走的是 `Text` 而不是 `Key`，漏了它会把打字当成切换。
                        self.shift_alone = false;
                        self.handle(Key::Char(c), &mut kept)
                    }
                    None => false,
                },
                _ => false,
            };
            if !consumed {
                kept.push(event);
            }
        }
        kept
    }

    /// 一次功能键 / 修饰键事件：判 Shift 单击，然后分流（组合键怎么分见 `Key::from_egui`）。
    fn route_key(
        &mut self,
        key: egui::Key,
        pressed: bool,
        repeat: bool,
        modifiers: egui::Modifiers,
        kept: &mut Vec<egui::Event>,
    ) -> bool {
        if !pressed {
            // Shift 按下到抬起之间没有别的键插进来、也没按太久，就是一次单击：切中英。
            if is_shift(key) && self.shift_alone {
                self.shift_alone = false;
                if self.shift_pressed_at.elapsed() <= SHIFT_TAP_MAX {
                    self.shift_tapped(kept);
                }
            }
            return false;
        }
        if is_shift(key) {
            // 按着 Ctrl / Alt 再按 Shift 是组合键的一部分，不算单击
            if !repeat && !(modifiers.ctrl || modifiers.alt || modifiers.command) {
                self.shift_alone = true;
                self.shift_pressed_at = Instant::now();
            }
            return false;
        }
        self.shift_alone = false;
        match Key::from_egui(key, modifiers) {
            Some(ime_key) => self.handle(ime_key, kept),
            None => false,
        }
    }

    /// 点鼠标多半挪了光标，最近上屏的字不再连着光标，造词不能再用。
    fn pointer_pressed(&mut self) {
        self.recent.clear();
    }
    /// 单击 Shift：切中英。组码中切到英文时，已经敲的字母原样上屏——
    /// 打了 `hello` 才发现该是英文，单击 Shift 就是 hello，不用删了重打。
    fn shift_tapped(&mut self, kept: &mut Vec<egui::Event>) {
        if !self.english && self.composing() {
            let outcome = self.execute_guarded(Action::CommitRaw);
            if let Some(text) = outcome.commit {
                kept.push(egui::Event::Text(text));
            }
            self.refresh(true);
        }
        self.english = !self.english;
    }

    fn route(&self) -> Route {
        Route {
            composing: self.composing(),
            candidates: self.layout.len(),
            english: self.english,
            full_width: !self.english && self.settings.full_width_punctuation,
        }
    }
    fn handle(&mut self, key: Key, kept: &mut Vec<egui::Event>) -> bool {
        let action = keys::route(key, self.route(), &self.settings);
        // 输入法不接的按键（方向、退格、英文字符……）都在改正文或挪光标；快捷键除外，
        // 造词快捷键本身就是一个。
        if action == Action::Passthrough && !matches!(key, Key::Shortcut) {
            self.recent.clear();
        }
        let outcome = self.execute_guarded(action);
        if let Some(text) = outcome.commit.filter(|t| !t.is_empty()) {
            self.remember_commit(&text);
            kept.push(egui::Event::Text(text));
        }
        if outcome.recompose {
            self.refresh(true);
        }
        outcome.consumed
    }
    pub(super) fn execute_guarded(&mut self, action: Action) -> Outcome {
        let pushed = matches!(action, Action::Push(_));
        let mut outcome = self.execute(action);
        if outcome.recompose {
            self.refresh(true);
        }
        if pushed
            && self.preedit.caret == 4
            && self.settings.auto_commit
            && self.preedit.text.len() == 4
            && self.exact == 1
        {
            let text = self.commit_at(0).unwrap_or_default();
            outcome.commit = Some(format!("{}{text}", outcome.commit.unwrap_or_default()));
            self.refresh(true);
        }
        outcome
    }
    pub(super) fn mark_browser_selection(&mut self) {
        self.highlight_moved = true;
    }
    pub(super) fn commit_at(&mut self, index: usize) -> Option<String> {
        let text = self.layout.get(index)?.text.clone();
        self.preedit = Default::default();
        Some(text)
    }
    /// 空格、标点、第五码上屏的那个候选：逐码提示补出来的只在使用者挪过高亮时才算。
    fn commit_highlighted(&mut self) -> Option<String> {
        if self.highlight >= self.exact && !self.highlight_moved {
            return None;
        }
        self.commit_at(self.highlight)
    }
    fn take_raw(&mut self) -> String {
        let text = std::mem::take(&mut self.preedit.text);
        self.preedit.caret = 0;
        text
    }
    fn execute(&mut self, action: Action) -> Outcome {
        match action {
            Action::Passthrough => Outcome::PASSTHROUGH,
            Action::Push(c) => {
                let mut committed = None;
                if self.preedit.text.len() == 4 {
                    if !self.settings.fifth_commit || self.preedit.caret != 4 {
                        return Outcome::NAVIGATED;
                    }
                    committed = self.commit_highlighted();
                    if committed.is_none() {
                        self.notice = Some("当前四码没有候选，请退格修改或按 Esc 清码。".into());
                        return Outcome::NAVIGATED;
                    }
                }
                self.preedit.text.insert(self.preedit.caret, c);
                self.preedit.caret += 1;
                Outcome {
                    consumed: true,
                    commit: committed,
                    recompose: true,
                }
            }
            Action::Backspace => {
                if self.preedit.caret > 0 {
                    self.preedit.caret -= 1;
                    self.preedit.text.remove(self.preedit.caret);
                }
                Outcome::CHANGED
            }
            Action::DeleteForward => {
                if self.preedit.caret < self.preedit.text.len() {
                    self.preedit.text.remove(self.preedit.caret);
                }
                Outcome::CHANGED
            }
            Action::Clear if self.browser.open => {
                self.collapse_browser();
                Outcome::NAVIGATED
            }
            Action::Clear => {
                self.preedit = Default::default();
                Outcome::CHANGED
            }
            Action::CommitRaw => Outcome::commit(self.take_raw()),
            Action::FlushRaw => Outcome {
                consumed: false,
                commit: Some(self.take_raw()),
                recompose: true,
            },
            Action::CommitHighlighted => match self.commit_highlighted() {
                Some(text) => Outcome::commit(text),
                None => Outcome::NAVIGATED,
            },
            Action::CommitIndex(index) => {
                let size = self.candidate_page_size();
                let absolute = self.highlight / size * size + index;
                if index >= size {
                    return Outcome::NAVIGATED;
                }
                match self.commit_at(absolute) {
                    Some(text) => Outcome::commit(text),
                    None => Outcome::NAVIGATED,
                }
            }
            Action::Block => {
                if let Some(slot) = self.layout.get(self.highlight).cloned() {
                    let result = self.block(&slot.code, &slot.text);
                    self.notice = Some(match result {
                        Ok(()) => {
                            format!("已屏蔽「{}」（{}），可在词表页恢复。", slot.text, slot.code)
                        }
                        Err(error) => format!("屏蔽失败：{error}"),
                    });
                }
                Outcome::NAVIGATED
            }
            Action::Insert(c) => {
                let mut text = self.take_raw();
                text.push(c);
                Outcome::commit(text)
            }
            Action::Punctuate(c) => {
                let prefix = if self.composing() {
                    self.commit_highlighted().unwrap_or_else(|| self.take_raw())
                } else {
                    String::new()
                };
                let punctuation = self.punctuation(c);
                Outcome::commit(format!("{prefix}{punctuation}"))
            }
            Action::Navigate(nav) => {
                use keys::Navigation::*;
                if matches!(nav, Highlight(_) | Page(_)) {
                    self.highlight_moved = true;
                }
                match nav {
                    Highlight(delta) => {
                        // 横排向下就展开；竖排先在本页里逐个挪，挪到本页最后一个再展开。
                        if delta > 0 && !self.browser.open && self.can_browse() {
                            let last = self
                                .layout
                                .len()
                                .min(self.candidate_page_size())
                                .saturating_sub(1);
                            if !self.settings.vertical || self.highlight >= last {
                                self.expand_browser();
                                return Outcome::NAVIGATED;
                            }
                        }
                        // 展开后上下一次挪一行。
                        let step = if self.browser.open {
                            self.candidate_page_size() as isize
                        } else {
                            1
                        };
                        self.highlight = (self.highlight as isize + delta * step)
                            .clamp(0, self.layout.len().saturating_sub(1) as isize)
                            as usize;
                        if self.browser.open {
                            self.follow_highlight();
                        }
                    }
                    Page(delta) => {
                        if delta > 0 && !self.browser.open && self.can_browse() {
                            self.expand_browser();
                            return Outcome::NAVIGATED;
                        }
                        let size = self.candidate_page_size();
                        if self.browser.open {
                            // 展开后一次翻可见的那几行，停在同一列；到头就停住。
                            let step = (size * super::browser::VISIBLE_ROWS) as isize;
                            self.highlight = (self.highlight as isize + delta * step)
                                .clamp(0, self.layout.len().saturating_sub(1) as isize)
                                as usize;
                            self.follow_highlight();
                            return Outcome::NAVIGATED;
                        }
                        let pages = self.layout.len().div_ceil(size).max(1);
                        let page = (self.highlight as isize / size as isize + delta)
                            .clamp(0, pages as isize - 1)
                            as usize;
                        self.highlight = page * size;
                    }
                    CursorLeft | CursorRight if self.browser.open => {
                        let delta = if nav == CursorLeft { -1 } else { 1 };
                        self.highlight = (self.highlight as isize + delta)
                            .clamp(0, self.layout.len().saturating_sub(1) as isize)
                            as usize;
                        self.follow_highlight();
                    }
                    CursorLeft => self.preedit.caret = self.preedit.caret.saturating_sub(1),
                    CursorRight => {
                        self.preedit.caret = (self.preedit.caret + 1).min(self.preedit.text.len())
                    }
                    CursorHome => self.preedit.caret = 0,
                    CursorEnd => self.preedit.caret = self.preedit.text.len(),
                };
                Outcome::NAVIGATED
            }
        }
    }
    fn punctuation(&mut self, c: char) -> String {
        if self.english || !self.settings.full_width_punctuation {
            return c.to_string();
        }
        match c {
            ',' => "，",
            '.' => "。",
            ';' => "；",
            ':' => "：",
            '?' => "？",
            '!' => "！",
            '(' => "（",
            ')' => "）",
            '[' => "【",
            ']' => "】",
            '<' => "《",
            '>' => "》",
            '"' => {
                self.quote_open = !self.quote_open;
                if self.quote_open { "“" } else { "”" }
            }
            '\'' => {
                self.single_quote_open = !self.single_quote_open;
                if self.single_quote_open { "‘" } else { "’" }
            }
            // 顿号键盘上没有半角位，通行约定是按反斜杠出（微软拼音等都一样）。
            // 公文里逐项并列全靠它，漏了只能去别的输入法打。
            '\\' => "、",
            _ => return c.to_string(),
        }
        .into()
    }
}
fn is_han(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{3134f}'
    )
}
fn is_shift(key: egui::Key) -> bool {
    matches!(key, egui::Key::ShiftLeft | egui::Key::ShiftRight)
}
fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

/// 只还原键入的标点，保留汉字、字母与数字；顿号按本输入法的键位还原为反斜杠。
fn english_punctuation(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        let mapped = match c {
            '。' => '.',
            '、' => '\\',
            '【' | '「' | '『' => '[',
            '】' | '」' | '』' => ']',
            '《' | '〈' => '<',
            '》' | '〉' => '>',
            '“' | '”' => '"',
            '‘' | '’' => '\'',
            '—' => '-',
            '·' => '`',
            '￥' => '$',
            '…' => {
                result.push_str("...");
                continue;
            }
            // 全角 ASCII 区按固定偏移还原，仅转换标点，不动全角字母和数字。
            '\u{ff01}'..='\u{ff5e}' => {
                let half = char::from_u32(c as u32 - 0xfee0).unwrap_or(c);
                if half.is_ascii_punctuation() { half } else { c }
            }
            _ => c,
        };
        result.push(mapped);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ime() -> Ime {
        let mut ime = Ime::bare(ImeSettings::default());
        ime.table.base = table::parse(
            "a,1=啊\nabcd,1=公文\nefgh,1=词表\nzzzz,1=首选\nzzzz,2=次选",
            false,
        )
        .entries;
        ime.table.rebuild();
        ime.rebuild_encoder();
        ime
    }
    fn type_code(ime: &mut Ime, code: &str) -> String {
        let mut out = String::new();
        for c in code.chars() {
            if let Some(s) = ime.execute_guarded(Action::Push(c)).commit {
                out.push_str(&s);
            }
        }
        out
    }
    #[test]
    fn exact_lookup_fifth_key_and_invalid_code() {
        let mut ime = ime();
        assert!(type_code(&mut ime, "abcd").is_empty());
        assert_eq!(ime.layout[0].text, "公文");
        assert_eq!(type_code(&mut ime, "e"), "公文");
        assert_eq!(ime.preedit.text, "e");
        type_code(&mut ime, "fgh");
        assert_eq!(
            ime.execute_guarded(Action::CommitHighlighted)
                .commit
                .as_deref(),
            Some("词表")
        );
        type_code(&mut ime, "xxxxa");
        assert_eq!(ime.preedit.text, "xxxx");
        assert!(ime.layout.is_empty());
        assert!(
            ime.execute_guarded(Action::CommitHighlighted)
                .commit
                .is_none()
        );
        assert_eq!(
            ime.execute_guarded(Action::CommitRaw).commit.as_deref(),
            Some("xxxx")
        );
    }
    #[test]
    fn auto_commit_single_char_and_conflicts() {
        let mut ime = ime();
        ime.settings.auto_commit = true;
        assert_eq!(type_code(&mut ime, "abcd"), "公文");
        type_code(&mut ime, "zzzz");
        assert_eq!(ime.layout.len(), 2);
        assert_eq!(
            ime.execute_guarded(Action::CommitIndex(1))
                .commit
                .as_deref(),
            Some("次选")
        );
    }
    #[test]
    fn literal_codes_and_cursor_editing() {
        let mut ime = ime();
        type_code(&mut ime, "a");
        assert_eq!(ime.layout[0].text, "啊");
        ime.execute_guarded(Action::Clear);
        type_code(&mut ime, "ab");
        assert!(ime.layout.is_empty());
        ime.execute_guarded(Action::Navigate(keys::Navigation::CursorLeft));
        ime.execute_guarded(Action::DeleteForward);
        assert_eq!(ime.preedit.text, "a");
    }
    #[test]
    fn document_table_only_loads_accepted_four_codes() {
        use crate::lexicon::{LexiconTerm, TermOrigin, TermState};
        let term = LexiconTerm {
            id: 1,
            term: "本单位".into(),
            pinyin: String::new(),
            code_override: "abcd".into(),
            freq_total: 1,
            doc_count: 1,
            origin: TermOrigin::Manual,
            state: TermState::Accepted,
            locked: true,
            in_base_dict: false,
            group_name: String::new(),
            note: String::new(),
            first_seen: String::new(),
            last_seen: String::new(),
        };
        let mut candidate = term.clone();
        candidate.term = "待确认".into();
        candidate.state = TermState::Candidate;
        let mut short = term.clone();
        short.term = "短码".into();
        short.code_override = "ab".into();
        let mut ime = ime();
        assert_eq!(ime.sync_lexicon(&[term, candidate, short]).unwrap(), 1);
        assert_eq!(
            ime.table
                .lookup("abcd")
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["公文", "本单位"]
        );
        assert!(ime.table.lookup("ab").is_empty());
    }
    #[test]
    fn code_hints_prefix_hints_and_phrase_hint() {
        let mut ime = ime();
        ime.table.base.extend(
            table::parse("ab,1=公文\nabce,1=公式\nabcf,1=公开\nk,1=公\nw,1=文", false).entries,
        );
        ime.table.rebuild();
        type_code(&mut ime, "abcd");
        assert_eq!(ime.layout[0].hint, Some(Hint::Shorter("ab".into())));
        ime.execute_guarded(Action::Clear);
        // 逐码提示：精确候选在前，后续编码补在后面；空格只上屏精确候选。
        ime.settings.prefix_hint = true;
        type_code(&mut ime, "abc");
        assert_eq!(ime.exact, 0);
        assert_eq!(ime.layout.len(), 3);
        assert_eq!(ime.layout[0].hint, Some(Hint::Rest("d".into())));
        assert!(
            ime.execute_guarded(Action::CommitHighlighted)
                .commit
                .is_none()
        );
        // 按数字才选得到提示出来的词。
        assert_eq!(
            ime.execute_guarded(Action::CommitIndex(1))
                .commit
                .as_deref(),
            Some("公式")
        );
        type_code(&mut ime, "ab");
        assert_eq!(ime.exact, 1);
        assert_eq!(
            ime.execute_guarded(Action::CommitIndex(1))
                .commit
                .as_deref(),
            Some("公式")
        );
        // 词组提示：逐字打出「公」「文」，提示整词最短的码。
        let mut kept = Vec::new();
        ime.handle(Key::Char('k'), &mut kept);
        ime.handle(Key::Char(' '), &mut kept);
        ime.handle(Key::Char('w'), &mut kept);
        ime.handle(Key::Char(' '), &mut kept);
        assert_eq!(ime.take_notice().as_deref(), Some("「公文」可直接打 ab"));
    }
    /// 逐码提示打开、以「ab」开头的四码候选有 41 条（另加一条精确简码）：
    /// 一批只补 18 条，翻到这批的最后一页再翻页才接着补。
    /// 第 `i` 个测试用单字（从「一」起顺排）。
    fn hanzi(i: u32) -> String {
        char::from_u32(0x4E00 + i).unwrap().to_string()
    }
    /// 逐码提示打开、以「ab」开头：精确简码是词组「简码」，后面 41 个四码单字。
    fn ime_with_many_prefix_hints() -> Ime {
        let mut ime = ime();
        ime.settings.prefix_hint = true;
        let mut extra = String::from("ab,1=简码\n");
        for i in 0..41u8 {
            let second = char::from(b'a' + i / 26);
            let third = char::from(b'a' + i % 26);
            extra.push_str(&format!("ab{second}{third},1={}\n", hanzi(u32::from(i))));
        }
        ime.table.base.extend(table::parse(&extra, false).entries);
        ime.table.rebuild();
        type_code(&mut ime, "ab");
        ime
    }
    #[test]
    fn browser_pages_all_prefix_candidates_without_preview() {
        let mut ime = ime_with_many_prefix_hints();
        ime.settings.prefix_hint = false;
        ime.refresh(true);
        assert_eq!(ime.layout.len(), 1);
        ime.execute_guarded(Action::Navigate(keys::Navigation::Page(1)));
        assert!(ime.browser.open);
        assert_eq!(ime.highlight, 0);
        // 展开只列单字：精确码的词组「简码」与以 ab 开头的「公文」都不在里面。
        assert_eq!(ime.layout.len(), 41);
        assert_eq!(ime.exact, 0);
        assert!(ime.layout.iter().all(|slot| slot.text.chars().count() == 1));
        assert_eq!(ime.layout[0].text, hanzi(0));
        // 每行 5 格，翻页一次翻 4 行（20 格），到表尾停住。
        ime.execute_guarded(Action::Navigate(keys::Navigation::Page(1)));
        assert_eq!(ime.highlight, 20);
        for _ in 0..20 {
            ime.execute_guarded(Action::Navigate(keys::Navigation::Page(1)));
        }
        assert_eq!(ime.highlight, 40);
        assert_eq!(ime.browser.top_row, 5);
        // 数字键只选高亮所在的那一行：末行只有第 40 格一个字。
        assert_eq!(ime.execute_guarded(Action::CommitIndex(1)).commit, None);
        assert_eq!(ime.execute_guarded(Action::CommitIndex(5)).commit, None);
        ime.execute_guarded(Action::Clear);
        assert!(!ime.browser.open);
        assert_eq!(ime.preedit.text, "ab");
        ime.execute_guarded(Action::Clear);
        assert!(ime.preedit.text.is_empty());
    }

    #[test]
    fn compact_number_keys_cannot_select_an_invisible_candidate() {
        let mut ime = ime_with_many_prefix_hints();
        assert_eq!(ime.execute_guarded(Action::CommitIndex(5)).commit, None);
        assert_eq!(ime.preedit.text, "ab");
        assert_eq!(
            ime.execute_guarded(Action::CommitIndex(4))
                .commit
                .as_deref(),
            Some(hanzi(3).as_str())
        );
    }

    #[test]
    fn single_code_lists_only_its_own_words_and_cannot_expand() {
        let mut ime = ime_with_many_prefix_hints();
        ime.execute_guarded(Action::Clear);
        assert!(ime.preedit.text.is_empty());
        type_code(&mut ime, "a");
        // 逐码提示开着也只列编码正好是「a」的字词。
        assert_eq!(ime.layout.len(), 1);
        assert_eq!(ime.layout[0].text, "啊");
        ime.execute_guarded(Action::Navigate(keys::Navigation::Highlight(1)));
        ime.execute_guarded(Action::Navigate(keys::Navigation::Page(1)));
        ime.expand_browser();
        assert!(!ime.browser.open);
        ime.execute_guarded(Action::Push('b'));
        ime.execute_guarded(Action::Navigate(keys::Navigation::Page(1)));
        assert!(ime.browser.open);
    }

    #[test]
    fn vertical_down_walks_the_page_before_expanding() {
        let mut ime = ime_with_many_prefix_hints();
        ime.settings.vertical = true;
        let down =
            |ime: &mut Ime| ime.execute_guarded(Action::Navigate(keys::Navigation::Highlight(1)));
        for expected in 1..5 {
            down(&mut ime);
            assert!(!ime.browser.open);
            assert_eq!(ime.highlight, expected);
        }
        ime.execute_guarded(Action::Navigate(keys::Navigation::Highlight(-1)));
        assert_eq!(ime.highlight, 3);
        down(&mut ime);
        down(&mut ime);
        assert!(ime.browser.open);
        assert_eq!(ime.highlight, 0);
    }

    #[test]
    fn browser_navigation_and_typing() {
        let mut ime = ime_with_many_prefix_hints();
        ime.execute_guarded(Action::Navigate(keys::Navigation::Highlight(1)));
        assert!(ime.browser.open);
        // 展开后上下一次挪一行（5 格），左右一次一格。
        ime.execute_guarded(Action::Navigate(keys::Navigation::Highlight(1)));
        assert_eq!(ime.highlight, 5);
        ime.execute_guarded(Action::Navigate(keys::Navigation::CursorRight));
        assert_eq!(ime.highlight, 6);
        ime.execute_guarded(Action::Push('a'));
        assert!(!ime.browser.open);
        assert_eq!(ime.preedit.text, "aba");
    }
    #[test]
    fn recent_commits_feed_make_word_until_editing_keys() {
        let mut ime = ime();
        let mut kept = Vec::new();
        for c in "abcd".chars() {
            ime.handle(Key::Char(c), &mut kept);
        }
        ime.handle(Key::Char(' '), &mut kept);
        for c in "efgh ".chars() {
            ime.handle(Key::Char(c), &mut kept);
        }
        assert_eq!(ime.recent_han(), "公文词表");
        // 造词快捷键本身不清空；退格、方向键这类改正文的键清空。
        ime.handle(Key::Shortcut, &mut kept);
        assert_eq!(ime.recent_han(), "公文词表");
        ime.handle(Key::Backspace, &mut kept);
        assert!(ime.recent_han().is_empty());
        assert!(!ime.open_make_word());
    }
    #[test]
    fn punctuation_commits_candidate_and_shortcuts_preserve_raw() {
        let mut ime = ime();
        type_code(&mut ime, "abcd");
        assert_eq!(
            ime.execute_guarded(Action::Punctuate(','))
                .commit
                .as_deref(),
            Some("公文，")
        );
        type_code(&mut ime, "ab");
        let out = ime.execute_guarded(Action::FlushRaw);
        assert!(!out.consumed);
        assert_eq!(out.commit.as_deref(), Some("ab"));
    }

    #[test]
    fn english_mode_normalizes_typed_and_system_committed_punctuation() {
        let mut ime = ime();
        ime.toggle_english();
        let source = "，。；：？！（）【】《》“”‘’、";
        let expected = ",.;:?!()[]<>\"\"''\\";
        // 单字键入与系统一次提交多个字符都要转换，事件种类保持不变。
        let mut events: Vec<_> = source
            .chars()
            .map(|c| egui::Event::Text(c.to_string()))
            .collect();
        events.push(egui::Event::Text(source.into()));
        events.push(egui::Event::Ime(egui::ImeEvent::Commit(source.into())));
        let routed = ime.route_events(events);
        for (event, c) in routed.iter().zip(expected.chars()) {
            assert_eq!(event, &egui::Event::Text(c.to_string()));
        }
        assert_eq!(routed.len(), source.chars().count() + 2);
        assert_eq!(routed[routed.len() - 2], egui::Event::Text(expected.into()));
        assert_eq!(
            routed[routed.len() - 1],
            egui::Event::Ime(egui::ImeEvent::Commit(expected.into()))
        );
        assert_eq!(
            ime.route_events(vec![egui::Event::Text(
                "…—·￥＃＠％＋＝／＼中文Ａ１abc123".into()
            )]),
            vec![egui::Event::Text("...-`$#@%+=/\\中文Ａ１abc123".into())]
        );
    }

    #[test]
    fn english_punctuation_conversion_preserves_paste_and_chinese_mode() {
        let mut ime = ime();
        let chinese = vec![
            egui::Event::Text("，".into()),
            egui::Event::Ime(egui::ImeEvent::Commit("“中文。”".into())),
        ];
        assert_eq!(ime.route_events(chinese.clone()), chinese);
        ime.toggle_english();
        let unchanged = vec![
            egui::Event::Paste("“中文，原样粘贴。”".into()),
            egui::Event::Text("English, punctuation.".into()),
        ];
        assert_eq!(ime.route_events(unchanged.clone()), unchanged);
    }
    /// 中文标点里只有顿号没有半角键位，按反斜杠出（微软拼音等的通行约定）。
    /// 漏了这一项，公文里逐项并列就只能换输入法打。
    #[test]
    fn backslash_commits_dunhao_in_chinese_and_stays_literal_in_half_width() {
        let mut ime = ime();
        let mut kept = Vec::new();
        assert!(ime.handle(Key::Char('\\'), &mut kept));
        assert_eq!(
            kept.iter()
                .filter_map(|event| match event {
                    egui::Event::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            ["、"]
        );
        // 半角标点模式与英文模式都不接管：反斜杠原样留给文本框。
        ime.settings.full_width_punctuation = false;
        let mut kept = Vec::new();
        assert!(!ime.handle(Key::Char('\\'), &mut kept));
        assert!(kept.is_empty());
        ime.settings.full_width_punctuation = true;
        ime.toggle_english();
        let mut kept = Vec::new();
        assert!(!ime.handle(Key::Char('\\'), &mut kept));
        assert!(kept.is_empty());
    }

    #[test]
    fn focus_change_clears_code_and_mouse_commit_keeps_target() {
        let mut ime = ime();
        let ctx = egui::Context::default();
        let id = egui::Id::unique("正文");
        ctx.memory_mut(|m| m.request_focus(id));
        ime.focus_id = Some(id);
        ime.editable_focus = true;
        type_code(&mut ime, "abcd");
        ime.pending_commit = Some("公文".into());
        ime.begin_frame(&ctx);
        assert!(ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e,egui::Event::Text(s) if s=="公文"))
        }));
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("新框")));
        ime.begin_frame(&ctx);
        assert!(ime.preedit.text.is_empty());
    }

    #[test]
    fn password_ime_purpose_is_exempt_even_without_explicit_declare() {
        let mut ime = ime();
        assert!(ime.active());
        let ctx = egui::Context::default();
        let id = egui::Id::unique("未显式声明豁免的密码框");
        ctx.memory_mut(|m| m.request_focus(id));
        ime.focus_id = Some(id);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 20.0));
        ctx.output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Password,
                rect,
                cursor_rect: rect,
                should_interrupt_composition: false,
            });
        });
        ime.end_frame(&ctx);
        assert!(ime.focus_exempt(), "IMEPurpose::Password 应由框架兜底豁免");
        ctx.input_mut(|i| i.events = vec![egui::Event::Text("a".into())]);
        ime.begin_frame(&ctx);
        assert!(ime.preedit.text.is_empty());
        assert!(
            ctx.input(|i| i
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::Text(s) if s == "a"))),
            "密码框按键必须原样留给文本框"
        );
    }
}
