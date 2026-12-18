# syntax=docker/dockerfile:1.7
#
# The `lanka` image: one static-ish binary for `lanka serve`, `lanka worker`
# and `lanka db migrate` (07 §1). Build context is engine/:
#
#   docker build -f infra/v2/Dockerfile -t lanka:dev --build-arg GIT_REV=$(git rev-parse --short HEAD) engine
#
# Two runtime targets share one `build` stage and one binary:
#
#   --target serve   (the default, last stage) distroless cc: `lanka serve`,
#                    `lanka db migrate`
#   --target worker  slim Debian + git + gh + PostgreSQL 18 client +
#                    tippecanoe: `lanka worker`, whose daily `maintenance`
#                    job (harvest, text, mirror, prune, state snapshot) runs
#                    `git`, `gh` and `pg_dump` against the GitHub archive
#                    (ADR 0028), and whose `tiles` job (`lanka tiles build`)
#                    runs tippecanoe
#
#   docker build -f infra/v2/Dockerfile --target worker -t lanka-worker:dev engine
#
# Serve runtime: distroless cc (glibc, libssl3, CA certificates, tzdata; no shell,
# no package manager), uid 10001. TLS is rustls, except for the hosts the
# country profile lists under fetch.legacy_tls_hosts (servers offering only
# TLS 1.2 CBC suites): those use OpenSSL, linked dynamically against the
# libssl3 the distroless cc image already ships. Nothing is added to it.

ARG RUST_IMAGE=rust:1.94-slim-trixie
ARG RUNTIME_IMAGE=gcr.io/distroless/cc-debian13:nonroot
ARG WORKER_BASE_IMAGE=debian:trixie-slim
# GitHub CLI: an exact release, verified against hashes pinned here (not
# fetched from the same place as the archive). Bump both together:
#   curl -fsSL https://github.com/cli/cli/releases/download/v$V/gh_${V}_checksums.txt
ARG GH_VERSION=2.103.3
ARG GH_SHA256_AMD64=4c806978ffce1cec70853302a56d70ac6da4f19bae7adca4e1a8ab00633dd91d
ARG GH_SHA256_ARM64=ee32df2323c8847f5fac6cb6b4b69ca75828e9329a8f22f677021f7b3306ce63
# PostgreSQL client for the worker's database state snapshot (`pg_dump` and
# `pg_restore` of the server's major version, 18) from the PostgreSQL apt
# repository (PGDG). Its signing key (fingerprint
# B97B0AFCAA1A47F044F244A07FCC7D46ACCC4CF8) is pinned by hash here:
#   curl -fsSL https://www.postgresql.org/media/keys/ACCC4CF8.asc | sha256sum
ARG PG_CLIENT_MAJOR=18
ARG PGDG_KEY_SHA256=0144068502a1eddd2a0280ede10ef607d1ec592ce819940991203941564e8e76
# tippecanoe for the worker's tile builds, compiled from the felt/tippecanoe
# release tarball, verified against the hash pinned here. It must be the
# version the tiles were built with so far (`tippecanoe --version` on the Mac,
# Homebrew): the version is part of every tileset's input hash, so another one
# would rebuild every tileset on the first run. Debian trixie ships 2.53.0.
#   curl -fsSL https://github.com/felt/tippecanoe/archive/refs/tags/$V.tar.gz | sha256sum
ARG TIPPECANOE_VERSION=2.79.0
ARG TIPPECANOE_SHA256=b0fd9df49b6efc988288ea48774822c6de19eb48428017f27ee0b3b01d44f05d

# ── dependency caching (cargo-chef) ──────────────────────────────────────────
# CI builds these images on GitHub-hosted runners and caches them with the
# buildx `type=gha` exporter, which exports image LAYERS only, never
# `RUN --mount=type=cache` contents. So the dependency compile is made a
# layer of its own: `cargo chef prepare` reduces the workspace to a recipe
# (manifests + lockfile), `cargo chef cook` compiles every dependency from
# that recipe alone, and the layer is reused for as long as the recipe is
# unchanged (i.e. until Cargo.lock or a manifest changes). Only the
# workspace crates are compiled on a normal run.
FROM ${RUST_IMAGE} AS chef
ARG CARGO_CHEF_VERSION=0.1.77
# The cache mount ids are lanka's own so that `docker builder prune` can be
# limited to them (infra/deploy.sh, 07-operations.md section 9.10).
RUN --mount=type=cache,id=lanka-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=lanka-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    cargo install cargo-chef --locked --version "${CARGO_CHEF_VERSION}"
WORKDIR /src

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
# Builds run on CI runners (4 vCPU) and, as an emergency, on the production
# host, which is shared with other projects: cap the compile's parallelism
# (override with --build-arg CARGO_BUILD_JOBS=n; 0 would mean "all cores").
ARG CARGO_BUILD_JOBS=3
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}
# openssl-sys (reqwest native-tls) links the system libssl3 at build time;
# tikv-jemalloc-sys (the Linux allocator, lanka-cli) builds jemalloc with make.
RUN apt-get update \
 && apt-get install -y --no-install-recommends pkg-config libssl-dev make \
 && rm -rf /var/lib/apt/lists/*
COPY --from=planner /src/recipe.json recipe.json
RUN --mount=type=cache,id=lanka-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=lanka-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    cargo chef cook --release --locked -p lanka-cli --recipe-path recipe.json
COPY . .
# touch: the real sources must be newer than the dummy ones the cook step
# compiled, or cargo would reuse the stub build of a workspace crate.
RUN --mount=type=cache,id=lanka-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=lanka-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    find . -path ./target -prune -o -type f \( -name '*.rs' -o -name Cargo.toml \) -exec touch {} + \
 && cargo build --release --locked -p lanka-cli \
 && install -D -m 0755 target/release/lanka /out/lanka

# ── tippecanoe (worker only) ─────────────────────────────────────────────────
# Its own stage, so the C++ compile is a cached layer that changes only with
# the version. Only the `tippecanoe` binary is built and kept.
FROM ${WORKER_BASE_IMAGE} AS tippecanoe
ARG TIPPECANOE_VERSION
ARG TIPPECANOE_SHA256
ARG TIPPECANOE_BUILD_JOBS=3
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl g++ make libsqlite3-dev zlib1g-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
RUN curl -fsSL -o tippecanoe.tgz "https://github.com/felt/tippecanoe/archive/refs/tags/${TIPPECANOE_VERSION}.tar.gz" \
 && echo "${TIPPECANOE_SHA256}  tippecanoe.tgz" | sha256sum -c - \
 && tar -xzf tippecanoe.tgz --strip-components=1 \
 && make -j"${TIPPECANOE_BUILD_JOBS}" tippecanoe \
 && install -D -m 0755 tippecanoe /out/tippecanoe \
 && /out/tippecanoe --version 2>&1 | grep -qx "tippecanoe v${TIPPECANOE_VERSION}"

FROM ${WORKER_BASE_IMAGE} AS worker
ARG TARGETARCH
ARG GH_VERSION
ARG GH_SHA256_AMD64
ARG GH_SHA256_ARM64
ARG PG_CLIENT_MAJOR
ARG PGDG_KEY_SHA256
ARG TIPPECANOE_VERSION
ARG GIT_REV=unknown
# libssl3 backs the OpenSSL path for fetch.legacy_tls_hosts, as in the
# distroless image; ca-certificates for HTTPS; the archive clone and push use https only.
# postgresql-client-18 (PGDG) gives pg_dump/pg_restore for the state snapshot;
# the build fails unless `pg_dump --version` is that major version.
# libsqlite3-0 and zlib1g are tippecanoe's run-time libraries.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git libssl3 tzdata libsqlite3-0 zlib1g \
 && install -d -m 0755 /usr/share/postgresql-common/pgdg \
 && curl -fsSL -o /usr/share/postgresql-common/pgdg/apt.postgresql.org.asc https://www.postgresql.org/media/keys/ACCC4CF8.asc \
 && echo "${PGDG_KEY_SHA256}  /usr/share/postgresql-common/pgdg/apt.postgresql.org.asc" | sha256sum -c - \
 && . /etc/os-release \
 && echo "deb [signed-by=/usr/share/postgresql-common/pgdg/apt.postgresql.org.asc] https://apt.postgresql.org/pub/repos/apt ${VERSION_CODENAME}-pgdg main" \
      > /etc/apt/sources.list.d/pgdg.list \
 && apt-get update \
 && apt-get install -y --no-install-recommends postgresql-client-${PG_CLIENT_MAJOR} \
 && pg_dump --version | grep " ${PG_CLIENT_MAJOR}\." \
 && pg_restore --version | grep " ${PG_CLIENT_MAJOR}\." \
 && case "${TARGETARCH:-amd64}" in \
      amd64) GH_SHA256=${GH_SHA256_AMD64} ;; \
      arm64) GH_SHA256=${GH_SHA256_ARM64} ;; \
      *) echo "unsupported arch ${TARGETARCH}" >&2; exit 1 ;; \
    esac \
 && curl -fsSL -o /tmp/gh.tgz "https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_${TARGETARCH:-amd64}.tar.gz" \
 && echo "${GH_SHA256}  /tmp/gh.tgz" | sha256sum -c - \
 && tar -xzf /tmp/gh.tgz -C /tmp \
 && install -m 0755 /tmp/gh_${GH_VERSION}_linux_${TARGETARCH:-amd64}/bin/gh /usr/local/bin/gh \
 && rm -rf /tmp/gh* /var/lib/apt/lists/* \
 && apt-get purge -y --auto-remove curl \
 && useradd --uid 10001 --user-group --no-create-home --home-dir /tmp/home --shell /usr/sbin/nologin lanka
LABEL org.opencontainers.image.title="lanka-worker" \
      org.opencontainers.image.description="Lanka Data Layer v2 engine: worker with git, gh and the PostgreSQL client for the documents archive, and tippecanoe for tile builds" \
      org.opencontainers.image.source="https://github.com/prabhavalabs/lanka-data-layer" \
      org.opencontainers.image.revision="${GIT_REV}"
COPY --from=tippecanoe /out/tippecanoe /usr/local/bin/tippecanoe
# The build fails unless the copied binary runs (its libraries are here) and
# is the pinned version.
RUN tippecanoe --version 2>&1 | grep -x "tippecanoe v${TIPPECANOE_VERSION}"
COPY --from=build /out/lanka /usr/local/bin/lanka
# The root filesystem is read-only at run time: git and gh keep their config
# and credentials under /tmp (a tmpfs); the token arrives as an environment variable.
# _RJEM_MALLOC_CONF: jemalloc (the allocator of `lanka` on Linux) gives pages
# freed by a finished job back to the system within about a second, from its
# background threads, instead of keeping them for the next job.
ENV LANKA_GIT_REV=${GIT_REV} \
    LANKA_LOG_JSON=true \
    LANKA_STORE_DIR=/store \
    LANKA_REGISTRY_DIR=/app/registry \
    RUST_LOG=info,sqlx=warn \
    _RJEM_MALLOC_CONF=background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0 \
    HOME=/tmp/home \
    GH_CONFIG_DIR=/tmp/home/gh \
    GH_NO_UPDATE_NOTIFIER=1 \
    GH_PROMPT_DISABLED=1 \
    GIT_TERMINAL_PROMPT=0
USER 10001:10001
WORKDIR /app
ENTRYPOINT ["/usr/local/bin/lanka"]
CMD ["--help"]

FROM ${RUNTIME_IMAGE} AS serve
ARG GIT_REV=unknown
LABEL org.opencontainers.image.title="lanka" \
      org.opencontainers.image.description="Lanka Data Layer v2 engine: serve, worker, migrate" \
      org.opencontainers.image.source="https://github.com/prabhavalabs/lanka-data-layer" \
      org.opencontainers.image.revision="${GIT_REV}"
COPY --from=build /out/lanka /usr/local/bin/lanka
ENV LANKA_GIT_REV=${GIT_REV} \
    LANKA_LOG_JSON=true \
    LANKA_STORE_DIR=/store \
    LANKA_REGISTRY_DIR=/app/registry \
    RUST_LOG=info,sqlx=warn
USER 10001:10001
WORKDIR /app
ENTRYPOINT ["/usr/local/bin/lanka"]
CMD ["--help"]
