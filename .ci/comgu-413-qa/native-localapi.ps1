param([switch]$Standard, [string]$Scratch, [string]$Sid)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$branch = 'refs/heads/candidate/gemini-activity-v4.1.3-qa'
$base = $env:COMGU_STAGE_413_SOURCE_SHA
if ($base -cnotmatch '^[a-f0-9]{40}$') { throw 'Unsealed source pin' }
$arch = $env:RUNNER_ARCH
if (!$IsWindows -or $arch -cnotin @('X64','ARM64') -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:GITHUB_ACTIONS -cne 'true' -or $env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or
    $env:GITHUB_REPOSITORY_ID -cne '1350683466' -or $env:GITHUB_REF -cne $branch -or
    $env:GITHUB_EVENT_NAME -cne 'push' -or $env:GITHUB_RUN_ATTEMPT -cne '1' -or
    $env:GITHUB_ACTOR -cne 'Tanaboonnnnn' -or $env:GITHUB_TRIGGERING_ACTOR -cne 'Tanaboonnnnn') {
  throw 'Not an admitted disposable GitHub-hosted Windows job'
}
. (Join-Path $PSScriptRoot 'qa-toolchain.ps1')
$approvedPowerShell = Resolve-QaPowerShell
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$admin = [Security.Principal.WindowsPrincipal]::new($id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$repo = (Resolve-Path "$PSScriptRoot\..").Path
$dir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Tailscale'
$ts = Join-Path $dir 'tailscale.exe'
$daemon = Join-Path $dir 'tailscaled.exe'
function ControlUrl([string]$StateFile) {
  $obj = Get-Content -LiteralPath $StateFile -Raw | ConvertFrom-Json
  if ($obj.control -cnotmatch '^http://127\.0\.0\.1:[1-9][0-9]{0,4}$') { throw 'Not the local controller' }
  $answer = Invoke-WebRequest -Uri ($obj.control + '/fixture-ready') -NoProxy -MaximumRedirection 0 -TimeoutSec 5
  if ($answer.Content -cne 'comgu-testcontrol') { throw 'Unknown loopback controller' }
  $obj.control
}
# Standard-token child diagnostics. No executable fallback, elevation, raw stderr, or widened ACL.
$qaNodeCodes = @(
  'node-binary-unavailable', 'node-binary-identity-mismatch', 'node-helper-unavailable', 'node-helper-identity-mismatch',
  'node-start-refused', 'node-start-missing', 'node-start-denied', 'node-start-invalid-handle',
  'node-start-format', 'node-start-elevation', 'node-start-policy', 'node-start-undetermined',
  'node-process-timeout', 'node-output-limit', 'node-output-unavailable', 'node-runtime-stderr',
  'node-runtime-exit', 'node-runtime-receipt-invalid', 'node-runtime-attested', 'node-loader-module-missing',
  'node-loader-permission', 'node-loader-syntax', 'node-login-stderr', 'node-login-output-invalid',
  'node-login-exit', 'node-login-receipt-invalid', 'node-native-tests-exit',
  'standard-child-stderr-detected', 'standard-child-stdout-invalid', 'standard-child-process-timeout',
  'standard-child-output-limit', 'standard-child-output-unavailable',
  'electron-fixture-unavailable', 'electron-fixture-identity-mismatch', 'electron-native-app-exit',
  'electron-exit-launch-guard', 'electron-exit-bootstrap-protocol', 'electron-exit-fixture-loader',
  'electron-exit-app-assertion', 'electron-exit-unclassified', 'electron-boot-incomplete',
  'electron-result-unavailable', 'electron-result-invalid', 'electron-cleanup-refused', 'electron-phase-format',
  'activity-fixture-identity',
  'activity-subprocess-no-result',
  'activity-scratch-unavailable',
  'activity-classifier-failed',
  'activity-report-missing',
  'activity-report-container',
  'activity-report-invalid',
  'activity-report-id-mismatch',
  'activity-runner-nonzero',
  'activity-config-marker',
  'activity-access-marker',
  'activity-module-marker',
  'activity-native-marker',
  'activity-required-absent',
  'activity-required-skipped',
  'activity-suite-hook-failed',
  'activity-shell-lifecycle',
  'activity-invalid-path-refusal',
  'activity-file-receipt',
  'activity-command-vocabulary',
  'activity-lost-exit',
  'activity-image-redaction',
  'activity-unexpected-inventory',
  'activity-lifecycle-setup',
  'activity-lifecycle-shell-selection',
  'activity-lifecycle-mcp-call',
  'activity-lifecycle-session-result',
  'sid-parent-pwsh-unavailable', 'sid-parent-pwsh-mismatch',
  'activity-lifecycle-session-conflicting-fields',
  'activity-lifecycle-session-exit-five',
  'activity-lifecycle-session-exit-four',
  'activity-lifecycle-session-exit-one',
  'activity-lifecycle-session-exit-one-access-output',
  'activity-lifecycle-session-exit-one-command-output',
  'activity-lifecycle-session-exit-one-node-output',
  'activity-lifecycle-session-exit-one-parser-output',
  'activity-lifecycle-session-exit-other',
  'activity-lifecycle-session-exit-three',
  'activity-lifecycle-session-exit-zero',
  'activity-lifecycle-session-invalid-exit',
  'activity-lifecycle-session-invalid-id',
  'activity-lifecycle-session-mcp-child-create',
  'activity-lifecycle-session-mcp-child-failed',
  'activity-lifecycle-session-mcp-identity-policy',
  'activity-lifecycle-session-mcp-refused',
  'activity-lifecycle-session-mcp-shell-not-found',
  'activity-lifecycle-session-mcp-workspace-policy',
  'activity-lifecycle-session-missing-fields',
  'activity-lifecycle-session-missing-structure',
  'activity-lifecycle-session-wire-invalid',
  'activity-lifecycle-session-exit-six',
  'activity-lifecycle-session-exit-seven',
  'activity-lifecycle-session-exit-eight',
  'activity-lifecycle-session-shell-entered-zero',
  'activity-lifecycle-session-shell-missing-zero',
  'activity-lifecycle-shell-child-entry',
  'activity-lifecycle-shell-entry-absent',
  'activity-lifecycle-shell-node-not-started',
  'activity-lifecycle-terminal-code-zero',
  'activity-lifecycle-terminal-code-five',
  'activity-lifecycle-terminal-code-six',
  'activity-lifecycle-terminal-code-seven',
  'activity-lifecycle-terminal-code-eight',
  'activity-lifecycle-terminal-signal-without-code',
  'activity-lifecycle-terminal-code-missing',
  'activity-lifecycle-terminal-code-four-native-mismatch',
  'activity-native-return-zero',
  'activity-native-return-one',
  'activity-native-return-three',
  'activity-native-return-four',
  'activity-native-return-five',
  'activity-native-return-six',
  'activity-native-return-seven',
  'activity-native-return-eight',
  'activity-native-return-other',
  'activity-native-return-unavailable',
  'activity-lifecycle-session-redaction',
  'activity-lifecycle-spawn-count',
  'activity-lifecycle-spawn-identity',
  'activity-lifecycle-launcher-receipt',
  'activity-lifecycle-command-preview',
  'activity-lifecycle-running-redaction',
  'activity-lifecycle-running-retention',
  'activity-lifecycle-release-write',
  'activity-lifecycle-waiting',
  'activity-lifecycle-child-timeout',
  'activity-lifecycle-child-not-started',
  'activity-lifecycle-child-not-released',
  'activity-lifecycle-terminal-missing',
  'activity-lifecycle-terminal-code-one',
  'activity-lifecycle-terminal-code-three',
  'activity-lifecycle-terminal-code-other',
  'activity-lifecycle-terminal-identity',
  'activity-lifecycle-terminal-redaction',
  'activity-lifecycle-cleanup'
)
$qaNodePrefix = 'Native Node diagnostic: '
$qaLoginPrefix = 'Native login gate: '
$qaLoginAllowed = @(
  'module-entered', 'backend-ready', 'ordinary-login-required', 'cli-starting',
  'cli-succeeded', 'telemetry-relay-bound', 'owned-running-dns', 'admission-refused',
  'controller-not-clean', 'pipe-deadline', 'backend-deadline', 'pipe-denied',
  'server-unexpected', 'actor-denied', 'status-invalid', 'not-a-clean-profile',
  'profile-unexpected', 'cli-launch-failed', 'cli-output-limit', 'cli-timeout',
  'cli-permission', 'cli-preferences', 'cli-nonzero', 'telemetry-no-node',
  'telemetry-wrong-node', 'telemetry-registered-no-map', 'telemetry-mapped-no-relay', 'telemetry-invalid',
  'post-unavailable', 'post-interactive-auth', 'post-running', 'post-starting',
  'post-needs-login', 'post-other-state', 'post-dns-mismatch', 'probe-error',
  'status-http-401', 'status-http-403', 'direct-status-refused', 'stock-status-unverified-binary', 'stock-status-launch-failed', 'stock-status-timeout',
  'stock-status-output-limit', 'stock-status-read-denied-or-failed', 'stock-status-unexpected-stderr', 'stock-status-invalid', 'stock-status-readable-clean', 'stock-status-readable-other'
)
$qaLoginPass = @('module-entered','backend-ready','ordinary-login-required','cli-starting','cli-succeeded','telemetry-relay-bound','owned-running-dns')
function Write-QaNodeCode([string]$Code) {
  if ($Code -cnotin $qaNodeCodes) { throw 'Unknown QA node diagnostic' }
  Write-Output ($qaNodePrefix + $Code)
}
function Get-QaStartClass([Exception]$Why) {
  for ($i = 0; $i -lt 6 -and $Why; $i++) {
    if ($Why -is [ComponentModel.Win32Exception]) {
      switch ($Why.NativeErrorCode) {
        2 { return 'node-start-missing' }
        3 { return 'node-start-missing' }
        5 { return 'node-start-denied' }
        6 { return 'node-start-invalid-handle' }
        193 { return 'node-start-format' }
        216 { return 'node-start-format' }
        740 { return 'node-start-elevation' }
        1260 { return 'node-start-policy' }
      }
    }
    $Why = $Why.InnerException
  }
  return 'node-start-undetermined'
}
function Read-QaBoundedProcess([Diagnostics.Process]$Process, [int]$Seconds) {
  try {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $streams = @(
      @{ Stream = $process.StandardOutput.BaseStream; Buffer = [byte[]]::new(16385); Count = 0; Pending = $null; Done = $false },
      @{ Stream = $process.StandardError.BaseStream; Buffer = [byte[]]::new(16385); Count = 0; Pending = $null; Done = $false }
    )
    while ($true) {
      if ($watch.Elapsed.TotalSeconds -ge $Seconds) { return @{ Code = 'deadline' } }
      foreach ($s in $streams) {
        if ($s.Done) { continue }
        if (!$s.Pending) { $s.Pending = $s.Stream.ReadAsync($s.Buffer,$s.Count,($s.Buffer.Length - $s.Count)) }
        if (!$s.Pending.IsCompleted) { continue }
        $n = $s.Pending.GetAwaiter().GetResult()
        $s.Pending = $null
        if ($n -eq 0) { $s.Done = $true; continue }
        $s.Count += $n
        if ($s.Count -ge $s.Buffer.Length) { return @{ Code = 'limit' } }
      }
      if ($streams[0].Done -and $streams[1].Done -and $process.HasExited) { break }
      Start-Sleep -Milliseconds 10
    }
    $utf = [Text.UTF8Encoding]::new($false,$true)
    return @{
      Code = 'complete'; Exit = $process.ExitCode
      Out = $utf.GetString($streams[0].Buffer,0,$streams[0].Count)
      Err = $utf.GetString($streams[1].Buffer,0,$streams[1].Count)
    }
  } catch { return @{ Code = 'unavailable' } }
}
function Invoke-QaBoundedExecutable([string]$Executable, [string[]]$Argv, [int]$Seconds) {
  if (![IO.Path]::IsPathFullyQualified($Executable)) { throw 'Executable is not a pinned absolute stage path' }
  $start = [Diagnostics.ProcessStartInfo]::new($Executable)
  $start.WorkingDirectory = $repo
  $start.UseShellExecute = $false
  $start.CreateNoWindow = $true
  $start.RedirectStandardInput = $true
  $start.RedirectStandardOutput = $true
  $start.RedirectStandardError = $true
  foreach ($arg in $Argv) { $start.ArgumentList.Add($arg) }
  $process = [Diagnostics.Process]::new()
  $process.StartInfo = $start
  $began = $false
  try {
    try {
      $began = $process.Start()
      if (!$began) { return @{ Code = 'node-start-refused' } }
    } catch { return @{ Code = (Get-QaStartClass $_.Exception) } }
    $process.StandardInput.Close()
    $capture = Read-QaBoundedProcess $process $Seconds
    if ($capture.Code -ceq 'complete') { return $capture }
    $diagnostic = switch -CaseSensitive ($capture.Code) {
      'deadline' { 'node-process-timeout' }
      'limit' { 'node-output-limit' }
      default { 'node-output-unavailable' }
    }
    return @{ Code = $diagnostic }
  } catch { return @{ Code = 'node-output-unavailable' } }
  finally {
    if ($began -and !$process.HasExited) {
      try { $process.Kill($true); $null = $process.WaitForExit(2500) } catch {}
    }
    $process.Dispose()
  }
}
function Get-QaLoaderClass([string]$Diagnostic) {
  if ($Diagnostic -cmatch '\b(ERR_MODULE_NOT_FOUND|MODULE_NOT_FOUND)\b') { return 'node-loader-module-missing' }
  if ($Diagnostic -cmatch '\b(EACCES|EPERM)\b') { return 'node-loader-permission' }
  if ($Diagnostic -cmatch '\b(SyntaxError|ERR_UNKNOWN_FILE_EXTENSION)\b') { return 'node-loader-syntax' }
  return 'node-login-stderr'
}
function Assert-QaNodeCapture($Result) {
  if ($Result.Code -cne 'complete') {
    Write-QaNodeCode $Result.Code
    throw 'Pinned ordinary-SID subprocess launch or output failed'
  }
}
function Assert-QaPinnedFile([string]$Path, [string]$Sha, [string]$Unavailable, [string]$Mismatch) {
  $actual = $null
  try {
    if ([IO.Path]::IsPathFullyQualified($Path) -and (Test-Path -LiteralPath $Path -PathType Leaf)) {
      $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    }
  } catch {}
  if (!$actual) { Write-QaNodeCode $Unavailable; throw 'Pinned ordinary-SID fixture file unavailable' }
  if ($Sha -cnotmatch '^[a-f0-9]{64}$' -or $actual -cne $Sha) {
    Write-QaNodeCode $Mismatch
    throw 'Pinned ordinary-SID fixture file changed'
  }
}

$expectedBoot = @('bootstrap-entered','fixture-loaded','electron-ready','sid-check-start','sid-check-passed','repo-check-start','repo-check-passed','stock-check-start','stock-check-passed','assertions-passed','completion-written')
$qaBootPrefix = 'Native Electron boot: '
$sidBootFailures = @('sid-pwsh-pin','sid-child-missing','sid-child-access','sid-child-launch','sid-child-timeout','sid-child-output-limit','sid-child-signal','sid-token-mismatch','sid-token-privileged','sid-runtime-mismatch','sid-token-query','sid-child-exit','sid-child-stderr','sid-child-receipt','sid-receipt-write')
$bootAllow = '^(?:bootstrap-entered|fixture-loaded|electron-ready|sid-check-start|sid-check-passed|repo-check-start|repo-check-passed|stock-check-start|stock-check-passed|assertions-passed|completion-written|fixture-load-module|fixture-load-permission|fixture-load-other|app-gate-failed|' + ($sidBootFailures -join '|') + ')$'
function Read-QaSafeFile([string]$Name,[int]$Cap) {
  if ($Name -cnotin @('native-electron-boot.txt','native-electron-result.txt','native-phases.txt')) { throw 'Unknown fixture receipt name' }
  $file = Get-Item -LiteralPath (Join-Path $Scratch $Name) -ErrorAction Stop
  if ($file.PSIsContainer -or $file.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or $file.Length -lt 1 -or $file.Length -gt $Cap) {
    throw 'Fixture receipt not a bounded regular file'
  }
  $r = [IO.File]::OpenRead($file.FullName)
  try {
    $b = [byte[]]::new([int]$file.Length)
    $r.ReadExactly($b, 0, $b.Length)
    if ($r.ReadByte() -ne -1 -or @($b | Where-Object { $_ -ne 10 -and ($_ -lt 32 -or $_ -gt 126) }).Count) {
      throw 'Fixture receipt changed or contained non-ASCII data'
    }
    [Text.Encoding]::ASCII.GetString($b)
  } finally { $r.Dispose() }
}
function Get-QaActivityErrorMarker([string]$Captured) {
  # These small fixed phrases select an enum only. Never emit messages, stderr,
  # process arguments, assertion values, paths, test titles, or the JSON file.
  if ($Captured -cmatch '\b(?:ERR_DLOPEN_FAILED|ERR_UNKNOWN_BUILTIN_MODULE|NODE_MODULE_VERSION)\b') { return 'activity-native-marker' }
  if ($Captured -cmatch '\b(?:EACCES|EPERM|UV_EACCES)\b') { return 'activity-access-marker' }
  if ($Captured -cmatch '\b(?:MODULE_NOT_FOUND|ERR_MODULE_NOT_FOUND|ERR_UNKNOWN_FILE_EXTENSION)\b') { return 'activity-module-marker' }
  if ($Captured -match '(?:failed to load config|error during startup|failed to resolve entry)') { return 'activity-config-marker' }
  return 'activity-report-missing'
}
function Assert-QaBootPrefix([string[]]$Rows) {
  if ($Rows.Count -lt 1 -or $Rows.Count -gt 12 -or @($Rows | Where-Object {$_ -cnotmatch $bootAllow}).Count) {
    throw 'Unrecognized Electron boot receipt'
  }
  for ($i=0; $i -lt $Rows.Count; $i++) {
    if ($i -lt $expectedBoot.Count -and $Rows[$i] -ceq $expectedBoot[$i]) { continue }
    $terminalLoader = $i -eq 1 -and $Rows[$i] -cin @('fixture-load-module','fixture-load-permission','fixture-load-other')
    $terminalAssertion = $i -ge 2 -and $Rows[$i] -ceq 'app-gate-failed'
    $terminalSid = $i -eq 4 -and $Rows[$i] -cin $sidBootFailures
    if ($i -ne $Rows.Count - 1 -or !($terminalLoader -or $terminalAssertion -or $terminalSid)) { throw 'Wrong Electron boot receipt order' }
  }
}
if ($Standard) {
  if ($admin -or $id.IsSystem -or $id.User.Value -cne $Sid -or $Sid -cne $env:COMGU_QA_SID -or
      (Split-Path (Split-Path $Scratch -Parent) -Parent) -ine $env:RUNNER_TEMP) { throw 'Not the expected fixture user' }
  $phase = 'synthetic controller attestation'
  $registered = $false
  try {
    $url = ControlUrl "$Scratch\control.json"
    Write-Output 'Native receipt: ordinary SID reached the local controller'
    $phase = 'protected pipe and synthetic login'
    $login = Join-Path $PSScriptRoot 'qa-native-login.mjs'
    Assert-QaPinnedFile $env:COMGU_QA_NODE $env:COMGU_QA_NODE_SHA256 'node-binary-unavailable' 'node-binary-identity-mismatch'
    Assert-QaPinnedFile $login $env:COMGU_QA_LOGIN_SHA256 'node-helper-unavailable' 'node-helper-identity-mismatch'
    $identityProbe = 'const fs=require("node:fs");const p=process.argv[1];if(process.platform!=="win32"||process.arch.toUpperCase()!==process.env.RUNNER_ARCH||!/^22\./.test(process.versions.node)||fs.realpathSync(p).toLowerCase()!==fs.realpathSync(process.execPath).toLowerCase())process.exit(17);console.log("comgu-node-runtime-ok");'
    $runtime = Invoke-QaBoundedExecutable -Executable $env:COMGU_QA_NODE -Argv @('-e',$identityProbe,$env:COMGU_QA_NODE) -Seconds 12
    Assert-QaNodeCapture $runtime
    if ($runtime.Err.Trim()) { Write-QaNodeCode 'node-runtime-stderr'; throw 'Unexpected stderr during runtime attestation' }
    if ($runtime.Exit -ne 0) { Write-QaNodeCode 'node-runtime-exit'; throw 'Ordinary-SID runtime attestation failed' }
    if ($runtime.Out -cnotmatch '\Acomgu-node-runtime-ok\r?\n\z') {
      Write-QaNodeCode 'node-runtime-receipt-invalid'
      throw 'Ordinary-SID runtime did not emit one exact receipt'
    }
    Write-QaNodeCode 'node-runtime-attested'
    $probe = Invoke-QaBoundedExecutable -Executable $env:COMGU_QA_NODE -Argv @($login,$url) -Seconds 100
    Assert-QaNodeCapture $probe
    $seenLogin = @()
    $invalidLogin = $false
    foreach ($l in ($probe.Out -csplit '\r?\n')) {
      if (!$l) { continue }
      if ($l.StartsWith($qaLoginPrefix,[StringComparison]::Ordinal) -and
          $l.Substring($qaLoginPrefix.Length) -cin $qaLoginAllowed) {
        $seenLogin += $l.Substring($qaLoginPrefix.Length)
        Write-Output $l
      } else { $invalidLogin = $true }
    }
    if ($probe.Err.Trim()) {
      Write-QaNodeCode (Get-QaLoaderClass $probe.Err)
      throw 'Unexpected stderr during protected login'
    }
    if ($invalidLogin) { Write-QaNodeCode 'node-login-output-invalid'; throw 'Unrecognized login output' }
    if ($probe.Exit -ne 0) { Write-QaNodeCode 'node-login-exit'; throw 'Protected pipe/login probe failed' }
    if (($seenLogin -join '|') -cne ($qaLoginPass -join '|')) {
      Write-QaNodeCode 'node-login-receipt-invalid'
      throw 'Protected pipe/login did not complete every receipt'
    }
    $registered = $true
    Write-Output 'Native receipt: ordinary SID owned the synthetic daemon profile'
    $phase = 'native checks'
    $env:COMGU_TEST_LOCAL_FETCH = '1'
    $env:COMGU_QA_NATIVE = '1'
    $env:COMGU_QA_SYNTHETIC_ONLY = '1'
    $env:USERPROFILE = [Environment]::GetFolderPath('UserProfile')
    $env:LOCALAPPDATA = [Environment]::GetFolderPath('LocalApplicationData')
    $env:APPDATA = [Environment]::GetFolderPath('ApplicationData')
    $env:TEMP = $Scratch
    $env:TMP = $Scratch
    Set-Location -LiteralPath $repo
    $report = Join-Path $Scratch 'native-result.json'
    $env:COMGU_QA_PHASE_FILE = Join-Path $Scratch 'native-phases.txt'
    $env:COMGU_QA_BOOT_FILE = Join-Path $Scratch 'native-electron-boot.txt'
    $env:COMGU_QA_ELECTRON_RESULT = Join-Path $Scratch 'native-electron-result.txt'
    $env:COMGU_QA_ELECTRON_NONCE = ([guid]::NewGuid()).ToString('N')
    foreach ($empty in @($env:COMGU_QA_PHASE_FILE,$env:COMGU_QA_BOOT_FILE,$env:COMGU_QA_ELECTRON_RESULT)) {
      if (Test-Path -LiteralPath $empty) { throw 'Native receipt files must be fresh for this single process' }
    }
    $electron = Join-Path (Split-Path $Scratch -Parent) 'native-electron\ComGu-QA-Native.exe'
    if ($env:COMGU_QA_NATIVE_ELECTRON -ine $electron) { throw 'Wrong native Electron fixture path' }
    Assert-QaPinnedFile $electron $env:COMGU_QA_NATIVE_ELECTRON_SHA256 'electron-fixture-unavailable' 'electron-fixture-identity-mismatch'
    Assert-QaPinnedFile $approvedPowerShell $env:COMGU_QA_SID_PWSH_SHA256 'sid-parent-pwsh-unavailable' 'sid-parent-pwsh-mismatch'
    $env:COMGU_QA_SID_PWSH = $approvedPowerShell
    $nativeApp = Invoke-QaBoundedExecutable -Executable $electron -Argv @() -Seconds 120
    Assert-QaNodeCapture $nativeApp
    if ($nativeApp.Exit -ne 0) {
      $exitKind = switch ($nativeApp.Exit) {
        41 { 'electron-exit-launch-guard' }
        42 { 'electron-exit-bootstrap-protocol' }
        43 { 'electron-exit-fixture-loader' }
        51 { 'electron-exit-app-assertion' }
        default { 'electron-exit-unclassified' }
      }
      Write-QaNodeCode $exitKind
      throw 'Real Electron exited unsuccessfully; raw inner output withheld'
    }
    $want = 'COMGU-NATIVE-PROOF-2|' + $env:COMGU_QA_ELECTRON_NONCE + '|' + $base + '|' + $arch.ToLowerInvariant() + [char]10
    try { $actual = Read-QaSafeFile 'native-electron-result.txt' 256 }
    catch { Write-QaNodeCode 'electron-result-unavailable'; throw 'Exact Electron completion file missing or unsafe' }
    if ($actual -cne $want) { Write-QaNodeCode 'electron-result-invalid'; throw 'Exact Electron completion proof did not match this run' }
    try { $boot = Read-QaSafeFile 'native-electron-boot.txt' 1024 }
    catch { Write-QaNodeCode 'electron-boot-incomplete'; throw 'Exact native bootstrap proof missing or unsafe' }
    if ($boot -cne (($expectedBoot -join [char]10) + [char]10)) {
      Write-QaNodeCode 'electron-boot-incomplete'
      throw 'Electron startup attestation did not complete in expected order'
    }
    Write-Output 'Native receipt: real Electron exit zero and fresh nonce verified'
    $phase = 'native Activity checks'
    $activityOriginal = Join-Path $repo 'test\device-activity.test.ts'
    $activityCopy = Join-Path $repo 'test\device-activity-native-qa.test.ts'
    try {
      $origInfo = Get-Item -LiteralPath $activityOriginal -ErrorAction Stop
      $copyInfo = Get-Item -LiteralPath $activityCopy -ErrorAction Stop
      if ($origInfo.PSIsContainer -or $copyInfo.PSIsContainer -or
          $origInfo.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
          $copyInfo.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
          $origInfo.Length -ne 8389 -or $copyInfo.Length -ne 27003 -or (Test-Path -LiteralPath $report) -or
          (Get-FileHash -LiteralPath $activityOriginal -Algorithm SHA256).Hash.ToLowerInvariant() -cne 'cbbe50099b987afd8b7ad763c43eea231eb18b10636489d5ede6b9a2387bffb7' -or
          (Get-FileHash -LiteralPath $activityCopy -Algorithm SHA256).Hash.ToLowerInvariant() -cne '6fff0add6e485aec2701c3b9e240ad1724e05fc002735ac8db5d5d29b7130d58') {
        throw 'Native QA Activity file identity changed'
      }
    } catch {
      Write-QaNodeCode 'activity-fixture-identity'
      throw 'Expected native QA test copy and untouched original with a fresh report'
    }
    $env:COMGU_QA_ACTIVITY_PWSH = $approvedPowerShell
    # The standard-token child does not inherit TEMP/TMP. This suite uses
    # os.tmpdir() to place disposable data. Bind only its child to this
    # already verified, writable per-SID scratch, never the system Temp.
    $tempItem = Get-Item -LiteralPath $Scratch -ErrorAction Stop
    if (!$tempItem.PSIsContainer -or $tempItem.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
      Write-QaNodeCode 'activity-scratch-unavailable'
      throw 'Native Activity requires the dedicated ordinary-SID scratch'
    }
    $originalTemp, $originalTmp = $env:TEMP, $env:TMP
    try {
      $env:TEMP = $tempItem.FullName
      $env:TMP = $tempItem.FullName
      $nativeTests = Invoke-QaBoundedExecutable -Executable $env:COMGU_QA_NODE -Argv @('node_modules\vitest\vitest.mjs','run',
        'test\device-activity-native-qa.test.ts','--maxWorkers=1','--reporter=json',('--outputFile=' + $report)) -Seconds 135
    } finally {
      $env:TEMP = $originalTemp
      $env:TMP = $originalTmp
    }
    if ($nativeTests.Code -cne 'complete') { Write-QaNodeCode 'activity-subprocess-no-result' }
    Assert-QaNodeCapture $nativeTests
    # This reader runs even when Vitest exited nonzero. It can emit only fixed
    # diagnostics; stderr and the local report are never printed or uploaded.
    $activityReader = Join-Path $PSScriptRoot 'qa-activity-report.cjs'
    Assert-QaPinnedFile $activityReader 'ab353cc7a6a2a7f0096b66b35f4d7403def3e756469099eaf3cd7e8d49956ad4' 'activity-classifier-failed' 'activity-classifier-failed'
    $classified = Invoke-QaBoundedExecutable -Executable $env:COMGU_QA_NODE -Argv @($activityReader,'read',$report,$Scratch,$activityCopy,([string]$nativeTests.Exit)) -Seconds 10
    if ($classified.Code -cne 'complete' -or $classified.Err.Trim() -or
        $classified.Out -cnotmatch '\Aactivity-[a-z-]+(?:,activity-[a-z-]+){0,6}\r?\n\z') {
      Write-QaNodeCode 'activity-classifier-failed'
      throw 'Pinned Activity result classifier did not emit an exact record'
    }
    $decision = $classified.Out.Trim()
    if ($decision -cne 'activity-pass') {
      $labels = @($decision -csplit ',')
      if (@($labels | Where-Object { $_ -cnotin $qaNodeCodes }).Count -ne 0) {
        Write-QaNodeCode 'activity-classifier-failed'
        throw 'Unrecognized Activity assessment'
      }
      foreach ($label in $labels) { Write-QaNodeCode $label }
      if ($decision -ceq 'activity-report-missing') {
        $marker = Get-QaActivityErrorMarker ($nativeTests.Err + [char]10 + $nativeTests.Out)
        if ($marker -cne $decision) { Write-QaNodeCode $marker }
      }
    }
    if ($nativeTests.Exit -ne 0 -or $classified.Exit -ne 0 -or $decision -cne 'activity-pass') {
      throw 'Actual native Activity checks did not all pass'
    }
    Write-Output 'Native receipt: protected LocalAPI through packaged-shape Electron and real process/patch Activity checked as standard SID'

    $qaChildExit = 0
  } catch { Write-Output ('Fixture failed: ' + $phase); $qaChildExit = 1 }
  finally {
    try {
      if ($env:COMGU_QA_BOOT_FILE -and (Test-Path -LiteralPath $env:COMGU_QA_BOOT_FILE)) {
        $rows = @((Read-QaSafeFile 'native-electron-boot.txt' 1024) -split [char]10 | Where-Object { $_ })
        Assert-QaBootPrefix $rows
        foreach ($line in $rows) { Write-Output ('Native Electron boot: ' + $line) }
      }
      if ($env:COMGU_QA_PHASE_FILE -and (Test-Path -LiteralPath $env:COMGU_QA_PHASE_FILE)) {
        $phaseRows = @((Read-QaSafeFile 'native-phases.txt' 1024) -split [char]10 | Where-Object { $_ })
        if ($phaseRows.Count -gt 14 -or @($phaseRows | Where-Object { $_ -cnotmatch '^(standard-sid|helper-bound|wrong-pe-no-spawn|changed-sha-no-spawn|helper-restored|empty-get|seed-post|raw-get-nonempty|decline-unchanged|private-unchanged|invalidated-proof|exact-three-mounts|stale-412|sibling-cleanup)$' }).Count -ne 0) {
          throw 'Unrecognized native gate receipt'
        }
        foreach ($line in $phaseRows) { Write-Output ("Native LocalAPI gate: " + $line) }
      }
    } catch { Write-QaNodeCode 'electron-phase-format'; $qaChildExit = 1 }
    if ($registered) {
      try {
        if ($env:COMGU_QA_STOCK_STATUS_SHA256 -cnotmatch '^[a-f0-9]{64}$' -or
            (Get-FileHash -LiteralPath $ts -Algorithm SHA256).Hash.ToLowerInvariant() -cne $env:COMGU_QA_STOCK_STATUS_SHA256) {
          throw 'Pinned synthetic logout executable changed'
        }
        $done = Invoke-QaBoundedExecutable -Executable $ts -Argv @('logout') -Seconds 15
        if ($done.Code -cne 'complete' -or $done.Exit -ne 0) { throw 'Synthetic logout failed' }
        Write-Output 'Native receipt: synthetic-only profile logged out'
      } catch { Write-QaNodeCode 'electron-cleanup-refused'; $qaChildExit = 1 }
    }
  }
  exit $qaChildExit
}

function RangeSet([string[]]$terms) {
  $ranges = foreach ($term in $terms) {
    $parts = $term.Trim() -split '[-/]', 2
    if ($parts[0] -notmatch '^[a-fA-F0-9:.]+$') { throw 'Not a literal subnet' }
    $ip = [Net.IPAddress]::Parse($parts[0])
    $bytes = $ip.GetAddressBytes()
    $bits = $bytes.Length * 8
    $first = [Numerics.BigInteger]::new($bytes, $true, $true)
    $end = $first
    if ($term.Contains('-')) {
      $last = [Net.IPAddress]::Parse($parts[1])
      if ($last.AddressFamily -ne $ip.AddressFamily) { throw 'Mixed address family range' }
      $end = [Numerics.BigInteger]::new($last.GetAddressBytes(), $true, $true)
    } elseif ($term.Contains('/')) {
      $prefix = $parts[1]
      if ($prefix.Contains('.')) {
        $mask = ([Net.IPAddress]::Parse($prefix).GetAddressBytes() | ForEach-Object { [Convert]::ToString($_,2).PadLeft(8,'0') }) -join ''
        if ($bits -ne 32 -or $mask -cnotmatch '^1*0*$') { throw 'Unsupported netmask' }
        $prefix = $mask.TrimEnd('0').Length.ToString()
      }
      if ($prefix -notmatch '^[0-9]{1,3}$' -or [int]$prefix -gt $bits) { throw 'Unsupported prefix' }
      $size = [Numerics.BigInteger]::Pow(2, $bits - [int]$prefix)
      $first -= $first % $size
      $end = $first + $size - 1
    }
    if ($end -lt $first) { throw 'Inverted range' }
    [pscustomobject]@{ Bits=$bits; Start=$first; End=$end }
  }
  $merged = [Collections.Generic.List[object]]::new()
  foreach ($range in ($ranges | Sort-Object Bits,Start,End)) {
    if ($merged.Count -and $merged[-1].Bits -eq $range.Bits -and $range.Start -le $merged[-1].End + 1) {
      if ($range.End -gt $merged[-1].End) { $merged[-1].End = $range.End }
    } else { $merged.Add($range) }
  }
  ($merged | ForEach-Object { '{0}:{1}-{2}' -f $_.Bits, $_.Start, $_.End }) -join '|'
}
function FenceFailure([string]$label, [string]$stage, [Management.Automation.ErrorRecord]$record) {
  $system = '-'
  if ($record.FullyQualifiedErrorId -match 'Windows System Error ([0-9]{1,10})(?:\W|$)') { $system = $Matches[1] }
  $sub = '-'
  if ($record.FullyQualifiedErrorId -match '0[xX]([0-9A-Fa-f]{8})(?:\W|$)') { $sub = '0x' + $Matches[1].ToUpperInvariant() }
  $hresult = '0x{0:X8}' -f [int]$record.Exception.HResult
  $cim = '-'
  if ($record.Exception.PSObject.Properties['NativeErrorCode']) {
    try { $cim = ([int]$record.Exception.NativeErrorCode).ToString() } catch { }
  }
  Write-Host ("FIREWALL {0} {1} FAIL category={2} hresult={3} win32={4} native_hex={5} cim={6}" -f
    $label, $stage, $record.CategoryInfo.Category, $hresult, $system, $sub, $cim)
}
$phase = 'admission'
$controller = $child = $null
$installed = $false
try {
  if (!$admin -or $id.IsSystem -or (Get-Service -Name Tailscale -ErrorAction SilentlyContinue) -or
      (Test-Path -LiteralPath $ts)) { throw 'Expected a fresh administrator-owned disposable runner' }
  $priorQA = $env:COMGU_STAGE_413_PRIOR_QA_SHA
  $packagePredecessor = $env:COMGU_STAGE_413_PACKAGE_PREDECESSOR_SHA
  $expectedProduct = $env:COMGU_STAGE_413_REVIEWED_PRODUCT_SHA
  $firstArmAB = $env:COMGU_STAGE_413_FIRST_ARM_AB_SHA
  $lastFullQA = $env:COMGU_STAGE_413_LAST_FULL_QA_SHA
  $canonicalPriorQA = $env:COMGU_STAGE_413_CANONICAL_PRIOR_QA_SHA
  $canonicalProduct = $env:COMGU_STAGE_413_CANONICAL_PRODUCT_SHA
  $archiveQA = $env:COMGU_STAGE_413_ARCHIVE_PRIOR_QA_SHA
  $archiveProduct = $env:COMGU_STAGE_413_ARCHIVE_PRODUCT_SHA
  $expectedMarker = '[stage-full-comgu-4.1.3-windows-x64-zrok-once]'
  $shaPattern = '^[a-f0-9]{40}$'
  if ($priorQA -cne '3b8ba1e9e6995bd076ef9a343302c9813a304ab8' -or
      $packagePredecessor -cne '97e547ff6ea199dd45a5c7a12ee8f84c91dfe886' -or
      $env:COMGU_STAGE_413_PACKAGE_PREDECESSOR_TREE -cne 'd7086d2773694622be70d76546d5b9908a200f82' -or
      $expectedProduct -cne 'cf6afe780dc0219a19cb134637aa5637022311ae' -or $base -cne $expectedProduct -or
      $firstArmAB -cne 'fc6b32039990ca1d7752f5d2208f96575b3d97d1' -or
      $env:COMGU_STAGE_413_FIRST_ARM_AB_TREE -cne 'cfaff818eb46c324a2a81850c8c043f667fed3d7' -or
      $lastFullQA -cne 'ee5e52a748c76d41b2da8100dcc6befc0c9415e3' -or
      $env:COMGU_STAGE_413_LAST_FULL_QA_TREE -cne '60cb55f25e64326bcb07f64fcd48a39fcb54f81b' -or
      $canonicalPriorQA -cne 'c6693dbf995aea53abc7cdc4e5e0cd2634687f58' -or
      $env:COMGU_STAGE_413_CANONICAL_PRIOR_QA_TREE -cne '7081f785f3206bc4ea6345710f4460aabba1a32f' -or
      $canonicalProduct -cne '866b7f6e4de71c28de06db6250a5d15104191713' -or
      $env:COMGU_STAGE_413_CANONICAL_PRODUCT_TREE -cne '293115a9f3c1c4a239bfda262239b66125fd35fc' -or
      $archiveQA -cne 'f5f02cb8fd5c01e417ca6c00bfeecc2104bc30ad' -or
      $env:COMGU_STAGE_413_ARCHIVE_PRIOR_QA_TREE -cne '3734698fbc1e001c1c8c1aae4ff62239d67f9013' -or
      $archiveProduct -cne 'a0ea71b86dd6aad0aa452f7822404b1b9d3dc814' -or
      $env:COMGU_STAGE_413_ARCHIVE_PRODUCT_TREE -cne '69ba36b33716b7eaf556c94537383eddb24930fa' -or
      $base -cnotmatch $shaPattern -or $env:GITHUB_SHA -cnotmatch $shaPattern -or
      $env:COMGU_STAGE_413_RENDERER_PRODUCT_SHA -cne 'bdba5b5a096977b41fded27acad87a335eac5295' -or
      $env:COMGU_STAGE_413_RENDERER_PRODUCT_TREE -cne 'f74a03796710a0dddc3db9f9bf5ea9ac06a1a4db' -or
      $env:COMGU_STAGE_413_SOURCE_TREE -cne 'f43bd6a44b4acfe63e380203a193ce58bef3758f' -or
      $env:COMGU_STAGE_413_LAST_STOCK_QA_SHA -cne '99ad9165bd51ae8e52b12c6338ea8d9a834321e8' -or
      $env:COMGU_STAGE_413_LAST_STOCK_QA_TREE -cne 'd3c06b549f98db31e459706e1b8c94c4d3c7215d' -or
      $env:COMGU_STAGE_413_PRIOR_QA_TREE -cne '22342adf078754828c5656b5beb8f036e9069533' -or
      $env:COMGU_STAGE_413_MARKER -cne $expectedMarker) {
    throw 'Unsealed QA predecessor, head, or recovery marker'
  }
  $e = Get-Content -LiteralPath $env:GITHUB_EVENT_PATH -Raw | ConvertFrom-Json
  $eventCommits = @($e.commits | ForEach-Object { $_.id })
  if ($e.repository.id -ne 1350683466 -or $e.sender.id -ne 160036858 -or $e.before -cne $priorQA -or
      $e.after -cne $env:GITHUB_SHA -or $e.head_commit.id -cne $env:GITHUB_SHA -or $e.ref -cne $branch -or
      $e.forced -cne $false -or $e.deleted -cne $false -or $e.created -cne $false -or
      $eventCommits.Count -ne 1 -or $eventCommits[0] -cne $env:GITHUB_SHA -or
      !$e.head_commit.message.EndsWith($expectedMarker, [StringComparison]::Ordinal)) {
    throw 'Expected the one reviewed same-branch recovery push'
  }
  $parentsAtHead = @(& git show -s --format=%P $env:GITHUB_SHA)
  if ($LASTEXITCODE -ne 0 -or $parentsAtHead.Count -ne 1 -or $parentsAtHead[0] -cne $priorQA) {
    throw 'Expected the exact sole QA predecessor'
  }
  $diagnosedPrior = $env:COMGU_STAGE_413_DIAGNOSED_SHA
  $formerSource = $env:COMGU_STAGE_413_BASE_PRODUCT_SHA
  $enumPrior = $env:COMGU_STAGE_413_ENUM_PRIOR_SHA
  $previousFull = $env:COMGU_STAGE_413_PREVIOUS_FULL_SHA
  $original = $env:COMGU_STAGE_413_ORIGINAL_FULL
  $graphVerified = $env:COMGU_STAGE_413_GRAPH_VERIFIED_PRIOR
  $graphFailed = $env:COMGU_STAGE_413_GRAPH_NTFS_PRIOR
  $toolchain = $env:COMGU_STAGE_413_TOOLCHAIN_PRIOR
  $combined = $env:COMGU_STAGE_413_COMBINED_PRIOR
  $sourceParent = $env:COMGU_STAGE_413_PARENT
  $previousDiagnostic = $env:COMGU_STAGE_413_LAST_DIAG_SHA
  $previousProductQA = $env:COMGU_STAGE_413_LAST_PRODUCT_QA_SHA
  $lastCompletionQA = $env:COMGU_STAGE_413_LAST_COMPLETION_QA_SHA
  $failedFullQA = $env:COMGU_STAGE_413_LAST_ACTIVITY_FULL_QA_SHA
  $frozenSource = 'e73e5ddfc7a42c5815d83aa1e4b3a146d2f2cfd9'
  $lastExitAttempt = '49e4abfa4207950028f5be32d2ae8acdf03bd265'
  $lastProvenParser = '18c8992605b44cfad168eca46fad66d685419ddc'
  $parserOnlyBase = '3ea86f9d093aa2c38f80894f92a87164b867abbc'
  $formerLinkQA = 'ad8f9f46787642d4c0f13799d1d6010f71c8ca48'
  $rendererQualificationPrior = '386f98c3574618181ba3c165deae20e6dda47890'
  $sealed1 = $env:COMGU_STAGE_413_GUARDED_PRIOR_QA_SHA
  $sealed2 = $env:COMGU_STAGE_413_FIRSTWIRE_PRIOR_QA_SHA
  $sealed3 = $env:COMGU_STAGE_413_PINNED_FULL_QA_SHA
  $sealed4 = $env:COMGU_STAGE_413_ORIGINAL_NARROW_QA_SHA
  $chain = @(
    @{ Ref = $priorQA; Parents = ($packagePredecessor + ' ' + $base); Tree = $env:COMGU_STAGE_413_PRIOR_QA_TREE }
    @{ Ref = $packagePredecessor; Parents = $firstArmAB; Tree = $env:COMGU_STAGE_413_PACKAGE_PREDECESSOR_TREE }
    @{ Ref = $firstArmAB; Parents = $lastFullQA; Tree = $env:COMGU_STAGE_413_FIRST_ARM_AB_TREE }
    @{ Ref = $lastFullQA; Parents = ($canonicalPriorQA + ' ' + $canonicalProduct); Tree = $env:COMGU_STAGE_413_LAST_FULL_QA_TREE }
    @{ Ref = $canonicalPriorQA; Parents = ($archiveQA + ' ' + $archiveProduct); Tree = $env:COMGU_STAGE_413_CANONICAL_PRIOR_QA_TREE }
    @{ Ref = $archiveQA; Parents = $env:COMGU_STAGE_413_LAST_STOCK_QA_SHA; Tree = $env:COMGU_STAGE_413_ARCHIVE_PRIOR_QA_TREE }
    @{ Ref = $env:COMGU_STAGE_413_LAST_STOCK_QA_SHA; Parents = $lastExitAttempt; Tree = $env:COMGU_STAGE_413_LAST_STOCK_QA_TREE }
    @{ Ref = $lastExitAttempt; Parents = $lastProvenParser; Tree = $env:COMGU_STAGE_413_LAST_DIRECT_QA_TREE }
    @{ Ref = $lastProvenParser; Parents = $parserOnlyBase; Tree = $env:COMGU_STAGE_413_PROVEN_PARSER_PRIOR_TREE }
    @{ Ref = $parserOnlyBase; Parents = $formerLinkQA; Tree = $env:COMGU_STAGE_413_PARSER_BASE_QA_TREE }
    @{ Ref = $formerLinkQA; Parents = ($rendererQualificationPrior + ' ' + $env:COMGU_STAGE_413_RENDERER_PRODUCT_SHA); Tree = $env:COMGU_STAGE_413_LINK_PRIOR_QA_TREE }
    @{ Ref = $rendererQualificationPrior; Parents = $sealed1; Tree = $env:COMGU_STAGE_413_RENDERER_PRIOR_QA_TREE }
    @{ Ref = $sealed1; Parents = $sealed2; Tree = $env:COMGU_STAGE_413_GUARDED_PRIOR_QA_TREE }
    @{ Ref = $sealed2; Parents = $sealed3; Tree = $env:COMGU_STAGE_413_FIRSTWIRE_PRIOR_QA_TREE }
    @{ Ref = $sealed3; Parents = $sealed4; Tree = $env:COMGU_STAGE_413_PINNED_FULL_QA_TREE }
    @{ Ref = $sealed4; Parents = $failedFullQA; Tree = $env:COMGU_STAGE_413_ORIGINAL_NARROW_QA_TREE }
    @{ Ref = $failedFullQA; Parents = $lastCompletionQA; Tree = $env:COMGU_STAGE_413_LAST_ACTIVITY_FULL_QA_TREE }
    @{ Ref = $lastCompletionQA; Parents = $previousProductQA; Tree = $env:COMGU_STAGE_413_LAST_COMPLETION_QA_TREE }
    @{ Ref = $previousProductQA; Parents = ($previousDiagnostic + ' ' + $frozenSource); Tree = $env:COMGU_STAGE_413_LAST_PRODUCT_QA_TREE }
    @{ Ref = $previousDiagnostic; Parents = $diagnosedPrior; Tree = $env:COMGU_STAGE_413_LAST_DIAG_TREE }
    @{ Ref = $diagnosedPrior; Parents = $enumPrior; Tree = $env:COMGU_STAGE_413_DIAGNOSED_TREE }
    @{ Ref = $enumPrior; Parents = $previousFull; Tree = $env:COMGU_STAGE_413_ENUM_PRIOR_TREE }
    @{ Ref = $previousFull; Parents = $original; Tree = $env:COMGU_STAGE_413_PREVIOUS_FULL_TREE }
    @{ Ref = $original; Parents = $graphVerified; Tree = $env:COMGU_STAGE_413_ORIGINAL_FULL_TREE }
    @{ Ref = $graphVerified; Parents = $graphFailed; Tree = $env:COMGU_STAGE_413_GRAPH_VERIFIED_PRIOR_TREE }
    @{ Ref = $graphFailed; Parents = $toolchain; Tree = $env:COMGU_STAGE_413_GRAPH_NTFS_PRIOR_TREE }
    @{ Ref = $toolchain; Parents = $combined; Tree = $env:COMGU_STAGE_413_TOOLCHAIN_PRIOR_TREE }
    @{ Ref = $combined; Parents = ($env:COMGU_STAGE_413_FIRST_PRIOR + ' ' + $formerSource); Tree = $env:COMGU_STAGE_413_COMBINED_PRIOR_TREE }
    @{ Ref = $base; Parents = $canonicalProduct; Tree = $env:COMGU_STAGE_413_SOURCE_TREE }
    @{ Ref = $canonicalProduct; Parents = $archiveProduct; Tree = $env:COMGU_STAGE_413_CANONICAL_PRODUCT_TREE }
    @{ Ref = $archiveProduct; Parents = $env:COMGU_STAGE_413_RENDERER_PRODUCT_SHA; Tree = $env:COMGU_STAGE_413_ARCHIVE_PRODUCT_TREE }
    @{ Ref = $env:COMGU_STAGE_413_RENDERER_PRODUCT_SHA; Parents = $frozenSource; Tree = $env:COMGU_STAGE_413_RENDERER_PRODUCT_TREE }
    @{ Ref = $frozenSource; Parents = $formerSource; Tree = 'ef09987cfdb4cfa7c59d3d869fc9588e1ca88025' }
    @{ Ref = $formerSource; Parents = $sourceParent; Tree = $env:COMGU_STAGE_413_BASE_PRODUCT_TREE }
    @{ Ref = $sourceParent; Parents = $env:COMGU_STAGE_413_STABLE; Tree = '9b91e94c8aeadf1bed70c6b9509de279f15b49a1' }
  )
  foreach ($pin in $chain) {
    if ($pin.Ref -cnotmatch $shaPattern -or $pin.Tree -cnotmatch $shaPattern -or $pin.Parents -cnotmatch '^[a-f0-9]{40}( [a-f0-9]{40})?$') {
      throw 'Unsealed native QA ancestry'
    }
    $parents = @(& git show -s --format=%P $pin.Ref)
    if ($LASTEXITCODE -ne 0 -or $parents.Count -ne 1 -or $parents[0] -cne $pin.Parents) {
      throw 'Native QA ordered parents did not match the sealed projection'
    }
    $tree = @(& git rev-parse ($pin.Ref + '^{tree}'))
    if ($LASTEXITCODE -ne 0 -or $tree.Count -ne 1 -or $tree[0] -cne $pin.Tree) {
      throw 'Native QA tree did not match the sealed projection'
    }
  }
  $detached = @(& git rev-parse HEAD)
  if ($LASTEXITCODE -ne 0 -or $detached.Count -ne 1 -or $detached[0] -cne $base) {
    throw 'Native QA detached product pin does not match'
  }
  Write-Output 'Native receipt: exact admitted push, ordered QA ancestry and detached product matched'

  $phase = 'verify unique pinned Node for the ordinary SID'
  $approvedNode = Resolve-QaNode
  $approvedNodeSha = (Get-FileHash -LiteralPath $approvedNode -Algorithm SHA256).Hash.ToLowerInvariant()
  $sidPwsh = Get-Item -LiteralPath $approvedPowerShell -ErrorAction Stop
  if ($sidPwsh.PSIsContainer -or $sidPwsh.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
      $sidPwsh.Length -lt 1 -or $sidPwsh.Length -gt (4 * 1024 * 1024)) { throw 'Unexpected physical PowerShell attestation image' }
  $approvedSidPwshSha = (Get-FileHash -LiteralPath $sidPwsh.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($approvedSidPwshSha -cnotmatch '^[a-f0-9]{64}$') { throw 'Missing physical PowerShell attestation digest' }
  Write-Output 'Native receipt: one official Node 22 cache binary verified before installing the stock daemon'
  $phase = 'official MSI'
  $suffix = ([guid]::NewGuid()).ToString('N').Substring(0,10)
  $outer = Join-Path $env:RUNNER_TEMP ('comgu-native-' + $suffix)
  $null = New-Item -Path $outer -ItemType Directory
  $Scratch = Join-Path $outer 'fixture'
  $null = New-Item -Path $Scratch -ItemType Directory
  $phase = 'stage real disposable Electron archive before daemon installation'
  & $approvedNode (Join-Path $PSScriptRoot 'qa-stage-localapi-electron.mjs') $outer ($arch.ToLowerInvariant())
  if ($LASTEXITCODE -ne 0) { throw 'Could not stage real Electron fixture' }
  $electron = Join-Path $outer 'native-electron\ComGu-QA-Native.exe'
  $electronSha = (Get-FileHash -LiteralPath $electron -Algorithm SHA256).Hash.ToLowerInvariant()
  $trialHelper = Join-Path $outer 'native-electron\resources\tailscale-localapi\comgu-tailscale-localapi.exe'
  if ((Get-FileHash -LiteralPath $trialHelper -Algorithm SHA256).Hash.ToLowerInvariant() -cne $env:COMGU_QA_EXPECT_HELPER_SHA256) {
    throw 'Staged fixture helper did not match reserved exact bytes'
  }
  $phase = 'official MSI'
  $msi = Join-Path $outer 'tailscale.msi'
  $platform = if ($arch -ceq 'X64') { 'amd64' } else { 'arm64' }
  $sha = if ($arch -ceq 'X64') {'9b7bef47bc3b6eb717118fc591413321eb0737c59b801c5347ec71dd25cab38b'}
    else {'a1eee062b29e7cb4464e212d29aa7f2c7dad526ba2ac710d1d8070515e0b0e99'}
  Invoke-WebRequest -Uri ("https://pkgs.tailscale.com/stable/tailscale-setup-1.106.6-$platform.msi") -MaximumRedirection 2 -TimeoutSec 90 -OutFile $msi
  if ((Get-FileHash -LiteralPath $msi -Algorithm SHA256).Hash.ToLowerInvariant() -cne $sha) { throw 'Wrong MSI bytes' }
  $sig = Get-AuthenticodeSignature -LiteralPath $msi
  if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.GetNameInfo('SimpleName',$false) -notmatch '^Tailscale,? Inc\.?$') {
    throw 'Missing valid Tailscale signature'
  }

  Write-Output 'Native receipt: official 1.106.6 MSI hash and Authenticode verified'
  $phase = 'launch fixture controller'
  $controlExe = Join-Path $env:RUNNER_TEMP 'comgu-testcontrol.exe'
  $controller = Start-Process -FilePath $controlExe -ArgumentList ('"' + "$Scratch\control.json" + '"') -WindowStyle Hidden -PassThru
  $url = $null
  for ($i = 0; $i -lt 40 -and !$url; $i++) {
    if ($controller.HasExited) { throw 'Controller stopped' }
    if (Test-Path -LiteralPath "$Scratch\control.json") {
      $phase = 'validate fixture HTTP readiness'
      try { $url = ControlUrl "$Scratch\control.json" } catch {
        if ($_.Exception.Message -in @('Not the local controller','Unknown loopback controller')) { throw }
      }
    }
    if (!$url) { Start-Sleep -Milliseconds 250 }
  }
  if (!$url) { throw 'Controller did not answer readiness' }
  Write-Output 'Native receipt: local fixture answered HTTP readiness'
  $phase = 'fence egress: verify active firewall profiles'
  $profiles = @(Get-NetFirewallProfile -PolicyStore ActiveStore -ErrorAction Stop)
  if ($profiles.Count -ne 3 -or @(@($profiles) | Where-Object {$_.Enabled.ToString() -cne 'True'}).Count) {
    throw 'Firewall profiles are not all active; no global policy changes or daemon installation'
  }
  # Both disposable Windows types accepted and independently read back this
  # equivalent spelling in diagnostic 49632986097. The prior ::/0 fails
  # through NetSecurity with E_INVALIDARG; each IPv6 /1 is necessary.
  $fence = @('0.0.0.0/2','64.0.0.0/3','96.0.0.0/4','112.0.0.0/5','120.0.0.0/6','124.0.0.0/7',
    '126.0.0.0/8','128.0.0.0/1','::/1','8000::/1')
  $expectedFence = '32:0-2130706431|32:2147483648-4294967295|128:0-340282366920938463463374607431768211455'
  if ((RangeSet $fence) -cne $expectedFence) { throw 'Fence must cover all IPv6 and exactly the non-loopback IPv4 universe' }
  foreach ($item in @(@{Role='daemon'; Path=$daemon}, @{Role='cli'; Path=$ts},
    @{Role='ui'; Path=(Join-Path $dir 'tailscale-ipn.exe')})) {
    $role = $item.Role
    $bin = $item.Path
    $phase = "fence egress: $role create"
    $rule = @{
      Name = "ComGuNative-$suffix-" + (Split-Path $bin -Leaf)
      DisplayName = 'ComGu disposable native QA: prevent real network access'
      Direction = 'Outbound'
      Action = 'Block'
      Program = $bin
      RemoteAddress = $fence
      Profile = 'Any'
    }
    $null = New-NetFirewallRule @rule -ErrorAction Stop
    $phase = "fence egress: $role active rule"
    $active = @(Get-NetFirewallRule -PolicyStore ActiveStore -Name $rule.Name -ErrorAction Stop)
    if ($active.Count -ne 1 -or $active[0].Direction.ToString() -cne 'Outbound' -or
        $active[0].Action.ToString() -cne 'Block' -or $active[0].Enabled.ToString() -cne 'True' -or
        $active[0].Profile.ToString() -cne 'Any') { throw 'Missing exact active block' }
    $phase = "fence egress: $role application filter"
    $app = @($active[0] | Get-NetFirewallApplicationFilter -ErrorAction Stop)
    if ($app.Count -ne 1 -or $app[0].Program -ine $bin) { throw 'Active block path differs' }
    $phase = "fence egress: $role address filter"
    $addr = @($active[0] | Get-NetFirewallAddressFilter -ErrorAction Stop)
    if ($addr.Count -ne 1 -or !$addr[0].RemoteAddress -or (RangeSet $addr[0].RemoteAddress) -cne $expectedFence) {
      throw 'Active block covers a different address set'
    }
    Write-Output ("Native receipt: " + $role + " egress program and non-loopback address set verified")
  }
  $phase = 'fence egress: final effective firewall profiles'
  $profiles = @(Get-NetFirewallProfile -PolicyStore ActiveStore -ErrorAction Stop)
  if ($profiles.Count -ne 3 -or @(@($profiles) | Where-Object {$_.Enabled.ToString() -cne 'True'}).Count) {
    throw 'Firewall profiles changed after rule verification; no daemon installation'
  }
  Write-Output 'Native receipt: all exact daemon binaries blocked from non-loopback under all enabled profiles'
  $phase = 'install official MSI'
  # Known local login-server is selected only by the fixture child, not a global VPN migration.
  $args = '/i "' + $msi + '" /qn /norestart TS_NOLAUNCH=1 TS_WINUI=0 TS_INSTALLUPDATES=never'
  $setup = Start-Process -FilePath "$env:SystemRoot\System32\msiexec.exe" -ArgumentList $args -WindowStyle Hidden -PassThru
  if (!$setup.WaitForExit(90000)) { throw 'Official MSI install deadline' }
  Write-Output ('Native receipt: MSI exit ' + $setup.ExitCode)
  if ($setup.ExitCode -ne 0) { throw 'Official MSI failure' }
  $installed = $true
  $phase = 'validate official service executable'
  $service = Get-CimInstance -ClassName Win32_Service -Filter "Name='Tailscale'"
  if (!$service -or $service.PathName -notmatch ('^"?' + [regex]::Escape($daemon) + '(?:"| |$)')) {
    throw 'Unexpected Windows service executable'
  }
  $phase = 'wait for official service readiness'
  $nativeSvc = Get-Service -Name Tailscale
  if ($nativeSvc.Status -eq 'Stopped') { Start-Service -InputObject $nativeSvc }
  $nativeSvc.WaitForStatus('Running',[TimeSpan]::FromSeconds(15))
  Write-Output 'Native receipt: signed Windows daemon service running'
  # Pin the CLI from the already verified signed MSI for the optional read-only comparison.
  $approvedStockStatusSha = $null
  try { $approvedStockStatusSha = (Get-FileHash -LiteralPath $ts -Algorithm SHA256).Hash.ToLowerInvariant() } catch {}

  $phase = 'create Windows standard account'
  $password = ConvertTo-SecureString (([guid]::NewGuid()).ToString('N') + 'Aa!2') -AsPlainText -Force
  $name = 'ComGuQ' + $suffix
  $user = New-LocalUser -Name $name -Password $password -Description 'Disposable ComGu regression test'
  if (-not (Get-LocalGroupMember -SID 'S-1-5-32-545' | Where-Object {[string]$_.SID -eq [string]$user.SID})) {
    Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $user
  }
  $Sid = $user.SID.Value
  foreach ($access in @(@($repo,'M'),@($outer,'RX'),@($Scratch,'M'))) {
    $null = & "$env:SystemRoot\System32\icacls.exe" $access[0] /grant ("*$($Sid):(OI)(CI)" + $access[1]) /Q
    if ($LASTEXITCODE -ne 0) { throw 'Could not limit fixture user file access' }
  }

  # Grant writes only to the one disposable helper copy so negatives can swap
  # bytes; stock Windows service, protected pipe, archive pin and tools are unchanged.
  $null = & "$env:SystemRoot\System32\icacls.exe" $trialHelper /grant ("*${Sid}:(W)") /Q
  if ($LASTEXITCODE -ne 0) { throw 'Could not restrict mutable helper fixture to the intended ordinary SID' }
  Write-Output 'Native receipt: standard account and ephemeral checkout ACLs ready'
  $phase = 'verify disposable Windows Secondary Logon availability'
  $secondary = Get-Service -Name seclogon
  if ($secondary.StartType -eq 'Disabled') { throw 'Secondary Logon disabled' }
  if ($secondary.Status -eq 'Stopped') { Start-Service -InputObject $secondary }
  $secondary.WaitForStatus('Running',[TimeSpan]::FromSeconds(10))
  Write-Output 'Native receipt: Secondary Logon present before ordinary-user test'
  $phase = 'launch actual Windows standard-token child'
  $psi = [Diagnostics.ProcessStartInfo]::new($approvedPowerShell)
  $psi.UserName = $name
  $psi.Domain = '.'
  $psi.Password = $password
  $psi.LoadUserProfile = $true
  $psi.WorkingDirectory = $repo
  $psi.UseShellExecute = $false
  $psi.RedirectStandardInput = $true
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  $psi.Environment.Clear()
  foreach ($k in @('SystemRoot','windir','SystemDrive','ProgramData','ProgramFiles','ProgramW6432','COMSPEC','PATH',
    'RUNNER_TEMP','RUNNER_ARCH','RUNNER_ENVIRONMENT','COMGU_STAGE_413_SOURCE_SHA','GITHUB_ACTIONS','GITHUB_REPOSITORY','GITHUB_REPOSITORY_ID',
    'GITHUB_REF','GITHUB_EVENT_NAME','GITHUB_RUN_ATTEMPT','GITHUB_ACTOR','GITHUB_TRIGGERING_ACTOR')) {
    if (Test-Path -LiteralPath ("Env:" + $k)) { $psi.Environment[$k] = [Environment]::GetEnvironmentVariable($k) }
  }
  # Credentials, GitHub tokens, workflow env commands and customer profiles are not inherited.
  if ($approvedStockStatusSha -cmatch '^[a-f0-9]{64}$') {
    $psi.Environment['COMGU_QA_STOCK_STATUS_CLI'] = $ts
    $psi.Environment['COMGU_QA_STOCK_STATUS_SHA256'] = $approvedStockStatusSha
  }
  $psi.Environment['COMGU_QA_NATIVE_REPO'] = $repo
  $psi.Environment['COMGU_QA_NATIVE_ELECTRON'] = $electron
  $psi.Environment['COMGU_QA_NATIVE_ELECTRON_SHA256'] = $electronSha
  $psi.Environment['COMGU_QA_LOCALAPI_RESOURCES'] = (Join-Path $outer 'native-electron\resources')
  $psi.Environment['COMGU_QA_LOCALAPI_SHA256'] = $env:COMGU_QA_EXPECT_HELPER_SHA256
  $psi.Environment['COMGU_QA_LOCALAPI_PIN_SHA256'] = $env:COMGU_QA_EXPECT_PIN_SHA256
  if ($arch -ceq 'ARM64') { $psi.Environment['COMGU_QA_LOCALAPI_X64_SHA256'] = $env:COMGU_QA_LOCALAPI_X64_SHA256 }
  $psi.Environment['COMGU_QA_SID'] = $Sid
  $psi.Environment['COMGU_QA_SID_PWSH_SHA256'] = $approvedSidPwshSha
  $psi.Environment['COMGU_QA_NODE'] = $approvedNode
  $psi.Environment['COMGU_QA_NODE_SHA256'] = $approvedNodeSha
  $psi.Environment['COMGU_QA_LOGIN_SHA256'] = '237edf982ef97bb614e6785d810290ce96eac57b17de05b9d813ae61f5341ca7'
  foreach ($arg in @('-NoLogo','-NoProfile','-NonInteractive','-File',$PSCommandPath,
    '-Standard','-Scratch',$Scratch,'-Sid',$Sid)) { $psi.ArgumentList.Add($arg) }
  $child = [Diagnostics.Process]::Start($psi)
  $child.StandardInput.Close()
  Write-Output 'Native receipt: standard-token process launched'
  $phase = 'await native standard-token assertions and cleanup'
  $capture = Read-QaBoundedProcess $child 405
  if ($capture.Code -cne 'complete') {
    $diagnostic = switch -CaseSensitive ($capture.Code) {
      'deadline' { 'standard-child-process-timeout' }
      'limit' { 'standard-child-output-limit' }
      default { 'standard-child-output-unavailable' }
    }
    Write-QaNodeCode $diagnostic
    throw 'Ordinary Windows child output was unavailable or exceeded its bound'
  }
  $lines = @([regex]::Split([regex]::Replace($capture.Out,'\x1b\[[0-?]*[ -/]*[@-~]',''),'\r?\n') |
    ForEach-Object { $_.Trim() } | Where-Object { $_ })
  $safe = @($lines | Where-Object { $_ -cmatch '^(Native receipt: (ordinary SID (owned the synthetic daemon profile|reached the local controller)|real Electron exit zero and fresh nonce verified|protected LocalAPI through packaged-shape Electron and real process/patch Activity checked as standard SID|synthetic-only profile logged out)|Native Electron boot: (bootstrap-entered|fixture-loaded|electron-ready|sid-check-start|sid-check-passed|repo-check-start|repo-check-passed|stock-check-start|stock-check-passed|assertions-passed|completion-written|fixture-load-module|fixture-load-permission|fixture-load-other|app-gate-failed)|Native LocalAPI gate: (standard-sid|helper-bound|wrong-pe-no-spawn|changed-sha-no-spawn|helper-restored|empty-get|seed-post|raw-get-nonempty|decline-unchanged|private-unchanged|invalidated-proof|exact-three-mounts|stale-412|sibling-cleanup)|Native login gate: (module-entered|backend-ready|ordinary-login-required|cli-starting|cli-succeeded|telemetry-relay-bound|owned-running-dns|admission-refused|controller-not-clean|pipe-deadline|backend-deadline|pipe-denied|server-unexpected|actor-denied|status-invalid|not-a-clean-profile|profile-unexpected|cli-launch-failed|cli-output-limit|cli-timeout|cli-permission|cli-preferences|cli-nonzero|telemetry-no-node|telemetry-wrong-node|telemetry-registered-no-map|telemetry-mapped-no-relay|telemetry-invalid|post-unavailable|post-interactive-auth|post-running|post-starting|post-needs-login|post-other-state|post-dns-mismatch|probe-error|status-http-401|status-http-403|direct-status-refused|stock-status-unverified-binary|stock-status-launch-failed|stock-status-timeout|stock-status-output-limit|stock-status-read-denied-or-failed|stock-status-unexpected-stderr|stock-status-invalid|stock-status-readable-clean|stock-status-readable-other)|Fixture failed: (synthetic controller attestation|protected pipe and synthetic login|native checks|native Activity checks))$' -or ($_.StartsWith($qaBootPrefix,[StringComparison]::Ordinal) -and $_.Substring($qaBootPrefix.Length) -cin $sidBootFailures) -or ($_.StartsWith($qaNodePrefix,[StringComparison]::Ordinal) -and $_.Substring($qaNodePrefix.Length) -cin $qaNodeCodes) })
  $safe | Write-Output
  if ($capture.Err.Trim()) {
    Write-QaNodeCode 'standard-child-stderr-detected'
    throw 'Ordinary Windows host emitted unclassified stderr'
  }
  if ($safe.Count -ne $lines.Count) {
    Write-QaNodeCode 'standard-child-stdout-invalid'
    throw 'Ordinary Windows host emitted an unrecognized stdout record'
  }
  $gates = @('standard-sid','helper-bound')
  if ($arch -ceq 'ARM64') { $gates += 'wrong-pe-no-spawn' }
  $gates += @('changed-sha-no-spawn','helper-restored','empty-get','seed-post','raw-get-nonempty','decline-unchanged','private-unchanged','invalidated-proof','exact-three-mounts','stale-412','sibling-cleanup')
  $expected = @(
    'Native receipt: ordinary SID reached the local controller'
    ($qaNodePrefix + 'node-runtime-attested')
    $qaLoginPass | ForEach-Object { $qaLoginPrefix + $_ }
    'Native receipt: ordinary SID owned the synthetic daemon profile'
    'Native receipt: real Electron exit zero and fresh nonce verified'
    'Native receipt: protected LocalAPI through packaged-shape Electron and real process/patch Activity checked as standard SID'
    $expectedBoot | ForEach-Object { 'Native Electron boot: ' + $_ }
    $gates | ForEach-Object { 'Native LocalAPI gate: ' + $_ }
    'Native receipt: synthetic-only profile logged out'
  )
  if ($capture.Exit -ne 0 -or ($safe -join '|') -cne ($expected -join '|')) {
    throw 'Missing, extra, or reordered ordinary Windows success/cleanup receipt'
  }
  if ((Get-FileHash -LiteralPath $trialHelper -Algorithm SHA256).Hash.ToLowerInvariant() -cne $env:COMGU_QA_EXPECT_HELPER_SHA256) {
    throw 'Original exact helper did not survive the fixture-only negative'
  }
  Write-Output 'PASS Windows standard-user packaged-shape Electron LocalAPI, no-spawn negatives, 443 reservation/decline/412 and real Activity. Not live Funnel, zrok, Gemini, or native consent.'
} catch {
  if ($phase.StartsWith('fence egress: ',[StringComparison]::Ordinal)) {
    FenceFailure 'qualification-egress' $phase $_
  }
  throw ('Native QA stopped at: ' + $phase + '. No public test route was opened.')
} finally {
  if ($child -and !$child.HasExited) { $child.Kill($true); $null = $child.WaitForExit(5000) }
  if ($installed) { Stop-Service -Name Tailscale -ErrorAction SilentlyContinue }
  # Keep outbound blocks until this VM is discarded, even when a test fails.
  if ($controller -and !$controller.HasExited) { Stop-Process -InputObject $controller }
}
