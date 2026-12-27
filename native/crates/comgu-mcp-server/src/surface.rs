//! Static per-surface policy for the loopback MCP listener.
//!
//! Each [`SurfaceProfile`] row owns the identity, instructions, route prefix,
//! exposure-cache placement and tool set of one tokenized surface. The server
//! looks rows up by [`Surface`] instead of matching per call site.

use comgu_core_mcp_admission::Surface;
use comgu_mcp_discovery_cache::{
    DesktopPlacement, EffectiveCapabilities, ExposureSnapshot, Prerequisite,
};
use serde_json::{Value, json};

use crate::descriptors;
use crate::tools::{
    CoreTool, DesktopTool, LiveContext, SurfaceStateProjection, SurfaceToolState,
    assess_desktop_live, assess_live, exposed_desktop_tools, exposed_tools,
};

/// Shared prefix of every surface's protected-resource metadata route.
pub(crate) const PROTECTED_RESOURCE_PREFIX: &str = "/.well-known/oauth-protected-resource";

const CORE_INSTRUCTIONS: &str = "ComGu Core exposes approved files, patches and a terminal on this computer. Read before editing, stay inside the approved workspace roots, and use only the tools and permissions the app currently grants.";
const GEMINI_INSTRUCTIONS: &str = "ComGu Gemini exposes the same approved files, patches, terminal and desktop tools as ComGu Core and Desktop on this computer. Read before editing, stay inside the approved workspace roots, and use only the tools and permissions the app currently grants.";

/// One surface's static policy row.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SurfaceProfile {
    surface: Surface,
    server_name: &'static str,
    resource_name: &'static str,
    instructions: &'static str,
    route_prefix: &'static str,
    placement: DesktopPlacement,
    tool_set: ToolSet,
}

/// The inventory a surface lists and the rule it resolves `tools/call` by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ToolSet {
    Core,
    Desktop,
    CoreThenDesktop,
}

impl ToolSet {
    fn descriptors(self, snapshot: ExposureSnapshot) -> Vec<Value> {
        match self {
            Self::Core => exposed_tools(snapshot)
                .into_iter()
                .map(descriptors::descriptor)
                .collect(),
            Self::Desktop => exposed_desktop_tools(snapshot)
                .into_iter()
                .map(descriptors::desktop_descriptor)
                .collect(),
            Self::CoreThenDesktop => {
                let mut tools: Vec<Value> = exposed_tools(snapshot)
                    .into_iter()
                    .map(descriptors::descriptor)
                    .collect();
                tools.extend(
                    exposed_desktop_tools(snapshot)
                        .into_iter()
                        .map(descriptors::desktop_descriptor),
                );
                tools
            }
        }
    }

    fn resolve(self, name: &str) -> Option<ResolvedTool> {
        match self {
            Self::Core => CoreTool::from_name(name).map(ResolvedTool::Core),
            Self::Desktop => DesktopTool::from_name(name).map(ResolvedTool::Desktop),
            Self::CoreThenDesktop => CoreTool::from_name(name)
                .map(ResolvedTool::Core)
                .or_else(|| DesktopTool::from_name(name).map(ResolvedTool::Desktop)),
        }
    }
}

/// A tool name resolved against a surface's tool set.
pub(crate) enum ResolvedTool {
    Core(CoreTool),
    Desktop(DesktopTool),
}

/// Endpoint URLs of one surface on a bound listener.
pub(crate) struct SurfaceEndpoint {
    pub(crate) url: String,
    pub(crate) metadata_url: String,
}

pub(crate) static PROFILES: [SurfaceProfile; 3] = [
    SurfaceProfile {
        surface: Surface::Core,
        server_name: "ComGu Core",
        resource_name: "ComGu Core",
        instructions: CORE_INSTRUCTIONS,
        route_prefix: "/mcp/core/",
        placement: DesktopPlacement::Disabled,
        tool_set: ToolSet::Core,
    },
    SurfaceProfile {
        surface: Surface::Desktop,
        server_name: "ComGu Desktop",
        resource_name: "ComGu Desktop",
        instructions: CORE_INSTRUCTIONS,
        route_prefix: "/mcp/desktop/",
        placement: DesktopPlacement::Disabled,
        tool_set: ToolSet::Desktop,
    },
    SurfaceProfile {
        surface: Surface::Gemini,
        server_name: "ComGu Gemini",
        resource_name: "ComGu Gemini",
        instructions: GEMINI_INSTRUCTIONS,
        route_prefix: "/mcp/gemini/",
        placement: DesktopPlacement::Disabled,
        tool_set: ToolSet::CoreThenDesktop,
    },
];

impl SurfaceProfile {
    pub(crate) const fn of(surface: Surface) -> &'static Self {
        &PROFILES[surface.index()]
    }

    pub(crate) const fn cache_surface(&self) -> Surface {
        self.surface
    }

    pub(crate) const fn placement(&self, desktop_backend_wired: bool) -> DesktopPlacement {
        match (self.surface, desktop_backend_wired) {
            // The separate, credential-admitted Desktop route and the Gemini
            // combined surface expose Desktop tools only for an explicitly
            // installed host backend. Their discovery cache must still
            // intersect the live owner Desktop capability grants.
            (Surface::Desktop | Surface::Gemini, true) => DesktopPlacement::SeparateSurface,
            _ => self.placement,
        }
    }

    pub(crate) const fn resource_name(&self) -> &'static str {
        self.resource_name
    }

    pub(crate) const fn instructions(&self) -> &'static str {
        self.instructions
    }

    pub(crate) fn server_info(&self, version: &str) -> Value {
        json!({ "name": self.server_name, "version": version })
    }

    pub(crate) const fn surface_name(&self) -> &'static str {
        match self.surface {
            Surface::Core => "core",
            Surface::Desktop => "desktop",
            Surface::Gemini => "gemini",
        }
    }

    /// Project the real exposure snapshot and live capabilities into the
    /// per-surface tool state reported over local control.
    pub(crate) fn project(
        &self,
        snapshot: ExposureSnapshot,
        capabilities: EffectiveCapabilities,
    ) -> SurfaceStateProjection {
        let live = LiveContext { capabilities };
        let core_tool = |tool: CoreTool| SurfaceToolState {
            name: tool.name(),
            live: assess_live(snapshot, tool, live) == Prerequisite::NeedsDispatchAuthorization,
        };
        let desktop_tool = |tool: DesktopTool| SurfaceToolState {
            name: tool.name(),
            live: assess_desktop_live(snapshot, tool, live)
                == Prerequisite::NeedsDispatchAuthorization,
        };
        let tools = match self.tool_set {
            ToolSet::Core => exposed_tools(snapshot).into_iter().map(core_tool).collect(),
            ToolSet::Desktop => exposed_desktop_tools(snapshot)
                .into_iter()
                .map(desktop_tool)
                .collect(),
            ToolSet::CoreThenDesktop => {
                let mut tools: Vec<SurfaceToolState> =
                    exposed_tools(snapshot).into_iter().map(core_tool).collect();
                tools.extend(
                    exposed_desktop_tools(snapshot)
                        .into_iter()
                        .map(desktop_tool),
                );
                tools
            }
        };
        SurfaceStateProjection {
            capabilities,
            surface: self.surface_name(),
            server_name: self.server_name,
            tools,
        }
    }

    pub(crate) fn route_path(&self, token: &str) -> String {
        format!("{}{token}", self.route_prefix)
    }

    pub(crate) fn endpoint(&self, base: &str, route_path: &str) -> SurfaceEndpoint {
        SurfaceEndpoint {
            url: format!("{base}{route_path}"),
            metadata_url: format!("{base}{PROTECTED_RESOURCE_PREFIX}{route_path}"),
        }
    }

    pub(crate) fn descriptors(&self, snapshot: ExposureSnapshot) -> Vec<Value> {
        self.tool_set.descriptors(snapshot)
    }

    pub(crate) fn resolve(&self, name: &str) -> Option<ResolvedTool> {
        self.tool_set.resolve(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_rows_follow_surface_order_and_own_distinct_identities() {
        assert_eq!(PROFILES.len(), 3);
        for (index, surface) in [Surface::Core, Surface::Desktop, Surface::Gemini]
            .into_iter()
            .enumerate()
        {
            assert_eq!(surface.index(), index);
            assert_eq!(PROFILES[index].cache_surface(), surface);
            assert_eq!(
                SurfaceProfile::of(surface).server_info("v1")["version"],
                "v1"
            );
        }
        let core = SurfaceProfile::of(Surface::Core);
        let desktop = SurfaceProfile::of(Surface::Desktop);
        let gemini = SurfaceProfile::of(Surface::Gemini);
        assert_eq!(core.server_info("v")["name"], "ComGu Core");
        assert_eq!(desktop.server_info("v")["name"], "ComGu Desktop");
        assert_eq!(gemini.server_info("v")["name"], "ComGu Gemini");
        assert_eq!(core.resource_name(), "ComGu Core");
        assert_eq!(desktop.resource_name(), "ComGu Desktop");
        assert_eq!(gemini.resource_name(), "ComGu Gemini");
        assert_eq!(core.instructions(), desktop.instructions());
        assert_ne!(core.instructions(), gemini.instructions());
        assert_eq!(core.route_path("T"), "/mcp/core/T");
        assert_eq!(desktop.route_path("T"), "/mcp/desktop/T");
        assert_eq!(gemini.route_path("T"), "/mcp/gemini/T");
    }
}
