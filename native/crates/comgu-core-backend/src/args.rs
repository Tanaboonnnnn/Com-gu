//! Strict argument validation for the wired Core tools.
//!
//! The MCP server hands the backend the raw parsed JSON arguments. Each tool
//! validates its own schema here, mirroring the pinned descriptor's
//! `additionalProperties: false` and bounds, before any engine call.

use comgu_files::{MAX_BYTES, MAX_LINE_NUMBER};
use serde_json::{Map, Value};

pub const MAX_READ_PATHS: usize = 20;
pub const MAX_PATH_ARG_BYTES: usize = 4096;
pub const MAX_QUERY_BYTES: usize = 1000;
pub const MAX_INCLUDE_BYTES: usize = 200;
pub const MAX_EXCLUDES: usize = 50;
pub const MAX_EXCLUDE_BYTES: usize = 100;
pub const MAX_RESULTS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadArgs {
    pub paths: Vec<String>,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    pub max_bytes: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewImageArgs {
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyPatchArgs {
    pub patch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindMode {
    Name,
    Content,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindArgs {
    pub query: String,
    pub path: Option<String>,
    pub mode: FindMode,
    pub include: Option<String>,
    pub exclude: Option<Vec<String>>,
    pub case_sensitive: bool,
    pub regex: bool,
    pub max_results: Option<usize>,
}

fn object<'a>(arguments: &'a Value, tool: &str) -> Result<Option<&'a Map<String, Value>>, String> {
    match arguments {
        Value::Null => Ok(None),
        Value::Object(map) => Ok(Some(map)),
        _ => Err(format!("Invalid arguments for {tool}: expected an object")),
    }
}

fn reject_unknown(map: &Map<String, Value>, allowed: &[&str], tool: &str) -> Result<(), String> {
    if map.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("Invalid arguments for {tool}: unexpected property"));
    }
    Ok(())
}

fn string_arg(map: &Map<String, Value>, key: &str, tool: &str) -> Result<Option<String>, String> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!(
            "Invalid arguments for {tool}: {key} must be a string"
        )),
    }
}

fn integer_arg(map: &Map<String, Value>, key: &str, tool: &str) -> Result<Option<u64>, String> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("Invalid arguments for {tool}: {key} must be an integer")),
        Some(_) => Err(format!(
            "Invalid arguments for {tool}: {key} must be an integer"
        )),
    }
}

fn bool_arg(map: &Map<String, Value>, key: &str, tool: &str) -> Result<Option<bool>, String> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!(
            "Invalid arguments for {tool}: {key} must be a boolean"
        )),
    }
}

pub fn parse_read_args(arguments: &Value) -> Result<ReadArgs, String> {
    let tool = "read";
    let Some(map) = object(arguments, tool)? else {
        return Err("Invalid arguments for read: paths is required".to_owned());
    };
    reject_unknown(map, &["paths", "start_line", "end_line", "max_bytes"], tool)?;
    let Some(paths_value) = map.get("paths") else {
        return Err("Invalid arguments for read: paths is required".to_owned());
    };
    let Value::Array(items) = paths_value else {
        return Err("Invalid arguments for read: paths must be an array".to_owned());
    };
    if items.is_empty() || items.len() > MAX_READ_PATHS {
        return Err(format!(
            "Invalid arguments for read: paths must contain 1 to {MAX_READ_PATHS} entries"
        ));
    }
    let mut paths = Vec::with_capacity(items.len());
    for item in items {
        let Value::String(path) = item else {
            return Err("Invalid arguments for read: each path must be a string".to_owned());
        };
        if path.is_empty() || path.len() > MAX_PATH_ARG_BYTES {
            return Err(format!(
                "Invalid arguments for read: each path must be 1 to {MAX_PATH_ARG_BYTES} bytes"
            ));
        }
        paths.push(path.clone());
    }
    let start_line = match integer_arg(map, "start_line", tool)? {
        Some(value) if (1..=MAX_LINE_NUMBER as u64).contains(&value) => Some(value as usize),
        Some(_) => return Err("Invalid arguments for read: start_line is out of range".to_owned()),
        None => None,
    };
    let end_line = match integer_arg(map, "end_line", tool)? {
        Some(value) if (1..=MAX_LINE_NUMBER as u64).contains(&value) => Some(value as usize),
        Some(_) => return Err("Invalid arguments for read: end_line is out of range".to_owned()),
        None => None,
    };
    let max_bytes = match integer_arg(map, "max_bytes", tool)? {
        Some(value) if (1..=MAX_BYTES as u64).contains(&value) => Some(value as usize),
        Some(_) => {
            return Err(format!(
                "Invalid arguments for read: max_bytes must be 1 to {MAX_BYTES}"
            ));
        }
        None => None,
    };
    Ok(ReadArgs {
        paths,
        start_line,
        end_line,
        max_bytes,
    })
}

pub fn parse_view_image_args(arguments: &Value) -> Result<ViewImageArgs, String> {
    let tool = "view_image";
    let Some(map) = object(arguments, tool)? else {
        return Err("Invalid arguments for view_image: path is required".to_owned());
    };
    reject_unknown(map, &["path"], tool)?;
    let Some(path) = string_arg(map, "path", tool)? else {
        return Err("Invalid arguments for view_image: path is required".to_owned());
    };
    Ok(ViewImageArgs { path })
}

pub fn parse_apply_patch_args(arguments: &Value) -> Result<ApplyPatchArgs, String> {
    let tool = "apply_patch";
    let Some(map) = object(arguments, tool)? else {
        return Err("Invalid arguments for apply_patch: patch is required".to_owned());
    };
    reject_unknown(map, &["patch"], tool)?;
    let Some(patch) = string_arg(map, "patch", tool)? else {
        return Err("Invalid arguments for apply_patch: patch is required".to_owned());
    };
    Ok(ApplyPatchArgs { patch })
}

pub fn parse_find_args(arguments: &Value) -> Result<FindArgs, String> {
    let tool = "find";
    let Some(map) = object(arguments, tool)? else {
        return Err("Invalid arguments for find: query is required".to_owned());
    };
    reject_unknown(
        map,
        &[
            "query",
            "path",
            "mode",
            "include",
            "exclude",
            "case_sensitive",
            "regex",
            "max_results",
        ],
        tool,
    )?;
    let Some(query) = string_arg(map, "query", tool)? else {
        return Err("Invalid arguments for find: query is required".to_owned());
    };
    if query.len() > MAX_QUERY_BYTES || query.trim().is_empty() {
        return Err(
            "Invalid arguments for find: query must contain 1 to 1000 bytes of non-whitespace text"
                .to_owned(),
        );
    }
    let path = match string_arg(map, "path", tool)? {
        Some(value) if value.is_empty() || value.len() > MAX_PATH_ARG_BYTES => {
            return Err(format!(
                "Invalid arguments for find: path must be 1 to {MAX_PATH_ARG_BYTES} bytes"
            ));
        }
        other => other,
    };
    let mode = match string_arg(map, "mode", tool)?.as_deref() {
        None | Some("name") => FindMode::Name,
        Some("content") => FindMode::Content,
        Some(_) => {
            return Err("Invalid arguments for find: mode must be name or content".to_owned());
        }
    };
    let include = match string_arg(map, "include", tool)? {
        Some(value) if value.len() > MAX_INCLUDE_BYTES => {
            return Err(format!(
                "Invalid arguments for find: include must be at most {MAX_INCLUDE_BYTES} bytes"
            ));
        }
        other => other,
    };
    let exclude = match map.get("exclude") {
        None => None,
        Some(Value::Array(items)) => {
            if items.len() > MAX_EXCLUDES {
                return Err(format!(
                    "Invalid arguments for find: exclude must contain at most {MAX_EXCLUDES} entries"
                ));
            }
            let mut patterns = Vec::with_capacity(items.len());
            for item in items {
                let Value::String(pattern) = item else {
                    return Err(
                        "Invalid arguments for find: exclude entries must be strings".to_owned(),
                    );
                };
                if pattern.is_empty() || pattern.len() > MAX_EXCLUDE_BYTES {
                    return Err(format!(
                        "Invalid arguments for find: exclude entries must be 1 to {MAX_EXCLUDE_BYTES} bytes"
                    ));
                }
                if pattern.contains(['/', '\\']) {
                    return Err(
                        "Invalid arguments for find: exclude entries must be folder names"
                            .to_owned(),
                    );
                }
                if let Some(index) = pattern.find('*') {
                    if index != pattern.len() - 1 {
                        return Err(
                            "Invalid arguments for find: exclude entries allow at most one trailing * wildcard"
                                .to_owned(),
                        );
                    }
                }
                patterns.push(pattern.clone());
            }
            Some(patterns)
        }
        Some(_) => return Err("Invalid arguments for find: exclude must be an array".to_owned()),
    };
    let case_sensitive = bool_arg(map, "case_sensitive", tool)?.unwrap_or(false);
    let regex = bool_arg(map, "regex", tool)?.unwrap_or(false);
    if mode != FindMode::Content && regex {
        return Err(
            "Invalid arguments for find: regex=true is only valid with mode=content".to_owned(),
        );
    }
    let max_results = match integer_arg(map, "max_results", tool)? {
        Some(value) if (1..=MAX_RESULTS as u64).contains(&value) => Some(value as usize),
        Some(_) => {
            return Err(format!(
                "Invalid arguments for find: max_results must be 1 to {MAX_RESULTS}"
            ));
        }
        None => None,
    };
    Ok(FindArgs {
        query,
        path,
        mode,
        include,
        exclude,
        case_sensitive,
        regex,
        max_results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn read_args_validate_strictly() {
        let parsed = parse_read_args(&json!({
            "paths": ["/project/a.txt"],
            "start_line": 2,
            "max_bytes": 1024
        }))
        .unwrap();
        assert_eq!(parsed.paths, ["/project/a.txt"]);
        assert_eq!(parsed.start_line, Some(2));
        assert_eq!(parsed.end_line, None);
        assert_eq!(parsed.max_bytes, Some(1024));
        assert!(parse_read_args(&Value::Null).is_err());
        assert!(parse_read_args(&json!({ "paths": [] })).is_err());
        assert!(parse_read_args(&json!({ "paths": ["/a"], "extra": 1 })).is_err());
        assert!(parse_read_args(&json!({ "paths": ["/a"], "start_line": 1.5 })).is_err());
        assert!(parse_read_args(&json!({ "paths": ["/a"], "start_line": 0 })).is_err());
        assert!(parse_read_args(&json!({ "paths": ["/a"], "max_bytes": 524_289 })).is_err());
        assert!(parse_read_args(&json!({ "paths": [""] })).is_err());
    }

    #[test]
    fn view_image_and_apply_patch_args_validate_strictly() {
        let view = parse_view_image_args(&json!({ "path": "/project/pic.png" })).unwrap();
        assert_eq!(view.path, "/project/pic.png");
        assert!(parse_view_image_args(&Value::Null).is_err());
        assert!(parse_view_image_args(&json!({})).is_err());
        assert!(parse_view_image_args(&json!({ "path": 1 })).is_err());
        assert!(parse_view_image_args(&json!({ "path": "/a", "extra": true })).is_err());

        let patch =
            parse_apply_patch_args(&json!({ "patch": "*** Begin Patch\n*** End Patch" })).unwrap();
        assert_eq!(patch.patch, "*** Begin Patch\n*** End Patch");
        assert!(parse_apply_patch_args(&Value::Null).is_err());
        assert!(parse_apply_patch_args(&json!({})).is_err());
        assert!(parse_apply_patch_args(&json!({ "patch": 1 })).is_err());
        assert!(parse_apply_patch_args(&json!({ "patch": "x", "extra": true })).is_err());
    }

    #[test]
    fn find_args_validate_strictly() {
        let parsed = parse_find_args(&json!({
            "query": "beta",
            "mode": "content",
            "exclude": ["node_modules", "dist*"]
        }))
        .unwrap();
        assert_eq!(parsed.mode, FindMode::Content);
        assert_eq!(
            parsed.exclude,
            Some(vec!["node_modules".to_owned(), "dist*".to_owned()])
        );
        assert_eq!(parsed.max_results, None);
        assert!(parse_find_args(&json!({ "query": "   " })).is_err());
        assert!(parse_find_args(&json!({ "query": "x", "regex": true })).is_err());
        assert!(parse_find_args(&json!({ "query": "x", "exclude": ["a/b"] })).is_err());
        assert!(parse_find_args(&json!({ "query": "x", "exclude": ["a*b"] })).is_err());
        assert!(parse_find_args(&json!({ "query": "x", "mode": "other" })).is_err());
        assert!(parse_find_args(&json!({ "query": "x", "max_results": 501 })).is_err());
    }
}
