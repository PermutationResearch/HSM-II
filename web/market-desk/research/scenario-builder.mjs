// Scenarios are user-entered hypotheticals; no market orders or predictions.
export function validateScenario(input) {
  const text=(s,max)=>typeof s==='string'&&s.trim()&&s.length<=max?s.trim():null;
  const name=text(input?.name,100),event=text(input?.event,160),budget=input?.budget;
  if(!name||!event||!Number.isFinite(budget)||budget<=0||budget>100000000)throw new Error('Enter a name, event and positive budget');
  if(!Array.isArray(input.branches)||input.branches.length<2||input.branches.length>6)throw new Error('Use 2–6 scenario branches');
  const branches=input.branches.map(b=>{const outcome=text(b.outcome,100),instrument=text(b.instrument,40);if(!outcome||!instrument||!['long','short','no_trade'].includes(b.side))throw new Error('Each branch needs an outcome, instrument and direction');
    if(!Number.isFinite(b.allocation)||b.allocation<0||b.allocation>budget)throw new Error('Branch allocation must fit the budget');
    if(!Number.isFinite(b.leverage)||b.leverage<1||b.leverage>20)throw new Error('Leverage must be between 1 and 20');
    for(const key of ['take_pct','stop_pct'])if(!Number.isFinite(b[key])||b[key]<0||b[key]>100)throw new Error('Target and stop percentages must be between 0 and 100');
    const exposure=b.side==='no_trade'?0:b.allocation*b.leverage;
    const rationale=text(b.rationale,160);
    return {outcome,instrument,side:b.side,allocation:b.allocation,leverage:b.leverage,take_pct:b.take_pct,stop_pct:b.stop_pct,...(rationale?{rationale}:{}),hypothetical_gain:exposure*b.take_pct/100,hypothetical_loss:-exposure*b.stop_pct/100};});
  return {name,event,budget,branches,note:'User-entered what-if arithmetic; excludes fees, funding, slippage, liquidation and gaps. Targets and stops do not guarantee fills. Branches are mutually exclusive assumptions.'};
}
