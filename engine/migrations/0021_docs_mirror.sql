-- 0021: GitHub is the only home of the public gazette PDFs (13 §1.4, ADR 0028).
--
-- Every archived PDF is one asset of a GitHub release. These columns record
-- where, and whether it was verified: `mirror_verified_at` is set only after
-- the asset's `digest` (computed by GitHub) and size matched our own SHA-256
-- and byte count (`mirror_sha256` is the hash that was matched, so a file
-- whose upstream bytes changed afterwards is no longer "verified").
-- `local` says whether the blob is still in our store; `lanka docs prune-local`
-- clears it after deleting a verified blob, read-through sets it again.
ALTER TABLE docs.files
  ADD COLUMN mirror_repo        text,          -- 'lanka-data-layer/archive-gazettes'
  ADD COLUMN mirror_tag         text,          -- release tag, 'gazettes-2022-03-en'
  ADD COLUMN mirror_asset       text,          -- asset name, '<doc_id>_<lang>.pdf'
  ADD COLUMN mirror_asset_id    bigint,        -- GitHub's asset id
  ADD COLUMN mirror_url         text,          -- the stable https://github.com/<repo>/releases/download/<tag>/<asset>
  ADD COLUMN mirror_sha256      text,          -- the sha256 GitHub's digest matched
  ADD COLUMN mirror_verified_at timestamptz,
  ADD COLUMN local              boolean NOT NULL DEFAULT true;

ALTER TABLE docs.files ADD CONSTRAINT files_mirror_complete CHECK (
  mirror_verified_at IS NULL
  OR (mirror_repo IS NOT NULL AND mirror_tag IS NOT NULL AND mirror_asset IS NOT NULL
      AND mirror_url IS NOT NULL AND mirror_sha256 IS NOT NULL)
);

-- files still to be mirrored (the work queue of `lanka docs mirror`)
CREATE INDEX files_mirror_todo ON docs.files (doc_id)
  WHERE status = 'ok' AND mirror_verified_at IS NULL;
-- chunking: how many assets a release already holds
CREATE INDEX files_mirror_tag ON docs.files (mirror_tag) WHERE mirror_tag IS NOT NULL;

SELECT docs.apply_grants();
