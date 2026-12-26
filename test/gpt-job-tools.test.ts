import { mkdtemp, mkdir, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
import { expect, test, vi } from 'vitest';
import { z } from 'zod';
import { defaultConfig, getConfig, initConfigPath, saveConfig } from '../src/main/config.js';
import { createGptJobTools } from '../src/main/gpt-job-tools.js';
import { emptyEvidence, runInCallContext, type CallContext } from '../src/main/mcp/call-context.js';

function callAs<T>(conversationId: string | null, transportKey: string | null, fn: () => Promise<T>): Promise<T> {
  const context: CallContext = {
    startedAt: Date.now(), transportKey, agent: null,
    caller: { transportKey, requestId: null, conversationId },
    outcome: null, evidence: emptyEvidence()
  };
  return runInCallContext(context, fn);
}

async function fixture(confirm = vi.fn(async () => true)) {
  const dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-gpt-jobs-')));
  const repo = path.join(dir, 'repo');
  await mkdir(repo);
  await writeFile(path.join(repo, 'package.json'), '{}');
  initConfigPath(dir);
  await saveConfig({ ...defaultConfig(), roots: [{ name: 'repo', path: repo }] });
  const runner = vi.fn(async () => ({ exitCode: 0 }));
  const tools = createGptJobTools({ journal: path.join(dir, 'jobs.sqlite'), confirm, runner });
  const call = async (name: string, args: unknown, conversationId: string | null = 'chat-one', transportKey: string | null = 'transport-one') => {
    const definition = tools.definitions().find(candidate => candidate.name === name);
    if (!definition) throw new Error('missing tool ' + name);
    const parsed = definition.inputSchema.parse(args);
    return await callAs(conversationId, transportKey, () => definition.handler(parsed as never)) as unknown as {
      isError?: boolean; content: Array<{ text?: string }>;
    };
  };
  const value = (result: { content: { text?: string }[] }) => JSON.parse(result.content[0]?.text ?? '{}');
  const cleanup = async () => { await tools.close(); await rm(dir, { recursive: true, force: true }); };
  return { dir, repo, tools, runner, confirm, call, value, cleanup };
}

test('defines the same four job tools as Gemini, with workspace only when several folders are enabled', async () => {
  const f = await fixture();
  try {
    expect(f.tools.definitions().map(tool => tool.name)).toEqual(['run_project_task', 'job_status', 'job_logs', 'cancel_job']);
    const single = z.toJSONSchema(f.tools.definitions()[0]!.inputSchema);
    expect(JSON.stringify(single)).not.toContain('workspace');
    await saveConfig({ ...getConfig(), roots: [...getConfig().roots, { name: 'other', path: path.join(f.dir, 'other') }] });
    const multi = z.toJSONSchema(f.tools.definitions()[0]!.inputSchema);
    expect(JSON.stringify(multi)).toContain('workspace');
    expect(multi.required).toContain('workspace');
  } finally { await f.cleanup(); }
});

test('runs an approved project task for the proven conversation and keeps its receipt', async () => {
  const f = await fixture();
  try {
    const started = f.value(await f.call('run_project_task', { task: 'test', request_id: 'gpt-job-0001' }));
    expect(started.job_id).toMatch(/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
    await vi.waitFor(() => expect(f.runner).toHaveBeenCalledTimes(1), { timeout: 1500 });
    await wait(10);
    const status = f.value(await f.call('job_status', { job_id: started.job_id }));
    expect(status).toMatchObject({ state: 'succeeded', exit_code: 0 });
    expect(f.confirm).toHaveBeenCalledTimes(1);
    expect(f.runner).toHaveBeenCalledWith(expect.objectContaining({ root: expect.stringMatching(/repo$/), task: 'test' }));
    const replay = f.value(await f.call('run_project_task', { task: 'test', request_id: 'gpt-job-0001' }));
    expect(replay.job_id).toBe(started.job_id);
    expect(f.runner).toHaveBeenCalledTimes(1);
    const other = await f.call('job_status', { job_id: started.job_id }, 'chat-two', 'transport-two');
    expect(other.isError).toBe(true);
    expect(other.content[0]?.text).toContain('JOB_NOT_FOUND');
    const logs = f.value(await f.call('job_logs', { job_id: started.job_id }));
    expect(logs.job_id).toBe(started.job_id);
  } finally { await f.cleanup(); }
});

test('a denied approval stays blocked and never launches the runner', async () => {
  const f = await fixture(vi.fn(async () => false));
  try {
    const started = f.value(await f.call('run_project_task', { task: 'build', request_id: 'gpt-job-0002' }));
    await vi.waitFor(async () => {
      expect(f.value(await f.call('job_status', { job_id: started.job_id })).state).toBe('blocked');
    }, { timeout: 1500 });
    expect(f.runner).not.toHaveBeenCalled();
  } finally { await f.cleanup(); }
});

test('jobs need the command permission, an enabled folder and a proven caller', async () => {
  const f = await fixture();
  try {
    await saveConfig({ ...getConfig(), capabilities: { ...getConfig().capabilities, command: false } });
    const denied = await f.call('run_project_task', { task: 'test', request_id: 'gpt-job-0003' });
    expect(denied.isError).toBe(true);
    expect(denied.content[0]?.text).toContain('CAPABILITY_DENIED');
    await saveConfig({ ...getConfig(), capabilities: { ...getConfig().capabilities, command: true }, readOnly: true });
    const readOnly = await f.call('run_project_task', { task: 'test', request_id: 'gpt-job-0004' });
    expect(readOnly.isError).toBe(true);
    await saveConfig({ ...getConfig(), readOnly: false });
    const anonymous = await f.call('run_project_task', { task: 'test', request_id: 'gpt-job-0005' }, null, null);
    expect(anonymous.isError).toBe(true);
    expect(anonymous.content[0]?.text).toContain('WORKSPACE_REQUIRED');
    expect(f.runner).not.toHaveBeenCalled();
  } finally { await f.cleanup(); }
});
