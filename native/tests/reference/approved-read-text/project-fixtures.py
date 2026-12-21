#!/usr/bin/env python3
"""Project captured v4 text and trustworthy line counts to numbered fixture rows."""
from pathlib import Path
import argparse,hashlib,json
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--check',action='store_true')
args=p.parse_args()
here=Path(__file__).resolve().parent
raw=(here/'v4-read.json').read_bytes()
if hashlib.sha256(raw).hexdigest()!='a83d8e397852e9a131d979bbe3c12d15f44729c61d474b147e6767d95c603585':
    raise SystemExit('unexpected v4 projection bytes')
values=json.loads(raw)
assert values['defaultMaxBytes']==256*1024 and values['maxBytes']==512*1024
inputs={o['label']:o for o in json.loads((here/'fixture-bytes.json').read_text())}
rows=[]
for o in values['found']:
    inp=inputs.pop(o['label'])
    # Mirrors v4 tools-core.ts boundedNumberedRead in the small full-read
    # subset where *all* lines fit, separate from executing that formatter.
    lines=bytes.fromhex(o['dataHex']).decode().split('\n') if o['totalLines'] else []
    assert len(lines)==o['totalLines']
    numbered='\n'.join(f'{i}\t{line}' for i,line in enumerate(lines,1)).encode().hex()
    fields=[inp['label'], inp['relative'], inp['requested'], inp['bytesHex'], o['virtualPath'],
        o['fileBytes'],o['chargedTextBytes'],o['firstLine'],o['lastLine'],o['totalLines'],numbered]
    rows.append('\t'.join(map(str,fields)))
assert not inputs
out=here/'fixtures'/'v4-read.tsv'
text='\n'.join(rows)+'\n'
if args.check:
    if out.read_text()!=text: raise SystemExit('fixture projection differs')
else:
    out.parent.mkdir(exist_ok=True)
    out.write_text(text)
