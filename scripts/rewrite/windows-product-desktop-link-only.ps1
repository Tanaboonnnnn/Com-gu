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
        if (!(Test-LiteralEntry (Join-Path $base $segments[$n]))) {
            throw "NOT_RUN: missing source parent for reviewed input $Relative"
        }
        $base = (Assert-OrdinaryDirectory (Join-Path $base $segments[$n])).FullName
    }
    if (!(Test-LiteralEntry (Join-Path $base $segments[-1]))) {
        throw "NOT_RUN: missing reviewed source input $Relative"
    }
    $file = Get-RegularFile (Join-Path $base $segments[-1])
    if ($file.Length -ne $Expected[0] -or (Get-Sha256 $file.FullName) -cne $Expected[1]) {
        throw "NOT_RUN: reviewed Product Desktop source input differs: $Relative"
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
    param([System.IO.FileInfo]$File, [int]$Subsystem = 2)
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
            if ($reader.ReadUInt16() -ne $Subsystem) {
                throw 'Product Desktop output is not the expected Windows subsystem executable.'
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
        type = 'win32'; name = 'ComGu.Native.Desktop'; version = '5.0.3.0'; processorArchitecture = 'amd64'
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
    'apps/desktop-windows-v5/Cargo.toml' = @(1569, '7011e7567f7e0b7dcc284dca89ca23f92749b139fc26343b63f810a7d8ed954a')
    'apps/desktop-windows-v5/Cargo.lock' = @(107005, 'ca6cf2e5780ec3fee8c2f98325c3b272b14191bcca2cd29882d90e33ea270e15')
    'apps/desktop-windows-v5/build.rs' = @(1358, '892d8be469ab9177408f6fb1236eb838e6690e17281f82ed791687ae85b7875a')
    'apps/desktop-windows-v5/ComGu5Desktop.exe.manifest' = @(759, '586ee9fab492f2896f314b17266762110a4492d3b2d9fc20740fc05d01e457c1')
    'apps/desktop-windows-v5/tauri.conf.json' = @(843, '86eeb3bc3da123fc32e65e425eb6c79bf95ce778a57a2fff162b9206fcf4ba4b')
    'apps/desktop-windows-v5/src/main.rs' = @(7293, 'd004e2a59298c24c45f3acaafb502c2b7a117d4d3293392c8267bba2182aa02b')
    'apps/desktop-windows-v5/src/core_host.rs' = @(19525, 'ab9396b30ba52abd1a322ffec186138f75f4ea39bcd4e2c31dac37bc93d568f4')
    'apps/desktop-windows-v5/src/updater.rs' = @(9121, 'b15f0bc3cf22049e2a3e81352c50379f1c5dd701ef26963150387dffa2fc1253')
    'apps/desktop-v5/lifecycle.rs' = @(95912, 'a5eca7b7c3107e07b24f1413a65039c8af1867cb05b26082d31360a7b0ee85dc')
    'apps/desktop-v5/desktop_os_preferences.rs' = @(35984, '79b1f10f8708c136b7240b1e3278b24e2767fce4af8a3427da5c36ceb604a327')
    'apps/desktop-v5/desktop_policy.rs' = @(1058, 'baafe999482e1416c3cff51661fc034fc3a195a6891230718a0ca5c47a95d6f8')
    'apps/desktop-v5/desktop_session.rs' = @(15329, 'a71735534a4ea112d2911a9fc14da8acf58522cdb19c00019169b94750878a98')
    'apps/desktop-v5/native_clipboard.rs' = @(4922, 'd0621b1d9c2a679530ea7c2646c862f62c94239370a0a958b3eb9bf739c54056')
    'apps/desktop-v5/assets/index.html' = @(9125, 'cbd7148612da5c289a352f865435f17dfe6e28971a07e70b26b66795765cf2bc')
    'apps/desktop-windows-home/src/origin.rs' = @(4495, '0873c3c6d804b53beb7db4bbca7e50d841622a58d535f81864b974d9ec308ff4')
    'apps/desktop-windows-home/src/windows_cache.rs' = @(21361, '86fb6fdbef4f051eb5b318f5cef9ff0cc875175df8bc780ecbeaa50ce58c9c3d')
    'apps/desktop-windows-home/assets/styles.css' = @(33635, '4dd2a35912b03e4f0e08613008910989a28b632d02fb523ab5699671f6532c4d')
    'apps/desktop-windows-v5/icons/icon.ico' = @(53397, '7f9365a5f2fd8b4e1e198b32b40c84f0767d71a6d832b96a95b5e83bbbf7b20a')
    'artwork/comgu-logo.jpg' = @(4666, 'f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5')
    'apps/desktop-windows-v5/src/home_bootstrap.rs' = @(13748, '48ce70f56581b16a2e200fcf9766d5a7a0a30c68f56e49136413797615b0c828')
    'apps/desktop-windows-v5/src/activity.rs' = @(24068, '658f8c69c92811303292cef9f6edf1d80e4dc1f7f560ac5372d2d6572d98bd49')
    'apps/desktop-v5/assets/activity.js' = @(235814, '34384e256f989dc709e9cc195d20699ae4d190f679afebd1a3998ac219a58d32')
    'apps/desktop-v5/assets/activity.css' = @(30971, 'edc1e43f1b2299a95bd46c2768e8cc8d4b66cb490822f8264aff80ae14234b15')
    'native/crates/comgu-local-control/src/activity.rs' = @(11627, 'baab24b6e4c100e25ddd12a4654dbebf477cf53f1c46a51ad2a75107845c1ca8')
    'native/crates/comgu-local-control/src/state.rs' = @(25039, 'aa0847e8845004e5250e7350fd1aed1bb50e3119b8a8b5800754011b6ba51c65')
    'native/crates/comgu-local-control/src/windows_client.rs' = @(7914, 'e2b4ed1ee648e5fee7e82e1fb2a5ab46f56d6619ec6d0066258e7b0387928ca8')
    'native/crates/comgu-local-control/src/status_client/reply.rs' = @(7936, '0f9b383eeb440bd9532d4370eb09d3d7434e204485428b3326721531f40aa1e6')
    'native/crates/comgu-windows-owner-fs/Cargo.toml' = @(806, '18d56563c35a885a86cf3420131f33e091ea0cf236bfdd980a86dc790e77a08e')
    'native/crates/comgu-windows-owner-fs/src/lib.rs' = @(3616, 'c952762e7b4d99a22678fd2aabcf1255ac0ee8f8d50041f8b2e557a6de3eb3e2')
    'native/crates/comgu-windows-owner-fs/src/policy.rs' = @(19358, 'ab74457da16291c47f037397313c91e06183825b486a79efc9c29dd067639653')
    'native/crates/comgu-windows-owner-fs/src/windows.rs' = @(30052, 'fbfbcfedc59a6ef88af839828efd56bc26b5e62c23915171bc77f2c05bc637b7')
    'native/crates/comgu-windows-owner-fs/src/windows/foreground_evidence.rs' = @(14962, '800dabb28c14e320c1ebd18edd2dbce57b3fa2f332d570abd43673d8b2307b4d')
    'native/crates/comgu-windows-owner-fs/src/windows/workspace_edit.rs' = @(26286, '5124f923a9ad349758166e894f46641e08c4aab374782d92c73a5cf0063cd58c')
    'native/crates/comgu-windows-owner-fs/src/workspace_edit_contract.rs' = @(3879, '596ad442b76440c690455d29739b4209e4aec44c3cd3d272933386510b0ec218')
    'native/crates/comgu-windows-owner-fs/src/windows/private_settings.rs' = @(51242, 'ea3a91dee068d3e000c26eb2698f71e5671dabacff04264971615a2807a340a7')
    'native/crates/comgu-windows-owner-fs/src/windows/fresh_setup.rs' = @(32945, '259db4e959fdbd181af7328b36e23744a51f25c249ba3df331ef05b1e1129002')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen.rs' = @(12887, 'a2e35761ffe5199a5f3f577baf2a93a9c019e24ee4269678cf645781e2bee245')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state.rs' = @(10256, 'd98da7bfedf4c00603986c1fb39382d545c426faf252e540341bf503d677891a')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation.rs' = @(65997, 'f40f0fb8f5d9a53fd3cd6bb163752012918cf205fb32544d0483ffd7ddffe18f')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/first_run.rs' = @(7731, 'b2b7f3565cdebf9a3151e7d3bd4a2cb40fbafba49fb05a617fef0c1d955cd65a')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/home_child.rs' = @(12494, 'fb18c9d1d8d7c666ae9136dfa660f2c2e26d81a2595c395281b15c69868e218f')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/home_intent.rs' = @(28837, '75db2cd9f397e0b0c0ba00896ae02592480632d6d1a804e0e3e9eefef28f7c0c')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/status_pipe.rs' = @(10635, '68ae7fbf13476a713c9be080380e337c756363abf32ecd5e4291712e64dcd759')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/workspace_ui.rs' = @(17711, '069a2bf162a1cbdeb3e40575f71d03c879b43c7cc6ac1497754e51c04ced2c7c')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/placement.rs' = @(25852, '1be4c004b790218d8a75d02c4b7c5ae48b8dfb26eb0e5822854e25c199cf2971')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state.rs' = @(36126, '1602d9a1c6e8fab3c65aa71757c9ceb3466c9a5363658d19fc097dbea74674f3')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state/prepare_core_mcp.rs' = @(15769, '2a806aaed24cad0ce549a20569f530f01f03f31be8769d0e7061650c1100dbc2')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state/prepare_core_mcp/dormant_birth.rs' = @(21917, 'a0e0f841ba6eca8e3dee4a4fdaf65218c7930b52aec5020229fb0af25c86b6e5')
    'native/crates/comgu-windows-owner-fs/src/windows/workspace_preview.rs' = @(20916, '23d272fdb328a69f5528c9b3d10defe2f109f335e112b513095e3c069fa567d3')
    'native/crates/comgu-updater/Cargo.toml' = @(488, 'ca631dcec7c743e14b69ec03fad02fefcf362dbf91693e792a64bdb95579ebc1')
    'native/crates/comgu-updater/src/lib.rs' = @(43118, '764842908fcafd2ed5ce2bd0d6b987986a89c6379c6476cdc5d4aaa0ddadd4e5')
    'native/Cargo.toml' = @(1341, 'da013e6c5564fde00dea3d329908b8caca8ebebe709dac723fb4ed99c9e03e6b')
    'native/Cargo.lock' = @(58338, 'ffa5bd2528d6aebfc809b885dd8eef8d0b5078ca6337a050e2e97cd8bc1c4e9d')
    'native/crates/comgu-activity/Cargo.toml' = @(283, '69eeb503599978b9fed5d46eaeb3ca084ac4e5dcb0d482b4c228191a7aa0161b')
    'native/crates/comgu-activity/src/lib.rs' = @(3893, '8ed5cb9b54d1b037dce613fbd34a4e1172c6cbb1b16d6b272c626ca8dd58f89b')
    'native/crates/comgu-confinement/Cargo.toml' = @(631, '9b256b17a3ad5f109a3d27ce36fc3756d70b3d9243e6e13d2316cc7a34eeb5ff')
    'native/crates/comgu-confinement/src/bin/probe.rs' = @(3057, 'b931ac6cef62c8dbfc82bf22fff3cb9617ff8a17d896850dbfec7ed1ae9d5f6d')
    'native/crates/comgu-confinement/src/lib.rs' = @(2621, '727131f09680dcfcc459be6c5de310b04e0a5779250e73f71aa03d4ae47f7db0')
    'native/crates/comgu-confinement/src/platform/linux.rs' = @(19948, '2d99b03d9f1e2d489db9b7fd273f359969ad7a262ec9f3d6104ef126cc93bf50')
    'native/crates/comgu-confinement/src/platform/macos.rs' = @(1191, '5f7445e0ec0887081f3d27a3f983f7323dd1cb94e91a51b4e5e4722da5e5434f')
    'native/crates/comgu-confinement/src/platform/mod.rs' = @(1566, 'bffc2d194c044629621d8bcff6132a5fc19a8bbcdd452d0f8ef66de2776b8494')
    'native/crates/comgu-confinement/src/platform/unsupported.rs' = @(867, '78295c574e90eaa0acb5d4573968ebbc5bb7517e4ea1ebbc2ca3f682a6c42b7f')
    'native/crates/comgu-confinement/src/platform/windows.rs' = @(28812, '88bf641591552d4e0b05c57dd06e78eee0a01d1608a98bb920fee55ba0a0a4c1')
    'native/crates/comgu-confinement/src/policy.rs' = @(21523, '2b972edcd9f390b75bd52422d22fef194df627a6c4a04a87d91b96f43f5d08f5')
    'native/crates/comgu-core-backend/Cargo.toml' = @(563, '7d2b2b02e86972d17816626da190b85099fae5a2a1fea3881875c877b8d67963')
    'native/crates/comgu-core-backend/src/args.rs' = @(13732, 'f97926ebb83c20791af386228e634d3f8ba5dcea4349772240755123cd6af554')
    'native/crates/comgu-core-backend/src/find.rs' = @(2891, 'dc4f7490f5e64baa7fe365d95bba3f221142945b2abaaf5e69f23abcdbad7bc0')
    'native/crates/comgu-core-backend/src/format.rs' = @(3022, '13dae39964abc5e1e3d2859877933f72b2f4c6a37f8c3881aabc023b8e1d5dd5')
    'native/crates/comgu-core-backend/src/jobs.rs' = @(1216, 'a226b83ebf54a4ed4684eb16898151f54be45d545f29dbf4573ec8e6ab40cade')
    'native/crates/comgu-core-backend/src/lib.rs' = @(30372, '979e52a2b158780c7515e4b455b1fc6c0677c914bf941f24406643ff2f5e9472')
    'native/crates/comgu-core-backend/src/read.rs' = @(11293, 'd11410bbee79c7e5a4dde5f93e47467add09b1166728d19e8e14af41c583ac96')
    'native/crates/comgu-core-runtime/Cargo.toml' = @(1220, '829489d22276f11257db04e205819431a68c339afa95e6525382002d0ccf01fa')
    'native/crates/comgu-core-runtime/src/connections.rs' = @(51144, 'b78ba7c5ce3d72be763b7da46a5585e573375733afce017d06331b9ed3b0f879')
    'native/crates/comgu-core-runtime/src/control.rs' = @(20551, '8669e633d5d4ac23bfa43231c74905dbe441b0b86fd876232dea8d2d6928faae')
    'native/crates/comgu-core-runtime/src/gateway.rs' = @(40027, '484c03d005ec0056f2733dbd2cea2b9a00ddf79622f73f3961aa46b8a415a053')
    'native/crates/comgu-core-runtime/src/gemini_files.rs' = @(22708, '387827b46ed1465d1e42b4f242b59ff8ba84f85aa1637a3d3faf7b248872160d')
    'native/crates/comgu-core-runtime/src/gemini_command.rs' = @(12846, 'b829cc7de7bc00d2d1788ed59c786f2b71c074355f23ce2e8e843cf5805d7a3d')
    'native/crates/comgu-core-runtime/src/gemini_edit_backend.rs' = @(11954, '204bac197f1c352ebda9576ba9380c2cade13ff099622cd3eea586a5a3102628')
    'native/crates/comgu-core-runtime/src/gemini_patch.rs' = @(11202, '355850a7031701471e053bbf8c9ae6480dbee110415e0110de987a1566186316')
    'native/crates/comgu-core-runtime/src/gemini_read.rs' = @(10379, 'bd4d53244621b09d45f760821ffb05374370a172d40eaf87586f2800ff3e0ee9')
    'native/crates/comgu-core-runtime/src/hosted_zrok.rs' = @(65888, 'b6519109fca12168edabd1fbe3e14d9204ea9337fd27affa464faf3c1bf6a29c')
    'native/crates/comgu-core-runtime/src/lib.rs' = @(43568, '5790765dab0e9a7f9b46787122d9a2123472d5583dc63af1c8392310aeed100f')
    'native/crates/comgu-core-runtime/src/log.rs' = @(7217, '69dc29d13e481de88d6dd1e8d67c025896932a6ec8f2003159dd1a0a8e0ae459')
    'native/crates/comgu-core-runtime/src/providers.rs' = @(37743, 'ad85577d84b73dc6eabfc9aab752c4c062f42cb2c65e330b59be58008ed60245')
    'native/crates/comgu-core-runtime/src/settings.rs' = @(184677, '1b887d3ab786ce617da57917f07d92bac5881333715e6069e0ff26c2bd130e80')
    'native/crates/comgu-core-runtime/src/tokens.rs' = @(20530, 'b6c88f04fcc8073cb83193b96304de8a17eb11e1c9b87d96563bcf9eed9c4fc3')
    'native/crates/comgu-exec/Cargo.toml' = @(805, '04cef8e56fb14e7623906ec6894484c1e3773ba645f9c64dfebc34cf218da082')
    'native/crates/comgu-exec/src/apply_patch.rs' = @(17068, '06d8af6ce5cfa76bb73ad3f13ae7c889eb2cf5fc2e5393871ee4929fc7614684')
    'native/crates/comgu-exec/src/args.rs' = @(14873, '6d7b04baac1ee95188ed613d5375154af4dafe43eca1e8e98bd270f87cd8158d')
    'native/crates/comgu-exec/src/batch.rs' = @(11289, 'dab43b511ff18bdf984e4d3317d3cbff2f246769e04c2b22078042fc00153192')
    'native/crates/comgu-exec/src/bin/comgu-exec-fixture.rs' = @(4342, 'fe178e97b3cac6fdacd9b298452cdbbf855a7d3fc1a8b65e2f641e039283a7f2')
    'native/crates/comgu-exec/src/command.rs' = @(19887, '2feb5a2191f7ac837521c9055b96f12e6c2870e3111605edd866354f1bfec4d0')
    'native/crates/comgu-exec/src/env.rs' = @(4566, '309c89f1f33d4ce97f79e48d13c5c22bfa2a6c0ecc75607d6cc05b57a98622f3')
    'native/crates/comgu-exec/src/hints.rs' = @(60106, '993f395e4f5cd8e0365b2ef37112f48e1c79b30f0c8f6efe7d9e152fb8eb0b65')
    'native/crates/comgu-exec/src/jobs.rs' = @(9155, '0226b84c246a5c9c6d71e355152e5c8b95a5a5d73f70b4a82a0e1629854b8eda')
    'native/crates/comgu-exec/src/lib.rs' = @(3866, '515343c8811efe663ab592a209d32d3329a432b25203819ff0ae908a24a62917')
    'native/crates/comgu-exec/src/manager.rs' = @(60988, '8e3bfb4cd0fe0984b4fba3e466c6e6a113590decf97588c140c28b9a52d38c76')
    'native/crates/comgu-exec/src/ripgrep.rs' = @(2788, '0b7cef3b2f3f038b9ccba587bc57f726f4dd0be1e8fe421697392165b5cefb9e')
    'native/crates/comgu-exec/src/scoped.rs' = @(25708, 'c24a3c3c574c353413458b99bd8639400f5b5def74a19af05c2374498c64e08e')
    'native/crates/comgu-exec/src/shell.rs' = @(17900, '65229d127a5788e27ed4412da8fedd5a8995ab2c5834b4b86c23311d69b6b1b3')
    'native/crates/comgu-exec/src/text.rs' = @(17393, '4827abf1bd354a28a86b6cd1f3acecfba3683eb94d186e723da1127b20b3617a')
    'native/crates/comgu-exec/src/toolchain.rs' = @(12576, 'd15e6ce7dfff5ef59bb87f9ff823fcb859092f1015cc25f51247e79123c4faf8')
    'native/crates/comgu-files/Cargo.toml' = @(295, 'aec000fc212ef4f655c44d8b6389b96e02024044b539e936708011852d849b3f')
    'native/crates/comgu-files/src/authority.rs' = @(13537, '85cfa5354b1504b81dd9c2df2bcaa44d3b7214dedfdb6bfd643f087586c790f4')
    'native/crates/comgu-files/src/engine.rs' = @(37159, 'e4d1fe0a628c3199025c6215bc18eff7fe21bd6e7245923bdcd726670ca617f0')
    'native/crates/comgu-files/src/error.rs' = @(1877, '6be9a61973da91e79da197e4eddfb37924f7008242278171504922472dfe2bb7')
    'native/crates/comgu-files/src/glob.rs' = @(14179, 'f0ea52b92125bb08994425b6bedf0d91a593c8d7354d14c71eabb57e1718e3e2')
    'native/crates/comgu-files/src/mutation.rs' = @(1166, '29cf807b070174e4a835c353ab51d96bac637b9e5a68563e82199b139296c9a7')
    'native/crates/comgu-files/src/lib.rs' = @(1728, 'd356c492530fafa2f40cb85100bf3a187dbe54298516438b076419c60513b299')
    'native/crates/comgu-files/src/path.rs' = @(16164, '6b20668fa2fcd78ea9c800f0fe782c1eb2e1d59bad99141c391ca9ecbe562a23')
    'native/crates/comgu-files/src/search.rs' = @(25127, '8881b33339a4ad8c3cb873882eb3e0c9e1758cdc52f27ce05b542e64103fb22a')
    'native/crates/comgu-files/src/text.rs' = @(4073, '59fffc6294fb810ec7ee23f141d741182abe24e7bd17681df632ee99bb2763ad')
    'native/crates/comgu-gemini-gateway/Cargo.toml' = @(628, 'e999e8ef3c974004a0d2c36b4291633419146ea41a8c8a5428a54d42fa613383')
    'native/crates/comgu-gemini-gateway/src/crypto.rs' = @(13382, 'a5588dbb72985f2bd9b9cc9b7a7606ce9b686ac3c56c720d7386281ebc5c1b30')
    'native/crates/comgu-gemini-gateway/src/gateway.rs' = @(139495, 'b16711b1f7eb313ee8cede13275cdf70a36684c1e3b426a77eed82ed94f97616')
    'native/crates/comgu-gemini-gateway/src/http.rs' = @(14860, '3194547f4365edba2e5f814dc758cd519954f8a5b8b9317515fc50f1e120f4fb')
    'native/crates/comgu-gemini-gateway/src/issuer.rs' = @(28025, '77423525654fdeb282d41194556c51e2a4fc801b993ab5982d7de58991d42a86')
    'native/crates/comgu-gemini-gateway/src/lib.rs' = @(2493, '765dd932ab2646e39c82283ae49c33d3c8cbbc442071df6ff24821a09ffb6aa0')
    'native/crates/comgu-gemini-gateway/src/owned_state.rs' = @(12413, '005fe5283c400815c0fe42a5531be6c0827f7cd2c51e8e288f31948f1465a8bf')
    'native/crates/comgu-gemini-gateway/src/state.rs' = @(62893, '6afccb33c1e98d10366cc4f9ed9d78a3e1142c4067f66fe3e6cf23f7543d9f9e')
    'native/crates/comgu-gemini-gateway/src/status.rs' = @(6882, '226407326394f9cddf83a74171869917f9a666c37d6743cbd15a0a492b205202')
    'native/crates/comgu-image/Cargo.toml' = @(456, '5456893ed1fe82f1e413782dbf6eba201755946267877d76d79237ea9b5b326d')
    'native/crates/comgu-image/src/lib.rs' = @(12142, '8918769ab597217e824e6a352f66afb2559f802ccfc9afb56843b05606f29336')
    'native/crates/comgu-jobs/Cargo.toml' = @(276, '3d875ec279b9ca1de125813479bcace01049b5fb8b1ed84b9989a3a7bb1fbadb')
    'native/crates/comgu-jobs/src/activity.rs' = @(11931, '217b970412cb3e875be4988922c1f01fc6923341d108698b4e316a6d874c9e75')
    'native/crates/comgu-jobs/src/activity/tests.rs' = @(9557, 'ec564e3398573eb46efd4b5582a5d10801d7dca676ced007c740db7b9a323bb3')
    'native/crates/comgu-jobs/src/lib.rs' = @(1092, 'd9b050d9aea59a27dabcf9638852b3fea114c66f26979e42050c2d42e0b81584')
    'native/crates/comgu-jobs/src/model.rs' = @(15774, '7a97f0be4c75322be12adb4f3a1c912c0eea5fdc2be1771a066681a465d04546')
    'native/crates/comgu-jobs/src/runtime.rs' = @(27639, 'c9bd2cf6aba35db607cf75cd6d257f266b47a427cfe0069f9b45e5f7e83a078c')
    'native/crates/comgu-jobs/src/runtime/tests.rs' = @(33764, 'e7dba4a521d9135f81a57ce5adf104688db016b508acf7e6fe424db0b368947e')
    'native/crates/comgu-jobs/src/store.rs' = @(46526, '6b849f566cdc4b566b8290848fdcfd23e4723cf633298b2931da5cea03ec657c')
    'native/crates/comgu-jobs/src/store/tests.rs' = @(36330, '53b0e191183708bc577d6acb7cbe8ba31dda91ac2dd517cfb2e31271882fc288')
    'native/crates/comgu-jobs/src/test_support.rs' = @(2362, 'f1145fbdf8637b5f82d3496aaf7470229c20991c3c8ac6e9077a7bbc9a596dfa')
    'native/crates/comgu-local-control/Cargo.toml' = @(569, '6a3a7bda5c7b2a0252c7340bb6fde7606776efb9dbbb92cf3a8d31c702ecd3d5')
    'native/crates/comgu-local-control/src/host.rs' = @(18529, 'd87b2eea6499a874e85a61420654a6c4607326d6189bf3d4527dfc2ab9e09cdb')
    'native/crates/comgu-local-control/src/lib.rs' = @(15257, '940fafeccb88e1ca53c43ae5be801d1085cead2df8ad7c1e05fd8fb51281dfa5')
    'native/crates/comgu-local-control/src/status_client.rs' = @(17278, '56476601ce087502460e43cf144460ea74d28612541e3e2adb197b5631795643')
    'native/crates/comgu-local-control/src/token.rs' = @(14614, 'bd8f3201e78fe4d0597ad406ee8fbc8872c08310e8cde29dd5c589700a769508')
    'native/crates/comgu-local-control/src/transport.rs' = @(43883, 'eed8b7d44d57de28326e7e2f6c8e250085456d6ba29132a29e130b8ab628c170')
    'native/crates/comgu-mcp-admission/Cargo.toml' = @(228, 'd6bf7cd97cb1c887dcda696abb6911fcc1c2d8fdc5293ab8e5488e7298cb4a35')
    'native/crates/comgu-mcp-admission/src/lib.rs' = @(6683, 'd16257bb60b55303284752beb23d24e6ff5e37f60f58bc3b2111ce2015e86df6')
    'native/crates/comgu-mcp-discovery/Cargo.toml' = @(234, 'c100ba766a6e0fd564770c88bcdea8b97d1b24fa4476da85a562f49d432a753e')
    'native/crates/comgu-mcp-discovery/fixtures/authority-projection.tsv' = @(573, 'd6bc2cacad6bd79f6d2a069e6ac38c93368474d8c48502696bb703960d57b549')
    'native/crates/comgu-mcp-discovery/src/lib.rs' = @(13293, '92d407d02251d7973fff87977fd6d43aad8f48db931de53e58748a0074111a43')
    'native/crates/comgu-mcp-envelope/Cargo.toml' = @(153, '25459f7918509a0b9f9023f2ab0eb2595e2e14852a175ff784c77dc38c299f3e')
    'native/crates/comgu-mcp-envelope/fixtures/observations.inc' = @(11117, 'e456de863e7b21168751799054a1cfffabfda5f1cd36dd408a1bfac39c3d1c25')
    'native/crates/comgu-mcp-envelope/src/lib.rs' = @(9309, '857385438e2dfa28169b955c2eae8975792266081eab806d573b2833ff086c85')
    'native/crates/comgu-mcp-envelope/src/read_arguments.rs' = @(7432, 'c82b1c7c58938cb64471e32ec564a09d7785a8e0b28341bbc8f56ac3f1fd891b')
    'native/crates/comgu-mcp-server/Cargo.toml' = @(597, '01530d5144a171b5125ae1e5245cd75fe7632cb6b89b5648f478fe6ff299d2d9')
    'native/crates/comgu-mcp-server/fixtures/pinned-core-descriptors.json' = @(5260, 'd2fa51c5e97477ab9542d3e94ad94ba4276a04a7ab57d5b1907572906bdd6583')
    'native/crates/comgu-mcp-server/src/descriptors.rs' = @(24182, 'fb3b2ac50924d614ebb7e9e873095bd6e596fcb9a19498be5513bb4aee56aac2')
    'native/crates/comgu-mcp-server/src/http.rs' = @(15949, 'c9d1107c26274799568b5e516446f2ecbd7419ce61712c1c8d98495aba2edb26')
    'native/crates/comgu-mcp-server/src/lib.rs' = @(1544, '870d0ddd5b981021c8e818564688dfd1a5cb2295a91e1cb63b19f2532bd2557b')
    'native/crates/comgu-mcp-server/src/request_id.rs' = @(967, 'ed1ab5a41d8732682ac7d0976278978c082ac98823386c0db1e25636cbed0995')
    'native/crates/comgu-mcp-server/src/server.rs' = @(121246, '47d6b883e427ae16157c8a43abf32f533f7a7dca2dd3a369097713f825fcb750')
    'native/crates/comgu-mcp-server/src/strict_json.rs' = @(3881, 'f63e6d45c83d531f6119debd674aa5483beff1dbfad6f4ed3eb4d7cee032d7a5')
    'native/crates/comgu-mcp-server/src/surface.rs' = @(9525, 'ea348cc80661c8fcfa963675b30353e8565fc776c9bac24a5fbbd0e01d845f55')
    'native/crates/comgu-mcp-server/src/tools.rs' = @(16345, 'd6f43cec1426b39ffba0649fb047a5a61b3b735b7b7930b6a546b01309cb71a2')
    'native/crates/comgu-patch/Cargo.toml' = @(224, 'f2fbfc5e28fe69af346df98eaf56400986561996f84623b7aaa9f952110ad3ad')
    'native/crates/comgu-patch/src/error.rs' = @(2033, '5f57178a23ccfc6cc0e0a33d0009dea210830ff029014e7f86b2c5220af661a1')
    'native/crates/comgu-patch/src/hunk.rs' = @(2682, '76ba54a22d60269b1731e1815807b19dfc6cabf219902159ef8415ecca9353af')
    'native/crates/comgu-patch/src/lib.rs' = @(1038, 'd673e3989c80290a6ed81605aa6a1b9281ee59a26fb35db5048845a35ec9de09')
    'native/crates/comgu-patch/src/parser.rs' = @(16213, '09486400e9062d3e4ed53173129e0015fe94da5cc0169925ba0d559892976c29')
    'native/crates/comgu-patch/src/runtime.rs' = @(32323, '390cebde6cdebb1b648e5055120451b620dce16e0bda5880a958f317638ee1e8')
    'native/crates/comgu-patch/src/seek.rs' = @(2936, 'f8172704b68e8f2c1eeff07cbca13d8193c704b69d0993fa94a963e14eb1f912')
    'native/crates/comgu-patch/src/text_file.rs' = @(3933, '8a874715eb5cbec0a034756f040579e3456d4847b91d182c327295fb5c16e0d6')
    'native/crates/comgu-patch/src/update.rs' = @(5959, '058820dcbf0000c75f218e3a029f2c0b3fbdca6973df83f4b636e8b3169306b7')
    'native/crates/comgu-profile/Cargo.toml' = @(359, '9495369284f4ef74e772dab7bb589b550e9a981bd0a199efc94422be76b684c6')
    'native/crates/comgu-profile/src/lib.rs' = @(30283, 'c3e423b4b4b4995a566a3995b6928dd9132e0b46171b133d853f434cbdea9c4a')
    'native/crates/comgu-profile/src/native_state.rs' = @(11314, '701306fd92c84546f3ccb7bd10a84e9ec221fb65f494c485bf0c140baedfb252')
    'native/crates/comgu-terminal/Cargo.toml' = @(840, '1bdbf95d47f65259e39285e9748949d6b49d0fa149009d427b99af0f75c51e90')
    'native/crates/comgu-terminal/src/bin/fixture.rs' = @(5044, '0e75b579098c46f576392a2c2d2f2d7b342983b02f15cf159330cb4fe3b65900')
    'native/crates/comgu-terminal/src/command.rs' = @(11784, 'faed7d68151347f969fcb6f84a25684e254944605c94a16f6076819e7c3817cf')
    'native/crates/comgu-terminal/src/lib.rs' = @(1879, '2eef18508edb6d15508e7dfa06e1bdb36f4b31955cbb90c29a82a9e59857ff5c')
    'native/crates/comgu-terminal/src/output.rs' = @(2569, 'e5641dcbe890b826e6874be54634167cb13ff07642ebeb81e1d1bcc0f70ca600')
    'native/crates/comgu-terminal/src/owner.rs' = @(3143, '556e622585a843396db818472c61583277ded51236beca6e1754b3fe1078b794')
    'native/crates/comgu-terminal/src/platform/mod.rs' = @(1001, 'a3e3593b055b8a7ef57586526f05739304e5720a10bc8db883790c1b0999a0d9')
    'native/crates/comgu-terminal/src/platform/unix.rs' = @(17607, '7f8633c48ddda1d213176098e4f12898a6d0e64b28b854cc3238175bf4726be6')
    'native/crates/comgu-terminal/src/platform/unsupported.rs' = @(940, '31e789f19f64719b5c9b151e6931c6ecd82d7970c354ce81bd3930d75cac5300')
    'native/crates/comgu-terminal/src/platform/windows.rs' = @(15161, '24d3df06278fb01e93826236e5744deadef980f4e0c552a573a156f548564e53')
    'native/crates/comgu-terminal/src/session.rs' = @(20951, 'fbee179b8b536a76c233998f8c7860599d6e65e39e185a7345d413a2bc652ed3')
    'native/crates/comgu-terminal/src/tests.rs' = @(32994, 'd29c06f05b715636de40b7dba86c54f0f4d999cd3de1933c1d9fc6ddcbb30846')
    'native/crates/comgu-tunnel/Cargo.toml' = @(937, '2e93aa9299f20faee4404b60fed1bfaf8712f5dbd6b66b5e43f5b34fad080876')
    'native/crates/comgu-tunnel/src/cloudflared.rs' = @(29737, 'ab7e52164b238f912873ff37ab9d7e1109c8b35a70c4d6746e205c1a054b669a')
    'native/crates/comgu-tunnel/src/connection.rs' = @(16242, '187def95882cb6f6aa476c08775f82d4befdf7e320133f68535491f1a3fb3592')
    'native/crates/comgu-tunnel/src/issuer.rs' = @(3479, 'd667e9858c6273622c191c838fab57dee3d484589aed7c7005d5e9e001cada84')
    'native/crates/comgu-tunnel/src/lib.rs' = @(4066, '4ee1fcf0aa7e2995bbdb26592a257fa60f51239eb500a7beb6c4eb236164ee5d')
    'native/crates/comgu-tunnel/src/openai.rs' = @(24820, '25ccae7061443c95ba4460833a01324a20e8121b57bc176d6b73829358023994')
    'native/crates/comgu-tunnel/src/refusal.rs' = @(667, '7ce5f6b46d4243742daa71ccfa369afa2fc14545fdd34f095cb179e24d5b130b')
    'native/crates/comgu-tunnel/src/serve.rs' = @(11543, 'f552269ab566ea0909d8982692ba7bd584bce7982204f5ddfa6a97abb804dbb8')
    'native/crates/comgu-tunnel/src/strict.rs' = @(2687, 'a81383592e57a92efa98acbb279506201489bd360e66e5d59bbbf40dde1258a5')
    'native/crates/comgu-tunnel/src/tailscale.rs' = @(12851, 'd96015c3c43488ec34e32b2786f4d1ef52ab2868cfc1fff2759eab536aaa20b5')
    'native/crates/comgu-tunnel/src/target.rs' = @(5443, '13cae651d485f81a276e466b8fd4cdb18cffdbf3b0337ec41bfbd5891595df62')
    'native/crates/comgu-tunnel/src/transport.rs' = @(55091, '22514fd190864a169304f34ceae2cd9d2ded1f5d4d40373a36234462e67bb7de')
    'native/crates/comgu-tunnel/src/zrok_hosted.rs' = @(27106, '230f043f1d30589c46cdd0310d7a95825887d373213f53100143e382b658c5ce')
    'native/crates/comgu-tunnel/src/zrok.rs' = @(37627, '476cebc1c593f476cda05ab62133cea4a18d4426dd38aa53e6f9e6ffdd9b8168')
    'native/crates/comgu-core-runtime/src/cua.rs' = @(102592, '6b30ba0cb4bd8e6a2c17cfcec4a201e463f7c4a70836382320a25c73e704c67e')
    'native/crates/comgu-cua-adapter/Cargo.toml' = @(400, 'b2f184c0ef41f0cf4c65f01c396389ecf1ecc24e4c6ee022a183974d1dbc2e59')
    'native/crates/comgu-cua-adapter/src/adapter.rs' = @(47601, 'ad5cefce02cc28e012ab0ba57bc1393edca1411c229fc572cc1cadfd3031d0a3')
    'native/crates/comgu-cua-adapter/src/bin/comgu-cua-synthetic-driver.rs' = @(18044, '08a17b8c575ee93d4d59ae4b00680b8a59777fd7b157352ba8ff0ca70a097495')
    'native/crates/comgu-cua-adapter/src/capability.rs' = @(9679, 'c7fc54f1720f31c3ac52d8331fd1464ae880db5058118e4f0c7dce48b06110f2')
    'native/crates/comgu-cua-adapter/src/lib.rs' = @(1213, '60f7901242f514a423d05bba520cb30f3bba5385e4f1cbbb9f5806b7ed766413')
    'native/crates/comgu-cua-adapter/src/protocol.rs' = @(6854, '3232539ee79acfafc4cc36e3ec121955bd06706ebc716c20b2c2d3bb340a2b74')
    'native/crates/comgu-cua-lifecycle/Cargo.toml' = @(156, '06b635b0c8af1041f24179477971f2e4602ba3e985e80f00dedefded51d1524c')
    'native/crates/comgu-cua-lifecycle/src/lib.rs' = @(19279, '52be1f4fa36870821de3a36d392ec5c2d0a2dcdd85b360134d46553462967ec6')
    'native/crates/comgu-approved-read/Cargo.toml' = @(261, '814f5789131c2a03ef1f0201c5a30d5154fd855beeaa5d94ddffaa3c719ff5ce')
    'native/crates/comgu-approved-read/fixtures/v4-stat.tsv' = @(290, 'b94c5785eb40364b02388cbc0bc113f48fa3fdc1b8fc32ca1db1ed92065e9b3b')
    'native/crates/comgu-approved-read/src/browse.rs' = @(19988, '5fd28804c1113042ba29a3c4c77e9bbee0bcc969cf9e4eb22ebb6352c58c6357')
    'native/crates/comgu-approved-read/src/legacy_config.rs' = @(8289, 'b80e2b4d3cca8beeb55a6ada722d1c50122fcbb9a2fc33cecd6dd6a7e9a79035')
    'native/crates/comgu-approved-read/src/legacy_config/tests.rs' = @(5869, '1515abd7bb7e03f7bf702ad63846507a1d282bc5f2419c8ada81fb7dcdfc229d')
    'native/crates/comgu-approved-read/src/lib.rs' = @(8465, '50dbfc865caf827696b165c9b351460fb20b3ffa723d8e3d737ad92b33cfc713')
    'native/crates/comgu-approved-read/src/metadata.rs' = @(4624, '833ff3f914d99b208c7c9e6ac28cbbff3a1d44bd13fbd421b2792f75a3bad2c4')
    'native/crates/comgu-approved-read/src/metadata/tests.rs' = @(8044, '74e3adeafaa17a90f95dcde2d5c01ed3e725c7ce501e828459b1bf68a4d0caf1')
    'native/crates/comgu-approved-read/src/tests.rs' = @(6503, 'bd8068cdecd51175ac8f484c537fb574e87c247de48cc25c070850f9914820d4')
    'native/crates/comgu-approved-read/src/text.rs' = @(9431, '7f00450fa5984b872dcba60914144450d3f0b1a44f0263cb36b9b6924054fd8e')
    'native/crates/comgu-bench/Cargo.toml' = @(531, '046ae1a7d80ae62e1f5672e89671d37f1f85fc957abd4a167e1e397111c3be78')
    'native/crates/comgu-bench/src/main.rs' = @(34235, '136e3b777dcfadc9ad994e873ad16e1f07834ce1b7e71fc9227242eba30d989d')
    'native/crates/comgu-cli/Cargo.toml' = @(696, '5899f5f67ca50ebdacd3d86c2d5d890597f001bd8900bdb2607260b57a1548e7')
    'native/crates/comgu-cli/src/main.rs' = @(28661, '3331d91d97683ea0d860030b5a2d0e1acfc4787212675be7083b3355ebd1ebdb')
    'native/crates/comgu-core/Cargo.toml' = @(165, 'b3f39373ae60e1ccb80f05a7769446182c2392176779d511d3a46cbd843187e5')
    'native/crates/comgu-core/src/lib.rs' = @(65, '02ed0de6f467d8dafdb3e7c3cc484de4d12c880bfe565dfc5bd939ff31e44d1b')
    'native/crates/comgu-cua-driver/Cargo.toml' = @(2751, 'b5ea8837aa90152bdf4566eecd301364348a4f91a729f5e96dc240ba770e723a')
    'native/crates/comgu-cua-driver/src/geometry.rs' = @(3317, '1eb3d533d4feb415e4acd5ba74e2339726a6c0e09f5ee5f6871a9370639a17fb')
    'native/crates/comgu-cua-driver/src/lib.rs' = @(11827, '9cede49c999ab02a460f5dc1d06469e68573a0875462b1179fc7755aa34e3ffa')
    'native/crates/comgu-cua-driver/src/linux_guard.rs' = @(28193, 'b360c1b647d3ce4e097a75bb9ace29547ec33892db3f25f34cf6fef1e175e5b3')
    'native/crates/comgu-cua-driver/src/main.rs' = @(8041, '800eeb2fa858bfcafe5701abd0bad2a414c14c1ad69c7e8bc760c3d00d387885')
    'native/crates/comgu-cua-driver/src/ops.rs' = @(54864, '293f8e067dd9ee68100e0a272339fe7784e0d195864344a3795bb51c2d494073')
    'native/crates/comgu-cua-driver/src/payload.rs' = @(59852, '72c73e137d19b1e219ac3bb6383716d36167af8f31f910634a7a70e66e835e81')
    'native/crates/comgu-cua-driver/src/platform/linux.rs' = @(26982, '74b20d1f8c5b48d83ecb7a397b126014b79d92a96a32d2b20fc8fa8822466c27')
    'native/crates/comgu-cua-driver/src/platform/linux/atspi.rs' = @(26219, 'aac2bb659dc65e9d52acfadfb227eab755742ced2b32c0b1d22b883798479d5e')
    'native/crates/comgu-cua-driver/src/platform/linux/lock.rs' = @(16131, 'b68761d95ad7dd4e6dbcf3d5ec7e4c2ba765eab4e1e2e469645de9576256924d')
    'native/crates/comgu-cua-driver/src/platform/linux/portal.rs' = @(35181, 'b17f641991d52d416796230cc8df94e748d48ec84614fa174c9bac2cda7b968c')
    'native/crates/comgu-cua-driver/src/platform/linux/x11.rs' = @(104077, '4995eb3c13ff3239fdb57b9c4b411013f58292a6caf4155afaccf4cbe4752045')
    'native/crates/comgu-cua-driver/src/platform/macos.rs' = @(95698, '90c143dd97f3bb7e44b7b361b6391837e4b416944688ad1b11faf375e2599acb')
    'native/crates/comgu-cua-driver/src/platform/mod.rs' = @(7806, 'd796d9a4a81d5e74481e8c1f9c62bee274aba5ea22ff1eab57fbfe42574f68da')
    'native/crates/comgu-cua-driver/src/platform/unsupported.rs' = @(1587, '3990f28a6115d4bcded6c0e53cf36a04f7044c57af0efbea11a0a2303eb1bc63')
    'native/crates/comgu-cua-driver/src/platform/windows.rs' = @(88847, '3e7d13d4a71123ec9b4d9e497b89572d5f34946768e542561c3cb71fc767f1cd')
    'native/crates/comgu-cua-driver/src/win_plan.rs' = @(10181, '04e7844805042726440fd307a0e6aaca7b0549421b9e76b98b5d0ff592c42b41')
    'native/crates/comgu-cua-driver/src/x11_text_plan.rs' = @(9110, 'de95b9cfbefc7b39f5e7b794c447e7f5e09bddcf1c6e578752b0a3ebf8fc2230')
    'native/crates/comgu-e2e/Cargo.toml' = @(649, '18f75cedfc87c938db7402a1251c8cc0abfcf620e3e9c6ab1476fdb0212282c0')
    'native/crates/comgu-e2e/src/bin/comgu-e2e-core.rs' = @(4043, '428ea6f9873d7783e9cc2ca8ee28868c5e46a5f088edb22621566a4b70414856')
    'native/crates/comgu-gemini-receipts/Cargo.toml' = @(144, '1f395a4adf757288f31cfb75841818a8a43cad4f39f7ef028a1c35734e30216b')
    'native/crates/comgu-gemini-receipts/src/lib.rs' = @(41911, '3f5757fd3f0a7067e95e976c2ed696c876c82828f6dac41f624f9cb605e17161')
    'native/crates/comgu-install-identity/Cargo.toml' = @(384, 'b96a3b99cbccd5df4238d5c32100220a59f3dde2b391baa1724c565673d53fe0')
    'native/crates/comgu-install-identity/src/lib.rs' = @(693, '00cdb90ad82dd9f167a491abbe353f213387a6fe3767869c0ae8140cad1e9431')
    'native/crates/comgu-linux-core-entry/Cargo.toml' = @(467, '5fac7119732ed95a5929258a35efc44d0bae299f8cea5a17b4147676abe8bb6b')
    'native/crates/comgu-linux-core-entry/src/main.rs' = @(26530, '536fd1ea963cb48527ae4d3bcb0fd2b59e2a435c9fa58a618075af0021f79ee1')
    'native/crates/comgu-linux-location/Cargo.toml' = @(256, 'edb7a7810d6280f511934060c2c3950ba6bca2524e4b9778051835c99abc9971')
    'native/crates/comgu-linux-location/src/lib.rs' = @(21899, 'e409380f623c9f4ebb74459beceedde3987e7564c4c3f32a7c4f115ee21b817d')
    'native/crates/comgu-migration/Cargo.toml' = @(467, '6abd3bbce74a02521e308e47ab18a36ad320a57cd6a135dc361198ba3d1c48f9')
    'native/crates/comgu-migration/src/lib.rs' = @(23070, 'cd75af119b450cff891ad0845125b960f56f8829b6cd50595c4524866ae370d6')
    'native/crates/comgu-provider-mocks/Cargo.toml' = @(270, '4db1b850933616d28ef5f57a9b2acf1cc19f36951753c34376032afe1bdf4d2b')
    'native/crates/comgu-provider-mocks/src/lib.rs' = @(1445, '1400a88f3f2115338f050a43bf599d54421656b9d7fff370f1df4b8ffee427ec')
    'native/crates/comgu-runtime-owner/Cargo.toml' = @(797, '9fbb5d0acc161addffbb37cd50de0d42a91a3c913cf1ad7b6693ee959b34f319')
    'native/crates/comgu-runtime-owner/src/lib.rs' = @(24225, 'ede96a852dfc4656407ce6bd31275d38b525332288c789b89c1622bbc792fd00')
    'native/crates/comgu-storage/Cargo.toml' = @(378, '63424a253a88b7111506b860b5808082e216ef2f87072c4135f2b953b37fa4ec')
    'native/crates/comgu-storage/src/lib.rs' = @(54986, '3f6c5ecd668f328e8cbcf24d3d54170fec57f0e145d4d61e377efb399a972987')
    'native/crates/comgu-windows-core-entry/Cargo.toml' = @(622, 'f7f150c097c31f7e4f1509a04aec04ba60b4fbe24649fcee0742d8ea2e37c28d')
    'native/crates/comgu-windows-core-entry/src/main.rs' = @(13007, 'edacc04e2ce5d6850696278525d981602a516f50859068576bd5a170b01b4645')
    'native/crates/comgu-core-runtime/src/hosted_tailscale.rs' = @(8251, '676c003fcdc141bdd342a8cb93d57b01bc5ca146a56efb307d05d1a12b33639b')
    'native/crates/comgu-core-runtime/src/provider_bundle.rs' = @(10599, 'c837a011a2c7df97ef72309a12b4dd1eb82295cb46a54d3f20648a14ecfaa569')
    'native/crates/comgu-core-runtime/src/settings/provider_vault.rs' = @(20494, '62c9288766290b6daa14ce3850e9ddfcfd1b24ea8c21e6e3d1861cb643bdfc8f')
    'native/crates/comgu-core-runtime/src/tailscale_owner_records.rs' = @(6295, '46160df9dda96d7991bc4992b9e2da1a22a0c1b62e4315d9225fdb382d6faa41')
    'native/crates/comgu-gemini-gateway/src/tailscale_daemon.rs' = @(23272, 'c534ff3e3ed849cde7ba306a52887c456016b2aeafe5b497660dd5c6bd38b758')
    'native/crates/comgu-gemini-gateway/src/tailscale_managed.rs' = @(18330, 'f59d040bb8619ed255d69de9a7d8dfa627b77a89173f9385f66dbe145102ebce')
    'native/crates/comgu-gemini-gateway/src/tailscale_owner.rs' = @(8287, '024d66b50741a0ecb125172d8f795f23ead4256ad6820324c04c979ca3fdc432')
    'native/crates/comgu-jobs/src/presentation.rs' = @(4315, '66ae08140076419413ad706590b0964d4cd2545bcdb7e2fe0c6be0cb151819ab')
    'native/crates/comgu-tunnel/src/tailscale_verify.rs' = @(4526, '2a200ff22422cce723d508af2f1b24b00e768dc9b5199a1dffb370edf2687d6f')
    'native/crates/comgu-windows-owner-fs/src/windows/provider_secret.rs' = @(3430, '94c12afecefd55bfd1436c5bb8c25c2d507dd8b875919c9d5d8de5090263cd61')
    'scripts/rewrite/openai-provider-v0012.json' = @(4175, 'd9799be565c0117aa21cfa41ff427b14b37ed40fefb9d8e48fef8635a0b0dce5')
}
if ($inputFiles.Count -ne 270) { throw 'Unexpected checked-in input list.' }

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
$nativeManifest = Join-Path $stage 'native\Cargo.toml'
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
    & $cargo fetch --manifest-path $nativeManifest --locked --target x86_64-pc-windows-msvc *> $null
    if ($LASTEXITCODE -ne 0) { throw 'NOT_RUN: reviewed locked Windows native crate bootstrap unavailable.' }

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

    $driverDiagnostics = [Collections.Generic.HashSet[string]]::new()
    & $cargo build --manifest-path $nativeManifest --locked --offline --release --target x86_64-pc-windows-msvc -p comgu-cua-driver --bin comgu-cua-driver --jobs 2 2>&1 |
        ForEach-Object {
            $line = [string]$_
            if ($driverDiagnostics.Count -lt 8 -and $line.Length -le 1024 -and
                $line -cmatch '\berror\[(E[0-9]{4})\]:|\b(LNK[0-9]{4})\b|\b(RC[0-9]{4})\b') {
                $code = if ($Matches[1]) { $Matches[1] } elseif ($Matches[2]) { $Matches[2] } else { $Matches[3] }
                [void]$driverDiagnostics.Add($code)
            }
        }
    if ($LASTEXITCODE -ne 0) {
        foreach ($code in ($driverDiagnostics | Sort-Object)) {
            Write-Output "Product CUA driver compiler diagnostic $code"
        }
        throw 'Dedicated Windows Product CUA driver link failed.'
    }
    Assert-ProductInputs $stage $inputFiles
    $driverPe = Get-RegularFile (Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc\release\comgu-cua-driver.exe')
    Assert-Amd64Pe $driverPe 3
    $driverHash = Get-Sha256 $driverPe.FullName
    if ($productMode) {
        $extent = $pe.Length.ToString([Globalization.CultureInfo]::InvariantCulture)
        Write-Output ('PRODUCT_DESKTOP_ROLE|' + $extent + '|' + $peHash)
        $driverExtent = $driverPe.Length.ToString([Globalization.CultureInfo]::InvariantCulture)
        Write-Output ('PRODUCT_CUA_DRIVER_ROLE|' + $driverExtent + '|' + $driverHash)
    } else {
        Write-Output "Product Desktop link static PASS: AMD64 GUI PE32+; bytes=$($pe.Length) sha256=$peHash"
        Write-Output "Product CUA driver link static PASS: AMD64 console PE32+; bytes=$($driverPe.Length) sha256=$driverHash"
        Write-Output "Stock SDK mt version=$mtVersion sha256=$mtHash; RT_MANIFEST #1 matches pinned source policy."
        Write-Output 'Product Desktop WebView launch, Core pairing, setup, profile, installation, package, and release: NOT_RUN.'
    }
} finally {
    Pop-Location
}
