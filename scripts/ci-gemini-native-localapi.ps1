param([switch]$Standard, [string]$Scratch, [string]$Sid)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$branch = 'refs/heads/candidate/gemini-localapi-v4.1.2-windows-qa'
$base = '6c0ae78610b1c7d1994d4bbdca9d3d3000728445'
if (!$IsWindows -or $env:RUNNER_ARCH -cne 'X64' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:GITHUB_ACTIONS -cne 'true' -or $env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or
    $env:GITHUB_REPOSITORY_ID -cne '1350683466' -or $env:GITHUB_REF -cne $branch -or
    $env:GITHUB_EVENT_NAME -cne 'push' -or $env:GITHUB_RUN_ATTEMPT -cne '1' -or
    $env:GITHUB_ACTOR -cne 'Tanaboonnnnn' -or $env:GITHUB_TRIGGERING_ACTOR -cne 'Tanaboonnnnn') {
  throw 'Not an admitted disposable GitHub-hosted Windows job'
}
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$admin = [Security.Principal.WindowsPrincipal]::new($id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$repo = (Resolve-Path "$PSScriptRoot\..").Path
$dir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Tailscale'
$ts = Join-Path $dir 'tailscale.exe'
$daemon = Join-Path $dir 'tailscaled.exe'
$hostName = 'comgu-native-fixture'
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
  $url = ControlUrl "$Scratch\control.json"
  $phase = 'synthetic login'
  $registered = $false
  try {
    $null = & $ts up "--login-server=$url" "--hostname=$hostName" --accept-dns=false --accept-routes=false --unattended --timeout=35s 2>&1
    if ($LASTEXITCODE -ne 0) { throw 'Login failed' }
    $self = & $ts status --json --peers=false | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $self.BackendState -cne 'Running' -or
        $self.Self.DNSName -cne ($hostName + '.comgu-fixture-invalid.ts.net.')) { throw 'Wrong node' }
    $registered = $true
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
    & $env:COMGU_QA_NODE node_modules\vitest\vitest.mjs run test\gemini-native-localapi-ci.test.ts --maxWorkers=1
    if ($LASTEXITCODE -ne 0) { throw 'Native checks failed' }
  } catch { Write-Output ('Fixture failed: ' + $phase); exit 1 }
  finally {
    if ($registered) {
      $null = & $ts logout 2>&1
      if ($LASTEXITCODE -ne 0) { throw 'Synthetic logout failed' }
    }
  }
  exit 0
}

$phase = 'admission'
$controller = $child = $null
$installed = $false
try {
  if (!$admin -or $id.IsSystem -or (Get-Service -Name Tailscale -ErrorAction SilentlyContinue) -or
      (Test-Path -LiteralPath $ts)) { throw 'Expected a fresh administrator-owned disposable runner' }
  $e = Get-Content -LiteralPath $env:GITHUB_EVENT_PATH -Raw | ConvertFrom-Json
  if ($e.repository.id -ne 1350683466 -or $e.sender.id -ne 160036858 -or $e.before -cne $base -or
      $e.after -cne $env:GITHUB_SHA -or $e.head_commit.id -cne $env:GITHUB_SHA -or $e.ref -cne $branch -or
      $e.forced -cne $false -or $e.deleted -cne $false -or $e.created -cne $false -or $e.commits.Length -ne 1 -or
      $e.commits[0].id -cne $env:GITHUB_SHA) { throw 'Expected the one reviewed QA push' }

  $phase = 'official MSI'
  $suffix = ([guid]::NewGuid()).ToString('N').Substring(0,10)
  $outer = Join-Path $env:RUNNER_TEMP ('comgu-native-' + $suffix)
  $null = New-Item -Path $outer -ItemType Directory
  $Scratch = Join-Path $outer 'fixture'
  $null = New-Item -Path $Scratch -ItemType Directory
  $msi = Join-Path $outer 'tailscale.msi'
  Invoke-WebRequest -Uri 'https://pkgs.tailscale.com/stable/tailscale-setup-1.106.6-amd64.msi' -MaximumRedirection 2 -TimeoutSec 90 -OutFile $msi
  if ((Get-FileHash -LiteralPath $msi -Algorithm SHA256).Hash.ToLowerInvariant() -cne
      '9b7bef47bc3b6eb717118fc591413321eb0737c59b801c5347ec71dd25cab38b') { throw 'Wrong MSI bytes' }
  $sig = Get-AuthenticodeSignature -LiteralPath $msi
  if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.GetNameInfo('SimpleName',$false) -notmatch '^Tailscale,? Inc\.?$') {
    throw 'Missing valid Tailscale signature'
  }

  $phase = 'local fixture and daemon isolation'
  $controlExe = Join-Path $env:RUNNER_TEMP 'comgu-testcontrol.exe'
  $controller = Start-Process -FilePath $controlExe -ArgumentList ('"' + "$Scratch\control.json" + '"') -PassThru
  for ($i = 0; $i -lt 40 -and !(Test-Path -LiteralPath "$Scratch\control.json"); $i++) {
    if ($controller.HasExited) { throw 'Controller stopped' }
    Start-Sleep -Milliseconds 250
  }
  $url = ControlUrl "$Scratch\control.json"
  if (@(Get-NetFirewallProfile -PolicyStore ActiveStore | Where-Object {$_.Enabled -ne 'True'}).Count -ne 0) {
    throw 'Firewall must be active for the synthetic test'
  }
  foreach ($bin in @($daemon,$ts,(Join-Path $dir 'tailscale-ipn.exe'))) {
    # The only unblocked destination for these programs is IPv4 loopback.
    $rule = @{
      Name = "ComGuNative-$suffix-" + (Split-Path $bin -Leaf)
      DisplayName = 'ComGu disposable native QA: prevent real network access'
      Direction = 'Outbound'
      Action = 'Block'
      Program = $bin
      RemoteAddress = @('0.0.0.0-126.255.255.255','128.0.0.0-255.255.255.255','::/0')
      Profile = 'Any'
    }
    $null = New-NetFirewallRule @rule
    if (!(Get-NetFirewallRule -PolicyStore ActiveStore -Name $rule.Name -ErrorAction SilentlyContinue)) {
      throw 'Egress block missing'
    }
  }
  $args = '/i "' + $msi + '" /qn /norestart TS_NOLAUNCH=1 TS_WINUI=0 TS_INSTALLUPDATES=never TS_LOGINURL=' + $url
  $setup = Start-Process -FilePath "$env:SystemRoot\System32\msiexec.exe" -ArgumentList $args -PassThru -Wait
  if ($setup.ExitCode -ne 0) { throw 'Official MSI failure' }
  $installed = $true
  $service = Get-CimInstance -ClassName Win32_Service -Filter "Name='Tailscale'"
  if ($service.State -cne 'Running' -or $service.PathName -notmatch
      ('^"?' + [regex]::Escape($daemon) + '(?:"| |$)')) { throw 'Official service not running' }

  $phase = 'non-admin child'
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

  $psi = [Diagnostics.ProcessStartInfo]::new((Join-Path $PSHOME 'pwsh.exe'))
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
    'RUNNER_TEMP','RUNNER_ARCH','RUNNER_ENVIRONMENT','GITHUB_ACTIONS','GITHUB_REPOSITORY','GITHUB_REPOSITORY_ID',
    'GITHUB_REF','GITHUB_EVENT_NAME','GITHUB_RUN_ATTEMPT','GITHUB_ACTOR','GITHUB_TRIGGERING_ACTOR')) {
    if (Test-Path -LiteralPath ("Env:" + $k)) { $psi.Environment[$k] = [Environment]::GetEnvironmentVariable($k) }
  }
  # Credentials, GitHub tokens, workflow env commands and customer profiles are not inherited.
  $psi.Environment['COMGU_QA_SID'] = $Sid
  $psi.Environment['COMGU_QA_NODE'] = (Get-Command node.exe -CommandType Application).Source
  foreach ($arg in @('-NoLogo','-NoProfile','-NonInteractive','-File',$PSCommandPath,
    '-Standard','-Scratch',$Scratch,'-Sid',$Sid)) { $psi.ArgumentList.Add($arg) }
  $child = [Diagnostics.Process]::Start($psi)
  $out = $child.StandardOutput.ReadToEndAsync()
  $err = $child.StandardError.ReadToEndAsync()
  if (!$child.WaitForExit(165000)) { throw 'Standard-user deadline' }
  $lines = [regex]::Split([regex]::Replace($out.GetAwaiter().GetResult(),'\x1b\[[0-?]*[ -/]*[@-~]',''),'\r?\n')
  $safe = @($lines.Trim() | Where-Object { $_ -cmatch '^(Native LocalAPI gate: (stock service, synthetic login, non-admin SID|reproduced v4\.1\.2 ordinary-root conflict; no edit|private 443 stayed private|real named-pipe reads, ETag and guarded 3-mount update; stale POST 412|clean shutdown kept the root, both siblings and independent new mapping)|Fixture failed: (synthetic login|native checks))$' })
  $safe | Write-Output
  if ($child.ExitCode -ne 0 -or @($safe | Where-Object {$_ -clike 'Native LocalAPI gate:*'}).Count -ne 5) {
    throw 'Non-admin test did not pass all five checks'
  }
  Write-Output 'PASS Windows LocalAPI with a signed service and fake local control plane. Not a Funnel, Gemini, or consent test.'
} catch {
  throw ('Native QA stopped at: ' + $phase + '. No public test route was opened.')
} finally {
  if ($child -and !$child.HasExited) { $child.Kill($true); $null = $child.WaitForExit(5000) }
  if ($installed) { Stop-Service -Name Tailscale -ErrorAction SilentlyContinue }
  # Keep outbound blocks until this VM is discarded, even when a test fails.
  if ($controller -and !$controller.HasExited) { Stop-Process -InputObject $controller }
}
