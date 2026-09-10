// SQL assertions for the real rollback-only PostgreSQL regression. Synthetic
// vectors prove isolation and version selection, not embedding/model quality.
export function revisionChecks({ company, task, run, token, reviewer, foreign, bearer, humanBearer,
  raw, value, digest, literal, refusal }) {
  const baseKey = '91919191-1111-4111-8111-111111111111';
  const activeKey = '92929292-2222-4222-8222-222222222222';
  const proposal = `(SELECT id FROM company_handbook_proposals WHERE proposal_digest='${digest(raw)}')`;
  const baseline = `(SELECT id FROM company_handbook_revisions WHERE revision_key='${baseKey}')`;
  const active = `(SELECT id FROM company_handbook_revisions WHERE revision_key='${activeKey}')`;
  const decision = `(SELECT id FROM company_handbook_decisions WHERE proposal_id=${proposal})`;
  const revocationKey = '93939393-3333-4333-8333-333333333333';
  const publish = (kind, options = {}) => `SELECT company_handbook_publish_revision(
    '${company}','${options.task ?? task}','${run}',${proposal},'${digest(raw)}','${kind}',
    '${options.key ?? (kind === 'baseline' ? baseKey : activeKey)}',
    ${options.expected ?? (kind === 'baseline' ? 'NULL' : baseline)},
    ${kind === 'baseline' ? 'NULL' : (options.decision ?? decision)},
    '${options.token ?? reviewer}','${options.bearer ?? humanBearer}',
    '${options.actor ?? 'handbook-test-reviewer'}',${literal(options.reason ?? 'Reviewed exact retained Markdown.')})`;
  const assertSQL = (name, condition) => `DO $check$ BEGIN IF (${condition}) IS NOT TRUE THEN
    RAISE EXCEPTION '${name}'; END IF; END $check$; SELECT '${name}: passed';`;
  const vec = JSON.stringify([1, ...Array(767).fill(0)]);
  const search = (options = {}) => `company_handbook_search('${options.company ?? company}',
    ${options.revision ?? active},'recipient','${options.space ?? 'synthetic-model-v1'}',${options.vector === null ? 'NULL' : literal(options.vector ?? vec)})`;
  const index = (options = {}) => `SELECT company_handbook_index_chunk('${company}',
    ${options.revision ?? active},0,${options.digest ? literal(options.digest) :
      `(SELECT content_digest FROM company_handbook_chunks('${company}',${active}) WHERE chunk_index=0)`},
    '${options.space ?? 'synthetic-model-v1'}',${literal(options.vector ?? vec)},
    '${token}','${options.bearer ?? bearer}','handbook-test-agent')`;
  const revoke = (options = {}) => `SELECT company_handbook_revoke_revision(
    '${company}','${options.task ?? task}','${run}',${proposal},${options.revision ?? active},
    '${options.key ?? revocationKey}','${options.token ?? reviewer}',
    '${options.bearer ?? humanBearer}','${options.actor ?? 'handbook-test-reviewer'}',
    ${literal(options.reason ?? 'Emergency stop for synthetic handbook proof.')})`;
  const baselineChecks = [
    refusal('no current knowledge before explicit adoption', `SELECT company_handbook_current_revision('${company}',NULL)`, 'authoritative base changed or is missing'),
    refusal('agent cannot adopt a baseline', publish('baseline', {token, bearer, actor: 'handbook-test-agent'}), 'live human owner/admin bearer'),
    publish('baseline') + ';',
    assertSQL('baseline retains exact captured bytes', `(SELECT snapshot_json=${literal(value.base_snapshot.snapshot_json)} AND snapshot_digest='${value.base_snapshot.digest}' AND document_digest='${value.document.base_digest}' FROM company_handbook_revisions WHERE id=${baseline})`),
    assertSQL('baseline replay returns the original revision', `(${publish('baseline')})=${baseline}`),
    refusal('second baseline cannot reset history', publish('baseline', { key: foreign }), 'explicitly approved once'),
    refusal('draft cannot become active knowledge', publish('approved_change'), 'exact approved decision'),
  ];
  const approvedChecks = [
    refusal('wrong task cannot activate proposal', publish('approved_change', { task: foreign }), 'exact task/run proposal'),
    refusal('wrong decision cannot activate proposal', publish('approved_change', { decision: `'${foreign}'` }), 'exact approved decision'),
    refusal('wrong current revision cannot activate proposal', publish('approved_change', { expected: `'${foreign}'` }), 'authoritative base changed or is missing'),
    publish('approved_change') + ';',
    assertSQL('activated snapshot retains exact approved handbook', `(SELECT snapshot_json::jsonb#>>'{files,0,text}'=${literal(value.document.proposed.text)} AND document_digest='${value.document.proposed.digest}' AND generation=2 AND previous_revision_id=${baseline} FROM company_handbook_revisions WHERE id=${active})`),
    assertSQL('activation preserves all other captured documents', `(SELECT (snapshot_json::jsonb->'files')-0=(${literal(value.base_snapshot.snapshot_json)}::jsonb->'files')-0 FROM company_handbook_revisions WHERE id=${active})`),
    assertSQL('activation replay creates no duplicate revision', `(${publish('approved_change')})=${active} AND (SELECT count(*) FROM company_handbook_revisions)=2`),
    refusal('publication replay reason is immutable', publish('approved_change', { reason: 'Different reason' }), 'different immutable publication'),
    refusal('old base cannot publish a competing successor', publish('approved_change', { key: foreign }), 'authoritative base changed or is missing'),
    assertSQL('retrying baseline never rewinds active knowledge', `(${publish('baseline')})=${baseline} AND (company_handbook_current_revision('${company}',NULL)).id=${active}`),
    assertSQL('historical baseline bytes remain retrievable', `(SELECT snapshot_json=${literal(value.base_snapshot.snapshot_json)} FROM company_handbook_revisions WHERE id=${baseline})`),
    refusal('runtime cannot rewrite source revisions', "UPDATE company_handbook_revisions SET reason='forged'", 'permission denied'),
    refusal('runtime cannot delete source revisions', 'DELETE FROM company_handbook_revisions', 'permission denied'),
    assertSQL('missing vectors report pending', `${search()}->>'semantic_status'='pending' AND (${search()}->>'indexed_chunks')::int=0`),
    refusal('wrong embedding bearer is refused', index({ bearer: 'forged-principal-bearer' }), 'valid bound principal bearer'),
    refusal('embedding cannot name different text', index({ digest: digest('wrong text') }), 'exact retained chunk'),
    refusal('embedding wrong dimensions are refused', index({ vector: '[1,2,3]' }), 'expected 768 dimensions'),
    refusal('zero embeddings are refused', index({ vector: JSON.stringify(Array(768).fill(0)) }), 'nonzero finite'),
    refusal('late indexing of old revision is refused', index({ revision: baseline }), 'authoritative base changed or is missing'),
    index() + ';',
    assertSQL('vectors retrieve retained chunk bytes with revision provenance', `EXISTS(SELECT 1 FROM jsonb_array_elements(${search()}->'matches') m JOIN company_handbook_chunks('${company}',${active}) c ON (m->>'chunk_index')::int=c.chunk_index WHERE m->>'content'=c.content AND m->>'content_digest'=c.content_digest) AND ${search()}->>'document_digest'='${value.document.proposed.digest}'`),
    index({vector: JSON.stringify([0, 1, ...Array(766).fill(0)])}) + ';',
    assertSQL('reindex replaces one derived vector without changing authority', `(SELECT count(*)=1 FROM company_handbook_embeddings WHERE company_id='${company}' AND revision_id=${active} AND embedding_space='synthetic-model-v1') AND (company_handbook_current_revision('${company}',${active})).id=${active}`),
    assertSQL('other embedding models never reuse these vectors', `${search({space:'synthetic-model-v2'})}->>'semantic_status'='pending'`),
    assertSQL('lexical search survives missing embeddings', `${search({vector:null})}->>'semantic_status'='not_requested' AND jsonb_array_length(${search({vector:null})}->'matches')>0`),
    refusal('stale revision cannot be selected as current context', `SELECT ${search({revision:baseline})}`, 'authoritative base changed or is missing'),
    refusal('cross-tenant semantic search is refused', `SELECT ${search({company:foreign})}`, 'signed tenant context'),
    refusal('runtime cannot insert arbitrary vectors directly', 'INSERT INTO company_handbook_embeddings SELECT * FROM company_handbook_embeddings', 'permission denied'),
    assertSQL('superseded revision remains eligible only for pinned recovery', `(company_handbook_admit_revision('${company}',${baseline},'recovery')).id=${baseline}`),
    refusal('superseded revision cannot pass fresh admission', `SELECT company_handbook_admit_revision('${company}',${baseline},'fresh')`, 'authoritative base changed or is missing'),
    refusal('agent cannot revoke a handbook revision', revoke({token, bearer, actor: 'handbook-test-agent'}), 'live human owner/admin bearer'),
    revoke() + ';',
    assertSQL('revocation replay returns the immutable event', `(${revoke()})=(SELECT id FROM company_handbook_revision_revocations WHERE revision_id=${active})`),
    refusal('revoked current revision cannot pass fresh admission', `SELECT company_handbook_admit_revision('${company}',${active},'fresh')`, 'handbook revision is revoked'),
    refusal('revoked pinned revision cannot recover', `SELECT company_handbook_admit_revision('${company}',${active},'recovery')`, 'handbook revision is revoked'),
    refusal('revoked revision cannot be searched', `SELECT ${search()}`, 'handbook revision is revoked'),
    refusal('runtime cannot forge revocation', 'INSERT INTO company_handbook_revision_revocations SELECT * FROM company_handbook_revision_revocations', 'permission denied'),
    `SELECT 'ACTIVE_SNAPSHOT:'||encode(convert_to((SELECT snapshot_json FROM company_handbook_revisions WHERE id=${active}),'UTF8'),'base64');`,
  ];
  return { before: baselineChecks.join('\n'), after: approvedChecks.join('\n'),
    checks: [...baselineChecks, ...approvedChecks].filter(s => s.includes(': passed') || s.includes('pg_temp.expect_refusal')).length };
}
