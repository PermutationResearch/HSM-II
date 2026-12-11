import test from 'node:test';
import assert from 'node:assert/strict';
import '../ui/token-composer.js';

const { tokenize, commandsFrom } = globalThis.researchTokenComposer;

test('recognizes complete tickers, company names, venues and topics without rewriting text', () => {
  const text = 'Compare $NVDA, Bitcoin and ETH on Polymarket: pricing and open interest.';
  const tokens = tokenize(text);
  assert.deepEqual(tokens.map(token => [token.text, token.id, token.kind]), [
    ['$NVDA', 'NVDA', 'asset'], ['Bitcoin', 'BTC', 'asset'], ['ETH', 'ETH', 'asset'],
    ['Polymarket', 'polymarket', 'source'], ['pricing', 'pricing', 'topic'], ['open interest', 'open interest', 'topic'],
  ]);
  for (const token of tokens) assert.equal(text.slice(token.start, token.end), token.text);
});

test('does not treat ambiguous bare words or partial names as instruments', () => {
  assert.deepEqual(tokenize('sol meta applejack ETHEREUMX UNKNOWN priced guidanceX préBTC BTCé'), []);
  assert.deepEqual(tokenize('kalshi, NVIDIA; Hyperliquid').map(token => token.kind), ['source', 'asset', 'source']);
});

test('a dismissed token stays plain text while an identical token elsewhere remains highlighted', () => {
  const text = 'BTC and BTC';
  assert.deepEqual(tokenize(text, [tokenize(text)[0]]).map(token => token.start), [8]);
});

test('commands come from playbooks and insert ordinary language; shared commands appear once', () => {
  const book = { id: 'venue_compare', title: 'BTC across venues', description: 'Compare venues. Use when comparing. Not for orders.', commands: [{ name: 'show state', description: 'Show current state' }] };
  const commands = commandsFrom([book, { ...book, id: 'other', title: 'Another playbook' }]);
  assert.equal(commands.filter(command => command.id === 'show-state').length, 1);
  assert.equal(commands[0].text, 'Use the BTC across venues playbook: ');
  assert.equal(commands[0].detail, 'Compare venues.');
  assert.equal(commands[1].text, 'show state ');
});

test('recognizes the companies and topics in the supplied reference states', () => {
  assert.deepEqual(tokenize('How is Spotify doing on margins vs Netflix').map(token => [token.id, token.kind]), [['SPOT', 'asset'], ['margins', 'topic'], ['NFLX', 'asset']]);
  assert.deepEqual(tokenize('How is NVIDIA thinking about pricing and guidance').map(token => token.id), ['NVDA', 'pricing', 'guidance']);
  assert.deepEqual(tokenize('a spot to watch netflixx or UNKNOWN'), []);
});

test('explicit cashtags cover symbols beyond the branding examples and retain builder identifiers', () => {
  assert.deepEqual(tokenize('$orcl and $xyz:GOLD').map(token => token.reference), [{kind:'instrument',id:'ORCL'},{kind:'instrument',id:'xyz:GOLD'}]);
});

test('new registered sources and capabilities need no composer-specific list update', () => {
  const source={kind:'source',id:'new-provider',label:'New Provider',reference:{kind:'source',id:'new-provider'},aliases:['New Provider']};
  globalThis.researchTokenComposer.configureCatalog({items:[source]});
  try { assert.deepEqual(tokenize('Read New Provider').map(token=>token.reference), [source.reference]); }
  finally { globalThis.researchTokenComposer.configureCatalog({items:[]}); }
  const tool={kind:'tool',id:'new_analysis',label:'new analysis',description:'New registered capability',reference:{kind:'tool',id:'new_analysis'}};
  assert.equal(commandsFrom([], [tool])[0].reference.id, 'new_analysis');
});
