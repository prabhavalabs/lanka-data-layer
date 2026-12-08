-- 0032: withdraw a published dataset without deleting its history
-- (`lanka dataset withdraw <id> --reason TEXT`, `lanka dataset restore <id>`).
--
-- A withdrawn dataset stays in every release map (data.release_datasets), its
-- versions, observations, features and archived source files stay as they are:
-- nothing is deleted (its published files are moved aside, see below). Serving reads the live flag below: the catalogue the
-- server swaps on NOTIFY lanka_release leaves the dataset (and its indicators
-- and tilesets) out of every listing, and a direct request answers
-- 410 Gone with the reason. Only the disposable projection serve.area_latest
-- loses the dataset's rows; `restore` recomputes them. The server stops
-- mapping the dataset's grid layers (410 when named), a new analysis that
-- reads it is refused (410), and tile builds re-check withdrawn_at under the
-- same 'lanka-release' advisory lock before they publish.
--
-- Numbered 0032: 0030 is the snapshot role (#103) and 0031 is reserved by
-- open work. Migrations apply in order with gaps allowed.

ALTER TABLE catalog.datasets
  ADD COLUMN withdrawn_at     timestamptz,
  ADD COLUMN withdrawn_by     text,
  ADD COLUMN withdrawn_reason text,
  ADD CONSTRAINT datasets_withdrawn_complete CHECK (
    (withdrawn_at IS NULL AND withdrawn_by IS NULL AND withdrawn_reason IS NULL)
    OR (withdrawn_at IS NOT NULL AND withdrawn_by IS NOT NULL
        AND btrim(coalesce(withdrawn_reason, '')) <> ''));

-- Every withdrawal and restore, who, when and why (append-only history), with
-- the published files it moved: nginx serves /dl/(datasets|releases|tiles)/
-- straight from the store, so a withdrawal moves the dataset's own files to
-- withheld/<dataset>/<original path> (outside every /dl alias) and a restore
-- moves them back. `files` lists [{from, to}] relative to the store root.
-- action 'files': a re-run on a store that missed the move (the dataset was
-- already withdrawn or restored there, e.g. by a database dump).
CREATE TABLE catalog.dataset_withdrawals (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  dataset_id  text NOT NULL REFERENCES catalog.datasets (id),
  action      text NOT NULL CHECK (action IN ('withdraw', 'restore', 'files')),
  reason      text,
  actor       text NOT NULL,
  at          timestamptz NOT NULL DEFAULT now(),
  files       jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(files) = 'array'),
  CHECK (action <> 'withdraw' OR btrim(coalesce(reason, '')) <> '')
);
CREATE INDEX dataset_withdrawals_dataset ON catalog.dataset_withdrawals (dataset_id, at DESC);

SELECT ops.apply_grants();
