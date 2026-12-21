# Native CLI foundation: version only

This is compiled from the main native workspace, not the developer diagnostics
fixture. Its private build target is `comgu-v5-cli-foundation`: it is not
installed as `comgu`, does not replace v4, and is not a release artifact.
There are no Cargo dependencies. It does not load Core, a desktop library or
Node; it handles OS arguments and stdout/stderr only. No profile path is
opened, canonicalized, expanded, saved or reported. There is no status route,
permission change, environment lookup, network, token, or subprocess in the
binary.

## Selected legacy invocation contract

- The first positional argument may be `version`, `--version`, or `-v`.
  It writes only the package version and one LF to stdout (currently the
  preview marker `5.0.0-dev.0`) and exits 0. Stderr is empty. This changes
  the version value, not the output shape.
- Like v4, the parser consumes `--json` and `--profile VALUE` anywhere in
  argv, ignores other arguments after the first positional command, and does
  not treat `--` as an end-of-options marker. These options do not select a
  profile or request JSON for version. Missing, empty, or `--`-prefixed
  profile values produce `Usage: --profile <path>` plus LF on stderr, exit 1,
  and no version output. A single leading dash is not rejected in a value.
- Everything outside that selected surface is unavailable. Help, no-argument
  behavior, unknown commands and all runtime/admin operations do **not** have
  v4 compatibility. The private target neither advertises those operations
  nor echoes arguments. Its constant diagnostic is stderr-only, exit 2.
  Handling an output-write failure is not a v4 contract claim.
- Alias matching needs only the fixed ASCII strings. The Rust parser keeps
  profile values opaque and rejects the ASCII `--` prefix; the Unix test
  checks non-UTF-8 values, prefixes and positional names. This does not claim
  byte-for-byte legacy decoding or validation of OS paths.

Pinned source:
[v4.1.7 argument, version, help and error dispatch](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/cli/index.ts#L39-L60)
([dispatch](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/cli/index.ts#L93-L109),
[help/errors](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/cli/index.ts#L174-L187))
and [release version constant](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/version.ts#L1-L2).

## Build-only payload

With the project-pinned Rust on a disposable worker and a pre-existing locked
dependency cache, build to private scratch. Do not install or upload it as a
CLI distribution or add it to legacy installer/update files.

```sh
export CARGO_TARGET_DIR=/absolute/path/to/private/scratch/target
cargo +1.100.1 test --manifest-path native/Cargo.toml --locked --offline -p comgu-cli
CARGO_PROFILE_RELEASE_STRIP=true cargo +1.100.1 build --manifest-path native/Cargo.toml \
  --locked --offline --release -p comgu-cli --bin comgu-v5-cli-foundation
```

Linux x64 development verification: five native subprocess test groups,
including the Unix non-UTF-8 case. A stripped default release-profile build
on Debian 13 with Rust 1.100.1 produced a **338,968-byte** dynamically linked
ELF. It uses system libc, libgcc_s and the ELF loader. This is one private
CLI-only sample, not a stable digest across toolchains, installed package size,
performance result or desktop/Core budget. This build does not establish Windows/macOS
behavior, installation, authenticated status, help, or full CLI parity.
