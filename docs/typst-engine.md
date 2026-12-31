# Typst 排版引擎

全部 PDF（六个公文文种、研究报告与公函的《公文签收记录单》）都由进程内的 Typst 排版：
不起子进程、不落中间文件，
一份公文 5–50 ms。原先的 Tectonic（XeLaTeX）链路已整体移除——`gonghan-gwa.cls`、
mdx 的 `md2tex.cls`、`texcompile`、随包 Tectonic 与离线 TeX bundle 都不在了，要看旧实现
翻 git 历史（移除前最后一版见 `feat: 研究报告改用 Typst 排版` 那次提交）。

公文与研究报告两套模板都是对着当年内置 Tectonic 的 PDF 逐行对照调出来的；模板里凡标
「实测」的数值，
都是在 TeX 产物上量出来的落点，注释里提到的 `\GwaTail`、`\gwa@placeclosing`、
`\clearemptydoublepage` 之类指的是原 TeX 实现里对应的宏。签收记录单是第三套模板，
自成一体（黑白表单，不套公文版式），没有 TeX 对照。

## 结构

```text
公文：     Markdown ─ export::parse ─ export::typst ─ JSON ─┐
签收单：   Markdown ─ export::typst::receipt ─ JSON ─────────┤
研究报告： Markdown ─ export::research（frontmatter、插图、文献的内存快照）    ├─ typst_engine ─ PDF
                    ─ mdx::typst_research ─ research_redline ─ math ─ JSON ─┘
```

- 入口：`export::export_artifacts`（起草页导出）、`export::write_pdf` /
  `export::write_pdf_for_kind`（稿件库批量导出、送批材料、花脸稿）。研究报告在这里分流到
  `export::typst::research`，公函的签收记录单分流到 `export::typst::receipt`。
- `src/typst_engine.rs`：Typst 的 `World`（模板是主文件，`/doc.json` 是数据，插图按用户
  目录解析且不许越界，公式 SVG 等内存文件另挂；字体 = 随包 `runtime/fonts` + 设置里生效的
  本机字体，按路径缓存）、编译、诊断翻译、孤行探针报告、横页结构调整。模板三选一：
  `Template::Official`（`assets/typst/gongwen.typ`）、`Template::Research`
  （`assets/typst/research.typ`）、`Template::Receipt`
  （`assets/typst/receipt.typ`），都编进二进制。
- 随包字体：中文统一用覆盖 GBK 的方正系列（仿宋 / 楷体 / 黑体 / 书宋 / 小标宋，公文
  与研究报告共用同一套文件）。仿宋、楷体是合成字体 `GWFangSong.ttf`（公文仿宋，
  家族名 `GW FangSong`）与 `GWKai.ttf`（公文楷体，`GW Kai`）：汉字与全角标点取方正
  仿宋_GBK / 方正楷体_GBK，GB2312 里的全部非汉字（西文、数字、带圈数字、弯引号、破折号、
  省略号、希腊 / 俄文字母、制表符等 443 个字形）取仿宋_GB2312 / 楷体_GB2312，字形之外
  的度量与方正原版相同；改名由 `scripts/rename-merged-fonts.py` 完成，免得与本机装的
  方正原版撞名。于是仿宋文字（正文、表格、落款、版记、仿宋标题「1.」「(1)」、列表编号）
  与楷体文字（楷体标题「（一）」、主送机关、括号楷体）的西文数字都是国标字面，不再挂
  拉丁子集。页码数字另用 `GWSimSunLatin`（宋体字面，只含 ASCII，
  `scripts/make-latin-subsets.py` 生成），排在页码字体前面（`FontFamilies::
  page_number_latin`，页码另选了本机字体时不挂）。黑体（一级标题、表头、附件标识、
  密级、份号）与小标宋（大标题、附件标题、红头）用自带字面。段内列表的编号范围来自
  解析器的 `generated_prefixes`，编号不套括号楷体（「(1)」不排楷体，字号随正文）。
  DOCX 导出不嵌字体、按名引用，名字仍是收文机器上常见的中易字体名（仿宋_GB2312 等），
  不跟这套配方，与 PDF 的内嵌字面解耦。

### 公文

- `src/export/typst/`：把解析结果变成模板数据，判定全部在 Rust 侧（标题编号与紧缩、标题
  断行与压缩比、智能列宽、居中格排布、要素显示值、花脸稿哨兵），模板只负责排。
  - `data.rs`：数据结构，字段名与模板一一对应；
  - `runs.rs`：行内文字 → 片段（加粗、括号楷体、花脸稿标注、中西文 2pt 间隙、跨片段的相邻标点挤压）；
  - `body.rs`：正文与附件分区、附件说明、横向附件判定；
  - `frame.rs`：各文种的版头、落款、版记、红头呈批件承办区、份号；
  - `table.rs` 里的 `to_typst_table`：表格。

### 公函签收记录单

公函勾了「同时导出公文签收记录单」时，随 PDF / Word 各多出一份**独立文件**
（`<主干名>_签收记录单.pdf` / `.docx`，与原公函同目录，绝不拼进公函正文）。

- 模板：`assets/typst/receipt.typ`（`Template::Receipt`），黑白表单，不套公文版式。
  A4 纵向、156mm 版心；题名「公文签收记录单」小标宋二号居中；要素行黑体标签 + 仿宋取值，
  基线距 22pt，取值折行时悬挂缩进到标签之后；签收表五列（序号 13 / 签收单位 46 /
  签收方式 24 / 签收人 41 / 签收日期 32，单位 mm），密级只在要素行印一次、不进表格；
  签收方式两个勾选项上下叠放；表头黑体四号、内容仿宋四号，外框 1.2pt、内部 0.5pt，
  内容行最低 18mm（序号格里一个定高块撑出来，Typst 的定长行不随内容增高，不能用；
  Word 侧是 `atLeast` 行高），表下送文信息两行行距 12mm、整块不拆页，
  长单位名换行时整行增高；跨页重复表头、行不拆分；页码「— N —」每页都印（公文首页不印）。
- 数据入口：`src/export/typst/receipt.rs`。要素显示值取 `element_display`（函号由
  `number_display_parts` 拼「代字〔年份〕序号号」、日期用 `date_display_line`、密级用
  `security_display`），签收单位按主送在前、抄送在后、按最终显示名去重。**Word 侧复用
  同一份数据**（`src/export/docx/receipt.rs`），两端字段与去重规则不会漂移。
- 留白：PDF 侧是行内 `box` 的下边线，Word 侧是带下划线的全角空格，两端长度一致。
- 表格边框逐格给 `stroke` 字典（`cell-stroke`）：表格级的 `stroke` 回调分不出某一格的
  左边还是右边，用回调做「外框粗、内部细」会把第一列的右边也画粗。
- 页码画在 `page.background` 里，背景层坐标从纸边算起，`place` 要带 `dx: left-m`，
  否则页码会偏左一个左边距、不在版心居中。

### 公函电子加密传输单（传发任务单）

公函勾了「同时导出签收记录单与传发任务单」时，除纸质《公文签收记录单》外，还按
**每家接收单位**各多出一份电子《传发任务单》（`传发任务单-<单位>.pdf`，只出 PDF，
不用签字，签字由纸单承担）。

- 模板：`assets/typst/transmit.typ`（`Template::Transmit`），照用户给的 Word 模板复刻：
  A4 纵向、页边距 37/35/28/26mm；题名红色方正小标宋居中（题名是**传输任务名**，不是
  公文标题，公文标题印在表内的「标题」一栏）；传字号黑体右对齐，没编号时留手写横线；
  主表五列 15/25/51.7/28.1/42.7mm，分组标签竖排；表下是机要表两行（定高 7.6/8.4mm）
  与「【保密单位】…… 分收到、…… 分发出」末行。
- 数据入口：`src/export/typst/transmit.rs`。取值分两类：公函要素里现成的自动填
  （接收单位、公文标题与函号、发文单位、联系人与电话、密级、正文页数），只由机要人员
  掌握或公文里没有的留白手写（传字号、签批人、时效要求、备注、机要表各项、收发时间）。
  正文页数用 `typst::page_count` 取（只排不写文件），只导 Word 时照样取。
- **一页是硬要求**：公文标题特别长时表内「标题」一栏会长高，整张单子会挤到第二页。
  排版走一条**收紧阶梯**（`FITS`，七档，从最宽松到最紧）：照模板原样排一版，
  `TypstOutcome.pages > 1` 就按阶梯收一档重排，直到排在一页为止。收紧顺序按对版面的
  破坏从小到大：题名前后的空白 → 题名字号与字距（负字距压窄）→ 表格字号（「标题」
  一栏本来就是小一号）→ 各行最小行高与备注行高 → 上下页边距。阶梯单调，往下只会更紧，
  所以同一次导出里后面的单位可以接着上一份用过的档位试，省掉前面的试排。
  `TypstOutcome.pages` 就是为此加的（`typst_engine::compile` 里记页数）。
- 勾选框字形：随包字体没有 ☑（GB2312 不含），空框用线画的行内 `box`，打勾用「√」——
  模板自己的「√销毁」也是这个写法。行内 `box` 不能写成块级 `block`，块级会把段落
  断开、框浮到文字上面。
- 传发任务单的题名与「传发任务单」后缀合并成一个字典项（设置页「传输任务类型」，
  默认涉密信息加密 / 公开信息明文 / 公开信息密文三项），公函表单里选，不选按密级自动带。

### 研究报告

- 2026-11-06 安全输入改造：`ResearchSourceBundle` 只保存内存快照，不创建临时目录。
  `memory_io::MemoryFiles::run` 为同步转换提供线程隔离的只读输入；作用域内
  缺资源不回落磁盘，嵌套/异常恢复先前作用域。Typst 作业同时设置
  `allow_filesystem = false`，插图、文献与公式从 `files` 传入，缺资源直接报错。
  研究报告 Mermaid 直接渲染到快照，不写 `mermaid-cache/`；Word 中 PDF 插图由
  `src/pdf_image.rs` 在进程内转 PNG，不调用 Poppler、不写转换临时图。
  一次转换的原始资源合计上限 512 MiB，PDF 插图单页限制 2400 万像素及 8192 边长。
  导出 Typst 包直接从快照写条目；解压后的独立包仍可显式允许文件系统读取。

- PDF 的普通段落与列表先由 `src/export/typst/research_body.rs` 复用预览的
  `parse_markdown_located_with_numbering` 规范，再交给 mdx：无空行的正文换行合成一段，
  中文直接接续、西文词间补空格；紧接正文的列表合入同段，前有空行的列表逐项成段。
  起始序号、编号设置与列表末尾标点均与预览一致，编号以独立的 `list-label` 片段写入，
  避免 mdx 二次编号。四种列表编号统一留 `0.25em` 的后间距，编号与后文禁止断开；
  临时源码用 mdx 的专用标记传递生成编号位置，标记不进入保存的 Markdown 或 PDF。
  随包五支内置字体已补齐 ①–⑨⑨ 圈号字形与 ⑴–⒇ 后的 21–99 括号数字字形
  （`scripts/add-circled-numbers.py`：圈号 11–50 为标准 Unicode、51–99 为私用区
  U+E900–U+E930，括号数字 21–99 为私用区 U+E940–U+E98E），研究报告模板直接使用
  字体字形，不再用数字和圆圈临时绘制；超过 99 的编号按预览规则回退为半角括号。
  Word 导出同样嵌入实际用到的极小子集字体（`GWEnclosed*.ttf`，家族名 `GW Enclosed ...`），
  保证扩展编号在 Word 端与预览、PDF 字形一致。
  封面先剥离；代码、独立公式、表题与表格、图片、引文、文框、对齐区和区段标记保留
  源码，由 mdx 专门解析。此规范入口只用于 PDF，不改 Word 的转换入口。
- `src/mdx/typst_research.rs`：沿用 mdx 的解析与区段规则（摘要、目录、正文、部分、
  附录、版本变更记录、参考文献、不编号子树），章节号、图表号（全文连续流水，不按章节）、
  文框号（不编号章的流水号、附录的 A.1）、列表序号都按原 `md2tex.cls` 的计数器规则算好；
  交叉引用的编号由模板按锚点处的 metadata 查。文献键、交叉引用的校验与原 TeX 路径相同，
  不过就报错。
- `src/export/typst/research_redline.rs`：花脸稿哨兵 → 片段上的 `m`（删除 / 新增）。
- `src/export/typst/math.rs`：公式由 latex-rust 进程内排版成 SVG（字形转路径，STIX Two
  Math；`\text{中文}` 回退随包方正书宋），与预览同一排版器。尺寸折成 em，模板按所在字号
  缩放、按盒模型对基线。`vendor/latex-rust` 为此改了几处：matrix、cases、array、align 的
  行加支柱（按正文 14bp/24pt 的 `\baselineskip`）、竖排的盒子按数学轴居中（`\vcenter`）、
  align 右列开头补空 Ord（`&=` 两侧照常留关系符空）。排不出的公式按源码印出并给提示，
  不让整份排版失败。
  SVG 导出与 PNG 预览均按回退字形标记选择字体轮廓，并按该字体的 `unitsPerEm` 换算
  大小；SVG 轮廓缓存按字体与 glyph id 隔离。中文条件（如 `\text{为偶数}`）、中文上下标
  与分数均有回归用例，`research-math` 样张包含这些写法。
- 字体固定用随包的方正书宋 / 黑体 / 合成楷体 GWKai / 小标宋（与公文同一份文件）、
  TeX Gyre Termes、JetBrains Mono，不受设置页本机字体影响；方正书宋覆盖 GBK，兼任兜底。
  楷体里的 GB2312 西文被排在前面的 Termes 盖住，只有 latin-in-cjk 让出的弯引号、破折号
  等落到楷体上。
  西文与数字一律 Termes（`covers: "latin-in-cjk"`，引号、破折号、省略号归中文字体）：
  标题类——章 / 节 / 部分标题、目录标题与章条目、文框标题、封面黑体字与
  小标宋大标题——走模板的 `heavy`（`weight: "bold"`，西文落到 Termes Bold，方正字体只有
  常规字重不受影响）；正文、页码、列表序号、表头为 Regular；正文 `**加粗**` 走
  `fake-bold-cjk`。图表题注的编号与题名统一用正文字体（公文格式随正文仿宋，经典 / 终端随各自正文）。
  纸面预览用 `theme::FONT_RESEARCH_*` 字体族（`Metrics::font` 把公文
  族名换过去），Termes 在内存里拿掉 latin-in-cjk 让出的码位（`font_cmap`），取字与 PDF 一致。
  缺字体时只挡研究报告（`portable_runtime::validate_research_fonts`）。
- 文献：Typst 内置 hayagriva，样式 `gb-7714-2015-numeric`。样式整组标上标，模板先一律去掉，
  再自己加：`[@key]` 整组上标（`cite-super`：10.5pt、上移 5.07pt，与脚注号相同，整组用 Termes，
  紧贴前字、不加 CJKecglue）；叙述式 `@key`（mdx `Run::Cite` 的 `n`）与正文平排，前后照旧补
  CJKecglue。叙述式只认文献库里有的键（`doc.text_cites`，mdx `common::citation::validate`
  算），其余原样印 `@key`。同组的 cite 紧挨着，Typst 并成一组，由样式排序、压成 `[1–3]`；预览
  （`crossref::ResearchMarks::citation`）照抄这条规则，上标用哨兵 U+E004/E005 交给
  `preview::layout::append_run` 缩小上移。

## 版式要点（公文）

- **括号**：正文内容中的完整配对括号（`（）`、`()`、`【】`，支持嵌套，括号本身一起）
  及其中文字排楷体、四号（14pt，比正文三号小一号）；整行可见文字只有完整括号与空白时
  视为独立成行，字号随所在正文（领导阅件正文小二 18pt，行内括号用三号 16pt）。
  列表、紧缩标题与附件说明即使内容只有括号也按行内处理；自动生成的列表 / 标题编号
  （`（1）`）不参与。括号内加粗仍保持楷体，Word / Typst / 预览分别用 `w:b`、伪粗、
  合成粗体叠加，不换专用粗体字面。引文、文框、表格、标题与题注不套用，Word、PDF、
  预览同一条规则。
- **主标题、附件标题与研究报告题名**：预览、PDF、Word（含花脸稿标注拆分）共用
  `export::title`：普通公文主标题与附件标题走 `title_plan`（竖页 156mm、横页 225mm
  的二号字），红头呈批件首页标题按窄栏小二号算；研究报告封面题名走
  `research_cover_title_layout`，按所选封面版式取框宽与字号（经典 150mm/26pt、终端
  156mm/28pt、政务 158mm/30pt、白皮书 158mm/35pt、内参 162mm/27.5pt、卷宗
  110mm/26pt、蓝图 160mm/29pt；`cover_title_layout` 为经典款快捷入口），「公文格式」
  正文首页主标题走 `official_report_title_layout`（二号、156mm，与普通公文主标题同一套）。
  都是超出一行不多于两个全角字宽时横向压缩成单行（字高不变），超出更多时按分词在词边界
  均衡换行，两行公文标题优先首行宽于次行；找不到满足词边界、标点禁则与行宽限制的上宽下窄
  断法时，可保留等宽。研究报告题名里的行内公式 `$...$` 作为一个整体不拆，各端按公式排版；
  压缩时公式随整行一起横向收窄。frontmatter 的「题名分行」「题名压缩」按实际封面版式计算，
  Typst、Word 与预览用 `cover::title_scale_for` 按同版式复核后才采用。
- **副标题（可选，仅普通公文与研究报告「公文格式」模板）**：源码在 `#` 主标题下写独占一行的
  `<!-- [副标题] -->`，副标题文字紧贴在下一行（不空行，`——` 可省，解析时统一规范成
  `——副标题`）。解析器产出独立的 `MarkdownBlock::Subtitle`，绑定在主标题之后、正文首块
  之前（无效位置退回普通段落，文字不丢）。普通公文放在 `Doc.subtitle`（`Runs`），由
  `title-block(..., subtitle: ...)` 在主标题各行后紧接一行 `align(right)` 排出，正文字号
  楷体（`kai` / `body-size`）、不做横向压缩，与主标题同一 `pitch` 网格，之后仍 `v(pitch)`
  空一行；研究报告公文格式从正文剥离后写 frontmatter `副标题:`，经 mdx `Doc.official-subtitle`
  交给 `research.typ` `official-title()`（`o-kai` / `body-size`），封面 `cover.title` 不动。
  副标题不挂孤行探针、不进目录与 PDF 书签；Word / 预览同版式（见各自模块）。
- **字宽与断行**：汉字固定一个字宽（三号 16pt，不压字距），行太长只压标点、行太短字间
  拉开（上限 `0.08\baselineskip`，即 xeCJK CJKglue 的 plus）。不罚段末孤字（`costs.runt: 0%`），
  孤行交给探针报到审校面板。
- **标点压缩上限**（`vendor/typst-layout` 补丁）：两端对齐时标点外侧最多压
  `min(半宽, |外侧空白 − 内侧空白|)`，按字形墨迹算——与 xeCJK 全角式逐个标点硬挤标定的结果
  一一吻合。原版 Typst 一律可压半宽，括号引号压得比 TeX 狠。
- **相邻标点跨片段挤压**：Typst 只在同一段文字内挤「。（」「）。」，换字体（括号楷体）、
  加粗、花脸稿都会切段；`runs.rs` 在跨段处补较小字号半个字宽的负间隙。
- **英文断词与长串兜底**：正文与表格显式打开 `hyphenate: true`；`vendor/typst-layout`
  的补丁在 `lang: "zh"` 段落里对 ASCII 字母词回退英语音节表，并在超宽的长英文词/编号/
  网址内部补兜底连字符断点（优先级低于音节断点），防止窄表格格子和正文右边界被长串
  撑破。预览用同一套 `hypher` 音节判据在行尾画连字符；Word 打开自动断词、默认语言设为
  en-US，并把长词/长字母数字串预置的软连字符写成 OOXML `<w:softHyphen />` 元素。
- **中西文间隙**：xeCJK 的 CJKecglue 是 2pt，Typst 内置只有 1/4em，改由 Rust 在汉字类字符与
  西文之间插 2pt 弱间距；全角标点两侧、花脸稿标注边界不插。
- **表格**：列宽保留 tabularray 语义（`X` 比例按内容宽分、`Q` 定宽，每列左右 6pt 留白另计），
  行高 = 线 + 2pt + 21bp 支柱 + 2pt；跨页重复表头，「下一页继续」用每页重复的表尾、只在
  表格未完的页上有内容；相邻两表的间距相加。
  公文纸面预览的实际列宽也按这条规则换算（`table::typst_column_widths`），左右留白与
  上下留白分别计算；序号列的两字是内容宽，不能套用 Word 的整格两字宽后再扣留白，
  否则「序号」会在预览里多折一行。居中格的压缩 / 换行判定仍复用竖页 Word 网格。
  左对齐正文格（含分隔行 `:---` 指定的列）在预览、PDF 与 DOCX 都两端对齐，末行保持
  自然宽度；表头、居中格、右对齐格与序号表分组行不受影响。
- **红头呈批件首页窄栏**：Typst 没有 `\parshape`，模板用 `measure` 二分出首页额度内的最长
  前缀，把那一段切开，前半段末行两端对齐、后半段到第二页全宽续排、首行不缩进；续排部分
  不以行首禁则标点开头。
- **落款定位**：先试空 3 行，依次 2 行、1 行，都放不下另起一页标「此页无正文」。位置从落款
  **之前**的零高锚点块取——用 context 自身的 `here()` 会因为它输出的分页改变自己的位置而
  不收敛；裸 metadata 紧挨分页会被带到下一页，所以要包进零高的块。
- **横向附件**：Typst 先按横页排，`typst_engine::rotate_landscape_pages` 再改成竖向纸张 +
  内容逆时针转 90° + `/Rotate 90`（pdflscape 的结构），双面打印时装订边不因打印机的自动
  旋转方向而错位。页码仍在竖页时的位置（横页左缘，旋转 90°）。预览同步：纸面预览对每份
  附件调用同一个判定（`body::attachment_landscape_flags`，`OfficialParse` 里算好），判定为
  真的附件整张纸切成横页几何（225mm 版心、左边距 35mm、上边距 28mm，见
  `Metrics::enter_attachment_landscape`），表格按横版心列宽重排；同时按 210/297 等比压缩到
  与竖页同宽（横纸只是更矮），整篇预览共用一个缩放级别——只影响预览显示，导出的 PDF 仍是
  正常尺寸的横页。附件标题断行仍按竖版心判定，与导出的
  `main_title(text, landscape_document=false)` 一致。整份横排时附件不再逐个判定，预览照抄。
  DOCX 导出没有附件横页（仍只处理整份横排），Word 侧宽表附件仍按竖页网格排。
- **整份横排**（普通公文的「横页排版」，`doc.landscape`）：模板开头按它换整套版式常量——
  横向 A4，版心 225×156mm，上下 28 / 26mm，订口（左）37mm、翻口 35mm，双面时左右镜像；
  页码照常在版心下 30texpt（单面居中、双面奇右偶左）。附件直接换页接排，不再逐个判定
  转横。出 PDF 后同样经 `rotate_landscape_pages` 落成竖向纸张 + `/Rotate 90`，装订边
  （横页左缘）落在纸张短边，双面打印选「短边翻转」。表格居中格的压缩 / 换行仍按竖页网格
  判定（与横向附件一致，见 `table::to_typst_table` 的注释）；主标题、附件标题按 225mm 断行。
  Word 侧横向页面设置 + 225mm 网格，预览 `Metrics::official(.., landscape)`。
- **领导阅件**（普通公文的「领导阅件」，`doc.leader`，参数在 `models::LeaderReading`）：
  模板开头按它换 `pitch`（31.85pt，版心 20 行）、`body-size`（小二 18pt）、字身上下缘
  `asc` / `desc`（0.85 / 0.15 em）与 `body-font`（页码那支宋体）。凡是原先写死
  `16pt` / `13.6pt` / `2.4pt` 的地方都改成了这几个变量，常规版式取值不变；行内括号楷体
  随领导阅件用三号（16pt，比正文小二 18pt 小一号），整行只有括号内容时随 `body-size`。
  主标题 22pt、表格（`table-block` 显式设回
  仿宋四号）、密级、页码不变。勾了加粗时
  `body-runs` 给正文段落、对齐行、附件说明整段描边伪粗，行内 `b` 不再另加；层级标题不加粗。
  Word 侧由 `write_docx_with_numbering` 入口挂 `LeaderScope`（线程局部），`body_size()` /
  `body_line_twips()` / `body_font()` 等取值函数按它返回，没挂时与原常量一致；预览
  `Metrics::with_leader_reading`。
- **份号逐份编制**：每份之前把页码计数器归 0（页码在每页开头自动加一），新一份首页才是 1；
  只有第一份带孤行探针。
- **孤行探针**：模板在段首段尾放带位置的 metadata，`typst_engine::proof_report` 拼成
  `.gwaproof` 格式（沿用原 TeX 探针的格式），交给 `orphan_probe`。

## 版式要点（研究报告）

- **版心与字号**：A4，内侧 28mm、外侧 26mm、上 37mm、版心高 225mm；正文 14bp，行距
  24 texpt；页首第一行基线在版心顶下 4.09mm（字身上缘取 11.59pt）。
- **括号**：正文、对齐行与列表中的完整配对括号及其中文字（含括号本身）排楷体。
  普通研究模板字号不变（随正文 14bp）；公文格式研究模板与公文版式一致：行内括号
  四号 14pt、整行只有括号内容时随正文三号 16pt；列表、紧缩标题等按行内处理。
  括号内加粗仍保持楷体，Word / Typst / 预览分别叠加粗体 / 伪粗 / 合成粗体。
  引文、文框、表格、标题与题注不套用，Word、PDF、预览同一条规则。
- **页码**：「— N —」四号，页码盒按原 fancyhdr 的 `\headwidth` 偏离版心正中（奇数页以版心
  左缘、偶数页以右缘为准）。模板在每处「清空到奇数页且空白页不印页码」的地方放零高的
  `<gw-clear>`（带页码样式与起始值），页脚按标记推算：封面无页码、摘要单独编页时小写罗马、
  目录大写罗马、目录后接回目录之前的阿拉伯页号。章另起奇数页，中间的空白页照印页码；
  部分页之后的空白页不印。
- **章 / 节 / 部分**：章题小二黑体居中，基线在版心顶下 28.71mm，下一行基线 51.20mm；节
  缩进两字、黑体四号、前后不加距离；部分独占一页，「第一部分」基线 77.23mm、题名 94.42mm。
  PDF 书签用看不见的 heading（`bookmark`），版面上的标题另排。
- **表格**：表题放进表头，跨页每页重复，续页缀「（续表）」；表题基线距上一行基线 10.46mm，
  紧跟节标题再多 1.90mm、紧跟章题落在版心顶下 53.23mm。
- **文框、引文、插图、脚注、代码、文献**：间距都是实测值，见模板注释。
- **目录**：按每个进目录的标题前放的 `<gw-toc>` 生成，页码按该页的页码样式印。

## 样张

### 紧致分页（2026-10-08）

公文与研究报告正文不再强制段首、段尾至少两行，三行短段也可跨页，优先利用页尾
空间。独立标题不再强制带后文换页，标题本身仍不拆开；页尾单挂通过实测探针在
审校中提示页码并定位到原稿标题，由人增补或调整文字精调。Word 正文同步关闭孤行控制。
字号、正文行距与
版心不变；研究报告章 / 部分的起页规则仍按原模板。孤行探针继续供人工审校。

标题检测读取 `gw-flow` 的标题末行 / 正文首行物理页，研究报告的源码行号从原稿
按标题顺序匹配，避开 frontmatter、封面剥离和正文规范化的行号变化。表格、插图、
章 / 部分页等结构是检测边界，不跨这些结构猜测后文。提示沿用可点击审校条目，
正文编辑后失效，下次 PDF 排版重测；只导出 Word 时不声称检测过实际分页。

```bash
cargo test --locked typst_samples -- --ignored --nocapture          # 各文种、花脸稿、标题紧缩
cargo test --locked typst_samples_research -- --ignored --nocapture # 研究报告：封面、部分、公式……
cargo test --locked typst_samples_receipt -- --ignored --nocapture  # 公函签收记录单：PDF、Word、doc.json、逐页 PNG
```

PDF 与模板数据（`doc.json`）在 `tmp/typst-samples/<用例>/`。改模板后对着样张目视检查；
`typst_samples_real_docs` 可用 `GW_SAMPLE_DOCS` 指向一批真实稿件出样张。发布流程另跑
`shipped_runtime_typesets_every_kind`，用随包 runtime 把每个文种排一遍。签收记录单的样张
落在 `tmp/typst-samples/receipt/`（`typst.pdf`、`word.docx`、`doc.json`、`page-1.png`）。

## 移除 Tectonic 前的对照结论

公文（2026-10-01，Typst 0.15.1 + 补丁，12 个用例）：页数一致（电话通知除外）；同文字的行
基线差都在 0.35mm 以内，绝大多数 < 0.05mm；断行逐字一致，只有极个别段落 TeX 宁可把两个
逗号挤到极限（badness≈23）也要多排一个字，Typst 按代价稍拉开、把那个字放到下一行，段落
行数不变。研究报告（2026-10-01，3 个用例）：除下列差异外，同文字的行基线逐页对齐。

刻意没有复刻的 TeX 行为（TeX 那边是缺陷或无关紧要）：

- TeX 的电话通知会多出一页：落款紧跟在分页之后时误判放不下，另起一页标「此页无正文」；
- 「此页无正文」的高度在 TeX 里随上一页末尾的胶漂 1–1.4mm；Typst 固定；
- 花脸稿新增框所在段落之后紧跟表格时，TeX 的表格低 0.8mm；
- 横向附件跨多页时，双面印刷的第二张横页沿用第一张的上下边距（TeX 逐页按奇偶换）；
- 研究报告普通正文的列表现与预览同规：段内列表、独立列表按空行区分，不再沿用 TeX
  按缩进区分段落式与段内式列表的规则；
- 研究报告的参考文献只排一个标题（TeX 在区段标题之后另起一页再排一遍，多出两页）；
- 研究报告正文加粗的汉字是粗的（TeX 的 `AutoFakeBold` 在原类文件里没生效）；
- 研究报告的公式字形是 STIX Two Math（TeX 是 Computer Modern），大括号、矩阵括号略小；
  PDF 里公式是矢量路径、不可选中复制；
- 文献条目细节随 hayagriva：标题大小写保留原样、网络文献年份带括号，编号与正文的间距
  略宽；多篇连续引用印 `[2,3]`（gbt7714 印 `[2-3]`）。

## 坑

- `scale(reflow: true)` 是块级元素，直接放进段落会被**静默丢掉**（只有一条警告）——外面包 `box`。
- 段落里的 `align` 不起作用，要 `align(center, par(...))`。
- 顶层 `#let` 里换行写 `else` 会让表达式提前结束、后半截掉进正文——`else` 与 `}` 同行。
- 块之间夹硬间距 `v` 时，`v` 叠在下一段的段间距之上；弱间距会与段间距合并成一个。
- 块间距取上一块 `below` 与下一块 `above` 的较大者，不是相加：要「比默认多空一点」得把
  较大的那一边加上去。
- 计数器（页码）在每页开头自动加一：要让新一份从 1 起，在上一份末尾归 0。
- 紧跟在分页之后的裸 metadata / context 可能落在上一页：要标「这一页」的东西放进新页的块里，
  要标「上一页」的东西包进零高的块、放在分页之前。
- `image` 放进 `place` 时按行内元素排、底边贴基线，`dy` 不是图顶的位置——外面套一个定高的
  `box`。
- `heading` 自带字号与粗细，`show heading: it => it.body` 也去不掉；版面上的标题自己排，
  heading 只拿来生成书签（`place(hide(heading(...)))`）。
- `context` 里比较含 `em` 的长度要先 `.to-absolute()`。

## 升级 Typst

`typst`、`typst-pdf`、`typst-layout` 三者同版本一起升；`typst-layout` 是 vendored 副本，按
`vendor/typst-layout/README.md` 重新打补丁，再出一遍样张对比。

## 导出 Typst 包（2026-10-19）

导出格式新增「Typst 包」：把模板、`doc.json` 与全部资源打成 `{主干名}-Typst包.zip`，
**不含字体**。解压后在包目录执行 `typst compile gongwen.typ`（研究报告为
`typst compile research.typ`）即可出 PDF。出包只准备数据，不调用进程内排版——本机缺字体
不影响出包，编译由拿到包的人在装有常见中文字体的机器上完成。

包内结构（解压目录即 Typst 项目根）：

```text
gongwen.typ / research.typ   模板，与二进制里内嵌的是同一份
doc.json                     模板数据，fonts 已换成便携字体别名链
README.txt                   编译命令、字体清单、与 App 内 PDF 的差异
images/…                     正文与附件插图，保持原相对路径
mermaid-cache/…              Mermaid 图
math/N.svg                   研究报告公式（绝对虚拟路径去掉前导 /）
references.bib               研究报告文献（有文献时）
```

`doc.json` 的 `fonts` 由 `export::typst::package` 整体替换成固定的系统字体别名数组：
应用内的合成字体 `GW FangSong` / `GW Kai` 与拉丁子集 `GWSimSunLatin` 只存在于本机，
不能带出。每个角色给中英文族名与方正文件名，Typst 按数组逐名回退：

| 角色 | 别名链 |
|---|---|
| 公文正文 | FangSong, 仿宋, 仿宋_GB2312, FangSong_GB2312, FZFangSong-Z02, 方正仿宋_GBK |
| 公文二级标题、研究楷体 | KaiTi, 楷体, 楷体_GB2312, KaiTi_GB2312, FZKai-Z03, 方正楷体_GBK |
| 公文一级标题、研究黑体 | FZHei-B01, 方正黑体_GBK, SimHei, 黑体 |
| 公文大标题、研究小标宋 | FZXiaoBiaoSong-B05, 方正小标宋_GBK, FZXiaoBiaoSong-B05S, 方正小标宋简体 |
| 公文页码、研究宋体与兜底 | FZShuSong-Z01, 方正书宋_GBK, SimSun, 宋体 |
| 研究西文 | TeX Gyre Termes, Times New Roman |
| 研究等宽 | JetBrains Mono, Consolas, Courier New |

`bold` 与 `page_number_latin` 为 `null`：包里用描边伪粗，页码数字直接落中文字体的拉丁字面。
字体表是常量，导出时无条件替换，不受设置页「本机字体」影响。

模板的字体角色因此同时接受字符串与数组：`gongwen.typ` 的 `fam()`、`research.typ` 的
`chain()` / `latin-families()` 把两种取值统一成数组。应用内编译仍传字符串，行为不变。

与 App 内 PDF 的差异：官方 typst CLI 没有 vendored `typst-layout` 的标点收缩补丁，
断行、分页可能略有不同；字体换成本机系统字体，字形与字宽可能有细微差异。别名链里
未安装的名字会让 typst CLI 逐条报 `unknown font family`，只要每个角色命中一个别名
即可忽略。README.txt 在包内写明这些点，并给出 `--font-path` 指向应用
`runtime/fonts` 的备选做法。

实现：`src/export/typst/package.rs`（`portable_official_fonts` /
`portable_research_fonts`、`rewrite_fonts`、`write_package`）。公文复用
`typst::prepare_package` 的 Mermaid 物化与缺图剔除，研究报告复用 `research::document`
的数据准备（`document_with_fonts` 直接传入便携字体表，不先读取内置字体），
不复制模板、不改模板里的字体名。单元测试把导出的包
解压后用空字体集喂回 `typst_engine::compile`，确认数组取值排得出 PDF。

2026-10-19 导出入口复查修复：

- 成品入口新增 Typst 包，按 `-Typst包.zip` 识别，避免误开 Markdown 源码包；
  纳入文件时间扫描、缓存失效与当前稿件过滤，支持打开、另存、复制和定位。
- 成功状态显示实际输出子目录；临时格式按钮不再覆盖导出启动失败的原因。
- PDF 失败单独收集为 `ExportArtifacts::compile_error`，继续生成 Typst 包并保留
  已生成文件的入口；包生成失败也不再误报为 PDF 排版错误。
- 研究报告出包跳过随包字体校验；ZIP 先写同目录临时文件，完整结束后再替换目标，
  避免写入失败毁掉旧包。

回归覆盖：两种 ZIP 区分、切换稿件后入口失效、PDF 失败仍生成包并保留源码包、
公文与研究报告包解压编译（图片、公式、文献）。独立 Typst CLI 编译仍待真机验收。

## 研究报告多模板（2026-10-07）

要素 `ResearchMetadata.template` 选择经典报告 / 研究终端 / 公文格式；`palette` 选择暗场 / 白图。
主题字段随稿件、不可变版本与离线同步保存。默认值用 `skip_serializing_if` 省略，
使旧快照反序列化后重新计算 payload_hash 的 JSON 字节保持原样，不能改为总是写出默认值。

公文格式保留经典研究报告的封面、纸张几何与摘要 / 文献 / 公式，正文换成仿宋三号、
28.98 TeX pt 行距与公文标题层级；`##` 至 `#####` 的编号样式跟用户的“标题编号”设置走，
经生成源码的 front matter 交给 mdx，PDF 与 Word 共用。目录固定在封面之后、摘要之前
（`ResearchMetadata.toc`：`None` 按正文标记，`Some(true)` 补显示，`Some(false)` 隐藏）；
Word 的目录字段仍由 Word 打开时更新，摘要与部分标题带大纲级别，与 PDF 的目录条目同源。

两套主题共用 `research.typ` 的语义排版函数：图表、文框、脚注、文献、目录、交叉引用与
章节编号不另做一套。终端主题切换字体、颜色、页框、网格与封面、目录、部分 / 章节标题的呈现；
文件类型仍决定项目阶段、研究署名与外文原题。封面研究结构取正文已有章，最多五项，不生成研究结论。

PDF 由 `export::typst::research::document` 注入 terminal/dark，统计页数、独立导出、
花脸稿与送批随行件都走同一入口。公式 SVG 的默认墨色由 `render_all_with_color` 设置，
保留用户在公式里显式指定的颜色。暗场的新增 / 删除标记用高对比色。

egui 预览继续使用原有可点击正文与编号，`research_terminal.rs` 画终端封面 / 纸面装饰；
`theme::paper::ReportPaper` 是线程局部 RAII 作用域，退出预览后还原纸色，不能改全局主题。
连续纸面与 PDF 实际分页不同，精确落点以 PDF 为准。Word 为白图适配版（`research_theme.rs`），
保留 mdx 的封面坐标、语义与字段，不承诺与终端 PDF 的封面 / 页边装饰完全一致。

验收样张：`cargo test --locked typst_samples_research -- --ignored --nocapture`，新增
`terminal-{dark,bright}-research-{full,parts,math}/`，每页 PNG 与 PDF、doc.json 都在
`tmp/typst-samples/`。覆盖摘要、目录、部分、附录、长表、文框、图、文献、公式和不同报告类型。

终端的核心结构以 `paper-template/vividdrafts/vividdraft-demo-dark.pdf` 的目录、部分页与
章首页为参照：目录用 PART 编号栏、圆章号、缩进节号、点线与实际页码；部分页用 P 签牌、
左齐大标题、所属章节明细和右下斜线填充的大部号；章首页用圆形章号与 25pt 大标题并排，
不编号章用方形签牌；节标题用琥珀方框节号。保留现有的奇数页起章、附录编号、书签与链接。

部分明细取当前部分之后、下一部分、附录或不入目录的后记区之前的章，通过内部章节标签查询实际起始页；
不占用户的交叉引用标签，不新增正文事实或章题说明。长章题自动换行，标题与编号构成不可拆块。
`research-structure` 样张专门覆盖含部分的目录、长章题、带公式的章题与附录边界。

连续预览用同一套编号解析器生成目录和部分明细，目录可点回对应源码；连续纸面没有物理页码，
预览不猜页码，完整引线与页码由 PDF 生成。大部号由 JetBrains Mono 字形轮廓生成斜线填充 SVG。

终端正文各级节号都用编号框（含三级、四级）；字号随层级递减，不沿用参考类文件中较深
层级的裸编号。`quote-block` 与 `box-block` 共用 `terminal-card`：浅底、细框、左上 / 右下
角标，左齐标题与右侧类型签牌。普通引文无编号，仍保留右齐出处；名称文框保留 mdx 按名称
独立计数的规则，包括引理 / 推论。卡片可跨页，角标分别跟首片和末片，不锁死长引文。
`research-details` 样张覆盖各级编号、引文出处、引理 / 推论、长标题、公式与交叉引用。

`typst_samples_research_list_numbering` 生成四种列表样式 × 经典 / 暗场 / 白图共十二份
样张（`research-lists-*/`），每种均含段内与独立列表、普通 / 加粗中文、英文、公式、
9→10 的两位数编号、20→21 的圈号衔接及长条目折行，留 PDF、源码、JSON 与逐页 PNG。


## 电话记录单（2026-10-08）

新增独立文种 `PhoneRecord`，与下发用的电话通知并列。按 `examples/电话通知模板.docx`
的接听记录版式：A4、公文页边距（上 37mm、下 35mm、左 28mm、右 26mm），红色单位名称和「电话记录单」，五列来电信息，
右侧首长批示整栏留白，左侧来电内容下方自下向上填写人工拟办建议，底部承办联系栏。
填入的来电元数据为 12pt，正文 16pt，标题与首长批示标签 22pt，承办栏 14pt。

来电要素保存在 `DraftInput.phone_record`，不复用发文单位、主送或落款字段；空记录
用 `skip_serializing_if` 省略，旧稿版本校验值兼容。切换到记录单时通话时间默认当前日期，可手填；已有值保留，不引用自动成文日期。
Markdown 只保存标题和来电内容；建议由要素面板人工维护，AI 只读。来电单位、人名、电话
从标准词库选择（谈话人自动带出职务与电话），也允许按原始信息手填；承办联系人及电话复用公函按单位过滤的绑定逻辑。密级与期限复用现有规则。短稿表格延伸至页底承办栏，长稿仍可续页。预览格内文字使用独立子 UI，避免推进父光标造成正文覆盖元数据行。

Typst 使用 `gongwen.typ` 的专用记录表，Word 使用 `export/docx/phone_record.rs` 的合并表格。
正文较长时表格续页，建议只在来电内容之后排一次；Word 与 PDF 的实际分页可因字体和
行距实现不同而不同。`phone-record`、`phone-record-long` 样张在 `tmp/typst-samples/`，
包含 PDF、Word、模板 JSON，已用 Typst 和本机 Word 实际渲染验证短稿一页与长稿跨页。


电话记录单预览校准（2026-10-08）：格内文字按导出的垂直居中布局，单位、电话、谈话人、密级、时间等要素标签与内容及批示标题三端均水平居中；要素值 12pt 按 14pt 行距排，两行仍落在固定行高内，Word 同步使用 14pt 固定行距与至少行高；
标题间距按 Typst 字体边界校准。正文的最小高度在排字前设置，避免 egui 从已到达的
光标位置再次追加整段高度；建议按实际折行高度贴近表底，正文左右留 2mm 格内边距。
独立纸面使用 A4 物理高度、下边距 35mm，回归测试检查纸高和建议到承办栏的距离。


## 公函版记折行修复（2026-10-23）

抄送与印数共用一个悬挂缩进三字的段落，印数用不可拆的隐形盒预留末行空间，再在
该行右端排可见文字；抄送本身能放下一行但加上印数放不下时，印数整块另行靠右。
段落首末边界取基线、基线间距固定 22.56pt，按实际排版高度扩展版记，中线、承办行与
底线同步下移，整体仍贴版心底；落款的预留高度也使用同一个测量结果。联合发文同规。

`letter_record_wrapping_keeps_note_above_contact_row` 检查实际排版文字落点；
`typst_samples` 新增 `letter-record-note-wrap` 与 `letter-record-copies-wrap`，分别覆盖
抄送一行而印数另行、抄送本身跨行的 PDF 样张。

## 公函版记贴末页底（2026-10-26）

PDF：`footer-record` 原先是 `v(1fr)` 接不可拆的版记块。附件正文或表格恰好排满一页时，
版记块放不下被挤到下一页，弹性空白却留在上一页，版记落到新页**顶端**。现在先按版记
之前的零高锚点（写法同 `place-closing`）量本页剩余高度，放不下就自己 `pagebreak()`，
再在版记所在页用 `v(1fr)` 推到底。回归测试
`letter_record_stays_at_page_bottom_when_pushed_to_next_page` 逐行加长附件正文与表格、
跨过换页临界点检查承办行基线不变；样张 `letter-record-pushed`（附 `word.docx`）。

Word：版记原先是接在内容后面的在流表格（前置 1cm 空段），只是碰巧落在页底。现在改成
浮动表，`tblpPr` 取 `vertAnchor="margin"` + `tblpYSpec="bottom"`（与红头呈批件承办区
同法），表后补一个压到最矮的锚段；与上方内容至少 1cm 由 `w:topFromText="567"` 保证，
docx-rs 不写这个属性，打包前由 `export::docx::record::with_record_gap` 补上。
**待真机验收**（本机没有 Word / WPS）：末页内容贴近页底时版记应连锚段整体挪到下一页底部。


## 公函横向附件后的版记预览（2026-10-28）

连续预览在最后一份附件自动横排时，不再把公函版记接到横纸内；附件画完后恢复
竖页几何，另起完整 A4 纸，把版记按实际高度推到纸面下方，与 PDF 的另页规则一致。
最后一份附件为竖页时仍在附件后接排，不因前面的附件横排而多添一页。

回归 `letter_record_after_landscape_attachment_uses_a_portrait_page_bottom` 检查纸张数量、
竖页尺寸、版记只出现一次及其位置；`letter_record_landscape_preview_sample`（ignored）
生成 `tmp/preview-samples/letter-record-after-landscape.png` 供目视检查。


### 2026-10-30 标准词库身份修复

公函普通／联合版记改为复用 `record-row` 测量实际折行高度；同名单位逐级补前缀后长名称不会越过底线，短单行保留原几何。专门样张为 `typst_samples_identity`，完整交接见 `docs/vocabulary-identity-design.md` 第十节。


## 单独发文的承办版记（2026-11-19）

预览、Word 和 PDF 逐行排入承办信息，份号清单按各行承办单位的顺序生成。
旧稿原有承办信息作为首行，续行独立保存。候选优先列出发文单位及其下级。
Typst 量版记时把续行和实际折行的高度一起计入，样张见 `letter-single-responsible`。
