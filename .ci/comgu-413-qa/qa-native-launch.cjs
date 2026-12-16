'use strict';
// Disposable native fixture launcher only, never included in the product archive.
const fs = require('node:fs');
const p = require('node:path');
const launchStages = Object.freeze(['bootstrap-entered','fixture-loaded','fixture-load-module','fixture-load-permission','fixture-load-other']);
const temp = process.env.TEMP || '';
const boot = process.env.COMGU_QA_BOOT_FILE || '';
const nonce = process.env.COMGU_QA_ELECTRON_NONCE || '';
const admit = process.platform === 'win32' && ['x64','arm64'].includes(process.arch) &&
  process.env.GITHUB_ACTIONS === 'true' && process.env.RUNNER_ENVIRONMENT === 'github-hosted' &&
  process.env.GITHUB_REPOSITORY === 'Tanaboonnnnn/Com-gu' &&
  process.env.GITHUB_REF === 'refs/heads/candidate/gemini-activity-v4.1.3-qa' &&
  process.env.GITHUB_EVENT_NAME === 'push' && process.env.GITHUB_RUN_ATTEMPT === '1' &&
  process.env.COMGU_QA_NATIVE === '1' && process.env.COMGU_QA_SYNTHETIC_ONLY === '1' &&
  /^[a-f0-9]{32}$/.test(nonce) && p.isAbsolute(temp) &&
  p.basename(temp) === 'fixture' && /^comgu-native-[a-f0-9]{10}$/.test(p.basename(p.dirname(temp))) &&
  boot === p.join(temp, 'native-electron-boot.txt');
if (!admit) process.exit(41);
const write = phase => {
  if (!launchStages.includes(phase)) process.exit(42);
  fs.appendFileSync(boot, phase + '\n', {encoding:'ascii'});
};
let ownReceipt = false;
try {
  fs.writeFileSync(boot, 'bootstrap-entered\n', {encoding:'ascii',flag:'wx'});
  ownReceipt = true;
  require('./qa-native-fixture.cjs');
  write('fixture-loaded');
} catch (error) {
  try {
    if (ownReceipt) write(['ERR_MODULE_NOT_FOUND','MODULE_NOT_FOUND','ERR_UNKNOWN_BUILTIN_MODULE','ERR_DLOPEN_FAILED'].includes(error?.code) ? 'fixture-load-module' :
      ['EACCES','EPERM'].includes(error?.code) ? 'fixture-load-permission' : 'fixture-load-other');
  } catch { /* do not expose inner bootstrap data */ }
  process.exit(43);
}
