// Caller-provided stream rules are trusted configuration; source data never supplies rules.
export function compileStreamRules(rules=[]) {
 if(!Array.isArray(rules)||rules.length>8)throw new Error('At most eight stream rules are allowed');
 return rules.map(rule=>{if(!rule||typeof rule.pattern!=='string'||rule.pattern.length<1||rule.pattern.length>200||typeof rule.correction!=='string'||rule.correction.length>500)throw new Error('Invalid stream rule');return {pattern:new RegExp(rule.pattern,'i'),correction:rule.correction}});
}
export function matchingStreamRule(rules,text){return rules.find(rule=>rule.pattern.test(text))||null}
