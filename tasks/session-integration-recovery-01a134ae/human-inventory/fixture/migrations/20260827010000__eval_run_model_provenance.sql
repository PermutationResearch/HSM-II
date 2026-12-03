-- Model-identity provenance for eval evidence (hsm-i7wm delta 3).
--
-- The dataset axis of "never compare across instruments" is already enforced
-- by dataset_content_hash. The model axis was not: company_eval_runs.model_id
-- was a plain string, so nothing distinguished a governed measurement from a
-- caller-labelled row. model_source records WHO named the model at the point
-- where output became measurement.
--
-- Fail-closed, mirroring the dataset pin: legacy rows with a NULL
-- model_source never count as model evidence; the parity probe regenerates
-- fresh evidence cheaply. The CHECK constraint is the authority on governed
-- discriminants — a host-chosen discriminant (codex_host, claude_host,
-- zeron_selected) is deliberately unrepresentable here, so a host-picked
-- model cannot become eval evidence at the schema layer.

ALTER TABLE public.company_eval_runs
    ADD COLUMN IF NOT EXISTS model_source TEXT
        CONSTRAINT company_eval_runs_model_source_governed
        CHECK (model_source IN ('parity_probe'));

COMMENT ON COLUMN public.company_eval_runs.model_source IS
    'Governed authority that named model_id for this measurement. NULL rows are legacy/unattributed and never match model-evidence reads (fail-closed, like dataset_content_hash). Host-selection discriminants are intentionally not admitted.';
