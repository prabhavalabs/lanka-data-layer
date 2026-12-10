-- 0033: a second rights class for portraits, and one switch to withdraw it.
--
-- Until now every portrait came from Wikimedia Commons under a free licence
-- (`free_licence`). The official member photos the Parliament of Sri Lanka
-- publishes on parliament.lk carry no reuse licence: the site says
-- "Copyright © The Parliament of Sri Lanka. All Rights Reserved." They are
-- used by the project owner's decision and are recorded as exactly that:
-- `official_all_rights_reserved`, licence `All-rights-reserved`, no licence
-- URL, the publisher, a rights statement and the basis for using them. They
-- are never labelled public domain or CC.
--
-- `civic.media_switches` holds one row per rights class. A class with no row,
-- or `shown = false`, is not served: the API answers `portrait: null` and 404
-- for the image, and the web shows initials. Nothing is deleted, so turning
-- the switch back on restores the photos without a fetch. Free-licence
-- portraits are shown unless a row says otherwise; official ones are hidden
-- until `lanka civic portraits switch` (or `fetch`) writes the value of
-- `official_portraits` in registry/civic/portraits.yaml.

ALTER TABLE civic.person_media
  ADD COLUMN rights_class     text NOT NULL DEFAULT 'free_licence'
    CHECK (rights_class IN ('free_licence', 'official_all_rights_reserved')),
  ADD COLUMN publisher        text,  -- 'Parliament of Sri Lanka (parliament.lk)'; null = Wikimedia Commons
  ADD COLUMN original_url     text,  -- where the bytes were downloaded from
  ADD COLUMN rights_statement text,  -- '© Parliament of Sri Lanka, all rights reserved; no reuse licence stated'
  ADD COLUMN rights_basis     text;  -- why the project uses it anyway

ALTER TABLE civic.person_media ALTER COLUMN licence_url DROP NOT NULL;
ALTER TABLE civic.person_media DROP CONSTRAINT person_media_licence_check;
ALTER TABLE civic.person_media ADD CONSTRAINT person_media_rights_check CHECK (
  (rights_class = 'free_licence'
     AND licence ~ '^(PD|CC0|CC-BY-[0-9.]+|CC-BY-SA-[0-9.]+|GODL-India)$'
     AND licence_url IS NOT NULL)
  OR (rights_class = 'official_all_rights_reserved'
     AND licence = 'All-rights-reserved'
     AND licence_url IS NULL
     AND publisher IS NOT NULL
     AND btrim(coalesce(rights_statement, '')) <> ''
     AND btrim(coalesce(rights_basis, '')) <> ''));

CREATE TABLE civic.media_switches (
  rights_class text PRIMARY KEY
    CHECK (rights_class IN ('free_licence', 'official_all_rights_reserved')),
  shown        boolean NOT NULL,
  set_at       timestamptz NOT NULL DEFAULT now(),
  note         text
);

SELECT civic.apply_grants();
