(() => {
  'use strict';

  const invoke = (command, args) => {
    const internals = window.__TAURI_INTERNALS__;
    if (!internals || typeof internals.invoke !== 'function') {
      return Promise.reject(new Error('Desktop bridge unavailable'));
    }
    return internals.invoke(command, args);
  };

  const STR = {
    en: {
      'edit.add': 'Add folder',
      'edit.provider': 'Share with',
      'edit.providerOff': 'Off',
      'edit.providerGpt': 'GPT / Dotmai',
      'edit.providerGemini': 'Gemini',
      'edit.providerBoth': 'Both',
      'edit.advanced': 'Folder settings',
      'edit.sameAccess': 'Match GPT rights…',
      'edit.sameAccessSaved': 'Same scoped access saved',
      'edit.sameAccessPending': 'Same-access grant saved · currently unavailable',
      'edit.sameAccessUnavailable': 'Equivalent access is not available for this folder.',
      'edit.fullRenameNote': 'Renaming this folder revokes its saved Gemini same-access grant. Approve the new alias separately if needed.',
      'edit.customAccess': 'Custom Gemini: {mode}',
      'edit.customCommand': ' · commands',
      'edit.commonScope': 'One folder scope and local permission ceiling. New Gemini sharing asks for native confirmation of equivalent GPT rights. Existing narrower grants are unchanged until explicitly upgraded. Full Desktop and commands use the actual eligible host scope.',
      'cn.target': 'Connection',
      'cn.gptTarget': 'ChatGPT / Dotmai',
      'cn.geminiTarget': 'Gemini',
      'cn.routeChoice': 'Route',
      'cn.routeHint': 'Choose a setup view. This does not enable or disable any provider.',
      'cn.advanced': 'Advanced status',
      'cn.wireName': 'Wire server name',
      'cn.pasteName': 'Connector name',
      'cn.description': 'Description',
      'cn.routeReady': 'Route reports locally ready',
      'cn.routeUnverified': 'Route is not verified',
      'cn.otherRoutes': 'Other route settings',
      'cn.readySelected': '{ready} / 4 · {target}',
      'ui.copy': 'Copy',
      'ui.copied': 'Copied',
      'ui.copyFailed': 'Could not copy; check current Core and owner status.',
      'route.copyUrl': 'Copy verified MCP URL…',
      'route.copyCoreUrl': 'Copy Core URL…',
      'route.copyDesktopUrl': 'Copy Desktop URL…',
      'route.localCopyCore': 'Copy local Core URL…',
      'route.localCopyDesktop': 'Copy local Desktop URL…',
      'up.open': 'Open Updates',
      'up.close': 'Close',
      'cn.observation': 'observation',
      'prefs.title': 'Desktop preferences',
      'prefs.autostart': 'Start ComGu on login',
      'prefs.tray': 'Close to tray · keep Core running',
      'prefs.quit': 'Quit ComGu',
      'prefs.unavailable': 'Not available on this installation.',
      'prefs.trayRetained': 'Saved on · tray unavailable now. Turn off to revoke.',
      'prefs.loginRegistered': 'Registered with the OS; system login policy may override.',
      'prefs.loading': 'Checking desktop preferences…',
      'prefs.saved': 'Desktop preference saved.',
      'prefs.failed': 'Could not change the desktop preference.',
      'prefs.note': 'Off by default. Quit stops the owned Core and exits ComGu; closing the window keeps Core only when a supported tray mode is active.',
      'edit.rename': 'Rename',
      'edit.remove': 'Remove',
      'edit.confirm': 'Stop sharing',
      'edit.cancel': 'Cancel',
      'edit.save': 'Save',
      'edit.off': 'Off',
      'edit.read': 'Read',
      'edit.edit': 'Edit',
      'edit.saved': 'Settings saved. Core restarted.',
      'edit.failed': 'Could not save settings.',
      'edit.note': 'Changes restart Core and interrupt active sessions.',
      'edit.readonly': 'Read only',
      'nav.home': 'Home',
      'nav.connections': 'Setup',
      'nav.activity': 'Activity',
      'nav.tools': 'Tools',
      'nav.status': 'Status',
      'sub.checking': 'Checking Core…',
      'sub.connected': 'Core running',
      'sub.connectedFolders': 'Core running · {n} folders',
      'sub.notConnected': 'Not connected',
      'live.checking': 'Checking…',
      'live.up': 'Live',
      'live.off': 'Offline',
      'live.updated': 'updated {time}',
      'live.stale': 'Checking · last known',
      'sub.stale': 'Core status temporarily unavailable',
      'health.lastKnown': '{state} (last reported)',
      'st.lastKnown': 'Last reported · status unavailable; controls disabled',
      'core.busy': 'Core busy; checking again',
      'header.stop': 'Stop Core',
      'header.start': 'Start Core',
      'theme.toLight': 'Switch to light mode',
      'theme.toDark': 'Switch to dark mode',
      'theme.label': 'Switch theme',
      'lang.label': 'Language',
      'home.perms': 'Permissions',
      'home.folders': 'Folders',
      'home.health': 'Health',
      'home.activity': 'Activity',
      'home.readOnly': 'Read-only',
      'home.readWrite': 'Read & write',
      'home.notReported': 'not reported',
      'perm.look': 'Look at files',
      'perm.change': 'Change files',
      'perm.desktop': 'See and use the desktop',
      'perm.programs': 'Run programs',
      'perm.enabled': '{on} of {total} permissions enabled',
      'perm.liveReadOnly': '{on} of {total} permissions active under Read only',
      'perm.revokeGroup': 'Turn off all {total} permissions in this group.',
      'perm.revokeReadOnly': 'Turn off all {total} permissions in this group, including any currently masked by Read only.',
      'perm.enableBlocked': 'Read only permits revoking active permissions, not enabling them.',
      'perm.none': 'No capability data reported yet.',
      'folders.waiting': 'Waiting for settings.summary…',
      'edit.ownerStale': 'Local owner settings temporarily unavailable; showing the last reported folders and grants, with editing disabled.',
      'edit.ownerUnavailable': 'Local owner settings unavailable. Editing is disabled until the next successful check.',
      'folders.notReported': 'not reported by Core yet',
      'folders.empty': 'No folders approved yet.',
      'health.core': 'Core',
      'health.coreVersion': 'Core version',
      'health.desktopVersion': 'Desktop version',
      'health.lease': 'Lease',
      'health.storage': 'Storage',
      'health.admission': 'Admission',
      'health.channels': 'Channels',
      'health.profile': 'Profile',
      'health.admitted': 'admitted',
      'health.notAdmitted': 'not admitted',
      'health.channelsSummary': '{active} active · {refused} refused · {off} off',
      'feed.empty': 'No activity yet. Commands the agent runs appear here.',
      'cn.setup': 'Set up',
      'cn.channels': 'Channels',
      'cn.required': 'Required',
      'cn.optional': 'Optional',
      'cn.geminiReadOnly': 'Read-only files',
      'cn.geminiEditLive': 'Scoped edits reported',
      'cn.geminiFullPatchLive': 'Scoped Core patch operations reported',
      'patch.create': 'Create',
      'patch.edit': 'Edit',
      'patch.move_file': 'Move / rename',
      'patch.delete_file': 'Delete',
      'cn.geminiEditPending': 'Edit backend · not reported live',
      'cn.geminiUnknown': 'Edit status not reported',
      'edit.geminiUnqualifiedLimit': 'Edit is unavailable for this folder under the current native path, permissions or read-only limits.',
      'edit.geminiRetainedUnqualifiedLimit': 'Saved Edit grant retained; editing is currently unavailable for this folder under native path, permission or read-only limits.',
      'step.geminiUnknownDesc': 'Core has not reported a live Gemini edit tool. File access depends on the reported tools and explicit folder grants.',
      'edit.geminiOfferLimit': 'This folder recently qualified for explicit scoped text edits to existing files only. Selecting Edit checks the current folder again and saves a folder grant only; Gemini pairing and each request still require authorization.',
      'edit.geminiQualifiedSaved': 'Saved Edit grant; this folder qualifies for scoped text edits to existing files only. Live Gemini pairing and each request are checked separately.',
      'step.geminiQualifiedDesc': 'Qualifying folders can grant scoped edits to existing files. No live Gemini edit tool is reported for this Core session yet.',
      'step.geminiEditDesc': 'Core reports live scoped existing-file edit tools: {tools}. Each request still requires authorization. No file creation, deletion or rename through these edit tools.',
      'step.geminiFullPatchDesc': 'Core reports apply_patch operations: {rights}, for authorized same-access workspaces. Each workspace and request is checked separately. Legacy Edit and files_patch_v1, where reported, still modify existing files only.',
      'geminiDesktop.title': 'Gemini Full Desktop',
      'geminiDesktop.note': 'Separate opt-in for an authorized Gemini OAuth client to view or control the entire desktop, including switching windows and reading or writing the clipboard, within current local permissions. No background input. Changing this restarts Core and may require pairing again. Turn off to revoke.',
      'geminiDesktop.off': 'Off · no saved Gemini Desktop grant',
      'geminiDesktop.unavailable': 'The owned Core has no admitted Desktop backend; enabling is unavailable.',
      'geminiDesktop.pending': 'Saved on · no authorized Desktop tools reported by Core yet',
      'geminiDesktop.unknown': 'Gemini Desktop grant not reported',
      'geminiDesktop.reported': 'Core reports authorized Desktop tools: {rights}. This is not proof of a live Gemini client connection.',
      'geminiDesktop.screen': 'observe (screen viewing)',
      'geminiDesktop.control': 'computer (foreground mouse and keyboard)',
      'geminiDesktop.clipboard_read': 'computer (clipboard read)',
      'geminiDesktop.clipboard_write': 'computer (clipboard write)',
      'geminiFile.imageLive': 'Core reports view_image for approved image files.',
      'geminiFile.imagePending': 'Image-file viewing not reported live.',
      'geminiFile.commandLive': 'Core reports project command tools: {tools}. Only an explicitly authorized and confined workspace is permitted.',
      'geminiFile.commandPending': 'Project command tools not reported live.',
      'geminiCommand.title': 'Gemini project commands',
      'geminiCommand.off': 'Off · no saved command grant',
      'geminiCommand.on': 'Saved on · revoke here',
      'geminiCommand.savedPending': 'Saved on · not currently qualified. Revoke and approve again if the workspace changed.',
      'geminiCommand.unavailable': 'Enabling is unavailable under the current workspace and permissions.',
      'geminiCommand.note': 'Separate opt-in to read, write and execute commands under the existing ChatGPT Core confinement for this workspace; not implied by Edit. Windows does not confine all reads or network access; Linux does not separately confine GUI or IPC. Commands may have side effects. Changing this restarts Core and may require pairing again.',
      'edit.geminiEditExisting': 'Edit (existing files)',
      'edit.geminiRetained': 'Edit (saved)',
      'edit.geminiLimit': 'Gemini folder grant only. Read and image viewing require the corresponding reported tools; editing and project commands require separate qualification.',
      'edit.geminiRetainedLimit': 'The saved Edit grant is retained, but writes are unavailable for this folder under the currently reported backend.',
      'cn.serverName': 'Server name',
      'cn.channel': 'Channel',
      'cn.state': 'State',
      'cn.notReported': 'not reported by Core yet',
      'step.folder': 'Pick a folder to share',
      'step.folderDesc': 'Choose a folder for MCP file access.',
      'step.folderDescCount': '{n} folders have MCP file access grants.',
      'step.folderWaiting': 'Waiting for settings.summary…',
      'step.core': 'Start Core',
      'step.coreWaiting': 'Waiting for core_status…',
      'step.chatgpt': 'Add it in ChatGPT',
      'step.chatgptDesc': 'Add the Core connector in ChatGPT; the Desktop connector is optional.',
      'step.gemini': 'Connect Gemini',
      'step.geminiDesc': 'Gemini can find and read approved files when the corresponding tools are reported. No live edit tool is reported.',
      'step.routing': 'Route through a tunnel (optional)',
      'step.routingDesc': 'Manage saved OpenAI, Tailscale observation or zrok2 configuration. Live routing is verified separately.',
      'route.setupOpenAi': 'Set up OpenAI Core tunnel',
      'route.setupId': 'OpenAI Core Tunnel ID',
      'route.setupDesktopId': 'Optional separate Desktop tunnel ID',
      'route.enableBothConfirm': 'Enable the saved OpenAI Core and separate Desktop tunnels? This restarts Core, may publish two authorized MCP surfaces, and stops current jobs.',
      'route.desktopInvalid': 'The saved optional Desktop tunnel ID is invalid. Repair the saved provider after disabling it; the existing valid Core tunnel can still be used.',
      'route.desktopSaved': 'A separate Desktop tunnel ID is saved. It uses its own status when the master OpenAI provider is enabled.',
      'route.desktopDistinct': 'Use a different tunnel ID for Desktop or leave it blank.',
      'route.setupKey': 'API key (write only)',
      'route.setupSave': 'Save configuration (keep off)',
      'route.setupNote': 'ComGu saves this key with protection from your Windows account or Linux desktop keyring. If protection is unavailable, saving is refused. A normal install uses the verified bundled helper. Only non-packaged setups or a retained custom helper may need a file selection. This does not start or contact OpenAI.',
      'route.setupConfirm': 'Protect this key and use the verified helper? The provider stays disabled until you explicitly enable it.',
      'route.setupSaved': 'Saved configuration. OpenAI remains disabled.',
      'route.setupFailed': 'Could not save the private provider configuration. Check the ID, key, executable and owner status, then enter them again.',
      'route.setupUnavailable': 'New credential entry is unavailable because private settings-file storage has not been verified for this platform.',
      'route.cloudflaredStart': 'Start Cloudflared Quick Tunnel',
      'route.cloudflaredDetails': 'Show private public URLs',
      'route.cloudflaredStarting': 'Cloudflared helper starting',
      'route.cloudflaredReady': 'Cloudflared helper reports ready (external route unverified)',
      'route.cloudflaredStopped': 'Saved Cloudflared helper stopped. Start requires fresh native confirmation.',
      'route.cloudflaredOriginClosed': 'Saved Quick Tunnel origin is closed until fresh native confirmation.',
      'route.cloudflaredLimit': 'Quick Tunnels are temporary, do not support SSE, and have no uptime guarantee. Live connector compatibility is unverified.',
      'route.cloudflaredUnavailable': 'Cloudflared helper unavailable or configuration refused.',
      'route.cloudflaredCleanup': 'Cloudflared owned-child cleanup not confirmed; do not restart until resolved.',
      'route.cloudflaredConflict': 'Disable the active saved OpenAI or zrok2 Core publication before choosing Quick Tunnel.',
      'route.manualTitle': 'Manual / Cloudflared',
      'route.manualInfo': 'A separate private-path loopback origin for your own HTTPS proxy. Core and Desktop only, never Gemini. No external provider is started or verified.',
      'route.manualPort': 'Local origin port',
      'route.manualEnable': 'Enable local origin',
      'route.manualDisable': 'Disable local origin',
      'route.manualDetails': 'Show private local URLs',
      'route.manualReady': 'Local origin listening (external route unverified)',
      'route.manualRefused': 'Saved port not listening; check the port and restart with a free port.',
      'route.manualDisabled': 'Local origin disabled.',
      'route.manualUnavailable': 'Private owner setup unavailable.',
      'route.setupMissing': 'No valid saved configuration yet. Use OpenAI Core setup.',
      'route.enableSaved': 'Enable saved provider',
      'route.disableSaved': 'Disable saved provider',
      'route.enableConfirm': 'Enable this saved provider? This restarts Core and may publish the authorized MCP route. Current jobs will stop.',
      'route.disableConfirm': 'Disable the saved start preference? This restarts local Core and may interrupt active jobs. It does not independently verify remote route revocation.',
      'route.noSaved': 'Saved provider configuration is missing or invalid. New credentials cannot be entered here.',
      'route.tsManaged': 'Connect Gemini with Tailscale',
      'route.tsManagedNote': 'Use the matching local Tailscale node and a free public HTTPS Funnel route: the node hostname with /comgu, port 8443, or port 10000. ComGu chooses its own private listener. Native confirmation is required before public verification; another owner’s routes are not replaced. Reconfirm after Core restart.',
      'route.tsManagedVerify': 'Verify and connect',
      'route.tsManagedIssuer': 'Public HTTPS issuer',
      'route.tsManagedBusy': 'Verifying or stopping the Tailscale session.',
      'route.tsManagedReady': 'ComGu’s current Tailscale public proof succeeded.',
      'route.tsManagedLost': 'The retained session no longer has current route proof. Stop before verifying another route.',
      'route.tsManagedStop': 'Stop managed Tailscale…',
      'route.tsManagedFailed': 'Tailscale connection was not verified. Check that its local node is online, public Funnel is allowed, the exact hostname matches, and the proposed route is free.',
      'route.tsRepair': 'The earlier OAuth pairing cannot resume. Create a new pairing only after you confirm it.',
      'route.tsInvalid': 'Choose a canonical Tailscale Funnel URL and a shared Gemini folder.',
      'route.tsPolicy': 'HTTPS/Funnel is not enabled for this exact port on your Tailscale node.',
      'route.tsConflict': 'This Tailscale port or route is already in use. ComGu will not replace it.',
      'route.tsRevoked': 'The local approval changed. Authorize this route again if you want to continue.',
      'route.tsDaemon': 'The Tailscale service or its foreground session is unavailable.',
      'route.tsAmbiguous': 'Tailscale did not confirm the exact mapping. The session was closed without retrying; check the local service before trying again.',
      'route.tsPermission': 'Tailscale denied permission to manage this node. ComGu did not enable operator privileges. Use your approved local Tailscale configuration.',
      'route.tsCleanupHold': 'Tailscale has not confirmed the update or removal. ComGu is holding the local port with publication blocked. Recheck setup or inspect Tailscale before restarting ComGu.',
      'route.tsCleanup': 'The local listener is closed, but removal of the Tailscale mapping could not be confirmed. Check Tailscale before reconnecting.',
      'route.tsRecords': 'The saved private route does not match this issuer and current folder grants. ComGu will not overwrite it.',
      'route.tsListener': 'ComGu could not open its private loopback gateway.',
      'route.tsProof': 'The one-time TLS proof did not reach this exact Core listener.',
      'route.tsPairing': 'The current gateway cannot start a new OAuth pairing. Existing live or pending pairing may still be valid.',
      'route.tsManagedStopped': 'ComGu stopped its managed Tailscale session.',
      'route.tsObserveOnly': 'Tailscale controls local observation only. This does not edit Serve or Funnel.',
      'route.tsSetup': 'Set up local Tailscale observation',
      'route.tsIssuer': 'Existing HTTPS /comgu route (not a new URL)',
      'route.tsRoot': 'Approved root alias for the existing route',
      'route.tsPort': 'Existing local mapping port (1024–65535)',
      'route.tsSave': 'Save disabled observation',
      'route.tsSetupNote': 'Use an existing 443 /comgu mapping and the stock local Tailscale daemon. This only saves an observation target, not a listener, route reservation, OAuth authorization or public MCP connection.',
      'route.tsSetupConfirm': 'Save this local observation target without contacting the daemon? Observation stays disabled until explicitly enabled.',
      'route.tsEnableConfirm': 'Enable local Tailscale observation? This restarts Core and interrupts current jobs, but does not publish or alter any Serve or Funnel route.',
      'route.tsSaved': 'Saved local observation target. Tailscale observation stays disabled.',
      'route.tsFailed': 'Could not save the local observation target. Check the approved root, shared /comgu route and port.',
      'route.tsUnavailable': 'New setup requires the stock local Tailscale service and verified private settings storage. It does not configure public routing.',
      'route.tsChooseRoot': 'Choose an approved folder before setting up observation.',
      'route.zrokLimit': 'Hosted zrok2 HTTPS setup and public proof are unavailable for the current owned Core. The existing loopback adapter alone does not prove a public route.',
      'route.zrokHostedTitle': 'Hosted zrok2 · Gemini',
      'route.zrokHostedUnavailable': 'Owner-controlled hosted setup is unavailable for this Core, platform, or current grant.',
      'route.zrokHostedSeparate': 'Hosted Reserved Name setup is separate from the legacy loopback adapter. ComGu does not manage a zrok account or create, change or release hosted shares.',
      'route.zrokHostedRoot': 'Primary Gemini workspace',
      'route.zrokHostedIssuer': 'Your existing HTTPS Reserved Name issuer',
      'route.zrokHostedRootNeeded': 'Share at least one folder with Gemini on Home before verifying this connection.',
      'route.zrokHostedNote': 'Prepare your existing reserved .shares.zrok.io HTTPS share to forward to loopback HTTP address 127.0.0.1, port 43829, using your own zrok setup. Confirm once in ComGu to verify this exact address; choose whether to reconnect it on startup. Stop withdraws consent. No zrok password is required.',
      'route.zrokHostedVerify': 'Verify existing Reserved Name…',
      'route.zrokHostedUnverified': 'The hosted route is not currently proven. Verification is required before OAuth.',
      'route.zrokHostedProven': 'The current public route proof succeeded. Gemini OAuth and actual client access are separate.',
      'route.zrokHostedPaired': 'An OAuth authorization was observed earlier. It is not proof of a current usable token.',
      'route.zrokHostedResumable': 'A retained OAuth pairing is resumable. Use the existing connector; no new credentials are generated.',
      'route.zrokHostedShowUrl': 'Show verified MCP URL…',
      'route.zrokHostedArm': 'Create Gemini OAuth pairing…',
      'route.zrokHostedStop': 'Stop local hosted route…',
      'route.zrokHostedVerifyDone': 'Route proof completed. Check current status before OAuth pairing.',
      'route.zrokHostedStopDone': 'Stopped local hosted route and saved Stop intent. The external share was not changed.',
      'route.zrokHostedFailed': 'Hosted zrok2 action refused. Check the existing route, current Gemini grant and local status.',
      'route.zrokErrorInterstitial': 'The provider showed an interstitial. The route remains closed. Resolve it in your own zrok setup, then explicitly verify again.',
      'route.zrokErrorAccess': 'The provider denied or redirected the proof. The route remains closed.',
      'route.zrokErrorTls': 'The reserved route TLS certificate or handshake was refused.',
      'route.zrokErrorExisting': 'A different hosted route is already retained. Replacement is not supported; do not overwrite its private files.',
      'route.zrokErrorRoot': 'Use the exact reserved HTTPS issuer and select a shared Gemini folder.',
      'route.zrokErrorScope': 'Workspace or owner approval changed. Verify again only after reviewing the grant.',
      'route.zrokErrorPairing': 'A new OAuth pairing window is unavailable. Check whether an existing pairing is still current.',
      'route.zrokErrorState': 'Private route state or persistence could not be confirmed. Check local Core status.',
      'ch.chatgpt_core': 'ChatGPT · Core connector',
      'ch.chatgpt_desktop': 'ChatGPT · Desktop connector',
      'ch.dotmai': 'Dotmai',
      'ch.gemini_gateway': 'Gemini · gateway',
      'ch.oai_tunnel': 'OpenAI tunnel (OAI)',
      'ch.oai_desktop_tunnel': 'OpenAI Desktop tunnel',
      'ch.tailscale': 'Tailscale',
      'ch.zrok2': 'zrok2',
      'chstate.listening': 'listening',
      'chstate.running': 'running',
      'chstate.stopped': 'stopped',
      'chstate.refused': 'refused',
      'chstate.not_configured': 'not configured',
      'job.queued': 'Queued',
      'job.running': 'Running',
      'job.succeeded': 'Succeeded',
      'job.failed': 'Failed',
      'job.cancelled': 'Cancelled',
      'job.timed_out': 'Timed out',
      'job.interrupted': 'Interrupted',
      'core.running': 'Core running',
      'core.not_connected': 'Core not connected',
      'core.token_unavailable': 'Control token unavailable',
      'core.refused': 'Core refused the status request',
      'core.unavailable': 'Core status unavailable',
      'core.no_profile': 'No profile admitted',
      'act.running': 'Running',
      'act.history': 'History',
      'act.detail': 'Job detail',
      'act.all': 'All',
      'act.problems': 'Problems',
      'act.emptyRunning': 'No running jobs.',
      'act.emptyHistory': 'No jobs yet. Commands the agent runs appear here.',
      'act.emptyProblems': 'No problems in this view.',
      'act.clear': 'Show all',
      'act.select': 'Select a job to see the command the agent sent and its output.',
      'act.loading': 'Loading job detail…',
      'act.loadingList': 'Loading…',
      'act.unavailable': 'Activity unavailable.',
      'act.staleSnapshot': 'Last reported activity. Current running state is unknown; elapsed times are frozen.',
      'act.staleDetail': 'Last reported job detail. Current status and output are not verified.',
      'act.detailUnavailable': 'Job detail unavailable.',
      'act.state': 'State',
      'act.kind': 'Kind',
      'act.outcome': 'Outcome',
      'act.created': 'Created',
      'act.started': 'Started',
      'act.finished': 'Finished',
      'act.duration': 'Duration',
      'act.output': 'Output',
      'route.zrokRetryWait': 'The reserved address is temporarily unreachable. ComGu will verify it again automatically. You can also verify now or stop.',
      'route.vaultFailed': 'Your secure credential store is unavailable. Unlock the Ubuntu desktop keyring (Secret Service and libsecret-tools), or sign in as the original Windows user. No key was saved as plain text.',
      'route.zrokBusy': 'A connection operation is in progress. No new proof has been confirmed.',
      'route.zrokResume': 'Automatically verify this connection when ComGu restarts',
      'act.commandTruncated': 'Command truncated for display.',
      'act.command': "Command",
      'act.cwd': "Working directory",
      'act.exit': "Exit code",
      'act.captureLive': "Combined terminal output",
      'act.credentialUnavailable': "Command and output are hidden because ComGu could not check this profile’s saved credentials. Unlock the system credential store and restart ComGu to resume capture. Text that was never recorded cannot be recovered.",
      'act.captureRecorded': "Recorded terminal summary",
      'act.outputTruncated': "Only part of the output was retained.",
      'act.noDetail': "No displayable command or output was recorded for this job.",
      'act.copyCommand': "Copy command",
      'act.copyOutput': "Copy output",
      'route.zrokChallenge': "The Reserved Name did not return this Core’s challenge. Check that your share forwards to 127.0.0.1:43829.",
      'route.zrokReach': "Could not reach the Reserved Name. Check network access and whether your zrok share is running.",
      'route.zrokPort': "Could not start the local zrok listener at 127.0.0.1:43829. Check whether another ComGu instance owns that port.",
      'route.zrokTarget': "The public proof target was refused. Check the HTTPS Reserved Name.",
      'route.zrokChanged': "Verification was cancelled or its approval changed; the route remains closed.",
      'route.zrokRestart': "Stop this connection before changing its restart preference.",
      'act.noOutput': '(no output recorded)',
      'act.noCommand': '(command not recorded)',
      'act.queued': 'queued',
      'act.filter': 'Filter',
      'tl.title': 'Tools',
      'tl.capabilities': 'Capabilities',
      'tl.live': 'live',
      'tl.disabled': 'disabled',
      'tl.empty': 'No tools exposed yet — exposure is built by the first admitted MCP request.',
      'tl.count': '{live} live · {disabled} disabled',
      'tl.capsCount': '{on} of {total} granted',
      'tl.surface': 'Surface',
      'tl.notReported': 'not reported by Core yet',
      'tl.granted': 'granted',
      'tl.revokeReadOnly': 'Granted · revoke this permission',
      'tl.enableBlocked': 'Not granted · cannot enable in Read only',
      'tl.notGranted': 'not granted',
      'surface.core': 'Core',
      'surface.desktop': 'Desktop',
      'surface.gemini': 'Gemini',
      'st.core': 'Core',
      'st.settings': 'Settings',
      'st.stop': 'Stop Core',
      'st.start': 'Start Core',
      'st.stopping': 'Stopping…',
      'st.checking': 'Checking…',
      'st.coreVersion': 'Core version',
      'st.desktopVersion': 'Desktop version',
      'st.lease': 'Lease',
      'st.storage': 'Storage',
      'st.admission': 'Profile admission',
      'st.profile': 'Profile path',
      'st.platform': 'Platform',
      'st.readOnly': 'read-only',
      'st.desktopBackend': 'desktop backend',
      'st.maxJobs': 'max concurrent jobs',
      'st.execSessions': 'exec max sessions',
      'st.execOutput': 'exec output limit',
      'st.logLimit': 'log limit',
      'st.connections': 'channel flags',
      'st.wired': 'wired',
      'st.notWired': 'not wired',
      'st.on': 'on',
      'st.off': 'off',
      'st.none': 'none',
      'st.bytes': '{n} B',
      'st.notReported': 'not reported',
      'st.notReportedYet': 'not reported by Core yet',
      'st.notSet': 'not set — launch with --profile <path>',
      'st.admitted': 'Admitted (v5-only profile)',
      'st.notAdmitted': 'Not admitted — no profile supplied',
      'st.startNote': 'Only a Core started by this app can be stopped here.',
      'st.restart': 'Restart Core',
      'st.busy': 'Working…',
      'st.started': 'Core running.',
      'st.stopped': 'Core stopped.',
      'cn.seen': 'Request received this session',
      'cn.wait': 'No MCP request seen this Core session',
      'cn.details': 'View setup details',
      'cn.refresh': 'Check status',
      'cn.refreshed': 'Channel status checked',
      'cn.checking': 'Already checking channel status…',
      'cn.refreshFailed': 'Channel status unavailable; check the error above.',
      'cn.scopeNote': 'Listening and requests seen describe this Core session, not a verified live provider sign-in.',
      'ui.select': 'Select',
      'ui.selected': 'Text selected. Press Ctrl+C to copy.',
      'step.folderObserver': 'Folder count is limited to the ChatGPT grants reported by Core.',
      'cn.endpointNote': 'Status view shows server names only. When supported, verified connector URLs and OAuth details are shown separately in native owner dialogs.',
      'act.truncated': 'Activity is limited to the reported recent jobs ({n}). Older jobs may not appear.',
      'act.id': 'Job ID',
      'st.stopRequesting': 'Requesting stop…',
      'st.stopRequested': 'Stop requested.',
      'st.stopFailed': 'Stop request failed.',
      'st.settingsReported': 'Reported by Core',
      'st.settingsWaiting': 'Waiting for the Core to answer settings.summary.',
      'st.coreUnavailable': 'Core status unavailable.',
      'st.stateUnavailable': 'Core state unavailable.',
      'st.settingsUnavailable': 'Settings summary unavailable.',
      'up.title': 'Updates',
      'up.state.idle': 'Not checked yet',
      'up.state.checking': 'Checking…',
      'up.state.up_to_date': 'Up to date',
      'up.state.available': 'Update available',
      'up.state.downloading': 'Downloading…',
      'up.state.installing': 'Installing…',
      'up.state.installed': 'Installed',
      'up.state.error': 'Update failed',
      'up.current': 'Current version',
      'up.latest': 'Latest version',
      'up.progress': 'Progress',
      'up.asset': 'Asset',
      'up.check': 'Check for updates',
      'up.install': 'Install update',
      'up.restart': 'Restart ComGu 5 to finish the update.',
      'up.note': 'Updates replace ComGu 5 with a newer ComGu 5 only (5.x → 5.x).',
      'up.unavailable': 'Update status unavailable.',
      'up.checkFailed': 'Update check failed.',
      'up.installFailed': 'Update install failed.',
    },
    th: {
      'edit.add': 'เพิ่มโฟลเดอร์',
      'edit.provider': 'แชร์ให้',
      'edit.providerOff': 'ปิด',
      'edit.providerGpt': 'GPT / Dotmai',
      'edit.providerGemini': 'Gemini',
      'edit.providerBoth': 'ทั้งคู่',
      'edit.advanced': 'ตั้งค่าโฟลเดอร์',
      'edit.sameAccess': 'ใช้สิทธิ์เท่า GPT…',
      'edit.sameAccessSaved': 'บันทึกสิทธิ์แบบเดียวกันแล้ว',
      'edit.sameAccessPending': 'บันทึกสิทธิ์แบบเดียวกันแล้ว · ยังใช้ไม่ได้ในตอนนี้',
      'edit.sameAccessUnavailable': 'โฟลเดอร์นี้ยังไม่รองรับสิทธิ์แบบเดียวกัน',
      'edit.fullRenameNote': 'การเปลี่ยนชื่อโฟลเดอร์นี้จะถอนสิทธิ์ Gemini แบบเดียวกันที่บันทึกไว้ หากต้องการใช้ชื่อใหม่ให้อนุมัติแยกอีกครั้ง',
      'edit.customAccess': 'Gemini แบบกำหนดเอง: {mode}',
      'edit.customCommand': ' · คำสั่ง',
      'edit.commonScope': 'ใช้ขอบเขตโฟลเดอร์และเพดานสิทธิ์ของเครื่องเดียวกัน การเปิด Gemini ใหม่ต้องยืนยันสิทธิ์เท่า GPT ในหน้าต่างระบบ สิทธิ์เดิมที่จำกัดกว่าจะไม่เปลี่ยนเอง Desktop และคำสั่งใช้ได้ตามสิทธิ์ที่เครื่องรองรับจริง',
      'cn.target': 'การเชื่อมต่อ',
      'cn.gptTarget': 'ChatGPT / Dotmai',
      'cn.geminiTarget': 'Gemini',
      'cn.routeChoice': 'เส้นทางเชื่อมต่อ',
      'cn.routeHint': 'เลือกหน้าตั้งค่าเท่านั้น ไม่ได้เปิดหรือปิดผู้ให้บริการ',
      'cn.advanced': 'สถานะขั้นสูง',
      'cn.wireName': 'ชื่อเซิร์ฟเวอร์ในโปรโตคอล',
      'cn.pasteName': 'ชื่อ Connector',
      'cn.description': 'คำอธิบาย',
      'cn.routeReady': 'เส้นทางรายงานว่าพร้อมในเครื่อง',
      'cn.routeUnverified': 'ยังไม่ได้ยืนยันเส้นทาง',
      'cn.otherRoutes': 'ตั้งค่าเส้นทางอื่น',
      'cn.readySelected': '{ready} / 4 · {target}',
      'ui.copy': 'คัดลอก',
      'ui.copied': 'คัดลอกแล้ว',
      'ui.copyFailed': 'คัดลอกไม่ได้ ตรวจสอบ Core และสิทธิ์เจ้าของเครื่อง',
      'route.copyUrl': 'คัดลอก MCP URL ที่ตรวจแล้ว…',
      'route.copyCoreUrl': 'คัดลอก Core URL…',
      'route.copyDesktopUrl': 'คัดลอก Desktop URL…',
      'route.localCopyCore': 'คัดลอก Core URL ในเครื่อง…',
      'route.localCopyDesktop': 'คัดลอก Desktop URL ในเครื่อง…',
      'up.open': 'เปิดหน้าอัปเดต',
      'up.close': 'ปิด',
      'cn.observation': 'สังเกตสถานะ',
      'prefs.title': 'การทำงานของ Desktop',
      'prefs.autostart': 'เปิด ComGu เมื่อลงชื่อเข้าเครื่อง',
      'prefs.tray': 'ย่อไปที่ System Tray · ให้ Core ทำงานต่อ',
      'prefs.quit': 'ออกจาก ComGu',
      'prefs.unavailable': 'การติดตั้งนี้ยังไม่รองรับ',
      'prefs.trayRetained': 'บันทึกว่าเปิดไว้ · ยังใช้ Tray ไม่ได้ในตอนนี้ ปิดเพื่อถอนการตั้งค่าได้',
      'prefs.loginRegistered': 'ลงทะเบียนกับระบบปฏิบัติการแล้ว นโยบายการลงชื่อเข้าเครื่องอาจควบคุมการเปิดจริง',
      'prefs.loading': 'กำลังตรวจสอบค่าของ Desktop…',
      'prefs.saved': 'บันทึกค่าของ Desktop แล้ว',
      'prefs.failed': 'เปลี่ยนค่าของ Desktop ไม่สำเร็จ',
      'prefs.note': 'ปิดเป็นค่าเริ่มต้น การออกจาก ComGu จะหยุด Core ที่โปรแกรมดูแลอยู่ ส่วนการปิดหน้าต่างจะให้ Core ทำงานต่อเมื่อโหมด Tray ที่รองรับทำงานอยู่เท่านั้น',
      'edit.rename': 'เปลี่ยนชื่อ',
      'edit.remove': 'นำออก',
      'edit.confirm': 'ยืนยันเลิกแชร์',
      'edit.cancel': 'ยกเลิก',
      'edit.save': 'บันทึก',
      'edit.off': 'ปิด',
      'edit.read': 'อ่าน',
      'edit.edit': 'แก้ไข',
      'edit.saved': 'บันทึกแล้วและเริ่ม Core ใหม่แล้ว',
      'edit.failed': 'บันทึกไม่ได้',
      'edit.note': 'เมื่อบันทึก Core จะเริ่มใหม่และหยุดเซสชันที่กำลังทำงาน',
      'edit.readonly': 'อ่านอย่างเดียว',
      'nav.home': 'หน้าแรก',
      'nav.connections': 'ตั้งค่า',
      'nav.activity': 'กิจกรรม',
      'nav.tools': 'เครื่องมือ',
      'nav.status': 'สถานะ',
      'sub.checking': 'กำลังตรวจสอบ Core…',
      'sub.connected': 'เชื่อมต่อแล้ว',
      'sub.connectedFolders': 'Core ทำงานอยู่ · {n} โฟลเดอร์',
      'sub.notConnected': 'ยังไม่เชื่อมต่อ',
      'live.checking': 'กำลังตรวจสอบ…',
      'live.up': 'ออนไลน์',
      'live.off': 'ออฟไลน์',
      'live.updated': 'อัปเดต {time}',
      'live.stale': 'กำลังตรวจสอบ · สถานะล่าสุด',
      'sub.stale': 'ยังตรวจสอบสถานะ Core ไม่ได้ชั่วคราว',
      'health.lastKnown': '{state} (ข้อมูลล่าสุดที่ได้รับ)',
      'st.lastKnown': 'ข้อมูลล่าสุด · ยังตรวจสถานะไม่ได้ ปิดการควบคุมไว้',
      'core.busy': 'Core ไม่ว่าง กำลังตรวจสอบอีกครั้ง',
      'header.stop': 'หยุด Core',
      'header.start': 'เริ่ม Core',
      'theme.toLight': 'เปลี่ยนเป็นโหมดสว่าง',
      'theme.toDark': 'เปลี่ยนเป็นโหมดมืด',
      'theme.label': 'เปลี่ยนธีม',
      'lang.label': 'ภาษา',
      'home.perms': 'สิทธิ์การใช้งาน',
      'home.folders': 'โฟลเดอร์',
      'home.health': 'สุขภาพ',
      'home.activity': 'กิจกรรม',
      'home.readOnly': 'อ่านอย่างเดียว',
      'home.readWrite': 'อ่านและเขียน',
      'home.notReported': 'ไม่รายงาน',
      'perm.look': 'ดูไฟล์',
      'perm.change': 'แก้ไขไฟล์',
      'perm.desktop': 'ดูและควบคุมเดสก์ท็อป',
      'perm.programs': 'รันโปรแกรม',
      'perm.enabled': 'เปิดแล้ว {on} จาก {total} สิทธิ์',
      'perm.liveReadOnly': 'ใช้งานอยู่ {on} จาก {total} สิทธิ์ ภายใต้โหมดอ่านอย่างเดียว',
      'perm.revokeGroup': 'ปิดสิทธิ์ทั้งหมด {total} รายการในกลุ่มนี้',
      'perm.revokeReadOnly': 'ปิดสิทธิ์ทั้งหมด {total} รายการในกลุ่มนี้ รวมถึงสิทธิ์ที่ถูกจำกัดชั่วคราวจากโหมดอ่านอย่างเดียว',
      'perm.enableBlocked': 'โหมดอ่านอย่างเดียวอนุญาตให้ถอนสิทธิ์ที่เปิดอยู่ แต่ไม่ให้เปิดสิทธิ์เพิ่ม',
      'perm.none': 'ยังไม่มีการรายงานข้อมูลสิทธิ์',
      'folders.waiting': 'รอ settings.summary…',
      'edit.ownerStale': 'การตั้งค่าของเจ้าของในเครื่องไม่พร้อมชั่วคราว แสดงโฟลเดอร์และสิทธิ์ที่รายงานล่าสุด โดยปิดการแก้ไขไว้',
      'edit.ownerUnavailable': 'การตั้งค่าของเจ้าของในเครื่องไม่พร้อม ปิดการแก้ไขไว้จนกว่าจะตรวจสอบสำเร็จ',
      'folders.notReported': 'Core ยังไม่รายงาน',
      'folders.empty': 'ยังไม่มีโฟลเดอร์ที่อนุมัติ',
      'health.core': 'Core',
      'health.coreVersion': 'เวอร์ชัน Core',
      'health.desktopVersion': 'เวอร์ชันเดสก์ท็อป',
      'health.lease': 'สัญญาเช่า',
      'health.storage': 'ที่เก็บข้อมูล',
      'health.admission': 'การรับโปรไฟล์',
      'health.channels': 'ช่องทาง',
      'health.profile': 'โปรไฟล์',
      'health.admitted': 'รับแล้ว',
      'health.notAdmitted': 'ยังไม่รับ',
      'health.channelsSummary': 'ใช้งาน {active} · ปฏิเสธ {refused} · ปิด {off}',
      'feed.empty': 'ยังไม่มีกิจกรรม คำสั่งที่เอเจนต์รันจะแสดงที่นี่',
      'cn.setup': 'ตั้งค่า',
      'cn.channels': 'ช่องทาง',
      'cn.required': 'จำเป็น',
      'cn.optional': 'ไม่บังคับ',
      'cn.geminiReadOnly': 'ไฟล์แบบอ่านอย่างเดียว',
      'cn.geminiEditLive': 'มีรายงานสิทธิ์แก้ไขแบบจำกัด',
      'cn.geminiFullPatchLive': 'มีรายงานการแก้ไขด้วย Core ตามขอบเขตสิทธิ์',
      'patch.create': 'สร้าง',
      'patch.edit': 'แก้ไข',
      'patch.move_file': 'ย้าย / เปลี่ยนชื่อ',
      'patch.delete_file': 'ลบ',
      'cn.geminiEditPending': 'ระบบแก้ไข · ยังไม่รายงานว่าใช้งานได้',
      'cn.geminiUnknown': 'ยังไม่รายงานสถานะแก้ไข',
      'edit.geminiUnqualifiedLimit': 'โฟลเดอร์นี้ยังใช้การแก้ไขไม่ได้ภายใต้การตรวจสอบตำแหน่งไฟล์ สิทธิ์ หรือข้อจำกัดแบบอ่านอย่างเดียวในปัจจุบัน',
      'edit.geminiRetainedUnqualifiedLimit': 'เก็บสิทธิ์แก้ไขเดิมไว้ แต่ตอนนี้โฟลเดอร์นี้ยังแก้ไขไม่ได้ภายใต้การตรวจสอบตำแหน่งไฟล์ สิทธิ์ หรือข้อจำกัดแบบอ่านอย่างเดียว',
      'step.geminiUnknownDesc': 'Core ยังไม่รายงานเครื่องมือแก้ไข Gemini ที่ใช้งานได้ การเข้าถึงไฟล์ขึ้นอยู่กับเครื่องมือที่รายงานและสิทธิ์โฟลเดอร์ที่อนุมัติโดยตรง',
      'edit.geminiOfferLimit': 'โฟลเดอร์นี้ผ่านการตรวจเงื่อนไขการแก้ไขข้อความในไฟล์เดิมแบบจำกัดล่าสุด การเลือกแก้ไขจะตรวจโฟลเดอร์ปัจจุบันอีกครั้งและบันทึกเฉพาะสิทธิ์โฟลเดอร์ การเชื่อมต่อ Gemini และทุกคำขอยังต้องผ่านการตรวจสิทธิ์',
      'edit.geminiQualifiedSaved': 'บันทึกสิทธิ์แก้ไขแล้ว โฟลเดอร์นี้ผ่านเงื่อนไขการแก้ไขข้อความในไฟล์เดิมแบบจำกัด การเชื่อมต่อ Gemini และแต่ละคำขอจะตรวจสิทธิ์แยกกัน',
      'step.geminiQualifiedDesc': 'อนุญาตการแก้ไขไฟล์เดิมแบบจำกัดในโฟลเดอร์ที่ผ่านเงื่อนไขได้ Core รอบนี้ยังไม่รายงานเครื่องมือแก้ไข Gemini ที่ใช้งานได้',
      'step.geminiEditDesc': 'Core รายงานเครื่องมือแก้ไขไฟล์เดิมแบบจำกัด: {tools} ทุกคำขอยังต้องตรวจสิทธิ์ เครื่องมือเหล่านี้ไม่สร้าง ลบ หรือเปลี่ยนชื่อไฟล์',
      'step.geminiFullPatchDesc': 'Core รายงานการทำงานของ apply_patch: {rights} สำหรับโฟลเดอร์ที่อนุมัติสิทธิ์แบบเดียวกัน แต่ละโฟลเดอร์และคำขอต้องตรวจสิทธิ์แยกกัน สิทธิ์ Edit เดิมและ files_patch_v1 หากรองรับ ยังแก้ได้เฉพาะไฟล์เดิม',
      'geminiDesktop.title': 'Gemini Full Desktop',
      'geminiDesktop.note': 'สิทธิ์แยกสำหรับ Gemini ที่ผ่าน OAuth ให้ดูหรือควบคุมเดสก์ท็อปทั้งหมด รวมถึงสลับหน้าต่างและอ่านหรือเขียนคลิปบอร์ด ภายใต้สิทธิ์ในเครื่องปัจจุบัน ไม่รองรับการควบคุมเบื้องหลัง การเปลี่ยนสิทธิ์จะรีสตาร์ต Core และอาจต้องจับคู่ใหม่ ปิดเพื่อถอนสิทธิ์',
      'geminiDesktop.off': 'ปิด · ไม่มีสิทธิ์ Gemini Desktop ที่บันทึกไว้',
      'geminiDesktop.unavailable': 'Core ในเครื่องยังไม่มีระบบ Desktop ที่ผ่านการตรวจรับ จึงยังเปิดสิทธิ์ไม่ได้',
      'geminiDesktop.pending': 'บันทึกสิทธิ์แล้ว · Core ยังไม่รายงานเครื่องมือ Desktop ที่อนุญาต',
      'geminiDesktop.unknown': 'ยังไม่รายงานสิทธิ์ Gemini Desktop',
      'geminiDesktop.reported': 'Core รายงานเครื่องมือ Desktop ที่อนุญาต: {rights} ยังไม่ใช่หลักฐานว่าเชื่อมต่อ Gemini จริงแล้ว',
      'geminiDesktop.screen': 'observe (ดูหน้าจอ)',
      'geminiDesktop.control': 'computer (เมาส์และแป้นพิมพ์บนหน้าต่างเบื้องหน้า)',
      'geminiDesktop.clipboard_read': 'computer (อ่านคลิปบอร์ด)',
      'geminiDesktop.clipboard_write': 'computer (เขียนคลิปบอร์ด)',
      'geminiFile.imageLive': 'Core รายงาน view_image สำหรับไฟล์รูปภาพที่อนุมัติ',
      'geminiFile.imagePending': 'ยังไม่รายงานเครื่องมือเปิดไฟล์รูปภาพที่ใช้งานได้',
      'geminiFile.commandLive': 'Core รายงานเครื่องมือรันคำสั่งในโครงการ: {tools} ใช้ได้เฉพาะพื้นที่ทำงานที่อนุมัติและจำกัดสิทธิ์โดยตรง',
      'geminiFile.commandPending': 'ยังไม่รายงานเครื่องมือรันคำสั่งในโครงการที่ใช้งานได้',
      'geminiCommand.title': 'คำสั่งโปรเจกต์ Gemini',
      'geminiCommand.off': 'ปิด · ไม่มีสิทธิ์คำสั่งที่บันทึกไว้',
      'geminiCommand.on': 'บันทึกว่าเปิด · ถอนสิทธิ์ที่นี่ได้',
      'geminiCommand.savedPending': 'บันทึกว่าเปิด · โฟลเดอร์ยังไม่ผ่านเงื่อนไขปัจจุบัน หากโฟลเดอร์เปลี่ยนให้ถอนและอนุมัติสิทธิ์อีกครั้ง',
      'geminiCommand.unavailable': 'ไม่สามารถเปิดภายใต้โฟลเดอร์และสิทธิ์ปัจจุบัน',
      'geminiCommand.note': 'สิทธิ์แยกสำหรับอ่าน เขียน และรันคำสั่งภายใต้การจำกัดสิทธิ์เดิมของ ChatGPT Core สำหรับโฟลเดอร์นี้ ไม่ได้รับจากสิทธิ์แก้ไขโดยอัตโนมัติ Windows ไม่จำกัดการอ่านหรือเครือข่ายทั้งหมด ส่วน Linux ไม่จำกัด GUI หรือ IPC แยกต่างหาก คำสั่งอาจเปลี่ยนแปลงข้อมูล การเปลี่ยนสิทธิ์จะรีสตาร์ต Core และอาจต้องจับคู่ใหม่',
      'edit.geminiEditExisting': 'แก้ไข (ไฟล์เดิม)',
      'edit.geminiRetained': 'แก้ไข (สิทธิ์เดิม)',
      'edit.geminiLimit': 'เฉพาะสิทธิ์โฟลเดอร์ Gemini การอ่านและดูรูปต้องมีเครื่องมือที่รายงาน ส่วนการแก้ไขและรันคำสั่งในโครงการต้องตรวจเงื่อนไขแยก',
      'edit.geminiRetainedLimit': 'เก็บสิทธิ์แก้ไขเดิมไว้ แต่โฟลเดอร์นี้ยังเขียนไฟล์ผ่าน Gemini ไม่ได้ตามระบบที่รายงานปัจจุบัน',
      'cn.serverName': 'ชื่อเซิร์ฟเวอร์',
      'cn.channel': 'ช่องทาง',
      'cn.state': 'สถานะ',
      'cn.notReported': 'Core ยังไม่รายงาน',
      'step.folder': 'เลือกโฟลเดอร์ที่จะแชร์',
      'step.folderDesc': 'เลือกโฟลเดอร์สำหรับการเข้าถึงไฟล์ผ่าน MCP',
      'step.folderDescCount': 'มีสิทธิ์เข้าถึงไฟล์ผ่าน MCP {n} โฟลเดอร์',
      'step.folderWaiting': 'รอ settings.summary…',
      'step.core': 'เริ่ม Core',
      'step.coreWaiting': 'รอ core_status…',
      'step.chatgpt': 'เพิ่มใน ChatGPT',
      'step.chatgptDesc': 'เพิ่มคอนเนกเตอร์ Core ใน ChatGPT · คอนเนกเตอร์ Desktop เป็นตัวเลือก',
      'step.gemini': 'เชื่อมต่อ Gemini',
      'step.geminiDesc': 'Gemini ค้นหาและอ่านไฟล์ที่อนุมัติได้เมื่อ Core รายงานเครื่องมือที่เกี่ยวข้อง ยังไม่รายงานเครื่องมือแก้ไขที่ใช้งานได้',
      'step.routing': 'เส้นทางผ่านทันเนล (ไม่บังคับ)',
      'step.routingDesc': 'จัดการการตั้งค่า OpenAI การตรวจ Tailscale หรือ zrok2 ที่บันทึกไว้ สถานะเชื่อมต่อจริงตรวจสอบแยกกัน',
      'route.setupOpenAi': 'ตั้งค่าทันเนล OpenAI Core',
      'route.setupId': 'OpenAI Core Tunnel ID',
      'route.setupKey': 'API key (กรอกได้อย่างเดียว)',
      'route.setupDesktopId': 'Tunnel ID แยกของ Desktop (ไม่บังคับ)',
      'route.enableBothConfirm': 'เปิดใช้ทันเนล Core และ Desktop ของ OpenAI ที่บันทึกไว้หรือไม่? Core จะเริ่มใหม่ อาจเผยแพร่ MCP ที่ได้รับอนุญาตสองเส้นทางและทำให้งานปัจจุบันหยุด',
      'route.desktopInvalid': 'ID แยกสำหรับ Desktop ที่บันทึกไว้ไม่ถูกต้อง ให้แก้การตั้งค่าหลังปิดผู้ให้บริการ โดยยังใช้ Core tunnel ที่ถูกต้องได้',
      'route.desktopSaved': 'มี ID แยกสำหรับ Desktop ที่บันทึกไว้ โดยจะแสดงสถานะแยกเมื่อเปิดผู้ให้บริการ OpenAI',
      'route.desktopDistinct': 'ใช้ Tunnel ID ของ Desktop ที่ต่างจาก Core หรือเว้นว่างไว้',
      'route.setupSave': 'บันทึกการตั้งค่า (ยังไม่เปิดใช้)',
      'route.setupNote': 'ComGu ปกป้องคีย์ด้วยบัญชี Windows หรือคลังคีย์ของเดสก์ท็อป Linux หากปกป้องคีย์ไม่ได้ จะไม่บันทึก รุ่นติดตั้งปกติใช้ตัวช่วยที่ตรวจสอบแล้วในชุดติดตั้ง ต้องเลือกไฟล์เองเฉพาะเมื่อไม่ได้ติดตั้งจากแพ็กเกจหรือมีการตั้งค่าตัวช่วยเองไว้ ขั้นตอนนี้ไม่เริ่มหรือเชื่อมต่อ OpenAI',
      'route.setupConfirm': 'เก็บคีย์อย่างปลอดภัยและใช้ตัวช่วยที่ตรวจสอบแล้วหรือไม่? ผู้ให้บริการจะยังปิดอยู่จนกว่าคุณจะเปิดใช้เอง',
      'route.setupSaved': 'บันทึกการตั้งค่าแล้ว OpenAI ยังปิดอยู่',
      'route.setupFailed': 'บันทึกการตั้งค่าส่วนตัวไม่สำเร็จ ตรวจสอบ ID คีย์ ไฟล์โปรแกรม และสิทธิ์เจ้าของ จากนั้นกรอกใหม่',
      'route.setupUnavailable': 'ยังไม่สามารถกรอกคีย์ใหม่ได้ เพราะยังไม่ได้ตรวจยืนยันการปกป้องไฟล์ตั้งค่าบนระบบนี้',
      'route.cloudflaredStart': 'เริ่ม Cloudflared Quick Tunnel',
      'route.cloudflaredDetails': 'แสดง URL สาธารณะแบบลับ',
      'route.cloudflaredStarting': 'กำลังเริ่ม Cloudflared',
      'route.cloudflaredReady': 'Cloudflared รายงานว่าพร้อม (ยังไม่ตรวจเส้นทางภายนอก)',
      'route.cloudflaredStopped': 'Cloudflared ที่บันทึกไว้หยุดทำงาน ต้องยืนยันผ่านหน้าต่างระบบใหม่ก่อนเริ่ม',
      'route.cloudflaredOriginClosed': 'origin ของ Quick Tunnel ปิดอยู่จนกว่าจะยืนยันผ่านหน้าต่างระบบใหม่',
      'route.cloudflaredLimit': 'Quick Tunnel เป็น URL ชั่วคราว ไม่รองรับ SSE และไม่รับประกัน uptime ยังไม่ได้ตรวจสอบการเชื่อมต่อจริง',
      'route.cloudflaredUnavailable': 'Cloudflared ไม่พร้อมหรือการตั้งค่าไม่ผ่านการตรวจสอบ',
      'route.cloudflaredCleanup': 'ยังยืนยันการปิด process ของ Cloudflared ไม่ได้ อย่าเริ่มใหม่จนกว่าจะแก้ไข',
      'route.cloudflaredConflict': 'ปิดการเผยแพร่ Core ผ่าน OpenAI หรือ zrok2 ที่บันทึกไว้ก่อนเลือก Quick Tunnel',
      'route.manualTitle': 'Manual / Cloudflared',
      'route.manualInfo': 'ช่องทาง loopback แยกแบบใช้พาธลับ สำหรับ HTTPS proxy ที่คุณจัดการเอง เฉพาะ Core และ Desktop ไม่รวม Gemini ไม่เปิดหรือตรวจสอบผู้ให้บริการภายนอก',
      'route.manualPort': 'พอร์ต origin ในเครื่อง',
      'route.manualEnable': 'เปิด origin ในเครื่อง',
      'route.manualDisable': 'ปิด origin ในเครื่อง',
      'route.manualDetails': 'แสดง URL ลับในเครื่อง',
      'route.manualReady': 'origin ในเครื่องพร้อม (ยังไม่ตรวจสอบเส้นทางภายนอก)',
      'route.manualRefused': 'พอร์ตที่บันทึกไม่พร้อม ตรวจสอบแล้วเลือกพอร์ตที่ว่างเพื่อเริ่มใหม่',
      'route.manualDisabled': 'ปิด origin ในเครื่องแล้ว',
      'route.manualUnavailable': 'ไม่สามารถยืนยันสิทธิ์เจ้าของสำหรับการตั้งค่าได้',
      'route.setupMissing': 'ยังไม่มีการตั้งค่าที่ใช้ได้ ให้ใช้ขั้นตอนตั้งค่า OpenAI Core',
      'route.enableSaved': 'เปิดใช้ผู้ให้บริการที่บันทึกไว้',
      'route.disableSaved': 'ปิดใช้ผู้ให้บริการที่บันทึกไว้',
      'route.enableConfirm': 'เปิดใช้ผู้ให้บริการที่บันทึกไว้นี้หรือไม่? Core จะเริ่มใหม่และอาจเผยแพร่เส้นทาง MCP ที่ได้รับอนุญาต งานที่กำลังทำจะหยุด',
      'route.disableConfirm': 'ปิดการเริ่มผู้ให้บริการที่บันทึกไว้หรือไม่? Core ในเครื่องจะเริ่มใหม่และอาจทำให้งานหยุดลง การทำเช่นนี้ไม่ได้ยืนยันแยกต่างหากว่าเส้นทางภายนอกถูกยกเลิกแล้ว',
      'route.noSaved': 'ไม่พบการตั้งค่าที่บันทึกไว้หรือการตั้งค่าไม่ถูกต้อง ยังป้อนข้อมูลเชื่อมต่อใหม่ในหน้านี้ไม่ได้',
      'route.tsManaged': 'เชื่อม Gemini ด้วย Tailscale',
      'route.tsManagedNote': 'ใช้โหนด Tailscale ในเครื่องและเส้นทาง HTTPS Funnel ที่ว่าง: ชื่อโฮสต์พร้อม /comgu หรือพอร์ต 8443 หรือ 10000 ComGu เลือกพอร์ตภายในเอง ต้องยืนยันด้วยหน้าต่างระบบก่อนเปิดเส้นทาง ไม่แทนที่เส้นทางอื่น และต้องยืนยันใหม่หลังเริ่ม Core ใหม่',
      'route.tsManagedVerify': 'ตรวจสอบและเชื่อมต่อ',
      'route.tsManagedIssuer': 'ที่อยู่ HTTPS สาธารณะ',
      'route.tsManagedBusy': 'กำลังตรวจสอบหรือหยุดการเชื่อมต่อ Tailscale',
      'route.tsManagedReady': 'ตรวจสอบเส้นทาง Tailscale สาธารณะของ ComGu ผ่านแล้ว',
      'route.tsManagedLost': 'ยังไม่มีผลตรวจเส้นทางปัจจุบันของเซสชันเดิม กรุณาหยุดก่อนตรวจใหม่',
      'route.tsManagedStop': 'หยุด Tailscale ที่ ComGu จัดการ…',
      'route.tsManagedFailed': 'ยังตรวจสอบการเชื่อมต่อ Tailscale ไม่ผ่าน ตรวจว่าโหนดในเครื่องออนไลน์ เปิดใช้ Funnel ได้ ชื่อโฮสต์ตรงกัน และเส้นทางที่จะใช้ว่างอยู่',
      'route.tsRepair': 'ใช้การจับคู่ OAuth เดิมต่อไม่ได้ ให้สร้างการจับคู่ใหม่เมื่อคุณยืนยันเท่านั้น',
      'route.tsInvalid': 'เลือก URL Tailscale Funnel ที่ถูกต้องและโฟลเดอร์ที่แชร์ให้ Gemini',
      'route.tsPolicy': 'โหนด Tailscale นี้ยังไม่ได้เปิด HTTPS/Funnel สำหรับพอร์ตที่เลือก',
      'route.tsConflict': 'พอร์ตหรือเส้นทาง Tailscale นี้ถูกใช้งานอยู่ ComGu จะไม่แทนที่',
      'route.tsRevoked': 'สิทธิ์อนุมัติในเครื่องเปลี่ยนไป ยืนยันใหม่หากต้องการใช้เส้นทางนี้',
      'route.tsDaemon': 'บริการ Tailscale หรือเซสชัน foreground ยังใช้งานไม่ได้',
      'route.tsAmbiguous': 'Tailscale ยังไม่ยืนยันการผูกเส้นทางที่ตรงกัน เซสชันถูกปิดโดยไม่ลองซ้ำ ตรวจบริการในเครื่องก่อนลองใหม่',
      'route.tsPermission': 'Tailscale ปฏิเสธสิทธิ์จัดการโหนดนี้ ComGu ไม่ได้เปิดสิทธิ์ operator ให้เอง ใช้การตั้งค่า Tailscale ที่คุณอนุมัติไว้',
      'route.tsCleanupHold': 'Tailscale ยังไม่ยืนยันการเปลี่ยนแปลงหรือถอนเส้นทาง ComGu ยึดพอร์ตในเครื่องและปิดการเผยแพร่ไว้ ตรวจการตั้งค่าใหม่หรือตรวจ Tailscale ก่อนเริ่ม ComGu ใหม่',
      'route.tsCleanup': 'ปิดตัวรับการเชื่อมต่อในเครื่องแล้ว แต่ยังยืนยันการถอนเส้นทาง Tailscale ไม่ได้ ตรวจสอบ Tailscale ก่อนเชื่อมต่อใหม่',
      'route.tsRecords': 'ข้อมูลเส้นทางส่วนตัวเดิมไม่ตรงกับที่อยู่หรือสิทธิ์โฟลเดอร์ปัจจุบัน ComGu จะไม่เขียนทับ',
      'route.tsListener': 'ComGu เปิด gateway แบบ loopback ส่วนตัวไม่ได้',
      'route.tsProof': 'การตรวจ TLS ครั้งเดียวไม่ได้กลับมาที่ตัวรับการเชื่อมต่อของ Core นี้',
      'route.tsPairing': 'Gateway ปัจจุบันยังสร้างการจับคู่ OAuth ใหม่ไม่ได้ การจับคู่เดิมที่ยังใช้งานหรือรอยืนยันอาจยังไม่หมดอายุ',
      'route.tsManagedStopped': 'ComGu หยุดเซสชัน Tailscale ที่จัดการแล้ว',
      'route.tsObserveOnly': 'Tailscale ควบคุมเฉพาะการตรวจสอบจากเครื่องนี้ ไม่แก้ไข Serve หรือ Funnel',
      'route.tsSetup': 'ตั้งค่าการตรวจ Tailscale จากเครื่องนี้',
      'route.tsIssuer': 'เส้นทาง HTTPS /comgu ที่มีอยู่แล้ว (ไม่ใช่ URL ใหม่)',
      'route.tsRoot': 'ชื่อย่อโฟลเดอร์ที่อนุมัติสำหรับเส้นทางเดิม',
      'route.tsPort': 'พอร์ตในเครื่องของการตั้งค่าเดิม (1024–65535)',
      'route.tsSave': 'บันทึกแบบปิดการตรวจสอบไว้',
      'route.tsSetupNote': 'ใช้เส้นทาง /comgu พอร์ต HTTPS 443 ที่มีอยู่แล้วและ daemon Tailscale มาตรฐานของเครื่อง ขั้นตอนนี้บันทึกเป้าหมายการตรวจสอบเท่านั้น ไม่สร้างตัวรับการเชื่อมต่อ จองเส้นทาง อนุญาต OAuth หรือเชื่อมต่อ MCP สาธารณะ',
      'route.tsSetupConfirm': 'บันทึกเป้าหมายการตรวจสอบในเครื่องโดยไม่ติดต่อ daemon หรือไม่? การตรวจสอบจะยังปิดอยู่จนกว่าคุณจะเปิดใช้เอง',
      'route.tsEnableConfirm': 'เปิดการตรวจ Tailscale ในเครื่องหรือไม่? Core จะเริ่มใหม่และงานปัจจุบันจะหยุด แต่จะไม่เผยแพร่หรือเปลี่ยน Serve/Funnel',
      'route.tsSaved': 'บันทึกเป้าหมายการตรวจสอบแล้ว การตรวจ Tailscale ยังปิดอยู่',
      'route.tsFailed': 'บันทึกเป้าหมายการตรวจสอบไม่สำเร็จ ตรวจสอบโฟลเดอร์ที่อนุมัติ เส้นทาง /comgu และพอร์ต',
      'route.tsUnavailable': 'การตั้งค่าใหม่ต้องใช้ Tailscale มาตรฐานของเครื่องและไฟล์ตั้งค่าส่วนตัวที่ตรวจยืนยันแล้ว โดยไม่เปลี่ยนเส้นทางสาธารณะ',
      'route.tsChooseRoot': 'เลือกโฟลเดอร์ที่อนุมัติก่อนตั้งค่าการตรวจสอบ',
      'route.zrokLimit': 'Core ปัจจุบันยังไม่พร้อมสำหรับการตั้งค่า hosted zrok2 และการตรวจเส้นทางสาธารณะ อะแดปเตอร์ loopback เดิมเพียงอย่างเดียวไม่ได้ยืนยันเส้นทางสาธารณะ',
      'route.zrokHostedTitle': 'Hosted zrok2 · Gemini',
      'route.zrokHostedUnavailable': 'Core นี้ ระบบปฏิบัติการนี้ หรือสิทธิ์ปัจจุบันยังไม่พร้อมสำหรับการตั้งค่า hosted โดยเจ้าของเครื่อง',
      'route.zrokHostedSeparate': 'การตั้งค่า Hosted Reserved Name แยกจากอะแดปเตอร์ loopback เดิม ComGu ไม่จัดการบัญชี zrok ไม่สร้าง ไม่เปลี่ยน และไม่ยกเลิก share ภายนอก',
      'route.zrokHostedRoot': 'โฟลเดอร์หลักของ Gemini',
      'route.zrokHostedIssuer': 'HTTPS Reserved Name ของคุณที่มีอยู่แล้ว',
      'route.zrokHostedRootNeeded': 'เลือกแชร์อย่างน้อยหนึ่งโฟลเดอร์กับ Gemini ที่หน้าแรกก่อนยืนยันการเชื่อมต่อ',
      'route.zrokHostedNote': 'ตั้งค่า share HTTPS .shares.zrok.io เดิมของคุณให้ส่งต่อผ่าน HTTP ไปยัง 127.0.0.1 พอร์ต 43829 ในเครื่อง ผ่าน zrok ที่คุณจัดการเอง ยืนยันที่หน้าต่างของ ComGu เพื่อตรวจที่อยู่นี้และเลือกว่าจะให้เชื่อมต่ออีกครั้งเมื่อเริ่มระบบหรือไม่ กดหยุดเพื่อถอนการอนุญาต ไม่ต้องใช้รหัสผ่าน zrok',
      'route.zrokHostedVerify': 'ตรวจ Reserved Name ที่มีอยู่แล้ว…',
      'route.zrokHostedUnverified': 'เส้นทาง hosted ยังไม่ได้รับการยืนยันในขณะนี้ ต้องตรวจก่อนเริ่ม OAuth',
      'route.zrokHostedProven': 'ตรวจเส้นทางสาธารณะปัจจุบันสำเร็จแล้ว การจับคู่ OAuth และการใช้ Gemini จริงเป็นคนละขั้นตอน',
      'route.zrokHostedPaired': 'เคยพบการอนุญาต OAuth แต่ไม่ได้ยืนยันว่าโทเคนยังใช้ได้',
      'route.zrokHostedResumable': 'การจับคู่ OAuth เดิมยังใช้ต่อได้ ใช้คอนเนกเตอร์เดิมโดยไม่สร้างข้อมูลเข้าสู่ระบบใหม่',
      'route.zrokHostedShowUrl': 'แสดง MCP URL ที่ตรวจแล้ว…',
      'route.zrokHostedArm': 'สร้างการจับคู่ Gemini OAuth…',
      'route.zrokHostedStop': 'หยุดเส้นทาง hosted ในเครื่อง…',
      'route.zrokHostedVerifyDone': 'ตรวจเส้นทางเสร็จแล้ว ตรวจสถานะปัจจุบันก่อนจับคู่ OAuth',
      'route.zrokHostedStopDone': 'หยุดเส้นทาง hosted ในเครื่องและบันทึกคำสั่งหยุดแล้ว ไม่ได้เปลี่ยน share ภายนอก',
      'route.zrokHostedFailed': 'การดำเนินการ hosted zrok2 ถูกปฏิเสธ ตรวจสอบเส้นทางเดิม สิทธิ์ Gemini ปัจจุบัน และสถานะในเครื่อง',
      'route.zrokErrorInterstitial': 'ผู้ให้บริการแสดงหน้าคั่น เส้นทางยังปิดอยู่ ให้จัดการใน zrok ของคุณเองแล้วสั่งตรวจอีกครั้ง',
      'route.zrokErrorAccess': 'ผู้ให้บริการปฏิเสธหรือเปลี่ยนเส้นทางการตรวจ เส้นทางยังปิดอยู่',
      'route.zrokErrorTls': 'ใบรับรอง TLS หรือการเชื่อมต่อ TLS ของเส้นทางถูกปฏิเสธ',
      'route.zrokErrorExisting': 'มีข้อมูลเส้นทาง hosted อื่นอยู่แล้ว ยังไม่รองรับการแทนที่ อย่าเขียนทับไฟล์ส่วนตัว',
      'route.zrokErrorRoot': 'ใช้ HTTPS Reserved Name ให้ตรงและเลือกโฟลเดอร์ที่แชร์กับ Gemini แล้ว',
      'route.zrokErrorScope': 'สิทธิ์โฟลเดอร์หรือการอนุมัติของเจ้าของเปลี่ยน ตรวจสอบสิทธิ์ก่อนสั่งตรวจอีกครั้ง',
      'route.zrokErrorPairing': 'ยังสร้างช่วงจับคู่ OAuth ใหม่ไม่ได้ ตรวจสอบว่าการจับคู่เดิมยังใช้ได้หรือไม่',
      'route.zrokErrorState': 'ยังยืนยันการรักษาสถานะเส้นทางส่วนตัวหรือการบันทึกไม่ได้ ตรวจสอบสถานะ Core ในเครื่อง',
      'ch.chatgpt_core': 'ChatGPT · คอนเนกเตอร์ Core',
      'ch.chatgpt_desktop': 'ChatGPT · คอนเนกเตอร์ Desktop',
      'ch.dotmai': 'Dotmai',
      'ch.gemini_gateway': 'Gemini · เกตเวย์',
      'ch.oai_tunnel': 'ทันเนล OpenAI (OAI)',
      'ch.oai_desktop_tunnel': 'ทันเนล OpenAI Desktop',
      'ch.tailscale': 'Tailscale',
      'ch.zrok2': 'zrok2',
      'chstate.listening': 'กำลังฟัง',
      'chstate.running': 'ทำงาน',
      'chstate.stopped': 'หยุดแล้ว',
      'chstate.refused': 'ถูกปฏิเสธ',
      'chstate.not_configured': 'ยังไม่ตั้งค่า',
      'job.queued': 'ในคิว',
      'job.running': 'กำลังทำงาน',
      'job.succeeded': 'สำเร็จ',
      'job.failed': 'ล้มเหลว',
      'job.cancelled': 'ยกเลิกแล้ว',
      'job.timed_out': 'หมดเวลา',
      'job.interrupted': 'ถูกขัดจังหวะ',
      'core.running': 'Core กำลังทำงาน',
      'core.not_connected': 'Core ไม่ได้เชื่อมต่อ',
      'core.token_unavailable': 'โทเคนควบคุมไม่พร้อม',
      'core.refused': 'Core ปฏิเสธคำขอสถานะ',
      'core.unavailable': 'สถานะ Core ไม่พร้อม',
      'core.no_profile': 'ยังไม่รับโปรไฟล์',
      'act.running': 'กำลังทำงาน',
      'act.history': 'ประวัติ',
      'act.detail': 'รายละเอียดงาน',
      'act.all': 'ทั้งหมด',
      'act.problems': 'ปัญหา',
      'act.emptyRunning': 'ไม่มีงานที่กำลังทำงาน',
      'act.emptyHistory': 'ยังไม่มีงาน คำสั่งที่เอเจนต์รันจะแสดงที่นี่',
      'act.emptyProblems': 'ไม่มีปัญหาในมุมมองนี้',
      'act.clear': 'แสดงทั้งหมด',
      'act.select': 'เลือกงานเพื่อดูคำสั่งที่เอเจนต์ส่งมาและผลลัพธ์',
      'act.loading': 'กำลังโหลดรายละเอียดงาน…',
      'act.loadingList': 'กำลังโหลด…',
      'act.unavailable': 'กิจกรรมไม่พร้อมใช้งาน',
      'act.staleSnapshot': 'กิจกรรมที่รายงานล่าสุด ยังไม่ทราบว่างานกำลังทำอยู่หรือไม่ เวลาที่ใช้หยุดไว้ชั่วคราว',
      'act.staleDetail': 'รายละเอียดงานที่รายงานล่าสุด ยังไม่ได้ตรวจสอบสถานะและผลลัพธ์ปัจจุบัน',
      'act.detailUnavailable': 'รายละเอียดงานไม่พร้อมใช้งาน',
      'act.state': 'สถานะ',
      'act.kind': 'ประเภท',
      'act.outcome': 'ผลลัพธ์',
      'act.created': 'สร้าง',
      'act.started': 'เริ่ม',
      'act.finished': 'เสร็จ',
      'act.duration': 'ระยะเวลา',
      'act.output': 'ผลลัพธ์',
      'route.zrokRetryWait': 'ยังเข้าถึงที่อยู่ที่จองไว้ไม่ได้ชั่วคราว ComGu จะตรวจให้อัตโนมัติ หรือจะตรวจตอนนี้หรือกดหยุดก็ได้',
      'route.vaultFailed': 'ยังเปิดที่เก็บรหัสของระบบไม่ได้ ปลดล็อกคีย์ริงบน Ubuntu (Secret Service และ libsecret-tools) หรือเข้า Windows ด้วยผู้ใช้เดิม ไม่ได้บันทึกคีย์เป็นข้อความธรรมดา',
      'route.zrokBusy': 'กำลังดำเนินการกับการเชื่อมต่อ ยังไม่ยืนยันผลการตรวจเส้นทางรอบนี้',
      'route.zrokResume': 'ยืนยันการเชื่อมต่อนี้อีกครั้งโดยอัตโนมัติเมื่อเริ่ม ComGu ใหม่',
      'act.commandTruncated': 'คำสั่งถูกตัดเพื่อแสดงผล',
      'act.command': "คำสั่ง",
      'act.cwd': "โฟลเดอร์ทำงาน",
      'act.exit': "รหัสจบการทำงาน",
      'act.captureLive': "ผลลัพธ์เทอร์มินัลรวม",
      'act.credentialUnavailable': "ซ่อนคำสั่งและผลลัพธ์เพราะ ComGu ตรวจสอบข้อมูลลับที่เก็บไว้ในโปรไฟล์นี้ไม่ได้ ให้ปลดล็อกคลังข้อมูลลับของระบบแล้วเปิด ComGu ใหม่เพื่อบันทึกงานถัดไป ข้อความที่ไม่ได้บันทึกไว้จะเรียกคืนไม่ได้",
      'act.captureRecorded': "สรุปผลลัพธ์ที่บันทึกไว้",
      'act.outputTruncated': "แสดงเฉพาะส่วนที่บันทึกไว้",
      'act.noDetail': "งานนี้ไม่ได้บันทึกคำสั่งหรือผลลัพธ์สำหรับแสดง",
      'act.copyCommand': "คัดลอกคำสั่ง",
      'act.copyOutput': "คัดลอกผลลัพธ์",
      'route.zrokChallenge': "ชื่อที่จองไม่ได้ส่งคำยืนยันกลับมา ตรวจว่า share ชี้ไปยัง 127.0.0.1:43829",
      'route.zrokReach': "ติดต่อชื่อที่จองไม่ได้ ตรวจเครือข่ายและตรวจว่า zrok share ยังทำงานอยู่",
      'route.zrokPort': "เปิดพอร์ต 43829 ในเครื่องไม่ได้ ตรวจว่ามี ComGu อื่นใช้พอร์ตอยู่หรือไม่",
      'route.zrokTarget': "ไม่อนุญาตให้ตรวจปลายทางนี้ ตรวจชื่อ HTTPS ที่จองไว้",
      'route.zrokChanged': "การยืนยันถูกยกเลิกหรือสิทธิ์เปลี่ยน เส้นทางนี้ยังปิดอยู่",
      'route.zrokRestart': "หยุดการเชื่อมต่อนี้ก่อนเปลี่ยนการยืนยันอัตโนมัติหลังเปิดโปรแกรม",
      'act.noOutput': '(ไม่มีการบันทึกผลลัพธ์)',
      'act.noCommand': '(ไม่ได้บันทึกคำสั่ง)',
      'act.queued': 'ในคิว',
      'act.filter': 'ตัวกรอง',
      'tl.title': 'เครื่องมือ',
      'tl.capabilities': 'ความสามารถ',
      'tl.live': 'ใช้งาน',
      'tl.disabled': 'ปิด',
      'tl.empty': 'ยังไม่มีเครื่องมือที่เปิดเผย — จะถูกสร้างเมื่อมีคำขอ MCP แรกที่ได้รับอนุญาต',
      'tl.count': 'ใช้งาน {live} · ปิด {disabled}',
      'tl.capsCount': 'อนุญาต {on} จาก {total}',
      'tl.surface': 'พื้นผิว',
      'tl.notReported': 'Core ยังไม่รายงาน',
      'tl.granted': 'อนุญาต',
      'tl.revokeReadOnly': 'อนุญาตอยู่ · ถอนสิทธิ์นี้',
      'tl.enableBlocked': 'ไม่อนุญาต · เปิดสิทธิ์เพิ่มในโหมดอ่านอย่างเดียวไม่ได้',
      'tl.notGranted': 'ไม่อนุญาต',
      'surface.core': 'Core',
      'surface.desktop': 'Desktop',
      'surface.gemini': 'Gemini',
      'st.core': 'Core',
      'st.settings': 'การตั้งค่า',
      'st.stop': 'หยุด Core',
      'st.start': 'เริ่ม Core',
      'st.stopping': 'กำลังหยุด…',
      'st.checking': 'กำลังตรวจสอบ…',
      'st.coreVersion': 'เวอร์ชัน Core',
      'st.desktopVersion': 'เวอร์ชันเดสก์ท็อป',
      'st.lease': 'สัญญาเช่า',
      'st.storage': 'ที่เก็บข้อมูล',
      'st.admission': 'การรับโปรไฟล์',
      'st.profile': 'พาธโปรไฟล์',
      'st.platform': 'แพลตฟอร์ม',
      'st.readOnly': 'อ่านอย่างเดียว',
      'st.desktopBackend': 'ดีสก์ท็อปแบ็กเอนด์',
      'st.maxJobs': 'งานพร้อมกันสูงสุด',
      'st.execSessions': 'เซสชัน exec สูงสุด',
      'st.execOutput': 'ขีดจำกัดผลลัพธ์ exec',
      'st.logLimit': 'ขีดจำกัดบันทึก',
      'st.connections': 'แฟล็กช่องทาง',
      'st.wired': 'เชื่อมแล้ว',
      'st.notWired': 'ยังไม่เชื่อม',
      'st.on': 'เปิด',
      'st.off': 'ปิด',
      'st.none': 'ไม่มี',
      'st.bytes': '{n} B',
      'st.notReported': 'ไม่รายงาน',
      'st.notReportedYet': 'Core ยังไม่รายงาน',
      'st.notSet': 'ยังไม่ตั้งค่า — เปิดด้วย --profile <path>',
      'st.admitted': 'รับโปรไฟล์แล้ว (โปรไฟล์ v5)',
      'st.notAdmitted': 'ยังไม่รับโปรไฟล์ — ไม่ได้ระบุโปรไฟล์',
      'st.startNote': 'ควบคุมได้เฉพาะ Core ที่เริ่มจากแอปนี้',
      'st.restart': 'เริ่ม Core ใหม่',
      'st.busy': 'กำลังดำเนินการ…',
      'st.started': 'Core ทำงานแล้ว',
      'st.stopped': 'หยุด Core แล้ว',
      'cn.seen': 'ได้รับคำขอในรอบนี้แล้ว',
      'cn.wait': 'ยังไม่พบคำขอ MCP ในรอบ Core นี้',
      'cn.details': 'ดูรายละเอียดการตั้งค่า',
      'cn.refresh': 'ตรวจสถานะ',
      'cn.refreshed': 'ตรวจสถานะช่องทางแล้ว',
      'cn.checking': 'กำลังตรวจสถานะช่องทางอยู่…',
      'cn.refreshFailed': 'ตรวจสถานะช่องทางไม่ได้ ดูข้อผิดพลาดด้านบน',
      'cn.scopeNote': 'สถานะการรับฟังและคำขอเป็นข้อมูลในรอบ Core นี้ ไม่ได้ยืนยันว่าผู้ให้บริการยังลงชื่อเข้าใช้อยู่',
      'ui.select': 'เลือก',
      'ui.selected': 'เลือกข้อความแล้ว กด Ctrl+C เพื่อคัดลอก',
      'step.folderObserver': 'จำนวนโฟลเดอร์จำกัดเฉพาะสิทธิ์ ChatGPT ที่ Core รายงาน',
      'cn.endpointNote': 'หน้านี้แสดงเฉพาะชื่อเซิร์ฟเวอร์ หากรองรับ URL ที่ตรวจแล้วและข้อมูล OAuth จะแสดงแยกในหน้าต่างระบบของเจ้าของเครื่อง',
      'act.truncated': 'แสดงเฉพาะงานล่าสุดที่ Core รายงาน ({n}) งานเก่าอาจไม่ปรากฏ',
      'act.id': 'รหัสงาน',
      'st.stopRequesting': 'กำลังขอหยุด…',
      'st.stopRequested': 'ส่งคำขอหยุดแล้ว',
      'st.stopFailed': 'คำขอหยุดล้มเหลว',
      'st.settingsReported': 'Core รายงาน',
      'st.settingsWaiting': 'รอ Core ตอบ settings.summary',
      'st.coreUnavailable': 'สถานะ Core ไม่พร้อม',
      'st.stateUnavailable': 'สถานะ Core ไม่พร้อม',
      'st.settingsUnavailable': 'สรุปการตั้งค่าไม่พร้อม',
      'up.title': 'อัปเดต',
      'up.state.idle': 'ยังไม่ได้ตรวจสอบ',
      'up.state.checking': 'กำลังตรวจสอบ…',
      'up.state.up_to_date': 'เป็นเวอร์ชันล่าสุด',
      'up.state.available': 'มีอัปเดตใหม่',
      'up.state.downloading': 'กำลังดาวน์โหลด…',
      'up.state.installing': 'กำลังติดตั้ง…',
      'up.state.installed': 'ติดตั้งแล้ว',
      'up.state.error': 'อัปเดตล้มเหลว',
      'up.current': 'เวอร์ชันปัจจุบัน',
      'up.latest': 'เวอร์ชันล่าสุด',
      'up.progress': 'ความคืบหน้า',
      'up.asset': 'ไฟล์ติดตั้ง',
      'up.check': 'ตรวจสอบอัปเดต',
      'up.install': 'ติดตั้งอัปเดต',
      'up.restart': 'รีสตาร์ท ComGu 5 เพื่อให้การอัปเดตเสร็จสมบูรณ์',
      'up.note': 'การอัปเดตแทนที่ ComGu 5 ด้วย ComGu 5 รุ่นใหม่เท่านั้น (5.x → 5.x)',
      'up.unavailable': 'สถานะอัปเดตไม่พร้อมใช้งาน',
      'up.checkFailed': 'ตรวจสอบอัปเดตล้มเหลว',
      'up.installFailed': 'ติดตั้งอัปเดตล้มเหลว',
    },
  };

  Object.assign(STR.en, {
    'common.connect': 'Connect',
    'common.disconnect': 'Disconnect',
    'setup.geminiCheck': 'Check again',
    'setup.geminiConnect': 'Connect Gemini',
    'setup.geminiOpen': 'Open Gemini connected apps',
    'setup.geminiZrokHeading': 'Use an existing zrok v2 address',
    'home.runChecks': 'Run checks',
    'home.notSetUp': 'Not set up yet',
    'home.verifiedLink': 'verified link',
    'home.problemCount': '{count} problems',
    'home.problemOne': '1 problem',
    'permissions.cap.browse.label': 'Browse folders',
    'permissions.cap.search.label': 'Search files',
    'permissions.cap.read.label': 'Read files',
    'permissions.cap.metadata.label': 'File metadata',
    'permissions.cap.create.label': 'Create files',
    'permissions.cap.edit.label': 'Edit files',
    'permissions.cap.move.label': 'Move / rename',
    'permissions.cap.deleteFile.label': 'Delete files',
    'permissions.cap.command.label': 'Run commands',
    'permissions.cap.screen.label': 'See the screen',
    'permissions.cap.control.label': 'Control mouse and keyboard',
    'permissions.cap.clipboardRead.label': 'Read clipboard',
    'permissions.cap.clipboardWrite.label': 'Write clipboard',
    'setup.showAllSteps': 'Show all steps',
    'setup.hideFinishedSteps': 'Hide finished steps',
    'setup.pickFolder': 'Pick a folder to share',
    'setup.addInChatgpt': 'Add it in ChatGPT',
    'setup.folderIntro': 'Nothing outside the folders you approve is reachable. Do this first — the tunnel will not start with nothing to serve.',
    'setup.chooseFolder': 'Choose folder',
    'setup.createTunnel': 'Create a tunnel',
    'setup.createTunnelIntro': 'Open Tunnels on the OpenAI platform and create one. Pick the same workspace you use in ChatGPT — a tunnel in another workspace will not show up later. Then copy its ID.',
    'setup.openTunnels': 'Open Tunnels',
    'setup.tunnelIdCore': 'Tunnel ID — Core connector',
    'setup.tunnelIdDesktop': 'Tunnel ID — Desktop connector',
    'setup.optional': 'optional',
    'setup.desktopTunnelHelp': 'Screen and mouse/keyboard control are a separate connector, so they need a second tunnel. Create another one and paste its ID here. Leave it empty to keep desktop control off in ChatGPT.',
    'setup.createApiKey': 'Create an API key',
    'setup.createApiKeyIntro': 'Create a key of type Restricted and give it only Tunnels: Read and Tunnels: Use. Leave everything else on None. Copy it once — the platform will not show it again.',
    'setup.openApiKeys': 'Open API keys',
    'setup.tunnelApiKey': 'Tunnel API key',
    'setup.removeStoredApiKey': 'Remove stored API key',
    'setup.startTunnel': 'Start the tunnel',
    'setup.chatgptIntro': 'Turn on Developer mode in ChatGPT, then create one app per connector card below. Keep the exact names and settings shown here.',
    'setup.chatgptExactCard': 'Use the exact name and description from the card — copy them, do not invent your own.',
    'setup.openApps': 'Open Apps',
    "legacy.connect": "Connect",
    "legacy.advanced": "Advanced — method, program, startup",
    "legacy.device": "Device actions",
    "legacy.deviceEmpty": "No device actions observed since ComGu opened.",
    "legacy.deviceScope": "Open a command to see its screened input and output. File contents and secret fields are not recorded in session receipts.",
    "classic.nativeAuth": "Use the authentication method for the route you approved. Do not share secret addresses.",
    "classic.saveOnly": "Save without connecting",
    "classic.gptIntro": "Set up ChatGPT / Dotmai",
    "classic.tailscale": "Use Tailscale",
    "classic.lastCall": "last Core/Desktop tool call",
    "classic.addGeminiFolder": "Add a read-only Gemini folder; GPT stays off",
    "classic.addGptFolder": "Add a folder for GPT",
    "classic.addShort": "Add",
    "classic.selectGeminiRoot": "Choose an approved folder for Gemini in Folders.",
    "classic.headerScope": "ChatGPT / Dotmai · OpenAI Core tunnel",
    "classic.transport.unknown": "Not verified",
    "classic.transport.verified": "Connected",
    "classic.transport.pending": "Connecting…",
    "classic.transport.error": "Connection failed",
    "classic.transport.off": "Not connected",
    "classic.keyProtected": "Stored in protected OS credential storage. The key is never displayed again.",
    "classic.keyRecovery": "Existing key needs protected storage. Unlock the OS key store before recovery.",
    "classic.keyMissing": "No protected key saved.",
    "classic.reenterKey": "Enter a restricted key for this configuration.",
    "classic.invalidId": "Enter a valid OpenAI tunnel ID.",
    "classic.connectRequested": "Connection requested. Waiting for the tunnel to verify.",
    "classic.choosePairing": "Choose the connection whose pairing details you want to see.",
    "classic.tokenUnconfirmed": "No usable token has been reported. Token exchange may be pending or a new authorized pairing may be needed.",
    "classic.chooseDisconnect": "Choose the zrok or Tailscale connection to disconnect.",
    "classic.pairingView": "View / replace pairing details",
    "geminiAccounts.title": "Paired Gemini accounts",
    "geminiAccounts.count": "{count} of {max} accounts paired",
    "geminiAccounts.empty": "No Gemini account is paired yet.",
    "geminiAccounts.clientPrefix": "Client {prefix}",
    "geminiAccounts.pairedAt": "Paired",
    "geminiAccounts.lastUsed": "Last used",
    "geminiAccounts.neverUsed": "Not used yet",
    "geminiAccounts.unknownTime": "Unknown",
    "geminiAccounts.active": "Access token active",
    "geminiAccounts.expired": "Access token expired; refresh available",
    "geminiAccounts.refreshExpired": "Refresh expired; pair again",
    "geminiAccounts.revoke": "Revoke account",
    "geminiAccounts.revoked": "Gemini account revoked",
    "geminiAccounts.revokeFailed": "Could not revoke that Gemini account.",
    "geminiAccounts.add": "Add another account",
    "geminiAccounts.addUnavailable": "Add another account requires exactly one verified Gemini route.",
    "geminiAccounts.limit": "All 8 Gemini account slots are in use. Revoke an account before adding another.",
    "geminiAccounts.routeZrok": "zrok2",
    "geminiAccounts.routeTailscale": "Tailscale",
    "classic.resume": "Resume saved route",
    "classic.observed": "Observed",
    "classic.notObserved": "Not yet observed",
    "classic.local": "Local Core",
    "classic.https": "Verified HTTPS route",
    "classic.oauth": "OAuth session resumable",
    "classic.request": "Authenticated request",
    "classic.setupRemaining": "Setup needs attention",
    "classic.uptime": "Uptime",
    "classic.calls": "Tool calls",
    "classic.errors": "Tool errors",
    "classic.checks": "Local diagnostics",
    "classic.check.ok": "OK",
    "classic.check.error": "Error",
    "classic.check.info": "Info",
    "classic.check.not_run": "Not run",
    "classic.checksFailed": "Local checks unavailable.",
    "classic.phase.complete": "Completed",
    "classic.phase.observed": "Observed",
    "classic.copyScope": "Copy exports filtered, redacted session events only. Open a job to copy its command or screened output.",
    "classic.boundedEvents": "Older session events are no longer retained.",
    "classic.openFailed": "The setup link could not be opened.",
    "classic.startupUpdates": "Check for updates on startup",
  });
  Object.assign(STR.th, {
    'common.connect': 'เชื่อมต่อ',
    'common.disconnect': 'ตัดการเชื่อมต่อ',
    'setup.geminiCheck': 'ตรวจอีกครั้ง',
    'setup.geminiConnect': 'เชื่อม Gemini',
    'setup.geminiOpen': 'เปิดหน้าจัดการแอปของ Gemini',
    'setup.geminiZrokHeading': 'ใช้ที่อยู่ zrok v2 ที่มีอยู่',
    'home.runChecks': 'ตรวจสอบการเชื่อมต่อ',
    'home.notSetUp': 'ยังไม่ได้ตั้งค่า',
    'home.verifiedLink': 'ลิงก์ที่ยืนยันแล้ว',
    'home.problemCount': 'มีปัญหา {count} รายการ',
    'home.problemOne': 'มีปัญหา 1 รายการ',
    'permissions.cap.browse.label': 'ดูโฟลเดอร์',
    'permissions.cap.search.label': 'ค้นหาไฟล์',
    'permissions.cap.read.label': 'อ่านไฟล์',
    'permissions.cap.metadata.label': 'ข้อมูลไฟล์',
    'permissions.cap.create.label': 'สร้างไฟล์',
    'permissions.cap.edit.label': 'แก้ไขไฟล์',
    'permissions.cap.move.label': 'ย้าย / เปลี่ยนชื่อ',
    'permissions.cap.deleteFile.label': 'ลบไฟล์',
    'permissions.cap.command.label': 'รันคำสั่ง',
    'permissions.cap.screen.label': 'ดูหน้าจอ',
    'permissions.cap.control.label': 'ควบคุมเมาส์และคีย์บอร์ด',
    'permissions.cap.clipboardRead.label': 'อ่านคลิปบอร์ด',
    'permissions.cap.clipboardWrite.label': 'เขียนคลิปบอร์ด',
    'setup.showAllSteps': 'แสดงทุกขั้นตอน',
    'setup.hideFinishedSteps': 'ซ่อนขั้นตอนที่เสร็จแล้ว',
    'setup.pickFolder': 'เลือกโฟลเดอร์ที่จะแชร์',
    'setup.addInChatgpt': 'เพิ่มใน ChatGPT',
    'setup.folderIntro': 'ChatGPT เข้าถึงได้เฉพาะโฟลเดอร์ที่คุณอนุญาต เริ่มจากขั้นตอนนี้ก่อน เพราะ Tunnel จะยังไม่เริ่มถ้าไม่มีโฟลเดอร์ให้ใช้งาน',
    'setup.chooseFolder': 'เลือกโฟลเดอร์',
    'setup.createTunnel': 'สร้าง Tunnel',
    'setup.createTunnelIntro': 'เปิดหน้า Tunnels บน OpenAI แล้วสร้าง Tunnel ใน workspace เดียวกับที่ใช้ใน ChatGPT จากนั้นคัดลอก ID มาใส่ที่นี่',
    'setup.openTunnels': 'เปิดหน้า Tunnels',
    'setup.tunnelIdCore': 'Tunnel ID — Core connector',
    'setup.tunnelIdDesktop': 'Tunnel ID — Desktop connector',
    'setup.optional': 'ไม่บังคับ',
    'setup.desktopTunnelHelp': 'การดูหน้าจอและควบคุมเมาส์/คีย์บอร์ดใช้ connector แยก จึงต้องมี Tunnel อีกตัว สร้างเพิ่มแล้ววาง ID ที่นี่ หรือเว้นว่างไว้ถ้าไม่ต้องการเปิด desktop control ใน ChatGPT',
    'setup.createApiKey': 'สร้าง API key',
    'setup.createApiKeyIntro': 'สร้าง API key แบบ Restricted แล้วเปิดเฉพาะ Tunnels: Read และ Tunnels: Use ส่วนสิทธิ์อื่นให้เป็น None จากนั้นคัดลอก key เก็บไว้ เพราะหน้าระบบจะไม่แสดงซ้ำ',
    'setup.openApiKeys': 'เปิดหน้า API keys',
    'setup.tunnelApiKey': 'Tunnel API key',
    'setup.removeStoredApiKey': 'ลบ API key ที่บันทึกไว้',
    'setup.startTunnel': 'เริ่ม Tunnel',
    'setup.chatgptIntro': 'เปิด Developer mode ใน ChatGPT แล้วสร้าง app แยกตาม connector card ด้านล่าง โดยใช้ชื่อและการตั้งค่าตามที่แสดงไว้ตรงนี้',
    'setup.chatgptExactCard': 'ใช้ชื่อและคำอธิบายจาก card ตามเดิม อย่าตั้งชื่อใหม่เอง',
    'setup.openApps': 'เปิด Apps',
    "legacy.connect": "เชื่อมต่อ",
    "legacy.advanced": "ขั้นสูง: วิธีเชื่อมต่อ โปรแกรม และการเริ่มต้น",
    "legacy.device": "การใช้เครื่องมือ",
    "legacy.deviceEmpty": "ยังไม่มีการใช้เครื่องมือตั้งแต่เปิด ComGu",
    "legacy.deviceScope": "กดคำสั่งเพื่อดูคำสั่งและผลลัพธ์ที่ผ่านการคัดกรอง ใบรับกิจกรรมจะไม่เก็บเนื้อหาไฟล์หรือข้อมูลลับ",
    "classic.nativeAuth": "ใช้วิธียืนยันตัวตนของเส้นทางที่คุณอนุมัติ อย่าเผยแพร่ที่อยู่ลับ",
    "classic.saveOnly": "บันทึกโดยยังไม่เชื่อมต่อ",
    "classic.gptIntro": "ตั้งค่า ChatGPT / Dotmai",
    "classic.tailscale": "ใช้ Tailscale",
    "classic.lastCall": "การเรียกเครื่องมือ Core/Desktop ล่าสุด",
    "classic.addGeminiFolder": "เพิ่มโฟลเดอร์สำหรับ Gemini แบบอ่านอย่างเดียว โดยไม่เปิดสิทธิ์ GPT",
    "classic.addGptFolder": "เพิ่มโฟลเดอร์สำหรับ GPT",
    "classic.addShort": "เพิ่ม",
    "classic.selectGeminiRoot": "เลือกโฟลเดอร์ที่อนุมัติให้ Gemini ในรายการโฟลเดอร์",
    "classic.headerScope": "ChatGPT / Dotmai · อุโมงค์ OpenAI Core",
    "classic.transport.unknown": "ยังไม่ยืนยัน",
    "classic.transport.verified": "เชื่อมต่อแล้ว",
    "classic.transport.pending": "กำลังเชื่อมต่อ…",
    "classic.transport.error": "เชื่อมต่อไม่สำเร็จ",
    "classic.transport.off": "ยังไม่เชื่อมต่อ",
    "classic.keyProtected": "เก็บคีย์ในที่เก็บข้อมูลลับของระบบแล้ว โดยจะไม่แสดงคีย์ซ้ำ",
    "classic.keyRecovery": "ต้องย้ายคีย์เดิมเข้าที่เก็บข้อมูลลับ ปลดล็อกที่เก็บข้อมูลลับของระบบก่อนกู้คืน",
    "classic.keyMissing": "ยังไม่มีคีย์ในที่เก็บข้อมูลลับ",
    "classic.reenterKey": "กรอกคีย์แบบจำกัดสิทธิ์สำหรับการตั้งค่านี้",
    "classic.invalidId": "กรอก Tunnel ID ของ OpenAI ให้ถูกต้อง",
    "classic.connectRequested": "เริ่มเชื่อมต่อแล้ว กำลังรอผลยืนยันจากอุโมงค์",
    "classic.choosePairing": "เลือกการเชื่อมต่อที่ต้องการดูข้อมูลจับคู่",
    "classic.tokenUnconfirmed": "ยังไม่พบโทเคนที่ยืนยันว่าใช้ได้ อาจกำลังแลกโทเคนหรือจำเป็นต้องจับคู่ใหม่โดยยืนยันอีกครั้ง",
    "classic.chooseDisconnect": "เลือกตัดการเชื่อมต่อ zrok หรือ Tailscale ที่ต้องการ",
    "classic.pairingView": "ดู / เปลี่ยนข้อมูลจับคู่",
    "geminiAccounts.title": "บัญชี Gemini ที่จับคู่แล้ว",
    "geminiAccounts.count": "จับคู่แล้ว {count} จาก {max} บัญชี",
    "geminiAccounts.empty": "ยังไม่มีบัญชี Gemini ที่จับคู่",
    "geminiAccounts.clientPrefix": "ไคลเอนต์ {prefix}",
    "geminiAccounts.pairedAt": "จับคู่เมื่อ",
    "geminiAccounts.lastUsed": "ใช้ล่าสุด",
    "geminiAccounts.neverUsed": "ยังไม่ได้ใช้",
    "geminiAccounts.unknownTime": "ไม่ทราบ",
    "geminiAccounts.active": "โทเคนเข้าถึงยังใช้ได้",
    "geminiAccounts.expired": "โทเคนเข้าถึงหมดอายุ แต่ต่ออายุได้",
    "geminiAccounts.refreshExpired": "โทเคนต่ออายุหมดอายุ ต้องจับคู่ใหม่",
    "geminiAccounts.revoke": "ถอนบัญชี",
    "geminiAccounts.revoked": "ถอนบัญชี Gemini แล้ว",
    "geminiAccounts.revokeFailed": "ถอนบัญชี Gemini ไม่สำเร็จ",
    "geminiAccounts.add": "เพิ่มบัญชีอีก",
    "geminiAccounts.addUnavailable": "เพิ่มบัญชีได้เมื่อมีเส้นทาง Gemini ที่ยืนยันแล้วหนึ่งเส้นทางเท่านั้น",
    "geminiAccounts.limit": "ใช้ครบ 8 ช่องบัญชี Gemini แล้ว ถอนบัญชีก่อนเพิ่มบัญชีใหม่",
    "geminiAccounts.routeZrok": "zrok2",
    "geminiAccounts.routeTailscale": "Tailscale",
    "classic.resume": "เชื่อมต่อที่อยู่เดิม",
    "classic.observed": "พบแล้ว",
    "classic.notObserved": "ยังไม่พบ",
    "classic.local": "Core ในเครื่อง",
    "classic.https": "เส้นทาง HTTPS ที่ยืนยันแล้ว",
    "classic.oauth": "ใช้เซสชัน OAuth เดิมต่อได้",
    "classic.request": "คำขอที่ยืนยันตัวตนแล้ว",
    "classic.setupRemaining": "ยังตั้งค่าไม่ครบ",
    "classic.uptime": "เวลาที่เปิดใช้งาน",
    "classic.calls": "การเรียกเครื่องมือ",
    "classic.errors": "ข้อผิดพลาดเครื่องมือ",
    "classic.checks": "ผลตรวจภายในเครื่อง",
    "classic.check.ok": "ผ่าน",
    "classic.check.error": "ผิดพลาด",
    "classic.check.info": "ข้อมูล",
    "classic.check.not_run": "ยังไม่ได้ตรวจ",
    "classic.checksFailed": "ไม่สามารถตรวจสอบภายในเครื่องได้",
    "classic.phase.complete": "เสร็จแล้ว",
    "classic.phase.observed": "พบคำขอ",
    "classic.copyScope": "คัดลอกเฉพาะเหตุการณ์ของรอบนี้ที่กรองข้อมูลลับแล้ว หากต้องการคัดลอกคำสั่งหรือผลลัพธ์ให้เปิดงานนั้น",
    "classic.boundedEvents": "เหตุการณ์เก่าเกินจำนวนที่เก็บไว้",
    "classic.openFailed": "ไม่สามารถเปิดลิงก์ตั้งค่าได้",
    "classic.startupUpdates": "ตรวจหาอัปเดตเมื่อเปิดแอป",
  });

  let lang = 'en';
  function t(key, vars) {
    let text = (STR[lang] && STR[lang][key]) || STR.en[key] || key;
    if (vars) {
      for (const name of Object.keys(vars)) {
        text = text.split('{' + name + '}').join(String(vars[name]));
      }
    }
    return text;
  }

  const stateLabels = {
    queued: 'job.queued',
    running: 'job.running',
    succeeded: 'job.succeeded',
    failed: 'job.failed',
    cancelled: 'job.cancelled',
    timed_out: 'job.timed_out',
    interrupted: 'job.interrupted',
  };

  const coreStateLabels = {
    running: 'core.running',
    not_connected: 'core.not_connected',
    token_unavailable: 'core.token_unavailable',
    refused: 'core.refused',
    unavailable: 'core.unavailable',
    busy: 'core.busy',
    no_profile: 'core.no_profile',
  };

  const channelStateLabels = {
    listening: 'chstate.listening',
    running: 'chstate.running',
    stopped: 'chstate.stopped',
    refused: 'chstate.refused',
    not_configured: 'chstate.not_configured',
  };

  const grantNames = [
    'browse',
    'search',
    'read',
    'metadata',
    'create',
    'edit',
    'move_file',
    'delete_file',
    'command',
    'screen',
    'control',
    'clipboard_read',
    'clipboard_write',
  ];

  const grantGroups = [
    { id: 'look', nameKey: 'perm.look', grants: ['browse', 'search', 'read', 'metadata'] },
    { id: 'change', nameKey: 'perm.change', grants: ['create', 'edit', 'move_file', 'delete_file'] },
    { id: 'desktop', nameKey: 'perm.desktop', grants: ['screen', 'control', 'clipboard_read', 'clipboard_write'] },
    { id: 'programs', nameKey: 'perm.programs', grants: ['command'] },
  ];

  const CHANNELS = [
    'chatgpt_core',
    'chatgpt_desktop',
    'dotmai',
    'gemini_gateway',
    'oai_tunnel',
    'tailscale',
    'zrok2',
  ];

  const CHANNEL_NAMES = {
    chatgpt_core: 'ch.chatgpt_core',
    chatgpt_desktop: 'ch.chatgpt_desktop',
    dotmai: 'ch.dotmai',
    gemini_gateway: 'ch.gemini_gateway',
    oai_tunnel: 'ch.oai_tunnel',
    oai_desktop_tunnel: 'ch.oai_desktop_tunnel',
    tailscale: 'ch.tailscale',
    zrok2: 'ch.zrok2',
  };

  const SURFACES = ['core', 'desktop', 'gemini'];

  const elements = {
    subtitle: document.getElementById('subtitle'),
    version: document.getElementById('version'),
    localeSelect: document.getElementById('locale-select'),
    themeToggle: document.getElementById('theme-toggle'),
    themeIcon: document.getElementById('theme-icon'),
    live: document.getElementById('live'),
    liveState: document.getElementById('live-state'),
    liveNote: document.getElementById('live-note'),
    power: document.getElementById('power'),
    powerLabel: document.getElementById('power-label'),
    homeError: document.getElementById('home-error'),
    readOnlyTag: document.getElementById('read-only-tag'),
    permsBody: document.getElementById('perms-body'),
    foldersCount: document.getElementById('folders-count'),
    foldersBody: document.getElementById('folders-body'),
    healthBody: document.getElementById('health-body'),
    feedBody: document.getElementById('feed-body'),
    connectionsError: document.getElementById('connections-error'),
    setupCount: document.getElementById('setup-count'),
    setupBody: document.getElementById('setup-body'),
    channelsCount: document.getElementById('channels-count'),
    channelsBody: document.getElementById('channels-body'),
    activityError: document.getElementById('activity-error'),
    runningCount: document.getElementById('running-count'),
    runningList: document.getElementById('running-list'),
    historyList: document.getElementById('history-list'),
    detailCard: document.getElementById('detail-card'),
    detailTag: document.getElementById('detail-tag'),
    detailBody: document.getElementById('detail-body'),
    serverName: document.getElementById('server-name'),
    toolsCount: document.getElementById('tools-count'),
    toolsList: document.getElementById('tools-list'),
    capsCount: document.getElementById('caps-count'),
    capsList: document.getElementById('caps-list'),
    statusError: document.getElementById('status-error'),
    coreTag: document.getElementById('core-tag'),
    coreBody: document.getElementById('core-body'),
    settingsTag: document.getElementById('settings-tag'),
    settingsBody: document.getElementById('settings-body'),
    updateTag: document.getElementById('update-tag'),
    updateBody: document.getElementById('update-body'),
    toast: document.getElementById('toast'),
    filterSeg: document.getElementById('filter-seg'),
    surfaceSeg: document.getElementById('surface-seg'),
    navButtons: [...document.querySelectorAll('.nav-btn')],
    panels: [...document.querySelectorAll('.panel')],
    filterButtons: [...document.querySelectorAll('[data-filter]')],
    surfaceButtons: [...document.querySelectorAll('[data-surface]')],
  };

  const state = {
    page: 'home',
    core: null,
    coreError: null,
    coreFresh: false,
    tools: null,
    toolsError: null,
    toolsFresh: false,
    connections: null,
    connectionsError: null,
    connectionsFresh: false,
    settings: null,
    editor: null,
    editorFresh: false,
    editorStatus: null,
    settingsError: null,
    activity: null,
    activityError: null,
    activityFresh: false,
    activityAt: 0,
    selectedId: null,
    detail: null,
    detailError: null,
    detailFresh: false,
    detailLoading: false,
    detailState: null,
    detailAt: 0,
    filter: 'device',
    receipts: null, health: null, checks: null, checksBusy: false,
    openGroup: null, showFinished: false,
    surface: 'core',
    stopping: false,
    actionMessage: '',
    actionError: null,
    lastStatusAt: null,
    update: null,
    updateError: null,
    updateAction: null,
    desktopPrefs: null,
    desktopPrefsError: false,
    desktopPrefsBusy: false,
  };

  const busy = {
    core: false,
    tools: false,
    connections: false,
    settings: false,
    activity: false,
    update: false,
    updateAction: false,
    desktopPrefs: false,
  };
  let actionEpoch = 0;
  let ownerEpoch = 0;
  let detailRequest = 0;
  let pageGeneration = 0;
  let updatePollTimer = null;
  let projectionTail = Promise.resolve();
  let activeCycle = null;
  const rendered = {};
  let toastTimer = null;

  function changed(name, key) {
    if (rendered[name] === key) return false;
    rendered[name] = key;
    return true;
  }

  function clearRendered() {
    for (const name of Object.keys(rendered)) delete rendered[name];
  }

  function setText(element, text) {
    if (element && element.textContent !== text) element.textContent = text;
  }

  function toast(message) {
    elements.toast.textContent = message;
    elements.toast.hidden = false;
    window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      elements.toast.hidden = true;
    }, 2200);
  }

  function empty(text) {
    const paragraph = document.createElement('p');
    paragraph.className = 'empty';
    paragraph.textContent = text;
    return paragraph;
  }

  function hint(text) {
    const paragraph = document.createElement('p');
    paragraph.className = 'hint';
    paragraph.textContent = text;
    return paragraph;
  }

  function tag(text, extraClass) {
    const element = document.createElement('span');
    element.className = 'tag' + (extraClass ? ' ' + extraClass : '');
    element.textContent = text;
    return element;
  }

  function kvRow(label, value) {
    const row = document.createElement('div');
    row.className = 'row';
    const name = document.createElement('span');
    name.textContent = label;
    const code = document.createElement('code');
    code.textContent = value;
    code.title = value;
    row.append(name, code);
    return row;
  }

  function formatTime(ms) {
    if (typeof ms !== 'number' || !Number.isFinite(ms)) return '—';
    const date = new Date(ms);
    const now = new Date();
    const time = date.toLocaleTimeString([], {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    });
    return date.toDateString() === now.toDateString()
      ? time
      : date.toLocaleDateString() + ' ' + time;
  }

  function formatClock(ms) {
    if (typeof ms !== 'number' || !Number.isFinite(ms)) return '';
    return new Date(ms).toLocaleTimeString([], {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    });
  }

  function formatDuration(startedAt, finishedAt) {
    if (typeof startedAt !== 'number' || !Number.isFinite(startedAt)) return '—';
    const end = typeof finishedAt === 'number' && Number.isFinite(finishedAt)
      ? finishedAt
      : Date.now();
    const seconds = Math.max(0, Math.floor((end - startedAt) / 1000));
    if (seconds < 60) return seconds + 's';
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) return minutes + 'm ' + (seconds % 60) + 's';
    const hours = Math.floor(minutes / 60);
    return hours + 'h ' + (minutes % 60) + 'm';
  }

  function jobStateLabel(value) {
    return t(stateLabels[value] || value);
  }

  function coreStateLabel(value) {
    return t(coreStateLabels[value] || 'core.unavailable');
  }

  function channelStateLabel(value) {
    return t(channelStateLabels[value] || 'chstate.not_configured');
  }

  function isActiveState(value) {
    return value === 'listening' || value === 'running';
  }

  function channelDotClass(value) {
    if (!state.connectionsFresh) return '';
    if (isActiveState(value)) return 'is-on';
    if (value === 'refused') return 'is-bad';
    return '';
  }

  function channelTagClass(value) {
    if (!state.connectionsFresh) return '';
    if (isActiveState(value)) return 'is-live';
    if (value === 'refused') return 'is-bad';
    return '';
  }

  function isProblem(job) {
    if (job.state === 'failed' || job.state === 'cancelled'
      || job.state === 'timed_out' || job.state === 'interrupted') {
      return true;
    }
    return typeof job.outcome_code === 'string'
      && job.outcome_code !== ''
      && job.outcome_code !== 'succeeded';
  }

  function coreRunning() {
    return !!(state.core && state.core.core === 'running');
  }

  function pickSurface(data, id) {
    if (!data || !Array.isArray(data.surfaces)) return null;
    for (const surface of data.surfaces) {
      if (surface.surface === id) return surface;
    }
    return null;
  }

  function surfaceServer(id) {
    const surface = pickSurface(state.tools, id);
    return surface && surface.server_name ? surface.server_name : '';
  }

  function channelLookup() {
    const map = {};
    if (state.connections && Array.isArray(state.connections.channels)) {
      for (const channel of state.connections.channels) map[channel.channel] = channel;
    }
    return map;
  }

  function channelSummary() {
    if (!state.connections || !Array.isArray(state.connections.channels)) {
      return t('st.notReported');
    }
    let active = 0;
    let refused = 0;
    let off = 0;
    for (const channel of state.connections.channels) {
      if (isActiveState(channel.state)) active += 1;
      else if (channel.state === 'refused') refused += 1;
      else off += 1;
    }
    return t('health.channelsSummary', { active, refused, off });
  }

  function connectionFlagsText(flags) {
    if (!flags) return t('st.notReported');
    const names = [];
    if (flags.gemini_gateway) names.push('gemini_gateway');
    if (flags.tailscale) names.push('tailscale');
    if (flags.zrok2) names.push('zrok2');
    if (flags.openai_tunnel) names.push('openai_tunnel');
    return names.length ? names.join(' · ') : t('st.none');
  }

  function setBanner(element, messages) {
    const list = [];
    for (const message of messages) {
      if (message && list.indexOf(message) < 0) list.push(message);
    }
    const text = list.join(' · ');
    if (!text) {
      if (!element.hidden) element.hidden = true;
      if (element.textContent) element.textContent = '';
      return;
    }
    if (element.textContent !== text) element.textContent = text;
    if (element.hidden) element.hidden = false;
  }

  function applyLocale() {
    document.documentElement.setAttribute('lang', lang);
    for (const node of document.querySelectorAll('[data-i18n]')) {
      node.textContent = t(node.getAttribute('data-i18n'));
    }
    // Give the actionable disclosure its own localized name: native accessibility backends
    // may expose its visible child span as static text rather than the control's name.
    document.getElementById('setup-advanced').querySelector('summary').setAttribute('aria-label',t('legacy.advanced'));
    for (const panel of elements.panels) {
      panel.setAttribute('aria-label', t('nav.' + panel.dataset.panel));
    }
    if (elements.filterSeg) elements.filterSeg.setAttribute('aria-label', t('act.filter'));
    if (elements.surfaceSeg) elements.surfaceSeg.setAttribute('aria-label', t('tl.surface'));
  }

  const byId = id => document.getElementById(id);
  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
  }
  function icon(name, cls = 'ico') {
    const svg = document.createElementNS(elements.themeIcon.namespaceURI, 'svg');
    svg.setAttribute('class', cls); svg.setAttribute('viewBox','0 0 24 24');
    svg.setAttribute('aria-hidden','true');
    const use = document.createElementNS(svg.namespaceURI,'use');
    use.setAttribute('href','#i-' + name); svg.append(use); return svg;
  }
  function gptTransport() {
    const route = channelLookup().oai_tunnel;
    const saved = state.editor?.saved_providers?.oai_tunnel;
    if (!state.coreFresh || state.core?.owner_busy || !state.connectionsFresh) return 'unknown';
    if (route?.state === 'running') return 'verified';
    if (route?.detail === 'awaiting verified openai control-plane poll' || route?.detail === 'openai tunnel reconnect pending') return 'pending';
    if (route?.state === 'refused') return 'error';
    if (saved?.enabled && state.editorFresh) return 'pending';
    return 'off';
  }
  function renderHeader() {
    const phase = gptTransport(), saved = state.editor?.saved_providers?.oai_tunnel;
    const label = t('classic.transport.' + phase), installed = state.core?.version || state.update?.current_version;
    setText(elements.version, installed ? 'v' + installed : 'v5');
    elements.version.title=t('up.open'); elements.version.setAttribute('aria-label',t('up.open')+' · '+elements.version.textContent);
    const roots=state.editorFresh ? state.editor?.roots?.filter(r=>r.chatgpt).length : null;
    setText(elements.subtitle, phase==='verified' && roots!=null ? t('sub.connectedFolders',{n:roots}) :
      phase==='off' && !saved?.saved_ready ? t('home.notSetUp') : label);
    elements.live.className='live '+({verified:'is-connected',error:'is-error',pending:'is-busy',off:'is-offline',unknown:'is-stale'})[phase];
    setText(elements.liveState,label); setText(elements.liveNote,'');
    elements.live.title=t('classic.headerScope');
    setText(elements.powerLabel,t(saved?.enabled?'common.disconnect':'common.connect'));
    elements.power.classList.toggle('is-running',saved?.enabled===true && state.editorFresh);
    elements.power.disabled=state.stopping || (!!state.core && (!state.coreFresh || state.core.owner_busy));
    const coreButton=byId('native-core-power');coreButton.disabled=!canChangeCore();
    setText(coreButton,t(state.stopping?'st.busy':coreRunning()?'header.stop':'header.start'));
    elements.power.title=t('classic.headerScope');
    const dark=document.documentElement.dataset.theme==='dark';
    elements.themeIcon.setAttribute('href',dark?'#i-sun':'#i-moon');
    elements.themeToggle.title=t(dark?'theme.toLight':'theme.toDark');
    elements.themeToggle.setAttribute('aria-label',elements.themeToggle.title);
    elements.localeSelect.setAttribute('aria-label',t('lang.label'));
    if(elements.localeSelect.value!==lang) elements.localeSelect.value=lang;
  }

  function canEdit() {
    return !!(state.coreFresh && coreRunning() && state.core?.owned && !state.core?.owner_busy
      && state.editor && state.editorFresh && !state.settingsError && !state.stopping);
  }

  function editButton(label, action) {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'btn btn-solid';
    button.textContent = label;
    button.disabled = !canEdit();
    button.addEventListener('click', action);
    return button;
  }

  async function saveSetting(save, restoreFailure) {
    if (!canEdit()) return;
    state.stopping = true;
    invalidateOwnerReads(false);
    const ownerActionEpoch = actionEpoch;
    const panel = document.querySelector('.panel.is-active');
    const generation = pageGeneration;
    let failed = false;
    const focus = document.activeElement?.dataset.focus;
    render();
    try {
      const result = await save();
      if (result !== false) toast(t('edit.saved'));
    } catch (error) {
      failed = true;
      toast(typeof error === 'string' ? error : t('edit.failed'));
    } finally {
      const coreFresh = await reconcileOwnerAction();
      const settingsFresh = coreFresh && await refreshSettings();
      if (coreFresh) { await refreshTools(); await refreshConnections(); }
      if (coreFresh && ownerActionEpoch === actionEpoch && generation === pageGeneration
          && panel?.classList.contains('is-active') && document.activeElement === document.body) {
        if (failed && settingsFresh && restoreFailure?.(panel)) return;
        if (focus) panel.querySelector('[data-focus="' + CSS.escape(focus) + '"]')?.focus();
      }
    }
  }

  function addFolderButton(page) {
    const button = editButton(t('edit.add'), () => saveSetting(() => invoke('folder_add')));
    button.dataset.focus = 'add-' + page;
    return button;
  }

  // Local grant eligibility comes only from the native owner-only folder
  // view, not browser OS detection, a projected tool or a saved edit mode.
  function geminiDesktopGrant() {
    const saved = state.editor?.gemini_desktop_enabled;
    return state.core?.owned && state.editorFresh && typeof saved === 'boolean' ? saved : null;
  }

  function geminiDesktopRights() {
    if (!state.coreFresh || !state.toolsFresh || !coreRunning() || state.stopping || state.toolsError || state.core?.owner_busy || (state.core?.owned && (geminiDesktopGrant() !== true || state.editor?.gemini_desktop_available !== true))) return [];
    const gemini = pickSurface(state.tools, 'gemini');
    const caps = gemini?.capabilities;
    if (!caps || !Array.isArray(gemini.tools)) return [];
    const live = name => gemini.tools.some(tool => tool.name === name && tool.live === true);
    const rights = [];
    if (caps.screen === true && live('observe')) rights.push('screen');
    if (live('computer')) {
      if (caps.control === true && state.settings?.read_only !== true) rights.push('control');
      if (caps.clipboard_read === true) rights.push('clipboard_read');
      if (caps.clipboard_write === true && state.settings?.read_only !== true) rights.push('clipboard_write');
    }
    return rights;
  }

  function geminiDesktopStatus() {
    const rights = geminiDesktopRights();
    if (rights.length) return t('geminiDesktop.reported', { rights: rights.map(right => t('geminiDesktop.' + right)).join(', ') });
    const saved = geminiDesktopGrant();
    return t(saved === true ? 'geminiDesktop.pending' : saved === false ? 'geminiDesktop.off' : 'geminiDesktop.unknown');
  }

  const expandedGeminiScope=new Set();
  function geminiDesktopPermission(page) {
    const row = el('div','owner-scope');
    const details = el('details','owner-scope-details');
    details.open=expandedGeminiScope.has(page);
    details.addEventListener('toggle',()=>{
      if(!details.isConnected)return;
      if(details.open)expandedGeminiScope.add(page);else expandedGeminiScope.delete(page);
    });
    const main=el('summary','owner-scope-summary');
    const name = document.createElement('span');
    name.className = 'perm-name';
    name.textContent = t('geminiDesktop.title');
    const status = document.createElement('span');
    status.className = 'perm-sub';
    status.id = 'gemini-desktop-status-' + page;
    status.textContent = geminiDesktopStatus();
    if (state.core?.owned && state.editor?.gemini_desktop_available === false) status.textContent += '. ' + t('geminiDesktop.unavailable');
    const note = document.createElement('span');
    note.className = 'perm-sub';
    note.id = 'gemini-desktop-note-' + page;
    note.textContent = t('geminiDesktop.note');
    main.append(name, status);
    details.append(main,note);
    row.append(details);
    const saved = geminiDesktopGrant() ?? ((state.core?.owned || state.core?.owner_busy)
      && typeof state.editor?.gemini_desktop_enabled === 'boolean' ? state.editor.gemini_desktop_enabled : null);
    if (saved !== null) {
      const toggle = editButton('', () => {
        if (!canEdit() || geminiDesktopGrant() !== saved || (!saved && state.editor?.gemini_desktop_available !== true)) return;
        return saveSetting(() => invoke('set_gemini_desktop', { enabled: !saved }));
      });
      toggle.disabled = !canEdit() || (!saved && state.editor?.gemini_desktop_available !== true);
      toggle.dataset.focus = 'gemini-desktop-' + page;
      toggle.className = 'owner-scope-switch';
      toggle.setAttribute('role', 'switch');
      toggle.setAttribute('aria-label', t('geminiDesktop.title'));
      toggle.setAttribute('aria-checked', String(saved));
      toggle.setAttribute('aria-describedby', status.id + ' ' + note.id);
      row.append(toggle);
    }
    return row;
  }

  function geminiEditOffer(root) {
    return canEdit() && state.editor?.gemini_edit_backend_supported === true
      && state.settings?.read_only === false && root.gemini_edit_available === true;
  }

  function geminiLiveTool(name, grant) {
    const gemini = pickSurface(state.tools, 'gemini');
    return state.coreFresh && state.toolsFresh && coreRunning() && !state.stopping && !state.core?.owner_busy && !state.toolsError
      && gemini?.capabilities?.[grant] === true && Array.isArray(gemini.tools)
      && gemini.tools.some(tool => tool.name === name && tool.live === true);
  }

  function geminiEditTools() {
    if (state.settings?.read_only === true) return [];
    return ['apply_patch','files_patch_v1'].filter(name => geminiLiveTool(name, 'edit') && pickSurface(state.tools, 'gemini')?.capabilities?.read === true);
  }

  function geminiReportedPatchRights() {
    if (state.settings?.read_only === true) return [];
    const rights = ['create','edit','move_file','delete_file']
      .filter(grant => geminiLiveTool('apply_patch', grant));
    // A legacy Edit catalog reports only edit. Additional operation bits
    // come from the current native projection, not from saved full mode.
    return rights.some(grant => grant !== 'edit') ? rights : [];
  }

  function geminiSummaryKey() {
    if (geminiReportedPatchRights().length) return 'FullPatch';
    if (geminiEditTools().length) return 'Edit';
    if (state.editorFresh && state.editor?.gemini_edit_backend_supported === true) return 'Qualified';
    if (state.editorFresh && state.editor?.gemini_edit_backend_supported === false) return '';
    return 'Unknown';
  }

  function geminiDescription() {
    const edits = geminiEditTools().join(', ');
    const commandGranted = state.core?.owned
      ? state.editorFresh && state.editor?.roots?.some(root => root.gemini_command === true && root.gemini_command_active === true)
      : true;
    const commands = state.settings?.read_only === true || !commandGranted ? []
      : ['exec_command','write_stdin'].filter(name => geminiLiveTool(name, 'command'));
    return t('step.gemini' + geminiSummaryKey() + 'Desc', { tools: edits, rights: geminiReportedPatchRights().map(grant => t('patch.' + grant)).join(', ') }) + ' '
      + t(geminiLiveTool('view_image', 'read') ? 'geminiFile.imageLive' : 'geminiFile.imagePending') + ' '
      + t(commands.length ? 'geminiFile.commandLive' : 'geminiFile.commandPending', { tools: commands.join(', ') });
  }

  function geminiConnectorTag() {
    const mode = geminiSummaryKey();
    return t(mode === 'FullPatch' ? 'cn.geminiFullPatchLive' : mode === 'Edit' ? 'cn.geminiEditLive'
      : mode === 'Qualified' ? 'cn.geminiEditPending'
      : mode === 'Unknown' ? 'cn.geminiUnknown' : 'cn.geminiReadOnly');
  }

  function geminiCommandOffer(root) {
    return canEdit() && !state.core?.owner_busy && state.settings?.read_only === false
      && root.gemini !== 'off' && root.gemini_command_available === true;
  }

  function folderCommandControls(root) {
    if (typeof root.gemini_command !== 'boolean') return [];
    const saved = root.gemini_command;
    const note = hint(t(saved ? (root.gemini_command_active === true ? 'geminiCommand.on' : 'geminiCommand.savedPending') : 'geminiCommand.off') + '. '
      + (root.gemini_command_available === true ? '' : t('geminiCommand.unavailable') + '. ')
      + t('geminiCommand.note'));
    note.id = 'gemini-command-note-' + root.alias;
    note.classList.add('gemini-grant-note');
    const button = editButton(t('geminiCommand.title'), () => {
      // Confirm only a current owner hint. Native code revalidates eligibility
      // and consent, so neither this button nor a stale projection is authority.
      const current = state.editor?.roots?.find(candidate => candidate.alias === root.alias);
      if (!canEdit() || state.core?.owner_busy || !current || current.path !== root.path
          || current.gemini_command !== saved || (!saved && !geminiCommandOffer(current))) return;
      return saveSetting(() => invoke('set_gemini_command', { alias:root.alias, enabled:!saved }));
    });
    button.dataset.focus = 'gemini-command-' + root.alias;
    button.setAttribute('aria-pressed', String(saved));
    button.setAttribute('aria-describedby', note.id);
    button.disabled = !canEdit() || !!state.core?.owner_busy || (!saved && !geminiCommandOffer(root));
    return [button, note];
  }

  function folderControls(root) {
    const group = document.createElement('div');
    group.className = 'folder-controls';
    const row = document.createElement('div');
    row.className = 'row-actions';
    const alias = root.alias;
    const currentRoot = () => {
      const current = state.editor?.roots?.find(candidate => candidate.alias === alias);
      return canEdit() && current && current.path === root.path && current.chatgpt === root.chatgpt
        && current.gemini === root.gemini && current.gemini_command === root.gemini_command ? current : null;
    };
    const share = (chatgpt, gemini) => {
      if (!currentRoot()) return;
      return saveSetting(() => invoke('folder_share', { alias, chatgpt, gemini }));
    };
    const equivalent = chatgpt => {
      if (currentRoot()?.gemini_equivalent_available !== true) return;
      return saveSetting(() => invoke('folder_share_equivalent', { alias, chatgpt }));
    };
    const hasGemini = ['read','edit','full'].includes(root.gemini);
    const providers=el('div','root-providers');
    providers.setAttribute('role','group'); providers.setAttribute('aria-label','/'+alias);
    function shareToggle(label, checked, allowed, action, cls) {
      const wrap=el('label'), box=el('input',cls);
      box.type='checkbox'; box.checked=checked; box.disabled=!canEdit() || !allowed;
      box.dataset.focus=cls+'-'+alias; box.setAttribute('aria-label',label+' /'+alias);
      box.addEventListener('change',()=>{const wanted=box.checked; box.checked=checked;
        if(currentRoot() && allowed && wanted!==checked) action(wanted);});
      wrap.append(box,label); providers.append(wrap);
    }
    shareToggle('GPT',root.chatgpt,true,on=>share(on,root.gemini),'root-enabled-toggle');
    shareToggle('Gemini',hasGemini,hasGemini || root.gemini_equivalent_available===true,
      on=>on?equivalent(root.chatgpt):share(root.chatgpt,'off'),'root-gemini-toggle');
    const scope=el('span','folder-scope');
    if (hasGemini) scope.textContent=root.gemini==='full'?t(root.gemini_equivalent_active?'edit.sameAccessSaved':'edit.sameAccessPending'):t('edit.customAccess',{mode:t('edit.'+root.gemini)});
    group.append(providers);
    const advanced = document.createElement('details');
    advanced.className = 'folder-advanced';
    advanced.dataset.folderAdvanced = alias;
    const summary = document.createElement('summary');
    summary.textContent = t('edit.advanced');
    advanced.append(summary, row);
    group.append(advanced);
    const mode = document.createElement('select');
    mode.setAttribute('aria-label', 'Gemini /' + alias);
    mode.dataset.focus = 'gemini-' + alias;
    const editOffered = geminiEditOffer(root);
    for (const value of ['off', 'read', 'edit', ...(root.gemini === 'full' ? ['full'] : [])]) {
      if (value === 'edit' && root.gemini !== 'edit' && !editOffered) continue;
      const option = document.createElement('option');
      option.value = value;
      option.textContent = 'Gemini · ' + t(value === 'full' ? 'edit.sameAccessSaved' : value === 'edit' && !editOffered
        ? 'edit.geminiRetained' : value === 'edit' ? 'edit.geminiEditExisting' : 'edit.' + value);
      mode.append(option);
    }
    mode.value = root.gemini;
    mode.disabled = !canEdit();
    const qualified = state.editorFresh && state.editor?.gemini_edit_backend_supported === true
      && state.settings?.read_only === false && root.gemini_edit_available === true;
    const editBackend = state.editor?.gemini_edit_backend_supported === true;
    const grantHint = root.gemini === 'edit'
      ? qualified ? 'edit.geminiQualifiedSaved'
        : editBackend ? 'edit.geminiRetainedUnqualifiedLimit' : 'edit.geminiRetainedLimit'
      : qualified ? 'edit.geminiOfferLimit'
        : editBackend ? 'edit.geminiUnqualifiedLimit' : 'edit.geminiLimit';
    const grantNote = hint(t(grantHint));
    grantNote.id = 'gemini-grant-limit-' + alias;
    grantNote.classList.add('gemini-grant-note');
    if (root.gemini !== 'full') mode.setAttribute('aria-describedby', grantNote.id);
    mode.addEventListener('change', () => {
      if (!canEdit() || !['off', 'read', 'edit'].includes(mode.value)) { mode.value = root.gemini; return; }
      if (mode.value === 'edit' && root.gemini !== 'edit' && !geminiEditOffer(root)) {
        mode.value = root.gemini;
        return;
      }
      share(root.chatgpt, mode.value);
    });
    // The normal full-access row has no duplicate Edit/Command toggles.
    // Advanced mode still supports explicit downgrade/revocation; existing
    // narrower settings remain editable and are never upgraded on load.
    const commandControls = root.gemini === 'full' ? [] : folderCommandControls(root);
    const upgrade = editButton(t('edit.sameAccess'), () => equivalent(root.chatgpt));
    upgrade.dataset.focus = 'equivalent-' + alias;
    upgrade.disabled ||= root.gemini_equivalent_available !== true;
    const upgradeControls = root.gemini === 'full' && root.gemini_equivalent_active === true ? []
      : hasGemini && root.gemini_equivalent_available === true ? [upgrade] : [];
    if (scope.textContent) advanced.append(scope);
    const existingControls = () => [mode, ...upgradeControls, rename, remove, ...commandControls,
      ...(root.gemini === 'full' ? [hint(t('edit.fullRenameNote'))] : [grantNote])];
    const rename = editButton(t('edit.rename'), () => {
      const input = document.createElement('input');
      input.type='text'; input.className='root-rename'; input.value = alias;
      input.maxLength = 32;
      input.setAttribute('aria-label', t('edit.rename'));
      const submit = editButton(t('edit.save'), () => {
        const draft = input.value;
        const profile = state.settings?.profile;
        const restore = panel => {
          if (!canEdit() || !profile || state.settings?.profile !== profile) return false;
          const current = state.editor.roots?.find(candidate => candidate.alias === alias);
          if (!current || current.path !== root.path || current.chatgpt !== root.chatgpt || current.gemini !== root.gemini) return false;
          const access = panel.querySelector('[data-focus="' + CSS.escape('rename-' + alias) + '"]');
          if (!access || access.disabled) return false;
          access.click();
          const revised = panel.querySelector('[data-focus="' + CSS.escape('rename-input-' + alias) + '"]');
          if (!revised) return false;
          revised.value = draft;
          revised.focus();
          return true;
        };
        return saveSetting(() => invoke('folder_rename', { alias, replacement: draft.trim() }), restore);
      });
      input.dataset.focus = 'rename-input-' + alias;
      submit.dataset.focus = 'rename-' + alias;
      const cancel = () => { row.replaceChildren(...existingControls()); rename.focus(); };
      input.addEventListener('keydown', event => {
        if (event.key === 'Enter') submit.click();
        if (event.key === 'Escape') cancel();
      });
      row.replaceChildren(input, submit, editButton(t('edit.cancel'), cancel));
      input.focus();
      input.select();
    });
    rename.dataset.focus = 'rename-' + alias;
    const remove = editButton(t('edit.remove'), () => {
      const confirm = editButton(t('edit.confirm'), () => saveSetting(() => invoke('folder_remove', { alias })));
      const cancel = editButton(t('edit.cancel'), () => { row.replaceChildren(...existingControls()); remove.focus(); });
      row.replaceChildren(confirm, cancel);
      cancel.focus();
    });
    remove.dataset.focus='remove-'+alias;row.append(...existingControls());
    return group;
  }

  function homePermissionCaps() {
    return pickSurface(state.tools, 'core')?.capabilities
      || pickSurface(state.tools, 'desktop')?.capabilities || null;
  }

  function groupEnabledCount(group, caps) {
    return group.grants.filter(grant => caps?.[grant] === true).length;
  }

  function canSetPermission(enabled) {
    // Read-only mode may still preserve read/screen/clipboard-read grants.
    // Revocation must remain possible, but no grant can be enabled while
    // read-only is on (or when its current state is not known).
    return canEdit() && state.toolsFresh && !state.core?.owner_busy && !!state.settings && !state.toolsError
      && (!enabled || state.settings.read_only === false);
  }

  function renderHomePerms() {
    elements.permsBody.replaceChildren();
    byId('home-read-only').disabled=!canEdit() || !state.settings;
    byId('home-read-only').setAttribute('aria-pressed',String(state.settings?.read_only===true));
    const caps = homePermissionCaps();
    if (state.editorStatus) elements.permsBody.append(hint(t('edit.owner' + state.editorStatus)));
    if (state.tools && !state.toolsFresh) elements.permsBody.append(hint(t('st.lastKnown')));
    if (!caps) {
      elements.permsBody.append(empty(t('perm.none')), geminiDesktopPermission('home'));
      return;
    }
    for (const group of grantGroups) {
      const on=groupEnabledCount(group,caps), total=group.grants.length, enable=on===0;
      const row=el('div','perm'+(on?' is-on':'')+(state.openGroup===group.id?' is-open':''));
      row.dataset.group=group.id;
      const head=el('div','perm-head'), main=el('button','perm-main'), text=el('span');
      main.type='button'; main.dataset.focus='expand-'+group.id;
      main.setAttribute('aria-expanded',String(state.openGroup===group.id));
      const count=el('em','group-count',t(state.settings?.read_only?'perm.liveReadOnly':'perm.enabled',{on,total}));
      count.id='perm-count-'+group.id;
      text.append(el('b','',t(group.nameKey)),count);
      main.append(icon('chev','ico chev'),icon(({look:'eye',change:'pencil',desktop:'monitor',programs:'terminal'})[group.id]),text);
      main.addEventListener('click',()=>{
        state.openGroup=state.openGroup===group.id?null:group.id;
        for(const item of elements.permsBody.querySelectorAll('[data-group]')) {
          const open=item.dataset.group===state.openGroup;
          item.classList.toggle('is-open',open); item.querySelector('.perm-main').setAttribute('aria-expanded',String(open));
        }
      });
      const sw=el('label','sw'), toggle=el('input','group-box'); toggle.type='checkbox';
      toggle.dataset.focus=group.id; toggle.checked=on>0; toggle.indeterminate=on>0&&on<total;
      toggle.setAttribute('role','switch'); toggle.setAttribute('aria-label',t(group.nameKey));
      toggle.setAttribute('aria-checked',String(on>0)); toggle.setAttribute('aria-describedby',count.id);
      const note=state.settings?.read_only?t(enable?'perm.enableBlocked':'perm.revokeReadOnly',{total}):on>0&&on<total?t('perm.revokeGroup',{total}):'';
      if(note){const help=el('span','sr-only',note);help.id='perm-action-'+group.id;head.append(help);toggle.setAttribute('aria-describedby',count.id+' '+help.id);toggle.title=note;}
      toggle.disabled=!canSetPermission(enable);
      toggle.addEventListener('change',()=>{
        toggle.checked=on>0; toggle.indeterminate=on>0&&on<total;
        if(canSetPermission(enable)&&(groupEnabledCount(group,homePermissionCaps())===0)===enable)
          void saveSetting(()=>invoke('set_permission',{name:group.id,enabled:enable}));
      });
      sw.append(toggle,el('i')); head.append(main,sw); row.append(head);
      const list=el('div','tools'); list.id='perm-tools-'+group.id; main.setAttribute('aria-controls',list.id);
      for(const grant of group.grants){
        const key=({move_file:'move',delete_file:'deleteFile',clipboard_read:'clipboardRead',clipboard_write:'clipboardWrite'})[grant]||grant;
        const label=el('label','tool'), input=el('input');input.type='checkbox';input.dataset.cap=grant;
        const active=caps[grant]===true;input.checked=active;input.disabled=!canSetPermission(!active);
        input.addEventListener('change',()=>{input.checked=active;
          if(canSetPermission(!active)&&(homePermissionCaps()?.[grant]===true)===active)
            void saveSetting(()=>invoke('set_permission',{name:grant,enabled:!active}));});
        const copy=el('span');copy.append(el('strong','',t('permissions.cap.'+key+'.label')));
        label.append(input,copy);list.append(label);
      }
      row.append(list);elements.permsBody.append(row);
    }
    elements.permsBody.append(geminiDesktopPermission('home'));
  }

  function renderHomeFolders() {
    const open = new Set([...elements.foldersBody.querySelectorAll('details[data-folder-advanced][open]')].map(node => node.dataset.folderAdvanced));
    elements.foldersBody.replaceChildren();
    const windows=state.coreFresh&&state.core?.platform==='windows';
    const normal=byId('home-add-folder'),gemini=byId('home-add-gemini');
    normal.disabled=!canEdit();
    normal.querySelector('span').textContent=windows?'GPT':t('classic.addShort');
    normal.title=windows?t('classic.addGptFolder'):t('edit.add');
    gemini.hidden=!windows;gemini.disabled=!windows||!canEdit()||state.editor?.gemini_folder_add_available!==true;
    gemini.title=t('classic.addGeminiFolder');
    if (state.editorStatus) elements.foldersBody.append(hint(t('edit.owner' + state.editorStatus)));
    const roots = state.editor?.roots || state.settings?.approved_roots || null;
    setText(elements.foldersCount, roots ? String(roots.length) : '—');
    elements.foldersCount.hidden=!roots?.length;
    if (!roots) {
      elements.foldersBody.append(
        empty(t(state.coreFresh&&state.core?.core==='no_profile'?'core.no_profile':state.settingsError?'folders.notReported':'folders.waiting')),
      );
      return;
    }
    if (!roots.length) {
      elements.foldersBody.append(empty(t('folders.empty')));
      return;
    }
    for (const root of roots) {
      const row = document.createElement('div');
      row.className = 'root root-multi folder';
      const alias = document.createElement('b');
      alias.textContent = '/' + root.alias;
      const path = document.createElement('span');
      path.className = 'folder-path';
      path.textContent = root.path;
      path.title = root.path;
      row.append(icon('folder'),alias,path);
      if (state.editor) {
        const controls = folderControls(root);
        controls.querySelector('details').open = open.has(root.alias);
        const advanced=controls.querySelector('details');
        const ops=advanced.querySelector('.row-actions');
        const rename=ops.querySelector('[data-focus^=rename-]');
        const reveal=el('button','btn');reveal.type='button';reveal.disabled=!canEdit();reveal.title=t('edit.rename');reveal.setAttribute('aria-label',t('edit.rename')+' /'+root.alias);reveal.append(icon('pencil'));
        reveal.addEventListener('click',()=>{advanced.open=true;rename?.click();});
        const remove=el('button','btn');remove.type='button';remove.disabled=!canEdit();remove.title=t('edit.remove');remove.setAttribute('aria-label',t('edit.remove')+' /'+root.alias);remove.append(icon('trash'));
        remove.addEventListener('click',()=>{advanced.open=true;ops.querySelector('[data-focus^=remove-]')?.click();});
        row.append(reveal,remove,...controls.children);
      }
      elements.foldersBody.append(row);
    }
  }

  function renderHomeHealth() {
    elements.healthBody.replaceChildren();
    const facts = document.createDocumentFragment();
    const addFact = (label, value, bad) => {
      const fact = document.createElement('div');
      fact.className = 'fact';
      const name = document.createElement('span');
      name.textContent = label;
      const code = document.createElement('code');
      code.textContent = value;
      code.title = value;
      if (bad) code.classList.add('is-bad');
      fact.append(name, code);
      facts.append(fact);
    };
    const core = state.core;
    addFact(
      t('health.core'),
      core ? (state.coreFresh ? coreStateLabel(core.core) : t('health.lastKnown', { state: coreStateLabel(core.core) })) : t('st.notReported'),
      core ? state.coreFresh && core.core !== 'running' : false,
    );
    addFact(t('health.coreVersion'), core && core.core_version ? core.core_version : t('st.notReported'));
    addFact(t('health.desktopVersion'), core && core.version ? core.version : t('st.notReported'));
    addFact(t('health.lease'), core && core.lease ? core.lease : t('st.notReported'));
    addFact(t('health.storage'), core && core.storage ? core.storage : t('st.notReported'));
    addFact(
      t('health.admission'),
      core ? (core.admitted ? t('health.admitted') : t('health.notAdmitted')) : t('st.notReported'),
    );
    addFact(t('health.channels'), state.connections && !state.connectionsFresh
      ? t('health.lastKnown', { state: channelSummary() }) : channelSummary());
    addFact(t('health.profile'), core && core.profile ? core.profile : t('st.notSet'));
    if(state.health && state.coreFresh && state.core?.owned) {
      addFact(t('classic.uptime'),ageDuration(state.health.uptime_ms));
      addFact(t('classic.calls'),String(state.health.calls??'—'));
      addFact(t('classic.errors'),String(state.health.errors??'—'));
    }
    elements.healthBody.append(facts);
    for(const [id,key] of [['bigHandshake','last_verified_link_ms'],['bigRequest','last_chatgpt_call_ms']]){
      const ms=state.coreFresh&&state.core?.owned ? state.health?.[key] : null;
      const e=byId(id);setText(e,Number.isFinite(ms)&&ms>0?ageDuration(Math.max(0,Date.now()-ms)):'—');
      e.title=Number.isFinite(ms)&&ms>0?formatTime(ms):t('st.notReported');
    }
    byId('runChecks').disabled=state.checksBusy||!canReadOwner();
    byId('checksBox').hidden=!state.checks;
    if(state.checks){
      const checks=state.checks.checks || [];
      setText(byId('checksSummary'),t('classic.checks'));
      byId('checkList').replaceChildren(...checks.map(check=>el('li',check.status==='error'?'is-bad':'',check.label+' · '+t('classic.check.'+check.status))));
    }
  }

  function ageDuration(ms){
    if(!Number.isFinite(ms)||ms<0)return '—';
    const sec=Math.floor(ms/1000);
    return sec<60?sec+'s':sec<3600?Math.floor(sec/60)+'m':sec<86400?Math.floor(sec/3600)+'h':Math.floor(sec/86400)+'d';
  }
  function canReadOwner(){return !!(state.coreFresh&&coreRunning()&&state.core?.owned&&!state.core.owner_busy&&!state.stopping);}
  function sessionEvents(filter){
    const all=canReadOwner()&&Array.isArray(state.receipts?.events)?state.receipts.events:[];
    return all.filter(e=>filter==='all'||(filter==='device'?e.kind==='device':e.status==='error'));
  }
  function receiptRow(event){
    const row=el('p','receipt'+(event.status==='error'?' bad':''));
    if(event.kind==='device') row.dataset.deviceAction=event.operation;
    row.append(el('time','',formatTime(event.timestamp_ms)),el('span','what',event.operation),
      el('span','rest',event.source+' · '+t('classic.phase.'+event.phase)+' · '+t('classic.check.'+event.status)
        +(Number.isFinite(event.duration_ms)?' · '+event.duration_ms+' ms':'')));
    return row;
  }
  function problemBadge(elm,count){elm.hidden=count===0;setText(elm,t(count===1?'home.problemOne':'home.problemCount',{count}));}
  function renderHomeFeed() {
    const feed=elements.feedBody,scroll=feed.scrollTop;
    const jobs=[...(state.activity?.running||[]),...(state.activity?.history||[])];
    const events=sessionEvents('all');
    const timeline=[...jobs.map(job=>({job,ms:job.started_at||job.created_at||0})),...events.map(event=>({event,ms:event.timestamp_ms}))].sort((a,b)=>b.ms-a.ms);
    feed.replaceChildren();
    if(state.activity&&!state.activityFresh) feed.append(hint(t('act.staleSnapshot')));
    for(const {job,event} of timeline.slice(0,16)){
      if(event){feed.append(receiptRow(event));continue;}
      const row=el('button','feed-row');row.type='button';
      row.append(el('time','',formatTime(job.started_at||job.created_at)),el('span','what',job.kind||job.state),
        el('span','rest',job.preview||t('act.noCommand')));
      row.addEventListener('click',()=>{state.filter='all';showPage('activity');selectJob(job.id);});
      feed.append(row);
    }
    if(!timeline.length) feed.append(empty(t(state.coreFresh&&state.core?.core==='no_profile'?'core.no_profile':state.activityError?'act.unavailable':state.activity?'feed.empty':'act.loadingList')));
    feed.scrollTop=scroll;
    problemBadge(byId('homeProblems'),jobs.filter(isProblem).length+events.filter(e=>e.status==='error').length);
    byId('home-copy-activity').disabled=!canReadOwner()||!state.receipts?.revision||!events.length;
    byId('home-copy-activity').title=t('classic.copyScope');
  }

  function renderHome() {
    const key = lang + '|' + JSON.stringify([
      state.tools, state.toolsError,
      state.settings, state.settingsError, state.editor, state.editorFresh, state.editorStatus, state.stopping,
      state.core, state.coreError, state.coreFresh,
      state.connections, state.connectionsError, state.connectionsFresh, state.toolsFresh,
      state.activity, state.activityError, state.activityFresh,state.health,state.receipts?.revision,state.checks,state.checksBusy,
    ]);
    if (!changed('home', key)) return;
    // Refresh telemetry without replacing focused controls or an unsaved alias.
    if (changed('home-perms', JSON.stringify([lang, state.tools, state.toolsFresh, state.coreFresh, state.settings?.read_only, canEdit(), state.editorStatus, geminiDesktopGrant(), state.editor?.gemini_desktop_available, geminiDesktopStatus()]))) {
      renderHomePerms();
    }
    if (changed('home-folders', JSON.stringify([
      lang, state.coreFresh, state.core?.core, state.settings?.profile, !!state.editor, state.editor?.roots || state.settings?.approved_roots,
      state.editor?.gemini_edit_backend_supported, state.settings?.read_only,
      !!state.settingsError, state.editorStatus, canEdit(), state.core?.owner_busy, state.core?.platform,state.editor?.gemini_folder_add_available,
    ]))) {
      renderHomeFolders();
    }
    renderHomeHealth();
    renderHomeFeed();
    if (state.settings) {
      elements.readOnlyTag.textContent = t('edit.readonly');
    } else {
      elements.readOnlyTag.textContent = t('home.notReported');
    }
  }

  // Selection is entirely local; keep native WebView permission denial intact.
  function nativeCopyButton(label, field, enabled) {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'btn btn-solid';
    button.textContent = label;
    button.disabled = !canEdit() || !enabled;
    button.addEventListener('click', async () => {
      if (!canEdit() || button.disabled) return;
      button.disabled = true;
      try {
        if (await invoke('copy_connection_field', { field }) === true) toast(t('ui.copied'));
      } catch (_) { toast(t('ui.copyFailed')); }
      finally { button.disabled = !canEdit() || !enabled; }
    });
    return button;
  }

  function copyUrlButton(label, field) {
    return state.editor?.connector_copy_urls?.[field] === true
      ? nativeCopyButton(t(label), field, true) : null;
  }

  function selectableField(label, value, fieldKey, copyField = null) {
    const field = document.createElement('div');
    field.className = 'field';
    const title = document.createElement('span');
    title.className = 'field-label';
    title.textContent = label;
    const row = document.createElement('div');
    row.className = 'field-row';
    const input = document.createElement('input');
    input.type = 'text';
    input.readOnly = true;
    input.value = value || t('cn.notReported');
    if (fieldKey) input.dataset.fieldKey = fieldKey;
    input.setAttribute('aria-label', label);
    input.title = input.value;
    row.append(input);
    // Known connector fields can be copied by the owner-bound native bridge.
    // For diagnostic IDs and raw server names, leave ordinary text selection
    // alone instead of presenting a misleading Select button as a Copy action.
    if (copyField) row.append(nativeCopyButton(t('ui.copy'), copyField, !!value));
    field.append(title, row);
    return field;
  }

  function connectorCard(surface, name, tagText, serverName, channel) {
    const card = document.createElement('div');
    card.className = 'connector';
    const head = document.createElement('div');
    head.className = 'connector-head';
    const title = document.createElement('b');
    title.textContent = name;
    head.append(title, tag(tagText));
    if (channel) head.append(tag(state.connectionsFresh ? channelStateLabel(channel.state) : t('health.lastKnown', { state: channelStateLabel(channel.state) }), state.connectionsFresh ? channelTagClass(channel.state) : ''));
    else head.append(tag(t('cn.notReported')));
    card.append(head);
    const copy = state.editor?.connector_copy?.[surface];
    if (typeof copy?.name === 'string' && typeof copy?.description === 'string') {
      card.append(selectableField(t('cn.pasteName'), copy.name, surface + '-name', surface + '_name'));
      card.append(selectableField(t('cn.description'), copy.description, surface + '-description', surface + '_description'));
      const raw = document.createElement('details');
      const summary = document.createElement('summary');
      summary.textContent = t('cn.wireName');
      raw.append(summary, selectableField(t('cn.wireName'), serverName, surface + '-wire'));
      card.append(raw);
    } else {
      // Only show the actual wire name when canonical owner copy data isn't
      // available. Don't claim a copy feature or invent a URL.
      card.append(selectableField(t('cn.wireName'), serverName, surface + '-wire'));
    }
    if (surface === 'gemini') {
      const copyUrl = copyUrlButton('route.copyUrl', 'gemini_url');
      if (copyUrl) card.append(copyUrl);
    }

    const detail = document.createElement('p');
    detail.className = 'hint';
    detail.textContent = channel ? channel.detail : t('cn.notReported');
    card.append(detail);
    if (channel) card.append(tag(state.connectionsFresh ? t(channel.request_seen ? 'cn.seen' : 'cn.wait') : t('health.lastKnown', {state: t(channel.request_seen ? 'cn.seen' : 'cn.wait')})));
    return card;
  }

  let openAiDraftBinding = null;
  function clearOpenAiDraft() {
    byId('apiKey').value=''; byId('tunnelId').value=''; byId('desktopTunnelId').value='';
    openAiDraftBinding=null;
  }
  function gptSaved(){return state.editor?.saved_providers?.oai_tunnel;}
  function gptBinding(){
    const s=gptSaved();
    return canEdit() && state.page==='connections' && state.editor.openai_setup_available===true && s && !s.enabled
      ? JSON.stringify([ownerReadEpoch(),lang,state.settings?.profile,s.core_id,s.desktop_id,s.credential_state]) : null;
  }
  function paintOpenAiFields(){
    const b=gptBinding(), saved=gptSaved();
    if(b!==openAiDraftBinding){
      clearOpenAiDraft();openAiDraftBinding=b;
      byId('tunnelId').value=saved?.core_id||'';byId('desktopTunnelId').value=saved?.desktop_id||'';
    }
    for(const id of ['tunnelId','desktopTunnelId','apiKey']) byId(id).disabled=!b;
    const creds=saved?.credential_state;
    setText(byId('apiKeyState'),t(creds==='protected'?'classic.keyProtected':creds==='legacy_pending'?'classic.keyRecovery':!b?'route.setupUnavailable':'classic.keyMissing'));
    const forget=byId('removeApiKey');forget.hidden=creds!=='protected'&&creds!=='legacy_pending';forget.disabled=!canEdit()||!saved?.can_forget_credentials||!!saved.enabled;
    const save=byId('wizSave');save.disabled=!b;save.hidden=!b;
  }
  async function changeOpenAi(connectNow) {
    if(!canEdit()) return;
    const saved=gptSaved();
    if(!saved) return;
    const binding=gptBinding();
    if(connectNow && (saved.enabled || (saved.saved_ready && !byId('apiKey').value))) {
      const desired=!saved.enabled;
      if(desired && ((byId('tunnelId').value||'')!==(saved.core_id||'') || (byId('desktopTunnelId').value||'')!==(saved.desktop_id||''))) {
        toast(t('classic.reenterKey'));byId('apiKey').focus();return;
      }
      if(!window.confirm(t(desired?(saved.desktop_saved?'route.enableBothConfirm':'route.enableConfirm'):'route.disableConfirm'))) return;
      return saveSetting(()=>invoke('set_provider_enabled',{name:'openai_tunnel',enabled:desired}));
    }
    if(!binding || openAiDraftBinding!==binding || !state.editor.openai_setup_available) return;
    const tunnelId=byId('tunnelId').value.trim(),desktopTunnelId=byId('desktopTunnelId').value.trim()||null;
    const keyInput=byId('apiKey'), validId=v=>/^tunnel_[a-f0-9]{32}$/.test(v);
    if(!validId(tunnelId) || (desktopTunnelId!==null && !validId(desktopTunnelId))){ toast(t('classic.invalidId'));byId(!validId(tunnelId)?'tunnelId':'desktopTunnelId').focus();return;}
    if(desktopTunnelId===tunnelId){toast(t('route.desktopDistinct'));byId('desktopTunnelId').focus();return;}
    if(!keyInput.value.trim()){toast(t('classic.reenterKey'));keyInput.focus();return;}
    const apiKey=keyInput.value;clearOpenAiDraft();
    await saveSetting(async()=>{
      try {
        const accepted=await invoke('configure_openai_core',{tunnelId,desktopTunnelId,apiKey,connectNow});
        if(accepted) toast(t(connectNow?'classic.connectRequested':'route.setupSaved'));
        return false;
      } catch (_){throw t('route.setupFailed');}
    });
  }
  function headerConnect(){
    if(state.stopping) return;
    if(canEdit() && gptSaved()?.enabled) return changeOpenAi(true);
    showPage('connections');
    if(!coreRunning()) {byId('native-core-first').querySelector('button')?.focus();return;}
    if(canEdit() && gptSaved()?.saved_ready) return changeOpenAi(true);
    byId('wizard').scrollIntoView?.({block:'start'}); byId('tunnelId').focus();
  }

  function tailscaleObserverSetup(preserved) {
    if (!state.editor?.tailscale_setup_available) return hint(t('route.tsUnavailable'));
    const roots = Array.isArray(state.editor?.roots) ? state.editor.roots : [];
    if (!roots.length) return hint(t('route.tsChooseRoot'));
    if (preserved) return preserved;
    const details = document.createElement('details');
    details.dataset.tailscaleSetup = '1';
    details.dataset.profile = state.settings?.profile || '';
    details.dataset.locale = lang;
    // Drop a draft if its set of eligible roots changes during a poll.
    details.dataset.rootAliases = JSON.stringify(roots.map(root => root.alias));
    const summary = document.createElement('summary');
    summary.textContent = t('route.tsSetup');
    const form = document.createElement('form');
    form.className = 'route-setup';
    form.autocomplete = 'off';
    const field = (labelKey, input) => {
      const label = document.createElement('label');
      label.className = 'field';
      const caption = document.createElement('span');
      caption.className = 'field-label';
      caption.textContent = t(labelKey);
      label.append(caption, input);
      form.append(label);
      return input;
    };
    const issuer = field('route.tsIssuer', document.createElement('input'));
    issuer.type = 'text';
    issuer.required = true;
    issuer.maxLength = 200;
    issuer.autocomplete = 'off';
    issuer.spellcheck = false;
    issuer.name = 'issuer';
    const root = field('route.tsRoot', document.createElement('select'));
    root.required = true;
    root.name = 'root';
    for (const approved of roots) {
      const option = document.createElement('option');
      option.value = approved.alias;
      option.textContent = approved.alias;
      root.append(option);
    }
    const port = field('route.tsPort', document.createElement('input'));
    port.type = 'number';
    port.min = '1024';
    port.max = '65535';
    port.step = '1';
    port.required = true;
    port.name = 'port';
    const save = document.createElement('button');
    save.type = 'submit';
    save.className = 'btn btn-solid';
    save.textContent = t('route.tsSave');
    save.disabled = !canEdit();
    form.append(hint(t('route.tsSetupNote')), save);
    details.append(summary, form);
    details.addEventListener('toggle', () => {
      if (!details.open) form.reset();
    });
    form.addEventListener('submit', async event => {
      event.preventDefault();
      const currentRoots = state.editor?.roots;
      if (!canEdit() || !state.editor?.tailscale_setup_available
          || state.settings?.profile !== details.dataset.profile
          || !Array.isArray(currentRoots) || !currentRoots.some(approved => approved.alias === root.value)
          || !form.reportValidity()) return;
      const localPort = Number(port.value);
      if (!Number.isInteger(localPort) || localPort < 1024 || localPort > 65535) return;
      if (!window.confirm(t('route.tsSetupConfirm'))) return;
      const args = {issuer:issuer.value, selectedRoot:root.value, localPort};
      form.reset();
      state.stopping = true;
      invalidateOwnerReads(false);
      render();
      try {
        await invoke('configure_tailscale_observer', args);
        toast(t('route.tsSaved'));
      } catch (_) {
        toast(t('route.tsFailed'));
      } finally {
        if (await reconcileOwnerAction()) {
          await refreshSettings();
          await refreshConnections();
          render();
        }
      }
    });
    return details;
  }

  function hostedZrokStatus() {
    const status = state.editor?.hosted_zrok;
    // Only show owner controls for actual backend-reported booleans.
    if (!status || !['available','saved_ready','proof_ready','paired','resumable']
      .every(key => typeof status[key] === 'boolean')) return null;
    return status;
  }

  function hostedGeminiRoots() {
    return Array.isArray(state.editor?.roots)
      ? state.editor.roots.filter(root => ['read','edit','full'].includes(root.gemini))
        .sort((a,b) => a.alias < b.alias ? -1 : a.alias > b.alias ? 1 : 0) : [];
  }

  // Compare the entire native owner snapshot, not just the primary alias.
  // Never send roots, grants or paths to this command; native code obtains them independently.
  function hostedRootSnapshot(roots) {
    return JSON.stringify(roots.map(root => [root.alias, root.path, root.gemini]));
  }

  async function hostedZrokAction(command, args, successKey) {
    if (!canEdit()) return;
    state.stopping = true;
    invalidateOwnerReads(false);
    render();
    try {
      // Each action is owner-gated by the native host. The command returns
      // only a boolean, never a URL, PIN, client ID/secret or proof response.
      const success = await invoke(command, args);
      if (success === true && successKey) toast(t(successKey));
    } catch (error) {
      // Only the known fixed redacted Rust diagnostics may be mapped into
      // user-visible explanations; never echo arbitrary IPC error content.
      const diagnostics = {
        "Could not reach the Reserved Name. Check network access and whether your zrok share is running.":'route.zrokReach',
        "Could not start the local zrok listener at 127.0.0.1:43829. Check whether another ComGu instance owns that port.":'route.zrokPort',
        "The public proof target was refused. Check the HTTPS Reserved Name.":'route.zrokTarget',
        "Verification was cancelled or its approval changed; the route remains closed.":'route.zrokChanged',
        "Stop this connection before changing its restart preference.":'route.zrokRestart',
        'The zrok provider showed an interstitial; route remains closed.':'route.zrokErrorInterstitial',
        'The zrok proof was refused or redirected; route remains closed.':'route.zrokErrorAccess',
        'The zrok certificate or TLS handshake was refused.':'route.zrokErrorTls',
        'A different hosted zrok route is already retained; replacement is not supported.':'route.zrokErrorExisting',
        'Choose an exact reserved HTTPS issuer and the single approved Gemini folder.':'route.zrokErrorRoot',
        'Choose an exact reserved HTTPS issuer and a Gemini-enabled primary folder.':'route.zrokErrorRoot',
        'Hosted zrok workspace or owner approval changed.':'route.zrokErrorScope',
        'A new local OAuth pairing window is unavailable.':'route.zrokErrorPairing',
        'Hosted zrok private state could not be verified.':'route.zrokErrorState',
        'Hosted zrok intent persistence could not be confirmed; route remains closed.':'route.zrokErrorState',
        'All 8 Gemini account slots are in use. Revoke an account before adding another.':'geminiAccounts.limit',
      };
      // This one native message includes a transport address suffix. Match the
      // fixed public reason prefix only; never reflect any part of that suffix.
      const challenge = typeof error === 'string' && error.startsWith('The Reserved Name did not return this Core’s challenge.');
      toast(t(challenge ? 'route.zrokChallenge' : typeof error === 'string' && Object.hasOwn(diagnostics,error)
        ? diagnostics[error] : 'route.zrokHostedFailed'));
    } finally {
      if (await reconcileOwnerAction()) {
        await Promise.all([refreshSettings(), refreshConnections()]);
        render();
      }
    }
  }

  function hostedZrokSetup(preserved, status, roots) {
    if (!status.available) return hint(t('route.zrokHostedUnavailable'));
    if (!roots.length) return hint(t('route.zrokHostedRootNeeded'));
    if (preserved) return preserved;
    const details = document.createElement('details');
    details.dataset.zrokHostedSetup = '1';
    details.dataset.profile = state.settings?.profile || '';
    details.dataset.locale = lang;
    const approvedSnapshot = hostedRootSnapshot(roots);
    // This key is a local draft reconciliation hint only (never authorization).
    details.dataset.roots = approvedSnapshot;
    details.dataset.saved = String(status.saved_ready);
    const summary = document.createElement('summary');
    summary.textContent = t('route.zrokHostedVerify');
    const form = document.createElement('form');
    form.className = 'route-setup';
    form.autocomplete = 'off';
    const label = document.createElement('label');
    label.className = 'field';
    const caption = document.createElement('span');
    caption.className = 'field-label';
    caption.textContent = t('route.zrokHostedIssuer');
    const issuer = document.createElement('input');
    issuer.type = 'text';
    issuer.name = 'issuer';
    issuer.required = true;
    issuer.maxLength = 100;
    issuer.autocomplete = 'off';
    issuer.spellcheck = false;
    // Backend revalidates exact canonical grammar and root identity before
    // native confirmation and again before any outbound hosted proof.
    label.append(caption, issuer);
    const root = document.createElement('label');
    root.className = 'field';
    root.append(t('route.zrokHostedRoot') + ': ');
    const primary = document.createElement('select');
    primary.name = 'primary';
    for (const entry of roots) {
      const option = document.createElement('option');
      option.value = entry.alias;
      option.textContent = '/' + entry.alias;
      primary.append(option);
    }
    if (roots.length === 1) root.append('/' + roots[0].alias);
    else root.append(primary);
    const verify = document.createElement('button');
    verify.type = 'submit';
    verify.className = 'btn btn-solid';
    verify.textContent = t('route.zrokHostedVerify');
    verify.disabled = !canEdit();
    const resume = document.createElement('input');
    resume.type = 'checkbox'; resume.name = 'resumeOnStartup';
    // New setup: show persistence prominently and let the owner opt out. The
    // native confirmation is still required. Never turn an old manual route
    // into a persistent route just by rendering/reopening this form.
    resume.defaultChecked = status.saved_route === true ? status.startup_approved === true : !status.saved_ready;
    resume.checked = resume.defaultChecked;
    const resumeLabel = document.createElement('label');
    resumeLabel.append(resume, ' ', t('route.zrokResume'));
    form.append(root, label, hint(t('route.zrokHostedNote')), resumeLabel, verify);
    details.append(summary, form);
    details.addEventListener('toggle', () => { if (!details.open) form.reset(); });
    form.addEventListener('submit', event => {
      event.preventDefault();
      const live = hostedZrokStatus();
      const currentRoots = hostedGeminiRoots();
      const alias = primary.value;
      if (!canEdit() || !form.isConnected || !live?.available || live.busy || live.proof_ready
          || state.settings?.profile !== details.dataset.profile || String(live.saved_ready) !== details.dataset.saved
          || hostedRootSnapshot(currentRoots) !== approvedSnapshot
          || !currentRoots.some(root => root.alias === alias) || !form.reportValidity()) return;
      const args = {issuer:issuer.value, selectedRoot:alias};
      if (resume.checked) args.resumeOnStartup = true;
      form.reset();
      // The native command prompts for this exact issuer/root before any
      // outbound proof. No renderer confirmation can substitute for it.
      void hostedZrokAction('connect_hosted_zrok', args, 'route.zrokHostedVerifyDone');
    });
    return details;
  }

  function ownerRouteText(key) {
    const description = t(key);
    return state.coreFresh && state.editorFresh && !state.stopping
      ? description : t('health.lastKnown', {state: description});
  }

  function hostedZrokControls(preserved) {
    const status = hostedZrokStatus();
    if (!status) {
      const box = document.createElement('div');
      box.append(hint(t('route.zrokLimit')));
      if (state.editor && !hostedGeminiRoots().length) box.append(hint(t('route.zrokHostedRootNeeded')));
      return box;
    }
    const box = document.createElement('div');
    box.className = 'route-setup';
    const title = document.createElement('b');
    title.textContent = t('route.zrokHostedTitle');
    box.append(title, hint(t('route.zrokHostedSeparate')));
    box.append(hint(status.busy === true ? t('route.zrokBusy')
      : status.retry_wait === true ? ownerRouteText('route.zrokRetryWait') : ownerRouteText(status.proof_ready ? 'route.zrokHostedProven' : 'route.zrokHostedUnverified')));
    if (!status.busy && status.proof_ready) {
      const url = editButton(t('route.zrokHostedShowUrl'), () => {
        if (hostedZrokStatus()?.proof_ready) return hostedZrokAction('show_hosted_zrok_url');
      });
      url.dataset.focus = 'hosted-zrok-url';
      box.append(url);
      if (status.paired) box.append(hint(ownerRouteText('route.zrokHostedPaired')));
      if (status.resumable) box.append(hint(ownerRouteText('route.zrokHostedResumable')));
      else if(status.paired)box.append(hint(ownerRouteText('classic.tokenUnconfirmed')));
      {
        const pair = editButton(t('classic.pairingView'), () => {
          const live = hostedZrokStatus();
          if (live?.proof_ready) return hostedZrokAction('arm_hosted_zrok_pairing');
        });
        pair.dataset.focus = 'hosted-zrok-pair';
        box.append(pair);
      }
    } else if (!status.busy) {
      if (status.saved_route===true) {
        const resume=editButton(t('classic.resume'),()=>{
          const s=hostedZrokStatus();
          if(s?.saved_route && !s.busy && !s.proof_ready) return hostedZrokAction('connect_hosted_zrok',{issuer:'',selectedRoot:''},'route.zrokHostedVerifyDone');
        });
        resume.dataset.focus='hosted-zrok-resume';box.append(resume);
      }
      box.append(hostedZrokSetup(preserved, status, hostedGeminiRoots()));
    }
    // A retained in-process owner can explicitly Stop even if status
    // refuses every flag after grant revocation. The native backend still
    // confirms intent and closes only its local listener, not the share.
    const stop = editButton(t('route.zrokHostedStop'), () => {
      if (hostedZrokStatus()) return hostedZrokAction('stop_hosted_zrok', undefined, 'route.zrokHostedStopDone');
    });
    stop.dataset.focus = 'hosted-zrok-stop';
    box.append(stop);
    return box;
  }

  function manualOriginRow() {
    const row = document.createElement('div');
    row.className = 'route-row';
    const title = document.createElement('b');
    title.textContent = t('route.manualTitle');
    row.append(title, hint(t('route.manualInfo')));
    const mode = state.editor?.manual_origin;
    if (!mode?.setup_available) {
      row.append(hint(t('route.manualUnavailable')));
      return row;
    }
    const enabled = Number.isInteger(mode.local_port);
    row.append(hint(ownerRouteText(mode.ready ? 'route.manualReady'
      : mode.cloudflared_configured && mode.cloudflared_state==='stopped' ? 'route.cloudflaredOriginClosed'
      : enabled ? 'route.manualRefused' : 'route.manualDisabled')));
    const field = document.createElement('input');
    field.type = 'number';
    field.min = '1024';
    field.max = '65535';
    field.value = String(mode.local_port || 43830);
    field.setAttribute('aria-label', t('route.manualPort'));
    field.dataset.focus = 'manual-origin-port';
    field.disabled = !canEdit();
    const enable = editButton(t('route.manualEnable'), () => {
      if (!canEdit() || !state.editor?.manual_origin?.setup_available) return;
      const port = Number(field.value);
      if (!Number.isInteger(port) || port < 1024 || port > 65535) return;
      return saveSetting(() => invoke('configure_manual_origin', { localPort: port }));
    });
    enable.dataset.focus = 'manual-origin-enable';
    row.append(field, enable);
    const cloudState = mode.cloudflared_state;
    const cloudLabels = {
      starting:'route.cloudflaredStarting',ready:'route.cloudflaredReady',
      stopped:'route.cloudflaredStopped',unavailable:'route.cloudflaredUnavailable',
      cleanup_unconfirmed:'route.cloudflaredCleanup'
    };
    if (mode.cloudflared_configured && cloudLabels[cloudState]) row.append(hint(ownerRouteText(cloudLabels[cloudState])),hint(t('route.cloudflaredLimit')));
    if (mode.cloudflared_setup_available && cloudState !== 'cleanup_unconfirmed') {
      const startCloud = editButton(t('route.cloudflaredStart'), () => {
        if (!canEdit() || !state.editor?.manual_origin?.cloudflared_setup_available
          || state.editor?.manual_origin?.cloudflared_state==='cleanup_unconfirmed') return;
        const port = Number(field.value);
        if (!Number.isInteger(port) || port < 1024 || port > 65535) return;
        return saveSetting(() => invoke('configure_cloudflared_origin',{localPort:port}));
      });
      startCloud.dataset.focus = 'cloudflared-origin-start';
      row.append(startCloud);
    } else if (mode.cloudflared_setup_available === false) {
      row.append(hint(t('route.cloudflaredConflict')));
    }
    if (cloudState==='ready') {
      const details = editButton(t('route.cloudflaredDetails'), () => {
        if (!canEdit() || state.editor?.manual_origin?.cloudflared_state!=='ready') return;
        return invoke('show_cloudflared_origin').catch(error=>toast(typeof error==='string'?error:t('edit.failed')));
      });
      details.dataset.focus='cloudflared-origin-details';
      row.append(details);
      for (const [label, field] of [['route.copyCoreUrl','cloudflared_core_url'], ['route.copyDesktopUrl','cloudflared_desktop_url']]) {
        const copy = copyUrlButton(label, field); if (copy) row.append(copy);
      }
    }
    if (enabled) {
      const stop = editButton(t('route.manualDisable'), () => {
        if (!canEdit() || !Number.isInteger(state.editor?.manual_origin?.local_port)) return;
        return saveSetting(() => invoke('configure_manual_origin', { localPort: null }));
      });
      stop.dataset.focus = 'manual-origin-disable';
      row.append(stop);
    }
    if (mode.ready) {
      const details = editButton(t('route.manualDetails'), () => {
        if (!canEdit() || !state.editor?.manual_origin?.ready) return;
        return invoke('show_manual_origin').catch(error => toast(typeof error === 'string' ? error : t('edit.failed')));
      });
      details.dataset.focus = 'manual-origin-details';
      row.append(details);
      for (const [label, field] of [['route.localCopyCore','manual_core_url'], ['route.localCopyDesktop','manual_desktop_url']]) {
        const copy = copyUrlButton(label, field); if (copy) row.append(copy);
      }
    }
    return row;
  }

  function hostedTailscaleStatus() {
    const status = state.editor?.hosted_tailscale;
    return status && ['available','busy','retained','proof_ready','paired','resumable']
      .every(key => typeof status[key] === 'boolean') ? status : null;
  }

  async function managedTailscaleAction(command, args, successKey) {
    if (!canEdit()) return;
    state.stopping = true;
    invalidateOwnerReads(false);
    render();
    try {
      if (await invoke(command,args) === true && successKey) toast(t(successKey));
    } catch (error) {
      // Closed native ManagedError messages; never echo provider stderr,
      // credentials, or other arbitrary error content.
      const reasons = {
        'Choose a canonical Tailscale Funnel URL and approved folder.':'route.tsInvalid',
        'This node has not enabled HTTPS/Funnel for that exact port.':'route.tsPolicy',
        'Tailscale denied permission to manage this node. ComGu did not enable operator rights.':'route.tsPermission',
        'The Tailscale port is in use or its configuration changed. No existing site is replaced and no alternate URL is selected.':'route.tsConflict',
        'Tailscale has not confirmed this update or its removal. ComGu is holding the local port and blocking new publication. Retry setup to recheck; inspect Tailscale before restarting ComGu.':'route.tsCleanupHold',
        'The Tailscale port or route is already in use; nothing will be overwritten.':'route.tsConflict',
        'The local owner approval is no longer current.':'route.tsRevoked',
        'The stock Tailscale service or foreground protocol is unavailable.':'route.tsDaemon',
        'Tailscale did not confirm the exact mapping; the session was closed without retrying.':'route.tsAmbiguous',
        'The local listener is closed, but Tailscale removal could not be confirmed.':'route.tsCleanup',
        'The private saved route could not be verified for this issuer, scope and root.':'route.tsRecords',
        'The private loopback gateway could not open.':'route.tsListener',
        'The one-time TLS route proof did not match the held listener.':'route.tsProof',
        'The gateway is not ready for a new local pairing.':'route.tsPairing',
        'All 8 Gemini account slots are in use. Revoke an account before adding another.':'geminiAccounts.limit',
      };
      toast(t(typeof error === 'string' && Object.hasOwn(reasons,error) ? reasons[error] : 'route.tsManagedFailed'));
    } finally {
      if (await reconcileOwnerAction()) {
        await Promise.all([refreshSettings(),refreshConnections()]);
        render();
      }
    }
  }

  function hostedTailscaleControls(preserved) {
    const status = hostedTailscaleStatus();
    if (!status) return null;
    const box = document.createElement('div');
    box.className = 'route-setup';
    const title = document.createElement('b');
    title.textContent = t('route.tsManaged');
    box.append(title);
    const roots = hostedGeminiRoots();
    if (status.busy) box.append(hint(t('route.tsManagedBusy')));
    else if (status.proof_ready) {
      box.append(hint(ownerRouteText('route.tsManagedReady')));
      const url = editButton(t('route.zrokHostedShowUrl'), () => {
        if (hostedTailscaleStatus()?.proof_ready) return managedTailscaleAction('show_hosted_tailscale_url');
      });
      url.dataset.focus='hosted-tailscale-url';
      box.append(url);
      if (status.resumable) box.append(hint(ownerRouteText('route.zrokHostedResumable')));
      {
        if (status.paired && !status.resumable) box.append(hint(ownerRouteText('route.tsRepair')));
        const pair=editButton(t('classic.pairingView'),()=>{
          const current=hostedTailscaleStatus();
          if (current?.proof_ready) return managedTailscaleAction('arm_hosted_tailscale_pairing');
        });
        pair.dataset.focus='hosted-tailscale-pair';
        box.append(pair);
      }
    } else if (status.retained) box.append(hint(ownerRouteText('route.tsManagedLost')));
    else if (status.available && roots.length) {
      if (preserved) box.append(preserved);
      else {
        const details=document.createElement('details');
        details.dataset.managedTailscale='1';
        details.dataset.profile=state.settings?.profile||'';
        details.dataset.locale=lang;
        details.dataset.roots=hostedRootSnapshot(roots);
        const summary=document.createElement('summary');
        summary.textContent=t('route.tsManagedVerify');
        const form=document.createElement('form');
        form.className='route-setup';form.autocomplete='off';
        const label=document.createElement('label'); label.className='field';
        const issuer=document.createElement('input');
        issuer.type='text';issuer.name='issuer';issuer.required=true;
        issuer.maxLength=200;issuer.autocomplete='off';issuer.spellcheck=false;
        label.append(t('route.tsManagedIssuer'),issuer);
        const primaryLabel=document.createElement('label');primaryLabel.className='field';
        primaryLabel.append(t('route.zrokHostedRoot'));
        const primary=document.createElement('select');primary.name='primary';
        for(const root of roots){
          const option=document.createElement('option');option.value=root.alias;option.textContent='/'+root.alias;primary.append(option);
        }
        primaryLabel.append(primary);
        const verify=document.createElement('button');
        verify.type='submit';verify.className='btn btn-solid';verify.textContent=t('route.tsManagedVerify');verify.disabled=!canEdit();
        form.append(primaryLabel,label,hint(t('route.tsManagedNote')),verify);
        details.append(summary,form);box.append(details);
        details.addEventListener('toggle',()=>{if(!details.open)form.reset();});
        form.addEventListener('submit',event=>{
          event.preventDefault();
          const current=hostedTailscaleStatus();
          if (!canEdit() || !form.isConnected || !current?.available || current.busy || current.retained || current.proof_ready
              || details.dataset.profile !== state.settings?.profile || details.dataset.roots !== hostedRootSnapshot(hostedGeminiRoots())
              || !roots.some(root=>root.alias===primary.value) || !form.reportValidity()) return;
          const args={issuer:issuer.value,selectedRoot:primary.value};
          form.reset();
          void managedTailscaleAction('connect_hosted_tailscale',args);
        });
      }
    } else box.append(hint(t('route.tsUnavailable')));
    if(status.busy || status.retained || status.proof_ready){
      const stop=editButton(t('route.tsManagedStop'),()=>managedTailscaleAction('stop_hosted_tailscale',undefined,'route.tsManagedStopped'));
      stop.dataset.focus='hosted-tailscale-stop';
      box.append(stop);
    }
    return box;
  }

  function routeRow(id, channel, preservedDraft, preservedManaged) {
    const row = document.createElement('div');
    row.className = 'route-row';
    const head = document.createElement('div');
    head.className = 'route-head';
    const dot = document.createElement('span');
    dot.className = 'conn-dot' + (channel ? ' ' + channelDotClass(channel.state) : '');
    const name = document.createElement('b');
    name.textContent = t(CHANNEL_NAMES[id]);
    head.append(dot, name);
    if (channel) head.append(tag(state.connectionsFresh ? channelStateLabel(channel.state) : t('health.lastKnown', { state: channelStateLabel(channel.state) }), channelTagClass(channel.state)));
    else head.append(tag(t('cn.notReported')));
    const detail = document.createElement('p');
    detail.className = 'conn-reason' + (channel && channel.state === 'refused' ? ' is-bad' : '');
    detail.textContent = channel ? channel.detail : t('cn.notReported');
    row.append(head, detail);
    const saved = state.editor?.saved_providers?.[id];
    if (saved && typeof saved.enabled === 'boolean' && typeof saved.saved_ready === 'boolean') {
      const target = !saved.enabled;
      const action = editButton(t(target ? 'route.enableSaved' : 'route.disableSaved'), () => {
        if (!canEdit() || state.editor.saved_providers[id]?.enabled !== saved.enabled) return;
        const confirmKey = target && id === 'oai_tunnel' && saved.desktop_saved
          ? 'route.enableBothConfirm' : target && id === 'tailscale' ? 'route.tsEnableConfirm'
            : target ? 'route.enableConfirm' : 'route.disableConfirm';
        if (!window.confirm(t(confirmKey))) return;
        const name = id === 'oai_tunnel' ? 'openai_tunnel' : id;
        return saveSetting(() => invoke('set_provider_enabled', { name, enabled: target }));
      });
      action.dataset.focus = 'toggle-provider-' + id;
      // Incomplete/invalid saved configuration cannot be enabled. An enabled
      // but broken provider can always be disabled by its local owner.
      action.disabled ||= target && !saved.saved_ready;
      row.append(action);
      if (id === 'oai_tunnel' && saved.desktop_saved) row.append(hint(t('route.desktopSaved')));
      if (id === 'oai_tunnel' && saved.desktop_invalid) row.append(hint(t('route.desktopInvalid')));
      if (id === 'oai_tunnel' && !saved.enabled) {
        if (!saved.saved_ready && state.editor?.openai_setup_available) row.append(hint(t('route.setupMissing')));
        // OpenAI configuration lives in the visible ChatGPT wizard, not a second route picker.
      } else if (id === 'tailscale' && !saved.enabled) {
        row.append(tailscaleObserverSetup(preservedDraft));
      } else if (target && !saved.saved_ready) {
        row.append(hint(t('route.noSaved')));
      }
      if (id === 'tailscale') row.append(hint(t('route.tsObserveOnly')));
    }
    // A legacy saved fixture has independent controls under Advanced; it is not hosted zrok readiness.
    if (id === 'tailscale') {
      const managed=hostedTailscaleControls(preservedManaged);
      if(managed) row.prepend(managed);
    }
    return row;
  }

  async function geminiAccountAction(command, args, successKey) {
    if (!canEdit()) return;
    state.stopping = true;
    invalidateOwnerReads(false);
    render();
    try {
      const success = await invoke(command, args);
      if (success === true && successKey) toast(t(successKey));
    } catch (error) {
      const reasons = {
        'All 8 Gemini account slots are in use. Revoke an account before adding another.':'geminiAccounts.limit',
        'The gateway is not ready for a new local pairing.':'route.tsPairing',
      };
      toast(t(typeof error === 'string' && Object.hasOwn(reasons,error) ? reasons[error] : 'geminiAccounts.revokeFailed'));
    } finally {
      if (await reconcileOwnerAction()) {
        await Promise.all([refreshSettings(),refreshConnections()]);
        render();
      }
    }
  }

  function geminiAccountsPanel() {
    const z = hostedZrokStatus(), ts = hostedTailscaleStatus();
    const routes = [];
    if (z?.proof_ready) routes.push({key:'zrok', status:z, label:t('geminiAccounts.routeZrok')});
    if (ts?.proof_ready) routes.push({key:'tailscale', status:ts, label:t('geminiAccounts.routeTailscale')});
    if (!routes.length) return [];
    const nodes = [];
    for (const route of routes) {
      const accounts = Array.isArray(route.status.accounts) ? route.status.accounts : [];
      const max = Number.isInteger(route.status.max_accounts) && route.status.max_accounts > 0 ? route.status.max_accounts : 8;
      const block = el('div','route-setup');
      const head = el('div','route-head');
      head.append(el('b','', t('geminiAccounts.title') + ' · ' + route.label));
      block.append(head);
      block.append(hint(t('geminiAccounts.count', {count: accounts.length, max})));
      if (!accounts.length) block.append(hint(t('geminiAccounts.empty')));
      for (const account of accounts) {
        if (!account || typeof account.account_id !== 'string' || typeof account.client_id_prefix !== 'string') continue;
        const row = el('div','gemini-account');
        row.dataset.accountId = account.account_id;
        const rowHead = el('div','route-head');
        rowHead.append(el('b','', t('geminiAccounts.clientPrefix', {prefix: account.client_id_prefix})));
        const stateKey = account.refresh_active ? (account.access_active ? 'geminiAccounts.active' : 'geminiAccounts.expired') : 'geminiAccounts.refreshExpired';
        rowHead.append(tag(t(stateKey)));
        row.append(rowHead);
        const paired = Number.isFinite(account.paired_at) && account.paired_at > 0 ? formatTime(account.paired_at) : t('geminiAccounts.unknownTime');
        const used = Number.isFinite(account.last_used) && account.last_used > 0 ? formatTime(account.last_used) : t('geminiAccounts.neverUsed');
        row.append(hint(t('geminiAccounts.pairedAt') + ': ' + paired + ' · ' + t('geminiAccounts.lastUsed') + ': ' + used));
        const revoke = editButton(t('geminiAccounts.revoke'), () => {
          const live = route.key === 'zrok' ? hostedZrokStatus() : hostedTailscaleStatus();
          const current = Array.isArray(live?.accounts) ? live.accounts.find(item => item.account_id === account.account_id) : null;
          if (!current || !live?.proof_ready) return;
          return geminiAccountAction('revoke_gemini_account', {route: route.key, accountId: account.account_id}, 'geminiAccounts.revoked');
        });
        revoke.dataset.focus = 'gemini-account-revoke-' + route.key + '-' + account.client_id_prefix;
        row.append(revoke);
        block.append(row);
      }
      if (routes.length === 1 && accounts.length > 0 && accounts.length < max) {
        const add = editButton(t('geminiAccounts.add'), () => {
          const live = route.key === 'zrok' ? hostedZrokStatus() : hostedTailscaleStatus();
          if (!live?.proof_ready) return;
          if (route.key === 'zrok') return hostedZrokAction('arm_hosted_zrok_pairing', {add:true});
          return managedTailscaleAction('arm_hosted_tailscale_pairing', {add:true});
        });
        add.dataset.focus = 'gemini-account-add-' + route.key;
        block.append(add);
      } else if (accounts.length >= max) {
        block.append(hint(t('geminiAccounts.limit')));
      } else if (routes.length > 1 && accounts.length > 0) {
        block.append(hint(t('geminiAccounts.addUnavailable')));
      }
      nodes.push(block);
    }
    return nodes;
  }

  function renderConnectionsSetup() {
    const scroll = elements.setupBody.scrollTop;
        const previousTailscale = elements.setupBody.querySelector('details[data-tailscale-setup]');
    const rootAliases = Array.isArray(state.editor?.roots) ? state.editor.roots.map(root => root.alias) : [];
    const preservedTailscale = previousTailscale?.open && !previousTailscale.closest('details:not([open])') && canEdit()
      && state.editor?.tailscale_setup_available && !state.editor?.saved_providers?.tailscale?.enabled
      && state.page === 'connections' && previousTailscale.dataset.profile === state.settings?.profile
      && previousTailscale.dataset.locale === lang
      && previousTailscale.dataset.rootAliases === JSON.stringify(rootAliases) ? previousTailscale : null;
    const previousHostedZrok = elements.setupBody.querySelector('details[data-zrok-hosted-setup]');
    const hostedRoots = hostedGeminiRoots();
    const hostedStatus = hostedZrokStatus();
    const preservedHostedZrok = previousHostedZrok?.open && !previousHostedZrok.closest('details:not([open])') && canEdit()
      && hostedStatus?.available && !hostedStatus.busy && !hostedStatus.proof_ready
      && state.page === 'connections' && previousHostedZrok.dataset.profile === state.settings?.profile
      && previousHostedZrok.dataset.locale === lang && previousHostedZrok.dataset.saved === String(hostedStatus.saved_ready)
      && hostedRoots.length > 0
      && previousHostedZrok.dataset.roots === hostedRootSnapshot(hostedRoots) ? previousHostedZrok : null;
    const previousManaged = elements.setupBody.querySelector('details[data-managed-tailscale]');
    const managedStatus=hostedTailscaleStatus();
    const preservedManaged=previousManaged?.open && !previousManaged.closest('details:not([open])') && canEdit()
      && managedStatus?.available && !managedStatus.busy && !managedStatus.retained && !managedStatus.proof_ready
      && state.page==='connections' && previousManaged.dataset.profile===state.settings?.profile
      && previousManaged.dataset.locale===lang && previousManaged.dataset.roots===hostedRootSnapshot(hostedRoots) ? previousManaged : null;
    if(previousManaged && !preservedManaged) previousManaged.querySelector('form').reset();
    const draftFocus = [preservedTailscale, preservedHostedZrok, preservedManaged].some(draft => draft?.contains(document.activeElement))
      ? document.activeElement : null;
        if (previousTailscale && !preservedTailscale) previousTailscale.querySelector('form').reset();
    if (previousHostedZrok && !preservedHostedZrok) previousHostedZrok.querySelector('form').reset();
    const focus = elements.setupBody.contains(document.activeElement) ? document.activeElement : null;
    const selection = focus?.tagName === 'INPUT' && focus.readOnly ? {
      key: focus.dataset.fieldKey, value: focus.value, start: focus.selectionStart, end: focus.selectionEnd,
    } : null;
        const roots = (state.core?.owned || state.core?.owner_busy) && Array.isArray(state.editor?.roots)
      ? state.editor.roots.filter(root => root.chatgpt || ['read', 'edit', 'full'].includes(root.gemini))
      : state.settings && Array.isArray(state.settings.approved_roots)
        ? state.settings.approved_roots
        : null;
    const core = state.core;
    const running = coreRunning();
    const channels = channelLookup();
    const coreChannel = channels.chatgpt_core || null;
    const desktopChannel = channels.chatgpt_desktop || null;
    const geminiChannel = channels.gemini_gateway || null;
    const gpt=gptSaved(), z=hostedStatus, ts=managedStatus;
    const verified=state.coreFresh&&state.editorFresh&&!state.stopping;
    const ownRoots=state.editorFresh ? state.editor?.roots||[] : [];
    const shared=ownRoots.filter(r=>r.chatgpt);
    const actualCall=state.connectionsFresh && !!coreChannel?.request_seen && isActiveState(coreChannel?.state);
    const stageValue=(known,v)=>t(!known?'st.notReported':v?'classic.observed':'classic.notObserved');
    setText(byId('geminiScope'),hostedRoots.length?hostedRoots.map(r=>'/'+r.alias).join(', '):t('folders.empty'));
    setText(byId('geminiStatus'),geminiDescription());
    const freshGem=verified&&!!(z||ts);
    const stages=[
      ['classic.local',state.coreFresh,coreRunning()],
      ['classic.https',freshGem,!!(z?.proof_ready||ts?.proof_ready)],
      ['classic.oauth',freshGem,!!((z?.proof_ready&&z.resumable)||(ts?.proof_ready&&ts.resumable))],
      ['classic.request',state.connectionsFresh&&!!geminiChannel,!!geminiChannel?.request_seen],
    ];
    byId('geminiStages').replaceChildren(...stages.map(([k,known,v])=>el('li','',t(k)+': '+stageValue(known,v))));
    const accountsBox=byId('geminiAccounts');
    const accountNodes=geminiAccountsPanel();
    accountsBox.hidden=accountNodes.length===0;
    accountsBox.replaceChildren(...accountNodes);
    const zp=byId('native-zrok'),tp=byId('native-tailscale');
    zp.replaceChildren(hostedZrokControls(preservedHostedZrok));
    tp.replaceChildren(routeRow('tailscale',channels.tailscale,preservedTailscale,preservedManaged));
    const pair=byId('geminiPair');pair.disabled=!canEdit();
    setText(pair,t(z?.proof_ready || ts?.proof_ready?'classic.pairingView':'setup.geminiConnect'));
    const disconnect=byId('geminiDisconnect');const liveGem=[!!(z?.proof_ready||z?.busy),!!(ts?.proof_ready||ts?.busy||ts?.retained)];
    disconnect.hidden=!liveGem.includes(true);disconnect.disabled=!canEdit();
    disconnect.title=liveGem.every(Boolean)?t('classic.chooseDisconnect'):t(liveGem[0]?'route.zrokHostedStop':'route.tsManagedStop');
    byId('native-gemini-details').replaceChildren(connectorCard('gemini','ComGu Gemini',geminiConnectorTag(),surfaceServer('gemini'),geminiChannel),geminiDesktopPermission('connections'));
    const local=byId('native-core-first');local.replaceChildren();
    if(!running){local.append(hint(t('step.core')),powerButton());}
    const other=byId('setup-advanced-routes'); other.replaceChildren(manualOriginRow());
    const prior=state.editor?.saved_providers?.zrok2;
    if(prior?.enabled || prior?.saved_ready) other.append(routeRow('zrok2',channels.zrok2));
    byId('wizAddFolder').disabled=!canEdit();
    setText(byId('wizFolders'),shared.length?shared.map(r=>'/'+r.alias).join(', '):t('folders.empty'));
    paintOpenAiFields();
    const phase=gptTransport();
    const complete={folder:verified&&shared.length>0,tunnel:verified&&!!gpt?.core_id,key:verified&&gpt?.credential_state==='protected',connect:phase==='verified',chatgpt:actualCall};
    let first=true;
    for(const li of byId('wizard').querySelectorAll('li[data-step]')){
      const done=complete[li.dataset.step]===true;
      li.classList.toggle('is-done',done);li.classList.toggle('is-current',first&&!done);
      if(first&&!done) {li.setAttribute('aria-current','step');first=false;} else li.removeAttribute('aria-current');
    }
    const allDone=Object.values(complete).every(Boolean);
    byId('wizard').classList.toggle('is-tidy',allDone&&!state.showFinished);
    byId('wizExpand').hidden=!allDone;
    byId('wizExpand').setAttribute('aria-expanded',String(state.showFinished));
    setText(byId('wizExpand'),t(state.showFinished?'setup.hideFinishedSteps':'setup.showAllSteps'));
    setText(byId('wizConnect'),t(gpt?.enabled?'common.disconnect':'common.connect'));
    byId('wizConnect').disabled=!canEdit()||!(gpt?.enabled||gpt?.saved_ready||gptBinding());
    setText(byId('wizStatus'),t('classic.transport.'+phase));
    const statusNode=byId('wizStatus');statusNode.title=state.connectionsFresh?channels.oai_tunnel?.detail||'':'';
    const cards=byId('connectorCards');
    cards.replaceChildren(connectorCard('core','ComGu Core',t('cn.required'),surfaceServer('core'),coreChannel),
      connectorCard('desktop','ComGu Desktop',t('cn.optional'),surfaceServer('desktop'),desktopChannel));
    if(gpt?.desktop_invalid) cards.append(hint(t('route.desktopInvalid')));
    if(gpt?.desktop_saved) cards.append(hint(t('route.desktopSaved')));
    setText(byId('chatgptConn'),t('classic.headerScope'));
    setText(byId('wizChatgpt'),stageValue(state.connectionsFresh&&!!coreChannel,actualCall));
    const badge=byId('setupBadge');badge.hidden=phase==='verified'&&actualCall;
    badge.title=t('classic.setupRemaining');
    byId('setup-count').hidden=true;
    for(const btn of document.querySelectorAll('[data-open-setup-link]')) btn.disabled=!canEdit();
    if (selection) {
      const input = [...elements.setupBody.querySelectorAll('input[readonly]')]
        .find(candidate => candidate.dataset.fieldKey === selection.key && candidate.value === selection.value);
      if (input) {
        input.focus({ preventScroll: true });
        input.setSelectionRange(selection.start, selection.end);
      }
    }
    if (draftFocus?.isConnected) draftFocus.focus({ preventScroll: true });
    elements.setupBody.scrollTop = scroll;
  }

  function renderConnectionsChannels() {
    elements.channelsBody.replaceChildren();
    const channels = channelLookup();
    const scope = hint(t('cn.scopeNote') + (state.connections && !state.connectionsFresh ? ' ' + t('st.lastKnown') : ''));
    scope.className = 'hint channel-scope';
    elements.channelsBody.append(scope);
    let active = 0;
    const ids = channels.oai_desktop_tunnel ? [...CHANNELS, 'oai_desktop_tunnel'] : CHANNELS;
    for (const id of ids) {
      const channel = channels[id] || null;
      if (channel && isActiveState(channel.state)) active += 1;
      const row = document.createElement('div');
      row.className = 'chan';
      row.setAttribute('role', 'listitem');

      const head = document.createElement('div');
      head.className = 'chan-head';
      const dot = document.createElement('span');
      dot.className = 'conn-dot' + (channel ? ' ' + channelDotClass(channel.state) : '');
      const name = document.createElement('span');
      name.className = 'chan-name';
      name.textContent = id;
      head.append(dot, name);
      if (channel) head.append(tag(state.connectionsFresh ? channelStateLabel(channel.state) : t('health.lastKnown', { state: channelStateLabel(channel.state) }), channelTagClass(channel.state)));
      else head.append(tag(t('cn.notReported')));
      row.append(head);

      // Advanced diagnostics retain exact machine values (including raw
      // request_seen), not a second set of main setup status cards.
      const machine = document.createElement('code');
      machine.className = 'machine-status';
      machine.textContent = channel ? JSON.stringify(channel) : t('cn.notReported');
      row.append(machine);
      elements.channelsBody.append(row);
    }
    setText(
      elements.channelsCount,
      state.connections ? (state.connectionsFresh ? active + ' / ' + ids.length : t('health.lastKnown', {state: active + ' / ' + ids.length})) : '—',
    );
  }

  function renderConnections() {
    const setupKey = lang + '|' + JSON.stringify([state.page,
      state.core, state.coreError, state.coreFresh, state.toolsFresh, state.connectionsFresh,
      state.settings?.approved_roots, state.settingsError, state.editor, state.editorFresh, state.editorStatus, state.stopping,
      state.connections, state.connectionsError,
      SURFACES.map(surfaceServer), geminiDescription(), geminiDesktopStatus(),
    ]);
    if (changed('connection-setup', setupKey)) renderConnectionsSetup();
    if (changed('connection-channels', JSON.stringify([lang, state.connections, state.connectionsFresh]))) renderConnectionsChannels();
  }

  function jobMeta(job, section) {
    const label = section === 'running' && !state.activityFresh
      ? t('health.lastKnown', {state: jobStateLabel(job.state)}) : jobStateLabel(job.state);
    if (section === 'running') {
      if (job.started_at) {
        return label + ' · ' + t('act.started') + ' ' + formatTime(job.started_at);
      }
      return label + ' · ' + t('act.queued') + ' ' + formatTime(job.created_at);
    }
    const parts = [label];
    if (job.outcome_code && job.outcome_code !== job.state) parts.push(job.outcome_code);
    if (job.finished_at) parts.push(t('act.finished') + ' ' + formatTime(job.finished_at));
    else parts.push(formatTime(job.created_at));
    return parts.join(' · ');
  }

  function jobSide(job, section) {
    if (section === 'running') {
      return job.started_at ? formatDuration(job.started_at, state.activityFresh ? null : state.activityAt) : jobStateLabel(job.state);
    }
    return job.outcome_code || jobStateLabel(job.state);
  }

  function jobRow(job, section) {
    const problem = isProblem(job);
    // v3 Chat toolBody: keep the open call keyed by durable ID, not DOM position.
    const disclosure = document.createElement('details');
    disclosure.className = 'tool job-receipt';
    disclosure.open = job.id === state.selectedId;
    const row = document.createElement('summary');
    row.className = 'job' + (disclosure.open ? ' is-sel' : '');
    row.dataset.jobId = job.id;
    row.setAttribute('aria-expanded', String(disclosure.open));

    const dot = document.createElement('span');
    dot.className = 'job-dot'
      + (state.activityFresh && job.state === 'running' ? ' is-running' : (problem ? ' is-bad' : ''));
    dot.setAttribute('aria-hidden', 'true');

    const main = document.createElement('span');
    main.className = 'job-main';
    const command = document.createElement('span');
    command.className = 'job-cmd';
    command.textContent = job.preview || t('act.noCommand');
    const meta = document.createElement('span');
    meta.className = 'job-meta';
    meta.textContent = jobMeta(job, section);
    main.append(command, meta);

    const side = document.createElement('span');
    side.className = 'job-side' + (problem ? ' is-bad' : '');
    side.textContent = jobSide(job, section);
    if (section === 'running' && state.activityFresh && job.started_at) side.dataset.startedAt = String(job.started_at);

    row.append(dot, main, side);
    row.addEventListener('click', event => {
      event.preventDefault(); // only the selected, owner-bound row may host detail
      if (state.selectedId === job.id) closeJob();
      else selectJob(job.id);
    });
    disclosure.append(row);
    return disclosure;
  }

  function renderJobList(container, jobs, section, emptyText) {
    const previousScroll = container.scrollTop;
    container.replaceChildren();
    if (!jobs.length) {
      container.append(empty(emptyText));
      container.scrollTop = 0;
      return;
    }
    for (const job of jobs) {
      const item = document.createElement('div');
      item.setAttribute('role', 'listitem');
      item.append(jobRow(job, section));
      container.append(item);
    }
    container.scrollTop = previousScroll;
  }

  function updateJobSelection() {
    let host = document.getElementById('activity-detail-park');
    for (const row of document.querySelectorAll('.job')) {
      const selected = row.dataset.jobId === state.selectedId;
      row.classList.toggle('is-sel', selected);
      row.setAttribute('aria-expanded', String(selected));
      row.parentElement.open = selected;
      if (selected) host = row.parentElement;
    }
    if (elements.detailCard.parentElement !== host) host.append(elements.detailCard);
  }

  function renderActivityLists() {
    const focused = document.activeElement?.dataset.jobId;
    const data = state.activity;
    const running = data && Array.isArray(data.running) ? data.running : [];
    const history = data && Array.isArray(data.history) ? data.history : [];
    setText(elements.runningCount, data ? (state.activityFresh ? String(running.length) : t('health.lastKnown', {state: String(running.length)})) : '—');
    const listEmpty = t(state.coreFresh&&state.core?.core==='no_profile'?'core.no_profile':state.activityError?'act.unavailable':'act.loadingList');
    renderJobList(
      elements.runningList,
      running,
      'running',
      data ? t('act.emptyRunning') : listEmpty,
    );
    if (data && !state.activityFresh) elements.runningList.prepend(hint(t('act.staleSnapshot')));
    const shown = state.filter === 'problems' ? history.filter(isProblem) : history;
    let historyEmpty;
    if (!data) historyEmpty = listEmpty;
    else if (state.filter === 'problems') historyEmpty = t('act.emptyProblems');
    else historyEmpty = t('act.emptyHistory');
    const events=sessionEvents(state.filter), scroll=elements.historyList.scrollTop;
    elements.historyList.classList.toggle('only-device',state.filter==='device');
    elements.historyList.replaceChildren();
    const timeline=[...shown.map(job=>({job,ms:job.started_at||job.created_at||0})),...events.map(event=>({event,ms:event.timestamp_ms}))].sort((a,b)=>b.ms-a.ms);
    for(const {job,event} of timeline){
      const item=el('div');item.setAttribute('role','listitem');item.append(job?jobRow(job,'history'):receiptRow(event));elements.historyList.append(item);
    }
    if(!timeline.length)elements.historyList.append(empty(state.filter==='device'&&data?t('legacy.deviceEmpty'):historyEmpty));
    elements.historyList.scrollTop=scroll;
    byId('activityRunning').hidden=!running.length||state.filter==='problems';
    setText(byId('versionLine'),t('classic.copyScope'));
    const problemCount=[...history,...running].filter(isProblem).length+sessionEvents('problems').length;
    problemBadge(byId('logProblems'),problemCount);
    for(const id of ['copy-activity-json','copy-activity-text']){
      const b=byId(id);b.disabled=!canReadOwner()||!state.receipts?.revision||!sessionEvents(state.filter).length;b.title=t('classic.copyScope');
    }
    if(state.receipts?.truncated) elements.historyList.prepend(hint(t('classic.boundedEvents')));
    if (data && !state.activityFresh) elements.historyList.prepend(hint(t('act.staleSnapshot')));
    if (data?.truncated) {
      elements.historyList.prepend(hint(t('act.truncated', { n: data.running.length + data.history.length })));
    }
    if (data && state.filter === 'problems' && !shown.length) {
      const emptyElement = elements.historyList.querySelector('.empty');
      if (emptyElement) {
        const clear = document.createElement('button');
        clear.type = 'button';
        clear.className = 'btn';
        clear.textContent = t('act.clear');
        clear.addEventListener('click', () => {
          state.filter = 'all';
          render();
        });
        emptyElement.append(' ', clear);
      }
    }
    if (focused) {
      const row = [...document.querySelectorAll('.job')].find(candidate => candidate.dataset.jobId === focused);
      row?.focus({ preventScroll: true });
    }
    for (const button of elements.filterButtons) {
      const selected = button.dataset.filter === state.filter;
      button.classList.toggle('is-sel', selected);
      button.setAttribute('aria-pressed', selected ? 'true' : 'false');
    }
  }

  function metaItem(label, value) {
    const span = document.createElement('span');
    span.append(label + ' ');
    const strong = document.createElement('b');
    strong.textContent = value;
    span.append(strong);
    return span;
  }

  function renderActivityDetail() {
    const body = elements.detailBody;
    const previousPre = body.querySelector('.detail-out');
    const previousId = body.querySelector('input[readonly]');
    const keepIdFocus = previousId?.value === state.selectedId && document.activeElement === previousId;
    const selection = keepIdFocus ? [previousId.selectionStart, previousId.selectionEnd] : null;
    const previousScroll = previousPre ? previousPre.scrollTop : 0;
    body.replaceChildren();
    const tagElement = elements.detailTag;

    if (!state.selectedId) {
      tagElement.textContent = '';
      tagElement.className = 'tag is-mono';
      body.append(empty(t('act.select')));
      return;
    }
    const job = state.detail;
    const hasJob = !!(job && job.id === state.selectedId);
    if (state.detailLoading && !hasJob) {
      tagElement.textContent = '';
      tagElement.className = 'tag is-mono';
      body.append(empty(t('act.loading')));
      return;
    }
    if (state.detailError && !hasJob) {
      tagElement.textContent = '';
      tagElement.className = 'tag is-mono';
      body.append(empty(state.detailError));
      return;
    }
    if (!hasJob) {
      tagElement.textContent = '';
      tagElement.className = 'tag is-mono';
      body.append(empty(t('act.select')));
      return;
    }

    const problem = isProblem(job);
    const running = job.state === 'running' || job.state === 'queued';
    const fresh = state.detailFresh && state.activityFresh;
    const labelState = job.outcome_code || jobStateLabel(job.state);
    tagElement.textContent = fresh ? labelState : t('health.lastKnown', {state: labelState});
    tagElement.className = 'tag is-mono' + (fresh ? (problem ? ' is-bad' : (running ? ' is-live' : '')) : '');

    const execution = job.execution;
    const head = document.createElement('div');
    head.className = 'detail-head';
    const command = document.createElement('h3');
    command.textContent = execution?.command || t('act.noCommand');
    const meta = document.createElement('div');
    meta.className = 'detail-meta';
    meta.append(metaItem(t('act.state'), jobStateLabel(job.state)));
    meta.append(metaItem(t('act.kind'), job.kind));
    if (job.outcome_code) meta.append(metaItem(t('act.outcome'), job.outcome_code));
    meta.append(metaItem(t('act.created'), formatTime(job.created_at)));
    if (job.started_at) meta.append(metaItem(t('act.started'), formatTime(job.started_at)));
    if (job.finished_at) meta.append(metaItem(t('act.finished'), formatTime(job.finished_at)));
    if (job.started_at) {
      meta.append(metaItem(t('act.duration'), formatDuration(job.started_at, job.finished_at || (fresh ? null : state.detailAt))));
    }
    if (execution?.cwd) meta.append(metaItem(t('act.cwd'), execution.cwd));
    if (Number.isInteger(execution?.exit_code)) meta.append(metaItem(t('act.exit'), String(execution.exit_code)));
    head.append(meta, selectableField(t('act.id'), job.id));
    if (job.capture_withheld_reason === 'credential_unavailable') head.append(hint(t('act.credentialUnavailable')));
    // Never expose a job's opaque payload, scope fingerprint or raw outcome.
    // The owner-scoped native projection is the only source of displayable text.
    if (!execution) {
      if (!fresh) head.append(hint(t('act.staleDetail')));
      head.append(hint(t('act.noDetail')));
      body.append(head);
      return;
    }
    const copy = (field, name, value) => {
      const button = document.createElement('button');
      button.type = 'button'; button.className = 'btn';
      button.textContent = t(name);
      const revision = job.copy_revision;
      const allowed = !job.capture_withheld_reason && typeof revision === 'string' && revision.length > 0 && typeof value === 'string'
        && value.length > 0 && value.length <= 4096 && new TextEncoder().encode(value).length <= 4096
        && value !== '[redacted]' && (field === 'command' ? !job.command_truncated
          : execution.output_source === 'recorded_summary' && execution.output_truncated !== true);
      const current = () => allowed && canEdit() && state.detailFresh && state.activityFresh
        && state.selectedId === job.id && state.detail?.copy_revision === revision;
      button.disabled = !fresh || !current();
      button.addEventListener('click', async () => {
        if (button.disabled || !button.isConnected || !current()) return;
        button.disabled = true;
        try {
          if (await invoke('activity_copy', { id: job.id, field, revision }) !== true) throw new Error();
          toast(t('ui.copied'));
        } catch (_) {
          toast(t('ui.copyFailed'));
          // The native report revision may have expired. Refresh the view, not
          // the clipboard operation: another deliberate Copy remains necessary.
          if (current() && !state.detailLoading) void loadDetail(job.id);
        } finally { button.disabled = !current(); }
      });
      return button;
    };
    const commandLabel = document.createElement('h4');
    commandLabel.textContent = t('act.command');
    head.append(commandLabel, command, copy('command','act.copyCommand',execution.command));
    if (!fresh) head.append(hint(t('act.staleDetail')));
    if (execution.command_truncated || job.command_truncated) {
      const note = document.createElement('p');
      note.className = 'detail-note';
      note.textContent = t('act.commandTruncated');
      head.append(note);
    }
    const label = document.createElement('div');
    label.className = 'detail-label';
    label.textContent = t(execution.output_source === 'recorded_summary' ? 'act.captureRecorded'
      : execution.output_source === 'live_pty' ? 'act.captureLive' : 'act.output');
    head.append(label);
    body.append(head);

    const output = document.createElement('pre');
    output.className = 'detail-out';
    const text = execution.output_source !== 'unavailable' ? execution.combined_output : null;
    output.textContent = text || t('act.noOutput');
    body.append(output);
    if (execution.output_truncated) body.append(hint(t('act.outputTruncated')));
    if (text) body.append(copy('combined_output','act.copyOutput',text));
    output.scrollTop = previousScroll;
    if (keepIdFocus) {
      const id = body.querySelector('input[readonly]');
      id?.focus({ preventScroll: true });
      id?.setSelectionRange(...selection);
    }
  }

  function renderActivity() {
    const listKey = lang + '|' + JSON.stringify([state.activity, state.activityError, state.activityFresh,state.filter,state.receipts?.revision,canReadOwner(),state.core,state.coreError,state.coreFresh]);
    const timeline = elements.runningList.closest('[data-panel="activity"]');
    const scroll = timeline.scrollTop;
    if (changed('activityLists', listKey)) renderActivityLists();
    updateJobSelection();
    for (const elapsed of elements.runningList.querySelectorAll('[data-started-at]')) {
      if (state.activityFresh) setText(elapsed, formatDuration(Number(elapsed.dataset.startedAt), null));
    }
    const detailKey = lang + '|' + JSON.stringify([
      state.selectedId, state.detail, state.detailError, state.detailFresh, state.activityFresh, state.detail?.id !== state.selectedId && state.detailLoading,
    ]);
    if (changed('activityDetail', detailKey)) renderActivityDetail();
    if (timeline.scrollTop !== scroll) timeline.scrollTop = scroll;
  }

  function renderToolsView() {
    const surface = pickSurface(state.tools, state.surface);
    for (const button of elements.surfaceButtons) {
      const selected = button.dataset.surface === state.surface;
      button.classList.toggle('is-sel', selected);
      button.setAttribute('aria-pressed', selected ? 'true' : 'false');
    }
    const canonical = { core:'ComGu Core', desktop:'ComGu Desktop', gemini:'ComGu Gemini' };
    setText(elements.serverName, surface ? canonical[state.surface] : t('tl.notReported'));
    elements.serverName.title = surface?.server_name || '';
    elements.toolsList.replaceChildren();
    elements.capsList.replaceChildren();
    if (!surface) {
      setText(elements.toolsCount, '—');
      setText(elements.capsCount, '—');
      elements.toolsList.append(empty(state.toolsError || t('tl.notReported')));
      elements.capsList.append(empty(t('tl.notReported')));
      return;
    }
    if (state.surface === 'gemini') elements.toolsList.append(hint(geminiDescription()), hint(geminiDesktopStatus()));
    const tools = Array.isArray(surface.tools) ? surface.tools : [];
    const desktopRights = state.surface === 'gemini' ? geminiDesktopRights() : null;
    const fresh = state.coreFresh && state.toolsFresh;
    const isLive = tool => tool.live === true && (!desktopRights || (tool.name === 'observe'
      ? desktopRights.includes('screen') : tool.name === 'computer'
        ? desktopRights.some(right => right !== 'screen') : true));
    let live = 0;
    for (const tool of tools) {
      if (isLive(tool)) live += 1;
    }
    setText(elements.toolsCount, fresh ? t('tl.count', { live, disabled: tools.length - live }) : t('health.lastKnown', { state: t('tl.count', { live, disabled: tools.length - live }) }));
    if (!fresh) elements.toolsList.append(hint(t('st.lastKnown')));
    if (!tools.length) {
      elements.toolsList.append(empty(t('tl.empty')));
    } else {
      for (const tool of tools) {
        const row = document.createElement('div');
        row.className = 'tool-row';
        row.setAttribute('role', 'listitem');
        const name = document.createElement('span');
        name.className = 'tool-name';
        name.textContent = tool.name;
        const side = document.createElement('span');
        side.className = 'tool-side';
        side.append(tag(fresh ? (isLive(tool) ? t('tl.live') : t('tl.disabled')) : t('health.lastKnown', { state: tool.live ? t('tl.live') : t('tl.disabled') }), fresh ? (isLive(tool) ? 'is-live' : 'is-bad') : ''));
        row.append(name, side);
        elements.toolsList.append(row);
      }
    }
    const caps = surface.capabilities || {};
    const grantLive = grant => desktopRights && ['screen','control','clipboard_read','clipboard_write'].includes(grant)
      ? desktopRights.includes(grant) : caps[grant] === true;
    let granted = 0;
    for (const grant of grantNames) {
      if (grantLive(grant)) granted += 1;
    }
    setText(elements.capsCount, fresh ? t('tl.capsCount', { on: granted, total: grantNames.length }) : t('health.lastKnown', {state: t('tl.capsCount', {on: granted, total: grantNames.length})}));
    const chips = document.createElement('div');
    chips.className = 'chips';
    const selectedSurface = state.surface;
    for (const grant of grantNames) {
      const on = grantLive(grant);
      const chip = editButton(grant, () => {
        const current = pickSurface(state.tools, selectedSurface)?.capabilities;
        if (state.surface !== selectedSurface || selectedSurface === 'gemini' || !current
            || !canSetPermission(!on) || (current[grant] === true) !== on) return;
        return saveSetting(() => invoke('set_permission', { name: grant, enabled: !on }));
      });
      chip.className = 'tag is-mono' + (on && fresh ? ' is-live' : '');
      chip.dataset.focus = 'tool-' + grant;
      chip.setAttribute('aria-pressed', String(on));
      chip.disabled = selectedSurface === 'gemini' || !canSetPermission(!on);
      chip.title = t(state.settings?.read_only && selectedSurface !== 'gemini' && (!on || canSetPermission(false))
        ? on ? 'tl.revokeReadOnly' : 'tl.enableBlocked'
        : on ? 'tl.granted' : 'tl.notGranted');
      chips.append(chip);
    }
    elements.capsList.append(chips);
  }

  function renderTools() {
    const key = lang + '|' + JSON.stringify([state.tools, state.toolsError, state.toolsFresh, state.coreFresh, state.surface, state.editor, state.editorFresh, state.editorStatus, state.stopping, state.core?.owned, state.settings?.read_only, geminiDesktopStatus()]);
    if (!changed('tools', key)) return;
    renderToolsView();
  }

  function desktopPreferencesPane() {
    const panel = document.createElement('section');
    panel.className = 'desktop-preferences';
    const title = document.createElement('h3');
    title.textContent = t('prefs.title');
    panel.append(title, hint(t('prefs.note')));
    const prefs = state.desktopPrefs;
    if (!prefs) {
      panel.append(hint(t(state.desktopPrefsError ? 'prefs.unavailable' : 'prefs.loading')));
      return panel;
    }
    for (const [name, available, enabled, key] of [
      ['autostart', prefs.autostart_available, prefs.autostart_enabled, 'prefs.autostart'],
      ['close_to_tray', prefs.tray_available, prefs.close_to_tray, 'prefs.tray'],
      ['update_check_on_startup', prefs.update_check_available, prefs.update_check_on_startup, 'classic.startupUpdates'],
    ]) {
      const row = document.createElement('div');
      row.className = 'perm';
      const label = document.createElement('span');
      label.className = 'perm-main';
      const text = document.createElement('span');
      text.className = 'perm-name';
      text.textContent = t(key);
      label.append(text);
      const retainedTray = name === 'close_to_tray' && enabled === true && available !== true;
      if (available !== true) label.append(hint(t(retainedTray ? 'prefs.trayRetained' : 'prefs.unavailable')));
      if (name === 'autostart' && available === true && enabled === true) label.append(hint(t('prefs.loginRegistered')));
      const toggle = document.createElement('button');
      toggle.type = 'button';
      toggle.dataset.focus = 'desktop-preference-' + name;
      toggle.className = 'switch' + (enabled === true && (available === true || retainedTray) ? ' is-on' : '');
      toggle.setAttribute('role', 'switch');
      toggle.setAttribute('aria-label', t(key));
      toggle.setAttribute('aria-checked', String(enabled === true && (available === true || retainedTray)));
      toggle.disabled = (available !== true && !retainedTray) || typeof enabled !== 'boolean' || state.desktopPrefsBusy || busy.desktopPrefs || state.desktopPrefsError;
      toggle.addEventListener('click', async () => {
        if (state.desktopPrefs !== prefs || toggle.disabled || state.desktopPrefsBusy) return;
        state.desktopPrefsBusy = true;
        render();
        try {
          state.desktopPrefs = await invoke('set_desktop_preference', { name, enabled: !enabled });
          state.desktopPrefsError = false;
          toast(t('prefs.saved'));
        } catch (_) {
          state.desktopPrefsError = true;
          toast(t('prefs.failed'));
        } finally {
          state.desktopPrefsBusy = false;
          await refreshDesktopPreferences();
          render();
        }
      });
      row.append(label, toggle);
      panel.append(row);
    }
    const quit = document.createElement('button');
    quit.type = 'button';
    quit.className = 'btn btn-solid';
    quit.textContent = t('prefs.quit');
    quit.dataset.focus = 'desktop-quit';
    quit.disabled = state.desktopPrefsBusy;
    quit.addEventListener('click', async () => {
      if (state.desktopPrefsBusy || !window.confirm(t('prefs.note'))) return;
      state.desktopPrefsBusy = true;
      render();
      try { await invoke('desktop_quit'); }
      catch (_) { state.desktopPrefsBusy = false; toast(t('prefs.failed')); render(); }
    });
    panel.append(quit);
    return panel;
  }

  async function refreshDesktopPreferences() {
    if (busy.desktopPrefs || state.desktopPrefsBusy) return;
    busy.desktopPrefs = true;
    try {
      const prefs = await invoke('desktop_preferences');
      state.desktopPrefs = prefs && typeof prefs.autostart_available === 'boolean'
        && typeof prefs.tray_available === 'boolean' ? prefs : null;
      state.desktopPrefsError = !state.desktopPrefs;
    } catch (_) {
      state.desktopPrefsError = true;
      state.desktopPrefs = null;
    } finally {
      busy.desktopPrefs = false;
      render();
    }
  }

  function renderStatusView() {
    const core = state.core;
    elements.coreBody.replaceChildren();
    if (!core) {
      elements.coreTag.textContent = state.coreError ? t('core.unavailable') : t('st.checking');
      elements.coreTag.className = 'tag' + (state.coreError ? ' is-bad' : '');
      elements.coreBody.append(empty(state.coreError || t('st.checking')));
    } else {
      const running = core.core === 'running';
      elements.coreTag.textContent = state.coreFresh ? coreStateLabel(core.core) : t('health.lastKnown', { state: coreStateLabel(core.core) });
      elements.coreTag.className = 'tag ' + (state.coreFresh ? (running ? 'is-live' : 'is-bad') : '');
      const pad = document.createElement('div');
      pad.className = 'pad';
      const stateLine = document.createElement('div');
      stateLine.className = 'state-line';
      const dot = document.createElement('span');
      dot.className = 'dot ' + (state.coreFresh ? (running ? 'is-on' : 'is-off') : '');
      stateLine.append(dot, document.createTextNode(state.coreFresh ? coreStateLabel(core.core) : t('st.lastKnown')));
      const muted = document.createElement('span');
      muted.className = 'muted';
      muted.textContent = core.message || '';
      stateLine.append(muted);
      pad.append(stateLine);
      const kv = document.createElement('div');
      kv.className = 'kv';
      kv.append(kvRow(t('st.coreVersion'), core.core_version || t('st.notReported')));
      kv.append(kvRow(t('st.desktopVersion'), core.version || t('st.notReported')));
      kv.append(kvRow(t('st.lease'), core.lease || t('st.notReported')));
      kv.append(kvRow(t('st.storage'), core.storage || t('st.notReported')));
      kv.append(kvRow(t('st.admission'), core.admitted ? t('st.admitted') : t('st.notAdmitted')));
      kv.append(kvRow(t('st.profile'), core.profile || t('st.notSet')));
      kv.append(kvRow(t('st.platform'), core.platform || t('st.notReported')));
      pad.append(kv);
      const actions = document.createElement('div');
      actions.className = 'row-actions';
      // The stable Start/Stop control lives beside the Core status, not on the OpenAI header.
      if (running && core.owned) {
        const restart = document.createElement('button');
        restart.type = 'button';
        restart.className = 'btn';
        restart.textContent = t('st.restart');
        restart.disabled = !canChangeCore();
        restart.addEventListener('click', () => changeCore('restart'));
        actions.append(restart);
      }
      pad.append(actions);
      const result = document.createElement('p');
      result.id = 'status-action-result';
      result.className = 'info-note' + (state.actionError ? ' is-bad' : '');
      result.textContent = state.actionError || state.actionMessage || '';
      pad.append(result);
      const note = document.createElement('p');
      note.id = 'status-start-note';
      note.className = 'info-note';
      note.textContent = t('st.startNote');
      pad.append(note);
      elements.coreBody.append(pad);
    }

    const settings = state.settings;
    elements.settingsBody.replaceChildren();
    if (!settings) {
      elements.settingsTag.textContent = state.settingsError ? t('st.notReported') : t('st.checking');
      elements.settingsTag.className = 'tag' + (state.settingsError ? ' is-bad' : '');
      elements.settingsBody.append(
        empty(state.settingsError || t('st.settingsWaiting')),
      );
    } else {
      elements.settingsTag.textContent = t(state.editorStatus === 'Stale' || !state.coreFresh ? 'st.checking' : 'st.settingsReported');
      elements.settingsTag.className = state.editorStatus === 'Stale' || !state.coreFresh ? 'tag' : 'tag is-live';
      const pad = document.createElement('div');
      pad.className = 'pad';
      const kv = document.createElement('div');
      kv.className = 'kv';
      kv.append(kvRow(t('st.readOnly'), settings.read_only ? t('st.on') : t('st.off')));
      kv.append(kvRow(t('st.desktopBackend'), settings.desktop_backend ? t('st.wired') : t('st.notWired')));
      kv.append(kvRow(t('st.maxJobs'), String(settings.max_concurrent_jobs)));
      kv.append(kvRow(t('st.execSessions'), String(settings.exec_max_sessions)));
      kv.append(kvRow(t('st.execOutput'), t('st.bytes', { n: settings.exec_output_limit })));
      kv.append(kvRow(t('st.logLimit'), t('st.bytes', { n: settings.log_limit_bytes })));
      kv.append(kvRow(t('st.profile'), settings.profile));
      kv.append(kvRow(t('st.admission'), settings.admission));
      kv.append(kvRow(t('st.lease'), settings.lease));
      kv.append(kvRow(t('st.connections'), connectionFlagsText(settings.connections)));
      pad.append(kv);
      if (state.editorStatus) pad.append(hint(t('edit.owner' + state.editorStatus)));
      elements.settingsBody.append(pad);
    }
    elements.settingsBody.append(desktopPreferencesPane());
  }

  function renderStatus() {
    const key = lang + '|' + JSON.stringify([
      state.core, state.coreError, state.coreFresh,
      state.settings, state.settingsError, state.editor, state.editorFresh, state.editorStatus, state.stopping,
      state.stopping, state.actionMessage, state.actionError,
      state.desktopPrefs, state.desktopPrefsError, state.desktopPrefsBusy, busy.desktopPrefs,
    ]);
    if (!changed('status', key)) return;
    renderStatusView();
  }

  function updateStateLabel(value) {
    return t('up.state.' + value);
  }

  function updateProgressText(update) {
    const done = typeof update.downloaded_bytes === 'number' && Number.isFinite(update.downloaded_bytes)
      ? update.downloaded_bytes
      : 0;
    const total = typeof update.total_bytes === 'number' && Number.isFinite(update.total_bytes)
      && update.total_bytes > 0
      ? update.total_bytes
      : null;
    if (total) {
      const percent = Math.max(0, Math.min(100, Math.floor((done / total) * 100)));
      return done + ' / ' + total + ' B (' + percent + '%)';
    }
    return done + ' B';
  }

  function renderUpdateView() {
    const update = state.update;
    let displayState = update ? update.state : null;
    if (state.updateAction === 'check') displayState = 'checking';
    else if (state.updateAction === 'install') displayState = 'installing';
    if (state.updateError && !state.updateAction) displayState = 'error';

    const tagElement = elements.updateTag;
    if (displayState) {
      tagElement.textContent = updateStateLabel(displayState);
      tagElement.className = 'tag'
        + (displayState === 'error' ? ' is-bad' : '')
        + (displayState === 'up_to_date' || displayState === 'available'
          || displayState === 'installed' ? ' is-live' : '');
    } else {
      tagElement.textContent = '—';
      tagElement.className = 'tag';
    }

    elements.updateBody.replaceChildren();
    const pad = document.createElement('div');
    pad.className = 'pad';

    const kv = document.createElement('div');
    kv.className = 'kv';
    kv.append(kvRow(
      t('up.current'),
      update && update.current_version ? update.current_version : t('st.notReported'),
    ));
    kv.append(kvRow(
      t('up.latest'),
      update && update.latest_version ? update.latest_version : t('st.notReported'),
    ));
    if (update && update.asset_name) {
      kv.append(kvRow(t('up.asset'), update.asset_name));
    }
    const busyState = displayState === 'downloading' || displayState === 'installing';
    const downloaded = update && typeof update.downloaded_bytes === 'number'
      ? update.downloaded_bytes
      : 0;
    if (busyState || downloaded > 0) {
      kv.append(kvRow(t('up.progress'), updateProgressText(update || {})));
    }
    pad.append(kv);

    const message = state.updateError || (update && update.message ? update.message : '');
    if (message) {
      const note = document.createElement('p');
      note.className = 'info-note' + (displayState === 'error' ? ' is-bad' : '');
      note.textContent = message;
      pad.append(note);
    }
    if (update && update.state === 'installed' && update.restart_required) {
      const restart = document.createElement('p');
      restart.className = 'info-note';
      restart.textContent = t('up.restart');
      pad.append(restart);
    }

    const actions = document.createElement('div');
    actions.className = 'row-actions';
    const check = document.createElement('button');
    check.type = 'button';
    check.className = 'btn btn-solid';
    check.disabled = busy.updateAction || displayState === 'checking'
      || displayState === 'downloading' || displayState === 'installing';
    check.textContent = displayState === 'checking' ? t('up.state.checking') : t('up.check');
    check.addEventListener('click', () => { updateCheck(); });
    actions.append(check);
    if (displayState === 'available') {
      const install = document.createElement('button');
      install.type = 'button';
      install.className = 'btn btn-solid';
      install.disabled = busy.updateAction;
      install.textContent = t('up.install');
      install.addEventListener('click', () => { updateInstall(); });
      actions.append(install);
    }
    pad.append(actions);

    const note = document.createElement('p');
    note.className = 'info-note';
    note.textContent = t('up.note');
    pad.append(note);

    elements.updateBody.append(pad);
  }

  function renderUpdate() {
    const key = lang + '|' + JSON.stringify([
      state.update, state.updateError, state.updateAction,
    ]);
    if (!changed('update', key)) return;
    renderUpdateView();
  }

  function renderBanners() {
    setBanner(elements.homeError, [
      state.coreError, state.toolsError, state.settingsError,
      state.connectionsError, state.activityError,
    ]);
    setBanner(elements.connectionsError, [
      state.connectionsError, state.coreError, state.settingsError, state.toolsError,
    ]);
    setBanner(elements.activityError, [state.activityError]);
    setBanner(elements.statusError, [state.coreError, state.settingsError]);
  }

  function render() {
    renderHeader();
    renderHome();
    renderConnections();
    renderActivity();
    renderTools();
    renderStatus();
    renderUpdate();
    renderBanners();
  }

  function markActivityStale() {
    state.activityFresh = false;
    state.receipts=state.health=state.checks=null;
    state.detailFresh = false;
    // Pending old-profile/job details must never revive current-looking
    // status after the owner is busy, stopped or taking a lifecycle action.
    detailRequest += 1;
    state.detailLoading = false;
  }

  function invalidateOwnerReads(clear) {
    actionEpoch += 1;
    markActivityStale();
    state.editorFresh = false;
    state.toolsFresh = state.connectionsFresh = false;
    if (clear) {
      state.editor = state.settings = state.tools = state.connections = null;
      state.editorStatus = null;
    } else if (state.editor) state.editorStatus = 'Stale';
  }

  const coreReadEpoch = () => actionEpoch;
  const ownerReadEpoch = () => actionEpoch + ':' + ownerEpoch;

  // The owner pipe handles one projection request at a time. Serialize
  // distinct read kinds too, and keep at most one coalesced request per kind.
  // This queue never repeats or retries any mutation command.
  function serializedProjection(read) {
    const result = projectionTail.then(read);
    projectionTail = result.catch(() => {});
    return result;
  }

  // At most one transport read of each kind at a time. Multiple poll/navigation
  // requests share the in-flight result; a mutation or owner transition cannot
  // restore state from an earlier epoch. A new epoch waits for the prior read
  // to settle before asking again, instead of spawning overlapping requests.
  async function coalescedRead(kind, generation, read, reconcileLifecycle = false) {
    if (busy[kind]) {
      const pending = busy[kind];
      const result = await pending.promise;
      if (pending.epoch === generation()) return result;
      if (state.stopping && !reconcileLifecycle) return false;
      return coalescedRead(kind, generation, read, reconcileLifecycle);
    }
    if (state.stopping && !reconcileLifecycle) return false;
    const pending = { epoch: generation(), promise: null };
    busy[kind] = pending;
    pending.promise = (async () => {
      try { return await serializedProjection(() => {
        if (pending.epoch !== generation() || (state.stopping && !reconcileLifecycle)) return false;
        return read(pending.epoch);
      }); }
      finally { if (busy[kind] === pending) busy[kind] = false; }
    })();
    return pending.promise;
  }

  function refreshCore(reconcileLifecycle = false) {
    return coalescedRead('core', coreReadEpoch, async epoch => {
      let data = null, failure = null;
      try { data = await invoke('core_status'); }
      catch (error) { failure = typeof error === 'string' ? error : t('st.coreUnavailable'); }
      if (epoch !== coreReadEpoch()) return false;
      const prior = state.core;
      // A failed transport read or an explicitly busy same-profile owner
      // cannot prove a stop. Keep only last-known data, never current rights.
      const transient = failure || (data?.core === 'busy' && (!prior || data.profile === prior.profile));
      if (transient) {
        if (!prior && data) state.core = data;
        if (state.coreFresh) ownerEpoch += 1;
        state.coreFresh = false;
        state.editorFresh = state.toolsFresh = state.connectionsFresh = false;
        markActivityStale();
        state.editorStatus = state.editor ? 'Stale' : null;
        state.coreError = failure || t('core.busy');
        render();
        return false;
      }
      if (prior?.profile !== data?.profile || prior?.core !== data?.core || prior?.owned !== data?.owned || prior?.owner_busy !== data?.owner_busy) {
        ownerEpoch += 1;
        state.editorFresh = state.toolsFresh = state.connectionsFresh = false;
        const sameProfile = data?.profile && prior?.profile === data.profile;
        if (!sameProfile || data?.core !== 'running' || (!data?.owned && prior?.owned)) markActivityStale();
        if (!sameProfile) {
          state.activity = state.detail = null;
          state.activityAt = state.detailAt = 0;
          state.activityError = state.detailError = null;
          state.detailState = null;
          state.selectedId = null;
          state.detailLoading = false;
        }
        if (!sameProfile || data?.core !== 'running' || (!data?.owned && !data?.owner_busy)) {
          if (sameProfile && data?.owner_busy) {
            state.editorStatus = state.editor ? 'Stale' : null;
          } else {
            state.editor = null;
            state.editorStatus = null;
            if (!sameProfile || data?.core !== 'running') state.settings = state.tools = state.connections = null;
          }
        } else if (state.editor) state.editorStatus = 'Stale';
      }
      state.core = data;
      state.coreFresh = !!data && data.core !== 'busy';
      state.coreError = failure;
      if (!failure) state.lastStatusAt = Date.now();
      render();
      return !failure;
    }, reconcileLifecycle);
  }

  // A native settings or lifecycle command can have stopped/restarted the
  // Core even when its response is an error. Retain the action lock through
  // actual same-epoch status reconciliation; unrelated renders may occur
  // while that read is pending. On failure no cached owner state may enable
  // either power or settings controls. A later successful poll can recover.
  async function reconcileOwnerAction() {
    let fresh = false;
    try { fresh = await refreshCore(true); }
    catch (_) { /* A failed status read is not permission to repeat an action. */ }
    if (!fresh) {
      invalidateOwnerReads(true);
      state.core = null;
      state.coreFresh = false;
      state.coreError ||= t('st.coreUnavailable');
    }
    state.stopping = false;
    render();
    return fresh;
  }

  function refreshTools() {
    return coalescedRead('tools', ownerReadEpoch, async epoch => {
      let data = null, failure = null;
      try { data = await invoke('tools_state'); }
      catch (error) { failure = typeof error === 'string' ? error : t('st.stateUnavailable'); }
      if (epoch !== ownerReadEpoch()) return false;
      if (!failure) state.tools = data;
      state.toolsFresh = !failure && state.coreFresh;
      state.toolsError = failure;
      render();
      return !failure;
    });
  }

  function refreshConnections() {
    return coalescedRead('connections', ownerReadEpoch, async epoch => {
      let data = null, failure = null;
      try { data = await invoke('connections_state'); }
      catch (error) { failure = typeof error === 'string' ? error : t('st.stateUnavailable'); }
      if (epoch !== ownerReadEpoch()) return false;
      if (!failure) state.connections = data;
      state.connectionsFresh = !failure && state.coreFresh;
      state.connectionsError = failure;
      render();
      return !failure;
    });
  }

  function refreshSettings() {
    return coalescedRead('settings', ownerReadEpoch, async epoch => {
      const priorProfile = state.settings?.profile;
      let summary;
      try { summary = await invoke('settings_summary'); }
      catch (error) {
        if (epoch !== ownerReadEpoch()) return false;
        state.editorFresh = false;
        if ((state.core?.owned || state.core?.owner_busy) && state.editor && priorProfile === state.core.profile) {
          state.editorStatus = 'Stale';
          state.settingsError = typeof error === 'string' ? error : t('st.settingsUnavailable');
        } else {
          state.settings = state.editor = null;
          state.editorStatus = null;
          state.settingsError = typeof error === 'string' ? error : t('st.settingsUnavailable');
        }
        render();
        return false;
      }
      if (epoch !== ownerReadEpoch()) return false;
      const sameProfile = summary?.profile && summary.profile === priorProfile;
      state.settings = summary;
      state.settingsError = null;
      if (!sameProfile) state.editor = null;
      if (!state.core?.owned) {
        // An explicit native busy indication is not ownership loss; retain only
        // same-profile previously reported data and never permit mutation.
        if (!state.core?.owner_busy) state.editor = null;
        state.editorFresh = false;
        state.editorStatus = state.editor ? 'Stale' : null;
        render();
        return !state.core?.owner_busy;
      }
      try {
        const editor = await invoke('folder_list');
        if (epoch !== ownerReadEpoch()) return false;
        state.editor = editor;
        state.editorFresh = state.coreFresh && !state.core?.owner_busy;
        state.editorStatus = state.editorFresh ? null : 'Stale';
      } catch (error) {
        if (epoch !== ownerReadEpoch()) return false;
        const transient = error === 'Local Core required.' || error === 'Core is busy.';
        if (!transient || !sameProfile) state.editor = null;
        state.editorFresh = false;
        state.editorStatus = state.editor ? 'Stale' : 'Unavailable';
        render();
        return false;
      }
      render();
      return true;
    });
  }

  function scheduleUpdatePoll() {
    if (updatePollTimer) {
      window.clearTimeout(updatePollTimer);
      updatePollTimer = null;
    }
    if (state.update && (state.update.state === 'downloading' || state.update.state === 'installing')) {
      updatePollTimer = window.setTimeout(() => {
        updatePollTimer = null;
        refreshUpdateStatus();
      }, 500);
    }
  }

  async function refreshUpdateStatus() {
    if (busy.update) return;
    busy.update = true;
    try {
      const data = await invoke('update_status');
      state.update = data;
      state.updateError = null;
    } catch (error) {
      state.update = null;
      state.updateError = typeof error === 'string' ? error : t('up.unavailable');
    } finally {
      busy.update = false;
    }
    render();
    scheduleUpdatePoll();
  }

  async function updateCheck() {
    if (busy.updateAction) return;
    busy.updateAction = true;
    state.updateAction = 'check';
    state.updateError = null;
    render();
    try {
      const data = await invoke('update_check');
      state.update = data;
      state.updateError = null;
    } catch (error) {
      state.updateError = typeof error === 'string' ? error : t('up.checkFailed');
    } finally {
      busy.updateAction = false;
      state.updateAction = null;
    }
    render();
    scheduleUpdatePoll();
  }

  async function updateInstall() {
    if (busy.updateAction) return;
    if (!state.update || state.update.state !== 'available') return;
    busy.updateAction = true;
    state.updateAction = 'install';
    state.updateError = null;
    render();
    try {
      const data = await invoke('update_install');
      state.update = data;
      state.updateError = null;
    } catch (error) {
      state.updateError = typeof error === 'string' ? error : t('up.installFailed');
    } finally {
      busy.updateAction = false;
      state.updateAction = null;
    }
    render();
    scheduleUpdatePoll();
  }

  function findJob(id) {
    if (!state.activity) return null;
    const all = (state.activity.running || []).concat(state.activity.history || []);
    for (const job of all) {
      if (job.id === id) return job;
    }
    return null;
  }

  async function loadDetail(id) {
    if (!state.activityFresh || !state.coreFresh || !coreRunning() || state.stopping) {
      state.detailError = t('act.staleDetail');
      render();
      return;
    }
    const epoch = ownerReadEpoch();
    const request = ++detailRequest;
    state.detailLoading = true;
    state.detailError = null;
    render();
    try {
      const job = await serializedProjection(() => request === detailRequest && epoch === ownerReadEpoch() && state.activityFresh && state.coreFresh && !state.stopping ? invoke('activity_detail', { id }) : null);
      if (request !== detailRequest || epoch !== ownerReadEpoch() || !job) return;
      state.detail = job;
      state.detailFresh = true;
      state.detailState = job.state;
      state.detailAt = Date.now();
      state.detailLoading = false;
      state.detailError = null;
    } catch (error) {
      if (request !== detailRequest || epoch !== ownerReadEpoch()) return;
      state.detailFresh = false;
      state.detailLoading = false;
      state.detailError = typeof error === 'string' ? error : t('act.detailUnavailable');
    }
    render();
  }

  function selectJob(id) {
    if (!state.activityFresh && state.detail?.id === id) { render(); return; }
    state.selectedId = id;
    state.detailFresh = false;
    state.detail = null;
    state.detailError = null;
    state.detailState = null;
    state.detailLoading = false;
    loadDetail(id);
  }

  function closeJob() {
    // A pending read from a collapsed or replaced row must not resurrect it.
    ++detailRequest;
    state.selectedId = state.detail = state.detailError = state.detailState = null;
    state.detailFresh = state.detailLoading = false;
    render();
  }

  async function refreshActivity() {
    if (busy.activity) return;
    busy.activity = true;
    const epoch = ownerReadEpoch();
    try {
      const data = await serializedProjection(() => !state.stopping && epoch === ownerReadEpoch() ? invoke('activity_list') : null);
      if (!data || epoch !== ownerReadEpoch()) return;
      state.activity = data;
      state.activityFresh = state.coreFresh && coreRunning();
      state.activityAt = Date.now();
      state.activityError = null;
      if (state.selectedId && !findJob(state.selectedId)) closeJob();
    } catch (error) {
      if (epoch !== ownerReadEpoch()) return;
      markActivityStale();
      state.activityError = typeof error === 'string' ? error : t('act.unavailable');
    } finally {
      busy.activity = false;
    }
    render();
    if (state.activityFresh && state.selectedId && !state.detailLoading) {
      const job = findJob(state.selectedId);
      if (job) {
        const running = job.state === 'running' || job.state === 'queued';
        const stale = !state.detailFresh || job.state !== state.detailState;
        const tick = running && Date.now() - state.detailAt >= 2000;
        if (stale || tick) loadDetail(state.selectedId);
      }
    }
  }

  function refreshOwnerReport(command,field){
    return coalescedRead(command,ownerReadEpoch,async epoch=>{
      if(!canReadOwner()){state[field]=null;return false;}
      let data=null;
      try{data=await invoke(command);}catch(_){/* unverified, not a synthetic success */}
      if(epoch!==ownerReadEpoch()||!canReadOwner()) return false;
      state[field]=data;render();return data!=null;
    });
  }
  async function runChecks(){
    if(state.checksBusy||!canReadOwner())return;
    const epoch=ownerReadEpoch();state.checksBusy=true;render();
    try{const result=await serializedProjection(()=>epoch===ownerReadEpoch()&&canReadOwner()?invoke('owner_run_checks'):null);
      if(result && epoch===ownerReadEpoch()&&canReadOwner())state.checks=result;
    }catch(_){toast(t('classic.checksFailed'));}
    finally{state.checksBusy=false;render();}
  }
  async function copyActivity(format,filter){
    if(!canReadOwner()||!state.receipts?.revision||!sessionEvents(filter).length)return;
    const {revision}=state.receipts;
    try{const ok=await invoke('owner_activity_copy',{format,filter,revision});toast(t(ok===true?'ui.copied':'ui.copyFailed'));}
    catch(_){toast(t('ui.copyFailed'));void refreshOwnerReport('owner_activity_snapshot','receipts');}
  }

  function canChangeCore() {
    // Native can_start includes the no_profile state after a canceled setup.
    // A fresh native owner response, not a renderer status-name heuristic,
    // determines whether another deliberate Start is available.
    return !!(state.coreFresh && state.core && !state.core.owner_busy && !state.stopping && (coreRunning() ? state.core.owned : state.core.can_start));
  }

  function powerButton() {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'btn btn-solid';
    button.disabled = !canChangeCore();
    button.textContent = t(state.stopping ? 'st.busy' : coreRunning() ? 'header.stop' : 'header.start');
    button.addEventListener('click', toggleCore);
    return button;
  }

  function toggleCore() {
    return changeCore(coreRunning() ? 'stop' : 'start');
  }

  async function changeCore(action) {
    if (!canChangeCore()) return;
    state.stopping = true;
    invalidateOwnerReads(true);
    state.actionError = null;
    state.actionMessage = t('st.busy');
    render();
    try {
      if (action === 'stop') await invoke('core_stop');
      else if (action === 'restart') await invoke('core_restart');
      else await invoke('core_start');
      state.actionMessage = t(action === 'stop' ? 'st.stopped' : 'st.started');
      state.tools = state.connections = state.settings = state.editor = null;
    } catch (error) {
      const message = typeof error === 'string' ? error : t('st.stopFailed');
      state.actionMessage = '';
      state.actionError = message;
      toast(message);
    } finally {
      if (await reconcileOwnerAction()) refreshActive(true);
    }
  }

  function refreshActive(coreAlreadyFresh = false) {
    if (state.stopping) return Promise.resolve(false);
    if (activeCycle) return activeCycle;
    activeCycle = (async () => {
      // Coalesce interval/navigation/visibility into one active cycle. A
      // navigation during a read gets one fresh pass, not a parallel storm.
      let generation;
      do {
        generation = pageGeneration;
        if (!coreAlreadyFresh && !await refreshCore()) break;
        coreAlreadyFresh = false;
        if (state.stopping || !state.coreFresh) break;
        const page = state.page;
        if (!coreRunning()) {
          if (page === 'status') await refreshUpdateStatus();
          continue;
        }
        if (page === 'home' || page === 'connections' || page === 'status') await refreshSettings();
        if (state.stopping || generation !== pageGeneration) continue;
        if (page === 'home' || page === 'connections') await refreshConnections();
        if (state.stopping || generation !== pageGeneration) continue;
        if (page === 'home' || page === 'connections') await refreshTools();
        if (state.stopping || generation !== pageGeneration) continue;
        if (page==='home'||page==='activity') {
          await refreshActivity();
          if(canReadOwner() && generation===pageGeneration) await refreshOwnerReport('owner_activity_snapshot','receipts');
          if(page==='home'&&canReadOwner()&&generation===pageGeneration)await refreshOwnerReport('owner_health_snapshot','health');
        }
        if (page === 'status') await refreshUpdateStatus();
      } while (!state.stopping && generation !== pageGeneration);
      return state.coreFresh;
    })().finally(() => { activeCycle = null; });
    return activeCycle;
  }

  function showPage(page) {
    if (state.page !== page) pageGeneration += 1;
    if (page !== 'connections') {
      clearOpenAiDraft();
      const draft = elements.setupBody.querySelector('details[data-openai-setup]');
      if (draft) {
        draft.querySelector('input[type=password]').value = '';
        draft.open = false;
      }
      const observation = elements.setupBody.querySelector('details[data-tailscale-setup]');
      if (observation) {
        observation.querySelector('form').reset();
        observation.open = false;
      }
      const hosted = elements.setupBody.querySelector('details[data-zrok-hosted-setup]');
      if (hosted) {
        hosted.querySelector('form').reset();
        hosted.open = false;
      }
    }
    state.page = page;
    if (page === 'connections') refreshDesktopPreferences();
    for (const panel of elements.panels) {
      panel.classList.toggle('is-active', panel.dataset.panel === page);
    }
    for (const button of elements.navButtons) {
      const selected = button.dataset.page === page;
      button.classList.toggle('is-sel', selected);
      if (selected) button.setAttribute('aria-current', 'page');
      else button.removeAttribute('aria-current');
    }
    render();
    refreshActive();
  }

  for (const button of elements.navButtons) {
    button.addEventListener('click', () => { showPage(button.dataset.page); });
  }
  for (const button of elements.filterButtons) {
    button.addEventListener('click', () => {
      state.filter = ['device','all','problems'].includes(button.dataset.filter)?button.dataset.filter:'device';
      render();
    });
  }
  for (const button of elements.surfaceButtons) {
    button.addEventListener('click', () => {
      const id = button.dataset.surface;
      if (SURFACES.indexOf(id) >= 0) state.surface = id;
      render();
    });
  }
  let displayLoaded=false, displayBusy=false;
  function applyDisplay(prefs){
    if(!prefs || !['en','th'].includes(prefs.locale)||!['light','dark'].includes(prefs.theme))return false;
    lang=prefs.locale;document.documentElement.dataset.theme=prefs.theme;
    clearRendered();applyLocale();render();return true;
  }
  async function saveDisplay(locale,theme){
    if(!displayLoaded||displayBusy)return;
    displayBusy=true;elements.themeToggle.disabled=elements.localeSelect.disabled=true;
    try{applyDisplay(await invoke('set_desktop_display_preferences',{locale,theme}));}
    catch(_){elements.localeSelect.value=lang;toast(t('edit.failed'));}
    finally{displayBusy=false;elements.themeToggle.disabled=elements.localeSelect.disabled=false;}
  }
  elements.themeToggle.addEventListener('click',()=>saveDisplay(lang,document.documentElement.dataset.theme==='dark'?'light':'dark'));
  elements.localeSelect.addEventListener('change',()=>saveDisplay(elements.localeSelect.value,document.documentElement.dataset.theme));
  const updateDialog=byId('update-panel');
  elements.version.addEventListener('click',()=>{
    if(updateDialog.open)return;
    if(typeof updateDialog.showModal!=='function'){toast(t('up.unavailable'));return;}
    updateDialog.showModal();byId('update-close').focus();void updateCheck();
  });
  byId('update-close').addEventListener('click',()=>updateDialog.close());
  updateDialog.addEventListener('close',()=>elements.version.focus({preventScroll:true}));
  elements.power.addEventListener('click',headerConnect);
  byId('runChecks').addEventListener('click',runChecks);
  byId('closeChecks').addEventListener('click',()=>{state.checks=null;render();byId('runChecks').focus();});
  byId('home-read-only').dataset.focus='readonly';
  byId('home-read-only').addEventListener('click',()=>{if(canEdit()&&state.settings)void saveSetting(()=>invoke('set_read_only',{enabled:!state.settings.read_only}));});
  byId('home-add-folder').dataset.focus='add-home';
  byId('home-add-gemini').dataset.focus='add-gemini-home';
  byId('home-add-gemini').addEventListener('click',()=>{
    if(canEdit()&&state.core?.platform==='windows'&&state.editor?.gemini_folder_add_available===true)
      void saveSetting(()=>invoke('folder_add_gemini'));
  });
  for(const id of ['home-add-folder','wizAddFolder'])byId(id).addEventListener('click',()=>saveSetting(()=>invoke('folder_add')));
  byId('wizExpand').addEventListener('click',()=>{state.showFinished=!state.showFinished;delete rendered['connection-setup'];renderConnections();});
  byId('wizSave').addEventListener('click',()=>changeOpenAi(false));
  byId('wizConnect').addEventListener('click',()=>changeOpenAi(true));
  byId('removeApiKey').addEventListener('click',()=>{
    if(canEdit()&&gptSaved()?.can_forget_credentials&&!gptSaved().enabled)
      void saveSetting(()=>invoke('forget_openai_credentials'));
  });
  for(const b of document.querySelectorAll('[data-open-setup-link]')){
    b.addEventListener('click',async()=>{if(!canEdit())return;try{await invoke('open_setup_link',{target:b.dataset.openSetupLink});}catch(_){toast(t('classic.openFailed'));}});
  }
  byId('native-core-power').addEventListener('click',toggleCore);
  byId('geminiDisconnect').addEventListener('click',()=>{
    if(!canEdit())return;const z=hostedZrokStatus(),s=hostedTailscaleStatus();const a=z?.proof_ready||z?.busy,b=s?.proof_ready||s?.busy||s?.retained;
    if(a&&b){byId('geminiZrokSetup').open=true;byId('geminiRouteEditor').open=true;byId('geminiZrokSetup').querySelector('summary').focus();toast(t('classic.chooseDisconnect'));}
    else if(a)return hostedZrokAction('stop_hosted_zrok',undefined,'route.zrokHostedStopDone');
    else if(b)return managedTailscaleAction('stop_hosted_tailscale',undefined,'route.tsManagedStopped');
  });
  byId('geminiPair').addEventListener('click',()=>{
    if(!canEdit())return;
    const z=hostedZrokStatus(),ts=hostedTailscaleStatus();
    if(z?.proof_ready && ts?.proof_ready){byId('geminiZrokSetup').open=byId('geminiRouteEditor').open=true;byId('geminiZrokSetup').querySelector('summary').focus();toast(t('classic.choosePairing'));return;}
    if(z?.proof_ready)return hostedZrokAction('arm_hosted_zrok_pairing');
    if(ts?.proof_ready)return managedTailscaleAction('arm_hosted_tailscale_pairing');
    if(z?.saved_route&&!z.busy)return hostedZrokAction('connect_hosted_zrok',{issuer:'',selectedRoot:''},'route.zrokHostedVerifyDone');
    if(!hostedGeminiRoots().length){
      showPage('home');const button=byId('home-add-gemini');
      if(!button.hidden&&!button.disabled)button.focus();
      else if(!button.hidden){byId('home-add-folder').closest('section').querySelector('h2')?.scrollIntoView?.({block:'nearest'});toast(t('classic.selectGeminiRoot'));}
      else byId('home-add-folder').focus();
      return;
    }
    byId('geminiZrokSetup').open=true;
    const section=byId('native-zrok').querySelector('details');if(section)section.open=true;
    section?.querySelector('input[name=issuer]')?.focus();
  });
  byId('geminiCheck').addEventListener('click',async()=>{const ok=await refreshActive();toast(t(ok&&state.editorFresh&&state.connectionsFresh?'cn.refreshed':'cn.refreshFailed'));});
  byId('home-copy-activity').addEventListener('click',()=>copyActivity('text','all'));
  byId('copy-activity-json').addEventListener('click',()=>copyActivity('json',state.filter));
  byId('copy-activity-text').addEventListener('click',()=>copyActivity('text',state.filter));
  window.addEventListener('comgu-open-setup',()=>showPage('connections'));
  for(const id of ['geminiZrokSetup','geminiRouteEditor'])byId(id).addEventListener('toggle',()=>{
    const p=byId(id);if(!p.open)for(const form of p.querySelectorAll('form')){form.reset();const formBox=form.closest('details');if(formBox!==p)formBox.open=false;}
  });
  elements.themeToggle.disabled=elements.localeSelect.disabled=true;
  void invoke('desktop_display_preferences').then(prefs=>{
    if(applyDisplay(prefs)){displayLoaded=true;elements.themeToggle.disabled=elements.localeSelect.disabled=false;}
  }).catch(()=>{/* unavailable native prefs: never claim a persisted change */});
  document.getElementById('connections-refresh').addEventListener('click', async () => {
    const verified = state.coreFresh || await refreshCore();
    const result = verified && coreRunning() && await refreshConnections();
    toast(t(result === null ? 'cn.checking' : result ? 'cn.refreshed' : 'cn.refreshFailed'));
  });
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) refreshActive();
  });
  document.addEventListener('keydown', (event) => {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    // Arrow keys belong to the active widget; only the page navigation cycles pages.
    if (!event.target?.closest?.('nav .nav-btn') || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    event.preventDefault();
    const ids = ['home', 'connections', 'activity'];
    const index = ids.indexOf(state.page);
    if (index < 0) return;
    const next = event.key === 'ArrowRight'
      ? (index + 1) % ids.length
      : (index + ids.length - 1) % ids.length;
    showPage(ids[next]);
    const button = document.querySelector('.nav-btn[data-page="' + ids[next] + '"]');
    if (button) button.focus();
  });

  const IDLE_POLL_MS = 5000;
  const ACTIVE_POLL_MS = 2000;
  function pollDelay() {
    const running = (state.activity?.running?.length ?? 0) > 0;
    const updating = state.update && (state.update.state === 'downloading' || state.update.state === 'installing');
    return running || updating || state.stopping ? ACTIVE_POLL_MS : IDLE_POLL_MS;
  }
  function schedulePoll() {
    window.setTimeout(async () => {
      if (!document.hidden) await refreshActive();
      schedulePoll();
    }, pollDelay());
  }
  applyLocale();
  render();
  refreshActive();
  schedulePoll();
})();
