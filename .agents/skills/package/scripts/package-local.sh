#!/usr/bin/env bash
# package 技能入口：自动识别 Linux / macOS 环境，打包并安装指定版本的公文助手。
#
# 用法: package-local.sh <no-ai|ai|all> [--no-install]
#
#   no-ai         只打包并安装非 AI 版「公文助手」
#   ai            只打包并安装 AI 版「公文助手 AI 版」
#   all           先 no-ai 后 ai，两版都打包并安装
#   --no-install  只打包，不安装（Arch 走包内容自检，macOS 不打开 DMG）
#
# 平台分派：
#   Arch / Omarchy  scripts/package-arch-local.sh（编译 → 便携目录 → makepkg → pacman -U）
#   Debian / Ubuntu / 麒麟  cargo → stage-linux-portable.sh → package-deb.sh → dpkg -i
#   macOS           scripts/package-dmg.sh，然后 open DMG（由用户手动拖入应用程序）
# Windows 请用同目录的 package-local.ps1。
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../../../.." && pwd -P)"
cd "$PROJECT_ROOT"

usage() {
    cat <<'EOF'
用法: package-local.sh <no-ai|ai|all> [--no-install]

  no-ai         只打包并安装非 AI 版「公文助手」
  ai            只打包并安装 AI 版「公文助手 AI 版」
  all           先 no-ai 后 ai，两版都打包并安装
  --no-install  只打包，不安装
  -h, --help    显示本帮助
EOF
}

EDITION_ARG=""
DO_INSTALL=1
while [ $# -gt 0 ]; do
    case "$1" in
        no-ai|ai|all)
            if [ -n "$EDITION_ARG" ]; then
                echo "error: 只能指定一个版本参数（no-ai / ai / all）" >&2
                usage >&2
                exit 2
            fi
            EDITION_ARG="$1"
            ;;
        --no-install) DO_INSTALL=0 ;;
        -h|--help) usage; exit 0 ;;
        *)
            echo "error: 不认识的参数：$1" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

if [ -z "$EDITION_ARG" ]; then
    usage >&2
    exit 2
fi

case "$EDITION_ARG" in
    no-ai) EDITIONS=(no-ai) ;;
    ai) EDITIONS=(ai) ;;
    all) EDITIONS=(no-ai ai) ;;
esac

NEED_AI=0
for edition in "${EDITIONS[@]}"; do
    [ "$edition" = ai ] && NEED_AI=1
done

VERSION="$(awk '/^version = "/ { gsub(/^version = "|"/, ""); print; exit }' Cargo.toml)"
if [ -z "$VERSION" ]; then
    echo "error: 无法从 Cargo.toml 读取版本号" >&2
    exit 1
fi

OS_NAME="$(uname -s)"
if [ -r /etc/os-release ]; then
    OS_PRETTY="$(. /etc/os-release >/dev/null 2>&1; printf '%s' "${PRETTY_NAME:-Linux}")"
else
    OS_PRETTY="$OS_NAME"
fi
UNAME_M="$(uname -m)"

detect_platform() {
    case "$OS_NAME" in
        Linux)
            if command -v pacman >/dev/null 2>&1 && command -v makepkg >/dev/null 2>&1; then
                printf 'arch\n'
            elif command -v dpkg-deb >/dev/null 2>&1 &&
                { [ -f /etc/debian_version ] || grep -qiE 'debian|ubuntu|kylin' /etc/os-release 2>/dev/null; }; then
                printf 'debian\n'
            else
                printf 'unsupported\n'
            fi
            ;;
        Darwin) printf 'macos\n' ;;
        MINGW*|MSYS*|CYGWIN*) printf 'windows-bash\n' ;;
        *) printf 'unsupported\n' ;;
    esac
}

PLATFORM="$(detect_platform)"
case "$PLATFORM" in
    windows-bash)
        echo "error: 检测到 Windows Shell，请用 PowerShell 运行：" >&2
        echo "       powershell.exe -ExecutionPolicy Bypass -NoProfile -File .agents\\skills\\package\\scripts\\package-local.ps1 $EDITION_ARG" >&2
        exit 2
        ;;
    unsupported)
        echo "error: 不支持当前系统（$OS_PRETTY / $OS_NAME）。支持 Arch/Omarchy、Debian/Ubuntu/麒麟、macOS、Windows。" >&2
        exit 1
        ;;
esac

if ! command -v cargo >/dev/null 2>&1; then
    echo "error: 找不到 cargo；请先安装 Rust 稳定工具链" >&2
    exit 1
fi

echo "== 环境：$OS_PRETTY · $UNAME_M · 平台 $PLATFORM · 版本 $VERSION · 选择 $EDITION_ARG"

# 返回本机对应的 Pi 运行时架构（x64 / arm64）。
host_pi_arch() {
    case "$UNAME_M" in
        x86_64|amd64) printf 'x64\n' ;;
        aarch64|arm64) printf 'arm64\n' ;;
        *)
            echo "error: 不支持的架构：$UNAME_M（只支持 x86_64/amd64 与 aarch64/arm64）" >&2
            exit 1
            ;;
    esac
}
PI_ARCH="$(host_pi_arch)"
PI_PLATFORM="linux-$PI_ARCH"
[ "$PLATFORM" = macos ] && PI_PLATFORM="darwin-$PI_ARCH"

# 检查随包字体 runtime，返回其绝对路径；缺失时给出与 CI 一致的补齐办法。
ensure_runtime_fonts() {
    local runtime_dir="${GONGWEN_RUNTIME_DIR:-$PROJECT_ROOT/runtime}"
    if [ ! -f "$runtime_dir/SHA256SUMS.txt" ] || [ ! -f "$runtime_dir/fonts/GWFangSong.ttf" ]; then
        echo "error: 缺少随包 runtime 字体或清单（$runtime_dir/SHA256SUMS.txt / fonts/GWFangSong.ttf）。" >&2
        echo "       先下载并解压 gongwen-runtime v0.8.4 的 runtime.zip 到 runtime/：" >&2
        echo "       curl -fL --retry 3 https://github.com/billowsand/gongwen-runtime/releases/download/v0.8.4/runtime.zip -o /tmp/gongwen-runtime.zip" >&2
        echo "       unzip -qo /tmp/gongwen-runtime.zip -d runtime" >&2
        exit 1
    fi
    (cd "$runtime_dir" && pwd -P)
}

# 确保 runtime/pi 是当前目标平台版本且校验通过；缺失、平台不符或校验失败时自动重新组装。
ensure_pi_runtime() {
    local platform="$1"
    local pi_dir="$PROJECT_ROOT/runtime/pi"
    local manifest="$pi_dir/manifest.json"
    if [ -f "$manifest" ] &&
        grep -Eq "\"platform\"[[:space:]]*:[[:space:]]*\"${platform}\"" "$manifest" &&
        [ -x "$pi_dir/bin/node" ] &&
        "$pi_dir/bin/node" "$PROJECT_ROOT/scripts/pi-runtime-verify.mjs" "$pi_dir" "$platform" >/dev/null 2>&1; then
        return 0
    fi
    echo "== 组装 Pi 运行时（$platform）：scripts/stage-pi-runtime.sh --platform $platform --force"
    bash "$PROJECT_ROOT/scripts/stage-pi-runtime.sh" --platform "$platform" --force
}

# ---------------------------------------------------------------- Arch / Omarchy
if [ "$PLATFORM" = arch ]; then
    ensure_runtime_fonts >/dev/null
    if [ "$NEED_AI" -eq 1 ]; then
        ensure_pi_runtime "$PI_PLATFORM"
    fi
    for edition in "${EDITIONS[@]}"; do
        echo "== [Arch/Omarchy] $edition"
        arch_args=(--edition "$edition")
        if [ "$DO_INSTALL" -eq 0 ]; then
            arch_args+=(--no-install)
        fi
        GONGWEN_RUNTIME_DIR="${GONGWEN_RUNTIME_DIR:-$PROJECT_ROOT/runtime}" \
            bash "$PROJECT_ROOT/scripts/package-arch-local.sh" "${arch_args[@]}"
    done
    echo "== 完成：$EDITION_ARG"
    exit 0
fi

# ---------------------------------------------------------------- macOS
if [ "$PLATFORM" = macos ]; then
    RUNTIME_DIR="$(ensure_runtime_fonts)"
    if [ "$NEED_AI" -eq 1 ]; then
        ensure_pi_runtime "$PI_PLATFORM"
    fi
    OUT_DIR="$PROJECT_ROOT/dist/macos"
    DMGS=()
    for edition in "${EDITIONS[@]}"; do
        echo "== [macOS] 打包 $edition"
        dmg_args=(--edition "$edition" --output "$OUT_DIR")
        if [ "$edition" = ai ]; then
            dmg_args+=(--require-pi)
        fi
        bash "$PROJECT_ROOT/scripts/package-dmg.sh" "${dmg_args[@]}"

        suffix=""
        [ "$edition" = ai ] && suffix="-ai"
        dmg="$OUT_DIR/gongwen-assistant${suffix}-${VERSION}-macos-${UNAME_M}.dmg"
        if [ ! -f "$dmg" ]; then
            echo "error: 没有找到预期产物：$dmg" >&2
            exit 1
        fi
        DMGS+=("$dmg")
        echo "== 安装包：$dmg"
        cat "$dmg.sha256"
    done

    if [ "$DO_INSTALL" -eq 1 ]; then
        for dmg in "${DMGS[@]}"; do
            echo "== 打开 DMG：$dmg"
            open "$dmg"
        done
        cat <<'EOF'
== 已打开 DMG，等待手动安装：
   - 非 AI 版：把「公文助手.app」拖入「应用程序」
   - AI 版：把「公文助手 AI 版.app」拖入「应用程序」
   拖入后推出磁盘映像。若系统提示无法打开（本机未配置 Developer ID 签名），
   在「应用程序」里右键应用 → 打开 → 再确认打开。
EOF
    else
        echo "== --no-install：未打开 DMG，未安装"
    fi
    exit 0
fi

# ---------------------------------------------------------------- Debian / Ubuntu / 麒麟
ARCH="$(dpkg --print-architecture 2>/dev/null || true)"
case "$ARCH" in
    amd64) STAGING_ARCH="x86_64" ;;
    arm64) STAGING_ARCH="arm64" ;;
    *)
        echo "error: 不支持的 Debian 架构：${ARCH:-unknown}（只支持 amd64 / arm64）" >&2
        exit 1
        ;;
esac

RUNTIME_DIR="$(ensure_runtime_fonts)"
if [ "$NEED_AI" -eq 1 ]; then
    ensure_pi_runtime "$PI_PLATFORM"
fi

DEB_FILES=()
PACKAGE_NAMES=()
PACKAGE_EDITIONS=()

for edition in "${EDITIONS[@]}"; do
    suffix=""
    [ "$edition" = ai ] && suffix="-ai"
    package="gongwen-assistant${suffix}"

    echo "== [Debian] 编译 $edition（linux-gtk-dialogs）"
    if [ "$edition" = ai ]; then
        cargo build --release --locked --no-default-features --features ai,linux-gtk-dialogs
    else
        cargo build --release --locked --no-default-features --features task-assistant,linux-gtk-dialogs
    fi
    binary="$PROJECT_ROOT/target/release/gongwen-assistant"
    if [ ! -x "$binary" ]; then
        echo "error: 编译后找不到二进制：$binary" >&2
        exit 1
    fi

    staging="$PROJECT_ROOT/dist/staging-linux-${STAGING_ARCH}${suffix}"
    echo "== [Debian] 组装便携目录：$staging"
    rm -rf "$staging"
    bash "$PROJECT_ROOT/scripts/stage-linux-portable.sh" \
        "$binary" "$RUNTIME_DIR" "$staging" "$edition"

    echo "== [Debian] 生成 deb：$package"
    bash "$PROJECT_ROOT/scripts/package-deb.sh" \
        "$VERSION" "$staging" "$PROJECT_ROOT/dist" "$ARCH" "$edition"

    deb="$PROJECT_ROOT/dist/${package}_${VERSION}_${ARCH}.deb"
    if [ ! -f "$deb" ]; then
        echo "error: 没有找到预期产物：$deb" >&2
        exit 1
    fi
    deb_name="$(basename "$deb")"
    (
        cd "$PROJECT_ROOT/dist"
        sha256sum "$deb_name" | awk -v name="$deb_name" '{ printf "%s  %s\n", $1, name }' >"$deb_name.sha256"
    )
    echo "== 安装包：$deb"
    cat "$deb.sha256"

    DEB_FILES+=("$deb")
    PACKAGE_NAMES+=("$package")
    PACKAGE_EDITIONS+=("$edition")
done

# 以 root 或 sudo/pkexec 运行；pkexec 每次调用都可能弹一次桌面授权框。
if [ "$DO_INSTALL" -eq 1 ]; then
    if [ "$(id -u)" -eq 0 ]; then
        run_root() { env DEBIAN_FRONTEND=noninteractive "$@"; }
    elif sudo -n true >/dev/null 2>&1; then
        run_root() { sudo env DEBIAN_FRONTEND=noninteractive "$@"; }
    elif command -v pkexec >/dev/null 2>&1; then
        echo "== 没有免密 sudo，使用 pkexec（可能弹出桌面授权框）"
        run_root() { pkexec /usr/bin/env DEBIAN_FRONTEND=noninteractive "$@"; }
    else
        echo "error: 安装需要管理员权限，但没有 root、免密 sudo 或 pkexec。" >&2
        echo "       请手动执行：" >&2
        for deb in "${DEB_FILES[@]}"; do
            echo "       sudo dpkg -i $deb" >&2
        done
        exit 1
    fi
fi

check_binary_edition() {
    local binary="$1" expected="$2" actual
    if [ "$(id -u)" -eq 0 ] && command -v setpriv >/dev/null 2>&1; then
        actual="$(setpriv --reuid=65534 --regid=65534 --clear-groups "$binary" --build-edition)"
    else
        actual="$("$binary" --build-edition)"
    fi
    if [ "$actual" != "$expected" ]; then
        echo "error: 安装的二进制版本不符：期望 $expected，实际 '$actual'（$binary）" >&2
        exit 1
    fi
}

if [ "$DO_INSTALL" -eq 1 ]; then
    for i in "${!DEB_FILES[@]}"; do
        deb="${DEB_FILES[$i]}"
        package="${PACKAGE_NAMES[$i]}"
        edition="${PACKAGE_EDITIONS[$i]}"

        echo "== [Debian] 安装 $package（dpkg -i）"
        if ! run_root dpkg -i "$deb"; then
            echo "== dpkg -i 未完成，尝试用 apt-get -f install -y 补齐依赖并配置"
            if command -v apt-get >/dev/null 2>&1; then
                if ! run_root apt-get -f install -y; then
                    echo "error: 依赖补齐失败。离线环境请先准备依赖源，或手动执行：" >&2
                    echo "       sudo dpkg -i $deb && sudo apt-get -f install" >&2
                    exit 1
                fi
            else
                echo "error: 缺少依赖且系统没有 apt-get；请补齐依赖后手动执行：sudo dpkg -i $deb" >&2
                exit 1
            fi
        fi

        status="$(dpkg-query -W -f='${Status}' "$package" 2>/dev/null || true)"
        if [ "$status" != "install ok installed" ]; then
            echo "error: $package 未处于已安装状态（status: ${status:-unknown}）" >&2
            exit 1
        fi
        installed_version="$(dpkg-query -W -f='${Version}' "$package")"
        check_binary_edition "/opt/$package/gongwen-assistant" "$edition"
        echo "== 已安装：$package $installed_version（/opt/$package/gongwen-assistant，edition=$edition）"
    done
else
    echo "== --no-install：已生成安装包，未安装"
fi

echo "== 完成：$EDITION_ARG"
for deb in "${DEB_FILES[@]}"; do
    echo "   安装包：$deb"
    echo "   校验：$(cat "$deb.sha256")"
done
