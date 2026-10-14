-- The deletion receipt is the durable, non-tenant witness for a company
-- erasure.  Role grants prevent ordinary runtime callers from rewriting it,
-- but grants are not the history contract: the owner and privileged repair
-- lanes must not be able to turn an old receipt into a different fact.

CREATE OR REPLACE FUNCTION public.company_deletion_receipts_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_deletion_receipts is append-only; % is forbidden', TG_OP
        USING ERRCODE = '23514';
END
$$;

DROP TRIGGER IF EXISTS company_deletion_receipts_append_only
    ON public.company_deletion_receipts;
CREATE TRIGGER company_deletion_receipts_append_only
    BEFORE UPDATE OR DELETE ON public.company_deletion_receipts
    FOR EACH ROW
    EXECUTE FUNCTION public.company_deletion_receipts_forbid_mutation();

COMMENT ON FUNCTION public.company_deletion_receipts_forbid_mutation() IS
    'Deletion witnesses are immutable append-only facts; updates and deletes are forbidden.';
COMMENT ON TABLE public.company_deletion_receipts IS
    'Non-tenant deletion witnesses. Rows are append-only and survive the company cascade.';
