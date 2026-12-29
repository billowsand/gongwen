#!/usr/bin/env python3
"""给随包中文字体补充带圈数字 ⑪–⑨⑨ 与单字符括号数字 21–99，并生成 DOCX 嵌入子集。

现有随包方正/合成字体只有 ①–⑩（GB2312 圈号）与 ⑴–⒇（括号数字）。本脚本按
每支字体自身的字形生成扩展编号：

- 圈号 11–99（方案 C）：圆环直接复用该字体 ① 的外圈与内圈轮廓，圆心、线宽、
  1em 字宽保持不变；数字取该字体自己的 0–9 轮廓；字高取该字体 ⑩ 的 90%，
  两位数字按需横向压缩到圆内安全宽度，必要时收紧字距；
- 括号数字 21–99：括号直接复用该字体 ⑴ 的左右括号轮廓，数字取 0–9 轮廓，
  数字高度与现有 ⑴–⒇ 对齐；宽度超过现有 ⒇ 时按需横向压缩；
- 11–20、21–35、36–50 圈号写入标准 Unicode U+246A–2473、U+3251–325F、
  U+32B1–32BF，51–99 圈号写入私用区 U+E900–U+E930；
- 21–99 括号数字没有标准码位，写入私用区 U+E940–U+E98E；
- 与 src/circled_number.rs 的映射共用同一套口径；
- 保存前把全部字形的 hmtx 左侧距对齐到 glyf 的 xMin，修正合成字体历史遗留的
  lsb=0（skrifa 会按 xMin - lsb 平移字形，导致全角括号与汉字之间凭空多出空白）。

补完基础字体后，从五支字体各抽出一支仅含扩展编号（11–99 圈号与 21–99 括号数字）
的极小子集 GWEnclosed*.ttf（独立家族名），供 DOCX 字体嵌入使用，避免把整支中文大字库
塞进文档。

运行时字体文件不入库（见 runtime/README.md），修改后请同步 runtime/SHA256SUMS.txt
并重建 gongwen-runtime 归档。

用法：
    uv run --with fonttools python scripts/add-circled-numbers.py
    uv run --with fonttools python scripts/add-circled-numbers.py --font-dir runtime/fonts
"""

from __future__ import annotations

import argparse
import hashlib
from pathlib import Path

from fontTools import subset
from fontTools.pens.recordingPen import RecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parent.parent
FONTS = (
    "GWFangSong.ttf",
    "GWKai.ttf",
    "FZHei.ttf",
    "FZShuSong.ttf",
    "XiaoBiaoSong.ttf",
)
CIRCLED_MAX = 99
PAREN_MAX = 99
CIRCLE_PUA_START = 0xE900  # 51–99 → U+E900–U+E930
PAREN_PUA_START = 0xE940   # 21–99 → U+E940–U+E98E

# (基础字体, DOCX 子集文件, 英文家族名, PostScript 名)
SUBSETS = (
    ("GWFangSong.ttf", "GWEnclosedFangSong.ttf", "GW Enclosed FangSong", "GWEnclosedFangSong"),
    ("GWKai.ttf", "GWEnclosedKai.ttf", "GW Enclosed Kai", "GWEnclosedKai"),
    ("FZHei.ttf", "GWEnclosedHei.ttf", "GW Enclosed Hei", "GWEnclosedHei"),
    ("FZShuSong.ttf", "GWEnclosedSong.ttf", "GW Enclosed Song", "GWEnclosedSong"),
    (
        "XiaoBiaoSong.ttf",
        "GWEnclosedXiaoBiaoSong.ttf",
        "GW Enclosed XiaoBiaoSong",
        "GWEnclosedXiaoBiaoSong",
    ),
)


def circle_codepoint(number: int) -> int:
    if not 1 <= number <= CIRCLED_MAX:
        raise ValueError(number)
    if number <= 20:
        return 0x2460 + number - 1
    if number <= 35:
        return 0x3251 + number - 21
    if number <= 50:
        return 0x32B1 + number - 36
    return CIRCLE_PUA_START + number - 51


def paren_codepoint(number: int) -> int:
    if not 1 <= number <= PAREN_MAX:
        raise ValueError(number)
    if number <= 20:
        return 0x2474 + number - 1
    return PAREN_PUA_START + number - 21


def split_contours(glyphset, glyph_name: str):
    pen = RecordingPen()
    glyphset[glyph_name].draw(pen)
    contours, current = [], []
    for op, args in pen.value:
        if op == "moveTo":
            if current:
                contours.append(current)
            current = [(op, args)]
        elif op in ("closePath", "endPath"):
            current.append((op, args))
            contours.append(current)
            current = []
        else:
            current.append((op, args))
    if current:
        contours.append(current)
    result = []
    for contour in contours:
        xs, ys = [], []
        for op, args in contour:
            for arg in args:
                if isinstance(arg, tuple):
                    xs.append(arg[0])
                    ys.append(arg[1])
                elif arg is not None and hasattr(arg, "__iter__"):
                    for point in arg:
                        if isinstance(point, tuple):
                            xs.append(point[0])
                            ys.append(point[1])
        if xs:
            result.append((contour, min(xs), max(xs), min(ys), max(ys)))
    return result


def is_circle(bbox, upm: int) -> bool:
    _, xmin, xmax, ymin, ymax = bbox
    return (xmax - xmin) > upm * 0.58 and (ymax - ymin) > upm * 0.62


def is_paren(bbox, upm: int) -> bool:
    _, xmin, xmax, ymin, ymax = bbox
    return (xmax - xmin) < upm * 0.32 and (ymax - ymin) > upm * 0.70


def replay(contours, pen) -> None:
    for contour in contours:
        for op, args in contour:
            if op in ("moveTo", "lineTo"):
                pen.__getattribute__(op)(args[0])
            elif op in ("qCurveTo", "curveTo"):
                pen.__getattribute__(op)(*args)
            elif op in ("closePath", "endPath"):
                pen.__getattribute__(op)()


def install_glyph(
    font: TTFont,
    glyph_order: list[str],
    existing: dict[int, str],
    cp: int,
    glyph_name: str,
    base_contours,
    digit_contours,
    scale_x: float,
    scale_y: float,
    translate_y: float,
    cells: list[float],
) -> None:
    glyphset = font.getGlyphSet()
    upm = font["head"].unitsPerEm
    pen = TTGlyphPen(glyphset)
    replay(base_contours, pen)
    for index, contours in enumerate(digit_contours):
        xmin = min(c[1] for c in contours)
        transform = TransformPen(
            pen,
            (scale_x, 0, 0, scale_y, cells[index] - xmin * scale_x, translate_y),
        )
        replay([c[0] for c in contours], transform)
    glyph = pen.glyph()
    glyph.recalcBounds(font["glyf"])
    # hmtx 的左侧距必须等于 glyf 的 xMin；写成 0 会让 skrifa（egui / Typst）
    # 把整个字形左移到笔位起点，视觉上像在后一个字前凭空多出空格。
    lsb = glyph.xMin
    if cp in existing:
        font["glyf"][glyph_name] = glyph
        font["hmtx"][glyph_name] = (upm, lsb)
        if "vmtx" in font:
            font["vmtx"][glyph_name] = (upm, 0)
    else:
        glyph_order.append(glyph_name)
        font.setGlyphOrder(glyph_order)
        font["glyf"][glyph_name] = glyph
        font["hmtx"][glyph_name] = (upm, lsb)
        if "vmtx" in font:
            font["vmtx"][glyph_name] = (upm, 0)
        font["maxp"].numGlyphs = len(glyph_order)
        for table in font["cmap"].tables:
            if table.isUnicode():
                table.cmap[cp] = glyph_name


def digit_metrics(glyphset, cmap):
    digits = {}
    all_y0, all_y1 = 1e9, -1e9
    for ch in "0123456789":
        contours = split_contours(glyphset, cmap[ord(ch)])
        all_y0 = min(all_y0, min(c[3] for c in contours))
        all_y1 = max(all_y1, max(c[4] for c in contours))
        digits[ch] = contours
    return digits, all_y0, all_y1


def sync_left_side_bearings(font: TTFont) -> int:
    """把所有字形的 hmtx 左侧距对齐到 glyf 的 xMin。

    合成字体（GWFangSong / GWKai）历史遗留 hmtx 左侧距为 0，与字形实际 xMin
    不一致；egui 与 Typst 使用的 skrifa 会按 xMin - lsb 平移字形，导致汉字与全角
    括号整体左移，括号后凭空出现一大段空白。这里在保存前统一修正。
    """
    glyf = font["glyf"]
    hmtx = font["hmtx"]
    fixed = 0
    for name in font.getGlyphOrder():
        if name not in glyf:
            continue
        glyph = glyf[name]
        glyph.recalcBounds(glyf)
        x_min = getattr(glyph, "xMin", None)
        if x_min is None:
            continue
        advance, lsb = hmtx[name]
        if lsb != x_min:
            hmtx[name] = (advance, x_min)
            fixed += 1
    return fixed


def add_to_font(path: Path) -> str:
    font = TTFont(path)
    upm = font["head"].unitsPerEm
    cmap = font.getBestCmap()
    glyphset = font.getGlyphSet()
    glyph_order = font.getGlyphOrder()
    digits, all_y0, all_y1 = digit_metrics(glyphset, cmap)

    # ---------- 圈号 11–99（方案 C） ----------
    first = split_contours(glyphset, cmap[0x2460])
    circles = [c for c in first if is_circle(c, upm)]
    if len(circles) != 2:
        raise SystemExit(f"{path.name}: ① 的圆环轮廓数量异常：{len(circles)}")
    circle = [c[0] for c in circles]
    cx = (min(c[1] for c in circles) + max(c[2] for c in circles)) / 2
    inner_w = min(c[2] - c[1] for c in circles)

    # 字高与目标宽度以现有 ⑩ 为模板。小标宋的 ⑩ 中“1”与内圈轮廓相连，
    # 无法单独拆出数字，改从 ① 的数字高度与内圈宽度估算。
    tenth = split_contours(glyphset, cmap[0x2469])
    tenth_digits = [c for c in tenth if not is_circle(c, upm)]
    tx0 = min(c[1] for c in tenth_digits)
    tx1 = max(c[2] for c in tenth_digits)
    ty0 = min(c[3] for c in tenth_digits)
    ty1 = max(c[4] for c in tenth_digits)
    circle_target_w = tx1 - tx0
    circle_target_h_template = ty1 - ty0
    if circle_target_w < inner_w * 0.55:
        first_digits = [c for c in first if not is_circle(c, upm)]
        ty0 = min(c[3] for c in first_digits)
        ty1 = max(c[4] for c in first_digits)
        circle_target_h_template = ty1 - ty0
        circle_target_w = inner_w * 0.72

    circle_target_h = circle_target_h_template * 0.90
    circle_max_w = circle_target_w * 0.98
    circle_gap = upm * 0.01
    circle_scale_y = circle_target_h / (all_y1 - all_y0)
    circle_ty = (ty0 + ty1) / 2 - circle_target_h / 2 - all_y0 * circle_scale_y
    circle_existing = {
        cp: cmap[cp]
        for number in range(11, CIRCLED_MAX + 1)
        if (cp := circle_codepoint(number)) in cmap
    }
    for number in range(11, CIRCLED_MAX + 1):
        cp = circle_codepoint(number)
        pair = [digits[d] for d in str(number)]
        widths = [max(c[2] for c in cs) - min(c[1] for c in cs) for cs in pair]
        natural = sum(widths) * circle_scale_y + circle_gap
        scale_x = (
            circle_scale_y
            if natural <= circle_max_w
            else (circle_max_w - circle_gap) / sum(widths)
        )
        total = sum(widths) * scale_x + circle_gap
        start = cx - total / 2
        cells = [start, start + widths[0] * scale_x + circle_gap]
        install_glyph(
            font,
            glyph_order,
            circle_existing,
            cp,
            circle_existing.get(cp, f"gwcirc{number}"),
            circle,
            pair,
            scale_x,
            circle_scale_y,
            circle_ty,
            cells,
        )

    # ---------- 括号数字 21–99 ----------
    one = split_contours(glyphset, cmap[0x2474])  # ⑴
    parens = [c for c in one if is_paren(c, upm)]
    if len(parens) != 2:
        raise SystemExit(f"{path.name}: ⑴ 的括号轮廓数量异常：{len(parens)}")
    paren = [c[0] for c in parens]
    px = (min(c[1] for c in parens) + max(c[2] for c in parens)) / 2

    twenty = split_contours(glyphset, cmap[0x2487])  # ⒇
    twenty_digits = [c for c in twenty if not is_paren(c, upm)]
    if (
        len(twenty_digits) >= 2
        and (max(c[2] for c in twenty_digits) - min(c[1] for c in twenty_digits))
        <= upm * 0.80
        and (max(c[4] for c in twenty_digits) - min(c[3] for c in twenty_digits))
        <= upm * 0.80
    ):
        tx0 = min(c[1] for c in twenty_digits)
        tx1 = max(c[2] for c in twenty_digits)
        ty0 = min(c[3] for c in twenty_digits)
        ty1 = max(c[4] for c in twenty_digits)
        paren_target_w = tx1 - tx0
        paren_target_h = ty1 - ty0
        paren_center_y = (ty0 + ty1) / 2
    else:
        # 小标宋等字体的 ⒇ 中数字与括号相连，从 ⑴ 的单字高度和内圈宽度估算。
        one_digits = [c for c in one if not is_paren(c, upm)]
        ty0 = min(c[3] for c in one_digits)
        ty1 = max(c[4] for c in one_digits)
        paren_target_h = ty1 - ty0
        paren_target_w = upm * 0.68
        paren_center_y = (ty0 + ty1) / 2

    paren_max_w = paren_target_w * 0.99
    paren_gap = upm * 0.01
    paren_scale_y = paren_target_h / (all_y1 - all_y0)
    paren_ty = paren_center_y - paren_target_h / 2 - all_y0 * paren_scale_y
    paren_existing = {
        cp: cmap[cp]
        for number in range(21, PAREN_MAX + 1)
        if (cp := paren_codepoint(number)) in cmap
    }
    for number in range(21, PAREN_MAX + 1):
        cp = paren_codepoint(number)
        pair = [digits[d] for d in str(number)]
        widths = [max(c[2] for c in cs) - min(c[1] for c in cs) for cs in pair]
        natural = sum(widths) * paren_scale_y + paren_gap
        scale_x = (
            paren_scale_y
            if natural <= paren_max_w
            else (paren_max_w - paren_gap) / sum(widths)
        )
        total = sum(widths) * scale_x + paren_gap
        start = px - total / 2
        cells = [start, start + widths[0] * scale_x + paren_gap]
        install_glyph(
            font,
            glyph_order,
            paren_existing,
            cp,
            paren_existing.get(cp, f"gwparen{number}"),
            paren,
            pair,
            scale_x,
            paren_scale_y,
            paren_ty,
            cells,
        )

    fixed = sync_left_side_bearings(font)
    if fixed:
        print(f"{path.name}: 修正 {fixed} 个字形左侧距")
    tmp = path.with_suffix(".ttf.tmp")
    font.save(tmp)
    tmp.replace(path)
    return hashlib.sha256(path.read_bytes()).hexdigest()


def rename_subset(font: TTFont, family: str, ps_name: str) -> None:
    for record in font["name"].names:
        if record.nameID in (1, 4, 16):
            value = family
        elif record.nameID in (2, 17):
            value = "Regular"
        elif record.nameID == 3:
            value = f"{ps_name};gongwen-enclosed"
        elif record.nameID == 6:
            value = ps_name
        else:
            continue
        record.string = value.encode(record.getEncoding())


def make_subset(src: Path, dst: Path, family: str, ps_name: str) -> str:
    codepoints = [circle_codepoint(n) for n in range(11, CIRCLED_MAX + 1)]
    codepoints += [paren_codepoint(n) for n in range(21, PAREN_MAX + 1)]
    options = subset.Options()
    options.hinting = False
    options.layout_features = []
    options.glyph_names = False
    options.notdef_outline = True
    options.recalc_bounds = True
    options.name_IDs = ["*"]
    options.name_languages = ["*"]
    options.recommended_glyphs = False
    font = subset.load_font(str(src), options)
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=codepoints)
    subsetter.subset(font)
    sync_left_side_bearings(font)
    rename_subset(font, family, ps_name)
    tmp = dst.with_suffix(".ttf.tmp")
    font.save(tmp)
    tmp.replace(dst)
    return hashlib.sha256(dst.read_bytes()).hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--font-dir",
        type=Path,
        default=ROOT / "runtime" / "fonts",
        help="字体目录（默认 runtime/fonts）",
    )
    args = parser.parse_args()
    for name in FONTS:
        path = args.font_dir / name
        if not path.is_file():
            raise SystemExit(f"字体缺失：{path}")
        digest = add_to_font(path)
        print(f"{digest.upper()}  fonts/{name}")
    for src_name, dst_name, family, ps_name in SUBSETS:
        src = args.font_dir / src_name
        dst = args.font_dir / dst_name
        digest = make_subset(src, dst, family, ps_name)
        print(f"{digest.upper()}  fonts/{dst_name}  ({dst.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
