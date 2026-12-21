//! Pure model of v4.1.7 Core/Desktop name registration and one coarse
//! permission prerequisite. Neither a cached name nor a satisfied prerequisite
//! conveys authorization. No frontend, schema publication, listeners or tools.
#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Surface {
    Core,
    Desktop,
}

/// Derived once for a listener by the owning service, never by a caller
/// presenting a request. Shared private Linux mode requires a verified
/// supported local driver and prior explicit configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopPlacement {
    Disabled,
    SeparateSurface,
    ExplicitPrivateLinuxCore,
}

/// The owning service has already applied the real profile/read-only,
/// platform, and configuration policy. These booleans are exemplary trusted
/// inputs; this crate is deliberately not a permission-policy engine.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EffectiveCapabilities {
    pub browse: bool,
    pub search: bool,
    pub read: bool,
    pub metadata: bool,
    pub create: bool,
    pub edit: bool,
    pub move_file: bool,
    pub delete_file: bool,
    pub command: bool,
    pub screen: bool,
    pub control: bool,
    pub clipboard_read: bool,
    pub clipboard_write: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Tool {
    Read,
    ViewImage,
    Find,
    ApplyPatch,
    ExecCommand,
    WriteStdin,
    Observe,
    Computer,
}

/// Pinned build/registration order, not alphabetical order. If the explicitly
/// configured private Linux Core includes Desktop, Core names precede Desktop.
const ORDER: [Tool; 8] = [
    Tool::Read,
    Tool::ViewImage,
    Tool::Find,
    Tool::ApplyPatch,
    Tool::ExecCommand,
    Tool::WriteStdin,
    Tool::Observe,
    Tool::Computer,
];

impl Tool {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ViewImage => "view_image",
            Self::Find => "find",
            Self::ApplyPatch => "apply_patch",
            Self::ExecCommand => "exec_command",
            Self::WriteStdin => "write_stdin",
            Self::Observe => "observe",
            Self::Computer => "computer",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        ORDER.into_iter().find(|tool| tool.name() == name)
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }

    const fn coarse_prerequisite(self, current: EffectiveCapabilities) -> bool {
        match self {
            Self::Read => current.read || current.browse || current.metadata,
            Self::ViewImage => current.read,
            Self::Find => current.search,
            Self::ApplyPatch => {
                current.create || current.edit || current.move_file || current.delete_file
            }
            Self::ExecCommand | Self::WriteStdin => current.command,
            Self::Observe => current.screen,
            Self::Computer => current.control || current.clipboard_read || current.clipboard_write,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct SurfaceMemory {
    built: bool,
    exposed: u8,
}

/// Request-local view for constructing one handler. Do not reuse it across
/// listeners or infer that action arguments, root or caller are permitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExposureSnapshot {
    bits: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Prerequisite {
    NotRegistered,
    DisabledByLiveCapability,
    NeedsDispatchAuthorization,
}

impl ExposureSnapshot {
    pub fn tools(self) -> impl Iterator<Item = Tool> {
        ORDER
            .into_iter()
            .filter(move |tool| self.bits & tool.bit() != 0)
    }

    #[must_use]
    pub fn assess_live(self, tool: Tool, current: EffectiveCapabilities) -> Prerequisite {
        if self.bits & tool.bit() == 0 {
            Prerequisite::NotRegistered
        } else if !tool.coarse_prerequisite(current) {
            Prerequisite::DisabledByLiveCapability
        } else {
            Prerequisite::NeedsDispatchAuthorization
        }
    }
}

/// Own one instance per listener. It is neither global nor persistent. Make
/// a new instance on a fresh listener; never attach an older snapshot to it.
#[derive(Debug)]
pub struct ExposureCache {
    placement: DesktopPlacement,
    core: SurfaceMemory,
    desktop: SurfaceMemory,
}

impl ExposureCache {
    #[must_use]
    pub fn new(placement: DesktopPlacement) -> Self {
        Self {
            placement,
            core: SurfaceMemory::default(),
            desktop: SurfaceMemory::default(),
        }
    }

    /// Call when the trusted transport actually constructs this surface's
    /// server for an admitted MCP request, not merely on tools/list. In v4 an
    /// initialize may freeze the Core find decision before the first list.
    /// Bare routing, metadata discovery, configuration updates, and unadmitted
    /// requests must not call this. Later builds can widen exposure but never
    /// reselect find; holding a name across revocation gives no authority.
    pub fn build_for_request(
        &mut self,
        surface: Surface,
        current: EffectiveCapabilities,
    ) -> ExposureSnapshot {
        let memory = match surface {
            Surface::Core => &mut self.core,
            Surface::Desktop => &mut self.desktop,
        };
        if !memory.built {
            memory.built = true;
            if surface == Surface::Core && current.search && !current.command {
                memory.exposed |= Tool::Find.bit();
            }
        }
        if surface == Surface::Core {
            for tool in [
                Tool::Read,
                Tool::ViewImage,
                Tool::ApplyPatch,
                Tool::ExecCommand,
                Tool::WriteStdin,
            ] {
                if tool.coarse_prerequisite(current) {
                    memory.exposed |= tool.bit();
                }
            }
        }
        if matches!(
            (self.placement, surface),
            (DesktopPlacement::SeparateSurface, Surface::Desktop)
                | (DesktopPlacement::ExplicitPrivateLinuxCore, Surface::Core)
        ) {
            for tool in [Tool::Observe, Tool::Computer] {
                if tool.coarse_prerequisite(current) {
                    memory.exposed |= tool.bit();
                }
            }
        }
        ExposureSnapshot {
            bits: memory.exposed,
        }
    }
}
