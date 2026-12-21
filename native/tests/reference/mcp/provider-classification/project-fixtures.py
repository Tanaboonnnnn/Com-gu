#!/usr/bin/env python3
"""Extract provider-specific facts only from the frozen pinned v4 capture."""
import argparse, hashlib, json
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('capture',type=Path)
p.add_argument('--check',action='store_true')
a=p.parse_args()
raw=a.capture.read_bytes()
if hashlib.sha256(raw).hexdigest()!='e2fdb1dbdaa6b24269cca46469921c5e09312f0ba3806cff6948835e375a2e82':
    raise SystemExit('unexpected reference capture')
v=json.loads(raw)
ts=v['gemini.tailscale.shared443']
zrok=v['gemini.zrok2.reserved-origin']
facts = {
    **{'core.'+k:','.join(v['core.provider-kinds'][k]) for k in ('config','dispatch','type')},
    'mounts':','.join(ts['mounts']),
    **{field:':'.join([ts[field]['state']]+([ts[field]['reason']] if 'reason' in ts[field] else []))
       for field in ('complete','partial','private')},
    'zrokReserved':str(zrok['reserved']).lower(),
    'zrokNoSubpath':str(not zrok['subpath']).lower(),
    'zrokNoTailnetAlias':str(not zrok['tailnet']).lower(),
    'zrokBindingPort':str(zrok['loopbackPort']),
    'zrokNoReadyBeforeProof':str(not zrok['readyBeforeProof']).lower(),
}
out=Path(__file__).resolve().parent/'fixtures'/'v4-provider.tsv'
text=''.join(f'{k}\t{v}\n' for k,v in facts.items())
if a.check:
    if out.read_text()!=text: raise SystemExit('provider fixture differs')
else:
    out.parent.mkdir(exist_ok=True)
    out.write_text(text)
