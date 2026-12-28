# vendor/anydoc

文档转 Markdown 库 `anydoc` 的一份副本，带八处补丁，经根 `Cargo.toml` 的
`[patch.crates-io]` 接入。导入代码见 `src/doc_import.rs` 与 `src/doc_import/embedded.rs`，
剪贴板粘贴见 `src/rich_paste/`。

前三个补丁只公开入口、不改上游行为；补丁四～八修正公文导入中已证实的上游内容丢失/预算缺陷与黑体强调丢失，升级上游版本时需按清单逐处核对重打。

## 来源

- crates.io `anydoc` **0.2.5**
- 上游：<https://github.com/firecrawl/anydoc>，许可证 MIT（见同目录 `LICENSE`）
- 只拷了 `src/`、`LICENSE` 与 `Cargo.toml`（crates.io 规范化后的版本，删掉了指向
  未拷贝的 `examples/convert.rs` 的 `[[example]]` 一节）；本 README 是本仓库写的说明。

## 补丁：公开文档模型的 Markdown 渲染

anydoc 解析 Word / PowerPoint / OpenDocument 等格式时会把内嵌图片的字节留在
`Document::assets`，但 `to_markdown` 渲染时内嵌图片只输出 alt 文本（Word 里通常为空），
图片在导入结果里就悄悄没了。上游公开了 `to_document`（拿到带图片的文档模型），渲染函数
`render::markdown::document_to_markdown` 却是私有的，只能二选一：要图片就得自己重写渲染，
要现成渲染就丢图片。

改法：`src/lib.rs` 新增公开函数 `anydoc::document_to_markdown(&Document) -> String`，
原样转调内部渲染。起草页导入先 `to_document`，把内嵌图片写进图片资源库、改写成指向
`images/...` 的外部图片，再调它渲染。没有图片的文档输出与 `to_markdown` 逐字一致。

改动处：

```text
src/lib.rs   document_to_markdown（新增公开函数；删掉了原来的同名 use）
```

这处补丁适合提给上游（公开渲染函数，或给 `to_markdown` 加一个处理内嵌图片的回调）；
上游合入后可以撤掉这份副本，改回 crates.io 依赖。

## 补丁二：公开 HTML 元素树入口

起草页粘贴时，剪贴板里的 HTML 由 gongwen 自己容错解析成元素树（见
`src/rich_paste/html.rs`），需要交给 anydoc 已有的 HTML 前端走成文档模型，但
`package`、`shared` 都是私有模块，`to_blocks` 只有 EPUB 用得到。

改法：`src/lib.rs` 新增 `pub mod html`，转出 `package::xml` 的 `Node` / `Element` /
`Attr` 三个类型，并新增 `html::to_document(&Element, css) -> Result<Document>`：

- 内部实现一个 `HtmlCtx`：`link_target` 返回 `None`（只留链接文字）、`image_source`
  返回 `Ok(None)`（图片一律不取，也不联网）、`anchor_id` 原样构造；
- 收集到的样式表文本交给 `Stylesheet::add` 后再调 `to_blocks`；
- **不改 `to_blocks` 本身的行为**，EPUB 的输出因此逐字不变。

`package/xml.rs` 里给 `Node`、`Element`、`Attr` 及其 `impl` 加了
`#[allow(missing_docs)]`：这些类型现在是对外 API，上游没写过文档，`#![warn(missing_docs)]`
会在依赖构建里刷一屏警告。

改动处：

```text
src/lib.rs           pub mod html { … }（新增公开入口）
src/package/xml.rs   四处 #[allow(missing_docs)]（Node / Element / Attr / impl Element）
```

这处补丁同样适合提给上游（公开 HTML 前端入口，或者把 `to_blocks` 挂到一个公开的
`html` 模块上）。

## 补丁三：HTML 前端的图片回调

剪贴板里的图片有几种给法：Word 常给内联的 `data:` 图片，网页给 `http(s):`
地址，WPS 有时给本机 `file:` 路径。补丁二的入口把 `image_source` 固定成
`Ok(None)`，图片只剩 alt 文字（`src/rich_paste/html.rs` 给空 alt 的图补了占位
alt，否则 anydoc 会把整张图丢掉、连「未导入」注释都没处放），拿不到字节也就没法
写进图片资源库。

改法：`src/lib.rs` 的 `pub mod html` 新增两样东西：

- `pub struct PastedImage { pub media_type: String, pub bytes: Vec<u8> }`：调用方
  解析出来的一小段图片，带上声明的媒体类型（`data:` 有，本地文件一般没有；
  有了它，后面认 SVG / TIFF 不用自己嗅字节）；
- `pub fn to_document_with_images(&Element, css, resolve: &dyn Fn(&str) -> Option<PastedImage>)`：
  `resolve` 返回字节的图片 `push` 进 `Document::assets`（`origin_part` 写
  `"clipboard"`），模型里换成 `ImageSource::Asset(id)`；返回 `None` 的仍是
  `ImageSource::Unavailable`。**库本身不碰网络、不读本地文件**：下不下载、读不读
  `file:` 由调用方（`src/rich_paste/images.rs`）自己定。`to_document` 行为不变
  （内部回调恒返回 `None`），EPUB 的输出逐字不变。

改动的函数都在同一处：`src/lib.rs` 的 `pub mod html`（新增类型与函数，`PasteCtx`
改成带回调与 `RefCell<Vec<Asset>>`；`to_document` 转调同一个 `collect`）。

这处补丁同样适合提给上游（公开入口上加一个图片解析回调）；补丁七中的 `src` 去重
在其内部的 `PasteAssets` 上维护，重打补丁三时一并保留。

## 补丁四：表格保留网格声明的尾部空列

对应上游 issue #224（参考未合并 PR #225 的思路并加了全空表保护）：上游 `render_table`
把每行截到最后一个非空列，「姓名 | （空白待填）」这类填报表会塌成单列。

改法：宽度固定取 `table.grid` 各行最大长度（`Origin`/`Covered` 已各占一格），
仍弹出尾部空行；若整表没有任何可见文字则不输出表格。

补充（2026-12-25，与 `src/doc_import/embedded.rs` 的图片提升配合）：导入器在渲染前
把表格单元格内的图片提升到表格块之后，原单元格因此变空；若整表原本只有图片没有
文字，上面「全空表返回 `None`」会把表格网格一并删掉。现在图片提升后的空单元格
会带临时内部标记 `gongwenhoistedimagecellmarker`（两侧常量必须一致），
`render_table` 先识别并清空该标记、跳过尾部空行弹除与全空表抑制，保证纯图片表
仍按原行列网格输出且标记不出现在最终 Markdown 中；真正无图又无字的全空表照旧不输出。

改动处：

```text
src/render/markdown/table.rs   render_table（宽度不截尾；全空表返回 None 但跳过提升图片标记表）
src/render/markdown/tests.rs   trailing_empty_rows_trimmed_empty_columns_kept 等 3 个用例
```

## 补丁五：拼音指南保留底字

对应上游 issue #235（采纳 PR #256）：上游 `InlineWalker` 不处理 `w:ruby`，底字
`w:rubyBase` 整段丢失，只剩周围文字。在段落级 `walk` 和 run 级 `walk_run_content`
各加一个 `"ruby"` 分支：走 `w:rubyBase`，跳过 `w:rt` 注音（Word 实际把 `w:ruby` 放在
`w:r` 里面，两处都必须加）。

改动处：

```text
src/formats/docx/content.rs   InlineWalker::walk 与 walk_run_content 的 "ruby" 分支
```

## 补丁六：OLE 对象优先取内嵌预览图，不把 OLE 二进制当图片资产

对应上游 issue #219：MathType / Equation 3.0 / Visio 等 OLE 对象的可见内容是旁边的
VML 预览图（PNG/WMF/EMF），上游存 `application/vnd.ms-ole-object` 二进制资产后直接
return，预览图丢失；OLE 二进制还会白占资产预算。

改法：`walk_drawing` 遇到 `o:OLEObject` 时，先找 `elem` 下的 `v:imagedata`（`r:id`），
调已有的 `rel_image_source` 建图片资产（`Inline::Image` 的 `alt` 用 `docPr` 的 `descr`）；
取不到内嵌预览资产时才回落上游原 OLE 分支。

改动处：

```text
src/formats/docx/content.rs   walk_drawing 的 OLE 分支前置预览图提取
```

## 补丁七：HTML 图片回调按 src 去重，ZIP 条目名做分隔符/点前缀归一

包含两处互相独立的小修补：

- `src/lib.rs` 的 `pub mod html`：新增 `PasteAssets { list, by_src }` 替代裸
  `Vec<Asset>`，`PasteCtx::image_source` 对已成功入库的同一 `src` 直接复用
  `AssetId`、不再调回调也不再追加字节（对应补丁三扩展）。
  注意：只有成功的 `src` 进 `by_src`；失败的 `src` 每处仍调一次 `resolve`，
  保证 `src/rich_paste/images.rs` 里失败原因列表与未导入占位顺序一一对应。
- `src/package/archive.rs`（采纳上游未合并 PR #252）：新增 `normalize_entry_name`
  （`\`→`/`，去掉空段和 `.` 段）与 `index: HashMap<String, usize>`（按 `zip.file_names()`
  建立，重名保留最后一项）。`part` 的查找与 `cache` 键统一用归一化名，`has_part`
  查 `index`；`..` 段保留为字面名称不做解析。这样 `word\document.xml` / `./word/...`
  能被 OPC 规范名查到，同一部件的变体写法也不会重复解压扣预算。

改动处：

```text
src/lib.rs                    pub mod html：PasteAssets 与 PasteCtx::image_source 去重
src/package/archive.rs        Package.index、normalize_entry_name、part/has_part 与缓存键
```

## 补丁八：黑体字体识别为正文内联加粗（`heiti`）

公文里的黑体强调通常只设字体（`<w:rFonts w:eastAsia="黑体"/>`），**不勾粗体（无 `<w:b/>`）**，
上游 `Style` 没有字体族字段，转换后强调完全丢失。

改法：
- `src/model/style.rs`：`Style` 新增 `heiti: bool`（默认 `false`）；`StyleDelta` 同步新增
  `heiti: Option<bool>`，`apply` 按显式值覆盖基值。
- `src/formats/docx/styles.rs` / `content.rs`：新增 `HeitiSlots`（`eastAsia` / `ascii` / `hAnsi`
  三槽位分别就近覆盖，`eastAsia` 优先）与 `Styles::paragraph_fonts` / `char_style_fonts`；
  `InlineWalker` 按「直接 run `rPr/rFonts` > 字符样式链 > 段落直接 `pPr/rPr` > 段落样式链 >
  `docDefaults`」算每个 run 是否黑体（字体名认 `黑体`、`SimHei`、`黑体_GB2312`，忽略大小写与
  `@` 前缀；段落显式改回仿宋等非黑体即不再算黑体）。
- `src/render/markdown/inline.rs`：`normalize` 在非标题上下文（正文段落、列表、表格）把
  `heiti` 折叠进 `bold` 并清零 `heiti`（相邻黑体与粗体 run 因此自然合并成一个 `**…**`）；
  `InlineContext::Heading` 直接丢掉 `heiti`，标题不额外加粗。
- `src/shared/html.rs`（HTML 富文本粘贴同源生效）：CSS `font-family` 与
  `mso-fareast-font-family` 识别黑体家族（`mso-fareast` 优先于西文 `font-family`），结果写进
  `delta.heiti`；`<span style="font-family:黑体;font-weight:normal">` 同样按黑体强调输出 `**`。

改动处：

```text
src/model/style.rs                  Style.heiti
src/shared/delta.rs                 StyleDelta.heiti / merge / apply
src/shared/html.rs                  CSS font-family、mso-fareast-font-family → delta.heiti
src/formats/docx/styles.rs          HeitiSlots、is_heiti_font_name、paragraph_fonts、char_style_fonts
src/formats/docx/content.rs         paragraph_fonts 传入 InlineWalker（含 hyperlink/fldSimple 子 walker）
src/render/markdown/inline.rs       normalize 按 InlineContext 折叠 heiti → bold
src/formats/ppt/mod.rs              Style 字面量补 heiti: false
src/formats/pptx/cascade.rs         StyleDelta 字面量补 heiti: None
src/formats/odf/styles.rs           StyleDelta 字面量补 heiti: None
src/render/markdown/tests.rs        测试常量 Style 字面量改用 ..Style::PLAIN
```

## 升级

1. 把新版本的 `anydoc` 源码替换进来（`src/`、`LICENSE`、`Cargo.toml`，保留本 README，
   照旧删掉 `[[example]]` 一节）；
2. 按上面八份清单重新打补丁（渲染函数、HTML 入口、图片回调与 src 去重、表格空尾列、
   ruby 底字、OLE 预览图、ZIP 条目名归一、黑体 `heiti` 识别与折叠；`to_blocks` / `Stylesheet` / `HtmlCtx` 的
   签名可能变，先看 `src/shared/html.rs`；若上游已合入对应 issue 的等价修复，核对测试
   行为一致后即可不再叠加对应补丁）；
3. 跑 `cargo test --locked doc_import`：`draft_import_stores_embedded_word_images` 核对
   图片入库，`realistic_import_samples_match_expected_markdown` 核对真实样例输出没变，
   另核对第一期新增的表格空列/ruby/OLE 预览图/CSV 编码用例；
4. 跑 `cargo test --locked rich_paste`：粘贴的夹具测试（`tests/fixtures/paste/`）核对
   HTML 前端的输出没变，并核对重复 `src` 图片只入库一份的用例。
5. 若需跑 vendor 自带单测（根 `cargo test` 不会跑依赖包测试），在临时目标目录执行
   `cargo test --manifest-path vendor/anydoc/Cargo.toml --lib`（注意根 `Cargo.toml` 的
   `[patch.crates-io]` 只在根工程构建时生效，vendor 单独构建需临时处理依赖覆盖）。
   因此关键回归断言一律同时写在根 crate 测试里，以根 crate 测试为准。
