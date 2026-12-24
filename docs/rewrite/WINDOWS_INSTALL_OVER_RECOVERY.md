# Windows install-over path authority and interruption decisions

This is a review draft and synthetic test oracle, not an installer, native
guard, execution approval, or new release gate. Source basis: the
[install-over qualification](WINDOWS_INSTALL_OVER_QUALIFICATION.md) and
verified v4.1.7 legacy layout. No native code, integration, broad deletion,
credential I/O, GitHub workflow, publishing or test-host provisioning here.

## Before a directory can become an upgrade candidate

The v4.1.7 [per-user configuration](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/electron-builder.yml#L87-L101)
uses GUID 9015b47f-b2d6-5ad6-97a3-d1b4a5e93850. Collect the independent
location/shell metadata and corresponding uninstall identity from their
fixed current-user 64-bit registry views. Know their distinct roles rather
than treating two arbitrary equal values as authority. Bounded typed
reads only; unsupported view, access error, truncation, conflicting
registration, or changing snapshot is never absence. Never execute
`UninstallString`, and do not use any registry string as a command.

| Read-only observation | Classification | Allowed follow-up |
| --- | --- | --- |
| Both exact records verifiably absent, no contradictory witness | No known v4 install | Separately review clean install; never fallback from a refused upgrade |
| Both exact predecessor records agree, bounded path is verified, exact v4 program identity and held generation witness | Candidate scope | Stage only; install and overwrite still unauthorized by this table |
| One missing, duplicate or incompatible registration, ambiguous origin, changed owner/path/file ID, foreign occupant | Refused | Leave data unchanged and report without raw paths or secret values |
| Origin or access cannot be measured; path unsupported; owner, known folder or native sharing unknown | NOT_RUN | Do not write or force a destination |

A future guard accepts only a finite local ordinary path lineage first
established by independently read filesystem facts. Any alias, reparse
component, hard-link ambiguity, non-owned/substituted candidate directory,
unverified generation, or collision with configuration/backup areas is
a refusal, not something to normalize into permission. Limit initial
adapter to independently supported locality/filesystem; don't silently
downscope Windows permissions or break the supported current install
contract. Keep exact directory/parent generation observations and required
data-capable handles for the owned operation. Reopen/revalidate after a
process restart; persisted IDs alone are not permission. Verify package
provenance, expected bounded old/new manifest, file identities and ownership,
not only the legacy display label or binary filename. Unknown extra files
are not for the installer to delete.

Primary API constraints:
- [`FILE_ID_INFO`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info)
  supplies volume + file identity for comparing **opened handles**. That is
  not a generic safe pathname, security principal, or evidence across a substituted root.
- [`CreateFileW` sharing](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)
  and [Microsoft reparse point operations](https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-point-operations)
  constrain path collection. A final-component no-reparse open does not
  brand all ancestors safe. Sharing proofs must cover the actual data
  access used; metadata-only opens are not a no-delete guarantee. Verify a
  supported operation/handle shape on the intended OS before integrating;
  if pure Win32 paths would require an unsafe release/reacquire window,
  do not perform a mutating upgrade. Do not claim protection against an
  uncooperative same-user process from this design or the current observer.
- [`ReplaceFileW` partial outcomes](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew#return-value)
  explicitly allow changed states on errors. An error or timeout is not
  proof of no effect. Do not ignore ACL merge errors or equate a single-file
  replacement with an atomic application/registry transaction.
- [`FlushFileBuffers`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers)
  concerns specific opened file buffers, and
  [`RegFlushKey`](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regflushkey)
  concerns a registry hive. Neither supplies a common commit point for
  files, registry, desktop state, power loss, and secrets. This design
  requires rereading actual observations after a restart.

## Write-ahead intent and reconciliation

Future owned coordinator, outside the NSIS entrypoint: acquire one owner
lease, verify v4 is quiescent, freeze the independent private backup and
old/new manifests, and persist one checksummed attempt-bound intent before
one reviewed operation. Give the plan and each attempt distinct bounded
identifiers and bind the attempt to direction, active surface, held generation,
expected facts and exclusive owner. Capture a native causal witness of the
observed transition attributable to that same attempt; identifiers, the
journal's intent alone, or matching end state do not create that witness. The exact future persistent format, private
permissions, crash durability of append/promotion, same-volume transitions,
step writer semantics and fixture fault injection are unimplemented. The
application data snapshot is never part of program/registry generation
replacement. Neither a user key nor an uninstall string is an authority.

In the toy model, forward order is program generation, location key,
uninstall key, Desktop link, Start Programs link. Program is OLD or NEW
only when its entire owned manifest matches; a mixture is **not** exact.
The states are an observation model, not a prescribed destructive native
directory swap. In an implementation, a step too large to reconcile needs
finer observed boundaries or refusal before it reaches an active installer.

| Observed active step | Other surfaces | Allowed decision |
| --- | --- | --- |
| Exact intended postcondition | Exact durable prefix/suffix, active intent and held scope; prior attempt may have executed **and** independent observed attribution matches the exact plan/attempt/direction/surface | Append the journal acknowledgment, advance attribution only once; **no repeat surface write** |
| Exact postcondition but never attempted, proved unapplied, or attribution absent/stale/conflicting | Any | Hold: existing state is not proof that this intent owns it |
| Exact original precondition **and** independent evidence no prior effect (never started, or fully proved unapplied with no live attempt) | Same exact neighboring surfaces | Permit a single reviewed next transition; reobserve before acknowledging |
| Exact original state but prior attempt unresolved, nonlocal change, mixed/foreign/inaccessible surface, unsupported or rebound witness, unexpected lease/backup/intent | Any | Preserve journal and backup; hold. Never reissue to learn what happened |
| All expected surfaces already proven and final state observed | Exact known configuration | Run full read-only acceptance receipt, not a runtime success claim |

A failed write or missing success record is not proof of non-execution.
“Proven unapplied” must cover every side effect of the particular step,
not merely matching bytes at one sampled path. A terminated process or
unconfirmed completion is not enough. If the return record was lost and
the whole postcondition is proven **and** the exact attempt is independently
attributed, acknowledge without rerunning the surface mutation. In the
synthetic oracle this is `ACK_NO_REPLAY`: the journal still advances and
that matters for what can later be compensated. Matching state without an
attributed attempt, or contradictory pre/post evidence, holds. Native
attribution requirements are not discharged by the synthetic IDs. This
works only after exclusive coordination and independently bounded
observations. Keep signal labels bounded; no private paths, registry
strings, handle addresses, credentials, or backup contents in CI output.

Rollback is a new explicit intent, not “rerun the old installer blindly”.
First reconcile any unsettled forward step and prove the forward lane
is settled; do not assume this from a recovered count or rollback request.
No rolling back while a forward outcome is missing or ambiguous, even
when the surfaces look locally plausible. Do not erase observed state
beyond the attributed, durably acknowledged committed prefix. With a verified prior
package/generation and independent snapshot, compensate only attributed
changes, inspect each reverse step, and restore the v4 identity and known
shortcuts while preserving original app data. An already restored exact
surface with an independently attributed reverse attempt is acknowledgment
only, not a second mutation. An unexplained restored-looking surface holds. Ambiguous program
generation or invalid backup remains held; do not report successful rollback
until a separate verified receipt confirms complete desired state. Future
native runtime proves old app can use original synthetic profile; the pure
test oracle does not establish this.

`python3 -B -m unittest discover -s scripts/rewrite/windows-install-over-synthetic -v`

The reference tables are not used by production, parse no native inputs,
and never take an action. Native path/ACL/share guard, executable NSIS
candidate and fault-injected crash recovery remain NOT_RUN.
