# Native Linux ComGu CLI readiness comparison draft

**Status:** harness synthetic tests only. On Dot Cloud, a single real AF_UNIX preflight returned `unix_control_probe_EPERM`. All product timing / CPU / PSS measurements are **NOT_RUN** (0 samples). No native CI run has been dispatched. This is one runtime slice of Phase 2 and later Phase 13, not a release gate.

## Fixed measurement surface

- Compare the CLI/Core in disconnected mode. Use a fresh private profile per sample. Profile creation via `setup --profile <fresh> --name <one-time name> --json` is **out of band**, before the clock. No settings/secrets are imported; roots are empty. v4 setup may bootstrap its own test-only Linux credential vault fallback key inside the disposable profile; it is never reported or reused, and we do not mount or read real credentials. No services are installed; no connect/tunnel/Gemini/GPT/desktop commands run. For v4.1.7 the source default is `ui.autoConnect: false`; if setup writes config, the draft rejects a nonconfirming setting. Older account contexts, proxies, DBus display settings and runtime injection environment variables are not inherited.
- The product's real `status --json` client performs the local authentication. No token is read by the harness and no live provider is contacted. Reject mismatched one-time machine name **or setup-generated ID**, non-CLI mode, non-disconnected state, or local/public MCP URL. A successful IPC reply in `starting` is not readiness. Require two `running` replies from the same owner separated by the configured poll interval; a regression invalidates the sample. The early elapsed value is retained only after confirmation.
- Process-cold means a freshly spawned owner and profile after fixture preparation, **not** first installation, system boot, or cold filesystem cache. Do not flush OS caches. Match runner image, CPU architecture, task parallelism, invocation and sampling arguments. Run comparisons sequentially on the same leased native host; for a balanced follow-up run v5 first then v4. Record build profile, runner identifier, v4 Node version, effective cores and host RAM. Raw JSON records per-sample values/settings, SHA-256 values verified before product execution, host info, successes, attempted and unattempted counts and timeout count. A single failure aborts additional attempts.
- Finish with authenticated `stop`, owner exit status zero, and no remaining live members of its private Linux process group. Setup/version/status/stop helpers have separate private groups and stdout/stderr caps of 64 KiB each. Excess output fails the sample; stderr and partial diagnostics are not exposed. Even after a helper exits zero, verify no live group members remain before reaping its leader. Emergency group SIGKILL is restricted to the group created by this harness; a helper leaving live group members invalidates the sample. Processes deliberately leaving the session are not measured/detected by this process-group method; use a runner-owned cgroup/supervisor for a stronger orphan audit.

## Metric names and limitations

| JSON field | Meaning |
|---|---|
| `spawn_to_first_authenticated_ready_ms` | Monotonic request-to-spawn start through first qualified `running` reply, including launch and polling/client overhead. Not interchangeable with internal core initialization or MCP latency. |
| `spawn_to_stable_auth_ready_confirmation_ms` | Time to second qualifying reply; includes one intentionally added poll interval. |
| `first_success_status_cli_call_ms` | Round trip including launching the `status` **process**, draining bounded output and verifying clean helper-group exit. Not an isolated socket RTT. |
| `idle_process_group_cpu_percent` | Quiet interval delta on Linux `/proc/*/stat` user+system ticks, summed across surviving group members with the same process identities. 100% is one CPU core, not full machine. No probes during idle. Does not count work by members that start and exit between snapshots. |
| `idle_process_group_pss_bytes` | One final idle proportional-memory snapshot using Linux `smaps_rollup`, summed across accessible members; not RSS, peak PSS, or full system footprint. Unavailable fields are null, not zero. |

Even-count median is midpoint. p95 uses nearest rank and appears only with at least **20 valid values** for that metric. Each stat reports its own count. End-to-end/installer/UX/MCP/GUI/remote integration, runtime crash recovery, detached helpers and non-Linux measurements are outside this draft.

## Native CI staging (do not dispatch as part of this draft)

Stage Python 3.11+, approved Node on PATH (pass the actual absolute binary), the SHA-256-verified **Linux x64 release archive**, and future compiled Rust CLI on the same unprivileged, disposable Linux runner with AF_UNIX and readable procfs. Prepare artifacts before executing; run with outbound network blocked by runner infrastructure and no real user account/profile, persistent credentials, tunnel interfaces, or desktop session mounted. This harness does not change OS network policy. See [v4.1.7](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7), source `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6` (`scripts/smoke-cli.mjs`, `src/cli/owner.ts`, `src/main/runtime/control.ts`). Verify `ComGu-CLI-linux-x64.tar.gz` against release `SHA256SUMS.txt`: `3daa5f97f18dd7208887dcda558194ba3714a5f5acc4459d931a62ad3657bcf8`. For v4, explicitly provide the cached release archive and its expected digest, the trusted Node binary and its separately pinned digest, and the expected `bin/comgu.mjs` digest `77ec1d5bf74e9afc33669c7e7f3a46e50ffdfc1c2e184e5b210d1544266d9399`. The runner must stage the trusted unpacked bundle and executable paths on read-only mounts. The harness fails closed on writable artifact mounts, checks these hashes before `version` (and thus before `setup` or `start`), and hashes the corresponding regular member from the already-verified archive as a read-only stream without extracting it. It does not unpack the bundle or independently validate every staged dependency; runner-provided staging from the exact trusted release on read-only mounts is part of the setup. For v5, require a trusted, independently supplied digest for the exact compiled native CLI. Do not derive expected digests from untrusted local files at benchmark time. The read-only verification is a prerequisite of this measurement, not a project-wide or release gate.

Future v5 must expose the same readiness/auth/ownership semantics before using this comparison; if its internal config representation differs, adapt only the profile guard without lowering the safety contract or conflating the tests.

Example native CI shell step after asset staging (no installation, no dispatch):

```sh
python3 -B -m unittest -v test_cli_readiness
# RUNNER_TEMP is the CI runner's own disposable scratch. Keep this path short for AF_UNIX.
python3 -B cli_readiness.py --cli "$NODE_ABSOLUTE" \
  --expected-cli-sha256 "$APPROVED_NODE_SHA256" \
  --node-entry "$V4_UNPACKED/bin/comgu.mjs" \
  --expected-node-entry-sha256 77ec1d5bf74e9afc33669c7e7f3a46e50ffdfc1c2e184e5b210d1544266d9399 \
  --release-archive "$V4_ARCHIVE" \
  --expected-archive-sha256 3daa5f97f18dd7208887dcda558194ba3714a5f5acc4459d931a62ad3657bcf8 \
  --expected-version 4.1.7 \
  --scratch "$RUNNER_TEMP" --runs 20 --timeout-ms 4000 --poll-ms 100 --idle-ms 1000 \
  > v4-cli-readiness.json
# Run after the matching v5 CLI contract is implemented/verified.
python3 -B cli_readiness.py --cli "$V5_NATIVE_CLI" \
  --expected-cli-sha256 "$APPROVED_V5_BINARY_SHA256" \
  --expected-version "$V5_EXPECTED_VERSION" \
  --scratch "$RUNNER_TEMP" --runs 20 --timeout-ms 4000 --poll-ms 100 --idle-ms 1000 \
  > v5-cli-readiness.json
```

Always retain the JSON and inspect `status`: a preflight environment blocker exits 0 with **NOT_RUN**, a product/measurement failure exits 1 with **FAIL**, and all requested successful runs exit 0 with **PASS**. Do not add a release rule based on this draft or promote smoke/fixture results to product evidence. Synthetic fixture uses local files only, no network and no local auth simulation claimed.
