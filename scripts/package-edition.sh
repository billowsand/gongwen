#!/usr/bin/env bash
# Sourced by the native packaging scripts after setting EDITION.
# 默认版是非 AI 版（无后缀）；AI 版单独编译并使用 -ai 后缀。
case "$EDITION" in
    no-ai) EDITION_SUFFIX="" ;;
    ai) EDITION_SUFFIX="-ai" ;;
    *) echo "error: invalid edition: $EDITION (expected ai or no-ai)" >&2; exit 1 ;;
esac

# 应用拒绝以 root 启动（src/is903_writer/helper.rs：只有 IS903 助手能在管理员
# 权限下运行），而容器里打包默认就是 root。版本核对只是打印一行，不需要任何权限，
# 所以 root 下改用 setpriv 降权执行——它属于 util-linux、不走 PAM，容器里比
# runuser / su 稳。非 root 环境保持原样。
UNPRIVILEGED_UID=65534
UNPRIVILEGED_GID=65534

run_unprivileged() {
    if [ "$(id -u)" -ne 0 ]; then
        "$@"
        return
    fi
    if ! command -v setpriv >/dev/null 2>&1; then
        echo "error: 以 root 运行时需要 setpriv（util-linux）降权执行：$1" >&2
        return 1
    fi
    setpriv --reuid="$UNPRIVILEGED_UID" --regid="$UNPRIVILEGED_GID" --clear-groups -- "$@"
}

check_package_binary() {
    local actual
    actual="$(run_unprivileged "$1" --build-edition)" || return 1
    if [ "$actual" != "$EDITION" ]; then
        echo "error: expected $EDITION binary, got '$actual': $1" >&2
        return 1
    fi
}

check_package_resources() {
    if [ "$EDITION" = no-ai ]; then
        local relative
        for relative in runtime/pi skills config.example.json; do
            if [ -e "$1/$relative" ] || [ -L "$1/$relative" ]; then
                echo "error: AI resource in no-ai staging: $1/$relative" >&2
                return 1
            fi
        done
    fi
}
