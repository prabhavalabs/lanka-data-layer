-- 0026: the weekly gazette, Acts of Parliament and Bills join the archive (13 §1.6).
--
-- 1. Three collections next to `lk-gazette-extraordinary`, harvested from the same
--    site (documents.gov.lk):
--      lk-gazette-weekly  one document per section of a weekly issue, `gzw-2026-11-27-s1`
--      lk-acts            `act-2026-28` (Act No. 28 of 2026)
--      lk-bills           `bill-2026-092` (Bill No. 092 of 2026)
--    `harvest` says how each is listed (`driver`), how its ids are built
--    (`idScheme`, `numberPad`) and the kind the listing fixes (`kind`).
-- 2. `docs.documents.kind` gains the kinds of the new collections: `act`, `bill`
--    and the sections of the weekly gazette. The harvester stores the kind
--    when it creates the row, so a title-only section is never indexed, not even
--    before `lanka docs excerpts` has run.
-- 3. The privacy constraint (`documents_private_kinds_title_only`) now lists every
--    title-only kind: the three of 0024 and the weekly sections that carry
--    private data (local government, advertising, trade marks and patents,
--    legal, lands, and any section the engine does not know). The list is the
--    same as `lanka_core::docs_search::TITLE_ONLY_KINDS` and
--    `registry/docs/kinds.yaml`.
--
-- Backward-safe: the CHECK constraints only gain values. An older engine never
-- writes them, and the extraordinary collection is untouched.

DO $$
DECLARE c text;
BEGIN
  FOR c IN
    SELECT con.conname
      FROM pg_constraint con
     WHERE con.conrelid = 'docs.documents'::regclass AND con.contype = 'c'
       AND (con.conname = 'documents_kind_check'
            OR con.conname = 'documents_private_kinds_title_only')
  LOOP
    EXECUTE format('ALTER TABLE docs.documents DROP CONSTRAINT %I', c);
  END LOOP;
END $$;

ALTER TABLE docs.documents ADD CONSTRAINT documents_kind_check
  CHECK (kind IN ('appointments', 'regulations', 'land_acquisition', 'land_title_settlement',
                  'elections', 'designation_lists', 'other',
                  'act', 'bill',
                  'weekly_general', 'weekly_provincial', 'weekly_local', 'weekly_advertising',
                  'weekly_trade_marks', 'weekly_legal', 'weekly_lands', 'weekly_other'));

ALTER TABLE docs.documents ADD CONSTRAINT documents_private_kinds_title_only CHECK (
  NOT body_searchable
  OR (kind IS NOT NULL AND kind NOT IN (
        'land_acquisition', 'land_title_settlement', 'designation_lists',
        'weekly_local', 'weekly_advertising', 'weekly_trade_marks', 'weekly_legal',
        'weekly_lands', 'weekly_other'))
);

INSERT INTO docs.collections (id, title, publisher, home_url, licence, licence_note, harvest) VALUES
(
  'lk-gazette-weekly',
  'Weekly Gazettes of Sri Lanka',
  'Department of Government Printing',
  'https://documents.gov.lk/web/gazettes',
  'public-domain-official-text',
  'Official texts of a legislative, administrative or legal nature are not protected by copyright (Intellectual Property Act No. 36 of 2003, s. 8). Most sections are found by title and date only, never by body text (13 §1.6).',
  jsonb_build_object(
    'driver', 'weekly',
    'pageUrl', 'https://documents.gov.lk/web/gazettes',
    'issuePageUrl', 'https://documents.gov.lk/web/Gazette',
    'apiEndpoint', 'http://gvp-api:4500/website-data/gazette/get-all-gazette-dates',
    'fileProxy', 'https://documents.gov.lk/api/content-file-proxy?file=',
    'docPrefix', 'gzw',
    'issueDelayMs', 1000
  )
),
(
  'lk-acts',
  'Acts of Parliament of Sri Lanka',
  'Department of Government Printing',
  'https://documents.gov.lk/web/acts',
  'public-domain-official-text',
  'Official texts of a legislative, administrative or legal nature are not protected by copyright (Intellectual Property Act No. 36 of 2003, s. 8).',
  jsonb_build_object(
    'pageUrl', 'https://documents.gov.lk/web/acts',
    'apiEndpoint', 'http://gvp-api:4500/website-data/act/get-all',
    'pageSize', 200,
    'fileProxy', 'https://documents.gov.lk/api/content-file-proxy?file=',
    'docPrefix', 'act',
    'idScheme', 'yearFirst',
    'numberPad', 2,
    'kind', 'act'
  )
),
(
  'lk-bills',
  'Bills of Parliament of Sri Lanka',
  'Department of Government Printing',
  'https://documents.gov.lk/web/bills',
  'public-domain-official-text',
  'Official texts of a legislative, administrative or legal nature are not protected by copyright (Intellectual Property Act No. 36 of 2003, s. 8).',
  jsonb_build_object(
    'pageUrl', 'https://documents.gov.lk/web/bills',
    'apiEndpoint', 'http://gvp-api:4500/website-data/bill/get-all',
    'pageSize', 200,
    'fileProxy', 'https://documents.gov.lk/api/content-file-proxy?file=',
    'docPrefix', 'bill',
    'idScheme', 'yearFirst',
    'numberPad', 3,
    'kind', 'bill'
  )
)
ON CONFLICT (id) DO NOTHING;
