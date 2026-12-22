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
    param([IO.FileStream]$File, [long]$ExpectedBytes, [string]$ExpectedDigest)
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
        # Both reviewed bin entry sources explicitly request the Windows GUI subsystem.
        $File.Position = $offset + 24 + 68
        if ($reader.ReadUInt16() -ne 2) { throw 'Product payload is not a Windows GUI executable.' }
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
    param([string]$Path, [System.Collections.IDictionary]$Receipt)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    $unsupported = [IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Offline
    if ($item -isnot [IO.FileInfo] -or ($item.Attributes -band $unsupported)) {
        throw 'Product payload is not an ordinary local file.'
    }
    $file = [IO.File]::Open($item.FullName, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        Confirm-ProductPe $file $Receipt.bytes $Receipt.sha256
        $held = $file
        $file = $null
        return $held
    } finally {
        if ($null -ne $file) { $file.Dispose() }
    }
}

function Get-RoleLinkPath {
    param([System.IO.DirectoryInfo]$OwnedScratch, [ValidateSet('desktop', 'core')][string]$Role)
    $directory = $OwnedScratch
    foreach ($segment in @('targets', $Role, 'x86_64-pc-windows-msvc', 'release')) {
        $directory = Get-OrdinaryDirectory (Join-Path $directory.FullName $segment)
    }
    return (Join-Path $directory.FullName ('comgu-v5-' + $Role + '.exe'))
}

function Copy-ProductStageFile {
    param([IO.FileStream]$From, [string]$To, [System.Collections.IDictionary]$Receipt)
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
    return (Open-ProductPayload $To $Receipt)
}

function New-ComGu5ProductPayloadStage {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)][string]$ScratchNonce,
        [Parameter(Mandatory)][string]$ReviewedSha,
        [Parameter(Mandatory)][System.Collections.IDictionary]$DesktopLink,
        [Parameter(Mandatory)][System.Collections.IDictionary]$CoreLink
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
    $coreReceipt = ConvertTo-CheckedLinkObservation $CoreLink 'core' $ReviewedSha
    if (Test-Ordinal $desktopReceipt.sha256 $coreReceipt.sha256) {
        throw 'The two product roles require independent content.'
    }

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
    $core = $null
    $desktopStaged = $null
    $coreStaged = $null
    try {
        $desktop = Open-ProductPayload (Get-RoleLinkPath $owned 'desktop') $desktopReceipt
        $core = Open-ProductPayload (Get-RoleLinkPath $owned 'core') $coreReceipt

        # No Force: occupied paths refuse. A partially written scratch stage is
        # not cleaned, adopted or reused; the whole owning job is disposable.
        $stage = New-Item -Path $owned.FullName -Name 'msi-input' -ItemType Directory -ErrorAction Stop
        $stage = Get-OrdinaryDirectory $stage.FullName
        $desktopStaged = Copy-ProductStageFile $desktop (Join-Path $stage.FullName 'ComGu5Desktop.exe') $desktopReceipt
        $coreStaged = Copy-ProductStageFile $core (Join-Path $stage.FullName 'ComGu5Core.exe') $coreReceipt

        $files = [Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
        foreach ($name in [IO.Directory]::EnumerateFileSystemEntries($stage.FullName)) {
            if ($files.Count -ge 2 -or !$files.Add([IO.Path]::GetFileName($name))) {
                throw 'Unexpected product payload stage member.'
            }
        }
        if ($files.Count -ne 2 -or !$files.Contains('ComGu5Desktop.exe') -or !$files.Contains('ComGu5Core.exe')) {
            throw 'The exact pair was not staged.'
        }

        $payloads = [object[][]]::new(2)
        $payloads[0] = [object[]]@('ComGu5Desktop.exe', [long]$desktopReceipt.bytes, $desktopReceipt.sha256, 'amd64', 'pe32+')
        $payloads[1] = [object[]]@('ComGu5Core.exe', [long]$coreReceipt.bytes, $coreReceipt.sha256, 'amd64', 'pe32+')
        $holds = [IO.FileStream[]]@($desktopStaged, $coreStaged)
        $result = [pscustomobject]@{
            StageRoot = $stage.FullName
            Payloads = $payloads
            Holds = $holds
        }
        $desktopStaged = $null
        $coreStaged = $null
        return $result
    } finally {
        if ($null -ne $coreStaged) { $coreStaged.Dispose() }
        if ($null -ne $desktopStaged) { $desktopStaged.Dispose() }
        if ($null -ne $core) { $core.Dispose() }
        if ($null -ne $desktop) { $desktop.Dispose() }
    }
}

Export-ModuleMember -Function New-ComGu5ProductPayloadStage
