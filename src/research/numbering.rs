//! 研究报告章节、图表、文框编号的共享状态机与标题编号样式。
//!
//! 预览与导出共用同一份计数器与渲染规则：章节归零、附录字母、图表全篇连续、
//! 文框按名称分编、不编号章的流水号都在这里，避免各端各维护一套。

use crate::export::render_heading_number;
use crate::models::{HeadingNumbering, NumberingConfig};

/// 解析 `标题编号:` front matter 行里的四段样式名（与宿主 `HeadingNumbering`
/// 的 serde 名称一致，顺序为 `##`、`###`、`####`、`#####`）。
pub(crate) fn parse_styles(value: &str) -> Option<NumberingConfig> {
    let styles: Vec<HeadingNumbering> = value
        .split(',')
        .map(|part| parse_style(part.trim()))
        .collect::<Option<Vec<_>>>()?;
    if styles.len() != 4 {
        return None;
    }
    Some(NumberingConfig {
        heading1: styles[0],
        heading2: styles[1],
        heading3: styles[2],
        heading4: styles[3],
        ..NumberingConfig::default()
    })
}

fn parse_style(value: &str) -> Option<HeadingNumbering> {
    HeadingNumbering::ALL
        .into_iter()
        .find(|style| style_token(*style) == value)
}

fn style_token(style: HeadingNumbering) -> &'static str {
    match style {
        HeadingNumbering::Chinese => "chinese",
        HeadingNumbering::ChineseParen => "chinese_paren",
        HeadingNumbering::FullDigitParen => "full_digit_paren",
        HeadingNumbering::HalfDigitParen => "half_digit_paren",
        HeadingNumbering::DecimalDot => "decimal_dot",
        HeadingNumbering::ChapterDigit => "chapter_digit",
        HeadingNumbering::ChapterChinese => "chapter_chinese",
        HeadingNumbering::Part => "part",
        HeadingNumbering::SectionDigit => "section_digit",
    }
}

/// 按 Markdown 标题层级（`##` 为 2）取标题编号样式。
pub(crate) fn style_for_level(styles: &NumberingConfig, level: u8) -> HeadingNumbering {
    match level {
        2 => styles.heading1,
        3 => styles.heading2,
        4 => styles.heading3,
        _ => styles.heading4,
    }
}

/// 按 Markdown 标题层级渲染公文化标题编号。
pub(crate) fn render_heading(styles: &NumberingConfig, level: u8, number: usize) -> String {
    render_heading_number(style_for_level(styles, level), number)
}

/// 章标题在交叉引用里用的编号：默认「一、」引作「一」，换成其他样式时
/// 去掉尾部标点或间隔，保留括号等前缀。
pub(crate) fn heading_anchor(prefix: &str) -> String {
    prefix
        .trim_end_matches(['、', '.', '．', '　', ' '])
        .to_string()
}

/// 研究报告编号计数器。预览与 PDF/Word 导出都从这里取号。
pub(crate) struct ResearchNumbering {
    part: usize,
    chapter: usize,
    section: usize,
    subsection: usize,
    subsubsection: usize,
    figure: usize,
    table: usize,
    /// 每种文框名称一对计数器：(随章, 不编号章里的全篇流水号)。
    boxes: Vec<(String, usize, usize)>,
    appendix: bool,
    /// 当前在不编号章里：文框题注用不带章号的流水号。
    free: bool,
    official: bool,
    styles: NumberingConfig,
}

impl Default for ResearchNumbering {
    fn default() -> Self {
        Self::new(false, NumberingConfig::default())
    }
}

impl ResearchNumbering {
    pub(crate) fn new(official: bool, styles: NumberingConfig) -> Self {
        Self {
            part: 0,
            chapter: 0,
            section: 0,
            subsection: 0,
            subsubsection: 0,
            figure: 0,
            table: 0,
            boxes: Vec::new(),
            appendix: false,
            free: false,
            official,
            styles,
        }
    }

    pub(crate) fn set_official(&mut self, official: bool) {
        self.official = official;
    }

    pub(crate) fn set_styles(&mut self, styles: NumberingConfig) {
        self.styles = styles;
    }

    /// 离开不编号章：文框题注回到随章编号。
    pub(crate) fn leave_free(&mut self) {
        self.free = false;
    }

    /// 进入不编号章：不占章号，文框题注切到不带章号的流水号。
    pub(crate) fn begin_free(&mut self) {
        self.free = true;
    }

    /// `\appendix`：首次进入时章号归零并改用字母，与 LaTeX 一致。
    pub(crate) fn begin_appendix(&mut self) {
        if !self.appendix {
            self.appendix = true;
            self.chapter = 0;
            self.section = 0;
            self.subsection = 0;
            self.subsubsection = 0;
        }
    }

    /// 公文格式的研究报告附件：与普通公文附件一样从「一、」重新起算；
    /// 附件内部的 `##` 是一级标题、`###` 是二级标题。
    pub(crate) fn begin_attachment(&mut self) {
        self.appendix = false;
        self.chapter = 0;
        self.section = 0;
        self.subsection = 0;
        self.subsubsection = 0;
        self.free = false;
        for (_, chapter, _) in &mut self.boxes {
            *chapter = 0;
        }
    }

    /// `\thechapter`：正文是阿拉伯数字，附录是大写字母。
    pub(crate) fn chapter_number(&self) -> String {
        if self.appendix {
            crate::mdx::common::numbering::number_to_uppercase_letter(self.chapter)
        } else {
            self.chapter.to_string()
        }
    }

    /// 开新章：节计数器与随章文框归零。返回（纸面前缀，`\thechapter`）。
    pub(crate) fn open_chapter(&mut self) -> (String, String) {
        self.free = false;
        self.chapter += 1;
        self.section = 0;
        self.subsection = 0;
        self.subsubsection = 0;
        for (_, chapter, _) in &mut self.boxes {
            *chapter = 0;
        }
        if self.official && !self.appendix {
            let prefix = render_heading(&self.styles, 2, self.chapter);
            let number = heading_anchor(&prefix);
            return (prefix, number);
        }
        let number = self.chapter_number();
        let prefix = if self.appendix {
            format!("附录{number}")
        } else {
            format!("第{number}章")
        };
        (prefix, number)
    }

    /// 开新节。`level` 是 Markdown 标题层级（`###` 为 3）。
    pub(crate) fn open_section(&mut self, level: u8) -> String {
        let count = match level {
            3 => {
                self.section += 1;
                self.subsection = 0;
                self.subsubsection = 0;
                self.section
            }
            4 => {
                self.subsection += 1;
                self.subsubsection = 0;
                self.subsection
            }
            _ => {
                self.subsubsection += 1;
                self.subsubsection
            }
        };
        if self.official {
            return render_heading(&self.styles, level, count);
        }
        match level {
            3 => format!("{}.{}", self.chapter_number(), self.section),
            4 => format!(
                "{}.{}.{}",
                self.chapter_number(),
                self.section.max(1),
                self.subsection
            ),
            _ => format!(
                "{}.{}.{}.{}",
                self.chapter_number(),
                self.section.max(1),
                self.subsection.max(1),
                self.subsubsection
            ),
        }
    }

    /// 图、表各自全篇连续编号，不按章清零，也不拼章号 / 附录字母。
    pub(crate) fn open_figure(&mut self) -> String {
        self.figure += 1;
        self.figure.to_string()
    }

    pub(crate) fn open_table(&mut self) -> String {
        self.table += 1;
        self.table.to_string()
    }

    /// 文框编号：每种名称各编各的；随章时带章号，不编号章里只给流水号。
    pub(crate) fn open_box(&mut self, name: &str) -> String {
        let index = match self.boxes.iter().position(|(n, _, _)| n == name) {
            Some(index) => index,
            None => {
                self.boxes.push((name.to_string(), 0, 0));
                self.boxes.len() - 1
            }
        };
        let chapter = self.chapter_number();
        let entry = &mut self.boxes[index];
        if self.free {
            entry.2 += 1;
            entry.2.to_string()
        } else {
            entry.1 += 1;
            format!("{chapter}.{}", entry.1)
        }
    }

    /// 开新部分。返回（纸面前缀“第一部分”，`\thepart`“一”）。
    pub(crate) fn open_part(&mut self) -> (String, String) {
        self.part += 1;
        let number = crate::export::number_to_chinese(self.part);
        (format!("第{number}部分"), number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_numbering_round_trips_host_names() {
        let styles = parse_styles("chapter_digit,full_digit_paren,chinese_paren,section_digit")
            .expect("应解析标题编号");
        assert_eq!(render_heading(&styles, 2, 3), "第3章　");
        assert_eq!(render_heading(&styles, 3, 2), "（2）");
        assert_eq!(render_heading(&styles, 4, 4), "（四）");
        assert_eq!(render_heading(&styles, 5, 5), "第5节　");
        assert_eq!(heading_anchor("第3章　"), "第3章");
        assert_eq!(heading_anchor("（一）"), "（一）");
        assert!(parse_styles("chinese").is_none());
        assert!(parse_styles("unknown,x,y,z").is_none());
    }

    #[test]
    fn chapter_section_figure_table_and_box_numbers_follow_one_rule() {
        let mut numbering = ResearchNumbering::new(false, NumberingConfig::default());
        let (prefix, number) = numbering.open_chapter();
        assert_eq!((prefix.as_str(), number.as_str()), ("第1章", "1"));
        assert_eq!(numbering.open_section(3), "1.1");
        assert_eq!(numbering.open_section(4), "1.1.1");
        assert_eq!(numbering.open_figure(), "1");
        assert_eq!(numbering.open_table(), "1");
        assert_eq!(numbering.open_box("专栏"), "1.1");
        let (prefix, number) = numbering.open_part();
        assert_eq!((prefix.as_str(), number.as_str()), ("第一部分", "一"));
    }

    #[test]
    fn appendix_uses_letters_and_unnumbered_chapter_uses_free_box_numbers() {
        let mut numbering = ResearchNumbering::new(false, NumberingConfig::default());
        numbering.begin_appendix();
        let (prefix, number) = numbering.open_chapter();
        assert_eq!((prefix.as_str(), number.as_str()), ("附录A", "A"));

        numbering.begin_free();
        assert_eq!(numbering.open_box("案例"), "1");
        numbering.leave_free();
        let (_, number) = numbering.open_chapter();
        assert_eq!(number, "B");
        assert_eq!(numbering.open_box("案例"), "B.1");
    }

    #[test]
    fn official_style_uses_configured_heading_levels() {
        let styles = NumberingConfig {
            heading1: HeadingNumbering::ChapterChinese,
            ..NumberingConfig::default()
        };
        let mut numbering = ResearchNumbering::new(true, styles);
        assert_eq!(
            numbering.open_chapter(),
            ("第一章　".to_string(), "第一章".to_string())
        );
        assert_eq!(numbering.open_section(3), "（一）");
        assert_eq!(numbering.open_section(4), "1.");
        assert_eq!(numbering.open_section(5), "(1)");
    }
}
