//! Core tool descriptors published by `tools/list`.
//!
//! `read`, `view_image` and `find` are the exact v4.1.7 descriptors pinned in
//! `fixtures/pinned-core-descriptors.json` (extracted from the readonly wire
//! capture). The remaining Core tools are ported from the v4.1.7 source
//! definitions in `src/main/mcp/tools-core.ts`, `src/main/mcp/session-tool.ts`
//! and `src/main/codex/tool-specs.ts`.

use crate::tools::CoreTool;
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

fn workspace_scope_properties() -> Value {
    json!({
        "primaryRoot": { "type": "string", "minLength": 1, "description": "Primary approved root name." },
        "sharedRoots": {
            "type": "array",
            "items": { "type": "string", "minLength": 1 },
            "maxItems": 32,
            "description": "Additional approved root names."
        }
    })
}

fn apply_patch_descriptor() -> Value {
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
}

fn exec_command_descriptor() -> Value {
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
}

fn write_stdin_descriptor() -> Value {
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
}

fn session_descriptor() -> Value {
    json!({
        "name": "session",
        "title": "Recorded sessions",
        "description": "Search and read this app’s local recordings, including other and concurrently running chats. action=search lists the 30 newest sessions when query is omitted, or finds recordings containing a term. action=read requires session_id and returns exact user/assistant text plus compact tool headlines. Save update_cursor and pass it later to receive only activity not already read; pass a short T… reference as tool_call to inspect exact arguments and result.",
        "inputSchema": {
            "type": "object",
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["search", "read"],
                    "description": "search discovers recordings; read inspects one explicit recording."
                },
                "query": {
                    "type": "string",
                    "maxLength": 500,
                    "description": "search only. Omit to list the 30 newest recordings."
                },
                "session_id": {
                    "type": "string",
                    "minLength": 8,
                    "maxLength": 64,
                    "description": "read only. Exact id returned by search."
                },
                "include": {
                    "type": "array",
                    "items": { "type": "string", "enum": ["user", "assistant", "tools", "errors", "agents"] },
                    "minItems": 1,
                    "maxItems": 5,
                    "description": "read only. Defaults to user, assistant, tools, errors and agents."
                },
                "tool_call": {
                    "type": "string",
                    "pattern": "^T[0-9A-Z]+$",
                    "maxLength": 16,
                    "description": "read only. Expand one short session-local tool reference such as T2F."
                },
                "cursor": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 8000,
                    "description": "Opaque continuation, older-history, search-result or update checkpoint returned by this tool."
                }
            },
            "required": ["action"],
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

fn agents_descriptor() -> Value {
    json!({
        "name": "agents",
        "title": "Multi-agent run",
        "description": "Run ChatGPT workers. spawn always creates fresh worker chats for new parallel work; sleeping/terminal workers stay in this prime conversation’s durable history. message: prime→worker or worker→prime; messaging a sleeping worker revives that exact existing chat when a slot is free. Replies arrive on later tool results, so never poll. status shows this prime’s full worker history, including sleeping/revivable and terminal/non-revivable workers, even while no run is active. finish reports a worker result and normally puts it to sleep.",
        "inputSchema": {
            "type": "object",
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["spawn", "message", "status", "finish"],
                    "description": "What to do."
                },
                "context": {
                    "type": "string",
                    "maxLength": 4000,
                    "description": "spawn: shared instructions prepended to every task, e.g. repo, conventions, edit limits and validation."
                },
                "workspaceScope": {
                    "type": "object",
                    "properties": workspace_scope_properties(),
                    "required": ["primaryRoot", "sharedRoots"],
                    "additionalProperties": false,
                    "description": "spawn: immutable Run filesystem scope selected only by approved root names. Omit on a new run for no filesystem authority."
                },
                "workers": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 8,
                    "description": "spawn: fresh workers to create. Existing sleeping workers are never silently reused; revive one explicitly with message.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "label": {
                                "type": "string",
                                "maxLength": 60,
                                "description": "Short name shown to the user, e.g. \"Security\"."
                            },
                            "task": {
                                "type": "string",
                                "minLength": 1,
                                "maxLength": 4000,
                                "description": "This worker's job: objective, relevant files, constraints and expected handoff."
                            },
                            "workspaceScope": {
                                "type": "object",
                                "properties": workspace_scope_properties(),
                                "required": ["primaryRoot", "sharedRoots"],
                                "additionalProperties": false,
                                "description": "Optional subset of the Prime/Run scope by root name. Omit to inherit the full Run scope."
                            }
                        },
                        "required": ["task"],
                        "additionalProperties": false
                    }
                },
                "messages": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 16,
                    "description": "message: atomic batch; prefer this to one call per recipient.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "to": { "type": "string", "minLength": 1, "maxLength": 40, "description": "Recipient." },
                            "text": { "type": "string", "minLength": 1, "maxLength": 4000, "description": "What to say." }
                        },
                        "required": ["to", "text"],
                        "additionalProperties": false
                    }
                },
                "to": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 40,
                    "description": "message: one recipient; messaging a sleeping worker wakes it."
                },
                "text": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 4000,
                    "description": "message: what to say."
                },
                "result": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 4000,
                    "description": "finish: factual handoff under RESULT / CHANGES / VALIDATION / BLOCKERS."
                }
            },
            "required": ["action"],
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": true
        }
    })
}

/// Returns the published descriptor for one Core tool.
#[must_use]
pub fn descriptor(tool: CoreTool) -> Value {
    match tool {
        CoreTool::Read => pinned()["read"].clone(),
        CoreTool::ViewImage => pinned()["view_image"].clone(),
        CoreTool::Find => pinned()["find"].clone(),
        CoreTool::ApplyPatch => apply_patch_descriptor(),
        CoreTool::ExecCommand => exec_command_descriptor(),
        CoreTool::WriteStdin => write_stdin_descriptor(),
        CoreTool::Session => session_descriptor(),
        CoreTool::Agents => agents_descriptor(),
    }
}
