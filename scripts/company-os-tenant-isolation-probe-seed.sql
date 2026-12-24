-- Rows for company-os-tenant-isolation-probe.mjs, on a throwaway database only.
--
-- Two companies each get one row in every table that carries company_id, so a
-- table that shows one company the other's rows is caught instead of passing
-- because it is empty. CHECK constraints and NOT NULL on generated columns are
-- dropped, and triggers and foreign keys are off while seeding; none of them
-- takes part in row security, and the values mean nothing. Refuses any database that already holds a company.
--
--   psql -v ON_ERROR_STOP=1 -d THROWAWAY -f scripts/company-os-tenant-isolation-probe-seed.sql
BEGIN;
SET LOCAL session_replication_role = replica;
DO $seed$
DECLARE
  probed CONSTANT uuid := '00000000-0000-0000-0000-00000000a501';
  other CONSTANT uuid := '00000000-0000-0000-0000-00000000a502';
  item record;
  company uuid;
  names text;
  vals text;
  seeded int := 0;
BEGIN
  IF EXISTS (SELECT 1 FROM public.companies) THEN
    RAISE EXCEPTION 'this database already holds a company; seed only a fresh throwaway database';
  END IF;
  FOR item IN
    SELECT conrelid::regclass AS tab, conname FROM pg_constraint
     WHERE contype = 'c' AND connamespace = 'public'::regnamespace AND conrelid <> 0 AND conislocal
  LOOP
    EXECUTE format('ALTER TABLE %s DROP CONSTRAINT IF EXISTS %I', item.tab, item.conname);
  END LOOP;
  -- Columns generated from JSON are null for an empty object.
  FOR item IN
    SELECT attrelid::regclass AS tab, attname FROM pg_attribute JOIN pg_class c ON c.oid = attrelid
     WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
       AND attgenerated <> '' AND attnotnull AND NOT attisdropped
  LOOP
    EXECUTE format('ALTER TABLE %s ALTER COLUMN %I DROP NOT NULL', item.tab, item.attname);
  END LOOP;
  INSERT INTO public.companies (id, slug, display_name)
  VALUES (probed, 'probe-a', 'Probe A'), (other, 'probe-b', 'Probe B');

  FOR item IN
    SELECT c.oid, c.relname FROM pg_class c
      JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'company_id' AND NOT a.attisdropped
     WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p') AND NOT c.relispartition
     ORDER BY c.relname
  LOOP
    FOREACH company IN ARRAY ARRAY[probed, other] LOOP
      SELECT string_agg(quote_ident(a.attname), ','),
             string_agg(CASE
               WHEN a.attname = 'company_id' THEN format('%L::%s', company, format_type(a.atttypid, NULL))
               WHEN b.typtype = 'e' THEN format('(enum_range(NULL::%s))[1]', format_type(b.oid, NULL))
               WHEN b.typcategory = 'A' THEN format('''{}''::%s', format_type(b.oid, NULL))
               WHEN b.typname = 'uuid' THEN 'gen_random_uuid()'
               WHEN b.typname IN ('json', 'jsonb') THEN format('''{}''::%s', b.typname)
               WHEN b.typname = 'bytea' THEN 'sha256(random()::text::bytea)'
               WHEN b.typname = 'vector' THEN format('array_fill(1::real, ARRAY[%s])::public.vector', greatest(a.atttypmod, 1))
               WHEN b.typname = 'interval' THEN '''1 hour''::interval'
               WHEN b.typcategory = 'B' THEN 'false'
               WHEN b.typcategory = 'N' THEN '1'
               WHEN b.typcategory = 'D' THEN 'now()'
               ELSE format('left(md5(random()::text), %s)',
                 CASE WHEN a.atttypmod > 4 THEN least(a.atttypmod - 4, 32) ELSE 32 END)
             END, ',')
        INTO names, vals
        FROM pg_attribute a
        JOIN pg_type t ON t.oid = a.atttypid
        JOIN pg_type b ON b.oid = CASE WHEN t.typtype = 'd' THEN t.typbasetype ELSE t.oid END
       WHERE a.attrelid = item.oid AND a.attnum > 0 AND NOT a.attisdropped
         AND a.attgenerated = '' AND a.attidentity = ''
         AND (a.attname = 'company_id' OR (a.attnotnull AND NOT a.atthasdef));
      EXECUTE format('INSERT INTO public.%I (%s) VALUES (%s)', item.relname, names, vals);
    END LOOP;
    seeded := seeded + 1;
  END LOOP;
  RAISE NOTICE 'seeded two companies in % tables', seeded;
END
$seed$;
COMMIT;
