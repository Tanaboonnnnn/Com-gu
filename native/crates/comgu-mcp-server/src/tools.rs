//! Core and Desktop surface tool inventories, live guards and the dispatch
//! seams.
//!
//! Registration and live-capability decisions come from the reviewed
//! discovery cache; this module only names the Core and Desktop tools, maps
//! them to the cache's capability variants, and defines the backend
//! boundaries that perform an authorized call.
//!
//! The v5 Core surface exposes exactly six capability tools. The v4.1.7
//! `session` and `agents` feature tools are deliberately not part of it: the
//! job id system replaces session recording and multi-agent mode is gone.
//! The discovery cache keeps its feature model for its own contract, but this
//! server never registers or dispatches feature tools.

use comgu_files::OWNER_AUTHORITY_REVOKED;
use comgu_mcp_discovery_cache::{EffectiveCapabilities, ExposureSnapshot, Prerequisite, Tool};
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The Core surface's complete tool inventory, in v4.1.7 registration order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoreTool {
    Read,
    ViewImage,
    Find,
    ApplyPatch,
    ExecCommand,
    WriteStdin,
}

impl CoreTool {
    pub const ALL: [CoreTool; 6] = [
        CoreTool::Read,
        CoreTool::ViewImage,
        CoreTool::Find,
        CoreTool::ApplyPatch,
        CoreTool::ExecCommand,
        CoreTool::WriteStdin,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ViewImage => "view_image",
            Self::Find => "find",
            Self::ApplyPatch => "apply_patch",
            Self::ExecCommand => "exec_command",
            Self::WriteStdin => "write_stdin",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    #[must_use]
    pub fn from_capability(tool: Tool) -> Option<Self> {
        match tool {
            Tool::Read => Some(Self::Read),
            Tool::ViewImage => Some(Self::ViewImage),
            Tool::Find => Some(Self::Find),
            Tool::ApplyPatch => Some(Self::ApplyPatch),
            Tool::ExecCommand => Some(Self::ExecCommand),
            Tool::WriteStdin => Some(Self::WriteStdin),
            Tool::Observe | Tool::Computer => None,
        }
    }

    #[must_use]
    pub const fn capability(self) -> Tool {
        match self {
            Self::Read => Tool::Read,
            Self::ViewImage => Tool::ViewImage,
            Self::Find => Tool::Find,
            Self::ApplyPatch => Tool::ApplyPatch,
            Self::ExecCommand => Tool::ExecCommand,
            Self::WriteStdin => Tool::WriteStdin,
        }
    }
}

/// The Desktop surface's complete tool inventory, in v4.1.7 registration
/// order. ChatGPT keeps these on the separate Desktop path; the Gemini
/// combined surface lists them alongside the Core tools.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopTool {
    Observe,
    Computer,
}

impl DesktopTool {
    pub const ALL: [DesktopTool; 2] = [DesktopTool::Observe, DesktopTool::Computer];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Computer => "computer",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    #[must_use]
    pub fn from_capability(tool: Tool) -> Option<Self> {
        match tool {
            Tool::Observe => Some(Self::Observe),
            Tool::Computer => Some(Self::Computer),
            _ => None,
        }
    }

    #[must_use]
    pub const fn capability(self) -> Tool {
        match self {
            Self::Observe => Tool::Observe,
            Self::Computer => Tool::Computer,
        }
    }
}

/// Live, trusted inputs for one request. The owning Core supplies the
/// effective capabilities after platform, read-only and runtime-profile
/// policy; nothing here is derived from request content.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LiveContext {
    pub capabilities: EffectiveCapabilities,
}

/// One exposed tool on a surface with its live guard state. `live` is true
/// only when the tool is registered and the current capabilities satisfy its
/// coarse prerequisite; a listed tool with `live: false` stays exposed for a
/// cached client snapshot but the live handler refuses it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SurfaceToolState {
    pub name: &'static str,
    pub live: bool,
}

/// One surface's real exposure projection: identity, exposed tools and live
/// state derived from the listener's exposure cache and the live capabilities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SurfaceStateProjection {
    pub capabilities: EffectiveCapabilities,
    pub surface: &'static str,
    pub server_name: &'static str,
    pub tools: Vec<SurfaceToolState>,
}

/// Core tools exposed for one listener, in registration order. Only
/// capability tools are mapped; the discovery cache's feature tools
/// (`session`, `agents`) are never registered on the v5 Core surface.
#[must_use]
pub fn exposed_tools(snapshot: ExposureSnapshot) -> Vec<CoreTool> {
    snapshot
        .tools()
        .filter_map(CoreTool::from_capability)
        .collect()
}

/// Desktop tools exposed for one listener, in registration order. The cache
/// decides placement and coarse capability exposure.
#[must_use]
pub fn exposed_desktop_tools(snapshot: ExposureSnapshot) -> Vec<DesktopTool> {
    snapshot
        .tools()
        .filter_map(DesktopTool::from_capability)
        .collect()
}

/// Live guard for one exposed Core tool. `NotRegistered` means the tool was
/// never exposed for this listener; `DisabledByLiveCapability` means it stays
/// listed for a cached client snapshot but the live permission is off.
#[must_use]
pub fn assess_live(snapshot: ExposureSnapshot, tool: CoreTool, live: LiveContext) -> Prerequisite {
    snapshot.assess_live(tool.capability(), live.capabilities)
}

/// Live guard for one exposed Desktop tool. Uses the Desktop placement's
/// coarse prerequisites (`screen` for `observe`; `control` or a clipboard
/// permission for `computer`) on the same snapshot.
#[must_use]
pub fn assess_desktop_live(
    snapshot: ExposureSnapshot,
    tool: DesktopTool,
    live: LiveContext,
) -> Prerequisite {
    snapshot.assess_live(tool.capability(), live.capabilities)
}

/// No data from an obsolete owner grant may be delivered after a known
/// revocation. Earlier admitted side effects may already have committed, so
/// preserve confirmed success or uncertainty without returning private paths,
/// output or terminal continuation handles, or telling the model to replay.
#[must_use]
pub fn withheld_core_outcome(tool: CoreTool, outcome: &ToolOutcome) -> ToolOutcome {
    // A real pre-dispatch refusal confirms no new operation was started.
    // Preserve it for every tool; don't fabricate an in-flight outcome.
    if outcome.is_error
        && outcome.structured_content.is_none()
        && matches!(outcome.content.as_slice(), [ToolContent::Text(message)] if message == OWNER_AUTHORITY_REVOKED)
    {
        return outcome.clone();
    }
    if matches!(tool, CoreTool::Read | CoreTool::Find | CoreTool::ViewImage) {
        return ToolOutcome::error(
            "TOOL_DISABLED: Core owner authorization unavailable or revoked before result delivery.",
        );
    }
    if outcome.is_error {
        ToolOutcome::error(
            "OWNER_AUTHORITY_UNVERIFIED: an admitted operation did not confirm success. Effects may already have occurred; inspect local Activity before repeating. Details withheld.",
        )
    } else {
        ToolOutcome::text(
            "OWNER_AUTHORITY_UNVERIFIED: the operation was admitted under the prior owner grant and returned a result. Details withheld; do not replay automatically.",
        )
    }
}

/// Refusal text for a Core tool whose live permission was switched off after
/// it was exposed. Matches the v4.1.7 handler messages.
#[must_use]
pub fn disabled_message(tool: CoreTool) -> String {
    match tool {
        CoreTool::Read => {
            "TOOL_DISABLED: read is disabled by the current ComGu permissions. Ask the user to enable reading in the app."
                .to_owned()
        }
        CoreTool::ViewImage => {
            "TOOL_DISABLED: view_image is disabled by the current ComGu permissions. Ask the user to enable reading in the app."
                .to_owned()
        }
        CoreTool::ApplyPatch => {
            "TOOL_DISABLED: apply_patch is disabled by the current ComGu permissions. Ask the user to enable changing files in the app."
                .to_owned()
        }
        CoreTool::Find | CoreTool::ExecCommand | CoreTool::WriteStdin => format!(
            "TOOL_DISABLED: {} is disabled by the current ComGu permissions. Ask the user to enable the permission in the app, then retry. If the tool list in this conversation is stale, start a new chat.",
            tool.name()
        ),
    }
}

/// Refusal text for a Desktop tool whose live permission was switched off
/// after it was exposed. Matches the v4.1.7 handler messages.
#[must_use]
pub fn desktop_disabled_message(tool: DesktopTool) -> String {
    match tool {
        DesktopTool::Observe => "TOOL_DISABLED: screen observation was turned off.".to_owned(),
        DesktopTool::Computer => {
            "TOOL_DISABLED: mouse and keyboard control is disabled and no clipboard permission is active."
                .to_owned()
        }
    }
}

/// Honest refusal for a Desktop tool until the CUA adapter is wired behind
/// the Desktop backend seam.
#[must_use]
pub fn desktop_unavailable_message(tool: DesktopTool) -> String {
    format!(
        "TOOL_UNAVAILABLE: {} is not available in this native build: no desktop driver is wired.",
        tool.name()
    )
}

/// One authorized Core tool call handed to the owning backend. The server has
/// already checked registration and the live guard; the backend still owns
/// operation-time authorization, root/path checks and execution.
pub struct ToolCall<'a> {
    pub tool: CoreTool,
    pub arguments: &'a Value,
    pub request_id: Option<&'a str>,
    pub live: LiveContext,
}

/// Trusted owner-scope recheck supplied internally by the installed Core.
/// Never constructed from tool arguments or requester headers.
pub type DesktopOwnerAuthority =
    std::sync::Arc<dyn Fn() -> EffectiveCapabilities + Send + Sync + 'static>;

/// One authorized Desktop tool call handed to the Desktop backend seam. The
/// server has already checked registration and the live guard; the seam still
/// owns operation-time authorization and execution.
pub struct DesktopToolCall<'a> {
    pub tool: DesktopTool,
    pub arguments: &'a Value,
    pub request_id: Option<&'a str>,
    pub live: LiveContext,
    pub owner_authority: Option<DesktopOwnerAuthority>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToolContent {
    Text(String),
    Image { data: String, mime_type: String },
}

impl ToolContent {
    #[must_use]
    pub fn to_json(&self) -> Value {
        match self {
            Self::Text(text) => json!({ "type": "text", "text": text }),
            Self::Image { data, mime_type } => {
                json!({ "type": "image", "data": data, "mimeType": mime_type })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolOutcome {
    pub content: Vec<ToolContent>,
    pub is_error: bool,
    pub structured_content: Option<Value>,
}

impl ToolOutcome {
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ToolContent::Text(text.into())],
            is_error: false,
            structured_content: None,
        }
    }

    #[must_use]
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            content: vec![ToolContent::Text(text.into())],
            is_error: true,
            structured_content: None,
        }
    }

    #[must_use]
    pub fn to_result(&self, modern: bool, server_info: &Value) -> Value {
        let mut result = json!({
            "content": self.content.iter().map(ToolContent::to_json).collect::<Vec<_>>(),
        });
        if self.is_error {
            result["isError"] = json!(true);
        }
        if let Some(structured) = &self.structured_content {
            result["structuredContent"] = structured.clone();
        }
        if modern {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({ "io.modelcontextprotocol/serverInfo": server_info });
        }
        result
    }
}

/// The owning Core's tool implementation boundary. The server calls this only
/// after the tool is registered for the listener and the live guard passes.
pub trait CoreBackend: Send + Sync + 'static {
    /// When supplied by the Gemini file backend, these exact alias names (not
    /// host paths) specialize read/find discovery for the lifetime of the listener.
    fn gemini_read_workspaces(&self) -> Option<&[String]> {
        None
    }

    /// A scoped Gemini backend may advertise the actual native image tool
    /// under its current workspace read grant. A generic or text-only adapter
    /// does not acquire it implicitly from the coarse read capability.
    fn gemini_view_image(&self) -> bool {
        false
    }

    /// Actual single-workspace generic V4A update backend, distinct from
    /// the held exact snippet CAS extension. Mere edit bits do not register it.
    fn gemini_apply_patch_workspaces(&self) -> Option<&[String]> {
        None
    }

    /// Actual equivalent Core ceilings for explicitly owner-confirmed roots.
    /// This is an in-process-only extension; raw HTTP callers cannot invoke it.
    fn gemini_full_workspaces(&self) -> &[(String, EffectiveCapabilities)] {
        &[]
    }

    /// Strict edit catalog may include separately qualified full roots only
    /// for the authenticated, owner-bound in-process caller.
    fn gemini_authenticated_edit_workspaces(&self) -> Option<&[String]> {
        self.gemini_edit_workspaces()
    }

    fn call_gemini_authenticated<'a>(
        &'a self,
        _call: ToolCall<'a>,
        _current: comgu_files::OwnerAuthority,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async {
            ToolOutcome::error("TOOL_DISABLED: authenticated workspace backend unavailable.")
        })
    }

    fn call_gemini_authenticated_patch<'a>(
        &'a self,
        _arguments: &'a Value,
        _live: LiveContext,
        _current: comgu_files::OwnerAuthority,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async {
            ToolOutcome::error("TOOL_DISABLED: authenticated workspace editor unavailable.")
        })
    }

    /// A narrow workspace-edit extension; not a Core apply_patch alias.
    /// Only a host-owned, approved Gemini adapter with actual held native edit
    /// roots supplies this catalog.
    fn gemini_edit_workspaces(&self) -> Option<&[String]> {
        None
    }

    fn call_gemini_patch<'a>(
        &'a self,
        _arguments: &'a Value,
        _live: LiveContext,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async { ToolOutcome::error("TOOL_DISABLED: workspace editing is not available.") })
    }

    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome>;
}

/// The Desktop tool implementation boundary. Until the CUA adapter is wired,
/// [`UnavailableDesktopBackend`] answers every authorized call with an
/// explicit `TOOL_UNAVAILABLE` error.
pub trait DesktopBackend: Send + Sync + 'static {
    fn call<'a>(&'a self, call: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome>;
}

/// Default Desktop seam: no CUA adapter is wired in this native build.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnavailableDesktopBackend;

impl DesktopBackend for UnavailableDesktopBackend {
    fn call<'a>(&'a self, call: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        let outcome = ToolOutcome::error(desktop_unavailable_message(call.tool));
        Box::pin(async move { outcome })
    }
}
