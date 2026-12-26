//! Trusted installer-owned OpenAI provider resolution. No downloads or provider calls.
use crate::settings::{Settings, is_contained, normalize_canonical};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};

const INVALID: &str = "openai packaged helper verification failed; repair the ComGu installation";
const OVERLAP: &str =
    "openai helper overlaps an approved workspace; disable or reconfigure the provider";
const PINS: &str = include_str!("../../../../scripts/rewrite/openai-provider-v0012.json");

fn pin_target() -> Option<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-amd64")
    } else if cfg!(all(windows, target_arch = "x86_64")) {
        Some("windows-amd64")
    } else {
        None
    }
}

fn client_name() -> &'static str {
    if cfg!(windows) {
        "tunnel-client.exe"
    } else {
        "tunnel-client"
    }
}

fn same(left: &Path, right: &Path) -> bool {
    is_contained(left, right) && is_contained(right, left)
}

fn normalized(path: &Path) -> Result<PathBuf, &'static str> {
    normalize_canonical(fs::canonicalize(path).map_err(|_| INVALID)?).map_err(|_| INVALID)
}

fn package_location(exe: &Path) -> Option<(PathBuf, bool)> {
    pin_target()?;
    if cfg!(windows) {
        let parent = exe.parent()?;
        if !same(
            parent.file_name()?.as_ref(),
            Path::new("ComGu5NativeProgram"),
        ) || !same(exe.file_name()?.as_ref(), Path::new("ComGu5Desktop.exe"))
        {
            return None;
        }
        return Some((parent.join("provider").join(client_name()), true));
    }
    Some((
        PathBuf::from("/usr/lib/comgu5/provider").join(client_name()),
        exe == Path::new("/usr/bin/comgu5-desktop"),
    ))
}

pub(crate) fn is_packaged_path(path: &Path) -> bool {
    if pin_target().is_none() {
        return false;
    }
    if cfg!(windows) {
        // A headless Core may be a different executable. A retained install-
        // layout path still never falls through to the unpinned custom path.
        path.ends_with(Path::new("ComGu5NativeProgram/provider/tunnel-client.exe"))
            || path.parent().and_then(Path::parent).is_some_and(|p| {
                p.file_name()
                    .is_some_and(|leaf| same(leaf.as_ref(), Path::new("ComGu5NativeProgram")))
                    && same(path, &p.join("provider").join(client_name()))
            })
    } else {
        same(
            path,
            &Path::new("/usr/lib/comgu5/provider").join(client_name()),
        )
    }
}

/// Choose the bundled helper on a fresh installed desktop. A damaged installed
/// bundle refuses, not a silent PATH fallback. Explicit custom configurations
/// go through the native picker again; never silently substitute their target.
pub fn installed_openai_setup_helper(saved: Option<&str>) -> Result<Option<PathBuf>, &'static str> {
    if saved.is_some_and(|path| !is_packaged_path(Path::new(path))) {
        return Ok(None);
    }
    let exe = std::env::current_exe().map_err(|_| INVALID)?;
    let Some((path, required)) = package_location(&normalized(&exe)?) else {
        return Ok(None);
    };
    if !required
        && matches!(fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(None);
    }
    package_lease(&path)?;
    Ok(Some(path))
}

fn overlaps(root: &Path, program: &Path) -> bool {
    is_contained(root, program)
        || (is_packaged_path(program)
            && program.parent().is_some_and(|dir| is_contained(dir, root)))
}

pub(crate) fn validate_scope(settings: &Settings, program: &Path) -> Result<(), &'static str> {
    let canonical = normalized(program).map_err(|_| {
        if is_packaged_path(program) {
            INVALID
        } else {
            "openai tunnel client could not start"
        }
    })?;
    if !same(program, &canonical) {
        return Err("openai helper path changed; disable or reconfigure the provider");
    }
    if settings
        .approved_roots
        .iter()
        .any(|r| overlaps(&r.path, &canonical))
    {
        return Err(OVERLAP);
    }
    Ok(())
}

pub(crate) fn scope_admits(settings: &Settings, program: &Path) -> bool {
    validate_scope(settings, program).is_ok()
}

/// The immutable startup roots also include trusted headless programmatic
/// roots. Disk roots and the saved provider authorization are fresh reads,
/// not snapshots; a disabled or replaced credential cannot authorize a later
/// supervised spawn. Explicit programmatic fixture providers have no saved
/// owner credential to compare, but they do not bypass the folder exclusions.
pub(crate) struct LaunchScope {
    pub(crate) profile: PathBuf,
    runtime_roots: std::sync::Arc<Vec<PathBuf>>,
    saved: Option<std::sync::Arc<crate::settings::OpenAiTunnelSettings>>,
}

impl LaunchScope {
    pub(crate) fn new(
        profile: &Path,
        runtime_roots: std::sync::Arc<Vec<PathBuf>>,
        saved: Option<std::sync::Arc<crate::settings::OpenAiTunnelSettings>>,
    ) -> Self {
        Self {
            profile: profile.to_owned(),
            runtime_roots,
            saved,
        }
    }

    pub(crate) fn immediately_before_spawn(
        &self,
        program: &Path,
        cancelled: impl FnOnce() -> bool,
    ) -> Result<(), &'static str> {
        let settings = Settings::load(&self.profile)
            .map_err(|_| "openai helper workspace scope unavailable")?;
        validate_scope(&settings, program)?;
        if self
            .runtime_roots
            .iter()
            .any(|root| normalized(root).map_or(true, |r| overlaps(&r, program)))
        {
            return Err(OVERLAP);
        }
        if let Some(old) = &self.saved
            && (!settings.connections.openai_tunnel
                || &settings.connection_settings.openai_tunnel != old.as_ref())
        {
            return Err("openai saved authorization changed");
        }
        if cancelled() {
            return Err("openai tunnel reconnect cancelled");
        }
        Ok(())
    }
}

// For the installed bundle, hold all members until the child is stopped.
// Windows sharing excludes writes/deletes of held files and replacement of
// held directories. Linux admits only the fixed root-owned anchor chain.
pub(crate) struct ProviderLease {
    _handles: Vec<File>,
}

#[cfg(windows)]
fn win_handle(path: &Path, directory: bool) -> Result<File, &'static str> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let mut options = OpenOptions::new();
    options
        .read(true)
        .share_mode(if directory { 3 } else { 1 })
        .custom_flags(0x0020_0000 | if directory { 0x0200_0000 } else { 0 });
    let handle = options.open(path).map_err(|_| INVALID)?;
    let meta = handle.metadata().map_err(|_| INVALID)?;
    if meta.file_attributes() & 0x400 != 0
        || if directory {
            !meta.is_dir()
        } else {
            !meta.is_file()
        }
    {
        return Err(INVALID);
    }
    Ok(handle)
}

fn package_lease(program: &Path) -> Result<ProviderLease, &'static str> {
    let target = pin_target().ok_or(INVALID)?;
    if !is_packaged_path(program) || !same(program, &normalized(program)?) {
        return Err(INVALID);
    }
    let dir = program.parent().ok_or(INVALID)?;
    let mut handles = Vec::new();
    #[cfg(windows)]
    {
        // Lock top-down: briefly holding only the final directory is not an
        // identity guarantee when an ancestor may be renamed/replaced.
        let mut ancestors: Vec<_> = dir.ancestors().collect();
        ancestors.reverse();
        for ancestor in ancestors {
            if ancestor.parent().is_some() {
                handles.push(win_handle(ancestor, true)?);
            }
        }
    }
    #[cfg(unix)]
    for ancestor in dir.ancestors() {
        use std::os::unix::fs::MetadataExt;
        let m = fs::symlink_metadata(ancestor).map_err(|_| INVALID)?;
        if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 {
            return Err(INVALID);
        }
    }
    let pins: serde_json::Value = serde_json::from_str(PINS).map_err(|_| INVALID)?;
    let members = pins["targets"][target]["payloads"]
        .as_object()
        .ok_or(INVALID)?;
    let mut actual = fs::read_dir(dir).map_err(|_| INVALID)?;
    if !actual.all(|e| {
        e.ok()
            .and_then(|entry| entry.file_name().into_string().ok())
            .is_some_and(|name| members.contains_key(&name))
    }) {
        return Err(INVALID);
    }
    for (name, pin) in members {
        let path = dir.join(name);
        #[cfg(windows)]
        let mut file = win_handle(&path, false)?;
        #[cfg(not(windows))]
        let mut file = OpenOptions::new()
            .read(true)
            .open(&path)
            .map_err(|_| INVALID)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let m = fs::symlink_metadata(&path).map_err(|_| INVALID)?;
            let h = file.metadata().map_err(|_| INVALID)?;
            let expected_mode = if name == "tunnel-client" || name == "cloudflared" {
                0o755
            } else {
                0o644
            };
            if !m.is_file()
                || h.uid() != 0
                || h.nlink() != 1
                || h.mode() & 0o7777 != expected_mode
                || (h.dev(), h.ino()) != (m.dev(), m.ino())
            {
                return Err(INVALID);
            }
        }
        let size = pin["bytes"].as_u64().ok_or(INVALID)?;
        if size > 128 * 1024 * 1024 || file.metadata().map_err(|_| INVALID)?.len() != size {
            return Err(INVALID);
        }
        verify_bytes(&mut file, size, pin["sha256"].as_str().ok_or(INVALID)?)?;
        handles.push(file);
    }
    if !same(program, &normalized(program)?) {
        return Err(INVALID);
    }
    Ok(ProviderLease { _handles: handles })
}

fn verify_bytes(source: &mut impl Read, size: u64, hash: &str) -> Result<(), &'static str> {
    let mut input = source.take(size + 1);
    let mut digest = Sha256::new();
    let mut count = 0;
    let mut buf = [0_u8; 32768];
    loop {
        let n = input.read(&mut buf).map_err(|_| INVALID)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        digest.update(&buf[..n]);
    }
    let mut encoded = [0_u8; 64];
    let hex = b"0123456789abcdef";
    for (&byte, pair) in digest.finalize().iter().zip(encoded.chunks_exact_mut(2)) {
        pair[0] = hex[(byte >> 4) as usize];
        pair[1] = hex[(byte & 0x0f) as usize];
    }
    if count != size || encoded.as_slice() != hash.as_bytes() {
        return Err(INVALID);
    }
    Ok(())
}

pub(crate) fn for_launch(profile: &Path, program: &Path) -> Result<ProviderLease, &'static str> {
    // Re-read approval on every initial and supervised launch. Never trust a
    // saved pathname merely because it was outside the roots at setup time.
    let settings =
        Settings::load(profile).map_err(|_| "openai helper workspace scope unavailable")?;
    validate_scope(&settings, program)?;
    if is_packaged_path(program) {
        return package_lease(program);
    }
    let meta = fs::symlink_metadata(program).map_err(|_| INVALID)?;
    if !meta.is_file() {
        return Err(INVALID);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o122 != 0o100
        {
            return Err("openai custom helper owner or mode refused");
        }
    }
    #[cfg(windows)]
    return Ok(ProviderLease {
        _handles: vec![win_handle(program, false)?],
    });
    #[cfg(not(windows))]
    Ok(ProviderLease {
        _handles: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_sha_and_extent_required() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_bytes(&mut &b"abc"[..], 3, expected).is_ok());
        assert!(verify_bytes(&mut &b"abcx"[..], 3, expected).is_err());
        assert!(verify_bytes(&mut &b"abd"[..], 3, expected).is_err());
    }

    #[test]
    fn compiled_pins_have_four_roles_and_distinct_platform_clients() {
        let obj: serde_json::Value = serde_json::from_str(PINS).unwrap();
        assert_eq!(
            obj["targets"]["linux-amd64"]["payloads"]
                .as_object()
                .unwrap()
                .len(),
            4
        );
        assert_eq!(
            obj["targets"]["windows-amd64"]["payloads"]
                .as_object()
                .unwrap()
                .len(),
            4
        );
        assert_ne!(
            obj["targets"]["windows-amd64"]["payloads"]["tunnel-client.exe"]["sha256"],
            obj["targets"]["linux-amd64"]["payloads"]["tunnel-client"]["sha256"]
        );
    }
}
