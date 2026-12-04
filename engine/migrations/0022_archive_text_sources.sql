-- 0022: GitHub as storage for two more kinds of blob (ADR 0029, 13 §1.4).
--
-- Same pattern as the gazette PDFs of 0021: a blob is content-addressed by
-- SHA-256, uploaded once to a public repository of the GitHub organisation,
-- verified through the asset's own `digest`, and its stable URL recorded
-- here. A local copy may be deleted (`local = false`) only once verified.
--
-- 1. Extracted gazette text (`docs.files.text_sha256`, Ns::Text). A month's
--    text is one tarball `text-YYYY-MM.tar.gz` of the release `text-YYYY-MM`
--    of the gazette archive. `docs.text_archives` records that tarball (its
--    own sha256 and size, matched against GitHub's digest) and the manifest
--    asset that lists every member with its text sha256; each file records
--    which month's tarball holds its text.
-- 2. Source artifacts of the other datasets (`ops.artifacts`, Ns::Raw): one
--    release per source in `archive-sources`, only for licences that allow
--    redistribution.
-- 3. Extracts (`ops.extracts`, Ns::Extract) are derived: no GitHub copy. They
--    may be pruned only after a rebuild from their artifacts reproduced the
--    exact sha256 (`rebuild_verified_at`).

CREATE TABLE docs.text_archives (
  month           text PRIMARY KEY CHECK (month ~ '^[0-9]{4}-[0-9]{2}$'),
  repo            text NOT NULL,            -- 'lanka-data-layer/archive-gazettes'
  tag             text NOT NULL,            -- 'text-2026-11'
  asset           text NOT NULL,            -- 'text-2026-11.tar.gz'
  asset_id        bigint,
  url             text NOT NULL,            -- the stable release-asset URL
  sha256          text NOT NULL,            -- the sha256 GitHub's digest matched
  bytes           bigint NOT NULL,
  files           integer NOT NULL,         -- members of the tarball
  manifest_asset  text NOT NULL,            -- 'manifest-2026-11.jsonl'
  manifest_sha256 text NOT NULL,
  manifest_bytes  bigint NOT NULL,
  verified_at     timestamptz NOT NULL
);
COMMENT ON TABLE docs.text_archives IS
  'One verified text tarball per month on GitHub (ADR 0029): the read-through downloads it, checks sha256 and bytes, extracts a member and checks the member''s text sha256.';

ALTER TABLE docs.files
  ADD COLUMN text_mirror_month       text REFERENCES docs.text_archives (month),
  ADD COLUMN text_mirror_sha256      text,          -- the text_sha256 that is a member of the verified tarball
  ADD COLUMN text_mirror_verified_at timestamptz,
  ADD COLUMN text_local              boolean NOT NULL DEFAULT true;

ALTER TABLE docs.files ADD CONSTRAINT files_text_mirror_complete CHECK (
  text_mirror_verified_at IS NULL
  OR (text_mirror_month IS NOT NULL AND text_mirror_sha256 IS NOT NULL)
);
CREATE INDEX files_text_sha ON docs.files (text_sha256) WHERE text_sha256 IS NOT NULL;

ALTER TABLE ops.artifacts
  ADD COLUMN mirror_repo        text,          -- 'lanka-data-layer/archive-sources'
  ADD COLUMN mirror_tag         text,          -- release tag: the source id (+ '-2' …)
  ADD COLUMN mirror_asset       text,          -- '<sha12>-<name>.<ext>'
  ADD COLUMN mirror_asset_id    bigint,
  ADD COLUMN mirror_url         text,          -- the stable release-asset URL
  ADD COLUMN mirror_sha256      text,          -- the sha256 GitHub's digest matched
  ADD COLUMN mirror_verified_at timestamptz,
  ADD COLUMN local              boolean NOT NULL DEFAULT true;

ALTER TABLE ops.artifacts ADD CONSTRAINT artifacts_mirror_complete CHECK (
  mirror_verified_at IS NULL
  OR (mirror_repo IS NOT NULL AND mirror_tag IS NOT NULL AND mirror_asset IS NOT NULL
      AND mirror_url IS NOT NULL AND mirror_sha256 IS NOT NULL)
);
CREATE INDEX artifacts_mirror_tag ON ops.artifacts (mirror_tag) WHERE mirror_tag IS NOT NULL;

ALTER TABLE ops.extracts
  ADD COLUMN rebuild_verified_at timestamptz,   -- a rebuild from the artifacts gave exactly this sha256
  ADD COLUMN rebuild_extractor_ver text,        -- … with this extractor version
  ADD COLUMN local boolean NOT NULL DEFAULT true;

SELECT docs.apply_grants();
