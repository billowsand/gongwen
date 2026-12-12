# 麒麟 V10（ARM64 / glibc 2.28）模拟构建环境。
#
# 麒麟 V10 桌面版的用户态与 Ubuntu 20.04 同基线，但 glibc 上限是 2.28；
# Debian buster 是 glibc 2.28，正好当「麒麟 V10 用户态底子」。
# 本机是 x86_64，靠 binfmt_misc + qemu-aarch64-static 跑 aarch64 用户态。
FROM debian:buster

RUN set -eux; \
    sed -i \
        -e 's|deb.debian.org/debian|archive.debian.org/debian|g' \
        -e 's|security.debian.org/debian-security|archive.debian.org/debian-security|g' \
        -e '/buster-updates/d' \
        /etc/apt/sources.list; \
    apt-get -o Acquire::Check-Valid-Until=false update; \
    apt-get install -y --no-install-recommends \
        ca-certificates curl git unzip zip jq xz-utils file binutils util-linux \
        build-essential pkg-config perl \
        libegl1-mesa-dev libgl1-mesa-dev libgtk-3-dev libssl-dev libwayland-dev \
        libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb1-dev \
        libxkbcommon-dev \
        xvfb x11-utils x11-apps imagemagick; \
    rm -rf /var/lib/apt/lists/*

# Rust 工具链：与 CI 同一来源（rustup stable）。
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --profile minimal --default-toolchain stable
ENV PATH="/root/.cargo/bin:${PATH}"

# 冒烟脚本要用：软件渲染 + 窗口检查。
ENV LIBGL_ALWAYS_SOFTWARE=1
ENV GALLIUM_DRIVER=llvmpipe
ENV DEBIAN_FRONTEND=noninteractive

WORKDIR /work
CMD ["bash"]
