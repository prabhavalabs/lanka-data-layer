-- 0025: a PDF too large for the document sandbox is not a corrupt PDF.
--
-- The sandbox holds a whole document in memory (engine, daemon and the tool's
-- working copy), so it refuses input over `LANKA_EXTRACTD_MAX_INPUT_MB` (200).
-- Until now that refusal was filed as `status = 'corrupt'`, which is wrong
-- (the file is intact and archived) and permanent (retrying cannot help).
--
-- A new `text_status = 'too_large'` says "archived, text not read". `status`
-- stays `ok`, so the file is mirrored and served like any other, and it is no
-- longer counted as a failure by the status page or the harvest report.
-- `lanka docs harvest <collection> --mode text --retry-too-large` reads these
-- again once the sandbox limit is raised.
--
-- Backward-safe: the CHECK only gains a value. An older engine never writes
-- it, and the search API maps every text status but text/ocr to 'none'.

DO $$
DECLARE c text;
BEGIN
  FOR c IN
    SELECT con.conname
      FROM pg_constraint con
     WHERE con.conrelid = 'docs.files'::regclass AND con.contype = 'c'
       AND pg_get_constraintdef(con.oid) LIKE '%text_status%'
  LOOP
    EXECUTE format('ALTER TABLE docs.files DROP CONSTRAINT %I', c);
  END LOOP;
END $$;

ALTER TABLE docs.files ADD CONSTRAINT files_text_status_check
  CHECK (text_status IN ('none', 'text', 'ocr', 'empty', 'too_large'));

-- Repair the rows the old rule mis-filed: archived (they have a sha256, so
-- the %PDF- magic passed) and refused by the size limit, never by the reader.
UPDATE docs.files
   SET status = 'ok', text_status = 'too_large', last_error = NULL,
       note = 'too large for the text extractor (' || ((bytes + 1048575) / 1048576) || ' MB, limit 200 MB): archived, text not read'
 WHERE status = 'corrupt' AND sha256 IS NOT NULL AND bytes IS NOT NULL
   AND last_error LIKE 'unreadable PDF:%' AND last_error LIKE '%bytes exceeds % MB';
