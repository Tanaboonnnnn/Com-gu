# Gemini connector parity with ChatGPT (2026-12-27)

## Decision

The product owner directed that the ComGu Gemini connector expose the same
tools as ChatGPT — Core and Desktop in one connector — with the same
permission model. There is no Gemini-only extra approval: folder sharing,
permission toggles, read-only mode and owner revocation apply equally to
ChatGPT and Gemini.

## Surface

`ComGu Gemini` (`/mcp/gemini/<token>`, OAuth gateway `/mcp`) is one combined
surface with the Core tool set (`read`, `view_image`, `find`/`apply_patch`,
`exec_command`, `write_stdin`) and the Desktop tool set (`observe`,
`computer`). It uses the same Core backend, host capabilities, core owner
authority and live desktop authority as ChatGPT. The separate Gemini command
service, Gemini edit backend (`files_patch_v1`), Gemini read/find tools and
Gemini desktop grant were removed.

## Grants and pairing

- Approved folders have one shared `chatgpt` sharing flag; `folder_share`
  toggles it for both connectors.
- The Gemini gateway grant digest (`Settings::pairing_scope` /
  `live_gateway_grant`) covers the shared folder and permission scope. Any
  change rotates the Gemini route token and invalidates old OAuth pairings.
- OAuth pairing/PIN, route tokens, loopback-only listeners and the withheld
  result behavior after revocation are unchanged.
- Legacy Gemini-only profile fields (`gemini`, `gemini_command`,
  `gemini_desktop_enabled`, ...) parse and validate but are inert and stripped
  on edit.

## Revocation

After authorization loss, the gateway proxy withholds results using the same
data-free receipts for every tool: `apply_patch` reports only a confirmed
applied/unconfirmed status, `exec_command`/`write_stdin` report a withheld or
unconfirmed command receipt, file reads return `TOOL_DISABLED`, and desktop
actions return `OUTCOME_UNCONFIRMED` without replay.
