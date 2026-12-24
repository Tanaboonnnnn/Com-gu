# Locked Windows source materializer (offline Linux only)

This is an excluded source-only transport helper for the independently reviewed locked compile-v2 specimen. It does **not** build, launch, publish, extract archives or configure a runner. No dependency or application binary enters the GitHub All text upload. Do not include the older unlocked specimen. Windows build and runtime remain **HOLD / NOT_RUN**.

## Exact transport / invocation

Stage exactly these eight accepted UTF-8/LF byte-for-byte source files plus the original checksum ledger in a folder distinct from this tool/docs:

```
Cargo.lock
Cargo.toml
SOURCE.SHA256
assets/index.html
assets/styles.css
build.rs
src/launch_lock.rs
src/main.rs
tauri.conf.json
```

Use the existing full 831-byte `SOURCE.SHA256` unchanged, digest `1e419402e9f42455b20633957c3adfa59b610cd4f473ae3501b3731575167ffd`. It intentionally lists the two binaries although they are not in the text staging surface. Any missing/extra file, bytes change (including CRLF), symlink/hardlink/nonregular file or hash mismatch is a refusal. The logo is supplied only by the distinct approved checkout's regular `artwork/comgu-logo.jpg` (existing Git blob `3895a5018e60619be2bd3118ea85d3d4003f35ca`, 4,666 bytes, SHA-256 `f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5`), never from a transported source path. The ICO is the script's fixed, strictly decoded and canonical Base64 literal, whose 1,150-byte decoded SHA-256 must be `f1197131639d6435dba0bdbcc26a0cf507faac30e1d155b63db8e410d72eb8b1`. Both are also checked against the pinned original ledger.

On approved non-root Linux, use a verified Python 3 interpreter independently of the repository, and three explicit absolute paths:

```sh
python3 -I -B materialize.py "$TEXT_INPUTS" "$APPROVED_CHECKOUT" "$DISPOSABLE_PRIVATE_PARENT"
```

`DISPOSABLE_PRIVATE_PARENT` must already exist on the approved local non-repository scratch filesystem, be owner UID and exactly mode 0700, not nested in either input, not have an ancestor that is a Git worktree, and have no `locked-windows-source` child. No environment or profile directory is inferred. A fresh exclusive `locked-windows-source` child gets exact 0700 directories/0600 regular files, ten exact files then verified manifest last, all independently read back before the fixed success receipt `MATERIALIZED_SOURCE_ONLY 10`. No reported source paths. A fixed `MATERIALIZE_SOURCE_NOT_VERIFIED` exit 3 never authorizes a consumer. Validation failure before output creates nothing. An interrupted write can leave bounded private partial files; do not reuse them, take a fresh authorized owner-only parent. The helper does not remove files or overwrite previous output. This tool assumes normal trusted local POSIX storage and no adversarial same-UID writes/privileged mount swaps; it is not a general sandbox, Windows stager, credential tool or a license report. Keep materialized source outside the Git tree and out of CI uploads; the eventual approved builder must validate it again.

## Verified evidence

- `materialize.py` SHA `79d3bf4e2dc41168e6c1663b55d14fb4a98b79733bf43329ca98852e475e6de0`; `test_materialize.py` SHA `a625cac7c2d6a230c7c501718cca2a7510be15b5bdbc1c18e189738fe224a0b2`.
- Eight local synthetic tests passed, including source/manifest/logo tampering, injected Base64, unexpected binary, FIFO, symlink/hardlink, insecure or repository output parent, occupied output and redacted argument rejection. A second read-only verification using the real checked-in tracked logo reproduced all ten exact original file bytes and original ledger; isolated temporary data was cleaned by the test harness. The host's global workspace has an outer `.git`, so the synthetic output anchors were fresh private ephemeral directories outside it; the no-repo restriction was not waived.
- Current documented GitHub All `push_files` exposes textual path/content only. A distinct connector advertises Git Data blob base64 and tree mutations but is **not** the approved transport here; none used. No actual push, GitHub/CI operation, dependency acquisition or Windows execution occurred.
