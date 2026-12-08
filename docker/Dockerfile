# syntax=docker/dockerfile:1
# Database Diff — 빌드 컨텍스트는 저장소 루트: docker build -f docker/Dockerfile .

# 0) Rust core → WASM (packages/core/wasm). 결과가 플랫폼과 무관해 빌드 머신 플랫폼에서 한 번만 빌드하고 amd64·arm64 이미지가 같이 쓴다
#    빌드 스크립트(scripts/build-wasm.mjs)를 돌릴 node 는 같은 빌드 머신 플랫폼의 node 이미지에서 가져온다
FROM --platform=$BUILDPLATFORM node:24-bookworm-slim AS node-host
FROM --platform=$BUILDPLATFORM rust:1.100.1-slim-bookworm AS wasm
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
WORKDIR /app
# 툴체인은 rust-toolchain.toml 을 따른다 (이미지와 같은 1.100.1 에 wasm32 대상을 더한다)
COPY rust-toolchain.toml ./
RUN rustup toolchain install --no-self-update
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY scripts/build-wasm.mjs scripts/
RUN node scripts/build-wasm.mjs

# 1) 웹 빌드: 개발 의존성까지 설치해 apps/web/dist 를 만든다
FROM node:24-bookworm-slim AS build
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

# 2) 실행 이미지: 서버·core 의 운영 의존성만 설치하고 빌드된 웹과 core WASM 만 복사한다
FROM node:24-bookworm-slim AS runtime
ENV NODE_ENV=production \
    HOST=0.0.0.0 \
    PORT=3000 \
    DATA_DIR=/data \
    WEB_DIST=/app/apps/web/dist
WORKDIR /app
COPY package.json package-lock.json tsconfig.base.json ./
COPY packages/core/package.json packages/core/
COPY apps/server/package.json apps/server/
COPY apps/web/package.json apps/web/
# ponytail: 서버는 tsx 로 TS 를 바로 실행한다(사전 컴파일 단계 없음). 시작 시간이 문제되면 tsc 빌드로 바꾼다
RUN npm ci --omit=dev -w @tdm/server -w @tdm/core && npm cache clean --force
COPY packages/core packages/core
COPY --from=wasm /app/packages/core/wasm packages/core/wasm
COPY apps/server apps/server
COPY --from=build /app/apps/web/dist apps/web/dist
RUN mkdir -p /data && chown node:node /data
USER node
WORKDIR /app/apps/server
VOLUME ["/data"]
EXPOSE 3000
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD node -e "fetch('http://127.0.0.1:'+(process.env.PORT||3000)+'/').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))"
CMD ["node", "--import", "tsx", "src/server.ts"]
