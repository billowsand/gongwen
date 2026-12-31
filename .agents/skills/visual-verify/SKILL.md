---
name: visual-verify
description: 对界面与文稿样式改动做强制视觉验收：生成真机截图或导出成品图片，再调用视觉模型逐项检查重叠、压线、裁切、对齐、行距、换行、留白和字体颜色，拿到 PASS 才能报告完成。凡是改动 egui 页面/控件/主题/预览、Typst 模板、PDF/DOCX/XLSX 排版、研究报告版式或表格样式时使用。
---

# visual-verify：界面与文稿样式改动的强制视觉验收

本技能是 `AGENTS.md`「强制规范：界面与文稿样式改动必须经过视觉验收」的执行流程。
**代码写完、单元测试通过都不算完成**；必须产出真实画面，并调用视觉模型验收，拿到明确
`PASS` 才能向用户报告完成。

## 适用范围

改动命中以下任一项就必须执行本流程：

- 界面：egui 页面、控件、弹窗、主题配色、字体、间距、布局、纸面预览、提示文案排版等；
- 文稿/导出：`assets/typst/*.typ`、`src/preview/*`、`src/export/**`、`src/mdx/**`，
  PDF / Word / XLSX / 送批材料 / 花脸稿等任何会改变用户可见版面结果的改动。

纯后端、数据结构、与最终视觉结果无关的改动可以不走本流程；拿不准时按“涉及”处理。

## 第一步：产出真实成品画面

所有产物放到 `tmp/visual-verify/<任务短名>/`（`tmp/` 已被 gitignore，不要提交）。

### 界面改动

1. 用真实应用运行改动后的二进制：开发时 `cargo run`（或按当前平台参数加 `--features`），
   涉及本机安装包时用最新打包安装后的窗口，**关闭旧窗口**避免截到旧二进制。
2. 截取受影响页面与状态；边界状态也要截（长文本换行、空值、多页表格、暗色/亮色主题、
   不同缩放）。截图可以用桌面截图工具，或走现有测试辅助截图路径。
3. 若改动包含多个页面/弹窗/状态，每个状态一张图并写清文件名。

### 文稿 / 导出改动

1. Typst 样张：`cargo test --locked typst_samples -- --ignored --nocapture`，样张在
   `tmp/typst-samples/<用例>/`；把目标页渲染为 PNG：
   `pdftoppm -png -r 150 tmp/typst-samples/<用例>/typst.pdf tmp/visual-verify/<任务>/<用例>-page`
2. Word：用样张生成或从应用实际导出的 `.docx`，必须看实际渲染后的页面（Word / WPS /
   LibreOffice 打开后截图，或转成 PDF 再 `pdftoppm -png -r 150` 出图）；没有实际渲染工具时
   不得只读 `document.xml` 就宣布通过。
3. 必须覆盖正常样例和边界样例：长单位名换行、长正文跨页、空值、附件、多页表格等；本次
   改动涉及哪些要素就截哪些。

## 第二步：调用视觉模型验收

使用项目脚本 `scripts/vision-verify.py`（OpenAI 兼容视觉接口），或者等价的独立视觉模型
接口；**必须把图片真正发给视觉模型并保存原始回答**，不能只靠口头转述或测试断言。

```bash
python3 scripts/vision-verify.py \
  --image tmp/visual-verify/<任务>/preview.png \
  --image tmp/visual-verify/<任务>/pdf-page1.png \
  --image tmp/visual-verify/<任务>/docx-page1.png \
  --requirement "电话记录单：要素标签和值全部在格内水平垂直居中；单位两行不压线；行距与预览一致；无重叠/裁切/溢格" \
  --out tmp/visual-verify/<任务>/verdict.json
```

配置方式（任选一种，密钥不入库）：

- 环境变量：`GONGWEN_VISION_API_KEY`、`GONGWEN_VISION_BASE_URL`、`GONGWEN_VISION_MODEL`；
- 提供商预设：`--provider dmxapi|qny|siliconflow` + `--model <视觉模型名>`，密钥读对应环境变量
  或本机 `model_api_test.md.txt`；
- 自定义本机视觉模型：`--base-url http://127.0.0.1:1234 --api-key ... --model ...`。

脚本退出码：`0 = PASS`、`2 = FAIL`、`3 = 接口失败/无法判定`。**只有 0 才算通过**。

### 验收要求怎么写

要求里写清“改了哪些画面、期望是什么、重点看什么”，至少覆盖：

- 文字是否重叠、压线、裁切、溢出色块 / 单元格 / 页面；
- 标签与内容对齐、居中、行距、换行位置、竖排/横排；
- 页边距、单元格留白、表格线位置、分页与跨页；
- 字体字号、颜色、可见性、缺失文字；
- 界面各状态与多张成品图之间是否一致。

## 第三步：失败就修，直到 PASS

- 视觉模型返回 `FAIL`（或 `UNKNOWN` / 接口失败）：按它指出的问题修复，重新产出成品画面，
  **再次**调用视觉模型；不能改完代码就默认通过。
- 如果视觉模型接口不可用、密钥/模型未配置，或无法产出真实成品画面：停在视觉验收这一步，
  向用户如实报告缺什么，**不得说“已完成”**。

## 第四步：报告与留证

最终回复必须写清：

- 成品图片路径（如 `tmp/visual-verify/<任务>/pdf-page1.png`）；
- 使用的视觉模型名与 `verdict.json` 路径；
- 视觉模型结论（`PASS`）与它确认过的关键点；若修复过，简述轮次。

未经视觉验收的界面/样式改动不能以“改完了”“已完成”收尾。
