# Windows Native Home: WebView cache and next qualification

## Verified today

The [Windows x64 link-only diagnostic](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50812331737/job/156813374183)
compiled and linked Native Home at `a7ab3531a564b8df785d300673d1699450368cd1`.
Its runner verified a 5,492,224-byte AMD64 PE32+ file, SHA-256
`a7ba174e579e137895943ea4f4d5409d06d57fee266555d00c31b2cef5bdc554`.
No executable artifact was retained. This is not a measurement of installer
size, runtime memory, or startup. Actual application/WebView launch, cache
behavior, installation, upgrade, rollback, and release are NOT_RUN in this lane.

## Cache boundary and lifecycle

Native Home uses a newly created, app-owned WebView2 data directory under the
Windows-provided current-account local cache. It does not import an existing
browser or ComGu profile. Keep the ordinary-local-directory/no-reparse, same-owner,
protected DACL, and managed-override checks. If those checks cannot be satisfied,
the Home view must not use an existing profile or bypass OS policy.

WebView2 takes the directory's **path**, not a verified directory handle. Do not
treat this as binding a path against a hostile process running as the same
Windows user. Metadata-only handles also do not participate in the ordinary
data share check. The proposed source hardening changes those directory opens
to include directory-data access while retaining the no-delete sharing mode;
it is not part of the compiled revision above. Normal-user parent-directory
list access and WebView2 sharing compatibility remain unverified. See
[CreateFileW sharing](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)
and [the pinned Wry Windows backend](https://github.com/tauri-apps/wry/blob/77a538dbd176c31ea3f354ff0c80d1b698862106/src/webview2/mod.rs).

InPrivate is not a zero-disk or cleanup guarantee. The unique WebView2 directory
can remain after window or app close, and its actual disk footprint is unknown.
No cleanup of old profiles, shared Temp directory scans, or automatic recursive
deletion is implemented. Distinguish window close from WebView2's
[`BrowserProcessExited` notification](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2environment5),
which signals the environment's browser resources and data folder are released.
An owned-cleanup design must separately prove it targets only the exact
application-created data, never an arbitrary path or an active browser.

## Early runtime availability check (source-only)

Before the existing cache allocator, Native Home keeps the managed-override
check first, then calls the pinned Tauri/Wry version query only as a
success/failure hint. ComGu adds no download or network code and does not
open a ComGu or browser profile. The raw version/channel or error is not logged.
A failed query returns a fixed error before creating the new Home cache.
The approved allocation and window-creation behavior remain unchanged
when the query succeeds.

[Tauri 2.13.1 re-exports the version check](https://github.com/tauri-apps/tauri/blob/tauri-v2.13.1/crates/tauri/src/lib.rs#L209-L211).
The [pinned Wry implementation](https://github.com/tauri-apps/wry/blob/77a538dbd176c31ea3f354ff0c80d1b698862106/src/webview2/mod.rs#L2067-L2071)
uses the default system WebView2 query. [Microsoft documents](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/webview2-idl?view=webview2-1.0.4129.50#getavailablecorewebview2browserversionstring)
that it can return a preview channel and can be influenced by overrides.
The app-owned check does not certify a specific channel, version, architecture,
or successful launch. It adds one query on the allowed path because
[Tauri Runtime Wry's cached availability](https://github.com/tauri-apps/tauri/blob/tauri-runtime-wry-v2.14.0/crates/tauri-runtime-wry/src/lib.rs#L3079-L3091)
is internal and its window-creation refusal follows the app setup. If
availability changes later, actual WebView construction still has its
existing failure path. This does not add a cache cleanup guarantee.
Portable tests exercise only ordered stub results and an inert temporary
directory. Current Native Home Windows compilation, live runtime, cache
lifecycle and normal-user smoke remain NOT_RUN for this source slice.

## Minimum next smoke

Use an independently approved disposable Windows x64 machine with a fresh,
standard-user, non-elevated account, UAC enabled, a verified interactive desktop
and the supported system WebView2 runtime. Do not mount a real profile, use live
credentials, alter Windows security policy, or log raw user paths. GitHub
[stock-hosted Windows VMs run as administrators with UAC disabled](https://docs.github.com/en/actions/reference/runners/github-hosted-runners#administrative-privileges);
they were suitable for the compile-only proof but do not qualify this smoke.

In that scope, use a current exact reviewed build and verify that the window
loads only the packaged local Home origin using this new account's dedicated
cache, does not use any synthetic pre-existing profile, and that teardown is
observed for this exact WebView2 environment. Record only scoped pass/fail/NOT_RUN
observations, not personal data or screenshots. A newly authorized build/transfer
is needed; the prior executable was not retained. Packaging and v4 install-over
qualification remain separate work under the existing release policy.
