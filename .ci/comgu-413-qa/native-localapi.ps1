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
if ($Standard) {
  if ($admin -or $id.IsSystem -or $id.User.Value -cne $Sid -or $Sid -cne $env:COMGU_QA_SID -or
      (Split-Path (Split-Path $Scratch -Parent) -Parent) -ine $env:RUNNER_TEMP) { throw 'Not the expected fixture user' }
  $phase = 'synthetic controller attestation'
  $registered = $false
  try {
    $url = ControlUrl "$Scratch\control.json"
    Write-Output 'Native receipt: ordinary SID reached the local controller'
    $phase = 'protected pipe and synthetic login'
    & $env:COMGU_QA_NODE (Join-Path $PSScriptRoot 'qa-native-login.mjs') $url
    if ($LASTEXITCODE -ne 0) { throw 'Protected pipe/login probe failed' }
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
    & $env:COMGU_QA_NODE node_modules\vitest\vitest.mjs run test\gemini-native-localapi-ci.test.ts test\device-activity.test.ts --maxWorkers=1 --reporter=json --outputFile="$report"
    if ($LASTEXITCODE -ne 0) { throw 'Native checks failed' }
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
  $expectedMarker = '[stage-full-release-public-4.1.3-one-shot-dispatch-recovery]'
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
  $graphVerified = $env:COMGU_STAGE_413_GRAPH_VERIFIED_PRIOR
  $graphFailed = $env:COMGU_STAGE_413_GRAPH_NTFS_PRIOR
  $toolchain = $env:COMGU_STAGE_413_TOOLCHAIN_PRIOR
  $combined = $env:COMGU_STAGE_413_COMBINED_PRIOR
  $sourceParent = $env:COMGU_STAGE_413_PARENT
  $chain = @(
    @{ Ref = $priorQA; Parents = $graphVerified; Tree = $env:COMGU_STAGE_413_PRIOR_QA_TREE }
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
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  $psi.Environment.Clear()
  foreach ($k in @('SystemRoot','windir','SystemDrive','ProgramData','ProgramFiles','ProgramW6432','COMSPEC','PATH',
    'RUNNER_TEMP','RUNNER_ARCH','RUNNER_ENVIRONMENT','COMGU_STAGE_413_SOURCE_SHA','GITHUB_ACTIONS','GITHUB_REPOSITORY','GITHUB_REPOSITORY_ID',
    'GITHUB_REF','GITHUB_EVENT_NAME','GITHUB_RUN_ATTEMPT','GITHUB_ACTOR','GITHUB_TRIGGERING_ACTOR')) {
    if (Test-Path -LiteralPath ("Env:" + $k)) { $psi.Environment[$k] = [Environment]::GetEnvironmentVariable($k) }
  }
  # Credentials, GitHub tokens, workflow env commands and customer profiles are not inherited.
  $psi.Environment['COMGU_QA_SID'] = $Sid
  $psi.Environment['COMGU_QA_NODE'] = $approvedNode
  foreach ($arg in @('-NoLogo','-NoProfile','-NonInteractive','-File',$PSCommandPath,
    '-Standard','-Scratch',$Scratch,'-Sid',$Sid)) { $psi.ArgumentList.Add($arg) }
  $child = [Diagnostics.Process]::Start($psi)
  Write-Output 'Native receipt: standard-token process launched'
  $out = $child.StandardOutput.ReadToEndAsync()
  $err = $child.StandardError.ReadToEndAsync()
  $phase = 'await native standard-token assertions and cleanup'
  if (!$child.WaitForExit(300000)) { throw 'Standard-user deadline' }
  $lines = [regex]::Split([regex]::Replace($out.GetAwaiter().GetResult(),'\x1b\[[0-?]*[ -/]*[@-~]',''),'\r?\n')
  $safe = @($lines.Trim() | Where-Object { $_ -cmatch '^(Native receipt: (ordinary SID (owned the synthetic daemon profile|reached the local controller)|protected LocalAPI and real process/patch Activity checked as standard SID|synthetic-only profile logged out)|Native LocalAPI gate: (standard-sid|empty-get|seed-post|decline-unchanged|private-unchanged|invalidated-proof|exact-three-mounts|stale-412|sibling-cleanup)|Native login gate: (backend-ready|ordinary-login-required|cli-starting|cli-succeeded|telemetry-relay-bound|owned-running-dns|admission-refused|controller-not-clean|pipe-deadline|backend-deadline|pipe-denied|server-unexpected|actor-denied|status-invalid|not-a-clean-profile|profile-unexpected|cli-launch-failed|cli-output-limit|cli-timeout|cli-permission|cli-preferences|cli-nonzero|telemetry-no-node|telemetry-wrong-node|telemetry-registered-no-map|telemetry-mapped-no-relay|telemetry-invalid|post-unavailable|post-interactive-auth|post-running|post-starting|post-needs-login|post-other-state|post-dns-mismatch|probe-error)|Fixture failed: (synthetic controller attestation|protected pipe and synthetic login|native checks))$' })
  $safe | Write-Output
  $prefix = 'Native login gate: '
  $setupExpected = @('backend-ready', 'ordinary-login-required', 'cli-starting', 'cli-succeeded', 'telemetry-relay-bound', 'owned-running-dns')
  $setupSeen = @($safe | Where-Object {$_.StartsWith($prefix,[StringComparison]::Ordinal)} |
    ForEach-Object {$_.Substring($prefix.Length)})
  if (($setupSeen -join '|') -cne ($setupExpected -join '|')) { throw 'Protected pipe/local relay receipts missing or reordered' }
  $gates = @('standard-sid','empty-get','seed-post','decline-unchanged','private-unchanged','invalidated-proof','exact-three-mounts','stale-412','sibling-cleanup')
  $observed = @($safe | Where-Object { $_.StartsWith('Native LocalAPI gate: ',[StringComparison]::Ordinal) } | ForEach-Object { $_.Substring(22) })
  if (($observed -join '|') -cne ($gates -join '|') -or $child.ExitCode -ne 0 -or $safe -cnotcontains 'Native receipt: ordinary SID owned the synthetic daemon profile' -or
      $safe -cnotcontains 'Native receipt: protected LocalAPI and real process/patch Activity checked as standard SID' -or
      $safe -cnotcontains 'Native receipt: synthetic-only profile logged out') {
    throw 'Non-admin test or teardown missed a required receipt'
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
