param([switch]$Standard, [string]$Scratch, [string]$Sid)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$ProgressPreference = 'SilentlyContinue'
$branch = 'refs/heads/candidate/gemini-activity-v4.1.3-qa'
$base = 'e73e5ddfc7a42c5815d83aa1e4b3a146d2f2cfd9'
$parent = 'c92c7b1c7f5443524ef9324fc88c6cbb9f9c12e9'
$expectedMarker = '[diagnose-comgu-4.1.3-x64-activity-guarded-child-once]'
try {
  if (!$IsWindows -or $env:RUNNER_ARCH -cne 'X64' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
      $env:GITHUB_JOB -cne 'activity-only' -or $env:GITHUB_ACTIONS -cne 'true' -or
      $env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or $env:GITHUB_REPOSITORY_ID -cne '1350683466' -or
      $env:GITHUB_REF -cne $branch -or $env:GITHUB_EVENT_NAME -cne 'push' -or $env:GITHUB_RUN_ATTEMPT -cne '1' -or
      $env:GITHUB_ACTOR -cne 'Tanaboonnnnn' -or $env:GITHUB_ACTOR_ID -cne '160036858' -or
      $env:GITHUB_TRIGGERING_ACTOR -cne 'Tanaboonnnnn' -or $env:COMGU_STAGE_413_SOURCE_SHA -cne $base) {
    throw 'Not an admitted disposable host'
  }
  $tool = Join-Path $PSScriptRoot 'qa-toolchain.ps1'
  $toolItem = Get-Item -LiteralPath $tool
  if ($toolItem.PSIsContainer -or $toolItem.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
      (Get-FileHash -LiteralPath $tool -Algorithm SHA256).Hash.ToLowerInvariant() -cne 'baaf1852137364fecc40086892a89ec454f4b112f9c5bd7c647c2e35f6df9771') {
    throw 'Wrong tool selector bytes'
  }
  . $tool
  $approvedPowerShell = Resolve-QaPowerShell
  if ([Environment]::ProcessPath -ine $approvedPowerShell) { throw 'Wrong selected PowerShell process' }
  $id = [Security.Principal.WindowsIdentity]::GetCurrent()
  $admin = [Security.Principal.WindowsPrincipal]::new($id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
  $repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
} catch {
  Write-Output 'Activity only diagnostic: host-admission'
  exit 1
}

$qaNodePrefix = 'Activity only diagnostic: '
$qaNodeCodes = @(
  'node-binary-unavailable',
  'node-binary-identity-mismatch',
  'node-start-refused',
  'node-start-missing',
  'node-start-denied',
  'node-start-invalid-handle',
  'node-start-format',
  'node-start-elevation',
  'node-start-policy',
  'node-start-undetermined',
  'node-process-timeout',
  'node-output-limit',
  'node-output-unavailable',
  'node-runtime-stderr',
  'node-runtime-exit',
  'node-runtime-receipt-invalid',
  'node-runtime-attested',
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

function Get-QaActivityErrorMarker([string]$Captured) {
  # These small fixed phrases select an enum only. Never emit messages, stderr,
  # process arguments, assertion values, paths, test titles, or the JSON file.
  if ($Captured -cmatch '\b(?:ERR_DLOPEN_FAILED|ERR_UNKNOWN_BUILTIN_MODULE|NODE_MODULE_VERSION)\b') { return 'activity-native-marker' }
  if ($Captured -cmatch '\b(?:EACCES|EPERM|UV_EACCES)\b') { return 'activity-access-marker' }
  if ($Captured -cmatch '\b(?:MODULE_NOT_FOUND|ERR_MODULE_NOT_FOUND|ERR_UNKNOWN_FILE_EXTENSION)\b') { return 'activity-module-marker' }
  if ($Captured -match '(?:failed to load config|error during startup|failed to resolve entry)') { return 'activity-config-marker' }
  return 'activity-report-missing'
}

function Assert-QaScratch([string]$Folder) {
  $runner = [IO.Path]::GetFullPath($env:RUNNER_TEMP)
  $outer = Split-Path $Folder -Parent
  if (![IO.Path]::IsPathFullyQualified($Folder) -or
      [IO.Path]::GetFullPath($Folder) -ine $Folder -or (Split-Path $Folder -Leaf) -cne 'writable' -or
      (Split-Path $outer -Parent) -ine $runner -or (Split-Path $outer -Leaf) -cnotmatch '^comgu-activity-[0-9a-f]{10}$') {
    throw 'Wrong dedicated test scratch'
  }
  foreach ($path in @($runner,$outer,$Folder)) {
    $item = Get-Item -LiteralPath $path
    if (!$item.PSIsContainer -or $item.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
      throw 'Wrong scratch type'
    }
  }
}
if ($Standard) {
  $phase = 'ordinary-identity'
  try {
    if ($admin -or $id.IsSystem -or $Sid -cnotmatch '^S-1-5-21-(?:[0-9]{1,10}-){3}[0-9]{1,10}$' -or
        $id.User.Value -cne $Sid -or $Sid -cne $env:COMGU_QA_SID -or $repo -ine $env:COMGU_QA_NATIVE_REPO) {
      throw 'Wrong ordinary user'
    }
    Assert-QaScratch $Scratch
    if ($env:COMGU_QA_PWSH_SHA256 -cnotmatch '^[a-f0-9]{64}$' -or
        (Get-FileHash -LiteralPath $approvedPowerShell -Algorithm SHA256).Hash.ToLowerInvariant() -cne $env:COMGU_QA_PWSH_SHA256) {
      throw 'Child PowerShell did not match the pinned ordinary-SID launcher'
    }
    Write-Output 'Activity only receipt: actual separate ordinary Windows SID'
    $phase = 'ordinary-node'
    Assert-QaPinnedFile $env:COMGU_QA_NODE $env:COMGU_QA_NODE_SHA256 'node-binary-unavailable' 'node-binary-identity-mismatch'
    $identityProbe = 'const fs=require("node:fs");const p=process.argv[1];if(process.platform!=="win32"||process.arch.toUpperCase()!==process.env.RUNNER_ARCH||process.versions.node!=="22.24.0"||fs.realpathSync(p).toLowerCase()!==fs.realpathSync(process.execPath).toLowerCase())process.exit(17);console.log("comgu-node-runtime-ok");'
    $runtime = Invoke-QaBoundedExecutable -Executable $env:COMGU_QA_NODE -Argv @('-e',$identityProbe,$env:COMGU_QA_NODE) -Seconds 12
    Assert-QaNodeCapture $runtime
    if ($runtime.Err.Trim()) { Write-QaNodeCode 'node-runtime-stderr'; throw 'Unexpected stderr during runtime attestation' }
    if ($runtime.Exit -ne 0) { Write-QaNodeCode 'node-runtime-exit'; throw 'Ordinary-SID runtime attestation failed' }
    if ($runtime.Out -cnotmatch '\Acomgu-node-runtime-ok\r?\n\z') {
      Write-QaNodeCode 'node-runtime-receipt-invalid'
      throw 'Ordinary-SID runtime did not emit one exact receipt'
    }
    Write-QaNodeCode 'node-runtime-attested'
    $phase = 'ordinary-activity'
    $env:COMGU_TEST_LOCAL_FETCH = '1'
    $report = Join-Path $Scratch 'native-result.json'
    $activityOriginal = Join-Path $repo 'test\device-activity.test.ts'
    $activityCopy = Join-Path $repo 'test\device-activity-native-qa.test.ts'
    try {
      $origInfo = Get-Item -LiteralPath $activityOriginal -ErrorAction Stop
      $copyInfo = Get-Item -LiteralPath $activityCopy -ErrorAction Stop
      if ($origInfo.PSIsContainer -or $copyInfo.PSIsContainer -or
          $origInfo.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
          $copyInfo.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
          $origInfo.Length -ne 8389 -or $copyInfo.Length -ne 21353 -or (Test-Path -LiteralPath $report) -or
          (Get-FileHash -LiteralPath $activityOriginal -Algorithm SHA256).Hash.ToLowerInvariant() -cne 'cbbe50099b987afd8b7ad763c43eea231eb18b10636489d5ede6b9a2387bffb7' -or
          (Get-FileHash -LiteralPath $activityCopy -Algorithm SHA256).Hash.ToLowerInvariant() -cne '77f90ad83395f5d6e705ae2511f8235afc6cafdc769069a036a4ce91b80f9e65') {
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
    Assert-QaPinnedFile $activityReader 'ac9af95a0291bf15bebd7a032ba6d6840a12b1a10ea3823ddcdd9b2bef74e884' 'activity-classifier-failed' 'activity-classifier-failed'
    $classified = Invoke-QaBoundedExecutable -Executable $env:COMGU_QA_NODE -Argv @($activityReader,'read',$report,$Scratch,$activityCopy,([string]$nativeTests.Exit)) -Seconds 10
    if ($classified.Code -cne 'complete' -or $classified.Err.Trim() -or
        $classified.Out -cnotmatch '\Aactivity-[a-z-]+(?:,activity-[a-z-]+){0,5}\r?\n\z') {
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
    Write-Output 'Activity only receipt: all 15 real checks passed under ordinary Windows SID'
    exit 0
  } catch {
    Write-Output ('Activity only failed: ' + $phase)
    exit 1
  }
}

$phase = 'admin-admission'
$child = $null
$password = $null
$exitCode = 1
try {
  if (!$admin -or $id.IsSystem -or $Scratch -or $Sid -or $repo -ine (Resolve-Path -LiteralPath $env:GITHUB_WORKSPACE).Path -or
      $env:GITHUB_SHA -cnotmatch '^[a-f0-9]{40}$' -or $env:COMGU_STAGE_413_PRIOR_QA_SHA -cne $parent -or
      $env:COMGU_STAGE_413_MARKER -cne $expectedMarker) { throw 'Unexpected admin coordinator context' }
  $event = Get-Content -Raw -LiteralPath $env:GITHUB_EVENT_PATH | ConvertFrom-Json
  if ($event.before -cne $parent -or $event.after -cne $env:GITHUB_SHA -or $event.head_commit.id -cne $env:GITHUB_SHA -or
      $event.ref -cne $branch -or $event.repository.id -ne 1350683466 -or $event.sender.id -ne 160036858 -or
      $event.created -ne $false -or $event.deleted -ne $false -or $event.forced -ne $false -or
      @($event.commits).Count -ne 1 -or $event.commits[0].id -cne $env:GITHUB_SHA -or
      !$event.head_commit.message.EndsWith($expectedMarker, [StringComparison]::Ordinal)) { throw 'Unexpected exact push event' }
  $detached = @(& git rev-parse HEAD 2>$null)
  if ($LASTEXITCODE -ne 0 -or $detached.Count -ne 1 -or $detached[0] -cne $base) { throw 'Wrong frozen checkout' }
  $tree = @(& git rev-parse 'HEAD^{tree}' 2>$null)
  if ($LASTEXITCODE -ne 0 -or $tree.Count -ne 1 -or $tree[0] -cne 'ef09987cfdb4cfa7c59d3d869fc9588e1ca88025') { throw 'Wrong frozen product tree' }
  $headParents = @(& git show -s --format=%P $env:GITHUB_SHA 2>$null)
  if ($LASTEXITCODE -ne 0 -or $headParents.Count -ne 1 -or $headParents[0] -cne $parent) { throw 'Wrong QA ancestry' }
  Write-Output 'Activity runner receipt: exact disposable admission and frozen product'

  $phase = 'admin-node'
  $approvedNode = Resolve-QaNode
  $nodeIdentity = & $approvedNode -p 'process.versions.node' 2>$null
  if ($LASTEXITCODE -ne 0 -or $nodeIdentity -cne '22.24.0') { throw 'Unexpected locked Node version' }
  $approvedNodeSha = (Get-FileHash -LiteralPath $approvedNode -Algorithm SHA256).Hash.ToLowerInvariant()
  $approvedPowerShellSha = (Get-FileHash -LiteralPath $approvedPowerShell -Algorithm SHA256).Hash.ToLowerInvariant()
  $phase = 'admin-scratch'
  $runner = [IO.Path]::GetFullPath($env:RUNNER_TEMP)
  $folder = Get-Item -LiteralPath $runner
  if (!$folder.PSIsContainer -or $folder.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) { throw 'Unsafe runner temp' }
  $suffix = ([guid]::NewGuid()).ToString('N').Substring(0,10)
  $outer = Join-Path $runner ('comgu-activity-' + $suffix)
  if (Test-Path -LiteralPath $outer) { throw 'Unexpected existing scratch' }
  $null = New-Item -Path $outer -ItemType Directory
  $Scratch = Join-Path $outer 'writable'
  $null = New-Item -Path $Scratch -ItemType Directory
  Assert-QaScratch $Scratch

  $phase = 'admin-account'
  $name = 'ComGuA' + $suffix
  $password = ConvertTo-SecureString (([guid]::NewGuid()).ToString('N') + 'Aa!2') -AsPlainText -Force
  $user = New-LocalUser -Name $name -Password $password -Description 'Disposable ComGu Activity test'
  $Sid = [string]$user.SID
  if ($Sid -cnotmatch '^S-1-5-21-(?:[0-9]{1,10}-){3}[0-9]{1,10}$') { throw 'Invalid local test account' }
  if (-not (Get-LocalGroupMember -SID 'S-1-5-32-545' | Where-Object {[string]$_.SID -eq $Sid})) {
    Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $user
  }
  foreach ($access in @(@($repo,'M'),@($outer,'RX'),@($Scratch,'M'))) {
    $null = & "$env:SystemRoot\System32\icacls.exe" $access[0] /grant ("*$($Sid):(OI)(CI)" + $access[1]) /Q 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'Could not scope fixture ACLs' }
  }

  $phase = 'admin-secondary-logon'
  $secondary = Get-Service -Name seclogon
  if ($secondary.StartType -eq 'Disabled') { throw 'Secondary Logon disabled' }
  if ($secondary.Status -eq 'Stopped') { Start-Service -InputObject $secondary }
  $secondary.WaitForStatus('Running',[TimeSpan]::FromSeconds(10))
  $phase = 'admin-launch'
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
  foreach ($key in @('SystemRoot','windir','SystemDrive','ProgramData','ProgramFiles','ProgramW6432','COMSPEC','PATH',
    'RUNNER_TEMP','RUNNER_ARCH','RUNNER_ENVIRONMENT','COMGU_STAGE_413_SOURCE_SHA','GITHUB_ACTIONS','GITHUB_REPOSITORY','GITHUB_REPOSITORY_ID',
    'GITHUB_REF','GITHUB_EVENT_NAME','GITHUB_RUN_ATTEMPT','GITHUB_ACTOR','GITHUB_ACTOR_ID','GITHUB_TRIGGERING_ACTOR','GITHUB_JOB')) {
    if (Test-Path -LiteralPath ("Env:" + $key)) { $psi.Environment[$key] = [Environment]::GetEnvironmentVariable($key) }
  }
  # Do not pass GitHub token/commands, secrets, credentials, personal paths, or job output channels to the test SID.
  $psi.Environment['COMGU_QA_NATIVE_REPO'] = $repo
  $psi.Environment['COMGU_QA_SID'] = $Sid
  $psi.Environment['COMGU_QA_NODE'] = $approvedNode
  $psi.Environment['COMGU_QA_NODE_SHA256'] = $approvedNodeSha
  $psi.Environment['COMGU_QA_PWSH_SHA256'] = $approvedPowerShellSha
  foreach ($arg in @('-NoLogo','-NoProfile','-NonInteractive','-File',$PSCommandPath,
      '-Standard','-Scratch',$Scratch,'-Sid',$Sid)) { $psi.ArgumentList.Add($arg) }
  $child = [Diagnostics.Process]::Start($psi)
  $child.StandardInput.Close()
  Write-Output 'Activity runner receipt: isolated standard-token process launched'

  $phase = 'admin-capture'
  $capture = Read-QaBoundedProcess $child 172
  if ($capture.Code -cne 'complete' -or $capture.Err.Trim()) { throw 'Bounded child output not usable' }
  $rows = @($capture.Out -csplit '\r?\n' | Where-Object { $_ })
  $safe = @($rows | Where-Object {
    $_ -cin @('Activity only receipt: actual separate ordinary Windows SID',
      'Activity only receipt: all 15 real checks passed under ordinary Windows SID',
      'Activity only diagnostic: host-admission', 'Activity only failed: ordinary-identity',
      'Activity only failed: ordinary-node','Activity only failed: ordinary-activity') -or
      ($_.StartsWith($qaNodePrefix,[StringComparison]::Ordinal) -and $_.Substring($qaNodePrefix.Length) -cin $qaNodeCodes)
  })
  if ($safe.Count -ne $rows.Count) { throw 'Child returned a non-allowlisted record' }
  foreach ($line in $safe) { Write-Output $line }
  $phase = 'admin-exit'
  $want = @('Activity only receipt: actual separate ordinary Windows SID',
    'Activity only diagnostic: node-runtime-attested',
    'Activity only receipt: all 15 real checks passed under ordinary Windows SID')
  if ($capture.Exit -ne 0 -or ($safe -join '|') -cne ($want -join '|')) { throw 'Activity or ordinary SID proof did not pass' }
  Write-Output 'Activity-only diagnostic passed; no installer or provider qualification'
  $exitCode = 0
} catch {
  Write-Output ('Activity runner failed: ' + $phase)
} finally {
  if ($child) {
    try { if (!$child.HasExited) { $child.Kill($true); if (!$child.WaitForExit(5000)) { throw 'Child cleanup timed out' } } }
    catch { Write-Output 'Activity runner failed: admin-cleanup'; $exitCode = 1 }
    $child.Dispose()
  }
  if ($password) { $password.Dispose() }
}
exit $exitCode
