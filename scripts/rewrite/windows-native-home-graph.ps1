# ComGu v5 Windows Home Windows dependency envelope. No compile or launch.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$target = 'x86_64-pc-windows-msvc'
$pin = '1.100.1-x86_64-pc-windows-msvc'
$lock = '52334d4d3b36b8c636a76a08672b4d7d70e8d0aa6df85116ef10466443cdbd8b'
$manifestHash = 'ae312b255c1cf7bceb5d56ea9e0c1c79dcd4ea83d91f0ed2e4529cc3022f9fb3'
$phase = 'static input'
$status = 'NOT_RUN'
$extraPublicSources = $env:COMGU_WINDOWS_PROVENANCE_OPT_IN -ceq 'true'
$graphRequested = $env:COMGU_WINDOWS_GRAPH_OPT_IN -ceq 'true'
$packageRequested = $env:COMGU_WINDOWS_PACKAGE_REHEARSAL_OPT_IN -ceq 'true'
$packageStatus = 'NOT_RUN'
$portableStatus = 'NOT_RUN'
$explicitLink = $env:COMGU_WINDOWS_LINK_OPT_IN -ceq 'true'
$linkRequested = $explicitLink -or $packageRequested
$compileAttempted = $false
$compileLinked = $false
function Hash-Of([string]$Path) {
  $item = Get-Item -LiteralPath $Path -Force
  if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Regular file required.'
  }
  (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}
function Get-FirstStockApplicationPath {
  param([ValidateSet('rustup.exe','cl.exe','link.exe','lib.exe','rc.exe')][string]$Name)
  # Specifying CommandType can otherwise enumerate multiple PATH matches.
  # Require the first actual ApplicationInfo; never scan for a later match.
  $command = Get-Command -Name $Name -CommandType Application -TotalCount 1 -ErrorAction Stop
  if ($command -isnot [System.Management.Automation.ApplicationInfo] -or
      $command.Path -isnot [string] -or [string]::IsNullOrWhiteSpace($command.Path)) {
    throw 'Expected one first stock application.'
  }
  return $command.Path
}
function Assert-FirstStockApplicationPath([string]$Name, [string]$Expected) {
  $actual = Get-FirstStockApplicationPath $Name
  if (![string]::Equals($actual, $Expected, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Reviewed stock tool command resolution not met.'
  }
}
function Verify-Inputs([string]$Path, $Pins) {
  foreach ($pair in $Pins.GetEnumerator()) {
    if ((Hash-Of (Join-Path $Path $pair.Key)) -cne $pair.Value) { throw 'Exact source mismatch.' }
  }
}

# These call sites supply one vetted stock path and fixed argument arrays.
function Invoke-BoundedProjectorPython([string]$Executable, [string]$WorkingDirectory, [string[]]$Argv, [int]$TimeoutMs) {
  $start = [Diagnostics.ProcessStartInfo]::new()
  $start.FileName = $Executable
  $start.WorkingDirectory = $WorkingDirectory
  $start.UseShellExecute = $false
  $start.CreateNoWindow = $true
  $start.RedirectStandardOutput = $true
  $start.RedirectStandardError = $true
  $start.RedirectStandardInput = $true
  foreach ($arg in $Argv) { $start.ArgumentList.Add($arg) }
  $process = [Diagnostics.Process]::new()
  $started = $false
  $result = @{ Failure = 'child did not start'; ExitCode = $null }
  try {
    $process.StartInfo = $start
    $started = $process.Start()
    if ($started) {
      $process.StandardInput.Close()
      # Drain concurrently to a null stream; no console forwarding or retained log.
      $stdout = $process.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
      $stderr = $process.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
      if ($process.WaitForExit($TimeoutMs)) {
        if ($stdout.IsFaulted -or $stderr.IsFaulted) {
          $result.Failure = 'child stream read failed'
        } else {
          $result = @{ Failure = $null; ExitCode = $process.ExitCode }
        }
      } else {
        $result.Failure = 'child timed out'
      }
    }
  } catch {
    $native = $_.Exception.GetBaseException()
    $result.Failure = 'child start or stream operation failed'
    # Report only fixed Win32 categories, never exception text or paths.
    if ($native -is [ComponentModel.Win32Exception]) {
      $result.Failure = switch ($native.NativeErrorCode) {
        2 { 'child executable missing' }
        3 { 'child working directory or executable path missing' }
        5 { 'child startup denied' }
        126 { 'child runtime library missing' }
        193 { 'child executable format unsupported' }
        740 { 'child startup would require elevation' }
        default { 'child Windows process operation failed' }
      }
    }
  } finally {
    try {
      # Owned Python invocations run stdlib and fixed no-spawn helpers only.
      if ($started -and !$process.HasExited) {
        $process.Kill()
        if (!$process.WaitForExit(1500)) { $result.Failure = 'child termination unconfirmed' }
      }
    } catch {
      $result.Failure = 'child termination unconfirmed'
    } finally {
      $process.Dispose()
    }
  }
  return $result
}

try {
  if ($env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or
      $env:GITHUB_REF -cne 'refs/heads/rewrite/v5-native' -or
      $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or
      $env:GITHUB_RUN_ATTEMPT -cne '1' -or !($graphRequested -xor $linkRequested) -or
      ($packageRequested -and $explicitLink) -or
      ($linkRequested -and ($extraPublicSources -or $env:ImageVersion -cne '20261213.340.1')) -or
      $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
      $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ARCH -cne 'X64' -or
      $env:COMGU_WINDOWS_HOME_REVIEWED_SHA -cnotmatch '^[a-f0-9]{40}$' -or
      $env:COMGU_WINDOWS_HOME_REVIEWED_SHA -cne $env:GITHUB_SHA) { throw 'Allowlist not met.' }
  $head = & git -C $env:GITHUB_WORKSPACE rev-parse HEAD 2>$null
  if ($LASTEXITCODE -ne 0 -or $head -cne $env:GITHUB_SHA) { throw 'Checkout mismatch.' }
  $app = Join-Path $env:GITHUB_WORKSPACE 'apps/desktop-windows-home'
  if ($packageRequested) {
    $phase = 'pre-Cargo package-only helper pin'
    $packager = Join-Path $app 'packaging-rehearsal/build_rehearsal.ps1'
    $packagerPin = 'ca46f8dc2c0c091b1adaf7a4e00018e99da431d3d4995da92556b0ccf87cef6f'
    if ((Hash-Of $packager) -cne $packagerPin) { throw 'Reviewed package-only helper is not pinned.' }
    $previewHelper = Join-Path $app 'packaging-rehearsal/portable_preview.py'
    $previewTests = Join-Path $app 'packaging-rehearsal/test_portable_preview.py'
    $previewHelperPin = 'b2e1aa89de2e3e7d578e3824781b2ed01258dc70630270934cf23916e9cc957c'
    $previewTestsPin = '19fdcc4946669c379dc1ac1ad1ea5ca531cace182616be442eb61f8d2526a724'
    if ((Hash-Of $previewHelper) -cne $previewHelperPin -or (Hash-Of $previewTests) -cne $previewTestsPin) {
      throw 'Reviewed portable preview sources are not pinned.'
    }
    $phase = 'pre-Cargo read-only stock package-tool check'
    & $packager -PreflightOnly
    if ($LASTEXITCODE -ne 0) { throw 'Stock packaging preflight did not pass.' }
    $phase = 'static input'
  }
  $pinFile = Join-Path $app 'SOURCE.SHA256'
  if ((Hash-Of $pinFile) -cne $manifestHash) { throw 'Manifest mismatch.' }
  $pins = [ordered]@{}
  foreach ($line in [IO.File]::ReadLines($pinFile)) {
    if ($line -cnotmatch '^([a-f0-9]{64})  ([A-Za-z0-9]+[A-Za-z0-9./_-]*)$') { throw 'Bad pin.' }
    $path = $Matches[2]
    if (($path.Split('/') | Where-Object { $_ -in @('', '.', '..') }) -or $pins.Contains($path)) { throw 'Bad source path.' }
    $pins.Add($path, $Matches[1])
  }
  if ($pins.Count -ne 11 -or $pins['Cargo.lock'] -cne $lock) { throw 'Unexpected pin set.' }
  $scratch = Join-Path $env:RUNNER_TEMP ('comgu-win-home-' + [guid]::NewGuid().ToString('N'))
  $source = Join-Path $scratch 'src'
  $cargoHome = Join-Path $scratch 'cargo'
  foreach ($path in @($scratch, $source, $cargoHome)) { New-Item -ItemType Directory -Path $path | Out-Null }
  $projector = Join-Path $env:GITHUB_WORKSPACE 'scripts/rewrite/windows_home_graph.py'
  if ((Hash-Of $projector) -cne 'ef0c0d0f3430f91d38ab071fbdba685e6792a655dd1455810a7a5ef24a06393c') { throw 'Projector hash mismatch.' }
  foreach ($path in $pins.Keys) {
    $dest = Join-Path $source $path
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest)) | Out-Null
    if ($path -ceq 'assets/comgu-logo.jpg') {
      $inputFile = Join-Path $env:GITHUB_WORKSPACE 'artwork/comgu-logo.jpg'
    } elseif ($path -ceq 'icons/icon.ico') {
      $inputFile = Join-Path $app 'icons/icon.ico.b64'
      if ((Hash-Of $inputFile) -cne '981224db332430a4cd19a243b8f9709c313342abb883c3b2ae36a00bac1ac6bd') { throw 'Icon transport hash mismatch.' }
      $encoded = [IO.File]::ReadAllText($inputFile, [Text.Encoding]::ASCII)
      if ($encoded -cnotmatch '\A[A-Za-z0-9+/]{1534}==\n\z') {
        throw 'Icon encoding invalid.'
      }
      $body = $encoded.Substring(0, $encoded.Length - 1)
      $bytes = [Convert]::FromBase64String($body)
      if ($bytes.Length -ne 1150 -or [Convert]::ToBase64String($bytes) -cne $body) { throw 'Icon encoding invalid.' }
      $out = [IO.File]::Open($dest, [IO.FileMode]::CreateNew)
      try { $out.Write($bytes, 0, $bytes.Length) } finally { $out.Dispose() }
      continue
    } else { $inputFile = Join-Path $app $path }
    if ((Hash-Of $inputFile) -cne $pins[$path]) { throw 'Source transport hash mismatch.' }
    [IO.File]::Copy($inputFile, $dest, $false)
  }
  Verify-Inputs $source $pins

  $phase = 'official pinned Cargo and Rust'

  function Exists-Literal([string]$Path) {
    try { Get-Item -LiteralPath $Path -Force -ErrorAction Stop | Out-Null; return $true }
    catch [System.Management.Automation.ItemNotFoundException] { return $false }
  }
  $stockCargo = Join-Path $env:USERPROFILE '.cargo'
  $homes = @($stockCargo)
  if ($env:CARGO_HOME) { $homes += $env:CARGO_HOME }
  foreach ($homePath in ($homes | Select-Object -Unique)) {
    if ($homePath -notmatch '^[A-Za-z]:\\' -or (Exists-Literal (Join-Path $homePath 'config')) -or
        (Exists-Literal (Join-Path $homePath 'config.toml'))) { throw 'Existing site Cargo configuration not ignored.' }
  }
  $rustup = Get-FirstStockApplicationPath 'rustup.exe'
  if ($rustup -ne (Join-Path $stockCargo 'bin\rustup.exe') -or
      ($env:RUSTUP_HOME -and $env:RUSTUP_HOME -ne (Join-Path $env:USERPROFILE '.rustup'))) {
    throw 'Expected hosted Rustup provenance not available.'
  }
  # Any site-specific trust policy stays in place. This stock lane declines custom
  # wrappers, rustup mirrors and injected credentials rather than removing them.
  if (Get-ChildItem Env: | Where-Object {
      $_.Value -and $_.Name -match '^(?:RUSTUP_(?:DIST_SERVER|UPDATE_ROOT|TOOLCHAIN)|RUSTC(?:_WRAPPER|_WORKSPACE_WRAPPER)?|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_TARGET_.*|CARGO_REGISTR(?:Y|IES)_.*|CARGO_SOURCE_.*|CARGO_BUILD_.*|CARGO_HTTP_.*|CARGO_NET_.*|TAURI_CONFIG|GH_TOKEN|GITHUB_TOKEN|ACTIONS_ID_TOKEN_REQUEST_TOKEN|(?:ALL|HTTPS?)_PROXY|CURL_CA_BUNDLE|SSL_CERT_(?:FILE|DIR)|OPENSSL_CONF|OPENSSL_MODULES|GIT_SSL_CAINFO|RUSTC_BOOTSTRAP)$'
    }) { throw 'Unsupported build environment override.' }
  Set-Location -LiteralPath $source
  # Cargo searches cwd ancestors in addition to the new Cargo home.
  for ($dir = Get-Item -LiteralPath $source; $null -ne $dir; $dir = $dir.Parent) {
    if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unsupported scratch ancestor.' }
    if (Exists-Literal (Join-Path $dir.FullName '.cargo')) {
      throw 'Unexpected ancestor Cargo configuration.'
    }
  }

  $phase = 'projector Python inventory'
  $stockCache = 'C:\hostedtoolcache\windows'
  if ($env:RUNNER_TOOL_CACHE -ine $stockCache) { throw 'Expected hosted tool cache not identified.' }
  $stockDirectories = @('C:\', 'C:\hostedtoolcache', $stockCache,
    (Join-Path $stockCache 'Python'), (Join-Path $stockCache 'Python\3.12.10'),
    (Join-Path $stockCache 'Python\3.12.10\x64'))
  foreach ($stockDirectory in $stockDirectories) {
    $cursor = Get-Item -LiteralPath $stockDirectory -Force
    if (!$cursor.PSIsContainer) { throw 'Expected hosted tool cache directory not identified.' }
    if ($cursor.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Redirected tool cache entry.' }
  }
  $program = Get-Item -LiteralPath (Join-Path $stockCache 'Python\3.12.10\x64\python.exe') -Force
  if ($program.PSIsContainer) { throw 'Expected stock interpreter is not a file.' }
  if ($program.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Redirected stock interpreter.' }
  $python = $program.FullName
  $invocationFlags = @('-I', '-B', '-S')
  $phase = 'projector Python version and import check'
  $checkCode = "import struct, sys, tomllib; sys.exit(17 if sys.platform == 'win32' and sys.version_info[:3] == (3, 12, 10) and struct.calcsize('P') == 8 else 20)"
  $probeArguments = $invocationFlags + @('-c', $checkCode)
  $probe = Invoke-BoundedProjectorPython -Executable $python -WorkingDirectory $source -Argv $probeArguments -TimeoutMs 5000
  if ($probe.Failure) { $phase = "projector Python version and import check: $($probe.Failure)"; throw 'Stock interpreter launch refused.' }
  if ($probe.ExitCode -ne 17) { throw 'Stock interpreter version, host or import refused.' }
  if ($packageRequested) {
    $phase = 'portable ZIP in-memory contract'
    $previewContractArgs = $invocationFlags + @($previewTests, '-q')
    $contract = Invoke-BoundedProjectorPython -Executable $python -WorkingDirectory $source -Argv $previewContractArgs -TimeoutMs 10000
    if ($contract.Failure -or $contract.ExitCode -ne 0) { throw 'Portable ZIP contract tests refused.' }
    Write-Output 'Windows Home portable ZIP in-memory contract PASS.'
  }

  $phase = 'official pinned Cargo and Rust'
  & $rustup toolchain install $pin --profile minimal --no-self-update *> $null
  if ($LASTEXITCODE -ne 0) { throw 'Official pinned Rust unavailable.' }
  $rustc = & $rustup which --toolchain $pin rustc 2>$null
  if ($LASTEXITCODE -ne 0 -or $rustc -isnot [string]) { throw 'Pinned rustc unavailable.' }
  $cargo = & $rustup which --toolchain $pin cargo 2>$null
  if ($LASTEXITCODE -ne 0 -or $cargo -isnot [string]) { throw 'Pinned Cargo unavailable.' }
  $version = & $rustc -vV 2>$null
  if ($LASTEXITCODE -ne 0 -or $version[0] -cne 'rustc 1.100.1 (20ddd0171 2026-11-25)' -or
      $version -cnotcontains "host: $target") { throw 'Unexpected Rust identity.' }
  $cargoVersion = & $cargo --version 2>$null
  if ($LASTEXITCODE -ne 0 -or $cargoVersion -cnotmatch '^cargo 1\.100\.1 \([a-f0-9]{9} 2026-\d{2}-\d{2}\)$') {
    throw 'Unexpected Cargo identity.'
  }
  $env:RUSTC = $rustc
  $env:CARGO_HOME = $cargoHome
  $env:CARGO_NET_RETRY = '1'
  $env:CARGO_HTTP_TIMEOUT = '40'
  $env:CARGO_TERM_COLOR = 'never'
  $env:CARGO_REGISTRIES_CRATES_IO_PROTOCOL = 'sparse'
  if ($env:ImageVersion -cmatch '^\d{8}\.\d+\.\d+$') { Write-Output "Stock image $env:ImageVersion" }


  if ($extraPublicSources -or $linkRequested) {
    $phase = 'public provenance collector pin'
    $publicSourceCollector = Join-Path $env:GITHUB_WORKSPACE 'scripts/rewrite/windows_home_hook_provenance.py'
    if ((Hash-Of $publicSourceCollector) -cne '78cb191361910cfee049dcc54e62f21f97a65e5b0bfb10ae06d9b99c04b01c23') { throw 'Public provenance collector not pinned.' }
  }

  $phase = 'official locked catalog acquisition'
  # Exact Cargo metadata can need off-target archives before filtering its output.
  # Source/lock and original trust checks already passed; fetch pinned crates only.
  & $cargo fetch --locked *> $null
  if ($LASTEXITCODE -ne 0) { throw 'Pinned acquisition failed.' }
  Verify-Inputs $source $pins

  $phase = 'native byte redirection preflight'
  $status = 'FAIL'
  if ($PSVersionTable.PSVersion -lt [version]'7.4') { throw 'Expected native byte redirection unavailable.' }
  $phase = 'offline Cargo metadata'
  $raw = Join-Path $scratch 'windows-metadata.json'
  & $cargo metadata --locked --offline --format-version 1 --filter-platform $target 1>$raw 2>$null
  if ($LASTEXITCODE -ne 0) { throw 'Pinned target metadata failed.' }
  $phase = 'metadata bounds and source integrity'
  if ((Get-Item -LiteralPath $raw).Length -gt 16MB) { throw 'Metadata input exceeds the graph reader limit.' }
  Verify-Inputs $source $pins
  $phase = 'prepare exact graph projector arguments'
  $out = Join-Path $env:RUNNER_TEMP 'comgu-native-home-graph'
  $graphLock = Join-Path $source 'Cargo.lock'
  $graphRegistry = Join-Path $cargoHome 'registry\src'
  $graphArguments = $invocationFlags + @($projector, $raw, $graphLock, $source, $graphRegistry, $out)
  $phase = 'run exact graph projector'
  $projected = Invoke-BoundedProjectorPython -Executable $python -WorkingDirectory $source -Argv $graphArguments -TimeoutMs 20000
  if ($projected.Failure) { $phase = "run exact graph projector: $($projected.Failure)"; throw 'Graph projector launch or lifecycle failure.' }
  if ($projected.ExitCode -ne 0) {
    $phase = switch ($projected.ExitCode) {
      20 { 'projector interpreter or argument preflight' }
      21 { 'projector lock identity' }
      22 { 'projector Cargo JSON framing or version' }
      23 { 'projector package catalog or registry identity' }
      24 { 'projector Windows manifest or target path' }
      25 { 'projector resolver root or node identity' }
      26 { 'projector dependency edge consistency' }
      27 { 'projector target declaration shape' }
      28 { 'projector receipt bounds or write' }
      30 { 'projector other metadata constraint' }
      default { 'projector startup or unexpected status' }
    }
    throw 'Target graph projection failed.'
  }
  $phase = 'review receipt integrity'
  $graph = Join-Path $out 'windows-home-graph.json'
  $hash = Hash-Of $graph
  $sum = Join-Path $out 'windows-home-graph.json.sha256'
  if ((Get-ChildItem -LiteralPath $out -Force).Count -ne 2 -or
      (Get-Item -LiteralPath $graph).Length -gt 2MB -or
      (Get-Item -LiteralPath $sum).Length -ne 90 -or
      [IO.File]::ReadAllText($sum) -cne ("$hash  windows-home-graph.json" + [char]10)) {
    throw 'Receipt integrity failed.'
  }
  Write-Output "Windows Home candidate review graph PASS: commit=$head lock=$lock target=$target sha256=$hash"

  if ($extraPublicSources -or $linkRequested) {
    $phase = 'reproduced reviewed public graph'
    if ($hash -cne '273b9b72b76ba5289465ded7b09232c9373899947a17468665aeaf9d5ee8d881') { throw 'Reviewed graph did not reproduce for source provenance.' }
    $phase = 'public source provenance collector'
    $publicOutput = Join-Path $env:RUNNER_TEMP 'comgu-native-home-public-hook-provenance'
    $publicLock = Join-Path $source 'Cargo.lock'
    $publicArgs = $invocationFlags + @($publicSourceCollector, $graph, $publicLock, $cargoHome, $source, $publicOutput)
    $checked = Invoke-BoundedProjectorPython -Executable $python -WorkingDirectory $source -Argv $publicArgs -TimeoutMs 60000
    if ($checked.Failure) { $phase = "public source provenance collector: $($checked.Failure)"; throw 'Public provenance launch or lifecycle failure.' }
    if ($checked.ExitCode -ne 0) {
      $code = [int]$checked.ExitCode
      $offset = $code - 4096
      $ordinal = [Math]::Floor($offset / 16)
      $category = $offset % 16
      if ($ordinal -ge 1 -and $ordinal -le 57 -and $category -ge 1 -and $category -le 6) {
        $phaseCategory = switch ($category) {
          1 { 'archive file or digest' }
          2 { 'gzip/tar parser or byte budget' }
          3 { 'member path, type or count' }
          4 { 'selected target or manifest' }
          5 { 'member read length' }
          6 { 'other archive constraint' }
        }
        $phase = 'public provenance registry ordinal {0}: {1}' -f $ordinal, $phaseCategory
      } else {
        $phase = switch ($code) {
          31 { 'public provenance input or file bound' }
          32 { 'public provenance graph or lock pin' }
          33 { 'public provenance selected source identities' }
          34 { 'public provenance official cache layout' }
          35 { 'public provenance output bound' }
          36 { 'public provenance other pre-scan or receipt constraint' }
          default { 'public provenance process startup or unexpected exit' }
        }
      }
      throw 'Public provenance rejected exact archive evidence.'
    }
    $phase = 'public provenance receipt integrity'
    $publicName = 'windows-hook-provenance.json'
    $publicFile = Join-Path $publicOutput $publicName
    $publicSum = Join-Path $publicOutput "$publicName.sha256"
    $publicDigest = Hash-Of $publicFile
    [void](Hash-Of $publicSum)
    if ((Get-ChildItem -LiteralPath $publicOutput -Force).Count -ne 2 -or
        (Get-Item -LiteralPath $publicFile).Length -gt 1MB -or
        (Get-Item -LiteralPath $publicSum).Length -ne (67 + $publicName.Length) -or
        [IO.File]::ReadAllText($publicSum) -cne ("$publicDigest  $publicName" + [char]10)) {
      throw 'Unexpected public provenance receipt shape.'
    }
    Write-Output "Windows Home public hook provenance PASS: graph=$hash sha256=$publicDigest source_behavior_and_hook_execution=NOT_RUN"
  }

  if ($linkRequested) {
    $phase = 'reviewed Windows source receipt gate'
    if ($publicDigest -cne '7241121cb654548a359c0678d760dca329158fc14e5e3e96f22b10cd6bd5ea5d') { throw 'Reviewed Windows source receipt did not reproduce.' }
    $phase = 'refuse inherited compiler overrides'
    # Recognize the flags and target variants consumed by the verified native scripts.
    # Reject them both before and after the stock shell; never clear inherited settings.
    function Assert-NoCompilerOverride {
      if (Get-ChildItem Env: | Where-Object {
          $_.Value -and $_.Name -match '^(?:CL|_CL_|LINK|_LINK_|MSVC_TOOL_PATH|CC(?:_.+)?|CXX(?:_.+)?|CXXSTDLIB(?:_.+)?|AR(?:_.+)?|RC(?:_.+)?|CFLAGS(?:_.+)?|CXXFLAGS(?:_.+)?|ARFLAGS(?:_.+)?|(?:HOST|TARGET)_(?:CC|CXX|CXXSTDLIB(?:_STATIC)?|AR|RC|CFLAGS|CXXFLAGS|ARFLAGS)|CROSS_COMPILE|CRATE_CC_NO_DEFAULTS|RUSTC_(?:WRAPPER|WORKSPACE_WRAPPER)|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_TARGET_.*|STATIC_VCRUNTIME|__TAURI_WORKSPACE__|TAURI_(?:CONFIG|ANDROID_PROJECT_PATH|REMOVE_UNUSED_COMMANDS)|REMOVE_UNUSED_COMMANDS)$'
        }) { throw 'Unsupported compiler or build-content override.' }
    }
    Assert-NoCompilerOverride
    $phase = 'refuse inherited developer shell'
    if (Get-ChildItem Env: | Where-Object {
        $_.Value -and $_.Name -match '^(?:INCLUDE|LIB|LIBPATH|VSINSTALLDIR|VCINSTALLDIR|VCToolsInstallDir|VisualStudioVersion|VSCMD_VER|VSCMD_ARG_.+|WindowsSdkDir|WindowsSDKVersion)$'
      }) { throw 'Unsupported inherited developer shell.' }
    $phase = 'stock VS developer shell script identity'
    $stockVS = Join-Path $env:ProgramFiles 'Microsoft Visual Studio\18\Enterprise'
    $devShell = Join-Path $stockVS 'Common7\Tools\Launch-VsDevShell.ps1'
    # Trust reviewed stock provider toolset only; no install or fallback.
    $devFile = Get-Item -LiteralPath $devShell -Force
    if ($devFile.PSIsContainer -or ($devFile.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
      throw 'Expected stock developer shell file not identified.'
    }
    $phase = 'stock VS developer shell activation'
    & $devShell -Arch amd64 -HostArch amd64 -SkipAutomaticLocation *> $null
    $phase = 'refuse compiler overrides after VS activation'
    Assert-NoCompilerOverride
    $phase = 'reviewed Rust context after VS activation'
    if ($env:RUSTC -cne $rustc -or $env:CARGO_HOME -cne $cargoHome) {
      throw 'Unexpected toolchain context after developer shell.'
    }
    $tool = [regex]::Escape((Join-Path $stockVS 'VC\Tools\MSVC'))
    $sdk = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'Windows Kits\10\bin\10.0.26100.0\x64\rc.exe'
    $phase = 'locate stock msvc x64 compiler'
    $cl = Get-FirstStockApplicationPath 'cl.exe'
    $phase = 'stock Visual Studio version'
    if ($env:VisualStudioVersion -notmatch '^18(?:\.\d+){1,3}$') { throw 'Reviewed stock build tool constraint not met.' }
    $phase = 'stock Visual Studio x64 target'
    if ($env:VSCMD_ARG_TGT_ARCH -notin @('x64','amd64')) { throw 'Reviewed stock build tool constraint not met.' }
    $phase = 'stock Windows SDK version'
    if ($env:WindowsSDKVersion -notmatch '^10\.0\.26100\.0[\\/]?$') { throw 'Reviewed stock build tool constraint not met.' }
    $phase = 'stock MSVC compiler path'
    if ($cl -notmatch "^$tool\\[0-9.]+\\bin\\Hostx64\\x64\\cl\.exe$") { throw 'Reviewed stock build tool constraint not met.' }
    $phase = 'stock Windows SDK resource compiler directory'
    $sdkBin = Split-Path $sdk -Parent
    $sdkDirectory = Get-Item -LiteralPath $sdkBin -Force
    if (!$sdkDirectory.PSIsContainer -or ($sdkDirectory.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $sdkBin.Contains(';')) { throw 'Expected regular stock SDK compiler directory.' }
    $phase = 'stock Windows SDK resource compiler leaf'
    $rc = $sdk
    $rcItem = Get-Item -LiteralPath $rc -Force
    if ($rcItem.PSIsContainer -or ($rcItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
      throw 'Expected regular stock SDK resource compiler file.'
    }
    $phase = 'stock MSVC toolset directory'
    if ($env:VCToolsInstallDir.TrimEnd('\') -ne (Split-Path (Split-Path (Split-Path (Split-Path $cl -Parent) -Parent) -Parent) -Parent)) { throw 'Reviewed stock build tool constraint not met.' }
    # link.exe also exists in other Windows tool suites. Derive only the
    # exact siblings in the already accepted stock x64 compiler directory.
    $phase = 'stock MSVC compiler directory identity'
    $compilerBin = Split-Path $cl -Parent
    $compilerDir = Get-Item -LiteralPath $compilerBin -Force
    if (!$compilerDir.PSIsContainer -or ($compilerDir.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $compilerBin.Contains(';')) { throw 'Expected regular stock compiler directory.' }
    $phase = 'stock MSVC linker sibling'
    $linker = Join-Path $compilerBin 'link.exe'
    $linkItem = Get-Item -LiteralPath $linker -Force
    if ($linkItem.PSIsContainer -or ($linkItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
      throw 'Expected regular stock linker file.'
    }
    $phase = 'stock MSVC librarian sibling'
    $librarian = Join-Path $compilerBin 'lib.exe'
    $libItem = Get-Item -LiteralPath $librarian -Force
    if ($libItem.PSIsContainer -or ($libItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
      throw 'Expected regular stock librarian file.'
    }
    $phase = 'stock compiler file type'
    $leaf = Get-Item -LiteralPath $cl -Force
    if ($leaf.PSIsContainer -or ($leaf.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
      throw 'Expected regular stock build executable.'
    }
    $phase = 'stock MSVC and SDK command precedence'
    # Only the two checked provider directories precede the old search path.
    # This is process-local; all inherited PATH entries and policy are retained.
    $env:Path = $compilerBin + ';' + $sdkBin + ';' + $env:Path
    $phase = 'stock MSVC first cl command'
    Assert-FirstStockApplicationPath 'cl.exe' $cl
    $phase = 'stock MSVC first link command'
    Assert-FirstStockApplicationPath 'link.exe' $linker
    $phase = 'stock MSVC first lib command'
    Assert-FirstStockApplicationPath 'lib.exe' $librarian
    $phase = 'stock SDK first rc command'
    Assert-FirstStockApplicationPath 'rc.exe' $rc
    $phase = 'reviewed compile directory and source integrity'
    if ((Get-Location).Path -cne $source) { throw 'Unexpected compilation directory.' }
    Verify-Inputs $source $pins
    $env:CARGO_TARGET_DIR = Join-Path $scratch 'link-target'
    # Exact checked local paths, without embedded argument quoting. Windows cc
    # consumes a complete existing path before attempting to split argv.
    $env:CC = $cl
    $env:CXX = $cl
    $env:AR = $librarian
    $env:RC = $rc
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $linker

    $phase = 'Windows offline compile/link'
    $compileAttempted = $true
    $diag = [Collections.Generic.HashSet[string]]::new()
    # Cargo offline is not an OS egress sandbox for build hooks. The authorized
    # build must already have independent hook-source approval. No raw child output.
    & $cargo build --locked --offline --release --target $target --bin comgu-native-home --jobs 2 2>&1 |
      ForEach-Object {
        $line = [string]$_
        if ($diag.Count -lt 8 -and $line.Length -le 1024 -and
            $line -cmatch '\berror\[(E[0-9]{4})\]:|\b(LNK[0-9]{4})\b|\b(RC[0-9]{4})\b') {
          $fixedCode = if ($Matches[1]) { $Matches[1] } elseif ($Matches[2]) { $Matches[2] } else { $Matches[3] }
          [void]$diag.Add($fixedCode)
        }
      }
    $buildExit = $LASTEXITCODE
    if ($buildExit -ne 0) {
      if ($buildExit -ge 1 -and $buildExit -le 255) { Write-Output "Windows Cargo exit $buildExit" }
      foreach ($code in ($diag | Sort-Object)) { Write-Output "Windows compiler diagnostic $code" }
      throw 'Native compile/link failed.'
    }
    Verify-Inputs $source $pins

    $phase = 'read-only AMD64 PE receipt'
    $artifact = Join-Path $env:CARGO_TARGET_DIR "$target/release/comgu-native-home.exe"
    $item = Get-Item -LiteralPath $artifact -Force
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
      throw 'Expected regular linked file.'
    }
    $stream = [IO.File]::OpenRead($artifact)
    try {
      $reader = [IO.BinaryReader]::new($stream)
      $bytes = $stream.Length
      if ($bytes -lt 90 -or $bytes -gt 128MB -or $reader.ReadUInt16() -ne 0x5a4d) {
        throw 'Invalid or out-of-bound DOS image.'
      }
      $stream.Position = 60
      $offset = [int64]$reader.ReadUInt32()
      if ($offset -lt 64 -or $offset -gt ($bytes - 26)) { throw 'Invalid PE header bound.' }
      $stream.Position = $offset
      if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) { throw 'Not AMD64 PE.' }
      $stream.Position = $offset + 20
      $optionalSize = $reader.ReadUInt16()
      if ($optionalSize -lt 112 -or ($offset + 24 + $optionalSize) -gt $bytes) {
        throw 'Missing or out-of-range optional header.'
      }
      $flags = $reader.ReadUInt16()
      if (!($flags -band 0x0002) -or ($flags -band 0x2000) -or $reader.ReadUInt16() -ne 0x020b) {
        throw 'Not a PE32+ executable.'
      }
      $stream.Position = 0
      $exeHash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)).ToLowerInvariant()
    } finally { $stream.Dispose() }
    Write-Output "Windows Home compile/link PASS: commit=$head lock=$lock graph=$hash provenance=$publicDigest target=$target rust=1.100.1 pe=AMD64-PE32+ bytes=$bytes sha256=$exeHash"
    $compileLinked = $true
    if ($packageRequested) {
      $phase = 'reviewed package-only source pin'
      if ((Hash-Of $packager) -cne $packagerPin) {
        throw 'Reviewed package-only helper is not pinned.'
      }
      $phase = 'reviewed side-by-side package-only rehearsal'
      & $packager -OwnedLinkScratch $scratch -ExpectedPeSha256 $exeHash
      if ($LASTEXITCODE -eq 2) { throw 'Package-only verification did not run.' }
      if ($LASTEXITCODE -ne 0) {
        $packageStatus = 'FAIL'
        throw 'Package-only verification refused.'
      }
      $packageStatus = 'PASS'

      $phase = 'owned portable ZIP inputs and scratch'
      if ((Hash-Of $previewHelper) -cne $previewHelperPin) { throw 'Portable preview helper changed.' }
      $previewDir = Join-Path $scratch 'portable-home-preview'
      foreach ($dir in @($scratch, $env:CARGO_TARGET_DIR, (Join-Path $env:CARGO_TARGET_DIR $target),
                         (Split-Path -LiteralPath $artifact))) {
        $dirItem = Get-Item -LiteralPath $dir -Force
        if (!$dirItem.PSIsContainer -or ($dirItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
          throw 'Expected plain portable ZIP scratch.'
        }
      }
      if (Test-Path -LiteralPath $previewDir) { throw 'Portable ZIP scratch already exists.' }
      $created = New-Item -ItemType Directory -Path $previewDir
      if (!$created.PSIsContainer -or ($created.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Portable ZIP scratch creation refused.'
      }
      $phase = 'same-job portable ZIP assembly and readback'
      $portableStatus = 'FAIL'
      $previewArgs = $invocationFlags + @($previewHelper, $bytes.ToString([cultureinfo]::InvariantCulture), $exeHash)
      $preview = Invoke-BoundedProjectorPython -Executable $python -WorkingDirectory $previewDir -Argv $previewArgs -TimeoutMs 30000
      if ($preview.Failure -or $preview.ExitCode -ne 0) { throw 'Portable ZIP assembly refused.' }
      $previewZip = Join-Path $previewDir 'ComGu-Native-Home-Preview-windows-x64.zip'
      $previewHash = Hash-Of $previewZip
      $previewBytes = (Get-Item -LiteralPath $previewZip -Force).Length
      if ($previewBytes -le $bytes -or $previewBytes -gt ($bytes + 1024)) { throw 'Portable ZIP size refused.' }
      Write-Output "Windows Home portable ZIP PASS kind=internal_preview architecture=x64 zip_bytes=$previewBytes zip_sha256=$previewHash payload_verified=$exeHash"
    }
  }
} catch {
  if ($packageRequested -and $packageStatus -ceq 'PASS') {
    Write-Output "Windows Home portable ZIP ${portableStatus}: $phase."
  } elseif ($packageRequested -and $compileLinked) {
    Write-Output "Windows Home side-by-side packaging-only ${packageStatus}: $phase."
  } elseif ($linkRequested) {
    if ($compileAttempted) { Write-Output "Windows Home compile/link FAIL: $phase." }
    else { Write-Output "Windows Home compile/link NOT_RUN: $phase." }
  } else {
    Write-Output "Windows Home candidate review graph ${status}: $phase."
  }
  exit 1
} finally {
  if ($packageRequested) {
    Write-Output 'Windows Home executable launch, WebView, installation and release NOT_RUN.'
  } elseif ($linkRequested) {
    Write-Output 'Windows Home executable launch, WebView, packaging and release NOT_RUN.'
  } else {
    Write-Output 'Windows Home compile/link, executable launch, WebView, packaging and release NOT_RUN.'
  }
}
exit 0
