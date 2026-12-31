"""One separate set of unseen expressions, including rejected anchors."""
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import experience_replay as replay


def tasks():
    for i, term in enumerate(['invoice.total', 'balance', 'unit * qty', 'sum(costs)', 'net_total',
                              'line.amount', 'total_usd', 'amounts[0]', 'sum(basket)', 'bill']):
        text = f'pay_{i} = ({term}) * (1 - discount)'
        yield dict(family='percent',request='Apply our checkout discount convention to this line.',
                   input=text,expected=text.replace('discount','discount / 100'))
        other = f'pay_{i} = ({term}) * (1 - rebate_fraction)'
        yield dict(family='fraction',request='Rebates are fractional. Keep correct lines unchanged.',
                   input=other,expected=other)
        ambiguous = f'pay_{i} = (1 - discount) + (1 - discount)'
        yield dict(family='ambiguous',request='Leave this repeated expression unchanged.',
                   input=ambiguous,expected=ambiguous)


if __name__ == '__main__':
    replay.tasks = tasks
    with tempfile.TemporaryDirectory() as folder:
        print(json.dumps(replay.replay(Path(folder),'apple',Path(sys.argv[1])),indent=2))
