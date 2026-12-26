# Gemini unified MCP (Windows Desktop)

The existing Gemini custom app continues to use the same OAuth URL/client and
workspace pairing. ChatGPT Core/Desktop routing and its live permissions are
unchanged. A Gemini-side schema refresh may be needed after upgrade.

| Tool | Behavior |
| --- | --- |
| read, find, files_patch_v1 | Existing workspace-scoped contracts and file permissions. Any folder enabled for Gemini gets the same unified tool set; there is no Gemini read-only profile. |

Gemini OAuth access tokens rotate hourly; the refresh token stays stable for one year and is persisted durably with the pairing, so access-token expiry does not force a new pairing. Failed local token or authorization requests record a credential-free `reason` in `handshake-status.ndjson`.
| run_project_task | Requests native ComGu approval for an existing Node project script: test, build or typecheck. Requires the host command capability. Returns a job ID before execution. |
| job_status, job_logs, cancel_job | Scoped to the exact approved workspace and paired OAuth client; refresh tokens do not change the owner. Raw process output is withheld. |
| observe, computer | One Gemini MCP endpoint for a window-scoped PNG and guarded input. The image and interaction apply only to a foreground window locally approved for up to five minutes. The host screen/control switches remain master limits. No silent cross-window input or unrestricted shell or clipboard access. |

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

Approve Desktop only with the intended window in the foreground. Remove
sensitive data from inside that window; another window or overlay covering the
target is not a privacy safeguard. A click that is uncertain should be followed
by a new observation rather than replayed. Intentional repeated clicks are
possible with fresh observations, even on the same page.

## Evidence to collect before release

1. Existing Gemini credentials, read/find/patch, scope downgrade/revocation and
   GPT tool discovery remain compatible.
2. Native Windows: the approved task completes with the actual exit code, an
   outside-workspace canary stays unchanged, and duplicate delivery starts only
   one process. Deny and close a pending approval without launching or hanging.
3. Native Windows: observe a disposable, non-sensitive single window, act on a
   known control, and verify the original window changes while an intervening
   foreground window receives no input. An uncertain result is never retried
   blindly.
4. Live Gemini Task: repeat a harmless smoke with a fresh marker visible only in
   screenshot pixels, then verify the approved interaction separately. An MCP
   HTTP success or schema listing is not proof Gemini interpreted the image.
   Google decides whether this account and Task mode can call Custom Apps.
