# Gemini on Windows

## Connect Gemini to an approved Windows workspace

Use **ComGu desktop → Setup → Connect Gemini** on Windows. You do not need
a ChatGPT tunnel, a Chrome extension, Node.js or a setup script for this
in-app connector. The scripts next to this guide are for an older synthetic
preview, **not** the workspace connector.

**Which version am I running?** The published **v4.0.0** reads the route at
startup and hides the entire entry when the file is missing, unreadable or
invalid. In builds with **Check again**, the card appears above the ChatGPT
wizard even without a route, shows the active file path and explains what to
fix. These instructions are for Windows desktop, not the CLI, macOS or Linux.

### Before pairing

- In Home → Folders, enable one small, non-sensitive project. Choose only the
  permissions you need. Read enables `read`, Search enables `find`, and Read
  plus Edit (not read-only) enables `files_patch_v1`. Folder and permission
  changes here can also affect ChatGPT. No need to enable a shell or Desktop.
- You need a Gemini account that can add a Custom app and a **dedicated,
  already authorized** Tailscale HTTPS origin routing to the intended Gemini
  loopback port on this machine. It must serve the Gemini gateway, including
  OAuth and discovery, not just an MCP path. If you don't have that route,
  stop here. ComGu does not create, verify or change public routes. Do not
  reuse the OpenAI tunnel, Core/Desktop address, or another service's port.

### Use the active profile, not the install folder

Use **Route file for this profile** on the card when present. On a standard
installation, paste `%APPDATA%` into File Explorer. Use **one** file:

- Fresh profile: `%APPDATA%\ComGu\gemini-route.json`.
- Upgraded profile: if `%APPDATA%\chat-on-steroids` contains **any** of
  `Local State`, `config.json`, or `secrets.bin`, the app keeps using
  `%APPDATA%\chat-on-steroids\gemini-route.json`, even when the ComGu
  folder exists. An empty old folder or a route alone does not select it.

Do not move profiles, copy credentials or put the file next to `ComGu.exe`,
under `resources`, or in the preview folder. A custom user-data location can
override the defaults. Back up an existing route before editing it.

Save **gemini-route.json**, not `gemini-route.json.txt`. Use UTF-8 without
a BOM (required by v4.0.0), keep it within 4 KiB and supply **only** these
three fields. Replace all sample values with your approved settings:

```json
{
  "selectedRoot": "projects",
  "issuer": "https://sample.preview.ts.net:8443",
  "port": 56001
}
```

- `selectedRoot`: exact enabled alias from Home, **without** its leading
  slash (`/projects` → `projects`), not a Windows path. Use 1–32 lowercase
  ASCII letters, digits, dots, underscores or hyphens; start with a letter or digit.
- `issuer`: lowercase `https://<node>.<tailnet>.ts.net` origin only, up to
  200 characters. Omit the default HTTPS port (do not write `:443`); the
  only optional suffixes are `:8443` or `:10000`. No `/mcp`, trailing slash,
  query, fragment, API keys, PIN or credentials.
- `port`: the **local** destination of that route, an integer from 1024 to
  65535, not a quoted string. It need not match the HTTPS port. It must be
  available to ComGu; do not displace an existing listener.

### Check the card, then connect

Select **Check again** after saving. On v4.0.0, or if changing a route after
starting the connector, **Quit from the system tray** and reopen ComGu.
Closing the window may only hide it. Editing or removing the file is not a
way to revoke a running connection.

| What you see | Next step |
| --- | --- |
| File missing or unreadable | Check the active path, filename extension and read access. |
| Invalid route | Compare with the JSON above. Check the alias, origin and numeric port. |
| Folder unavailable or no tools | Check that the exact folder still exists, is ON and has Read or Search. Leave access off if not intended. |
| Local settings valid | Click **Connect Gemini**. This is not a test of public reachability or OAuth. |
| Cancelled or pairing failed | Nothing needs approval if you meant to cancel. Otherwise check the folder, permissions and free local port before retrying. |

1. Review the actual folder and HTTPS origin in the Windows confirmation.
   Choose **Cancel** if either is wrong. Only **Allow Gemini** authorizes
   starting the local connector.
2. For first use, add a Custom app in Gemini. Paste the **MCP URL** displayed
   by ComGu (already includes `/mcp`) and the **Client ID** and **Client Secret**
   only into their corresponding fields when asked. Enter the separate
   **Pairing code** only on the ComGu approval page at the expected origin,
   then complete OAuth. Never share these values in chat, logs, or screenshots.
   **Clear setup details** hides them; it does not revoke access.
3. After restarting ComGu, use **Connect Gemini** again. If ComGu recognizes
   the pairing for this exact origin and workspace it shows only the URL:
   keep the existing Custom app. Refresh its tools if they look stale.
4. Verify with a harmless known text file in that folder. With Read enabled,
   ask Gemini to read `hello.txt` and compare the response with its contents.
   If no request arrives, check OAuth and the existing HTTPS route separately.
   Client policies still apply.

### Gemini workspace protocol 1.0

Keep the existing authorized connector; refresh the tool list if it still
shows `apply_patch`. This old Gemini entry point no longer writes anything.
Reconnect only if the client requires it. ChatGPT Core keeps its own
`apply_patch` and shell unchanged. Gemini has no shell, image or desktop tool.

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
  Read again on `PATCH_CONFLICT` or `PATCH_UNCONFIRMED`; do not retry blindly.
- The pre-edit copy is held only in memory for best-effort recovery on a write
  error. There is **no persistent checkpoint** or process-crash guarantee.
  Use Git or a local backup before editing important files.

Quit ComGu or stop the separate HTTPS route to cut off access. To revoke a
client, remove the Gemini Custom app and retire its server-side pairing in the
local profile while ComGu is stopped. Keep ChatGPT's tunnel and credentials unchanged.

### Check which step was reached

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

Requirements: Windows, ComGu running, Node.js 22+, an approved workspace and a Tailscale DNS name with HTTPS. The package does not install Tailscale, change tailnet policy, start a public service or move a previous runtime.

### Start

1. Create or select a small test folder and explicitly approve it as a root in ComGu. Use a straightforward ASCII alias such as `gemini-test`.
2. From the installed application's `resources\gemini-preview` folder, run PowerShell and invoke `.\Setup-Gemini.ps1 -WorkspaceDirectory 'C:\path\gemini-test' -WorkspaceAlias gemini-test -Issuer 'https://your-node.your-tailnet.ts.net' -StartAtLogon`. Omitting `-StartAtLogon` does not register startup. The setup stages a separate runtime and checks the actual Core read and rejection without credentials.
3. Use only an existing, separately authorized HTTPS route to the preview port. Never repoint a different service or publish Core or Desktop. Verify rejection of missing or invalid authentication.
4. Start **Pair ComGu Gemini Preview**. Enter the URL, Client ID and Client Secret in Gemini. Enter the distinct pairing code only in the approval screen, then select **Continue to Gemini**. The new preview does not revoke or migrate an existing connection. Do not open the shortcut repeatedly or share credentials.
5. Ask Gemini to invoke `read_fixture`. Verify the result and the unaffected OpenAI route. Check logon/restart and refresh before depending on the connection.

### Stop or roll back

Do not change shared routes. Coordinate retirement of any dedicated preview route with its owner. Remove only the `ComGu Gemini Preview` startup shortcut and `Pair ComGu Gemini Preview` Start menu shortcut. Stop the process only after checking its executable/command and listener against the preview's deployment record. Disconnect the matching app in Gemini to stop Google from calling it. The gateway profile lives in `%LOCALAPPDATA%\ComGuGeminiPreview`, separately from ComGu and any prototype settings.

This is a connectivity preview, not a production remote coding surface. Do not enable additional tools in the public gateway.
