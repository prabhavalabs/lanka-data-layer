-- 0026: government linked to places (13 §2.5).
--
-- Three tables, all derived from the archived gazettes and rebuilt by
-- `lanka civic places extract | build | issuers`:
--
-- 1. `civic.place_office_rows`: the review ledger of the place-bound offices
--    the Presidential Secretariat gazettes (Provincial Governors, Article 154B
--    of the Constitution; Provincial Chief Secretaries, section 31 of the
--    Provincial Councils Act). One row per name and province as printed, with
--    the act, the effective date and the words it was read from. A notice
--    whose names and provinces do not pair is one row with no name, waiting
--    for a person. Public office holders only.
-- 2. `civic.place_tenures`: who held the office of a place and when, built
--    from the validated and approved rows. The archive starts in 2010 and a
--    few gazettes have no readable English text, so a term can have an unknown
--    start (`valid_from` NULL: a resignation with no appointment before it) or
--    an unknown end (`end_known` false: `valid_to` is then the day by which
--    the term had ended, because someone else left the office that day).
-- 3. `civic.gazette_issuers`: the body a gazette's title opens with
--    (`Ministry of Lands - ...`), its kind, and the ministry (portfolio family)
--    or institution (entity) it is, when the words match exactly. A separate
--    table and not columns of `docs.documents`, so the documents pipeline and
--    this derivation never write the same row.
--
-- p-codes are the join key to places: a province name is resolved to its
-- p-code once, when a row is read, and nothing joins on a name at read time.

CREATE TABLE civic.place_office_rows (
  doc_id            text NOT NULL REFERENCES docs.documents (doc_id),
  notice            int  NOT NULL,                  -- the notice inside the gazette, from 1
  seq               int  NOT NULL,                  -- the row inside the notice, from 1
  act               text NOT NULL CHECK (act IN ('appoint', 'resign', 'remove')),
  office_kind       text NOT NULL CHECK (office_kind IN ('governor', 'chief_secretary')),
  name_printed      text,                           -- null: the notice did not pair
  place_printed     text,                           -- 'North Western'
  pcode             text,                           -- 'LK6'; null when the place did not resolve
  effective_date    date NOT NULL,
  effective_printed boolean NOT NULL,               -- false: the gazette's own date was used
  page              int,
  quote             text,
  layout            text NOT NULL,                  -- sentence | rows | columns | unpaired
  person_key        text REFERENCES civic.persons (person_key),
  person_match      text CHECK (person_match IN ('exact', 'spelling')),
  checks            jsonb NOT NULL DEFAULT '[]'::jsonb,   -- [{check, ok, detail}]
  status            text NOT NULL CHECK (status IN ('validated', 'needs_review', 'approved', 'rejected')),
  parsed_at         timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (doc_id, notice, seq)
);
CREATE INDEX place_office_rows_place ON civic.place_office_rows (office_kind, pcode, effective_date);
CREATE INDEX place_office_rows_status ON civic.place_office_rows (status);

CREATE TABLE civic.place_tenures (
  office_kind        text NOT NULL CHECK (office_kind IN ('governor', 'chief_secretary')),
  pcode              text NOT NULL,                 -- the place the office is of
  seq                int  NOT NULL,                 -- order inside the office, oldest first, from 1
  name               text NOT NULL,                 -- as printed, honorifics dropped
  person_key         text REFERENCES civic.persons (person_key),  -- when the name is a person of the registry
  valid_from         date,                          -- null: the start is not in the archive
  valid_to           date,                          -- null: in office (as far as the gazettes say)
  end_known          boolean NOT NULL DEFAULT true, -- false: valid_to is the day by which the term had ended
  ended_by           text CHECK (ended_by IN ('resigned', 'removed', 'replaced', 'unknown')),
  evidence_doc       text REFERENCES docs.documents (doc_id),
  evidence_page      int,
  evidence_quote     text,
  end_evidence_doc   text REFERENCES docs.documents (doc_id),
  end_evidence_page  int,
  end_evidence_quote text,
  built_at           timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (office_kind, pcode, seq),
  CHECK (valid_from IS NOT NULL OR valid_to IS NOT NULL),
  CHECK (valid_from IS NULL OR valid_to IS NULL OR valid_to >= valid_from)
);
CREATE INDEX place_tenures_person ON civic.place_tenures (person_key) WHERE person_key IS NOT NULL;

CREATE TABLE civic.gazette_issuers (
  doc_id        text PRIMARY KEY REFERENCES docs.documents (doc_id) ON DELETE CASCADE,
  title_hash    text NOT NULL,                      -- md5 of the English title the row was derived from
  issuer        text,                               -- as printed: 'Ministry of Lands'; null: the title names no body
  issuer_key    text,                               -- spelling variants folded: 'ministry-of-lands'
  body_kind     text CHECK (body_kind IN ('ministry', 'department', 'presidential_secretariat', 'elections',
                  'provincial', 'district_secretariat', 'divisional_secretariat', 'local_authority', 'other')),
  portfolio_key text,                               -- the heading of the structure in force on the issue date
  family_key    text,                               -- the ministry over its renames (civic.portfolio_families)
  entity_key    text,                               -- the institution (civic.entities)
  derived_at    timestamptz NOT NULL DEFAULT now(),
  CHECK ((issuer IS NULL) = (issuer_key IS NULL) AND (issuer IS NULL) = (body_kind IS NULL))
);
CREATE INDEX gazette_issuers_key ON civic.gazette_issuers (issuer_key) WHERE issuer_key IS NOT NULL;
CREATE INDEX gazette_issuers_family ON civic.gazette_issuers (family_key) WHERE family_key IS NOT NULL;
CREATE INDEX gazette_issuers_entity ON civic.gazette_issuers (entity_key) WHERE entity_key IS NOT NULL;

SELECT civic.apply_grants();
