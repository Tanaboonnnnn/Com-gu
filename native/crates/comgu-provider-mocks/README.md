# comgu-provider-mocks

Test-only loopback mock providers for the `comgu-tunnel` adapters. This crate
is a workspace member with `publish = false`, `#![forbid(unsafe_code)]`, and is
never wired into production Core. It has one dependency (`serde_json`) and
uses only `std` threads and sockets; every listener binds `127.0.0.1:0` or a
caller-supplied temp Unix socket, and every client only dials numeric loopback
addresses.

## Emulators

- **Tailscale LocalAPI** (`TailscaleMock`): HTTP server on loopback TCP (all
  platforms) or a temp Unix domain socket (Unix). Serves realistic
  `/localapi/v0/status` (`Self`, `TailscaleIPs`, `MagicDNSSuffix`,
  `CertDomains`, `Running`/`BackendState`, `CapMap`/`Capabilities`),
  `/localapi/v0/serve-config` (TCP 443/8443/10000, `Web` handlers proxying to
  a loopback port, `AllowFunnel`, `Foreground`) and `/localapi/v0/prefs`
  (`AdvertiseServices`, `WantRunning`, `LoggedOut`, dummy `tskey-test-...`
  node key). Helpers build shared `/comgu`, dedicated `:8443`/`:10000`,
  private and foreground Serve configs.
- **zrok2 API** (`ZrokMock`): loopback HTTP server for
  `POST /v2/reserve`, `POST /v2/share`, `GET/DELETE /v2/share/{token}` and
  `DELETE /v2/reserve/{name}` with dummy account token `zrok_test_...`,
  reserved name `tan-comgu-mcp`, `.shares.zrok.io` origin and share tokens.
  Also serves the public `/.well-known/comgu-route-check/<token>` proof path
  (plain response or zrok interstitial HTML).
- **OpenAI tunnel control** (`OpenAiControlMock`): loopback HTTP server for
  `POST /v1/register`, `POST /v1/poll`, `GET /v1/status`, `GET /v1/metrics`,
  `GET /v1/logs` and `GET /v1/events` (SSE), with dummy API key
  `sk-test-...` and tunnel ID `tunnel_<32 hex>`. Test methods drive poll
  failures, auth failures, status overrides and queued log lines.
- **`mock-tunnel-client` binary**: speaks the real launch-plan argv
  (`run --control-plane.tunnel-id ... --health.listen-addr 127.0.0.1:0
  --health.url-file ... --log.format json --log.level info`) and environment
  (`CONTROL_PLANE_API_KEY`, `MCP_SERVER_URL`, `MCP_DISCOVERY_EXTRA_HEADERS`),
  writes its health URL file, serves `/readyz`, `/metrics` and `/api/status`,
  prints realistic JSON log lines (including the ignored loopback Harpoon
  warning and unreachable poll errors) and exits on request
  (`POST /__mock/exit`, `POST /__mock/crash`) or when killed. The test-only
  `COMGU_MOCK_CONTROL_URL` environment variable points it at the control
  mock; it refuses non-loopback values.

## Tests

Integration tests in `tests/` run the real `comgu-tunnel` adapters against
these mocks over real sockets, HTTP and a spawned child process:

- `tailscale.rs`: LocalAPI status/prefs parsing, shared `/comgu` vs dedicated
  `:8443`/`:10000` vs legacy bare `:443`, private Serve vs public Funnel,
  observer + route classification, Unix socket on Unix, endpoint validation.
- `zrok.rs`: reserve -> share -> token proof gate -> Stop intent -> release,
  stale/copied route evidence never becomes startup consent, interstitial and
  wrong-response proof rejection.
- `openai.rs`: launch plan argv/env redaction, child spawn/health/logs,
  connected -> outage -> recovery -> auth failure -> restart -> stop lifecycle,
  status/metrics overrides, register auth failure, temp-dir-only persistence.

Dummy credentials are test-only values; they are never written to disk and
Debug output redacts them.
