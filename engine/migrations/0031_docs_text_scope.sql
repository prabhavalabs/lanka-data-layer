-- 0031: the gazette text of title-only kinds goes to the private archive
-- (PDPA interim safeguard).
--
-- A month may now have two text tarballs: the public one in the gazette
-- archive (`archive-gazettes`, release `text-YYYY-MM`) and a private one in
-- `archive-private` (same release and asset names). The public tarball holds
-- only the text of kinds that are searchable by body text; the text of the
-- title-only kinds (lanka_core::docs_search::TITLE_ONLY_KINDS, and every
-- gazette whose kind is still NULL) is only ever in the private one.
--
-- `docs.text_archives` gets a scope and the key (month, scope); each file
-- records the scope of the tarball that holds its text. Existing rows are the
-- public tarballs they always were. Additive: an older engine still reads the
-- public rows.

ALTER TABLE docs.files DROP CONSTRAINT IF EXISTS files_text_mirror_month_fkey;

ALTER TABLE docs.text_archives
  ADD COLUMN scope text NOT NULL DEFAULT 'public' CHECK (scope IN ('public', 'private'));
ALTER TABLE docs.text_archives DROP CONSTRAINT text_archives_pkey;
ALTER TABLE docs.text_archives ADD PRIMARY KEY (month, scope);
COMMENT ON COLUMN docs.text_archives.scope IS
  'public: the tarball of archive-gazettes (no title-only text); private: the tarball of archive-private (title-only text only).';

ALTER TABLE docs.files ADD COLUMN text_mirror_scope text
  CHECK (text_mirror_scope IN ('public', 'private'));
UPDATE docs.files SET text_mirror_scope = 'public' WHERE text_mirror_month IS NOT NULL;
ALTER TABLE docs.files ADD CONSTRAINT files_text_mirror_archive
  FOREIGN KEY (text_mirror_month, text_mirror_scope)
  REFERENCES docs.text_archives (month, scope);

ALTER TABLE docs.files DROP CONSTRAINT files_text_mirror_complete;
ALTER TABLE docs.files ADD CONSTRAINT files_text_mirror_complete CHECK (
  text_mirror_verified_at IS NULL
  OR (text_mirror_month IS NOT NULL AND text_mirror_sha256 IS NOT NULL
      AND text_mirror_scope IS NOT NULL)
);
CREATE INDEX files_text_mirror_scope ON docs.files (text_mirror_scope)
  WHERE text_mirror_scope IS NOT NULL;

-- The scope a file's text must be archived in, by its gazette's kind. The list
-- is TITLE_ONLY_KINDS (lanka-core docs_search.rs), the same as the check
-- constraint documents_private_kinds_title_only; a test keeps them equal. A
-- NULL kind (not yet classified) is title-only. Used by the cache sweep's
-- guards and by infra/v2/verify-archive.sh.
CREATE FUNCTION docs.required_text_scope(kind text) RETURNS text
  LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT CASE WHEN kind IS NULL OR kind IN (
      'land_acquisition', 'land_title_settlement', 'designation_lists',
      'weekly_local', 'weekly_advertising', 'weekly_trade_marks',
      'weekly_legal', 'weekly_lands', 'weekly_other')
    THEN 'private' ELSE 'public' END
$$;

SELECT docs.apply_grants();
