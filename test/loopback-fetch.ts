// CI test fixtures may provide their own mock fetchers; if a call accidentally
// falls through to the runtime, never send it outside the local test server.
const runtimeFetch = globalThis.fetch;
globalThis.fetch = (input, init) => {
  const target = new URL(input instanceof Request ? input.url : input);
  if (!['127.0.0.1', '[::1]', 'localhost'].includes(target.hostname)) {
    throw new Error('Non-loopback fetch prohibited in native QA');
  }
  return runtimeFetch(input, { ...init, redirect: init?.redirect === 'manual' ? 'manual' : 'error' });
};
