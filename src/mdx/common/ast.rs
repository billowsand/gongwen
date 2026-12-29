//! 中间表示：parser 输出，emitter 消费。
//!
//! 设计原则：尽量贴近 markdown 语义，不附加风格信息。具体编号、字体、章节
//! 形态由 emitter 自行决定，common 不预设公文 / 研报。

pub use crate::document::table::TableSpan;

#[derive(Debug, Clone)]
#[allow(clippy::enum_variant_names)]
pub enum Block {
    /// 标题。`level` 是原 markdown 中的 `#` 数量（1..=6）。
    /// `text` 为已去除旧编号、引号已正规化后的纯标题文本，未做行内格式拆分。
    Heading {
        level: u8,
        text: String,
        /// 标题在 Markdown 源码中的 1-based 物理行号（供预览/排版探针回查源码）。
        line: usize,
    },

    /// 普通段落。Inline 序列表示文本/粗体/斜体片段。
    Paragraph(Vec<Inline>),

    /// 列表项。每个 Markdown 列表行对应一个 Block::List；
    /// `level` 是缩进推断出的层级（1..=6），具体编号循环交给 emitter。
    List {
        ordered: bool,
        level: u8,
        content: Vec<Inline>,
        /// 列表前有 `<!-- [文献列表] -->`：一级条目按 `[1] `、`[2] ` 编号。
        reference_list: bool,
    },

    /// 表格。前 `header_rows` 行是表头（分隔行之前的各行，至少 1 行，MultiMarkdown
    /// 的多行表头）；分隔行 `|---|` 已被剥离。
    /// `caption` 对应 pandoc table caption（如 `Table: 标题` 或表后 `: 标题`）。
    /// `rows` 是矩形网格；`spans` 是其中的合并单元格（见 `table::parse_cells`），
    /// 被合并掉的格子在 `rows` 里是空串。
    /// `numbered` 是序号表（表前一行 `<!-- [序号表] -->`）：整行合并的分组行
    /// 靠左排，其余与普通表格相同。
    Table {
        rows: Vec<Vec<String>>,
        header_rows: usize,
        caption: Option<String>,
        spans: Vec<TableSpan>,
        numbered: bool,
    },

    /// 区段切换标记，由 `<!-- [...] -->` 注释触发。emitter 据此切模式。
    Marker(MarkerKind),

    /// 目录，由独占一行的 `<!-- [目录] -->` 触发：目录排在标记所在的位置。
    /// 不是区段切换，不改变 emitter 的模式；仅研究报告排目录，公文忽略。
    Toc,

    /// 交叉引用锚点，作用于紧随其后的标题或表格块。由标题/表题尾部的
    /// `{#id}` 属性产生（图片标签直接挂在 Inline::Image 上，不经此块）。
    /// 仅 research tex 完整支持；official / docx 忽略。
    Label(String),

    /// 代码块。`lang` 为语言标识（如 "rust", "python"），`content` 为代码内容。
    CodeBlock {
        lang: Option<String>,
        content: String,
    },

    /// 独立成段的 LaTeX 数学公式块，由独占一行的 `$$` 定界。
    /// 保存 `$$` 之间的公式源码原文，不做任何转义或改写。
    /// 仅 research tex 输出 `\[...\]`；official / docx 降级为转义后的源码原文。
    Math(String),

    /// 居中 / 居右区里的一行，由独占一行的 `<!-- [居中] -->` / `<!-- [居右] -->`
    /// 触发：标记下方直到空行为止，每行各成一段，整行居中或靠右、不缩进。
    /// 区内的行不再认标题、列表、表格语法，只做行内解析。
    Aligned {
        align: LineAlign,
        content: Vec<Inline>,
    },

    /// 不编号：由独占一行的 `<!-- [不编号] -->` 触发，挂在紧随其后的标题上。
    /// 作用范围是那个标题连同它的整棵子树——parser 已经把范围算好，子树里
    /// 每个标题前都补一个本块，emitter 只需把它当作"下一个标题不编号"。
    /// 标记后面紧跟的不是标题时，parser 直接丢掉它。仅研究报告使用，公文忽略。
    Unnumbered,

    /// 引用块：连续的 `>` 行（见 [`crate::document::quote`]）。研究报告按 `kind` 排成
    /// 引文或文框（专栏、案例……）；公文没有这两种版式，按普通段落排。
    /// 文框标题行尾的 `{#id}` 锚点与表格一样，另起一个 `Block::Label` 放在本块之前。
    Quote {
        kind: QuoteKind,
        items: Vec<QuoteItem>,
    },

    /// 空行；多数 emitter 直接忽略。
    Empty,
}

/// 引用块的版式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuoteKind {
    /// 引文：`>` 开头的普通引用，排成楷体、左右各缩进两字的独立引文。
    Citation,
    /// 文框：首行写 `> [!名称] 标题`，排成带编号（"专栏 2.1""案例 1.3"）和边框
    /// 的方框。`name` 写什么印什么，每种名称各编各的号。
    Box { name: String, title: Vec<Inline> },
}

/// 引用块里的一行。块内每条非空源码行各成一段，与正文"一行一段"一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuoteItem {
    Paragraph(Vec<Inline>),
    /// 引文的出处行：以 `——` 开头，整行靠右、不缩进。文框里没有这种行。
    Source(Vec<Inline>),
    /// 列表项，写法与正文列表相同（`- ` / `1. `），块内只排一级。
    List {
        ordered: bool,
        content: Vec<Inline>,
    },
}

/// 公文没有引文、文框版式：引用块按普通段落排，文框的名称与标题降为一段加粗文字。
pub fn quote_as_paragraphs(kind: &QuoteKind, items: &[QuoteItem]) -> Vec<Vec<Inline>> {
    let mut paragraphs = Vec::with_capacity(items.len() + 1);
    if let QuoteKind::Box { name, title } = kind {
        let mut head = vec![Inline::Text(name.clone())];
        if !title.is_empty() {
            head.push(Inline::Text("\u{3000}".into()));
            head.extend(title.iter().cloned());
        }
        paragraphs.push(vec![Inline::Bold(head)]);
    }
    paragraphs.extend(items.iter().map(|item| item.inlines().to_vec()));
    paragraphs
}

impl QuoteItem {
    pub fn inlines(&self) -> &[Inline] {
        match self {
            Self::Paragraph(inlines) | Self::Source(inlines) => inlines,
            Self::List { content, .. } => content,
        }
    }
}

/// 居中 / 居右标记指定的整行对齐方式。
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum LineAlign {
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    /// 宿主程序生成的列表编号（如 `①`、`3.`）：不带源码标记，按列表编号字面排。
    ListLabel(String),
    /// 加粗。如 `**...**`。内容可以再次包含引用、脚注、嵌套格式。
    Bold(Vec<Inline>),
    /// 斜体。如 `*...*`。内容可以再次包含引用、脚注、嵌套格式。
    Italic(Vec<Inline>),
    /// 行内代码。如 `code`。保留原样，不解析内部标记。
    Code(String),
    /// 链接。如 [text](url)。
    Link {
        text: String,
        url: String,
    },
    /// 图片。如 ![alt](path)。tex emitter 对独占一段的图片输出 figure 环境。
    /// `label` 来自图片后紧跟的 `{#id}` 属性，有 caption 时输出 \label{id}。
    Image {
        alt: String,
        url: String,
        label: Option<String>,
    },
    /// 交叉引用。如 {@chap:overview}，tex 输出 \ref{id}；其他端降级为 id 文本。
    CrossRef(String),
    /// Pandoc 风格方括号文献引用。如 `[@key]` 或 `[@a; @b]`。研究报告印成上标序号。
    Citation(Vec<String>),
    /// Pandoc 风格叙述式文献引用：不带方括号的 `@key`，序号作句子成分（“见文献@key”），
    /// 研究报告与正文平排。key 不在文献库里时按原文 `@key` 印（见 `common::citation`）。
    TextCitation(String),
    /// 行内脚注。如 `[^1]:(注释内容)`，仅保存注释内容；编号由输出格式自行生成。
    Footnote(String),
    /// 行内 LaTeX 数学公式。如 `$E=mc^2$`，保存 `$` 之间的公式源码原文。
    /// 仅 research tex 输出 `\(...\)`；official / docx 降级为转义后的源码原文。
    Math(String),
    /// 独立公式：居中 / 居右区、引用块里整行写成 `$$...$$`，保存定界符之间的
    /// 源码原文（正文里独占一段的 `$$` 是 [`Block::Math`]）。它总是那一行的
    /// 唯一内容。research tex 排成展示样式的公式；official / docx 降级为源码原文。
    DisplayMath(String),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum MarkerKind {
    /// 摘要段：`<!-- [摘要] -->`
    Abstract,
    /// 附录段：`<!-- [附录] -->`
    Appendix,
    /// 附件段：`<!-- [附件] -->`。研究报告公文格式按普通公文附件排版；
    /// 其他研究模板沿用附录版式。
    Attachment,
    /// 版本变更记录段：`<!-- [版本变更记录] -->`
    Changelog,
    /// 正文段（恢复正常章节计数）：`<!-- [正文] -->`
    Body,
    /// 参考文献段：`<!-- [参考文献] -->`
    Reference,
    /// 部分段：`<!-- [部分] -->`。段内每个 `#` 开一个部分（`\part`，编号
    /// "第一部分"），`##` 及以下与正文段相同；章号跨部分连续。
    Part,
}

/// 目录是否插在摘要与正文之间：第一个目录标记之前有摘要，且摘要之外只有
/// 报告题名（`#`，不排进正文）、`<!-- [正文] -->`、锚点与空行——摘要到目录
/// 之间没有排出任何正文。这时摘要单用一套小写罗马页码。
///
/// research 的 TeX 与 docx 两条路共用这一个判定，两边页码才对得上。
pub fn toc_follows_abstract(blocks: &[Block]) -> bool {
    let mut seen_abstract = false;
    let mut in_abstract = false;
    for b in blocks {
        match b {
            Block::Toc => return seen_abstract,
            Block::Marker(MarkerKind::Abstract) => {
                seen_abstract = true;
                in_abstract = true;
            }
            Block::Marker(MarkerKind::Body) => in_abstract = false,
            Block::Marker(_) => return false,
            _ if in_abstract => {}
            Block::Empty | Block::Label(_) | Block::Heading { level: 1, .. } => {}
            _ => return false,
        }
    }
    false
}
