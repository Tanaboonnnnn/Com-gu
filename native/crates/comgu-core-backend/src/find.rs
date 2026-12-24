//! `find` tool execution over the approved-root File engine search.
//!
//! Mirrors the v4.1.7 `find` result text: `path` for name hits,
//! `path:line: text` for content hits, then the scanned/elapsed/returned
//! footer. Regex content search is compiled and bounded by the engine itself.

use std::sync::Arc;

use comgu_files::{
    ApprovedRoots, FileEngine, MAX_CONTENT_FILE_BYTES, SearchMode, SearchRequest, SearchStop,
};
use comgu_mcp_server::ToolOutcome;

use crate::args::{FindArgs, FindMode};
use crate::format::format_bytes;

pub(crate) fn execute_find(
    engine: &FileEngine<Arc<ApprovedRoots>>,
    args: &FindArgs,
) -> ToolOutcome {
    let mode = match args.mode {
        FindMode::Name => SearchMode::Name,
        FindMode::Content => SearchMode::Content,
    };
    let request = SearchRequest {
        query: args.query.clone(),
        path: args.path.clone(),
        mode,
        include: args.include.clone(),
        exclude: args.exclude.clone(),
        case_sensitive: args.case_sensitive,
        regex: args.regex,
        max_results: args.max_results,
    };
    let result = match engine.search(request) {
        Ok(result) => result,
        Err(error) => return ToolOutcome::error(error.message().to_owned()),
    };
    if mode == SearchMode::Content
        && result.hits.is_empty()
        && result.stopped_because == Some(SearchStop::Size)
    {
        return ToolOutcome::error(format!(
            "File was not searched: content search skips files over {}. Narrow it with read start_line/end_line.",
            format_bytes(MAX_CONTENT_FILE_BYTES as u64)
        ));
    }
    let hits: Vec<String> = result
        .hits
        .iter()
        .map(|hit| match (&hit.line, &hit.text) {
            (Some(line), Some(text)) => format!("{}:{}: {}", hit.path, line, text),
            _ => hit.path.clone(),
        })
        .collect();
    let reason = result
        .stopped_because
        .map(|stop| {
            let label = match stop {
                SearchStop::Limit => "limit",
                SearchStop::Time => "time",
                SearchStop::Files => "files",
                SearchStop::Size => "size",
            };
            format!("\ntruncated: {label}")
        })
        .unwrap_or_default();
    let content_limit = if mode == SearchMode::Content {
        format!(
            "\ncontent_file_limit: {}",
            format_bytes(MAX_CONTENT_FILE_BYTES as u64)
        )
    } else {
        String::new()
    };
    let meta = format!(
        "\n\nfiles_scanned: {}\nelapsed_ms: {}\nresults_returned: {}{content_limit}{reason}",
        result.files_scanned,
        result.elapsed_ms,
        hits.len()
    );
    if hits.is_empty() {
        ToolOutcome::text(format!("No matches{meta}"))
    } else {
        ToolOutcome::text(format!("{} matches\n{}{meta}", hits.len(), hits.join("\n")))
    }
}
