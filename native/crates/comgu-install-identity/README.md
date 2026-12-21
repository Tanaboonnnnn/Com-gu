# Internal Windows install handle evidence

An installer prerequisite, not an executable installer, a path selector,
a metadata scan, a migration, or an authorization grant. The crate uses the
already locked `windows-sys 0.61.2` on Windows (no new dependency package
version/process, no Tauri dependency, no network at runtime). Other OSes
have no native observation API; their tests exercise only inert facts.

A future trusted same-account coordinator must acquire three **owned**,
non-inheritable, read-only handles: the program directory's separately
validated containing directory, program directory, and ordinary unnamed
`ComGu.exe` stream. Before calling, it must independently establish
that the exposed handles are for the requested set, from an eligible local
filesystem, with compatible access/sharing, with a non-reparse path walk,
inside the intended install authority. Do not use a supplied client handle,
test-only forced destination, existing WebView cache or registry value as
proof of those conditions. This module accepts no paths, never opens any
objects itself except the current process's query-only token, and neither
reads executable bytes nor writes anything, queries the registry, starts
an installer/GUI, or changes privileges.

- Use [Win32 GetFileType](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfiletype)
  and [GetFileInformationByHandleEx](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getfileinformationbyhandleex)
  to require disk handles with defined attribute/tag, standard, basic and
  ID observations. Check [GetHandleInformation](https://learn.microsoft.com/en-us/windows/win32/api/handleapi/nf-handleapi-gethandleinformation)
  and refuse a currently inheritable handle without changing it. A disk
  handle does not by itself mean a local ordinary
  filesystem. Reparse tags/attributes, device/offline attributes, unknown or
  conflicting data, delete-pending, zero links, unexpected roles and absent
  file identifiers are fail-closed. Require a nonempty, one-link program
  file, distinct IDs, and consistent same-volume serial for the three objects.
  The [file ID semantics](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info)
  pair the 128-bit ID with the volume serial; values are not portable or
  proof of ancestry and are never serialized or logged.
- [GetSecurityInfo](https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-getsecurityinfo)
  reads the owner SID of the held object with its existing query access.
  Compare it to the current process TokenUser; no user selection, privilege
  elevation, SID disclosure or grant changes. Owner match is not a DACL or
  assurance of exclusive access; the implementation does not elevate on
  missing `READ_CONTROL` or other query failures. An impersonated context
  is not qualified by matching the process token's owner alone.
- Keep all handles alive. Require two consecutive consistent sweeps and,
  on request, observations matching the original facts. Avoid comparing
  atime. Metadata can change between calls, across objects, or after the
  second sweep; equality is **not** an atomic snapshot, historical proof,
  or a no-delete guarantee. There is no query of an opener's share mode;
  the future coordinator must prove no-delete sharing/causality independently.
  Neither this observation nor any volume ID proves child membership, stable
  pathname, approved program bytes, ownership of another install, safe commit,
  or authority to mutate. There is no fallback lookup or alternate installer.

Pure tests use only fixed invented facts in memory. The Windows-only link
check takes both function addresses without invoking them. These checks do not
run the Win32 queries or verify UAC, actual file/volume support, race handling,
installed app/profile identity, or rollback. Those remain NOT_RUN until the
[independent native fixture](../../../docs/rewrite/WINDOWS_INSTALL_OVER_QUALIFICATION.md)
is qualified.

## Read-only v4.1.7 lineage cross-check

The [v4.1.7 NSIS configuration](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/electron-builder.yml#L87-L101)
and the `app-builder-lib@26.15.7` archive pinned by its lockfile establish
the input roles. In that archive, `templates/nsis/common.nsh` sets registry
view 64 on Windows x64; `multiUser.nsh` L8–9,21–28 only obtains a custom
destination from HKCU's `Software\<GUID>` `InstallLocation`.
`include/installer.nsh` L103–129 writes the separate uninstall GUID record's
DisplayVersion, **not a second InstallLocation**. The [compatibility include](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/scripts/nsis-compat.nsh)
identifies one known competing historical uninstall record; its command is
neither a path observation nor something v5 reads, parses, or executes.
This check does not discover other installations.

In `lineage`, a separately trusted same-account native source must bind the
observed install-location record to the same transaction-local selected
handles. A changed sweep, wrong record role/view, competing record, stale
selection, or mismatched typed facts never yields consistent evidence.
Whole-key absence is distinct from a present key with a missing/malformed
required field or an unobservable query. An observed competitor key alone
conflicts regardless of its values. `NoPredecessorRecorded` requires both
whole keys verifiably absent, that competitor verifiably absent, and no
reported current selection/payload/held observations. It does not approve
clean installation.

A separate trusted current-selection binder must independently report its
current stamp for this observation: a coherent but old set is rejected
when the independently collected stamp differs, and a missing observation
cannot pass. This check does not implement or authenticate that binder or
derive freshness from matching strings. If a stale or forged stamp is
incorrectly supplied as current, a pure comparison cannot distinguish
that from a legitimately matching report; the result still carries no
authorization or action.

The reference source commit and independently verified [published outer
NSIS artifact](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7)
digest are exact Windows x64 anchors. They are **not installed payload
digests**. Like the pinned [v4 smoke](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/scripts/smoke-windows-update.mjs#L253-L286),
keep reported installed application version (ASAR package metadata)
separate from the release container. The installed `ComGu.exe` digest
and `resources/app.asar` digest have separate types; neither is compared
as an outer setup hash.

The sole expected pair is sealed in source from the
[public archive receipt](../../../scripts/rewrite/windows-v417-payload-catalog/catalog-receipt.json),
replayed by its author using the frozen recipe and independently reviewed
without rerunning the decoder.
Callers cannot supply their own expected catalog; only a private test
helper can construct alternatives. Production uses two typed digest
constants and does not include, read or parse the JSON. A test-only
byte-for-byte comparison with the checked-in receipt preserves its
limitations including publisher authentication, installed payload,
ASAR metadata version, current binding/install authority, and installer
execution all **NOT_RUN**. The archived ASAR bytes were hashed, not parsed
for a version. Even a matching installed-payload report needs the
separately observed installed ASAR version, current binder and held
observation under the correct registry scope.

The cross-check compares reports against each other and the fixed public
reference. It does not authenticate the reports, collection or signer,
read HKCU, load a manifest, hash installed data, query or accept OS handles,
start an app, or decide on installation/rollback. A trusted held-object
source and binder, supported Windows lineage, read-only collection and
actual application lifecycle are separate unimplemented or NOT_RUN
prerequisites. Matching synthetic inputs are not native evidence, an
authorization result, or a change to release policy.
