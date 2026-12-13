import { describe, expect, it } from 'vitest';
import { runtimeProfile } from '../src/main/runtime/profile.js';

describe('runtime profiles', () => {
  it('keeps Electron and durable runs on Desktop but retires browser-backed features', () => {
    expect(runtimeProfile('desktop-app')).toEqual({
      name: 'desktop-app',
      browser: false,
      sessions: false,
      goal: false,
      agents: false,
      desktop: true,
      durableRuns: true,
      electronFrontend: true
    });
  });

  it('hard-disables browser/session/Goal/agents for CLI regardless of persisted settings', () => {
    expect(runtimeProfile('cli')).toEqual({
      name: 'cli',
      browser: false,
      sessions: false,
      goal: false,
      agents: false,
      desktop: true,
      durableRuns: true,
      electronFrontend: false
    });
  });
});
