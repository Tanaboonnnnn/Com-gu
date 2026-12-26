/**
 * Project job tools for the ChatGPT Core connector.
 *
 * The same four tools Gemini exposes (run_project_task, job_status, job_logs, cancel_job)
 * so both sides share one contract: a fixed test/build/typecheck task in the approved
 * Windows sandbox, a durable receipt, and a local approval dialog. Scope is the proven
 * ChatGPT conversation (or the connection's transport identity) plus the exact approved
 * folder, never a model-supplied identifier.
 */
import { createHash } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { z } from 'zod';
import { effectiveCapabilities, enabledRoots, getConfig } from './config.js';
import { currentCall } from './mcp/call-context.js';
import { execCallerPrincipal } from './codex/ownership.js';
import { fail, type ToolResult } from './mcp/kernel.js';
import { runGeminiProjectTask, type GeminiProjectTask } from './gemini-project-runner.js';
import type { Root } from '../shared/types.js';
// @ts-expect-error JavaScript journal also runs in the standalone Node test suite.
import { createJobRegistry } from '../../extras/gemini-preview/job-registry.mjs';

type Scope = { principal: string; grantId: string };
type Task = GeminiProjectTask;
const tasks = ['test', 'build', 'typecheck'] as const;
const jobIdPattern = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const requestIdPattern = /^[A-Za-z0-9_.:-]{8,128}$/;
const result = (data: unknown): ToolResult => ({ isError: false, content: [{ type: 'text', text: JSON.stringify(data) }] });

export interface GptJobToolDefinition {
  name: string;
  description: string;
  inputSchema: z.ZodType;
  annotations: { readOnlyHint: boolean; destructiveHint: boolean; idempotentHint: boolean; openWorldHint: boolean };
  handler(args: never): Promise<ToolResult>;
}

export interface GptJobTools {
  definitions(): GptJobToolDefinition[];
  close(): Promise<void>;
}

interface Options {
  journal: string;
  confirm?: (request: { root: string; task: Task }, signal?: AbortSignal) => Promise<boolean>;
  runner?: typeof runGeminiProjectTask;
}

async function nativeConfirm(request: { root: string; task: Task }, signal?: AbortSignal): Promise<boolean> {
  const { dialog } = await import('electron');
  const answer = await dialog.showMessageBox({
    type: 'warning',
    title: 'ComGu',
    buttons: ['Deny', 'Allow this task'],
    defaultId: 0,
    cancelId: 0,
    message: 'Allow this project task to run in the ComGu Windows sandbox?',
    detail: `${request.root}: ${request.task}\nThis runs the project's existing script only inside the approved Windows sandbox.`,
    ...(signal ? { signal } : {})
  });
  return answer.response === 1;
}

export function createGptJobTools(options: Options): GptJobTools {
  const confirm = options.confirm ?? nativeConfirm;
  const runner = options.runner ?? runGeminiProjectTask;
  let registry: ReturnType<typeof createJobRegistry> | undefined;
  let closed = false;

  const digest = (parts: unknown) => createHash('sha256').update(JSON.stringify(parts)).digest('hex');
  const grantIdFor = (root: Root) => digest(['gpt-job', root.name, root.path]);
  const rootForGrant = (grantId: string) =>
    enabledRoots(getConfig().roots).find(root => grantIdFor(root) === grantId) ?? null;

  async function authorize(scope: Scope): Promise<boolean> {
    if (closed || getConfig().readOnly || !effectiveCapabilities(getConfig()).command) return false;
    const root = rootForGrant(scope.grantId);
    if (!root) return false;
    try {
      await fs.realpath(root.path);
      return true;
    } catch {
      return false;
    }
  }

  const getRegistry = () => registry ??= createJobRegistry({
    file: options.journal,
    authorize,
    redact: (message: string) => message === 'Project task produced output (contents withheld).' ? message : '[output withheld]',
    async approve({ scope, spec, signal }: { scope: Scope; spec: { task: Task }; signal: AbortSignal }) {
      const root = rootForGrant(scope.grantId);
      if (!root || !tasks.includes(spec.task) || !await authorize(scope)) return false;
      return confirm({ root: root.name, task: spec.task }, signal);
    },
    async run({ scope, spec, signal, onOutput }: { scope: Scope; spec: { task: Task }; signal: AbortSignal; onOutput(chunk: string): void }) {
      const root = rootForGrant(scope.grantId);
      if (!root || !tasks.includes(spec.task) || !await authorize(scope)) throw new Error('JOB_DENIED');
      const real = await fs.realpath(root.path);
      return runner({ root: real, task: spec.task, scope, signal, authorize, onOutput });
    }
  });

  function selection(workspace: string | undefined): string | null {
    const roots = enabledRoots(getConfig().roots);
    if (roots.length > 1) return typeof workspace === 'string' && roots.some(root => root.name === workspace) ? workspace : null;
    return roots[0]?.name ?? null;
  }

  function scopeFor(workspace: string | undefined): Scope | null {
    const name = selection(workspace);
    if (!name) return null;
    const caller = currentCall()?.caller;
    const principal = execCallerPrincipal(caller?.conversationId ?? null, caller?.transportKey ?? null);
    if (!principal) return null;
    const root = enabledRoots(getConfig().roots).find(candidate => candidate.name === name);
    return root ? { principal, grantId: grantIdFor(root) } : null;
  }

  function failure(error: unknown): ToolResult {
    const message = error instanceof Error ? error.message : '';
    return fail(message.startsWith('JOB_') ? message : 'JOB_UNAVAILABLE: the project job service is not available.');
  }

  async function scoped(workspace: string | undefined): Promise<Scope | ToolResult> {
    const scope = scopeFor(workspace);
    if (!scope) return fail('WORKSPACE_REQUIRED: choose one enabled folder from the workspace field.');
    if (!await authorize(scope)) return fail('CAPABILITY_DENIED: project tasks need the command permission and an enabled folder.');
    return scope;
  }

  const isResult = (value: Scope | ToolResult): value is ToolResult => 'content' in value;

  function definitions(): GptJobToolDefinition[] {
    const roots = enabledRoots(getConfig().roots);
    const multi = roots.length > 1;
    const workspace = multi
      ? { workspace: z.string().min(1).max(32).describe('Choose one enabled folder name. All paths in this call refer to this folder only.') }
      : {};
    return [
      {
        name: 'run_project_task',
        description: 'Queue a locally approved Node project test, build or typecheck in the ComGu Windows sandbox. Use a unique request_id for a new run and reuse it if a reply is lost. Returns a job_id.',
        inputSchema: z.object({
          task: z.enum(tasks),
          request_id: z.string().min(8).max(128).regex(requestIdPattern),
          ...workspace
        }).strict(),
        annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: false },
        handler: (async (args: { task: Task; request_id: string; workspace?: string }) => {
          const scope = await scoped(args.workspace);
          if (isResult(scope)) return scope;
          try {
            return result(await getRegistry().start(scope, { requestId: args.request_id, spec: { task: args.task } }));
          } catch (error) {
            return failure(error);
          }
        }) as GptJobToolDefinition['handler']
      },
      {
        name: 'job_status',
        description: 'Read an existing project job status and actual exit code without starting a new run.',
        inputSchema: z.object({
          job_id: z.string().regex(jobIdPattern),
          ...workspace
        }).strict(),
        annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
        handler: (async (args: { job_id: string; workspace?: string }) => {
          const scope = await scoped(args.workspace);
          if (isResult(scope)) return scope;
          try {
            return result(await getRegistry().status(scope, args.job_id));
          } catch (error) {
            return failure(error);
          }
        }) as GptJobToolDefinition['handler']
      },
      {
        name: 'job_logs',
        description: 'Read a bounded page of available job log events using a cursor. Raw command output is not shared by default.',
        inputSchema: z.object({
          job_id: z.string().regex(jobIdPattern),
          cursor: z.number().int().min(0).optional(),
          ...workspace
        }).strict(),
        annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
        handler: (async (args: { job_id: string; cursor?: number; workspace?: string }) => {
          const scope = await scoped(args.workspace);
          if (isResult(scope)) return scope;
          try {
            return result(await getRegistry().logs(scope, args.job_id, args.cursor ?? 0));
          } catch (error) {
            return failure(error);
          }
        }) as GptJobToolDefinition['handler']
      },
      {
        name: 'cancel_job',
        description: 'Ask the native backend to stop a project job. Cancelling is not confirmed cancelled.',
        inputSchema: z.object({
          job_id: z.string().regex(jobIdPattern),
          ...workspace
        }).strict(),
        annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: false },
        handler: (async (args: { job_id: string; workspace?: string }) => {
          const scope = await scoped(args.workspace);
          if (isResult(scope)) return scope;
          try {
            return result(await getRegistry().cancel(scope, args.job_id));
          } catch (error) {
            return failure(error);
          }
        }) as GptJobToolDefinition['handler']
      }
    ];
  }

  return {
    definitions,
    async close() {
      closed = true;
      await registry?.close();
      registry = undefined;
    }
  };
}
