# ComGu CLI runtime

## Native v5.0.2 candidate: use the separate CLI archive

For v5, use the CLI archive from the **same release** as the Desktop package,
not the v4 npm bootstrapper or one-line install scripts below. Confirm the
archive digest matches its entry in that release's `SHA256SUMS.txt` before
extracting. The candidate's expected filenames are:

| Platform | Archive | Executable inside |
| --- | --- | --- |
| Windows x64 | `ComGu-CLI-windows-x64.zip` | `comgu.exe` |
| Ubuntu 24.04 amd64 | `ComGu-CLI-linux-x64.tar.gz` | `comgu` |

Extract into an empty folder that you own. From that folder run
`.\comgu.exe version` (PowerShell) or `./comgu version` (Ubuntu);
the 5.0.2 binary prints `5.0.2`. The native CLI does not require Node.js or
an elevated install. The presence of these files in a candidate workflow is
not proof that a release has been published: use the [Releases page](https://github.com/Tanaboonnnnn/Com-gu/releases).

To inspect an existing v5 owner, launch Desktop normally, then use the **same
absolute v5 profile path** as that owner: `comgu status --profile <path> --json`.
The command uses authenticated local IPC; it does not create an owner.
`channels`, `tools`, `activity`, `profile` and `settings` are read-only CLI
views. `comgu doctor --profile <path> --json` reports the admitted local owner,
Core snapshot root count, read-only policy and configured backend. Machine identity,
credential-store health and real desktop probe are explicitly NOT_RUN. `comgu roots list
--profile <path> --json` lists only approved roots from the authenticated Core snapshot,
not Gemini-only grants; it does not change settings. Both commands refuse access if
no owner is running.
On Ubuntu `comgu start --profile <path>` can own the profile in the foreground. On Windows the CLI can query a running owner, but `comgu start`
does **not** currently start an owner: launch the installed Desktop instead.
On Linux, explicit offline owner commands use the same private profile lease and
settings validation as Desktop. They refuse while another owner holds the
profile and never start Core: `setup [--root <path>]`, `roots add <path>`,
`roots remove <alias>`, `permissions <name|read-only> on|off` and
`connect|disconnect <openai_tunnel|tailscale|zrok2>`, all with the same explicit
`--profile <path>`. Connect requires the provider to be configured already;
it saves enablement only, for the next owner startup, not a live connection.
Revoking a root never deletes its files. Windows owner configuration remains
in installed Desktop. On both platforms, `permissions` reports the running
Core's effective grants, `machine show` reports profile context with machine
identity NOT_RUN, and `service status` reports the live owner with OS service
status NOT_RUN. Legacy machine rename/clone and OS service installation are
not native CLI operations. Use explicit `start` / `stop` for owner lifecycle.

The archive smoke check verifies the host's x64 executable format and runs
`version` plus a missing-profile refusal from archive read-back in a fresh
directory. It does **not** verify Desktop installation, owner startup, a live
connection, release signing or older OS versions.

## Legacy v4 CLI (Node.js): installation

Node.js 22+ is required. The recommended public npm channel is:

```sh
npm install -g comgu-cli
```

Linux can install directly from the latest GitHub Release:

```sh
curl -fsSL https://github.com/Tanaboonnnnn/Com-gu/releases/latest/download/install.sh | sh
```

Windows PowerShell:

```powershell
irm https://github.com/Tanaboonnnnn/Com-gu/releases/latest/download/install.ps1 | iex
```

The npm package is a thin bootstrapper. It does not carry a second runtime: every install channel downloads the matching `ComGu-CLI-*` release artifact and validates it against the same release's `SHA256SUMS.txt` before activation. One-line installs are user-scoped by default and do not require root/UAC.

`comgu update` preserves the installation channel. npm installs update through npm; shell/PowerShell installs resolve the latest stable GitHub Release and atomically switch to the verified version. `comgu uninstall` removes only installer-owned program files for one-line installs and preserves profiles, credentials, approved roots, logs, and machine identity. npm installations are removed with `npm uninstall -g comgu-cli`.

The standalone CLI owns the same Core connection lifecycle as the Desktop app without importing
Electron or browser-only Goal/session/agent machinery into its baseline status/admin path.

## Runtime profile

`RuntimeProfile('cli')` is the policy authority. Core connection/config/machine identity are
available; browser, session, Goal and agent Runtime Features are not. Platform Desktop capability
adapters are loaded only when the configured permission and host require them.

The local control socket/pipe remains the administrative interface for `status`, `connect`,
`disconnect`, `reload` and `shutdown`. `comgu status --json` talks to the already-running owner; it
does not start a second runtime.

## Durable Run status

The CLI owner lazily loads the Node-only Durable Run module the first time status needs it. Status
returns bounded control metadata only: run id, objective, state, checkpoint/reason, timestamps,
operation receipt metadata and the current recovery action. It does not return transcript or tool
payloads.

The CLI can report `waiting`, `suspended` or `needs-reconciliation`, but it does not drive browser
continuations. `needs-reconciliation` means an earlier mutation may already have happened; do not
repeat it merely because the previous transport acknowledgement was lost.

## Verification

`npm run cli:build` builds the standalone package. `node scripts/smoke-cli.mjs --dir <package-dir>`
checks owner startup/status/shutdown and rejects emitted CLI bundles that contain Electron/browser
startup machinery. Runtime import audits additionally keep Goal/agents out of the eager Desktop
graph when those features are disabled.
