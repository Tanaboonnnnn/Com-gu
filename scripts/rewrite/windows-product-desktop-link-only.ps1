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
        type = 'win32'; name = 'ComGu.Native.Desktop'; version = '5.0.4.0'; processorArchitecture = 'amd64'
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
    'apps/desktop-windows-v5/Cargo.toml' = @(1640, 'a1e1e47f350867dc474bf1100f1f9e9dc478370e0960323500eac80caa028b6b')
    'apps/desktop-windows-v5/Cargo.lock' = @(107050, '7e2b966ba104d1b39ffdad0b5106ebdc865836b497371d71d7562be73acb18af')
    'apps/desktop-windows-v5/build.rs' = @(1376, 'aead27031b77c680352ab82af80aebdd64b4732c0f61678ec847de932b3d2df3')
    'apps/desktop-windows-v5/ComGu5Desktop.exe.manifest' = @(759, '7fc70c9d7fe271272dee55f318a01934872a45ef3e157fc06b477a95d34ca135')
    'apps/desktop-windows-v5/tauri.conf.json' = @(843, '01c8c1fbe59d72cb1612c311c7eb59e6d1da4facbe13e30482bde47d1dfcba0e')
    'apps/desktop-windows-v5/src/main.rs' = @(10085, '3244f03f1b04d3bc5039d7c98a00bbd6d37dd4ee98abe8d032e9234d9c9f67ca')
    'apps/desktop-windows-v5/src/core_host.rs' = @(20997, 'cc06dfdfc505d3118bc71d5d2ee3a4ee16f3c32138de2aa32a83147e4884ec9c')
    'apps/desktop-windows-v5/src/updater.rs' = @(9517, '38b70f9e8db5d3241aacee8d63e79b789c7de5cda755e9871c7a95b70b288255')
    'apps/desktop-v5/lifecycle.rs' = @(129391, 'a9ec71bfe36975d78108eb90207bbfabb6ad5d99c8ed0cfcb7cea06c6ceaf19f')
    'apps/desktop-v5/desktop_activation.rs' = @(12540, '7730db4d96c9831aeb4571f2b622e580e3e6ebb37f503df4adc1081014bc13ce')
    'apps/desktop-v5/desktop_os_preferences.rs' = @(37337, 'b8b4c7a145b8b05486cb66d539d5bed9b27b57a90b3b6160a4d3883396e74d70')
    'apps/desktop-v5/desktop_policy.rs' = @(4475, '92010d48cdefb45011ba04598a2eeee3523d2270b0bc153579e2607ba208b442')
    'apps/desktop-v5/desktop_session.rs' = @(30256, '7dc8f1e81335d75d5548fa6dec59f91b663657674df6bcb78763d5c189f89a6c')
    'apps/desktop-v5/native_clipboard.rs' = @(6485, '3c82a2a7265fb4b74130242d4c80044e1d94a940bcfd1cba236cde67a10dee2d')
    'apps/desktop-v5/owner_diagnostics.rs' = @(16935, '2cdd976cafebbaa1fe2cd63771ef2a4d8fff0bd81e4a6fdddce2a32db3b1ba87')
    'apps/desktop-v5/pair_dialog.rs' = @(14403, '988e2f0aeaeac07187abd4fb46b3105bb649290db8844e02cd2c201801184cc3')
    'apps/desktop-v5/setup_links.rs' = @(4557, 'b9241fe5820409309b6aa2cd6bc1ac55d013a6a875a1aa093137afa9d6491626')
    'apps/desktop-v5/assets/index.html' = @(25240, '085f5b5524f06262c524eba809f67bd21426ca291e92bc2d541ead24a8262bee')
    'apps/desktop-windows-home/src/origin.rs' = @(4495, '0873c3c6d804b53beb7db4bbca7e50d841622a58d535f81864b974d9ec308ff4')
    'apps/desktop-windows-home/src/windows_cache.rs' = @(21361, '86fb6fdbef4f051eb5b318f5cef9ff0cc875175df8bc780ecbeaa50ce58c9c3d')
    'apps/desktop-windows-home/assets/styles.css' = @(33635, '4dd2a35912b03e4f0e08613008910989a28b632d02fb523ab5699671f6532c4d')
    'apps/desktop-windows-v5/icons/icon.ico' = @(131384, '2a791f66eb377226590d89df175420ef63e5b96e7cdd8caf45ab59692728f718')
    'artwork/comgu-logo.jpg' = @(4666, 'f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5')
    'apps/desktop-windows-v5/src/home_bootstrap.rs' = @(13748, '48ce70f56581b16a2e200fcf9766d5a7a0a30c68f56e49136413797615b0c828')
    'apps/desktop-windows-v5/src/activity.rs' = @(24014, '191e7d6992b2541a14a2fdd8c879e9897a4c27a73300716431d206439031ae3c')
    'apps/desktop-v5/assets/activity.js' = @(275595, '92a385b7c1d610606a929be023b5483aef2cc4a9470fa7267e688dafd246bf6d')
    'apps/desktop-v5/assets/activity.css' = @(46658, 'e4c3ea0396576c59321989120e40e6b47b0958db1a13454ce9143caa9ff24fae')
    'native/crates/comgu-local-control/src/activity.rs' = @(13208, '06ff8fc7c996877e8f1b85ee01b06f6c16c50aa21340ce0726dbd3fe79bde85a')
    'native/crates/comgu-local-control/src/state.rs' = @(25011, '7e7481535f6f649977da0a8eb55da848d10996fded6fa3282607ea0a1904c243')
    'native/crates/comgu-local-control/src/windows_client.rs' = @(7914, 'e2b4ed1ee648e5fee7e82e1fb2a5ab46f56d6619ec6d0066258e7b0387928ca8')
    'native/crates/comgu-local-control/src/status_client/reply.rs' = @(7936, '0f9b383eeb440bd9532d4370eb09d3d7434e204485428b3326721531f40aa1e6')
    'native/crates/comgu-windows-owner-fs/Cargo.toml' = @(806, '18d56563c35a885a86cf3420131f33e091ea0cf236bfdd980a86dc790e77a08e')
    'native/crates/comgu-windows-owner-fs/src/lib.rs' = @(3713, 'ed99a486fbf0cea55e8ccb82ddaffabe5dbfd5f1175fa246468ffd38625f4f54')
    'native/crates/comgu-windows-owner-fs/src/policy.rs' = @(19358, 'ab74457da16291c47f037397313c91e06183825b486a79efc9c29dd067639653')
    'native/crates/comgu-windows-owner-fs/src/windows.rs' = @(30304, 'c51d46157f68901f155a72d417ba5482fdae5378ec8588c8a4566ea583f85b3e')
    'native/crates/comgu-windows-owner-fs/src/windows/foreground_evidence.rs' = @(14962, '800dabb28c14e320c1ebd18edd2dbce57b3fa2f332d570abd43673d8b2307b4d')
    'native/crates/comgu-windows-owner-fs/src/windows/workspace_edit.rs' = @(26286, '5124f923a9ad349758166e894f46641e08c4aab374782d92c73a5cf0063cd58c')
    'native/crates/comgu-windows-owner-fs/src/workspace_edit_contract.rs' = @(3879, '596ad442b76440c690455d29739b4209e4aec44c3cd3d272933386510b0ec218')
    'native/crates/comgu-windows-owner-fs/src/windows/private_settings.rs' = @(60210, 'd3c3ff01b3a691f3630c5a38de91a96218a79f10d198d206c8491ba3fb941665')
    'native/crates/comgu-windows-owner-fs/src/windows/fresh_setup.rs' = @(34426, '3b0185159b62ae2f857223110bc67a9a56b59094926319b1f42d154cfd18e1e3')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen.rs' = @(12887, 'a2e35761ffe5199a5f3f577baf2a93a9c019e24ee4269678cf645781e2bee245')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state.rs' = @(10471, 'e0a0651570e155dd259eec4f8b8534678faffb6345f4455b5019ed3d1dafa64d')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation.rs' = @(65997, 'f40f0fb8f5d9a53fd3cd6bb163752012918cf205fb32544d0483ffd7ddffe18f')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/first_run.rs' = @(8758, '34d294217b4c7c47719ce1c317d2dc1380b93a00102c850d9ea549f48973822c')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/home_child.rs' = @(12494, 'fb18c9d1d8d7c666ae9136dfa660f2c2e26d81a2595c395281b15c69868e218f')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/home_intent.rs' = @(28837, '75db2cd9f397e0b0c0ba00896ae02592480632d6d1a804e0e3e9eefef28f7c0c')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/status_pipe.rs' = @(10635, '68ae7fbf13476a713c9be080380e337c756363abf32ecd5e4291712e64dcd759')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/local_activation/workspace_ui.rs' = @(17711, '069a2bf162a1cbdeb3e40575f71d03c879b43c7cc6ac1497754e51c04ced2c7c')
    'native/crates/comgu-windows-owner-fs/src/windows/reopen/restart_state/placement.rs' = @(25852, '1be4c004b790218d8a75d02c4b7c5ae48b8dfb26eb0e5822854e25c199cf2971')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state.rs' = @(36330, '21456469ffca1b6165749db20b487076fcfe72d3b4af011a667205abf9d217c8')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state/prepare_core_mcp.rs' = @(15769, '2a806aaed24cad0ce549a20569f530f01f03f31be8769d0e7061650c1100dbc2')
    'native/crates/comgu-windows-owner-fs/src/windows/setup_state/prepare_core_mcp/dormant_birth.rs' = @(21917, 'a0e0f841ba6eca8e3dee4a4fdaf65218c7930b52aec5020229fb0af25c86b6e5')
    'native/crates/comgu-windows-owner-fs/src/windows/workspace_preview.rs' = @(20916, '23d272fdb328a69f5528c9b3d10defe2f109f335e112b513095e3c069fa567d3')
    'native/crates/comgu-updater/Cargo.toml' = @(488, 'ca631dcec7c743e14b69ec03fad02fefcf362dbf91693e792a64bdb95579ebc1')
    'native/crates/comgu-updater/src/lib.rs' = @(43290, 'a16a2e223c77cd38af143c24a4e8372638d5636059584b8a5871ecbb2e01a25c')
    'native/Cargo.toml' = @(1341, 'da013e6c5564fde00dea3d329908b8caca8ebebe709dac723fb4ed99c9e03e6b')
    'native/Cargo.lock' = @(58406, '9643c7f8f2affd4550251e3baae1aff00776f7df342ab8571879c997cd5e9770')
    'native/crates/comgu-activity/Cargo.toml' = @(307, '604ef46d9e0fa7b50694b967b2f5f33649e44c864a9eda6f27a8ece777919378')
    'native/crates/comgu-activity/src/lib.rs' = @(10088, '97484bbfe919dd73643d86abdde560c83daf2a0b281b5995dacdd475a4b45f53')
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
    'native/crates/comgu-core-runtime/Cargo.toml' = @(1364, '8a7b7436cda6e3b78d7e4761836d56d3e7d7aa3d3a8e494c427c9d30be3dfdc8')
    'native/crates/comgu-core-runtime/src/connections.rs' = @(57539, 'ecc37812bca6f7cf33182986404afa6ff22ce60e71b81b7474c9ba8dd1808715')
    'native/crates/comgu-core-runtime/src/control.rs' = @(20978, 'c39d341ca15345cee549182e7ad2656c6d958cc8fb00fbe1bb46aa4f1b4c9427')
    'native/crates/comgu-core-runtime/src/gateway.rs' = @(40027, '484c03d005ec0056f2733dbd2cea2b9a00ddf79622f73f3961aa46b8a415a053')
    'native/crates/comgu-core-runtime/src/gemini_files.rs' = @(22708, '387827b46ed1465d1e42b4f242b59ff8ba84f85aa1637a3d3faf7b248872160d')
    'native/crates/comgu-core-runtime/src/gemini_command.rs' = @(12846, 'b829cc7de7bc00d2d1788ed59c786f2b71c074355f23ce2e8e843cf5805d7a3d')
    'native/crates/comgu-core-runtime/src/gemini_edit_backend.rs' = @(11954, '204bac197f1c352ebda9576ba9380c2cade13ff099622cd3eea586a5a3102628')
    'native/crates/comgu-core-runtime/src/gemini_patch.rs' = @(11202, '355850a7031701471e053bbf8c9ae6480dbee110415e0110de987a1566186316')
    'native/crates/comgu-core-runtime/src/gemini_read.rs' = @(10379, 'bd4d53244621b09d45f760821ffb05374370a172d40eaf87586f2800ff3e0ee9')
    'native/crates/comgu-core-runtime/src/hosted_zrok.rs' = @(105388, '40a5a096ac852abf1a560648054c9b58ffa91ce835db99d082b3fc9f997eab10')
    'native/crates/comgu-core-runtime/src/lib.rs' = @(50498, 'ed99d87e54d67ad1a826970651728dcc8d124f64d00ed6eee520c760e66799b9')
    'native/crates/comgu-core-runtime/src/log.rs' = @(8030, '2fb71180a5abe96eac74c5ebb160a19e83ec8344c1c4fed82c886fbe3da4f76d')
    'native/crates/comgu-core-runtime/src/providers.rs' = @(40157, '2f41972ad40bcb882435bdf9333875960cc0a88eefad4cd00bec8e48e68d9e98')
    'native/crates/comgu-core-runtime/src/settings.rs' = @(212744, 'fafb6dc645552124f20eaa1307c233f6cf2b395329f047a47de49f0d2f986d3d')
    'native/crates/comgu-core-runtime/src/tokens.rs' = @(20530, 'b6c88f04fcc8073cb83193b96304de8a17eb11e1c9b87d96563bcf9eed9c4fc3')
    'native/crates/comgu-exec/Cargo.toml' = @(805, '04cef8e56fb14e7623906ec6894484c1e3773ba645f9c64dfebc34cf218da082')
    'native/crates/comgu-exec/src/apply_patch.rs' = @(17068, '06d8af6ce5cfa76bb73ad3f13ae7c889eb2cf5fc2e5393871ee4929fc7614684')
    'native/crates/comgu-exec/src/args.rs' = @(14873, '6d7b04baac1ee95188ed613d5375154af4dafe43eca1e8e98bd270f87cd8158d')
    'native/crates/comgu-exec/src/batch.rs' = @(11289, 'dab43b511ff18bdf984e4d3317d3cbff2f246769e04c2b22078042fc00153192')
    'native/crates/comgu-exec/src/bin/comgu-exec-fixture.rs' = @(4342, 'fe178e97b3cac6fdacd9b298452cdbbf855a7d3fc1a8b65e2f641e039283a7f2')
    'native/crates/comgu-exec/src/command.rs' = @(19887, '2feb5a2191f7ac837521c9055b96f12e6c2870e3111605edd866354f1bfec4d0')
    'native/crates/comgu-exec/src/env.rs' = @(4566, '309c89f1f33d4ce97f79e48d13c5c22bfa2a6c0ecc75607d6cc05b57a98622f3')
    'native/crates/comgu-exec/src/hints.rs' = @(60062, '93293ab40bceb2c0caf4957fd1deb71eb9b860658a0bb584efcdccef6a92f83f')
    'native/crates/comgu-exec/src/jobs.rs' = @(9155, '0226b84c246a5c9c6d71e355152e5c8b95a5a5d73f70b4a82a0e1629854b8eda')
    'native/crates/comgu-exec/src/lib.rs' = @(3866, '515343c8811efe663ab592a209d32d3329a432b25203819ff0ae908a24a62917')
    'native/crates/comgu-exec/src/manager.rs' = @(71680, 'd57633a746feaac9cc8992567d86fc7caa8c0873f53245977f905f8575d5dd85')
    'native/crates/comgu-exec/src/ripgrep.rs' = @(2788, '0b7cef3b2f3f038b9ccba587bc57f726f4dd0be1e8fe421697392165b5cefb9e')
    'native/crates/comgu-exec/src/scoped.rs' = @(28288, 'f9e3d0f27dbeeb6e6fd4f94cd87f75bf5748bb1e7480e4075c560a17511c403e')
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
    'native/crates/comgu-gemini-gateway/Cargo.toml' = @(628, 'c6b0ce485aa29aa6f7e0a9a56dff96e341c8088f31d5d81f6454c92cbfb59222')
    'native/crates/comgu-gemini-gateway/src/crypto.rs' = @(13382, 'a5588dbb72985f2bd9b9cc9b7a7606ce9b686ac3c56c720d7386281ebc5c1b30')
    'native/crates/comgu-gemini-gateway/src/gateway.rs' = @(145758, '0768b3e66d35ff93a4a7c29219830ce0e00b1b3f0b0b937410656e5e31799f1c')
    'native/crates/comgu-gemini-gateway/src/http.rs' = @(14860, '3194547f4365edba2e5f814dc758cd519954f8a5b8b9317515fc50f1e120f4fb')
    'native/crates/comgu-gemini-gateway/src/issuer.rs' = @(28844, 'ecdf36ce2886f03a21479bfb75f48b944f6f4cf1ec70183a6446b24e2e38673e')
    'native/crates/comgu-gemini-gateway/src/lib.rs' = @(2909, '5fbccc1e3df2c2a9502a9c37d2b5fa412ee64c8e4fcbff918751bae1d2fa0d69')
    'native/crates/comgu-gemini-gateway/src/owned_state.rs' = @(14984, '5f6594cfab1f10e5e72c4d3095d76ad84ea7e181726a4285fa6b57a4d75cb89d')
    'native/crates/comgu-gemini-gateway/src/state.rs' = @(130308, 'a682ebcdb054041f1f53a877ec5c619511066fb3f46cf7a6b2bd9c28f56d0fed')
    'native/crates/comgu-gemini-gateway/src/status.rs' = @(6882, '226407326394f9cddf83a74171869917f9a666c37d6743cbd15a0a492b205202')
    'native/crates/comgu-image/Cargo.toml' = @(456, '5456893ed1fe82f1e413782dbf6eba201755946267877d76d79237ea9b5b326d')
    'native/crates/comgu-image/src/lib.rs' = @(12142, '8918769ab597217e824e6a352f66afb2559f802ccfc9afb56843b05606f29336')
    'native/crates/comgu-jobs/Cargo.toml' = @(276, '3d875ec279b9ca1de125813479bcace01049b5fb8b1ed84b9989a3a7bb1fbadb')
    'native/crates/comgu-jobs/src/activity.rs' = @(14092, '283cc15a9316e1ca72fdcda4e708a919b4138622ff147f80040e7b25e2122f02')
    'native/crates/comgu-jobs/src/activity/tests.rs' = @(9619, 'fe03b2f08d3f712700c276910d90310f929b6c425c8a9a4f7f6c77f43b091b88')
    'native/crates/comgu-jobs/src/lib.rs' = @(1114, 'f19c85e8e4d6fba969c460cb044a9d5de4e1340d0ce67429fd0c1d49054684ca')
    'native/crates/comgu-jobs/src/model.rs' = @(15774, '7a97f0be4c75322be12adb4f3a1c912c0eea5fdc2be1771a066681a465d04546')
    'native/crates/comgu-jobs/src/runtime.rs' = @(28305, '855907fdaef2c58b5dd0a008f1ab0bbb529402e1da8a8a2f2aedd46b68732b31')
    'native/crates/comgu-jobs/src/runtime/tests.rs' = @(33764, 'e7dba4a521d9135f81a57ce5adf104688db016b508acf7e6fe424db0b368947e')
    'native/crates/comgu-jobs/src/store.rs' = @(47522, 'a54ff76f8800eefaf285ee30d84da0a8843a4db63813a3e26b3bc887081d9f75')
    'native/crates/comgu-jobs/src/store/tests.rs' = @(36808, '17b72c7947729c625e4e60ab8703e8f3aa570c3a6932fba1fa57c305028d4eac')
    'native/crates/comgu-jobs/src/test_support.rs' = @(2362, 'f1145fbdf8637b5f82d3496aaf7470229c20991c3c8ac6e9077a7bbc9a596dfa')
    'native/crates/comgu-local-control/Cargo.toml' = @(569, '6a3a7bda5c7b2a0252c7340bb6fde7606776efb9dbbb92cf3a8d31c702ecd3d5')
    'native/crates/comgu-local-control/src/host.rs' = @(18529, 'd87b2eea6499a874e85a61420654a6c4607326d6189bf3d4527dfc2ab9e09cdb')
    'native/crates/comgu-local-control/src/lib.rs' = @(15257, '940fafeccb88e1ca53c43ae5be801d1085cead2df8ad7c1e05fd8fb51281dfa5')
    'native/crates/comgu-local-control/src/status_client.rs' = @(17278, '56476601ce087502460e43cf144460ea74d28612541e3e2adb197b5631795643')
    'native/crates/comgu-local-control/src/token.rs' = @(14614, 'bd8f3201e78fe4d0597ad406ee8fbc8872c08310e8cde29dd5c589700a769508')
    'native/crates/comgu-local-control/src/transport.rs' = @(44063, '1c64d2e62c89b765e25691993c46730eaf695cac4c0d4174aae972de85bee1e8')
    'native/crates/comgu-mcp-admission/Cargo.toml' = @(228, 'd6bf7cd97cb1c887dcda696abb6911fcc1c2d8fdc5293ab8e5488e7298cb4a35')
    'native/crates/comgu-mcp-admission/src/lib.rs' = @(6683, 'd16257bb60b55303284752beb23d24e6ff5e37f60f58bc3b2111ce2015e86df6')
    'native/crates/comgu-mcp-discovery/Cargo.toml' = @(234, 'c100ba766a6e0fd564770c88bcdea8b97d1b24fa4476da85a562f49d432a753e')
    'native/crates/comgu-mcp-discovery/fixtures/authority-projection.tsv' = @(573, 'd6bc2cacad6bd79f6d2a069e6ac38c93368474d8c48502696bb703960d57b549')
    'native/crates/comgu-mcp-discovery/src/lib.rs' = @(13293, '92d407d02251d7973fff87977fd6d43aad8f48db931de53e58748a0074111a43')
    'native/crates/comgu-mcp-envelope/Cargo.toml' = @(153, '25459f7918509a0b9f9023f2ab0eb2595e2e14852a175ff784c77dc38c299f3e')
    'native/crates/comgu-mcp-envelope/fixtures/observations.inc' = @(11117, 'e456de863e7b21168751799054a1cfffabfda5f1cd36dd408a1bfac39c3d1c25')
    'native/crates/comgu-mcp-envelope/src/lib.rs' = @(9309, '857385438e2dfa28169b955c2eae8975792266081eab806d573b2833ff086c85')
    'native/crates/comgu-mcp-envelope/src/read_arguments.rs' = @(7432, 'c82b1c7c58938cb64471e32ec564a09d7785a8e0b28341bbc8f56ac3f1fd891b')
    'native/crates/comgu-mcp-server/Cargo.toml' = @(597, 'a839101bd9e9b91d116db97cb58e32babb58515a4005ef9044e874b6489e1ee7')
    'native/crates/comgu-mcp-server/fixtures/pinned-core-descriptors.json' = @(5260, 'd2fa51c5e97477ab9542d3e94ad94ba4276a04a7ab57d5b1907572906bdd6583')
    'native/crates/comgu-mcp-server/src/descriptors.rs' = @(24182, 'fb3b2ac50924d614ebb7e9e873095bd6e596fcb9a19498be5513bb4aee56aac2')
    'native/crates/comgu-mcp-server/src/http.rs' = @(15949, 'c9d1107c26274799568b5e516446f2ecbd7419ce61712c1c8d98495aba2edb26')
    'native/crates/comgu-mcp-server/src/lib.rs' = @(1656, '36e72e5c48a680738841d29227f0dfdaffd2521a6eb019f9f27f1a8b67428ac7')
    'native/crates/comgu-mcp-server/src/owner_observations.rs' = @(10695, 'eb0376764b04722e95371072ab8680668c4b090bec64be19ae7276978a52abae')
    'native/crates/comgu-mcp-server/src/request_id.rs' = @(967, 'ed1ab5a41d8732682ac7d0976278978c082ac98823386c0db1e25636cbed0995')
    'native/crates/comgu-mcp-server/src/server.rs' = @(123889, 'a07d8501a0d2c1ae227a4e676aa52eded0f57b7fde12b51915c327c7ad06dce0')
    'native/crates/comgu-mcp-server/src/strict_json.rs' = @(3881, 'f63e6d45c83d531f6119debd674aa5483beff1dbfad6f4ed3eb4d7cee032d7a5')
    'native/crates/comgu-mcp-server/src/surface.rs' = @(9459, '8d9b9de7c54ebd339a1668756cb1e683d95f24c250244ec16f224076b662efb7')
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
    'native/crates/comgu-profile/src/lib.rs' = @(31102, '5344e13f1e38b7bb604bf1990caecf482ad6569d48159fd2e034cd9a8645cecb')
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
    'native/crates/comgu-tunnel/src/lib.rs' = @(4092, 'feddcee7dfc3565d269b38b2a351eb589c00dab4ea1b15844594b4b3b5297467')
    'native/crates/comgu-tunnel/src/openai.rs' = @(25063, 'dff861a767d0fe6069cf5651b582753ea957933a63255940c8ab2992474b045b')
    'native/crates/comgu-tunnel/src/refusal.rs' = @(667, '7ce5f6b46d4243742daa71ccfa369afa2fc14545fdd34f095cb179e24d5b130b')
    'native/crates/comgu-tunnel/src/serve.rs' = @(11543, 'f552269ab566ea0909d8982692ba7bd584bce7982204f5ddfa6a97abb804dbb8')
    'native/crates/comgu-tunnel/src/strict.rs' = @(2687, 'a81383592e57a92efa98acbb279506201489bd360e66e5d59bbbf40dde1258a5')
    'native/crates/comgu-tunnel/src/tailscale.rs' = @(12851, 'd96015c3c43488ec34e32b2786f4d1ef52ab2868cfc1fff2759eab536aaa20b5')
    'native/crates/comgu-tunnel/src/target.rs' = @(5443, '13cae651d485f81a276e466b8fd4cdb18cffdbf3b0337ec41bfbd5891595df62')
    'native/crates/comgu-tunnel/src/transport.rs' = @(60761, 'fa1697c1b075569e82633779f2953a2eddccd61f31979822a8e94f704cf52327')
    'native/crates/comgu-tunnel/src/zrok_hosted.rs' = @(27571, '51f97bf85813b5f4276cda36885217e41f91776a617f9bfa6c334e3b5640aed8')
    'native/crates/comgu-tunnel/src/zrok.rs' = @(38320, 'a824df7c07ec673d35023b6aba9abd3b232d8f8fba0cbdb2c9ba9111f9b81ea7')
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
    'native/crates/comgu-bench/src/main.rs' = @(34208, 'd8f69c03ef933829f5dd56b4682fc18dd47f605959de96e79a86f4a822c05695')
    'native/crates/comgu-cli/Cargo.toml' = @(696, 'ee8cf3919e3a55ac97b9a840c93d6681fd17a1528c6798e26a5639c938d183bf')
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
    'native/crates/comgu-provider-mocks/Cargo.toml' = @(515, '1bb1d5d49749496777394354a9486063f291a82bcd269fff78c6c8870cd69f29')
    'native/crates/comgu-provider-mocks/src/lib.rs' = @(1445, '1400a88f3f2115338f050a43bf599d54421656b9d7fff370f1df4b8ffee427ec')
    'native/crates/comgu-runtime-owner/Cargo.toml' = @(797, '9fbb5d0acc161addffbb37cd50de0d42a91a3c913cf1ad7b6693ee959b34f319')
    'native/crates/comgu-runtime-owner/src/lib.rs' = @(24225, 'ede96a852dfc4656407ce6bd31275d38b525332288c789b89c1622bbc792fd00')
    'native/crates/comgu-storage/Cargo.toml' = @(378, '63424a253a88b7111506b860b5808082e216ef2f87072c4135f2b953b37fa4ec')
    'native/crates/comgu-storage/src/lib.rs' = @(54986, '3f6c5ecd668f328e8cbcf24d3d54170fec57f0e145d4d61e377efb399a972987')
    'native/crates/comgu-windows-core-entry/Cargo.toml' = @(622, 'f7f150c097c31f7e4f1509a04aec04ba60b4fbe24649fcee0742d8ea2e37c28d')
    'native/crates/comgu-windows-core-entry/src/main.rs' = @(13007, 'edacc04e2ce5d6850696278525d981602a516f50859068576bd5a170b01b4645')
    'native/crates/comgu-core-runtime/src/hosted_tailscale.rs' = @(15102, 'cc92757670dbf965ccedaedeebe65c345111b6d5e0444655638872c6af84b372')
    'native/crates/comgu-core-runtime/src/provider_bundle.rs' = @(13031, '64dc65c6386d6ff814c9d363bdd30e4a323fe04b55165e76c9f9c652178d2553')
    'native/crates/comgu-core-runtime/src/settings/provider_vault.rs' = @(20484, '75d98ba0cd698618e39f2209ee0bbccfccf9dc86acb34c28bc679991401b896b')
    'native/crates/comgu-core-runtime/src/tailscale_owner_records.rs' = @(6885, '6a497e767fdf20438f15458e507285eb412dac8293a032cf4674dd3bc1a65058')
    'native/crates/comgu-gemini-gateway/src/tailscale_daemon.rs' = @(28968, '122f6ac076384a0f5ac166f34d02dd31c4df08ea76886849ce631cafe58ffb33')
    'native/crates/comgu-gemini-gateway/src/tailscale_managed.rs' = @(33975, 'e4bbca3f1e941c2a3101f9d0cd482139a8cce59ea5be969983040813201d6015')
    'native/crates/comgu-gemini-gateway/src/tailscale_owner.rs' = @(8287, '024d66b50741a0ecb125172d8f795f23ead4256ad6820324c04c979ca3fdc432')
    'native/crates/comgu-jobs/src/presentation.rs' = @(4658, '3b41e48da2c0650f8be88f155185b7be7f12e36d8743a842028132b6fea8202b')
    'native/crates/comgu-tunnel/src/tailscale_verify.rs' = @(4526, '2a200ff22422cce723d508af2f1b24b00e768dc9b5199a1dffb370edf2687d6f')
    'native/crates/comgu-windows-owner-fs/src/windows/provider_secret.rs' = @(3430, '94c12afecefd55bfd1436c5bb8c25c2d507dd8b875919c9d5d8de5090263cd61')
    'scripts/rewrite/openai-provider-v0012.json' = @(4175, 'd9799be565c0117aa21cfa41ff427b14b37ed40fefb9d8e48fef8635a0b0dce5')
}
if ($inputFiles.Count -ne 275) { throw 'Unexpected checked-in input list.' }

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
