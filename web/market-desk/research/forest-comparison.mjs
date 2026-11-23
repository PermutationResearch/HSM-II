// Compare recorded model evaluations only where their data and evaluation basis match.
export function compareForestExperiments(jobs, ids) {
  if (!Array.isArray(ids) || ids.length < 2 || ids.length > 6 || new Set(ids).size !== ids.length || ids.some(id => typeof id !== 'string' || !id || id.length > 100)) throw new Error('Provide 2–6 distinct experiment IDs');
  const entries = ids.map(id => {
    const record = jobs.getForestExperiment(id);
    if (!record) throw new Error('Forest experiment not found');
    const snapshot = jobs.getForestExperimentSnapshot(id);
    if (!snapshot || record.result?.status !== 'exploratory' || !record.result.selection) throw new Error('Each experiment needs a complete result and verified dataset snapshot');
    return {record, snapshot};
  });
  const basis = ({record, snapshot}) => {
    const settings = record.result.settings;
    if (!settings || !Array.isArray(settings.features) || !Array.isArray(settings.folds) || !Number.isFinite(settings.holdout_start) || !Number.isFinite(settings.evaluated_at)) throw new Error('Experiment evaluation settings are incomplete');
    return JSON.stringify({product:record.product, dataset:snapshot.sha256, engine:snapshot.engine, features:settings.features, folds:settings.folds, train_start:settings.train_start ?? null, holdout_start:settings.holdout_start, holdout_end:settings.holdout_end ?? null, embargo_seconds:settings.embargo_seconds ?? 0, evaluated_at:settings.evaluated_at, task:settings.task ?? 'regression', target:settings.target ?? null, outcome:record.result.outcome, costs:record.result.costs});
  };
  const reference=basis(entries[0]);
  if (entries.some(entry => basis(entry) !== reference)) throw new Error('Experiments must use the same snapshot, engine, features, target, outcome, costs and evaluation windows');
  const first=entries[0], settings=first.record.result.settings;
  return {
    schema:'research-forest-comparison/v1',product:first.record.product,snapshot_sha256:first.snapshot.sha256,engine:first.snapshot.engine,...(first.snapshot.dataset?.note?{assumptions:first.snapshot.dataset.note}:{}),
    basis:{features:settings.features,folds:settings.folds,train_start:settings.train_start ?? null,holdout_start:settings.holdout_start,holdout_end:settings.holdout_end ?? null,embargo_seconds:settings.embargo_seconds ?? 0,evaluated_at:settings.evaluated_at,task:settings.task ?? 'regression',target:settings.target ?? null,outcome:first.record.result.outcome,costs:first.record.result.costs},
    experiments:entries.map(({record}) => ({id:record.id,question:record.question,created_at:record.created_at,seed:record.result.settings.seed,trees:record.result.settings.trees,classification_threshold:record.result.settings.classification_threshold ?? null,config:record.result.selection.config,fold_score:record.result.selection.fold_brier ?? record.result.selection.fold_mse,train:record.result.selection.train,holdout:record.result.selection.holdout})),
    note:(settings.target?.kind==='time_zones'?'Retrospective time-zone labels may use hindsight. ':'')+'Exploratory comparison on the same retained data and evaluation windows. Repeated holdout inspection or model selection requires a fresh independent test. Scores are not trading returns.'
  };
}
