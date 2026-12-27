# Glacier LINE Backuper (GLB) — Server Edition Dockerfile
# Pattern: jlesage/baseimage-gui (Xvnc + Openbox + noVNC + /config persistence)
# Runtime downloads Chrome for Testing + official LINE extension into /config on first login
# without redistributing third-party binaries inside this image.

# ---------- Stage 1: Build shared React frontend ----------
FROM node:22-alpine AS web-builder
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

# ---------- Stage 2: Build Rust glb-server binary ----------
FROM rust:1-bookworm AS rust-builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
COPY rules/ ./rules/
# Keep apps/desktop out of server build by building glb-server directly
RUN sed -i '/"apps\/desktop"/d' Cargo.toml \
    && cargo build --release -p glb-server -p glb-line-reader

# ---------- Stage 3: Minimal GUI-capable runtime (jlesage base) ----------
FROM jlesage/baseimage-gui:ubuntu-24.04-v4

ENV APP_NAME="Glacier LINE Backuper" \
    GLB_BIND="0.0.0.0:8080" \
    GLB_BACKUP_DIR="/backup" \
    GLB_INDEX_PATH="/config/index.db" \
    GLB_COLLECTOR_DIR="/config/collector" \
    GLB_WEB_DIR="/app/web" \
    TZ="Asia/Taipei"

# Install Chromium runtime shared libraries + CJK fonts + unzip (for CfT provisioning)
RUN add-pkg \
    ca-certificates \
    unzip \
    libnss3 \
    libatk1.0-0t64 \
    libatk-bridge2.0-0t64 \
    libcups2t64 \
    libdrm2 \
    libxkbcommon0 \
    libxcomposite1 \
    libxdamage1 \
    libxfixes3 \
    libxrandr2 \
    libgbm1 \
    libasound2t64 \
    libpango-1.0-0 \
    libcairo2 \
    fonts-noto-cjk \
    adb

WORKDIR /app
COPY --from=rust-builder /src/target/release/glb-server /usr/local/bin/glb-server
# Reads LINE on an Android device reached through adb (a phone, or Android in a container).
COPY --from=rust-builder /src/target/release/glb-line-reader /usr/local/bin/glb-line-reader
COPY --from=web-builder /src/web/dist /app/web
COPY apps/server/startapp.sh /startapp.sh
RUN chmod +x /startapp.sh /usr/local/bin/glb-server /usr/local/bin/glb-line-reader

VOLUME ["/config", "/backup"]

# 8080: Glacier Web UI & HTTP API
# 5800: jlesage noVNC (bind strictly to 127.0.0.1 in docker-compose.yml)
EXPOSE 8080 5800
