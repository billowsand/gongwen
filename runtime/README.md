# Portable runtime

PDFs are typeset in-process by the Typst engine compiled into the application
(see `docs/typst-engine.md`); no external typesetter ships with it. The
runtime directory only carries fonts and license texts:

```text
runtime/
  fonts/GWFangSong.ttf
  fonts/GWKai.ttf
  fonts/FZHei.ttf
  fonts/FZShuSong.ttf
  fonts/XiaoBiaoSong.ttf
  fonts/GWEnclosedFangSong.ttf
  fonts/GWEnclosedKai.ttf
  fonts/GWEnclosedHei.ttf
  fonts/GWEnclosedSong.ttf
  fonts/GWEnclosedXiaoBiaoSong.ttf
  fonts/GWSimSunLatin.ttf
  fonts/JetBrainsMono-Regular.ttf
  fonts/texgyretermes-regular.otf
  fonts/texgyretermes-bold.otf
  fonts/texgyretermes-italic.otf
  fonts/texgyretermes-bolditalic.otf
  licenses/...
  SHA256SUMS.txt
```

- Fonts come in two groups, both loaded **from the files here**, never by an
  installed family name, so no machine has to have them installed:
  - Chinese glyphs all come from the Founder GBK series, which covers the full
    GBK repertoire; `XiaoBiaoSong` (方正小标宋_GBK) is the document title face.
    `GWFangSong.ttf` (公文仿宋) and `GWKai.ttf` (公文楷体) are merged faces:
    Han characters and full-width punctuation from 方正仿宋_GBK / 方正楷体_GBK,
    every non-Han glyph of the GB2312 repertoire (Latin, digits, circled
    numbers, curly quotes, dashes, ellipsis …) from 仿宋_GB2312 / 楷体_GB2312.
    They are renamed by `scripts/rename-merged-fonts.py` so they never collide
    with an installed Founder font. All five Chinese fonts are extended by
    `scripts/add-circled-numbers.py` with circled numbers 11–99 (scheme C:
    90% digit height, horizontal compression as needed; 11–50 use standard
    Unicode, 51–99 use private-use U+E900–U+E930) and parenthesized numbers
    21–99 (private-use U+E940–U+E98E). The same script also produces five tiny
    `GWEnclosed*.ttf` subsets (family names `GW Enclosed ...`) containing the
    extended enclosed-number glyphs; Word exports embed only the subsets actually
    used so DOCX files show the same glyphs without the full font installed.
    The script also syncs every glyph's `hmtx` left side bearing with its `glyf`
    `xMin` (the merged faces historically carried `lsb = 0`); skrifa-based layout
    in egui and Typst shifts mismatched outlines by `xMin - lsb`, which made
    full-width punctuation such as `（` sit at the cell's left edge and look like
    an extra space before the following Chinese character.
    The five Chinese base fonts are required by every official-document layout
    (`assets/typst/gongwen.typ`), by the research-report layout
    (`assets/typst/research.typ`) and by the on-screen paper preview. Missing
    any of them disables PDF output entirely.
  - `GWSimSunLatin.ttf` is a tiny subset (printable ASCII only) carved out of
    宋体 by `scripts/make-latin-subsets.py`. It sits at the head of the
    page-number fallback chain so page-number digits keep the 宋体 look.
  - `JetBrainsMono` / `texgyretermes-*` are required only by the
    research-report layout. Missing any of them disables research reports
    alone; official documents keep working.
- The font files are deployment assets supplied locally by the application
  distributor. They remain ignored by Git; redistribution authorization must
  be checked separately. JetBrains Mono is distributed under the OFL and
  TeX Gyre Termes under the GUST Font License. Keep all license texts in
  `runtime/licenses`.
- Runtime archives up to `gongwen-runtime` v0.7.0 still contain Tectonic
  (`tectonic/`), a TeX bundle (`texbundle/`), the retired pinyin IME data
  (`ime/`) and the Zhongyi font set from the old pipeline. They are no longer
  used: the packaging scripts skip them even when an archive's manifest lists
  them. v0.8.0 onwards ships only fonts; v0.8.0 itself still carried
  `FZFangSong.ttf`, `FZKai.ttf` and `GWFangSongLatin.ttf`, replaced by the
  merged `GWFangSong.ttf` / `GWKai.ttf` in v0.8.1; both were re-typeset in v0.8.2
  (newer outlines, hint tables and embedded bitmaps, GB2312 full-width
  punctuation) with the same file names and family names.

All binary assets are ignored by Git intentionally. Run
`scripts/package-portable.ps1` after the assets have been placed here. The
script validates the platform SHA-256 manifest before building the portable
directory or archive:

```powershell
./scripts/package-portable.ps1 -Suffix win-x64 -ArchiveFormat zip
./scripts/package-portable.ps1 -Suffix linux-arm64 -ArchiveFormat tar.gz -SkipBuild
```

Use `-RuntimeManifest` to point at another manifest, `-OutputDir` and
`-ArchivePath` to control destinations, and `-Force` for a non-interactive
overwrite. The release workflow downloads `runtime.zip` from the
`billowsand/gongwen-runtime` release selected by its `RUNTIME_RELEASE_TAG`;
that archive must contain the files directly under its root, including
`fonts/` and `SHA256SUMS.txt`. The release smoke test typesets every
document kind with the packaged runtime:

```text
GONGWEN_RUNTIME_DIR=<runtime> cargo test --locked --release --bin gongwen-assistant shipped_runtime_typesets_every_kind -- --ignored
```
