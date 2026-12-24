//! Case-aware environment helpers for child overrides.
//!
//! Ports the parts of v4 `src/main/env.ts` that `exec_command` relies on:
//! Windows treats variable names case-insensitively, so reading `PATH` from an
//! environment spelled `Path` must find it and writing `PATH` must replace it
//! rather than add a second spelling.

use std::ffi::OsString;

pub fn path_separator() -> char {
    if cfg!(windows) { ';' } else { ':' }
}

fn case_insensitive() -> bool {
    cfg!(windows)
}

fn key_matches(key: &OsString, name: &str) -> bool {
    let key = key.to_string_lossy();
    if case_insensitive() {
        key.eq_ignore_ascii_case(name)
    } else {
        key == name
    }
}

pub fn env_value(env: &[(OsString, OsString)], name: &str) -> Option<String> {
    env.iter()
        .find(|(key, _)| key_matches(key, name))
        .map(|(_, value)| value.to_string_lossy().into_owned())
}

pub fn set_env_value(env: &mut Vec<(OsString, OsString)>, name: &str, value: &str) {
    if !case_insensitive() {
        if let Some(entry) = env.iter_mut().find(|(key, _)| key == name) {
            entry.1 = OsString::from(value);
        } else {
            env.push((OsString::from(name), OsString::from(value)));
        }
        return;
    }
    let mut target: Option<usize> = None;
    let mut index = 0;
    while index < env.len() {
        if key_matches(&env[index].0, name) {
            if target.is_none() {
                target = Some(index);
                index += 1;
            } else {
                env.remove(index);
            }
        } else {
            index += 1;
        }
    }
    match target {
        Some(index) => env[index].1 = OsString::from(value),
        None => env.push((OsString::from(name), OsString::from(value))),
    }
}

pub fn path_entries(env: &[(OsString, OsString)]) -> Vec<String> {
    env_value(env, "PATH")
        .unwrap_or_default()
        .split(path_separator())
        .map(|entry| entry.trim().trim_matches('"').to_owned())
        .filter(|entry| !entry.is_empty())
        .collect()
}

/// Puts a directory at the front of the search path, once.
pub fn prepend_path(env: &mut Vec<(OsString, OsString)>, dir: &str) {
    let held = path_entries(env);
    let same = |entry: &String| {
        if case_insensitive() {
            entry.eq_ignore_ascii_case(dir)
        } else {
            entry == dir
        }
    };
    let already = held.iter().any(same);
    let mut kept: Vec<String> = if already {
        held.into_iter().filter(|entry| !same(entry)).collect()
    } else {
        held
    };
    kept.insert(0, dir.to_owned());
    set_env_value(env, "PATH", &kept.join(&path_separator().to_string()));
}

/// The directories Windows can always be expected to have, for an environment
/// that arrived with no usable path at all.
pub fn ensure_usable_path(env: &mut Vec<(OsString, OsString)>) {
    if !cfg!(windows) {
        return;
    }
    let root = env_value(env, "SystemRoot")
        .or_else(|| env_value(env, "windir"))
        .unwrap_or_else(|| "C:\\Windows".to_owned());
    let system32 = format!("{root}\\System32");
    let defaults = [
        system32.clone(),
        root,
        format!("{system32}\\Wbem"),
        format!("{system32}\\WindowsPowerShell\\v1.0"),
    ];
    let held = path_entries(env);
    let missing: Vec<String> = defaults
        .into_iter()
        .filter(|dir| !held.iter().any(|entry| entry.eq_ignore_ascii_case(dir)))
        .collect();
    if missing.is_empty() {
        return;
    }
    let mut combined = held;
    combined.extend(missing);
    set_env_value(env, "PATH", &combined.join(&path_separator().to_string()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_entries_are_unquoted_and_blank_free() {
        let sep = path_separator();
        let quoted = if cfg!(windows) { "C:\\a" } else { "/a" };
        let raw = format!("  \"{quoted}\" {sep}{sep} /usr/bin {sep} ");
        let env = vec![(OsString::from("PATH"), OsString::from(raw))];
        let entries = path_entries(&env);
        assert_eq!(entries, vec![quoted, "/usr/bin"]);
    }

    #[test]
    fn prepend_path_is_idempotent() {
        let sep = path_separator();
        let mut env = vec![(
            OsString::from("PATH"),
            OsString::from(format!("/usr/bin{sep}/bin")),
        )];
        prepend_path(&mut env, "/opt/rg");
        prepend_path(&mut env, "/opt/rg");
        let value = env_value(&env, "PATH").unwrap();
        assert_eq!(value, format!("/opt/rg{sep}/usr/bin{sep}/bin"));
    }
}
