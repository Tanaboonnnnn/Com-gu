//! One native foreground activation for the installed Core's own data only.

mod first_run;
mod home_child;
mod home_intent;
mod status_pipe;
mod workspace_ui;

use super::{
    AbsentOwnProfile, ApprovedInstalledV5DefaultsRead, ExistingLocalDefaultsError,
    HeldExistingLocalDefaults, MissingRootUse, OwnLocalDefaultsProbe,
    placement::{HeldProgramPlacement, InstalledCoreImage},
    probe_own_local_defaults,
};
use crate::{
    FirstRunRefusal,
    policy::EstablishedIdentity,
    windows::{
        HeldProductProfile, RetainedProfileAnchor,
        foreground_evidence::{Subject, folder, subject},
        fresh_setup::{
            ConfirmedFreshLocalDefaultsError, FreshSetupApprovalError, LocalVolumeName,
            current_foreground, initialize_installed_fresh_local_defaults, local_parts,
            query_local_volume, same_subject,
        },
        setup_state::{CommittedFreshLocalDefaults, read_defaults_snapshot},
        widen,
        workspace_preview::{LocalWorkspacePreview, WorkspaceChoice, WorkspaceRole},
    },
};
use std::{
    cell::{Cell, RefCell},
    os::windows::io::AsRawHandle,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId},
        Threading::{GetCurrentProcessId, INFINITE, WaitForMultipleObjects},
    },
    UI::{
        Shell::FOLDERID_LocalAppData,
        WindowsAndMessaging::{
            CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
            GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowThreadProcessId, IDYES,
            IsWindowVisible, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MSG, MWMO_INPUTAVAILABLE,
            MessageBoxW, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW,
            PostQuitMessage, QS_ALLINPUT, RegisterClassW, SM_REMOTECONTROL, SM_REMOTESESSION,
            SW_SHOWNORMAL, ShowWindow, TranslateMessage, UnregisterClassW, WA_INACTIVE,
            WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
            WM_QUIT, WNDCLASSW, WS_CAPTION, WS_SYSMENU,
        },
    },
};

const FOCUSED: u32 = WM_APP + 41;
const CLOSED: u32 = WM_APP + 42;

const PENDING: u8 = 0;
const RESERVED: u8 = 1;
const CANCELLED: u8 = 2;
const MESSAGE_BATCH: usize = 32;

#[derive(Clone, Copy)]
enum WindowState {
    Empty,
    Creating,
    Open(HWND),
    Closed(HWND),
    Retiring,
    Destroyed,
}

thread_local! {
    static WINDOW: Cell<WindowState> = const { Cell::new(WindowState::Empty) };
    static STOP: RefCell<Option<StopSwitch>> = const { RefCell::new(None) };
}

/// Closing-only signal for the one private, same-process owner worker.
/// The window sends no commands and does not authorize any extra operation.
pub struct LocalCoreStop {
    receiver: Receiver<()>,
}

impl LocalCoreStop {
    pub fn wait(self) {
        // The window owns the only sender and never sends a value.
        let _ = self.receiver.recv();
    }
}

struct StopSwitch {
    state: Arc<AtomicU8>,
    _sender: SyncSender<()>,
}

impl Drop for StopSwitch {
    fn drop(&mut self) {
        // Publish cancellation before the only sender is destroyed to wake
        // the owner. Never infer that the underlying NTFS call was cancelled.
        self.state.store(CANCELLED, Ordering::Release);
    }
}

fn install_stop_switch(stop: StopSwitch) -> Result<(), FirstRunRefusal> {
    STOP.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_some() {
            return Err(FirstRunRefusal::Unavailable);
        }
        *slot = Some(stop);
        Ok(())
    })
}

fn close_worker() {
    // No Win32 call or other borrow is made while accessing the TLS slot.
    let switch = STOP.with(|stop| stop.borrow_mut().take());
    drop(switch);
    first_run::disconnect();
    home_intent::disconnect();
    workspace_ui::clear_on_close();
}

/// Which same-lease, verified state the dedicated local Core owns.
/// Neither result asserts a live provider, IPC or application readiness.
pub enum LocalCoreDefaults {
    Existing(HeldExistingLocalDefaults),
    Fresh(CommittedFreshLocalDefaults),
}

impl LocalCoreDefaults {
    fn verified_identity(&self) -> EstablishedIdentity {
        match self {
            Self::Existing(defaults) => defaults.identity,
            Self::Fresh(defaults) => defaults.verified_identity(),
        }
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum PrepareCoreMcpNotice {
    Prepared = 1,
    Occupied,
    NotPrepared,
    Unconfirmed,
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum VerifyCoreMcpNotice {
    Verified = 1,
    NotVerified,
    Unconfirmed,
}

/// One separate native read-only decision. It cannot prepare, repair or use
/// a key, open a transport, or authorize an older profile.
pub struct ApprovedVerifyLocalCoreMcp {
    current: Arc<ConnectorConfigureOrigin>,
    activation: Arc<()>,
    approved_at: Instant,
}

impl ApprovedVerifyLocalCoreMcp {
    pub(in crate::windows) fn matches_activation(
        &self,
        current: Option<&Arc<()>>,
    ) -> Result<(), FirstRunRefusal> {
        if current.is_some_and(|bound| Arc::ptr_eq(bound, &self.activation)) {
            Ok(())
        } else {
            Err(FirstRunRefusal::Unsafe)
        }
    }

    pub(in crate::windows) fn matches_held(
        &self,
        found: EstablishedIdentity,
        current: Option<&Arc<()>>,
    ) -> Result<(), FirstRunRefusal> {
        self.matches_activation(current)?;
        if self
            .current
            .held
            .matches(found.parent, found.directory, found.lock)
        {
            Ok(())
        } else {
            Err(FirstRunRefusal::Unsafe)
        }
    }

    pub(in crate::windows) fn revalidate_read(&self) -> Result<(), FirstRunRefusal> {
        self.current.revalidate()?;
        if self.approved_at.elapsed() > Duration::from_secs(30) {
            return Err(FirstRunRefusal::Unavailable);
        }
        self.current.require_open()
    }
}

/// A separate approval to write only the fixed dormant Core key. It never
/// authorizes reading an existing key, activation, or accessing Home.
pub struct ApprovedPrepareLocalCoreMcp {
    origin: Arc<ConnectorConfigureOrigin>,
    activation: Arc<()>,
    approved_at: Instant,
}

impl ApprovedPrepareLocalCoreMcp {
    pub(in crate::windows) fn matches_held(
        &self,
        found: EstablishedIdentity,
        activation: Option<&Arc<()>>,
    ) -> Result<(), FirstRunRefusal> {
        self.matches_activation(activation)?;
        if self
            .origin
            .held
            .matches(found.parent, found.directory, found.lock)
        {
            Ok(())
        } else {
            Err(FirstRunRefusal::Unsafe)
        }
    }

    pub(in crate::windows) fn matches_activation(
        &self,
        activation: Option<&Arc<()>>,
    ) -> Result<(), FirstRunRefusal> {
        if activation.is_some_and(|bound| Arc::ptr_eq(bound, &self.activation)) {
            Ok(())
        } else {
            Err(FirstRunRefusal::Unsafe)
        }
    }

    pub(in crate::windows) fn revalidate_write(&self) -> Result<(), FirstRunRefusal> {
        self.origin.revalidate()?;
        if self.approved_at.elapsed() > Duration::from_secs(30) {
            return Err(FirstRunRefusal::Unavailable);
        }
        self.origin.require_open()
    }
}

/// Redacted completion of the fixed local-only configuration action.
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum ConnectorSaveNotice {
    Saved = 1,
    AlreadyDisabled,
    NotSaved,
    Unconfirmed,
}

// Only the actual native window can create a decision. Original installed
// role and exact leased profile identity stay as opaque in-process context.
struct ConnectorConfigureOrigin {
    approval: Arc<ApprovedInstalledV5DefaultsRead>,
    state: Arc<AtomicU8>,
    held: EstablishedIdentity,
}

/// One native Yes to save a fixed own-v5 record with every connection off.
/// No generic file operation, read-role promotion, token or provider action.
pub struct ApprovedDisabledConnectorDefaults {
    origin: Arc<ConnectorConfigureOrigin>,
    approved_at: Instant,
}

impl ConnectorConfigureOrigin {
    fn revalidate(&self) -> Result<(), FirstRunRefusal> {
        self.require_open()?;
        self.approval.revalidate()?;
        self.require_open()
    }

    fn require_open(&self) -> Result<(), FirstRunRefusal> {
        if self.state.load(Ordering::Acquire) != RESERVED {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(())
    }

    fn confirm(
        self: &Arc<Self>,
        window: &LocalCoreWindow,
    ) -> Option<ApprovedDisabledConnectorDefaults> {
        self.revalidate().ok()?;
        window.require_foreground().ok()?;
        let text = widen(
            b"Save local ComGu 5 connection settings with all connections disabled?\r\n\r\n\
              This does not start another process, connect, or change your existing \
              data or credentials.\0",
        );
        let title = widen(b"ComGu 5 local connection settings\0");
        // SAFETY: this is the actual owned UI thread/window, with live fixed
        // NUL buffers for a synchronous no-elevation dialog.
        let answer = unsafe {
            MessageBoxW(
                window.window,
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
            )
        };
        if answer != IDYES {
            return None;
        }
        let approved_at = Instant::now();
        let permit = ApprovedDisabledConnectorDefaults {
            origin: Arc::clone(self),
            approved_at,
        };
        permit.revalidate_write().ok()?;
        window.require_foreground().ok()?;
        Some(permit)
    }
}

struct PrepareCoreMcpOrigin {
    current: Arc<ConnectorConfigureOrigin>,
    activation: Arc<()>,
}

impl PrepareCoreMcpOrigin {
    fn confirm(&self, window: &LocalCoreWindow) -> Option<ApprovedPrepareLocalCoreMcp> {
        self.current.revalidate().ok()?;
        window.require_foreground().ok()?;
        let text = widen(
            b"Prepare local MCP for ComGu 5 Core?\r\n\r\n\
              This saves a new local access key if none exists. It does not \
              start MCP, show or publish an address, connect to a provider, \
              or change another installation.\0",
        );
        let title = widen(b"ComGu 5 local Core MCP\0");
        // SAFETY: actual owned GUI window; fixed synchronous default-No
        // consent, with private live buffers and no elevation.
        let answer = unsafe {
            MessageBoxW(
                window.window,
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
            )
        };
        if answer != IDYES {
            return None;
        }
        let approved_at = Instant::now();
        let permit = ApprovedPrepareLocalCoreMcp {
            origin: Arc::clone(&self.current),
            activation: Arc::clone(&self.activation),
            approved_at,
        };
        permit.revalidate_write().ok()?;
        window.require_foreground().ok()?;
        Some(permit)
    }
}

/// Closed local preview operations; every input is native and owner-bound.
pub enum LocalWorkspaceIntent {
    Inspect(ApprovedWorkspaceInspection),
    Read(ApprovedLocalWorkspacePreview),
    Discard(LocalWorkspacePreviewOffer),
}

/// Private binary handoff. No access to results' paths, bytes, or handles.
pub enum LocalWorkspaceResult {
    Qualified(Option<LocalWorkspacePreviewOffer>),
    Snapshot(Option<LocalWorkspacePreview>),
    Discarded,
}

struct WorkspacePreviewOrigin {
    current: Arc<ConnectorConfigureOrigin>,
    binding: Arc<()>,
}

const PREVIEW_AGE: Duration = Duration::from_secs(30);
const PREVIEW_DISPLAY: Duration = Duration::from_secs(12);

struct WorkspaceReadScope {
    current: Arc<ConnectorConfigureOrigin>,
    binding: Arc<()>,
    selection: Arc<()>,
    choice: WorkspaceChoice,
    role: WorkspaceRole,
    began_at: Instant,
}

impl WorkspaceReadScope {
    fn remaining(&self) -> Option<Duration> {
        self.current.require_open().ok()?;
        PREVIEW_AGE
            .checked_sub(self.began_at.elapsed())
            .filter(|time| !time.is_zero())
    }

    fn check_live(&self) -> Result<(), FirstRunRefusal> {
        self.remaining()
            .map(|_| ())
            .ok_or(FirstRunRefusal::Unavailable)
    }

    fn revalidate_held(&self, owner: &HeldProductProfile) -> Result<(), FirstRunRefusal> {
        self.check_live()?;
        self.current.revalidate()?;
        if !owner
            .core_mcp_activation
            .as_ref()
            .is_some_and(|stamp| Arc::ptr_eq(stamp, &self.binding))
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        let found = read_defaults_snapshot(owner)?;
        if !self
            .current
            .held
            .matches(found.parent, found.directory, found.lock)
            || WorkspaceRole::observe(&self.current.approval.owner)? != self.role
        {
            return Err(FirstRunRefusal::Unsafe);
        }
        self.check_live()
    }

    fn matches_origin(&self, origin: &WorkspacePreviewOrigin, selection: &Arc<()>) -> bool {
        Arc::ptr_eq(&self.current, &origin.current)
            && Arc::ptr_eq(&self.binding, &origin.binding)
            && Arc::ptr_eq(&self.selection, selection)
    }
}

/// First native metadata-only approval. It cannot request file contents.
pub struct ApprovedWorkspaceInspection(Arc<WorkspaceReadScope>);

impl ApprovedWorkspaceInspection {
    pub(in crate::windows) fn check_live(&self) -> Result<(), FirstRunRefusal> {
        self.0.check_live()
    }

    pub(in crate::windows) fn revalidate_held(
        &self,
        owner: &HeldProductProfile,
    ) -> Result<(), FirstRunRefusal> {
        self.0.revalidate_held(owner)
    }

    pub(in crate::windows) fn selection(&self) -> (&WorkspaceChoice, &WorkspaceRole) {
        (&self.0.choice, &self.0.role)
    }

    pub(in crate::windows) fn qualify(self) -> (WorkspaceReadBinding, LocalWorkspacePreviewOffer) {
        let binding = WorkspaceReadBinding {
            context: self.0,
            challenge: Arc::new(()),
        };
        LocalWorkspacePreviewOffer::pair(binding)
    }
}

pub(in crate::windows) struct WorkspaceReadBinding {
    context: Arc<WorkspaceReadScope>,
    challenge: Arc<()>,
}

impl WorkspaceReadBinding {
    pub(in crate::windows) fn remaining(&self) -> Option<Duration> {
        self.context.remaining()
    }

    pub(in crate::windows) fn matches(&self, approval: &ApprovedLocalWorkspacePreview) -> bool {
        self.same(&approval.0)
    }

    pub(in crate::windows) fn matches_offer(&self, offer: &LocalWorkspacePreviewOffer) -> bool {
        self.same(&offer.0)
    }

    fn same(&self, counterpart: &Self) -> bool {
        Arc::ptr_eq(&self.context, &counterpart.context)
            && Arc::ptr_eq(&self.challenge, &counterpart.challenge)
    }
}

/// Opaque metadata qualification; no file handles, bytes, or content permission.
pub struct LocalWorkspacePreviewOffer(WorkspaceReadBinding);

impl LocalWorkspacePreviewOffer {
    fn pair(binding: WorkspaceReadBinding) -> (WorkspaceReadBinding, Self) {
        let reply = Self(WorkspaceReadBinding {
            context: Arc::clone(&binding.context),
            challenge: Arc::clone(&binding.challenge),
        });
        (binding, reply)
    }
}

/// Second native consent, restricted to the one already-qualified object.
pub struct ApprovedLocalWorkspacePreview(WorkspaceReadBinding);

impl ApprovedLocalWorkspacePreview {
    pub(in crate::windows) fn check_live(&self) -> Result<(), FirstRunRefusal> {
        self.0.context.check_live()
    }

    pub(in crate::windows) fn revalidate_held(
        &self,
        owner: &HeldProductProfile,
    ) -> Result<(), FirstRunRefusal> {
        self.0.context.revalidate_held(owner)
    }

    pub(in crate::windows) fn selection(&self) -> &WorkspaceChoice {
        &self.0.context.choice
    }

    pub(in crate::windows) fn into_paint_scope(self) -> WorkspacePaintAuthority {
        let context = self.0.context;
        WorkspacePaintAuthority {
            scope: Arc::clone(&context.current),
            binding: Arc::clone(&context.binding),
            selection: Arc::clone(&context.selection),
            challenge: self.0.challenge,
            began_at: context.began_at,
            captured_at: Instant::now(),
        }
    }
}

// The view retains no selected file name, root path, or general read permit.
pub(in crate::windows) struct WorkspacePaintAuthority {
    scope: Arc<ConnectorConfigureOrigin>,
    binding: Arc<()>,
    selection: Arc<()>,
    challenge: Arc<()>,
    began_at: Instant,
    captured_at: Instant,
}

impl WorkspacePaintAuthority {
    pub(in crate::windows) fn check_live(&self) -> Result<(), FirstRunRefusal> {
        if self.began_at.elapsed() >= PREVIEW_AGE || self.captured_at.elapsed() >= PREVIEW_DISPLAY {
            return Err(FirstRunRefusal::Unavailable);
        }
        self.scope.require_open()
    }

    fn matches_view(&self, origin: &WorkspacePreviewOrigin, pending: &PendingView) -> bool {
        Arc::ptr_eq(&self.scope, &origin.current)
            && Arc::ptr_eq(&self.binding, &origin.binding)
            && Arc::ptr_eq(&self.selection, &pending.selection)
            && Arc::ptr_eq(&self.challenge, &pending.challenge)
    }

    fn current_subject(&self) -> Result<(), FirstRunRefusal> {
        let owner = &self.scope.approval.owner;
        same_subject(owner)?;
        require_current_console(owner)?;
        self.check_live()
    }
}

struct PendingView {
    selection: Arc<()>,
    challenge: Arc<()>,
}

impl WorkspacePreviewOrigin {
    fn inspect(
        &self,
        window: &LocalCoreWindow,
        choice: WorkspaceChoice,
    ) -> Option<(ApprovedWorkspaceInspection, Arc<()>)> {
        let began_at = Instant::now();
        self.current.revalidate().ok()?;
        window.require_foreground().ok()?;
        let role = WorkspaceRole::observe(&self.current.approval.owner).ok()?;
        window.require_foreground().ok()?;
        self.current.require_open().ok()?;
        let selection = Arc::new(());
        let permit = ApprovedWorkspaceInspection(Arc::new(WorkspaceReadScope {
            current: Arc::clone(&self.current),
            binding: Arc::clone(&self.binding),
            selection: Arc::clone(&selection),
            choice,
            role,
            began_at,
        }));
        permit.check_live().ok()?;
        Some((permit, selection))
    }

    fn confirm(
        &self,
        window: &LocalCoreWindow,
        inspected: LocalWorkspacePreviewOffer,
        selection: &Arc<()>,
    ) -> Result<(ApprovedLocalWorkspacePreview, PendingView), LocalWorkspacePreviewOffer> {
        let context = &inspected.0.context;
        if !context.matches_origin(self, selection)
            || context.check_live().is_err()
            || context.current.revalidate().is_err()
            || window.require_foreground().is_err()
            || context.check_live().is_err()
        {
            return Err(inspected);
        }
        let text = context.choice.consent_text();
        let title = widen(b"ComGu 5 private local snapshot\0");
        // SAFETY: actual owned foreground window, exact qualified choice and
        // bounded private text; the separate worker owns the pending handles.
        let answer = unsafe {
            MessageBoxW(
                window.window,
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
            )
        };
        if answer != IDYES
            || context.current.revalidate().is_err()
            || window.require_foreground().is_err()
            || context.check_live().is_err()
        {
            return Err(inspected);
        }
        let pending = PendingView {
            selection: Arc::clone(selection),
            challenge: Arc::clone(&inspected.0.challenge),
        };
        Ok((ApprovedLocalWorkspacePreview(inspected.0), pending))
    }
}

struct VerifyCoreMcpOrigin {
    current: Arc<ConnectorConfigureOrigin>,
    activation: Arc<()>,
}

impl VerifyCoreMcpOrigin {
    fn confirm(&self, window: &LocalCoreWindow) -> Option<ApprovedVerifyLocalCoreMcp> {
        self.current.revalidate().ok()?;
        window.require_foreground().ok()?;
        let text = widen(
            b"Verify the ComGu 5 Core key prepared earlier?\r\n\r\n\
              This only checks the saved local key. It will not start MCP, \
              show the key, or contact a provider.\0",
        );
        let title = widen(b"Verify ComGu 5 local Core key\0");
        // SAFETY: exact owned native window and fixed default-No text. The
        // Close-owned intent sender is not borrowed across this modal call.
        let answer = unsafe {
            MessageBoxW(
                window.window,
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
            )
        };
        if answer != IDYES {
            return None;
        }
        let approved_at = Instant::now();
        let permit = ApprovedVerifyLocalCoreMcp {
            current: Arc::clone(&self.current),
            activation: Arc::clone(&self.activation),
            approved_at,
        };
        permit.revalidate_read().ok()?;
        window.require_foreground().ok()?;
        Some(permit)
    }
}

impl ApprovedDisabledConnectorDefaults {
    pub(in crate::windows) fn matches_held(
        &self,
        found: EstablishedIdentity,
    ) -> Result<(), FirstRunRefusal> {
        if self
            .origin
            .held
            .matches(found.parent, found.directory, found.lock)
        {
            Ok(())
        } else {
            Err(FirstRunRefusal::Unsafe)
        }
    }

    pub(in crate::windows) fn revalidate_write(&self) -> Result<(), FirstRunRefusal> {
        self.origin.revalidate()?;
        if self.approved_at.elapsed() > Duration::from_secs(30) {
            return Err(FirstRunRefusal::Unavailable);
        }
        self.origin.require_open()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalCoreActivationError {
    Existing(ExistingLocalDefaultsError),
    Confirmation(FreshSetupApprovalError),
    Setup(ConfirmedFreshLocalDefaultsError),
}

enum SetupPolicy {
    ExistingOnly,
    OfferOnMissingRoot,
}

// Only the native activation owner can construct this. Still holds the
// read-only parent + exact installed placement and the reserved worker phase.
pub(in crate::windows) struct InstalledFreshOrigin {
    missing: Box<AbsentOwnProfile>,
    state: Arc<AtomicU8>,
}

impl InstalledFreshOrigin {
    pub(in crate::windows) fn revalidate(
        &self,
        owner: &Subject,
        local: &[u16],
        volume: &LocalVolumeName,
    ) -> Result<(), FirstRunRefusal> {
        self.require_reserved()?;
        self.missing.revalidate(owner, local, volume)?;
        self.require_reserved()
    }

    pub(in crate::windows) fn require_reserved(&self) -> Result<(), FirstRunRefusal> {
        if self.state.load(Ordering::Acquire) != RESERVED {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(())
    }

    pub(in crate::windows) fn matches_parent(&self, parent: &RetainedProfileAnchor) -> bool {
        self.missing.matches_parent(parent)
    }
}

/// Run the explicit read-only local activation. Existing users see no change
/// of error distinctions and no fresh Setup action.
pub fn run_own_local_core_activation<T: Send + 'static>(
    run: impl FnOnce(HeldExistingLocalDefaults, LocalCoreStop) -> T + Send + 'static,
) -> Result<T, ExistingLocalDefaultsError> {
    let result = run_local(
        SetupPolicy::ExistingOnly,
        false,
        false,
        move |defaults, stop, placement, _home| {
            drop(placement);
            match defaults {
                LocalCoreDefaults::Existing(defaults) => Ok(run(defaults, stop)),
                LocalCoreDefaults::Fresh(_) => Err(activation_refused(FirstRunRefusal::Unsafe)),
            }
        },
    );
    result.map_err(|error| match error {
        LocalCoreActivationError::Existing(error) => error,
        _ => ExistingLocalDefaultsError::Admission(FirstRunRefusal::Unavailable),
    })
}

/// Dedicated installed Core action. A checked existing fixed record goes
/// straight to the owner. Only a genuinely absent first root offers a native
/// Setup button. Its one explicit Yes is still separate, with no provider,
/// IPC or live status grant.
pub fn run_own_local_core_start_or_setup<T: Send + 'static>(
    run: impl FnOnce(LocalCoreDefaults, LocalCoreStop) -> T + Send + 'static,
) -> Result<T, LocalCoreActivationError> {
    run_local(
        SetupPolicy::OfferOnMissingRoot,
        false,
        false,
        move |defaults, stop, placement, _home| {
            drop(placement);
            Ok(run(defaults, stop))
        },
    )
}

/// Dedicated native Core entry with a separate, one-shot native Open Home
/// action after existing own defaults or genuine first-time Setup. A window
/// launch, fixed data record or renderer command does not itself open Home.
pub fn run_own_local_core_with_home<T: Send + 'static>(
    run: impl FnOnce(LocalCoreDefaults, LocalCoreStop, LocalCoreHomeOffer) -> T + Send + 'static,
) -> Result<T, LocalCoreActivationError> {
    run_with_home(false, run)
}

/// Installed Core's one optional private preview plus its existing actions.
pub fn run_own_local_core_with_preview<T: Send + 'static>(
    run: impl FnOnce(LocalCoreDefaults, LocalCoreStop, LocalCoreHomeOffer) -> T + Send + 'static,
) -> Result<T, LocalCoreActivationError> {
    run_with_home(true, run)
}

/// Dedicated single-app Core host. The Tauri window is the only visible
/// window for an existing profile: no native Core window is created and no
/// Home actions are offered. A genuinely absent first root still needs the
/// explicit native Setup consent, so the native window is shown only for that
/// decision and hidden again once it is delivered. Nothing is approved
/// without that native decision.
pub fn run_own_local_core_hosted<T: Send + 'static>(
    run: impl FnOnce(LocalCoreDefaults) -> T + Send + 'static,
) -> Result<T, LocalCoreActivationError> {
    run_local_hosted(run)
}

fn run_with_home<T: Send + 'static>(
    preview: bool,
    run: impl FnOnce(LocalCoreDefaults, LocalCoreStop, LocalCoreHomeOffer) -> T + Send + 'static,
) -> Result<T, LocalCoreActivationError> {
    run_local(
        SetupPolicy::OfferOnMissingRoot,
        true,
        preview,
        move |mut defaults, stop, placement, home| {
            let home = home.ok_or(activation_refused(FirstRunRefusal::Unavailable))?;
            let connector_identity = defaults.verified_identity();
            let core_mcp_activation =
                cfg!(all(target_arch = "x86_64", target_env = "msvc")).then(|| Arc::new(()));
            if let Some(binding) = &core_mcp_activation {
                match &mut defaults {
                    LocalCoreDefaults::Existing(defaults) => {
                        defaults.arm_core_mcp(Arc::clone(binding))
                    }
                    LocalCoreDefaults::Fresh(defaults) => {
                        defaults.arm_core_mcp(Arc::clone(binding))
                    }
                }
            }
            let offer = LocalCoreHomeOffer {
                placement,
                home,
                connector_identity,
                core_mcp_activation,
            };
            Ok(run(defaults, stop, offer))
        },
    )
}

/// The only status projection Home can receive in this initial channel.
/// This is a short snapshot, not Core readiness or provider connectivity.
pub enum HomeCoreObservation {
    LeaseHeldStorageNotOpened,
}

/// One separate Home offer tied to the actual reserved native owner worker.
pub struct LocalCoreHomeOffer {
    placement: InstalledActivationPlacement,
    home: home_intent::HomeWorker,
    connector_identity: EstablishedIdentity,
    core_mcp_activation: Option<Arc<()>>,
}

/// The successful pipe writer or uncertain suspended child stays owned by
/// the current Core worker until its own shutdown handling.
pub struct LocalCoreHomeAttempt {
    inner: HomeAttempt,
}

enum HomeAttempt {
    NoRequest,
    NotOpened,
    Launched {
        _child: home_child::LiveHomeChild,
        writer: Option<status_pipe::PublishedStatusPipe>,
        _placement: InstalledActivationPlacement,
    },
    CleanupPending(home_child::CleanupPendingHome),
}

impl HomeAttempt {
    fn notice(&self) -> Option<home_intent::Outcome> {
        use home_intent::Outcome;

        match self {
            Self::NoRequest => None,
            Self::NotOpened => Some(Outcome::NotOpened),
            Self::Launched { writer: None, .. } => Some(Outcome::LaunchedNoStatus),
            Self::Launched {
                writer: Some(_), ..
            } => Some(Outcome::StatusSent),
            Self::CleanupPending(_) => Some(Outcome::CleanupUnconfirmed),
        }
    }
}

impl LocalCoreHomeOffer {
    pub fn accept_once(
        self,
        observe: impl FnOnce() -> Option<HomeCoreObservation>,
    ) -> LocalCoreHomeAttempt {
        let Self {
            placement, home, ..
        } = self;
        let inner = match home.wait_for_open() {
            Some(choice) => Self::try_open(placement, choice, observe),
            None => HomeAttempt::NoRequest,
        };
        if let Some(outcome) = inner.notice() {
            home.publish(outcome);
        }
        LocalCoreHomeAttempt { inner }
    }

    /// Run the existing Home and disabled settings actions only.
    pub fn dispatch_until_close(
        self,
        stop: LocalCoreStop,
        observe: impl FnOnce() -> Option<HomeCoreObservation>,
        save: impl FnMut(ApprovedDisabledConnectorDefaults) -> ConnectorSaveNotice,
    ) -> LocalCoreHomeAttempt {
        self.dispatch_local(
            stop,
            observe,
            save,
            None::<fn(ApprovedPrepareLocalCoreMcp) -> PrepareCoreMcpNotice>,
            None::<fn(ApprovedVerifyLocalCoreMcp) -> VerifyCoreMcpNotice>,
            None::<fn(LocalWorkspaceIntent) -> LocalWorkspaceResult>,
        )
    }

    /// The installed Core can separately offer preparing its dormant key.
    /// Open Home remains one-shot and Close ends the owning session.
    pub fn dispatch_with_local_mcp_until_close(
        self,
        stop: LocalCoreStop,
        observe: impl FnOnce() -> Option<HomeCoreObservation>,
        save: impl FnMut(ApprovedDisabledConnectorDefaults) -> ConnectorSaveNotice,
        prepare: impl FnOnce(ApprovedPrepareLocalCoreMcp) -> PrepareCoreMcpNotice,
    ) -> LocalCoreHomeAttempt {
        self.dispatch_local(
            stop,
            observe,
            save,
            Some(prepare),
            None::<fn(ApprovedVerifyLocalCoreMcp) -> VerifyCoreMcpNotice>,
            None::<fn(LocalWorkspaceIntent) -> LocalWorkspaceResult>,
        )
    }

    /// The actual Core entry may present separate prepare and verify choices.
    /// Neither starts a local transport, and normal activation reads no key.
    pub fn dispatch_with_local_mcp_verification_until_close(
        self,
        stop: LocalCoreStop,
        observe: impl FnOnce() -> Option<HomeCoreObservation>,
        save: impl FnMut(ApprovedDisabledConnectorDefaults) -> ConnectorSaveNotice,
        prepare: impl FnOnce(ApprovedPrepareLocalCoreMcp) -> PrepareCoreMcpNotice,
        verify: impl FnOnce(ApprovedVerifyLocalCoreMcp) -> VerifyCoreMcpNotice,
    ) -> LocalCoreHomeAttempt {
        self.dispatch_local(
            stop,
            observe,
            save,
            Some(prepare),
            Some(verify),
            None::<fn(LocalWorkspaceIntent) -> LocalWorkspaceResult>,
        )
    }

    /// Accept one additional typed preview, issued only by the actual native GUI.
    pub fn dispatch_with_workspace_preview_until_close(
        self,
        stop: LocalCoreStop,
        observe: impl FnOnce() -> Option<HomeCoreObservation>,
        save: impl FnMut(ApprovedDisabledConnectorDefaults) -> ConnectorSaveNotice,
        prepare: impl FnOnce(ApprovedPrepareLocalCoreMcp) -> PrepareCoreMcpNotice,
        verify: impl FnOnce(ApprovedVerifyLocalCoreMcp) -> VerifyCoreMcpNotice,
        preview: impl FnMut(LocalWorkspaceIntent) -> LocalWorkspaceResult,
    ) -> LocalCoreHomeAttempt {
        self.dispatch_local(
            stop,
            observe,
            save,
            Some(prepare),
            Some(verify),
            Some(preview),
        )
    }

    fn dispatch_local(
        self,
        stop: LocalCoreStop,
        observe: impl FnOnce() -> Option<HomeCoreObservation>,
        mut save: impl FnMut(ApprovedDisabledConnectorDefaults) -> ConnectorSaveNotice,
        mut prepare: Option<impl FnOnce(ApprovedPrepareLocalCoreMcp) -> PrepareCoreMcpNotice>,
        mut verify: Option<impl FnOnce(ApprovedVerifyLocalCoreMcp) -> VerifyCoreMcpNotice>,
        mut preview: Option<impl FnMut(LocalWorkspaceIntent) -> LocalWorkspaceResult>,
    ) -> LocalCoreHomeAttempt {
        let Self {
            placement,
            home,
            connector_identity,
            core_mcp_activation,
        } = self;
        let current = Arc::new(ConnectorConfigureOrigin {
            approval: Arc::clone(&placement.approval),
            state: Arc::clone(&placement.state),
            held: connector_identity,
        });
        home.offer_configure_origin(Arc::clone(&current));
        if let Some(activation) = core_mcp_activation {
            if prepare.is_some() {
                home.offer_core_mcp_origin(PrepareCoreMcpOrigin {
                    current: Arc::clone(&current),
                    activation: Arc::clone(&activation),
                });
            }
            if verify.is_some() {
                home.offer_verify_mcp_origin(VerifyCoreMcpOrigin {
                    current: Arc::clone(&current),
                    activation: Arc::clone(&activation),
                });
            }
            if preview.is_some() {
                home.offer_preview_origin(WorkspacePreviewOrigin {
                    current,
                    binding: activation,
                });
            }
        }
        let mut unused_open = Some((placement, observe));
        let mut inner = HomeAttempt::NoRequest;
        if home.offer() {
            while let Some(intent) = home.next_intent() {
                match intent {
                    home_intent::OwnerIntent::OpenHome(choice) => {
                        let Some((placement, observe)) = unused_open.take() else {
                            continue;
                        };
                        inner = Self::try_open(placement, choice, observe);
                        if let Some(outcome) = inner.notice() {
                            home.publish(outcome);
                        }
                    }
                    home_intent::OwnerIntent::HomeDeclined => {
                        drop(unused_open.take());
                    }
                    home_intent::OwnerIntent::SaveDisabledConnector(permit) => {
                        let notice = if permit.revalidate_write().is_ok() {
                            save(permit)
                        } else {
                            ConnectorSaveNotice::NotSaved
                        };
                        home.publish_connector(notice);
                    }
                    home_intent::OwnerIntent::PrepareLocalCoreMcp(permit) => {
                        let outcome = match prepare.take() {
                            Some(prepare) if permit.revalidate_write().is_ok() => prepare(permit),
                            _ => PrepareCoreMcpNotice::NotPrepared,
                        };
                        home.publish_core_mcp(outcome);
                    }
                    home_intent::OwnerIntent::VerifyLocalCoreMcp(permit) => {
                        let outcome = match verify.take() {
                            Some(verify) if permit.revalidate_read().is_ok() => verify(permit),
                            _ => VerifyCoreMcpNotice::NotVerified,
                        };
                        home.publish_verified_mcp(outcome);
                    }
                    home_intent::OwnerIntent::Workspace(request) => match request {
                        LocalWorkspaceIntent::Inspect(permit) => {
                            let result = preview
                                .as_mut()
                                .map(|run| run(LocalWorkspaceIntent::Inspect(permit)));
                            let inspected = match result {
                                Some(LocalWorkspaceResult::Qualified(value)) => value,
                                _ => None,
                            };
                            home.publish_preview(LocalWorkspaceResult::Qualified(inspected));
                        }
                        LocalWorkspaceIntent::Read(permit) => {
                            let result = preview
                                .as_mut()
                                .map(|run| run(LocalWorkspaceIntent::Read(permit)));
                            let completed = match result {
                                Some(LocalWorkspaceResult::Snapshot(value)) => value,
                                _ => None,
                            };
                            home.publish_preview(LocalWorkspaceResult::Snapshot(completed));
                        }
                        LocalWorkspaceIntent::Discard(offer) => {
                            if let Some(run) = preview.as_mut() {
                                drop(run(LocalWorkspaceIntent::Discard(offer)));
                            }
                        }
                    },
                }
            }
        }
        // Filtering or a failed offer is not proof that native Close was
        // observed. Retain any launched child/placement through actual Close.
        stop.wait();
        LocalCoreHomeAttempt { inner }
    }

    fn try_open(
        placement: InstalledActivationPlacement,
        choice: home_intent::OpenHome,
        observe: impl FnOnce() -> Option<HomeCoreObservation>,
    ) -> HomeAttempt {
        if placement.require_open().is_err()
            || placement.approval.revalidate().is_err()
            || placement.require_open().is_err()
        {
            return HomeAttempt::NotOpened;
        }
        let Some(HomeCoreObservation::LeaseHeldStorageNotOpened) = observe() else {
            return HomeAttempt::NotOpened;
        };
        if placement.require_open().is_err() {
            return HomeAttempt::NotOpened;
        }
        let owner = &placement.approval.owner;
        let carrier = status_pipe::ConnectedStatusPipe::connect_local_self(owner);
        let Ok(carrier) = carrier else {
            return HomeAttempt::NotOpened;
        };
        let Ok((inputs, writer)) = carrier.into_launch_parts() else {
            return HomeAttempt::NotOpened;
        };
        let child = match home_child::create_verified_home(&placement, choice, inputs) {
            Ok(child) => child,
            Err(home_child::HomeLaunchError::CleanupPending(pending)) => {
                return HomeAttempt::CleanupPending(pending);
            }
            Err(
                home_child::HomeLaunchError::NotCreated(reason)
                | home_child::HomeLaunchError::ChildClosed(reason),
            ) => {
                let _ = reason;
                return HomeAttempt::NotOpened;
            }
        };
        // A refused/late write does not undo this verified resume. Keep the
        // exact child and original placement; no status fabrication or retry.
        let writer = status_pipe::send_observed_health_once(writer, &placement, &child).ok();
        HomeAttempt::Launched {
            _child: child,
            writer,
            _placement: placement,
        }
    }
}

impl LocalCoreHomeAttempt {
    /// Close the one writer and observe any pending rejected-child cleanup
    /// once more. False means the actual terminal outcome is unconfirmed.
    pub fn finish_after_close(self) -> bool {
        use HomeAttempt::{CleanupPending, Launched, NoRequest, NotOpened};
        match self.inner {
            CleanupPending(cleanup) => cleanup.wait_for_cleanup().is_ok(),
            NoRequest | NotOpened | Launched { .. } => true,
        }
    }
}

// Admission can be retained by the one actual installed Core owner handler.
// This is neither a Setup permit nor consent to start another process.
struct InstalledActivationPlacement {
    approval: Arc<ApprovedInstalledV5DefaultsRead>,
    state: Arc<AtomicU8>,
}

impl InstalledActivationPlacement {
    fn hold_home_sibling(&self) -> Result<super::placement::HeldHomeSibling<'_>, FirstRunRefusal> {
        self.require_open()?;
        self.approval.revalidate()?;
        let sibling = self
            .approval
            .program
            .hold_home_sibling(&self.approval.owner)?;
        self.require_open()?;
        Ok(sibling)
    }

    fn require_open(&self) -> Result<(), FirstRunRefusal> {
        if self.state.load(Ordering::Acquire) != RESERVED {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(())
    }
}

fn activation_refused(reason: FirstRunRefusal) -> LocalCoreActivationError {
    LocalCoreActivationError::Existing(ExistingLocalDefaultsError::Admission(reason))
}

fn run_local<T: Send + 'static>(
    policy: SetupPolicy,
    offer_home: bool,
    offer_preview: bool,
    run: impl FnOnce(
        LocalCoreDefaults,
        LocalCoreStop,
        InstalledActivationPlacement,
        Option<home_intent::HomeWorker>,
    ) -> Result<T, LocalCoreActivationError>
    + Send
    + 'static,
) -> Result<T, LocalCoreActivationError> {
    use FirstRunRefusal::{Unavailable, Unsafe};

    let owner = subject().map_err(|_| activation_refused(Unsafe))?;
    require_current_console(&owner).map_err(activation_refused)?;
    let window = LocalCoreWindow::create(offer_home, offer_preview).map_err(activation_refused)?;
    window
        .wait_for_own_activation()
        .map_err(activation_refused)?;
    same_subject(&owner).map_err(activation_refused)?;
    require_current_console(&owner).map_err(activation_refused)?;
    window.require_foreground().map_err(activation_refused)?;

    let (offer, intake) = match policy {
        SetupPolicy::ExistingOnly => (None, None),
        SetupPolicy::OfferOnMissingRoot => {
            let handoff = first_run::handoff(Some(&window));
            let (offer, intake) = handoff.map_err(activation_refused)?;
            (Some(offer), Some(intake))
        }
    };
    let (home_view, home_worker) = if offer_home {
        let (view, worker) =
            home_intent::prepare(&window, offer_preview).map_err(activation_refused)?;
        (Some(view), Some(worker))
    } else {
        (None, None)
    };
    let state = Arc::new(AtomicU8::new(PENDING));
    let (sender, receiver) = mpsc::sync_channel(0);
    window
        .install_stop(StopSwitch {
            state: Arc::clone(&state),
            _sender: sender,
        })
        .map_err(activation_refused)?;
    let worker = thread::Builder::new()
        .name("comgu-local-core-start".into())
        .spawn(move || {
            let (defaults, placement) =
                qualify_owner_defaults(owner, state, intake, InstalledCoreImage::StandaloneCore)?;
            run(defaults, LocalCoreStop { receiver }, placement, home_worker)
        })
        .map_err(|_| activation_refused(Unavailable))?;

    // The same-thread native Close latch disconnects a waiting worker even
    // if Windows is still dispatching the consent modal.
    let event = window.wait_for_close_or_exit(&worker, offer, home_view, false);
    close_worker();
    drop(window);
    // The window and event loop are gone. The worker retains the lease through
    // owner shutdown/join; never wait for a still-needed UI acknowledgment.
    let result = worker.join().map_err(|_| activation_refused(Unavailable))?;
    event.map_err(activation_refused)?;
    result
}

fn run_local_hosted<T: Send + 'static>(
    run: impl FnOnce(LocalCoreDefaults) -> T + Send + 'static,
) -> Result<T, LocalCoreActivationError> {
    use FirstRunRefusal::{Unavailable, Unsafe};

    let owner = subject().map_err(|_| activation_refused(Unsafe))?;
    require_current_console(&owner).map_err(activation_refused)?;
    require_hosted_foreground().map_err(activation_refused)?;
    let setup_owner = subject().map_err(|_| activation_refused(Unsafe))?;
    same_subject(&setup_owner).map_err(activation_refused)?;
    let (offer, intake) = first_run::handoff(None).map_err(activation_refused)?;
    let state = Arc::new(AtomicU8::new(PENDING));
    let (sender, _receiver) = mpsc::sync_channel(0);
    install_stop_switch(StopSwitch {
        state: Arc::clone(&state),
        _sender: sender,
    })
    .map_err(activation_refused)?;
    let worker = thread::Builder::new()
        .name("comgu-local-core-start".into())
        .spawn(move || {
            let (defaults, placement) = qualify_owner_defaults(
                owner,
                state,
                Some(intake),
                InstalledCoreImage::HostedDesktop,
            )?;
            drop(placement);
            Ok(run(defaults))
        })
        .map_err(|_| activation_refused(Unavailable))?;

    let handles = [worker.as_raw_handle(), offer.event()];
    // SAFETY: both handles stay live for this wait: the worker is joined below
    // and `offer` is owned here. The wait only observes their signaled state.
    let observed =
        unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE) };
    let event = if observed == WAIT_OBJECT_0 + 1 {
        // A genuinely absent first root needs the explicit native Setup
        // consent; show the native window only for that decision.
        let setup = setup_hosted_window(&worker, offer, &setup_owner);
        close_worker();
        setup
    } else if observed == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err(Unavailable)
    };
    close_worker();
    let result = worker.join().map_err(|_| activation_refused(Unavailable))?;
    event.map_err(activation_refused)?;
    result
}

fn setup_hosted_window<T>(
    worker: &JoinHandle<Result<T, LocalCoreActivationError>>,
    offer: first_run::SetupUi,
    owner: &Subject,
) -> Result<(), FirstRunRefusal> {
    let window = LocalCoreWindow::create(false, false)?;
    window.wait_for_own_activation()?;
    same_subject(owner)?;
    require_current_console(owner)?;
    window.require_foreground()?;
    first_run::show_button(&window)?;
    let event = window.wait_for_close_or_exit(worker, Some(offer), None, true);
    drop(window);
    event
}

fn qualify_owner_defaults(
    owner: Subject,
    state: Arc<AtomicU8>,
    intake: Option<first_run::SetupWorker>,
    image: InstalledCoreImage,
) -> Result<(LocalCoreDefaults, InstalledActivationPlacement), LocalCoreActivationError> {
    use FirstRunRefusal::Unavailable;
    use LocalCoreActivationError::{Confirmation, Existing, Setup};

    let ensure_open = || {
        if state.load(Ordering::Acquire) == CANCELLED {
            Err(activation_refused(Unavailable))
        } else {
            Ok(())
        }
    };
    let reserve = || {
        state
            .compare_exchange(PENDING, RESERVED, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| activation_refused(Unavailable))?;
        ensure_open()
    };
    ensure_open()?;
    require_current_console(&owner).map_err(activation_refused)?;
    same_subject(&owner).map_err(activation_refused)?;
    let local = folder(&FOLDERID_LocalAppData).map_err(|_| activation_refused(Unavailable))?;
    let (drive, _) = local_parts(&local).map_err(activation_refused)?;
    let volume = query_local_volume(drive).map_err(activation_refused)?;
    ensure_open()?;
    let program = HeldProgramPlacement::qualify(&owner, &local, &volume, image)
        .map_err(activation_refused)?;
    let approval = Arc::new(ApprovedInstalledV5DefaultsRead {
        owner,
        local,
        volume,
        program,
    });
    ensure_open()?;
    let missing_root = if intake.is_some() {
        MissingRootUse::RetainForSetup
    } else {
        MissingRootUse::ReportMissing
    };
    let observed = probe_own_local_defaults(&approval, missing_root).map_err(Existing)?;
    let defaults = match observed {
        OwnLocalDefaultsProbe::Existing(defaults) => {
            reserve()?;
            LocalCoreDefaults::Existing(*defaults)
        }
        OwnLocalDefaultsProbe::RootAbsent(missing) => {
            let Some(intake) = intake else {
                return Err(Existing(ExistingLocalDefaultsError::Profile(
                    super::ReopenInternalError::Missing,
                )));
            };
            ensure_open()?;
            let approval = intake.offer_and_wait().map_err(Confirmation)?;
            reserve()?;
            let origin = InstalledFreshOrigin {
                missing,
                state: Arc::clone(&state),
            };
            let defaults =
                initialize_installed_fresh_local_defaults(approval, origin).map_err(Setup)?;
            LocalCoreDefaults::Fresh(defaults)
        }
    };
    ensure_open()?;
    let placement = InstalledActivationPlacement { approval, state };
    Ok((defaults, placement))
}

// The single-app Tauri window is the visible foreground window; no native
// Core window exists for an existing profile. Require a visible foreground
// window owned by this process before the hosted Core starts.
fn require_hosted_foreground() -> Result<(), FirstRunRefusal> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        // SAFETY: this getter transfers no handle and observes only the
        // current desktop's foreground window.
        let window = unsafe { GetForegroundWindow() };
        if !window.is_null() {
            let mut process = 0;
            // SAFETY: the HWND is used only as an OS query operand, never
            // dereferenced, and the process-ID out slot is writable.
            let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
            // SAFETY: this pseudo-identity query has no caller-controlled inputs.
            let local_process = unsafe { GetCurrentProcessId() };
            // SAFETY: the HWND is only observed for visibility.
            if thread != 0 && process == local_process && unsafe { IsWindowVisible(window) } != 0 {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Err(FirstRunRefusal::Unsafe);
        }
        thread::sleep(Duration::from_millis(25));
    }
}

pub(super) fn require_current_console(owner: &Subject) -> Result<(), FirstRunRefusal> {
    let mut session = 0;
    // SAFETY: only the current process ID is used and the out slot is writable.
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 {
        return Err(FirstRunRefusal::Unavailable);
    }
    // The restriction is scoped to this internal ordinary local action. A
    // guest's own OS console is not treated as remote just for being virtual.
    // SAFETY: the getters observe only the local console/session of this process.
    let (console, remote, shadowed) = unsafe {
        (
            WTSGetActiveConsoleSessionId(),
            GetSystemMetrics(SM_REMOTESESSION),
            GetSystemMetrics(SM_REMOTECONTROL),
        )
    };
    if console == u32::MAX
        || session == 0
        || session != owner.session_id()
        || session != console
        || remote != 0
        || shadowed != 0
    {
        return Err(FirstRunRefusal::Unsafe);
    }
    Ok(())
}

struct CoreClass {
    instance: HINSTANCE,
    name: [u16; 29],
}

impl CoreClass {
    fn register() -> Result<Self, FirstRunRefusal> {
        let name = widen(b"ComGu5Native.Core.LocalStart\0");
        // SAFETY: null means the current executable; no ownership is transferred.
        let instance = unsafe { GetModuleHandleW(null()) };
        if instance.is_null() {
            return Err(FirstRunRefusal::Unavailable);
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..WNDCLASSW::default()
        };
        // SAFETY: class/name live through the call and function pointer is static.
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(Self { instance, name })
    }
}

impl Drop for CoreClass {
    fn drop(&mut self) {
        // SAFETY: our window is destroyed first, on the same thread.
        let _ = unsafe { UnregisterClassW(self.name.as_ptr(), self.instance) };
    }
}

// The HWND and single window slot remain on this one application UI thread.
struct LocalCoreWindow {
    window: HWND,
    _class: CoreClass,
}

impl LocalCoreWindow {
    fn create(with_home: bool, with_preview: bool) -> Result<Self, FirstRunRefusal> {
        let class = CoreClass::register()?;
        if !WINDOW.with(|state| {
            if matches!(state.get(), WindowState::Empty) {
                state.set(WindowState::Creating);
                true
            } else {
                false
            }
        }) {
            return Err(FirstRunRefusal::Unavailable);
        }
        let title = widen(b"ComGu 5 Native Core - Local settings\0");
        let (size_x, size_y, extra_style) = if with_preview {
            (
                720,
                460,
                windows_sys::Win32::UI::WindowsAndMessaging::WS_CLIPCHILDREN,
            )
        } else {
            (420, if with_home { 254 } else { 155 }, 0)
        };
        // SAFETY: all strings and the class/instance live through creation.
        // No parent, supplied HWND, callback state, WebView, or external message hook.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.name.as_ptr(),
                title.as_ptr(),
                WS_CAPTION | WS_SYSMENU | extra_style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                size_x,
                size_y,
                null_mut(),
                null_mut(),
                class.instance,
                null(),
            )
        };
        if window.is_null() {
            WINDOW.with(|state| state.set(WindowState::Empty));
            return Err(FirstRunRefusal::Unavailable);
        }
        let owned = Self {
            window,
            _class: class,
        };
        if !is_open(window) {
            return Err(FirstRunRefusal::Unavailable);
        }
        // SAFETY: this is our live window on the same native thread; the
        // return value is the previous visibility, not a success result.
        let _ = unsafe { ShowWindow(owned.window, SW_SHOWNORMAL) };
        // The OS can honor an initial hidden-window startup request. Do not
        // start or wait indefinitely for activation of an unshown window.
        if !is_open(owned.window) || unsafe { IsWindowVisible(owned.window) } == 0 {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(owned)
    }

    fn require_foreground(&self) -> Result<(), FirstRunRefusal> {
        if !is_open(self.window) {
            return Err(FirstRunRefusal::Unavailable);
        }
        let current = current_foreground().map_err(|_| FirstRunRefusal::Unsafe)?;
        // SAFETY: self owns the live HWND on this thread.
        if current != self.window || unsafe { IsWindowVisible(self.window) } == 0 {
            return Err(FirstRunRefusal::Unsafe);
        }
        if !is_open(self.window) {
            return Err(FirstRunRefusal::Unavailable);
        }
        Ok(())
    }

    fn install_stop(&self, stop: StopSwitch) -> Result<(), FirstRunRefusal> {
        if !is_open(self.window) {
            return Err(FirstRunRefusal::Unavailable);
        }
        install_stop_switch(stop)
    }

    fn wait_for_own_activation(&self) -> Result<(), FirstRunRefusal> {
        if self.require_foreground().is_ok() {
            return Ok(());
        }
        let mut message = MSG::default();
        while is_open(self.window) {
            // SAFETY: message is writable and this HWND belongs to our thread.
            let status = unsafe { GetMessageW(&mut message, self.window, 0, 0) };
            if status <= 0 || !is_open(self.window) {
                return Err(FirstRunRefusal::Unavailable);
            }
            if message.hwnd == self.window
                && message.message == FOCUSED
                && self.require_foreground().is_ok()
            {
                return Ok(());
            }
            // SAFETY: the initialized message was obtained from this window's queue.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        Err(FirstRunRefusal::Unavailable)
    }

    fn wait_for_close_or_exit<T>(
        &self,
        worker: &JoinHandle<T>,
        setup: Option<first_run::SetupUi>,
        home: Option<home_intent::HomeUi>,
        hide_after_setup: bool,
    ) -> Result<(), FirstRunRefusal> {
        let mut handle = [worker.as_raw_handle(), null_mut(), null_mut()];
        let mut count = 1u32;
        let setup_index = setup.as_ref().map(|setup| {
            let index = count;
            handle[index as usize] = setup.event();
            count += 1;
            index
        });
        let home_index = home.as_ref().map(|home| {
            let index = count;
            handle[index as usize] = home.event();
            count += 1;
            index
        });
        let mut message = MSG::default();
        while is_open(self.window) {
            // SAFETY: the JoinHandle and optional UI event remain live for
            // the complete wait. No handle is transferred or duplicated.
            let observed = unsafe {
                MsgWaitForMultipleObjectsEx(
                    count,
                    handle.as_ptr(),
                    INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if observed == WAIT_OBJECT_0 {
                return Ok(());
            }
            if setup_index.is_some_and(|index| observed == WAIT_OBJECT_0 + index) {
                first_run::show_button(self)?;
                continue;
            }
            if let Some(home) = &home
                && home_index.is_some_and(|index| observed == WAIT_OBJECT_0 + index)
            {
                home.dispatch(self)?;
                continue;
            }
            if observed != WAIT_OBJECT_0 + count {
                return Err(FirstRunRefusal::Unavailable);
            }
            // Bound dispatch work before re-observing actual worker termination.
            for _ in 0..MESSAGE_BATCH {
                // SAFETY: use this dedicated native UI thread's own queue.
                if unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } == 0 {
                    break;
                }
                if message.message == WM_QUIT || !is_open(self.window) {
                    return Ok(());
                }
                if message.message == WM_PAINT
                    && home
                        .as_ref()
                        .is_some_and(|home| home.owns_result_label(message.hwnd))
                {
                    // SAFETY: this queued paint targets only the retained
                    // native read-only result label on this same GUI thread.
                    // It never reaches keyboard translation or intent handling.
                    unsafe { DispatchMessageW(&message) };
                    continue;
                }
                if message.hwnd == self.window
                    || first_run::button_message(message.hwnd)
                    || home_intent::button_message(message.hwnd)
                    || workspace_ui::belongs(message.hwnd)
                {
                    if first_run::route_keyboard(self.window, &mut message)
                        || home_intent::route_keyboard(self.window, &mut message)
                        || workspace_ui::route_keyboard(self.window, &mut message)
                    {
                        continue;
                    }
                    // SAFETY: initialized queued message for our own window or child.
                    unsafe {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
            if setup.is_some() {
                first_run::deliver_if_requested(self, hide_after_setup)?;
            }
            if let Some(home) = &home {
                home.deliver_requested(self);
            }
        }
        Ok(())
    }
}

impl Drop for LocalCoreWindow {
    fn drop(&mut self) {
        if latch_closed(self.window) {
            WINDOW.with(|state| state.set(WindowState::Retiring));
            // SAFETY: same thread, own still-live HWND, before dropping its class.
            let _ = unsafe { DestroyWindow(self.window) };
        }
        first_run::reset_button();
        home_intent::reset_button();
        workspace_ui::reset();
        WINDOW.with(|state| state.set(WindowState::Empty));
    }
}

fn is_open(window: HWND) -> bool {
    WINDOW.with(|state| matches!(state.get(), WindowState::Open(owned) if owned == window))
}

fn latch_closed(window: HWND) -> bool {
    let paired = WINDOW.with(|state| match state.get() {
        WindowState::Open(owned) if owned == window => {
            state.set(WindowState::Closed(window));
            true
        }
        WindowState::Closed(owned) if owned == window => true,
        _ => false,
    });
    if paired {
        close_worker();
    }
    paired
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        WINDOW.with(|state| {
            if matches!(state.get(), WindowState::Creating) {
                state.set(WindowState::Open(window));
            }
        });
    }
    if message == WM_CLOSE && latch_closed(window) {
        // Closure is already latched synchronously. This message only wakes a wait.
        // SAFETY: post one fixed notification to the live owned HWND.
        if unsafe { PostMessageW(window, CLOSED, 0, 0) } == 0 {
            // SAFETY: wake/stop this dedicated thread if its queue rejects the wake.
            unsafe { PostQuitMessage(0) };
        }
        return 0;
    }
    if message == WM_NCDESTROY && latch_closed(window) {
        // Unexpected native destruction also wakes the UI. Our deliberate
        // retirement has already disarmed the actor and posts no stale quit.
        WINDOW.with(|state| state.set(WindowState::Destroyed));
        // SAFETY: enqueue quit only in this dedicated native window thread.
        unsafe { PostQuitMessage(0) };
    }
    if message == WM_COMMAND && is_open(window) {
        let requested = first_run::observe_command(wparam, lparam)
            || home_intent::observe_command(wparam, lparam)
            || workspace_ui::observe_command(wparam, lparam);
        if requested {
            return 0;
        }
    }
    if workspace_ui::handles(window, message, wparam, lparam) {
        return 0;
    }
    if message == WM_ACTIVATE && is_open(window) && (wparam & 0xffff) != WA_INACTIVE as usize {
        // SAFETY: a fixed wake is not an admission; it is followed by the real
        // foreground HWND/process/thread, console, account, and held checks.
        if unsafe { PostMessageW(window, FOCUSED, 0, 0) } == 0 {
            // SAFETY: fail closed if this thread cannot queue the wake.
            unsafe { PostQuitMessage(0) };
        }
    }
    // SAFETY: all parameters are from the Windows-owned window procedure call.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosted_stop_switch_installs_once_and_close_worker_cancels_it() {
        let state = Arc::new(AtomicU8::new(PENDING));
        let (sender, _receiver) = mpsc::sync_channel(0);
        install_stop_switch(StopSwitch {
            state: Arc::clone(&state),
            _sender: sender,
        })
        .expect("first install");
        let (sender, _receiver) = mpsc::sync_channel(0);
        assert!(
            install_stop_switch(StopSwitch {
                state: Arc::clone(&state),
                _sender: sender,
            })
            .is_err()
        );
        close_worker();
        assert_eq!(state.load(Ordering::Acquire), CANCELLED);
        let (sender, _receiver) = mpsc::sync_channel(0);
        install_stop_switch(StopSwitch {
            state: Arc::clone(&state),
            _sender: sender,
        })
        .expect("reinstall after close");
        close_worker();
    }
}
