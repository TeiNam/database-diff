# syntax=docker/dockerfile:1
# Database Diff — 빌드 컨텍스트는 저장소 루트: docker build -f docker/Dockerfile .
# RUN 은 모두 빌드 머신 플랫폼($BUILDPLATFORM)에서 돈다. 서버는 대상 플랫폼으로 교차 컴파일하고, 웹·WASM 은 결과가 플랫폼과 무관해
# 한 번만 만든다. 실행 이미지 단계에는 RUN 이 없어 amd64·arm64 이미지를 QEMU 없이 만든다

# 0) Rust 툴체인과 작업 공간. 툴체인은 rust-toolchain.toml 을 따른다 (이미지와 같은 1.100.1 에 wasm32 대상을 더한다)
FROM --platform=$BUILDPLATFORM rust:1.100.1-slim-trixie AS toolchain
WORKDIR /app
COPY rust-toolchain.toml ./
RUN rustup toolchain install --no-self-update
COPY Cargo.toml Cargo.lock ./
COPY crates crates

# 1) Rust core → WASM (packages/core/wasm). amd64·arm64 이미지가 같이 쓴다
#    빌드 스크립트(scripts/build-wasm.mjs)를 돌릴 node 는 같은 빌드 머신 플랫폼의 node 이미지에서 가져온다
FROM --platform=$BUILDPLATFORM node:26-trixie-slim AS node-host
FROM toolchain AS wasm
ARG BUILDARCH
COPY --from=node-host /usr/local/bin/node /usr/local/bin/node
# wasm-bindgen CLI: crates/tdm-core-wasm/Cargo.toml 의 wasm-bindgen 판(0.2.130)과 같아야 한다 (바꿀 때 함께 바꾼다). 공식 릴리스 tar.gz 를 SHA256 으로 확인한다
ADD --checksum=sha256:9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f \
    https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.130/wasm-bindgen-0.2.130-x86_64-unknown-linux-musl.tar.gz /tmp/wasm-bindgen/amd64.tar.gz
ADD --checksum=sha256:99ffc93ce80081b91632e2b539b782821a8f3439ab0fddc645287462b2f55d3d \
    https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.130/wasm-bindgen-0.2.130-aarch64-unknown-linux-musl.tar.gz /tmp/wasm-bindgen/arm64.tar.gz
RUN tar -xzf "/tmp/wasm-bindgen/${BUILDARCH}.tar.gz" -C /tmp/wasm-bindgen \
    && install -m 0755 /tmp/wasm-bindgen/wasm-bindgen-*/wasm-bindgen /usr/local/bin/ \
    && rm -rf /tmp/wasm-bindgen
COPY scripts/build-wasm.mjs scripts/
RUN node scripts/build-wasm.mjs

# 2) 서버 실행 파일: 대상 플랫폼(TARGETARCH)으로 교차 컴파일한다. 번들 SQLite(C) 컴파일과 링크에 그 플랫폼의 gcc 를 쓴다
FROM toolchain AS server
ARG BUILDARCH
ARG TARGETARCH
RUN case "${TARGETARCH}" in \
      amd64) target=x86_64-unknown-linux-gnu gcc=gcc-x86-64-linux-gnu ;; \
      arm64) target=aarch64-unknown-linux-gnu gcc=gcc-aarch64-linux-gnu ;; \
      *) echo "지원하지 않는 대상 플랫폼입니다: ${TARGETARCH}" >&2; exit 1 ;; \
    esac \
    && if [ "${TARGETARCH}" != "${BUILDARCH}" ]; then \
         apt-get update \
         && apt-get install -y --no-install-recommends "${gcc}" "libc6-dev-${TARGETARCH}-cross" \
         && rm -rf /var/lib/apt/lists/*; \
       fi \
    && rustup target add "${target}" \
    && echo "${target}" > /rust-target
# 빌드 머신과 같은 플랫폼이면 이미지의 gcc 가 이 이름으로 있다
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
# 마이그레이션 SQL 은 include_str! 로 실행 파일에 들어간다 (crates/tdm-server/src/db/connection.rs)
COPY apps/server/src/db/migrations apps/server/src/db/migrations
RUN target="$(cat /rust-target)" \
    && cargo build --locked --release --target "${target}" -p tdm-server \
    && install -D -m 0755 "target/${target}/release/tdm-server" /out/tdm-server \
    && mkdir /out/data

# 3) 웹 빌드: 개발 의존성까지 설치해 apps/web/dist 를 만든다. 결과가 플랫폼과 무관해 빌드 머신 플랫폼에서 한 번만 빌드한다
FROM --platform=$BUILDPLATFORM node:26-trixie-slim AS web
WORKDIR /app
COPY package.json package-lock.json tsconfig.base.json ./
COPY packages/core/package.json packages/core/
COPY apps/server/package.json apps/server/
COPY apps/web/package.json apps/web/
RUN npm ci
COPY packages/core packages/core
COPY --from=wasm /app/packages/core/wasm packages/core/wasm
# vite.config.ts 가 로컬 버전 계산 스크립트를 불러온다 (CI 는 APP_VERSION 을 넘기므로 git 은 필요 없음)
COPY scripts scripts
COPY apps/web apps/web
# CI 가 넘기는 제품 버전 (화면 상단·푸터에 표시). 로컬 빌드는 package.json 버전 + -dev
ARG APP_VERSION=
RUN APP_VERSION="$APP_VERSION" npm run build -w @tdm/web

# 4) 실행 이미지: Rust 서버 실행 파일과 빌드된 웹만 담는다 (Node 없음). distroless cc 는 glibc·/tmp·시간대 자료만 있고 셸이 없다
FROM gcr.io/distroless/cc-debian13 AS runtime
ENV HOST=0.0.0.0 \
    PORT=3000 \
    DATA_DIR=/data \
    WEB_DIST=/app/apps/web/dist
COPY --from=server /out/tdm-server /usr/local/bin/tdm-server
COPY --from=web /app/apps/web/dist /app/apps/web/dist
# uid·gid 1000: Node 이미지의 node 사용자와 같아 그 이미지가 만든 tdm-data 볼륨에 그대로 쓴다 (정찰 H30)
COPY --from=server --chown=1000:1000 /out/data /data
USER 1000:1000
VOLUME ["/data"]
EXPOSE 3000
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["tdm-server", "healthcheck"]
CMD ["tdm-server", "serve"]
