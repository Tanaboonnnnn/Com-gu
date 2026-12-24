import assert from 'node:assert/strict';
import test from 'node:test';
import { compare, reference } from './compare.mjs';

test('comparator accepts the independently captured reference projection',()=>{
  assert.deepEqual(compare(structuredClone(reference)),[]);
});
test('credential lanes and metadata cannot silently collapse',()=>{
  const r=structuredClone(reference);
  r.credentials.independent=false;
  r.desktopMetadataWithCoreCredential.status=200;
  assert.deepEqual(compare(r),['credentials: mismatch','desktopMetadataWithCoreCredential: mismatch']);
});
test('still-listed does not mean still-authorized',()=>{
  const r=structuredClone(reference);
  r.cachedCoreRead=structuredClone(reference.coreRead);
  r.cachedDesktopObserve=structuredClone(reference.desktopObserve);
  assert.deepEqual(compare(r),['cachedCoreRead: mismatch','cachedDesktopObserve: mismatch']);
});
test('fresh listener must not inherit revoked discovery or rotate stable credentials',()=>{
  const r=structuredClone(reference);
  r.freshDesktopDiscovery.names=['observe'];
  r.credentialsAfterRestart.desktopUnchanged=false;
  assert.deepEqual(compare(r),['credentialsAfterRestart: mismatch','freshDesktopDiscovery: mismatch']);
});
test('incomplete or extraneous evidence does not pass',()=>{
  const r=structuredClone(reference);
  delete r.coreRead;
  r.unexpected={some:'untracked data'};
  assert.deepEqual(compare(r),['coreRead: missing','unexpected observation fields: 1']);
});

test('OAuth metadata projection confirms exact scope and empty lists without retaining values',()=>{
  const r=structuredClone(reference);
  r.coreMetadata.oauthServersEmpty=false;
  r.desktopMetadata.scopesEmpty=false;
  assert.deepEqual(compare(r),['coreMetadata: mismatch','desktopMetadata: mismatch']);
});
