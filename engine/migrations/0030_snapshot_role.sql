-- 0030 — a read-only role for the database state snapshot (batch 2, T6).
--
-- The weekly `pg_dump` of the whole database (`lanka archive snapshot`,
-- `LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL`) runs as `lanka_snapshot` instead of
-- the database owner. pg_dump needs USAGE on every schema and SELECT on every
-- table, partition, view and sequence, including `app.*`, `analysis.*`,
-- `docs.*` and `public._sqlx_migrations`, and including the tables and
-- partitions created after this migration: by later migrations and at run
-- time (`data.ensure_obs_partition`, `geo.ensure_feature_partition`).
--
-- Membership of the predefined role `pg_read_all_data` gives exactly that:
-- SELECT on all tables, views and sequences and USAGE on all schemas, now and
-- for every object created later by any role, so no per-schema grant or
-- ALTER DEFAULT PRIVILEGES (which only covers objects created by one named
-- role) can fall behind. It grants no INSERT, UPDATE, DELETE, TRUNCATE or
-- CREATE, and it does not bypass row-level security (none is used).
-- `default_transaction_read_only` is a second guard for interactive use.
--
-- The role can log in but has no password: the operator sets one, outside
-- the repository, as the database owner:
--   ALTER ROLE lanka_snapshot WITH LOGIN PASSWORD '...';
-- and puts postgres://lanka_snapshot:...@db:5432/lanka in
-- LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL (/etc/lanka/v2.env).
--
-- Roles are cluster-wide and several databases (tests) may migrate at once:
-- every statement tolerates a concurrent twin (as 0004). The snapshot's
-- privilege check (`check_dump_privileges`) still refuses before any dump if
-- the grant did not take.

DO $$
DECLARE
  stmt text;
BEGIN
  FOREACH stmt IN ARRAY ARRAY[
    'CREATE ROLE lanka_snapshot LOGIN',
    'ALTER ROLE lanka_snapshot SET default_transaction_read_only = on',
    'GRANT pg_read_all_data TO lanka_snapshot'
  ] LOOP
    BEGIN
      EXECUTE stmt;
    EXCEPTION WHEN duplicate_object OR unique_violation THEN
      NULL;
    WHEN OTHERS THEN
      RAISE NOTICE 'roles: % — %', stmt, SQLERRM;
    END;
  END LOOP;
END $$;

-- pg_read_all_data includes USAGE on `ops`, and a function is executable by
-- PUBLIC unless revoked: the event writer runs as its owner (SECURITY
-- DEFINER), so without this any role with USAGE on `ops` (now
-- lanka_snapshot, already lanka_api) could append to ops.run_events through
-- it. Only the worker writes events; ops.apply_grants() grants it to
-- lanka_ingest by name. The partition factories were revoked from PUBLIC in
-- 0004 and 0007.
REVOKE ALL ON FUNCTION ops.emit(ops.event_level, text, text, text, jsonb, bigint, bigint, text, text)
  FROM PUBLIC;
GRANT EXECUTE ON FUNCTION ops.emit(ops.event_level, text, text, text, jsonb, bigint, bigint, text, text)
  TO lanka_ingest;
