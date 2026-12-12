#!/usr/bin/env bash
# 麒麟 V10（ARM64 / glibc 2.28）兼容基线审计。
#
# 用法：
#   scripts/verify-kylin-compat.sh [--deb <deb>] [--node <node>] <binary> [<binary>...]
#
# 麒麟 V10 桌面版的用户态与 Ubuntu 20.04 同基线（glibc 2.28、GCC 8/9、Mesa 20.x），
# 但它自带的软件源里部分包还是旧名，dpkg 认不出新名字会直接拒装；老 Mesa 的 GLX 也
# 常常给不出合规上下文。二进制在 Debian buster 容器里编出来只是「glibc 够低」，不等于
# 在麒麟上装得上、跑得起来，所以这里把能静态查的契约一次查完：
#
#   1. 二进制是 AArch64，ELF 解释器在当前系统上存在；
#   2. 引用的最高 GLIBC_ / GLIBCXX_ / GCC_ 符号版本不超过麒麟 V10 的上限
#      （2.28 / 3.4.25 / 8.0），超限时把具体是哪些符号列出来；
#   3. ldd 里没有 "not found"；
#   4. deb：架构 arm64、Depends 带 libc6 (>= 2.28)、内部用 xz 压缩（老 dpkg 不认
#      zstd）、三处已知改名依赖必须「新名 | 旧名」两个都给，且带软件渲染兜底要用的
#      libgl1-mesa-dri；
#   5. 随包 Node 交给 scripts/check-node-glibc.sh 复核。
#
# 只做静态审计，不启动程序；「装得上、起得来」由 scripts/verify-deb-install.sh 与
# scripts/smoke-launch-linux.sh 在 Ubuntu 20.04（麒麟 V10 的底子）里真跑一次。
#
# 依赖：binutils（readelf / objdump / ar）、coreutils；查 deb 还需要 dpkg-deb。
set -euo pipefail

# readelf / objdump 的输出随 locale 变（中文环境下 “Machine:” 变成「机器:」），
# 下面的解析按英文关键字匹配，所以统一按 C locale 输出。
export LC_ALL=C

MAX_GLIBC="2.28"
MAX_GLIBCXX="3.4.25"
MAX_GCC="8.0"
EXPECT_MACHINE="${KYLIN_EXPECT_MACHINE:-AArch64}"

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

DEB=""
NODE=""
binaries=()

while [ "$#" -gt 0 ]; do
    case "$1" in
        --deb) DEB="${2:?--deb needs a path}"; shift 2 ;;
        --node) NODE="${2:?--node needs a path}"; shift 2 ;;
        -h|--help)
            sed -n '2,30p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            binaries+=("$1")
            shift
            ;;
    esac
done

if [ "${#binaries[@]}" -eq 0 ] && [ -z "$DEB" ] && [ -z "$NODE" ]; then
    echo "usage: verify-kylin-compat.sh [--deb <deb>] [--node <node>] <binary> [<binary>...]" >&2
    exit 2
fi

for tool in readelf objdump; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "error: $tool not found (binutils is required for the Kylin V10 audit)" >&2
        exit 1
    }
done

failed=0
fail() {
    echo "error: $*" >&2
    failed=1
}

# 版本比较：a > b 时返回 0（sort -V 认 2.28 < 2.3.1 这种写法）。
version_gt() {
    [ "$1" != "$2" ] || return 1
    [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n 1)" = "$1" ]
}

# 某个符号版本前缀（如 GLIBC）在本二进制里出现的全部版本，从低到高。
symbol_versions() {
    objdump -T "$1" 2>/dev/null \
        | grep -oE "$2_[0-9]+(\.[0-9]+)+" \
        | sed "s/^$2_//" \
        | sort -Vu
}

# 列出引用了某个具体版本的符号名，超限时用来定位是哪段代码带进来的。
symbols_of_version() {
    local binary="$1" prefix="$2" version="$3" escaped
    escaped="${version//./\\.}"
    # 没匹配到也要接着走：这里的 grep 无输出只是「没列出符号」，
    # 不能让 set -e 把整个审计提前结束掉。
    objdump -T "$binary" 2>/dev/null \
        | grep -E "$prefix_${escaped}([^0-9]|\$)" \
        | awk '{ print "      " $NF }' \
        | sort -u || true
}

audit_symbol_family() {
    local binary="$1" prefix="$2" max="$3"
    local versions version offending=0
    versions="$(symbol_versions "$binary" "$prefix" || true)"
    [ -n "$versions" ] || return 0
    while read -r version; do
        [ -n "$version" ] || continue
        if version_gt "$version" "$max"; then
            offending=1
            echo "   ${prefix}_${version} 超出麒麟 V10 上限 ${prefix}_${max}，引用它的符号："
            symbols_of_version "$binary" "$prefix" "$version"
        fi
    done <<< "$versions"
    if [ "$offending" -ne 0 ]; then
        fail "$binary requires a $prefix version newer than $max"
    else
        echo "   ${prefix}: 最高 $(printf '%s' "$versions" | tail -n 1) <= $max"
    fi
}

audit_binary() {
    local binary="$1"
    echo "== 二进制：$binary"
    [ -f "$binary" ] || { fail "not found: $binary"; return; }

    local machine
    machine="$(readelf -h "$binary" | awk -F: '/Machine:/ { gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2); print $2 }')"
    echo "   ELF machine: [$machine]"
    case "$machine" in
        *"$EXPECT_MACHINE"*) ;;
        *) fail "$binary is not $EXPECT_MACHINE (got: $machine)" ;;
    esac

    local interpreter
    interpreter="$(readelf -l "$binary" 2>/dev/null | sed -n 's/.*interpreter: \(.*\)\]/\1/p' | head -n 1 || true)"
    if [ -z "$interpreter" ]; then
        echo "   解释器：静态链接或读不到，跳过"
    elif [ ! -e "$interpreter" ]; then
        fail "$binary needs interpreter $interpreter, which is missing on this system"
    else
        echo "   解释器：$interpreter"
    fi

    audit_symbol_family "$binary" GLIBC "$MAX_GLIBC"
    audit_symbol_family "$binary" GLIBCXX "$MAX_GLIBCXX"
    audit_symbol_family "$binary" GCC "$MAX_GCC"

    local out
    out="$(ldd "$binary" 2>&1)" || true
    if printf '%s\n' "$out" | grep -qF 'not a dynamic executable'; then
        echo "   ldd：静态链接，放行"
    elif printf '%s\n' "$out" | grep -F 'not found'; then
        fail "$binary has unresolved shared libraries"
    fi
}

# 已知改名依赖：麒麟 V10 / buster 上还是旧名，新名只在新发行版上有。两个名字都得写。
require_both_names() {
    local field="$1" new="$2" old="$3" label="$4"
    if ! printf '%s' "$field" | grep -qF "$new" && ! printf '%s' "$field" | grep -qF "$old"; then
        return 0
    fi
    if printf '%s' "$field" | grep -qF "$new" && printf '%s' "$field" | grep -qF "$old"; then
        echo "   $label：$new | $old 两选一齐备"
    else
        fail "$label 必须同时写 $new | $old（麒麟 V10 上只有旧名 $old）"
    fi
}

audit_deb() {
    local deb="$1"
    echo "== deb：$deb"
    [ -f "$deb" ] || { fail "not found: $deb"; return; }
    command -v dpkg-deb >/dev/null 2>&1 || { fail "dpkg-deb not found"; return; }

    local arch depends recommends
    arch="$(dpkg-deb -f "$deb" Architecture)"
    echo "   Architecture: $arch"
    [ "$arch" = "arm64" ] || fail "$deb is not arm64 (got: $arch)"

    depends="$(dpkg-deb -f "$deb" Depends)"
    recommends="$(dpkg-deb -f "$deb" Recommends || true)"

    if printf '%s' "$depends" | grep -qE 'libc6 *\(>= *2\.28\)'; then
        echo "   Depends 带 libc6 (>= 2.28)"
    else
        fail "$deb 的 Depends 没有 libc6 (>= 2.28)"
    fi

    # 软件渲染兜底：老 Mesa 给不出 GLX 上下文时程序要退回 llvmpipe，缺这个包装不上驱动。
    if printf '%s' "$depends" | grep -qF 'libgl1-mesa-dri'; then
        echo "   Depends 带 libgl1-mesa-dri（软件渲染兜底）"
    else
        fail "$deb 的 Depends 缺 libgl1-mesa-dri，麒麟 V10 上图形环境不可用时没有软件渲染可退"
    fi

    require_both_names "$depends" 'libgdk-pixbuf-2.0-0' 'libgdk-pixbuf2.0-0' 'gdk-pixbuf'
    require_both_names "$depends" 'libgcc-s1' 'libgcc1' 'libgcc'
    require_both_names "$recommends" 'libburn4t64' 'libburn4' 'libburn'

    # 压缩格式：老 dpkg 不认 zstd，包必须是 xz。
    if command -v ar >/dev/null 2>&1; then
        local members
        members="$(ar t "$deb")"
        if printf '%s\n' "$members" | grep -qE '^control\.tar\.xz$' \
            && printf '%s\n' "$members" | grep -qE '^data\.tar\.xz$'; then
            echo "   压缩：xz（老 dpkg 可解）"
        else
            fail "$deb 不是 xz 压缩，老 dpkg（麒麟 V10）解不开：$(printf '%s' "$members" | tr '\n' ' ')"
        fi
    else
        echo "   压缩：没找到 ar，跳过压缩格式检查"
    fi
}

for binary in "${binaries[@]}"; do
    audit_binary "$binary"
done

if [ -n "$DEB" ]; then
    audit_deb "$DEB"
fi

if [ -n "$NODE" ]; then
    echo "== 随包 Node：$NODE"
    bash "$PROJECT_ROOT/scripts/check-node-glibc.sh" "$NODE" "$MAX_GLIBC" "$MAX_GLIBCXX"
fi

if [ "$failed" -ne 0 ]; then
    echo "error: 麒麟 V10 兼容基线审计未通过" >&2
fi
exit "$failed"
