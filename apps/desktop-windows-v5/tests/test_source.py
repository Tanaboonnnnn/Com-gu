"""Static checks for the Windows Desktop v5 source. Never builds or launches Tauri/WebView2."""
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
    def test_main_keeps_webview_locked_down_and_registers_activity_commands(self):
        rust = (APP / "src/main.rs").read_text(encoding="utf-8")
        for item in (
            "activity::parse_profile_arg", "activity::admit_profile",
            ".invoke_handler(tauri::generate_handler![", "activity::activity_list",
            "activity::activity_detail", "activity::core_status", "activity::core_stop",
            "activity::tools_state", "activity::connections_state",
            "activity::settings_summary",
            "WebviewUrl::App(\"index.html\".into())",
            ".use_https_scheme(true)", ".browser_extensions_enabled(false)",
            ".data_directory(path)", ".incognito(true)", ".devtools(false)",
            ".on_navigation(|url| origin::is_packaged_document(url.as_str()))",
            "NewWindowResponse::Deny", "PermissionResponse::Deny",
            ".on_download(|_, _| false)", ".build(tauri::generate_context!())", "app.run_return(", "if !lifecycle.close()",
        ):
            self.assertIn(item, rust)
        self.assertIn("activity::ActivityState::new(profile)", rust)
        self.assertTrue(
            ".manage(activity::ActivityState::new(profile))" in rust
            or ".manage(state)" in rust
        )
        for item in (
            "mod updater;", ".manage(updater::UpdateState::default())",
            "updater::update_status", "updater::update_check", "updater::update_install",
        ):
            self.assertIn(item, rust)
        for item in (
            ".disable_javascript()", "WebviewUrl::External", "std::net", "Command::new",
            ".plugin(", "user_data_directory", "tauri::command", "std::fs",
        ):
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


    def test_core_host_runs_hosted_without_native_window_actions(self):
        rust = (APP / "src/core_host.rs").read_text(encoding="utf-8")
        for item in (
            "run_own_local_core_hosted", "CoreRuntime::start_shared",
            "ControlHost::new", "serve_windows", "shutdown_runtime",
            "exit_code", "pipe.join()",
        ):
            self.assertIn(item, rust)
        for item in (
            "run_own_local_core_with_preview", "dispatch_with_workspace_preview_until_close",
            "LocalCoreHomeOffer", "LocalWorkspaceIntent", "LocalCoreStop",
        ):
            self.assertNotIn(item, rust)
        main = (APP / "src/main.rs").read_text(encoding="utf-8")
        self.assertIn("core_host::CoreHost::spawn", main)
        self.assertLess(
            main.index("WebviewWindowBuilder::new"),
            main.index("setup_lifecycle.launch_initial()"),
        )

    def test_initial_host_waits_for_real_window_focus_once(self):
        main = (APP / "src/main.rs").read_text(encoding="utf-8")
        listener = main.index("home.on_window_event(move |event|")
        observation = main.index("home.is_focused().unwrap_or(false)")
        self.assertLess(listener, observation)
        self.assertIn("tauri::WindowEvent::Focused(true)", main)
        self.assertIn("focus_lifecycle.launch_initial_on_focus()", main)
        self.assertIn("let wait_for_first_focus = hosted && profile.is_none()", main)
        self.assertIn("if wait_for_first_focus", main)
        self.assertIn("if home.is_focused().unwrap_or(false)", main)
        lifecycle = (APP / "../desktop-v5/lifecycle.rs").read_text(encoding="utf-8")
        self.assertIn("compare_exchange(false, true, Ordering::AcqRel", lifecycle)
        initial = lifecycle[lifecycle.index("fn launch_initial_in_slot"):lifecycle.index("pub fn controls")]
        self.assertIn("self.slot.try_lock()", initial)
        self.assertIn("claim_initial_start(&self.initial_focus_queued)", initial)
        self.assertIn("tauri::async_runtime::spawn_blocking", initial)
        self.assertIn("lifecycle.launch_initial()", initial)
        self.assertIn("claim_initial_start(&self.initial_started)", initial)
        self.assertIn("self.initial_started.store(true, Ordering::Release)", lifecycle)
        # Initial focus cannot mint ownership, skip Setup, or bypass native checks.
        owner = (APP / "../../native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation.rs").read_text(encoding="utf-8")
        self.assertIn("require_hosted_foreground().map_err(activation_refused)?", owner)
        self.assertIn("setup_hosted_window(&worker, offer, &setup_owner)", owner)
        self.assertIn("intake.offer_and_wait().map_err(Confirmation)?", owner)

    def test_home_window_is_created_visible_before_core_startup(self):
        main = (APP / "src/main.rs").read_text(encoding="utf-8")
        self.assertNotIn(".visible(false)", main)
        for item in (
            ".theme(Some(theme.native()))",
            ".background_color(theme.background())",
            ".inner_size(1080.0, 700.0)",
            ".resizable(true)",
            ".decorations(true)",
            ".fullscreen(false)",
            "desktop_session::show_home(&home)?",
        ):
            self.assertIn(item, main)
        self.assertLess(main.index("WebviewWindowBuilder::new"),
                        main.index("desktop_session::show_home(&home)?"))
        self.assertLess(main.index("desktop_session::show_home(&home)?"),
                        main.index("desktop_session::install(app.handle())"))
        self.assertLess(main.index("desktop_session::install(app.handle())"),
                        main.index("setup_lifecycle.launch_initial()"))

    def test_activity_client_uses_the_shared_wire_codec_and_private_pipe(self):
        rust = (APP / "src/activity.rs").read_text(encoding="utf-8")
        for item in (
            'pub(crate) use comgu_local_control::activity as wire;',
            '#[path = "../../../native/crates/comgu-local-control/src/windows_client.rs"]',
            'pub(crate) use comgu_local_control::state;',
            "windows_client::admit_profile", "windows_client::read_token",
            "comgu_local_control::transport::windows", "exchange_frame", "PipeExchangeError",
            "decode_list_reply",
            "decode_detail_reply", "ACTIVITY_REPLY_LIMIT", "spawn_blocking",
            "activity_list", "activity_detail", "parse_profile_arg", "valid_job_id",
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
        for item in (
            "TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new",
            "std::process", "unsafe", "reqwest", "http://", "https://", "tokio",
            "ensure_token",
        ):
            self.assertNotIn(item, rust)

        transport = (APP.parents[1] / "native/crates/comgu-local-control/src/transport.rs").read_text(encoding="utf-8")
        self.assertIn(".security_qos_flags(SECURITY_IDENTIFICATION)", transport)
        self.assertIn("Some(ERROR_PIPE_BUSY)", transport)
        self.assertIn("before_write()", transport)
        self.assertNotIn("OpenOptions", rust)

    def test_tauri_config_keeps_build_authority_off_and_strict_csp(self):
        c = json.loads((APP / "tauri.conf.json").read_text(encoding="utf-8"))
        self.assertEqual(set(c), {"productName", "version", "identifier", "build", "app", "bundle"})
        self.assertEqual(c["identifier"], "dev.comgu.v5.desktop")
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
        for bad in ("'unsafe-inline'", "'unsafe-eval'", "*", "https://"):
            self.assertNotIn(bad, csp)
        self.assertEqual(csp.count("http://"), 1)
        self.assertIn("http://ipc.localhost", csp)
        self.assertEqual(c["bundle"], {
            "active": False, "resources": [], "externalBin": [], "icon": ["icons/icon.ico"],
        })

    def test_packaged_page_lands_on_home_with_three_tabs_and_header_diagnostics(self):
        html = (APP / "../desktop-v5/assets/index.html").read_text(encoding="utf-8")
        page = ActivityPage()
        page.feed(html)
        self.assertCountEqual(
            page.resources, ["activity.css", "comgu-logo.jpg", "activity.js"],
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
        self.assertEqual(manifest["dependencies"]["tauri"]["version"], "=2.13.1")
        self.assertEqual(manifest["build-dependencies"]["tauri-build"]["version"], "=2.8.1")
        self.assertIn(manifest["dependencies"]["serde"]["version"], ("=1.0.228", "=1.0.230"))
        self.assertEqual(manifest["dependencies"]["serde_json"], "=1.0.157")
        self.assertEqual(
            manifest["target"]["cfg(target_os = \"windows\")"]["dependencies"]
            ["comgu-windows-owner-fs"]["path"],
            "../../native/crates/comgu-windows-owner-fs",
        )
        self.assertEqual(
            manifest["dependencies"]["comgu-updater"]["path"],
            "../../native/crates/comgu-updater",
        )
        self.assertEqual(
            manifest["target"]["cfg(target_os = \"windows\")"]["dependencies"]
            ["windows-sys"]["version"],
            "=0.61.2",
        )
        self.assertEqual(
            manifest["target"]["cfg(target_os = \"windows\")"]["dependencies"]
            ["getrandom"],
            "=0.3.4",
        )
        lock = tomllib.loads((APP / "Cargo.lock").read_text(encoding="utf-8"))
        own = {p["name"]: p for p in lock["package"] if "source" not in p}
        self.assertTrue({"comgu-v5-desktop", "comgu-windows-owner-fs"} <= set(own))
        self.assertTrue(set(own) <= {
            "comgu-v5-desktop", "comgu-windows-owner-fs",
            "comgu-core-runtime", "comgu-local-control", "comgu-profile", "comgu-updater",
            "comgu-cua-adapter", "comgu-cua-driver-lifecycle",
            "comgu-activity", "comgu-confinement", "comgu-core-backend",
            "comgu-core-mcp-admission", "comgu-core-mcp-envelope", "comgu-exec",
            "comgu-files", "comgu-gemini-gateway", "comgu-image", "comgu-jobs",
            "comgu-mcp-discovery-cache", "comgu-mcp-server", "comgu-patch",
            "comgu-terminal", "comgu-tunnel",
        })
        deps = own["comgu-v5-desktop"]["dependencies"]
        self.assertTrue({
            "base64 0.23.1", "comgu-windows-owner-fs", "getrandom 0.3.4", "rfd", "serde",
            "serde_json", "tauri", "tauri-build", "windows-sys 0.61.2",
        } <= set(deps))
        self.assertTrue(set(deps) <= {
            "base64 0.23.1", "comgu-windows-owner-fs", "getrandom 0.3.4", "rfd", "serde",
            "serde_json", "tauri", "tauri-build", "windows-sys 0.61.2",
            "comgu-core-runtime", "comgu-local-control", "comgu-profile", "comgu-updater",
        })
        self.assertEqual(own["comgu-updater"]["dependencies"], [
            "rustls", "serde", "serde_json", "sha2", "ureq",
        ])
        versions = {p["name"]: p["version"] for p in lock["package"]}
        self.assertEqual(versions["tauri"], "2.13.1")
        self.assertEqual(versions["tauri-build"], "2.8.1")
        self.assertIn(versions["serde"], ("1.0.228", "1.0.230"))
        self.assertEqual(
            manifest["dependencies"]["serde"]["version"], "=" + versions["serde"],
        )
        self.assertEqual(versions["serde_json"], "1.0.157")
        self.assertIn(
            "0.61.2",
            [p["version"] for p in lock["package"] if p["name"] == "windows-sys"],
        )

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

    def test_shared_wire_and_windows_client_sources_are_present(self):
        wire = CHECKOUT / "native/crates/comgu-local-control/src/activity.rs"
        client = CHECKOUT / "native/crates/comgu-local-control/src/windows_client.rs"
        wire_text = wire.read_text(encoding="utf-8")
        for item in ("pub fn decode_list_reply", "pub fn decode_detail_reply",
                     "pub const ACTIVITY_REPLY_LIMIT", "pub fn valid_job_id"):
            self.assertIn(item, wire_text)
        client_text = client.read_text(encoding="utf-8")
        for item in ("pub fn admit_profile", "pub fn read_token", "pub fn pipe_name",
                     "FILE_ATTRIBUTE_REPARSE_POINT", "fnv1a_128"):
            self.assertIn(item, client_text)
        reply = CHECKOUT / "native/crates/comgu-local-control/src/status_client/reply.rs"
        reply_text = reply.read_text(encoding="utf-8")
        for item in ("pub fn decode_status_reply", "pub fn decode_status_report"):
            self.assertIn(item, reply_text)
        state = CHECKOUT / "native/crates/comgu-local-control/src/state.rs"
        state_text = state.read_text(encoding="utf-8")
        for item in ("pub fn decode_tools_state_reply",
                     "pub fn decode_connections_state_reply",
                     "pub fn decode_settings_summary_reply",
                     "pub const STATE_REPLY_LIMIT", "pub const SURFACES",
                     "pub const CHANNELS", "pub const CHANNEL_STATES"):
            self.assertIn(item, state_text)
        origin = CHECKOUT / "apps/desktop-windows-home/src/origin.rs"
        self.assertIn("pub fn is_packaged_document", origin.read_text(encoding="utf-8"))

    def test_core_host_wires_the_cua_desktop_backend_when_the_sibling_driver_exists(self):
        host = (APP / "src/core_host.rs").read_text(encoding="utf-8")
        for item in (
            ".with_capabilities(comgu_core_runtime::desktop_capabilities())",
            "if let Some(backend) = comgu_core_runtime::cua_desktop_backend()",
            "config = config.with_desktop_backend(backend);",
            "CoreRuntime::start_shared(config, lease)",
        ):
            self.assertIn(item, host)


if __name__ == "__main__":
    unittest.main()
