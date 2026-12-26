//! Local Desktop write-only clipboard adapter for bounded trusted values.
//! No MCP tool, WebView clipboard permission, renderer-supplied value, or
//! clipboard read API is introduced. Verification only compares the exact
//! value just written and returns a boolean/fixed diagnostic.
const MAX_COPY_BYTES: usize = 4096;
// The owner feed has at most 160 fixed-metadata rows. Even worst-case u64
// timestamps/durations and event IDs fit inside this dedicated 64 KiB ceiling.
// The 4 KiB cap for connector/pairing/job values remains unchanged.
pub(crate) const MAX_ACTIVITY_COPY_BYTES: usize = 64 * 1024;

pub(crate) enum ClipboardValue {
    Field(String),
    Activity(crate::lifecycle::owner_diagnostics::OwnerActivityExport),
}

impl ClipboardValue {
    // The Activity variant requires the sealed, native-snapshot-only type.
    // Ordinary String values cannot opt in to this larger bound.
    pub(crate) fn into_admissible(self) -> Option<String> {
        match self {
            Self::Field(value) => admissible(&value).then_some(value),
            Self::Activity(export) => {
                let value = export.into_string();
                (!value.is_empty()
                    && value.len() <= MAX_ACTIVITY_COPY_BYTES
                    && !value.contains('\0'))
                .then_some(value)
            }
        }
    }
}
const FAILED: &str = "Clipboard copy could not be confirmed; the clipboard may have changed.";

fn admissible(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_COPY_BYTES && !value.contains('\0')
}

/// Execute on the application's native UI thread. Linux selection ownership
/// is asynchronous; completion follows exact same-value verification.
#[cfg(target_os = "linux")]
pub(crate) fn write(
    window: &tauri::WebviewWindow,
    value: ClipboardValue,
    complete: impl FnOnce(Result<(), &'static str>) + 'static,
) {
    use gtk::prelude::*;
    let Some(value) = value.into_admissible() else {
        complete(Err(FAILED));
        return;
    };
    let Some(clipboard) = window
        .gtk_window()
        .ok()
        .and_then(|parent| gtk::Clipboard::default(&parent.display()))
    else {
        complete(Err(FAILED));
        return;
    };
    clipboard.set_text(&value);
    // No general clipboard reads are exposed. The bounded caller waits for
    // this callback and never receives the returned text, even on mismatch.
    clipboard.request_text(move |_, returned| {
        complete(if returned == Some(value.as_str()) {
            Ok(())
        } else {
            Err(FAILED)
        });
    });
}

#[cfg(windows)]
pub(crate) fn write(
    window: &tauri::WebviewWindow,
    value: ClipboardValue,
    complete: impl FnOnce(Result<(), &'static str>) + 'static,
) {
    use windows_sys::Win32::Foundation::{GlobalFree, HWND};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    let Some(value) = value.into_admissible() else {
        complete(Err(FAILED));
        return;
    };
    let Ok(hwnd) = window.hwnd() else {
        complete(Err(FAILED));
        return;
    };
    let hwnd = hwnd.0 as HWND;
    if hwnd.is_null() {
        complete(Err(FAILED));
        return;
    }
    let units: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = units.len() * std::mem::size_of::<u16>();
    // SAFETY: the bounded UTF-16 buffer includes its terminating NUL. The
    // allocated HGLOBAL is locked only while copying its exact extent. We
    // free it on all failures prior to ownership transfer, and never free
    // it after successful SetClipboardData. The actual parent HWND owns the
    // clipboard while open. Verification reads only the allocation we just
    // transferred, after checking handle identity and exact bounded size.
    let confirmed = unsafe {
        let global = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if global.is_null() {
            complete(Err(FAILED));
            return;
        }
        let pointer = GlobalLock(global).cast::<u16>();
        if pointer.is_null() {
            GlobalFree(global);
            complete(Err(FAILED));
            return;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), pointer, units.len());
        GlobalUnlock(global);
        if OpenClipboard(hwnd) == 0 {
            GlobalFree(global);
            complete(Err(FAILED));
            return;
        }
        let transferred =
            EmptyClipboard() != 0 && !SetClipboardData(u32::from(CF_UNICODETEXT), global).is_null();
        let verified = if transferred {
            let current = GetClipboardData(u32::from(CF_UNICODETEXT));
            if current == global && GlobalSize(current) >= bytes {
                let read = GlobalLock(current).cast::<u16>();
                if read.is_null() {
                    false
                } else {
                    let exact = std::slice::from_raw_parts(read, units.len()) == units.as_slice();
                    GlobalUnlock(current);
                    exact
                }
            } else {
                false
            }
        } else {
            GlobalFree(global);
            false
        };
        let closed = CloseClipboard() != 0;
        verified && closed
    };
    complete(if confirmed { Ok(()) } else { Err(FAILED) });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_values_are_bounded_and_reject_embedded_nul() {
        assert!(admissible("ComGu Core"));
        assert!(admissible("ภาษาไทย"));
        assert!(!admissible(""));
        assert!(!admissible("private\0suffix"));
        assert!(admissible(&"a".repeat(MAX_COPY_BYTES)));
        assert!(!admissible(&"a".repeat(MAX_COPY_BYTES + 1)));
        assert!(
            ClipboardValue::Field("a".repeat(MAX_COPY_BYTES))
                .into_admissible()
                .is_some()
        );
        assert!(
            ClipboardValue::Field("a".repeat(MAX_COPY_BYTES + 1))
                .into_admissible()
                .is_none()
        );
        assert!(
            ClipboardValue::Field("a".repeat(MAX_ACTIVITY_COPY_BYTES))
                .into_admissible()
                .is_none()
        );
    }
}
