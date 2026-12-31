# syntax=docker/dockerfile:1.7
# A runtime image of an earlier full build with a new binary in it: how
# scripts/ship.sh makes lanka, lanka-worker and lanka-tools on the server in
# seconds, with nothing compiled there. BASE is lanka-base:<name>, tagged by
# infra/deploy.sh from the images GitHub built (07-operations.md 9.5).
ARG BASE
FROM ${BASE}
ARG BIN
ARG GIT_REV
LABEL org.opencontainers.image.revision="${GIT_REV}"
COPY --chmod=0755 ${BIN} /usr/local/bin/${BIN}
ENV LANKA_GIT_REV=${GIT_REV}
