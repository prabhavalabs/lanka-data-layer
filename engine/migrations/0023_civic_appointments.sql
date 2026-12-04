-- 0023: the civic record, track C3 phase 2 (13 §2.4): ministers.
--
-- `lanka civic appointments extract` reads the Presidential Secretariat's
-- appointment, resignation and removal gazettes into `civic.appointment_rows`
-- (one row per name and office as printed, with the match it found and the
-- words it was read from); `lanka civic appointments build` turns the rows into
-- `civic.tenures` for the minister offices and derives `civic.portfolio_families`.
-- The rows are the review ledger: nothing in them is guessed, and a row whose
-- name or office did not resolve says so and waits for a person.

CREATE TABLE civic.appointment_rows (
  doc_id          text NOT NULL REFERENCES docs.documents (doc_id),
  notice          int  NOT NULL,                  -- the notice inside the gazette, from 1
  seq             int  NOT NULL,                  -- the row inside the notice, from 1
  act             text NOT NULL CHECK (act IN ('appoint', 'resign', 'remove', 'change', 'charge', 'dissolve')),
  rank            text NOT NULL CHECK (rank IN ('cabinet_minister', 'non_cabinet_minister', 'state_minister', 'deputy_minister')),
  acting          boolean NOT NULL DEFAULT false,
  name_printed    text,                           -- null for "in the President's charge"
  title_printed   text NOT NULL,                  -- 'Minister of Finance'
  from_title      text,                           -- a change of portfolio: the office left
  effective_date  date NOT NULL,
  effective_printed boolean NOT NULL,             -- false: the gazette's own date was used
  page            int,
  quote           text,
  layout          text NOT NULL,                  -- rows | columns | lines | change | charge | sentence
  person_key      text REFERENCES civic.persons (person_key),
  person_match    text CHECK (person_match IN ('exact', 'spelling', 'president')),  -- null: not resolved
  person_candidates text[] NOT NULL DEFAULT '{}', -- keys a name could be, when it is ambiguous
  office_key      text,                           -- 'minister:<portfolio_key>', 'state-minister:<slug>', ...
  portfolio_key   text,                           -- the heading it matched (cabinet ministers)
  office_match    text CHECK (office_match IN ('exact', 'alias', 'fuzzy', 'next_structure', 'other')),
  structure_doc   text,                           -- the structure the title was matched against
  checks          jsonb NOT NULL DEFAULT '[]'::jsonb,   -- [{check, ok, detail}]
  status          text NOT NULL CHECK (status IN ('validated', 'needs_review', 'approved', 'rejected')),
  parsed_at       timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (doc_id, notice, seq)
);
CREATE INDEX appointment_rows_person ON civic.appointment_rows (person_key) WHERE person_key IS NOT NULL;
CREATE INDEX appointment_rows_office ON civic.appointment_rows (office_key, effective_date);
CREATE INDEX appointment_rows_status ON civic.appointment_rows (status);

-- ministries that are one over time (renamed, never merged or split): the
-- members are the portfolio keys of the structures, `family_key` is the key
-- of the earliest member. Derived by `lanka civic appointments build` from the
-- kept pairs of `civic.diff` between consecutive structures.
CREATE TABLE civic.portfolio_families (
  portfolio_key text PRIMARY KEY,
  family_key    text NOT NULL,
  label         text NOT NULL,                    -- the latest printed title, without 'Minister of'
  first_seen    date NOT NULL,
  last_seen     date
);
CREATE INDEX portfolio_families_family ON civic.portfolio_families (family_key);

SELECT civic.apply_grants();
