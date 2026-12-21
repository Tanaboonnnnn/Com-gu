# ComGu v4.1.7: synthetic local authority fixture

A read-only acceptance fixture, not an attack simulation, hardware test, or integration claim. Reference: [pinned ComGu v4.1.7 source, 11bcbf23d30b2332483e78bbcd29b3be6cebdbb6](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6). It captures **26 selected observations** from the unmodified legacy local Core/Desktop listener. It does not run or implement v5.

## Evidence and findings

- Core and Desktop use distinct path credentials on one synthetic loopback listener. Valid `initialize` returns the corresponding identity. Token-qualified protected-resource discovery matches each scope's exact resource, and checks that the authorization-server and scope lists are both arrays and empty. Only equality/emptiness booleans are captured, not URL/list values. Missing path credentials and normal cross-surface credential selections return HTTP 404 with no result; cross-surface protected-resource discovery also returns 404. Raw URL values and credentials stay only in the test profile.
- Core advertised `read`, `view_image`, and `find` in that order; Desktop advertised `observe` only. Core opened a single text marker that the harness created in its approved folder. Desktop used an injected driver returning a single inert window record for the normal window listing. No desktop APIs ran and no images were captured. Each surface refused the other surface's harmless read-only tool with JSON-RPC error -32602 over HTTP 200; no fixture payload appeared.
- Revoking Core read/browse/metadata/search preserved the cached tool names and order on the existing listener but denied the read immediately with HTTP 200/`isError=true`/`TOOL_DISABLED`, without the marker. Desktop observation still worked. Revoking Desktop screen permission likewise preserved the cached tool name but denied observation without calling the injected driver. Actual driver counts were two allowed observations and zero actions.
- A new listener reused both originally distinct credentials (compared only as booleans), with no stale discovery of the revoked tools. This is same-profile listener restart, not migration, socket hot-reconfiguration, or a whole application restart test.

Selected behavior follows [route/PRM construction and monotonic discovery](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L280-L349), [distinct persistent credential loading](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/credential.ts), [live read authorization](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-core.ts#L333-L342), [live observation authorization](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-desktop.ts#L172-L190), and the pinned [MCP boundary tests](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/test/mcp.test.ts).

**NOT_RUN:** v5 listener or v5 acceptance; actual Windows/Linux desktop input or screenshot, actual connector accounts, networks/public tunnels, independent Gemini scope/OAuth, mid-flight revocation, persisted credential migration, and exhaustive security testing. Injected Desktop calls prove fixture boundary wiring, not GUI automation. The cached tools/list check verifies names and order only. It does not compare complete descriptors/schemas and does not run live clients.

## Run offline

Node 24.x (tested 24.24.0), Git, Python 3.11+ with tarfile data-filter support, local Git object, trusted preinstalled exact v4 dependencies. No installation, external HTTP, shell tool, mutable user data, paid service or OAuth is used. The only filesystem access performed **as an MCP tool** is a read of the intentionally approved generated text file.

~~~sh
python3 capture-authority.py /path/to/v4-git /path/to/v4-dependency-checkout > observed.json
cmp reference-authority.json observed.json
node compare.mjs observed.json
node --test compare.test.mjs
~~~

The script materializes selected pinned files under an owned temp folder and verifies the exact lockfile and actual Vitest/MCP dependency versions. It uses a synthetic HOME, XDG paths, and test profile, allowing native HTTP only to 127.0.0.1 (and never following redirects in the HTTP helper). The pinned fetch guard is also enabled with `COMGU_TEST_LOCAL_FETCH=1`; a non-network data URL proves the setup hook arrived. This is not a system-wide sandbox. Temp state, including fixture-only tokens, is deleted; the checked-in JSON shape has no raw tokens, URLs, paths, file bytes or window records. `compare.mjs` expects sanitized independently observed projections and rejects differences; it does not authenticate how a capture was obtained. The comparator suppresses unexpected field names and mismatched values to avoid dumping arbitrary capture data.

A future v5 acceptance runner must provide both positive runtime calls and denial cases under the same synthetic scenario. It cannot populate its observations by copying this v4 capture, reusing the v4 process, or reading capabilities out of frontend declarations.
