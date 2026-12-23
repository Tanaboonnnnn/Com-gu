//! Core surface tool inventory, live guards and the dispatch seam.
//!
//! Registration and live-capability decisions come from the reviewed
//! discovery cache; this module only names the Core tools, maps them to the
//! cache's capability/feature variants, and defines the backend boundary that
//! performs an authorized call.

use comgu_mcp_discovery_cache::{
    CoreFeatures, EffectiveCapabilities, ExposureSnapshot, FeatureTool, Prerequisite, Tool,
};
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
    Session,
    Agents,
}

impl CoreTool {
    pub const ALL: [CoreTool; 8] = [
        CoreTool::Read,
        CoreTool::ViewImage,
        CoreTool::Find,
        CoreTool::ApplyPatch,
        CoreTool::ExecCommand,
        CoreTool::WriteStdin,
        CoreTool::Session,
        CoreTool::Agents,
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
            Self::Session => "session",
            Self::Agents => "agents",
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
    pub const fn from_feature(tool: FeatureTool) -> Self {
        match tool {
            FeatureTool::Session => Self::Session,
            FeatureTool::Agents => Self::Agents,
        }
    }

    #[must_use]
    pub const fn capability(self) -> Option<Tool> {
        match self {
            Self::Read => Some(Tool::Read),
            Self::ViewImage => Some(Tool::ViewImage),
            Self::Find => Some(Tool::Find),
            Self::ApplyPatch => Some(Tool::ApplyPatch),
            Self::ExecCommand => Some(Tool::ExecCommand),
            Self::WriteStdin => Some(Tool::WriteStdin),
            Self::Session | Self::Agents => None,
        }
    }

    #[must_use]
    pub const fn feature(self) -> Option<FeatureTool> {
        match self {
            Self::Session => Some(FeatureTool::Session),
            Self::Agents => Some(FeatureTool::Agents),
            _ => None,
        }
    }
}

/// Live, trusted inputs for one request. The owning Core supplies the
/// effective capabilities and feature switches after platform, read-only and
/// runtime-profile policy; nothing here is derived from request content.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LiveContext {
    pub capabilities: EffectiveCapabilities,
    pub features: CoreFeatures,
}

/// Tools exposed for one listener, in registration order. Capability tools
/// come first, then the Core feature tools; Desktop tools are never part of
/// the Core surface.
#[must_use]
pub fn exposed_tools(snapshot: ExposureSnapshot) -> Vec<CoreTool> {
    let mut tools = Vec::new();
    for tool in snapshot.tools() {
        if let Some(core) = CoreTool::from_capability(tool) {
            tools.push(core);
        }
    }
    for feature in snapshot.feature_tools() {
        tools.push(CoreTool::from_feature(feature));
    }
    tools
}

/// Live guard for one exposed Core tool. `NotRegistered` means the tool was
/// never exposed for this listener; `DisabledByLiveCapability` means it stays
/// listed for a cached client snapshot but the live permission is off.
#[must_use]
pub fn assess_live(snapshot: ExposureSnapshot, tool: CoreTool, live: LiveContext) -> Prerequisite {
    match (tool.capability(), tool.feature()) {
        (Some(capability), _) => snapshot.assess_live(capability, live.capabilities),
        (_, Some(feature)) => snapshot.assess_feature_live(feature, live.features),
        _ => Prerequisite::NotRegistered,
    }
}

/// Refusal text for a tool whose live permission or feature was switched off
/// after it was exposed. Matches the v4.1.7 handler messages.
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
        CoreTool::Session => {
            "FEATURE_DISABLED: Session recording is switched off in ComGu. Ask the user to enable \"Record sessions\" in the app, then try again."
                .to_owned()
        }
        CoreTool::Agents => {
            "FEATURE_DISABLED: Multi-agent mode is switched off in ComGu. Ask the user to enable \"Multi-agent mode (experimental)\" in the app, then try again."
                .to_owned()
        }
    }
}

/// One authorized tool call handed to the owning backend. The server has
/// already checked registration and the live guard; the backend still owns
/// operation-time authorization, root/path checks and execution.
pub struct ToolCall<'a> {
    pub tool: CoreTool,
    pub arguments: &'a Value,
    pub request_id: Option<&'a str>,
    pub live: LiveContext,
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
    fn call<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, ToolOutcome>;
}
