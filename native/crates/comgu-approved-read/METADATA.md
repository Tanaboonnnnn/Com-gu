# Developer-only approved-file metadata candidate

The Linux metadata capability accepts one known visible regular file below a
trusted approved descriptor. Converting to the metadata-only capability
consumes the content-reader handle. The file is opened by the confined path
resolver without opening content; kernel metadata is requested on that same
descriptor, with no weaker fallback when the required returned bits are
missing. The mount ID and any source names are not returned. Birth time is
optional and when clamped at/before epoch may be zero. The inherited approved
root bootstrap still needs trusted procfs; metadata itself does not read it.

The four internal projection fixtures were captured using exact
[v4.1.7](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/codex/read-backend.ts#L128-L160)
on synthetic regular files. They compare size and fixed modification time;
the optional birth time is compared on the same synthetic files locally.
There is no v4 binary/line sniffing, renderer, list or path exposure here.

The separate real-filesystem tests require an explicit owner-private empty
Linux fixture root, no ambient directory fallback. Normal package/workspace
tests visibly skip those three cases. A future real owner must independently
validate and recheck the current metadata grant before disclosure. This
library does not register an MCP tool, inspect an actual profile, or claim
other OS support or old-kernel behavior.
