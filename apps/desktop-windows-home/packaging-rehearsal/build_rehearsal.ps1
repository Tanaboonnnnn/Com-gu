[CmdletBinding(DefaultParameterSetName='Package')]
param(
    [Parameter(Mandatory=$true,ParameterSetName='Package')][string]$OwnedLinkScratch,
    [Parameter(Mandatory=$true,ParameterSetName='Package')][string]$ExpectedPeSha256,
    [Parameter(Mandatory=$true,ParameterSetName='StockOnly')][switch]$PreflightOnly
)
$stockOnly=$PSCmdlet.ParameterSetName -ceq 'StockOnly'
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$false
$phase='reviewed packaging scope'
$nativeAttempted=$false
# Private child phase of an exact reviewed branch job only. This environment
# check is not authority outside that job. No task, app or package is launched.
function Plain([string]$Path,[bool]$Directory) {
    $item=Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -ne $Directory -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected ordinary packaging path.'
    }
    return $item
}
function StockPlain([string]$Path,[bool]$Directory) {
    if ($Path -cnotmatch '\AC:\\(?:[A-Za-z0-9 ().-]+\\)*[A-Za-z0-9 ().-]+\z') {
        throw 'Stock tool path not accepted.'
    }
    $cursor='C:\'
    [void](Plain $cursor $true)
    $parts=$Path.Substring(3).Split('\')
    for ($i=0;$i -lt $parts.Length;$i++) {
        $cursor=Join-Path $cursor $parts[$i]
        $item=Plain $cursor ($Directory -or $i -lt ($parts.Length - 1))
    }
    return $item
}
function Digest([string]$File) {
    [void](Plain $File $false)
    return (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
}
function FixedRow([object]$Rows,[string[]]$Expected) {
    if ($Rows.Length -ne 1 -or $Rows[0].Length -ne $Expected.Length) { throw 'Unexpected MSI row count.' }
    for ($i=0;$i -lt $Expected.Length;$i++) {
        if ($Rows[0][$i] -cne $Expected[$i]) { throw 'Unexpected MSI row.' }
    }
}
function LongFileName([string]$Name) {
    $parts=$Name.Split('|')
    if ($parts.Length -lt 1 -or $parts.Length -gt 2 -or (!$parts[-1])) {
        throw 'Unexpected MSI local file name.'
    }
    return $parts[-1]
}
try {
    if ($env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or
        $env:GITHUB_REF -cne 'refs/heads/rewrite/v5-native' -or
        $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or
        $env:GITHUB_RUN_ATTEMPT -cne '1' -or
        $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
        $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ARCH -cne 'X64' -or
        $env:ImageVersion -cne '20261213.340.1' -or
        $env:COMGU_WINDOWS_PACKAGE_REHEARSAL_OPT_IN -cne 'true' -or
        $env:COMGU_WINDOWS_HOME_REVIEWED_SHA -cnotmatch '^[a-f0-9]{40}$' -or
        $env:COMGU_WINDOWS_HOME_REVIEWED_SHA -cne $env:GITHUB_SHA -or
        (!$stockOnly -and $ExpectedPeSha256 -cnotmatch '^[a-f0-9]{64}$') -or
        $PSVersionTable.PSVersion -lt [version]'7.4') {
        throw 'Reviewed packaging scope not met.'
    }
    if (!$stockOnly) {
        $phase='owned build output'
        $scratch=(Plain $OwnedLinkScratch $true).FullName
        $runnerRoot=(Plain $env:RUNNER_TEMP $true).FullName
        if ((Split-Path $scratch -Leaf) -cnotmatch '^comgu-win-home-[a-f0-9]{32}$' -or
            ![string]::Equals((Split-Path $scratch -Parent),$runnerRoot,[StringComparison]::OrdinalIgnoreCase)) {
            throw 'Reviewed disposable build root required.'
        }
        $targetDir=Join-Path $scratch 'link-target'
        $tripleDir=Join-Path $targetDir 'x86_64-pc-windows-msvc'
        $release=Join-Path $tripleDir 'release'
        foreach ($dir in @($targetDir,$tripleDir,$release)) { [void](Plain $dir $true) }
        $linkedPe=Join-Path $release 'comgu-native-home.exe'
        $peSize=(Plain $linkedPe $false).Length
        if ($peSize -lt 90 -or $peSize -gt 128MB -or (Digest $linkedPe) -cne $ExpectedPeSha256) {
            throw 'Exact same-job linked payload required.'
        }
    }

    $phase='stock Windows package compiler and archive tools'
    $wixExpected='C:\Program Files (x86)\WiX Toolset v3.14'
    $zipHome='C:\Program Files\7-Zip'
    $slash=[char[]]@([char]92,[char]47)
    $phase='stock WiX installation root'
    if (!$env:WIX -or ![string]::Equals($env:WIX.TrimEnd($slash),$wixExpected,[StringComparison]::OrdinalIgnoreCase)) {
        throw 'Stock packaging origin not accepted.'
    }
    $phase='stock x86 Program Files'
    if ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)') -ne 'C:\Program Files (x86)') { throw 'Non-stock origin.' }
    $phase='stock x64 Program Files'
    if ($env:ProgramFiles -ne 'C:\Program Files') { throw 'Non-stock origin.' }
    $phase='stock Windows root'
    if ($env:SystemRoot -ne 'C:\Windows') { throw 'Non-stock origin.' }
    $phase='stock WiX temporary override absent'
    if ($env:WIX_TEMP) { throw 'Unexpected override.' }
    $phase='stock tool path construction'
    $wixBin=Join-Path $wixExpected 'bin'
    $candle=Join-Path $wixBin 'candle.exe'
    $light=Join-Path $wixBin 'light.exe'
    $seven=Join-Path $zipHome '7z.exe'
    foreach ($companion in @('candle.exe.config','light.exe.config','wix.dll','wconsole.dll','winterop.dll',
                            'Microsoft.Deployment.Resources.dll','Microsoft.Deployment.WindowsInstaller.dll')) {
        # Only labels from the fixed source list are emitted; never print resolved paths or environment values.
        $phase="stock WiX companion $companion"
        [void](StockPlain (Join-Path $wixBin $companion) $false)
    }
    $phase='stock 7-Zip companion'
    [void](StockPlain (Join-Path $zipHome '7z.dll') $false)
    foreach ($leaf in @($candle,$light)) {
        $toolLabel=if ($leaf -ceq $candle) { 'Candle' } else { 'Light' }
        $phase="stock WiX $toolLabel executable"
        [void](StockPlain $leaf $false)
        $phase="stock WiX $toolLabel file version"
        $info=[Diagnostics.FileVersionInfo]::GetVersionInfo($leaf)
        $ver='{0}.{1}.{2}.{3}' -f $info.FileMajorPart,$info.FileMinorPart,$info.FileBuildPart,$info.FilePrivatePart
        # WiX 3.14.1 uses different fixed PE and display version layouts.
        # Upstream wix314-binaries.zip pins fixed 3.14.8722.0 and display 3.14.1.8722.
        if ($ver -cne '3.14.8722.0' -or $info.FileVersion -cne '3.14.1.8722') {
            throw 'Stock WiX version differs.'
        }
    }
    $phase='stock 7-Zip executable'
    [void](StockPlain $seven $false)
    $phase='stock 7-Zip file version'
    $archiveVersion=[Diagnostics.FileVersionInfo]::GetVersionInfo($seven)
    if ($archiveVersion.FileMajorPart -ne 26 -or $archiveVersion.FileMinorPart -ne 6) {
        throw 'Stock archive tool version differs.'
    }
    $phase='stock WiX Candle digest'
    $candleSha=Digest $candle
    $phase='stock WiX Light digest'
    $lightSha=Digest $light
    $phase='stock 7-Zip digest'
    $archiveSha=Digest $seven
    if ($stockOnly) {
        Write-Output 'Windows Home stock packaging preflight PASS; compile, packaging and launch not attempted by preflight.'
        exit 0
    }

    $phase='exact packaging sources'
    $wxs=Join-Path $PSScriptRoot 'NativeHomeRehearsal.wxs'
    $interop=Join-Path $PSScriptRoot 'ReadOnlyMsiEvidence.cs'
    if ((Digest $wxs) -cne '4fb0e3cebe2392d98219f9183244cd7f75c08117d082463bd2e8548d15fdc134' -or
        (Digest $interop) -cne '09cadbdd71f80c9c7fcc0567e461a3601c2e69f9721e4558cd29f4fde6cd006e') {
        throw 'Reviewed packaging source mismatch.'
    }
    $dir=Join-Path $scratch 'wix-package-rehearsal'
    if ([IO.Directory]::Exists($dir) -or [IO.File]::Exists($dir)) { throw 'Packaging scratch must be new.' }
    [void](New-Item -ItemType Directory -Path $dir -ErrorAction Stop)
    [void](Plain $dir $true)
    $copy=Join-Path $dir 'comgu-native-home.exe'
    [IO.File]::Copy($linkedPe,$copy,$false)
    if ((Digest $copy) -cne $ExpectedPeSha256) { throw 'Staged payload hash differs.' }
    [IO.File]::Copy($wxs,(Join-Path $dir 'rehearsal.wxs'),$false)
    $msi=Join-Path $dir 'CompileHome.msi'
    $wixtemp=Join-Path $dir 'wix-owned-temp'
    [void](New-Item -ItemType Directory -Path $wixtemp -ErrorAction Stop)
    [void](Plain $wixtemp $true)
    $phase='stock package tool verification helper'
    Add-Type -Path $interop -ErrorAction Stop | Out-Null

    Push-Location -LiteralPath $dir
    try {
        $phase='stock WiX compilation only'
        $nativeAttempted=$true
        [ComGuBoundedStockPackageTools]::Candle($candle,$dir,$wixtemp)
        [void](Plain (Join-Path $dir 'rehearsal.wixobj') $false)
        $phase='stock WiX link without ICE actions'
        # This is explicitly not an installation nor release check. Default
        # Light ICE validation starts an installer validation session. The
        # fixed child uses -sval here only and reports ICE as NOT_RUN.
        [ComGuBoundedStockPackageTools]::Light($light,$dir,$wixtemp)
        $msiBytes=(Plain $msi $false).Length
        if ($msiBytes -le 0 -or $msiBytes -gt 140MB) { throw 'Unexpected MSI evidence size.' }

        $phase='read-only MSI table evidence'
        $template=[ComGuReadOnlyMsiEvidence]::Summary($msi,7)
        $wordCount=[int][ComGuReadOnlyMsiEvidence]::Summary($msi,15)
        if ($template -cne 'x64;1033' -or $wordCount -ne 10) {
            throw 'Unexpected MSI architecture or package flags.'
        }
        $tableRows=[ComGuReadOnlyMsiEvidence]::Rows($msi,'SELECT `Name` FROM `_Tables`',128)
        $tableNames=@($tableRows | ForEach-Object { $_[0] })
        $allowed=@('Property','Directory','Feature','FeatureComponents','Component','File','Registry','Media',
                   'InstallExecuteSequence','InstallUISequence','AdminExecuteSequence','AdminUISequence',
                   'AdvtExecuteSequence','MsiFileHash','_Validation','Error','ActionText','UIText')
        foreach ($tableName in $tableNames) {
            if ($tableName -cnotin $allowed) { throw 'Unexpected MSI authored table.' }
        }
        $props=@{}
        foreach ($row in [ComGuReadOnlyMsiEvidence]::Rows($msi,'SELECT `Property`, `Value` FROM `Property`',80)) {
            if ($props.ContainsKey($row[0])) { throw 'Duplicate MSI property.' }
            $props[$row[0]]=$row[1]
        }
        if ($props['ProductName'] -cne 'ComGu Native Home Packaging Rehearsal' -or
            $props['ProductCode'] -cne '{7D043190-01B1-47A7-ABB0-EE1FB9031452}' -or
            $props['UpgradeCode'] -cne '{C0E1D22D-A27D-4B43-83E7-C21863C61BD6}' -or
            $props['ProductVersion'] -cne '0.1.0' -or
            ($props.ContainsKey('ALLUSERS') -and $props['ALLUSERS'] -ne '')) {
            throw 'Unexpected MSI product identity.'
        }
        FixedRow ([ComGuReadOnlyMsiEvidence]::Rows($msi,'SELECT `DiskId`, `LastSequence`, `Cabinet` FROM `Media`',2)) @('1','1','#Rehearsal.cab')
        FixedRow ([ComGuReadOnlyMsiEvidence]::Rows($msi,'SELECT `Registry`, `Root`, `Key`, `Name`, `Value`, `Component_` FROM `Registry`',2)) @('RehearsalMarker','1','Software\DotmaiComGuWindowsHomeRehearsal','PayloadMarker','#1','NativeHomeRehearsalComponent')
        $files=[ComGuReadOnlyMsiEvidence]::Rows($msi,'SELECT `File`, `Component_`, `FileName`, `FileSize`, `Sequence` FROM `File`',2)
        if ($files.Length -ne 1 -or $files[0][0] -cne 'NativeHomeExe' -or
            $files[0][1] -cne 'NativeHomeRehearsalComponent' -or
            (LongFileName $files[0][2]) -cne 'comgu-native-home.exe' -or
            [int64]$files[0][3] -ne $peSize -or $files[0][4] -cne '1') { throw 'Unexpected MSI File data.' }
        $comps=[ComGuReadOnlyMsiEvidence]::Rows($msi,'SELECT `Component`, `ComponentId`, `Directory_`, `Attributes`, `KeyPath` FROM `Component`',2)
        if ($comps.Length -ne 1 -or $comps[0][0] -cne 'NativeHomeRehearsalComponent' -or
            $comps[0][1] -cne '{5E9DD852-056A-4B73-B75E-013939FE935B}' -or
            $comps[0][2] -cne 'NativeHomeRehearsalDir' -or
            [int]$comps[0][3] -ne 260 -or $comps[0][4] -cne 'RehearsalMarker') {
            throw 'Unexpected MSI Component data.'
        }
        $dirs=@{}
        foreach ($row in [ComGuReadOnlyMsiEvidence]::Rows($msi,'SELECT `Directory`, `Directory_Parent`, `DefaultDir` FROM `Directory`',6)) {
            if ($dirs.ContainsKey($row[0])) { throw 'Duplicate MSI Directory.' }
            $dirs[$row[0]]=$row
        }
        if ($dirs.Count -ne 4 -or $dirs['LocalAppDataFolder'][1] -cne 'TARGETDIR' -or
            $dirs['RehearsalProgramsDir'][1] -cne 'LocalAppDataFolder' -or
            (LongFileName $dirs['RehearsalProgramsDir'][2]) -cne 'Programs' -or
            $dirs['NativeHomeRehearsalDir'][1] -cne 'RehearsalProgramsDir' -or
            (LongFileName $dirs['NativeHomeRehearsalDir'][2]) -cne 'ComGuNativeHomeRehearsal') {
            throw 'Unexpected MSI Directory data.'
        }

        $phase='one verified embedded Cabinet member'
        $cab=Join-Path $dir 'known-payload.cab'
        [ComGuReadOnlyMsiEvidence]::WriteKnownCab($msi,$cab)
        $cabBytes=(Plain $cab $false).Length
        [ComGuBoundedStockPackageTools]::VerifySingleCabHeader($cab,$cabBytes)
        $listing=[ComGuBoundedStockPackageTools]::ListCab($seven,$dir) -split '\r?\n'
        if ($listing.Count -gt 40) { throw 'Cabinet listing refused.' }
        $paths=@($listing | Where-Object { $_.StartsWith('Path = ',[StringComparison]::Ordinal) })
        $sizes=@($listing | Where-Object { $_.StartsWith('Size = ',[StringComparison]::Ordinal) })
        if ($paths.Count -ne 1 -or $paths[0] -cne 'Path = NativeHomeExe' -or
            $sizes.Count -ne 1 -or $sizes[0] -cne "Size = $peSize") { throw 'Unexpected Cabinet member.' }
        $extractedHash=[ComGuBoundedStockPackageTools]::HashCabMember($seven,$dir,$peSize)
        if ($extractedHash -cne $ExpectedPeSha256) { throw 'Cabinet payload SHA mismatch.' }

        $msiSha=Digest $msi
        Write-Output "Windows Home side-by-side packaging-only PASS kind=not_installation architecture=x64 msi_bytes=$msiBytes msi_sha256=$msiSha payload_verified=$extractedHash ICE=NOT_RUN launch=NOT_RUN upgrade=NOT_RUN"
        Write-Output "Windows Home stock packaging tools WiX=3.14.1.8722 candle_sha256=$candleSha light_sha256=$lightSha archive_sha256=$archiveSha inventory_only=true"
    } finally {
        Pop-Location
    }
} catch {
    if ($nativeAttempted) {
        Write-Output "Windows Home side-by-side packaging-only FAIL: $phase."
        exit 1
    }
    Write-Output "Windows Home side-by-side packaging-only NOT_RUN: $phase."
    exit 2
}
exit 0
