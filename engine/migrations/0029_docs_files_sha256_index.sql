-- 0029: index docs.files (sha256) for the archive cache sweep's per-blob
-- deletion guards (`pdf_blob_safe_to_delete`, `source_blob_safe_to_delete`)
-- and local-flag repair updates (`clear_pdf_local`, `clear_pdf_local_batch`).
--
-- `docs.files (text_sha256) WHERE text_sha256 IS NOT NULL` already exists as
-- `files_text_sha` (migration 0022); this adds the matching partial btree
-- index for PDF `sha256`.

CREATE INDEX IF NOT EXISTS files_sha256
  ON docs.files (sha256)
  WHERE sha256 IS NOT NULL;
