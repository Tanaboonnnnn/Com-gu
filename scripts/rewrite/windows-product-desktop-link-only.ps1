# Build only the dedicated Windows x64 Product Desktop source, then inspect one PE resource.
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
function Get-ProductDesktopRoleDirectory {
    param([Parameter(Mandatory)][string]$LiteralPath)
    $entry = Get-Item -LiteralPath $LiteralPath -Force -ErrorAction Stop
    if ($entry -isnot [IO.DirectoryInfo] -or
        ![string]::Equals($entry.FullName, $LiteralPath, [StringComparison]::Ordinal) -or
        ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Test-LiteralEntry (Join-Path $LiteralPath '.cargo'))) {
        throw 'NOT_RUN: paired Product Desktop role directory is not ordinary and unconfigured.'
    }
    return $entry.FullName
}

function Get-ProductDesktopRoleParents {
    param([Parameter(Mandatory)][string]$Nonce)
    $temp = $env:RUNNER_TEMP
    if ($temp -cnotmatch '\A[A-Za-z]:\\' -or
        ![string]::Equals([IO.Path]::GetFullPath($temp), $temp, [StringComparison]::Ordinal) -or
        $temp.IndexOfAny([char[]]'[];') -ge 0) {
        throw 'NOT_RUN: paired Product Desktop role requires ordinary stock runner scratch.'
    }
    $root = [IO.Path]::GetPathRoot($temp)
    $volume = [IO.DriveInfo]::new($root)
    if ($temp.Length -le $root.Length -or $volume.DriveType -ne [IO.DriveType]::Fixed -or
        ![string]::Equals($volume.DriveFormat, 'NTFS', [StringComparison]::Ordinal)) {
        throw 'NOT_RUN: paired Product Desktop role requires a fixed local NTFS runner volume.'
    }

    # Inspect each ancestor before looking up its next child.
    $at = Get-ProductDesktopRoleDirectory $root
    foreach ($component in $temp.Substring($root.Length).Split([char]'\')) {
        if (!$component -or $component -in @('.', '..')) {
            throw 'NOT_RUN: paired Product Desktop role runner path is not canonical.'
        }
        $at = Get-ProductDesktopRoleDirectory (Join-Path $at $component)
    }
    $leaf = 'comgu-v5-product-' + $env:GITHUB_RUN_ID + '-a1-' + $Nonce
    $owned = Get-ProductDesktopRoleDirectory (Join-Path $at $leaf)
    return @{
        Links = (Get-ProductDesktopRoleDirectory (Join-Path $owned 'links'))
        Targets = (Get-ProductDesktopRoleDirectory (Join-Path $owned 'targets'))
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
        $_.Value -and $_.Name -match '^(?:CL|_CL_|LINK|_LINK_|MSVC_TOOL_PATH|CC(?:_.+)?|CXX(?:_.+)?|CXXSTDLIB(?:_.+)?|AR(?:_.+)?|RC(?:_.+)?|CFLAGS(?:_.+)?|CXXFLAGS(?:_.+)?|ARFLAGS(?:_.+)?|(?:HOST|TARGET)_(?:CC|CXX|CXXSTDLIB(?:_STATIC)?|AR|RC|CFLAGS|CXXFLAGS|ARFLAGS)|CROSS_COMPILE|CRATE_CC_NO_DEFAULTS|RUSTC_(?:WRAPPER|WORKSPACE_WRAPPER)|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_TARGET_.*|STATIC_VCRUNTIME|__TAURI_WORKSPACE__|TAURI_(?:CONFIG|ANDROID_PROJECT_PATH|REMOVE_UNUSED_COMMANDS)|REMOVE_UNUSED_COMMANDS)$'
    }) {
        throw 'NOT_RUN: unsupported compiler or linker override.'
    }
}

function Get-Sha256 {
    param([Parameter(Mandatory)][string]$Path)
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

function Assert-OrdinaryDirectory {
    param([string]$Path)
    $item = Get-Item -LiteralPath $Path -Force
    if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'NOT_RUN: required ordinary source parent was not available.'
    }
    return $item
}

function Get-VerifiedInput {
    param([string]$Root, [string]$Relative, [object[]]$Expected)
    $segments = $Relative.Split('/')
    $base = $Root
    for ($n = 0; $n -lt $segments.Count - 1; $n++) {
        $base = (Assert-OrdinaryDirectory (Join-Path $base $segments[$n])).FullName
    }
    $file = Get-RegularFile (Join-Path $base $segments[-1])
    if ($file.Length -ne $Expected[0] -or (Get-Sha256 $file.FullName) -cne $Expected[1]) {
        throw 'NOT_RUN: a reviewed Product Desktop source input differs.'
    }
    return $file
}

function Assert-ProductInputs {
    param([string]$Root, [System.Collections.IDictionary]$Inputs)
    $base = (Assert-OrdinaryDirectory $Root).FullName
    foreach ($entry in $Inputs.GetEnumerator()) {
        Get-VerifiedInput $base $entry.Key $entry.Value | Out-Null
    }
}

function Stage-ProductInputs {
    param([string]$Root, [string]$Stage, [System.Collections.IDictionary]$Inputs)
    $source = Assert-OrdinaryDirectory $Root
    for ($dir = $source; $null -ne $dir; $dir = $dir.Parent) {
        if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'NOT_RUN: checkout ancestor is redirected.'
        }
    }
    if (Test-LiteralEntry $Stage) { throw 'NOT_RUN: source stage already occupied.' }
    $destination = [IO.Directory]::CreateDirectory($Stage)
    [void](Assert-OrdinaryDirectory $destination.FullName)
    foreach ($entry in $Inputs.GetEnumerator()) {
        $file = Get-VerifiedInput $source.FullName $entry.Key $entry.Value
        $target = Join-Path $destination.FullName $entry.Key
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $target))
        [IO.File]::Copy($file.FullName, $target, $false)
    }
    Assert-ProductInputs $destination.FullName $Inputs
}

function Assert-Amd64Pe {
    param([System.IO.FileInfo]$File)
    if ($File.Length -lt 176 -or $File.Length -gt 128MB) {
        throw 'Product Desktop output is outside the bounded PE envelope.'
    }
    $stream = [IO.File]::Open($File.FullName, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        $reader = [IO.BinaryReader]::new($stream)
        try {
            if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Product Desktop DOS header is missing.' }
            $stream.Position = 0x3c
            $offset = [long]$reader.ReadUInt32()
            if ($offset -lt 64 -or $offset -gt 1MB -or $offset + 26 -gt $stream.Length) {
                throw 'Product Desktop PE header offset is outside the bounded envelope.'
            }
            $stream.Position = $offset
            if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
                throw 'Product Desktop output is not an AMD64 PE.'
            }
            $sections = $reader.ReadUInt16()
            $stream.Position = $offset + 20
            $optionalBytes = $reader.ReadUInt16()
            $characteristics = $reader.ReadUInt16()
            if ($sections -lt 1 -or $sections -gt 96 -or $optionalBytes -lt 112 -or
                $offset + 24 + $optionalBytes + 40 * $sections -gt $stream.Length -or
                ($characteristics -band 0x0002) -eq 0 -or ($characteristics -band 0x2000) -ne 0 -or
                $reader.ReadUInt16() -ne 0x20b) {
                throw 'Product Desktop output is not a bounded executable PE32+ header.'
            }
            $stream.Position = $offset + 24 + 68
            if ($reader.ReadUInt16() -ne 2) {
                throw 'Product Desktop is not a Windows GUI subsystem executable.'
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
    $ordinal = [System.StringComparison]::Ordinal
    if ($null -eq $Node -or $Node.NodeType -ne [System.Xml.XmlNodeType]::Element -or
        -not [string]::Equals($Node.NamespaceURI, $Ns, $ordinal) -or
        -not [string]::Equals($Node.LocalName, $Name, $ordinal) -or
        $Node.ChildNodes.Count -ne $ChildCount) {
        throw 'Product Desktop manifest has an unexpected element shape.'
    }
    $ordinary = @($Node.Attributes | Where-Object {
        -not [string]::Equals($_.NamespaceURI, 'http://www.w3.org/2000/xmlns/', $ordinal)
    })
    if ($ordinary.Count -ne $Attributes.Count) { throw 'Product Desktop manifest has unexpected attributes.' }
    foreach ($entry in $Attributes.GetEnumerator()) {
        $attribute = $Node.Attributes.GetNamedItem([string]$entry.Key, '')
        if ($null -eq $attribute -or
            -not [string]::Equals($attribute.Value, [string]$entry.Value, $ordinal)) {
            throw 'Product Desktop manifest does not match the reviewed application policy.'
        }
    }
}

function Assert-ProductDesktopManifest {
    param([string]$Path)
    $item = Get-RegularFile $Path
    if ($item.Length -lt 1 -or $item.Length -gt 16KB) {
        throw 'Product Desktop manifest is outside the bounded XML envelope.'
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
    if ($extra.Count -ne 0) { throw 'Product Desktop manifest has unexpected document nodes.' }
    $v1 = 'urn:schemas-microsoft-com:asm.v1'
    $v3 = 'urn:schemas-microsoft-com:asm.v3'
    $root = $document.DocumentElement
    Assert-ManifestElement $root $v1 'assembly' @{ manifestVersion = '1.0' } 3
    Assert-ManifestElement ($root.ChildNodes.Item(0)) $v1 'assemblyIdentity' @{
        type = 'win32'; name = 'ComGu.Native.Desktop'; version = '5.0.0.0'; processorArchitecture = 'amd64'
    } 0
    $dependency = $root.ChildNodes.Item(1)
    Assert-ManifestElement $dependency $v1 'dependency' @{} 1
    Assert-ManifestElement $dependency.FirstChild $v1 'dependentAssembly' @{} 1
    Assert-ManifestElement $dependency.FirstChild.FirstChild $v1 'assemblyIdentity' @{
        type = 'win32'; name = 'Microsoft.Windows.Common-Controls'; version = '6.0.0.0'
        processorArchitecture = '*'; publicKeyToken = '6595b64144ccf1df'; language = '*'
    } 0
    $trust = $root.ChildNodes.Item(2)
    Assert-ManifestElement $trust $v3 'trustInfo' @{} 1
    $security = $trust.FirstChild
    Assert-ManifestElement $security $v3 'security' @{} 1
    $privileges = $security.FirstChild
    Assert-ManifestElement $privileges $v3 'requestedPrivileges' @{} 1
    Assert-ManifestElement $privileges.FirstChild $v3 'requestedExecutionLevel' @{
        level = 'asInvoker'; uiAccess = 'false'
    } 0
}

$productMode = $PSBoundParameters.ContainsKey('PairedProductNonce')
if ($productMode) {
    if (!$IsWindows -or $PairedProductNonce -cnotmatch '\A[a-f0-9]{32}\z' -or
        $env:GITHUB_RUN_ID -cnotmatch '\A[1-9][0-9]{0,19}\z' -or
        ![string]::Equals($env:GITHUB_JOB, 'v5-windows-core-link-only', [StringComparison]::Ordinal) -or
        ![string]::Equals($env:COMGU_WINDOWS_PRODUCT_MSI_SELECTOR, ('product-msi:' + $env:GITHUB_SHA),
            [StringComparison]::Ordinal) -or
        $null -ne $env:COMGU_PRODUCT_DESKTOP_LINK_SHA -or $null -ne $env:COMGU_CORE_LINK_SHA) {
        throw 'NOT_RUN: explicit Product Desktop co-build role is not qualified.'
    }
} elseif ($null -ne $env:COMGU_WINDOWS_PRODUCT_MSI_SELECTOR) {
    throw 'NOT_RUN: the product selector requires an explicit Product Desktop role nonce.'
}

if ($env:GITHUB_REPOSITORY -cne 'Tanaboonnnnn/Com-gu' -or
    $env:GITHUB_REF -cne 'refs/heads/rewrite/v5-native' -or
    $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or $env:GITHUB_RUN_ATTEMPT -cne '1' -or
    $env:GITHUB_WORKFLOW_SHA -cne $env:GITHUB_SHA -or
    $env:GITHUB_SHA -cnotmatch '\A[a-f0-9]{40}\z' -or
    (!$productMode -and -not [string]::Equals($env:COMGU_PRODUCT_DESKTOP_LINK_SHA,
        ('home:' + $env:GITHUB_SHA), [System.StringComparison]::Ordinal)) -or
    $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or
    $env:RUNNER_ARCH -cne 'X64' -or $env:ImageVersion -cne '20261213.340.1') {
    throw 'NOT_RUN: reviewed Product Desktop workflow/ref/host envelope not met.'
}

if ($productMode) { [void](Get-ProductDesktopRoleParents $PairedProductNonce) }

$checkout = & git -C $env:GITHUB_WORKSPACE rev-parse HEAD
if ($LASTEXITCODE -ne 0 -or $checkout -cne $env:GITHUB_SHA) { throw 'NOT_RUN: Product Desktop checkout differs.' }
$inputFiles = [ordered]@{
    'apps/desktop-windows-v5/Cargo.toml' = @(1154, 'b8940aa002774e2dffaec09f114f9cef67ed671ce99ac45efbe90f410f1601c4')
    'apps/desktop-windows-v5/Cargo.lock' = @(93585, '42553e3afad90e6cefc1c53cca8b05d61406d4cbc382b3f5697e8768f32283fa')
    'apps/desktop-windows-v5/build.rs' = @(1412, 'bbfe98b7079afa784e19ed217a5952fdab9046a4eafbf0753b4c92a99cb637d7')
    'apps/desktop-windows-v5/ComGu5Desktop.exe.manifest' = @(759, '7dea5fe4d65252ee416dc9b6fa35c0f78463247fb3cbcda83083c6a538687ffe')
    'apps/desktop-windows-v5/tauri.conf.json' = @(785, 'dd158ca311d1112341b25b1eabbd4e9ebdfa0d779d9be4947f50e9f02b75e680')
    'apps/desktop-windows-v5/src/main.rs' = @(3180, '06327724375a860abbd72186ba20de41b4d98a58f5a1b8dcc38732b031bf0b34')
    'apps/desktop-windows-v5/assets/index.html' = @(13845, '1922fb0a14bc071bcd97e964b9ab5e8e8270277d32eeee7be59c1ece6c298c08')
    'apps/desktop-windows-home/src/origin.rs' = @(4495, '0873c3c6d804b53beb7db4bbca7e50d841622a58d535f81864b974d9ec308ff4')
    'apps/desktop-windows-home/src/windows_cache.rs' = @(14324, '99e57150f2bb09186b9318fc6910cebbb4bcfe82d337bf6ef389ad028f7c6ed4')
    'apps/desktop-windows-home/assets/styles.css' = @(33635, '4dd2a35912b03e4f0e08613008910989a28b632d02fb523ab5699671f6532c4d')
    'apps/desktop-windows-home/icons/icon.ico.b64' = @(1537, '981224db332430a4cd19a243b8f9709c313342abb883c3b2ae36a00bac1ac6bd')
    'artwork/comgu-logo.jpg' = @(4666, 'f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5')
    'apps/desktop-windows-v5/src/home_bootstrap.rs' = @(13748, '48ce70f56581b16a2e200fcf9766d5a7a0a30c68f56e49136413797615b0c828')
    'apps/desktop-windows-v5/src/activity.rs' = @(22705, '9598b3d312e51469e54ae3b1a2b2638b9976a96295c773f14aa26236c1b678b2')
    'apps/desktop-windows-v5/assets/activity.js' = @(28165, 'dab1080531031b8e76c460115e0a0923e1881dd1b02bfbffc495528a8c26e62e')
    'apps/desktop-windows-v5/assets/activity.css' = @(9031, 'c2cae1ac9113d852d56c5c3a704d32d2c5feef4acaeb303d1db22358c150b578')
    'native/crates/comgu-local-control/src/activity.rs' = @(11627, 'baab24b6e4c100e25ddd12a4654dbebf477cf53f1c46a51ad2a75107845c1ca8')
    'native/crates/comgu-local-control/src/state.rs' = @(21451, '117ec501696f22c8dff8310c8da210db9e630525b798d423cb334e09cd4128bf')
    'native/crates/comgu-local-control/src/windows_client.rs' = @(7431, '06db0c9db9bf847057eb70db7a5f65a3c055ca3048ef17e32a564d0130c6ad90')
    'native/crates/comgu-local-control/src/status_client/reply.rs' = @(7966, '059e66a0a87fe8d5a15f65d49a5813db97722f6447e9da12010f5b46da038373')
    'native/crates/comgu-windows-owner-fs/Cargo.toml' = @(806, '18d56563c35a885a86cf3420131f33e091ea0cf236bfdd980a86dc790e77a08e')
    'native/crates/comgu-windows-owner-fs/src/lib.rs' = @(3182, '9aa0ce0a67b24ae4a0aa0b1520e166cff71a4c4a35f2fb9dc652ae50dbcabd86')
    'native/crates/comgu-windows-owner-fs/src/policy.rs' = @(15647, '02d9f858185ee48e50a1de46e121f9ef55135e28e0fae01f60b28782c73c0704')
    'native/crates/comgu-windows-owner-fs/src/windows.rs' = @(27083, '28d1b7352ba0c1993689714682e3813a2347718754f1eae0e42d175028beb9d9')
    'native/crates/comgu-windows-owner-fs/src/windows/foreground_evidence.rs' = @(14384, '5f5388d1293a68e6078107cb17e30b7bb7e480c4e35beeebf0213d48d111c206')
    'native/crates/comgu-windows-owner-fs/src/windows/fresh_setup.rs' = @(30362, '4a336dddba07b86dbc86698f3eef2318f0e6115cebc4f9de5e9353e7eb6b186c')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen.rs' = @(12860, '59395c10499699839899d2debd3e02f2c8af02f9b545794a6c6f965110ace818')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state.rs' = @(10029, '9335624560b458b0610126c80e8cc6fc9d1bc5457573fcc4c5f947b464da0c2d')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation.rs' = @(60169, 'a441f44251246c5e975a5389358e6dd2716c0bffcb303c3ff027c89eb6b731fa')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/first_run.rs' = @(7080, '399fd5fb23b890ccfa4195148f48c81bb3f16f8c34416b927af816ff70dbe00f')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/home_child.rs' = @(12494, 'fb18c9d1d8d7c666ae9136dfa660f2c2e26d81a2595c395281b15c69868e218f')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/home_intent.rs' = @(28837, '75db2cd9f397e0b0c0ba00896ae02592480632d6d1a804e0e3e9eefef28f7c0c')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/status_pipe.rs' = @(10635, '68ae7fbf13476a713c9be080380e337c756363abf32ecd5e4291712e64dcd759')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/workspace_ui.rs' = @(17711, '069a2bf162a1cbdeb3e40575f71d03c879b43c7cc6ac1497754e51c04ced2c7c')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/placement.rs' = @(21006, '1b7cc9d4042847ca970ae53ee6699a022ada155e39415513fabb1705b54c2741')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state.rs' = @(35952, '5dbaf24550ff93b827f622b827ff8eca5d9690ed4b61eafc83ab1100a855ab43')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state/prepare_core_mcp.rs' = @(15769, '2a806aaed24cad0ce549a20569f530f01f03f31be8769d0e7061650c1100dbc2')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state/prepare_core_mcp/dormant_birth.rs' = @(21917, 'a0e0f841ba6eca8e3dee4a4fdaf65218c7930b52aec5020229fb0af25c86b6e5')
    'native/crates/comgu-windows-owner-fs/src/windows/workspace_preview.rs' = @(20916, '23d272fdb328a69f5528c9b3d10defe2f109f335e112b513095e3c069fa567d3')
}
if ($inputFiles.Count -ne 39) { throw 'Unexpected checked-in input list.' }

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
if ($productMode) {
    $parents = Get-ProductDesktopRoleParents $PairedProductNonce
    $scratch = Join-Path $parents.Links 'desktop'
    $targetRoot = Join-Path $parents.Targets 'desktop'
    if ((Test-LiteralEntry $scratch) -or (Test-LiteralEntry $targetRoot)) {
        throw 'NOT_RUN: paired Product Desktop role already occupied.'
    }
    [void](New-Item -Path $parents.Links -Name 'desktop' -ItemType Directory -ErrorAction Stop)
    [void](New-Item -Path $parents.Targets -Name 'desktop' -ItemType Directory -ErrorAction Stop)
    $freshScratch = Assert-OrdinaryDirectory $scratch
    $target = Assert-OrdinaryDirectory $targetRoot
    if ($freshScratch.FullName -cne $scratch -or $target.FullName -cne $targetRoot -or
        (Test-LiteralEntry (Join-Path $targetRoot '.cargo'))) {
        throw 'NOT_RUN: fresh Product Desktop role changed placement or policy.'
    }
} else {
    $scratch = Join-Path $scratchParent.FullName ('comgu-product-desktop-link-' + [guid]::NewGuid().ToString('N'))
    if (Test-LiteralEntry $scratch) { throw 'NOT_RUN: scratch path already occupied.' }
    $freshScratch = [IO.Directory]::CreateDirectory($scratch)
    $targetRoot = Join-Path $scratch 'target'
}
if (($freshScratch.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    (Test-LiteralEntry (Join-Path $freshScratch.FullName '.cargo'))) {
    throw 'NOT_RUN: unexpected new scratch shape.'
}
$stage = Join-Path $scratch 'source'
Stage-ProductInputs $env:GITHUB_WORKSPACE $stage $inputFiles
$cargoManifest = Join-Path $stage 'apps\desktop-windows-v5\Cargo.toml'
$manifest = Join-Path $stage 'apps\desktop-windows-v5\ComGu5Desktop.exe.manifest'
Assert-ProductDesktopManifest $manifest

$env:CARGO_HOME = Join-Path $scratch 'cargo'
$env:RUSTUP_HOME = $stockRustupHome
$env:CARGO_TARGET_DIR = $targetRoot
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $link
$env:CC = $cl
$env:CXX = $cl
$env:AR = $lib
$env:RC = $rc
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
    & $cargo fetch --manifest-path $cargoManifest --locked --target x86_64-pc-windows-msvc *> $null
    if ($LASTEXITCODE -ne 0) { throw 'NOT_RUN: reviewed locked Windows crate bootstrap unavailable.' }

    # Cargo offline limits Cargo itself, not OS egress by build hooks.
    Assert-ProductInputs $stage $inputFiles
    $diagnostics = [Collections.Generic.HashSet[string]]::new()
    & $cargo build --manifest-path $cargoManifest --locked --offline --release --target x86_64-pc-windows-msvc --bin comgu-v5-desktop --jobs 2 2>&1 |
        ForEach-Object {
            $line = [string]$_
            if ($diagnostics.Count -lt 8 -and $line.Length -le 1024 -and
                $line -cmatch '\berror\[(E[0-9]{4})\]:|\b(LNK[0-9]{4})\b|\b(RC[0-9]{4})\b') {
                $code = if ($Matches[1]) { $Matches[1] } elseif ($Matches[2]) { $Matches[2] } else { $Matches[3] }
                [void]$diagnostics.Add($code)
            }
        }
    if ($LASTEXITCODE -ne 0) {
        foreach ($code in ($diagnostics | Sort-Object)) {
            Write-Output "Product Desktop compiler diagnostic $code"
        }
        throw 'Dedicated Windows Product Desktop link failed.'
    }

    Assert-ProductInputs $stage $inputFiles
    $pe = Get-RegularFile (Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc\release\comgu-v5-desktop.exe')
    Assert-Amd64Pe $pe
    $peHash = Get-Sha256 $pe.FullName
    if ((Get-Sha256 $mt.FullName) -cne $mtHash) { throw 'Stock SDK manifest utility changed.' }
    $extracted = Join-Path $scratch 'product-desktop-embedded-manifest.xml'
    if (Test-Path -LiteralPath $extracted) { throw 'Fresh manifest output slot is occupied.' }
    & $mt.FullName '-nologo' ('-inputresource:' + $pe.FullName + ';#1') ('-out:' + $extracted)
    if ($LASTEXITCODE -ne 0) { throw 'Product Desktop application manifest resource #1 was not extracted.' }
    Assert-ProductDesktopManifest $extracted
    if ((Get-Sha256 $pe.FullName) -cne $peHash) { throw 'Product Desktop PE changed during static inspection.' }
    if ($productMode) {
        $extent = $pe.Length.ToString([Globalization.CultureInfo]::InvariantCulture)
        Write-Output ('PRODUCT_DESKTOP_ROLE|' + $extent + '|' + $peHash)
    } else {
        Write-Output "Product Desktop link static PASS: AMD64 GUI PE32+; bytes=$($pe.Length) sha256=$peHash"
        Write-Output "Stock SDK mt version=$mtVersion sha256=$mtHash; RT_MANIFEST #1 matches pinned source policy."
        Write-Output 'Product Desktop WebView launch, Core pairing, setup, profile, installation, package, and release: NOT_RUN.'
    }
} finally {
    Pop-Location
}
