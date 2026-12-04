-- 0024: gazette search and alerts (13 §1.5).
--
-- 1. `docs.documents.kind` and `body_searchable`: a category per gazette,
--    derived from the title by the reviewed rules of `registry/docs/kinds.yaml`
--    (`lanka docs excerpts`). The categories that carry private personal data
--    (land acquisition, land title settlement, designation lists) are never
--    searchable by body text: `body_searchable` is false for them, and the
--    check constraint makes it impossible to set it to true. A document that is
--    not classified yet is title-only (default false), so a gap is closed on
--    the safe side.
-- 2. `docs.files.search_excerpt`: about the first 1,500 cleaned characters of
--    a file's text, kept in the database so a search snippet never needs the
--    text blob (the text is moving to GitHub, ADR 0029). NULL for the private
--    categories. `excerpt_sha256` is the text_sha256 the excerpt was computed
--    from (also set when the excerpt is NULL on purpose), which makes the
--    backfill idempotent and lets it notice re-extracted text.
-- 3. `places` / `place_codes`: the administrative units a gazette's title names
--    (district, divisional secretariat, province; names only, never people),
--    derived by `lanka docs excerpts`; `place_codes` holds their p-codes and
--    those of every ancestor, so a search for a district finds the notices of
--    its divisions. NULL = not derived yet, '{}' = the title names no place.
-- 4. Indexes: a title tsvector per language (generated, GIN), the excerpt
--    tsvector (generated, GIN) and a trigram index on the gazette number.

ALTER TABLE docs.documents
  ADD COLUMN kind            text
    CHECK (kind IN ('appointments', 'regulations', 'land_acquisition', 'land_title_settlement',
                    'elections', 'designation_lists', 'other')),
  ADD COLUMN body_searchable boolean NOT NULL DEFAULT false,
  ADD COLUMN places          jsonb,
  ADD COLUMN place_codes     text[],
  ADD COLUMN title_tsv_en    tsvector GENERATED ALWAYS AS (to_tsvector('simple', coalesce(title ->> 'en', ''))) STORED,
  ADD COLUMN title_tsv_si    tsvector GENERATED ALWAYS AS (to_tsvector('simple', coalesce(title ->> 'si', ''))) STORED,
  ADD COLUMN title_tsv_ta    tsvector GENERATED ALWAYS AS (to_tsvector('simple', coalesce(title ->> 'ta', ''))) STORED;

ALTER TABLE docs.documents ADD CONSTRAINT documents_private_kinds_title_only CHECK (
  NOT body_searchable
  OR (kind IS NOT NULL AND kind NOT IN ('land_acquisition', 'land_title_settlement', 'designation_lists'))
);
COMMENT ON COLUMN docs.documents.body_searchable IS
  'false = title, number, date and place only (13 §1.5): the private-data categories and anything not classified yet.';

ALTER TABLE docs.files
  ADD COLUMN search_excerpt text,
  ADD COLUMN excerpt_sha256 text,
  ADD COLUMN excerpt_tsv    tsvector GENERATED ALWAYS AS (to_tsvector('simple', coalesce(search_excerpt, ''))) STORED;

CREATE INDEX documents_title_tsv_en ON docs.documents USING gin (title_tsv_en);
CREATE INDEX documents_title_tsv_si ON docs.documents USING gin (title_tsv_si);
CREATE INDEX documents_title_tsv_ta ON docs.documents USING gin (title_tsv_ta);
CREATE INDEX documents_kind_issued ON docs.documents (kind, issued_on DESC);
CREATE INDEX documents_number ON docs.documents (number text_pattern_ops, sub_number);
CREATE INDEX files_excerpt_tsv ON docs.files USING gin (excerpt_tsv) WHERE search_excerpt IS NOT NULL;
-- files whose excerpt is still to be computed (the work queue of `lanka docs excerpts`)
CREATE INDEX files_excerpt_todo ON docs.files (doc_id)
  WHERE text_sha256 IS NOT NULL AND excerpt_sha256 IS DISTINCT FROM text_sha256;
CREATE INDEX documents_kind_todo ON docs.documents (doc_id) WHERE kind IS NULL OR place_codes IS NULL;
CREATE INDEX documents_place_codes ON docs.documents USING gin (place_codes);

DO $$
DECLARE
  ext_schema text;
BEGIN
  SELECT n.nspname INTO ext_schema
    FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace
   WHERE e.extname = 'pg_trgm';
  IF ext_schema IS NOT NULL THEN
    EXECUTE format(
      'CREATE INDEX documents_number_trgm ON docs.documents USING gin (number %I.gin_trgm_ops)',
      ext_schema);
  END IF;
END $$;

SELECT docs.apply_grants();
