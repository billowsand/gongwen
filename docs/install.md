# 安装指南

## 获取发布版

GitHub Release 当前提供 Windows x64 的默认版「公文助手」安装程序：`gongwen-assistant-<版本>-win-x64-setup.exe`，附同名 `.sha256` 校验文件。Linux ARM64（银河麒麟 V10 / Ubuntu 20.04）deb、macOS arm64 磁盘映像与 Linux x86_64 的 Arch / Omarchy 包的打包作业保留在发布工作流里但当前停用，需要时按发布工作流里的说明启用或按下文从源码构建；AI 版「公文助手 AI 版」不在 Release 里发布，需要时按下文从源码单独构建。安装包内含应用与字体（PDF 由程序内置的 Typst 引擎排版），安装后即可离线导出 Markdown、Word（DOCX）/ WPS、PDF 与 OFD。

## 在银河麒麟 V10 上安装（Linux ARM64）

> 本版 Release 不发布 Linux ARM64 deb：需要 deb 的麒麟用户可从 Release v0.10.19（最后一个附带麒麟 ARM64 deb 的版本）下载，或按下文从源码构建后用 `scripts/package-deb.sh` 自行打包。

deb 按 **GLIBC 2.28** 基线构建，在银河麒麟 V10（ARM64）与 Ubuntu 20.04 上均可安装。包名、依赖与压缩格式都按老系统的实际情形处理：依赖里的改名包按「新名 | 旧名」两种写法都声明（如 `libgdk-pixbuf-2.0-0 | libgdk-pixbuf2.0-0`），软件渲染兜底所需的 `libgl1-mesa-dri` 是硬依赖，deb 固定用 xz 压缩（老 dpkg 不认 zstd）。

离线机器上用本地文件安装：

```bash
sha256sum -c gongwen-assistant_<版本>_arm64.deb.sha256   # 先验完整性
sudo apt install ./gongwen-assistant_<版本>_arm64.deb       # 依赖从本地源或离线包补齐
```

装到 `/opt/gongwen-assistant`，命令行入口是 `gongwen-assistant`，菜单项与图标一并登记。

**图形环境不可用时**：麒麟 V10 自带的老 Mesa 常常给不出应用申请的 OpenGL 3.3 核心上下文。程序会在建窗口之前先探测图形能力，确认建不出上下文就退回 Mesa 的 llvmpipe 软件渲染；这一步依赖 `libgl1-mesa-dri`（已在 Depends 里），若仍启动失败，按提示装上该包即可。探测结论与降级过程写在配置目录的 `logs/gl-boot.log`。

安装后稿件包（`.gwx`）已与本程序关联：双击直接打开导入流程；Linux 上 AI 版 deb / tar
包会注册对应的 MIME 类型与文档图标。程序已开着时，双击的稿件包交给已开的窗口
处理，不再另开一个窗口（需要独立窗口时用启动参数 `--new-window`）。

发布流水线从 `gongwen-runtime` 仓库下载平台 runtime，与 `scripts/package-portable.ps1`（Linux 用 `scripts/stage-linux-portable.sh`）一起组装为完整安装包：Windows 用 Inno Setup 打成安装程序，Debian Linux 用 `scripts/package-deb.sh` 打成 deb（安装到 `/opt/gongwen-assistant`），Arch / Omarchy 用 `scripts/package-arch-pkg.sh` 打成 `.pkg.tar.zst`（安装到 `/usr/lib/gongwen-assistant`，`pacman -U` 离线安装）。相关资产受授权和体积限制，不进入源码仓库。

本地打 Windows 安装包（`scripts/package-dev.ps1` / `scripts/package-installer.ps1`）需要
Inno Setup **6.3 或更新**：`.iss` 与 `scripts/ChineseSimplified.isl` 都按 6.7.3 校对过，
用的是 6.3 引入的 `x64compatible` 架构标识、且不再包含 6.5 前才有的 `FileExists` /
`ExistingFileNewer` 消息（旧版编译时会给“架构标识废弃”“消息名不认识”的告警）。

## 从已编译的二进制打包两版

运行 `python3 scripts/build-editions.py` 生成双版二进制。Arch 构建加 `--linux-dialogs portal`，Windows 可用 `py -3`。两版打包均需要已有的字体运行时。AI 版发布包还需要按目标平台准备 Pi 运行时。

**macOS**

```bash
bash scripts/package-dmg.sh --edition ai --binary dist/editions/gongwen-assistant-ai --require-pi
bash scripts/package-dmg.sh --binary dist/editions/gongwen-assistant
```

macOS 应用名为「公文助手.app」（默认版）和「公文助手 AI 版.app」（AI 版），Finder、Dock、菜单栏与窗口标题都是中文；DMG 文件名仍是 `gongwen-assistant-macos-...` / `gongwen-assistant-ai-macos-...` 技术标识。旧版英文包名的应用不会自动删除，升级后请手动移除。

**Windows**

```powershell
./scripts/package-dev.ps1 -Edition ai -BinaryPath dist/editions/gongwen-assistant-ai.exe
./scripts/package-dev.ps1 -BinaryPath dist/editions/gongwen-assistant.exe
```

`package-dev.ps1` 默认打非 AI 版「公文助手」，生成开发版安装程序；要 AI 版「公文助手 AI 版」传 `-Edition ai`。发布流程调用 `package-portable.ps1` 和 `package-installer.ps1` 生成正式版，默认版安装包名为 `gongwen-assistant-<版本>-win-x64-setup.exe`，AI 版为 `gongwen-assistant-ai-<版本>-win-x64-setup.exe`。

**Linux**

先用 `stage-linux-portable.sh <binary> <runtime-dir> <staging-dir> <ai|no-ai>` 分别组装两版（省略 edition 时为默认非 AI 版）。随后用 `package-deb.sh` 或 `package-arch-pkg.sh`，按 `<版本> <staging-dir> <output-dir> <架构> <ai|no-ai>` 传参。Arch 本机也可用 `bash scripts/package-arch-local.sh --edition no-ai --no-install` 打包。

## 在 Omarchy / Arch Linux 安装

Release 目前不提供 Arch 软件包（该打包作业在发布工作流里停用），Omarchy 4 的 amd64 机器按下文从源码构建或自行用 `scripts/package-arch-pkg.sh` 打包。包打好后离线安装：

```bash
pacman -U ./gongwen-assistant-<版本>-1-x86_64.pkg.tar.zst
```

包里已经带好应用与字体（PDF 由内置 Typst 引擎排版），安装后不联网也能导出 Markdown、Word（DOCX）/ WPS、PDF 与 OFD；菜单项与图标一并登记（稿件包 `.gwx` 的 MIME 类型由 AI 版包登记）。默认版使用原生 Wayland、XDG Desktop Portal 与稳定的 `cn.localtools.GongwenAssistantNoAi` app id；AI 版用 `cn.localtools.GongwenAssistant`。在 Hyprland 平铺会话中会自动使用紧凑窗口控件。

要从源码构建相同变体时使用（默认非 AI 版）：

```bash
cargo build --release --locked --no-default-features --features task-assistant,linux-portal-dialogs
```

AI 版把 `task-assistant` 换成 `ai`。

文件选择依赖 `xdg-desktop-portal-gtk`；应用内直接打印还需要可提供 `lp` 命令的 CUPS
（Windows 与 macOS 无此依赖）。三平台用同一个应用内打印对话框：Windows 由应用自行
光栅化页面走原生 GDI 打印（DEVMODE），macOS 自带 `lp`。

### Wayland 下的「应用无响应」系统弹窗

Hyprland 等 Wayland 合成器每 1.5 秒给客户端发一次存活探测，客户端的事件循环停摆
超过阈值就会被判为「应用无响应」，弹出系统对话框让人选「终止」还是「等待」。本应用
是原生 Wayland 客户端，文件选择框因此**开在后台线程**（`src/app/file_dialog.rs`）：
用户挑文件时主线程照常画界面、照常回应探测，挑完再接着做导入或导出。密码派生、
剪贴板富文本读取与转换、系统剪贴板文件复制、稿件包暂存与解密预览同样在后台执行，
完成后通过消息通道交回界面线程。

早期版本用阻塞式文件框，主线程在用户挑文件期间整个停住，探测没人回应，于是弹出
「应用无响应」——应用本身其实照常可用。若仍看到该弹窗，说明主线程被别的事占住了，
应继续定位该操作的同步阻塞，而不是关闭 Hyprland 的存活检测。

另一个已确认的触发条件是：公文助手被最大化或全屏窗口完全遮挡后，Hyprland 停止向它
发送 Wayland 帧回调；旧版 eframe 0.36 会等待不再到来的回调，事件循环因此不再回应
存活探测。现升级到 eframe 0.38，采用上游的超时重绘看门狗与非阻塞交换修复，即使界面
不可见也能继续处理 Wayland 事件。验收时需专门覆盖「被其他最大化 / 全屏窗口遮挡并静置
一段时间」的场景，仅让窗口保持在前台静置不能验证这一项。

### 麒麟 V10 等老图形环境下的启动

部分国产 Linux 发行版带的是较老的 Mesa，X 服务器会拒绝应用申请的 OpenGL 3.3 核心配置，
早期版本因此一开窗口就崩溃。新版本在**建窗口之前**先在子进程里按实际请求顺序探测一次图形
能力（OpenGL 3.3 核心配置 → OpenGL ES 2.0 → 旧式上下文创建），确认建不出上下文就改用软件
渲染（Mesa llvmpipe）再探一次；启动过程中迟到的 X 扩展类错误（GLX 等）也只记日志、不再让程序
崩溃。仍启动失败时按提示处理，探测结论与降级过程写在配置目录的 `logs/gl-boot.log`。

### 输入法（fcitx5）候选窗定位

本应用是原生 Wayland 客户端，候选窗由 compositor 按 `input-method-v2` 协议绘制，
位置取决于应用上报的"光标区域"。上游 egui-winit 把整个编辑框当成光标区域上报，
在 Hyprland 下会让候选窗贴在编辑框底部不动；全屏时该区域几乎等于整块屏幕，
Hyprland 的下沿越界判定会把候选窗翻到光标上方的负坐标处，即屏幕之外——表现为
「看不见候选框但照样能打字、能选词」（参见 [hyprwm/Hyprland#5399][hypr-5399]、
[#8773][hypr-8773]）。`src/ime/cursor.rs` 把上报区域收窄成真正的光标矩形来规避。

候选窗位置仍然不对时，用调试开关打印实际上报的坐标：

```bash
GONGWEN_IME_DEBUG=1 gongwen-assistant
```

每次光标区域变化会向 stderr 打一行 `[ime] cursor=(x,y wxh) window=… ppp=… fullscreen=…`
（egui 点，原点在窗口左上角）。坐标落在窗口范围内即说明应用侧上报正常，问题在
compositor 或 fcitx5 一侧。此时可以绕开：把该显示器缩放改成 1 以外的值
（如 `monitor = ,preferred,auto,1.2`），或临时用 XWayland 启动
（`env -u WAYLAND_DISPLAY XMODIFIERS=@im=fcitx gongwen-assistant`），走 XIM 路径由
fcitx5 自己画候选窗。LibreOffice 之类不受影响的程序，是因为它们经 `GTK_IM_MODULE` /
`QT_IM_MODULE` 直连 fcitx5，绕过了 compositor 的弹窗路径；egui/winit 没有对应的旁路。

[hypr-5399]: https://github.com/hyprwm/Hyprland/issues/5399
[hypr-8773]: https://github.com/hyprwm/Hyprland/issues/8773

## 从源码构建

前置条件：

- Rust stable（edition 2024）；
- 可选：本地模型服务（LM Studio 或 Ollama）。

```powershell
cargo run                              # 默认版「公文助手」
cargo run --features ai                # AI 版「公文助手 AI 版」
```

首次使用：在“标准词库”维护单位与人员；在“起草”页选择文种、填写要素并生成草稿；审校后导出。AI 版另在“AI 管理”中配置本地模型服务接口并选择模型。
