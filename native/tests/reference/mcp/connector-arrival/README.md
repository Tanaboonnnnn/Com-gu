# ComGu v5 developer-only connector arrival contract

**What this fills:** existing v5 Phase 5 admission/discovery and Phase 10 provider-map/Stop classifiers do not distinguish *a configured route*, *an observed arrival on that particular route* and *successful tool execution*. A rewritten setup card must not show Desktop verified because Core was visited, count its own startup ping, or let a late callback from an old endpoint color a reconnected route. This fixture is not a listener, provider, configuration store, or public protocol change.

## Evidence and scope

- Exact tagged legacy [v4.1.7 commit 11bcbf23](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6): [Core/Desktop arrival clocks](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L166-L209), [qualification ordering](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L392-L424), [endpoint start resets arrival](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L279-L295), [existing credential identity preserved on reload](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/credential.ts#L9-L34), [global vs per-surface setup status](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/connection.ts#L144-L205), [legacy boundary tests](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/test/mcp.test.ts#L794-L884), and [Gemini independence tests](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/test/gemini-core-boundary.test.ts#L66-L79).
- **Source-derived reference**: the v4 process/listener and its tests were not executed here, to avoid acquiring a localhost listener, URL bearer values or real configuration. v4 counts a transport admitted request at the actual MCP path (before body/handler acceptance), not self-tests, tunnel startup probes, protected resource metadata, rejected paths, or Gemini workspace activity. The global signal may use either active surface, but a surface never borrows the other one's. Arrival alone does not prove successful tool invocation, authorization, public reachability or client identity.
- Exact native inspection head [4da0a9c](https://github.com/Tanaboonnnnn/Com-gu/tree/4da0a9ceb902cfa06853fbf2542a34a223957671). The Cargo manifest uses existing repository-relative `comgu-profile`, `comgu-local-control`, and `comgu-mcp-admission` crates. Build under `native/tests/reference/mcp/connector-arrival/` in a staged checkout; there are no vendored crate copies. Actual **Linux ProfileLease** acquisition, ownership contender and reacquisition are exercised; status consumes the existing pure `Method::Status` type and observation consumes the existing `Surface` and `Purpose` types, **not** credential/path checks, authentication/IPC parsing, a tool dispatch system or provider code.
- Synthetic stable route IDs are distinct nonzero integers and never appear in status. Owner-held observation incarnation is volatile and non-serializable; old/other-owner markers, mismatched surface/route ID, unconfigured Desktop and nonqualifying origins cannot mark a card. Same configured IDs are held across stop+explicit reattach, while arrivals clear. Owning the local profile by itself confers neither an arriving request nor tunnel readiness. Stopping observation retains the actual profile lease until its owner is dropped; no subprocess or provider is ever started.
- This is a conservative **active-only presence projection** (stopped/unseen/seen), not legacy wall-clock timestamps. v4 clears its counters at fresh start and masks stale public URL reports when disconnected; this fixture also withholds old observation flags while stopped. No compatibility assertion about v4's historical disconnected clock values. Non-Status enum values cause no operation and cannot start or stop anything. A consumer must ensure the real current owner and authenticated local status reader before displaying data, and provide typed facts from the validated transport callback, **not** headers/body supplied by a caller.

## Verification and remaining work

- RED: four integration tests failed with the non-observing stub. GREEN: **4/4** actual Linux x86-64 tests with a real locked disposable profile, Rust 1.100.1; fmt and strict Clippy. Cases include independent Core/Desktop presence; PRM/self/startup/Gemini/refusal/wrong identity not counting; stop retaining the profile lease and reattach retaining identity but not flags; a fresh profile owner ignoring the prior marker and non-status operations doing no work.
- The Rust tests require an explicitly supplied, fresh empty, canonical, effective-user-owned mode-0700 directory through `COMGU_ARRIVAL_FIXTURE_ROOT`. No ambient TMPDIR fallback. The tests only create private uniquely named children and do **not** unlink the profile lock or remove the child directory on any path. An outer disposable harness owns teardown of its newly created parent only, after the test process exits. The positive run confirmed all four lock pathnames still existed before this outer teardown. The anchor discipline is a fixture prerequisite, not an OS sandbox or claim of protection against a same-account actor replacing paths.
- The reconnect test now checks Desktop-first contributes to global `any` without stamping Core, then verifies both independent marks reset on same-identity reattach.
- No external crate version/source/checksum change. One direct test-only rustix 1.1.6 pin (already transitively locked) checks current effective UID. No production package or code has changed.
- **NOT_RUN:** v4 runtime replay of these observations, product status/auth/IPC and installed UI, persistent connector credential/URL migration, provider open/close or forwarding, actual Dotmai/Gemini/OpenAI/Tailscale/zrok accounts, real network, timestamps, tool outcomes, other OSes and 1.89 compile. This does not prove a connector can connect publicly. No release gate was added.

From the reference fixture directory inside a disposable checkout, with official cached crates:

~~~sh
python3 verify-pins.py /path/to/existing-comgu-git /path/to/staged-checkout
python3 - <<'PY'
import os, subprocess, tempfile
with tempfile.TemporaryDirectory(prefix="comgu-arrival-test-") as private:
    env = os.environ | {"COMGU_ARRIVAL_FIXTURE_ROOT": os.path.realpath(private)}
    subprocess.run(["cargo", "test", "--offline", "--locked", "--all-targets"], env=env, check=True)
PY
cargo fmt --package comgu-connector-arrival-fixture --check
cargo clippy --offline --locked --all-targets -- -D warnings
~~~

Export only files allowed by SHA256SUMS plus the manifest. Do not export hidden caches/test data.
