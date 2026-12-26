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
    Add-Type -AssemblyName Accessibility
    Add-Type -ReferencedAssemblies @('System.dll','Accessibility.dll') -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using Accessibility;
public static class ClassicCapture {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    public delegate bool EnumCallback(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr hwnd, EnumCallback callback, IntPtr data);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder name, int count);
    [DllImport("user32.dll")] public static extern bool IsChild(IntPtr parent, IntPtr hwnd);
    [DllImport("oleacc.dll")] static extern int AccessibleObjectFromWindow(IntPtr hwnd, uint objectId, ref Guid iid, [MarshalAs(UnmanagedType.Interface)] out object accessible);
    [DllImport("oleacc.dll")] static extern int AccessibleChildren(IAccessible parent, int start, int count,
        [Out, MarshalAs(UnmanagedType.LPArray, ArraySubType=UnmanagedType.Struct, SizeParamIndex=2)] object[] children, out int obtained);
    public static IntPtr[] WebChildren(IntPtr root) {
        var matches = new List<IntPtr>();
        EnumChildWindows(root, delegate(IntPtr hwnd, IntPtr unused) {
            var name = new StringBuilder(128);
            GetClassName(hwnd, name, name.Capacity);
            if (IsChild(root, hwnd) && IsWindowVisible(hwnd) &&
                (name.ToString() == "Chrome_RenderWidgetHostHWND" ||
                 name.ToString() == "Chrome_WidgetWin_0" ||
                 name.ToString() == "Chrome_WidgetWin_1")) matches.Add(hwnd);
            return matches.Count < 16;
        }, IntPtr.Zero);
        return matches.ToArray();
    }
    // Standard MSAA client bridge, scoped only to this verified app's visible
    // WebView2 child. No browser flags, DevTools, clipboard or script injection.
    public sealed class LegacyMatch {
        internal IAccessible Acc;
        internal object Child;
        internal IntPtr Window;
        internal string ExpectedName;
        public bool Invoke(IntPtr root) {
            if (!IsChild(root, Window) || !IsWindowVisible(Window)) return false;
            try {
                int state = Convert.ToInt32(Acc.get_accState(Child));
                if ((state & (0x1 | 0x8000 | 0x10000)) != 0 ||
                    Convert.ToInt32(Acc.get_accRole(Child)) != 0x2b ||
                    !String.Equals((Acc.get_accName(Child)??"").Trim(), ExpectedName, StringComparison.OrdinalIgnoreCase)) return false;
                Acc.accDoDefaultAction(Child);
                return true;
            } catch { return false; }
        }
    }
    sealed class Candidate {
        internal IAccessible Acc;
        internal object Child;
        internal int Depth;
    }
    public static LegacyMatch FindLegacy(IntPtr root, IntPtr hwnd, string name, bool button) {
        if (!IsChild(root, hwnd) || !IsWindowVisible(hwnd)) return null;
        try {
            Guid iid = typeof(IAccessible).GUID;
            object accessible;
            if (AccessibleObjectFromWindow(hwnd, unchecked((uint)-4), ref iid, out accessible) < 0) return null;
            var initial = accessible as IAccessible;
            if (initial == null) return null;
            var queue = new Queue<Candidate>();
            queue.Enqueue(new Candidate { Acc=initial, Child=0, Depth=0 });
            RECT bounds;
            if (!GetWindowRect(root, out bounds)) return null;
            for (int i=0; i<1200 && queue.Count>0; i++) {
                Candidate n=queue.Dequeue();
                try {
                    string actual = n.Acc.get_accName(n.Child);
                    int state = Convert.ToInt32(n.Acc.get_accState(n.Child));
                    int role = Convert.ToInt32(n.Acc.get_accRole(n.Child));
                    if (String.Equals((actual??"").Trim(), name, StringComparison.OrdinalIgnoreCase) &&
                        (state & (0x8000 | 0x10000)) == 0 && (!button || (role == 0x2b && (state & 1) == 0))) {
                        int x,y,w,h;
                        n.Acc.accLocation(out x,out y,out w,out h,n.Child);
                        if (w>0 && h>0 && x<bounds.Right && y<bounds.Bottom &&
                            (long)x+w>bounds.Left && (long)y+h>bounds.Top)
                            return new LegacyMatch { Acc=n.Acc, Child=n.Child, Window=hwnd, ExpectedName=name };
                    }
                    // For an integer child ID the parent owns the leaf. Do
                    // not expand it as though it were the parent itself.
                    if (!(n.Child is int) || (int)n.Child!=0 || n.Depth>=24) continue;
                    int count=Math.Min(n.Acc.accChildCount,250);
                    if (count<=0) continue;
                    object[] children=new object[count];
                    int obtained;
                    if (AccessibleChildren(n.Acc,0,count,children,out obtained)<0) continue;
                    for(int j=0;j<Math.Min(count,obtained);j++) {
                        var nested=children[j] as IAccessible;
                        if(nested!=null) queue.Enqueue(new Candidate { Acc=nested, Child=0, Depth=n.Depth+1 });
                        else if(children[j] is int && (int)children[j]!=0)
                            queue.Enqueue(new Candidate { Acc=n.Acc, Child=children[j], Depth=n.Depth+1 });
                    }
                } catch {}
            }
        } catch {}
        return null;
    }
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
    function Assert-Foreground {
        Assert-Window
        if ([ClassicCapture]::GetForegroundWindow() -ne $window) { throw 'Fixture is not active' }
    }
    function Get-Visible([string]$Name, [bool]$Button=$false) {
        Assert-Foreground
        $webChildren = @([ClassicCapture]::WebChildren($window))
        $condition = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::NameProperty, $Name,
            [System.Windows.Automation.PropertyConditionFlags]::IgnoreCase)
        foreach ($handle in @($window)+$webChildren) {
            # WebView's cross-process client fragment can be absent from the
            # parent HWND's control view, but exposed from its owned child.
            if ($handle -ne $window -and ![ClassicCapture]::IsChild($window,$handle)) { continue }
            try {
                $root = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
                $nodes = $root.FindAll([System.Windows.Automation.TreeScope]::Subtree,$condition)
                foreach ($element in $nodes) {
                    try {
                        if ($element.Current.IsOffscreen -or $element.Current.BoundingRectangle.IsEmpty) { continue }
                        if ($Button) {
                            if ($element.Current.ControlType -ne [System.Windows.Automation.ControlType]::Button -or !$element.Current.IsEnabled) { continue }
                            $invokePattern = $null
                            if (!$element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$invokePattern)) { continue }
                        }
                        return @{ UIA=$element; Legacy=$null; ExpectedName=$Name }
                    } catch [System.Windows.Automation.ElementNotAvailableException] {}
                }
            } catch [System.Windows.Automation.ElementNotAvailableException] {}
              catch [System.Runtime.InteropServices.COMException] {}
        }
        # Chromium/WebView2 can expose a web document through MSAA instead of
        # its native UIA provider. Use only exact visible semantics here too.
        foreach ($handle in $webChildren) {
            $match = [ClassicCapture]::FindLegacy($window,$handle,$Name,$Button)
            if ($null -ne $match) { return @{ UIA=$null; Legacy=$match; ExpectedName=$Name } }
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
        # Only a fixed count, no discovered accessibility text, IDs or paths.
        Write-Host "Fixture WebView child count: $(@([ClassicCapture]::WebChildren($window)).Count)"
        throw 'Requested visible UI control absent'
    }
    function Invoke-Verified($element) {
        Assert-Foreground
        if ($null -ne $element.UIA) {
            $node = $element.UIA
            if ($node.Current.IsOffscreen -or !$node.Current.IsEnabled -or
                $node.Current.Name -ne $element.ExpectedName -or
                $node.Current.ControlType -ne [System.Windows.Automation.ControlType]::Button) {
                throw 'Button no longer visible and enabled'
            }
            $pattern = $null
            if ($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)) {
                $pattern.Invoke()
            } else { throw 'No semantic invoke action' }
        } elseif ($null -ne $element.Legacy) {
            if (!$element.Legacy.Invoke($window)) { throw 'Legacy button disappeared or refused invoke' }
        } else { throw 'No verified control' }
    }
    function Invoke-Button([string]$Name) {
        Invoke-Verified (Wait-Visible $Name $true)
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

    [void][ClassicCapture]::SetForegroundWindow($window)
    Start-Sleep -Milliseconds 350
    Assert-Foreground
    $stage='home-permissions'
    [void](Wait-Visible 'Permissions')
    $stage='home-folders'
    [void](Wait-Visible 'Folders')
    $stage='home-health'
    [void](Wait-Visible 'Health')
    Capture-Page 'windows-home-review'
    $stage='setup-nav'
    Invoke-Button 'Setup'
    $stage='setup-gemini'
    [void](Wait-Visible 'Connect Gemini')
    Capture-Page 'windows-connections-review'
    # The ChatGPT wizard is further down the same scroll panel. Do not
    # confuse an accessible offscreen heading with evidence in this frame.
    if ($null -ne (Get-Visible 'Pick a folder to share')) {
        Capture-Page 'windows-chatgpt-wizard-review'
    } else {
        Write-Host 'NOT_RUN: wizard heading offscreen in initial Setup frame; source controls and other CI tests separate'
    }
    $stage='activity-nav'
    Invoke-Button 'Activity'
    $stage='activity-device'
    [void](Wait-Visible 'Device actions')
    $stage='activity-all'
    [void](Wait-Visible 'All')
    $stage='activity-problems'
    [void](Wait-Visible 'Problems')
    $stage='activity-empty'
    [void](Wait-Visible 'No profile admitted')
    Capture-Page 'windows-activity-review'
    $stage='version'
    # A new unadmitted profile may initially show v5; the opened modal must
    # still report the exact package version from local updater status.
    # Windows PowerShell 5.1 reads BOM-less scripts as ANSI, so keep this file
    # ASCII-only and build the middle dot (U+00B7) from its code point.
    $dot = [char]0x00B7
    $versionButton = $null
    $end = [DateTime]::UtcNow.AddSeconds(10)
    while ($null -eq $versionButton -and [DateTime]::UtcNow -lt $end) {
        $versionButton = Get-Visible ("Open Updates $dot v"+$Version) $true
        if ($null -eq $versionButton) { $versionButton = Get-Visible "Open Updates $dot v5" $true }
        if ($null -eq $versionButton) { Start-Sleep -Milliseconds 250 }
    }
    if ($null -eq $versionButton) { throw 'Update dialog opener unavailable' }
    Invoke-Verified $versionButton
    $stage='version-current'
    [void](Wait-Visible 'Current version')
    # Classic Version itself invokes one metadata-only GitHub check. Wait
    # for its terminal result; never click the Check or Install button.
    $stage='version-terminal'
    [void](Wait-Visible 'Check for updates' $true 25)
    $stage='version-exact'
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
