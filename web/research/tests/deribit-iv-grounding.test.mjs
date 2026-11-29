import test from 'node:test';
import assert from 'node:assert/strict';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { checkClaims, PARTIAL_ANSWER } from '../core/claim-check.mjs';

test('Deribit IV fields support source-backed percentages, while price and other providers do not', async () => {
  const refs = createNumericReferences();
  const rows = refs.add('get_deribit_option_ticker', { quote: { mark_iv: 79.39, bid_iv: 0, ask_iv: 731.48, mark_price: 0.2253 } });
  const token = path => rows.find(row => row.path === path).token;
  for (const path of ['quote.mark_iv', 'quote.bid_iv', 'quote.ask_iv']) {
    const checked = await checkClaims(`Implied volatility is ${token(path)}%.`, { refs });
    assert.doesNotMatch(checked.text, PARTIAL_ANSWER, `${path} is reported by Deribit as a percentage`);
    assert.match(checked.text, new RegExp(`get_deribit_option_ticker: ${path.replaceAll('.', '\\.')}`));
  }
  const price = await checkClaims(`The price is ${token('quote.mark_price')}%.`, { refs });
  assert.match(price.text, PARTIAL_ANSWER, 'a price is not a percentage');
  const other = createNumericReferences();
  const [otherToken] = other.add('another_provider', { quote: { mark_iv: 0.5 } });
  const unknownUnits = await checkClaims(`Volatility is ${otherToken.token}%.`, { refs: other });
  assert.match(unknownUnits.text, PARTIAL_ANSWER, 'another source with unknown IV units is not implicitly trusted');
});
