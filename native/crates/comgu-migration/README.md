# V4.1.7 Config Dry-Run Candidate

Test-only inputs; isolated Rust implementation; no engine integration. This is one
development step toward Phase 15, not first-launch import or a release gate.

## Interface and non-authority

`assess(LegacyInput)` returns either no supplied legacy evidence, an existing-profile
recovery reason, or a projection. The caller must supply prior-profile evidence from
another component: "no evidence" is **not** proof that production may create identities.
For an existing profile with missing JSON the result is recovery, not fresh-install
defaults. A caller must not represent a file-read error or uncertainty as confirmed absence.

Within the projected fields, independently report the stored Core enabled preference
and the Gemini mode, carry all 13 stored capabilities separately from the read-only
capability ceiling, and preserve prior route/pairing *evidence labels* unchanged. The
projection exposes root ordinals only, not reusable identities. An old Gemini root with
no explicit mode cannot become a Gemini grant; an enabled route-selected root can carry
the label `LegacySelectionNeedsVerification` pending a separate validated workflow.
An explicit disabled Core root may still have Gemini read/edit. An Edit label is a
stored request and never implies the global edit ceiling is true.

No output includes host paths, root names, IDs, endpoint URLs, credential contents
or parser error strings. It cannot inspect an OS or open files, a secret store, start a
tunnel, initiate pairing, create secrets, authorize a GUI action, or send network requests.
The pipeline has no startup hooks. Caller-supplied prior-active labels are still inert
even when config is valid; there is no active or live-paired outcome. No claim that the
assessment validates identity or can automatically resume routes, including after a copy.

## Boundaries

- Explicit ceilings: at most 512 KiB, 32 nested levels including the top-level container,
  and 32 roots. The depth scan ignores brackets in strings, and the root visitor stops
  allocating roots at the limit. The byte cap is an engineering input limit for this
  slice, not an existing v4 limit. It does not substitute for bounded file reads upstream.
- JSON must be valid UTF-8 without a BOM, contain one value, and validate before typed
  assessment. Required config sections are objects except the roots array. Known duplicate
  fields, including escaped key spellings, are rejected. Typed optional fields distinguish
  explicit null (unsupported shape) from omission. Unknown fields are inert.
- Assesses the parts of the v4.1.7 config needed for this slice. It checks the projected
  fields, the required tunnel/UI envelopes and selected known member shapes, but does
  **not** fully validate or preserve UI preferences, dormant/unprojected sections,
  old compaction defaults, secret store, release migrations, or provider-specific files.
  No filesystem path normalization, ACL check or root identity verification is attempted.
- V4 historically repairs reserved and duplicate names. This slice instead returns
  recovery for ambiguous root identity: a later dedicated migration step must perform any
  exact repair safely without creating grants. Future token-defaults revision is distinct
  from JSON syntax errors; it is **not** a general ComGu config version.
- The exact v4 contract evidence is pinned to
  `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`: see `src/main/config.ts`,
  `src/shared/types.ts`, `src/shared/gemini-roots.ts` and
  `src/main/gemini-setup.ts` there. The shared synthetic settings fixture is
  `native/tests/reference/migration/fixtures/v4-settings.json`; the candidate test uses those exact bytes.

## Verification

From this directory on an approved build machine with Rust and the pinned crates already
cached, run:

```sh
cargo test --offline --locked
cargo fmt --check
cargo clippy --offline --locked --all-targets -- -D warnings
cargo check --offline --locked
```

Verified Debian 13 x86_64 on Rust/Cargo 1.100.1. RED: contract tests could not compile
against the missing API. GREEN: 16/16 offline test cases and fmt, clippy, check PASS.
Examples are synthetic and unconnected to any real profile. Mac/Windows,
platform/installer behavior, real config import, migration ownership/rollback,
legacy credential store, live providers and v5 end-to-end are NOT_RUN.

Direct dependency pins: serde 1.0.228 (standard default + derive), serde_json 1.0.157
(standard default only). Cargo.lock pins checksums of both and their transitive packages.
Only official crates.io was used, for build setup. No dependency vendoring. Parser
recursion limits remain enabled and no feature disabling them is selected.
Do not copy the private build cache or compiled output into a packaging build.
