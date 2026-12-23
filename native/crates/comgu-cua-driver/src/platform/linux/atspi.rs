//! Bounded AT-SPI2 accessibility client over the session accessibility bus.
//!
//! The walk is deliberately small and bounded: it resolves the application
//! registering for the target pid, then performs a depth-first traversal with
//! `max_elements`, `max_depth`, a visited budget and a wall-clock timeout.
//! Every D-Bus call has a per-call timeout. When the accessibility bus, the
//! application or any call is unavailable the caller falls back to a bounded
//! X11 child-window walk and marks the observation degraded.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use zbus::blocking::Connection;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue};

use super::{MAX_LABEL_CHARS, MAX_VALUE_CHARS, rejected, truncate_chars};
use crate::DriverError;
use crate::platform::ElementInfo;

const MAX_ELEMENTS_VISITED_FACTOR: u32 = 4;
const MAX_ELEMENTS_VISITED_CAP: u32 = 4_000;
const MAX_CHILDREN_PER_NODE: u32 = 2048;
const MAX_APPS: usize = 64;
const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const REGISTRY_BUS: &str = "org.a11y.atspi.Registry";
const ACCESSIBLE_IFACE: &str = "org.a11y.atspi.Accessible";
const MENU_MAX_NODES: u32 = 1_000;
const MENU_MAX_DEPTH: u32 = 6;

static ROLE_NAMES: &[&str] = &[
    "invalid",
    "accelerator_label",
    "alert",
    "animation",
    "arrow",
    "calendar",
    "canvas",
    "check_box",
    "check_menu_item",
    "color_chooser",
    "column_header",
    "combo_box",
    "date_editor",
    "desktop_icon",
    "desktop_frame",
    "dialog",
    "directory_pane",
    "drawing_area",
    "file_chooser",
    "filler",
    "focus_traversable",
    "font_chooser",
    "frame",
    "glass_pane",
    "html_container",
    "icon",
    "image",
    "internal_frame",
    "label",
    "layered_pane",
    "list",
    "list_item",
    "menu",
    "menu_bar",
    "menu_item",
    "option_pane",
    "page_tab",
    "page_tab_list",
    "panel",
    "password_text",
    "popup_menu",
    "progress_bar",
    "push_button",
    "radio_button",
    "radio_menu_item",
    "root_pane",
    "row_header",
    "scroll_bar",
    "scroll_pane",
    "separator",
    "slider",
    "spin_button",
    "split_pane",
    "status_bar",
    "table",
    "table_cell",
    "table_column_header",
    "table_row_header",
    "tearoff_menu_item",
    "terminal",
    "text",
    "toggle_button",
    "tool_bar",
    "tool_tip",
    "tree",
    "tree_table",
    "unknown",
    "viewport",
    "window",
    "extended",
    "header",
    "footer",
    "paragraph",
    "ruler",
    "application",
    "autocomplete",
    "editbar",
    "entry",
    "caption",
    "document_frame",
    "heading",
    "page",
    "section",
    "redundant_object",
    "form",
    "link",
    "input_method_window",
    "table_row",
    "tree_item",
    "document_spreadsheet",
    "document_presentation",
    "document_text",
    "document_web",
    "document_email",
    "comment",
    "list_box",
    "grouping",
    "image_map",
    "notification",
    "info_bar",
    "level_bar",
    "title_bar",
    "block_quote",
    "audio",
    "video",
    "definition",
    "article",
    "landmark",
    "log",
    "marquee",
    "math",
    "rating",
    "timer",
    "description_list",
    "description_term",
    "description_value",
    "footnote",
    "content_deletion",
    "content_insertion",
    "mark",
    "suggestion",
];

pub(crate) fn normalize_role(raw: &str) -> String {
    let mut out = String::new();
    let mut pending_separator = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_separator && !out.is_empty() {
                out.push('_');
            }
            pending_separator = false;
            out.push(ch.to_ascii_lowercase());
        } else {
            pending_separator = true;
        }
    }
    if out.is_empty() {
        "unknown".to_string()
    } else {
        out
    }
}

pub(crate) fn role_name_from_number(number: u32) -> String {
    ROLE_NAMES
        .get(number as usize)
        .map(|name| (*name).to_string())
        .unwrap_or_else(|| format!("role_{number}"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AccessibleState {
    pub enabled: bool,
    pub selected: bool,
    pub showing: bool,
}

/// AT-SPI state bit words: enabled is bit 8, selected bit 23 and showing bit
/// 25 in the first 32-bit word.
pub(crate) fn parse_state(words: &[u32]) -> Option<AccessibleState> {
    let first = *words.first()?;
    Some(AccessibleState {
        enabled: (first & (1 << 8)) != 0,
        selected: (first & (1 << 23)) != 0,
        showing: (first & (1 << 25)) != 0,
    })
}

fn matches_query(query: &str, role: &str, label: Option<&str>) -> bool {
    if query.is_empty() {
        return true;
    }
    let needle = query.to_ascii_lowercase();
    role.to_ascii_lowercase().contains(&needle)
        || label.is_some_and(|text| text.to_ascii_lowercase().contains(&needle))
}

struct WalkBudget {
    max_elements: u32,
    max_depth: u32,
    timeout_ms: u32,
    started: Instant,
    visited: u32,
    max_visited: u32,
    truncated: bool,
    truncation_reason: Option<&'static str>,
}

impl WalkBudget {
    fn new(max_elements: u32, max_depth: u32, timeout_ms: u32) -> Self {
        let max_visited = max_elements
            .saturating_mul(MAX_ELEMENTS_VISITED_FACTOR)
            .clamp(64, MAX_ELEMENTS_VISITED_CAP);
        Self {
            max_elements,
            max_depth,
            timeout_ms,
            started: Instant::now(),
            visited: 0,
            max_visited,
            truncated: false,
            truncation_reason: None,
        }
    }

    fn stop(&mut self, reason: &'static str) {
        self.truncated = true;
        if self.truncation_reason.is_none() {
            self.truncation_reason = Some(reason);
        }
    }

    fn exhausted(&mut self, cancel: &AtomicBool) -> bool {
        if cancel.load(Ordering::SeqCst) {
            self.stop("cancelled");
            return true;
        }
        if self.started.elapsed() >= Duration::from_millis(u64::from(self.timeout_ms)) {
            self.stop("timeout");
            return true;
        }
        if self.visited >= self.max_visited {
            self.stop("budget");
            return true;
        }
        false
    }
}

struct AtspiClient {
    conn: Connection,
}

impl AtspiClient {
    fn connect(timeout_ms: u32) -> Result<Self, DriverError> {
        let per_call = Duration::from_millis(u64::from(timeout_ms.clamp(100, 1_500)));
        if let Ok(address) = std::env::var("AT_SPI_BUS_ADDRESS") {
            if !address.trim().is_empty() {
                if let Ok(conn) = zbus::blocking::connection::Builder::address(address.trim())
                    .and_then(|builder| builder.method_timeout(per_call).build())
                {
                    return Ok(Self { conn });
                }
            }
        }
        let session = zbus::blocking::connection::Builder::session()
            .and_then(|builder| builder.method_timeout(Duration::from_secs(2)).build())
            .map_err(|_| unavailable())?;
        let message = session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            )
            .map_err(|_| unavailable())?;
        let address: String = message.body().deserialize().map_err(|_| unavailable())?;
        let conn = zbus::blocking::connection::Builder::address(address.trim())
            .and_then(|builder| builder.method_timeout(per_call).build())
            .map_err(|_| unavailable())?;
        Ok(Self { conn })
    }

    fn call<B, R>(
        &self,
        destination: &str,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<R, DriverError>
    where
        B: Serialize + DynamicType,
        R: for<'de> zbus::zvariant::DynamicDeserialize<'de>,
    {
        let message = self
            .conn
            .call_method(Some(destination), path, Some(interface), method, body)
            .map_err(|_| unavailable())?;
        message.body().deserialize().map_err(|_| unavailable())
    }

    fn property(
        &self,
        destination: &str,
        path: &str,
        interface: &str,
        property: &str,
    ) -> Option<OwnedValue> {
        self.call::<_, OwnedValue>(
            destination,
            path,
            "org.freedesktop.DBus.Properties",
            "Get",
            &(interface, property),
        )
        .ok()
    }

    fn children(
        &self,
        destination: &str,
        path: &str,
    ) -> Result<Vec<(String, String)>, DriverError> {
        let refs: Vec<(String, OwnedObjectPath)> =
            self.call(destination, path, ACCESSIBLE_IFACE, "GetChildren", &())?;
        Ok(refs
            .into_iter()
            .map(|(bus, object)| (bus, object.to_string()))
            .collect())
    }

    fn role(&self, destination: &str, path: &str) -> String {
        if let Ok(name) =
            self.call::<_, String>(destination, path, ACCESSIBLE_IFACE, "GetRoleName", &())
        {
            let trimmed = name.trim();
            if !trimmed.is_empty() && trimmed.is_ascii() {
                return normalize_role(trimmed);
            }
        }
        if let Ok(number) = self.call::<_, u32>(destination, path, ACCESSIBLE_IFACE, "GetRole", &())
        {
            return role_name_from_number(number);
        }
        "unknown".to_string()
    }

    fn name(&self, destination: &str, path: &str) -> Option<String> {
        let value = self.property(destination, path, ACCESSIBLE_IFACE, "Name")?;
        let text = String::try_from(value).ok()?;
        if text.is_empty() {
            None
        } else {
            Some(truncate_chars(text, MAX_LABEL_CHARS))
        }
    }

    fn child_count(&self, destination: &str, path: &str) -> Option<i32> {
        let value = self.property(destination, path, ACCESSIBLE_IFACE, "ChildCount")?;
        i32::try_from(value).ok()
    }

    fn state(&self, destination: &str, path: &str) -> Option<AccessibleState> {
        let words: Vec<u32> = self
            .call(destination, path, ACCESSIBLE_IFACE, "GetState", &())
            .ok()?;
        parse_state(&words)
    }

    fn interfaces(&self, destination: &str, path: &str) -> Vec<String> {
        self.call::<_, Vec<String>>(destination, path, ACCESSIBLE_IFACE, "GetInterfaces", &())
            .unwrap_or_default()
    }

    fn text_value(&self, destination: &str, path: &str, interfaces: &[String]) -> Option<String> {
        if !interfaces.iter().any(|name| name == "org.a11y.atspi.Text") {
            return None;
        }
        let count: i32 = self
            .call(
                destination,
                path,
                "org.a11y.atspi.Text",
                "GetCharacterCount",
                &(),
            )
            .ok()?;
        if count <= 0 {
            return None;
        }
        let end = count.min(MAX_VALUE_CHARS as i32);
        let text: String = self
            .call(
                destination,
                path,
                "org.a11y.atspi.Text",
                "GetText",
                &(0i32, end),
            )
            .ok()?;
        if text.is_empty() {
            None
        } else {
            Some(truncate_chars(text, MAX_VALUE_CHARS))
        }
    }

    fn extents(
        &self,
        destination: &str,
        path: &str,
        interfaces: &[String],
    ) -> Option<(f64, f64, f64, f64)> {
        if !interfaces
            .iter()
            .any(|name| name == "org.a11y.atspi.Component")
        {
            return None;
        }
        let (x, y, width, height): (i32, i32, i32, i32) = self
            .call(
                destination,
                path,
                "org.a11y.atspi.Component",
                "GetExtents",
                &(0u32,),
            )
            .ok()?;
        if width <= 0 || height <= 0 {
            return None;
        }
        Some((
            f64::from(x),
            f64::from(y),
            f64::from(width),
            f64::from(height),
        ))
    }

    fn actions(&self, destination: &str, path: &str, interfaces: &[String]) -> Option<Vec<String>> {
        if !interfaces
            .iter()
            .any(|name| name == "org.a11y.atspi.Action")
        {
            return None;
        }
        let list: Vec<(String, String, String)> = self
            .call(
                destination,
                path,
                "org.a11y.atspi.Action",
                "GetActions",
                &(),
            )
            .ok()?;
        let names: Vec<String> = list
            .into_iter()
            .map(|(name, _, _)| truncate_chars(name, 64))
            .filter(|name| !name.is_empty())
            .take(8)
            .collect();
        if names.is_empty() { None } else { Some(names) }
    }

    fn resolve_app(&self, pid: u32) -> Result<(String, String), DriverError> {
        let apps = self.children(REGISTRY_BUS, ROOT_PATH)?;
        let mut candidates = Vec::new();
        for (bus, path) in apps.into_iter().take(MAX_APPS) {
            let owner_pid: Option<u32> = self
                .call(
                    "org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "GetConnectionUnixProcessID",
                    &bus.as_str(),
                )
                .ok();
            if owner_pid == Some(pid) {
                candidates.push((bus, path));
            }
        }
        if candidates.is_empty() {
            return Err(unavailable());
        }
        let mut fallback = None;
        for (bus, path) in candidates {
            match self.child_count(&bus, &path) {
                Some(count) if count > 0 => return Ok((bus, path)),
                _ => {
                    if fallback.is_none() {
                        fallback = Some((bus, path));
                    }
                }
            }
        }
        fallback.ok_or_else(unavailable)
    }
}

fn unavailable() -> DriverError {
    rejected("ATSPI_UNAVAILABLE", "the accessibility bus is unavailable")
}

pub(crate) struct WalkOutcome {
    pub elements: Vec<ElementInfo>,
    pub truncated: bool,
    pub truncation_reason: Option<&'static str>,
}

pub(crate) fn walk_window(
    pid: u32,
    query: &str,
    max_elements: u32,
    max_depth: u32,
    timeout_ms: u32,
    cancel: &AtomicBool,
) -> Result<WalkOutcome, DriverError> {
    let client = AtspiClient::connect(timeout_ms)?;
    let (app_bus, app_path) = client.resolve_app(pid)?;
    let mut budget = WalkBudget::new(max_elements, max_depth, timeout_ms);
    let mut elements: Vec<ElementInfo> = Vec::new();
    let root_children = client.children(&app_bus, &app_path)?;
    let mut stack: Vec<(String, String, u32, Option<u64>)> = root_children
        .into_iter()
        .take(MAX_CHILDREN_PER_NODE as usize)
        .rev()
        .map(|(bus, path)| (bus, path, 1, None))
        .collect();
    while let Some((bus, path, depth, parent_index)) = stack.pop() {
        if budget.exhausted(cancel) {
            break;
        }
        if elements.len() as u32 >= budget.max_elements {
            budget.stop("max_elements");
            break;
        }
        budget.visited += 1;
        let role = client.role(&bus, &path);
        let label = client.name(&bus, &path);
        let interfaces = client.interfaces(&bus, &path);
        let state = client.state(&bus, &path);
        let is_password = role.contains("password");
        let value = if is_password {
            None
        } else {
            client.text_value(&bus, &path, &interfaces)
        };
        let frame = client.extents(&bus, &path, &interfaces);
        let actions = client.actions(&bus, &path, &interfaces);
        let include = matches_query(query, &role, label.as_deref());
        let mut index = None;
        if include {
            let element_index = elements.len() as u64;
            index = Some(element_index);
            elements.push(ElementInfo {
                role,
                depth,
                automation_id: None,
                label,
                value,
                enabled: state.map(|state| state.enabled),
                selected: state.map(|state| state.selected),
                is_password: if is_password { Some(true) } else { None },
                actions,
                parent_index,
                frame,
            });
        }
        let child_parent = index.or(parent_index);
        if depth < budget.max_depth {
            if let Some(count) = client.child_count(&bus, &path) {
                if count > 0 {
                    if count as u32 > MAX_CHILDREN_PER_NODE {
                        budget.stop("budget");
                    } else if let Ok(children) = client.children(&bus, &path) {
                        for (child_bus, child_path) in children.into_iter().rev() {
                            stack.push((child_bus, child_path, depth + 1, child_parent));
                        }
                    }
                }
            }
        } else if client
            .child_count(&bus, &path)
            .is_some_and(|count| count > 0)
        {
            budget.stop("max_depth");
        }
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(DriverError::cancelled());
    }
    Ok(WalkOutcome {
        elements,
        truncated: budget.truncated,
        truncation_reason: budget.truncation_reason,
    })
}

struct MenuNode {
    bus: String,
    path: String,
    role: String,
    label: Option<String>,
    enabled: bool,
}

fn menu_node(client: &AtspiClient, bus: &str, path: &str) -> MenuNode {
    let role = client.role(bus, path);
    let label = client.name(bus, path);
    let enabled = client.state(bus, path).is_none_or(|state| state.enabled);
    MenuNode {
        bus: bus.to_string(),
        path: path.to_string(),
        role,
        label,
        enabled,
    }
}

fn find_menu_bar(client: &AtspiClient, pid: u32) -> Result<MenuNode, DriverError> {
    let (app_bus, app_path) = client.resolve_app(pid).map_err(|_| {
        rejected(
            "MENU_NOT_FOUND",
            "the application exposes no accessible menu bar",
        )
    })?;
    let mut budget = WalkBudget::new(MENU_MAX_NODES, MENU_MAX_DEPTH, 3_000);
    let cancel = AtomicBool::new(false);
    let mut stack: Vec<(String, String, u32)> = client
        .children(&app_bus, &app_path)
        .map_err(|_| {
            rejected(
                "MENU_NOT_FOUND",
                "the application exposes no accessible menu bar",
            )
        })?
        .into_iter()
        .take(MAX_CHILDREN_PER_NODE as usize)
        .rev()
        .map(|(bus, path)| (bus, path, 1))
        .collect();
    while let Some((bus, path, depth)) = stack.pop() {
        if budget.exhausted(&cancel) {
            break;
        }
        budget.visited += 1;
        let node = menu_node(client, &bus, &path);
        if node.role == "menu_bar" {
            return Ok(node);
        }
        if depth < budget.max_depth {
            if let Some(count) = client.child_count(&bus, &path) {
                if count > 0 && count as u32 <= MAX_CHILDREN_PER_NODE {
                    if let Ok(children) = client.children(&bus, &path) {
                        for (child_bus, child_path) in children.into_iter().rev() {
                            stack.push((child_bus, child_path, depth + 1));
                        }
                    }
                }
            }
        }
    }
    Err(rejected(
        "MENU_NOT_FOUND",
        "the application exposes no accessible menu bar",
    ))
}

fn menu_children(client: &AtspiClient, node: &MenuNode) -> Vec<MenuNode> {
    let Ok(children) = client.children(&node.bus, &node.path) else {
        return Vec::new();
    };
    children
        .into_iter()
        .take(MAX_CHILDREN_PER_NODE as usize)
        .map(|(bus, path)| menu_node(client, &bus, &path))
        .collect()
}

fn is_menu_role(role: &str) -> bool {
    matches!(
        role,
        "menu" | "menu_item" | "check_menu_item" | "radio_menu_item" | "tearoff_menu_item"
    )
}

/// Invoke a menu path through AT-SPI2 actions. Returns the action name.
pub(crate) fn invoke_menu(pid: u32, path: &[String]) -> Result<String, DriverError> {
    let client = AtspiClient::connect(1_000)?;
    let mut current = find_menu_bar(&client, pid)?;
    let mut visited = HashSet::new();
    visited.insert((current.bus.clone(), current.path.clone()));
    for (depth, label) in path.iter().enumerate() {
        let children = menu_children(&client, &current);
        let matches: Vec<MenuNode> = children
            .into_iter()
            .filter(|child| is_menu_role(&child.role))
            .filter(|child| {
                child.label.as_deref().is_some_and(|name| {
                    let cleaned = name.replace('&', "");
                    cleaned.trim() == label || name.trim() == label
                })
            })
            .collect();
        if matches.is_empty() {
            return Err(rejected("MENU_NOT_FOUND", "the menu path does not exist"));
        }
        if matches.len() > 1 {
            return Err(rejected("MENU_AMBIGUOUS", "the menu path is ambiguous"));
        }
        let next = matches
            .into_iter()
            .next()
            .ok_or_else(|| rejected("MENU_NOT_FOUND", "the menu path does not exist"))?;
        if !next.enabled {
            return Err(rejected("MENU_DISABLED", "the menu item is disabled"));
        }
        if depth + 1 == path.len() {
            let interfaces = client.interfaces(&next.bus, &next.path);
            if !interfaces
                .iter()
                .any(|name| name == "org.a11y.atspi.Action")
            {
                return Err(rejected(
                    "MENU_INVOKE_FAILED",
                    "the menu item exposes no action",
                ));
            }
            let action_index = client
                .actions(&next.bus, &next.path, &interfaces)
                .and_then(|names| {
                    names
                        .iter()
                        .position(|name| {
                            matches!(
                                name.to_ascii_lowercase().as_str(),
                                "click" | "activate" | "press"
                            )
                        })
                        .or(if names.is_empty() { None } else { Some(0) })
                })
                .unwrap_or(0);
            let action_name = client
                .actions(&next.bus, &next.path, &interfaces)
                .and_then(|names| names.get(action_index).cloned())
                .unwrap_or_else(|| "activate".to_string());
            let invoked: bool = client
                .call(
                    &next.bus,
                    &next.path,
                    "org.a11y.atspi.Action",
                    "DoAction",
                    &(action_index as i32,),
                )
                .map_err(|_| {
                    rejected("MENU_INVOKE_FAILED", "the menu action could not be invoked")
                })?;
            if !invoked {
                return Err(rejected(
                    "MENU_INVOKE_FAILED",
                    "the menu action was refused",
                ));
            }
            return Ok(action_name);
        }
        if !visited.insert((next.bus.clone(), next.path.clone())) {
            return Err(rejected("MENU_NOT_FOUND", "the menu path loops"));
        }
        current = next;
    }
    Err(rejected("MENU_NOT_FOUND", "the menu path does not exist"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_normalized_for_matching() {
        assert_eq!(normalize_role("Push Button"), "push_button");
        assert_eq!(normalize_role("  menu bar "), "menu_bar");
        assert_eq!(normalize_role("entry"), "entry");
        assert_eq!(normalize_role(""), "unknown");
        assert_eq!(role_name_from_number(42), "push_button");
        assert_eq!(role_name_from_number(9999), "role_9999");
    }

    #[test]
    fn state_bits_decode_enabled_selected_and_showing() {
        let state = parse_state(&[(1 << 8) | (1 << 23)]).unwrap();
        assert!(state.enabled);
        assert!(state.selected);
        assert!(!state.showing);
        let hidden = parse_state(&[1 << 25]).unwrap();
        assert!(!hidden.enabled);
        assert!(hidden.showing);
        assert!(parse_state(&[]).is_none());
    }

    #[test]
    fn query_matching_checks_role_and_label() {
        assert!(matches_query("", "push_button", None));
        assert!(matches_query("BUTTON", "push_button", None));
        assert!(matches_query("save", "push_button", Some("Save As")));
        assert!(!matches_query("cancel", "push_button", Some("Save")));
    }

    #[test]
    fn walk_budget_stops_on_max_elements_depth_and_timeout() {
        let cancel = AtomicBool::new(false);
        let mut budget = WalkBudget::new(1, 2, 10_000);
        assert!(!budget.exhausted(&cancel));
        budget.visited = budget.max_visited;
        assert!(budget.exhausted(&cancel));
        assert_eq!(budget.truncation_reason, Some("budget"));

        let mut shallow = WalkBudget::new(10, 1, 10_000);
        shallow.stop("max_depth");
        assert!(shallow.truncated);
        assert_eq!(shallow.truncation_reason, Some("max_depth"));

        let mut expired = WalkBudget::new(10, 1, 100);
        expired.timeout_ms = 0;
        assert!(expired.exhausted(&cancel));
        assert_eq!(expired.truncation_reason, Some("timeout"));

        let cancelled = AtomicBool::new(true);
        let mut live = WalkBudget::new(10, 1, 10_000);
        assert!(live.exhausted(&cancelled));
        assert_eq!(live.truncation_reason, Some("cancelled"));
    }
}
