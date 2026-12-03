-- 0020: the civic record, track C3 (13 §2.3): persons, offices, tenures.
--
-- Phase 1 holds presidents and prime ministers since 1978, with portraits.
-- `lanka civic seed` loads persons, offices and tenures from
-- `registry/civic/{persons,terms-seed}.yaml`, links the 2010+ tenures to the
-- gazettes that print them, derives `civic.eras` and sets
-- `civic.instruments.head_of_state_key`. `lanka civic portraits fetch` fills
-- `civic.person_media`. Public-office facts only: no date of birth, address,
-- family or religion. Parliaments and seats are a later migration.

CREATE TABLE civic.persons (
  person_key   text PRIMARY KEY,                  -- 'ranil-wickremesinghe'
  name         text NOT NULL,
  short_name   text NOT NULL,                     -- 'G. Rajapaksa': tells namesakes apart
  name_si      text,                              -- native-reviewed only, never machine-translated
  name_ta      text,
  aliases      text[] NOT NULL DEFAULT '{}',
  wikidata_qid text,
  recorded_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE civic.person_media (
  person_key  text NOT NULL REFERENCES civic.persons (person_key) ON DELETE CASCADE,
  role        text NOT NULL CHECK (role IN ('portrait')),
  sha256      text NOT NULL,                      -- the original, store raw/<sha>
  derivatives jsonb NOT NULL,                     -- {"96": "<sha>", "256": "<sha>"}: square WebP, store raw/<sha>
  width       int  NOT NULL,                      -- of the original
  height      int  NOT NULL,
  source_url  text NOT NULL,                      -- the Commons file page
  licence     text NOT NULL CHECK (licence ~ '^(PD|CC0|CC-BY-[0-9.]+|CC-BY-SA-[0-9.]+|GODL-India)$'),
  licence_url text NOT NULL,
  artist      text NOT NULL,
  credit      text,
  taken_on    date,
  crop        jsonb,                              -- [x, y, w, h] in pixels of the original
  verified_at timestamptz NOT NULL,               -- the licence was read from Commons on this date
  PRIMARY KEY (person_key, role)
);

CREATE TABLE civic.offices (
  office_key    text PRIMARY KEY,                 -- 'president', 'prime-minister'
  kind          text NOT NULL CHECK (kind IN ('head_of_state', 'head_of_government', 'speaker', 'cabinet_minister',
                  'non_cabinet_minister', 'state_minister', 'deputy_minister', 'ministry_secretary', 'mp',
                  'governor', 'chief_minister')),
  title         text NOT NULL,
  portfolio_key text,
  pcode         text,
  rank          int
);

CREATE TABLE civic.tenures (
  office_key       text NOT NULL REFERENCES civic.offices (office_key),
  person_key       text NOT NULL REFERENCES civic.persons (person_key),
  valid_from       date NOT NULL,
  valid_to         date,                          -- null = in office
  basis            text NOT NULL CHECK (basis IN ('elected', 'appointed', 'acting', 'elected_by_parliament', 'succession')),
  ended_by         text CHECK (ended_by IN ('term_end', 'resigned', 'removed', 'dissolved', 'died', 'replaced',
                     'restructured', 'annulled')),
  title_printed    text,
  ed_code          text,
  party            text,
  election         text,                          -- election that began the term ('pres-2019'), when there was one
  evidence_doc     text REFERENCES docs.documents (doc_id),
  evidence_page    int,
  evidence_quote   text,
  end_evidence_doc text REFERENCES docs.documents (doc_id),
  end_evidence_page int,
  end_evidence_quote text,
  see_also         text[] NOT NULL DEFAULT '{}',  -- gazettes that bear on the term without being its evidence
  evidence_url     text,                          -- non-gazette evidence (a judgment), only when no document exists
  contested        boolean NOT NULL DEFAULT false,
  note             text,
  source           text NOT NULL CHECK (source IN ('gazette', 'seed', 'registry')),
  status           text NOT NULL CHECK (status IN ('validated', 'needs_review', 'approved', 'rejected')),
  checks           jsonb NOT NULL DEFAULT '[]'::jsonb,   -- [{check, ok, detail}]
  recorded_at      timestamptz NOT NULL DEFAULT now(),
  superseded_at    timestamptz,
  PRIMARY KEY (office_key, person_key, valid_from),
  CHECK (valid_to IS NULL OR valid_to > valid_from)
);
CREATE INDEX tenures_person ON civic.tenures (person_key);
CREATE INDEX tenures_span ON civic.tenures (office_key, valid_from, valid_to);

-- derived, rebuilt by `lanka civic seed`: one row per maximal interval in
-- which the president, the prime minister and the structure in force are all
-- constant (parliament_no waits for the parliaments migration)
CREATE TABLE civic.eras (
  era_id         text PRIMARY KEY,                -- 'era-2022-07-22'
  valid_from     date NOT NULL,
  valid_to       date,
  president      text REFERENCES civic.persons (person_key),
  prime_minister text REFERENCES civic.persons (person_key),
  parliament_no  int,
  structure_doc  text REFERENCES docs.documents (doc_id),
  CHECK (valid_to IS NULL OR valid_to > valid_from)
);

-- the person behind an instrument's printed head of state (null when the name
-- is missing or matches nobody in persons.yaml)
ALTER TABLE civic.instruments ADD COLUMN head_of_state_key text REFERENCES civic.persons (person_key);

SELECT civic.apply_grants();
