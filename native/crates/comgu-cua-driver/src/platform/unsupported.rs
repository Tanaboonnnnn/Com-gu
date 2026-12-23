//! Fail-closed platform backend for operating systems whose native capture and
//! input modules have not landed yet.
//!
//! Protocol, payload validation, sessions and the bounded `wait` action work
//! everywhere; every GUI or clipboard call returns `UNSUPPORTED_PLATFORM`
//! with `applied: false` so the adapter never mistakes a stub for a result.

use std::sync::atomic::AtomicBool;

use serde_json::Value;

use super::{
    AppInfo, CursorPosition, DesktopState, Platform, RawCapture, ScreenSize, WindowInfo,
    WindowState, WindowStateQuery,
};
use crate::DriverError;
use crate::payload::{
    ClickRequest, DragRequest, HotkeyRequest, InvokeMenuRequest, MoveCursorRequest,
    PressKeyRequest, ScrollRequest, SetWindowFrameRequest, Target, TypeTextRequest,
};

pub struct UnsupportedPlatform;

impl Platform for UnsupportedPlatform {
    fn screenshot(
        &self,
        _target: &Target,
        _max_image_dimension: Option<u32>,
        _cancel: &AtomicBool,
    ) -> Result<RawCapture, DriverError> {
        Err(DriverError::unsupported())
    }

    fn list_windows(
        &self,
        _pid: Option<u32>,
        _on_screen_only: bool,
    ) -> Result<Vec<WindowInfo>, DriverError> {
        Err(DriverError::unsupported())
    }

    fn list_apps(&self) -> Result<Vec<AppInfo>, DriverError> {
        Err(DriverError::unsupported())
    }

    fn get_window_state(
        &self,
        _query: &WindowStateQuery,
        _cancel: &AtomicBool,
    ) -> Result<WindowState, DriverError> {
        Err(DriverError::unsupported())
    }

    fn get_desktop_state(
        &self,
        _max_image_dimension: Option<u32>,
        _cancel: &AtomicBool,
    ) -> Result<DesktopState, DriverError> {
        Err(DriverError::unsupported())
    }

    fn get_screen_size(&self) -> Result<ScreenSize, DriverError> {
        Err(DriverError::unsupported())
    }

    fn get_cursor_position(&self) -> Result<CursorPosition, DriverError> {
        Err(DriverError::unsupported())
    }

    fn move_cursor(&self, _request: &MoveCursorRequest) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn set_window_frame(&self, _request: &SetWindowFrameRequest) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn invoke_menu(&self, _request: &InvokeMenuRequest) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn click(&self, _request: &ClickRequest) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn drag(&self, _request: &DragRequest, _cancel: &AtomicBool) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn scroll(&self, _request: &ScrollRequest) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn type_text(
        &self,
        _request: &TypeTextRequest,
        _cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn press_key(&self, _request: &PressKeyRequest) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn hotkey(&self, _request: &HotkeyRequest) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn focus_window(&self, _window_id: u64) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn clipboard_read(&self, _limit_chars: usize) -> Result<String, DriverError> {
        Err(DriverError::unsupported())
    }

    fn clipboard_write(&self, _text: &str) -> Result<(), DriverError> {
        Err(DriverError::unsupported())
    }
}
