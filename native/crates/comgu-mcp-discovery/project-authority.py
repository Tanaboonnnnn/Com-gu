#!/usr/bin/env python3
"""Extract only coarse synthetic observations independently captured from v4.1.7."""
from pathlib import Path
import argparse, hashlib, json
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('capture', type=Path)
parser.add_argument('--check', action='store_true')
a=parser.parse_args()
with a.capture.open("rb") as f:
    raw=f.read(65_537)
if len(raw)>65_536: raise SystemExit("fixture exceeds expected bound")
if hashlib.sha256(raw).hexdigest()!='16e86e065e521bca7a2c2dbf253fadc82054756dc1ee0f3d024fa2cf78de868d':
    raise SystemExit('unexpected v4 capture revision')
observed=json.loads(raw)
rows=[]
for case in ('coreDiscovery','desktopDiscovery','cachedCoreDiscovery','cachedDesktopDiscovery','freshCoreDiscovery','freshDesktopDiscovery'):
    o=observed[case]
    if o['status']!=200: raise SystemExit('unexpected v4 fixture status')
    rows.append(f"{case}\tlist\t"+','.join(o['names']))
for case in ('coreRead','desktopObserve','desktopRead','coreObserve','cachedCoreRead','desktopUnaffectedByCoreRevocation','cachedDesktopObserve'):
    o=observed[case]
    if o['status']!=200: raise SystemExit('unexpected v4 fixture status')
    if o['rpcError']==-32602 and not o['syntheticPayloadReturned'] and not o['toolError']:
        category='NotRegistered'
    elif o['rpcError'] is None and o['toolError'] and o['toolDisabled'] and not o['syntheticPayloadReturned']:
        category='DisabledByLiveCapability'
    elif o['rpcError'] is None and not o['toolError'] and not o['toolDisabled'] and o['syntheticPayloadReturned']:
        # Successful baseline fixture only informs the model's conservative
        # "further authorization" category, never a claim of v5 success.
        category='NeedsDispatchAuthorization'
    else:
        raise ValueError('unexpected v4 response projection')
    rows.append(f"{case}\tprerequisite\t{category}")
text='\n'.join(rows)+'\n'
out=Path(__file__).resolve().parent/'fixtures'/'authority-projection.tsv'
if a.check:
    if text!=out.read_text(encoding='utf-8'): raise SystemExit('v4 projection changed')
else:
    out.parent.mkdir(exist_ok=True)
    out.write_text(text,encoding='utf-8')
