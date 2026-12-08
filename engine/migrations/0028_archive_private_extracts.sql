-- 0028: private archive mirror columns on ops.extracts (batch 2, T5).
--
-- Non-rebuildable extracts (OCR, LLM, manual, approved or corrected) cannot be
-- recomputed from their raw artifacts, so they are mirrored to the `extracts`
-- release of the private archive repository (`LANKA_ARCHIVE_PRIVATE_REPO`).
-- Once verified against GitHub's own SHA-256 digest (`mirror_verified_at`),
-- the cache sweep may evict the local `Ns::Extract` blob and the read-through
-- downloads it back through the authenticated GitHub API, verified.
--
-- Additive and backward-safe: all columns are nullable; older engines ignore them.

ALTER TABLE ops.extracts
  ADD COLUMN mirror_repo        text,          -- e.g. 'lanka-data-layer/archive-private'
  ADD COLUMN mirror_tag         text,          -- release tag: 'extracts' (+ '-2' ...)
  ADD COLUMN mirror_asset       text,          -- '<sha12>-x<id>-<source>.parquet'
  ADD COLUMN mirror_asset_id    bigint,
  ADD COLUMN mirror_url         text,          -- the stable release-asset URL
  ADD COLUMN mirror_verified_at timestamptz;

ALTER TABLE ops.extracts ADD CONSTRAINT extracts_mirror_complete CHECK (
  mirror_verified_at IS NULL
  OR (mirror_repo IS NOT NULL AND mirror_tag IS NOT NULL AND mirror_asset IS NOT NULL
      AND mirror_url IS NOT NULL)
);

CREATE INDEX extracts_mirror_tag ON ops.extracts (mirror_tag) WHERE mirror_tag IS NOT NULL;
