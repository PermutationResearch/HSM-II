// Thalex options analytics (2026-11-09) on a deterministic market (thalex-fixture.mjs): a straddle breaks even at
// strike plus and minus its premium, a strike the feed did not carry is read from its ticker instead of being swapped
// for a neighbour, the skew reads puts dearer, forward vol follows total variance, the futures basis annualizes by the
// years to expiry, and funding carry sums what a long paid.
import test from 'node:test';
import assert from 'node:assert/strict';
import { thalexTools, atTenor } from '../research/thalex-options.mjs';
import { black, YEAR_SECONDS } from '../../research/sources/thalex/thalex.mjs';
import { market, NOW, EXPIRY, EXPIRY2, FORWARD } from './thalex-fixture.mjs';

const tools = (m = market()) => Object.fromEntries(thalexTools(m, { now: () => NOW }).map(t => [t.name, t.handler]));
const near = (a, b, tol, msg) => assert.ok(Math.abs(a - b) <= tol, `${msg}: ${a} vs ${b}`);

test('a straddle breaks even at strike plus and minus its premium, and is long gamma and vega', async () => {
  const r = await tools().options_payoff({ legs: [{ type: 'call', strike: 100000, expiry: EXPIRY }, { type: 'put', strike: 100000, expiry: EXPIRY }] });
  assert.equal(r.kind, 'options_payoff');
  assert.equal(r.net_label, 'debit');
  near(r.breakevens[0], 100000 - r.net_premium, 1, 'lower break-even');
  near(r.breakevens[1], 100000 + r.net_premium, 1, 'upper break-even');
  near(r.max_loss, -r.net_premium, 1, 'max loss is the premium at the strike');
  assert.equal(r.profit_unbounded, true);
  assert.ok(r.greeks.gamma > 0 && r.greeks.vega > 0 && r.greeks.theta < 0, 'long premium: positive gamma and vega, negative theta');
  assert.ok(r.probability_of_profit > 0 && r.probability_of_profit < 0.6);
});

test('a requested strike missing from the feed is read from its ticker, never swapped for a neighbour', async () => {
  const m = market({ missing: ['BTC-2027-01-14-100000-P'] });
  const r = await tools(m).options_payoff({ legs: [{ type: 'put', strike: 100000, expiry: EXPIRY }] });
  assert.equal(r.legs[0].strike, 100000);
  assert.equal(r.legs[0].requested_strike, undefined);
  assert.deepEqual(m.calls, [['ticker', 'BTC-2027-01-14-100000-P']]);
});

test('the chain carries Black-76 greeks per strike and the ATM IV at the forward', async () => {
  const r = await tools().option_chain({ expiry: EXPIRY });
  assert.equal(r.rows.length, 9);
  const atm = r.rows.find(x => x.strike === 100000), T = 30 / 365.25;
  near(atm.call.delta, black('call', FORWARD, 100000, T, atm.call.iv).delta, 1e-3, 'call delta');
  near(atm.call.delta - atm.put.delta, 1, 1e-3, 'call delta minus put delta is one');
  assert.ok(r.atm_iv > 0.49 && r.atm_iv < 0.51, `ATM IV near 50%: ${r.atm_iv}`);
  assert.deepEqual(r.expiries, [EXPIRY, EXPIRY2]);
});

test('skew reads puts dearer than calls; tenors outside the listed expiries stay empty', async () => {
  const r = await tools().vol_skew({});
  const t30 = r.tenors.find(t => t.tenor_days === 30);
  assert.ok(t30.risk_reversal < 0, `negative risk reversal: ${t30.risk_reversal}`);
  near(t30.risk_reversal, t30.call_iv - t30.put_iv, 2e-4, 'risk reversal is call minus put (each rounded to 4 places)');
  assert.equal(r.tenors.find(t => t.tenor_days === 7).risk_reversal, null, 'no extrapolation before the first expiry');
  assert.equal(r.tenors.find(t => t.tenor_days === 180).risk_reversal, null, 'nor after the last');
});

test('forward vol between expiries comes from total variance', async () => {
  const r = await tools().vol_term_structure({});
  const [a, b] = r.rows, Ta = a.days / 365.25, Tb = b.days / 365.25;
  near(b.forward_vol, Math.sqrt((b.atm_iv ** 2 * Tb - a.atm_iv ** 2 * Ta) / (Tb - Ta)), 1e-3, 'forward vol');
  near(atTenor([{ T: Ta, iv: a.atm_iv }, { T: Tb, iv: b.atm_iv }], 60), Math.sqrt((a.atm_iv ** 2 * Ta + (b.atm_iv ** 2 * Tb - a.atm_iv ** 2 * Ta) * (60 / 365.25 - Ta) / (Tb - Ta)) / (60 / 365.25)), 1e-9, 'tenor interpolation');
  assert.ok(Number.isFinite(r.realized_vol_7d), 'realized vol from index history');
});

test('futures basis annualizes by years to expiry; the perpetual annualizes its realized funding', async () => {
  const r = await tools().futures_basis({});
  const f = r.rows[0];
  assert.equal(f.basis, 500);
  near(f.annualized_pct, 0.5 / (30 / 365.25), 1e-2, 'annualized basis');
  near(r.perpetual.funding_24h_annualized_pct, 20 / 100000 * 365.25 * 100, 1e-3, 'perp funding annualized, longs paying');
});

test('funding carry sums what a long paid; each interval annualizes by intervals a year', async () => {
  const r = await tools().thalex_funding({ days: 2 });
  assert.equal(r.rows.length, 48);
  near(r.cumulative_pct, (24 * 2 + 24 * 1) / 100000 * 100, 1e-6, 'cumulative carry');
  near(r.rows[0].annualized_pct, 2 / 100000 * YEAR_SECONDS / 3600 * 100, 1e-3, 'hourly annualized');
});

test('an expiry that is not listed names the nearest listed one to price instead (2026-11-10)', async () => {
  const want = new Date(Date.parse(EXPIRY) + 2 * 86400_000).toISOString().slice(0, 10);
  await assert.rejects(tools().option_chain({ expiry: want }), new RegExp(`nearest listed is ${EXPIRY}: price that one`));
});

test('the chain names each month\'s last listed expiry, so "end of month" maps to one (2026-11-11)', async () => {
  const c = await tools().option_chain({ expiry: EXPIRY2 });
  const month = EXPIRY2.slice(0, 7);
  assert.equal(c.month_end_expiries[month], EXPIRY2, 'the last listed expiry of its month');
  assert.equal(c.is_month_end, true);
  assert.equal(c.month_end_expiry, EXPIRY2);
});

test('expiry month_end resolves to the first listed month\'s last expiry, for the chain and a payoff leg (2026-11-11)', async () => {
  assert.equal((await tools().option_chain({ expiry: 'month_end' })).expiry, EXPIRY, 'the chain');
  assert.equal((await tools().options_payoff({ legs: [{ type: 'call', strike: 'atm', expiry: 'month_end' }] })).first_expiry, EXPIRY, 'a payoff leg');
});

test('a strategy shorthand builds an at-the-money straddle or strangle without legs', async () => {
  const r = await tools().options_payoff({ underlying: 'BTC', strategy: 'straddle', days: 14, side: 'long' });
  assert.equal(r.kind, 'options_payoff');
  assert.deepEqual(r.legs.map(l => l.type).sort(), ['call', 'put']);
  assert.equal(r.legs[0].strike, r.legs[1].strike, 'both legs share the forward strike');
  assert.equal(r.legs[0].expiry, r.legs[1].expiry);
  assert.ok(r.legs.every(l => l.side === 'long'));

  const strangle = await tools().options_payoff({ underlying: 'BTC', strategy: 'strangle', days: 14, width_pct: 5 });
  assert.equal(strangle.legs.length, 2);
  assert.ok(strangle.legs.find(l => l.type === 'call').strike > strangle.legs.find(l => l.type === 'put').strike, 'the call sits above the put');
});

test('a payoff without legs or strategy says what is missing', async () => {
  await assert.rejects(tools().options_payoff({ underlying: 'BTC' }), /Provide legs, or a strategy/);
});

test('volatility explorer coordinates selected expiry and preserves component provenance', async () => {
  const result=await tools().volatility_explorer({underlying:'BTC',exchange:'thalex',expiry:EXPIRY2,delta:25,include_iv_history:false});
  assert.equal(result.kind,'volatility_explorer');
  assert.equal(result.expiry,EXPIRY2);
  assert.deepEqual(result.expiries,[EXPIRY,EXPIRY2]);
  assert.deepEqual(result.errors,[]);
  for(const [name,kind] of [['chain','option_chain'],['skew','vol_skew'],['term','vol_term_structure']]) {
    assert.equal(result.components[name].kind,kind);
    assert.equal(result.components[name].source,'Thalex public market data');
    assert.equal(result.components[name].observed_at,NOW/1000);
  }
  assert.match(result.note,/separate/i);
});

test('volatility explorer reports partial failures without fabricating unavailable components', async () => {
  const m=market();let calls=0;const snapshot=m.optionsSnapshot;
  m.optionsSnapshot=async (...args)=>{if(++calls===1)throw Error('sample feed unavailable');return snapshot(...args)};
  const result=await tools(m).volatility_explorer({underlying:'BTC',exchange:'thalex',include_iv_history:false});
  assert.equal(result.components.chain,null);
  assert.equal(result.components.skew.kind,'vol_skew');
  assert.equal(result.components.term.kind,'vol_term_structure');
  assert.deepEqual(result.errors,[{component:'chain',message:'sample feed unavailable'}]);
  assert.deepEqual(result.expiries,[EXPIRY,EXPIRY2]);
});

test('volatility explorer refuses a result when every component fails', async () => {
  const m=market();m.optionsSnapshot=async()=>{throw Error('feed unavailable')};
  await assert.rejects(tools(m).volatility_explorer({underlying:'BTC',exchange:'thalex'}),/no volatility components/i);
});

test('volatility explorer includes a clearly attributed selected-contract IV history with contiguous rolling bands', async () => {
  const m=market(), original=m.instruments;
  m.instruments=async()=>[...await original(),{instrument_name:'BTC-15MAR27-100000-C',underlying:'BTCUSD',type:'option',option_type:'call',expiry_date:EXPIRY2,strike_price:100000},{instrument_name:'BTC-15MAR27-110000-C',underlying:'BTCUSD',type:'option',option_type:'call',expiry_date:EXPIRY2,strike_price:110000}];
  let input;
  const historyAnalysis=async a=>(input=a,{kind:'options_historical_metrics',source:'Thalex option marks, option IV and index history',instruments:a.instruments,resolution:a.resolution,window_bars:a.window_bars,band_sigma:a.band_sigma,aligned_bars:24,missing_requested_intervals:3,rows:[{time:a.to-3600,mean_iv_pct:40,iv_upper_band_pct:45,iv_lower_band_pct:35}],note:'Rolling windows reset across gaps.'});
  const explorer=thalexTools(m,{now:()=>NOW,historyAnalysis}).find(t=>t.name==='volatility_explorer').handler;
  const result=await explorer({underlying:'BTC',exchange:'thalex',expiry:EXPIRY2});
  assert.deepEqual(input.instruments,['BTC-15MAR27-100000-C']);
  assert.equal(input.resolution,'1h');assert.equal(input.window_bars,12);assert.equal(input.band_sigma,1);
  assert.equal(input.to,Math.floor(NOW/3600000)*3600);assert.equal(input.to-input.from,7*86400);
  assert.equal(result.components.iv_history.instruments[0],input.instruments[0]);
  assert.equal(result.components.iv_history.missing_requested_intervals,3);
  assert.match(result.components.iv_history.selection_note,/not a constant.maturity/i);
  assert.equal(result.components.iv_history.reference_exchange,'thalex');
});

test('volatility explorer reports missing Thalex historical contracts as a partial failure and permits opting out', async () => {
  const handler=thalexTools(market(),{now:()=>NOW}).find(t=>t.name==='volatility_explorer').handler;
  const partial=await handler({underlying:'BTC',exchange:'thalex',expiry:EXPIRY2});
  assert.equal(partial.components.iv_history,null);assert.ok(partial.errors.some(e=>e.component==='iv_history'));
  const fast=await handler({underlying:'BTC',exchange:'thalex',expiry:EXPIRY2,include_iv_history:false});
  assert.equal(fast.components.iv_history,null);assert.ok(!fast.errors.some(e=>e.component==='iv_history'));
});

test('Deribit explorer identifies the separate Thalex contract used for historical IV', async () => {
  const {deribitMarket,EXPIRY_A,CODE_A}=await import('./deribit-fixture.mjs');
  const m=market(), original=m.instruments, contract=`BTC-${CODE_A.padStart(7,'0')}-100000-C`;
  m.instruments=async()=>[...await original(),{instrument_name:contract,underlying:'BTCUSD',type:'option',option_type:'call',expiry_date:EXPIRY_A,strike_price:100000}];
  const historyAnalysis=async a=>({kind:'options_historical_metrics',source:'Thalex option marks, option IV and index history',instruments:a.instruments,rows:[{time:a.to-3600,mean_iv_pct:40,iv_upper_band_pct:45,iv_lower_band_pct:35}],missing_requested_intervals:0});
  const r=await thalexTools(m,{now:()=>NOW,deribit:deribitMarket(),historyAnalysis}).find(t=>t.name==='volatility_explorer').handler({underlying:'BTC',exchange:'deribit',expiry:EXPIRY_A});
  assert.equal(r.components.iv_history.reference_exchange,'deribit');
  assert.equal(r.components.iv_history.instruments[0],contract);
  assert.match(r.components.iv_history.selection_note,/not Deribit history/);
  assert.equal(r.components.chain.exchange,'deribit');
});

test('volatility explorer keeps usable current views when rolling bands lack a full contiguous window', async () => {
  const m=market(), original=m.instruments;
  m.instruments=async()=>[...await original(),{instrument_name:'BTC-15MAR27-100000-C',underlying:'BTCUSD',type:'option',option_type:'call',expiry_date:EXPIRY2,strike_price:100000}];
  const historyAnalysis=async a=>({kind:'options_historical_metrics',source:'Thalex option marks, option IV and index history',instruments:a.instruments,rows:[{time:a.to-3600,mean_iv_pct:40,iv_upper_band_pct:null,iv_lower_band_pct:null}],missing_requested_intervals:166});
  const handler=thalexTools(m,{now:()=>NOW,historyAnalysis}).find(t=>t.name==='volatility_explorer').handler;
  const r=await handler({underlying:'BTC',expiry:EXPIRY2,history_window_hours:24});
  assert.ok(r.components.chain);assert.ok(r.components.skew);assert.ok(r.components.term);
  assert.equal(r.components.iv_history.missing_requested_intervals,166);
  assert.match(r.errors.find(e=>e.component==='iv_history').message,/24-hour/);
  await assert.rejects(handler({history_window_hours:1}),/rolling window/);
});
