# OpenAI tunnel-client: installer-supplied dependency

Restores the upstream release v4.1.7 already pinned in
`scripts/fetch-tunnel-client.mjs`: [OpenAI tunnel-client v0.0.12](https://github.com/openai/tunnel-client/releases/tag/v0.0.12).
Annotated tag object: `5cdcc62932cbf21bd94c4321ab337b0ede51103a`;
peeled upstream source commit: `881c9a8fed7cccbe6607cd419863bbca506b8215`.
Checksums and measured byte lengths for the original ZIPs, every upstream member
and final package member are in `scripts/rewrite/openai-provider-v0012.json`.
Only original matching-platform binaries are shipped; they aren't run to stage or verify them.

| x86-64 target | ZIP bytes | tunnel-client bytes | cloudflared bytes | sidecar manifest | notices bytes | Full added payload bytes (uncompressed) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ubuntu | 26,484,720 | 20,476,066 | 38,985,263 | 1,038 | 254,133 | 59,716,500 |
| Windows | 26,603,136 | 21,031,936 | 39,072,256 | 1,038 | 257,318 | 60,362,548 |

The two Linux helper ELF64 x86-64 files are static (no PT_INTERP/PT_DYNAMIC).
Windows files are PE32+ AMD64. These are dependency payload sizes, not full
installer sizes or memory measurements. OPENAI provider account/network integration
is **NOT_RUN**. Package integrity is not proof of a live successful connection.

Setup finds the pinned bundle next to the installed Windows desktop or under
`/usr/lib/comgu5/provider` on Ubuntu. A verified bundled helper requires native
owner confirmation; configuring a credential stays disabled. No automatic tunnel
on fresh install, no API/credentials in an installer, and no PATH discovery or
runtime downloader. Existing explicitly selected custom configuration uses the
native picker when reconfigured. Existing deliberate separate Desktop tunnel ID
is unchanged. A damaged installed bundle must be repaired.

Every packaged launch verifies the four platform-specific members and rejects
scope overlap with MCP folders. The Linux system-owned chain must be immutable
to non-root users; the Windows process holds verified member handles without
write/delete sharing. Owner-selected custom executables are not advertised as
publisher-verified. Changing an approved folder is checked again before
supervised relaunch. The binary receives credentials through the existing child
environment only; packaging never contacts the public endpoint.

The complete original LICENSE, NOTICE, dependency license inventory and SPDX
document are retained as titled byte-preserving sections of
`openai-provider-notices.txt`. See [upstream deployment documentation](https://github.com/openai/tunnel-client/blob/881c9a8fed7cccbe6607cd419863bbca506b8215/docs/deployment/cloudflared.md):
the supported release uses the adjacent pinned cloudflared executable by default.
An independent Cloudflared Quick Tunnel remains a separate owner-authorized
feature; installing this companion never enables that service.
