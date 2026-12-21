# Draft, for the already-approved disposable stock CI image only; no writes or subprocess.
[CmdletBinding()]
param(
    [switch]$CheckForApprovedBuild,
    [string]$CargoSha256,
    [string]$RustcSha256
)
$ErrorActionPreference = 'Stop'

function RegularFile([string]$Path) {
    if ($Path -cnotmatch '^C:\\' -or -not [IO.Path]::IsPathFullyQualified($Path)) { return $null }
    $file = Get-Item -LiteralPath $Path -ErrorAction SilentlyContinue
    if ($null -eq $file -or $file.PSIsContainer) { return $null }
    for ($item = $file; $null -ne $item;) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $null }
        if ($item.PSIsContainer) { $item = $item.Parent } else { $item = $item.Directory }
    }
    return $file
}

function PinMatches([string]$Path,[string]$Digest) {
    if ($Digest -cnotmatch '^[0-9a-f]{64}$') { return $false }
    $file = RegularFile $Path
    if ($null -eq $file -or $file.Length -le 0 -or $file.Length -gt 512MB) { return $false }
    return (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -ceq $Digest
}

function Status {
    if (-not $CheckForApprovedBuild -or $env:GITHUB_ACTIONS -cne 'true' -or
        $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or
        $env:RUNNER_ARCH -cne 'X64' -or -not [Environment]::Is64BitProcess -or
        $env:ImageVersion -cne '20261213.340.1' -or
        $env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or
        $env:GITHUB_REF -cne 'refs/heads/rewrite/v5-native' -or
        $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or $env:GITHUB_RUN_ATTEMPT -cne '1') {
        return 'IMAGE_CONTEXT_MISMATCH'
    }
    if ($CargoSha256 -cnotmatch '^[0-9a-f]{64}$' -or $RustcSha256 -cnotmatch '^[0-9a-f]{64}$') {
        return 'WINDOWS_TOOLCHAIN_PIN_MISSING'
    }
    $vs = 'C:\Program Files\Microsoft Visual Studio\18\Enterprise'
    $kits = 'C:\Program Files (x86)\Windows Kits\10'
    $versionFile = RegularFile (Join-Path $vs 'VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt')
    if ($null -eq $versionFile -or $versionFile.Length -le 0 -or $versionFile.Length -gt 128) { return 'MSVC_MISMATCH' }
    $toolVersion = [IO.File]::ReadAllText($versionFile.FullName).Trim()
    if ($toolVersion -cnotmatch '^[0-9]{2}\.[0-9]{1,3}\.[0-9]{1,8}$') { return 'MSVC_MISMATCH' }
    $tools = Join-Path $vs "VC\Tools\MSVC\$toolVersion"
    foreach ($file in @('bin\Hostx64\x64\cl.exe','bin\Hostx64\x64\link.exe','lib\x64\vcruntime.lib','include\vcruntime.h')) {
        if ($null -eq (RegularFile (Join-Path $tools $file))) { return 'MSVC_MISMATCH' }
    }
    foreach ($file in @('bin\10.0.26100.0\x64\rc.exe','include\10.0.26100.0\um\Windows.h','lib\10.0.26100.0\um\x64\kernel32.lib','lib\10.0.26100.0\ucrt\x64\ucrt.lib')) {
        if ($null -eq (RegularFile (Join-Path $kits $file))) { return 'WINDOWS_SDK_MISMATCH' }
    }
    $hit = $false
    if ($env:USERPROFILE -cnotmatch '\AC:\\Users\\[A-Za-z][A-Za-z0-9_-]{0,63}\z') { return 'RUST_PREFIX_MISMATCH' }
    $profileName = [IO.Path]::GetFileName($env:USERPROFILE)
    if ($profileName -match '\A(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])\z') { return 'RUST_PREFIX_MISMATCH' }
    foreach ($path in @('1.100.1-x86_64-pc-windows-msvc','stable-x86_64-pc-windows-msvc')) {
        $rt = Join-Path $env:USERPROFILE ".rustup\toolchains\$path"
        if ((PinMatches (Join-Path $rt 'bin\cargo.exe') $CargoSha256) -and
            (PinMatches (Join-Path $rt 'bin\rustc.exe') $RustcSha256)) { $hit = $true; break }
    }
    if (-not $hit) { return 'RUST_EXECUTABLE_MISMATCH' }
    return 'FILES_MATCH_CANDIDATE_PINS_ONLY'
}

try { $status = Status } catch { $status = 'READ_ONLY_ERROR' }
# Never treat this process status as permission to run Cargo. No isolation check is provided here.
[ordered]@{ status=$status; windows_target='x86_64-pc-windows-msvc'; build='NOT_RUN'; smoke='NOT_RUN' } |
    ConvertTo-Json -Compress -Depth 2
if ($status -cne 'FILES_MATCH_CANDIDATE_PINS_ONLY') { exit 3 }
