-- Compatibility no-op for local databases that already recorded migration
-- version 20260615190000 before this repository snapshot was restored.
--
-- Do not add schema changes here: sqlx will not execute this file on databases
-- where the version is already present, and fresh databases should receive the
-- canonical schema from the surrounding migrations.
SELECT 1;
