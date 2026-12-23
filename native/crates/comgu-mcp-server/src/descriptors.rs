//! Core and Desktop tool descriptors published by `tools/list`.
//!
//! `read`, `view_image` and `find` are the exact v4.1.7 descriptors pinned in
//! `fixtures/pinned-core-descriptors.json` (extracted from the readonly wire
//! capture). The remaining Core tools are ported from the v4.1.7 source
//! definitions in `src/main/mcp/tools-core.ts` and
//! `src/main/codex/tool-specs.ts`. The Desktop tools `observe` and `computer`
//! are ported from the v4.1.7 source definitions in
//! `src/main/mcp/tools-desktop.ts` (with the shared argument helpers from
//! `src/main/mcp/kernel.ts` and the screenshot bounds from
//! `src/main/desktop/driver.ts`).

use crate::tools::{CoreTool, DesktopTool};
use serde_json::{Value, json};
use std::sync::OnceLock;

const PINNED_CORE: &str = include_str!("../fixtures/pinned-core-descriptors.json");

fn pinned() -> &'static Value {
    static PINNED: OnceLock<Value> = OnceLock::new();
    PINNED.get_or_init(|| serde_json::from_str(PINNED_CORE).expect("pinned Core descriptors"))
}

const APPLY_PATCH_LARK_GRAMMAR: &str = r#"start: begin_patch hunk+ end_patch
begin_patch: "*** Begin Patch" LF
end_patch: "*** End Patch" LF?

hunk: add_hunk | delete_hunk | update_hunk
add_hunk: "*** Add File: " filename LF add_line+
delete_hunk: "*** Delete File: " filename LF
update_hunk: "*** Update File: " filename LF change_move? change?

filename: /(.+)/
add_line: "+" /(.*)/ LF -> line

change_move: "*** Move to: " filename LF
change: (change_context | change_line)+ eof_line?
change_context: ("@@" | "@@ " /(.+)/) LF
change_line: ("+" | "-" | " ") /(.*)/ LF
eof_line: "*** End of File" LF

%import common.LF"#;

const APPLY_PATCH_DESCRIPTION: &str = "The `apply_patch` tool can be used to edit files. Pass the patch text as the `patch` string; everything else about the format below is unchanged.

The patch must match this grammar:

";

const APPLY_PATCH_ARGUMENT_DESCRIPTION: &str = "The patch text, from *** Begin Patch through *** End Patch, exactly as the grammar describes it.";

const WINDOWS_SHELL_GUIDANCE: &str = "Windows safety rules:
- Do not compose destructive filesystem commands across shells. Do not enumerate paths in PowerShell and then pass them to `cmd /c`, batch builtins, or another shell for deletion or moving. Use one shell end-to-end, prefer native PowerShell cmdlets such as `Remove-Item` / `Move-Item` with `-LiteralPath`, and avoid string-built shell commands for file operations.
- Before any recursive delete or move on Windows, verify the resolved absolute target paths stay within the intended workspace or explicitly named target directory. Never issue a recursive delete or move against a computed path if the final target has not been checked.
- When using `Start-Process` to launch a background helper or service, pass `-WindowStyle Hidden` unless the user explicitly asked for a visible interactive window. Use visible windows only for interactive tools the user needs to see or control.";

const EXEC_COMMAND_CMD_DESCRIPTION: &str = "Shell command to execute.";
const EXEC_COMMAND_CMDS_DESCRIPTION: &str = "Related commands in one shell session. Each gets labeled output and an exit code. Ordinary nonzero exits do not stop the batch; it returns the first nonzero exit code.";
const EXEC_COMMAND_WORKDIR_DESCRIPTION: &str =
    "Working directory for the command. Defaults to the turn cwd.";
const EXEC_COMMAND_TTY_DESCRIPTION: &str =
    "True allocates a PTY for the command; false or omitted uses plain pipes.";
const EXEC_COMMAND_YIELD_TIME_DESCRIPTION: &str = "Wait for exit or yield a running session. Default 500 ms for stateless Desktop, 10000 ms otherwise; range 250-30000 ms.";
const MAX_OUTPUT_TOKENS_DESCRIPTION: &str =
    "Output token budget. Defaults to 10000 tokens; larger requests may be capped by policy.";
const EXEC_COMMAND_SHELL_DESCRIPTION: &str =
    "Shell binary to launch. Defaults to the user's default shell.";
const WRITE_STDIN_DESCRIPTION: &str = "Send stdin or poll output; include terminal_handle if issued. For same-chat status only, send session_id, mode=status and status_handle. Unknown does not imply exit.";
const WRITE_STDIN_SESSION_ID_DESCRIPTION: &str = "From exec_command.";
const WRITE_STDIN_CHARS_DESCRIPTION: &str = "Bytes to send; empty polls.";
const WRITE_STDIN_YIELD_TIME_DESCRIPTION: &str =
    "Writes: 250-30000 ms. Empty polls: 5000-300000 ms, or until first output.";

const OBSERVE_DESCRIPTION: &str = "Look at the desktop without touching it. By default, returns a screenshot and foreground-window details where supported. what=windows lists windows; what=window inspects one; what=ui returns controls; wait_for waits for a title. Pass refs to computer click_ref/set_value and screenshot frameId with pixel coordinates. Window capture never focuses; a labeled visible-screen fallback may be occluded.";
const COMPUTER_DESCRIPTION: &str = "Run ordered desktop actions. Prefer refs from observe for app/sidebar navigation; refs do not require frameId. Pixel coordinate actions require frameId and target geometry is rechecked. verify waits for a postcondition. Capture and clipboard steps stay in the batch.";

const DEFAULT_SCREENSHOT_WIDTH: u32 = 1280;
const MAX_SCREENSHOT_WIDTH: u32 = 2560;
const DEFAULT_WINDOW_RESULTS: u32 = 60;
const MAX_WINDOW_RESULTS: u32 = 100;

fn exec_command_description() -> String {
    let base = "Runs a command in a PTY, returning output or a session ID for ongoing interaction.";
    if cfg!(windows) {
        format!("{base}\n\n{WINDOWS_SHELL_GUIDANCE}")
    } else {
        base.to_owned()
    }
}

fn exec_command_login_description() -> &'static str {
    if cfg!(windows) {
        "Load the shell profile. Defaults to false."
    } else {
        "True runs the shell with -l/-i semantics; false disables them. Defaults to true."
    }
}

fn unified_exec_output_schema() -> Value {
    json!({
        "type": "object",
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "properties": {
            "chunk_id": { "type": "string" },
            "wall_time_seconds": { "type": "number" },
            "exit_code": { "type": "number" },
            "session_id": { "type": "number", "description": "Pass to write_stdin." },
            "status_handle": { "type": "string", "format": "uuid", "description": "Same-chat status only." },
            "terminal_handle": { "type": "string", "format": "uuid", "description": "Private; pass to write_stdin." },
            "command_status": { "type": "string", "enum": ["running", "exited", "unknown"] },
            "original_token_count": { "type": "number", "description": "Estimate before truncation." },
            "output": { "type": "string", "description": "Possibly truncated." }
        },
        "required": ["wall_time_seconds", "output"],
        "additionalProperties": false
    })
}

fn apply_patch_descriptor() -> &'static Value {
    static VALUE: OnceLock<Value> = OnceLock::new();
    VALUE.get_or_init(|| {
        json!({
            "name": "apply_patch",
            "description": format!("{APPLY_PATCH_DESCRIPTION}{APPLY_PATCH_LARK_GRAMMAR}"),
            "inputSchema": {
                "type": "object",
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "properties": {
                    "patch": { "type": "string", "description": APPLY_PATCH_ARGUMENT_DESCRIPTION }
                },
                "required": ["patch"],
                "additionalProperties": false
            }
        })
    })
}

fn exec_command_descriptor() -> &'static Value {
    static VALUE: OnceLock<Value> = OnceLock::new();
    VALUE.get_or_init(|| {
        json!({
            "name": "exec_command",
            "description": exec_command_description(),
            "inputSchema": {
                "type": "object",
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "properties": {
                    "cmd": { "type": "string", "description": EXEC_COMMAND_CMD_DESCRIPTION },
                    "cmds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "maxItems": 20,
                        "description": EXEC_COMMAND_CMDS_DESCRIPTION
                    },
                    "workdir": { "type": "string", "description": EXEC_COMMAND_WORKDIR_DESCRIPTION },
                    "tty": { "type": "boolean", "description": EXEC_COMMAND_TTY_DESCRIPTION },
                    "yield_time_ms": { "type": "number", "description": EXEC_COMMAND_YIELD_TIME_DESCRIPTION },
                    "max_output_tokens": { "type": "number", "description": MAX_OUTPUT_TOKENS_DESCRIPTION },
                    "shell": { "type": "string", "description": EXEC_COMMAND_SHELL_DESCRIPTION },
                    "login": { "type": "boolean", "description": exec_command_login_description() }
                },
                "additionalProperties": false
            },
            "outputSchema": unified_exec_output_schema()
        })
    })
}

fn write_stdin_descriptor() -> &'static Value {
    static VALUE: OnceLock<Value> = OnceLock::new();
    VALUE.get_or_init(|| {
        json!({
            "name": "write_stdin",
            "description": WRITE_STDIN_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "properties": {
                    "session_id": { "type": "number", "description": WRITE_STDIN_SESSION_ID_DESCRIPTION },
                    "mode": { "type": "string", "const": "status", "description": "Omit except for status." },
                    "status_handle": { "type": "string", "format": "uuid", "description": "Required in status mode." },
                    "terminal_handle": { "type": "string", "format": "uuid", "description": "Private; echo for stdin/poll." },
                    "chars": { "type": "string", "description": WRITE_STDIN_CHARS_DESCRIPTION },
                    "yield_time_ms": { "type": "number", "description": WRITE_STDIN_YIELD_TIME_DESCRIPTION },
                    "max_output_tokens": { "type": "number", "description": MAX_OUTPUT_TOKENS_DESCRIPTION }
                },
                "required": ["session_id"],
                "additionalProperties": false
            },
            "outputSchema": unified_exec_output_schema()
        })
    })
}

fn window_id_schema() -> Value {
    json!({ "type": "integer", "minimum": 1, "maximum": 4294967295u32 })
}

fn image_coordinate_schema() -> Value {
    json!({ "type": "integer", "minimum": -100000, "maximum": 100000 })
}

fn mouse_button_schema() -> Value {
    json!({ "type": "string", "enum": ["left", "right", "middle"] })
}

fn point_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "x": image_coordinate_schema(),
            "y": image_coordinate_schema()
        },
        "required": ["x", "y"],
        "additionalProperties": false
    })
}

fn crop_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "x": { "type": "integer", "minimum": 0, "maximum": 100000 },
            "y": { "type": "integer", "minimum": 0, "maximum": 100000 },
            "width": { "type": "integer", "minimum": 1, "maximum": 100000 },
            "height": { "type": "integer", "minimum": 1, "maximum": 100000 }
        },
        "required": ["x", "y", "width", "height"],
        "additionalProperties": false
    })
}

fn computer_action_schema() -> Value {
    json!({
        "anyOf": [
            {
                "type": "object",
                "description": "Click a control by ref from observe.",
                "properties": {
                    "type": { "type": "string", "const": "click_ref" },
                    "ref": { "type": "string", "minLength": 1, "maxLength": 64 }
                },
                "required": ["type", "ref"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Set a text control’s value directly by ref.",
                "properties": {
                    "type": { "type": "string", "const": "set_value" },
                    "ref": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "text": { "type": "string", "maxLength": 20000 }
                },
                "required": ["type", "ref", "text"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Click at image coordinates.",
                "properties": {
                    "type": { "type": "string", "const": "click" },
                    "x": image_coordinate_schema(),
                    "y": image_coordinate_schema(),
                    "button": mouse_button_schema()
                },
                "required": ["type", "x", "y"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Double-click at image coordinates.",
                "properties": {
                    "type": { "type": "string", "const": "double_click" },
                    "x": image_coordinate_schema(),
                    "y": image_coordinate_schema(),
                    "button": mouse_button_schema()
                },
                "required": ["type", "x", "y"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Move the pointer.",
                "properties": {
                    "type": { "type": "string", "const": "move" },
                    "x": image_coordinate_schema(),
                    "y": image_coordinate_schema()
                },
                "required": ["type", "x", "y"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Press, follow the path, release.",
                "properties": {
                    "type": { "type": "string", "const": "drag" },
                    "path": {
                        "type": "array",
                        "items": point_schema(),
                        "minItems": 2,
                        "maxItems": 64
                    },
                    "button": mouse_button_schema()
                },
                "required": ["type", "path"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Scroll at a point.",
                "properties": {
                    "type": { "type": "string", "const": "scroll" },
                    "x": image_coordinate_schema(),
                    "y": image_coordinate_schema(),
                    "scroll_x": { "type": "integer", "minimum": -10000, "maximum": 10000 },
                    "scroll_y": { "type": "integer", "minimum": -10000, "maximum": 10000 }
                },
                "required": ["type", "x", "y"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Type text into whatever has focus.",
                "properties": {
                    "type": { "type": "string", "const": "type" },
                    "text": { "type": "string", "maxLength": 4000 }
                },
                "required": ["type", "text"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Press keys together, e.g. [\"ctrl\",\"s\"].",
                "properties": {
                    "type": { "type": "string", "const": "keypress" },
                    "keys": {
                        "type": "array",
                        "items": { "type": "string", "maxLength": 20 },
                        "minItems": 1,
                        "maxItems": 6
                    }
                },
                "required": ["type", "keys"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Bring a window to the front.",
                "properties": {
                    "type": { "type": "string", "const": "focus" },
                    "window": window_id_schema()
                },
                "required": ["type", "window"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Pause.",
                "properties": {
                    "type": { "type": "string", "const": "wait" },
                    "ms": { "type": "integer", "minimum": 0, "maximum": 10000 }
                },
                "required": ["type"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Return the clipboard text.",
                "properties": {
                    "type": { "type": "string", "const": "read_clipboard" }
                },
                "required": ["type"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Replace the clipboard text; pair with keypress ctrl+v to paste.",
                "properties": {
                    "type": { "type": "string", "const": "write_clipboard" },
                    "text": { "type": "string", "maxLength": 100000 }
                },
                "required": ["type", "text"],
                "additionalProperties": false
            }
        ]
    })
}

fn verification_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "until": {
                "type": "string",
                "enum": ["foreground", "window_exists", "window_closed", "ui_appears", "ui_disappears"]
            },
            "window": window_id_schema(),
            "match": { "type": "string", "minLength": 1, "maxLength": 300 },
            "role": { "type": "string", "minLength": 1, "maxLength": 100 },
            "timeout_ms": { "type": "integer", "minimum": 0, "maximum": 10000 },
            "capture": { "type": "string", "enum": ["on_change", "always", "never"] }
        },
        "required": ["until"],
        "additionalProperties": false
    })
}

fn observe_descriptor() -> Value {
    json!({
        "name": "observe",
        "title": "Look at the desktop",
        "description": OBSERVE_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "properties": {
                "what": {
                    "type": "string",
                    "enum": ["active", "windows", "window", "ui"],
                    "description": "Default active: the foreground window, its screenshot and its controls."
                },
                "window": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 4294967295u32,
                    "description": "Window id for what=window or what=ui."
                },
                "match": {
                    "type": "string",
                    "maxLength": 300,
                    "description": "Filter: title/process for windows, control name/role for ui."
                },
                "wait_for": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 300,
                    "description": "Wait until a window with this title substring exists."
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 60000,
                    "description": "With wait_for. Default 10000."
                },
                "screenshot": {
                    "type": "boolean",
                    "description": "Include a picture. Default true for active and window."
                },
                "max_width": {
                    "type": "integer",
                    "minimum": 320,
                    "maximum": MAX_SCREENSHOT_WIDTH,
                    "description": format!("Screenshot width. Default {DEFAULT_SCREENSHOT_WIDTH}.")
                },
                "max_elements": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_WINDOW_RESULTS,
                    "description": format!("Maximum controls or windows returned. Default {DEFAULT_WINDOW_RESULTS}.")
                }
            },
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": true
        }
    })
}

fn computer_descriptor() -> Value {
    let mut crop = crop_schema();
    crop["description"] = json!("Result crop in the input frame.");
    json!({
        "name": "computer",
        "title": "Control mouse and keyboard",
        "description": COMPUTER_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "properties": {
                "actions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 20,
                    "items": computer_action_schema()
                },
                "frameId": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Required for coordinate actions or captureCrop."
                },
                "verify": verification_schema(),
                "captureAfter": {
                    "type": "boolean",
                    "description": "Return a fresh screenshot after the actions. Default false."
                },
                "captureWindow": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 4294967295u32,
                    "description": "Result capture: this window."
                },
                "captureFull": {
                    "type": "boolean",
                    "description": "Result capture: all monitors."
                },
                "captureMaxWidth": {
                    "type": "integer",
                    "minimum": 320,
                    "maximum": MAX_SCREENSHOT_WIDTH,
                    "description": format!("Result capture width. Default {DEFAULT_SCREENSHOT_WIDTH}.")
                },
                "captureCrop": crop
            },
            "required": ["actions"],
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": true
        }
    })
}

fn desktop_descriptors() -> &'static (Value, Value) {
    static DESKTOP: OnceLock<(Value, Value)> = OnceLock::new();
    DESKTOP.get_or_init(|| (observe_descriptor(), computer_descriptor()))
}

/// Returns the published descriptor for one Core tool.
#[must_use]
pub fn descriptor(tool: CoreTool) -> Value {
    match tool {
        CoreTool::Read => pinned()["read"].clone(),
        CoreTool::ViewImage => pinned()["view_image"].clone(),
        CoreTool::Find => pinned()["find"].clone(),
        CoreTool::ApplyPatch => apply_patch_descriptor().clone(),
        CoreTool::ExecCommand => exec_command_descriptor().clone(),
        CoreTool::WriteStdin => write_stdin_descriptor().clone(),
    }
}

/// Returns the published descriptor for one Desktop tool.
#[must_use]
pub fn desktop_descriptor(tool: DesktopTool) -> Value {
    let (observe, computer) = desktop_descriptors();
    match tool {
        DesktopTool::Observe => observe.clone(),
        DesktopTool::Computer => computer.clone(),
    }
}
