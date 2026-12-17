param([Parameter(Mandatory)][ValidateSet('Parse','Go')][string]$Mode)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$ProgressPreference = 'SilentlyContinue'
$ref = 'refs/heads/candidate/zrok-v413-windows-x64-qa'
if (!$IsWindows -or $env:RUNNER_ARCH -cne 'X64' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:GITHUB_ACTIONS -cne 'true' -or $env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or
    $env:GITHUB_REPOSITORY_ID -cne '1350683466' -or $env:GITHUB_REF -cne $ref -or
    $env:GITHUB_EVENT_NAME -cne 'push' -or $env:GITHUB_RUN_ATTEMPT -cne '1' -or
    $env:GITHUB_ACTOR -cne 'Tanaboonnnnn' -or $env:GITHUB_TRIGGERING_ACTOR -cne 'Tanaboonnnnn' -or
    $env:COMGU_V414_BUILD_SHA -cnotmatch '^[a-f0-9]{40}$' -or
    $env:COMGU_V414_PRODUCT_TREE -cnotmatch '^[0-9a-f]{40}$' -or
    ((& git rev-parse HEAD | Out-String).Trim()) -cne $env:COMGU_V414_BUILD_SHA -or
    ((& git rev-parse 'HEAD^{tree}' | Out-String).Trim()) -cne $env:COMGU_V414_PRODUCT_TREE) {
  throw 'Static gate not in admitted disposable Windows runner'
}
$expected = Join-Path $env:RUNNER_TEMP 'comgu-v414-full-qa/.ci/comgu-v414-full-qa'
if ((Split-Path -Parent $PSCommandPath) -ine (Resolve-Path -LiteralPath $expected).Path) { throw 'Static gate not on verified extraction' }
. (Join-Path $expected 'qa-toolchain.ps1')
$null = Resolve-QaPowerShell
Write-Output 'PREFLIGHT PS TOOL PASS official PowerShell 7 and host architecture'
if ($Mode -ceq 'Parse') {
  Test-QaSingleApplicationSelection
  $node = Resolve-QaNode
  Write-Output 'PREFLIGHT NODE TOOL PASS one official Node 22 cache binary confirmed by runtime identity'
  foreach ($name in @('native-localapi.ps1','static-preflight.ps1','qa-toolchain.ps1','qa-product-localapi.ps1')) {
    $tokens = $null
    $errors = $null
    $null = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $expected $name), [ref]$tokens,[ref]$errors)
    if ($errors -and $errors.Count) {
      foreach ($parseError in @($errors | Select-Object -First 5)) {
        $id = if ($parseError.ErrorId -cmatch '^[A-Za-z0-9_]{1,80}$') {$parseError.ErrorId} else {'Unclassified'}
        Write-Output ('PREFLIGHT PS PARSE FAIL {0}:{1}:{2} {3}' -f $name,$parseError.Extent.StartLineNumber,$parseError.Extent.StartColumnNumber,$id)
      }
      throw 'PowerShell parser rejected a sealed QA file; no fixture was run'
    }
    Write-Output ('PREFLIGHT PS PARSE PASS ' + $name)
  }
  foreach ($name in @('native-login.mjs','packaged-zrok-smoke.mjs','qa-localapi-binding.mjs','qa-stage-localapi-electron.mjs','qa-native-launch.cjs','qa-activity-report.cjs')) {
    $lines = & $node --check (Join-Path $expected $name) 2>&1
    if ($LASTEXITCODE -ne 0) {
      $first = $lines | ForEach-Object {"$_"} | Where-Object {$_ -cmatch '[.]mjs:([0-9]{1,6})(:[0-9]{1,6})?$'} | Select-Object -First 1
      $line = if ($first -and $first -match '[.]mjs:([0-9]{1,6})(:[0-9]{1,6})?$') {$Matches[1]} else {'unknown'}
      Write-Output ('PREFLIGHT JS PARSE FAIL {0}:{1}' -f $name,$line)
      throw 'Node syntax check failed; no fixture was run'
    }
    Write-Output ('PREFLIGHT JS PARSE PASS ' + $name)
  }
  $receipt = & $node (Join-Path $expected 'qa-activity-report.cjs') --self-check 2>&1
  if ($LASTEXITCODE -ne 0 -or $receipt -isnot [string] -or
      $receipt -cne 'Activity report classifier: 79 redaction and receipt checks passed.') {
    throw 'Activity report classifier did not pass its fixed redaction cases'
  }
  Write-Output $receipt
  exit 0
}

$env:GOENV = 'off'
$env:GOTOOLCHAIN = 'local'
$env:CGO_ENABLED = '0'
$env:GOOS = 'windows'
$tool = Resolve-QaGo
Write-Output 'PREFLIGHT GO TOOL PASS one official Go 1.27.5 cache binary confirmed by native runtime version'

function Invoke-GoCheck([string]$Label,[string[]]$GoArgs) {
  $lines = & $tool @GoArgs 2>&1
  $code = $LASTEXITCODE
  if ($code -eq 0) { Write-Output ('PREFLIGHT GO PASS ' + $Label); return }
  $found = $false
  foreach ($line in @($lines | ForEach-Object {"$_"} | Select-Object -First 90)) {
    if ($line -cmatch '(?:^|[/\\])(main|relay_loopback|relay_loopback_test)[.]go:([0-9]{1,6}):([0-9]{1,6}):\s*(.*)$') {
      $file=$Matches[1];$lineNumber=$Matches[2];$col=$Matches[3];$detail=$Matches[4]
      $kind=if ($detail -cmatch '^undefined:\s+[A-Za-z0-9_.]+$') {$detail}
        elseif ($detail -cmatch '^cannot use\b') {'cannot-use'}
        elseif ($detail -cmatch 'imported and not used') {'unused-import'}
        elseif ($detail -cmatch '^syntax error\b') {'syntax-error'}
        else {'compile-error'}
      Write-Output ('PREFLIGHT GO FAIL {0} {1}.go:{2}:{3} {4}' -f $Label,$file,$lineNumber,$col,$kind)
      $found=$true
    } elseif ($line -match 'updates to go.mod needed|missing go.sum entry|checksum mismatch|not found|dial tcp|timeout|proxyconnect') {
      $kind=if ($line -match 'updates to go.mod needed') {'module-graph'}
        elseif ($line -match 'missing go.sum entry|checksum mismatch') {'dependency-integrity'}
        else {'tool-or-dependency-transport'}
      Write-Output ('PREFLIGHT GO FAIL {0} {1}' -f $Label,$kind)
      $found=$true
    }
  }
  if (!$found) { Write-Output ('PREFLIGHT GO FAIL {0} compiler-exit' -f $Label) }
  throw 'Go compiler gate failed; no fixture was run'
}

Push-Location (Join-Path $expected 'testcontrol')
try {
  Invoke-GoCheck -Label 'verify-dependencies' -GoArgs @('mod','verify')
  foreach ($target in @('amd64','arm64')) {
    $env:GOARCH = $target
    $testExe = Join-Path $env:RUNNER_TEMP ('comgu-static-test-' + $target + '.exe')
    $fixtureExe = Join-Path $env:RUNNER_TEMP ('comgu-static-build-' + $target + '.exe')
    # Only compile. Do not run either Go executable from the static job.
    Invoke-GoCheck -Label ('compile-tests-' + $target) -GoArgs @('test','-c','-mod=readonly','-trimpath','-o',$testExe,'.')
    Invoke-GoCheck -Label ('compile-fixture-' + $target) -GoArgs @('build','-mod=readonly','-trimpath','-o',$fixtureExe,'.')
  }
} finally { Pop-Location }
