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
#   --target worker  slim Debian + git + gh: `lanka worker`, whose daily
#                    `maintenance` job (harvest, text, mirror, prune) runs
#                    `git` and `gh` against the GitHub archive (ADR 0028)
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

FROM ${RUST_IMAGE} AS build
# The production host is shared with other projects: cap the compile's
# parallelism so a deploy-time build cannot starve them (override with
# --build-arg CARGO_BUILD_JOBS=n; 0 would mean "all cores", so use a number).
ARG CARGO_BUILD_JOBS=3
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}
# openssl-sys (reqwest native-tls) links the system libssl3 at build time.
RUN apt-get update \
 && apt-get install -y --no-install-recommends pkg-config libssl-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
# Registry and target caches survive between builds; the binary is copied
# out of the cache mount so the final stage can see it.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release --locked -p lanka-cli \
 && install -D -m 0755 target/release/lanka /out/lanka

FROM ${WORKER_BASE_IMAGE} AS worker
ARG TARGETARCH
ARG GH_VERSION
ARG GH_SHA256_AMD64
ARG GH_SHA256_ARM64
ARG GIT_REV=unknown
# libssl3 backs the OpenSSL path for fetch.legacy_tls_hosts, as in the
# distroless image; ca-certificates for HTTPS; the archive clone and push use https only.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git libssl3 tzdata \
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
      org.opencontainers.image.description="Lanka Data Layer v2 engine: worker with git and gh for the documents archive" \
      org.opencontainers.image.source="https://github.com/prabhavalabs/lanka-data-layer" \
      org.opencontainers.image.revision="${GIT_REV}"
COPY --from=build /out/lanka /usr/local/bin/lanka
# The root filesystem is read-only at run time: git and gh keep their config
# and credentials under /tmp (a tmpfs); the token arrives as an environment variable.
ENV LANKA_GIT_REV=${GIT_REV} \
    LANKA_LOG_JSON=true \
    LANKA_STORE_DIR=/store \
    LANKA_REGISTRY_DIR=/app/registry \
    RUST_LOG=info,sqlx=warn \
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
