# Caligo Linux headed-login control plane image (issue #42, P2).
# Base images and the official Linux QQ deb are pinned. run.sh assembles the
# build context from the repository plus the local (ignored) QQ deb.

FROM rust:1.97.1-bookworm@sha256:0e2bcaef56d041a486784e54104a81aebe0da44bd03019bd70bc0401e42e4a97 AS caligo-builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY docs/contracts/linux-qq-3.2.36-55723.manifest.json ./docs/contracts/linux-qq-3.2.36-55723.manifest.json
RUN cargo build --release --locked -p caligo-linux --bin caligo-linux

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
    CALIGO_PUBLIC_AUTHORITY=127.0.0.1:57600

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
    x11vnc novnc websockify fonts-noto-cjk ca-certificates passwd \
    && rm -rf /var/lib/apt/lists/*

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
COPY --from=shim-builder /build/caligo_loader.so /opt/caligo/caligo_loader.so
COPY login-loader.js login-agent.js bridge-agent.js login_observer.js entrypoint.sh /opt/caligo/
COPY linux-qq-manifest.json /opt/caligo/linux-qq-manifest.json
RUN chmod 0755 /opt/caligo/caligo-linux /opt/caligo/caligo_loader.so /opt/caligo/entrypoint.sh \
    && chmod 0444 /opt/caligo/login-loader.js /opt/caligo/login-agent.js /opt/caligo/bridge-agent.js /opt/caligo/login_observer.js /opt/caligo/linux-qq-manifest.json

USER qq
VOLUME ["/home/qq", "/var/lib/caligo"]
EXPOSE 57600
HEALTHCHECK --interval=10s --timeout=4s --start-period=45s --retries=3 \
    CMD ["/opt/caligo/caligo-linux", "healthcheck", "--root", "/var/lib/caligo", "--bind", "127.0.0.1:57601", "--require-agent"]
ENTRYPOINT ["/opt/caligo/entrypoint.sh"]
