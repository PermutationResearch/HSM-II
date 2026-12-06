-- Fixed operational catalog reader also projects the order identifier.
-- Keep the readonly lane restricted to these columns and the preexisting
-- governed analytics column grants.
GRANT SELECT (id, external_id) ON public.company_orders TO hsm_company_readonly;
