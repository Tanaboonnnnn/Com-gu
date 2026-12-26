#!/usr/bin/env bash
# GitHub-hosted Ubuntu only. The enclosing dbus-run-session supplies an
# isolated bus; all keyring state goes in disposable runner directories.
set -eu
test "${GITHUB_ACTIONS:-}" = true
: "${RUNNER_TEMP:?}" "${DBUS_SESSION_BUS_ADDRESS:?}"
umask 077
dir=$(mktemp -d "$RUNNER_TEMP/comgu-keyring-ci.XXXXXXXX")
trap 'rm -rf -- "$dir"' EXIT
export XDG_DATA_HOME="$dir/data" XDG_CONFIG_HOME="$dir/config" XDG_RUNTIME_DIR="$dir/runtime"
mkdir -m 700 "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_RUNTIME_DIR"
export COMGU_CI_DISPOSABLE_KEYRING=1
unset GNOME_KEYRING_CONTROL SSH_AUTH_SOCK
printf %s synthetic-fixture-only | timeout 15 gnome-keyring-daemon --unlock --components=secrets >/dev/null
timeout 15 gnome-keyring-daemon --start --components=secrets >/dev/null
printf %s fixture-readback | timeout 15 /usr/bin/secret-tool store --label=ComGu-CI-fixture application comgu-ci >/dev/null
test "$(timeout 15 /usr/bin/secret-tool lookup application comgu-ci)" = fixture-readback
"$@"
