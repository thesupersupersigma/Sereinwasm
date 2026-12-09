# Sereinwasm: the web app (WASM) and the native bridge in one image. See docs/deploy.md.
#
#   docker build --build-arg SWASM_BUILD_SEED=$(openssl rand -hex 16) -t sereinwasm .
#
# The server CPU has no AVX: the bridge is built for baseline x86-64 (no target-cpu flags).

# ---- builder -------------------------------------------------------------------------------
FROM debian:bookworm-slim AS builder

# BoringSSL (wreq) needs cmake, clang/libclang, perl and Go; SQLite and the rest need a C compiler.
RUN apt-get update \
	&& apt-get install -y --no-install-recommends \
		ca-certificates curl build-essential cmake clang libclang-dev perl golang-go pkg-config git \
	&& rm -rf /var/lib/apt/lists/*

# Pinned tools: the Rust toolchain from rust-toolchain.toml, trunk, wasm-bindgen-cli at the
# version Cargo.lock needs, and binaryen's wasm-opt at the version Trunk.toml names.
ARG TRUNK_VERSION=0.22.2
ARG WASM_BINDGEN_VERSION=0.2.130
ARG BINARYEN_VERSION=version_131
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:/opt/binaryen/bin:$PATH
COPY rust-toolchain.toml /tmp/rust-toolchain.toml
RUN set -eux; \
	toolchain="$(sed -n 's/^channel = "\(.*\)"/\1/p' /tmp/rust-toolchain.toml)"; \
	curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain "$toolchain" \
		--target wasm32-unknown-unknown; \
	curl -sSfL "https://github.com/trunk-rs/trunk/releases/download/v${TRUNK_VERSION}/trunk-x86_64-unknown-linux-gnu.tar.gz" \
		| tar -xz -C /usr/local/cargo/bin trunk; \
	curl -sSfL "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${WASM_BINDGEN_VERSION}/wasm-bindgen-${WASM_BINDGEN_VERSION}-x86_64-unknown-linux-musl.tar.gz" \
		| tar -xz -C /tmp; \
	mv "/tmp/wasm-bindgen-${WASM_BINDGEN_VERSION}-x86_64-unknown-linux-musl/wasm-bindgen" /usr/local/cargo/bin/; \
	mkdir -p /opt/binaryen; \
	curl -sSfL "https://github.com/WebAssembly/binaryen/releases/download/${BINARYEN_VERSION}/binaryen-${BINARYEN_VERSION}-x86_64-linux.tar.gz" \
		| tar -xz -C /opt/binaryen --strip-components=1; \
	trunk --version; wasm-bindgen --version; wasm-opt --version

WORKDIR /src
COPY . .

# 1. The web app, release build. 2. Per-build names (Phase 6). 3. The bridge, release build.
ARG SWASM_BUILD_SEED=
RUN cd apps/web && trunk build --release
RUN SWASM_BUILD_SEED="$SWASM_BUILD_SEED" cargo run --release -p swasm-randomize -- apps/web/dist /tmp/build-map \
	&& rm -rf /tmp/build-map
RUN cargo build --release -p bridge \
	&& cp target/release/bridge /usr/local/bin/bridge

# ---- runtime -------------------------------------------------------------------------------
FROM debian:bookworm-slim

RUN apt-get update \
	&& apt-get install -y --no-install-recommends ca-certificates curl \
	&& rm -rf /var/lib/apt/lists/* \
	&& useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin swasm \
	&& mkdir -p /data && chown swasm:swasm /data

COPY --from=builder /usr/local/bin/bridge /usr/local/bin/bridge
COPY --from=builder /src/apps/web/dist /srv/swasm

ENV SWASM_DIST=/srv/swasm SWASM_DATA_DIR=/data SWASM_BIND=0.0.0.0:8080
USER swasm
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
	CMD curl -fsS http://127.0.0.1:8080/healthz || exit 1
ENTRYPOINT ["/usr/local/bin/bridge"]
