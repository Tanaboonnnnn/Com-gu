import type {
  Action,
  ActionResult,
  Rect,
  Screenshot,
  UiDelta,
  UiElementInfo,
  VerificationResult,
  VerificationSpec,
  WindowInfo
} from '../computer/index.js';
export const DEFAULT_SCREENSHOT_WIDTH = 1280;
export const MAX_SCREENSHOT_WIDTH = 2560;

export class DesktopError extends Error {
  readonly completedCount: number | null;
  readonly failedIndex: number | null;
  constructor(message: string, details: { completedCount?: number; failedIndex?: number } = {}) {
    super(message);
    this.name = 'ComputerError';
    this.completedCount = details.completedCount ?? null;
    this.failedIndex = details.failedIndex ?? null;
  }
}

export interface DesktopCapabilities {
  available: boolean;
  capture: boolean;
  pointer: boolean;
  keyboard: boolean;
  clipboardRead: boolean;
  clipboardWrite: boolean;
  windows: boolean;
  uiElements: boolean;
  focus: boolean;
  reason?: string;
}

export type DesktopObserveRequest =
  | { kind: 'active'; withIdentity?: boolean }
  | { kind: 'windows' }
  | { kind: 'ui'; window?: number; query?: string; role?: string; maxResults?: number; since?: number }
  | {
      kind: 'state';
      window?: number;
      maxWidth?: number;
      maxElements?: number;
      includeScreenshot?: boolean;
      includeUi?: boolean;
      withIdentity?: boolean;
      since?: number;
    }
  | { kind: 'wait-window'; title?: string; process?: string; foreground?: boolean; timeoutMs?: number }
  | { kind: 'screenshot'; window?: number; full?: boolean; maxWidth?: number; crop?: Rect };

export type DesktopObserveResult =
  | ({ kind: 'active' } & { window: WindowInfo | null; screen: Rect })
  | ({ kind: 'windows' } & { windows: WindowInfo[]; screen: Rect })
  | ({ kind: 'ui' } & { window: number; snapshotId: number; elements: UiElementInfo[]; delta: UiDelta | null })
  | ({ kind: 'state' } & {
      window: WindowInfo;
      snapshotId: number | null;
      screenshot: Screenshot | null;
      screenshotUnavailable?: string;
      elements: UiElementInfo[];
      delta: UiDelta | null;
    })
  | ({ kind: 'wait-window' } & { window: WindowInfo })
  | ({ kind: 'screenshot' } & { screenshot: Screenshot });

export type DesktopObserveResultFor<Request extends DesktopObserveRequest> = Extract<
  DesktopObserveResult,
  { kind: Request['kind'] }
>;

export interface DesktopActionRequest {
  actions: Action[];
  frameId?: number;
  /** Trusted caller policy: act in this already foreground HWND, without activating it. */
  strictWindowId?: number;
  /** Trusted native process instance identity from the same window observation. */
  strictWindowIdentity?: string;
  /** Trusted local guard; throws synchronously to abort before dispatch after native queuing. */
  revalidate?: () => void;
  capture?: {
    window?: number;
    full?: boolean;
    maxWidth?: number;
    crop?: Rect;
    preferActiveWindow?: boolean;
  };
  verify?: VerificationSpec;
}

export type DesktopActionOutcome = ActionResult & {
  screenshot: Screenshot | null;
  verification: VerificationResult | null;
};

/**
 * Deep seam used by model-facing Desktop tools. Callers know only three operations plus
 * disposal; platform-specific capture/input/UIA/portal machinery remains inside adapters.
 */
export interface DesktopDriver {
  capabilities(): Promise<DesktopCapabilities>;
  onCapabilitiesChanged?(listener: (capabilities: DesktopCapabilities) => void): () => void;
  observe<Request extends DesktopObserveRequest>(request: Request): Promise<DesktopObserveResultFor<Request>>;
  act(request: DesktopActionRequest): Promise<DesktopActionOutcome>;
  dispose(): Promise<void>;
}
