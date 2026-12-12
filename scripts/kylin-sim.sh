#!/usr/bin/env bash
# 麒麟 V10（ARM64 / glibc 2.28）本地模拟编译与运行环境。
#
# 用途：在没有真机的开发机上，复刻 .github/workflows/ci.yml 里
# 「linux-glibc228-release + launch-smoke」那条链路——在 glibc 2.28 的用户态里
# 编出 ARM64 二进制、打出 deb、在干净的容器里装包并真的起一次窗口。
#
# 两条编译路线：
#   cross（默认，快）  在 x86_64 上原生跑编译，产物是 aarch64；链接用的 libc 与
#                       GTK3 / OpenSSL / Mesa 等开发库全部来自 Debian buster 的
#                       arm64 multiarch 源，也就是麒麟 V10 的 2.28 基线。
#   emulated（慢，验真）整个构建在 aarch64 用户态里跑（qemu 模拟），与 CI 的
#                       「ARM64 runner + buster 容器」完全一致，但慢一个数量级。
#
# 原理：
#   * 麒麟 V10 桌面版的用户态底子与 Ubuntu 20.04 同源，但 glibc 上限是 2.28；
#     Debian buster 正好是 glibc 2.28，所以「buster 容器」就是麒麟 V10 的模拟环境。
#   * 本机是 x86_64 时靠 binfmt_misc + qemu-aarch64-static 跑 aarch64 用户态
#     （需要 qemu-user-static 已注册，见文末「前置条件」）。
#
# 用法：
#   scripts/kylin-sim.sh image     # 构建两个镜像（交叉编译 + 模拟执行）
#   scripts/kylin-sim.sh build     # 交叉编译两版 release（ARM64 / glibc 2.28）
#   scripts/kylin-sim.sh emulated  # 纯模拟编译两版（qemu，慢，仅作对照）
#   scripts/kylin-sim.sh audit     # 麒麟兼容基线审计（符号 / 依赖 / deb 契约）
#   scripts/kylin-sim.sh sync      # 同步工作副本（打包用，不动主仓库的 runtime/pi）
#   scripts/kylin-sim.sh pi        # 组装随包 Pi 运行时（ARM64 Node）
#   scripts/kylin-sim.sh package   # 组装便携目录并打出两个 deb
#   scripts/kylin-sim.sh smoke     # 装包 + 真起窗口（buster 与 Ubuntu 20.04）
#   scripts/kylin-sim.sh all       # image → build → audit → sync → pi → package → smoke
#
# 可选环境变量：
#   KYLIN_SIM_IMAGE      模拟执行镜像名（默认 gongwen-kylin-sim:arm64）
#   KYLIN_SIM_CROSS_IMAGE 交叉编译镜像名（默认 gongwen-kylin-cross:amd64）
#   KYLIN_SIM_PLATFORM   模拟目标（默认 linux/arm64）
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${KYLIN_SIM_IMAGE:-gongwen-kylin-sim:arm64}"
CROSS_IMAGE="${KYLIN_SIM_CROSS_IMAGE:-gongwen-kylin-cross:amd64}"
PLATFORM="${KYLIN_SIM_PLATFORM:-linux/arm64}"
DOCKER="${DOCKER:-docker}"

SIM_DIR="$PROJECT_ROOT/dist/kylin-sim"
# 打包与冒烟在「工作副本」里做：随包 Pi 运行时必须落在 <repo>/runtime/pi，
# 而本机开发用的是 x64 的那一份，直接在主仓库里组装 arm64 会把它顶掉。
WORK_DIR="$SIM_DIR/work"
CROSS_TARGET_DIR="$PROJECT_ROOT/target-kylin-cross"
REGISTRY_VOL="gongwen-sim-cargo-registry"

log() { echo "== $*"; }
die() { echo "error: $*" >&2; exit 1; }

require_docker() {
    command -v "$DOCKER" >/dev/null 2>&1 || die "docker not found"
    "$DOCKER" info >/dev/null 2>&1 || die "docker daemon not reachable"
}

# 交叉编译：在 x86_64 容器里编 aarch64 产物（麒麟 V10 的 glibc 2.28 基线）。
cross_run() {
    require_docker
    "$DOCKER" run --rm \
        --platform linux/amd64 \
        -v "$PROJECT_ROOT:/work" \
        -v "$REGISTRY_VOL:/root/.cargo" \
        -e CARGO_TARGET_DIR=/work/target-kylin-cross \
        -e HOME=/root \
        -w /work \
        "$CROSS_IMAGE" bash -lc "$1"
}

# 模拟执行：在 aarch64 用户态里跑命令（与 CI 的 ARM64 runner + buster 容器一致）。
sim_run() {
    require_docker
    "$DOCKER" run --rm \
        --platform "$PLATFORM" \
        -v "$PROJECT_ROOT:/work" \
        -v "$REGISTRY_VOL:/root/.cargo" \
        -e HOME=/root \
        -w /work \
        "$IMAGE" bash -lc "$1"
}

cmd_image() {
    require_docker
    log "构建交叉编译镜像 $CROSS_IMAGE（x86_64 主机 → aarch64 产物）"
    "$DOCKER" build --platform linux/amd64 \
        -f "$PROJECT_ROOT/scripts/kylin-sim/Dockerfile.cross" \
        -t "$CROSS_IMAGE" "$PROJECT_ROOT/scripts/kylin-sim"
    log "构建模拟执行镜像 $IMAGE（$PLATFORM / Debian buster / glibc 2.28）"
    "$DOCKER" build --platform "$PLATFORM" \
        -f "$PROJECT_ROOT/scripts/kylin-sim/Dockerfile" \
        -t "$IMAGE" "$PROJECT_ROOT/scripts/kylin-sim"
}

cmd_build() {
    log "交叉编译两版 release（aarch64 / glibc 2.28 基线）"
    cross_run '
        set -euo pipefail
        cargo build --release --locked --target aarch64-unknown-linux-gnu \
            --no-default-features --features task-assistant,linux-gtk-dialogs
        mkdir -p dist/editions
        cp target-kylin-cross/aarch64-unknown-linux-gnu/release/gongwen-assistant \
            dist/editions/gongwen-assistant
        cargo build --release --locked --target aarch64-unknown-linux-gnu \
            --no-default-features --features ai,linux-gtk-dialogs
        cp target-kylin-cross/aarch64-unknown-linux-gnu/release/gongwen-assistant \
            dist/editions/gongwen-assistant-ai
        file dist/editions/gongwen-assistant dist/editions/gongwen-assistant-ai
    '
}

cmd_emulated() {
    log "纯模拟编译两版 release（qemu 跑 aarch64 用户态，慢，仅作对照）"
    sim_run '
        set -euo pipefail
        uname -m
        getconf GNU_LIBC_VERSION
        cargo build --release --locked --no-default-features \
            --features task-assistant,linux-gtk-dialogs
        mkdir -p dist/editions
        cp target/release/gongwen-assistant dist/editions/gongwen-assistant
        cargo build --release --locked --no-default-features \
            --features ai,linux-gtk-dialogs
        cp target/release/gongwen-assistant dist/editions/gongwen-assistant-ai
        file dist/editions/gongwen-assistant
    '
}

cmd_audit() {
    log "麒麟 V10 兼容基线审计（GLIBC 2.28 / GLIBCXX 3.4.25 / GCC 8.0 上限）"
    sim_run '
        set -euo pipefail
        bash scripts/verify-kylin-compat.sh \
            dist/editions/gongwen-assistant \
            dist/editions/gongwen-assistant-ai
    '
}

# 同步一份工作副本（不含 .git / target / dist / runtime/pi）。
cmd_sync() {
    log "同步工作副本 → $WORK_DIR"
    mkdir -p "$WORK_DIR"
    rsync -a --delete \
        --exclude '.git/' --exclude 'target/' --exclude 'target-kylin-sim/' \
        --exclude 'target-kylin-cross/' --exclude 'dist/' \
        --exclude 'runtime/pi/' --exclude 'tmp/' \
        "$PROJECT_ROOT/" "$WORK_DIR/"
}

# 组装随包 Pi 运行时（ARM64 版 Node + host + 生产依赖）。
cmd_pi() {
    log "组装随包 Pi 运行时（linux-arm64）"
    require_docker
    "$DOCKER" run --rm \
        --platform "$PLATFORM" \
        -v "$WORK_DIR:/work" \
        -e HOME=/root \
        -w /work \
        "$IMAGE" bash -lc '
            set -euo pipefail
            bash scripts/stage-pi-runtime.sh --platform linux-arm64 --force
        '
}

cmd_package() {
    log "组装便携目录并打 deb"
    [ -d "$WORK_DIR" ] || cmd_sync
    mkdir -p "$WORK_DIR/dist/editions"
    cp -f "$PROJECT_ROOT/dist/editions/gongwen-assistant" "$WORK_DIR/dist/editions/" 2>/dev/null || true
    cp -f "$PROJECT_ROOT/dist/editions/gongwen-assistant-ai" "$WORK_DIR/dist/editions/" 2>/dev/null || true
    "$DOCKER" run --rm \
        --platform "$PLATFORM" \
        -v "$WORK_DIR:/work" \
        -e HOME=/root \
        -w /work \
        "$IMAGE" bash -lc '
            set -euo pipefail
            version="$(sed -n "s/^version = \"\(.*\)\"/\1/p" Cargo.toml | head -1)"
            bash scripts/stage-linux-portable.sh \
                dist/editions/gongwen-assistant-ai runtime \
                dist/staging-linux-arm64-ai ai
            bash scripts/stage-linux-portable.sh \
                dist/editions/gongwen-assistant runtime \
                dist/staging-linux-arm64 no-ai
            bash scripts/package-deb.sh "$version" dist/staging-linux-arm64-ai dist arm64 ai
            bash scripts/package-deb.sh "$version" dist/staging-linux-arm64 dist arm64 no-ai
            ls -l dist/*.deb
        '
    mkdir -p "$SIM_DIR/deb"
    cp -f "$WORK_DIR"/dist/*.deb "$SIM_DIR/deb/" 2>/dev/null || true
}

# 在干净的容器里装 deb 并真的起一次窗口（buster = glibc 2.28，ubuntu 20.04 = 麒麟用户态底子）。
run_smoke_in() {
    local image="$1"
    local label="$2"
    local pkg="$3"
    log "装包 + 起窗口：$label（$pkg）"
    "$DOCKER" run --rm \
        --platform "$PLATFORM" \
        -v "$WORK_DIR:/work" \
        -w /work \
        "$image" bash -lc "
            set -euo pipefail
            export DEBIAN_FRONTEND=noninteractive
            if [ -f /etc/os-release ] && grep -q buster /etc/os-release; then
                sed -i -e 's|deb.debian.org/debian|archive.debian.org/debian|g' \
                       -e '/buster-updates/d' /etc/apt/sources.list
            fi
            apt-get -o Acquire::Check-Valid-Until=false update >/dev/null
            apt-get install -y --no-install-recommends \
                xvfb x11-utils x11-apps imagemagick binutils >/dev/null
            deb=\$(ls /work/dist/${pkg}_*_arm64.deb | head -1)
            apt-get install -y --no-install-recommends \"\$deb\" >/dev/null
            bash scripts/verify-deb-install.sh \"\$deb\" || true
            bash scripts/smoke-launch-linux.sh ${pkg} 20 /work/dist/kylin-smoke-$label
        "
}

cmd_smoke() {
    require_docker
    mkdir -p "$SIM_DIR"
    "$DOCKER" pull --platform "$PLATFORM" debian:buster >/dev/null
    "$DOCKER" pull --platform "$PLATFORM" ubuntu:20.04 >/dev/null
    run_smoke_in debian:buster buster gongwen-assistant
    run_smoke_in debian:buster buster-ai gongwen-assistant-ai
    run_smoke_in ubuntu:20.04 ubuntu2004 gongwen-assistant
    run_smoke_in ubuntu:20.04 ubuntu2004-ai gongwen-assistant-ai
}

case "${1:-all}" in
    image) cmd_image ;;
    build) cmd_build ;;
    emulated) cmd_emulated ;;
    audit) cmd_audit ;;
    sync) cmd_sync ;;
    pi) cmd_pi ;;
    package) cmd_package ;;
    smoke) cmd_smoke ;;
    all)
        cmd_image
        cmd_build
        cmd_audit
        cmd_sync
        cmd_pi
        cmd_package
        cmd_smoke
        ;;
    -h|--help)
        sed -n '2,50p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
        ;;
    *) die "unknown command: $1" ;;
esac
