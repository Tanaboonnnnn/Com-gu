#!/usr/bin/env sh
# Copies only pinned upstream type source to generated scratch; emits and runs no legacy code.
set -eu
: "${V4_SOURCE_DIR:?existing ComGu git repository path}"
: "${TSC_MODULE:?absolute path to existing TypeScript bin/tsc}"
NODE_BINARY=${NODE_BINARY:-node}
ref=11bcbf23d30b2332483e78bbcd29b3be6cebdbb6
dir=.reference-typecheck
mkdir -p "$dir/i18n"
git -C "$V4_SOURCE_DIR" show "$ref:src/shared/types.ts" > "$dir/types.ts"
git -C "$V4_SOURCE_DIR" show "$ref:src/shared/i18n/types.ts" > "$dir/i18n/types.ts"
cat > "$dir/proof.ts" <<'TS'
import type { AppState, LogEntry, ConnectionState } from './types.js';
import { STATUS_KEYS, projectLegacyActivity, projectLegacyState } from '../src/model.js';
import type { ReadState, Activity } from '../src/model.js';
declare const state: AppState;
declare const entry: LogEntry;
const statusKeys: Record<ConnectionState, string> = STATUS_KEYS;
const display: ReadState = projectLegacyState(state);
const receipt: Activity | undefined = projectLegacyActivity(entry);
void [statusKeys, display, receipt];
TS
cat > "$dir/tsconfig.json" <<'JSON'
{"extends":"../tsconfig.json","compilerOptions":{"noEmit":true,"rootDir":".."},"include":["proof.ts"]}
JSON
"$NODE_BINARY" "$TSC_MODULE" -p "$dir/tsconfig.json"
