"""Independent bounded-numbering projection of captured raw v4 backend (source lines 2242–2266)."""
import json
from pathlib import Path
import sys
root = Path(__file__).resolve().parent
rows = []
for case in json.loads((root/"v4-range.json").read_text()):
    req=case["request"]
    fields=[case["caseName"],case["relative"],case["requested"],case["inputHex"],
            *(str(req[k]) if req[k] is not None else "-" for k in ("startLine","endLine","maxBytes")),
            case["disposition"]]
    res=case.get("result")
    if res:
        text=bytes.fromhex(res["textHex"]).decode()
        kept, used=[], 0
        if res["lastLine"] >= res["firstLine"]:
            for i,line in enumerate(text.split("\n"),res["firstLine"]):
                rendered=f"{i}\t{line}"
                cost=len(rendered.encode())+bool(kept)
                if kept and used+cost>(req["maxBytes"] or 262144):
                    break
                kept.append(rendered)
                used+=cost
        if case["disposition"]=="EXACT":
            assert not res["truncated"] and res["lastLine"]==res["firstLine"]+len(kept)-1
        fields.extend([
            res["virtualPath"],str(res["fileBytes"]),str(res["chargedBytes"]),str(res["firstLine"]),
            str(res["lastLine"]),str(res["totalLines"]),str(res["hasMore"]).lower(),str(res["truncated"]).lower(),
            "\n".join(kept).encode().hex(),str(res["firstLine"]+len(kept)-1),
        ])
    rows.append("\t".join(fields))
tsv="\n".join(rows)+"\n"
out=root/"fixtures/v4-range.tsv"
if sys.argv[1:]==["--check"]:
    assert out.read_text()==tsv
else:
    assert len(sys.argv)==1
    print(tsv,end="")
