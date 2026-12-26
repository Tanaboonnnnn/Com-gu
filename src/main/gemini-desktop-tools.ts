import { z } from 'zod';
import type { Capabilities } from '../shared/types.js';
import type { DesktopDriver } from './desktop/driver.js';
import { registerDesktopTools } from './mcp/tools-desktop.js';
import {
  fail,
  type SurfaceRegistrar,
  type ToolAnnotations,
  type ToolContext,
  type ToolResult
} from './mcp/kernel.js';

export interface GeminiDesktopOptions {
  driver: () => DesktopDriver | Promise<DesktopDriver>;
  caps: () => Capabilities;
  privacyScreenshots: () => boolean;
}

export interface GeminiDesktopTool {
  name: string;
  description: string;
  inputSchema: Record<string, unknown>;
  annotations?: ToolAnnotations;
}

interface CollectedTool {
  config: { description: string; inputSchema: z.ZodType; annotations?: ToolAnnotations };
  handler: (args: never) => Promise<ToolResult>;
}

function jsonSchemaOf(schema: z.ZodType): Record<string, unknown> {
  const standard = (schema as unknown as {
    '~standard'?: { jsonSchema?: { input?: (options: { target: string }) => Record<string, unknown> } };
  })['~standard'];
  const result = standard?.jsonSchema?.input
    ? standard.jsonSchema.input({ target: 'draft-2020-12' })
    : z.toJSONSchema(schema, { target: 'draft-2020-12', io: 'input' });
  return { type: 'object', ...result };
}

/** One adapter per authenticated Gemini session. The observe/computer tools are the same
 * registration GPT's Desktop connector uses, gated only by the host screen/control/clipboard
 * permissions — there is no separate Gemini consent dialog or time-limited grant.
 */
export function createGeminiDesktopTools(options: GeminiDesktopOptions) {
  let generation = 0;

  async function build() {
    const caps = options.caps();
    const driver = await options.driver();
    const tools = new Map<string, CollectedTool>();
    const names: string[] = [];
    const ctx: ToolContext = {
      roots: [],
      caps,
      exposedCaps: caps,
      readOnly: false,
      privacyScreenshots: options.privacyScreenshots()
    };
    const registrar: SurfaceRegistrar = {
      ctx,
      caps,
      exposedCaps: caps,
      sessionToolsLive: false,
      sessionToolsExposed: false,
      agentToolsLive: false,
      agentToolsExposed: false,
      findExposed: false,
      registered: () => [...names],
      register(name, config, handler) {
        names.push(name);
        tools.set(name, {
          config: config as CollectedTool['config'],
          handler: handler as CollectedTool['handler']
        });
      },
      guarded(cap, name, fn) {
        if (!caps[cap]) {
          return Promise.resolve(fail(
            `TOOL_DISABLED: ${name} is disabled by the current ComGu permissions. ` +
              'Ask the user to enable the permission in the app, then retry.'
          ));
        }
        return fn();
      },
      featureDisabled(feature, setting) {
        return fail(`FEATURE_DISABLED: ${feature} is switched off in ComGu. Ask the user to enable "${setting}" in the app.`);
      }
    };
    registerDesktopTools(registrar, driver, () => options.caps());
    return tools;
  }

  return {
    async listTools(): Promise<GeminiDesktopTool[]> {
      const tools = await build();
      return [...tools.entries()].map(([name, tool]) => ({
        name,
        description: tool.config.description,
        inputSchema: jsonSchemaOf(tool.config.inputSchema),
        ...(tool.config.annotations ? { annotations: tool.config.annotations } : {})
      }));
    },
    async callTool(name: string, args: unknown): Promise<ToolResult> {
      const epoch = generation;
      const tools = await build();
      const tool = tools.get(name);
      if (!tool) {
        return fail(name === 'observe' || name === 'computer'
          ? `TOOL_DISABLED: ${name} is disabled by the current ComGu permissions. Ask the user to enable the permission in the app, then retry.`
          : 'UNKNOWN_TOOL');
      }
      const parsed = tool.config.inputSchema.safeParse(args);
      if (!parsed.success) return fail('INVALID_ARGUMENTS');
      if (epoch !== generation) return fail('CAPABILITY_DENIED: the Gemini session changed before this call ran.');
      return tool.handler(parsed.data as never);
    },
    invalidate() {
      generation++;
    }
  };
}
