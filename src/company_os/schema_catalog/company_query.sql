WITH terms AS (
    SELECT DISTINCT '\m' || word || '\M' AS pattern FROM regexp_split_to_table(lower($2), '[^[:alnum:]]+') word
    WHERE length(word) > 1 AND word NOT IN
        ('what','which','when','where','why','how','the','did','and','for','was','are','with','about','our','this')
), visible_decisions AS NOT MATERIALIZED (
    SELECT * FROM company_decision_episodes WHERE company_id=$1 AND $4::boolean
), surfaces AS NOT MATERIALIZED (
    SELECT id, company_id, task_id, source_id, content->>'title' AS title,
           revision, content_sha256, updated_at, content->'tree' AS tree
    FROM company_surface_documents
    WHERE company_id=$1 AND lifecycle<>'archived'
), source_passages AS (
    SELECT 'memory' AS kind, m.id, m.title, m.body AS passage, m.updated_at,
           NULL::uuid AS task_id, NULL::bigint AS revision, NULL::text AS sha256
    FROM company_memory_entries m
    WHERE m.company_id=$1 AND m.scope='shared'
      AND public.company_memory_visible_at(m.company_id,m.id,m.is_latest,
          m.valid_from,m.valid_to,now(),true)
    UNION ALL
    SELECT 'document', s.id, coalesce(s.title,s.source_id), node.value #>> '{}',
           s.updated_at,s.task_id,s.revision,s.content_sha256
    FROM surfaces s
    LEFT JOIN LATERAL jsonb_path_query(s.tree,
        '$.** ? (@.type == "text" || @.type == "markdown").text') AS node(value) ON true
), source_hits AS (
    SELECT DISTINCT ON (p.kind,p.id) p.*, hits.score,hits.position
    FROM source_passages p
    CROSS JOIN LATERAL (
        SELECT count(*) AS score,min(nullif(regexp_instr(lower(p.passage),pattern),0)) AS position
        FROM terms WHERE lower(p.title) ~ pattern OR lower(p.passage) ~ pattern
    ) hits
    WHERE hits.score>0
    ORDER BY p.kind,p.id,hits.score DESC,hits.position NULLS LAST,p.passage
), candidates AS (
    SELECT t.id, t.company_id, t.title, t.state, t.updated_at,
           p.id AS project_id, p.title AS project, g.id AS goal_id, g.title AS goal,
           lower(concat_ws(' ',t.title,t.specification,p.title,g.title,
              (SELECT string_agg(concat_ws(' ',d.decision_key,d.open_document->>'question',
                    e.event_document#>>'{body,summary}'),' ')
               FROM visible_decisions d LEFT JOIN company_decision_episode_events e
                 ON e.company_id=d.company_id AND e.episode_id=d.id
               WHERE d.company_id=t.company_id AND d.task_id=t.id),
              (SELECT string_agg(concat_ws(' ',s.source_id,s.title),' ')
               FROM surfaces s WHERE s.company_id=t.company_id AND s.task_id=t.id)
           )) AS searchable
    FROM tasks t
    LEFT JOIN projects p ON p.company_id=t.company_id AND p.id=t.project_id
    LEFT JOIN goals g ON g.company_id=t.company_id AND g.id=t.primary_goal_id
    WHERE t.company_id=$1
), ranked AS (
    SELECT c.*, matches.score FROM candidates c
    CROSS JOIN LATERAL (SELECT count(*) AS score FROM terms
                       WHERE c.searchable ~ pattern) matches
    WHERE matches.score>0 ORDER BY matches.score DESC,c.updated_at DESC,c.id LIMIT $3
), task_matches AS (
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
        SELECT jsonb_build_object('id',s.id,'title',s.title,'source',s.source_id,
            'revision',s.revision,'sha256',s.content_sha256)
        FROM surfaces s WHERE s.company_id=t.company_id AND s.task_id=t.id
        ORDER BY s.updated_at DESC,s.id LIMIT 10)
) AS record,t.score,t.updated_at,t.id
FROM ranked t
), source_matches AS (
    SELECT jsonb_build_object(
        'kind',kind,'id',id,'title',title,'updated_at',updated_at,
        'task_id',task_id,'revision',revision,'sha256',sha256,
        'quote',substring(coalesce(nullif(passage,''),title)
            FROM greatest(1,position-90) FOR 360)
    ) AS record,score,updated_at,id
    FROM source_hits ORDER BY score DESC,updated_at DESC,id LIMIT $3
)
SELECT record FROM (
    SELECT * FROM task_matches
    UNION ALL
    SELECT * FROM source_matches
) results ORDER BY score DESC,updated_at DESC,id
