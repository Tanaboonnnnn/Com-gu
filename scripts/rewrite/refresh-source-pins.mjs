import { createHash } from 'node:crypto';
import { lstatSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

class PinError extends Error {}

function refuse(message) {
  throw new PinError(message);
}

function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function validateRepoPath(value) {
  if (
    typeof value !== 'string' ||
    value.length === 0 ||
    value.startsWith('/') ||
    value.includes('\\') ||
    value.includes('\0')
  ) {
    refuse(`invalid repository path: ${JSON.stringify(value)}`);
  }
  const parts = value.split('/');
  if (parts.some((part) => part === '' || part === '.' || part === '..')) {
    refuse(`invalid repository path: ${JSON.stringify(value)}`);
  }
  return value;
}

function readRepoFile(relativePath) {
  validateRepoPath(relativePath);
  const absolutePath = path.join(repoRoot, relativePath);
  let stat;
  try {
    stat = lstatSync(absolutePath);
  } catch {
    refuse(`missing pinned file: ${relativePath}`);
  }
  if (!stat.isFile() || stat.isSymbolicLink()) {
    refuse(`pinned path is not a regular file: ${relativePath}`);
  }
  return readFileSync(absolutePath);
}

function readSiteText(relativePath) {
  const bytes = readRepoFile(relativePath);
  const text = bytes.toString('utf8');
  if (!Buffer.from(text, 'utf8').equals(bytes)) {
    refuse(`site is not valid UTF-8: ${relativePath}`);
  }
  if (text.includes('\r')) {
    refuse(`site is not LF-only: ${relativePath}`);
  }
  if (text.startsWith('\uFEFF')) {
    refuse(`site has a UTF-8 byte-order mark: ${relativePath}`);
  }
  return text;
}

const fileTarget = (relativePath) => ({ kind: 'file', path: validateRepoPath(relativePath) });
const derivedTarget = (id) => ({ kind: 'derived', id });

function describeTarget(target) {
  return target.kind === 'file' ? target.path : `derived:${target.id}`;
}

function computeDerived(id, getBytes) {
  if (id === 'decoded-icon') {
    const encoded = getBytes('apps/desktop-windows-home/icons/icon.ico.b64').toString('ascii');
    if (!/^[A-Za-z0-9+/]{1534}==\n$/.test(encoded)) {
      refuse('icon transport is not the expected canonical base64 shape');
    }
    const body = encoded.slice(0, -1);
    const decoded = Buffer.from(body, 'base64');
    if (decoded.length !== 1150 || decoded.toString('base64') !== body) {
      refuse('icon transport did not decode canonically');
    }
    return decoded;
  }
  if (id === 'linux-home-lock') {
    const raw = getBytes('scripts/rewrite/tauri-shell/Cargo.lock');
    const oldName = Buffer.from('\nname = "comgu-tauri-shell-proof"\n');
    const newName = Buffer.from('\nname = "comgu-linux-home-link-dev"\n');
    const first = raw.indexOf(oldName);
    if (first < 0 || raw.indexOf(oldName, first + oldName.length) >= 0) {
      refuse('tauri-shell Cargo.lock package identity is not unique');
    }
    return Buffer.concat([raw.subarray(0, first), newName, raw.subarray(first + oldName.length)]);
  }
  refuse(`unknown derived pin target: ${id}`);
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function allMatches(text, regex) {
  const flags = regex.flags.includes('g') ? regex.flags : `${regex.flags}g`;
  return [...text.matchAll(new RegExp(regex.source, flags))];
}

function requireOne(text, regex, siteId, key) {
  const matches = allMatches(text, regex);
  if (matches.length !== 1) {
    refuse(`${siteId}: expected exactly one pin site for ${key}, found ${matches.length}`);
  }
  return matches[0];
}

function singleEntry(siteId, text, key, target, regex) {
  const match = requireOne(text, regex, siteId, key);
  return {
    key,
    target,
    hash: match[1],
    hashSpan: [match.indices[1][0], match.indices[1][1]],
  };
}

function sizeHashEntry(siteId, text, key, target, regex, hashGroup, sizeGroup) {
  const match = requireOne(text, regex, siteId, key);
  return {
    key,
    target,
    hash: match[hashGroup],
    hashSpan: [match.indices[hashGroup][0], match.indices[hashGroup][1]],
    size: Number(match[sizeGroup]),
    sizeSpan: [match.indices[sizeGroup][0], match.indices[sizeGroup][1]],
  };
}

function tableBody(siteId, text, open, close) {
  const openIndex = text.indexOf(open);
  if (openIndex < 0) refuse(`${siteId}: missing pin table start`);
  if (text.indexOf(open, openIndex + open.length) >= 0) refuse(`${siteId}: ambiguous pin table start`);
  const bodyStart = openIndex + open.length;
  const closeIndex = text.indexOf(close, bodyStart);
  if (closeIndex < 0) refuse(`${siteId}: missing pin table end`);
  return { bodyStart, body: text.slice(bodyStart, closeIndex) };
}

function parseDesktopLinkTable(text) {
  const siteId = 'scripts/rewrite/windows-product-desktop-link-only.ps1';
  const { bodyStart, body } = tableBody(siteId, text, '$inputFiles = [ordered]@{\n', '\n}\n');
  const lineRegex = /^    '([^']+)' = @\((\d+), '([a-f0-9]{64})'\)$/gmd;
  const matches = [...body.matchAll(lineRegex)];
  if (body.replace(lineRegex, '').trim() !== '') {
    refuse(`${siteId}: unexpected line in inputFiles pin table`);
  }
  if (matches.length === 0) refuse(`${siteId}: empty inputFiles pin table`);
  const count = requireOne(text, /if \(\$inputFiles\.Count -ne (\d+)\)/d, siteId, 'inputFiles count');
  if (Number(count[1]) !== matches.length) {
    refuse(`${siteId}: inputFiles count guard ${count[1]} does not match ${matches.length} entries`);
  }
  const seen = new Set();
  return matches.map((match) => {
    const key = validateRepoPath(match[1]);
    if (seen.has(key)) refuse(`${siteId}: duplicate pin entry ${key}`);
    seen.add(key);
    return {
      key,
      target: fileTarget(key),
      hash: match[3],
      hashSpan: [bodyStart + match.indices[3][0], bodyStart + match.indices[3][1]],
      size: Number(match[2]),
      sizeSpan: [bodyStart + match.indices[2][0], bodyStart + match.indices[2][1]],
    };
  });
}

function parseMsiPrototypeTable(text) {
  const siteId = 'scripts/rewrite/windows-product-msi-prototype.ps1';
  const { bodyStart, body } = tableBody(siteId, text, '$pin = [ordered]@{\n', '\n    }\n');
  const lineRegex = /^        '([^']+)' = '([a-f0-9]{64})'$/gmd;
  const matches = [...body.matchAll(lineRegex)];
  if (body.replace(lineRegex, '').trim() !== '') {
    refuse(`${siteId}: unexpected line in pin table`);
  }
  if (matches.length === 0) refuse(`${siteId}: empty pin table`);
  const seen = new Set();
  return matches.map((match) => {
    const key = validateRepoPath(match[1]);
    if (seen.has(key)) refuse(`${siteId}: duplicate pin entry ${key}`);
    seen.add(key);
    return {
      key,
      target: fileTarget(key),
      hash: match[2],
      hashSpan: [bodyStart + match.indices[2][0], bodyStart + match.indices[2][1]],
    };
  });
}

function parseSourceManifest(text) {
  const siteId = 'apps/desktop-windows-home/SOURCE.SHA256';
  const expectedKeys = [
    'Cargo.toml',
    'Cargo.lock',
    'build.rs',
    'tauri.conf.json',
    'src/main.rs',
    'src/origin.rs',
    'src/windows_cache.rs',
    'assets/index.html',
    'assets/styles.css',
    'assets/comgu-logo.jpg',
    'icons/icon.ico',
  ];
  const lineRegex = /^([a-f0-9]{64})  ([A-Za-z0-9][A-Za-z0-9./_-]*)$/gmd;
  const matches = [...text.matchAll(lineRegex)];
  if (text.replace(lineRegex, '').trim() !== '') {
    refuse(`${siteId}: unexpected line in source manifest`);
  }
  if (matches.length !== expectedKeys.length) {
    refuse(`${siteId}: expected ${expectedKeys.length} entries, found ${matches.length}`);
  }
  const seen = new Set();
  return matches.map((match) => {
    const key = match[2];
    if (!expectedKeys.includes(key) || seen.has(key)) {
      refuse(`${siteId}: unexpected or duplicate manifest entry ${key}`);
    }
    seen.add(key);
    let target;
    if (key === 'assets/comgu-logo.jpg') target = fileTarget('artwork/comgu-logo.jpg');
    else if (key === 'icons/icon.ico') target = derivedTarget('decoded-icon');
    else target = fileTarget(`apps/desktop-windows-home/${key}`);
    return {
      key,
      target,
      hash: match[1],
      hashSpan: [match.indices[1][0], match.indices[1][1]],
    };
  });
}

function parseStageUpstream(text) {
  const siteId = 'apps/desktop-linux-home/stage.py';
  const { bodyStart, body } = tableBody(siteId, text, 'UPSTREAM = {\n', '\n}\n');
  const lineRegex = /^    "([a-z]+)": \("([^"]+)",\n\s+"([a-f0-9]{64})", (\d+)\),?$/gmd;
  const matches = [...body.matchAll(lineRegex)];
  if (body.replace(lineRegex, '').trim() !== '') {
    refuse(`${siteId}: unexpected line in UPSTREAM pin table`);
  }
  const expectedKeys = ['lock', 'css', 'logo', 'icon'];
  if (matches.length !== expectedKeys.length) {
    refuse(`${siteId}: expected ${expectedKeys.length} UPSTREAM entries, found ${matches.length}`);
  }
  const seen = new Set();
  return matches.map((match) => {
    const key = match[1];
    if (!expectedKeys.includes(key) || seen.has(key)) {
      refuse(`${siteId}: unexpected or duplicate UPSTREAM entry ${key}`);
    }
    seen.add(key);
    return {
      key,
      target: fileTarget(match[2]),
      hash: match[3],
      hashSpan: [bodyStart + match.indices[3][0], bodyStart + match.indices[3][1]],
    };
  });
}

const HEREDOC_BLOCKS = [
  {
    marker: 'CLOSURE_REVIEWED_SOURCE',
    key: 'closure',
    files: [
      'apps/desktop-linux-home/sysroot_manifest.py',
      'apps/desktop-linux-home/tests/test_sysroot_manifest.py',
      'apps/desktop-linux-home/sysroot_closure.py',
      'apps/desktop-linux-home/sysroot_acquisition.py',
      'apps/desktop-linux-home/tests/test_sysroot_acquisition.py',
      'apps/desktop-linux-home/sysroot_layout.py',
      'apps/desktop-linux-home/tests/test_sysroot_layout.py',
      'apps/desktop-linux-home/sysroot_materialize.py',
      'apps/desktop-linux-home/tests/test_sysroot_materialize.py',
      'scripts/rewrite/linux-roles/qualify.py',
      'scripts/rewrite/linux-roles/test_qualify.py',
    ],
  },
  {
    marker: 'ROLE_REVIEWED_SOURCE',
    key: 'role',
    files: [
      'apps/desktop-linux-home/sysroot_materialize.py',
      'apps/desktop-linux-home/tests/test_sysroot_materialize.py',
      'scripts/rewrite/linux-roles/qualify.py',
      'scripts/rewrite/linux-roles/test_qualify.py',
      'apps/desktop-linux-v5/Cargo.toml',
      'apps/desktop-linux-v5/Cargo.lock',
      'apps/desktop-linux-v5/build.rs',
      'apps/desktop-linux-v5/tauri.conf.json',
      'apps/desktop-linux-v5/src/main.rs',
      'apps/desktop-linux-v5/src/status.rs',
      'apps/desktop-linux-v5/src/activity.rs',
      'apps/desktop-linux-v5/src/core_host.rs',
      'apps/desktop-linux-v5/src/updater.rs',
      'apps/desktop-v5/lifecycle.rs',
      'apps/desktop-v5/desktop_activation.rs',
      'apps/desktop-v5/desktop_os_preferences.rs',
      'apps/desktop-v5/desktop_policy.rs',
      'apps/desktop-v5/desktop_session.rs',
      'apps/desktop-v5/native_clipboard.rs',
      'apps/desktop-v5/owner_diagnostics.rs',
      'apps/desktop-v5/pair_dialog.rs',
      'apps/desktop-v5/setup_links.rs',
      'apps/desktop-linux-v5/icons/icon.png',
      'apps/desktop-v5/assets/index.html',
      'apps/desktop-v5/assets/activity.js',
      'apps/desktop-v5/assets/activity.css',
      'apps/desktop-linux-v5/tests/test_source.py',
      'native/crates/comgu-linux-location/Cargo.toml',
      'native/crates/comgu-linux-location/src/lib.rs',
      'native/crates/comgu-updater/Cargo.toml',
      'native/crates/comgu-updater/src/lib.rs',
      'native/Cargo.toml',
      'native/Cargo.lock',
      'apps/desktop-linux-home/src/origin.rs',
      'native/crates/comgu-local-control/src/status_client/reply.rs',
      'native/crates/comgu-local-control/src/activity.rs',
      'apps/desktop-windows-home/assets/styles.css',
      'artwork/comgu-logo.jpg',
    ],
  },
];

const RELEASE_INSTALL_PROOF_BLOCK = {
  marker: 'LINUX_RELEASE_INSTALL_PROOF_SHA',
  key: 'linux-install-proof',
  files: [
    'scripts/rewrite/linux-release-installed-proof.sh',
    'scripts/rewrite/linux-release-installed-proof.py',
    'scripts/rewrite/linux-installed-tray-proof.py',
  ],
};

function addHeredocPins(text, siteId, add, blocks = HEREDOC_BLOCKS) {
  for (const { marker, key, files } of blocks) {
    const regex = new RegExp(
      `sha256sum --check --strict --status <<'${marker}'\\n((?:          [a-f0-9]{64}  [A-Za-z0-9_./-]+\\n)+)          ${marker}`,
      'd',
    );
    const block = requireOne(text, regex, siteId, `${marker} heredoc`);
    const blockStart = block.indices[1][0];
    const lines = [...block[1].matchAll(/^          ([a-f0-9]{64})  ([A-Za-z0-9_./-]+)\n/gmd)];
    if (lines.length !== files.length) {
      refuse(`${siteId}: ${marker} heredoc has ${lines.length} entries, expected ${files.length}`);
    }
    const seen = new Set();
    for (const line of lines) {
      const file = line[2];
      if (!files.includes(file) || seen.has(file)) {
        refuse(`${siteId}: unexpected or duplicate ${marker} entry ${file}`);
      }
      seen.add(file);
      add(
        `${key}:${file}`,
        fileTarget(file),
        line[1],
        [blockStart + line.indices[1][0], blockStart + line.indices[1][1]],
      );
    }
  }
}

function parseReleaseYml(text) {
  const siteId = '.github/workflows/v5-release.yml';
  const entries = [];
  const add = (key, target, hash, hashSpan) => entries.push({ key, target, hash, hashSpan });
  const helpers = [
    'scripts/rewrite/windows-product-msi-prototype.ps1',
    'scripts/rewrite/windows-product-setup-proof.ps1',
  ];
  for (const helper of helpers) {
    const regex = new RegExp(
      `\\$path = Join-Path \\$env:GITHUB_WORKSPACE '${escapeRegExp(helper)}'[\\s\\S]{0,800}?-cne '([a-f0-9]{64})'`,
      'd',
    );
    const match = requireOne(text, regex, siteId, `helper ${helper}`);
    add(`helper:${helper}`, fileTarget(helper), match[1], match.indices[1]);
  }
  addHeredocPins(text, siteId, add, [...HEREDOC_BLOCKS, RELEASE_INSTALL_PROOF_BLOCK]);
  return entries;
}

function parseCiYml(text) {
  const siteId = '.github/workflows/ci.yml';
  const entries = [];
  const add = (key, target, hash, hashSpan) => entries.push({ key, target, hash, hashSpan });

  const helpers = [
    'scripts/rewrite/windows-core-link-only.ps1',
    'scripts/rewrite/windows-product-desktop-link-only.ps1',
    'scripts/rewrite/windows-product-msi-prototype.ps1',
    'scripts/rewrite/windows-product-setup-proof.ps1',
    'scripts/rewrite/windows-native-home-graph.ps1',
  ];
  for (const helper of helpers) {
    const regex = new RegExp(
      `\\$path = Join-Path \\$env:GITHUB_WORKSPACE '${escapeRegExp(helper)}'[\\s\\S]{0,800}?-cne '([a-f0-9]{64})'`,
      'd',
    );
    const match = requireOne(text, regex, siteId, `helper ${helper}`);
    add(`helper:${helper}`, fileTarget(helper), match[1], match.indices[1]);
  }

  const lockOnly = requireOne(
    text,
    /printf '%s  %s\\n' '([a-f0-9]{64})' scripts\/rewrite\/tauri-shell\/lock-only\.sh \| sha256sum --check --status/d,
    siteId,
    'lock-only.sh',
  );
  add(
    'direct:scripts/rewrite/tauri-shell/lock-only.sh',
    fileTarget('scripts/rewrite/tauri-shell/lock-only.sh'),
    lockOnly[1],
    lockOnly.indices[1],
  );

  const namespace = requireOne(
    text,
    /fixture=scripts\/rewrite\/tauri-shell\/inventory\/namespace-capability-preflight\n\s+printf '%s  %s\\n' '([a-f0-9]{64})' "\$fixture\/namespace-preflight\.sh" \| sha256sum --check --status/d,
    siteId,
    'namespace-preflight.sh',
  );
  add(
    'direct:scripts/rewrite/tauri-shell/inventory/namespace-capability-preflight/namespace-preflight.sh',
    fileTarget('scripts/rewrite/tauri-shell/inventory/namespace-capability-preflight/namespace-preflight.sh'),
    namespace[1],
    namespace.indices[1],
  );

  const candidate = requireOne(
    text,
    /launcher="\$GITHUB_WORKSPACE\/scripts\/rewrite\/tauri-shell\/inventory\/retained-candidate-proof\/run-candidate\.py"[\s\S]{0,800}?printf '%s  %s\\n' '([a-f0-9]{64})' "\$launcher" \| sha256sum --check --status/d,
    siteId,
    'run-candidate.py',
  );
  add(
    'direct:scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/run-candidate.py',
    fileTarget('scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/run-candidate.py'),
    candidate[1],
    candidate.indices[1],
  );

  const readonly = requireOne(
    text,
    /\$file = Join-Path \$env:GITHUB_WORKSPACE 'scripts\/rewrite\/tauri-shell\/inventory\/windows-readonly-preflight\.ps1'[\s\S]{0,800}?if \(\$hash -cne '([a-f0-9]{64})'\)/d,
    siteId,
    'windows-readonly-preflight.ps1',
  );
  add(
    'direct:scripts/rewrite/tauri-shell/inventory/windows-readonly-preflight.ps1',
    fileTarget('scripts/rewrite/tauri-shell/inventory/windows-readonly-preflight.ps1'),
    readonly[1],
    readonly.indices[1],
  );

  const nobleBlocks = [
    {
      dir: 'scripts/rewrite/noble-inrelease-witness',
      files: ['README.md', 'wrapper.sh', 'witness.py'],
    },
    {
      dir: 'scripts/rewrite/noble-base-updates-projection',
      files: ['caller.py', 'caller_wrapper.sh', 'policy.py'],
    },
    {
      dir: 'scripts/rewrite/noble-six-index-projection',
      files: ['ingress.py', 'ingress_wrapper.sh', 'index_receipts.py'],
    },
  ];
  for (const { dir, files } of nobleBlocks) {
    const regex = new RegExp(
      `working-directory: ${escapeRegExp(dir)}[\\s\\S]{0,1600}?sha256sum --check --strict --status <<'REVIEWED'\\n((?:          [a-f0-9]{64}  [A-Za-z0-9_.-]+\\n)+)          REVIEWED`,
      'd',
    );
    const block = requireOne(text, regex, siteId, `REVIEWED heredoc ${dir}`);
    const blockStart = block.indices[1][0];
    const lineRegex = /^          ([a-f0-9]{64})  ([A-Za-z0-9_.-]+)\n/gmd;
    const lines = [...block[1].matchAll(lineRegex)];
    if (lines.length !== files.length) {
      refuse(`${siteId}: ${dir} REVIEWED heredoc has ${lines.length} entries, expected ${files.length}`);
    }
    const seen = new Set();
    for (const line of lines) {
      const name = line[2];
      if (!files.includes(name) || seen.has(name)) {
        refuse(`${siteId}: unexpected or duplicate REVIEWED entry ${dir}/${name}`);
      }
      seen.add(name);
      add(
        `heredoc:${dir}/${name}`,
        fileTarget(`${dir}/${name}`),
        line[1],
        [blockStart + line.indices[1][0], blockStart + line.indices[1][1]],
      );
    }
  }

  addHeredocPins(text, siteId, add);

  const derivedLock = requireOne(
    text,
    /printf '%s  Cargo\.lock\\n' ([a-f0-9]{64}) \| sha256sum --check --status/d,
    siteId,
    'derived linux-home Cargo.lock',
  );
  add(
    'derived:linux-home-cargo-lock',
    derivedTarget('linux-home-lock'),
    derivedLock[1],
    derivedLock.indices[1],
  );

  return entries;
}

const SITES = [
  {
    file: 'apps/desktop-windows-home/SOURCE.SHA256',
    parse: parseSourceManifest,
  },
  {
    file: 'scripts/rewrite/windows-product-desktop-link-only.ps1',
    parse: parseDesktopLinkTable,
  },
  {
    file: 'scripts/rewrite/windows-core-link-only.ps1',
    parse: (text) => {
      const siteId = 'scripts/rewrite/windows-core-link-only.ps1';
      return [
        sizeHashEntry(
          siteId,
          text,
          'native/Cargo.lock',
          fileTarget('native/Cargo.lock'),
          /\$lockItem\.Length -ne (\d+) -or\n        \(Get-Sha256 \$Lock\) -cne '([a-f0-9]{64})'/d,
          2,
          1,
        ),
        sizeHashEntry(
          siteId,
          text,
          'native/packaging/windows-v5/ComGu5Core.exe.manifest',
          fileTarget('native/packaging/windows-v5/ComGu5Core.exe.manifest'),
          /\$xmlItem\.Length -ne (\d+) -or\n        \(Get-Sha256 \$Manifest\) -cne '([a-f0-9]{64})'/d,
          2,
          1,
        ),
      ];
    },
  },
  {
    file: 'scripts/rewrite/windows-product-msi-prototype.ps1',
    parse: parseMsiPrototypeTable,
  },
  {
    file: 'scripts/rewrite/windows_home_graph.py',
    parse: (text) => [
      singleEntry(
        'scripts/rewrite/windows_home_graph.py',
        text,
        'LOCK_SHA',
        fileTarget('apps/desktop-windows-home/Cargo.lock'),
        /^LOCK_SHA = "([a-f0-9]{64})"$/md,
      ),
    ],
  },
  {
    file: 'scripts/rewrite/windows_home_attribution_manifest.py',
    parse: (text) => [
      singleEntry(
        'scripts/rewrite/windows_home_attribution_manifest.py',
        text,
        'LOCK_SHA',
        fileTarget('apps/desktop-windows-home/Cargo.lock'),
        /^LOCK_SHA = "([a-f0-9]{64})"$/md,
      ),
    ],
  },
  {
    file: 'scripts/rewrite/windows_home_hook_provenance.py',
    parse: (text) => {
      const siteId = 'scripts/rewrite/windows_home_hook_provenance.py';
      return [
        singleEntry(
          siteId,
          text,
          'LOCK_SHA',
          fileTarget('apps/desktop-windows-home/Cargo.lock'),
          /^LOCK_SHA = "([a-f0-9]{64})"$/md,
        ),
        singleEntry(
          siteId,
          text,
          'LOCAL_BUILD',
          fileTarget('apps/desktop-windows-home/build.rs'),
          /^LOCAL_BUILD = "([a-f0-9]{64})"$/md,
        ),
      ];
    },
  },
  {
    file: 'scripts/rewrite/windows-native-home-graph.ps1',
    parse: (text) => {
      const siteId = 'scripts/rewrite/windows-native-home-graph.ps1';
      return [
        singleEntry(
          siteId,
          text,
          'lock',
          fileTarget('apps/desktop-windows-home/Cargo.lock'),
          /\$lock = '([a-f0-9]{64})'/d,
        ),
        singleEntry(
          siteId,
          text,
          'manifestHash',
          fileTarget('apps/desktop-windows-home/SOURCE.SHA256'),
          /\$manifestHash = '([a-f0-9]{64})'/d,
        ),
        singleEntry(
          siteId,
          text,
          'packagerPin',
          fileTarget('apps/desktop-windows-home/packaging-rehearsal/build_rehearsal.ps1'),
          /\$packagerPin = '([a-f0-9]{64})'/d,
        ),
        singleEntry(
          siteId,
          text,
          'previewHelperPin',
          fileTarget('apps/desktop-windows-home/packaging-rehearsal/portable_preview.py'),
          /\$previewHelperPin = '([a-f0-9]{64})'/d,
        ),
        singleEntry(
          siteId,
          text,
          'previewTestsPin',
          fileTarget('apps/desktop-windows-home/packaging-rehearsal/test_portable_preview.py'),
          /\$previewTestsPin = '([a-f0-9]{64})'/d,
        ),
        singleEntry(
          siteId,
          text,
          'projector',
          fileTarget('scripts/rewrite/windows_home_graph.py'),
          /\$projector = Join-Path \$env:GITHUB_WORKSPACE 'scripts\/rewrite\/windows_home_graph\.py'\n  if \(\(Hash-Of \$projector\) -cne '([a-f0-9]{64})'\)/d,
        ),
        singleEntry(
          siteId,
          text,
          'iconTransport',
          fileTarget('apps/desktop-windows-home/icons/icon.ico.b64'),
          /\$inputFile = Join-Path \$app 'icons\/icon\.ico\.b64'\n      if \(\(Hash-Of \$inputFile\) -cne '([a-f0-9]{64})'\)/d,
        ),
        singleEntry(
          siteId,
          text,
          'publicSourceCollector',
          fileTarget('scripts/rewrite/windows_home_hook_provenance.py'),
          /\$publicSourceCollector = Join-Path \$env:GITHUB_WORKSPACE 'scripts\/rewrite\/windows_home_hook_provenance\.py'\n    if \(\(Hash-Of \$publicSourceCollector\) -cne '([a-f0-9]{64})'\)/d,
        ),
      ];
    },
  },
  {
    file: 'scripts/rewrite/noble-inrelease-witness/wrapper.sh',
    parse: (text) => [
      singleEntry(
        'scripts/rewrite/noble-inrelease-witness/wrapper.sh',
        text,
        'witness.py',
        fileTarget('scripts/rewrite/noble-inrelease-witness/witness.py'),
        /assert hashlib\.sha256\(data\)\.hexdigest\(\)=="([a-f0-9]{64})"/d,
      ),
    ],
  },
  {
    file: 'scripts/rewrite/noble-base-updates-projection/caller_wrapper.sh',
    parse: (text) => {
      const siteId = 'scripts/rewrite/noble-base-updates-projection/caller_wrapper.sh';
      return [
        singleEntry(
          siteId,
          text,
          'caller.py',
          fileTarget('scripts/rewrite/noble-base-updates-projection/caller.py'),
          /"caller\.py":"([a-f0-9]{64})"/d,
        ),
        singleEntry(
          siteId,
          text,
          'policy.py',
          fileTarget('scripts/rewrite/noble-base-updates-projection/policy.py'),
          /"policy\.py":"([a-f0-9]{64})"/d,
        ),
      ];
    },
  },
  {
    file: 'scripts/rewrite/noble-six-index-projection/ingress.py',
    parse: (text) => [
      singleEntry(
        'scripts/rewrite/noble-six-index-projection/ingress.py',
        text,
        'MODULE_SHA',
        fileTarget('scripts/rewrite/noble-six-index-projection/index_receipts.py'),
        /^MODULE_SHA = "([a-f0-9]{64})"$/md,
      ),
    ],
  },
  {
    file: 'scripts/rewrite/noble-six-index-projection/ingress_wrapper.sh',
    parse: (text) => {
      const siteId = 'scripts/rewrite/noble-six-index-projection/ingress_wrapper.sh';
      return [
        singleEntry(
          siteId,
          text,
          'ingress.py',
          fileTarget('scripts/rewrite/noble-six-index-projection/ingress.py'),
          /"ingress\.py":"([a-f0-9]{64})"/d,
        ),
        singleEntry(
          siteId,
          text,
          'index_receipts.py',
          fileTarget('scripts/rewrite/noble-six-index-projection/index_receipts.py'),
          /"index_receipts\.py":"([a-f0-9]{64})"/d,
        ),
      ];
    },
  },
  {
    file: 'apps/desktop-linux-home/sysroot_closure.py',
    parse: (text) => {
      const siteId = 'apps/desktop-linux-home/sysroot_closure.py';
      return [
        singleEntry(
          siteId,
          text,
          'MANIFEST_SHA',
          fileTarget('apps/desktop-linux-home/sysroot_manifest.py'),
          /^MANIFEST_SHA = "([a-f0-9]{64})"$/md,
        ),
        singleEntry(
          siteId,
          text,
          'ACQUISITION_SHA',
          fileTarget('apps/desktop-linux-home/sysroot_acquisition.py'),
          /^ACQUISITION_SHA = "([a-f0-9]{64})"$/md,
        ),
        singleEntry(
          siteId,
          text,
          'LAYOUT_SHA',
          fileTarget('apps/desktop-linux-home/sysroot_layout.py'),
          /^LAYOUT_SHA = "([a-f0-9]{64})"$/md,
        ),
      ];
    },
  },
  {
    file: 'apps/desktop-linux-home/stage.py',
    parse: parseStageUpstream,
  },
  {
    file: 'apps/desktop-linux-home/tests/test_source.py',
    parse: (text) => [
      singleEntry(
        'apps/desktop-linux-home/tests/test_source.py',
        text,
        'staged-logo',
        fileTarget('artwork/comgu-logo.jpg'),
        /self\.assertEqual\(hashlib\.sha256\(staged\["assets\/comgu-logo\.jpg"\]\)\.hexdigest\(\),\n\s+"([a-f0-9]{64})"\)/d,
      ),
    ],
  },
  {
    file: 'scripts/rewrite/tauri-shell/Cargo.lock.sha256',
    parse: (text) => [
      singleEntry(
        'scripts/rewrite/tauri-shell/Cargo.lock.sha256',
        text,
        'Cargo.lock',
        fileTarget('scripts/rewrite/tauri-shell/Cargo.lock'),
        /^([a-f0-9]{64})  Cargo\.lock$/md,
      ),
    ],
  },
  {
    file: 'scripts/rewrite/tauri-shell/lock-only.sh',
    parse: (text) => {
      const siteId = 'scripts/rewrite/tauri-shell/lock-only.sh';
      const target = fileTarget('scripts/rewrite/tauri-shell/Cargo.toml');
      return [
        singleEntry(
          siteId,
          text,
          'input-manifest',
          target,
          /printf '%s  %s\\n' ([a-f0-9]{64}) "\$INPUT_MANIFEST" \| sha256sum --check --status/d,
        ),
        singleEntry(
          siteId,
          text,
          'stage-cargo-toml',
          target,
          /printf '%s  %s\\n' ([a-f0-9]{64}) "\$stage\/Cargo\.toml" \| sha256sum --check --status/d,
        ),
      ];
    },
  },
  {
    file: 'scripts/rewrite/tauri-shell/inventory/inventory.py',
    parse: (text) => {
      const siteId = 'scripts/rewrite/tauri-shell/inventory/inventory.py';
      return [
        singleEntry(
          siteId,
          text,
          'LOCK_SHA',
          fileTarget('scripts/rewrite/tauri-shell/Cargo.lock'),
          /^LOCK_SHA = "([a-f0-9]{64})"$/md,
        ),
        singleEntry(
          siteId,
          text,
          'MANIFEST_SHA',
          fileTarget('scripts/rewrite/tauri-shell/Cargo.toml'),
          /^MANIFEST_SHA = "([a-f0-9]{64})"$/md,
        ),
      ];
    },
  },
  {
    file: 'scripts/rewrite/tauri-shell/inventory/fixed-origin-proof/fixed_origin.py',
    parse: (text) => [
      singleEntry(
        'scripts/rewrite/tauri-shell/inventory/fixed-origin-proof/fixed_origin.py',
        text,
        'LOCK_SHA',
        fileTarget('scripts/rewrite/tauri-shell/Cargo.lock'),
        /^LOCK_SHA = '([a-f0-9]{64})'$/md,
      ),
    ],
  },
  {
    file: 'scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/candidate.py',
    parse: (text) => {
      const siteId = 'scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/candidate.py';
      return [
        singleEntry(
          siteId,
          text,
          'VERIFIER',
          fileTarget('scripts/rewrite/tauri-shell/inventory/fixed-origin-proof/fixed_origin.py'),
          /^VERIFIER = '([a-f0-9]{64})'$/md,
        ),
        singleEntry(
          siteId,
          text,
          'PARSER',
          fileTarget('scripts/rewrite/tauri-shell/inventory/inventory.py'),
          /^PARSER = '([a-f0-9]{64})'$/md,
        ),
        singleEntry(
          siteId,
          text,
          'MANIFEST',
          fileTarget('scripts/rewrite/tauri-shell/Cargo.toml'),
          /^MANIFEST = '([a-f0-9]{64})'$/md,
        ),
      ];
    },
  },
  {
    file: 'scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/run-candidate.py',
    parse: (text) => {
      const siteId = 'scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/run-candidate.py';
      return [
        singleEntry(
          siteId,
          text,
          'LOCK',
          fileTarget('scripts/rewrite/tauri-shell/Cargo.lock'),
          /^LOCK = '([a-f0-9]{64})'$/md,
        ),
        singleEntry(
          siteId,
          text,
          'MANIFEST',
          fileTarget('scripts/rewrite/tauri-shell/Cargo.toml'),
          /^MANIFEST = '([a-f0-9]{64})'$/md,
        ),
        singleEntry(
          siteId,
          text,
          'CANDIDATE',
          fileTarget('scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/candidate.py'),
          /^CANDIDATE = '([a-f0-9]{64})'$/md,
        ),
        singleEntry(
          siteId,
          text,
          'official-verifier',
          fileTarget('scripts/rewrite/tauri-shell/inventory/fixed-origin-proof/fixed_origin.py'),
          /'official-verifier': \(SHELL\/'inventory\/fixed-origin-proof\/fixed_origin\.py',\n\s+'([a-f0-9]{64})'\)/d,
        ),
        singleEntry(
          siteId,
          text,
          'archive-parser',
          fileTarget('scripts/rewrite/tauri-shell/inventory/inventory.py'),
          /'archive-parser': \(SHELL\/'inventory\/inventory\.py',\n\s+'([a-f0-9]{64})'\)/d,
        ),
      ];
    },
  },
  {
    file: '.github/workflows/ci.yml',
    parse: parseCiYml,
  },
  {
    file: '.github/workflows/v5-release.yml',
    parse: parseReleaseYml,
  },
];

function loadSites() {
  const siteTexts = new Map();
  const parsed = new Map();
  for (const site of SITES) {
    const text = readSiteText(site.file);
    const entries = site.parse(text);
    const keys = new Set();
    for (const entry of entries) {
      if (keys.has(entry.key)) refuse(`${site.file}: duplicate pin key ${entry.key}`);
      keys.add(entry.key);
    }
    siteTexts.set(site.file, text);
    parsed.set(site.file, entries);
  }
  return { siteTexts, parsed };
}

function makeByteReader(siteTexts) {
  const cache = new Map();
  return (relativePath) => {
    validateRepoPath(relativePath);
    if (siteTexts.has(relativePath)) {
      return Buffer.from(siteTexts.get(relativePath), 'utf8');
    }
    if (!cache.has(relativePath)) {
      cache.set(relativePath, readRepoFile(relativePath));
    }
    return cache.get(relativePath);
  };
}

function expectedFor(entry, getBytes) {
  const bytes =
    entry.target.kind === 'file'
      ? getBytes(entry.target.path)
      : computeDerived(entry.target.id, getBytes);
  return { hash: sha256(bytes), size: bytes.length };
}

function differs(entry, expected) {
  return (
    entry.hash !== expected.hash ||
    (entry.size !== undefined && entry.size !== expected.size)
  );
}

function applyUpdates(text, updates) {
  const replacements = [];
  for (const update of updates) {
    replacements.push({ start: update.hashSpan[0], end: update.hashSpan[1], text: update.hash });
    if (update.sizeSpan) {
      replacements.push({ start: update.sizeSpan[0], end: update.sizeSpan[1], text: String(update.size) });
    }
  }
  replacements.sort((a, b) => b.start - a.start);
  let previousStart = Number.POSITIVE_INFINITY;
  for (const replacement of replacements) {
    if (replacement.end > previousStart) refuse('overlapping pin spans');
    previousStart = replacement.start;
  }
  let result = text;
  for (const replacement of replacements) {
    result = result.slice(0, replacement.start) + replacement.text + result.slice(replacement.end);
  }
  return result;
}

function checkPins() {
  const { siteTexts, parsed } = loadSites();
  const getBytes = makeByteReader(siteTexts);
  const drifts = [];
  let total = 0;
  for (const site of SITES) {
    for (const entry of parsed.get(site.file)) {
      total += 1;
      const expected = expectedFor(entry, getBytes);
      if (differs(entry, expected)) {
        drifts.push({
          site: site.file,
          key: entry.key,
          target: describeTarget(entry.target),
          pinnedHash: entry.hash,
          expectedHash: expected.hash,
          pinnedSize: entry.size,
          expectedSize: expected.size,
        });
      }
    }
  }
  return { total, drifts };
}

function refreshPins() {
  const { siteTexts, parsed } = loadSites();
  const originalTexts = new Map(siteTexts);
  const getBytes = makeByteReader(siteTexts);
  const changes = new Map();
  let total = 0;
  for (const site of SITES) {
    for (const entry of parsed.get(site.file)) total += 1;
  }

  for (let iteration = 0; iteration < 50; iteration += 1) {
    let changed = false;
    for (const site of SITES) {
      const text = siteTexts.get(site.file);
      const entries = site.parse(text);
      const updates = [];
      for (const entry of entries) {
        const expected = expectedFor(entry, getBytes);
        if (differs(entry, expected)) {
          updates.push({ ...entry, hash: expected.hash, size: expected.size });
          const changeKey = `${site.file}\0${entry.key}`;
          const existing = changes.get(changeKey);
          if (existing) {
            existing.newHash = expected.hash;
            existing.newSize = expected.size;
          } else {
            changes.set(changeKey, {
              site: site.file,
              key: entry.key,
              target: describeTarget(entry.target),
              oldHash: entry.hash,
              newHash: expected.hash,
              oldSize: entry.size,
              newSize: expected.size,
            });
          }
        }
      }
      if (updates.length > 0) {
        siteTexts.set(site.file, applyUpdates(text, updates));
        changed = true;
      }
    }
    if (!changed) break;
    if (iteration === 49) refuse('pin refresh did not converge within 50 iterations');
  }

  const changedFiles = [];
  for (const [file, text] of siteTexts) {
    if (text !== originalTexts.get(file)) {
      writeFileSync(path.join(repoRoot, file), text, 'utf8');
      changedFiles.push(file);
    }
  }

  const verification = checkPins();
  if (verification.drifts.length > 0) {
    for (const drift of verification.drifts) {
      console.error(
        `DRIFT ${drift.site}: ${drift.key} -> ${drift.target} (pinned ${drift.pinnedHash}, expected ${drift.expectedHash})`,
      );
    }
    refuse(`refresh left ${verification.drifts.length} drifted pin(s)`);
  }

  return { total, changes: [...changes.values()], changedFiles };
}

function main() {
  const args = process.argv.slice(2);
  let check = false;
  for (const arg of args) {
    if (arg === '--check') check = true;
    else if (arg === '--help' || arg === '-h') {
      console.log('Usage: node scripts/rewrite/refresh-source-pins.mjs [--check]');
      console.log('  --check  verify every source pin matches; exit non-zero on drift');
      return 0;
    } else {
      console.error(`Unknown argument: ${arg}`);
      return 2;
    }
  }

  if (check) {
    const { total, drifts } = checkPins();
    if (drifts.length === 0) {
      console.log(`Source pin check passed: ${total} pins across ${SITES.length} sites match.`);
      return 0;
    }
    for (const drift of drifts) {
      console.error(
        `DRIFT ${drift.site}: ${drift.key} -> ${drift.target} (pinned ${drift.pinnedHash}${drift.pinnedSize === undefined ? '' : ` size ${drift.pinnedSize}`}, expected ${drift.expectedHash}${drift.expectedSize === undefined ? '' : ` size ${drift.expectedSize}`})`,
      );
    }
    console.error(
      `Source pin check failed: ${drifts.length} drifted pin(s). Run: node scripts/rewrite/refresh-source-pins.mjs`,
    );
    return 1;
  }

  const { total, changes, changedFiles } = refreshPins();
  if (changes.length === 0) {
    console.log(`All ${total} source pins match; nothing to refresh.`);
    return 0;
  }
  for (const change of changes) {
    const sizeNote =
      change.oldSize === undefined ? '' : ` size ${change.oldSize}->${change.newSize}`;
    console.log(
      `UPDATE ${change.site}: ${change.key} -> ${change.target} ${change.oldHash} -> ${change.newHash}${sizeNote}`,
    );
  }
  console.log(`Refreshed ${changes.length} pin(s) in ${changedFiles.length} file(s).`);
  return 0;
}

try {
  process.exitCode = main();
} catch (error) {
  if (error instanceof PinError) {
    console.error(`REFUSED: ${error.message}`);
    process.exitCode = 1;
  } else {
    throw error;
  }
}
