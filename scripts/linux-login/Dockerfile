# Caligo Linux headed-login control plane image (issue #42, P2).
# Base images and the official Linux QQ deb are pinned. run.sh assembles the
# build context from the repository plus the local (ignored) QQ deb.

FROM rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS caligo-builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY docs/contracts/linux-qq-3.2.36-55723.manifest.json ./docs/contracts/linux-qq-3.2.36-55723.manifest.json
RUN cargo build --release --locked -p caligo-linux --bin caligo-linux \
    && cargo build --release --locked -p caligo-core --bin caligo-media

FROM rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS silk-builder
WORKDIR /build/rust-silk
COPY rust-silk ./
RUN cargo build --release --locked \
    && strip target/release/rust-silk

FROM debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6 AS shim-builder
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY caligo_loader.c /build/caligo_loader.c
# Same LD_PRELOAD package.json memory shim as the issue #41 research probe;
# it only redirects package.json reads to the loader script below.
RUN gcc -shared -fPIC -O2 -o /build/caligo_loader.so /build/caligo_loader.c -ldl \
    && strip /build/caligo_loader.so || true

FROM debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6
ARG APT_MIRROR=deb.debian.org
ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    LC_ALL=C.UTF-8 \
    TZ=UTC \
    DISPLAY=:99 \
    HOME=/home/qq \
    XDG_RUNTIME_DIR=/tmp/runtime-qq \
    CALIGO_ROOT=/var/lib/caligo \
    CALIGO_LOADER_MAIN=/opt/caligo/login-loader.js \
    CALIGO_LOGIN_AGENT=/opt/caligo/login-agent.js \
    CALIGO_BRIDGE_AGENT=/opt/caligo/bridge-agent.js \
    CALIGO_LOGIN_OBSERVER_JS=/opt/caligo/login_observer.js \
    CALIGO_BRIDGE_SOCKET=/run/caligo/core-bridge \
    CALIGO_AGENT_SOCKET=/run/caligo/login.sock \
    CALIGO_AGENT_TOKEN_FILE=/var/lib/caligo/agent.token \
    CALIGO_AGENT_MARKER_DIR=/run/caligo \
    CALIGO_QQ_ROOT=/opt/QQ \
    CALIGO_QQ_MANIFEST=/opt/caligo/linux-qq-manifest.json \
    CALIGO_QQ_WRAPPER_PATH=/opt/QQ/resources/app/wrapper.node \
    CALIGO_PUBLIC_AUTHORITY=127.0.0.1:57600 \
    CALIGO_MEDIA_CONFIG=/opt/caligo/voice-media.json

RUN if [ "$APT_MIRROR" != "deb.debian.org" ]; then \
      sed -i "s|deb.debian.org|$APT_MIRROR|g" /etc/apt/sources.list /etc/apt/sources.list.d/* 2>/dev/null || true; \
    fi \
    && apt-get -o Acquire::Retries=8 -o Acquire::http::Timeout=30 update \
    && apt-get -o Acquire::Retries=8 -o Acquire::http::Timeout=30 install -y --no-install-recommends \
    libgtk-3-0 libnotify4 libnss3 libxss1 libxtst6 xdg-utils libatspi2.0-0 \
    libuuid1 libsecret-1-0 libgbm1 libasound2 libcups2 libdrm2 libxkbcommon0 \
    libxcomposite1 libxdamage1 libxrandr2 libpango-1.0-0 libcairo2 libnspr4 \
    libatk1.0-0 libatk-bridge2.0-0 libx11-xcb1 libxfixes3 libxrender1 libxi6 \
    xvfb dbus-x11 openbox xauth x11-utils x11-xserver-utils procps scrot \
    x11vnc novnc websockify fonts-noto-cjk ca-certificates passwd ffmpeg \
    && rm -rf /var/lib/apt/lists/*

COPY --from=silk-builder /build/rust-silk/target/release/rust-silk /opt/caligo/rust-silk
COPY rust-silk/LICENSE /opt/caligo/rust-silk.LICENSE

# Local media tools are pinned in-image by the exact installed binary hashes
# and version strings (Debian apt repositories are not time-point snapshots).
RUN set -eux \
    && FFMPEG_BIN="$(readlink -f /usr/bin/ffmpeg)" \
    && FFPROBE_BIN="$(readlink -f /usr/bin/ffprobe)" \
    && FFMPEG_SHA="$(sha256sum "$FFMPEG_BIN" | awk '{print $1}')" \
    && FFPROBE_SHA="$(sha256sum "$FFPROBE_BIN" | awk '{print $1}')" \
    && FFMPEG_VERSION="$(ffmpeg -version | head -n 1 | sed -n 's/^ffmpeg version \([^ ]*\).*/\1/p')" \
    && FFPROBE_VERSION="$(ffprobe -version | head -n 1 | sed -n 's/^ffprobe version \([^ ]*\).*/\1/p')" \
    && SILK_BIN=/opt/caligo/rust-silk \
    && SILK_SHA="$(sha256sum "$SILK_BIN" | awk '{print $1}')" \
    && SILK_VERSION="$("$SILK_BIN" --version | tr -d '\r\n')" \
    && test -n "$FFMPEG_VERSION" && test -n "$FFPROBE_VERSION" && test -n "$SILK_VERSION" \
    && test "$SILK_VERSION" = "silk-sdk 1.0.9.6" \
    && chmod 0755 "$SILK_BIN" && chmod 0444 /opt/caligo/rust-silk.LICENSE \
    && mkdir -p /opt/caligo \
    && printf '{"ffmpeg":{"executable":"%s","sha256":"%s","version":"%s","license":{"name":"FFmpeg","source":"Debian bookworm ffmpeg package"}},"ffprobe":{"executable":"%s","sha256":"%s","version":"%s","license":{"name":"FFmpeg","source":"Debian bookworm ffmpeg package"}},"silk_decoder":{"executable":"%s","sha256":"%s","version":"%s","license":{"name":"BSD-3-Clause","source":"https://github.com/wangnov/rust-silk/tree/7d4fd9eb265ac44b6d76bda4002d327651a022c0","path":"/opt/caligo/rust-silk.LICENSE"}},"silk_encoder":{"executable":"%s","sha256":"%s","version":"%s","license":{"name":"BSD-3-Clause","source":"https://github.com/wangnov/rust-silk/tree/7d4fd9eb265ac44b6d76bda4002d327651a022c0","path":"/opt/caligo/rust-silk.LICENSE"}},"work_root":"/var/lib/caligo/media-jobs"}\n' \
      "$FFMPEG_BIN" "$FFMPEG_SHA" "$FFMPEG_VERSION" "$FFPROBE_BIN" "$FFPROBE_SHA" "$FFPROBE_VERSION" \
      "$SILK_BIN" "$SILK_SHA" "$SILK_VERSION" "$SILK_BIN" "$SILK_SHA" "$SILK_VERSION" \
      > /opt/caligo/voice-media.json \
    && chmod 0444 /opt/caligo/voice-media.json

# Pinned official Linux QQ package (3.2.36-55723, amd64).
COPY QQ_3.2.36_261216_amd64_01.deb /tmp/qq.deb
RUN echo "68da7d61a0798f79e65788fb8c07497e1800954c3b7110e510a576d21312f48c  /tmp/qq.deb" | sha256sum -c - \
    && dpkg-deb -x /tmp/qq.deb / \
    && rm /tmp/qq.deb \
    && ln -sf /opt/QQ/qq /usr/bin/qq \
    && chown -R root:root /opt/QQ \
    && chmod -R a-w /opt/QQ
RUN chmod 4755 /opt/QQ/chrome-sandbox || true

RUN useradd -m -u 1000 -s /bin/bash qq \
    && mkdir -p /opt/caligo /var/lib/caligo /run/caligo /home/qq/.config \
    && chown -R qq:qq /home/qq /var/lib/caligo /run/caligo \
    && chmod 0700 /var/lib/caligo /run/caligo

COPY --from=caligo-builder /src/target/release/caligo-linux /opt/caligo/caligo-linux
COPY --from=caligo-builder /src/target/release/caligo-media /opt/caligo/caligo-media
COPY --from=shim-builder /build/caligo_loader.so /opt/caligo/caligo_loader.so
COPY login-loader.js login-agent.js bridge-agent.js login_observer.js entrypoint.sh /opt/caligo/
COPY linux-qq-manifest.json /opt/caligo/linux-qq-manifest.json
RUN chmod 0755 /opt/caligo/caligo-linux /opt/caligo/caligo-media /opt/caligo/caligo_loader.so /opt/caligo/rust-silk /opt/caligo/entrypoint.sh \
    && chmod 0444 /opt/caligo/login-loader.js /opt/caligo/login-agent.js /opt/caligo/bridge-agent.js /opt/caligo/login_observer.js /opt/caligo/linux-qq-manifest.json /opt/caligo/voice-media.json /opt/caligo/rust-silk.LICENSE

USER qq
VOLUME ["/home/qq", "/var/lib/caligo"]
EXPOSE 57600
HEALTHCHECK --interval=10s --timeout=4s --start-period=45s --retries=3 \
    CMD ["/opt/caligo/caligo-linux", "healthcheck", "--root", "/var/lib/caligo", "--bind", "127.0.0.1:57601", "--require-agent"]
ENTRYPOINT ["/opt/caligo/entrypoint.sh"]
