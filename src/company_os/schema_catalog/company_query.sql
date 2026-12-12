WITH terms AS (
    SELECT DISTINCT word FROM regexp_split_to_table(lower($2), '[^[:alnum:]]+') word
    WHERE length(word) > 1 AND word NOT IN
        ('what','which','when','where','why','how','the','did','and','for','was','are','with','about','our','this')
), visible_decisions AS NOT MATERIALIZED (
    SELECT * FROM company_decision_episodes WHERE company_id=$1 AND $4::boolean
), candidates AS (
    SELECT t.id, t.company_id, t.title, t.state, t.updated_at,
           p.id AS project_id, p.title AS project, g.id AS goal_id, g.title AS goal,
           lower(concat_ws(' ',t.title,t.specification,p.title,g.title,
              (SELECT string_agg(concat_ws(' ',d.decision_key,d.open_document->>'question',
                    e.event_document#>>'{body,summary}'),' ')
               FROM visible_decisions d LEFT JOIN company_decision_episode_events e
                 ON e.company_id=d.company_id AND e.episode_id=d.id
               WHERE d.company_id=t.company_id AND d.task_id=t.id),
              (SELECT string_agg(concat_ws(' ',s.source_id,s.content->>'title'),' ')
               FROM company_surface_documents s WHERE s.company_id=t.company_id AND s.task_id=t.id)
           )) AS searchable
    FROM tasks t
    LEFT JOIN projects p ON p.company_id=t.company_id AND p.id=t.project_id
    LEFT JOIN goals g ON g.company_id=t.company_id AND g.id=t.primary_goal_id
    WHERE t.company_id=$1
), ranked AS (
    SELECT c.*, matches.score FROM candidates c
    CROSS JOIN LATERAL (SELECT count(*) AS score FROM terms
                       WHERE strpos(c.searchable,word)>0) matches
    WHERE matches.score>0 ORDER BY matches.score DESC,c.updated_at DESC,c.id LIMIT $3
)
SELECT jsonb_build_object(
    'task',jsonb_build_object('id',t.id,'title',t.title,'state',t.state),
    'entities',jsonb_strip_nulls(jsonb_build_object(
        'project_id',t.project_id,'project',t.project,'goal_id',t.goal_id,'goal',t.goal)),
    'decisions',ARRAY(
        SELECT jsonb_build_object('id',d.id,'question',d.open_document->>'question',
            'dri',d.dri_ref,'digest',d.open_digest,'events',ARRAY(
                SELECT jsonb_build_object('sequence',e.sequence,'kind',e.event_kind,
                    'digest',e.event_hash,'body',e.event_document->'body')
                FROM company_decision_episode_events e
                WHERE e.company_id=d.company_id AND e.episode_id=d.id
                  AND e.event_kind IN ('decision_resolved','human_intervention_recorded','outcome_observed')
                ORDER BY e.sequence DESC LIMIT 10))
        FROM visible_decisions d WHERE d.company_id=t.company_id AND d.task_id=t.id
        ORDER BY d.opened_at DESC,d.id LIMIT 10),
    'documents',ARRAY(
        SELECT jsonb_build_object('id',s.id,'title',s.content->>'title','source',s.source_id,
            'revision',s.revision,'sha256',s.content_sha256)
        FROM company_surface_documents s WHERE s.company_id=t.company_id AND s.task_id=t.id
        ORDER BY s.updated_at DESC,s.id LIMIT 10)
)
FROM ranked t ORDER BY t.score DESC,t.updated_at DESC,t.id
