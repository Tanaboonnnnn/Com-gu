# Test-only evidence from the real already-launched native WebView2 window.
# Run under Windows PowerShell for the stock .NET Framework UIAutomation API.
# No DevTools/DOM injection, provider buttons, extra Update check/download, credentials,
# or captures outside the exact disposable fixture's owned top-level window.
param(
    [Parameter(Mandatory=$true)][int]$AppPid,
    [Parameter(Mandatory=$true)][long]$WindowHandle,
    [Parameter(Mandatory=$true)][string]$Version,
    [Parameter(Mandatory=$true)][string]$Output
)
$ErrorActionPreference = 'Stop'
$stage = 'preflight'
try {
    if ($env:GITHUB_ACTIONS -cne 'true' -or $Version -notmatch '^5\.\d+\.\d+$') { throw 'Not a hosted fixture' }
    if (Test-Path -LiteralPath $Output) { throw 'Existing output directory' }
    New-Item -ItemType Directory -Path $Output | Out-Null
    Add-Type -AssemblyName UIAutomationClient
    Add-Type -AssemblyName UIAutomationTypes
    Add-Type -AssemblyName System.Drawing
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ClassicCapture {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
}
'@
    $window = [IntPtr]$WindowHandle
    $app = Get-Process -Id $AppPid
    function Assert-Window {
        $app.Refresh()
        [uint32]$actual = 0
        [void][ClassicCapture]::GetWindowThreadProcessId($window,[ref]$actual)
        if ($app.HasExited -or $actual -ne $AppPid -or $app.MainWindowHandle -ne $window -or
            $app.MainWindowTitle -cne 'ComGu' -or ![ClassicCapture]::IsWindowVisible($window)) {
            throw 'Expected owned visible Desktop unavailable'
        }
    }
    function Get-Visible([string]$Name, [bool]$Button=$false) {
        Assert-Window
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($window)
        $condition = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::NameProperty, $Name)
        $nodes = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)
        foreach ($element in $nodes) {
            try {
                if ($element.Current.IsOffscreen) { continue }
                if ($Button -and ($element.Current.ControlType -ne [System.Windows.Automation.ControlType]::Button -or !$element.Current.IsEnabled)) { continue }
                return $element
            } catch [System.Windows.Automation.ElementNotAvailableException] {}
        }
        return $null
    }
    function Wait-Visible([string]$Name, [bool]$Button=$false, [int]$Seconds=10) {
        $end = [DateTime]::UtcNow.AddSeconds($Seconds)
        while ([DateTime]::UtcNow -lt $end) {
            $element = Get-Visible $Name $Button
            if ($null -ne $element) { return $element }
            Start-Sleep -Milliseconds 250
        }
        throw 'Requested visible UI control absent'
    }
    function Invoke-Button([string]$Name) {
        $element = Wait-Visible $Name $true
        $action = $element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
        $action.Invoke()
    }
    function Capture-Page([string]$Label) {
        Assert-Window
        [void][ClassicCapture]::SetForegroundWindow($window)
        Start-Sleep -Milliseconds 450
        Assert-Window
        if ([ClassicCapture]::GetForegroundWindow() -ne $window) { throw 'Fixture is not active' }
        $rect = New-Object ClassicCapture+RECT
        if (![ClassicCapture]::GetWindowRect($window,[ref]$rect)) { throw 'Bounds unavailable' }
        $width = $rect.Right - $rect.Left
        $height = $rect.Bottom - $rect.Top
        if ($width -lt 500 -or $height -lt 350 -or $width -gt 4000 -or $height -gt 4000) { throw 'Invalid bounds' }
        $bitmap = [Drawing.Bitmap]::new($width,$height)
        try {
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            $dc = $graphics.GetHdc()
            try {
                if (![ClassicCapture]::PrintWindow($window,$dc,2)) { throw 'Capture failed' }
            } finally { $graphics.ReleaseHdc($dc); $graphics.Dispose() }
            Assert-Window
            if ([ClassicCapture]::GetForegroundWindow() -ne $window) { throw 'Focus changed' }
            $colors = [Collections.Generic.HashSet[int]]::new()
            for ($row=1; $row -lt 12; $row++) {
                for ($col=1; $col -lt 12; $col++) {
                    $x = [int][Math]::Floor($width*$col/12)
                    $y = [int][Math]::Floor($height*(0.15+0.85*$row/12))
                    [void]$colors.Add($bitmap.GetPixel($x,$y).ToArgb())
                }
            }
            if ($colors.Count -lt 3) { throw 'Blank interior' }
            $bitmap.Save((Join-Path $Output ($Label+'.png')),[Drawing.Imaging.ImageFormat]::Png)
            Write-Host "PASS: requested actual Windows visual page $Label"
        } finally { $bitmap.Dispose() }
    }

    $stage='home'
    Invoke-Button 'Home'
    [void](Wait-Visible 'Permissions')
    [void](Wait-Visible 'Folders')
    Capture-Page 'windows-home-review'
    $stage='setup'
    Invoke-Button 'Setup'
    [void](Wait-Visible 'Connect Gemini')
    [void](Wait-Visible 'Pick a folder to share')
    Capture-Page 'windows-connections-review'
    $stage='activity'
    Invoke-Button 'Activity'
    [void](Wait-Visible 'Device actions')
    [void](Wait-Visible 'All')
    [void](Wait-Visible 'Problems')
    Capture-Page 'windows-activity-review'
    $stage='version'
    # A new unadmitted profile may initially show v5; the opened modal must
    # still report the exact package version from local updater status.
    $versionButton = $null
    $end = [DateTime]::UtcNow.AddSeconds(10)
    while ($null -eq $versionButton -and [DateTime]::UtcNow -lt $end) {
        $versionButton = Get-Visible ("Open Updates · v"+$Version) $true
        if ($null -eq $versionButton) { $versionButton = Get-Visible 'Open Updates · v5' $true }
        if ($null -eq $versionButton) { Start-Sleep -Milliseconds 250 }
    }
    if ($null -eq $versionButton) { throw 'Update dialog opener unavailable' }
    $versionButton.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    [void](Wait-Visible 'Current version')
    # Classic Version itself invokes one metadata-only GitHub check. Wait
    # for its terminal result; never click the Check or Install button.
    [void](Wait-Visible 'Check for updates' $true 25)
    [void](Wait-Visible $Version)
    Capture-Page 'windows-status-updates-review'
    if ($null -ne (Get-Visible 'Update failed')) {
        Write-Host 'FAIL: GitHub metadata request; UI terminal error is visible'
    } elseif (($null -ne (Get-Visible 'Up to date')) -or ($null -ne (Get-Visible 'Update available'))) {
        Write-Host 'PASS: explicit Version metadata-only check returned a release result'
    } else { Write-Host 'NOT_RUN: live GitHub metadata outcome could not be classified' }
    Invoke-Button 'Close'
    foreach ($label in 'windows-home-review','windows-connections-review','windows-activity-review','windows-status-updates-review') {
        if (!(Test-Path -LiteralPath (Join-Path $Output ($label+'.png')) -PathType Leaf)) { throw 'Missing required image' }
    }
    Write-Host 'PASS: all four requested hosted Windows visual pages captured; no connector or update installation invoked'
    exit 0
} catch {
    # No raw exceptions/control tree/profile data in the public CI log.
    Write-Host "FAIL: requested Windows visual parity stage $stage"
    exit 1
}
