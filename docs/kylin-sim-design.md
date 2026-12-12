# 麒麟 V10 本地模拟编译与运行环境

本文记述在没有真机的开发机上，如何在本机构造一个「麒麟 V10（ARM64 / glibc 2.28）」
的模拟环境，把 CI 里那条 Linux ARM64 验证链路（编译 → 符号审计 → 打 deb → 装包 →
真起窗口）完整跑一遍。

实现见 `scripts/kylin-sim.sh`、`scripts/kylin-sim/Dockerfile.cross`（交叉编译）与
`scripts/kylin-sim/Dockerfile`（纯模拟执行）。

## 一、为什么 Debian buster 就是「麒麟 V10 模拟环境」

| 维度 | 麒麟 V10（桌面版） | Debian buster | Ubuntu 20.04 |
| --- | --- | --- | --- |
| glibc | 2.28（上限） | **2.28** | 2.31 |
| 架构 | arm64 | arm64 | arm64 |
| Mesa | 20.x | 18.x（偏老） | 20.x |
| 包名习惯 | 部分依赖仍是旧名 | — | 与麒麟同代 |

麒麟 V10 的用户态底子与 Ubuntu 20.04 同源，但它的 glibc 上限是 2.28；Debian buster
恰好就是 glibc 2.28，所以「buster 容器」= 麒麟 V10 的用户态模拟环境。CI 里也是这个
口径：`linux-glibc228-release` 在 buster 容器里编出二进制，`launch-smoke` 再分别在
buster（证明 2.28 上真能跑）和 Ubuntu 20.04（覆盖麒麟同代的包名与启动）里装包起窗口。

## 二、本机怎么跑 ARM64 用户态

本机是 x86_64，靠内核的 `binfmt_misc` + `qemu-aarch64-static` 跑 aarch64 用户态：

```bash
ls /proc/sys/fs/binfmt_misc/qemu-aarch64   # 需要已注册（flags 里含 P 与 F）
docker run --rm --platform linux/arm64 debian:buster uname -m   # → aarch64
```

前置条件（本机已满足）：

- `docker` 可用；
- `qemu-user-static` 已注册进 `binfmt_misc`（Arch/Omarchy 上装 `qemu-user-static`
  并 `systemd-binfmt` 即可；容器内跑则用 `tonistiigi/binfmt`）。

## 三、两条编译路线

### 3.1 cross（默认，快）：本机原生速度编出 ARM64 产物

镜像 `gongwen-kylin-cross:amd64` 是 x86_64 的 Debian buster 容器，但里面装了
**arm64 multiarch** 的开发库：

- `libc6-dev-arm64-cross` + `gcc-aarch64-linux-gnu`：aarch64 的 crt 与 libc
  （buster = glibc 2.28，即麒麟基线）；
- `libgtk-3-dev:arm64`、`libegl1-mesa-dev:arm64`、`libgl1-mesa-dev:arm64`、
  `libwayland-dev:arm64`、`libxcb-*-dev:arm64`、`libxkbcommon-dev:arm64`：都在
  `/usr/lib/aarch64-linux-gnu` 下；
- 关键环境变量：`CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc`、
  `CC_aarch64_unknown_linux_gnu`、`PKG_CONFIG_LIBDIR=/usr/lib/aarch64-linux-gnu/pkgconfig`、
  `RUSTFLAGS=-L/usr/lib/aarch64-linux-gnu`。

编译命令与 CI 同源，只多一个 `--target aarch64-unknown-linux-gnu`：

```bash
cargo build --release --locked --target aarch64-unknown-linux-gnu \
    --no-default-features --features task-assistant,linux-gtk-dialogs
cargo build --release --locked --target aarch64-unknown-linux-gnu \
    --no-default-features --features ai,linux-gtk-dialogs
```

**一个必须注意的坑**：镜像里**不要**装 `libssl-dev:arm64`。系统 OpenSSL 是 1.1.1，
而 `rusqlite` 的 `bundled-sqlcipher-vendored-openssl` 特性会带一份自编译的 OpenSSL 3
（头文件与静态库都在 `openssl-sys` 的 build 目录里）。一旦系统里存在 1.1.1 的
`libcrypto`，链接器会优先挑共享库，sqlcipher 用的 OpenSSL 3 接口
（`EVP_MAC_fetch` 等）就全部变成未定义符号。去掉系统 OpenSSL 后，链接器只能用自带的
静态库，问题消失。

实测：两版 release 各约 2–3 分钟（依赖编完后的增量），产物通过麒麟基线审计。

### 3.2 emulated（慢，验真）：整个构建跑在 aarch64 用户态里

镜像 `gongwen-kylin-sim:arm64` 是 arm64 的 Debian buster 容器（本机靠 qemu 模拟执行），
编译链路与 CI 的「ARM64 runner + buster 容器」完全一致。

**代价很大**：qemu 模拟下单进程 LLVM 优化，本 crate（`src/main.rs` + 全部模块）的
release 代码生成就要数小时；整轮两版构建实测在 6 小时以上。因此这条路线只用于
「与 CI 完全同构」的对照验证，不作为日常回路。

## 四、脚本用法

```bash
scripts/kylin-sim.sh image     # 构建两个镜像（交叉编译 + 模拟执行）
scripts/kylin-sim.sh build     # 交叉编译两版 release
scripts/kylin-sim.sh emulated  # 纯模拟编译（qemu，慢，仅作对照）
scripts/kylin-sim.sh audit     # 麒麟兼容基线审计
scripts/kylin-sim.sh sync      # 同步工作副本（不动主仓库的 runtime/pi）
scripts/kylin-sim.sh pi        # 组装随包 Pi 运行时（ARM64 Node）
scripts/kylin-sim.sh package   # 组装便携目录并打出两个 deb
scripts/kylin-sim.sh smoke     # 装包 + 真起窗口（buster 与 Ubuntu 20.04）
scripts/kylin-sim.sh all       # 依次跑完
```

要点：

- **cargo 缓存走命名卷**（`gongwen-sim-cargo-registry`）与独立 target 目录
  （`target-kylin-cross/`），第二次编译是增量的。
- **打包在「工作副本」里做**（`dist/kylin-sim/work`）：随包 Pi 运行时必须落在
  `<repo>/runtime/pi`，而本机开发用的是 x64 那一份，直接在主仓库组装 arm64 会顶掉它。
  工作副本用 `rsync` 同步，排除 `.git / target / dist / runtime/pi`。
- **审计、组装、冒烟都在 arm64 容器里跑**：`verify-kylin-compat.sh` 需要 `readelf`、
  `objdump` 并要按当前架构解释 ELF 解释器路径；`package-deb.sh` 会执行一次二进制核对
  版本；`stage-linux-portable.sh` 也要跑随包 Node 的 manifest 校验。
- **审计脚本已修**：原先 `readelf -h` 的输出按英文 `Machine:` 匹配，中文 locale 的
  机器上会解析失败（现在脚本内 `export LC_ALL=C`）。
- **冒烟复用** `scripts/verify-deb-install.sh`（只装 Depends，核对 dpkg 状态与随包
  Node/host/manifest）与 `scripts/smoke-launch-linux.sh`（Xvfb + Mesa 软件渲染，
  跑「普通 X11」与「无 GLX」两个场景，确认真起窗口不闪退）。

## 五、本机实测结果（2026-12-11）

交叉编译产物（v0.10.19）：

| 检查项 | 结果 |
| --- | --- |
| 架构 / 解释器 | AArch64，`/lib/ld-linux-aarch64.so.1` |
| GLIBC 符号上限 | 2.28 ≤ 2.28 ✔ |
| GCC / GLIBCXX 上限 | 4.2.0 ≤ 8.0；3.4.21 ≤ 3.4.25 ✔ |
| 动态依赖 | 只依赖 gtk-3 / glib / dl / gcc_s / pthread / m / c，OpenSSL 静态进包 |
| 随包 Node | GLIBC 2.28 ✔（host 0.5.2、Node 22.22.3、14158 个文件） |
| deb 契约 | arm64、`libc6 (>= 2.28)`、`libgl1-mesa-dri` 兜底、三处改名依赖「新名 \| 旧名」齐备、xz 压缩 ✔ |

装包 + 起窗口（真起，不是 ldd 推断）：

| 环境 | 版本 | 结果 |
| --- | --- | --- |
| Debian buster（glibc 2.28） | 默认版 | 窗口 1 秒内出现 ✔（Mesa 18 太老，脚本按规则跳过 GLX 场景） |
| Debian buster（glibc 2.28） | AI 版 | 同上 ✔ |
| Ubuntu 20.04（glibc 2.31） | 默认版 | 普通 X11 与无 GLX 两个场景窗口均 1 秒内出现 ✔ |
| Ubuntu 20.04（glibc 2.31） | AI 版 | 同上 ✔ |

## 六、覆盖不到的部分

- **不是真麒麟**：包名、字体、Mesa 版本与麒麟 V10 仍有差异；真正的结论仍要真机。
- **没有 GPU**：`gl_boot` 的软件渲染兜底路径会被触发（llvmpipe），这正好是麒麟老 Mesa
  机器上最常见的场景；但真机的 GLX 路径无法在此验证。
- **性能**：qemu 下的启动耗时不代表真机性能；交叉编译产物本身与原生 ARM64 产物等价。
- **签名与发行**：deb 的安装、依赖与启动能验，签名/公证/升级包仍需真机流程。
- **CI 仍是权威**：发布用的 ARM64 二进制以 CI 的原生 ARM64 runner
  （`ubuntu-24.04-arm` + buster 容器）为准；本地模拟环境用于提前发现问题与出包自测。
