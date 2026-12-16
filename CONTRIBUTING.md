# Contributing

ComGu is a Windows/macOS/Linux beta maintained by one person. Bug reports, focused fixes and concrete improvements are welcome.

## Before a pull request

For anything non-trivial, open an issue first so the intended behavior is clear. Security problems must be reported privately through [`SECURITY.md`](SECURITY.md), not as an issue or PR.

Keep changes narrow. Preserve existing permission, identity and recovery behavior unless the issue specifically requires changing it. Avoid unrelated formatting, generated output, local debugging material and private data. In screenshots, logs and examples, replace real usernames, local paths, chat text, IDs and credentials with obvious placeholders such as `C:\Users\you\project` or `/home/you/project`.

## Development setup

Development requires Node 22+ and is supported on Windows, macOS and Linux. Desktop/computer-use is available on Windows and supported Linux graphical sessions; macOS is Core-only. Core, extension, sessions, agents and tunnel behavior must stay portable.

```sh
npm ci
npm run verify     # the same gate CI runs
npm run dev        # Electron development build
```

A behavior change should include a deterministic regression test where practical. Run the nearest focused tests while working and `npm run verify` before submitting.

## Packaging

Release packages are platform/architecture-specific:

```sh
npm run dist:x64
npm run dist:arm64
npm run dist:mac:arm64
npm run dist:linux:x64
npm run dist:linux:arm64
```

Use native runners for each platform and architecture selected for the release; source build targets do not guarantee a download for that release. A matching tag push can trigger the publish workflow; push a release tag only under that version's explicitly approved release procedure. Verify the GitHub Release itself rather than treating a Git tag as evidence of publication. Packaging downloads/stages pinned external assets and verifies their checksums, so the first packaging run needs network access. Do not claim a cross-OS package is validated merely because electron-builder can sometimes emit it from another host.

## Release README checklist

Do this for every Stable release before closing out the release task:

- Check the intended tag and source commit, then confirm GitHub Releases publishes that tag as Latest, not as a draft or pre-release.
- Match each README Desktop/CLI row to the actual uploaded asset names by OS and architecture. Keep any omitted target clearly marked with a known-good tagged older download, or mark it unavailable. Do not point an omitted asset at `latest/download`.
- Check that every download and installer script resolves to the intended tag, with `SHA256SUMS.txt` from that same tag. Verify the release payload against that checksum file and check which script/npm channels were actually published.
- Update the quick-start steps, supported targets and verification limits to match release notes and evidence. Separate local/CI checks from unverified hosted services, real user consent or in-app updates.
- Review the README links and anchors on the default branch after publication. Keep the documented release tag distinct from the source currently on that branch.

## Pull requests

Explain the root cause, the smallest behavior change that fixes it, and exactly how you validated it. Packaging/runtime changes should include a packaged-runtime smoke check where relevant.

Contributions are accepted under the MIT licence in [`LICENSE`](LICENSE).
