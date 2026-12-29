# Gemini on Windows and Linux

## Connect Gemini to an approved Windows or Linux workspace

These instructions are for the **Windows or Linux desktop build with Check Tailscale**
in Setup. They do not require a ChatGPT tunnel, Chrome extension, API key,
Node.js or the legacy preview scripts. The desktop app and the **Gemini
Custom app** are different: configure the former locally and link the latter
on the web. Use your own profile, Google account and dedicated route.

### Optional: use an existing hosted zrok v2 Reserved Name

Use a dedicated zrok v2 Reserved Name in the hosted public namespace
(`https://<name>.shares.zrok.io`). It must point only to
`http://127.0.0.1:43829` with the original Host preserved. Keep the existing
zrok share running through its own client. Do not repoint a name used by
another app. ComGu does not start, stop, or provision the provider's share,
or ask for its account token. Custom domains and the singular legacy
hostname family are not supported here.

In Setup, expand **Use an existing zrok v2 address**, choose an already
approved Gemini folder, paste the HTTPS address without a path, and select
**Verify public link and connect**. Approve the ComGu prompt only for a
name you control and a provider you trust with HTTPS traffic. ComGu sends
one credential-free HTTPS check as an ordinary HTTP client to verify that
the exact address reaches this ComGu listener. It does not verify browser
access, Reserved Name ownership or Gemini authorization. No setup values
are available until the check passes.

If the check itself receives a zrok warning, the listener closes and ComGu
offers **Open zrok page**. Review the exact HTTPS address before deciding
whether to open it. If it is your own share and your browser shows zrok's
warning, choose **Visit Share** yourself on zrok's page. Do not enter any
Gemini credentials there. Return to ComGu and choose **Verify** to perform
a fresh check; a browser visit does not count as verified. If that check
still gets a warning, sign-in page, redirect or wrong route, setup stays
closed. Browser warnings may also appear later during Gemini sign-in;
ComGu does not dismiss them.

The resulting Gemini app uses the URL ending in `/mcp` on the reserved
hostname. Changing that hostname means connecting a new Gemini app.
After you pair successfully, ComGu tries to restore this verified address
when it starts. It checks that the same pairing and workspace grants are
still valid, and performs the same credential-free check before making Gemini
routes available. No new credentials or browser window open at startup. For
an address saved by an older version, verify it once in Settings to enable
automatic reconnect. A valid existing pairing is reused. Older apps can still
read the saved address and verify it manually; they do not manage the new
automatic reconnect setting. If the share is
offline, the check fails, or the workspace grant changed, ComGu does not open
the Gemini routes; check the status or choose **Verify** again.

**Stop this zrok connection** closes the local listener and turns off automatic
reconnect; the saved address, provider share and pairing remain. Stop that
external share in zrok before reusing local port 43829 for another application. Quit and reopen ComGu before
switching from a running Tailscale connection without revoking it.
The zrok setup does not modify the existing Tailscale route or pairing.

### First read, one folder

1. In [Gemini on the web](https://gemini.google.com/apps), check **Connected
   Apps → Custom apps**. If it is missing, check **Personal Intelligence** and
   [Google's account, region, language and History requirements](https://support.google.com/gemini/answer/17209137?hl=en).
   Don't change your network to fix an unavailable account feature.
2. Put a single short, non-sensitive line of your choice in `hello.txt` in
   a new folder. In **Home → Folders** choose **+ Gemini** to add that
   folder, e.g. `projects`, or **Use both** on an existing GPT folder.
   Keep **Gemini edits** off. Check the app's Read permission too.
   GPT file access is separate. Ordinary GPT Shell commands run as your
   user and are not confined to this folder list. Do not select an entire
   home directory to share two projects.
3. In **Setup → Connect Gemini**, select the pairing folder. Use **Check
   Tailscale** with the address blank to detect the standard HTTPS issuer
   `https://<node>.<tailnet>.ts.net/comgu`. Do not type a key or append
   `/mcp` in this field. Dedicated `:8443` and `:10000` origins remain supported.
   The local port is the separate loopback
   destination on this PC; keep the suggested value only if it is free.
4. Review the detected values and **Save locally**. ComGu writes the active
   profile's route settings, not a public mapping. An **available** route
   is **not** mapped. A matching mapping is **not** proof of external access.
   If Tailscale is missing, stopped or reports a conflict, resolve that first.
5. Choose **Connect Gemini**. In the ComGu prompt review **all** proposed
   folders, their permissions and the exact HTTPS destination. Cancel if
   anything differs or you do not want this endpoint reachable from the
   internet. **Allow Gemini** starts the scoped local listener first,
   then sets up or reuses the exact authorized public route (see below).
6. Confirm an authorized route as described below before using the web form.
   If the setup code expired while waiting, generate fresh setup details
   for this unpaired client; do not mix old and new values.
7. In Gemini Web add a custom app using the fields below. After approval,
   select **Continue to Gemini**. Return to Setup and choose **Check again**.
   When a valid previous pairing is reused, keep the existing app instead
   of creating another one.
8. In a fresh Gemini chat type `@`, select your ComGu app and ask:
   *Read hello.txt in the projects workspace and quote its first line.*
   Substitute your actual folder alias. Do not include the line in the
   prompt. Compare the answer with the file and confirm a successful
   `read` in ComGu Activity. Change the line for a second test after restart.

### HTTPS route: what is and is not public

[**Tailscale Funnel**](https://tailscale.com/docs/features/tailscale-funnel)
makes a service reachable from the public internet; private Serve alone is
not a route for an external client. Check and Save do not publish anything.
For an explicitly enabled folder, the standard URL uses public HTTPS port
443 and three exact mounts: `/comgu`, `/.well-known/oauth-protected-resource/comgu/mcp`
and `/.well-known/oauth-authorization-server/comgu`. Only approve if you trust
the other apps on this origin. Tailscale must permit Funnel and HTTPS on 443.
After confirmation and local bind, ComGu uses the Tailscale service (the Windows
helper or, on Linux, the daemon Unix socket LocalAPI) to add the three mounts in one conditional update to a free or already-public
port. Private Serve, foreground 443, overlapping routes and an unavailable
protected service are not replaced or bypassed. An existing public app
mounted at `/` can coexist only if it points to plain local IPv4 HTTP, the
current route is eligible, and you explicitly confirm controlling and
trusting every app, script and service worker on that HTTPS origin.
Confirm all three named paths and their subpaths are unused; a path does
not isolate web origins. Choose Connect Gemini for that check rather than
saving first. Cancel keeps the saved settings and prior pairing. The setup
is saved only after local route checks and pairing preparation; the browser's
OAuth approval still needs to finish. On normal
Quit, ComGu removes only unchanged mounts that it created. An interrupted
session can leave a public mapping; verify Tailscale before reusing its local
port for anything else. ComGu does not remove pre-existing mappings.

For a dedicated origin and explicitly enabled Gemini folder, **Connect
Gemini** requires native approval. It then checks the bound listener's
destination, opens a hidden Tailscale session if the port is free, and
verifies the exact configuration before returning pairing details. Keep
ComGu running; there is no separate terminal. A timeout or policy error
does not authorize replacing another service. Check Tailscale sign-in,
HTTPS and Funnel permissions, then retry in Setup.

An exact persistent public mapping can be reused without changing it,
except on the opt-in root route, where pre-existing ComGu mounts are not
adopted. If a
foreground Funnel is already running, ComGu does not stop or adopt it.
If it is your own temporary command from an earlier version, stop only
that command once and select **Connect Gemini** again. The managed session
stops on normal **Quit** or **Disconnect Gemini**. Neither action removes
an externally configured mapping. Legacy bare :443 and inherited folder access
remain local-listener-only; they do not enable automatic publication.

The dedicated origin must route to the Gemini gateway at
`http://127.0.0.1:<local-port>`, including OAuth discovery and authorization,
not just `/mcp`. Never point it at Core, Desktop, a ChatGPT tunnel, Tesseract
or an unrelated process. Do not take over an occupied port. A pre-existing
route stays under its owner's control. When the service is no longer needed,
have the owner retire only this mapping so a future process on that port
cannot become publicly reachable.

### Which value goes where?

| Shown in ComGu | Destination | Common confusion |
| --- | --- | --- |
| MCP URL | Gemini Web → Custom apps → server URL | Already includes `/mcp`. Do not paste just the origin. |
| Client ID | Advanced features → Show more → Client ID | This client belongs to this setup, not your Google email. |
| Client Secret | Advanced features → Show more → Client Secret | Required with the ID for ComGu's manually issued client. Not a Gemini API key. |
| Pairing code | ComGu approval page on the exact HTTPS origin you authorized | One use within five minutes. Not a secret to enter in Gemini's client fields. |

Do not paste these values into a chat, issue, screenshot or log. **Hide details
(keep access)** only hides the fields. If the authorization page times out, start
the connection from Gemini again while the code is still valid. If the code
has expired before approval, restart pairing in Setup and use the replacement
client details together. A completed approval must not be submitted twice.

### Existing Windows profiles

Installing over an existing profile does **not** change its saved URL. To move
from `:8443` or `:10000`, select **Use standard URL (443)**. If already listening,
choose **Quit** in the tray first and reopen instead of disconnecting. ComGu
checks and saves the new address with a different local port, without changing
the folder grant. Then **Connect Gemini** and copy the new MCP URL, Client ID
and Client Secret together. Changing issuer requires fresh authorization;
your old pairing is not migrated, erased, or silently reused.

Use the active profile shown by the card. A normal clean installation uses
`%APPDATA%\ComGu`; upgrades can use `%APPDATA%\chat-on-steroids` when the
old profile has `Local State`, `config.json` or `secrets.bin`. Custom locations
may differ. Do not move secrets, duplicate the profile or put files next to
the executable. Older installers may hide the card entirely without a valid
`gemini-route.json`. Use a build with the guided setup rather than creating
files in both locations. For an unreadable file, check access before retrying.
If ComGu offers **Repair configuration**, review the replacement target.
Repair preserves a local backup of the invalid file and does not start a
public route. A linked or oversized file may require separate attention.
If you are changing the route and no longer want to keep the old pairing,
disconnect it first while its original folder selection and origin still match.

An old single-folder selection does not grant all GPT folders. Review the
selected folder's existing rights, including edits, before reconnecting.
Use **Quit** in the tray to restart the app; closing a window may only hide it.
Choose **Connect Gemini** again and confirm the same scope. A valid saved
pairing for the same scope and origin is reused without showing a fresh secret.
If the scope or origin changes, review the new approval and update the
Gemini app only when new details are issued. Do not reuse credentials from
another profile, computer or route.

### Additional folders and disconnect

- After proving the first read, add a second folder in Home. Review the GPT
  and Gemini settings separately, even when choosing both. New Gemini
  approvals start with read/search; grant Edit only where needed. Global
  permissions and read-only mode still cap what is possible.
- If Setup requests a restart, choose Quit from
  the tray, reopen ComGu and reconnect. Reconfirm the changed scope before
  using new grants. For multiple folders each tool call must name exactly one `workspace` (the alias without a slash,
  e.g. `projects`). Use a relative path inside that folder. Ask Gemini for one
  folder per call. A disabled folder must stop working immediately, even if
  an old tool list still shows it. Refresh tools after permission changes.
- To revoke a pairing, select **Disconnect
  Gemini** in ComGu and confirm the correct target. This targets the
  current listener or, with no listener, the saved pairing for the current
  profile, scope and origin. It is not a global sign-out. In Gemini Web,
  use the matching custom app's **More details → Disconnect** to unlink it too. Quitting ComGu stops the
  local listener and its managed Funnel but does not revoke a valid stored
  pair. Leave unrelated mappings alone.

### Gemini workspace protocol 1.0

Keep the existing authorized connector; refresh the tool list if it still
shows `apply_patch`. This old Gemini entry point no longer writes anything.
Reconnect only if the client requires it. ChatGPT Core keeps its own
`apply_patch` and shell unchanged. On the Windows and Linux Desktop runtime, Gemini can also queue a fixed project task or observe and operate the explicitly approved foreground window on the same MCP endpoint. It cannot issue a generic shell command. Existing fixtures remain file-only.

- `read` accepts relative or approved virtual paths. The header's `sha256`,
  when present, covers **all raw file bytes**, including a BOM or CRLF, even
  for ranged or capped reads. Do not hash the numbered text. Use `start_line`
  to continue a long file (48 KiB page budget). `find` requires Search.
- `files_patch_v1` requires Read and Edit both at approval and at use. Use
  `{ "path": "src/demo.ts", "expected_sha256": "<digest from read>", "patch":
  { "old_text": "const n = 1;", "new_text": "const n = 2;" } }`. Supply one
  unique literal snippet, not a diff or a command; line endings follow the
  file's predominant convention. The snippets together must fit 32 KiB.
- Only one existing, unlinked UTF-8 text file up to 512 KiB before and after,
  relative to the approved root. No creation, moves, deletes or absolute edit
  paths. Success returns `status: updated`, `path` and the new `sha256`.
  For multiple folders include the top-level `workspace` alias in the
  arguments as well. Read again on `PATCH_CONFLICT` or `PATCH_UNCONFIRMED`; do not retry blindly.
- The pre-edit copy is held only in memory for best-effort recovery on a write
  error. There is **no persistent checkpoint** or process-crash guarantee.
  Use Git or a local backup before editing important files.

### Check which step was reached

| Last evidence | What to check next |
| --- | --- |
| No folder offered | Opt into Gemini for that specific folder. Check the directory still exists and Read or Search is enabled. |
| No Tailscale, wrong machine or busy port | Check the local installation, sign-in and host. Pick an unused dedicated port; never displace a listener. |
| Configuration saved or listener running | Check the dedicated mapping. A local green status is not proof of HTTPS, OAuth or a file read. |
| Mapping detected but approval page does not open | Verify the intended origin and authorized HTTPS access with the route owner. Do not change GPT's tunnel. |
| Approval page opens but OAuth fails | Check the exact folder, matching ID/secret, separate unexpired code and final redirect back to Gemini. |
| OAuth accepted, no read | Select the custom app with `@`, specify the exact folder alias and relative path, and inspect Activity. |
| Local read completed | Confirm the correct line actually arrived in Gemini. A server-side success is not a delivery receipt. |

In ComGu Activity, a **Gemini tools/list** line records which workspace tools
were returned. It does not mean that Gemini invoked a tool. A **received** line
identifies an authenticated request by a local sequence number; **denied**,
**core rejected**, **core completed**, and **core result unavailable** are
different outcomes. Credentials, arguments and file contents are not part of
these event labels. No event is proof of delivery to the model. If no call appears,
check the connector, OAuth authorization and client permissions before assuming
the local file handler failed. Gemini activity does not certify ChatGPT connectivity.

A simultaneous ComGu patch against an already busy path returns
`PATCH_CONFLICT` instead of waiting or silently overwriting the other change.
Check the current file before submitting a fresh edit. This coordinates ComGu
patches in one running process, not independent editors, shell commands or other
processes. A disconnected client should also read back the file before retrying.

## Legacy 3.3.9 fixture preview only (not the workspace connector)

ComGu 3.3.9 includes an **opt-in** Gemini gateway. ComGu and the existing OpenAI Tunnel work as before. The preview exposes only `read_fixture`, a synthetic test read via an already approved ComGu Core root. There is no shell, file-writing or desktop tool here.

Requirements: Windows or Linux, ComGu running, Node.js 22+, an approved workspace and a Tailscale DNS name with HTTPS. The package does not install Tailscale, change tailnet policy, start a public service or move a previous runtime.

### Start

1. Create or select a small test folder and explicitly approve it as a root in ComGu. Use a straightforward ASCII alias such as `gemini-test`.
2. From the installed application's `resources\gemini-preview` folder, run PowerShell and invoke `.\Setup-Gemini.ps1 -WorkspaceDirectory 'C:\path\gemini-test' -WorkspaceAlias gemini-test -Issuer 'https://your-node.your-tailnet.ts.net' -StartAtLogon`. Omitting `-StartAtLogon` does not register startup. The setup stages a separate runtime and checks the actual Core read and rejection without credentials.
3. Use only an existing, separately authorized HTTPS route to the preview port. Never repoint a different service or publish Core or Desktop. Verify rejection of missing or invalid authentication.
4. Start **Pair ComGu Gemini Preview**. Enter the URL, Client ID and Client Secret in Gemini. Enter the distinct pairing code only in the approval screen, then select **Continue to Gemini**. The new preview does not revoke or migrate an existing connection. Do not open the shortcut repeatedly or share credentials.
5. Ask Gemini to invoke `read_fixture`. Verify the result and the unaffected OpenAI route. Check logon/restart and refresh before depending on the connection.

### Stop or roll back

Do not change shared routes. Coordinate retirement of any dedicated preview route with its owner. Remove only the `ComGu Gemini Preview` startup shortcut and `Pair ComGu Gemini Preview` Start menu shortcut. Stop the process only after checking its executable/command and listener against the preview's deployment record. Disconnect the matching app in Gemini to stop Google from calling it. The gateway profile lives in `%LOCALAPPDATA%\ComGuGeminiPreview`, separately from ComGu and any prototype settings.

This is a connectivity preview, not a production remote coding surface. Do not enable additional tools in the public gateway.
