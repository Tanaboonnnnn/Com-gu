//! Pure model of v4.1.7 Core/Desktop name registration and one coarse
//! permission prerequisite. Neither a cached name nor a satisfied prerequisite
//! conveys authorization. No frontend, schema publication, listeners or tools.
#![forbid(unsafe_code)]

/// Shared surface identity: route admission and the discovery cache name the
/// same Core, Desktop and Gemini combined surfaces with one enum.
pub use comgu_core_mcp_admission::Surface;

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
impl EffectiveCapabilities {
    #[must_use]
    pub fn intersection(self, other: Self) -> Self {
        Self {
            browse: self.browse && other.browse,
            search: self.search && other.search,
            read: self.read && other.read,
            metadata: self.metadata && other.metadata,
            create: self.create && other.create,
            edit: self.edit && other.edit,
            move_file: self.move_file && other.move_file,
            delete_file: self.delete_file && other.delete_file,
            command: self.command && other.command,
            screen: self.screen && other.screen,
            control: self.control && other.control,
            clipboard_read: self.clipboard_read && other.clipboard_read,
            clipboard_write: self.clipboard_write && other.clipboard_write,
        }
    }
}

/// Whole-feature switches that expose Core tools independently of the
/// capability checkboxes. The owning service supplies the effective values
/// after runtime-profile policy; this crate only remembers the cumulative
/// union for one listener.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CoreFeatures {
    pub session: bool,
    pub agents: bool,
}

/// Feature-gated Core tools. They follow the same monotonic exposure rule as
/// capability tools: once exposed for a listener they stay listed, while the
/// live handler refuses with a feature-disabled result when switched off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum FeatureTool {
    Session,
    Agents,
}

impl FeatureTool {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Agents => "agents",
        }
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }

    const fn live(self, features: CoreFeatures) -> bool {
        match self {
            Self::Session => features.session,
            Self::Agents => features.agents,
        }
    }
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
    features: u8,
}

/// Request-local view for constructing one handler. Do not reuse it across
/// listeners or infer that action arguments, root or caller are permitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExposureSnapshot {
    bits: u8,
    features: u8,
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

    pub fn feature_tools(self) -> impl Iterator<Item = FeatureTool> {
        [FeatureTool::Session, FeatureTool::Agents]
            .into_iter()
            .filter(move |tool| self.features & tool.bit() != 0)
    }

    #[must_use]
    pub fn assess_feature_live(self, tool: FeatureTool, live: CoreFeatures) -> Prerequisite {
        if self.features & tool.bit() == 0 {
            Prerequisite::NotRegistered
        } else if !tool.live(live) {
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
    gemini: SurfaceMemory,
}

impl ExposureCache {
    #[must_use]
    pub fn new(placement: DesktopPlacement) -> Self {
        Self {
            placement,
            core: SurfaceMemory::default(),
            desktop: SurfaceMemory::default(),
            gemini: SurfaceMemory::default(),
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
        self.build_for_request_with_features(surface, current, CoreFeatures::default())
    }

    /// Whether an admitted request has built this surface in this listener lifetime.
    #[must_use]
    pub fn request_seen(&self, surface: Surface) -> bool {
        match surface {
            Surface::Core => self.core.built,
            Surface::Desktop => self.desktop.built,
            Surface::Gemini => self.gemini.built,
        }
    }

    /// Current exposure snapshot for one surface without mutating the cache.
    /// A surface that has not built exposure yet reports an empty snapshot;
    /// reading state never widens exposure.
    #[must_use]
    pub fn snapshot(&self, surface: Surface) -> ExposureSnapshot {
        let memory = match surface {
            Surface::Core => &self.core,
            Surface::Desktop => &self.desktop,
            Surface::Gemini => &self.gemini,
        };
        ExposureSnapshot {
            bits: memory.exposed,
            features: memory.features,
        }
    }

    /// Same monotonic construction as `build_for_request`, plus the Core-only
    /// feature switches. A Desktop or Gemini request never latches or widens
    /// them.
    ///
    /// The Gemini combined surface exposes the Core capability tools under the
    /// Core rules (including the first-build `find` latch) and the Desktop
    /// tools under the Desktop placement rules, in its own memory. A
    /// `DesktopPlacement::Disabled` listener exposes no Desktop tools on any
    /// surface.
    pub fn build_for_request_with_features(
        &mut self,
        surface: Surface,
        current: EffectiveCapabilities,
        features: CoreFeatures,
    ) -> ExposureSnapshot {
        let memory = match surface {
            Surface::Core => &mut self.core,
            Surface::Desktop => &mut self.desktop,
            Surface::Gemini => &mut self.gemini,
        };
        let core_like = matches!(surface, Surface::Core | Surface::Gemini);
        if !memory.built {
            memory.built = true;
            if core_like && current.search && !current.command {
                memory.exposed |= Tool::Find.bit();
            }
        }
        if core_like {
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
                | (
                    DesktopPlacement::SeparateSurface | DesktopPlacement::ExplicitPrivateLinuxCore,
                    Surface::Gemini
                )
        ) {
            for tool in [Tool::Observe, Tool::Computer] {
                if tool.coarse_prerequisite(current) {
                    memory.exposed |= tool.bit();
                }
            }
        }
        if surface == Surface::Core {
            if features.session {
                memory.features |= FeatureTool::Session.bit();
            }
            if features.agents {
                memory.features |= FeatureTool::Agents.bit();
            }
        }
        ExposureSnapshot {
            bits: memory.exposed,
            features: memory.features,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_reads_current_exposure_without_widening_it() {
        let all_on = EffectiveCapabilities {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            create: true,
            edit: true,
            move_file: true,
            delete_file: true,
            command: true,
            screen: true,
            control: true,
            clipboard_read: true,
            clipboard_write: true,
        };
        let mut cache = ExposureCache::new(DesktopPlacement::SeparateSurface);
        assert_eq!(cache.snapshot(Surface::Core).tools().count(), 0);
        assert_eq!(cache.snapshot(Surface::Desktop).tools().count(), 0);
        assert_eq!(cache.snapshot(Surface::Gemini).tools().count(), 0);

        assert!(!cache.request_seen(Surface::Core));
        let built = cache.build_for_request(Surface::Core, all_on);
        assert!(cache.request_seen(Surface::Core));
        assert!(!cache.request_seen(Surface::Desktop));
        assert!(!cache.request_seen(Surface::Gemini));
        assert_eq!(cache.snapshot(Surface::Core), built);
        assert_eq!(cache.snapshot(Surface::Desktop).tools().count(), 0);
        assert_eq!(cache.snapshot(Surface::Gemini).tools().count(), 0);

        let gemini = cache.build_for_request(Surface::Gemini, all_on);
        assert_eq!(cache.snapshot(Surface::Gemini), gemini);
        assert!(gemini.tools().any(|tool| tool == Tool::Observe));
        assert!(gemini.tools().any(|tool| tool == Tool::Computer));
    }
}
