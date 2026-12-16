param([switch]$Standard, [string]$Scratch, [string]$Sid)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$branch = 'refs/heads/candidate/gemini-activity-v4.1.3-qa'
$base = $env:COMGU_STAGE_413_SOURCE_SHA
if ($base -cnotmatch '^[a-f0-9]{40}$') { throw 'Unsealed source pin' }
$arch = $env:RUNNER_ARCH
if (!$IsWindows -or $arch -cne 'ARM64' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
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
  'standard-child-output-limit', 'standard-child-output-unavailable'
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
function Invoke-QaPinnedNode([string[]]$Argv, [int]$Seconds) {
  $start = [Diagnostics.ProcessStartInfo]::new($env:COMGU_QA_NODE)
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
    $runtime = Invoke-QaPinnedNode -Argv @('-e',$identityProbe,$env:COMGU_QA_NODE) -Seconds 12
    Assert-QaNodeCapture $runtime
    if ($runtime.Err.Trim()) { Write-QaNodeCode 'node-runtime-stderr'; throw 'Unexpected stderr during runtime attestation' }
    if ($runtime.Exit -ne 0) { Write-QaNodeCode 'node-runtime-exit'; throw 'Ordinary-SID runtime attestation failed' }
    if ($runtime.Out -cnotmatch '\Acomgu-node-runtime-ok\r?\n\z') {
      Write-QaNodeCode 'node-runtime-receipt-invalid'
      throw 'Ordinary-SID runtime did not emit one exact receipt'
    }
    Write-QaNodeCode 'node-runtime-attested'
    $probe = Invoke-QaPinnedNode -Argv @($login,$url) -Seconds 100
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
    $nativeTests = Invoke-QaPinnedNode -Argv @('node_modules\vitest\vitest.mjs','run',
      'test\gemini-native-localapi-ci.test.ts','test\device-activity.test.ts','--maxWorkers=1','--reporter=json',('--outputFile=' + $report)) -Seconds 135
    Assert-QaNodeCapture $nativeTests
    if ($nativeTests.Exit -ne 0) { Write-QaNodeCode 'node-native-tests-exit'; throw 'Native checks failed' }
    $r = Get-Content -LiteralPath $report -Raw | ConvertFrom-Json
    $route = @($r.testResults | Where-Object {$_.name -match '[/\\]gemini-native-localapi-ci\.test\.ts$'})
    $device = @($r.testResults | Where-Object {$_.name -match '[/\\]device-activity\.test\.ts$'})
    if ($route.Count -ne 1 -or $device.Count -ne 1 -or $route[0].status -cne 'passed' -or $device[0].status -cne 'passed' -or
        !$r.success -or $r.numPassedTests -ne $r.numTotalTests -or $r.numFailedTests -ne 0 -or $r.numTotalTests -lt 4) {
      throw 'Required tests did not all run'
    }
    $deviceNames = @($device[0].assertionResults | Where-Object {$_.status -ceq 'passed'} | ForEach-Object {$_.title})
    foreach ($name in @('links a real shell start to a later nonzero exit even when no client polls the yielded process',
      'reports a refusal before an invalid workdir spawns anything without returning launcher details in Activity',
      'states a file change only when the patch execution has observed it, without copying the path or content')) {
      if ($deviceNames -cnotcontains $name) { throw 'Required real Activity check missing' }
    }
    Write-Output 'Native receipt: protected LocalAPI and real process/patch Activity checked as standard SID'

  } catch { Write-Output ('Fixture failed: ' + $phase); exit 1 }
  finally {
    if ($env:COMGU_QA_PHASE_FILE -and (Test-Path -LiteralPath $env:COMGU_QA_PHASE_FILE)) {
      foreach ($line in (Get-Content -LiteralPath $env:COMGU_QA_PHASE_FILE -TotalCount 10)) {
        if ($line -cmatch '^(standard-sid|empty-get|seed-post|decline-unchanged|private-unchanged|invalidated-proof|exact-three-mounts|stale-412|sibling-cleanup)$') {
          Write-Output ("Native LocalAPI gate: " + $line)
        }
      }
    }
    if ($registered) {
      $null = & $ts logout 2>&1
      if ($LASTEXITCODE -ne 0) { throw 'Synthetic logout failed' }
      Write-Output 'Native receipt: synthetic-only profile logged out'
    }
  }
  exit 0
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
  $expectedMarker = '[probe-comgu-v4.1.3-ordinary-sid-stock-status-once]'
  $shaPattern = '^[a-f0-9]{40}$'
  if ($priorQA -cnotmatch $shaPattern -or $env:GITHUB_SHA -cnotmatch $shaPattern -or $env:COMGU_STAGE_413_MARKER -cne $expectedMarker) {
    throw 'Unsealed QA predecessor, head, or recovery marker'
  }
  $e = Get-Content -LiteralPath $env:GITHUB_EVENT_PATH -Raw | ConvertFrom-Json
  if ($e.repository.id -ne 1350683466 -or $e.sender.id -ne 160036858 -or $e.before -cne $priorQA -or
      $e.after -cne $env:GITHUB_SHA -or $e.head_commit.id -cne $env:GITHUB_SHA -or $e.ref -cne $branch -or
      $e.forced -cne $false -or $e.deleted -cne $false -or $e.created -cne $false -or
      $e.commits.Length -ne 1 -or $e.commits[0].id -cne $env:GITHUB_SHA -or
      !$e.head_commit.message.EndsWith($expectedMarker, [StringComparison]::Ordinal)) {
    throw 'Expected the one reviewed same-branch recovery push'
  }
  $parentsAtHead = @(& git show -s --format=%P $env:GITHUB_SHA)
  if ($LASTEXITCODE -ne 0 -or $parentsAtHead.Count -ne 1 -or $parentsAtHead[0] -cne $priorQA) {
    throw 'Expected sole QA predecessor'
  }
  $enumPrior = $env:COMGU_STAGE_413_ENUM_PRIOR_SHA
  $previousFull = $env:COMGU_STAGE_413_PREVIOUS_FULL_SHA
  $original = $env:COMGU_STAGE_413_ORIGINAL_FULL
  $graphVerified = $env:COMGU_STAGE_413_GRAPH_VERIFIED_PRIOR
  $graphFailed = $env:COMGU_STAGE_413_GRAPH_NTFS_PRIOR
  $toolchain = $env:COMGU_STAGE_413_TOOLCHAIN_PRIOR
  $combined = $env:COMGU_STAGE_413_COMBINED_PRIOR
  $sourceParent = $env:COMGU_STAGE_413_PARENT
  $chain = @(
    @{ Ref = $priorQA; Parents = $enumPrior; Tree = $env:COMGU_STAGE_413_PRIOR_QA_TREE }
    @{ Ref = $enumPrior; Parents = $previousFull; Tree = $env:COMGU_STAGE_413_ENUM_PRIOR_TREE }
    @{ Ref = $previousFull; Parents = $original; Tree = $env:COMGU_STAGE_413_PREVIOUS_FULL_TREE }
    @{ Ref = $original; Parents = $graphVerified; Tree = $env:COMGU_STAGE_413_ORIGINAL_FULL_TREE }
    @{ Ref = $graphVerified; Parents = $graphFailed; Tree = $env:COMGU_STAGE_413_GRAPH_VERIFIED_PRIOR_TREE }
    @{ Ref = $graphFailed; Parents = $toolchain; Tree = $env:COMGU_STAGE_413_GRAPH_NTFS_PRIOR_TREE }
    @{ Ref = $toolchain; Parents = $combined; Tree = $env:COMGU_STAGE_413_TOOLCHAIN_PRIOR_TREE }
    @{ Ref = $combined; Parents = ($env:COMGU_STAGE_413_FIRST_PRIOR + ' ' + $base); Tree = $env:COMGU_STAGE_413_COMBINED_PRIOR_TREE }
    @{ Ref = $base; Parents = $sourceParent; Tree = $env:COMGU_STAGE_413_SOURCE_TREE }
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
  Write-Output 'Native receipt: one official Node 22 cache binary verified before installing the stock daemon'
  $phase = 'official MSI'
  $suffix = ([guid]::NewGuid()).ToString('N').Substring(0,10)
  $outer = Join-Path $env:RUNNER_TEMP ('comgu-native-' + $suffix)
  $null = New-Item -Path $outer -ItemType Directory
  $Scratch = Join-Path $outer 'fixture'
  $null = New-Item -Path $Scratch -ItemType Directory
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
  $psi.Environment['COMGU_QA_SID'] = $Sid
  $psi.Environment['COMGU_QA_NODE'] = $approvedNode
  $psi.Environment['COMGU_QA_NODE_SHA256'] = $approvedNodeSha
  $psi.Environment['COMGU_QA_LOGIN_SHA256'] = '4b3ca57e979535cc013a40d98237256e971e41bf31713b0ef66bf5cae208a0f9'
  foreach ($arg in @('-NoLogo','-NoProfile','-NonInteractive','-File',$PSCommandPath,
    '-Standard','-Scratch',$Scratch,'-Sid',$Sid)) { $psi.ArgumentList.Add($arg) }
  $child = [Diagnostics.Process]::Start($psi)
  $child.StandardInput.Close()
  Write-Output 'Native receipt: standard-token process launched'
  $phase = 'await native standard-token assertions and cleanup'
  $capture = Read-QaBoundedProcess $child 300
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
  $safe = @($lines | Where-Object { $_ -cmatch '^(Native receipt: (ordinary SID (owned the synthetic daemon profile|reached the local controller)|protected LocalAPI and real process/patch Activity checked as standard SID|synthetic-only profile logged out)|Native LocalAPI gate: (standard-sid|empty-get|seed-post|decline-unchanged|private-unchanged|invalidated-proof|exact-three-mounts|stale-412|sibling-cleanup)|Native login gate: (module-entered|backend-ready|ordinary-login-required|cli-starting|cli-succeeded|telemetry-relay-bound|owned-running-dns|admission-refused|controller-not-clean|pipe-deadline|backend-deadline|pipe-denied|server-unexpected|actor-denied|status-invalid|not-a-clean-profile|profile-unexpected|cli-launch-failed|cli-output-limit|cli-timeout|cli-permission|cli-preferences|cli-nonzero|telemetry-no-node|telemetry-wrong-node|telemetry-registered-no-map|telemetry-mapped-no-relay|telemetry-invalid|post-unavailable|post-interactive-auth|post-running|post-starting|post-needs-login|post-other-state|post-dns-mismatch|probe-error|status-http-401|status-http-403|direct-status-refused|stock-status-unverified-binary|stock-status-launch-failed|stock-status-timeout|stock-status-output-limit|stock-status-read-denied-or-failed|stock-status-unexpected-stderr|stock-status-invalid|stock-status-readable-clean|stock-status-readable-other)|Fixture failed: (synthetic controller attestation|protected pipe and synthetic login|native checks))$' -or ($_.StartsWith($qaNodePrefix,[StringComparison]::Ordinal) -and $_.Substring($qaNodePrefix.Length) -cin $qaNodeCodes) })
  $safe | Write-Output
  if ($capture.Err.Trim()) {
    Write-QaNodeCode 'standard-child-stderr-detected'
    throw 'Ordinary Windows host emitted unclassified stderr'
  }
  if ($safe.Count -ne $lines.Count) {
    Write-QaNodeCode 'standard-child-stdout-invalid'
    throw 'Ordinary Windows host emitted an unrecognized stdout record'
  }
  $gates = @('standard-sid','empty-get','seed-post','decline-unchanged','private-unchanged','invalidated-proof','exact-three-mounts','stale-412','sibling-cleanup')
  $expected = @(
    'Native receipt: ordinary SID reached the local controller'
    ($qaNodePrefix + 'node-runtime-attested')
    $qaLoginPass | ForEach-Object { $qaLoginPrefix + $_ }
    'Native receipt: ordinary SID owned the synthetic daemon profile'
    'Native receipt: protected LocalAPI and real process/patch Activity checked as standard SID'
    $gates | ForEach-Object { 'Native LocalAPI gate: ' + $_ }
    'Native receipt: synthetic-only profile logged out'
  )
  if ($capture.Exit -ne 0 -or ($safe -join '|') -cne ($expected -join '|')) {
    throw 'Missing, extra, or reordered ordinary Windows success/cleanup receipt'
  }
  Write-Output 'PASS Windows standard-user LocalAPI, 443 reservation/decline/412/yielded process Activity on an authenticated loopback relay and synthetic control plane. Not live Funnel, zrok, Gemini, or native consent.'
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
