# Gemini unified MCP (Windows and Linux Desktop)

The existing Gemini custom app continues to use the same OAuth URL/client and
workspace pairing. ChatGPT Core/Desktop routing and its live permissions are
unchanged. A Gemini-side schema refresh may be needed after upgrade.

On Linux the same connector runs through the installed Tailscale CLI and the
daemon Unix socket LocalAPI (`/run/tailscale/tailscaled.sock`,
`/var/run/tailscale/tailscaled.sock`, `$XDG_RUNTIME_DIR/tailscale/tailscaled.sock`,
or `COMGU_TAILSCALE_SOCKET`); no Windows helper is used. Project tasks run with
system-installed Node/npm in the approved folder.

| Tool | Behavior |
| --- | --- |
| read, view_image, find, apply_patch, files_patch_v1 | The same workspace-scoped contracts and host file permissions as ChatGPT Core. Any folder enabled for Gemini gets the same unified tool set; there is no Gemini read-only profile. `find` is the search fallback when command execution is off. |
| exec_command, write_stdin | The same terminal tools as ChatGPT Core, bounded by the host command permission and the pinned folder. Long-running sessions return a private `terminal_handle` for continuation. |
| run_project_task | Requests native ComGu approval for an existing Node project script: test, build or typecheck. Requires the host command capability. Returns a job ID before execution. |
| job_status, job_logs, cancel_job | Scoped to the exact approved workspace and paired OAuth client; refresh tokens do not change the owner. Raw process output is withheld. |
| observe, computer | The same observe/computer tools ChatGPT Desktop registers, gated only by the host screen/control/clipboard permissions. There is no separate Gemini consent dialog or time-limited grant. |

Gemini OAuth access tokens rotate hourly; the refresh token stays stable for one year and is persisted durably with the pairing, so access-token expiry does not force a new pairing. Failed local token or authorization requests record a credential-free `reason` in `handshake-status.ndjson`.

One ComGu route (Tailscale or zrok) serves up to eight Gemini accounts at the same time. Each account is its own confidential OAuth client with its own Client ID, Client Secret, one-time pairing code, access token and refresh token; the first account stays in the original pairing fields so existing profiles keep their pairing after upgrade. Choose **Add Gemini account** in Setup to arm another account without revoking the ones already paired; a ninth account is refused with `GEMINI_PAIRING_LIMIT`. **Disconnect Gemini** and **Stop this zrok connection** still revoke every account on that route.

A route belongs to its primary folder — the folder selected when the route was created. Ticking or unticking Gemini on other folders takes effect on the active connection immediately: the served workspace list is refreshed in place, so the new folder appears in Gemini without re-verifying, re-pairing or restarting the route. Disabling the primary folder itself still ends the connection and needs a new Verify. The pairing file is keyed by the primary folder and issuer; an older exact-set pairing file is migrated on first use so the same OAuth client and tokens keep working.

Gemini Web's MCP host currently drops non-text content blocks from tool results, so the PNG
returned by `observe`/`view_image` does not reach the model there even though ComGu sends it.
The text half (frameId, window details, element refs) still works for `click_ref`/`set_value`.

Use one unique request ID for a new job. If the network fails after submission,
reuse the same ID and arguments to recover the original receipt; this is not a
new execution. Status distinguishes awaiting approval, blocked, running,
cancelling, cancelled, succeeded, failed and interrupted. A restart reports
interruption instead of restarting a previous job. Receipts are retained for a
bounded period; do not assume a missing old receipt means nothing ran.

Project tasks use ComGu's existing Windows MXC backend without fallback, with
preinstalled Node from the trusted runtime location. There is no dependency
installation or implicit host prep. A project needs its dependencies already
installed; scripts that need outbound network or external paths may not work
inside the sandbox.

Desktop tools follow the same host permissions as ChatGPT Desktop: screen for
`observe`, and control/clipboard for `computer`. There is no per-session Gemini
consent dialog. A click that is uncertain should be followed by a new
observation rather than replayed. Intentional repeated clicks are possible with
fresh observations, even on the same page.

## Evidence to collect before release

1. Existing Gemini credentials, read/find/patch, scope downgrade/revocation and
   GPT tool discovery remain compatible.
2. Native Windows: the approved task completes with the actual exit code, an
   outside-workspace canary stays unchanged, and duplicate delivery starts only
   one process. Deny and close a pending approval without launching or hanging.
3. Native Windows: observe a disposable, non-sensitive window, act on a known
   control, and verify the original window changes while an intervening
   foreground window receives no input. An uncertain result is never retried
   blindly.
4. Live Gemini Task: repeat a harmless smoke with a fresh marker visible only in
   screenshot pixels, then verify the approved interaction separately. An MCP
   HTTP success or schema listing is not proof Gemini interpreted the image.
   Google decides whether this account and Task mode can call Custom Apps.
