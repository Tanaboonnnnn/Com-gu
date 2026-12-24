# Native rewrite: synthetic v4.1.7 migration inputs

This is **build/test-only** material. There are no production imports, actual accounts,
account directories, secret keys, tokens, remote requests, package installs or services.
Do not copy test files into a real profile. Do not bundle this harness or Node in v5.

## Reproduce

Use a checkout whose local v4.1.7 tag resolves to
`11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`, its lockfile-compatible
preinstalled test dependencies (esbuild and zod), Node 24, Git and tar. From this directory:

```sh
COMGU_V4_REPO=/path/to/Com-gu COMGU_TEST_MODULES=/path/to/Com-gu/node_modules node --test --test-concurrency=1 pinned.test.mjs
```

The suite verifies the tag, reads tracked code from the exact **commit object** and checks
the two dependency versions against its package lock. Each run creates and removes its
own private synthetic subdirectory next to the suite. It neither builds in nor writes
to the supplied checkout. Set the two variables independently if deps are in another tree.
The suite is not an installer, not a new release gate and does not validate tool provenance.

## Reuse as v5 first-launch test data

- `fixtures/v4-settings.json`: exact field spelling, Thai locale, intentionally selected
  light theme, privacy screenshot preference, separate desktop/core tunnel IDs, stored
  edit capability, global read-only ceiling, four independent root-grant combinations.
- `fixtures/matrix.json`: 15 scenarios. `import` and `publishedCredentials` are
  **v5 acceptance expectations**, not claims that the new engine ran.
- `fixtures.mjs`: call `materialize(privateSyntheticTestParent, rule)` with a row from
  the exported matrix. It produces real disposable fixture files, separate physical
  roots and an isolated empty clean-control directory. The injected fake bearer values
  are public constants, fit the v4 parser and never correspond to any live service;
  opaque key/vault placeholders are intentionally **not decryptable**.
- `pinned.test.mjs`: source-level v4 characterization on those **same** inputs.
  The active-route special case deliberately uses the original v4 writer to materialize
  identity-bound metadata on the runtime filesystem. Do not replace it with a canned
  digest or carry its expected-positive status to a copied file.
- `migration-acceptance.json`: per-stage expectations for a future v5 importer integration
  suite. The v4 tests cannot verify a backup, filesystem lifetime, provider interoperability
  or any v5 behavior.

## Actual evidence and limits

| Observation | Local result |
|---|---|
| Synthetic v4 source characterization (Debian x86-64, Node 24.24.0) | PASS 15/15 |
| Enabled GPT / Gemini off, disabled GPT / Gemini read, both on/off; legacy selected root only; global read-only ceiling | PASS |
| Malformed JSON vs schema type error both select conservative v4 settings. Missing config alone selects fresh v4 defaults even if independent artifacts remain. This is **not safe** as sole v5 discovery check. | PASS |
| Two distinct synthetic valid MCP values remain separate and unchanged; existing corrupt, duplicate, or single-slot values refused without modifying original bytes | PASS |
| Missing MCP file in known old profile distinguished from truly empty control; must not invoke v4 create-on-absence for existing profile | PASS (fixture classification; actual v5 gate NOT_RUN) |
| Stopped, missing, invalid marker: retained saved URL, zero starts/proofs/browser/consent/probes/reservations | PASS (injected side-effect observers) |
| Positive same-file control: actual v4 marker writer then mock listener and proof each run once on restore; byte-for-byte copied route at distinct file identity starts nothing | PASS (local filesystem, fake provider; not live consent) |
| Dummy vault/key stay separate, intact and absent from non-secret config; OS protection/decryption | PASS for byte separation only; OS reopening NOT_RUN |
| Installed same-account v4→v5 import, backup/recovery, two launches, failed or interrupted migration, downgrade/rollback, Windows/macOS, live Gemini/Tailscale/zrok/OpenAI | NOT_RUN |

No credentials were generated for the missing-file cases. The v4 credential loader is
called only when its fixture file exists, so its create-if-missing behavior cannot enroll a
new identity. Strong upgrade behavior for damaged profiles is a v5 requirement distinct
from the pinned reference's clean-install behavior. The existing profile bytes remain
unchanged during characterization; only the dedicated route positive-control case
intentionally creates a synthetic marker and replaces its synthetic route file.

## Source contracts at pin

- `src/main/config.ts`: root/config schema, enabledRoots, loadConfig, effectiveCapabilities;
  `src/shared/types.ts`: Root, capabilities; `src/shared/gemini-roots.ts`: provider-specific
  mode and legacy single-selection semantics.
- `src/main/mcp/credential.ts`: endpoint bearer file, two independent 43-character values,
  read-or-create behavior and refusal of equal, missing-slot, or corrupt values.
- `src/main/gemini-zrok-route.ts`, `src/main/gemini-setup.ts`, `extras/gemini-preview/zrok-ingress.mjs`:
  stored route/intent shapes and same-file identity, scoped verified resume.
- `src/main/credentials/vault.ts` and `src/main/secrets.ts`: separate credential artifacts.
  No decryption, recovery routine or OS credential provider is called by this suite.

Stop intent is not a live public route. Opening a fixture with a valid saved address is
not a successful OAuth login, tunnel check, security audit or authorization to perform
any real connector operation.
