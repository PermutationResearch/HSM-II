-- Bind every new advisory selection decision to the immutable principal that
-- authenticated the request. Historical rows deliberately remain NULL: a
-- display name and timestamp cannot prove which registry identity authored an
-- old row, so replay must fail closed rather than guess a backfill.
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_principal_tokens_selection_identity
    ON public.company_principal_tokens(company_id,id,principal_kind,principal_id);

ALTER TABLE public.company_flywheel_selection_decisions
    ADD COLUMN author_principal_kind TEXT,
    ADD COLUMN author_principal_id UUID,
    ADD COLUMN author_principal_token_id UUID,
    ADD CONSTRAINT company_flywheel_selection_author_identity_shape_chk CHECK (
        (author_principal_kind IS NULL
         AND author_principal_id IS NULL
         AND author_principal_token_id IS NULL)
        OR
        (author_principal_kind IN ('company_agent','agent_binding')
         AND author_principal_id IS NOT NULL
         AND author_principal_token_id IS NOT NULL)
    ),
    ADD CONSTRAINT company_flywheel_selection_author_identity_fk
        FOREIGN KEY(
            company_id,author_principal_token_id,
            author_principal_kind,author_principal_id
        ) REFERENCES public.company_principal_tokens(
            company_id,id,principal_kind,principal_id
        );

CREATE INDEX idx_company_flywheel_selection_decisions_author
    ON public.company_flywheel_selection_decisions(
        company_id,author_principal_kind,author_principal_id,created_at DESC
    ) WHERE author_principal_id IS NOT NULL;

CREATE OR REPLACE FUNCTION public.company_flywheel_selection_decisions_validate_author_identity()
RETURNS trigger LANGUAGE plpgsql
SET search_path=pg_catalog,public AS $$
DECLARE token_row public.company_principal_tokens%ROWTYPE;
BEGIN
    IF NEW.author_principal_kind IS NULL
       OR NEW.author_principal_id IS NULL
       OR NEW.author_principal_token_id IS NULL
    THEN
        RAISE EXCEPTION 'new selection decision requires authenticated immutable author identity'
            USING ERRCODE='23514';
    END IF;

    SELECT token.* INTO token_row
    FROM public.company_principal_tokens token
    WHERE token.company_id=NEW.company_id
      AND token.id=NEW.author_principal_token_id
      AND token.principal_kind=NEW.author_principal_kind
      AND token.principal_id=NEW.author_principal_id
    FOR SHARE;
    IF NOT FOUND
       OR token_row.status<>'active'
       OR (token_row.expires_at IS NOT NULL
           AND token_row.expires_at<=clock_timestamp())
    THEN
        RAISE EXCEPTION 'selection decision author token is not active and identity-bound'
            USING ERRCODE='23503';
    END IF;

    IF NEW.author_principal_kind='company_agent' THEN
        PERFORM 1 FROM public.company_agents agent
        WHERE agent.company_id=NEW.company_id
          AND agent.id=NEW.author_principal_id
          AND agent.status='active'
        FOR SHARE;
    ELSE
        PERFORM 1 FROM public.agent_bindings binding
        WHERE binding.company_id=NEW.company_id
          AND binding.id=NEW.author_principal_id
          AND binding.status='active'
        FOR SHARE;
    END IF;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'selection decision author principal is not active in this tenant'
            USING ERRCODE='23503';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER company_flywheel_selection_decisions_author_identity
BEFORE INSERT ON public.company_flywheel_selection_decisions
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_selection_decisions_validate_author_identity();

COMMENT ON COLUMN public.company_flywheel_selection_decisions.author_principal_kind IS
    'Immutable authenticated author kind. NULL only on rows predating migration 20260729235930; such rows are not replayable.';
COMMENT ON COLUMN public.company_flywheel_selection_decisions.author_principal_id IS
    'Tenant-scoped immutable author UUID used for replay authorization; created_by remains a display snapshot.';
COMMENT ON COLUMN public.company_flywheel_selection_decisions.author_principal_token_id IS
    'Credential generation that authenticated creation; replay compares kind+principal UUID so safe token rotation remains possible.';
