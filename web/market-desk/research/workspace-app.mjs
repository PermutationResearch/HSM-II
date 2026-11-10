import { App } from '@modelcontextprotocol/ext-apps';
const app=new App({name:'Research workspace',version:'1.0.0'});
const $=selector=>document.querySelector(selector);
const node=(tag,text,cls)=>{const el=document.createElement(tag);if(text!=null)el.textContent=String(text);if(cls)el.className=cls;return el;};
const fmtTime=seconds=>Number.isFinite(seconds)?new Date(seconds*1000).toLocaleString():'Not checked';
const fmtNumber=n=>Number.isFinite(n)?n.toLocaleString(undefined,{maximumFractionDigits:2}):'—';
const firingLabel=value=>value===true?'Firing':value===false?'Not firing':'Unavailable';
const labels={trenches:'Robinhood Trenches',pinechart:'Pinechart',thelma:'THELMA Finance',thelma_collector:'THELMA daily prices',trenches_archive:'Trenches archive',pinechart_collector:'Pinechart study',thelma_pipeline:'THELMA pipeline',trenches_collector:'Trenches collector',workspace:'Workspace monitor',ironflow_hip4:'Ironflow HIP-4',polymarket:'Polymarket'};
const states={ok:'Current check',unverified_legacy:'Calculation version unverified',awaiting_forward_data:'Waiting for forward observations',observation_stale:'Last eligible observation stale',catching_up:'Catching up',no_saved_signals:'No saved signals',no_due_decisions:'No decisions due',no_receipt_marked_recordings:'No receipt-marked recordings',source_no_usable_observations:'No usable observations',source_unavailable:'Source unavailable',not_configured:'Not configured',paused_low_disk:'Paused · low disk',paused_size_limit:'Paused · size limit',incomplete:'Incomplete study',partial:'Needs review',partial_rejections:'Some records rejected',error:'Needs attention'};
function renderMap(list){
  const target=$('#strategy-map');target.replaceChildren();
  if(!list.length){target.append(node('p','Save a research rule to see its path from condition to forward evidence.','empty'));return;}
  // One text line per saved signal: rule → last state → forward result (a flat list that wraps in any width).
  for(const item of list.slice(0,3)){const row=node('div',null,'path'),state=item.latest?.at?firingLabel(item.latest.firing):'Waiting';
    row.append(node('span',item.name||'Saved signal'),node('span','→','arrow'),node('span',state,item.latest?.firing===true?'badge tone-ok':'badge'),node('span','→','arrow'),node('span',`${fmtNumber(item.forward?.samples)} closed`));target.append(row);}
}
function renderMarket(data){
  const area=$('#market-data');area.hidden=false;area.replaceChildren();
  const header=node('div',null,'source-head');header.append(node('h2',data.kind==='polymarket'?'Markets on Polymarket':'Backpack order book'),node('span',`Observed ${fmtTime(data.observed_at)}`,'badge'));area.append(header,node('p',data.note,'muted'));
  if(data.kind==='polymarket'){
    if(!data.events?.length)area.append(node('p','No matching events were returned.','empty'));
    for(const event of data.events||[]){const section=node('article',null,'source');section.append(node('h3',event.title));for(const market of event.markets||[]){section.append(node('p',`${market.question}${market.closed?' · Closed':''}`,'muted'));for(const outcome of market.outcomes||[]){const line=node('div',null,'outcome'),bar=document.createElement('progress');bar.max=1;bar.value=outcome.price??0;bar.setAttribute('aria-label',`${outcome.label} indicative price`);line.append(node('span',outcome.label),bar,node('strong',Number.isFinite(outcome.price)?`${(outcome.price*100).toFixed(1)}%`:'—'));section.append(line);}}area.append(section);}
  }else{const grid=node('div',null,'metrics');for(const [label,value] of [['Market',data.symbol],['Best bid',fmtNumber(data.best_bid)],['Best ask',fmtNumber(data.best_ask)],['Provider sequence',data.provider_sequence??'—']]){const el=node('div');el.append(node('span',label,'metric-label'),node('strong',value));grid.append(el);}area.append(grid);}
}
function showComparison(item){
  const panel=$('#comparison-detail');panel.replaceChildren();
  panel.append(node('h3',item.question),node('p',`${labels[item.product]||item.product} · Saved ${fmtTime(item.created_at)} · Exploratory, not forward performance`,'muted'));
  const check=item.result.check;
  panel.append(node('p',`Source digest: ${check.provenance?.sha256||'Unavailable'} · Outcome: ${check.outcome?.unit||'see evidence'} · Split: ${fmtTime(item.request.split)} · Holdout end: ${item.request.holdout_end==null?'Open':fmtTime(item.request.holdout_end)} · Embargo: ${fmtNumber(item.request.embargo_seconds??0)} s`,'muted'));
  panel.append(node('p',`Full dataset coverage: ${fmtNumber(check.coverage?.outcome_eligible)} eligible of ${fmtNumber(check.coverage?.input)} observations · Costs: ${JSON.stringify(check.costs)}`,'muted'));
  for(const alternative of item.result.alternatives){const row=node('article',null,'source');const score=alternative.score;row.append(node('h3',alternative.name),node('p',`${score.rule.map(c=>`${c.id} ${c.op} ${c.value}`).join(' AND ')}`,'muted'),node('p',`Holdout: ${fmtNumber(score.holdout.samples)} samples · mean ${fmtNumber(score.holdout.mean)} · baseline ${fmtNumber(score.baseline.holdout.mean)}`,'muted'));panel.append(row);}
  panel.append(node('p',item.result.note,'muted'));
}
function renderComparisons(items){
  const target=$('#comparisons');target.replaceChildren();
  if(!items?.length){target.append(node('p','Ask the agent to run a comparison. Saved tests and their evidence will appear here.','empty'));return;}
  for(const item of items){const button=node('button',`${item.question} · ${labels[item.product]||item.product}`,'comparison-choice');button.type='button';button.addEventListener('click',async()=>{button.disabled=true;try{const result=await app.callServerTool({name:'get_research_comparison',arguments:{id:item.id}});if(result.isError)throw new Error('unavailable');showComparison(result.structuredContent);}catch{$('#comparison-detail').textContent='Could not load the saved evidence.';}finally{button.disabled=false;}});target.append(button);}
}
function render(data){
  if(data?.kind==='polymarket'||data?.kind==='backpack_book'){renderMarket(data);return;}
  if(!data || !Array.isArray(data.products))return;
  $('#market-data').hidden=true;
  renderComparisons(data.comparisons);
  $('#updated').textContent=`Checked ${fmtTime(data.as_of)} · private local workspace`;
  const status=$('#sources');status.replaceChildren();
  if(!data.products.length)status.append(node('p','No monitoring results yet. The collector must run before source status appears.','empty'));
  for(const p of data.products){
    const row=node('article',null,'source');const line=node('div',null,'source-head');line.append(node('h3',labels[p.product]||p.product),node('span',p.stale?'Monitor stale':states[p.status]||p.status,`badge ${p.stale||p.status==='error'?'tone-bad':p.status==='ok'?'tone-ok':'tone-warn'}`));row.append(line);
    const d=p.report||{};let detail=`Last check ${fmtTime(p.checked_at)}`;
    if(Number.isFinite(d.pending_records))detail+=` · ${fmtNumber(d.pending_records)} observations waiting`;
    if(Number.isFinite(d.study_rows))detail+=` · ${fmtNumber(d.study_rows)} eligible study rows`;
    if(Number.isFinite(d.unmarked_recordings))detail+=` · ${fmtNumber(d.unmarked_recordings)} unmarked recordings excluded`;
    if(d.source_readiness)detail+=` · ${fmtNumber(d.source_readiness.rows_with_available_facts)} usable of ${fmtNumber(d.source_readiness.rows)} source rows · ${fmtNumber(d.source_readiness.matured_outcome_rows)} matured`;
    if(p.error)detail+=` · ${p.error}`;row.append(node('p',detail,'muted'));status.append(row);
    const readiness=d.source_readiness;if(readiness?.exclusions){const e=readiness.exclusions,o=readiness.outcomes||{},issues=[e.missing_time&&`${fmtNumber(e.missing_time)} missing timestamps`,e.future_time&&`${fmtNumber(e.future_time)} future timestamps`,e.missing_entity&&`${fmtNumber(e.missing_entity)} missing entities`,e.no_available_facts&&`${fmtNumber(e.no_available_facts)} without available facts`,o.missing&&`${fmtNumber(o.missing)} missing outcomes`,o.invalid_timing&&`${fmtNumber(o.invalid_timing)} invalid outcome times`,o.pending&&`${fmtNumber(o.pending)} outcomes pending`].filter(Boolean);if(issues.length)row.append(node('p',issues.join(' · '),'muted'));if(typeof readiness.next_step==='string')row.append(node('p',readiness.next_step,'muted'))}
  }
  const signals=$('#signals');signals.replaceChildren();
  const list=[];
  for(const p of data.products)for(const item of p.report?.signals||[])list.push({product:labels[p.product]||p.product,...item});
  for(const item of data.signals||[])list.push({product:'Robinhood Trenches',name:item.name,status:item.forward_status,latest:{firing:item.forward?.last_signal==='firing'?true:item.forward?.last_signal==='not_firing'?false:null,at:item.forward?.last_signal_at},forward:{samples:item.forward?.closed,mean:item.forward?.mean_return_pct},outcome:{unit:'modeled_return_pct'}});
  renderMap(list);
  $('#signal-count').textContent=`${list.length} ${list.length===1?'signal':'signals'}`;
  if(!list.length)signals.append(node('p','Saved candidates will appear here when monitoring has observed them.','empty'));
  for(const s of list.slice(0,20)){
    const card=node('article',null,'signal');const top=node('div',null,'source-head');top.append(node('h3',s.name||'Saved signal'),node('span',s.status||'Unknown',`badge ${s.status==='observed'||s.status==='ok'?'tone-ok':''}`));card.append(top);
    card.append(node('p',s.product,'muted'));
    const grid=node('div',null,'metrics');
    for(const [label,value] of [['Last observed',s.latest?.at?fmtTime(s.latest.at):'Waiting'],['At last sample',s.latest?.at?firingLabel(s.latest.firing):'Unknown'],['Closed samples',fmtNumber(s.forward?.samples)],['Mean outcome',`${fmtNumber(s.forward?.mean)} ${s.outcome?.unit||''}`]]){const v=node('div');v.append(node('span',label,'metric-label'),node('strong',value));grid.append(v);}card.append(grid);
    if(s.latest?.at)card.append(node('p',`Entity: ${s.latest.entity||'unavailable'}`,'muted'));
    const change=s.firing_change_window;if(change&&typeof s.firing_change==='boolean'&&change.entity===s.latest?.entity&&Number.isFinite(change.previous_at)&&Number.isFinite(change.observed_at))card.append(node('p',`Endpoint states ${s.firing_change?'differ':'match'} · ${change.entity} · ${fmtTime(change.previous_at)} – ${fmtTime(change.observed_at)}. Intermediate changes may be missed.`,'muted'));
    if(s.observation_freshness?.status==='stale')card.append(node('p','Observation stale','warn'));
    const sampling=s.input_sampling;if(Number.isSafeInteger(sampling?.sampled)&&Number.isSafeInteger(sampling?.eligible)&&Number.isSafeInteger(sampling?.rejected))card.append(node('p',`${fmtNumber(sampling.sampled)} sampled inputs · ${fmtNumber(sampling.eligible)} eligible · ${fmtNumber(sampling.rejected)} rejected`,'muted'));
    const sample=s.input_sampling?.last_sample;
    if(sample){card.append(node('p',`Last sampled input ${sample.eligible?'eligible':'rejected'} · ${fmtTime(sample.at)} · sampled at ${fmtNumber(s.input_sampling.interval_seconds)} s intervals`,'muted'));if(!sample.eligible&&sample.reasons?.length)card.append(node('p',sample.reasons.join('; '),'muted'));}
    signals.append(card);
  }
}
let connected=false;
async function refresh(){const b=$('#refresh');b.disabled=true;try{const result=await app.callServerTool({name:'open_research_workspace',arguments:{}});if(result.isError)throw new Error('unavailable');render(result.structuredContent);$('#feedback').textContent='';}catch{$('#feedback').textContent='Could not refresh the workspace. Check the local MCP connection.';}finally{b.disabled=false;}}
app.ontoolresult=result=>render(result.structuredContent);
$('#refresh').addEventListener('click',refresh);
$('#ask-form').addEventListener('submit',async event=>{event.preventDefault();const field=$('#question'),value=field.value.trim();if(!value||!connected)return;const button=$('#send');button.disabled=true;$('#feedback').textContent='Sending to the conversation…';try{const result=await app.sendMessage({role:'user',content:[{type:'text',text:value}]});if(result.isError)throw new Error('rejected');field.value='';$('#feedback').textContent='Sent to the host conversation.';}catch{$('#feedback').textContent='This host could not send the message. Ask in the conversation instead.';}finally{button.disabled=false;}});
for(const button of document.querySelectorAll('[data-prompt]'))button.addEventListener('click',()=>{$('#question').value=button.dataset.prompt;$('#question').focus();});
try{await app.connect();connected=!!app.getHostCapabilities()?.message;$('#connection').textContent='Connected';$('#send').disabled=!connected;$('#ask').hidden=!connected;if(!connected)$('#feedback').textContent='Continue in the main conversation; this host does not accept messages from apps.';}catch{$('#connection').textContent='Host unavailable';$('#feedback').textContent='Open this card in an MCP Apps-compatible conversation.';}
