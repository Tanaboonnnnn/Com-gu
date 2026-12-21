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
