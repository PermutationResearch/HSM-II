-- The task identity constraint already provides the referenced
-- (company_id, id) key. Rebind this foreign key after removing the duplicate
-- standalone index so it continues to use the existing constraint index.
ALTER TABLE public.company_task_human_subjects
    DROP CONSTRAINT IF EXISTS company_task_human_subject_task_fk;

DROP INDEX IF EXISTS public.company_tasks_company_identity;

ALTER TABLE public.company_task_human_subjects
    ADD CONSTRAINT company_task_human_subject_task_fk
    FOREIGN KEY(company_id,task_id)
    REFERENCES public.tasks(company_id,id);
