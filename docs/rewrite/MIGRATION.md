# Upgrade and rollback

Goal: upgrading v4.1.7 under the same OS account should import the old
configuration without re-entering settings or rotating working credentials.

1. Detect the known legacy per-user profile without opening live writable state.
   Acquire exclusive ownership before any write; never import a partial running snapshot.
2. Read originals only; build a versioned backup and import journal with private
   permissions. Use an atomic staged promotion and preserve the old profile.
3. Migrate valid settings, explicit capability scopes, roots, activity and
   supported job history. Retain unknown legacy fields in the backup, not as
   newly enabled behavior. Never reactivate interrupted work automatically.
4. Preserve existing Core/Desktop endpoint identity, Gemini issuer/workspace
   identity, Tailscale routing, zrok2 reservation and Stop intent where supported.
   Keep public and private ingress and provider trust boundaries distinct.
5. Use supported OS secret-store integration. Retain old encrypted data with its
   original profile; a copied encrypted file is not proven portable. If a
   connector cannot reopen its credentials, stop only it and offer explicit
   reauthorization. Never silently mint a replacement identity, disclose a
   secret, or change the URL as a workaround.
6. Reopen/import again without duplicates. Record validated legacy version,
   source snapshot fingerprint and migration state, never secret values.
7. Test clean install, upgrade from actual v4.1.7, interruption/re-entry, malformed
   state, unavailable secret store, and rollback with synthetic credentials in a
   disposable same-user profile. Check settings, history and local connection
   parity before observing live providers; live credentials are optional.

Installer identity, exact app-data path and secrets compatibility require native
proof before a v5 package may replace an installed 4.1.7. Runtime status: NOT_RUN.
