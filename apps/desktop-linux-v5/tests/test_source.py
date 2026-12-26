"""Static checks for the real Linux Desktop target. Never builds or launches Tauri/WebKit."""
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import tomllib
import unittest

APP = Path(__file__).resolve().parents[1]
CHECKOUT = APP.parents[1]


class ActivityPage(HTMLParser):
    def __init__(self):
        super().__init__()
        self.resources = []
        self.scripts = []
        self.pages = []
        self.panels = []
        self.active_panels = []
        self.current_pages = []
        self.filters = []
        self.surfaces = []
        self.i18n_keys = []
        self.setup_links = []
        self.steps = []
        self.input_ids = []
        self.dialogs = []
        self.in_script = False
        self.inline_script_text = ""

    def handle_starttag(self, tag, attrs):
        allowed = {
            "html": {"lang", "data-theme"}, "head": set(),
            "meta": {"name", "content", "charset"}, "title": set(),
            "link": {"rel", "href"}, "body": set(),
            "svg": {"class", "aria-hidden", "viewbox"}, "defs": set(),
            "g": {"id"}, "path": {"d"},
            "rect": {"x", "y", "width", "height", "rx"},
            "circle": {"cx", "cy", "r"}, "use": {"href", "id"},
            "div": {"class", "id", "role", "hidden", "aria-live"},
            "header": set(),
            "span": {"class", "id", "aria-hidden", "data-i18n", "role", "aria-label", "hidden"},
            "img": {"src", "alt"}, "h1": {"class"},
            "h2": {"id", "data-i18n"}, "h3": {"id", "data-i18n"},
            "b": {"id", "data-i18n"}, "strong": {"id"},
            "p": {"class", "id", "role", "data-i18n"},
            "ul": {"class", "id"}, "ol": {"class", "id"},
            "li": {"class", "id", "data-i18n", "data-step"},
            "label": {"class", "for", "title", "data-i18n"}, "select": {"id", "aria-label"},
            "input": {"id", "type", "maxlength", "autocomplete", "spellcheck",
                      "placeholder", "disabled"},
            "option": {"value"},
            "button": {"class", "id", "type", "title", "aria-label", "data-page",
                       "aria-current", "disabled", "hidden", "data-filter", "data-surface",
                       "data-i18n", "aria-pressed", "data-focus", "data-open-setup-link"},
            "script": {"src", "defer"}, "main": set(),
            "section": {"class", "data-panel", "aria-label", "aria-labelledby", "id", "hidden"},
            "nav": {"id"}, "em": {"id"},
            "details": {"class", "id"}, "summary": {"class", "data-i18n"},
            "dialog": {"class", "id", "aria-labelledby"},
        }
        if tag not in allowed or any(name not in allowed[tag] for name, _ in attrs):
            raise ValueError("unexpected element or attribute")
        attr = dict(attrs)
        if len(attr) != len(attrs):
            raise ValueError("duplicate attribute")
        if tag == "html":
            if attr.get("lang") != "en" or attr.get("data-theme") != "dark":
                raise ValueError("unexpected document defaults")
        if tag == "g" and not attr.get("id", "").startswith("i-"):
            raise ValueError("unexpected sprite group")
        if tag == "use":
            if not attr.get("href", "").startswith("#i-"):
                raise ValueError("unexpected sprite reference")
            if "id" in attr and attr["id"] != "theme-icon" and not attr["id"].startswith("i-"):
                raise ValueError("unexpected sprite id")
        if tag == "input":
            # These three inert, initially disabled fields are the complete
            # static Classic wizard. Neither a form action nor a secret value
            # may appear in the packaged HTML.
            contracts = {"tunnelId": ("text", "39"), "desktopTunnelId": ("text", "39"),
                         "apiKey": ("password", "512")}
            identity = attr.get("id")
            if (identity not in contracts or (attr.get("type"), attr.get("maxlength")) != contracts[identity]
                or attr.get("autocomplete") != "off" or attr.get("spellcheck") != "false"
                or "disabled" not in attr or "value" in attr):
                raise ValueError("unexpected static input contract")
            self.input_ids.append(identity)
        if tag == "li" and "data-step" in attr:
            self.steps.append(attr["data-step"])
        if tag == "dialog":
            self.dialogs.append(attr.get("id"))
        if tag == "button":
            if attr.get("type") != "button":
                raise ValueError("only inert button elements allowed")
            if "data-open-setup-link" in attr:
                target = attr["data-open-setup-link"]
                if target not in ("chatgpt_apps", "gemini_apps", "openai_api_keys", "openai_tunnels"):
                    raise ValueError("unexpected native setup link target")
                self.setup_links.append(target)
            if "data-page" in attr:
                self.pages.append(attr["data-page"])
                if attr.get("aria-current") == "page":
                    self.current_pages.append(attr["data-page"])
            if "data-filter" in attr:
                self.filters.append(attr["data-filter"])
            if "data-surface" in attr:
                self.surfaces.append(attr["data-surface"])
        if "data-i18n" in attr:
            self.i18n_keys.append(attr["data-i18n"])
        if tag == "section" and "data-panel" in attr:
            self.panels.append(attr["data-panel"])
            if "is-active" in attr.get("class", "").split():
                self.active_panels.append(attr["data-panel"])
        if tag == "link":
            if attr.get("rel") != "stylesheet" or attr.get("href") not in (
                "./styles.css", "./activity.css",
            ):
                raise ValueError("unexpected stylesheet")
            self.resources.append(attr["href"][2:])
        if tag == "img":
            if attr != {"src": "./comgu-logo.jpg", "alt": ""}:
                raise ValueError("unexpected image")
            self.resources.append("comgu-logo.jpg")
        if tag == "script":
            if attr != {"src": "./activity.js", "defer": None}:
                raise ValueError("unexpected script")
            self.resources.append("activity.js")
            self.scripts.append(attr["src"])
            self.in_script = True

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)

    def handle_endtag(self, tag):
        if tag == "script":
            self.in_script = False

    def handle_data(self, data):
        if self.in_script and data.strip():
            self.inline_script_text += data


class SourceChecks(unittest.TestCase):
    def test_main_admits_v5_location_before_tauri_and_passes_data_directory(self):
        rust = (APP / "src/main.rs").read_text(encoding="utf-8")
        admit = "admit_from_env()" if "admit_from_env()" in rust else "admit_data_home()"
        self.assertIn(admit, rust)
        self.assertLess(rust.index(admit), rust.index("tauri::Builder::default()"))
        self.assertIn("ExitCode::from(78)", rust)
        self.assertIn(".data_directory(data_directory.clone())", rust)
        self.assertIn(
            'use comgu_local_control::status_client as status_reply;',
            rust,
        )
        self.assertIn('#[path = "../../desktop-linux-home/src/origin.rs"]', rust)
        self.assertIn("activity::parse_profile_arg", rust)
        self.assertIn("activity::admit_profile", rust)
        self.assertTrue(
            ".manage(activity::ActivityState::new(profile))" in rust
            or ".manage(activity::ActivityState::new(Some(profile)))" in rust
        )
        self.assertIn(".invoke_handler(tauri::generate_handler![", rust)
        self.assertIn("activity::activity_list", rust)
        self.assertIn("activity::activity_detail", rust)
        self.assertIn("activity::core_status", rust)
        self.assertIn("activity::core_stop", rust)
        self.assertIn("activity::tools_state", rust)
        self.assertIn("activity::connections_state", rust)
        self.assertIn("activity::settings_summary", rust)
        for item in (
            "mod updater;", ".manage(updater::UpdateState::default())",
            "updater::update_status", "updater::update_check", "updater::update_install",
        ):
            self.assertIn(item, rust)
        for item in (".devtools(false)", "NewWindowResponse::Deny",
                     "PermissionResponse::Deny", ".on_download(|_, _| false)",
                     ".on_navigation(", ".build(tauri::generate_context!())", "app.run_return(", "if !lifecycle.close()"):
            self.assertIn(item, rust)
        for item in (".disable_javascript()", ".incognito(true)", ".plugin(", "tauri::command",
                     "Command::new", "std::net", "WebviewUrl::External", "use_https_scheme(",
                     "additional_browser_args", "user_data_directory", "std::fs"):
            self.assertNotIn(item, rust)

    def test_native_tray_uses_owned_core_and_one_existing_window(self):
        main = (APP / "src/main.rs").read_text(encoding="utf-8")
        session = (APP / "../desktop-v5/desktop_session.rs").read_text(encoding="utf-8")
        lifecycle = (APP / "../desktop-v5/lifecycle.rs").read_text(encoding="utf-8")
        for item in ("desktop_session::DesktopSession::new(hosted)",
                     "desktop_session::desktop_preferences",
                     "desktop_session::set_desktop_preference",
                     "desktop_session::desktop_quit",
                     ".on_window_event(desktop_session::on_window_event)",
                     "desktop_session::begin_shutdown(app)",
                     ".theme(Some(theme.native()))", ".background_color(theme.background())"):
            self.assertIn(item, main)
        self.assertLess(main.index("desktop_session::install(app.handle())"),
                        main.index("setup_lifecycle.launch_initial()"))
        self.assertIn("installed_host = hosted && os::installed()", session)
        self.assertIn("lifecycle.can_hide_to_tray()", session)
        self.assertIn("os::read(Preference::CloseToTray)", session)
        self.assertIn("session.current_close_preference(),", session)
        self.assertNotIn("close_to_tray: AtomicBool", session)
        self.assertIn("&& window.hide().is_ok()", session)
        self.assertLess(session.index("window.hide().is_ok()"),
                        session.index("api.prevent_close()"))
        for item in ('get_webview_window("home")', "window.close().is_ok()",
                     "default_window_icon()", "IsStatusNotifierHostRegistered",
                     "StatusNotifierHostUnregistered", "NO_AUTO_START",
                     "watcher_epoch", "os::write(preference, enabled)",
                     "window.is_focused().unwrap_or(false)"):
            self.assertIn(item, session)
        self.assertLess(session.index("let closed = lifecycle.close()"),
                        session.index("route.exit(exit_code)"))
        self.assertLess(session.index("let closed = lifecycle.close()"),
                        session.index("app.exit(exit_code)"))
        self.assertIn("if !session.quit_drained.load(Ordering::Acquire)", session)
        self.assertIn("api.prevent_exit()", main)
        for item in ("std::process::exit(", "WebviewWindowBuilder::new",
                     "CoreHost::spawn", "Command::new"):
            self.assertNotIn(item, session)
        self.assertIn("self.controls().0", lifecycle)
        self.assertIn("!self.picker_action.load(Ordering::Acquire)", lifecycle)

    def test_desktop_event_loop_returns_before_hosted_core_close(self):
        rust = (APP / "src/main.rs").read_text(encoding="utf-8")
        self.assertNotIn(".run(tauri::generate_context!())", rust)
        self.assertLess(rust.index("app.run_return("), rust.index("if !lifecycle.close()"))
        after = rust[rust.index("if !lifecycle.close()"):]
        self.assertIn("return ExitCode::FAILURE;", after)
        self.assertIn("ExitCode::from(u8::try_from(code).unwrap_or(1))", after)


    def test_status_client_is_bounded_same_owner_and_uses_only_the_fixed_decoder(self):
        rust = (APP / "src/status.rs").read_text(encoding="utf-8")
        for item in ("COMGU_V5_STATUS_SOCKET", "COMGU_V5_STATUS_TOKEN",
                     "socket_peer_uid(&stream)", "effective_uid()", "decode_status_reply",
                     "STATUS_REPLY_LIMIT", "set_read_timeout", "set_write_timeout",
                     "symlink_metadata", "is_socket()", "0o600", "UnixStream::connect"):
            self.assertIn(item, rust)
        for item in ("TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new",
                     "std::process", "unsafe", "reqwest", "http://", "https://"):
            self.assertNotIn(item, rust)

    def test_activity_client_is_bounded_same_owner_and_read_only(self):
        rust = (APP / "src/activity.rs").read_text(encoding="utf-8")
        for item in (
            'pub(crate) use comgu_local_control::activity as wire;',
            'pub(crate) use comgu_local_control::state;',
            "comgu_linux_location::admit_profile", "effective_uid()", "socket_peer_uid(&stream)",
            "UnixStream::connect", "symlink_metadata", "is_socket()", "0o600", "nlink() != 1",
            "OFlags::NOFOLLOW", "decode_list_reply", "decode_detail_reply",
            "ACTIVITY_REPLY_LIMIT", "spawn_blocking", "activity_list", "activity_detail",
            "parse_profile_arg", "valid_job_id", "set_read_timeout", "set_write_timeout",
            "status_frame", "stop_frame", "decode_status_report", "STATUS_REPLY_LIMIT",
            "StatusReply", "StatusReport", "StatusFailure", "core_status", "core_stop",
            "CoreStatus", "core_version", "shutdown",
            "tools_state_frame", "connections_state_frame", "settings_summary_frame",
            "tools.state", "connections.state", "settings.summary",
            "STATE_REPLY_LIMIT", "decode_tools_state_reply",
            "decode_connections_state_reply", "decode_settings_summary_reply",
            "StateDecodeError", "StateError", "tools_state", "connections_state",
            "settings_summary",
        ):
            self.assertIn(item, rust)
        for item in ("TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new",
                     "unsafe", "reqwest", "http://", "https://", "ensure_token"):
            self.assertNotIn(item, rust)

    def test_equivalent_gemini_scope_is_a_native_owner_transaction(self):
        # Source contract only; actual native owner dialog + dispatch is a
        # hosted product/runtime check, never claimed by this static test.
        for platform in ("linux", "windows"):
            main = (CHECKOUT / f"apps/desktop-{platform}-v5/src/main.rs").read_text(encoding="utf-8")
            self.assertIn("lifecycle::folder_share_equivalent,", main)
        lifecycle = (CHECKOUT / "apps/desktop-v5/lifecycle.rs").read_text(encoding="utf-8")
        command = lifecycle.split("pub async fn folder_share_equivalent(", 1)[1].split(
            "pub async fn folder_remove(", 1
        )[0]
        signature = command.split(") -> Result<bool, String>", 1)[0]
        self.assertIn("alias: String", signature)
        self.assertIn("chatgpt: bool", signature)
        for forbidden in ("path:", "host_ceiling:", "desktop:", "selection:"):
            self.assertNotIn(forbidden, signature)
        for before, after in (
            ("owner_identity(&state)", "gemini_shared_selection"),
            ("gemini_shared_selection", "native_owner_dialog"),
            ("native_owner_dialog", "return Ok(false)"),
            ("return Ok(false)", "SettingsEdit::GeminiShared"),
        ):
            self.assertLess(command.index(before), command.index(after))
        self.assertIn("selection.path().display()", command)
        self.assertIn("Some(&owner)", command)
        self.assertIn("NOT limited to this folder", command)
        self.assertIn("if !owner.desktop_available", command)
        self.assertIn("expected.is_none() || (*desktop && !host.desktop_backend_available())", lifecycle)

    def test_tauri_config_keeps_build_authority_off_and_strict_csp(self):
        c = json.loads((APP / "tauri.conf.json").read_text(encoding="utf-8"))
        self.assertEqual(set(c), {"productName", "version", "identifier", "build", "app", "bundle"})
        self.assertEqual(c["identifier"], "com.comgu.v5.desktop")
        self.assertEqual(c["build"], {"frontendDist": [
            "../desktop-v5/assets/index.html",
            "../desktop-v5/assets/activity.js",
            "../desktop-v5/assets/activity.css",
            "../desktop-windows-home/assets/styles.css",
            "../../artwork/comgu-logo.jpg",
        ]})
        a = c["app"]
        self.assertEqual(set(a), {"withGlobalTauri", "windows", "security"})
        self.assertIs(a["withGlobalTauri"], False)
        self.assertEqual(a["windows"], [])
        self.assertEqual(a["security"].keys(), {"capabilities", "assetProtocol", "csp"})
        self.assertEqual(a["security"]["capabilities"], [])
        self.assertEqual(a["security"]["assetProtocol"], {"enable": False, "scope": []})
        csp = a["security"]["csp"]
        self.assertEqual(set(csp.split("; ")), {
            "default-src 'self'", "script-src 'self'", "style-src 'self'", "img-src 'self'",
            "connect-src 'self' ipc: http://ipc.localhost", "object-src 'none'",
            "base-uri 'none'", "form-action 'none'", "frame-ancestors 'none'",
        })
        for bad in ("'unsafe-inline'", "'unsafe-eval'", "*", "https://", "http://"):
            if bad == "http://":
                self.assertEqual(csp.count("http://"), 1)
                self.assertIn("http://ipc.localhost", csp)
            else:
                self.assertNotIn(bad, csp)
        self.assertEqual(c["bundle"], {
            "active": False, "resources": [], "externalBin": [], "icon": ["icons/icon.png"],
        })
        icon = APP / "icons/icon.png"
        self.assertEqual(
            hashlib.sha256(icon.read_bytes()).hexdigest(),
            "0f83df33d1c0c56b6c5315663b9c931adeb7208f37e442e0d4d6ef542811c391",
        )
        build = (APP / "build.rs").read_text(encoding="utf-8")
        self.assertIn('var_os("TAURI_CONFIG").is_none()', build)
        self.assertIn('"x86_64-unknown-linux-gnu"', build)

    def test_packaged_page_lands_on_home_with_three_tabs_and_header_diagnostics(self):
        html = (APP / "../desktop-v5/assets/index.html").read_text(encoding="utf-8")
        page = ActivityPage()
        page.feed(html)
        self.assertCountEqual(
            page.resources, ["styles.css", "activity.css", "comgu-logo.jpg", "activity.js"],
        )
        self.assertEqual(page.scripts, ["./activity.js"])
        self.assertEqual(page.inline_script_text, "")
        self.assertEqual(page.pages, ["home", "connections", "activity"])
        self.assertEqual(page.panels, ["home", "connections", "activity"])
        self.assertEqual(page.active_panels, ["home"])
        self.assertEqual(page.current_pages, ["home"])
        self.assertEqual(page.filters, ["device", "all", "problems"])
        self.assertEqual(page.steps, ["folder", "tunnel", "key", "connect", "chatgpt"])
        self.assertEqual(page.dialogs, ["update-panel"])
        self.assertCountEqual(page.setup_links, ["chatgpt_apps", "gemini_apps", "openai_api_keys", "openai_tunnels"])
        self.assertEqual(page.input_ids, ["tunnelId", "desktopTunnelId", "apiKey"])
        self.assertEqual(page.surfaces, ["core", "desktop", "gemini"])
        for key in ("nav.home", "nav.connections", "nav.activity",
                    "home.perms", "home.folders", "home.health", "home.activity",
                    "legacy.advanced", "cn.advanced", "legacy.device", "act.detail",
                    "setup.pickFolder", "setup.createTunnel", "setup.createApiKey",
                    "setup.startTunnel", "setup.addInChatgpt", "setup.geminiConnect",
                    "act.all", "act.problems", "tl.title", "tl.capabilities",
                    "st.core", "st.settings", "up.title", "surface.core",
                    "surface.desktop", "surface.gemini"):
            self.assertIn(key, page.i18n_keys)
        for item in ("Home", "Setup", "Activity", "Tools",
                     "Permissions", "Folders", "Health", "Advanced status",
                     "Device actions", "Job detail", "All", "Problems",
                     "Capabilities", "Core", "Settings", "ComGu update", "EN", "ไทย",
                     "geminiCandidateSetup", "geminiStages", "wizard", "home-add-folder",
                     "runChecks", "native-core-first", "setup-advanced", "update-panel",
                     "activity-detail-park", "copy-activity-json", "copy-activity-text",
                     'data-theme="dark"', "comgu-logo.jpg",
                     "subtitle", "version", "locale-select", "theme-toggle", "theme-icon",
                     "live", "live-state", "live-note", "power", "power-label",
                     "home-error", "read-only-tag", "perms-body", "folders-count",
                     "folders-body", "health-body", "feed-body",
                     "connections-error", "setup-count", "setup-body",
                     "channels-count", "channels-body",
                     "activity-error", "running-count", "running-list", "history-list",
                     "detail-card", "detail-tag", "detail-body",
                     "server-name", "tools-count", "tools-list",
                     "caps-count", "caps-list",
                     "status-error", "core-tag", "core-body", "settings-tag",
                     "settings-body", "update-tag", "update-body",
                     "toast", "filter-seg", "surface-seg"):
            self.assertIn(item, html)
        self.assertNotIn("http://", html)
        self.assertNotIn("https://", html)
        self.assertNotIn("onclick", html.lower())
        self.assertNotIn("<iframe", html.lower())
        self.assertNotIn("style=", html.lower())
        css = CHECKOUT / "apps/desktop-windows-home/assets/styles.css"
        logo = CHECKOUT / "artwork/comgu-logo.jpg"
        self.assertEqual(
            hashlib.sha256(css.read_bytes()).hexdigest(),
            "4dd2a35912b03e4f0e08613008910989a28b632d02fb523ab5699671f6532c4d",
        )
        self.assertEqual(
            hashlib.sha256(logo.read_bytes()).hexdigest(),
            "f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5",
        )
        self.assertIsNone(re.search(r"(?i)@import|url\s*\(", css.read_text(encoding="utf-8")))
        for bad in ("<script></script>", '<a href="https://example.invalid">x</a>',
                    '<img src="./other" alt="" />', '<div onclick="f()"></div>',
                    '<div style="color:red"></div>',
                    '<svg><use href="https://example.invalid/x" /></svg>',
                    '<g id="evil"></g>', '<form action="https://example.invalid"></form>',
                    '<button type="submit">x</button>',
                    '<button type="button" data-open-setup-link="https://example.invalid">x</button>',
                    '<input id="apiKey" type="password" value="secret">'):
            with self.assertRaises(ValueError):
                ActivityPage().feed(bad)

    def test_activity_assets_are_vanilla_local_and_escape_job_text(self):
        js = (APP / "../desktop-v5/assets/activity.js").read_text(encoding="utf-8")
        for item in (
            "window.__TAURI_INTERNALS__", "invoke('activity_list')",
            "invoke('activity_detail', { id })", "textContent", "createElement",
            "createTextNode", "replaceChildren", "stateLabels", "command", "output",
            "invoke('core_status')", "invoke('core_stop')", "coreStateLabels",
            "not reported by Core yet", "showPage", "dataset.page",
            "dataset.panel", "classList.toggle", "aria-current",
            "status-start-note", "status-action-result", "toggleCore", "invoke('core_start')", "invoke('core_restart')", "request_seen",
            "refreshCore", "refreshTools", "refreshConnections", "refreshSettings",
            "refreshActivity", "refreshActive", "loadDetail", "selectJob",
            "renderHeader", "renderHome", "renderHomePerms", "renderHomeFolders",
            "renderHomeHealth", "renderHomeFeed", "renderConnections",
            "renderConnectionsSetup", "renderConnectionsChannels",
            "renderActivity", "renderActivityLists", "renderActivityDetail",
            "renderTools", "renderToolsView", "renderStatus", "renderStatusView",
            "invoke('tools_state')", "invoke('connections_state')",
            "invoke('settings_summary')",
            "core_version", "server_name", "capabilities", "approved_roots",
            "desktop_backend", "max_concurrent_jobs", "exec_max_sessions",
            "exec_output_limit", "log_limit_bytes", "read_only",
            "outcome_code", "command_truncated", "preview", "started_at",
            "finished_at", "created_at", "grantNames", "grantGroups",
            "channelStateLabels", "CHANNELS", "CHANNEL_NAMES", "SURFACES",
            "data-i18n", "dataset.theme", "locale-select", "theme-toggle",
            "theme-icon", "power-label", "live-state", "live-note",
            "not reported",
            "invoke('update_status')", "invoke('update_check')",
            "invoke('update_install')", "renderUpdate", "renderUpdateView",
            "refreshUpdateStatus", "updateCheck", "updateInstall",
            "scheduleUpdatePoll", "update-tag", "update-body",
            "headerConnect", "elements.power.addEventListener('click',headerConnect)",
            "invoke('configure_openai_core'", "invoke('open_setup_link'",
            "openAiDraftBinding", "clearOpenAiDraft", "owner_activity_snapshot",
            "owner_health_snapshot", "updateJobSelection", "document.createElement('details')",
            "document.createElement('summary')", "row.dataset.jobId", "updateDialog.showModal()",
            "current_version", "latest_version", "downloaded_bytes",
            "total_bytes", "restart_required", "asset_name",
            "up.state.", "up.title", "up.note", "up.restart",
        ):
            self.assertIn(item, js)
        for item in ("innerHTML", "outerHTML", "insertAdjacentHTML", "eval(", "new Function",
                     "fetch(", "XMLHttpRequest", "WebSocket", "EventSource", "document.write",
                     "http://", "https://", "localStorage", "sessionStorage", "onclick=",
                     "document.cookie", "window.open", "location.href", "location.assign",
                     "location.replace", "navigator.clipboard"):
            self.assertNotIn(item, js)
        css = (APP / "../desktop-v5/assets/activity.css").read_text(encoding="utf-8")
        # Pin the entire exact v4.1.7 classic stylesheet (normalizing CRLF
        # via read_text for Windows), not just superficially similar selectors.
        old_classic = (CHECKOUT / "src/renderer/styles.css").read_text(encoding="utf-8")
        self.assertEqual(hashlib.sha256(old_classic.encode()).hexdigest(),
                         "f55d28320e1dd8fbf040f7896677fc490240cf49a794609d13cb215bb729314a")
        self.assertTrue(css.startswith(old_classic), "Complete reviewed v4.1.7 stylesheet must precede native additions")
        for item in (".panel.is-active", ".card", ".card > h2", ".acts",
                     ".scroll", ".top", ".mark", ".title", ".state",
                     ".locale-picker select", ".version-btn", ".live",
                     ".live.is-connected", ".live.is-offline", ".power",
                     ".btn", ".btn-solid", ".btn-icon", ".seg",
                     ".perm-head", ".perm-main", ".perm.is-open .tools", ".sw",
                     ".folder-head", ".folder-path", ".folder-provider-row", ".feed",
                     ".feed-row", ".job", ".job-cmd", ".job-meta", ".job-side",
                     ".job-receipt[open]", ".detail-body", ".detail-out",
                     ".state-line", ".kv", ".tool-row", ".wizard", ".step.is-done",
                     ".step.is-current", ".connector", ".connector-head", ".field",
                     ".route-row", ".chan", ".tag", ".toast", ".activity-error",
                     "nav button.is-sel", ".update-panel", ".update-actions",
                     "[data-theme='dark']", "@media(max-width:760px)"):
            self.assertIn(item, css)
        self.assertIsNone(re.search(r"(?i)@import|url\s*\(", css))
        self.assertNotIn("http://", css)
        self.assertNotIn("https://", css)
        self.assertNotIn("javascript:", css)

    def test_cargo_target_and_lock_pin_the_reviewed_tauri_versions(self):
        manifest = tomllib.loads((APP / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(manifest["package"]["name"], "comgu-v5-desktop")
        self.assertEqual(manifest["bin"], [{"name": "comgu5-desktop", "path": "src/main.rs"}])
        self.assertEqual(manifest["dependencies"]["tauri"]["version"], "=2.13.1")
        self.assertEqual(manifest["build-dependencies"]["tauri-build"]["version"], "=2.8.1")
        self.assertEqual(
            manifest["dependencies"]["comgu-linux-location"]["path"],
            "../../native/crates/comgu-linux-location",
        )
        self.assertEqual(
            manifest["dependencies"]["comgu-updater"]["path"],
            "../../native/crates/comgu-updater",
        )
        self.assertEqual(manifest["dependencies"]["rustix"]["version"], "=1.1.6")
        self.assertIn(manifest["dependencies"]["serde"]["version"], ("=1.0.228", "=1.0.230"))
        self.assertEqual(manifest["dependencies"]["serde_json"], "=1.0.157")
        lock = tomllib.loads((APP / "Cargo.lock").read_text(encoding="utf-8"))
        own = {p["name"]: p for p in lock["package"] if "source" not in p}
        self.assertTrue({"comgu-v5-desktop", "comgu-linux-location"} <= set(own))
        self.assertTrue(set(own) <= {
            "comgu-v5-desktop", "comgu-linux-location",
            "comgu-core-runtime", "comgu-profile", "comgu-updater",
            "comgu-cua-adapter", "comgu-cua-driver-lifecycle",
            "comgu-activity", "comgu-confinement", "comgu-core-backend",
            "comgu-core-mcp-admission", "comgu-core-mcp-envelope", "comgu-exec",
            "comgu-files", "comgu-gemini-gateway", "comgu-image", "comgu-jobs",
            "comgu-local-control", "comgu-mcp-discovery-cache", "comgu-mcp-server",
            "comgu-patch", "comgu-terminal", "comgu-tunnel", "comgu-windows-owner-fs",
        })
        deps = own["comgu-v5-desktop"]["dependencies"]
        self.assertTrue({
            "comgu-linux-location", "rustix", "serde", "serde_json", "tauri", "tauri-build",
        } <= set(deps))
        self.assertTrue(set(deps) <= {
            "comgu-linux-location", "rustix", "serde", "serde_json", "tauri", "tauri-build",
            "comgu-core-runtime", "comgu-local-control", "comgu-profile", "comgu-updater", "gtk",
        })
        self.assertEqual(own["comgu-updater"]["dependencies"], [
            "rustls", "serde", "serde_json", "sha2", "ureq",
        ])
        self.assertEqual(own["comgu-linux-location"]["dependencies"], ["rustix"])
        versions = {p["name"]: p["version"] for p in lock["package"]}
        self.assertEqual(versions["tauri"], "2.13.1")
        self.assertEqual(versions["tauri-build"], "2.8.1")
        self.assertEqual(versions["tauri-runtime-wry"], "2.14.0")
        self.assertEqual(versions["wry"], "0.58.2")
        self.assertEqual(versions["rustix"], "1.1.6")
        self.assertIn(versions["serde"], ("1.0.228", "1.0.230"))
        self.assertEqual(
            manifest["dependencies"]["serde"]["version"], "=" + versions["serde"],
        )
        self.assertEqual(versions["serde_json"], "1.0.157")

    def test_updater_verifies_checksums_and_installs_only_on_explicit_command(self):
        rust = (APP / "src/updater.rs").read_text(encoding="utf-8")
        for item in (
            "comgu_updater::", "UpdateState", "UpdateStatus", "UreqTransport",
            "RELEASES_URL", "MAX_RELEASE_BYTES", "Platform::current", "select_release",
            "download_and_verify", "install_command", "interpret_exit", "spawn_failure",
            "UpdateError::NotAvailable", "UpdateStatus::installed", "UpdateStatus::error",
            "spawn_blocking", "update_status", "update_check", "update_install",
            "tauri::command", "std::process::Command",
        ):
            self.assertIn(item, rust)
        for item in ("unsafe", "reqwest", "tokio", "std::net", "http://", "ensure_token"):
            self.assertNotIn(item, rust)
        check = rust[rust.index("fn check(&self)"):rust.index("fn install(&self)")]
        for item in ("download_and_verify", "install_command", "Command::new", "remove_file"):
            self.assertNotIn(item, check)
        install = rust[rust.index("fn install(&self)"):rust.index("fn staging_root")]
        for item in ("download_and_verify", "install_command", "Command::new"):
            self.assertIn(item, install)
        commands = rust[rust.index("pub async fn update_install"):rust.index("#[cfg(test)]")]
        self.assertIn("state.install()", commands)
        crate = (CHECKOUT / "native/crates/comgu-updater/src/lib.rs").read_text(encoding="utf-8")
        for item in (
            "https://api.github.com/repos/Tanaboonnnnn/Com-gu/releases?per_page=100",
            "https://github.com/Tanaboonnnnn/Com-gu/releases/download/",
            "SHA256SUMS.txt", "ComGu5.msi", "comgu5_{version}_amd64.deb",
            "msiexec.exe", "/qn", "/norestart", "pkexec", "dpkg", "-i",
            "ChecksumMismatch", "https_only(true)", "max_redirects(5)",
        ):
            self.assertIn(item, crate)
        for item in ("unsafe", "http://", "reqwest", "tokio", "std::net"):
            self.assertNotIn(item, crate)

    def test_shared_origin_and_reply_sources_are_present(self):
        origin = CHECKOUT / "apps/desktop-linux-home/src/origin.rs"
        reply = CHECKOUT / "native/crates/comgu-local-control/src/status_client/reply.rs"
        wire = CHECKOUT / "native/crates/comgu-local-control/src/activity.rs"
        state = CHECKOUT / "native/crates/comgu-local-control/src/state.rs"
        self.assertIn("pub(super) fn is_packaged_document", origin.read_text(encoding="utf-8"))
        reply_text = reply.read_text(encoding="utf-8")
        for item in ("pub fn decode_status_reply", "pub fn decode_status_report"):
            self.assertIn(item, reply_text)
        wire_text = wire.read_text(encoding="utf-8")
        for item in ("pub fn decode_list_reply", "pub fn decode_detail_reply",
                     "pub const ACTIVITY_REPLY_LIMIT", "pub fn valid_job_id"):
            self.assertIn(item, wire_text)
        state_text = state.read_text(encoding="utf-8")
        for item in ("pub fn decode_tools_state_reply",
                     "pub fn decode_connections_state_reply",
                     "pub fn decode_settings_summary_reply",
                     "pub const STATE_REPLY_LIMIT", "pub const SURFACES",
                     "pub const CHANNELS", "pub const CHANNEL_STATES"):
            self.assertIn(item, state_text)

    def test_core_host_wires_the_cua_desktop_backend_when_the_sibling_driver_exists(self):
        host = (APP / "src/core_host.rs").read_text(encoding="utf-8")
        for item in (
            ".with_capabilities(comgu_core_runtime::desktop_capabilities())",
            "if let Some(backend) = comgu_core_runtime::cua_desktop_backend()",
            "config = config.with_desktop_backend(backend);",
            "CoreRuntime::start(config, lease)",
        ):
            self.assertIn(item, host)


if __name__ == "__main__":
    unittest.main()
