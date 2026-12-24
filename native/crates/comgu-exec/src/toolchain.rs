//! Finding the JDK and Go toolchain a Windows box has but never put on PATH.
//!
//! Ports v4 `src/main/toolchain.ts`: fill `JAVA_HOME` / `GOROOT` only when the
//! variable is unset and the tool is otherwise unreachable on PATH, and only
//! when the executable is verified on disk (`javac.exe` for Java, so a JRE is
//! never chosen).

use crate::env::{env_value, path_entries, prepend_path, set_env_value};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// Filesystem questions this module asks, injectable so tests need no real JDK.
pub trait ToolchainProbe {
    fn is_file(&self, target: &Path) -> bool;
    /// Immediate subdirectories of `target`, or `[]` when it does not exist.
    fn directories(&self, target: &Path) -> Vec<PathBuf>;
}

pub struct RealProbe;

impl ToolchainProbe for RealProbe {
    fn is_file(&self, target: &Path) -> bool {
        fs::metadata(target).is_ok_and(|metadata| metadata.is_file())
    }

    fn directories(&self, target: &Path) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(target) else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect()
    }
}

fn java_candidates(env: &[(OsString, OsString)]) -> Vec<PathBuf> {
    let program_files =
        env_value(env, "ProgramFiles").unwrap_or_else(|| "C:\\Program Files".to_owned());
    let program_files_x86 =
        env_value(env, "ProgramFiles(x86)").unwrap_or_else(|| "C:\\Program Files (x86)".to_owned());
    let local_app_data = env_value(env, "LOCALAPPDATA").unwrap_or_default();

    let mut candidates = vec![
        Path::new(&program_files)
            .join("Android")
            .join("Android Studio")
            .join("jbr"),
        Path::new(&program_files)
            .join("Android")
            .join("Android Studio")
            .join("jre"),
        Path::new(&program_files_x86)
            .join("Android")
            .join("Android Studio")
            .join("jbr"),
    ];
    if !local_app_data.is_empty() {
        candidates.insert(
            2,
            Path::new(&local_app_data)
                .join("Programs")
                .join("Android Studio")
                .join("jbr"),
        );
    }
    for scanned in [
        Path::new(&program_files).join("Eclipse Adoptium"),
        Path::new(&program_files).join("Java"),
        Path::new(&program_files).join("Microsoft"),
        Path::new(&program_files).join("Amazon Corretto"),
        Path::new(&program_files).join("Zulu"),
        Path::new(&program_files)
            .join("JetBrains")
            .join("Toolbox")
            .join("apps"),
    ] {
        candidates.push(scanned);
    }
    candidates
}

fn go_candidates(env: &[(OsString, OsString)]) -> Vec<PathBuf> {
    let program_files =
        env_value(env, "ProgramFiles").unwrap_or_else(|| "C:\\Program Files".to_owned());
    let local_app_data = env_value(env, "LOCALAPPDATA").unwrap_or_default();
    let mut candidates = vec![Path::new(&program_files).join("Go")];
    if !local_app_data.is_empty() {
        candidates.push(Path::new(&local_app_data).join("Programs").join("Go"));
    }
    candidates.push(PathBuf::from("C:\\Go"));
    candidates
}

/// The first candidate that really holds `bin/<executable>`.
fn first_toolchain(
    candidates: &[PathBuf],
    executable: &str,
    probe: &dyn ToolchainProbe,
) -> Option<PathBuf> {
    for candidate in candidates {
        if probe.is_file(&candidate.join("bin").join(executable)) {
            return Some(candidate.clone());
        }
        let mut children = probe.directories(candidate);
        children.sort_by(|left, right| by_version_descending(left, right));
        for child in children {
            if probe.is_file(&child.join("bin").join(executable)) {
                return Some(child);
            }
        }
    }
    None
}

/// Orders `jdk-21` above `jdk-9`, comparing digit runs numerically.
fn by_version_descending(left: &Path, right: &Path) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let chunks = |path: &Path| -> Vec<String> {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let mut chunks = Vec::new();
        let mut current = String::new();
        let mut digits: Option<bool> = None;
        for ch in name.chars() {
            let is_digit = ch.is_ascii_digit();
            if digits.is_some_and(|kind| kind != is_digit) {
                chunks.push(std::mem::take(&mut current));
            }
            digits = Some(is_digit);
            current.push(ch);
        }
        if !current.is_empty() {
            chunks.push(current);
        }
        chunks
    };
    let a = chunks(left);
    let b = chunks(right);
    for index in 0..a.len().max(b.len()) {
        let (Some(x), Some(y)) = (a.get(index), b.get(index)) else {
            return if a.get(index).is_none() {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        };
        let numeric = x.starts_with(|ch: char| ch.is_ascii_digit())
            && y.starts_with(|ch: char| ch.is_ascii_digit());
        let order = if numeric {
            let x: u128 = x.parse().unwrap_or(0);
            let y: u128 = y.parse().unwrap_or(0);
            x.cmp(&y)
        } else {
            x.cmp(y)
        };
        if order != Ordering::Equal {
            return order.reverse();
        }
    }
    let left_text = left.to_string_lossy();
    let right_text = right.to_string_lossy();
    right_text.cmp(&left_text)
}

fn path_reachability(env: &[(OsString, OsString)], probe: &dyn ToolchainProbe) -> (bool, bool) {
    let mut java = false;
    let mut go = false;
    for entry in path_entries(env) {
        let dir = Path::new(&entry);
        if !java && probe.is_file(&dir.join("java.exe")) {
            java = true;
        }
        if !go && probe.is_file(&dir.join("go.exe")) {
            go = true;
        }
        if java && go {
            break;
        }
    }
    (java, go)
}

struct Discovery {
    java_home: Option<PathBuf>,
    go_root: Option<PathBuf>,
}

fn discover(env: &[(OsString, OsString)], probe: &dyn ToolchainProbe) -> Discovery {
    Discovery {
        java_home: first_toolchain(&java_candidates(env), "javac.exe", probe),
        go_root: first_toolchain(&go_candidates(env), "go.exe", probe),
    }
}

/// Adds JAVA_HOME / GOROOT to a child environment when — and only when — the
/// tool would otherwise be unreachable. Returns what it added, for the log.
pub fn ensure_dev_toolchain(
    env: &mut Vec<(OsString, OsString)>,
    probe: &dyn ToolchainProbe,
) -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut added = Vec::new();
    let existing_java_home = env_value(env, "JAVA_HOME");
    let existing_go_root = env_value(env, "GOROOT");
    let (reachable_java, reachable_go) =
        if existing_java_home.is_none() || existing_go_root.is_none() {
            path_reachability(env, probe)
        } else {
            (true, true)
        };
    let needs_java = existing_java_home.is_none() && !reachable_java;
    let needs_go = existing_go_root.is_none() && !reachable_go;
    if !needs_java && !needs_go {
        return added;
    }
    let found = discover(env, probe);
    if needs_java && let Some(java_home) = found.java_home {
        let text = java_home.to_string_lossy().into_owned();
        set_env_value(env, "JAVA_HOME", &text);
        prepend_path(env, &java_home.join("bin").to_string_lossy());
        added.push(format!("JAVA_HOME={text}"));
    }
    if needs_go && let Some(go_root) = found.go_root {
        let text = go_root.to_string_lossy().into_owned();
        set_env_value(env, "GOROOT", &text);
        prepend_path(env, &go_root.join("bin").to_string_lossy());
        added.push(format!("GOROOT={text}"));
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    struct FakeProbe {
        files: HashSet<PathBuf>,
        dirs: Vec<PathBuf>,
    }

    impl FakeProbe {
        fn new(files: &[&str], dirs: &[&str]) -> Self {
            Self {
                files: files.iter().map(PathBuf::from).collect(),
                dirs: dirs.iter().map(PathBuf::from).collect(),
            }
        }
    }

    impl ToolchainProbe for FakeProbe {
        fn is_file(&self, target: &Path) -> bool {
            self.files.contains(target)
        }

        fn directories(&self, target: &Path) -> Vec<PathBuf> {
            self.dirs
                .iter()
                .filter(|dir| dir.parent() == Some(target))
                .cloned()
                .collect()
        }
    }

    fn env_with_path(path: &str) -> Vec<(OsString, OsString)> {
        vec![
            (OsString::from("PATH"), OsString::from(path)),
            (
                OsString::from("ProgramFiles"),
                OsString::from("C:\\Program Files"),
            ),
            (
                OsString::from("LOCALAPPDATA"),
                OsString::from("C:\\Users\\u\\AppData\\Local"),
            ),
        ]
    }

    #[test]
    fn version_sort_orders_jdk_21_above_jdk_9() {
        let mut dirs = vec![
            PathBuf::from("C:\\Program Files\\Java\\jdk-9"),
            PathBuf::from("C:\\Program Files\\Java\\jdk-21.0.5"),
            PathBuf::from("C:\\Program Files\\Java\\jdk-21.0.12"),
        ];
        dirs.sort_by(|left, right| by_version_descending(left, right));
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("C:\\Program Files\\Java\\jdk-21.0.12"),
                PathBuf::from("C:\\Program Files\\Java\\jdk-21.0.5"),
                PathBuf::from("C:\\Program Files\\Java\\jdk-9"),
            ]
        );
    }

    #[test]
    fn discovery_fills_unset_variables_only_when_unreachable() {
        if !cfg!(windows) {
            return;
        }
        let probe = FakeProbe::new(
            &[
                "C:\\Program Files\\Java\\jdk-21\\bin\\javac.exe",
                "C:\\Program Files\\Go\\bin\\go.exe",
            ],
            &[
                "C:\\Program Files\\Java\\jdk-21",
                "C:\\Program Files\\Java\\jdk-9",
            ],
        );
        let mut env = env_with_path("C:\\Windows\\System32");
        let added = ensure_dev_toolchain(&mut env, &probe);
        assert_eq!(
            added,
            vec![
                "JAVA_HOME=C:\\Program Files\\Java\\jdk-21".to_owned(),
                "GOROOT=C:\\Program Files\\Go".to_owned()
            ]
        );
        assert_eq!(
            env_value(&env, "JAVA_HOME").as_deref(),
            Some("C:\\Program Files\\Java\\jdk-21")
        );
        let path = env_value(&env, "PATH").unwrap();
        assert!(
            path.starts_with("C:\\Program Files\\Go\\bin;C:\\Program Files\\Java\\jdk-21\\bin;"),
            "{path}"
        );
    }

    #[test]
    fn existing_variables_and_reachable_tools_are_left_alone() {
        if !cfg!(windows) {
            return;
        }
        let probe = FakeProbe::new(
            &["C:\\Program Files\\Java\\jdk-21\\bin\\javac.exe"],
            &["C:\\Program Files\\Java\\jdk-21"],
        );
        let mut env = env_with_path("C:\\tools");
        env.push((OsString::from("JAVA_HOME"), OsString::from("D:\\my-jdk")));
        env.push((OsString::from("GOROOT"), OsString::from("D:\\my-go")));
        assert!(ensure_dev_toolchain(&mut env, &probe).is_empty());
        assert_eq!(env_value(&env, "JAVA_HOME").as_deref(), Some("D:\\my-jdk"));

        let reachable = FakeProbe::new(&["C:\\tools\\java.exe", "C:\\tools\\go.exe"], &[]);
        let mut env = env_with_path("C:\\tools");
        assert!(ensure_dev_toolchain(&mut env, &reachable).is_empty());
        assert!(env_value(&env, "JAVA_HOME").is_none());
    }

    #[test]
    fn a_jre_without_javac_is_not_a_jdk() {
        if !cfg!(windows) {
            return;
        }
        let probe = FakeProbe::new(
            &["C:\\Program Files\\Java\\jre1.8\\bin\\java.exe"],
            &["C:\\Program Files\\Java\\jre1.8"],
        );
        let mut env = env_with_path("C:\\Windows\\System32");
        let added = ensure_dev_toolchain(&mut env, &probe);
        assert!(added.is_empty(), "{added:?}");
        assert!(env_value(&env, "JAVA_HOME").is_none());
    }
}
