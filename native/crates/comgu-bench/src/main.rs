//! Loopback latency bench for the native Core MCP server, backend, job store
//! and CLI startup. Run with `--release` for meaningful numbers.

mod cli_bench;
mod fixture;
mod http_client;
mod stats;

use cli_bench::{ControlServer, run_cli};
use comgu_files::{ReadRequest, SearchMode, SearchRequest};
use comgu_jobs::{EffectClass, JobStore, Mode, SubmitRequest};
use comgu_mcp_server::{
    CoreFeatures, EffectiveCapabilities, LiveContext, McpServer, McpServerConfig,
};
use fixture::{CORE_TOKEN, Fixture};
use http_client::{HttpClient, HttpOutcome};
use serde_json::{Value, json};
use stats::summarize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_RUNS: usize = 50;
const DEFAULT_WARMUP: usize = 3;

struct Options {
    runs: usize,
    warmup: usize,
    json: bool,
    only: Option<String>,
    fresh: bool,
    tmp: Option<PathBuf>,
    cli: Option<PathBuf>,
    no_cli: bool,
    list: bool,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        runs: DEFAULT_RUNS,
        warmup: DEFAULT_WARMUP,
        json: false,
        only: None,
        fresh: false,
        tmp: None,
        cli: None,
        no_cli: false,
        list: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => {
                let value = args.next().ok_or("--runs needs a value")?;
                options.runs = value.parse().map_err(|_| "--runs must be a number")?;
            }
            "--warmup" => {
                let value = args.next().ok_or("--warmup needs a value")?;
                options.warmup = value.parse().map_err(|_| "--warmup must be a number")?;
            }
            "--json" => options.json = true,
            "--fresh" => options.fresh = true,
            "--no-cli" => options.no_cli = true,
            "--list" => options.list = true,
            "--only" => {
                options.only = Some(args.next().ok_or("--only needs a value")?);
            }
            "--tmp" => {
                options.tmp = Some(PathBuf::from(args.next().ok_or("--tmp needs a value")?));
            }
            "--cli" => {
                options.cli = Some(PathBuf::from(args.next().ok_or("--cli needs a value")?));
            }
            "--help" | "-h" => {
                println!(
                    "usage: comgu-bench [--runs N] [--warmup N] [--json] [--fresh] [--only NAME] [--tmp DIR] [--cli PATH] [--no-cli] [--list]"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if options.runs == 0 {
        return Err("--runs must be at least 1".to_owned());
    }
    Ok(options)
}

struct ScenarioResult {
    name: String,
    status: String,
    runs: usize,
    median_ms: f64,
    p95_ms: f64,
    min_ms: f64,
    mean_ms: f64,
    max_ms: f64,
    ttfb_median_ms: f64,
    ttfb_p95_ms: f64,
    detail: String,
}

impl ScenarioResult {
    fn ok(
        name: &str,
        totals: &[f64],
        firsts: &[f64],
        detail: impl Into<String>,
    ) -> Self {
        let summary = summarize(totals);
        let first = summarize(firsts);
        Self {
            name: name.to_owned(),
            status: "ok".to_owned(),
            runs: summary.runs,
            median_ms: summary.median_ms,
            p95_ms: summary.p95_ms,
            min_ms: summary.min_ms,
            mean_ms: summary.mean_ms,
            max_ms: summary.max_ms,
            ttfb_median_ms: first.median_ms,
            ttfb_p95_ms: first.p95_ms,
            detail: detail.into(),
        }
    }

    fn status(name: &str, status: &str, detail: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            status: status.to_owned(),
            runs: 0,
            median_ms: 0.0,
            p95_ms: 0.0,
            min_ms: 0.0,
            mean_ms: 0.0,
            max_ms: 0.0,
            ttfb_median_ms: 0.0,
            ttfb_p95_ms: 0.0,
            detail: detail.into(),
        }
    }
}

enum Check {
    Any,
    Read {
        first: usize,
        last: usize,
        total: usize,
    },
    FindMatches(usize),
    Contains(&'static str),
}

enum Expect {
    Initialize,
    List {
        modern: bool,
        min_tools: usize,
    },
    ToolCall {
        check: Check,
    },
}

struct McpCase {
    name: &'static str,
    body: Value,
    headers: Vec<(&'static str, &'static str)>,
    expect: Expect,
}

fn mcp_cases() -> Vec<McpCase> {
    let call = |id: u64, name: &str, arguments: Value| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        })
    };
    let modern_meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    vec![
        McpCase {
            name: "initialize",
            body: json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "comgu-bench", "version": "1" }
                }
            }),
            headers: Vec::new(),
            expect: Expect::Initialize,
        },
        McpCase {
            name: "tools/list",
            body: json!({
                "jsonrpc": "2.0",
                "id": "list",
                "method": "tools/list",
                "params": {}
            }),
            headers: Vec::new(),
            expect: Expect::List {
                modern: false,
                min_tools: 8,
            },
        },
        McpCase {
            name: "tools/list_modern",
            body: json!({
                "jsonrpc": "2.0",
                "id": "list",
                "method": "tools/list",
                "params": { "_meta": modern_meta }
            }),
            headers: vec![
                ("Mcp-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "tools/list"),
            ],
            expect: Expect::List {
                modern: true,
                min_tools: 8,
            },
        },
        McpCase {
            name: "read_1k",
            body: call(11, "read", json!({ "paths": ["/project/small.txt"] })),
            headers: Vec::new(),
            expect: Expect::ToolCall {
                check: Check::Read {
                    first: 1,
                    last: 64,
                    total: 64,
                },
            },
        },
        McpCase {
            name: "read_64k",
            body: call(12, "read", json!({ "paths": ["/project/large.txt"] })),
            headers: Vec::new(),
            expect: Expect::ToolCall {
                check: Check::Read {
                    first: 1,
                    last: 4096,
                    total: 4096,
                },
            },
        },
        McpCase {
            name: "find_name",
            body: call(
                13,
                "find",
                json!({ "query": "file19", "path": "/project" }),
            ),
            headers: Vec::new(),
            expect: Expect::ToolCall {
                check: Check::FindMatches(10),
            },
        },
        McpCase {
            name: "find_content",
            body: call(
                14,
                "find",
                json!({ "query": "needle", "path": "/project", "mode": "content" }),
            ),
            headers: Vec::new(),
            expect: Expect::ToolCall {
                check: Check::FindMatches(10),
            },
        },
        McpCase {
            name: "exec_command_echo",
            body: call(15, "exec_command", json!({ "cmd": "echo comgu-bench" })),
            headers: Vec::new(),
            expect: Expect::ToolCall {
                check: Check::Contains("comgu-bench"),
            },
        },
        McpCase {
            name: "view_image",
            body: call(16, "view_image", json!({ "path": "/project/pic.png" })),
            headers: Vec::new(),
            expect: Expect::ToolCall { check: Check::Any },
        },
        McpCase {
            name: "apply_patch",
            body: call(
                17,
                "apply_patch",
                json!({
                    "patch": "*** Begin Patch\n*** Update File: /project/patch_target.txt\n@@\n alpha\n-beta\n+beta2\n gamma\n*** End Patch\n"
                }),
            ),
            headers: Vec::new(),
            expect: Expect::ToolCall { check: Check::Any },
        },
    ]
}

fn initial_live() -> LiveContext {
    LiveContext {
        capabilities: EffectiveCapabilities {
            browse: true,
            search: true,
            read: true,
            metadata: true,
            create: true,
            edit: true,
            move_file: true,
            delete_file: true,
            command: false,
            screen: true,
            control: true,
            clipboard_read: true,
            clipboard_write: true,
        },
        features: CoreFeatures {
            session: true,
            agents: true,
        },
    }
}

fn all_on_live() -> LiveContext {
    LiveContext {
        capabilities: EffectiveCapabilities {
            command: true,
            ..initial_live().capabilities
        },
        features: initial_live().features,
    }
}

enum Validation {
    Ok,
    NotWired(String),
    Invalid(String),
}

fn parse_rpc(outcome: &HttpOutcome) -> Result<Value, String> {
    if outcome.status != 200 {
        return Err(format!(
            "HTTP {} body={}",
            outcome.status,
            String::from_utf8_lossy(&outcome.body)
        ));
    }
    let content_type = outcome
        .headers
        .iter()
        .find(|(name, _)| name == "content-type")
        .map(|(_, value)| value.as_str())
        .unwrap_or("");
    if content_type.starts_with("text/event-stream") {
        let text = String::from_utf8_lossy(&outcome.body);
        let frames: Vec<&str> = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:").map(str::trim))
            .collect();
        if frames.len() != 1 {
            return Err(format!("expected one SSE data frame, got {}", frames.len()));
        }
        serde_json::from_str(frames[0]).map_err(|error| format!("bad SSE JSON: {error}"))
    } else {
        serde_json::from_slice(&outcome.body).map_err(|error| format!("bad JSON: {error}"))
    }
}

fn validate(rpc: &Value, expect: &Expect) -> Validation {
    if let Some(error) = rpc.get("error") {
        return Validation::Invalid(format!("JSON-RPC error: {error}"));
    }
    let Some(result) = rpc.get("result") else {
        return Validation::Invalid(format!("missing result: {rpc}"));
    };
    match expect {
        Expect::Initialize => {
            if result["protocolVersion"].is_string()
                && result["serverInfo"]["name"] == "chat-on-steroids-core"
            {
                Validation::Ok
            } else {
                Validation::Invalid(format!("unexpected initialize result: {result}"))
            }
        }
        Expect::List { modern, min_tools } => {
            let Some(tools) = result["tools"].as_array() else {
                return Validation::Invalid(format!("missing tools array: {result}"));
            };
            if tools.len() < *min_tools {
                return Validation::Invalid(format!(
                    "expected at least {min_tools} tools, got {}",
                    tools.len()
                ));
            }
            if *modern && result["resultType"] != "complete" {
                return Validation::Invalid(format!("missing modern resultType: {result}"));
            }
            Validation::Ok
        }
        Expect::ToolCall { check } => {
            if result["isError"] == true {
                let text = result["content"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                if text.starts_with("TOOL_UNAVAILABLE") {
                    return Validation::NotWired(text);
                }
                return Validation::Invalid(format!("tool error: {text}"));
            }
            let Some(content) = result["content"].as_array() else {
                return Validation::Invalid(format!("missing content: {result}"));
            };
            if content.is_empty() {
                return Validation::Invalid("empty content".to_owned());
            }
            let text = content[0]["text"].as_str().unwrap_or("");
            match check {
                Check::Any => Validation::Ok,
                Check::Read {
                    first,
                    last,
                    total,
                } => {
                    let needle = format!("lines {first}-{last} of {total}");
                    if text.contains(&needle) {
                        Validation::Ok
                    } else {
                        Validation::Invalid(format!("read header missing {needle:?}: {text}"))
                    }
                }
                Check::FindMatches(count) => {
                    let needle = format!("{count} matches");
                    if text.starts_with(&needle) {
                        Validation::Ok
                    } else {
                        Validation::Invalid(format!("find footer missing {needle:?}: {text}"))
                    }
                }
                Check::Contains(needle) => {
                    if text.contains(needle) {
                        Validation::Ok
                    } else {
                        Validation::Invalid(format!("output missing {needle:?}: {text}"))
                    }
                }
            }
        }
    }
}

fn run_mcp_case(
    client: &mut HttpClient,
    target: &str,
    case: &McpCase,
    fixture: &Fixture,
    options: &Options,
) -> ScenarioResult {
    let body = match serde_json::to_vec(&case.body) {
        Ok(body) => body,
        Err(error) => {
            return ScenarioResult::status(case.name, "error", format!("encode body: {error}"));
        }
    };
    let mut totals = Vec::with_capacity(options.runs);
    let mut firsts = Vec::with_capacity(options.runs);
    for index in 0..(options.warmup + options.runs) {
        if case.name == "apply_patch" {
            if let Err(error) = fixture.reset_patch_target() {
                return ScenarioResult::status(case.name, "error", error);
            }
        }
        let outcome = match client.send(target, &body, &case.headers) {
            Ok(outcome) => outcome,
            Err(error) => {
                return ScenarioResult::status(case.name, "error", format!("request: {error}"));
            }
        };
        let rpc = match parse_rpc(&outcome) {
            Ok(rpc) => rpc,
            Err(error) => return ScenarioResult::status(case.name, "error", error),
        };
        match validate(&rpc, &case.expect) {
            Validation::Ok => {}
            Validation::NotWired(message) => {
                return ScenarioResult::status(case.name, "not_wired", message);
            }
            Validation::Invalid(message) => {
                return ScenarioResult::status(case.name, "error", message);
            }
        }
        if index >= options.warmup {
            totals.push(outcome.total.as_secs_f64() * 1000.0);
            firsts.push(outcome.first_body.as_secs_f64() * 1000.0);
        }
    }
    let detail = if client.reconnects > 0 {
        format!("reconnects={}", client.reconnects)
    } else {
        String::new()
    };
    ScenarioResult::ok(case.name, &totals, &firsts, detail)
}

fn run_jobs(fixture: &Fixture, options: &Options) -> Vec<ScenarioResult> {
    let mut results = Vec::new();
    let mut store = match JobStore::open(&fixture.jobs_store_profile, Mode::CreateNew) {
        Ok(store) => store,
        Err(error) => {
            return vec![ScenarioResult::status(
                "job_store",
                "error",
                format!("open job store: {error:?}"),
            )];
        }
    };
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    };

    let mut totals = Vec::with_capacity(options.runs);
    let mut failure = None;
    for index in 0..(options.warmup + options.runs) {
        let request = SubmitRequest::new(format!("bench-{index}"), "bench", EffectClass::ReadOnly);
        let started = Instant::now();
        match store.submit(&request, now()) {
            Ok(_) => {
                if index >= options.warmup {
                    totals.push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            Err(error) => {
                failure = Some(format!("submit: {error:?}"));
                break;
            }
        }
    }
    results.push(match failure {
        Some(error) => ScenarioResult::status("job_submit", "error", error),
        None => ScenarioResult::ok("job_submit", &totals, &totals, ""),
    });

    let target = SubmitRequest::new("bench-status-target", "bench", EffectClass::ReadOnly);
    let job_id = match store.submit(&target, now()) {
        Ok(result) => result.job.id,
        Err(error) => {
            results.push(ScenarioResult::status(
                "job_status",
                "error",
                format!("seed job: {error:?}"),
            ));
            return results;
        }
    };
    let mut totals = Vec::with_capacity(options.runs);
    let mut failure = None;
    for index in 0..(options.warmup + options.runs) {
        let started = Instant::now();
        match store.get(&job_id) {
            Ok(Some(_)) => {
                if index >= options.warmup {
                    totals.push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            Ok(None) => {
                failure = Some("job disappeared".to_owned());
                break;
            }
            Err(error) => {
                failure = Some(format!("get: {error:?}"));
                break;
            }
        }
    }
    results.push(match failure {
        Some(error) => ScenarioResult::status("job_status", "error", error),
        None => ScenarioResult::ok("job_status", &totals, &totals, ""),
    });

    let mut totals = Vec::with_capacity(options.runs);
    let mut failure = None;
    for index in 0..(options.warmup + options.runs) {
        let started = Instant::now();
        match store.list(50) {
            Ok(_) => {
                if index >= options.warmup {
                    totals.push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            Err(error) => {
                failure = Some(format!("list: {error:?}"));
                break;
            }
        }
    }
    results.push(match failure {
        Some(error) => ScenarioResult::status("job_list", "error", error),
        None => ScenarioResult::ok("job_list", &totals, &totals, ""),
    });
    results
}

fn run_engine_cases(fixture: &Fixture, options: &Options) -> Vec<ScenarioResult> {
    let files = fixture.backend().files();
    let mut results = Vec::new();
    let mut totals = Vec::with_capacity(options.runs);
    let mut failure = None;
    for index in 0..(options.warmup + options.runs) {
        let started = Instant::now();
        match files.metadata("/project/small.txt") {
            Ok(meta) if meta.bytes == 1024 => {
                if index >= options.warmup {
                    totals.push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            Ok(meta) => {
                failure = Some(format!("unexpected metadata bytes {}", meta.bytes));
                break;
            }
            Err(error) => {
                failure = Some(error.message().to_owned());
                break;
            }
        }
    }
    results.push(match failure {
        Some(error) => ScenarioResult::status("engine_metadata_1k", "error", error),
        None => ScenarioResult::ok("engine_metadata_1k", &totals, &totals, ""),
    });

    for (name, path, lines) in [
        ("engine_read_1k", "/project/small.txt", 64usize),
        ("engine_read_64k", "/project/large.txt", 4096usize),
    ] {
        let mut totals = Vec::with_capacity(options.runs);
        let mut failure = None;
        for index in 0..(options.warmup + options.runs) {
            let request = ReadRequest {
                path: path.to_owned(),
                start_line: None,
                end_line: None,
                max_bytes: Some(256 * 1024),
            };
            let started = Instant::now();
            match files.read(request) {
                Ok(read) if read.total_lines == lines => {
                    if index >= options.warmup {
                        totals.push(started.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                Ok(read) => {
                    failure = Some(format!("unexpected line count {}", read.total_lines));
                    break;
                }
                Err(error) => {
                    failure = Some(error.message().to_owned());
                    break;
                }
            }
        }
        results.push(match failure {
            Some(error) => ScenarioResult::status(name, "error", error),
            None => ScenarioResult::ok(name, &totals, &totals, ""),
        });
    }

    for (name, mode, query, expected) in [
        ("engine_find_name", SearchMode::Name, "file19", 10usize),
        ("engine_find_content", SearchMode::Content, "needle", 10usize),
    ] {
        let mut totals = Vec::with_capacity(options.runs);
        let mut failure = None;
        for index in 0..(options.warmup + options.runs) {
            let request = SearchRequest {
                query: query.to_owned(),
                path: Some("/project".to_owned()),
                mode,
                include: None,
                exclude: None,
                case_sensitive: false,
                regex: false,
                max_results: None,
            };
            let started = Instant::now();
            match files.search(request) {
                Ok(result) if result.hits.len() == expected => {
                    if index >= options.warmup {
                        totals.push(started.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                Ok(result) => {
                    failure = Some(format!("unexpected hit count {}", result.hits.len()));
                    break;
                }
                Err(error) => {
                    failure = Some(error.message().to_owned());
                    break;
                }
            }
        }
        results.push(match failure {
            Some(error) => ScenarioResult::status(name, "error", error),
            None => ScenarioResult::ok(name, &totals, &totals, ""),
        });
    }
    results
}

fn run_cli_cases(
    cli: Option<&Path>,
    fixture: &Fixture,
    options: &Options,
) -> Vec<ScenarioResult> {
    let Some(cli) = cli else {
        return vec![
            ScenarioResult::status("cli_version", "not_run", "no CLI binary supplied"),
            ScenarioResult::status("cli_status", "not_run", "no CLI binary supplied"),
        ];
    };
    if !cli.is_file() {
        return vec![
            ScenarioResult::status(
                "cli_version",
                "not_run",
                format!("CLI binary not found: {}", cli.display()),
            ),
            ScenarioResult::status(
                "cli_status",
                "not_run",
                format!("CLI binary not found: {}", cli.display()),
            ),
        ];
    }
    let mut results = Vec::new();
    let mut totals = Vec::with_capacity(options.runs);
    let mut firsts = Vec::with_capacity(options.runs);
    let mut failure = None;
    for index in 0..(options.warmup + options.runs) {
        match run_cli(cli, &["version"]) {
            Ok(run) => {
                if run.code != Some(0)
                    || run.stdout != b"5.0.0-dev.0\n"
                    || !run.stderr.is_empty()
                {
                    failure = Some(format!(
                        "unexpected version output: code={:?} stdout={:?} stderr={:?}",
                        run.code,
                        String::from_utf8_lossy(&run.stdout),
                        String::from_utf8_lossy(&run.stderr)
                    ));
                    break;
                }
                if index >= options.warmup {
                    totals.push(run.total.as_secs_f64() * 1000.0);
                    firsts.push(run.first_output.as_secs_f64() * 1000.0);
                }
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    results.push(match failure {
        Some(error) => ScenarioResult::status("cli_version", "error", error),
        None => ScenarioResult::ok("cli_version", &totals, &firsts, ""),
    });

    let server = match ControlServer::start(&fixture.cli_profile, &fixture.cli_token) {
        Ok(server) => server,
        Err(error) => {
            results.push(ScenarioResult::status("cli_status", "error", error));
            return results;
        }
    };
    let profile = fixture.cli_profile.to_string_lossy().into_owned();
    let args = ["status", "--profile", profile.as_str(), "--json"];
    let mut totals = Vec::with_capacity(options.runs);
    let mut firsts = Vec::with_capacity(options.runs);
    let mut failure = None;
    for index in 0..(options.warmup + options.runs) {
        match run_cli(cli, &args) {
            Ok(run) => {
                if run.code != Some(0)
                    || run.stdout
                        != b"{\"runtime\":\"running\",\"lease\":\"held\",\"storage\":\"not_opened\"}\n"
                    || !run.stderr.is_empty()
                {
                    failure = Some(format!(
                        "unexpected status output: code={:?} stdout={:?} stderr={:?}",
                        run.code,
                        String::from_utf8_lossy(&run.stdout),
                        String::from_utf8_lossy(&run.stderr)
                    ));
                    break;
                }
                if index >= options.warmup {
                    totals.push(run.total.as_secs_f64() * 1000.0);
                    firsts.push(run.first_output.as_secs_f64() * 1000.0);
                }
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    server.stop();
    results.push(match failure {
        Some(error) => ScenarioResult::status("cli_status", "error", error),
        None => ScenarioResult::ok("cli_status", &totals, &firsts, ""),
    });
    results
}

fn default_cli_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = if cfg!(windows) {
        "comgu-v5-cli-foundation.exe"
    } else {
        "comgu-v5-cli-foundation"
    };
    let candidate = dir.join(name);
    candidate.is_file().then_some(candidate)
}

fn rustc_version() -> String {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    std::process::Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_owned())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn main() {
    let options = match parse_args() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("comgu-bench: {error}");
            std::process::exit(2);
        }
    };
    let cases = mcp_cases();
    if options.list {
        for case in &cases {
            println!("{}", case.name);
        }
        for name in [
            "engine_metadata_1k",
            "engine_read_1k",
            "engine_read_64k",
            "engine_find_name",
            "engine_find_content",
            "job_submit",
            "job_status",
            "job_list",
            "cli_version",
            "cli_status",
        ] {
            println!("{name}");
        }
        return;
    }
    let selected = |name: &str| {
        options
            .only
            .as_deref()
            .is_none_or(|filter| name.contains(filter))
    };
    let base = options.tmp.clone().unwrap_or_else(|| {
        std::env::var_os("COMGU_BENCH_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    });
    let fixture = match Fixture::new(&base) {
        Ok(fixture) => fixture,
        Err(error) => {
            eprintln!("comgu-bench: {error}");
            std::process::exit(1);
        }
    };
    let live = Arc::new(Mutex::new(initial_live()));
    let live_source = Arc::clone(&live);
    let config = match McpServerConfig::new(
        CORE_TOKEN,
        fixture::DESKTOP_TOKEN,
        fixture::SERVER_VERSION,
    ) {
        Ok(config) => config,
        Err(_) => {
            eprintln!("comgu-bench: invalid route tokens");
            std::process::exit(1);
        }
    };
    let server = match McpServer::new(
        config,
        move || *live_source.lock().unwrap(),
        fixture.backend().clone(),
    )
    .start()
    {
        Ok(server) => server,
        Err(error) => {
            eprintln!("comgu-bench: server start failed: {error}");
            std::process::exit(1);
        }
    };
    let target = format!("/mcp/core/{CORE_TOKEN}");
    let latch_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "comgu-bench", "version": "1" }
        }
    }))
    .unwrap_or_default();
    let mut latch_client = HttpClient::new(server.port(), true, false);
    let _ = latch_client.send(&target, &latch_body, &[]);
    *live.lock().unwrap() = all_on_live();
    let mut client = HttpClient::new(server.port(), options.fresh, true);
    let mut results = Vec::new();
    for case in &cases {
        if !selected(case.name) {
            continue;
        }
        results.push(run_mcp_case(&mut client, &target, case, &fixture, &options));
    }
    if selected("engine_") {
        results.extend(run_engine_cases(&fixture, &options));
    }
    if selected("job_") {
        results.extend(run_jobs(&fixture, &options));
    }
    if !options.no_cli && selected("cli_") {
        let cli = options.cli.clone().or_else(default_cli_path);
        results.extend(run_cli_cases(cli.as_deref(), &fixture, &options));
    }
    let cli_bytes = options
        .cli
        .clone()
        .or_else(default_cli_path)
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|meta| meta.len());
    drop(server);
    drop(fixture);

    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    if options.json {
        let rows: Vec<Value> = results
            .iter()
            .map(|result| {
                json!({
                    "name": result.name,
                    "status": result.status,
                    "runs": result.runs,
                    "median_ms": result.median_ms,
                    "p95_ms": result.p95_ms,
                    "min_ms": result.min_ms,
                    "mean_ms": result.mean_ms,
                    "max_ms": result.max_ms,
                    "ttfb_median_ms": result.ttfb_median_ms,
                    "ttfb_p95_ms": result.ttfb_p95_ms,
                    "detail": result.detail,
                })
            })
            .collect();
        let document = json!({
            "environment": {
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "debug_assertions": cfg!(debug_assertions),
                "rustc": rustc_version(),
                "runs": options.runs,
                "warmup": options.warmup,
                "fresh_connections": options.fresh,
                "cli_bytes": cli_bytes,
                "server_version": fixture::SERVER_VERSION,
                "timestamp_ms": timestamp_ms,
            },
            "results": rows,
        });
        println!("{}", serde_json::to_string_pretty(&document).unwrap_or_default());
    } else {
        println!(
            "comgu-bench os={} arch={} profile={} rustc={:?} runs={} warmup={} connection={} cli_bytes={}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            if cfg!(debug_assertions) { "debug" } else { "release" },
            rustc_version(),
            options.runs,
            options.warmup,
            if options.fresh { "fresh" } else { "auto" },
            cli_bytes.map_or_else(|| "none".to_owned(), |bytes| bytes.to_string()),
        );
        println!(
            "{:<20} {:<10} {:>4} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}  {}",
            "scenario", "status", "runs", "median_ms", "p95_ms", "min_ms", "mean_ms", "max_ms",
            "ttfb_med", "ttfb_p95", "detail"
        );
        for result in &results {
            println!(
                "{:<20} {:<10} {:>4} {:>10.3} {:>10.3} {:>10.3} {:>10.3} {:>10.3} {:>10.3} {:>10.3}  {}",
                result.name,
                result.status,
                result.runs,
                result.median_ms,
                result.p95_ms,
                result.min_ms,
                result.mean_ms,
                result.max_ms,
                result.ttfb_median_ms,
                result.ttfb_p95_ms,
                result.detail
            );
        }
    }
}
