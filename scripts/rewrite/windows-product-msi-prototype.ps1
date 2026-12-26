# Optional same-job Windows product package prototype. No app launch, install or asset upload.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Same-Ordinal {
    param([string]$A, [string]$B)
    return [string]::Equals($A, $B, [StringComparison]::Ordinal)
}

function Inspect-Plain {
    param([string]$Path, [bool]$Directory)
    # Caller supplies only fixed stock tool paths or canonical current-job paths derived by this file.
    if ($Path -cnotmatch '\A[A-Za-z]:\\' -or $Path -match '[\[\]*?]' -or $Path.Contains('..')) {
        throw 'An unqualified product proof path was refused.'
    }
    $root = [IO.Path]::GetPathRoot($Path)
    $parts = $Path.Substring($root.Length).Split('\')
    $at = Get-Item -LiteralPath $root -Force
    if ($at -isnot [IO.DirectoryInfo] -or ($at.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Stock volume root is not an ordinary directory.'
    }
    for ($i = 0; $i -lt $parts.Length; $i++) {
        $part = $parts[$i]
        if (!$part -or $part.EndsWith('.') -or $part.EndsWith(' ') -or $part.Contains(':')) {
            throw 'A noncanonical product proof path component was refused.'
        }
        $at = Get-Item -LiteralPath (Join-Path $at.FullName $part) -Force
        $asDir = $Directory -or $i -lt ($parts.Length - 1)
        if (($at.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            ($asDir -and $at -isnot [IO.DirectoryInfo]) -or (!$asDir -and $at -isnot [IO.FileInfo])) {
            throw 'An expected ordinary stock object was not observed.'
        }
    }
    if (![string]::Equals($at.FullName, $Path, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Stock object path did not match.'
    }
    return $at
}

function Is-Missing {
    param([string]$Path)
    try {
        Get-Item -LiteralPath $Path -Force | Out-Null
        return $false
    } catch [System.Management.Automation.ItemNotFoundException] {
        return $true
    }
}

function New-ExactChild {
    param([IO.DirectoryInfo]$Parent, [string]$Leaf)
    $path = Join-Path $Parent.FullName $Leaf
    if (!(Is-Missing $path)) { throw 'The fixed new directory is already occupied.' }
    $null = New-Item -Path $Parent.FullName -Name $Leaf -ItemType Directory
    return (Inspect-Plain $path $true)
}

function Hold-Read {
    param([IO.FileInfo]$File, [long]$Max, [Collections.Generic.List[IO.FileStream]]$Holds)
    if ($File.Length -le 0 -or $File.Length -gt $Max) { throw 'File extent refused.' }
    $stream = [IO.FileStream]::new($File.FullName, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        if ($stream.Length -ne $File.Length) { throw 'Held file extent changed.' }
        [void]$Holds.Add($stream)
        return $stream
    } catch {
        $stream.Dispose()
        throw
    }
}

function Hash-Read {
    param([IO.FileStream]$Stream)
    $initial = $Stream.Position
    try {
        $Stream.Position = 0
        return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Stream)).ToLowerInvariant()
    } finally {
        $Stream.Position = $initial
    }
}

function Require-Hash {
    param([IO.FileStream]$Stream, [string]$Hash)
    if (!(Same-Ordinal (Hash-Read $Stream) $Hash)) {
        throw 'A source-pinned product proof input changed.'
    }
}

function Read-Role {
    param([string]$Role, [string]$ReceiptRole, [string]$Owned, [string]$Line, [Collections.Generic.List[IO.FileStream]]$Holds,
        [string]$Name, [string]$Label)
    $record = $Line.Split('|')
    if ($Role -cne 'desktop' -or $record.Length -ne 3 -or !(Same-Ordinal $record[0] $Label) -or
        $record[1] -cnotmatch '\A[1-9][0-9]{2,8}\z' -or $record[2] -cnotmatch '\A[a-f0-9]{64}\z') {
        throw 'The known static role report did not match.'
    }
    $file = Inspect-Plain (Join-Path $Owned "targets\$Role\x86_64-pc-windows-msvc\release\$Name") $false
    $held = Hold-Read $file 32MB $Holds
    if ($held.Length -ne [long]::Parse($record[1], [Globalization.CultureInfo]::InvariantCulture)) {
        throw 'Fresh held PE size differed from its actual child report.'
    }
    Require-Hash $held $record[2]
    return @{
        role = $ReceiptRole; commit = [string]$env:GITHUB_SHA; run = [string]$env:GITHUB_RUN_ID
        attempt = [string]$env:GITHUB_RUN_ATTEMPT; job = [string]$env:GITHUB_JOB
        bytes = [long]$held.Length; sha256 = [string]$record[2]
    }
}

$heldInputs = [Collections.Generic.List[IO.FileStream]]::new()
$heldPayloads = @()
$phase = 'qualification'
try {
    if (!$IsWindows -or ![Environment]::Is64BitProcess -or
        !(Same-Ordinal $env:GITHUB_REPOSITORY 'Tanaboonnnnn/Com-gu') -or
        !(Same-Ordinal $env:GITHUB_REF 'refs/heads/rewrite/v5-native') -or
        !(Same-Ordinal $env:GITHUB_EVENT_NAME 'workflow_dispatch') -or
        !(Same-Ordinal $env:GITHUB_RUN_ATTEMPT '1') -or
        !(Same-Ordinal $env:GITHUB_JOB 'v5-windows-core-link-only') -or
        !(Same-Ordinal $env:RUNNER_ENVIRONMENT 'github-hosted') -or
        !(Same-Ordinal $env:RUNNER_OS 'Windows') -or !(Same-Ordinal $env:RUNNER_ARCH 'X64') -or
        !(Same-Ordinal $env:ImageVersion '20261213.340.1') -or
        $env:GITHUB_SHA -cnotmatch '\A[a-f0-9]{40}\z' -or $env:GITHUB_RUN_ID -cnotmatch '\A[1-9][0-9]{0,19}\z' -or
        !(Same-Ordinal $env:GITHUB_WORKFLOW_SHA $env:GITHUB_SHA) -or
        !(Same-Ordinal $env:COMGU_WINDOWS_PRODUCT_MSI_SELECTOR ('product-msi:' + $env:GITHUB_SHA)) -or
        $null -ne $env:COMGU_CORE_LINK_SHA -or $null -ne $env:COMGU_PRODUCT_DESKTOP_LINK_SHA -or $env:WIX_TEMP -or
        !(Same-Ordinal $env:RUNNER_TEMP 'D:\a\_temp') -or
        !(Same-Ordinal $env:ProgramFiles 'C:\Program Files') -or
        !(Same-Ordinal ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'C:\Program Files (x86)') -or
        !(Same-Ordinal $env:SystemRoot 'C:\Windows') -or
        !(Same-Ordinal $env:GITHUB_WORKSPACE 'D:\a\Com-gu\Com-gu')) {
        throw 'Exact stock product prototype context refused.'
    }
    if (Get-ChildItem Env: | Where-Object {
        $_.Name.StartsWith('NODE_', [StringComparison]::OrdinalIgnoreCase) -or
        [string]::Equals($_.Name, 'OPENSSL_CONF', [StringComparison]::OrdinalIgnoreCase) -or
        ($_.Value -and $_.Name -match '^(?:GH_TOKEN|GITHUB_TOKEN|ACTIONS_ID_TOKEN_REQUEST_TOKEN)$')
    }) {
        throw 'Stock build-only environment override refused.'
    }

    # No checkout manipulation, scratch creation, compiler or Add-Type before this genuine old temp check.
    $temp = Inspect-Plain $env:RUNNER_TEMP $true
    $volume = [IO.DriveInfo]::new($temp.Root.FullName)
    if (!$volume.IsReady -or $volume.DriveType -ne [IO.DriveType]::Fixed -or
        !(Same-Ordinal $volume.DriveFormat 'NTFS')) {
        Write-Output 'PRODUCT_MSI_STATIC_PROTOTYPE NOT_RUN reason=actual_runner_temp_not_qualified_fixed_NTFS'
        exit 2
    }
    for ($parent = $temp; $null -ne $parent; $parent = $parent.Parent) {
        if (!(Is-Missing (Join-Path $parent.FullName '.cargo'))) { throw 'Cargo configuration ancestor refused.' }
    }
    $repo = (Inspect-Plain $env:GITHUB_WORKSPACE $true).FullName
    $git = Inspect-Plain 'C:\Program Files\Git\bin\git.exe' $false
    $commit = & $git.FullName -C $repo rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $commit -isnot [string] -or !(Same-Ordinal $commit $env:GITHUB_SHA)) {
        throw 'Checkout differs from exact product source.'
    }

    $pwsh = Inspect-Plain 'C:\Program Files\PowerShell\7\pwsh.exe' $false
    if ($PSVersionTable.PSVersion.ToString() -cne '7.6.11' -or
        ![string]::Equals((Get-Process -Id $PID).Path, $pwsh.FullName, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Only the known stock PowerShell version and path qualify.'
    }
    $wixRoot = 'C:\Program Files (x86)\WiX Toolset v3.14'
    $trim = [char[]]@([char]92, [char]47)
    if (!$env:WIX -or ![string]::Equals($env:WIX.TrimEnd($trim), $wixRoot, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Known stock WiX root not observed.'
    }
    $wixBin = Join-Path $wixRoot 'bin'
    foreach ($name in @('candle.exe.config', 'light.exe.config', 'wix.dll', 'wconsole.dll', 'winterop.dll',
        'Microsoft.Deployment.Resources.dll', 'Microsoft.Deployment.WindowsInstaller.dll')) {
        [void](Inspect-Plain (Join-Path $wixBin $name) $false)
    }
    $candle = Inspect-Plain (Join-Path $wixBin 'candle.exe') $false
    $light = Inspect-Plain (Join-Path $wixBin 'light.exe') $false
    foreach ($tool in @($candle, $light)) {
        $v = $tool.VersionInfo
        $tuple = '{0}.{1}.{2}.{3}' -f $v.FileMajorPart, $v.FileMinorPart, $v.FileBuildPart, $v.FilePrivatePart
        if ($tuple -cne '3.14.8722.0' -or $v.FileVersion -cne '3.14.1.8722') {
            throw 'Known stock WiX version differs.'
        }
    }
    Require-Hash (Hold-Read $candle 32MB $heldInputs) 'a464676e2a2191d58e6ca643e89505bfb9628d3e721873a14994d3f4667987e5'
    Require-Hash (Hold-Read $light 32MB $heldInputs) '8ee3d7fa5592511152a4d1fc605780eae1b27ac7b41d75d518c958515de39529'
    $node = Inspect-Plain 'C:\Program Files\nodejs\node.exe' $false
    if ($node.VersionInfo.FileMajorPart -ne 22 -or $node.VersionInfo.FileMinorPart -ne 24 -or
        $node.VersionInfo.FileBuildPart -ne 0) {
        throw 'The existing stock build-only Node binary did not qualify.'
    }
    [void](Hold-Read $node 256MB $heldInputs)
    [void](Hold-Read $pwsh 32MB $heldInputs)

    $pin = [ordered]@{
        'scripts/rewrite/windows-product-desktop-link-only.ps1' = 'fafe77c1eb75cb7deb2426e517b459ea4d727670ea9d2705b16e5ca81ecc91f9'
        'scripts/rewrite/stage-openai-provider.py' = 'afce5b8463e95f393d6063292f0cbb9462299822075585a49b86cf7721a4916a'
        'scripts/rewrite/openai-provider-v0012.json' = 'd9799be565c0117aa21cfa41ff427b14b37ed40fefb9d8e48fef8635a0b0dce5'
        'native/packaging/windows-v5/stage_product_payloads.psm1' = '90377675294b27a4370a0cd39f8f5357aceaf873701c11c7a4aa0b977c8c99cb'
        'native/packaging/windows-v5/ProductCabinetMember.cs' = '6cc4b1ca13f5547cbfb217dbee2effc0438891cd3ec8c5878945ec214e2e5349'
        'native/packaging/windows-v5/ReadProductMsiEvidence.cs' = 'f5997348e37e462598b9498dcdb6817b0a034d99856ba49f3c5f4d1edf05cc48'
        'native/packaging/windows-v5/verify_product_msi_readback.mjs' = 'eae9955172b245aa7604801ff7006086d1b7b51057c486aa32c411245730949a'
        'native/packaging/windows-v5/ProductMsiPrototypeTools.cs' = '11e3f5b1818856fcd96590d2270ab4e33fd4d66415a604e9748925adc0349ea9'
        'apps/desktop-windows-v5/icons/icon.ico' = '7f9365a5f2fd8b4e1e198b32b40c84f0767d71a6d832b96a95b5e83bbbf7b20a'
        'native/packaging/windows-v5/ComGu5.wxs' = '24f95e066e25ea0f50e12cc5838f487aa45543788ed6db92f63f13e6e3dcf47f'
        'native/packaging/windows-v5/verify_static_evidence.mjs' = 'ff0a420ac7f775d3f1ce565c2d63822d5c58127e5b010e2b139dccb4f23792f3'
    }
    $source = @{}
    foreach ($entry in $pin.GetEnumerator()) {
        $file = Inspect-Plain (Join-Path $repo $entry.Key.Replace('/', '\')) $false
        $source[$entry.Key] = Hold-Read $file 1MB $heldInputs
        Require-Hash ($source[$entry.Key]) $entry.Value
    }

    $phase = 'own_scratch'
    $nonce = [guid]::NewGuid().ToString('N')
    $owned = New-ExactChild $temp ('comgu-v5-product-' + $env:GITHUB_RUN_ID + '-a1-' + $nonce)
    [void](New-ExactChild $owned 'links')
    [void](New-ExactChild $owned 'targets')

    $phase = 'fixed_build_tools'
    Add-Type -Path @($source['native/packaging/windows-v5/ProductMsiPrototypeTools.cs'].Name,
        $source['native/packaging/windows-v5/ReadProductMsiEvidence.cs'].Name,
        $source['native/packaging/windows-v5/ProductCabinetMember.cs'].Name) | Out-Null

    $phase = 'desktop_role'
    $lines = [ComGuProductMsiPrototypeTools]::LinkRole($pwsh.FullName, $owned.FullName,
        $source['scripts/rewrite/windows-product-desktop-link-only.ps1'].Name, $nonce, 'desktop')
    $desktop = Read-Role 'desktop' 'desktop' $owned.FullName $lines[0] $heldInputs 'comgu-v5-desktop.exe' 'PRODUCT_DESKTOP_ROLE'
    $cuaDriver = Read-Role 'desktop' 'cua-driver' $owned.FullName $lines[1] $heldInputs 'comgu-cua-driver.exe' 'PRODUCT_CUA_DRIVER_ROLE'

    $phase = 'pinned_provider_archive'
    # Use the existing GitHub hosted x64 Python, never a project- or provider-supplied executable.
    $pythonCommand = Get-Command python.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1
    $python = Inspect-Plain $pythonCommand.Source $false
    if ($python.FullName -notmatch '\A[A-Za-z]:\\hostedtoolcache\\windows\\Python\\[^\\]+\\x64\\python\.exe\z') {
        throw 'The stock x64 Python path did not qualify.'
    }
    [void](Hold-Read $python 32MB $heldInputs)
    [ComGuProductMsiPrototypeTools]::StageProvider($python.FullName, $owned.FullName,
        $source['scripts/rewrite/stage-openai-provider.py'].Name)
    $providerManifest = Get-Content -LiteralPath $source['scripts/rewrite/openai-provider-v0012.json'].Name -Raw | ConvertFrom-Json -AsHashtable
    $providerPins = $providerManifest.targets['windows-amd64'].payloads

    $phase = 'held_payload_stage'
    Import-Module -Name ($source['native/packaging/windows-v5/stage_product_payloads.psm1'].Name)
    $stageArgs = @{ ScratchNonce = $nonce; ReviewedSha = $env:GITHUB_SHA; DesktopLink = $desktop; CuaDriverLink = $cuaDriver; ProviderPins = $providerPins }
    $stage = New-ComGu5ProductPayloadStage @stageArgs
    $heldPayloads = $stage.Holds

    $work = New-ExactChild $owned 'msi-work'
    $wixTemp = New-ExactChild $work 'wix-temp'
    $wxs = $source['native/packaging/windows-v5/ComGu5.wxs']
    $wxsOut = Join-Path $work.FullName 'ComGu5.wxs'
    $destination = [IO.FileStream]::new($wxsOut, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        $wxs.Position = 0
        $wxs.CopyTo($destination, 32768)
        if ($wxs.Position -ne $wxs.Length -or $destination.Length -ne $wxs.Length) {
            throw 'The copied product WXS was not exact.'
        }
    } finally {
        $destination.Dispose()
    }
    Require-Hash (Hold-Read (Inspect-Plain $wxsOut $false) 1MB $heldInputs) ($pin['native/packaging/windows-v5/ComGu5.wxs'])

    # The ARP icon is MSI metadata, never an installed file or CAB payload.
    $icon = $source['apps/desktop-windows-v5/icons/icon.ico']
    $iconOut = Join-Path $work.FullName 'ComGu5App.ico'
    $destination = [IO.FileStream]::new($iconOut, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        $icon.Position = 0
        $icon.CopyTo($destination, 32768)
        if ($icon.Position -ne $icon.Length -or $destination.Length -ne $icon.Length) {
            throw 'The copied product icon was not exact.'
        }
    } finally {
        $destination.Dispose()
    }
    Require-Hash (Hold-Read (Inspect-Plain $iconOut $false) 1MB $heldInputs) ($pin['apps/desktop-windows-v5/icons/icon.ico'])

    $phase = 'wix_static_prototype'
    $productCode = [guid]::NewGuid().ToString('B').ToUpperInvariant()
    [ComGuProductMsiPrototypeTools]::Compile($candle.FullName, $work.FullName, $wixTemp.FullName, $productCode)
    [void](Hold-Read (Inspect-Plain (Join-Path $work.FullName 'ComGu5.wixobj') $false) 1MB $heldInputs)
    if (!(Is-Missing (Join-Path $work.FullName 'ComGu5.msi'))) { throw 'Fixed package slot already occupied.' }
    [ComGuProductMsiPrototypeTools]::BindStatic($light.FullName, $work.FullName, $wixTemp.FullName, $stage.StageRoot)

    $phase = 'held_msi_open'
    $msi = Hold-Read (Inspect-Plain (Join-Path $work.FullName 'ComGu5.msi') $false) 65MB $heldInputs
    $phase = 'typed_msi_cab_readback'
    $model = [ComGuProductMsiReadback]::Collect($msi, $stage.Holds, $stage.Payloads, $productCode, '5.0.3')

    $phase = 'fixed_projection_serialization'
    $wire = ConvertTo-Json -InputObject $model -Depth 12 -Compress
    $phase = 'fixed_projection'
    $result = [ComGuProductMsiPrototypeTools]::Project($node.FullName, $work.FullName,
        $source['native/packaging/windows-v5/verify_product_msi_readback.mjs'].Name, $wire)
    Write-Output "Product role binding desktop_bytes=$($desktop.bytes) desktop_sha256=$($desktop.sha256)"
    Write-Output "Product role binding cua_driver_bytes=$($cuaDriver.bytes) cua_driver_sha256=$($cuaDriver.sha256)"
    foreach ($i in 2..5) {
        $record = $stage.Payloads[$i]
        $role = $record[0].Substring('provider/'.Length)
        Write-Output "Product provider binding file=$role bytes=$($record[1]) sha256=$($record[2])"
    }
    Write-Output $result
} catch {
    if ($phase -ceq 'qualification') {
        Write-Output 'PRODUCT_MSI_STATIC_PROTOTYPE NOT_RUN reason=stock_preflight_unqualified'
    } else {
        Write-Output "PRODUCT_MSI_STATIC_PROTOTYPE FAIL phase=$phase"
        if ($phase -ceq 'typed_msi_cab_readback') {
            $boundary = 'Unclassified'
            $cabinetRoles = 'unknown'
            $summaryMetadata = 'unknown'
            $tableInventory = 'unavailable'
            $failure = $_.Exception
            for ($depth = 0; $depth -lt 4 -and $null -ne $failure; $depth++) {
                if ($failure -is [ComGuProductMsiReadback+ReadbackRefusal]) {
                    $boundary = $failure.Boundary.ToString()
                    if ($failure.VerifiedCabinetRoles -in @(0, 1, 2, 3, 4, 5, 6)) {
                        $cabinetRoles = $failure.VerifiedCabinetRoles
                    }
                    $summaryMetadata = if ($failure.SawSummaryStreamMetadata) { 'seen' } else { 'unseen' }
                    if ($failure.TableInventoryDetail -cmatch '\A(?:(?:unexpected|duplicate|missing):[A-Za-z_][A-Za-z0-9_]{0,31}|unexpected_invalid_identifier|unavailable)\z') {
                        $tableInventory = $failure.TableInventoryDetail
                    }
                    break
                }
                $failure = $failure.InnerException
            }
            Write-Output "PRODUCT_MSI_READBACK_FAILURE boundary=$boundary cabinet_roles_verified=$cabinetRoles summary_metadata=$summaryMetadata table_inventory=$tableInventory"
        }
    }
    exit 2
} finally {
    for ($i = $heldPayloads.Length - 1; $i -ge 0; $i--) { $heldPayloads[$i].Dispose() }
    for ($i = $heldInputs.Count - 1; $i -ge 0; $i--) { $heldInputs[$i].Dispose() }
}
