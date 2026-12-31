# vendor/typst-layout

Typst 排版引擎 `typst-layout` 的一份副本，带两处排版补丁（标点收缩上限、中文段落
英文断词与超长单词兜底断行），经根 `Cargo.toml` 的 `[patch.crates-io]` 接入。公文
PDF 的 Typst 引擎见 `src/typst_engine.rs`。

## 来源

- crates.io `typst-layout` **0.15.1**（与 `typst`、`typst-pdf` 同版本，升级时三者一起换）
- 上游：<https://github.com/typst/typst>，许可证 Apache-2.0（见同目录 `LICENSE`）
- 只拷了 `src/` 与 `Cargo.toml`（crates.io 规范化后的版本）；本 README 是本仓库写的说明。

## 补丁：两端对齐时标点的收缩上限按 xeCJK

原版两端对齐时，行内的 CJK 标点一律可压到半个字宽。xeCJK（全角式、`RubberPunctSkip`）的
上限按字形墨迹定：外侧最多压 `min(半宽, |外侧空白 − 内侧空白|)`——逗号句号顿号这类墨迹贴
一边的仍是半宽，括号、书名号、引号这类只能压 0.18–0.23 字。用内置 Tectonic 逐个标点硬挤
标定过（`hbox to` 比自然宽度少 4 个字），与这个公式一一吻合。不改的话括号引号压得比 TeX
狠，一行偶尔多排一个字，后面的断行、分页、孤行提示跟着对不上。

改法：`ShapedGlyph` 新增 `justification_shrinkability()`，非 CJK 标点同 `shrinkability()`，
CJK 标点再按上面的公式封顶；两端对齐（`ShapedText::shrinkability`、生成字形时按比例收缩）
与断行估算（`linebreak.rs` 的 `Estimates::compute`）改用它。以下仍用原来的
`shrinkability()`，行为不变：

- 行首、行尾标点压缩（`line.rs` 的 `adjust_cj_at_line_start/end`）；
- 相邻标点挤压（`shaping.rs` 的 `calculate_adjustability`）。

改动处：

```text
src/inline/shaping.rs   ShapedGlyph::justification_shrinkability、xecjk_punct_shrink_cap（新增）
                        ShapedText::shrinkability
                        ShapedText::build 里两端对齐的逐字收缩
src/inline/linebreak.rs Estimates::compute
```

## 补丁：中文段落里的英文断词与超长单词兜底断行

Typst 默认按段落 `lang` 选 `hypher` 音节表；公文模板的 `lang` 是 `zh`，`hypher`
没有中文表，英文单词因此不会断词。`linebreak.rs` 在 `hyphenations` 里对没有语言
表的纯 ASCII 字母词回退为英语音节表；同时 `Breakpoint` 新增 `Emergency(l, r)`，
对一个宽度已经超过可用栏宽的英文/数字/URL 长串在每两个字符之间补兜底断点（优先级
低于音节断点，只有音节断点放不下时才用），行尾仍由 Typst 画连字符。这样窄表格
单元格和正文里的长编号、网址不会越出栏宽，普通英文词仍优先按音节断开。
模板同时在正文与表格里显式设置 `hyphenate: true`（表格默认 `justify: false`，
不显式打开时 Typst 不会断词）；纯英文表格格不做两端对齐，避免单个长词断行后
拉伸字距把字母排散。

改动处：

```text
src/inline/linebreak.rs   Breakpoint::Emergency、lang 回退英语音节表、
                          breakpoints 超宽 token 兜底断点、simple 模式优先音节断点
```

## 升级

1. 把新版本的 `typst-layout` 源码替换进来（`src/`、`Cargo.toml`，保留本 README 与 `LICENSE`）；
2. 按上面两处清单重新打补丁；
3. 跑 `cargo test --locked typst_samples -- --ignored` 出样张，与升级前的样张对比断行、分页
   （见 docs/typst-engine.md）。
