# Caligo Linux headed-login research probe image (research-only).
# Build context is assembled by run.sh from this directory plus the pinned
# official QQ deb; see README.md. Base image is pinned by index digest.
FROM debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6 AS shim-builder
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY caligo_loader.c /build/caligo_loader.c
RUN gcc -shared -fPIC -O2 -o /build/caligo_loader.so /build/caligo_loader.c -ldl \
    && strip /build/caligo_loader.so || true

FROM debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6
ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    LC_ALL=C.UTF-8 \
    TZ=UTC \
    DISPLAY=:99 \
    HOME=/home/qq \
    XDG_RUNTIME_DIR=/tmp/runtime-qq \
    CALIGO_PROBE_DIR=/probe \
    CALIGO_LOADER_MAIN=../../../caligo/probe-loader.js

RUN apt-get update && apt-get install -y --no-install-recommends \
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
    && chmod 4755 /opt/QQ/chrome-sandbox || true

RUN useradd -m -u 1000 -s /bin/bash qq \
    && mkdir -p /opt/caligo /probe /home/qq/.config \
    && chown -R qq:qq /home/qq /probe

COPY --from=shim-builder /build/caligo_loader.so /opt/caligo/caligo_loader.so
COPY probe-loader.js probe-agent.js entrypoint.sh /opt/caligo/
RUN chmod 0755 /opt/caligo/caligo_loader.so /opt/caligo/entrypoint.sh \
    && chmod 0444 /opt/caligo/probe-loader.js /opt/caligo/probe-agent.js

USER qq
ENTRYPOINT ["/opt/caligo/entrypoint.sh"]
