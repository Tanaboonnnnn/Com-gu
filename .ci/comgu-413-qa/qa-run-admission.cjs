'use strict';

// One exact QA replacement. Observe the original; never cancel, dispatch, publish or delete.
const repository = 'Tanaboonnnnn/Com-gu';
const repositoryId = '1350683466';
const actorId = '160036858';
const workflowId = 455543379;
const branch = 'candidate/gemini-activity-v4.1.3-qa';
const originalHead = 'f1707949a2600c38c7bf91cec9fdd80370ab0ffc';
const expectedPrior = '3b8ba1e9e6995bd076ef9a343302c9813a304ab8';
const expectedPriorTree = '22342adf078754828c5656b5beb8f036e9069533';
const reviewedProduct = 'cf6afe780dc0219a19cb134637aa5637022311ae';
const exactCanonicalProduct = '866b7f6e4de71c28de06db6250a5d15104191713';
const exactCanonicalTree = '293115a9f3c1c4a239bfda262239b66125fd35fc';
const exactArchiveProduct = 'a0ea71b86dd6aad0aa452f7822404b1b9d3dc814';
const exactArchiveTree = '69ba36b33716b7eaf556c94537383eddb24930fa';
const exactRendererProduct = 'bdba5b5a096977b41fded27acad87a335eac5295';
const baseProduct = 'c1ed34ae8bad50e2e617c5e348a308de6c7ca137';
const productTree = 'f43bd6a44b4acfe63e380203a193ce58bef3758f';
const frozenProduct = 'e73e5ddfc7a42c5815d83aa1e4b3a146d2f2cfd9';
const shaPattern = /^[a-f0-9]{40}$/;
const live = new Set(['requested', 'waiting', 'queued', 'pending', 'in_progress']);
const caps = Object.freeze({
  'package-windows-x64': 175_000_000,
  'package-linux-x64': 350_000_000, 'package-linux-arm64': 330_000_000,
  'package-macos-arm64': 360_000_000,
  'cli-package-windows-x64': 62_000_000,
  'cli-package-linux-x64': 62_000_000, 'cli-package-linux-arm64': 62_000_000,
});
const files = Object.freeze([
  'ComGu-Setup-x64.exe', 'ComGu-macOS-arm64.dmg',
  'ComGu-macOS-arm64.zip', 'ComGu-Linux-x64.AppImage', 'ComGu-Linux-x64.deb',
  'ComGu-Linux-arm64.AppImage', 'ComGu-Linux-arm64.deb', 'ComGu-CLI-windows-x64.zip',
  'ComGu-CLI-linux-x64.tar.gz', 'ComGu-CLI-linux-arm64.tar.gz',
  'install.sh', 'install.ps1',
]);
const holdCap = 1_401_000_000;
const dayMs = 86_400_000;
const originalSingleRunCap = 3_300_000_000;

function environment(env) {
  if (!shaPattern.test(env.GITHUB_SHA || '') || [originalHead, expectedPrior, reviewedProduct].includes(env.GITHUB_SHA) ||
      !/^[1-9][0-9]{0,17}$/.test(env.GITHUB_RUN_ID || '') ||
      env.GITHUB_REF !== 'refs/heads/' + branch || env.GITHUB_REPOSITORY !== repository ||
      env.GITHUB_REPOSITORY_ID !== repositoryId || env.GITHUB_ACTOR_ID !== actorId ||
      env.GITHUB_EVENT_NAME !== 'push' || env.GITHUB_RUN_ATTEMPT !== '1' ||
      env.COMGU_STAGE_413_PRIOR_QA_SHA !== expectedPrior || env.COMGU_STAGE_413_PRIOR_QA_TREE !== expectedPriorTree ||
      env.COMGU_STAGE_413_CANONICAL_PRODUCT_SHA !== exactCanonicalProduct ||
      env.COMGU_STAGE_413_CANONICAL_PRODUCT_TREE !== exactCanonicalTree ||
      env.COMGU_STAGE_413_ARCHIVE_PRODUCT_SHA !== exactArchiveProduct ||
      env.COMGU_STAGE_413_ARCHIVE_PRODUCT_TREE !== exactArchiveTree || env.RUNNER_ENVIRONMENT !== 'github-hosted' ||
      env.COMGU_STAGE_413_BASE_PRODUCT_SHA !== baseProduct || env.COMGU_STAGE_413_RENDERER_PRODUCT_SHA !== exactRendererProduct ||
      env.COMGU_STAGE_413_RENDERER_PRODUCT_TREE !== 'f74a03796710a0dddc3db9f9bf5ea9ac06a1a4db' ||
      env.COMGU_STAGE_413_REVIEWED_PRODUCT_SHA !== reviewedProduct || env.COMGU_STAGE_413_SOURCE_SHA !== reviewedProduct ||
      env.COMGU_STAGE_413_FROZEN_PRODUCT_SHA !== frozenProduct || env.COMGU_STAGE_413_SOURCE_TREE !== productTree) {
    throw Error('unexpected-run-context');
  }
  return { head: env.GITHUB_SHA, runId: env.GITHUB_RUN_ID, product: env.COMGU_STAGE_413_SOURCE_SHA };
}

function matchesRun(run, sha) {
  return run?.workflow_id === workflowId && run.run_attempt === 1 && run.event === 'push' &&
    run.head_sha === sha && run.head_branch === branch && String(run.repository?.id) === repositoryId &&
    String(run.actor?.id) === actorId && String(run.triggering_actor?.id) === actorId &&
    Number.isSafeInteger(run.id) && run.id > 0;
}

function evaluate(context, expectedRef, old, current) {
  if (expectedRef?.ref !== 'refs/heads/' + branch || expectedRef?.object?.type !== 'commit' ||
      expectedRef.object.sha !== context.head) throw Error('branch-head-moved');
  if (!Array.isArray(current?.workflow_runs) || current.total_count !== 1 || current.workflow_runs.length !== 1) {
    throw Error('missing-or-duplicate-recovery-run');
  }
  const run = current.workflow_runs[0];
  if (!matchesRun(run, context.head) || String(run.id) !== context.runId || !live.has(run.status)) {
    throw Error('recovery-run-identity-mismatch');
  }
  if (!Array.isArray(old?.workflow_runs) || ![0, 1].includes(old.total_count) ||
      old.workflow_runs.length !== old.total_count) throw Error('unexpected-original-inventory');
  const observed = old.workflow_runs[0];
  if (!observed) return null;
  if (!matchesRun(observed, originalHead) || String(observed.id) === context.runId ||
      ![...live, 'completed'].includes(observed.status)) throw Error('unexpected-original-inventory');
  return { id: observed.id, state: observed.status }; // Only the exact owner-approved original can be observed.
}

function inspectArchives(c, payload, now) {
  if (Object.values(caps).reduce((p, n) => p + n, 0) !== holdCap ||
      holdCap + originalSingleRunCap > 4_930_000_000 ||
      payload?.total_count !== 7 || !Array.isArray(payload.artifacts) || payload.artifacts.length !== 7) {
    throw Error('archive-inventory-invalid');
  }
  const seenNames = new Set(), seenIds = new Set();
  const out = payload.artifacts.map(a => {
    const owner = a?.workflow_run, made = Date.parse(a?.created_at), expires = Date.parse(a?.expires_at);
    if (!a || !Object.hasOwn(caps, a.name) || seenNames.has(a.name) || seenIds.has(a.id) ||
        !Number.isSafeInteger(a.id) || a.id <= 0 || !Number.isSafeInteger(a.size_in_bytes) ||
        a.size_in_bytes <= 0 || a.size_in_bytes > caps[a.name] ||
        !/^sha256:[a-f0-9]{64}$/.test(a.digest || '') || a.expired !== false ||
        !Number.isFinite(made) || !(expires > now && expires > made && expires - made <= dayMs) ||
        String(owner?.id) !== c.runId || String(owner.repository_id) !== repositoryId ||
        String(owner.head_repository_id) !== repositoryId || owner.head_branch !== branch ||
        owner.head_sha !== c.head) throw Error('archive-inventory-invalid');
    seenNames.add(a.name); seenIds.add(a.id);
    return { name: a.name, id: a.id, bytes: a.size_in_bytes, digest: a.digest, expires: a.expires_at };
  }).sort((a,b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
  const bytes = out.reduce((sum, a) => sum + a.bytes, 0);
  if (bytes > holdCap || seenNames.size !== 7 || seenIds.size !== 7) throw Error('archive-inventory-invalid');
  return { bytes, slots: out };
}

function inspectManifest(manifest) {
  if (manifest.length > 4096 || !manifest.endsWith('\n')) throw Error('assembly-manifest-invalid');
  const rows = manifest.slice(0,-1).split('\n');
  if (rows.length !== files.length) throw Error('assembly-manifest-invalid');
  return rows.map((line, i) => {
    const m = /^([a-f0-9]{64})  ([a-zA-Z0-9._-]+)$/.exec(line);
    if (!m || m[2] !== files[i]) throw Error('assembly-manifest-invalid');
    return { name: m[2], sha256: m[1] };
  });
}

const roles = new Set(['ref', 'original', 'current']);
const categories = new Set([
  'invalid-request', 'token-missing-or-invalid', 'timeout', 'transport',
  'redirect-or-response-url', 'http-401', 'http-403', 'http-404', 'http-429', 'http-5xx', 'http-other',
  'response-type', 'body-absent', 'body-size', 'json-invalid',
]);
const tokenShape = /^[\x21-\x7e]{20,1024}$/;
const maxBytes = 300_000;
const base = 'https://api.github.com/repos/Tanaboonnnnn/Com-gu';
const refPath = '/git/ref/heads/candidate/gemini-activity-v4.1.3-qa';
class ObservationFailure extends Error {
  constructor(role, category) {
    super('observation refusal');
    this.role = role;
    this.category = category;
  }
}
function safeObservationFailure(err) {
  if (!(err instanceof ObservationFailure) || !roles.has(err.role) || !categories.has(err.category)) {
    return 'observation-failed';
  }
  return err.role + ':' + err.category;
}
function requestUrl(context, role) {
  // Environment and run identity are verified before this read.
  if (!roles.has(role) || !shaPattern.test(context?.head || '') || context.head === originalHead) {
    throw new ObservationFailure(role, 'invalid-request');
  }
  if (role === 'ref') return base + refPath;
  const head = role === 'original' ? originalHead : context.head;
  return base + '/actions/runs?head_sha=' + head + '&per_page=2';
}
function requestCategory(error) {
  return error?.name === 'TimeoutError' || error?.name === 'AbortError' ? 'timeout' : 'transport';
}
function httpCategory(status) {
  if ([401,403,404,429].includes(status)) return 'http-' + status;
  if (Number.isInteger(status) && status >= 500 && status <= 599) return 'http-5xx';
  return 'http-other';
}
async function observeExact(context, role, token, authenticated, fetchRequest = fetch) {
  const url = requestUrl(context, role);
  const headers = {
    accept: 'application/vnd.github+json',
    'user-agent': 'ComGu-QA-read-only-qualification',
    'x-github-api-version': '2022-11-28',
    'cache-control': 'no-cache',
  };
  if (authenticated === true) {
    if (typeof token !== 'string' || !tokenShape.test(token)) {
      throw new ObservationFailure(role, 'token-missing-or-invalid');
    }
    headers.authorization = 'Bearer ' + token;
  } else if (authenticated !== false || token != null) {
    throw new ObservationFailure(role, 'invalid-request');
  }
  let res;
  try {
    res = await fetchRequest(url, {
      method: 'GET', headers, redirect: 'error', cache: 'no-store', signal: AbortSignal.timeout(8_000),
    });
  } catch (error) {
    throw new ObservationFailure(role, requestCategory(error));
  }
  if (res?.url !== url || res?.redirected !== false) throw new ObservationFailure(role, 'redirect-or-response-url');
  if (res.status !== 200) throw new ObservationFailure(role, httpCategory(res.status));
  const media = res.headers.get('content-type') || '';
  if (!/^application\/(?:json|vnd\.github\+json)(?:[ \t]*;|$)/i.test(media)) {
    throw new ObservationFailure(role, 'response-type');
  }
  if (!res.body) throw new ObservationFailure(role, 'body-absent');
  const reader = res.body.getReader(), chunks = [];
  let length = 0;
  try {
    while (true) {
      let next;
      try { next = await reader.read(); }
      catch (error) { throw new ObservationFailure(role, requestCategory(error)); }
      if (next.done) break;
      length += next.value.byteLength;
      if (length > maxBytes) {
        await reader.cancel().catch(() => {});
        throw new ObservationFailure(role, 'body-size');
      }
      chunks.push(Buffer.from(next.value));
    }
  } finally { reader.releaseLock(); }
  if (length === 0) throw new ObservationFailure(role, 'body-absent');
  try { return JSON.parse(Buffer.concat(chunks, length).toString('utf8')); }
  catch { throw new ObservationFailure(role, 'json-invalid'); }
}

async function getArtifactInventoryForReceipt(context, token) {
  const path = '/actions/runs/' + context.runId + '/artifacts?per_page=12';
  const headers = {
    accept: 'application/vnd.github+json',
    'user-agent': 'ComGu-QA-read-only-qualification',
    'x-github-api-version': '2022-11-28',
    'cache-control': 'no-cache',
  };
  if (token) headers.authorization = 'Bearer ' + token;
  const res = await fetch('https://api.github.com/repos/' + repository + path, {
    headers, redirect: 'error', cache: 'no-store', signal: AbortSignal.timeout(8000),
  });
  if (res.status !== 200 || !res.headers.get('content-type')?.includes('json') || !res.body) {
    throw Error('github-observation-unavailable');
  }
  const r = res.body.getReader(), chunks = [];
  let length = 0;
  try {
    while (true) {
      const next = await r.read();
      if (next.done) break;
      length += next.value.byteLength;
      if (length > 300000) {
        await r.cancel().catch(() => {});
        throw Error('github-observation-size');
      }
      chunks.push(Buffer.from(next.value));
    }
  } finally { r.releaseLock(); }
  try { return JSON.parse(Buffer.concat(chunks, length).toString('utf8')); }
  catch { throw Error('github-response-not-json'); }
}

function stagingJobAllowed(job, env) {
  const slot = env.COMGU_QA_RELEASE_SLOT;
  if (job === 'package') return slot === 'package-windows-x64' && env.RUNNER_OS === 'Windows' && env.RUNNER_ARCH === 'X64';
  if (job === 'cli-package') {
    return (slot === 'cli-package-windows-x64' && env.RUNNER_OS === 'Windows' && env.RUNNER_ARCH === 'X64') ||
      (slot === 'cli-package-linux-x64' && env.RUNNER_OS === 'Linux' && env.RUNNER_ARCH === 'X64') ||
      (slot === 'cli-package-linux-arm64' && env.RUNNER_OS === 'Linux' && env.RUNNER_ARCH === 'ARM64');
  }
  if (job !== 'package-other') return false;
  return (slot === 'package-macos-arm64' && env.RUNNER_OS === 'macOS' && env.RUNNER_ARCH === 'ARM64') ||
    (slot === 'package-linux-x64' && env.RUNNER_OS === 'Linux' && env.RUNNER_ARCH === 'X64') ||
    (slot === 'package-linux-arm64' && env.RUNNER_OS === 'Linux' && env.RUNNER_ARCH === 'ARM64');
}

async function main() {
  const c = environment(process.env), mode = process.argv[2];
  if (process.argv.length !== 3 || !['initial', 'checkpoint', 'staging', 'receipt'].includes(mode)) throw Error('bad-observation-mode');
  const staging = mode === 'staging', receiving = mode === 'receipt';
  const job = process.env.GITHUB_JOB;
  if (staging && !stagingJobAllowed(job, process.env)) throw Error('unexpected-staging-context');
  if (receiving && (job !== 'assemble' || process.env.RUNNER_OS !== 'Linux')) throw Error('unexpected-assembly-context');
  const observeKey = process.env.COMGU_QA_OBSERVE_READ_TOKEN;
  const receiptKey = process.env.COMGU_QA_ARTIFACTS_READ_TOKEN;
  if ((!staging && observeKey !== undefined) || (!receiving && receiptKey !== undefined) ||
      (staging && receiptKey !== undefined) || (receiving && observeKey !== undefined)) throw Error('unexpected-observation-credentials');
  const token = staging ? observeKey : receiving ? receiptKey : undefined;
  const authenticated = staging || receiving;
  const [ref, old, current] = await Promise.all([
    observeExact(c, 'ref', token, authenticated),
    observeExact(c, 'original', token, authenticated),
    observeExact(c, 'current', token, authenticated),
  ]);
  const original = evaluate(c, ref, old, current);
  console.log('QA admission: one exact replacement run; original observation ' +
    (original ? original.state + ' / ' + original.id : 'not listed') + '.');
  if (!receiving) return;
  const archiveData = await getArtifactInventoryForReceipt(c, token);
  const bundle = inspectArchives(c, archiveData, Date.now());
  const { readFile, lstat } = require('node:fs/promises');
  const { createHash } = require('node:crypto');
  const bytes = await readFile('release/SHA256SUMS.txt');
  const manifest = inspectManifest(bytes.toString('utf8'));
  for (const record of manifest) {
    const file = await lstat('release/' + record.name);
    if (!file.isFile() || file.isSymbolicLink() || !Number.isSafeInteger(file.size) || file.size <= 0) {
      throw Error('assembly-manifest-invalid');
    }
    record.bytes = file.size;
  }
  const windows = {};
  for (const arch of ['x64']) {
    const name = 'ComGu-Setup-' + arch + '.exe', expected = manifest.find(m => m.name === name).sha256;
    const contents = await readFile('release/comgu-verified-windows-' + arch + '.sha256', 'utf8');
    const helper = process.env['COMGU_QA_ASSEMBLE_HELPER_' + arch.toUpperCase()] ?? '';
    const pin = process.env['COMGU_QA_ASSEMBLE_PIN_' + arch.toUpperCase()] ?? '';
    const safeDigest = /^[a-f0-9]{64}$/;
    if (!safeDigest.test(helper) || !safeDigest.test(pin) ||
        contents !== expected + '  ' + name + '\nhelper-sha256:' + helper + '\napp-asar-pin-sha256:' + pin + '\n') {
      throw Error('assembly-manifest-invalid');
    }
    windows[arch] = { installerSha256: expected, helperSha256: helper, archivePinSha256: pin };
  }
  const receipt = {
    version: '4.1.3', repositoryId, workflowId, runId: c.runId, runAttempt: 1,
    head: c.head, product: c.product, productTree, bytes: bundle.bytes, slots: bundle.slots, files: manifest,
    manifestSha256: createHash('sha256').update(bytes).digest('hex'), installedWindows: windows,
  };
  const json = JSON.stringify(receipt);
  if (json.length > 10000) throw Error('assembly-manifest-invalid');
  console.log('COMGU-4.1.3-QUALIFIED-ARCHIVES ' + json);
}

module.exports = { environment, stagingJobAllowed, evaluate, inspectArchives, inspectManifest, caps, files, requestUrl, observeExact, safeObservationFailure };
if (require.main === module) {
  const safe = new Set(['unexpected-run-context', 'bad-observation-mode', 'branch-head-moved',
    'missing-or-duplicate-recovery-run', 'recovery-run-identity-mismatch', 'unexpected-original-inventory',
    'archive-inventory-invalid', 'assembly-manifest-invalid', 'github-observation-unavailable',
    'github-observation-size', 'github-response-not-json', 'unexpected-assembly-context', 'unexpected-staging-context',
    'unexpected-observation-credentials']);
  main().catch(error => {
    console.error('QA admission blocked: ' + (error instanceof ObservationFailure ? safeObservationFailure(error) :
      safe.has(error?.message) ? error.message : 'observation-failed'));
    process.exitCode = 1;
  });
}
