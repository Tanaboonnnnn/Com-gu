# Gemini custom apps: desktop pairing compared with Tesseract

## What the source establishes

The common pattern is **one separate gateway, one manual OAuth client, and
one additional, short-lived user approval**. Do not copy a Tesseract address,
token or pairing code to ComGu. Each computer and profile supplies its own
settings, folders, origin and credentials.

| Item | Tesseract | ComGu for Windows | Where it goes |
| --- | --- | --- | --- |
| MCP URL | v1.0.1 normally uses `https://<node>.ts.net/tesseract-gemini/mcp`; the older rc.2 route used `:8443/mcp`. | A guided route uses `https://<node>.ts.net:8443/mcp` or `:10000/mcp`, exactly as displayed. The **HTTPS origin** field itself has no `/mcp`. | On the web: Gemini Settings → Connected Apps → Custom apps → add an app. Paste only the full MCP URL here. |
| Client ID | Created by Tesseract when a new pairing is necessary. | Issued by this ComGu profile for a new manual pairing. | Expand **Advanced features → Show more** and use the OAuth Client ID field. |
| Client Secret | Returned with that client, not a Google password. | A different value from the short-lived pairing code. Never included in the route file. | Use the Client Secret field in the same Gemini dialog. Never place either credential in the URL or the chat. |
| One-time pairing code | Enter it on the **Tesseract** approval page within five minutes. | Check the approval page belongs to the **ComGu** HTTPS origin you just selected. Enter the code there within five minutes. | This is not a Gemini settings field. Review permissions, finish approval and return to Gemini. For an expired code, recheck the status, hide old details and request a new pairing if still needed. |

Google controls which accounts have Custom apps; ComGu neither asks for a
Google password nor enables the feature. Google also documents automatic
client registration, but the desktop flow here already creates a manual
client. Omitting the client fields is not equivalent to this flow.
A resumable authorization returns the MCP URL without a new PIN or secret.
Hiding details is not revocation.

## Route ownership and evidence

- Tesseract's v1.0.1 source checks the route, binds the private gateway
  first, then manages only its own eligible paths and can resume a pairing.
  Its old 8443 setup is not a reason to overwrite an occupied port.
- In ComGu, enable one safe folder for Gemini in **Home → Folders**,
  review the folder selection in **Setup**, check Tailscale and save
  locally. The app uses the active profile, including an existing legacy
  profile. A folder enabled for ChatGPT is not implicit consent to share
  it with Gemini. Review the full set of folders and permissions when
  confirming changes in the Windows dialog.
- **Check Tailscale** and **Save locally** never publish a route.
  **Connect Gemini** asks for native permission to expose the exact
  dedicated endpoint. After binding the authenticated loopback listener,
  ComGu rechecks the mapping, then opens a hidden foreground Tailscale
  session on a free port or uses an exact persistent mapping read-only.
  It verifies the mapping before issuing credentials or resuming a pair.
  No shell or terminal is required. An existing manual foreground session
  belongs to its owner and is not adopted. Stop only your own old command
  once, then reconnect. An inherited local-only profile or legacy :443
  mapping does not opt in to publication. No unrelated port is reset.
- Keep ComGu running. **Quit** stops the app's own Funnel and listener
  without revoking the pairing. **Disconnect Gemini** also revokes it.
  A pre-existing persistent mapping remains under its owner's control.
- Local settings, a listener, a matching Funnel configuration, a valid
  OAuth grant and a successful file read are different observations.
  Use **Check again**. Put a harmless, uniquely identifiable line in
  `hello.txt` in the approved folder. In Gemini, type `@`, select the
  custom app, request `/<folder>/hello.txt` and compare the answer with
  that line. Check Activity and the read indicator. The indicator means
  a read was recorded, not necessarily that particular sample or account.
  A mock client, local probe or green build alone does **not** demonstrate
  a live Google request.

This comparison is based on code and provider documentation, not a claim
of a new live Google login, public routing test or Windows installation.

## Primary references

- Tesseract v1.0.1: [desktop fields](https://github.com/Tanaboonnnnn/Tesseract/blob/v1.0.1/app/apps/web/src/components/GeminiAccess.tsx#L67-L73), [gateway and reuse](https://github.com/Tanaboonnnnn/Tesseract/blob/v1.0.1/app/apps/server/src/gemini/control.ts#L85-L115), [route selection](https://github.com/Tanaboonnnnn/Tesseract/blob/v1.0.1/app/apps/server/src/gemini/funnel.ts#L19-L32), [upgrade notes](https://github.com/Tanaboonnnnn/Tesseract/blob/v1.0.1/docs/GEMINI_TAILSCALE.md).
- [Earlier Tesseract flow](https://github.com/Tanaboonnnnn/Tesseract/blob/v0.6.8-rc.2/docs/GEMINI_TAILSCALE.md).
- ComGu: [desktop pairing](../extras/gemini-preview/desktop-pairing.mjs), [expiration and registration](../extras/gemini-preview/pairing.mjs), [local setup](../src/main/gemini-setup.ts).
- Google: [Custom apps](https://support.google.com/gemini/answer/17209137?hl=en), [manual and dynamic registration](https://developers.google.com/connected-apps/mcp/dev-mode/usage).
- Tailscale: [Funnel](https://tailscale.com/docs/features/tailscale-funnel), [foreground CLI behavior](https://tailscale.com/docs/reference/tailscale-cli/funnel).
