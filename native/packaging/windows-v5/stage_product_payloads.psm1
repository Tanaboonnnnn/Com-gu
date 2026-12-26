# Same-job staging source for the future explicitly reviewed product co-build.
# Importing this module never opens a payload or invokes a program.
Set-StrictMode -Version Latest

function Test-Ordinal {
    param([string]$Left, [string]$Right)
    return [string]::Equals($Left, $Right, [System.StringComparison]::Ordinal)
}

function Get-OrdinaryDirectory {
    param([string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item -isnot [IO.DirectoryInfo] -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Product staging requires ordinary directories.'
    }
    return $item
}

function ConvertTo-CheckedLinkObservation {
    param([System.Collections.IDictionary]$Receipt, [string]$Role, [string]$ReviewedSha)
    $ordinal = [System.StringComparer]::Ordinal
    $keys = [string[]]@('role', 'commit', 'run', 'attempt', 'job', 'bytes', 'sha256')
    $remaining = [Collections.Generic.HashSet[string]]::new($keys, $ordinal)
    $fields = [Collections.Generic.Dictionary[string,object]]::new($ordinal)

    # Read the real dictionary keys, not PowerShell's adapted members.
    foreach ($key in $Receipt.psbase.Keys) {
        if ($key -isnot [string] -or !$remaining.Remove($key)) {
            throw 'Unexpected product link observation key.'
        }
        $fields.Add($key, $Receipt[$key])
    }
    if ($remaining.Count -ne 0) { throw 'Incomplete product link observation.' }
    $roleValue = $fields['role']
    $commit = $fields['commit']
    $run = $fields['run']
    $attempt = $fields['attempt']
    $job = $fields['job']
    $bytes = $fields['bytes']
    $sha256 = $fields['sha256']
    if ($roleValue -isnot [string] -or $commit -isnot [string] -or
        $run -isnot [string] -or $attempt -isnot [string] -or
        $job -isnot [string] -or $sha256 -isnot [string] -or
        ($bytes -isnot [long] -and $bytes -isnot [int]) -or
        !(Test-Ordinal $roleValue $Role) -or !(Test-Ordinal $commit $ReviewedSha) -or
        !(Test-Ordinal $run $env:GITHUB_RUN_ID) -or
        !(Test-Ordinal $attempt $env:GITHUB_RUN_ATTEMPT) -or
        !(Test-Ordinal $job $env:GITHUB_JOB) -or
        $sha256 -cnotmatch '\A[a-f0-9]{64}\z' -or $bytes -lt 176 -or $bytes -gt 128MB) {
        throw 'Product link observation is not for this exact role, build or extent.'
    }
    return @{ bytes = [long]$bytes; sha256 = $sha256 }
}

function Confirm-ProductPe {
    param([IO.FileStream]$File, [long]$ExpectedBytes, [string]$ExpectedDigest, [int]$Subsystem)
    if ($File.Length -ne $ExpectedBytes -or $File.Length -lt 176 -or $File.Length -gt 128MB) {
        throw 'Product PE extent differs.'
    }
    $File.Position = 0
    $reader = [IO.BinaryReader]::new($File, [Text.Encoding]::UTF8, $true)
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Product DOS header is missing.' }
        $File.Position = 0x3c
        $offset = [long]$reader.ReadUInt32()
        if ($offset -lt 64 -or $offset -gt 1MB -or $offset + 26 -gt $File.Length) {
            throw 'Product PE header offset is outside the bounded envelope.'
        }
        $File.Position = $offset
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Product payload is not an AMD64 PE.'
        }
        $sections = $reader.ReadUInt16()
        $File.Position = $offset + 20
        $optionalBytes = $reader.ReadUInt16()
        $characteristics = $reader.ReadUInt16()
        if ($sections -lt 1 -or $sections -gt 96 -or $optionalBytes -lt 112 -or
            $offset + 24 + $optionalBytes + 40 * $sections -gt $File.Length -or
            ($characteristics -band 0x0002) -eq 0 -or ($characteristics -band 0x2000) -ne 0 -or
            $reader.ReadUInt16() -ne 0x20b) {
            throw 'Product payload is not a bounded executable PE32+ header.'
        }
        # The reviewed desktop bin requests the Windows GUI subsystem; the CUA driver bin is a console sidecar.
        $File.Position = $offset + 24 + 68
        if ($reader.ReadUInt16() -ne $Subsystem) { throw 'Product payload subsystem differs.' }
    } finally {
        $reader.Dispose()
    }
    $File.Position = 0
    $digest = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($File)).ToLowerInvariant()
    if ($File.Position -ne $ExpectedBytes -or $File.Length -ne $ExpectedBytes -or
        !(Test-Ordinal $digest $ExpectedDigest)) {
        throw 'Product payload bytes differ from the same-job link observation.'
    }
    $File.Position = 0
}

function Open-ProductPayload {
    param([string]$Path, [System.Collections.IDictionary]$Receipt, [int]$Subsystem)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    $unsupported = [IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Offline
    if ($item -isnot [IO.FileInfo] -or ($item.Attributes -band $unsupported)) {
        throw 'Product payload is not an ordinary local file.'
    }
    $file = [IO.File]::Open($item.FullName, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        if ($Subsystem -eq 0) {
            # Exact pinned metadata, not a PE file.
            if ($file.Length -ne $Receipt.bytes -or $file.Length -le 0 -or $file.Length -gt 1MB) {
                throw 'Pinned provider metadata extent differs.'
            }
            $digest = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($file)).ToLowerInvariant()
            if ($file.Position -ne $Receipt.bytes -or !(Test-Ordinal $digest $Receipt.sha256)) {
                throw 'Pinned provider metadata digest differs.'
            }
            $file.Position = 0
        } else {
            Confirm-ProductPe $file $Receipt.bytes $Receipt.sha256 $Subsystem
        }
        $held = $file
        $file = $null
        return $held
    } finally {
        if ($null -ne $file) { $file.Dispose() }
    }
}

function Get-RoleLinkPath {
    param(
        [System.IO.DirectoryInfo]$OwnedScratch,
        [ValidateSet('desktop')][string]$Role,
        [ValidateSet('comgu-v5-desktop.exe', 'comgu-cua-driver.exe')][string]$Name
    )
    $directory = $OwnedScratch
    foreach ($segment in @('targets', $Role, 'x86_64-pc-windows-msvc', 'release')) {
        $directory = Get-OrdinaryDirectory (Join-Path $directory.FullName $segment)
    }
    return (Join-Path $directory.FullName $Name)
}

function Copy-ProductStageFile {
    param([IO.FileStream]$From, [string]$To, [System.Collections.IDictionary]$Receipt, [int]$Subsystem)
    $writer = [IO.File]::Open($To, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        $From.CopyTo($writer, 64KB)
        if ($From.Position -ne $Receipt.bytes -or $writer.Length -ne $Receipt.bytes) {
            throw 'Product staging copy extent differs.'
        }
        $writer.Flush()
    } finally {
        $writer.Dispose()
    }
    # Only the caller-owned disposable job can write in this scratch root.
    # Verify the exact new leaf after reopening it, then keep its read handle.
    return (Open-ProductPayload $To $Receipt $Subsystem)
}

function New-ComGu5ProductPayloadStage {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)][string]$ScratchNonce,
        [Parameter(Mandatory)][string]$ReviewedSha,
        [Parameter(Mandatory)][System.Collections.IDictionary]$DesktopLink,
        [Parameter(Mandatory)][System.Collections.IDictionary]$CuaDriverLink,
        [Parameter(Mandatory)][System.Collections.IDictionary]$ProviderPins
    )

    $ErrorActionPreference = 'Stop'
    if (!$IsWindows -or !(Test-Ordinal $env:GITHUB_REPOSITORY 'Tanaboonnnnn/Com-gu') -or
        !(Test-Ordinal $env:GITHUB_REF 'refs/heads/rewrite/v5-native') -or
        !(Test-Ordinal $env:GITHUB_EVENT_NAME 'workflow_dispatch') -or
        !(Test-Ordinal $env:GITHUB_RUN_ATTEMPT '1') -or
        !(Test-Ordinal $env:RUNNER_ENVIRONMENT 'github-hosted') -or
        !(Test-Ordinal $env:RUNNER_OS 'Windows') -or !(Test-Ordinal $env:RUNNER_ARCH 'X64') -or
        !(Test-Ordinal $env:ImageVersion '20261213.340.1') -or
        $env:GITHUB_RUN_ID -cnotmatch '\A[1-9][0-9]{0,19}\z' -or
        $env:GITHUB_JOB -cnotmatch '\A[A-Za-z0-9_-]{1,100}\z' -or
        $ReviewedSha -cnotmatch '\A[a-f0-9]{40}\z' -or
        !(Test-Ordinal $env:GITHUB_SHA $ReviewedSha) -or
        !(Test-Ordinal $env:GITHUB_WORKFLOW_SHA $ReviewedSha)) {
        throw 'NOT_RUN: reviewed stock product co-build context is required.'
    }
    if ($env:RUNNER_TEMP -cnotmatch '\A[A-Za-z]:\\' -or $ScratchNonce -cnotmatch '\A[a-f0-9]{32}\z') {
        throw 'Product staging requires ordinary local runner scratch and a current-job nonce.'
    }

    $desktopReceipt = ConvertTo-CheckedLinkObservation $DesktopLink 'desktop' $ReviewedSha
    $cuaDriverReceipt = ConvertTo-CheckedLinkObservation $CuaDriverLink 'cua-driver' $ReviewedSha

    $temp = Get-OrdinaryDirectory $env:RUNNER_TEMP
    for ($dir = $temp; $null -ne $dir; $dir = $dir.Parent) {
        [void](Get-OrdinaryDirectory $dir.FullName)
    }
    $localDrive = [IO.DriveInfo]::new($temp.Root.FullName)
    if ($localDrive.DriveType -ne [IO.DriveType]::Fixed -or !(Test-Ordinal $localDrive.DriveFormat 'NTFS')) {
        throw 'Product staging requires fixed local NTFS runner scratch.'
    }
    $leaf = 'comgu-v5-product-' + $env:GITHUB_RUN_ID + '-a1-' + $ScratchNonce
    $owned = Get-OrdinaryDirectory (Join-Path $temp.FullName $leaf)
    if ($null -eq $owned.Parent -or !(Test-Ordinal $owned.Parent.FullName $temp.FullName) -or
        $owned.FullName.Contains('[') -or $owned.FullName.Contains(']') -or
        !(Test-Ordinal $owned.Name $leaf)) {
        throw 'Product staging requires the caller-owned current-job scratch leaf.'
    }

    $desktop = $null
    $desktopStaged = $null
    $cuaDriver = $null
    $cuaDriverStaged = $null
    $providerHolds = [Collections.Generic.List[IO.FileStream]]::new()
    $providerPayloads = [Collections.Generic.List[object[]]]::new()
    try {
        $desktop = Open-ProductPayload (Get-RoleLinkPath $owned 'desktop' 'comgu-v5-desktop.exe') $desktopReceipt 2
        $cuaDriver = Open-ProductPayload (Get-RoleLinkPath $owned 'desktop' 'comgu-cua-driver.exe') $cuaDriverReceipt 3

        # No Force: occupied paths refuse. A partially written scratch stage is
        # not cleaned, adopted or reused; the whole owning job is disposable.
        $stage = New-Item -Path $owned.FullName -Name 'msi-input' -ItemType Directory -ErrorAction Stop
        $stage = Get-OrdinaryDirectory $stage.FullName
        $desktopStaged = Copy-ProductStageFile $desktop (Join-Path $stage.FullName 'ComGu5Desktop.exe') $desktopReceipt 2
        $cuaDriverStaged = Copy-ProductStageFile $cuaDriver (Join-Path $stage.FullName 'comgu-cua-driver.exe') $cuaDriverReceipt 3

        $providerSource = Get-OrdinaryDirectory (Join-Path $owned.FullName 'provider-download')
        $providerStage = New-Item -Path $stage.FullName -Name 'provider' -ItemType Directory -ErrorAction Stop
        $providerStage = Get-OrdinaryDirectory $providerStage.FullName
        # Exact native target siblings, no executable lookup or arbitrary extraction paths.
        $providerNames = [string[]]@('tunnel-client.exe','cloudflared.exe','cloudflared-manifest.json','openai-provider-notices.txt')
        $providerFiles = [Collections.Generic.HashSet[string]]::new($providerNames, [System.StringComparer]::Ordinal)
        if ($ProviderPins.psbase.Count -ne $providerNames.Length) { throw 'Unexpected provider pin inventory.' }
        foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($providerSource.FullName)) {
            if (!$providerFiles.Remove([IO.Path]::GetFileName($entry))) { throw 'Unexpected provider stage member.' }
        }
        if ($providerFiles.Count -ne 0) { throw 'Required provider payload missing.' }
        foreach ($name in $providerNames) {
            if (!$ProviderPins.Contains($name)) { throw 'Required provider pin missing.' }
            $receipt = $ProviderPins[$name]
            $subsystem = if ($name.EndsWith('.exe', [StringComparison]::Ordinal)) { 3 } else { 0 }
            $original = Open-ProductPayload (Join-Path $providerSource.FullName $name) $receipt $subsystem
            try {
                $member = Copy-ProductStageFile $original (Join-Path $providerStage.FullName $name) $receipt $subsystem
                $providerHolds.Add($member)
                $machine = if ($subsystem -eq 3) { 'amd64' } else { 'none' }
                $kind = if ($subsystem -eq 3) { 'pe32+' } else { 'data' }
                $providerPayloads.Add([object[]]@("provider/$name", [long]$receipt.bytes, $receipt.sha256, $machine, $kind))
            } finally {
                $original.Dispose()
            }
        }
        $providerStageFiles = [Collections.Generic.HashSet[string]]::new($providerNames, [System.StringComparer]::Ordinal)
        foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($providerStage.FullName)) {
            if (!$providerStageFiles.Remove([IO.Path]::GetFileName($entry))) { throw 'Unexpected staged provider role.' }
        }
        if ($providerStageFiles.Count -ne 0) { throw 'Incomplete staged provider roles.' }

        $files = [Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
        foreach ($name in [IO.Directory]::EnumerateFileSystemEntries($stage.FullName)) {
            if ($files.Count -ge 3 -or !$files.Add([IO.Path]::GetFileName($name))) {
                throw 'Unexpected product payload stage member.'
            }
        }
        if ($files.Count -ne 3 -or !$files.Contains('ComGu5Desktop.exe') -or !$files.Contains('comgu-cua-driver.exe') -or !$files.Contains('provider')) {
            throw 'The exact product payloads were not staged.'
        }

        $payloads = [object[][]]::new(6)
        $payloads[0] = [object[]]@('ComGu5Desktop.exe', [long]$desktopReceipt.bytes, $desktopReceipt.sha256, 'amd64', 'pe32+')
        $payloads[1] = [object[]]@('comgu-cua-driver.exe', [long]$cuaDriverReceipt.bytes, $cuaDriverReceipt.sha256, 'amd64', 'pe32+')
        $holds = [IO.FileStream[]](@($desktopStaged, $cuaDriverStaged) + $providerHolds.ToArray())
        for ($i = 0; $i -lt $providerPayloads.Count; $i++) { $payloads[$i + 2] = $providerPayloads[$i] }
        $result = [pscustomobject]@{
            StageRoot = $stage.FullName
            Payloads = $payloads
            Holds = $holds
        }
        $desktopStaged = $null
        $cuaDriverStaged = $null
        $providerHolds.Clear()
        return $result
    } finally {
        foreach ($hold in $providerHolds) { $hold.Dispose() }
        if ($null -ne $desktopStaged) { $desktopStaged.Dispose() }
        if ($null -ne $cuaDriverStaged) { $cuaDriverStaged.Dispose() }
        if ($null -ne $desktop) { $desktop.Dispose() }
        if ($null -ne $cuaDriver) { $cuaDriver.Dispose() }
    }
}

Export-ModuleMember -Function New-ComGu5ProductPayloadStage
