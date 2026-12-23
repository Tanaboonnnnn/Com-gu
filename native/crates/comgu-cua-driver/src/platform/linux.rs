//! Linux backend split point.
//!
//! The shared protocol, strict payload validation, capture scaling/PNG/base64,
//! sessions, snapshot tokens and the `Platform` trait are complete and
//! OS-independent. A follow-up Linux lane implements this module:
//!
//! - X11: `XGetImage` on the root window for capture, XTest for pointer/key
//!   input, `XQueryTree`/`_NET_WM_PID` for window discovery, X selections for
//!   clipboard, `XSetInputFocus`/`_NET_ACTIVE_WINDOW` for focus.
//! - Wayland: `org.freedesktop.portal.ScreenCast` and
//!   `org.freedesktop.portal.RemoteDesktop` over the session D-Bus, with
//!   explicit user consent and no fallback to a different source.
//!
//! Until that lands, every GUI/clipboard call fails closed with
//! `UNSUPPORTED_PLATFORM` (`applied:false`); protocol, validation, sessions
//! and the bounded `wait` action work.

pub type LinuxPlatform = super::unsupported::UnsupportedPlatform;
