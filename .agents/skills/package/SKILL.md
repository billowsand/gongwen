---
name: package
description: 自动识别当前系统环境，为 gongwen（公文助手）构建、打包并安装对应平台的安装包。用户说「用 package 技能」「打包安装」「本机装包」「出安装包并安装」「no-ai / ai / all」时使用；支持 Arch/Omarchy（pacman -U）、Ubuntu/麒麟/Debian（deb + dpkg -i）、macOS（dmg 手动拖入）、Windows（setup.exe 手动安装）。
---

# package：按当前系统打包并安装公文助手

用户只需要给出一个版本范围：`no-ai`、`ai` 或 `all`。
不要自己重写打包逻辑：识别环境、准备 Pi 运行时、调用各平台现有打包脚本、安装与校验，全部由本技能的入口脚本完成。

| 参数 | 含义 |
| --- | --- |
| `no-ai` | 只打包并安装非 AI 版「公文助手」 |
| `ai` | 只打包并安装 AI 版「公文助手 AI 版」 |
| `all` | 两版都打包并安装（先 `no-ai` 后 `ai`，各自独立安装包） |

如果用户没有写参数，先问一次要 `no-ai`、`ai` 还是 `all`；不要默认安装两版。

## 执行入口

在仓库根目录运行。**只调用下面的入口脚本**，不要再手工重复环境探测或拼装平台脚本。

Linux / macOS：

```bash
bash .agents/skills/package/scripts/package-local.sh <no-ai|ai|all>
```

Windows（PowerShell；Git Bash 里也请调 `powershell.exe`，不要调 bash 脚本）：

```powershell
powershell.exe -ExecutionPolicy Bypass -NoProfile -File .agents\skills\package\scripts\package-local.ps1 <no-ai|ai|all>
```

可选参数（仅在用户明确要求时使用）：

- `--no-install`（PowerShell 为 `-NoInstall`）：只打包，不安装。
- `-SkipBuild`（仅 Windows）：复用已编译二进制，只重打包。

脚本会先打印识别到的系统、架构、版本号与版本范围，然后按平台执行。执行时间可能较长（Rust 编译、随包运行时、系统安装），在用户机器上可能需要桌面授权或手动点安装向导。

## 平台行为

| 环境 | 识别依据 | 产物 | 安装方式 |
| --- | --- | --- | --- |
| Arch / Omarchy | `pacman` + `makepkg` | `dist/gongwen-assistant[-ai]-<版本>-<pkgrel>-x86_64.pkg.tar.zst` + `.sha256` | 调用 `scripts/package-arch-local.sh`，内部用 `pacman -U` 并静态校验；同版本重装会自动把 `pkgrel` 加一 |
| Debian / Ubuntu / 麒麟 | `dpkg-deb` + `/etc/debian_version`（或 `debian/ubuntu/kylin`） | `dist/gongwen-assistant[-ai]_<版本>_<amd64|arm64>.deb` + `.sha256` | `dpkg -i`；缺依赖时自动尝试 `apt-get -f install -y` 补齐，再核对 `dpkg` 状态与二进制版本 |
| macOS | `uname -s` = `Darwin` | `dist/macos/gongwen-assistant[-ai]-<版本>-macos-<arm64|x86_64>.dmg` + `.sha256` | `open` 打开 DMG，**由用户手动把应用拖入「应用程序」**；脚本不会自动复制 |
| Windows | Windows PowerShell | `dist\gongwen-assistant[-ai]-<下一补丁号>-dev-win-x64-setup.exe` | **由用户手动完成 Inno Setup 安装向导**；`all` 时两版安装程序依次打开，前一个关闭后再打开下一个 |

各平台细节：

- **Arch / Omarchy**：`no-ai` 用 `task-assistant,linux-portal-dialogs`，`ai` 用 `ai,linux-portal-dialogs` 编译。`sudo` 需要口令时现有脚本会回退 `pkexec`，可能弹出桌面授权窗口（安装和校验各一次），执行前提醒用户。
- **Debian / Ubuntu / 麒麟**：两版分别使用 `task-assistant,linux-gtk-dialogs` / `ai,linux-gtk-dialogs` 编译，再用 `scripts/stage-linux-portable.sh` 与 `scripts/package-deb.sh` 打包。安装到 `/opt/gongwen-assistant`（AI 版为 `/opt/gongwen-assistant-ai`），命令行入口同名。若没有免密 `sudo` 且没有 `pkexec`，脚本会报错并给出手工命令。
- **macOS**：由 `scripts/package-dmg.sh` 构建、组装 `.app` 并生成 DMG；未配置 `GONGWEN_MACOS_SIGN_IDENTITY` 时只做 ad-hoc 签名，换机器会被 Gatekeeper 拦，请用户右键应用 → 打开。AI 版会用 `--require-pi`，缺少可用 Pi 运行时就不出包。DMG 内已有「应用程序」快捷方式，两版应用名不同（`公文助手` / `公文助手 AI 版`），可同时拖入。
- **Windows**：由 `scripts/package-dev.ps1` 走“编译 → 便携目录 → Inno Setup”打包，版本号默认是当前 `Cargo.toml` 版本的下一个补丁号加 `-dev`（例如 `0.10.28` → `0.10.29-dev`），与正式发布版区分。两版安装目录互相独立（默认在 `%LOCALAPPDATA%\Programs\GongwenAssistantNoAi` 与 `%LOCALAPPDATA%\Programs\GongwenAssistant`）。需要 Inno Setup 6.3 或更新版本。

## 前置条件（脚本会先检查并报错）

1. 已安装 Rust 稳定工具链（`cargo`）。
2. `runtime/` 下有随包字体与清单：`runtime/SHA256SUMS.txt`、`runtime/fonts/GWFangSong.ttf` 等。
   仓库不收录字体；若脚本报缺 runtime，按 CI 同款来源补齐后重跑：

   ```bash
   # Linux / macOS
   curl -fL --retry 3 \
     https://github.com/billowsand/gongwen-runtime/releases/download/v0.8.4/runtime.zip \
     -o /tmp/gongwen-runtime.zip
   unzip -qo /tmp/gongwen-runtime.zip -d runtime
   ```

   ```powershell
   # Windows
   Invoke-WebRequest -Uri "https://github.com/billowsand/gongwen-runtime/releases/download/v0.8.4/runtime.zip" -OutFile "$env:TEMP\gongwen-runtime.zip"
   Expand-Archive -Path "$env:TEMP\gongwen-runtime.zip" -DestinationPath runtime -Force
   ```

   补完确认 `runtime/SHA256SUMS.txt` 与 `runtime/fonts/GWFangSong.ttf` 存在，再重跑入口脚本。
3. `ai` 或 `all` 需要**当前平台匹配的 Pi 运行时**（`runtime/pi/manifest.json` 的 `platform` 等于 `linux-x64` / `linux-arm64` / `darwin-arm64` / `darwin-x64` / `win-x64`）。入口脚本检测到缺失、平台不符或校验不通过时，会自动调用 `scripts/stage-pi-runtime.sh` 或 `scripts/stage-pi-runtime.ps1` 重新组装（可能下载固定版本的 Node 并运行 `npm ci`）。离线时把官方 Node 压缩包放进 `tmp/pi-runtime-cache/` 或 `tmp/pi-implementation/downloads/`，需要时设 `GONGWEN_PI_OFFLINE=1`、`GONGWEN_PI_NPM_OFFLINE=1`。注意这一步会覆盖仓库当前的 `runtime/pi` 为本平台版本，这是预期行为。
4. 其他打包工具：Arch 需要 `makepkg`、`pacman`、`zstd`；Debian 系需要 `dpkg-deb`、`sha256sum`；macOS 需要 `hdiutil`、`codesign`、`zip`；Windows 需要 Inno Setup 6.3+（`ISCC.exe`）。缺工具时如实报告并给出缺失项，不要绕过。

## 执行后的汇报与验收

入口脚本结束后，按实际结果向用户报告：

- 识别到的系统、架构、仓库版本号、执行的版本范围；
- 每个安装包的路径与 SHA-256（脚本会打印；Debian/Arch/macOS 同时有 `.sha256` 文件）；
- 安装结果：
  - **Arch / Omarchy / Debian / Ubuntu / 麒麟**：脚本已自动安装并校验，报告安装包名、安装后版本、`--build-edition` 校验结果（`no-ai` / `ai`）。
  - **Windows**：脚本会打开安装程序并等待向导关闭，然后尝试在默认安装目录核对 `gongwen-assistant.exe --build-edition`。向用户强调必须手动点完安装向导；如果用户改了安装目录或取消了安装，如实说明未能校验默认路径。
  - **macOS**：入口脚本只负责打开 DMG。必须明确告诉用户还差手动一步：把对应的 `.app` 拖入「应用程序」，然后推出磁盘映像；未配置签名时按提示右键 → 打开。用户确认装好后，可核对：

    ```bash
    "/Applications/GongwenAssistantNoAi.app/Contents/MacOS/gongwen-assistant" --build-edition   # 应为 no-ai
    "/Applications/GongwenAssistant.app/Contents/MacOS/gongwen-assistant" --build-edition       # 应为 ai
    ```

- 若安装前旧窗口还开着，提醒用户关闭并重开应用，旧窗口仍运行旧二进制。
- 若本次修订涉及界面或文稿样式，安装后还必须按 `AGENTS.md`「界面与文稿样式改动必须经过视觉验收」与 `visual-verify` 技能截取真机画面并调用视觉模型验收，拿到 `PASS` 才能报告完成。
- 任一版本失败时立即停止并报告失败步骤与原始错误；不要把未安装、未验证或等待手动拖入说成已完成。

## 排障速查

| 现象 | 处理 |
| --- | --- |
| 缺 runtime 字体 / 清单 | 按上面命令下载 `gongwen-runtime` v0.8.4 的 `runtime.zip` 解压到 `runtime/` 后重跑 |
| Pi 运行时平台不符或缺失 | 入口脚本会自动重组；若下载或 `npm ci` 失败，检查网络 / 离线缓存 / `runtime/` 写权限后重跑 |
| Arch 报 “up to date -- skipping” | 入口脚本已自动把 `pkgrel` 加一；仍冲突时用 `GONGWEN_PKGREL=<下一个pkgrel> bash .agents/skills/package/scripts/package-local.sh <参数>` |
| Arch 需要管理员口令 | 使用 `sudo` 或弹出 `pkexec` 授权框；都没有时按脚本打印的 `sudo pacman -U ...` 手工执行 |
| Debian `dpkg -i` 缺依赖 | 脚本会自动跑 `apt-get -f install -y`；离线机器需先准备本地依赖源，或按脚本提示手工 `sudo apt install ./<deb>` |
| Debian / Ubuntu / 麒麟 编译时报缺库 | 先装构建依赖（与 CI 的 Linux 作业一致：`pkg-config`、`libgtk-3-dev`、`libssl-dev`、`libegl1-mesa-dev`、`libgl1-mesa-dev`、`libwayland-dev`、`libxcb1-dev`、`libxcb-render0-dev`、`libxcb-shape0-dev`、`libxcb-xfixes0-dev`、`libxkbcommon-dev` 等）后重跑 |
| Windows 找不到 `ISCC.exe` | 安装 Inno Setup 6.3+，或把 `ISCC.exe` 所在目录加入 `PATH` 后重跑 |
| Windows 安装向导被取消 / 找不到已安装程序 | 重新运行该版本参数并手动完成向导；不要让脚本假装已安装 |
| macOS 提示应用无法打开 | 本机包为 ad-hoc 签名：在「应用程序」里右键应用 → 打开；正式分发需配置 `GONGWEN_MACOS_SIGN_IDENTITY` / `GONGWEN_MACOS_NOTARY_PROFILE` |

## 边界

- 本技能只做**本机构建、打包、安装与校验**，不改版本号、不打 tag、不发布 Release（发布用 `release` 技能）。
- 不修改现有打包脚本的版本/资源校验，不绕过 `stage-*`、`package-*`、`verify-*` 的检查。
- 不支持的平台（如 Fedora、非 Debian 系的 Linux 且无 pacman）直接报告不支持，不要尝试用别的包管理器硬装。
