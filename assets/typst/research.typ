// 研究报告模板（Typst 引擎）。
//
// 数据来自 /doc.json，由 mdx 的 typst_research 整理、src/export/typst/research.rs 补上
// 字体名与公式 SVG：章节号、图表号、文框号、列表序号都已算好，这里只负责排。版式对照
// mdx 的 md2tex.cls 与 template.tex，凡标「实测」的数值都是对着内置 Tectonic 的 PDF 量
// 出来的落点，改动前先跑对照测试（见 docs/typst-engine.md）。
//
// 坐标约定：竖向位置未特别说明的，都是「相对版心顶」的基线位置（mm）；pt 是 PostScript
// 点（bp），TeX 的 pt 另记为 texpt。

#let doc = json("/doc.json")
#let F = doc.fonts
#let terminal = doc.at("terminal", default: false)
#let official = doc.at("official", default: false)
#let dark = terminal and doc.at("dark", default: false)
// 封面版式：auto 跟随正文版式（终端正文用终端封面，其余用经典封面）；
// 新封面一律白底黑字打印友好，只换封面画法，页码/分页/正文仍由正文版式决定。
#let cover-style = doc.at("cover-style", default: "auto")
#let cover-kind = if cover-style == "auto" { if terminal { "terminal" } else { "classic" } } else { cover-style }
#let ink = if dark { rgb("#E7EDF0") } else { black }
#let accent = if dark { rgb("#FFBD59") } else { rgb("#B53D30") }
#let cyan = if dark { rgb("#8DDAE9") } else { rgb("#365563") }
#let panel = if dark { rgb("#1C2831") } else { rgb("#F4F5F5") }
#let rule = if dark { rgb("#507A88") } else { rgb("#A0ADB3") }

// ---------------- 版式常量（md2tex.cls） ----------------
#let texpt = 25.4mm / 72.27

// 插图按文件内容识别格式：Typst 给路径时按扩展名定格式，扩展名写错（PNG 存成 .jpg）
// 就解码失败；先读成字节再交给 image，格式由文件头决定。
#let local-image(src, ..args) = image(read(src, encoding: none), ..args)
// 公文格式走普通公文版式：仿宋三号 16pt、28.98pt 行距（与 gongwen.typ 同源）。
#let pitch = if official { 28.98 * texpt } else { 24 * texpt }
#let body-size = if official { 16pt } else { 14pt }
// 公文格式行内括号四号（比正文小一号）；独立成行与普通研究模板都随正文字号。
#let paren-size = if official { 14pt } else { body-size }
#let top-edge = if official { 0.85 * body-size } else { 11.59pt }
#let bottom-edge = body-size - top-edge
#let text-w = 156mm
#let text-h = 225mm
#let top-m = 37mm
#let inner-m = 28mm
#let outer-m = 26mm
#let flow-probe(kind, line: none) = context {
  [#metadata((kind: kind, line: line, page: here().position().page))<gw-flow>]
}
// 页码盒：fancyhdr 的 \headwidth 取的是 geometry 生效前的版心宽，页码因此不在版心正中，
// 奇数页以版心左缘、偶数页以版心右缘为准（实测）。
#let number-half = 75.57mm
#let number-base = 8.89mm                  // 页码基线在版心底下（实测）

// ---------------- 字体 ----------------
// 西文与数字一律 TeX Gyre Termes，只管拉丁字母（引号、破折号这些中西共用的符号归
// 中文字体，与 xeCJK 的分类一致）。标题类（黑体：章节、部分、目录章条目、
// 文框标题、封面黑体字；封面小标宋大标题）用 Termes Bold，见 heavy；其余 Regular，
// 正文里的 **加粗** 另走 fake-bold-cjk。
// 字体角色在应用内是字符串，导出的 Typst 包里是一串系统字体别名。chain 把两种取值
// 统一成数组；latin-families 按别名逐个生成 covers 字典（Typst 逐名回退）。
#let chain(x) = if type(x) == array { x } else { (x,) }
#let latin-families(x) = chain(x).map(n => (name: n, covers: "latin-in-cjk"))
#let latin = latin-families(if terminal { F.mono } else { F.latin })
// 研究报告经典/终端的角色字体（封面与目录沿用这一套）。
#let song = (..latin, ..chain(if terminal { F.hei } else { F.song }), ..chain(F.fallback))
#let kai = (..latin, ..chain(if terminal { F.hei } else { F.kai }), ..chain(F.fallback))
#let hei = (..latin, ..chain(F.hei), ..chain(F.fallback))
#let xbs = (..latin, ..chain(if terminal { F.hei } else { F.xbs }), ..chain(F.fallback))
// 公文格式的角色字体：与 gongwen.typ 一致，不垫 Termes，西文数字用各字体自带字面。
#let fs = if official {
  (..chain(F.at("fangsong", default: F.song)), ..chain(F.fallback))
} else { song }
#let o-kai = if official { (..chain(F.kai), ..chain(F.fallback)) } else { kai }
#let o-hei = if official { (..chain(F.hei), ..chain(F.fallback)) } else { hei }
#let o-xbs = if official { (..chain(F.xbs), ..chain(F.fallback)) } else { xbs }
// 页码：公文格式下数字用宋体拉丁子集，再落到书宋；研究报告沿用 Termes。
#let o-pagesong = (..chain(F.at("page_latin", default: F.song)), ..chain(F.song), ..chain(F.fallback))
// 标题类文字：西文落到 Termes Bold（中文字体只有常规字重，不受影响）。
#let heavy(font, ..args, body) = text(font: font, weight: "bold", ..args, body)
#let mono = (..latin-families(F.mono), ..chain(if terminal { F.hei } else { F.kai }), ..chain(F.fallback))
// 终端封面固定使用终端字体链（西文等宽 + 黑体），不随正文模板切换。
#let term-latin = latin-families(F.mono)
#let term-font = (..term-latin, ..chain(F.hei), ..chain(F.fallback))
// 代码（行内代码与代码块）：等宽字体管全部 ASCII——`latin-in-cjk` 会把 `[`、`<` 这类
// 标点让给中文字体，代码里的方括号就成了全角宽；关掉 JetBrains Mono 的编程连字，
// `<!--`、`-->` 原样印出，不变成箭头。中文仍回退到楷体（终端主题黑体）。
#let code-font = (..chain(F.mono), ..chain(if terminal { F.hei } else { F.kai }), ..chain(F.fallback))
#let code-text(..args, body) = text(font: code-font, features: (calt: 0), ligatures: false, ..args, body)

// ---------------- 行内片段 ----------------
// 加粗：西文换 Termes Bold，汉字描边伪粗（xeCJK AutoFakeBold，只作用于中文字体）。
#let fake-bold-cjk(c) = {
  show regex("[^\u{0}-\u{24F}]+"): it => context text(stroke: 0.02857em + text.fill, it)
  text(weight: "bold", c)
}

#let math-box(r) = {
  if "err" in r { return text(font: mono, r.v) }
  box(width: r.w * 1em, height: (r.h + r.dp) * 1em, baseline: r.dp * 1em,
    // 图片放进 place 时按行内元素排、底边贴基线；外面再套一个定高的 box 才落在 dy 处。
    place(top + left, dx: -r.pad * 1em, dy: -r.pad * 1em,
      box(height: (r.h + r.dp + 2 * r.pad) * 1em, image(r.f, width: (r.w + 2 * r.pad) * 1em))))
}

#let ref-run(id) = context {
  let found = query(label(id))
  if found.len() > 0 { link(label(id), found.first().value) } else { text(fill: red, id) }
}

// 上标文献序号：与正文脚注号同一字号、同一高度（实测值见下方脚注一节）。整组用 Termes：
// 区间的连接号（en dash）按中西共用符号会落到中文字体，在上标里显得又宽又散。
#let cite-super(c) = super(typographic: false, baseline: -5.07pt, size: 10.5pt, text(font: F.latin, c))

// 汉字（不含标点）：xeCJK 在它与西文之间插 CJKecglue。
#let cjk-start(r) = r != none and r.t == "s" and r.v.len() > 0 and r.v.clusters().first().match(regex("^[\p{Han}]")) != none
#let cjk-end(r) = r != none and r.t == "s" and r.v.len() > 0 and r.v.clusters().last().match(regex("^[\p{Han}]")) != none

// 花脸稿：删除的字红色加删除线，新增的字套蓝框（与公文模板同一套画法）。
#let del-color = if dark { rgb("#FF9292") } else { rgb("#C00000") }
#let add-color = if dark { rgb("#8CCEFF") } else { rgb("#1F4E9E") }
#let del-mark(c) = text(fill: del-color, strike(stroke: 0.6pt + del-color, offset: -0.32em, c))
#let add-mark(c) = h(2pt) + highlight(fill: none, stroke: 0.5pt + add-color, top-edge: 0.96em,
  bottom-edge: -0.24em, extent: 1.5pt, c) + h(2pt)

#let runs(rs) = {
  for (i, r) in rs.enumerate() {
    let prev = if i > 0 { rs.at(i - 1) } else { none }
    let next = rs.at(i + 1, default: none)
    let piece = if r.t == "s" { r.v }
    // 生成编号统一留四分之一字间距，并与后文相连，不能孤悬在行尾。
    // 编号是独立片段，正文里的括注、数字和标题编号不受影响。
    else if r.t == "list-label" { box(r.v + h(0.25em)) + "\u{2060}" }
    else if r.t == "b" { fake-bold-cjk(runs(r.c)) }
    else if r.t == "i" { text(font: if official { o-kai } else { kai }, runs(r.c)) }
    else if r.t == "paren" {
      text(font: if official { o-kai } else { kai },
        size: if r.at("inline", default: false) { paren-size } else { body-size },
        runs(r.c))
    }
    // 楷体容器里的行内强调：黑体、不加粗不斜体（终端沿用等宽黑体字面 kai）。
    else if r.t == "hk" { text(font: if terminal { kai } else { o-hei }, runs(r.c)) }
    else if r.t == "code" { code-text(r.v) }
    else if r.t == "link" { link(r.url, text(fill: if terminal { cyan } else { blue }, r.v)) }
    else if r.t == "img" {
      box(local-image(r.src, width: text-w, ..if r.page != none { (page: r.page) }))
    }
    // \ref 的编号紧贴汉字（hyperref 的链接盒挡住了 CJKecglue）。
    else if r.t == "ref" { box(ref-run(r.id)) }
    else if r.t == "cite" {
      let narrative = r.at("n", default: false)
      if narrative and r.keys.first() not in doc.text_cites {
        // 键不在文献库里的 `@key` 不是引用，是正文碰巧写的 `@`：原样印。
        "@" + r.keys.first()
      } else {
        let numbers = if doc.bibliography { r.keys.map(k => cite(label(k))).join() } else { "[" + r.keys.join(",") + "]" }
        if narrative {
          // 叙述式（“见文献[1]”）：序号作句子成分，与正文平排；方括号与前后汉字之间
          // 有 CJKecglue（Termes 词间空）。
          if cjk-end(prev) { h(0.25em) }
          numbers
          if cjk-start(next) { h(0.25em) }
        } else {
          cite-super(numbers)
        }
      }
    }
    else if r.t == "fn" { footnote(r.v) }
    else if r.t == "math" { math-box(r) }
    let m = r.at("m", default: none)
    if m == "del" { del-mark(piece) } else if m == "add" { add-mark(piece) } else { piece }
  }
}

// 文献引用：GB/T 7714 顺序编码。hayagriva 的样式整组标成上标，这里一律先去掉，
// 上标由 cite-super 统一加：`[@key]` 整组上标、字号与位置同脚注号，紧贴前一个字，
// 不加 CJKecglue；叙述式 `@key` 与正文平排。同组的几个 cite 紧挨着，Typst 并成一组，
// 由样式排序、压缩成 [1–3]、[2,4]。
#show cite: it => { show super: s => s.body; it }

// 交叉引用的落点：编号存在零高的 metadata 里，引用处查出来印。
#let anchor(id, number) = if id != none { [#metadata(number)#label(id)] }

// ---------------- 页码 ----------------
// \clearemptydoublepage：在上一页末尾放一个零高的 <gw-clear>，再另起奇数页。标记所在页
// 是奇数页时，中间插进来的空白页不印页码。\pagenumbering / \setcounter{page} 跟着这个
// 标记走（num：样式与起始值），从它之后的第一个奇数页起算；目录之后的 "resume" 接着
// 目录之前的页号往下数。封面在第一个页码段之前，不印页码。
#let next-odd(m) = if calc.odd(m) { m + 2 } else { m + 1 }
#let page-segments() = {
  let out = ()
  let prev = none
  let toc-start = none
  for m in query(<gw-clear>) {
    let num = m.value
    if num == none { continue }
    let first = if official { m.location().page() + 1 } else { next-odd(m.location().page()) }
    let start = if num.start == "resume" {
      if prev == none or toc-start == none { 1 } else { prev.start + (toc-start - prev.first) }
    } else { num.start }
    if num.style == "I" { toc-start = first } else { prev = (start: start, first: first) }
    out.push((first: first, start: start, style: num.style))
  }
  out
}
#let page-label(p, segments) = {
  let seg = segments.filter(s => s.first <= p)
  if seg.len() == 0 { return none }
  let s = seg.last()
  numbering(s.style, s.start + (p - s.first))
}
#let blank-page(p) = if official { false } else { query(<gw-clear>).any(m => {
  let at = m.location().page()
  at == p - 1 and calc.odd(at)
}) }

#let page-number = context {
  let p = here().page()
  let label = if blank-page(p) { none } else { page-label(p, page-segments()) }
  if label != none {
    if official {
      // 与 gongwen.typ 的 page-number-text 一致：仿宋四号破折号 + 宋体数字，版心下 30pt。
      place(top + left, dx: inner-m, dy: top-m + text-h + 30 * texpt,
        box(width: text-w, align(center, text(font: fs, size: 14pt, tracking: 0pt,
          top-edge: "baseline", bottom-edge: "baseline",
          [—#h(0.5em)#text(font: o-pagesong, str(label))#h(0.5em)—]))))
    } else {
      let x = if calc.odd(p) { inner-m + number-half } else { 210mm - inner-m - number-half }
      place(top + left, dx: x - 50mm, dy: top-m + text-h + number-base,
        box(width: 100mm, align(center, text(font: song, size: 14pt, top-edge: "baseline",
          bottom-edge: "baseline", [—#h(0.25em)#label#h(0.25em)—]))))
    }
  }
}

// \cleardoublepage：另起奇数页，中间的空白页照印页码。
#let clear-double() = pagebreak(weak: true, to: "odd")
#let clear-empty(num: none) = {
  block(height: 0pt, spacing: 0pt, [#metadata(num)<gw-clear>])
  if official { pagebreak(weak: true) } else { pagebreak(to: "odd") }
}
#let front = doc.blocks.len() > 0 and doc.blocks.first().k == "front"

// 研究终端：整页方格底纹、图框、真实元数据栏。装饰位于页边，不覆盖正文。
#let terminal-paper = context {
  let p = here().page()
  let total = counter(page).final().first()
  let logical = if blank-page(p) { none } else { page-label(p, page-segments()) }
  let grid-color = if dark { rgb("#1C2931") } else { rgb("#EDF0F1") }
  for i in range(0, 43) {
    place(top + left, dx: i * 5mm, line(start: (0pt, 0pt), end: (0pt, 297mm), stroke: 0.2pt + grid-color))
  }
  for i in range(0, 60) {
    place(top + left, dy: i * 5mm, line(length: 210mm, stroke: 0.2pt + grid-color))
  }
  place(top + left, dx: 15mm, dy: 12mm, rect(width: 180mm, height: 273mm, fill: none, stroke: 0.5pt + rule))
  place(top + left, dx: 18mm, dy: 16mm, box(width: 174mm, text(font: term-font, size: 8pt, fill: cyan,
    grid(columns: (1fr, auto), gutter: 5mm, doc.cover.doc-type, doc.cover.number))))
  place(top + left, dx: 15mm, dy: 25mm, line(length: 180mm, stroke: 0.5pt + rule))
  place(top + left, dx: 15mm, dy: 275mm, line(length: 180mm, stroke: 0.5pt + rule))
  place(top + left, dx: 18mm, dy: 279mm, box(width: 174mm, text(font: term-font, size: 8pt, fill: cyan,
    grid(columns: (1fr, auto, auto), gutter: 5mm, doc.cover.version,
      if logical != none { [P #logical] }, [#p / #total]))))
}

// 终端封面即使正文不是终端版式，也在封面页保留终端方框图（只作用于首页）。
#let page-background = context {
  let p = here().page()
  if terminal or (p == 1 and cover-kind == "terminal") { terminal-paper } else { page-number }
}

#set page(paper: "a4", binding: left,
  margin: (inside: inner-m, outside: outer-m, top: top-m, bottom: 297mm - top-m - text-h),
  fill: if dark { rgb("#141B21") } else { white },
  background: page-background)

#set text(font: if official { fs } else { song }, fill: ink, size: body-size, lang: "zh", region: "cn", top-edge: top-edge,
  // 正文逐行利用页尾空间；标题单挂交给实测审校提示，供人工精调。
  bottom-edge: -bottom-edge, overhang: false, tracking: 0pt, hyphenate: true,
  cjk-latin-spacing: if official { none } else { auto },
  costs: (runt: 0%, orphan: 0%, widow: 0%))
#set par(justify: true, leading: pitch - body-size, spacing: pitch - body-size,
  justification-limits: (tracking: (min: 0pt, max: (if official { 0.08 } else { 0.02 }) * pitch)),
  first-line-indent: (amount: 2em, all: true))
#set block(spacing: pitch - body-size)

// 脚注：小五号的 \footnotesize（7.5pt），正文里的脚注号 10.5pt 上标（实测）。
#set footnote(numbering: "1")
#show footnote: it => {
  let n = counter(footnote).at(it.location()).first()
  link(it.location(), super(baseline: -5.07pt, size: 10.5pt, text(font: latin, str(n))))
}
// 实测：脚注线在正文末行字身下缘下 1.96mm，脚注基线在线下 3.21mm。
#set footnote.entry(separator: line(length: 0.4 * text-w, stroke: 0.4 * texpt),
  clearance: 1.8mm, gap: 3.21mm - 0.66 * 7.5pt - 0.62mm, indent: 0pt)
#show footnote.entry: it => {
  set text(size: 7.5pt, top-edge: "cap-height", bottom-edge: -3.06pt)
  set par(first-line-indent: 0pt, leading: 9 * texpt - 7.5pt, justify: true)
  let n = counter(footnote).at(it.note.location()).first()
  h(10.5pt) + super(baseline: -2.72pt, size: 4.98pt, text(font: latin, str(n))) + it.note.body
}

// ---------------- 标题 ----------------
// 目录条目：每个进目录的标题前放一个 <gw-toc>，目录按它们的页码排。
#let toc-entry(kind, prefix, text) = [#metadata((kind: kind, prefix: prefix, text: text))<gw-toc>]

// PDF 书签：一个看不见、不占地方的 heading（版面上的标题另排，免得 heading 自带的字号
// 与字重掺进来）。
#let bookmark(level, body) = place(hide(heading(level: level, outlined: false, bookmarked: true, body)))
#set heading(numbering: none)

// 行末的全角标点：Typst 会把它压掉半个字，居中、居右的行因此偏出去；xeCJK 不压。
// 行末补一个空盒子挡住。
#let keep-end = box()

// 在给定基线排一行居中的字：字身上缘固定在基线上 1em，公式不超过 1em 就不会把行撑低。
#let centered-at(y, body) = place(top + left, dy: y - 1em, box(width: text-w, align(center,
  text(top-edge: 1em, bottom-edge: "baseline", body + keep-end))))

// 章（ctexbook \chapter）：另起奇数页，小二黑体居中，「第1章」与题名间空一字。
// 实测：章题基线在版心顶下 28.71mm，其后第一行基线 51.20mm。
#let chapter-top = 28.71mm
#let chapter-next = 51.20mm
// 终端的编号是独立构件：章用圆形气泡，目录及不编号章用方形签牌。
#let terminal-dash() = line(length: 100%, stroke: (paint: rule, thickness: 0.45pt, dash: "dashed"))
#let terminal-badge(value, size: 15mm, round: false, font-size: 19pt) = {
  let body = align(center + horizon, text(font: mono, fill: accent, weight: "bold", size: font-size,
    top-edge: "cap-height", bottom-edge: "baseline", value))
  if round { circle(radius: size / 2, inset: 0pt, fill: none, stroke: 1pt + accent, body) }
  else { rect(width: size, height: size, inset: 0pt, fill: none, stroke: 1pt + accent, body) }
}
#let terminal-stamp(body) = block(spacing: 0pt, {
  set par(first-line-indent: 0pt, justify: false)
  box(line(length: 7mm, stroke: 0.7pt + accent))
  h(3mm)
  text(font: mono, size: 8pt, fill: cyan, body)
})
#let terminal-id(number) = if number == none { "※" } else if number.match(regex("^[0-9]+$")) != none {
  if int(number) < 10 { "0" + number } else { number }
} else { number }
#let terminal-heading(body, prefix: none, number: none, badge: "※", stamp: "RESEARCH / 研究报告") = block(
  width: 100%, above: 8mm, below: 0pt, breakable: false, {
    set block(spacing: 0pt)
    set par(first-line-indent: 0pt, justify: false, leading: 7pt, spacing: 0pt)
    terminal-stamp(if prefix != none { prefix + " / CHAPTER " + terminal-id(number) } else { stamp })
    v(7mm)
    grid(columns: (15mm, 1fr), column-gutter: 5mm, align: horizon,
      terminal-badge(if number != none { terminal-id(number) } else { badge }, round: number != none),
      heavy(hei, size: 25pt, top-edge: "bounds", bottom-edge: "bounds", body))
    v(9mm)
    terminal-dash()
    v(10mm, weak: false)
  })
#let chapter-block(prefix, body, level: 2, pre: none, number: none) = {
  let pre = { place(flow-probe("boundary")); pre }
  let title = if prefix != none { prefix + h(1em) + body } else { body }
  if official {
    // 公文格式：摘要、参考文献等不编号章按公文层级标题排，不另起章页。
    return block(breakable: false, above: pitch - body-size, below: pitch - body-size, {
      pre
      bookmark(level, title)
      par(flow-probe("heading") + text(font: o-hei, size: body-size, title) + flow-probe("tail"))
    })
  }
  if terminal {
    return {
      clear-double()
      block(width: 100%, spacing: 0pt, {
        pre
        bookmark(level, title)
        terminal-heading(body, prefix: prefix, number: number)
      })
    }
  }
  clear-double()
  block(height: chapter-next - top-edge, width: 100%, spacing: 0pt, {
    pre
    bookmark(level, title)
    set text(font: hei, weight: "bold", size: 18pt)
    centered-at(chapter-top, title)
  })
}

#let chapter-prefix(p) = {
  // 「第1章」：汉字与数字之间是黑体的词间空（xeCJK CJKecglue）。
  let digits = p.match(regex("[0-9A-Z]+"))
  if digits == none { return p }
  p.slice(0, digits.start) + h(0.304em) + digits.text + if digits.end < p.len() { h(0.304em) + p.slice(digits.end) }
}

#let chapter(b, id: none) = {
  if official {
    let pre = {
      if b.toc { toc-entry("chapter", b.prefix, b.text) }
      if b.number != none { counter(footnote).update(0) }
    }
    let title = if b.prefix != none { b.prefix + runs(b.text) } else { runs(b.text) }
    block(breakable: false, above: pitch - body-size, below: pitch - body-size, {
      pre
      bookmark(2, title)
      par(flow-probe("heading") + text(font: o-hei, size: body-size, title) + flow-probe("tail"))
    })
    anchor(b.label, b.number)
    return
  }
  let prefix = if b.prefix != none { chapter-prefix(b.prefix) } else { none }
  let pre = {
    if terminal { [#metadata(none)#label(id)] }
    if b.toc { toc-entry("chapter", b.prefix, b.text) }
    if b.number != none { counter(footnote).update(0) }
  }
  chapter-block(if terminal { b.prefix } else { prefix }, runs(b.text), pre: pre, number: b.number)
  anchor(b.label, b.number)
}

// 节（titlesec）：缩进两字，黑体四号，编号与题名空半字，前后不加距离。
// 紧跟在章题之后不再加段距（章题块已经量到下一行基线）；紧跟表格时实测比正文多空 1.83mm。
#let section(b, prev: none) = {
  if b.toc and b.level == 1 { toc-entry("section", b.number, b.text) }
  if official {
    let level = b.level
    // source ### → 楷体，####/##### → 仿宋加粗（与普通公文二至四级标题一致）。
    let font = if level == 1 { o-kai } else { fs }
    let bold = level >= 2
    let num = if b.number != none { b.number } else { "" }
    let title = runs(b.text)
    let body = if bold {
      let c = text(font: font, num + title)
      context text(stroke: 0.02857em + text.fill, c)
    } else {
      text(font: font, num + title)
    }
    block(breakable: false, above: pitch - body-size, below: pitch - body-size, {
      bookmark(level + 1, num + title)
      par(flow-probe("heading") + body + flow-probe("tail"))
    })
    anchor(b.label, b.number)
    return
  }
  let num = if b.number != none { b.number + h(0.5em) }
  if terminal {
    block(breakable: false, above: if prev == "chapter" { 0pt } else { 6mm }, below: 4mm, {
      bookmark(b.level + 2, num + runs(b.text))
      set par(first-line-indent: 0pt, justify: false)
      {
        if b.level == 1 and prev != "chapter" { terminal-dash(); v(4mm) }
        grid(columns: (auto, 1fr), column-gutter: 4mm, align: horizon,
          if b.number != none { box(stroke: 0.8pt + accent, inset: (x: 2mm, y: if b.level == 1 { 1.5mm } else { 1mm }), text(font: mono, size: if b.level == 1 { 13pt } else { 11pt }, fill: accent, b.number)) } else { [] },
          heavy(hei, size: if b.level == 1 { 17pt } else if b.level == 2 { 15pt } else { 14pt }, runs(b.text) + flow-probe("heading", line: b.at("line", default: none))))
      }
    })
    anchor(b.label, b.number)
    return
  }
  let above = if prev == "chapter" { 0pt } else if prev == "table" { 10.47mm - top-edge + 1.83mm } else { pitch - body-size }
  block(breakable: false, above: above, below: pitch - body-size, {
    bookmark(b.level + 2, num + runs(b.text))
    par(first-line-indent: 0pt, justify: false, if not terminal { h(2em) } + heavy(hei, fill: if terminal { cyan } else { ink }, num + runs(b.text)) + flow-probe("heading", line: b.at("line", default: none)))
  })
  anchor(b.label, b.number)
}

// 部分（\part）：独占一页，小一黑体居中；book 类在部分页之后另加一张不印页码的空白页。
// 实测「第一部分」基线在版心顶下 77.23mm，题名 94.42mm。
#let part(b, children: (), serial: none) = {
  if official {
    let title = runs(b.text)
    block(breakable: false, above: pitch, below: pitch, {
      toc-entry("part", none, b.text)
      bookmark(1, title)
      par(first-line-indent: 0pt, justify: false, align(center, text(font: o-hei, size: body-size, title)))
    })
    anchor(b.label, b.number)
    return
  }
  clear-double()
  let head = if b.number != none { [第#b.number;部分] }
  if terminal {
    // 明细表只取本部分的章；页码用真正的章节位置查询，不能由样张数字写死。
    block(width: 100%, spacing: 0pt, {
      toc-entry("part", if b.number != none { "第" + b.number + "部分" } else { none }, b.text)
      bookmark(1, if head != none { head + h(1em) } + runs(b.text))
      set par(first-line-indent: 0pt, justify: false)
      v(8mm)
      terminal-stamp("研究分部 / PART " + terminal-id(serial))
      v(12mm)
      grid(columns: (8mm, 1fr), column-gutter: 4mm, align: horizon,
        terminal-badge(if serial != none { "P" + serial } else { "P" }, size: 8mm, font-size: 10pt),
        text(font: mono, size: 10pt, fill: cyan, head))
      v(7mm)
      heavy(hei, size: 30pt, top-edge: "bounds", bottom-edge: "bounds", runs(b.text))
      v(12mm)
      text(font: mono, size: 9pt, fill: cyan, "章节明细 / CHAPTER LIST")
      v(3mm)
      line(length: text-w, stroke: 0.6pt + rule)
      for child in children {
        context {
          let target = query(label(child.id)).first().location()
          let num = page-label(target.page(), page-segments())
          block(width: 100%, above: 3mm, below: 3mm, breakable: false, link(target,
            grid(columns: (10mm, 1fr, auto, 10mm), column-gutter: 3mm, align: horizon,
              terminal-badge(if child.b.number != none { child.b.number } else { "—" }, size: 4mm, font-size: 7pt, round: true),
              text(size: 12pt, runs(child.b.text)),
              text(font: mono, size: 8pt, fill: cyan, "起始"),
              align(right, text(font: mono, size: 10pt, fill: cyan, num)))))
          terminal-dash()
        }
      }
      anchor(b.label, b.number)
    })
    if serial != none {
      // 斜线只填充数字轮廓内部，与参考的线刻部号一致。
      v(1fr)
      align(right, text(font: mono, size: 120pt, weight: "bold", top-edge: "bounds", bottom-edge: "bounds",
        stroke: 0.6pt + cyan, fill: tiling(size: (3mm, 3mm), relative: "parent",
          place(line(start: (0pt, 3mm), end: (3mm, 0pt), stroke: 0.3pt + rule))), terminal-id(serial)))
    }
    clear-empty()
    return
  }
  block(width: 100%, height: 94.42mm, spacing: 0pt, {
    toc-entry("part", if b.number != none { "第" + b.number + "部分" } else { none }, b.text)
    bookmark(1, if head != none { head + h(1em) } + runs(b.text))
    set text(font: hei, weight: "bold", size: 24pt)
    if head != none { centered-at(77.23mm, head) }
    centered-at(94.42mm, runs(b.text))
  })
  anchor(b.label, b.number)
  clear-empty()
}

// ---------------- 正文块 ----------------
#let para(c) = par(flow-probe("body") + runs(c))

#let aligned(b) = {
  let a = if b.align == "center" { center } else { right }
  align(a, par(first-line-indent: 0pt, justify: false, runs(b.c) + keep-end))
}

// 列表（paralist）：一级条目是段落式（asparaenum），⑴ 后退 0.2 字；更深的条目接排在
// 段内（inparaenum），① 后退 0.3 字。
#let list-label(e) = {
  let back = if e.level == 1 { 0.2em } else if e.level == 2 { 0.3em } else { 0em }
  text(font: if official { fs } else { song }, e.label) + h(-back)
}
#let list-par(b) = {
  let first = b.items.first()
  par(flow-probe("body") + b.items.enumerate().map(((i, e)) => {
    if i > 0 { h(0.25em) }
    list-label(e) + runs(e.c)
  }).join())
}

// 表题与图题（caption）：标签与题名统一用正文字体，小四，二者空半字。
// 公文格式下按公文图表题注字号（四号 14pt）。
#let caption-size = if official { 14pt } else { 12pt }
#let caption-line(tag, body) = align(center, par(first-line-indent: 0pt, justify: false,
  text(size: caption-size, top-edge: 0.83em, bottom-edge: -0.17em,
    text(font: if official { fs } else { song }, tag) + h(0.5em)
      + if body != none { text(font: if official { fs } else { song }, body) } + keep-end)))

// ---------------- 表格（longtblr） ----------------
// 表格格拿纯文本判断有没有汉字：纯英文格不做两端对齐，长词断行后不把字母排散。
#let run-plain(r) = {
  if r.t == "s" { r.v }
  else if r.t == "code" or r.t == "link" or r.t == "list-label" { r.v }
  else if "c" in r { r.c.map(run-plain).join(default: "") }
  else { "" }
}
#let col-sep = 6 * texpt
#let rule-w = 0.4 * texpt
#let table-size = if official { 14pt } else { 12pt }
#let table-line = if official { 21pt } else { 18pt }
#let table-widths(cols, total) = {
  let fixed = cols.filter(c => c.kind == "em").map(c => c.v * table-size).sum(default: 0pt)
  let ratio = cols.filter(c => c.kind == "fr").map(c => c.v).sum(default: 0)
  let avail = total - cols.len() * 2 * col-sep - fixed
  cols.map(c => if c.kind == "em" { c.v * table-size + 2 * col-sep } else { avail * c.v / ratio + 2 * col-sep })
}
#let table-serial = counter("gw-table")
// 实测：表题基线距上一行基线 10.46mm，表顶线在表题基线下 2.70mm；表底线到下一行基线
// 10.47mm。
#let table-block(t, prev: none) = {
  table-serial.step()
  let widths = table-widths(t.cols, text-w)
  let n = t.cols.len()
  let al(a) = if a == "l" { left } else if a == "r" { right } else { center }
  let mk(c, header) = {
    let args = (:)
    if c.colspan > 1 { args.colspan = c.colspan }
    if c.rowspan > 1 { args.rowspan = c.rowspan }
    // 单元格里写了 `<br>`：逐行排，行间强制换行（与公文模板 cell-content 同一写法）。
    let body = if "lines" in c { c.lines.map(runs).join(linebreak()) } else { runs(c.c) }
    // 表头：黑体字形；公文格式用公文黑体，研究报告用研究报告黑体。表头 runs 在数据层
    // 已拍平强调标记（只剩 s / math），这里外层字体统一生效，不会再被内层 kai 覆盖。
    if header { body = text(font: if official { o-hei } else { hei }, fill: if terminal { cyan } else { ink }, body) }
    // 序号表的分组行（kai）：只换楷体，字号仍是表格的小四。
    else if c.at("kai", default: false) { body = text(font: if official { o-kai } else { kai }, body) }
    if not header and not c.at("kai", default: false) and c.align == "l" {
      let plain = if "lines" in c { c.lines.map(rs => rs.map(run-plain).join(default: "")).join(default: "") } else { c.c.map(run-plain).join(default: "") }
      body = par(justify: plain.match(regex("[\p{Han}]")) != none, body)
    }
    table.cell(..args, align: al(c.align) + horizon, body)
  }
  let cell-or-skip(c, header) = if c == none { () } else { (mk(c, header),) }
  context {
    let id = "gw-tbl-end-" + str(table-serial.get().first())
    let start = "gw-tbl-start-" + str(table-serial.get().first())
    let tag = [表#h(0.25em)#t.number]
    let body = if t.caption != none { runs(t.caption) }
    // 表题放进表头：跨页时每页重复，续页上缀「（续表）」（tabularray 的 conthead）。
    let caption = table.cell(colspan: n, stroke: none, inset: (x: 0pt, top: 0pt, bottom: 2.70mm - 0.17 * caption-size),
      align: center, context {
        let first = locate(label(start)).page()
        let cont = if here().page() > first { h(0.25em) + [（续表）] }
        text(size: caption-size, top-edge: 0.83em, bottom-edge: -0.17em,
          text(font: if official { fs } else { song }, tag)
          + h(0.5em) + text(font: if official { fs } else { song }, body + cont) + keep-end)
      })
    // 紧跟章题：实测表题基线在版心顶下 53.23mm（章题块量到 51.20mm 处的下一行基线）。
    // 紧跟节标题时实测多空 1.90mm。
    let above = if prev == "chapter" { 53.23mm - (chapter-next - top-edge) - 0.83 * caption-size }
      else if prev == "section" { 10.46mm + 1.90mm - bottom-edge - 0.83 * caption-size }
      else { 10.46mm - bottom-edge - 0.83 * caption-size }
    block(above: above, below: 10.47mm - top-edge, width: 100%, {
      [#metadata(none)#label(start)]
      anchor(t.label, t.number)
      // \fontsize{12bp}{18pt}：每行一个 18pt 的支柱（基线上 0.7、下 0.3）；
      // 公文格式按公文表格四号 14pt / 21pt 行距。
      set text(size: table-size, top-edge: 0.7 * table-line, bottom-edge: -0.3 * table-line,
        hyphenate: true)
      set par(leading: 0pt, spacing: 0pt, first-line-indent: 0pt, justify: false)
      table(
        columns: widths,
        inset: (x: col-sep, y: 2 * texpt + rule-w / 2),
        stroke: rule-w + if terminal { rule } else { black },
        // 没有表题的表不编号（与 Word、预览一致），表头里也就没有表题这一行。
        // 多行表头整组进 table.header，续页一起重复。
        table.header(..if t.number != none { (caption,) }, ..t.rows.slice(0, t.header-rows).map(r => r.map(c => cell-or-skip(c, true)).flatten()).flatten()),
        ..t.rows.slice(t.header-rows).map(r => r.map(c => cell-or-skip(c, false)).flatten()).flatten(),
        // 续表提示（tabularray 的 contfoot）：只在表格还没结束的页上有内容。
        table.footer(repeat: true, table.cell(colspan: n, stroke: none, inset: 0pt, align: right,
          context {
            let end = locate(label(id)).page()
            if here().page() < end { block(above: 0pt, inset: (top: 2 * texpt), text(size: table-size)[下一页继续]) }
          })),
      )
      [#metadata(none)#label(id)]
    })
  }
}

// ---------------- 插图（figure [H]） ----------------
// 实测：图顶距上一行基线 3.07mm，图题基线在图底下 5.67mm，下一行基线距图题基线 13.47mm。
#let figure-block(f) = {
  let w = if f.width != none { f.width * text-w } else { text-w }
  let img = if f.width != none {
    local-image(f.src, width: w, ..if f.page != none { (page: f.page) })
  } else {
    local-image(f.src, width: text-w, height: 0.6 * text-h, fit: "contain", ..if f.page != none { (page: f.page) })
  }
  block(above: 3.07mm - bottom-edge, below: 13.47mm - 0.17 * 12pt - top-edge, width: 100%, breakable: false, {
    align(center, img)
    if f.caption != none {
      v(5.67mm - 0.83 * 12pt - (pitch - body-size), weak: false)
      caption-line([图#h(0.25em)#f.number], f.caption)
    }
    anchor(f.label, f.number)
  })
}

// ---------------- 代码（listings） ----------------
// 等宽 11bp / 16pt，浅灰底、细框、圆角；行号小号灰色排在框外左侧。
#let code-block(b) = {
  let lines = b.text.split("\n")
  block(above: 10 * texpt, below: 10 * texpt, width: 100%, inset: (left: 5 * texpt, right: 10 * texpt),
    block(width: 100%, fill: if terminal { panel } else { rgb(248, 248, 248) }, stroke: 0.4pt + if terminal { rule } else { rgb(220, 220, 220) }, radius: if terminal { 0pt } else { 2pt },
      inset: (left: 15 * texpt, right: 3pt, y: 6 * texpt), {
      set text(font: code-font, features: (calt: 0), ligatures: false, size: 11pt, top-edge: 0.7 * 16 * texpt, bottom-edge: -0.3 * 16 * texpt)
      set par(first-line-indent: 0pt, justify: false, leading: 0pt, spacing: 0pt)
      grid(columns: (0pt, 1fr), row-gutter: 0pt,
        ..lines.enumerate().map(((i, l)) => (
          place(right, dx: -10 * texpt, text(size: 6.5pt, fill: rgb(153, 153, 153), font: latin, str(i + 1))),
          par(l),
        )).flatten())
    }))
}

// ---------------- 公式 ----------------
#let display-math(b) = {
  let m = b.at("m", default: none)
  let body = math-box(b)
  let body = if m == "del" { del-mark(body) } else if m == "add" { box(stroke: 0.5pt + add-color, inset: 3pt, body) } else { body }
  align(center, par(first-line-indent: 0pt, justify: false, body))
}

// ---------------- 引文与文框 ----------------
// 引文（mdxquote）：楷体，左右各缩进两字，首行再缩进两字，前后各空半行；出处靠右。
#let terminal-card-tag(name) = ("引文": "QUOTE", "引理": "LEMMA", "推论": "COROLLARY", "定理": "THEOREM",
  "命题": "PROPOSITION", "专栏": "PANEL", "案例": "CASE", "例子": "EXAMPLE", "做法": "PRACTICE").at(name, default: name)
// 卡片仍可跨页：上角标跟首片、下角标跟末片，不把长引文锁成不可拆的盒子。
#let terminal-card(name, number: none, title: (), body) = block(width: 100%, above: 5mm, below: 5mm,
  fill: panel, stroke: 0.5pt + rule, inset: 4mm, {
    set block(spacing: 0pt)
    set text(font: hei, size: 12pt, top-edge: "cap-height", bottom-edge: "baseline")
    set par(first-line-indent: 0pt, justify: false, leading: 8pt, spacing: 3mm)
    place(top + left, dx: -4mm, dy: -4mm, {
      place(line(start: (0pt, 3.6mm), end: (0pt, 0pt), stroke: 1.2pt + accent))
      place(line(length: 3.6mm, stroke: 1.2pt + accent))
    })
    block(sticky: true, grid(columns: (1fr, auto), column-gutter: 4mm, align: top,
      heavy(hei, name + if number != none { h(0.5em) + text(font: mono, fill: accent, number) }
        + if title.len() > 0 { h(0.8em) + runs(title) }),
      box(stroke: 0.4pt + rule, inset: (x: 1mm, y: 0.6mm), text(font: mono, size: 7pt, fill: cyan, terminal-card-tag(name)))))
    v(3mm, weak: false)
    body
    block(height: 0pt, width: 100%, above: 0pt, below: 0pt, {
      place(top + right, dx: 4mm, dy: 4mm, {
        place(line(start: (-3.6mm, 0pt), end: (0pt, 0pt), stroke: 1.2pt + accent))
        place(line(start: (0pt, -3.6mm), end: (0pt, 0pt), stroke: 1.2pt + accent))
      })
    })
  })
#let quote-block(b) = {
  if terminal {
    return terminal-card("引文", {
      for l in b.items {
        if l.k == "source" { align(right, par(runs(l.c))) }
        else if l.k == "math" { display-math(l) }
        else if l.k == "list" { par(text(font: mono, l.label) + h(0.3em) + runs(l.c)) }
        else { par(runs(l.c)) }
      }
    })
  }
  block(above: 0.5 * pitch + (pitch - body-size), below: 0.5 * pitch + (pitch - body-size),
  inset: (left: 2em, right: 2em), width: 100%, {
  set text(font: kai)
  for l in b.items {
    if l.k == "source" { align(right, par(first-line-indent: 0pt, justify: false, runs(l.c))) }
    else if l.k == "math" { display-math(l) }
    else if l.k == "list" { par(text(font: song, l.label) + h(-0.2em) + runs(l.c)) }
    else { par(runs(l.c)) }
  }
})
}

// 文框（mdxboxtblr）：0.6pt 细框、浅灰底，标题行黑体居中，内文楷体小四、一行一格。
// 实测：标题行基线在框顶下 6.01mm，行距 8.44mm，末行基线到框底 5.45mm。
#let box-block(b, prev: none) = {
  if terminal {
    return terminal-card(b.name, number: b.number, title: b.title, {
      anchor(b.label, b.number)
      for l in b.items {
        if l.k == "math" { align(center, par(math-box(l))) }
        else if l.k == "list" { par(text(font: mono, l.label) + h(0.3em) + runs(l.c)) }
        else { par(runs(l.c)) }
      }
    })
  }
  let title = heavy(hei, b.name + h(0.5em) + b.number + h(1em) + runs(b.title))
  // 实测：框顶距上一行基线 5.10mm，框底到下一行基线 8.43mm；两框相接时框间 8.85mm
  // （tabularray 的 presep 与 postsep 相加）。
  // 落在页首时框顶仍在版心顶下 3.62mm（TeX 的 presep 前有 \label，不会被页首吃掉）：
  // 这一段放进框外的块里，块前距相应减掉。
  let keep = if prev == "chapter" { 0mm } else { 3.62mm }
  let above = if prev == "box" { 8.85mm } else if prev == "chapter" { 5.10mm - bottom-edge - 3.62mm } else { 5.10mm - bottom-edge }
  block(above: above - keep, below: 8.43mm - top-edge, width: 100%, {
  v(keep, weak: false)
  block(above: 0pt, below: 0pt, width: 100%,
    fill: if terminal { panel } else { luma(93%) }, stroke: 0.6pt + if terminal { accent } else { black }, inset: (x: 1em + 0.6pt, top: 6.01mm - 0.83 * 12pt, bottom: 5.45mm - 0.17 * 12pt), {
    set text(size: 12pt, font: kai, top-edge: 0.83em, bottom-edge: -0.17em)
    set par(first-line-indent: 0pt, leading: 8.44mm - 12pt, spacing: 8.44mm - 12pt, justify: true)
    anchor(b.label, b.number)
    align(if terminal { left } else { center }, par(justify: false, text(fill: if terminal { accent } else { ink }, title)))
    for l in b.items {
      if l.k == "math" { align(center, par(math-box(l))) }
      else if l.k == "list" { par(h(2em) + text(font: song, l.label) + h(-0.2em) + runs(l.c)) }
      else { par(h(2em) + runs(l.c)) }
    }
  })
  })
}

// ---------------- 参考文献 ----------------
#let bib-block(b) = {
  if b.titled { chapter-block(none, [参考文献]) }
  // 条目之间实测比行距多 2.80mm（gbt7714 的 \itemsep）。
  set par(first-line-indent: 0pt, spacing: pitch - body-size - 0.69mm)
  block(above: 0pt, bibliography("/references.bib", title: none, style: "gb-7714-2015-numeric"))
}

// ---------------- 摘要、目录 ----------------
#let abstract(b, render) = {
  chapter-block(none, [摘要], pre: toc-entry("chapter", none, ((t: "s", v: "摘要"),)))
  render(b.blocks)
}

// 目录：标题小二黑体居中；章条目黑体、页码 Termes 加粗；节条目缩进、带点线。
// 实测：标题基线在版心顶下 29.52mm，首条目基线 52.02mm。
#let toc-block() = {
  clear-empty(num: (style: "I", start: 1))
  context {
    if terminal {
      block(width: 100%, spacing: 0pt, {
        bookmark(2, [目录])
        terminal-heading([目录], badge: "BOM", stamp: "CONTENTS / 研究目录")
      })
    } else { block(height: 52.02mm - top-edge, width: 100%, spacing: 0pt, {
      bookmark(2, [目录])
      set text(font: hei, weight: "bold", size: 18pt)
      centered-at(29.52mm, [目录])
    }) }
    let segments = page-segments()
    set par(first-line-indent: 0pt, justify: false)
    for e in query(<gw-toc>) {
      let p = e.location().page()
      let num = page-label(p, segments)
      let v = e.value
      let target = e.location()
      if terminal {
        let part = v.kind == "part"
        let section = v.kind == "section"
        let indent = if part { 0mm } else if section { 14mm } else { 0mm }
        let mark = if part {
          let parts = doc.blocks.filter(b => b.k == "part" and b.number != none)
          let indices = parts.enumerate().filter(((i, b)) => "第" + b.number + "部分" == v.prefix)
          text(font: mono, size: 11pt, fill: accent, "PART " + if indices.len() > 0 { str(indices.first().first() + 1) } else { "—" })
        } else if section { text(font: mono, fill: cyan, size: 10pt, v.prefix) }
        else {
          let number = if v.prefix != none { v.prefix.match(regex("[0-9A-Z]+")) } else { none }
          terminal-badge(if number != none { number.text } else { "—" }, size: 4mm, round: true, font-size: 7pt)
        }
        block(width: 100%, inset: (left: indent), above: if section { 0pt } else { 4mm }, below: 1.8mm, breakable: false,
          link(target, grid(columns: (if part { 22mm } else { 14mm }, 1fr), align: horizon, {
            mark
          }, par({
            text(font: hei, size: 12pt, weight: if section { "regular" } else { "bold" }, runs(v.text))
            box(width: 1fr, repeat(gap: 1.5mm, justify: false, text(fill: rule, ".")))
            h(2mm)
            box(width: 8mm, align(right, text(font: mono, size: 10pt, fill: cyan, num)))
          }))))
        if part { line(length: text-w, stroke: 0.5pt + rule) }
        continue
      }
      if v.kind == "section" {
        let prefix = if v.prefix != none {
          if official { v.prefix } else { v.prefix + h(0.5em) }
        }
        par(link(target, h(15.75pt) + prefix + runs(v.text)
          + box(width: 1fr, repeat(gap: 10.5pt - 0.25em, justify: false)[.]) + h(1.5em)
          + box(width: 1.55em, align(right, text(font: if official { o-pagesong } else { latin }, num)))))
      } else {
        let label = if v.prefix != none {
          if official { v.prefix } else { chapter-prefix(v.prefix) + h(0.8em) }
        }
        par(link(target, heavy(hei, label + runs(v.text)) + h(1fr)
          + text(font: if official { o-pagesong } else { latin }, weight: if official { "regular" } else { "bold" },
            num)))
      }
    }
  }
}

// ---------------- 封面（template.tex 的 titlepage） ----------------
// 横向压窄：只压字宽、字高不变，与公文模板同一实现。先按自然宽度排成一行再压；
// 外层再包 box——scale(reflow) 是块级元素，直接放进段落会被丢掉。
#let squeeze(s, body) = if s >= 1 { body } else {
  context {
    let w = measure(body).width
    box(scale(x: s * 100%, reflow: true, box(width: w, body)))
  }
}
// 封面密级统一三号（16pt），各款封面共用。
#let cover-security-size = 16pt
// 位置按距页面左上角的毫米数（TikZ 节点 anchor=north：节点顶即字形上缘）。
// 终端封面沿用文件类型的语义，不虚构摘要、图表、英译名或机构资料。
#let terminal-cover() = {
  let c = doc.cover
  let at(y, body) = place(top + left, dy: y, box(width: text-w, body))
  set text(font: term-font, fill: ink)
  set par(first-line-indent: 0pt, justify: false)
  at(4mm, text(font: term-font, size: 10pt, fill: cyan, "RESEARCH / 研究终端"))
  at(22mm, block(fill: accent, inset: (x: 3mm, y: 2mm), text(font: term-font, fill: if dark { rgb("#141B21") } else { white }, size: 14pt, c.doc-type)))
  if c.ident != "" { at(40mm, text(size: 12pt, fill: cyan, c.ident)) }
  at(58mm, {
    let scale = c.at("scale", default: 1)
    heavy(term-font, size: 28pt, top-edge: "bounds", bottom-edge: "bounds",
      par(leading: 12pt, c.title.map(line => squeeze(scale, runs(line))).join(linebreak())))
    if c.original != "" { v(6mm); text(size: 12pt, c.original) }
  })
  at(118mm, line(length: text-w, stroke: 1pt + accent))
  at(128mm, {
    text(font: term-font, size: 10pt, fill: cyan, "CONTENTS / 研究结构")
    v(4mm)
    let chapters = doc.blocks.filter(b => b.k == "chapter")
    for b in chapters.slice(0, calc.min(5, chapters.len())) {
      block(spacing: 2mm, text(size: 12pt, {
        text(font: term-font, fill: accent, if b.prefix != none { b.prefix } else { "—" })
        h(4mm)
        runs(b.text)
      }))
    }
  })
  at(192mm, {
    if c.stage != none {
      grid(columns: (1fr, 1fr, 1fr, 1fr), gutter: 2mm,
        ..("立项论证", "建设实施", "技术实现", "项目总结").enumerate().map(((i, name)) =>
          block(stroke: 0.6pt + if i == c.stage { accent } else { rule }, inset: 2mm,
            text(size: 9pt, fill: if i == c.stage { accent } else { cyan }, name))))
    } else if c.byline.len() > 0 { text(size: 12pt, c.byline.join(h(1em))) }
    v(6mm)
    line(length: text-w, stroke: 0.5pt + rule)
    v(4mm)
    heavy(term-font, size: 16pt, c.institution)
    v(3mm)
    text(size: 12pt, c.date)
  })
  if c.security != "" {
    at(-7mm, align(right, text(font: term-font, size: cover-security-size, fill: accent,
      c.security + if c.security-years != "" { "★" + c.security-years })))
  }
}

// 新封面专用字体链：不随 terminal 把宋/楷/小标宋替换成黑体。
#let c-latin = latin-families(F.latin)
#let c-song = (..c-latin, ..chain(F.song), ..chain(F.fallback))
#let c-hei = (..c-latin, ..chain(F.hei), ..chain(F.fallback))
#let c-kai = (..c-latin, ..chain(F.kai), ..chain(F.fallback))
#let c-xbs = (..c-latin, ..chain(F.xbs), ..chain(F.fallback))
#let c-fs = (..c-latin, ..chain(F.at("fangsong", default: F.song)), ..chain(F.fallback))
#let c-mono = (..chain(F.mono), ..chain(F.hei), ..chain(F.fallback))
#let c-stages = ("立项论证", "建设实施", "技术实现", "项目总结")
#let c-sp(s, e) = s.clusters().join(h(e))
#let c-sec(c) = c.security + (if c.security-years != "" { "★" + c.security-years } else { "" })
#let c-raw-version(c) = c.version.trim(regex("[（(）)]"))
#let c-cat(x, y, body, w: 210mm, anchor: left) = place(top + left, dx: x - inner-m, dy: y - top-m,
  box(width: w, align(anchor, body)))
#let c-cp(x, y, body) = place(top + left, dx: x - inner-m, dy: y - top-m, body)

#let gov-cover(red) = {
  let c = doc.cover
  let rc = if red { rgb(192, 0, 0) } else { black }
  if c.security != "" {
    c-cat(25mm, 23mm, text(font: c-hei, size: cover-security-size, c-sec(c)))
  }
  if c.number != "" {
    c-cat(105mm, 23mm, text(font: c-fs, size: 12.5pt, "编号：" + c.number), w: 80mm, anchor: right)
  }
  c-cat(25mm, 56mm, heavy(c-xbs, size: 34pt, fill: rc, c-sp(c.doc-type, 0.24em)), w: 160mm, anchor: center)
  if c.ident != "" {
    c-cat(25mm, 82mm, text(font: c-kai, size: 14pt, fill: rgb("#333333"), c.ident), w: 160mm, anchor: center)
  }
  c-cp(25mm, 99mm, line(length: 160mm, stroke: 1.1mm + rc))
  c-cp(25mm, 104mm, line(length: 160mm, stroke: 0.3mm + rc))
  context {
    let scale = c.at("scale", default: 1)
    let title = box(width: 158mm, align(center, heavy(c-xbs, size: 30pt,
      par(leading: 18pt, justify: false, c.title.map(line => squeeze(scale, runs(line))).join(linebreak())))))
    place(top + left, dx: 26mm - inner-m, dy: 120mm - top-m, title)
    let vy = 120mm + measure(title).height + 9mm
    if c.version != "" {
      c-cat(25mm, vy, text(font: c-kai, size: 16pt, c.version), w: 160mm, anchor: center)
    }
  }
  let inst-y = if c.stage != none { 238mm } else { 235mm }
  if c.stage != none {
    for (i, name) in c-stages.enumerate() {
      let x = 25 + i * 40
      let on = i == c.stage
      let col = if on { rgb(17, 17, 17) } else { rgb(150, 150, 150) }
      c-cp(x * 1mm, 214mm, line(length: 38mm, stroke: (if on { 1mm } else { 0.3mm }) + col))
      c-cat(x * 1mm, 217.5mm, text(font: c-hei, size: if on { 11pt } else { 10.5pt }, fill: col, name),
        w: 38mm, anchor: center)
    }
  } else if c.byline.len() > 0 {
    c-cat(25mm, 216mm, text(font: c-kai, size: 15.5pt, c.byline.join(h(1em))), w: 160mm, anchor: center)
  }
  c-cat(25mm, inst-y, text(font: c-hei, size: 20pt, c.institution), w: 160mm, anchor: center)
  c-cat(25mm, if c.stage != none { 254mm } else { 251mm },
    text(font: c-fs, size: 16pt, c.date), w: 160mm, anchor: center)
}

#let whitepaper-cover() = {
  let c = doc.cover
  let navy = rgb("#1B3A5C")
  c-cp(26mm, 24.2mm, rect(width: 3mm, height: 3mm, fill: navy, stroke: none))
  c-cat(31.5mm, 23mm, text(font: c-hei, size: 12.5pt, fill: navy, c-sp(c.doc-type, 0.25em)))
  if c.security != "" {
    c-cat(26mm, 29.0mm, text(font: c-hei, size: cover-security-size, fill: navy, c-sec(c)))
  }
  if c.ident != "" {
    c-cat(120mm, 23.5mm, text(font: c-song, size: 10.5pt, fill: rgb("#5A6470"), c.ident), w: 64mm, anchor: right)
  }
  c-cp(26mm, 38mm, line(length: 158mm, stroke: 0.7pt + navy))
  let tag-text = c-raw-version(c)
  if tag-text != "" {
    c-cat(26mm, 62mm, box(stroke: 0.7pt + navy, inset: (x: 3mm, y: 1.6mm),
      text(font: c-mono, size: 10pt, fill: navy, tag-text)))
  }
  context {
    let scale = c.at("scale", default: 1)
    let t = box(width: 158mm, align(left, text(font: c-xbs, size: 35pt, fill: rgb("#14263A"),
      par(leading: 21pt, justify: false, c.title.map(line => squeeze(scale, runs(line))).join(linebreak())))))
    place(top + left, dx: 26mm - inner-m, dy: 80mm - top-m, t)
    if c.original != "" {
      let oy = 80mm + measure(t).height + 10mm
      place(top + left, dx: 26mm - inner-m, dy: oy - top-m, box(width: 150mm,
        text(font: (..c-latin, ..chain(F.song)), style: "italic", size: 14.5pt, fill: rgb("#4A5560"),
          par(leading: 8pt, justify: false, c.original))))
    }
  }
  c-cp(26mm, 188mm, line(length: 22mm, stroke: 1.6pt + navy))
  let items = ()
  items.push(("文件编号", if c.number != "" { c.number } else { "" }))
  items.push(("报告版本", c.version))
  items.push(("编制单位", c.institution))
  if c.stage != none { items.push(("项目阶段", c-stages.at(c.stage))) }
  items.push(("课题署名", c.byline.join("  ")))
  items.push(("完成日期", c.date))
  items = items.filter(it => it.at(1) != "")
  let n = items.len()
  for (i, it) in items.enumerate() {
    let y = (204.0 + i * 11.0) * 1mm
    let ty = y + 3mm
    c-cp(26mm, y, line(length: 158mm, stroke: 0.35pt + rgb("#C8CED4")))
    c-cat(26mm, ty, text(font: c-hei, size: 10.5pt, fill: rgb("#4A5560"), it.at(0)))
    c-cat(58mm, ty, text(font: c-song, size: 12.5pt, it.at(1)))
  }
  c-cp(26mm, (204.0 + n * 11.0) * 1mm, line(length: 158mm, stroke: 0.35pt + rgb("#C8CED4")))
}

#let briefing-cover() = {
  let c = doc.cover
  let red = rgb("#B53D30")
  if c.security != "" { c-cat(24mm, 20mm, text(font: c-hei, size: cover-security-size, c-sec(c))) }
  if c.number != "" {
    c-cat(114mm, 20.5mm, text(font: c-fs, size: 11.5pt, "编号：" + c.number), w: 72mm, anchor: right)
  }
  c-cat(24mm, 40mm, text(font: c-xbs, size: 36pt, fill: red, c-sp(c.doc-type, 0.26em)), w: 162mm, anchor: center)
  if c.ident != "" {
    c-cat(24mm, 64mm, text(font: c-song, size: 14pt, c-sp(c.ident, 0.12em)), w: 162mm, anchor: center)
  }
  c-cp(24mm, 79mm, line(length: 162mm, stroke: 1.2mm + red))
  c-cp(24mm, 84.5mm, line(length: 162mm, stroke: 0.3mm + red))
  context {
    let scale = c.at("scale", default: 1)
    c-cat(24mm, 99mm, align(center, par(leading: 17pt, justify: false,
      text(font: c-xbs, size: 27.5pt, c.title.map(line => squeeze(scale, runs(line))).join(linebreak())))), w: 162mm)
  }
  if c.byline.len() > 0 {
    c-cat(24mm, 151mm, text(font: c-kai, size: 15pt, c.byline.join(h(1em))), w: 162mm, anchor: center)
  }
  let chapters = doc.blocks.filter(b => b.k == "chapter")
  let n = calc.min(5, chapters.len())
  if n > 0 {
    let box-h = (11.0 + n * 12.0 + 7.0) * 1mm
    c-cp(24mm, 176mm, rect(width: 162mm, height: box-h, fill: white, stroke: 0.8pt + red))
    context {
      let tag = box(fill: white, inset: (x: 5mm, y: 1mm),
        text(font: c-xbs, size: 15pt, fill: red, c-sp("本期要目", 0.2em)))
      let s = measure(tag)
      place(top + left, dx: 105mm - s.width / 2 - inner-m, dy: 176mm - s.height / 2 + 0.4mm - top-m, tag)
    }
    for i in range(n) {
      let b = chapters.at(i)
      let y = (188.0 + i * 12.0) * 1mm
      let num = if i + 1 < 10 { "0" + str(i + 1) } else { str(i + 1) }
      c-cat(37mm, y, text(font: c-mono, size: 10.5pt, fill: red, weight: "bold", num))
      c-cat(47mm, y - 0.4mm, text(font: c-song, size: 12.8pt, runs(b.text)))
      c-cp(37mm, y + 8.4mm, line(length: 134mm,
        stroke: (paint: rgb("#D5D9DD"), thickness: 0.4pt, dash: "dotted")))
    }
  }
  c-cp(24mm, 267mm, line(length: 162mm, stroke: 0.5pt + black))
  c-cat(24mm, 273mm, text(font: c-hei, size: 12.5pt, c.institution))
  c-cat(114mm, 273mm, text(font: c-song, size: 12.5pt, c.date), w: 72mm, anchor: right)
}

#let archive-cover() = {
  let c = doc.cover
  c-cp(18mm, 18mm, rect(width: 174mm, height: 261mm, fill: none, stroke: 1.2pt + black))
  c-cp(20.6mm, 20.6mm, rect(width: 168.8mm, height: 255.8mm, fill: none, stroke: 0.4pt + black))
  if c.security != "" { c-cat(31mm, 30.5mm, text(font: c-hei, size: cover-security-size, c-sec(c))) }
  if c.number != "" {
    c-cat(129mm, 31mm, text(font: c-fs, size: 12pt, "编号：" + c.number), w: 50mm, anchor: right)
  }
  context {
    let scale = c.at("scale", default: 1)
    let c1 = text(font: c-hei, size: 15.5pt, c-sp(c.doc-type, 0.35em))
    let c2 = line(length: 28mm, stroke: 0.5pt + black)
    let c3 = text(font: c-xbs, size: 26pt, par(leading: 15pt, justify: false, c.title.map(line => squeeze(scale, runs(line))).join(linebreak())))
    let parts = (c1, v(7mm), c2, v(8mm), c3)
    if c.version != "" { parts += (v(7mm), text(font: c-song, size: 12.5pt, c.version)) }
    let inner = box(width: 131.6mm, stroke: 0.5pt + black, inset: (x: 8mm, y: 11mm),
      align(center, stack(dir: ttb, ..parts)))
    let outer = box(stroke: 1.5pt + black, inset: 2.4mm, inner)
    let s = measure(outer)
    place(top + left, dx: 105mm - s.width / 2 - inner-m, dy: 66mm - top-m, outer)
  }
  let rows = (("编制单位", c.institution),)
  if c.byline.len() > 0 { rows.push(("课题署名", c.byline.join("  "))) }
  else if c.ident != "" { rows.push(("课题编号", c.ident)) }
  rows.push(("编制日期", c.date))
  for (i, it) in rows.enumerate() {
    let y = (172.0 + i * 13.0) * 1mm
    c-cat(38mm, y, text(font: c-fs, size: 14pt, it.at(0)), w: 26mm, anchor: right)
    c-cp(69mm, y - 1.2mm, box(width: 100mm, stroke: (bottom: 0.5pt + black), inset: (left: 3mm, bottom: 3mm),
      align(left, text(font: c-song, size: 14.5pt, it.at(1)))))
  }
  if c.stage != none {
    c-cat(38mm, 211.5mm, text(font: c-fs, size: 12.5pt, "归档阶段"), w: 26mm, anchor: right)
    for (i, name) in c-stages.enumerate() {
      let x = (69.0 + i * 26.8) * 1mm
      let on = i == c.stage
      c-cp(x, 222mm, rect(width: 3.2mm, height: 3.2mm, fill: white, stroke: 0.5pt + black))
      if on { c-cp(x + 0.8mm, 222.8mm, rect(width: 1.6mm, height: 1.6mm, fill: black, stroke: none)) }
      c-cat(x + 5.2mm, 221.6mm, text(font: c-hei, size: if on { 10.5pt } else { 10.0pt },
        fill: if on { black } else { rgb(68, 68, 68) }, name))
    }
  }
}

#let blueprint-cover() = {
  let c = doc.cover
  let b-ink = rgb("#16242E")
  let b-accent = rgb("#B53D30")
  let b-cyan = rgb("#365563")
  let b-panel = rgb("#F4F5F5")
  let b-rule = rgb("#A0ADB3")
  c-cp(14mm, 14mm, line(length: 6mm, stroke: 0.5pt + b-rule))
  c-cp(14mm, 14mm, line(length: 6mm, angle: 90deg, stroke: 0.5pt + b-rule))
  c-cp(190mm, 14mm, line(length: 6mm, stroke: 0.5pt + b-rule))
  c-cp(196mm, 14mm, line(length: 6mm, angle: 90deg, stroke: 0.5pt + b-rule))
  c-cp(14mm, 283mm, line(length: 6mm, stroke: 0.5pt + b-rule))
  c-cp(14mm, 277mm, line(length: 6mm, angle: 90deg, stroke: 0.5pt + b-rule))
  c-cp(190mm, 283mm, line(length: 6mm, stroke: 0.5pt + b-rule))
  c-cp(196mm, 277mm, line(length: 6mm, angle: 90deg, stroke: 0.5pt + b-rule))

  c-cat(25mm, 23mm, text(font: c-mono, size: 9.5pt, fill: b-cyan, "RESEARCH / 研究报告"))
  if c.security != "" {
    c-cat(110mm, 22mm, text(font: c-hei, size: cover-security-size, fill: b-accent, c-sec(c)), w: 75mm, anchor: right)
  }
  let no = if c.number != "" { c.number } else { "" }
  if no != "" {
    c-cat(110mm, 31mm, text(font: c-mono, size: 9pt, fill: b-cyan, "NO. " + no), w: 75mm, anchor: right)
  }
  context {
    let badge = rect(fill: b-accent, inset: (x: 4mm, y: 2.2mm),
      text(font: c-hei, size: 14pt, fill: white, c-sp(c.doc-type, 0.12em)))
    place(top + left, dx: 25mm - inner-m, dy: 44mm - top-m, badge)
    if c.ident != "" {
      let bw = measure(badge).width
      place(top + left, dx: 25mm + bw + 5mm - inner-m, dy: 47.2mm - top-m,
        text(font: c-mono, size: 10.5pt, fill: b-cyan, c.ident))
    }
  }
  context {
    let scale = c.at("scale", default: 1)
    c-cat(25mm, 71mm, heavy(c-hei, size: 29pt, fill: b-ink,
      par(leading: 18pt, justify: false, c.title.map(line => squeeze(scale, runs(line))).join(linebreak()))), w: 160mm)
  }
  c-cp(25mm, 122mm, line(length: 28mm, stroke: 2pt + b-accent))
  c-cp(53mm, 122mm, line(length: 132mm, stroke: 0.6pt + b-rule))

  let chapters = doc.blocks.filter(b => b.k == "chapter")
  let n = calc.min(5, chapters.len())
  let panel-h = if n > 0 { (23.0 + n * 11.2) * 1mm } else { 22mm }
  c-cp(25mm, 130mm, rect(width: 160mm, height: panel-h, fill: b-panel, stroke: none))
  c-cp(25mm, 130mm, rect(width: 1.8mm, height: panel-h, fill: b-accent, stroke: none))
  c-cat(33mm, 134mm, text(font: c-mono, size: 9.5pt, fill: b-cyan, "CONTENTS / 研究结构"))
  if n > 0 {
    let ch-tag = if n < 10 { "0" + str(n) } else { str(n) }
    c-cat(145mm, 134mm, text(font: c-mono, size: 9pt, fill: b-cyan, "CH.01—" + ch-tag), w: 32mm, anchor: right)
    for i in range(n) {
      let b = chapters.at(i)
      let y = (144.0 + i * 11.2) * 1mm
      let num = if i + 1 < 10 { "0" + str(i + 1) } else { str(i + 1) }
      c-cp(33mm, y, box(width: 7mm, height: 6.8mm, stroke: 0.7pt + b-accent, inset: 0mm,
        align(center + horizon, text(font: c-mono, size: 9.5pt, fill: b-accent, num))))
      c-cat(43mm, y - 0.6mm, text(font: c-hei, size: 12pt, fill: b-ink, runs(b.text)))
    }
  }
  if c.stage != none {
    for (i, name) in c-stages.enumerate() {
      let x = (25.0 + i * 40.6) * 1mm
      let on = i == c.stage
      let bg = if on { b-accent } else { white }
      let fg = if on { white } else { b-ink }
      let sub = if on { rgb(255, 227, 223) } else { rgb(138, 152, 159) }
      let border = if on { none } else { 0.6pt + b-rule }
      let s1 = text(font: c-mono, size: 8.5pt, fill: sub, "STAGE 0" + str(i + 1))
      let s2 = text(font: c-hei, size: 11.5pt, fill: fg, name)
      c-cp(x, 222mm, box(width: 37.4mm, height: 19mm, fill: bg, stroke: border, inset: (x: 3mm, y: 2.8mm),
        stack(dir: ttb, s1, v(1.8mm), s2)))
    }
  } else if c.byline.len() > 0 {
    c-cat(25mm, 232mm, text(font: c-kai, size: 14pt, fill: b-ink, c.byline.join(h(1.2em))))
  }
  c-cp(25mm, 258mm, line(length: 160mm, stroke: 1pt + b-ink))
  c-cat(25mm, 264mm, text(font: c-hei, size: 16.5pt, fill: b-ink, c.institution))
  c-cat(25mm, 275mm, text(font: c-song, size: 11.5pt, fill: b-cyan, c.date))
  let rv = c-raw-version(c)
  if rv != "" {
    c-cat(140mm, 266mm, box(stroke: 1pt + b-accent, inset: (x: 4mm, y: 2.2mm),
      text(font: c-mono, size: 12pt, fill: b-accent, weight: "bold", rv)), w: 45mm, anchor: right)
  }
}

#let cover() = {
  if cover-kind == "terminal" { return terminal-cover() }
  if cover-kind != "classic" {
    // 白底封面自绘整页白纸盖住页背景（终端网格 / 深色底），正文分页与页码逻辑不变。
    {
      set text(font: c-song, fill: black, size: 12pt)
      set par(first-line-indent: 0pt, justify: false, leading: 0.8em, spacing: 0pt)
      set block(spacing: 0pt)
      c-cp(0mm, 0mm, rect(width: 210mm, height: 297mm, fill: white, stroke: none))
      if cover-kind == "gov-red" { gov-cover(true) }
      else if cover-kind == "gov-black" { gov-cover(false) }
      else if cover-kind == "whitepaper" { whitepaper-cover() }
      else if cover-kind == "briefing" { briefing-cover() }
      else if cover-kind == "archive" { archive-cover() }
      else if cover-kind == "blueprint" { blueprint-cover() }
    }
    return
  }
  // 封面始终沿用研究报告经典封面字体（不随公文格式正文或终端正文改变）。
  set text(font: c-song, fill: black)
  if terminal {
    // 经典封面配终端正文：自绘白底盖住终端网格/深色底，封面仍按经典款排。
    c-cp(0mm, 0mm, rect(width: 210mm, height: 297mm, fill: white, stroke: none))
  }
  let c = doc.cover
  let at(x, y, anchor: center, body) = place(top + left, dx: x - inner-m - 100mm, dy: y - top-m,
    box(width: 200mm, align(anchor, text(top-edge: "bounds", bottom-edge: "bounds", body))))
  let sp = 0.25em
  if c.security != "" {
    let years = if c.security-years != "" { [★#c.security-years] }
    place(top + left, dx: 25mm - inner-m, dy: 20mm - top-m,
      heavy(c-hei, size: cover-security-size, top-edge: "bounds", bottom-edge: "bounds", [#c.security#years]))
  }
  if c.number != "" {
    place(top + left, dx: 185mm - inner-m - 100mm, dy: 20mm - top-m, box(width: 100mm, align(right,
      heavy(c-hei, size: 12pt, top-edge: "bounds", bottom-edge: "bounds", [编号：#c.number]))))
  }
  at(105mm, 68mm, heavy(c-hei, size: 18pt, c.doc-type.clusters().join(h(0.5em))))
  if c.ident != "" { at(105mm, 83mm, text(font: c-song, size: 14pt, c.ident)) }
  place(top + left, dx: 25mm - inner-m, dy: 94mm - top-m, rect(width: 160mm, height: 0.5mm, fill: black, stroke: none))
  if c.stage == none {
    place(top + left, dx: 25mm - inner-m, dy: 95.3mm - top-m, rect(width: 160mm, height: 0.2mm, fill: black, stroke: none))
  }
  context {
    let scale = c.at("scale", default: 1)
    let title = box(width: 150mm, align(center, heavy(c-xbs, size: 26pt, top-edge: "bounds", bottom-edge: "bounds",
      par(leading: 37.7pt - 26pt, first-line-indent: 0pt, justify: false,
        c.title.map(line => squeeze(scale, runs(line))).join(linebreak())))))
    let y = 114mm
    place(top + left, dx: 105mm - 75mm - inner-m, dy: y - top-m, title)
    y += measure(title).height
    if c.version != "" {
      let v = text(font: c-song, size: 15pt, top-edge: "bounds", bottom-edge: "bounds", c.version)
      y += 6mm
      at(105mm, y, v)
      y += measure(v).height
    }
    if c.original != "" {
      at(105mm, y + 6mm, box(width: 150mm, text(font: (..c-latin, ..chain(F.song)), style: "italic", size: 15pt,
        par(leading: 20pt - 15pt, first-line-indent: 0pt, justify: false, c.original))))
    }
  }
  if c.stage != none {
    for (i, name) in ("立项论证", "建设实施", "技术实现", "项目总结").enumerate() {
      let xl = 25mm + i * 40.5mm
      let current = i == c.stage
      place(top + left, dx: xl - inner-m, dy: 218mm - top-m,
        rect(width: 38.5mm, height: if current { 0.8mm } else { 0.2mm }, stroke: none,
          fill: if current { black } else { luma(65%) }))
      at(xl + 19.25mm, 221.2mm, heavy(c-hei, size: 10.5pt, fill: if current { black } else { luma(55%) }, name))
    }
  } else if c.byline.len() > 0 {
    at(105mm, 224mm, text(font: c-song, size: 14pt, c.byline.join(h(1em))))
  }
  context {
    let inst = heavy(c-hei, size: 16pt, top-edge: "bounds", bottom-edge: "bounds", c.institution)
    at(105mm, 245mm, inst)
    at(105mm, 245mm + measure(inst).height + 5mm, text(font: c-song, size: 15pt, c.date))
  }
}

// ================= 正文 =================
// 公文格式的正文页：可选密级行 + 方正小标宋二号主标题（与普通公文首部一致）。
#let official-security-line() = {
  let c = doc.cover
  if c.security != "" {
    let years = if c.security-years != "" { [★#c.security-years] }
    par(first-line-indent: 0pt, justify: false,
      text(font: o-hei, size: body-size, top-edge: top-edge, bottom-edge: -bottom-edge,
        [#c.security#years]))
    v(pitch, weak: false)
  }
}
// 公文格式附件说明：正文末尾空一行，按普通公文的「附件：名称」格式逐行排。
#let official-attachment-summary(b) = {
  v(pitch, weak: false)
  for line in b.lines { para(line) }
}
// 公文格式附件页：另起一页，「附件」/「附件N」黑体三号，空一行，附件标题
// 小标宋二号居中（各行与压缩比由 Rust 侧按普通公文附件标题算好）。
#let official-attachment(b) = {
  pagebreak()
  set par(first-line-indent: 0pt, justify: false)
  text(font: o-hei, size: body-size, b.label)
  v(pitch, weak: false)
  set text(font: o-xbs, size: 22pt, tracking: 0pt)
  for line in b.lines {
    align(center, par(squeeze(b.scale, runs(line))))
  }
}
#let official-title() = {
  let sub = doc.at("official-subtitle", default: ())
  let t = doc.at("official-title", default: none)
  let lines = if t != none { t.lines } else { doc.cover.title }
  if lines.len() == 0 { return }
  let scale = if t != none { t.at("scale", default: 1) } else { 1 }
  set par(first-line-indent: 0pt, justify: false)
  set text(font: o-xbs, size: 22pt, tracking: 0pt)
  for line in lines {
    align(center, par(squeeze(scale, runs(line))))
  }
  // 副标题：正文字号楷体（公文楷体 o-kai）、靠右，排在主标题下一行，之后再空一行。
  if sub.len() > 0 {
    {
      set text(font: o-kai, size: body-size, tracking: 0pt)
      align(right, par(runs(sub)))
    }
  }
  v(pitch, weak: false)
}
#let render(blocks, top: true) = {
  // 公文格式：目录（若启用）固定在封面之后、正文之前，不随正文里的标记位置漂移。
  let blocks = if top and official {
    let tocs = blocks.filter(b => b.k == "toc")
    let first-toc = if tocs.len() > 0 { tocs.slice(0, 1) } else { () }
    first-toc + blocks.filter(b => b.k != "toc")
  } else { blocks }
  let prev = none
  let part-serial = 0
  let body-started = false
  if top and official and not (blocks.len() > 0 and blocks.first().k == "toc") {
    official-security-line()
    official-title()
    body-started = true
  }
  for (i, b) in blocks.enumerate() {
    let k = b.k
    // 会主动起页的结构在新页内容里放边界；不能先占住旧页，让弱分页多造空白页。
    if not ("par", "list", "section", "chapter", "part", "abstract", "toc", "bib", "front", "attachment-summary", "attachment").contains(k) { place(flow-probe("boundary")) }
    let after = prev
    prev = k
    if k == "par" { para(b.c) }
    else if k == "aligned" { aligned(b) }
    else if k == "list" { list-par(b) }
    else if k == "chapter" { chapter(b, id: "gw-chapter-" + str(i)) }
    else if k == "section" { section(b, prev: after) }
    else if k == "part" {
      if b.number != none { part-serial += 1 }
      let children = ()
      if terminal {
        for (j, child) in blocks.slice(i + 1).enumerate() {
          if child.k == "part" { break }
          if child.k == "chapter" {
            if not child.toc or (child.prefix != none and child.prefix.starts-with("附录")) { break }
            children.push((b: child, id: "gw-chapter-" + str(i + 1 + j)))
          }
        }
      }
      part(b, children: children, serial: if b.number != none { str(part-serial) })
    }
    else if k == "table" { table-block(b, prev: after) }
    else if k == "figure" { figure-block(b) }
    else if k == "code" { code-block(b) }
    else if k == "math" { display-math(b) }
    else if k == "quote" { quote-block(b) }
    else if k == "box" { box-block(b, prev: after) }
    else if k == "bib" { bib-block(b) }
    else if k == "front" { }
    else if k == "attachment-summary" { official-attachment-summary(b) }
    else if k == "attachment" { official-attachment(b) }
    else if k == "abstract" { abstract(b, render.with(top: false)) }
    else if k == "toc" {
      toc-block()
      // 目录之后恢复阿拉伯页码：公文格式正文从 1 起；研究报告沿用原口径。
      clear-empty(num: (style: "1", start: if official { 1 } else if front { 1 } else { "resume" }))
      if top and official and not body-started {
        official-security-line()
        official-title()
        body-started = true
      }
    }
  }
}

#cover()
// \mainmatter：正文从阿拉伯页码 1 起；摘要单独编页时摘要用小写罗马页码。
// 公文格式由 render 自己处理目录与正文的起页；没有目录时在这里起正文第 1 页。
#if official {
  if not doc.blocks.any(b => b.k == "toc") {
    clear-empty(num: (style: "1", start: 1))
  }
} else {
  // 目录在首块时由目录自己从封面另起页，避免两次强制分页制造一组空白页。
  if not (terminal and doc.blocks.len() > 0 and doc.blocks.first().k == "toc") {
    clear-empty(num: if front { (style: "i", start: 1) } else { (style: "1", start: 1) })
  }
}
#render(doc.blocks)
