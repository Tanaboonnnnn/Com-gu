//! Fail-closed platform backend for operating systems whose native capture and
//! input modules have not landed yet.
//!
//! Protocol, payload validation, sessions and the bounded `wait` action work
//! everywhere; every GUI or clipboard primitive returns `UNSUPPORTED_PLATFORM`
//! with `applied: false` so the adapter never mistakes a stub for a result.

use std::sync::atomic::AtomicBool;

use serde_json::Value;

use super::{
    AppInfo, CaptureRequest, CaptureResponse, ClipboardRequest, ClipboardResponse, FrameRequest,
    InputBatch, Platform, WindowsRequest, WindowsResponse,
};
use crate::DriverError;

pub struct UnsupportedPlatform;

impl Platform for UnsupportedPlatform {
    fn capture(
        &self,
        _request: &CaptureRequest,
        _cancel: &AtomicBool,
    ) -> Result<CaptureResponse, DriverError> {
        Err(DriverError::unsupported())
    }

    fn windows(
        &self,
        _request: &WindowsRequest,
        _cancel: &AtomicBool,
    ) -> Result<WindowsResponse, DriverError> {
        Err(DriverError::unsupported())
    }

    fn apps(&self) -> Result<Vec<AppInfo>, DriverError> {
        Err(DriverError::unsupported())
    }

    fn input(&self, _batch: &InputBatch, _cancel: &AtomicBool) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn frame(&self, _request: &FrameRequest) -> Result<Value, DriverError> {
        Err(DriverError::unsupported())
    }

    fn clipboard(&self, _request: &ClipboardRequest) -> Result<ClipboardResponse, DriverError> {
        Err(DriverError::unsupported())
    }
}
