// Seeded regression forests and exact empirical interventional Shapley values.
// Separate from execution models: inputs are prevalidated point-in-time samples.
import { prepare, featureKey } from './common-engine.mjs';
import {validateTimeZones,matchesTimeZone} from './label-stats.mjs';
const finite=Number.isFinite, mean=xs=>xs.reduce((a,b)=>a+b,0)/xs.length;
function rng(seed) { let state=seed>>>0;return ()=>{state=(Math.imul(state,1664525)+1013904223)>>>0;return state/4294967296;}; }
function fitForest(rows, ids, {trees,depth,leaf}, seed) {
  const random=rng(seed), importance=Object.fromEntries(ids.map(id=>[id,0]));
  function build(data,level) {
    const values=data.map(r=>r.outcome), prediction=mean(values), error=values.reduce((sum,y)=>sum+(y-prediction)**2,0);
    if(level>=depth||data.length<2*leaf||error===0)return {prediction,n:data.length};
    const chosen=[...ids];for(let i=chosen.length-1;i>0;i--){const j=Math.floor(random()*(i+1));[chosen[i],chosen[j]]=[chosen[j],chosen[i]];}
    let best=null;
    for(const id of chosen.slice(0,Math.max(1,Math.ceil(Math.sqrt(ids.length))))) {
      const ordered=[...data].sort((a,b)=>a.values[id]-b.values[id]);
      for(const q of [.2,.35,.5,.65,.8]) {
        const index=Math.floor((ordered.length-1)*q), threshold=ordered[index].values[id];
        const left=ordered.filter(r=>r.values[id]<=threshold),right=ordered.filter(r=>r.values[id]>threshold);
        if(left.length<leaf||right.length<leaf)continue;
        const lm=mean(left.map(r=>r.outcome)),rm=mean(right.map(r=>r.outcome));
        const loss=left.reduce((n,r)=>n+(r.outcome-lm)**2,0)+right.reduce((n,r)=>n+(r.outcome-rm)**2,0);
        if(!best||loss<best.loss)best={id,threshold,left,right,loss};
      }
    }
    if(!best||best.loss>=error-1e-12)return {prediction,n:data.length};
    importance[best.id]+=error-best.loss;
    return {prediction,n:data.length,feature:best.id,threshold:best.threshold,left:build(best.left,level+1),right:build(best.right,level+1)};
  }
  const forest=[];for(let i=0;i<trees;i++){const boot=Array.from({length:rows.length},()=>rows[Math.floor(random()*rows.length)]);forest.push(build(boot,0));}
  return {trees:forest,importance};
}
function predict(model, values) {
  return mean(model.trees.map(tree=>{let node=tree;while(node.feature)node=values[node.feature]<=node.threshold?node.left:node.right;return node.prediction;}));
}
function performance(model,rows,baseline) {
  if(!rows.length)return {samples:0,mse:null,baseline_mse:null};
  const y=rows.map(r=>r.outcome);
  return {samples:rows.length,mse:mean(rows.map(r=>(predict(model,r.values)-r.outcome)**2)),baseline_mse:mean(y.map(v=>(v-baseline)**2))};
}
function classificationPerformance(model,rows,baseline,threshold) {
  if(!rows.length)return {samples:0,positive_count:0,brier:null,baseline_brier:null,accuracy:null,precision:null,recall:null,confusion:{true_positive:0,false_positive:0,true_negative:0,false_negative:0}};
  let tp=0,fp=0,tn=0,fn=0;for(const row of rows){const predicted=predict(model,row.values)>=threshold;if(predicted&&row.outcome===1)tp++;else if(predicted)fp++;else if(row.outcome===1)fn++;else tn++;}
  return {samples:rows.length,positive_count:tp+fn,brier:mean(rows.map(row=>(predict(model,row.values)-row.outcome)**2)),baseline_brier:mean(rows.map(row=>(baseline-row.outcome)**2)),accuracy:(tp+tn)/rows.length,precision:tp+fp?tp/(tp+fp):null,recall:tp+fn?tp/(tp+fn):null,confusion:{true_positive:tp,false_positive:fp,true_negative:tn,false_negative:fn}};
}
function scoreThresholds(model,train,holdout,thresholds){
  const scored=rows=>rows.map(row=>({score:predict(model,row.values),label:row.outcome}));
  const training=scored(train),testing=scored(holdout);
  const summarize=(rows,threshold)=>{let tp=0,fp=0,fn=0;for(const row of rows){if(row.score>=threshold){if(row.label===1)tp++;else fp++}else if(row.label===1)fn++}return {samples:rows.length,predicted_positive:tp+fp,true_positive:tp,false_positive:fp,precision:tp+fp?tp/(tp+fp):null,recall:tp+fn?tp/(tp+fn):null}};
  return thresholds.map(threshold=>({threshold,train:summarize(training,threshold),holdout:summarize(testing,threshold)}));
}
function explain(model, ids, background, examples) {
  // Coalition values use an empirical background drawn only from the final training window.
  const factorial=n=>n<2?1:n*factorial(n-1), n=ids.length, coalitions=1<<n;
  const absolute=Object.fromEntries(ids.map(id=>[id,0]));let max_error=0;
  for(const row of examples) {
    const values=Array.from({length:coalitions},(_,mask)=>mean(background.map(base=>{
      const combined=Object.fromEntries(ids.map((id,i)=>[id,mask&(1<<i)?row.values[id]:base.values[id]]));
      return predict(model,combined);
    })));
    const phi=ids.map((_,i)=>{let value=0;for(let mask=0;mask<coalitions;mask++)if(!(mask&(1<<i))){let count=0;for(let b=0;b<n;b++)count+=(mask>>b)&1;value+=factorial(count)*factorial(n-count-1)/factorial(n)*(values[mask|(1<<i)]-values[mask]);}return value;});
    ids.forEach((id,i)=>{absolute[id]+=Math.abs(phi[i]);});
    max_error=Math.max(max_error,Math.abs(values[0]+phi.reduce((a,b)=>a+b,0)-predict(model,row.values)));
  }
  return {method:'exact empirical interventional Shapley values',background:'evenly sampled final-training observations',background_samples:background.length,explained_samples:examples.length,mean_absolute:Object.fromEntries(ids.map(id=>[id,examples.length?absolute[id]/examples.length:null])),max_additivity_error:examples.length?max_error:null};
}
function paths(model) {
  const out=[];for(const tree of model.trees){function visit(node,rule){if(!node.feature){if(rule.length)out.push({conditions:rule,prediction:node.prediction,bootstrap_samples:node.n});return;}visit(node.left,[...rule,{id:node.feature,op:'<=',value:node.threshold}]);visit(node.right,[...rule,{id:node.feature,op:'>',value:node.threshold}]);}visit(tree,[]);}return out.sort((a,b)=>b.prediction-a.prediction);
}
export function optimizeForest(dataset,{features,folds,holdout_start,evaluated_at,seed=1,trees=16,min_samples=10,explain_samples=8,target,classification_threshold,score_thresholds,train_start=null,holdout_end=null,embargo_seconds=0}) {
  if(!Array.isArray(features)||features.length<1||features.length>6||!Number.isSafeInteger(seed)||!Number.isSafeInteger(trees)||trees<1||trees>32||!Number.isSafeInteger(min_samples)||min_samples<4||!Number.isSafeInteger(explain_samples)||explain_samples<0||explain_samples>8||!finite(holdout_start)||holdout_start>=evaluated_at||!Array.isArray(folds)||folds.length<1||folds.length>5)throw new Error('Invalid forest settings; use 1–6 features, 1–32 trees, 1–5 folds and at most 8 explanations');
  const classification=target!==undefined;
  const zoneTarget=classification&&target?.kind==='time_zones';
  if(classification&&(!target||typeof target!=='object'||Array.isArray(target)||!dataset.outcome?.unit||(!zoneTarget&&(!['>','<='].includes(target.op)||!finite(target.threshold)||Object.keys(target).some(key=>!['op','threshold'].includes(key))))))throw new Error('Invalid classification target; provide an outcome threshold or time zones');
  if((classification_threshold!==undefined&&(!classification||!finite(classification_threshold)||classification_threshold<0||classification_threshold>1)))throw new Error('Invalid classification threshold');
  if(score_thresholds!==undefined&&(!classification||!Array.isArray(score_thresholds)||score_thresholds.length<1||score_thresholds.length>11||score_thresholds.some(value=>!finite(value)||value<0||value>1)||new Set(score_thresholds).size!==score_thresholds.length))throw new Error('Invalid score thresholds; provide 1–11 unique values between 0 and 1 for classification');
  const cutoff=classification_threshold??.5;
  const thresholds=classification?(score_thresholds??[.25,.5,.75]):null;
  let prior=-Infinity;for(const f of folds){if(!finite(f.start)||!finite(f.end)||f.start>=f.end||f.start<prior||f.end>holdout_start)throw new Error('Folds must be ordered and end by holdout');prior=f.end;}
  if(train_start!==null&&(!finite(train_start)||train_start>=folds[0].start))throw new Error('Invalid training start');
  if(holdout_end!==null&&(!finite(holdout_end)||holdout_end<=holdout_start||holdout_end>evaluated_at))throw new Error('Invalid holdout end');
  if(!Number.isSafeInteger(embargo_seconds)||embargo_seconds<0||!finite(holdout_start-embargo_seconds)||!folds.every(f=>finite(f.start-embargo_seconds)))throw new Error('Invalid embargo');
  const p=prepare(dataset,features,evaluated_at), ids=features.map(featureKey);if(zoneTarget)validateTimeZones(target,evaluated_at,p.observed);
  const complete=p.rows.filter(r=>(!zoneTarget||r.entity===target.entity)&&ids.every(id=>finite(r.values[id]))).map(row=>classification?{...row,outcome:Number(zoneTarget?matchesTimeZone(target,row):target.op==='>'?row.outcome>target.threshold:row.outcome<=target.threshold)}:row);
  if(complete.length>10000)throw new Error('Forest is limited to 10000 complete samples; narrow the interval');
  const configs=[{trees,depth:2,leaf:3},{trees,depth:3,leaf:3},{trees,depth:4,leaf:5}], candidates=[];
  for(let c=0;c<configs.length;c++){
    const results=folds.map((fold,i)=>{const train=complete.filter(r=>(train_start===null||r.at>=train_start)&&r.at<fold.start&&r.outcome_at<fold.start-embargo_seconds),validation=complete.filter(r=>r.at>=fold.start&&r.at<fold.end&&r.outcome_at<fold.end);
      if(train.length<min_samples||validation.length<min_samples)return {start:fold.start,end:fold.end,training_samples:train.length,validation:classification?{samples:validation.length,brier:null,baseline_brier:null}:{samples:validation.length,mse:null,baseline_mse:null}};
      const model=fitForest(train,ids,configs[c],seed+c*1000+i),baseline=mean(train.map(r=>r.outcome));return {start:fold.start,end:fold.end,training_samples:train.length,validation:classification?classificationPerformance(model,validation,baseline,cutoff):performance(model,validation,baseline)};});
    candidates.push({config:configs[c],folds:results,score:results.every(x=>(classification?x.validation.brier:x.validation.mse)!=null)?mean(results.map(x=>classification?x.validation.brier:x.validation.mse)):null});
  }
  const sorted=candidates.filter(c=>c.score!==null).sort((a,b)=>a.score-b.score), selected=sorted[0], train=complete.filter(r=>(train_start===null||r.at>=train_start)&&r.at<holdout_start&&r.outcome_at<holdout_start-embargo_seconds),holdout=complete.filter(r=>r.at>=holdout_start&&(holdout_end===null||(r.at<holdout_end&&r.outcome_end<holdout_end)));
  const base={schema:'research-forest/v1',product:dataset.product,settings:{features,folds,holdout_start,evaluated_at,seed,trees,min_samples,explain_samples,...(train_start!==null?{train_start}:{}),...(holdout_end!==null?{holdout_end}:{}),...(embargo_seconds?{embargo_seconds}:{}),...(classification?{task:'classification',target:zoneTarget?target:{op:target.op,threshold:target.threshold,unit:dataset.outcome.unit},classification_threshold:cutoff,score_thresholds:thresholds}: {})},coverage:{...p.coverage,complete_samples:complete.length},outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance,candidates};
  if(!selected||train.length<min_samples)return {...base,status:'insufficient_data',selection:null,...(zoneTarget?{note:'Retrospective manually marked time zones may use hindsight; insufficient mature observations for this entity.'}:{})};
  const model=fitForest(train,ids,selected.config,seed+100000),indices=Array.from({length:Math.min(8,train.length)},(_,i)=>Math.floor(i*(train.length-1)/Math.max(1,Math.min(8,train.length)-1))),background=indices.map(i=>train[i]);
  const examples=holdout.slice(0,explain_samples), shap=explain(model,ids,background,examples), total=Object.values(model.importance).reduce((a,b)=>a+b,0);
  const trainMean=mean(train.map(r=>r.outcome));
  if(classification)return {...base,status:'exploratory',selection:{config:selected.config,fold_brier:selected.score,train:classificationPerformance(model,train,trainMean,cutoff),holdout:classificationPerformance(model,holdout,trainMean,cutoff),threshold_sensitivity:scoreThresholds(model,train,holdout,thresholds),impurity_importance:Object.fromEntries(ids.map(id=>[id,total?model.importance[id]/total:0])),shap,rule_paths:paths(model)},note:(zoneTarget?'Retrospective manually marked time zones may use hindsight; evaluation is not independent forward validation. Only the selected entity with mature outcomes is included. ':'Binary targets are determined only from the stated outcome threshold. ')+'Forest scores are not calibrated probabilities or executable signals; fold selection uses Brier score and the constant baseline is fitted on training. Threshold sensitivity is descriptive; choosing a cutoff using holdout results requires a new independent test. SHAP uses a finite training background, assumes feature intervention, and is not causal. No live edge is established.'};
  return {...base,status:'exploratory',selection:{config:selected.config,fold_mse:selected.score,train:performance(model,train,trainMean),holdout:performance(model,holdout,trainMean),impurity_importance:Object.fromEntries(ids.map(id=>[id,total?model.importance[id]/total:0])),shap,rule_paths:paths(model)},note:'Regression predicts product-specific modeled outcomes, not probabilities; the constant baseline is fitted on training. SHAP is exact for the finite training background, assumes feature intervention, and is not causal. Tree paths are exploratory bootstrap-model descriptions; no live edge is established.'};
}
