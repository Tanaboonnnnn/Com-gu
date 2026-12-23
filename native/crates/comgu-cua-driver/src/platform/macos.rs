//! macOS backend split point.
//!
//! The shared protocol, strict payload validation, capture scaling/PNG/base64,
//! sessions, snapshot tokens and the `Platform` trait are complete and
//! OS-independent. A follow-up macOS lane implements this module:
//!
//! - Accessibility: bounded `AXUIElement` walks with `max_elements`,
//!   `max_depth` and a wall-clock budget, plus `AXUIElementPerformAction` for
//!   element tokens and menus.
//! - Capture: ScreenCaptureKit (`SCShareableContent` / `SCScreenshotManager`)
//!   for exact-window and display frames, with no desktop fallback for a
//!   window target.
//! - Input: `CGEvent` pointer/keyboard events with Unicode strings and
//!   explicit pacing; `NSPasteboard` for clipboard; `AXUIElement` /
//!   `NSRunningApplication` for focus and window frames.
//!
//! Until that lands, every GUI/clipboard call fails closed with
//! `UNSUPPORTED_PLATFORM` (`applied:false`); protocol, validation, sessions
//! and the bounded `wait` action work.

pub type MacosPlatform = super::unsupported::UnsupportedPlatform;
