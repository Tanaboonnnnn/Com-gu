# Resource bounds

Storage and memory bounds across the v5 native crates. Every row names the
constant or check, where it is enforced, and the test that covers it. Values
are defaults or hard ceilings; where a caller can configure a value, the
supported range is listed. Bounds are fail-closed: an over-limit input is
refused or truncated with an explicit marker, never silently accepted.

No bound in this document changes wire behavior or public APIs. The audit
added missing tests for existing bounds, added the `MAX_CAPTURES` bound and
`MAX_SESSIONS` off-by-one fix in `comgu-cua-driver`, and made the route token
parser enforce its file-size bound directly.

## Durable job store (`comgu-jobs`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `MAX_JOBS` | 100,000 rows | `JobStore::submit` refuses `next_seq` outside `1..=MAX_JOBS` with `JobError::CapacityExceeded`; `recover` refuses more than `MAX_JOBS` running rows | `store::tests::store_capacity_is_bounded_by_max_jobs` |
| `SQLITE_ROW_BYTES` | 128 KiB | `SQLITE_LIMIT_LENGTH` on the store and activity-reader connections | `store::tests::store_caps_the_sqlite_row_length`, `activity::tests::page_limit_is_clamped_to_the_activity_bound` |
| `MAX_RECOVERY_BATCH` | 1,024 rows per call | `expire_timeouts` query `LIMIT`; repeated ticks drain the rest | `store::tests::timeout_expiry_processes_at_most_one_recovery_batch_per_call` |
| `MAX_PAYLOAD_BYTES` | 64 KiB | `SubmitRequest::validate`; `decode_job` rejects larger stored blobs | `model::tests::submit_request_validation_enforces_bounds` |
| `MAX_DETAIL_BYTES` | 4,096 bytes | `bound_detail` truncates on a UTF-8 boundary; `decode_job` rejects larger stored text | `model::tests::detail_and_outcome_code_bounds_keep_valid_utf8` |
| `MAX_ID_BYTES`, `MAX_IDEMPOTENCY_KEY_BYTES`, `MAX_KIND_BYTES`, `MAX_OUTCOME_CODE_BYTES` | 64 / 512 / 128 / 64 bytes | `valid_id`, `valid_key`, `sanitize_code`, `decode_job` | `model::tests::submit_request_validation_enforces_bounds`, `detail_and_outcome_code_bounds_keep_valid_utf8` |
| `MAX_ATTEMPTS`, `MAX_TIMEOUT_MS` | 8 attempts, 24 h | `SubmitRequest::validate`, schema `CHECK` constraints | `model::tests::submit_request_validation_enforces_bounds` |
| `MAX_LIST` | 1,000 rows | `JobStore::list` clamps `1..=MAX_LIST` | `store::tests::list_returns_recent_jobs_bounded` |
| `MAX_CONCURRENT`, `MAX_LEASE_MS`, `MAX_POLL_MS`, `MAX_SHUTDOWN_GRACE_MS` | 64 workers, 1 h lease, 60 s poll, 60 s grace | `RuntimeConfig::validate` | `runtime::tests::runtime_invalid_config_and_handlers` |

The store has no row deletion or compaction: growth is bounded by `MAX_JOBS`
and per-row byte ceilings, not by a retention sweep. `MAX_JOBS` is a hard
capacity refusal, not a silent eviction.

## Activity history (`comgu-jobs::activity`, `comgu-activity`, `comgu-local-control`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `ACTIVITY_PAGE_LIMIT` | 100 entries | `ActivityReader::list` and `comgu_activity::list` clamp `1..=100`; fetch `limit + 1` to set `truncated` | `activity::tests::page_is_bounded_and_reports_truncation`, `running_jobs_take_the_page_before_history`, `page_limit_is_clamped_to_the_activity_bound`; `comgu-activity` `list_clamps_the_page_limit` |
| `ACTIVITY_PREVIEW_BYTES` | 160 bytes | SQL `substr(payload, 1, 161)` plus `preview_text` truncation | `activity::tests::list_orders_running_first_then_history_newest_finished` |
| `ACTIVITY_COMMAND_LIMIT` | 32 KiB | `comgu_activity::command_text` truncates on a character boundary and sets `command_truncated` | `comgu-activity` `command_text_is_bounded_on_a_character_boundary` |
| `ACTIVITY_OUTPUT_LIMIT` | 4,096 bytes | Detail output comes from the bounded job `outcome_detail` | `comgu-activity` `list_and_detail_map_the_fixture_store` |
| `ACTIVITY_REPLY_LIMIT` | 256 KiB | Local-control activity reply encoder/decoder refuses larger frames | `comgu-local-control` `activity::tests::list_and_detail_round_trip_through_the_bounded_envelope`, `malformed_truncated_trailing_and_oversized_replies_are_refused` |

## Lifecycle log (`comgu-core-runtime::log`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `DEFAULT_LOG_LIMIT_BYTES` | 64 KiB | `BoundedLog::open` default | `log::tests::log_file_stays_within_its_limit_and_rotates`; runtime `tests/loopback.rs` asserts `core.log <= 64 KiB` |
| Log limit range | 1 KiB ..= 1 MiB | `BoundedLog::open` clamps the configured limit | `log::tests::log_limit_is_clamped_to_the_supported_range` |
| `MAX_EVENT_BYTES`, `MAX_DETAIL_BYTES` | 48 / 160 bytes | `sanitize` replaces control characters and truncates | `log::tests::lines_are_sanitized_and_bounded` |
| Rotation | truncate to `log_rotated` marker | `try_event` truncates before a line would exceed the limit | `log::tests::log_file_stays_within_its_limit_and_rotates` |

The log file is private (`0600` on Unix) and never follows a symlink
(`log::tests::log_file_is_private_and_never_follows_a_symlink`).

## Exec output buffers (`comgu-exec`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `OUTPUT_LIMIT_BYTES` | 1 MiB | `HeadTailBuffer` keeps half head, half rolling tail, counts omitted bytes | `text::tests::head_tail_buffer_keeps_head_and_tail_and_counts_omissions`, `head_tail_buffer_handles_oversized_chunks`; e2e `leaks::tests::large_output_is_bounded_by_the_ring_and_token_truncation` |
| `DEFAULT_MAX_OUTPUT_TOKENS`, `MAX_OUTPUT_TOKENS_CEILING` | 10,000 / 262,144 tokens | `ExecOutput::model_max_tokens` clamps requested tokens; middle-cut truncation with warning header | `text::tests::token_truncation_matches_the_v4_middle_cut`; e2e `large_output_is_bounded_by_the_ring_and_token_truncation` |
| `ExecConfig::max_sessions` | 1 ..= 64 | `ExecManager::from_owner_proof` refuses out-of-range config | `tests/confinement.rs::invalid_exec_config_bounds_are_rejected_at_construction`; e2e `leaks::tests::session_table_is_bounded_by_max_sessions` |
| `ExecConfig::output_limit` | 4 KiB ..= 4 MiB | `ExecManager::from_owner_proof` refuses out-of-range config | `tests/confinement.rs::invalid_exec_config_bounds_are_rejected_at_construction` |
| `JOB_SUMMARY_BYTES`, `JOB_DETAIL_BYTES` | 2,048 / 4,096 bytes | Job summary buffer and `job_completion` detail bound | e2e `leaks::tests::large_output_is_bounded_by_the_ring_and_token_truncation` asserts detail `<= 4096` |
| `MAX_COMMANDS`, `MAX_COMMAND_BYTES`, `MAX_WORKDIR_BYTES`, `MAX_CHARS_BYTES` | 20 / 64 KiB / 4,096 / 64 KiB | `parse_exec_command_args`, `parse_write_stdin_args`, `parse_command_line` | `args::tests::exec_command_requires_exactly_one_of_cmd_or_cmds`, `exec_command_rejects_unknown_properties_and_bad_types`, `write_stdin_status_mode_rules_are_enforced` |

## Terminal ring (`comgu-terminal`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `DEFAULT_OUTPUT_LIMIT` | 1 MiB | `Limits::default`; `OutputBuffer` ring drops oldest bytes and reports `omitted` / `dropped_total` | `tests::output_limit_bounds_and_reports_omissions`, `noisy_child_does_not_block_on_bounded_output`, `limits_validate_the_ring_and_input_bounds` |
| Output limit range | 4 KiB ..= 4 MiB | `Limits::validate` refuses out-of-range values | `tests::command_contract_rejects_unscoped_or_malformed_commands`, `limits_validate_the_ring_and_input_bounds` |
| `DEFAULT_MAX_SESSIONS` | 64 | `Limits::validate`; `TerminalEngine::create_session` returns `CapacityExhausted` | `tests::capacity_is_bounded_and_released_on_close` |
| `DEFAULT_MAX_READ_BYTES` | 64 KiB | `read_output` / `wait_output` refuse larger reads | `tests::output_limit_bounds_and_reports_omissions` |
| `DEFAULT_MAX_INPUT_BYTES`, `MAX_INPUT_BYTES` | 64 KiB default, 1 MiB ceiling | `Limits::validate`; `send_input` returns `InputTooLarge` | `tests::resize_input_limits_and_wait_timeouts`, `limits_validate_the_ring_and_input_bounds` |
| `MAX_PRINCIPAL_BYTES`, `MAX_OWNERS` | 128 bytes, 256 owners | `register_owner` refuses longer principals and excess owners | `tests::command_contract_rejects_unscoped_or_malformed_commands` |

## MCP request limits (`comgu-mcp-server`, `comgu-gemini-gateway`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `comgu-mcp-server` `HEADER_LIMIT` | 8 KiB | `http::read_head_with`; server answers `431 headers_too_large` | `tests/loopback.rs::oversized_request_head_is_refused_with_431` |
| `comgu-mcp-server` `DEFAULT_BODY_LIMIT` | 8 MiB | `read_body_with_leftover` for `Content-Length` and chunked framing; server answers `413 payload_too_large` | `tests/loopback.rs::bounded_body_reading_for_content_length_and_chunked_requests`, `small_body_limit_applies_to_both_framings` |
| `comgu-mcp-server` `CHUNK_LINE_LIMIT`, `TRAILER_LIMIT`, `DRAIN_LIMIT` | 1,024 / 8 KiB / 64 MiB | Chunk framing parser and bounded post-response drain | `bounded_body_reading_for_content_length_and_chunked_requests` (malformed/ambiguous framing); `DRAIN_LIMIT` has no dedicated test |
| `x-request-id` | 1..=100 ASCII alphanumeric/`_`/`-` | `request_id::normalize_request_id` | `tests/loopback.rs::request_id_normalization_over_loopback` |
| Gateway `HEAD_LIMIT` | 16 KiB | `http::read_head`; gateway answers `431 headers_too_large` | `tests/oauth_flow.rs::http_head_and_mcp_body_limits_are_enforced` |
| Gateway `OAUTH_BODY_LIMIT` | 8 KiB | `http::read_body` on non-`/mcp` paths; answers `400 invalid_request` | `tests/oauth_flow.rs::grouped_pin_retry_form_and_http_limits` |
| Gateway `MCP_BODY_LIMIT` | 64 KiB | `http::read_body` on `/mcp`; answers `413 payload_too_large` | `tests/oauth_flow.rs::http_head_and_mcp_body_limits_are_enforced` |
| Gateway `MAX_TARGET_BYTES` | 4,096 bytes | `handle_request` refuses longer targets with `404 not_found` | `tests/oauth_flow.rs::http_head_and_mcp_body_limits_are_enforced` |
| Gateway chunk framing | `CHUNK_LINE_LIMIT` 1,024, `TRAILER_LIMIT` 8 KiB | `http::read_chunked` refuses oversized chunk bodies and malformed chunk lines | `tests/oauth_flow.rs::http_head_and_mcp_body_limits_are_enforced` |

## Image decode limits (`comgu-image`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `MAX_VIEW_IMAGE_WIRE_BYTES` | 8 MiB | Wire budget for base64 image plus JSON metadata | `tests::transport_budget_fits_the_wire_envelope` |
| `MAX_VIEW_IMAGE_WIRE_OVERHEAD` | 64 KiB | Reserved metadata budget | `tests::transport_budget_fits_the_wire_envelope` |
| `MAX_VIEW_IMAGE_BYTES` | 6,242,304 bytes | `view_image` refuses larger files before reading; `read_bytes` budget | `tests/validation.rs::view_image_refuses_files_over_the_transport_ceiling` |
| `MAX_IMAGE_BYTES` | 8 MiB | Generic image file ceiling; compile-time relation to the view ceiling | `tests::transport_budget_fits_the_wire_envelope`, `decoded_dimension_and_byte_ceilings_are_exact` |
| `MAX_DECODED_IMAGE_PIXELS` | 16,777,216 pixels | `check_dimensions` on every format decoder | `tests::decoded_dimension_and_byte_ceilings_are_exact`; `tests/validation.rs::structurally_plausible_but_undecodable_images_are_rejected` (8192×8192 geometry) |
| `MAX_DECODED_IMAGE_BYTES` | 64 MiB | Per-format decoder output-buffer and memory limits | `tests::decoded_dimension_and_byte_ceilings_are_exact`; `tests/validation.rs::valid_images_decode_for_every_supported_format` |

## SQLite projections (`comgu-storage`, `comgu-gemini-receipts`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `MAX_ROWS` | 100,000 rows | `SqliteProjection::save` and `read_rows` | `tests::row_scan_keeps_the_existing_row_and_identity_byte_caps`, `limits_whole_snapshot_before_deleting_last_proven_state` |
| `MAX_SNAPSHOT_TEXT_BYTES` | 8 MiB | `save` and `read_rows` cumulative identity-byte budget | `tests::row_scan_keeps_the_existing_row_and_identity_byte_caps`, `limits_whole_snapshot_before_deleting_last_proven_state` |
| `SQLITE_ROW_BYTES` | 64 KiB | `SQLITE_LIMIT_LENGTH` on the projection connection | `tests::open_sets_the_sqlite_row_length_limit` |
| `MAX_SNAPSHOT_ROW_BYTES` | 4,096 bytes | `load_receipt_snapshot` requires a preconfigured SQLite length limit `<= 4096` | `gemini_receipt_sql::tests::snapshot_requires_current_transaction_and_preconfigured_value_limit`, `snapshot_rejects_a_blob_inserted_before_the_length_limit` |
| `MAX_RECEIPTS`, `MAX_ACTIVE`, `RETENTION_MS` | 1,024 receipts, 8 active, 7 days | `comgu-gemini-receipts` registry refuses new rows past capacity; terminal rows expire after retention | `comgu-gemini-receipts` `tests/rules.rs::storage_bound_observes_retained_receipts_and_rejects_oversized_reload`, `retention_horizon_preserves_boundary_and_never_auto_replays_a_known_retry` |
| `MAX_PERSISTED_IDENTITY_BYTES` | 16,000 bytes | `comgu-core::run_store` and storage row decode | `comgu-storage` `tests::row_scan_keeps_the_existing_row_and_identity_byte_caps` |

## Gateway token store and route records (`comgu-gemini-gateway`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `STATE_MAX_BYTES` | 65,536 bytes | `PairingStore::load` uses `read_bounded`; `save` refuses larger serialized state; Windows/Linux owner records use the same bound | `state::tests::oversized_state_and_bounded_reads_are_refused`, `state::tests::state_size_bound_fits_eight_accounts_with_maximum_redirects` |
| `MAX_ACCOUNTS` | 8 paired accounts | `window_open`, `arm_locked`, `exchange_at_epoch` and `owner_pair` refuse a ninth account with `AccountLimit` | `state::tests::account_cap_refuses_arming_registration_and_ninth_exchange`, `state::tests::manual_rearm_adds_accounts_until_cap`; `tests/oauth_flow.rs::multi_account_cap_refuses_ninth_exchange_and_owner_arm` |
| `MAX_CLIENTS` | 16 client registrations | `register_at_epoch` and `owner_pair` refuse new clients past the bound; `validate_state` rejects larger persisted collections | `state::tests::state_size_bound_fits_eight_accounts_with_maximum_redirects`, `state::tests::account_cap_refuses_arming_registration_and_ninth_exchange` |
| `PIN_MAX_BYTES` | 512 bytes | `pin_digest` returns an empty digest for longer PINs, so they never match | `state::tests::wrong_pin_locks_after_five_attempts` |
| Token persistence | SHA-256 digests only | `State` stores digests and expiries per client; plaintext tokens exist only in the loopback token response | `state::tests::exchange_persists_complete_token_digests`, `state::tests::refresh_rotates_tokens_and_extends_expiry`; `tests/oauth_flow.rs::tokens_never_appear_in_logs_or_state_and_files_are_private` |
| Pairing/code/access/refresh/confirmation TTLs | 5 min / 90 s / 15 min / 30 days / 2 min | `State` expiry checks and `window_open` | `state::tests::expired_refresh_is_reported_and_missing_tokens_are_distinct`, `state::tests::manual_rearm_adds_accounts_until_cap`, `state::tests::incomplete_windows_and_codes_are_not_approvable` |
| `ROUTE_RECORD_MAX_BYTES` | 4,096 bytes | `RouteRecord::parse`, `parse_zrok_route`, `parse_zrok_resume`; gateway reads route/resume files with `read_bounded` | `issuer::tests::route_records_reject_oversized_bytes` |
| `HANDSHAKE_LOG_MAX_BYTES` | 16,384 bytes | `HandshakeLog::record` truncates the file before appending when it exceeds the bound | `status::tests::log_truncates_when_it_exceeds_the_bound`, `log_truncates_and_appends_ndjson` |

## Route token file and gateway proxy (`comgu-core-runtime`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `mcp-routes.json` `MAX_FILE_BYTES` | 1,024 bytes | `read_private` checks file size on Unix and Windows; `parse` also refuses larger byte slices | `tokens::tests::parse_rejects_bodies_over_the_file_bound`, `load_refuses_unsafe_or_corrupt_files` |
| `TOKEN_LEN` | 43 base64url characters | `token_field` requires exactly 43 base64url characters; three distinct tokens | `tokens::tests::parse_accepts_only_the_exact_three_token_shape`, `encode_token_is_43_base64url_characters` |
| Route token file privacy | `0600`, owner-only, no symlink/reparse | `read_private` / `create` on Unix; reparse-point and symlink refusal on Windows | `tokens::tests::load_or_create_writes_one_private_file_and_reuses_it`, `load_refuses_unsafe_or_corrupt_files` |
| `MAX_RESPONSE_HEAD_BYTES` | 64 KiB | `read_response` refuses a larger upstream response head and returns `502` | `gateway::tests::proxy_refuses_oversized_response_head_and_body` |
| `MAX_RESPONSE_BODY_BYTES` | 16 MiB | `read_response` refuses a declared or streamed larger body and returns `502` | `gateway::tests::proxy_refuses_oversized_response_head_and_body` |
| Forwarded header value | 1,024 bytes, no control characters | `valid_header_value` | `gateway::tests::proxy_forwards_only_safe_mcp_headers_and_parses_the_response` |

## Local control channel (`comgu-local-control`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `FRAME_LIMIT` | 16 KiB | Request frame parser refuses larger frames | `host::tests::unauthenticated_malformed_oversize_and_unknown_frames_are_refused` |
| `STATUS_REPLY_LIMIT`, `STATUS_VERSION_LIMIT` | 256 / 64 bytes | Status reply reader and decoder | `status_client::tests::truncated_trailing_and_over_limit_replies_never_report_health`, `bounded_reply_reader_accepts_chunked_health_and_refuses_oversize` |
| `STATE_REPLY_LIMIT` | 16 KiB | State reply encoder falls back to a bounded error; decoder refuses larger replies | `state::tests::state_replies_round_trip_through_the_bounded_envelope`, `malformed_truncated_trailing_and_oversized_replies_are_refused`, `oversized_encoded_state_falls_back_to_a_bounded_error_reply` |
| State field bounds | `MAX_ERROR_BYTES` 128, `MAX_NAME_BYTES` 64, `MAX_DETAIL_BYTES` 160, `MAX_PATH_BYTES` 4,096, `MAX_ROOTS` 256, `MAX_TOOLS_PER_SURFACE` 16, `MAX_JOBS` 1,024, `MAX_SESSIONS` 1,024, `MAX_OUTPUT_BYTES` 64 MiB, `MAX_LOG_BYTES` 64 MiB | State reply validation | `state::tests::settings_summary_validation_refuses_bad_admission_roots_and_bounds`, `tools_state_validation_refuses_unknown_surfaces_duplicates_and_bad_names`, `connections_state_validation_refuses_unknown_channels_states_and_details` |
| `ACTIVITY_REPLY_LIMIT` | 256 KiB | Activity reply encoder/decoder | `activity::tests::list_and_detail_round_trip_through_the_bounded_envelope`, `malformed_truncated_trailing_and_oversized_replies_are_refused` |

## CUA driver, adapter and lifecycle (`comgu-cua-driver`, `comgu-cua-adapter`, `comgu-cua-lifecycle`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `MAX_SESSIONS` | 64 sessions | `SessionStore::start` / `ensure_active` refuse new labels at the limit with `SESSION_LIMIT` (fixed off-by-one) | `ops::tests::session_store_is_bounded_by_max_sessions` |
| `MAX_CAPTURES` | 256 capture geometries | `CaptureStore::record` evicts the oldest `(session, target)` entry past the bound | `ops::tests::capture_store_evicts_the_oldest_entry_past_the_bound` |
| `MAX_SNAPSHOTS` | 16 snapshots | `SnapshotStore::store` pops the oldest snapshot; stale tokens return `STALE_ELEMENT_TOKEN` | `ops::tests::snapshot_tokens_resolve_and_expire` |
| `MAX_CAPTURE_BASE64` | 5,500,000 characters | `finalize_capture` refuses larger encoded captures | `ops::tests::ops_preserves_applied_semantics` (capture path), `lib.rs` scaling tests |
| Payload bounds | `MAX_TEXT_CHARS` 4,000, `MAX_CLIPBOARD_WRITE_CHARS` 100,000, `MAX_CLIPBOARD_READ_CHARS` 64,000, `MAX_WAIT_MS` 10,000, `MAX_DRAG_DURATION_MS` 10,000, `MAX_DRAG_STEPS` 200, `MAX_DRAG_PATH_POINTS` 64, `MAX_SCROLL_AMOUNT` 50, `MAX_SCROLL_DELTA` 10,000, `MAX_KEYS` 6, `MAX_MODIFIERS` 4, `MAX_MENU_PATH` 16, `MAX_MENU_LABEL_CHARS` 200, `MAX_SESSION_LABEL_CHARS` 200, `MAX_IMAGE_WIDTH` 2,560, `MAX_ELEMENTS` 1,000, `MAX_DEPTH` 64, `MAX_TIMEOUT_MS` 10,000, `MAX_QUERY_CHARS` 300 | `payload::parse_action` validation | `payload::tests::screenshot_payload_defaults_and_bounds`, `drag_scroll_type_key_and_wait_bounds`, `window_state_and_menu_bounds`, `clipboard_and_session_payloads_are_strict`, `key_names_are_bounded` |
| Adapter `max_payload_bytes`, `max_frame_bytes` | 256 KiB / 8 MiB | `AdapterConfig` validation; bounded line reader refuses larger frames | `protocol::tests::bounded_reader_splits_lines_and_refuses_oversized_frames`, `tests/capabilities.rs::payload_bound_refuses_before_start`, `adapter::tests::invalid_configs_and_sidecars_are_rejected` |
| Lifecycle `max_pending` | 1 ..= 1,024 (default 16) | `Config` validation; `submit` returns `QueueFull` at the limit | `tests/lifecycle.rs::lazy_coalescing_single_active_and_bounded_fifo`, `accepts_only_nonzero_timeouts_and_bounded_queue_configuration` |

## File engine and migration (`comgu-files`, `comgu-migration`, `comgu-core-backend`)

| Bound | Value | Enforcement | Test |
| --- | --- | --- | --- |
| `MAX_READ_BYTES`, `MAX_WRITE_BYTES` | 16 MiB | `FileEngine` read/write budgets | `tests/operations.rs::bounded_output_limits`, `write_rejects_oversized_existing_file`, `read_bytes_returns_raw_content_under_a_caller_budget` |
| `MAX_LIST_ENTRIES`, `MAX_LIST_SCAN`, `MAX_LIST_DEPTH` | 1,000 / 10,000 / 64 | `list` stops and sets `truncated` | `tests/operations.rs::list_semantics_and_bounds` |
| `MAX_CONTENT_FILE_BYTES`, `MAX_FILES_SCANNED`, `MAX_DIRECTORIES_SCANNED`, `MAX_DIRECTORY_ENTRIES`, `MAX_LINE_CHARS`, `MAX_RESULTS` | 2 MiB / 40,000 / 10,000 / 10,000 / 300 / 500 | `search` scan and result limits | `tests/operations.rs::search_semantics_and_bounds` |
| `DEFAULT_MAX_BYTES`, `MAX_BYTES`, `MAX_LINE_NUMBER` | 256 KiB / 512 KiB / 100,000,000 | Text read budget and line range validation | `tests/fixtures.rs::rejects_raw_or_rendered_budget_overflow_no_truncation_or_offset_guessing`, `range_rejects_inversion_and_outside_tagged_mcp_integer_bounds` |
| `MAX_PATH_BYTES`, `MAX_COMPONENT_BYTES`, `MAX_COMPONENTS`, `MAX_ALIAS_BYTES` | 4,096 / 255 / 32 / 32 | Path parser and root alias validation | `tests/confinement.rs::traversal_and_invalid_segments_are_refused`, `tests/fixtures.rs::wrong_alias_and_nonliteral_spellings_are_refused` |
| `MAX_CONFIG_BYTES`, `MAX_CONFIG_DEPTH`, `MAX_ROOTS` | 512 KiB / 32 / 32 | Legacy config assessment parser | `tests/pinned_projection.rs::bytes_and_depth_have_fixed_limits` |
| `MAX_EXISTING_RECORD_BYTES` | 512 bytes | Existing-route record matcher | `tests/existing_routes.rs::fully_valid_record_at_exact_cap_passes_and_one_more_byte_fails` |
| Core backend argument bounds | `MAX_READ_PATHS` 20, `MAX_PATH_ARG_BYTES` 4,096, `MAX_QUERY_BYTES` 1,000, `MAX_INCLUDE_BYTES` 200, `MAX_EXCLUDES` 50, `MAX_EXCLUDE_BYTES` 100, `MAX_RESULTS` 500 | `parse_read_args`, `parse_find_args`, `parse_view_image_args`, `parse_apply_patch_args` | `args::tests::read_args_validate_strictly`, `find_args_validate_strictly`, `view_image_and_apply_patch_args_validate_strictly` |

## Session and message shards (v4-only, not ported to v5)

The v5 native crates contain no session or message-shard store. The v4
implementation lives in `src/main/session/store.ts` and
`src/main/session/recorder.ts`; the pinned v5 runtime profile disables the
legacy browser/session/Goal/agent features, so there is no v5 bound or v5
test to audit for this row.

For reference, the v4 code bounds inline text and assets as follows:
`MAX_USER_MESSAGE_CHARS` 256,000, `MAX_MESSAGE_CHARS` 12,000,
`MAX_TOOL_ARGS_CHARS` 8,000, `MAX_TOOL_RESULT_CHARS` 8,000,
`MAX_OVERFLOW_ASSET_CHARS` 8 MiB, `MAX_LINE_BYTES` 512 KiB,
`MAX_LISTED_SESSIONS` 200, `MAX_SCANNED_SESSIONS` 5,000,
`MAX_MISSING_CONVERSATION_CACHE` 1,024, `MAX_EVENT_TAIL` 4,096,
`MAX_RECENT_READ_BYTES` 8 MiB, `MAX_CANONICAL_MESSAGE_BYTES` 1 MiB,
`MAX_ASSET_BYTES` 8 MiB, `MAX_SESSION_ASSET_BYTES` 192 MiB,
`MAX_GLOBAL_ASSET_BYTES` 2 GiB, and `MAX_PENDING_ORIGINS` 50. The v4 test
suite covers asset deduplication and session retention
(`test/session.test.ts`, `test/session-retention.test.ts`), but not the
per-line, per-shard or asset-quota ceilings. If session history is ever
ported to v5, those bounds and their tests must be ported with it.

## NOT_RUN

- Live installed-app, hosted CI, Linux/macOS runtime and provider checks are
  not part of this audit; only local Windows host tests and cross-target
  compile checks are recorded in the lane report.
- No bound here is a claim about live provider, installer or release
  behavior.
