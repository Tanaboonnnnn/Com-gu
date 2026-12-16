param(
  [Parameter(Mandatory)][ValidateSet('Static','Native','Package')][string]$Mode,
  [Parameter(Mandatory)][ValidateSet('x64','arm64')][string]$Arch
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$progressPreference = 'SilentlyContinue'
. (Join-Path $PSScriptRoot 'qa-toolchain.ps1')
$native = Get-QaHostedArchitecture
$tool = Resolve-QaGo
$node = Resolve-QaNode
$expectedTree = $env:COMGU_STAGE_413_SOURCE_TREE
$exact = $env:COMGU_STAGE_413_SOURCE_SHA
$root = (Get-Location).Path
$cacheRoot = Join-Path $env:RUNNER_TEMP 'comgu-exact-localapi-product-cache'
$gate = 'static-preflight'
if ($Mode -ceq 'Native') { $gate = 'native-win-' + $Arch }
if ($Mode -ceq 'Package') { $gate = 'package' }
if ($native -cne $Arch -or $env:GITHUB_JOB -cne $gate -or
    $env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or $env:GITHUB_REPOSITORY_ID -cne '1350683466' -or
    $env:GITHUB_ACTOR_ID -cne '160036858' -or $env:GITHUB_REF -cne 'refs/heads/candidate/gemini-activity-v4.1.3-qa' -or
    $env:GITHUB_EVENT_NAME -cne 'push' -or $env:GITHUB_RUN_ATTEMPT -cne '1' -or
    $exact -cnotmatch '^[0-9a-f]{40}$' -or $expectedTree -cne 'f74a03796710a0dddc3db9f9bf5ea9ac06a1a4db' -or
    [IO.Path]::GetFullPath($root) -ine [IO.Path]::GetFullPath($env:GITHUB_WORKSPACE) -or
    ((& git rev-parse HEAD | Out-String).Trim()) -cne $exact -or
    ((& git rev-parse 'HEAD^{tree}' | Out-String).Trim()) -cne $expectedTree) {
  throw 'Product helper: exact authorized detached source and native Windows job required'
}
if (![IO.Path]::IsPathFullyQualified($env:RUNNER_TEMP) -or
    (Get-Item -LiteralPath $env:RUNNER_TEMP -ErrorAction Stop).Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
    (Test-Path -LiteralPath $cacheRoot)) { throw 'Product helper: isolated scratch not fresh' }
$null = [IO.Directory]::CreateDirectory($cacheRoot)
$env:GOCACHE = Join-Path $cacheRoot 'build'
$env:GOMODCACHE = Join-Path $cacheRoot 'modules'
$null = [IO.Directory]::CreateDirectory($env:GOCACHE)
$null = [IO.Directory]::CreateDirectory($env:GOMODCACHE)
$download = Join-Path $cacheRoot 'download'
$null = [IO.Directory]::CreateDirectory($download)
$env:GOENV = 'off'
$env:GOTOOLCHAIN = 'local'
$env:GOWORK = 'off'
$env:CGO_ENABLED = '0'
$env:GOFLAGS = ''
$env:GOOS = 'windows'
$env:GOARCH = if ($Arch -ceq 'x64') { 'amd64' } else { 'arm64' }
$env:GOAMD64 = 'v1'
$env:GOARM64 = 'v8.0'
$env:GOEXPERIMENT = ''
$env:GOPRIVATE = ''
$env:GONOPROXY = 'none'
$env:GONOSUMDB = 'none'
$env:GOVCS = '*:off'
$env:GOAUTH = 'off'
$env:GOINSECURE = ''
$env:GOPROXY = 'https://proxy.golang.org'
$env:GOSUMDB = 'sum.golang.org'
$env:COMGU_LOCALAPI_GO = $tool
$module = Join-Path $root 'packages/tailscale-localapi'
$build = Join-Path $root 'scripts/build-tailscale-localapi.mjs'
$binding = Join-Path $PSScriptRoot 'qa-localapi-binding.mjs'
function Assert-Locks {
  if ((Get-FileHash -LiteralPath (Join-Path $module 'go.mod') -Algorithm SHA256).Hash.ToLowerInvariant() -cne 'e3768d0b75bb63c5c7d438775c898fa6cc9debe7a3e20b291f437b5704f29c6a' -or
      (Get-FileHash -LiteralPath (Join-Path $module 'go.sum') -Algorithm SHA256).Hash.ToLowerInvariant() -cne 'a34e538f77c86ca91fa757189c3a86fd3e742deb30561de538dc39f0184f0d71') {
    throw 'Product helper: exact source module locks changed'
  }
}
Push-Location -LiteralPath $module
try {
  Assert-Locks
  $pins = [Collections.Generic.Dictionary[string,hashtable]]::new([StringComparer]::Ordinal)
  $rows = @(Get-Content -LiteralPath 'go.sum' -Encoding utf8)
  if ($rows.Count -ne 172) { throw 'Product helper: unexpected lock inventory' }
  foreach ($row in $rows) {
    if ($row -cnotmatch '^([A-Za-z0-9][A-Za-z0-9._/-]*) (v[0-9][A-Za-z0-9.+-]*)(/go[.]mod)? (h1:[A-Za-z0-9+/]{43}=)$') {
      throw 'Product helper: malformed exact lock'
    }
    $moduleSpec = $Matches[1] + '@' + $Matches[2]
    $kind = if ($Matches[3]) { 'GoModSum' } else { 'Sum' }
    if (!$pins.ContainsKey($moduleSpec)) { $pins.Add($moduleSpec,@{}) }
    if ($pins[$moduleSpec].ContainsKey($kind)) { throw 'Product helper: duplicated exact lock' }
    $pins[$moduleSpec].Add($kind,$Matches[4])
  }
  if ($pins.Count -ne 86 -or @($pins.Values | Where-Object {$_.Count -ne 2}).Count) {
    throw 'Product helper: checksum pairs are incomplete'
  }
  $specs = @($pins.Keys | Sort-Object -CaseSensitive)
  Push-Location -LiteralPath $download
  try {
    $framed = & $tool mod download -json @specs 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'Product helper: allowlisted Go module hydration failed' }
  } finally { Pop-Location }
  $bounded = $framed -join [Environment]::NewLine
  if ($bounded.Length -lt 100 -or $bounded.Length -gt 1MB) { throw 'Product helper: unexpected checksum receipt size' }
  $objects = @(('[' + ($bounded -replace '(?m)^}\r?\n{','},{') + ']') | ConvertFrom-Json -AsHashtable)
  if ($objects.Count -ne $pins.Count) { throw 'Product helper: checksum receipt count differs' }
  $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
  foreach ($o in $objects) {
    $key = [string]$o.Path + '@' + [string]$o.Version
    if (!$seen.Add($key) -or !$pins.ContainsKey($key) -or $o.Contains('Error') -or
        $o.Sum -cne $pins[$key].Sum -or $o.GoModSum -cne $pins[$key].GoModSum) {
      throw 'Product helper: authenticated module receipt differs from exact source lock'
    }
  }
  $env:GOPROXY = 'off'
  $env:GOSUMDB = 'off'
  Assert-Locks
  $answer = & $tool mod verify 2>$null
  if ($LASTEXITCODE -ne 0 -or ($answer -join [Environment]::NewLine).Trim() -cne 'all modules verified') {
    throw 'Product helper: offline module integrity failed'
  }
  Assert-Locks
  Write-Output 'LocalAPI product Go cache: exact 86 modules / 172 authenticated digests; proxy and SumDB disabled after hydration'
} finally { Pop-Location }

if ($Mode -ceq 'Package') {
  # npm dist must inherit this same verified cache, with networking off for Go.
  foreach ($key in @('GOCACHE','GOMODCACHE','GOENV','GOTOOLCHAIN','GOWORK','GOFLAGS','GOPRIVATE','GONOPROXY','GONOSUMDB',
    'GOVCS','GOAUTH','GOINSECURE','GOPROXY','GOSUMDB','COMGU_LOCALAPI_GO')) {
    $value = [Environment]::GetEnvironmentVariable($key)
    if ($value -match '[\r\n]') { throw 'Product helper: invalid workflow environment receipt' }
    Add-Content -LiteralPath $env:GITHUB_ENV -Encoding utf8 -Value "$key=$value"
  }
  exit 0
}
$receipts = @{}
$targets = if ($Arch -ceq 'arm64' -or $Mode -ceq 'Static') { @('x64','arm64') } else { @('x64') }
foreach ($target in $targets) {
  $result = & $node $build --arch $target 2>$null
  if ($LASTEXITCODE -ne 0 -or $result -isnot [string] -or $result -cnotmatch '^LocalAPI win32-(x64|arm64): [1-9][0-9]{1,8} bytes SHA-256 [a-f0-9]{64}$') {
    throw ("Product helper: readonly exact source build failed on " + $target)
  }
  $raw = & $node $binding stage $target 2>$null
  if ($LASTEXITCODE -ne 0 -or $raw -isnot [string] -or $raw.Length -gt 1024) { throw 'Product helper: invalid binding receipt' }
  $r = $raw | ConvertFrom-Json
  if ($r.arch -cne $target -or $r.size -lt 1 -or $r.size -gt 16MB -or $r.sha256 -cnotmatch '^[a-f0-9]{64}$' -or
      $r.manifestSha256 -cnotmatch '^[a-f0-9]{64}$' -or $r.noticesSha256 -cnotmatch '^[a-f0-9]{64}$') {
    throw 'Product helper: unexpected exact build receipt'
  }
  $reviewed = switch ($target) {
    'x64' { 'a0fcb4e4bf83b23c7986b4495ffb9388e7fcb909fd12598ebf1229f81a52e731' }
    'arm64' { 'c39b16bf029478ed61bede29b6946b47f1c97dc2d4a139b57c546a5c69fd77ba' }
  }
  if ($r.sha256 -cne $reviewed) { throw 'Exact reviewed helper binary not reproduced' }
  if ($Mode -ceq 'Native') {
    $want = [Environment]::GetEnvironmentVariable('COMGU_QA_STATIC_HELPER_' + $target.ToUpperInvariant())
    $wantPin = [Environment]::GetEnvironmentVariable('COMGU_QA_STATIC_PIN_' + $target.ToUpperInvariant())
    if ($want -cnotmatch '^[a-f0-9]{64}$' -or $wantPin -cnotmatch '^[a-f0-9]{64}$' -or
        $r.sha256 -cne $want -or $r.manifestSha256 -cne $wantPin) {
      throw 'Product helper: independently built native inputs differ from static exact bytes'
    }
  }
  $receipts[$target] = $r
  Write-Output ('LocalAPI exact '+$target+' helper digest '+$r.sha256+' / embedded pin '+$r.manifestSha256+' / bytes '+$r.size)
}
Assert-Locks
foreach ($target in $targets) {
  $r = $receipts[$target]
  Add-Content -LiteralPath $env:GITHUB_OUTPUT -Encoding utf8 -Value @(
    "helper_$target=$($r.sha256)", "pin_$target=$($r.manifestSha256)", "size_$target=$($r.size)"
  )
  if ($Mode -ceq 'Native' -and $target -ceq $Arch) {
    Add-Content -LiteralPath $env:GITHUB_ENV -Encoding utf8 -Value @(
      "COMGU_QA_EXPECT_HELPER_SHA256=$($r.sha256)", "COMGU_QA_EXPECT_PIN_SHA256=$($r.manifestSha256)"
    )
  }
}
if ($Mode -ceq 'Native' -and $Arch -ceq 'arm64') {
  Add-Content -LiteralPath $env:GITHUB_ENV -Encoding utf8 -Value @(
    "COMGU_QA_LOCALAPI_X64_SHA256=$($receipts['x64'].sha256)", "COMGU_QA_LOCALAPI_X64_PIN_SHA256=$($receipts['x64'].manifestSha256)"
  )
}
