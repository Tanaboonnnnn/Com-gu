import type { Plugin } from 'vite';
export function leanRuntimeBoundary(): Plugin;
export function assertLeanChunk(chunk: { fileName: string; moduleIds: readonly string[]; code: string }): void;
