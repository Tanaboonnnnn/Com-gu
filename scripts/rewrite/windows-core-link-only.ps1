# Build only the dedicated Windows x64 Core candidate, then inspect one PE resource.
# No executable launch, installer, test, artifact, or release action.
[CmdletBinding(PositionalBinding = $false)]
param([string]$PairedProductNonce)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

function Get-RegularFile {
    param([Parameter(Mandatory)][string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($null -eq $item -or $item.PSIsContainer -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Required ordinary file was not available.'
    }
    return $item
}

function Test-LiteralEntry {
    param([Parameter(Mandatory)][string]$Path)
    try {
        Get-Item -LiteralPath $Path -Force -ErrorAction Stop | Out-Null
        return $true
    } catch [System.Management.Automation.ItemNotFoundException] {
        return $false
    }
}

# The package coordinator owns the fresh job root and its role parents. A
# nonce derives fixed paths; it does not authorize choosing a scratch root.
function Get-ProductCoreDirectory {
    param([Parameter(Mandatory)][string]$LiteralPath)
    $entry = Get-Item -LiteralPath $LiteralPath -Force -ErrorAction Stop
    if ($entry -isnot [IO.DirectoryInfo] -or
        ![string]::Equals($entry.FullName, $LiteralPath, [StringComparison]::Ordinal) -or
        ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Test-LiteralEntry (Join-Path $LiteralPath '.cargo'))) {
        throw 'NOT_RUN: product Core role directory is not ordinary and unconfigured.'
    }
    return $entry.FullName
}

function Get-ProductCoreParents {
    param([Parameter(Mandatory)][string]$Nonce)
    $temp = $env:RUNNER_TEMP
    if ($temp -cnotmatch '\A[A-Za-z]:\\' -or
        ![string]::Equals([IO.Path]::GetFullPath($temp), $temp, [StringComparison]::Ordinal) -or
        $temp.IndexOfAny([char[]]'[];') -ge 0) {
        throw 'NOT_RUN: product Core role requires ordinary stock runner scratch.'
    }
    $root = [IO.Path]::GetPathRoot($temp)
    $volume = [IO.DriveInfo]::new($root)
    if ($temp.Length -le $root.Length -or $volume.DriveType -ne [IO.DriveType]::Fixed -or
        ![string]::Equals($volume.DriveFormat, 'NTFS', [StringComparison]::Ordinal)) {
        throw 'NOT_RUN: product Core role requires a fixed local NTFS runner volume.'
    }

    # Inspect each ancestor before looking up its next child.
    $at = Get-ProductCoreDirectory $root
    foreach ($component in $temp.Substring($root.Length).Split([char]'\')) {
        if (!$component -or $component -in @('.', '..')) {
            throw 'NOT_RUN: product Core role runner path is not canonical.'
        }
        $at = Get-ProductCoreDirectory (Join-Path $at $component)
    }
    $leaf = 'comgu-v5-product-' + $env:GITHUB_RUN_ID + '-a1-' + $Nonce
    $owned = Get-ProductCoreDirectory (Join-Path $at $leaf)
    return @{
        Links = (Get-ProductCoreDirectory (Join-Path $owned 'links'))
        Targets = (Get-ProductCoreDirectory (Join-Path $owned 'targets'))
    }
}

function Get-FirstStockApplication {
    param([ValidateSet('rustup.exe', 'cl.exe', 'link.exe', 'lib.exe', 'rc.exe', 'mt.exe')][string]$Name)
    $app = Get-Command -Name $Name -CommandType Application -TotalCount 1 -ErrorAction Stop
    if ($app -isnot [System.Management.Automation.ApplicationInfo] -or
        [string]::IsNullOrWhiteSpace($app.Path)) {
        throw 'NOT_RUN: expected first stock application unavailable.'
    }
    return (Get-RegularFile $app.Path).FullName
}

function Assert-NoOfficialSourceOverride {
    if (Get-ChildItem Env: | Where-Object {
        $_.Value -and $_.Name -match '^(?:RUSTUP_(?:DIST_SERVER|UPDATE_ROOT|TOOLCHAIN)|RUSTC(?:_WRAPPER|_WORKSPACE_WRAPPER|_BOOTSTRAP)?|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_(?:BUILD|TARGET|REGISTRY|REGISTRIES|SOURCE|HTTP|NET)_.*|GH_TOKEN|GITHUB_TOKEN|ACTIONS_ID_TOKEN_REQUEST_TOKEN|(?:ALL|HTTPS?)_PROXY|CURL_CA_BUNDLE|SSL_CERT_(?:FILE|DIR)|OPENSSL_CONF|OPENSSL_MODULES|GIT_SSL_CAINFO)$'
    }) {
        throw 'NOT_RUN: unsupported official-source, trust, or compiler override.'
    }
}

function Assert-NoCompilerOverride {
    if (Get-ChildItem Env: | Where-Object {
        $_.Value -and $_.Name -match '^(?:CL|_CL_|LINK|_LINK_|MSVC_TOOL_PATH|CC(?:_.+)?|CXX(?:_.+)?|CXXSTDLIB(?:_.+)?|AR(?:_.+)?|RC(?:_.+)?|CFLAGS(?:_.+)?|CXXFLAGS(?:_.+)?|ARFLAGS(?:_.+)?|(?:HOST|TARGET)_(?:CC|CXX|CXXSTDLIB(?:_STATIC)?|AR|RC|CFLAGS|CXXFLAGS|ARFLAGS)|CROSS_COMPILE|CRATE_CC_NO_DEFAULTS|RUSTC_(?:WRAPPER|WORKSPACE_WRAPPER)|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_TARGET_.*|STATIC_VCRUNTIME)$'
    }) {
        throw 'NOT_RUN: unsupported compiler or linker override.'
    }
}

function Get-Sha256 {
    param([Parameter(Mandatory)][string]$Path)
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

function Assert-LockedInputs {
    param([string]$Lock, [string]$Manifest)
    $lockItem = Get-RegularFile $Lock
    $xmlItem = Get-RegularFile $Manifest
    if ($lockItem.Length -ne 27804 -or
        (Get-Sha256 $Lock) -cne 'c95c58138caa9f2545e9487799f331f63a84f34bc6987c43258631f185561aae' -or
        $xmlItem.Length -ne 481 -or
        (Get-Sha256 $Manifest) -cne '3b7ff420cfb1585aebb2a8064c79ac61c0f03103a0a0e0e8247f3494f6d6b74c') {
        throw 'NOT_RUN: reviewed Core lock or manifest differs.'
    }
}

function Assert-Amd64Pe {
    param([System.IO.FileInfo]$File)
    if ($File.Length -lt 176 -or $File.Length -gt 128MB) {
        throw 'Core output is outside the bounded PE envelope.'
    }
    $stream = [IO.File]::Open($File.FullName, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        $reader = [IO.BinaryReader]::new($stream)
        try {
            if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Core DOS header is missing.' }
            $stream.Position = 0x3c
            $offset = [long]$reader.ReadUInt32()
            if ($offset -lt 64 -or $offset -gt 1MB -or $offset + 26 -gt $stream.Length) {
                throw 'Core PE header offset is outside the bounded envelope.'
            }
            $stream.Position = $offset
            if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
                throw 'Core output is not an AMD64 PE.'
            }
            $sections = $reader.ReadUInt16()
            $stream.Position = $offset + 20
            $optionalBytes = $reader.ReadUInt16()
            $characteristics = $reader.ReadUInt16()
            if ($sections -lt 1 -or $sections -gt 96 -or $optionalBytes -lt 112 -or
                $offset + 24 + $optionalBytes + 40 * $sections -gt $stream.Length -or
                ($characteristics -band 0x0002) -eq 0 -or ($characteristics -band 0x2000) -ne 0 -or
                $reader.ReadUInt16() -ne 0x20b) {
                throw 'Core output is not a bounded executable PE32+ header.'
            }
        } finally {
            $reader.Dispose()
        }
    } finally {
        $stream.Dispose()
    }
}

function Assert-ManifestElement {
    param([System.Xml.XmlNode]$Node, [string]$Ns, [string]$Name, [hashtable]$Attributes, [int]$ChildCount)
    if ($null -eq $Node -or $Node.NodeType -ne [System.Xml.XmlNodeType]::Element -or
        $Node.NamespaceURI -cne $Ns -or $Node.LocalName -cne $Name -or
        $Node.ChildNodes.Count -ne $ChildCount) {
        throw 'Core manifest has an unexpected element shape.'
    }
    $ordinary = @($Node.Attributes | Where-Object { $_.NamespaceURI -cne 'http://www.w3.org/2000/xmlns/' })
    if ($ordinary.Count -ne $Attributes.Count) { throw 'Core manifest has unexpected attributes.' }
    foreach ($entry in $Attributes.GetEnumerator()) {
        $attribute = $Node.Attributes.GetNamedItem([string]$entry.Key, '')
        if ($null -eq $attribute -or $attribute.Value -cne $entry.Value) {
            throw 'Core manifest does not match the reviewed application policy.'
        }
    }
}

function Assert-CoreManifest {
    param([string]$Path)
    $item = Get-RegularFile $Path
    if ($item.Length -lt 1 -or $item.Length -gt 16KB) {
        throw 'Core manifest is outside the bounded XML envelope.'
    }
    $settings = [System.Xml.XmlReaderSettings]::new()
    $settings.DtdProcessing = [System.Xml.DtdProcessing]::Prohibit
    $settings.XmlResolver = $null
    $settings.IgnoreComments = $true
    $settings.IgnoreWhitespace = $true
    $settings.MaxCharactersInDocument = 16384
    $document = [System.Xml.XmlDocument]::new()
    $document.XmlResolver = $null
    $reader = [System.Xml.XmlReader]::Create($item.FullName, $settings)
    try {
        $document.Load($reader)
    } finally {
        $reader.Dispose()
    }
    $extra = @($document.ChildNodes | Where-Object {
        $_.NodeType -ne [System.Xml.XmlNodeType]::Element -and $_.NodeType -ne [System.Xml.XmlNodeType]::XmlDeclaration
    })
    if ($extra.Count -ne 0) { throw 'Core manifest has unexpected document nodes.' }
    $v1 = 'urn:schemas-microsoft-com:asm.v1'
    $v3 = 'urn:schemas-microsoft-com:asm.v3'
    $root = $document.DocumentElement
    Assert-ManifestElement $root $v1 'assembly' @{ manifestVersion = '1.0' } 2
    Assert-ManifestElement ($root.ChildNodes.Item(0)) $v1 'assemblyIdentity' @{
        type = 'win32'; name = 'ComGu.Native.Core'; version = '5.0.0.0'; processorArchitecture = 'amd64'
    } 0
    $trust = $root.ChildNodes.Item(1)
    Assert-ManifestElement $trust $v3 'trustInfo' @{} 1
    $security = $trust.FirstChild
    Assert-ManifestElement $security $v3 'security' @{} 1
    $privileges = $security.FirstChild
    Assert-ManifestElement $privileges $v3 'requestedPrivileges' @{} 1
    Assert-ManifestElement $privileges.FirstChild $v3 'requestedExecutionLevel' @{
        level = 'asInvoker'; uiAccess = 'false'
    } 0
}

$pairedProduct = $PSBoundParameters.ContainsKey('PairedProductNonce')
if ($pairedProduct) {
    $ordinal = [StringComparison]::Ordinal
    if (!$IsWindows -or $PairedProductNonce -cnotmatch '\A[a-f0-9]{32}\z' -or
        $env:GITHUB_RUN_ID -cnotmatch '\A[1-9][0-9]{0,19}\z' -or
        $env:GITHUB_SHA -cnotmatch '\A[a-f0-9]{40}\z' -or
        ![string]::Equals($env:GITHUB_WORKFLOW_SHA, $env:GITHUB_SHA, $ordinal) -or
        ![string]::Equals($env:GITHUB_JOB, 'v5-windows-core-link-only', $ordinal) -or
        ![string]::Equals($env:COMGU_WINDOWS_PRODUCT_MSI_SELECTOR, ('product-msi:' + $env:GITHUB_SHA), $ordinal) -or
        $null -ne $env:COMGU_CORE_LINK_SHA -or $null -ne $env:COMGU_PRODUCT_DESKTOP_LINK_SHA) {
        throw 'NOT_RUN: exact current-job product Core role was not reviewed.'
    }
} elseif ($null -ne $env:COMGU_WINDOWS_PRODUCT_MSI_SELECTOR) {
    throw 'NOT_RUN: the product selector requires an explicit Core role nonce.'
}

if ($env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or
    $env:GITHUB_REF -cne 'refs/heads/rewrite/v5-native' -or
    $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or $env:GITHUB_RUN_ATTEMPT -cne '1' -or
    $env:GITHUB_WORKFLOW_SHA -cne $env:GITHUB_SHA -or
    (!$pairedProduct -and ($env:COMGU_CORE_LINK_SHA -cnotmatch '^[a-f0-9]{40}$' -or
        $env:COMGU_CORE_LINK_SHA -cne $env:GITHUB_SHA)) -or
    $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or
    $env:RUNNER_ARCH -cne 'X64' -or $env:ImageVersion -cne '20261213.340.1') {
    throw 'NOT_RUN: reviewed Core workflow/ref/host envelope not met.'
}

# The product coordinator has already qualified and exclusively created the
# root. Refuse drift before any compiler/bootstrap work in this process.
if ($pairedProduct) { [void](Get-ProductCoreParents $PairedProductNonce) }

$checkout = & git -C $env:GITHUB_WORKSPACE rev-parse HEAD
if ($LASTEXITCODE -ne 0 -or $checkout -cne $env:GITHUB_SHA) { throw 'NOT_RUN: Core checkout differs.' }
$lock = Join-Path $env:GITHUB_WORKSPACE 'native\Cargo.lock'
$manifest = Join-Path $env:GITHUB_WORKSPACE 'native\packaging\windows-v5\ComGu5Core.exe.manifest'
$cargoManifest = Join-Path $env:GITHUB_WORKSPACE 'native\Cargo.toml'
Assert-LockedInputs $lock $manifest
Assert-CoreManifest $manifest

$stockRustupHome = Join-Path $env:USERPROFILE '.rustup'
$stockCargoHome = Join-Path $env:USERPROFILE '.cargo'
$inheritedRustupHome = $env:RUSTUP_HOME
$inheritedCargoHome = $env:CARGO_HOME
if (($inheritedRustupHome -and $inheritedRustupHome -ine $stockRustupHome) -or
    ($inheritedCargoHome -and $inheritedCargoHome -ine $stockCargoHome) -or
    (Test-LiteralEntry (Join-Path $stockCargoHome 'config')) -or
    (Test-LiteralEntry (Join-Path $stockCargoHome 'config.toml'))) {
    throw 'NOT_RUN: existing Cargo/Rustup policy or site configuration is not ignored.'
}
Assert-NoOfficialSourceOverride
Assert-NoCompilerOverride
if (Get-ChildItem Env: | Where-Object {
    $_.Value -and $_.Name -match '^(?:INCLUDE|LIB|LIBPATH|VSINSTALLDIR|VCINSTALLDIR|VCToolsInstallDir|VisualStudioVersion|VSCMD_VER|VSCMD_ARG_.+|WindowsSdkDir|WindowsSDKVersion)$'
}) {
    throw 'NOT_RUN: unsupported inherited Visual Studio developer environment.'
}
$stockVs = Join-Path $env:ProgramFiles 'Microsoft Visual Studio\18\Enterprise'
$sdk = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'Windows Kits\10\bin\10.0.26100.0\x64'
try {
    $rustup = Get-FirstStockApplication 'rustup.exe'
    if ($rustup -ine (Join-Path $stockCargoHome 'bin\rustup.exe')) { throw 'Stock Rustup must be first.' }
    $devShell = (Get-RegularFile (Join-Path $stockVs 'Common7\Tools\Launch-VsDevShell.ps1')).FullName
    $sdkDirectory = Get-Item -LiteralPath $sdk -Force
    if (!$sdkDirectory.PSIsContainer -or ($sdkDirectory.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $sdk.Contains(';')) { throw 'Unexpected stock SDK directory.' }
    $mt = Get-RegularFile (Join-Path $sdk 'mt.exe')
    $rc = (Get-RegularFile (Join-Path $sdk 'rc.exe')).FullName
} catch {
    throw 'NOT_RUN: reviewed stock Rustup, Visual Studio or Windows SDK executable unavailable.'
}
$mtHash = Get-Sha256 $mt.FullName
$mtVersion = $mt.VersionInfo.FileVersion
if ($mtVersion -cnotmatch '^10\.0\.26100\.\d+(?: .*)?$') {
    throw 'NOT_RUN: stock Windows SDK manifest utility version not qualified.'
}

& $devShell -Arch amd64 -HostArch amd64 -SkipAutomaticLocation *> $null
Assert-NoOfficialSourceOverride
Assert-NoCompilerOverride
if ($env:VisualStudioVersion -notmatch '^18(?:\.\d+){1,3}$' -or
    $env:VSCMD_ARG_TGT_ARCH -notin @('x64', 'amd64') -or
    $env:WindowsSDKVersion -notmatch '^10\.0\.26100\.0[\\/]?$' -or
    $env:RUSTUP_HOME -cne $inheritedRustupHome -or $env:CARGO_HOME -cne $inheritedCargoHome) {
    throw 'NOT_RUN: stock x64 Visual Studio/SDK/Rustup environment not qualified.'
}
$expectedToolRoot = [regex]::Escape((Join-Path $stockVs 'VC\Tools\MSVC'))
$cl = Get-FirstStockApplication 'cl.exe'
if ($cl -notmatch "^$expectedToolRoot\\[0-9.]+\\bin\\Hostx64\\x64\\cl\.exe$") {
    throw 'NOT_RUN: stock x64 compiler is not first.'
}
$compilerBin = Get-Item -LiteralPath (Split-Path -Parent $cl) -Force
if (!$compilerBin.PSIsContainer -or ($compilerBin.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    $compilerBin.FullName.Contains(';')) {
    throw 'NOT_RUN: unexpected stock MSVC tool directory.'
}
$toolset = $compilerBin.Parent.Parent.Parent.FullName
if (!$env:VCToolsInstallDir -or $env:VCToolsInstallDir.TrimEnd('\') -ine $toolset) {
    throw 'NOT_RUN: reviewed VC toolset identity does not match.'
}
$link = (Get-RegularFile (Join-Path $compilerBin.FullName 'link.exe')).FullName
$lib = (Get-RegularFile (Join-Path $compilerBin.FullName 'lib.exe')).FullName
# Precedence of two vetted directories only; no inherited policy is removed.
$env:Path = $compilerBin.FullName + ';' + $sdk + ';' + $env:Path
if ((Get-FirstStockApplication 'cl.exe') -ine $cl -or
    (Get-FirstStockApplication 'link.exe') -ine $link -or
    (Get-FirstStockApplication 'lib.exe') -ine $lib -or
    (Get-FirstStockApplication 'rc.exe') -ine $rc -or
    (Get-FirstStockApplication 'mt.exe') -ine $mt.FullName) {
    throw 'NOT_RUN: stock MSVC / Windows SDK path resolution does not match.'
}

if ($pairedProduct) {
    $parents = Get-ProductCoreParents $PairedProductNonce
    $scratch = Join-Path $parents.Links 'core'
    $coreTarget = Join-Path $parents.Targets 'core'
    if ((Test-LiteralEntry $scratch) -or (Test-LiteralEntry $coreTarget)) {
        throw 'NOT_RUN: a current-job product Core role slot is occupied.'
    }
    # No Force. This role does not create or reuse the coordinator's parents.
    [void](New-Item -Path $parents.Links -Name 'core' -ItemType Directory -ErrorAction Stop)
    [void](New-Item -Path $parents.Targets -Name 'core' -ItemType Directory -ErrorAction Stop)
    $scratch = Get-ProductCoreDirectory $scratch
    $coreTarget = Get-ProductCoreDirectory $coreTarget
} else {
    if ($env:RUNNER_TEMP -cnotmatch '^[A-Za-z]:\\') {
        throw 'NOT_RUN: ordinary runner scratch root not available.'
    }
    $scratchParent = Get-Item -LiteralPath $env:RUNNER_TEMP -Force
    if (!$scratchParent.PSIsContainer) { throw 'NOT_RUN: ordinary runner scratch root not available.' }
    # Cargo searches cwd ancestors even with a fresh Cargo home. Refuse
    # configured or redirected ancestry before creating the runner scratch.
    for ($dir = $scratchParent; $null -ne $dir; $dir = $dir.Parent) {
        if (($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            (Test-LiteralEntry (Join-Path $dir.FullName '.cargo'))) {
            throw 'NOT_RUN: unexpected Cargo configuration or reparse scratch ancestor.'
        }
    }
    $scratch = Join-Path $scratchParent.FullName ('comgu-core-link-' + [guid]::NewGuid().ToString('N'))
    if (Test-LiteralEntry $scratch) { throw 'NOT_RUN: scratch path already occupied.' }
    $freshScratch = [IO.Directory]::CreateDirectory($scratch)
    if (($freshScratch.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Test-LiteralEntry (Join-Path $freshScratch.FullName '.cargo'))) {
        throw 'NOT_RUN: unexpected new scratch shape.'
    }
    $coreTarget = Join-Path $scratch 'target'
}
$env:CARGO_HOME = Join-Path $scratch 'cargo'
$env:RUSTUP_HOME = $stockRustupHome
$env:CARGO_TARGET_DIR = $coreTarget
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $link
$env:CARGO_NET_RETRY = '1'
$env:CARGO_HTTP_TIMEOUT = '40'
$env:CARGO_TERM_COLOR = 'never'
$env:CARGO_REGISTRIES_CRATES_IO_PROTOCOL = 'sparse'

# Already approved Rust distribution and fixed crates.io lock only. No new
# tooling or dependencies are downloaded for the static inspection itself.
Push-Location -LiteralPath $scratch
try {
    $pin = '1.100.1-x86_64-pc-windows-msvc'
    & $rustup toolchain install $pin --profile minimal --no-self-update
    if ($LASTEXITCODE -ne 0) { throw 'NOT_RUN: pinned native Rust bootstrap unavailable.' }
    $rustBin = Join-Path $stockRustupHome "toolchains\$pin\bin"
    $rustc = & $rustup which --toolchain $pin rustc
    if ($LASTEXITCODE -ne 0 -or $rustc -isnot [string] -or
        $rustc -ine (Join-Path $rustBin 'rustc.exe')) { throw 'NOT_RUN: pinned rustc path did not qualify.' }
    $cargo = & $rustup which --toolchain $pin cargo
    if ($LASTEXITCODE -ne 0 -or $cargo -isnot [string] -or
        $cargo -ine (Join-Path $rustBin 'cargo.exe')) { throw 'NOT_RUN: pinned Cargo path did not qualify.' }
    $rustc = (Get-RegularFile $rustc).FullName
    $cargo = (Get-RegularFile $cargo).FullName
    $rust = @(& $rustc -vV)
    if ($LASTEXITCODE -ne 0 -or $rust.Length -eq 0 -or
        $rust[0] -cne 'rustc 1.100.1 (20ddd0171 2026-11-25)' -or
        'host: x86_64-pc-windows-msvc' -cnotin $rust) {
        throw 'NOT_RUN: pinned Windows-x64 Rust did not qualify.'
    }
    $cargoVersion = & $cargo --version
    if ($LASTEXITCODE -ne 0 -or $cargoVersion -isnot [string] -or
        $cargoVersion -cnotmatch '^cargo 1\.100\.1 \([a-f0-9]{9} 2026-\d{2}-\d{2}\)$') {
        throw 'NOT_RUN: pinned Cargo executable did not qualify.'
    }
    $env:RUSTC = $rustc
    & $cargo build --manifest-path $cargoManifest --locked --release -p comgu-windows-core-entry --features internal-core-entry --bin comgu-v5-core --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'Dedicated Windows Core link failed.' }

    Assert-LockedInputs $lock $manifest
    $pe = Get-RegularFile (Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc\release\comgu-v5-core.exe')
    Assert-Amd64Pe $pe
    $peHash = Get-Sha256 $pe.FullName
    if ((Get-Sha256 $mt.FullName) -cne $mtHash) { throw 'Stock SDK manifest utility changed.' }
    $extracted = Join-Path $scratch 'core-embedded-manifest.xml'
    if (Test-Path -LiteralPath $extracted) { throw 'Fresh manifest output slot is occupied.' }
    & $mt.FullName '-nologo' ('-inputresource:' + $pe.FullName + ';#1') ('-out:' + $extracted)
    if ($LASTEXITCODE -ne 0) { throw 'Core application manifest resource #1 was not extracted.' }
    Assert-CoreManifest $extracted
    if ((Get-Sha256 $pe.FullName) -cne $peHash) { throw 'Core PE changed during static inspection.' }
    if ($pairedProduct) {
        # The coordinator opens the fixed PE independently and holds it
        # through staged static verification; stdout carries no path or grant.
        $extent = $pe.Length.ToString([Globalization.CultureInfo]::InvariantCulture)
        Write-Output ('PRODUCT_CORE_ROLE|' + $extent + '|' + $peHash)
    } else {
        Write-Output "Core link static PASS: AMD64 PE32+; bytes=$($pe.Length) sha256=$peHash"
        Write-Output "Stock SDK mt version=$mtVersion sha256=$mtHash; RT_MANIFEST #1 matches pinned source policy."
        Write-Output 'Core launch, profile, IPC, installation, package, and release: NOT_RUN.'
    }
} finally {
    Pop-Location
}
