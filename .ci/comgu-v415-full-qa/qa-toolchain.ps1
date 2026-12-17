# QA-only tool identity checks for clean GitHub-hosted Windows.
# Dot-sourced functions only. No installation, networking, or command fallback.
function Select-QaFirstApplication([object[]]$Found, [string]$Leaf) {
  $first = $Found | Select-Object -First 1
  if (!$first -or $first.Path -isnot [string] -or ![IO.Path]::IsPathFullyQualified($first.Path) -or
      [IO.Path]::GetFileName($first.Path) -ine $Leaf) { throw 'QA could not select one absolute application path' }
  [IO.Path]::GetFullPath($first.Path)
}

function Test-QaSingleApplicationSelection {
  $expected = 'C:\hostedtoolcache\windows\node\22.24.0\x64\node.exe'
  $other = 'C:\Program Files\nodejs\node.exe'
  $both = @([pscustomobject]@{Path=$expected;Source=$expected},
    [pscustomobject]@{Path=$other;Source=$other})
  # Reproduce the observed red case: multiline .Source coerces to one nonexistent command path.
  $old = [string]$both.Source
  if ($old -ceq $expected -or !$old.Contains($expected) -or !$old.Contains($other)) {
    throw 'QA duplicate-command regression did not reproduce the former selector'
  }
  if ((Select-QaFirstApplication $both 'node.exe') -cne $expected -or
      (Select-QaFirstApplication @($both[1],$both[0]) 'node.exe') -cne $other) {
    throw 'QA duplicate-command selector did not keep the first and only first path'
  }
  $refusals = 0
  foreach ($bad in @([pscustomobject]@{Path='node.exe'},[pscustomobject]@{Path='C:\stock\other.exe'},
      [pscustomobject]@{Path=@($expected,$other)})) {
    try { $null = Select-QaFirstApplication @($bad,$both[0]) 'node.exe' } catch { $refusals++ }
  }
  if ($refusals -ne 3) { throw 'QA selector allowed malformed first application or silently switched to second' }
  Write-Output 'PREFLIGHT TOOL SELECTOR PASS duplicate candidates reproduce old failure and select exactly one'
}

function Get-QaHostedArchitecture {
  if (!$IsWindows -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:GITHUB_ACTIONS -cne 'true' -or
      $env:RUNNER_ARCH -cnotin @('X64','ARM64')) { throw 'QA toolchain guard is not hosted Windows' }
  $env:RUNNER_ARCH.ToLowerInvariant()
}

function Get-QaToolCache {
  $null = Get-QaHostedArchitecture
  if (!$env:RUNNER_TOOL_CACHE -or ![IO.Path]::IsPathFullyQualified($env:RUNNER_TOOL_CACHE) -or
      !(Test-Path -LiteralPath $env:RUNNER_TOOL_CACHE -PathType Container)) { throw 'QA runner tool cache is unavailable' }
  [IO.Path]::GetFullPath($env:RUNNER_TOOL_CACHE)
}

function Resolve-QaPowerShell {
  $arch = Get-QaHostedArchitecture
  $selected = [IO.Path]::GetFullPath((Join-Path $PSHOME 'pwsh.exe'))
  $program = [Environment]::GetFolderPath('ProgramFiles')
  $expected = [IO.Path]::GetFullPath((Join-Path $program 'PowerShell\7\pwsh.exe'))
  $actual = [Environment]::ProcessPath
  if (!$actual -or ![IO.Path]::IsPathFullyQualified($actual) -or $selected -ine $expected -or
      [IO.Path]::GetFullPath($actual) -ine $selected -or !(Test-Path -LiteralPath $selected -PathType Leaf) -or
      [System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString().ToLowerInvariant() -cne $arch -or
      $PSVersionTable.PSEdition -cne 'Core' -or $PSVersionTable.PSVersion.ToString() -cnotmatch '^7[.][0-9]+[.][0-9]+$') {
    throw 'QA running PowerShell is not the verified official Windows 7 executable and runner architecture'
  }
  $selected
}

function Resolve-QaNode {
  $arch = Get-QaHostedArchitecture
  $dir = Join-Path (Get-QaToolCache) 'node'
  $selected = Select-QaFirstApplication @(Get-Command -All -Name node.exe -CommandType Application -ErrorAction Stop) 'node.exe'
  $relative = [IO.Path]::GetRelativePath($dir,$selected)
  if ($relative -inotmatch '^22[.][0-9]+[.][0-9]+\\(x64|arm64)\\node[.]exe$' -or
      !(Test-Path -LiteralPath $selected -PathType Leaf)) { throw 'QA selected executable is not in the official Node 22 cache' }
  $parts = $relative -split '\\'
  if ($parts[1] -cne $arch) { throw 'QA cached Node architecture does not match the native runner' }
  $probe = 'const fs=require("node:fs"); const q=process.argv[1]; console.log(JSON.stringify({p:process.platform,a:process.arch,v:process.versions.node,same:fs.realpathSync(process.execPath).toLowerCase()===fs.realpathSync(q).toLowerCase()}));'
  $value = & $selected -e $probe $selected
  if ($LASTEXITCODE -ne 0 -or $value -isnot [string]) { throw 'QA selected Node runtime did not identify itself once' }
  $meta = $value | ConvertFrom-Json
  if ($meta.p -cne 'win32' -or $meta.a -cne $arch -or $meta.v -cne $parts[0] -or $meta.same -cne $true) {
    throw 'QA selected Node binary/version/architecture differs from the pinned setup cache'
  }
  $selected
}

function Resolve-QaGo {
  $arch = Get-QaHostedArchitecture
  $suffix = if ($arch -ceq 'x64') {'amd64'} else {'arm64'}
  $expected = [IO.Path]::GetFullPath((Join-Path (Get-QaToolCache) ("go\1.27.5\{0}\bin\go.exe" -f $arch)))
  $selected = Select-QaFirstApplication @(Get-Command -All -Name go.exe -CommandType Application -ErrorAction Stop) 'go.exe'
  if ($selected -ine $expected -or !(Test-Path -LiteralPath $selected -PathType Leaf)) {
    throw 'QA selected Go is not the exact official go1.27.5 cache executable'
  }
  $value = & $selected version
  if ($LASTEXITCODE -ne 0 -or $value -isnot [string] -or $value -cne ("go version go1.27.5 windows/{0}" -f $suffix)) {
    throw 'QA selected Go version or native architecture differed'
  }
  $selected
}
