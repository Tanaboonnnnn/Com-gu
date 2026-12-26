//! Local, owner-selected OS preferences for the fixed installed v5 desktop.
//! No renderer path, command, shell, legacy name, or remote/MCP action is accepted.
//! The desktop must explicitly obtain owner intent before calling write().
#![deny(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Preference {
    Autostart,
    CloseToTray,
    ThaiLocale,
    LightTheme,
    CheckAtStartup,
}

// Serialize mutations by this application. The user's own principal and the
// OS remain able to edit their startup/preference entries independently.
static PREFERENCES: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn installed() -> bool {
    os::installed()
}

pub(crate) fn read(pref: Preference) -> Result<bool, ()> {
    let _guard = PREFERENCES.lock().map_err(|_| ())?;
    os::read(pref)
}

pub(crate) fn write(pref: Preference, enabled: bool) -> Result<(), ()> {
    let _guard = PREFERENCES.lock().map_err(|_| ())?;
    os::write(pref, enabled)
}

#[cfg(target_os = "linux")]
mod os {
    use super::Preference;
    use rustix::{
        fd::OwnedFd,
        fs::{
            AtFlags, FileType, Mode, OFlags, RenameFlags, Stat, fstat, fsync, mkdirat, open,
            openat, renameat_with, statat, unlinkat,
        },
        io::Errno,
        process::geteuid,
    };
    use std::{
        ffi::OsString,
        fs::File,
        io::{Read, Write},
        os::unix::fs::MetadataExt,
        path::{Component, Path, PathBuf},
    };

    const EXECUTABLE: &str = "/usr/bin/comgu5-desktop";
    const AUTOSTART: &[u8] =
        b"[Desktop Entry]\nType=Application\nName=ComGu 5\nExec=/usr/bin/comgu5-desktop\nTerminal=false\n";
    const TRAY: &[u8] = b"enabled\n";

    #[derive(Clone, Copy)]
    struct Entry {
        directory: &'static str,
        name: &'static str,
        staging: &'static str,
        bytes: &'static [u8],
    }

    fn entry(pref: Preference) -> Entry {
        match pref {
            Preference::Autostart => Entry {
                directory: "autostart",
                name: "comgu5.desktop",
                staging: ".comgu5.desktop.stage",
                bytes: AUTOSTART,
            },
            Preference::CloseToTray => Entry {
                directory: "comgu5",
                name: "close-to-tray",
                staging: ".close-to-tray.stage",
                bytes: TRAY,
            },
            Preference::ThaiLocale => Entry {
                directory: "comgu5",
                name: "locale-th",
                staging: ".locale-th.stage",
                bytes: b"th\n",
            },
            Preference::LightTheme => Entry {
                directory: "comgu5",
                name: "theme-light",
                staging: ".theme-light.stage",
                bytes: b"light\n",
            },
            Preference::CheckAtStartup => Entry {
                directory: "comgu5",
                name: "check-updates-on-startup",
                staging: ".check-updates-on-startup.stage",
                bytes: b"metadata-only\n",
            },
        }
    }

    const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    fn uid() -> u32 {
        geteuid().as_raw()
    }

    // The path is sourced exclusively from OS account configuration, never
    // from the renderer. Refuse relative XDG values instead of resolving CWD.
    fn absolute_components(path: &Path) -> Result<Vec<OsString>, ()> {
        let mut components = path.components();
        if components.next() != Some(Component::RootDir) {
            return Err(());
        }
        let parts = components
            .map(|part| match part {
                Component::Normal(name) => Ok(name.to_owned()),
                _ => Err(()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Path::components can normalize away redundant separators and ".";
        // require exact normal lexical spelling before any writable resolution.
        let mut canonical = PathBuf::from("/");
        canonical.extend(parts.iter());
        if path.as_os_str() != canonical.as_os_str() || parts.is_empty() {
            return Err(());
        }
        Ok(parts)
    }

    fn trusted_directory(stat: &Stat, owner: Option<u32>) -> bool {
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory
            && stat.st_mode & 0o022 == 0
            && stat.st_ino != 0
            && match owner {
                Some(owner) => stat.st_uid == owner,
                None => stat.st_uid == 0 || stat.st_uid == uid(),
            }
    }

    // Use the already held directory for every child lookup; no symlink
    // follows. Only the final named directory may be created on explicit
    // enable, and existing dirs must qualify without changing their mode.
    fn child_directory(
        parent: &OwnedFd,
        name: &std::ffi::OsStr,
        owner: Option<u32>,
        create: bool,
    ) -> Result<Option<OwnedFd>, ()> {
        let fd = match openat(parent, name, DIRECTORY_FLAGS, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::NOENT) if create => {
                match mkdirat(parent, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                    Ok(()) => fsync(parent).map_err(|_| ())?,
                    Err(Errno::EXIST) => {} // no adoption without full qualification
                    Err(_) => return Err(()),
                }
                openat(parent, name, DIRECTORY_FLAGS, Mode::empty()).map_err(|_| ())?
            }
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(()),
        };
        if !trusted_directory(&fstat(&fd).map_err(|_| ())?, owner) {
            return Err(());
        }
        Ok(Some(fd))
    }

    struct HeldDirectory {
        chain: Vec<OwnedFd>,
        names: Vec<(OsString, Option<u32>)>,
    }
    impl HeldDirectory {
        fn leaf(&self) -> Result<&OwnedFd, ()> {
            self.chain.last().ok_or(())
        }

        fn verify(&self) -> Result<(), ()> {
            // All ancestors remain held. Recheck that the original named
            // chain still points to these ordinary directory identities.
            if !trusted_directory(&fstat(&self.chain[0]).map_err(|_| ())?, Some(0)) {
                return Err(());
            }
            for (index, (name, owner)) in self.names.iter().enumerate() {
                let held = fstat(&self.chain[index + 1]).map_err(|_| ())?;
                let current =
                    statat(&self.chain[index], name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| ())?;
                if !trusted_directory(&held, *owner)
                    || !trusted_directory(&current, *owner)
                    || held.st_uid != current.st_uid
                    || identity(&held) != identity(&current)
                {
                    return Err(());
                }
            }
            Ok(())
        }

        fn push(&mut self, name: OsString, owner: Option<u32>, fd: OwnedFd) {
            self.names.push((name, owner));
            self.chain.push(fd);
        }
    }

    fn held_directory(
        path: &Path,
        owner: u32,
        create_leaf: bool,
    ) -> Result<Option<HeldDirectory>, ()> {
        let parts = absolute_components(path)?;
        let root = open("/", DIRECTORY_FLAGS, Mode::empty()).map_err(|_| ())?;
        if !trusted_directory(&fstat(&root).map_err(|_| ())?, Some(0)) {
            return Err(());
        }
        let mut held = HeldDirectory {
            chain: vec![root],
            names: Vec::with_capacity(parts.len()),
        };
        for (index, name) in parts.iter().enumerate() {
            let last = index + 1 == parts.len();
            let Some(fd) = child_directory(
                held.leaf()?,
                name,
                (last || owner == 0).then_some(owner),
                create_leaf && last,
            )?
            else {
                // Missing intermediate directories read as absent, but are
                // never invented on enable (which only creates the final leaf).
                return if create_leaf && !last {
                    Err(())
                } else {
                    Ok(None)
                };
            };
            held.push(name.clone(), (last || owner == 0).then_some(owner), fd);
        }
        held.verify()?;
        Ok(Some(held))
    }

    pub(super) fn installed() -> bool {
        let check = || -> Result<(), ()> {
            if uid() == 0 || std::env::current_exe().map_err(|_| ())? != Path::new(EXECUTABLE) {
                return Err(());
            }
            let bin = held_directory(Path::new("/usr/bin"), 0, false)?.ok_or(())?;
            let executable = openat(
                bin.leaf()?,
                "comgu5-desktop",
                OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|_| ())?;
            let stat = fstat(&executable).map_err(|_| ())?;
            let running = std::fs::metadata("/proc/self/exe").map_err(|_| ())?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
                || stat.st_uid != 0
                || stat.st_mode & 0o022 != 0
                || stat.st_mode & 0o111 == 0
                || stat.st_mode & 0o6000 != 0
                || stat.st_nlink != 1
                || (stat.st_dev, stat.st_ino) != (running.dev(), running.ino())
            {
                return Err(());
            }
            bin.verify()?;
            Ok(())
        };
        check().is_ok()
    }

    fn config_home() -> Result<PathBuf, ()> {
        let path = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(value) if !value.is_empty() => PathBuf::from(value),
            _ => PathBuf::from(std::env::var_os("HOME").ok_or(())?).join(".config"),
        };
        absolute_components(&path)?;
        Ok(path)
    }

    fn preference_directory(e: Entry, create: bool) -> Result<Option<HeldDirectory>, ()> {
        let Some(mut base) = held_directory(&config_home()?, uid(), create)? else {
            return Ok(None);
        };
        base.verify()?;
        let Some(child) = child_directory(base.leaf()?, e.directory.as_ref(), Some(uid()), create)?
        else {
            return Ok(None);
        };
        base.push(e.directory.into(), Some(uid()), child);
        base.verify()?;
        Ok(Some(base))
    }

    fn regular(stat: &Stat) -> bool {
        FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
            && stat.st_uid == uid()
            && stat.st_mode & 0o7777 == 0o600
            && stat.st_nlink == 1
            && stat.st_ino != 0
    }

    fn identity(stat: &Stat) -> (u64, u64) {
        (stat.st_dev, stat.st_ino)
    }

    fn version(stat: &Stat) -> (u64, u64, i64, i64, u64) {
        (
            stat.st_dev,
            stat.st_ino,
            stat.st_size,
            stat.st_ctime,
            stat.st_ctime_nsec,
        )
    }

    fn named(dir: &OwnedFd, name: &str) -> Result<Option<Stat>, ()> {
        match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if regular(&stat) => Ok(Some(stat)),
            Err(Errno::NOENT) => Ok(None),
            _ => Err(()),
        }
    }

    // Require the exact regular file and exact fixed contents. Read at most
    // one byte beyond our known marker and compare the held object before/after.
    fn read_entry(dir: &OwnedFd, e: Entry) -> Result<Option<Stat>, ()> {
        let Some(named_before) = named(dir, e.name)? else {
            return Ok(None);
        };
        let fd = openat(
            dir,
            e.name,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| ())?;
        let before = fstat(&fd).map_err(|_| ())?;
        if !regular(&before)
            || version(&before) != version(&named_before)
            || before.st_size != e.bytes.len() as i64
        {
            return Err(());
        }
        let mut file = File::from(fd);
        let mut observed = Vec::with_capacity(e.bytes.len() + 1);
        Read::take(&mut file, e.bytes.len() as u64 + 1)
            .read_to_end(&mut observed)
            .map_err(|_| ())?;
        let after = fstat(&file).map_err(|_| ())?;
        if !regular(&after)
            || observed != e.bytes
            || version(&after) != version(&before)
            || named(dir, e.name)?.as_ref().map(version) != Some(version(&before))
        {
            return Err(());
        }
        Ok(Some(after))
    }

    // Publish the complete synced marker with a no-replace rename. No partial
    // desktop entry is visible under the startup name. Never reuse an unknown
    // stage, never overwrite a target, and clean only our exact stage object.
    fn create_entry(dir: &OwnedFd, e: Entry) -> Result<(), ()> {
        let fd = openat(
            dir,
            e.staging,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| ())?;
        let created = fstat(&fd).map_err(|_| ())?;
        let mut file = File::from(fd);
        let result = (|| {
            if !regular(&created) || created.st_size != 0 {
                return Err(());
            }
            file.write_all(e.bytes).map_err(|_| ())?;
            file.sync_all().map_err(|_| ())?;
            let ready = fstat(&file).map_err(|_| ())?;
            if !regular(&ready)
                || ready.st_size != e.bytes.len() as i64
                || named(dir, e.staging)?.as_ref().map(version) != Some(version(&ready))
            {
                return Err(());
            }
            renameat_with(dir, e.staging, dir, e.name, RenameFlags::NOREPLACE).map_err(|_| ())?;
            fsync(dir).map_err(|_| ())?;
            if read_entry(dir, e)?.as_ref().map(identity) != Some(identity(&ready)) {
                return Err(());
            }
            Ok(())
        })();
        if result.is_err()
            && named(dir, e.staging)
                .is_ok_and(|s| s.as_ref().map(identity) == Some(identity(&created)))
        {
            let _ = unlinkat(dir, e.staging, AtFlags::empty());
        }
        result
    }

    fn set_entry(dir: &OwnedFd, e: Entry, enabled: bool) -> Result<(), ()> {
        let before = read_entry(dir, e)?;
        match (before, enabled) {
            (None, false) | (Some(_), true) => Ok(()),
            (None, true) => create_entry(dir, e),
            (Some(stat), false) => {
                // Recheck exact bytes/version immediately before unlink. A
                // different same-user writer is not an OS-level CAS primitive.
                if read_entry(dir, e)?.as_ref().map(version) != Some(version(&stat)) {
                    return Err(());
                }
                unlinkat(dir, e.name, AtFlags::empty()).map_err(|_| ())?;
                fsync(dir).map_err(|_| ())?;
                if named(dir, e.name)?.is_some() {
                    return Err(());
                }
                Ok(())
            }
        }
    }

    pub(super) fn read(pref: Preference) -> Result<bool, ()> {
        if !installed() {
            return Err(());
        }
        let e = entry(pref);
        let Some(dir) = preference_directory(e, false)? else {
            return Ok(false);
        };
        dir.verify()?;
        let present = read_entry(dir.leaf()?, e)?.is_some();
        dir.verify()?;
        Ok(present)
    }

    pub(super) fn write(pref: Preference, enabled: bool) -> Result<(), ()> {
        if !installed() {
            return Err(());
        }
        let e = entry(pref);
        let Some(dir) = preference_directory(e, enabled)? else {
            return if enabled { Err(()) } else { Ok(()) };
        };
        dir.verify()?;
        set_entry(dir.leaf()?, e, enabled)?;
        dir.verify()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_closed_names_and_exact_fixed_exec() {
            let a = entry(Preference::Autostart);
            assert_eq!(a.name, "comgu5.desktop");
            assert_eq!(a.directory, "autostart");
            assert_eq!(a.bytes, AUTOSTART);
            assert_eq!(
                std::str::from_utf8(a.bytes)
                    .unwrap()
                    .lines()
                    .filter(|line| line.starts_with("Exec="))
                    .collect::<Vec<_>>(),
                ["Exec=/usr/bin/comgu5-desktop"]
            );
            assert_eq!(entry(Preference::CloseToTray).bytes, b"enabled\n");
            for bad in ["", "/", "relative", "/a/../b", "/a/./b", "/a//b", "/a/"] {
                assert!(absolute_components(Path::new(bad)).is_err(), "{bad}");
            }
        }

        // Isolated disposable fixture, never XDG_CONFIG_HOME, actual home or
        // startup folders. Test leaf admission with a trusted fixture handle.
        #[test]
        fn synthetic_marker_enable_disable_and_refuse_foreign() {
            let path = std::env::temp_dir()
                .join(format!("comgu-opaque-preferences-{}", std::process::id()));
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            struct Cleanup(PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = std::fs::remove_dir_all(&self.0);
                }
            }
            let _cleanup = Cleanup(path.clone());
            let dir = open(&path, DIRECTORY_FLAGS, Mode::empty()).unwrap();
            let e = entry(Preference::Autostart);
            assert!(read_entry(&dir, e).unwrap().is_none());
            assert!(set_entry(&dir, e, false).is_ok());
            assert!(set_entry(&dir, e, true).is_ok());
            assert!(read_entry(&dir, e).unwrap().is_some());
            assert!(set_entry(&dir, e, true).is_ok());
            assert!(set_entry(&dir, e, false).is_ok());
            assert!(read_entry(&dir, e).unwrap().is_none());
            let foreign = b"[Desktop Entry]\nExec=/not-comgu\n";
            let fd = openat(
                &dir,
                e.name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
                Mode::RUSR | Mode::WUSR,
            )
            .unwrap();
            File::from(fd).write_all(foreign).unwrap();
            assert!(set_entry(&dir, e, true).is_err());
            assert!(set_entry(&dir, e, false).is_err());
            assert_eq!(std::fs::read(path.join(e.name)).unwrap(), foreign);
            std::fs::remove_file(path.join(e.name)).unwrap();
            // A hardlink is never adopted even when the bytes look right.
            let other = path.join("foreign-owned-name");
            let fd = openat(
                &dir,
                "foreign-owned-name",
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
                Mode::RUSR | Mode::WUSR,
            )
            .unwrap();
            File::from(fd).write_all(e.bytes).unwrap();
            std::fs::hard_link(&other, path.join(e.name)).unwrap();
            assert!(set_entry(&dir, e, false).is_err());
            assert_eq!(std::fs::read(&other).unwrap(), e.bytes);
            std::fs::remove_file(path.join(e.name)).unwrap();
            // A preexisting stage cannot be overwritten or cleaned.
            let fd = openat(
                &dir,
                e.staging,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
                Mode::RUSR | Mode::WUSR,
            )
            .unwrap();
            File::from(fd).write_all(b"foreign stage").unwrap();
            assert!(set_entry(&dir, e, true).is_err());
            assert_eq!(
                std::fs::read(path.join(e.staging)).unwrap(),
                b"foreign stage"
            );
            assert!(read_entry(&dir, e).unwrap().is_none());
            std::os::unix::fs::symlink("missing", path.join(e.name)).unwrap();
            assert!(set_entry(&dir, e, true).is_err());
            assert!(set_entry(&dir, e, false).is_err());
            assert!(
                std::fs::symlink_metadata(path.join(e.name))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // Closed Win32 registry and installed-file identity operations only.
mod os {
    use super::Preference;
    use std::{
        fs::{File, OpenOptions},
        os::windows::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
        path::{Component, Path, PathBuf, Prefix},
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            GetFileInformationByHandle,
        },
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_CREATE_SUB_KEY, KEY_QUERY_VALUE, KEY_SET_VALUE,
            KEY_WOW64_64KEY, REG_CREATED_NEW_KEY, REG_DWORD, REG_OPTION_NON_VOLATILE,
            REG_OPTION_OPEN_LINK, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW,
            RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        },
    };

    const RUN_KEY: &[&str] = &["Software", "Microsoft", "Windows", "CurrentVersion", "Run"];
    const PREF_KEY: &[&str] = &["Software", "ComGu5Native", "DesktopPreferences"];
    const RUN_VALUE: &str = "ComGu5NativeDesktop";
    const TRAY_VALUE: &str = "CloseToTray";
    const MAX_VALUE_BYTES: usize = 8192;
    const MAX_RUN_UNITS: usize = 260;

    struct InstalledImage {
        path: PathBuf,
        // No delete sharing: retain the verified namespace during registry I/O.
        _held: Vec<File>,
    }

    fn file_identity(file: &File) -> Result<(u32, u32, u32), ()> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: The live std File owns the handle; the output is a valid
        // writable fixed-size Win32 structure for this specific API.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.nNumberOfLinks != 1
            || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
        {
            return Err(());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    fn hold_path_part(path: &Path, directory: bool) -> Result<File, ()> {
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .map_err(|_| ())?;
        let meta = file.metadata().map_err(|_| ())?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (directory && !meta.is_dir())
            || (!directory && !meta.is_file())
        {
            return Err(());
        }
        Ok(file)
    }

    fn installed_image() -> Result<InstalledImage, ()> {
        // The current-account known LocalAppData folder is obtained from our
        // existing Windows owner-fs boundary, not environment overrides.
        let profile = comgu_windows_owner_fs::installed_profile_path().map_err(|_| ())?;
        let expected = profile
            .parent()
            .ok_or(())?
            .join("ComGu5NativeProgram")
            .join("ComGu5Desktop.exe");
        let running_path = std::env::current_exe().map_err(|_| ())?;
        // No UNC/device paths, alternate roots, aliases or caller arguments.
        let mut parts = expected.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(());
        };
        if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
            return Err(());
        }
        let normal = parts
            .map(|part| match part {
                Component::Normal(name) => Ok(name),
                _ => Err(()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        if normal.len() < 2 {
            return Err(());
        }
        let mut current = PathBuf::from(prefix.as_os_str());
        current.push("\\");
        let mut held = vec![hold_path_part(&current, true)?];
        for (index, part) in normal.iter().enumerate() {
            current.push(part);
            held.push(hold_path_part(&current, index + 1 != normal.len())?);
        }
        if current != expected {
            return Err(());
        }
        // Both names must designate the specific installed executable. The
        // canonical comparison handles case spelling reported by Windows.
        let expected_canonical = std::fs::canonicalize(&expected).map_err(|_| ())?;
        let running_canonical = std::fs::canonicalize(&running_path).map_err(|_| ())?;
        if expected_canonical != running_canonical {
            return Err(());
        }
        let running = hold_path_part(&running_path, false)?;
        if file_identity(held.last().ok_or(())?)? != file_identity(&running)? {
            return Err(());
        }
        held.push(running);
        Ok(InstalledImage {
            path: expected,
            _held: held,
        })
    }

    pub(super) fn installed() -> bool {
        installed_image().is_ok()
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn run_bytes(path: &Path) -> Result<Vec<u8>, ()> {
        // REG_SZ literal quoting, never REG_EXPAND_SZ, shell or appended args.
        let units = path.as_os_str().encode_wide().collect::<Vec<_>>();
        if units.is_empty()
            || units.len() + 2 > MAX_RUN_UNITS
            || units.contains(&0)
            || units.contains(&u16::from(b'"'))
        {
            return Err(());
        }
        let mut value = Vec::with_capacity((units.len() + 3) * 2);
        value.extend_from_slice(&u16::from(b'"').to_le_bytes());
        for unit in units {
            value.extend_from_slice(&unit.to_le_bytes());
        }
        value.extend_from_slice(&u16::from(b'"').to_le_bytes());
        value.extend_from_slice(&0_u16.to_le_bytes());
        if value.len() > MAX_VALUE_BYTES {
            return Err(());
        }
        Ok(value)
    }

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: Key is constructed only after a successful open/create
            // and never owns a predefined registry root.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn non_link(key: &Key) -> Result<(), ()> {
        let name = wide("SymbolicLinkValue");
        let mut kind = 0;
        let mut bytes = 0;
        // SAFETY: Query only the existence/type/extent of the special registry
        // symbolic-link value. No value bytes or caller-provided key path.
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                null(),
                &mut kind,
                null_mut(),
                &mut bytes,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(())
        }
    }

    fn open_component(
        root: HKEY,
        name: &str,
        access: u32,
        create: bool,
    ) -> Result<Option<Key>, ()> {
        let name = wide(name);
        let mut handle: HKEY = null_mut();
        // SAFETY: terminated name of one compile-time path component, live
        // borrowed parent/predefined root, valid typed result pointer.
        let opened = unsafe {
            RegOpenKeyExW(
                root,
                name.as_ptr(),
                REG_OPTION_OPEN_LINK,
                access | KEY_WOW64_64KEY,
                &mut handle,
            )
        };
        let key = if opened == ERROR_SUCCESS && !handle.is_null() {
            Key(handle)
        } else if opened == ERROR_FILE_NOT_FOUND && create {
            let mut disposition = 0;
            // SAFETY: same bounded component and root. No caller security
            // descriptor; explicit opt-in only. Never change an existing key.
            let status = unsafe {
                RegCreateKeyExW(
                    root,
                    name.as_ptr(),
                    0,
                    null(),
                    REG_OPTION_NON_VOLATILE,
                    access | KEY_WOW64_64KEY,
                    null(),
                    &mut handle,
                    &mut disposition,
                )
            };
            if status != ERROR_SUCCESS || handle.is_null() {
                return Err(());
            }
            let key = Key(handle);
            if disposition != REG_CREATED_NEW_KEY {
                return Err(());
            }
            key
        } else if opened == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        } else {
            return Err(());
        };
        non_link(&key)?;
        Ok(Some(key))
    }

    struct HeldKeys(Vec<Key>);
    impl HeldKeys {
        fn leaf(&self) -> Result<&Key, ()> {
            self.0.last().ok_or(())
        }
    }

    fn key_for(pref: Preference, enable: bool, write: bool) -> Result<Option<HeldKeys>, ()> {
        let parts = match pref {
            Preference::Autostart => RUN_KEY,
            Preference::CloseToTray
            | Preference::ThaiLocale
            | Preference::LightTheme
            | Preference::CheckAtStartup => PREF_KEY,
        };
        let mut handles: Vec<Key> = Vec::with_capacity(parts.len());
        for (index, name) in parts.iter().enumerate() {
            let last = index + 1 == parts.len();
            // Only known final Run or the application's two own preference
            // components may be created. Reads/disables never create keys.
            let create = enable && (last || pref != Preference::Autostart && index == 1);
            let child_create =
                enable && (index + 2 == parts.len() || pref != Preference::Autostart && index == 0);
            let access = KEY_QUERY_VALUE
                | if last && write { KEY_SET_VALUE } else { 0 }
                | if child_create { KEY_CREATE_SUB_KEY } else { 0 };
            let parent = handles.last().map_or(HKEY_CURRENT_USER, |key| key.0);
            let Some(key) = open_component(parent, name, access, create)? else {
                return if enable { Err(()) } else { Ok(None) };
            };
            handles.push(key);
        }
        Ok(Some(HeldKeys(handles)))
    }

    #[derive(Debug, Eq, PartialEq)]
    enum Value {
        Missing,
        Exact,
    }

    fn classify(kind: u32, bytes: &[u8], expected_kind: u32, expected: &[u8]) -> Result<Value, ()> {
        if kind != expected_kind || bytes != expected {
            return Err(());
        }
        Ok(Value::Exact)
    }

    fn read_value(key: &Key, name: &[u16], kind: u32, expected: &[u8]) -> Result<Value, ()> {
        let mut raw = [0_u8; MAX_VALUE_BYTES];
        let mut actual_type = 0;
        let mut actual_bytes = raw.len() as u32;
        // SAFETY: bounded valid output storage, exact terminated value name,
        // live owned key. Single query; ERROR_MORE_DATA or malformed data
        // refuses instead of reallocating or normalizing.
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                null(),
                &mut actual_type,
                raw.as_mut_ptr(),
                &mut actual_bytes,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(Value::Missing);
        }
        if status != ERROR_SUCCESS || actual_bytes as usize > raw.len() {
            return Err(());
        }
        classify(actual_type, &raw[..actual_bytes as usize], kind, expected)
    }

    fn value_spec(
        pref: Preference,
        image: &InstalledImage,
    ) -> Result<(Vec<u16>, u32, Vec<u8>), ()> {
        match pref {
            Preference::Autostart => Ok((wide(RUN_VALUE), REG_SZ, run_bytes(&image.path)?)),
            Preference::CloseToTray => {
                Ok((wide(TRAY_VALUE), REG_DWORD, 1_u32.to_le_bytes().to_vec()))
            }
            Preference::CheckAtStartup => Ok((
                wide("CheckUpdatesOnStartup"),
                REG_DWORD,
                1_u32.to_le_bytes().to_vec(),
            )),
            Preference::ThaiLocale | Preference::LightTheme => Ok((
                wide(if pref == Preference::ThaiLocale {
                    "LocaleThai"
                } else {
                    "ThemeLight"
                }),
                REG_DWORD,
                1_u32.to_le_bytes().to_vec(),
            )),
        }
    }

    pub(super) fn read(pref: Preference) -> Result<bool, ()> {
        let image = installed_image()?;
        let (name, kind, expected) = value_spec(pref, &image)?;
        let Some(key) = key_for(pref, false, false)? else {
            return Ok(false);
        };
        Ok(read_value(key.leaf()?, &name, kind, &expected)? == Value::Exact)
    }

    pub(super) fn write(pref: Preference, enabled: bool) -> Result<(), ()> {
        let image = installed_image()?;
        let (name, kind, expected) = value_spec(pref, &image)?;
        let Some(keys) = key_for(pref, enabled, true)? else {
            return if enabled { Err(()) } else { Ok(()) };
        };
        let key = keys.leaf()?;
        let before = read_value(key, &name, kind, &expected)?;
        match (before, enabled) {
            (Value::Exact, true) | (Value::Missing, false) => return Ok(()),
            (Value::Missing, true) => {
                // SAFETY: exact own value name, fixed type and bounded bytes;
                // this process never overwrites a different observed value.
                if unsafe {
                    RegSetValueExW(
                        key.0,
                        name.as_ptr(),
                        0,
                        kind,
                        expected.as_ptr(),
                        expected.len() as u32,
                    )
                } != ERROR_SUCCESS
                {
                    return Err(());
                }
            }
            (Value::Exact, false) => {
                // SAFETY: exact own value name within the verified held key.
                // Never delete a key or another product's value.
                if unsafe { RegDeleteValueW(key.0, name.as_ptr()) } != ERROR_SUCCESS {
                    return Err(());
                }
            }
        }
        let after = read_value(key, &name, kind, &expected)?;
        if (after == Value::Exact) != enabled {
            return Err(());
        }
        // Re-resolve the fixed live path, not a potentially detached key.
        let live = key_for(pref, false, false)?;
        let present = match live {
            Some(ref keys) => read_value(keys.leaf()?, &name, kind, &expected)? == Value::Exact,
            None => false,
        };
        if present != enabled {
            return Err(());
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn exact_quoted_run_registration_and_private_dword() {
            let bytes = run_bytes(Path::new(
                r"C:\Users\Fixture User\AppData\Local\ComGu5NativeProgram\ComGu5Desktop.exe",
            ))
            .unwrap();
            let units = bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>();
            assert_eq!(units.last(), Some(&0));
            assert_eq!(
                String::from_utf16(&units[..units.len() - 1]).unwrap(),
                r#""C:\Users\Fixture User\AppData\Local\ComGu5NativeProgram\ComGu5Desktop.exe""#
            );
            assert_eq!(classify(REG_SZ, &bytes, REG_SZ, &bytes), Ok(Value::Exact));
            assert!(classify(REG_DWORD, &bytes, REG_SZ, &bytes).is_err());
            assert!(classify(REG_SZ, &bytes[..bytes.len() - 2], REG_SZ, &bytes).is_err());
            assert!(classify(REG_SZ, &[b'x', 0, 0, 0], REG_SZ, &bytes).is_err());
            let marker = 1_u32.to_le_bytes();
            assert_eq!(
                classify(REG_DWORD, &marker, REG_DWORD, &marker),
                Ok(Value::Exact)
            );
            assert!(classify(REG_DWORD, &[2, 0, 0, 0], REG_DWORD, &marker).is_err());
            assert!(run_bytes(Path::new(&"x".repeat(261))).is_err());
            assert_eq!(RUN_VALUE, "ComGu5NativeDesktop");
            assert_eq!(TRAY_VALUE, "CloseToTray");
        }
    }
}
