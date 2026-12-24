# Draft: explicitly approved disposable GitHub Windows runner only. No child process, install, or write.
[CmdletBinding()]
param([switch]$ProbeDisposable, [string]$ExpectedCargoSha256, [string]$ExpectedRustcSha256)
$ErrorActionPreference = 'Stop'

function LocalRegularFile([string]$Path) {
    if (-not [IO.Path]::IsPathFullyQualified($Path) -or $Path -notmatch '^[A-Za-z]:\\') { return $null }
    $file = Get-Item -LiteralPath $Path -ErrorAction SilentlyContinue
    if ($null -eq $file -or $file.PSIsContainer) { return $null }
    for ($component = $file; $null -ne $component;) {
        if (($component.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return $null }
        if ($component.PSIsContainer) { $component = $component.Parent } else { $component = $component.Directory }
    }
    return $file
}

function MatchPin([string]$Path, [string]$Expected) {
    if ($Expected -cnotmatch '^[a-f0-9]{64}$') { return $false }
    $file = LocalRegularFile $Path
    if ($null -eq $file -or $file.Length -le 0 -or $file.Length -gt 512MB) { return $false }
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $file.FullName).Hash.ToLowerInvariant() -ceq $Expected
}

function HostedPreflight {
    if (-not $ProbeDisposable -or $env:GITHUB_ACTIONS -cne 'true' -or
        $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or
        $env:RUNNER_ARCH -cne 'X64' -or -not [Environment]::Is64BitProcess) {
        return [ordered]@{ status='NOT_RUN'; scope='approved_hosted_windows_only' }
    }
    $msvc = $false; $sdk = $false; $rust = $false
    $versionFile = LocalRegularFile (Join-Path $env:ProgramFiles 'Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt')
    if ($null -ne $versionFile -and $versionFile.Length -gt 0 -and $versionFile.Length -lt 128) {
        $toolVersion = [IO.File]::ReadAllText($versionFile.FullName).Trim()
        if ($toolVersion -cmatch '^[0-9]{1,2}\.[0-9]{1,3}\.[0-9]{1,8}$') {
            $tools = Join-Path $env:ProgramFiles "Microsoft Visual Studio\2022\Enterprise\VC\Tools\MSVC\$toolVersion"
            $msvc = ($null -ne (LocalRegularFile (Join-Path $tools 'bin\Hostx64\x64\cl.exe')) -and
                     $null -ne (LocalRegularFile (Join-Path $tools 'bin\Hostx64\x64\link.exe')) -and
                     $null -ne (LocalRegularFile (Join-Path $tools 'lib\x64\vcruntime.lib')))
        }
    }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10'
    $sdk = ($null -ne (LocalRegularFile (Join-Path $kits 'bin\10.0.26100.0\x64\rc.exe')) -and
            $null -ne (LocalRegularFile (Join-Path $kits 'include\10.0.26100.0\um\Windows.h')) -and
            $null -ne (LocalRegularFile (Join-Path $kits 'lib\10.0.26100.0\um\x64\kernel32.lib')))
    foreach ($toolchain in @('1.100.1-x86_64-pc-windows-msvc','stable-x86_64-pc-windows-msvc')) {
        $bin = Join-Path $env:USERPROFILE ".rustup\toolchains\$toolchain\bin"
        if ((MatchPin (Join-Path $bin 'cargo.exe') $ExpectedCargoSha256) -and
            (MatchPin (Join-Path $bin 'rustc.exe') $ExpectedRustcSha256)) { $rust = $true; break }
    }
    $envOverride = $false
    foreach ($name in @('WEBVIEW2_BROWSER_EXECUTABLE_FOLDER','WEBVIEW2_USER_DATA_FOLDER',
                        'WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS','WEBVIEW2_CHANNEL_SEARCH_KIND',
                        'WEBVIEW2_RELEASE_CHANNELS','WEBVIEW2_RELEASE_CHANNEL_PREFERENCE',
                        'WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER','WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER','TAURI_WEBVIEW_AUTOMATION')) {
        if ([Environment]::GetEnvironmentVariable($name,'Process')) { $envOverride = $true }
    }
    $machine = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine,[Microsoft.Win32.RegistryView]::Registry64)
    $evergreen = $false; $inPrivateApiFloor = $false
    try {
        $runtime = $machine.OpenSubKey('SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',$false)
        if ($null -ne $runtime) {
            try {
                $rawVersion = $runtime.GetValue('pv',$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                if ($rawVersion -is [string] -and $runtime.GetValueKind('pv') -eq [Microsoft.Win32.RegistryValueKind]::String -and
                    $rawVersion -cmatch '^[0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6}$') {
                    $version = [version]$rawVersion
                    $evergreen = $version -gt [version]'0.0.0.0'
                    $inPrivateApiFloor = $version -ge [version]'101.0.1210.39'
                }
            } finally { $runtime.Dispose() }
        }
    } finally { $machine.Dispose() }
    # Do not read policy *values*. Any relevant policy setting stays in effect; do not silently proceed to smoke.
    $policy = $false
    foreach ($hive in @([Microsoft.Win32.RegistryHive]::LocalMachine,[Microsoft.Win32.RegistryHive]::CurrentUser)) {
        foreach ($view in @([Microsoft.Win32.RegistryView]::Registry64,[Microsoft.Win32.RegistryView]::Registry32)) {
            $registry = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive,$view)
            try {
                foreach ($name in @('BrowserExecutableFolder','UserDataFolder','AdditionalBrowserArguments','ChannelSearchKind','ReleaseChannels','ReleaseChannelPreference')) {
                    $entry = $registry.OpenSubKey("Software\Policies\Microsoft\Edge\WebView2\$name",$false)
                    if ($null -ne $entry) { try { if ($entry.ValueCount -gt 0) { $policy = $true } } finally { $entry.Dispose() } }
                }
            } finally { $registry.Dispose() }
        }
    }
    return [ordered]@{
        status='PRESENCE_ONLY'; documented_stock_image_match=($env:ImageVersion -ceq '20261213.363.1');
        msvc_x64_files=$msvc; windows_sdk_26100_files=$sdk; installed_windows_rust_toolchain_exact_sha256=$rust;
        machine_evergreen_webview2_registration=$evergreen; webview2_inprivate_documented_floor_met=$inPrivateApiFloor;
        relevant_webview2_environment_override_present=$envOverride; relevant_webview2_policy_present=$policy;
        offline_build_boundary='NOT_RUN'; native_build='NOT_RUN'; webview_smoke='NOT_RUN'
    }
}

try { HostedPreflight | ConvertTo-Json -Compress -Depth 3 }
catch { '{"status":"NOT_RUN","scope":"read_only_probe_error"}' }
