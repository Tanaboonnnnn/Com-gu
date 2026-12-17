# Fixture-only graph receipt; this process never loads or runs app/native installers.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$script:PSNativeCommandUseErrorActionPreference = $false
$source = Join-Path $PSScriptRoot 'testcontrol'
$targetRoot = Join-Path $env:RUNNER_TEMP 'comgu-413-module-graph-probe'
if (-not $env:RUNNER_TEMP -or (Test-Path -LiteralPath $targetRoot)) { throw 'Expected a fresh runner scratch path' }
$originalModHash = 'f85112e5812b16196952ade52841a6bb08aa072979ac030c8c4479aa85f01650'
$expectedModHash = '40c0a648db676cb8ed0e930a9384990eecc87a456b79fd4964dfa8b3ae3d29b8'
$expectedSumHash = '9a4ef22beecaed274e825f8ae76679d7510b0748e32e3fe0dfec894d793cc5d5'
$pin = [ordered]@{
  'go.mod' = $originalModHash
  'go.sum' = $expectedSumHash
  'main.go' = '05f8c0b1f60e14d45dd8c129675b72cca707cd27a0f4ce6ac5829aa5036de8db'
  'relay_loopback.go' = 'b313c06288abed8a2726f231b9dd8fb42f22318d76d42d70436d751c4d375328'
  'relay_loopback_test.go' = '70ff3ed06503950080a9044ff0c5781235067a1128924b222a3dc207a4e531fd'
}
foreach ($name in $pin.Keys) {
  $path = Join-Path $source $name
  $item = Get-Item -LiteralPath $path
  if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() -cne $pin[$name]) {
    throw 'The sealed controller fixture was not an exact regular file'
  }
}
. (Join-Path $PSScriptRoot 'qa-toolchain.ps1')
$officialGo = Resolve-QaGo
$cache = Join-Path $targetRoot 'modcache'
$buildCache = Join-Path $targetRoot 'buildcache'
$scratch = Join-Path $targetRoot 'fixture'
$bootstrap = Join-Path $targetRoot 'download'
foreach ($directory in @($targetRoot, $cache, $buildCache, $scratch, $bootstrap)) {
  $null = New-Item -ItemType Directory -Path $directory
}
foreach ($name in $pin.Keys) {
  Copy-Item -LiteralPath (Join-Path $source $name) -Destination (Join-Path $scratch $name)
}
$env:GOENV = 'off'
$env:GOWORK = 'off'
$env:GOTOOLCHAIN = 'local'
$env:GOFLAGS = ''
$env:GOEXPERIMENT = ''
$env:GOPRIVATE = ''
$env:GONOPROXY = 'none'
$env:GONOSUMDB = 'none'
$env:GOINSECURE = ''
$env:GOSUMDB = 'sum.golang.org'
$env:GOVCS = '*:off'
$env:GOPROXY = 'https://proxy.golang.org'
$env:GOMODCACHE = $cache
$env:GOCACHE = $buildCache
$env:CGO_ENABLED = '0'
$env:GOOS = 'windows'
$env:GOARCH = 'amd64'
$env:GOAMD64 = 'v1'
$env:GOARM64 = 'v8.0'

function Invoke-PinnedGo([string[]] $GoArgument) {
  $rows = @(& $officialGo @GoArgument 2>&1 | ForEach-Object { [string] $_ })
  $resultCode = $LASTEXITCODE
  return @{code = $resultCode; rows = $rows}
}
function Assert-ProbeLocks([string] $ModHash) {
  if ((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $scratch 'go.mod')).Hash.ToLowerInvariant() -cne $ModHash -or
      (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $scratch 'go.sum')).Hash.ToLowerInvariant() -cne $expectedSumHash) {
    throw 'The probe modified a checksum or a sealed module manifest unexpectedly'
  }
}
function Show-CompilerFailure([string] $Label, [string[]] $Rows) {
  $seen = $false
  foreach ($line in @($Rows | Select-Object -First 100)) {
    if ($line -cmatch '(?:^|[/\\])(main|relay_loopback|relay_loopback_test)[.]go:([0-9]{1,6}):([0-9]{1,6}):\s*(.*)$') {
      $file = $Matches[1]; $number = $Matches[2]; $column = $Matches[3]; $detail = $Matches[4]
      $reason = if ($detail -cmatch '^undefined:\s+[A-Za-z0-9_.]+$') { $detail }
        elseif ($detail -cmatch '^cannot use\b') { 'cannot-use' }
        elseif ($detail -cmatch 'imported and not used') { 'unused-import' }
        elseif ($detail -cmatch '^syntax error\b') { 'syntax-error' }
        else { 'compile-error' }
      Write-Output ('GRAPH PROBE FAIL {0} {1}.go:{2}:{3} {4}' -f $Label, $file, $number, $column, $reason)
      $seen = $true
    }
  }
  if ($seen) { return }
  $message = $Rows -join ' '
  $reason = if ($message -match 'updates to go[.]mod needed') { 'unresolved-module-graph' }
    elseif ($message -match 'missing go[.]sum entry|checksum mismatch') { 'dependency-integrity' }
    elseif ($message -match 'module lookup disabled|GOPROXY=off|missing module cache') { 'outside-cached-allowlist' }
    elseif ($message -match 'timeout|dial tcp|proxyconnect') { 'dependency-transport' }
    else { 'compiler-or-tool-exit' }
  Write-Output ('GRAPH PROBE FAIL {0} {1}' -f $Label, $reason)
}
function Invoke-CompileReceipt([string] $Label, [string[]] $GoArgument) {
  $record = Invoke-PinnedGo -GoArgument $GoArgument
  Assert-ProbeLocks $expectedModHash
  if ($record.code -ne 0) {
    Show-CompilerFailure $Label $record.rows
    throw 'Read-only fixture build failed'
  }
  Write-Output ('GRAPH PROBE PASS ' + $Label)
}

$allowed = [System.Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
foreach ($line in (Get-Content -LiteralPath (Join-Path $scratch 'go.sum'))) {
  if ($line -cnotmatch '^([A-Za-z0-9][A-Za-z0-9._/-]+) (v[0-9][A-Za-z0-9.+-]*)(/go[.]mod)? (h1:[A-Za-z0-9+/]{43}=)$') {
    throw 'The pinned checksum allowlist has an invalid row'
  }
  $key = $Matches[1] + '@' + $Matches[2]
  $kind = if ($Matches[3]) { 'mod' } else { 'zip' }
  $digest = $Matches[4]
  if (-not $allowed.ContainsKey($key)) { $allowed.Add($key, @{}) }
  if ($allowed[$key].ContainsKey($kind)) { throw 'Duplicate pinned checksum' }
  $allowed[$key][$kind] = $digest
}
if ($allowed.Count -ne 88 -or @($allowed.Values | Where-Object {$_.Count -ne 2}).Count) { throw 'The pinned sum must contain exactly 88 complete module pairs' }
$modules = [string[]] @($allowed.Keys | Sort-Object -CaseSensitive)
$moduleBytes = [IO.File]::ReadAllText((Join-Path $scratch 'go.mod'))
if ($moduleBytes -cnotmatch '(?m)^require tailscale[.]com v1[.]106[.]6$') { throw 'Expected the precise official Tailscale version' }
Write-Output 'GRAPH PROBE INPUT PASS 88 previously pinned module versions, archive and go.mod checksums'

# This is the ONLY egress-dependent step; pass exact name@version arguments, not latest or go get.
Push-Location $bootstrap
try {
  $fetch = Invoke-PinnedGo -GoArgument (@('mod','download','-json') + $modules)
  $output = $fetch.rows -join "`n"
  $parsed = [regex]::Matches($output, '(?ms)^\{\r?\n.*?^\}')
  if ($fetch.code -ne 0 -or $parsed.Count -ne $allowed.Count) {
    Show-CompilerFailure 'hydrate-pinned-modules' $fetch.rows
    throw 'Pinned dependency hydration incomplete; no offline graph or compile was attempted'
  }
  $seen = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
  foreach ($json in $parsed) {
    $item = ConvertFrom-Json -InputObject $json.Value -AsHashtable
    $key = "$($item['Path'])@$($item['Version'])"
    if ($item.ContainsKey('Error') -or -not $allowed.ContainsKey($key) -or -not $seen.Add($key) -or
        [string] $item['Sum'] -cne $allowed[$key]['zip'] -or [string] $item['GoModSum'] -cne $allowed[$key]['mod']) {
      throw 'Pinned Go returned an unapproved or mismatched module receipt'
    }
  }
  if ($seen.Count -ne $allowed.Count) { throw 'Incomplete pinned module digest receipts' }
} finally { Pop-Location }
Write-Output 'GRAPH PROBE CACHE PASS exact versions, archive digests and module digests; registry disabled for remaining steps'
$env:GOPROXY = 'off'
$env:GOSUMDB = 'off' # no lookup after every digest has been authenticated and matched

Push-Location $scratch
try {
  Assert-ProbeLocks $originalModHash
  $tidy = Invoke-PinnedGo -GoArgument @('mod','tidy','-diff')
  Assert-ProbeLocks $originalModHash
  $knownAdditions = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
  $unknown = 0
  foreach ($row in $tidy.rows) {
    if ($row -cmatch '^\+(?:require\s+|\s+)([A-Za-z0-9][A-Za-z0-9._/-]+)\s+(v[0-9][A-Za-z0-9.+-]*)(?:\s+// indirect)?\s*$') {
      $key = $Matches[1] + '@' + $Matches[2]
      if ($allowed.ContainsKey($key)) { $null = $knownAdditions.Add($key) } else { $unknown++ }
    }
  }
  $tidyDiff = @($tidy.rows | Where-Object {$_ -cmatch '^diff.*\bgo[.](?:mod|sum)' }).Count
  Write-Output ("GRAPH PROBE TIDY status={0} diff={1} prior-pins-added={2} unknown={3} (all-tag lint only; no changes applied)" -f $tidy.code, $tidyDiff, $knownAdditions.Count, $unknown)
  foreach ($key in @($knownAdditions | Sort-Object -CaseSensitive | Select-Object -First 30)) {
    Write-Output ('GRAPH PROBE TIDY existing-pin proposal ' + $key)
  }
  if ($tidy.code -ne 0 -and -not $tidyDiff) { Show-CompilerFailure 'tidy-all-tags-diagnostic' $tidy.rows }

  $modFile = Join-Path $scratch 'go.mod'
  $winio = 'github.com/tailscale/go-winio@v0.0.0-20231025203758-c4f33415bf55'
  $gops = 'github.com/mitchellh/go-ps@v1.0.0'
  if (-not $allowed.ContainsKey($winio) -or -not $allowed.ContainsKey($gops)) { throw 'Missing already pinned Windows LocalAPI dependencies' }
  $alternate = $moduleBytes.Replace("`tgithub.com/klauspost/compress v1.20.2 // indirect`n", "`tgithub.com/klauspost/compress v1.20.2 // indirect`n`tgithub.com/mitchellh/go-ps v1.0.0 // indirect`n")
  $candidate = $alternate.Replace("`tgithub.com/mdlayher/socket v0.7.0 // indirect`n", "`tgithub.com/mdlayher/socket v0.7.0 // indirect`n`tgithub.com/tailscale/go-winio v0.0.0-20231025203758-c4f33415bf55 // indirect`n")
  [IO.File]::WriteAllText($modFile, $candidate, [Text.UTF8Encoding]::new($false))
  Assert-ProbeLocks $expectedModHash

  foreach ($arch in @('amd64','arm64')) {
    $env:GOARCH = $arch
    $format = '{{if .Module}}{{if not .Module.Main}}{{.Module.Path}}@{{.Module.Version}}{{end}}{{end}}'
    $graph = Invoke-PinnedGo -GoArgument @('list','-deps','-test','-mod=readonly','-f',$format,'.')
    Assert-ProbeLocks $expectedModHash
    if ($graph.code -ne 0) {
      Show-CompilerFailure ('readonly-graph-' + $arch) $graph.rows
      throw 'Read-only Windows package graph incomplete; not compiling or running anything'
    }
    $pins = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($row in $graph.rows) {
      if ([string]::IsNullOrWhiteSpace($row)) { continue }
      $key = $row.Trim()
      if (-not $allowed.ContainsKey($key)) { throw 'Windows package graph tried to use an unapproved dependency' }
      $null = $pins.Add($key)
    }
    if (-not $pins.Contains($winio) -or -not $pins.Contains($gops) -or -not $pins.Contains('tailscale.com@v1.106.6')) {
      throw 'Windows package graph missed a required verified upstream import'
    }
    Write-Output ("GRAPH PROBE PASS readonly-graph-{0} {1} exact pinned package modules" -f $arch, $pins.Count)
    $testOutput = Join-Path $targetRoot ("fixture-tests-$arch.exe")
    $buildOutput = Join-Path $targetRoot ("fixture-$arch.exe")
    Invoke-CompileReceipt ('compile-tests-' + $arch) @('test','-c','-mod=readonly','-trimpath','-o',$testOutput,'.')
    Invoke-CompileReceipt ('compile-fixture-' + $arch) @('build','-mod=readonly','-trimpath','-o',$buildOutput,'.')
    if (-not (Test-Path -LiteralPath $testOutput -PathType Leaf) -or -not (Test-Path -LiteralPath $buildOutput -PathType Leaf)) {
      throw 'Compiler finished without both expected ephemeral test and helper executables'
    }
  }
  Invoke-CompileReceipt 'offline-checksums' @('mod','verify')
} finally { Pop-Location }
Write-Output 'GRAPH PROBE COMPLETE both Windows architectures compiled; no executable was run, uploaded, installed or released'
