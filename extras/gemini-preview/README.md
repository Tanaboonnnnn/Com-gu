# Optional Gemini connectivity preview (Windows)

ComGu 3.3.9 includes an **opt-in** Gemini gateway. ComGu and the existing OpenAI Tunnel work as before. The preview exposes only `read_fixture`, a synthetic test read via an already approved ComGu Core root. There is no shell, file-writing or desktop tool here.

Requirements: Windows, ComGu running, Node.js 22+, an approved workspace and a Tailscale DNS name with HTTPS. The package does not install Tailscale, change tailnet policy, start a public service or move a previous runtime.

## Start

1. Create or select a small test folder and explicitly approve it as a root in ComGu. Use a straightforward ASCII alias such as `gemini-test`.
2. From the installed application's `resources\gemini-preview` folder, run PowerShell and invoke `.\Setup-Gemini.ps1 -WorkspaceDirectory 'C:\path\gemini-test' -WorkspaceAlias gemini-test -Issuer 'https://your-node.your-tailnet.ts.net' -StartAtLogon`. Omitting `-StartAtLogon` does not register startup. The setup stages a separate runtime and checks the actual Core read and rejection without credentials.
3. Review the local result before configuring Funnel. Only if no existing HTTPS service is published on this node, and after authorizing public exposure, route Tailscale Funnel HTTPS to the displayed **preview** port: `tailscale funnel --bg --https=443 http://127.0.0.1:18787` for the default port. Never publish Core or Desktop directly. Verify external HTTPS and rejection of missing and invalid auth.
4. Start **Pair ComGu Gemini Preview**. Enter the URL, Client ID and Client Secret in Gemini. Enter the distinct pairing code only in the approval screen, then select **Continue to Gemini**. The new preview does not revoke or migrate an existing connection. Do not open the shortcut repeatedly or share credentials.
5. Ask Gemini to invoke `read_fixture`. Verify the result and the unaffected OpenAI route. Check logon/restart and refresh before depending on the connection.

## Stop or roll back

Turn off 443 with `tailscale funnel --https=443 off` only if it points to this preview. Remove only the `ComGu Gemini Preview` startup shortcut and `Pair ComGu Gemini Preview` Start menu shortcut. Stop the process only after checking its executable/command and listener against the preview's deployment record. Disconnect the matching app in Gemini to stop Google from calling it. The gateway profile lives in `%LOCALAPPDATA%\ComGuGeminiPreview`, separately from ComGu and any prototype settings.

This is a connectivity preview, not a production remote coding surface. Do not enable additional tools in the public gateway.
